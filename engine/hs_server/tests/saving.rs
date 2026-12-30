//! Worlds last, whatever happens to the server and to the mods.

mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use glam::DVec3;
use hs_core::{
    id::PlayerId,
    jobs::JobPool,
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
    time::WorldTime,
};
use hs_mod::{
    Content, FieldId, Owner, Plain, PlainKind, Source, Value,
    worldgen::{Asked, Failure, Missing, StoredGenerator, StoredWorldgen},
};
use hs_net::{
    clock::Clock,
    connection::{Connection, Kind},
    memory::{Link, MemoryConnection, pair},
    message::{self, Step, ToClient, ToServer, VERSION},
};
use hs_persist::{Database, Table};
use hs_server::{
    About, Call, Change, Code, Fault, Mods, Save, Server, ServerThread, Settings, Subject,
    Transaction, UsedMod, WriteError,
};
use hs_sim::movement::{Abilities, Body, Button, Climb, Flight, Input, Mover};
use hs_world::{
    chunk::{Brick, Chunk, Fluid, Solid},
    grid::{DEFAULT_MAX_REFINED, EditError},
    material::MaterialId,
};

use common::{
    ABILITIES, Folder, Heard,
    land::{Land, worldgen},
    listener, material, mods_with, patient, script, source, state,
};

fn at(x: i64, y: i64, z: i64) -> InSpace<VoxelPos> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos: VoxelPos::new(x, y, z).unwrap(),
    }
}

fn chunk(x: i64, y: i64, z: i64) -> InSpace<ChunkPos> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(x, y, z).unwrap(),
    }
}

fn beside(at: InSpace<VoxelPos>, y: i64) -> Option<InSpace<VoxelPos>> {
    let InSpace { space, pos } = at;
    let pos = pos.offset(0, y, 0)?;
    Some(InSpace { space, pos })
}

// Two mods that do a little of everything

const GLASS: MaterialId = MaterialId(1);
const SAND: MaterialId = MaterialId(2);
const STONE: MaterialId = MaterialId(3);

struct Fields {
    /// How many changes the first mod has heard of.
    heard: FieldId,
    /// The sum of what was there before, according to the second one.
    before: FieldId,
    score: FieldId,
    mark: FieldId,
    label: FieldId,
}

fn two_mods() -> (Arc<Content>, Arc<Fields>) {
    let a = [
        material("stone", true),
        material("sand", true),
        material("glass", false),
        state("world.all", "heard", "integer", "0"),
        state("player.each", "score", "integer", "0"),
        state("voxel.mark", "count", "integer", "0"),
        state("voxel.label", "text", "text", "\"\""),
    ];
    let b = state("world.all", "before", "integer", "0");
    let content = Content::resolve(vec![source("a", "", &a.concat()), source("b", "", &b)]);
    let content = Arc::new(content.unwrap_or_else(|problems| panic!("{problems}")));
    let materials = ["a:glass", "a:sand", "a:stone"].map(|name| content.find(name));
    assert_eq!(materials, [GLASS, SAND, STONE].map(Some));
    let find = |owner, state, name| content.find_field(owner, state, name).unwrap();
    let fields = Fields {
        heard: find(Owner::World, "a:all", "heard"),
        before: find(Owner::World, "b:all", "before"),
        score: find(Owner::Player, "a:each", "score"),
        mark: find(Owner::Voxel, "a:mark", "count"),
        label: find(Owner::Voxel, "a:label", "text"),
    };
    (content, Arc::new(fields))
}

fn number(transaction: &Transaction, field: FieldId, of: Subject) -> Result<i64, Fault> {
    match transaction.recall(field, of)? {
        Value::Integer(number) => Ok(*number),
        other => panic!("{other} is no number"),
    }
}

fn add(
    transaction: &mut Transaction,
    by: &str,
    (field, of): (FieldId, Subject),
    more: i64,
) -> Result<(), Fault> {
    let value = Value::Integer(number(transaction, field, of)? + more);
    Ok(transaction.remember(by, field, of, value)?)
}

fn whole(transaction: &Transaction, at: Option<InSpace<VoxelPos>>) -> Option<MaterialId> {
    match transaction.grid().cell(at?)?.solid {
        Solid::Whole(material) => Some(material),
        Solid::Refined { .. } => None,
    }
}

/// Counts changes, and lets sand fall.
fn react(
    fields: &Fields,
    Change { at, .. }: Change,
    transaction: &mut Transaction,
) -> Result<(), Fault> {
    add(transaction, "a", (fields.heard, Subject::World), 1)?;
    for at in [Some(at), beside(at, 1)] {
        let below = at.and_then(|at| beside(at, -1));
        if let (Some(at), Some(below)) = (at, below)
            && whole(transaction, Some(at)) == Some(SAND)
            && whole(transaction, Some(below)) == Some(MaterialId::AIR)
        {
            // It remembers how often it has fallen.
            let falls = number(transaction, fields.mark, Subject::Voxel(at))?;
            transaction.set(at, MaterialId::AIR)?;
            transaction.set(below, SAND)?;
            add(
                transaction,
                "a",
                (fields.mark, Subject::Voxel(below)),
                falls + 1,
            )?;
        }
    }
    Ok(())
}

/// Does what these bytes say.
fn act(
    fields: &Fields,
    player: PlayerId,
    content: &[u8],
    transaction: &mut Transaction,
) -> Result<(), Fault> {
    let [what, x, y, z, more] = *content else {
        panic!("a test sends nothing else");
    };
    let at = at(i64::from(x) - 128, i64::from(y) - 128, i64::from(z) - 128);
    let voxel = Subject::Voxel(at);
    let material = MaterialId(u16::from(more % 4));
    match what {
        0 => drop(transaction.set(at, material)?),
        1 => {
            let micro = MicroPos::from_index(usize::from(more) * 16).unwrap();
            transaction.set_micro(at, micro, material)?;
        }
        2 => {
            let time = transaction.time().0 as i64;
            add(transaction, "a", (fields.mark, voxel), time)?;
        }
        3 => {
            let label = Value::Text(format!("label {more}").into());
            transaction.remember("a", fields.label, voxel, label)?;
        }
        4 => add(
            transaction,
            "a",
            (fields.score, Subject::Player(player)),
            i64::from(more),
        )?,
        5 | 6 => {
            let mut abilities = *transaction.players().get(player).unwrap().abilities();
            if what == 5 {
                abilities.flying = match abilities.flying {
                    Some(_) => None,
                    None => Some(Flight {
                        speed: 20.0,
                        sprint_speed: 60.0,
                    }),
                };
            } else {
                abilities.speed = 1.0 + f64::from(more % 8) / 3.0;
            }
            transaction.set_abilities(player, abilities)?;
        }
        _ => {
            let is_flying = |player| {
                let mover = transaction.players().get(player).unwrap();
                mover.abilities().flying.is_some()
            };
            // Whoever does not fly could fall before the ground is there.
            if is_flying(player) {
                let pos = DVec3::new(f64::from(x) - 128.0, 8.0, f64::from(z) - 128.0);
                let space = SpaceId::DEFAULT;
                transaction.move_player(player, InSpace { space, pos })?;
            }
        }
    }
    Ok(())
}

fn code(fields: &Arc<Fields>) -> Mods {
    let (content, _) = two_mods();
    let (own, others) = (fields.clone(), fields.clone());
    let a = script(
        &["react"],
        &["act"],
        move |_, call, transaction| match call {
            Call::Change(change) => react(&own, change, transaction),
            Call::Command(caller, content) => act(&own, caller.player, content, transaction),
        },
    );
    let b = script(&["listen"], &[], move |_, call, transaction| {
        let Call::Change(Change { before, .. }) = call else {
            panic!("it has no commands");
        };
        add(
            transaction,
            "b",
            (others.before, Subject::World),
            before.0.into(),
        )
    });
    let codes: [(usize, Box<dyn Code>); 2] = [(0, a), (1, b)];
    Mods::new(content, codes).unwrap()
}

/// Ground with some holes and sand in it, and small stones on top.
fn natural(at: InSpace<ChunkPos>) -> Result<Chunk, Missing> {
    let mut chunk = Chunk::uniform(MaterialId::AIR);
    if at.pos.y() < 0 {
        let solid = |index: usize| match (index * 7 + at.pos.x().unsigned_abs() as usize) % 61 {
            0 => MaterialId::AIR,
            1 => SAND,
            _ => STONE,
        };
        let solids: Vec<_> = (0..LocalPos::COUNT).map(solid).collect();
        chunk = Chunk::from_solids(&solids);
    } else if at.pos.y() == 0 {
        let mut stone = Brick::filled(MaterialId::AIR);
        for index in (0..MicroPos::COUNT).step_by(3) {
            stone.set(MicroPos::from_index(index).unwrap(), STONE);
        }
        let corner = LocalPos::new(3, 0, 5).unwrap();
        let solids = vec![MaterialId::AIR; LocalPos::COUNT];
        chunk = Chunk::from_parts(&solids, [(corner, stone)]);
    }
    Ok(chunk)
}

