//! Makes the same chunks in every way that must not matter.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    hash::Hasher,
    sync::Arc,
};

use hs_core::{
    hash::FixedHasher,
    pos::{CHUNK_SIZE, ChunkPos, LocalPos, MicroPos, WORLD_LIMIT},
    rng::{Rng, Seed},
};
use hs_mod::{
    Content, Problems,
    worldgen::{Failure, Settings, Usage, Worldgen},
};
use hs_server::Beginning;
use hs_world::{
    chunk::{Chunk, Solid},
    material::MaterialId,
};

use crate::{picture::ground, threads::for_all};

/// Chunks are checked in cubes with this many along each side.
const SIDE: usize = 3;
const CUBE: usize = SIDE * SIDE * SIDE;
/// How many differences of each kind are shown.
const SHOWN: usize = 3;

/// Why chunks are not the same every time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    /// Only new copies of the generator do the same.
    Memory,
    /// Only processors that treat NaN in the same way do the same.
    Numbers,
    /// Several chunks at once are not the same as one after the other.
    Seams,
}

/// How much to look at.
#[derive(Debug, Clone, Copy)]
pub struct Extent {
    /// How many random places there are, besides the beginning and the edges of the world.
    pub places: usize,
    pub threads: usize,
}

/// What is wrong with the generators of a world.
#[derive(Debug)]
pub struct Findings {
    pub seed: Seed,
    pub chunks: usize,
    /// Stands for the content of all chunks, on every computer.
    pub hash: u64,
    /// The first difference in each chunk, in words.
    pub differences: BTreeMap<Cause, BTreeMap<ChunkPos, String>>,
    /// Chunks that cannot be made, by the reason.
    pub missing: BTreeMap<Arc<str>, BTreeSet<ChunkPos>>,
    /// Why nobody can play in this world, if that is so.
    pub beginning: Result<(), String>,
    pub usage: Vec<Usage>,
}

/// One way to make all chunks. They are compared with what new copies do, which is right.
#[derive(Debug, Clone, Copy)]
struct Way {
    /// Why they are different, if they are.
    cause: Cause,
    is_shuffled: bool,
    threads: usize,
}

/// What one way has made of a chunk.
struct Compared {
    at: ChunkPos,
    missing: Vec<Arc<str>>,
    difference: Option<String>,
}

/// The terrain, and the finished chunk.
type Made = [Result<Chunk, Failure>; 2];

/// Makes chunks at the beginning of the world, at its edges, and at random places. Fails if the
/// generators do not even start.
pub fn check(
    content: &Arc<Content>,
    seed: Seed,
    settings: Settings,
    Extent { places, threads }: Extent,
) -> Result<Findings, Problems> {
    let abilities = content.player()?;
    let load = |reuse, same_nan| {
        let settings = Settings {
            reuse,
            same_nan,
            ..settings
        };
        Worldgen::load(content, seed, settings)
    };
    let first = load(false, false)?;
    let chunks = chunks(&first, seed, places);
    let expected = for_all(threads, &chunks, |at| one(&first, *at));

    let compare = |index: usize, made: &Made| Compared {
        at: chunks[index],
        missing: reasons(made),
        difference: difference(content, chunks[index], made, &expected[index]),
    };
    let run = |way: &Way| -> Result<_, Problems> {
        let worldgen = load(way.cause == Cause::Memory, way.cause == Cause::Numbers)?;
        let compared: Vec<Vec<_>> = if way.cause == Cause::Seams {
            let cubes: Vec<_> = (0..chunks.len()).step_by(CUBE).collect();
            for_all(way.threads, &cubes, |first| {
                let made = in_one_piece(&worldgen, chunks[*first]);
                let made = (*first..).zip(&made);
                made.map(|(index, made)| compare(index, made)).collect()
            })
        } else {
            let mut order: Vec<_> = (0..chunks.len()).collect();
            if way.is_shuffled {
                shuffle(&mut order, &mut seed.derive("order").at(0, 0, 0));
            }
            for_all(way.threads, &order, |index| {
                vec![compare(*index, &one(&worldgen, chunks[*index]))]
            })
        };
        Ok((way.cause, compared, worldgen.usage()))
    };
    let ways = |all: &[(Cause, bool)], threads| {
        let way = |&(cause, is_shuffled)| Way {
            cause,
            is_shuffled,
            threads,
        };
        all.iter().map(way).collect::<Vec<_>>()
    };
    // On one thread, a mistake is the same one every time. These can run side by side.
    let alone = ways(&[(Cause::Memory, false), (Cause::Memory, true)], 1);
    let mut results = for_all(alone.len(), &alone, run);
    let causes = [Cause::Memory, Cause::Numbers, Cause::Seams];
    let together = ways(&causes.map(|cause| (cause, true)), threads);
    results.extend(together.iter().map(run));

    let mut findings = Findings {
        seed,
        chunks: chunks.len(),
        hash: hash_of(expected.iter().map(|[_, chunk]| chunk)),
        differences: BTreeMap::new(),
        missing: BTreeMap::new(),
        beginning: Beginning::find(&first, &Arc::new(content.materials()), &abilities).map(drop),
        usage: first.usage(),
    };
    for (at, made) in chunks.iter().zip(&expected) {
        findings.note_missing(*at, reasons(made));
    }
    for result in results {
        let (cause, compared, usage) = result?;
        for one in compared.into_iter().flatten() {
            findings.note_missing(one.at, one.missing);
            if let Some(difference) = one.difference {
                let known = findings.differences.entry(cause).or_default();
                known.entry(one.at).or_insert(difference);
            }
        }
        for (all, more) in findings.usage.iter_mut().zip(usage) {
            all.calls += more.calls;
            all.most = all.most.max(more.most);
        }
    }
    Ok(findings)
}

