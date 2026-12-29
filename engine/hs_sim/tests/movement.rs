//! Walks, jumps, and climbs through small worlds.

use std::sync::Arc;

use glam::{DVec3, dvec3};
use hs_core::{
    pos::{ChunkPos, InSpace, LocalPos, MICRO_SIZE, MicroPos, SpaceId, VoxelPos, WORLD_LIMIT},
    rng::{Rng, Seed},
};
use hs_sim::movement::{Abilities, Ability, BadMover, Body, Flight, Input, Mover, STEP, Target};
use hs_world::{
    chunk::{Brick, Chunk, Solid},
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::{MaterialId, Materials},
};

const AIR: MaterialId = MaterialId::AIR;
const STONE: MaterialId = MaterialId(1);
/// Players walk through it.
const BUSH: MaterialId = MaterialId(2);
const SPACE: SpaceId = SpaceId(3);

const ABILITIES: Abilities = Abilities {
    width: 0.625,
    height: 1.75,
    crouched_height: 1.25,
    eyes: 1.625,
    speed: 5.0,
    sprint_speed: 8.0,
    crouch_speed: 2.0,
    ground_acceleration: 60.0,
    air_acceleration: 12.0,
    gravity: 28.0,
    jump_speed: 8.4,
    max_fall: 60.0,
    step: 0.5625,
    mantle: 1.6875,
    mantle_speed: 4.5,
    reach: 5.0,
    flying: None,
};

const STAY: Input = Input {
    toward: [0, 0],
    jump: false,
    crouch: false,
    sprint: false,
    drop: false,
};
/// Along x.
const WALK: Input = Input {
    toward: [127, 0],
    ..STAY
};
const JUMP: Input = Input { jump: true, ..WALK };
const SNEAK: Input = Input {
    crouch: true,
    ..WALK
};

fn here<T>(pos: T) -> InSpace<T> {
    InSpace { space: SPACE, pos }
}

/// Air, and stone below a height of 0.
fn flat() -> Grid {
    let mut grid = Grid::new(Rules::all_solid(32 * 32 * 32));
    for index in 0..7 * 7 * 4 {
        let [x, y, z] = [index % 7 - 3, index / 49 - 2, index / 7 % 7 - 3];
        let fill = if y < 0 { STONE } else { AIR };
        grid.insert(here(ChunkPos::new(x, y, z).unwrap()), Chunk::uniform(fill));
    }
    grid
}

/// Fills everything between two corners, which are rounded to microvoxels.
fn fill(grid: &mut Grid, from: [f64; 3], to: [f64; 3], material: MaterialId) {
    let size = MICRO_SIZE;
    let [from, to] = [from, to].map(|corner| corner.map(|n| (n * size as f64).round() as i64));
    let mut edit = grid.edit();
    let voxels = |axis: usize| from[axis].div_euclid(size)..=(to[axis] - 1).div_euclid(size);
    for x in voxels(0) {
        for y in voxels(1) {
            for z in voxels(2) {
                let at = here(VoxelPos::new(x, y, z).unwrap());
                let first = [x * size, y * size, z * size];
                if (0..3).all(|a| from[a] <= first[a] && first[a] + size <= to[a]) {
                    edit.set(at, material).unwrap();
                    continue;
                }
                let mut brick = match edit.grid().cell(at).unwrap().solid {
                    Solid::Whole(material) => Brick::filled(material),
                    Solid::Refined { brick, .. } => brick.clone(),
                };
                for micro in (0..MicroPos::COUNT).filter_map(MicroPos::from_index) {
                    let cell = [micro.x(), micro.y(), micro.z()].map(i64::from);
                    if (0..3).all(|a| (from[a]..to[a]).contains(&(first[a] + cell[a]))) {
                        brick.set(micro, material);
                    }
                }
                edit.set_brick(at, STONE, brick).unwrap();
            }
        }
    }
    edit.commit();
}

fn put(grid: &mut Grid, from: [f64; 3], to: [f64; 3]) {
    fill(grid, from, to, STONE);
}

fn with(at: DVec3, abilities: Abilities) -> Mover {
    Mover::new(SPACE, Body::new(at), abilities).unwrap()
}

/// Stands on the floor in the middle, or above it.
fn standing(y: f64) -> Mover {
    let mut player = with(dvec3(0.5, y, 0.5), ABILITIES);
    let mut floor = flat();
    if y > 0.0 {
        put(&mut floor, [0.0, 0.0, 0.0], [1.0, y, 1.0]);
    }
    player.step(&floor, STAY);
    assert!(player.body().on_ground);
    player
}

fn steps(player: &mut Mover, grid: &Grid, input: Input, count: usize) {
    for _ in 0..count {
        player.step(grid, input);
    }
}

/// Whether the player overlaps something solid. Looks at every cell, and knows nothing about how
/// players move.
fn is_inside(grid: &Grid, player: &Mover) -> bool {
    let bounds = player.bounds();
    let touched = |axis: usize, cell: f64, size: f64| {
        bounds.min[axis] < cell + size && cell < bounds.max[axis]
    };
    let range = |axis: usize| (bounds.min[axis] as i64 - 2)..(bounds.max[axis] as i64 + 2);
    let mut voxels = range(0)
        .flat_map(|x| range(1).flat_map(move |y| range(2).map(move |z| [x, y, z])))
        .filter(|voxel| (0..3).all(|axis| touched(axis, voxel[axis] as f64, 1.0)));
    voxels.any(|[x, y, z]| {
        let cell = VoxelPos::new(x, y, z)
            .ok()
            .and_then(|at| grid.cell(here(at)));
        match cell.map(|cell| cell.solid) {
            None => true,
            Some(Solid::Whole(material)) => material != AIR,
            Some(Solid::Refined { brick, .. }) => {
                let all = (0..MicroPos::COUNT).filter_map(MicroPos::from_index);
                let mut solid = all.filter(|micro| brick.get(*micro) != AIR);
                solid.any(|micro| {
                    let start = [x, y, z].map(|n| n as f64);
                    let cell = [micro.x(), micro.y(), micro.z()].map(|n| f64::from(n) / 16.0);
                    (0..3).all(|axis| touched(axis, start[axis] + cell[axis], 1.0 / 16.0))
                })
            }
        }
    })
}

#[track_caller]
fn assert_near(found: f64, expected: f64, tolerance: f64) {
    let near = (found - expected).abs() <= tolerance;
    assert!(near, "{found} is not close to {expected}");
}

#[test]
fn walking_sprinting_and_crouching_have_their_speeds() {
    let grid = flat();
    let run = Input {
        sprint: true,
        ..WALK
    };
    let sneak = Input {
        crouch: true,
        ..WALK
    };
    let both = Input {
        sprint: true,
        ..sneak
    };
    for (input, speed) in [(WALK, 5.0), (run, 8.0), (sneak, 2.0), (both, 2.0)] {
        for (toward, share) in [
            ([127, 0], [1.0, 0.0]),
            ([0, -127], [0.0, -1.0]),
            ([-127, 127], [-0.5f64.sqrt(), 0.5f64.sqrt()]),
            ([64, 0], [64.0 / 127.0, 0.0]),
        ] {
            let mut player = standing(0.0);
            let input = Input { toward, ..input };
            steps(&mut player, &grid, input, 30);
            let start = player.body().at;
            steps(&mut player, &grid, input, 60);
            let way = player.body().at - start;
            assert_near(way.x, share[0] * speed, 1e-9);
            assert_near(way.z, share[1] * speed, 1e-9);
            assert_eq!(way.y, 0.0);
            assert!(player.body().on_ground);
        }
    }
}

