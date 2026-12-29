//! Runs the mod `trouble`, which does everything wrong that a mod can do wrong.

mod common;

use std::{
    path::Path,
    sync::{Arc, LazyLock},
    time::Duration,
};

use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace, LocalPos, SpaceId},
    rng::Seed,
};
use hs_mod::{Content, Module, Source, sandbox::Limits};
use hs_server::{Caller, Mods, Settings, World};
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
};

/// The mod `trouble`, ready to run.
static SOURCE: LazyLock<Source> = LazyLock::new(|| {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/tests/mods");
    xtask::build_mods(&mods).unwrap();
    let mods = hs_mod::read(&[mods]).unwrap();
    let is_trouble = |source: &Source| source.folder.ends_with("/trouble");
    mods.into_iter().find(is_trouble).unwrap()
});

fn code() -> Vec<u8> {
    match &SOURCE.code {
        Module::Built(code) => code.to_vec(),
        other => panic!("it was just built, but this is {other:?}"),
    }
}

fn content(code: Module) -> Arc<Content> {
    let source = Source {
        folder: "mods/trouble".into(),
        code,
        ..SOURCE.clone()
    };
    Arc::new(Content::resolve(vec![source]).unwrap())
}

fn load(code: Vec<u8>, limits: Limits) -> Result<Mods, String> {
    let content = content(Module::Built(code.into()));
    Mods::load(content, limits).map_err(|problems| problems.to_string())
}

/// A running mod in a small world of air.
struct Game {
    world: World,
    mods: Mods,
    settings: Settings,
}

impl Game {
    fn new(limits: Limits) -> Self {
        Self::with(load(code(), limits).unwrap())
    }

    fn with(mods: Mods) -> Self {
        let content = mods.content().unwrap();
        let mut world = World::new(Grid::new(Rules {
            materials: Arc::new(content.materials()),
            max_refined: DEFAULT_MAX_REFINED,
        }));
        for at in chunks(2) {
            world.grid.insert(at, Chunk::uniform(MaterialId::AIR));
        }
        world.memory.use_content(content);
        let settings = Settings {
            mod_time: Duration::MAX,
            ..Settings::default()
        };
        Self {
            world,
            mods,
            settings,
        }
    }

    fn command(&mut self, name: &str, content: &[u8]) -> Result<(), String> {
        let name = format!("trouble:{name}").parse().unwrap();
        let caller = Caller {
            player: PlayerId(1),
            target: None,
        };
        let (world, settings) = (&mut self.world, &self.settings);
        let result = self.mods.command(world, settings, &name, &caller, content);
        result.expect("there is such a command").map(drop)
    }

    /// Everything that a mod could have changed.
    fn state(&self) -> State {
        let revision = |at| self.world.grid.snapshot(at).unwrap().revision().0;
        let chunk = |at| {
            let chunk = self.world.grid.snapshot(at).unwrap();
            let cell = |index| {
                let cell = chunk.chunk().cell(LocalPos::from_index(index).unwrap());
                format!("{cell:?}")
            };
            // Nobody changes anything further away from the origin.
            let cells = (0..LocalPos::COUNT).filter(|index| index % 32 < 5 || index % 32 > 27);
            cells.map(cell).collect()
        };
        State {
            revisions: chunks(2).map(revision).collect(),
            cells: chunks(1).map(chunk).collect(),
            memory: format!("{:?}", self.world.memory),
        }
    }

    /// The last failure.
    fn last(&self) -> String {
        let status = &self.mods.status(&self.settings)[0];
        status.last.clone().unwrap()
    }
}

#[derive(Debug, PartialEq)]
struct State {
    revisions: Vec<u64>,
    /// Only those that a mod may have changed without breaking a rule.
    cells: Vec<Vec<String>>,
    memory: String,
}

/// All that are at most this far away from the origin.
fn chunks(far: i64) -> impl Iterator<Item = InSpace<ChunkPos>> {
    let along = 2 * far;
    (0..along.pow(3)).map(move |index| InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(
            index % along - far,
            index / along % along - far,
            index / along / along - far,
        )
        .unwrap(),
    })
}