/// All chunks to look at, one cube after the other.
fn chunks(worldgen: &Worldgen, seed: Seed, places: usize) -> Vec<ChunkPos> {
    let cubes = cubes(worldgen, seed, places).into_iter();
    cubes.flat_map(chunks_of).collect()
}

/// The lowest chunk of each cube. The ground goes through most of them.
fn cubes(worldgen: &Worldgen, seed: Seed, places: usize) -> Vec<ChunkPos> {
    let begins = worldgen.beginning();
    let [x, y, z] = begins.map_or([0; 3], |at| [at.x(), at.y(), at.z()]);
    // One of its chunks is in the middle, if the world does not end before.
    let around = |[x, y, z]: [i64; 3]| {
        let [x, y, z] = [x, y, z].map(|n| {
            let most = ChunkPos::MAX.x() + 1 - SIDE as i64;
            (n.div_euclid(CHUNK_SIZE) - 1).clamp(ChunkPos::MIN.x(), most)
        });
        ChunkPos::new(x, y, z).expect("it is inside")
    };
    let (low, high) = (-WORLD_LIMIT, WORLD_LIMIT - 1);
    let next = SIDE as i64 * CHUNK_SIZE;
    let mut cubes = vec![
        around([x, y, z]),
        around([x + next, y, z]),
        around([x, y, z + next]),
        around([x + next, y, z + next]),
        around([x, low, z]),
        around([x, high, z]),
    ];
    let mut rng = seed.derive("places").at(0, 0, 0);
    let mut anywhere = || i64::from(rng.below(2 * WORLD_LIMIT as u32)) - WORLD_LIMIT;
    let random = (0..places).map(|_| [anywhere(), anywhere()]);
    let corners = [[low, low], [low, high], [high, low], [high, high]];
    cubes.extend(corners.into_iter().chain(random).map(|[x, z]| {
        let height = ground(worldgen, [x, y, z]);
        around([x, height.unwrap_or(y), z])
    }));
    cubes
}

/// All chunks of a cube, in the order of voxels in a chunk.
fn chunks_of(low: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    (0..CUBE).map(move |n| {
        let [x, y, z] = [n % SIDE, n / SIDE / SIDE, n / SIDE % SIDE].map(|n| n as i64);
        low.offset(x, y, z).expect("the whole cube is inside")
    })
}

fn one(worldgen: &Worldgen, at: ChunkPos) -> Made {
    [worldgen.terrain(at), worldgen.chunk(at)]
}

/// The same for all chunks of a cube.
fn in_one_piece(worldgen: &Worldgen, low: ChunkPos) -> Vec<Made> {
    let split = |made: Result<Vec<Chunk>, Failure>| match made {
        Ok(chunks) => chunks.into_iter().map(Ok).collect(),
        Err(failure) => vec![Err(failure); CUBE],
    };
    let terrain = split(worldgen.terrain_in_one_piece(low, SIDE));
    let finished = split(worldgen.chunks_in_one_piece(low, SIDE));
    let both = terrain.into_iter().zip(finished);
    both.map(|(terrain, finished)| [terrain, finished])
        .collect()
}

fn shuffle(all: &mut [usize], rng: &mut Rng) {
    for n in (1..all.len()).rev() {
        all.swap(n, rng.below(n as u32 + 1) as usize);
    }
}

