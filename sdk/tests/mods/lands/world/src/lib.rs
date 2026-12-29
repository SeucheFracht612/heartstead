//! Makes another random land for every seed, with everything that generators can use. Or it does
//! something wrong, if its data says so.

use heartstead::worldgen::prelude::*;
use serde::{Deserialize, Serialize};

mod trouble;

use trouble::Trouble;

pub struct Lands {
    /// Air is one of them.
    materials: [Material; 5],
    hardness: Property<f64>,
    land: Land,
    trouble: Trouble,
}

/// What is different for every seed.
struct Land {
    random: Seed,
    height: Noise,
    detail: Noise,
    caves: Noise,
    /// For the caves.
    every: i64,
    regions: Plan<Region>,
    paths: Plan<Vec<Path>>,
    looks: u32,
    spacing: i64,
}

#[derive(Serialize, Deserialize)]
struct Region {
    base: f32,
    steep: f32,
    /// Its place in the list.
    material: u8,
    ballast: Vec<u8>,
}

/// A round hole from one place to another.
#[derive(Serialize, Deserialize)]
struct Path {
    from: [i64; 2],
    to: [i64; 2],
    y: i64,
    radius: i64,
}

heartstead::register_world!(Lands);

impl Generator for Lands {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        let trouble = Trouble::start(start)?;
        let random = start.seed("land");
        let mut rng = random.at(0, 0, 0);
        let regions = start.plan(32 + rng.below(300), Self::region);
        let paths = start.plan(64 + rng.below(500), Self::paths);
        let looks = rng.below(33);
        start.terrain(Self::ground);
        for _ in 0..rng.below(3) {
            start.terrain(Self::holes);
        }
        start.features(Self::trees).looks(looks);
        start.features(Self::lumps).looks(looks.min(5));
        start.begin_at(Self::beginning);
        let names = ["rock", "earth", "wood", "leaf"];
        let mut materials = [Material::AIR; 5];
        for (material, name) in materials[1..].iter_mut().zip(names) {
            *material = start.material(&format!("lands:{name}"))?;
        }
        Ok(Self {
            materials,
            hardness: start.property("lands:hardness")?,
            land: Land {
                random,
                height: start.noise("height", 20 + rng.below(200)),
                detail: start.noise("detail", 2 + rng.below(20)),
                caves: start.noise("caves", 5 + rng.below(50)),
                every: 2 << rng.below(5),
                regions,
                paths,
                looks,
                spacing: i64::from(3 + rng.below(20)),
            },
            trouble,
        })
    }
}

impl Lands {
    fn region(&self, cell: &Cell) -> Result<Region> {
        self.trouble.plan()?;
        let mut rng = self.land.random.at(cell.x, 1, cell.z);
        let [x, z] = cell.low();
        let angle = f64::from(rng.below(1000)) + cell.size() as f64;
        Ok(Region {
            base: self.land.height.at(x, z) * 30.0 + math::sin(angle) as f32,
            steep: math::powf(1.3, rng.below(9) as f32),
            material: 1 + rng.below(4) as u8,
            ballast: self.trouble.ballast(),
        })
    }

    /// The other plan decides where they are.
    fn paths(&self, cell: &Cell) -> Result<Vec<Path>> {
        let mut rng = self.land.random.at(cell.x, 2, cell.z);
        let [x, z] = cell.low();
        let mut place = || {
            let mut along = || i64::from(rng.below(cell.size() as u32));
            [x + along(), z + along()]
        };
        let ends = [place(), place()];
        let regions = &self.land.regions;
        let path = |[from, to]: [[i64; 2]; 2]| Path {
            from,
            to,
            y: regions.at(from[0], from[1]).base as i64,
            radius: 2 + from[0].rem_euclid(5),
        };
        Ok(vec![path(ends)])
    }

    fn ground(&self, area: &mut Terrain) -> Result {
        self.trouble.terrain()?;
        let Land {
            height,
            detail,
            caves,
            every,
            regions,
            ..
        } = &self.land;
        let columns = area.columns(|x, z| {
            let region = regions.at(x, z);
            let height = region.base + height.at(x, z) * 20.0 * region.steep;
            (
                height + detail.at(x, z),
                self.materials[usize::from(region.material)],
            )
        });
        let caves = area.volume(*every, |x, y, z| caves.at_3d(x, y, z));
        area.fill(|[x, y, z], _| {
            if x.rem_euclid(32) == 0 && y.rem_euclid(16) == 0 && z.rem_euclid(64) == 0 {
                return self.materials[3];
            }
            let (height, material) = *columns.at(x, z);
            // Far from the middle, a `f32` cannot tell a voxel from the next one.
            let below = height - y as f32;
            match below {
                _ if below < 0.0 || caves.at([x, y, z]) > 0.35 => Material::AIR,
                0.0..3.0 => material,
                _ => self.materials[1],
            }
        });
        // From farther away, that would take long.
        if area.step() <= 8 {
            let (low, high) = (area.low(), area.high());
            let along = |axis: usize, every: i64| {
                let first = -(-low[axis]).div_euclid(every) * every;
                (first..=high[axis]).step_by(every as usize)
            };
            let columns = along(0, 32).flat_map(|x| along(2, 64).map(move |z| (x, z)));
            for (x, z) in columns {
                for y in along(1, 16) {
                    area.set_brick([x, y, z], self.materials[3], &self.half(y));
                    // Only seen from close by, because all of these numbers are odd.
                    let odd = [x + 1, y + 1, z + 1];
                    area.set_brick(odd, self.materials[4], &self.half(y));
                }
            }
        }
        self.trouble.after_terrain(area);
        Ok(())
    }

