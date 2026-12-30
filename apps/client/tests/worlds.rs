//! Worlds that are opened again, with other mods than before.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process,
    sync::LazyLock,
    thread,
    time::{Duration, Instant},
};

use client::{
    Client,
    game::{Game, Settings},
    reload::Loaded,
    world::{Opened, Start},
};
use hs_core::{
    pos::{ChunkPos, InSpace},
    rng::Seed,
};
use hs_mod::worldgen::Worldgen;
use hs_render_headless::Headless;
use hs_world::chunk::Chunk;
use world_tool::check::{Extent, hash};

const SEED: Seed = Seed(10);

/// The folders of the sandbox, and of a mod that makes land as well.
static MODS: LazyLock<[PathBuf; 2]> = LazyLock::new(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folders = ["mods", "sdk/tests/mods"].map(|folder| root.join(folder));
    for folder in &folders {
        xtask::build_mods(folder).unwrap();
    }
    [folders[0].join("sandbox"), folders[1].join("lands")]
});

/// Mods and a world of its own for a test, which are gone in the end.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let name = format!("{name}-{}", process::id());
        let new = Self(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name));
        for folder in &*MODS {
            new.install(folder);
        }
        new
    }

    /// Everything that the game needs, and none of the sources.
    fn install(&self, from: &Path) {
        let to = self.a_mod(from.file_name().unwrap().to_str().unwrap());
        fs::create_dir_all(to.join("data")).unwrap();
        for entry in fs::read_dir(from.join("data")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), to.join("data").join(entry.file_name())).unwrap();
        }
        for file in ["mod.toml", "server.wasm", "world.wasm"] {
            if from.join(file).exists() {
                fs::copy(from.join(file), to.join(file)).unwrap();
            }
        }
    }

    /// Adds a mod that is nothing but this manifest.
    fn write_mod(&self, id: &str, more: &str) {
        fs::create_dir_all(self.a_mod(id)).unwrap();
        let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{more}");
        fs::write(self.a_mod(id).join("mod.toml"), manifest).unwrap();
    }

    fn a_mod(&self, id: &str) -> PathBuf {
        self.0.join("mods").join(id)
    }

    fn world(&self) -> PathBuf {
        self.0.join("world")
    }

    fn start(&self) -> Start {
        Start {
            mods: vec![self.0.join("mods")],
            world: Some(self.world()),
            ..Start::default()
        }
    }

    /// Opens the world, and saves it.
    #[track_caller]
    fn play(&self, start: Start) -> Loaded {
        let Opened { save, loaded } = Opened::new(&start).unwrap_or_else(|why| panic!("{why}"));
        drop(save);
        play(&start).close().unwrap();
        loaded
    }

    #[track_caller]
    fn refused(&self, start: Start) -> String {
        Opened::new(&start).map(drop).unwrap_err()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // Only temporary files.
        _ = fs::remove_dir_all(&self.0);
    }
}

fn play(start: &Start) -> Game {
    let settings = Settings {
        threads: 2,
        radius: 1,
        height: 1,
        ..Settings::default()
    };
    Game::start(Opened::new(start).unwrap(), settings).unwrap()
}

fn mods(loaded: &Loaded) -> Vec<&str> {
    let all = loaded.content.mods().iter();
    all.map(|one| one.id.as_str()).collect()
}

