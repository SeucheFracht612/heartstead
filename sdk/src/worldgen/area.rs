//! The part of the world that a function makes.

use std::collections::BTreeMap;

use hs_core::rng::{Rng, Seed};

use super::{host, noise::mix};
use crate::types::{Brick, Material};

/// Samples along each side of a block of terrain around the area.
const BLOCK: i64 = 32;

/// A cube of samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Area {
    /// The position of the first sample along each axis.
    pub low: [i64; 3],
    /// How many samples there are along each side.
    pub size: i64,
    /// How far they are apart, in metres. A power of two.
    pub step: i64,
}

/// The material of each sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Solids {
    Uniform(Material),
    /// By index.
    Each(Vec<Material>),
}

impl Area {
    fn high(&self) -> [i64; 3] {
        self.low.map(|n| n + (self.size - 1) * self.step)
    }

    fn volume(&self) -> usize {
        (self.size * self.size * self.size) as usize
    }

    /// The number of the sample along an axis, if there is one at this place.
    fn sample(&self, axis: usize, n: i64) -> Option<i64> {
        // Generators ask this several times for each voxel, so it does without a division.
        let distance = n.checked_sub(self.low[axis])?;
        let sample = distance >> self.step.trailing_zeros();
        let is_there = distance & (self.step - 1) == 0 && (0..self.size).contains(&sample);
        is_there.then_some(sample)
    }

    fn index(&self, [x, y, z]: [i64; 3]) -> Option<usize> {
        let (x, y, z) = (self.sample(0, x)?, self.sample(1, y)?, self.sample(2, z)?);
        Some(((y * self.size + z) * self.size + x) as usize)
    }

    /// Calls this for each sample, in the order of their indices.
    fn each(&self, mut visit: impl FnMut([i64; 3])) {
        let along = |axis: usize| {
            let low = self.low[axis];
            (0..self.size).map(move |n| low + n * self.step)
        };
        for y in along(1) {
            for z in along(2) {
                for x in along(0) {
                    visit([x, y, z]);
                }
            }
        }
    }
}

impl Solids {
    fn get(&self, index: usize) -> Material {
        match self {
            Self::Uniform(material) => *material,
            Self::Each(cells) => cells[index],
        }
    }

    fn into_cells(self, area: &Area) -> Vec<Material> {
        match self {
            Self::Uniform(material) => vec![material; area.volume()],
            Self::Each(cells) => cells,
        }
    }

    fn of(cells: Vec<Material>) -> Self {
        match cells.iter().all(|material| *material == cells[0]) {
            true => Self::Uniform(cells[0]),
            false => Self::Each(cells),
        }
    }
}

/// A part of the world, while its terrain is made.
///
/// It is a cube with one voxel for each metre. Seen from far away, there is only one every 2, 4,
/// or up to 256 metres. All positions here are in metres.
#[derive(Debug)]
pub struct Terrain(Area);

impl Terrain {
    pub(super) fn new(area: Area) -> Self {
        Self(area)
    }

    /// The lowest place, as `[x, y, z]`. Use it to leave out work for what is not here, but never
    /// to decide how something looks.
    pub fn low(&self) -> [i64; 3] {
        self.0.low
    }

    /// The highest place, which still belongs to the area.
    pub fn high(&self) -> [i64; 3] {
        self.0.high()
    }

    /// How far voxels are apart, in metres.
    ///
    /// In the world, that is always 1. On maps and far away, one voxel stands for many. The highest
    /// one is what somebody sees of all of them, so it should look like the surface, such as grass,
    /// even if there is only stone in that place.
    pub fn step(&self) -> i64 {
        self.0.step
    }

    /// Calculates something for each column, such as the height of the ground.
    pub fn columns<T>(&self, mut value: impl FnMut(i64, i64) -> T) -> Columns<T> {
        let area = self.0;
        let along = |axis: usize| (0..area.size).map(move |n| area.low[axis] + n * area.step);
        let mut values = Vec::with_capacity((area.size * area.size) as usize);
        for z in along(2) {
            values.extend(along(0).map(|x| value(x, z)));
        }
        Columns { area, values }
    }

