//! Foundations shared by every engine crate: positions, identity, time, randomness, and
//! background jobs.
//!
//! This crate knows nothing about voxels, mods, or rendering, and depends on no other engine
//! crate.

pub mod budget;
pub mod hash;
pub mod id;
pub mod jobs;
pub mod pos;
pub mod rng;
pub mod time;
