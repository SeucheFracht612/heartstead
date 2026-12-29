//! What several tests need.

#![allow(dead_code, reason = "not every test needs everything")]

use glam::DVec3;
use hs_core::pos::{ChunkPos, InSpace, LocalPos};
use hs_sim::movement::{Abilities, Body, Mover};

pub const ABILITIES: Abilities = Abilities {
    width: 0.625,
    height: 1.75,
    crouched_height: 1.25,
    eyes: 1.625,
    speed: 5.0,
    sprint_speed: 8.0,
    crouch_speed: 2.0,
    ground_acceleration: 60.0,
    air_acceleration: 12.0,
    gravity: 28.0,
    jump_speed: 8.4,
    max_fall: 60.0,
    step: 0.5625,
    mantle: 1.6875,
    mantle_speed: 4.5,
    reach: 5.0,
    flying: None,
};

pub fn mover(at: InSpace<DVec3>) -> Mover {
    Mover::new(at.space, Body::new(at.pos), ABILITIES).unwrap()
}

/// The place in the middle of a chunk.
pub fn middle(chunk: InSpace<ChunkPos>) -> InSpace<DVec3> {
    let voxel = chunk.pos.voxel(LocalPos::new(16, 16, 16).unwrap());
    let pos = [voxel.x(), voxel.y(), voxel.z()].map(|n| n as f64);
    InSpace {
        space: chunk.space,
        pos: pos.into(),
    }
}
