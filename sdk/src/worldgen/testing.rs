//! Trying out a generator without starting the game. `cargo test` in the folder of its code is
//! enough.
//!
//! Everything runs on the code of the real engine, only without a sandbox: a panic just fails the
//! test, and nothing is stopped for taking too long.

use std::{cell::RefCell, collections::BTreeMap, marker::PhantomData, path::PathBuf};

use hs_core::{
    pos::{ChunkPos, VoxelPos},
    rng::Seed,
};
use hs_mod::{
    Lookup,
    worldgen::{
        Code, Fault, FeatureKind, Handlers, PlanKind, Questions, Running as Copy, Settings,
        Started, Work, Worldgen,
    },
};
use hs_world::chunk::Chunk;

use crate::{
    host::from_id,
    testing::{load, own_mod},
    types::{Material, Result},
    worldgen::{
        host,
        start::{Generator, Running},
    },
};

/// How many chunks a test can look at before the first ones are made again.
const MAX_SEEN: usize = 1000;

/// A world made by one generator.
///
/// All mods in the folder are there with their data, but only this one makes something. Every part
/// of the world is made when a test looks at it, and most of it is kept for a while.
pub struct World<G> {
    worldgen: Worldgen,
    lookup: Lookup,
    /// Chunks that a test has looked at. The next voxel is often in the same one.
    seen: RefCell<BTreeMap<ChunkPos, Chunk>>,
    code: PhantomData<fn() -> G>,
}

impl<G: Generator> World<G> {
    /// A world of the mod whose code is being tested.
    ///
    /// # Panics
    /// If the generator does not start, or if something is wrong with the data of any mod in the
    /// folder.
    pub fn new(seed: u64) -> Self {
        let (mods, name) = own_mod();
        Self::with(mods, &name, seed)
    }

    /// The same with the mods in this folder, of which the one in `name` makes something.
    #[doc(hidden)]
    pub fn with(mods: PathBuf, name: &str, seed: u64) -> Self {
        let (content, by) = load(mods, name);
        let native: Box<dyn Code> = Box::new(Native::<G>(PhantomData));
        let worldgen = Worldgen::new(&content, Seed(seed), Settings::default(), [(by, native)]);
        Self {
            worldgen: worldgen.unwrap_or_else(|problems| panic!("{problems}")),
            lookup: Lookup::new(content, by),
            seen: RefCell::default(),
            code: PhantomData,
        }
    }

    /// A material of any mod.
    ///
    /// # Panics
    /// If there is none with this name, or if `mod.toml` does not list the mod.
    pub fn material(&self, name: &str) -> Material {
        let material = self.lookup.material(name);
        from_id(material.unwrap_or_else(|problem| panic!("{problem}")))
    }

    /// What a voxel is made of when everything is finished. One with microvoxels counts as its
    /// parent.
    ///
    /// # Panics
    /// If it is outside the world, or if this part of the world cannot be made.
    pub fn get(&self, at: [i64; 3]) -> Material {
        let at = voxel(at);
        let mut seen = self.seen.borrow_mut();
        if seen.len() == MAX_SEEN {
            seen.clear();
        }
        let chunk = seen.entry(at.chunk()).or_insert_with(|| {
            let chunk = self.worldgen.chunk(at.chunk());
            chunk.unwrap_or_else(|failure| panic!("{failure}"))
        });
        from_id(chunk.cell(at.local()).solid.material())
    }

    /// Where the world begins, before anybody has looked for the ground.
    ///
    /// # Panics
    /// If the generator does not know it.
    pub fn begins_at(&self) -> [i64; 3] {
        let at = self.worldgen.beginning();
        let at = at.unwrap_or_else(|failure| panic!("{failure}"));
        [at.x(), at.y(), at.z()]
    }

