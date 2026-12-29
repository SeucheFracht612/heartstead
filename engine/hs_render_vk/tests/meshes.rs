//! Draws the meshes of chunks. The Vulkan validation layers watch, as in the other tests.

mod common;

use std::sync::Arc;

use common::{BACKGROUND, Checked, SIZE, assert_close, centre, empty, point, renderer};
use glam::Vec3;
use hs_core::{
    pos::{
        CHUNK_SIZE, ChunkPos, Face, InSpace, LocalPos, MicroPos, SpaceId, VoxelPos, WORLD_LIMIT,
    },
    rng::{Rng, Seed},
};
use hs_render::{
    Around, Box3, Color, Detail, Drawn, Frame, MISSING, Mesh, MeshAt, MeshChanges, MeshId, Mesher,
    Point, RenderError, Renderer, limits,
};
use hs_world::{
    chunk::{Brick, Chunk, Solid},
    grid::{Grid, Rules},
    material::MaterialId,
};

const AIR: MaterialId = MaterialId::AIR;

fn here(pos: ChunkPos) -> InSpace<ChunkPos> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos,
    }
}

fn neighbours(at: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    let normals = Face::ALL.map(Face::normal);
    (normals.into_iter()).filter_map(move |[x, y, z]| at.offset(x, y, z))
}

fn all_local() -> impl Iterator<Item = LocalPos> {
    (0..LocalPos::COUNT as u32).map(|i| {
        let (x, y, z) = (i % 32, i / 1024, i / 32 % 32);
        LocalPos::new(x as u8, y as u8, z as u8).unwrap()
    })
}

fn all_micro() -> impl Iterator<Item = MicroPos> {
    (0..MicroPos::COUNT as u32).map(|i| {
        let (x, y, z) = (i % 16, i / 256, i / 16 % 16);
        MicroPos::new(x as u8, y as u8, z as u8).unwrap()
    })
}

/// One chunk with nothing but air around it.
fn alone(at: ChunkPos, chunk: Chunk, bricks: &[(LocalPos, Brick)]) -> Grid {
    let mut grid = Grid::new(Rules::all_solid(LocalPos::COUNT));
    neighbours(at).for_each(|pos| _ = grid.insert(here(pos), Chunk::uniform(AIR)));
    grid.insert(here(at), chunk);
    let mut edit = grid.edit();
    for (local, brick) in bricks {
        let voxel = InSpace {
            space: SpaceId::DEFAULT,
            pos: at.voxel(*local),
        };
        edit.set_brick(voxel, MaterialId(1), brick.clone()).unwrap();
    }
    edit.commit();
    grid
}

fn mesh(grid: &Grid, at: ChunkPos, detail: Detail) -> Arc<Mesh> {
    let around = Around::of(grid, here(at)).unwrap();
    Arc::new(Mesher::new().mesh(&around, detail))
}

/// The mesh of a chunk without neighbours that is full of one material.
fn full(material: u16) -> Arc<Mesh> {
    let at = ChunkPos::new(0, 0, 0).unwrap();
    let grid = alone(at, Chunk::uniform(MaterialId(material)), &[]);
    mesh(&grid, at, Detail::FULL)
}

fn add(meshes: &[(u64, &Arc<Mesh>)]) -> MeshChanges {
    MeshChanges {
        add: (meshes.iter())
            .map(|&(id, mesh)| (MeshId(id), mesh.clone()))
            .collect(),
        remove: vec![],
    }
}

/// Every cell of a chunk as a box of its own. The renderer has been drawing those correctly since
/// before there were meshes.
fn boxes(grid: &Grid, at: ChunkPos, color: impl Fn(MaterialId) -> Color) -> Vec<Box3> {
    let mut boxes = vec![];
    for local in all_local() {
        let voxel = at.voxel(local);
        match grid.chunk(here(at)).unwrap().cell(local).solid {
            Solid::Whole(AIR) => {}
            Solid::Whole(material) => boxes.push(Box3 {
                at: Point {
                    voxel,
                    offset: Vec3::ZERO,
                },
                size: Vec3::ONE,
                color: color(material),
            }),
            Solid::Refined { brick, .. } => {
                let cells = all_micro().filter(|&cell| brick.get(cell) != AIR);
                boxes.extend(cells.map(|cell| Box3 {
                    at: Point {
                        voxel,
                        offset: Vec3::new(cell.x().into(), cell.y().into(), cell.z().into()) / 16.0,
                    },
                    size: Vec3::splat(1.0 / 16.0),
                    color: color(brick.get(cell)),
                }));
            }
        }
    }
    boxes
}

