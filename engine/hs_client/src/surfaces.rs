//! Keeps the surfaces on the screen up to date, without ever showing a gap.
//!
//! What is on the screen always shows the loaded chunks at one single moment. All chunks that a
//! change affects are redone together, in a round: their new surfaces are made from the same
//! moment, and appear in the same frame. Whatever changes in the meantime is part of the next
//! round.
//!
//! A chunk that is new, or needs another detail, can appear on its own, as long as nothing has
//! changed since that moment that has to do with it. Otherwise it joins a round.

use std::{
    cell::RefCell,
    collections::BTreeSet,
    mem,
    sync::Arc,
    time::{Duration, Instant},
};

use hs_core::{
    budget::Budget,
    hash::FixedHashMap,
    jobs::{Finished, JobHandle, JobId, JobPool, Lane, Outcome, Priority},
    pos::{ChunkPos, Face, InSpace, VoxelPos},
};
use hs_render::{
    Around, Detail, Mesh, MeshAt, MeshChanges, MeshId, Mesher, Refused, RenderError, Renderer,
};
use hs_world::grid::{ChunkChange, Grid, LocalBox};

use crate::Applied;

/// How many meshes can be in the making or wait for their upload, for rounds and for single chunks
/// each. A mesh can take 8 MiB.
const IN_PROGRESS: usize = 64;
/// How long one update may look for chunks to start with.
const START_TIME: Duration = Duration::from_millis(1);
/// Chunks closer than this to the camera are more urgent than others.
const CLOSE: i64 = 3;

type At = InSpace<ChunkPos>;

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// Bytes of graphics memory for all surfaces. If that is not enough, the farthest chunks are
    /// left out.
    pub memory: usize,
    /// Bytes to upload per frame. A single larger surface is allowed.
    pub upload: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            memory: 512 << 20,
            upload: 4 << 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Chunks that are loaded.
    pub chunks: usize,
    /// Chunks whose surface is not up to date yet.
    pub waiting: usize,
    /// Chunks that are not shown because there is no graphics memory left.
    pub left_out: usize,
    /// Graphics memory in use.
    pub bytes: usize,
    pub rounds: u64,
    /// From the first change that the last round shows until it was shown.
    pub last_round: Duration,
}

/// The surfaces of all loaded chunks.
pub struct Surfaces {
    settings: Settings,
    lane: Lane<Arc<Mesh>>,
    jobs: FixedHashMap<JobId, At>,
    chunks: FixedHashMap<At, State>,
    /// Chunks that have entered or left since the last update.
    moved: Vec<At>,
    /// Voxels that have changed since the last update.
    changed: Vec<(At, LocalBox)>,
    /// When the first change arrived that no round contains yet.
    changed_since: Option<Instant>,
    /// Chunks on the screen, or on their way, that belong to the next round.
    marked: BTreeSet<At>,
    round: Option<Round>,
    /// Chunks on their way that do not belong to a round.
    single: BTreeSet<At>,
    /// The chunk that the camera is in.
    center: Option<At>,
    /// Chunks that should be started on their own, by their distance.
    wanted: BTreeSet<(i64, At)>,
    full: Option<Full>,
    used: usize,
    /// Not shown any more, but the renderer still has them.
    unneeded: Vec<MeshId>,
    next_mesh: u64,
    shown: Vec<MeshAt>,
    /// Whether `shown` is out of date.
    stale: bool,
    redone: Vec<At>,
    rounds: u64,
    last_round: Duration,
}

/// There was no room for a mesh.
///
/// Until the camera moves or the world gives back a lot of memory, `distance` only ever gets
/// smaller. So no chunk is tried twice, and this comes to an end.
struct Full {
    /// Chunks that are at least this far away are left out.
    distance: i64,
    /// The most memory that was in use since the last chunk had to make room.
    used: usize,
}

/// What is known about a loaded chunk.
#[derive(Default)]
struct State {
    /// How many neighbours are loaded, or lie beyond the edge of the world.
    neighbours: u8,
    shown: Option<Surface>,
    making: Option<Making>,
}

