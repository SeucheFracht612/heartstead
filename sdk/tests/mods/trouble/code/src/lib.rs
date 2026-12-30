//! Does everything wrong that a mod can do wrong.

use std::hint::black_box;

use heartstead::prelude::*;

pub struct Trouble {
    stone: Material,
    count: WorldValue<i64>,
}

heartstead::register!(Trouble);

impl Mod for Trouble {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        log("this will be trouble");
        start.on_change(Self::changed);
        start.on_command("work", Self::work);
        start.on_command("nothing", |_, _, _, _| Ok(()));
        start.on_command("refuse", |this, world, _, _| {
            this.touch(world)?;
            Err("I would rather not".into())
        });
        start.on_command("loop", |this, world, _, _| {
            this.touch(world)?;
            let mut number = 1_u64;
            while black_box(number) != 0 {
                number |= 1;
            }
            Ok(())
        });
        start.on_command("panic", |this, world, _, content| {
            this.touch(world)?;
            let list = [1, 2, 3];
            log(list[usize::from(content[0])]);
            Ok(())
        });
        start.on_command("hog", |this, world, _, _| {
            this.touch(world)?;
            let mut all = vec![];
            loop {
                all.push(black_box(vec![1_u8; 1 << 20]));
            }
        });
        start.on_command("ask", |_, _, _, _| {
            // It can live with getting nothing.
            let mut much: Vec<u8> = vec![];
            match much.try_reserve(1 << 30) {
                Ok(()) => Err("there is no limit".into()),
                Err(_) => Ok(()),
            }
        });
        start.on_command("abort", |this, world, _, _| {
            this.touch(world)?;
            std::process::abort()
        });
        start.on_command("recurse", |this, world, _, _| {
            this.touch(world)?;
            log(deeper(1));
            Ok(())
        });
        start.on_command("flood", |this, world, _, _| {
            // It does not even notice that this fails at some point.
            for y in 0..32 {
                for z in 0..64 {
                    for x in 0..64 {
                        let _ = world.set(Place::new(x, y, z), this.stone);
                    }
                }
            }
            Ok(())
        });
        start.on_command("wait", |this, world, _, _| {
            this.touch(world)?;
            // Calls to the engine count as well.
            loop {
                black_box(world.brick(Place::new(0, 0, 0)));
            }
        });
        start.on_command("shout", |this, world, _, _| {
            this.touch(world)?;
            let text = "a".repeat(1 << 20);
            loop {
                log(&text);
            }
        });
        start.on_command("say", |_, _, _, content| {
            // 200 lines of this many KiB.
            let text = "a".repeat(usize::from(content[0]) << 10);
            for _ in 0..200 {
                log(&text);
            }
            Ok(())
        });
        start.on_command("nonsense", Self::nonsense);
        Ok(Self {
            stone: start.material("trouble:stone")?,
            count: start.world_value("trouble:all", "count")?,
        })
    }
}

fn deeper(depth: u64) -> u64 {
    match black_box(depth) {
        0 => 0,
        depth => deeper(depth + 1) + 1,
    }
}

impl Trouble {
    /// Changes something that has to be taken back.
    fn touch(&self, world: &mut World) -> Result {
        world.set(Place::new(1, 2, 3), self.stone)?;
        let count = world.get(self.count);
        world.put(self.count, count + 1)
    }

    /// Always changes the same, in many steps.
    fn work(&self, world: &mut World, _: &Caller, content: &[u8]) -> Result {
        let mut rng = Seed(content[0].into()).at(1, 2, 3);
        for _ in 0..200 {
            let mut near = || i64::from(rng.below(6)) - 3;
            let at = Place::new(near(), near(), near());
            let material = [Material::AIR, self.stone][rng.below(2) as usize];
            match rng.below(4) {
                0 => world.set(at, material)?,
                1 => {
                    let micro = MicroPos::from_index(rng.below(4096) as usize);
                    world.set_micro(at, micro.ok_or("too large")?, material)?
                }
                2 => {
                    let mut brick = world.brick(at).ok_or("not loaded")?;
                    for (_, cell) in brick.iter_mut().step_by(7) {
                        *cell = material;
                    }
                    world.set_brick(at, self.stone, &brick)?
                }
                _ => {
                    self.touch(world)?;
                    true
                }
            };
        }
        Ok(())
    }

    /// Fails in one way or another, depending on which material was there before.
    fn changed(&self, world: &mut World, change: &Change) -> Result {
        if world.is(change.at, self.stone) && change.before == self.stone {
            return Err("this did not change".into());
        }
        Ok(())
    }

    /// The SDK does not let anybody do this by accident.
    #[cfg(target_arch = "wasm32")]
    fn nonsense(&self, world: &mut World, _: &Caller, content: &[u8]) -> Result {
        use heartstead::internal::bindings::heartstead::server::{
            content::{Kind, Owner, find_field, find_material, get_property},
            game::{get_micro, get_value, set_brick, set_cell, set_micro, set_value},
            types::{Place, PlayerId, Subject, Value},
        };
        self.touch(world)?;
        let place = |x| Place {
            space: 0,
            x,
            y: 0,
            z: 0,
        };
        let nobody = PlayerId { high: 1, low: 2 };
        // The first ones are refused, the others end the call.
        for number in content {
            let refused = match number {
                0 => set_cell(place(0), 60_000).map(|_| ()),
                1 => set_cell(place(i64::MAX), 0).map(|_| ()),
                2 => set_cell(
                    Place {
                        space: 77,
                        ..place(0)
                    },
                    0,
                )
                .map(|_| ()),
                3 => set_brick(place(0), 0, &[60_000; 4096]).map(|_| ()),
                4 => get_value(60_000, Subject::World).map(|_| ()),
                5 => set_value(0, Subject::Player(nobody), &Value::Integer(1)),
                6 => set_value(0, Subject::World, &Value::Text("no".into())),
                7 => set_value(0, Subject::World, &Value::Material(60_000)),
                8 => find_material("nobody:nothing").map(|_| ()),
                9 => find_material("").map(|_| ()),
                10 => get_property("nothing", Kind::Text).map(|_| ()),
                11 => find_field(Owner::Player, "trouble:all", "count", Kind::Integer).map(|_| ()),
                12 => find_field(Owner::World, "trouble:all", "count", Kind::Text).map(|_| ()),
                13 => get_micro(place(0), 4096)
                    .ok_or_else(String::new)
                    .map(|_| ()),
                14 => set_micro(place(0), 60_000, 0).map(|_| ()),
                15 => set_brick(place(0), 0, &[0; 4095]).map(|_| ()),
                16 => set_brick(place(0), 0, &[]).map(|_| ()),
                _ => Ok(()),
            };
            match refused {
                Ok(()) => return Err(format!("number {number} was fine").into()),
                Err(reason) => log(format!("{number}: {reason}")),
            }
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn nonsense(&self, _: &mut World, _: &Caller, _: &[u8]) -> Result {
        Err("only possible from inside a sandbox".into())
    }
}
