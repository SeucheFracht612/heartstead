//! Pictures of a part of a world.

use std::{error::Error, fs::File, io::BufWriter, path::Path};

use hs_core::pos::{CHUNK_SIZE, LocalPos, VoxelPos, WORLD_LIMIT};
use hs_mod::{
    Content,
    worldgen::{Failure, Solids, Worldgen},
};
use hs_world::material::MaterialId;

use crate::threads::for_all;

/// How many blocks of 32 samples a map looks at, above and below the wanted height.
const MAX_BLOCKS: i64 = 32;
/// Where there is nothing for this many metres, a map does not look any higher.
const FREE: i64 = 32;
const SIDE: usize = CHUNK_SIZE as usize;

/// What air looks like in a section.
const SKY: [u8; 3] = [168, 196, 224];
/// What could not be made. No material should look like this.
const MISSING: [u8; 3] = [255, 0, 255];
const NOTHING: [u8; 3] = [0, 0, 0];

/// Which part of the world to look at, in metres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// The middle, which is inside the world. A map looks for the ground from its height on: up to
    /// where there is nothing for 32 m, and then down.
    pub at: [i64; 3],
    /// Along x, and for a map also along z.
    pub size: i64,
    /// How far samples are apart: 1, 2, 4, or another power of two up to 256. Only with 1, there
    /// is more than the terrain.
    pub step: i64,
}

/// What there is at one sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    Voxel {
        material: MaterialId,
        height: i64,
    },
    /// The outside of the world, or a place without any ground.
    Nothing,
    /// Something that cannot be made.
    Missing,
}

/// Consists of whole blocks of 32 samples, so it can be larger than what was wanted.
#[derive(Debug, Clone)]
pub struct Picture {
    /// The lowest x, and the lowest z of a map or the lowest y of a section.
    pub low: [i64; 2],
    /// How many samples each row has.
    pub width: usize,
    /// Row by row. The first one has the lowest z, or the highest y.
    pub seen: Vec<Seen>,
    /// Why something is missing, once for every block.
    pub failures: Vec<Failure>,
}

struct Blocks<'a> {
    worldgen: &'a Worldgen,
    step: i64,
}

