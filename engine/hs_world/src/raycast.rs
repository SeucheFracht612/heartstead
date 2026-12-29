//! Finding the first solid thing along a line.

use glam::DVec3;
use hs_core::pos::{ChunkPos, Face, InSpace, MICRO_SIZE, MicroPos, SpaceId, VoxelPos};

use crate::{
    chunk::{Brick, Solid},
    grid::Grid,
    material::MaterialId,
};

/// The longest possible ray in metres.
pub const MAX_RANGE: f64 = 1024.0;

/// A straight line of limited length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    origin: DVec3,
    /// Has a length of 1.
    direction: DVec3,
    range: f64,
}

/// Why something is not a [`Ray`].
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum RayError {
    #[error("a ray has to start inside the world, not at {0}")]
    Origin(DVec3),
    #[error("{0} is not a direction")]
    Direction(DVec3),
    #[error("a ray can be 0 to {MAX_RANGE} m long, not {0}")]
    Range(f64),
}

/// How a ray ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RayEnd {
    Hit(RayHit),
    /// The ray reached a chunk that is not loaded. Nobody knows what is behind this point.
    Unknown {
        chunk: InSpace<ChunkPos>,
        distance: f64,
    },
    /// Nothing is in the way within the range, or before the ray leaves the world.
    Nothing,
}

/// The first solid thing on the way of a ray.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    pub voxel: VoxelPos,
    /// Set if the voxel is refined.
    pub micro: Option<MicroPos>,
    pub material: MaterialId,
    /// The side through which the ray came in. `None` if it started inside.
    pub face: Option<Face>,
    /// In metres from the start of the ray.
    pub distance: f64,
}

impl Ray {
    /// The direction may have any length. `range` is in metres, up to [`MAX_RANGE`].
    pub fn new(origin: DVec3, direction: DVec3, range: f64) -> Result<Self, RayError> {
        let start = origin.floor().as_i64vec3();
        if !origin.is_finite() || VoxelPos::new(start.x, start.y, start.z).is_err() {
            return Err(RayError::Origin(origin));
        }
        // Dividing first keeps the squares of very long and very short directions finite.
        let largest = direction.abs().max_element();
        if !direction.is_finite() || largest == 0.0 {
            return Err(RayError::Direction(direction));
        }
        if !(0.0..=MAX_RANGE).contains(&range) {
            return Err(RayError::Range(range));
        }
        Ok(Self {
            origin,
            direction: (direction / largest).normalize(),
            range,
        })
    }

    /// The point at a distance from the start.
    pub fn point(&self, distance: f64) -> DVec3 {
        self.origin + self.direction * distance
    }
}

impl Grid {
    /// Finds the first voxel or microvoxel on the way whose material `stops` the ray.
    ///
    /// Air never does. Fluid is ignored. A point on the border between two voxels belongs to the
    /// upper one, so a ray that lies exactly on a floor passes over it. Where a ray crosses an
    /// edge or a corner, it also visits voxels that it only touches there. That keeps it from
    /// slipping between two solids that touch along an edge.
    pub fn raycast(&self, space: SpaceId, ray: &Ray, stops: impl Fn(MaterialId) -> bool) -> RayEnd {
        let stops = |material| material != MaterialId::AIR && stops(material);
        let steps = Steps::new(ray);
        let mut voxel = [0; 3];
        let mut distance = 0.0;
        let mut face = None;
        let mut current = None;
        loop {
            let [x, y, z] = [0, 1, 2].map(|axis| steps.start[axis] + voxel[axis]);
            let Ok(pos) = VoxelPos::new(x, y, z) else {
                return RayEnd::Nothing; // It left the world.
            };
            let chunk = match current {
                Some((at, chunk)) if at == pos.chunk() => chunk,
                _ => {
                    let at = InSpace {
                        space,
                        pos: pos.chunk(),
                    };
                    let Some(chunk) = self.chunk(at) else {
                        return RayEnd::Unknown {
                            chunk: at,
                            distance,
                        };
                    };
                    current = Some((at.pos, chunk));
                    chunk
                }
            };
            match chunk.cell(pos.local()).solid {
                Solid::Whole(material) if stops(material) => {
                    return RayEnd::Hit(RayHit {
                        voxel: pos,
                        micro: None,
                        material,
                        face,
                        distance,
                    });
                }
                Solid::Whole(_) => {}
                Solid::Refined { brick, .. } => {
                    let entry = (distance, face);
                    if let Some((micro, material, distance, face)) =
                        steps.through_brick(brick, voxel, entry, &stops)
                    {
                        return RayEnd::Hit(RayHit {
                            voxel: pos,
                            micro: Some(micro),
                            material,
                            face,
                            distance,
                        });
                    }
                }
            }
            let (axis, next) = steps.next(voxel, MICRO_SIZE);
            distance = next.max(distance);
            if distance > ray.range {
                return RayEnd::Nothing;
            }
            voxel[axis] += steps.sign[axis];
            face = Some(steps.entered(axis));
        }
    }
}

