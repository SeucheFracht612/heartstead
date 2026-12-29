//! Everything wrong that a generator can do.

use std::{hint::black_box, sync::Mutex};

use heartstead::worldgen::prelude::*;

use crate::Lands;

pub struct Trouble {
    /// What to do wrong, in which function.
    what: String,
    stone: Material,
    calls: Mutex<u64>,
}

impl Trouble {
    pub fn start(start: &mut Start<Lands>) -> Result<Self> {
        let stone = start.material("lands:rock")?;
        let what = start.property::<String>("lands:trouble")?;
        let what = what.of(stone).cloned().unwrap_or_default();
        match &what[..] {
            "start: refuse" => return Err("I would rather not".into()),
            "start: panic" => panic!("I cannot do this"),
            "start: loop" => forever(),
            "start: unknown" => _ = start.material("lands:sand")?,
            "start: other mod" => _ = start.material("other:sand")?,
            "start: other property" => _ = start.property::<f64>("other:hardness")?,
            "start: look" => _ = start.plan(100, |_, _| Ok(0_u8)).at(0, 0),
            "start: small plan" => _ = start.plan(31, |_, _| Ok(0_u8)),
            "start: short noise" => _ = start.noise("a", 1),
            "start: far" => start.features(|_, _| Ok(())).looks(33),
            "start: many" => (0..64).for_each(|_| start.terrain(|_, _| Ok(()))),
            _ => {}
        }
        Ok(Self {
            what,
            stone,
            calls: Mutex::default(),
        })
    }

    pub fn plan(&self) -> Result {
        match &self.what[..] {
            "plan: refuse" => Err("I would rather not".into()),
            "plan: loop" => forever(),
            "plan: panic" => panic!("nothing fits here"),
            _ => Ok(()),
        }
    }

    /// Something that makes a plan too large.
    pub fn ballast(&self) -> Vec<u8> {
        vec![
            0;
            match &self.what[..] {
                "plan: large" => 1 << 20,
                "plan: huge" => 3 << 20,
                _ => 0,
            }
        ]
    }

    pub fn terrain(&self) -> Result {
        let mut calls = self.calls.lock().unwrap();
        *calls += 1;
        match &self.what[..] {
            "terrain: refuse" => Err("I would rather not".into()),
            "terrain: loop" => forever(),
            "terrain: panic" => {
                let list = [1, 2, 3];
                black_box(list[black_box(list.len())]);
                Ok(())
            }
            "terrain: abort" => std::process::abort(),
            "terrain: recurse" => {
                black_box(deeper(1));
                Ok(())
            }
            "terrain: hog" => loop {
                std::mem::forget(black_box(vec![1_u8; 1 << 20]));
            },
            // A new copy can always do this.
            "terrain: leak" => {
                std::mem::forget(black_box(vec![1_u8; 3 << 20]));
                Ok(())
            }
            "terrain: forgetful" if *calls > 1 => panic!("this is call {calls}"),
            _ => Ok(()),
        }
    }

    pub fn after_terrain(&self, area: &mut Terrain) {
        match &self.what[..] {
            // Only a chunk knows where it begins.
            "terrain: seam" => {
                let low = area.low();
                area.fill(|at, before| if at == low { self.stone } else { before });
            }
            "terrain: outside" => {
                let [x, y, z] = area.low();
                black_box(area.volume(4, |_, _, _| 0.0).at([x, y - 1, z]));
            }
            "terrain: column outside" => {
                let [x, _, z] = area.low();
                black_box(area.columns(|_, _| 0_u8).at(x - 1, z));
            }
            "terrain: every third" => drop(area.volume(3, |_, _, _| 0.0)),
            // Every second copy that is used again does something else.
            "terrain: remember" if self.calls.lock().unwrap().is_multiple_of(2) => {
                area.fill(|at, before| self.or_stone(at, before));
            }
            // Only the longest check has a copy that makes so many.
            "terrain: remember for long" if *self.calls.lock().unwrap() > 250 => {
                area.fill(|at, before| self.or_stone(at, before));
            }
            // Only several chunks at once are larger.
            "terrain: large" if area.high()[0] - area.low()[0] >= 32 * area.step() => {
                panic!("this is too much");
            }
            // What the bits are is up to the processor.
            "terrain: nan" if (black_box(0.0_f32) / black_box(0.0)).to_bits() >> 31 == 1 => {
                area.fill(|at, before| self.or_stone(at, before));
            }
            // Calls to the engine count, too.
            "terrain: wait" => loop {
                area.fill(|_, before| before);
            },
            "terrain: bricks" => {
                let mut brick = Brick::filled(self.stone);
                brick.set(MicroPos::from_index(0).unwrap(), Material::AIR);
                let low = area.low();
                for n in 0..32 * 32 * 32 {
                    let [x, y, z] = [n % 32, n / 32 / 32, n / 32 % 32];
                    area.set_brick([low[0] + x, low[1] + y, low[2] + z], self.stone, &brick);
                }
            }
            #[cfg(target_arch = "wasm32")]
            what if what.starts_with("terrain: raw ") => raw(what),
            _ => {}
        }
    }

