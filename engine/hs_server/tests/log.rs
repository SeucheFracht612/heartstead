//! Checks what mods can do to the log. This is the only test here, because `tracing` lets several
//! tests that run at the same time disturb each other.

mod common;

use std::{
    fmt,
    path::Path,
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

use hs_core::{
    id::PlayerId,
    jobs::JobPool,
    pos::{ChunkPos, InSpace},
};
use hs_mod::{
    Content,
    sandbox::Limits,
    worldgen::{Failure, Missing},
};
use hs_server::{Caller, Fault, Handlers, Mods, Server, Settings, World};
use hs_world::grid::{DEFAULT_MAX_REFINED, Grid, Rules};
use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};

use common::{Heard, STONE, Script, WOOD, chunk, listener, mods, patient, server, set};

/// Writes down what would be in the log.
struct Lines(Heard<String>);

impl Subscriber for Lines {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        struct Message(String);
        impl Visit for Message {
            fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        self.0.add(message.0);
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

#[test]
fn nobody_can_flood_the_log() {
    let lines = Heard::new();
    let _guard = tracing::subscriber::set_default(Lines(lines.clone()));
    let talkative = Box::new(Script {
        handlers: Handlers::default(),
        run: Box::new(|_, _, _| Ok(())),
        lines: vec!["hello".into(), "é".repeat(1000)],
    });
    let failing = listener(|_, _| Err(Fault::Refused("no".repeat(1000))));
    let settings = Settings {
        max_failures: 200,
        ..patient()
    };
    let mut server = server(settings, mods(vec![talkative, failing]));
    let expected = ["`a`: hello".to_owned(), format!("`a`: {}", "é".repeat(512))];
    assert_eq!(lines.take(), expected);
    for x in 0..30 {
        set(&mut server, x, WOOD);
    }
    server.tick();
    let failure = format!("`b` failed in listen: {}", "no".repeat(508));
    assert_eq!(lines.take(), vec![failure.clone(); 20]);
    set(&mut server, 0, STONE);
    server.tick();
    let more = "`b` had 10 more lines for the log".to_owned();
    assert_eq!(lines.take(), [more, failure]);

    // Code in a sandbox can write something when it starts and when it is called.
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/tests/mods");
    xtask::build_mods(&folder).unwrap();
    let content = Arc::new(Content::load(&[folder]).unwrap());
    lines.take();
    let mut mods = Mods::load(content.clone(), Limits::default()).unwrap();
    assert_eq!(lines.take(), ["`trouble`: this will be trouble"]);
    let mut world = World::new(Grid::new(Rules {
        max_refined: DEFAULT_MAX_REFINED,
        materials: Arc::new(content.materials()),
    }));
    let caller = Caller {
        player: PlayerId(1),
        target: None,
    };
    let name = "trouble:say".parse().unwrap();
    mods.begin_tick();
    let result = mods.command(&mut world, &patient(), &name, &caller, &[1]);
    result.unwrap().unwrap();
    let line = format!("`trouble`: {}", "a".repeat(1024));
    assert_eq!(lines.take(), vec![line; 20]);

    each_reason_for_missing_chunks_is_there_once(&lines);
}

fn each_reason_for_missing_chunks_is_there_once(lines: &Heard<String>) {
    let bad = |reasons: i64| {
        move |at: InSpace<ChunkPos>| {
            let number = at.pos.x();
            Err(Missing::Failed(Failure {
                what: format!("reason {}", number % reasons).into(),
                place: format!("chunk {number}").into(),
            }))
        }
    };
    // One thread, so that they come in the same order as they were asked for.
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(patient(), mods(vec![]));
    server.load_with(&pool, common::save(), bad(2));
    server.keep_loaded((1..=200).map(chunk).collect());
    let until_all_failed = |server: &mut Server| {
        let end = Instant::now() + Duration::from_secs(20);
        while server.unmade().count < 200 {
            assert!(Instant::now() < end, "it takes too long");
            server.tick();
            sleep(Duration::from_micros(200));
        }
    };
    let line = |number: i64, reasons: i64| {
        let reason = number % reasons;
        format!("a chunk is missing: reason {reason} (chunk {number})")
    };
    lines.take();
    until_all_failed(&mut server);
    assert_eq!(lines.take(), [line(1, 2), line(2, 2)]);
    // Now, they are new. But a mod can invent as many as it wants.
    server.generate_anew(bad(150));
    until_all_failed(&mut server);
    let mut expected: Vec<_> = (1..=100).map(|number| line(number, 150)).collect();
    expected.push("there may be more reasons for missing chunks".to_owned());
    assert_eq!(lines.take(), expected);
}
