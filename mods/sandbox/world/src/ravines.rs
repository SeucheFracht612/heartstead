//! One long ravine for each square kilometre, or almost.

use std::{f64::consts::TAU, sync::Arc};

use heartstead::worldgen::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{Sandbox, TOP};

/// Along each side of a cell of the plan, in metres.
pub const CELL: u32 = 1024;
/// How long one is, in metres. So most of them reach into another cell.
const LENGTH: u32 = 600;
/// How far from its line one can be open.
const WIDTH: f32 = 24.0;

/// A line on the map.
#[derive(Serialize, Deserialize)]
pub struct Ravine {
    from: [i64; 2],
    to: [i64; 2],
}

impl Sandbox {
    pub(crate) fn plan_ravine(&self, cell: &Cell) -> Result<Ravine> {
        let mut rng = self.cracks.at(cell.x, 0, cell.z);
        let from = cell.low().map(|n| n + i64::from(rng.below(CELL)));
        let direction = math::sincos(f64::from(rng.below(1000)) / 1000.0 * TAU);
        let way = [direction.0, direction.1].map(|n| (n * f64::from(LENGTH)) as i64);
        Ok(Ravine {
            from,
            to: [from[0] + way[0], from[1] + way[1]],
        })
    }

    /// All that could be open somewhere between these columns.
    pub(crate) fn ravines_near(&self, low: [i64; 2], high: [i64; 2]) -> Vec<(Cell, Arc<Ravine>)> {
        let reach = i64::from(LENGTH) + WIDTH as i64;
        (self.ravines).within(low.map(|n| n - reach), high.map(|n| n + reach))
    }

    /// How high the bottom of the nearest of them is within its layer. Without one, it is above
    /// everything.
    pub(crate) fn bed(&self, ravines: &[(Cell, Arc<Ravine>)], x: i64, z: i64) -> f32 {
        let far = ravines.iter().map(|(_, ravine)| ravine.distance(x, z));
        let far = far.fold(f32::INFINITY, f32::min);
        if far > WIDTH {
            return 2.0 * TOP as f32;
        }
        let side = (far + 6.0 * self.winding.at(x, z)).max(0.0);
        -20.0 + 0.4 * side * side
    }
}

impl Ravine {
    /// To the nearest point of the line, in metres.
    fn distance(&self, x: i64, z: i64) -> f32 {
        // Small numbers, so that nothing is lost at the edge of the world.
        let way = [0, 1].map(|axis| (self.to[axis] - self.from[axis]) as f32);
        let to = [x - self.from[0], z - self.from[1]].map(|n| n as f32);
        let length = way[0] * way[0] + way[1] * way[1];
        let share = ((to[0] * way[0] + to[1] * way[1]) / length.max(1.0)).clamp(0.0, 1.0);
        let [dx, dz] = [to[0] - share * way[0], to[1] - share * way[1]];
        math::sqrtf(dx * dx + dz * dz)
    }
}
