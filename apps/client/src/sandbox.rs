//! The rules to test the engine with: what a player can do, and which commands there are. The
//! real ones will be mods.

use hs_client::Change;
use hs_core::{id::Name, pos::InSpace};
use hs_server::{Caller, Failure, Server, Transaction};
use hs_sim::movement::{Abilities, Body, Flight, Mover, Target};
use hs_world::{grid::Grid, material::MaterialId};

use crate::{
    scene,
    tools::{self, Part, RADIUS, SIZES, Size},
};

pub const ABILITIES: Abilities = Abilities {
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
    // 1.25 m high.
    jump_speed: 8.4,
    max_fall: 60.0,
    step: 9.0 / 16.0,
    mantle: 1.0 + 11.0 / 16.0,
    mantle_speed: 4.5,
    reach: 5.0,
    flying: None,
};

/// The slowest and fastest flight, in metres per second.
pub const FLYING: (f64, f64) = (0.05, 100_000.0);
/// How much faster sprinting is while flying.
const FASTER: f64 = 5.0;

/// Something that the player wants to do, apart from walking.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Request {
    /// Not with the size of the hole.
    Dig(Target, Size),
    /// Blasts a rough hole. A mod does that, not the engine.
    Blast(Target),
    Place(Target, Size, MaterialId),
    /// Flies with this speed, or walks.
    Fly(Option<f64>),
    /// Goes to one of the places in [`scene::SITES`].
    Go(usize),
}

const DIG: &str = "sandbox:dig";
const PLACE: &str = "sandbox:place";
/// The only command here that is not registered below.
const BLAST: &str = "sandbox:blast";
const FLY: &str = "sandbox:fly";
const GO: &str = "sandbox:go";

impl Request {
    pub fn name(&self) -> Name {
        let name = match self {
            Self::Dig(..) => DIG,
            Self::Blast(_) => BLAST,
            Self::Place(..) => PLACE,
            Self::Fly(_) => FLY,
            Self::Go(_) => GO,
        };
        name.parse().expect("this is a name")
    }

    pub fn target(&self) -> Option<Target> {
        match self {
            Self::Dig(target, _) | Self::Blast(target) | Self::Place(target, ..) => Some(*target),
            Self::Fly(_) | Self::Go(_) => None,
        }
    }

    pub fn content(&self) -> Vec<u8> {
        let number = |size: &Size| {
            let index = SIZES.iter().position(|other| other == size);
            index.expect("there are no other sizes") as u8
        };
        match self {
            Self::Dig(_, size) => vec![number(size)],
            Self::Blast(_) => RADIUS.to_le_bytes().to_vec(),
            Self::Place(_, size, material) => {
                let [low, high] = material.0.to_le_bytes();
                vec![number(size), low, high]
            }
            Self::Fly(speed) => speed.map_or(vec![], |speed| speed.to_le_bytes().to_vec()),
            Self::Go(site) => vec![*site as u8],
        }
    }

    /// What will probably change. `None` if it is not worth asking: nothing would happen, or the
    /// player would be in the way.
    pub fn guess(&self, grid: &Grid, player: &Mover) -> Option<Vec<Change>> {
        let (part, material) = match *self {
            // Only the server knows what will happen.
            Self::Blast(_) | Self::Fly(_) | Self::Go(_) => return Some(vec![]),
            Self::Dig(target, size) => (Part::of(&target, size)?, MaterialId::AIR),
            Self::Place(target, size, material) => {
                let part = Part::of(&target, size)?;
                let blocks = grid.rules().materials.is_solid(material);
                if blocks && player.bounds().overlaps(&part.bounds()) {
                    return None;
                }
                (part, material)
            }
        };
        let changes = part.changes(grid, material)?;
        (!changes.is_empty()).then_some(changes)
    }
}

/// A new player at the first site.
pub fn spawn() -> Mover {
    let InSpace { space, pos } = scene::site(0).expect("there is a first site");
    Mover::new(space, Body::new(pos), ABILITIES).expect("the first site is a normal place")
}