/// Compares two pictures wherever the first one shows a single colour around a pixel. At edges,
/// meshes may cover a pixel that boxes just miss. A few such edges cannot be seen in the first
/// picture: steps between areas of the same colour that are lower than a pixel.
fn assert_same_areas(expected: &[[u8; 4]], found: &[[u8; 4]]) {
    let [width, height] = SIZE.map(|n| n as usize);
    let (mut compared, mut different) = (0, 0);
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let color = expected[y * width + x];
            let around = (y - 1..=y + 1).flat_map(|y| (x - 1..=x + 1).map(move |x| (x, y)));
            if around
                .into_iter()
                .all(|(x, y)| expected[y * width + x] == color)
            {
                compared += 1;
                different += usize::from(found[y * width + x] != color);
            }
        }
    }
    assert!(different <= 5, "{different} pixels differ");
    let part = compared * 100 / (width * height);
    assert!(
        part > 30,
        "only {part} percent of the picture were compared"
    );
}

fn turn(frame: &mut Frame, rng: &mut Rng) {
    frame.camera.yaw = rng.unit_f32() * 6.3;
    frame.camera.pitch = (rng.unit_f32() - 0.5) * 2.0;
}

#[test]
fn a_mesh_looks_like_its_voxels() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut rng = Rng::new(Seed(5));
    // Number 200 has no colour, and the last one is far beyond the end of the list.
    let kinds = [1, 2, 3, 99, 200, 65_535].map(MaterialId);
    let colors: Vec<_> = (0..200)
        .map(|_| Color([0; 3].map(|_: i32| 60 + rng.below(190) as u8)))
        .collect();
    renderer.set_materials(&colors).unwrap();
    let color = |material: MaterialId| {
        let color = colors.get(usize::from(material.0));
        color.copied().unwrap_or(MISSING)
    };
    let at = ChunkPos::new(-1, 2, 0).unwrap();
    for round in 0..12 {
        // Cubes with several materials and holes, which make differently shaped quads.
        let solids: Vec<_> = all_local()
            .map(|p| {
                let [x, y, z] = [p.x(), p.y(), p.z()].map(|n| u32::from(n) / (2 + round % 4));
                let cell = x * 7 + y * 31 + z * 57 + round;
                match cell.wrapping_mul(2_654_435_761) >> 29 {
                    0 => kinds[(cell % 6) as usize],
                    _ => AIR,
                }
            })
            .collect();
        // So much detail that a side takes several draws.
        let bricks: Vec<_> = (0..12)
            .map(|i| {
                let cells: Vec<_> = all_micro()
                    .map(|p| match (p.x() + p.y() + p.z()) % 2 {
                        0 => kinds[usize::from(p.x() / 6 + p.y() / 9)],
                        _ => AIR,
                    })
                    .collect();
                let local = LocalPos::new(12 + i % 3, 13 + i / 6, 14 + i / 3 % 2).unwrap();
                (local, Brick::from_cells(&cells))
            })
            .collect();
        let grid = alone(at, Chunk::from_solids(&solids), &bricks);
        let mesh = mesh(&grid, at, Detail::FULL);
        assert!(mesh.side(Face::XNeg).len() > limits::DRAW_QUADS);
        let id = u64::from(round);
        renderer.change_meshes(&add(&[(id, &mesh)])).unwrap();

        let boxes = boxes(&grid, at, color);
        for _ in 0..5 {
            // Close to the refined voxels.
            let mut near = |middle: i64| middle + i64::from(rng.below(7)) - 3;
            let camera = point(near(-19), near(64 + 13), near(14));
            let mut frame = empty(camera);
            // From somewhere around the middle, most views have something in them.
            turn(&mut frame, &mut rng);
            let inside = grid.cell(InSpace {
                space: SpaceId::DEFAULT,
                pos: camera.voxel,
            });
            if !matches!(inside.unwrap().solid, Solid::Whole(AIR)) {
                continue;
            }
            frame.boxes = boxes.clone();
            let expected = renderer.picture(&frame);
            frame.boxes = vec![];
            frame.meshes = vec![MeshAt {
                mesh: MeshId(id),
                chunk: at,
            }];
            let found = renderer.picture(&frame);
            assert_same_areas(&expected, &found);
        }
    }
}

