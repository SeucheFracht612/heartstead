//! Players who walk, dig, and build at random, on bad networks.
//!
//! Whoever is alone must never notice that there is a server. If players disturb each other,
//! everyone has to agree again as soon as the answers are there.

use std::{
    collections::BTreeMap,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use glam::{DVec3, dvec3};
use hs_client::{Applied, Change, Client, CommandError};
use hs_core::{
    id::{PlayerId, Revision},
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, SpaceId},
    rng::{Rng, Seed},
    time::WorldTime,
};
use hs_net::{
    clock::Clock,
    connection::SendError,
    memory::{Link, pair},
    message::MAX_AHEAD,
};
use hs_server::{Caller, Failure, Server, ServerThread, Settings, Transaction, World};
use hs_sim::movement::{Abilities, Input, Target};
use hs_world::{
    chunk::{Chunk, Solid},
    grid::{ChunkChange, Grid, Rules, Snapshot},
    material::{MaterialId, Materials},
    raycast::{Ray, RayEnd},
    sweep::Aabb,
};

const MS: Duration = Duration::from_millis(1);
/// Two steps of the players, which is one tick.
const TICK: Duration = Duration::from_nanos(33_333_333);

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
    flying: None,
};

/// The world reaches this many chunks from its center.
const SIZE: i64 = 1;
const STONE: MaterialId = MaterialId(1);
/// The only one of the four materials that players can walk through.
const BUSH: MaterialId = MaterialId(4);

fn materials() -> Arc<Materials> {
    Arc::new(Materials::new([true, true, true, false]))
}

/// Small, so that it is reached now and then.
const MAX_REFINED: usize = 60;

type At = InSpace<ChunkPos>;

fn all_chunks(space: SpaceId) -> impl Iterator<Item = At> {
    let range = -SIZE..=SIZE;
    let places = range
        .clone()
        .flat_map(move |x| (-1..=1).flat_map(move |y| (-SIZE..=SIZE).map(move |z| (x, y, z))));
    places.map(move |(x, y, z)| InSpace {
        space,
        pos: ChunkPos::new(x, y, z).unwrap(),
    })
}

/// Hills with steps of one voxel, some pillars, and many bushes.
fn terrain(at: ChunkPos) -> Chunk {
    let solids: Vec<_> = (0..LocalPos::COUNT)
        .map(|index| {
            let pos = at.voxel(LocalPos::from_index(index).unwrap());
            let mut rng = Seed(5).at(pos.x() >> 2, 0, pos.z() >> 2);
            let mut height = i64::from(rng.below(3));
            let mut rng = Seed(6).at(pos.x(), 0, pos.z());
            if rng.below(30) == 0 {
                height += i64::from(rng.below(4));
            }
            let is_solid = pos.y() < height;
            match pos.y() - height {
                _ if is_solid => MaterialId(1 + rng.below(3) as u16),
                0 if rng.below(3) == 0 => BUSH,
                _ => MaterialId::AIR,
            }
        })
        .collect();
    Chunk::from_solids(&solids)
}

/// What a command does: a cube of microvoxels, or whole voxels.
#[derive(Clone, Copy)]
struct Work {
    target: Target,
    /// Microvoxels along each edge, or 0 for a whole voxel.
    size: u8,
    material: MaterialId,
}

impl Work {
    fn content(&self) -> Vec<u8> {
        vec![self.size, self.material.0 as u8]
    }

    fn read(target: Option<Target>, content: &[u8]) -> Self {
        Self {
            target: target.unwrap(),
            size: content[0],
            material: MaterialId(content[1].into()),
        }
    }

    fn changes(&self) -> Vec<Change> {
        let Target { at, micro } = self.target;
        let Some(micro) = micro.filter(|_| self.size > 0) else {
            return vec![Change::Voxel(at, self.material)];
        };
        let start = [micro.x(), micro.y(), micro.z()].map(|n| n / self.size * self.size);
        let edge = 0..self.size;
        let mut changes = vec![];
        for x in edge.clone() {
            for y in edge.clone() {
                for z in edge.clone() {
                    let micro = MicroPos::new(start[0] + x, start[1] + y, start[2] + z);
                    changes.push(Change::Micro(at, micro.unwrap(), self.material));
                }
            }
        }
        changes
    }

