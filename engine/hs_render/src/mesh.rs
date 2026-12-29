//! Turns chunks into rectangles: one for each group of neighbouring sides with the same material.
//!
//! Only sides that touch something open are drawn. To find them quickly, whole rows of cells are
//! compared at once, as the bits of a number.

use std::ops::Range;

use hs_core::pos::{ChunkPos, Face, InSpace, LocalPos, MicroPos};
use hs_world::{
    chunk::{Brick, Chunk, Solid},
    grid::Grid,
    material::MaterialId,
};

use crate::limits;

/// A rectangle on one side of some cells, in units of a microvoxel. Which side is up to the mesh.
///
/// From the lowest bit: the plane (10 bits), the position along both directions of the plane (9
/// each), the size along both, minus 1 (9 each), and the material (16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(transparent)]
pub struct Quad(u64);

impl Quad {
    fn new(plane: usize, [u, v]: [usize; 2], [w, h]: [usize; 2], material: MaterialId) -> Self {
        let numbers = [(plane, 0), (u, 10), (v, 19), (w - 1, 28), (h - 1, 37)];
        let bits = numbers.map(|(number, at)| (number as u64) << at);
        Self(bits.into_iter().sum::<u64>() | u64::from(material.0) << 46)
    }

    fn bits(self, at: u32, count: u32) -> u16 {
        (self.0 >> at & ((1 << count) - 1)) as u16
    }

    pub fn material(self) -> MaterialId {
        MaterialId(self.bits(46, 16))
    }

    /// The lowest and highest corner, in sixteenths of a voxel from the corner of the chunk. They
    /// share one coordinate, because a quad is flat.
    pub fn corners(self, face: Face) -> ([u16; 3], [u16; 3]) {
        let plane = self.bits(0, 10);
        let (u, v) = (self.bits(10, 9), self.bits(19, 9));
        let (w, h) = (self.bits(28, 9) + 1, self.bits(37, 9) + 1);
        let place = |u, v| match face {
            Face::XNeg | Face::XPos => [plane, v, u],
            Face::YNeg | Face::YPos => [u, plane, v],
            Face::ZNeg | Face::ZPos => [u, v, plane],
        };
        (place(u, v), place(u + w, v + h))
    }
}

/// Everything of one chunk that can be seen. Only a [`Mesher`] can make one, so backends can rely
/// on its numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mesh {
    /// One side after the other, in the order of [`Face::ALL`].
    quads: Vec<Quad>,
    /// Where each side ends.
    ends: [u32; 6],
    detail: Detail,
}

impl Mesh {
    pub fn quads(&self) -> &[Quad] {
        &self.quads
    }

    pub fn side(&self, face: Face) -> &[Quad] {
        let Range { start, end } = self.range(face);
        &self.quads[start as usize..end as usize]
    }

    /// Which of the quads belong to a side.
    pub fn range(&self, face: Face) -> Range<u32> {
        let side = face as usize;
        let start = side.checked_sub(1).map_or(0, |before| self.ends[before]);
        start..self.ends[side]
    }

    /// Coarser than requested if the chunk has too much of it.
    pub fn detail(&self) -> Detail {
        self.detail
    }

    /// How much graphics memory it takes.
    pub fn bytes(&self) -> usize {
        size_of_val(self.quads.as_slice())
    }
}

/// How finely refined voxels are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Detail(u8);

impl Detail {
    /// Every microvoxel.
    pub const FULL: Self = Self(0);

    /// Blocks of twice the size, or `None` if a block already is a whole voxel. A block is solid if
    /// anything in it is.
    pub fn coarser(self) -> Option<Self> {
        (self.0 < 4).then_some(Self(self.0 + 1))
    }

    /// How many blocks there are along the edge of a voxel.
    pub fn cells(self) -> usize {
        16 >> self.0
    }
}

/// The content of a chunk and its six neighbours at one moment.
#[derive(Debug, Clone)]
pub struct Around {
    chunk: Chunk,
    /// In the order of [`Face::ALL`]. `None` is beyond the edge of the world, where everything
    /// counts as solid.
    neighbours: [Option<Chunk>; 6],
}

impl Around {
    /// `None` if one of the chunks is unknown. Without it, nobody can tell what is visible.
    pub fn of(grid: &Grid, at: InSpace<ChunkPos>) -> Option<Self> {
        Self::or_else(grid, at, |_| None)
    }

