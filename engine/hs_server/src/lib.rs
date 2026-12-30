//! The server: it owns the world, decides about every change, and keeps the clients up to date.
//!
//! It does not know what any command means. Handlers are registered from outside.

mod access;
mod beginning;
mod copy;
mod loader;
mod memory;
mod mods;
mod pace;
mod players;
mod save;
mod server;
mod session;
mod thread;
mod transaction;
mod walk;
#[cfg(feature = "wasm")]
mod wasm;

pub use access::{Access, Person, Shape, inside, voxel};
pub use beginning::{Beginning, generator};
pub use hs_persist::{OpenError, SaveError, Saved};
pub use loader::Unmade;
pub use memory::{ChunkState, MAX_CHUNK_STATE, Memory, MemoryError, Subject};
pub use mods::{Call, Change, Code, Fault, Handlers, ModStatus, Mods};
pub use pace::{Due, MAX_CATCH_UP, Pace};
pub use players::Players;
pub use save::{About, Broken, Save, UsedMod};
pub use server::{BadCommands, Caller, Failure, Permission, Server, Settings};
pub use thread::{Report, ServerThread};
pub use transaction::{Changes, Limits, Transaction, World, WriteError};
