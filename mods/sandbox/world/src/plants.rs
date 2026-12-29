//! What grows on the ground, and what is in it.

use heartstead::worldgen::prelude::*;

use crate::{Sandbox, is_sky};

/// How large a lump of ore is at most, in metres, without the voxel where it begins.
pub const ORE_LOOKS: u32 = 2;
/// The highest tree: its trunk and half of its leaves.
pub const TREE_LOOKS: u32 = 10;
/// Half of the leaves of the largest tree.
const LEAVES: u32 = 3;

impl Sandbox {
    pub(crate) fn ores(&self, area: &mut Features) -> Result {
        if is_sky(area.low()[1], area.high()[1]) {
            return Ok(());
        }
        for ([x, y, z], mut rng) in area.scatter_3d("ores", 14) {
            if area.get([x, y, z]) != self.stone {
                continue;
            }
            let size = i64::from(ORE_LOOKS);
            for dy in 0..=size {
                for (dx, dz) in (0..=size).flat_map(|dz| (0..=size).map(move |dx| (dx, dz))) {
                    if rng.below(3) > 0 {
                        area.replace([x + dx, y + dy, z + dz], self.stone, self.ore);
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn trees(&self, area: &mut Features) -> Result {
        let looks = i64::from(TREE_LOOKS);
        if is_sky(area.low()[1] - looks, area.high()[1]) {
            return Ok(());
        }
        for ([x, z], mut rng) in area.scatter("trees", 11) {
            let radius = i64::from(2 + rng.below(LEAVES - 1));
            let trunk = i64::from(4 + rng.below(TREE_LOOKS - LEAVES - 3));
            if rng.below(3) == 0 {
                continue;
            }
            for (ground, material) in area.surfaces(x, z) {
                if material != self.grass {
                    continue;
                }
                for y in 1..=trunk {
                    area.set([x, ground + y, z], self.wood);
                }
                let size = -radius..=radius;
                for (dx, dz) in (size.clone()).flat_map(|z| size.clone().map(move |x| (x, z))) {
                    for dy in size.clone() {
                        if dx * dx + dy * dy + dz * dz <= radius * radius + 1 {
                            let at = [x + dx, ground + trunk + dy, z + dz];
                            area.replace(at, Material::AIR, self.leaves);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn bushes(&self, area: &mut Features) -> Result {
        if is_sky(area.low()[1] - 1, area.high()[1]) {
            return Ok(());
        }
        for ([x, z], _) in area.scatter("bushes", 9) {
            for (ground, material) in area.surfaces(x, z) {
                if material == self.grass {
                    area.replace([x, ground + 1, z], Material::AIR, self.bush);
                }
            }
        }
        Ok(())
    }
}
