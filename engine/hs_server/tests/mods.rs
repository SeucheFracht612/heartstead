//! Checks what the server does with mods. Their code is a part of these tests here, so nothing
//! about a sandbox matters.

mod common;

use std::{
    collections::BTreeMap,
    thread::sleep,
    time::{Duration, Instant},
};

use hs_core::{
    id::PlayerId,
    jobs::JobPool,
    rng::{Rng, Seed},
};
use hs_mod::{Owner, Value};
use hs_net::{
    clock::Clock,
    connection::{Connection, Kind},
    memory::{Link, MemoryConnection, pair},
    message::{self, Answer, Refusal, Step, ToClient, ToServer, VERSION},
};
use hs_server::{
    BadCommands, Call, Caller, Code, Failure, Fault, Mods, Server, ServerThread, Settings, Subject,
    Transaction, World, WriteError,
};
use hs_sim::movement::{Abilities, Input};
use hs_world::{
    chunk::Chunk,
    grid::{EditError, Grid},
    material::MaterialId,
};

use common::{
    ABILITIES, Heard, SAND, STONE, WOOD, chunk, content, content_with, listener, middle, mods,
    mods_with, names, patient, script, server, set, voxel,
};

const ALICE: PlayerId = PlayerId(1);

fn material(world: &World, x: i64) -> MaterialId {
    material_of(&world.grid, x)
}

fn material_of(grid: &Grid, x: i64) -> MaterialId {
    grid.cell(voxel(x)).expect("it is loaded").solid.material()
}

struct Client {
    connection: MemoryConnection,
    commands: u64,
}

impl Client {
    fn new(server: &mut Server) -> Self {
        let (ours, theirs) = pair(&Clock::real(), Link::default());
        server.connect(Box::new(theirs));
        let mut client = Self {
            connection: ours,
            commands: 0,
        };
        client.say(&ToServer::Hello {
            version: VERSION,
            player: ALICE,
        });
        server.tick();
        client
    }

    fn say(&mut self, message: &ToServer) {
        let message = message::write(message);
        self.connection.send(Kind::Reliable, message).unwrap();
    }

    /// Sends a command after this many steps.
    fn command(&mut self, after: u64, kind: u16, content: &[u8]) {
        self.commands += 1;
        self.say(&ToServer::Command {
            number: self.commands,
            after,
            kind,
            target: None,
            content: content.to_vec(),
        });
    }

    fn hear(&mut self) -> Vec<ToClient> {
        let next = || self.connection.receive().unwrap();
        let messages = std::iter::from_fn(next);
        messages
            .map(|(_, bytes)| message::read(&bytes).unwrap())
            .collect()
    }

    /// The commands that the server has introduced itself with.
    fn names(&mut self) -> Vec<String> {
        let welcome = self.hear().into_iter().find_map(|message| match message {
            ToClient::Welcome { commands, .. } => Some(commands),
            _ => None,
        });
        let commands = welcome.expect("the server has just met this client");
        commands.iter().map(ToString::to_string).collect()
    }

    fn answers(&mut self) -> Vec<Result<(), Refusal>> {
        let updates = self.hear().into_iter().filter_map(|message| match message {
            ToClient::Update(update) => Some(update.answers),
            _ => None,
        });
        updates
            .flatten()
            .map(|answer: Answer| answer.result)
            .collect()
    }
}

fn failed(reason: &str) -> Result<(), Refusal> {
    Err(Refusal::Failed(reason.to_owned()))
}

// Changes

