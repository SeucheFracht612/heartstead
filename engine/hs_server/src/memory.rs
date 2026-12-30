//! What mods remember about the world, players, and voxels, in the fields that they have declared.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hs_core::{
    id::{Name, PlayerId},
    pos::{ChunkPos, InSpace, LocalPos, VoxelPos},
};
use hs_mod::{Content, FieldId, Kind, Owner, Value};

/// How much can be remembered about the voxels of one chunk, in bytes.
pub const MAX_CHUNK_STATE: usize = 1 << 20;

/// What a value is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
    World,
    Player(PlayerId),
    Voxel(InSpace<VoxelPos>),
}

/// Every value that a mod can ask for, and nothing that it has only calculated. A value that
/// nobody has set is the default of its field.
///
/// Values never disappear by themselves. If a field is gone, or can no longer have its value, this
/// stays until somebody sets another one.
#[derive(Debug, Default)]
pub struct Memory {
    fields: Fields,
    /// By the player that they are about. `None` if they are about the world.
    values: BTreeMap<(Option<PlayerId>, FieldId), Value>,
    /// About voxels, for loaded chunks. Those without any are left out.
    chunks: BTreeMap<InSpace<ChunkPos>, Arc<ChunkState>>,
    /// Everyone who has ever been here.
    met: BTreeSet<PlayerId>,
}

/// What mods remember about the voxels of a chunk.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChunkState {
    values: BTreeMap<(LocalPos, FieldId), Value>,
    /// What all of them count as.
    bytes: usize,
}

/// Every field about the world, players, or voxels, by number. `None` for those that no mod has
/// any more, and for those that are about something else.
#[derive(Debug, Default)]
pub(crate) struct Fields(Vec<Option<Field>>);

#[derive(Debug)]
struct Field {
    owner: Owner,
    state: Name,
    name: String,
    kind: Kind,
    default: Value,
}

/// Why a mod cannot read or change a value, in words for its author.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MemoryError {
    #[error("there is no such field")]
    NoField,
    #[error("the field `{0}` is about players")]
    AboutPlayers(String),
    #[error("the field `{0}` is about the world")]
    AboutWorld(String),
    #[error("the field `{0}` is about voxels")]
    AboutVoxels(String),
    #[error("this player has never been here")]
    NotMet,
    #[error("only `{owner}` can change `{field}`")]
    Foreign { owner: String, field: String },
    #[error("the field `{field}` cannot have this value: {problem}")]
    Unfit { field: String, problem: String },
    #[error("the state of all voxels in a chunk can have at most {} KiB", MAX_CHUNK_STATE >> 10)]
    ChunkFull,
}

impl ChunkState {
    /// What a value counts as, including its place.
    fn cost(value: &Value) -> usize {
        let more = match value {
            Value::Text(text) | Value::Choice(text) => text.len(),
            Value::Bytes(bytes) => bytes.len(),
            Value::Material(name) => name.as_str().len(),
            _ => 0,
        };
        16 + more
    }

    /// Returns what was there before.
    fn put(&mut self, at: LocalPos, field: FieldId, value: Option<Value>) -> Option<Value> {
        self.bytes += value.as_ref().map_or(0, Self::cost);
        let before = match value {
            Some(value) => self.values.insert((at, field), value),
            None => self.values.remove(&(at, field)),
        };
        self.bytes -= before.as_ref().map_or(0, Self::cost);
        before
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Keeps only what is about these voxels.
    pub(crate) fn retain(&mut self, is_kept: impl Fn(LocalPos) -> bool) {
        self.values.retain(|(at, _), _| is_kept(*at));
        self.bytes = self.values.values().map(Self::cost).sum();
    }

    /// By place and field.
    pub fn iter(&self) -> impl Iterator<Item = (LocalPos, FieldId, &Value)> {
        let values = self.values.iter();
        values.map(|(&(at, field), value)| (at, field, value))
    }

    fn of(&self, at: LocalPos) -> impl Iterator<Item = (FieldId, &Value)> {
        let all = (at, FieldId(0))..=(at, FieldId(u32::MAX));
        self.values
            .range(all)
            .map(|((_, field), value)| (*field, value))
    }
}

/// The last value for the same voxel and field counts.
impl FromIterator<(LocalPos, FieldId, Value)> for ChunkState {
    fn from_iter<T: IntoIterator<Item = (LocalPos, FieldId, Value)>>(values: T) -> Self {
        let mut state = Self::default();
        for (at, field, value) in values {
            state.put(at, field, Some(value));
        }
        state
    }
}

impl Fields {
    pub fn new(content: &Content) -> Self {
        let count = u32::try_from(content.field_count()).expect("nobody has so many fields");
        let fields = (0..count).map(|number| {
            let (state, name, field) = content.field(FieldId(number))?;
            matches!(state.owner, Owner::World | Owner::Player | Owner::Voxel).then(|| Field {
                owner: state.owner,
                state: state.name.clone(),
                name: name.to_owned(),
                kind: field.kind.clone(),
                default: field.default.clone(),
            })
        });
        Self(fields.collect())
    }