/// A server with both mods that goes on in this save, or begins a world there.
fn open(mut save: Save, pool: &JobPool, settings: Settings) -> Server {
    if save.about().is_none() {
        save.create(About {
            seed: Seed(3),
            max_refined: DEFAULT_MAX_REFINED,
            save_all: false,
        });
    }
    let (content, fields) = two_mods();
    let world = save.world(&content, &ABILITIES).unwrap();
    let spawn = |PlayerId(number), _: &_, _: &_| {
        let space = SpaceId::DEFAULT;
        let pos = DVec3::new(10.0 + number as f64, 3.0, 10.0);
        Some(InSpace { space, pos })
    };
    let mut server = Server::new(world, settings, ABILITIES, spawn);
    server.use_mods(code(&fields)).unwrap();
    server.load_with(pool, save, natural);
    server
}

/// Somebody who walks around and sends commands.
struct Player {
    connection: MemoryConnection,
    commands: u64,
    steps: u64,
    is_in: bool,
    /// Why the server has said goodbye.
    goodbye: Option<String>,
}

impl Player {
    fn new(server: &mut Server, number: u128) -> Self {
        let (ours, theirs) = pair(&Clock::real(), Link::default());
        server.connect(Box::new(theirs));
        let mut player = Self {
            connection: ours,
            commands: 0,
            steps: 0,
            is_in: false,
            goodbye: None,
        };
        let hello = ToServer::Hello {
            version: VERSION,
            player: PlayerId(number),
        };
        player.say(Kind::Reliable, &hello);
        let look = ToServer::Look {
            radius: 1,
            height: 1,
        };
        player.say(Kind::Reliable, &look);
        player
    }

    fn say(&mut self, kind: Kind, message: &ToServer) {
        let bytes = message::write(message);
        self.connection.send(kind, bytes).unwrap();
    }

    fn command(&mut self, content: &[u8]) {
        self.commands += 1;
        let command = ToServer::Command {
            number: self.commands,
            after: self.steps,
            kind: 0,
            target: None,
            content: content.to_vec(),
        };
        self.say(Kind::Reliable, &command);
    }

    /// Everything for one tick.
    fn walk(&mut self, input: Input) {
        let steps = ToServer::Steps {
            first: self.steps + 1,
            command: self.commands,
            steps: vec![Step { input, commands: 0 }; 2],
        };
        self.steps += 2;
        self.say(Kind::Quick, &steps);
    }

    fn listen(&mut self) {
        while let Ok(Some((_, bytes))) = self.connection.receive() {
            match message::read(&bytes).unwrap() {
                ToClient::Welcome { .. } => self.is_in = true,
                ToClient::Update(_) => {}
                ToClient::Goodbye(reason) => self.goodbye = Some(reason),
            }
        }
    }
}

/// What is not the same in both, apart from what is loaded. Counts the chunks that both have.
fn difference(one: &Server, other: &Server, fields: &Fields) -> (Option<String>, usize) {
    let [one, other] = [one.world(), other.world()];
    let mut found = None;
    let mut check = |what: String, is_same: bool| {
        if !is_same && found.is_none() {
            found = Some(what);
        }
    };
    check("the time".into(), one.time == other.time);
    check(
        "the players".into(),
        one.players.iter().eq(other.players.iter()),
    );
    check(
        "who is away".into(),
        one.players.away().eq(other.players.away()),
    );
    let players = (0..4).map(|number| (fields.score, Subject::Player(PlayerId(number))));
    let world = [fields.heard, fields.before].map(|field| (field, Subject::World));
    for (field, of) in world.into_iter().chain(players) {
        let values = [one, other].map(|world| world.memory.get(field, of));
        check(
            format!("{field:?} of {of:?}: {values:?}"),
            values[0] == values[1],
        );
    }
    let mut count = 0;
    for at in one.grid.positions() {
        if let (Some(here), Some(there)) = (one.grid.chunk(at), other.grid.chunk(at)) {
            count += 1;
            check(format!("the chunk {at:?}"), here == there);
            let is_same = one.memory.chunk(at) == other.memory.chunk(at);
            check(format!("the state in the chunk {at:?}"), is_same);
        }
    }
    (found, count)
}

/// A world that is closed and opened again, and one that is never closed. The same happens in
/// both.
struct Twins {
    folder: Folder,
    pool: JobPool,
    fields: Arc<Fields>,
    servers: [Server; 2],
    players: [Vec<Player>; 2],
}

const PLAYERS: usize = 3;
/// How far everything happens from the beginning, in chunks.
const AREA: i64 = 3;

/// All places of chunks that are this far from there.
fn around(at: InSpace<ChunkPos>, radius: i64) -> impl Iterator<Item = InSpace<ChunkPos>> {
    let InSpace { space, pos } = at;
    let xs = -radius..=radius;
    let all = xs.flat_map(|x| (-1..=1).map(move |y| (x, y)));
    let all = all.flat_map(move |(x, y)| (-radius..=radius).map(move |z| (x, y, z)));
    all.filter_map(move |(x, y, z)| pos.offset(x, y, z))
        .map(move |pos| InSpace { space, pos })
}

fn is_loaded(server: &Server, at: InSpace<ChunkPos>) -> bool {
    server.world().grid.revision(at).is_some()
}

impl Twins {
    fn tick(&mut self) {
        self.servers.iter_mut().for_each(Server::tick);
        self.players.iter_mut().flatten().for_each(Player::listen);
    }

    /// Lets time pass in both until this is true.
    #[track_caller]
    fn tick_until(&mut self, what: &str, done: impl Fn(&[Server; 2]) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !done(&self.servers) {
            if Instant::now() > end {
                let [one, other] = &self.servers;
                let found = difference(one, other, &self.fields).0;
                panic!("it takes too long until {what}: {found:?}");
            }
            let players = self.players.iter_mut().flatten();
            players.for_each(|player| player.walk(Input::default()));
            self.tick();
            std::thread::sleep(Duration::from_micros(100));
        }
    }

    /// Loads everything where something can happen, and waits until both are the same. Mods may
    /// hear of changes in one of them later than in the other one.
    #[track_caller]
    fn settle(&mut self) {
        // Now, both know who has gone.
        self.tick();
        let mut all: BTreeSet<_> = around(chunk(0, 0, 0), AREA).collect();
        for (_, mover) in self.servers[1].world().players.away() {
            all.extend(around(mover.voxel().chunk(), 1));
        }
        for server in &mut self.servers {
            server.keep_loaded(all.clone());
        }
        let (fields, count) = (self.fields.clone(), all.len());
        self.tick_until("both are the same", |[one, other]| {
            let (found, compared) = difference(one, other, &fields);
            found.is_none() && compared >= count
        });
    }

    /// Everybody arrives.
    fn begin(&mut self) {
        for (server, players) in self.servers.iter_mut().zip(&mut self.players) {
            let new = (0..PLAYERS).map(|number| Player::new(server, number as u128));
            *players = new.collect();
        }
        self.tick();
        assert!(self.players.iter().flatten().all(|player| player.is_in));
    }

    /// Everybody goes. One of the worlds is closed and opened again, and then, they come back.
    fn close(&mut self, notice: bool, settings: Settings) {
        self.players = Default::default();
        if notice {
            self.tick();
        }
        assert!(self.servers[0].save().is_ok());
        // Only one can be open at the same time.
        self.servers[0] = common::server(patient(), common::mods(vec![]));
        let save = Save::open(&self.folder.0).unwrap();
        self.servers[0] = open(save, &self.pool, settings);
        self.settle();
        self.begin();
    }

    /// Whether everything is loaded around everybody.
    fn are_ready(servers: &[Server; 2]) -> bool {
        servers.iter().all(|server| {
            let places = server.world().players.iter();
            let mut near = places.flat_map(|(_, mover)| around(mover.voxel().chunk(), 1));
            near.all(|at| is_loaded(server, at))
        })
    }
}

/// What somebody does who is there. Those who roam never start anything that goes on while they
/// may be somewhere else.
fn random_command(rng: &mut Rng, near: VoxelPos, roams: bool) -> [u8; 5] {
    let all = match roams {
        true => [0, 1, 1, 2, 2, 3, 3, 4, 5, 6, 7, 7],
        false => [0, 0, 0, 0, 1, 2, 3, 4, 5, 5, 6, 7],
    };
    let what = all[rng.below(12) as usize];
    let mut place = |n: i64| {
        let (n, far) = match what {
            7 => (0, 180),
            _ => (n, 20),
        };
        let n = n + i64::from(rng.below(far)) - i64::from(far / 2);
        (n.clamp(-90, 90) + 128) as u8
    };
    let [x, y, z] = [near.x(), near.y(), near.z()].map(&mut place);
    let more = match what {
        0 if roams => GLASS.0 as u8,
        _ => rng.below(256) as u8,
    };
    [what, x, y, z, more]
}