    /// What is there now. Neighbours that have become unknown stay as they were. `None` if the
    /// chunk itself is unknown.
    pub fn again(&self, grid: &Grid, at: InSpace<ChunkPos>) -> Option<Self> {
        Self::or_else(grid, at, |face| self.neighbour(face))
    }

    fn or_else<'a>(
        grid: &'a Grid,
        at: InSpace<ChunkPos>,
        unknown: impl Fn(Face) -> Option<&'a Chunk>,
    ) -> Option<Self> {
        let chunk = grid.chunk(at)?.clone();
        let mut neighbours = [const { None }; 6];
        for (face, neighbour) in Face::ALL.into_iter().zip(&mut neighbours) {
            let [x, y, z] = face.normal();
            if let Some(pos) = at.pos.offset(x, y, z) {
                let known = grid.chunk(InSpace { pos, ..at });
                *neighbour = Some(known.or_else(|| unknown(face))?.clone());
            }
        }
        Some(Self { chunk, neighbours })
    }

    pub fn chunk(&self) -> &Chunk {
        &self.chunk
    }

    /// `None` if it would be beyond the edge of the world.
    pub fn neighbour(&self, face: Face) -> Option<&Chunk> {
        self.neighbours[face as usize].as_ref()
    }

    /// Whether it is quickly clear that the chunk has no visible sides. That is so for most of the
    /// sky and most of the ground.
    pub fn is_hidden(&self) -> bool {
        match self.chunk.uniform_solid() {
            None => false,
            Some(MaterialId::AIR) => true,
            Some(_) => (self.neighbours.iter().flatten())
                .all(|chunk| (chunk.uniform_solid()).is_some_and(|m| m != MaterialId::AIR)),
        }
    }
}

/// A cube of cells: bit `x` of `rows[y][z]` is set if the cell is solid.
type Rows<const N: usize> = [[u32; N]; N];

/// A layer of cells along one side of a cube: bit `u` of `layer[v]`. For sides along x, `u` is z
/// and `v` is y. Along y, they are x and z, and along z, they are x and y.
type Layer<const N: usize> = [u32; N];

type Materials<const N: usize> = [[[MaterialId; N]; N]; N];

/// As many ones as there are cells in a row.
const fn full(cells: usize) -> u32 {
    u32::MAX >> (32 - cells)
}

/// A refined voxel in some detail.
struct Refined<const N: usize> {
    at: LocalPos,
    rows: Rows<N>,
    /// Its outer cells, in the order of [`Face::ALL`].
    layers: [Layer<N>; 6],
    /// `Err` is a place in the list of voxels with several materials.
    material: Result<MaterialId, usize>,
}

/// Makes meshes. Reusing one saves time, because it keeps its memory.
pub struct Mesher {
    /// The voxels of the chunk. For refined ones, this is not air.
    solids: Vec<MaterialId>,
    /// Which refined voxel is at each position, if any.
    refined: Vec<Option<u16>>,
    sides: [Vec<Quad>; 6],
}

impl Default for Mesher {
    fn default() -> Self {
        Self::new()
    }
}

/// The mesh would have more than [`limits::MESH_QUADS`].
struct TooMany;

impl Mesher {
    pub fn new() -> Self {
        Self {
            solids: vec![MaterialId::AIR; LocalPos::COUNT],
            refined: vec![None; LocalPos::COUNT],
            sides: Default::default(),
        }
    }

    /// Draws refined voxels in the given detail, or coarser if there would be too many quads.
    pub fn mesh(&mut self, around: &Around, detail: Detail) -> Mesh {
        let mut detail = detail;
        self.sides.iter_mut().for_each(Vec::clear);
        while !around.is_hidden() && self.fill(around, detail).is_err() {
            self.sides.iter_mut().for_each(Vec::clear);
            detail = (detail.coarser()).expect("whole voxels never have too many sides");
        }
        let mut quads = Vec::with_capacity(self.sides.iter().map(Vec::len).sum());
        let ends = self.sides.each_ref().map(|side| {
            quads.extend_from_slice(side);
            quads.len() as u32
        });
        Mesh {
            quads,
            ends,
            detail,
        }
    }

    fn fill(&mut self, around: &Around, detail: Detail) -> Result<(), TooMany> {
        match detail.cells() {
            16 => self.fill_with::<16>(around),
            8 => self.fill_with::<8>(around),
            4 => self.fill_with::<4>(around),
            2 => self.fill_with::<2>(around),
            _ => self.fill_with::<1>(around),
        }
    }

