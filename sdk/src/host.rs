//! The functions of the engine. Both versions have the same functions and do the same: one calls
//! the engine from inside its sandbox, the other one is for tests of a mod.

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod sandbox;

#[cfg(not(target_arch = "wasm32"))]
pub use native::*;
#[cfg(target_arch = "wasm32")]
pub use sandbox::*;
