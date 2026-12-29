//! Digging and placing, to try out changes of the world. Real tools will come from the game.
//!
//! Client and server use the same rules here. So what the client expects is what happens, unless
//! somebody else was faster.

use glam::DVec3;
use hs_client::Change;
use hs_core::pos::{InSpace, MICRO_SIZE, MicroPos, VoxelPos};
use hs_server::{Failure, Transaction};
use hs_sim::movement::{Mover, Target};
use hs_world::{
    chunk::Solid,
    grid::Grid,
    material::MaterialId,
    raycast::{Ray, RayEnd},
    sweep::Aabb,
};

/// How much a tool changes at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// A cube with edges of 1, 2, 4, or 8 microvoxels.
    Cube(u8),
    Voxel,
    /// A rough hole of [`RADIUS`]. Nothing can be placed with this.
    Hole,
}

pub const SIZES: [Size; 6] = [
    Size::Cube(1),
    Size::Cube(2),
    Size::Cube(4),
    Size::Cube(8),
    Size::Voxel,
    Size::Hole,
];

/// How far the hole goes at least, in metres.
pub const RADIUS: f32 = 3.0;

/// What the player points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aim {
    /// What would be dug.
    pub dig: Target,
    /// Where something would be placed, unless that is outside the world.
    pub place: Option<Target>,
    pub material: MaterialId,
}

/// Finds out what the player points at, if it is within their reach. The eyes are those of the
/// picture, so that it is always exactly in the middle.
pub fn aim(
    grid: &Grid,
    player: &Mover,
    eyes: InSpace<DVec3>,
    direction: DVec3,
    size: Size,
) -> Option<Aim> {
    /// How far the picture can be away from the player.
    const BEHIND: f64 = 4.0;
    let range = player.abilities().reach + BEHIND;
    let ray = Ray::new(eyes.pos, direction, range).ok()?;
    let RayEnd::Hit(hit) = grid.raycast(eyes.space, &ray, |_| true) else {
        return None;
    };
    let voxel = [hit.voxel.x(), hit.voxel.y(), hit.voxel.z()];
    let micro = hit.micro.unwrap_or_else(|| {
        let inside = ray.point(hit.distance) - DVec3::from(voxel.map(|n| n as f64));
        let last = MICRO_SIZE as f64 - 1.0;
        let cell = inside * MICRO_SIZE as f64;
        let [x, y, z] = cell.to_array().map(|n| n.floor().clamp(0.0, last) as u8);
        MicroPos::new(x, y, z).expect("it is inside the voxel")
    });
    let target = |at: VoxelPos, micro: MicroPos| Target {
        at: InSpace {
            space: eyes.space,
            pos: at,
        },
        micro: (size != Size::Voxel).then_some(micro),
    };
    let dig = target(hit.voxel, micro);
    // One microvoxel further towards the player.
    let beside = hit.face.and_then(|face| {
        let cell = [micro.x(), micro.y(), micro.z()].map(i64::from);
        let normal = face.normal();
        let [x, y, z] = [0, 1, 2].map(|i| cell[i] + normal[i]);
        let size = MICRO_SIZE;
        let at = (hit.voxel).offset(x.div_euclid(size), y.div_euclid(size), z.div_euclid(size))?;
        let [x, y, z] = [x, y, z].map(|n| n.rem_euclid(size) as u8);
        Some(target(at, MicroPos::new(x, y, z)?))
    });
    player.reaches(&dig).then_some(Aim {
        dig,
        place: beside,
        material: hit.material,
    })
}

/// The part of a voxel that a tool changes. Cubes only lie at multiples of their size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    at: InSpace<VoxelPos>,
    low: [u8; 3],
    edge: u8,
}

impl Part {
    /// `None` for holes, and if the target does not fit to the size.
    pub fn of(target: &Target, size: Size) -> Option<Self> {
        match (size, target.micro) {
            (Size::Voxel, None) => Some(Self::voxel(target)),
            (Size::Cube(edge), Some(micro)) => Some(Self {
                at: target.at,
                low: [micro.x(), micro.y(), micro.z()].map(|n| n - n % edge),
                edge,
            }),
            _ => None,
        }
    }

    /// The whole voxel of a target.
    pub fn voxel(target: &Target) -> Self {
        Self {
            at: target.at,
            low: [0; 3],
            edge: MICRO_SIZE as u8,
        }
    }

    pub fn bounds(&self) -> Aabb {
        let pos = self.at.pos;
        let voxel = DVec3::from([pos.x(), pos.y(), pos.z()].map(|n| n as f64));
        let size = MICRO_SIZE as f64;
        let min = voxel + DVec3::from(self.low.map(f64::from)) / size;
        Aabb {
            min,
            max: min + f64::from(self.edge) / size,
        }
    }

