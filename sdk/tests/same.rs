//! A mod has to do the same in its own tests and in the game. The mod `actions` does whatever it
//! is told, here at random: once as a part of this program in the small world of the SDK, and once
//! in a sandbox, on a real server, for a player who sends commands.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use actions::Actions;
use heartstead::{prelude::*, testing::Game};
use hs_core::pos::{ChunkPos, InSpace, LocalPos, SpaceId};
use hs_mod::{Content, Value, sandbox::Limits};
use hs_net::{
    clock::Clock,
    connection::{Connection, Kind},
    memory::{Link, MemoryConnection, pair},
    message::{self, Refusal, ToClient, ToServer, VERSION},
};
use hs_server::{Mods, Server, Settings, Subject, World as ServerWorld};
use hs_sim::movement::{Abilities, Target as ServerTarget};
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
};

/// The one that the mod sometimes asks for.
const ALICE: PlayerId = PlayerId(1 << 64 | 7);
/// Out of the way, or blocks would push them around.
const FEET: [f64; 3] = [50.5, 20.0, -40.25];

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mods")
}

/// All loaded chunks.
fn chunks() -> impl Iterator<Item = InSpace<ChunkPos>> {
    (0..64).map(|index| InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(index % 4 - 2, index / 4 % 4 - 2, index / 16 - 2).unwrap(),
    })
}

/// A real server with one player.
struct Real {
    server: Server,
    player: MemoryConnection,
    /// The names of all commands.
    commands: Vec<String>,
    sent: u64,
}

impl Real {
    fn new() -> Self {
        xtask::build_mods(&folder()).unwrap();
        let content = Arc::new(Content::load(&[folder()]).unwrap());
        let mut world = ServerWorld::new(Grid::new(Rules {
            materials: Arc::new(content.materials()),
            max_refined: DEFAULT_MAX_REFINED,
        }));
        for at in chunks() {
            world.grid.insert(at, Chunk::uniform(MaterialId::AIR));
        }
        let settings = Settings {
            mod_time: Duration::MAX,
            ..Settings::default()
        };
        let mut server = Server::new(world, settings, still(), |_, _, _| {
            Some(InSpace {
                space: SpaceId::DEFAULT,
                pos: FEET.into(),
            })
        });
        let mods = Mods::load(content, Limits::default());
        let mods = mods.unwrap_or_else(|problems| panic!("{problems}"));
        server.use_mods(mods).unwrap();

        let (player, theirs) = pair(&Clock::real(), Link::default());
        server.connect(Box::new(theirs));
        let mut real = Self {
            server,
            player,
            commands: vec![],
            sent: 0,
        };
        real.say(&ToServer::Hello {
            version: VERSION,
            player: ALICE,
        });
        real.server.tick();
        let welcome = real.hear().into_iter().find_map(|message| match message {
            ToClient::Welcome { commands, .. } => Some(commands),
            _ => None,
        });
        let commands = welcome.unwrap();
        real.commands = commands.iter().map(ToString::to_string).collect();
        real
    }

    fn say(&mut self, message: &ToServer) {
        let message = message::write(message);
        self.player.send(Kind::Reliable, message).unwrap();
    }

    fn hear(&mut self) -> Vec<ToClient> {
        let next = || self.player.receive().unwrap();
        let messages = std::iter::from_fn(next);
        messages
            .map(|(_, bytes)| message::read(&bytes).unwrap())
            .collect()
    }

    /// Runs a command and then everything else that belongs to the tick.
    fn command(
        &mut self,
        name: &str,
        target: Option<Target>,
        content: &[u8],
    ) -> Result<(), String> {
        self.sent += 1;
        let place = self.commands.iter().position(|other| other == name);
        let target = target.map(|Target { at, micro }| ServerTarget {
            at: InSpace {
                space: at.space,
                pos: hs_core::pos::VoxelPos::new(at.x, at.y, at.z).unwrap(),
            },
            micro,
        });
        self.say(&ToServer::Command {
            number: self.sent,
            after: 0,
            kind: place.unwrap().try_into().unwrap(),
            target,
            content: content.to_vec(),
        });
        self.server.tick();
        let updates = self.hear().into_iter().filter_map(|message| match message {
            ToClient::Update(update) => Some(update.answers),
            _ => None,
        });
        let answers: Vec<_> = updates.flatten().collect();
        assert_eq!(answers.len(), 1);
        match answers[0].result.clone() {
            Ok(()) => Ok(()),
            Err(Refusal::Failed(reason)) => Err(reason),
            Err(other) => panic!("the server did not even try: {other:?}"),
        }
    }

