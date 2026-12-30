//! What a world needs to last, and what of that is not in its save yet.

mod format;

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use hs_core::{
    id::PlayerId,
    pos::{ChunkPos, InSpace},
    rng::Seed,
};
use hs_mod::{Content, FieldId, Numbers, worldgen::StoredWorldgen};
use hs_persist::{Database, OpenError, Reader, Records, SaveError, Saved};
use hs_sim::movement::Abilities;
use hs_world::{
    chunk::Chunk,
    encode::Codec,
    grid::{Grid, Rules},
    material::MaterialId,
};

use crate::{
    memory::{ChunkState, Subject},
    mods::Change,
    transaction::World,
};

/// What a world is like from its beginning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub seed: Seed,
    /// How many refined voxels a chunk can have.
    pub max_refined: usize,
    /// Whether all land that somebody has seen stays forever, and not only what they have changed.
    /// This can change later.
    pub save_all: bool,
}

/// A mod that a world had when it was saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedMod {
    pub id: String,
    pub version: String,
}

/// Why a server has stopped for good.
#[derive(Debug, thiserror::Error)]
pub enum Broken {
    #[error("the world cannot be saved: {0}")]
    Saving(SaveError),
    #[error("the world cannot be loaded: {0}")]
    Loading(SaveError),
}

/// The save of a world, and everything that still has to get there. Nobody else can open it
/// meanwhile.
pub struct Save {
    database: Database,
    about: Option<About>,
    mods: Vec<UsedMod>,
    numbers: Numbers,
    land: Option<StoredWorldgen>,
    /// Whether the land is still the one with which the world was opened.
    has_old_land: bool,
    /// What the next save has to write because of the functions of this type.
    pending: Vec<Write>,
    chunks: Chunks,
    /// About players and the world.
    values: BTreeSet<(FieldId, Subject)>,
    /// Those who have gone, or who are different although they are not here.
    players: BTreeSet<PlayerId>,
    /// What everybody can do, according to the last save.
    usual: Option<Abilities>,
    /// Changes that mods had not heard of in the last save.
    waiting: Vec<Change>,
    /// When the next one is due.
    next: Instant,
    last: Option<(Instant, Saved)>,
}

type Write = Box<dyn FnOnce(&mut Records) -> Result<(), SaveError> + Send>;

/// A chunk with everything that mods remember about its voxels.
#[derive(Clone)]
pub(crate) struct Kept {
    pub chunk: Chunk,
    pub state: Option<Arc<ChunkState>>,
}

/// Where a chunk is that is not loaded.
pub(crate) enum Source {
    /// Not in the save yet.
    Kept(Kept),
    /// In the save, or nobody has changed it.
    Reader(Reader),
    /// Somebody has removed it, so it has to be made again. The save may not know that.
    Nowhere,
}

/// Chunks that differ from those in the save.
#[derive(Default)]
struct Chunks {
    /// Since the last save has begun.
    changed: BTreeMap<InSpace<ChunkPos>, IsThere>,
    /// What the save writes that is running now.
    writing: BTreeMap<InSpace<ChunkPos>, IsThere>,
    /// Those of both that are not loaded any more, as they were then. Some may have been loaded
    /// again, but nobody has changed them since.
    unloaded: BTreeMap<InSpace<ChunkPos>, Kept>,
}

/// Otherwise, it has been removed.
type IsThere = bool;

impl Save {
    /// Opens the world in this folder. If there is none, one can be [created](Self::create).
    pub fn open(folder: &Path) -> Result<Self, OpenError> {
        Self::new(Database::open(folder, format::FORMAT)?)
    }

    /// For a new world that disappears with this.
    pub fn temporary() -> Result<Self, OpenError> {
        Self::new(Database::temporary(format::FORMAT)?)
    }

