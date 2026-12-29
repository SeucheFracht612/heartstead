//! Two clients and a server, connected by bad networks.
//!
//! After every single update, each chunk that a client has must be identical to the one that the
//! server had at that time.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use glam::DVec3;
use hs_client::{Applied, Client};
use hs_core::{
    id::{Name, PlayerId, Revision},
    jobs::JobPool,
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, SpaceId},
    rng::{Rng, Seed},
    time::WorldTime,
};
use hs_net::{
    clock::Clock,
    memory::{Link, pair},
    message::Refusal,
};
use hs_server::{Caller, Failure, Server, Settings, Transaction, World};
use hs_sim::movement::{Abilities, Body, Flight, Mover};
use hs_world::{
    chunk::{Brick, Chunk, Fluid},
    grid::{Grid, Rules, Snapshot},
    material::{MaterialId, Materials},
};

const MS: Duration = Duration::from_millis(1);
const TICK: Duration = Duration::from_nanos(33_333_333);

/// Small, so that chunks often reach it.
const MAX_REFINED: usize = 6;

/// The world reaches this far from its center.
const SIZE: i64 = 3;
const HEIGHT: i64 = 1;

/// Everybody flies, so that they stay where they are.
const ABILITIES: Abilities = Abilities {
    width: 0.625,
    height: 1.75,
    crouched_height: 1.25,
    eyes: 1.625,
    speed: 5.0,
    sprint_speed: 8.0,
    crouch_speed: 2.0,
    ground_acceleration: 60.0,
    air_acceleration: 12.0,
    gravity: 28.0,
    jump_speed: 8.4,
    max_fall: 60.0,
    step: 0.5625,
    mantle: 1.6875,
    mantle_speed: 4.5,
    reach: 5.0,
    flying: Some(Flight {
        speed: 10.0,
        sprint_speed: 50.0,
    }),
};

type At = InSpace<ChunkPos>;

/// The place in the middle of a chunk.
fn middle(at: At) -> InSpace<DVec3> {
    let voxel = at.pos.voxel(LocalPos::new(16, 16, 16).unwrap());
    let pos = [voxel.x(), voxel.y(), voxel.z()].map(|n| n as f64);
    InSpace {
        space: at.space,
        pos: pos.into(),
    }
}

fn random_chunk_pos(rng: &mut Rng) -> At {
    let mut pick = |limit: i64| i64::from(rng.below(2 * limit as u32 + 1)) - limit;
    let pos = ChunkPos::new(pick(SIZE), pick(HEIGHT), pick(SIZE)).unwrap();
    InSpace {
        space: SpaceId(rng.below(10) / 9),
        pos,
    }
}

fn all_chunk_pos() -> Vec<At> {
    let mut all = Vec::new();
    for space in [SpaceId(0), SpaceId(1)] {
        for x in -SIZE..=SIZE {
            for y in -HEIGHT..=HEIGHT {
                for z in -SIZE..=SIZE {
                    let pos = ChunkPos::new(x, y, z).unwrap();
                    all.push(InSpace { space, pos });
                }
            }
        }
    }
    all
}

fn random_material(rng: &mut Rng) -> MaterialId {
    MaterialId(rng.below(7) as u16)
}

fn random_brick(rng: &mut Rng) -> Brick {
    let mut brick = Brick::filled(random_material(rng));
    for _ in 0..rng.below(5) {
        let micro = MicroPos::from_index(rng.below(4096) as usize).unwrap();
        brick.set(micro, random_material(rng));
    }
    brick
}

fn random_chunk(rng: &mut Rng) -> Chunk {
    match rng.below(3) {
        0 => Chunk::uniform(random_material(rng)),
        _ => {
            let kinds = 1 + rng.below(20);
            let solids: Vec<_> = (0..LocalPos::COUNT)
                .map(|index| MaterialId((index as u32 / 1024 * 7 % kinds) as u16))
                .collect();
            Chunk::from_solids(&solids)
        }
    }
}

/// What a client has asked to see.
#[derive(Clone, Copy)]
struct View {
    center: At,
    radius: u8,
    height: u8,
}

