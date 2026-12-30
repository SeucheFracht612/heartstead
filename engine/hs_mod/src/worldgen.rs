//! Making the world with the code of mods.
//!
//! There are three stages. Plans are for everything that is larger than a few chunks. Terrain
//! fills one chunk, and can read plans. Features can also look at the finished terrain around
//! them. Each stage only writes its own part. So the result depends on nothing but the seed, the
//! mods, and the place.
//!
//! What was made is kept for a while, because neighbours need it, too. If a call needs a plan
//! that is not there, it ends, the plan is made, and the call starts again. So nobody ever waits
//! while others wait for them, and no thread needs a second copy of a generator.

use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use hs_core::{
    pos::{CHUNK_SIZE, ChunkPos, VoxelPos},
    rng::Seed,
};
use hs_world::{chunk::Chunk, grid::DEFAULT_MAX_REFINED, material::MaterialId};

use crate::{
    access::{Lookup, Plain, PlainKind},
    content::Content,
    problem::{Problems, Report},
};

mod shelf;
#[cfg(feature = "wasm")]
mod wasm;
mod work;

use shelf::{Shelf, Taken};
use work::{Ground, Halt, Held, Near, WorkKind};

pub use shelf::Pending;
pub use work::{Area, Halted, Solids, Work};

/// Why a call ends that asks for something at the wrong time.
pub const NOT_AT_THE_START: &str = "only `start` can ask for what the mods define";
pub const NOT_YET: &str = "`start` cannot look at the world, because it is not made yet";

/// How far features can look around, in metres.
pub const MAX_LOOKS: u32 = CHUNK_SIZE as u32;
/// The smallest and the largest cell of a plan, in metres.
const PLAN_SIZES: (u32, u32) = (32, 1 << 20);
/// How many functions of each kind a mod can have.
const MAX_FUNCTIONS: usize = 64;
/// How much a generator can ask for when it starts, in bytes. Worlds keep all of it.
const MAX_ASKED: usize = 64 << 20;
const NOT_THE_SAME: &str = "it is not the same each time it starts";
/// The coarsest terrain, in metres per sample.
const MAX_STEP: i64 = 256;

/// How much a generator can use up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Instructions for the terrain or the features of a chunk, per function.
    pub chunk: u64,
    /// Instructions for a cell of a plan.
    pub plan: u64,
    /// Bytes of a cell of a plan.
    pub plan_bytes: usize,
    /// Bytes of memory of each copy.
    pub memory: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub limits: Limits,
    /// Bytes of plans that are kept for others, and as many of terrain.
    pub kept_bytes: usize,
    /// How many refined voxels a chunk can have.
    pub max_refined: usize,
    /// Whether a copy of a generator is used more than once. It should make no difference except
    /// that it is much faster.
    pub reuse: bool,
    /// Whether all floating-point values that are no numbers become the same one. It should make
    /// no difference except that it is much slower.
    pub same_nan: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            limits: Limits {
                chunk: 2_000_000_000,
                plan: 25_000_000_000,
                plan_bytes: 1 << 20,
                memory: 64 << 20,
            },
            kept_bytes: 64 << 20,
            max_refined: DEFAULT_MAX_REFINED,
            reuse: true,
            same_nan: false,
        }
    }
}

/// Data about cells that are much larger than a chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanKind {
    /// The name of a function, as everywhere here.
    pub name: String,
    /// Along each side of a cell, in metres.
    pub size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureKind {
    pub name: String,
    /// How far it looks around, in metres.
    pub looks: u32,
}

/// What a generator can do. Everything happens in this order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Handlers {
    pub plans: Vec<PlanKind>,
    pub terrain: Vec<String>,
    pub features: Vec<FeatureKind>,
    /// Says where the world begins.
    pub beginning: Option<String>,
}

/// A question of a generator with its answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    Material(String, Result<MaterialId, String>),
    /// Whether this mod is there.
    Mod(String, Result<bool, String>),
    /// The values of a property, by the number of the material.
    Property(String, PlainKind, Result<Vec<Option<Plain>>, String>),
}

/// What a generator can ask when it starts, and only then. So everything that it knows about the
/// other mods is known as well.
#[derive(Debug)]
pub struct Questions {
    answers: Answers,
    /// Why it cannot start, whatever it makes of the answers.
    problem: Option<String>,
}

