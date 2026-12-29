//! Land to test the engine with: hills, caves, ores, trees, areas with microvoxels, and ravines
//! that are longer than anything else.

use heartstead::worldgen::prelude::*;

mod ground;
mod plants;
mod ravines;

use ground::Heights;
use ravines::Ravine;

/// The same land starts again after this many metres upwards, so that there is something to see at
/// every edge of the world.
const LAYER: i64 = 256;
/// How far each layer reaches down and up from its own zero. The rest is sky.
const BOTTOM: i64 = -32;
const TOP: i64 = 64;

pub struct Sandbox {
    grass: Material,
    dirt: Material,
    stone: Material,
    ore: Material,
    gravel: Material,
    bush: Material,
    wood: Material,
    leaves: Material,
    heights: Plan<Heights>,
    ravines: Plan<Ravine>,
    /// Large hills, and small ones on top of them.
    hills: Noise,
    bumps: Noise,
    /// Tunnels are where both are close to zero.
    tunnels: [Noise; 2],
    /// Where the ground consists of microvoxels.
    rough: Noise,
    /// How the edges of ravines wind.
    winding: Noise,
    pebbles: Seed,
    cracks: Seed,
}

heartstead::register_world!(Sandbox);

impl Generator for Sandbox {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        let heights = start.plan(ground::CELL, Self::plan_heights);
        let ravines = start.plan(ravines::CELL, Self::plan_ravine);
        start.terrain(Self::ground);
        start.features(Self::ores).looks(plants::ORE_LOOKS);
        start.features(Self::trees).looks(plants::TREE_LOOKS);
        start.features(Self::bushes).looks(1);
        start.begin_at(Self::beginning);
        Ok(Self {
            grass: start.material("sandbox:grass")?,
            dirt: start.material("sandbox:dirt")?,
            stone: start.material("sandbox:stone")?,
            ore: start.material("sandbox:ore")?,
            gravel: start.material("sandbox:gravel")?,
            bush: start.material("sandbox:bush")?,
            wood: start.material("sandbox:wood")?,
            leaves: start.material("sandbox:leaves")?,
            heights,
            ravines,
            hills: start.noise("hills", 90),
            bumps: start.noise("bumps", 19),
            tunnels: [start.noise("tunnels", 40), start.noise("more tunnels", 40)],
            rough: start.noise("rough", 120),
            winding: start.noise("winding", 50),
            pebbles: start.seed("pebbles"),
            cracks: start.seed("cracks"),
        })
    }
}

impl Sandbox {
    /// The nearest place to the origin with grass and without a ravine.
    fn beginning(&self) -> Result<[i64; 3]> {
        for x in (0..10_000).step_by(16) {
            let ravines = self.ravines_near([x, 0], [x, 0]);
            if self.rough.at(x, 0) < 0.0 && self.bed(&ravines, x, 0) > TOP as f32 {
                return Ok([x, self.height(x, 0) as i64 + 1, 0]);
            }
        }
        Err("there is no grass".into())
    }
}

/// The height within its layer.
fn in_layer(y: i64) -> i64 {
    (y - BOTTOM).rem_euclid(LAYER) + BOTTOM
}

/// Whether there can only be sky between these heights.
fn is_sky(low: i64, high: i64) -> bool {
    in_layer(low) >= TOP && in_layer(low) + (high - low) < LAYER + BOTTOM
}