#[test]
fn a_world_that_is_closed_goes_on_like_one_that_never_is() {
    let threads = (0..4).map(|seed| std::thread::spawn(move || random_twins(seed)));
    let threads: Vec<_> = threads.collect();
    threads
        .into_iter()
        .for_each(|thread| thread.join().unwrap());
}

fn random_twins(seed: u64) {
    let mut rng = Rng::new(Seed(seed));
    let settings = |rng: &mut Rng| {
        let mut any = |all: [u64; 3]| all[rng.below(3) as usize];
        Settings {
            save_time: Duration::from_millis(any([0, 5, 1_000_000])),
            max_unloaded: any([0, 10, 1_000]) as usize,
            keep_chunks: any([0, 0, 1]) as u8,
            ..patient()
        }
    };
    let folder = Folder::new();
    let pool = JobPool::new(2, 1000).unwrap();
    let save = Save::open(&folder.0).unwrap();
    let one = open(save, &pool, settings(&mut rng));
    let other = open(Save::temporary().unwrap(), &pool, settings(&mut rng));
    let fields = two_mods().1;
    let mut twins = Twins {
        folder,
        pool,
        fields: fields.clone(),
        servers: [one, other],
        players: Default::default(),
    };
    twins.settle();
    twins.begin();
    let mut inputs = [Input::default(); PLAYERS];
    for _ in 0..8 {
        let roams = rng.below(2) == 0;
        if roams {
            for server in &mut twins.servers {
                server.keep_loaded(BTreeSet::new());
            }
        }
        for _ in 0..40 + rng.below(100) {
            twins.tick_until("everything is loaded", Twins::are_ready);
            for (who, input) in inputs.iter_mut().enumerate() {
                if rng.below(10) == 0 {
                    *input = Input {
                        toward: [0, 1].map(|_| (rng.below(255) as i32 - 127) as i8),
                        jump: rng.below(3) == 0,
                        crouch: rng.below(4) == 0,
                        sprint: rng.below(2) == 0,
                        drop: rng.below(2) == 0,
                    };
                }
                let players = &twins.servers[0].world().players;
                let near = players.get(PlayerId(who as u128)).unwrap().voxel().pos;
                let count = rng.below(3);
                let mut commands: Vec<_> = (0..count)
                    .map(|_| random_command(&mut rng, near, roams))
                    .collect();
                // Everything else needs a place that is loaded.
                if let Some(jump) = commands.iter().find(|command| command[0] == 7) {
                    commands = vec![*jump];
                }
                for players in &mut twins.players {
                    let player = &mut players[who];
                    commands.iter().for_each(|command| player.command(command));
                    player.walk(*input);
                }
            }
            twins.tick();
            let [one, other] = &twins.servers;
            assert_eq!(difference(one, other, &fields).0, None);
        }
        let notice = rng.below(2) == 0;
        twins.close(notice, settings(&mut rng));
    }
    let Value::Integer(heard) = twins.servers[0]
        .world()
        .memory
        .get(fields.heard, Subject::World)
        .unwrap()
    else {
        unreachable!("it is a number");
    };
    assert!(*heard > 500, "too little has happened: {heard}");
}

// What else a save does

/// Both mods, a save in this folder, and these settings.
fn open_folder(folder: &Folder, pool: &JobPool, settings: Settings) -> Server {
    open(Save::open(&folder.0).unwrap(), pool, settings)
}

/// Saves only at the beginning, and if a test wants it.
fn rarely() -> Settings {
    Settings {
        save_time: Duration::from_secs(1_000_000),
        keep_chunks: 0,
        ..patient()
    }
}

#[track_caller]
fn tick_until(server: &mut Server, mut done: impl FnMut(&Server) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(server) {
        let broken = server.broken();
        assert!(Instant::now() < end, "it takes too long: {broken:?}");
        server.tick();
        std::thread::sleep(Duration::from_micros(50));
    }
}

/// Loads these chunks instead of those before, and waits for them.
#[track_caller]
fn load(server: &mut Server, chunks: impl IntoIterator<Item = InSpace<ChunkPos>>) {
    let chunks: BTreeSet<_> = chunks.into_iter().collect();
    server.keep_loaded(chunks.clone());
    tick_until(server, |server| {
        chunks.iter().all(|at| is_loaded(server, *at))
    });
}

fn set(server: &mut Server, at: InSpace<VoxelPos>, material: MaterialId) {
    let result: Result<_, WriteError> = server.transact(|change| change.set(at, material));
    result.unwrap();
}

fn material_at(server: &Server, at: InSpace<VoxelPos>) -> MaterialId {
    server.world().grid.cell(at).unwrap().solid.material()
}

/// Lets somebody arrive, and tells where they are.
fn arrive(server: &mut Server, number: u128) -> (Player, Mover) {
    let mut player = Player::new(server, number);
    tick_until(server, |server| {
        server.world().players.get(PlayerId(number)).is_some()
    });
    player.listen();
    assert!(player.is_in);
    let mover = *server.world().players.get(PlayerId(number)).unwrap();
    (player, mover)
}

#[test]
fn whoever_comes_back_is_where_they_were_unless_something_is_there() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = open_folder(&folder, &pool, rarely());
    load(&mut server, around(chunk(0, 0, 0), 1));
    let (mut walker, begins) = arrive(&mut server, 1);
    let (mut flyer, _) = arrive(&mut server, 2);
    flyer.command(&[5, 0, 0, 0, 0]);
    let quick = Abilities {
        speed: 6.0,
        ..ABILITIES
    };
    let result: Result<_, WriteError> =
        server.transact(|transaction| transaction.set_abilities(PlayerId(1), quick));
    result.unwrap();
    for _ in 0..60 {
        for player in [&mut walker, &mut flyer] {
            player.walk(Input {
                toward: [100, 20],
                ..Input::default()
            });
        }
        server.tick();
    }
    let place = |server: &Server, number| {
        let players = &server.world().players;
        let number = PlayerId(number);
        *players.get(number).or(players.find_away(number)).unwrap()
    };
    let before = [1, 2].map(|number| place(&server, number));
    assert!(before[0].body().at.distance(begins.body().at) > 3.0);
    drop((walker, flyer));
    server.save().unwrap();
    drop(server);

    let mut server = open_folder(&folder, &pool, rarely());
    assert_eq!([1, 2].map(|number| place(&server, number)), before);
    for (number, before) in [1, 2].into_iter().zip(before) {
        let (player, now) = arrive(&mut server, number);
        assert_eq!((now, player.goodbye), (before, None));
        assert!(server.world().players.find_away(PlayerId(number)).is_none());
    }
    // Meanwhile, somebody builds where they were.
    server.tick();
    for mover in before {
        load(&mut server, around(mover.voxel().chunk(), 1));
        set(&mut server, mover.voxel(), STONE);
    }
    server.save().unwrap();
    drop(server);
    let mut server = open_folder(&folder, &pool, rarely());
    let now = [1, 2].map(|number| arrive(&mut server, number));
    assert_eq!(now[0].1.body().at, begins.body().at);
    assert_eq!(*now[0].1.abilities(), quick);
    // They can go through everything.
    assert_eq!(now[1].1, before[1]);
}

#[test]
fn players_are_the_same_whatever_they_are_doing() {
    let mut rng = Rng::new(Seed(8));
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut save = Save::open(&folder.0).unwrap();
    save.create(About {
        seed: Seed(3),
        max_refined: DEFAULT_MAX_REFINED,
        save_all: false,
    });
    let mut world = save.world(&two_mods().0, &ABILITIES).unwrap();
    let mut any = |far: f64| (f64::from(rng.below(1 << 30)) / f64::from(1 << 30) - 0.5) * far;
    let mut three = |far| DVec3::new(any(far), any(far), any(far));
    let expected = (0..200).map(|number| {
        let is = |bit: u32| number >> bit & 1 == 1;
        let mut climb = Climb {
            along_x: is(0),
            edge: 0.0,
            top: 0.0,
        };
        [climb.edge, climb.top, _] = three(1e6).to_array();
        let body = Body {
            at: three(1e8),
            velocity: three(50.0),
            on_ground: is(1),
            crouched: is(2),
            at_edge: is(3),
            button: [
                Button::Free,
                Button::Jumping,
                Button::Reaching,
                Button::Used,
            ][number as usize / 16 % 4],
            climb: is(6).then_some(climb),
        };
        let abilities = Abilities {
            speed: if is(0) { 7.25 } else { ABILITIES.speed },
            flying: is(1).then_some(FLIGHT),
            ..ABILITIES
        };
        let space = SpaceId(number % 3);
        let mover = Mover::new(space, body, abilities).unwrap();
        (PlayerId(u128::from(number) << 64 | 5), mover)
    });
    let expected: Vec<_> = expected.collect();
    for (player, mover) in &expected {
        world.join(*player, *mover);
    }
    let mut server = Server::new(world, rarely(), ABILITIES, |_, _, _| None);
    server.load_with(&pool, save, natural);
    server.save().unwrap();
    drop(server);
    let mut save = Save::open(&folder.0).unwrap();
    let world = save.world(&two_mods().0, &ABILITIES).unwrap();
    let found = world.players.away().map(|(player, mover)| (player, *mover));
    assert_eq!(found.collect::<Vec<_>>(), expected);
}

