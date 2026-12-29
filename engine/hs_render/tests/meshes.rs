//! Which meshes a renderer knows, and which parts of them a frame draws.

use std::{collections::BTreeMap, sync::Arc};

use glam::{Vec3, Vec4Swizzles};
use hs_core::{
    pos::{ChunkPos, Face, InSpace, LocalPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_render::{
    Around, Camera, Checker, Color, Detail, Frame, Mesh, MeshAt, MeshChanges, MeshDraw, MeshId,
    Mesher, Overlay, Point, Prepared, Refused, limits,
};
use hs_world::{
    chunk::{Brick, Chunk},
    grid::{Grid, Rules},
    material::MaterialId,
};

const STONE: MaterialId = MaterialId(1);

/// The mesh of a chunk with nothing but air around it.
fn mesh(chunk: impl FnOnce(&mut Grid, InSpace<ChunkPos>)) -> Arc<Mesh> {
    let at = |[x, y, z]: [i64; 3]| InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(x, y, z).unwrap(),
    };
    let mut grid = Grid::new(Rules::all_solid(LocalPos::COUNT));
    for face in Face::ALL {
        grid.insert(at(face.normal()), Chunk::uniform(MaterialId::AIR));
    }
    grid.insert(at([0; 3]), Chunk::uniform(MaterialId::AIR));
    chunk(&mut grid, at([0; 3]));
    let around = Around::of(&grid, at([0; 3])).unwrap();
    Arc::new(Mesher::new().mesh(&around, Detail::FULL))
}

/// Six quads.
fn cube() -> Arc<Mesh> {
    mesh(|grid, at| _ = grid.insert(at, Chunk::uniform(STONE)))
}

/// Nothing to see.
fn nothing() -> Arc<Mesh> {
    mesh(|_, _| {})
}

/// Almost as many quads as a mesh can have.
fn huge() -> Arc<Mesh> {
    let cells: Vec<_> = (0..4096)
        .map(|i| MaterialId(((i + i / 16 + i / 256) % 2) as u16))
        .collect();
    let brick = Brick::from_cells(&cells);
    mesh(|grid, at| {
        let mut edit = grid.edit();
        let even = |i: &usize| (i + i / 32 + i / 1024).is_multiple_of(2);
        for i in (0..LocalPos::COUNT).filter(even).take(85) {
            let local = LocalPos::new((i % 32) as u8, (i / 1024) as u8, (i / 32 % 32) as u8);
            let voxel = InSpace {
                space: at.space,
                pos: at.pos.voxel(local.unwrap()),
            };
            edit.set_brick(voxel, STONE, brick.clone()).unwrap();
        }
        edit.commit();
    })
}

fn random(rng: &mut Rng) -> Arc<Mesh> {
    let solids: Vec<_> = (0..LocalPos::COUNT)
        .map(|_| MaterialId(u16::from(rng.below(100) == 0)))
        .collect();
    mesh(|grid, at| _ = grid.insert(at, Chunk::from_solids(&solids)))
}

fn add(meshes: &[(u64, &Arc<Mesh>)]) -> MeshChanges {
    let add = meshes.iter().map(|&(id, mesh)| (MeshId(id), mesh.clone()));
    MeshChanges {
        add: add.collect(),
        remove: vec![],
    }
}

fn remove(meshes: &[u64]) -> MeshChanges {
    MeshChanges {
        add: vec![],
        remove: meshes.iter().map(|&id| MeshId(id)).collect(),
    }
}

/// A picture from the middle of the world, looking along -z.
fn frame(meshes: &[(u64, [i64; 3])]) -> Frame {
    let meshes = meshes.iter().map(|&(id, [x, y, z])| MeshAt {
        mesh: MeshId(id),
        chunk: ChunkPos::new(x, y, z).unwrap(),
    });
    Frame {
        camera: Camera {
            space: SpaceId::DEFAULT,
            at: Point {
                voxel: VoxelPos::new(0, 0, 0).unwrap(),
                offset: Vec3::splat(0.5),
            },
            yaw: 0.0,
            pitch: 0.0,
            fov: 1.2,
        },
        background: Color([0; 3]),
        meshes: meshes.collect(),
        boxes: vec![],
        lines: vec![],
        overlay: Overlay::default(),
    }
}

fn prepare(checker: &Checker, frame: &Frame) -> Result<Prepared, Refused> {
    // Something is left in it from another frame.
    let mut out = Prepared::default();
    checker.frame(&self::frame(&[]), [9, 9], &mut out).unwrap();
    checker.frame(frame, [800, 600], &mut out)?;
    Ok(out)
}

#[test]
fn a_mesh_exists_until_it_is_removed() {
    let mut checker = Checker::default();
    let unknown = |id| Err(Refused::UnknownMesh(MeshId(id)));
    let see = |checker: &Checker, id| {
        prepare(checker, &frame(&[(id, [0, 0, -2])])).map(|prepared| prepared.draws().len())
    };
    assert_eq!(see(&checker, 5), unknown(5).map(|()| 0));
    checker
        .meshes(&add(&[(5, &cube()), (6, &nothing())]))
        .unwrap();
    // All sides but the one that faces away.
    assert_eq!(see(&checker, 5), Ok(5));
    assert_eq!(see(&checker, 6), Ok(0));

    let twice = checker.meshes(&add(&[(7, &cube()), (5, &cube())]));
    assert_eq!(twice, Err(Refused::MeshExists(MeshId(5))));
    let twice = checker.meshes(&add(&[(7, &cube()), (7, &cube())]));
    assert_eq!(twice, Err(Refused::MeshExists(MeshId(7))));
    assert_eq!(checker.meshes(&remove(&[5, 7])), unknown(7));
    assert_eq!(checker.meshes(&remove(&[5, 5])), unknown(5));
    // None of these did anything.
    assert_eq!(see(&checker, 5), Ok(5));
    assert_eq!(see(&checker, 7), unknown(7).map(|()| 0));

    checker.meshes(&remove(&[5])).unwrap();
    assert_eq!(see(&checker, 5), unknown(5).map(|()| 0));
    checker.meshes(&add(&[(5, &cube())])).unwrap();
    assert_eq!(see(&checker, 5), Ok(5));
    // Added and gone at once.
    let changes = MeshChanges {
        remove: vec![MeshId(8)],
        ..add(&[(8, &cube())])
    };
    checker.meshes(&changes).unwrap();
    assert_eq!(see(&checker, 8), unknown(8).map(|()| 0));
}

#[test]
fn there_is_room_for_512_mib_and_no_more() {
    let mut checker = Checker::default();
    let huge = huge();
    let quads = huge.quads().len();
    assert!(quads <= limits::MESH_QUADS && quads > limits::MESH_QUADS - 12_288);
    assert_eq!(
        limits::MESH_BLOCKS * limits::MESH_BLOCK_QUADS * 8,
        512 << 20
    );
    let fit = (limits::MESH_BLOCKS * limits::MESH_BLOCK_QUADS / quads) as u64;
    for id in 0..fit {
        checker.meshes(&add(&[(id, &huge)])).unwrap();
    }
    // Every place is used once.
    let mut places: Vec<_> = (0..fit)
        .map(|id| checker.place(MeshId(id)).unwrap())
        .collect();
    places.sort_by_key(|place| (place.block, place.start));
    for pair in places.windows(2) {
        assert!(pair[0].block != pair[1].block || pair[0].start + pair[0].count <= pair[1].start);
    }
    assert!((places.iter()).all(|p| p.block < limits::MESH_BLOCKS as u32
        && (p.start + p.count) as usize <= limits::MESH_BLOCK_QUADS));

    let full = Err(Refused::NoRoom(MeshId(901)));
    // The one that still fits does not stay either.
    let changes = add(&[(900, &cube()), (901, &huge)]);
    assert_eq!(checker.meshes(&changes), full);
    assert_eq!(checker.place(MeshId(900)), None);
    checker.meshes(&remove(&[3])).unwrap();
    checker.meshes(&changes).unwrap();
    assert_eq!(checker.place(MeshId(3)), None);
    assert!(checker.place(MeshId(901)).is_some());
}

#[test]
fn a_frame_may_show_only_so_many_parts() {
    let mut checker = Checker::default();
    let huge = huge();
    let changes = add(&[(1, &cube()), (2, &huge), (3, &nothing())]);
    checker.meshes(&changes).unwrap();
    let parts = |meshes: usize| {
        let at = |z: usize| (1, [0, 0, -(z as i64)]);
        prepare(&checker, &frame(&(0..meshes).map(at).collect::<Vec<_>>())).err()
    };
    let too_many = |count: usize| {
        Some(Refused::TooMany {
            what: "parts of meshes",
            count: count as u64,
            limit: limits::MESH_DRAWS as u64,
        })
    };
    let most = limits::MESH_DRAWS / 6;
    assert_eq!(parts(most), None);
    assert_eq!(parts(most + 1), too_many(most * 6 + 6));
    // Even if there is nothing to draw, it takes time to find that out.
    let empty = vec![(3, [0, 0, 0]); limits::MESH_DRAWS + 1];
    let refused = prepare(&checker, &frame(&empty)).err();
    assert_eq!(refused, too_many(limits::MESH_DRAWS + 1));

    // Large sides are drawn in several parts, and all of them count.
    let sides = Face::ALL.map(|face| huge.side(face).len().div_ceil(limits::DRAW_QUADS));
    let most = limits::MESH_DRAWS / sides.iter().sum::<usize>();
    let huge = |count| prepare(&checker, &frame(&vec![(2, [0, 0, -3]); count])).err();
    assert_eq!(huge(most), None);
    assert!(matches!(huge(most + 1), Some(Refused::TooMany { .. })));
}

#[test]
fn draws_are_sorted_by_block_and_then_from_near_to_far() {
    let mut checker = Checker::default();
    let huge = huge();
    // The first block is full after 8 of them.
    let meshes: Vec<_> = (0..12).map(|id| (id, &huge)).collect();
    checker.meshes(&add(&meshes)).unwrap();
    let at: Vec<_> = (0..12)
        .map(|id| (id, [0, 0, -1 - (id as i64 * 5) % 12]))
        .collect();
    let prepared = prepare(&checker, &frame(&at)).unwrap();
    let order = |draw: &MeshDraw| (draw.block, -draw.origin[2]);
    assert!(prepared.draws().is_sorted_by_key(order));
    let last = prepared.draws().last().unwrap();
    assert!(last.block > 0);
    let parts = prepared.draws().iter().map(|draw| draw.quads.len());
    assert!(parts.clone().all(|n| (1..=limits::DRAW_QUADS).contains(&n)));
    assert!(parts.max().unwrap() == limits::DRAW_QUADS);
}

#[test]
fn positions_are_exact_everywhere_in_the_world() {
    let mut checker = Checker::default();
    checker.meshes(&add(&[(1, &cube())])).unwrap();
    for (camera, chunk, origin) in [
        (VoxelPos::MAX, ChunkPos::MAX, [-31; 3]),
        (VoxelPos::MIN, ChunkPos::MIN, [0; 3]),
        (
            VoxelPos::new(-1, 0, 5).unwrap(),
            ChunkPos::new(0, 0, 0).unwrap(),
            [1, 0, -5],
        ),
    ] {
        let mut frame = frame(&[]);
        frame.camera.at.voxel = camera;
        frame.meshes = vec![MeshAt {
            mesh: MeshId(1),
            chunk,
        }];
        let prepared = prepare(&checker, &frame).unwrap();
        assert!(!prepared.draws().is_empty());
        assert!(prepared.draws().iter().all(|draw| draw.origin == origin));
    }
    // From one end of the world to the other.
    let mut frame = frame(&[]);
    frame.camera.at.voxel = VoxelPos::MAX;
    frame.camera.yaw = -0.8;
    frame.camera.pitch = -0.6;
    frame.meshes = vec![MeshAt {
        mesh: MeshId(1),
        chunk: ChunkPos::MIN,
    }];
    prepare(&checker, &frame).unwrap();
}

/// Points spread over a quad, including its corners.
fn points(low: [u16; 3], high: [u16; 3]) -> impl Iterator<Item = Vec3> {
    let [low, high] = [low, high].map(|at| Vec3::from(at.map(f32::from)) / 16.0);
    (0..27).map(move |i| {
        let part = Vec3::new((i % 3) as f32, (i / 3 % 3) as f32, (i / 9) as f32) / 2.0;
        low + (high - low) * part
    })
}

#[test]
fn everything_that_can_be_seen_is_drawn_exactly_once() {
    let mut rng = Rng::new(Seed(1));
    let meshes: Vec<_> = (0..4).map(|_| random(&mut rng)).collect();
    let mut checker = Checker::default();
    let ids: Vec<_> = meshes
        .iter()
        .enumerate()
        .map(|(id, mesh)| (id as u64, mesh))
        .collect();
    checker.meshes(&add(&ids)).unwrap();
    let (mut listed, mut drawn, mut visible) = (0, 0, 0);
    for _ in 0..60 {
        let near = |rng: &mut Rng| i64::from(rng.below(5)) - 2;
        let at: Vec<_> = (0..4)
            .map(|id| (id, [near(&mut rng), near(&mut rng), near(&mut rng)]))
            .collect();
        let mut frame = frame(&at);
        let mut part = || rng.below(1000) as f32 / 1000.0;
        frame.camera.at.offset = Vec3::new(part(), part(), part());
        frame.camera.yaw = part() * 7.0;
        frame.camera.pitch = (part() - 0.5) * 3.1;
        frame.camera.fov = 0.1 + part() * 2.0;
        let voxel = [0; 3].map(|_| i64::from(rng.below(64)) - 32);
        frame.camera.at.voxel = VoxelPos::new(voxel[0], voxel[1], voxel[2]).unwrap();
        let prepared = prepare(&checker, &frame).unwrap();

        // Which quads of the block are drawn, and where.
        let mut quads = BTreeMap::new();
        for draw in prepared.draws() {
            for quad in draw.quads.clone() {
                let entry = (draw.origin, draw.face);
                let twice = quads.insert((quad, draw.origin), entry);
                assert_eq!(twice, None);
            }
        }
        for at in &frame.meshes {
            let mesh = &meshes[at.mesh.0 as usize];
            let place = checker.place(at.mesh).unwrap();
            assert_eq!(place.count as usize, mesh.quads().len());
            let low = at.chunk.voxel(LocalPos::new(0, 0, 0).unwrap());
            let origin = [
                (low.x() - voxel[0]) as i32,
                (low.y() - voxel[1]) as i32,
                (low.z() - voxel[2]) as i32,
            ];
            for face in Face::ALL {
                for (quad, index) in mesh.side(face).iter().zip(mesh.range(face)) {
                    listed += 1;
                    let found = quads.remove(&(place.start + index, origin));
                    if let Some(found) = found {
                        assert_eq!(found, (origin, face));
                        drawn += 1;
                        continue;
                    }
                    let (low, high) = quad.corners(face);
                    let normal = Vec3::from(face.normal().map(|n| n as f32));
                    let can_be_seen = points(low, high).any(|point| {
                        let to =
                            Vec3::from(origin.map(|n| n as f32)) + point - frame.camera.at.offset;
                        let at = prepared.matrix() * to.extend(1.0);
                        to.dot(normal) < 0.0 && at.w > 0.05 && at.xy().abs().max_element() < at.w
                    });
                    visible += usize::from(can_be_seen);
                }
            }
        }
        assert!(quads.is_empty(), "something is drawn that was not listed");
    }
    assert_eq!(visible, 0, "these are missing in the picture");
    // Leaving things out has to be worth it.
    assert!(drawn > listed / 50, "{drawn} of {listed}");
    assert!(drawn < listed / 3, "{drawn} of {listed}");
}