    /// Calculates a value for each voxel, such as for caves.
    ///
    /// It is only worked out at places whose coordinates are multiples of `every`, which has to be
    /// 1, 2, 4, 8, 16, or 32. In between, there are straight lines. With 4, that is many times
    /// faster, and hardly looks different.
    #[track_caller]
    pub fn volume(&self, every: i64, mut value: impl FnMut(i64, i64, i64) -> f32) -> Volume {
        assert!(
            (1..=BLOCK).contains(&every) && every.count_ones() == 1,
            "a volume can be worked out for every 1, 2, 4, 8, 16, or 32 m, not for every {every} m"
        );
        let area = self.0;
        let mut values = Vec::with_capacity(area.volume());
        if area.step >= every {
            // Every voxel is at such a place itself.
            area.each(|[x, y, z]| values.push(value(x, y, z)));
            return Volume { area, values };
        }

        // The grid begins at or before the area, and ends behind it.
        let first = area.low.map(|n| n.div_euclid(every));
        let last = area.high().map(|n| n.div_euclid(every) + 1);
        let count = [0, 1, 2].map(|axis| (last[axis] - first[axis] + 1) as usize);
        let mut grid = Vec::with_capacity(count.iter().product());
        for y in first[1]..=last[1] {
            for z in first[2]..=last[2] {
                for x in first[0]..=last[0] {
                    grid.push(value(x * every, y * every, z * every));
                }
            }
        }
        // For each sample along an axis: the place in the grid before it, and how far behind that
        // it is, from 0 to 1.
        let places = |axis: usize| {
            let places = (0..area.size).map(move |n| {
                let at = area.low[axis] + n * area.step;
                let place = (at.div_euclid(every) - first[axis]) as usize;
                (place, at.rem_euclid(every) as f32 / every as f32)
            });
            places.collect::<Vec<_>>()
        };
        let [xs, ys, zs] = [0, 1, 2].map(places);
        let mut row = vec![0.0; count[0]];
        for (j, v) in ys {
            for (k, w) in &zs {
                for (i, value) in row.iter_mut().enumerate() {
                    let at = |j: usize, k: usize| grid[(j * count[2] + k) * count[0] + i];
                    let near = mix(at(j, *k), at(j + 1, *k), v);
                    let far = mix(at(j, k + 1), at(j + 1, k + 1), v);
                    *value = mix(near, far, *w);
                }
                values.extend(xs.iter().map(|(i, u)| mix(row[*i], row[i + 1], *u)));
            }
        }
        Volume { area, values }
    }

    /// Asks for every voxel what it is made of. It gets the place and the material that is there
    /// so far. A voxel that keeps its material also keeps its microvoxels.
    pub fn fill(&mut self, mut material: impl FnMut([i64; 3], Material) -> Material) {
        let before = host::solids();
        let mut cells = Vec::with_capacity(self.0.volume());
        (self.0).each(|at| cells.push(material(at, before.get(cells.len()))));
        let after = Solids::of(cells);
        if after != before {
            host::write(after);
        }
    }

    /// Replaces a voxel by microvoxels. As a whole, it counts as the material `parent`. Does
    /// nothing if the voxel is not in this area.
    pub fn set_brick(&mut self, at: [i64; 3], parent: Material, brick: &Brick) {
        if let Some(index) = self.0.index(at) {
            host::write_brick(index, parent, brick);
        }
    }
}

/// A value for each column of an area.
#[derive(Debug, Clone, PartialEq)]
pub struct Columns<T> {
    area: Area,
    values: Vec<T>,
}

impl<T> Columns<T> {
    /// # Panics
    /// If the column is not in the area.
    #[track_caller]
    pub fn at(&self, x: i64, z: i64) -> &T {
        let (x, z) = (self.area.sample(0, x))
            .zip(self.area.sample(2, z))
            .expect(NOT_HERE);
        &self.values[(z * self.area.size + x) as usize]
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.values.iter()
    }
}

/// A value for each voxel of an area.
#[derive(Debug, Clone, PartialEq)]
pub struct Volume {
    area: Area,
    values: Vec<f32>,
}

impl Volume {
    /// # Panics
    /// If the voxel is not in the area.
    #[track_caller]
    pub fn at(&self, at: [i64; 3]) -> f32 {
        self.values[self.area.index(at).expect(NOT_HERE)]
    }
}

