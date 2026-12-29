//! Loads chunks where players are, and unloads them where nobody has been near for a while.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Bound::{Excluded, Unbounded},
    sync::Arc,
};

use hs_core::{
    budget::Budget,
    hash::FixedHashMap,
    jobs::{Finished, JobHandle, JobId, JobPool, Lane, Outcome, Priority},
    pos::{ChunkPos, InSpace},
};
use hs_world::{chunk::Chunk, encode::Codec};

use crate::{copy, server::Settings, session::Session, transaction::World};

/// How many chunks can be in the making at the same time.
const IN_PROGRESS: usize = 256;
/// Chunks closer than this to a player are more urgent than others.
const CLOSE: i64 = 3;

type Generate = Arc<dyn Fn(InSpace<ChunkPos>) -> Option<Chunk> + Send + Sync>;

/// A finished chunk, `None` if there is nothing at this place, or what is wrong with it.
type Made = Result<Option<Chunk>, String>;

pub struct Loader {
    lane: Lane<Made>,
    generate: Generate,
    max_refined: usize,
    running: FixedHashMap<JobId, (InSpace<ChunkPos>, JobHandle)>,
    /// The places of the running jobs.
    requested: BTreeSet<InSpace<ChunkPos>>,
    /// Places where nothing can be loaded.
    hopeless: BTreeSet<InSpace<ChunkPos>>,
    /// All loaded chunks, and whether they have ever been changed.
    loaded: BTreeMap<InSpace<ChunkPos>, bool>,
    /// The loaded chunk that was looked at last to find those that nobody needs.
    last_checked: Option<InSpace<ChunkPos>>,
    /// Changed chunks that are not loaded, in the format of the network. Lives in memory until
    /// worlds can be saved.
    stored: FixedHashMap<InSpace<ChunkPos>, Arc<Vec<u8>>>,
}

impl Loader {
    /// Whatever is in the world already counts as changed.
    pub fn new(pool: &JobPool, generate: Generate, world: &World) -> Self {
        Self {
            lane: pool.lane(IN_PROGRESS),
            generate,
            max_refined: world.grid.max_refined(),
            running: FixedHashMap::default(),
            requested: BTreeSet::new(),
            hopeless: BTreeSet::new(),
            loaded: world.grid.positions().map(|at| (at, true)).collect(),
            last_checked: None,
            stored: FixedHashMap::default(),
        }
    }

    pub fn is_hopeless(&self, at: InSpace<ChunkPos>) -> bool {
        self.hopeless.contains(&at)
    }

    /// The chunk is no longer what the generator made, or never was.
    pub fn note_changed(&mut self, at: InSpace<ChunkPos>) {
        self.loaded.insert(at, true);
        self.hopeless.remove(&at);
        self.stored.remove(&at);
    }

    /// Someone removed the chunk, so its changes are gone as well.
    pub fn forget(&mut self, at: InSpace<ChunkPos>) {
        self.loaded.remove(&at);
        self.stored.remove(&at);
        // What is on its way still has them.
        if self.requested.remove(&at) {
            self.running.retain(|_, (place, job)| {
                if *place == at {
                    job.cancel();
                }
                *place != at
            });
        }
    }

    /// Does the work of one tick.
    pub fn step(
        &mut self,
        world: &mut World,
        sessions: &mut [Session],
        codec: &mut Codec,
        settings: &Settings,
        first: usize,
    ) {
        let views: Vec<_> = (sessions.iter())
            .filter_map(|session| session.copy.view().copied())
            .collect();
        let keep = i64::from(settings.keep_chunks);
        let is_needed = |at| (views.iter()).any(|view| copy::distance(view, at, keep).is_some());

        // Half of the time for each, so that neither has to wait for the other.
        let budget = || Budget::new(usize::MAX, settings.load_time / 2);
        self.collect(world, sessions, budget(), is_needed);
        for (at, job) in self.running.values() {
            if !is_needed(*at) {
                job.cancel();
            }
        }
        self.request(sessions, first);
        self.unload(world, sessions, codec, budget(), is_needed);
    }