struct Surface {
    /// What it was made from. If a neighbour is unloaded, this is the last that is known of it.
    around: Arc<Around>,
    detail: Detail,
    mesh: Option<Uploaded>,
}

/// A mesh that the renderer has.
#[derive(Clone, Copy)]
struct Uploaded {
    id: MeshId,
    bytes: usize,
}

/// The next surface of a chunk.
struct Making {
    around: Arc<Around>,
    detail: Detail,
    progress: Progress,
}

enum Progress {
    Waiting,
    Running(JobHandle),
    Made(Arc<Mesh>),
    /// `None` if there is nothing to see. Only for rounds, as others appear at once.
    Ready(Option<Uploaded>),
    /// There is no room for it.
    LeftOut,
}

/// Surfaces that have to appear together.
struct Round {
    since: Instant,
    members: BTreeSet<At>,
    /// Members that have not been started yet. The nearest one is last.
    waiting: Vec<At>,
    /// Members that are in the making or wait for their upload.
    busy: BTreeSet<At>,
}

impl State {
    /// What the newest surface is made from, even if it is not on the screen yet.
    fn around(&self) -> Option<&Arc<Around>> {
        let making = self.making.as_ref().map(|making| &making.around);
        making.or(self.shown.as_ref().map(|shown| &shown.around))
    }
}

impl Surfaces {
    pub fn new(pool: &JobPool, settings: Settings) -> Self {
        Self {
            settings,
            lane: pool.lane(4 * IN_PROGRESS),
            jobs: FixedHashMap::default(),
            chunks: FixedHashMap::default(),
            moved: vec![],
            changed: vec![],
            changed_since: None,
            marked: BTreeSet::new(),
            round: None,
            single: BTreeSet::new(),
            center: None,
            wanted: BTreeSet::new(),
            full: None,
            used: 0,
            unneeded: vec![],
            next_mesh: 0,
            shown: vec![],
            stale: false,
            redone: vec![],
            rounds: 0,
            last_round: Duration::ZERO,
        }
    }

    /// Has to be told about everything that happens to the grid, here or with
    /// [`Self::note_changes`].
    pub fn note(&mut self, applied: &Applied) {
        self.moved.extend(&applied.left);
        self.moved.extend(&applied.entered);
        self.note_changes(&applied.changes);
    }

    pub fn note_changes(&mut self, changes: &[ChunkChange]) {
        for change in changes {
            if let Some(solids) = change.solids {
                self.changed.push((change.at, solids));
                self.changed_since.get_or_insert_with(Instant::now);
            }
        }
    }

    /// Does the work of one frame. Afterwards, [`Self::shown`] is what that frame should show.
    ///
    /// If this fails, the renderer cannot go on.
    pub fn update(
        &mut self,
        grid: &Grid,
        camera: InSpace<VoxelPos>,
        renderer: &mut dyn Renderer,
    ) -> Result<(), RenderError> {
        self.redone.clear();
        self.follow(InSpace {
            space: camera.space,
            pos: camera.pos.chunk(),
        });
        self.take_notes(grid);
        self.collect();
        self.start_round(grid);
        self.continue_round();
        self.start_single(grid);
        self.upload(renderer)?;
        self.finish_round();
        self.clean_up(renderer)?;
        // Once the world needs a lot less memory, the next update can use what is free.
        if (self.full.as_ref()).is_some_and(|full| self.used < full.used / 8 * 7) {
            self.full = None;
        }
        if mem::take(&mut self.stale) {
            let space = camera.space;
            self.shown.clear();
            for (at, state) in &self.chunks {
                let mesh = state.shown.as_ref().and_then(|shown| shown.mesh);
                if let Some(Uploaded { id, .. }) = mesh.filter(|_| at.space == space) {
                    let chunk = at.pos;
                    self.shown.push(MeshAt { mesh: id, chunk });
                }
            }
        }
        Ok(())
    }

    /// What to draw in the camera's space. Chunks without anything to see are not listed.
    pub fn shown(&self) -> &[MeshAt] {
        &self.shown
    }

    /// Whether the chunk is on the screen, even if there is nothing to see of it.
    pub fn is_shown(&self, at: InSpace<ChunkPos>) -> bool {
        (self.chunks.get(&at)).is_some_and(|state| state.shown.is_some())
    }

