//! A rough hole, as if something had exploded.

use heartstead::prelude::*;

/// How much deeper the wall is in places, in metres.
const ROUGHNESS: f32 = 0.25;
/// The largest radius, in metres. Much more would be too much work for one call.
const MAX_RADIUS: f32 = 4.0;

/// Digs everything that is closer to the middle of this microvoxel than `radius` metres.
pub fn blast(world: &mut World, center: Place, micro: MicroPos, radius: f32) -> Result {
    if !(0.0..=MAX_RADIUS).contains(&radius) {
        return Err("a hole of this size is impossible".into());
    }
    // From the lowest corner of the voxel, in metres.
    let middle = [micro.x(), micro.y(), micro.z()].map(|n| (f32::from(n) + 0.5) / 16.0);
    let reach = (radius + ROUGHNESS).ceil() as i64;
    let along = || -reach..=reach;
    for x in along() {
        for y in along() {
            for z in along() {
                let low = [
                    x as f32 - middle[0],
                    y as f32 - middle[1],
                    z as f32 - middle[2],
                ];
                dig(world, center.offset(x, y, z), low, radius)?;
            }
        }
    }
    Ok(())
}

/// Digs whatever belongs to the hole in one voxel. Its lowest corner is at `low`, as seen from
/// the middle of the hole.
fn dig(world: &mut World, at: Place, low: [f32; 3], radius: f32) -> Result {
    let nearest = length(low.map(|n| n.max(-n - 1.0).max(0.0)));
    if nearest > radius + ROUGHNESS {
        return Ok(());
    }
    // Nothing happens where nothing is loaded.
    let Some(cell) = world
        .cell(at)
        .filter(|cell| *cell != Cell::Whole(Material::AIR))
    else {
        return Ok(());
    };
    let farthest = length(low.map(|n| n.abs().max((n + 1.0).abs())));
    if farthest < radius {
        world.set(at, Material::AIR)?;
        return Ok(());
    }
    let mut brick = world.brick(at).ok_or("it was loaded just now")?;
    // Depends on the place, so that no two holes look the same.
    let mut rng = Seed(9).at(at.x, at.y, at.z);
    for (micro, material) in brick.iter_mut() {
        let inside = [micro.x(), micro.y(), micro.z()].map(|n| (f32::from(n) + 0.5) / 16.0);
        let depth = radius + rng.unit_f32() * ROUGHNESS;
        if length([0, 1, 2].map(|axis| low[axis] + inside[axis])) < depth {
            *material = Material::AIR;
        }
    }
    world.set_brick(at, cell.material(), &brick)?;
    Ok(())
}

fn length([x, y, z]: [f32; 3]) -> f32 {
    (x * x + y * y + z * z).sqrt()
}
