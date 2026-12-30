//! The world, everyone who is connected to it, and the commands that can change it.

use std::{collections::BTreeSet, fmt, mem, sync::Arc, time::Duration};

use glam::DVec3;
use hs_core::{
    id::{Name, PlayerId},
    jobs::JobPool,
    pos::{ChunkPos, InSpace},
    time::Ticks,
};
use hs_mod::worldgen::{Missing, Worldgen};
use hs_net::{
    connection::Connection,
    message::{Answer, Refusal, ToClient, ToServer},
};
use hs_persist::SaveError;
use hs_sim::movement::{Abilities, BadAbility, Body, Mover, Target};
use hs_world::{
    chunk::Chunk,
    encode::Codec,
    grid::{Rules, Snapshot},
};

use crate::{
    beginning::{self, generator},
    loader::{Loader, Presence, Unmade},
    memory::Subject,
    mods::{ModStatus, Mods, shorten},
    save::{Broken, Save},
    session::{Command, End, Session},
    transaction::{Changes, Transaction, World, WriteError},
    walk::Next,
};

/// Limits, and who may do what.
pub struct Settings {
    /// How many changes one transaction can make.
    pub max_edits: usize,
    /// How many messages of one player are dealt with per tick. The rest waits.
    pub messages_per_tick: usize,
    /// How far a client can see at most, in chunks. Asking for more is not an error.
    pub max_radius: u8,
    /// The same, up and down.
    pub max_height: u8,
    /// How long the server may work on newly visible chunks per tick and client.
    pub chunk_time: Duration,
    /// How many bytes of newly visible chunks are sent per tick and client. One chunk is always
    /// sent, no matter what the limits are.
    pub chunk_bytes: usize,
    /// How many bytes of changes one update can have. Changed chunks that do not fit are taken
    /// away from the client, and then sent like newly visible ones. The whole update has to stay
    /// below the limit for a message.
    pub change_bytes: usize,
    /// How many chunks out of view a chunk stays loaded.
    pub keep_chunks: u8,
    /// How long the server may work on loading and unloading per tick. The rest waits.
    pub load_time: Duration,
    /// How long it takes from the beginning of a save to the next one. Whatever happens in between
    /// is lost if the computer fails.
    pub save_time: Duration,
    /// How many chunks can wait in memory only because they are not in the save yet. The world is
    /// saved early if there are half as many, and with all of them, the server waits for the disk.
    pub max_unloaded: usize,
    /// How long all mods together may work per tick. The rest waits.
    pub mod_time: Duration,
    /// How many changes can wait for the reaction of mods. Whatever would go beyond that fails.
    pub max_waiting: usize,
    /// After how many failures in a row a handler of a mod is switched off.
    pub max_failures: u32,
    /// Whether a player may use a command.
    pub allowed: Permission,
}

/// Tells whether a player may use a command.
pub type Permission = Box<dyn FnMut(PlayerId, &Name) -> bool + Send>;

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_edits: 65_536,
            messages_per_tick: 64,
            max_radius: 12,
            max_height: 8,
            chunk_time: Duration::from_millis(2),
            chunk_bytes: 256 << 10,
            change_bytes: 8 << 20,
            keep_chunks: 2,
            load_time: Duration::from_millis(2),
            save_time: Duration::from_secs(10),
            max_unloaded: 1024,
            mod_time: Duration::from_millis(8),
            max_waiting: 1_000_000,
            max_failures: 10,
            allowed: Box::new(|_, _| true),
        }
    }
}

/// Who sent a command, and what it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caller {
    pub player: PlayerId,
    /// The player can reach it.
    pub target: Option<Target>,
}

/// Why a handler refused a command, in words for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure(pub String);

impl<T: fmt::Display> From<T> for Failure {
    fn from(reason: T) -> Self {
        Self(reason.to_string())
    }
}

/// Why mods cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BadCommands {
    #[error("the command {0} exists twice")]
    Taken(Name),
    #[error("a server cannot have more than {MAX_COMMANDS} commands")]
    TooMany,
}

const LOADS: &str = "chunks are loaded automatically";

/// Their numbers have 16 bits.
const MAX_COMMANDS: usize = 1 << 16;

type Handler = Box<dyn FnMut(&mut Transaction, &Caller, &[u8]) -> Result<(), Failure> + Send>;

