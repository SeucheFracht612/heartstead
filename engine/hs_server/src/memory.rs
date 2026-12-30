//! What mods remember about the world and about players, in the fields that they have declared.

use std::collections::{BTreeMap, BTreeSet};

use hs_core::id::{Name, PlayerId};
use hs_mod::{Content, FieldId, Kind, Owner, Value};

/// A field, and the player that it is about. `None` if it is about the world.
type Place = (FieldId, Option<PlayerId>);

/// Every value that a mod can ask for, and nothing that it has only calculated. A value that
/// nobody has set is the default of its field.
///
/// Values never disappear by themselves. If a field is gone, or can no longer have its value, this
/// stays until somebody sets another one.
#[derive(Debug, Default)]
pub struct Memory {
    fields: Fields,
    values: BTreeMap<Place, Value>,
    /// Everyone who has ever been here.
    met: BTreeSet<PlayerId>,
}

/// Every field about the world or about players, by number. `None` for those that no mod has any
/// more, and for those that are about something else.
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
    #[error("this player has never been here")]
    NotMet,
    #[error("only `{owner}` can change `{field}`")]
    Foreign { owner: String, field: String },
    #[error("the field `{field}` cannot have this value: {problem}")]
    Unfit { field: String, problem: String },
}

impl Fields {
    pub fn new(content: &Content) -> Self {
        let count = u32::try_from(content.field_count()).expect("nobody has so many fields");
        let fields = (0..count).map(|number| {
            let (state, name, field) = content.field(FieldId(number))?;
            matches!(state.owner, Owner::World | Owner::Player).then(|| Field {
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

    /// `player` is `None` for a field about the world.
    pub fn get(&self, field: FieldId, player: Option<PlayerId>) -> Result<&Value, MemoryError> {
        let found = self.check(field, player)?;
        let value = self.values.get(&(field, player));
        // What an earlier version of the mod has set may not fit any more.
        let value = value.filter(|value| found.kind.check(value).is_ok());
        Ok(value.unwrap_or(&found.default))
    }

    /// Changes a value for the mod with this ID. Returns what [`Self::restore`] needs to undo it.
    pub(crate) fn set(
        &mut self,
        by: &str,
        field: FieldId,
        player: Option<PlayerId>,
        value: Value,
    ) -> Result<Option<Value>, MemoryError> {
        let found = self.check(field, player)?;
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
        Ok(self.values.insert((field, player), value))
    }

    pub(crate) fn restore(
        &mut self,
        field: FieldId,
        player: Option<PlayerId>,
        before: Option<Value>,
    ) {
        match before {
            Some(value) => self.values.insert((field, player), value),
            None => self.values.remove(&(field, player)),
        };
    }

    fn check(&self, field: FieldId, player: Option<PlayerId>) -> Result<&Field, MemoryError> {
        let field = self.fields.get(field).ok_or(MemoryError::NoField)?;
        match (field.owner, player) {
            (Owner::Player, None) => Err(MemoryError::AboutPlayers(field.name.clone())),
            (Owner::Player, Some(player)) if !self.met.contains(&player) => {
                Err(MemoryError::NotMet)
            }
            (Owner::World, Some(_)) => Err(MemoryError::AboutWorld(field.name.clone())),
            _ => Ok(field),
        }
    }
}

#[cfg(test)]
mod tests {
    use hs_mod::Source;

    use super::*;

    const ALICE: PlayerId = PlayerId(1);
    const BOB: PlayerId = PlayerId(2);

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
        assert_eq!(memory.get(FieldId(0), None), Err(MemoryError::NoField));
        memory.use_content(&content(&data, ""));
        memory.meet(ALICE);
        let rain = memory.find(Owner::World, "a:weather", "rain").unwrap();
        let score = memory.find(Owner::Player, "a:stats", "score").unwrap();
        for (owner, state, name) in [
            (Owner::Player, "a:weather", "rain"),
            (Owner::World, "b:weather", "rain"),
            (Owner::World, "a:weather", "snow"),
            // Nothing stores the state of voxels yet.
            (Owner::Voxel, "a:heat", "degrees"),
        ] {
            assert_eq!(memory.find(owner, state, name), None);
        }
        assert_eq!(memory.fields.kind(rain), Some(&Kind::Bool));

        assert_eq!(memory.get(rain, None), Ok(&Value::Bool(true)));
        assert_eq!(memory.get(score, Some(ALICE)), Ok(&Value::Integer(7)));
        let score_of = |memory: &Memory, player| memory.get(score, player).cloned();
        assert_eq!(score_of(&memory, Some(BOB)), Err(MemoryError::NotMet));
        let about = MemoryError::AboutPlayers("score".into());
        assert_eq!(score_of(&memory, None), Err(about));
        let about = MemoryError::AboutWorld("rain".into());
        assert_eq!(memory.get(rain, Some(ALICE)), Err(about));
        assert_eq!(memory.get(FieldId(3), None), Err(MemoryError::NoField));

        memory.meet(BOB);
        let nine = Value::Integer(9);
        assert_eq!(memory.set("a", score, Some(ALICE), nine.clone()), Ok(None));
        assert_eq!(score_of(&memory, Some(ALICE)), Ok(nine.clone()));
        assert_eq!(score_of(&memory, Some(BOB)), Ok(Value::Integer(7)));
        let foreign = memory.set("b", score, Some(ALICE), Value::Integer(1));
        assert_eq!(
            foreign.unwrap_err().to_string(),
            "only `a` can change `score`"
        );
        let unfit = memory.set("a", score, Some(ALICE), Value::Integer(101));
        assert_eq!(
            unfit.unwrap_err().to_string(),
            "the field `score` cannot have this value: expected a whole number of at most 100, \
             found 101"
        );
        let before = memory.set("a", score, Some(ALICE), Value::Integer(10));
        assert_eq!(before, Ok(Some(nine.clone())));
        memory.restore(score, Some(ALICE), before.unwrap());
        assert_eq!(score_of(&memory, Some(ALICE)), Ok(nine));
        memory.restore(score, Some(ALICE), None);
        assert_eq!(score_of(&memory, Some(ALICE)), Ok(Value::Integer(7)));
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
            memory.set("a", field, None, Value::Integer(50)).unwrap();
        }
        let old = Value::Material("a:old".parse().unwrap());
        let field = find(&memory, "block").unwrap();
        memory.set("a", field, None, old.clone()).unwrap();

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
            let value = memory.get(find(memory, name).unwrap(), None);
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
            .set("a", other, None, Value::Text("x".into()))
            .unwrap();
        let third = content(&(state("world.s", &fields) + materials), "");
        memory.use_content(&third.after(&second).unwrap());
        assert_eq!(get(&memory, "smaller"), Value::Integer(50));
        assert_eq!(get(&memory, "gone"), Value::Integer(50));
        assert_eq!(get(&memory, "other"), Value::Integer(1));
    }
}
