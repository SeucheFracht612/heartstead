//! Terrain to test the engine with: hills, caves, and areas with microvoxels. The real generators
//! will be mods.

use hs_core::{
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, SpaceId},
    rng::{Rng, Seed},
};
use hs_render::Color;
use hs_world::{
    chunk::{Brick, Chunk},
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
};

/// The same terrain starts again after this many metres upwards, so that there is something to
/// see at every edge of the world.
const LAYER: i64 = 256;
/// How far each layer reaches down.
const BOTTOM: i64 = 32;

const GRASS: MaterialId = MaterialId(1);
const DIRT: MaterialId = MaterialId(2);
pub const STONE: MaterialId = MaterialId(3);
const ORE: MaterialId = MaterialId(4);
const GRAVEL: MaterialId = MaterialId(5);

/// The name and colour of each material.
pub const MATERIALS: [(&str, Color); 6] = [
    ("air", Color([0, 0, 0])),
    ("grass", Color([106, 150, 74])),
    ("dirt", Color([128, 98, 68])),
    ("stone", Color([128, 128, 132])),
    ("ore", Color([200, 130, 50])),
    ("gravel", Color([160, 150, 135])),
];

/// The same chunk every time.
pub fn generate(at: InSpace<ChunkPos>) -> Option<Chunk> {
    if at.space != SpaceId::DEFAULT {
        return None;
    }
    let origin = at.pos.origin();
    // From the lowest layer of the hills.
    let low = (origin.y() + BOTTOM).rem_euclid(LAYER) - BOTTOM;
    if low >= 64 {
        return Some(Chunk::uniform(MaterialId::AIR));
    }

    let ground = Ground::new(origin.x(), origin.z());
    let caves = Caves::new([origin.x(), low, origin.z()]);
    let mut solids = vec![MaterialId::AIR; LocalPos::COUNT];
    for (index, solid) in solids.iter_mut().enumerate() {
        let (x, y, z) = (index % 32, index / 1024, index / 32 % 32);
        let depth = ground.heights[z][x].floor() as i64 - 1 - (low + y as i64);
        if depth < 0 || caves.contains(x, y, z) && !ground.is_rough(x, z) {
            continue;
        }
        *solid = match depth {
            0 => GRASS,
            1..4 => DIRT,
            _ => STONE,
        };
        if *solid == STONE {
            let lump = [
                origin.x() + x as i64,
                origin.y() + y as i64,
                origin.z() + z as i64,
            ];
            let [x, y, z] = lump.map(|n| n.div_euclid(3));
            if Seed(7).at(x, y, z).below(90) == 0 {
                *solid = ORE;
            }
        }
    }

    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    grid.insert(at, Chunk::from_solids(&solids));
    let mut edit = grid.edit();
    let mut rng = Seed(8).at(at.pos.x(), low, at.pos.z());
    for (x, z) in (0..1024).map(|i| (i % 32, i / 32)) {
        if !ground.is_rough(x, z) {
            continue;
        }
        let tops = ground.rough_tops(x, z, &mut rng);
        let least = tops.iter().copied().min().unwrap_or(0).div_euclid(16);
        let most = tops.iter().copied().max().unwrap_or(0).div_euclid(16);
        for y in least.max(low)..=most.min(low + 31) {
            let local = LocalPos::new(x as u8, (y - low) as u8, z as u8);
            let pos = at.pos.voxel(local.expect("it is inside the chunk"));
            let brick = rough_brick(&tops, y);
            // At worst, this chunk has as many refined voxels as possible, and looks smoother.
            _ = edit.set_brick(
                InSpace {
                    pos,
                    space: at.space,
                },
                GRAVEL,
                brick,
            );
        }
    }
    edit.commit();
    grid.chunk(at).cloned()
}

/// The surface of the hills below one chunk.
struct Ground {
    /// At the corners of the voxels.
    heights: [[f64; 33]; 33],
    x: f64,
    z: f64,
}

impl Ground {
    fn new(x: i64, z: i64) -> Self {
        let (x, z) = (x as f64, z as f64);
        let height = |x: f64, z: f64| {
            let hills = (x / 61.0).sin() * 8.0 + (z / 47.0).cos() * 6.0;
            32.0 + hills + ((x + z) / 19.0).sin() * 2.0
        };
        let row = |j: usize| std::array::from_fn(|i| height(x + i as f64, z + j as f64));
        Self {
            heights: std::array::from_fn(row),
            x,
            z,
        }
    }

    /// Whether the ground consists of microvoxels here.
    fn is_rough(&self, x: usize, z: usize) -> bool {
        let (x, z) = (self.x + x as f64, self.z + z as f64);
        (x / 53.0 + 1.0).sin() * (z / 67.0 + 1.0).sin() > 0.6
    }

    /// The height of each column of microvoxels, in microvoxels.
    fn rough_tops(&self, x: usize, z: usize, rng: &mut Rng) -> [i64; 256] {
        std::array::from_fn(|index| {
            let along = |n: usize| (n as f64 + 0.5) / 16.0;
            let (u, v) = (along(index % 16), along(index / 16));
            let mix = |a: f64, b: f64, share: f64| a + (b - a) * share;
            let near = mix(self.heights[z][x], self.heights[z][x + 1], u);
            let far = mix(self.heights[z + 1][x], self.heights[z + 1][x + 1], u);
            (mix(near, far, v) * 16.0) as i64 + i64::from(rng.below(3))
        })
    }
}