const NOT_HERE: &str = "this place is not in the area";

/// A part of the world with finished terrain, to which features are added.
///
/// It is a cube with one voxel for each metre. Whatever stands around it can reach into it, so go
/// through all of that, and just set all voxels of it. Those outside of the area are ignored.
/// [`scatter`](Self::scatter) helps with that.
#[derive(Debug)]
pub struct Features {
    area: Area,
    looks: i64,
    seed: Seed,
    /// The finished terrain, for each block around and in the area.
    near: Vec<Option<Solids>>,
    /// What is there now. `None` as long as nothing has changed.
    cells: Option<Vec<Material>>,
    /// What the terrain had where something has changed.
    before: BTreeMap<usize, Material>,
    /// `cells` has their parents.
    bricks: BTreeMap<usize, Brick>,
}

impl Features {
    pub(super) fn new(area: Area, looks: i64, seed: Seed) -> Self {
        let blocks = area.size / BLOCK + 2;
        Self {
            area,
            looks,
            seed,
            near: vec![None; (blocks * blocks * blocks) as usize],
            cells: None,
            before: BTreeMap::new(),
            bricks: BTreeMap::new(),
        }
    }

    /// The lowest place, as `[x, y, z]`. Use it to leave out work for what cannot reach into the
    /// area, but never to decide how something looks.
    pub fn low(&self) -> [i64; 3] {
        self.area.low
    }

    /// The highest place, which still belongs to the area.
    pub fn high(&self) -> [i64; 3] {
        self.area.high()
    }

    /// The finished terrain, without any features. Outside of the world, there is air.
    ///
    /// # Panics
    /// If this is further away from the area than the function
    /// [has announced](super::Looks::looks).
    pub fn get(&mut self, at: [i64; 3]) -> Material {
        let (low, high) = (self.area.low, self.area.high());
        let is_near =
            |axis: usize| (low[axis] - self.looks..=high[axis] + self.looks).contains(&at[axis]);
        if !(0..3).all(is_near) {
            let [x, y, z] = at;
            host::stop(&format!(
                "it looks at {x}, {y}, {z}, which is further away than the {} m that it has \
                 announced with `looks`",
                self.looks
            ));
        }
        let local = [0, 1, 2].map(|axis| at[axis] - low[axis]);
        let block = local.map(|n| n.div_euclid(BLOCK));
        let [x, y, z] = local.map(|n| n.rem_euclid(BLOCK));
        let blocks = self.area.size / BLOCK + 2;
        let place = ((block[1] + 1) * blocks + block[2] + 1) * blocks + block[0] + 1;
        let solids = &mut self.near[place as usize];
        let solids = solids.get_or_insert_with(|| host::near(block.map(|n| n as i32)));
        solids.get(((y * BLOCK + z) * BLOCK + x) as usize)
    }

    /// Everything in a column that has air above it, from the bottom to the top: the height, and
    /// the material. Only as far as the function looks around the area.
    ///
    /// # Panics
    /// As for [`get`](Self::get).
    pub fn surfaces(&mut self, x: i64, z: i64) -> Vec<(i64, Material)> {
        let (low, high) = (self.area.low[1], self.area.high()[1]);
        let mut found = vec![];
        let mut below = self.get([x, low - self.looks, z]);
        for y in low - self.looks + 1..=high + self.looks {
            let own = self.get([x, y, z]);
            if own == Material::AIR && below != Material::AIR {
                found.push((y - 1, below));
            }
            below = own;
        }
        found
    }

    /// Finds one random column in each square of `size` metres, for example for a tree. The
    /// randomness that comes with it goes on from there, and is the same however often and from
    /// wherever somebody asks for this column.
    ///
    /// It finds all of them that are not further away from the area than the function looks. Each
    /// purpose has its own places.
    #[track_caller]
    pub fn scatter(
        &self,
        purpose: &str,
        size: i64,
    ) -> impl Iterator<Item = ([i64; 2], Rng)> + use<> {
        let seed = self.seed.derive(purpose);
        let [xs, _, zs] = self.squares(size);
        let squares = zs.flat_map(move |z| xs.clone().map(move |x| [x, z]));
        let spots = squares.map(move |[x, z]| {
            let mut rng = seed.at(x, 0, z);
            let spot = [x, z].map(|n| n * size + i64::from(rng.below(size as u32)));
            (spot, rng)
        });
        let (area, looks) = (self.area, self.looks);
        spots.filter(move |([x, z], _)| {
            is_within(&area, looks, 0, *x) && is_within(&area, looks, 2, *z)
        })
    }