    /// Chunks that got a new surface with the last update.
    pub fn redone(&self) -> &[InSpace<ChunkPos>] {
        &self.redone
    }

    /// Whether everything that can be shown is shown.
    pub fn is_quiet(&self) -> bool {
        self.moved.is_empty() && self.changed.is_empty() && self.stats().waiting == 0
    }

    pub fn stats(&self) -> Stats {
        let left_out = (self.full.as_ref()).map_or(0, |full| {
            (self.wanted.iter().rev())
                .take_while(|(distance, _)| *distance >= full.distance)
                .count()
        });
        let round = (self.round.as_ref()).map_or(0, |round| round.members.len());
        Stats {
            chunks: self.chunks.len(),
            waiting: self.wanted.len() - left_out + self.single.len() + self.marked.len() + round,
            left_out,
            bytes: self.used,
            rounds: self.rounds,
            last_round: self.last_round,
        }
    }

    /// Moves the center, which changes all distances.
    fn follow(&mut self, center: At) {
        if self.center == Some(center) {
            return;
        }
        self.stale |= self.center.is_none_or(|old| old.space != center.space);
        self.center = Some(center);
        let chunks = self.chunks.iter();
        self.wanted = chunks
            .filter(|(at, state)| is_wanted(center, **at, state))
            .map(|(at, _)| (distance(center, *at), *at))
            .collect();
        // Now others may be the farthest ones.
        if self.full.is_some() {
            let farthest = self.farthest().map(|(distance, _)| distance);
            if let (Some(full), Some(distance)) = (&mut self.full, farthest) {
                full.distance = distance;
            }
        }
    }

    /// Keeps `wanted` up to date after a change to one chunk.
    fn reconsider(&mut self, at: At) {
        let Some(center) = self.center else {
            return;
        };
        let state = self.chunks.get(&at);
        let entry = (distance(center, at), at);
        if state.is_some_and(|state| is_wanted(center, at, state)) {
            self.wanted.insert(entry);
        } else {
            self.wanted.remove(&entry);
        }
    }

    fn take_notes(&mut self, grid: &Grid) {
        let mut moved = mem::take(&mut self.moved);
        moved.sort_unstable();
        moved.dedup();
        for at in moved {
            match (self.chunks.contains_key(&at), grid.chunk(at)) {
                (true, None) => self.leave(at),
                (false, Some(_)) => {
                    self.enter(at);
                    self.compare(grid, at);
                }
                // It was replaced.
                (true, Some(_)) => self.compare(grid, at),
                (false, None) => {}
            }
        }
        for (at, LocalBox { min, max }) in mem::take(&mut self.changed) {
            self.mark(at);
            let touched = [
                min.x() == 0,
                max.x() == 31,
                min.y() == 0,
                max.y() == 31,
                min.z() == 0,
                max.z() == 31,
            ];
            for (face, touched) in Face::ALL.into_iter().zip(touched) {
                if touched && let Some(next) = next_to(at, face) {
                    self.mark(next);
                }
            }
        }
    }

    fn enter(&mut self, at: At) {
        let mut state = State::default();
        for face in Face::ALL {
            let next = next_to(at, face);
            if next.is_none_or(|next| self.chunks.contains_key(&next)) {
                state.neighbours += 1;
            }
            if let Some(next) = next
                && let Some(neighbour) = self.chunks.get_mut(&next)
            {
                neighbour.neighbours += 1;
                self.reconsider(next);
            }
        }
        self.chunks.insert(at, state);
        self.reconsider(at);
    }

    fn leave(&mut self, at: At) {
        self.stop(at);
        self.hide(at);
        self.marked.remove(&at);
        self.chunks.remove(&at);
        self.reconsider(at);
        if let Some(round) = &mut self.round {
            round.members.remove(&at);
        }
        for next in Face::ALL.into_iter().filter_map(|face| next_to(at, face)) {
            if let Some(neighbour) = self.chunks.get_mut(&next) {
                neighbour.neighbours -= 1;
                self.reconsider(next);
            }
        }
    }