/// Not the same as in the game, so that nothing takes long.
const SMALL: Limits = Limits {
    instructions: 50_000_000,
    memory: 16 << 20,
    handed_over: 256 << 10,
};

#[test]
fn whatever_a_mod_does_wrong_is_stopped_and_taken_back() {
    let mut game = Game::new(SMALL);
    game.command("work", &[1]).unwrap();
    let before = game.state();
    let code = "sdk/tests/mods/trouble/code/src/lib.rs";
    let too_long = "it needs more than 50000000 instructions";
    // What happens, and the function of the mod that is to blame.
    let cases: [(&str, &[u8], &str, &str); 11] = [
        ("loop", &[], too_long, "{closure#"),
        ("wait", &[], too_long, "{closure#"),
        (
            "shout",
            &[],
            "it hands over more than 256 KiB at once",
            "{closure#",
        ),
        (
            "hog",
            &[],
            "it needs more than 16 MiB of memory",
            "{closure#",
        ),
        (
            "recurse",
            &[],
            "functions call each other without end",
            "deeper (",
        ),
        ("flood", &[], too_long, "{closure#"),
        ("panic", &[9], "index out of bounds: the len is 3", ""),
        ("nonsense", &[13], "there are only 4096 positions", ""),
        ("nonsense", &[14], "there are only 4096 positions", ""),
        ("nonsense", &[15], "a voxel has 4096 microvoxels", ""),
        ("nonsense", &[16], "a voxel has 4096 microvoxels", ""),
    ];
    for (name, content, what, function) in cases {
        let result = game.command(name, content);
        assert_eq!(result, Err(format!("trouble:{name} is broken")));
        let last = game.last();
        assert!(last.starts_with(&format!("{name}: ")), "{last}");
        assert!(last.contains(what), "{last}");
        if !function.is_empty() {
            let (_, place) = last.split_once(", in ").unwrap();
            assert!(place.starts_with(function), "{last}");
        }
        let has_place = name == "nonsense" || last.contains(&format!("{code}:"));
        assert!(has_place, "{last}");
        // Whatever stands there is about the mod, and not about where it was built.
        assert!(!last.contains('\\') && !last.contains(":/"), "{last}");
        assert_eq!(game.state(), before, "{name}");
        assert_eq!(game.command("nothing", &[]), Ok(()), "{name}");
    }
}

#[test]
fn a_mod_that_changes_too_much_is_taken_back() {
    // Otherwise, it would be stopped earlier for something else.
    let mut game = Game::new(Limits {
        instructions: u64::MAX,
        ..SMALL
    });
    let before = game.state();
    let result = game.command("flood", &[]);
    let expected = "a transaction can make at most 65536 changes";
    assert_eq!(result, Err(expected.to_owned()));
    assert_eq!(game.state(), before);
    assert_eq!(game.command("nothing", &[]), Ok(()));
}

#[test]
fn memory_is_not_blamed_for_what_goes_wrong_later() {
    let mut game = Game::new(SMALL);
    assert_eq!(game.command("ask", &[]), Ok(()));
    let before = game.state();
    assert!(game.command("abort", &[]).is_err());
    assert!(game.last().contains("`unreachable`"), "{}", game.last());
    assert_eq!(game.state(), before);
}

/// Copying a text is work for the engine, even if the mod does nothing for it.
#[test]
fn long_texts_count_as_more_instructions_than_short_ones() {
    let mut game = Game::new(SMALL);
    assert_eq!(game.command("say", &[1]), Ok(()));
    let result = game.command("say", &[200]);
    assert_eq!(result, Err("trouble:say is broken".to_owned()));
    let last = game.last();
    assert!(last.contains("more than 50000000 instructions"), "{last}");
}

#[test]
fn what_cannot_be_done_is_refused_and_the_mod_goes_on() {
    let mut game = Game::new(Limits::default());
    let all: Vec<u8> = (0..=12).collect();
    game.command("nonsense", &all).unwrap();
    let status = &game.mods.status(&game.settings)[0];
    assert_eq!((status.failures, &status.last), (0, &None));

    let before = game.state();
    let result = game.command("refuse", &[]);
    assert_eq!(result, Err("I would rather not".to_owned()));
    assert_eq!(game.state(), before);
}

