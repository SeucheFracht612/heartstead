//! What happens in the world as time passes.
//!
//! Servers and clients run the same code, so a client can calculate ahead what the server will
//! say. For that, everything here has to give the same result on every machine, down to the last
//! bit: no functions like `sin`, whose results differ between machines, and no time or randomness
//! from outside.

mod mantle;
pub mod movement;
