//! Compares meshes with a second, much simpler program that looks at one cell after the other.

use std::collections::HashMap;

use hs_core::{
    pos::{ChunkPos, Face, InSpace, LocalPos, MicroPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_render::{Around, Detail, Mesh, Mesher, limits};
use hs_world::{
    chunk::{Brick, Chunk, Solid},
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
};

const AIR: MaterialId = MaterialId::AIR;
const DETAILS: [usize; 5] = [16, 8, 4, 2, 1];

fn here<T>(pos: T) -> InSpace<T> {
    InSpace {
        space: SpaceId(3),
        pos,
    }
}

fn detail(cells: usize) -> Detail {
    let mut detail = Detail::FULL;
    while detail.cells() != cells {
        detail = detail.coarser().unwrap();
    }
    detail
}

fn local([x, y, z]: [usize; 3]) -> LocalPos {
    LocalPos::new(x as u8, y as u8, z as u8).unwrap()
}

fn micro([x, y, z]: [usize; 3]) -> MicroPos {
    MicroPos::new(x as u8, y as u8, z as u8).unwrap()
}

/// All positions in a cube with edges of this length.
fn all(size: usize) -> impl Iterator<Item = [usize; 3]> {
    (0..size * size * size).map(move |i| [i % size, i / size / size, i / size % size])
}

/// The two directions along a side, given the axis that it looks along.
fn along(axis: usize) -> [usize; 2] {
    [[1, 2], [0, 2], [0, 1]][axis]
}

/// What a mesh shows of one layer of cells in one voxel, seen from one side. Air where nothing is.
type Shown = HashMap<(usize, [usize; 3], usize), [[MaterialId; 16]; 16]>;

/// Takes a mesh apart into single cells. Panics if two quads overlap.
fn take_apart(mesh: &Mesh) -> Shown {
    let mut shown = Shown::new();
    for (side, face) in Face::ALL.into_iter().enumerate() {
        let axis = side / 2;
        let [a, b] = along(axis);
        for quad in mesh.side(face) {
            let (low, high) = quad.corners(face);
            let (low, high) = (low.map(usize::from), high.map(usize::from));
            assert_eq!(low[axis], high[axis], "a quad is flat");
            assert!(low[a] < high[a] && low[b] < high[b], "a quad has an area");
            assert!(high.iter().all(|&n| n <= 512), "a quad stays in its chunk");
            assert_ne!(quad.material(), AIR);
            // The cells behind it.
            let layer = low[axis] - side % 2;
            // The part of it that is in one voxel.
            let part = |along: usize, voxel: usize| {
                let start = voxel * 16;
                low[along].max(start) - start..high[along].min(start + 16) - start
            };
            for i in low[a] / 16..high[a].div_ceil(16) {
                for j in low[b] / 16..high[b].div_ceil(16) {
                    let mut voxel = [0; 3];
                    (voxel[axis], voxel[a], voxel[b]) = (layer / 16, i, j);
                    let cells = shown.entry((side, voxel, layer % 16)).or_default();
                    for cell in &mut cells[part(a, i)] {
                        for cell in &mut cell[part(b, j)] {
                            assert_eq!(*cell, AIR, "two quads overlap");
                            *cell = quad.material();
                        }
                    }
                }
            }
        }
    }
    shown
}

/// The cells of a voxel. In coarse detail, a block is solid if anything in it is, and has the
/// material of its uppermost solid cell.
fn cells(solid: Solid<'_>, detail: usize) -> Vec<MaterialId> {
    let brick = match solid {
        Solid::Whole(material) => return vec![material; 4096],
        Solid::Refined { brick, .. } => brick,
    };
    let block = 16 / detail;
    let mut coarse = vec![AIR; 4096];
    for pos in all(16) {
        let material = brick.get(micro(pos));
        if material != AIR {
            coarse[index(pos.map(|n| n / block))] = material;
        }
    }
    all(16)
        .map(|pos| coarse[index(pos.map(|n| n / block))])
        .collect()
}

#[test]
fn unknown_neighbours_are_remembered() {
    let center = ChunkPos::new(5, 6, 7).unwrap();
    let at = |face: Face| {
        let [x, y, z] = face.normal();
        here(center.offset(x, y, z).unwrap())
    };
    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    grid.insert(here(center), Chunk::uniform(MaterialId(1)));
    for (index, face) in Face::ALL.into_iter().enumerate() {
        assert!(Around::of(&grid, here(center)).is_none());
        grid.insert(at(face), Chunk::uniform(MaterialId(index as u16)));
    }
    let before = Around::of(&grid, here(center)).unwrap();
    assert_eq!(before.chunk(), &Chunk::uniform(MaterialId(1)));
    for (index, face) in Face::ALL.into_iter().enumerate() {
        let expected = Chunk::uniform(MaterialId(index as u16));
        assert_eq!(before.neighbour(face), Some(&expected));
    }

    grid.remove(at(Face::YPos)).unwrap();
    grid.insert(at(Face::ZNeg), Chunk::uniform(MaterialId(9)));
    grid.insert(here(center), Chunk::uniform(MaterialId(8)));
    let after = before.again(&grid, here(center)).unwrap();
    assert_eq!(after.chunk(), &Chunk::uniform(MaterialId(8)));
    let neighbour = |face| after.neighbour(face).unwrap().uniform_solid().unwrap().0;
    assert_eq!(Face::ALL.map(neighbour), [0, 1, 2, 3, 9, 5]);
    grid.remove(here(center)).unwrap();
    assert!(before.again(&grid, here(center)).is_none());

    // Beyond the edge of the world, there is nothing to know.
    let corner = here(ChunkPos::MAX);
    grid.insert(corner, Chunk::uniform(MaterialId(1)));
    for face in [Face::XNeg, Face::YNeg, Face::ZNeg] {
        let [x, y, z] = face.normal();
        let pos = ChunkPos::MAX.offset(x, y, z).unwrap();
        grid.insert(here(pos), Chunk::uniform(MaterialId(1)));
    }
    let around = Around::of(&grid, corner).unwrap();
    assert_eq!(around.neighbour(Face::YPos), None);
    assert!(around.neighbour(Face::YNeg).is_some());
}

fn index([x, y, z]: [usize; 3]) -> usize {
    (y * 16 + z) * 16 + x
}

/// The mesh of the chunk at `at` has to be exactly what this finds.
fn check(grid: &Grid, at: ChunkPos, detail: usize, mesh: &Mesh) {
    let mut shown = take_apart(mesh);
    let chunk = grid.chunk(here(at)).unwrap();
    for pos in all(32) {
        let solid = chunk.cell(local(pos)).solid;
        if matches!(solid, Solid::Whole(AIR)) {
            continue;
        }
        let whole = matches!(solid, Solid::Whole(_));
        let own = (!whole).then(|| cells(solid, detail));
        for (side, face) in Face::ALL.into_iter().enumerate() {
            let axis = side / 2;
            let normal = face.normal();
            let voxel = at.voxel(local(pos));
            // Coarse cells in the same chunk, but the real ones in another chunk.
            let next = voxel.offset(normal[0], normal[1], normal[2]);
            let (next, same) = next.map_or((Solid::Whole(MaterialId(1)), false), |next| {
                let solid = grid.cell(here(next)).unwrap().solid;
                (solid, next.chunk() == at)
            });
            // Only the outer layer of a whole voxel can be seen.
            let outer = if side % 2 == 1 { 15 } else { 0 };
            // Nothing needs a closer look between two whole voxels.
            if let (Solid::Whole(material), Solid::Whole(next)) = (solid, next) {
                let found = shown.remove(&(side, pos, outer)).unwrap_or_default();
                let expected = if next == AIR { material } else { AIR };
                let fine = found.as_flattened().iter().all(|cell| *cell == expected);
                assert!(fine, "{face:?} of voxel {pos:?} with detail {detail}");
                continue;
            }
            let own = own.clone().unwrap_or_else(|| cells(solid, detail));
            let next = cells(next, if same { detail } else { 16 });
            for layer in 0..16 {
                if whole && layer != outer {
                    continue;
                }
                let found = shown.remove(&(side, pos, layer)).unwrap_or_default();
                let [a, b] = along(axis);
                let cell = |i: usize, j: usize| {
                    let mut cell = [0; 3];
                    (cell[axis], cell[a], cell[b]) = (layer, i, j);
                    cell
                };
                let opposite = |i: usize, j: usize| {
                    let mut cell = cell(i, j);
                    if layer == outer {
                        cell[axis] = 15 - outer;
                        return next[index(cell)];
                    }
                    cell[axis] = if side % 2 == 1 { layer + 1 } else { layer - 1 };
                    own[index(cell)]
                };
                // A block of cells shows its side if any of the cells next to it is open.
                let block = if whole { 16 } else { 16 / detail };
                let mut open = [[false; 16]; 16];
                for i in 0..16 {
                    for j in 0..16 {
                        open[i / block][j / block] |= opposite(i, j) == AIR;
                    }
                }
                for i in 0..16 {
                    for j in 0..16 {
                        let material = own[index(cell(i, j))];
                        let visible = open[i / block][j / block];
                        let expected = if visible { material } else { AIR };
                        assert_eq!(
                            found[i][j],
                            expected,
                            "{face:?} of cell {:?} in voxel {pos:?} with detail {detail}",
                            cell(i, j)
                        );
                    }
                }
            }
        }
    }
    assert!(shown.is_empty(), "there are sides where nothing is");
}

fn random_brick(rng: &mut Rng) -> Brick {
    let kinds = 1 + rng.below(3);
    let kind = rng.below(5);
    let level = rng.below(16) as usize;
    let axis = rng.below(3) as usize;
    let up = rng.below(2) == 0;
    let cells: Vec<_> = all(16)
        .map(|pos| {
            let solid = match kind {
                // Slabs, whose larger sides can hide a neighbour.
                0 | 1 => (pos[axis] <= level) == up,
                // Almost empty, almost full, and noise.
                2 => rng.below(200) == 0,
                3 => rng.below(200) != 0,
                _ => rng.below(2) == 0,
            };
            let material = 1 + (pos[0] as u32 / 5 + pos[1] as u32 / 7) % kinds;
            MaterialId(if solid { material as u16 } else { 0 })
        })
        .collect();
    Brick::from_cells(&cells)
}

fn random_chunk(rng: &mut Rng) -> Chunk {
    let kinds = 1 + rng.below(4);
    let kind = rng.below(6);
    let (a, b) = (rng.below(4), rng.below(4));
    let ground = rng.below(32);
    let solids: Vec<_> = all(32)
        .map(|pos| {
            let [x, y, z] = pos.map(|n| n as u32);
            let solid = match kind {
                0 => return MaterialId(rng.below(2) as u16),
                1 => y * 4 < ground * 4 + x * a + z * b,
                2 => rng.below(40) != 0,
                3 => rng.below(40) == 0,
                4 => (x / 4 + y / 4 + z / 4) % 2 == 0,
                _ => (x + y + z) % 2 == 0,
            };
            let material = 1 + (x / 3 + y / 5 * z / 7) % kinds;
            MaterialId(if solid { material as u16 } else { 0 })
        })
        .collect();
    match rng.below(5) {
        0 => Chunk::uniform(MaterialId(rng.below(2) as u16)),
        _ => Chunk::from_solids(&solids),
    }
}

/// Refines some voxels of a chunk, most of them at its border.
fn refine(grid: &mut Grid, rng: &mut Rng, at: ChunkPos) {
    let mut edit = grid.edit();
    for _ in 0..rng.below(80) {
        let mut pos = [0; 3].map(|_: usize| rng.below(32) as usize);
        if rng.below(3) > 0 {
            pos[rng.below(3) as usize] = rng.below(2) as usize * 31;
        }
        // Often several in a row.
        for _ in 0..1 + rng.below(3) {
            let voxel = here(at.voxel(local(pos)));
            let brick = random_brick(rng);
            edit.set_brick(voxel, MaterialId(9), brick).unwrap();
            let axis = rng.below(3) as usize;
            pos[axis] = (pos[axis] + 1).min(31);
        }
    }
    edit.commit();
}

fn neighbours(at: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    let normals = Face::ALL.map(Face::normal);
    (normals.into_iter()).filter_map(move |[x, y, z]| at.offset(x, y, z))
}

/// A chunk with all of its neighbours.
fn random_grid(rng: &mut Rng, at: ChunkPos) -> Grid {
    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    for pos in neighbours(at).chain([at]) {
        grid.insert(here(pos), random_chunk(rng));
        refine(&mut grid, rng, pos);
    }
    grid
}

/// One chunk with nothing but air around it.
fn alone(chunk: Chunk) -> (Grid, ChunkPos) {
    let at = ChunkPos::new(-5, 7, 0).unwrap();
    let mut grid = Grid::new(Rules::all_solid(LocalPos::COUNT));
    for pos in neighbours(at) {
        grid.insert(here(pos), Chunk::uniform(AIR));
    }
    grid.insert(here(at), chunk);
    (grid, at)
}

fn mesh(grid: &Grid, at: ChunkPos) -> Mesh {
    let around = Around::of(grid, here(at)).unwrap();
    Mesher::new().mesh(&around, Detail::FULL)
}

fn count(mesh: &Mesh) -> [usize; 6] {
    Face::ALL.map(|face| mesh.side(face).len())
}

#[test]
fn random_chunks_have_exactly_the_right_sides() {
    let threads = (0..8).map(|thread| {
        std::thread::spawn(move || {
            let mut rng = Rng::new(Seed(thread));
            // The same one for all chunks, so that nothing is left over from the last.
            let mut mesher = Mesher::new();
            for round in 0..12 {
                // Also in the corners of the world, where three neighbours do not exist.
                let at = [
                    ChunkPos::new(-1, 0, 1).unwrap(),
                    ChunkPos::MIN,
                    ChunkPos::MAX,
                ][round % 5 % 3];
                let mut grid = random_grid(&mut rng, at);
                if round % 4 == 3 {
                    // Most of the ground is like this, and has a shortcut.
                    grid.insert(here(at), Chunk::uniform(MaterialId(5)));
                }
                let around = Around::of(&grid, here(at)).unwrap();
                for cells in DETAILS {
                    let mesh = mesher.mesh(&around, detail(cells));
                    assert_eq!(mesh.detail(), detail(cells));
                    assert!(!around.is_hidden() || mesh.quads().is_empty());
                    check(&grid, at, cells, &mesh);
                }
            }
        })
    });
    let threads: Vec<_> = threads.collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
}

#[test]
fn a_single_voxel_has_six_sides_in_the_right_places() {
    let (mut grid, at) = alone(Chunk::uniform(AIR));
    let mut edit = grid.edit();
    let voxel = here(at.voxel(local([1, 2, 3])));
    edit.set(voxel, MaterialId(65_535)).unwrap();
    edit.commit();
    let mesh = mesh(&grid, at);
    let (low, high) = ([16, 32, 48], [32, 48, 64]);
    for (side, face) in Face::ALL.into_iter().enumerate() {
        let [quad] = mesh.side(face) else {
            panic!("{face:?} should be one quad");
        };
        assert_eq!(quad.material(), MaterialId(65_535));
        let (mut from, mut to) = (low, high);
        let plane = if side % 2 == 1 { high } else { low }[side / 2];
        (from[side / 2], to[side / 2]) = (plane, plane);
        assert_eq!(quad.corners(face), (from, to), "{face:?}");
    }
}

#[test]
fn flat_ground_becomes_one_quad_per_material() {
    let ground = |kinds: usize| {
        let solids: Vec<_> = all(32)
            .map(|[x, y, _]| match y {
                0..10 => MaterialId((1 + x * kinds / 32) as u16),
                _ => AIR,
            })
            .collect();
        let (grid, at) = alone(Chunk::from_solids(&solids));
        count(&mesh(&grid, at))
    };
    assert_eq!(ground(1), [1; 6]);
    assert_eq!(ground(2), [1, 1, 2, 2, 2, 2]);
}

#[test]
fn chunks_without_visible_sides_are_known_in_advance() {
    let stone = || Chunk::uniform(MaterialId(1));
    let hidden = |grid: &Grid, at| Around::of(grid, here(at)).unwrap().is_hidden();
    let (grid, at) = alone(Chunk::uniform(AIR));
    assert!(hidden(&grid, at));
    let (mut grid, at) = alone(stone());
    assert!(!hidden(&grid, at));
    assert_eq!(count(&mesh(&grid, at)), [1; 6]);
    // Buried, which is most of the ground.
    neighbours(at).for_each(|pos| _ = grid.insert(here(pos), stone()));
    assert!(hidden(&grid, at));
    assert_eq!(count(&mesh(&grid, at)), [0; 6]);
    // Every one of the neighbours counts.
    for (side, pos) in neighbours(at).enumerate() {
        grid.insert(here(pos), Chunk::uniform(AIR));
        assert!(!hidden(&grid, at));
        let mut expected = [0; 6];
        expected[side] = 1;
        assert_eq!(count(&mesh(&grid, at)), expected);
        grid.insert(here(pos), stone());
    }
}

#[test]
fn a_chunk_waits_for_every_neighbour() {
    let (mut grid, at) = alone(Chunk::uniform(MaterialId(1)));
    for pos in neighbours(at).chain([at]) {
        let chunk = grid.remove(here(pos)).unwrap();
        assert!(Around::of(&grid, here(at)).is_none(), "without {pos}");
        grid.insert(here(pos), chunk.chunk().clone());
        assert!(Around::of(&grid, here(at)).is_some());
    }
    // The same place in another space is another place.
    let elsewhere = InSpace {
        space: SpaceId(0),
        pos: at,
    };
    assert!(Around::of(&grid, elsewhere).is_none());
}

#[test]
fn nothing_is_visible_through_the_edge_of_the_world() {
    let at = ChunkPos::MAX;
    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    grid.insert(here(at), Chunk::uniform(MaterialId(1)));
    neighbours(at).for_each(|pos| _ = grid.insert(here(pos), Chunk::uniform(AIR)));
    assert_eq!(count(&mesh(&grid, at)), [1, 0, 1, 0, 1, 0]);
    assert_eq!(at.voxel(local([31; 3])), VoxelPos::MAX);
}

#[test]
fn too_much_detail_becomes_coarser_until_it_fits() {
    let chequered: Vec<_> = all(16)
        .map(|[x, y, z]| MaterialId(((x + y + z) % 2) as u16))
        .collect();
    let brick = Brick::from_cells(&chequered);
    // Each has 12,288 sides in full detail, and none is next to another.
    let world = |refined: usize| {
        let (mut grid, at) = alone(Chunk::uniform(AIR));
        let mut edit = grid.edit();
        for pos in all(32)
            .filter(|pos| pos.iter().sum::<usize>() % 2 == 0)
            .take(refined)
        {
            edit.set_brick(here(at.voxel(local(pos))), MaterialId(1), brick.clone())
                .unwrap();
        }
        edit.commit();
        mesh(&grid, at)
    };
    let fits = world(limits::MESH_QUADS / 12_288);
    assert_eq!(fits.detail(), Detail::FULL);
    assert!(fits.quads().len() > limits::MESH_QUADS - 12_288);
    let coarser = world(limits::MESH_QUADS / 12_288 + 1);
    assert_eq!(coarser.detail(), Detail::FULL.coarser().unwrap());
    // Every block has something in it, so all that is left are whole voxels.
    assert_eq!(coarser.quads().len(), 86 * 6);
    // The most sides that a chunk can ever have in the coarsest detail.
    assert_eq!(world(LocalPos::COUNT / 2).quads().len(), 98_304);
}
