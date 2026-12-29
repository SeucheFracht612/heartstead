//! Calls one function of the engine again and again, to find out how long that takes.

use std::hint::black_box;

use heartstead::prelude::*;

pub struct Measure {
    stone: Material,
    /// Each microvoxel is of another material.
    noise: Vec<Brick>,
    number: WorldValue<i64>,
    bytes: WorldValue<Vec<u8>>,
}

heartstead::register!(Measure);

type Run = fn(&Measure, &mut World, i64) -> Result;

/// Each gets a different number every time.
const FUNCTIONS: [(&str, Run); 13] = [
    ("calculate", |_, _, number| {
        // What a mod that does everything itself would do: 1,000 steps of random numbers.
        let mut rng = Seed(number as u64).at(1, 2, 3);
        black_box((0..1000).map(|_| rng.below(9)).sum::<u32>());
        Ok(())
    }),
    ("time", |_, world, _| {
        black_box(world.time());
        Ok(())
    }),
    ("cell", |_, world, number| {
        black_box(world.cell(near(number)));
        Ok(())
    }),
    ("set", |this, world, number| {
        world.set(
            near(number),
            [Material::AIR, this.stone][number as usize / 32_768 % 2],
        )?;
        Ok(())
    }),
    ("micro", |_, world, number| {
        black_box(world.micro(near(number), micro(number)));
        Ok(())
    }),
    ("set_micro", |this, world, number| {
        world.set_micro(near(number % 64), micro(number), this.stone)?;
        Ok(())
    }),
    ("set_brick", |this, world, number| {
        let brick = &this.noise[number as usize / 1000 % 2];
        world.set_brick(near(number % 1000), this.stone, brick)?;
        Ok(())
    }),
    ("brick", |_, world, number| {
        black_box(world.brick(near(number % 1000)));
        Ok(())
    }),
    ("players", |_, world, _| {
        black_box(world.players());
        Ok(())
    }),
    ("get", |this, world, _| {
        black_box(world.get(this.number));
        Ok(())
    }),
    ("put", |this, world, number| world.put(this.number, number)),
    ("get 60,000 bytes", |this, world, _| {
        black_box(world.get(this.bytes));
        Ok(())
    }),
    ("put 60,000 bytes", |this, world, _| {
        world.put(this.bytes, vec![1; 60_000])
    }),
];

/// A different voxel each time, in one chunk.
fn near(number: i64) -> Place {
    Place::new(number % 32, number / 32 % 32, number / 1024 % 32)
}

fn micro(number: i64) -> MicroPos {
    MicroPos::from_index(number as usize % MicroPos::COUNT).expect("it is below their number")
}

impl Mod for Measure {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.on_command("nothing", |_, _, _, _| Ok(()));
        for (name, run) in FUNCTIONS {
            let name = name.replace([' ', ','], "_");
            start.on_command(&name, move |this, world, _, content| {
                let count = u32::from_le_bytes(content.try_into()?);
                (0..count.into()).try_for_each(|number| run(this, world, number))
            });
        }
        let stone = |number: u32| start.material(&format!("measure:stone_{number}"));
        let stones = (0..20).map(stone).collect::<Result<Vec<_>>>()?;
        let mut rng = Seed(1).at(1, 2, 3);
        let noise = (0..2).map(|_| {
            let mut brick = Brick::filled(Material::AIR);
            for (_, cell) in brick.iter_mut() {
                *cell = stones[rng.below(20) as usize];
            }
            brick
        });
        Ok(Self {
            stone: stones[0],
            noise: noise.collect(),
            number: start.world_value("measure:all", "number")?,
            bytes: start.world_value("measure:all", "bytes")?,
        })
    }
}
