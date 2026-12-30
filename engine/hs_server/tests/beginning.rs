//! New players always appear on the ground, next to where the world begins.

mod common;

use std::{
    collections::BTreeSet,
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

use glam::DVec3;
use hs_core::{
    id::PlayerId,
    jobs::JobPool,
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, SpaceId, VoxelPos, WORLD_LIMIT},
    rng::{Rng, Seed},
};
use hs_mod::worldgen::Worldgen;
use hs_net::{
    clock::Clock,
    connection::{Connection, Kind},
    memory::{Link, pair},
    message::{self, ToServer, VERSION},
};
use hs_server::{Beginning, Server, Settings, World, generator};
use hs_sim::movement::Abilities;
use hs_world::{
    chunk::Brick,
    grid::{Grid, Rules},
    material::{MaterialId, Materials},
};

use common::{
    ABILITIES, STONE, content,
    land::{Land, worldgen},
    mover,
};

/// A world of stone and air.
fn land(begins: [i64; 3], is_stone: impl Fn([i64; 3]) -> bool + Send + Sync + 'static) -> Worldgen {
    let chunk = move |at: ChunkPos, _| {
        let cells = (0..LocalPos::COUNT).map(|index| {
            let voxel = at.voxel(LocalPos::from_index(index).unwrap());
            match is_stone([voxel.x(), voxel.y(), voxel.z()]) {
                true => STONE,
                false => MaterialId::AIR,
            }
        });
        Ok(cells.collect())
    };
    let land = Land {
        begins,
        plan: Box::new(|_| 0),
        chunk: Box::new(chunk),
    };
    worldgen(&content(), land)
}

fn materials() -> Arc<Materials> {
    Arc::new(content().materials())
}

fn find(worldgen: &Worldgen) -> Result<Beginning, String> {
    Beginning::find(worldgen, &materials(), &ABILITIES)
}

/// A world in which everything is loaded that the beginning needs.
fn world(worldgen: &Worldgen, beginning: &Beginning) -> World {
    let mut world = World::new(Grid::new(Rules {
        max_refined: 100,
        materials: materials(),
    }));
    for &at in beginning.chunks() {
        world.grid.insert(at, worldgen.chunk(at.pos).unwrap());
    }
    world
}

/// Where the first player appears.
#[track_caller]
fn first(worldgen: &Worldgen) -> [f64; 3] {
    let beginning = find(worldgen).unwrap();
    let place = beginning.place(&world(worldgen, &beginning), &ABILITIES);
    let InSpace { space, pos } = place.unwrap();
    assert_eq!(space, SpaceId::DEFAULT);
    pos.to_array()
}

#[test]
fn it_finds_the_ground_above_and_below() {
    // How high the ground is, compared to where the generator says that the world begins.
    for ground in [0, 1, -1, 5, -5, 40, -40, 255, -255] {
        for [x, y, z] in [[3, 0, -70], [-1, 1000, 31], [0, -5000, 1 << 28]] {
            let land = land([x, y, z], move |at| at[1] < y + ground);
            let expected = [x as f64 + 0.5, (y + ground) as f64, z as f64 + 0.5];
            assert_eq!(first(&land), expected, "{ground}");
        }
    }
}

#[test]
fn it_prefers_a_cave_to_the_surface() {
    // Only one metre high at the beginning, so nobody fits. Above, there is a real one.
    let is_stone = |[_, y, _]: [i64; 3]| !(y == 0 || (20..24).contains(&y) || y > 100);
    assert_eq!(first(&land([0, 0, 0], is_stone)), [0.5, 20.0, 0.5]);
}

#[test]
fn without_any_ground_there_is_no_beginning() {
    let abyss = find(&land([7, 0, 8], |at| at[1] < -300)).unwrap_err();
    let no_ground = "the world begins at 7, 0, 8, but nobody can stand there, or up to 256 m above \
                     or below";
    assert_eq!(abyss, no_ground);
    let mountain = find(&land([7, 0, 8], |at| at[1] < 300)).unwrap_err();
    assert_eq!(mountain, no_ground);
    // Below the world is no ground.
    let bottom = find(&land([0, 50 - WORLD_LIMIT, 0], |_| false)).unwrap_err();
    assert!(bottom.contains("nobody can stand there"), "{bottom}");
    let top = find(&land([0, WORLD_LIMIT - 20, 0], |_| true)).unwrap_err();
    assert!(top.contains("nobody can stand there"), "{top}");
}

#[test]
fn it_works_next_to_the_edges_of_the_world() {
    let far = WORLD_LIMIT - 1;
    let floor = |y: i64| move |at: [i64; 3]| at[1] < y;
    let up_there = land([far, far - 40, -WORLD_LIMIT], floor(far - 30));
    let expected = [
        far as f64 + 0.5,
        (far - 30) as f64,
        0.5 - WORLD_LIMIT as f64,
    ];
    assert_eq!(first(&up_there), expected);
    let bottom = land([0, -WORLD_LIMIT, 0], floor(1 - WORLD_LIMIT));
    assert_eq!(first(&bottom), [0.5, 1.0 - WORLD_LIMIT as f64, 0.5]);
}

