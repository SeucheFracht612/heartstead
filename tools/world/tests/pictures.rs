//! Maps and sections, compared with every single voxel.

use std::{cell::RefCell, collections::BTreeMap, marker::PhantomData, path::Path, sync::Arc};

use heartstead::worldgen::{prelude::*, testing::Native};
use hs_core::{
    pos::{ChunkPos, VoxelPos, WORLD_LIMIT},
    rng::Seed,
};
use hs_mod::{
    Content,
    worldgen::{Code, Settings, Worldgen},
};
use hs_world::{chunk::Chunk, material::MaterialId};
use world_tool::picture::{Picture, Seen, View, map, section};

mod common;

/// A world, and the chunks that somebody has looked at.
struct World {
    worldgen: Worldgen,
    step: i64,
    seen: RefCell<BTreeMap<ChunkPos, Chunk>>,
}

impl World {
    fn new(trouble: &str, seed: u64, step: i64) -> Self {
        let content = common::lands(trouble);
        Self {
            worldgen: Worldgen::load(&content, Seed(seed), Settings::default()).unwrap(),
            step,
            seen: RefCell::default(),
        }
    }

    /// What stands at a place, or `None` outside of the world. From far away, only terrain.
    fn material(&self, [x, y, z]: [i64; 3]) -> Option<MaterialId> {
        let at = VoxelPos::new(x, y, z).ok()?;
        let mut seen = self.seen.borrow_mut();
        let chunk = seen.entry(at.chunk()).or_insert_with(|| match self.step {
            1 => self.worldgen.chunk(at.chunk()).unwrap(),
            _ => self.worldgen.terrain(at.chunk()).unwrap(),
        });
        Some(chunk.cell(at.local()).solid.material())
    }
}

#[test]
fn a_map_shows_the_highest_voxel_of_every_column() {
    let edge = WORLD_LIMIT - 20;
    for (seed, step, at) in [
        (1, 1, [0, 0, 0]),
        (2, 1, [-500, 70, 300]),
        (3, 1, [edge, 0, -edge]),
        (4, 2, [100, 0, 100]),
    ] {
        let world = World::new("nothing", seed, step);
        let view = View {
            at,
            size: 40 * step,
            step,
        };
        let map = map(&world.worldgen, view, 4);
        assert!(map.failures.is_empty());
        // Whole blocks of 32 samples, so that the wanted area is part of them.
        let ([x0, z0], width) = (map.low, map.width);
        for (low, count, at) in [(x0, width, at[0]), (z0, map.seen.len() / width, at[2])] {
            assert_eq!(low.rem_euclid(32 * step), 0);
            assert!(count.is_multiple_of(32) && count <= 96, "{count}");
            let high = low + count as i64 * step;
            assert!(low <= at - 20 * step && at + 20 * step <= high);
        }
        let mut grounds = 0;
        // It looks at 32 blocks above the wanted height. Some columns of this land never end.
        let block = 32 * step;
        let highest = (at[1].div_euclid(block) + 32) * block - step;
        // Not all of them, or it would take long.
        for (index, seen) in map.seen.iter().enumerate().step_by(59) {
            let [x, z] = [index % width, index / width].map(|n| n as i64 * step);
            let (x, z) = (x0 + x, z0 + z);
            let heights = (0..).map(|n| highest - n * step);
            let mut column = heights.map(|y| (y, world.material([x, y, z])));
            let expected = column.find(|(_, material)| *material != Some(MaterialId::AIR));
            let expected = match expected.unwrap() {
                (_, None) => Seen::Nothing,
                (height, Some(material)) => {
                    grounds += 1;
                    Seen::Voxel { material, height }
                }
            };
            assert_eq!(*seen, expected, "seed {seed}, {x}, {z}");
        }
        assert!(grounds > 20, "{grounds}");
    }
}

/// The land of the sandbox is there again every 256 m further up. From far away, that is less than
/// a block.
#[test]
fn a_map_from_far_away_shows_the_ground_and_not_what_is_above_it() {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&mods).unwrap();
    let content = Arc::new(Content::load(&[mods]).unwrap());
    let worldgen = Worldgen::load(&content, Seed(0), Settings::default()).unwrap();
    for step in [1, 4, 16] {
        let view = View {
            at: [0, 30, 0],
            size: 64 * step,
            step,
        };
        let map = map(&worldgen, view, 4);
        let (low, high) = map.heights().unwrap();
        assert!(
            -60 < low && low < high && high < 60,
            "{step}: {low} to {high}"
        );
        // Not the stone below it.
        let tops = ["grass", "gravel"].map(|name| content.find(&format!("sandbox:{name}")));
        let is_top = |seen: &&Seen| match seen {
            Seen::Voxel { material, .. } => tops.contains(&Some(*material)),
            Seen::Nothing | Seen::Missing => false,
        };
        let part = map.seen.iter().filter(is_top).count() * 100 / map.seen.len();
        assert!(part > 50, "{step}: only {part} % look like the surface");
    }
}

