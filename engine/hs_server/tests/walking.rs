//! Players move, and do things where they are.

mod common;

use std::sync::{Arc, Mutex};

use glam::{DVec3, dvec3};
use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace, MicroPos, SpaceId, VoxelPos},
};
use hs_net::{
    clock::Clock,
    connection::{Connection, Kind},
    memory::{Link, MemoryConnection, pair},
    message::{self, Answer, Refusal, Step, ToClient, ToServer, Update, VERSION},
};
use hs_server::{Caller, Server, Settings, Transaction, World, WriteError};
use hs_sim::movement::{Abilities, BadAbility, BadMover, Flight, Input, Mover, Target};
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
    sweep::Aabb,
};

use common::{ABILITIES, mover};

const STONE: MaterialId = MaterialId(1);
const SPACE: SpaceId = SpaceId(5);
const ALICE: PlayerId = PlayerId(1);
const BOB: PlayerId = PlayerId(2);

const WALK: Input = Input {
    toward: [127, 0],
    jump: false,
    crouch: false,
    sprint: false,
    drop: false,
};

fn here<T>(pos: T) -> InSpace<T> {
    InSpace { space: SPACE, pos }
}

fn target(x: i64, y: i64, z: i64) -> Target {
    let at = here(VoxelPos::new(x, y, z).unwrap());
    Target { at, micro: None }
}

/// Alice stands in the middle, everybody else 10 m further along x.
fn place(player: PlayerId) -> InSpace<DVec3> {
    let x = if player == ALICE { 0.5 } else { 10.5 };
    here(dvec3(x, 0.0, 0.5))
}

fn spawn(player: PlayerId) -> Mover {
    mover(place(player))
}

/// Air above and stone below a height of 0.
fn server() -> Server {
    server_with(|player, _, _| Some(place(player)))
}

fn server_with(
    spawn: impl FnMut(PlayerId, &World, &Abilities) -> Option<InSpace<DVec3>> + Send + 'static,
) -> Server {
    let mut server = Server::new(
        World::new(Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED))),
        Settings::default(),
        ABILITIES,
        spawn,
    );
    for index in 0..4 * 4 * 2 {
        let at = ChunkPos::new(index % 4 - 2, index / 16 - 1, index / 4 % 4 - 2).unwrap();
        let material = if at.y() < 0 { STONE } else { MaterialId::AIR };
        server.insert_chunk(here(at), Chunk::uniform(material));
    }
    server
}

struct Client {
    connection: MemoryConnection,
    /// Copies the player, step by step.
    mover: Mover,
    steps: u64,
    commands: u64,
}

impl Client {
    fn new(server: &mut Server, player: PlayerId) -> Self {
        let (ours, theirs) = pair(&Clock::real(), Link::default());
        server.connect(Box::new(theirs));
        let mut client = Self {
            connection: ours,
            mover: spawn(player),
            steps: 0,
            commands: 0,
        };
        let version = VERSION;
        client.say(Kind::Reliable, &ToServer::Hello { version, player });
        client
    }

    fn say(&mut self, kind: Kind, message: &ToServer) {
        self.connection.send(kind, message::write(message)).unwrap();
    }

    /// Makes a step that comes after some new commands.
    fn step(&mut self, input: Input, commands: u32) {
        self.steps += 1;
        let first = self.steps;
        let command = self.commands - u64::from(commands);
        let steps = vec![Step { input, commands }];
        self.say(
            Kind::Quick,
            &ToServer::Steps {
                first,
                command,
                steps,
            },
        );
    }

    fn command(&mut self, kind: u16, target: Option<Target>) {
        self.commands += 1;
        self.say(
            Kind::Reliable,
            &ToServer::Command {
                number: self.commands,
                after: self.steps,
                kind,
                target,
                content: vec![],
            },
        );
    }

