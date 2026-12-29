//! What a generator can ask for and hand over while it works.

use std::{collections::BTreeMap, sync::Arc};

use hs_core::{
    hash::FixedHashMap,
    pos::{CHUNK_SIZE, ChunkPos, LocalPos, MicroPos, WORLD_LIMIT},
};
use hs_world::{
    chunk::{Brick, Chunk},
    material::MaterialId,
};

use super::{Handlers, PlanKey, Plans};

/// Samples along each side of a chunk.
const SIDE: usize = CHUNK_SIZE as usize;
/// How many cells of plans one call can read. Seen from far away, an area is several kilometres
/// wide.
const MAX_PLANS: usize = 256;
/// How many bytes they can have. All of them stay in memory until the call ends.
const MAX_HELD_BYTES: usize = 64 << 20;
/// How far from the middle of the world plans can be, in metres. Outside of the world, too,
/// because what stands there can reach inside.
const PLAN_LIMIT: i64 = 2 * WORLD_LIMIT;

/// The part of the world that a call is about: a cube of samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    /// The position of the first sample along each axis.
    pub low: [i64; 3],
    /// How many samples there are along each side. A multiple of 32.
    pub size: usize,
    /// How far they are apart, in metres.
    pub step: i64,
}

impl Area {
    pub(super) fn chunks(at: ChunkPos, count: usize) -> Self {
        let low = at.origin();
        Self {
            low: [low.x(), low.y(), low.z()],
            size: count * SIDE,
            step: 1,
        }
    }

    pub fn volume(&self) -> usize {
        self.size.pow(3)
    }

    /// How many chunks have as many samples.
    pub fn chunk_count(&self) -> u64 {
        (self.volume() / LocalPos::COUNT) as u64
    }
}

/// One material for each sample. The index of x grows fastest, then that of z, and then that of y.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Solids {
    Uniform(MaterialId),
    Cells(Vec<MaterialId>),
}

/// The call has to end now. The engine knows why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the call has to end")]
pub struct Halted;

/// Why a call has to end.
#[derive(Debug)]
pub(super) enum Halt {
    /// Something is wrong, in words for the author of the mod.
    Wrong(String),
    /// It can start again as soon as these plans are made.
    Again(Vec<PlanKey>),
}

/// Plans that a call has read or needs.
#[derive(Default)]
pub(super) struct Held {
    plans: FixedHashMap<PlanKey, Arc<[u8]>>,
    /// Of all of them.
    bytes: usize,
}

impl Held {
    /// Adds one that is not there yet.
    pub fn insert(&mut self, key: PlanKey, plan: Arc<[u8]>) {
        self.bytes += plan.len();
        self.plans.insert(key, plan);
    }
}

/// What a part of the world consists of.
#[derive(Debug, Clone)]
pub(super) struct Ground {
    pub solids: Solids,
    /// By the index of the sample. `solids` has their parents.
    pub bricks: BTreeMap<usize, Brick>,
}

impl Ground {
    pub fn empty() -> Self {
        Self {
            solids: Solids::Uniform(MaterialId::AIR),
            bricks: BTreeMap::new(),
        }
    }
}

/// The terrain around an area, in blocks as large as a chunk.
#[derive(Debug, Clone, Default)]
pub(super) struct Near {
    /// How many blocks it reaches beyond the area.
    pub margin: i64,
    /// Blocks along each side, with the margin.
    pub side: i64,
    pub blocks: Vec<Chunk>,
}

impl Near {
    /// The block at a place, counted from the lowest one of the area.
    fn get(&self, at: [i64; 3], margin: i64) -> Option<&Chunk> {
        let inside = self.side - 2 * self.margin;
        if !(at.iter()).all(|n| (-margin..inside + margin).contains(n)) {
            return None;
        }
        let [x, y, z] = at.map(|n| n + self.margin);
        self.blocks
            .get(((y * self.side + z) * self.side + x) as usize)
    }
}

