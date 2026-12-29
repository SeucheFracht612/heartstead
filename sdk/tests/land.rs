//! What the SDK does for generators, compared with the simplest possible ways to do the same.

use std::{
    collections::BTreeMap,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use heartstead::worldgen::{prelude::*, testing::World};
use hs_core::pos::{ChunkPos, LocalPos, WORLD_LIMIT};
use hs_mod::{Content, Lookup};
use hs_world::{
    chunk::{Brick as Microvoxels, Solid},
    material::MaterialId,
};

/// These generators take the place of the one that the mod `lands` has.
fn world<G: Generator>(seed: u64) -> World<G> {
    World::with(folder(), "lands", seed)
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mods")
}

const NAMES: [&str; 4] = ["lands:rock", "lands:earth", "lands:wood", "lands:leaf"];

/// Air and the others.
fn materials<G: Generator>(start: &Start<G>) -> Result<Vec<Material>> {
    let others = NAMES.iter().map(|name| start.material(name));
    [Ok(Material::AIR)].into_iter().chain(others).collect()
}

/// The same for the engine.
fn ids() -> Vec<MaterialId> {
    let content = Content::load(&[folder()]).unwrap();
    let is_lands = |one: &hs_mod::Mod| one.folder.ends_with("/lands");
    let by = content.mods().iter().position(is_lands).unwrap();
    let lookup = Lookup::new(Arc::new(content), by);
    let others = NAMES.map(|name| lookup.material(name).unwrap());
    [MaterialId::AIR].into_iter().chain(others).collect()
}

/// A few chunks everywhere, also at the edges.
fn places() -> Vec<ChunkPos> {
    let edge = WORLD_LIMIT / 32;
    let mut places = vec![];
    for x in [-edge, -1, 0, edge - 1] {
        for y in [-1, 0, 1] {
            places.push(ChunkPos::new(x, y, -x - 1).unwrap());
        }
    }
    places
}

// Volumes, columns, and plans

/// Checks itself in every call.
struct Shapes {
    plan: Plan<[i64; 3]>,
}

fn smooth(x: i64, y: i64, z: i64) -> f32 {
    ((x % 97) * 3 - (y % 31) * 5 + (z % 53) * 7 + (x ^ y ^ z) % 19) as f32
}

impl Generator for Shapes {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        let plan = start.plan(40, |_, cell: &Cell| {
            assert_eq!((cell.low(), cell.size()), ([cell.x * 40, cell.z * 40], 40));
            Ok([cell.x, 7, cell.z])
        });
        start.terrain(Self::volumes);
        start.terrain(Self::columns);
        start.terrain(Self::plans);
        Ok(Self { plan })
    }
}

fn voxels(area: &Terrain) -> Vec<[i64; 3]> {
    let along = |axis: usize| {
        let step = area.step() as usize;
        (area.low()[axis]..=area.high()[axis]).step_by(step)
    };
    let mut voxels = vec![];
    for y in along(1) {
        for z in along(2) {
            voxels.extend(along(0).map(|x| [x, y, z]));
        }
    }
    voxels
}

impl Shapes {
    fn volumes(&self, area: &mut Terrain) -> Result {
        for every in [1, 2, 4, 8, 16, 32] {
            let volume = area.volume(every, smooth);
            for at in voxels(area) {
                // From the corners of the cube around it.
                let low = at.map(|n| n.div_euclid(every) * every);
                let inside = [0, 1, 2].map(|axis| (at[axis] - low[axis]) as f64 / every as f64);
                let mut expected = 0.0;
                for corner in 0..8 {
                    let far = [corner & 1, corner >> 1 & 1, corner >> 2 & 1];
                    let share = [0, 1, 2].map(|axis| match far[axis] {
                        0 => 1.0 - inside[axis],
                        _ => inside[axis],
                    });
                    let [x, y, z] = [0, 1, 2].map(|axis| low[axis] + far[axis] * every);
                    let share: f64 = share.iter().product();
                    if share > 0.0 {
                        expected += share * f64::from(smooth(x, y, z));
                    }
                }
                let value = f64::from(volume.at(at));
                assert!(
                    (value - expected).abs() < 1e-3,
                    "every {every} m at {at:?}: {value}, not {expected}"
                );
            }
        }
        Ok(())
    }

