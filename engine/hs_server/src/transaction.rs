//! Changes that happen as a whole or not at all.

use hs_core::{
    pos::{InSpace, MicroPos, VoxelPos},
    time::WorldTime,
};
use hs_world::{
    chunk::{Brick, Fluid},
    grid::{ChunkChange, Edit, EditError, Grid},
    material::MaterialId,
};

/// Everything that the server owns.
#[derive(Debug, Default)]
pub struct World {
    pub grid: Grid,
    pub time: WorldTime,
}

/// Changes to the world by one handler.
///
/// The handler sees its own changes at once. If it fails, all of them are taken back, and nobody
/// else ever sees them.
#[derive(Debug)]
pub struct Transaction<'a> {
    edit: Edit<'a>,
    time: WorldTime,
    max_edits: usize,
    too_many: bool,
}

/// Why a change was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WriteError {
    #[error(transparent)]
    Edit(#[from] EditError),
    /// Whatever the handler does now, the transaction will fail.
    #[error("a transaction can make at most {limit} changes")]
    TooMany { limit: usize },
}

impl World {
    pub(crate) fn transact<T, E: From<WriteError>>(
        &mut self,
        max_edits: usize,
        run: impl FnOnce(&mut Transaction) -> Result<T, E>,
    ) -> Result<(T, Vec<ChunkChange>), E> {
        let mut transaction = Transaction {
            edit: self.grid.edit(),
            time: self.time,
            max_edits,
            too_many: false,
        };
        // Without a commit, dropping the transaction takes everything back.
        let result = run(&mut transaction)?;
        if transaction.too_many {
            return Err(WriteError::TooMany { limit: max_edits }.into());
        }
        Ok((result, transaction.edit.commit()))
    }
}

impl Transaction<'_> {
    /// The time does not change during a tick.
    pub fn time(&self) -> WorldTime {
        self.time
    }

    /// The world, including the changes made so far.
    pub fn grid(&self) -> &Grid {
        self.edit.grid()
    }

    /// See [`Edit::set`].
    pub fn set(&mut self, at: InSpace<VoxelPos>, material: MaterialId) -> Result<bool, WriteError> {
        self.write(|edit| edit.set(at, material))
    }

    /// See [`Edit::set_micro`].
    pub fn set_micro(
        &mut self,
        at: InSpace<VoxelPos>,
        micro: MicroPos,
        material: MaterialId,
    ) -> Result<bool, WriteError> {
        self.write(|edit| edit.set_micro(at, micro, material))
    }

    /// See [`Edit::set_brick`].
    pub fn set_brick(
        &mut self,
        at: InSpace<VoxelPos>,
        parent: MaterialId,
        brick: Brick,
    ) -> Result<bool, WriteError> {
        self.write(|edit| edit.set_brick(at, parent, brick))
    }

    /// See [`Edit::set_fluid`].
    pub fn set_fluid(
        &mut self,
        at: InSpace<VoxelPos>,
        fluid: Option<Fluid>,
    ) -> Result<bool, WriteError> {
        self.write(|edit| edit.set_fluid(at, fluid))
    }

    fn write(
        &mut self,
        write: impl FnOnce(&mut Edit) -> Result<bool, EditError>,
    ) -> Result<bool, WriteError> {
        if !self.too_many {
            let changed = write(&mut self.edit)?;
            self.too_many = self.edit.len() > self.max_edits;
            if !self.too_many {
                return Ok(changed);
            }
        }
        Err(WriteError::TooMany {
            limit: self.max_edits,
        })
    }
}

#[cfg(test)]
mod tests {
    use hs_core::pos::{ChunkPos, SpaceId};
    use hs_world::chunk::Chunk;

    use super::*;

    const STONE: MaterialId = MaterialId(1);

    fn voxel(x: i64) -> InSpace<VoxelPos> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos: VoxelPos::new(x, 0, 0).unwrap(),
        }
    }

    fn world() -> World {
        let mut world = World {
            time: WorldTime(70),
            ..World::default()
        };
        let at = InSpace {
            space: SpaceId::DEFAULT,
            pos: ChunkPos::new(0, 0, 0).unwrap(),
        };
        world.grid.insert(at, Chunk::uniform(MaterialId::AIR));
        world
    }

    fn material(grid: &Grid, x: i64) -> MaterialId {
        grid.cell(voxel(x)).unwrap().solid.material()
    }

    #[test]
    fn success_keeps_the_changes_and_reports_them() {
        let mut world = world();
        let done = world.transact(10, |transaction| {
            assert_eq!(transaction.time(), WorldTime(70));
            transaction.set(voxel(3), STONE)?;
            assert_eq!(material(transaction.grid(), 3), STONE);
            Ok::<_, WriteError>("result")
        });
        let (result, changes) = done.unwrap();
        assert_eq!((result, changes.len()), ("result", 1));
        assert_eq!(material(&world.grid, 3), STONE);
    }

    #[test]
    fn failure_takes_the_changes_back() {
        let mut world = world();
        let done = world.transact(10, |transaction| {
            transaction.set(voxel(3), STONE)?;
            transaction.set(voxel(99), STONE)?;
            Ok::<_, WriteError>(())
        });
        assert!(matches!(
            done,
            Err(WriteError::Edit(EditError::Unloaded { .. }))
        ));
        assert_eq!(material(&world.grid, 3), MaterialId::AIR);
    }

    #[test]
    fn too_many_changes_fail_even_if_the_handler_ignores_it() {
        let mut world = world();
        let change = |transaction: &mut Transaction, count| {
            for x in 0..count {
                let _ = transaction.set(voxel(x), STONE);
            }
            Ok::<_, WriteError>(())
        };
        assert!(
            world
                .transact(10, |transaction| change(transaction, 10))
                .is_ok()
        );
        world = self::world();
        let error = world
            .transact(10, |transaction| change(transaction, 11))
            .unwrap_err();
        assert_eq!(error, WriteError::TooMany { limit: 10 });
        assert_eq!(material(&world.grid, 3), MaterialId::AIR);
    }
}
