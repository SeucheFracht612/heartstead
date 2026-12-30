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
use hs_mod::{
    Content,
    worldgen::{Failure, Missing, Pending},
};
use hs_persist::SaveError;
use hs_world::{chunk::Chunk, grid::Rules, material::MaterialId};

use crate::{
    copy,
    save::{self, Kept, Save, Source},
    server::Settings,
    session::Session,
    transaction::World,
};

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
    /// Players or mods have changed it, so it stays as it is. The same goes for everything that
    /// somebody has seen, if the world wants that.
    Changed,
}

/// Why there is no chunk.
enum Trouble {
    Missing(Missing),
    /// The save cannot be read.
    Save(SaveError),
}

/// Whether a chunk is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Loaded,
    NotYet,
    /// It cannot be made.
    Never,
}

pub struct Loader {
    lane: Lane<Result<(Origin, Kept), Trouble>>,
    generate: Generate,
    rules: Rules,
    /// Materials that are another one now, wherever a chunk comes from.
    replaced: Arc<BTreeMap<MaterialId, MaterialId>>,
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
    /// The same, but only in the next step.
    wanted: BTreeSet<InSpace<ChunkPos>>,
    /// The loaded chunk that was looked at last to find those that nobody needs.
    last_checked: Option<InSpace<ChunkPos>>,
}

impl Loader {
    /// Whatever is in the world already counts as changed.
    pub fn new(pool: &JobPool, generate: Generate, world: &World, save: &mut Save) -> Self {
        let loaded = world.grid.positions().map(|at| (at, Origin::Changed));
        let loaded: BTreeMap<_, _> = loaded.collect();
        loaded.keys().for_each(|&at| save.note_chunk(at));
        Self {
            lane: pool.lane(IN_PROGRESS),
            generate,
            rules: world.grid.rules().clone(),
            replaced: Arc::default(),
            running: FixedHashMap::default(),
            requested: BTreeMap::new(),
            waiting: BTreeMap::new(),
            hopeless: BTreeSet::new(),
            last_reason: None,
            known_reasons: BTreeSet::new(),
            loaded,
            outdated: BTreeSet::new(),
            kept: Arc::default(),
            wanted: BTreeSet::new(),
            last_checked: None,
        }
    }

    /// From now on, chunks have materials of this content.
    pub fn use_content(&mut self, content: &Content, rules: Rules) {
        self.rules = rules;
        self.replaced = content.replaced().clone();
    }

    /// From now on, these are loaded even if nobody is there, instead of those before.
    pub fn keep(&mut self, chunks: BTreeSet<InSpace<ChunkPos>>) {
        self.kept = Arc::new(chunks);
    }

