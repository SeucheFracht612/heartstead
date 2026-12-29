//! One client, as the server sees it.

use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace},
};
use hs_net::{
    connection::{Closed, Connection, Kind},
    message::{self, Answer, BadMessage, MAX_COMMAND, ToClient, ToServer, VERSION},
};
use hs_world::encode::Codec;

use crate::{copy::ClientCopy, server::Settings, transaction::World};

pub struct Session {
    connection: Box<dyn Connection>,
    /// `None` until the client has introduced itself.
    player: Option<PlayerId>,
    last_number: Option<u64>,
    /// Go out with the next update.
    answers: Vec<Answer>,
    pub copy: ClientCopy,
    is_over: bool,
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
    #[error("quick messages are not expected")]
    Quick,
    #[error("the number of a command was not higher than the one before")]
    Number,
}

impl Session {
    pub fn new(connection: Box<dyn Connection>) -> Self {
        Self {
            connection,
            player: None,
            last_number: None,
            answers: Vec::new(),
            copy: ClientCopy::default(),
            is_over: false,
        }
    }

    pub fn is_over(&self) -> bool {
        self.is_over
    }

    /// The next message that makes sense, and who sent it.
    ///
    /// Nothing is read from a client that does not read what it gets. So answers cannot pile up.
    pub fn receive(&mut self) -> Result<Option<(PlayerId, ToServer)>, End> {
        if !self.connection.has_room() {
            return Ok(None);
        }
        let Some((kind, bytes)) = self.connection.receive()? else {
            return Ok(None);
        };
        if kind != Kind::Reliable {
            return Err(End::Quick);
        }
        let message = message::read(&bytes)?;
        let player = match (&message, self.player) {
            (ToServer::Hello { version, .. }, _) if *version != VERSION => {
                return Err(End::Version(*version));
            }
            (ToServer::Hello { player, .. }, None) => *player,
            (ToServer::Hello { .. }, Some(_)) => return Err(End::Twice),
            (_, player) => player.ok_or(End::Unknown)?,
        };
        self.player = Some(player);
        if let ToServer::Command {
            number, content, ..
        } = &message
        {
            if content.len() > MAX_COMMAND {
                return Err(BadMessage::TooLarge.into());
            }
            if self.last_number.is_some_and(|last| *number <= last) {
                return Err(End::Number);
            }
            self.last_number = Some(*number);
        }
        Ok(Some((player, message)))
    }

    pub fn answer(&mut self, answer: Answer) {
        self.answers.push(answer);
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
        if self.player.is_none() || !self.connection.has_room() {
            return;
        }
        let mut update = self.copy.update(world, codec, settings, can_be_loaded);
        update.answers = std::mem::take(&mut self.answers);
        self.send(&ToClient::Update(update));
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