    fn new(database: Database) -> Result<Self, OpenError> {
        let reader = database.reader();
        let failed = |source| OpenError::Database {
            path: database.folder().to_owned(),
            source,
        };
        let numbers = format::numbers(&reader).map_err(failed)?;
        if !numbers.is_possible() {
            let what = "the names of all materials";
            return Err(failed(SaveError::Damaged(what.into())));
        }
        let land = format::land(&reader).map_err(failed)?;
        Ok(Self {
            about: format::about(&reader).map_err(failed)?,
            mods: format::mods(&reader).map_err(failed)?,
            numbers,
            has_old_land: land.is_some(),
            land,
            pending: vec![],
            chunks: Chunks::default(),
            values: BTreeSet::new(),
            players: BTreeSet::new(),
            usual: None,
            waiting: vec![],
            next: Instant::now(),
            last: None,
            database,
        })
    }

    pub fn folder(&self) -> &Path {
        self.database.folder()
    }

    /// `None` if there is no world yet.
    pub fn about(&self) -> Option<&About> {
        self.about.as_ref()
    }

    /// Those that the world had the last time.
    pub fn mods(&self) -> &[UsedMod] {
        &self.mods
    }

    /// All materials and fields that the world has ever had.
    pub fn numbers(&self) -> &Numbers {
        &self.numbers
    }

    /// What makes the land of this world. `None` if it has nothing yet.
    pub fn land(&self) -> Option<&StoredWorldgen> {
        self.land.as_ref()
    }

    /// How long ago the last save was, and what it has written. `None` if there was none since the
    /// world has been opened.
    pub fn last(&self) -> Option<(Duration, Saved)> {
        self.last.map(|(at, saved)| (at.elapsed(), saved))
    }

    /// Creates a world, which begins to exist with the first save.
    ///
    /// # Panics
    /// If there already is one.
    pub fn create(&mut self, about: About) {
        assert!(self.about.is_none(), "there already is a world");
        self.set_about(about);
    }

    /// From now on, all land that somebody sees stays forever.
    ///
    /// # Panics
    /// If there is no world yet.
    pub fn save_all(&mut self) {
        let about = self.about.clone().expect(CREATED);
        self.set_about(About {
            save_all: true,
            ..about
        });
    }

    fn set_about(&mut self, about: About) {
        self.about = Some(about.clone());
        self.write(move |records| format::put_about(records, &about));
    }

    /// From now on, this makes the land of the world. If the world had another one when it was
    /// opened, a copy of its last save stays next to it, as `before_new_land.db`. That replaces an
    /// older copy.
    pub fn set_land(&mut self, land: StoredWorldgen) -> Result<(), SaveError> {
        let known = self.land.as_ref().map(|land| &land.generators);
        if known == Some(&land.generators) {
            return Ok(());
        }
        let before = known.map_or(0, Vec::len);
        if self.has_old_land {
            self.database.copy("before_new_land")?;
            self.has_old_land = false;
        }
        self.land = Some(land.clone());
        self.write(move |records| format::put_land(records, &land, before));
        Ok(())
    }

    /// The world as it was saved the last time, with this content, which has to continue
    /// [its numbers](Self::numbers). Chunks are loaded later, by the server.
    ///
    /// `usual` is what everybody can do now.
    ///
    /// # Panics
    /// If there is no world yet.
    pub fn world(&mut self, content: &Content, usual: &Abilities) -> Result<World, SaveError> {
        self.use_content(content);
        let about = self.about.as_ref().expect(CREATED);
        let reader = self.database.reader();
        let mut world = World::new(Grid::new(Rules {
            max_refined: about.max_refined,
            materials: Arc::new(content.materials()),
        }));
        world.time = format::time(&reader)?;
        world.memory.use_content(content);
        for (player, mover) in format::players(&reader, usual)? {
            world.join(player, mover);
            world.players.leave(player);
        }
        for (field, subject, value) in format::values(&reader)? {
            world.memory.replace(field, subject, Some(value));
        }
        let count = content.material_count();
        let replaced = content.replaced();
        self.waiting = format::waiting(&reader)?;
        for Change { before, .. } in &mut self.waiting {
            if usize::from(before.0) >= count {
                let what = "a change that mods still have to hear of";
                return Err(SaveError::Damaged(what.into()));
            }
            *before = replaced.get(before).copied().unwrap_or(*before);
        }
        Ok(world)
    }