    /// The whole voxel, even if less of it changes.
    fn bounds(&self) -> Aabb {
        let pos = self.target.at.pos;
        let min = dvec3(pos.x() as f64, pos.y() as f64, pos.z() as f64);
        Aabb {
            min,
            max: min + 1.0,
        }
    }
}

/// Does what the client has guessed, unless it would lock somebody in.
fn work(change: &mut Transaction, caller: &Caller, content: &[u8]) -> Result<(), Failure> {
    let work = Work::read(caller.target, content);
    let blocks = ![MaterialId::AIR, BUSH].contains(&work.material);
    if blocks
        && change
            .players()
            .are_in(work.target.at.space, &work.bounds())
    {
        return Err("somebody is in the way".into());
    }
    for guess in work.changes() {
        match guess {
            Change::Voxel(at, material) => change.set(at, material)?,
            Change::Micro(at, micro, material) => change.set_micro(at, micro, material)?,
        };
    }
    Ok(())
}

/// Players are either all in the same space, or everyone has their own.
fn server(together: bool) -> Server {
    let world = World::new(Grid::new(Rules {
        max_refined: MAX_REFINED,
        materials: materials(),
    }));
    let spawn = move |PlayerId(player), _: &World, _: &Abilities| {
        let space = SpaceId(if together { 1 } else { player as u32 });
        let x = if together { player as f64 * 3.0 } else { 0.0 };
        let pos = dvec3(x + 0.5, 8.0, 0.5);
        Some(InSpace { space, pos })
    };
    let mut server = Server::new(world, Settings::default(), ABILITIES, spawn);
    server.register("test:work".parse().unwrap(), work);
    for at in spaces(together).into_iter().flat_map(all_chunks) {
        server.insert_chunk(at, terrain(at.pos));
    }
    server
}

fn spaces(together: bool) -> Vec<SpaceId> {
    let count = if together { 1 } else { 3 };
    (1..=count).map(SpaceId).collect()
}

/// Somebody who does whatever comes to their mind.
struct Player {
    id: PlayerId,
    client: Client,
    rng: Rng,
    space: SpaceId,
    input: Input,
    /// Where they look.
    look: DVec3,
    /// How often they were corrected since [`Self::has_arrived`].
    corrections: usize,
    /// In which tick of the server the last one was.
    last_corrected: WorldTime,
    farthest: f64,
    /// What they see, as reported.
    seen: BTreeMap<At, Snapshot>,
    /// Revisions of the confirmed chunks and of the originals that are known to be the same.
    same: BTreeMap<At, (Revision, Revision)>,
    did: Stats,
}

#[derive(Debug, Default)]
struct Stats {
    steps: usize,
    jumps: usize,
    mantled: usize,
    crouched: usize,
    /// By an edge.
    stopped: usize,
    /// Steps that ended in a bush.
    in_bushes: usize,
    commands: usize,
    answered: usize,
    refused: usize,
    highest_unconfirmed: usize,
}

impl Player {
    fn new(server: &mut Server, clock: &Clock, link: Link, id: u32, space: SpaceId) -> Self {
        let link = Link {
            seed: Seed(link.seed.0 + u64::from(id)),
            ..link
        };
        let (ours, theirs) = pair(clock, link);
        server.connect(Box::new(theirs));
        let id = PlayerId(id.into());
        let mut client = Client::connect(Box::new(ours), id, materials());
        client.look(5, 3);
        Self {
            id,
            client,
            rng: Rng::new(link.seed.derive("player")),
            space,
            input: Input::default(),
            look: DVec3::X,
            corrections: 0,
            last_corrected: WorldTime(0),
            farthest: 0.0,
            seen: BTreeMap::new(),
            same: BTreeMap::new(),
            did: Stats::default(),
        }
    }

