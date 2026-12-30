//! Random generators, compared with a second implementation that knows nothing about stages,
//! chunks, or threads. And generators that do whatever they should not.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    panic::{self, AssertUnwindSafe},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
};

use hs_core::{
    pos::{ChunkPos, LocalPos, MicroPos, VoxelPos, WORLD_LIMIT},
    rng::{Rng, Seed},
};
use hs_mod::{
    Content, PlainKind, Source,
    worldgen::{
        Code, Fault, FeatureKind, Halted, Handlers, Missing, PlanKind, Questions, Running,
        Settings, Solids, Started, Work, Worldgen,
    },
};
use hs_world::{
    chunk::{Brick, Chunk},
    material::MaterialId,
};

const MATERIALS: [&str; 5] = ["stone", "dirt", "ore", "wood", "moss"];

fn content(ids: &[&str]) -> Arc<Content> {
    let source = |id: &&str| {
        let mut manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"");
        if *id == "c" {
            manifest += "\n[optional]\na = \"1\"";
        }
        let mut files = BTreeMap::from([("mod.toml".to_owned(), manifest)]);
        if Some(id) == ids.last() {
            let materials = MATERIALS.map(|name| {
                format!("[material.{name}]\ncolor = \"#808080\"\n\"{id}:hardness\" = 1\n")
            });
            let property = "[property.material.hardness]\ntype = \"number\"\n";
            files.insert(
                "data/materials.toml".to_owned(),
                property.to_owned() + &materials.concat(),
            );
        }
        Source {
            folder: format!("mods/{id}"),
            files,
            ..Source::default()
        }
    };
    Arc::new(Content::resolve(ids.iter().map(source).collect()).unwrap())
}

// Generators made of closures

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Asked {
    Plan(usize, [i64; 2]),
    Terrain(usize),
    Features(usize),
    Beginning,
}

enum Stop {
    Halted,
    Refused(String),
    Broken(String),
}

impl From<Halted> for Stop {
    fn from(_: Halted) -> Self {
        Self::Halted
    }
}

/// Gets how often this copy was called before.
type Run = dyn Fn(u32, Asked, &mut Work) -> Result<Vec<u8>, Stop> + Send + Sync;

#[derive(Clone)]
struct Closure {
    handlers: Handlers,
    run: Arc<Run>,
}

struct Copy {
    calls: u32,
    run: Arc<Run>,
}

impl Code for Closure {
    fn start(&self, _: Seed, questions: Questions) -> (Questions, Result<Started, String>) {
        let copy = Copy {
            calls: 0,
            run: self.run.clone(),
        };
        let started = Started {
            handlers: self.handlers.clone(),
            copy: Box::new(copy),
        };
        (questions, Ok(started))
    }

    fn content(&self) -> &[u8] {
        b"always the same"
    }
}

impl Copy {
    fn call(&mut self, asked: Asked, mut work: Work) -> (Work, Result<Vec<u8>, Fault>) {
        let result = (self.run)(self.calls, asked, &mut work);
        self.calls += 1;
        let result = result.map_err(|stop| match stop {
            Stop::Halted => Fault::Broken("this is never shown".to_owned()),
            Stop::Refused(why) => Fault::Refused(why),
            Stop::Broken(why) => Fault::Broken(why),
        });
        (work, result)
    }
}

impl Running for Copy {
    fn plan(&mut self, plan: usize, cell: [i64; 2], work: Work) -> (Work, Result<Vec<u8>, Fault>) {
        self.call(Asked::Plan(plan, cell), work)
    }

    fn terrain(&mut self, function: usize, work: Work) -> (Work, Result<(), Fault>) {
        let (work, result) = self.call(Asked::Terrain(function), work);
        (work, result.map(drop))
    }

    fn features(&mut self, function: usize, work: Work) -> (Work, Result<(), Fault>) {
        let (work, result) = self.call(Asked::Features(function), work);
        (work, result.map(drop))
    }

    fn beginning(&mut self, work: Work) -> (Work, Result<[i64; 3], Fault>) {
        let (work, result) = self.call(Asked::Beginning, work);
        let place = |bytes: Vec<u8>| {
            let number = |n: usize| i64::from_le_bytes(bytes[n * 8..][..8].try_into().unwrap());
            [number(0), number(1), number(2)]
        };
        (work, result.map(place))
    }
}

fn plans(sizes: &[u32]) -> Vec<PlanKind> {
    let kind = |(n, size): (usize, &u32)| PlanKind {
        name: format!("plan{n}"),
        size: *size,
    };
    sizes.iter().enumerate().map(kind).collect()
}

fn terrain(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("terrain{n}")).collect()
}

fn features(looks: &[u32]) -> Vec<FeatureKind> {
    let kind = |(n, looks): (usize, &u32)| FeatureKind {
        name: format!("feature{n}"),
        looks: *looks,
    };
    looks.iter().enumerate().map(kind).collect()
}

/// One generator that does what the closure says.
fn one(
    handlers: Handlers,
    settings: Settings,
    run: impl Fn(u32, Asked, &mut Work) -> Result<Vec<u8>, Stop> + Send + Sync + 'static,
) -> Worldgen {
    let run = Arc::new(run);
    let code: Box<dyn Code> = Box::new(Closure { handlers, run });
    Worldgen::new(&content(&["a"]), Seed(1), settings, [(0, code)]).unwrap()
}

// Random generators

/// What a random generator does. Every function here only depends on its arguments.
#[derive(Debug, Clone)]
struct Program {
    seed: u64,
    plans: Vec<Plan>,
    terrain: Vec<Layer>,
    features: Vec<Things>,
}

#[derive(Debug, Clone)]
struct Plan {
    size: i64,
    /// Which cells of earlier plans it reads, next to its own.
    reads: Vec<(usize, [i64; 2])>,
    /// It fails for one in this many cells.
    fails: u32,
}

#[derive(Debug, Clone)]
struct Layer {
    plan: Option<usize>,
    /// How large the lumps are.
    scale: i64,
    /// It fails for one in this many cubes of 128 m.
    fails: u32,
}

#[derive(Debug, Clone)]
struct Things {
    plan: Option<usize>,
    looks: i64,
    /// It fails for one in this many things.
    fails: u32,
}

/// What a voxel looks like.
#[derive(Debug, Clone, PartialEq)]
struct Voxel {
    material: u16,
    /// Above which microvoxel it consists of another material.
    brick: Option<(u16, u16)>,
}

const AIR: Voxel = Voxel {
    material: 0,
    brick: None,
};

type Bytes = Result<Vec<u8>, Stop>;

impl Program {
    fn random(rng: &mut Rng) -> Self {
        let plan_count = rng.below(4) as usize;
        let failing = rng.below(3) == 0;
        let fails = |rng: &mut Rng, many: u32| match failing && rng.below(2) == 0 {
            true => many,
            false => u32::MAX,
        };
        let plans: Vec<_> = (0..plan_count)
            .map(|n| Plan {
                size: 32 + i64::from(rng.below(200)),
                reads: (0..if n == 0 { 0 } else { rng.below(4) })
                    .map(|_| {
                        let near = [0; 2].map(|_: i64| i64::from(rng.below(3)) - 1);
                        (rng.below(n as u32) as usize, near)
                    })
                    .collect(),
                fails: fails(rng, 20),
            })
            .collect();
        let plan = |rng: &mut Rng| match plan_count {
            0 => None,
            count => (rng.below(4) > 0).then(|| rng.below(count as u32) as usize),
        };
        Self {
            seed: rng.next_u64(),
            terrain: (0..1 + rng.below(2))
                .map(|_| Layer {
                    plan: plan(rng),
                    scale: 1 + i64::from(rng.below(40)),
                    fails: fails(rng, 10),
                })
                .collect(),
            features: (0..rng.below(4))
                .map(|_| Things {
                    plan: plan(rng),
                    looks: [0, 5, 32][rng.below(3) as usize],
                    fails: fails(rng, 2_000),
                })
                .collect(),
            plans,
        }
    }