type Spawn = Box<dyn FnMut(PlayerId, &World, &Abilities) -> Option<InSpace<DVec3>> + Send>;

/// Owns the world. Nothing else can change it.
pub struct Server {
    world: World,
    settings: Settings,
    abilities: Abilities,
    spawn: Spawn,
    /// By number. Without a handler, it belongs to a mod.
    commands: Vec<(Name, Option<Handler>)>,
    mods: Mods,
    sessions: Vec<Session>,
    /// Only writes. That works with materials that it does not know.
    codec: Codec,
    storage: Option<Storage>,
    /// These have to be there before mods hear of the changes that were waiting in the save.
    resuming: BTreeSet<InSpace<ChunkPos>>,
    /// If there is a reason, nothing happens any more, and nothing is saved.
    broken: Option<Broken>,
}

/// Where chunks come from, and where they go.
struct Storage {
    loader: Loader,
    save: Save,
}

impl Server {
    /// See [`Self::set_spawn`] for the last one.
    ///
    /// # Panics
    /// If nobody can have these abilities.
    pub fn new(
        world: World,
        settings: Settings,
        abilities: Abilities,
        spawn: impl FnMut(PlayerId, &World, &Abilities) -> Option<InSpace<DVec3>> + Send + 'static,
    ) -> Self {
        abilities.check().expect("somebody can be like this");
        Self {
            abilities,
            spawn: Box::new(spawn),
            codec: Codec::new(world.grid.rules().clone()),
            world,
            settings,
            commands: Vec::new(),
            mods: Mods::default(),
            sessions: Vec::new(),
            storage: None,
            resuming: BTreeSet::new(),
            broken: None,
        }
    }

    /// Adds a command. The handler runs in a transaction, and failing takes back its changes.
    ///
    /// # Panics
    /// If there already is a command with this name, or if there are too many.
    pub fn register(
        &mut self,
        name: Name,
        handler: impl FnMut(&mut Transaction, &Caller, &[u8]) -> Result<(), Failure> + Send + 'static,
    ) {
        let taken = self.commands.iter().any(|(other, _)| *other == name);
        assert!(!taken, "the command {name} already exists");
        assert!(self.commands.len() < MAX_COMMANDS, "too many commands");
        self.add_commands(vec![(name, Some(Box::new(handler)))]);
    }

    fn add_commands(&mut self, new: Vec<(Name, Option<Handler>)>) {
        for session in &mut self.sessions {
            // The others learn of them when they are welcomed.
            if session.player().is_some() {
                session.add_commands(new.iter().map(|(name, _)| name.clone()));
            }
        }
        self.commands.extend(new);
    }

    /// From now on, these mods react to changes and commands instead of those before, and the
    /// materials are those of their content. Everything that is in the world has to be among them,
    /// with the same number as before.
    ///
    /// Clients hear of new commands, but not of new materials.
    pub fn use_mods(&mut self, mut mods: Mods) -> Result<(), BadCommands> {
        mods.check_commands(&self.native_commands())?;
        // The number of the others stays the same for everyone who knows it.
        let known: BTreeSet<_> = self.commands.iter().map(|(name, _)| name).collect();
        let new = mods.commands().filter(|name| !known.contains(name));
        let new: Vec<_> = new.map(|name| (name.clone(), None)).collect();
        if self.commands.len() + new.len() > MAX_COMMANDS {
            return Err(BadCommands::TooMany);
        }
        self.add_commands(new);
        if let Some(content) = mods.content() {
            self.world.memory.use_content(content);
            self.world.grid.set_materials(Arc::new(content.materials()));
            if let Some(Storage { loader, save }) = &mut self.storage {
                loader.use_content(content, self.world.grid.rules().clone());
                save.use_content(content);
            }
        }
        mods.take_over(mem::take(&mut self.mods));
        self.mods = mods;
        Ok(())
    }

    /// Changes what every player can do, also those who have been here already. Whoever flies goes
    /// on flying. If this fails, nothing changes.
    pub fn set_abilities(&mut self, abilities: Abilities) -> Result<(), BadAbility> {
        abilities.check()?;
        if abilities == self.abilities {
            return Ok(());
        }
        self.abilities = abilities;
        for mover in self.world.players.all_mut() {
            let flying = mover.abilities().flying;
            let new = Abilities {
                flying,
                ..abilities
            };
            (mover.set_abilities(new)).expect("both parts are possible, and do not affect others");
        }
        Ok(())
    }