fn reasons(made: &Made) -> Vec<Arc<str>> {
    let failures = made.iter().filter_map(|made| made.as_ref().err());
    failures.map(|failure| failure.what.clone()).collect()
}

/// The first voxel that is not as expected, in words. Chunks that are missing do not count.
fn difference(content: &Content, at: ChunkPos, made: &Made, expected: &Made) -> Option<String> {
    let stages = made.iter().zip(expected).zip(["the terrain", "a feature"]);
    { stages }.find_map(|((made, expected), what)| {
        let (made, expected) = (made.as_ref().ok()?, expected.as_ref().ok()?);
        let local = made.first_difference(expected)?;
        let describe = |chunk: &Chunk| {
            let solid = chunk.cell(local).solid;
            let name = content.name(solid.material());
            match solid {
                Solid::Whole(_) => name.to_string(),
                Solid::Refined { .. } => format!("{name} with some microvoxels"),
            }
        };
        let (made, expected) = (describe(made), describe(expected));
        let at = at.voxel(local);
        let place = format!("{what} at {}, {}, {}", at.x(), at.y(), at.z());
        Some(match made == expected {
            true => format!("{place} is {made}, but not always the same ones"),
            false => format!("{place} is {made} instead of {expected}"),
        })
    })
}

/// Stands for the chunks that [`check`] looks at, as this generator makes them. The same world has
/// the same one on every computer. Leaves out what cannot be made.
pub fn hash(worldgen: &Worldgen, seed: Seed, Extent { places, threads }: Extent) -> u64 {
    let chunks = chunks(worldgen, seed, places);
    hash_of(&for_all(threads, &chunks, |at| worldgen.chunk(*at)))
}

fn hash_of<'a>(all: impl IntoIterator<Item = &'a Result<Chunk, Failure>>) -> u64 {
    let mut hasher = FixedHasher::default();
    let mut solids = vec![MaterialId::AIR; LocalPos::COUNT];
    let mut micros = vec![MaterialId::AIR; MicroPos::COUNT];
    for chunk in all.into_iter().flatten() {
        chunk.read_solids(&mut solids);
        solids
            .iter()
            .for_each(|cell| hasher.write_u32(cell.0.into()));
        for (at, brick) in chunk.refined() {
            hasher.write_u32(at.index() as u32);
            brick.read(&mut micros);
            micros
                .iter()
                .for_each(|cell| hasher.write_u32(cell.0.into()));
        }
    }
    hasher.finish()
}

impl Findings {
    pub fn is_good(&self) -> bool {
        self.differences.is_empty() && self.missing.is_empty() && self.beginning.is_ok()
    }

    fn note_missing(&mut self, at: ChunkPos, reasons: Vec<Arc<str>>) {
        for why in reasons {
            self.missing.entry(why).or_default().insert(at);
        }
    }
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Memory => {
                "a generator remembers something from one call to the next, such as in a `static`"
            }
            Self::Numbers => {
                "a generator uses the bits of NaN, which are not the same on every processor"
            }
            Self::Seams => {
                "a generator does something else where a chunk ends, such as cutting something off"
            }
        })
    }
}

impl fmt::Display for Findings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { seed, chunks, .. } = self;
        writeln!(f, "Made {chunks} chunks with seed {} in six ways.", seed.0)?;
        for (cause, found) in &self.differences {
            let count = found.len();
            writeln!(f, "WRONG: {count} chunks are not always the same. {cause}:")?;
            for difference in found.values().take(SHOWN) {
                writeln!(f, "    {difference}")?;
            }
        }
        for (why, missing) in &self.missing {
            let at = missing.first().expect("something is missing").origin();
            let (x, y, z) = (at.x(), at.y(), at.z());
            let count = missing.len();
            writeln!(
                f,
                "MISSING: {count} chunks, such as the one at {x}, {y}, {z}:"
            )?;
            writeln!(f, "    {why}")?;
        }
        if let Err(why) = &self.beginning {
            writeln!(f, "WRONG: nobody can play in this world:\n    {why}")?;
        }
        if self.is_good() {
            let hash = self.hash;
            writeln!(
                f,
                "They are always the same. On every computer, they are {hash:016x}."
            )?;
        }
        write!(f, "How much of its limit each function needs at most:")?;
        for one in &self.usage {
            let part = one.most as f64 / one.limit as f64 * 100.0;
            write!(
                f,
                "\n{part:7.1} % in {} calls of {}",
                one.calls, one.function
            )?;
        }
        Ok(())
    }
}
