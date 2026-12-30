//! Talks to a server the way a client does, message by message.

mod common;

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, SpaceId},
    rng::{Rng, Seed},
    time::WorldTime,
};
use hs_net::{
    clock::Clock,
    connection::{Closed, Connection, Kind},
    memory::{Link, MemoryConnection, pair},
    message::{
        self, Answer, MAX_AHEAD, MAX_COMMAND, Refusal, Step, ToClient, ToServer, Update, VERSION,
    },
};
use hs_server::{Server, ServerThread, Settings, Transaction, World, WriteError};
use hs_sim::movement::Input;
use hs_world::{
    chunk::{Brick, Chunk},
    encode::Codec,
    grid::{DEFAULT_MAX_REFINED, EditError, Grid, Rules},
    material::MaterialId,
};

use common::{ABILITIES, middle};

const STONE: MaterialId = MaterialId(1);
const WOOD: MaterialId = MaterialId(2);
const ALICE: PlayerId = PlayerId(1);
const BOB: PlayerId = PlayerId(2);
const CAROL: PlayerId = PlayerId(3);

fn chunk(x: i64) -> InSpace<ChunkPos> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(x, 0, 0).unwrap(),
    }
}

fn local(index: usize) -> LocalPos {
    LocalPos::from_index(index).unwrap()
}

/// Changes the first voxels of a chunk.
fn fill(
    transaction: &mut Transaction,
    at: InSpace<ChunkPos>,
    count: usize,
    material: MaterialId,
) -> Result<(), WriteError> {
    for index in 0..count {
        let pos = at.pos.voxel(local(index));
        transaction.set(
            InSpace {
                space: at.space,
                pos,
            },
            material,
        )?;
    }
    Ok(())
}

/// A server with chunks in a row along x, all of stone.
///
/// It has three commands. 0 puts wood into the first voxels of a chunk: the content is the chunk
/// and the number of voxels. 1 does the same and then fails. 2 is not allowed for anyone but Bob.
fn server(chunks: std::ops::Range<i64>, settings: Settings) -> Server {
    let settings = Settings {
        allowed: Box::new(|player, name| name.as_str() != "test:secret" || player == BOB),
        ..settings
    };
    let mut server = Server::new(
        World::new(Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED))),
        settings,
        ABILITIES,
        |_, _, _| Some(middle(chunk(0))),
    );
    server.register("test:fill".parse().unwrap(), |transaction, _, content| {
        let [x, count] = *content else {
            return Err("two bytes are expected".into());
        };
        fill(transaction, chunk(x.into()), count.into(), WOOD)?;
        Ok(())
    });
    server.register("test:fail".parse().unwrap(), |transaction, _, content| {
        fill(transaction, chunk(content[0].into()), 5, WOOD)?;
        Err("it was all in vain".into())
    });
    server.register("test:secret".parse().unwrap(), |_, _, _| Ok(()));
    for x in chunks {
        server.insert_chunk(chunk(x), Chunk::uniform(STONE));
    }
    server
}

struct Client(MemoryConnection);

impl Client {
    /// Connects without saying anything.
    fn silent(server: &mut Server, link: Link) -> Self {
        let (ours, theirs) = pair(&Clock::real(), link);
        server.connect(Box::new(theirs));
        Self(ours)
    }

    fn new(server: &mut Server, player: PlayerId) -> Self {
        let mut client = Self::silent(server, Link::default());
        client.say(&hello(player));
        client
    }

    /// One who is already known to the server, and has heard everything so far.
    fn joined(server: &mut Server, player: PlayerId) -> Self {
        let mut client = Self::new(server, player);
        server.tick();
        client.updates();
        client
    }

    fn say(&mut self, message: &ToServer) {
        self.0
            .send(Kind::Reliable, message::write(message))
            .unwrap();
    }

    fn look(&mut self, radius: u8) {
        self.say(&ToServer::Look { radius, height: 0 });
    }

    fn command(&mut self, number: u64, kind: u16, content: &[u8]) {
        let content = content.to_vec();
        self.say(&ToServer::Command {
            number,
            after: 0,
            kind,
            target: None,
            content,
        });
    }

    fn hear(&mut self) -> Option<ToClient> {
        let (kind, bytes) = self.0.receive().unwrap()?;
        assert_eq!(kind, Kind::Reliable);
        Some(message::read(&bytes).unwrap())
    }