    fn columns(&self, area: &mut Terrain) -> Result {
        let columns = area.columns(|x, z| (x, z));
        for [x, _, z] in voxels(area) {
            assert_eq!(*columns.at(x, z), (x, z));
        }
        assert_eq!(columns.iter().count(), 32 * 32);
        let mut seen = vec![];
        area.fill(|at, before| {
            seen.push(at);
            before
        });
        assert_eq!(seen, voxels(area));
        Ok(())
    }

    fn plans(&self, area: &mut Terrain) -> Result {
        let ([x0, _, z0], [x1, _, z1]) = (area.low(), area.high());
        // More than it can remember, and each of them twice.
        let wide = 5 * 40;
        for _ in 0..2 {
            for x in (x0..x0 + wide).step_by(10) {
                for z in (z0..z0 + wide).step_by(10) {
                    let expected = [x.div_euclid(40), 7, z.div_euclid(40)];
                    assert_eq!(*self.plan.at(x, z), expected);
                }
            }
        }
        if area.step() > 4 {
            // There would be too many.
            return Ok(());
        }
        let near = self.plan.within([x0 - 7, z0 - 7], [x1 + 7, z1 + 7]);
        let near: Vec<_> = (near.iter())
            .map(|(cell, content)| {
                assert_eq!([cell.x, 7, cell.z], **content);
                (cell.z, cell.x)
            })
            .collect();
        let mut expected = vec![];
        for z in z0 - 7..=z1 + 7 {
            for x in x0 - 7..=x1 + 7 {
                expected.push((z.div_euclid(40), x.div_euclid(40)));
            }
        }
        expected.sort();
        expected.dedup();
        assert_eq!(near, expected);
        Ok(())
    }
}

#[test]
fn volumes_columns_and_plans_are_what_they_should_be() {
    let world = world::<Shapes>(1);
    for at in places() {
        world.worldgen().terrain(at).unwrap();
    }
    for step in [2, 4, 16, 64] {
        world
            .worldgen()
            .samples([step * -7, 0, step * 5], step)
            .unwrap();
    }
}

/// How often [`Wide`] has begun with its terrain.
static BEGUN: AtomicUsize = AtomicUsize::new(0);

struct Wide {
    plan: Plan<u8>,
}

impl Generator for Wide {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.terrain(|this, _| {
            BEGUN.fetch_add(1, Ordering::Relaxed);
            assert_eq!(this.plan.within([-100, -100], [100, 100]).len(), 25);
            Ok(())
        });
        let plan = start.plan(50, |_, _| Ok(0));
        Ok(Self { plan })
    }
}

/// Whenever a plan is not there yet, a call has to begin again.
#[test]
fn whoever_needs_many_cells_of_a_plan_asks_for_all_of_them_at_once() {
    let world = world::<Wide>(1);
    world
        .worldgen()
        .chunk(ChunkPos::new(0, 0, 0).unwrap())
        .unwrap();
    assert_eq!(BEGUN.load(Ordering::Relaxed), 2);
}

// Changing voxels

/// Changes voxels at random, and never looks at anything else.
struct Changes(Vec<Material>);

#[derive(Clone, Copy)]
enum Change {
    Set(usize),
    Replace(usize, usize),
    /// The first one is the parent. Half of it is made of the second one, and the rest of the last.
    Brick(usize, usize, usize),
}

