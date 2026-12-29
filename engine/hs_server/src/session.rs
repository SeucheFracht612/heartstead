//! One client, as the server sees it.

use hs_core::{
    id::{Name, PlayerId},
    pos::{ChunkPos, InSpace},
};
use hs_net::{
    connection::{Closed, Connection, Kind},
    message::{self, Answer, BadMessage, MAX_COMMAND, ToClient, ToServer, VERSION, You},
};
use hs_sim::movement::{Abilities, Target};
use hs_world::encode::Codec;

use crate::{
    copy::{ClientCopy, View},
    server::Settings,
    transaction::World,
    walk::{BadSteps, Walk},
};

pub struct Session {
    connection: Box<dyn Connection>,
    /// Who has introduced themselves, but has no place in the world yet.
    arriving: Option<PlayerId>,
    /// `None` until they have one.
    player: Option<PlayerId>,
    last_number: u64,
    /// Go out with the next update.
    answers: Vec<Answer>,
    /// The same for commands that the client does not know yet.
    new_commands: Vec<Name>,
    pub copy: ClientCopy,
    pub walk: Walk<Command>,
    /// How far the player wants to see, and how far up and down. `None` until they say so.
    pub sight: Option<(u8, u8)>,
    /// What the client knows about what its player can do.
    abilities: Option<Abilities>,
    is_over: bool,
}

/// Something that a player wants to happen.
#[derive(Debug)]
pub struct Command {
    pub number: u64,
    pub kind: u16,
    pub target: Option<Target>,
    pub content: Vec<u8>,
}

/// Why a session ends.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum End {
    #[error(transparent)]
    Gone(#[from] Closed),
    #[error(transparent)]
    Bad(#[from] BadMessage),
    #[error("version {0} does not fit to version {VERSION} of the server")]
    Version(u32),
    #[error("a client has to introduce itself first")]
    Unknown,
    #[error("a client cannot introduce itself twice")]
    Twice,
    #[error("this player is already here")]
    Taken,
    #[error("steps have to be quick messages, and nothing else can be one")]
    Kind,
    #[error(transparent)]
    Steps(#[from] BadSteps),
    #[error("the number of a command was not the next one")]
    Number,
}

impl Session {
    pub fn new(connection: Box<dyn Connection>) -> Self {
        Self {
            connection,
            arriving: None,
            player: None,
            last_number: 0,
            answers: Vec::new(),
            new_commands: Vec::new(),
            copy: ClientCopy::default(),
            walk: Walk::default(),
            sight: None,
            abilities: None,
            is_over: false,
        }
    }

    pub fn is_over(&self) -> bool {
        self.is_over
    }

    /// `None` until they have a place in the world.
    pub fn player(&self) -> Option<PlayerId> {
        self.player
    }

    /// Who waits for a place in the world. Until then, nothing else that they say is read.
    pub fn arriving(&self) -> Option<PlayerId> {
        self.arriving
    }

    pub fn introduce(&mut self, player: PlayerId) {
        self.arriving = Some(player);
    }

    pub fn let_in(&mut self) {
        self.player = self.arriving.take();
    }

    /// The next message that makes sense. It comes from a client that has introduced itself, or
    /// is just doing so.
    ///
    /// Nothing is read from a client that does not read what it gets. So answers cannot pile up.
    pub fn receive(&mut self) -> Result<Option<ToServer>, End> {
        if self.arriving.is_some() || !self.connection.has_room() {
            return Ok(None);
        }
        let Some((kind, bytes)) = self.connection.receive()? else {
            return Ok(None);
        };
        let message = message::read(&bytes)?;
        if (kind == Kind::Quick) != matches!(message, ToServer::Steps { .. }) {
            return Err(End::Kind);
        }
        match (&message, self.player) {
            (ToServer::Hello { version, .. }, _) if *version != VERSION => {
                return Err(End::Version(*version));
            }
            (ToServer::Hello { .. }, Some(_)) => return Err(End::Twice),
            (ToServer::Hello { .. }, None) | (_, Some(_)) => {}
            (_, None) => return Err(End::Unknown),
        }
        if let ToServer::Command {
            number, content, ..
        } = &message
        {
            if content.len() > MAX_COMMAND {
                return Err(BadMessage::TooLarge.into());
            }
            if self.last_number.checked_add(1) != Some(*number) {
                return Err(End::Number);
            }
            self.last_number = *number;
        }
        Ok(Some(message))
    }

    pub fn answer(&mut self, answer: Answer) {
        self.answers.push(answer);
    }

    /// Only for a client that has been welcomed.
    pub fn add_commands(&mut self, names: impl Iterator<Item = Name>) {
        self.new_commands.extend(names);
    }

    pub fn send(&mut self, message: &ToClient) {
        let sent = self
            .connection
            .send(Kind::Reliable, message::write(message));
        if let Err(error) = sent {
            // There was room, so the client is gone.
            tracing::debug!(player = ?self.player, %error, "cannot send");
            self.is_over = true;
        }
    }

    /// What the client can see depends on where its player is.
    pub fn look_around(&mut self, world: &World) {
        let player = self.player.and_then(|player| world.players.get(player));
        if let (Some(player), Some((radius, height))) = (player, self.sight) {
            let at = player.voxel();
            self.copy.look(View {
                center: InSpace {
                    space: at.space,
                    pos: at.pos.chunk(),
                },
                radius,
                height,
            });
        }
    }

    /// Tells the client everything that is new, if the connection has room for it.
    ///
    /// `can_be_loaded` tells whether a chunk that is not loaded might be one day.
    pub fn send_update(
        &mut self,
        world: &World,
        codec: &mut Codec,
        settings: &Settings,
        can_be_loaded: impl Fn(InSpace<ChunkPos>) -> bool,
    ) {
        let Some(player) = self.player.filter(|_| self.connection.has_room()) else {
            return;
        };
        let mover = world.players.get(player).expect("they are connected");
        let abilities = Some(*mover.abilities());
        let you = You {
            step: self.walk.done(),
            space: mover.space(),
            body: *mover.body(),
            abilities: abilities.filter(|_| abilities != self.abilities),
        };
        self.abilities = abilities;
        let mut update = (self.copy).update(you, world, codec, settings, can_be_loaded);
        update.answers = std::mem::take(&mut self.answers);
        update.commands = std::mem::take(&mut self.new_commands);
        self.send(&ToClient::Update(Box::new(update)));
    }

    /// Ends the session. The client learns the reason if it is still there.
    pub fn end(&mut self, end: End) {
        tracing::debug!(player = ?self.player, reason = %end, "session ended");
        if !matches!(end, End::Gone(_)) {
            self.send(&ToClient::Goodbye(end.to_string()));
        }
        self.connection.close();
        self.is_over = true;
    }
}
