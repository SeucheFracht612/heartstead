//! Loads chunks where players are, and unloads them where nobody has been near for a while.

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
    ops::Bound::{Excluded, Unbounded},
    sync::Arc,
};

use hs_core::{
    budget::Budget,
    hash::FixedHashMap,
    jobs::{Finished, JobHandle, JobId, JobPool, Lane, Outcome, Priority},
    pos::{ChunkPos, InSpace},
};
use hs_mod::worldgen::{Failure, Missing, Pending};
use hs_world::{chunk::Chunk, encode::Codec, grid::Rules};

use crate::{copy, memory::ChunkState, server::Settings, session::Session, transaction::World};

/// How many chunks can be in the making at the same time.
const IN_PROGRESS: usize = 256;
/// How many of them can be new versions of chunks that are loaded. Clients get all that are
/// finished in the same tick at once.
const REMAKING: usize = 64;
/// How many chunks can wait for plans.
const WAITING: usize = 4_096;
/// Chunks closer than this to a player are more urgent than others.
const CLOSE: i64 = 3;
/// How many different reasons for missing chunks are written to the log.
const REASONS: usize = 100;

/// Makes a chunk that nobody has changed yet.
pub type Generate = Arc<dyn Fn(InSpace<ChunkPos>) -> Result<Chunk, Missing> + Send + Sync>;

/// How many chunks cannot be made, and why.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Unmade {
    pub count: usize,
    /// The reason for the last one, and where it was.
    pub last: Option<String>,
}

/// Where a loaded chunk comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Made,
    /// By a generator that is no longer used.
    MadeBefore,
    /// Players or mods have changed it, so it stays as it is.
    Changed,
}

pub struct Loader {
    lane: Lane<Result<Chunk, Missing>>,
    generate: Generate,
    rules: Rules,
    /// The jobs whose results are still wanted.
    running: FixedHashMap<JobId, InSpace<ChunkPos>>,
    /// The same by place.
    requested: BTreeMap<InSpace<ChunkPos>, JobHandle>,
    /// Places whose chunk needs a plan that somebody else is making.
    waiting: BTreeMap<InSpace<ChunkPos>, Pending>,
    /// Places whose chunk cannot be made.
    hopeless: BTreeSet<InSpace<ChunkPos>>,
    /// Why, for the last one.
    last_reason: Option<String>,
    /// What is in the log already.
    known_reasons: BTreeSet<Arc<str>>,
    loaded: BTreeMap<InSpace<ChunkPos>, Origin>,
    /// Chunks to make again, by the distance to the nearest player when that was decided. Some may
    /// have been unloaded or changed since.
    outdated: BTreeSet<(i64, InSpace<ChunkPos>)>,
    /// These are loaded in any case.
    kept: Arc<BTreeSet<InSpace<ChunkPos>>>,
    /// The loaded chunk that was looked at last to find those that nobody needs.
    last_checked: Option<InSpace<ChunkPos>>,
    /// Changed chunks that are not loaded. Lives in memory until worlds can be saved.
    stored: FixedHashMap<InSpace<ChunkPos>, Stored>,
}

struct Stored {
    /// In the format of the network.
    bytes: Arc<Vec<u8>>,
    state: Option<Arc<ChunkState>>,
}

impl Loader {
    /// Whatever is in the world already counts as changed.
    pub fn new(pool: &JobPool, generate: Generate, world: &World) -> Self {
        let loaded = world.grid.positions().map(|at| (at, Origin::Changed));
        Self {
            lane: pool.lane(IN_PROGRESS),
            generate,
            rules: world.grid.rules().clone(),
            running: FixedHashMap::default(),
            requested: BTreeMap::new(),
            waiting: BTreeMap::new(),
            hopeless: BTreeSet::new(),
            last_reason: None,
            known_reasons: BTreeSet::new(),
            loaded: loaded.collect(),
            outdated: BTreeSet::new(),
            kept: Arc::default(),
            last_checked: None,
            stored: FixedHashMap::default(),
        }
    }

    /// Chunks that are finished from now on are checked with these.
    pub fn set_rules(&mut self, rules: Rules) {
        self.rules = rules;
    }

    /// From now on, these are loaded even if nobody is there, instead of those before.
    pub fn keep(&mut self, chunks: BTreeSet<InSpace<ChunkPos>>) {
        self.kept = Arc::new(chunks);
    }