    /// Changes that mods had not heard of in the last save. After that, the server has them.
    pub(crate) fn take_waiting(&mut self) -> Vec<Change> {
        mem::take(&mut self.waiting)
    }

    /// The save has to know the numbers of everything in the world.
    pub(crate) fn use_content(&mut self, content: &Content) {
        let mods = content.mods().iter().map(|one| UsedMod {
            id: one.id.clone(),
            version: one.version.to_string(),
        });
        let mods: Vec<_> = mods.collect();
        if mods != self.mods {
            self.mods = mods.clone();
            self.write(move |records| format::put_mods(records, &mods));
        }
        let numbers = content.numbers();
        let known = mem::replace(&mut self.numbers, numbers.clone());
        self.write(move |records| {
            for (number, material) in numbers.materials.iter().enumerate() {
                if known.materials.get(number) != Some(material) {
                    format::put_material(records, number, material)?;
                }
            }
            for (number, field) in numbers.fields.iter().enumerate() {
                if known.fields.get(number) != Some(field) {
                    format::put_field(records, number, field)?;
                }
            }
            Ok(())
        });
    }

    fn write(
        &mut self,
        write: impl FnOnce(&mut Records) -> Result<(), SaveError> + Send + 'static,
    ) {
        self.pending.push(Box::new(write));
    }

    pub(crate) fn note_value(&mut self, field: FieldId, subject: Subject) {
        self.values.insert((field, subject));
    }

    /// Whoever is here is saved in any case.
    pub(crate) fn note_player(&mut self, player: PlayerId) {
        self.players.insert(player);
    }

    /// A loaded chunk differs from the one in the save.
    pub(crate) fn note_chunk(&mut self, at: InSpace<ChunkPos>) {
        self.chunks.note(at, true);
    }

    /// Nothing that somebody has done in this chunk counts any more.
    pub(crate) fn forget_chunk(&mut self, at: InSpace<ChunkPos>) {
        self.chunks.note(at, false);
    }

    /// A chunk that somebody has changed is no longer loaded.
    pub(crate) fn unload(&mut self, at: InSpace<ChunkPos>, chunk: Kept) {
        if self.chunks.is_there(at) == Some(true) {
            self.chunks.unloaded.insert(at, chunk);
        }
    }

    /// Where to look for a chunk that is not loaded.
    pub(crate) fn find(&self, at: InSpace<ChunkPos>) -> Source {
        match self.chunks.is_there(at) {
            None => Source::Reader(self.database.reader()),
            Some(false) => Source::Nowhere,
            Some(true) => {
                let kept = self.chunks.unloaded.get(&at);
                Source::Kept(kept.expect("it is not loaded").clone())
            }
        }
    }

    /// How many chunks only wait for a save.
    pub(crate) fn unloaded(&self) -> usize {
        self.chunks.unloaded.len()
    }

    pub(crate) fn is_due(&self) -> bool {
        Instant::now() >= self.next
    }

    pub(crate) fn is_saving(&self) -> bool {
        self.database.is_saving()
    }

    /// Fails if the last save did.
    pub(crate) fn poll(&mut self) -> Result<(), SaveError> {
        let result = self.database.poll();
        self.finish(result)
    }

    /// The same, but waits for it if it is still running.
    pub(crate) fn wait(&mut self) -> Result<(), SaveError> {
        let result = self.database.wait();
        self.finish(result)
    }

    fn finish(&mut self, result: Option<Result<Saved, SaveError>>) -> Result<(), SaveError> {
        let Some(saved) = result.transpose()? else {
            return Ok(());
        };
        self.last = Some((Instant::now(), saved));
        let Chunks {
            changed,
            writing,
            unloaded,
        } = &mut self.chunks;
        writing.clear();
        unloaded.retain(|at, _| changed.contains_key(at));
        Ok(())
    }

