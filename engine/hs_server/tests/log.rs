//! Checks what mods can do to the log. This is the only test here, because `tracing` lets several
//! tests that run at the same time disturb each other.

mod common;

use std::{fmt, path::Path, sync::Arc};

use hs_core::id::PlayerId;
use hs_mod::{Content, sandbox::Limits};
use hs_server::{Caller, Fault, Handlers, Mods, Settings, World};
use hs_world::grid::{DEFAULT_MAX_REFINED, Grid, Rules};
use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};

use common::{Heard, STONE, Script, WOOD, listener, mods, patient, server, set};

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
}