/// Moves along a ray from cell to cell, for voxels and microvoxels alike.
///
/// Cells are counted from the voxel in which the ray starts, and borders in sixteenths of a voxel.
/// Each border's distance is computed directly from its number. Adding up steps instead would
/// also add up their errors.
struct Steps {
    /// The voxel in which the ray starts.
    start: [i64; 3],
    /// Where in that voxel it starts, from 0 to 1.
    offset: DVec3,
    direction: DVec3,
    /// Which way cells go along each axis: 1 or -1.
    sign: [i64; 3],
    range: f64,
}

type MicroHit = (MicroPos, MaterialId, f64, Option<Face>);

impl Steps {
    fn new(ray: &Ray) -> Self {
        let start = ray.origin.floor();
        Self {
            start: start.as_i64vec3().to_array(),
            offset: ray.origin - start,
            direction: ray.direction,
            sign: ray
                .direction
                .to_array()
                .map(|d| if d < 0.0 { -1 } else { 1 }),
            range: ray.range,
        }
    }

    /// The distance at which the ray crosses a border, which may lie behind its start.
    fn crossing(&self, axis: usize, border: i64) -> f64 {
        if self.direction[axis] == 0.0 {
            return f64::INFINITY;
        }
        (border as f64 / MICRO_SIZE as f64 - self.offset[axis]) / self.direction[axis]
    }

    /// The axis along which the ray leaves a cell, and the distance at which it does. The size of
    /// the cells is in sixteenths.
    fn next(&self, cell: [i64; 3], size: i64) -> (usize, f64) {
        let ahead = |axis: usize| {
            let border = cell[axis] + i64::from(self.sign[axis] > 0);
            (axis, self.crossing(axis, border * size))
        };
        let nearer = |a: (usize, f64), b: (usize, f64)| if b.1 < a.1 { b } else { a };
        nearer(nearer(ahead(0), ahead(1)), ahead(2))
    }

    /// The side through which the ray enters the next cell along an axis.
    fn entered(&self, axis: usize) -> Face {
        Face::ALL[2 * axis + usize::from(self.sign[axis] < 0)]
    }

    /// Continues through the microvoxels of one voxel, which the ray has just entered.
    fn through_brick(
        &self,
        brick: &Brick,
        voxel: [i64; 3],
        (mut distance, mut face): (f64, Option<Face>),
        stops: &impl Fn(MaterialId) -> bool,
    ) -> Option<MicroHit> {
        let mut cell = [0, 1, 2].map(|axis| self.micro_at(axis, voxel[axis], distance));
        loop {
            let [x, y, z] = [0, 1, 2].map(|axis| cell[axis] - voxel[axis] * MICRO_SIZE);
            if [x, y, z].iter().any(|c| !(0..MICRO_SIZE).contains(c)) {
                return None;
            }
            let micro = MicroPos::new(x as u8, y as u8, z as u8)?;
            let material = brick.get(micro);
            if stops(material) {
                return Some((micro, material, distance, face));
            }
            let (axis, next) = self.next(cell, 1);
            distance = next.max(distance);
            if distance > self.range {
                return None;
            }
            cell[axis] += self.sign[axis];
            face = Some(self.entered(axis));
        }
    }

    /// The microvoxel along one axis in which the ray is when it enters a voxel.
    fn micro_at(&self, axis: usize, voxel: i64, distance: f64) -> i64 {
        let point = self.offset[axis] + self.direction[axis] * distance;
        let mut cell = (point * MICRO_SIZE as f64).floor() as i64;
        let sign = self.sign[axis];
        if distance > 0.0 && self.direction[axis] != 0.0 {
            // A border that is reached at this very moment still lies ahead, or the ray could
            // slip through an edge here. Rounding can put the point beyond it, so the distance
            // of the border decides. A point that is too far back needs no correction: the next
            // step leaves that cell without moving on.
            let behind = cell + i64::from(sign < 0);
            if self.crossing(axis, behind) >= distance {
                cell -= sign;
            }
        }
        let first = voxel * MICRO_SIZE;
        cell.clamp(first, first + MICRO_SIZE - 1)
    }
}

