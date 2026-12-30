//! A game for one player: a server in its own thread, and a client that is connected to it.

use std::{
    error::Error,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use glam::DVec3;
use hs_client::{
    Applied, Client, Disconnected,
    smooth::Smooth,
    surfaces::{self, Surfaces},
};
use hs_core::{
    id::PlayerId,
    jobs::JobPool,
    pos::{InSpace, VoxelPos},
};
use hs_mod::{Content, worldgen::Worldgen};
use hs_net::{
    clock::Clock,
    memory::{Link, pair},
};
use hs_render::{RenderError, Renderer};
use hs_server::{Beginning, Report, Server, ServerThread, generator};
use hs_sim::movement::{Input, Mover, STEP};
use hs_world::grid::Grid;

use crate::{
    reload::{Loaded, Watcher},
    sandbox::{self, Request},
    world::Opened,
};

/// Jobs that can wait at once, from the server and the client together.
const MAX_WAITING: usize = 4_096;
/// Steps that one picture can make up for, for example after the window stood still. As many as
/// the server lets a player catch up with.
const MAX_STEPS: f64 = 30.0;
/// What is left if the game has ended because something went wrong.
pub const SAVED: &str = "Everything up to the last save is still there.";
/// How long the player can read why something was refused.
const REFUSAL_TIME: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// Threads for work in the background.
    pub threads: usize,
    /// How far the player can see, in chunks.
    pub radius: u8,
    /// The same, up and down.
    pub height: u8,
    /// What the connection to the server is like.
    pub link: Link,
}

impl Default for Settings {
    fn default() -> Self {
        // Leaves room for the picture and the server.
        let threads = thread::available_parallelism().map_or(1, |all| all.get());
        Self {
            threads: threads.saturating_sub(2).max(1),
            radius: 12,
            height: 8,
            link: Link::default(),
        }
    }
}

pub struct Game {
    content: Arc<Content>,
    worldgen: Worldgen,
    settings: Settings,
    client: Client,
    surfaces: Surfaces,
    /// `None` until the server has said where the player is.
    smooth: Option<Smooth>,
    /// The part of the next step that has passed. At most one step, because the others are made
    /// at once.
    due: f64,
    corrections: Corrections,
    /// Why the server refused something, and when.
    refusal: Option<(String, Instant)>,
    watcher: Watcher,
    /// Why the game still uses mods that are older than their files.
    mistake: Option<String>,
    end: Option<Disconnected>,
    // Ends when it is dropped, as does the work in the background.
    server: ServerThread,
    _pool: JobPool,
}

/// How often the server has moved the player to another place than expected.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Corrections {
    pub count: u64,
    /// How far it was the last time, in metres. `None` if it was to another space.
    pub last: Option<f64>,
}

impl Game {
    /// From now on, the files of the mods are watched, and the game goes on with every new
    /// version that has no mistakes.
    pub fn start(opened: Opened, settings: Settings) -> Result<Self, Box<dyn Error>> {
        let Opened { mut save, loaded } = opened;
        let content = loaded.content.clone();
        let world = save.world(&content, &loaded.abilities)?;
        let materials = world.grid.rules().materials.clone();
        let pool = JobPool::new(settings.threads, MAX_WAITING)?;
        let mut server = Server::new(
            world,
            hs_server::Settings::default(),
            loaded.abilities,
            |_, _, _| None,
        );
        sandbox::register(&mut server);
        let watcher = Watcher::new(&loaded, server.native_commands());
        server.use_mods(loaded.mods)?;
        server.load_with(&pool, save, generator(loaded.worldgen.clone()));
        begin_at(&mut server, loaded.beginning);
        let server = ServerThread::start(server);
        let (ours, theirs) = pair(&Clock::real(), settings.link);
        server.connect(Box::new(theirs));
        let mut client = Client::connect(Box::new(ours), PlayerId(1), materials);
        client.unpack_with(&pool);
        client.look(settings.radius, settings.height);
        Ok(Self {
            content,
            worldgen: loaded.worldgen,
            settings,
            client,
            surfaces: Surfaces::new(&pool, surfaces::Settings::default()),
            smooth: None,
            due: 0.0,
            corrections: Corrections::default(),
            refusal: None,
            watcher,
            mistake: None,
            end: None,
            server,
            _pool: pool,
        })
    }