/// Where they come from.
#[derive(Debug)]
enum Answers {
    /// From the mods, for the first copy.
    Mods {
        lookup: Lookup,
        asked: Vec<Asked>,
        /// How much that is.
        bytes: usize,
    },
    /// The same ones as before, for every other copy.
    Before { asked: Arc<[Asked]>, next: usize },
}

/// Generators as they were when a world was made. Nothing else is needed to make its land.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredWorldgen {
    /// How many materials there were, including air.
    pub materials: usize,
    /// In the order in which they work.
    pub generators: Vec<StoredGenerator>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredGenerator {
    pub mod_id: String,
    pub code: Arc<[u8]>,
    /// Everything that it asked, in this order.
    pub asked: Arc<[Asked]>,
}

/// A generator, which can be started any number of times.
pub trait Code: Send + Sync {
    /// Starts a new copy with nothing in its memory. Fails in words for the author of the mod.
    ///
    /// The same code always has to want the same and to ask the same, in the same order. It hands
    /// back the questions, whatever happens.
    fn start(&self, seed: Seed, questions: Questions) -> (Questions, Result<Started, String>);

    /// Two generators are the same if this is the same.
    fn content(&self) -> &[u8];
}

pub struct Started {
    pub handlers: Handlers,
    pub copy: Box<dyn Running>,
}

/// One copy of a generator. Functions are given by their place in [`Handlers`].
///
/// It has to hand back the work, whatever happens.
pub trait Running: Send {
    /// What a cell of a plan contains.
    fn plan(&mut self, plan: usize, cell: [i64; 2], work: Work) -> (Work, Result<Vec<u8>, Fault>);
    fn terrain(&mut self, function: usize, work: Work) -> (Work, Result<(), Fault>);
    fn features(&mut self, function: usize, work: Work) -> (Work, Result<(), Fault>);
    /// The place where the world begins. The height is where to start looking for the ground.
    fn beginning(&mut self, work: Work) -> (Work, Result<[i64; 3], Fault>);
}

/// Why a call of a generator has not worked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// It says so itself.
    Refused(String),
    /// It never got to its end. Nobody knows what is in the memory of this copy now.
    Broken(String),
}

/// Why something was not made. Clones share their text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Which function of which mod, and why.
    pub what: Arc<str>,
    /// The place where it happened.
    pub place: Arc<str>,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.what, self.place)
    }
}

/// Why a chunk is not there.
#[derive(Debug, Clone)]
pub enum Missing {
    /// It cannot be made.
    Failed(Failure),
    /// Somebody else is making a plan that it needs. As soon as that is over, it can be tried
    /// again.
    Waits(Pending),
}

/// How much a function of a generator has used up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// Such as "mods/a/world: `hills`".
    pub function: String,
    pub calls: u64,
    /// The most instructions of all calls.
    pub most: u64,
    /// How many there could have been.
    pub limit: u64,
}

/// Makes any part of a world. Copies share everything.
#[derive(Clone)]
pub struct Worldgen(Arc<Inner>);

struct Inner {
    /// In the order in which their mods load.
    generators: Vec<Generator>,
    settings: Settings,
    seed: Seed,
    /// How many there are, including air.
    materials: usize,
    plans: Arc<Plans>,
    terrain: Shelf<ChunkPos, Result<Chunk, Failure>>,
}

type Plans = Shelf<PlanKey, Result<Arc<[u8]>, Failure>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PlanKey {
    by: usize,
    plan: usize,
    cell: [i64; 2],
}

struct Generator {
    /// For messages, such as "mods/a/world".
    name: String,
    mod_id: String,
    code: Box<dyn Code>,
    handlers: Arc<Handlers>,
    /// What the first copy has asked. All others get the same answers.
    asked: Arc<[Asked]>,
    /// Copies that wait for work. There are never more than have worked at the same time.
    idle: Mutex<Vec<Box<dyn Running>>>,
    /// By kind and place.
    used: [Vec<Used>; 4],
}

#[derive(Default)]
struct Used {
    calls: AtomicU64,
    most: AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Plan,
    Terrain,
    Features,
    Beginning,
}

/// A generator before its first start.
struct NewGenerator {
    name: String,
    mod_id: String,
    code: Box<dyn Code>,
    questions: Questions,
}

/// One function of one generator.
#[derive(Debug, Clone, Copy)]
struct Which {
    by: usize,
    stage: Stage,
    function: usize,
}

/// What is known from earlier tries of the same.
#[derive(Default)]
struct Attempt {
    held: Held,
    /// Copies that have worked before are not good enough.
    only_new_copies: bool,
}