    /// Whether everything is loaded, and they stand on the ground.
    fn has_arrived(&self) -> bool {
        let grid = self.client.grid();
        let player = self.client.player();
        all_chunks(self.space).all(|at| grid.chunk(at).is_some())
            && player.is_some_and(|player| player.body().on_ground)
    }

    fn listen(&mut self, history: &BTreeMap<WorldTime, Vec<(At, Snapshot)>>) {
        loop {
            let before = self.client.player().map(|player| player.body().at);
            let Some(applied) = self.client.poll().unwrap() else {
                break;
            };
            let confirmed = self.client.confirmed().unwrap();
            for (at, original) in &history[&applied.time] {
                let Some(copy) = confirmed.snapshot(*at) else {
                    continue;
                };
                // Comparing takes a while, so only do it if there is something new.
                let revisions = (copy.revision(), original.revision());
                if self.same.insert(*at, revisions) != Some(revisions) {
                    let same = copy.chunk().same_solids(original.chunk());
                    assert!(same, "{at} is not like on the server");
                }
            }
            let Applied {
                changes,
                entered,
                answers,
                corrected,
                ..
            } = applied;
            if let Some(corrected) = corrected {
                assert_eq!((corrected.space, Some(corrected.pos)), (self.space, before));
                let now = self.client.player().unwrap().body().at;
                self.corrections += 1;
                self.last_corrected = applied.time;
                self.farthest = self.farthest.max(now.distance(corrected.pos));
            }
            self.did.answered += answers.len();
            self.did.refused += answers.iter().filter(|a| a.result.is_err()).count();
            for at in entered {
                let snapshot = self.client.grid().snapshot(at).unwrap();
                self.seen.insert(at, snapshot);
            }
            self.check(&changes);
        }
    }

    /// The report has to list exactly what looks different.
    fn check(&mut self, changes: &[ChunkChange]) {
        let grid = self.client.grid();
        for change in changes {
            assert_eq!(grid.revision(change.at), Some(change.revision));
        }
        for (at, seen) in &mut self.seen {
            let now = grid.snapshot(*at).unwrap();
            if now.revision() == seen.revision() {
                assert!(
                    now.chunk().same_solids(seen.chunk()),
                    "{at} changed secretly"
                );
                continue;
            }
            let change = changes.iter().find(|change| change.at == *at);
            let change = change.expect("a new revision has to be reported");
            let changed: Vec<_> = change.voxels.iter().map(|voxel| voxel.pos).collect();
            for index in 0..LocalPos::COUNT {
                let pos = LocalPos::from_index(index).unwrap();
                let same = match (now.chunk().cell(pos).solid, seen.chunk().cell(pos).solid) {
                    (Solid::Whole(now), Solid::Whole(seen)) => now == seen,
                    (Solid::Refined { brick: now, .. }, Solid::Refined { brick: seen, .. }) => {
                        now == seen
                    }
                    _ => false,
                };
                assert_eq!(changed.contains(&pos), !same, "{at}, {pos:?}");
            }
            *seen = now;
        }
    }

    /// One step, and maybe some work before it.
    fn act(&mut self) {
        let rng = &mut self.rng;
        if rng.below(20) == 0 {
            let mut toward = || rng.below(255) as i8;
            self.input.toward = [toward(), toward()];
            self.input.sprint = rng.below(3) == 0;
            self.input.crouch = rng.below(3) == 0;
            self.input.drop = rng.below(4) == 0;
        }
        if rng.below(15) == 0 {
            let mut turn = || f64::from(rng.unit_f32()) * 2.0 - 1.0;
            self.look = dvec3(turn(), turn() - 0.3, turn());
        }
        // Often held for a while, and often pressed again in the air.
        if rng.below(6) == 0 {
            // Whoever crouches mostly stays on the ground, and gets to its edges.
            self.input.jump = rng.below(if self.input.crouch { 40 } else { 2 }) == 0;
        }
        if rng.below(8) == 0 {
            self.work();
        }
        let before = *self.client.player().unwrap().body();
        if self.client.step(self.input) {
            self.did.steps += 1;
        }
        let after = self.client.player().unwrap().body();
        self.did.jumps += usize::from(before.on_ground && after.velocity.y > 5.0);
        let climbs = after.velocity.y == 0.0 && after.at.y > before.at.y && !before.on_ground;
        self.did.mantled += usize::from(climbs);
        self.did.crouched += usize::from(after.crouched);
        self.did.stopped += usize::from(after.at_edge);
        let feet = self.client.player().unwrap().voxel();
        let feet = self.client.grid().cell(feet).unwrap().solid;
        self.did.in_bushes += usize::from(matches!(feet, Solid::Whole(BUSH)));
        let unconfirmed = self.client.unconfirmed();
        self.did.highest_unconfirmed = self.did.highest_unconfirmed.max(unconfirmed);
    }

