//! Kills a game that saves nonstop, again and again. Everything in its save has to be from the
//! same moment.

mod common;

use std::{
    collections::BTreeSet,
    env,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use glam::DVec3;
use hs_core::{
    id::PlayerId,
    jobs::JobPool,
    pos::{ChunkPos, InSpace, LocalPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_mod::{Content, FieldId, Owner, Value};
use hs_net::{
    clock::Clock,
    connection::{Connection, Kind},
    memory::{Link, pair},
    message::{self, ToServer, VERSION},
};
use hs_server::{About, Fault, Mods, Save, Server, Settings, Subject};
use hs_sim::movement::{Abilities, Flight};
use hs_world::{chunk::Chunk, grid::DEFAULT_MAX_REFINED, material::MaterialId};

use common::{ABILITIES, Folder, chunk, material, middle, patient, source, state};

const GLASS: MaterialId = MaterialId(1);
const STONE: MaterialId = MaterialId(2);

const PLAYER: PlayerId = PlayerId(5);

/// Chunks that are always loaded.
const NEAR: i64 = 4;
/// Others are only there now and then, one at a time.
const FAR: usize = 6;

/// How the parent tells the child where its world is.
const FOLDER: &str = "HEARTSTEAD_KILLED_FOLDER";

struct Fields {
    /// Which tick this was.
    count: FieldId,
    score: FieldId,
    mark: FieldId,
    /// The last mark in each of the chunks that are far away.
    far: Vec<FieldId>,
}

fn content() -> (Arc<Content>, Fields) {
    let far = (0..FAR).map(|number| state(&format!("world.far{number}"), "count", "integer", "0"));
    let data = [
        material("glass", false),
        material("stone", true),
        state("world.all", "count", "integer", "0"),
        state("player.each", "score", "integer", "0"),
        state("voxel.mark", "count", "integer", "0"),
        far.collect(),
    ];
    let content = Content::resolve(vec![source("a", "", &data.concat())]).unwrap();
    assert_eq!(content.find("a:stone"), Some(STONE));
    let find = |owner, state: &str| {
        let name = if owner == Owner::Player {
            "score"
        } else {
            "count"
        };
        content.find_field(owner, state, name).unwrap()
    };
    let far = (0..FAR).map(|number| find(Owner::World, &format!("a:far{number}")));
    let fields = Fields {
        count: find(Owner::World, "a:all"),
        score: find(Owner::Player, "a:each"),
        mark: find(Owner::Voxel, "a:mark"),
        far: far.collect(),
    };
    (Arc::new(content), fields)
}

fn open(folder: &Path, pool: &JobPool, settings: Settings) -> Server {
    let mut save = Save::open(folder).unwrap();
    if save.about().is_none() {
        save.create(About {
            seed: Seed(0),
            max_refined: DEFAULT_MAX_REFINED,
            save_all: false,
        });
    }
    let content = content().0;
    let world = save.world(&content, &ABILITIES).unwrap();
    let place = |_, _: &_, _: &_| Some(middle(chunk(0)));
    let mut server = Server::new(world, settings, ABILITIES, place);
    server.use_mods(Mods::new(content, []).unwrap()).unwrap();
    server.load_with(pool, save, |_| Ok(Chunk::uniform(GLASS)));
    server
}

fn inside(at: InSpace<ChunkPos>, x: u8) -> InSpace<VoxelPos> {
    InSpace {
        space: at.space,
        pos: at.pos.voxel(LocalPos::new(x, 3, 3).unwrap()),
    }
}

fn near() -> BTreeSet<InSpace<ChunkPos>> {
    (0..NEAR).map(chunk).collect()
}

fn far(number: usize) -> InSpace<ChunkPos> {
    chunk(100 + number as i64 * 10)
}

fn is_loaded(server: &Server, at: InSpace<ChunkPos>) -> bool {
    server.world().grid.revision(at).is_some()
}

#[track_caller]
fn tick_until(server: &mut Server, done: impl Fn(&Server) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(server) {
        assert!(Instant::now() < end, "it takes too long");
        server.tick();
        thread::sleep(Duration::from_micros(50));
    }
}

/// The game that is killed. In every tick, it writes the number of the tick to many places.
#[test]
#[ignore = "only the other test starts this, as a program of its own"]
fn child() {
    let Some(folder) = env::var_os(FOLDER) else {
        return;
    };
    let pool = JobPool::new(1, 1000).unwrap();
    let settings = Settings {
        save_time: Duration::ZERO,
        max_unloaded: 4,
        keep_chunks: 0,
        ..patient()
    };
    let mut server = open(Path::new(&folder), &pool, settings);
    let fields = content().1;
    let (mut player, theirs) = pair(&Clock::real(), Link::default());
    server.connect(Box::new(theirs));
    let hello = ToServer::Hello {
        version: VERSION,
        player: PLAYER,
    };
    player.send(Kind::Reliable, message::write(&hello)).unwrap();
    server.keep_loaded(near());
    tick_until(&mut server, |server| {
        let is_there = server.world().players.get(PLAYER).is_some();
        is_there && near().iter().all(|at| is_loaded(server, *at))
    });
    let mut is_ready = false;
    for round in 0..usize::MAX {
        let far_number = round / 5 % FAR;
        let mut loaded = near();
        loaded.insert(far(far_number));
        server.keep_loaded(loaded);
        // At the end of this tick, the world has this time.
        let count = server.world().time.0 as i64 + 1;
        let is_far_there = is_loaded(&server, far(far_number));
        let result: Result<(), Fault> = server.transact(|transaction| {
            let value = || Value::Integer(count);
            let mut remember = |field, of| transaction.remember("a", field, of, value());
            remember(fields.count, Subject::World)?;
            remember(fields.score, Subject::Player(PLAYER))?;
            let mut chunks = near();
            if is_far_there {
                remember(fields.far[far_number], Subject::World)?;
                chunks.insert(far(far_number));
            }
            for at in chunks {
                transaction.remember("a", fields.mark, Subject::Voxel(inside(at, 20)), value())?;
                for bit in 0..16 {
                    let material = if count >> bit & 1 == 1 { STONE } else { GLASS };
                    transaction.set(inside(at, bit), material)?;
                }
            }
            transaction.set_abilities(PLAYER, flying())?;
            let space = SpaceId::DEFAULT;
            transaction.move_player(
                PLAYER,
                InSpace {
                    space,
                    pos: place(count),
                },
            )?;
            Ok(())
        });
        result.unwrap();
        server.tick();
        if !is_ready {
            server.save().unwrap();
            println!("ready");
            is_ready = true;
        }
    }
}

/// Whoever flies does not fall while nobody plays.
fn flying() -> Abilities {
    Abilities {
        flying: Some(Flight {
            speed: 1.0,
            sprint_speed: 1.0,
        }),
        ..ABILITIES
    }
}

fn place(count: i64) -> DVec3 {
    DVec3::new(0.5, 100.0 + count as f64, 0.5)
}

/// Which tick everything in this world is from.
#[track_caller]
fn check(folder: &Path, pool: &JobPool) -> i64 {
    let settings = Settings {
        // Only once.
        save_time: Duration::from_secs(1_000_000),
        ..patient()
    };
    let mut server = open(folder, pool, settings);
    let fields = content().1;
    let number = |server: &Server, field, of| match server.world().memory.get(field, of) {
        Ok(Value::Integer(number)) => *number,
        other => panic!("{other:?} is no number"),
    };
    let count = server.world().time.0 as i64;
    assert_eq!(number(&server, fields.count, Subject::World), count);
    assert_eq!(
        number(&server, fields.score, Subject::Player(PLAYER)),
        count
    );
    let player = server.world().players.find_away(PLAYER).unwrap();
    assert_eq!(
        (player.body().at, *player.abilities()),
        (place(count), flying())
    );

    let mut expected: Vec<_> = near().into_iter().map(|at| (at, count)).collect();
    for (index, field) in fields.far.iter().enumerate() {
        expected.push((far(index), number(&server, *field, Subject::World)));
    }
    server.keep_loaded(expected.iter().map(|(at, _)| *at).collect());
    tick_until(&mut server, |server| {
        expected.iter().all(|(at, _)| is_loaded(server, *at))
    });
    for (at, count) in expected {
        let mark = number(&server, fields.mark, Subject::Voxel(inside(at, 20)));
        let bits = (0..16).filter(|bit| {
            let cell = server.world().grid.cell(inside(at, *bit)).unwrap();
            cell.solid.material() == STONE
        });
        let bits: i64 = bits.map(|bit| 1 << bit).sum();
        assert_eq!((mark, bits), (count, count), "{at:?}");
    }
    count
}

#[test]
fn whenever_it_is_killed_everything_is_from_the_same_moment() {
    let threads = (0..4).map(|seed| thread::spawn(move || kill_again_and_again(seed)));
    let threads: Vec<_> = threads.collect();
    threads
        .into_iter()
        .for_each(|thread| thread.join().unwrap());
}

fn kill_again_and_again(seed: u64) {
    let mut rng = Rng::new(Seed(seed));
    let folder = Folder::new();
    let pool = JobPool::new(1, 1000).unwrap();
    let mut last = 0;
    for _ in 0..25 {
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["child", "--exact", "--ignored", "--nocapture"])
            .env(FOLDER, &folder.0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let is_ready = lines.any(|line| line.unwrap().contains("ready"));
        assert!(is_ready, "it has ended on its own");
        thread::sleep(Duration::from_micros(rng.below(30_000).into()));
        child.kill().unwrap();
        child.wait().unwrap();
        let now = check(&folder.0, &pool);
        assert!(now > last, "{last} {now}");
        last = now;
    }
}