    /// The lower part is made of one material, the rest is air.
    fn half(&self, seed: i64) -> Brick {
        let mut rng = self.land.random.at(seed, 3, 0);
        // Never all of it, or it would be a whole voxel.
        let (height, material) = (
            rng.below(15) as u8,
            self.materials[1 + rng.below(4) as usize],
        );
        let mut brick = Brick::filled(Material::AIR);
        for (at, cell) in brick.iter_mut() {
            if at.y() <= height {
                *cell = material;
            }
        }
        brick
    }

    fn holes(&self, area: &mut Terrain) -> Result {
        let ([x0, y0, z0], [x1, y1, z1]) = (area.low(), area.high());
        // As far as the largest one can reach.
        let near = self.land.paths.within([x0 - 7, z0 - 7], [x1 + 7, z1 + 7]);
        let paths = near.iter().flat_map(|(_, paths)| paths.iter());
        let is_here = |path: &&Path| (y0 - path.radius..=y1 + path.radius).contains(&path.y);
        let paths: Vec<_> = paths.filter(is_here).collect();
        if paths.is_empty() {
            return Ok(());
        }
        area.fill(|[x, y, z], before| {
            let is_inside = |path: &&&Path| {
                let along = [0, 1].map(|axis| (path.to[axis] - path.from[axis]) as f64);
                let from = [x - path.from[0], z - path.from[1]].map(|n| n as f64);
                let length = along[0] * along[0] + along[1] * along[1];
                let t = (from[0] * along[0] + from[1] * along[1]) / length.max(1.0);
                let t = t.clamp(0.0, 1.0);
                let far = [
                    from[0] - along[0] * t,
                    (y - path.y) as f64,
                    from[1] - along[1] * t,
                ];
                let far = math::sqrt(far[0] * far[0] + far[1] * far[1] + far[2] * far[2]);
                far < path.radius as f64
            };
            match paths.iter().find(is_inside) {
                Some(_) => Material::AIR,
                None => before,
            }
        });
        Ok(())
    }

    /// Balls of leaves on trunks, as large as they can be.
    fn trees(&self, area: &mut Features) -> Result {
        self.trouble.features(area)?;
        let [_, _, _, wood, leaf] = self.materials;
        let reach = i64::from(self.land.looks);
        let radius = (reach / 3).min(4);
        for ([x, z], mut rng) in area.scatter("trees", self.land.spacing) {
            // It has to see the ground from everywhere that the tree can reach.
            let height = i64::from(1 + rng.below(4)).min(reach - 2 * radius);
            for (ground, material) in area.surfaces(x, z) {
                let is_far = ground + height + radius < area.low()[1];
                if is_far || self.hardness.of(material).is_none_or(|hard| *hard > 2.5) {
                    continue;
                }
                for y in 1..=height {
                    area.set([x, ground + y, z], wood);
                }
                for dy in -radius..=radius {
                    for dz in -radius..=radius {
                        for dx in -radius..=radius {
                            if dx * dx + dy * dy + dz * dz <= radius * radius {
                                let at = [x + dx, ground + height + dy, z + dz];
                                area.replace(at, Material::AIR, leaf);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Something in the ground, and microvoxels below it.
    fn lumps(&self, area: &mut Features) -> Result {
        let reach = i64::from(self.land.looks.min(5));
        for ([x, y, z], mut rng) in area.scatter_3d("lumps", self.land.spacing + 5) {
            let material = self.materials[rng.below(5) as usize];
            let size = i64::from(rng.below(3)).min(reach);
            if area.get([x, y, z]) != self.materials[1] {
                continue;
            }
            for n in 0..(size + 1).pow(3) {
                let [dx, dy, dz] = [n, n / (size + 1), n / (size + 1).pow(2)];
                let [dx, dy, dz] = [dx, dy, dz].map(|n| n % (size + 1));
                area.replace([x + dx, y + dy, z + dz], self.materials[1], material);
            }
            if reach > 0 {
                area.set_brick([x, y - 1, z], self.materials[2], &self.half(y));
            }
        }
        Ok(())
    }

    fn beginning(&self) -> Result<[i64; 3]> {
        self.trouble.beginning()?;
        let [x, z] = [300, -200];
        let usual = [x, self.land.regions.at(x, z).base as i64, z];
        Ok(self.trouble.beginning_at().unwrap_or(usual))
    }
}
