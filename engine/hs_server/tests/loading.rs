//! Chunks appear around players, disappear behind them, and never lose a change.

mod common;

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use hs_core::{
    id::PlayerId,
    jobs::JobPool,
    pos::{ChunkPos, InSpace, LocalPos, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_mod::{
    Content, FieldId, Owner, Source, Value,
    worldgen::{Failure, Missing, Pending},
};
use hs_net::{
    clock::Clock,
    connection::{Connection, Kind},
    memory::{Link, MemoryConnection, pair},
    message::{self, ToServer, VERSION},
};
use hs_server::{Server, Settings, Subject, Unmade, World, WriteError};
use hs_world::{
    chunk::{Brick, Chunk, Solid},
    grid::{Grid, Rules},
    material::{MaterialId, Materials},
};

use common::{
    ABILITIES,
    land::{self, CELL, Land},
    middle,
};

fn chunk(x: i64, y: i64, z: i64) -> InSpace<ChunkPos> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(x, y, z).unwrap(),
    }
}

fn voxel(at: InSpace<ChunkPos>, index: usize) -> InSpace<VoxelPos> {
    InSpace {
        space: at.space,
        pos: at.pos.voxel(LocalPos::from_index(index).unwrap()),
    }
}

/// What a chunk looks like before anyone changes it. Different everywhere.
fn natural(at: InSpace<ChunkPos>) -> Chunk {
    let (x, y, z) = (at.pos.x(), at.pos.y(), at.pos.z());
    let number = x * 31 + y * 7 + z * 101;
    let solids: Vec<_> = (0..LocalPos::COUNT as i64)
        .map(|i| MaterialId((1 + (number + i / 999).rem_euclid(50)) as u16))
        .collect();
    Chunk::from_solids(&solids)
}

fn failed(what: &str) -> Missing {
    Missing::Failed(Failure {
        what: what.into(),
        place: "somewhere".into(),
    })
}

/// What a player can see.
#[derive(Clone, Copy)]
struct View {
    center: InSpace<ChunkPos>,
    radius: u8,
    height: u8,
}

/// How many there are, apart from air.
const MATERIALS: usize = 1_000;

/// A mod with the ID `a` that remembers a number for each voxel.
fn marks() -> (Content, FieldId) {
    let manifest = "id = 'a'\nname = 'A'\nversion = '1.0.0'";
    let data = "[state.voxel.mark]\nversion = 1\n\
                fields.count = { type = 'integer', visible = 'server', default = 0 }";
    let files = [("mod.toml", manifest), ("data/x.toml", data)];
    let content = Content::resolve(vec![Source {
        folder: "mods/a".into(),
        files: files.map(|(at, text)| (at.into(), text.into())).into(),
        ..Source::default()
    }]);
    let content = content.unwrap_or_else(|problems| panic!("{problems}"));
    let field = content.find_field(Owner::Voxel, "a:mark", "count");
    (content, field.unwrap())
}

/// All marks of a loaded chunk, by the index of the voxel.
fn marks_in(server: &Server, at: InSpace<ChunkPos>) -> BTreeMap<usize, i64> {
    let state = server.world().memory.chunk(at);
    let values = state.into_iter().flat_map(|state| state.iter());
    let marks = values.map(|(at, _, value)| match value {
        Value::Integer(count) => (at.index(), *count),
        other => panic!("{other:?} is no mark"),
    });
    marks.collect()
}

/// A server without any chunks, and with room for one refined voxel per chunk. Its only command
/// brings players to the middle of any chunk. It knows the fields of [`marks`].
fn server(settings: Settings) -> Server {
    let rules = Rules {
        max_refined: 1,
        materials: Arc::new(Materials::new([true; MATERIALS])),
    };
    let mut world = World::new(Grid::new(rules));
    world.memory.use_content(&marks().0);
    let mut server = Server::new(world, settings, ABILITIES, |_, _, _| {
        Some(middle(chunk(0, 0, 0)))
    });
    server.register("test:go".parse().unwrap(), |change, caller, content| {
        let mut numbers = content.as_chunks().0.iter().map(|n| i64::from_le_bytes(*n));
        let [space, x, y, z] = [(); 4].map(|()| numbers.next().unwrap());
        let space = SpaceId(space as u32);
        change.move_player(
            caller.player,
            middle(InSpace {
                space,
                ..chunk(x, y, z)
            }),
        )?;
        Ok(())
    });
    server
}

struct Player {
    connection: MemoryConnection,
    view: View,
    commands: u64,
}

impl Player {
    fn new(server: &mut Server, number: u128, view: View) -> Self {
        let (ours, theirs) = pair(&Clock::real(), Link::default());
        server.connect(Box::new(theirs));
        let mut player = Self {
            connection: ours,
            view,
            commands: 0,
        };
        player.say(&ToServer::Hello {
            version: VERSION,
            player: PlayerId(number),
        });
        player.look(view);
        player
    }

    fn say(&mut self, message: &ToServer) {
        let bytes = message::write(message);
        self.connection.send(Kind::Reliable, bytes).unwrap();
    }

    fn look(&mut self, view: View) {
        self.view = view;
        let InSpace { space, pos } = view.center;
        let numbers = [space.0.into(), pos.x(), pos.y(), pos.z()];
        self.commands += 1;
        self.say(&ToServer::Command {
            number: self.commands,
            after: 0,
            kind: 0,
            target: None,
            content: numbers.into_iter().flat_map(i64::to_le_bytes).collect(),
        });
        self.say(&ToServer::Look {
            radius: view.radius,
            height: view.height,
        });
    }

    /// Throws away everything that the server has sent.
    fn listen(&mut self) {
        while self.connection.receive().unwrap().is_some() {}
    }

    /// Everything that it can see.
    fn sees(&self) -> Vec<InSpace<ChunkPos>> {
        let InSpace { space, pos } = self.view.center;
        let (radius, height) = (i64::from(self.view.radius), i64::from(self.view.height));
        let mut all = vec![];
        for x in -radius..=radius {
            for y in -height..=height {
                for z in -radius..=radius {
                    all.extend(pos.offset(x, y, z).map(|pos| InSpace { space, pos }));
                }
            }
        }
        all
    }

