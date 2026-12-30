//! One chunk of 32 x 32 x 32 voxels.

use std::{
    collections::{BTreeMap, HashSet},
    hash::Hasher,
    sync::Arc,
};

use hs_core::{
    hash::{FixedHashMap, FixedHasher},
    pos::{LocalPos, MicroPos},
};

use crate::{bricks::BrickMap, material::MaterialId, packed::PackedGrid};

/// The content of a chunk.
///
/// Copying it copies three pointers. Solid voxels, bricks, and fluid are shared separately, and
/// a later edit duplicates only the part that it changes.
///
/// A loaded chunk can only be changed through its [`Grid`](crate::grid::Grid), so that no change
/// goes unnoticed.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    /// The material of whole voxels, and the parent of refined ones.
    pub(crate) solids: PackedGrid<MaterialId, { LocalPos::COUNT }>,
    /// `None` if no voxel is refined.
    pub(crate) bricks: Option<Arc<BrickMap>>,
    /// The default where there is no fluid.
    pub(crate) fluids: PackedGrid<Fluid, { LocalPos::COUNT }>,
}

/// Everything at one voxel position.
#[derive(Debug, Clone, Copy)]
pub struct Cell<'a> {
    pub solid: Solid<'a>,
    pub fluid: Option<Fluid>,
}

/// The solid content of a voxel, which may be air.
#[derive(Debug, Clone, Copy)]
pub enum Solid<'a> {
    Whole(MaterialId),
    Refined {
        /// What the voxel was made of when it was refined. Its state belongs to this material.
        parent: MaterialId,
        brick: &'a Brick,
    },
}

impl Solid<'_> {
    /// The material of the voxel as a whole: for a refined voxel, its parent.
    pub fn material(self) -> MaterialId {
        match self {
            Self::Whole(material) => material,
            Self::Refined { parent, .. } => parent,
        }
    }
}

/// A substance that can share a voxel with solids, such as a liquid or a gas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Fluid {
    /// Air means that there is no fluid.
    pub material: MaterialId,
    /// Whatever the mod that owns the material stores here, such as level and direction.
    pub state: u8,
}

/// The 16 x 16 x 16 microvoxels of a refined voxel. Copies share memory until one is changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Brick {
    pub(crate) cells: PackedGrid<MaterialId, { MicroPos::COUNT }>,
}

/// Refining another voxel would exceed the limit for one chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a chunk can hold at most {limit} refined voxels")]
pub struct TooManyRefined {
    pub limit: usize,
}

/// What an edit replaced. Handing it to [`Chunk::restore`] undoes the edit.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Replaced {
    Voxel {
        parent: MaterialId,
        brick: Option<Brick>,
    },
    /// One cell of a voxel that was refined before and after the edit.
    Micro {
        micro: MicroPos,
        material: MaterialId,
    },
    Fluid(Fluid),
}

impl Brick {
    /// See [`Chunk::materials`].
    pub fn materials(&self) -> impl Iterator<Item = MaterialId> {
        self.cells.values().iter().copied()
    }

    /// The material of all microvoxels, if it is the same everywhere.
    pub fn uniform(&self) -> Option<MaterialId> {
        self.cells.uniform_value()
    }

    pub fn filled(material: MaterialId) -> Self {
        Self {
            cells: PackedGrid::uniform(material),
        }
    }

    /// # Panics
    /// If there are not exactly [`MicroPos::COUNT`] cells, in index order.
    pub fn from_cells(cells: &[MaterialId]) -> Self {
        Self {
            cells: PackedGrid::from_cells(cells),
        }
    }

    pub fn get(&self, pos: MicroPos) -> MaterialId {
        self.cells.get(pos.index())
    }

    /// Changes one cell and returns its previous material.
    pub fn set(&mut self, pos: MicroPos, material: MaterialId) -> MaterialId {
        self.cells.set(pos.index(), material)
    }

    /// Writes all cells to `out` in index order.
    ///
    /// # Panics
    /// If `out` does not have exactly [`MicroPos::COUNT`] places.
    pub fn read(&self, out: &mut [MaterialId]) {
        self.cells.read(out);
    }

    /// Bytes on the heap, whether they are shared or not.
    pub fn memory(&self) -> usize {
        self.cells.memory()
    }

    /// The same for equal bricks, however they are stored.
    fn content_hash(&self) -> u64 {
        let mut cells = [MaterialId::AIR; MicroPos::COUNT];
        self.read(&mut cells);
        let mut hasher = FixedHasher::default();
        for four in cells.as_chunks::<4>().0 {
            let word = four.iter().fold(0, |word, m| word << 16 | u64::from(m.0));
            hasher.write_u64(word);
        }
        hasher.finish()
    }
}