    /// The only new update.
    fn update(&mut self) -> Update {
        let mut updates = self.updates();
        assert_eq!(updates.len(), 1);
        updates.remove(0)
    }

    fn updates(&mut self) -> Vec<Update> {
        let messages = std::iter::from_fn(|| self.hear());
        let updates = messages.filter_map(|message| match message {
            ToClient::Update(update) => Some(*update),
            ToClient::Welcome { .. } => None,
            ToClient::Goodbye(reason) => panic!("thrown out: {reason}"),
        });
        updates.collect()
    }

    /// Checks that the server has thrown this client out, and returns the reason.
    fn goodbye(&mut self) -> String {
        loop {
            match self.hear().expect("the client is still connected") {
                ToClient::Goodbye(reason) => {
                    assert_eq!(self.0.receive(), Err(Closed));
                    return reason;
                }
                ToClient::Welcome { .. } | ToClient::Update(_) => {}
            }
        }
    }
}

/// Puts Alice into another chunk.
fn put(server: &mut Server, at: InSpace<ChunkPos>) {
    server
        .transact(|transaction| transaction.move_player(ALICE, middle(at)))
        .unwrap();
}

fn hello(player: PlayerId) -> ToServer {
    ToServer::Hello {
        version: VERSION,
        player,
    }
}

fn entered(update: &Update) -> Vec<i64> {
    update
        .entered
        .iter()
        .map(|chunk| chunk.at.pos.x())
        .collect()
}

fn changed(update: &Update) -> Vec<i64> {
    update
        .changed
        .iter()
        .map(|chunk| chunk.at.pos.x())
        .collect()
}

fn left(update: &Update) -> Vec<i64> {
    update.left.iter().map(|at| at.pos.x()).collect()
}

/// Whether the first voxel of the server's chunk is wooden.
fn is_wood(server: &Server, x: i64) -> bool {
    let chunk = server.world().grid.chunk(chunk(x)).unwrap();
    chunk.cell(local(0)).solid.material() == WOOD
}

// Introduction

#[test]
fn a_new_client_learns_the_time_and_the_commands() {
    let mut server = server(0..0, Settings::default());
    server.tick();
    let mut client = Client::new(&mut server, ALICE);
    server.tick();
    let Some(ToClient::Welcome {
        time,
        commands,
        max_refined,
    }) = client.hear()
    else {
        panic!("there is no welcome")
    };
    assert_eq!(time, WorldTime(1));
    let commands: Vec<_> = commands.iter().map(|name| name.as_str()).collect();
    assert_eq!(commands, ["test:fill", "test:fail", "test:secret"]);
    assert_eq!(max_refined, DEFAULT_MAX_REFINED as u32);
    assert_eq!(client.update().time, WorldTime(2));
}

#[test]
fn a_client_has_to_introduce_itself_properly() {
    let mut server = server(0..1, Settings::default());
    let old = ToServer::Hello {
        version: VERSION - 1,
        player: ALICE,
    };
    let look = ToServer::Look {
        radius: 1,
        height: 1,
    };
    for (message, expected) in [(old, "version"), (look, "introduce")] {
        let mut client = Client::silent(&mut server, Link::default());
        client.say(&message);
        server.tick();
        let reason = client.goodbye();
        assert!(reason.contains(expected), "{reason}");
    }
    let mut client = Client::new(&mut server, ALICE);
    client.say(&hello(ALICE));
    server.tick();
    let reason = client.goodbye();
    assert!(reason.contains("twice"), "{reason}");

    let mut client = Client::joined(&mut server, ALICE);
    let mut other = Client::new(&mut server, ALICE);
    server.tick();
    let reason = other.goodbye();
    assert!(reason.contains("already here"), "{reason}");
    // The first one is still there, and can come back later.
    server.tick();
    assert_eq!(client.updates().len(), 2);
    client.0.close();
    server.tick();
    assert_eq!(server.world().players.iter().count(), 0);
    Client::joined(&mut server, ALICE);
}

#[test]
fn a_client_that_says_nothing_is_told_nothing() {
    let mut server = server(0..1, Settings::default());
    let mut client = Client::silent(&mut server, Link::default());
    server.tick();
    server.tick();
    assert_eq!(client.hear(), None);
}

