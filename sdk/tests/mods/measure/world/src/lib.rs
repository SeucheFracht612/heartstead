//! Uses up everything that a call can have, always for the same thing, to find out how long that
//! takes.

use std::hint::black_box;

use heartstead::worldgen::prelude::*;

pub struct Measure {
    what: String,
    stone: Material,
}

heartstead::register_world!(Measure);

impl Generator for Measure {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        let stone = start.material("measure:stone_0")?;
        let what = start.property::<String>("measure:what")?;
        let what = what.of(stone).cloned().unwrap_or_default();
        match &what[..] {
            "find a material" => loop {
                black_box(start.material("measure:stone_1")?);
            },
            "get a property" => loop {
                black_box(start.property::<String>("measure:what")?);
            },
            _ => {}
        }
        start.plan(1 << 20, |_, _| Ok(vec![1_u8; 1 << 19]));
        start.plan(32, |_, _| Ok(1_u8));
        start.terrain(Self::terrain);
        start.features(Self::features).looks(32);
        Ok(Self { what, stone })
    }
}

impl Measure {
    fn terrain(&self, area: &mut Terrain) -> Result {
        // Something for features to look at.
        area.fill(|[x, ..], _| [Material::AIR, self.stone][x.rem_euclid(2) as usize]);
        match &self.what[..] {
            // What a mod that does everything itself would do.
            "calculate" => loop {
                black_box(Seed(black_box(1)).at(1, 2, 3).below(9));
            },
            "nothing" | "get near terrain" => Ok(()),
            what => self.call_the_engine(what),
        }
    }

    fn features(&self, _: &mut Features) -> Result {
        match &self.what[..] {
            "nothing" => Ok(()),
            what => self.call_the_engine(what),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn call_the_engine(&self, what: &str) -> Result {
        Err(format!("only in a sandbox: {what}").into())
    }

    /// Without anything from the SDK in between.
    #[cfg(target_arch = "wasm32")]
    fn call_the_engine(&self, what: &str) -> Result {
        use heartstead::worldgen::internal::bindings::heartstead::worldgen::{
            land,
            types::{Cell, Solids},
        };
        const COUNT: usize = 32 * 32 * 32;
        let mixed = |first: u16, second: u16| {
            let cells = (0..COUNT).map(|n| if n % 2 == 0 { first } else { second });
            Solids::Each(cells.collect())
        };
        // Everything is different every time, so that the engine has the most to do.
        let both = [mixed(1, 2), mixed(2, 1)];
        let materials = match what {
            "set microvoxels of 20 materials" => 20,
            "set microvoxels of 256 materials" => 256,
            _ => 2,
        };
        let brick = |seed: u64| -> Vec<u16> {
            let mut rng = Seed(seed).at(1, 2, 3);
            (0..4096).map(|_| 1 + rng.below(materials) as u16).collect()
        };
        let bricks = [brick(0), brick(1)];
        land::set_solids(&both[0]);
        for number in 0_usize.. {
            let odd = number % 2;
            match what {
                "get the area" => _ = black_box(land::get_area()),
                "get voxels" => drop(black_box(land::get_solids())),
                "get near terrain" => drop(black_box(land::get_near(1, 0, 0))),
                "set voxels" => land::set_solids(&both[odd]),
                "set one material" => land::set_solids(&Solids::Uniform([1, 2][odd])),
                "set a voxel" => {
                    let index = (number * 77 % COUNT) as u32;
                    land::set_cell(index, [1, 2][number / COUNT % 2]);
                }
                "set a voxel of one material" => {
                    land::set_solids(&Solids::Uniform(1));
                    land::set_cell(1, 2);
                }
                what if what.starts_with("set microvoxels") => {
                    // As many as a chunk can have.
                    let index = (number % 4096) as u32;
                    land::set_brick(index, 1, &bricks[number / 4096 % 2]);
                }
                "get a large plan" => {
                    drop(black_box(land::get_plan(0, Cell { x: 0, z: 0 })));
                }
                "get a small plan" => {
                    drop(black_box(land::get_plan(1, Cell { x: 0, z: 0 })));
                }
                "need many plans" => {
                    land::need_plans(1, Cell { x: 0, z: 0 }, Cell { x: 15, z: 15 });
                }
                _ => return Err(format!("there is no `{what}`").into()),
            }
        }
        Ok(())
    }
}
