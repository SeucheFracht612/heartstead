//! Blasts rough holes into the world, to try out changes. Real tools will come from the game.

use glam::{DVec3, Vec3};
use hs_core::{
    pos::{InSpace, MicroPos, SpaceId, VoxelPos},
    rng::Seed,
};
use hs_server::{Caller, Failure, Transaction};
use hs_world::{
    chunk::{Brick, Solid},
    grid::Grid,
    material::MaterialId,
};

use crate::camera::Flyer;

pub const COMMAND: &str = "sandbox:blast";

/// How far away something can be hit, in metres.
const REACH: f64 = 200.0;
/// The size of the hole, in metres. The wall is up to a quarter of a metre deeper in places.
const RADIUS: f32 = 3.0;
const ROUGHNESS: f32 = 0.25;

/// The microvoxel that the camera looks at, if there is one that is known.
pub fn aim(grid: &Grid, camera: &Flyer) -> Option<(InSpace<VoxelPos>, MicroPos)> {
    const STEP: f64 = 1.0 / 32.0;
    let direction: DVec3 = camera.camera(1.0).direction().as_dvec3();
    let mut step = 0.0;
    while step < REACH {
        let point = camera.offset + direction * step;
        let whole = point.floor();
        let [dx, dy, dz] = whole.to_array().map(|n| n as i64);
        let pos = camera.voxel.pos.offset(dx, dy, dz)?;
        let at = InSpace {
            pos,
            ..camera.voxel
        };
        let [x, y, z] = ((point - whole) * 16.0)
            .to_array()
            .map(|n| (n as u8).min(15));
        let micro = MicroPos::new(x, y, z)?;
        let material = match grid.cell(at)?.solid {
            Solid::Whole(material) => material,
            Solid::Refined { brick, .. } => brick.get(micro),
        };
        if material != MaterialId::AIR {
            return Some((at, micro));
        }
        step += STEP;
    }
    None
}

/// The content of the command.
pub fn request(at: InSpace<VoxelPos>, micro: MicroPos) -> Vec<u8> {
    let mut content = vec![];
    for n in [at.pos.x(), at.pos.y(), at.pos.z()] {
        content.extend(n.to_le_bytes());
    }
    content.extend(at.space.0.to_le_bytes());
    content.extend([micro.x(), micro.y(), micro.z()]);
    content
}

/// Reads the content of the command.
fn read(content: &[u8]) -> Option<(InSpace<VoxelPos>, MicroPos)> {
    let (numbers, rest) = content.split_at_checked(24)?;
    let mut numbers = numbers
        .as_chunks::<8>()
        .0
        .iter()
        .map(|n| i64::from_le_bytes(*n));
    let pos = VoxelPos::new(numbers.next()?, numbers.next()?, numbers.next()?).ok()?;
    let (space, micro) = rest.split_first_chunk::<4>()?;
    let space = SpaceId(u32::from_le_bytes(*space));
    let &[x, y, z] = micro else {
        return None;
    };
    Some((InSpace { space, pos }, MicroPos::new(x, y, z)?))
}

/// What the server does.
pub fn handle(change: &mut Transaction, _: &Caller, content: &[u8]) -> Result<(), Failure> {
    let (center, micro) = read(content).ok_or("this is not a place in the world")?;
    // From the lowest corner of the voxel, in metres.
    let middle = (Vec3::from([micro.x(), micro.y(), micro.z()].map(f32::from)) + 0.5) / 16.0;
    let reach = (RADIUS + ROUGHNESS).ceil() as i64;
    for (dx, dy, dz) in cube(reach) {
        let Some(pos) = center.pos.offset(dx, dy, dz) else {
            continue;
        };
        let at = InSpace { pos, ..center };
        // Nothing happens to chunks that are not loaded.
        let Some(cell) = change.grid().cell(at) else {
            continue;
        };
        let low = Vec3::from([dx, dy, dz].map(|n| n as f32)) - middle;
        let farthest = low.abs().max((low + 1.0).abs()).length();
        let nearest = low.max(Vec3::ZERO).max(-low - 1.0).length();
        if cell.solid.material() == MaterialId::AIR && matches!(cell.solid, Solid::Whole(_))
            || nearest > RADIUS + ROUGHNESS
        {
            continue;
        }
        if farthest < RADIUS {
            change.set(at, MaterialId::AIR)?;
            continue;
        }
        let parent = cell.solid.material();
        let mut brick = match cell.solid {
            Solid::Whole(material) => Brick::filled(material),
            Solid::Refined { brick, .. } => brick.clone(),
        };
        let mut rng = Seed(9).at(pos.x(), pos.y(), pos.z());
        for micro in (0..MicroPos::COUNT).filter_map(MicroPos::from_index) {
            let place = Vec3::from([micro.x(), micro.y(), micro.z()].map(f32::from)) + 0.5;
            let depth = RADIUS + rng.unit_f32() * ROUGHNESS;
            if (low + place / 16.0).length() < depth {
                brick.set(micro, MaterialId::AIR);
            }
        }
        change.set_brick(at, parent, brick)?;
    }
    Ok(())
}