#[test]
fn nonsense_ends_the_connection_and_disturbs_nobody_else() {
    let mut server = server(0..1, Settings::default());
    let mut good = Client::new(&mut server, BOB);
    let mut others = (3..).map(PlayerId);
    let mut other = || Client::new(&mut server, others.next().unwrap());
    let mut quick = other();
    let look = ToServer::Look {
        radius: 1,
        height: 1,
    };
    quick.0.send(Kind::Quick, message::write(&look)).unwrap();
    let steps = |first| {
        let step = Step {
            input: Input::default(),
            commands: 0,
        };
        let steps = vec![step; MAX_AHEAD];
        ToServer::Steps {
            first,
            command: 0,
            steps,
        }
    };
    let mut slow = other();
    slow.say(&steps(1));
    let mut ahead = other();
    ahead
        .0
        .send(Kind::Quick, message::write(&steps(2)))
        .unwrap();
    let mut early = other();
    early.say(&ToServer::Command {
        number: 1,
        after: 1 + MAX_AHEAD as u64,
        kind: 0,
        target: None,
        content: vec![0, 1],
    });
    let mut damaged = other();
    damaged.0.send(Kind::Reliable, vec![200, 1, 2]).unwrap();
    let mut backwards = other();
    backwards.command(1, 0, &[0, 1]);
    backwards.command(1, 0, &[0, 1]);
    let mut skips = other();
    skips.command(2, 0, &[0, 1]);
    let mut large = other();
    large.command(1, 0, &vec![0; MAX_COMMAND + 1]);
    let mut gone = other();
    gone.0.close();
    // Quick messages can arrive before others, so the introductions come first.
    server.tick();
    server.tick();
    for (client, expected) in [
        (&mut quick, "quick"),
        (&mut slow, "quick"),
        (&mut ahead, "no sense"),
        (&mut early, "no sense"),
        (&mut damaged, "damaged"),
        (&mut backwards, "number"),
        (&mut skips, "number"),
        (&mut large, "large"),
    ] {
        let reason = client.goodbye();
        assert!(reason.contains(expected), "{reason}");
    }
    good.command(1, 0, &[0, 1]);
    server.tick();
    assert_eq!(good.updates().len(), 3);
    let left: Vec<_> = server.world().players.iter().map(|(id, _)| id).collect();
    assert_eq!(left, [BOB]);
}

// Commands

#[test]
fn every_command_is_answered_and_only_the_good_ones_do_something() {
    let mut server = server(0..3, Settings::default());
    let mut client = Client::new(&mut server, ALICE);
    client.command(1, 0, &[0, 1]);
    client.command(2, 1, &[1]);
    client.command(3, 2, &[]);
    client.command(4, 3, &[]);
    client.command(5, 0, &[99, 1]);
    server.tick();
    let unloaded = WriteError::Edit(EditError::Unloaded { chunk: chunk(99) });
    let expected = [
        (1, Ok(())),
        (2, Err(Refusal::Failed("it was all in vain".to_owned()))),
        (3, Err(Refusal::Forbidden)),
        (4, Err(Refusal::Unknown)),
        (5, Err(Refusal::Failed(unloaded.to_string()))),
    ];
    let expected = expected.map(|(number, result)| Answer { number, result });
    assert_eq!(client.update().answers, expected);
    assert!(is_wood(&server, 0) && !is_wood(&server, 1));
    // The answers are given once.
    server.tick();
    assert_eq!(client.update().answers, []);

    let mut bob = Client::new(&mut server, BOB);
    bob.command(1, 2, &[]);
    server.tick();
    assert_eq!(bob.update().answers[0].result, Ok(()));
}

#[test]
fn a_command_with_too_many_changes_is_refused() {
    let settings = Settings {
        max_edits: 10,
        ..Settings::default()
    };
    let mut server = server(0..2, settings);
    let mut client = Client::new(&mut server, ALICE);
    client.command(1, 0, &[0, 10]);
    client.command(2, 0, &[1, 11]);
    server.tick();
    let answers = client.update().answers;
    assert_eq!(answers[0].result, Ok(()));
    assert!(matches!(&answers[1].result, Err(Refusal::Failed(_))));
    assert!(is_wood(&server, 0) && !is_wood(&server, 1));
}

#[test]
fn a_long_reason_is_shortened() {
    let mut server = server(0..0, Settings::default());
    server.register("test:talk".parse().unwrap(), |_, _, _| {
        Err("\u{20ac}".repeat(100_000).into())
    });
    let mut client = Client::new(&mut server, ALICE);
    client.command(1, 3, &[]);
    server.tick();
    let Err(Refusal::Failed(reason)) = client.update().answers.remove(0).result else {
        panic!("it should fail")
    };
    assert!((900..=1024).contains(&reason.len()), "{}", reason.len());
}