    /// The last thing that the server has told.
    fn update(&mut self) -> Update {
        let mut last = None;
        while let Some((_, bytes)) = self.connection.receive().unwrap() {
            match message::read(&bytes).unwrap() {
                ToClient::Update(update) => last = Some(*update),
                ToClient::Welcome { .. } => {}
                ToClient::Goodbye(reason) => panic!("thrown out: {reason}"),
            }
        }
        last.expect("there is nothing new")
    }
}

#[test]
fn players_move_as_they_say_and_hear_where_they_are() {
    let mut server = server();
    let mut alice = Client::new(&mut server, ALICE);
    server.tick();
    let start = alice.update().you;
    assert_eq!((start.step, start.space), (0, SPACE));
    assert_eq!(start.body, *spawn(ALICE).body());
    assert_eq!(start.abilities, Some(ABILITIES));
    for tick in 1..=30 {
        for part in 0..2 {
            let jump = tick == 10 && part == 0;
            let input = Input { jump, ..WALK };
            alice.step(input, 0);
            alice.mover.step(&server.world().grid, input);
        }
        server.tick();
        let you = alice.update().you;
        assert_eq!((you.step, you.abilities), (tick * 2, None));
        assert_eq!(you.body, *alice.mover.body());
        let found = server.world().players.get(ALICE).unwrap();
        assert_eq!(found, &alice.mover);
    }
    assert!(alice.mover.body().at.x > 4.0);
    // Without anything new, gravity still does its work after a while. These are not her steps.
    assert_ne!(alice.mover.body().velocity, DVec3::ZERO);
    for _ in 0..60 {
        server.tick();
    }
    let you = alice.update().you;
    assert_eq!(you.step, 60);
    assert_eq!((you.body.velocity, you.body.on_ground), (DVec3::ZERO, true));
}

/// What a command found out: who sent it, about what, and where they were.
type Seen = Arc<Mutex<Vec<(Caller, DVec3)>>>;

/// The command remembers where the player is and digs away its target.
fn with_dig(server: &mut Server) -> Seen {
    let seen = Seen::default();
    let list = seen.clone();
    server.register("test:dig".parse().unwrap(), move |change, caller, _| {
        let at = change.players().get(caller.player).unwrap().body().at;
        list.lock().unwrap().push((*caller, at));
        if let Some(target) = caller.target {
            change.set(target.at, MaterialId::AIR)?;
        }
        Ok(())
    });
    seen
}

#[test]
fn a_command_happens_where_the_player_was_when_they_gave_it() {
    let mut server = server();
    let seen = with_dig(&mut server);
    let mut alice = Client::new(&mut server, ALICE);
    server.tick();
    let target = Some(target(1, -1, 0));
    alice.step(WALK, 0);
    alice.command(0, target);
    alice.step(WALK, 1);
    alice.step(WALK, 0);
    alice.command(0, None);
    server.tick();
    let mut expected = spawn(ALICE);
    let player = ALICE;
    expected.step(&server.world().grid, WALK);
    let first = (Caller { player, target }, expected.body().at);
    expected.step(&server.world().grid, WALK);
    expected.step(&server.world().grid, WALK);
    let target = None;
    let second = (Caller { player, target }, expected.body().at);
    assert_eq!(*seen.lock().unwrap(), [first, second]);
    assert_eq!(alice.update().answers.len(), 2);
}