/// Why an area has no terrain yet.
enum Unshaped {
    Again(Vec<PlanKey>),
    Failed(Failure),
}

/// Whether to wait for somebody else who is making a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Patience {
    Wait,
    GiveUp,
}

impl Handlers {
    fn names(&self, stage: Stage) -> Vec<&str> {
        match stage {
            Stage::Plan => self.plans.iter().map(|plan| &plan.name[..]).collect(),
            Stage::Terrain => self.terrain.iter().map(String::as_str).collect(),
            Stage::Features => self.features.iter().map(|one| &one.name[..]).collect(),
            Stage::Beginning => self.beginning.iter().map(String::as_str).collect(),
        }
    }

    fn check(&self) -> Result<(), String> {
        for stage in Stage::ALL {
            if self.names(stage).len() > MAX_FUNCTIONS {
                let what = stage.name();
                return Err(format!(
                    "it has more than {MAX_FUNCTIONS} functions for {what}"
                ));
            }
        }
        let (least, most) = PLAN_SIZES;
        for PlanKind { name, size } in &self.plans {
            if !(least..=most).contains(size) {
                return Err(format!(
                    "the cells of the plan `{name}` are {size} m large, but only {least} to \
                     {most} m are possible"
                ));
            }
        }
        for FeatureKind { name, looks } in &self.features {
            if *looks > MAX_LOOKS {
                return Err(format!(
                    "`{name}` looks {looks} m around, but features can only look {MAX_LOOKS} m. \
                     Whatever is larger has to be a plan"
                ));
            }
        }
        Ok(())
    }
}

impl Stage {
    const ALL: [Self; 4] = [Self::Plan, Self::Terrain, Self::Features, Self::Beginning];

    fn name(self) -> &'static str {
        match self {
            Self::Plan => "plans",
            Self::Terrain => "terrain",
            Self::Features => "features",
            Self::Beginning => "the beginning",
        }
    }
}

impl Asked {
    /// How much memory it takes, more or less.
    fn bytes(&self) -> usize {
        let more = |value: &Option<Plain>| match value {
            Some(Plain::Text(text)) => text.len(),
            Some(Plain::Bytes(bytes)) => bytes.len(),
            _ => 0,
        };
        size_of::<Self>()
            + match self {
                Self::Material(name, _) | Self::Mod(name, _) => name.len(),
                Self::Property(name, _, answer) => {
                    let values = answer.as_deref().unwrap_or_default();
                    name.len() + size_of_val(values) + values.iter().map(more).sum::<usize>()
                }
            }
    }
}

impl Questions {
    /// About the mods as they are now.
    fn new(lookup: Lookup) -> Self {
        Self {
            answers: Answers::Mods {
                lookup,
                asked: vec![],
                bytes: 0,
            },
            problem: None,
        }
    }

    /// Only these, in the same order.
    fn again(asked: Arc<[Asked]>) -> Self {
        Self {
            answers: Answers::Before { asked, next: 0 },
            problem: None,
        }
    }

    /// `answer` is for the first copy. `find` recognizes the same question and has its answer.
    fn ask<T>(
        &mut self,
        answer: impl FnOnce(&Lookup) -> Asked,
        find: impl Fn(&Asked) -> Option<Result<T, String>>,
    ) -> Result<T, String> {
        let problem = match &mut self.answers {
            Answers::Mods {
                lookup,
                asked,
                bytes,
            } => {
                let new = answer(lookup);
                *bytes += new.bytes();
                if *bytes <= MAX_ASKED {
                    let answer = find(&new).expect("it is the same question");
                    asked.push(new);
                    return answer;
                }
                let most = MAX_ASKED >> 20;
                format!("it asks for more than {most} MiB about the mods when it starts")
            }
            Answers::Before { asked, next } => {
                if let Some(answer) = asked.get(*next).and_then(find) {
                    *next += 1;
                    return answer;
                }
                NOT_THE_SAME.to_owned()
            }
        };
        self.problem = Some(problem.clone());
        Err(problem)
    }

    pub fn material(&mut self, name: &str) -> Result<MaterialId, String> {
        self.ask(
            |lookup| Asked::Material(name.to_owned(), lookup.material(name)),
            |asked| match asked {
                Asked::Material(other, answer) if other == name => Some(answer.clone()),
                _ => None,
            },
        )
    }