    /// Puts finished chunks into the world.
    fn collect(
        &mut self,
        world: &mut World,
        sessions: &mut [Session],
        mut budget: Budget,
        is_needed: impl Fn(InSpace<ChunkPos>) -> bool,
    ) {
        while budget.take()
            && let Some(Finished { job, outcome }) = self.lane.try_next()
        {
            let Some((at, _)) = self.running.remove(&job) else {
                continue;
            };
            self.requested.remove(&at);
            let made = match outcome {
                Outcome::Done(made) => made,
                Outcome::Cancelled => continue,
                Outcome::Panicked(reason) => Err(reason),
            };
            // Someone else may have put a chunk there in the meantime.
            if world.grid.revision(at).is_some() {
                continue;
            }
            match made {
                Ok(Some(chunk)) if is_needed(at) => {
                    world.grid.insert(at, chunk);
                    let was_stored = self.stored.remove(&at).is_some();
                    self.loaded.insert(at, was_stored);
                    for session in &mut *sessions {
                        session.copy.note_loaded(at);
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => self.give_up(at, sessions),
                Err(reason) => {
                    tracing::error!(?at, reason, "a chunk cannot be loaded");
                    self.give_up(at, sessions);
                }
            }
        }
    }

    fn give_up(&mut self, at: InSpace<ChunkPos>, sessions: &mut [Session]) {
        self.hopeless.insert(at);
        for session in sessions {
            session.copy.note_hopeless(at);
        }
    }

    /// Starts to make more chunks. Players take turns, each with the nearest one that is missing.
    fn request(&mut self, sessions: &[Session], first: usize) {
        let count = sessions.len();
        let mut wishes: Vec<_> = (0..count)
            .map(|turn| sessions[(first + turn) % count].copy.absent())
            .collect();
        while !wishes.is_empty() {
            let mut full = false;
            wishes.retain_mut(|wishes| {
                let Some((distance, at)) = wishes.find(|(_, at)| !self.requested.contains(at))
                else {
                    return false;
                };
                full = full || !self.submit(at, distance);
                !full
            });
            if full {
                break;
            }
        }
    }

    /// Whether there was room for one more job.
    fn submit(&mut self, at: InSpace<ChunkPos>, distance: i64) -> bool {
        let priority = if distance <= CLOSE * CLOSE {
            Priority::Near
        } else {
            Priority::Far
        };
        let max_refined = self.max_refined;
        let result = if let Some(bytes) = self.stored.get(&at) {
            let bytes = bytes.clone();
            self.lane.submit(priority, move |_| {
                let chunk = Codec::new(max_refined).read_chunk(&bytes);
                chunk.map(Some).map_err(|error| error.to_string())
            })
        } else {
            let generate = self.generate.clone();
            self.lane.submit(priority, move |_| {
                let chunk = generate(at);
                let refined = (chunk.as_ref()).map_or(0, |chunk| chunk.refined().count());
                if refined > max_refined {
                    return Err(format!("{refined} refined voxels are too many"));
                }
                Ok(chunk)
            })
        };
        // If there is no room, the next tick tries again.
        let Ok(job) = result else {
            return false;
        };
        self.running.insert(job.id(), (at, job));
        self.requested.insert(at);
        true
    }

    /// Looks at some of the loaded chunks, and unloads those that nobody needs. A full round takes
    /// a few seconds at most.
    fn unload(
        &mut self,
        world: &mut World,
        sessions: &mut [Session],
        codec: &mut Codec,
        mut budget: Budget,
        is_needed: impl Fn(InSpace<ChunkPos>) -> bool,
    ) {
        let count = (self.loaded.len() / 64).max(256);
        let start = self.last_checked.map_or(Unbounded, Excluded);
        let part: Vec<_> = (self.loaded.range((start, Unbounded)))
            .take(count)
            .map(|(&at, &changed)| (at, changed))
            .collect();
        for &(at, changed) in &part {
            if !is_needed(at) {
                if !budget.take() {
                    return;
                }
                let Some(removed) = world.grid.remove(at) else {
                    continue;
                };
                if changed {
                    let bytes = codec.write_chunk(removed.chunk());
                    self.stored.insert(at, Arc::new(bytes));
                }
                self.loaded.remove(&at);
                for session in &mut *sessions {
                    session.copy.note_unloaded(at);
                }
            }
            self.last_checked = Some(at);
        }
        if part.len() < count {
            // The next tick starts from the beginning.
            self.last_checked = None;
        }
    }
}
