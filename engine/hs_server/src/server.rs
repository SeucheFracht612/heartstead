//! The world, everyone who is connected to it, and the commands that can change it.

use std::{fmt, sync::Arc, time::Duration};

use hs_core::{
    id::{Name, PlayerId},
    jobs::JobPool,
    pos::{ChunkPos, InSpace},
    time::Ticks,
};
use hs_net::{
    connection::Connection,
    message::{Answer, Refusal, ToClient, ToServer},
};
use hs_sim::movement::{Mover, Target};
use hs_world::{
    chunk::Chunk,
    encode::Codec,
    grid::{ChunkChange, Snapshot},
};

use crate::{
    loader::Loader,
    session::{Command, End, Session},
    transaction::{Transaction, World, WriteError},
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

type Handler = Box<dyn FnMut(&mut Transaction, &Caller, &[u8]) -> Result<(), Failure> + Send>;

type Spawn = Box<dyn FnMut(PlayerId) -> Mover + Send>;

/// Owns the world. Nothing else can change it.
pub struct Server {
    world: World,
    settings: Settings,
    spawn: Spawn,
    commands: Vec<(Name, Handler)>,
    sessions: Vec<Session>,
    /// Whose messages are read first in the next tick.
    first: usize,
    codec: Codec,
    loader: Option<Loader>,
}

impl Server {
    /// `spawn` decides where new players appear and what they can do.
    pub fn new(
        world: World,
        settings: Settings,
        spawn: impl FnMut(PlayerId) -> Mover + Send + 'static,
    ) -> Self {
        Self {
            spawn: Box::new(spawn),
            codec: Codec::new(world.grid.rules().clone()),
            world,
            settings,
            commands: Vec::new(),
            sessions: Vec::new(),
            first: 0,
            loader: None,
        }
    }

    /// Adds a command. The handler runs in a transaction, and failing takes back its changes.
    ///
    /// Clients that have already been welcomed do not hear of it.
    ///
    /// # Panics
    /// If there already is a command with this name, or if there are more than 65,536.
    pub fn register(
        &mut self,
        name: Name,
        handler: impl FnMut(&mut Transaction, &Caller, &[u8]) -> Result<(), Failure> + Send + 'static,
    ) {
        let taken = self.commands.iter().any(|(other, _)| *other == name);
        assert!(!taken, "the command {name} already exists");
        assert!(
            self.commands.len() <= usize::from(u16::MAX),
            "too many commands"
        );
        self.commands.push((name, Box::new(handler)));
    }

    /// From now on, loads all chunks that a player can see, and unloads those that nobody has been
    /// near for a while.
    ///
    /// `generate` makes chunks that nobody has changed yet, in the background. It has to make the
    /// same one every time, because only changed chunks are kept. If it returns nothing, panics,
    /// or makes more refined voxels than the world allows, the chunk stays unknown.
    pub fn load_with(
        &mut self,
        pool: &JobPool,
        generate: impl Fn(InSpace<ChunkPos>) -> Option<Chunk> + Send + Sync + 'static,
    ) {
        self.loader = Some(Loader::new(pool, Arc::new(generate), &self.world));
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
        self.play();
        for session in &mut self.sessions {
            session.look_around(&self.world);
        }
        if let Some(loader) = &mut self.loader {
            let (world, sessions) = (&mut self.world, &mut self.sessions[..]);
            loader.step(world, sessions, &mut self.codec, &self.settings, self.first);
        }
        self.world.time = self.world.time + Ticks(1);
        for session in &mut self.sessions {
            let can_be_loaded = |at| !(self.loader.as_ref()).is_none_or(|l| l.is_hopeless(at));
            session.send_update(&self.world, &mut self.codec, &self.settings, can_be_loaded);
        }
        self.forget_gone();
    }

    /// Changes the world, or leaves it alone if `run` fails. Clients hear of it in the next tick.
    pub fn transact<T, E: From<WriteError>>(
        &mut self,
        run: impl FnOnce(&mut Transaction) -> Result<T, E>,
    ) -> Result<T, E> {
        let (result, changes) = self.world.transact(self.settings.max_edits, run)?;
        self.note(changes);
        Ok(result)
    }

    /// Loads a chunk, or replaces it as a whole. This counts as a change.
    pub fn insert_chunk(&mut self, at: InSpace<ChunkPos>, chunk: Chunk) {
        self.world.grid.insert(at, chunk);
        if let Some(loader) = &mut self.loader {
            loader.note_changed(at);
        }
        for session in &mut self.sessions {
            session.copy.note_loaded(at);
        }
    }

    /// Unloads a chunk. It disappears for all clients, and all changes in it are lost. If chunks
    /// are loaded automatically, a new one may take its place.
    pub fn remove_chunk(&mut self, at: InSpace<ChunkPos>) -> Option<Snapshot> {
        if let Some(loader) = &mut self.loader {
            loader.forget(at);
        }
        let removed = self.world.grid.remove(at)?;
        for session in &mut self.sessions {
            session.copy.note_unloaded(at);
        }
        Some(removed)
    }

    /// Remembers for every client what is out of date now.
    fn note(&mut self, changes: Vec<ChunkChange>) {
        for mut change in changes {
            change.voxels.sort_unstable();
            change.voxels.dedup();
            if let Some(loader) = &mut self.loader {
                loader.note_changed(change.at);
            }
            for session in &mut self.sessions {
                session.copy.note_changed(change.at, &change.voxels);
            }
        }
    }

    /// Every player does what they have sent. They take turns in being first.
    fn play(&mut self) {
        let count = self.sessions.len();
        self.first += 1;
        for turn in 0..count {
            let who = (self.first + turn) % count;
            self.read_messages(who);
            self.act(who);
        }
        self.forget_gone();
    }

    fn read_messages(&mut self, who: usize) {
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
                if self.world.players.get(player).is_some() {
                    return Err(End::Taken);
                }
                self.world.players.insert(player, (self.spawn)(player));
                session.introduce(player);
                let commands = self.commands.iter().map(|(name, _)| name.clone());
                session.send(&ToClient::Welcome {
                    time: self.world.time,
                    commands: commands.collect(),
                    max_refined: self.world.grid.rules().max_refined as u32,
                });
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

    /// The steps and commands of one player that can happen in this tick.
    fn act(&mut self, who: usize) {
        let session = &mut self.sessions[who];
        let Some(player) = session.player().filter(|_| !session.is_over()) else {
            return;
        };
        session.walk.begin_tick();
        while let Some(next) = self.sessions[who].walk.next() {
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
        let (name, handler) = self.commands.get_mut(kind).ok_or(Refusal::Unknown)?;
        if !(self.settings.allowed)(player, name) {
            return Err(Refusal::Forbidden);
        }
        let target = command.target;
        let mover = self.world.players.get(player).expect("they are connected");
        if target.is_some_and(|target| !mover.reaches(&target)) {
            return Err(Refusal::OutOfReach);
        }
        let caller = Caller { player, target };
        let run = |transaction: &mut Transaction| handler(transaction, &caller, &command.content);
        match self.world.transact(self.settings.max_edits, run) {
            Ok(((), changes)) => {
                self.note(changes);
                Ok(())
            }
            Err(Failure(mut reason)) => {
                reason.truncate(reason.floor_char_boundary(MAX_REASON));
                Err(Refusal::Failed(reason))
            }
        }
    }

    fn forget_gone(&mut self) {
        for session in self.sessions.extract_if(.., |session| session.is_over()) {
            if let Some(player) = session.player() {
                self.world.players.remove(player);
            }
        }
    }
}

/// The most bytes that a handler can tell the player when it fails.
const MAX_REASON: usize = 1024;