#[test]
fn a_long_edge_right_beside_the_camera_is_in_the_right_place() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let color = Color([200; 3]);
    renderer.set_materials(&[color; 2]).unwrap();
    renderer.change_meshes(&add(&[(1, &full(1))])).unwrap();
    // Just above the upper side, which reaches from far ahead to far behind.
    let mut frame = empty(point(0, 32, 16));
    frame.camera.at.offset = Vec3::new(0.1, 0.2, 0.5);
    frame.camera.pitch = -0.5;
    frame.boxes = vec![Box3 {
        at: point(0, 0, 0),
        size: Vec3::splat(32.0),
        color,
    }];
    let expected = renderer.picture(&frame);
    frame.boxes = vec![];
    frame.meshes = wall(1).meshes;
    assert_same_areas(&expected, &renderer.picture(&frame));
}

#[test]
fn colours_are_exact_and_can_change() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    renderer.change_meshes(&add(&[(1, &full(3))])).unwrap();
    // On top of it, looking down. Upper sides show the exact colour.
    let mut frame = empty(point(5, 40, 5));
    frame.camera.pitch = -1.5;
    frame.meshes = vec![MeshAt {
        mesh: MeshId(1),
        chunk: ChunkPos::new(0, 0, 0).unwrap(),
    }];
    assert_close(centre(&renderer.picture(&frame)), MISSING.0);
    let grey = Color([9; 3]);
    for color in [[250, 3, 77], [0, 0, 0], [255; 3], [12, 200, 5]] {
        // Twice before the next picture. The last one counts.
        renderer.set_materials(&[grey; 8]).unwrap();
        renderer
            .set_materials(&[grey, grey, grey, Color(color)])
            .unwrap();
        assert_close(centre(&renderer.picture(&frame)), color);
    }
    renderer.set_materials(&[grey; 3]).unwrap();
    assert_close(centre(&renderer.picture(&frame)), MISSING.0);
    let all = vec![grey; 65_536];
    renderer.set_materials(&all).unwrap();
    assert_close(centre(&renderer.picture(&frame)), grey.0);
    let too_many = vec![grey; 65_537];
    let refused = renderer.set_materials(&too_many);
    assert!(matches!(refused, Err(RenderError::Refused(_))));
    assert_close(centre(&renderer.picture(&frame)), grey.0);
    // The highest numbers have colours of their own.
    let last = add(&[(2, &full(65_535)), (3, &full(256 + 3))]);
    renderer.change_meshes(&last).unwrap();
    let mut all = all;
    (all[65_535], all[256 + 3]) = (Color([1, 100, 200]), Color([200, 100, 1]));
    renderer.set_materials(&all).unwrap();
    for (mesh, color) in [(2, [1, 100, 200]), (3, [200, 100, 1]), (1, grey.0)] {
        frame.meshes[0].mesh = MeshId(mesh);
        assert_close(centre(&renderer.picture(&frame)), color);
    }
}

/// Edge length of the cave world in chunks.
const CAVE: i64 = 3;

/// Rock with caves in it that nobody can look out of. Many voxels of the walls are refined.
struct Cave {
    grid: Grid,
    chunks: Vec<ChunkPos>,
    /// Voxels of air.
    open: Vec<VoxelPos>,
}