    /// The same with one random voxel in each cube of `size` metres, for example for ores.
    #[track_caller]
    pub fn scatter_3d(
        &self,
        purpose: &str,
        size: i64,
    ) -> impl Iterator<Item = ([i64; 3], Rng)> + use<> {
        let seed = self.seed.derive(purpose);
        let [xs, ys, zs] = self.squares(size);
        let cubes = ys.flat_map(move |y| {
            let xs = xs.clone();
            (zs.clone()).flat_map(move |z| xs.clone().map(move |x| [x, y, z]))
        });
        let spots = cubes.map(move |[x, y, z]| {
            let mut rng = seed.at(x, y, z);
            let spot = [x, y, z].map(|n| n * size + i64::from(rng.below(size as u32)));
            (spot, rng)
        });
        let (area, looks) = (self.area, self.looks);
        spots.filter(move |(spot, _)| (0..3).all(|axis| is_within(&area, looks, axis, spot[axis])))
    }

    /// The numbers of all squares that something can stand in, along each axis.
    #[track_caller]
    fn squares(&self, size: i64) -> [std::ops::RangeInclusive<i64>; 3] {
        assert!(
            (1..=1 << 20).contains(&size),
            "it is not possible to scatter something every {size} m"
        );
        let (low, high) = (self.area.low, self.area.high());
        [0, 1, 2].map(|axis| {
            let first = (low[axis] - self.looks).div_euclid(size);
            first..=(high[axis] + self.looks).div_euclid(size)
        })
    }

    /// Replaces a voxel, if it is in this area.
    pub fn set(&mut self, at: [i64; 3], material: Material) {
        if let Some(index) = self.area.index(at) {
            self.put(index, material);
        }
    }

    /// Replaces a voxel only if it is made of `old` right now. That includes what features before
    /// this one have changed. So leaves can grow without cutting into a trunk.
    pub fn replace(&mut self, at: [i64; 3], old: Material, new: Material) {
        if let Some(index) = self.area.index(at)
            && self.cells()[index] == old
        {
            self.put(index, new);
        }
    }

    /// Replaces a voxel by microvoxels, if it is in this area. As a whole, it counts as the
    /// material `parent`.
    pub fn set_brick(&mut self, at: [i64; 3], parent: Material, brick: &Brick) {
        let Some(index) = self.area.index(at) else {
            return;
        };
        // One without a difference is a whole voxel, as everywhere.
        let first = brick.cells[0];
        if brick.cells.iter().all(|material| *material == first) {
            return self.put(index, first);
        }
        self.put(index, parent);
        self.bricks.insert(index, brick.clone());
    }

    fn put(&mut self, index: usize, material: Material) {
        let before = std::mem::replace(&mut self.cells()[index], material);
        self.before.entry(index).or_insert(before);
        self.bricks.remove(&index);
    }

    fn cells(&mut self) -> &mut Vec<Material> {
        let area = self.area;
        (self.cells).get_or_insert_with(|| host::solids().into_cells(&area))
    }

    /// Hands everything over.
    pub(super) fn finish(self) {
        let Some(cells) = self.cells else {
            return;
        };
        // The engine cannot know that these are no longer what they were.
        for (index, before) in &self.before {
            if cells[*index] == *before {
                host::write_cell(*index, *before);
            }
        }
        let parents: Vec<_> = self.bricks.keys().map(|index| cells[*index]).collect();
        host::write(Solids::of(cells));
        for ((index, brick), parent) in self.bricks.iter().zip(parents) {
            host::write_brick(*index, parent, brick);
        }
    }
}

fn is_within(area: &Area, looks: i64, axis: usize, n: i64) -> bool {
    (area.low[axis] - looks..=area.high()[axis] + looks).contains(&n)
}