/// Brings the player to the chunk that the end of the content names.
fn go(change: &mut Transaction, caller: &Caller, content: &[u8]) -> Result<(), Failure> {
    let Some((_, [space, x, y, z])) = content.split_first_chunk::<8>() else {
        return Err("no place".into());
    };
    let [x, y, z] = [x, y, z].map(|n| i64::from(*n as i8));
    let at = InSpace {
        space: SpaceId((*space).into()),
        pos: ChunkPos::new(x, y, z)?,
    };
    Ok(change.move_player(caller.player, middle(at))?)
}

/// What a command asks for: random changes around a chunk.
fn request(rng: &mut Rng, around: At) -> Vec<u8> {
    let pos = around.pos;
    let mut content = rng.next_u64().to_le_bytes().to_vec();
    content.push(around.space.0 as u8);
    content.extend([pos.x(), pos.y(), pos.z()].map(|coordinate| coordinate as i8 as u8));
    content
}

/// Makes random changes of all kinds in some chunks. Fails now and then, at any point.
fn scribble(transaction: &mut Transaction, _: &Caller, content: &[u8]) -> Result<(), Failure> {
    let (seed, place) = content.split_first_chunk().ok_or("no seed")?;
    let mut rng = Rng::new(Seed(u64::from_le_bytes(*seed)));
    let [space, x, y, z] = *place else {
        return Err("no place".into());
    };
    let mut near = |center: u8| i64::from(center as i8) + i64::from(rng.below(3)) - 1;
    let mut chunks = Vec::new();
    for _ in 0..2 {
        let pos = ChunkPos::new(near(x), near(y), near(z))?;
        let space = SpaceId(space.into());
        chunks.push(InSpace { space, pos });
    }
    // Rarely so many that the chunk is sent whole.
    let many = rng.below(20) == 0;
    let count = if many { 1500 } else { rng.below(30) };
    let fails_at = (rng.below(5) == 0).then(|| rng.below(count + 1));
    for step in 0..count {
        if fails_at == Some(step) {
            return Err("bad luck".into());
        }
        // Few different places, so that some are hit again.
        let local = rng.below(if many { 32_768 } else { 40 });
        let local = LocalPos::from_index(local as usize).unwrap();
        let chunk = chunks[rng.below(2) as usize];
        let at = InSpace {
            space: chunk.space,
            pos: chunk.pos.voxel(local),
        };
        let material = random_material(&mut rng);
        // Unloaded chunks and too many refined voxels are part of the game.
        let _ = match rng.below(5) {
            0 | 1 => transaction.set(at, material),
            2 => {
                let micro = MicroPos::from_index(rng.below(4096) as usize).unwrap();
                transaction.set_micro(at, micro, material)
            }
            3 => transaction.set_brick(at, material, random_brick(&mut rng)),
            _ => {
                let state = rng.below(9) as u8;
                transaction.set_fluid(at, Some(Fluid { material, state }))
            }
        };
    }
    Ok(())
}

/// A client together with everything that is expected of it.
struct Tester {
    client: Client,
    rng: Rng,
    /// What the reports add up to.
    chunks: BTreeSet<At>,
    /// Revisions of the copy and of the original that are known to be the same.
    same: BTreeMap<At, (Revision, Revision)>,
    /// Commands without an answer.
    waiting: VecDeque<u64>,
    view: Option<View>,
    /// Steps for which the client does nothing at all.
    asleep: u32,
    stats: Stats,
}

#[derive(Debug, Default)]
struct Stats {
    updates: usize,
    done: usize,
    failed: usize,
    changed: usize,
    entered: usize,
    left: usize,
    at_limit: usize,
}

/// The world at one time.
type Moment = BTreeMap<At, Snapshot>;

impl Tester {
    fn new(server: &mut Server, clock: &Clock, link: Link, player: u128) -> Self {
        let (ours, theirs) = pair(clock, link);
        server.connect(Box::new(theirs));
        Self {
            client: Client::connect(
                Box::new(ours),
                PlayerId(player),
                Arc::new(Materials::all_solid()),
            ),
            rng: Rng::new(link.seed.derive("tester")),
            chunks: BTreeSet::new(),
            same: BTreeMap::new(),
            waiting: VecDeque::new(),
            view: None,
            asleep: 0,
            stats: Stats::default(),
        }
    }

