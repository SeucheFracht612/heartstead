//! Climbing onto an edge from a jump.

use glam::DVec3;
use hs_core::pos::MICRO_SIZE;
use hs_world::grid::Grid;
use serde::{Deserialize, Serialize};

use crate::movement::{Button, Mover, STEP, face, solid};

/// How far away a wall can be to be climbed, in metres.
const GRASP: f64 = 0.25;

/// The way to an edge: first up, then sideways until the middle of the player is above it. The
/// player is crouched meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Climb {
    /// The wall is along x, otherwise along z.
    pub along_x: bool,
    /// Where the wall begins on that axis.
    pub edge: f64,
    pub top: f64,
}

impl Mover {
    /// The lowest edge that the player can climb, in the direction in which they walk.
    pub(crate) fn find_edge(&self, grid: &Grid, toward: [i8; 2]) -> Option<Climb> {
        let [x, z] = toward.map(|n| i32::from(n).abs());
        // Someone who walks along a wall does not want to climb it.
        let sides = [(true, x, z, toward[0] > 0), (false, z, x, toward[1] > 0)];
        let mut sides = sides.map(|(along_x, to, across, up)| (2 * to > across, to, along_x, up));
        sides.sort_by_key(|&(_, to, ..)| -to);
        (sides.into_iter())
            .filter(|&(is_meant, ..)| is_meant)
            .find_map(|(.., along_x, up)| self.find_edge_at(grid, along_x, up))
    }

    fn find_edge_at(&self, grid: &Grid, along_x: bool, up: bool) -> Option<Climb> {
        let axis = if along_x { 0 } else { 2 };
        let edge = self.sweep_sideways(grid, axis, up, GRASP)?;
        let (size, feet) = (MICRO_SIZE as f64, self.body.at.y);
        let height = self.abilities.crouched_height;
        let mut above = self.body.at;
        above[axis] = edge;
        above.y = feet;
        let mut was_free = grid.is_free(self.space(), &self.bounds_at(above, height), solid);
        let first = (feet * size).floor() as i64 + 1;
        let last = ((feet + self.abilities.mantle) * size).floor() as i64;
        for level in first..=last {
            above.y = level as f64 / size;
            let is_free = grid.is_free(self.space(), &self.bounds_at(above, height), solid);
            // What was in the way is below the player now, so they can stand on it.
            if is_free && !was_free && self.can_climb(grid, axis, up, above) {
                let top = above.y;
                return Some(Climb { along_x, edge, top });
            }
            was_free = is_free;
        }
        None
    }

    /// Whether nothing is in the way there.
    fn can_climb(&self, grid: &Grid, axis: usize, up: bool, to: DVec3) -> bool {
        let height = self.abilities.crouched_height;
        let below = self.bounds_at(self.body.at, height);
        let head = to.y + height;
        let mut beside = self.body.at;
        beside.y = to.y;
        let beside = self.bounds_at(beside, height);
        let above = self.bounds_at(to, height);
        let end = if up { above.max[axis] } else { above.min[axis] };
        let sweep = |bounds, face, end| grid.sweep(self.space(), bounds, face, end, solid);
        sweep(&below, face(1, true), head).is_none()
            && sweep(&beside, face(axis, up), end).is_none()
    }

    /// One step on the way.
    pub(crate) fn climb(&mut self, grid: &Grid, climb: &Climb) {
        self.body.crouched = true;
        self.body.velocity = DVec3::ZERO;
        let (axis, target) = match (self.body.at.y < climb.top, climb.along_x) {
            (true, _) => (1, climb.top),
            (false, true) => (0, climb.edge),
            (false, false) => (2, climb.edge),
        };
        let (at, most) = (self.body.at[axis], self.abilities.mantle_speed * STEP);
        let is_blocked = self.go_to(grid, axis, target.clamp(at - most, at + most));
        let has_arrived = axis != 1 && self.body.at[axis] == target;
        if is_blocked || has_arrived {
            self.body.climb = None;
            self.body.on_ground = has_arrived;
            self.body.button = Button::Used;
        }
    }
}
