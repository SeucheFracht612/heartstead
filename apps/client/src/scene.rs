//! Things to look at until there is a world: a test scene at a few places, and the borders of
//! chunks and regions.

use glam::Vec3;
use hs_core::pos::{CHUNK_SIZE, REGION_SIZE, VoxelPos, WORLD_LIMIT};
use hs_render::{Box3, Color, Line, Point};

/// Where the test scene stands: its name and its middle. Far enough from the edge that all of it
/// fits into the world.
pub const SITES: [(&str, [i64; 3]); 8] = {
    const FAR: i64 = WORLD_LIMIT - 64;
    [
        ("Origin", [0, 0, 0]),
        ("Edge +x", [FAR, 0, 0]),
        ("Edge -x", [-FAR, 0, 0]),
        ("Edge +y", [0, FAR, 0]),
        ("Edge -y", [0, -FAR, 0]),
        ("Edge +z", [0, 0, FAR]),
        ("Edge -z", [0, 0, -FAR]),
        ("Corner", [FAR, FAR, FAR]),
    ]
};

/// The middle of a site.
pub fn site(index: usize) -> VoxelPos {
    let [x, y, z] = SITES[index % SITES.len()].1;
    VoxelPos::new(x, y, z).unwrap_or(VoxelPos::MAX)
}

/// The same shapes around any place.
pub fn shapes(middle: VoxelPos) -> Vec<Box3> {
    let mut shapes = vec![];
    let mut add = |x: f64, y: f64, z: f64, size: Vec3, color: [u8; 3]| {
        let whole = [x, y, z].map(f64::floor);
        let [dx, dy, dz] = whole.map(|n| n as i64);
        if let Some(voxel) = middle.offset(dx, dy, dz) {
            let offset = [x - whole[0], y - whole[1], z - whole[2]].map(|n| n as f32);
            shapes.push(Box3 {
                at: Point {
                    voxel,
                    offset: offset.into(),
                },
                size,
                color: Color(color),
            });
        }
    };

    // A floor of light and dark tiles.
    for (i, j) in (0..16).flat_map(|i| (0..16).map(move |j| (i, j))) {
        let (x, z) = (f64::from(i) * 4.0 - 32.0, f64::from(j) * 4.0 - 32.0);
        let shade = if (i + j) % 2 == 0 { 170 } else { 110 };
        let size = Vec3::new(4.0, 0.25, 4.0);
        add(x, -2.25, z, size, [shade, shade, shade - 20]);
    }
    // A ring of pillars that get taller all the way round, each in its own colour.
    for i in 0..24u8 {
        let (sin, cos) = (f64::from(i) * std::f64::consts::TAU / 24.0).sin_cos();
        let size = Vec3::new(1.0, 1.0 + f32::from(i), 1.0);
        let color = [40 + i * 8, 230 - i * 8, if i % 2 == 0 { 60 } else { 200 }];
        add(sin * 25.0, -2.0, cos * -25.0, size, color);
    }
    // Stairs of single microvoxels, close to the camera. Shaking would show here first.
    let micro = 1.0 / 16.0;
    for i in 0..32u8 {
        let n = f64::from(i);
        let color = [255, 120 + i * 4, 40];
        let size = Vec3::splat(micro as f32);
        add(0.4 + n * micro, n * micro - 0.5, -1.5, size, color);
    }
    // A fence of thin posts, seen at a flat angle.
    for i in 0..64u8 {
        let size = Vec3::new(micro as f32, 1.0, micro as f32);
        let color = [200, 200, 90 + i * 2];
        add(-3.0, -2.0, f64::from(i) * 0.5 - 24.0, size, color);
    }
    // Cubes that touch each other.
    for i in 0..27u8 {
        let place = |n: u8| f64::from(n % 3);
        let (x, y, z) = (place(i) + 4.0, place(i / 3) - 2.0, place(i / 9) - 10.0);
        add(x, y, z, Vec3::ONE, [90 + i * 6, 70, 230 - i * 6]);
    }
    shapes
}

/// Which borders to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Borders {
    #[default]
    None,
    Chunks,
    Regions,
}

impl Borders {
    pub fn next(self) -> Self {
        match self {
            Self::None => Self::Chunks,
            Self::Chunks => Self::Regions,
            Self::Regions => Self::None,
        }
    }
}

