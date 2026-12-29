//! Where the eyes of the picture are, while the player moves in steps and is sometimes corrected.

use glam::DVec3;
use hs_core::pos::{InSpace, SpaceId};
use hs_sim::movement::Mover;

/// After this many seconds, about a third of a sudden movement is left to do for the picture.
const DELAY: f64 = 0.05;
/// If the player is suddenly further away than this, the picture jumps there. In metres.
const LARGEST: f64 = 2.0;

/// Follows a player without ever jumping, except over large distances.
///
/// Nothing that is calculated may depend on this. It is only for the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Smooth {
    space: SpaceId,
    /// The eyes before the last step, and after it.
    eyes: [DVec3; 2],
    /// How high the feet were after it.
    feet: f64,
    on_ground: bool,
    /// How far the picture is away from the eyes, because something happened suddenly.
    rest: DVec3,
}

impl Smooth {
    pub fn new(player: &Mover) -> Self {
        Self {
            space: player.space(),
            eyes: [player.eyes(); 2],
            feet: player.body().at.y,
            on_ground: player.body().on_ground,
            rest: DVec3::ZERO,
        }
    }

    /// Call this after every step.
    pub fn stepped(&mut self, player: &Mover) {
        let (body, eyes) = (player.body(), player.eyes());
        // Whoever stays on the ground gets over a ledge at once, and so do the eyes when somebody
        // crouches. Falling, jumping, and climbing take time anyway.
        let stays = self.on_ground && body.on_ground;
        let real = if stays { 0.0 } else { body.at.y - self.feet };
        let sudden = DVec3::Y * (eyes.y - self.eyes[1].y - real);
        *self = Self {
            eyes: [self.eyes[1] + sudden, eyes],
            feet: body.at.y,
            on_ground: body.on_ground,
            rest: self.rest - sudden,
            ..*self
        };
    }

    /// Call this after everything else that may have moved the player.
    pub fn corrected(&mut self, player: &Mover) {
        let sudden = player.eyes() - self.eyes[1];
        let rest = self.rest - sudden;
        let near = player.space() == self.space && rest.length() <= LARGEST;
        *self = match near {
            true => Self {
                eyes: self.eyes.map(|eyes| eyes + sudden),
                rest,
                ..Self::new(player)
            },
            false => Self::new(player),
        };
    }

    /// Lets some seconds pass.
    pub fn advance(&mut self, seconds: f64) {
        self.rest *= (-seconds / DELAY).exp();
    }