#[test]
fn everything_around_the_beginning_has_to_be_there() {
    let land = |bad: ChunkPos| {
        let chunk = move |at: ChunkPos, _| {
            let is_below = at.y() < 0;
            let material = if is_below { STONE } else { MaterialId::AIR };
            match at == bad {
                true => Err("it is Monday".to_owned()),
                false => Ok(vec![material; LocalPos::COUNT]),
            }
        };
        worldgen(
            &content(),
            Land {
                begins: [5, 0, 5],
                plan: Box::new(|_| 0),
                chunk: Box::new(chunk),
            },
        )
    };
    let bad = |x, y, z| find(&land(ChunkPos::new(x, y, z).unwrap()));
    let reason = bad(-1, 0, 0).unwrap_err();
    assert_eq!(
        reason,
        "the world cannot be made where it begins: mods/a/world: `terrain`: it is Monday (the \
         chunk at -32, 0, 0)"
    );
    assert!(bad(5, 0, 0).is_ok());

    let worldgen = land(ChunkPos::new(5, 0, 0).unwrap());
    let beginning = find(&worldgen).unwrap();
    let count = beginning.chunks().len();
    assert!((8..=12).contains(&count), "{count}");
    // Until all of them are loaded, nobody knows the best place.
    let mut world = world(&worldgen, &beginning);
    let last = *beginning.chunks().last().unwrap();
    let chunk = world.grid.remove(last).unwrap();
    assert_eq!(beginning.place(&world, &ABILITIES), None);
    world.grid.insert(last, chunk.chunk().clone());
    assert!(beginning.place(&world, &ABILITIES).is_some());
}

/// Every place where somebody can stand, as steps from the beginning. Knows only whole voxels, and
/// players that are narrower than one, and up to two high.
fn places(solid: &BTreeSet<[i64; 3]>, taken: &[[i64; 3]]) -> Vec<[i64; 3]> {
    let range = |n: i64| -n..=n;
    let all = range(8).flat_map(|x| range(16).flat_map(move |y| range(8).map(move |z| [x, y, z])));
    all.filter(|&[x, y, z]| {
        let is_solid = |y| solid.contains(&[x, y, z]);
        let is_taken = taken
            .iter()
            .any(|t| t[0] == x && t[2] == z && (t[1] - y).abs() < 2);
        is_solid(y - 1) && !is_solid(y) && !is_solid(y + 1) && !is_taken
    })
    .collect()
}

#[test]
fn whoever_comes_next_gets_the_nearest_place_that_is_left() {
    for seed in 0..40 {
        let mut rng = Rng::new(Seed(seed));
        let worldgen = land([0, 0, 0], |at| at[1] < 0);
        let beginning = find(&worldgen).unwrap();
        let mut world = world(&worldgen, &beginning);
        // Somebody has built and dug here.
        let is_inside = |[x, y, z]: [i64; 3]| x.abs() < 10 && y.abs() < 20 && z.abs() < 10;
        let mut solid: BTreeSet<_> = (-20..0)
            .flat_map(|y| (-10..10).flat_map(move |x| (-10..10).map(move |z| [x, y, z])))
            .filter(|at| is_inside(*at))
            .collect();
        let mut change = world.grid.edit();
        for _ in 0..rng.below(60) {
            let low = [12, 20, 12].map(|n| i64::from(rng.below(n)) - i64::from(n / 2));
            let size = [6, 12, 6].map(|n| 1 + i64::from(rng.below(n)));
            let builds = rng.below(2) == 0;
            for index in 0..size.iter().product() {
                let step = [
                    index % size[0],
                    index / size[0] / size[2],
                    index / size[0] % size[2],
                ];
                let at = [0, 1, 2].map(|axis| low[axis] + step[axis]);
                if !is_inside(at) {
                    continue;
                }
                let material = if builds { STONE } else { MaterialId::AIR };
                let [x, y, z] = at;
                let pos = VoxelPos::new(x, y, z).unwrap();
                let space = SpaceId::DEFAULT;
                change.set(InSpace { space, pos }, material).unwrap();
                match builds {
                    true => solid.insert(at),
                    false => solid.remove(&at),
                };
            }
        }
        change.commit();
        let mut taken = vec![];
        for player in 0..12 {
            let far = |at: &[i64; 3]| at.iter().map(|n| n * n).sum::<i64>();
            let nearest = places(&solid, &taken).iter().map(far).min();
            let place = beginning.place(&world, &ABILITIES);
            let found = place.map(|place| {
                let [x, y, z] = place.pos.to_array();
                assert_eq!(
                    [x.fract().abs(), y.fract(), z.fract().abs()],
                    [0.5, 0.0, 0.5]
                );
                [x, y, z].map(|n| n.floor() as i64)
            });
            assert_eq!(
                found.as_ref().map(far),
                nearest,
                "seed {seed}, player {player}"
            );
            let Some(found) = found else { break };
            assert!(places(&solid, &taken).contains(&found));
            taken.push(found);
            world.join(PlayerId(player), mover(place.unwrap()));
        }
    }
}

