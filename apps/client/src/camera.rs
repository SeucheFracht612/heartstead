//! Where the player looks, and what that means for the camera and for walking.

use std::f32::consts::{FRAC_PI_2, TAU};

use glam::{DVec2, DVec3};
use hs_core::pos::{InSpace, VoxelPos, WORLD_LIMIT};
use hs_render::{Camera, Point};

/// A direction, in radians.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look {
    /// 0 is along -z, and a quarter turn to the right along +x.
    pub yaw: f32,
    /// Above the horizon.
    pub pitch: f32,
}

impl Look {
    /// Turns to the right and up. It cannot look further up than straight up.
    pub fn turn(&mut self, right: f32, up: f32) {
        self.yaw = (self.yaw + right).rem_euclid(TAU);
        self.pitch = (self.pitch + up).clamp(-FRAC_PI_2, FRAC_PI_2);
    }

    /// The direction along x and z in which somebody walks who wants to go this far to the right
    /// and forward. 127 is full speed, and two directions at once are not faster.
    pub fn toward(self, right: f64, forward: f64) -> [i8; 2] {
        let (sin, cos) = f64::from(self.yaw).sin_cos();
        let way = DVec2::new(cos, sin) * right + DVec2::new(sin, -cos) * forward;
        let way = way.clamp_length_max(1.0) * 127.0;
        [way.x, way.y].map(|n| n.round() as i8)
    }

    /// A camera at some place that looks there. `fov` is the vertical field of view.
    pub fn camera(self, eyes: InSpace<DVec3>, fov: f32) -> Camera {
        Camera {
            space: eyes.space,
            at: point(eyes.pos),
            yaw: self.yaw,
            pitch: self.pitch,
            fov,
        }
    }
}

/// A position as a voxel, and what is left inside of it.
pub struct Voxel {
    pub voxel: VoxelPos,
    /// From 0 to 1. Only at the upper edge of the world, it can be 1.
    pub inside: DVec3,
}

impl Voxel {
    /// The picture may be slightly behind the player, so this also takes positions beyond the edge
    /// of the world, and moves them there.
    pub fn of(at: DVec3) -> Self {
        let end = WORLD_LIMIT as f64;
        let voxel = (at.floor()).clamp(DVec3::splat(-end), DVec3::splat(end - 1.0));
        let [x, y, z] = voxel.to_array().map(|n| n as i64);
        Self {
            voxel: VoxelPos::new(x, y, z).expect("it was moved into the world"),
            inside: (at - voxel).clamp(DVec3::ZERO, DVec3::ONE),
        }
    }
}

/// The same for the renderer.
pub fn point(at: DVec3) -> Point {
    let Voxel { voxel, inside } = Voxel::of(at);
    Point {
        voxel,
        offset: inside.as_vec3(),
    }
}

#[cfg(test)]
mod tests {
    use hs_core::rng::{Rng, Seed};

    use super::*;

    #[test]
    fn walks_where_it_looks() {
        let looking = |yaw: f32| Look { yaw, pitch: -1.0 };
        for (yaw, forward, right) in [
            (0.0, [0, -127], [127, 0]),
            (FRAC_PI_2, [127, 0], [0, 127]),
            (2.0 * FRAC_PI_2, [0, 127], [-127, 0]),
        ] {
            // Looking down does not make it slower.
            assert_eq!(looking(yaw).toward(0.0, 1.0), forward);
            assert_eq!(looking(yaw).toward(0.0, -1.0), forward.map(|n: i8| -n));
            assert_eq!(looking(yaw).toward(1.0, 0.0), right);
            assert_eq!(looking(yaw).toward(0.0, 0.0), [0, 0]);
        }
        assert_eq!(looking(0.0).toward(1.0, 1.0), [90, -90]);
    }

    #[test]
    fn walks_into_the_middle_of_the_picture() {
        let mut rng = Rng::new(Seed(1));
        for _ in 0..1000 {
            let look = Look {
                yaw: rng.unit_f32() * TAU,
                pitch: 0.0,
            };
            let direction = look.camera(eyes(DVec3::ZERO), 1.0).direction();
            let [x, z] = look.toward(0.0, 1.0).map(|n| f32::from(n) / 127.0);
            assert!((direction.x - x).abs() < 0.01 && (direction.z - z).abs() < 0.01);
        }
    }

    #[test]
    fn cannot_look_over_its_own_shoulder() {
        let mut look = Look::default();
        look.turn(-1.0, 10.0);
        assert_eq!(look.pitch, FRAC_PI_2);
        assert!((look.yaw - (TAU - 1.0)).abs() < 1e-5);
        look.turn(0.0, -10.0);
        assert_eq!(look.pitch, -FRAC_PI_2);
    }

    fn eyes(pos: DVec3) -> InSpace<DVec3> {
        InSpace {
            space: hs_core::pos::SpaceId::DEFAULT,
            pos,
        }
    }

    #[test]
    fn a_point_is_where_it_should_be_even_beyond_the_edge() {
        let end = WORLD_LIMIT as f64;
        let mut rng = Rng::new(Seed(2));
        for _ in 0..10_000 {
            let mut along = || match rng.below(3) {
                0 => {
                    end * f64::from(rng.below(3) as i32 - 1) + f64::from(rng.unit_f32()) * 4.0 - 2.0
                }
                1 => f64::from(rng.unit_f32()) * 4.0 - 2.0,
                _ => f64::from(rng.below(9)) - 4.0,
            };
            let at = DVec3::new(along(), along(), along());
            let Point { voxel, offset } = point(at);
            assert!(offset.min_element() >= 0.0 && offset.max_element() <= 1.0);
            let voxel = DVec3::from([voxel.x(), voxel.y(), voxel.z()].map(|n| n as f64));
            let expected = at.clamp(DVec3::splat(-end), DVec3::splat(end));
            let found = voxel + offset.as_dvec3();
            assert!(found.distance(expected) < 1e-6, "{at} became {found}");
        }
    }
}