    fn fill_with<const N: usize>(&mut self, around: &Around) -> Result<(), TooMany> {
        around.chunk.read_solids(&mut self.solids);
        self.refined.fill(None);
        let mut refined: Vec<Refined<N>> = vec![];
        let mut mixed: Vec<Materials<N>> = vec![];
        for (at, brick) in around.chunk.refined() {
            self.refined[at.index()] = Some(refined.len() as u16);
            refined.push(refine(at, brick, &mut mixed));
        }

        let mut whole: Rows<32> = [[0; 32]; 32];
        for (y, layer) in self.solids.as_chunks::<1024>().0.iter().enumerate() {
            for (z, row) in layer.as_chunks::<32>().0.iter().enumerate() {
                whole[y][z] = row_of(row);
            }
        }
        let bit = |at: LocalPos| {
            let [x, y, z] = [at.x(), at.y(), at.z()].map(usize::from);
            (y, z, 1 << x)
        };
        for voxel in &refined {
            let (y, z, bit) = bit(voxel.at);
            whole[y][z] &= !bit;
        }
        // For each side, which voxels cover the ones next to them. Refined ones do if all of their
        // cells there are solid.
        let mut covering = [whole; 6];
        for voxel in &refined {
            let (y, z, bit) = bit(voxel.at);
            for (side, covering) in covering.iter_mut().enumerate() {
                if voxel.layers[side ^ 1] == [full(N); N] {
                    covering[y][z] |= bit;
                }
            }
        }
        let outside = [0, 1, 2, 3, 4, 5].map(|side| match &around.neighbours[side] {
            None => [u32::MAX; 32],
            Some(chunk) => outer_voxels(chunk, side ^ 1),
        });
        let solids = &self.solids;
        merge(
            &whole,
            covering.each_ref(),
            &outside,
            Err(&|[x, y, z]: [usize; 3]| solids[(y * 32 + z) * 32 + x]),
            Place {
                low: [0; 3],
                scale: 16,
            },
            &mut self.sides,
        );

        for voxel in &refined {
            let outside =
                [0, 1, 2, 3, 4, 5].map(|side| self.next_to(around, &refined, voxel, side));
            let several;
            let material: Result<_, Lookup> = match voxel.material {
                Ok(material) => Ok(material),
                Err(index) => {
                    let materials = &mixed[index];
                    several = move |[x, y, z]: [usize; 3]| materials[y][z][x];
                    Err(&several)
                }
            };
            let at = voxel.at;
            let place = Place {
                low: [at.x(), at.y(), at.z()].map(|n| usize::from(n) * 16),
                scale: 16 / N,
            };
            merge(
                &voxel.rows,
                [&voxel.rows; 6],
                &outside,
                material,
                place,
                &mut self.sides,
            );
            if self.sides.iter().map(Vec::len).sum::<usize>() > limits::MESH_QUADS {
                return Err(TooMany);
            }
        }
        Ok(())
    }

    /// Which cells next to a side of a refined voxel cover it.
    fn next_to<const N: usize>(
        &self,
        around: &Around,
        refined: &[Refined<N>],
        voxel: &Refined<N>,
        side: usize,
    ) -> Layer<N> {
        let all = |material| match material {
            MaterialId::AIR => [0; N],
            _ => [full(N); N],
        };
        let mut pos = [voxel.at.x(), voxel.at.y(), voxel.at.z()];
        let along = &mut pos[side / 2];
        let (last, next) = match side % 2 {
            0 => (0, along.wrapping_sub(1)),
            _ => (31, *along + 1),
        };
        let same_chunk = *along != last;
        *along = if same_chunk { next } else { 31 - last };
        let at = LocalPos::new(pos[0], pos[1], pos[2]).expect("it is inside the chunk");
        if same_chunk {
            return match self.refined[at.index()] {
                Some(index) => refined[usize::from(index)].layers[side ^ 1],
                None => all(self.solids[at.index()]),
            };
        }
        let Some(chunk) = &around.neighbours[side] else {
            return [full(N); N];
        };
        match chunk.cell(at).solid {
            Solid::Whole(material) => all(material),
            // The neighbour may be drawn in more detail, so only what is really there counts.
            Solid::Refined { brick, .. } => {
                let layer = outer_cells(brick, side ^ 1);
                let size = 16 / N;
                let mut covered = [0; N];
                for (v, row) in covered.iter_mut().enumerate() {
                    let rows = &layer[v * size..][..size];
                    let all = rows.iter().fold(u32::MAX, |all, row| all & row);
                    for u in 0..N {
                        let block = all >> (u * size) & full(size);
                        *row |= u32::from(block == full(size)) << u;
                    }
                }
                covered
            }
        }
    }
}