    fn at(&self, what: u64, [x, y, z]: [i64; 3]) -> Rng {
        Seed(self.seed ^ what << 32).at(x, y, z)
    }

    /// `read` returns cells of earlier plans.
    fn plan(&self, n: usize, cell: [i64; 2], read: impl Fn(usize, [i64; 2]) -> Bytes) -> Bytes {
        let plan = &self.plans[n];
        let mut rng = self.at(100 + n as u64, [cell[0], 0, cell[1]]);
        let mut sum = rng.next_u64();
        for (other, [x, z]) in &plan.reads {
            // Next to the cell that has the same corner.
            let own = cell.map(|n| (n * plan.size).div_euclid(self.plans[*other].size));
            for byte in read(*other, [own[0] + x, own[1] + z])? {
                sum = Seed(sum).at(i64::from(byte), 0, 0).next_u64();
            }
        }
        match rng.below(plan.fails) {
            0 => Err(Stop::Refused("this cell is bad".to_owned())),
            _ => Ok(sum.to_le_bytes()[..rng.below(9) as usize].to_vec()),
        }
    }

    /// Which plan a stage reads at a place, and which cell of it.
    fn cell(&self, plan: Option<usize>, x: i64, z: i64) -> Option<(usize, [i64; 2])> {
        let plan = plan?;
        let size = self.plans[plan].size;
        Some((plan, [x.div_euclid(size), z.div_euclid(size)]))
    }

    fn layer_fails(&self, n: usize, at: [i64; 3]) -> bool {
        let mut rng = self.at(200 + n as u64, at.map(|n| n.div_euclid(128)));
        rng.below(self.terrain[n].fails) == 0
    }

    /// What a layer turns a voxel into.
    fn layer(&self, n: usize, at: [i64; 3], plan: Option<&[u8]>, before: Voxel) -> Voxel {
        // So some chunks stay as they were.
        if at[1].div_euclid(64) % 2 != 0 {
            return before;
        }
        let layer = &self.terrain[n];
        let mut lump = self.at(300 + n as u64, at.map(|n| n.div_euclid(layer.scale)));
        let byte = |bytes: &[u8]| bytes.get(at[0].rem_euclid(8) as usize).copied();
        let plan = u32::from(plan.and_then(byte).unwrap_or(0));
        let material = match (lump.below(256) + plan) % 8 {
            material @ 0..6 => material as u16,
            _ => before.material,
        };
        let mut own = self.at(400 + n as u64, at);
        match own.below(500) {
            0 => match refined(&mut own, material) {
                whole if whole.brick.is_none() && whole.material == before.material => before,
                voxel => voxel,
            },
            _ if material == before.material => before,
            _ => Voxel {
                material,
                brick: None,
            },
        }
    }

