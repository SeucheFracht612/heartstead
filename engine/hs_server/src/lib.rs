//! The server: it owns the world, decides about every change, and keeps the clients up to date.
//!
//! It does not know what any command means. Handlers are registered from outside.

mod access;
mod copy;
mod loader;
mod memory;
mod mods;
mod pace;
mod players;
mod server;
mod session;
mod thread;
mod transaction;
mod walk;
#[cfg(feature = "wasm")]
mod wasm;

pub use access::{Access, Person, Plain, PlainKind, Shape, voxel};
pub use memory::{FieldId, Memory, MemoryError};
pub use mods::{Call, Change, Code, Fault, Handlers, ModStatus, Mods};
pub use pace::{Due, MAX_CATCH_UP, Pace};
pub use players::Players;
pub use server::{BadCommands, Caller, Failure, Permission, Server, Settings};
pub use thread::ServerThread;
pub use transaction::{Limits, Transaction, World, WriteError};
