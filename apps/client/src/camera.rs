//! A camera that flies freely. A placeholder until players can walk.

use std::f32::consts::{FRAC_PI_2, TAU};

use glam::DVec3;
use hs_core::pos::{InSpace, SpaceId, VoxelPos, WORLD_LIMIT};
use hs_render::{Camera, Point};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flyer {
    pub voxel: InSpace<VoxelPos>,
    /// The position inside the voxel, from 0 up to but not including 1.
    pub offset: DVec3,
    pub yaw: f32,
    pub pitch: f32,
    /// Metres per second.
    pub speed: f64,
}

impl Flyer {
    pub fn new(voxel: VoxelPos) -> Self {
        Self {
            voxel: InSpace {
                space: SpaceId::DEFAULT,
                pos: voxel,
            },
            offset: DVec3::splat(0.5),
            yaw: 0.0,
            pitch: 0.0,
            speed: 10.0,
        }
    }

    /// Turns by some radians to the right and up. It cannot look further up than straight up.
    pub fn turn(&mut self, right: f32, up: f32) {
        self.yaw = (self.yaw + right).rem_euclid(TAU);
        self.pitch = (self.pitch + up).clamp(-FRAC_PI_2, FRAC_PI_2);
    }

    /// Flies for some seconds. `direction` is right, up, and forward, each from -1 to 1. Up is
    /// always straight up, wherever the camera looks. Stops at the edge of the world.
    pub fn fly(&mut self, direction: DVec3, seconds: f64) {
        let (sin, cos) = f64::from(self.yaw).sin_cos();
        let right = DVec3::new(cos, 0.0, sin);
        let forward = DVec3::new(sin, 0.0, -cos);
        let along = right * direction.x + DVec3::Y * direction.y + forward * direction.z;
        let way = along.clamp_length_max(1.0) * self.speed * seconds;

        let pos = self.voxel.pos;
        let (x, dx) = step(pos.x(), self.offset.x + way.x);
        let (y, dy) = step(pos.y(), self.offset.y + way.y);
        let (z, dz) = step(pos.z(), self.offset.z + way.z);
        if let Ok(voxel) = VoxelPos::new(x, y, z) {
            self.voxel.pos = voxel;
            self.offset = DVec3::new(dx, dy, dz);
        }
    }

    pub fn camera(&self, fov: f32) -> Camera {
        Camera {
            space: self.voxel.space,
            at: Point {
                voxel: self.voxel.pos,
                offset: self.offset.as_vec3(),
            },
            yaw: self.yaw,
            pitch: self.pitch,
            fov,
        }
    }
}

