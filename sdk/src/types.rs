//! What mods talk about.

use std::fmt;

use hs_core::{
    id::PlayerId,
    pos::{Face, MicroPos, SpaceId},
};

/// Why something did not work, in words.
///
/// Every other error becomes one with `?`, and a text with `.into()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub(crate) String);

pub type Result<T = (), E = Error> = std::result::Result<T, E>;

impl<T: fmt::Display> From<T> for Error {
    fn from(reason: T) -> Self {
        Self(reason.to_string())
    }
}

impl Error {
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// A material, for as long as the mods stay loaded. To remember one for longer, put it into a
/// field of the type `material`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Material(pub(crate) u16);

impl Material {
    pub const AIR: Self = Self(0);
}

/// A voxel. It may lie outside the world, where nothing is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    pub space: SpaceId,
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

impl Place {
    /// A voxel of the space where everyone starts.
    pub const fn new(x: i64, y: i64, z: i64) -> Self {
        let space = SpaceId::DEFAULT;
        Self { space, x, y, z }
    }

    pub fn offset(self, x: i64, y: i64, z: i64) -> Self {
        Self {
            x: self.x.saturating_add(x),
            y: self.y.saturating_add(y),
            z: self.z.saturating_add(z),
            ..self
        }
    }

    pub fn up(self) -> Self {
        self.offset(0, 1, 0)
    }

    pub fn down(self) -> Self {
        self.offset(0, -1, 0)
    }

    /// The voxel behind this face.
    pub fn next_to(self, face: Face) -> Self {
        let [x, y, z] = face.normal();
        self.offset(x, y, z)
    }

    /// The six voxels that touch a face of this one.
    pub fn neighbors(self) -> [Self; 6] {
        Face::ALL.map(|face| self.next_to(face))
    }
}

/// What is in a voxel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Whole(Material),
    /// It has microvoxels. As a whole, it counts as this material.
    Refined(Material),
}

impl Cell {
    /// The material that the voxel counts as.
    pub fn material(self) -> Material {
        match self {
            Self::Whole(material) | Self::Refined(material) => material,
        }
    }
}

/// The microvoxels of one voxel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brick {
    /// One for each, by index.
    pub(crate) cells: Vec<Material>,
}

impl Brick {
    pub fn filled(material: Material) -> Self {
        let cells = vec![material; MicroPos::COUNT];
        Self { cells }
    }

    pub fn get(&self, at: MicroPos) -> Material {
        self.cells[at.index()]
    }

    pub fn set(&mut self, at: MicroPos, material: Material) {
        self.cells[at.index()] = material;
    }

    pub fn iter(&self) -> impl Iterator<Item = (MicroPos, Material)> {
        let place = |index| MicroPos::from_index(index).expect("there are not more");
        let cells = self.cells.iter().enumerate();
        cells.map(move |(index, material)| (place(index), *material))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (MicroPos, &mut Material)> {
        let place = |index| MicroPos::from_index(index).expect("there are not more");
        let cells = self.cells.iter_mut().enumerate();
        cells.map(move |(index, material)| (place(index), material))
    }
}

/// A voxel that has changed. Meanwhile, it may have changed again, or back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub at: Place,
    /// What the voxel counted as before.
    pub before: Material,
}

/// What a player points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub at: Place,
    /// The microvoxel, if that is what it is about.
    pub micro: Option<MicroPos>,
}

/// Who sent a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caller {
    pub player: PlayerId,
    /// The player can reach it.
    pub target: Option<Target>,
}

/// Someone who is here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Player {
    pub id: PlayerId,
    pub space: SpaceId,
    /// The middle between both feet, as x, y, and z in metres.
    pub feet: [f64; 3],
    pub width: f64,
    pub height: f64,
}
