//! Chunks as bytes, for sending and saving.
//!
//! Bytes may come from anywhere. Reading them checks everything that the rest of this crate relies
//! on, and needs no more memory than the largest chunk that the world allows.

use hs_core::{
    hash::FixedHashMap,
    pos::{ChunkPos, InSpace, LocalPos, MicroPos},
};
use zstd::bulk::{Compressor, Decompressor};

use crate::{
    chunk::{Brick, Cell, Chunk, Fluid, Solid},
    grid::{BadChunk, Edit, EditError, Rules},
    material::MaterialId,
    packed::PackedGrid,
};

/// The bytes are not what they should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("damaged chunk data: {0}")]
pub struct BadData(pub(crate) &'static str);

/// The complete content of some voxels in one chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    cells: Vec<PatchCell>,
}

#[derive(Debug, Clone, PartialEq)]
struct PatchCell {
    pos: LocalPos,
    /// The parent, if there is a brick.
    material: MaterialId,
    brick: Option<Brick>,
    fluid: Option<Fluid>,
}

/// Turns chunks into bytes and back. Keep one around, because it reuses its working memory.
pub struct Codec {
    rules: Rules,
    compressor: Compressor<'static>,
    decompressor: Decompressor<'static>,
    plain: Vec<u8>,
}

/// The first byte says how the rest is stored.
const PLAIN: u8 = 0;
const COMPRESSED: u8 = 1;

const TOO_MANY: BadData = BadData("too many refined voxels");

/// Compressing less than this does not pay off.
const MIN_COMPRESSED: usize = 64;

impl Codec {
    /// Refuses everything that breaks these rules.
    pub fn new(rules: Rules) -> Self {
        const FASTEST: i32 = 1;
        Self {
            rules,
            compressor: Compressor::new(FASTEST).expect("not enough memory"),
            decompressor: Decompressor::new().expect("not enough memory"),
            plain: Vec::new(),
        }
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    pub fn write_chunk(&mut self, chunk: &Chunk) -> Vec<u8> {
        self.pack(|out| write_plain_chunk(chunk, out))
    }

    pub fn read_chunk(&mut self, bytes: &[u8]) -> Result<Chunk, BadData> {
        let max_refined = self.rules.max_refined;
        let chunk = self.unpack(bytes, |plain| read_plain_chunk(plain, max_refined))?;
        self.rules.check(&chunk).map_err(|error| match error {
            BadChunk::TooManyRefined(_) => TOO_MANY,
            BadChunk::UnknownMaterial(_) => BadData("a material is unknown"),
        })?;
        Ok(chunk)
    }

    /// Writes what some voxels of the chunk contain now. They have to be sorted, without
    /// repetitions.
    pub fn write_patch(&mut self, chunk: &Chunk, voxels: &[LocalPos]) -> Vec<u8> {
        self.pack(|out| write_plain_patch(chunk, voxels, out))
    }

    /// Whether the materials are known is checked when it is [applied](Edit::apply).
    pub fn read_patch(&mut self, bytes: &[u8]) -> Result<Patch, BadData> {
        let max_refined = self.rules.max_refined;
        self.unpack(bytes, |plain| read_plain_patch(plain, max_refined))
    }

    /// More than any chunk or patch within the limit needs.
    fn max_plain(&self) -> usize {
        LocalPos::COUNT * 16 + self.rules.max_refined * (MicroPos::COUNT * 2 + 16)
    }

    fn pack(&mut self, write: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        self.plain.clear();
        self.plain.push(PLAIN);
        write(&mut self.plain);
        let plain = &self.plain[1..];
        debug_assert!(plain.len() <= self.max_plain());
        if plain.len() >= MIN_COMPRESSED {
            let small = self.compressor.compress(plain);
            let small = small.expect("the output grows as needed");
            if small.len() + 4 < plain.len() {
                let mut out = Vec::with_capacity(small.len() + 5);
                out.push(COMPRESSED);
                out.extend((plain.len() as u32).to_le_bytes());
                out.extend(small);
                return out;
            }
        }
        self.plain.clone()
    }

    fn unpack<T>(
        &mut self,
        bytes: &[u8],
        read: impl FnOnce(&[u8]) -> Result<T, BadData>,
    ) -> Result<T, BadData> {
        let mut reader = Reader(bytes);
        match reader.byte()? {
            PLAIN => read(reader.0),
            COMPRESSED => {
                let length = u32::from_le_bytes(reader.array()?) as usize;
                if length > self.max_plain() {
                    return Err(BadData("it is too large"));
                }
                let plain = self.decompressor.decompress(reader.0, length);
                let plain = plain.map_err(|_| BadData("it cannot be decompressed"))?;
                read(&plain)
            }
            _ => Err(BadData("unknown kind of compression")),
        }
    }
}

impl Edit<'_> {
    /// Gives every voxel in the patch the content that it has there.
    pub fn apply(&mut self, at: InSpace<ChunkPos>, patch: &Patch) -> Result<(), EditError> {
        // Whole voxels come first, so that there are never more refined ones than in the end.
        let whole = patch.cells.iter().filter(|cell| cell.brick.is_none());
        let refined = patch.cells.iter().filter(|cell| cell.brick.is_some());
        for cell in whole.chain(refined) {
            let pos = InSpace {
                space: at.space,
                pos: at.pos.voxel(cell.pos),
            };
            let solid = match &cell.brick {
                Some(brick) => Solid::Refined {
                    parent: cell.material,
                    brick,
                },
                None => Solid::Whole(cell.material),
            };
            let fluid = cell.fluid;
            self.copy(pos, Cell { solid, fluid })?;
        }
        Ok(())
    }
}