    /// From now on, `spawn` decides where someone new appears, who can do this. The same goes for
    /// those who come back, if something is in their place. Without a place, they wait, and it is
    /// asked again in the next tick.
    pub fn set_spawn(
        &mut self,
        spawn: impl FnMut(PlayerId, &World, &Abilities) -> Option<InSpace<DVec3>> + Send + 'static,
    ) {
        self.spawn = Box::new(spawn);
    }

    /// The names of all commands that do not belong to a mod.
    pub fn native_commands(&self) -> BTreeSet<Name> {
        let native = self.commands.iter().filter(|(_, native)| native.is_some());
        native.map(|(name, _)| name.clone()).collect()
    }

    /// How all mods that have code are doing.
    pub fn mods(&self) -> Vec<ModStatus> {
        self.mods.status(&self.settings)
    }

    /// From now on, loads all chunks that a player can see, and unloads those that nobody has been
    /// near for a while. Whatever happens in the world goes into this save, which has to be the one
    /// that [the world comes from](Save::world).
    ///
    /// `generate` makes chunks that nobody has changed yet, in the background. It has to make the
    /// same one every time, because only changed chunks are kept. If it fails, panics, or makes
    /// more refined voxels than the world allows, the chunk stays unknown.
    pub fn load_with(
        &mut self,
        pool: &JobPool,
        mut save: Save,
        generate: impl Fn(InSpace<ChunkPos>) -> Result<Chunk, Missing> + Send + Sync + 'static,
    ) {
        let mut loader = Loader::new(pool, Arc::new(generate), &self.world, &mut save);
        if let Some(content) = self.mods.content() {
            loader.use_content(content, self.world.grid.rules().clone());
            save.use_content(content);
        }
        let waiting = save.take_waiting();
        let chunks: BTreeSet<_> = waiting.iter().map(|change| change.at.chunk()).collect();
        let near = chunks.iter().flat_map(|InSpace { space, pos }| {
            let offsets = (-1..=1).flat_map(|x| (-1..=1).map(move |y| (x, y)));
            let offsets = offsets.flat_map(|(x, y)| (-1..=1).map(move |z| (x, y, z)));
            let near = offsets.filter_map(|(x, y, z)| pos.offset(x, y, z));
            near.map(|pos| InSpace { space: *space, pos })
        });
        self.resuming = near.collect();
        self.mods.resume(waiting);
        self.storage = Some(Storage { loader, save });
    }

    /// From now on, the world has this land instead, also in its save. See
    /// [`Save::set_land`] and [`Self::generate_anew`].
    ///
    /// # Panics
    /// If chunks are not loaded automatically.
    pub fn use_land(&mut self, worldgen: Worldgen) {
        let storage = self.storage.as_mut().expect(LOADS);
        match storage.save.set_land(worldgen.stored()) {
            Ok(()) => self.generate_anew(generator(worldgen)),
            Err(error) => self.stop(Broken::Saving(error)),
        }
    }

    /// From now on, uses another generator. Chunks that nobody has changed are made again, and
    /// the old ones stay until then. What it cannot make disappears.
    ///
    /// # Panics
    /// If chunks are not loaded automatically.
    pub fn generate_anew(
        &mut self,
        generate: impl Fn(InSpace<ChunkPos>) -> Result<Chunk, Missing> + Send + Sync + 'static,
    ) {
        let storage = self.storage.as_mut().expect(LOADS);
        (storage.loader).generate_anew(Arc::new(generate), &mut self.sessions);
    }

    /// From now on, these chunks are loaded even if nobody is there, instead of those before.
    ///
    /// # Panics
    /// If chunks are not loaded automatically.
    pub fn keep_loaded(&mut self, chunks: BTreeSet<InSpace<ChunkPos>>) {
        self.storage.as_mut().expect(LOADS).loader.keep(chunks);
    }

    /// How many chunks the generator cannot make.
    pub fn unmade(&self) -> Unmade {
        let storage = self.storage.as_ref();
        storage.map_or_else(Unmade::default, |storage| storage.loader.unmade())
    }

    /// `None` if chunks are not loaded automatically.
    pub fn storage(&self) -> Option<&Save> {
        self.storage.as_ref().map(|storage| &storage.save)
    }