    fn micros(&self) -> impl Iterator<Item = MicroPos> + use<> {
        let Self { low, edge, .. } = *self;
        let along = move |axis: usize| low[axis]..low[axis] + edge;
        along(1).flat_map(move |y| {
            along(2).flat_map(move |z| along(0).filter_map(move |x| MicroPos::new(x, y, z)))
        })
    }

    /// Everything that has to change to dig this part, or to fill what is empty in it. `None` if
    /// nobody knows what is there.
    pub fn changes(&self, grid: &Grid, material: MaterialId) -> Option<Vec<Change>> {
        let digs = material == MaterialId::AIR;
        let is_due = |old: MaterialId| (old == MaterialId::AIR) != digs;
        let solid = grid.cell(self.at)?.solid;
        let whole = i64::from(self.edge) == MICRO_SIZE;
        Some(match solid {
            Solid::Whole(old) if !is_due(old) => vec![],
            Solid::Whole(_) if whole => vec![Change::Voxel(self.at, material)],
            Solid::Refined { .. } if whole && digs => vec![Change::Voxel(self.at, material)],
            _ => (self.micros())
                .filter(|micro| match solid {
                    Solid::Whole(_) => true,
                    Solid::Refined { brick, .. } => is_due(brick.get(*micro)),
                })
                .map(|micro| Change::Micro(self.at, micro, material))
                .collect(),
        })
    }
}

/// Carries out changes on the server.
pub fn apply(transaction: &mut Transaction, changes: &[Change]) -> Result<(), Failure> {
    for change in changes {
        match *change {
            Change::Voxel(at, material) => transaction.set(at, material)?,
            Change::Micro(at, micro, material) => transaction.set_micro(at, micro, material)?,
        };
    }
    Ok(())
}