    /// The last failure while the mod reacted to changes, and how many there have been.
    fn failures(&self) -> (u64, Option<String>) {
        let mut all = self.server.mods().into_iter();
        let status = all.find(|status| status.id == "actions").unwrap();
        (status.failures, status.last)
    }
}

/// Somebody who never moves.
fn still() -> Abilities {
    Abilities {
        width: 0.625,
        height: 1.75,
        crouched_height: 1.25,
        eyes: 1.625,
        speed: 0.0,
        sprint_speed: 0.0,
        crouch_speed: 0.0,
        ground_acceleration: 0.0,
        air_acceleration: 0.0,
        gravity: 0.0,
        jump_speed: 0.0,
        max_fall: 0.0,
        step: 0.0,
        mantle: 0.0,
        mantle_speed: 1.0,
        reach: 5.0,
        flying: None,
    }
}

/// Fails if the worlds differ.
fn compare(expected: &ServerWorld, found: &ServerWorld, when: &str) {
    assert_eq!(found.time, expected.time, "{when}");
    let (old, new) = (&expected.memory, &found.memory);
    let trace = |world: &ServerWorld| {
        let field = world
            .memory
            .find(hs_mod::Owner::World, "actions:all", "trace");
        match world.memory.get(field.unwrap(), Subject::World) {
            Ok(Value::Bytes(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            other => panic!("the trace is {other:?}"),
        }
    };
    // Much easier to read than everything at once.
    let (old_trace, new_trace) = (trace(expected), trace(found));
    let mut lines = old_trace.lines().zip(new_trace.lines());
    if let Some((old, new)) = lines.find(|(old, new)| old != new) {
        panic!("{when}: in the tests of a mod\n{old}\nbut in the game\n{new}");
    }
    assert_eq!(format!("{new:?}"), format!("{old:?}"), "{when}");
    for at in chunks() {
        let (old, new) = (&expected.grid, &found.grid);
        let (old, new) = (old.snapshot(at).unwrap(), new.snapshot(at).unwrap());
        if old.chunk() == new.chunk() {
            continue;
        }
        // The same content can be stored in different ways.
        for index in 0..LocalPos::COUNT {
            let place = LocalPos::from_index(index).unwrap();
            let (old, new) = (old.chunk().cell(place), new.chunk().cell(place));
            let (old, new) = (format!("{old:?}"), format!("{new:?}"));
            assert_eq!(new, old, "{when}, {at:?}, {place:?}");
        }
    }
}

#[test]
fn a_mod_does_the_same_in_its_tests_and_in_the_game() {
    let mut game = Game::<Actions>::with(folder(), "actions");
    game.join(ALICE, FEET);
    game.tick().unwrap();
    let mut real = Real::new();
    compare(game.state(), real.server.world(), "at the beginning");

    let mut rng = Seed(9).at(1, 2, 3);
    let (mut refused, mut failed) = (0, 0);
    for round in 0..300 {
        let name = if round == 0 { "tell" } else { "act" };
        let target = (rng.below(2) == 0).then(|| Target {
            at: Place::new(48 + i64::from(rng.below(5)), 21, -40),
            micro: MicroPos::from_index(rng.below(5000) as usize),
        });
        let content: Vec<u8> = (0..rng.below(300)).map(|_| rng.below(256) as u8).collect();

        let caller = Caller {
            player: ALICE,
            target,
        };
        let expected = game.command(name, &caller, &content);
        let expected = expected.map_err(|error| error.text().to_owned());
        let reaction = game.tick().map_err(|error| error.text().to_owned());
        let before = real.failures().0;
        let found = real.command(&format!("actions:{name}"), target, &content);

        let when = format!("in round {round}");
        assert_eq!(found, expected, "{when}");
        let (after, last) = real.failures();
        assert_eq!(after == before, reaction.is_ok(), "{when}");
        if let Err(reason) = reaction {
            assert_eq!(last, Some(reason), "{when}");
            failed += 1;
        }
        refused += u32::from(expected.is_err());
        compare(game.state(), real.server.world(), &when);
    }
    println!("{refused} commands were refused, and reactions failed in {failed} ticks");
    assert!(refused > 20 && failed > 20);
}
