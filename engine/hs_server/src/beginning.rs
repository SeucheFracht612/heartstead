//! Where new players appear in a world that mods make.

use std::{collections::BTreeSet, sync::Arc};

use glam::DVec3;
use hs_core::pos::{CHUNK_SIZE, ChunkPos, Face, InSpace, MICRO_SIZE, SpaceId, WORLD_LIMIT};
use hs_mod::worldgen::{Failure, Missing, Worldgen};
use hs_sim::movement::Abilities;
use hs_world::{
    chunk::Chunk,
    grid::{Grid, Rules},
    material::Materials,
    sweep::Aabb,
};

use crate::transaction::World;

/// How far the ground can be from where the generator says that the world begins, in metres.
const MAX_WAY: i64 = 256;
/// How far from the beginning somebody can appear, in metres along x and z.
pub(crate) const RADIUS: i64 = 8;
/// The same, up and down.
const HEIGHT: i64 = 16;

/// The only space that mods can make.
const SPACE: SpaceId = SpaceId::DEFAULT;

/// Where new players appear.
#[derive(Debug, Clone)]
pub struct Beginning {
    /// On the ground, as the generator has made it.
    at: DVec3,
    /// Steps to all places around it where somebody could appear, the nearest first.
    steps: Vec<DVec3>,
    chunks: BTreeSet<InSpace<ChunkPos>>,
}

/// Makes chunks for [`Server::load_with`](crate::Server::load_with).
pub fn generator(
    worldgen: Worldgen,
) -> impl Fn(InSpace<ChunkPos>) -> Result<Chunk, Missing> + Send + Sync + 'static {
    move |InSpace { space, pos }| match space {
        SPACE => worldgen.try_chunk(pos),
        SpaceId(number) => Err(Missing::Failed(Failure {
            what: "nobody makes this space".into(),
            place: format!("space {number}").into(),
        })),
    }
}

impl Beginning {
    /// Finds the ground where the generator says that the world begins, and makes all chunks
    /// around it. Fails in words for its author.
    pub fn find(
        worldgen: &Worldgen,
        materials: &Arc<Materials>,
        abilities: &Abilities,
    ) -> Result<Self, String> {
        let begins = worldgen
            .beginning()
            .map_err(|failure| failure.to_string())?;
        let [x, y, z] = [begins.x(), begins.y(), begins.z()];
        let from = DVec3::new(x as f64 + 0.5, y as f64, z as f64 + 0.5);
        let mut grid = Grid::new(Rules {
            max_refined: usize::MAX,
            materials: materials.clone(),
        });
        let mut way = CHUNK_SIZE;
        let at = loop {
            load(&mut grid, worldgen, &around(from, 0, way, abilities))?;
            if let Some(at) = ground_near(&grid, from, way, abilities) {
                break at;
            }
            way *= 2;
            if way > MAX_WAY {
                return Err(format!(
                    "the world begins at {x}, {y}, {z}, but nobody can stand there, or up to \
                     {MAX_WAY} m above or below"
                ));
            }
        };
        let chunks = around(at, RADIUS, HEIGHT, abilities);
        load(&mut grid, worldgen, &chunks)?;
        let xs = -RADIUS..=RADIUS;
        let steps = xs.flat_map(|x| (-HEIGHT..=HEIGHT).map(move |y| (x, y)));
        let steps = steps.flat_map(|(x, y)| (-RADIUS..=RADIUS).map(move |z| [x, y, z]));
        let mut steps: Vec<_> = steps.collect();
        steps.sort_by_key(|step| step.iter().map(|n| n * n).sum::<i64>());
        let steps = steps.iter().map(|step| step.map(|n| n as f64).into());
        let chunks = chunks.into_iter().map(|pos| InSpace { space: SPACE, pos });
        Ok(Self {
            at,
            steps: steps.collect(),
            chunks: chunks.collect(),
        })
    }

