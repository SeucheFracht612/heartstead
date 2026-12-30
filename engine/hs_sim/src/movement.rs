//! How players move: an upright box that never gets into anything solid.
//!
//! One step moves the box along one axis at a time, each time up to the first thing in the way.
//! There it takes over the exact position of the surface. All sizes are multiples of 1/1024 m,
//! so neither this nor anything that follows from it is ever rounded, and no distance has to be
//! kept from anything.
//!
//! Chunks that are not loaded are solid: nobody falls into a world that is not there yet.

use glam::{DVec2, DVec3};
use hs_core::{
    pos::{Face, InSpace, MICRO_SIZE, MicroPos, SpaceId, VoxelPos, WORLD_LIMIT},
    time::TICKS_PER_SECOND,
};
use hs_world::{grid::Grid, material::MaterialId, sweep::Aabb};
use serde::{Deserialize, Serialize};

pub use crate::mantle::Climb;

pub const STEPS_PER_TICK: u32 = 2;
/// The length of one step, in seconds.
pub const STEP: f64 = 1.0 / (TICKS_PER_SECOND * STEPS_PER_TICK as u64) as f64;

/// All sizes are multiples of this, in metres.
const UNIT: f64 = 1.0 / 1024.0;
/// The largest size of a player, in metres.
pub(crate) const MAX_SIZE: f64 = 4.0;
/// The highest speed at which something can still be in the way, in m/s.
const MAX_SPEED: f64 = 100.0;
/// How long a direction is that means full speed.
const FULL: f64 = 127.0;
/// How deep a step has to be, in metres. Otherwise, players could walk up any wall that is not
/// completely smooth, and no steep slope would be an edge.
const TREAD: f64 = 0.25;
const SIDEWAYS: [usize; 2] = [0, 2];

/// What a player wants during one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Input {
    /// The direction along x and z. A length of 127 means full speed, and more is not faster.
    pub toward: [i8; 2],
    /// Or up, while flying.
    pub jump: bool,
    /// Or down, while flying.
    pub crouch: bool,
    pub sprint: bool,
    /// Whether to go over edges, too. Otherwise, they stop everyone who wants to crouch.
    pub drop: bool,
}

/// What a player can do. All of it is up to the server. Lengths are in metres.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Abilities {
    pub width: f64,
    pub height: f64,
    /// Nobody gets lower than this.
    pub crouched_height: f64,
    /// How high the eyes are above the ground, while standing.
    pub eyes: f64,
    /// All speeds are in m/s.
    pub speed: f64,
    pub sprint_speed: f64,
    pub crouch_speed: f64,
    /// How fast the speed changes, in m/s².
    pub ground_acceleration: f64,
    pub air_acceleration: f64,
    pub gravity: f64,
    pub jump_speed: f64,
    pub max_fall: f64,
    /// How high something can be to be walked over. The ground is followed down as far.
    pub step: f64,
    /// How far above the feet an edge can be to be climbed. 0 if the player cannot do that.
    pub mantle: f64,
    pub mantle_speed: f64,
    /// How far from the eyes something can be to be changed.
    pub reach: f64,
    /// If the player flies, nothing is in their way.
    pub flying: Option<Flight>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Flight {
    pub speed: f64,
    pub sprint_speed: f64,
}

/// Everything about a player that a step can change.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Body {
    /// The middle of the underside.
    pub at: DVec3,
    /// In m/s.
    pub velocity: DVec3,
    pub on_ground: bool,
    pub crouched: bool,
    /// An edge has stopped the player, and they have not moved since then.
    pub at_edge: bool,
    pub button: Button,
    /// `None` if the player does not climb.
    pub climb: Option<Climb>,
}

/// What the button for jumping has been doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Button {
    #[default]
    Free,
    /// It was pressed on the ground. While it is held, the player jumps again and again.
    Jumping,
    /// It was pressed in the air, so the player looks for an edge as well.
    Reaching,
    /// It has done its work, and does nothing until it is pressed again.
    Used,
}