    /// Takes in new versions of mods, and what the server has sent.
    pub fn listen(&mut self) {
        match self.watcher.poll() {
            None => {}
            Some(Ok(loaded)) => self.reload(loaded),
            Some(Err(mistake)) => {
                tracing::error!("the game goes on with the mods from before:\n{mistake}");
                self.mistake = Some(mistake);
            }
        }
        while self.end.is_none() {
            match self.client.poll() {
                Ok(Some(applied)) => self.take_in(&applied),
                Ok(None) => break,
                Err(end) => {
                    tracing::error!("the game has ended: {end}");
                    self.end = Some(end);
                }
            }
        }
    }

    fn reload(&mut self, loaded: Loaded) {
        // First, because the server can send new materials as soon as it knows them.
        (self.client).set_materials(Arc::new(loaded.content.materials()));
        let Loaded {
            mods,
            abilities,
            worldgen,
            beginning,
            ..
        } = loaded;
        let is_new = !worldgen.makes_same_as(&self.worldgen);
        if is_new {
            self.worldgen = worldgen.clone();
        }
        self.server.between_ticks(move |server| {
            if let Err(error) = server.use_mods(mods) {
                tracing::error!("the new mods cannot be used: {error}");
                return;
            }
            if let Err(error) = server.set_abilities(abilities) {
                tracing::error!("nobody can have the new abilities: {error}");
            }
            if is_new {
                server.use_land(worldgen);
            }
            begin_at(server, beginning);
        });
        self.content = loaded.content;
        self.mistake = None;
        tracing::info!("the mods have been loaded again");
    }

    fn take_in(&mut self, applied: &Applied) {
        for answer in &applied.answers {
            if let Err(refusal) = &answer.result {
                tracing::warn!("the server refused a command: {refusal}");
                self.refusal = Some((refusal.to_string(), Instant::now()));
            }
        }
        self.surfaces.note(applied);
        let Some(player) = self.client.player() else {
            return;
        };
        if let Some(before) = applied.corrected {
            let near = before.space == player.space();
            self.corrections = Corrections {
                count: self.corrections.count + 1,
                last: near.then(|| before.pos.distance(player.body().at)),
            };
        }
        match &mut self.smooth {
            Some(smooth) => smooth.corrected(player),
            None => self.smooth = Some(Smooth::new(player)),
        }
    }

    /// Lets some seconds pass, in which the player moves like this. Returns how many steps that
    /// were.
    pub fn advance(&mut self, seconds: f64, input: Input) -> usize {
        let Some(smooth) = &mut self.smooth else {
            return 0;
        };
        self.due = (self.due + seconds / STEP).min(MAX_STEPS);
        let mut steps = 0;
        while self.due >= 1.0 {
            if !self.client.step(input) {
                // The server is too far behind. The player waits after their last step.
                self.due = 1.0;
                break;
            }
            self.due -= 1.0;
            steps += 1;
            smooth.stepped(self.client.player().expect("they have just made a step"));
        }
        smooth.advance(seconds);
        steps
    }

    /// Asks the server for something, and shows at once what will probably happen. Returns whether
    /// it was sent.
    pub fn ask(&mut self, request: &Request) -> bool {
        let Some(player) = self.client.player() else {
            return false;
        };
        let Some(guess) = request.guess(self.client.grid(), player) else {
            return false;
        };
        let (name, target, content) = (request.name(), request.target(), request.content());
        match self.client.command(&name, target, content, &guess) {
            Ok(sent) => {
                self.surfaces.note_changes(&sent.changes);
                true
            }
            Err(error) => {
                tracing::warn!("nothing happens: {error}");
                false
            }
        }
    }

    /// Gets all surfaces ready for a picture from this place.
    pub fn show(
        &mut self,
        camera: InSpace<VoxelPos>,
        renderer: &mut dyn Renderer,
    ) -> Result<(), RenderError> {
        self.surfaces.update(self.client.grid(), camera, renderer)
    }

    /// How the mods were doing a moment ago.
    pub fn report(&self) -> Report {
        self.server.report()
    }

    /// What is wrong with the files of the mods, so that the game still uses older ones.
    pub fn mistake(&self) -> Option<&str> {
        self.mistake.as_deref()
    }