#[test]
fn starting_and_stopping_take_a_moment() {
    let grid = flat();
    let mut player = standing(0.0);
    player.step(&grid, WALK);
    assert_near(player.body().velocity.x, 1.0, 1e-9);
    steps(&mut player, &grid, WALK, 4);
    assert_eq!(player.body().velocity.x, 5.0);
    steps(&mut player, &grid, STAY, 4);
    assert!(player.body().velocity.x > 0.0);
    player.step(&grid, STAY);
    assert_eq!(player.body().velocity.x, 0.0);
    // In the air, it takes five times as long.
    player.step(&grid, Input { jump: true, ..STAY });
    let before = player.body().velocity.x;
    player.step(&grid, WALK);
    assert_near(player.body().velocity.x - before, 0.2, 1e-9);
}

/// The highest point of a jump.
fn highest(player: &mut Mover, grid: &Grid, input: Input) -> f64 {
    let mut highest = player.body().at.y;
    for _ in 0..60 {
        player.step(grid, input);
        highest = highest.max(player.body().at.y);
    }
    highest
}

#[test]
fn a_jump_clears_one_voxel_and_not_two() {
    let grid = flat();
    let mut player = standing(0.0);
    let height = highest(&mut player, &grid, Input { jump: true, ..STAY });
    assert_near(height, 8.4 * 8.4 / 28.0 / 2.0, 0.01);
    for (wall, over) in [(1.0, true), (1.25, true), (1.5, false), (2.0, false)] {
        let mut grid = flat();
        put(&mut grid, [2.0, 0.0, -5.0], [3.0, wall, 5.0]);
        let mut player = standing(0.0);
        steps(&mut player, &grid, JUMP, 120);
        assert_eq!(player.body().at.x > 3.0, over, "{wall}");
    }
}

#[test]
fn holding_the_button_jumps_again_and_again() {
    let grid = flat();
    let mut player = standing(0.0);
    let mut jumps = 0;
    for _ in 0..180 {
        let before = player.body().velocity.y;
        player.step(&grid, JUMP);
        jumps += u32::from(before <= 0.0 && player.body().velocity.y > 0.0);
    }
    assert_eq!(jumps, 5);
}

#[test]
fn falling_gets_faster_up_to_a_limit() {
    let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    for y in -30..10 {
        grid.insert(here(ChunkPos::new(0, y, 0).unwrap()), Chunk::uniform(AIR));
    }
    let mut player = with(dvec3(16.0, 300.0, 16.0), ABILITIES);
    steps(&mut player, &grid, STAY, 60);
    assert_near(player.body().at.y, 300.0 - 14.0, 0.01);
    steps(&mut player, &grid, STAY, 240);
    assert_eq!(player.body().velocity.y, -60.0);
    assert!(!player.body().on_ground);
}

#[test]
fn a_ceiling_ends_a_jump() {
    let mut grid = flat();
    put(&mut grid, [-5.0, 2.0, -5.0], [5.0, 3.0, 5.0]);
    let mut player = standing(0.0);
    assert_eq!(
        highest(&mut player, &grid, Input { jump: true, ..STAY }),
        0.25
    );
    steps(&mut player, &grid, STAY, 60);
    assert_eq!(player.body().at.y, 0.0);
}

#[test]
fn low_things_are_walked_over_and_high_ones_are_not() {
    for (height, over) in [(1, true), (8, true), (9, true), (10, false), (16, false)] {
        let mut grid = flat();
        put(
            &mut grid,
            [2.0, 0.0, -5.0],
            [4.0, height as f64 / 16.0, 5.0],
        );
        let mut player = standing(0.0);
        for _ in 0..90 {
            player.step(&grid, WALK);
            assert!(player.body().on_ground, "{height}");
        }
        // It is no slower than on flat ground, which it is back on now. Reaching the full speed
        // costs a sixth of a metre.
        let expected = if over {
            dvec3(8.0 - 1.0 / 6.0, 0.0, 0.5)
        } else {
            dvec3(1.6875, 0.0, 0.5)
        };
        assert!(
            player.body().at.distance(expected) < 0.05,
            "{height}: {:?}",
            player.body()
        );
    }
}

#[test]
fn a_step_needs_room_above_it() {
    for (ceiling, over) in [(2.25, true), (2.1875, false)] {
        let mut grid = flat();
        put(&mut grid, [2.0, 0.0, -5.0], [9.0, 0.5, 5.0]);
        put(&mut grid, [-5.0, ceiling, -5.0], [9.0, 4.0, 5.0]);
        let mut player = standing(0.0);
        steps(&mut player, &grid, WALK, 60);
        assert_eq!(player.body().at.y, if over { 0.5 } else { 0.0 });
    }
}

/// Stairs that go up along x, up to a height of 6 m.
fn stairs(grid: &mut Grid, rise: f64, tread: f64) {
    let mut top = 0.0;
    let mut x = 2.0;
    while top < 6.0 {
        top += rise;
        put(grid, [x, 0.0, -2.0], [60.0, top, 2.0]);
        x += tread;
    }
}

#[test]
fn stairs_are_walked_up_and_down_without_leaving_them() {
    for (rise, tread) in [
        (0.5, 0.5),
        (0.5, 1.0),
        (0.0625, 0.0625),
        (0.125, 0.0625),
        (0.25, 0.25),
    ] {
        let mut grid = flat();
        stairs(&mut grid, rise, tread);
        for input in [
            WALK,
            Input {
                sprint: true,
                ..WALK
            },
        ] {
            let mut player = standing(0.0);
            for _ in 0..300 {
                player.step(&grid, input);
                assert!(
                    player.body().on_ground,
                    "{rise} {tread}: {:?}",
                    player.body()
                );
            }
            assert_eq!(player.body().at.y, 6.0, "{rise} {tread}");
            let back = Input {
                toward: [-127, 0],
                ..input
            };
            for _ in 0..330 {
                player.step(&grid, back);
                assert!(
                    player.body().on_ground,
                    "{rise} {tread}: {:?}",
                    player.body()
                );
            }
            assert_eq!(player.body().at.y, 0.0, "{rise} {tread}");
        }
    }
}

#[test]
fn steps_have_to_be_a_quarter_of_a_metre_deep() {
    for (tread, top) in [(0.25, 6.0), (0.1875, 0.0)] {
        let mut grid = flat();
        stairs(&mut grid, 0.5, tread);
        let mut player = standing(0.0);
        steps(&mut player, &grid, WALK, 600);
        assert_eq!(player.body().at.y, top, "{tread}");
    }
}

/// Stands out from a wall by up to `depth` microvoxels everywhere.
fn rough_wall(grid: &mut Grid, depth: u32, rng: &mut Rng) {
    put(grid, [3.0, 0.0, -2.0], [4.0, 6.0, 3.0]);
    let mut edit = grid.edit();
    for index in 0..5 * 6 {
        let at = here(VoxelPos::new(2, index / 5, index % 5 - 2).unwrap());
        let mut brick = Brick::filled(AIR);
        for index in 0..=255 {
            for x in 16 - rng.below(depth + 1)..16 {
                let [y, z] = [index / 16, index % 16];
                brick.set(MicroPos::new(x as u8, y, z).unwrap(), STONE);
            }
        }
        edit.set_brick(at, STONE, brick).unwrap();
    }
    edit.commit();
}

#[test]
fn nobody_walks_up_a_rough_wall() {
    for seed in 0..20 {
        let mut grid = flat();
        rough_wall(&mut grid, 3, &mut Rng::new(Seed(seed)));
        for toward in [[127, 0], [90, 90], [120, 40]] {
            let mut player = standing(0.0);
            steps(&mut player, &grid, Input { toward, ..WALK }, 300);
            assert_eq!(player.body().at.y, 0.0, "{seed} {toward:?}");
        }
    }
}