    fn is_near(&self, at: InSpace<ChunkPos>, margin: i64) -> bool {
        let (center, pos) = (self.view.center.pos, at.pos);
        let radius = i64::from(self.view.radius) + margin;
        let height = i64::from(self.view.height) + margin;
        self.view.center.space == at.space
            && (center.x() - pos.x()).abs() <= radius
            && (center.y() - pos.y()).abs() <= height
            && (center.z() - pos.z()).abs() <= radius
    }
}

fn view(center: InSpace<ChunkPos>, radius: u8, height: u8) -> View {
    View {
        center,
        radius,
        height,
    }
}

fn tick(server: &mut Server, players: &mut [Player]) {
    server.tick();
    players.iter_mut().for_each(Player::listen);
}

/// Ticks until something is true.
#[track_caller]
fn tick_until(
    server: &mut Server,
    players: &mut [Player],
    what: &str,
    mut done: impl FnMut(&Server) -> bool,
) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(server) {
        assert!(Instant::now() < end, "it took too long until {what}");
        tick(server, players);
        std::thread::sleep(Duration::from_micros(200));
    }
}

fn is_loaded(server: &Server, at: InSpace<ChunkPos>) -> bool {
    server.world().grid.revision(at).is_some()
}

fn tick_until_all_is_loaded(server: &mut Server, players: &mut [Player]) {
    let wanted: Vec<_> = players.iter().flat_map(Player::sees).collect();
    tick_until(server, players, "everything is loaded", |server| {
        wanted.iter().all(|&at| is_loaded(server, at))
    });
}

#[test]
fn random_players_always_find_the_world_as_it_was_left() {
    let threads = (0..4).map(|seed| std::thread::spawn(move || random_players(seed)));
    let threads: Vec<_> = threads.collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
}

fn random_players(seed: u64) {
    let mut rng = Rng::new(Seed(seed));
    let pool = JobPool::new(3, 1000).unwrap();
    let mut server = server(Settings {
        // Sometimes so little that only a single chunk arrives per tick.
        load_time: Duration::from_micros(seed * 100),
        ..Settings::default()
    });
    server.load_with(&pool, common::save(), |at| Ok(natural(at)));
    let random_view = |rng: &mut Rng, wide: u32| {
        let mut axis = |range: u32| i64::from(rng.below(range)) - i64::from(range / 2);
        let center = chunk(axis(wide), axis(5), axis(wide));
        view(center, rng.below(3) as u8, rng.below(3) as u8)
    };
    let mut players: Vec<_> = (0..3)
        .map(|number| {
            let view = random_view(&mut rng, 12);
            Player::new(&mut server, number, view)
        })
        .collect();
    // All changes so far. A chunk that only got marks counts, too.
    let mut changes: BTreeMap<_, BTreeMap<usize, MaterialId>> = BTreeMap::new();
    let mark = marks().1;
    let mut marks: BTreeMap<_, BTreeMap<usize, i64>> = BTreeMap::new();
    let content = |changes: &BTreeMap<_, BTreeMap<usize, MaterialId>>, at| {
        let mut solids = vec![MaterialId::AIR; LocalPos::COUNT];
        natural(at).read_solids(&mut solids);
        for (&index, &material) in changes.get(&at).into_iter().flatten() {
            solids[index] = material;
        }
        Chunk::from_solids(&solids)
    };
    for _ in 0..1500 {
        if rng.below(40) == 0 {
            let who = rng.below(3) as usize;
            let view = random_view(&mut rng, 12);
            players[who].look(view);
        }
        let known = changes.len();
        for _ in 0..rng.below(4) {
            // Also in places where nothing is loaded, which has to fail.
            let who = &players[rng.below(3) as usize];
            let sees = who.sees();
            let at = sees[rng.below(sees.len() as u32) as usize];
            let index = rng.below(40) as usize * 800;
            let place = voxel(at, index);
            let loaded = is_loaded(&server, at);
            if rng.below(2) == 0 {
                let count = 1 + i64::from(rng.below(9));
                let (subject, value) = (Subject::Voxel(place), Value::Integer(count));
                let result: Result<(), WriteError> =
                    server.transact(|change| change.remember("a", mark, subject, value));
                assert_eq!(result.is_ok(), loaded);
                if loaded {
                    changes.entry(at).or_default();
                    marks.entry(at).or_default().insert(index, count);
                }
                continue;
            }
            let material = MaterialId(100 + rng.below(3) as u16);
            let result: Result<bool, WriteError> =
                server.transact(|change| change.set(place, material));
            assert_eq!(result.is_ok(), loaded);
            // A mark goes with the material.
            if result == Ok(true)
                && let Some(marks) = marks.get_mut(&at)
            {
                marks.remove(&index);
            }
            if loaded {
                changes.entry(at).or_default().insert(index, material);
            }
        }
        tick(&mut server, &mut players);
        // Real ticks give the threads much more time than this.
        std::thread::sleep(Duration::from_micros(100));
        // Nothing that was changed may ever be seen without its changes.
        if let Some((&at, _)) = changes.iter().nth(rng.below(1 + known as u32) as usize)
            && let Some(chunk) = server.world().grid.chunk(at)
        {
            assert_eq!(chunk, &content(&changes, at));
            let marks = marks.get(&at).cloned().unwrap_or_default();
            assert_eq!(marks_in(&server, at), marks);
        }
    }
    assert!(marks.len() > 50, "{}", marks.len());
    assert!(changes.len() > 100, "{}", changes.len());

    // When all is quiet, exactly what someone is near to is loaded.
    tick_until_all_is_loaded(&mut server, &mut players);
    let all: Vec<_> = (-20..20)
        .flat_map(|x| (-10..10).flat_map(move |y| (-20..20).map(move |z| chunk(x, y, z))))
        .collect();
    let near: Vec<_> = players.iter().map(|player| player.view).collect();
    tick_until(&mut server, &mut players, "the rest is gone", |server| {
        let grid = &server.world().grid;
        let mut far = all.iter().filter(|&&at| {
            let near = near.iter().any(|&view| {
                let (center, pos) = (view.center.pos, at.pos);
                (center.x() - pos.x()).abs() <= i64::from(view.radius) + 2
                    && (center.y() - pos.y()).abs() <= i64::from(view.height) + 2
                    && (center.z() - pos.z()).abs() <= i64::from(view.radius) + 2
            });
            !near && grid.revision(at).is_some()
        });
        far.next().is_none()
    });
    let loaded = |at: &_| is_loaded(&server, *at);
    let mut gone = marks.keys().filter(|at| !loaded(at));
    assert!(gone.all(|&at| server.world().memory.chunk(at).is_none()));
    // Everything that was ever changed is still there.
    for &at in changes.keys() {
        players[0].look(view(at, 0, 0));
        // The way there takes several ticks, so the others help.
        tick_until(&mut server, &mut players, "it is loaded", |s| {
            is_loaded(s, at)
        });
        assert_eq!(server.world().grid.chunk(at), Some(&content(&changes, at)));
        let marks = marks.get(&at).cloned().unwrap_or_default();
        assert_eq!(marks_in(&server, at), marks);
    }
}