#[test]
fn a_change_is_told_in_the_next_tick_and_what_follows_one_tick_later() {
    let heard = Heard::new();
    let told = heard.clone();
    // Every stone next to wood becomes wood.
    let spread = listener(move |change, transaction| {
        let now = material_of(transaction.grid(), change.at.pos.x());
        told.add((change.at.pos.x(), change.before, now));
        let next = voxel(change.at.pos.x() + 1);
        if now == WOOD && next.pos.x() < 4 {
            transaction.set(next, WOOD)?;
        }
        Ok(())
    });
    let mut server = server(patient(), mods(vec![spread]));
    let mut client = Client::new(&mut server);
    client.say(&ToServer::Look {
        radius: 1,
        height: 0,
    });
    server.tick();
    client.hear();
    assert_eq!(heard.take(), []);
    set(&mut server, 0, WOOD);
    assert_eq!(heard.take(), []);
    for x in 0..4 {
        server.tick();
        assert_eq!(heard.take(), [(x, STONE, WOOD)]);
        // Clients see a change and the reaction to it at the same time.
        let seen: Vec<_> = client.hear();
        let [ToClient::Update(update)] = &seen[..] else {
            panic!("expected one update, not {seen:?}");
        };
        assert_eq!(update.changed.len(), usize::from(x < 3), "{x}");
    }
    server.tick();
    assert_eq!(heard.take(), []);
    let row = [0, 1, 2, 3, 4].map(|x| material(server.world(), x));
    assert_eq!(row, [WOOD, WOOD, WOOD, WOOD, STONE]);
}

/// How long the row is that random changes happen in. It has two chunks.
const ROW: i64 = 64;

/// Changes some voxels of the row, and returns what has to be told about it: every voxel that was
/// different at any time, and its material at the start. The chunk that changed first comes first,
/// and in each one, they are in order.
fn change_some(
    rng: &mut Rng,
    count: u32,
    transaction: &mut Transaction,
) -> Result<Vec<(i64, MaterialId)>, WriteError> {
    let mut chunks = vec![];
    let mut touched = BTreeMap::new();
    for _ in 0..count {
        let x = rng.below(ROW as u32).into();
        let to = MaterialId(rng.below(4) as u16);
        let now = material_of(transaction.grid(), x);
        if now != to {
            let chunk = x / 32;
            if !chunks.contains(&chunk) {
                chunks.push(chunk);
            }
            touched.entry(x).or_insert(now);
        }
        transaction.set(voxel(x), to)?;
    }
    let in_order = |(x, _): &(i64, _)| chunks.iter().position(|&chunk| chunk == x / 32);
    let mut touched: Vec<_> = touched.into_iter().collect();
    touched.sort_by_key(in_order);
    Ok(touched)
}

/// Every handler has to hear of every change, whoever made it, in the order in which they were
/// made. The time that mods have only decides how long that takes.
#[test]
fn random_changes_are_told_to_everyone_in_order() {
    for seed in 0..30 {
        let mut rng = Rng::new(Seed(seed));
        let made = Heard::new();
        let heard = Heard::new();
        let code = |of: usize| {
            let (made, heard) = (made.clone(), heard.clone());
            let mut rng = Rng::new(Seed(seed).derive(&of.to_string()));
            script(&["one", "two"], &[], move |handler, call, transaction| {
                let Call::Change(change) = call else {
                    panic!("it has no commands");
                };
                heard.add((of * 2 + handler, (change.at.pos.x(), change.before)));
                // Less than one per call on average, or it would never end.
                let count = rng.below(5) / 2;
                let changes = change_some(&mut rng, count, transaction)?;
                if rng.below(3) > 0 {
                    return Err(Fault::Refused("changed my mind".into()));
                }
                made.add(changes);
                Ok(())
            })
        };
        let is_slow = seed % 3 == 0;
        let settings = Settings {
            max_failures: u32::MAX,
            mod_time: match is_slow {
                true => Duration::ZERO,
                false => patient().mod_time,
            },
            ..Settings::default()
        };
        let mut server = server(settings, mods(vec![code(0), code(1)]));
        server.insert_chunk(chunk(1), Chunk::uniform(STONE));

        let mut waiting = vec![];
        let mut ticks = 0;
        while ticks < 100 || !waiting.is_empty() {
            if ticks < 100 && rng.below(if is_slow { 20 } else { 2 }) == 0 {
                let count = rng.below(10);
                let changes = server.transact(|change| change_some(&mut rng, count, change));
                waiting.extend(changes.unwrap());
            }
            // What they make now has to wait for the next tick.
            let due = match is_slow {
                true => heard.0.lock().unwrap().len() + 1,
                false => usize::MAX,
            };
            server.tick();
            ticks += 1;
            assert!(ticks < 10_000, "it never ends");
            let everyone = |change: &(i64, MaterialId)| {
                let change = *change;
                (0..4).map(move |listener| (listener, change))
            };
            let expected: Vec<_> = waiting.iter().flat_map(everyone).take(due).collect();
            let mut told = heard.0.lock().unwrap();
            assert_eq!(*told, expected, "seed {seed}, tick {ticks}");
            let done = told.len() / 4;
            told.drain(..done * 4);
            waiting.drain(..done);
            drop(told);
            waiting.extend(made.take().into_iter().flatten());
        }
    }
}