    /// Whether a mod is there.
    pub fn has(&mut self, id: &str) -> Result<bool, String> {
        self.ask(
            |lookup| Asked::Mod(id.to_owned(), lookup.has(id)),
            |asked| match asked {
                Asked::Mod(other, answer) if other == id => Some(answer.clone()),
                _ => None,
            },
        )
    }

    /// The values of a property, by the number of the material.
    pub fn property(&mut self, name: &str, kind: PlainKind) -> Result<Vec<Option<Plain>>, String> {
        self.ask(
            |lookup| Asked::Property(name.to_owned(), kind, lookup.property(name, kind)),
            |asked| match asked {
                Asked::Property(other, also, answer) if other == name && *also == kind => {
                    Some(answer.clone())
                }
                _ => None,
            },
        )
    }

    /// Everything that was asked. Fails if that is not the same as before.
    fn finish(self) -> Result<Arc<[Asked]>, String> {
        match self.answers {
            Answers::Mods { asked, .. } => Ok(asked.into()),
            Answers::Before { asked, next } if next == asked.len() => Ok(asked),
            Answers::Before { .. } => Err(NOT_THE_SAME.to_owned()),
        }
    }
}

impl Worldgen {
    /// Starts the generators of all mods that have one. The numbers are the places of the mods in
    /// the content. Reports everything that is wrong with any of them.
    pub fn new(
        content: &Arc<Content>,
        seed: Seed,
        settings: Settings,
        codes: impl IntoIterator<Item = (usize, Box<dyn Code>)>,
    ) -> Result<Self, Problems> {
        let codes = codes.into_iter().map(|(by, code)| {
            let one = &content.mods()[by];
            NewGenerator {
                name: format!("{}/world", one.folder),
                mod_id: one.id.clone(),
                code,
                questions: Questions::new(Lookup::new(content.clone(), by)),
            }
        });
        Self::start(seed, settings, content.material_count(), codes)
    }

    fn start(
        seed: Seed,
        settings: Settings,
        materials: usize,
        codes: impl IntoIterator<Item = NewGenerator>,
    ) -> Result<Self, Problems> {
        let report = Report::default();
        let mut generators = vec![];
        for new in codes {
            let NewGenerator {
                name,
                mod_id,
                code,
                questions,
            } = new;
            let (questions, started) = code.start(seed_of(seed, &mod_id), questions);
            let problem = questions.problem.clone();
            let started = problem.map_or(started, Err).and_then(|started| {
                started.handlers.check()?;
                Ok((started, questions.finish()?))
            });
            match started {
                Ok((Started { handlers, copy }, asked)) => {
                    let used = Stage::ALL.map(|stage| {
                        let names = handlers.names(stage);
                        names.iter().map(|_| Used::default()).collect()
                    });
                    generators.push(Generator {
                        name,
                        mod_id,
                        code,
                        handlers: Arc::new(handlers),
                        asked,
                        idle: Mutex::new(vec![copy]),
                        used,
                    });
                }
                Err(why) => report.about(&name, why),
            }
        }
        report.check()?;
        if (generators.iter()).all(|generator| generator.handlers.terrain.is_empty()) {
            report.about("all mods", "nobody makes any terrain, so there is no world");
        }
        report.check()?;
        Ok(Self(Arc::new(Inner {
            generators,
            settings,
            seed,
            materials,
            plans: Arc::new(Shelf::new(settings.kept_bytes)),
            terrain: Shelf::new(settings.kept_bytes),
        })))
    }

    /// Everything that a world has to keep for [`Self::from_stored`].
    pub fn stored(&self) -> StoredWorldgen {
        let generators = self.0.generators.iter().map(|one| StoredGenerator {
            mod_id: one.mod_id.clone(),
            code: one.code.content().into(),
            asked: one.asked.clone(),
        });
        StoredWorldgen {
            materials: self.0.materials,
            generators: generators.collect(),
        }
    }

    /// Whether both make the same world.
    pub fn makes_same_as(&self, other: &Self) -> bool {
        let same = |(one, other): (&Generator, &Generator)| {
            // The name is only for messages.
            one.mod_id == other.mod_id
                && one.code.content() == other.code.content()
                && one.asked == other.asked
        };
        let (own, others) = (&self.0.generators, &other.0.generators);
        self.0.seed == other.0.seed
            && self.0.settings == other.0.settings
            && own.len() == others.len()
            && own.iter().zip(others).all(same)
    }

    /// Makes a chunk. Waits for plans that somebody else is making.
    pub fn chunk(&self, at: ChunkPos) -> Result<Chunk, Failure> {
        waited(self.0.finished(at, 1, Patience::Wait)).map(only)
    }

