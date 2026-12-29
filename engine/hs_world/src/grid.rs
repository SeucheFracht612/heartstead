//! The loaded part of the world.

use std::{iter, mem, sync::Arc};

use hs_core::{
    hash::FixedHashMap,
    id::Revision,
    pos::{ChunkPos, InSpace, LocalPos, MicroPos, VoxelPos},
};

use crate::{
    chunk::{Brick, Cell, Chunk, Fluid, Replaced, Solid, TooManyRefined},
    material::{MaterialId, Materials},
};

/// How many refined voxels a chunk can hold unless the world is set up differently.
pub const DEFAULT_MAX_REFINED: usize = 4096;

/// What a world allows. Server and clients have to agree about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    /// How many refined voxels a chunk can hold.
    pub max_refined: usize,
    pub materials: Arc<Materials>,
}

/// Why a chunk cannot be part of a world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BadChunk {
    #[error(transparent)]
    TooManyRefined(#[from] TooManyRefined),
    #[error("{} is not the number of a material", .0.0)]
    UnknownMaterial(MaterialId),
}

impl Rules {
    /// See [`Materials::all_solid`].
    pub fn all_solid(max_refined: usize) -> Self {
        Self {
            max_refined,
            materials: Arc::new(Materials::all_solid()),
        }
    }

    pub fn check(&self, chunk: &Chunk) -> Result<(), BadChunk> {
        let limit = self.max_refined;
        if chunk.refined().count() > limit {
            return Err(TooManyRefined { limit }.into());
        }
        let unknown = chunk.materials().find(|m| !self.materials.knows(*m));
        unknown.map_or(Ok(()), |material| Err(BadChunk::UnknownMaterial(material)))
    }
}

/// All loaded chunks of all spaces.
///
/// Looking up something that is not loaded returns `None`. That is not the same as air, and must
/// never be treated as air.
#[derive(Debug)]
pub struct Grid {
    chunks: FixedHashMap<InSpace<ChunkPos>, Loaded>,
    /// Counts for all chunks together, so that no two states ever share a revision.
    last_revision: Revision,
    rules: Rules,
}

#[derive(Debug)]
struct Loaded {
    chunk: Chunk,
    revision: Revision,
    /// Where the running batch reports this chunk. Outdated if the revision is older than it.
    change: usize,
}

/// The content of a chunk at one moment, for work in the background.
#[derive(Debug, Clone)]
pub struct Snapshot {
    chunk: Chunk,
    revision: Revision,
}

impl Snapshot {
    pub fn chunk(&self) -> &Chunk {
        &self.chunk
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// See [`Chunk::compact`]. Hand the result to [`Grid::adopt_compacted`].
    pub fn compact(&mut self) {
        self.chunk.compact();
    }
}

/// What a batch of edits changed in one chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkChange {
    pub at: InSpace<ChunkPos>,
    /// The revision that the chunk has now.
    pub revision: Revision,
    /// Contains every solid voxel that changed, and possibly others.
    pub solids: Option<LocalBox>,
    /// Contains every voxel whose fluid changed, and possibly others.
    pub fluids: Option<LocalBox>,
    /// Every voxel that changed, by position. That includes those that changed back.
    pub voxels: Vec<Changed>,
}

/// A voxel that a batch of edits changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Changed {
    pub pos: LocalPos,
    /// Its solid material before the batch. For a refined voxel, its parent.
    pub before: MaterialId,
}

/// A box of voxels inside a chunk. Both corners belong to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalBox {
    pub min: LocalPos,
    pub max: LocalPos,
}

/// Why an edit was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("chunk {chunk} is not loaded")]
    Unloaded { chunk: InSpace<ChunkPos> },
    #[error("chunk {chunk} cannot hold more than {limit} refined voxels")]
    TooManyRefined {
        chunk: InSpace<ChunkPos>,
        limit: usize,
    },
    #[error("{} is not the number of a material", .0.0)]
    UnknownMaterial(MaterialId),
}

/// A running batch of edits. See [`Grid::edit`].
///
/// The edits change the grid directly. Unless the batch is committed, dropping it takes all of
/// them back, together with the revisions, as if it had never happened.
///
/// Each edit returns whether it changed anything. If one fails, it has changed nothing, and the
/// batch can go on.
#[derive(Debug)]
pub struct Edit<'a> {
    grid: &'a mut Grid,
    batch: Batch,
}

/// The state of a batch of edits, for whoever cannot borrow the grid all the time.
///
/// It has to be [resumed](Grid::resume) with the same grid, and until then, nobody else may change
/// that. If it is just dropped, its edits stay, and nobody hears of them.
#[derive(Debug, Default)]
pub struct Batch {
    /// Chunks with a later revision have been changed by this batch.
    start: Revision,
    changes: Vec<ChunkChange>,
    /// The revisions that the chunks in `changes` had before.
    before: Vec<Revision>,
    log: Vec<Logged>,
}

