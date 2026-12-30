//! Worlds that are opened again, with other mods than before.

mod common;

use std::{
    collections::BTreeMap,
    fs, thread,
    time::{Duration, Instant},
};

use client::{
    Client,
    game::{Game, Settings},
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

use common::Place;

const SEED: Seed = Seed(10);

/// What a world uses.
struct Used {
    mods: Vec<String>,
    worldgen: Worldgen,
}

/// Opens the world, and saves it.
#[track_caller]
fn visit(start: Start) -> Used {
    let opened = Opened::new(&start).unwrap_or_else(|why| panic!("{why}"));
    let mods = opened.loaded.content.mods().iter();
    let used = Used {
        mods: mods.map(|one| one.id.clone()).collect(),
        worldgen: opened.loaded.worldgen.clone(),
    };
    play(opened).close().unwrap();
    used
}

#[track_caller]
fn refused(start: Start) -> String {
    Opened::new(&start).map(drop).unwrap_err()
}

fn play(opened: Opened) -> Game {
    let settings = Settings {
        threads: 2,
        radius: 1,
        height: 1,
        ..Settings::default()
    };
    Game::start(opened, settings).unwrap()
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
    let opened = visit(Start {
        remove: list(&["lands", "tools"]),
        ..place.start()
    });
    assert_eq!(opened.mods, ["copper", "sandbox"]);

    // More are installed, but nobody has asked for them.
    place.write_mod("lamps", "");
    assert_eq!(visit(place.start()).mods, ["copper", "sandbox"]);
    let opened = visit(Start {
        remove: list(&["copper"]),
        ..place.start()
    });
    assert_eq!(opened.mods, ["sandbox"]);
    let opened = visit(Start {
        add: list(&["tools"]),
        ..place.start()
    });
    assert_eq!(opened.mods, ["copper", "sandbox", "tools"]);
    assert_eq!(visit(place.start()).mods, ["copper", "sandbox", "tools"]);

    // The list only changes if everything works.
    place.write_mod("broken", "[needs]\nnowhere = \"1\"");
    refused(Start {
        add: list(&["broken"]),
        ..place.start()
    });
    assert_eq!(visit(place.start()).mods, ["copper", "sandbox", "tools"]);
}

#[test]
fn whatever_is_wrong_has_a_message_that_says_what_to_do() {
    let place = Place::new("wrong");
    let start = Start {
        seed: Some(SEED),
        ..place.start()
    };
    visit(start.clone());
    // The same number changes nothing.
    visit(start.clone());

    let message = refused(Start {
        seed: Some(Seed(11)),
        ..place.start()
    });
    assert!(
        message.contains("number 10") && message.contains("--seed"),
        "{message}"
    );

    let game = play(Opened::new(&start).unwrap());
    let message = refused(place.start());
    assert!(
        message.contains("already open in another game"),
        "{message}"
    );
    game.close().unwrap();

    fs::remove_dir_all(place.a_mod("lands")).unwrap();
    let message = refused(place.start());
    assert!(
        message.contains("`lands`") && message.contains("not installed"),
        "{message}"
    );
    assert!(message.contains("--remove"), "{message}");
    visit(Start {
        remove: list(&["lands"]),
        ..place.start()
    });

    let database = place.world().join("world.db");
    fs::write(&database, "nonsense").unwrap();
    let message = refused(place.start());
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
    let old = visit(start).worldgen;
    let old_land = land(&old);
    let check = |what: &str, start: Start| {
        let now = visit(start).worldgen;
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
    assert_eq!(visit(place.start()).mods, ["lands", "sandbox"]);
    fs::write(
        &manifest,
        format!("{text}\n[optional]\nsandbox = \"0.1\"\n"),
    )
    .unwrap();
    assert_eq!(visit(place.start()).mods, ["sandbox", "lands"]);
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
    let new_land = visit(new.clone()).worldgen;
    assert_ne!(land(&new_land), old_land);
    let copied = fs::read(&copy).unwrap();
    // It is the same again, so there is nothing to copy.
    fs::write(&copy, "nonsense").unwrap();
    for start in [new, place.start()] {
        assert!(visit(start).worldgen.makes_same_as(&new_land));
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

const SIZE: [u32; 2] = [640, 360];

/// Plays until this is so. Every client needs a renderer of its own.
#[track_caller]
fn play_until(client: &mut Client, renderer: &mut Headless, done: impl Fn(&Client) -> bool) {
    let begin = Instant::now();
    while !done(client) {
        assert!(begin.elapsed() < Duration::from_secs(60), "it never is");
        thread::sleep(Duration::from_millis(5));
        client.frame(0.005, SIZE, 1.0, renderer).unwrap();
    }
}

/// Already while somebody plays in it for the first time.
#[test]
fn a_new_world_keeps_its_mods_and_its_land_if_somebody_edits_them() {
    let place = Place::new("edited");
    let start = Start {
        remove: list(&["lands"]),
        ..place.start()
    };
    let opened = Opened::new(&start).unwrap();
    let old = opened.loaded.worldgen.clone();
    let (mut client, mut renderer) = (Client::new(play(opened)), Headless::new(SIZE));
    let manifest = place.a_mod("sandbox").join("mod.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("\"0.1.0\""));
    let mut edit = |version: &str, more: &str| {
        // As a whole, so that nobody can read half of it.
        let new = place.0.join("new.toml");
        let text = text.replace("0.1.0", version);
        fs::write(&new, format!("{text}\n{more}")).unwrap();
        fs::rename(new, &manifest).unwrap();
        play_until(&mut client, &mut renderer, |client| {
            let mods = &client.view.content.mods();
            mods.iter().any(|one| one.version.to_string() == version)
        });
        let mods = client.view.content.mods().iter();
        mods.map(|one| one.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(edit("0.1.1", ""), ["sandbox"]);
    // Now it needs the other one, which makes land as well.
    assert_eq!(
        edit("0.1.2", "[needs]\nlands = \"*\""),
        ["lands", "sandbox"]
    );
    client.close().unwrap();
    let now = Opened::new(&place.start()).unwrap().loaded.worldgen;
    assert!(now.makes_same_as(&old));
}

#[test]
fn a_world_can_save_everything_from_some_day_on() {
    let place = Place::new("some-day");
    let saves_all = |save_all| {
        visit(Start {
            save_all,
            ..place.start()
        });
        let opened = Opened::new(&place.start()).unwrap();
        opened.save.about().unwrap().save_all
    };
    assert_eq!([false, true, false].map(saves_all), [false, true, true]);
}

/// Every chunk in view, once all of them are there.
fn see(start: &Start) -> BTreeMap<InSpace<ChunkPos>, Chunk> {
    let game = play(Opened::new(start).unwrap());
    let (mut client, mut renderer) = (Client::new(game), Headless::new(SIZE));
    play_until(&mut client, &mut renderer, |client| {
        client.game().player().is_some() && client.game().grid().positions().count() == 27
    });
    let grid = client.game().grid();
    let all = grid.positions();
    let seen = all
        .map(|at| (at, grid.chunk(at).unwrap().clone()))
        .collect();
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