#[test]
fn what_everybody_can_do_also_changes_for_those_who_are_away() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = open_folder(&folder, &pool, rarely());
    let (mut runner, _) = arrive(&mut server, 1);
    let (mut flyer, _) = arrive(&mut server, 2);
    // One can walk faster, and the other one fly.
    runner.command(&[6, 0, 0, 0, 7]);
    flyer.command(&[5, 0, 0, 0, 0]);
    server.tick();
    drop((runner, flyer));
    server.tick();
    server.save().unwrap();
    let abilities = |server: &Server| {
        let players = &server.world().players;
        [1, 2].map(|number| *players.find_away(PlayerId(number)).unwrap().abilities())
    };
    let [runner, flyer] = abilities(&server);
    assert!(runner.speed > ABILITIES.speed + 1.0 || runner.speed < ABILITIES.speed - 1.0);
    assert!(flyer.flying.is_some());

    drop(server);
    // What they can do when everybody can do this.
    let saved = |usual: &Abilities| {
        let mut save = Save::open(&folder.0).unwrap();
        let world = save.world(&two_mods().0, usual).unwrap();
        let away = world.players.away().map(|(_, mover)| *mover.abilities());
        away.collect::<Vec<_>>()
    };
    let new = Abilities {
        speed: 6.0,
        ..ABILITIES
    };
    let flying = flyer.flying;
    let expected = [new, Abilities { flying, ..new }];
    assert_eq!(saved(&ABILITIES), [runner, flyer]);
    assert_eq!(saved(&new), expected);

    // The same while somebody plays.
    let mut server = open_folder(&folder, &pool, rarely());
    server.set_abilities(new).unwrap();
    assert_eq!(abilities(&server), expected);
    server.save().unwrap();
    drop(server);
    assert_eq!(saved(&new), expected);
}

#[test]
fn whoever_was_in_a_place_that_is_gone_begins_again() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = open_folder(&folder, &pool, rarely());
    let (player, begins) = arrive(&mut server, 1);
    drop(player);
    server.save().unwrap();
    drop(server);
    let mut save = Save::open(&folder.0).unwrap();
    let (content, fields) = two_mods();
    let world = save.world(&content, &ABILITIES).unwrap();
    let far = begins.body().at + DVec3::new(0.0, 100.0, 0.0);
    let mut server = Server::new(world, rarely(), ABILITIES, move |_, _, _| {
        let space = SpaceId::DEFAULT;
        Some(InSpace { space, pos: far })
    });
    server.use_mods(code(&fields)).unwrap();
    server.load_with(&pool, save, |_| {
        Err(Missing::Failed(Failure {
            what: "there is nothing".into(),
            place: "anywhere".into(),
        }))
    });
    let (_, now) = arrive(&mut server, 1);
    assert_eq!(now.body().at, far);
}

/// The same everywhere.
fn uniform(
    material: MaterialId,
) -> impl Fn(InSpace<ChunkPos>) -> Result<Chunk, Missing> + Send + Sync {
    move |_| Ok(Chunk::uniform(material))
}

#[test]
fn a_world_can_keep_all_land_that_somebody_has_seen() {
    let seen = || (0..5).map(|x| chunk(x, 0, 0));
    let new = chunk(9, 0, 0);
    let pool = JobPool::new(1, 1000).unwrap();
    let middle = |InSpace { space, pos }: InSpace<ChunkPos>| InSpace {
        space,
        pos: pos.voxel(LocalPos::new(16, 16, 16).unwrap()),
    };
    // From the beginning, only later, and never.
    for keeps_all in [[true, true], [false, true], [false, false]] {
        let folder = Folder::new();
        for (visit, land) in [STONE, SAND, GLASS].into_iter().enumerate() {
            let mut save = Save::open(&folder.0).unwrap();
            if visit == 0 {
                save.create(About {
                    seed: Seed(3),
                    max_refined: DEFAULT_MAX_REFINED,
                    save_all: keeps_all[0],
                });
            } else if keeps_all[1] && !keeps_all[0] && visit == 1 {
                save.save_all();
            }
            let expected_about = if visit == 0 {
                keeps_all[0]
            } else {
                keeps_all[1]
            };
            assert_eq!(save.about().unwrap().save_all, expected_about);
            let world = save.world(&two_mods().0, &ABILITIES).unwrap();
            let mut server = Server::new(world, rarely(), ABILITIES, |_, _, _| None);
            server.use_mods(code(&two_mods().1)).unwrap();
            server.load_with(&pool, save, uniform(land));
            load(&mut server, seen());
            let first_kept = [STONE, SAND][usize::from(!keeps_all[0])];
            let expected = if keeps_all[1] && visit > 0 {
                first_kept
            } else {
                land
            };
            for at in seen() {
                assert_eq!(
                    material_at(&server, middle(at)),
                    expected,
                    "{visit} {keeps_all:?}"
                );
            }
            load(&mut server, [new]);
            assert_eq!(
                material_at(&server, middle(new)),
                match (visit, keeps_all) {
                    (0, _) | (_, [_, false]) => land,
                    _ => first_kept,
                }
            );
            // The same if the land becomes another one while somebody plays.
            server.generate_anew(uniform(MaterialId::AIR));
            let anew = if server.storage().unwrap().about().unwrap().save_all {
                expected
            } else {
                MaterialId::AIR
            };
            load(&mut server, seen());
            tick_until(&mut server, |server| {
                seen().all(|at| material_at(server, middle(at)) == anew)
            });
            server.save().unwrap();
        }
    }
}

/// What somebody has left in a chunk: what it is made of, one voxel that can be something else, and
/// what a mod remembers about another one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Left {
    whole: MaterialId,
    voxel: MaterialId,
    mark: i64,
}

impl Left {
    fn new(whole: MaterialId) -> Self {
        let voxel = whole;
        Self {
            whole,
            voxel,
            mark: 0,
        }
    }

    fn places(at: InSpace<ChunkPos>) -> [InSpace<VoxelPos>; 3] {
        [[0, 0, 0], [5, 6, 7], [20, 1, 9]].map(|[x, y, z]| InSpace {
            space: at.space,
            pos: at.pos.voxel(LocalPos::new(x, y, z).unwrap()),
        })
    }

    /// `None` if it is not loaded.
    fn find(server: &Server, mark: FieldId, at: InSpace<ChunkPos>) -> Option<Self> {
        let [whole, voxel, marked] = Self::places(at);
        server.world().grid.revision(at)?;
        let mark = server.world().memory.get(mark, Subject::Voxel(marked));
        let Ok(Value::Integer(mark)) = mark else {
            panic!("{mark:?} is no number");
        };
        Some(Self {
            whole: material_at(server, whole),
            voxel: material_at(server, voxel),
            mark: *mark,
        })
    }
}