/// Takes bytes from the front.
pub(crate) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    pub fn take(&mut self, count: usize) -> Result<&'a [u8], BadData> {
        let split = self.0.split_at_checked(count);
        let (taken, rest) = split.ok_or(BadData("it ends too early"))?;
        self.0 = rest;
        Ok(taken)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], BadData> {
        let bytes = self.take(N)?;
        Ok(bytes.try_into().expect("exactly this many were taken"))
    }

    pub fn byte(&mut self) -> Result<u8, BadData> {
        self.array().map(|[byte]| byte)
    }

    pub fn number(&mut self) -> Result<u16, BadData> {
        self.array().map(u16::from_le_bytes)
    }

    /// The next voxel in a list that is sorted by position.
    fn voxel_after(&mut self, last: Option<LocalPos>) -> Result<LocalPos, BadData> {
        let index = usize::from(self.number()?);
        let pos = LocalPos::from_index(index).ok_or(BadData("a voxel is outside the chunk"))?;
        if last.is_some_and(|last| pos <= last) {
            return Err(BadData("voxels are out of order"));
        }
        Ok(pos)
    }

    fn brick(&mut self) -> Result<Brick, BadData> {
        let cells = PackedGrid::from_bytes(self)?;
        if cells.uniform_value().is_some() {
            return Err(BadData("a refined voxel has a single material"));
        }
        Ok(Brick { cells })
    }

    fn end(&self) -> Result<(), BadData> {
        match self.0 {
            [] => Ok(()),
            _ => Err(BadData("something is left over")),
        }
    }
}

/// Something that a [`PackedGrid`] can hold, as a fixed number of bytes.
pub(crate) trait Value: Copy + Eq + Ord {
    const BYTES: usize;
    fn write(self, out: &mut Vec<u8>);
    fn read(reader: &mut Reader) -> Result<Self, BadData>;
}

impl Value for MaterialId {
    const BYTES: usize = 2;

    fn write(self, out: &mut Vec<u8>) {
        out.extend(self.0.to_le_bytes());
    }

    fn read(reader: &mut Reader) -> Result<Self, BadData> {
        reader.number().map(Self)
    }
}

impl Value for Fluid {
    const BYTES: usize = 3;

    fn write(self, out: &mut Vec<u8>) {
        self.material.write(out);
        out.push(self.state);
    }

    fn read(reader: &mut Reader) -> Result<Self, BadData> {
        let fluid = Self {
            material: MaterialId::read(reader)?,
            state: reader.byte()?,
        };
        if fluid.material == MaterialId::AIR && fluid != Self::default() {
            return Err(BadData("a fluid made of air has a state"));
        }
        Ok(fluid)
    }
}

