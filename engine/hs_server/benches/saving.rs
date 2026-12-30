//! Measures how much longer ticks take while the world is saved, and fails if somebody could
//! notice it.
//!
//! Run with `cargo bench -p hs_server --bench saving`. Takes about a minute. Results are recorded
//! in `docs/project_status.md`.

use std::{
    collections::BTreeSet,
    path::Path,
    process::ExitCode,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use hs_core::{
    jobs::JobPool,
    pos::{ChunkPos, InSpace, LocalPos, SpaceId},
    rng::{Rng, Seed},
};
use hs_mod::{
    Content,
    worldgen::{self, Worldgen},
};
use hs_server::{About, Save, Server, Settings, generator};
use hs_world::{grid::DEFAULT_MAX_REFINED, material::MaterialId};

/// How much later a tick may be finished because of a save.
const LIMIT: Duration = Duration::from_millis(1);
/// As many chunks as a player sees.
const LOADED: [i64; 3] = [12, 8, 12];
const TICK: Duration = Duration::from_micros(33_333);
const TICKS: usize = 180;

/// How long ticks take if so many chunks change in each of them, and what the last save wrote.
fn ticks(content: &Arc<Content>, changes: usize, save_time: Duration) -> (Vec<Duration>, String) {
    let settings = Settings {
        save_time,
        ..Settings::default()
    };
    let seed = Seed(0);
    let worldgen = Worldgen::load(content, seed, worldgen::Settings::default()).unwrap();
    let mut save = Save::temporary().unwrap();
    save.create(About {
        seed,
        max_refined: DEFAULT_MAX_REFINED,
        save_all: false,
    });
    save.set_land(worldgen.stored()).unwrap();
    let abilities = content.player().unwrap();
    let world = save.world(content, &abilities).unwrap();
    let mut server = Server::new(world, settings, abilities, |_, _, _| None);
    let threads = thread::available_parallelism().unwrap().get();
    let pool = JobPool::new(threads, 4096).unwrap();
    server.load_with(&pool, save, generator(worldgen));
    let along = |reach: i64| -reach..=reach;
    let [x, y, z] = LOADED.map(along);
    let all = y.flat_map(|y| {
        let z = z.clone();
        let x = x.clone();
        z.flat_map(move |z| x.clone().map(move |x| (x, y, z)))
    });
    let all = all.map(|(x, y, z)| InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(x, y, z).unwrap(),
    });
    let all: Vec<_> = all.collect();
    server.keep_loaded(all.iter().copied().collect::<BTreeSet<_>>());
    while server.world().grid.positions().count() < all.len() {
        server.tick();
        thread::sleep(Duration::from_millis(1));
    }

    let mut rng = Rng::new(Seed(1));
    let mut times = vec![];
    for _ in 0..TICKS {
        for _ in 0..changes {
            let at = all[rng.below(all.len() as u32) as usize];
            let place = LocalPos::from_index(rng.below(LocalPos::COUNT as u32) as usize).unwrap();
            let at = InSpace {
                space: at.space,
                pos: at.pos.voxel(place),
            };
            let material = MaterialId(rng.below(2) as u16);
            let done = server.transact(|transaction| transaction.set(at, material));
            assert!(done.is_ok());
        }
        let start = Instant::now();
        server.tick();
        times.push(start.elapsed());
        thread::sleep(TICK.saturating_sub(start.elapsed()));
    }
    let last = server.storage().unwrap().last();
    let last = last.map_or("nothing".to_owned(), |(_, saved)| {
        let (records, mib) = (saved.records, saved.bytes as f64 / f64::from(1 << 20));
        format!("{records} records with {mib:.1} MiB in {:.1?}", saved.time)
    });
    times.sort();
    (times, last)
}

fn main() -> ExitCode {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&mods).unwrap();
    let content = Arc::new(Content::load(&[mods]).unwrap());
    let mut failed = false;
    let ms = |time: Duration| time.as_secs_f64() * 1e3;
    println!("time of one tick, in ms                never saved    always saving    longer");
    for changes in [10, 100, 1000] {
        let never = ticks(&content, changes, Duration::from_secs(3600)).0;
        // The next one begins as soon as the last one is finished.
        let (always, last) = ticks(&content, changes, Duration::ZERO);
        for (what, share) in [("half", 0.5), ("99%", 0.99), ("all", 1.0)] {
            let [never, always] = [&never, &always].map(|times| {
                let place = (times.len() as f64 * share) as usize;
                times[place.min(times.len() - 1)]
            });
            let longer = always.saturating_sub(never);
            let is_fine = longer <= LIMIT;
            failed |= !is_fine;
            println!(
                "{changes:>4} changed chunks, {what:<4} of them {:>12.3} {:>16.3} {:>9.3}{}",
                ms(never),
                ms(always),
                ms(longer),
                if is_fine { "" } else { "  TOO SLOW" }
            );
        }
        println!("     the last save: {last}");
    }
    match failed {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    }
}
