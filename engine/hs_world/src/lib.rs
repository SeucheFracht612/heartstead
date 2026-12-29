//! The voxel world in memory: chunks, microvoxels, and fluid.
//!
//! This crate stores and finds things. It does not know what a material is called or how it
//! behaves, and it does not decide who may change what.

mod bricks;
pub mod chunk;
pub mod encode;
pub mod grid;
pub mod material;
mod packed;
pub mod raycast;
pub mod sweep;
#[cfg(test)]
mod testing;