#[cfg(test)]
mod tests {
    use hs_core::pos::WORLD_LIMIT;
    use proptest::prelude::*;

    use super::*;
    use crate::chunk::{Brick, Chunk};
    use crate::grid::{DEFAULT_MAX_REFINED, Rules};
    use crate::testing::batch;

    const AIR: MaterialId = MaterialId::AIR;
    const STONE: MaterialId = MaterialId(1);
    const GLASS: MaterialId = MaterialId(2);
    const HERE: SpaceId = SpaceId::DEFAULT;

    fn voxel(x: i64, y: i64, z: i64) -> VoxelPos {
        VoxelPos::new(x, y, z).unwrap()
    }

    fn here<T>(pos: T) -> InSpace<T> {
        InSpace { space: HERE, pos }
    }

    /// Air within 64 m of the origin, except for these voxels.
    fn world(stones: &[(i64, i64, i64)]) -> Grid {
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        for index in 0..64 {
            let pos = ChunkPos::new(index % 4 - 2, index / 16 - 2, index / 4 % 4 - 2).unwrap();
            grid.insert(here(pos), Chunk::uniform(AIR));
        }
        batch(&mut grid, |edit| {
            for &(x, y, z) in stones {
                edit.set(here(voxel(x, y, z)), STONE).unwrap();
            }
        });
        grid
    }

    /// A voxel, and a microvoxel in it.
    type MicroCell = ((i64, i64, i64), (u8, u8, u8));

    /// Fills single microvoxels of voxels that are otherwise air.
    fn add_micro(grid: &mut Grid, cells: &[MicroCell]) {
        batch(grid, |edit| {
            for &((x, y, z), (mx, my, mz)) in cells {
                let micro = MicroPos::new(mx, my, mz).unwrap();
                edit.set_micro(here(voxel(x, y, z)), micro, STONE).unwrap();
            }
        });
    }

    fn cast(grid: &Grid, origin: [f64; 3], direction: [f64; 3], range: f64) -> RayEnd {
        let ray = Ray::new(origin.into(), direction.into(), range).unwrap();
        grid.raycast(HERE, &ray, |material| material == STONE)
    }

    #[track_caller]
    fn hit(end: RayEnd) -> RayHit {
        match end {
            RayEnd::Hit(hit) => hit,
            other => panic!("expected a hit, got {other:?}"),
        }
    }

    #[test]
    fn hits_the_near_face_along_every_axis() {
        let grid = world(&[(0, 0, 0)]);
        for face in Face::ALL {
            let normal = face.normal().map(|n| n as f64);
            let origin = normal.map(|n| 0.5 + 5.0 * n);
            let expected = RayHit {
                voxel: voxel(0, 0, 0),
                micro: None,
                material: STONE,
                face: Some(face),
                distance: 4.5,
            };
            assert_eq!(
                cast(&grid, origin, normal.map(|n| -n), 20.0),
                RayEnd::Hit(expected)
            );
            assert_eq!(cast(&grid, origin, normal, 20.0), RayEnd::Nothing);
        }
    }

    #[test]
    fn stops_at_the_first_of_several() {
        let grid = world(&[(-5, 0, 0), (-9, 0, 0)]);
        let hit = hit(cast(&grid, [0.5, 0.5, 0.5], [-1.0, 0.0, 0.0], 20.0));
        assert_eq!((hit.voxel, hit.distance), (voxel(-5, 0, 0), 4.5));
    }

    #[test]
    fn range_includes_its_end() {
        let grid = world(&[(5, 0, 0)]);
        let cast = |range| cast(&grid, [0.0, 0.5, 0.5], [1.0, 0.0, 0.0], range);
        assert_eq!(hit(cast(5.0)).distance, 5.0);
        assert_eq!(cast(4.999), RayEnd::Nothing);
        assert_eq!(cast(0.0), RayEnd::Nothing);
    }

