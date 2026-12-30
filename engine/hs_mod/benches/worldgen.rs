//! Measures generators, and fails if one could take longer by calling the engine than by
//! calculating.
//!
//! Run with `cargo bench -p hs_mod`. Takes about a minute. Results are recorded in
//! `docs/project_status.md`.

use std::{path::Path, process::ExitCode, sync::Arc, time::Instant};

use hs_core::{pos::ChunkPos, rng::Seed};
use hs_mod::{
    Content, Source,
    worldgen::{Settings, Worldgen},
};

/// How much slower than calculating anything else may be, for the same number of instructions.
const MAX_SLOWER: f64 = 1.5;
const RUNS: usize = 5;

/// What the mod `measure` can do until it has used up everything.
const NAMES: [&str; 13] = [
    "get the area",
    "get voxels",
    "get near terrain",
    "set voxels",
    "set one material",
    "set a voxel",
    "set a voxel of one material",
    "set microvoxels",
    "set microvoxels of 20 materials",
    "set microvoxels of 256 materials",
    "get a large plan",
    "get a small plan",
    "need many plans",
];
/// The same, but when it starts.
const AT_THE_START: [&str; 2] = ["find a material", "get a property"];

fn content(source: &Source, what: &str) -> Arc<Content> {
    let mut source = source.clone();
    let old = "default = \"nothing\"";
    for text in (source.files.values_mut()).filter(|text| text.contains(old)) {
        *text = text.replace(old, &format!("default = {what:?}"));
        // The mod itself has 20. With 256, microvoxels are the most expensive.
        for number in 0..256 {
            text.push_str(&format!("[material.more_{number}]\ncolor = \"#000000\"\n"));
        }
    }
    Arc::new(Content::resolve(vec![source]).expect("nothing is wrong with this mod"))
}

/// The fewest milliseconds that it takes until everything is used up, for a chunk.
fn chunk(source: &Source, what: &str) -> f64 {
    let worldgen = Worldgen::load(&content(source, what), Seed(0), Settings::default());
    let worldgen = worldgen.unwrap_or_else(|why| panic!("{why}"));
    let times = (0..RUNS as i64).map(|x| {
        let at = ChunkPos::new(x * 10, 0, 0).expect("it is in the world");
        let start = Instant::now();
        let result = worldgen.chunk(at);
        let time = start.elapsed();
        let why = result.expect_err("it never ends").to_string();
        assert!(why.contains("instructions"), "{what}: {why}");
        time.as_secs_f64() * 1000.0
    });
    times.fold(f64::MAX, f64::min)
}

fn start(source: &Source, what: &str) -> f64 {
    let content = content(source, what);
    let start = Instant::now();
    let result = Worldgen::load(&content, Seed(0), Settings::default());
    let time = start.elapsed();
    let why = result.expect_err("it never ends").to_string();
    // Worlds keep all questions and answers, so those have a limit of their own.
    let is_used_up = ["instructions", "about the mods"].map(|limit| why.contains(limit));
    assert!(is_used_up.contains(&true), "{what}: {why}");
    time.as_secs_f64() * 1000.0
}

fn main() -> ExitCode {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/tests/mods");
    xtask::build_mods(&folder).expect("the mods can be built");
    let mods = hs_mod::read(&[folder]).expect("nothing is wrong with these mods");
    let is_wanted = |source: &Source| source.folder.ends_with("/measure");
    let source = mods.into_iter().find(is_wanted).expect("it is there");

    let mut failed = false;
    let mut report = |name: &str, time: f64, limit: f64| {
        let is_fine = time <= limit;
        failed |= !is_fine;
        let mark = if is_fine { "" } else { "  TOO SLOW" };
        println!("{name:<34} {time:>9.1} ms (limit {limit:.0}){mark}");
    };
    println!("everything that a function may use up for one chunk, spent on one thing:");
    let calculating = chunk(&source, "calculate");
    let limit = calculating * MAX_SLOWER;
    report("calculate", calculating, limit);
    for name in NAMES {
        report(name, chunk(&source, name), limit);
    }

    println!("\nthe same at the start:");
    // As much as for a plan, which is many times more than for a chunk.
    let limits = Settings::default().limits;
    let limit = limit * limits.plan as f64 / limits.chunk as f64;
    for name in AT_THE_START {
        report(name, start(&source, name), limit);
    }
    match failed {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    }
}