#[test]
fn a_handler_that_fails_changes_nothing_and_is_switched_off_in_the_end() {
    let calls = Heard::new();
    let called = calls.clone();
    // The first handler fails on every wood. The second one always works.
    let code = script(&["bad", "good"], &[], move |handler, call, transaction| {
        let Call::Change(change) = call else {
            panic!("it has no commands");
        };
        called.add(handler);
        let score = transaction.memory().find(Owner::Player, "a:each", "score");
        let count = transaction.memory().find(Owner::World, "a:all", "count");
        let (score, count) = (score.unwrap(), count.unwrap());
        if handler == 1 {
            return Ok(());
        }
        transaction.remember("a", count, Subject::World, Value::Integer(5))?;
        transaction.remember("a", count, Subject::World, Value::Integer(6))?;
        transaction.remember("a", score, Subject::Player(ALICE), Value::Integer(7))?;
        transaction.set(voxel(20), SAND)?;
        // Neither is where the player was before.
        transaction.move_player(ALICE, middle(chunk(1)))?;
        transaction.move_player(ALICE, middle(chunk(2)))?;
        match material_of(transaction.grid(), change.at.pos.x()) {
            WOOD => Err(Fault::Broken("it hates wood".into())),
            _ => Ok(()),
        }
    });
    let settings = Settings {
        max_failures: 3,
        ..patient()
    };
    let mut server = server(settings, mods(vec![code]));
    let _client = Client::new(&mut server);
    let state = |server: &Server| {
        let world = server.world();
        let memory = &world.memory;
        let count = memory.find(Owner::World, "a:all", "count").unwrap();
        let score = memory.find(Owner::Player, "a:each", "score").unwrap();
        let at = world.players.get(ALICE).unwrap().body().at;
        let values = [
            memory.get(count, Subject::World),
            memory.get(score, Subject::Player(ALICE)),
        ];
        (
            material(world, 20),
            // They fall meanwhile, which is not what this is about.
            [at.x, at.z],
            values.map(|value| value.unwrap().clone()),
        )
    };
    let status = |server: &Server| {
        let [status] = &server.mods()[..] else {
            panic!("there is one mod");
        };
        let last = status.last.clone();
        (status.failures, last, status.off.clone())
    };
    assert_eq!(status(&server), (0, None, vec![]));

    let before = state(&server);
    for x in 0..2 {
        set(&mut server, x, WOOD);
    }
    server.tick();
    assert_eq!(state(&server), before);
    assert_eq!(calls.take(), [0, 1, 0, 1]);
    let why = Some("bad: it hates wood".to_owned());
    assert_eq!(status(&server), (2, why.clone(), vec![]));

    // Something that works is a new beginning.
    set(&mut server, 2, SAND);
    server.tick();
    let after = state(&server);
    assert_eq!(after.0, SAND);
    assert_eq!(after.2, [Value::Integer(6), Value::Integer(7)]);
    // It has also heard of its own change.
    server.tick();
    assert_eq!(calls.take(), [0, 1, 0, 1]);
    for x in 3..7 {
        set(&mut server, x, WOOD);
    }
    server.tick();
    assert_eq!(calls.take(), [0, 1, 0, 1, 0, 1, 1]);
    assert_eq!(status(&server), (5, why, names(&["bad"])));
}