/// What one edit replaced.
#[derive(Debug)]
struct Logged {
    /// A place in `changes`.
    change: usize,
    pos: LocalPos,
    replaced: Replaced,
}

impl LocalBox {
    fn around(pos: LocalPos) -> Self {
        Self { min: pos, max: pos }
    }

    fn including(self, pos: LocalPos) -> Self {
        let corner = |pick: fn(u8, u8) -> u8, corner: LocalPos| {
            LocalPos::new(
                pick(corner.x(), pos.x()),
                pick(corner.y(), pos.y()),
                pick(corner.z(), pos.z()),
            )
            .expect("both positions are inside the chunk")
        };
        Self {
            min: corner(u8::min, self.min),
            max: corner(u8::max, self.max),
        }
    }

    pub fn contains(&self, pos: LocalPos) -> bool {
        (self.min.x()..=self.max.x()).contains(&pos.x())
            && (self.min.y()..=self.max.y()).contains(&pos.y())
            && (self.min.z()..=self.max.z()).contains(&pos.z())
    }
}

impl Grid {
    pub fn new(rules: Rules) -> Self {
        Self {
            chunks: FixedHashMap::default(),
            last_revision: Revision::default(),
            rules,
        }
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// From now on, there are other materials, or the same ones are different. Everything that is
    /// in the grid still has to be one of them.
    pub fn set_materials(&mut self, materials: Arc<Materials>) {
        self.rules.materials = materials;
    }

    /// Loads a chunk, or replaces it as a whole. Returns its revision.
    ///
    /// The chunk has to follow the [rules](Rules::check), because clients refuse others.
    pub fn insert(&mut self, at: InSpace<ChunkPos>, chunk: Chunk) -> Revision {
        debug_assert_eq!(self.rules.check(&chunk), Ok(()));
        self.last_revision = self.last_revision.next();
        let loaded = Loaded {
            chunk,
            revision: self.last_revision,
            change: 0,
        };
        self.chunks.insert(at, loaded);
        self.last_revision
    }

    /// Unloads a chunk and returns what it contained.
    pub fn remove(&mut self, at: InSpace<ChunkPos>) -> Option<Snapshot> {
        let Loaded {
            chunk, revision, ..
        } = self.chunks.remove(&at)?;
        Some(Snapshot { chunk, revision })
    }

    /// Where chunks are loaded, in no particular order.
    pub fn positions(&self) -> impl Iterator<Item = InSpace<ChunkPos>> {
        self.chunks.keys().copied()
    }

    pub fn chunk(&self, at: InSpace<ChunkPos>) -> Option<&Chunk> {
        self.chunks.get(&at).map(|loaded| &loaded.chunk)
    }

    /// Changes whenever the content of the chunk does, and never returns to an earlier value.
    pub fn revision(&self, at: InSpace<ChunkPos>) -> Option<Revision> {
        self.chunks.get(&at).map(|loaded| loaded.revision)
    }

    pub fn snapshot(&self, at: InSpace<ChunkPos>) -> Option<Snapshot> {
        self.chunks.get(&at).map(|loaded| Snapshot {
            chunk: loaded.chunk.clone(),
            revision: loaded.revision,
        })
    }

    pub fn cell(&self, at: InSpace<VoxelPos>) -> Option<Cell<'_>> {
        let (chunk, local) = split(at);
        self.chunk(chunk).map(|chunk| chunk.cell(local))
    }

    /// Starts a batch of edits, which counts only once it is [committed](Edit::commit).
    pub fn edit(&mut self) -> Edit<'_> {
        let batch = Batch {
            start: self.last_revision,
            ..Batch::default()
        };
        self.resume(batch)
    }

    /// Goes on with a batch that was [paused](Edit::pause).
    pub fn resume(&mut self, batch: Batch) -> Edit<'_> {
        Edit { grid: self, batch }
    }

    /// Replaces a chunk by a compacted snapshot of it, unless it has changed since.
    ///
    /// The content stays the same, so this is not a change. The snapshot has to come from this
    /// grid.
    pub fn adopt_compacted(&mut self, at: InSpace<ChunkPos>, snapshot: Snapshot) -> bool {
        match self.chunks.get_mut(&at) {
            Some(loaded) if loaded.revision == snapshot.revision => {
                debug_assert!(loaded.chunk == snapshot.chunk, "from another grid");
                loaded.chunk = snapshot.chunk;
                true
            }
            _ => false,
        }
    }
}

fn split(at: InSpace<VoxelPos>) -> (InSpace<ChunkPos>, LocalPos) {
    let chunk = InSpace {
        space: at.space,
        pos: at.pos.chunk(),
    };
    (chunk, at.pos.local())
}

#[derive(Clone, Copy)]
enum Part {
    Solids,
    Fluids,
}

