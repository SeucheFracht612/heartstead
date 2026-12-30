//! Changes that happen as a whole or not at all.

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use glam::DVec3;
use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace, MicroPos, VoxelPos},
    time::WorldTime,
};
use hs_mod::{FieldId, Value};
use hs_sim::movement::{Abilities, BadMover, Mover};
use hs_world::{
    chunk::{Brick, Fluid},
    grid::{Batch, ChunkChange, Edit, EditError, Grid},
    material::MaterialId,
};

use crate::{
    memory::{Memory, MemoryError, Subject},
    players::Players,
};

/// Everything that the server owns.
#[derive(Debug)]
pub struct World {
    pub grid: Grid,
    pub time: WorldTime,
    pub players: Players,
    pub memory: Memory,
}

/// Changes to the world by one handler.
///
/// The handler sees its own changes at once. If it fails, all of them are taken back, and nobody
/// else ever sees them.
///
/// It owns the world for as long as it runs, because the code of a mod can only be given what it
/// can keep.
#[derive(Debug)]
pub struct Transaction {
    world: World,
    batch: Batch,
    /// What everything else that has changed was like before.
    movers: BTreeMap<PlayerId, Mover>,
    values: BTreeMap<(FieldId, Subject), Option<Value>>,
    /// How often a value was changed.
    remembered: usize,
    limits: Limits,
    too_many: bool,
}

/// How much one transaction can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub edits: usize,
    /// For how many changes of voxels there is still room, until mods have been told about them.
    pub room: usize,
}

/// What a transaction has changed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Changes {
    pub chunks: Vec<ChunkChange>,
    /// Values that somebody has set, or that are gone because their voxel is another one now.
    pub values: Vec<(FieldId, Subject)>,
}

impl Changes {
    /// All chunks in which something has changed, or what is remembered about a voxel.
    pub fn in_chunks(&self) -> BTreeSet<InSpace<ChunkPos>> {
        let chunks = self.chunks.iter().map(|change| change.at);
        let values = self.values.iter().filter_map(|(_, of)| match of {
            Subject::Voxel(at) => Some(at.chunk()),
            Subject::World | Subject::Player(_) => None,
        });
        chunks.chain(values).collect()
    }
}