    /// Digs or places something where they look.
    fn work(&mut self) {
        let player = *self.client.player().unwrap();
        let Ok(ray) = Ray::new(player.eyes(), self.look, 6.0) else {
            return;
        };
        let grid = self.client.grid();
        let RayEnd::Hit(hit) = grid.raycast(self.space, &ray, |m| m != MaterialId::AIR) else {
            return;
        };
        let space = self.space;
        let rng = &mut self.rng;
        let size = [0, 0, 2, 4, 8][rng.below(5) as usize];
        let places = rng.below(3) == 0;
        let mut voxel = hit.voxel;
        if places {
            let Some(face) = hit.face else { return };
            let [x, y, z] = face.normal();
            let Some(next) = voxel.offset(x, y, z) else {
                return;
            };
            voxel = next;
        }
        let work = Work {
            target: Target {
                at: InSpace { space, pos: voxel },
                micro: (size > 0).then(|| MicroPos::from_index(rng.below(4096) as usize).unwrap()),
            },
            size,
            material: MaterialId(if places { 1 + rng.below(4) as u16 } else { 0 }),
        };
        // They know that this would be refused.
        let blocks = places && work.material != BUSH;
        if blocks && player.bounds().overlaps(&work.bounds()) {
            return;
        }
        let name = "test:work".parse().unwrap();
        let guess = work.changes();
        let target = Some(work.target);
        match self.client.command(&name, target, work.content(), &guess) {
            Ok(sent) => {
                self.did.commands += 1;
                self.check(&sent.changes);
            }
            Err(CommandError::Send(SendError::Full)) => {}
            Err(error) => panic!("{error}"),
        }
    }
}

fn moment(server: &Server, spaces: &[SpaceId]) -> Vec<(At, Snapshot)> {
    let grid = &server.world().grid;
    let all = spaces.iter().flat_map(|space| all_chunks(*space));
    all.filter_map(|at| Some((at, grid.snapshot(at)?)))
        .collect()
}

/// When the computers of all players do nothing at all, and how many steps they make up for at
/// once afterwards.
#[derive(Clone, Copy)]
struct Pause {
    begin: u32,
    end: u32,
    steps: u32,
}