impl Batch {
    /// How many changes it has made so far.
    pub fn len(&self) -> usize {
        self.log.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Edit<'_> {
    /// Lets go of the grid without committing or taking back anything.
    pub fn pause(mut self) -> Batch {
        // Nothing is left that could be taken back.
        mem::take(&mut self.batch)
    }

    /// The world as it is now, including the edits made so far.
    pub fn grid(&self) -> &Grid {
        self.grid
    }

    /// How many changes the batch has made so far.
    pub fn len(&self) -> usize {
        self.batch.len()
    }

    pub fn is_empty(&self) -> bool {
        self.batch.is_empty()
    }

    /// Keeps the edits, and reports for each chunk what they changed.
    ///
    /// Each of those chunks gets one new revision. The reports are in the order in which the
    /// chunks were first changed.
    pub fn commit(mut self) -> Vec<ChunkChange> {
        // Nothing is left that could be taken back.
        let Batch {
            mut changes, log, ..
        } = mem::take(&mut self.batch);
        // By place in `changes`, what was replaced, from the first edit to the last.
        let mut replaced = vec![Vec::new(); changes.len()];
        for logged in log {
            let material = match logged.replaced {
                Replaced::Voxel { parent, .. } => Some(parent),
                // These leave the material of the voxel as a whole alone.
                Replaced::Micro { .. } | Replaced::Fluid(_) => None,
            };
            replaced[logged.change].push((logged.pos, material));
        }
        for (change, mut replaced) in changes.iter_mut().zip(replaced) {
            let chunk = self.grid.chunk(change.at).expect("it was changed");
            // Several edits of the same voxel stay in order.
            replaced.sort_by_key(|(pos, _)| *pos);
            let voxels = replaced.chunk_by(|(a, _), (b, _)| a == b).map(|edits| {
                let (pos, _) = edits[0];
                let first = edits.iter().find_map(|(_, material)| *material);
                let before = first.unwrap_or_else(|| chunk.cell(pos).solid.material());
                Changed { pos, before }
            });
            change.voxels = voxels.collect();
        }
        changes
    }

    /// Replaces a voxel, and discards its refinement if it had one.
    pub fn set(&mut self, at: InSpace<VoxelPos>, material: MaterialId) -> Result<bool, EditError> {
        self.check([material])?;
        self.change(at, Part::Solids, |chunk, pos, _| {
            Ok(chunk.set(pos, material))
        })
    }

    /// Changes one microvoxel. This refines its voxel if necessary, and turns it back into a
    /// whole one if only a single material is left.
    pub fn set_micro(
        &mut self,
        at: InSpace<VoxelPos>,
        micro: MicroPos,
        material: MaterialId,
    ) -> Result<bool, EditError> {
        self.check([material])?;
        self.change(at, Part::Solids, |chunk, pos, limit| {
            chunk.set_micro(pos, micro, material, limit)
        })
    }

    /// Replaces a voxel by a refined one with the given parent. If the brick has only one
    /// material, the result is a whole voxel of that material.
    pub fn set_brick(
        &mut self,
        at: InSpace<VoxelPos>,
        parent: MaterialId,
        brick: Brick,
    ) -> Result<bool, EditError> {
        self.check(iter::once(parent).chain(brick.materials()))?;
        self.change(at, Part::Solids, |chunk, pos, limit| {
            chunk.set_brick(pos, parent, brick, limit)
        })
    }

    /// Changes the fluid at a voxel. Whether it fits next to the solids there is up to the caller.
    pub fn set_fluid(
        &mut self,
        at: InSpace<VoxelPos>,
        fluid: Option<Fluid>,
    ) -> Result<bool, EditError> {
        self.check(fluid.map(|fluid| fluid.material))?;
        self.change(at, Part::Fluids, |chunk, pos, _| {
            Ok(chunk.set_fluid(pos, fluid))
        })
    }

    /// Makes a voxel the same as another one, including its fluid.
    pub fn copy(&mut self, at: InSpace<VoxelPos>, from: Cell<'_>) -> Result<bool, EditError> {
        let solid = match from.solid {
            Solid::Whole(material) => self.set(at, material)?,
            Solid::Refined { parent, brick } => self.set_brick(at, parent, brick.clone())?,
        };
        Ok(self.set_fluid(at, from.fluid)? || solid)
    }

    /// Takes back the last changes until only this many are left.
    pub fn undo_to(&mut self, len: usize) {
        while self.batch.log.len() > len {
            let logged = self.batch.log.pop().expect("it is not empty");
            let loaded = self.loaded(logged.change);
            loaded.chunk.restore(logged.pos, logged.replaced);
        }
    }

    fn check(&self, materials: impl IntoIterator<Item = MaterialId>) -> Result<(), EditError> {
        let known = &self.grid.rules.materials;
        let unknown = materials.into_iter().find(|m| !known.knows(*m));
        unknown.map_or(Ok(()), |material| Err(EditError::UnknownMaterial(material)))
    }

    fn change(
        &mut self,
        at: InSpace<VoxelPos>,
        part: Part,
        edit: impl FnOnce(&mut Chunk, LocalPos, usize) -> Result<Option<Replaced>, TooManyRefined>,
    ) -> Result<bool, EditError> {
        let (at, pos) = split(at);
        let Some(loaded) = self.grid.chunks.get_mut(&at) else {
            return Err(EditError::Unloaded { chunk: at });
        };
        let replaced = edit(&mut loaded.chunk, pos, self.grid.rules.max_refined)
            .map_err(|TooManyRefined { limit }| EditError::TooManyRefined { chunk: at, limit })?;
        let Some(replaced) = replaced else {
            return Ok(false);
        };

        if loaded.revision <= self.batch.start {
            self.batch.before.push(loaded.revision);
            self.grid.last_revision = self.grid.last_revision.next();
            loaded.revision = self.grid.last_revision;
            loaded.change = self.batch.changes.len();
            self.batch.changes.push(ChunkChange {
                at,
                revision: loaded.revision,
                solids: None,
                fluids: None,
                voxels: Vec::new(),
            });
        }
        let change = &mut self.batch.changes[loaded.change];
        let area = match part {
            Part::Solids => &mut change.solids,
            Part::Fluids => &mut change.fluids,
        };
        *area = Some(area.map_or(LocalBox::around(pos), |area| area.including(pos)));
        self.batch.log.push(Logged {
            change: loaded.change,
            pos,
            replaced,
        });
        Ok(true)
    }

    fn loaded(&mut self, change: usize) -> &mut Loaded {
        let loaded = self.grid.chunks.get_mut(&self.batch.changes[change].at);
        loaded.expect("chunks cannot be unloaded during a batch")
    }
}

impl Drop for Edit<'_> {
    /// Takes back everything that was not committed.
    fn drop(&mut self) {
        self.undo_to(0);
        for (change, revision) in mem::take(&mut self.batch.before).into_iter().enumerate() {
            self.loaded(change).revision = revision;
        }
    }
}