    /// Makes everything again that nobody has changed.
    pub fn generate_anew(&mut self, generate: Generate, sessions: &mut [Session]) {
        self.generate = generate;
        // Changed chunks among them are simply asked for again.
        self.running.clear();
        for job in mem::take(&mut self.requested).into_values() {
            job.cancel();
        }
        self.last_reason = None;
        self.known_reasons.clear();
        for at in mem::take(&mut self.hopeless) {
            note_absent(at, sessions);
        }
        for at in mem::take(&mut self.waiting).into_keys() {
            if !self.loaded.contains_key(&at) {
                note_absent(at, sessions);
            }
        }
        for origin in self.loaded.values_mut() {
            if *origin == Origin::Made {
                *origin = Origin::MadeBefore;
            }
        }
        let old = (self.loaded.iter()).filter(|(_, origin)| **origin == Origin::MadeBefore);
        self.outdated = old
            .map(|(&at, _)| (distance_to_nearest(at, sessions), at))
            .collect();
    }

    /// Whether it makes sense to ask for a chunk that is not loaded.
    pub fn can_load(&self, at: InSpace<ChunkPos>) -> bool {
        !self.hopeless.contains(&at) && !self.waiting.contains_key(&at)
    }

    pub fn unmade(&self) -> Unmade {
        Unmade {
            count: self.hopeless.len(),
            last: self.last_reason.clone(),
        }
    }

    /// The chunk is no longer what the generator made, or never was.
    pub fn note_changed(&mut self, at: InSpace<ChunkPos>) {
        self.loaded.insert(at, Origin::Changed);
        self.hopeless.remove(&at);
        self.waiting.remove(&at);
        self.stored.remove(&at);
        self.drop_job(at);
    }

    /// Someone removed the chunk, so its changes are gone as well.
    pub fn forget(&mut self, at: InSpace<ChunkPos>) {
        self.loaded.remove(&at);
        self.stored.remove(&at);
        // What is on its way still has them.
        self.drop_job(at);
    }