    fn act(&mut self, name: &Name) {
        let rng = &mut self.rng;
        let view = match self.view {
            Some(view) if rng.below(20) > 0 => view,
            _ => {
                let view = View {
                    center: random_chunk_pos(rng),
                    radius: rng.below(4) as u8,
                    height: rng.below(2) as u8,
                };
                let content = request(rng, view.center);
                match self
                    .client
                    .command(&"test:go".parse().unwrap(), None, content, &[])
                {
                    Ok(sent) => {
                        self.waiting.push_back(sent.number);
                        self.client.look(view.radius, view.height);
                        *self.view.insert(view)
                    }
                    // It is too early, or the connection is full.
                    Err(_) => return,
                }
            }
        };
        for _ in 0..rng.below(4) {
            // A full connection refuses some, which is fine.
            let content = request(rng, view.center);
            if let Ok(sent) = self.client.command(name, None, content, &[]) {
                self.waiting.push_back(sent.number);
            }
        }
        if rng.below(300) == 0 {
            self.asleep = 100;
        }
    }

    fn listen(&mut self, history: &BTreeMap<WorldTime, Moment>, patient: bool) {
        loop {
            let time = self.client.time();
            let Some(applied) = self.client.poll().unwrap() else {
                if patient && self.client.waiting() > 0 {
                    std::thread::yield_now();
                    continue;
                }
                break;
            };
            assert!(applied.time > time, "time has to move on");
            assert_eq!(applied.time, self.client.time());
            self.check(applied, &history[&self.client.time()]);
        }
    }

    fn check(&mut self, applied: Applied, moment: &Moment) {
        let grid = self.client.grid();
        let confirmed = self.client.confirmed().unwrap();
        for at in &applied.left {
            assert!(
                self.chunks.remove(at),
                "{at} left without having been there"
            );
        }
        for change in &applied.changes {
            assert!(self.chunks.contains(&change.at));
            assert_eq!(grid.revision(change.at), Some(change.revision));
        }
        self.chunks.extend(&applied.entered);
        let reported = |at: &At| {
            applied.entered.contains(at) || applied.changes.iter().any(|change| change.at == *at)
        };
        for at in all_chunk_pos() {
            let copy = grid.revision(at);
            assert_eq!(copy.is_some(), self.chunks.contains(&at));
            let Some(copy) = copy else {
                self.same.remove(&at);
                continue;
            };
            let original = moment.get(&at);
            let original = original.unwrap_or_else(|| panic!("the server had unloaded {at}"));
            let before = self.same.insert(at, (copy, original.revision()));
            if before != Some((copy, original.revision())) {
                for grid in [grid, confirmed] {
                    let copy = grid.chunk(at).unwrap();
                    assert!(copy == original.chunk(), "{at} is different");
                }
                // The original can also have changed and changed back. Then the copy stays as it is.
                let changed = before.is_none_or(|(before, _)| before != copy);
                assert_eq!(changed, reported(&at), "wrong report about {at}");
                self.stats.at_limit +=
                    usize::from(original.chunk().refined().count() == MAX_REFINED);
            }
        }
        for answer in &applied.answers {
            assert_eq!(self.waiting.pop_front(), Some(answer.number));
            match &answer.result {
                Ok(()) => self.stats.done += 1,
                Err(Refusal::Failed(_)) => self.stats.failed += 1,
                Err(refusal) => panic!("{refusal}"),
            }
        }
        self.stats.updates += 1;
        self.stats.changed += applied.changes.len();
        self.stats.entered += applied.entered.len();
        self.stats.left += applied.left.len();
    }

    /// Checks that nothing is missing after everything has had time to arrive.
    fn check_complete(&self, grid: &Grid) {
        assert!(
            self.waiting.is_empty(),
            "{} commands got no answer",
            self.waiting.len()
        );
        let view = self.view.unwrap();
        let in_view = |at: &At| {
            let near = |a: i64, b: i64, limit: u8| (a - b).abs() <= limit.into();
            let center = view.center.pos;
            at.space == view.center.space
                && near(at.pos.x(), center.x(), view.radius)
                && near(at.pos.y(), center.y(), view.height)
                && near(at.pos.z(), center.z(), view.radius)
        };
        let expected = all_chunk_pos()
            .into_iter()
            .filter(|at| grid.chunk(*at).is_some());
        let expected: BTreeSet<_> = expected.filter(in_view).collect();
        assert_eq!(self.chunks, expected);
    }
}