pub fn register(server: &mut Server) {
    let mut add = |name: &str, handler: fn(&mut Transaction, &Caller, &[u8]) -> _| {
        server.register(name.parse().expect("this is a name"), handler);
    };
    add(DIG, dig);
    add(PLACE, place);
    add(FLY, fly);
    add(GO, go);
}

const NONSENSE: &str = "this command makes no sense";

fn size(number: u8) -> Result<Size, Failure> {
    let size = SIZES.get(usize::from(number)).ok_or(NONSENSE)?;
    Ok(*size)
}

fn dig(change: &mut Transaction, caller: &Caller, content: &[u8]) -> Result<(), Failure> {
    let (&[number], Some(target)) = (content, caller.target) else {
        return Err(NONSENSE.into());
    };
    fill(change, &target, size(number)?, MaterialId::AIR)
}

fn place(change: &mut Transaction, caller: &Caller, content: &[u8]) -> Result<(), Failure> {
    let (&[number, low, high], Some(target)) = (content, caller.target) else {
        return Err(NONSENSE.into());
    };
    let (size, material) = (size(number)?, MaterialId(u16::from_le_bytes([low, high])));
    let materials = &change.grid().rules().materials;
    if material == MaterialId::AIR || !materials.knows(material) {
        return Err("there is no such material".into());
    }
    let part = Part::of(&target, size).ok_or(NONSENSE)?;
    if materials.is_solid(material) && (change.players()).are_in(target.at.space, &part.bounds()) {
        return Err("somebody is in the way".into());
    }
    fill(change, &target, size, material)
}

fn fill(
    change: &mut Transaction,
    target: &Target,
    size: Size,
    material: MaterialId,
) -> Result<(), Failure> {
    let part = Part::of(target, size).ok_or(NONSENSE)?;
    let changes = part.changes(change.grid(), material);
    tools::apply(change, &changes.ok_or("nobody knows what is there")?)
}

fn fly(change: &mut Transaction, caller: &Caller, content: &[u8]) -> Result<(), Failure> {
    let flying = match content {
        [] => None,
        _ => {
            let speed = f64::from_le_bytes(content.try_into()?);
            if !(FLYING.0..=FLYING.1).contains(&speed) {
                return Err(NONSENSE.into());
            }
            let sprint_speed = (speed * FASTER).min(FLYING.1);
            Some(Flight {
                speed,
                sprint_speed,
            })
        }
    };
    let abilities = Abilities {
        flying,
        ..ABILITIES
    };
    Ok(change.set_abilities(caller.player, abilities)?)
}