    pub fn find(&self, owner: Owner, state: &str, name: &str) -> Option<FieldId> {
        let is_it = |field: &Option<Field>| {
            field.as_ref().is_some_and(|field| {
                field.owner == owner && field.state.as_str() == state && field.name == name
            })
        };
        let place = self.0.iter().position(is_it)?;
        Some(FieldId(place as u32))
    }

    fn get(&self, field: FieldId) -> Option<&Field> {
        self.0.get(field.0 as usize)?.as_ref()
    }

    pub fn kind(&self, field: FieldId) -> Option<&Kind> {
        Some(&self.get(field)?.kind)
    }
}

impl Memory {
    /// From now on, has the fields of this content, which has to continue the last one.
    pub fn use_content(&mut self, content: &Content) {
        self.fields = Fields::new(content);
    }

    /// From now on, there are values about this player.
    pub fn meet(&mut self, player: PlayerId) {
        self.met.insert(player);
    }

    pub fn find(&self, owner: Owner, state: &str, name: &str) -> Option<FieldId> {
        self.fields.find(owner, state, name)
    }

    /// Nobody checks whether a voxel is loaded. If it is not, this is the default.
    pub fn get(&self, field: FieldId, subject: Subject) -> Result<&Value, MemoryError> {
        let found = self.check(field, subject)?;
        let value = self.stored(field, subject);
        // What an earlier version of the mod has set may not fit any more.
        let value = value.filter(|value| found.kind.check(value).is_ok());
        Ok(value.unwrap_or(&found.default))
    }

    /// What somebody has set, even if that does not fit any more. `None` for the default.
    pub(crate) fn stored(&self, field: FieldId, subject: Subject) -> Option<&Value> {
        match subject {
            Subject::World => self.values.get(&(None, field)),
            Subject::Player(player) => self.values.get(&(Some(player), field)),
            Subject::Voxel(at) => {
                let state = self.chunks.get(&at.chunk());
                state.and_then(|state| state.values.get(&(at.pos.local(), field)))
            }
        }
    }

    /// Changes a value for the mod with this ID. Returns what [`Self::restore`] needs to undo it.
    pub(crate) fn set(
        &mut self,
        by: &str,
        field: FieldId,
        subject: Subject,
        value: Value,
    ) -> Result<Option<Value>, MemoryError> {
        let found = self.check(field, subject)?;
        if found.state.namespace() != by {
            return Err(MemoryError::Foreign {
                owner: found.state.namespace().to_owned(),
                field: found.name.clone(),
            });
        }
        if let Err(problem) = found.kind.check(&value) {
            let field = found.name.clone();
            return Err(MemoryError::Unfit { field, problem });
        }
        if let Subject::Voxel(at) = subject {
            let state = self.chunks.get(&at.chunk());
            let old = self.stored(field, subject);
            let rest = state.map_or(0, |state| state.bytes) - old.map_or(0, ChunkState::cost);
            if rest + ChunkState::cost(&value) > MAX_CHUNK_STATE {
                return Err(MemoryError::ChunkFull);
            }
        }
        Ok(self.replace(field, subject, Some(value)))
    }

