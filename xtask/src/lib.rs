//! What the project commands and some tests need: knowing the workspace, and building mods.

mod mods;
mod play;
mod workspace;

pub use mods::{MOD_TARGET, build_mods};
pub use play::play;
pub use workspace::{Dep, Package, packages};