    /// Replaces a few voxels that are the same ones in every area.
    fn or_stone(&self, at: [i64; 3], before: Material) -> Material {
        match at.iter().all(|n| n % 16 == 0) {
            true => self.stone,
            false => before,
        }
    }

    pub fn features(&self, area: &mut Features) -> Result {
        match &self.what[..] {
            "features: refuse" => Err("I would rather not".into()),
            "features: scatter" => {
                black_box(area.scatter("a", 0).count());
                Ok(())
            }
            "features: seam" => {
                area.set(area.low(), self.stone);
                Ok(())
            }
            // Even if there is something, because it could be different for the neighbours.
            "features: far" => {
                let [x, y, z] = area.low();
                black_box(area.get([x, y - 33, z]));
                Ok(())
            }
            #[cfg(target_arch = "wasm32")]
            what if what.starts_with("features: raw ") => {
                raw(what);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn beginning(&self) -> Result {
        match &self.what[..] {
            "beginning: refuse" => Err("I would rather not".into()),
            _ => Ok(()),
        }
    }

    /// Where the world begins, if not at the usual place.
    pub fn beginning_at(&self) -> Option<[i64; 3]> {
        (self.what == "beginning: far").then_some([1 << 40, 0, 0])
    }
}

fn forever() -> ! {
    let mut number = 1_u64;
    loop {
        number = black_box(number) | 1;
    }
}

fn deeper(depth: u64) -> u64 {
    match black_box(depth) {
        0 => 0,
        depth => deeper(depth + 1) + 1,
    }
}

/// What this SDK would never do. But somebody could write another one.
#[cfg(target_arch = "wasm32")]
fn raw(what: &str) {
    use heartstead::worldgen::internal::bindings::heartstead::worldgen::{
        content, land,
        types::{Cell, Kind, Solids},
    };
    let cell = |x, z| Cell { x, z };
    let last = what.split(' ').next_back().unwrap();
    match last {
        "short" => land::set_solids(&Solids::Each(vec![1; 32_767])),
        "unknown" => land::set_solids(&Solids::Uniform(999)),
        "one-unknown" => {
            let mut cells = vec![1; 32_768];
            cells[32_767] = 999;
            land::set_solids(&Solids::Each(cells));
        }
        "outside" => land::set_cell(32_768, 1),
        "cell-unknown" => land::set_cell(0, 999),
        "brick" => land::set_brick(0, 1, &[1; 4095]),
        "brick-outside" => land::set_brick(40_000, 1, &[1; 4096]),
        "brick-unknown" => land::set_brick(0, 1, &[999; 4096]),
        "parent-unknown" => land::set_brick(0, 999, &[1; 4096]),
        "near" => drop(land::get_near(0, 0, 0)),
        "nearby" => drop(land::get_near(2, 0, 0)),
        "no-plan" => drop(land::get_plan(2, cell(0, 0))),
        "far-plan" => drop(land::get_plan(0, cell(i64::MIN, 0))),
        "many-plans" => land::need_plans(0, cell(0, 0), cell(256, 0)),
        "material" => _ = content::find_material("lands:rock"),
        "mod" => _ = content::has_mod("lands"),
        "property" => _ = content::get_property("lands:hardness", Kind::Number),
        other => panic!("there is nothing called {other}"),
    }
}
