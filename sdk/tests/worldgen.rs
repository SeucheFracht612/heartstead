//! A generator has to do the same in its own tests and in the game, and whatever is wrong with
//! one has to be explained. The mod `lands` makes another random land for every seed, and does
//! something wrong if its data says so.

use std::{
    marker::PhantomData,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use heartstead::{
    prelude::Seed,
    worldgen::testing::{Native, World},
};
use hs_core::{
    pos::{ChunkPos, LocalPos, WORLD_LIMIT},
    rng::Rng,
};
use hs_mod::{
    Content, Module, Source,
    worldgen::{Asked, Code, Limits, Settings, Solids, StoredWorldgen, Worldgen},
};
use lands::Lands;

/// Small enough that nothing takes long.
const SMALL: Settings = Settings {
    limits: Limits {
        chunk: 100_000_000,
        plan: 100_000_000,
        plan_bytes: 1 << 20,
        memory: 16 << 20,
    },
    kept_bytes: 1 << 20,
    max_refined: 100,
    reuse: true,
    same_nan: false,
};

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mods")
}

/// The mod `lands`, ready to run.
static SOURCE: LazyLock<Source> = LazyLock::new(|| {
    xtask::build_mods(&folder()).unwrap();
    let mods = hs_mod::read(&[folder()]).unwrap();
    let is_lands = |source: &Source| source.folder.ends_with("/lands");
    let source = mods.into_iter().find(is_lands).unwrap();
    assert!(matches!(source.world, Module::Built(_)));
    source
});

/// The mod, which does this wrong.
fn content(trouble: &str) -> Arc<Content> {
    let mut source = Source {
        folder: "mods/lands".into(),
        ..SOURCE.clone()
    };
    let old = "default = \"nothing\"";
    let mut changed = 0;
    for text in source.files.values_mut() {
        changed += text.matches(old).count();
        *text = text.replace(old, &format!("default = {trouble:?}"));
    }
    assert_eq!(changed, 1, "there is one place for that");
    Arc::new(Content::resolve(vec![source]).unwrap())
}

/// The generator in a sandbox.
fn load(trouble: &str, seed: u64, settings: Settings) -> Result<Worldgen, String> {
    let loaded = Worldgen::load(&content(trouble), Seed(seed), settings);
    loaded.map_err(|problems| problems.to_string())
}

/// The same generator without one.
fn native(seed: u64) -> World<Lands> {
    World::with(folder(), "lands", seed)
}

/// Chunks where something can go wrong: close to the ground, and sometimes at the edge.
fn somewhere(rng: &mut Rng) -> ChunkPos {
    let edge = WORLD_LIMIT / 32;
    let mut along = |far: i64| {
        let near = i64::from(rng.below(2 * far as u32)) - far;
        match rng.below(8) {
            0 => edge - 1 - near.abs(),
            1 => near.abs() - edge,
            _ => near,
        }
    };
    let (x, z) = (along(50), along(50));
    ChunkPos::new(x, i64::from(rng.below(4)) - 2, z).unwrap()
}

/// Runs this for many seeds, on a few threads, or it would take long.
fn for_seeds(count: u64, check: impl Fn(u64, &mut Rng) + Sync) {
    const WORKERS: u64 = 4;
    thread::scope(|scope| {
        for worker in 0..WORKERS {
            let check = &check;
            scope.spawn(move || {
                for seed in (worker..count).step_by(WORKERS as usize) {
                    check(seed, &mut Seed(seed).at(1, 2, 3));
                }
            });
        }
    });
}

#[test]
fn a_generator_does_the_same_natively_and_in_a_sandbox() {
    let (mixed, refined) = (AtomicUsize::new(0), AtomicUsize::new(0));
    for_seeds(16, |seed, rng| {
        let code: Box<dyn Code> = Box::new(Native::<Lands>(PhantomData));
        let codes = [(0, code)];
        let content = content("nothing");
        let native = Worldgen::new(&content, Seed(seed), Settings::default(), codes).unwrap();
        let settings = Settings {
            reuse: rng.below(2) == 0,
            same_nan: rng.below(2) == 0,
            ..Settings::default()
        };
        let sandboxed = Worldgen::load(&content, Seed(seed), settings).unwrap();
        assert_eq!(native.beginning(), sandboxed.beginning());
        let place = somewhere(rng);
        for n in 0..6 {
            // Most of them close to each other, which is much faster.
            let at = match n {
                0..5 => place.offset(n % 2, n / 4, n / 2 % 2),
                _ => None,
            };
            let at = at.unwrap_or_else(|| somewhere(rng));
            let chunk = native.chunk(at).unwrap();
            assert_eq!(chunk, sandboxed.chunk(at).unwrap(), "seed {seed}, {at:?}");
            let is_mixed = usize::from(chunk.uniform_solid().is_none());
            mixed.fetch_add(is_mixed, Ordering::Relaxed);
            refined.fetch_add(chunk.refined().count(), Ordering::Relaxed);
        }
        let step = 1 << rng.below(9);
        let low = somewhere(rng).origin();
        let low = [low.x(), low.y(), low.z()].map(|n| n.div_euclid(step) * step);
        assert_eq!(
            native.samples(low, step),
            sandboxed.samples(low, step),
            "seed {seed}, every {step} m from {low:?}"
        );
    });
    let (mixed, refined) = (mixed.into_inner(), refined.into_inner());
    assert!(mixed > 40 && refined > 100, "{mixed} and {refined}");
}