    #[test]
    fn range_can_end_inside_a_refined_voxel() {
        let mut grid = world(&[]);
        add_micro(&mut grid, &[((1, 0, 0), (4, 8, 8))]);
        let cast = |range| cast(&grid, [0.0, 0.53, 0.53], [1.0, 0.0, 0.0], range);
        assert_eq!(hit(cast(1.25)).distance, 1.25);
        assert_eq!(cast(1.249), RayEnd::Nothing);
    }

    #[test]
    fn starts_that_round_to_a_border_stay_in_their_voxel() {
        let mut grid = world(&[]);
        add_micro(
            &mut grid,
            &[((-1, 0, 0), (15, 0, 0)), ((-1, 1, 0), (15, 5, 0))],
        );
        // This is in voxel -1, but too close to 0 for the place inside it to be exact.
        let origin = [-1e-20, 0.01, 0.01];
        let inside = hit(cast(&grid, origin, [0.0, 1.0, 0.0], 5.0));
        assert_eq!((inside.voxel, inside.distance), (voxel(-1, 0, 0), 0.0));
        let above = hit(cast(&grid, [-1e-20, 0.5, 0.01], [0.0, 1.0, 0.0], 5.0));
        assert_eq!((above.voxel, above.distance), (voxel(-1, 1, 0), 0.8125));
    }

    #[test]
    fn the_caller_decides_what_stops_a_ray_but_air_never_does() {
        let mut grid = world(&[(8, 0, 0)]);
        batch(&mut grid, |edit| {
            edit.set(here(voxel(4, 0, 0)), GLASS).unwrap()
        });
        let ray = Ray::new([0.5; 3].into(), [1.0, 0.0, 0.0].into(), 20.0).unwrap();
        let first = |stops: fn(MaterialId) -> bool| hit(grid.raycast(HERE, &ray, stops)).voxel;
        assert_eq!(first(|material| material != GLASS), voxel(8, 0, 0));
        assert_eq!(first(|_| true), voxel(4, 0, 0));
    }

    #[test]
    fn starting_inside_a_solid_hits_it_at_once_without_a_face() {
        let grid = world(&[(-1, 0, 0)]);
        let hit = hit(cast(&grid, [-0.5, 0.5, 0.5], [0.0, 1.0, 0.0], 5.0));
        assert_eq!(
            (hit.voxel, hit.face, hit.distance),
            (voxel(-1, 0, 0), None, 0.0)
        );
    }

    #[test]
    fn a_ray_lying_on_a_floor_does_not_hit_the_floor() {
        let floor: Vec<_> = (0..20).map(|x| (x, 0, 0)).collect();
        let mut grid = world(&floor);
        let along = |grid: &Grid| cast(grid, [0.5, 1.0, 0.5], [1.0, 0.0, 0.0], 15.0);
        assert_eq!(along(&grid), RayEnd::Nothing);
        batch(&mut grid, |edit| {
            edit.set(here(voxel(10, 1, 0)), STONE).unwrap()
        });
        assert_eq!(hit(along(&grid)).voxel, voxel(10, 1, 0));
    }

    #[test]
    fn microvoxels_are_hit_and_missed_individually() {
        let mut grid = world(&[(3, 0, 0)]);
        add_micro(&mut grid, &[((1, 0, 0), (4, 8, 8))]);
        // Straight at it: 1 m, then 4 sixteenths.
        let hit_micro = hit(cast(&grid, [0.0, 0.53, 0.53], [1.0, 0.0, 0.0], 20.0));
        assert_eq!(hit_micro.voxel, voxel(1, 0, 0));
        assert_eq!(hit_micro.micro, MicroPos::new(4, 8, 8));
        assert_eq!(
            (hit_micro.face, hit_micro.distance),
            (Some(Face::XNeg), 1.25)
        );
        // From behind, its far side is 5 sixteenths into the voxel.
        let behind = hit(cast(&grid, [2.5, 0.53, 0.53], [-1.0, 0.0, 0.0], 20.0));
        assert_eq!((behind.face, behind.distance), (Some(Face::XPos), 1.1875));
        // Just past it, to the whole voxel behind.
        let past = hit(cast(&grid, [0.0, 0.57, 0.53], [1.0, 0.0, 0.0], 20.0));
        assert_eq!(
            (past.voxel, past.micro, past.distance),
            (voxel(3, 0, 0), None, 3.0)
        );
    }