    /// The eyes of the picture. `share` is how much of the time until the next step has passed.
    pub fn eyes(&self, share: f64) -> InSpace<DVec3> {
        let [before, after] = self.eyes;
        InSpace {
            space: self.space,
            pos: before.lerp(after, share) + self.rest,
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::dvec3;
    use hs_core::{
        pos::{ChunkPos, LocalPos, MicroPos, VoxelPos},
        rng::{Rng, Seed},
    };
    use hs_sim::movement::{Abilities, Body, Input, STEP};
    use hs_world::{
        chunk::Chunk,
        grid::{Grid, Rules},
        material::MaterialId,
    };

    use super::*;

    const ABILITIES: Abilities = Abilities {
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
    const STONE: MaterialId = MaterialId(1);
    /// In metres.
    const ROUNDING: f64 = 1e-9;

    fn here<T>(pos: T) -> InSpace<T> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos,
        }
    }

    fn player(at: DVec3) -> Mover {
        Mover::new(SpaceId::DEFAULT, Body::new(at), ABILITIES).unwrap()
    }

    /// A long path along x, in which every voxel is up to half a metre higher or lower than the
    /// one before it.
    fn bumpy(rng: &mut Rng) -> Grid {
        let mut grid = Grid::new(Rules::all_solid(LocalPos::COUNT));
        for x in 0..8 {
            for y in -1..=1 {
                let material = if y < 0 { STONE } else { MaterialId::AIR };
                let at = here(ChunkPos::new(x, y, 0).unwrap());
                grid.insert(at, Chunk::uniform(material));
            }
        }
        let mut edit = grid.edit();
        for (x, z) in (4..256).flat_map(|x| (12..20).map(move |z| (x, z))) {
            let height = [0, 8][rng.below(2) as usize];
            for index in 0..height * 256 {
                let at = here(VoxelPos::new(x, 0, z).unwrap());
                let micro = MicroPos::from_index(index).unwrap();
                edit.set_micro(at, micro, STONE).unwrap();
            }
        }
        edit.commit();
        grid
    }

    #[test]
    fn the_picture_stays_calm_on_a_bumpy_path() {
        let mut rng = Rng::new(Seed(1));
        let grid = bumpy(&mut rng);
        let mut player = player(dvec3(2.0, 0.0, 16.0));
        let mut smooth = Smooth::new(&player);
        const PICTURE: f64 = 1.0 / 144.0;
        let (mut due, mut sharpest, mut shown) = (0.0, 0.0f64, smooth.eyes(0.0).pos);
        let mut slowest = f64::INFINITY;
        for picture in 0..144 * 25 {
            due += PICTURE / STEP;
            while due >= 1.0 {
                due -= 1.0;
                let input = Input {
                    toward: [127, 0],
                    sprint: true,
                    // Crouching moves the eyes, too.
                    crouch: picture % 600 > 500,
                    ..Input::default()
                };
                let before = player.eyes();
                player.step(&grid, input);
                smooth.stepped(&player);
                sharpest = sharpest.max((player.eyes() - before).y.abs());
            }
            smooth.advance(PICTURE);
            let eyes = smooth.eyes(due).pos;
            let way = eyes - shown;
            assert!(way.y.abs() < 0.1, "it jumps by {} m", way.y);
            assert!(eyes.distance(player.eyes()) < 0.7, "it is far away");
            // Without gaps in the direction in which the player goes.
            if (144..144 * 10).contains(&picture) && !player.body().crouched {
                slowest = slowest.min(way.x);
            }
            shown = eyes;
        }
        assert!(sharpest > 0.49, "there was nothing to smooth");
        assert!(player.body().at.x > 100.0);
        // At 2 m/s, while getting up again.
        assert!(slowest > 1.9 * PICTURE, "it stopped: {slowest}");
    }

    #[test]
    fn jumping_and_falling_are_shown_as_they_are() {
        let mut grid = Grid::new(Rules::all_solid(LocalPos::COUNT));
        for (y, material) in [(-1, STONE), (0, MaterialId::AIR)] {
            let at = here(ChunkPos::new(0, y, 0).unwrap());
            grid.insert(at, Chunk::uniform(material));
        }
        let mut player = player(dvec3(16.0, 3.0, 16.0));
        let mut smooth = Smooth::new(&player);
        for step in 0..240 {
            let before = player.eyes();
            player.step(
                &grid,
                Input {
                    jump: step > 120,
                    ..Input::default()
                },
            );
            smooth.stepped(&player);
            for share in [0.0, 0.5, 1.0] {
                let expected = before.lerp(player.eyes(), share);
                assert!(smooth.eyes(share).pos.distance(expected) < ROUNDING);
            }
        }
    }

    #[test]
    fn a_correction_fades_but_a_long_way_is_a_jump() {
        let at = dvec3(1.0, 2.0, 3.0);
        for (way, space, jumps) in [
            (dvec3(0.5, -0.5, 1.0), 0, false),
            (dvec3(0.0, 2.5, 0.0), 0, true),
            (DVec3::ZERO, 1, true),
            (dvec3(0.5, -0.5, 1.0), 1, true),
        ] {
            let mut smooth = Smooth::new(&player(at - dvec3(0.1, 0.1, 0.0)));
            smooth.stepped(&player(at));
            // In the middle of a step.
            let old = smooth.eyes(0.3).pos;
            let body = Body::new(at + way);
            let moved = Mover::new(SpaceId(space), body, ABILITIES).unwrap();
            smooth.corrected(&moved);
            let distance = |smooth: &Smooth| smooth.eyes(0.3).pos.distance(moved.eyes());
            assert_eq!(smooth.eyes(0.3).space, SpaceId(space));
            if jumps {
                assert!(distance(&smooth) < ROUNDING);
                continue;
            }
            assert!(smooth.eyes(0.3).pos.distance(old) < ROUNDING);
            let distance = |smooth: &Smooth| smooth.eyes(1.0).pos.distance(moved.eyes());
            let whole = distance(&smooth);
            smooth.advance(0.1);
            assert!(distance(&smooth) < whole * 0.2);
            smooth.advance(0.4);
            assert!(distance(&smooth) < 0.001);
        }
    }

    #[test]
    fn many_small_corrections_in_a_row_end_in_a_jump() {
        let mut smooth = Smooth::new(&player(DVec3::ZERO));
        for step in 1..=100 {
            let moved = player(DVec3::X * f64::from(step));
            smooth.corrected(&moved);
            let away = smooth.eyes(1.0).pos.distance(moved.eyes());
            assert!(away <= LARGEST, "{away}");
        }
    }
}