    /// The same, but never waits for a plan, because meanwhile, this thread could make another
    /// chunk.
    pub fn try_chunk(&self, at: ChunkPos) -> Result<Chunk, Missing> {
        self.0.finished(at, 1, Patience::GiveUp).map(only)
    }

    /// A chunk without any features.
    pub fn terrain(&self, at: ChunkPos) -> Result<Chunk, Failure> {
        waited(self.0.terrain(at, Patience::Wait))
    }

    /// The terrain of a cube with `count` chunks along each side, made as if it was one. The
    /// result has to be the same as [`Self::terrain`] for each of them. `at` is the lowest one,
    /// and all have to be inside the world. The order is that of voxels in a chunk.
    pub fn terrain_in_one_piece(&self, at: ChunkPos, count: usize) -> Result<Vec<Chunk>, Failure> {
        waited(self.0.shaped_chunks(at, count))
    }

    /// The same with features, for [`Self::chunk`].
    pub fn chunks_in_one_piece(&self, at: ChunkPos, count: usize) -> Result<Vec<Chunk>, Failure> {
        waited(self.0.finished(at, count, Patience::Wait))
    }

    /// Terrain with only one sample every `step` metres: 32 along each side, in the order of
    /// voxels in a chunk. Refined voxels show their parents.
    ///
    /// # Panics
    /// If the step is not 1, 2, 4, or another power of two up to 256, or if `low` is not a
    /// multiple of it. Everybody has to ask for the same places, because generators are only
    /// exact at some of them.
    pub fn samples(&self, low: [i64; 3], step: i64) -> Result<Solids, Failure> {
        assert!((1..=MAX_STEP).contains(&step) && step.count_ones() == 1);
        assert!(low.iter().all(|n| n.rem_euclid(step) == 0));
        let size = CHUNK_SIZE as usize;
        let ground = waited(self.0.shaped(Area { low, size, step }))?;
        Ok(ground.solids)
    }

    /// Where the world begins. The last mod that says something about it is right. The height is
    /// where to start looking for the ground.
    pub fn beginning(&self) -> Result<VoxelPos, Failure> {
        waited(self.0.beginning())
    }

    /// What every function has used up so far.
    pub fn usage(&self) -> Vec<Usage> {
        let mut all = vec![];
        for generator in &self.0.generators {
            for stage in Stage::ALL {
                let used = &generator.used[stage as usize];
                for (name, used) in generator.handlers.names(stage).iter().zip(used) {
                    all.push(Usage {
                        function: format!("{}: `{name}`", generator.name),
                        calls: used.calls.load(Ordering::Relaxed),
                        most: used.most.load(Ordering::Relaxed),
                        limit: match stage {
                            Stage::Plan | Stage::Beginning => self.0.settings.limits.plan,
                            Stage::Terrain | Stage::Features => self.0.settings.limits.chunk,
                        },
                    });
                }
            }
        }
        all
    }
}

impl fmt::Debug for Worldgen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.0.generators.iter().map(|generator| &generator.name);
        f.debug_list().entries(names).finish()
    }
}

fn only(chunks: Vec<Chunk>) -> Chunk {
    let [chunk] = <[Chunk; 1]>::try_from(chunks).expect("only one was wanted");
    chunk
}

fn waited<T>(result: Result<T, Missing>) -> Result<T, Failure> {
    result.map_err(|missing| match missing {
        Missing::Failed(failure) => failure,
        Missing::Waits(_) => unreachable!("it has waited"),
    })
}

/// Otherwise, two mods that use the same names would have trees in the same places.
fn seed_of(world: Seed, mod_id: &str) -> Seed {
    world.derive(mod_id)
}

impl Generator {
    /// Fails in words for the author of the mod.
    fn new_copy(&self, seed: Seed) -> Result<Box<dyn Running>, String> {
        let questions = Questions::again(self.asked.clone());
        let (questions, started) = self.code.start(seed_of(seed, &self.mod_id), questions);
        if let Some(problem) = questions.problem {
            return Err(problem);
        }
        let started = started.map_err(|why| format!("it does not start again: {why}"))?;
        questions.finish()?;
        match started.handlers == *self.handlers {
            true => Ok(started.copy),
            false => Err(NOT_THE_SAME.to_owned()),
        }
    }
}

const NEVER_POISONED: &str = "nothing can panic while this is locked";