/// Flat ground, and more of it high above.
struct Two {
    rock: Material,
}

impl Generator for Two {
    fn start(start: &mut Start<Self>) -> heartstead::Result<Self> {
        start.terrain(|this, area| {
            area.fill(|[_, y, _], _| match y {
                ..0 | 496..544 => this.rock,
                _ => Material::AIR,
            });
            Ok(())
        });
        let rock = start.material("lands:rock")?;
        Ok(Self { rock })
    }
}

/// How far down a block begins makes no difference.
#[test]
fn a_map_begins_to_look_at_the_wanted_height() {
    let code: Box<dyn Code> = Box::new(Native::<Two>(PhantomData));
    let content = common::lands("nothing");
    let worldgen = Worldgen::new(&content, Seed(1), Settings::default(), [(0, code)]).unwrap();
    for (step, wanted, expected) in [
        (1, 0, -1),
        (1, 463, -1),
        (1, 470, 543),
        (1, 500, 543),
        (16, 100, -16),
        (16, 480, 528),
        (16, 500, 528),
    ] {
        let view = View {
            at: [0, wanted, 0],
            size: 32 * step,
            step,
        };
        let heights = map(&worldgen, view, 1).heights();
        assert_eq!(heights, Some((expected, expected)), "{step}, {wanted}");
    }
}

#[test]
fn whatever_faces_the_upper_left_corner_is_brighter() {
    let content = common::lands("nothing");
    let material = content.find("lands:rock").unwrap();
    // Flat, up, and down again.
    let heights = [0, 0, 1, 3, 2, 2, 0];
    let row = heights.map(|height| Seen::Voxel { material, height });
    let picture = Picture {
        low: [0, 0],
        width: row.len(),
        seen: row.repeat(2),
        failures: vec![],
    };
    let flat = picture.colors(&content);
    let shaded = picture.shaded_colors(&content, 1);
    for index in 1..row.len() {
        let light = heights[index].cmp(&heights[index - 1]);
        let own = shaded[row.len() + index].map(u32::from);
        let normal = flat[index].map(u32::from);
        assert_eq!(
            own[0].cmp(&normal[0]),
            light,
            "{index}: {own:?}, {normal:?}"
        );
    }
}

#[test]
fn a_section_shows_every_voxel_that_it_cuts() {
    for (seed, step, at) in [
        (1, 1, [0, 0, 0]),
        (2, 1, [1000, -WORLD_LIMIT + 10, -77]),
        (3, 8, [500, 40, -900]),
    ] {
        let world = World::new("nothing", seed, step);
        let view = View {
            at,
            size: 60 * step,
            step,
        };
        let section = section(&world.worldgen, view, 4);
        assert!(section.failures.is_empty());
        let (width, height) = (section.width, section.seen.len() / section.width);
        assert!(width >= 60 && height >= 30);
        let [x0, y0] = section.low;
        assert!(y0 <= at[1] && at[1] < y0 + height as i64 * step);
        let z = at[2].div_euclid(step) * step;
        for (index, seen) in section.seen.iter().enumerate() {
            // The first row is the highest one.
            let [x, up] = [index % width, height - 1 - index / width].map(|n| n as i64 * step);
            let expected = match world.material([x0 + x, y0 + up, z]) {
                None => Seen::Nothing,
                Some(material) => Seen::Voxel {
                    material,
                    height: y0 + up,
                },
            };
            assert_eq!(*seen, expected, "seed {seed}, {x}, {up}");
        }
    }
}

#[test]
fn whatever_cannot_be_made_is_missing_in_the_picture() {
    let worldgen = World::new("terrain: refuse", 1, 1).worldgen;
    let view = View {
        at: [0, 0, 0],
        size: 64,
        step: 1,
    };
    for picture in [map(&worldgen, view, 2), section(&worldgen, view, 2)] {
        assert!(picture.seen.iter().all(|seen| *seen == Seen::Missing));
        let first = picture.failures.first().unwrap().to_string();
        assert!(first.contains("I would rather not"), "{first}");
    }
}