    /// Whether this chunk is there. The next step tries to load it, and does not unload it.
    pub fn want(&mut self, at: InSpace<ChunkPos>) -> Presence {
        self.wanted.insert(at);
        if self.loaded.contains_key(&at) {
            Presence::Loaded
        } else if self.hopeless.contains(&at) {
            Presence::Never
        } else {
            Presence::NotYet
        }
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
    pub fn note_changed(&mut self, at: InSpace<ChunkPos>, save: &mut Save) {
        self.loaded.insert(at, Origin::Changed);
        self.hopeless.remove(&at);
        self.waiting.remove(&at);
        save.note_chunk(at);
        self.drop_job(at);
    }

    /// Someone removed the chunk, so its changes are gone as well.
    pub fn forget(&mut self, at: InSpace<ChunkPos>, save: &mut Save) {
        self.loaded.remove(&at);
        save.forget_chunk(at);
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

    /// Does the work of one tick. Fails if the save cannot be read.
    pub fn step(
        &mut self,
        world: &mut World,
        sessions: &mut [Session],
        save: &mut Save,
        settings: &Settings,
        first: usize,
    ) -> Result<(), SaveError> {
        let views: Vec<_> = (sessions.iter())
            .filter_map(|session| session.copy.view().copied())
            .collect();
        let keep = i64::from(settings.keep_chunks);
        let kept = self.kept.clone();
        let wanted = mem::take(&mut self.wanted);
        let is_needed = |at| {
            kept.contains(&at)
                || wanted.contains(&at)
                || (views.iter()).any(|view| copy::distance(view, at, keep).is_some())
        };

        // Half of the time for each, so that neither has to wait for the other.
        let budget = || Budget::new(usize::MAX, settings.load_time / 2);
        self.wake(sessions);
        self.collect(world, sessions, save, budget())?;
        for (at, job) in &self.requested {
            // Loaded ones disappear on their own, and until then, they still have to be replaced.
            if !is_needed(*at) && !self.loaded.contains_key(at) {
                job.cancel();
            }
        }
        self.request(sessions, save, kept.union(&wanted).copied(), first);
        self.unload(world, sessions, save, budget(), is_needed);
        Ok(())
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
    fn collect(
        &mut self,
        world: &mut World,
        sessions: &mut [Session],
        save: &mut Save,
        mut budget: Budget,
    ) -> Result<(), SaveError> {
        let keeps_all = save.about().is_some_and(|about| about.save_all);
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
                Outcome::Panicked(reason) => {
                    Err(Trouble::Missing(Missing::Failed(failure(at, reason))))
                }
            };
            match made {
                Ok((origin, Kept { chunk, state })) => {
                    if let Some(state) = state {
                        world.memory.put_chunk(at, state);
                    }
                    self.loaded.insert(at, origin);
                    match origin {
                        Origin::Changed => save.note_loaded(at),
                        _ if keeps_all => self.note_changed(at, save),
                        _ => {}
                    }
                    // Clients do not need to hear of a new version that is the same.
                    if world.grid.chunk(at) != Some(&chunk) {
                        world.grid.insert(at, chunk);
                        for session in &mut *sessions {
                            session.copy.note_loaded(at);
                        }
                    }
                }
                Err(Trouble::Save(error)) => return Err(error),
                Err(Trouble::Missing(Missing::Failed(failure))) => {
                    self.give_up(at, failure);
                    if self.loaded.remove(&at).is_some() {
                        world.grid.remove(at);
                        note_absent(at, sessions);
                    }
                    note_unavailable(at, sessions);
                }
                Err(Trouble::Missing(Missing::Waits(plan))) => {
                    self.waiting.insert(at, plan);
                    note_unavailable(at, sessions);
                }
            }
        }
        Ok(())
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

    /// Starts to load more chunks. What is missing comes first, and what is needed in any case
    /// before that. Players take turns, each with the nearest one.
    fn request(
        &mut self,
        sessions: &[Session],
        save: &Save,
        needed: impl Iterator<Item = InSpace<ChunkPos>>,
        first: usize,
    ) {
        let needed: Vec<_> = needed
            .filter(|at| {
                let is_there = self.loaded.contains_key(at) || self.requested.contains_key(at);
                !is_there && self.can_load(*at)
            })
            .collect();
        for at in needed {
            if !self.submit(at, save, Priority::Near) {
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
                full = full || !self.submit(at, save, priority);
                !full
            });
            if full {
                return;
            }
        }
        self.remake(save);
    }

    /// Starts to make chunks again that are as an older generator made them.
    fn remake(&mut self, save: &Save) {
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
            if !self.submit(at, save, Priority::Far) {
                self.outdated.insert((distance, at));
                return;
            }
            count += 1;
        }
    }

    /// Whether there was room for one more job.
    fn submit(&mut self, at: InSpace<ChunkPos>, save: &Save, priority: Priority) -> bool {
        if self.waiting.len() + self.requested.len() >= WAITING {
            return false;
        }
        let rules = self.rules.clone();
        let replaced = self.replaced.clone();
        let generate = self.generate.clone();
        let source = save.find(at);
        let result = self.lane.submit(priority, move |_| {
            let saved = match source {
                Source::Kept(chunk) => Some(chunk),
                Source::Reader(reader) => {
                    let chunk = save::read_chunk(&reader, at, rules.clone(), &replaced);
                    chunk.map_err(Trouble::Save)?
                }
                Source::Nowhere => None,
            };
            if let Some(chunk) = saved {
                return Ok((Origin::Changed, chunk));
            }
            let mut chunk = generate(at).map_err(Trouble::Missing)?;
            chunk.replace_materials(&replaced);
            rules.check(&chunk).map_err(|error| {
                Trouble::Missing(Missing::Failed(failure(at, error.to_string())))
            })?;
            Ok((Origin::Made, Kept { chunk, state: None }))
        });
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
        save: &mut Save,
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
                    let chunk = removed.chunk().clone();
                    save.unload(at, Kept { chunk, state });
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