#[test]
fn chunks_are_as_somebody_has_left_them_wherever_they_were_meanwhile() {
    let threads = (0..4).map(|seed| std::thread::spawn(move || random_chunks(seed)));
    let threads: Vec<_> = threads.collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

fn random_chunks(seed: u64) {
    let mut rng = Rng::new(Seed(seed));
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    // The same places in two spaces.
    let places = (0..4).map(|number| InSpace {
        space: SpaceId(number % 2),
        ..chunk(i64::from(number / 2), 0, 0)
    });
    let places: Vec<_> = places.collect();
    // Those that are missing are as the generator makes them.
    let mut left: BTreeMap<InSpace<ChunkPos>, Left> = BTreeMap::new();
    let mut seen = 0;
    for visit in 0..40 {
        let any = |rng: &mut Rng| MaterialId(1 + rng.below(3) as u16);
        let (land, fields) = (any(&mut rng), two_mods().1);
        let mut save = Save::open(&folder.0).unwrap();
        if visit == 0 {
            save.create(About {
                seed: Seed(0),
                max_refined: DEFAULT_MAX_REFINED,
                save_all: false,
            });
        }
        let world = save.world(&two_mods().0, &ABILITIES).unwrap();
        let settings = Settings {
            save_time: Duration::from_millis([0, 1, 1_000_000][rng.below(3) as usize]),
            max_unloaded: [1, 3, 1_000][rng.below(3) as usize],
            ..rarely()
        };
        let mut server = Server::new(world, settings, ABILITIES, |_, _, _| None);
        let content = two_mods().0;
        server.use_mods(Mods::new(content, []).unwrap()).unwrap();
        server.load_with(&pool, save, uniform(land));
        for step in 0..100 {
            let at = places[rng.below(4) as usize];
            let [_, voxel, marked] = Left::places(at);
            let is_loaded = is_loaded(&server, at);
            match rng.below(8) {
                0 | 1 => {
                    let wanted = places.iter().filter(|_| rng.below(2) == 0);
                    load(&mut server, wanted.copied().collect::<Vec<_>>());
                }
                2 => {
                    let whole = any(&mut rng);
                    server.insert_chunk(at, Chunk::uniform(whole));
                    left.insert(at, Left::new(whole));
                }
                3 => {
                    server.remove_chunk(at);
                    left.remove(&at);
                }
                4 if is_loaded => {
                    let material = any(&mut rng);
                    let result: Result<_, WriteError> =
                        server.transact(|transaction| transaction.set(voxel, material));
                    if result.unwrap() {
                        left.entry(at).or_insert(Left::new(land)).voxel = material;
                    }
                }
                5 if is_loaded => {
                    let (mark, of) = (fields.mark, Subject::Voxel(marked));
                    let more = 1 + i64::from(rng.below(100));
                    let result =
                        server.transact(|transaction| add(transaction, "a", (mark, of), more));
                    result.unwrap();
                    left.entry(at).or_insert(Left::new(land)).mark += more;
                }
                6 if rng.below(4) == 0 => server.save().unwrap(),
                _ => (0..rng.below(4)).for_each(|_| server.tick()),
            }
            assert!(server.broken().is_none(), "{:?}", server.broken());
            for at in &places {
                if let Some(found) = Left::find(&server, fields.mark, *at) {
                    let expected = left.get(at).copied().unwrap_or(Left::new(land));
                    assert_eq!(found, expected, "{at:?} {seed} {visit} {step}");
                    seen += 1;
                } else {
                    assert!(server.world().memory.chunk(*at).is_none());
                }
            }
        }
        server.save().unwrap();
    }
    assert!(seen > 1000, "{seen}");
}

#[test]
fn chunks_that_wait_for_a_save_have_a_limit() {
    const LIMIT: usize = 8;
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let settings = || Settings {
        max_unloaded: LIMIT,
        ..rarely()
    };
    open_folder(&folder, &pool, settings()).save().unwrap();
    // Like a very slow disk.
    let slow = "CREATE TRIGGER slow BEFORE INSERT ON chunks BEGIN
                SELECT count(*) FROM (WITH RECURSIVE numbers(n) AS
                    (SELECT 1 UNION ALL SELECT n + 1 FROM numbers LIMIT 100000)
                    SELECT n FROM numbers); END;";
    tamper(&folder, slow);
    let mut save = Save::open(&folder.0).unwrap();
    save.save_all();
    let mut server = open(save, &pool, settings());
    let all = || (0..40).map(|x| chunk(x, 0, 0));
    let inside = |at: InSpace<ChunkPos>| InSpace {
        space: at.space,
        pos: at.pos.voxel(LocalPos::new(9, 9, 9).unwrap()),
    };
    for at in all() {
        load(&mut server, [at]);
        set(&mut server, inside(at), GLASS);
    }
    let unload_all = |server: &mut Server| {
        load(server, [chunk(0, 1, 0)]);
        tick_until(server, |server| {
            server.world().grid.positions().count() == 1
        });
    };
    unload_all(&mut server);
    // Like a crash.
    drop(server);
    let mut server = open_folder(&folder, &pool, settings());
    load(&mut server, all());
    let lost = all().filter(|at| material_at(&server, inside(*at)) != GLASS);
    let lost = lost.count();
    assert!(lost <= LIMIT, "{lost}");

    // Whatever is in the save already waits for nothing, no matter how it got there.
    for has_changed in [false, true] {
        if has_changed {
            for at in all() {
                load(&mut server, [at]);
                set(&mut server, inside(at), SAND);
            }
            unload_all(&mut server);
        }
        server.save().unwrap();
        let begin = Instant::now();
        unload_all(&mut server);
        for at in all() {
            load(&mut server, [at]);
        }
        let since = begin.elapsed();
        let (age, _) = server.storage().unwrap().last().unwrap();
        assert!(age >= since, "it has been saved again: {has_changed}");
    }
}

/// Does something with the file of a world that nobody plays in.
fn tamper(folder: &Folder, sql: &str) {
    let file = rusqlite::Connection::open(folder.0.join("world.db")).unwrap();
    file.execute_batch(sql).unwrap();
}

/// All chunks as they are in the file.
fn records(folder: &Folder) -> Vec<(Vec<u8>, Vec<u8>)> {
    let file = rusqlite::Connection::open(folder.0.join("world.db")).unwrap();
    let mut all = file
        .prepare("SELECT key, record FROM chunks ORDER BY key")
        .unwrap();
    let all = all.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
    all.unwrap().map(Result::unwrap).collect()
}

/// The server does nothing any more, and whoever is there or comes learns why.
#[track_caller]
fn check_end(server: &mut Server, mut player: Player, reason: &str) {
    player.listen();
    let goodbye = player.goodbye.expect("the server has said goodbye");
    assert!(goodbye.starts_with(reason), "{goodbye}");
    assert_eq!(server.broken().unwrap().to_string(), goodbye);
    assert!(server.save().is_err());
    let time = server.world().time;
    let mut late = Player::new(server, 9);
    for _ in 0..5 {
        server.tick();
    }
    late.listen();
    assert_eq!((late.is_in, late.goodbye), (false, Some(goodbye)));
    assert_eq!(server.world().time, time);
    assert_eq!(server.world().players.iter().count(), 0);
}

#[test]
fn a_world_that_cannot_be_saved_ends_as_it_was_the_last_time() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = open_folder(&folder, &pool, rarely());
    let place = at(1, 2, 3);
    load(&mut server, [chunk(0, 0, 0)]);
    set(&mut server, place, STONE);
    server.save().unwrap();
    let time = server.world().time;
    drop(server);

    let trigger = "CREATE TRIGGER full BEFORE UPDATE ON chunks
                   BEGIN SELECT RAISE(ABORT, 'nothing fits here'); END;";
    tamper(&folder, trigger);
    let mut server = open_folder(
        &folder,
        &pool,
        Settings {
            save_time: Duration::ZERO,
            ..patient()
        },
    );
    load(&mut server, [chunk(0, 0, 0)]);
    let (player, _) = arrive(&mut server, 1);
    set(&mut server, place, GLASS);
    tick_until(&mut server, |server| server.broken().is_some());
    check_end(&mut server, player, "the world cannot be saved: ");
    drop(server);

    tamper(&folder, "DROP TRIGGER full;");
    let mut server = open_folder(&folder, &pool, rarely());
    assert!(server.world().time >= time);
    load(&mut server, [chunk(0, 0, 0)]);
    assert_eq!(material_at(&server, place), STONE);
    set(&mut server, place, GLASS);
    server.save().unwrap();
}

#[test]
fn a_damaged_chunk_ends_the_game_and_stays_as_it_is() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = open_folder(&folder, &pool, rarely());
    let places = [chunk(0, 0, 0), chunk(5, 0, 0)];
    load(&mut server, places);
    for x in [1, 161] {
        set(&mut server, at(x, 2, 3), STONE);
    }
    // Otherwise, mods would still have to hear of them the next time, which loads both chunks.
    let heard = two_mods().1.heard;
    tick_until(&mut server, |server| {
        server.world().memory.get(heard, Subject::World) == Ok(&Value::Integer(2))
    });
    server.save().unwrap();
    drop(server);
    // One bit in the second one.
    tamper(
        &folder,
        "UPDATE chunks SET record = CAST(substr(record, 1, 40)
             || char(unicode(substr(record, 41, 1)) + 1) || substr(record, 42) AS BLOB)
         WHERE key = (SELECT max(key) FROM chunks);",
    );
    let damaged = records(&folder);
    let mut server = open_folder(
        &folder,
        &pool,
        Settings {
            save_time: Duration::ZERO,
            ..patient()
        },
    );
    load(&mut server, [places[0]]);
    let (player, _) = arrive(&mut server, 1);
    server.keep_loaded(places.into());
    tick_until(&mut server, |server| server.broken().is_some());
    assert!(!is_loaded(&server, places[1]));
    check_end(&mut server, player, "the world cannot be loaded: ");
    drop(server);
    assert_eq!(records(&folder), damaged);
}

#[test]
#[should_panic(expected = "there already is a world")]
fn nobody_creates_a_world_over_another_one() {
    let mut save = common::save();
    let about = save.about().cloned().unwrap();
    save.create(about);
}