#[test]
fn the_nearest_chunks_come_first_and_players_take_turns() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    let asked = Arc::new(Mutex::new(vec![]));
    let list = asked.clone();
    server.load_with(&pool, common::save(), move |at| {
        list.lock().unwrap().push(at);
        Ok(Chunk::uniform(MaterialId(1)))
    });
    let mut players = vec![
        Player::new(&mut server, 1, view(chunk(0, 0, 0), 4, 1)),
        Player::new(&mut server, 2, view(chunk(100, 0, 0), 4, 1)),
    ];
    tick_until_all_is_loaded(&mut server, &mut players);
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 2 * 9 * 9 * 3, "each chunk is made once");
    for player in &players {
        let own = asked.iter().filter(|at| player.is_near(**at, 0));
        // Those that are clearly closer than others are asked for before them.
        let distances: Vec<_> = own
            .map(|at| at.pos.distance_squared(player.view.center.pos))
            .collect();
        let first = &distances[..27];
        assert!(first.iter().all(|&d| d <= 9), "{first:?}");
        assert_eq!(distances[0], 0);
    }
    let start = asked.iter().take(100);
    let of_first = start.filter(|at| at.pos.x() < 50).count();
    assert_eq!(of_first, 50);
}

/// A door that a generator waits at.
#[derive(Default)]
struct Gate {
    is_open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    fn wait(&self) {
        let open = self.is_open.lock().unwrap();
        let _open = self.changed.wait_while(open, |open| !*open).unwrap();
    }

    fn open(&self) {
        *self.is_open.lock().unwrap() = true;
        self.changed.notify_all();
    }
}

/// Opens the gate at the latest when the test ends, so that even a failed one does end.
#[derive(Default)]
struct Key(Arc<Gate>);

impl Drop for Key {
    fn drop(&mut self) {
        self.0.open();
    }
}

#[test]
fn a_slow_generator_holds_up_nobody_and_old_wishes_are_dropped() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    let gate = Key::default();
    let asked = Arc::new(Mutex::new(vec![]));
    let (door, list) = (gate.0.clone(), asked.clone());
    server.load_with(&pool, common::save(), move |at| {
        list.lock().unwrap().push(at);
        door.wait();
        Ok(natural(at))
    });
    server.insert_chunk(chunk(0, 5, 0), Chunk::uniform(MaterialId(7)));
    let mut players = vec![Player::new(&mut server, 1, view(chunk(0, 0, 0), 5, 0))];
    let start = Instant::now();
    for _ in 0..50 {
        tick(&mut server, &mut players);
    }
    assert!(start.elapsed() < Duration::from_secs(2));
    tick_until(&mut server, &mut players, "one is being made", |_| {
        !asked.lock().unwrap().is_empty()
    });
    // Nobody wants to see all of this any more.
    players[0].look(view(chunk(1000, 0, 0), 1, 0));
    for _ in 0..3 {
        tick(&mut server, &mut players);
    }
    gate.0.open();
    tick_until_all_is_loaded(&mut server, &mut players);
    let asked = asked.lock().unwrap();
    let old = asked.iter().filter(|at| at.pos.x() < 500).count();
    assert_eq!(old, 1, "only the one that was already being made");
    assert_eq!(asked.len(), 1 + 9);
    assert!(!is_loaded(&server, chunk(0, 0, 0)), "it came too late");
}

#[test]
fn a_chunk_that_cannot_be_made_stays_unknown_and_disturbs_nobody() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut server = server(Settings::default());
    let asked = Arc::new(Mutex::new(vec![]));
    let list = asked.clone();
    let noise: Vec<_> = (0..4096).map(|i| MaterialId(i % 2)).collect();
    let too_much = {
        let mut grid = Grid::new(Rules::all_solid(2));
        grid.insert(chunk(0, 0, 0), Chunk::uniform(MaterialId(1)));
        let mut edit = grid.edit();
        for index in [5, 9] {
            let brick = Brick::from_cells(&noise);
            let at = voxel(chunk(0, 0, 0), index);
            edit.set_brick(at, MaterialId(1), brick).unwrap();
        }
        edit.commit();
        grid.chunk(chunk(0, 0, 0)).unwrap().clone()
    };
    let unknown = MaterialId(MATERIALS as u16 + 1);
    let bad = [
        chunk(1, 0, 0),
        chunk(0, 0, 1),
        chunk(-1, 0, 0),
        chunk(0, 1, 0),
    ];
    server.load_with(&pool, common::save(), move |at| {
        list.lock().unwrap().push(at);
        match bad.iter().position(|other| *other == at) {
            Some(0) => panic!("this generator is broken"),
            Some(1) => Err(failed("it is Monday")),
            // More refined voxels than the world allows.
            Some(2) => Ok(too_much.clone()),
            Some(_) => Ok(Chunk::uniform(unknown)),
            None => Ok(natural(at)),
        }
    });
    let near = view(chunk(0, 0, 0), 1, 1);
    let mut players = vec![Player::new(&mut server, 1, near)];
    let good: Vec<_> = players[0]
        .sees()
        .into_iter()
        .filter(|at| !bad.contains(at))
        .collect();
    for _ in 0..3 {
        tick_until(
            &mut server,
            &mut players,
            "the others are loaded, and all have been tried",
            |server| {
                let is_tried = server.unmade().count == bad.len();
                is_tried && good.iter().all(|&at| is_loaded(server, at))
            },
        );
        assert!(bad.iter().all(|&at| !is_loaded(&server, at)));
        // Going away and coming back does not help.
        players[0].look(view(chunk(500, 0, 0), 0, 0));
        tick_until(&mut server, &mut players, "everything is gone", |server| {
            good.iter().all(|&at| !is_loaded(server, at))
        });
        players[0].look(near);
    }
    let asked = asked.lock().unwrap();
    for at in bad {
        assert_eq!(asked.iter().filter(|other| **other == at).count(), 1);
    }
    // Someone can still put a chunk there by hand.
    server.insert_chunk(bad[0], Chunk::uniform(MaterialId(3)));
    tick_until(&mut server, &mut players, "it is there", |server| {
        is_loaded(server, bad[0])
    });
    let found = server.world().grid.chunk(bad[0]);
    assert_eq!(found, Some(&Chunk::uniform(MaterialId(3))));
}