    #[test]
    fn a_ray_passes_through_a_carved_tunnel() {
        let mut grid = world(&[(1, 0, 0), (2, 0, 0)]);
        batch(&mut grid, |edit| {
            for x in 0..16 {
                let micro = MicroPos::new(x, 3, 12).unwrap();
                edit.set_micro(here(voxel(1, 0, 0)), micro, AIR).unwrap();
            }
        });
        let (y, z) = (3.5 / 16.0, 12.5 / 16.0);
        let through = hit(cast(&grid, [0.0, y, z], [1.0, 0.0, 0.0], 20.0));
        assert_eq!((through.voxel, through.distance), (voxel(2, 0, 0), 2.0));
        let inside = hit(cast(&grid, [1.5, y, z], [0.0, 1.0, 0.0], 20.0));
        assert_eq!(inside.micro, MicroPos::new(8, 4, 12));
        assert_eq!(inside.distance, 0.5 / 16.0);
    }

    #[test]
    fn rays_do_not_slip_between_solids_that_touch_along_an_edge() {
        for (sx, sy) in [(1i64, 1i64), (1, -1), (-1, 1), (-1, -1)] {
            let direction = [sx as f64, sy as f64, 0.0];
            // Whole voxels: the ray passes exactly through their common edge.
            let grid = world(&[(sx, 0, 0), (0, sy, 0)]);
            hit(cast(&grid, [0.5, 0.5, 0.5], direction, 5.0));

            // The same with microvoxels, inside one voxel and across its border.
            for start in [8, 0, 15] {
                let at = |x: i64, y: i64| {
                    let cell = |c: i64| (c.div_euclid(16), c.rem_euclid(16) as u8);
                    let ((vx, mx), (vy, my)) = (cell(x), cell(y));
                    ((vx, vy, 0), (mx, my, 8))
                };
                for (x, y) in [(start, 8), (8, start), (start, start)] {
                    let mut grid = world(&[]);
                    add_micro(&mut grid, &[at(x + sx, y), at(x, y + sy)]);
                    let origin = [(x as f64 + 0.5) / 16.0, (y as f64 + 0.5) / 16.0, 0.53];
                    hit(cast(&grid, origin, direction, 1.0));
                }
            }
        }
    }

    #[test]
    fn an_unloaded_chunk_ends_a_ray_as_unknown() {
        let mut grid = world(&[(40, 0, 0)]);
        let missing = here(ChunkPos::new(0, 1, 0).unwrap());
        grid.remove(missing);
        let up = |range| cast(&grid, [0.5, 30.0, 0.5], [0.0, 1.0, 0.0], range);
        let unknown = |chunk, distance| RayEnd::Unknown { chunk, distance };
        assert_eq!(up(20.0), unknown(missing, 2.0));
        assert_eq!(up(1.5), RayEnd::Nothing);
        let inside = cast(&grid, [0.5, 40.0, 0.5], [0.0, 1.0, 0.0], 20.0);
        assert_eq!(inside, unknown(missing, 0.0));
        // Whatever comes first counts.
        let before = cast(&grid, [30.5, 0.5, 0.5], [1.0, 0.0, 0.0], 900.0);
        assert_eq!(hit(before).voxel, voxel(40, 0, 0));
    }

    #[test]
    fn works_at_the_edge_of_the_world() {
        let edge = WORLD_LIMIT - 1;
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        grid.insert(here(ChunkPos::MAX), Chunk::uniform(AIR));
        grid.insert(here(ChunkPos::MIN), Chunk::uniform(AIR));
        batch(&mut grid, |edit| {
            edit.set(here(voxel(edge, edge, edge)), STONE).unwrap();
            let micro = MicroPos::new(3, 3, 3).unwrap();
            edit.set_micro(here(VoxelPos::MIN), micro, STONE).unwrap();
        });
        let (high, low) = (edge as f64, -WORLD_LIMIT as f64);
        let end = cast(
            &grid,
            [high - 9.5, high + 0.5, high + 0.5],
            [1.0, 0.0, 0.0],
            50.0,
        );
        assert_eq!((hit(end).voxel, hit(end).distance), (VoxelPos::MAX, 9.5));
        let line = 3.5 / 16.0;
        let end = cast(
            &grid,
            [low + 8.0, low + line, low + line],
            [-1.0, 0.0, 0.0],
            50.0,
        );
        assert_eq!(
            (hit(end).micro, hit(end).distance),
            (MicroPos::new(3, 3, 3), 7.75)
        );
        // Out of the world, where there is nothing that could be loaded.
        let end = cast(
            &grid,
            [high - 9.5, high - 5.0, high + 0.5],
            [1.0, 0.0, 0.0],
            50.0,
        );
        assert_eq!(end, RayEnd::Nothing);
    }