impl Blocks<'_> {
    fn side(&self) -> i64 {
        CHUNK_SIZE * self.step
    }

    /// The lowest coordinate of the block with this one.
    fn low(&self, n: i64) -> i64 {
        n.div_euclid(self.side()) * self.side()
    }

    /// Where the blocks begin that together are at least this large, with this place in the
    /// middle.
    fn along(&self, at: i64, size: i64) -> Vec<i64> {
        let low = self.low(at - size / 2);
        let high = at - size / 2 + size;
        (low..high).step_by(self.side() as usize).collect()
    }

    /// `None` is outside the world.
    fn get(&self, low: [i64; 3]) -> Option<Result<Solids, Failure>> {
        let inside = -WORLD_LIMIT..=WORLD_LIMIT - self.side();
        if !low.iter().all(|n| inside.contains(n)) {
            return None;
        }
        if self.step > 1 {
            return Some(self.worldgen.samples(low, self.step));
        }
        let [x, y, z] = low;
        let at = VoxelPos::new(x, y, z).expect("it is inside").chunk();
        Some(self.worldgen.chunk(at).map(|chunk| {
            if let Some(material) = chunk.uniform_solid() {
                return Solids::Uniform(material);
            }
            let mut cells = vec![MaterialId::AIR; LocalPos::COUNT];
            chunk.read_solids(&mut cells);
            Solids::Cells(cells)
        }))
    }

    /// The highest voxels of 32 by 32 columns, in the order of a map. Starts to look at this
    /// height, goes up until there is nothing for a while, and then down.
    fn highest(&self, [x, z]: [i64; 2], start: i64) -> (Vec<Seen>, Option<Failure>) {
        let first = self.low(start);
        let block = |n: i64| {
            let y = first + n * self.side();
            Some((y, self.get([x, y, z])?))
        };
        let mut above = vec![];
        let mut free = 0;
        // Whatever is higher does not count.
        let mut top = i64::MAX;
        'up: for (y, solids) in (0..MAX_BLOCKS).map_while(block) {
            above.push((y, solids));
            let (_, solids) = above.last().expect("it was just added");
            for up in 0..SIDE {
                let height = y + up as i64 * self.step;
                if height < start {
                    continue;
                }
                let is_free = matches!(solids, Ok(solids) if is_free(solids, up));
                free = if is_free { free + self.step } else { 0 };
                if free >= FREE {
                    top = height;
                    break 'up;
                }
            }
        }

        let mut seen = vec![Seen::Nothing; SIDE * SIDE];
        let below = (1..=MAX_BLOCKS).map(|n| -n).map_while(block);
        for (y, solids) in above.into_iter().rev().chain(below) {
            let open = seen.iter_mut().enumerate();
            let mut open = open.filter(|(_, seen)| **seen == Seen::Nothing).peekable();
            if open.peek().is_none() {
                break;
            }
            let solids = match solids {
                Ok(solids) => solids,
                Err(failure) => {
                    open.for_each(|(_, seen)| *seen = Seen::Missing);
                    return (seen, Some(failure));
                }
            };
            for (column, seen) in open {
                let heights = (0..SIDE).rev().map(|up| (up, y + up as i64 * self.step));
                let voxels = heights
                    .filter(|(_, height)| *height <= top)
                    .map(|(up, height)| (cell(&solids, column, up), height));
                let mut ground = voxels.filter(|(material, _)| *material != MaterialId::AIR);
                if let Some((material, height)) = ground.next() {
                    *seen = Seen::Voxel { material, height };
                }
            }
        }
        (seen, None)
    }
}

/// Whether there is nothing in one layer of a block.
fn is_free(solids: &Solids, up: usize) -> bool {
    match solids {
        Solids::Uniform(material) => *material == MaterialId::AIR,
        Solids::Cells(cells) => {
            let layer = &cells[up * SIDE * SIDE..][..SIDE * SIDE];
            layer.iter().all(|material| *material == MaterialId::AIR)
        }
    }
}

/// The columns are in the order of a map.
fn cell(solids: &Solids, column: usize, up: usize) -> MaterialId {
    match solids {
        Solids::Uniform(material) => *material,
        Solids::Cells(cells) => cells[up * SIDE * SIDE + column],
    }
}

/// The highest ground at a place, if there is any near this height. Only looks at every eighth
/// voxel.
pub(crate) fn ground(worldgen: &Worldgen, [x, y, z]: [i64; 3]) -> Option<i64> {
    let blocks = Blocks { worldgen, step: 8 };
    let low = [x, z].map(|n| blocks.low(n));
    let (seen, _) = blocks.highest(low, y);
    let [x, z] = [x - low[0], z - low[1]].map(|n| (n / blocks.step) as usize);
    match seen[z * SIDE + x] {
        Seen::Voxel { height, .. } => Some(height),
        Seen::Nothing | Seen::Missing => None,
    }
}

/// An area from above.
pub fn map(worldgen: &Worldgen, view: View, threads: usize) -> Picture {
    let View { at, size, step } = view;
    let blocks = Blocks { worldgen, step };
    let (xs, zs) = (blocks.along(at[0], size), blocks.along(at[2], size));
    let all = zs.iter().flat_map(|z| xs.iter().map(|x| [*x, *z]));
    let parts = for_all(threads, &all.collect::<Vec<_>>(), |place| {
        blocks.highest(*place, at[1])
    });
    Picture::from_parts([xs[0], zs[0]], xs.len(), parts)
}