/// What happens to which voxel, counted from the lowest one of the chunk. Some are outside.
fn changes(seed: u64, stage: i64) -> Vec<([i64; 3], Change)> {
    let mut rng = Seed(seed).at(stage, 0, 0);
    // Sometimes nothing, and sometimes the same voxel several times.
    let count = [0, 1, 30, 400][rng.below(4) as usize];
    let mut any = || rng.below(5) as usize;
    let mut changes = vec![];
    for _ in 0..count {
        let change = match any() {
            0 | 1 => Change::Set(any()),
            2 => Change::Brick(any(), any(), any()),
            _ => Change::Replace(any(), any()),
        };
        // The corners of the chunk, where the most can go wrong.
        let at = [any(), any(), any()].map(|n| [-1, 0, 1, 31, 32][n]);
        changes.push((at, change));
    }
    changes
}

impl Generator for Changes {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.terrain(|this, area| {
            let low = area.low();
            area.fill(|at, _| this.0[ground(at, low)]);
            for (at, change) in changes(1000 + low[0] as u64, 0) {
                let at = [0, 1, 2].map(|axis| low[axis] + at[axis]);
                if let Change::Brick(parent, low, high) = change {
                    area.set_brick(at, this.0[parent], &this.brick(low, high));
                }
            }
            Ok(())
        });
        for stage in 1..3 {
            start
                .features(move |this, area| this.change(area, stage))
                .looks(1);
        }
        materials(start).map(Self)
    }
}

/// The material below everything else.
fn ground(at: [i64; 3], low: [i64; 3]) -> usize {
    ((at[0] - low[0]) + (at[1] - low[1]) / 2 + (at[2] - low[2]) / 3) as usize % 5
}

impl Changes {
    fn brick(&self, low: usize, high: usize) -> Brick {
        let mut brick = Brick::filled(self.0[high]);
        for (at, cell) in brick.iter_mut() {
            if at.y() < 8 {
                *cell = self.0[low];
            }
        }
        brick
    }

    fn change(&self, area: &mut Features, stage: i64) -> Result {
        let low = area.low();
        let place = |at: [i64; 3]| [0, 1, 2].map(|axis| low[axis] + at[axis]);
        let before: Vec<_> = (0..125)
            .map(|n| place([n % 5, n / 5 % 5, n / 25].map(|n| [-1, 0, 1, 31, 32][n as usize])))
            .map(|at| (at, area.get(at)))
            .collect();
        for (at, change) in changes(1000 + low[0] as u64, stage) {
            let at = place(at);
            match change {
                Change::Set(material) => area.set(at, self.0[material]),
                Change::Replace(old, new) => area.replace(at, self.0[old], self.0[new]),
                Change::Brick(parent, low, high) => {
                    area.set_brick(at, self.0[parent], &self.brick(low, high));
                }
            }
        }
        // Nobody can see what features do.
        for (at, material) in before {
            assert_eq!(area.get(at), material);
        }
        Ok(())
    }
}

#[test]
fn features_change_exactly_what_they_say() {
    let (world, ids) = (world::<Changes>(1), ids());
    let mut refined = 0;
    for x in 1..60 {
        let at = ChunkPos::new(x, 3, -2).unwrap();
        // The material, and both materials of its microvoxels.
        type Voxel = (usize, Option<(usize, usize)>);
        let mut expected: BTreeMap<[i64; 3], Voxel> = BTreeMap::new();
        for index in 0..32 * 32 * 32 {
            let place = [index % 32, index / 1024, index / 32 % 32];
            expected.insert(place, (ground(place, [0; 3]), None));
        }
        for stage in 0..3 {
            for (place, change) in changes(1000 + x as u64 * 32, stage) {
                let Some(voxel) = expected.get_mut(&place) else {
                    continue;
                };
                match change {
                    Change::Brick(_, low, high) if low == high => *voxel = (low, None),
                    Change::Brick(parent, low, high) => *voxel = (parent, Some((low, high))),
                    // The terrain only knows bricks.
                    _ if stage == 0 => {}
                    Change::Set(material) => *voxel = (material, None),
                    Change::Replace(old, new) if voxel.0 == old => *voxel = (new, None),
                    Change::Replace(..) => {}
                }
            }
        }
        let chunk = world.worldgen().chunk(at).unwrap();
        for ([x, y, z], (material, brick)) in expected {
            let local = LocalPos::new(x as u8, y as u8, z as u8).unwrap();
            let expected = brick.map(|(low, high)| {
                let cells: Vec<_> = (0..4096)
                    .map(|index| ids[if index / 256 < 8 { low } else { high }])
                    .collect();
                Microvoxels::from_cells(&cells)
            });
            refined += u32::from(expected.is_some());
            let own = match chunk.cell(local).solid {
                Solid::Whole(material) => (material, None),
                Solid::Refined { parent, brick } => (parent, Some(brick.clone())),
            };
            assert_eq!(own, (ids[material], expected), "{at:?} {x} {y} {z}");
        }
    }
    assert!(refined > 100, "{refined}");
}