fn cave(base: ChunkPos, seed: u64) -> Cave {
    let mut rng = Rng::new(Seed(seed));
    let edge = CAVE * CHUNK_SIZE;
    let holes: Vec<_> = (0..60)
        .map(|_| {
            let mut axis = || i64::from(rng.below(edge as u32));
            ([axis(), axis(), axis()], 3 + i64::from(rng.below(9)))
        })
        .collect();
    let open = |at: [i64; 3]| {
        at.iter().all(|n| (2..edge - 2).contains(n))
            && holes.iter().any(|(middle, radius)| {
                let distance = (0..3).map(|i| (at[i] - middle[i]).pow(2)).sum::<i64>();
                distance < radius * radius
            })
    };
    let mut grid = Grid::new(Rules::all_solid(LocalPos::COUNT));
    let mut chunks = vec![];
    for i in 0..CAVE.pow(3) {
        let offset = [i % CAVE, i / CAVE % CAVE, i / CAVE / CAVE];
        let at = base.offset(offset[0], offset[1], offset[2]).unwrap();
        chunks.push(at);
        for around in neighbours(at) {
            if grid.chunk(here(around)).is_none() {
                grid.insert(here(around), Chunk::uniform(MaterialId(1)));
            }
        }
        let solids: Vec<_> = all_local()
            .map(|local| {
                let place = [local.x(), local.y(), local.z()].map(i64::from);
                let place = [0, 1, 2].map(|i| offset[i] * CHUNK_SIZE + place[i]);
                let kind = 1 + (place[0] / 3 + place[1] / 2 + place[2] / 5) % 3;
                if open(place) {
                    AIR
                } else {
                    MaterialId(kind as u16)
                }
            })
            .collect();
        grid.insert(here(at), Chunk::from_solids(&solids));
    }

    // Rough walls. Behind each refined voxel is a whole one, so nobody can look through.
    let mut air = vec![];
    let mut walls = vec![];
    let is_open = |grid: &Grid, pos| {
        let space = SpaceId::DEFAULT;
        let cell = grid.cell(InSpace { space, pos });
        cell.is_some_and(|cell| matches!(cell.solid, Solid::Whole(AIR)))
    };
    for &chunk in &chunks {
        for local in all_local() {
            let voxel = chunk.voxel(local);
            if is_open(&grid, voxel) {
                air.push(voxel);
                continue;
            }
            let mut sides = Face::ALL.iter().filter(|face| {
                let [x, y, z] = face.normal();
                (voxel.offset(x, y, z)).is_some_and(|next| is_open(&grid, next))
            });
            // With more than one open side, one could look around the corner behind it.
            if let (Some(side), None) = (sides.next(), sides.next())
                && rng.below(3) == 0
            {
                walls.push((voxel, *side));
            }
        }
    }
    let mut refined: Vec<VoxelPos> = vec![];
    for (voxel, side) in walls {
        // Two refined voxels next to each other could both be open towards the rock behind.
        if refined
            .iter()
            .any(|other| voxel.distance_squared(*other) <= 2)
        {
            continue;
        }
        refined.push(voxel);
        let axis = side as usize / 2;
        let deepest = 1 + rng.below(6) as u8;
        let cells: Vec<_> = all_micro()
            .map(|p| {
                let depth = [p.x(), p.y(), p.z()][axis];
                let depth = if side as usize % 2 == 1 {
                    15 - depth
                } else {
                    depth
                };
                // Its border stays closed, except on the side of the cave.
                let edge = (0..3).any(|i| i != axis && matches!([p.x(), p.y(), p.z()][i], 0 | 15));
                let hole = depth < deepest && !edge && rng.below(3) > 0;
                if hole { AIR } else { MaterialId(2) }
            })
            .collect();
        let mut edit = grid.edit();
        let pos = InSpace {
            space: SpaceId::DEFAULT,
            pos: voxel,
        };
        let brick = Brick::from_cells(&cells);
        edit.set_brick(pos, MaterialId(2), brick).unwrap();
        edit.commit();
    }
    Cave {
        grid,
        chunks,
        open: air,
    }
}

impl Cave {
    /// Sends all chunks to the renderer, each in one of the given kinds of detail.
    fn send(&self, renderer: &mut Checked, details: &[Detail]) -> Vec<MeshAt> {
        let mut changes = MeshChanges::default();
        let mut meshes = vec![];
        for (i, &chunk) in self.chunks.iter().enumerate() {
            // Neighbours always get different ones if there are several.
            let kind = chunk.x() + chunk.y() + chunk.z();
            let detail = details[kind.rem_euclid(details.len() as i64) as usize];
            let mesh = mesh(&self.grid, chunk, detail);
            let id = MeshId(i as u64);
            changes.add.push((id, mesh));
            meshes.push(MeshAt { mesh: id, chunk });
        }
        renderer.change_meshes(&changes).unwrap();
        meshes
    }

