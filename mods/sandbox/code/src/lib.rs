//! Tries out what mods can do. The game itself will be the mod `base`.

use heartstead::prelude::*;

pub struct Sandbox {
    gravel: Material,
}

heartstead::register!(Sandbox);

impl Mod for Sandbox {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.on_change(Self::fall);
        Ok(Self {
            gravel: start.material("sandbox:gravel")?,
        })
    }
}

impl Sandbox {
    /// Gravel falls if there is nothing below it.
    fn fall(&self, world: &mut World, change: &Change) -> Result {
        for at in [change.at, change.at.up()] {
            if world.is(at, self.gravel) && world.is(at.down(), Material::AIR) {
                world.set(at, Material::AIR)?;
                world.set(at.down(), self.gravel)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use heartstead::testing::Game;

    use super::*;

    #[test]
    fn gravel_falls_until_there_is_ground() {
        let mut game = Game::<Sandbox>::new();
        let (gravel, stone) = (
            game.material("sandbox:gravel"),
            game.material("sandbox:stone"),
        );
        let ground = Place::new(0, 0, 0);
        game.world(|world| {
            world.set(ground.down(), stone)?;
            world.set(ground, stone)?;
            // Two on top of each other, and one that lies where it belongs.
            world.set(ground.offset(0, 5, 0), gravel)?;
            world.set(ground.offset(0, 6, 0), gravel)?;
            world.set(ground.offset(0, 1, 0), gravel)
        })
        .unwrap();
        for _ in 0..10 {
            game.tick().unwrap();
        }
        let column = |world: &mut World| {
            let cells = (0..8).map(|y| world.cell(ground.offset(0, y, 0)).ok_or("not loaded"));
            Ok(cells.collect::<Result<Vec<_>, _>>()?)
        };
        let expected = [stone, gravel, gravel, gravel].into_iter();
        let expected = expected.chain([Material::AIR; 4]).map(Cell::Whole);
        assert_eq!(game.world(column).unwrap(), expected.collect::<Vec<_>>());

        // Without its ground, the whole column comes down.
        game.world(|world| world.set(ground, Material::AIR))
            .unwrap();
        for _ in 0..10 {
            game.tick().unwrap();
        }
        let expected = [gravel, gravel, gravel].into_iter();
        let expected = expected.chain([Material::AIR; 5]).map(Cell::Whole);
        assert_eq!(game.world(column).unwrap(), expected.collect::<Vec<_>>());
    }
}
