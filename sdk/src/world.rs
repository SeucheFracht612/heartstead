//! What handlers can do.

use hs_core::{id::PlayerId, pos::MicroPos, time::WorldTime};

use crate::{
    host,
    types::{Brick, Cell, Material, Place, Player, Result},
    value::{PlayerValue, Subject, Value, VoxelValue, WorldValue, checked},
};

/// The world, including everything that this handler has already changed.
///
/// Only the surroundings of players are loaded. Everything else cannot be read or changed.
#[derive(Debug)]
pub struct World(pub(crate) ());

impl World {
    /// `None` if that place is not loaded.
    pub fn cell(&self, at: Place) -> Option<Cell> {
        host::cell(at)
    }

    /// Whether there is a whole voxel of this material.
    pub fn is(&self, at: Place, material: Material) -> bool {
        self.cell(at) == Some(Cell::Whole(material))
    }

    /// Replaces a voxel, and returns whether that changed anything, as the other functions do.
    pub fn set(&mut self, at: Place, material: Material) -> Result<bool> {
        Ok(host::set(at, material)?)
    }

    /// `None` if that place is not loaded.
    pub fn micro(&self, at: Place, micro: MicroPos) -> Option<Material> {
        host::micro(at, micro)
    }

    /// Changes one microvoxel, and refines the voxel if that is necessary.
    pub fn set_micro(&mut self, at: Place, micro: MicroPos, material: Material) -> Result<bool> {
        Ok(host::set_micro(at, micro, material)?)
    }

    /// All microvoxels. In a whole voxel, they are all the same. `None` if that place is not
    /// loaded.
    pub fn brick(&self, at: Place) -> Option<Brick> {
        host::brick(at)
    }

    /// Replaces a voxel by a refined one that counts as `parent`. If all microvoxels are the
    /// same, it becomes a whole one of that material instead.
    ///
    /// This is much faster than changing microvoxels one by one.
    pub fn set_brick(&mut self, at: Place, parent: Material, brick: &Brick) -> Result<bool> {
        Ok(host::set_brick(at, parent, brick)?)
    }

    /// Everyone who is here, by ID.
    pub fn players(&self) -> Vec<Player> {
        host::players()
    }

    /// The time that has passed in this world.
    pub fn time(&self) -> WorldTime {
        host::time()
    }

    /// What a mod remembers about the world.
    pub fn get<T: Value>(&self, value: WorldValue<T>) -> T {
        let found = host::get(value.field, Subject::World);
        checked(found.expect("every field about the world has a value"))
    }

    /// Only possible for fields that this mod has declared.
    pub fn put<T: Value>(&mut self, value: WorldValue<T>, to: T) -> Result {
        Ok(host::put(value.field, Subject::World, to.into_any())?)
    }

    /// What a mod remembers about a player. Fails if the player has never been here.
    pub fn get_of<T: Value>(&self, value: PlayerValue<T>, player: PlayerId) -> Result<T> {
        Ok(checked(host::get(value.field, Subject::Player(player))?))
    }

    /// Only possible for fields that this mod has declared, and players who have been here.
    pub fn put_of<T: Value>(&mut self, value: PlayerValue<T>, player: PlayerId, to: T) -> Result {
        Ok(host::put(
            value.field,
            Subject::Player(player),
            to.into_any(),
        )?)
    }

    /// What a mod remembers about a voxel. Fails if that place is not loaded.
    pub fn get_at<T: Value>(&self, value: VoxelValue<T>, at: Place) -> Result<T> {
        Ok(checked(host::get(value.field, Subject::Voxel(at))?))
    }

    /// Only possible for fields that this mod has declared, and places that are loaded.
    ///
    /// As soon as the voxel gets another material, all of its fields have their defaults again.
    /// Whoever wants to keep a value reads it before that.
    pub fn put_at<T: Value>(&mut self, value: VoxelValue<T>, at: Place, to: T) -> Result {
        Ok(host::put(value.field, Subject::Voxel(at), to.into_any())?)
    }
}

/// Writes a line to the log of the server. There is room for about 20 per tick.
pub fn log(line: impl std::fmt::Display) {
    host::log(&line.to_string());
}
