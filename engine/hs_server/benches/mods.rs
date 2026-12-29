//! Measures the code of mods, and fails if a mod could take longer by calling the engine than by
//! calculating.
//!
//! Run with `cargo bench -p hs_server`. Takes a few seconds. Results are recorded in
//! `docs/project_status.md`.

use std::{
    path::Path,
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace, SpaceId},
};
use hs_mod::{Content, sandbox::Limits};
use hs_server::{Caller, Mods, Settings, World};
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
};

/// What a call that does nothing may take.
const CALL_LIMIT_NS: f64 = 1000.0;
/// How much slower than calculating anything else may be, for the same number of instructions.
const MAX_SLOWER: f64 = 1.5;
const INSTRUCTIONS: u64 = 500_000_000;

/// The commands of the mod `measure`.
const NAMES: [&str; 13] = [
    "calculate",
    "time",
    "cell",
    "set",
    "micro",
    "set_micro",
    // In this order, so that there is something to get.
    "set_brick",
    "brick",
    "players",
    "get",
    "put",
    "put_60_000_bytes",
    "get_60_000_bytes",
];

struct Game {
    world: World,
    mods: Mods,
    settings: Settings,
}

impl Game {
    fn new() -> Self {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/tests/mods");
        xtask::build_mods(&folder).unwrap();
        let mut sources = hs_mod::read(&[folder]).unwrap();
        sources.retain(|source| source.folder.ends_with("/measure"));
        let content = Arc::new(Content::resolve(sources).unwrap());
        let limits = Limits {
            instructions: INSTRUCTIONS,
            ..Limits::default()
        };
        let mods = Mods::load(content.clone(), limits).unwrap_or_else(|why| panic!("{why}"));
        let mut world = World::new(Grid::new(Rules {
            materials: Arc::new(content.materials()),
            max_refined: DEFAULT_MAX_REFINED,
        }));
        let origin = InSpace {
            space: SpaceId::DEFAULT,
            pos: ChunkPos::new(0, 0, 0).unwrap(),
        };
        world.grid.insert(origin, Chunk::uniform(MaterialId::AIR));
        world.memory.use_content(&content);
        let settings = Settings {
            mod_time: Duration::MAX,
            max_failures: u32::MAX,
            max_edits: usize::MAX,
            ..Settings::default()
        };
        Self {
            world,
            mods,
            settings,
        }
    }

    /// How long this takes in nanoseconds, and whether it came to its end.
    fn run(&mut self, name: &str, count: u32) -> (f64, bool) {
        let name = format!("measure:{name}").parse().unwrap();
        let caller = Caller {
            player: PlayerId(1),
            target: None,
        };
        let content = count.to_le_bytes();
        let start = Instant::now();
        let (world, settings) = (&mut self.world, &self.settings);
        let result = self.mods.command(world, settings, &name, &caller, &content);
        let time = start.elapsed().as_nanos() as f64;
        (time, result.expect("there is such a command").is_ok())
    }
}

/// Milliseconds that a mod can keep the server busy if it uses up everything in one call, and how
/// long one round takes on average, in nanoseconds.
fn whole(game: &mut Game, name: &str) -> (f64, f64) {
    // How many rounds are possible, up to a hundredth.
    let mut fits = 1;
    while game.run(name, fits * 2).1 {
        fits *= 2;
    }
    let mut step = fits / 2;
    while step > fits / 100 {
        if game.run(name, fits + step).1 {
            fits += step;
        }
        step /= 2;
    }
    let time = (0..5).map(|_| game.run(name, fits).0);
    let time = time.fold(f64::MAX, f64::min);
    (time / 1e6, time / f64::from(fits))
}

fn main() -> ExitCode {
    let mut game = Game::new();
    let mut failed = false;
    let mut report = |name: &str, value: f64, unit: &str, limit: f64| {
        let is_fine = value <= limit;
        failed |= !is_fine;
        let mark = if is_fine { "" } else { "  TOO SLOW" };
        println!("{name:<30} {value:>9.1} {unit} (limit {limit:.0}){mark}");
    };

    let count = 50_000;
    let empty = (0..count).map(|_| game.run("nothing", 0).0).sum::<f64>() / f64::from(count);
    report("a call that does nothing", empty, "ns", CALL_LIMIT_NS);

    println!("\neverything that one call may use up, spent on one thing:");
    let (limit, _) = whole(&mut game, "calculate");
    let limit = limit * MAX_SLOWER;
    for name in NAMES {
        let (time, round) = whole(&mut game, name);
        report(&format!("{name}, {round:.0} ns each"), time, "ms", limit);
    }
    match failed {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    }
}