type Raw = Vec<(Vec<u8>, Vec<u8>)>;

/// All records of a table, without their checksums.
fn raw(database: &Database, table: Table) -> Raw {
    let all = database.reader().all(table).unwrap().into_iter();
    all.map(|(key, record)| (key, record.data)).collect()
}

/// Opens the world after somebody has changed the records of a table. Their checksums are right.
fn open_changed(folder: &Folder, table: Table, change: fn(&mut Raw)) -> Result<Save, String> {
    let mut database = Database::open(&folder.0, 1).unwrap();
    let old = raw(&database, table);
    database.begin(move |records| {
        let mut new = old.clone();
        change(&mut new);
        (old.iter()).try_for_each(|(key, _)| records.remove(table, key))?;
        (new.iter()).try_for_each(|(key, data)| records.put(table, key, data))
    });
    database.wait().unwrap().unwrap();
    drop(database);
    Save::open(&folder.0).map_err(|error| error.to_string())
}

/// As if mods had still to hear of this change: its place, and what was there before.
fn still_waiting(world: &mut Raw, (at, before): ([i64; 3], u16)) {
    let list = postcard::to_stdvec(&vec![(0_u32, at, before)]).unwrap();
    let mut records = world.iter_mut();
    let waiting = records.find(|(key, _)| key == b"waiting").unwrap();
    waiting.1 = zstd::encode_all(&*list, 1).unwrap();
}

#[test]
fn whatever_no_game_would_have_written_is_refused() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = open_folder(&folder, &pool, rarely());
    let _player = arrive(&mut server, 1);
    let score = (two_mods().1.score, Subject::Player(PlayerId(1)));
    let result = server.transact(|transaction| add(transaction, "a", score, 1));
    result.unwrap();
    server.save().unwrap();
    drop(server);
    let file = folder.0.join("world.db");
    let good = fs::read(&file).unwrap();
    let load = |table, change| {
        let mut save = open_changed(&folder, table, change)?;
        let world = save.world(&two_mods().0, &ABILITIES);
        world.map_err(|error| error.to_string())
    };
    assert!(load(Table::Materials, |_| {}).is_ok());
    let check = |what: &str, table, change| {
        fs::write(&file, &good).unwrap();
        let why = load(table, change).map(drop).unwrap_err();
        assert!(why.contains("damaged") && why.contains(what), "{why}");
    };
    let names = "the names of all materials";
    check(names, Table::Materials, |all| {
        let (first, second) = all.split_at_mut(1);
        std::mem::swap(&mut first[0].1, &mut second[0].1);
    });
    check(names, Table::Materials, |all| all[1].1.push(0));
    check("number 1 of Materials", Table::Materials, |all| {
        all.remove(1);
    });
    check("number 0 of Fields", Table::Fields, |all| {
        all.remove(0);
    });
    let remembers = "what mods remember";
    check(remembers, Table::Values, |all| _ = all[0].0.pop());
    check(remembers, Table::Values, |all| all[0].0 = vec![1, 2, 3]);
    check("a player", Table::Players, |all| _ = all[0].0.pop());
    check("a player", Table::Players, |all| {
        // The first number after the space.
        all[0].1[1..9].copy_from_slice(&f64::MAX.to_le_bytes());
    });
    // Neither this place nor this material exists.
    let change = "still have to hear of";
    check(change, Table::World, |all| {
        still_waiting(all, ([i64::MAX, 0, 0], 0))
    });
    check(change, Table::World, |all| {
        still_waiting(all, ([0, 0, 0], 4))
    });
    fs::write(&file, &good).unwrap();
    let possible = |all: &mut Raw| still_waiting(all, ([0, 0, 0], 3));
    assert!(load(Table::World, possible).is_ok());

    // As if there had been another format before the first one.
    fs::write(&file, &good).unwrap();
    let database = Database::open(&folder.0, 1).unwrap();
    let all = Table::ALL.map(|table| (table, raw(&database, table)));
    let other = Folder::new();
    let mut database = Database::open(&other.0, 0).unwrap();
    database.begin(move |records| {
        let mut all = (all.iter()).flat_map(|(table, all)| all.iter().map(move |one| (table, one)));
        all.try_for_each(|(table, (key, data))| records.put(*table, key, data))
    });
    database.wait().unwrap().unwrap();
    drop(database);
    let why = Save::open(&other.0).map(drop).unwrap_err().to_string();
    assert!(why.contains("damaged"), "{why}");
}

/// One mod in this world or a new one, whose land consists of this material. Nothing changes by
/// itself, and `heard` gets all changes that the mod hears of.
fn open_with(
    mut save: Save,
    pool: &JobPool,
    one: Source,
    land: MaterialId,
    heard: &Heard<Change>,
) -> Server {
    let about = save.about().cloned().unwrap_or(About {
        seed: Seed(0),
        max_refined: DEFAULT_MAX_REFINED,
        save_all: false,
    });
    if save.about().is_none() {
        save.create(about);
    }
    let content = Content::resolve(vec![one]).unwrap();
    let content = Arc::new(content.continuing(save.numbers()).unwrap());
    let world = save.world(&content, &ABILITIES).unwrap();
    let mut server = Server::new(world, rarely(), ABILITIES, |_, _, _| None);
    let heard = heard.clone();
    let listener = listener(move |change, _| {
        heard.add(change);
        Ok(())
    });
    server.use_mods(mods_with(content, vec![listener])).unwrap();
    server.load_with(pool, save, uniform(land));
    server
}

#[test]
fn mods_hear_of_materials_by_the_names_that_they_have_now() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let heard = Heard::new();
    let two = material("new", true) + &material("old", true);
    let save = Save::open(&folder.0).unwrap();
    let mut server = open_with(save, &pool, source("a", "", &two), MaterialId::AIR, &heard);
    server.save().unwrap();
    drop(server);
    let old = |all: &mut Raw| still_waiting(all, ([1, 2, 3], 2));
    let save = open_changed(&folder, Table::World, old).unwrap();
    let names = save.numbers().materials.iter().map(|one| one.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["engine:air", "a:new", "a:old"]);
    let one = material("new", true) + "[renamed.material]\nold = \"new\"\n";
    let mut server = open_with(save, &pool, source("a", "", &one), MaterialId::AIR, &heard);
    let mut changes = vec![];
    tick_until(&mut server, |_| {
        changes.extend(heard.take());
        !changes.is_empty()
    });
    let change = Change {
        at: at(1, 2, 3),
        before: MaterialId(1),
    };
    assert_eq!(changes, [change]);
}

/// The state of a voxel is gone with its material, but not if only the name is another one.
#[test]
fn a_refined_voxel_loses_its_state_if_it_becomes_one_of_its_parts() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let [new, old, rock] = [1, 2, 3].map(MaterialId);
    let mark = state("voxel.mark", "count", "integer", "0");
    let some = |names: &[&str]| -> String {
        let materials = names.iter().map(|name| material(name, true));
        materials.chain([mark.clone()]).collect()
    };
    let all = source("a", "", &some(&["new", "old", "rock"]));
    let save = Save::open(&folder.0).unwrap();
    let mut server = open_with(save, &pool, all, old, &Heard::new());
    let chunks = [chunk(0, 0, 0), chunk(1, 0, 0)];
    load(&mut server, chunks);
    let [refined, whole] = [at(1, 2, 3), at(33, 2, 3)];
    let mark = server.world().memory.find(Owner::Voxel, "a:mark", "count");
    let mark = mark.unwrap();
    let mut brick = Brick::filled(new);
    brick.set(MicroPos::from_index(9).unwrap(), old);
    let result = server.transact(|transaction| -> Result<(), Fault> {
        transaction.set(refined, rock)?;
        transaction.set(whole, old)?;
        for at in [refined, whole] {
            add(transaction, "a", (mark, Subject::Voxel(at)), 5)?;
        }
        transaction.set_brick(refined, rock, brick)?;
        Ok(())
    });
    result.unwrap();
    let marks = |server: &Server| {
        [refined, whole].map(|at| {
            let mark = server.world().memory.get(mark, Subject::Voxel(at));
            mark.unwrap().clone()
        })
    };
    assert_eq!(marks(&server), [5, 5].map(Value::Integer));
    server.save().unwrap();
    drop(server);

    let renamed = "[renamed.material]\nold = \"new\"\n";
    let fewer = source("a", "", &(some(&["new", "rock"]) + renamed));
    let save = Save::open(&folder.0).unwrap();
    let mut server = open_with(save, &pool, fewer, old, &Heard::new());
    load(&mut server, chunks);
    for at in [refined, whole] {
        let found = server.world().grid.cell(at).unwrap().solid;
        assert!(matches!(found, Solid::Whole(material) if material == new));
    }
    assert_eq!(marks(&server), [0, 5].map(Value::Integer));
    let has_state = chunks.map(|at| server.world().memory.chunk(at).is_some());
    assert_eq!(has_state, [false, true]);
    // Its generator still makes the old one.
    load(&mut server, [chunk(2, 0, 0)]);
    assert_eq!(material_at(&server, at(64, 2, 3)), new);
}