#[test]
fn only_changed_chunks_are_kept_and_removing_one_forgets_its_changes() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut server = server(Settings::default());
    let by_hand = chunk(0, 1, 0);
    // From before anything is loaded automatically.
    server.insert_chunk(by_hand, Chunk::uniform(MaterialId(77)));
    let asked = Arc::new(Mutex::new(vec![]));
    let list = asked.clone();
    server.load_with(&pool, common::save(), move |at| {
        list.lock().unwrap().push(at);
        Ok(natural(at))
    });
    let near = view(chunk(0, 0, 0), 1, 1);
    let mut players = vec![Player::new(&mut server, 1, near)];
    let (changed, untouched) = (chunk(1, 0, 0), chunk(0, 0, 0));
    let times = |at| {
        let asked = asked.lock().unwrap();
        asked.iter().filter(|other| **other == at).count()
    };
    let go_away_and_come_back = |server: &mut Server, players: &mut Vec<Player>| {
        players[0].look(view(chunk(500, 0, 0), 0, 0));
        tick_until(server, players, "everything is gone", |server| {
            [changed, untouched, by_hand]
                .iter()
                .all(|&at| !is_loaded(server, at))
        });
        players[0].look(near);
        tick_until_all_is_loaded(server, players);
    };
    tick_until_all_is_loaded(&mut server, &mut players);
    let set = |server: &mut Server, material| {
        let done: Result<_, WriteError> =
            server.transact(|change| change.set(voxel(changed, 3), MaterialId(material)));
        done.unwrap();
    };
    set(&mut server, 500);
    for round in 0..3 {
        go_away_and_come_back(&mut server, &mut players);
        let grid = &server.world().grid;
        let found = grid.cell(voxel(changed, 3)).unwrap().solid;
        assert!(matches!(found, Solid::Whole(MaterialId(500))));
        assert_eq!(grid.chunk(by_hand), Some(&Chunk::uniform(MaterialId(77))));
        assert_eq!(grid.chunk(untouched), Some(&natural(untouched)));
        assert_eq!(times(changed), 1, "round {round}");
        assert_eq!(times(untouched), round + 2);
        assert_eq!(times(by_hand), 0);
    }
    server.remove_chunk(changed);
    assert!(!is_loaded(&server, changed));
    tick_until_all_is_loaded(&mut server, &mut players);
    assert_eq!(server.world().grid.chunk(changed), Some(&natural(changed)));
    assert_eq!(times(changed), 2);
    // Also if it is stored at that moment.
    set(&mut server, 501);
    players[0].look(view(chunk(500, 0, 0), 0, 0));
    tick_until(&mut server, &mut players, "it is gone", |s| {
        !is_loaded(s, changed)
    });
    server.remove_chunk(changed);
    players[0].look(near);
    tick_until_all_is_loaded(&mut server, &mut players);
    assert_eq!(server.world().grid.chunk(changed), Some(&natural(changed)));
}

#[test]
fn a_chunk_by_hand_wins_over_one_that_is_being_made() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    let gate = Key::default();
    let started = Arc::new(AtomicBool::new(false));
    let (door, flag) = (gate.0.clone(), started.clone());
    server.load_with(&pool, common::save(), move |at| {
        flag.store(true, Ordering::SeqCst);
        door.wait();
        Ok(natural(at))
    });
    let at = chunk(0, 0, 0);
    let mut players = vec![Player::new(&mut server, 1, view(at, 0, 0))];
    tick_until(&mut server, &mut players, "it has started", |_| {
        started.load(Ordering::SeqCst)
    });
    server.insert_chunk(at, Chunk::uniform(MaterialId(9)));
    gate.0.open();
    for _ in 0..50 {
        tick(&mut server, &mut players);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        server.world().grid.chunk(at),
        Some(&Chunk::uniform(MaterialId(9)))
    );
}

#[test]
fn a_chunk_removed_while_it_is_on_its_way_does_not_bring_its_changes_back() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    let gate = Key::default();
    let door = gate.0.clone();
    let (changed, slow) = (chunk(1, 0, 0), chunk(10, 0, 0));
    server.load_with(&pool, common::save(), move |at| {
        if at == slow {
            door.wait();
        }
        Ok(natural(at))
    });
    let mut players = vec![Player::new(&mut server, 1, view(changed, 0, 0))];
    tick_until_all_is_loaded(&mut server, &mut players);
    let done: Result<_, WriteError> =
        server.transact(|change| change.set(voxel(changed, 3), MaterialId(500)));
    done.unwrap();
    // The only thread waits for one chunk, and the stored one is next.
    players[0].look(view(slow, 0, 0));
    tick_until(&mut server, &mut players, "it is gone", |s| {
        !is_loaded(s, changed)
    });
    players.push(Player::new(&mut server, 2, view(changed, 0, 0)));
    for _ in 0..5 {
        tick(&mut server, &mut players);
    }
    assert!(!is_loaded(&server, changed));
    server.remove_chunk(changed);
    gate.0.open();
    tick_until_all_is_loaded(&mut server, &mut players);
    assert_eq!(server.world().grid.chunk(changed), Some(&natural(changed)));
}