impl Chunk {
    /// A chunk filled with one material, or with air.
    pub fn uniform(material: MaterialId) -> Self {
        Self {
            solids: PackedGrid::uniform(material),
            bricks: None,
            fluids: PackedGrid::uniform(Fluid::default()),
        }
    }

    /// # Panics
    /// If there are not exactly [`LocalPos::COUNT`] materials, in index order.
    pub fn from_solids(solids: &[MaterialId]) -> Self {
        Self {
            solids: PackedGrid::from_cells(solids),
            ..Self::uniform(MaterialId::AIR)
        }
    }

    /// The same with bricks. Each of them takes the place of a voxel in `solids`, which has its
    /// parent.
    ///
    /// # Panics
    /// If there are not exactly [`LocalPos::COUNT`] materials, in index order.
    pub fn from_parts(
        solids: &[MaterialId],
        bricks: impl IntoIterator<Item = (LocalPos, Brick)>,
    ) -> Self {
        let mut chunk = Self::from_solids(solids);
        for (pos, brick) in bricks {
            let set = chunk.set_brick(pos, solids[pos.index()], brick, LocalPos::COUNT);
            set.expect("there cannot be more than that");
        }
        chunk
    }

    pub fn cell(&self, pos: LocalPos) -> Cell<'_> {
        let material = self.solids.get(pos.index());
        let solid = match self.brick(pos) {
            Some(brick) => Solid::Refined {
                parent: material,
                brick,
            },
            None => Solid::Whole(material),
        };
        let fluid = self.fluids.get(pos.index());
        Cell {
            solid,
            fluid: (fluid != Fluid::default()).then_some(fluid),
        }
    }

    /// Writes the material of every voxel to `out` in index order. Refined voxels show their
    /// parent, and [`Self::refined`] has the rest.
    ///
    /// # Panics
    /// If `out` does not have exactly [`LocalPos::COUNT`] places.
    pub fn read_solids(&self, out: &mut [MaterialId]) {
        self.solids.read(out);
    }

    /// All refined voxels in index order.
    pub fn refined(&self) -> impl Iterator<Item = (LocalPos, &Brick)> {
        self.bricks.iter().flat_map(|bricks| bricks.iter())
    }

    /// Every material in here, also those of fluids. May repeat some, and list some that are gone.
    pub fn materials(&self) -> impl Iterator<Item = MaterialId> {
        let solids = self.solids.values().iter().copied();
        let bricks = self.refined().flat_map(|(_, brick)| brick.materials());
        let fluids = self.fluids.values().iter().map(|fluid| fluid.material);
        solids.chain(bricks).chain(fluids)
    }

    /// The material of the whole chunk, if it is the same everywhere. Ignores fluid.
    pub fn uniform_solid(&self) -> Option<MaterialId> {
        self.solids
            .uniform_value()
            .filter(|_| self.bricks.is_none())
    }

    /// Whether both have the same solid voxels, refined or not. Ignores fluid.
    pub fn same_solids(&self, other: &Self) -> bool {
        match (self.uniform_solid(), other.uniform_solid()) {
            (Some(own), Some(other)) => own == other,
            _ => self.solids == other.solids && self.bricks == other.bricks,
        }
    }

    /// The first voxel, by index, whose solid content is not the same. Ignores fluid.
    pub fn first_difference(&self, other: &Self) -> Option<LocalPos> {
        if self.same_solids(other) {
            return None;
        }
        let places = (0..LocalPos::COUNT).filter_map(LocalPos::from_index);
        let mut places = places.filter(|at| {
            self.solids.get(at.index()) != other.solids.get(at.index())
                || self.brick(*at) != other.brick(*at)
        });
        places.next()
    }

    /// Replaces materials wherever they are, also in bricks and in fluids. Those that are not in
    /// `new` stay. Air must not be in there.
    pub fn replace_materials(&mut self, new: &BTreeMap<MaterialId, MaterialId>) {
        if !self.materials().any(|material| new.contains_key(&material)) {
            return;
        }
        let of = |material| new.get(&material).copied().unwrap_or(material);
        let mut solids = vec![MaterialId::AIR; LocalPos::COUNT];
        self.read_solids(&mut solids);
        for material in &mut solids {
            *material = of(*material);
        }
        let bricks = self.refined().map(|(pos, brick)| {
            let mut cells = [MaterialId::AIR; MicroPos::COUNT];
            brick.read(&mut cells);
            (pos, Brick::from_cells(&cells.map(of)))
        });
        let mut chunk = Self::from_parts(&solids, bricks);
        let mut fluids = vec![Fluid::default(); LocalPos::COUNT];
        self.fluids.read(&mut fluids);
        for fluid in &mut fluids {
            fluid.material = of(fluid.material);
        }
        chunk.fluids = PackedGrid::from_cells(&fluids);
        *self = chunk;
    }

    /// Uses as little memory as possible without changing the content.
    ///
    /// This takes a while. Do it in the background with a copy of the chunk.
    pub fn compact(&mut self) {
        self.solids.compact();
        self.fluids.compact();
        let Some(bricks) = &mut self.bricks else {
            return;
        };
        let bricks = Arc::make_mut(bricks);
        bricks.compact();
        let mut known: FixedHashMap<u64, Brick> = FixedHashMap::default();
        for brick in bricks.bricks_mut() {
            brick.cells.compact();
            let first = known
                .entry(brick.content_hash())
                .or_insert_with(|| brick.clone());
            // Different bricks can have the same hash.
            if first == brick {
                *brick = first.clone();
            }
        }
    }

    /// Bytes on the heap. Bricks that share memory within this chunk count once.
    pub fn memory(&self) -> usize {
        let mut seen = HashSet::new();
        let bricks: usize = self
            .refined()
            .filter(|(_, brick)| brick.cells.address().is_none_or(|a| seen.insert(a)))
            .map(|(_, brick)| brick.memory())
            .sum();
        self.solids.memory()
            + self.fluids.memory()
            + self.bricks.as_ref().map_or(0, |bricks| bricks.memory())
            + bricks
    }

    /// Replaces a voxel. Returns `None` if that changed nothing.
    pub(crate) fn set(&mut self, pos: LocalPos, material: MaterialId) -> Option<Replaced> {
        let mut brick = None;
        if self.brick(pos).is_some() {
            let bricks = self.bricks_mut();
            brick = bricks.remove(pos);
            if bricks.len() == 0 {
                self.bricks = None;
            }
        }
        let parent = self.solids.set(pos.index(), material);
        (parent != material || brick.is_some()).then_some(Replaced::Voxel { parent, brick })
    }

    /// Changes one microvoxel, and refines or unrefines its voxel as needed.
    pub(crate) fn set_micro(
        &mut self,
        pos: LocalPos,
        micro: MicroPos,
        material: MaterialId,
        limit: usize,
    ) -> Result<Option<Replaced>, TooManyRefined> {
        let Some(brick) = self.brick(pos) else {
            let parent = self.solids.get(pos.index());
            let mut brick = Brick::filled(parent);
            brick.set(micro, material);
            return self.set_brick(pos, parent, brick, limit);
        };
        if brick.get(micro) == material {
            return Ok(None);
        }
        let brick = self.bricks_mut().get_mut(pos).expect("it was just there");
        let old = brick.set(micro, material);
        let Some(whole) = brick.uniform() else {
            return Ok(Some(Replaced::Micro {
                micro,
                material: old,
            }));
        };
        let mut replaced = self.set(pos, whole);
        if let Some(Replaced::Voxel {
            brick: Some(brick), ..
        }) = &mut replaced
        {
            brick.set(micro, old);
        }
        Ok(replaced)
    }

    /// Replaces a voxel by a refined one. A brick of only one material becomes a whole voxel.
    pub(crate) fn set_brick(
        &mut self,
        pos: LocalPos,
        parent: MaterialId,
        brick: Brick,
        limit: usize,
    ) -> Result<Option<Replaced>, TooManyRefined> {
        if let Some(whole) = brick.uniform() {
            return Ok(self.set(pos, whole));
        }
        let old = self.brick(pos);
        if old.is_none() && self.refined_count() >= limit {
            return Err(TooManyRefined { limit });
        }
        let same = old == Some(&brick);
        let brick = if same {
            old.cloned()
        } else {
            self.bricks_mut().insert(pos, brick)
        };
        let old_parent = self.solids.set(pos.index(), parent);
        Ok((old_parent != parent || !same).then_some(Replaced::Voxel {
            parent: old_parent,
            brick,
        }))
    }

    /// Changes the fluid at a voxel. Returns `None` if that changed nothing.
    pub(crate) fn set_fluid(&mut self, pos: LocalPos, fluid: Option<Fluid>) -> Option<Replaced> {
        let fluid = fluid
            .filter(|fluid| fluid.material != MaterialId::AIR)
            .unwrap_or_default();
        let old = self.fluids.set(pos.index(), fluid);
        (old != fluid).then_some(Replaced::Fluid(old))
    }

    /// Undoes the last edit of a voxel. To undo several, go backwards.
    pub(crate) fn restore(&mut self, pos: LocalPos, replaced: Replaced) {
        // Before the edit, the chunk was within its limit.
        const NO_LIMIT: usize = LocalPos::COUNT;
        let result = match replaced {
            Replaced::Voxel {
                parent,
                brick: None,
            } => Ok(self.set(pos, parent)),
            Replaced::Voxel {
                parent,
                brick: Some(brick),
            } => self.set_brick(pos, parent, brick, NO_LIMIT),
            Replaced::Micro { micro, material } => self.set_micro(pos, micro, material, NO_LIMIT),
            Replaced::Fluid(fluid) => Ok(self.set_fluid(pos, Some(fluid))),
        };
        debug_assert!(
            matches!(result, Ok(Some(_))),
            "there was nothing to restore"
        );
    }

    fn brick(&self, pos: LocalPos) -> Option<&Brick> {
        self.bricks.as_ref()?.get(pos)
    }

    pub(crate) fn bricks_mut(&mut self) -> &mut BrickMap {
        Arc::make_mut(self.bricks.get_or_insert_default())
    }

    fn refined_count(&self) -> usize {
        self.bricks.as_ref().map_or(0, |bricks| bricks.len())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hs_core::rng::Seed;
    use proptest::prelude::*;

    use super::*;

    const AIR: MaterialId = MaterialId::AIR;
    const GRANITE: MaterialId = MaterialId(1);
    const OAK: MaterialId = MaterialId(2);
    const WATER: MaterialId = MaterialId(3);
    const NO_LIMIT: usize = LocalPos::COUNT;

    fn at(index: usize) -> LocalPos {
        LocalPos::from_index(index).unwrap()
    }

    fn micro(index: usize) -> MicroPos {
        MicroPos::from_index(index).unwrap()
    }

    /// Granite with one cell of oak.
    fn almost_granite() -> Brick {
        let mut brick = Brick::filled(GRANITE);
        brick.set(micro(9), OAK);
        brick
    }

    #[test]
    fn a_new_chunk_is_the_same_everywhere_and_takes_no_memory() {
        let chunk = Chunk::uniform(GRANITE);
        for index in [0, 1000, LocalPos::COUNT - 1] {
            let cell = chunk.cell(at(index));
            assert!(matches!(cell.solid, Solid::Whole(GRANITE)));
            assert_eq!(cell.fluid, None);
        }
        assert_eq!(chunk.uniform_solid(), Some(GRANITE));
        assert_eq!(chunk.memory(), 0);
    }

    #[test]
    fn solids_come_back_in_index_order() {
        let solids: Vec<_> = (0..LocalPos::COUNT)
            .map(|index| MaterialId((index % 700) as u16))
            .collect();
        let chunk = Chunk::from_solids(&solids);
        let mut read = vec![AIR; LocalPos::COUNT];
        chunk.read_solids(&mut read);
        assert_eq!(read, solids);
        assert_eq!(chunk.cell(at(699)).solid.material(), MaterialId(699));
        assert_eq!(chunk.uniform_solid(), None);
    }

    #[test]
    fn replacing_materials_reaches_every_cell() {
        let mut rng = Seed(4).at(5, 6, 7);
        let mut becomes_whole = 0;
        for _ in 0..50 {
            let mut any = |most: u32| MaterialId(rng.below(most) as u16);
            let new = (0..3).map(|_| (any(5), any(5)));
            let new: BTreeMap<_, _> = new.filter(|(a, b)| *a != AIR && *b != AIR).collect();
            let of = |material| *new.get(&material).unwrap_or(&material);
            let solids: Vec<_> = (0..LocalPos::COUNT).map(|_| any(4)).collect();
            let mut chunk = Chunk::from_solids(&solids);
            for index in 0..20 {
                let two = [any(5), any(5)];
                let cells: Vec<_> = (0..MicroPos::COUNT)
                    .map(|cell| two[cell * (index + 1) / MicroPos::COUNT % 2])
                    .collect();
                let brick = Brick::from_cells(&cells);
                let parent = any(5);
                (chunk.set_brick(at(index * 7), parent, brick, NO_LIMIT)).unwrap();
                let fluid = Fluid {
                    material: any(5),
                    state: index as u8,
                };
                chunk.set_fluid(at(index * 5), Some(fluid));
            }
            let before = chunk.clone();
            chunk.replace_materials(&new);
            for index in 0..LocalPos::COUNT {
                let [old, now] = [&before, &chunk].map(|chunk| chunk.cell(at(index)));
                let fluid = old.fluid.map(|fluid| Fluid {
                    material: of(fluid.material),
                    ..fluid
                });
                assert_eq!(now.fluid, fluid);
                match (old.solid, now.solid) {
                    (Solid::Whole(old), Solid::Whole(now)) => assert_eq!(now, of(old)),
                    (Solid::Refined { brick, .. }, Solid::Whole(now)) => {
                        assert!((0..MicroPos::COUNT).all(|at| of(brick.get(micro(at))) == now));
                        becomes_whole += 1;
                    }
                    (
                        Solid::Refined { parent, brick },
                        Solid::Refined {
                            parent: now,
                            brick: new,
                        },
                    ) => {
                        assert_eq!(now, of(parent));
                        let cells = (0..MicroPos::COUNT).map(micro);
                        let mut cells = cells.map(|cell| (of(brick.get(cell)), new.get(cell)));
                        assert!(cells.all(|(old, now)| old == now));
                    }
                    _ => panic!("a voxel cannot become a refined one"),
                }
            }
        }
        assert!(becomes_whole > 20);
    }

    #[test]
    fn chunks_with_the_same_solids_can_differ_in_fluid_only() {
        let mut solids = vec![GRANITE; LocalPos::COUNT];
        let same = |a: &Chunk, b: &Chunk| {
            assert_eq!(a.same_solids(b), b.same_solids(a));
            a.same_solids(b)
        };
        let granite = Chunk::uniform(GRANITE);
        assert!(same(&granite, &Chunk::from_solids(&solids)));
        assert!(!same(&granite, &Chunk::uniform(OAK)));
        solids[LocalPos::COUNT - 1] = OAK;
        let mixed = Chunk::from_solids(&solids);
        assert!(!same(&granite, &mixed));
        assert!(same(&mixed, &Chunk::from_solids(&solids)));

        let water = Fluid {
            material: WATER,
            state: 0,
        };
        let mut wet = granite.clone();
        wet.set_fluid(at(3), Some(water));
        assert!(same(&granite, &wet) && granite != wet);
        let mut carved = granite.clone();
        carved.set_micro(at(5), micro(7), AIR, NO_LIMIT).unwrap();
        assert!(!same(&granite, &carved));
        assert!(same(&carved, &carved.clone()));
    }

    #[test]
    fn carving_refines_a_voxel_and_keeps_its_material_as_parent() {
        let mut chunk = Chunk::uniform(GRANITE);
        assert_eq!(
            chunk
                .set_micro(at(5), micro(7), AIR, NO_LIMIT)
                .map(|old| old.is_some()),
            Ok(true)
        );
        let Solid::Refined { parent, brick } = chunk.cell(at(5)).solid else {
            panic!("not refined");
        };
        assert_eq!(parent, GRANITE);
        assert_eq!((brick.get(micro(7)), brick.get(micro(8))), (AIR, GRANITE));
        assert!(matches!(chunk.cell(at(6)).solid, Solid::Whole(GRANITE)));
        assert_eq!(chunk.uniform_solid(), None);
        assert_eq!(chunk.refined().count(), 1);
    }

    #[test]
    fn the_parent_stays_even_if_none_of_it_is_left() {
        let mut chunk = Chunk::uniform(GRANITE);
        for index in 0..MicroPos::COUNT {
            let material = if index % 2 == 0 { AIR } else { OAK };
            chunk
                .set_micro(at(0), micro(index), material, NO_LIMIT)
                .unwrap();
        }
        let solid = chunk.cell(at(0)).solid;
        assert!(matches!(solid, Solid::Refined { .. }));
        assert_eq!(solid.material(), GRANITE);
    }

    #[test]
    fn a_voxel_of_one_material_becomes_normal_again() {
        for end in [AIR, OAK, GRANITE] {
            let mut chunk = Chunk::uniform(GRANITE);
            chunk.set_micro(at(5), micro(0), WATER, NO_LIMIT).unwrap();
            for index in (0..MicroPos::COUNT).rev() {
                assert!(matches!(chunk.cell(at(5)).solid, Solid::Refined { .. }));
                chunk.set_micro(at(5), micro(index), end, NO_LIMIT).unwrap();
            }
            assert!(matches!(chunk.cell(at(5)).solid, Solid::Whole(m) if m == end));
            assert_eq!(chunk.refined().count(), 0);
        }
    }

    #[test]
    fn a_voxel_that_once_mixed_many_materials_becomes_normal_again() {
        let cells: Vec<_> = (0..MicroPos::COUNT)
            .map(|index| MaterialId((index % 1000) as u16))
            .collect();
        let mut chunk = Chunk::uniform(GRANITE);
        let brick = Brick::from_cells(&cells);
        chunk.set_brick(at(5), GRANITE, brick, NO_LIMIT).unwrap();
        for index in 0..MicroPos::COUNT {
            chunk.set_micro(at(5), micro(index), OAK, NO_LIMIT).unwrap();
        }
        assert!(matches!(chunk.cell(at(5)).solid, Solid::Whole(OAK)));
    }

    #[test]
    fn a_brick_of_one_material_is_stored_as_a_normal_voxel() {
        let mut chunk = Chunk::uniform(GRANITE);
        let brick = Brick::filled(OAK);
        assert_eq!(
            chunk
                .set_brick(at(5), GRANITE, brick.clone(), 0)
                .map(|old| old.is_some()),
            Ok(true)
        );
        assert!(matches!(chunk.cell(at(5)).solid, Solid::Whole(OAK)));
        assert_eq!(
            chunk
                .set_brick(at(5), GRANITE, brick, 0)
                .map(|old| old.is_some()),
            Ok(false)
        );
    }

    #[test]
    fn replacing_the_whole_voxel_discards_its_brick() {
        let mut chunk = Chunk::uniform(GRANITE);
        chunk.set_micro(at(5), micro(7), AIR, NO_LIMIT).unwrap();
        // The parent already is granite, but the voxel is not whole.
        assert!(chunk.set(at(5), GRANITE).is_some());
        assert!(matches!(chunk.cell(at(5)).solid, Solid::Whole(GRANITE)));
        assert_eq!(chunk.uniform_solid(), Some(GRANITE));
    }

    #[test]
    fn edits_that_change_nothing_say_so_and_copy_nothing() {
        let mut chunk = Chunk::uniform(GRANITE);
        chunk
            .set_brick(at(5), GRANITE, almost_granite(), NO_LIMIT)
            .unwrap();
        chunk.set_fluid(
            at(1),
            Some(Fluid {
                material: WATER,
                state: 7,
            }),
        );
        let copy = chunk.clone();
        assert!(chunk.set(at(6), GRANITE).is_none());
        assert_eq!(
            chunk
                .set_micro(at(5), micro(9), OAK, NO_LIMIT)
                .map(|old| old.is_some()),
            Ok(false)
        );
        assert_eq!(
            chunk
                .set_micro(at(6), micro(9), GRANITE, 1)
                .map(|old| old.is_some()),
            Ok(false)
        );
        let again = almost_granite();
        assert_eq!(
            chunk
                .set_brick(at(5), GRANITE, again, NO_LIMIT)
                .map(|old| old.is_some()),
            Ok(false)
        );
        assert!(
            chunk
                .set_fluid(
                    at(1),
                    Some(Fluid {
                        material: WATER,
                        state: 7
                    })
                )
                .is_none()
        );
        assert!(chunk.set_fluid(at(2), None).is_none());
        assert!(Arc::ptr_eq(
            chunk.bricks.as_ref().unwrap(),
            copy.bricks.as_ref().unwrap()
        ));
        // A different parent alone is a change, because state belongs to the parent.
        assert_eq!(
            chunk
                .set_brick(at(5), OAK, almost_granite(), NO_LIMIT)
                .map(|old| old.is_some()),
            Ok(true)
        );
        assert_eq!(chunk.cell(at(5)).solid.material(), OAK);
    }

    #[test]
    fn refining_beyond_the_limit_fails_and_changes_nothing() {
        let mut chunk = Chunk::uniform(GRANITE);
        chunk.set_micro(at(0), micro(0), AIR, 2).unwrap();
        chunk.set_micro(at(1), micro(0), AIR, 2).unwrap();
        let before = chunk.clone();
        let error = TooManyRefined { limit: 2 };
        assert_eq!(chunk.set_micro(at(2), micro(0), AIR, 2), Err(error));
        assert_eq!(
            chunk.set_brick(at(2), GRANITE, almost_granite(), 2),
            Err(error)
        );
        assert_eq!(chunk, before);

        // Voxels that are refined already can still change, and undoing one makes room.
        assert_eq!(
            chunk
                .set_micro(at(1), micro(1), AIR, 2)
                .map(|old| old.is_some()),
            Ok(true)
        );
        assert_eq!(
            chunk
                .set_brick(at(1), OAK, almost_granite(), 2)
                .map(|old| old.is_some()),
            Ok(true)
        );
        chunk.set(at(0), GRANITE);
        assert_eq!(
            chunk
                .set_micro(at(2), micro(0), AIR, 2)
                .map(|old| old.is_some()),
            Ok(true)
        );
    }

    #[test]
    fn fluid_shares_a_voxel_with_solids() {
        let water = Fluid {
            material: WATER,
            state: 200,
        };
        let mut chunk = Chunk::uniform(GRANITE);
        chunk.set_micro(at(5), micro(7), AIR, NO_LIMIT).unwrap();
        assert!(chunk.set_fluid(at(5), Some(water)).is_some());
        let cell = chunk.cell(at(5));
        assert_eq!(cell.fluid, Some(water));
        assert!(matches!(cell.solid, Solid::Refined { .. }));
        assert_eq!(chunk.cell(at(6)).fluid, None);
        assert!(chunk.set_fluid(at(5), None).is_some());
        assert_eq!(chunk.cell(at(5)).fluid, None);
    }

    #[test]
    fn a_fluid_made_of_air_is_no_fluid() {
        let mut chunk = Chunk::uniform(AIR);
        let nothing = Fluid {
            material: AIR,
            state: 3,
        };
        assert!(chunk.set_fluid(at(5), Some(nothing)).is_none());
        assert_eq!(chunk.cell(at(5)).fluid, None);
        assert_eq!(chunk, Chunk::uniform(AIR));
    }

    #[test]
    fn an_edit_copies_only_the_part_it_changes() {
        let mut chunk = Chunk::uniform(GRANITE);
        chunk
            .set_brick(at(5), GRANITE, almost_granite(), NO_LIMIT)
            .unwrap();
        let copy = chunk.clone();
        chunk.set_fluid(
            at(1),
            Some(Fluid {
                material: WATER,
                state: 0,
            }),
        );
        chunk.set(at(9), OAK);
        assert!(Arc::ptr_eq(
            chunk.bricks.as_ref().unwrap(),
            copy.bricks.as_ref().unwrap()
        ));
        assert_eq!(copy.cell(at(1)).fluid, None);
        assert_eq!(copy.cell(at(9)).solid.material(), GRANITE);
    }

    #[test]
    fn a_brick_of_two_materials_takes_about_512_bytes() {
        let brick = almost_granite();
        assert!((512..540).contains(&brick.memory()), "{}", brick.memory());
    }

    #[test]
    fn equal_bricks_share_memory_when_stamped_or_compacted() {
        let mut stamped = Chunk::uniform(GRANITE);
        let mut carved = Chunk::uniform(GRANITE);
        let brick = almost_granite();
        for index in 0..100 {
            stamped
                .set_brick(at(index), GRANITE, brick.clone(), NO_LIMIT)
                .unwrap();
            carved
                .set_micro(at(index), micro(9), OAK, NO_LIMIT)
                .unwrap();
        }
        assert_eq!(stamped, carved);
        assert!(stamped.memory() < 5_000, "{}", stamped.memory());
        assert!(carved.memory() > 50_000, "{}", carved.memory());
        carved.compact();
        assert_eq!(stamped, carved);
        assert_eq!(stamped.memory(), carved.memory());

        // Sharing is invisible: changing one leaves the others alone.
        carved.set_micro(at(3), micro(10), AIR, NO_LIMIT).unwrap();
        let Solid::Refined { brick: other, .. } = carved.cell(at(4)).solid else {
            panic!("not refined");
        };
        assert_eq!(other.get(micro(10)), GRANITE);
    }

    /// The same rules on plain arrays, as simple as possible.
    #[derive(Clone)]
    struct Model {
        solids: Vec<MaterialId>,
        refined: BTreeMap<usize, Vec<MaterialId>>,
        fluids: Vec<Option<Fluid>>,
    }

    const LIMIT: usize = 3;

    impl Model {
        fn set(&mut self, voxel: usize, material: MaterialId) {
            self.solids[voxel] = material;
            self.refined.remove(&voxel);
        }

        fn set_cells(&mut self, voxel: usize, parent: MaterialId, cells: Vec<MaterialId>) -> bool {
            if cells.iter().all(|m| *m == cells[0]) {
                self.set(voxel, cells[0]);
            } else if self.refined.len() == LIMIT && !self.refined.contains_key(&voxel) {
                return false;
            } else {
                self.solids[voxel] = parent;
                self.refined.insert(voxel, cells);
            }
            true
        }

        fn cells(&self, voxel: usize) -> Vec<MaterialId> {
            let whole = || vec![self.solids[voxel]; MicroPos::COUNT];
            self.refined.get(&voxel).cloned().unwrap_or_else(whole)
        }

        fn check(&self, chunk: &Chunk) {
            for index in 0..LocalPos::COUNT {
                let cell = chunk.cell(at(index));
                assert_eq!(cell.solid.material(), self.solids[index], "voxel {index}");
                assert_eq!(cell.fluid, self.fluids[index], "voxel {index}");
                match cell.solid {
                    Solid::Whole(_) => assert!(!self.refined.contains_key(&index)),
                    Solid::Refined { brick, .. } => {
                        let mut cells = vec![AIR; MicroPos::COUNT];
                        brick.read(&mut cells);
                        assert_eq!(cells, self.refined[&index], "voxel {index}");
                    }
                }
            }
            let refined: Vec<_> = chunk.refined().map(|(pos, _)| pos.index()).collect();
            assert_eq!(refined, self.refined.keys().copied().collect::<Vec<_>>());
        }
    }

    #[derive(Debug, Clone)]
    enum Op {
        Set(usize, MaterialId),
        SetMicro(usize, usize, MaterialId),
        /// A brick of one material with a single different cell.
        Stamp(usize, MaterialId, MaterialId, usize, MaterialId),
        SetFluid(usize, Option<Fluid>),
        Snapshot,
        Restore,
        Compact,
    }

    /// Few places and materials, so that edits meet each other all the time.
    fn op() -> impl Strategy<Value = Op> {
        let voxel = || prop::sample::select(vec![0usize, 1, 31, 32, 1024, 20_000, 32_767]);
        let cell = || prop::sample::select(vec![0usize, 17, 4095]);
        let material = || (0u16..4).prop_map(MaterialId);
        let fluid = (1u16..3, 0u8..3).prop_map(|(material, state)| Fluid {
            material: MaterialId(material),
            state,
        });
        prop_oneof![
            4 => (voxel(), material()).prop_map(|(v, m)| Op::Set(v, m)),
            12 => (voxel(), cell(), material()).prop_map(|(v, c, m)| Op::SetMicro(v, c, m)),
            4 => (voxel(), material(), material(), cell(), material())
                .prop_map(|(v, p, base, c, m)| Op::Stamp(v, p, base, c, m)),
            4 => (voxel(), prop::option::of(fluid)).prop_map(|(v, f)| Op::SetFluid(v, f)),
            1 => Just(Op::Snapshot),
            1 => Just(Op::Restore),
            1 => Just(Op::Compact),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]
        #[test]
        fn behaves_like_plain_arrays(ops in prop::collection::vec(op(), 0..200)) {
            let mut chunk = Chunk::uniform(AIR);
            let mut model = Model {
                solids: vec![AIR; LocalPos::COUNT],
                refined: BTreeMap::new(),
                fluids: vec![None; LocalPos::COUNT],
            };
            let mut saved = (chunk.clone(), model.clone());
            for op in ops {
                let state = |model: &Model, v: usize| (model.solids[v], model.cells(v), model.refined.contains_key(&v));
                match op {
                    Op::Set(voxel, material) => {
                        let before = state(&model, voxel);
                        model.set(voxel, material);
                        let changed = chunk.set(at(voxel), material);
                        prop_assert_eq!(changed.is_some(), state(&model, voxel) != before);
                    }
                    Op::SetMicro(voxel, cell, material) => {
                        let before = state(&model, voxel);
                        let mut cells = model.cells(voxel);
                        cells[cell] = material;
                        let accepted = model.set_cells(voxel, before.0, cells);
                        let changed = chunk.set_micro(at(voxel), micro(cell), material, LIMIT);
                        prop_assert_eq!(changed.is_ok(), accepted);
                        prop_assert_eq!(matches!(changed, Ok(Some(_))), state(&model, voxel) != before);
                    }
                    Op::Stamp(voxel, parent, base, cell, material) => {
                        let before = state(&model, voxel);
                        let mut cells = vec![base; MicroPos::COUNT];
                        cells[cell] = material;
                        let brick = Brick::from_cells(&cells);
                        let accepted = model.set_cells(voxel, parent, cells);
                        let changed = chunk.set_brick(at(voxel), parent, brick, LIMIT);
                        prop_assert_eq!(changed.is_ok(), accepted);
                        prop_assert_eq!(matches!(changed, Ok(Some(_))), state(&model, voxel) != before);
                    }
                    Op::SetFluid(voxel, fluid) => {
                        let old = std::mem::replace(&mut model.fluids[voxel], fluid);
                        prop_assert_eq!(chunk.set_fluid(at(voxel), fluid).is_some(), old != fluid);
                    }
                    Op::Snapshot => saved = (chunk.clone(), model.clone()),
                    Op::Restore => (chunk, model) = saved.clone(),
                    Op::Compact => {
                        chunk.compact();
                    }
                }
            }
            model.check(&chunk);
            saved.1.check(&saved.0);
        }
    }
}
