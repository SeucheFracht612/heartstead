//! Climbing onto an edge from a jump.

use glam::DVec3;
use hs_core::pos::MICRO_SIZE;
use hs_world::grid::Grid;
use serde::{Deserialize, Serialize};

use crate::movement::{Abilities, Button, MAX_SIZE, Mover, STEP, face, solid};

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
    /// The lowest edge in the direction in which the player walks, if they can climb it and no jump
    /// leads there.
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
        let mut was_free = grid.is_free(
            self.space(),
            &self.abilities.bounds(above, height),
            solid(grid),
        );
        let first = (feet * size).floor() as i64 + 1;
        let last = ((feet + self.abilities.mantle) * size).floor() as i64;
        for level in first..=last {
            above.y = level as f64 / size;
            let is_free = grid.is_free(
                self.space(),
                &self.abilities.bounds(above, height),
                solid(grid),
            );
            // What was in the way is below the player now, so they can stand on it.
            if is_free && !was_free {
                let (top, head) = (above.y, above.y + height);
                let below = self.abilities.bounds(self.body.at, height);
                let ceiling = grid.sweep(self.space(), &below, face(1, true), head, solid(grid));
                let is_climbed = ceiling.is_none() && !self.can_jump_onto(grid, above);
                // Every higher edge would be behind the same ceiling, or is above this one.
                return is_climbed.then_some(Climb { along_x, edge, top });
            }
            was_free = is_free;
        }
        None
    }

    /// Whether a jump from the ground below the player leads to this place, without crouching.
    fn can_jump_onto(&self, grid: &Grid, place: DVec3) -> bool {
        let Abilities {
            jump_speed: speed,
            gravity,
            height,
            ..
        } = self.abilities;
        let mut way = self.abilities.bounds(self.body.at, height);
        way.max.y = place.y + height;
        let is_free = |bounds| grid.is_free(self.space(), bounds, solid(grid));
        if !is_free(&way) || !is_free(&self.abilities.bounds(place, height)) {
            return false;
        }
        // Nobody can climb higher than this, so it is never above the feet.
        let ground = place.y - MAX_SIZE;
        let ground = grid.sweep(self.space(), &way, face(1, false), ground, solid(grid));
        // The highest point of a jump can lie between two steps.
        let missed = gravity * STEP / 2.0;
        ground.is_some_and(|ground| {
            2.0 * gravity * (place.y - ground) < speed * speed - missed * missed
        })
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
