//! The functions of the engine for generators. As for game code, both versions do the same.
//!
//! If the engine ends a call, these functions never return.

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod sandbox;

#[cfg(not(target_arch = "wasm32"))]
pub use native::*;
#[cfg(target_arch = "wasm32")]
pub use sandbox::*;
