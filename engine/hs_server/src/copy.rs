//! What a client has, and what it needs to be told.

use std::{collections::BTreeSet, mem};

use hs_core::{
    budget::Budget,
    hash::FixedHashMap,
    pos::{ChunkPos, InSpace, LocalPos},
};
use hs_net::message::{ChunkBytes, Update, You};
use hs_world::{encode::Codec, grid::Grid};

use crate::{server::Settings, transaction::World};

/// With more outdated voxels than this, sending the whole chunk takes less space.
const MAX_VOXELS: usize = 512;

/// The part of the world that a client can see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub center: InSpace<ChunkPos>,
    /// In chunks, to the north, south, east, and west.
    pub radius: u8,
    /// In chunks, up and down.
    pub height: u8,
}

/// Remembers how the copy of one client differs from the world.
///
/// It remembers which parts are out of date, not what happened to them. So it stays small, no
/// matter how much happens before the client can be told.
#[derive(Debug, Default)]
pub struct ClientCopy {
    view: Option<View>,
    /// Takes effect with the next update.
    next_view: Option<View>,
    /// All chunks that the client has.
    known: FixedHashMap<InSpace<ChunkPos>, Outdated>,
    /// Chunks with outdated parts, in the order in which that happened. Some may have been
    /// unloaded since.
    outdated: Vec<InSpace<ChunkPos>>,
    /// Chunks that the client has to forget.
    left: Vec<InSpace<ChunkPos>>,
    /// Loaded chunks in view that the client does not have, by their distance.
    missing: BTreeSet<(i64, InSpace<ChunkPos>)>,
    /// Places in view where a chunk could be loaded, by their distance.
    absent: BTreeSet<(i64, InSpace<ChunkPos>)>,
}

/// Which parts of a chunk are out of date.
#[derive(Debug, Default)]
enum Outdated {
    #[default]
    Nothing,
    Voxels(Vec<LocalPos>),
    Everything,
}

impl ClientCopy {
    pub fn look(&mut self, view: View) {
        self.next_view = Some(view);
    }

    pub fn view(&self) -> Option<&View> {
        self.view.as_ref()
    }

    /// Places in view where a chunk could be loaded, nearest first.
    pub fn absent(&self) -> impl Iterator<Item = (i64, InSpace<ChunkPos>)> {
        self.absent.iter().copied()
    }

    /// There is no use in asking for it now.
    pub fn note_unavailable(&mut self, at: InSpace<ChunkPos>) {
        if let Some(distance) = self.distance(at) {
            self.absent.remove(&(distance, at));
        }
    }

    /// The voxels have to be sorted, without repetitions.
    pub fn note_changed(&mut self, at: InSpace<ChunkPos>, voxels: impl Iterator<Item = LocalPos>) {
        let Some(outdated) = self.known.get_mut(&at) else {
            return;
        };
        let all = match outdated {
            Outdated::Nothing => {
                self.outdated.push(at);
                voxels.collect()
            }
            Outdated::Voxels(before) => {
                let mut all = mem::take(before);
                all.extend(voxels);
                all.sort_unstable();
                all.dedup();
                all
            }
            Outdated::Everything => return,
        };
        *outdated = if all.len() > MAX_VOXELS {
            Outdated::Everything
        } else {
            Outdated::Voxels(all)
        };
    }

    /// The chunk is new, or has been replaced.
    pub fn note_loaded(&mut self, at: InSpace<ChunkPos>) {
        if let Some(outdated) = self.known.get_mut(&at) {
            if matches!(outdated, Outdated::Nothing) {
                self.outdated.push(at);
            }
            *outdated = Outdated::Everything;
        } else if let Some(distance) = self.distance(at) {
            self.absent.remove(&(distance, at));
            self.missing.insert((distance, at));
        }
    }

    /// The chunk is not loaded, but could be.
    pub fn note_unloaded(&mut self, at: InSpace<ChunkPos>) {
        if self.known.remove(&at).is_some() {
            self.left.push(at);
        }
        if let Some(distance) = self.distance(at) {
            self.missing.remove(&(distance, at));
            self.absent.insert((distance, at));
        }
    }

    /// Everything that the client needs to be told now. Assumes that it will arrive.
    ///
    /// `can_be_loaded` tells whether a chunk that is not loaded might be one day.
    pub fn update(
        &mut self,
        you: You,
        world: &World,
        codec: &mut Codec,
        settings: &Settings,
        can_be_loaded: impl Fn(InSpace<ChunkPos>) -> bool,
    ) -> Update {
        let mut update = Update {
            time: world.time,
            you,
            left: vec![],
            changed: vec![],
            entered: vec![],
            answers: vec![],
            commands: vec![],
        };
        self.change_view(&world.grid, can_be_loaded);
        self.add_changes(&mut update, &world.grid, codec, settings.change_bytes);
        self.add_missing(&mut update, &world.grid, codec, settings);
        // Not all of them come from a list with a fixed order.
        self.left.sort_unstable();
        update.left = mem::take(&mut self.left);
        update
    }