/// Everything that belongs to one call. It is handed to the generator and comes back.
pub struct Work {
    /// Which generator it is.
    pub(super) by: usize,
    pub(super) handlers: Arc<Handlers>,
    /// How many of its plans it can read.
    pub(super) readable: usize,
    pub(super) plans: Arc<Plans>,
    /// All plans that this call has read. They stay the same until it ends, even if nobody else
    /// keeps them.
    pub(super) held: Held,
    pub(super) kind: WorkKind,
    pub(super) halt: Option<Halt>,
    pub(super) materials: usize,
    pub(super) max_refined: usize,
    /// How many instructions the call has used up, for its author.
    pub instructions: u64,
}

#[derive(Debug)]
pub(super) enum WorkKind {
    /// Nothing but reading plans.
    Thinking,
    Terrain(Area, Ground),
    Features {
        area: Area,
        ground: Ground,
        near: Arc<Near>,
        /// In blocks.
        looks: i64,
    },
}

impl Work {
    /// Ends the call, because this is wrong.
    pub fn stop<T>(&mut self, why: impl Into<String>) -> Result<T, Halted> {
        // The first reason counts.
        self.halt.get_or_insert(Halt::Wrong(why.into()));
        Err(Halted)
    }

    fn ground(&mut self) -> Result<(Area, &mut Ground), Halted> {
        match self.kind {
            WorkKind::Thinking => self.stop("only terrain and features have voxels"),
            WorkKind::Terrain(area, ref mut ground)
            | WorkKind::Features {
                area,
                ref mut ground,
                ..
            } => Ok((area, ground)),
        }
    }

    /// Which part of the world it is about. Fails for plans.
    pub fn area(&mut self) -> Result<Area, Halted> {
        Ok(self.ground()?.0)
    }

    /// Makes sure that all cells of a plan from `low` to `high` are there, and returns how many
    /// that are. It is faster to ask for all of them at once.
    pub fn need_plans(
        &mut self,
        plan: usize,
        low: [i64; 2],
        high: [i64; 2],
    ) -> Result<usize, Halted> {
        let Some(kind) = self
            .handlers
            .plans
            .get(plan)
            .filter(|_| plan < self.readable)
        else {
            return self.stop("a plan can only read those that were declared before it");
        };
        let limit = PLAN_LIMIT / i64::from(kind.size);
        let is_near = |n: &i64| (-limit..=limit).contains(n);
        if !low.iter().chain(&high).all(is_near) {
            let name = &kind.name;
            return self.stop(format!(
                "the plan `{name}` is not there far outside the world"
            ));
        }
        // They are close enough to zero, so this cannot overflow.
        let count = |axis: usize| (high[axis] - low[axis] + 1).max(0);
        let count = count(0) * count(1);
        let too_many = || format!("one call can read at most {MAX_PLANS} cells of plans");
        if count > MAX_PLANS as i64 {
            return self.stop(too_many());
        }
        let cells = (low[1]..=high[1]).flat_map(|z| (low[0]..=high[0]).map(move |x| [x, z]));
        let by = self.by;
        let mut missing = vec![];
        for cell in cells {
            let key = PlanKey { by, plan, cell };
            if self.held.plans.contains_key(&key) {
                continue;
            }
            match self.plans.get(key) {
                Some(Ok(plan)) => self.held.insert(key, plan),
                // If it has failed, that is found out by whoever wants to make it.
                Some(Err(_)) | None => missing.push(key),
            }
        }
        if self.held.plans.len() + missing.len() > MAX_PLANS {
            return self.stop(too_many());
        }
        if !missing.is_empty() {
            self.halt.get_or_insert(Halt::Again(missing));
            return Err(Halted);
        }
        if self.held.bytes > MAX_HELD_BYTES {
            let most = MAX_HELD_BYTES >> 20;
            return self.stop(format!("one call can read at most {most} MiB of plans"));
        }
        Ok(count as usize)
    }