// Finding places

/// Writes down what it finds.
struct Finder {
    materials: Vec<Material>,
    looks: i64,
}

type Spots = BTreeMap<[i64; 3], u64>;

/// What was found, in which area: its lowest and highest place, and how far it looked.
type Found = ([i64; 3], [i64; 3], i64, Spots, Spots);

static FOUND: Mutex<Vec<Found>> = Mutex::new(vec![]);

const SIZE: i64 = 7;

/// Something with holes in it.
fn is_solid([x, y, z]: [i64; 3]) -> bool {
    (x * 3 + y * 5 + z * 7 + x * y).rem_euclid(11) < 5
}

impl Generator for Finder {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.terrain(|this, area| {
            area.fill(|at, _| this.materials[usize::from(is_solid(at))]);
            Ok(())
        });
        let looks = start.seed("looks").at(0, 0, 0).below(33);
        start.features(Self::find).looks(looks);
        Ok(Self {
            materials: materials(start)?,
            looks: looks.into(),
        })
    }
}

impl Finder {
    fn find(&self, area: &mut Features) -> Result {
        let mut flat = Spots::new();
        for ([x, z], mut rng) in area.scatter("flat", SIZE) {
            assert_eq!(flat.insert([x, 0, z], rng.next_u64()), None);
            let (low, high) = (area.low()[1] - self.looks, area.high()[1] + self.looks);
            let is_ground = |y: &i64| is_solid([x, *y, z]) && !is_solid([x, y + 1, z]);
            let expected = (low..high).filter(is_ground);
            let expected: Vec<_> = expected.map(|y| (y, self.materials[1])).collect();
            assert_eq!(area.surfaces(x, z), expected);
        }
        let mut deep = Spots::new();
        for (at, mut rng) in area.scatter_3d("deep", SIZE) {
            assert_eq!(deep.insert(at, rng.next_u64()), None);
        }
        let found = (area.low(), area.high(), self.looks, flat, deep);
        FOUND.lock().unwrap().push(found);
        Ok(())
    }
}