#[test]
fn every_kind_of_value_comes_back() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let kinds = [
        ("bool", "default = false"),
        ("integer", "default = 0"),
        ("number", "default = 0.0"),
        ("text", "default = \"\""),
        ("choice", "default = \"low\"\nchoices = [\"low\", \"high\"]"),
        ("material", "default = \"a:other\""),
        ("bytes", ""),
    ];
    let values = [
        Value::Bool(true),
        Value::Integer(i64::MIN),
        Value::Number(-0.1),
        Value::Text("\u{e4}\n".into()),
        Value::Choice("high".into()),
        Value::Material("a:m".parse().unwrap()),
        Value::Bytes([0, 255].into()),
    ];
    let player = PlayerId(7);
    let owners = [
        ("world", Owner::World, Subject::World),
        ("player", Owner::Player, Subject::Player(player)),
        ("voxel", Owner::Voxel, Subject::Voxel(at(1, 2, 3))),
    ];
    let mut data = material("m", true) + &material("other", true);
    for (owner, ..) in owners {
        data += &format!("[state.{owner}.all]\nversion = 1\n");
        for (kind, rest) in kinds {
            data += &format!("[state.{owner}.all.fields.{kind}]\ntype = \"{kind}\"\n");
            // Nobody else knows what bytes mean, so nothing else can be said about them.
            if !rest.is_empty() {
                data += &format!("{rest}\nvisible = \"server\"\n");
            }
        }
    }
    for is_new in [true, false] {
        let mut save = Save::open(&folder.0).unwrap();
        if is_new {
            save.create(About {
                seed: Seed(3),
                max_refined: DEFAULT_MAX_REFINED,
                save_all: false,
            });
        }
        let content = Content::resolve(vec![source("a", "", &data)]).unwrap();
        let content = Arc::new(content.continuing(save.numbers()).unwrap());
        let mut world = save.world(&content, &ABILITIES).unwrap();
        if is_new {
            let mover = Mover::new(SpaceId::DEFAULT, Body::new(DVec3::ZERO), ABILITIES);
            world.join(player, mover.unwrap());
        }
        let mut server = Server::new(world, rarely(), ABILITIES, |_, _, _| None);
        server.use_mods(Mods::new(content, []).unwrap()).unwrap();
        server.load_with(&pool, save, uniform(MaterialId::AIR));
        load(&mut server, [chunk(0, 0, 0)]);
        for (_, owner, subject) in owners {
            for ((kind, _), value) in kinds.iter().zip(&values) {
                let field = server.world().memory.find(owner, "a:all", kind).unwrap();
                if is_new {
                    let result: Result<_, WriteError> = server.transact(|transaction| {
                        transaction.remember("a", field, subject, value.clone())
                    });
                    result.unwrap();
                }
                assert_eq!(server.world().memory.get(field, subject), Ok(value));
            }
        }
        server.save().unwrap();
    }
}

#[test]
fn a_world_has_its_own_limit_for_refined_voxels() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut brick = Brick::filled(MaterialId(1));
    brick.set(MicroPos::from_index(9).unwrap(), MaterialId::AIR);
    let mut save = Save::open(&folder.0).unwrap();
    save.create(About {
        seed: Seed(3),
        max_refined: 2,
        save_all: false,
    });
    let mods = source("a", "", &material("m", true));
    let mut server = open_with(save, &pool, mods.clone(), MaterialId::AIR, &Heard::new());
    let place = chunk(0, 0, 0);
    let refine = |server: &mut Server, x: i64| -> Result<bool, WriteError> {
        server.transact(|transaction| {
            transaction.set_brick(at(x, 0, 0), MaterialId(1), brick.clone())
        })
    };
    load(&mut server, [place]);
    assert_eq!([0, 1].map(|x| refine(&mut server, x)), [Ok(true), Ok(true)]);
    server.save().unwrap();
    drop(server);
    let save = Save::open(&folder.0).unwrap();
    let mut server = open_with(save, &pool, mods, MaterialId::AIR, &Heard::new());
    load(&mut server, [place]);
    let expected = EditError::TooManyRefined {
        chunk: place,
        limit: 2,
    };
    assert_eq!(refine(&mut server, 2), Err(WriteError::Edit(expected)));
}

#[test]
fn what_happens_before_the_world_is_loaded_is_told_after_what_was_still_waiting() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    open_folder(&folder, &pool, rarely()).save().unwrap();
    let old = |all: &mut Raw| still_waiting(all, ([1, 2, 3], STONE.0));
    let mut save = open_changed(&folder, Table::World, old).unwrap();
    let content = two_mods().0;
    let world = save.world(&content, &ABILITIES).unwrap();
    let mut server = Server::new(world, rarely(), ABILITIES, |_, _, _| None);
    let heard = Heard::new();
    let list = heard.clone();
    let listener = listener(move |change, _| {
        list.add(change);
        Ok(())
    });
    server.use_mods(mods_with(content, vec![listener])).unwrap();
    server.insert_chunk(chunk(5, 0, 0), Chunk::uniform(GLASS));
    set(&mut server, at(165, 0, 0), SAND);
    server.load_with(&pool, save, natural);
    let mut changes = vec![];
    tick_until(&mut server, |_| {
        changes.extend(heard.take());
        changes.len() == 2
    });
    let changes = changes.iter().map(|change| (change.at, change.before));
    let expected = [(at(1, 2, 3), STONE), (at(165, 0, 0), GLASS)];
    assert_eq!(changes.collect::<Vec<_>>(), expected);
}

#[test]
fn the_save_knows_what_mods_and_materials_are_like_now() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    for (version, solid) in [("1.0.0", true), ("1.0.0", false), ("1.2.0", true)] {
        let save = Save::open(&folder.0).unwrap();
        let mut ice = source("a", "", &material("ice", solid));
        let manifest = ice.files.get_mut("mod.toml").unwrap();
        *manifest = manifest.replace("1.0.0", version);
        let mut server = open_with(save, &pool, ice, MaterialId::AIR, &Heard::new());
        server.save().unwrap();
        drop(server);
        let save = Save::open(&folder.0).unwrap();
        assert_eq!(save.numbers().materials[1].solid, solid);
        assert_eq!(save.mods()[0].version, version);
    }
}

#[test]
fn nothing_is_left_of_old_land() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let two = old_land();
    let mut one = two.clone();
    one.generators.remove(0);
    for land in [&one, &two, &one] {
        let mut server = open_folder(&folder, &pool, rarely());
        server.save().unwrap();
        drop(server);
        let mut save = Save::open(&folder.0).unwrap();
        save.set_land(land.clone()).unwrap();
        open(save, &pool, rarely()).save().unwrap();
        assert_eq!(Save::open(&folder.0).unwrap().land(), Some(land));
    }
}

#[test]
fn the_copy_has_the_land_with_which_the_world_was_opened() {
    // A mod with this ID makes it.
    let land = |id: &str| {
        let content = Content::resolve(vec![source(id, "", &material("m", true))]);
        let land = Land {
            begins: [0; 3],
            plan: Box::new(|_| 0),
            chunk: Box::new(|_, _| Ok(vec![STONE; LocalPos::COUNT])),
        };
        worldgen(&Arc::new(content.unwrap()), land)
    };
    let made_by = |folder: &Folder| {
        let save = Save::open(&folder.0).unwrap();
        save.land().unwrap().generators[0].mod_id.clone()
    };
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let file = folder.0.join("before_new_land.db");
    for (visit, lands) in [vec!["one"], vec!["two", "three"], vec!["four"]]
        .into_iter()
        .enumerate()
    {
        let mut server = open_folder(&folder, &pool, rarely());
        for id in &lands {
            server.use_land(land(id));
            server.save().unwrap();
        }
        drop(server);
        assert_eq!(made_by(&folder), *lands.last().unwrap());
        let expected = [None, Some("one"), Some("three")][visit];
        assert_eq!(file.exists(), expected.is_some());
        if let Some(expected) = expected {
            // It is a world like any other.
            let copy = Folder::new();
            fs::create_dir_all(&copy.0).unwrap();
            fs::copy(&file, copy.0.join("world.db")).unwrap();
            assert_eq!(made_by(&copy), expected);
        }
    }
}