    /// Begins to write everything that is not in the save yet. The next save is due after `time`.
    ///
    /// # Panics
    /// If another one is still running.
    pub(crate) fn begin(
        &mut self,
        world: &World,
        usual: &Abilities,
        waiting: Vec<Change>,
        time: Duration,
    ) {
        self.next = Instant::now() + time;
        let pending = mem::take(&mut self.pending);

        let here = world.players.iter().map(|(player, _)| player);
        let mut players = mem::take(&mut self.players);
        players.extend(here);
        let usual = *usual;
        if self.usual.replace(usual) != Some(usual) {
            players.extend(world.players.away().map(|(player, _)| player));
        }
        let mover = |player| {
            let mover = world
                .players
                .get(player)
                .or(world.players.find_away(player));
            (player, *mover.expect("nobody is ever forgotten"))
        };
        let players: Vec<_> = players.into_iter().map(mover).collect();

        let values = mem::take(&mut self.values).into_iter();
        let values = values.map(|(field, subject)| {
            let player = match subject {
                Subject::World => None,
                Subject::Player(player) => Some(player),
                Subject::Voxel(_) => unreachable!("they belong to their chunk"),
            };
            let value = world.memory.stored(field, subject);
            (field, player, value.expect("somebody has set it").clone())
        });
        let values: Vec<_> = values.collect();

        debug_assert!(self.chunks.writing.is_empty());
        self.chunks.writing = mem::take(&mut self.chunks.changed);
        let chunks = self.chunks.writing.iter().map(|(&at, &is_there)| {
            let loaded = || {
                let chunk = world.grid.chunk(at).expect("it is loaded").clone();
                let state = world.memory.chunk(at).cloned();
                Kept { chunk, state }
            };
            let kept = self.chunks.unloaded.get(&at).cloned();
            (at, is_there.then(|| kept.unwrap_or_else(loaded)))
        });
        let chunks: Vec<_> = chunks.collect();

        let time = world.time;
        let rules = world.grid.rules().clone();
        self.database.begin(move |records| {
            for write in pending {
                write(records)?;
            }
            format::put_time(records, time)?;
            format::put_waiting(records, &waiting)?;
            format::put_abilities(records, &usual)?;
            for (player, mover) in players {
                format::put_player(records, player, &mover)?;
            }
            for (field, player, value) in values {
                format::put_value(records, field, player, &value)?;
            }
            let mut codec = Codec::new(rules);
            for (at, chunk) in chunks {
                match chunk {
                    Some(Kept { chunk, state }) => {
                        format::put_chunk(records, at, &chunk, state.as_deref(), &mut codec)?;
                    }
                    None => format::remove_chunk(records, at)?,
                }
            }
            Ok(())
        });
    }
}

const CREATED: &str = "somebody has created a world";

impl Chunks {
    /// From now on, the chunk differs from the save.
    fn note(&mut self, at: InSpace<ChunkPos>, is_there: IsThere) {
        self.changed.insert(at, is_there);
        self.unloaded.remove(&at);
    }

    /// `None` if it is as in the save.
    fn is_there(&self, at: InSpace<ChunkPos>) -> Option<IsThere> {
        let latest = self.changed.get(&at).or_else(|| self.writing.get(&at));
        latest.copied()
    }
}

/// Reads a chunk from the save. `None` if nobody has changed it. `replaced` has all materials that
/// are another one now.
pub(crate) fn read_chunk(
    reader: &Reader,
    at: InSpace<ChunkPos>,
    rules: Rules,
    replaced: &BTreeMap<MaterialId, MaterialId>,
) -> Result<Option<Kept>, SaveError> {
    let Some((mut chunk, mut state)) = format::chunk(reader, at, &mut Codec::new(rules))? else {
        return Ok(None);
    };
    if !replaced.is_empty() {
        let before = chunk.clone();
        chunk.replace_materials(replaced);
        // The state of a voxel is gone with its material, but not if that only has another name.
        // With their materials, all parts of a refined voxel can become the same.
        if let Some(state) = &mut state {
            state.retain(|at| {
                let [old, new] = [&before, &chunk].map(|chunk| chunk.cell(at).solid.material());
                *replaced.get(&old).unwrap_or(&old) == new
            });
        }
    }
    let state = state.filter(|state| !state.is_empty()).map(Arc::new);
    Ok(Some(Kept { chunk, state }))
}