    /// Returns what was there before. `None` stands for the default.
    pub(crate) fn replace(
        &mut self,
        field: FieldId,
        subject: Subject,
        value: Option<Value>,
    ) -> Option<Value> {
        let key = match subject {
            Subject::World => (None, field),
            Subject::Player(player) => (Some(player), field),
            Subject::Voxel(at) => {
                let chunk = at.chunk();
                let state = Arc::make_mut(self.chunks.entry(chunk).or_default());
                let before = state.put(at.pos.local(), field, value);
                if state.is_empty() {
                    self.chunks.remove(&chunk);
                }
                return before;
            }
        };
        match value {
            Some(value) => self.values.insert(key, value),
            None => self.values.remove(&key),
        }
    }

    /// Which fields somebody has set for a voxel.
    pub(crate) fn fields_of(&self, at: InSpace<VoxelPos>) -> Vec<FieldId> {
        let state = self.chunks.get(&at.chunk());
        let fields = state.map(|state| state.of(at.pos.local()).map(|(field, _)| field));
        fields.into_iter().flatten().collect()
    }

    /// Everything about the voxels of a chunk. `None` if there is nothing.
    pub fn chunk(&self, at: InSpace<ChunkPos>) -> Option<&Arc<ChunkState>> {
        self.chunks.get(&at)
    }

    /// The same, but from now on, there is nothing.
    pub(crate) fn take_chunk(&mut self, at: InSpace<ChunkPos>) -> Option<Arc<ChunkState>> {
        self.chunks.remove(&at)
    }

    pub(crate) fn put_chunk(&mut self, at: InSpace<ChunkPos>, state: Arc<ChunkState>) {
        self.chunks.insert(at, state);
    }