impl Inner {
    /// Calls one function. Maybe it has to be called again, and then with these plans.
    fn call<T>(
        &self,
        which: Which,
        attempt: &mut Attempt,
        kind: WorkKind,
        run: impl FnOnce(&mut dyn Running, Work) -> (Work, Result<T, Fault>),
    ) -> Result<(WorkKind, T), Halt> {
        let Which {
            by,
            stage,
            function,
        } = which;
        let generator = &self.generators[by];
        let idle = generator.idle.lock().expect(NEVER_POISONED).pop();
        let idle = idle.filter(|_| !attempt.only_new_copies);
        let is_new = idle.is_none();
        let copy = idle.map_or_else(|| generator.new_copy(self.seed), Ok);
        let mut copy = copy.map_err(Halt::Wrong)?;
        let work = Work {
            by,
            handlers: generator.handlers.clone(),
            readable: match stage {
                Stage::Plan => function,
                _ => generator.handlers.plans.len(),
            },
            plans: self.plans.clone(),
            held: std::mem::take(&mut attempt.held),
            kind,
            halt: None,
            materials: self.materials,
            max_refined: self.settings.max_refined,
            instructions: 0,
        };
        let (work, result) = run(&mut *copy, work);
        attempt.held = work.held;
        let is_broken = matches!(result, Err(Fault::Broken(_)));
        if self.settings.reuse && !is_broken {
            generator.idle.lock().expect(NEVER_POISONED).push(copy);
        }
        if let Some(halt) = work.halt {
            return Err(halt);
        }
        if !is_new && is_broken {
            // What counts is what a new copy does. This one may have run out of memory because of
            // everything that it has done before.
            attempt.only_new_copies = true;
            return Err(Halt::Again(vec![]));
        }
        let used = &generator.used[stage as usize][function];
        used.calls.fetch_add(1, Ordering::Relaxed);
        let most = work.instructions / work.kind.chunk_count();
        used.most.fetch_max(most, Ordering::Relaxed);
        match result {
            Ok(result) => Ok((work.kind, result)),
            Err(Fault::Refused(why) | Fault::Broken(why)) => Err(Halt::Wrong(why)),
        }
    }

    /// Tells whoever made something why it did not work.
    fn failure(&self, which: Which, place: String, why: &str) -> Failure {
        let generator = &self.generators[which.by];
        let name = generator.handlers.names(which.stage)[which.function];
        Failure {
            what: format!("{}: `{name}`: {why}", generator.name).into(),
            place: place.into(),
        }
    }

    /// Gets plans that a call needs.
    fn hold(
        &self,
        attempt: &mut Attempt,
        keys: Vec<PlanKey>,
        patience: Patience,
    ) -> Result<(), Missing> {
        let mut waits = None;
        for key in keys {
            match self.plan(key, patience) {
                Ok(plan) => attempt.held.insert(key, plan),
                // Meanwhile, this thread can make the others.
                Err(Missing::Waits(pending)) => waits = Some(pending),
                // The first failure counts, so that it is the same one every time.
                Err(failed) if waits.is_none() => return Err(failed),
                Err(_) => break,
            }
        }
        waits.map_or(Ok(()), |pending| Err(Missing::Waits(pending)))
    }

    fn plan(&self, key: PlanKey, patience: Patience) -> Result<Arc<[u8]>, Missing> {
        let PlanKey { by, plan, cell } = key;
        let which = Which {
            by,
            stage: Stage::Plan,
            function: plan,
        };
        let mut attempt = Attempt::default();
        loop {
            let ticket = match self.plans.take(key) {
                Taken::Made(plan) => return plan.map_err(Missing::Failed),
                Taken::Pending(pending) if patience == Patience::Wait => {
                    pending.wait();
                    continue;
                }
                Taken::Pending(pending) => return Err(Missing::Waits(pending)),
                Taken::Yours(ticket) => ticket,
            };
            let made = self.call(which, &mut attempt, WorkKind::Thinking, |copy, work| {
                copy.plan(plan, cell, work)
            });
            let most = self.settings.limits.plan_bytes;
            let made = match made {
                Err(Halt::Again(keys)) => {
                    // It only depends on plans that were declared before it, so this ends.
                    drop(ticket);
                    self.hold(&mut attempt, keys, patience)?;
                    continue;
                }
                Err(Halt::Wrong(why)) => Err(why),
                Ok((_, bytes)) if bytes.len() > most => Err(format!(
                    "one cell of a plan can only have {} KiB, not {}",
                    most >> 10,
                    bytes.len().div_ceil(1 << 10)
                )),
                Ok((_, bytes)) => Ok(Arc::from(bytes)),
            };
            let place = || format!("the cell {}, {}", cell[0], cell[1]);
            let made: Result<Arc<[u8]>, _> = made.map_err(|why| self.failure(which, place(), &why));
            let bytes = made.as_ref().map_or(0, |plan| plan.len());
            ticket.put(made.clone(), bytes + FIXED_BYTES);
            return made.map_err(Missing::Failed);
        }
    }