    fn change_view(&mut self, grid: &Grid, can_be_loaded: impl Fn(InSpace<ChunkPos>) -> bool) {
        let Some(view) = self.next_view.take() else {
            return;
        };
        if self.view == Some(view) {
            return;
        }
        self.view = Some(view);
        let gone = self
            .known
            .extract_if(|at, _| distance(&view, *at, 0).is_none());
        self.left.extend(gone.map(|(at, _)| at));
        let new = chunks_in(&view)
            .filter(|at| !self.known.contains_key(at))
            .filter_map(|at| Some((distance(&view, at, 0)?, at)));
        let (missing, absent): (Vec<_>, Vec<_>) =
            new.partition(|(_, at)| grid.revision(*at).is_some());
        self.missing = missing.into_iter().collect();
        self.absent = (absent.into_iter())
            .filter(|(_, at)| can_be_loaded(*at))
            .collect();
    }

    /// Brings all chunks that the client has up to date. If that takes too many bytes, the client
    /// loses some of them instead.
    fn add_changes(
        &mut self,
        update: &mut Update,
        grid: &Grid,
        codec: &mut Codec,
        max_bytes: usize,
    ) {
        let mut bytes_left = Some(max_bytes);
        for at in mem::take(&mut self.outdated) {
            let Some(outdated) = self.known.get_mut(&at) else {
                continue;
            };
            let chunk = grid.chunk(at).expect("unloaded chunks are not known");
            if let Some(max_bytes) = bytes_left {
                let (list, bytes) = match mem::take(outdated) {
                    Outdated::Nothing => unreachable!("only outdated chunks are in the list"),
                    Outdated::Voxels(voxels) => {
                        (&mut update.changed, codec.write_patch(chunk, &voxels))
                    }
                    Outdated::Everything => (&mut update.entered, codec.write_chunk(chunk)),
                };
                bytes_left = max_bytes.checked_sub(bytes.len());
                if bytes_left.is_some() {
                    list.push(ChunkBytes { at, bytes });
                    continue;
                }
            }
            self.known.remove(&at);
            self.left.push(at);
            let distance = self.distance(at).expect("chunks out of view are not known");
            self.missing.insert((distance, at));
        }
    }

    /// Adds the nearest chunks that the client does not have, as many as the limits allow.
    fn add_missing(
        &mut self,
        update: &mut Update,
        grid: &Grid,
        codec: &mut Codec,
        settings: &Settings,
    ) {
        let mut budget = Budget::new(usize::MAX, settings.chunk_time);
        let mut sent = 0;
        while sent <= settings.chunk_bytes && budget.take() {
            let Some((_, at)) = self.missing.pop_first() else {
                break;
            };
            let chunk = grid.chunk(at).expect("unloaded chunks are not missing");
            let bytes = codec.write_chunk(chunk);
            sent += bytes.len();
            update.entered.push(ChunkBytes { at, bytes });
            self.known.insert(at, Outdated::Nothing);
        }
    }

    fn distance(&self, at: InSpace<ChunkPos>) -> Option<i64> {
        self.view.as_ref().and_then(|view| distance(view, at, 0))
    }
}

/// How far the chunk is from the center, squared. `None` if it is more than `margin` chunks out of
/// view.
pub fn distance(view: &View, at: InSpace<ChunkPos>, margin: i64) -> Option<i64> {
    let (center, pos) = (view.center.pos, at.pos);
    let radius = i64::from(view.radius) + margin;
    let height = i64::from(view.height) + margin;
    let in_view = view.center.space == at.space
        && (center.x() - pos.x()).abs() <= radius
        && (center.y() - pos.y()).abs() <= height
        && (center.z() - pos.z()).abs() <= radius;
    in_view.then(|| center.distance_squared(pos))
}

fn chunks_in(view: &View) -> impl Iterator<Item = InSpace<ChunkPos>> {
    let InSpace { space, pos: center } = view.center;
    let (radius, height) = (i64::from(view.radius), i64::from(view.height));
    (-radius..=radius)
        .flat_map(move |x| (-height..=height).map(move |y| (x, y)))
        .flat_map(move |(x, y)| (-radius..=radius).map(move |z| (x, y, z)))
        .filter_map(move |(x, y, z)| center.offset(x, y, z))
        .map(move |pos| InSpace { space, pos })
}