/// Lines along the edges of the chunks or regions around a voxel.
pub fn borders(around: VoxelPos, borders: Borders) -> Vec<Line> {
    let (size, color) = match borders {
        Borders::None => return vec![],
        Borders::Chunks => (CHUNK_SIZE, Color([255, 220, 60])),
        Borders::Regions => (CHUNK_SIZE * REGION_SIZE, Color([255, 80, 60])),
    };
    // The borders of three chunks or regions in a row, with the camera in the middle one.
    let near = |n: i64| {
        let first = n.div_euclid(size) - 1;
        let mut borders = Vec::from([0, 1, 2, 3].map(|i| (first + i) * size));
        borders.retain(|n| (-WORLD_LIMIT..=WORLD_LIMIT).contains(n));
        borders
    };
    let [xs, ys, zs] = [around.x(), around.y(), around.z()].map(near);
    let mut lines = vec![];
    let mut add = |from: [i64; 3], to: [i64; 3]| {
        if let (Some(from), Some(to)) = (corner(from), corner(to)) {
            lines.push(Line { from, to, color });
        }
    };
    let ends = |all: &[i64]| (all[0], all[all.len() - 1]);
    let ((x0, x1), (y0, y1), (z0, z1)) = (ends(&xs), ends(&ys), ends(&zs));
    for &y in &ys {
        zs.iter().for_each(|&z| add([x0, y, z], [x1, y, z]));
        xs.iter().for_each(|&x| add([x, y, z0], [x, y, z1]));
    }
    for &x in &xs {
        zs.iter().for_each(|&z| add([x, y0, z], [x, y1, z]));
    }
    lines
}

/// The lowest corner of a voxel. At the upper edge of the world, there is no voxel to start from,
/// so there it is the far side of the last one.
fn corner(at: [i64; 3]) -> Option<Point> {
    let [x, y, z] = at.map(|n| n.min(WORLD_LIMIT - 1));
    let offset = [at[0] - x, at[1] - y, at[2] - z].map(|n| n as f32);
    let voxel = VoxelPos::new(x, y, z).ok()?;
    Some(Point {
        voxel,
        offset: offset.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn x(point: &Point) -> f64 {
        point.voxel.x() as f64 + f64::from(point.offset.x)
    }

    #[test]
    fn every_site_has_the_same_scene() {
        let relative = |index: usize| {
            let middle = site(index);
            (shapes(middle).into_iter())
                .map(|shape| {
                    let voxel = shape.at.voxel;
                    let (dx, dy) = (voxel.x() - middle.x(), voxel.y() - middle.y());
                    let offset = shape.at.offset.to_array();
                    let size = shape.size.to_array();
                    (dx, dy, voxel.z() - middle.z(), offset, size, shape.color)
                })
                .collect::<Vec<_>>()
        };
        let origin = relative(0);
        assert!(origin.len() > 100, "{}", origin.len());
        for (index, (name, middle)) in SITES.iter().enumerate() {
            let pos = site(index);
            assert_eq!([pos.x(), pos.y(), pos.z()], *middle, "{name}");
            assert_eq!(relative(index), origin, "{name}");
        }
    }

    #[test]
    fn borders_surround_the_chunk_or_region_of_the_camera() {
        let around = VoxelPos::new(-1, 40, 300).unwrap();
        assert_eq!(borders(around, Borders::None), []);
        for (kind, size) in [(Borders::Chunks, 32.0), (Borders::Regions, 256.0)] {
            let lines = borders(around, kind);
            // Lines that do not run along x lie exactly on the borders.
            let mut found: Vec<f64> = (lines.iter())
                .filter(|line| x(&line.from) == x(&line.to))
                .map(|line| x(&line.from))
                .collect();
            found.sort_by(f64::total_cmp);
            found.dedup();
            // The camera is in the middle one of three.
            assert_eq!(found, [-2.0 * size, -size, 0.0, size]);
        }
    }

    #[test]
    fn borders_end_with_the_world() {
        let limit = WORLD_LIMIT as f64;
        for (corner, side) in [(VoxelPos::MAX, 1.0), (VoxelPos::MIN, -1.0)] {
            for kind in [Borders::Chunks, Borders::Regions] {
                let lines = borders(corner, kind);
                let ends: Vec<f64> = (lines.iter())
                    .flat_map(|line| [x(&line.from), x(&line.to)])
                    .collect();
                assert!(ends.iter().all(|x| x.abs() <= limit), "{kind:?}");
                // The very edge of the world is a border, too.
                assert!(ends.contains(&(limit * side)), "{kind:?}");
            }
        }
    }

    #[test]
    fn the_stairs_consist_of_touching_microvoxels() {
        let micro = 1.0 / 16.0;
        let shapes = shapes(site(0));
        let steps: Vec<f64> = (shapes.iter())
            .filter(|shape| shape.size == Vec3::splat(micro))
            .map(|shape| x(&shape.at))
            .collect();
        assert_eq!(steps.len(), 32);
        for pair in steps.windows(2) {
            assert!(
                (pair[1] - pair[0] - f64::from(micro)).abs() < 1e-6,
                "{pair:?}"
            );
        }
    }
}