/// A cut along x, half as high as it is wide.
pub fn section(worldgen: &Worldgen, view: View, threads: usize) -> Picture {
    let View { at, size, step } = view;
    let blocks = Blocks { worldgen, step };
    let (xs, ys) = (blocks.along(at[0], size), blocks.along(at[1], size / 2));
    let z = blocks.low(at[2]);
    let row = ((at[2] - z) / step) as usize;
    let all = ys.iter().rev().flat_map(|y| xs.iter().map(|x| [*x, *y]));
    let parts = for_all(threads, &all.collect::<Vec<_>>(), |&[x, y]| {
        let solids = match blocks.get([x, y, z]) {
            None => return (vec![Seen::Nothing; SIDE * SIDE], None),
            Some(Err(why)) => return (vec![Seen::Missing; SIDE * SIDE], Some(why)),
            Some(Ok(solids)) => solids,
        };
        let voxel = |index| {
            let (x, up) = (index % SIDE, SIDE - 1 - index / SIDE);
            Seen::Voxel {
                material: cell(&solids, row * SIDE + x, up),
                height: y + up as i64 * step,
            }
        };
        ((0..SIDE * SIDE).map(voxel).collect(), None)
    });
    Picture::from_parts([xs[0], ys[0]], xs.len(), parts)
}

impl Picture {
    /// Puts blocks together that are given row by row.
    fn from_parts(low: [i64; 2], columns: usize, parts: Vec<(Vec<Seen>, Option<Failure>)>) -> Self {
        let mut seen = Vec::with_capacity(parts.len() * SIDE * SIDE);
        for blocks in parts.chunks_exact(columns) {
            for row in 0..SIDE {
                for (part, _) in blocks {
                    seen.extend_from_slice(&part[row * SIDE..][..SIDE]);
                }
            }
        }
        Self {
            low,
            width: columns * SIDE,
            seen,
            failures: parts.into_iter().filter_map(|(_, why)| why).collect(),
        }
    }

    /// The colour of every sample, as the mods want them. Air looks like the sky.
    pub fn colors(&self, content: &Content) -> Vec<[u8; 3]> {
        let color = |seen: &Seen| match seen {
            Seen::Nothing => NOTHING,
            Seen::Missing => MISSING,
            Seen::Voxel { material, .. } => content.color(*material).unwrap_or(SKY),
        };
        self.seen.iter().map(color).collect()
    }

    /// The same with light from the upper left corner, so that hills in a map can be seen.
    pub fn shaded_colors(&self, content: &Content, step: i64) -> Vec<[u8; 3]> {
        let height = |index: usize| match self.seen[index] {
            Seen::Voxel { height, .. } => Some(height),
            Seen::Nothing | Seen::Missing => None,
        };
        let mut colors = self.colors(content);
        for (index, color) in colors.iter_mut().enumerate() {
            let (x, z) = (index % self.width, index / self.width);
            let next = z.saturating_sub(1) * self.width + x.saturating_sub(1);
            if let (Some(own), Some(next)) = (height(index), height(next)) {
                let slope = (own - next) as f32 / step as f32;
                let light = 1.0 + slope.clamp(-3.0, 3.0) * 0.15;
                *color = color.map(|part| (f32::from(part) * light) as u8);
            }
        }
        colors
    }

    /// The lowest and the highest voxel, if there is any.
    pub fn heights(&self) -> Option<(i64, i64)> {
        let heights = self.seen.iter().filter_map(|seen| match seen {
            Seen::Voxel { height, .. } => Some(*height),
            Seen::Nothing | Seen::Missing => None,
        });
        heights.clone().min().zip(heights.max())
    }

    /// Writes a PNG file.
    pub fn save(&self, colors: &[[u8; 3]], path: &Path) -> Result<(), Box<dyn Error>> {
        let file = BufWriter::new(File::create(path)?);
        let height = self.seen.len() / self.width;
        let mut encoder = png::Encoder::new(file, self.width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(colors.as_flattened())?;
        writer.finish()?;
        Ok(())
    }
}