/// Solids and fluids of all voxels, then the bricks, then which refined voxel has which brick.
fn write_plain_chunk(chunk: &Chunk, out: &mut Vec<u8>) {
    chunk.solids.to_bytes(out);
    chunk.fluids.to_bytes(out);

    // Bricks that share memory are written once.
    let mut numbers = FixedHashMap::default();
    let mut bricks = Vec::new();
    let mut list = Vec::new();
    for (pos, brick) in chunk.refined() {
        let number = *numbers.entry(brick.cells.address()).or_insert_with(|| {
            bricks.push(brick);
            (bricks.len() - 1) as u16
        });
        list.push((pos, number));
    }
    out.extend((list.len() as u16).to_le_bytes());
    out.extend((bricks.len() as u16).to_le_bytes());
    for brick in bricks {
        brick.cells.to_bytes(out);
    }
    for (pos, number) in list {
        out.extend((pos.index() as u16).to_le_bytes());
        out.extend(number.to_le_bytes());
    }
}

fn read_plain_chunk(bytes: &[u8], max_refined: usize) -> Result<Chunk, BadData> {
    let mut reader = Reader(bytes);
    let mut chunk = Chunk {
        solids: PackedGrid::from_bytes(&mut reader)?,
        bricks: None,
        fluids: PackedGrid::from_bytes(&mut reader)?,
    };
    let refined = usize::from(reader.number()?);
    let different = usize::from(reader.number()?);
    if refined > max_refined {
        return Err(TOO_MANY);
    }
    if different > refined {
        return Err(BadData("more bricks than refined voxels"));
    }
    let bricks = (0..different).map(|_| reader.brick());
    let bricks: Vec<_> = bricks.collect::<Result<_, _>>()?;
    let mut last = None;
    for _ in 0..refined {
        let pos = reader.voxel_after(last)?;
        last = Some(pos);
        let brick = bricks.get(usize::from(reader.number()?));
        let brick = brick.ok_or(BadData("a refined voxel has no brick"))?;
        chunk.bricks_mut().insert(pos, brick.clone());
    }
    reader.end()?;
    Ok(chunk)
}

const HAS_BRICK: u8 = 1;
const HAS_FLUID: u8 = 2;

fn write_plain_patch(chunk: &Chunk, voxels: &[LocalPos], out: &mut Vec<u8>) {
    debug_assert!(voxels.is_sorted_by(|a, b| a < b));
    out.extend((voxels.len() as u16).to_le_bytes());
    for pos in voxels {
        let cell = chunk.cell(*pos);
        let brick = match cell.solid {
            Solid::Whole(_) => None,
            Solid::Refined { brick, .. } => Some(brick),
        };
        let has_brick = if brick.is_some() { HAS_BRICK } else { 0 };
        let has_fluid = if cell.fluid.is_some() { HAS_FLUID } else { 0 };
        out.extend((pos.index() as u16).to_le_bytes());
        out.push(has_brick | has_fluid);
        cell.solid.material().write(out);
        if let Some(fluid) = cell.fluid {
            fluid.write(out);
        }
        if let Some(brick) = brick {
            brick.cells.to_bytes(out);
        }
    }
}