/// Lets some players do what they want for some ticks, and then waits until everything has
/// arrived. `disturb` can do something in each tick.
fn run(
    server: &mut Server,
    link: Link,
    together: bool,
    ticks: u32,
    pause: Option<Pause>,
    mut disturb: impl FnMut(&mut Server, u32),
) -> Vec<Player> {
    let clock = Clock::manual();
    let spaces = spaces(together);
    let mut players: Vec<_> = (1..=3)
        .map(|id| {
            let space = SpaceId(if together { 1 } else { id });
            Player::new(server, &clock, link, id, space)
        })
        .collect();
    let mut history = BTreeMap::new();
    let mut next = |server: &mut Server, players: &mut [Player], acts: Option<u32>| {
        for player in players.iter_mut().filter(|_| acts != Some(0)) {
            player.listen(&history);
            match acts {
                Some(steps) => (0..steps).for_each(|_| player.act()),
                None => (0..2).for_each(|_| _ = player.client.step(Input::default())),
            }
        }
        server.tick();
        history.insert(server.world().time, moment(server, &spaces));
        let slowest = players.iter().map(|player| player.client.time()).min();
        history = history.split_off(&slowest.unwrap());
        clock.advance(TICK);
    };
    let mut waited = 0;
    while !players.iter().all(Player::has_arrived) {
        next(server, &mut players, None);
        waited += 1;
        assert!(waited < 1000, "nobody arrives");
    }
    // Nobody has expected that the ground would arrive so late.
    (0..60).for_each(|_| next(server, &mut players, None));
    for player in &mut players {
        player.corrections = 0;
        player.farthest = 0.0;
    }
    for tick in 0..ticks {
        disturb(server, tick);
        let steps = match pause {
            Some(Pause { begin, end, .. }) if (begin..end).contains(&tick) => 0,
            Some(Pause { end, steps, .. }) if tick == end => 2 + steps,
            _ => 2,
        };
        next(server, &mut players, Some(steps));
    }
    let mut waited = 0;
    while players.iter().any(|p| p.did.answered < p.did.commands) {
        next(server, &mut players, None);
        waited += 1;
        assert!(waited < 3000, "there are commands without an answer");
    }
    // Until everyone is at rest, and the client knows that.
    let ticks = 60 + 2 * (link.delay + link.jitter).div_duration_f32(TICK) as u32;
    (0..ticks).for_each(|_| next(server, &mut players, None));
    for player in &mut players {
        println!(
            "corrected {} times, by up to {:.2} m, {:?}",
            player.corrections, player.farthest, player.did
        );
        let client = &player.client;
        let original = server.world().players.get(player.id);
        let known = client.player().unwrap();
        assert_eq!(original.unwrap().body(), known.body());
        let (shown, confirmed) = (client.grid(), client.confirmed().unwrap());
        for at in all_chunks(player.space) {
            let same = shown.chunk(at) == confirmed.chunk(at);
            assert!(same, "a guess is left in {at}");
            assert_eq!(confirmed.chunk(at), server.world().grid.chunk(at));
        }
    }
    players
}

/// 100 to 120 ms in each direction, and 3% loss.
const BAD: Link = Link {
    delay: Duration::from_millis(100),
    jitter: Duration::from_millis(20),
    loss: 0.03,
    capacity: 1 << 20,
    seed: Seed(1),
};

#[test]
fn whoever_is_alone_is_never_corrected() {
    let mut server = server(false);
    let players = run(&mut server, BAD, false, 1800, None, |_, _| {});
    for player in players {
        assert_eq!(player.corrections, 0, "by up to {} m", player.farthest);
        let did = &player.did;
        let counts = [
            did.jumps,
            did.mantled,
            did.crouched,
            did.in_bushes,
            did.commands,
        ];
        assert_eq!(did.steps, 3600, "nobody ever has to wait");
        assert!(counts.iter().all(|count| *count > 20), "{did:?}");
        assert!(did.stopped > 5, "{did:?}");
        assert!((10..60).contains(&did.highest_unconfirmed), "{did:?}");
    }
}

#[test]
fn players_who_disturb_each_other_agree_in_the_end() {
    let mut server = server(true);
    let mut rng = Rng::new(Seed(9));
    let players = run(&mut server, BAD, true, 1800, None, |server, tick| {
        let player = PlayerId(1 + u128::from(rng.below(3)));
        let near = server.world().players.get(player).unwrap().voxel();
        match tick % 30 {
            // Somebody else digs right under them, or puts something in front of them.
            5 | 15 => {
                let is_hole = rng.below(2) == 0;
                let mut side = || i64::from(rng.below(3)) - 1;
                let place = near
                    .pos
                    .offset(side(), if is_hole { -1 } else { 0 }, side());
                let at = InSpace {
                    pos: place.unwrap(),
                    ..near
                };
                let material = match is_hole {
                    true => [MaterialId::AIR, BUSH][rng.below(2) as usize],
                    false => STONE,
                };
                let done: Result<_, Failure> =
                    server.transact(|change| Ok(change.set(at, material)?));
                done.unwrap();
            }
            // The whole chunk is put back.
            25 => {
                let pos = near.pos.chunk();
                server.insert_chunk(
                    InSpace {
                        space: near.space,
                        pos,
                    },
                    terrain(pos),
                );
            }
            _ => {}
        }
        if tick % 400 == 399 {
            let there = InSpace {
                space: near.space,
                pos: dvec3(3.5, 9.0, 3.5),
            };
            let moved: Result<_, Failure> =
                server.transact(|change| Ok(change.move_player(player, there)?));
            moved.unwrap();
        }
    });
    let corrections: usize = players.iter().map(|player| player.corrections).sum();
    let refused: usize = players.iter().map(|player| player.did.refused).sum();
    assert!(corrections > 10 && refused > 5, "too little happened");
}

