//! What the log says about a world that is not like the mods. This is the only test here, because
//! all of a program has the same log.

mod common;

use std::{
    collections::BTreeSet,
    fs, io,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use client::{
    game::{Game, Settings},
    reload::{Loaded, Watcher},
    world::{Opened, Start},
};

use common::Place;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Opens the world, and saves it.
fn visit(start: &Start) {
    let settings = Settings {
        threads: 2,
        radius: 1,
        height: 1,
        ..Settings::default()
    };
    let game = Game::start(Opened::new(start).unwrap(), settings).unwrap();
    game.close().unwrap();
}

#[test]
fn it_says_what_a_world_does_not_use() {
    let log = Log::default();
    let writer = log.clone();
    tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .init();
    // How often it says that a mod is not used, and that the land of the mods is not.
    let counts = || {
        let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        let count = |what| text.matches(what).count();
        [
            count("not in this world, but installed: lands\n"),
            count("this world keeps its land"),
        ]
    };

    let place = Place::new("log");
    let start = Start {
        remove: vec!["lands".into()],
        ..place.start()
    };
    visit(&start);
    assert_eq!(counts(), [1, 0]);
    visit(&place.start());
    assert_eq!(counts(), [2, 0], "it still is the same land");

    let code = |id| place.a_mod(id).join("world.wasm");
    let old = fs::read(code("sandbox")).unwrap();
    fs::copy(code("lands"), code("sandbox")).unwrap();
    let Opened { save, loaded } = Opened::new(&place.start()).unwrap();
    assert_eq!(counts(), [3, 1]);

    // While somebody plays, it only says so if that has changed.
    let watcher = Watcher::new(&loaded, BTreeSet::new());
    let edited = |file: &str, content: &[u8]| {
        fs::write(place.a_mod("sandbox").join(file), content).unwrap();
        let start = Instant::now();
        let new: Loaded = loop {
            match watcher.poll() {
                Some(new) => break new.unwrap(),
                None => assert!(start.elapsed() < Duration::from_secs(60), "it never comes"),
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert!(new.worldgen.makes_same_as(&loaded.worldgen));
        counts()
    };
    assert_eq!(edited("data/more.toml", b""), [3, 1]);
    assert_eq!(edited("world.wasm", &old), [3, 2]);
    drop(save);
}