    /// Why the server has stopped. From then on, nothing happens in the world, and nothing is
    /// saved.
    pub fn broken(&self) -> Option<&Broken> {
        self.broken.as_ref()
    }

    /// Writes everything that is not in the save yet, and waits until it is there. Without this,
    /// the end of the server is like a crash.
    pub fn save(&mut self) -> Result<(), &Broken> {
        if self.broken.is_none()
            && let Err(error) = self.save_now()
        {
            self.stop(Broken::Saving(error));
        }
        self.broken.as_ref().map_or(Ok(()), Err)
    }

    fn save_now(&mut self) -> Result<(), SaveError> {
        if let Some(storage) = &mut self.storage {
            storage.save.wait()?;
            self.begin_saving();
        }
        if let Some(storage) = &mut self.storage {
            storage.save.wait()?;
        }
        Ok(())
    }

    fn save_when_due(&mut self) -> Result<(), SaveError> {
        let Some(Storage { save, .. }) = &mut self.storage else {
            return Ok(());
        };
        save.poll()?;
        let most = self.settings.max_unloaded;
        if save.unloaded() >= most {
            save.wait()?;
        }
        if !save.is_saving() && (save.is_due() || save.unloaded() >= most / 2) {
            self.begin_saving();
        }
        Ok(())
    }

    fn begin_saving(&mut self) {
        let Storage { save, .. } = self.storage.as_mut().expect(LOADS);
        let waiting = self.mods.waiting().copied().collect();
        save.begin(
            &self.world,
            &self.abilities,
            waiting,
            self.settings.save_time,
        );
    }

    /// Everybody has to go, and learns why.
    fn stop(&mut self, broken: Broken) {
        tracing::error!("the server has stopped: {broken}");
        self.broken = Some(broken);
        self.say_goodbye();
    }

    fn say_goodbye(&mut self) {
        let reason = self.broken.as_ref().map(Broken::to_string);
        for session in &mut self.sessions {
            session.end(End::Broken(reason.clone().unwrap_or_default()));
        }
        self.forget_gone();
    }