fn go(change: &mut Transaction, caller: &Caller, content: &[u8]) -> Result<(), Failure> {
    let &[index] = content else {
        return Err(NONSENSE.into());
    };
    let site = scene::site(index.into()).ok_or("there is no such place")?;
    Ok(change.move_player(caller.player, site)?)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::DVec3;
    use hs_core::{
        id::PlayerId,
        pos::{ChunkPos, MicroPos, VoxelPos},
    };
    use hs_net::{
        clock::Clock,
        memory::{Link, pair},
    };
    use hs_server::{Settings, World};
    use hs_world::{
        chunk::Chunk,
        grid::{DEFAULT_MAX_REFINED, Rules},
        material::Materials,
    };

    use super::*;

    const STONE: MaterialId = MaterialId(1);
    /// Not solid.
    const BUSH: MaterialId = MaterialId(2);

    fn rules() -> Rules {
        Rules {
            max_refined: DEFAULT_MAX_REFINED,
            materials: Arc::new(Materials::new([true, false])),
        }
    }

    const PLAYER: PlayerId = PlayerId(7);

    /// Around the first site, there is nothing but air. One player is there.
    fn server() -> Server {
        let mut world = World::new(Grid::new(rules()));
        let InSpace { space, pos } = spawn().voxel();
        let middle = pos.chunk();
        for (x, y, z) in (0..27).map(|i| (i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1)) {
            let chunk = ChunkPos::new(middle.x() + x, middle.y() + y, middle.z() + z);
            let at = InSpace {
                space,
                pos: chunk.unwrap(),
            };
            world.grid.insert(at, Chunk::uniform(MaterialId::AIR));
        }
        let mut server = Server::new(world, Settings::default(), |_| spawn());
        let (ours, theirs) = pair(&Clock::manual(), Link::default());
        server.connect(Box::new(theirs));
        let _client = hs_client::Client::connect(Box::new(ours), PLAYER, rules().materials);
        server.tick();
        server
    }

    /// Runs the handler that a client would reach with this.
    fn run(server: &mut Server, request: &Request) -> Result<(), Failure> {
        send(server, request, &request.content())
    }

    fn send(server: &mut Server, request: &Request, content: &[u8]) -> Result<(), Failure> {
        let caller = Caller {
            player: PLAYER,
            target: request.target(),
        };
        let handler = match request {
            Request::Dig(..) => dig,
            Request::Blast(_) => panic!("only a mod can do that"),
            Request::Place(..) => place,
            Request::Fly(_) => fly,
            Request::Go(_) => go,
        };
        server.transact(|change| handler(change, &caller, content))
    }

    fn near(x: i64, y: i64, z: i64, micro: Option<[u8; 3]>) -> Target {
        let InSpace { space, pos } = spawn().voxel();
        Target {
            at: InSpace {
                space,
                pos: pos.offset(x, y, z).unwrap(),
            },
            micro: micro.map(|[x, y, z]| MicroPos::new(x, y, z).unwrap()),
        }
    }

    fn solid(server: &Server, at: InSpace<VoxelPos>) -> MaterialId {
        server.world().grid.cell(at).unwrap().solid.material()
    }

    #[test]
    fn what_a_client_expects_is_what_the_server_does() {
        let mut server = server();
        let player = spawn();
        let targets = [
            near(2, 0, 0, None),
            near(2, 1, 0, Some([3, 9, 15])),
            near(2, 0, 0, Some([3, 9, 15])),
        ];
        let sizes = SIZES.into_iter().filter(|size| *size != Size::Hole);
        for (index, size) in sizes.enumerate().cycle().take(60) {
            let target = targets[(index + usize::from(size == Size::Voxel)) % 3];
            for request in [
                Request::Place(target, size, STONE),
                Request::Dig(target, size),
            ] {
                let guess = request.guess(&server.world().grid, &player);
                let before = server.world().grid.chunk(chunk_of(&target)).unwrap();
                let before = before.clone();
                let mut expected = Grid::new(rules());
                expected.insert(chunk_of(&target), before.clone());
                let mut edit = expected.edit();
                for change in guess.iter().flatten() {
                    match *change {
                        Change::Voxel(at, material) => edit.set(at, material).unwrap(),
                        Change::Micro(at, micro, material) => {
                            edit.set_micro(at, micro, material).unwrap()
                        }
                    };
                }
                edit.commit();
                let done = run(&mut server, &request).is_ok();
                let after = server.world().grid.chunk(chunk_of(&target)).unwrap();
                assert!(expected.chunk(chunk_of(&target)).unwrap() == after);
                let again = request.guess(&server.world().grid, &player);
                assert_eq!(again, None, "there is nothing left to do");
                // Whatever the client does not even ask for would change nothing.
                assert!(guess.is_some() && done || after == &before);
            }
        }
    }

    fn chunk_of(target: &Target) -> InSpace<ChunkPos> {
        InSpace {
            space: target.at.space,
            pos: target.at.pos.chunk(),
        }
    }

    #[test]
    fn nothing_can_be_placed_where_somebody_is() {
        let mut server = server();
        for (target, size) in [
            (near(0, 0, 0, None), Size::Voxel),
            (near(0, 1, 0, None), Size::Voxel),
            (near(0, 1, 0, Some([8, 11, 8])), Size::Cube(1)),
        ] {
            let request = Request::Place(target, size, STONE);
            assert_eq!(request.guess(&server.world().grid, &spawn()), None);
            let refused = run(&mut server, &request).unwrap_err();
            assert_eq!(refused.0, "somebody is in the way");
        }
        // Right below the feet, right above the head, and right beside a player who is 5/8 wide.
        for (target, size) in [
            (near(0, -1, 0, None), Size::Voxel),
            (near(0, 1, 0, Some([8, 12, 8])), Size::Cube(4)),
            (near(0, 1, 0, Some([13, 0, 0])), Size::Cube(1)),
        ] {
            let request = Request::Place(target, size, STONE);
            assert!(request.guess(&server.world().grid, &spawn()).is_some());
            run(&mut server, &request).unwrap();
        }
        assert_eq!(solid(&server, near(0, -1, 0, None).at), STONE);
        // Nobody is in the way of something that they can stand in.
        let inside = near(0, 0, 0, None);
        let request = Request::Place(inside, Size::Voxel, BUSH);
        assert!(request.guess(&server.world().grid, &spawn()).is_some());
        run(&mut server, &request).unwrap();
        assert_eq!(solid(&server, inside.at), BUSH);
    }

    #[test]
    fn nonsense_is_refused_and_changes_nothing() {
        let mut server = server();
        let (voxel, micro) = (near(1, 0, 0, None), near(1, 0, 0, Some([0; 3])));
        let dig = |target| Request::Dig(target, Size::Voxel);
        let place = |target| Request::Place(target, Size::Voxel, STONE);
        let (fly, go) = (Request::Fly(None), Request::Go(0));
        let speed = |speed: f64| speed.to_le_bytes().to_vec();
        for (request, content) in [
            (dig(voxel), vec![]),
            (dig(voxel), vec![6]),
            (dig(voxel), vec![4, 0]),
            // Sizes that do not fit to the target.
            (dig(voxel), vec![0]),
            (dig(voxel), vec![5]),
            (dig(micro), vec![4]),
            // Only a mod can do that.
            (dig(micro), vec![5]),
            (place(voxel), vec![4]),
            (place(voxel), vec![4, 0, 0]),
            (place(voxel), vec![4, 3, 0]),
            (place(voxel), vec![4, 1, 1]),
            (place(voxel), vec![4, 1, 0, 0]),
            (place(voxel), vec![5, 1, 0]),
            (fly, vec![1, 2, 3]),
            (fly, speed(f64::NAN)),
            (fly, speed(0.0)),
            (fly, speed(-5.0)),
            (fly, speed(100_001.0)),
            (go, vec![]),
            (go, vec![scene::SITES.len() as u8]),
        ] {
            let result = send(&mut server, &request, &content);
            assert!(result.is_err(), "{request:?} with {content:?}");
        }
        assert_eq!(server.world().players.get(PLAYER), Some(&spawn()));
        assert_eq!(solid(&server, voxel.at), MaterialId::AIR);
        // Nobody knows what is there.
        let far = Target {
            at: InSpace {
                pos: VoxelPos::MAX,
                ..voxel.at
            },
            micro: None,
        };
        assert!(run(&mut server, &dig(far)).is_err());
        assert_eq!(dig(far).guess(&server.world().grid, &spawn()), None);
    }

    #[test]
    fn players_can_fly_and_visit_every_site() {
        let mut server = server();
        let player = |server: &Server| *server.world().players.get(PLAYER).unwrap();
        for speed in [FLYING.0, 10.0, 50_000.0, FLYING.1] {
            run(&mut server, &Request::Fly(Some(speed))).unwrap();
            let flight = player(&server).abilities().flying.unwrap();
            assert_eq!(flight.speed, speed);
            assert_eq!(flight.sprint_speed, (speed * 5.0).min(FLYING.1));
        }
        for (index, (name, place)) in scene::SITES.iter().enumerate() {
            run(&mut server, &Request::Go(index)).unwrap();
            let at = player(&server).body().at;
            assert_eq!(at.floor(), DVec3::from(place.map(|n| n as f64)), "{name}");
        }
        assert!(player(&server).abilities().flying.is_some());
        run(&mut server, &Request::Fly(None)).unwrap();
        assert_eq!(player(&server).abilities(), &ABILITIES);
    }
}