    /// Marks the chunk and its neighbours if they were made from something else than what is there
    /// now.
    fn compare(&mut self, grid: &Grid, at: At) {
        let Some(chunk) = grid.chunk(at) else {
            return;
        };
        let around = |at| self.chunks.get(&at).and_then(State::around);
        let mut outdated = vec![];
        if around(at).is_some_and(|around| !around.chunk().same_solids(chunk)) {
            outdated.push(at);
        }
        for (index, face) in Face::ALL.into_iter().enumerate() {
            let opposite = Face::ALL[index ^ 1];
            if let Some(next) = next_to(at, face)
                && let Some(around) = around(next)
                && (around.neighbour(opposite)).is_none_or(|old| !old.same_solids(chunk))
            {
                outdated.push(next);
            }
        }
        for at in outdated {
            self.mark(at);
        }
    }

    /// The chunk has to be part of the next round, unless it will be made from scratch anyway.
    fn mark(&mut self, at: At) {
        if self
            .chunks
            .get(&at)
            .is_some_and(|state| state.around().is_some())
        {
            self.marked.insert(at);
        }
    }

    /// Takes in what the threads have finished.
    fn collect(&mut self) {
        while let Some(Finished { job, outcome }) = self.lane.try_next() {
            let Some(at) = self.jobs.remove(&job) else {
                continue;
            };
            let making = self
                .chunks
                .get_mut(&at)
                .and_then(|state| state.making.as_mut());
            let making = making.expect("the jobs of chunks that left are forgotten");
            making.progress = match outcome {
                Outcome::Done(mesh) => Progress::Made(mesh),
                Outcome::Panicked(reason) => {
                    tracing::error!(%at, reason, "a chunk has no surface");
                    Progress::LeftOut
                }
                Outcome::Cancelled => Progress::LeftOut,
            };
        }
    }

    /// Gives up the next surface of a chunk.
    fn stop(&mut self, at: At) {
        let making = self
            .chunks
            .get_mut(&at)
            .and_then(|state| state.making.take());
        match making.map(|making| making.progress) {
            Some(Progress::Running(job)) => {
                self.jobs.remove(&job.id());
                job.cancel();
            }
            Some(Progress::Ready(Some(mesh))) => self.forget(mesh),
            _ => {}
        }
        self.single.remove(&at);
        if let Some(round) = &mut self.round {
            round.busy.remove(&at);
        }
    }

    /// Takes a chunk off the screen. If nothing takes its place, it will be made from scratch.
    fn hide(&mut self, at: At) {
        let shown = self
            .chunks
            .get_mut(&at)
            .and_then(|state| state.shown.take());
        if let Some(mesh) = shown.and_then(|shown| shown.mesh) {
            self.forget(mesh);
            self.stale = true;
        }
    }

    fn forget(&mut self, mesh: Uploaded) {
        self.unneeded.push(mesh.id);
        self.used -= mesh.bytes;
    }

    /// What the next surface of a chunk has to be made from.
    fn next(&self, grid: &Grid, at: At) -> Option<Making> {
        let state = self.chunks.get(&at)?;
        let around = match state.around() {
            Some(old) => old.again(grid, at)?,
            None => Around::of(grid, at)?,
        };
        let shown = state.shown.as_ref().map(|shown| shown.detail);
        Some(Making {
            progress: match around.is_hidden() {
                true => Progress::Ready(None),
                false => Progress::Waiting,
            },
            detail: next_detail(self.center?, at, shown),
            around: Arc::new(around),
        })
    }

