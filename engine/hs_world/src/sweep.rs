//! Moving boxes until they touch something.

use std::ops::RangeInclusive;

use glam::DVec3;
use hs_core::pos::{Face, InSpace, MICRO_SIZE, MicroPos, SpaceId, VoxelPos};

use crate::{
    chunk::{Brick, Solid},
    grid::Grid,
    material::MaterialId,
};

/// An upright box. Two boxes that only touch do not overlap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: DVec3,
    pub max: DVec3,
}

impl Aabb {
    pub fn overlaps(&self, other: &Self) -> bool {
        self.min.cmplt(other.max).all() && other.min.cmplt(self.max).all()
    }
}

impl Grid {
    /// Moves one side of a box outwards until it reaches `end`, or something whose material
    /// `stops` it. Returns the exact coordinate at which it has to stop, or `None` if it gets to
    /// the end.
    ///
    /// Air never stops it. Chunks that are not loaded, and everything outside the world, always
    /// do. If the side is already inside something solid, it cannot move at all.
    ///
    /// This looks at every voxel on the way, so the way should be short.
    pub fn sweep(
        &self,
        space: SpaceId,
        shape: &Aabb,
        face: Face,
        end: f64,
        stops: impl Fn(MaterialId) -> bool,
    ) -> Option<f64> {
        let stops = |material| material != MaterialId::AIR && stops(material);
        let axis = face as usize / 2;
        let [u, v] = [(axis + 1) % 3, (axis + 2) % 3];
        // Mirrored if the side moves down, so that it always moves up from here on. The cell with
        // the number n becomes the cell -n - 1.
        let up = face as usize % 2 == 1;
        let (lead, end) = match up {
            true => (shape.max[axis], end),
            false => (-shape.min[axis], -end),
        };
        let mirror = |cell: i64| if up { cell } else { -cell - 1 };

        for layer in cells(lead, end) {
            let mut nearest: Option<f64> = None;
            for a in cells(shape.min[u], shape.max[u]) {
                for b in cells(shape.min[v], shape.max[v]) {
                    let mut voxel = [0; 3];
                    (voxel[axis], voxel[u], voxel[v]) = (mirror(layer), a, b);
                    let start = match self.solid(space, voxel) {
                        None => layer as f64,
                        Some(Solid::Whole(material)) if stops(material) => layer as f64,
                        Some(Solid::Whole(_)) => continue,
                        Some(Solid::Refined { brick, .. }) => {
                            let across_u = micros(shape.min[u], shape.max[u], a);
                            let across_v = micros(shape.min[v], shape.max[v], b);
                            let mut ahead = micros(lead, end, layer);
                            let hit = ahead.find(|&n| {
                                let n = if up { n } else { MICRO_SIZE - 1 - n };
                                let is_solid = |a, b| {
                                    let mut cell = [0; 3];
                                    (cell[axis], cell[u], cell[v]) = (n, a, b);
                                    stops(micro(brick, cell))
                                };
                                (across_u.clone()).any(|a| across_v.clone().any(|b| is_solid(a, b)))
                            });
                            let Some(hit) = hit else { continue };
                            layer as f64 + hit as f64 / MICRO_SIZE as f64
                        }
                    };
                    nearest = Some(nearest.map_or(start, |nearest| nearest.min(start)));
                }
            }
            if let Some(start) = nearest {
                let stop = start.max(lead);
                return Some(if up { stop } else { -stop });
            }
        }
        None
    }

    /// Whether nothing overlaps a box that would stop it in [`Self::sweep`].
    pub fn is_free(
        &self,
        space: SpaceId,
        shape: &Aabb,
        stops: impl Fn(MaterialId) -> bool,
    ) -> bool {
        let stops = |material| material != MaterialId::AIR && stops(material);
        let [xs, ys, zs] = [0, 1, 2].map(|axis| cells(shape.min[axis], shape.max[axis]));
        let mut voxels = xs.flat_map(|x| {
            let zs = zs.clone();
            (ys.clone()).flat_map(move |y| zs.clone().map(move |z| [x, y, z]))
        });
        voxels.all(|voxel| match self.solid(space, voxel) {
            None => false,
            Some(Solid::Whole(material)) => !stops(material),
            Some(Solid::Refined { brick, .. }) => {
                let [mut xs, ys, zs] =
                    [0, 1, 2].map(|axis| micros(shape.min[axis], shape.max[axis], voxel[axis]));
                xs.all(|x| {
                    let mut ys = ys.clone();
                    ys.all(|y| zs.clone().all(|z| !stops(micro(brick, [x, y, z]))))
                })
            }
        })
    }

    /// `None` if nobody knows what is there.
    fn solid(&self, space: SpaceId, [x, y, z]: [i64; 3]) -> Option<Solid<'_>> {
        let pos = VoxelPos::new(x, y, z).ok()?;
        Some(self.cell(InSpace { space, pos })?.solid)
    }
}

/// The cells that lie at least partly between two coordinates.
fn cells(from: f64, to: f64) -> RangeInclusive<i64> {
    from.floor() as i64..=to.ceil() as i64 - 1
}

/// The same for the microvoxels of one voxel.
fn micros(from: f64, to: f64, voxel: i64) -> RangeInclusive<i64> {
    let size = MICRO_SIZE as f64;
    let (first, last) = cells(from * size, to * size).into_inner();
    let start = voxel * MICRO_SIZE;
    (first - start).max(0)..=(last - start).min(MICRO_SIZE - 1)
}

fn micro(brick: &Brick, cell: [i64; 3]) -> MaterialId {
    let [x, y, z] = cell.map(|n| n as u8);
    brick.get(MicroPos::new(x, y, z).expect("it is inside the voxel"))
}