#[cfg(test)]
mod tests {
    use hs_core::pos::SpaceId;
    use proptest::prelude::*;

    use super::*;
    use crate::testing::batch;

    const AIR: MaterialId = MaterialId::AIR;
    const GRANITE: MaterialId = MaterialId(1);
    const OAK: MaterialId = MaterialId(2);
    const WATER: Fluid = Fluid {
        material: MaterialId(3),
        state: 7,
    };

    fn voxel(x: i64, y: i64, z: i64) -> InSpace<VoxelPos> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos: VoxelPos::new(x, y, z).unwrap(),
        }
    }

    fn chunk(x: i64, y: i64, z: i64) -> InSpace<ChunkPos> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos: ChunkPos::new(x, y, z).unwrap(),
        }
    }

    fn local(x: u8, y: u8, z: u8) -> LocalPos {
        LocalPos::new(x, y, z).unwrap()
    }

    fn micro(index: usize) -> MicroPos {
        MicroPos::from_index(index).unwrap()
    }

    /// Granite below, oak above.
    fn half_oak() -> Brick {
        let mut brick = Brick::filled(GRANITE);
        for index in MicroPos::COUNT / 2..MicroPos::COUNT {
            brick.set(micro(index), OAK);
        }
        brick
    }

    /// Two chunks of air next to each other: (0, 0, 0) and (-1, 0, 0).
    fn two_chunks() -> Grid {
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        grid.insert(chunk(0, 0, 0), Chunk::uniform(AIR));
        grid.insert(chunk(-1, 0, 0), Chunk::uniform(AIR));
        grid
    }

    fn material(grid: &Grid, at: InSpace<VoxelPos>) -> Option<MaterialId> {
        grid.cell(at).map(|cell| cell.solid.material())
    }

    #[test]
    fn a_world_only_has_materials_that_it_knows() {
        const LAST: MaterialId = MaterialId(3);
        const UNKNOWN: MaterialId = MaterialId(4);
        let mut grid = Grid::new(Rules {
            max_refined: 10,
            materials: Arc::new(Materials::new([true, false, true])),
        });
        grid.insert(chunk(0, 0, 0), Chunk::uniform(AIR));
        let at = voxel(0, 0, 0);
        let mut mixed = Brick::filled(GRANITE);
        mixed.set(micro(7), UNKNOWN);
        let mut fine = Brick::filled(GRANITE);
        fine.set(micro(7), LAST);
        let fluid = |material| Some(Fluid { material, state: 1 });
        let ((), changes) = batch(&mut grid, |edit| {
            let refused = Err(EditError::UnknownMaterial(UNKNOWN));
            assert_eq!(edit.set(at, UNKNOWN), refused);
            assert_eq!(edit.set_micro(at, micro(0), UNKNOWN), refused);
            assert_eq!(edit.set_brick(at, UNKNOWN, fine.clone()), refused);
            assert_eq!(edit.set_brick(at, GRANITE, mixed.clone()), refused);
            assert_eq!(edit.set_fluid(at, fluid(UNKNOWN)), refused);
        });
        assert_eq!(changes, []);
        batch(&mut grid, |edit| {
            assert_eq!(edit.set_fluid(at, fluid(LAST)), Ok(true));
            assert_eq!(edit.set_fluid(at, None), Ok(true));
            assert_eq!(edit.set(at, LAST), Ok(true));
            assert_eq!(edit.set_brick(at, LAST, fine), Ok(true));
        });

        let rules = grid.rules();
        assert_eq!(rules.check(grid.chunk(chunk(0, 0, 0)).unwrap()), Ok(()));
        assert_eq!(rules.check(&Chunk::uniform(LAST)), Ok(()));
        let unknown = Err(BadChunk::UnknownMaterial(UNKNOWN));
        assert_eq!(rules.check(&Chunk::uniform(UNKNOWN)), unknown);
        let mut wet = Chunk::uniform(AIR);
        wet.set_fluid(at.pos.local(), fluid(UNKNOWN));
        assert_eq!(rules.check(&wet), unknown);
        let strict = Rules {
            max_refined: 0,
            ..rules.clone()
        };
        let error = strict.check(grid.chunk(chunk(0, 0, 0)).unwrap());
        assert_eq!(error, Err(TooManyRefined { limit: 0 }.into()));
        assert!(!rules.materials.is_solid(AIR) && rules.materials.is_solid(GRANITE));
        assert!(!rules.materials.is_solid(OAK) && rules.materials.is_solid(LAST));
    }

    #[test]
    fn an_unloaded_chunk_is_not_air() {
        let mut grid = two_chunks();
        assert_eq!(material(&grid, voxel(31, 0, 0)), Some(AIR));
        assert_eq!(material(&grid, voxel(32, 0, 0)), None);
        assert!(grid.chunk(chunk(1, 0, 0)).is_none());
        assert!(grid.snapshot(chunk(1, 0, 0)).is_none());
        assert!(grid.remove(chunk(1, 0, 0)).is_none());
        assert!(grid.remove(chunk(0, 0, 0)).is_some());
        assert_eq!(material(&grid, voxel(31, 0, 0)), None);
    }

    #[test]
    fn a_batch_reports_each_chunk_once_with_the_area_it_changed() {
        let mut grid = two_chunks();
        let before = grid.revision(chunk(0, 0, 0)).unwrap();
        let (result, changes) = batch(&mut grid, |edit| {
            edit.set(voxel(3, 9, 5), GRANITE).unwrap();
            edit.set_fluid(voxel(-1, 0, 0), Some(WATER)).unwrap();
            edit.set(voxel(8, 2, 5), GRANITE).unwrap();
            edit.set_micro(voxel(4, 4, 4), micro(0), OAK).unwrap();
            "whatever the caller needs"
        });
        assert_eq!(result, "whatever the caller needs");
        assert_eq!(changes.len(), 2);

        assert_eq!(changes[0].at, chunk(0, 0, 0));
        assert_eq!(changes[0].fluids, None);
        let solids = LocalBox {
            min: local(3, 2, 4),
            max: local(8, 9, 5),
        };
        assert_eq!(changes[0].solids, Some(solids));
        assert_eq!(grid.revision(chunk(0, 0, 0)), Some(changes[0].revision));
        assert!(changes[0].revision > before);

        assert_eq!(changes[1].at, chunk(-1, 0, 0));
        assert_eq!(changes[1].solids, None);
        let fluids = LocalBox {
            min: local(31, 0, 0),
            max: local(31, 0, 0),
        };
        assert_eq!(changes[1].fluids, Some(fluids));
        assert_ne!(changes[0].revision, changes[1].revision);
    }

    #[test]
    fn a_later_batch_starts_a_new_report() {
        let mut grid = two_chunks();
        let (_, first) = batch(&mut grid, |edit| {
            edit.set(voxel(-1, 0, 0), OAK).unwrap();
            edit.set(voxel(0, 0, 0), OAK).unwrap();
        });
        let (_, second) = batch(&mut grid, |edit| edit.set(voxel(20, 0, 0), OAK).unwrap());
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].solids.unwrap().min, local(20, 0, 0));
        assert!(second[0].revision > first[0].revision.max(first[1].revision));
    }

    #[test]
    fn changing_nothing_is_not_a_change() {
        let mut grid = two_chunks();
        let before = grid.revision(chunk(0, 0, 0));
        let ((), changes) = batch(&mut grid, |edit| {
            assert_eq!(edit.set(voxel(0, 0, 0), AIR), Ok(false));
            assert_eq!(edit.set_micro(voxel(0, 0, 0), micro(5), AIR), Ok(false));
            assert_eq!(edit.set_fluid(voxel(0, 0, 0), None), Ok(false));
            let brick = Brick::filled(AIR);
            assert_eq!(edit.set_brick(voxel(0, 0, 0), OAK, brick), Ok(false));
        });
        assert!(changes.is_empty());
        assert_eq!(grid.revision(chunk(0, 0, 0)), before);
    }

    #[test]
    fn edits_see_the_ones_before_them() {
        let mut grid = two_chunks();
        batch(&mut grid, |edit| {
            edit.set(voxel(1, 1, 1), OAK).unwrap();
            let cell = edit.grid().cell(voxel(1, 1, 1)).unwrap();
            assert_eq!(cell.solid.material(), OAK);
            assert!(edit.grid().cell(voxel(500, 0, 0)).is_none());
        });
    }

    #[test]
    fn a_batch_that_is_not_committed_leaves_no_trace() {
        let mut grid = two_chunks();
        batch(&mut grid, |edit| {
            edit.set(voxel(1, 0, 0), GRANITE).unwrap();
            edit.set_micro(voxel(2, 0, 0), micro(7), OAK).unwrap();
            edit.set_brick(voxel(3, 0, 0), GRANITE, half_oak()).unwrap();
            edit.set_fluid(voxel(4, 0, 0), Some(WATER)).unwrap();
        });
        let places = [chunk(0, 0, 0), chunk(-1, 0, 0)];
        let before = places.map(|at| grid.snapshot(at).unwrap());

        let mut edit = grid.edit();
        // Whole voxels, there and back.
        edit.set(voxel(1, 0, 0), OAK).unwrap();
        edit.set(voxel(1, 0, 0), GRANITE).unwrap();
        // The last oak goes, so the voxel turns into air. Then it is refined again.
        edit.set_micro(voxel(2, 0, 0), micro(7), AIR).unwrap();
        edit.set_micro(voxel(2, 0, 0), micro(8), GRANITE).unwrap();
        // A refined voxel is changed, gets another parent, and is replaced.
        edit.set_micro(voxel(3, 0, 0), micro(0), AIR).unwrap();
        edit.set_brick(voxel(3, 0, 0), OAK, half_oak()).unwrap();
        edit.set(voxel(3, 0, 0), AIR).unwrap();
        edit.set_fluid(voxel(4, 0, 0), None).unwrap();
        edit.set(voxel(-1, 0, 0), OAK).unwrap();
        assert_eq!(edit.len(), 9);
        let used = edit.grid().revision(chunk(-1, 0, 0)).unwrap();
        drop(edit);

        for (at, before) in places.into_iter().zip(before) {
            assert_eq!(grid.chunk(at), Some(before.chunk()));
            assert_eq!(grid.revision(at), Some(before.revision()));
        }
        let (_, changes) = batch(&mut grid, |edit| edit.set(voxel(0, 0, 0), OAK).unwrap());
        assert!(changes[0].revision > used, "a revision was used twice");
        assert_eq!(voxels(&changes[0]), [(local(0, 0, 0), AIR)]);
    }

    #[test]
    fn the_end_of_a_batch_can_be_taken_back() {
        let mut grid = two_chunks();
        let ((), changes) = batch(&mut grid, |edit| {
            edit.set_micro(voxel(1, 0, 0), micro(3), OAK).unwrap();
            let start = edit.len();
            edit.undo_to(start);
            edit.set_micro(voxel(1, 0, 0), micro(4), OAK).unwrap();
            edit.set(voxel(-1, 0, 0), OAK).unwrap();
            edit.set(voxel(1, 0, 0), GRANITE).unwrap();
            edit.undo_to(start);
            assert_eq!(edit.len(), start);
            edit.set(voxel(2, 0, 0), GRANITE).unwrap();
        });
        let expected = [(local(1, 0, 0), AIR), (local(2, 0, 0), AIR)];
        assert_eq!(voxels(&changes[0]), expected);
        let Solid::Refined { brick, .. } = grid.cell(voxel(1, 0, 0)).unwrap().solid else {
            panic!("it is refined");
        };
        assert_eq!((brick.get(micro(3)), brick.get(micro(4))), (OAK, AIR));
        assert_eq!(material(&grid, voxel(-1, 0, 0)), Some(AIR));
    }

    fn voxels(change: &ChunkChange) -> Vec<(LocalPos, MaterialId)> {
        let voxels = change.voxels.iter();
        voxels.map(|voxel| (voxel.pos, voxel.before)).collect()
    }

    #[test]
    fn a_report_says_what_was_there_before_the_whole_batch() {
        let mut grid = two_chunks();
        batch(&mut grid, |edit| {
            edit.set_brick(voxel(1, 0, 0), GRANITE, half_oak()).unwrap();
            edit.set_brick(voxel(2, 0, 0), GRANITE, half_oak()).unwrap();
        });
        let ((), changes) = batch(&mut grid, |edit| {
            // Changed twice, and refined before, in between, and only at the end.
            edit.set(voxel(3, 0, 0), OAK).unwrap();
            edit.set_micro(voxel(2, 0, 0), micro(0), AIR).unwrap();
            edit.set_micro(voxel(1, 0, 0), micro(0), AIR).unwrap();
            edit.set(voxel(1, 0, 0), OAK).unwrap();
            edit.set_brick(voxel(3, 0, 0), GRANITE, half_oak()).unwrap();
            edit.set_fluid(voxel(4, 0, 0), Some(WATER)).unwrap();
            edit.set(voxel(4, 0, 0), OAK).unwrap();
        });
        let before = [(1, GRANITE), (2, GRANITE), (3, AIR), (4, AIR)];
        let expected = before.map(|(x, material)| (local(x, 0, 0), material));
        assert_eq!(voxels(&changes[0]), expected);
    }

    #[test]
    fn voxels_can_be_copied_as_a_whole() {
        let mut from = two_chunks();
        let water = |edit: &mut Edit, x| edit.set_fluid(voxel(x, 0, 0), Some(WATER)).unwrap();
        batch(&mut from, |edit| {
            edit.set(voxel(1, 0, 0), OAK).unwrap();
            edit.set_brick(voxel(2, 0, 0), OAK, half_oak()).unwrap();
            water(edit, 2);
            water(edit, 3);
        });
        let mut to = two_chunks();
        batch(&mut to, |edit| {
            water(edit, 4);
            edit.set_brick(voxel(4, 0, 0), GRANITE, half_oak()).unwrap();
        });
        for is_new in [true, false] {
            let ((), changes) = batch(&mut to, |edit| {
                for x in 0..5 {
                    let cell = from.cell(voxel(x, 0, 0)).unwrap();
                    let changed = edit.copy(voxel(x, 0, 0), cell).unwrap();
                    assert_eq!(changed, is_new && x > 0, "{x}");
                }
            });
            assert_eq!(changes.len(), usize::from(is_new));
        }
        let at = chunk(0, 0, 0);
        assert_eq!(to.chunk(at), from.chunk(at));
    }

    #[test]
    fn a_failed_edit_changes_nothing_and_the_batch_goes_on() {
        let mut grid = Grid::new(Rules::all_solid(1));
        grid.insert(chunk(0, 0, 0), Chunk::uniform(GRANITE));
        let ((), changes) = batch(&mut grid, |edit| {
            let unloaded = edit.set(voxel(0, 32, 0), OAK).unwrap_err();
            assert_eq!(
                unloaded.to_string(),
                "chunk (0, 1, 0) in space 0 is not loaded"
            );
            edit.set_micro(voxel(1, 0, 0), micro(0), AIR).unwrap();
            let full = edit.set_micro(voxel(2, 0, 0), micro(0), AIR).unwrap_err();
            assert_eq!(
                full.to_string(),
                "chunk (0, 0, 0) in space 0 cannot hold more than 1 refined voxels"
            );
            edit.set(voxel(5, 0, 0), OAK).unwrap();
        });
        assert_eq!(changes.len(), 1);
        let area = changes[0].solids.unwrap();
        assert_eq!((area.min, area.max), (local(1, 0, 0), local(5, 0, 0)));
        let untouched = grid.cell(voxel(2, 0, 0)).unwrap().solid;
        assert!(matches!(untouched, Solid::Whole(GRANITE)));
    }

    #[test]
    fn the_usual_limit_is_4096_refined_voxels() {
        let mut grid = two_chunks();
        let ((), _) = batch(&mut grid, |edit| {
            for index in 0..4096 {
                edit.set_micro(
                    voxel(index % 32, index / 1024, index / 32 % 32),
                    micro(0),
                    OAK,
                )
                .unwrap();
            }
            let one_more = edit.set_micro(voxel(0, 10, 0), micro(0), OAK);
            assert!(matches!(one_more, Err(EditError::TooManyRefined { .. })));
        });
    }

    #[test]
    fn revisions_are_not_reused_after_loading_a_chunk_again() {
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        let at = chunk(0, 0, 0);
        let mut seen = Vec::new();
        for _ in 0..3 {
            let returned = grid.insert(at, Chunk::uniform(AIR));
            assert_eq!(grid.revision(at), Some(returned));
            seen.push(returned);
            batch(&mut grid, |edit| edit.set(voxel(0, 0, 0), OAK).unwrap());
            let edited = grid.remove(at).unwrap();
            seen.push(edited.revision());
        }
        assert!(seen.is_sorted_by(|a, b| a < b), "{seen:?}");
    }

    #[test]
    fn a_snapshot_stays_as_it_was() {
        let mut grid = two_chunks();
        let snapshot = grid.snapshot(chunk(0, 0, 0)).unwrap();
        batch(&mut grid, |edit| edit.set(voxel(0, 0, 0), OAK).unwrap());
        assert_eq!(snapshot.chunk().uniform_solid(), Some(AIR));
        assert!(snapshot.revision() < grid.revision(chunk(0, 0, 0)).unwrap());
    }

    #[test]
    fn a_compacted_snapshot_replaces_only_what_it_was_taken_from() {
        let mut grid = two_chunks();
        let at = chunk(0, 0, 0);
        batch(&mut grid, |edit| {
            edit.set(voxel(0, 0, 0), OAK).unwrap();
            edit.set(voxel(0, 0, 0), AIR).unwrap();
        });
        let revision = grid.revision(at);
        assert!(grid.chunk(at).unwrap().memory() > 0);
        let mut snapshot = grid.snapshot(at).unwrap();
        snapshot.compact();
        assert!(grid.adopt_compacted(at, snapshot.clone()));
        assert_eq!(grid.chunk(at).unwrap().memory(), 0);
        assert_eq!(grid.revision(at), revision, "the content is the same");

        assert!(!grid.adopt_compacted(chunk(-1, 0, 0), snapshot.clone()));
        assert!(!grid.adopt_compacted(chunk(9, 0, 0), snapshot.clone()));
        batch(&mut grid, |edit| edit.set(voxel(0, 0, 0), OAK).unwrap());
        assert!(!grid.adopt_compacted(at, snapshot), "an edit was undone");
        assert_eq!(material(&grid, voxel(0, 0, 0)), Some(OAK));
    }

    #[test]
    fn spaces_do_not_mix() {
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        let elsewhere = SpaceId(1);
        let at = chunk(0, 0, 0);
        grid.insert(at, Chunk::uniform(AIR));
        grid.insert(
            InSpace {
                space: elsewhere,
                ..at
            },
            Chunk::uniform(GRANITE),
        );
        let here = voxel(0, 0, 0);
        let there = InSpace {
            space: elsewhere,
            ..here
        };
        let (_, changes) = batch(&mut grid, |edit| edit.set(there, OAK).unwrap());
        assert_eq!(changes[0].at.space, elsewhere);
        assert_eq!(material(&grid, here), Some(AIR));
        assert_eq!(material(&grid, there), Some(OAK));
    }

    /// x, y, z, what to do, material
    fn edits() -> impl Strategy<Value = Vec<(i64, i64, i64, u8, u16)>> {
        prop::collection::vec((-36i64..36, 0i64..32, 0i64..3, 0u8..4, 0u16..3), 0..60)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(60))]
        #[test]
        fn reports_cover_every_change(before in edits(), batch_edits in edits(), pause in 0usize..60) {
            let mut grid = two_chunks();
            let apply = |edit: &mut Edit, edits: &[(i64, i64, i64, u8, u16)]| {
                for &(x, y, z, kind, material) in edits {
                    let (at, material) = (voxel(x, y, z), MaterialId(material));
                    // Some of these are outside of the two chunks and fail.
                    let _ = match kind {
                        0 => edit.set(at, material),
                        1 => edit.set_micro(at, micro(0), material),
                        2 => edit.set_brick(at, material, Brick::filled(OAK)),
                        _ => edit.set_fluid(at, Some(Fluid { material, state: 0 })),
                    };
                }
            };
            batch(&mut grid, |edit| apply(edit, &before));
            let places = [chunk(0, 0, 0), chunk(-1, 0, 0)];
            let old = places.map(|at| grid.snapshot(at).unwrap());
            apply(&mut grid.edit(), &batch_edits);
            for (at, old) in places.into_iter().zip(&old) {
                prop_assert_eq!(grid.revision(at), Some(old.revision()));
                prop_assert!(grid.chunk(at) == Some(old.chunk()), "not taken back");
            }
            // A pause makes no difference, whether the batch is taken back or committed.
            let (first, second) = batch_edits.split_at(pause.min(batch_edits.len()));
            let half = |grid: &mut Grid| {
                let mut edit = grid.edit();
                apply(&mut edit, first);
                let len = edit.len();
                let paused = edit.pause();
                assert_eq!(paused.len(), len);
                paused
            };
            let paused = half(&mut grid);
            drop(grid.resume(paused));
            for (at, old) in places.into_iter().zip(&old) {
                prop_assert!(grid.chunk(at) == Some(old.chunk()), "not taken back after a pause");
            }
            let paused = half(&mut grid);
            let mut edit = grid.resume(paused);
            apply(&mut edit, second);
            let changes = edit.commit();
            for change in &changes {
                prop_assert!(change.voxels.is_sorted_by(|a, b| a.pos < b.pos));
            }
            for (at, old) in places.into_iter().zip(old) {
                let new = grid.snapshot(at).unwrap();
                let change = changes.iter().find(|change| change.at == at);
                prop_assert_eq!(change.map(|c| c.revision), (new.revision() != old.revision()).then_some(new.revision()));
                for index in 0..LocalPos::COUNT {
                    let pos = LocalPos::from_index(index).unwrap();
                    let inside = |area: Option<LocalBox>| area.is_some_and(|area| area.contains(pos));
                    let (a, b) = (old.chunk().cell(pos), new.chunk().cell(pos));
                    if format!("{:?}", a.solid) != format!("{:?}", b.solid) {
                        prop_assert!(inside(change.and_then(|c| c.solids)), "{:?}", pos);
                    }
                    let changed = change.and_then(|c| c.voxels.iter().find(|v| v.pos == pos));
                    prop_assert!(changed.is_some() || format!("{a:?}") == format!("{b:?}"), "{:?}", pos);
                    if let Some(changed) = changed {
                        prop_assert_eq!(changed.before, a.solid.material());
                    }
                    if a.fluid != b.fluid {
                        prop_assert!(inside(change.and_then(|c| c.fluids)), "{:?}", pos);
                    }
                }
            }
        }
    }
}