#[test]
fn rough_ground_is_walked_without_leaving_it() {
    let mut rng = Rng::new(Seed(5));
    let mut grid = flat();
    let mut edit = grid.edit();
    for index in 0..40 * 5 {
        let at = here(VoxelPos::new(index % 40 + 2, 0, index / 40 - 2).unwrap());
        let mut brick = Brick::filled(AIR);
        for index in 0..=255 {
            for y in 0..rng.below(9) {
                brick.set(
                    MicroPos::new(index % 16, y as u8, index / 16).unwrap(),
                    STONE,
                );
            }
        }
        edit.set_brick(at, STONE, brick).unwrap();
    }
    edit.commit();
    let mut player = standing(0.0);
    for _ in 0..400 {
        player.step(&grid, WALK);
        assert!(player.body().on_ground, "{:?}", player.body());
        assert!(!is_inside(&grid, &player));
    }
    assert_near(
        player.body().at.x,
        0.5 + 400.0 * STEP * 5.0 - 1.0 / 6.0,
        0.01,
    );
}

#[test]
fn passing_low_things_in_any_direction_does_not_leave_the_ground() {
    let mut rng = Rng::new(Seed(6));
    let mut grid = flat();
    for index in 0..30 * 30 {
        let corner = [index % 30, index / 30].map(|n| f64::from(n - 15));
        let [x, z] = corner.map(|n| n + f64::from(rng.below(12)) / 16.0);
        let [dx, dz] = [0; 2].map(|_: u32| f64::from(1 + rng.below(8)) / 16.0);
        put(&mut grid, [x, 0.0, z], [x + dx, 0.5, z + dz]);
    }
    let mut player = with(dvec3(-15.5, 0.0, -15.5), ABILITIES);
    player.step(&grid, STAY);
    let mut input = Input {
        sprint: true,
        ..STAY
    };
    let mut on_top = 0;
    for step in 0..20_000 {
        if step % 20 == 0 {
            // Back to the middle from time to time.
            let at = player.body().at;
            input.toward = [at.x, at.z].map(|n| match n.abs() < 14.0 {
                true => rng.below(255) as i8,
                false => -127.0f64.copysign(n) as i8,
            });
        }
        player.step(&grid, input);
        assert!(player.body().on_ground, "{step} {:?}", player.body());
        on_top += u32::from(player.body().at.y == 0.5);
        assert!([0.0, 0.5].contains(&player.body().at.y));
    }
    assert!(on_top > 5000 && on_top < 15_000, "{on_top}");
}

#[test]
fn nobody_is_lifted_when_they_pass_a_low_thing_and_an_edge_at_once() {
    // A platform with a low step on it. Both end at the same place.
    let mut grid = flat();
    put(&mut grid, [-5.0, 0.0, -5.0], [5.0, 1.0, 2.0]);
    put(&mut grid, [2.0, 1.0, -5.0], [3.0, 1.5, 2.0]);
    let mut player = with(dvec3(1.6875, 1.0, 2.3125 - 1.0 / 128.0), ABILITIES);
    player.step(&grid, STAY);
    assert!(player.body().on_ground);
    let input = Input {
        toward: [90, 90],
        ..STAY
    };
    while player.body().at.y > 0.0 {
        player.step(&grid, input);
        assert!(player.body().at.y <= 1.0, "{:?}", player.body());
    }
}

#[test]
fn walking_along_a_wall_is_not_stopped_by_it() {
    let mut grid = flat();
    put(&mut grid, [-20.0, 0.0, 1.0], [40.0, 3.0, 2.0]);
    let mut player = standing(0.0);
    steps(
        &mut player,
        &grid,
        Input {
            toward: [90, 90],
            ..STAY
        },
        120,
    );
    assert_eq!(player.body().at.z, 1.0 - 0.3125);
    assert_eq!(player.body().velocity.z, 0.0);
    assert_near(player.body().at.x, 0.5 + 2.0 * 5.0 * 0.5f64.sqrt(), 0.2);
}

#[test]
fn crouching_fits_into_lower_gaps_and_ends_where_there_is_room() {
    let crouch = Input {
        crouch: true,
        ..WALK
    };
    for (gap, fits) in [
        (1.75, true),
        (1.6875, false),
        (1.25, false),
        (1.1875, false),
    ] {
        let mut grid = flat();
        put(&mut grid, [2.0, gap, -5.0], [4.0, gap + 2.0, 5.0]);
        let mut player = standing(0.0);
        steps(&mut player, &grid, WALK, 120);
        assert_eq!(player.body().at.x > 4.0, fits, "{gap}");
    }
    let mut grid = flat();
    put(&mut grid, [2.0, 1.25, -5.0], [4.0, 3.0, 5.0]);
    let mut player = standing(0.0);
    let standing_eyes = player.eyes();
    steps(&mut player, &grid, crouch, 70);
    assert!(player.body().crouched && (2.0..3.0).contains(&player.body().at.x));
    assert_eq!(player.bounds().max.y, 1.25);
    assert_near(player.eyes().y, standing_eyes.y - 0.5, 1e-9);
    // Letting go changes nothing until the player is out.
    for _ in 0..120 {
        let below = player.bounds().max.x > 2.0 && player.bounds().min.x < 4.0;
        player.step(&grid, WALK);
        assert_eq!(player.body().crouched, below, "{:?}", player.body());
    }
    assert!(player.body().at.x > 5.0);
}

#[test]
fn an_edge_stops_whoever_crouches() {
    let mut grid = flat();
    put(&mut grid, [-3.0, 0.0, -60.0], [3.0, 1.0, 60.0]);
    let on_top = with(dvec3(0.5, 1.0, 0.5), ABILITIES);
    let mut player = on_top;
    player.step(&grid, STAY);
    steps(&mut player, &grid, SNEAK, 60);
    assert!(!player.body().at_edge);
    steps(&mut player, &grid, SNEAK, 200);
    let stopped = *player.body();
    // They can look down, but still stand on some of the ground.
    let left = 3.0 - player.bounds().min.x;
    assert!(left > 0.25 && left <= 0.25 + 2.0 * STEP, "{left}");
    assert!(stopped.on_ground && stopped.at_edge && stopped.at.y == 1.0);
    // That stays so while they stand there, but not when they go.
    steps(&mut player, &grid, STAY, 100);
    assert!(player.body().at_edge);
    let away = Input {
        toward: [-127, 0],
        ..SNEAK
    };
    player.step(&grid, away);
    assert!(!player.body().at_edge);

    // Along the edge, they get on as fast as always.
    let along = Input {
        toward: [90, 90],
        ..SNEAK
    };
    player = Mover::new(SPACE, stopped, ABILITIES).unwrap();
    steps(&mut player, &grid, along, 20);
    let from = player.body().at;
    steps(&mut player, &grid, along, 60);
    let way = player.body().at - from;
    assert_near(way.z, 2.0 / 2f64.sqrt(), 0.01);
    assert!(way.x.abs() <= STEP && player.body().at_edge);

    // Someone who wants to leave can do that, and so can everybody else.
    let drop = Input {
        drop: true,
        ..SNEAK
    };
    for input in [
        drop,
        WALK,
        Input {
            jump: true,
            ..SNEAK
        },
    ] {
        let mut player = Mover::new(SPACE, stopped, ABILITIES).unwrap();
        steps(&mut player, &grid, input, 60);
        let has_left = player.bounds().min.x > 3.0 && !player.body().at_edge;
        assert!(has_left, "{input:?} {:?}", player.body());
    }
    // Being crouched only because of a roof is not enough.
    put(&mut grid, [-5.0, 2.25, -5.0], [5.0, 3.0, 5.0]);
    let mut player = Mover::new(SPACE, stopped, ABILITIES).unwrap();
    player.step(&grid, WALK);
    assert!(player.body().crouched);
    steps(&mut player, &grid, WALK, 60);
    assert_eq!(player.body().at.y, 0.0);
    // Nobody stays in the air when the ground is gone.
    let mut player = Mover::new(SPACE, stopped, ABILITIES).unwrap();
    player.step(&flat(), SNEAK);
    assert!(!player.body().at_edge);
    steps(&mut player, &flat(), SNEAK, 60);
    assert_eq!(player.body().at.y, 0.0);
}