/// The part of the rough ground that lies in one voxel.
fn rough_brick(tops: &[i64; 256], y: i64) -> Brick {
    let cells: Vec<_> = (0..MicroPos::COUNT)
        .map(|index| {
            let height = y * 16 + index as i64 / 256;
            match height < tops[index % 256] {
                true => GRAVEL,
                false => MaterialId::AIR,
            }
        })
        .collect();
    Brick::from_cells(&cells)
}

/// A network of tunnels.
struct Caves {
    /// The sine and cosine of each coordinate.
    waves: [[(f64, f64); 32]; 3],
}

impl Caves {
    fn new(low: [i64; 3]) -> Self {
        let wave = |low: i64, i: usize| ((low + i as i64) as f64 / 9.0).sin_cos();
        Self {
            waves: low.map(|low| std::array::from_fn(|i| wave(low, i))),
        }
    }

    fn contains(&self, x: usize, y: usize, z: usize) -> bool {
        let [(sin_x, cos_x), (sin_y, cos_y), (sin_z, cos_z)] =
            [self.waves[0][x], self.waves[1][y], self.waves[2][z]];
        sin_x * cos_y + sin_y * cos_z + sin_z * cos_x > 0.95
    }
}

#[cfg(test)]
mod tests {
    use hs_core::pos::VoxelPos;
    use hs_world::{chunk::Solid, grid::DEFAULT_MAX_REFINED};

    use super::*;
    use crate::scene::SITES;

    fn here(pos: ChunkPos) -> InSpace<ChunkPos> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos,
        }
    }

    #[test]
    fn it_has_something_of_everything_and_is_always_the_same() {
        let (mut refined, mut open, mut most) = (0, 0, 0);
        for x in 0..12 {
            for (y, z) in [(-1, 0), (0, 0), (1, 0), (0, 5), (1, 9)] {
                let at = here(ChunkPos::new(x, y, z).unwrap());
                let chunk = generate(at).unwrap();
                assert!(chunk == generate(at).unwrap(), "{at} is different");
                let count = chunk.refined().count();
                most = most.max(count);
                refined += count;
                // Caves in the lowest part, which is below all hills.
                if y == -1 {
                    let mut solids = vec![MaterialId::AIR; LocalPos::COUNT];
                    chunk.read_solids(&mut solids);
                    open += solids.iter().filter(|m| **m == MaterialId::AIR).count();
                    let known = solids.iter().all(|m| usize::from(m.0) < MATERIALS.len());
                    assert!(known, "a material has no colour");
                }
            }
        }
        assert!(refined > 1000 && open > 1000, "{refined} and {open}");
        assert!(most < DEFAULT_MAX_REFINED, "{most}");
        let elsewhere = InSpace {
            space: SpaceId(1),
            pos: ChunkPos::MIN,
        };
        assert!(generate(elsewhere).is_none());
    }

    #[test]
    fn every_site_is_in_the_open_but_close_to_something() {
        for (name, [x, y, z]) in SITES {
            let site = VoxelPos::new(x, y, z).unwrap();
            let solid = |up: i64| {
                let pos = site.offset(0, up, 0)?;
                let chunk = generate(here(pos.chunk())).unwrap();
                Some(!matches!(
                    chunk.cell(pos.local()).solid,
                    Solid::Whole(MaterialId::AIR)
                ))
            };
            assert_eq!(solid(0), Some(false), "{name}");
            let near = (-60..=60).filter_map(solid).any(|solid| solid);
            assert!(near, "{name}");
        }
        assert!(generate(here(VoxelPos::MAX.chunk())).is_some());
    }

    #[test]
    fn rough_ground_is_as_high_as_the_hills() {
        let mut found = 0;
        for x in 0..12 {
            let ground = Ground::new(x * 32, 0);
            for (i, k) in (0..1024).map(|i| (i % 32, i / 32)) {
                if !ground.is_rough(i, k) {
                    continue;
                }
                found += 1;
                let expected = ground.heights[k][i];
                let refined = |y: i64| {
                    let pos = VoxelPos::new(x * 32 + i as i64, y, k as i64).unwrap();
                    let chunk = generate(here(pos.chunk())).unwrap();
                    match chunk.cell(pos.local()).solid {
                        Solid::Whole(_) => None,
                        Solid::Refined { brick, .. } => {
                            let mut cells = (0..16).filter(|&y| {
                                brick.get(MicroPos::new(0, y, 0).unwrap()) != MaterialId::AIR
                            });
                            let top = cells.next_back()?;
                            Some(y as f64 + f64::from(top + 1) / 16.0)
                        }
                    }
                };
                // Generating a chunk takes a while, so only a few of them.
                if found % 500 == 0 {
                    let middle = expected.floor() as i64;
                    let top = (middle - 1..=middle + 1).filter_map(refined).next_back();
                    let above = top.expect("there is rough ground") - expected;
                    assert!((-0.1..0.3).contains(&above), "{above}");
                }
            }
        }
        assert!(found > 1000, "{found}");
    }
}