#[test]
fn new_land_is_there_at_once_except_where_somebody_has_changed_something() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = open_folder(&folder, &pool, rarely());
    load(&mut server, [chunk(0, 9, 0), chunk(1, 9, 0)]);
    let [changed, beside, far] = [at(1, 290, 1), at(2, 290, 1), at(33, 290, 1)];
    set(&mut server, changed, GLASS);
    let before = [beside, far].map(|at| material_at(&server, at));
    assert_eq!(before, [MaterialId::AIR; 2]);
    let land = Land {
        begins: [0; 3],
        plan: Box::new(|_| 0),
        chunk: Box::new(|_, _| Ok(vec![SAND; LocalPos::COUNT])),
    };
    server.use_land(worldgen(&two_mods().0, land));
    tick_until(&mut server, |server| material_at(server, far) == SAND);
    let now = [changed, beside].map(|at| material_at(&server, at));
    assert_eq!(now, [GLASS, MaterialId::AIR]);
}

#[test]
fn a_thread_saves_when_it_ends_but_not_when_it_crashes() {
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let place = at(1, 2, 3);
    for (crashes, material) in [(false, STONE), (true, GLASS)] {
        let mut server = open_folder(&folder, &pool, rarely());
        load(&mut server, [chunk(0, 0, 0)]);
        let thread = ServerThread::start(server);
        thread.between_ticks(move |server| {
            set(server, place, material);
            assert!(!crashes, "this test wants that");
        });
        drop(thread);
        let mut server = open_folder(&folder, &pool, rarely());
        load(&mut server, [chunk(0, 0, 0)]);
        assert_eq!(material_at(&server, place), STONE);
    }
}

// A world from every version

/// Somebody who has been there, and what mods remember about them.
const TRAVELLER: PlayerId = PlayerId(77);
const OLD_TIME: u64 = 5000;

fn old_folder(format: u32) -> PathBuf {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    tests.join(format!("worlds/{format}"))
}

fn old_about() -> About {
    About {
        seed: Seed(123_456_789),
        max_refined: 100,
        save_all: true,
    }
}

fn old_land() -> StoredWorldgen {
    let name = |name: &str| name.to_owned();
    let mut asked = vec![
        Asked::Material(name("a:stone"), Ok(STONE)),
        Asked::Material(name("nothing"), Err(name("there is no such material"))),
        Asked::Mod(name("b"), Ok(true)),
        Asked::Mod(name("x"), Err(name("nobody has said so"))),
        Asked::Property(name("a:x"), PlainKind::Text, Err(name("it is unknown"))),
    ];
    let values = [
        (PlainKind::Bool, Plain::Bool(true)),
        (PlainKind::Integer, Plain::Integer(i64::MIN)),
        (PlainKind::Number, Plain::Number(-0.1)),
        (PlainKind::Text, Plain::Text("Grüße".into())),
        (PlainKind::Material, Plain::Material(SAND)),
        (PlainKind::Color, Plain::Color([1, 2, 255])),
        (PlainKind::Bytes, Plain::Bytes([0, 255, 7].into())),
    ];
    let values = values.into_iter().zip(0..);
    asked.extend(values.map(|((kind, value), number)| {
        Asked::Property(format!("b:p{number}"), kind, Ok(vec![None, Some(value)]))
    }));
    let one = |mod_id: &str, code: &[u8], asked: &[Asked]| StoredGenerator {
        mod_id: name(mod_id),
        code: code.into(),
        asked: asked.into(),
    };
    StoredWorldgen {
        materials: 3,
        generators: vec![one("a", b"the first", &asked), one("b", b"another", &[])],
    }
}

/// Everything that is special about the world that [`write_the_world_of_this_format`] has
/// written.
#[track_caller]
fn check_old_world(folder: &Folder, pool: &JobPool) {
    let save = Save::open(&folder.0).unwrap();
    assert_eq!(save.about(), Some(&old_about()));
    assert_eq!(save.land(), Some(&old_land()));
    let used = [("a", "1.0.0"), ("b", "1.0.0")].map(|(id, version)| UsedMod {
        id: id.into(),
        version: version.into(),
    });
    assert_eq!(save.mods(), used);
    let names = save.numbers().materials.iter().map(|one| one.name.as_str());
    let names: Vec<_> = names.collect();
    assert_eq!(names, ["engine:air", "a:glass", "a:sand", "a:stone"]);

    let mut server = open(save, pool, rarely());
    let fields = two_mods().1;
    assert_eq!(server.world().time, WorldTime(OLD_TIME));
    let traveller = *server.world().players.find_away(TRAVELLER).unwrap();
    assert_eq!(traveller.body().at, DVec3::new(100.5, 60.25, -7.0));
    assert_eq!(traveller.abilities().flying, Some(FLIGHT));
    let get = |server: &Server, field, of| server.world().memory.get(field, of).cloned();
    let score = get(&server, fields.score, Subject::Player(TRAVELLER));
    assert_eq!(score, Ok(Value::Integer(-5)));

    load(&mut server, around(chunk(0, 0, 0), 1));
    assert_eq!(material_at(&server, at(1, 2, 3)), GLASS);
    let mark = get(&server, fields.mark, Subject::Voxel(at(1, 2, 3)));
    assert_eq!(mark, Ok(Value::Integer(1 << 40)));
    let label = get(&server, fields.label, Subject::Voxel(at(1, 2, 3)));
    assert_eq!(label, Ok(Value::Text("Grüße".into())));
    let cell = server.world().grid.cell(at(4, 5, 6)).unwrap();
    let Solid::Refined { parent, brick } = cell.solid else {
        panic!("it is refined");
    };
    assert_eq!(parent, STONE);
    let micro = |index| brick.get(MicroPos::from_index(index).unwrap());
    assert_eq!([micro(0), micro(1), micro(4095)], [STONE, SAND, STONE]);
    let water = Fluid {
        material: SAND,
        state: 200,
    };
    let cell = server.world().grid.cell(at(7, 7, 7)).unwrap();
    assert_eq!(cell.fluid, Some(water));
    // Mods only hear now of the last changes, and then, the sand falls down to the ground.
    tick_until(&mut server, |server| {
        material_at(server, at(9, 0, 9)) == SAND
    });
    let mark = get(&server, fields.mark, Subject::Voxel(at(9, 0, 9)));
    assert_eq!(mark, Ok(Value::Integer(3)));
}

const FLIGHT: Flight = Flight {
    speed: 12.5,
    sprint_speed: 40.0,
};

/// Only for a new format. The old ones have to stay as they are.
#[test]
#[ignore = "writes the file that the test after this one reads"]
fn write_the_world_of_this_format() {
    let folder = Folder(old_folder(1));
    let _ = fs::remove_dir_all(&folder.0);
    let pool = JobPool::new(1, 1000).unwrap();
    let mut save = Save::open(&folder.0).unwrap();
    save.create(old_about());
    save.set_land(old_land()).unwrap();
    let mut server = open(save, &pool, rarely());
    load(&mut server, around(chunk(0, 0, 0), 1));
    let (mut traveller, _) = arrive(&mut server, TRAVELLER.0);
    let fields = two_mods().1;
    let result: Result<(), Fault> = server.transact(|transaction| {
        transaction.set(at(1, 2, 3), GLASS)?;
        let of = Subject::Voxel(at(1, 2, 3));
        transaction.remember("a", fields.mark, of, Value::Integer(1 << 40))?;
        transaction.remember("a", fields.label, of, Value::Text("Grüße".into()))?;
        transaction.set(at(4, 5, 6), STONE)?;
        transaction.set_micro(at(4, 5, 6), MicroPos::from_index(1).unwrap(), SAND)?;
        let water = Fluid {
            material: SAND,
            state: 200,
        };
        transaction.set_fluid(at(7, 7, 7), Some(water))?;
        let of = Subject::Player(TRAVELLER);
        transaction.remember("a", fields.score, of, Value::Integer(-5))?;
        Ok(())
    });
    result.unwrap();
    let result: Result<(), Fault> = server.transact(|transaction| {
        let abilities = Abilities {
            flying: Some(FLIGHT),
            ..ABILITIES
        };
        transaction.set_abilities(TRAVELLER, abilities)?;
        let (space, pos) = (SpaceId::DEFAULT, DVec3::new(100.5, 60.25, -7.0));
        transaction.move_player(TRAVELLER, InSpace { space, pos })?;
        Ok(())
    });
    result.unwrap();
    traveller.listen();
    drop(traveller);
    while server.world().time.0 < OLD_TIME {
        server.tick();
    }
    // Nobody has heard of this.
    set(&mut server, at(9, 3, 9), SAND);
    server.save().unwrap();
    drop(server);
    fs::remove_file(folder.0.join("lock")).unwrap();
    // It stays.
    std::mem::forget(folder);
}

#[test]
fn worlds_of_all_versions_can_be_opened() {
    let pool = JobPool::new(1, 1000).unwrap();
    for format in 1..=1 {
        let folder = Folder::new();
        fs::create_dir_all(&folder.0).unwrap();
        let from = old_folder(format).join("world.db");
        fs::copy(from, folder.0.join("world.db")).unwrap();
        check_old_world(&folder, &pool);
    }
}