#[test]
fn whoever_crouches_goes_around_a_corner_on_the_side_they_walk_to() {
    // Only the ground where both x and z are large is missing.
    let mut grid = flat();
    put(&mut grid, [-9.0, 0.0, -9.0], [2.0, 1.0, 9.0]);
    put(&mut grid, [-9.0, 0.0, -9.0], [9.0, 1.0, 2.0]);
    for toward in [[40, 120], [120, 40]] {
        let mut player = with(dvec3(2.25, 1.0, 2.25), ABILITIES);
        player.step(&grid, STAY);
        steps(&mut player, &grid, Input { toward, ..SNEAK }, 60);
        let way = player.body().at - dvec3(2.25, 1.0, 2.25);
        let [short, long] = if toward[0] < toward[1] {
            [way.x, way.z]
        } else {
            [way.z, way.x]
        };
        assert!(short < 0.1 && long > 0.5 && way.y == 0.0, "{way}");
    }
}

#[test]
fn a_steep_slope_is_an_edge() {
    let mut grid = flat();
    put(&mut grid, [-3.0, 0.0, -3.0], [2.0, 3.0, 4.0]);
    // Like the rim of a round hole. No single step is too high to be walked down.
    for column in 0..6 {
        let from = 2.0 + f64::from(column) / 16.0;
        let height = 3.0 - 0.4375 * f64::from(column + 1);
        put(
            &mut grid,
            [from, 0.0, -3.0],
            [from + 1.0 / 16.0, height, 4.0],
        );
    }
    let mut player = with(dvec3(0.5, 3.0, 0.5), ABILITIES);
    player.step(&grid, STAY);
    steps(&mut player, &grid, SNEAK, 200);
    let body = player.body();
    assert!(body.at_edge && body.at.y == 3.0, "{body:?}");
}

#[test]
fn low_steps_are_no_edges() {
    let mut grid = flat();
    for step in 0..5 {
        let end = 5.0 - f64::from(step);
        put(
            &mut grid,
            [-3.0, 0.0, -3.0],
            [end, 0.5 * f64::from(step + 1), 4.0],
        );
    }
    let mut player = with(dvec3(0.5, 2.5, 0.5), ABILITIES);
    player.step(&grid, STAY);
    for _ in 0..300 {
        player.step(&grid, SNEAK);
        assert!(player.body().on_ground && !player.body().at_edge);
    }
    assert_eq!(player.body().at.y, 0.0);
}

#[test]
fn whoever_crouches_never_loses_the_ground() {
    let (mut held, mut steps, mut dropped) = (0, 0, 0);
    for (round, middle) in (0..20).flat_map(|round| middles().map(|middle| (round, middle))) {
        let mut rng = Rng::new(Seed(round).derive(&format!("edge {middle:?}")));
        let grid = chaos(middle, &mut rng);
        let start = DVec3::from(middle.map(|n| n as f64)) + dvec3(0.5, 3.0, 0.5);
        let mut player = with(start, ABILITIES);
        let mut input = STAY;
        for step in 0..600 {
            next_input(&mut input, &mut rng);
            input.crouch = step % 200 > 20;
            let before = *player.body();
            player.step(&grid, input);
            let body = player.body();
            if before.on_ground && input.crouch && !input.jump {
                let lost = !body.on_ground || before.at.y - body.at.y > 0.5625 + 2e-3;
                assert!(!lost || input.drop, "{round} {middle:?} {step}: {body:?}");
                dropped += u32::from(lost);
                held += u32::from(body.at_edge);
                steps += 1;
            }
        }
    }
    assert!(
        held > 300 && steps > 10_000 && dropped > 10,
        "{held} {steps} {dropped}"
    );
}

/// A wall in front of the player, of some height.
fn wall(top: f64) -> Grid {
    let mut grid = flat();
    put(&mut grid, [2.0, 0.0, -5.0], [5.0, top, 5.0]);
    grid
}

/// Jumps against the wall, and presses the button again after some steps in the air. Returns the
/// height at which the player is afterwards.
fn jump_twice(grid: &Grid, pause: usize, held: usize) -> f64 {
    let mut player = standing(0.0);
    steps(&mut player, grid, WALK, 30);
    assert_eq!(player.bounds().max.x, 2.0);
    steps(&mut player, grid, JUMP, 1);
    steps(&mut player, grid, WALK, pause);
    let mut top = 0.0f64;
    for step in 0..70 {
        player.step(grid, if step < held { JUMP } else { WALK });
        assert!(!is_inside(grid, &player), "{:?}", player.body());
        top = top.max(if player.body().on_ground {
            player.body().at.y
        } else {
            0.0
        });
    }
    top
}

#[test]
fn pressing_jump_again_in_the_air_climbs_two_voxels_and_never_three() {
    // A jump takes 36 steps.
    for pause in 1..35 {
        assert_eq!(
            jump_twice(&wall(2.0), pause, 12),
            2.0,
            "after {pause} steps"
        );
        assert_eq!(
            jump_twice(&wall(3.0), pause, 70),
            0.0,
            "after {pause} steps"
        );
    }
    // A short press is enough, except right at the start and at the end.
    for pause in 2..30 {
        assert_eq!(jump_twice(&wall(2.0), pause, 1), 2.0, "after {pause} steps");
    }
    assert_eq!(jump_twice(&wall(2.0625), 15, 12), 2.0625);
}

/// It would take longer than the jump that the player wants.
#[test]
fn whatever_a_jump_reaches_is_not_climbed() {
    let mut grid = flat();
    for step in 0..6 {
        let from = 2.0 + 2.0 * f64::from(step);
        put(
            &mut grid,
            [from, f64::from(step), -3.0],
            [16.0, f64::from(step + 1), 4.0],
        );
    }
    // Someone who hops up, and presses the button in any rhythm.
    for period in 8..60 {
        for held in [1, period / 2, period - 1] {
            let mut player = standing(0.0);
            let mut step = 0;
            while player.body().at.y != 6.0 || !player.body().on_ground {
                let jump = step % period < held;
                player.step(&grid, if jump { JUMP } else { WALK });
                assert!(!player.body().crouched, "{period} {held}");
                step += 1;
                assert!(step < 900, "{period} {held}: {:?}", player.body());
            }
        }
    }
    // Everything that is too high to be walked over is still within reach.
    for height in (10..=32).map(|n| f64::from(n) / 16.0) {
        for pause in [2, 9, 17, 25, 33] {
            let mut grid = flat();
            put(&mut grid, [2.0, 0.0, -5.0], [30.0, height, 5.0]);
            let found = jump_twice(&grid, pause, 12);
            assert_eq!(found, height, "after {pause} steps");
        }
    }
}