    /// The terrain of a chunk.
    fn terrain(&self, at: ChunkPos, patience: Patience) -> Result<Chunk, Missing> {
        let mut attempt = Attempt::default();
        loop {
            let ticket = match self.terrain.take(at) {
                Taken::Made(chunk) => return chunk.map_err(Missing::Failed),
                // This never takes long, because nobody makes a plan meanwhile.
                Taken::Pending(pending) => {
                    pending.wait();
                    continue;
                }
                Taken::Yours(ticket) => ticket,
            };
            let area = Area::chunks(at, 1);
            let made = self.shape(area, &mut attempt).and_then(|(ground, last)| {
                let chunks = self.cut(ground, 1, last, area);
                chunks.map(only).map_err(Unshaped::Failed)
            });
            let made = match made {
                Err(Unshaped::Again(keys)) => {
                    drop(ticket);
                    self.hold(&mut attempt, keys, patience)?;
                    continue;
                }
                Err(Unshaped::Failed(failure)) => Err(failure),
                Ok(chunk) => Ok(chunk),
            };
            let bytes = made.as_ref().map_or(0, Chunk::memory);
            ticket.put(made.clone(), bytes + FIXED_BYTES);
            return made.map_err(Missing::Failed);
        }
    }

    fn cut(
        &self,
        ground: Ground,
        count: usize,
        last: Which,
        area: Area,
    ) -> Result<Vec<Chunk>, Failure> {
        let chunks = work::cut(ground, count, self.settings.max_refined);
        chunks.map_err(|why| self.failure(last, place_of(area), &why))
    }

    /// Lets every mod shape an area. Fails with the plans that are missing, or with what is wrong.
    /// Also returns the last function that has worked on it.
    fn shape(&self, area: Area, attempt: &mut Attempt) -> Result<(Ground, Which), Unshaped> {
        let mut ground = Ground::empty();
        let mut last = None;
        for which in self.functions(Stage::Terrain) {
            let kind = WorkKind::Terrain(area, ground);
            let made = self.call(which, attempt, kind, |copy, work| {
                copy.terrain(which.function, work)
            });
            ground = match made {
                Ok((WorkKind::Terrain(_, ground), ())) => ground,
                Ok(_) => unreachable!("it keeps its kind"),
                Err(Halt::Again(keys)) => return Err(Unshaped::Again(keys)),
                Err(Halt::Wrong(why)) => {
                    let failure = self.failure(which, place_of(area), &why);
                    return Err(Unshaped::Failed(failure));
                }
            };
            last = Some(which);
        }
        Ok((ground, last.expect("somebody makes terrain")))
    }

    /// Terrain that nobody keeps.
    fn shaped(&self, area: Area) -> Result<Ground, Missing> {
        self.shaped_by(area).map(|(ground, _)| ground)
    }

    fn shaped_by(&self, area: Area) -> Result<(Ground, Which), Missing> {
        let mut attempt = Attempt::default();
        loop {
            match self.shape(area, &mut attempt) {
                Ok(done) => return Ok(done),
                Err(Unshaped::Again(keys)) => self.hold(&mut attempt, keys, Patience::Wait)?,
                Err(Unshaped::Failed(failure)) => return Err(Missing::Failed(failure)),
            }
        }
    }

    fn shaped_chunks(&self, at: ChunkPos, count: usize) -> Result<Vec<Chunk>, Missing> {
        let area = Area::chunks(at, count);
        let (ground, last) = self.shaped_by(area)?;
        let chunks = self.cut(ground, count, last, area);
        chunks.map_err(Missing::Failed)
    }