#[test]
fn a_flood_waits_and_everyone_gets_a_turn_to_be_first() {
    let settings = Settings {
        messages_per_tick: 3,
        ..Settings::default()
    };
    let mut server = server(0..0, settings);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&calls);
    server.register("test:record".parse().unwrap(), move |_, caller, _| {
        record.lock().unwrap().push(caller.player);
        Ok(())
    });
    let mut clients = [ALICE, BOB].map(|player| Client::new(&mut server, player));
    server.tick();
    for client in &mut clients {
        (1..=100).for_each(|number| client.command(number, 3, &[]));
    }
    let mut first = Vec::new();
    for _ in 0..4 {
        server.tick();
        let calls = std::mem::take(&mut *calls.lock().unwrap());
        let count = |player| calls.iter().filter(|caller| **caller == player).count();
        assert_eq!((count(ALICE), count(BOB)), (3, 3));
        first.push(calls[0]);
    }
    assert_ne!(first[0], first[1]);
    assert_eq!(first[..2], first[2..]);
}

// Views

#[test]
fn chunks_arrive_nearest_first_and_only_those_in_view() {
    let settings = Settings {
        chunk_bytes: 0,
        ..Settings::default()
    };
    let mut server = server(-5..6, settings);
    let other_space = InSpace {
        space: SpaceId(1),
        ..chunk(1)
    };
    server.insert_chunk(other_space, Chunk::uniform(STONE));
    let mut client = Client::joined(&mut server, ALICE);
    put(&mut server, chunk(1));
    client.look(2);
    (0..7).for_each(|_| server.tick());
    let arrived: Vec<_> = client.updates().iter().map(entered).collect();
    assert!(
        arrived.iter().all(|arrived| arrived.len() <= 1),
        "one per tick is allowed"
    );
    let arrived = arrived.concat();
    assert_eq!(arrived[0], 1);
    assert_eq!(arrived[1..3].iter().sum::<i64>(), 2);
    assert_eq!(arrived[3..5].iter().sum::<i64>(), 2);
    assert_eq!(arrived.len(), 5);
}

#[test]
fn new_chunks_stop_at_either_limit() {
    let no_time = Settings {
        chunk_time: Duration::ZERO,
        ..Settings::default()
    };
    let few_bytes = Settings {
        chunk_bytes: 40,
        chunk_time: Duration::MAX,
        ..Settings::default()
    };
    // A uniform chunk takes 12 bytes, so the fourth one crosses the limit.
    for (settings, expected) in [(no_time, 1), (few_bytes, 4)] {
        let mut server = server(-5..6, settings);
        let mut client = Client::joined(&mut server, ALICE);
        client.look(5);
        server.tick();
        assert_eq!(client.update().entered.len(), expected);
    }
}

#[test]
fn moving_brings_new_chunks_and_drops_others() {
    let mut server = server(0..10, Settings::default());
    let mut client = Client::joined(&mut server, ALICE);
    put(&mut server, chunk(2));
    client.look(1);
    server.tick();
    assert_eq!(entered(&client.update()), [2, 1, 3]);
    put(&mut server, chunk(4));
    server.tick();
    let update = client.update();
    assert_eq!((entered(&update), left(&update)), (vec![4, 5], vec![1, 2]));
    // Only where the player is at the end of a tick counts, and the last wish.
    put(&mut server, chunk(8));
    put(&mut server, chunk(4));
    client.look(5);
    client.look(1);
    server.tick();
    let update = client.update();
    assert_eq!((entered(&update), left(&update)), (vec![], vec![]));
    client.look(0);
    server.tick();
    assert_eq!(left(&client.update()), [3, 5]);
}

#[test]
fn chunks_leave_in_a_fixed_order() {
    let mut server = server(-12..13, Settings::default());
    let mut client = Client::joined(&mut server, ALICE);
    client.look(12);
    server.tick();
    assert_eq!(client.update().entered.len(), 25);
    put(&mut server, chunk(100));
    server.tick();
    assert_eq!(left(&client.update()), (-12..13).collect::<Vec<_>>());
}