#[test]
fn an_edge_is_climbed_where_no_jump_leads_to_it() {
    let climbs = |grid: &Grid| {
        let mut player = with(dvec3(1.6875, 0.25, 0.5), ABILITIES);
        player.step(grid, JUMP);
        player.body().crouched
    };
    // Someone who has jumped too short, above a hole. It has to be deeper than a jump is high.
    for (depth, expected) in [(0.25, false), (0.3125, true), (10.0, true)] {
        let mut grid = wall(1.0);
        fill(&mut grid, [-5.0, -depth, -5.0], [2.0, 0.0, 5.0], AIR);
        assert_eq!(climbs(&grid), expected, "{depth}");
    }
    // With a roof above the player or above the edge, only someone who crouches gets there.
    for (from, to) in [(-5.0, 1.6875), (-5.0, 2.0), (2.0, 9.0)] {
        for (roof, expected) in [(2.75, false), (2.6875, true)] {
            let mut grid = wall(1.0);
            put(&mut grid, [from, roof, -5.0], [to, 6.0, 5.0]);
            assert_eq!(climbs(&grid), expected, "{from} {roof}");
        }
    }
}

#[test]
fn whoever_climbs_far_or_barely_jumps_too_low_gets_up() {
    let gets_up = |abilities: Abilities, height: f64| {
        let mut grid = flat();
        put(&mut grid, [2.0, 0.0, -5.0], [30.0, height, 5.0]);
        let mut player = with(dvec3(1.6875, 0.0, 0.5), abilities);
        player.step(&grid, WALK);
        steps(&mut player, &grid, JUMP, 1);
        steps(&mut player, &grid, WALK, 5);
        steps(&mut player, &grid, JUMP, 12);
        steps(&mut player, &grid, WALK, 200);
        assert_eq!(player.body().at.y, height, "{abilities:?}");
    };
    let far = Abilities {
        mantle: 4.0,
        ..ABILITIES
    };
    gets_up(far, 5.0);
    let mut player = with(dvec3(1.6875, 1.0, 0.5), far);
    player.step(&wall(5.0), JUMP);
    assert!(player.body().crouched, "an edge that is just in reach");
    // The highest point of these jumps is above the wall, but only between two steps.
    for steps in 12..24 {
        let time = (f64::from(steps) + 0.5) * STEP;
        let gravity = 2.0 * 1.2505 / (time * time);
        let abilities = Abilities {
            gravity,
            jump_speed: gravity * time,
            ..ABILITIES
        };
        gets_up(abilities, 1.25);
    }
}

#[test]
fn holding_jump_does_not_climb() {
    let grid = wall(2.0);
    let mut player = standing(0.0);
    steps(&mut player, &grid, JUMP, 300);
    assert!(player.body().at.y < 1.3);
    // Neither does pressing it without a direction, or away from the wall, or along it.
    for toward in [[0, 0], [-127, 0], [30, 127]] {
        let mut player = standing(0.0);
        steps(&mut player, &grid, WALK, 30);
        steps(&mut player, &grid, JUMP, 1);
        steps(&mut player, &grid, WALK, 10);
        for _ in 0..60 {
            player.step(&grid, Input { toward, ..JUMP });
            assert!(player.body().at.y < 1.3, "{toward:?}");
        }
    }
    // And someone who cannot do it does not do it.
    let abilities = Abilities {
        mantle: 0.0,
        ..ABILITIES
    };
    let mut player = with(standing(0.0).body().at, abilities);
    for step in 0..300 {
        player.step(&grid, if step % 3 == 0 { WALK } else { JUMP });
    }
    assert!(player.body().at.y < 1.3);
}

#[test]
fn climbing_takes_a_moment_and_ends_on_the_edge() {
    let grid = wall(2.0);
    let mut player = standing(0.0);
    steps(&mut player, &grid, WALK, 30);
    steps(&mut player, &grid, JUMP, 1);
    steps(&mut player, &grid, WALK, 10);
    let start = player.body().at;
    assert!(start.y > 1.0 && start.y < 1.26);
    let mut count = 0;
    while !player.body().on_ground {
        let before = player.body().at;
        player.step(&grid, Input { jump: true, ..STAY });
        // The first step only presses the button towards the wall.
        if count == 0 {
            player = with(before, ABILITIES);
            player.step(&grid, JUMP);
        }
        let way = player.body().at.distance(before);
        assert!(way <= 4.5 * STEP + 1e-9, "{way}");
        count += 1;
        assert!(count < 60);
    }
    // Its middle is above the edge, and holding the button does not make it jump off again.
    assert_eq!(player.body().at, dvec3(2.0, 2.0, 0.5));
    let expected = (2.0 - start.y + 0.3125) / 4.5 / STEP;
    assert!(
        (f64::from(count) - expected).abs() <= 3.0,
        "{count} {expected}"
    );
    steps(&mut player, &grid, JUMP, 10);
    assert_eq!(player.body().at.y, 2.0);
    assert!(!player.body().crouched);
    player.step(&grid, WALK);
    player.step(&grid, JUMP);
    assert!(player.body().at.y > 2.0);
}

#[test]
fn climbing_needs_room_on_top_but_only_to_crouch() {
    for (room, height) in [(1.75, 2.0), (1.6875, 2.0), (1.25, 2.0), (1.1875, 0.0)] {
        let mut grid = wall(2.0);
        put(&mut grid, [2.0, 2.0 + room, -5.0], [5.0, 6.0, 5.0]);
        assert_eq!(jump_twice(&grid, 10, 12), height, "{room}");
    }
    // A roof above the player is in the way as well.
    for (roof, height) in [(3.25, 2.0), (3.1875, 0.0)] {
        let mut grid = wall(2.0);
        put(&mut grid, [-5.0, roof, -5.0], [2.0, 6.0, 5.0]);
        assert_eq!(jump_twice(&grid, 6, 12), height, "{roof}");
        // Nobody starts if they cannot get there.
        let mut player = with(dvec3(1.6875, 1.0, 0.5), ABILITIES);
        player.step(&grid, JUMP);
        assert_eq!(player.body().crouched, height > 0.0, "{roof}");
    }
}

#[test]
fn a_wall_has_to_be_close_to_climb_it() {
    for (gap, climbs) in [(0.1875, true), (0.3125, false)] {
        let mut player = with(dvec3(1.6875 - gap, 1.0, 0.5), ABILITIES);
        player.step(&wall(2.0), JUMP);
        assert_eq!(player.body().crouched, climbs, "{gap}");
    }
}

#[test]
fn an_edge_has_to_be_half_as_deep_as_the_player_is_wide() {
    for (depth, height) in [(0.3125, 2.0), (0.25, 0.0)] {
        let mut grid = wall(2.0);
        put(&mut grid, [2.0 + depth, 2.0, -5.0], [5.0, 6.0, 5.0]);
        assert_eq!(jump_twice(&grid, 10, 12), height, "{depth}");
    }
}

#[test]
fn the_lowest_edge_is_climbed_even_below_an_overhang() {
    // A shelf at 1.5 m with room to crouch, and more wall above it.
    let mut grid = wall(1.5);
    put(&mut grid, [2.0, 2.75, -5.0], [5.0, 6.0, 5.0]);
    assert_eq!(jump_twice(&grid, 6, 12), 1.5);
    // A beam that does not touch the ground.
    let mut grid = flat();
    put(&mut grid, [2.0, 1.5, -5.0], [4.0, 2.0, 5.0]);
    assert_eq!(jump_twice(&grid, 6, 12), 2.0);
}

#[test]
fn what_is_only_beside_the_head_is_no_edge() {
    // Someone who crouches fits below it, but there is nothing to stand on.
    let mut grid = flat();
    put(&mut grid, [2.0, 2.5, -5.0], [5.0, 6.0, 5.0]);
    let mut player = with(dvec3(1.6875, 1.0, 0.5), ABILITIES);
    while !player.body().on_ground {
        player.step(&grid, JUMP);
        assert!(!player.body().crouched);
    }
    assert_eq!(player.body().at.y, 0.0);
}