/// However much a call may use up, either all of it happens or nothing, and always the same.
#[test]
fn a_call_can_be_stopped_anywhere() {
    let mut rng = Seed(9).at(1, 2, 3);
    let mut whole = Game::new(Limits::default());
    whole.command("work", &[1]).unwrap();
    let before = whole.state();
    whole.command("work", &[2]).unwrap();
    let after = whole.state();
    assert_ne!(before, after);

    let mut finished = 0;
    for _ in 0..40 {
        let limits = Limits {
            instructions: u64::from(rng.below(60_000_000)),
            memory: usize::try_from(rng.below(6 << 20)).unwrap(),
            ..Limits::default()
        };
        // The first call and the start must not be stopped, so they get everything.
        let mut game = Game::new(Limits::default());
        game.command("work", &[1]).unwrap();
        let Ok(mods) = load(code(), limits) else {
            continue;
        };
        game.mods = mods;
        let first = game.command("work", &[2]);
        let state = game.state();
        if first.is_ok() {
            finished += 1;
            assert_eq!(state, after, "{limits:?}");
        } else {
            assert_eq!(state, before, "{limits:?}");
            let last = game.last();
            assert_eq!(game.command("work", &[2]), first, "{limits:?}");
            assert_eq!(game.last(), last, "{limits:?}");
            assert_eq!(game.state(), before, "{limits:?}");
        }
    }
    println!("{finished} came to their end");
    assert!((5..35).contains(&finished));
}

#[test]
fn code_that_cannot_run_is_refused_with_a_reason() {
    let version = "0.1.0";
    let other = code();
    let other = replace(&other, b"@0.1.0", b"@0.9.0");
    let cases = [
        (
            Module::Built(other.into()),
            format!(
                "mods/trouble/server.wasm: the code was made for version 0.9.0 of the interface, \
                 but this game has {version}"
            ),
        ),
        (
            Module::Built(b"hello"[..].into()),
            "mods/trouble/server.wasm: this is not the code of a mod: ".to_owned(),
        ),
        (
            Module::NotBuilt,
            "mods/trouble: its code is not built; `cargo xtask play` builds".to_owned(),
        ),
    ];
    for (module, expected) in cases {
        let result = Mods::load(content(module), SMALL);
        let problems = result.err().unwrap().to_string();
        assert!(problems.starts_with(&expected), "{problems}");
    }
}

#[test]
fn a_mod_that_does_not_start_says_why() {
    let start = |old: &str, new: &str| {
        let mut source = SOURCE.clone();
        source.folder = "mods/trouble".into();
        let data = source.files.get_mut("data/trouble.toml").unwrap();
        assert!(data.contains(old));
        *data = data.replace(old, new);
        let content = Content::resolve(vec![source]).unwrap();
        let result = Mods::load(Arc::new(content), SMALL);
        result.err().unwrap().to_string()
    };
    let expected = "mods/trouble: there is no material `trouble:stone`";
    assert_eq!(start("material.stone", "material.rock"), expected);
    let expected = "mods/trouble: the field `count` has the type `number`, not `integer`";
    assert_eq!(start("\"integer\"", "\"number\""), expected);

    let few = Limits {
        instructions: 10_000,
        ..SMALL
    };
    let problem = load(code(), few).err().unwrap();
    assert!(
        problem.contains("more than 10000 instructions"),
        "{problem}"
    );
    let little = Limits {
        memory: 100_000,
        ..SMALL
    };
    let problem = load(code(), little).err().unwrap();
    assert!(problem.contains("memory"), "{problem}");
}

fn replace(bytes: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    assert_eq!(old.len(), new.len());
    let mut bytes = bytes.to_vec();
    let mut place = 0;
    while place + old.len() <= bytes.len() {
        if &bytes[place..place + old.len()] == old {
            bytes[place..place + old.len()].copy_from_slice(new);
        }
        place += 1;
    }
    bytes
}
