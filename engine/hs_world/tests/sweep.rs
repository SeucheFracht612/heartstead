//! Compares sweeps with a second, much simpler program that looks at every solid cell.

use glam::{DVec3, dvec3};
use hs_core::{
    pos::{ChunkPos, Face, InSpace, MicroPos, SpaceId, VoxelPos, WORLD_LIMIT},
    rng::{Rng, Seed},
};
use hs_world::{
    chunk::{Brick, Chunk},
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
    sweep::Aabb,
};

const AIR: MaterialId = MaterialId::AIR;
const STONE: MaterialId = MaterialId(1);
/// Does not stop anything.
const WEB: MaterialId = MaterialId(2);
const SPACE: SpaceId = SpaceId(3);

fn here<T>(pos: T) -> InSpace<T> {
    InSpace { space: SPACE, pos }
}

fn stops(material: MaterialId) -> bool {
    material != WEB
}

fn shape(min: DVec3, size: DVec3) -> Aabb {
    Aabb {
        min,
        max: min + size,
    }
}

/// A world, and every solid part of it that is close to the middle.
struct Scene {
    grid: Grid,
    solids: Vec<Aabb>,
}

/// Random voxels around a place. Some chunks may be missing, or lie outside the world.
fn scene(middle: [i64; 3], rng: &mut Rng) -> Scene {
    let mut grid = Grid::new(Rules::all_solid(32 * 32 * 32));
    let chunk_of = |[x, y, z]: [i64; 3]| {
        let [x, y, z] = [x, y, z].map(|n| n.div_euclid(32));
        ChunkPos::new(x, y, z).ok()
    };
    let missing = rng.below(3) == 0;
    let around = |reach: i64| {
        let all = move || -reach..=reach;
        all().flat_map(move |x| all().flat_map(move |y| all().map(move |z| [x, y, z])))
    };
    for step in around(1) {
        let place = [0, 1, 2].map(|axis| middle[axis] + step[axis] * 32);
        if let Some(at) = chunk_of(place)
            && !(missing && rng.below(3) == 0)
        {
            grid.insert(here(at), Chunk::uniform(AIR));
        }
    }
    let density = 1 + rng.below(12);
    let mut solids = vec![];
    for step in around(5) {
        let place = [0, 1, 2].map(|axis| middle[axis] + step[axis]);
        let corner = DVec3::from(place.map(|n| n as f64));
        let voxel = VoxelPos::new(place[0], place[1], place[2]);
        let known = voxel.is_ok_and(|voxel| grid.chunk(here(voxel.chunk())).is_some());
        let Some(voxel) = voxel.ok().filter(|_| known) else {
            solids.push(shape(corner, DVec3::ONE));
            continue;
        };
        let mut edit = grid.edit();
        match rng.below(density + 3) {
            0 => {
                edit.set(here(voxel), STONE).unwrap();
                solids.push(shape(corner, DVec3::ONE));
            }
            1 => _ = edit.set(here(voxel), WEB).unwrap(),
            2 => {
                let mut brick = Brick::filled(if rng.below(2) == 0 { AIR } else { WEB });
                for _ in 0..rng.below(20) {
                    let micro = MicroPos::from_index(rng.below(4096) as usize).unwrap();
                    if brick.set(micro, STONE) != STONE {
                        let cell = [micro.x(), micro.y(), micro.z()].map(f64::from);
                        let corner = corner + DVec3::from(cell) / 16.0;
                        solids.push(shape(corner, DVec3::splat(1.0 / 16.0)));
                    }
                }
                edit.set_brick(here(voxel), STONE, brick).unwrap();
            }
            _ => {}
        }
        edit.commit();
    }
    Scene { grid, solids }
}

fn overlap(a: &Aabb, b: &Aabb, axis: usize) -> bool {
    a.min[axis] < b.max[axis] && b.min[axis] < a.max[axis]
}

/// Where a side has to stop, found by looking at everything there is.
fn slow_sweep(solids: &[Aabb], shape: &Aabb, face: Face, end: f64) -> Option<f64> {
    let axis = face as usize / 2;
    let up = face as usize % 2 == 1;
    let across = [(axis + 1) % 3, (axis + 2) % 3];
    let hits = (solids.iter()).filter(|solid| across.iter().all(|&a| overlap(solid, shape, a)));
    if up {
        let lead = shape.max[axis];
        let ahead = hits.filter(|solid| solid.max[axis] > lead && solid.min[axis] < end);
        ahead
            .map(|solid| solid.min[axis].max(lead))
            .min_by(f64::total_cmp)
    } else {
        let lead = shape.min[axis];
        let ahead = hits.filter(|solid| solid.min[axis] < lead && solid.max[axis] > end);
        ahead
            .map(|solid| solid.max[axis].min(lead))
            .max_by(f64::total_cmp)
    }
}