    fn start_round(&mut self, grid: &Grid) {
        if self.round.is_some() || self.marked.is_empty() {
            return;
        }
        let Some(center) = self.center else {
            return;
        };
        let mut members = mem::take(&mut self.marked);
        // Some may have lost their surface in the meantime, so they will be made from scratch.
        members.retain(|at| self.chunks[at].around().is_some());
        if members.is_empty() {
            return;
        }
        // New chunks next to them would not fit to what is on the screen, so they come along.
        let new: Vec<_> = (members.iter())
            .flat_map(|at| Face::ALL.map(|face| next_to(*at, face)))
            .flatten()
            .filter(|at| {
                let is_new = (self.chunks.get(at)).is_some_and(|state| state.shown.is_none());
                is_new && self.is_next((distance(center, *at), *at))
            })
            .collect();
        members.extend(new);
        let mut waiting = vec![];
        for at in &members {
            let next = self.next(grid, *at);
            let next = next.expect("whatever is on the screen is loaded");
            self.stop(*at);
            if matches!(next.progress, Progress::Waiting) {
                waiting.push(*at);
            }
            let state = self.chunks.get_mut(at).expect("it is loaded");
            state.making = Some(next);
            self.reconsider(*at);
        }
        waiting.sort_unstable_by_key(|at| (-distance(center, *at), *at));
        self.round = Some(Round {
            since: self.changed_since.take().unwrap_or_else(Instant::now),
            members,
            waiting,
            busy: BTreeSet::new(),
        });
    }

    fn continue_round(&mut self) {
        while let Some(round) = &mut self.round
            && round.busy.len() < IN_PROGRESS
            && let Some(at) = round.waiting.pop()
        {
            // It may have left in the meantime.
            if !round.members.contains(&at) {
                continue;
            }
            if !self.submit(at, Priority::Urgent) {
                self.round.as_mut().expect("it is running").waiting.push(at);
                break;
            }
            self.round.as_mut().expect("it is running").busy.insert(at);
        }
    }

    /// Whether the pool had room for it.
    fn submit(&mut self, at: At, priority: Priority) -> bool {
        thread_local! {
            static MESHER: RefCell<Mesher> = RefCell::new(Mesher::new());
        }
        let making = self
            .chunks
            .get_mut(&at)
            .and_then(|state| state.making.as_mut());
        let making = making.expect("it is about to be made");
        let (around, detail) = (making.around.clone(), making.detail);
        let job = self.lane.submit(priority, move |_| {
            MESHER.with_borrow_mut(|mesher| Arc::new(mesher.mesh(&around, detail)))
        });
        let Ok(job) = job else {
            return false;
        };
        self.jobs.insert(job.id(), at);
        making.progress = Progress::Running(job);
        true
    }

    /// Whether this one should be started on its own, and there may be room for it.
    fn is_next(&self, wanted: (i64, At)) -> bool {
        let has_room = (self.full.as_ref()).is_none_or(|full| wanted.0 < full.distance);
        has_room && self.wanted.contains(&wanted)
    }

    /// Whether the chunk would not fit to what is on the screen before the next round is over.
    fn is_blocked(&self, at: At) -> bool {
        let in_round = |at: &At| {
            let round = self.round.as_ref();
            self.marked.contains(at) || round.is_some_and(|round| round.members.contains(at))
        };
        let mut next = Face::ALL.into_iter().filter_map(|face| next_to(at, face));
        in_round(&at) || !self.is_shown(at) && next.any(|next| in_round(&next))
    }

    /// Starts the nearest chunks that are new, or need another detail.
    fn start_single(&mut self, grid: &Grid) {
        let mut budget = Budget::new(usize::MAX, START_TIME);
        let mut room = IN_PROGRESS.saturating_sub(self.single.len());
        let mut start = vec![];
        for &(distance, at) in &self.wanted {
            if room == 0 || !self.is_next((distance, at)) || !budget.take() {
                break;
            }
            if self.is_blocked(at) {
                continue;
            }
            if let Some(next) = self.next(grid, at) {
                room -= usize::from(matches!(next.progress, Progress::Waiting));
                start.push((distance, at, next));
            }
        }
        for (distance, at, next) in start {
            let hidden = matches!(next.progress, Progress::Ready(_));
            let state = self.chunks.get_mut(&at).expect("it is loaded");
            state.making = Some(next);
            if hidden {
                self.show(at);
                continue;
            }
            let priority = match distance <= CLOSE * CLOSE {
                true => Priority::Near,
                false => Priority::Far,
            };
            if !self.submit(at, priority) {
                self.stop(at);
                break;
            }
            self.single.insert(at);
            self.reconsider(at);
        }
    }