/// The middle of the hole around a microvoxel, and how far it goes at least. Both are in metres.
/// The hole itself is up to the mod.
pub fn hole(center: VoxelPos, micro: MicroPos) -> (DVec3, f64) {
    let voxel = DVec3::from([center.x(), center.y(), center.z()].map(|n| n as f64));
    let cell = DVec3::from([micro.x(), micro.y(), micro.z()].map(f64::from));
    (voxel + (cell + 0.5) / MICRO_SIZE as f64, RADIUS.into())
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use hs_core::{
        pos::{ChunkPos, SpaceId},
        rng::{Rng, Seed},
    };
    use hs_server::{Server, Settings, World};
    use hs_sim::movement::Abilities;
    use hs_world::{
        chunk::{Brick, Chunk},
        grid::{DEFAULT_MAX_REFINED, Rules},
    };

    use super::*;
    use crate::testing::player_at;

    const STONE: MaterialId = MaterialId(1);
    const DIRT: MaterialId = MaterialId(2);

    fn here<T>(pos: T) -> InSpace<T> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos,
        }
    }

    fn voxel(x: i64, y: i64, z: i64) -> InSpace<VoxelPos> {
        here(VoxelPos::new(x, y, z).unwrap())
    }

    fn cube(reach: i64) -> impl Iterator<Item = (i64, i64, i64)> {
        let all = move || -reach..=reach;
        all().flat_map(move |x| all().flat_map(move |y| all().map(move |z| (x, y, z))))
    }

    /// A small world without anything in it.
    fn server() -> Server {
        let mut world = World::new(Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED)));
        for (x, y, z) in cube(1) {
            let at = here(ChunkPos::new(x, y, z).unwrap());
            world.grid.insert(at, Chunk::uniform(MaterialId::AIR));
        }
        let abilities = *player(DVec3::ZERO).abilities();
        Server::new(world, Settings::default(), abilities, |_, _, _| None)
    }

    fn material(grid: &Grid, at: InSpace<VoxelPos>, micro: MicroPos) -> MaterialId {
        match grid.cell(at).unwrap().solid {
            Solid::Whole(material) => material,
            Solid::Refined { brick, .. } => brick.get(micro),
        }
    }

    fn micros() -> impl Iterator<Item = MicroPos> {
        (0..MicroPos::COUNT).filter_map(MicroPos::from_index)
    }

    /// Whole voxels, empty ones, and mixtures of both, in a space of 12 m.
    fn rubble(server: &mut Server, rng: &mut Rng) {
        let done: Result<_, Failure> = server.transact(|change| {
            for (x, y, z) in cube(6) {
                match rng.below(8) {
                    0 => _ = change.set(voxel(x, y, z), STONE)?,
                    1 => {
                        let edge = [1, 4, 8][rng.below(3) as usize];
                        let full: Vec<_> = (0..4096).map(|_| rng.below(3) == 0).collect();
                        let cells: Vec<_> = micros()
                            .map(|m| [m.x(), m.y(), m.z()].map(|n| usize::from(n / edge)))
                            .map(|[x, y, z]| match full[x + y * 16 + z * 256] {
                                true => STONE,
                                false => MaterialId::AIR,
                            })
                            .collect();
                        change.set_brick(
                            voxel(x, y, z),
                            MaterialId::AIR,
                            Brick::from_cells(&cells),
                        )?;
                    }
                    _ => {}
                }
            }
            Ok(())
        });
        done.unwrap();
    }

    fn player(eyes: DVec3) -> Mover {
        let mut player = player_at(here(eyes));
        let feet = eyes - DVec3::Y * player.abilities().eyes;
        player.place(here(feet)).unwrap();
        player
    }

    #[test]
    fn it_points_at_the_first_solid_thing_and_the_empty_place_before_it() {
        let mut rng = Rng::new(Seed(1));
        let mut server = server();
        rubble(&mut server, &mut rng);
        let grid = &server.world().grid;
        let (mut hits, mut misses, mut inside) = (0, 0, 0);
        for _ in 0..5000 {
            let mut along = || f64::from(rng.unit_f32()) * 10.0 - 5.0;
            let eyes = DVec3::new(along(), along(), along());
            let (yaw, up) = (along() * TAU, along() / 5.0);
            let direction = DVec3::new(yaw.sin(), up, yaw.cos()).normalize();
            let size = SIZES[rng.below(6) as usize];
            let found = aim(grid, &player(eyes), here(eyes), direction, size);

            // The same in tiny steps. They can miss a corner that the ray only grazes.
            let solid = |point: DVec3| {
                let cell = ((point - point.floor()) * 16.0).to_array().map(|n| n as u8);
                let [x, y, z] = point.floor().to_array().map(|n| n as i64);
                let micro = MicroPos::new(cell[0], cell[1], cell[2]).unwrap();
                material(grid, voxel(x, y, z), micro) != MaterialId::AIR
            };
            const TINY: f64 = 1.0 / 256.0;
            const STEPS: i32 = 9 * 256;
            let first = (0..STEPS).find(|i| solid(eyes + direction * TINY * f64::from(*i)));
            let Some(Aim { dig, place, .. }) = found else {
                misses += 1;
                let nearest = first.map_or(9.0, |i| f64::from(i) * TINY);
                assert!(
                    nearest > player(eyes).abilities().reach - 0.1,
                    "it is only {nearest} m away"
                );
                continue;
            };
            hits += 1;
            assert_eq!(dig.micro.is_none(), size == Size::Voxel);
            let bounds = |target: &Target| {
                let part = match target.micro {
                    Some(_) => Part::of(target, Size::Cube(1)),
                    None => Part::of(target, Size::Voxel),
                };
                part.unwrap().bounds()
            };
            let gap = |target: &Target, point: DVec3| {
                let Aabb { min, max } = bounds(target);
                (min - point).max(point - max).max_element()
            };
            // Nothing solid comes before the first place where the ray touches the target.
            let last = first.unwrap_or(STEPS);
            let touches = |i: i32| gap(&dig, eyes + direction * TINY * f64::from(i)) < TINY;
            assert!((0..=last + 1).any(touches), "it points at something else");
            let solid = |micro| material(grid, dig.at, micro) != MaterialId::AIR;
            assert!(dig.micro.map_or_else(|| micros().any(solid), solid));
            if first == Some(0) {
                inside += 1;
                assert_eq!(place, None, "there is no side from which it was hit");
            }
            if let Some(Target { at, micro }) = place {
                let empty = |micro| material(grid, at, micro) == MaterialId::AIR;
                assert!(micro.map_or_else(|| micros().any(empty), empty));
                let (a, b) = (bounds(&dig), bounds(&place.unwrap()));
                let apart = (a.min - b.max).max(b.min - a.max).max_element();
                assert!(apart <= 0.0, "it is not beside it");
            }
        }
        assert!(
            hits > 2000 && misses > 50 && inside > 100,
            "{hits}, {misses}, {inside}"
        );
    }

    #[test]
    fn the_player_has_to_reach_it_wherever_the_picture_is_seen_from() {
        let mut rng = Rng::new(Seed(4));
        let mut server = server();
        rubble(&mut server, &mut rng);
        let grid = &server.world().grid;
        let everywhere = Abilities {
            reach: 100.0,
            ..*player(DVec3::ZERO).abilities()
        };
        let (mut near, mut far) = (0, 0);
        for _ in 0..5000 {
            let mut some = |most: f64| (f64::from(rng.unit_f32()) * 2.0 - 1.0) * most;
            let [eyes, direction] = [5.0, 1.0].map(|n| DVec3::new(some(n), some(n), some(n)));
            // The picture can lag behind by up to 2 m.
            let away = DVec3::new(some(1.1), some(1.1), some(1.1));
            let player = player(eyes + away);
            let giant = Mover::new(player.space(), *player.body(), everywhere).unwrap();
            let size = SIZES[rng.below(6) as usize];
            let aim = |player| aim(grid, player, here(eyes), direction, size);
            let expected = aim(&giant).filter(|aim| player.reaches(&aim.dig));
            assert_eq!(aim(&player), expected);
            near += u32::from(expected.is_some());
            far += u32::from(expected.is_none() && aim(&giant).is_some());
        }
        assert!(near > 2000 && far > 200, "{near} {far}");
    }

    #[test]
    fn it_only_changes_what_belongs_to_the_part() {
        let mut rng = Rng::new(Seed(2));
        let mut server = server();
        rubble(&mut server, &mut rng);
        let mut wholes = 0;
        for _ in 0..600 {
            let mut along = || i64::from(rng.below(5)) - 2;
            let at = voxel(along(), along(), along());
            let size = SIZES[rng.below(5) as usize];
            let target = Target {
                at,
                micro: match size {
                    Size::Voxel => None,
                    _ => MicroPos::from_index(rng.below(4096) as usize),
                },
            };
            let new = [MaterialId::AIR, DIRT][rng.below(2) as usize];
            let part = Part::of(&target, size).unwrap();
            let before = server.world().grid.chunk(here(at.pos.chunk())).unwrap();
            let before = before.clone();
            let changes = part.changes(&server.world().grid, new).unwrap();
            let is_whole = matches!(server.world().grid.cell(at).unwrap().solid, Solid::Whole(_));
            if size == Size::Voxel && (is_whole || new == MaterialId::AIR) {
                assert!(changes.len() <= 1, "a single change is enough");
            }
            wholes += usize::from(matches!(changes[..], [Change::Voxel(..)]));
            let done: Result<_, Failure> = server.transact(|change| apply(change, &changes));
            done.unwrap();

            let mut old = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
            old.insert(here(at.pos.chunk()), before);
            let mut changed = 0;
            for micro in micros() {
                let belongs = match (size, target.micro) {
                    (Size::Cube(edge), Some(middle)) => {
                        [micro.x(), micro.y(), micro.z()].map(|n| n / edge)
                            == [middle.x(), middle.y(), middle.z()].map(|n| n / edge)
                    }
                    _ => true,
                };
                let was = material(&old, at, micro);
                let expected = match (belongs, new) {
                    (true, MaterialId::AIR) => MaterialId::AIR,
                    (true, _) if was == MaterialId::AIR => new,
                    _ => was,
                };
                changed += usize::from(expected != was);
                assert_eq!(material(&server.world().grid, at, micro), expected);
            }
            let whole = matches!(changes[..], [Change::Voxel(..)]);
            assert!(whole && changed > 0 || changes.len() == changed);
        }
        assert!(wholes > 20, "{wholes}");
        let unknown = Target {
            at: voxel(1000, 0, 0),
            micro: None,
        };
        let part = Part::of(&unknown, Size::Voxel).unwrap();
        assert_eq!(part.changes(&server.world().grid, DIRT), None);
    }

    #[test]
    fn a_part_has_the_size_of_its_tool() {
        let micro = MicroPos::new(13, 6, 1);
        let target = |micro| Target {
            at: voxel(-1, 2, 3),
            micro,
        };
        for (edge, low) in [
            (1, [13, 6, 1]),
            (2, [12, 6, 0]),
            (4, [12, 4, 0]),
            (8, [8, 0, 0]),
        ] {
            let part = Part::of(&target(micro), Size::Cube(edge)).unwrap();
            let Aabb { min, max } = part.bounds();
            let expected = DVec3::new(-1.0, 2.0, 3.0) + DVec3::from(low.map(f64::from)) / 16.0;
            assert_eq!((min, max), (expected, expected + f64::from(edge) / 16.0));
        }
        let part = Part::of(&target(None), Size::Voxel).unwrap();
        let min = DVec3::new(-1.0, 2.0, 3.0);
        assert_eq!(
            part.bounds(),
            Aabb {
                min,
                max: min + 1.0
            }
        );
        // A size and a target that do not fit together.
        assert_eq!(Part::of(&target(None), Size::Cube(4)), None);
        assert_eq!(Part::of(&target(micro), Size::Voxel), None);
        assert_eq!(Part::of(&target(micro), Size::Hole), None);
    }
}