#[test]
fn nobody_sees_further_than_allowed() {
    let settings = Settings {
        max_radius: 2,
        ..Settings::default()
    };
    let mut server = server(-9..10, settings);
    let mut client = Client::joined(&mut server, ALICE);
    client.look(255);
    server.tick();
    assert_eq!(client.update().entered.len(), 5);
}

#[test]
fn the_edge_of_the_world_can_be_looked_at() {
    let edge = InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::MAX,
    };
    let mut server = server(0..0, Settings::default());
    server.insert_chunk(edge, Chunk::uniform(STONE));
    let mut client = Client::joined(&mut server, ALICE);
    put(&mut server, edge);
    client.say(&ToServer::Look {
        radius: 255,
        height: 255,
    });
    server.tick();
    assert_eq!(client.update().entered[0].at, edge);
}

#[test]
fn loading_and_unloading_is_visible() {
    let mut server = server(0..2, Settings::default());
    let mut client = Client::joined(&mut server, ALICE);
    put(&mut server, chunk(1));
    client.look(1);
    server.tick();
    client.update();

    server.insert_chunk(chunk(2), Chunk::uniform(STONE));
    server.insert_chunk(chunk(3), Chunk::uniform(STONE));
    server.tick();
    assert_eq!(entered(&client.update()), [2]);

    assert!(server.remove_chunk(chunk(2)).is_some());
    assert!(server.remove_chunk(chunk(2)).is_none());
    server.tick();
    let update = client.update();
    assert_eq!((entered(&update), left(&update)), (vec![], vec![2]));

    // Replaced and gone again before the client hears of it.
    server.insert_chunk(chunk(2), Chunk::uniform(STONE));
    server.remove_chunk(chunk(2));
    server.tick();
    let update = client.update();
    assert_eq!((entered(&update), left(&update)), (vec![], vec![]));

    // Gone and back, with other content.
    server.remove_chunk(chunk(1));
    server.insert_chunk(chunk(1), Chunk::uniform(WOOD));
    // Replaced.
    server.insert_chunk(chunk(0), Chunk::uniform(WOOD));
    server.tick();
    let update = client.update();
    assert_eq!(left(&update), [1]);
    assert_eq!(entered(&update), [0, 1]);
    assert_eq!(changed(&update), []);
    for chunk in &update.entered {
        let content = Codec::new(Rules::all_solid(DEFAULT_MAX_REFINED)).read_chunk(&chunk.bytes);
        assert_eq!(content.unwrap().uniform_solid(), Some(WOOD));
    }
}

// Changes

#[test]
fn changes_are_sent_once_and_in_the_same_update_as_the_answer() {
    let mut server = server(0..3, Settings::default());
    let mut client = Client::joined(&mut server, ALICE);
    client.look(1);
    server.tick();
    client.update();
    client.command(1, 0, &[1, 1]);
    client.command(2, 0, &[0, 3]);
    client.command(3, 0, &[1, 5]);
    client.command(4, 0, &[2, 5]);
    client.command(5, 1, &[0]);
    server.tick();
    let update = client.update();
    assert_eq!(update.answers.len(), 5);
    assert_eq!(changed(&update), [1, 0], "in the order of the first change");
    assert_eq!((entered(&update), left(&update)), (vec![], vec![]));

    let mut copy = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
    copy.insert(chunk(1), Chunk::uniform(STONE));
    let patch =
        Codec::new(Rules::all_solid(DEFAULT_MAX_REFINED)).read_patch(&update.changed[0].bytes);
    let mut edit = copy.edit();
    edit.apply(chunk(1), &patch.unwrap()).unwrap();
    assert_eq!(edit.commit()[0].voxels.len(), 5);
    assert!(copy.chunk(chunk(1)) == server.world().grid.chunk(chunk(1)));

    server.tick();
    let update = client.update();
    assert_eq!((changed(&update), entered(&update)), (vec![], vec![]));
}

#[test]
fn a_chunk_with_many_changes_is_sent_whole() {
    let mut server = server(0..2, Settings::default());
    let mut client = Client::joined(&mut server, ALICE);
    client.look(1);
    server.tick();
    client.update();
    server
        .transact(|transaction| {
            fill(transaction, chunk(0), 512, WOOD)?;
            fill(transaction, chunk(0), 512, STONE)?;
            fill(transaction, chunk(0), 512, WOOD)?;
            fill(transaction, chunk(1), 513, WOOD)
        })
        .unwrap();
    server.tick();
    let update = client.update();
    assert_eq!((changed(&update), entered(&update)), (vec![0], vec![1]));
    // The same, but spread over several transactions.
    for count in [300, 512] {
        server
            .transact(|transaction| fill(transaction, chunk(0), count, STONE))
            .unwrap();
    }
    for material in [STONE, WOOD] {
        server
            .transact(|transaction| fill(transaction, chunk(1), 513, material))
            .unwrap();
    }
    server.tick();
    let update = client.update();
    assert_eq!((changed(&update), entered(&update)), (vec![0], vec![1]));
}