#[test]
fn it_works_in_the_corner_of_the_world_and_in_other_spaces() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut server = server(Settings::default());
    server.load_with(&pool, common::save(), |at| match at.space {
        SpaceId(9) => Err(failed("there is nothing")),
        _ => Ok(natural(at)),
    });
    let place = |space, pos| InSpace {
        space: SpaceId(space),
        pos,
    };
    let mut players = vec![
        Player::new(&mut server, 1, view(place(0, ChunkPos::MAX), 2, 2)),
        Player::new(&mut server, 2, view(place(4, ChunkPos::MIN), 2, 2)),
        Player::new(&mut server, 3, view(place(9, ChunkPos::MIN), 2, 2)),
    ];
    let nowhere = players.pop().unwrap();
    tick_until_all_is_loaded(&mut server, &mut players);
    assert_eq!(players[0].sees().len(), 27);
    assert!(!is_loaded(&server, nowhere.view.center));
    // Someone who has left does not count any more.
    let gone = players.remove(0);
    let sees = gone.sees();
    drop(gone);
    tick_until(&mut server, &mut players, "it is all gone", |server| {
        sees.iter().all(|&at| !is_loaded(server, at))
    });
    assert!(players[0].sees().iter().all(|&at| is_loaded(&server, at)));
}

#[test]
fn players_take_turns_even_if_there_is_room_for_only_one_chunk_at_a_time() {
    let pool = JobPool::new(1, 1).unwrap();
    let mut server = server(Settings::default());
    let asked = Arc::new(Mutex::new(vec![]));
    let list = asked.clone();
    server.load_with(&pool, common::save(), move |at| {
        list.lock().unwrap().push(at);
        Ok(Chunk::uniform(MaterialId(1)))
    });
    let mut players = vec![
        Player::new(&mut server, 1, view(chunk(0, 0, 0), 4, 1)),
        Player::new(&mut server, 2, view(chunk(100, 0, 0), 4, 1)),
    ];
    tick_until_all_is_loaded(&mut server, &mut players);
    let asked = asked.lock().unwrap();
    let start = asked.iter().take(100);
    let of_first = start.filter(|at| at.pos.x() < 50).count();
    assert!((20..=80).contains(&of_first), "{of_first} of 100");
}

#[test]
fn a_chunk_by_hand_where_none_can_be_made_comes_back_later() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    let hole = chunk(1, 0, 0);
    server.load_with(&pool, common::save(), move |at| match at == hole {
        true => Err(failed("this is a hole")),
        false => Ok(natural(at)),
    });
    let (near, far) = (view(chunk(0, 0, 0), 1, 0), view(chunk(50, 0, 0), 1, 0));
    let mut players = vec![Player::new(&mut server, 1, near)];
    tick_until(&mut server, &mut players, "the last one is there", |s| {
        is_loaded(s, chunk(-1, 0, -1)) && is_loaded(s, chunk(1, 0, 1))
    });
    for _ in 0..50 {
        tick(&mut server, &mut players);
        std::thread::sleep(Duration::from_micros(200));
    }
    assert!(!is_loaded(&server, hole));
    let by_hand = Chunk::uniform(MaterialId(9));
    server.insert_chunk(hole, by_hand.clone());
    players[0].look(far);
    tick_until(&mut server, &mut players, "it is gone", |s| {
        !is_loaded(s, hole) && is_loaded(s, far.center)
    });
    players[0].look(near);
    tick_until_all_is_loaded(&mut server, &mut players);
    assert!(server.world().grid.chunk(hole) == Some(&by_hand));
}

#[test]
fn chunks_just_out_of_view_stay_loaded() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    server.load_with(&pool, common::save(), |at| Ok(natural(at)));
    let center = |x: i64| view(chunk(x, 0, 0), 1, 0);
    let mut players = vec![Player::new(&mut server, 1, center(0))];
    tick_until_all_is_loaded(&mut server, &mut players);
    // Now -1 is three chunks out of view, and 0 only two.
    players[0].look(center(3));
    tick_until(&mut server, &mut players, "the farthest are gone", |s| {
        !is_loaded(s, chunk(-1, 0, 0))
    });
    tick_until_all_is_loaded(&mut server, &mut players);
    for _ in 0..50 {
        tick(&mut server, &mut players);
    }
    for (x, z) in (0..=4).flat_map(|x| [(x, -1), (x, 0), (x, 1)]) {
        assert!(is_loaded(&server, chunk(x, 0, z)), "{x}, {z}");
    }
}

/// How a version of the land looks, with a plan that takes a while. Some of it is the same in all
/// versions, and some cannot be made.
fn version(number: u32) -> Land {
    Land {
        begins: [0; 3],
        plan: Box::new(move |cell| {
            std::thread::sleep(Duration::from_millis(3));
            plan(number, cell)
        }),
        chunk: Box::new(move |at, plan| match cells(number, at, plan) {
            Some(cells) => Ok(cells),
            None => Err(format!("version {number} is bad here")),
        }),
    }
}

fn plan(version: u32, cell: [i64; 2]) -> u8 {
    Seed(1).at(version.into(), cell[0], cell[1]).below(40) as u8
}

fn cells(version: u32, at: ChunkPos, plan: u8) -> Option<Vec<MaterialId>> {
    let (x, y, z) = (at.x(), at.y(), at.z());
    if (x + y + z) % 3 == 0 {
        return Some(vec![MaterialId(99); LocalPos::COUNT]);
    }
    let own = Seed(2 + u64::from(version)).at(x, y, z).below(8);
    (own != 0).then(|| {
        let material = |i: usize| MaterialId((1 + usize::from(plan) + i / 999) as u16);
        (0..LocalPos::COUNT).map(material).collect()
    })
}

/// What [`version`] makes, worked out without a generator.
fn expected(number: u32, at: InSpace<ChunkPos>) -> Option<Vec<MaterialId>> {
    let cell = [at.pos.x(), at.pos.z()].map(|n| n.div_euclid(CELL));
    cells(number, at.pos, plan(number, cell))
}

fn solids(chunk: &Chunk) -> Vec<MaterialId> {
    let mut solids = vec![MaterialId::AIR; LocalPos::COUNT];
    chunk.read_solids(&mut solids);
    solids
}

fn many_materials() -> Arc<Content> {
    let names: Vec<_> = (0..200).map(|n| format!("m{n}")).collect();
    common::content_with(&names.iter().map(String::as_str).collect::<Vec<_>>())
}