    fn check(&self, field: FieldId, subject: Subject) -> Result<&Field, MemoryError> {
        let field = self.fields.get(field).ok_or(MemoryError::NoField)?;
        match (field.owner, subject) {
            (Owner::Player, Subject::Player(player)) if !self.met.contains(&player) => {
                Err(MemoryError::NotMet)
            }
            (Owner::Player, Subject::Player(_))
            | (Owner::World, Subject::World)
            | (Owner::Voxel, Subject::Voxel(_)) => Ok(field),
            (Owner::Player, _) => Err(MemoryError::AboutPlayers(field.name.clone())),
            (Owner::Voxel, _) => Err(MemoryError::AboutVoxels(field.name.clone())),
            _ => Err(MemoryError::AboutWorld(field.name.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use hs_mod::Source;

    use hs_core::pos::SpaceId;

    use super::{Subject::*, *};

    const ALICE: Subject = Player(PlayerId(1));
    const BOB: Subject = Player(PlayerId(2));

    fn voxel(x: i64) -> Subject {
        Voxel(InSpace {
            space: SpaceId(1),
            pos: VoxelPos::new(x, 3, 7).unwrap(),
        })
    }

    /// One mod with the ID `a`, and one with `b`.
    fn content(data: &str, other: &str) -> Content {
        let source = |id: &str, data: &str| {
            let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"");
            let files = [("mod.toml", manifest), ("data/x.toml", data.to_owned())];
            Source {
                folder: format!("mods/{id}"),
                files: files.map(|(path, text)| (path.to_owned(), text)).into(),
                ..Source::default()
            }
        };
        Content::resolve(vec![source("a", data), source("b", other)]).unwrap()
    }

    /// A field with a type and a default.
    fn field(place: &str, name: &str, kind: &str, default: &str) -> String {
        format!(
            "[state.{place}.fields.{name}]\ntype = {kind}\ndefault = {default}\nvisible = \"server\"\n"
        )
    }

    fn state(place: &str, fields: &[(&str, &str, &str)]) -> String {
        let fields = fields
            .iter()
            .map(|(name, kind, default)| field(place, name, kind, default));
        format!(
            "[state.{place}]\nversion = 1\n{}",
            fields.collect::<String>()
        )
    }

    #[test]
    fn values_have_an_owner_a_type_and_a_default() {
        let data = state("world.weather", &[("rain", "\"bool\"", "true")])
            + &state("player.stats", &[("score", "\"integer\"\nmax = 100", "7")])
            + &state("voxel.heat", &[("degrees", "\"integer\"", "20")]);
        let mut memory = Memory::default();
        assert_eq!(memory.get(FieldId(0), World), Err(MemoryError::NoField));
        memory.use_content(&content(&data, ""));
        memory.meet(PlayerId(1));
        let rain = memory.find(Owner::World, "a:weather", "rain").unwrap();
        let score = memory.find(Owner::Player, "a:stats", "score").unwrap();
        for (owner, state, name) in [
            (Owner::Player, "a:weather", "rain"),
            (Owner::World, "b:weather", "rain"),
            (Owner::World, "a:weather", "snow"),
            (Owner::Voxel, "a:stats", "score"),
        ] {
            assert_eq!(memory.find(owner, state, name), None);
        }
        assert_eq!(memory.fields.kind(rain), Some(&Kind::Bool));

        let score_of = |memory: &Memory, player| memory.get(score, player).cloned();
        assert_eq!(score_of(&memory, BOB), Err(MemoryError::NotMet));
        let degrees = memory.find(Owner::Voxel, "a:heat", "degrees").unwrap();
        let all = [
            (rain, World, Value::Bool(true)),
            (score, ALICE, Value::Integer(7)),
            (degrees, voxel(-5), Value::Integer(20)),
        ];
        for (field, own, default) in &all {
            for (other, subject, _) in &all {
                let found = memory.get(*field, *subject);
                if other == field {
                    assert_eq!(found, Ok(default));
                    continue;
                }
                let about = match own {
                    World => MemoryError::AboutWorld("rain".into()),
                    Player(_) => MemoryError::AboutPlayers("score".into()),
                    Voxel(_) => MemoryError::AboutVoxels("degrees".into()),
                };
                assert_eq!(found, Err(about));
            }
        }
        assert_eq!(memory.get(FieldId(3), World), Err(MemoryError::NoField));

        memory.meet(PlayerId(2));
        let nine = Value::Integer(9);
        assert_eq!(memory.set("a", score, ALICE, nine.clone()), Ok(None));
        assert_eq!(score_of(&memory, ALICE), Ok(nine.clone()));
        assert_eq!(score_of(&memory, BOB), Ok(Value::Integer(7)));
        let foreign = memory.set("b", score, ALICE, Value::Integer(1));
        assert_eq!(
            foreign.unwrap_err().to_string(),
            "only `a` can change `score`"
        );
        let unfit = memory.set("a", score, ALICE, Value::Integer(101));
        assert_eq!(
            unfit.unwrap_err().to_string(),
            "the field `score` cannot have this value: expected a whole number of at most 100, \
             found 101"
        );
        let before = memory.set("a", score, ALICE, Value::Integer(10));
        assert_eq!(before, Ok(Some(nine.clone())));
        memory.replace(score, ALICE, before.unwrap());
        assert_eq!(score_of(&memory, ALICE), Ok(nine));
        memory.replace(score, ALICE, None);
        assert_eq!(score_of(&memory, ALICE), Ok(Value::Integer(7)));
    }

    #[test]
    fn values_stay_whatever_happens_to_their_fields() {
        let materials = "[material]\nold.color = \"#000000\"\nnew.color = \"#000000\"\n";
        let block = ("block", "\"material\"", "\"a:new\"");
        let fields = [
            ("smaller", "\"integer\"", "1"),
            ("same", "\"integer\"", "1"),
            ("other", "\"integer\"", "1"),
            ("gone", "\"integer\"", "1"),
            block,
        ];
        let mut memory = Memory::default();
        let first = content(&(state("world.s", &fields) + materials), "");
        memory.use_content(&first);
        let find = |memory: &Memory, name| memory.find(Owner::World, "a:s", name);
        for (name, ..) in &fields[..4] {
            let field = find(&memory, name).unwrap();
            memory.set("a", field, World, Value::Integer(50)).unwrap();
        }
        let old = Value::Material("a:old".parse().unwrap());
        let field = find(&memory, "block").unwrap();
        memory.set("a", field, World, old.clone()).unwrap();

        let changed = [
            ("a_new_one", "\"integer\"", "2"),
            ("smaller", "\"integer\"\nmax = 10", "2"),
            ("same", "\"integer\"", "2"),
            ("other", "\"text\"", "\"2\""),
            block,
        ];
        let second = content(&(state("world.s", &changed) + materials), "");
        let second = second.after(&first).unwrap();
        memory.use_content(&second);
        let get = |memory: &Memory, name| {
            let value = memory.get(find(memory, name).unwrap(), World);
            value.unwrap().clone()
        };
        assert_eq!(get(&memory, "a_new_one"), Value::Integer(2));
        assert_eq!(get(&memory, "smaller"), Value::Integer(2));
        assert_eq!(get(&memory, "same"), Value::Integer(50));
        assert_eq!(get(&memory, "other"), Value::Text("2".into()));
        assert_eq!(get(&memory, "block"), old);
        assert_eq!(find(&memory, "gone"), None);

        // Only what is set meanwhile is really gone.
        let other = find(&memory, "other").unwrap();
        memory
            .set("a", other, World, Value::Text("x".into()))
            .unwrap();
        let third = content(&(state("world.s", &fields) + materials), "");
        memory.use_content(&third.after(&second).unwrap());
        assert_eq!(get(&memory, "smaller"), Value::Integer(50));
        assert_eq!(get(&memory, "gone"), Value::Integer(50));
        assert_eq!(get(&memory, "other"), Value::Integer(1));
    }

    #[test]
    fn a_chunk_can_only_have_so_much_state() {
        let data = state("voxel.sign", &[("text", "\"text\"", "\"\"")]);
        let raw =
            "[state.voxel.box]\nversion = 1\n[state.voxel.box.fields.raw]\ntype = \"bytes\"\n";
        let mut memory = Memory::default();
        memory.use_content(&content(&(data + raw), ""));
        let raw = memory.find(Owner::Voxel, "a:box", "raw").unwrap();
        let text = memory.find(Owner::Voxel, "a:sign", "text").unwrap();
        let bytes = |count: usize| Value::Bytes(vec![1; count].into());
        const MOST: usize = 64 << 10;
        // Each value counts as 16 bytes more.
        for x in 0..15 {
            memory.set("a", raw, voxel(x), bytes(MOST)).unwrap();
        }
        let left = MAX_CHUNK_STATE - 15 * (MOST + 16) - 16;
        let full = Err(MemoryError::ChunkFull);
        assert_eq!(memory.set("a", raw, voxel(20), bytes(left + 1)), full);
        assert_eq!(memory.set("a", raw, voxel(20), bytes(left)), Ok(None));
        let hi = || Value::Text("hi".into());
        assert_eq!(memory.set("a", text, voxel(20), hi()), full);
        // Only the difference counts, and other chunks have room of their own.
        memory.set("a", raw, voxel(20), bytes(left - 18)).unwrap();
        assert_eq!(memory.set("a", text, voxel(20), hi()), Ok(None));
        assert_eq!(memory.set("a", text, voxel(21), hi()), full);
        assert_eq!(memory.set("a", text, voxel(-1), hi()), Ok(None));
        let error = memory.set("a", text, voxel(21), hi()).unwrap_err();
        let words = "the state of all voxels in a chunk can have at most 1024 KiB";
        assert_eq!(error.to_string(), words);

        // There is new room as soon as something is gone.
        let chunk = InSpace {
            space: SpaceId(1),
            pos: ChunkPos::new(0, 0, 0).unwrap(),
        };
        let mut state = memory.take_chunk(chunk).unwrap();
        Arc::make_mut(&mut state).retain(|at| at.x() != 20);
        memory.put_chunk(chunk, state);
        assert_eq!(memory.set("a", raw, voxel(20), bytes(left + 1)), full);
        assert_eq!(memory.set("a", raw, voxel(20), bytes(left)), Ok(None));
    }
}