    #[test]
    fn distances_stay_exact_over_a_long_way() {
        let direction = DVec3::new(1.0, 0.37, -0.21);
        let ray = Ray::new(DVec3::new(0.3, 0.4, 0.6), direction, MAX_RANGE).unwrap();
        let end = ray.point(1000.0).floor().as_i64vec3();
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        for step in 0..=2000 {
            let at = ray.point(f64::from(step) * 0.5).floor().as_i64vec3();
            for y in -1..=1 {
                for z in -1..=1 {
                    let near = voxel(at.x, at.y + 2 * y, at.z + 2 * z).chunk();
                    if grid.chunk(here(near)).is_none() {
                        grid.insert(here(near), Chunk::uniform(AIR));
                    }
                }
            }
        }
        batch(&mut grid, |edit| {
            edit.set(here(voxel(end.x, end.y, end.z)), STONE).unwrap()
        });
        let hit = hit(grid.raycast(HERE, &ray, |_| true));
        let point = ray.point(hit.distance);
        let face = hit.face.unwrap();
        let axis = face.normal().iter().position(|n| *n != 0).unwrap();
        let away = (point[axis] - point[axis].round()).abs();
        assert!(away < 1e-10, "{away} m from the face");
        assert_eq!(hit.voxel, voxel(end.x, end.y, end.z));
    }

    #[test]
    fn nonsense_is_refused() {
        let new = |origin: [f64; 3], direction: [f64; 3], range| {
            Ray::new(origin.into(), direction.into(), range).err()
        };
        let (zero, x) = ([0.0; 3], [1.0, 0.0, 0.0]);
        for direction in [zero, [f64::NAN, 1.0, 0.0], [f64::INFINITY, 1.0, 0.0]] {
            assert!(matches!(
                new(zero, direction, 1.0),
                Some(RayError::Direction(_))
            ));
        }
        for range in [-1.0, f64::NAN, f64::INFINITY, MAX_RANGE + 1.0] {
            assert!(matches!(new(zero, x, range), Some(RayError::Range(_))));
        }
        for far in [WORLD_LIMIT as f64, 1e300, f64::NAN, f64::NEG_INFINITY] {
            assert!(matches!(
                new([0.0, far, 0.0], x, 1.0),
                Some(RayError::Origin(_))
            ));
        }
    }

    #[test]
    fn the_length_of_the_direction_does_not_matter() {
        let grid = world(&[(5, 5, 0)]);
        for length in [1e-300, 1e-3, 1.0, 1e300] {
            let hit = hit(cast(&grid, [0.5, 0.5, 0.5], [length, length, 0.0], 20.0));
            assert_eq!(hit.voxel, voxel(5, 5, 0));
            assert!((hit.distance - 4.5 * 2f64.sqrt()).abs() < 1e-12);
        }
    }

    /// When a ray enters and leaves a box that is `margin` larger on every side.
    fn crossing(origin: DVec3, direction: DVec3, min: DVec3, size: f64, margin: f64) -> (f64, f64) {
        let (mut enter, mut leave) = (0f64, f64::INFINITY);
        for axis in 0..3 {
            let (low, high) = (min[axis] - margin, min[axis] + size + margin);
            if direction[axis] == 0.0 {
                // Without a margin, the lower side belongs to the box and the upper does not.
                let inside = if margin > 0.0 {
                    (low..=high).contains(&origin[axis])
                } else {
                    (low..high).contains(&origin[axis])
                };
                if !inside {
                    return (f64::INFINITY, f64::NEG_INFINITY);
                }
            } else {
                let a = (low - origin[axis]) / direction[axis];
                let b = (high - origin[axis]) / direction[axis];
                enter = enter.max(a.min(b));
                leave = leave.min(a.max(b));
            }
        }
        (enter, leave)
    }

    /// Coordinates that often lie exactly on borders of voxels and microvoxels.
    fn coordinate() -> impl Strategy<Value = f64> {
        prop_oneof![
            -9.0..9.0,
            (-9i32..9).prop_map(f64::from),
            (-18i32..18).prop_map(|n| f64::from(n) / 2.0),
            (-144i32..144).prop_map(|n| f64::from(n) / 16.0),
        ]
    }