fn generate(
    content: &Arc<Content>,
    land: Land,
) -> impl Fn(InSpace<ChunkPos>) -> Result<Chunk, Missing> + Send + Sync + 'static {
    let worldgen = land::worldgen(content, land);
    move |at| worldgen.try_chunk(at.pos)
}

#[test]
fn everything_that_nobody_has_changed_is_as_the_last_generator_makes_it() {
    let threads = (0..4).map(|seed| std::thread::spawn(move || random_generators(seed)));
    let threads: Vec<_> = threads.collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
}

fn random_generators(seed: u64) {
    let mut rng = Rng::new(Seed(seed));
    let pool = JobPool::new(3, 1000).unwrap();
    let content = many_materials();
    let mut server = server(Settings {
        load_time: Duration::from_micros(seed * 100),
        ..Settings::default()
    });
    server.load_with(&pool, common::save(), generate(&content, version(0)));
    let mut last = 0;
    let random_view = |rng: &mut Rng| {
        let mut axis = |range: u32| i64::from(rng.below(range)) - i64::from(range / 2);
        let center = chunk(axis(12), axis(5), axis(12));
        view(center, rng.below(3) as u8, rng.below(3) as u8)
    };
    let mut players: Vec<_> = (0..3)
        .map(|number| {
            let view = random_view(&mut rng);
            Player::new(&mut server, number, view)
        })
        .collect();
    // What every changed chunk consists of.
    let mut changed: BTreeMap<InSpace<ChunkPos>, Vec<MaterialId>> = BTreeMap::new();
    for _ in 0..1500 {
        match rng.below(150) {
            0..4 => {
                let who = rng.below(3) as usize;
                let view = random_view(&mut rng);
                players[who].look(view);
            }
            4..6 => {
                last += 1;
                server.generate_anew(generate(&content, version(last)));
            }
            choice @ 6..140 => {
                let sees = players[rng.below(3) as usize].sees();
                let at = sees[rng.below(sees.len() as u32) as usize];
                let index = rng.below(LocalPos::COUNT as u32) as usize;
                let material = MaterialId(100 + rng.below(100) as u16);
                if choice < 8 {
                    server.insert_chunk(at, Chunk::uniform(material));
                    changed.insert(at, vec![material; LocalPos::COUNT]);
                } else if choice < 11 {
                    server.remove_chunk(at);
                    changed.remove(&at);
                } else if let Some(chunk) = server.world().grid.chunk(at) {
                    let before = solids(chunk);
                    match changed.get(&at) {
                        Some(known) => assert!(before == *known),
                        // Maybe the new one is not there yet.
                        None => assert!(
                            (0..=last).any(|n| expected(n, at).as_ref() == Some(&before)),
                            "nobody has ever made this"
                        ),
                    }
                    let result: Result<bool, WriteError> =
                        server.transact(|change| change.set(voxel(at, index), material));
                    result.unwrap();
                    let known = changed.entry(at).or_insert(before);
                    known[index] = material;
                }
            }
            _ => {}
        }
        tick(&mut server, &mut players);
        std::thread::sleep(Duration::from_micros(100));
    }
    assert!(last > 5 && changed.len() > 10, "{last}, {}", changed.len());

    // When all is quiet, nothing old is left, and only what cannot be made is missing.
    let should_be = |at| match changed.get(&at) {
        Some(known) => Some(known.clone()),
        None => expected(last, at),
    };
    let wanted: Vec<_> = players.iter().flat_map(Player::sees).collect();
    let is_right = |server: &Server, at| {
        let found = server.world().grid.chunk(at).map(solids);
        found == should_be(at)
    };
    tick_until(&mut server, &mut players, "all is new", |server| {
        wanted.iter().all(|&at| is_right(server, at))
    });
    for _ in 0..50 {
        tick(&mut server, &mut players);
    }
    assert!(wanted.iter().all(|&at| is_right(&server, at)));
    // Everything that was ever changed is still there.
    for &at in changed.keys() {
        players[0].look(view(at, 0, 0));
        tick_until(&mut server, &mut players, "it is loaded", |s| {
            is_loaded(s, at)
        });
        assert!(is_right(&server, at));
    }
}

#[test]
fn new_land_comes_after_what_is_missing_and_then_the_nearest_first() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    server.load_with(&pool, common::save(), |_| Ok(Chunk::uniform(MaterialId(1))));
    let near = view(chunk(0, 0, 0), 4, 4);
    // Somebody in another space is not near anything here.
    let elsewhere = InSpace {
        space: SpaceId(5),
        ..chunk(-4, 0, 0)
    };
    let mut players = vec![
        Player::new(&mut server, 1, near),
        Player::new(&mut server, 2, view(elsewhere, 0, 0)),
    ];
    tick_until_all_is_loaded(&mut server, &mut players);
    let revision = |server: &Server, at| server.world().grid.revision(at).unwrap();
    let same = chunk(1, 0, 0);
    let before = revision(&server, same);
    let changed = chunk(2, 0, 0);
    server.insert_chunk(changed, Chunk::uniform(MaterialId(7)));

    let asked = Arc::new(Mutex::new(vec![]));
    let list = asked.clone();
    server.generate_anew(move |at| {
        list.lock().unwrap().push(at);
        let material = if at == same { 1 } else { 2 };
        Ok(Chunk::uniform(MaterialId(material)))
    });
    // Half of what they see now is not there yet.
    players[0].look(view(chunk(4, 0, 0), 4, 4));
    let is_new = |server: &Server, at| {
        let found = server.world().grid.chunk(at);
        found == Some(&Chunk::uniform(MaterialId(2)))
    };
    // They have not moved yet.
    let sees = players[0].sees();
    tick_until(&mut server, &mut players, "all is new", |server| {
        let mut others = sees.iter().filter(|&&at| at != same && at != changed);
        others.all(|&at| is_new(server, at))
    });
    let mut asked = asked.lock().unwrap();
    asked.retain(|at| *at != elsewhere);
    // More than can be in the making at the same time.
    let count = 4 * 9 * 9;
    let missing = asked.iter().filter(|at| at.pos.x() > 4);
    assert_eq!(missing.count(), count);
    let start = asked.iter().take(count + 64);
    let missing = start.filter(|at| at.pos.x() > 4).count();
    assert_eq!(missing, count, "they do not wait for the others");
    let old: Vec<_> = asked.iter().filter(|at| at.pos.x() <= 4).collect();
    assert!(!old.contains(&&changed));
    let far = |at: &InSpace<ChunkPos>| at.pos.distance_squared(ChunkPos::new(0, 0, 0).unwrap());
    assert!(old.is_sorted_by_key(|at| far(at)), "{old:?}");
    // Whoever has it already does not need it again.
    assert_eq!(revision(&server, same), before);
}