/// Which cells of a row are solid.
fn row_of<const N: usize>(row: &[MaterialId; N]) -> u32 {
    let bits = row.iter().enumerate();
    bits.fold(0, |all, (x, cell)| {
        all | u32::from(*cell != MaterialId::AIR) << x
    })
}

fn refine<const N: usize>(
    at: LocalPos,
    brick: &Brick,
    mixed: &mut Vec<Materials<N>>,
) -> Refined<N> {
    let mut cells = [MaterialId::AIR; MicroPos::COUNT];
    brick.read(&mut cells);
    let size = 16 / N;
    let mut blocks = [[[MaterialId::AIR; N]; N]; N];
    // Upwards, so that the uppermost material remains.
    for (index, &cell) in cells.iter().enumerate() {
        if cell != MaterialId::AIR {
            let (x, y, z) = (index % 16, index / 256, index / 16 % 16);
            blocks[y / size][z / size][x / size] = cell;
        }
    }
    let rows = blocks.each_ref().map(|layer| layer.each_ref().map(row_of));
    let solid = || {
        blocks
            .as_flattened()
            .as_flattened()
            .iter()
            .copied()
            .filter(|m| *m != MaterialId::AIR)
    };
    let first = solid().next().unwrap_or(MaterialId::AIR);
    let material = if solid().all(|material| material == first) {
        Ok(first)
    } else {
        mixed.push(blocks);
        Err(mixed.len() - 1)
    };
    Refined {
        at,
        rows,
        layers: [0, 1, 2, 3, 4, 5].map(|side| outer_layer(&rows, side)),
        material,
    }
}

fn outer_layer<const N: usize>(rows: &Rows<N>, side: usize) -> Layer<N> {
    let index = side % 2 * (N - 1);
    match side / 2 {
        0 => rows.map(|layer| {
            let cells = layer.iter().enumerate();
            cells.fold(0, |all, (z, row)| all | (row >> index & 1) << z)
        }),
        1 => rows[index],
        _ => rows.map(|layer| layer[index]),
    }
}

/// Which microvoxels along a side of a refined voxel are solid.
fn outer_cells(brick: &Brick, side: usize) -> Layer<16> {
    layer_of(side, |x, y, z| {
        let at = MicroPos::new(x, y, z).expect("it is inside the voxel");
        brick.get(at) != MaterialId::AIR
    })
}

/// Which voxels along a side of a chunk cover everything next to them.
fn outer_voxels(chunk: &Chunk, side: usize) -> Layer<32> {
    if let Some(material) = chunk.uniform_solid() {
        return [if material == MaterialId::AIR {
            0
        } else {
            u32::MAX
        }; 32];
    }
    layer_of(side, |x, y, z| {
        let at = LocalPos::new(x, y, z).expect("it is inside the chunk");
        match chunk.cell(at).solid {
            Solid::Whole(material) => material != MaterialId::AIR,
            Solid::Refined { brick, .. } => outer_cells(brick, side) == [full(16); 16],
        }
    })
}

fn layer_of<const N: usize>(side: usize, solid: impl Fn(u8, u8, u8) -> bool) -> Layer<N> {
    let index = (side % 2 * (N - 1)) as u8;
    std::array::from_fn(|v| {
        let cells = (0..N as u8).map(|u| match side / 2 {
            0 => solid(index, v as u8, u),
            1 => solid(u, index, v as u8),
            _ => solid(u, v as u8, index),
        });
        let bits = cells.enumerate();
        bits.fold(0, |all, (u, solid)| all | u32::from(solid) << u)
    })
}

/// Tells the material of the cell at x, y, and z.
type Lookup<'a> = &'a dyn Fn([usize; 3]) -> MaterialId;

/// Where a cube of cells is in its chunk, in microvoxels.
#[derive(Clone, Copy)]
struct Place {
    low: [usize; 3],
    /// The size of a cell.
    scale: usize,
}