/// Splits a position into a voxel inside the world and what is left, from 0 up to but not
/// including 1. Everything outside the world ends up at its edge.
fn step(voxel: i64, offset: f64) -> (i64, f64) {
    let last = 1.0f64.next_down();
    let whole = offset.floor();
    let target = voxel.saturating_add(whole as i64);
    if target < -WORLD_LIMIT {
        (-WORLD_LIMIT, 0.0)
    } else if target >= WORLD_LIMIT {
        (WORLD_LIMIT - 1, last)
    } else {
        // A tiny step below 0 can round up to 1.
        (target, (offset - whole).min(last))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn at(x: i64, y: i64, z: i64) -> Flyer {
        Flyer::new(VoxelPos::new(x, y, z).unwrap())
    }

    /// How far it is from the corner of a voxel. Exact enough near that voxel.
    fn from(flyer: &Flyer, x: i64, y: i64, z: i64) -> DVec3 {
        let pos = flyer.voxel.pos;
        let whole = [pos.x() - x, pos.y() - y, pos.z() - z];
        DVec3::from_array(whole.map(|n| n as f64)) + flyer.offset
    }

    #[test]
    fn flies_where_it_looks() {
        for (yaw, forward) in [(0.0, DVec3::NEG_Z), (FRAC_PI_2, DVec3::X)] {
            let mut flyer = at(5, 6, 7);
            flyer.yaw = yaw;
            // Looking down does not slow it down or make it sink.
            flyer.pitch = -1.0;
            flyer.fly(DVec3::Z, 2.0);
            let moved = from(&flyer, 5, 6, 7) - DVec3::splat(0.5);
            assert!(moved.distance(forward * 20.0) < 1e-5, "{moved}");
        }
        let mut flyer = at(0, 0, 0);
        flyer.fly(DVec3::new(1.0, 0.0, 0.0), 1.0);
        assert!(from(&flyer, 0, 0, 0).distance(DVec3::new(10.5, 0.5, 0.5)) < 1e-5);
        flyer.fly(DVec3::new(0.0, -1.0, 0.0), 1.0);
        assert!(from(&flyer, 0, 0, 0).distance(DVec3::new(10.5, -9.5, 0.5)) < 1e-5);
    }

    #[test]
    fn two_directions_at_once_are_not_faster() {
        let mut flyer = at(0, 0, 0);
        flyer.fly(DVec3::ONE, 1.0);
        let distance = from(&flyer, 0, 0, 0).distance(DVec3::splat(0.5));
        assert!((distance - 10.0).abs() < 1e-5, "{distance}");
    }

    #[test]
    fn many_small_steps_are_as_exact_at_the_edge_as_at_the_origin() {
        let far = WORLD_LIMIT - 1000;
        for (x, z) in [(0, 0), (far, -far)] {
            let mut flyer = at(x, 0, z);
            for _ in 0..10_000 {
                flyer.fly(DVec3::new(1.0, 0.0, 0.0), 0.001);
            }
            let moved = from(&flyer, x, 0, z);
            assert!(
                moved.distance(DVec3::new(100.5, 0.5, 0.5)) < 1e-4,
                "{moved}"
            );
        }
    }

    #[test]
    fn stops_at_the_edge_and_can_turn_back() {
        let mut flyer = at(WORLD_LIMIT - 2, 0, 0);
        flyer.speed = 1e12;
        flyer.fly(DVec3::X, 1.0);
        assert_eq!(flyer.voxel.pos.x(), WORLD_LIMIT - 1);
        flyer.speed = 1.0;
        flyer.fly(DVec3::NEG_X, 1.5);
        assert_eq!(flyer.voxel.pos.x(), WORLD_LIMIT - 2);
        flyer.speed = 1e12;
        flyer.fly(DVec3::NEG_X, 1.0);
        assert_eq!(flyer.voxel.pos.x(), -WORLD_LIMIT);
        assert_eq!((flyer.voxel.pos.y(), flyer.voxel.pos.z()), (0, 0));
    }

    #[test]
    fn cannot_look_over_its_own_shoulder() {
        let mut flyer = at(0, 0, 0);
        flyer.turn(-1.0, 10.0);
        assert_eq!(flyer.pitch, FRAC_PI_2);
        assert!((flyer.yaw - (TAU - 1.0)).abs() < 1e-5);
        flyer.turn(0.0, -10.0);
        assert_eq!(flyer.pitch, -FRAC_PI_2);
    }

    proptest! {
        #[test]
        fn never_ends_up_in_an_illegal_place(
            start in prop::array::uniform3(-WORLD_LIMIT..WORLD_LIMIT),
            steps in prop::collection::vec(
                (prop::array::uniform3(-1.0f64..1.0), 0.0f64..10.0, 0.0f64..1e10, -9f32..9.0),
                1..50,
            ),
        ) {
            let mut flyer = at(start[0], start[1], start[2]);
            for (direction, seconds, speed, turn) in steps {
                flyer.speed = speed;
                flyer.turn(turn, turn);
                flyer.fly(direction.into(), seconds);
                let inside = flyer.offset.to_array().iter().all(|n| (0.0..1.0).contains(n));
                prop_assert!(inside, "{}", flyer.offset);
            }
        }
    }

    #[test]
    fn reaches_the_edge_even_if_it_would_land_exactly_on_it() {
        let mut flyer = at(WORLD_LIMIT - 1, 0, 0);
        flyer.speed = 0.5;
        flyer.fly(DVec3::X, 1.0);
        assert_eq!(flyer.voxel.pos.x(), WORLD_LIMIT - 1);
        assert!(flyer.offset.x > 0.999, "{}", flyer.offset);
    }

    #[test]
    fn a_step_too_small_to_measure_does_not_leave_the_voxel() {
        let mut flyer = at(0, 0, 0);
        flyer.offset = DVec3::ZERO;
        flyer.fly(DVec3::NEG_X, 1e-30);
        assert_eq!(flyer.voxel.pos.x(), -1);
        assert!(flyer.offset.x < 1.0);
    }
}