    fn view(&self, meshes: &[MeshAt], rng: &mut Rng) -> Frame {
        let voxel = self.open[rng.below(self.open.len() as u32) as usize];
        let mut frame = empty(point(0, 0, 0));
        frame.meshes = meshes.to_vec();
        frame.camera.at = Point {
            voxel,
            // Not so close to a wall that the picture starts inside of it.
            offset: Vec3::from([0; 3].map(|_: i32| 0.2 + 0.6 * rng.unit_f32())),
        };
        turn(&mut frame, rng);
        frame
    }
}

fn colors(renderer: &mut Checked) {
    let colors = [[0; 3], [180, 120, 70], [120, 130, 140], [90, 160, 80]].map(Color);
    renderer.set_materials(&colors).unwrap();
}

#[test]
fn nothing_shines_through_a_closed_cave() {
    let details = [
        Detail::FULL,
        Detail::FULL.coarser().unwrap(),
        Detail::FULL.coarser().unwrap().coarser().unwrap(),
    ];
    // At the same time, because making the caves takes a while.
    std::thread::scope(|threads| {
        for (seed, details) in [&details[..1], &details, &details[1..]]
            .into_iter()
            .enumerate()
        {
            threads.spawn(move || {
                let Some(mut renderer) = renderer(SIZE) else {
                    return;
                };
                colors(&mut renderer);
                let base = ChunkPos::new(-1, 0, -2).unwrap();
                let cave = cave(base, seed as u64);
                let meshes = cave.send(&mut renderer, details);
                let mut rng = Rng::new(Seed(seed as u64));
                let mut colors = std::collections::BTreeSet::new();
                for view in 0..150 {
                    let frame = cave.view(&meshes, &mut rng);
                    let pixels = renderer.picture(&frame);
                    let holes = pixels.iter().filter(|p| p[..3] == BACKGROUND.0).count();
                    assert_eq!(holes, 0, "view {view} with {details:?}: {:?}", frame.camera);
                    colors.extend(pixels);
                }
                assert!(colors.len() >= 12, "there is hardly anything to see");
            });
        }
    });
}

#[test]
fn the_world_looks_the_same_at_its_edges() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    colors(&mut renderer);
    let far = WORLD_LIMIT / CHUNK_SIZE;
    let mut expected = vec![];
    for (i, base) in [[0; 3], [-far; 3], [far - CAVE; 3], [far - CAVE, -far, 7]]
        .into_iter()
        .enumerate()
    {
        let cave = cave(ChunkPos::new(base[0], base[1], base[2]).unwrap(), 9);
        let meshes = cave.send(&mut renderer, &[Detail::FULL]);
        let mut rng = Rng::new(Seed(2));
        for view in 0..20 {
            let picture = renderer.picture(&cave.view(&meshes, &mut rng));
            if i == 0 {
                expected.push(picture);
            } else {
                let different = (picture.iter().zip(&expected[view])).filter(|(a, b)| a != b);
                assert_eq!(different.count(), 0, "view {view} at {base:?}");
            }
        }
        let changes = MeshChanges {
            add: vec![],
            remove: meshes.iter().map(|at| at.mesh).collect(),
        };
        renderer.change_meshes(&changes).unwrap();
    }
}

/// Fills the picture with one side of a chunk.
fn wall(mesh: u64) -> Frame {
    let mut frame = empty(point(16, 16, 40));
    frame.meshes = vec![MeshAt {
        mesh: MeshId(mesh),
        chunk: ChunkPos::new(0, 0, 0).unwrap(),
    }];
    frame
}