#[test]
fn climbing_only_ever_goes_up() {
    // A gap that is just high enough for someone who crouches at its bottom.
    let mut grid = wall(1.0);
    put(&mut grid, [2.0, 2.25, -5.0], [5.0, 6.0, 5.0]);
    for (feet, climbs) in [(0.96875, true), (1.03125, false)] {
        let mut player = with(dvec3(1.6875, feet, 0.5), ABILITIES);
        player.step(&grid, JUMP);
        assert_eq!(player.body().crouched, climbs, "from {feet}");
    }
}

#[test]
fn in_a_corner_the_player_climbs_where_they_mostly_walk() {
    let mut grid = wall(2.0);
    put(&mut grid, [-5.0, 0.0, 2.0], [5.0, 2.0, 5.0]);
    for (toward, end) in [([127, 70], [2.0, 1.6875]), ([70, 127], [1.6875, 2.0])] {
        let mut player = with(dvec3(1.6875, 0.5, 1.6875), ABILITIES);
        let input = Input { toward, ..JUMP };
        let mut count = 0;
        while !player.body().on_ground {
            player.step(&grid, input);
            count += 1;
            assert!(count < 60);
        }
        let at = player.body().at;
        assert_eq!((at.y, [at.x, at.z]), (2.0, end));
    }
}

#[test]
fn whatever_gets_in_the_way_ends_climbing() {
    let start = |grid: &Grid| {
        let mut player = standing(0.0);
        steps(&mut player, grid, WALK, 30);
        steps(&mut player, grid, JUMP, 1);
        steps(&mut player, grid, WALK, 5);
        steps(&mut player, grid, JUMP, 5);
        assert!(player.body().at.y < 2.0 && !player.body().on_ground);
        player
    };
    // Something new above the player.
    let mut grid = wall(2.0);
    let mut player = start(&grid);
    put(&mut grid, [0.0, 3.125, 0.0], [2.0, 4.0, 1.0]);
    for _ in 0..90 {
        player.step(&grid, JUMP);
        assert!(!is_inside(&grid, &player));
    }
    assert!(player.body().at.y < 1.3);
    // Something new on the edge.
    let mut grid = wall(2.0);
    let mut player = start(&grid);
    put(&mut grid, [2.0, 2.0, -5.0], [5.0, 3.0, 5.0]);
    steps(&mut player, &grid, JUMP, 90);
    assert!(player.body().at.y < 1.9);
    // Without the edge, there is nothing to stand on.
    let mut grid = wall(2.0);
    let mut player = start(&grid);
    fill(&mut grid, [2.0, 0.0, -5.0], [5.0, 2.0, 5.0], AIR);
    steps(&mut player, &grid, WALK, 90);
    assert_eq!(player.body().at.y, 0.0);
    assert!(player.body().on_ground);
}

#[test]
fn nobody_gets_into_chunks_that_are_not_there() {
    let mut grid = flat();
    let at = here(ChunkPos::new(0, 0, 0).unwrap());
    let chunk = grid.chunk(at).unwrap().clone();
    grid.remove(at);
    let mut player = with(dvec3(5.0, 10.0, 5.0), ABILITIES);
    steps(&mut player, &grid, JUMP, 30);
    assert_eq!(player.body().at, dvec3(5.0, 10.0, 5.0));
    grid.insert(at, chunk);
    steps(&mut player, &grid, STAY, 90);
    assert_eq!(player.body().at.y, 0.0);
    // The same from the side.
    let edge = 4.0 * 32.0;
    let mut player = with(dvec3(edge - 3.0, 0.0, 5.0), ABILITIES);
    steps(&mut player, &grid, WALK, 90);
    assert_eq!(player.bounds().max.x, edge);
}

#[test]
fn whoever_is_inside_something_can_get_out_but_not_further_in() {
    let mut grid = flat();
    let mut player = standing(0.0);
    // It covers the right half of the player.
    put(&mut grid, [0.5, 0.0, -5.0], [3.0, 5.0, 5.0]);
    let at = player.body().at;
    steps(&mut player, &grid, JUMP, 30);
    assert_eq!(player.body().at.x, at.x);
    steps(
        &mut player,
        &grid,
        Input {
            toward: [-127, 0],
            ..STAY
        },
        30,
    );
    assert!(player.body().at.x < -1.0);
    assert!(!is_inside(&grid, &player));
    // Completely enclosed.
    let mut player = standing(0.0);
    put(&mut grid, [-5.0, 0.0, -5.0], [5.0, 5.0, 5.0]);
    for toward in [[127, 0], [-127, 0], [0, 127], [0, -127]] {
        steps(&mut player, &grid, Input { toward, ..JUMP }, 30);
        assert_eq!(player.body().at, at);
    }
}

#[test]
fn flying_goes_through_everything_up_to_the_edge_of_the_world() {
    let grid = flat();
    let flight = Flight {
        speed: 50.0,
        sprint_speed: 100_000.0,
    };
    let abilities = Abilities {
        flying: Some(flight),
        ..ABILITIES
    };
    let mut player = with(dvec3(0.5, 0.0, 0.5), abilities);
    steps(
        &mut player,
        &grid,
        Input {
            crouch: true,
            ..STAY
        },
        60,
    );
    assert!(player.body().at.distance(dvec3(0.5, -50.0, 0.5)) < 1e-9);
    steps(
        &mut player,
        &grid,
        Input {
            toward: [90, -90],
            jump: true,
            ..STAY
        },
        60,
    );
    let way = player.body().at - dvec3(0.5, -50.0, 0.5);
    assert_near(way.length(), 50.0, 1e-9);
    assert_near(way.x / way.y, 90.0 / 127.0, 1e-9);
    assert_near(way.x, -way.z, 1e-9);
    assert!(!player.body().crouched && !player.body().on_ground);
    // Nothing is left of it afterwards.
    player.set_abilities(ABILITIES).unwrap();
    let at = player.body().at;
    player.step(&grid, STAY);
    assert!(player.body().at.distance(at) < 0.1);

    player.set_abilities(abilities).unwrap();
    for (toward, up) in [([127, 0], true), ([-127, 127], false), ([0, -127], true)] {
        let input = Input {
            toward,
            jump: up,
            crouch: !up,
            sprint: true,
            drop: false,
        };
        steps(&mut player, &grid, input, 1_200_000);
        let (bounds, limit) = (player.bounds(), WORLD_LIMIT as f64);
        for (axis, way) in [(0, toward[0]), (1, if up { 1 } else { -1 }), (2, toward[1])] {
            match way {
                1.. => assert_eq!(bounds.max[axis], limit),
                0 => {}
                _ => assert_eq!(bounds.min[axis], -limit),
            }
        }
    }
}

#[test]
fn reach_counts_from_the_eyes_to_the_nearest_point() {
    let player = standing(0.0);
    let voxel = |x, y, z| here(VoxelPos::new(x, y, z).unwrap());
    let whole = |x, y, z| {
        player.reaches(&Target {
            at: voxel(x, y, z),
            micro: None,
        })
    };
    // The eyes are at (0.5, 1.625, 0.5).
    assert!(whole(0, 1, 0) && whole(5, 1, 0) && whole(-5, 1, 0) && whole(0, 6, 0));
    assert!(!whole(6, 1, 0) && !whole(-6, 1, 0) && !whole(0, 7, 0) && !whole(4, 1, 5));
    let micro = |x| {
        let micro = MicroPos::new(x, 10, 8);
        player.reaches(&Target {
            at: voxel(5, 1, 0),
            micro,
        })
    };
    assert!(micro(0) && micro(7) && micro(8) && !micro(9));
    let elsewhere = InSpace {
        space: SpaceId(4),
        pos: voxel(0, 1, 0).pos,
    };
    assert!(!player.reaches(&Target {
        at: elsewhere,
        micro: None
    }));
}