/// Whoever looks at a place has to find the same there, from wherever they look.
#[test]
fn everyone_finds_the_same_spots() {
    for seed in 0..4 {
        let world = world::<Finder>(seed);
        for x in -1..2 {
            for y in -1..1 {
                for z in 0..2 {
                    let at = ChunkPos::new(x, y, z).unwrap();
                    world.worldgen().chunk(at).unwrap();
                }
            }
        }
        let found = std::mem::take(&mut *FOUND.lock().unwrap());
        let (mut all_flat, mut all_deep) = (Spots::new(), Spots::new());
        for (.., flat, deep) in &found {
            for (all, own) in [(&mut all_flat, flat), (&mut all_deep, deep)] {
                for (at, random) in own {
                    // The randomness goes on in the same way.
                    assert_eq!(all.entry(*at).or_insert(*random), random);
                }
            }
        }
        for (low, high, looks, flat, deep) in &found {
            let is_near = |at: &[i64; 3], axes: &[usize]| {
                axes.iter()
                    .all(|axis| (low[*axis] - looks..=high[*axis] + looks).contains(&at[*axis]))
            };
            let expected = all_flat.keys().filter(|at| is_near(at, &[0, 2]));
            assert!(flat.keys().eq(expected), "seed {seed}");
            let expected = all_deep.keys().filter(|at| is_near(at, &[0, 1, 2]));
            assert!(deep.keys().eq(expected), "seed {seed}");
        }
        // One in each square, and one in each cube.
        let square = |at: &[i64; 3]| at.map(|n| n.div_euclid(SIZE));
        for (all, axes) in [(&all_flat, &[0, 2][..]), (&all_deep, &[0, 1, 2])] {
            let mut squares: Vec<_> = all.keys().map(square).collect();
            squares.sort();
            assert!(squares.is_sorted_by(|a, b| a < b), "seed {seed}");
            let is_inside = |square: &&[i64; 3]| {
                let range = |axis: usize| match axis {
                    0 => -32..64,
                    1 => -32..32,
                    _ => 0..64,
                };
                axes.iter().all(|axis| {
                    let low = square[*axis] * SIZE;
                    range(*axis).contains(&low) && range(*axis).contains(&(low + SIZE - 1))
                })
            };
            let inside = squares.iter().filter(is_inside).count();
            // The whole squares between these borders.
            let count = |axis: usize| match axis {
                0 => 13,
                _ => 8 + usize::from(axis == 2),
            };
            let expected: usize = axes.iter().map(|axis| count(*axis)).product();
            assert_eq!(inside, expected, "seed {seed}");
        }
        // They are not all at the same place of their square.
        let local = |at: &[i64; 3]| at.map(|n| n.rem_euclid(SIZE));
        let mut locals: Vec<_> = all_flat.keys().map(local).collect();
        locals.sort();
        locals.dedup();
        assert!(locals.len() > 40, "{}", locals.len());
    }
}

// Seams

/// Makes poles with a roof. The number says what is wrong with them.
struct Poles<const WRONG: u32>(Vec<Material>);

impl<const WRONG: u32> Generator for Poles<WRONG> {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.terrain(|this, area| {
            let low = area.low();
            area.fill(|at, _| match (at[1] < 0, WRONG == 1 && at == low) {
                (true, _) => this.0[1],
                (_, true) => this.0[2],
                _ => Material::AIR,
            });
            Ok(())
        });
        start
            .features(|this, area| {
                for ([x, z], _) in area.scatter("poles", 11) {
                    for y in 0..6 {
                        area.set([x, y, z], this.0[3]);
                    }
                    for n in -3..=3 {
                        area.set([x + n, 6, z], this.0[4]);
                    }
                }
                Ok(())
            })
            // Not enough for a roof.
            .looks(if WRONG == 2 { 0 } else { 3 });
        start.begin_at(|_| Ok([5, 6, 7]));
        materials(start).map(Self)
    }
}

fn check_seams<const WRONG: u32>(seed: u64) -> Result<(), String> {
    let world = world::<Poles<WRONG>>(seed);
    assert_eq!(world.begins_at(), [5, 6, 7]);
    assert_eq!(world.get([1, -1, 1]), world.material("lands:rock"));
    assert_eq!(world.get([1, 40, 1]), Material::AIR);
    let result = panic::catch_unwind(AssertUnwindSafe(|| world.check_seams([-20, 3, 40])));
    result.map_err(|payload| *payload.downcast::<String>().unwrap())
}

#[test]
fn seams_are_found() {
    for seed in 0..5 {
        assert_eq!(check_seams::<0>(seed), Ok(()));
        let ends = "depends on where chunks begin";
        let what = check_seams::<1>(seed).unwrap_err();
        assert!(what.starts_with("the terrain at ") && what.ends_with(ends));
        let what = check_seams::<2>(seed).unwrap_err();
        assert!(what.starts_with("a feature at ") && what.ends_with(ends));
    }
}