#[test]
fn whoever_needs_a_plan_that_is_being_made_leaves_the_threads_to_others() {
    let pool = JobPool::new(2, 1000).unwrap();
    let content = many_materials();
    let mut server = server(Settings::default());
    let gate = Key::default();
    let door = gate.0.clone();
    let land = Land {
        plan: Box::new(move |cell| {
            if cell[0] < 0 {
                door.wait();
            }
            0
        }),
        chunk: Box::new(|_, _| Ok(vec![MaterialId(1); LocalPos::COUNT])),
        begins: [0; 3],
    };
    server.load_with(&pool, common::save(), generate(&content, land));
    // All 51 to the west need the same cell of the plan.
    let players = &mut [Player::new(&mut server, 1, view(chunk(0, 0, 1), 1, 8))];
    let (west, east): (Vec<_>, Vec<_>) = players[0].sees().iter().partition(|at| at.pos.x() < 0);
    tick_until(&mut server, players, "the others are loaded", |server| {
        east.iter().all(|&at| is_loaded(server, at))
    });
    assert!(west.iter().all(|&at| !is_loaded(&server, at)));
    assert_eq!(server.unmade(), Unmade::default());
    gate.0.open();
    tick_until_all_is_loaded(&mut server, players);
}

#[test]
fn a_chunk_by_hand_is_not_lost_if_the_one_that_was_being_made_comes_much_later() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    let gate = Key::default();
    let door = gate.0.clone();
    server.load_with(&pool, common::save(), move |at| {
        door.wait();
        Ok(natural(at))
    });
    let at = chunk(0, 0, 0);
    let mut players = vec![Player::new(&mut server, 1, view(at, 0, 0))];
    for _ in 0..5 {
        tick(&mut server, &mut players);
    }
    let by_hand = Chunk::uniform(MaterialId(9));
    server.insert_chunk(at, by_hand.clone());
    players[0].look(view(chunk(50, 0, 0), 0, 0));
    tick_until(&mut server, &mut players, "it is gone", |s| {
        !is_loaded(s, at)
    });
    players[0].look(view(at, 0, 0));
    for _ in 0..5 {
        tick(&mut server, &mut players);
    }
    gate.0.open();
    tick_until_all_is_loaded(&mut server, &mut players);
    assert_eq!(server.world().grid.chunk(at), Some(&by_hand));
}

#[test]
fn what_a_new_generator_cannot_make_disappears_and_what_it_can_make_comes_back() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut server = server(Settings::default());
    let only = |good: fn(i64) -> bool, why: &'static str| {
        move |at: InSpace<ChunkPos>| match good(at.pos.x()) {
            true => Ok(natural(at)),
            false => Err(failed(why)),
        }
    };
    server.load_with(
        &pool,
        common::save(),
        only(|x| x <= 0, "it is too far east"),
    );
    let near = view(chunk(0, 0, 0), 1, 0);
    let mut players = vec![Player::new(&mut server, 1, near)];
    let all = players[0].sees();
    let until = |server: &mut Server, players: &mut [Player], good: fn(i64) -> bool| {
        tick_until(server, players, "all is as it should be", |server| {
            (all.iter()).all(|&at| is_loaded(server, at) == good(at.pos.x()))
        });
    };
    let missing = |count, why: &str| Unmade {
        count,
        last: Some(why.into()),
    };
    until(&mut server, &mut players, |x| x <= 0);
    tick_until(&mut server, &mut players, "all have failed", |server| {
        server.unmade() == missing(3, "it is too far east (somewhere)")
    });
    let changed = chunk(-1, 0, 1);
    let done: Result<_, WriteError> =
        server.transact(|change| change.set(voxel(changed, 3), MaterialId(500)));
    done.unwrap();

    server.generate_anew(only(|x| x >= 0, "it is too far west"));
    assert_eq!(server.unmade(), Unmade::default());
    tick_until(&mut server, &mut players, "all have failed", |server| {
        server.unmade() == missing(2, "it is too far west (somewhere)")
    });
    tick_until(&mut server, &mut players, "all is as it should be", |s| {
        (all.iter()).all(|&at| is_loaded(s, at) == (at == changed || at.pos.x() >= 0))
    });

    server.generate_anew(only(|_| true, ""));
    until(&mut server, &mut players, |_| true);
    assert_eq!(server.unmade(), Unmade::default());
}

#[test]
fn some_chunks_are_loaded_although_nobody_is_there() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut server = server(Settings::default());
    server.load_with(&pool, common::save(), |at| Ok(natural(at)));
    let (first, second) = (chunk(3, 0, 0), chunk(-3, 0, 0));
    server.keep_loaded([first].into());
    tick_until(&mut server, &mut [], "it is loaded", |s| {
        is_loaded(s, first)
    });
    for _ in 0..50 {
        server.tick();
    }
    assert!(is_loaded(&server, first));
    server.keep_loaded([second].into());
    tick_until(&mut server, &mut [], "the other one is loaded", |s| {
        is_loaded(s, second) && !is_loaded(s, first)
    });
}

