//! What can be seen of the land.

use std::collections::BTreeSet;

use heartstead::{Material, worldgen::testing::World};
use sandbox_world::Sandbox;

/// The last voxel of the world, and the first one.
const EDGE: i64 = (1 << 29) - 1;

struct Land {
    world: World<Sandbox>,
    grass: Material,
    stone: Material,
    ore: Material,
    wood: Material,
    leaves: Material,
    bush: Material,
}

impl Land {
    fn new() -> Self {
        let world = World::new(0);
        let material = |name: &str| world.material(&format!("sandbox:{name}"));
        Self {
            grass: material("grass"),
            stone: material("stone"),
            ore: material("ore"),
            wood: material("wood"),
            leaves: material("leaves"),
            bush: material("bush"),
            world,
        }
    }

    /// The highest ground in a column, without plants.
    fn ground(&self, x: i64, z: i64) -> i64 {
        let plants = [Material::AIR, self.wood, self.leaves, self.bush];
        let mut down = (-32..64).rev();
        (down.find(|y| !plants.contains(&self.world.get([x, *y, z])))).expect("there is ground")
    }

    /// Places where a ravine crosses from one cell of its plan into the next one.
    fn crossings(&self) -> Vec<[i64; 3]> {
        let border = (0..4000).step_by(8).map(|z| [0, z]);
        let border = border.chain((0..4000).step_by(8).map(|x| [x, 1024]));
        let places = border.map(|[x, z]| [x, self.ground(x, z), z]);
        // No valley is as low as this.
        places.filter(|[_, y, _]| *y < 0).collect()
    }
}

#[test]
fn nothing_is_cut_off_at_a_border() {
    let land = Land::new();
    let crossings = land.crossings();
    assert!(!crossings.is_empty(), "no ravine leaves its cell");
    let places = [
        [0, 32, 0],
        [500, 32, -900],
        [-3000, 0, 77],
        [EDGE - 32, 32, 0],
        [-EDGE + 40, -32, EDGE - 40],
        [90, EDGE - 32, 5],
        [90, -EDGE + 32, 5],
    ];
    for at in places.iter().chain(crossings.first()) {
        land.world.check_seams(*at);
    }
}

#[test]
fn it_has_something_of_everything() {
    let land = Land::new();
    let names = [
        "grass", "dirt", "stone", "ore", "gravel", "bush", "wood", "leaves",
    ];
    let mut wanted: BTreeSet<_> = names
        .iter()
        .map(|name| land.world.material(&format!("sandbox:{name}")))
        .collect();
    let columns = (0..400)
        .step_by(3)
        .flat_map(|x| [0, 90, 210].map(|z| (x, z)));
    let mut open = 0;
    for (x, z) in columns {
        let ground = land.ground(x, z);
        for y in -32..64 {
            let material = land.world.get([x, y, z]);
            wanted.remove(&material);
            open += usize::from(y < ground - 5 && material == Material::AIR);
        }
    }
    assert!(wanted.is_empty(), "{wanted:?} is missing");
    assert!(open > 100, "there are caves");
}

#[test]
fn plants_have_something_to_stand_on() {
    let land = Land::new();
    let (mut bushes, mut trunks) = (0, 0);
    for (x, z) in (0..150).flat_map(|x| (0..150).map(move |z| (x, z))) {
        for y in 8..64 {
            let (material, below) = (land.world.get([x, y, z]), land.world.get([x, y - 1, z]));
            if material == land.bush {
                bushes += 1;
                assert_eq!(below, land.grass, "{x}, {y}, {z}");
            } else if material == land.wood {
                trunks += usize::from(below != land.wood);
                assert!([land.grass, land.wood].contains(&below), "{x}, {y}, {z}");
            }
        }
    }
    assert!((30..500).contains(&bushes), "{bushes}");
    assert!((20..500).contains(&trunks), "{trunks}");
}

#[test]
fn it_repeats_upwards_and_there_is_always_some_sky() {
    let land = Land::new();
    // Only the ores are everywhere else.
    let natural = |at| match land.world.get(at) {
        ore if ore == land.ore => land.stone,
        other => other,
    };
    for (x, z) in (0..60).map(|n| (n * 7, n * 5)) {
        for y in -32..224 {
            let material = natural([x, y, z]);
            assert_eq!(material, natural([x, y + 256, z]), "{x}, {y}, {z}");
            assert_eq!(material, natural([x, y - 512, z]), "{x}, {y}, {z}");
            assert!(y < 64 || material == Material::AIR, "{x}, {y}, {z}");
        }
    }
}

#[test]
fn it_begins_on_grass() {
    for seed in 0..20 {
        let world = World::<Sandbox>::new(seed);
        let [x, y, z] = world.begins_at();
        let below = (1..4).map(|down| world.get([x, y - down, z]));
        let mut below = below.skip_while(|material| *material == Material::AIR);
        assert_eq!(
            below.next(),
            Some(world.material("sandbox:grass")),
            "{seed}"
        );
    }
}
