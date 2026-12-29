//! Places to visit, and lines that show the borders of chunks and regions.

use std::f64::consts::TAU;

use glam::DVec3;
use hs_core::pos::{CHUNK_SIZE, ChunkPos, InSpace, REGION_SIZE, SpaceId, VoxelPos, WORLD_LIMIT};
use hs_render::{Color, Line, Point};
use hs_world::sweep::Aabb;

use crate::camera;

/// Interesting places: their names, and where players appear. There, it is always in the open.
pub const SITES: [(&str, [i64; 3]); 8] = {
    /// Close enough to see the edge.
    const FAR: i64 = WORLD_LIMIT - 64;
    /// Above the hills.
    const UP: i64 = 64;
    [
        ("Origin", [0, UP, 0]),
        ("Edge +x", [FAR, UP, 0]),
        ("Edge -x", [-FAR, UP, 0]),
        ("Edge +y", [0, FAR, 0]),
        ("Edge -y", [0, -FAR, 0]),
        ("Edge +z", [0, UP, FAR]),
        ("Edge -z", [0, UP, -FAR]),
        ("Corner", [FAR, FAR, FAR]),
    ]
};

/// Where somebody stands at a site. `None` if there is no such site.
pub fn site(index: usize) -> Option<InSpace<DVec3>> {
    let [x, y, z] = SITES.get(index)?.1.map(|n| n as f64);
    Some(InSpace {
        space: SpaceId::DEFAULT,
        pos: DVec3::new(x + 0.5, y, z + 0.5),
    })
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
    lattice([&xs, &ys, &zs], color)
}

/// Lines around a chunk. They fade as `strength` goes from 1 to 0.
pub fn outline(chunk: ChunkPos, strength: f64) -> Vec<Line> {
    let low = chunk.origin();
    let [xs, ys, zs] = [low.x(), low.y(), low.z()].map(|n| [n, n + CHUNK_SIZE]);
    let part = (strength.clamp(0.0, 1.0) * 155.0) as u8;
    lattice([&xs, &ys, &zs], Color([100 + part, 60, 100 + part]))
}

/// Lines around what a tool would change. They keep a small distance, so that no surface hides
/// them.
pub fn frame(part: &Aabb) -> Vec<Line> {
    const DISTANCE: f64 = 1.0 / 256.0;
    let (min, max) = (part.min - DISTANCE, part.max + DISTANCE);
    let corner = |bits: usize| {
        let [x, y, z] = [0, 1, 2].map(|axis| bits >> axis & 1 == 1);
        camera::point(DVec3::select(glam::BVec3::new(x, y, z), max, min))
    };
    let edges = (0..8).flat_map(|from| [1, 2, 4].map(|axis| (from, from | axis)));
    edges
        .filter(|(from, to)| from != to)
        .map(|(from, to)| Line {
            from: corner(from),
            to: corner(to),
            color: Color([20, 20, 20]),
        })
        .collect()
}

/// Three circles around a place, one across each axis.
pub fn ball(middle: DVec3, radius: f64) -> Vec<Line> {
    const PARTS: u32 = 32;
    let circles = [
        (DVec3::X, DVec3::Y),
        (DVec3::Y, DVec3::Z),
        (DVec3::Z, DVec3::X),
    ];
    let line = |(right, up): (DVec3, DVec3), part: u32| {
        let point = |part: u32| {
            let (sin, cos) = (f64::from(part) / f64::from(PARTS) * TAU).sin_cos();
            camera::point(middle + (right * cos + up * sin) * radius)
        };
        Line {
            from: point(part),
            to: point(part + 1),
            color: Color([20, 20, 20]),
        }
    };
    let parts = circles.map(|circle| (0..PARTS).map(move |part| line(circle, part)));
    parts.into_iter().flatten().collect()
}

/// All lines along which the given planes meet.
fn lattice([xs, ys, zs]: [&[i64]; 3], color: Color) -> Vec<Line> {
    let mut lines = vec![];
    let mut add = |from: [i64; 3], to: [i64; 3]| {
        if let (Some(from), Some(to)) = (corner(from), corner(to)) {
            lines.push(Line { from, to, color });
        }
    };
    let ends = |all: &[i64]| (all[0], all[all.len() - 1]);
    let ((x0, x1), (y0, y1), (z0, z1)) = (ends(xs), ends(ys), ends(zs));
    for &y in ys {
        zs.iter().for_each(|&z| add([x0, y, z], [x1, y, z]));
        xs.iter().for_each(|&x| add([x, y, z0], [x, y, z1]));
    }
    for &x in xs {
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
    fn a_frame_surrounds_its_part_and_nothing_else() {
        let part = Aabb {
            min: DVec3::new(-2.0, 5.25, 7.5),
            max: DVec3::new(-1.0, 5.5, 8.0),
        };
        let lines = frame(&part);
        assert_eq!(lines.len(), 12);
        let place = |point: &Point| {
            let voxel = [point.voxel.x(), point.voxel.y(), point.voxel.z()];
            DVec3::from(voxel.map(|n| n as f64)) + point.offset.as_dvec3()
        };
        let mut lengths = [0; 3];
        for line in &lines {
            let ends = [place(&line.from), place(&line.to)];
            for end in ends {
                let outside = (part.min - end).max(end - part.max);
                assert!(outside.min_element() > 0.0 && outside.max_element() < 0.01);
            }
            let way = (ends[1] - ends[0]).abs();
            let along = (0..3).filter(|axis| way[*axis] > 0.1).collect::<Vec<_>>();
            assert_eq!(along.len(), 1, "it is not an edge");
            lengths[along[0]] += 1;
        }
        assert_eq!(lengths, [4; 3]);
    }

    #[test]
    fn an_outline_has_twelve_edges_around_its_chunk() {
        for chunk in [
            ChunkPos::MIN,
            ChunkPos::MAX,
            ChunkPos::new(-3, 0, 5).unwrap(),
        ] {
            let lines = outline(chunk, 0.5);
            assert_eq!(lines.len(), 12);
            let low = chunk.origin().x() as f64;
            let mut ends: Vec<_> = (lines.iter())
                .flat_map(|line| [x(&line.from) - low, x(&line.to) - low])
                .collect();
            ends.sort_by(f64::total_cmp);
            assert_eq!(ends, [[0.0; 12], [32.0; 12]].concat());
        }
    }
}