#[test]
fn one_call_can_only_change_so_much() {
    let code = |remember: i64| {
        listener(move |change, transaction| {
            if change.at.pos.x() != 0 {
                return Ok(());
            }
            // Whether the handler gives up or not makes no difference.
            for x in 1..=3 {
                let _ = transaction.set(voxel(x), WOOD);
            }
            let count = transaction.memory().find(Owner::World, "a:all", "count");
            for value in 0..remember {
                let _ = transaction.remember(
                    "a",
                    count.unwrap(),
                    Subject::World,
                    Value::Integer(value),
                );
            }
            Ok(())
        })
    };
    let settings = || Settings {
        max_edits: 10,
        ..patient()
    };
    for (remember, is_fine) in [(7, true), (8, false)] {
        let mut server = server(settings(), mods(vec![code(remember)]));
        set(&mut server, 0, WOOD);
        server.tick();
        let status = &server.mods()[0];
        let expected = "listen: a transaction can make at most 10 changes";
        assert_eq!(status.last.as_deref(), (!is_fine).then_some(expected));
        assert_eq!(material(server.world(), 1) == WOOD, is_fine);
        let memory = &server.world().memory;
        let count = memory.find(Owner::World, "a:all", "count").unwrap();
        let expected = Value::Integer(if is_fine { 6 } else { 0 });
        assert_eq!(memory.get(count, Subject::World), Ok(&expected));
    }
}

#[test]
fn only_so_many_changes_can_wait() {
    let slow = || {
        listener(|_, _| {
            sleep(Duration::from_millis(2));
            Ok(())
        })
    };
    let settings = || Settings {
        max_waiting: 5,
        mod_time: Duration::from_millis(1),
        ..Settings::default()
    };
    let fill = |server: &mut Server, places: std::ops::Range<i64>, to| {
        server.transact(|change| {
            for x in places {
                change.set(voxel(x), to)?;
            }
            Ok::<_, WriteError>(())
        })
    };
    let mut full = server(settings(), mods(vec![slow()]));
    assert_eq!(fill(&mut full, 0..3, WOOD), Ok(()));
    assert_eq!(fill(&mut full, 3..6, WOOD), Err(WriteError::NoRoom));
    assert_eq!(material(full.world(), 3), STONE);
    assert_eq!(fill(&mut full, 3..5, WOOD), Ok(()));
    // One call per tick, no matter how slow it is.
    full.tick();
    assert_eq!(fill(&mut full, 5..7, WOOD), Err(WriteError::NoRoom));
    full.tick();
    assert_eq!(fill(&mut full, 5..7, WOOD), Ok(()));

    // If nobody listens, nothing has to wait.
    for mods in [
        Mods::default(),
        mods(vec![script(&[], &["go"], |_, _, _| Ok(()))]),
    ] {
        let mut server = server(settings(), mods);
        assert_eq!(fill(&mut server, 0..30, WOOD), Ok(()));
    }
}

#[test]
fn everyone_can_see_how_much_time_a_mod_needs() {
    let slow = listener(|_, _| {
        sleep(Duration::from_millis(1));
        Ok(())
    });
    let mut server = server(patient(), mods(vec![slow, listener(|_, _| Ok(()))]));
    for x in 0..60 {
        set(&mut server, x % 30, MaterialId(1 + (x / 30) as u16 % 2));
        set(&mut server, 31, MaterialId(x as u16 % 2));
        server.tick();
    }
    server.tick();
    let [slow, quick] = &server.mods()[..] else {
        panic!("there are two mods");
    };
    assert_eq!([&slow.id, &quick.id], ["a", "b"]);
    // It gets there slowly, so that the number can be read.
    assert!(slow.time > Duration::from_micros(800), "{:?}", slow.time);
    assert!(quick.time < slow.time / 2, "{:?}", quick.time);
    let before = slow.time;
    server.tick();
    let after = server.mods()[0].time;
    assert!(before / 2 < after && after < before, "{after:?}");
}