    /// What a cell of a plan contains.
    pub fn plan(&mut self, plan: usize, cell: [i64; 2]) -> Result<Arc<[u8]>, Halted> {
        self.need_plans(plan, cell, cell)?;
        let by = self.by;
        Ok(self.held.plans[&PlanKey { by, plan, cell }].clone())
    }

    /// What is in the area so far. Refined voxels show their parents.
    pub fn solids(&mut self) -> Result<Solids, Halted> {
        Ok(self.ground()?.1.solids.clone())
    }

    /// The finished terrain in a block of 32 m, counted from the lowest one of the area. Refined
    /// voxels show their parents.
    pub fn near(&mut self, at: [i32; 3]) -> Result<Solids, Halted> {
        let WorkKind::Features { near, looks, .. } = &self.kind else {
            return self.stop("only features can look at the terrain around them");
        };
        let Some(block) = near.get(at.map(i64::from), *looks) else {
            return self.stop("it looks further than it has announced");
        };
        Ok(solids_of(block))
    }

    /// Replaces everything in the area. A refined voxel stays as it is if its parent stays the
    /// same.
    pub fn write(&mut self, solids: Solids) -> Result<(), Halted> {
        let materials = self.materials;
        let (area, ground) = self.ground()?;
        let (known, right_size) = match &solids {
            Solids::Uniform(material) => (usize::from(material.0) < materials, true),
            Solids::Cells(cells) => (
                cells
                    .iter()
                    .all(|material| usize::from(material.0) < materials),
                cells.len() == area.volume(),
            ),
        };
        if !right_size {
            let volume = area.volume();
            return self.stop(format!("it does not have exactly {volume} voxels"));
        }
        if !known {
            return self.stop("it uses a material that does not exist");
        }
        let before = std::mem::replace(&mut ground.solids, solids);
        let ground = &mut *ground;
        let material = |solids: &Solids, index: usize| match solids {
            Solids::Uniform(material) => *material,
            Solids::Cells(cells) => cells[index],
        };
        let after = &ground.solids;
        (ground.bricks).retain(|index, _| material(&before, *index) == material(after, *index));
        Ok(())
    }

    /// Replaces one voxel with everything that is in it.
    pub fn write_cell(&mut self, index: usize, material: MaterialId) -> Result<(), Halted> {
        let materials = self.materials;
        let (area, ground) = self.ground()?;
        if index >= area.volume() {
            return self.stop("this voxel is not in the area");
        }
        if usize::from(material.0) >= materials {
            return self.stop("it uses a material that does not exist");
        }
        if let Solids::Uniform(uniform) = ground.solids
            && uniform != material
        {
            ground.solids = Solids::Cells(vec![uniform; area.volume()]);
        }
        if let Solids::Cells(solids) = &mut ground.solids {
            solids[index] = material;
        }
        ground.bricks.remove(&index);
        Ok(())
    }

    /// Replaces one voxel by microvoxels, and returns how many materials there are among them, up
    /// to 256.
    pub fn write_brick(
        &mut self,
        index: usize,
        parent: MaterialId,
        cells: &[MaterialId],
    ) -> Result<usize, Halted> {
        let (materials, max_refined) = (self.materials, self.max_refined);
        if cells.len() != MicroPos::COUNT {
            let count = MicroPos::COUNT;
            return self.stop(format!("a voxel has exactly {count} microvoxels"));
        }
        let brick = Brick::from_cells(cells);
        let is_known = |material: MaterialId| usize::from(material.0) < materials;
        if !(is_known(parent) && brick.materials().all(is_known)) {
            return self.stop("it uses a material that does not exist");
        }
        // Like everywhere else, a voxel of only one material is a whole one.
        if let Some(whole) = brick.uniform() {
            self.write_cell(index, whole)?;
            return Ok(1);
        }
        self.write_cell(index, parent)?;
        let count = brick.materials().take(256).count();
        let (area, ground) = self.ground()?;
        ground.bricks.insert(index, brick);
        // Which chunk of a larger area has how many is only known in the end.
        if ground.bricks.len() > max_refined * area.chunk_count() as usize {
            return self.stop(too_many_refined(max_refined));
        }
        Ok(count)
    }
}

