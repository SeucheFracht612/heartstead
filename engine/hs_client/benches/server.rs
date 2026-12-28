//! Measures a server together with its clients, and fails if a busy tick takes too long.
//!
//! Run with `cargo bench -p hs_client`. Takes a few seconds. Results are recorded in
//! `docs/project_status.md`.

use std::{
    process::ExitCode,
    time::{Duration, Instant},
};

use hs_client::Client;
use hs_core::{
    id::{Name, PlayerId},
    pos::{ChunkPos, InSpace, LocalPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_net::{
    clock::Clock,
    memory::{Link, pair},
    message::View,
};
use hs_server::{Failure, Server, Settings, Transaction, World, WriteError};
use hs_world::{chunk::Chunk, material::MaterialId};

/// With 8 clients, half of what a tick has. The rest is for physics, creatures, and mods.
const BUSY_TICK_LIMIT: Duration = Duration::from_millis(16);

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
    let mut world = World::default();
    let radius = i64::from(RADIUS) + MARGIN;
    let height = i64::from(HEIGHT);
    for x in -radius..=radius {
        for y in -height..=height {
            for z in -radius..=radius {
                let pos = ChunkPos::new(x, y, z).unwrap();
                world.grid.insert(here(pos), terrain(pos));
            }
        }
    }
    world
}

fn view(x: i64) -> View {
    View {
        center: here(ChunkPos::new(x, 0, 0).unwrap()),
        radius: RADIUS,
        height: HEIGHT,
    }
}

fn connect(server: &mut Server, player: u128) -> Client {
    let link = Link {
        capacity: 64 << 20,
        ..Link::default()
    };
    let (ours, theirs) = pair(&Clock::real(), link);
    server.connect(Box::new(theirs));
    Client::connect(Box::new(ours), PlayerId(player))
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
    client.look(view(0));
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
    clients.iter_mut().for_each(|client| client.look(view(0)));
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
        ("4 commands each", None, 4),
        // About as fast as a falling player.
        ("and all moving at 32 m/s", Some(30), 4),
        ("and all in a new chunk", Some(1), 4),
    ] {
        let (average, slowest) = measure(300, || {
            step += 1;
            for (index, client) in clients.iter_mut().enumerate() {
                if let Some(ticks) = ticks_per_chunk
                    && (step + index as i64 * 4) % ticks == 0
                {
                    client.look(view(step / ticks % (2 * MARGIN) - MARGIN));
                }
                for _ in 0..commands {
                    let seed = rng.next_u64().to_le_bytes();
                    client.command(name, seed.to_vec()).unwrap();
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

fn main() -> ExitCode {
    let mut server = Server::new(world(), Settings::default());
    let name: Name = "bench:dig".parse().unwrap();
    server.register(name.clone(), |transaction, _, seed| {
        let mut rng = Rng::new(Seed(u64::from_le_bytes(seed.try_into()?)));
        let count = 1 + rng.below(100) as usize;
        Ok(dig(transaction, &mut rng, count)?)
    });
    full_view(&mut server);
    let busy = eight_clients(&mut server, &name);
    transactions(&mut server);
    if busy > BUSY_TICK_LIMIT {
        println!("a busy tick takes longer than {BUSY_TICK_LIMIT:?}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