    /// Puts the next surface of a chunk on the screen.
    fn show(&mut self, at: At) {
        let making = self
            .chunks
            .get_mut(&at)
            .and_then(|state| state.making.take());
        self.single.remove(&at);
        let Some(Making {
            around,
            detail,
            progress,
        }) = making
        else {
            return;
        };
        // Even if there is no room for the new one, because the old one would not fit to the others
        // in the round.
        self.hide(at);
        if let Progress::Ready(mesh) = progress {
            let state = self.chunks.get_mut(&at).expect("it is loaded");
            state.shown = Some(Surface {
                around,
                detail,
                mesh,
            });
            self.stale |= mesh.is_some();
            self.redone.push(at);
        }
        self.reconsider(at);
    }

    /// Uploads what is finished, rounds first, and then the nearest chunks.
    fn upload(&mut self, renderer: &mut dyn Renderer) -> Result<(), RenderError> {
        let Some(center) = self.center else {
            return Ok(());
        };
        let round = self.round.iter().flat_map(|round| &round.busy);
        let round = round.map(|at| (false, distance(center, *at), *at));
        let single = self.single.iter();
        let single = single.map(|at| (true, distance(center, *at), *at));
        let mut finished: Vec<_> = round
            .chain(single)
            .filter(|(.., at)| {
                let making = self.chunks[at].making.as_ref();
                making.is_some_and(|making| !matches!(making.progress, Progress::Running(_)))
            })
            .collect();
        finished.sort_unstable();

        let mut add: Vec<(At, MeshId, Arc<Mesh>)> = vec![];
        let mut bytes = 0;
        for (_, distance, at) in finished {
            let making = self.chunks[&at].making.as_ref().expect("it is finished");
            let Progress::Made(mesh) = &making.progress else {
                // The thread that made it had an accident.
                self.place(at, Progress::Ready(None));
                continue;
            };
            let mesh = mesh.clone();
            if mesh.quads().is_empty() {
                self.place(at, Progress::Ready(None));
                continue;
            }
            if bytes > 0 && bytes + mesh.bytes() > self.settings.upload {
                break;
            }
            let mut fits = true;
            while fits && self.used + bytes + mesh.bytes() > self.settings.memory {
                fits = self.make_room(distance);
            }
            if fits {
                bytes += mesh.bytes();
                add.push((at, MeshId(self.next_mesh), mesh));
                self.next_mesh += 1;
            } else {
                self.leave_out(at);
            }
        }

        self.clean_up(renderer)?;
        while !add.is_empty() {
            let changes = MeshChanges {
                add: add
                    .iter()
                    .map(|(_, id, mesh)| (*id, mesh.clone()))
                    .collect(),
                remove: vec![],
            };
            match renderer.change_meshes(&changes) {
                Ok(()) => break,
                Err(RenderError::Refused(Refused::NoRoom(refused))) => {
                    let index = add.iter().position(|(_, id, _)| *id == refused);
                    let index = index.expect("only new ones need room");
                    let at = add[index].0;
                    if self.make_room(distance(center, at)) {
                        self.clean_up(renderer)?;
                    } else {
                        add.remove(index);
                        self.leave_out(at);
                    }
                }
                Err(error) => return Err(error),
            }
        }
        for (at, id, mesh) in add {
            let bytes = mesh.bytes();
            self.used += bytes;
            if let Some(full) = &mut self.full {
                full.used = full.used.max(self.used);
            }
            self.place(at, Progress::Ready(Some(Uploaded { id, bytes })));
        }
        Ok(())
    }

    /// Shows a chunk whose surface is ready, or lets it wait for the rest of its round.
    fn place(&mut self, at: At, progress: Progress) {
        let making = self
            .chunks
            .get_mut(&at)
            .and_then(|state| state.making.as_mut());
        making.expect("it is finished").progress = progress;
        if !(self.round.as_mut()).is_some_and(|round| round.busy.remove(&at)) {
            self.show(at);
        }
    }

    /// There is no room for the next surface of this chunk.
    fn leave_out(&mut self, at: At) {
        if self.single.contains(&at) {
            // Nothing around it has changed, so what is on the screen can stay.
            self.stop(at);
            self.reconsider(at);
        } else {
            self.place(at, Progress::LeftOut);
        }
    }

