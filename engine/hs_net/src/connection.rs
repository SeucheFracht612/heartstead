//! What every kind of connection has in common.

/// How a message travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Arrives, in the order in which it was sent.
    Reliable,
    /// May get lost, and may overtake others. At most [`MAX_QUICK`] bytes.
    Quick,
}

/// Fits into one packet on practically every network.
pub const MAX_QUICK: usize = 1200;

/// One end of a connection between a client and a server.
///
/// Dropping it closes the connection.
pub trait Connection: Send {
    /// Whether another reliable message can be sent now.
    ///
    /// There is room while less than the capacity of the connection is on its way. A single
    /// message may exceed what is left.
    fn has_room(&self) -> bool;

    fn send(&mut self, kind: Kind, message: Vec<u8>) -> Result<(), SendError>;

    /// The next message that has arrived, if any. After the other side has closed the connection,
    /// this first returns what is still on its way.
    fn receive(&mut self) -> Result<Option<(Kind, Vec<u8>)>, Closed>;

    /// Closes the connection. What was sent before still arrives.
    fn close(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("too much is already on its way")]
    Full,
    #[error("a quick message can have at most {MAX_QUICK} bytes")]
    TooLarge,
    #[error(transparent)]
    Closed(#[from] Closed),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the connection is closed")]
pub struct Closed;
