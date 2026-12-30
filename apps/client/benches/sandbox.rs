//! Measures the code of the sandbox mod as the server runs it: how long it takes to load, and the
//! rough hole that players make. Fails if the hole takes too long.
//!
//! Run with `cargo bench -p client --bench sandbox`. Takes a few seconds. Results are recorded in
//! `docs/project_status.md`.

use std::{
    error::Error,
    path::Path,
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use client::{
    reload::Loaded,
    tools::RADIUS,
    world::{Opened, Start},
};
use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace, MicroPos, SpaceId, VoxelPos},
};
use hs_server::{Caller, Settings, World};
use hs_sim::movement::Target;
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
};

const HOLES: usize = 200;
const LIMIT: Duration = Duration::from_millis(10);

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&folder)?;
    let start = Instant::now();
    let Loaded {
        content, mut mods, ..
    } = Opened::new(&Start {
        mods: vec![folder],
        ..Start::default()
    })?
    .loaded;
    println!("loading all mods: {:.0} ms", ms(start.elapsed()));
    let mut world = World::new(Grid::new(Rules {
        max_refined: DEFAULT_MAX_REFINED,
        materials: Arc::new(content.materials()),
    }));
    // So that all reactions come at once.
    let settings = Settings {
        mod_time: Duration::MAX,
        ..Settings::default()
    };
    let stone = content.find("sandbox:stone").ok_or("there is no stone")?;
    let at = InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(0, 0, 0)?,
    };
    let caller = Caller {
        player: PlayerId(1),
        target: Some(Target {
            at: InSpace {
                space: at.space,
                pos: VoxelPos::new(16, 16, 16)?,
            },
            micro: MicroPos::new(8, 8, 8),
        }),
    };
    let blast = "sandbox:blast".parse()?;

    let (mut holes, mut reactions, mut voxels) = (vec![], vec![], 0);
    for _ in 0..HOLES {
        world.grid.insert(at, Chunk::uniform(stone));
        let content = RADIUS.to_le_bytes();
        let start = Instant::now();
        let result = mods.command(&mut world, &settings, &blast, &caller, &content);
        holes.push(start.elapsed());
        let changes = result.expect("the mod has this command")?;
        voxels = changes
            .chunks
            .iter()
            .map(|change| change.voxels.len())
            .sum();

        mods.note(&changes.chunks);
        mods.begin_telling();
        let start = Instant::now();
        while mods.tell(&mut world, &settings).is_some() {}
        reactions.push(start.elapsed());
    }
    println!("a hole of {RADIUS} m, which changes {voxels} voxels:");
    let mut fine = true;
    for (what, times) in [("blasting it", &mut holes), ("reactions", &mut reactions)] {
        times.sort();
        let (middle, slow) = (times[HOLES / 2], times[HOLES * 99 / 100]);
        println!("{what:<12} {:5.2} ms (99 %: {:5.2})", ms(middle), ms(slow));
        fine &= middle < LIMIT;
    }
    Ok(match fine {
        true => ExitCode::SUCCESS,
        false => {
            eprintln!("FAILED: this took longer than {LIMIT:?}");
            ExitCode::FAILURE
        }
    })
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}