#[test]
fn an_update_with_too_many_changes_puts_some_off() {
    let settings = Settings {
        change_bytes: 2000,
        chunk_bytes: 0,
        ..Settings::default()
    };
    let mut server = server(0..4, settings);
    let mut client = Client::joined(&mut server, ALICE);
    client.look(3);
    (0..4).for_each(|_| server.tick());
    client.updates();
    let mut rng = Rng::new(Seed(1));
    server
        .transact(|transaction| {
            for x in 0..4 {
                // Hardly compressible, about 800 bytes.
                let mut brick = Brick::filled(STONE);
                for _ in 0..400 {
                    let micro = MicroPos::from_index(rng.below(4096) as usize).unwrap();
                    brick.set(micro, MaterialId(rng.below(60_000) as u16));
                }
                let pos = chunk(x).pos.voxel(local(0));
                let space = SpaceId::DEFAULT;
                transaction.set_brick(InSpace { space, pos }, STONE, brick)?;
            }
            Ok::<_, WriteError>(())
        })
        .unwrap();
    (0..3).for_each(|_| server.tick());
    let updates = client.updates();
    let summary: Vec<_> = updates
        .iter()
        .map(|u| (changed(u), left(u), entered(u)))
        .collect();
    let expected = [
        (vec![0], vec![1, 2, 3], vec![1]),
        (vec![], vec![], vec![2]),
        (vec![], vec![], vec![3]),
    ];
    assert_eq!(summary, expected);
}

#[test]
fn a_client_that_does_not_listen_gets_the_latest_state_later() {
    let mut server = server(0..3, Settings::default());
    let link = Link {
        capacity: 3000,
        ..Link::default()
    };
    let mut client = Client::silent(&mut server, link);
    client.say(&hello(ALICE));
    client.look(3);
    (0..1000).for_each(|_| server.tick());
    // By now, the updates have filled the connection, so the server does not read this.
    client.command(1, 0, &[2, 200]);
    for step in 0..1000 {
        let material = if step % 2 == 0 { STONE } else { WOOD };
        server
            .transact(|transaction| fill(transaction, chunk(1), 100, material))
            .unwrap();
        server.remove_chunk(chunk(0));
        server.insert_chunk(chunk(0), Chunk::uniform(material));
        server.tick();
    }
    assert!(!is_wood(&server, 2));

    let before = client.updates();
    assert!(before.len() < 200, "{} updates", before.len());
    assert!(before.iter().all(|update| update.changed.is_empty()));
    server.tick();
    let update = client.update();
    assert_eq!(update.time, WorldTime(2001));
    assert_eq!(
        (changed(&update), left(&update), entered(&update)),
        (vec![1, 2], vec![0], vec![0])
    );
    assert_eq!(update.answers.len(), 1);
}

// Pace

#[test]
fn a_server_in_its_own_thread_keeps_ticking() {
    let mut server = server(0..1, Settings::default());
    let mut clients = [ALICE, BOB].map(|player| Client::new(&mut server, player));
    let start = Instant::now();
    let thread = ServerThread::start(server);
    let (ours, theirs) = pair(&Clock::real(), Link::default());
    thread.connect(Box::new(theirs));
    clients[1] = Client(ours);
    clients[1].say(&hello(CAROL));
    let mut heard = 0;
    while heard < 10 {
        assert!(start.elapsed() < Duration::from_secs(5), "{heard} ticks");
        std::thread::sleep(Duration::from_millis(1));
        heard = (clients[1].updates().last()).map_or(heard, |update| update.time.0);
    }
    let server = thread.stop().unwrap();
    // A busy computer can only make it slower.
    let (time, passed) = (server.world().time.0, start.elapsed().as_secs_f64());
    assert!(time as f64 <= passed * 30.0 + 1.0, "{time} in {passed} s");
    assert!(!clients[0].updates().is_empty());
    drop(server);
    assert_eq!(clients[0].0.receive(), Err(Closed));
}