/// Finds the visible sides of some cells, and merges those that are next to each other and have
/// the same material.
///
/// `covering` says for each side which cells hide the one before them, and `outside` does so for
/// the cells just beyond.
fn merge<const N: usize>(
    solid: &Rows<N>,
    covering: [&Rows<N>; 6],
    outside: &[Layer<N>; 6],
    material: Result<MaterialId, Lookup>,
    place: Place,
    sides: &mut [Vec<Quad>; 6],
) {
    let last = N - 1;
    for (side, sides) in sides.iter_mut().enumerate().skip(2) {
        let layer = |rows: &Rows<N>, i: usize| match side / 2 {
            1 => rows[i],
            _ => rows.map(|layer| layer[i]),
        };
        for i in 0..N {
            let next = match side % 2 {
                0 if i > 0 => layer(covering[side], i - 1),
                1 if i < last => layer(covering[side], i + 1),
                _ => outside[side],
            };
            let mut open = layer(solid, i);
            open.iter_mut()
                .zip(next)
                .for_each(|(open, next)| *open &= !next);
            merge_layer(open, side, i, material, place, sides);
        }
    }

    // Rows go along x, so these are found all at once and then sorted by x.
    for (side, sides) in sides[..2].iter_mut().enumerate() {
        let mut layers: Rows<N> = [[0; N]; N];
        for y in 0..N {
            let open: Layer<N> = std::array::from_fn(|z| {
                let edge = outside[side][y] >> z & 1;
                let next = match side {
                    0 => covering[0][y][z] << 1 | edge,
                    _ => covering[1][y][z] >> 1 | edge << last,
                };
                solid[y][z] & !next
            });
            for (x, row) in transpose(open).into_iter().enumerate() {
                layers[x][y] = row;
            }
        }
        for (x, layer) in layers.into_iter().enumerate() {
            merge_layer(layer, side, x, material, place, sides);
        }
    }
}

/// Covers the sides in one layer with as few quads as it can find quickly: each as wide as
/// possible first, and then as high as possible.
fn merge_layer<const N: usize>(
    mut open: Layer<N>,
    side: usize,
    index: usize,
    material: Result<MaterialId, Lookup>,
    Place { low, scale }: Place,
    quads: &mut Vec<Quad>,
) {
    // Turns the layer and the two positions in it into x, y, and z.
    type Cell = fn(usize, usize, usize) -> [usize; 3];
    let (cell, low): (Cell, _) = match side / 2 {
        0 => (|i, u, v| [i, v, u], [low[0], low[2], low[1]]),
        1 => (|i, u, v| [u, i, v], [low[1], low[0], low[2]]),
        _ => (|i, u, v| [u, v, i], [low[2], low[0], low[1]]),
    };
    for v in 0..N {
        while open[v] != 0 {
            let u = open[v].trailing_zeros() as usize;
            let mut width = (open[v] >> u).trailing_ones() as usize;
            let found = match material {
                Ok(material) => material,
                Err(lookup) => {
                    let first = lookup(cell(index, u, v));
                    let same = |i: &usize| lookup(cell(index, u + i, v)) == first;
                    width = (1..width).take_while(same).count() + 1;
                    first
                }
            };
            let mask = full(width) << u;
            let height = (open[v..].iter().enumerate())
                .take_while(|(j, row)| {
                    let same = |lookup: Lookup| {
                        (u..u + width).all(|u| lookup(cell(index, u, v + j)) == found)
                    };
                    *row & mask == mask && material.err().is_none_or(same)
                })
                .count();
            open[v..v + height].iter_mut().for_each(|row| *row &= !mask);
            quads.push(Quad::new(
                low[0] + (index + side % 2) * scale,
                [low[1] + u * scale, low[2] + v * scale],
                [width * scale, height * scale],
                found,
            ));
        }
    }
}

/// Swaps rows and columns: bit `a` of row `b` becomes bit `b` of row `a`.
fn transpose<const N: usize>(mut rows: [u32; N]) -> [u32; N] {
    // Swaps two quarters of the square, then two quarters of each quarter, and so on.
    let mut size = N / 2;
    while size > 0 {
        // As many ones as `size`, then as many zeros, and so on.
        let mask = u32::MAX / ((1 << size) + 1);
        for low in (0..N).filter(|row| row & size == 0) {
            let high = low + size;
            let swap = (rows[low] >> size ^ rows[high]) & mask;
            rows[low] ^= swap << size;
            rows[high] ^= swap;
        }
        size /= 2;
    }
    rows
}
