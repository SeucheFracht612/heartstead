//! Mods: finding them, bringing them into an order, and working out what they define.
//!
//! Everything except [`read`] works on texts in memory. Whatever is wrong with a mod becomes a
//! [`Problem`] that names the file, the line, and the field. The engine knows no mod by name.

mod access;
mod choice;
mod content;
mod fields;
mod manifest;
mod merge;
mod numbers;
mod order;
mod player;
mod problem;
mod resolve;
#[cfg(feature = "wasm")]
pub mod sandbox;
mod source;
mod state;
mod value;
mod watch;
pub mod worldgen;

pub use access::{Lookup, Plain, PlainKind};
pub use choice::{Choice, Chosen};
pub use content::{Content, Field, Mod, Origin, Setting};
pub use numbers::{FieldId, KnownField, KnownMaterial, Numbers};
pub use order::Reason;
pub use problem::{Problem, Problems};
pub use source::{Module, Source, read};
pub use state::{Owner, State, StateField, Visible};
pub use value::{Kind, Value};
pub use watch::{Stamp, stamp};