// Commands

/// Sets a voxel to wood, refuses, or breaks.
fn commands() -> Box<dyn Code> {
    let names = ["fill", "refuse", "break"];
    script(&[], &names, |handler, call, transaction| {
        let Call::Command(caller, content) = call else {
            panic!("it does not listen");
        };
        assert_eq!(caller.player, ALICE);
        let at = voxel(content[0].into());
        match handler {
            0 => {
                transaction.set(at, WOOD)?;
                Ok(())
            }
            1 => {
                transaction.set(at, WOOD)?;
                Err(Fault::Refused("I would rather not".into()))
            }
            _ => {
                transaction.set(at, WOOD)?;
                Err(Fault::Broken("a secret".into()))
            }
        }
    })
}

#[test]
fn players_can_use_the_commands_of_mods() {
    let heard = Heard::new();
    let told = heard.clone();
    let listener = listener(move |change, _| {
        told.add(change.at.pos.x());
        Ok(())
    });
    let settings = Settings {
        max_failures: 2,
        ..patient()
    };
    let mut server = server(settings, mods(vec![commands(), listener]));
    let mut client = Client::new(&mut server);
    assert_eq!(client.names(), ["a:break", "a:fill", "a:refuse"]);
    for (x, kind) in [
        (0, 1),
        (1, 2),
        (2, 0),
        (3, 2),
        (4, 2),
        (5, 0),
        (6, 1),
        (7, 0),
    ] {
        client.command(0, kind, &[x]);
    }
    server.tick();
    let refused = || failed("I would rather not");
    let broken = || failed("a:break is broken");
    let off = failed("a:break is switched off, because it failed too often");
    assert_eq!(
        client.answers(),
        [
            Ok(()),
            refused(),
            broken(),
            refused(),
            refused(),
            broken(),
            Ok(()),
            off
        ]
    );
    let row: Vec<_> = (0..8).map(|x| material(server.world(), x)).collect();
    let expected = [WOOD, STONE, STONE, STONE, STONE, STONE, WOOD, STONE];
    assert_eq!(row, expected);
    // Mods hear of it in the same tick.
    assert_eq!(heard.take(), [0, 6]);
    // Being refused is nothing unusual.
    let status = &server.mods()[0];
    assert_eq!(
        (status.failures, &status.off[..]),
        (2, &names(&["break"])[..])
    );
}

#[test]
fn nothing_that_a_player_does_overtakes_a_command_that_waits_for_mods() {
    let order = Heard::new();
    let noted = order.clone();
    let slow = script(&[], &["slow"], move |_, call, _| {
        let Call::Command(_, content) = call else {
            panic!("it does not listen");
        };
        noted.add(content[0]);
        sleep(Duration::from_millis(3));
        Ok(())
    });
    let settings = Settings {
        mod_time: Duration::from_millis(2),
        ..Settings::default()
    };
    let mut server = server(settings, mods(vec![slow]));
    let noted = order.clone();
    server.register("test:quick".parse().unwrap(), move |_, _, content| {
        noted.add(content[0]);
        Ok(())
    });
    let mut client = Client::new(&mut server);
    assert_eq!(client.names(), ["a:slow", "test:quick"]);
    let step = |commands| Step {
        input: Input::default(),
        commands,
    };
    // Something quick, two slow ones, something quick, one step, and something quick.
    client.command(0, 1, &[1]);
    client.command(0, 0, &[2]);
    client.command(0, 0, &[3]);
    client.command(0, 1, &[4]);
    client.command(1, 1, &[5]);
    let steps = ToServer::Steps {
        first: 1,
        command: 0,
        steps: vec![step(4), step(1)],
    };
    let steps = message::write(&steps);
    client.connection.send(Kind::Quick, steps).unwrap();
    server.tick();
    assert_eq!(order.take(), [1, 2]);
    assert_eq!(client.answers().len(), 2);
    server.tick();
    assert_eq!(order.take(), [3, 4, 5]);
    assert_eq!(client.answers(), [Ok(()), Ok(()), Ok(())]);
}