    /// The farthest chunk that could be taken off the screen, and how far away it is.
    fn farthest(&self) -> Option<(i64, At)> {
        let center = self.center?;
        let is_visible = |state: &State| {
            let shown = state.shown.as_ref();
            shown.is_some_and(|shown| shown.mesh.is_some())
        };
        (self.chunks.iter())
            .filter(|(_, state)| is_visible(state))
            .map(|(at, _)| (distance(center, *at), *at))
            .max()
    }

    /// Takes the farthest chunk off the screen, if it is further away than this.
    fn make_room(&mut self, distance: i64) -> bool {
        let farthest = self.farthest().filter(|(farthest, _)| *farthest > distance);
        let limit = farthest.map_or(distance, |(farthest, _)| farthest);
        if let Some((_, at)) = farthest {
            // Its next surface may already be among those that are about to be sent. It goes on, and
            // is left out later if there is no room for it, either.
            self.hide(at);
            self.reconsider(at);
        }
        // Chunks that were started before may fail later, although they are farther away.
        let old = self.full.as_ref().map_or(i64::MAX, |full| full.distance);
        self.full = Some(Full {
            distance: limit.min(old),
            used: self.used,
        });
        farthest.is_some()
    }

    /// Shows all surfaces of the round at once, if they are ready.
    fn finish_round(&mut self) {
        let finished = |round: &mut Round| round.waiting.is_empty() && round.busy.is_empty();
        if let Some(round) = self.round.take_if(finished) {
            for at in round.members {
                self.show(at);
            }
            self.rounds += 1;
            self.last_round = round.since.elapsed();
        }
    }

    fn clean_up(&mut self, renderer: &mut dyn Renderer) -> Result<(), RenderError> {
        if self.unneeded.is_empty() {
            return Ok(());
        }
        renderer.change_meshes(&MeshChanges {
            add: vec![],
            remove: mem::take(&mut self.unneeded),
        })
    }
}

fn next_to(at: At, face: Face) -> Option<At> {
    let [x, y, z] = face.normal();
    let pos = at.pos.offset(x, y, z)?;
    Some(InSpace { pos, ..at })
}

/// In chunks, squared. Other spaces are infinitely far away.
fn distance(center: At, at: At) -> i64 {
    match at.space == center.space {
        true => at.pos.distance_squared(center.pos),
        false => i64::MAX,
    }
}

/// Whether the chunk should be started on its own.
fn is_wanted(center: At, at: At, state: &State) -> bool {
    if at.space != center.space || state.making.is_some() {
        return false;
    }
    match &state.shown {
        None => state.neighbours == 6,
        Some(shown) => {
            // Detail only matters for refined voxels.
            let refined = shown.around.chunk().refined().next().is_some();
            refined && next_detail(center, at, Some(shown.detail)) != shown.detail
        }
    }
}

/// The detail for a chunk: full if it could be closer to the camera than 64 metres, and half as
/// much with each doubling of the distance.
///
/// What is on the screen may stay a bit finer than that. Otherwise, a camera that moves back and
/// forth between two chunks would change it each time.
fn next_detail(center: At, at: At, shown: Option<Detail>) -> Detail {
    let needed = detail_at(center, at, 1);
    let finest = detail_at(center, at, 2);
    match shown {
        Some(shown) if (finest..=needed).contains(&shown) => shown,
        _ => needed,
    }
}

/// `closer` is how many chunks of the distance along each axis do not count.
fn detail_at(center: At, at: At, closer: i64) -> Detail {
    let gap = |a: i64, b: i64| ((a - b).abs() - closer).max(0);
    let (a, b) = (center.pos, at.pos);
    let gaps = [gap(a.x(), b.x()), gap(a.y(), b.y()), gap(a.z(), b.z())];
    let distance = gaps.iter().map(|gap| gap * gap).sum::<i64>();
    let mut detail = Detail::FULL;
    let mut limit = 2 * 2;
    while distance >= limit
        && let Some(coarser) = detail.coarser()
    {
        detail = coarser;
        limit *= 4;
    }
    detail
}