    /// Makes 64 m around a place in one piece and in chunks, once with all features and once with
    /// only the terrain. This finds everything that is cut off at a border.
    ///
    /// # Panics
    /// If there is any difference. The message says where.
    pub fn check_seams(&self, near: [i64; 3]) {
        let low = voxel(near.map(|n| n - 16)).chunk();
        let pieces: Vec<_> = (0..8)
            .map(|n| low.offset(n % 2, n / 4, n / 2 % 2).expect(OUTSIDE))
            .collect();
        let terrain = |at: &ChunkPos| self.worldgen.terrain(*at);
        let chunk = |at: &ChunkPos| self.worldgen.chunk(*at);
        let ways = [
            (
                "the terrain",
                self.worldgen.terrain_in_one_piece(low, 2),
                pieces.iter().map(terrain).collect::<Result<Vec<_>, _>>(),
            ),
            (
                "a feature",
                self.worldgen.chunks_in_one_piece(low, 2),
                pieces.iter().map(chunk).collect(),
            ),
        ];
        for (what, whole, parts) in ways {
            let whole = whole.unwrap_or_else(|failure| panic!("{failure}"));
            let parts = parts.unwrap_or_else(|failure| panic!("{failure}"));
            for ((at, whole), part) in pieces.iter().zip(&whole).zip(&parts) {
                if let Some(local) = whole.first_difference(part) {
                    let at = at.voxel(local);
                    let [x, y, z] = [at.x(), at.y(), at.z()];
                    panic!("{what} at {x}, {y}, {z} depends on where chunks begin");
                }
            }
        }
    }

    #[doc(hidden)]
    pub fn worldgen(&self) -> &Worldgen {
        &self.worldgen
    }
}

const OUTSIDE: &str = "this place is outside the world";

fn voxel([x, y, z]: [i64; 3]) -> VoxelPos {
    VoxelPos::new(x, y, z).expect(OUTSIDE)
}

/// The code of a generator as a part of this program.
#[doc(hidden)]
pub struct Native<G>(pub PhantomData<fn() -> G>);

impl<G: Generator> Code for Native<G> {
    fn start(&self, seed: Seed, questions: Questions) -> (Questions, Result<Started, String>) {
        let start = || Running::<G>::start(seed);
        let (questions, running) = host::enter_start(questions, start);
        let running = running.map_err(|error| error.0);
        let started = running.map(|running| {
            let names = running.names();
            let plan = |(name, size)| PlanKind { name, size };
            let feature = |(name, looks)| FeatureKind { name, looks };
            let handlers = Handlers {
                plans: names.plans.into_iter().map(plan).collect(),
                terrain: names.terrain,
                features: names.features.into_iter().map(feature).collect(),
                beginning: names.beginning,
            };
            Started {
                handlers,
                copy: Box::new(running),
            }
        });
        (questions, started)
    }

    fn content(&self) -> &[u8] {
        // It is a part of this program, and there is only one.
        &[]
    }
}

impl<G: Generator> Copy for Running<G> {
    fn plan(&mut self, plan: usize, cell: [i64; 2], work: Work) -> (Work, Result<Vec<u8>, Fault>) {
        enter(work, || Running::plan(self, plan, cell))
    }

    fn terrain(&mut self, function: usize, work: Work) -> (Work, Result<(), Fault>) {
        enter(work, || Running::terrain(self, function))
    }

    fn features(&mut self, function: usize, work: Work) -> (Work, Result<(), Fault>) {
        enter(work, || Running::features(self, function))
    }

    fn beginning(&mut self, work: Work) -> (Work, Result<[i64; 3], Fault>) {
        enter(work, || Running::beginning(self))
    }
}

fn enter<T>(work: Work, run: impl FnOnce() -> Result<T>) -> (Work, Result<T, Fault>) {
    let (work, result) = host::enter_work(work, run);
    let result = match result {
        Ok(result) => result.map_err(|error| Fault::Refused(error.0)),
        // The work knows why.
        Err(halted) => Err(Fault::Broken(halted.to_string())),
    };
    (work, result)
}