    /// Nobody wants what is being made for this place any more.
    fn drop_job(&mut self, at: InSpace<ChunkPos>) {
        if let Some(job) = self.requested.remove(&at) {
            self.running.remove(&job.id());
            job.cancel();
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
        let kept = self.kept.clone();
        let is_needed = |at| {
            kept.contains(&at)
                || (views.iter()).any(|view| copy::distance(view, at, keep).is_some())
        };

        // Half of the time for each, so that neither has to wait for the other.
        let budget = || Budget::new(usize::MAX, settings.load_time / 2);
        self.wake(sessions);
        self.collect(world, sessions, budget());
        for (at, job) in &self.requested {
            // Loaded ones disappear on their own, and until then, they still have to be replaced.
            if !is_needed(*at) && !self.loaded.contains_key(at) {
                job.cancel();
            }
        }
        self.request(sessions, first);
        self.unload(world, sessions, codec, budget(), is_needed);
    }

    /// Whatever has been waiting for a plan that is there now can be asked for again.
    fn wake(&mut self, sessions: &mut [Session]) {
        let ready = self.waiting.extract_if(.., |_, plan| plan.is_over());
        for (at, _) in ready {
            if self.loaded.contains_key(&at) {
                let distance = distance_to_nearest(at, sessions);
                self.outdated.insert((distance, at));
            } else {
                note_absent(at, sessions);
            }
        }
    }

    /// Puts finished chunks into the world. If nobody needs one any more, it is unloaded like all
    /// others.
    fn collect(&mut self, world: &mut World, sessions: &mut [Session], mut budget: Budget) {
        while budget.take()
            && let Some(Finished { job, outcome }) = self.lane.try_next()
        {
            let Some(at) = self.running.remove(&job) else {
                continue;
            };
            self.requested.remove(&at);
            let made = match outcome {
                Outcome::Done(made) => made,
                Outcome::Cancelled => continue,
                Outcome::Panicked(reason) => Err(Missing::Failed(failure(at, reason))),
            };
            let stored = self.stored.remove(&at);
            match made {
                Ok(chunk) => {
                    let origin = match stored {
                        Some(_) => Origin::Changed,
                        None => Origin::Made,
                    };
                    if let Some(state) = stored.and_then(|stored| stored.state) {
                        world.memory.put_chunk(at, state);
                    }
                    self.loaded.insert(at, origin);
                    // Clients do not need to hear of a new version that is the same.
                    if world.grid.chunk(at) != Some(&chunk) {
                        world.grid.insert(at, chunk);
                        for session in &mut *sessions {
                            session.copy.note_loaded(at);
                        }
                    }
                }
                Err(Missing::Failed(failure)) => {
                    assert!(
                        stored.is_none(),
                        "a changed chunk cannot be read: {failure}"
                    );
                    self.give_up(at, failure);
                    if self.loaded.remove(&at).is_some() {
                        world.grid.remove(at);
                        note_absent(at, sessions);
                    }
                    note_unavailable(at, sessions);
                }
                Err(Missing::Waits(plan)) => {
                    self.waiting.insert(at, plan);
                    note_unavailable(at, sessions);
                }
            }
        }
    }

    fn give_up(&mut self, at: InSpace<ChunkPos>, failure: Failure) {
        self.hopeless.insert(at);
        self.last_reason = Some(failure.to_string());
        let known = self.known_reasons.len();
        if known < REASONS && self.known_reasons.insert(failure.what.clone()) {
            tracing::error!("a chunk is missing: {failure}");
            if known + 1 == REASONS {
                tracing::error!("there may be more reasons for missing chunks");
            }
        }
    }

    /// Starts to make more chunks. What is missing comes first. Players take turns, each with the
    /// nearest one.
    fn request(&mut self, sessions: &[Session], first: usize) {
        let kept: Vec<_> = (self.kept.iter().copied())
            .filter(|at| {
                let is_there = self.loaded.contains_key(at) || self.requested.contains_key(at);
                !is_there && self.can_load(*at)
            })
            .collect();
        for at in kept {
            if !self.submit(at, Priority::Near) {
                return;
            }
        }
        let count = sessions.len();
        let mut wishes: Vec<_> = (0..count)
            .map(|turn| sessions[(first + turn) % count].copy.absent())
            .collect();
        while !wishes.is_empty() {
            let mut full = false;
            wishes.retain_mut(|wishes| {
                let Some((distance, at)) = wishes.find(|(_, at)| !self.requested.contains_key(at))
                else {
                    return false;
                };
                let priority = match distance <= CLOSE * CLOSE {
                    true => Priority::Near,
                    false => Priority::Far,
                };
                full = full || !self.submit(at, priority);
                !full
            });
            if full {
                return;
            }
        }
        self.remake();
    }

    /// Starts to make chunks again that are as an older generator made them.
    fn remake(&mut self) {
        if self.outdated.is_empty() {
            return;
        }
        let places = self.requested.keys();
        let mut count = places.filter(|at| self.loaded.contains_key(at)).count();
        while count < REMAKING
            && let Some((distance, at)) = self.outdated.pop_first()
        {
            if self.loaded.get(&at) != Some(&Origin::MadeBefore) {
                continue;
            }
            // Even the nearest one is less urgent than one that is missing.
            if !self.submit(at, Priority::Far) {
                self.outdated.insert((distance, at));
                return;
            }
            count += 1;
        }
    }

    /// Whether there was room for one more job.
    fn submit(&mut self, at: InSpace<ChunkPos>, priority: Priority) -> bool {
        if self.waiting.len() + self.requested.len() >= WAITING {
            return false;
        }
        let rules = self.rules.clone();
        let result = if let Some(stored) = self.stored.get(&at) {
            let bytes = stored.bytes.clone();
            self.lane.submit(priority, move |_| {
                let chunk = Codec::new(rules).read_chunk(&bytes);
                chunk.map_err(|error| Missing::Failed(failure(at, error.to_string())))
            })
        } else {
            let generate = self.generate.clone();
            self.lane.submit(priority, move |_| {
                let chunk = generate(at)?;
                let checked = rules.check(&chunk);
                checked.map_err(|error| Missing::Failed(failure(at, error.to_string())))?;
                Ok(chunk)
            })
        };
        // If there is no room, the next tick tries again.
        let Ok(job) = result else {
            return false;
        };
        self.running.insert(job.id(), at);
        self.requested.insert(at, job);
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
            .map(|(&at, &origin)| (at, origin))
            .collect();
        for &(at, origin) in &part {
            if !is_needed(at) {
                if !budget.take() {
                    return;
                }
                let Some(removed) = world.grid.remove(at) else {
                    continue;
                };
                let state = world.memory.take_chunk(at);
                if origin == Origin::Changed {
                    let bytes = Arc::new(codec.write_chunk(removed.chunk()));
                    self.stored.insert(at, Stored { bytes, state });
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

/// Whoever sees this place can ask for its chunk.
fn note_absent(at: InSpace<ChunkPos>, sessions: &mut [Session]) {
    for session in sessions {
        session.copy.note_unloaded(at);
    }
}

/// There is no use in asking for it now.
fn note_unavailable(at: InSpace<ChunkPos>, sessions: &mut [Session]) {
    for session in sessions {
        session.copy.note_unavailable(at);
    }
}

/// In chunks, squared.
fn distance_to_nearest(at: InSpace<ChunkPos>, sessions: &[Session]) -> i64 {
    let views = sessions.iter().filter_map(|session| session.copy.view());
    let near = views.filter(|view| view.center.space == at.space);
    let distances = near.map(|view| view.center.pos.distance_squared(at.pos));
    distances.min().unwrap_or(i64::MAX)
}

fn failure(at: InSpace<ChunkPos>, why: String) -> Failure {
    let InSpace { space, pos } = at;
    let corner = pos.origin();
    let [x, y, z] = [corner.x(), corner.y(), corner.z()];
    Failure {
        what: why.into(),
        place: format!("the chunk at {x}, {y}, {z} in space {}", space.0).into(),
    }
}