fn moment(grid: &Grid) -> Moment {
    let snapshots = all_chunk_pos()
        .into_iter()
        .filter_map(|at| Some((at, grid.snapshot(at)?)));
    snapshots.collect()
}

fn run(seed: u64, steps: u32, link: Link) {
    let pool = JobPool::new(2, 1000).unwrap();
    let seed = Seed(seed);
    let mut rng = Rng::new(seed);
    let clock = Clock::manual();
    let settings = Settings {
        // Both limits should be reached now and then.
        chunk_bytes: 2000,
        change_bytes: 3000,
        chunk_time: Duration::MAX,
        ..Settings::default()
    };
    let world = World::new(Grid::new(Rules::all_solid(MAX_REFINED)));
    let start = InSpace {
        space: SpaceId(0),
        pos: ChunkPos::new(0, 0, 0).unwrap(),
    };
    let mut server = Server::new(world, settings, move |_| {
        let InSpace { space, pos } = middle(start);
        Mover::new(space, Body::new(pos), ABILITIES).unwrap()
    });
    let name: Name = "test:scribble".parse().unwrap();
    server.register(name.clone(), scribble);
    server.register("test:go".parse().unwrap(), go);
    for at in all_chunk_pos() {
        server.insert_chunk(at, random_chunk(&mut rng));
    }
    let mut testers = [1, 2].map(|player| {
        let seed = seed.derive(if player == 1 { "first" } else { "second" });
        let mut tester = Tester::new(&mut server, &clock, Link { seed, ..link }, player);
        // The other one unpacks everything itself.
        if player == 1 {
            tester.client.unpack_with(&pool);
        }
        tester
    });

    let mut history = BTreeMap::new();
    // At the end, everything gets the time to arrive.
    for step in 0..steps + 600 {
        for tester in &mut testers {
            if tester.asleep > 0 {
                tester.asleep -= 1;
                continue;
            }
            // Real time does not pass here, so the background work is slow in comparison.
            tester.listen(&history, step % 4 == 0 || step >= steps);
            if step < steps {
                tester.act(&name);
            }
        }
        if step < steps && rng.below(4) == 0 {
            let at = random_chunk_pos(&mut rng);
            if rng.below(2) == 0 {
                server.remove_chunk(at);
            }
            if rng.below(2) == 0 {
                server.insert_chunk(at, random_chunk(&mut rng));
            }
        }
        server.tick();
        history.insert(server.world().time, moment(&server.world().grid));
        let slowest = testers
            .iter()
            .map(|tester| tester.client.time())
            .min()
            .unwrap();
        history = history.split_off(&slowest);
        clock.advance(TICK);
    }
    for tester in &testers {
        tester.check_complete(&server.world().grid);
        println!("{:?}", tester.stats);
        let stats = &tester.stats;
        let counts = [
            stats.done,
            stats.failed,
            stats.changed,
            stats.entered,
            stats.left,
        ];
        let enough = steps as usize / 8;
        assert!(
            counts.iter().all(|count| *count > enough),
            "too little happened: {stats:?}"
        );
        assert!(
            stats.at_limit > 0,
            "no chunk had as many refined voxels as possible"
        );
    }
}

#[test]
fn copies_stay_exact_on_a_good_network() {
    run(1, 1500, Link::default());
}

#[test]
fn copies_stay_exact_despite_delay() {
    let link = Link {
        delay: 100 * MS,
        ..Link::default()
    };
    run(2, 1500, link);
}

#[test]
fn copies_stay_exact_despite_delay_and_loss() {
    let link = Link {
        delay: 200 * MS,
        jitter: 100 * MS,
        loss: 0.2,
        ..Link::default()
    };
    run(3, 1500, link);
}

#[test]
fn copies_stay_exact_on_a_slow_connection() {
    let link = Link {
        delay: 150 * MS,
        jitter: 50 * MS,
        loss: 0.05,
        capacity: 5000,
        ..Link::default()
    };
    run(4, 1500, link);
}