#[test]
fn impossible_players_are_refused() {
    let body = Body::new(dvec3(0.5, 0.0, 0.5));
    let good = Mover::new(SPACE, body, ABILITIES);
    assert!(good.is_ok());
    type Change = fn(&mut Abilities, f64);
    let sizes: [Change; 3] = [
        |a, n| a.width = n,
        |a, n| a.height = n,
        |a, n| a.crouched_height = n,
    ];
    let others: [Change; 14] = [
        |a, n| a.eyes = n,
        |a, n| a.speed = n,
        |a, n| a.sprint_speed = n,
        |a, n| a.crouch_speed = n,
        |a, n| a.ground_acceleration = n,
        |a, n| a.air_acceleration = n,
        |a, n| a.gravity = n,
        |a, n| a.jump_speed = n,
        |a, n| a.max_fall = n,
        |a, n| a.step = n,
        |a, n| a.mantle = n,
        |a, n| a.mantle_speed = n,
        |a, n| a.reach = n,
        |a, n| {
            a.flying = Some(Flight {
                speed: n,
                sprint_speed: 1.0,
            })
        },
    ];
    let refused = |change: Change, value| {
        let mut abilities = ABILITIES;
        change(&mut abilities, value);
        let refused = Mover::new(SPACE, body, abilities);
        assert_eq!(good.unwrap().set_abilities(abilities).err(), refused.err());
        matches!(refused, Err(BadMover::Ability(_)))
    };
    for (index, change) in sizes.into_iter().chain(others).enumerate() {
        for value in [f64::NAN, f64::INFINITY, -f64::INFINITY, -1.0, 1e6] {
            assert!(refused(change, value), "{index} {value}");
        }
    }
    for change in sizes {
        for value in [0.0, 0.3, 1.0 / 2048.0, 5.0] {
            assert!(refused(change, value), "{value}");
        }
    }
    // Nothing is missing, and every name is that of its field.
    let numbers = Abilities::from_fn(|ability| {
        let index = Ability::ALL.iter().position(|it| it.name == ability.name);
        index.unwrap() as f64
    });
    let text = format!("{numbers:#?}");
    for (index, Ability { name, .. }) in Ability::ALL.iter().enumerate() {
        assert!(
            text.contains(&format!("\n    {name}: {index}.0,")),
            "{text}"
        );
    }
    let flying = "\n    flying: None,\n";
    assert_eq!(text.lines().count(), Ability::ALL.len() + 3);
    assert!(text.contains(flying), "{text}");
    assert!(
        refused(|a, n| a.crouched_height = n, 1.875),
        "higher than standing"
    );
    assert!(refused(|a, n| a.eyes = n, 1.875), "above the head");
    assert!(
        refused(|a, n| a.eyes = n, 0.25),
        "in the ground when crouched"
    );
    assert!(
        refused(|a, n| a.mantle_speed = n, 0.0),
        "would never arrive"
    );

    let limit = WORLD_LIMIT as f64;
    for at in [
        dvec3(f64::NAN, 0.0, 0.0),
        dvec3(0.0, f64::INFINITY, 0.0),
        dvec3(0.0, 0.0, limit + 1.0),
        dvec3(0.0, -limit - 1.0, 0.0),
    ] {
        assert_eq!(
            Mover::new(SPACE, Body::new(at), ABILITIES).err(),
            Some(BadMover::Body)
        );
        assert_eq!(
            good.unwrap().place(InSpace {
                space: SPACE,
                pos: at
            }),
            Err(BadMover::Body)
        );
    }
    for velocity in [dvec3(f64::NAN, 0.0, 0.0), dvec3(0.0, -100.5, 0.0)] {
        let mut body = body;
        body.velocity = velocity;
        assert_eq!(
            Mover::new(SPACE, body, ABILITIES).err(),
            Some(BadMover::Body)
        );
    }
}

#[test]
fn whatever_a_player_does_is_possible_for_everyone_who_checks_it() {
    let abilities = Abilities {
        speed: 100.0,
        sprint_speed: 99.9,
        crouch_speed: 77.7,
        ground_acceleration: 5000.0,
        jump_speed: 100.0,
        max_fall: 100.0,
        gravity: 500.0,
        ..ABILITIES
    };
    for (round, middle) in (0..4).flat_map(|round| middles().map(|middle| (round, middle))) {
        let mut rng = Rng::new(Seed(round).derive(&format!("{middle:?}")));
        let grid = chaos(middle, &mut rng);
        let start = DVec3::from(middle.map(|n| n as f64));
        let mut player = with(start, abilities);
        let mut input = STAY;
        for _ in 0..3000 {
            next_input(&mut input, &mut rng);
            input.toward = input
                .toward
                .map(|n| n.saturating_add(rng.below(3) as i8 - 1));
            player.step(&grid, input);
            let copy = Mover::new(SPACE, *player.body(), abilities);
            assert_eq!(copy.err(), None, "{:?}", player.body());
        }
    }
    // Not even the last corner of the world is outside of it.
    for corner in [-1.0, 1.0] {
        let player = with(DVec3::splat(corner * WORLD_LIMIT as f64), abilities);
        let _ = (player.voxel(), player.bounds(), player.eyes());
    }
}

#[test]
fn a_new_place_forgets_what_the_player_was_doing() {
    let grid = wall(2.0);
    let mut player = standing(0.0);
    steps(&mut player, &grid, WALK, 30);
    steps(&mut player, &grid, JUMP, 1);
    steps(&mut player, &grid, WALK, 5);
    steps(&mut player, &grid, JUMP, 3);
    let there = InSpace {
        space: SpaceId(8),
        pos: dvec3(20.0, 5.0, 20.0),
    };
    player.place(there).unwrap();
    assert_eq!(
        (player.space(), player.body()),
        (SpaceId(8), &Body::new(there.pos))
    );
}

/// Random voxels and microvoxels, all around a place.
fn chaos(middle: [i64; 3], rng: &mut Rng) -> Grid {
    let mut grid = Grid::new(Rules::all_solid(32 * 32 * 32));
    let around = |reach: i64| {
        let all = move || -reach..=reach;
        all().flat_map(move |x| all().flat_map(move |y| all().map(move |z| [x, y, z])))
    };
    for step in around(1) {
        let [x, y, z] = [0, 1, 2].map(|axis| (middle[axis] + step[axis] * 32).div_euclid(32));
        if let Ok(at) = ChunkPos::new(x, y, z) {
            grid.insert(here(at), Chunk::uniform(AIR));
        }
    }
    let density = 4 + rng.below(8);
    // Half of the worlds have nothing above the ground except low steps.
    let highest = if rng.below(2) == 0 { 1 } else { 9 };
    let mut edit = grid.edit();
    for step in around(9).filter(|step| step[1] <= highest) {
        let [x, y, z] = [0, 1, 2].map(|axis| middle[axis] + step[axis]);
        let Ok(at) = VoxelPos::new(x, y, z) else {
            continue;
        };
        let result = match rng.below(density) {
            0 => edit.set(here(at), STONE),
            1 => {
                let mut brick = Brick::filled(if rng.below(4) == 0 { STONE } else { AIR });
                let other = [AIR, STONE][rng.below(2) as usize];
                let size = 1 + rng.below(8) as u8;
                for _ in 0..rng.below(12) {
                    let corner = [0; 3].map(|_| rng.below(16) as u8);
                    for [dx, dy, dz] in (0..size).flat_map(|x| {
                        (0..size).flat_map(move |y| (0..size).map(move |z| [x, y, z]))
                    }) {
                        let cell = MicroPos::new(corner[0] + dx, corner[1] + dy, corner[2] + dz);
                        if let Some(cell) = cell {
                            brick.set(cell, other);
                        }
                    }
                }
                edit.set_brick(here(at), STONE, brick)
            }
            2 | 3 if step[1] == 1 => {
                let mut brick = Brick::filled(AIR);
                let top = 1 + rng.below(10) as u8;
                for index in 0..usize::from(top) * 256 {
                    brick.set(MicroPos::from_index(index).unwrap(), STONE);
                }
                edit.set_brick(here(at), STONE, brick)
            }
            // Something to stand on.
            _ if step[1] == -9 || step[1] == 0 && rng.below(3) > 0 => edit.set(here(at), STONE),
            _ => continue,
        };
        result.unwrap();
    }
    edit.commit();
    grid
}