fn list(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

/// Stands for 702 chunks, some of them at the edges of the world.
fn land(worldgen: &Worldgen) -> u64 {
    let extent = Extent {
        places: 16,
        threads: thread::available_parallelism().unwrap().get(),
    };
    hash(worldgen, SEED, extent)
}

#[test]
fn a_world_keeps_its_mods() {
    let place = Place::new("list");
    place.write_mod("copper", "");
    place.write_mod("tools", "[needs]\ncopper = \"1\"");
    let opened = place.play(Start {
        remove: list(&["lands", "tools"]),
        ..place.start()
    });
    assert_eq!(mods(&opened), ["copper", "sandbox"]);

    // More are installed, but nobody has asked for them.
    place.write_mod("lamps", "");
    assert_eq!(mods(&place.play(place.start())), ["copper", "sandbox"]);
    let opened = place.play(Start {
        remove: list(&["copper"]),
        ..place.start()
    });
    assert_eq!(mods(&opened), ["sandbox"]);
    let opened = place.play(Start {
        add: list(&["tools"]),
        ..place.start()
    });
    assert_eq!(mods(&opened), ["copper", "sandbox", "tools"]);
    assert_eq!(
        mods(&place.play(place.start())),
        ["copper", "sandbox", "tools"]
    );

    // The list only changes if everything works.
    place.write_mod("broken", "[needs]\nnowhere = \"1\"");
    place.refused(Start {
        add: list(&["broken"]),
        ..place.start()
    });
    assert_eq!(
        mods(&place.play(place.start())),
        ["copper", "sandbox", "tools"]
    );
}

#[test]
fn whatever_is_wrong_has_a_message_that_says_what_to_do() {
    let place = Place::new("wrong");
    let start = Start {
        seed: Some(SEED),
        ..place.start()
    };
    place.play(start.clone());
    // The same number changes nothing.
    place.play(start.clone());

    let message = place.refused(Start {
        seed: Some(Seed(11)),
        ..place.start()
    });
    assert!(
        message.contains("number 10") && message.contains("--seed"),
        "{message}"
    );

    let game = play(&start);
    let message = place.refused(place.start());
    assert!(
        message.contains("already open in another game"),
        "{message}"
    );
    game.close().unwrap();

    fs::remove_dir_all(place.a_mod("lands")).unwrap();
    let message = place.refused(place.start());
    assert!(
        message.contains("`lands`") && message.contains("not installed"),
        "{message}"
    );
    assert!(message.contains("--remove"), "{message}");
    place.play(Start {
        remove: list(&["lands"]),
        ..place.start()
    });

    let database = place.world().join("world.db");
    fs::write(&database, "nonsense").unwrap();
    let message = place.refused(place.start());
    assert!(message.contains("is not a world"), "{message}");
    assert_eq!(
        fs::read(database).unwrap(),
        b"nonsense",
        "somebody wrote to it"
    );
}

#[test]
fn an_old_world_keeps_its_land_until_somebody_wants_new_one() {
    let place = Place::new("land");
    let start = Start {
        seed: Some(SEED),
        ..place.start()
    };
    let old = place.play(start).worldgen;
    let old_land = land(&old);
    let check = |what: &str, start: Start| {
        let now = place.play(start).worldgen;
        assert!(now.makes_same_as(&old), "{what}");
        now
    };
    check("nothing has changed", place.start());

    // As if somebody had updated it. It could not even make land.
    let code = place.a_mod("lands").join("world.wasm");
    let sandbox = fs::read(place.a_mod("sandbox").join("world.wasm")).unwrap();
    fs::write(&code, &sandbox).unwrap();
    check("other code", place.start());

    // From now on, it comes last.
    let manifest = place.a_mod("lands").join("mod.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    assert_eq!(mods(&place.play(place.start())), ["lands", "sandbox"]);
    fs::write(
        &manifest,
        format!("{text}\n[optional]\nsandbox = \"0.1\"\n"),
    )
    .unwrap();
    assert_eq!(mods(&place.play(place.start())), ["sandbox", "lands"]);
    check("another order", place.start());

    let without = Start {
        remove: list(&["lands"]),
        ..place.start()
    };
    check("a mod is taken out", without);
    fs::remove_dir_all(place.a_mod("lands")).unwrap();
    let now = check("a mod is gone", place.start());
    assert_eq!(land(&now), old_land);

    let copy = place.world().join("before_new_land.db");
    assert!(!copy.exists());
    let new = Start {
        new_land: true,
        ..place.start()
    };
    let new_land = place.play(new.clone()).worldgen;
    assert_ne!(land(&new_land), old_land);
    let copied = fs::read(&copy).unwrap();
    // It is the same again, so there is nothing to copy.
    fs::write(&copy, "nonsense").unwrap();
    for start in [new, place.start()] {
        assert!(place.play(start).worldgen.makes_same_as(&new_land));
    }
    assert_eq!(fs::read(&copy).unwrap(), b"nonsense");

    // The copy is a world of its own.
    let other = place.0.join("copy");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("world.db"), copied).unwrap();
    let start = Start {
        world: Some(other),
        ..place.start()
    };
    assert_eq!(land(&check("the copy", start)), old_land);
}

/// Every chunk in view, once all of them are there.
fn see(start: &Start) -> BTreeMap<InSpace<ChunkPos>, Chunk> {
    let mut client = Client::new(play(start));
    let size = [640, 360];
    let mut renderer = Headless::new(size);
    let begin = Instant::now();
    let seen = loop {
        assert!(
            begin.elapsed() < Duration::from_secs(60),
            "they never arrive"
        );
        thread::sleep(Duration::from_millis(5));
        client.frame(0.005, size, 1.0, &mut renderer).unwrap();
        let grid = client.game().grid();
        if client.game().player().is_some() && grid.positions().count() == 27 {
            let all = grid.positions();
            break all
                .map(|at| (at, grid.chunk(at).unwrap().clone()))
                .collect();
        }
    };
    client.close().unwrap();
    seen
}

/// Goes back to a world with new land, and returns what they see now, what they saw before, and
/// whether all of these chunks are like the new land.
fn come_back(save_all: bool) -> [BTreeMap<InSpace<ChunkPos>, (Chunk, bool)>; 2] {
    let place = Place::new(&format!("everything-{save_all}"));
    let old = see(&Start {
        save_all,
        ..place.start()
    });
    // Nobody says again that it saves everything.
    let start = Start {
        new_land: true,
        remove: list(&["lands"]),
        ..place.start()
    };
    let worldgen = Opened::new(&start).unwrap().loaded.worldgen;
    [see(&start), old].map(|all| {
        let compared = all.into_iter().map(|(at, chunk)| {
            let is_new = chunk == worldgen.chunk(at.pos).unwrap();
            (at, (chunk, is_new))
        });
        compared.collect()
    })
}

#[test]
fn new_land_replaces_what_somebody_has_only_seen() {
    let [now, old] = come_back(false);
    assert!(
        old.values().any(|(_, is_new)| !is_new),
        "it is the same land"
    );
    assert!(now.values().all(|(_, is_new)| *is_new), "there is old land");
}

#[test]
fn what_somebody_has_seen_stays_if_the_world_saves_everything() {
    let [now, old] = come_back(true);
    assert!(
        old.values().any(|(_, is_new)| !is_new),
        "it is the same land"
    );
    assert!(now == old, "it is not the same any more");
}