    /// Chunks with everything in them.
    fn finished(
        &self,
        at: ChunkPos,
        count: usize,
        patience: Patience,
    ) -> Result<Vec<Chunk>, Missing> {
        let features = || self.functions(Stage::Features);
        let looks = |which: Which| {
            let features = &self.generators[which.by].handlers.features;
            let looks = features[which.function].looks;
            i64::from(looks.div_ceil(CHUNK_SIZE as u32))
        };
        let margin = features().map(looks).max().unwrap_or(0);
        let near = Arc::new(self.near(at, count, margin, patience)?);
        let own = near.own();
        if features().next().is_none() {
            return Ok(own);
        }
        let area = Area::chunks(at, count);
        let mut attempt = Attempt::default();
        'again: loop {
            let mut ground = work::join(&own, count);
            let mut last = None;
            for which in features() {
                let kind = WorkKind::Features {
                    area,
                    ground,
                    near: near.clone(),
                    looks: looks(which),
                };
                let made = self.call(which, &mut attempt, kind, |copy, work| {
                    copy.features(which.function, work)
                });
                ground = match made {
                    Ok((WorkKind::Features { ground, .. }, ())) => ground,
                    Ok(_) => unreachable!("it keeps its kind"),
                    Err(Halt::Again(keys)) => {
                        self.hold(&mut attempt, keys, patience)?;
                        continue 'again;
                    }
                    Err(Halt::Wrong(why)) => {
                        let failure = self.failure(which, place_of(area), &why);
                        return Err(Missing::Failed(failure));
                    }
                };
                last = Some(which);
            }
            let last = last.expect("there is at least one");
            let chunks = self.cut(ground, count, last, area);
            return chunks.map_err(Missing::Failed);
        }
    }

    /// The terrain of some chunks and of those around them. Outside of the world, there is
    /// nothing.
    fn near(
        &self,
        at: ChunkPos,
        count: usize,
        margin: i64,
        patience: Patience,
    ) -> Result<Near, Missing> {
        let side = count as i64 + 2 * margin;
        let mut blocks = vec![];
        for index in 0..side.pow(3) {
            let offset = [index % side, index / side / side, index / side % side];
            let [x, y, z] = offset.map(|n| n - margin);
            blocks.push(match at.offset(x, y, z) {
                Some(at) => self.terrain(at, patience)?,
                None => Chunk::uniform(MaterialId::AIR),
            });
        }
        Ok(Near {
            margin,
            side,
            blocks,
        })
    }

    fn beginning(&self) -> Result<VoxelPos, Missing> {
        let Some(which) = self.functions(Stage::Beginning).last() else {
            return Err(Missing::Failed(Failure {
                what: "all mods: nobody says where the world begins".into(),
                place: "the beginning".into(),
            }));
        };
        let mut attempt = Attempt::default();
        loop {
            let made = self.call(which, &mut attempt, WorkKind::Thinking, |copy, work| {
                copy.beginning(work)
            });
            let why = match made {
                Ok((_, [x, y, z])) => match VoxelPos::new(x, y, z) {
                    Ok(place) => return Ok(place),
                    Err(error) => error.to_string(),
                },
                Err(Halt::Again(keys)) => {
                    self.hold(&mut attempt, keys, Patience::Wait)?;
                    continue;
                }
                Err(Halt::Wrong(why)) => why,
            };
            let failure = self.failure(which, "the beginning".to_owned(), &why);
            return Err(Missing::Failed(failure));
        }
    }

    /// All functions for a stage, in the order in which they work.
    fn functions(&self, stage: Stage) -> impl Iterator<Item = Which> {
        let generators = self.generators.iter().enumerate();
        generators.flat_map(move |(by, generator)| {
            let count = generator.used[stage as usize].len();
            (0..count).map(move |function| Which {
                by,
                stage,
                function,
            })
        })
    }
}

/// What keeping something takes up in any case, about.
const FIXED_BYTES: usize = 256;

fn place_of(area: Area) -> String {
    let [x, y, z] = area.low;
    match area.size as i64 * area.step {
        CHUNK_SIZE => format!("the chunk at {x}, {y}, {z}"),
        size => format!("{size} m from {x}, {y}, {z}"),
    }
}

impl WorkKind {
    fn chunk_count(&self) -> u64 {
        match self {
            Self::Thinking => 1,
            Self::Terrain(area, _) | Self::Features { area, .. } => area.chunk_count(),
        }
    }
}

impl Near {
    /// Only the blocks that belong to the area itself.
    fn own(&self) -> Vec<Chunk> {
        let inside = self.margin..self.side - self.margin;
        let blocks = (0..).zip(&self.blocks).filter(|(index, _)| {
            let side = self.side;
            let place = [index % side, index / side / side, index / side % side];
            place.iter().all(|n| inside.contains(n))
        });
        blocks.map(|(_, block)| block.clone()).collect()
    }
}