    /// These have to be loaded, so that there is a place for somebody new.
    pub fn chunks(&self) -> &BTreeSet<InSpace<ChunkPos>> {
        &self.chunks
    }

    /// The nearest place on the ground where nobody is. `None` if everything is full, or not
    /// loaded yet.
    pub fn place(&self, world: &World, abilities: &Abilities) -> Option<InSpace<DVec3>> {
        let is_loaded = |at: &InSpace<ChunkPos>| world.grid.revision(*at).is_some();
        if !self.chunks.iter().all(is_loaded) {
            return None;
        }
        let places = self.steps.iter().filter_map(|step| {
            // Less than a voxel, but more than all of its microvoxels except the last one. The
            // next voxel has its own step.
            let depth = 1.0 - 0.5 / MICRO_SIZE as f64;
            ground(&world.grid, self.at + step, depth, abilities)
        });
        let mut free = places.filter(|at| !world.players.are_in(SPACE, &body(*at, abilities)));
        free.next().map(|pos| InSpace { space: SPACE, pos })
    }
}

/// The space that somebody takes up who stands there.
fn body(at: DVec3, abilities: &Abilities) -> Aabb {
    abilities.bounds(at, abilities.height)
}

fn is_free(grid: &Grid, at: DVec3, abilities: &Abilities) -> bool {
    let materials = &grid.rules().materials;
    let is_solid = |material| materials.is_solid(material);
    grid.is_free(SPACE, &body(at, abilities), is_solid)
}

/// All chunks that somebody can touch who goes this far from there.
pub(crate) fn around(at: DVec3, radius: i64, height: i64, abilities: &Abilities) -> Vec<ChunkPos> {
    let way = DVec3::new(radius as f64, height as f64, radius as f64);
    let body = body(at, abilities);
    let size = CHUNK_SIZE as f64;
    let first = ((body.min - way) / size).floor().to_array();
    let last = ((body.max + way) / size).floor().to_array();
    let [xs, ys, zs] = [0, 1, 2].map(|axis| first[axis] as i64..=last[axis] as i64);
    let columns = xs.flat_map(|x| zs.clone().map(move |z| (x, z)));
    let all = columns.flat_map(|(x, z)| ys.clone().map(move |y| (x, y, z)));
    // The others are outside the world.
    all.filter_map(|(x, y, z)| ChunkPos::new(x, y, z).ok())
        .collect()
}

/// Makes the chunks that are not there yet.
fn load(grid: &mut Grid, worldgen: &Worldgen, chunks: &[ChunkPos]) -> Result<(), String> {
    for &pos in chunks {
        let at = InSpace { space: SPACE, pos };
        if grid.revision(at).is_none() {
            let chunk = worldgen.chunk(pos);
            let chunk = chunk.map_err(|failure| {
                format!("the world cannot be made where it begins: {failure}")
            })?;
            grid.insert(at, chunk);
        }
    }
    Ok(())
}

/// Where the ground is: below if there is room for a player, and otherwise above.
fn ground_near(grid: &Grid, from: DVec3, way: i64, abilities: &Abilities) -> Option<DVec3> {
    if is_free(grid, from, abilities) {
        return ground(grid, from, way as f64, abilities);
    }
    let mut above = (1..=way).map(|y| from + DVec3::Y * y as f64);
    above.find_map(|at| ground(grid, at, 1.0, abilities))
}

/// Where somebody lands who falls from there. `None` if there is no room for them, or if it is
/// farther down than `depth`.
fn ground(grid: &Grid, from: DVec3, depth: f64, abilities: &Abilities) -> Option<DVec3> {
    if !is_free(grid, from, abilities) {
        return None;
    }
    let materials = &grid.rules().materials;
    let shape = body(from, abilities);
    let is_solid = |material| materials.is_solid(material);
    let y = grid.sweep(SPACE, &shape, Face::YNeg, from.y - depth, is_solid)?;
    // That is where the world ends, and nothing is there to stand on.
    (y > -WORLD_LIMIT as f64).then_some(DVec3 { y, ..from })
}
