//! Tries out what mods can do. The game itself will be the mod `base`.

use heartstead::prelude::*;

mod hole;

pub struct Sandbox {
    gravel: Material,
}

heartstead::register!(Sandbox);

impl Mod for Sandbox {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.on_change(Self::fall);
        start.on_command("blast", Self::blast);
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

    /// Blasts a hole around what the player points at. The content is its radius in metres, as an
    /// `f32` in little endian.
    fn blast(&self, world: &mut World, caller: &Caller, content: &[u8]) -> Result {
        let target = caller.target.ok_or("it needs a target")?;
        let micro = target.micro.ok_or("it needs a microvoxel")?;
        let radius = content.try_into().map_err(|_| "it needs a radius")?;
        hole::blast(world, target.at, micro, f32::from_le_bytes(radius))
    }
}

#[cfg(test)]
mod tests {
    use heartstead::testing::Game;

    use super::*;

    /// Blasts a hole as a player would, around the microvoxel that has this number on each axis.
    fn blast(game: &mut Game<Sandbox>, at: Place, micro: u8, radius: f32) -> Result {
        let caller = Caller {
            player: PlayerId(1),
            target: Some(Target {
                at,
                micro: MicroPos::new(micro, micro, micro),
            }),
        };
        game.command("blast", &caller, &radius.to_le_bytes())
    }

    /// Fills a cube around this voxel.
    fn fill(game: &mut Game<Sandbox>, at: Place, reach: i64, name: &str) -> Material {
        let material = game.material(name);
        let fill = |world: &mut World| {
            for place in around(at, reach) {
                world.set(place, material)?;
            }
            Ok(())
        };
        game.world(fill).unwrap();
        material
    }

    fn around(at: Place, reach: i64) -> impl Iterator<Item = Place> {
        let all = move || -reach..=reach;
        let offsets =
            all().flat_map(move |x| all().flat_map(move |y| all().map(move |z| (x, y, z))));
        offsets.map(move |(x, y, z)| at.offset(x, y, z))
    }

    #[test]
    fn no_two_holes_look_the_same() {
        let mut game = Game::<Sandbox>::new();
        let holes = [-16, 16].map(|x| {
            let at = Place::new(x, 0, 0);
            fill(&mut game, at, 5, "sandbox:stone");
            blast(&mut game, at, 8, 3.0).unwrap();
            let bricks = |world: &mut World| {
                let bricks = around(at, 5).map(|place| world.brick(place));
                Ok(bricks.collect::<Vec<_>>())
            };
            let bricks = game.world(bricks).unwrap().into_iter().flatten();
            let dug = |brick: Brick| brick.iter().map(|(_, m)| m == Material::AIR).collect();
            bricks.flat_map::<Vec<_>, _>(dug).collect::<Vec<bool>>()
        });
        let [a, b] = &holes;
        let different = a.iter().zip(b).filter(|(a, b)| a != b).count();
        assert!(different > 10_000, "{different}");
    }

    #[test]
    fn it_leaves_a_round_hole_with_a_rough_wall() {
        let mut game = Game::<Sandbox>::new();
        let middle = Place::new(0, 31, 0);
        let stone = fill(&mut game, middle, 9, "sandbox:stone");
        // One in each corner of a voxel, so that the later ones cut into the others.
        let mut holes: Vec<[f64; 3]> = vec![];
        for (at, corner) in [
            (middle, 0),
            (middle.offset(4, 0, 0), 15),
            (middle.offset(0, 0, 4), 8),
        ] {
            blast(&mut game, at, corner, 3.0).unwrap();
            let inside = (f64::from(corner) + 0.5) / 16.0;
            holes.push([at.x, at.y, at.z].map(|n| n as f64 + inside));

            let look = |world: &mut World| {
                for at in around(middle, 9) {
                    let cell = world.cell(at).ok_or("it is loaded")?;
                    assert!(matches!(cell, Cell::Whole(_)) || cell.material() == stone);
                    // How much of the wall is left here, and how much chance would leave.
                    let (mut left, mut expected, mut variance) = (0.0, 0.0, 0.0);
                    for (micro, material) in world.brick(at).ok_or("it is loaded")?.iter() {
                        let place = [(at.x, micro.x()), (at.y, micro.y()), (at.z, micro.z())];
                        let place = place.map(|(n, m)| n as f64 + (f64::from(m) + 0.5) / 16.0);
                        let distance = |hole: &[f64; 3]| {
                            let way = [0, 1, 2].map(|axis| hole[axis] - place[axis]);
                            let way = way.map(|n| n * n);
                            way.iter().sum::<f64>().sqrt()
                        };
                        let distance = holes.iter().map(distance).fold(f64::INFINITY, f64::min);
                        match distance {
                            ..2.99 => assert_eq!(material, Material::AIR, "{place:?}"),
                            3.26.. => assert_eq!(material, stone, "{place:?}"),
                            _ => {
                                let chance = ((distance - 3.0) / 0.25).clamp(0.0, 1.0);
                                left += f64::from(u8::from(material == stone));
                                expected += chance;
                                variance += chance * (1.0 - chance);
                            }
                        }
                    }
                    let most = 6.0 * f64::sqrt(variance) + 1.0;
                    assert!(
                        f64::abs(left - expected) < most,
                        "{left} of {expected} at {at:?}"
                    );
                }
                Ok(())
            };
            game.world(look).unwrap();
        }
    }

    #[test]
    fn an_impossible_hole_changes_nothing() {
        let mut game = Game::<Sandbox>::new();
        let at = Place::new(0, 0, 0);
        let stone = fill(&mut game, at, 2, "sandbox:stone");
        let caller = |micro| Caller {
            player: PlayerId(1),
            target: Some(Target { at, micro }),
        };
        let right = caller(MicroPos::new(1, 2, 3));
        let no_target = Caller {
            target: None,
            ..right
        };
        let radius = 1.0f32.to_le_bytes();
        for (caller, content) in [
            (no_target, &radius[..]),
            (caller(None), &radius),
            (right, &[]),
            (right, &[0; 5]),
            (right, &f32::NAN.to_le_bytes()),
            (right, &(-1.0f32).to_le_bytes()),
            (right, &4.1f32.to_le_bytes()),
            (right, &f32::INFINITY.to_le_bytes()),
        ] {
            assert!(
                game.command("blast", &caller, content).is_err(),
                "{content:?}"
            );
        }
        let is_whole = |world: &mut World| Ok(around(at, 2).all(|place| world.is(place, stone)));
        assert!(game.world(is_whole).unwrap());
        game.command("blast", &right, &radius).unwrap();
        assert!(!game.world(is_whole).unwrap());
        // The largest one that is possible, at the end of what is loaded.
        let corner = Place::new(60, 60, 60);
        fill(&mut game, corner, 3, "sandbox:stone");
        blast(&mut game, corner, 8, 4.0).unwrap();
        let is_empty =
            |world: &mut World| Ok(around(corner, 1).all(|place| world.is(place, Material::AIR)));
        assert!(game.world(is_empty).unwrap());
    }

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
