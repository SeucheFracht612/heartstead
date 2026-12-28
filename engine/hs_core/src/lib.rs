//! Foundations shared by every engine crate: positions, identity, time, and randomness.
//!
//! This crate knows nothing about voxels, mods, or rendering, and depends on no other engine
//! crate.

pub mod id;
pub mod pos;
pub mod rng;
pub mod time;