/// Places where rounding, borders of chunks, or the edge of the world could cause trouble.
fn middles() -> [[i64; 3]; 7] {
    let edge = WORLD_LIMIT;
    [
        [0, 0, 0],
        [16, 16, 16],
        [-1_000_003, 77, 1 << 20],
        [edge - 1, 3, 3],
        [3, -edge, 3],
        [3, 40, edge - 2],
        [-edge + 2, edge - 3, -edge],
    ]
}

/// Mostly sizes and places in 1/1024 m, but also any others.
fn number(rng: &mut Rng, most: u32) -> f64 {
    match rng.below(4) {
        0 => f64::from(rng.unit_f32()) * f64::from(most),
        1 => f64::from(rng.below(most * 16)) / 16.0,
        _ => f64::from(rng.below(most * 1024)) / 1024.0,
    }
}

#[test]
fn sweeps_stop_at_the_first_solid_cell() {
    let (mut hits, mut stuck, mut free) = (0, 0, 0);
    for (round, middle) in (0..140).flat_map(|round| middles().map(|middle| (round, middle))) {
        let mut rng = Rng::new(Seed(round).derive(&format!("{middle:?}")));
        let Scene { grid, solids } = scene(middle, &mut rng);
        for _ in 0..60 {
            let mut some = |most| {
                let [x, y, z] = [0; 3].map(|_| number(&mut rng, most));
                dvec3(x, y, z)
            };
            let start = DVec3::from(middle.map(|n| n as f64)) - 2.0;
            let shape = shape(start + some(2), some(3) + 1.0 / 1024.0);
            let face = Face::ALL[rng.below(6) as usize];
            let axis = face as usize / 2;
            let way = number(&mut rng, 2);
            let end = match face as usize % 2 {
                1 => shape.max[axis] + way,
                _ => shape.min[axis] - way,
            };
            let expected = slow_sweep(&solids, &shape, face, end);
            let found = grid.sweep(SPACE, &shape, face, end, stops);
            assert_eq!(found, expected, "{shape:?} to {face:?} {end} in {middle:?}");
            match found {
                Some(at) if at == shape.max[axis] || at == shape.min[axis] => stuck += 1,
                Some(_) => hits += 1,
                None => free += 1,
            }

            let nothing = |solid: &Aabb| (0..3).any(|axis| !overlap(solid, &shape, axis));
            let expected = solids.iter().all(nothing);
            assert_eq!(grid.is_free(SPACE, &shape, stops), expected, "{shape:?}");
        }
    }
    assert!(
        hits > 5000 && stuck > 5000 && free > 5000,
        "{hits} {stuck} {free}"
    );
}

#[test]
fn going_nowhere_or_backwards_stops_nothing() {
    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    grid.insert(here(ChunkPos::new(0, 0, 0).unwrap()), Chunk::uniform(STONE));
    let shape = shape(dvec3(4.0, 5.0, 6.0), DVec3::ONE);
    for (face, lead, back) in [(Face::XPos, 5.0, 4.5), (Face::YNeg, 5.0, 5.5)] {
        assert_eq!(grid.sweep(SPACE, &shape, face, lead, stops), None);
        assert_eq!(grid.sweep(SPACE, &shape, face, back, stops), None);
    }
}

#[test]
fn boxes_that_only_touch_do_not_overlap() {
    let mut rng = Rng::new(Seed(1));
    let mut found = [0; 2];
    for _ in 0..10_000 {
        // Such coarse steps that sides are often at the same place.
        let mut some = |first: u32| {
            let [x, y, z] = [0; 3].map(|_: u32| f64::from(first + rng.below(4)));
            dvec3(x, y, z)
        };
        let [a, b] = [0; 2].map(|_: u32| shape(some(0), some(1)));
        let expected = (0..3).all(|axis| overlap(&a, &b, axis));
        assert_eq!(a.overlaps(&b), expected, "{a:?} {b:?}");
        found[usize::from(expected)] += 1;
    }
    assert!(found.iter().all(|&count| count > 1000), "{found:?}");
}
