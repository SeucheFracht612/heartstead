//! Hills with caves, and rough ground.

use heartstead::worldgen::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{Sandbox, in_layer, is_sky};

/// Along each side of a cell of the plan, in metres.
pub const CELL: u32 = 256;
/// Metres between two heights in it.
const SPACING: i64 = 8;
/// Heights along each side, up to the first ones of the next cell.
const SIDE: i64 = CELL as i64 / SPACING + 1;

/// How high the large hills are.
#[derive(Serialize, Deserialize)]
pub struct Heights(Vec<f32>);

struct Column {
    height: f32,
    /// How high the bottom of a ravine is here. Without one, it is above everything.
    bed: f32,
    /// How many microvoxels are below the surface, if it is rough.
    tops: Option<Tops>,
}

struct Tops {
    /// By x and then by z.
    heights: Vec<i64>,
    /// Which voxels are neither full nor empty.
    first: i64,
    last: i64,
}

impl Sandbox {
    pub(crate) fn plan_heights(&self, cell: &Cell) -> Result<Heights> {
        let [x, z] = cell.low();
        let places = (0..SIDE).flat_map(|k| (0..SIDE).map(move |i| (i * SPACING, k * SPACING)));
        let heights = places.map(|(i, k)| 32.0 + 14.0 * self.hills.at(x + i, z + k));
        Ok(Heights(heights.collect()))
    }

    /// How high the ground is within its layer, without ravines.
    pub(crate) fn height(&self, x: i64, z: i64) -> f32 {
        let plan = self.heights.at(x, z);
        let split = |n: i64| {
            let n = n.rem_euclid(CELL.into());
            (n / SPACING, (n % SPACING) as f32 / SPACING as f32)
        };
        let ((i, u), (k, v)) = (split(x), split(z));
        let at = |i: i64, k: i64| plan.0[(k * SIDE + i) as usize];
        let near = mix(at(i, k), at(i + 1, k), u);
        let far = mix(at(i, k + 1), at(i + 1, k + 1), u);
        mix(near, far, v) + 2.0 * self.bumps.at(x, z)
    }

    pub(crate) fn ground(&self, area: &mut Terrain) -> Result {
        if is_sky(area.low()[1], area.high()[1]) {
            return Ok(());
        }
        let ([x0, y0, z0], [x1, y1, z1]) = (area.low(), area.high());
        let ravines = self.ravines_near([x0, z0], [x1, z1]);
        let columns = area.columns(|x, z| {
            let (height, bed) = (self.height(x, z), self.bed(&ravines, x, z));
            let is_rough = self.rough.at(x, z) > 0.35 && bed > height + 2.0;
            Column {
                height,
                bed,
                tops: is_rough.then(|| self.tops(x, z)),
            }
        });
        let [first, second] = &self.tunnels;
        let first = area.volume(4, |x, y, z| first.at_3d(x, in_layer(y), z));
        let second = area.volume(4, |x, y, z| second.at_3d(x, in_layer(y), z));
        let step = area.step();
        area.fill(|[x, y, z], before| {
            let column = columns.at(x, z);
            let own = in_layer(y);
            let surface = column.height.floor() as i64;
            if let Some(tops) = &column.tops {
                match own {
                    _ if own > tops.last => return before,
                    _ if own >= tops.first => return self.gravel,
                    _ => {}
                }
            } else {
                let at = [x, y, z];
                let is_tunnel = first.at(at).abs() < 0.09 && second.at(at).abs() < 0.09;
                if own >= surface || own as f32 >= column.bed || is_tunnel {
                    return before;
                }
            }
            match surface - 1 - own {
                // From far away, one voxel stands for many, and the highest one is what they show.
                depth if depth < step => match column.tops {
                    Some(_) => self.gravel,
                    None => self.grass,
                },
                ..4 => self.dirt,
                _ => self.stone,
            }
        });
        // From further away, nobody can see microvoxels.
        if area.step() > 1 {
            return Ok(());
        }
        for (x, z) in (z0..=z1).flat_map(|z| (x0..=x1).map(move |x| (x, z))) {
            if let Some(tops) = &columns.at(x, z).tops {
                // In a chunk, there is only one layer.
                for y in (y0..=y1).filter(|y| (tops.first..=tops.last).contains(&in_layer(*y))) {
                    area.set_brick([x, y, z], self.gravel, &self.rough_brick(tops, in_layer(y)));
                }
            }
        }
        Ok(())
    }

    /// Small stones on a slope that goes exactly from one voxel to the next.
    fn tops(&self, x: i64, z: i64) -> Tops {
        let mut rng = self.pebbles.at(x, 0, z);
        let [a, b] = [0, 1].map(|dz| [0, 1].map(|dx| self.height(x + dx, z + dz)));
        let along = |n: usize| (n as f32 + 0.5) / 16.0;
        let heights = (0..256).map(|index| {
            let (u, v) = (along(index % 16), along(index / 16));
            let height = mix(mix(a[0], a[1], u), mix(b[0], b[1], u), v);
            (height * 16.0).floor() as i64 + i64::from(rng.below(3))
        });
        let heights: Vec<_> = heights.collect();
        let least = heights.iter().min().expect("there are 256");
        let most = heights.iter().max().expect("there are 256");
        Tops {
            first: least.div_euclid(16),
            last: (most - 1).div_euclid(16),
            heights,
        }
    }

    /// The part of the rough ground that lies in one voxel.
    fn rough_brick(&self, tops: &Tops, y: i64) -> Brick {
        let mut brick = Brick::filled(Material::AIR);
        let mut filled = [0; 256];
        for (filled, top) in filled.iter_mut().zip(&tops.heights) {
            *filled = (top - y * 16).clamp(0, 16) as u8;
        }
        for (at, cell) in brick.iter_mut() {
            if at.y() < filled[usize::from(at.z()) * 16 + usize::from(at.x())] {
                *cell = self.gravel;
            }
        }
        brick
    }
}

pub fn mix(a: f32, b: f32, share: f32) -> f32 {
    a + (b - a) * share
}