/// A world keeps its generators, so that it needs nothing of the mods to make its land.
#[test]
fn a_stored_generator_makes_the_same_land() {
    for_seeds(16, |seed, rng| {
        let first = load("nothing", seed, SMALL).unwrap();
        let stored = first.stored();
        let again = Worldgen::from_stored(stored.clone(), Seed(seed), SMALL).unwrap();
        assert!(again.makes_same_as(&first));
        // A message would contain all of the code.
        assert!(again.stored() == stored, "it is not the same any more");
        assert_eq!(again.beginning(), first.beginning());
        for _ in 0..4 {
            let at = somewhere(rng);
            assert_eq!(again.chunk(at).unwrap(), first.chunk(at).unwrap());
        }
    });
}

#[test]
fn a_stored_generator_that_does_not_work_any_more_is_explained() {
    let stored = load("nothing", 1, SMALL).unwrap().stored();
    let load = |change: &dyn Fn(&mut StoredWorldgen)| {
        let mut stored = stored.clone();
        change(&mut stored);
        let loaded = Worldgen::from_stored(stored, Seed(1), SMALL);
        loaded.map_err(|problems| problems.to_string())
    };
    let who = "`lands` as this world keeps it: ";
    let why = load(&|stored| stored.generators[0].code = [1, 2, 3].into());
    let why = why.map(drop).unwrap_err();
    assert!(why.starts_with(who), "{why}");
    let same = format!("{who}it is not the same each time it starts");
    // One question less than it asks, one more, and another one.
    let changes: [fn(&mut Vec<Asked>); 3] = [
        |asked| drop(asked.pop()),
        |asked| asked.push(asked[0].clone()),
        |asked| asked.swap(1, 2),
    ];
    for change in changes {
        let why = load(&|stored| {
            let mut asked = stored.generators[0].asked.to_vec();
            change(&mut asked);
            stored.generators[0].asked = asked.into();
        });
        assert_eq!(why.map(drop).unwrap_err(), same);
    }
    let why = load(&|stored| stored.generators.clear());
    let expected = "all mods: nobody makes any terrain, so there is no world";
    assert_eq!(why.map(drop).unwrap_err(), expected);

    // Materials that came later do not exist for it, even if there are some with these numbers.
    let fewer = load(&|stored| stored.materials = 2).unwrap();
    let why = fewer
        .terrain(ChunkPos::new(0, -30, 0).unwrap())
        .unwrap_err();
    let expected = format!("{who}`Lands::ground`: it uses a material that does not exist");
    assert!(why.what.starts_with(&expected), "{}", why.what);
}

#[test]
fn nothing_ends_where_a_chunk_ends() {
    for_seeds(40, |seed, rng| {
        let world = native(seed);
        for _ in 0..4 {
            let low = somewhere(rng).origin();
            // The whole piece has to be inside.
            let near = [low.x(), low.y(), low.z()].map(|n| n.min(WORLD_LIMIT - 64));
            world.check_seams(near.map(|n| n.max(16 - WORLD_LIMIT)));
        }
    });
}