fn read_plain_patch(bytes: &[u8], max_refined: usize) -> Result<Patch, BadData> {
    let mut reader = Reader(bytes);
    let mut cells = Vec::new();
    let mut last = None;
    let mut refined = 0;
    for _ in 0..reader.number()? {
        let pos = reader.voxel_after(last)?;
        last = Some(pos);
        let flags = reader.byte()?;
        if flags & !(HAS_BRICK | HAS_FLUID) != 0 {
            return Err(BadData("a voxel has unknown parts"));
        }
        let material = MaterialId::read(&mut reader)?;
        let fluid = match flags & HAS_FLUID {
            0 => None,
            _ => Some(Fluid::read(&mut reader)?),
        };
        let brick = match flags & HAS_BRICK {
            0 => None,
            _ => Some(reader.brick()?),
        };
        refined += usize::from(brick.is_some());
        if refined > max_refined {
            return Err(TOO_MANY);
        }
        cells.push(PatchCell {
            pos,
            material,
            brick,
            fluid,
        });
    }
    reader.end()?;
    Ok(Patch { cells })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hs_core::{
        pos::SpaceId,
        rng::{Rng, Seed},
    };
    use proptest::prelude::*;

    use super::*;
    use crate::{
        grid::{DEFAULT_MAX_REFINED, Grid},
        material::Materials,
        testing::batch,
    };

    const MAX_REFINED: usize = 50;

    fn at() -> InSpace<ChunkPos> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos: ChunkPos::new(0, 0, 0).unwrap(),
        }
    }

    fn local(index: usize) -> LocalPos {
        LocalPos::from_index(index).unwrap()
    }

    /// Makes some changes of every kind, with up to `kinds` materials.
    fn scribble(edit: &mut Edit, rng: &mut Rng, kinds: u32, count: u32) {
        for _ in 0..count {
            // Few different places, so that some are hit again.
            let index = rng.below(400) as usize * 81;
            let pos = InSpace {
                space: SpaceId::DEFAULT,
                pos: at().pos.voxel(local(index)),
            };
            let material = MaterialId(rng.below(kinds) as u16);
            let micro = MicroPos::from_index(rng.below(4096) as usize).unwrap();
            let state = rng.below(9) as u8;
            // Refining too many voxels fails, which is fine here.
            let _ = match rng.below(4) {
                0 => edit.set(pos, material),
                1 => edit.set_micro(pos, micro, material),
                2 => {
                    let cells: Vec<_> = (0..MicroPos::COUNT)
                        .map(|_| MaterialId(rng.below(kinds) as u16))
                        .collect();
                    edit.set_brick(pos, material, Brick::from_cells(&cells))
                }
                _ => edit.set_fluid(pos, Some(Fluid { material, state })),
            };
        }
    }

    /// A chunk that has been through a lot.
    fn random_grid(seed: u64) -> Grid {
        let mut rng = Rng::new(Seed(seed));
        let kinds = [1, 2, 3, 6, 20, 300, 5000][rng.below(7) as usize];
        let solids: Vec<_> = (0..LocalPos::COUNT)
            .map(|_| MaterialId(rng.below(kinds) as u16))
            .collect();
        let mut grid = Grid::new(Rules::all_solid(MAX_REFINED));
        grid.insert(at(), Chunk::from_solids(&solids));
        let count = rng.below(80);
        batch(&mut grid, |edit| scribble(edit, &mut rng, kinds + 1, count));
        grid
    }

    #[test]
    fn a_uniform_chunk_takes_a_few_bytes() {
        let mut codec = Codec::new(Rules::all_solid(MAX_REFINED));
        let chunk = Chunk::uniform(MaterialId(700));
        let bytes = codec.write_chunk(&chunk);
        assert!(bytes.len() < 16, "{} bytes", bytes.len());
        assert_eq!(codec.read_chunk(&bytes), Ok(chunk));
    }

    #[test]
    fn identical_bricks_are_written_once_and_shared_again() {
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        grid.insert(at(), Chunk::uniform(MaterialId(1)));
        let mut brick = Brick::filled(MaterialId(1));
        brick.set(MicroPos::from_index(5).unwrap(), MaterialId(2));
        batch(&mut grid, |edit| {
            for index in 0..1000 {
                let pos = at().pos.voxel(local(index));
                let space = SpaceId::DEFAULT;
                edit.set_brick(InSpace { space, pos }, MaterialId(1), brick.clone())
                    .unwrap();
            }
        });
        let chunk = grid.chunk(at()).unwrap();
        let mut plain = Vec::new();
        write_plain_chunk(chunk, &mut plain);
        assert!(plain.len() < 5000, "{} bytes", plain.len());
        let copy = read_plain_chunk(&plain, 1000).unwrap();
        assert!(copy == *chunk);
        assert!(copy.memory() <= chunk.memory());
    }

    #[test]
    fn claims_beyond_the_largest_chunk_are_refused() {
        let mut codec = Codec::new(Rules::all_solid(MAX_REFINED));
        let mut bytes = codec.write_chunk(random_grid(6).chunk(at()).unwrap());
        assert_eq!(bytes[0], 1, "this one should be compressed");
        bytes[1..5].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(codec.read_chunk(&bytes), Err(BadData("it is too large")));
    }

    /// Solids, fluid, how many refined voxels, how many different bricks.
    fn damaged(parts: &[&[u8]]) -> &'static str {
        let error = read_plain_chunk(&parts.concat(), 3).expect_err("this should be refused");
        error.0
    }

    #[test]
    fn whatever_storage_relies_on_is_checked() {
        let air: &[u8] = &[0, 0, 0];
        let no_fluid: &[u8] = &[0, 0, 0, 0];
        let none: &[u8] = &[0, 0, 0, 0];
        assert!(read_plain_chunk(&[air, no_fluid, none].concat(), 3).is_ok());

        assert_eq!(damaged(&[&[]]), "it ends too early");
        assert_eq!(
            damaged(&[air, no_fluid, none, &[0]]),
            "something is left over"
        );
        assert_eq!(damaged(&[&[3, 0, 0]]), "unknown kind of storage");
        let zeros = &[0; 4096][..];
        // One bit per cell, and two or more entries of two bytes each.
        assert_eq!(
            damaged(&[&[1, 3, 0, 5, 0, 6, 0, 7, 0], zeros]),
            "too many palette entries"
        );
        assert_eq!(damaged(&[&[1, 0, 0], zeros]), "too few palette entries");
        assert_eq!(
            damaged(&[&[1, 2, 0, 5, 0, 5, 0], zeros]),
            "a palette entry is repeated"
        );
        let ones = &[255; 4096][..];
        assert_eq!(
            damaged(&[&[1, 1, 0, 5, 0], ones]),
            "an index points outside the palette"
        );
        assert_eq!(
            damaged(&[air, &[0, 0, 0, 1], none]),
            "a fluid made of air has a state"
        );

        let two = [&[1, 2, 0, 5, 0, 6, 0], &zeros[..511], &[1]].concat();
        let uniform = &[0, 9, 0][..];
        let refined = |head: &[u8], brick: &[u8], list: &[u8]| {
            read_plain_chunk(&[air, no_fluid, head, brick, list].concat(), 3).map_err(|e| e.0)
        };
        assert!(refined(&[2, 0, 1, 0], &two, &[4, 0, 0, 0, 9, 0, 0, 0]).is_ok());
        let error = |result: Result<Chunk, _>| result.expect_err("this should be refused");
        assert_eq!(
            error(refined(&[4, 0, 1, 0], &two, &[])),
            "too many refined voxels"
        );
        assert_eq!(
            error(refined(&[1, 0, 2, 0], &two, &[])),
            "more bricks than refined voxels"
        );
        let bad = refined(&[1, 0, 1, 0], uniform, &[4, 0, 0, 0]);
        assert_eq!(error(bad), "a refined voxel has a single material");
        let bad = refined(&[1, 0, 1, 0], &two, &[4, 0, 1, 0]);
        assert_eq!(error(bad), "a refined voxel has no brick");
        let bad = refined(&[1, 0, 1, 0], &two, &[0, 128, 0, 0]);
        assert_eq!(error(bad), "a voxel is outside the chunk");
        for second in [4, 3] {
            let bad = refined(&[2, 0, 1, 0], &two, &[4, 0, 0, 0, second, 0, 0, 0]);
            assert_eq!(error(bad), "voxels are out of order");
        }
    }

    #[test]
    fn patches_are_checked_too() {
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        grid.insert(at(), Chunk::uniform(MaterialId(1)));
        batch(&mut grid, |edit| {
            for index in 0..5 {
                let space = SpaceId::DEFAULT;
                let pos = at().pos.voxel(local(index));
                let micro = MicroPos::from_index(index).unwrap();
                edit.set_micro(InSpace { space, pos }, micro, MaterialId(2))
                    .unwrap();
            }
        });
        let voxels: Vec<_> = (0..6).map(local).collect();
        let mut plain = Vec::new();
        write_plain_patch(grid.chunk(at()).unwrap(), &voxels, &mut plain);
        let error = |bytes: &[u8], max| read_plain_patch(bytes, max).map(drop).map_err(|e| e.0);
        assert_eq!(error(&plain, 5), Ok(()));
        assert_eq!(error(&plain, 4), Err("too many refined voxels"));
        assert_eq!(
            error(&[&plain[..], &[0]].concat(), 5),
            Err("something is left over")
        );
        assert_eq!(
            error(&plain[..plain.len() - 1], 5),
            Err("it ends too early")
        );
        // One voxel of material 1 at position 4, and then the same one again.
        let voxel = [4, 0, 0, 1, 0];
        assert_eq!(error(&[&[1, 0][..], &voxel].concat(), 5), Ok(()));
        let twice = [&[2, 0][..], &voxel, &voxel].concat();
        assert_eq!(error(&twice, 5), Err("voxels are out of order"));
        assert_eq!(
            error(&[1, 0, 4, 0, 4, 1, 0], 5),
            Err("a voxel has unknown parts")
        );
    }

    /// Compared with looking at every single cell.
    #[test]
    fn a_chunk_with_an_unknown_material_is_refused() {
        let (mut fine, mut refused) = (0, 0);
        for seed in 0..150 {
            let grid = random_grid(seed);
            let chunk = grid.chunk(at()).unwrap();
            let bytes = Codec::new(Rules::all_solid(MAX_REFINED)).write_chunk(chunk);
            let cells = (0..LocalPos::COUNT).map(|index| chunk.cell(local(index)));
            let highest = cells.map(|cell| {
                let brick = match cell.solid {
                    Solid::Whole(_) => None,
                    Solid::Refined { brick, .. } => Some(brick),
                };
                let micros = (0..MicroPos::COUNT).filter_map(MicroPos::from_index);
                let micros = brick.map(|brick| micros.map(|micro| brick.get(micro)).max());
                let fluid = cell.fluid.map(|fluid| fluid.material);
                (cell.solid.material()).max(micros.flatten().max(fluid).unwrap_or_default())
            });
            let highest = usize::from(highest.max().unwrap().0);
            for count in [highest, highest.saturating_sub(1)] {
                let mut codec = Codec::new(Rules {
                    max_refined: MAX_REFINED,
                    materials: Arc::new(Materials::new(vec![true; count])),
                });
                let compact = {
                    // Without materials that no cell has any more.
                    let mut copy = chunk.clone();
                    copy.compact();
                    codec.write_chunk(&copy)
                };
                if count == highest {
                    assert_eq!(codec.read_chunk(&compact).as_ref(), Ok(chunk));
                    fine += 1;
                } else {
                    let unknown = Err(BadData("a material is unknown"));
                    assert_eq!(codec.read_chunk(&compact), unknown);
                    assert_eq!(codec.read_chunk(&bytes), unknown);
                    refused += 1;
                }
            }
        }
        assert!(fine > 100 && refused > 100, "{fine}, {refused}");
    }

    #[test]
    fn a_patch_never_exceeds_the_limit_on_the_way() {
        let mut codec = Codec::new(Rules::all_solid(1));
        let mut brick = Brick::filled(MaterialId(1));
        brick.set(MicroPos::from_index(0).unwrap(), MaterialId(2));
        let voxel = |index| InSpace {
            space: SpaceId::DEFAULT,
            pos: at().pos.voxel(local(index)),
        };
        // The only refined voxel moves to a place before or after its old one.
        for (from, to) in [(5, 3), (3, 5)] {
            let mut grid = Grid::new(Rules::all_solid(1));
            grid.insert(at(), Chunk::uniform(MaterialId(1)));
            let refine = |edit: &mut Edit, index| {
                edit.set_brick(voxel(index), MaterialId(1), brick.clone())
                    .unwrap();
            };
            batch(&mut grid, |edit| refine(edit, from));
            let mut copy = Grid::new(Rules::all_solid(1));
            copy.insert(at(), grid.chunk(at()).unwrap().clone());
            batch(&mut grid, |edit| {
                edit.set(voxel(from), MaterialId(1)).unwrap();
                refine(edit, to);
            });
            let bytes = codec.write_patch(grid.chunk(at()).unwrap(), &[local(3), local(5)]);
            let patch = codec.read_patch(&bytes).unwrap();
            batch(&mut copy, |edit| edit.apply(at(), &patch).unwrap());
            assert_eq!(grid.chunk(at()), copy.chunk(at()));
        }
    }

    #[test]
    fn a_patch_for_an_unloaded_chunk_fails() {
        let mut codec = Codec::new(Rules::all_solid(MAX_REFINED));
        let bytes = codec.write_patch(&Chunk::uniform(MaterialId(1)), &[local(0)]);
        let patch = codec.read_patch(&bytes).unwrap();
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        assert!(grid.edit().apply(at(), &patch).is_err());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(60))]

        #[test]
        fn chunks_survive_a_round_trip(seed: u64) {
            let mut codec = Codec::new(Rules::all_solid(MAX_REFINED));
            let grid = random_grid(seed);
            let chunk = grid.chunk(at()).unwrap();
            let bytes = codec.write_chunk(chunk);
            prop_assert!(codec.read_chunk(&bytes).unwrap() == *chunk);
            // The copy must also behave the same when it is changed.
            let mut copy = Grid::new(Rules::all_solid(MAX_REFINED));
            copy.insert(at(), codec.read_chunk(&bytes).unwrap());
            let mut grid = grid;
            for grid in [&mut grid, &mut copy] {
                let mut rng = Rng::new(Seed(seed ^ 1));
                batch(grid, |edit| scribble(edit, &mut rng, 7, 60));
            }
            prop_assert!(grid.chunk(at()) == copy.chunk(at()));
        }

        #[test]
        fn a_patch_brings_an_old_copy_up_to_date(seed: u64) {
            let mut codec = Codec::new(Rules::all_solid(MAX_REFINED));
            let mut grid = random_grid(seed);
            // Voxels can be refined and others unrefined at once. The copy must not exceed the
            // limit on the way.
            let mut copy = Grid::new(Rules::all_solid(MAX_REFINED));
            copy.insert(at(), grid.chunk(at()).unwrap().clone());
            let mut rng = Rng::new(Seed(seed ^ 1));
            let (_, changes) = batch(&mut grid, |edit| scribble(edit, &mut rng, 7, 60));
            for change in changes {
                let mut voxels = change.voxels;
                voxels.sort_unstable();
                voxels.dedup();
                let bytes = codec.write_patch(grid.chunk(at()).unwrap(), &voxels);
                let patch = codec.read_patch(&bytes).unwrap();
                batch(&mut copy, |edit| edit.apply(at(), &patch).unwrap());
            }
            prop_assert!(grid.chunk(at()) == copy.chunk(at()));
        }

        #[test]
        fn altered_bytes_never_do_harm(
            seed: u64,
            changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..4),
            cut in prop::option::of(any::<prop::sample::Index>()),
            early in any::<bool>(),
        ) {
            let grid = random_grid(seed);
            let chunk = grid.chunk(at()).unwrap();
            let voxels: Vec<_> = (0..200).map(|index| local(index * 81)).collect();
            let mut codec = Codec::new(Rules::all_solid(MAX_REFINED));
            let mut all = [Vec::new(), Vec::new(), codec.write_chunk(chunk), codec.write_patch(chunk, &voxels)];
            write_plain_chunk(chunk, &mut all[0]);
            write_plain_patch(chunk, &voxels, &mut all[1]);
            for bytes in &mut all {
                // Most of a chunk is indices, so aim at the more interesting beginning too.
                let end = if early { bytes.len().min(40) } else { bytes.len() };
                for (index, value) in &changes {
                    bytes[index.index(end)] = *value;
                }
                if let Some(cut) = cut {
                    bytes.truncate(cut.index(bytes.len()));
                }
            }
            // Whatever is accepted must be a proper chunk.
            let chunks = [read_plain_chunk(&all[0], MAX_REFINED), codec.read_chunk(&all[2])];
            for chunk in chunks.into_iter().flatten() {
                let bytes = codec.write_chunk(&chunk);
                prop_assert!(codec.read_chunk(&bytes).unwrap() == chunk);
            }
            let patches = [read_plain_patch(&all[1], MAX_REFINED), codec.read_patch(&all[3])];
            for patch in patches.into_iter().flatten() {
                let mut copy = Grid::new(Rules::all_solid(LocalPos::COUNT));
                copy.insert(at(), chunk.clone());
                batch(&mut copy, |edit| edit.apply(at(), &patch).unwrap());
            }
        }

        #[test]
        fn random_bytes_never_do_harm(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
            let mut codec = Codec::new(Rules::all_solid(MAX_REFINED));
            let _ = codec.read_chunk(&bytes);
            let _ = codec.read_patch(&bytes);
            let _ = read_plain_chunk(&bytes, MAX_REFINED);
            let _ = read_plain_patch(&bytes, MAX_REFINED);
        }
    }
}