    /// Everything that the mods define. After somebody has edited a mod, this is a new one.
    pub fn content(&self) -> &Arc<Content> {
        &self.content
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The part of the world that the player knows.
    pub fn grid(&self) -> &Grid {
        self.client.grid()
    }

    pub fn surfaces(&self) -> &Surfaces {
        &self.surfaces
    }

    /// `None` until the server has said where they are.
    pub fn player(&self) -> Option<&Mover> {
        self.client.player()
    }

    /// Where the picture is seen from.
    pub fn eyes(&self) -> Option<InSpace<DVec3>> {
        let smooth = self.smooth.as_ref()?;
        Some(smooth.eyes(self.due))
    }

    /// How many steps the server has not confirmed yet.
    pub fn unconfirmed(&self) -> usize {
        self.client.unconfirmed()
    }

    pub fn corrections(&self) -> Corrections {
        self.corrections
    }

    /// Why the server has refused something just now.
    pub fn refusal(&self) -> Option<&str> {
        let (reason, when) = self.refusal.as_ref()?;
        (when.elapsed() < REFUSAL_TIME).then_some(reason)
    }

    /// Lets the server end, as if something had gone wrong.
    #[cfg(test)]
    pub fn stop_server(&mut self) {
        let other = Server::new(
            hs_server::World::new(Grid::new(self.client.grid().rules().clone())),
            hs_server::Settings::default(),
            *self.player().expect("they are here").abilities(),
            |_, _, _| None,
        );
        self.server = ServerThread::start(other);
    }

    /// Why the game has ended, if it has.
    pub fn end(&self) -> Option<&Disconnected> {
        self.end.as_ref()
    }

    /// Ends the game, which saves the world. Fails in words for the player if that is impossible.
    pub fn close(self) -> Result<(), String> {
        let why = match self.server.stop() {
            Ok(server) => match server.broken() {
                None => return Ok(()),
                Some(broken) => broken.to_string(),
            },
            Err(_) => "the server has crashed".to_owned(),
        };
        Err(format!("The game has ended: {why}.\n{SAVED}"))
    }
}

/// New players appear at the beginning of the world. The server has to have a generator.
fn begin_at(server: &mut Server, beginning: Beginning) {
    server.keep_loaded(beginning.chunks().clone());
    server.set_spawn(move |_, world, abilities| beginning.place(world, abilities));
}

#[cfg(test)]
mod tests {
    use hs_core::rng::Seed;

    use super::*;
    use crate::testing;

    fn start() -> Game {
        let settings = Settings {
            threads: 2,
            radius: 1,
            height: 1,
            ..Settings::default()
        };
        Game::start(testing::opened(), settings).unwrap()
    }

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(60), "never: {what}");
            thread::sleep(Duration::from_millis(3));
        }
    }

    /// How often the generators had something to do.
    fn calls(worldgen: &Worldgen) -> u64 {
        worldgen.usage().iter().map(|usage| usage.calls).sum()
    }

    #[test]
    fn whoever_comes_after_an_edit_appears_where_the_new_world_begins() {
        let mut game = start();
        wait("they are here", || {
            game.listen();
            game.player().is_some()
        });
        // Another world of the same mods, which is as good as another version of them.
        let old = testing::opened().loaded.beginning;
        let mut others = (1..100).map(|seed| testing::opened_with(Seed(seed)).loaded);
        let new = others.find(|new| new.beginning.chunks().is_disjoint(old.chunks()));
        let new = new.expect("not every world begins at the same place");
        let (beginning, materials) = (new.beginning.clone(), new.content.materials());
        game.reload(new);

        let (ours, theirs) = pair(&Clock::real(), Link::default());
        game.server.connect(Box::new(theirs));
        let mut second = Client::connect(Box::new(ours), PlayerId(2), Arc::new(materials));
        second.look(1, 1);
        wait("somebody else is here", || {
            game.listen();
            while second.poll().unwrap().is_some() {}
            second.player().is_some()
        });
        let InSpace { space, pos } = second.player().unwrap().voxel();
        let pos = pos.chunk();
        assert!(
            beginning.chunks().contains(&InSpace { space, pos }),
            "{pos:?}"
        );
    }

    #[test]
    fn the_same_world_is_not_made_again() {
        let mut game = start();
        wait("they are here", || {
            game.listen();
            game.player().is_some()
        });
        let made = calls(&game.worldgen);
        let [same, other] = [0, 3].map(|seed| testing::opened_with(Seed(seed)).loaded);
        let [is_same, is_other] = [&same, &other].map(|new| new.worldgen.clone());
        let before = calls(&is_same);
        assert!(made > before);
        game.reload(same);
        assert!(calls(&game.worldgen) >= made, "it has another generator");
        let started = calls(&is_other);
        game.reload(other);
        wait("the other world is made", || {
            game.listen();
            calls(&is_other) > started
        });
        assert_eq!(calls(&is_same), before);
    }
}