    /// Everything that a stage of features puts at a voxel. `near` is the terrain.
    fn things(
        &self,
        n: usize,
        low: [i64; 3],
        size: i64,
        plan: impl Fn(usize, [i64; 2]) -> Bytes,
        near: impl Fn([i64; 3]) -> Result<u16, Stop>,
        mut set: impl FnMut([i64; 3], Voxel),
    ) -> Result<(), Stop> {
        const GRID: i64 = 8;
        let things = &self.features[n];
        let reach = (things.looks / 2).min(6);
        let looks = (things.looks - reach).min(20);
        let cells = |axis: usize| {
            let first = (low[axis] - reach).div_euclid(GRID);
            first..=(low[axis] + size - 1 + reach).div_euclid(GRID)
        };
        for y in cells(1) {
            for z in cells(2) {
                for x in cells(0) {
                    let mut rng = self.at(500 + n as u64, [x, y, z]);
                    let middle = [x, y, z].map(|n| n * GRID + i64::from(rng.below(8)));
                    let is_near = |axis: usize| {
                        (low[axis] - reach..low[axis] + size + reach).contains(&middle[axis])
                    };
                    if !(0..3).all(is_near) {
                        continue;
                    }
                    if rng.below(things.fails) == 0 {
                        return Err(Stop::Broken("this thing is bad".to_owned()));
                    }
                    let over = [0; 3].map(|_: i64| match looks {
                        0 => 0,
                        _ => i64::from(rng.below(looks as u32 * 2)) - looks,
                    });
                    let ground = near([0, 1, 2].map(|axis| middle[axis] + over[axis]))?;
                    let byte = match self.cell(things.plan, middle[0], middle[2]) {
                        Some((other, cell)) => plan(other, cell)?.first().copied(),
                        None => None,
                    };
                    if !(u32::from(ground) + u32::from(byte.unwrap_or(0))).is_multiple_of(2) {
                        continue;
                    }
                    let voxel = match rng.below(3) {
                        0 => {
                            let parent = rng.below(6) as u16;
                            refined(&mut rng, parent)
                        }
                        _ => Voxel {
                            material: rng.below(6) as u16,
                            brick: None,
                        },
                    };
                    for dy in -reach..=reach {
                        for dz in -reach..=reach {
                            for dx in -reach..=reach {
                                let at = [middle[0] + dx, middle[1] + dy, middle[2] + dz];
                                let is_inside =
                                    |axis: usize| (0..size).contains(&(at[axis] - low[axis]));
                                if (0..3).all(is_inside) && (dx + dy + dz) % 3 == 0 {
                                    // Only a few are refined, because making them is slow.
                                    let brick = voxel.brick.filter(|_| at[0] == middle[0]);
                                    set(at, Voxel { brick, ..voxel });
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn refined(rng: &mut Rng, parent: u16) -> Voxel {
    let (other, above) = (rng.below(6) as u16, rng.below(4097) as u16);
    // A voxel of only one material is a whole one.
    let (material, brick) = match above {
        _ if other == parent => (parent, None),
        0 => (other, None),
        4096 => (parent, None),
        _ => (parent, Some((other, above))),
    };
    Voxel { material, brick }
}

fn cells_of(voxel: &Voxel) -> Vec<MaterialId> {
    let (other, above) = voxel.brick.unwrap_or((0, 4096));
    let cell = |n: usize| {
        MaterialId(if n < usize::from(above) {
            voxel.material
        } else {
            other
        })
    };
    (0..MicroPos::COUNT).map(cell).collect()
}

/// How often everything was made. The place is that of the lowest voxel or a cell.
type Counts = Mutex<BTreeMap<(usize, Asked, [i64; 3]), u32>>;

/// Lets the engine run a program.
fn closure(by: usize, program: Program, counts: Arc<Counts>) -> Closure {
    let looks: Vec<_> = (program.features.iter())
        .map(|things| things.looks as u32)
        .collect();
    let sizes: Vec<_> = program.plans.iter().map(|plan| plan.size as u32).collect();
    let handlers = Handlers {
        plans: plans(&sizes),
        terrain: terrain(program.terrain.len()),
        features: features(&looks),
        beginning: None,
    };
    let run = move |_, asked: Asked, work: &mut Work| {
        let place = match asked {
            Asked::Plan(_, [x, z]) => [x, 0, z],
            _ => work.area()?.low,
        };
        let result = run(&program, asked, work);
        if !matches!(result, Err(Stop::Halted)) {
            *counts
                .lock()
                .unwrap()
                .entry((by, asked, place))
                .or_default() += 1;
        }
        result
    };
    Closure {
        handlers,
        run: Arc::new(run),
    }
}

fn run(program: &Program, asked: Asked, work: &mut Work) -> Bytes {
    // The functions of a program only borrow it, but every question changes it.
    let work = std::cell::RefCell::new(work);
    let read = |plan, cell| Ok(work.borrow_mut().plan(plan, cell)?.to_vec());
    match asked {
        Asked::Plan(n, cell) => return program.plan(n, cell, read),
        Asked::Terrain(n) => {
            let area = work.borrow_mut().area()?;
            let before = work.borrow_mut().solids()?;
            let place = |index: usize| {
                let (size, step) = (area.size, area.step);
                let sample = [index % size, index / size / size, index / size % size];
                [0, 1, 2].map(|axis| area.low[axis] + sample[axis] as i64 * step)
            };
            let volume = area.size.pow(3);
            let mut cells: BTreeMap<[i64; 2], Vec<u8>> = BTreeMap::new();
            let plan = program.terrain[n].plan;
            // Sometimes all at once, and sometimes one after another.
            let corners = [0, volume - 1].map(place);
            let corners = corners.map(|at| program.cell(plan, at[0], at[2]));
            if let [Some((plan, low)), Some((_, high))] = corners {
                if program.seed.is_multiple_of(2) {
                    work.borrow_mut().need_plans(plan, low, high)?;
                }
                for z in low[1]..=high[1] {
                    for x in low[0]..=high[0] {
                        cells.insert([x, z], read(plan, [x, z])?);
                    }
                }
            }
            let last = place(volume - 1);
            let each = |axis: usize| (area.low[axis]..=last[axis]).step_by(32);
            let mut all =
                each(1).flat_map(|y| each(2).flat_map(move |z| each(0).map(move |x| [x, y, z])));
            if all.any(|at| program.layer_fails(n, at)) {
                return Err(Stop::Refused("there is nothing here".to_owned()));
            }
            let mut after = vec![];
            let mut refined = vec![];
            for index in 0..volume {
                let at = place(index);
                let material = match &before {
                    Solids::Uniform(material) => material.0,
                    Solids::Cells(cells) => cells[index].0,
                };
                // Whether it was refined before makes no difference to the program.
                let before = Voxel {
                    material,
                    brick: None,
                };
                let cell = program.cell(plan, at[0], at[2]);
                let bytes = cell.map(|(_, cell)| &cells[&cell][..]);
                let voxel = program.layer(n, at, bytes, before);
                after.push(MaterialId(voxel.material));
                if voxel.brick.is_some() {
                    refined.push((index, voxel));
                }
            }
            let mut work = work.borrow_mut();
            match after.iter().all(|material| *material == after[0]) {
                true => work.write(Solids::Uniform(after[0]))?,
                false => work.write(Solids::Cells(after))?,
            }
            for (index, voxel) in refined {
                work.write_brick(index, MaterialId(voxel.material), &cells_of(&voxel))?;
            }
        }
        Asked::Features(n) => {
            let area = work.borrow_mut().area()?;
            let size = area.size as i64;
            let blocks = std::cell::RefCell::new(BTreeMap::new());
            let near = |at: [i64; 3]| {
                let at = [0, 1, 2].map(|axis| at[axis] - area.low[axis]);
                let block = at.map(|n| n.div_euclid(32) as i32);
                let mut blocks = blocks.borrow_mut();
                let solids = match blocks.entry(block) {
                    Entry::Occupied(known) => known.into_mut(),
                    Entry::Vacant(place) => place.insert(work.borrow_mut().near(block)?),
                };
                let [x, y, z] = at.map(|n| n.rem_euclid(32) as usize);
                Ok(match solids {
                    Solids::Uniform(material) => material.0,
                    Solids::Cells(cells) => cells[(y * 32 + z) * 32 + x].0,
                })
            };
            let mut changes = BTreeMap::new();
            program.things(n, area.low, size, read, near, |at, voxel| {
                let [x, y, z] = [0, 1, 2].map(|axis| at[axis] - area.low[axis]);
                changes.insert(((y * size + z) * size + x) as usize, voxel);
            })?;
            let mut work = work.borrow_mut();
            let mut solids = match work.solids()? {
                Solids::Uniform(material) => vec![material; area.volume()],
                Solids::Cells(cells) => cells,
            };
            changes.retain(|index, voxel| {
                let material = MaterialId(voxel.material);
                let before = std::mem::replace(&mut solids[*index], material);
                // It may have microvoxels that have to go.
                voxel.brick.is_some() || before == material
            });
            work.write(Solids::Cells(solids))?;
            for (index, voxel) in changes {
                work.write_brick(index, MaterialId(voxel.material), &cells_of(&voxel))?;
            }
        }
        Asked::Beginning => unreachable!("it has none"),
    }
    Ok(vec![])
}

/// The second implementation. It finds out everything anew every time.
struct Model<'a>(&'a [Program]);

impl Model<'_> {
    fn plan(&self, by: usize, n: usize, cell: [i64; 2]) -> Result<Vec<u8>, String> {
        let program = &self.0[by];
        // The first failure inside of it is the reason for its own.
        let failure = std::cell::RefCell::new(None);
        let bytes = program.plan(n, cell, |n, cell| {
            self.plan(by, n, cell).map_err(|why| {
                failure.replace(Some(why));
                Stop::Halted
            })
        });
        bytes.map_err(|stop| match stop {
            Stop::Refused(why) => format!("{}: `plan{n}`: {why}", folder(by)),
            _ => failure.take().unwrap(),
        })
    }

    /// Why a chunk has no terrain.
    fn problem(&self, at: ChunkPos) -> Result<(), String> {
        let low = [at.origin().x(), at.origin().y(), at.origin().z()];
        for (by, program) in self.0.iter().enumerate() {
            for (n, layer) in program.terrain.iter().enumerate() {
                if let Some((plan, first)) = program.cell(layer.plan, low[0], low[2]) {
                    let last = program.cell(layer.plan, low[0] + 31, low[2] + 31);
                    let last = last.unwrap().1;
                    for z in first[1]..=last[1] {
                        for x in first[0]..=last[0] {
                            self.plan(by, plan, [x, z])?;
                        }
                    }
                }
                if program.layer_fails(n, low) {
                    let folder = folder(by);
                    return Err(format!("{folder}: `terrain{n}`: there is nothing here"));
                }
            }
        }
        Ok(())
    }

    /// The terrain at one place, which must not fail there. Nothing is outside the world.
    fn terrain(&self, at: [i64; 3]) -> Voxel {
        if !at.iter().all(|n| (-WORLD_LIMIT..WORLD_LIMIT).contains(n)) {
            return AIR;
        }
        self.sample(at)
    }

    fn sample(&self, at: [i64; 3]) -> Voxel {
        let mut voxel = AIR;
        for (by, program) in self.0.iter().enumerate() {
            for (n, layer) in program.terrain.iter().enumerate() {
                let cell = program.cell(layer.plan, at[0], at[2]);
                let bytes = cell.map(|(plan, cell)| self.plan(by, plan, cell).unwrap());
                voxel = program.layer(n, at, bytes.as_deref(), voxel);
            }
        }
        voxel
    }

    /// Only every seventh voxel, because this is slow.
    fn chunk(&self, at: ChunkPos) -> Result<Vec<Option<Voxel>>, String> {
        let looks = self.0.iter().flat_map(|program| &program.features);
        let looks = looks.map(|things| things.looks).max().unwrap_or(0);
        let around = if looks > 0 { -1..=1 } else { 0..=0 };
        for y in around.clone() {
            for z in around.clone() {
                for x in around.clone() {
                    if let Some(at) = at.offset(x, y, z) {
                        self.problem(at)?;
                    }
                }
            }
        }
        let low = at.origin();
        let low = [low.x(), low.y(), low.z()];
        let voxel = |index: i64| {
            let local = [index % 32, index / 1024, index / 32 % 32];
            let at = [0, 1, 2].map(|axis| low[axis] + local[axis]);
            (index % 7 == 0).then(|| self.terrain(at))
        };
        let mut voxels: Vec<_> = (0..LocalPos::COUNT as i64).map(voxel).collect();
        for (by, program) in self.0.iter().enumerate() {
            for n in 0..program.features.len() {
                let failure = std::cell::RefCell::new(None);
                let plan = |n, cell| {
                    self.plan(by, n, cell).map_err(|why| {
                        failure.replace(Some(why));
                        Stop::Halted
                    })
                };
                let near = |at| Ok(self.terrain(at).material);
                let result = program.things(n, low, 32, plan, near, |at, voxel| {
                    let [x, y, z] = [0, 1, 2].map(|axis| (at[axis] - low[axis]) as usize);
                    if let Some(known) = &mut voxels[(y * 32 + z) * 32 + x] {
                        *known = voxel;
                    }
                });
                result.map_err(|stop| match stop {
                    Stop::Broken(why) => format!("{}: `feature{n}`: {why}", folder(by)),
                    _ => failure.take().unwrap(),
                })?;
            }
        }
        Ok(voxels)
    }
}

fn folder(by: usize) -> String {
    format!("mods/{}/world", ["a", "b"][by])
}

fn voxels(chunk: &Chunk) -> Vec<Voxel> {
    let mut materials = vec![MaterialId::AIR; LocalPos::COUNT];
    chunk.read_solids(&mut materials);
    let whole = |material: MaterialId| Voxel {
        material: material.0,
        brick: None,
    };
    let mut voxels: Vec<_> = materials.into_iter().map(whole).collect();
    let mut cells = vec![MaterialId::AIR; MicroPos::COUNT];
    for (at, brick) in chunk.refined() {
        brick.read(&mut cells);
        let above = cells.iter().position(|cell| *cell != cells[0]).unwrap();
        assert!(cells[above..].iter().all(|cell| *cell == cells[above]));
        let voxel = &mut voxels[at.index()];
        assert_eq!(voxel.material, cells[0].0);
        voxel.brick = Some((cells[above].0, above as u16));
    }
    voxels
}

/// Never looks at more than the first difference.
fn compare<'a>(what: &str, chunk: &[Voxel], expected: impl Iterator<Item = Option<&'a Voxel>>) {
    for (index, (found, expected)) in chunk.iter().zip(expected).enumerate() {
        if let Some(expected) = expected
            && found != expected
        {
            panic!("{what}: voxel {index} is {found:?}, but should be {expected:?}");
        }
    }
}

fn shuffle<T>(rng: &mut Rng, items: &mut [T]) {
    for last in (1..items.len()).rev() {
        items.swap(last, rng.below(last as u32 + 1) as usize);
    }
}

#[test]
fn random_generators_make_the_same_in_any_order_on_any_number_of_threads() {
    const WORKERS: u64 = 4;
    let content = content(&["a", "b"]);
    let (made, failed) = (AtomicU32::new(0), AtomicU32::new(0));
    thread::scope(|scope| {
        for worker in 0..WORKERS {
            let (content, made, failed) = (&content, &made, &failed);
            scope.spawn(move || {
                for seed in (worker..40).step_by(WORKERS as usize) {
                    let (ok, bad) = check(content, seed);
                    made.fetch_add(ok, Ordering::Relaxed);
                    failed.fetch_add(bad, Ordering::Relaxed);
                }
            });
        }
    });
    let (made, failed) = (made.into_inner(), failed.into_inner());
    assert!(made > 100 && failed > 20, "{made} {failed}");
}

/// Returns how many chunks it has compared, and how many cannot be made.
fn check(content: &Arc<Content>, seed: u64) -> (u32, u32) {
    let mut rng = Rng::new(Seed(seed));
    let programs: Vec<_> = (0..1 + rng.below(2))
        .map(|_| Program::random(&mut rng))
        .collect();
    let kept = [0, 40_000, 64 << 20][rng.below(3) as usize];
    let settings = Settings {
        kept_bytes: kept,
        reuse: rng.below(4) > 0,
        max_refined: LocalPos::COUNT,
        ..Settings::default()
    };
    let counts = Arc::new(Counts::default());
    let codes = programs.iter().cloned().enumerate().map(|(by, program)| {
        let code: Box<dyn Code> = Box::new(closure(by, program, counts.clone()));
        (by, code)
    });
    let worldgen = Worldgen::new(content, Seed(seed), settings, codes).unwrap();

    // Somewhere in the middle, or in a corner of the world.
    let base = [
        ChunkPos::new(0, 0, 0).unwrap(),
        ChunkPos::new(-70_001, 12, 5_000).unwrap(),
        ChunkPos::MIN.offset(1, 1, 1).unwrap(),
        ChunkPos::MAX.offset(-1, -1, -1).unwrap(),
    ][rng.below(4) as usize];
    let mut wanted = vec![];
    // Without space to keep anything, every chunk also has to make all of its neighbours.
    let keeps = kept > 1 << 20;
    for _ in 0..if keeps { 8 } else { 3 } {
        let [x, y, z] = [0; 3].map(|_: i64| i64::from(rng.below(3)) - 1);
        wanted.push(base.offset(x, y, z).unwrap());
    }
    let model = Model(&programs);
    let expected: BTreeMap<_, _> = wanted.iter().map(|at| (*at, model.chunk(*at))).collect();
    thread::scope(|scope| {
        for thread in 0..[1, 4][rng.below(2) as usize] {
            let mut rng = Seed(seed).at(thread, 1, 0);
            let mut wanted = wanted.clone();
            shuffle(&mut rng, &mut wanted);
            let (worldgen, expected) = (&worldgen, &expected);
            scope.spawn(move || {
                for at in wanted {
                    let is_patient = rng.below(2) == 0;
                    let chunk = match is_patient {
                        true => worldgen.chunk(at),
                        false => loop {
                            match worldgen.try_chunk(at) {
                                Ok(chunk) => break Ok(chunk),
                                Err(Missing::Failed(failure)) => break Err(failure),
                                Err(Missing::Waits(pending)) => pending.wait(),
                            }
                        },
                    };
                    let what = format!("seed {seed}, {at:?}");
                    match (chunk, &expected[&at]) {
                        (Ok(chunk), Ok(expected)) => {
                            let expected = expected.iter().map(Option::as_ref);
                            compare(&what, &voxels(&chunk), expected);
                        }
                        (Err(failure), Err(why)) => {
                            assert_eq!(*failure.what, **why, "{what}");
                        }
                        (chunk, expected) => {
                            let (chunk, expected) = (chunk.err(), expected.is_ok());
                            panic!("{what}: {chunk:?}, but {expected}");
                        }
                    }
                }
            });
        }
    });

    // Nobody makes anything twice, as long as there is enough space to keep it.
    if keeps {
        for ((by, asked, place), count) in counts.lock().unwrap().iter() {
            let last = programs.len() - 1;
            let is_once = match asked {
                Asked::Plan(..) => true,
                // Those before start again if a later one needs a plan.
                Asked::Terrain(n) => *by == last && n + 1 == programs[last].terrain.len(),
                _ => false,
            };
            assert!(!is_once || *count == 1, "{asked:?} {place:?}: {count}");
        }
    }

    if keeps {
        in_one_piece(&worldgen, base, &format!("seed {seed}, one piece"));
    }

    // And from far away.
    let step = 1 << rng.below(4);
    let low = [0; 3].map(|_: i64| (i64::from(rng.below(5_000)) - 2_500) / step * step);
    if let Ok(samples) = worldgen.samples(low, step) {
        for index in (0..LocalPos::COUNT).step_by(7) {
            let sample = [index % 32, index / 1024, index / 32 % 32];
            let at = [0, 1, 2].map(|axis| low[axis] + sample[axis] as i64 * step);
            let found = match &samples {
                Solids::Uniform(material) => material.0,
                Solids::Cells(cells) => cells[index].0,
            };
            assert_eq!(found, model.sample(at).material, "seed {seed}, {at:?}");
        }
    }
    let made = expected.values().filter(|chunk| chunk.is_ok()).count();
    (made as u32, (expected.len() - made) as u32)
}

#[test]
fn only_places_that_everybody_asks_for_can_be_sampled() {
    let handlers = Handlers {
        terrain: terrain(1),
        ..Handlers::default()
    };
    let worldgen = one(handlers, Settings::default(), |_, _, _| Ok(vec![]));
    let works = |low, step| {
        let ask = AssertUnwindSafe(|| worldgen.samples(low, step).unwrap());
        panic::catch_unwind(ask).is_ok()
    };
    assert!(works([0; 3], 1) && works([-512, 0, 256], 256) && works([1, -3, 7], 1));
    assert!(!works([0; 3], 0) && !works([0; 3], 3) && !works([0; 3], 512));
    assert!(!works([1, 0, 0], 2) && !works([0, 0, -4], 8));
}

/// Compares a cube of chunks with each of them alone.
fn in_one_piece(worldgen: &Worldgen, base: ChunkPos, what: &str) {
    let corner = base.offset(-1, -1, 0).unwrap();
    let positions: Vec<_> = (0..8)
        .map(|n| corner.offset(n % 2, n / 4, n / 2 % 2).unwrap())
        .collect();
    let one = worldgen.chunks_in_one_piece(corner, 2);
    let each: Result<Vec<_>, _> = (positions.iter()).map(|at| worldgen.chunk(*at)).collect();
    assert_eq!(one.is_ok(), each.is_ok(), "{what}");
    for (one, each) in one.iter().flatten().zip(each.iter().flatten()) {
        compare(what, &voxels(one), voxels(each).iter().map(Some));
    }
    let one = worldgen.terrain_in_one_piece(corner, 2);
    let each: Result<Vec<_>, _> = (positions.iter()).map(|at| worldgen.terrain(*at)).collect();
    assert_eq!(one.is_ok(), each.is_ok(), "{what}");
    for (one, each) in one.iter().flatten().zip(each.iter().flatten()) {
        compare(what, &voxels(one), voxels(each).iter().map(Some));
    }
}

// Waiting

#[test]
fn a_slow_plan_only_stops_those_who_need_it() {
    let handlers = Handlers {
        plans: plans(&[32]),
        terrain: terrain(1),
        ..Handlers::default()
    };
    let (begun, begins) = mpsc::channel();
    let (end, ends) = mpsc::channel::<()>();
    let ends = Mutex::new(ends);
    let worldgen = one(handlers, Settings::default(), move |_, asked, work| {
        match asked {
            Asked::Plan(_, [0, 0]) => {
                begun.send(()).unwrap();
                ends.lock().unwrap().recv().unwrap();
            }
            Asked::Plan(..) => {}
            _ => {
                let [x, _, z] = work.area()?.low;
                work.plan(0, [x / 32, z / 32])?;
                work.write(Solids::Uniform(MaterialId(1)))?;
            }
        }
        Ok(vec![])
    });
    let slow = ChunkPos::new(0, 0, 0).unwrap();
    let above = ChunkPos::new(0, 1, 0).unwrap();
    let beside = ChunkPos::new(1, 0, 0).unwrap();
    thread::scope(|scope| {
        let first = scope.spawn(|| worldgen.try_chunk(slow).is_ok());
        begins.recv().unwrap();
        // Both need it, and nobody waits while it can do something else.
        let pending = [slow, above].map(|at| match worldgen.try_chunk(at) {
            Err(Missing::Waits(pending)) => pending,
            other => panic!("{other:?}"),
        });
        assert!(!pending[0].is_over() && !pending[1].is_over());
        assert!(worldgen.try_chunk(beside).is_ok());
        let patient = scope.spawn(|| worldgen.chunk(above).is_ok());
        end.send(()).unwrap();
        pending[0].wait();
        pending[1].wait();
        assert!(first.join().unwrap() && patient.join().unwrap());
        assert!(worldgen.try_chunk(slow).is_ok() && worldgen.try_chunk(above).is_ok());
    });
    // It was made only once, or this would wait forever.
    assert_eq!(worldgen.usage()[0].calls, 2);
}

/// Otherwise, the reason for a missing chunk would depend on what the other threads do.
#[test]
fn whoever_waits_does_not_fail_for_another_reason_meanwhile() {
    let handlers = Handlers {
        plans: plans(&[32]),
        terrain: terrain(1),
        ..Handlers::default()
    };
    let (begun, begins) = mpsc::channel();
    let (end, ends) = mpsc::channel::<()>();
    let ends = Mutex::new(ends);
    let worldgen = one(
        handlers,
        Settings::default(),
        move |_, asked, work| match asked {
            Asked::Plan(_, [0, 0]) => {
                begun.send(()).unwrap();
                ends.lock().unwrap().recv().unwrap();
                Err(Stop::Refused("the first one".to_owned()))
            }
            Asked::Plan(..) => Err(Stop::Refused("the second one".to_owned())),
            _ => {
                work.need_plans(0, [0, 0], [1, 0])?;
                Ok(vec![])
            }
        },
    );
    let at = ChunkPos::new(0, 0, 0).unwrap();
    let why = |worldgen: &Worldgen| worldgen.chunk(at).map(drop).unwrap_err().what;
    let expected = "mods/a/world: `plan0`: the first one";
    thread::scope(|scope| {
        let first = scope.spawn(|| why(&worldgen));
        begins.recv().unwrap();
        let second = worldgen.try_chunk(at);
        end.send(()).unwrap();
        assert!(matches!(second, Err(Missing::Waits(_))), "{second:?}");
        assert_eq!(&*first.join().unwrap(), expected);
    });
    assert_eq!(&*why(&worldgen), expected);
}

#[test]
fn only_so_much_is_kept() {
    let defaults = Settings::default();
    for (kept_bytes, calls) in [(defaults.kept_bytes, [1, 2]), (0, [3, 3])] {
        let handlers = Handlers {
            plans: plans(&[32]),
            terrain: terrain(1),
            ..Handlers::default()
        };
        let settings = Settings {
            kept_bytes,
            ..defaults
        };
        let worldgen = one(handlers, settings, |_, asked, work| {
            if let Asked::Terrain(_) = asked {
                work.plan(0, [0, 0])?;
            }
            Ok(vec![])
        });
        for y in [0, 0, 1] {
            worldgen.terrain(ChunkPos::new(0, y, 0).unwrap()).unwrap();
        }
        let usage = worldgen.usage();
        let limits = [settings.limits.plan, settings.limits.chunk];
        for ((usage, calls), limit) in usage.iter().zip(calls).zip(limits) {
            let found = (usage.calls, usage.limit);
            assert_eq!(found, (calls, limit), "{}", usage.function);
        }
    }
}

// Mistakes

#[test]
fn whatever_a_generator_hands_over_is_checked() {
    type Do = fn(&mut Work) -> Result<(), Halted>;
    const STONE: MaterialId = MaterialId(1);
    let refine = |work: &mut Work, count: usize| {
        let cells: Vec<_> = (0..4096)
            .map(|n| if n < 2048 { STONE } else { MaterialId::AIR })
            .collect();
        (0..count).try_for_each(|index| work.write_brick(index, STONE, &cells).map(drop))
    };
    let everywhere: [(Do, &str); 15] = [
        (
            // Counting them one by one would take forever.
            |work| {
                work.need_plans(0, [-9_999_999; 2], [9_999_999; 2])
                    .map(drop)
            },
            "one call can read at most 256 cells of plans",
        ),
        (
            |work| work.write_cell(LocalPos::COUNT, STONE),
            "this voxel is not in the area",
        ),
        (
            |work| work.write_cell(0, MaterialId(6)),
            "it uses a material that does not exist",
        ),
        (
            |work| work.write(Solids::Cells(vec![STONE; 7])),
            "it does not have exactly 32768 voxels",
        ),
        (
            |work| work.write(Solids::Uniform(MaterialId(6))),
            "it uses a material that does not exist",
        ),
        (
            |work| {
                let mut cells = vec![STONE; LocalPos::COUNT];
                cells[LocalPos::COUNT - 1] = MaterialId(u16::MAX);
                work.write(Solids::Cells(cells))
            },
            "it uses a material that does not exist",
        ),
        (
            |work| {
                work.write_brick(LocalPos::COUNT, STONE, &[STONE; 4096])
                    .map(drop)
            },
            "this voxel is not in the area",
        ),
        (
            |work| work.write_brick(0, STONE, &[STONE; 4095]).map(drop),
            "a voxel has exactly 4096 microvoxels",
        ),
        (
            |work| work.write_brick(0, MaterialId(6), &[STONE; 4096]).map(drop),
            "it uses a material that does not exist",
        ),
        (
            |work| {
                let mut cells = [STONE; 4096];
                cells[4095] = MaterialId(6);
                work.write_brick(0, STONE, &cells).map(drop)
            },
            "it uses a material that does not exist",
        ),
        (
            |work| work.plan(2, [0, 0]).map(drop),
            "a plan can only read those that were declared before it",
        ),
        (
            |work| work.need_plans(0, [i64::MIN; 2], [i64::MAX; 2]).map(drop),
            "the plan `plan0` is not there far outside the world",
        ),
        (
            |work| work.need_plans(0, [0, 0], [0, i64::MAX]).map(drop),
            "the plan `plan0` is not there far outside the world",
        ),
        (
            |work| {
                (0..257).try_for_each(|x| work.plan(0, [x, 0]).map(drop))?;
                Ok(())
            },
            "one call can read at most 256 cells of plans",
        ),
        (
            // Each has 1 MiB.
            |work| work.need_plans(1, [0, 0], [64, 0]).map(drop),
            "one call can read at most 64 MiB of plans",
        ),
    ];
    let only_terrain: [(Do, &str); 1] = [(
        |work| work.near([0, 0, 0]).map(drop),
        "only features can look at the terrain around them",
    )];
    let only_features: [(Do, &str); 2] = [
        (
            |work| work.near([0, 2, 0]).map(drop),
            "it looks further than it has announced",
        ),
        (
            |work| work.near([i32::MIN; 3]).map(drop),
            "it looks further than it has announced",
        ),
    ];
    let only_plans: [(Do, &str); 3] = [
        (
            |work| work.area().map(drop),
            "only terrain and features have voxels",
        ),
        (
            |work| work.write(Solids::Uniform(STONE)),
            "only terrain and features have voxels",
        ),
        (
            |work| work.plan(1, [0, 0]).map(drop),
            "a plan can only read those that were declared before it",
        ),
    ];
    let handlers = Handlers {
        plans: plans(&[32, 32]),
        terrain: terrain(1),
        features: features(&[32]),
        beginning: Some("beginning".to_owned()),
    };
    let at = ChunkPos::new(0, 0, 0).unwrap();
    let fails = |stage: Asked, make: Do| {
        let worldgen = one(
            handlers.clone(),
            Settings::default(),
            move |_, asked, work| {
                let is_it = match (asked, stage) {
                    (Asked::Plan(1, _), Asked::Plan(..)) => true,
                    (Asked::Plan(..), _) | (_, Asked::Plan(..)) => false,
                    _ => asked == stage,
                };
                if is_it && make(work).is_err() {
                    // Whoever goes on after a mistake changes nothing about it.
                    _ = work.stop::<()>("another mistake");
                    return Ok(vec![]);
                }
                if matches!(asked, Asked::Terrain(_)) && matches!(stage, Asked::Plan(..)) {
                    work.plan(1, [0, 0])?;
                }
                Ok(match asked {
                    Asked::Plan(1, _) => vec![0; 1 << 20],
                    _ => vec![],
                })
            },
        );
        worldgen.chunk(at).map(drop).unwrap_err()
    };
    let expect = |stage: Asked, name: &str, make: Do, why: &str| {
        let failure = fails(stage, make);
        assert_eq!(*failure.what, format!("mods/a/world: `{name}`: {why}"));
    };
    for (make, why) in everywhere {
        expect(Asked::Terrain(0), "terrain0", make, why);
        expect(Asked::Features(0), "feature0", make, why);
    }
    for (make, why) in only_terrain {
        expect(Asked::Terrain(0), "terrain0", make, why);
    }
    for (make, why) in only_features {
        expect(Asked::Features(0), "feature0", make, why);
    }
    for (make, why) in only_plans {
        expect(Asked::Plan(1, [0, 0]), "plan1", make, why);
    }

    // Limits that a program can change.
    let settings = Settings {
        max_refined: 10,
        ..Settings::default()
    };
    for (stage, name) in [
        (Asked::Terrain(0), "terrain0"),
        (Asked::Features(0), "feature0"),
    ] {
        for (count, fits) in [(10, true), (11, false), (80, false)] {
            let worldgen = one(handlers.clone(), settings, move |_, asked, work| {
                if asked == stage {
                    refine(work, count)?;
                }
                Ok(vec![])
            });
            // In one piece, all of them are in the same chunk, too.
            for made in [
                worldgen.chunk(at).map(drop),
                worldgen.chunks_in_one_piece(at, 2).map(drop),
            ] {
                assert_eq!(made.is_ok(), fits, "{name} {count}");
                if let Err(failure) = made {
                    let why = "it makes more than 10 voxels with microvoxels in one chunk";
                    assert_eq!(*failure.what, format!("mods/a/world: `{name}`: {why}"));
                }
            }
        }
    }
    let mut settings = Settings::default();
    settings.limits.plan_bytes = 2048;
    for (bytes, fits) in [(2048, true), (2049, false)] {
        let worldgen = one(handlers.clone(), settings, move |_, asked, work| {
            match asked {
                Asked::Plan(..) => return Ok(vec![0; bytes]),
                Asked::Terrain(_) => _ = work.plan(0, [0, 0])?,
                _ => {}
            }
            Ok(vec![])
        });
        let made = worldgen.chunk(at).map(drop);
        assert_eq!(made.is_ok(), fits);
        if let Err(failure) = made {
            let why = "one cell of a plan can only have 2 KiB, not 3";
            assert_eq!(*failure.what, format!("mods/a/world: `plan0`: {why}"));
            assert_eq!(*failure.place, *"the cell 0, 0");
        }
    }
}

#[test]
fn every_feature_only_sees_as_far_as_it_has_announced() {
    for (asks, sees) in [(0, 0), (1, 1), (2, 1)] {
        for distance in 0..3 {
            let handlers = Handlers {
                terrain: terrain(1),
                features: features(&[0, 1, 32]),
                ..Handlers::default()
            };
            let worldgen = one(handlers, Settings::default(), move |_, asked, work| {
                if asked == Asked::Features(asks) {
                    work.near([0, -distance, 0])?;
                    work.near([distance, 0, distance])?;
                }
                Ok(vec![])
            });
            let made = worldgen.chunk(ChunkPos::new(0, 0, 0).unwrap());
            assert_eq!(made.is_ok(), distance <= sees, "{asks} {distance}");
        }
    }
}

#[test]
fn whoever_crashes_starts_again_with_an_empty_memory() {
    let handlers = Handlers {
        terrain: terrain(1),
        ..Handlers::default()
    };
    // Each copy tells how often it was called.
    let last = Arc::new(AtomicU32::new(0));
    let seen = last.clone();
    let worldgen = one(handlers, Settings::default(), move |calls, _, work| {
        seen.store(calls, Ordering::Relaxed);
        match work.area()?.low[0] / 32 {
            1 => Err(Stop::Refused("no".to_owned())),
            2 => Err(Stop::Broken("it crashes".to_owned())),
            3 => Ok(work.stop("wrong")?),
            4 if calls > 0 => Err(Stop::Broken("it has done too much before".to_owned())),
            _ => Ok(vec![]),
        }
    });
    let calls = |x: i64| {
        let made = worldgen.chunk(ChunkPos::new(x, 0, 0).unwrap());
        let what = made.map_err(|failure| failure.to_string());
        (last.load(Ordering::Relaxed), what.err())
    };
    let failed = |why: &str, x: i64| {
        let place = format!("the chunk at {}, 0, 0", x * 32);
        Some(format!("mods/a/world: `terrain0`: {why} ({place})"))
    };
    assert_eq!(calls(10), (0, None));
    assert_eq!(calls(11), (1, None));
    assert_eq!(calls(1), (2, failed("no", 1)));
    assert_eq!(calls(12), (3, None));
    // Only the crash of a new copy counts.
    assert_eq!(calls(2), (0, failed("it crashes", 2)));
    assert_eq!(calls(13), (0, None));
    assert_eq!(calls(3), (1, failed("wrong", 3)));
    assert_eq!(calls(14), (0, None));
    assert_eq!(calls(15), (1, None));
    assert_eq!(calls(4), (0, None));
    // Nobody tries again what has failed.
    assert_eq!(calls(16), (1, None));
    assert_eq!(calls(2), (1, failed("it crashes", 2)));
    let failure = worldgen.samples([32, 0, 0], 4).map(drop).unwrap_err();
    assert_eq!(&*failure.place, "128 m from 32, 0, 0");
}

#[test]
fn mistakes_at_the_start_are_found_before_the_world_is() {
    fn problems(codes: Vec<(usize, Box<dyn Code>)>) -> String {
        let content = content(&["a", "b"]);
        let made = Worldgen::new(&content, Seed(1), Settings::default(), codes);
        made.map(drop).unwrap_err().to_string()
    }
    let code = |handlers: Handlers| -> Box<dyn Code> {
        Box::new(Closure {
            handlers,
            run: Arc::new(|_, _, _| Ok(vec![])),
        })
    };
    let good = Handlers {
        plans: plans(&[32, 1 << 20]),
        terrain: terrain(64),
        features: features(&[0, 32]),
        beginning: None,
    };
    let mut small = good.clone();
    small.plans = plans(&[32, 31]);
    let mut large = good.clone();
    large.plans = plans(&[(1 << 20) + 1]);
    assert_eq!(
        problems(vec![(0, code(small)), (1, code(large))]),
        "mods/a/world: the cells of the plan `plan1` are 31 m large, but only 32 to 1048576 m are \
         possible\nmods/b/world: the cells of the plan `plan0` are 1048577 m large, but only 32 to \
         1048576 m are possible"
    );
    let mut far = good.clone();
    far.features = features(&[33]);
    assert_eq!(
        problems(vec![(0, code(good.clone())), (1, code(far))]),
        "mods/b/world: `feature0` looks 33 m around, but features can only look 32 m. Whatever is \
         larger has to be a plan"
    );
    let mut many = good.clone();
    many.terrain = terrain(65);
    assert_eq!(
        problems(vec![(0, code(many))]),
        "mods/a/world: it has more than 64 functions for terrain"
    );
    let mut nothing = good.clone();
    nothing.terrain = vec![];
    assert_eq!(
        problems(vec![(0, code(nothing))]),
        "all mods: nobody makes any terrain, so there is no world"
    );
}

#[test]
fn the_last_mod_says_where_the_world_begins() {
    let begins = |places: &[Option<[i64; 3]>]| {
        let codes = places.iter().enumerate().map(|(by, place)| {
            let handlers = Handlers {
                terrain: terrain(1),
                beginning: place.map(|_| "begin".to_owned()),
                ..Handlers::default()
            };
            let bytes = place.unwrap_or_default().map(i64::to_le_bytes).concat();
            let run = Arc::new(move |_, _, _: &mut Work| Ok(bytes.clone()));
            let code: Box<dyn Code> = Box::new(Closure { handlers, run });
            (by, code)
        });
        let content = content(&["a", "b"]);
        let worldgen = Worldgen::new(&content, Seed(1), Settings::default(), codes).unwrap();
        worldgen.beginning().map_err(|failure| failure.to_string())
    };
    let place = VoxelPos::new(1, 2, 3).unwrap();
    assert_eq!(begins(&[Some([1, 2, 3])]), Ok(place));
    assert_eq!(begins(&[Some([1, 2, 3]), None]), Ok(place));
    assert_eq!(begins(&[Some([7, 8, 9]), Some([1, 2, 3])]), Ok(place));
    assert_eq!(
        begins(&[None]).unwrap_err(),
        "all mods: nobody says where the world begins (the beginning)"
    );
    let far = begins(&[Some([0, 1 << 29, 0])]).unwrap_err();
    let start = "mods/a/world: `begin`: (0, 536870912, 0) is outside the world";
    assert!(far.starts_with(start), "{far}");
}

// What belongs to a generator

/// Asks for the number of a material, and whether a mod is there.
struct Curious {
    bytes: &'static [u8],
    material: &'static str,
    /// It wants something else each time it starts.
    changes: Option<AtomicU32>,
}

/// Gets how often the generator has started before.
type Ask = fn(u32, &mut Questions) -> Result<(), String>;

/// Asks what this says.
struct Asking {
    ask: Ask,
    starts: AtomicU32,
}

impl Code for Asking {
    fn start(&self, seed: Seed, mut questions: Questions) -> (Questions, Result<Started, String>) {
        let count = self.starts.fetch_add(1, Ordering::Relaxed);
        match (self.ask)(count, &mut questions) {
            Ok(()) => Listener(Arc::default()).start(seed, questions),
            Err(why) => (questions, Err(why)),
        }
    }

    fn content(&self) -> &[u8] {
        &[]
    }
}

impl Code for Curious {
    fn start(&self, seed: Seed, mut questions: Questions) -> (Questions, Result<Started, String>) {
        let mut ask = || {
            questions.material(self.material)?;
            questions.has("a")?;
            questions.property("c:hardness", PlainKind::Number)
        };
        if let Err(why) = ask() {
            return (questions, Err(why));
        }
        let count = match &self.changes {
            Some(count) => count.fetch_add(1, Ordering::Relaxed) as usize + 1,
            None => 1,
        };
        let handlers = Handlers {
            terrain: terrain(count),
            ..Handlers::default()
        };
        Closure {
            handlers,
            run: Arc::new(|_, _, _| Err(Stop::Broken("it crashes".to_owned()))),
        }
        .start(seed, questions)
    }

    fn content(&self) -> &[u8] {
        self.bytes
    }
}

#[test]
fn two_generators_are_the_same_if_nothing_can_tell_them_apart() {
    let load = |ids: &[&str], seed: u64, bytes: &'static [u8], material: &'static str| {
        let code: Box<dyn Code> = Box::new(Curious {
            bytes,
            material,
            changes: None,
        });
        let by = ids.len() - 1;
        Worldgen::new(&content(ids), Seed(seed), Settings::default(), [(by, code)])
    };
    let first = load(&["c"], 1, b"x", "c:stone").unwrap();
    let is_same = |other: Result<Worldgen, _>| first.makes_same_as(&other.unwrap());
    assert!(is_same(load(&["c"], 1, b"x", "c:stone")));
    assert!(!is_same(load(&["c"], 2, b"x", "c:stone")));
    assert!(!is_same(load(&["c"], 1, b"y", "c:stone")));
    // The answers count, even if the code stays the same.
    assert!(!is_same(load(&["a", "c"], 1, b"x", "c:stone")));
    assert!(!is_same(load(&["c"], 1, b"x", "c:dirt")));
    let problems = load(&["c"], 1, b"x", "c:nothing").unwrap_err();
    let why = "mods/c/world: there is no material `c:nothing`";
    assert_eq!(problems.to_string(), why);

    // Neither asks for anything, but whose generator it is and what it may do makes a difference.
    let content = content(&["a", "b"]);
    let quiet = |by: usize, settings: Settings| {
        let code: Box<dyn Code> = Box::new(Listener(Arc::default()));
        Worldgen::new(&content, Seed(1), settings, [(by, code)]).unwrap()
    };
    let settings = Settings::default();
    let first = quiet(0, settings);
    assert!(first.makes_same_as(&quiet(0, settings)));
    assert!(!first.makes_same_as(&quiet(1, settings)));
    let other = Settings {
        max_refined: 1,
        ..settings
    };
    assert!(!first.makes_same_as(&quiet(0, other)));
}

/// Writes down which seeds it gets.
struct Listener(Arc<Mutex<Vec<Seed>>>);

impl Code for Listener {
    fn start(&self, seed: Seed, questions: Questions) -> (Questions, Result<Started, String>) {
        self.0.lock().unwrap().push(seed);
        let handlers = Handlers {
            terrain: terrain(1),
            ..Handlers::default()
        };
        let run = Arc::new(|_, _, _: &mut Work| Ok(vec![]));
        Closure { handlers, run }.start(seed, questions)
    }

    fn content(&self) -> &[u8] {
        &[]
    }
}

/// Otherwise, the trees of two mods would stand in the same places.
#[test]
fn every_mod_and_every_world_has_another_seed() {
    let settings = Settings {
        reuse: false,
        ..Settings::default()
    };
    let mut all = vec![];
    for world in 0..2 {
        let lists = [0, 1].map(|_| Arc::new(Mutex::new(vec![])));
        let codes = [0, 1].map(|by| {
            let code: Box<dyn Code> = Box::new(Listener(lists[by].clone()));
            (by, code)
        });
        let worldgen = Worldgen::new(&content(&["a", "b"]), Seed(world), settings, codes);
        let worldgen = worldgen.unwrap();
        // The second one needs a new copy.
        for x in 0..2 {
            let at = ChunkPos::new(x, 0, 0).unwrap();
            worldgen.chunk(at).unwrap();
        }
        for seeds in lists {
            let seeds = seeds.lock().unwrap();
            assert!(seeds.len() > 1 && seeds.iter().all(|seed| *seed == seeds[0]));
            all.push(seeds[0]);
        }
    }
    let count = all.len();
    all.sort_by_key(|seed| seed.0);
    all.dedup();
    assert_eq!(all.len(), count);
}

#[test]
fn a_generator_has_to_want_the_same_every_time() {
    let code: Box<dyn Code> = Box::new(Curious {
        bytes: b"",
        material: "c:stone",
        changes: Some(AtomicU32::new(0)),
    });
    let settings = Settings::default();
    let worldgen = Worldgen::new(&content(&["c"]), Seed(1), settings, [(0, code)]).unwrap();
    let why = |x: i64| {
        let made = worldgen.chunk(ChunkPos::new(x, 0, 0).unwrap());
        made.map(drop).unwrap_err().what.to_string()
    };
    // The first copy crashes, and the second one is different.
    assert_eq!(
        why(0),
        "mods/c/world: `terrain0`: it is not the same each time it starts"
    );
}

#[test]
fn a_generator_has_to_ask_the_same_every_time() {
    let second = |ask: Ask| {
        let code: Box<dyn Code> = Box::new(Asking {
            ask,
            starts: AtomicU32::new(0),
        });
        let settings = Settings {
            reuse: false,
            ..Settings::default()
        };
        let worldgen = Worldgen::new(&content(&["c"]), Seed(1), settings, [(0, code)]).unwrap();
        let mut made = [0, 1].map(|x| worldgen.chunk(ChunkPos::new(x, 0, 0).unwrap()));
        assert!(made[0].is_ok());
        let made = std::mem::replace(&mut made[1], Ok(Chunk::uniform(MaterialId::AIR)));
        made.map(drop).map_err(|failure| failure.what.to_string())
    };
    let same = second(|_, questions| {
        questions.material("c:stone")?;
        // A wrong question is one, too, and nobody has to care about the answer.
        let _ = questions.has("x");
        questions.has("c").map(drop)
    });
    assert_eq!(same, Ok(()));
    let not_the_same = "mods/c/world: `terrain0`: it is not the same each time it starts";
    let others: [Ask; 5] = [
        |count, questions| {
            questions
                .material(["c:stone", "c:dirt"][count as usize])
                .map(drop)
        },
        |count, questions| match count {
            0 => questions.material("c:stone").map(drop),
            _ => questions.has("c").map(drop),
        },
        |count, questions| (count..1).try_for_each(|_| questions.has("c").map(drop)),
        |count, questions| (0..count).try_for_each(|_| questions.has("c").map(drop)),
        |count, questions| {
            let kind = [PlainKind::Number, PlainKind::Text][count as usize];
            let _ = questions.property("c:hardness", kind);
            Ok(())
        },
    ];
    for other in others {
        assert_eq!(second(other), Err(not_the_same.to_owned()));
    }
    let refused = second(|count, _| match count {
        0 => Ok(()),
        _ => Err("not today".to_owned()),
    });
    let why = "mods/c/world: `terrain0`: it does not start again: not today";
    assert_eq!(refused, Err(why.to_owned()));
}

/// Worlds keep everything that it got.
#[test]
fn a_generator_can_only_ask_for_so_much() {
    let code: Box<dyn Code> = Box::new(Asking {
        ask: |_, questions| {
            let name = "x".repeat(1 << 20);
            for _ in 0..100 {
                let _ = questions.has(&name);
            }
            Ok(())
        },
        starts: AtomicU32::new(0),
    });
    let content = content(&["c"]);
    let worldgen = Worldgen::new(&content, Seed(1), Settings::default(), [(0, code)]);
    let why = "mods/c/world: it asks for more than 64 MiB about the mods when it starts";
    assert_eq!(worldgen.map(drop).unwrap_err().to_string(), why);
}

#[test]
fn bricks_only_stay_as_long_as_their_voxel_does() {
    let half = |other: u16| -> Vec<_> {
        (0..4096)
            .map(|n| MaterialId(if n < 100 { 1 } else { other }))
            .collect()
    };
    let handlers = Handlers {
        terrain: terrain(3),
        ..Handlers::default()
    };
    let worldgen = one(handlers, Settings::default(), move |_, asked, work| {
        match asked {
            Asked::Terrain(0) => {
                for index in 0..4 {
                    work.write_brick(index, MaterialId(1), &half(2))?;
                }
                // Those of only one material are not refined at all.
                work.write_brick(4, MaterialId(1), &[MaterialId(2); 4096])?;
            }
            Asked::Terrain(1) => {
                let Solids::Cells(mut cells) = work.solids()? else {
                    panic!("it has five voxels");
                };
                assert_eq!(cells[..6], [1, 1, 1, 1, 2, 0].map(MaterialId));
                cells[1] = MaterialId(3);
                work.write(Solids::Cells(cells))?;
                work.write_brick(2, MaterialId(1), &half(4))?;
                work.write_brick(3, MaterialId(1), &half(1))?;
            }
            _ => {}
        }
        Ok(vec![])
    });
    let chunk = worldgen.chunk(ChunkPos::new(0, 0, 0).unwrap()).unwrap();
    let refined: Vec<_> = (chunk.refined())
        .map(|(at, brick)| (at.index(), brick.clone()))
        .collect();
    let expected = [(0, half(2)), (2, half(4))];
    let expected = expected.map(|(at, cells)| (at, Brick::from_cells(&cells)));
    assert_eq!(refined, expected);
    let mut solids = vec![MaterialId::AIR; LocalPos::COUNT];
    chunk.read_solids(&mut solids);
    assert_eq!(solids[..6], [1, 3, 1, 1, 2, 0].map(MaterialId));
}