#[test]
fn every_name_exists_once() {
    let one = |command: &'static str| mods(vec![script(&[], &[command], |_, _, _| Ok(()))]);
    let mut server = server(patient(), Mods::default());
    server.register("a:native".parse().unwrap(), |_, _, _| Ok(()));
    let taken = BadCommands::Taken("a:native".parse().unwrap());
    assert_eq!(server.use_mods(one("native")), Err(taken));
    assert_eq!(server.use_mods(one("other")), Ok(()));

    let start = |commands: &[&str]| {
        let code = script(&[], commands, |_, _, _| Ok(()));
        let problems = Mods::new(content(), [(1, code)]).err().unwrap();
        problems.to_string()
    };
    assert_eq!(
        start(&["go", "stay", "go"]),
        "mods/b: there are two commands called `go`"
    );
    let problem = start(&["Go!"]);
    let expected = "mods/b: the command \"Go!\" has no proper name: ";
    assert!(problem.starts_with(expected), "{problem}");
    let many: Vec<_> = (0..1001).map(|number| format!("c{number}")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    assert_eq!(start(&many), "mods/b: it has more than 1000 handlers");
}

// Other mods

#[test]
fn new_mods_take_over_where_the_old_ones_stopped() {
    let heard = Heard::new();
    let code = |version: i64, commands: &[&str]| {
        let told = heard.clone();
        script(&["listen"], commands, move |_, call, transaction| {
            let count = transaction.memory().find(Owner::World, "a:all", "count");
            let count = count.unwrap();
            let Value::Integer(before) = *transaction.memory().get(count, Subject::World).unwrap()
            else {
                panic!("it is a number");
            };
            transaction.remember("a", count, Subject::World, Value::Integer(before + 1))?;
            let place = match call {
                Call::Change(change) => change.at.pos.x(),
                Call::Command(_, content) => -i64::from(content[0]),
            };
            told.add((version, place, before));
            sleep(Duration::from_millis(2));
            Ok(())
        })
    };
    let settings = Settings {
        mod_time: Duration::from_millis(1),
        ..Settings::default()
    };
    let mut server = server(settings, mods(vec![code(1, &["m", "z"])]));
    let mut client = Client::new(&mut server);
    assert_eq!(client.names(), ["a:m", "a:z"]);
    for x in 0..3 {
        set(&mut server, x, WOOD);
    }
    server.tick();
    assert_eq!(heard.take(), [(1, 0, 0)]);

    server.use_mods(mods(vec![code(2, &["b", "z"])])).unwrap();
    server.tick();
    server.tick();
    server.tick();
    assert_eq!(heard.take(), [(2, 1, 1), (2, 2, 2)]);
    // Everyone still knows the old numbers, and hears of the new command.
    let new = client
        .hear()
        .into_iter()
        .filter_map(|message| match message {
            ToClient::Update(update) => Some(update.commands),
            _ => None,
        });
    let new: Vec<_> = new.flatten().collect();
    assert_eq!(new, ["a:b".parse().unwrap()]);
    for kind in 0..4 {
        client.command(0, kind, &[kind as u8]);
    }
    server.tick();
    server.tick();
    assert_eq!(heard.take(), [(2, -1, 3), (2, -2, 4)]);
    let answers = [Err(Refusal::Unknown), Ok(()), Ok(()), Err(Refusal::Unknown)];
    assert_eq!(client.answers(), answers);
}

#[test]
fn new_mods_can_bring_new_materials() {
    const NEW: MaterialId = MaterialId(4);
    let pool = JobPool::new(1, 100).unwrap();
    let mut server = server(patient(), mods(vec![]));
    // Everything far away consists of it.
    server.load_with(&pool, common::save(), |at| {
        let material = if at.pos.x() < 9 { STONE } else { NEW };
        Ok(Chunk::uniform(material))
    });
    let mut client = Client::new(&mut server);
    client.say(&ToServer::Look {
        radius: 0,
        height: 0,
    });
    let mut go = |server: &mut Server, x: i64| {
        let moved: Result<_, WriteError> =
            server.transact(|change| change.move_player(ALICE, middle(chunk(x))));
        moved.unwrap();
        // Long enough for a chunk to be made.
        for _ in 0..500 {
            server.tick();
            client.hear();
            if server.world().grid.chunk(chunk(x)).is_some() {
                return true;
            }
            sleep(Duration::from_millis(1));
        }
        false
    };
    // In the middle of a chunk that the player is in.
    let use_new = |server: &mut Server, x: i64| {
        let at = voxel(x * 32 + 5);
        let result: Result<bool, WriteError> = server.transact(|change| change.set(at, STONE));
        assert!(result.is_ok(), "{result:?}");
        let result: Result<bool, WriteError> = server.transact(|change| change.set(at, NEW));
        result
    };
    assert!(go(&mut server, 1));
    let unknown = WriteError::Edit(EditError::UnknownMaterial(NEW));
    assert_eq!(use_new(&mut server, 1), Err(unknown));
    assert!(!go(&mut server, 10));

    let content = content_with(&["m1", "m2", "m3", "m4"]);
    server.use_mods(mods_with(content, vec![])).unwrap();
    assert!(go(&mut server, 20));
    assert_eq!(use_new(&mut server, 20), Ok(true));
}

#[test]
fn a_running_server_can_get_new_mods() {
    let code =
        |name: &'static str| script(&[name], &[], |_, _, _| Err(Fault::Refused("no".into())));
    let mut server = server(patient(), mods(vec![code("old")]));
    set(&mut server, 1, WOOD);
    let thread = ServerThread::start(server);
    let start = Instant::now();
    let wait_for = |expected: &str| {
        while thread.report().mods[0].last.as_deref() != Some(expected) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "never: {expected}"
            );
            sleep(Duration::from_millis(1));
        }
    };
    wait_for("old: no");
    let fast = Abilities {
        speed: 20.0,
        ..ABILITIES
    };
    let new = mods(vec![code("new")]);
    thread.between_ticks(move |server| {
        server.use_mods(new).unwrap();
        server.set_abilities(fast).unwrap();
    });
    let mut server = thread.stop().unwrap();
    let _client = Client::new(&mut server);
    server.tick();
    let alice = server.world().players.get(ALICE).unwrap();
    assert_eq!(alice.abilities(), &fast);
    set(&mut server, 2, WOOD);
    server.tick();
    assert_eq!(server.mods()[0].last.as_deref(), Some("new: no"));
}

/// The caller of a native command is the same as that of a mod.
#[test]
fn commands_of_the_engine_and_of_mods_look_alike() {
    let seen = Heard::new();
    let (first, second) = (seen.clone(), seen.clone());
    let code = script(&[], &["one"], move |_, call, _| {
        let Call::Command(caller, content) = call else {
            panic!("it does not listen");
        };
        first.add((*caller, content.to_vec()));
        Ok(())
    });
    let mut server = server(patient(), mods(vec![code]));
    server.register("test:two".parse().unwrap(), move |_, caller, content| {
        second.add((*caller, content.to_vec()));
        Ok::<_, Failure>(())
    });
    let mut client = Client::new(&mut server);
    client.command(0, 0, b"abc");
    client.command(0, 1, b"abc");
    server.tick();
    let caller = Caller {
        player: ALICE,
        target: None,
    };
    assert_eq!(seen.take(), vec![(caller, b"abc".to_vec()); 2]);
}