    /// Adds a client, which still has to introduce itself.
    pub fn connect(&mut self, connection: Box<dyn Connection>) {
        self.sessions.push(Session::new(connection));
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    /// Lets players catch up on this many ticks that will never happen, because there was no time
    /// for them.
    pub fn make_up_for(&mut self, ticks: u64) {
        for session in &mut self.sessions {
            session.walk.make_up_for(ticks);
        }
    }

    /// Moves the world ahead by one tick.
    pub fn tick(&mut self) {
        if self.broken.is_some() {
            // Somebody may have come since then.
            return self.say_goodbye();
        }
        self.mods.begin_tick();
        self.play();
        if self.can_tell() {
            self.mods.begin_telling();
            while let Some(changes) = self.mods.tell(&mut self.world, &self.settings) {
                self.note(changes);
            }
        }
        for session in &mut self.sessions {
            session.look_around(&self.world);
        }
        let first = self.first();
        if let Some(Storage { loader, save }) = &mut self.storage {
            let (world, sessions) = (&mut self.world, &mut self.sessions[..]);
            let result = loader.step(world, sessions, save, &self.settings, first);
            if let Err(error) = result {
                return self.stop(Broken::Loading(error));
            }
        }
        self.world.time = self.world.time + Ticks(1);
        for session in &mut self.sessions {
            let can_be_loaded =
                |at| (self.storage.as_ref()).is_some_and(|storage| storage.loader.can_load(at));
            session.send_update(&self.world, &mut self.codec, &self.settings, can_be_loaded);
        }
        self.forget_gone();
        if let Err(error) = self.save_when_due() {
            self.stop(Broken::Saving(error));
        }
    }

    /// Whether mods can hear of changes. After loading a world, they have to wait until everything
    /// is there that they need to react.
    fn can_tell(&mut self) -> bool {
        if self.mods.waiting().len() == 0 {
            self.resuming.clear();
        }
        let Some(Storage { loader, .. }) = &mut self.storage else {
            return true;
        };
        let presence = self.resuming.iter().map(|at| loader.want(*at));
        // Asks for all of them at once.
        presence.filter(|it| *it == Presence::NotYet).count() == 0
    }

    /// Changes the world, or leaves it alone if `run` fails. Clients hear of it in the next tick.
    pub fn transact<T, E: From<WriteError>>(
        &mut self,
        run: impl FnOnce(&mut Transaction) -> Result<T, E>,
    ) -> Result<T, E> {
        let limits = self.mods.limits(&self.settings);
        let (result, changes) = self.world.transact(limits, run)?;
        self.note(changes);
        Ok(result)
    }

    /// Loads a chunk, or replaces it as a whole. This counts as a change. Its voxels have no state.
    pub fn insert_chunk(&mut self, at: InSpace<ChunkPos>, chunk: Chunk) {
        self.world.grid.insert(at, chunk);
        self.world.memory.take_chunk(at);
        if let Some(Storage { loader, save }) = &mut self.storage {
            loader.note_changed(at, save);
        }
        for session in &mut self.sessions {
            session.copy.note_loaded(at);
        }
    }

    /// Unloads a chunk. It disappears for all clients, and all changes in it are lost. If chunks
    /// are loaded automatically, a new one may take its place.
    pub fn remove_chunk(&mut self, at: InSpace<ChunkPos>) -> Option<Snapshot> {
        if let Some(Storage { loader, save }) = &mut self.storage {
            loader.forget(at, save);
        }
        self.world.memory.take_chunk(at);
        let removed = self.world.grid.remove(at)?;
        for session in &mut self.sessions {
            session.copy.note_unloaded(at);
        }
        Some(removed)
    }

    /// Remembers for every client what is out of date now, for mods what has changed, and what has
    /// to be saved.
    fn note(&mut self, changes: Changes) {
        self.mods.note(&changes.chunks);
        if let Some(Storage { loader, save }) = &mut self.storage {
            for at in changes.in_chunks() {
                loader.note_changed(at, save);
            }
            for &(field, subject) in &changes.values {
                if !matches!(subject, Subject::Voxel(_)) {
                    save.note_value(field, subject);
                }
            }
        }
        for change in changes.chunks {
            for session in &mut self.sessions {
                let voxels = change.voxels.iter().map(|voxel| voxel.pos);
                session.copy.note_changed(change.at, voxels);
            }
        }
    }

    /// Who comes first in this tick, modulo the number of players.
    fn first(&self) -> usize {
        self.world.time.0 as usize
    }

    /// Every player does what they have sent. They take turns in being first.
    fn play(&mut self) {
        let count = self.sessions.len();
        for turn in 0..count {
            let who = (self.first() % count + turn) % count;
            self.read_messages(who);
            self.act(who);
        }
        self.forget_gone();
    }

    fn read_messages(&mut self, who: usize) {
        self.let_in(who);
        for _ in 0..self.settings.messages_per_tick {
            let result = match self.sessions[who].receive() {
                Ok(None) => break,
                Ok(Some(message)) => self.handle(who, message),
                Err(end) => Err(end),
            };
            if let Err(end) = result {
                self.sessions[who].end(end);
                break;
            }
        }
    }

    fn handle(&mut self, who: usize, message: ToServer) -> Result<(), End> {
        let session = &mut self.sessions[who];
        match message {
            ToServer::Hello { player, .. } => {
                session.introduce(player);
                let others = self.sessions.iter().enumerate();
                let mut others = others.filter(|(index, _)| *index != who);
                if self.world.players.get(player).is_some()
                    || others.any(|(_, other)| other.arriving() == Some(player))
                {
                    return Err(End::Taken);
                }
                self.let_in(who);
            }
            ToServer::Look { radius, height } => {
                let Settings {
                    max_radius,
                    max_height,
                    ..
                } = self.settings;
                session.sight = Some((radius.min(max_radius), height.min(max_height)));
            }
            ToServer::Steps {
                first,
                command,
                steps,
            } => session.walk.add_steps(first, command, &steps)?,
            ToServer::Command {
                number,
                after,
                kind,
                target,
                content,
            } => {
                let command = Command {
                    number,
                    kind,
                    target,
                    content,
                };
                session.walk.add_command(number, after, command)?;
            }
        }
        Ok(())
    }

    /// Welcomes a newcomer as soon as there is a place for them.
    fn let_in(&mut self, who: usize) {
        let session = &mut self.sessions[who];
        let Some(player) = session.arriving() else {
            return;
        };
        let Some(mover) = self.find_place(player) else {
            return;
        };
        self.world.join(player, mover);
        let session = &mut self.sessions[who];
        session.let_in();
        let commands = self.commands.iter().map(|(name, _)| name.clone());
        session.send(&ToClient::Welcome {
            time: self.world.time,
            commands: commands.collect(),
            max_refined: self.world.grid.rules().max_refined as u32,
        });
    }

    /// Somebody who arrives, at the place where they go on. `None` if that is not clear yet.
    fn find_place(&mut self, player: PlayerId) -> Option<Mover> {
        const POSSIBLE: &str = "somebody can be there";
        let before = self.world.players.find_away(player).copied();
        if let Some(mover) = before {
            if let Some(Storage { loader, .. }) = &mut self.storage {
                let (at, space) = (mover.body().at, mover.space());
                let radius = beginning::RADIUS;
                let near = beginning::around(at, radius, radius, mover.abilities());
                let presence = near
                    .into_iter()
                    .map(|pos| loader.want(InSpace { space, pos }));
                // Asks for all of them at once.
                if presence.filter(|it| *it == Presence::NotYet).count() > 0 {
                    return None;
                }
            }
            let Rules { materials, .. } = self.world.grid.rules();
            let is_solid = |material| materials.is_solid(material);
            let grid = &self.world.grid;
            if mover.abilities().flying.is_some()
                || grid.is_free(mover.space(), &mover.bounds(), is_solid)
            {
                return before;
            }
        }
        let abilities = before.map_or(self.abilities, |mover| *mover.abilities());
        let place = (self.spawn)(player, &self.world, &abilities)?;
        let mover = Mover::new(place.space, Body::new(place.pos), abilities);
        Some(mover.expect(POSSIBLE))
    }

    /// The steps and commands of one player that can happen in this tick.
    fn act(&mut self, who: usize) {
        let session = &mut self.sessions[who];
        let Some(player) = session.player().filter(|_| !session.is_over()) else {
            return;
        };
        session.walk.begin_tick();
        loop {
            let walk = &mut self.sessions[who].walk;
            let next = walk.next_command().map(|command| usize::from(command.kind));
            let is_for_mods = next
                .and_then(|kind| self.commands.get(kind))
                .is_some_and(|(_, own)| own.is_none());
            // Everything after it has to wait, too, or it would happen in the wrong order.
            if is_for_mods && !self.mods.has_time(&self.settings) {
                break;
            }
            let Some(next) = walk.next() else {
                break;
            };
            match next {
                Next::Command(command) => {
                    let number = command.number;
                    let result = self.run(player, &command);
                    self.sessions[who].answer(Answer { number, result });
                }
                Next::Step(input) => {
                    let World { grid, players, .. } = &mut self.world;
                    let mover = players.get_mut(player).expect("they are connected");
                    mover.step(grid, input);
                }
            }
        }
    }

    fn run(&mut self, player: PlayerId, command: &Command) -> Result<(), Refusal> {
        let kind = usize::from(command.kind);
        let (name, native) = self.commands.get_mut(kind).ok_or(Refusal::Unknown)?;
        if !(self.settings.allowed)(player, name) {
            return Err(Refusal::Forbidden);
        }
        let target = command.target;
        let mover = self.world.players.get(player).expect("they are connected");
        if target.is_some_and(|target| !mover.reaches(&target)) {
            return Err(Refusal::OutOfReach);
        }
        let caller = Caller { player, target };
        let (world, settings, content) = (&mut self.world, &self.settings, &command.content[..]);
        let result = match native {
            Some(handler) => {
                let limits = self.mods.limits(settings);
                let result = world.transact(limits, |to| handler(to, &caller, content));
                (result.map(|((), changes)| changes)).map_err(|Failure(reason)| reason)
            }
            None => (self.mods.command(world, settings, name, &caller, content))
                .ok_or(Refusal::Unknown)?,
        };
        let changes = result.map_err(|reason| Refusal::Failed(shorten(reason)))?;
        self.note(changes);
        Ok(())
    }

    fn forget_gone(&mut self) {
        for session in self.sessions.extract_if(.., |session| session.is_over()) {
            if let Some(player) = session.player() {
                self.world.players.leave(player);
                if let Some(storage) = &mut self.storage {
                    storage.save.note_player(player);
                }
            }
        }
    }
}