#[test]
fn room_is_used_again_while_earlier_frames_are_still_being_drawn() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let colors: Vec<_> = (0..=200).map(|i| Color([i, 255 - i, i / 2])).collect();
    renderer.set_materials(&colors).unwrap();
    let meshes: Vec<_> = (0..=200).map(full).collect();
    let mut memory = 0;
    for i in 1..=200u64 {
        // Never waits for the graphics card. The new mesh gets the place of the one before the
        // last, and that one was in the picture just now.
        let changes = MeshChanges {
            remove: (i > 1).then(|| MeshId(i - 1)).into_iter().collect(),
            ..add(&[(i, &meshes[i as usize])])
        };
        renderer.change_meshes(&changes).unwrap();
        assert_eq!(renderer.draw(&wall(i)).unwrap(), Drawn::Shown);
        // This one is gone again before anything could be sent.
        renderer.change_meshes(&add(&[(1000, &meshes[7])])).unwrap();
        let changes = MeshChanges {
            add: vec![],
            remove: vec![MeshId(1000)],
        };
        renderer.change_meshes(&changes).unwrap();
        if i % 5 == 0 {
            let [r, g, b] = centre(&renderer.pixels().unwrap());
            let expected = colors[i as usize].0.map(f32::from);
            let brightness = f32::from(g) / expected[1];
            assert!((0.7..1.0).contains(&brightness), "{g} for {expected:?}");
            let close =
                |found: u8, expected: f32| (f32::from(found) - expected * brightness).abs() < 6.0;
            assert!(close(r, expected[0]) && close(b, expected[2]), "mesh {i}");
        }
        let used = renderer.stats().memory_used;
        assert!(i < 5 || used == memory, "{used} instead of {memory}");
        memory = used;
    }
}

#[test]
fn many_large_meshes_arrive_at_once_and_fill_several_blocks() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    colors(&mut renderer);
    let at = ChunkPos::new(0, 0, 0).unwrap();
    let cells: Vec<_> = all_micro()
        .map(|p| MaterialId(u16::from((p.x() + p.y() + p.z()) % 2)))
        .collect();
    let brick = Brick::from_cells(&cells);
    let even = |p: &LocalPos| (p.x() + p.y() + p.z()).is_multiple_of(2);
    let bricks: Vec<_> = (all_local().filter(even).take(85))
        .map(|local| (local, brick.clone()))
        .collect();
    let grid = alone(at, Chunk::uniform(AIR), &bricks);
    let huge = mesh(&grid, at, Detail::FULL);
    // Together 72 MiB, and each shows the same.
    assert!(huge.bytes() * 9 > 64 << 20);
    let meshes: Vec<_> = (0..9).map(|id| (id, &huge)).collect();
    renderer.change_meshes(&add(&meshes)).unwrap();
    let mut picture = |id| {
        let mut frame = wall(id);
        frame.camera.at.voxel = VoxelPos::new(10, 4, 6).unwrap();
        frame.camera.pitch = -0.6;
        renderer.picture(&frame)
    };
    let first = picture(0);
    assert!(first.iter().filter(|p| p[..3] != BACKGROUND.0).count() > 1000);
    assert!(picture(4) == first);
    assert!(picture(8) == first, "this one is in the second block");

    // Two at once, first both from one block, then from two.
    let [same, other] = [4, 8].map(|id| {
        let mut frame = wall(3);
        frame.camera.at.voxel = VoxelPos::new(10, 4, 6).unwrap();
        frame.camera.pitch = -0.3;
        frame.meshes.push(MeshAt {
            mesh: MeshId(id),
            chunk: ChunkPos::new(0, 0, -1).unwrap(),
        });
        renderer.picture(&frame)
    });
    assert!(same != first);
    assert!(same == other, "the second block is drawn differently");
}

#[test]
fn a_mesh_that_does_not_exist_is_refused() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let refused = renderer.draw(&wall(1));
    assert!(matches!(refused, Err(RenderError::Refused(_))));
    renderer.change_meshes(&add(&[(1, &full(1))])).unwrap();
    let good = renderer.picture(&wall(1));
    let refused = renderer.change_meshes(&add(&[(2, &full(2)), (1, &full(2))]));
    assert!(matches!(refused, Err(RenderError::Refused(_))));
    assert!(matches!(
        renderer.draw(&wall(2)),
        Err(RenderError::Refused(_))
    ));
    assert!(renderer.picture(&wall(1)) == good);
}