/// Why a change was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WriteError {
    #[error(transparent)]
    Edit(#[from] EditError),
    /// Whatever the handler does now, the transaction will fail.
    #[error("a transaction can make at most {limit} changes")]
    TooMany { limit: usize },
    #[error("too many changes are still waiting for a reaction of mods")]
    NoRoom,
    #[error(transparent)]
    Mover(#[from] BadMover),
    #[error("this player is not here")]
    NoPlayer,
    #[error(transparent)]
    Memory(#[from] MemoryError),
}

impl World {
    /// Nobody is there yet, nobody remembers anything, and time has not started.
    pub fn new(grid: Grid) -> Self {
        Self {
            grid,
            time: WorldTime::default(),
            players: Players::default(),
            memory: Memory::default(),
        }
    }

    /// From now on, this player is here.
    pub fn join(&mut self, player: PlayerId, mover: Mover) {
        self.players.insert(player, mover);
        self.memory.meet(player);
    }

    /// Moves the world into a transaction, until that has [ended](Self::end).
    pub fn begin(&mut self, limits: Limits) -> Transaction {
        let nothing = Self::new(Grid::new(self.grid.rules().clone()));
        let mut world = mem::replace(self, nothing);
        Transaction {
            batch: world.grid.edit().pause(),
            world,
            movers: BTreeMap::new(),
            values: BTreeMap::new(),
            remembered: 0,
            limits,
            too_many: false,
        }
    }

    /// Takes the world back, with all changes if there is a result, and otherwise without any.
    pub fn end<T, E: From<WriteError>>(
        &mut self,
        transaction: Transaction,
        result: Result<T, E>,
    ) -> Result<(T, Changes), E> {
        let Transaction {
            world,
            batch,
            movers,
            values,
            limits,
            too_many,
            ..
        } = transaction;
        *self = world;
        let problem = match batch.len() > limits.room {
            _ if too_many => Some(limits.too_many()),
            true => Some(WriteError::NoRoom),
            false => None,
        };
        let result = result.and_then(|result| match problem {
            Some(problem) => Err(problem.into()),
            None => Ok(result),
        });
        let edit = self.grid.resume(batch);
        match result {
            Ok(result) => {
                let changes = Changes {
                    chunks: edit.commit(),
                    values: values.into_keys().collect(),
                };
                Ok((result, changes))
            }
            Err(error) => {
                // Without a commit, this takes its changes back.
                drop(edit);
                for (player, mover) in movers {
                    self.players.insert(player, mover);
                }
                for ((field, subject), before) in values {
                    self.memory.replace(field, subject, before);
                }
                Err(error)
            }
        }
    }

    pub(crate) fn transact<T, E: From<WriteError>>(
        &mut self,
        limits: Limits,
        run: impl FnOnce(&mut Transaction) -> Result<T, E>,
    ) -> Result<(T, Changes), E> {
        let mut transaction = self.begin(limits);
        let result = run(&mut transaction);
        self.end(transaction, result)
    }
}

impl Limits {
    fn too_many(self) -> WriteError {
        WriteError::TooMany { limit: self.edits }
    }
}

impl Transaction {
    /// The time does not change during a tick.
    pub fn time(&self) -> WorldTime {
        self.world.time
    }

    /// The world, including the changes made so far.
    pub fn grid(&self) -> &Grid {
        &self.world.grid
    }

    /// Everyone who is here, including the changes made so far.
    pub fn players(&self) -> &Players {
        &self.world.players
    }

    /// What mods remember, including the changes made so far.
    pub fn memory(&self) -> &Memory {
        &self.world.memory
    }

    /// A value, including the changes made so far. That of a voxel can only be read if it is
    /// loaded.
    pub fn recall(&self, field: FieldId, subject: Subject) -> Result<&Value, WriteError> {
        self.check_loaded(subject)?;
        Ok(self.world.memory.get(field, subject)?)
    }

    /// Changes a value for the mod with this ID. That of a voxel is gone as soon as the voxel gets
    /// another material.
    pub fn remember(
        &mut self,
        by: &str,
        field: FieldId,
        subject: Subject,
        value: Value,
    ) -> Result<(), WriteError> {
        self.check_loaded(subject)?;
        if !self.too_many {
            let before = self.world.memory.set(by, field, subject, value)?;
            self.values.entry((field, subject)).or_insert(before);
            self.remembered += 1;
            self.count();
        }
        self.check()
    }

    fn check_loaded(&self, subject: Subject) -> Result<(), EditError> {
        match subject {
            Subject::Voxel(at) if self.world.grid.cell(at).is_none() => {
                Err(EditError::Unloaded { chunk: at.chunk() })
            }
            _ => Ok(()),
        }
    }

    /// Changes what a player can do.
    pub fn set_abilities(
        &mut self,
        player: PlayerId,
        abilities: Abilities,
    ) -> Result<(), WriteError> {
        self.change_player(player, |mover| mover.set_abilities(abilities))
    }

    /// Puts a player somewhere else.
    pub fn move_player(&mut self, player: PlayerId, to: InSpace<DVec3>) -> Result<(), WriteError> {
        self.change_player(player, |mover| mover.place(to))
    }

    fn change_player(
        &mut self,
        player: PlayerId,
        change: impl FnOnce(&mut Mover) -> Result<(), BadMover>,
    ) -> Result<(), WriteError> {
        let mover = self.world.players.get_mut(player);
        let mover = mover.ok_or(WriteError::NoPlayer)?;
        let before = *mover;
        change(mover)?;
        self.movers.entry(player).or_insert(before);
        Ok(())
    }

    /// See [`Edit::set`].
    pub fn set(&mut self, at: InSpace<VoxelPos>, material: MaterialId) -> Result<bool, WriteError> {
        self.write(at, |edit| edit.set(at, material))
    }

    /// See [`Edit::set_micro`].
    pub fn set_micro(
        &mut self,
        at: InSpace<VoxelPos>,
        micro: MicroPos,
        material: MaterialId,
    ) -> Result<bool, WriteError> {
        self.write(at, |edit| edit.set_micro(at, micro, material))
    }

    /// See [`Edit::set_brick`].
    pub fn set_brick(
        &mut self,
        at: InSpace<VoxelPos>,
        parent: MaterialId,
        brick: Brick,
    ) -> Result<bool, WriteError> {
        self.write(at, |edit| edit.set_brick(at, parent, brick))
    }

    /// See [`Edit::set_fluid`].
    pub fn set_fluid(
        &mut self,
        at: InSpace<VoxelPos>,
        fluid: Option<Fluid>,
    ) -> Result<bool, WriteError> {
        self.write(at, |edit| edit.set_fluid(at, fluid))
    }

    fn write(
        &mut self,
        at: InSpace<VoxelPos>,
        write: impl FnOnce(&mut Edit) -> Result<bool, EditError>,
    ) -> Result<bool, WriteError> {
        self.check()?;
        let material = |grid: &Grid| grid.cell(at).map(|cell| cell.solid.material());
        // Hardly any voxel has some.
        let state = self.world.memory.fields_of(at);
        let before = (!state.is_empty()).then(|| material(&self.world.grid));
        let mut edit = self.world.grid.resume(mem::take(&mut self.batch));
        let result = write(&mut edit);
        self.batch = edit.pause();
        if before.is_some_and(|before| before != material(&self.world.grid)) {
            let subject = Subject::Voxel(at);
            for field in state {
                let value = self.world.memory.replace(field, subject, None);
                self.values.entry((field, subject)).or_insert(value);
            }
        }
        self.count();
        self.check()?;
        Ok(result?)
    }

    fn count(&mut self) {
        self.too_many = self.batch.len() + self.remembered > self.limits.edits;
    }

    fn check(&self) -> Result<(), WriteError> {
        match self.too_many {
            true => Err(self.limits.too_many()),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hs_core::{
        pos::SpaceId,
        rng::{Rng, Seed},
    };
    use hs_mod::{Content, Owner, Source};
    use hs_world::{
        chunk::Chunk,
        grid::{DEFAULT_MAX_REFINED, Rules},
        material::Materials,
    };

    use super::*;

    const STONE: MaterialId = MaterialId(1);
    const TEN: Limits = Limits {
        edits: 10,
        room: usize::MAX,
    };

    fn voxel(x: i64) -> InSpace<VoxelPos> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos: VoxelPos::new(x, 0, 0).unwrap(),
        }
    }

    fn world() -> World {
        let mut world = World {
            time: WorldTime(70),
            ..World::new(Grid::new(Rules {
                max_refined: DEFAULT_MAX_REFINED,
                materials: Arc::new(Materials::new([true])),
            }))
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

    /// Every way to change a voxel, at random. A plain list knows what has to be remembered.
    #[test]
    fn the_state_of_a_voxel_is_gone_as_soon_as_it_has_another_material() {
        const VOXELS: usize = 4;
        let manifest = "id = 'a'\nname = 'A'\nversion = '1.0.0'";
        let data = "[state.voxel.crop]\nversion = 1\n[state.voxel.crop.fields]\n\
                    growth = { type = 'integer', visible = 'server', default = 0 }\n\
                    water = { type = 'integer', visible = 'server', default = 0 }";
        let files = [("mod.toml", manifest), ("data/x.toml", data)];
        let content = Content::resolve(vec![Source {
            folder: "mods/a".into(),
            files: files.map(|(at, text)| (at.into(), text.into())).into(),
            ..Source::default()
        }]);
        let mut world = world();
        world.memory.use_content(&content.unwrap());
        let find = |name| world.memory.find(Owner::Voxel, "a:crop", name).unwrap();
        let fields = [find("growth"), find("water")];

        let mut rng = Rng::new(Seed(5));
        let mut state = [[0; 2]; VOXELS];
        let (mut lost, mut kept, mut failed) = (0, 0, 0);
        for _ in 0..3000 {
            let before = state;
            let done = world.transact(TEN, |transaction| {
                for _ in 0..1 + rng.below(4) {
                    let who = rng.below(VOXELS as u32) as usize;
                    let at = voxel(who as i64);
                    let some = MaterialId(rng.below(2) as u16);
                    let old = material(transaction.grid(), who as i64);
                    match rng.below(7) {
                        0 => transaction.set(at, some)?,
                        1 => transaction.set_micro(at, MicroPos::from_index(7).unwrap(), some)?,
                        2 => {
                            let split = rng.below(3) as usize * MicroPos::COUNT / 2;
                            let cells = (0..MicroPos::COUNT)
                                .map(|index| MaterialId(u16::from(index < split)));
                            let brick = Brick::from_cells(&cells.collect::<Vec<_>>());
                            transaction.set_brick(at, some, brick)?
                        }
                        3 => transaction.set_fluid(at, None)?,
                        _ => {
                            let (field, value) =
                                (rng.below(2) as usize, 1 + i64::from(rng.below(9)));
                            let subject = Subject::Voxel(at);
                            let new = Value::Integer(value);
                            transaction.remember("a", fields[field], subject, new)?;
                            state[who][field] = value;
                            continue;
                        }
                    };
                    if material(transaction.grid(), who as i64) != old {
                        lost += u32::from(state[who] != [0; 2]);
                        state[who] = [0; 2];
                    } else {
                        kept += u32::from(state[who] != [0; 2]);
                    }
                    for (who, state) in state.iter().enumerate() {
                        for (field, value) in fields.into_iter().zip(state) {
                            let subject = Subject::Voxel(voxel(who as i64));
                            let found = transaction.recall(field, subject);
                            assert_eq!(found, Ok(&Value::Integer(*value)));
                        }
                    }
                }
                match rng.below(3) {
                    0 => Err(WriteError::NoPlayer),
                    _ => Ok(()),
                }
            });
            if done.is_err() {
                failed += 1;
                state = before;
            }
            let at = voxel(0).pos.chunk();
            let chunk = InSpace {
                space: SpaceId::DEFAULT,
                pos: at,
            };
            // Without any state, there is nothing at all.
            let known = world.memory.chunk(chunk);
            assert!(known.is_none_or(|state| !state.is_empty()));
            let known = known.map_or(vec![], |state| state.iter().collect());
            let mut expected = vec![];
            for (who, state) in state.iter().enumerate() {
                for (field, value) in fields.into_iter().zip(state) {
                    if *value != 0 {
                        let at = voxel(who as i64).pos.local();
                        expected.push((at, field, Value::Integer(*value)));
                    }
                }
            }
            let known: Vec<_> = (known.into_iter())
                .map(|(at, field, value)| (at, field, value.clone()))
                .collect();
            assert_eq!(known, expected);
        }
        assert!(
            lost > 200 && kept > 200 && failed > 200,
            "{lost} {kept} {failed}"
        );
    }

    #[test]
    fn the_state_of_voxels_that_are_not_loaded_is_out_of_reach() {
        let mut world = world();
        let done = world.transact(TEN, |transaction| {
            let field = FieldId(0);
            let subject = Subject::Voxel(voxel(99));
            let value = Value::Integer(1);
            let refused = transaction.recall(field, subject).cloned().unwrap_err();
            assert!(matches!(
                refused,
                WriteError::Edit(EditError::Unloaded { .. })
            ));
            transaction.remember("a", field, subject, value)
        });
        assert!(matches!(
            done,
            Err(WriteError::Edit(EditError::Unloaded { .. }))
        ));
    }

    #[test]
    fn success_keeps_the_changes_and_reports_them() {
        let mut world = world();
        let done = world.transact(TEN, |transaction| {
            assert_eq!(transaction.time(), WorldTime(70));
            transaction.set(voxel(3), STONE)?;
            assert_eq!(material(transaction.grid(), 3), STONE);
            Ok::<_, WriteError>("result")
        });
        let (result, changes) = done.unwrap();
        assert_eq!((result, changes.chunks.len()), ("result", 1));
        assert_eq!(material(&world.grid, 3), STONE);
    }

    #[test]
    fn failure_takes_the_changes_back() {
        let mut world = world();
        let done = world.transact(TEN, |transaction| {
            transaction.set(voxel(3), STONE)?;
            transaction.set(voxel(99), STONE)?;
            Ok::<_, WriteError>(())
        });
        assert!(matches!(
            done,
            Err(WriteError::Edit(EditError::Unloaded { .. }))
        ));
        assert_eq!(material(&world.grid, 3), MaterialId::AIR);

        let unknown = MaterialId(2);
        let done = world.transact(TEN, |transaction| {
            transaction.set(voxel(3), STONE)?;
            transaction.set(voxel(4), unknown)
        });
        let refused = WriteError::Edit(EditError::UnknownMaterial(unknown));
        assert_eq!(done.unwrap_err(), refused);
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
                .transact(TEN, |transaction| change(transaction, 10))
                .is_ok()
        );
        world = self::world();
        let error = world
            .transact(TEN, |transaction| change(transaction, 11))
            .unwrap_err();
        assert_eq!(error, WriteError::TooMany { limit: 10 });
        assert_eq!(material(&world.grid, 3), MaterialId::AIR);
    }
}