/// A voxel or microvoxel that a player wants to do something with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub at: InSpace<VoxelPos>,
    /// `None` for the whole voxel.
    pub micro: Option<MicroPos>,
}

/// Someone who moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mover {
    space: SpaceId,
    pub(crate) body: Body,
    pub(crate) abilities: Abilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BadMover {
    #[error(transparent)]
    Ability(#[from] BadAbility),
    #[error("nobody can be there, or move like that")]
    Body,
}

/// Why nobody can have these abilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this `{name}` is not possible: {problem}")]
pub struct BadAbility {
    /// The field that is wrong.
    pub name: &'static str,
    pub problem: &'static str,
}

/// One of the numbers in [`Abilities`].
pub struct Ability {
    /// As it is called there.
    pub name: &'static str,
    kind: AbilityKind,
    field: fn(&mut Abilities) -> &mut f64,
}

#[derive(Clone, Copy)]
enum AbilityKind {
    Size,
    /// In metres, up to this.
    Length(f64),
    Speed,
    /// Without it, something would never end.
    SomeSpeed,
    Acceleration,
}

/// The fastest change of speed, in m/s².
const MAX_ACCELERATION: f64 = 10_000.0;
/// How far a player can reach at most, in metres.
const MAX_REACH: f64 = 1_000.0;

impl Ability {
    pub const ALL: [Self; 16] = {
        use AbilityKind::{Acceleration, Length, Size, SomeSpeed, Speed};
        const fn new(
            name: &'static str,
            kind: AbilityKind,
            field: fn(&mut Abilities) -> &mut f64,
        ) -> Ability {
            Ability { name, kind, field }
        }
        [
            new("width", Size, |a| &mut a.width),
            new("height", Size, |a| &mut a.height),
            new("crouched_height", Size, |a| &mut a.crouched_height),
            new("eyes", Length(MAX_SIZE), |a| &mut a.eyes),
            new("speed", Speed, |a| &mut a.speed),
            new("sprint_speed", Speed, |a| &mut a.sprint_speed),
            new("crouch_speed", Speed, |a| &mut a.crouch_speed),
            new("ground_acceleration", Acceleration, |a| {
                &mut a.ground_acceleration
            }),
            new("air_acceleration", Acceleration, |a| {
                &mut a.air_acceleration
            }),
            new("gravity", Acceleration, |a| &mut a.gravity),
            new("jump_speed", Speed, |a| &mut a.jump_speed),
            new("max_fall", Speed, |a| &mut a.max_fall),
            new("step", Length(MAX_SIZE), |a| &mut a.step),
            new("mantle", Length(MAX_SIZE), |a| &mut a.mantle),
            new("mantle_speed", SomeSpeed, |a| &mut a.mantle_speed),
            new("reach", Length(MAX_REACH), |a| &mut a.reach),
        ]
    };

    /// The number that somebody has there.
    pub fn of(&self, abilities: &Abilities) -> f64 {
        *(self.field)(&mut { *abilities })
    }

    /// Whether somebody could have this number, as long as it fits to their others.
    pub fn allows(&self, number: f64) -> bool {
        let is_up_to = |most| (0.0..=most).contains(&number);
        match self.kind {
            AbilityKind::Size => {
                number > 0.0 && is_up_to(MAX_SIZE) && (number / UNIT).fract() == 0.0
            }
            AbilityKind::Length(most) => is_up_to(most),
            AbilityKind::Speed => is_up_to(MAX_SPEED),
            AbilityKind::SomeSpeed => number > 0.0 && is_up_to(MAX_SPEED),
            AbilityKind::Acceleration => is_up_to(MAX_ACCELERATION),
        }
    }

    /// What it has to be, in words.
    pub fn what(&self) -> String {
        match self.kind {
            AbilityKind::Size => {
                let steps = 1.0 / UNIT;
                format!("a size of up to {MAX_SIZE} m, in steps of 1/{steps} m")
            }
            AbilityKind::Length(most) => format!("a length from 0 to {most} m"),
            AbilityKind::Speed => format!("a speed from 0 to {MAX_SPEED} m/s"),
            AbilityKind::SomeSpeed => {
                format!("a speed of more than 0 and up to {MAX_SPEED} m/s")
            }
            AbilityKind::Acceleration => {
                format!("an acceleration from 0 to {MAX_ACCELERATION} m/s²")
            }
        }
    }
}

impl Abilities {
    /// The space that somebody takes up whose feet are there.
    pub fn bounds(&self, at: DVec3, height: f64) -> Aabb {
        let half = self.width / 2.0;
        Aabb {
            min: at - DVec3::new(half, 0.0, half),
            max: at + DVec3::new(half, height, half),
        }
    }

    /// Puts them together without checking them. Nobody flies.
    pub fn from_fn(mut number: impl FnMut(&Ability) -> f64) -> Self {
        let mut abilities = Self {
            width: 0.0,
            height: 0.0,
            crouched_height: 0.0,
            eyes: 0.0,
            speed: 0.0,
            sprint_speed: 0.0,
            crouch_speed: 0.0,
            ground_acceleration: 0.0,
            air_acceleration: 0.0,
            gravity: 0.0,
            jump_speed: 0.0,
            max_fall: 0.0,
            step: 0.0,
            mantle: 0.0,
            mantle_speed: 0.0,
            reach: 0.0,
            flying: None,
        };
        for ability in &Ability::ALL {
            *(ability.field)(&mut abilities) = number(ability);
        }
        abilities
    }

    /// Whether somebody can be like this.
    pub fn check(&self) -> Result<(), BadAbility> {
        for ability in &Ability::ALL {
            if !ability.allows(ability.of(self)) {
                return Err(BadAbility {
                    name: ability.name,
                    problem: "it is out of its range",
                });
            }
        }
        let lower = self.height - self.crouched_height;
        let is_flight = |n: f64| (0.0..=100_000.0).contains(&n);
        let checks = [
            (
                "crouched_height",
                lower >= 0.0,
                "nobody can be higher while crouching than while standing",
            ),
            (
                "eyes",
                (lower..=self.height).contains(&self.eyes),
                "the eyes have to be inside the body, also while crouching",
            ),
            (
                "flying",
                (self.flying).is_none_or(|f| is_flight(f.speed) && is_flight(f.sprint_speed)),
                "nobody can fly that fast",
            ),
        ];
        match checks.into_iter().find(|(_, is_possible, _)| !is_possible) {
            Some((name, _, problem)) => Err(BadAbility { name, problem }),
            None => Ok(()),
        }
    }
}

impl Body {
    /// Someone who has just appeared there and does nothing yet.
    pub fn new(at: DVec3) -> Self {
        Self {
            at,
            velocity: DVec3::ZERO,
            on_ground: false,
            crouched: false,
            at_edge: false,
            button: Button::Free,
            climb: None,
        }
    }

    fn check(&self) -> Result<(), BadMover> {
        let is_place = |n: f64| n.abs() <= WORLD_LIMIT as f64;
        let is_speed = |n: f64| n.abs() <= MAX_SPEED;
        let climb = self.climb.map_or([0.0; 2], |climb| [climb.edge, climb.top]);
        let places = self.at.to_array().into_iter().chain(climb);
        let possible =
            places.into_iter().all(is_place) && self.velocity.to_array().into_iter().all(is_speed);
        possible.then_some(()).ok_or(BadMover::Body)
    }
}

impl Mover {
    /// Checks everything, so parts from anywhere can be used.
    pub fn new(space: SpaceId, body: Body, abilities: Abilities) -> Result<Self, BadMover> {
        abilities.check()?;
        body.check()?;
        Ok(Self {
            space,
            body,
            abilities,
        })
    }

    /// If this fails, nothing changes.
    pub fn set_abilities(&mut self, abilities: Abilities) -> Result<(), BadMover> {
        abilities.check()?;
        self.abilities = abilities;
        Ok(())
    }

    /// Puts the player somewhere else, where they stand still. If this fails, nothing changes.
    pub fn place(&mut self, to: InSpace<DVec3>) -> Result<(), BadMover> {
        let body = Body::new(to.pos);
        body.check()?;
        self.body = body;
        self.space = to.space;
        Ok(())
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn body(&self) -> &Body {
        &self.body
    }

    pub fn abilities(&self) -> &Abilities {
        &self.abilities
    }

    /// The voxel that the player stands in.
    pub fn voxel(&self) -> InSpace<VoxelPos> {
        let end = WORLD_LIMIT - 1;
        let [x, y, z] = (self.body.at.to_array()).map(|n| (n.floor() as i64).min(end));
        let pos = VoxelPos::new(x, y, z).expect("nobody can be outside the world");
        let space = self.space;
        InSpace { space, pos }
    }

    /// The space that the player takes up.
    pub fn bounds(&self) -> Aabb {
        self.abilities.bounds(self.body.at, self.height())
    }

    fn height(&self) -> f64 {
        match self.body.crouched {
            true => self.abilities.crouched_height,
            false => self.abilities.height,
        }
    }

    pub fn eyes(&self) -> DVec3 {
        let lower = self.abilities.height - self.height();
        self.body.at + DVec3::Y * (self.abilities.eyes - lower)
    }

    /// Whether some part of the target is close enough. Whether anything is in between does not
    /// matter.
    pub fn reaches(&self, target: &Target) -> bool {
        let pos = target.at.pos;
        let voxel = [pos.x(), pos.y(), pos.z()].map(|n| n as f64);
        let (corner, size) = match target.micro {
            None => (DVec3::from(voxel), 1.0),
            Some(micro) => {
                let size = 1.0 / MICRO_SIZE as f64;
                let cell = [micro.x(), micro.y(), micro.z()].map(f64::from);
                (DVec3::from(voxel) + DVec3::from(cell) * size, size)
            }
        };
        let eyes = self.eyes();
        let nearest = eyes.clamp(corner, corner + size);
        target.at.space == self.space && eyes.distance(nearest) <= self.abilities.reach
    }

    /// Moves for [`STEP`] seconds.
    pub fn step(&mut self, grid: &Grid, input: Input) {
        self.press(input.jump);
        if let Some(flight) = self.abilities.flying {
            self.fly(flight, input);
            return;
        }
        if self.body.button == Button::Reaching && !self.body.on_ground && self.body.climb.is_none()
        {
            self.body.climb = self.find_edge(grid, input.toward);
        }
        if let Some(climb) = self.body.climb {
            self.climb(grid, &climb);
            return;
        }
        self.change_height(grid, input.crouch);
        self.walk(grid, input);
    }

    fn press(&mut self, jump: bool) {
        self.body.button = match (jump, self.body.button) {
            (false, _) => Button::Free,
            (true, Button::Free) if self.body.on_ground => Button::Jumping,
            (true, Button::Free) => Button::Reaching,
            (true, button) => button,
        };
    }

    fn fly(&mut self, flight: Flight, input: Input) {
        let up = f64::from(i8::from(input.jump) - i8::from(input.crouch));
        let [x, z] = input.toward.map(|n| f64::from(n) / FULL);
        let direction = DVec3::new(x, up, z);
        let direction = direction / direction.length().max(1.0);
        let speed = match input.sprint {
            true => flight.sprint_speed,
            false => flight.speed,
        };
        let limit = DVec3::splat(WORLD_LIMIT as f64);
        let bounds = self.abilities.bounds(DVec3::ZERO, self.abilities.height);
        let target = self.body.at + direction * speed * STEP;
        self.body = Body {
            button: self.body.button,
            ..Body::new(target.clamp(-limit - bounds.min, limit - bounds.max))
        };
    }

    /// Whoever crouches gets up again as soon as there is room.
    fn change_height(&mut self, grid: &Grid, crouch: bool) {
        if crouch {
            self.body.crouched = true;
        } else if self.body.crouched {
            let head = self.body.at.y + self.abilities.height;
            let bounds = self.bounds();
            let ceiling = grid.sweep(self.space, &bounds, Face::YPos, head, solid(grid));
            self.body.crouched = ceiling.is_some();
        }
    }

    fn walk(&mut self, grid: &Grid, input: Input) {
        let Abilities { gravity, .. } = self.abilities;
        let start = self.body.at;
        let was_on_ground = self.body.on_ground;
        let jumps = was_on_ground && input.jump && self.body.button != Button::Used;
        self.accelerate(input);

        let before = match jumps {
            true => self.abilities.jump_speed,
            false => self.body.velocity.y,
        };
        let after = (before - gravity * STEP).max(-self.abilities.max_fall);
        let way = (before + after) / 2.0 * STEP;
        let blocked = self.go_to(grid, 1, self.body.at.y + way);
        self.body.velocity.y = if blocked { 0.0 } else { after };
        self.body.on_ground = blocked && way < 0.0;

        let walks = !jumps && (was_on_ground || self.body.on_ground);
        let unmoved = self.body;
        self.go_along(grid, walks);
        self.body.at_edge &= self.body.on_ground && self.body.at == start;
        if walks && input.crouch && !input.drop && !self.has_ground_ahead(grid) {
            self.stay_on_ground(grid, unmoved);
        }
    }

    /// Whether the player stands on ground that does not end where they go.
    fn has_ground_ahead(&self, grid: &Grid) -> bool {
        let velocity = DVec2::new(self.body.velocity.x, self.body.velocity.z);
        let way = velocity.normalize_or_zero() * TREAD;
        let mut ahead = *self;
        ahead.slide(grid, way.to_array());
        let lowest = self.body.at.y - self.abilities.step - UNIT;
        self.body.on_ground && ahead.go_to(grid, 1, lowest)
    }

    /// Repeats the way along x and z, but only as far as there is ground.
    fn stay_on_ground(&mut self, grid: &Grid, unmoved: Body) {
        let over = self.body;
        let [x, _, z] = unmoved.velocity.to_array();
        let mut along = [DVec3::X * x, DVec3::Z * z];
        if z.abs() > x.abs() {
            along.swap(0, 1);
        }
        for velocity in [along[0], along[1], DVec3::ZERO] {
            self.body = Body {
                velocity,
                at_edge: true,
                ..unmoved
            };
            self.go_along(grid, true);
            if self.has_ground_ahead(grid) {
                return;
            }
        }
        // It has disappeared from below them.
        self.body = over;
    }

    /// Moves along x and z. Whoever walks also follows the ground up and down.
    fn go_along(&mut self, grid: &Grid, walks: bool) {
        for (axis, blocked) in SIDEWAYS.into_iter().zip(self.go_sideways(grid, walks)) {
            if blocked {
                self.body.velocity[axis] = 0.0;
            }
        }

        if walks {
            let here = self.body.at.y;
            // Ground that is exactly at the end would not be in the way.
            let lowest = here - self.abilities.step - UNIT;
            self.body.on_ground = self.go_to(grid, 1, lowest);
            if self.body.on_ground {
                self.body.velocity.y = 0.0;
            } else {
                self.body.at.y = here;
            }
        }
    }

    /// Gets closer to the speed that the player wants.
    fn accelerate(&mut self, input: Input) {
        let abilities = &self.abilities;
        let speed = match (self.body.crouched, input.sprint) {
            (true, _) => abilities.crouch_speed,
            (false, true) => abilities.sprint_speed,
            (false, false) => abilities.speed,
        };
        let acceleration = match self.body.on_ground {
            true => abilities.ground_acceleration,
            false => abilities.air_acceleration,
        };
        let direction = DVec2::from(input.toward.map(|n| f64::from(n) / FULL));
        let wanted = direction / direction.length().max(1.0) * speed;
        let velocity = DVec2::new(self.body.velocity.x, self.body.velocity.z);
        let (change, most) = (wanted - velocity, acceleration * STEP);
        let new = match change.length() {
            length if length > most => velocity + change * (most / length),
            _ => wanted,
        };
        (self.body.velocity.x, self.body.velocity.z) = (new.x, new.y);
    }

    /// Moves along x and z, over low things if `walks` is set. Returns whether something was in
    /// the way along each of them.
    fn go_sideways(&mut self, grid: &Grid, walks: bool) -> [bool; 2] {
        let way = SIDEWAYS.map(|axis| self.body.velocity[axis] * STEP);
        let start = self.body.at;
        let blocked = self.slide(grid, way);
        if !walks || blocked == [false; 2] {
            return blocked;
        }

        let low = self.body.at;
        self.body.at = start;
        self.go_to(grid, 1, start.y + self.abilities.step);
        let is_deep = (0..2).filter(|&i| blocked[i]).all(|i| {
            let (axis, up) = (SIDEWAYS[i], way[i] > 0.0);
            let distance = (low[axis] - start[axis]).abs() + TREAD;
            self.sweep_sideways(grid, axis, up, distance).is_none()
        });
        let blocked_above = self.slide(grid, way);
        let distance = |at: DVec3| DVec2::new(at.x - start.x, at.z - start.z).length_squared();
        if is_deep && distance(self.body.at) > distance(low) {
            self.go_to(grid, 1, start.y);
            blocked_above
        } else {
            self.body.at = low;
            blocked
        }
    }

    fn slide(&mut self, grid: &Grid, way: [f64; 2]) -> [bool; 2] {
        let mut blocked = [false; 2];
        // The longer way first, so that corners are passed on the side that the player walks to.
        let first = usize::from(way[1].abs() > way[0].abs());
        for i in [first, 1 - first] {
            let axis = SIDEWAYS[i];
            blocked[i] = self.go_to(grid, axis, self.body.at[axis] + way[i]);
        }
        blocked
    }

    /// Where something is in the way within some distance.
    pub(crate) fn sweep_sideways(
        &self,
        grid: &Grid,
        axis: usize,
        up: bool,
        distance: f64,
    ) -> Option<f64> {
        let bounds = self.bounds();
        let end = match up {
            true => bounds.max[axis] + distance,
            false => bounds.min[axis] - distance,
        };
        grid.sweep(self.space, &bounds, face(axis, up), end, solid(grid))
    }

    /// Moves along one axis until the player is there or something is in the way. Returns whether
    /// that was the case.
    pub(crate) fn go_to(&mut self, grid: &Grid, axis: usize, target: f64) -> bool {
        let at = self.body.at[axis];
        if target == at {
            return false;
        }
        let up = target > at;
        let bounds = self.bounds();
        let around = self.abilities.bounds(DVec3::ZERO, self.height());
        let offset = match up {
            true => around.max[axis],
            false => around.min[axis],
        };
        match grid.sweep(
            self.space,
            &bounds,
            face(axis, up),
            target + offset,
            solid(grid),
        ) {
            None => {
                self.body.at[axis] = target;
                false
            }
            Some(stop) => {
                self.body.at[axis] = stop - offset;
                true
            }
        }
    }
}

pub(crate) fn face(axis: usize, up: bool) -> Face {
    Face::ALL[2 * axis + usize::from(up)]
}

/// What players cannot pass.
pub(crate) fn solid(grid: &Grid) -> impl Fn(MaterialId) -> bool {
    |material| grid.rules().materials.is_solid(material)
}
