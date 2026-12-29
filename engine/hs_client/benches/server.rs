//! Measures a server together with its clients, and fails if a busy tick takes too long.
//!
//! Run with `cargo bench -p hs_client`. Takes a few seconds. Results are recorded in
//! `docs/project_status.md`.

use std::{
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use glam::{DVec3, dvec3};
use hs_client::{Change, Client};
use hs_core::{
    id::{Name, PlayerId},
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_net::{
    clock::Clock,
    memory::{Link, pair},
    message::MAX_AHEAD,
};
use hs_server::{Failure, Server, Settings, Transaction, World, WriteError};
use hs_sim::movement::{Abilities, Body, Input, Mover};
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::{MaterialId, Materials},
};

/// With 8 clients, half of what a tick has. The rest is for physics, creatures, and mods.
const BUSY_TICK_LIMIT: Duration = Duration::from_millis(16);

/// For taking in one update while the player is as far ahead of the server as possible. This
/// happens up to 30 times per second, in the middle of a frame.
const REPLAY_LIMIT: Duration = Duration::from_millis(4);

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

const RADIUS: u8 = 12;
const HEIGHT: u8 = 8;
const FULL_VIEW: usize = 25 * 25 * 17;

/// The world reaches this much further than one full view.
const MARGIN: i64 = 4;

fn here<T>(pos: T) -> InSpace<T> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos,
    }
}

fn material(number: u32) -> MaterialId {
    MaterialId(number as u16)
}

/// Hills of three layers, with a few lumps of ore.
fn terrain(at: ChunkPos) -> Chunk {
    let origin = at.origin();
    let mut rng = Seed(1).at(at.x(), at.y(), at.z());
    let solids: Vec<_> = (0..LocalPos::COUNT)
        .map(|index| {
            let local = LocalPos::from_index(index).unwrap();
            let pos = at.voxel(local);
            let (x, z) = (pos.x() as f64, pos.z() as f64);
            let ground = (x / 40.0).sin() * 12.0 + (z / 31.0).cos() * 9.0 + (x * z / 900.0).sin();
            let depth = ground as i64 - pos.y();
            let lump = local.x() / 3 + local.y() / 3 * 5 + local.z() / 3 * 7;
            match depth {
                ..0 => MaterialId::AIR,
                0 => material(1),
                1..4 => material(2),
                _ if lump.is_multiple_of(61) && origin.y() < -64 => material(4 + rng.below(2)),
                _ => material(3),
            }
        })
        .collect();
    Chunk::from_solids(&solids)
}

fn world() -> World {
    let radius = i64::from(RADIUS) + MARGIN;
    let height = i64::from(HEIGHT);
    let mut all = vec![];
    for x in -radius..=radius {
        for y in -height..=height {
            for z in -radius..=radius {
                all.push(ChunkPos::new(x, y, z).unwrap());
            }
        }
    }
    let mut world = World::new(Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED)));
    let threads = std::thread::available_parallelism().unwrap().get();
    std::thread::scope(|scope| {
        let make = |part: &[ChunkPos]| part.iter().map(|at| terrain(*at)).collect::<Vec<_>>();
        let parts = all.chunks(all.len().div_ceil(threads));
        let parts: Vec<_> = parts
            .map(|part| (part, scope.spawn(move || make(part))))
            .collect();
        for (part, chunks) in parts {
            for (at, chunk) in part.iter().zip(chunks.join().unwrap()) {
                world.grid.insert(here(*at), chunk);
            }
        }
    });
    world
}

/// Above the ground in one of the chunks along x.
fn place(chunk: i64) -> InSpace<DVec3> {
    here(dvec3((chunk * 32 + 16) as f64, 24.0, 16.0))
}

fn put(server: &mut Server, player: PlayerId, chunk: i64) {
    let done: Result<_, WriteError> =
        server.transact(|change| change.move_player(player, place(chunk)));
    done.unwrap();
}

/// A different direction for every player, now and then with a jump.
fn walk(player: usize, step: u32) -> Input {
    let toward = [(100, 70), (-90, 80), (-60, -110), (120, -20)][player % 4];
    Input {
        toward: [toward.0, toward.1],
        jump: step % 40 < 5,
        sprint: true,
        ..Input::default()
    }
}

fn connect(server: &mut Server, player: u128) -> Client {
    let link = Link {
        capacity: 64 << 20,
        ..Link::default()
    };
    let (ours, theirs) = pair(&Clock::real(), link);
    server.connect(Box::new(theirs));
    Client::connect(
        Box::new(ours),
        PlayerId(player),
        Arc::new(Materials::all_solid()),
    )
}