#[test]
fn nothing_is_asked_for_twice() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut server = server(Settings::default());
    let gate = Key::default();
    let asked = Arc::new(Mutex::new(BTreeMap::new()));
    let (door, list) = (gate.0.clone(), asked.clone());
    let plan = Pending::default();
    let waits = plan.clone();
    let [slow, bad] = [chunk(40, 0, 0), chunk(-40, 0, 0)];
    server.load_with(&pool, common::save(), move |at| {
        *list.lock().unwrap().entry(at).or_insert(0) += 1;
        if at == slow {
            door.wait();
        } else if at == bad {
            return Err(failed("it is bad"));
        } else if at.pos.z() > 0 {
            return Err(Missing::Waits(waits.clone()));
        }
        Ok(natural(at))
    });
    server.keep_loaded([slow, bad].into());
    // A third of what they see needs a plan that somebody else never finishes.
    let mut players = vec![Player::new(&mut server, 1, view(chunk(0, 0, 0), 1, 1))];
    let sees = players[0].sees();
    tick_until(&mut server, &mut players, "all have been asked for", |_| {
        asked.lock().unwrap().len() == sees.len() + 2
    });
    for _ in 0..50 {
        tick(&mut server, &mut players);
    }
    gate.0.open();
    tick_until(&mut server, &mut players, "it is there", |server| {
        is_loaded(server, slow)
    });
    for _ in 0..50 {
        tick(&mut server, &mut players);
    }
    let asked = asked.lock().unwrap();
    assert!(asked.values().all(|count| *count == 1), "{asked:?}");
}

#[test]
fn only_so_many_chunks_wait_for_plans() {
    const LIMIT: usize = 4_096;
    let pool = JobPool::new(2, 1000).unwrap();
    let mut server = server(Settings::default());
    let asked = Arc::new(AtomicUsize::new(0));
    let list = asked.clone();
    let plan = Pending::default();
    server.load_with(&pool, common::save(), move |_| {
        list.fetch_add(1, Ordering::Relaxed);
        Err(Missing::Waits(plan.clone()))
    });
    let mut players = vec![Player::new(&mut server, 1, view(chunk(0, 0, 0), 12, 8))];
    assert!(players[0].sees().len() > 2 * LIMIT);
    let count = || asked.load(Ordering::Relaxed);
    tick_until(&mut server, &mut players, "many wait", |_| count() >= LIMIT);
    // Enough for many more.
    for _ in 0..50 {
        tick(&mut server, &mut players);
        std::thread::sleep(Duration::from_micros(200));
    }
    assert_eq!(count(), LIMIT);
}

/// While their chunks are still there, nobody comes back to old land that stays forever.
#[test]
fn old_land_is_replaced_even_if_nobody_is_near_for_a_moment() {
    let pool = JobPool::new(1, 1000).unwrap();
    // Chunks disappear one after the other.
    let mut server = server(Settings {
        load_time: Duration::ZERO,
        ..Settings::default()
    });
    server.load_with(&pool, common::save(), |_| Ok(Chunk::uniform(MaterialId(1))));
    let here = view(chunk(0, 0, 0), 1, 1);
    let mut players = vec![Player::new(&mut server, 1, here)];
    tick_until_all_is_loaded(&mut server, &mut players);
    let gate = Key::default();
    let door = gate.0.clone();
    server.generate_anew(move |_| {
        door.wait();
        Ok(Chunk::uniform(MaterialId(2)))
    });
    tick(&mut server, &mut players);
    let all = players[0].sees();
    players[0].look(view(chunk(500, 0, 0), 0, 0));
    tick_until(&mut server, &mut players, "some are gone", |server| {
        !all.iter().all(|&at| is_loaded(server, at))
    });
    assert!(all.iter().any(|&at| is_loaded(&server, at)));
    players[0].look(here);
    tick(&mut server, &mut players);
    gate.0.open();
    tick_until(&mut server, &mut players, "all is new", |server| {
        let new = Chunk::uniform(MaterialId(2));
        (all.iter()).all(|&at| server.world().grid.chunk(at) == Some(&new))
    });
}

#[test]
fn a_chunk_by_hand_does_not_wait_for_a_plan() {
    let pool = JobPool::new(1, 1000).unwrap();
    let mut server = server(Settings::default());
    let plan = Pending::default();
    let asked = Arc::new(AtomicUsize::new(0));
    let list = asked.clone();
    server.load_with(&pool, common::save(), move |_| {
        list.fetch_add(1, Ordering::Relaxed);
        Err(Missing::Waits(plan.clone()))
    });
    let at = chunk(0, 0, 0);
    let mut players = vec![Player::new(&mut server, 1, view(at, 0, 0))];
    tick_until(&mut server, &mut players, "it is asked for", |_| {
        asked.load(Ordering::Relaxed) == 1
    });
    for _ in 0..5 {
        tick(&mut server, &mut players);
    }
    let by_hand = Chunk::uniform(MaterialId(9));
    server.insert_chunk(at, by_hand.clone());
    players[0].look(view(chunk(50, 0, 0), 0, 0));
    tick_until(&mut server, &mut players, "it is gone", |server| {
        !is_loaded(server, at)
    });
    players[0].look(view(at, 0, 0));
    tick_until_all_is_loaded(&mut server, &mut players);
    assert_eq!(server.world().grid.chunk(at), Some(&by_hand));
}

#[test]
fn old_land_is_not_forgotten_while_there_is_no_room_for_more() {
    let pool = JobPool::new(2, 1000).unwrap();
    let mut server = server(Settings {
        keep_chunks: 20,
        ..Settings::default()
    });
    server.load_with(&pool, common::save(), |at| match at.pos.x() <= 4 {
        true => Ok(Chunk::uniform(MaterialId(1))),
        false => Err(failed("it is too far east")),
    });
    let mut players = vec![Player::new(&mut server, 1, view(chunk(0, 0, 0), 4, 1))];
    tick_until_all_is_loaded(&mut server, &mut players);
    let old = players[0].sees();
    players[0].look(view(chunk(8, 0, 0), 4, 1));
    let missing = 8 * 9 * 3;
    tick_until(&mut server, &mut players, "all have failed", |server| {
        server.unmade().count == missing
    });

    // Together with these, only 40 of the 243 old ones fit into the 256 that can be in the making.
    let gate = Key::default();
    let door = gate.0.clone();
    server.generate_anew(move |_| {
        door.wait();
        Ok(Chunk::uniform(MaterialId(2)))
    });
    for _ in 0..5 {
        tick(&mut server, &mut players);
    }
    gate.0.open();
    let all = [old, players[0].sees()].concat();
    tick_until(&mut server, &mut players, "all is new", |server| {
        let new = Chunk::uniform(MaterialId(2));
        (all.iter()).all(|&at| server.world().grid.chunk(at) == Some(&new))
    });
}