/// Seen from far away, terrain only has fewer voxels, and no others.
#[test]
fn coarse_terrain_fits_the_fine_one() {
    for_seeds(40, |seed, rng| {
        let world = native(seed);
        let step = 2 << rng.below(3);
        let at = somewhere(rng);
        let origin = at.origin();
        let low = [origin.x(), origin.y(), origin.z()];
        // Enough to fill at least one chunk of the fine terrain.
        let coarse = world.worldgen().samples(low, step).unwrap();
        let fine = world.worldgen().terrain(at).unwrap();
        for index in 0..32 * 32 * 32 {
            let place = [index % 32, index / 32 / 32, index / 32 % 32];
            let far = place.map(|n| n * step);
            if far.iter().any(|n| *n >= 32) {
                continue;
            }
            let [x, y, z] = far.map(|n| n as u8);
            let local = LocalPos::new(x, y, z).unwrap();
            let expected = fine.cell(local).solid.material();
            let sample = match &coarse {
                Solids::Uniform(material) => *material,
                Solids::Cells(cells) => cells[index as usize],
            };
            assert_eq!(sample, expected, "seed {seed}, every {step} m, {place:?}");
        }
    });
}

/// Where in the code something happened, without the line.
const LANDS: &str = "sdk/tests/mods/lands/world/src/";

#[test]
fn mistakes_at_the_start_are_explained() {
    let too_long = "it needs more than 100000000 instructions";
    let cases = [
        ("refuse", "I would rather not"),
        ("panic", "I cannot do this"),
        ("loop", too_long),
        ("unknown", "`lands:sand`"),
        ("other mod", "`other` is not one of the mods in `needs`"),
        (
            "other property",
            "`other` is not one of the mods in `needs`",
        ),
        (
            "look",
            "`start` cannot look at the world, because it is not made yet",
        ),
        (
            "small plan",
            "are 31 m large, but only 32 to 1048576 m are possible",
        ),
        ("far", "looks 33 m around, but features can only look 32 m"),
        ("short noise", "a period of 1 m is too short for noise"),
        ("many", "it has more than 64 functions for terrain"),
    ];
    for (trouble, expected) in cases {
        let why = load(&format!("start: {trouble}"), 1, SMALL).map(drop);
        let why = why.unwrap_err();
        assert!(why.starts_with("mods/lands/world: "), "{why}");
        assert!(why.contains(expected), "{trouble}: {why}");
        assert!(!why.contains("sdk/src"), "{trouble}: {why}");
        assert_clean(&why);
    }
}

#[test]
fn files_that_are_no_generator_are_explained() {
    let load = |world: Module| {
        let source = Source {
            folder: "mods/lands".into(),
            world,
            ..SOURCE.clone()
        };
        let content = Arc::new(Content::resolve(vec![source]).unwrap());
        let loaded = Worldgen::load(&content, Seed(1), SMALL);
        loaded.map(drop).map_err(|problems| problems.to_string())
    };
    let why = load(Module::NotBuilt).unwrap_err();
    let expected = "mods/lands/world: it is not built; `cargo xtask play` builds";
    assert!(why.starts_with(expected), "{why}");
    let why = load(Module::Built([1, 2, 3].into())).unwrap_err();
    assert!(why.starts_with("mods/lands/world.wasm: "), "{why}");
    // Game code has another interface.
    let mods = hs_mod::read(&[folder()]).unwrap();
    let is_actions = |source: &&Source| source.folder.ends_with("/actions");
    let actions = mods.iter().find(is_actions).unwrap();
    let why = load(actions.code.clone()).unwrap_err();
    assert!(why.starts_with("mods/lands/world.wasm: "), "{why}");
    assert!(why.contains("`heartstead:server/types@"), "{why}");
    let why = load(Module::None).unwrap_err();
    let expected = "all mods: nobody makes any terrain, so there is no world";
    assert_eq!(why, expected);
}