#[test]
fn it_knows_microvoxels_and_the_size_of_players() {
    let worldgen = land([0, 0, 0], |at| at[1] < 0);
    let beginning = find(&worldgen).unwrap();
    let mut world = world(&worldgen, &beginning);
    let at = |x, y, z| InSpace {
        space: SpaceId::DEFAULT,
        pos: VoxelPos::new(x, y, z).unwrap(),
    };
    // Thin plates around the beginning.
    let mut change = world.grid.edit();
    let lowest = |index: usize| index < 16 * 16;
    let cells = (0..MicroPos::COUNT).map(|index| match lowest(index) {
        true => STONE,
        false => MaterialId::AIR,
    });
    let plate = Brick::from_cells(&cells.collect::<Vec<_>>());
    for (x, z) in (-2..=2).flat_map(|x| (-2..=2).map(move |z| (x, z))) {
        change.set_brick(at(x, 0, z), STONE, plate.clone()).unwrap();
    }
    change.commit();
    let place = beginning.place(&world, &ABILITIES).unwrap();
    assert_eq!(place.pos, DVec3::new(0.5, 1.0 / 16.0, 0.5));
    let wide = Abilities {
        width: 1.5,
        ..ABILITIES
    };
    let place = beginning.place(&world, &wide).unwrap();
    assert_eq!(place.pos, DVec3::new(0.5, 1.0 / 16.0, 0.5));
    // Now there is a wall next to it, and only the narrow one still fits.
    let mut change = world.grid.edit();
    change.set(at(1, 1, 0), STONE).unwrap();
    change.commit();
    let place = beginning.place(&world, &ABILITIES).unwrap();
    assert_eq!(place.pos, DVec3::new(0.5, 1.0 / 16.0, 0.5));
    let place = beginning.place(&world, &wide).unwrap();
    assert_ne!(place.pos, DVec3::new(0.5, 1.0 / 16.0, 0.5));
    // Without the plate, they stand on the ground, as long as they do not have to crouch there.
    let mut change = world.grid.edit();
    change.set(at(0, 0, 0), MaterialId::AIR).unwrap();
    change.commit();
    let place = beginning.place(&world, &ABILITIES).unwrap();
    assert_eq!(place.pos, DVec3::new(0.5, 0.0, 0.5));
    let cells = (0..MicroPos::COUNT).map(|index| match index < 16 * 16 * 8 {
        true => MaterialId::AIR,
        false => STONE,
    });
    let lamp = Brick::from_cells(&cells.collect::<Vec<_>>());
    let mut change = world.grid.edit();
    change.set_brick(at(0, 1, 0), STONE, lamp).unwrap();
    change.commit();
    let place = beginning.place(&world, &ABILITIES).unwrap();
    assert_ne!((place.pos.x, place.pos.z), (0.5, 0.5));
}

#[test]
fn whoever_comes_into_a_new_world_waits_until_it_is_there() {
    let worldgen = land([40, 0, 5], |at| at[1] < 3);
    let beginning = find(&worldgen).unwrap();
    let pool = JobPool::new(2, 1000).unwrap();
    let world = World::new(Grid::new(Rules {
        max_refined: 100,
        materials: materials(),
    }));
    let mut server = Server::new(world, Settings::default(), ABILITIES, |_, _, _| None);
    server.load_with(&pool, common::save(), generator(worldgen));
    server.keep_loaded(beginning.chunks().clone());
    server.set_spawn(move |_, world, abilities| beginning.place(world, abilities));
    let _clients = [1, 2, 3].map(|number| {
        let (mut ours, theirs) = pair(&Clock::real(), Link::default());
        server.connect(Box::new(theirs));
        let hello = ToServer::Hello {
            version: VERSION,
            player: PlayerId(number),
        };
        ours.send(Kind::Reliable, message::write(&hello)).unwrap();
        ours
    });
    let end = Instant::now() + Duration::from_secs(20);
    while server.world().players.iter().count() < 3 {
        assert!(Instant::now() < end, "they are still not there");
        server.tick();
        sleep(Duration::from_micros(200));
    }
    let players = server.world().players.iter();
    let mut places: Vec<_> = players
        .map(|(_, mover)| {
            let [x, y, z] = mover.body().at.to_array();
            assert_eq!(y, 3.0);
            ((x - 40.5).abs() + (z - 5.5).abs(), x, z)
        })
        .collect();
    // They take turns, so any of them can be the first.
    places.sort_by(|one, other| one.partial_cmp(other).unwrap());
    let distances: Vec<_> = places.iter().map(|(distance, ..)| *distance).collect();
    assert_eq!(distances, [0.0, 1.0, 1.0]);
    assert_ne!(places[1], places[2]);
}
