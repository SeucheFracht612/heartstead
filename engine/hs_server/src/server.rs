//! The world, everyone who is connected to it, and the commands that can change it.

use std::{fmt, time::Duration};

use hs_core::{
    id::{Name, PlayerId},
    pos::{ChunkPos, InSpace},
    time::Ticks,
};
use hs_net::{
    connection::Connection,
    message::{Answer, Refusal, ToClient, ToServer, View},
};
use hs_world::{
    chunk::Chunk,
    encode::Codec,
    grid::{ChunkChange, Snapshot},
};

use crate::{
    session::Session,
    transaction::{Transaction, World, WriteError},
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
            allowed: Box::new(|_, _| true),
        }
    }
}

/// Who sent a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caller {
    pub player: PlayerId,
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

/// Owns the world. Nothing else can change it.
pub struct Server {
    world: World,
    settings: Settings,
    commands: Vec<(Name, Handler)>,
    sessions: Vec<Session>,
    /// Whose messages are read first in the next tick.
    first: usize,
    codec: Codec,
}

impl Server {
    pub fn new(world: World, settings: Settings) -> Self {
        Self {
            codec: Codec::new(world.grid.max_refined()),
            world,
            settings,
            commands: Vec::new(),
            sessions: Vec::new(),
            first: 0,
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

    /// Adds a client, which still has to introduce itself.
    pub fn connect(&mut self, connection: Box<dyn Connection>) {
        self.sessions.push(Session::new(connection));
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    /// Moves the world ahead by one tick.
    pub fn tick(&mut self) {
        self.read_messages();
        self.world.time = self.world.time + Ticks(1);
        for session in &mut self.sessions {
            session.send_update(&self.world, &mut self.codec, &self.settings);
        }
        self.sessions.retain(|session| !session.is_over());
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

    /// Loads a chunk, or replaces it as a whole.
    pub fn insert_chunk(&mut self, at: InSpace<ChunkPos>, chunk: Chunk) {
        self.world.grid.insert(at, chunk);
        for session in &mut self.sessions {
            session.copy.note_loaded(at);
        }
    }

    /// Unloads a chunk. It disappears for all clients.
    pub fn remove_chunk(&mut self, at: InSpace<ChunkPos>) -> Option<Snapshot> {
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
            for session in &mut self.sessions {
                session.copy.note_changed(change.at, &change.voxels);
            }
        }
    }

    fn read_messages(&mut self) {
        let count = self.sessions.len();
        self.first += 1;
        for turn in 0..count {
            let who = (self.first + turn) % count;
            for _ in 0..self.settings.messages_per_tick {
                match self.sessions[who].receive() {
                    Ok(None) => break,
                    Ok(Some((player, message))) => self.handle(who, player, message),
                    Err(end) => {
                        self.sessions[who].end(end);
                        break;
                    }
                }
            }
        }
        self.sessions.retain(|session| !session.is_over());
    }

    fn handle(&mut self, who: usize, player: PlayerId, message: ToServer) {
        match message {
            ToServer::Hello { .. } => {
                let commands = self.commands.iter().map(|(name, _)| name.clone());
                let welcome = ToClient::Welcome {
                    time: self.world.time,
                    commands: commands.collect(),
                    max_refined: self.world.grid.max_refined() as u32,
                };
                self.sessions[who].send(&welcome);
            }
            ToServer::Look(view) => self.sessions[who].copy.look(View {
                radius: view.radius.min(self.settings.max_radius),
                height: view.height.min(self.settings.max_height),
                ..view
            }),
            ToServer::Command {
                number,
                kind,
                content,
            } => {
                let result = self.run(player, kind, &content);
                self.sessions[who].answer(Answer { number, result });
            }
        }
    }

    fn run(&mut self, player: PlayerId, kind: u16, content: &[u8]) -> Result<(), Refusal> {
        let command = self.commands.get_mut(usize::from(kind));
        let (name, handler) = command.ok_or(Refusal::Unknown)?;
        if !(self.settings.allowed)(player, name) {
            return Err(Refusal::Forbidden);
        }
        let caller = Caller { player };
        let run = |transaction: &mut Transaction| handler(transaction, &caller, content);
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
}

/// The most bytes that a handler can tell the player when it fails.
const MAX_REASON: usize = 1024;