pub(super) fn too_many_refined(limit: usize) -> String {
    format!("it makes more than {limit} voxels with microvoxels in one chunk")
}

pub(super) fn solids_of(chunk: &Chunk) -> Solids {
    if let Some(material) = chunk.uniform_solid() {
        return Solids::Uniform(material);
    }
    let mut cells = vec![MaterialId::AIR; LocalPos::COUNT];
    chunk.read_solids(&mut cells);
    Solids::Cells(cells)
}

/// Joins chunks to a cube with `count` of them along each side. The order is the same as that of
/// voxels in a chunk.
pub(super) fn join(chunks: &[Chunk], count: usize) -> Ground {
    if let [chunk] = chunks {
        let bricks = chunk.refined();
        return Ground {
            solids: solids_of(chunk),
            bricks: (bricks.map(|(at, brick)| (at.index(), brick.clone()))).collect(),
        };
    }
    let size = count * SIDE;
    let mut solids = vec![MaterialId::AIR; size.pow(3)];
    let mut bricks = BTreeMap::new();
    let mut cells = vec![MaterialId::AIR; LocalPos::COUNT];
    for (number, chunk) in chunks.iter().enumerate() {
        let index = place_in(count, number);
        chunk.read_solids(&mut cells);
        for (local, row) in cells.as_chunks::<SIDE>().0.iter().enumerate() {
            solids[index(local * SIDE)..][..SIDE].copy_from_slice(row);
        }
        bricks.extend((chunk.refined()).map(|(at, brick)| (index(at.index()), brick.clone())));
    }
    Ground {
        solids: Solids::Cells(solids),
        bricks,
    }
}

/// Turns the index of a voxel in one of these chunks into its index in the whole cube.
fn place_in(count: usize, chunk: usize) -> impl Fn(usize) -> usize {
    let size = count * SIDE;
    let split =
        |index: usize, side: usize| [index % side, index / side / side, index / side % side];
    let low = split(chunk, count).map(|n| n * SIDE);
    move |local| {
        let [x, y, z] = split(local, SIDE);
        ((low[1] + y) * size + low[2] + z) * size + low[0] + x
    }
}

/// Cuts a cube into chunks. Fails if one of them has too many refined voxels.
pub(super) fn cut(ground: Ground, count: usize, max_refined: usize) -> Result<Vec<Chunk>, String> {
    let Ground { solids, mut bricks } = ground;
    let solids = match solids {
        Solids::Uniform(material) if bricks.is_empty() => {
            return Ok(vec![Chunk::uniform(material); count.pow(3)]);
        }
        Solids::Uniform(material) => vec![material; (count * SIDE).pow(3)],
        Solids::Cells(cells) => cells,
    };
    let mut chunks = vec![];
    let mut cells = vec![MaterialId::AIR; LocalPos::COUNT];
    for number in 0..count.pow(3) {
        let index = place_in(count, number);
        let own: Vec<_> = match count {
            1 => std::mem::take(&mut bricks).into_iter().collect(),
            _ => (0..LocalPos::COUNT)
                .filter_map(|local| Some((local, bricks.remove(&index(local))?)))
                .collect(),
        };
        if own.len() > max_refined {
            return Err(too_many_refined(max_refined));
        }
        let own = own.into_iter().map(|(local, brick)| {
            let local = LocalPos::from_index(local).expect("it is in the chunk");
            (local, brick)
        });
        chunks.push(match count {
            1 => Chunk::from_parts(&solids, own),
            _ => {
                for (local, row) in cells.as_chunks_mut::<SIDE>().0.iter_mut().enumerate() {
                    row.copy_from_slice(&solids[index(local * SIDE)..][..SIDE]);
                }
                Chunk::from_parts(&cells, own)
            }
        });
    }
    Ok(chunks)
}
