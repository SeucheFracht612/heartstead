//! World generation has to be identical on every machine. This is what holds the engine to it.

use std::{path::Path, sync::Arc, thread};

use heartstead::{prelude::Seed, worldgen::testing::World};
use hs_mod::{
    Content,
    worldgen::{Settings, Worldgen},
};
use sandbox_world::Sandbox;
use world_tool::check::{Extent, check, hash};

const SEED: u64 = 10;
/// What the sandbox makes with this seed. Whoever changes its generator, or what the SDK gives to
/// it, has to change this, too. If it is different without such a change, or only on one system,
/// something is wrong.
const HASH: u64 = 0x3433_366b_1743_4d57;

#[test]
fn the_sandbox_is_the_same_everywhere_and_in_every_way() {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&mods).unwrap();
    let extent = Extent {
        places: 16,
        threads: thread::available_parallelism().unwrap().get(),
    };
    let content = Arc::new(Content::load(std::slice::from_ref(&mods)).unwrap());
    let findings = check(&content, Seed(SEED), Settings::default(), extent).unwrap();
    assert!(findings.is_good(), "{findings}");
    assert_eq!(findings.chunks, 702);
    for usage in &findings.usage {
        let is_normal = usage.most > 0 && usage.most < usage.limit / 2;
        assert!(is_normal && usage.calls > 0, "{usage:?}");
    }

    // From what a world keeps, without the mods.
    let settings = Settings::default();
    let kept = Worldgen::load(&content, Seed(SEED), settings);
    let kept = Worldgen::from_stored(kept.unwrap().stored(), Seed(SEED), settings);
    let kept = hash(&kept.unwrap(), Seed(SEED), extent);
    assert_eq!(kept, findings.hash, "a world cannot keep its land");

    // Without a sandbox around it, and compiled by somebody else.
    let native = World::<Sandbox>::with(mods, "sandbox", SEED);
    let native = hash(native.worldgen(), Seed(SEED), extent);
    assert_eq!(native, findings.hash, "native code makes another world");
    assert_eq!(native, HASH, "this is {native:#018x}");
}