    fn slope() -> impl Strategy<Value = f64> {
        prop_oneof![3 => -1.0..1.0, 2 => prop::sample::select(vec![0.0, 1.0, -1.0, 0.5, -0.5])]
    }

    type Cell = (i64, i64, i64);

    fn cell(range: std::ops::Range<i64>) -> impl Strategy<Value = Cell> {
        (range.clone(), range.clone(), range)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(150))]
        #[test]
        fn agrees_with_a_check_of_every_box(
            stones in prop::collection::vec(cell(-6..6), 0..150),
            carved in prop::collection::vec((cell(-4..4), prop::collection::vec(cell(0..16), 1..40)), 0..12),
            rays in prop::collection::vec(
                ((coordinate(), coordinate(), coordinate()), (slope(), slope(), slope()), 0.0..30.0), 40),
        ) {
            const TINY: f64 = 1e-9;
            let mut grid = world(&stones);
            batch(&mut grid, |edit| {
                for ((x, y, z), cells) in &carved {
                    let mut brick = Brick::filled(AIR);
                    for &(mx, my, mz) in cells {
                        brick.set(MicroPos::new(mx as u8, my as u8, mz as u8).unwrap(), STONE);
                    }
                    edit.set_brick(here(voxel(*x, *y, *z)), AIR, brick).unwrap();
                }
            });
            // Read back from the grid, because later entries replace earlier ones.
            let mut boxes = Vec::new();
            for (x, y, z) in stones.iter().copied().chain(carved.iter().map(|(at, _)| *at)) {
                let at = voxel(x, y, z);
                let corner = DVec3::new(x as f64, y as f64, z as f64);
                match grid.cell(here(at)).unwrap().solid {
                    Solid::Whole(_) => boxes.push((at, None, corner, 1.0)),
                    Solid::Refined { brick, .. } => {
                        for index in 0..MicroPos::COUNT {
                            let micro = MicroPos::from_index(index).unwrap();
                            if brick.get(micro) == STONE {
                                let inner = DVec3::new(micro.x().into(), micro.y().into(), micro.z().into());
                                boxes.push((at, Some(micro), corner + inner / 16.0, 1.0 / 16.0));
                            }
                        }
                    }
                }
            }

            for (origin, direction, range) in rays {
                let (origin, direction) = (DVec3::from(origin), DVec3::from(direction));
                if direction == DVec3::ZERO {
                    continue;
                }
                let direction = direction.normalize();
                // The first box that the ray truly passes through has to be hit. Before that,
                // only a box that it touches may be.
                let first = boxes.iter()
                    .map(|b| crossing(origin, direction, b.2, b.3, 0.0))
                    .filter(|(enter, leave)| leave - enter > TINY)
                    .map(|(enter, _)| enter)
                    .fold(f64::INFINITY, f64::min);
                match cast(&grid, origin.into(), direction.into(), range) {
                    RayEnd::Nothing => prop_assert!(first > range - TINY, "missed a box at {}", first),
                    RayEnd::Unknown { .. } => prop_assert!(false, "everything is loaded"),
                    RayEnd::Hit(hit) => {
                        prop_assert!(hit.distance <= range);
                        prop_assert!(hit.distance <= first + TINY, "{:?}, but first is {}", hit, first);
                        let found = boxes.iter().find(|b| (b.0, b.1) == (hit.voxel, hit.micro));
                        let &(_, _, min, size) = found.expect("hit something that is not there");
                        let (enter, leave) = crossing(origin, direction, min, size, TINY);
                        prop_assert!(enter <= leave, "{:?} is not on the way", hit);
                        prop_assert!((hit.distance - enter).abs() < 1e-6, "{:?}, but enters at {}", hit, enter);
                        let point = origin + direction * hit.distance;
                        match hit.face {
                            None => prop_assert_eq!(hit.distance, 0.0),
                            Some(face) => {
                                let normal = DVec3::from(face.normal().map(|n| n as f64));
                                prop_assert!(normal.dot(direction) < 0.0, "hit from behind");
                                let from_middle = (point - (min + size / 2.0)).dot(normal);
                                prop_assert!((from_middle - size / 2.0).abs() < TINY, "{:?} is not on its face", hit);
                            }
                        }
                    }
                }
            }
        }
    }
}