#[test]
fn whatever_is_out_of_reach_stays_as_it_is() {
    let mut server = server();
    let seen = with_dig(&mut server);
    let mut alice = Client::new(&mut server, ALICE);
    // The eyes are 1.625 m above the ground.
    let near = target(5, -1, 0);
    let far = target(5, -1, 3);
    let micro = Target {
        micro: MicroPos::new(0, 0, 0),
        ..target(3, -4, 0)
    };
    let elsewhere = Target {
        at: InSpace {
            space: SpaceId(6),
            ..near.at
        },
        micro: None,
    };
    let nowhere = target(1 << 28, 0, 0);
    for target in [near, far, micro, elsewhere, nowhere] {
        alice.command(0, Some(target));
    }
    server.tick();
    let answers: Vec<_> = alice
        .update()
        .answers
        .into_iter()
        .map(|a| a.result)
        .collect();
    let out = || Err(Refusal::OutOfReach);
    assert_eq!(answers, [Ok(()), out(), out(), out(), out()]);
    assert_eq!(seen.lock().unwrap().len(), 1);
    let material = |target: Target| {
        let cell = server.world().grid.cell(target.at).unwrap();
        cell.solid.material()
    };
    assert_eq!((material(near), material(far)), (MaterialId::AIR, STONE));
}

#[test]
fn commands_can_change_players_and_failing_takes_it_back() {
    let mut server = server();
    let fast = Abilities {
        speed: 20.0,
        ..ABILITIES
    };
    let there = here(dvec3(-5.5, 3.0, 7.0));
    for (name, fails) in [("test:good", false), ("test:bad", true)] {
        server.register(name.parse().unwrap(), move |change, caller, _| {
            for speed in [30.0, 20.0] {
                change.set_abilities(caller.player, Abilities { speed, ..ABILITIES })?;
            }
            change.move_player(caller.player, there)?;
            change.move_player(BOB, here(DVec3::ZERO))?;
            let players = change.players();
            assert_eq!(players.get(caller.player).unwrap().body().at, there.pos);
            assert_eq!(players.get(caller.player).unwrap().abilities(), &fast);
            if fails { Err("no".into()) } else { Ok(()) }
        });
    }
    let mut clients = [ALICE, BOB].map(|player| Client::new(&mut server, player));
    server.tick();
    let [alice, bob] = &mut clients;
    let before = [alice.update().you, bob.update().you];
    alice.command(1, None);
    server.tick();
    assert_eq!(
        [alice.update().you.body, bob.update().you.body],
        before.map(|you| you.body)
    );
    assert_eq!(server.world().players.get(ALICE), Some(&spawn(ALICE)));
    alice.command(0, None);
    server.tick();
    let you = alice.update().you;
    assert_eq!((you.body.at, you.abilities), (there.pos, Some(fast)));
    assert_eq!((bob.update().you.body.at, you.space), (DVec3::ZERO, SPACE));
    server.tick();
    assert_eq!(
        alice.update().you.abilities,
        None,
        "it has been told already"
    );

    let mut change =
        |player, abilities| server.transact(|change| change.set_abilities(player, abilities));
    let nobody = change(PlayerId(9), ABILITIES);
    assert_eq!(nobody, Err(WriteError::NoPlayer));
    let impossible = change(
        ALICE,
        Abilities {
            width: 0.3,
            ..ABILITIES
        },
    );
    assert_eq!(
        impossible,
        Err(WriteError::Mover(BadMover::Ability(BadAbility {
            name: "width",
            problem: "it is out of its range"
        })))
    );
    assert_eq!(
        server.world().players.get(ALICE).unwrap().abilities(),
        &fast
    );
}

#[test]
fn handlers_can_ask_whether_somebody_is_in_the_way() {
    let mut server = server();
    let _clients = [ALICE, BOB].map(|player| Client::new(&mut server, player));
    server.tick();
    let players = &server.world().players;
    let is_in = |space, x: f64, y: f64| {
        let min = dvec3(x, y, 0.0);
        players.are_in(
            space,
            &Aabb {
                min,
                max: min + 1.0,
            },
        )
    };
    assert!(is_in(SPACE, 0.0, 0.0) && is_in(SPACE, 0.0, 1.0) && is_in(SPACE, 10.0, 0.0));
    // Touching is not enough. Players are 0.625 m wide.
    assert!(!is_in(SPACE, 0.0, 1.75) && !is_in(SPACE, 0.0, -1.0) && !is_in(SPACE, 1.0, 0.0));
    assert!(is_in(SPACE, 0.8, 0.0) && !is_in(SPACE, 0.8125, 0.0));
    assert!(!is_in(SpaceId(6), 0.0, 0.0));
}