#[test]
fn a_player_can_go_on_after_a_long_silence() {
    let mut server = server(false);
    // Everything takes so long that the client has to stop again and again.
    let link = Link {
        delay: 1500 * MS,
        jitter: 500 * MS,
        ..BAD
    };
    for player in run(&mut server, link, false, 600, None, |_, _| {}) {
        assert_eq!(player.did.highest_unconfirmed, MAX_AHEAD);
        // The server has confirmed all but the last ones, so they really happened.
        let twice = MAX_AHEAD * 2..1200;
        assert!(twice.contains(&player.did.steps), "{:?}", player.did);
    }
}

/// Like while somebody drags the window, or while the computer is busy with something else.
#[test]
fn a_player_can_go_on_after_their_own_computer_was_held_up() {
    let good = [0, 20, 60, 200].map(|delay| Link {
        delay: delay * MS,
        ..Link::default()
    });
    let pauses = [(20, 30), (60, 0), (60, 30), (300, 30)];
    for link in good.into_iter().chain([BAD]) {
        for (ticks, steps) in pauses {
            let mut server = server(false);
            let pause = Pause {
                begin: 50,
                end: 50 + ticks,
                steps,
            };
            let mut back = 0;
            let play = pause.end + 150;
            let note = |server: &mut Server, tick| {
                if tick == pause.end {
                    back = server.world().time.0;
                }
            };
            let players = run(&mut server, link, false, play, Some(pause), note);
            // Only until the server hears of them.
            let until = back + 3 + link.delay.div_duration_f32(TICK) as u64;
            for player in players {
                let last = player.last_corrected.0;
                let why = format!("{link:?}, {ticks} ticks without them, then {steps} steps");
                assert!(
                    last <= until,
                    "{why}: corrected {} ticks later",
                    last - back
                );
            }
        }
    }
}

/// Otherwise, everything that is not guessed would keep coming late for minutes.
#[test]
fn a_server_that_was_held_up_does_not_stay_behind() {
    let mut server = server(false);
    let wait = "test:wait".parse().unwrap();
    server.register(wait, |_: &mut Transaction, _: &Caller, _: &[u8]| {
        thread::sleep(1500 * MS);
        Ok(())
    });
    let (ours, theirs) = pair(&Clock::real(), Link::default());
    server.connect(Box::new(theirs));
    let _server = ServerThread::start(server);
    let mut client = Client::connect(Box::new(ours), PlayerId(1), materials());
    let start = Instant::now();
    let (mut steps, mut most, mut asked) = (0, 0, false);
    loop {
        assert!(start.elapsed() < Duration::from_secs(20), "{most} behind");
        while client.poll().unwrap().is_some() {}
        while start.elapsed() > TICK / 2 * steps {
            client.step(Input::default());
            steps += 1;
        }
        if !asked && client.player().is_some() {
            let name = "test:wait".parse().unwrap();
            client.command(&name, None, vec![], &[]).unwrap();
            asked = true;
        }
        most = most.max(client.unconfirmed());
        if most > 60 && client.unconfirmed() < 15 {
            break;
        }
        thread::sleep(MS);
    }
}