/// Where rounding, borders of chunks, or the edge of the world could cause trouble.
fn middles() -> [[i64; 3]; 6] {
    let edge = WORLD_LIMIT;
    [
        [0, 0, 0],
        [16, 16, 16],
        [-1_000_003, 77, 1 << 20],
        [edge - 2, 3, 3],
        [3, -edge + 9, 3],
        [-edge + 3, edge - 4, -edge + 2],
    ]
}

/// The same thing for a while, then something else.
fn next_input(input: &mut Input, rng: &mut Rng) {
    if rng.below(12) == 0 {
        input.toward = [0; 2].map(|_| [-127, -90, -20, 0, 20, 90, 127][rng.below(7) as usize]);
        input.crouch = rng.below(4) == 0;
        input.sprint = rng.below(2) == 0;
        input.drop = rng.below(4) == 0;
    }
    let change = if input.jump { 5 } else { 15 };
    if rng.below(change) == 0 {
        input.jump = !input.jump;
    }
}

/// Whether anything happened that is not just walking.
#[derive(Debug, Default)]
struct Seen {
    jumps: u32,
    /// Steps spent on the way up to an edge.
    climbs: u32,
    steps: u32,
    crouched: u32,
    distance: f64,
}

#[test]
fn nobody_ever_gets_inside_anything() {
    let mut seen = Seen::default();
    for (round, middle) in (0..25).flat_map(|round| middles().map(|middle| (round, middle))) {
        let mut rng = Rng::new(Seed(round).derive(&format!("{middle:?}")));
        let grid = chaos(middle, &mut rng);
        let start = DVec3::from(middle.map(|n| n as f64));
        let mut some = |most: u32| f64::from(rng.below(most * 1024)) / 1024.0;
        let free = (0..1000).find_map(|_| {
            let at = start + dvec3(some(10), some(8), some(10)) - dvec3(5.0, 1.0, 5.0);
            let player = Mover::new(SPACE, Body::new(at), ABILITIES).ok()?;
            (!is_inside(&grid, &player)).then_some(player)
        });
        let Some(mut player) = free else { continue };
        let mut input = STAY;
        for step in 0..600 {
            next_input(&mut input, &mut rng);
            let before = *player.body();
            player.step(&grid, input);
            let body = player.body();
            assert!(
                !is_inside(&grid, &player),
                "{round} {middle:?} {step}: {body:?}"
            );
            // Nobody moves further than their speed allows, however they do it.
            let way = body.at - before.at;
            assert!(
                way.x.hypot(way.z) <= 8.0 * STEP + 1e-6,
                "{before:?} {body:?}"
            );
            assert!(way.y <= 0.5625 + 1e-6, "{before:?} {body:?}");
            seen.jumps += u32::from(body.velocity.y > 7.5 && before.velocity.y <= 0.0);
            let is_climbing = body.velocity == DVec3::ZERO && !body.on_ground && way.y > 0.0;
            seen.climbs += u32::from(is_climbing);
            seen.steps += u32::from(body.on_ground && way.y > 0.0);
            seen.crouched += u32::from(body.crouched);
            seen.distance += way.length();
        }
    }
    let Seen {
        jumps,
        climbs,
        steps,
        crouched,
        distance,
    } = seen;
    let enough = jumps > 500 && climbs > 500 && steps > 100 && crouched > 5000;
    assert!(enough && distance > 3000.0, "{seen:?}");
}

/// The same world, but some of the air is a material that is not solid. So are some microvoxels
/// next to stone.
fn with_bushes(grid: &Grid, rng: &mut Rng) -> Grid {
    let mut bushy = Grid::new(Rules {
        max_refined: LocalPos::COUNT,
        materials: Arc::new(Materials::new([true, false])),
    });
    let mut places: Vec<_> = grid.positions().collect();
    places.sort();
    for at in places {
        bushy.insert(at, grid.chunk(at).unwrap().clone());
        let mut edit = bushy.edit();
        for index in 0..LocalPos::COUNT {
            let pos = at.pos.voxel(LocalPos::from_index(index).unwrap());
            let brick = match grid.cell(here(pos)).unwrap().solid {
                Solid::Whole(AIR) if rng.below(3) == 0 => {
                    edit.set(here(pos), BUSH).unwrap();
                    continue;
                }
                Solid::Whole(_) => continue,
                Solid::Refined { brick, .. } => brick,
            };
            let mut brick = brick.clone();
            for micro in (0..MicroPos::COUNT).filter_map(MicroPos::from_index) {
                if brick.get(micro) == AIR && rng.below(2) == 0 {
                    brick.set(micro, BUSH);
                }
            }
            edit.set_brick(here(pos), STONE, brick).unwrap();
        }
        edit.commit();
    }
    bushy
}

#[test]
fn a_material_that_is_not_solid_is_like_air() {
    let mut seen = Seen::default();
    for (round, middle) in (0..4).flat_map(|round| middles().map(|middle| (round, middle))) {
        let mut rng = Rng::new(Seed(round).derive(&format!("bush {middle:?}")));
        let grid = chaos(middle, &mut rng);
        let bushy = with_bushes(&grid, &mut rng);
        let start = DVec3::from(middle.map(|n| n as f64)) + dvec3(0.5, 3.0, 0.5);
        let mut player = with(start, ABILITIES);
        let mut other = player;
        let mut input = STAY;
        for step in 0..600 {
            next_input(&mut input, &mut rng);
            let before = *player.body();
            player.step(&grid, input);
            other.step(&bushy, input);
            assert_eq!(player.body(), other.body(), "{round} {middle:?} {step}");
            seen.distance += player.body().at.distance(before.at);
            seen.jumps += u32::from(player.body().velocity.y > 7.5);
        }
    }
    assert!(seen.distance > 300.0 && seen.jumps > 50, "{seen:?}");
}

#[test]
fn every_machine_calculates_the_same() {
    let mut rng = Rng::new(Seed(11));
    let grid = chaos([-1_000_003, 77, 1 << 20], &mut rng);
    let mut player = with(dvec3(-1_000_002.7, 80.0, 1_048_576.3), ABILITIES);
    let mut input = STAY;
    let mut sum = 0u64;
    for _ in 0..5000 {
        next_input(&mut input, &mut rng);
        player.step(&grid, input);
        let body = player.body();
        for value in body
            .at
            .to_array()
            .into_iter()
            .chain(body.velocity.to_array())
        {
            sum = sum.rotate_left(7).wrapping_mul(31) ^ value.to_bits();
        }
    }
    // This number changes whenever players move differently. All that matters is that it is the
    // same on every machine.
    assert_eq!(sum, 16_766_893_297_736_128_931);
}
