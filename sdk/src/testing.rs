//! Trying out a mod without starting the game. `cargo test` in the folder of its code is enough.
//!
//! Everything runs on the code of the real server, only without a sandbox: a panic just fails
//! the test, and nothing is stopped for taking too long.

use std::{env, marker::PhantomData, path::PathBuf, sync::Arc, time::Duration};

use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace, SpaceId},
};
use hs_mod::Content;
use hs_server::{
    Access, Call, Code, Fault, Handlers, Mods, Settings, Transaction, World as ServerWorld,
};
use hs_sim::movement::{Abilities, Body, Mover, Target as ServerTarget};
use hs_world::{
    chunk::Chunk,
    grid::{ChunkChange, DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
};

use crate::{
    host,
    start::{Mod, Running},
    types::{Caller, Change, Material, Result, Target},
    world::World,
};

/// How many chunks there are in each direction from the origin.
const CHUNKS: i64 = 2;

/// A small world with one running mod.
///
/// All mods in the folder are there with their data, but only this one has code. At first, there
/// is only air, from -64 up to but not including 64 along each axis. Nothing else is loaded.
pub struct Game<M> {
    world: ServerWorld,
    mods: Mods,
    settings: Settings,
    id: String,
    access: Arc<Access>,
    code: PhantomData<fn() -> M>,
}

impl<M: Mod> Game<M> {
    /// A game with the mod whose code is being tested.
    ///
    /// # Panics
    /// If the mod does not start, or if something is wrong with the data of any mod in the
    /// folder.
    #[expect(clippy::new_without_default, reason = "it reads files and can fail")]
    pub fn new() -> Self {
        let (mods, name) = own_mod();
        Self::with(mods, &name)
    }

    /// A game with the mods in this folder, of which the one in `name` has code.
    #[doc(hidden)]
    pub fn with(mods: PathBuf, name: &str) -> Self {
        let (content, by) = load(mods, name);
        let access = Arc::new(Access::new(content.clone(), by));

        let rules = Rules {
            materials: Arc::new(content.materials()),
            max_refined: DEFAULT_MAX_REFINED,
        };
        let mut world = ServerWorld::new(Grid::new(rules));
        world.memory.use_content(&content);
        for x in -CHUNKS..CHUNKS {
            for y in -CHUNKS..CHUNKS {
                for z in -CHUNKS..CHUNKS {
                    let at = InSpace {
                        space: SpaceId::DEFAULT,
                        pos: ChunkPos::new(x, y, z).expect("it is close to the origin"),
                    };
                    world.grid.insert(at, Chunk::uniform(MaterialId::AIR));
                }
            }
        }

        let id = content.mods()[by].id.clone();
        let native: Box<dyn Code> = Box::new(Native::<M> {
            access: access.clone(),
            running: None,
        });
        let mods = Mods::new(content, [(by, native)]);
        Self {
            world,
            mods: mods.unwrap_or_else(|problems| panic!("{problems}")),
            settings: Settings {
                // A test must not depend on how fast the computer is.
                mod_time: Duration::MAX,
                ..Settings::default()
            },
            id,
            access,
            code: PhantomData,
        }
    }

    /// A material of any mod.
    ///
    /// # Panics
    /// If there is none with this name, or if `mod.toml` does not list the mod.
    pub fn material(&self, name: &str) -> Material {
        let material = self.access.lookup.material(name);
        host::from_id(material.unwrap_or_else(|problem| panic!("{problem}")))
    }

    /// Looks at the world, or changes it as a player would. The mod hears of that in the next
    /// tick. If this fails, nothing changes.
    pub fn world<T>(&mut self, run: impl FnOnce(&mut World) -> Result<T>) -> Result<T> {
        let transaction = self.world.begin(self.mods.limits(&self.settings));
        let access = &self.access;
        let (transaction, result) = host::enter(access, Some(transaction), || run(&mut World(())));
        let transaction = transaction.expect("it was there before");
        let (result, changes) = self.world.end(transaction, result)?;
        self.mods.note(&changes);
        Ok(result)
    }

    /// Tells the mod about everything that has changed. What the mod changes itself comes one
    /// tick later. If a handler fails, the others still go on, and the last error is returned.
    pub fn tick(&mut self) -> Result {
        let failures = self.failures();
        self.mods.begin_tick();
        self.mods.begin_telling();
        while let Some(changes) = self.mods.tell(&mut self.world, &self.settings) {
            self.mods.note(&changes);
        }
        self.world.time.0 += 1;
        match self.failures() == failures {
            true => Ok(()),
            false => {
                let status = self.mods.status(&self.settings);
                let last = status.into_iter().find_map(|status| status.last);
                Err(last.expect("something has failed").into())
            }
        }
    }

    fn failures(&self) -> u64 {
        let status = self.mods.status(&self.settings);
        status.iter().map(|status| status.failures).sum()
    }

    /// Runs a command of the mod for a player. The name does not need the ID of the mod.
    ///
    /// # Panics
    /// If the mod has no such command.
    pub fn command(&mut self, name: &str, caller: &Caller, content: &[u8]) -> Result {
        let name = format!("{}:{name}", self.id).parse()?;
        let target = |target: Target| {
            let at = host::pos(target.at).ok_or("the target is outside the world")?;
            let micro = target.micro;
            Ok::<_, &str>(ServerTarget { at, micro })
        };
        let caller = hs_server::Caller {
            player: caller.player,
            target: caller.target.map(target).transpose()?,
        };
        let (world, settings) = (&mut self.world, &self.settings);
        let result = self.mods.command(world, settings, &name, &caller, content);
        let changes: Vec<ChunkChange> = result.expect("the mod has this command")?;
        self.mods.note(&changes);
        Ok(())
    }

    /// Everything that there is, so that it can be compared with another world.
    #[doc(hidden)]
    pub fn state(&self) -> &ServerWorld {
        &self.world
    }

    /// Lets a player join who is as tall as a person. They stay where they are.
    ///
    /// # Panics
    /// If nobody can be there.
    pub fn join(&mut self, player: PlayerId, feet: [f64; 3]) {
        let abilities = Abilities {
            width: 0.625,
            height: 1.75,
            crouched_height: 1.25,
            eyes: 1.625,
            speed: 0.0,
            sprint_speed: 0.0,
            crouch_speed: 0.0,
            ground_acceleration: 0.0,
            air_acceleration: 0.0,
            gravity: 0.0,
            jump_speed: 0.0,
            max_fall: 0.0,
            step: 0.0,
            mantle: 0.0,
            mantle_speed: 1.0,
            reach: 5.0,
            flying: None,
        };
        let mover = Mover::new(SpaceId::DEFAULT, Body::new(feet.into()), abilities);
        let mover = mover.unwrap_or_else(|problem| panic!("{problem}"));
        self.world.join(player, mover);
    }
}

/// The mod whose code is being tested: the folder with all mods, and the name of its own.
pub(crate) fn own_mod() -> (PathBuf, String) {
    let code = env::var("CARGO_MANIFEST_DIR").expect("tests of a mod are started by Cargo");
    let code = PathBuf::from(code);
    let folder = code.parent().expect("the code is in the folder of a mod");
    let mods = folder.parent().expect("a mod is in a folder of mods");
    let name = folder.file_name().and_then(|name| name.to_str());
    let name = name.expect("the name is Unicode");
    (mods.to_owned(), name.to_owned())
}

/// All mods in a folder, and which of them has this name.
pub(crate) fn load(mods: PathBuf, name: &str) -> (Arc<Content>, usize) {
    let content = Content::load(&[mods]).unwrap_or_else(|problems| panic!("{problems}"));
    let ends = format!("/{name}");
    let by = (content.mods().iter()).position(|one| one.folder.ends_with(&ends));
    let by = by.expect("the mod is in the folder");
    (Arc::new(content), by)
}

/// The code of a mod as a part of this program.
struct Native<M> {
    access: Arc<Access>,
    running: Option<Running<M>>,
}

impl<M: Mod> Code for Native<M> {
    fn start(&mut self) -> Result<Handlers, String> {
        let (_, running) = host::enter(&self.access, None, Running::start);
        let running = running.map_err(|error| error.0)?;
        let names = running.names();
        self.running = Some(running);
        Ok(Handlers {
            changes: names.changes,
            commands: names.commands,
        })
    }

    fn call(
        &mut self,
        handler: usize,
        call: Call<'_>,
        transaction: Transaction,
    ) -> (Transaction, Result<(), Fault>) {
        let running = self.running.as_ref().expect("it has started");
        let run = || match call {
            Call::Change(change) => {
                let change = Change {
                    at: host::from_pos(change.at),
                    before: host::from_id(change.before),
                };
                running.change(handler, &change)
            }
            Call::Command(caller, content) => {
                let target = |target: ServerTarget| Target {
                    at: host::from_pos(target.at),
                    micro: target.micro,
                };
                let caller = Caller {
                    player: caller.player,
                    target: caller.target.map(target),
                };
                running.command(handler, &caller, content)
            }
        };
        let (transaction, result) = host::enter(&self.access, Some(transaction), run);
        let result = result.map_err(|error| Fault::Refused(error.0));
        (transaction.expect("it was there before"), result)
    }

    fn log(&mut self) -> Vec<String> {
        // It has been printed already, where a test shows it.
        vec![]
    }
}