#[test]
fn mistakes_in_a_call_are_explained() {
    let too_long = "it needs more than 100000000 instructions";
    let ground = "mods/lands/world: `Lands::ground`: ";
    let region = "mods/lands/world: `Lands::region`: ";
    let trees = "mods/lands/world: `Lands::trees`: ";
    let refuse = "I would rather not";
    let too_much = "it needs more than 16 MiB of memory";
    let no_material = "it uses a material that does not exist";
    let not_there = "this voxel is not in the area";
    let only_at_start = "only `start` can ask for what the mods define";
    let cases = [
        ("plan: refuse", region, refuse),
        ("plan: loop", region, too_long),
        ("plan: panic", region, "nothing fits here"),
        (
            "plan: large",
            region,
            "one cell of a plan can only have 1024 KiB, not 1025",
        ),
        (
            "plan: huge",
            region,
            "it hands over more than 2048 KiB at once",
        ),
        ("terrain: refuse", ground, refuse),
        ("terrain: loop", ground, too_long),
        ("terrain: wait", ground, too_long),
        ("terrain: panic", ground, "index out of bounds"),
        ("terrain: abort", ground, "`unreachable`"),
        (
            "terrain: recurse",
            ground,
            "functions call each other without end",
        ),
        ("terrain: hog", ground, too_much),
        (
            "terrain: bricks",
            ground,
            "it makes more than 100 voxels with microvoxels in one chunk",
        ),
        ("terrain: outside", ground, "this place is not in the area"),
        (
            "terrain: column outside",
            ground,
            "this place is not in the area",
        ),
        ("terrain: every third", ground, "not for every 3 m"),
        (
            "terrain: raw short",
            ground,
            "it does not have exactly 32768 voxels",
        ),
        ("terrain: raw unknown", ground, no_material),
        ("terrain: raw one-unknown", ground, no_material),
        ("terrain: raw outside", ground, not_there),
        ("terrain: raw cell-unknown", ground, no_material),
        (
            "terrain: raw brick",
            ground,
            "a voxel has exactly 4096 microvoxels",
        ),
        ("terrain: raw brick-outside", ground, not_there),
        ("terrain: raw brick-unknown", ground, no_material),
        ("terrain: raw parent-unknown", ground, no_material),
        (
            "terrain: raw near",
            ground,
            "only features can look at the terrain around them",
        ),
        (
            "terrain: raw no-plan",
            ground,
            "a plan can only read those that were declared before it",
        ),
        (
            "terrain: raw far-plan",
            ground,
            "the plan `Lands::region` is not there far outside the world",
        ),
        (
            "terrain: raw many-plans",
            ground,
            "one call can read at most 256 cells of plans",
        ),
        ("terrain: raw material", ground, only_at_start),
        ("terrain: raw mod", ground, only_at_start),
        ("terrain: raw property", ground, only_at_start),
        ("features: refuse", trees, refuse),
        (
            "features: scatter",
            trees,
            "it is not possible to scatter something every 0 m",
        ),
        (
            "features: far",
            trees,
            "m that it has announced with `looks`",
        ),
        (
            "features: raw nearby",
            trees,
            "it looks further than it has announced",
        ),
    ];
    let at = ChunkPos::new(3, 0, -2).unwrap();
    for (trouble, function, expected) in cases {
        let worldgen = load(trouble, 1, SMALL).unwrap();
        // Its neighbours need the terrain, too, and one of them comes first.
        let failure = match trouble.starts_with("features") {
            true => worldgen.chunk(at).unwrap_err(),
            false => worldgen.terrain(at).unwrap_err(),
        };
        let (what, place) = (&failure.what, &failure.place);
        assert!(what.starts_with(function), "{trouble}: {what}");
        assert!(what.contains(expected), "{trouble}: {what}");
        assert_clean(what);
        // Whatever a mod asks wrongly, it is told where in its own code.
        assert!(!what.contains("sdk/src"), "{trouble}: {what}");
        if ["terrain: loop", "terrain: recurse", "terrain: abort"].contains(&trouble) {
            assert!(what.contains(LANDS), "{trouble}: {what}");
        }
        match trouble.starts_with("plan") {
            true => assert!(place.starts_with("the cell "), "{place}"),
            false => assert_eq!(&place[..], "the chunk at 96, 0, -64"),
        }
        assert_eq!(&worldgen.chunk(at).unwrap_err().what, what);
    }
    for (trouble, expected) in [
        ("beginning: refuse", refuse),
        ("beginning: far", "outside the world"),
    ] {
        let worldgen = load(trouble, 1, SMALL).unwrap();
        let failure = worldgen.beginning().unwrap_err().to_string();
        let start = "mods/lands/world: `Lands::beginning`: ";
        assert!(failure.starts_with(start), "{failure}");
        assert!(failure.contains(expected), "{failure}");
        worldgen.chunk(at).unwrap();
    }
}

/// Messages are about the mod, and not about where it was built.
fn assert_clean(why: &str) {
    assert!(!why.contains('\\') && !why.contains(":/"), "{why}");
    if let Some((_, place)) = why.split_once(", in ") {
        assert!(place.contains(LANDS), "{why}");
    }
}

/// What counts is what a copy with an empty memory does. Otherwise, it would depend on what was
/// made before.
#[test]
fn whatever_only_a_used_copy_does_wrong_does_not_matter() {
    let good = load("nothing", 5, SMALL).unwrap();
    for trouble in ["terrain: leak", "terrain: forgetful"] {
        let worldgen = load(trouble, 5, SMALL).unwrap();
        for x in 0..12 {
            let at = ChunkPos::new(x, 0, 0).unwrap();
            assert_eq!(worldgen.chunk(at), good.chunk(at), "{trouble}");
        }
    }
}