/// How many chunks have entered, and how long the slowest update took.
fn listen(client: &mut Client) -> (usize, Duration) {
    let mut entered = 0;
    let mut slowest = Duration::ZERO;
    loop {
        let start = Instant::now();
        let applied = client.poll().unwrap();
        slowest = slowest.max(start.elapsed());
        let Some(applied) = applied else {
            return (entered, slowest);
        };
        entered += applied.entered.len();
    }
}

/// Changes voxels close to each other, a bit like digging or building.
fn dig(transaction: &mut Transaction, rng: &mut Rng, count: usize) -> Result<(), WriteError> {
    let mut pick = |size: u32| i64::from(rng.below(size));
    // Even the largest one stays inside the loaded world.
    let corner = [pick(500) - 250, pick(120) - 110, pick(500) - 250];
    let to = pick(3) as u32;
    for index in 0..count as i64 {
        let (x, y, z) = (index % 16, index / 256, index / 16 % 16);
        let pos = VoxelPos::new(corner[0] + x, corner[1] + y, corner[2] + z).unwrap();
        transaction.set(here(pos), material(to + index as u32 % 2))?;
    }
    Ok(())
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

fn transactions(server: &mut Server) {
    // Forgets the clients of the other measurements.
    server.tick();
    println!("transactions                        kept    taken back");
    let mut rng = Rng::new(Seed(2));
    for (count, repeats) in [(1, 20_000), (100, 2000), (1000, 300), (65_536, 10)] {
        let mut times = [Duration::ZERO; 2];
        for (time, fails) in times.iter_mut().zip([false, true]) {
            let start = Instant::now();
            for _ in 0..repeats {
                let done = server.transact(|transaction| {
                    dig(transaction, &mut rng, count)?;
                    if fails {
                        Err(Failure::from("on purpose"))
                    } else {
                        Ok(())
                    }
                });
                assert_eq!(done.is_err(), fails);
            }
            *time = start.elapsed() / repeats;
        }
        let [kept, back] = times.map(|time| time.as_secs_f64() * 1e6);
        println!("  {count:>6} voxels              {kept:>9.1} us {back:>9.1} us");
    }
}

fn full_view(server: &mut Server) {
    let mut client = connect(server, 1);
    client.look(RADIUS, HEIGHT);
    let (mut chunks, mut ticks) = (0, 0);
    let (mut slowest_tick, mut slowest_update) = (Duration::ZERO, Duration::ZERO);
    let start = Instant::now();
    while chunks < FULL_VIEW {
        let start = Instant::now();
        server.tick();
        slowest_tick = slowest_tick.max(start.elapsed());
        let (entered, slowest) = listen(&mut client);
        chunks += entered;
        slowest_update = slowest_update.max(slowest);
        ticks += 1;
        assert!(ticks < 10_000, "the view never fills up");
    }
    println!("full view of {chunks} chunks for one client");
    println!("  ticks until complete       {ticks:>9}");
    println!(
        "  all work together          {:>9.1} ms",
        ms(start.elapsed())
    );
    println!("  slowest tick               {:>9.2} ms", ms(slowest_tick));
    println!(
        "  slowest update to apply    {:>9.2} ms",
        ms(slowest_update)
    );
}

/// Returns the average and the slowest.
fn measure(repeats: u32, mut run: impl FnMut() -> Duration) -> (Duration, Duration) {
    let times: Vec<_> = (0..repeats).map(|_| run()).collect();
    let sum: Duration = times.iter().sum();
    (sum / repeats, *times.iter().max().unwrap())
}

fn eight_clients(server: &mut Server, name: &Name) -> Duration {
    let mut clients: Vec<_> = (2..10).map(|player| connect(server, player)).collect();
    (clients.iter_mut()).for_each(|client| client.look(RADIUS, HEIGHT));
    let mut missing = clients.len() * FULL_VIEW;
    while missing > 0 {
        server.tick();
        missing -= clients
            .iter_mut()
            .map(|client| listen(client).0)
            .sum::<usize>();
    }

    println!("ticks with 8 clients              average   slowest");
    let mut rng = Rng::new(Seed(3));
    let mut step = 0;
    let mut busy = Duration::ZERO;
    for (label, ticks_per_chunk, commands) in [
        ("nothing happens", None, 0),
        ("everyone walks", None, 0),
        ("and 4 commands each", None, 4),
        // About as fast as a falling player.
        ("and all moving at 32 m/s", Some(30), 4),
        ("and all in a new chunk", Some(1), 4),
    ] {
        let walks = label != "nothing happens";
        let (average, slowest) = measure(300, || {
            step += 1;
            for (index, client) in clients.iter_mut().enumerate() {
                if let Some(ticks) = ticks_per_chunk
                    && (step + index as i64 * 4) % ticks == 0
                {
                    let chunk = step / ticks % (2 * MARGIN) - MARGIN;
                    put(server, PlayerId(index as u128 + 2), chunk);
                }
                for part in 0..2 {
                    if walks {
                        client.step(walk(index, step as u32 * 2 + part));
                    }
                }
                for _ in 0..commands {
                    let seed = rng.next_u64().to_le_bytes();
                    client.command(name, None, seed.to_vec(), &[]).unwrap();
                }
            }
            let start = Instant::now();
            server.tick();
            let time = start.elapsed();
            for client in &mut clients {
                listen(client);
            }
            time
        });
        println!(
            "  {label:<28} {:>8.2} ms {:>6.2} ms",
            ms(average),
            ms(slowest)
        );
        if ticks_per_chunk == Some(30) {
            busy = average;
        }
    }
    busy
}

/// How long a client needs for one update if nothing is confirmed.
fn replay(server: &mut Server) -> Duration {
    let player = PlayerId(20);
    let mut client = connect(server, 20);
    client.look(2, 2);
    // Brings the player to the same place, and waits until the client knows everything.
    let settle = |server: &mut Server, client: &mut Client| {
        while server.world().players.get(player).is_none() {
            server.tick();
        }
        put(server, player, 0);
        for _ in 0..60 {
            server.tick();
            listen(client);
            client.step(Input::default());
        }
        while client.unconfirmed() > 0 {
            server.tick();
            listen(client);
        }
        assert!(client.player().unwrap().body().on_ground);
    };
    println!("one update for a client             average   slowest");
    let mut slowest_of_all = Duration::ZERO;
    let guess: Vec<_> = (0..MicroPos::COUNT)
        .map(|index| {
            let voxel = VoxelPos::new(16 + index as i64 % 2, 0, 16).unwrap();
            let micro = MicroPos::from_index(index).unwrap();
            Change::Micro(here(voxel), micro, material(index as u32 % 3))
        })
        .collect();
    for (label, steps, guess) in [
        ("nothing to repeat", 0, &[][..]),
        ("120 steps", MAX_AHEAD, &[][..]),
        ("and 4096 guessed microvoxels", MAX_AHEAD - 1, &guess[..]),
    ] {
        let (average, slowest) = measure(100, || {
            settle(server, &mut client);
            // The client hears about this only after its steps.
            server.tick();
            (0..steps).for_each(|step| _ = client.step(walk(0, step as u32)));
            if !guess.is_empty() {
                let name = "bench:nothing".parse().unwrap();
                let sent = client.command(&name, None, vec![], guess).unwrap();
                assert!(!sent.changes.is_empty(), "the guess is not shown");
                client.step(Input::default());
            }
            assert_eq!(client.unconfirmed(), steps + usize::from(!guess.is_empty()));
            let start = Instant::now();
            assert!(client.poll().unwrap().is_some());
            start.elapsed()
        });
        println!(
            "  {label:<30} {:>8.3} ms {:>6.3} ms",
            ms(average),
            ms(slowest)
        );
        slowest_of_all = slowest_of_all.max(average);
    }
    slowest_of_all
}

/// The same movement as on the server, but nothing else.
fn steps(server: &Server) {
    let grid = &server.world().grid;
    let mut player = Mover::new(SpaceId::DEFAULT, Body::new(place(0).pos), ABILITIES).unwrap();
    const STEPS: u32 = 100_000;
    let start = Instant::now();
    for step in 0..STEPS {
        // Turns around often enough to stay in the loaded world.
        player.step(grid, walk(step as usize / 200, step));
    }
    let time = start.elapsed() / STEPS;
    println!(
        "one step of a player         {:>9.2} us",
        time.as_secs_f64() * 1e6
    );
}

fn main() -> ExitCode {
    let spawn = |_| Mover::new(SpaceId::DEFAULT, Body::new(place(0).pos), ABILITIES).unwrap();
    let mut server = Server::new(world(), Settings::default(), spawn);
    let name: Name = "bench:dig".parse().unwrap();
    server.register(name.clone(), |transaction, _, seed| {
        let mut rng = Rng::new(Seed(u64::from_le_bytes(seed.try_into()?)));
        let count = 1 + rng.below(100) as usize;
        Ok(dig(transaction, &mut rng, count)?)
    });
    server.register("bench:nothing".parse().unwrap(), |_, _, _| Ok(()));
    full_view(&mut server);
    let busy = eight_clients(&mut server, &name);
    steps(&server);
    let replay = replay(&mut server);
    transactions(&mut server);
    if replay > REPLAY_LIMIT {
        println!("an update for a client takes longer than {REPLAY_LIMIT:?}");
        return ExitCode::FAILURE;
    }
    if busy > BUSY_TICK_LIMIT {
        println!("a busy tick takes longer than {BUSY_TICK_LIMIT:?}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