#[test]
fn whoever_leaves_is_gone_at_once() {
    let mut server = server();
    let mut alice = Client::new(&mut server, ALICE);
    let bob = Client::new(&mut server, BOB);
    server.tick();
    drop(bob);
    server.tick();
    let players = &server.world().players;
    let left: Vec<_> = players
        .iter()
        .map(|(player, mover)| (player, *mover))
        .collect();
    assert_eq!(left, [(ALICE, spawn(ALICE))]);
    alice.update();
}

#[test]
fn everyone_can_do_something_new_at_once_and_whoever_flies_goes_on() {
    let mut server = server();
    let mut alice = Client::new(&mut server, ALICE);
    let mut bob = Client::new(&mut server, BOB);
    server.tick();
    let _ = [&mut alice, &mut bob].map(Client::update);
    let flying = Some(Flight {
        speed: 7.0,
        sprint_speed: 70.0,
    });
    let fly = |change: &mut Transaction| {
        change.set_abilities(
            ALICE,
            Abilities {
                flying,
                ..ABILITIES
            },
        )
    };
    server.transact(fly).unwrap();
    let fast = Abilities {
        speed: 20.0,
        ..ABILITIES
    };
    server.set_abilities(fast).unwrap();
    server.tick();
    let told = [&mut alice, &mut bob].map(|client| client.update().you.abilities);
    assert_eq!(told, [Some(Abilities { flying, ..fast }), Some(fast)]);
    let mut carol = Client::new(&mut server, PlayerId(3));
    server.tick();
    assert_eq!(carol.update().you.abilities, Some(fast));

    let impossible = Abilities { width: 0.3, ..fast };
    assert!(server.set_abilities(impossible).is_err());
    server.tick();
    assert_eq!(bob.update().you.abilities, None);
}

#[test]
fn whoever_has_no_place_yet_waits_and_loses_nothing() {
    let is_open = Arc::new(Mutex::new(false));
    let door = is_open.clone();
    let mut server = server_with(move |player, world: &World, abilities: &Abilities| {
        assert_eq!(abilities, &ABILITIES);
        assert!(world.players.get(player).is_none());
        (player == ALICE || *door.lock().unwrap()).then(|| place(player))
    });
    let seen = with_dig(&mut server);
    let mut alice = Client::new(&mut server, ALICE);
    let mut bob = Client::new(&mut server, BOB);
    // Somebody else with the same name, and somebody who does not wait for long.
    let mut twin = Client::new(&mut server, BOB);
    let gone = Client::new(&mut server, PlayerId(3));
    bob.say(
        Kind::Reliable,
        &ToServer::Look {
            radius: 1,
            height: 1,
        },
    );
    bob.command(0, None);
    for _ in 0..3 {
        server.tick();
        alice.update();
        assert_eq!(bob.connection.receive().unwrap(), None);
    }
    let (_, goodbye) = twin.connection.receive().unwrap().unwrap();
    let reason = "this player is already here".to_owned();
    assert_eq!(message::read(&goodbye), Ok(ToClient::Goodbye(reason)));
    assert_eq!(server.world().players.iter().count(), 1);
    drop(gone);
    server.tick();
    *is_open.lock().unwrap() = true;
    server.tick();
    let players: Vec<_> = server.world().players.iter().map(|(id, _)| id).collect();
    assert_eq!(players.len(), 2);
    let update = bob.update();
    assert_eq!(update.you.body.at, place(BOB).pos);
    assert_eq!(
        update.answers,
        [Answer {
            number: 1,
            result: Ok(())
        }]
    );
    assert!(!update.entered.is_empty());
    assert_eq!(seen.lock().unwrap().len(), 1);
}