fn cube(reach: i64) -> impl Iterator<Item = (i64, i64, i64)> {
    let all = move || -reach..=reach;
    all().flat_map(move |x| all().flat_map(move |y| all().map(move |z| (x, y, z))))
}

#[cfg(test)]
mod tests {
    use hs_core::{id::PlayerId, pos::ChunkPos};
    use hs_server::{Server, Settings, World};
    use hs_world::chunk::Chunk;

    use super::*;

    const STONE: MaterialId = MaterialId(1);

    fn here<T>(pos: T) -> InSpace<T> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos,
        }
    }

    fn voxel(x: i64, y: i64, z: i64) -> InSpace<VoxelPos> {
        here(VoxelPos::new(x, y, z).unwrap())
    }

    #[test]
    fn it_hits_what_is_in_the_middle_of_the_picture() {
        let mut grid = Grid::default();
        for z in -3..=0 {
            let at = here(ChunkPos::new(0, 0, z).unwrap());
            grid.insert(at, Chunk::uniform(MaterialId::AIR));
        }
        // Looks along -z.
        let mut camera = Flyer::new(voxel(5, 5, 20).pos);
        assert_eq!(aim(&grid, &camera), None);
        let mut edit = grid.edit();
        edit.set(voxel(5, 5, -40), STONE).unwrap();
        edit.commit();
        let (at, micro) = aim(&grid, &camera).unwrap();
        assert_eq!((at, micro.x(), micro.y()), (voxel(5, 5, -40), 8, 8));
        // A hole in a voxel that is closer, with a wall behind it.
        let mut brick = Brick::filled(STONE);
        for z in 4..16 {
            brick.set(MicroPos::new(8, 8, z).unwrap(), MaterialId::AIR);
        }
        let mut edit = grid.edit();
        edit.set_brick(voxel(5, 5, 3), STONE, brick).unwrap();
        edit.commit();
        let hit = aim(&grid, &camera);
        assert_eq!(hit, Some((voxel(5, 5, 3), MicroPos::new(8, 8, 3).unwrap())));
        // Behind it, the world is not loaded.
        camera.yaw = std::f32::consts::PI;
        assert_eq!(aim(&grid, &camera), None);
    }

    #[test]
    fn it_leaves_a_round_hole_with_a_rough_wall() {
        let mut world = World::default();
        for (x, y, z) in cube(1) {
            let at = here(ChunkPos::new(x, y, z).unwrap());
            world.grid.insert(at, Chunk::uniform(STONE));
        }
        let mut server = Server::new(world, Settings::default());
        let caller = Caller {
            player: PlayerId(1),
        };
        let center = voxel(0, 31, 0);
        let content = request(center, MicroPos::new(8, 8, 8).unwrap());
        for broken in [&content[..26], &[&content[..], &[1]].concat(), &[255; 31]] {
            let result = server.transact(|change| handle(change, &caller, broken));
            assert!(result.is_err());
        }
        assert_eq!(
            server
                .world()
                .grid
                .chunk(here(center.pos.chunk()))
                .unwrap()
                .refined()
                .count(),
            0
        );

        // One in each corner of a voxel, so that the later ones cut into the others.
        let mut holes: Vec<Vec3> = vec![];
        for (at, corner) in [(center, 0), (voxel(4, 31, 0), 15), (voxel(0, 31, 4), 8)] {
            let content = request(at, MicroPos::new(corner, corner, corner).unwrap());
            let result: Result<_, Failure> =
                server.transact(|change| handle(change, &caller, &content));
            assert!(result.is_ok());
            let low = Vec3::from([at.pos.x(), at.pos.y(), at.pos.z()].map(|n| n as f32));
            holes.push(low + (f32::from(corner) + 0.5) / 16.0);

            let mut rough = 0;
            for (dx, dy, dz) in cube(9) {
                let solid = (server.world().grid)
                    .cell(voxel(dx, 31 + dy, dz))
                    .unwrap()
                    .solid;
                let low = Vec3::from([dx, 31 + dy, dz].map(|n| n as f32));
                for cell in (0..MicroPos::COUNT).filter_map(MicroPos::from_index) {
                    let place = Vec3::from([cell.x(), cell.y(), cell.z()].map(f32::from)) + 0.5;
                    let place = low + place / 16.0;
                    let distances = holes.iter().map(|hole| hole.distance(place));
                    let distance = distances.fold(f32::INFINITY, f32::min);
                    let material = match solid {
                        Solid::Whole(material) => material,
                        Solid::Refined { parent, brick } => {
                            assert_eq!(parent, STONE);
                            brick.get(cell)
                        }
                    };
                    match distance {
                        ..2.99 => assert_eq!(material, MaterialId::AIR, "{place}"),
                        3.26.. => assert_eq!(material, STONE, "{place}"),
                        3.1..3.2 => rough += i32::from(material == STONE) * 2 - 1,
                        _ => {}
                    }
                }
            }
            // About as much of the wall is there as is missing.
            assert!(rough.abs() < 20_000 * holes.len() as i32, "{rough}");
        }
    }
}
