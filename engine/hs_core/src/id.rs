//! Names and numbers that identify things for as long as a world exists.

use std::{fmt, str::FromStr, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    pos::{ChunkPos, InSpace},
    rng::Seed,
};

/// Identifies an object, entity, or assembly for the life of the world.
///
/// Things created during play get the next number from an [`IdAllocator`]. Things placed by world
/// generation get an ID derived from where they are, so an untouched tree needs no storage and
/// still has the same ID after a restart. The highest bit keeps the two kinds apart.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PersistentId(u128);

const GENERATED: u128 = 1 << 127;

impl PersistentId {
    /// The ID of the `index`th thing that a generation stage places in a chunk.
    pub fn generated(seed: Seed, chunk: InSpace<ChunkPos>, stage: u32, index: u32) -> Self {
        let mut hasher = blake3::Hasher::new_derive_key("heartstead generated id v1");
        hasher.update(&seed.0.to_le_bytes());
        hasher.update(&chunk.space.0.to_le_bytes());
        for coordinate in [chunk.pos.x(), chunk.pos.y(), chunk.pos.z()] {
            hasher.update(&coordinate.to_le_bytes());
        }
        hasher.update(&stage.to_le_bytes());
        hasher.update(&index.to_le_bytes());
        let mut bytes = [0; 16];
        hasher.finalize_xof().fill(&mut bytes);
        Self(u128::from_le_bytes(bytes) | GENERATED)
    }

    pub fn is_generated(self) -> bool {
        self.0 & GENERATED != 0
    }

    /// For saving and sending.
    pub fn to_bits(self) -> u128 {
        self.0
    }

    pub fn from_bits(bits: u128) -> Self {
        Self(bits)
    }
}

impl fmt::Debug for PersistentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PersistentId({:032x})", self.0)
    }
}

/// Hands out IDs for things created during play. Its position is saved with the world.
#[derive(Debug)]
pub struct IdAllocator {
    next: u64,
}

impl IdAllocator {
    /// Continues from a saved position. A new world starts at 1.
    pub fn starting_at(next: u64) -> Self {
        Self { next }
    }

    pub fn allocate(&mut self) -> PersistentId {
        let id = PersistentId(u128::from(self.next));
        self.next = self.next.checked_add(1).expect("ran out of IDs");
        id
    }

    /// The position to save.
    pub fn next(&self) -> u64 {
        self.next
    }
}

/// Identifies a player across all sessions and worlds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PlayerId(pub u128);

impl fmt::Debug for PlayerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PlayerId({:032x})", self.0)
    }
}

/// Counts changes to something, so that work based on an older state can be recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Revision(pub u64);

impl Revision {
    #[must_use]
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// The permanent name of a material, object, or other definition, such as `heartstead:oak_log`.
///
/// The part before the colon is the mod that owns it. Cheap to clone.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Name(Arc<str>);

/// Longest allowed name in bytes, including the colon.
pub const MAX_NAME_LEN: usize = 128;

/// Why a text is not a [`Name`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("`{0}` has no namespace: write it like `heartstead:oak_log`")]
    NoNamespace(String),
    #[error("`{0}` has an empty part")]
    EmptyPart(String),
    #[error("`{name}` contains {bad:?}: only a-z, 0-9, and _ are allowed, and / after the colon")]
    BadCharacter { name: String, bad: char },
    #[error("a name has {0} bytes, but at most {MAX_NAME_LEN} are allowed")]
    TooLong(usize),
}

impl Name {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The mod that owns this name.
    pub fn namespace(&self) -> &str {
        self.split().0
    }

    pub fn path(&self) -> &str {
        self.split().1
    }

    fn split(&self) -> (&str, &str) {
        self.0.split_once(':').expect("checked when parsed")
    }
}

impl FromStr for Name {
    type Err = NameError;

    fn from_str(text: &str) -> Result<Self, NameError> {
        if text.len() > MAX_NAME_LEN {
            return Err(NameError::TooLong(text.len()));
        }
        let Some((namespace, path)) = text.split_once(':') else {
            return Err(NameError::NoNamespace(text.to_owned()));
        };
        let plain = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_');
        let bad = namespace
            .chars()
            .find(|&c| !plain(c))
            .or_else(|| path.chars().find(|&c| !plain(c) && c != '/'));
        if let Some(bad) = bad {
            let name = text.to_owned();
            return Err(NameError::BadCharacter { name, bad });
        }
        if namespace.is_empty() || path.split('/').any(str::is_empty) {
            return Err(NameError::EmptyPart(text.to_owned()));
        }
        Ok(Self(text.into()))
    }
}

impl TryFrom<String> for Name {
    type Error = NameError;

    fn try_from(text: String) -> Result<Self, NameError> {
        text.parse()
    }
}

impl From<Name> for String {
    fn from(name: Name) -> Self {
        name.as_str().to_owned()
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Name({})", self.0)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::pos::SpaceId;

    fn chunk(space: u32, x: i64, y: i64, z: i64) -> InSpace<ChunkPos> {
        InSpace {
            space: SpaceId(space),
            pos: ChunkPos::new(x, y, z).unwrap(),
        }
    }

    #[test]
    fn an_invalid_name_cannot_be_received() {
        let name: Name = "sandbox:place_voxel".parse().unwrap();
        let text = serde_json::to_string(&name).unwrap();
        assert_eq!(text, "\"sandbox:place_voxel\"");
        assert_eq!(serde_json::from_str::<Name>(&text).unwrap(), name);
        assert!(serde_json::from_str::<Name>("\"Sandbox:place\"").is_err());
    }

    #[test]
    fn generated_ids_depend_on_everything_that_identifies_them() {
        let base = PersistentId::generated(Seed(1), chunk(0, 1, 2, 3), 4, 5);
        assert_eq!(
            base,
            PersistentId::generated(Seed(1), chunk(0, 1, 2, 3), 4, 5)
        );
        let all = HashSet::from([
            base,
            PersistentId::generated(Seed(2), chunk(0, 1, 2, 3), 4, 5),
            PersistentId::generated(Seed(1), chunk(1, 1, 2, 3), 4, 5),
            PersistentId::generated(Seed(1), chunk(0, 2, 2, 3), 4, 5),
            PersistentId::generated(Seed(1), chunk(0, 1, 3, 3), 4, 5),
            PersistentId::generated(Seed(1), chunk(0, 1, 2, 4), 4, 5),
            PersistentId::generated(Seed(1), chunk(0, 1, 2, 3), 5, 5),
            PersistentId::generated(Seed(1), chunk(0, 1, 2, 3), 4, 6),
            PersistentId::generated(Seed(1), chunk(0, 1, 2, 3), 5, 4),
        ]);
        assert_eq!(all.len(), 9);
    }

    #[test]
    fn generated_ids_never_change() {
        let id = PersistentId::generated(Seed(42), chunk(0, -1, 0, 1), 2, 3);
        // From an independent implementation in Python.
        assert_eq!(
            id.to_bits(),
            0xd586c382a49687674d8906d327d73696,
            "saves refer to these IDs"
        );
    }

    #[test]
    fn the_two_kinds_of_id_cannot_collide() {
        for index in 0..200 {
            assert!(PersistentId::generated(Seed(9), chunk(0, 0, 0, 0), 0, index).is_generated());
        }
        let mut ids = IdAllocator::starting_at(u64::MAX - 1);
        assert!(!ids.allocate().is_generated());
        assert!(!IdAllocator::starting_at(1).allocate().is_generated());
    }

    #[test]
    fn an_allocator_continues_after_a_restart() {
        let mut before = IdAllocator::starting_at(1);
        let (a, b) = (before.allocate(), before.allocate());
        let mut after = IdAllocator::starting_at(before.next());
        let c = after.allocate();
        assert_eq!(HashSet::from([a, b, c]).len(), 3);
        assert_eq!(PersistentId::from_bits(c.to_bits()), c);
    }

    #[test]
    fn revisions_only_go_up() {
        assert!(Revision::default().next() > Revision::default());
        assert_eq!(Revision(4).next(), Revision(5));
    }

    #[test]
    fn a_name_has_a_namespace_and_a_path() {
        let name: Name = "heartstead:tools/axe_2".parse().unwrap();
        assert_eq!(name.namespace(), "heartstead");
        assert_eq!(name.path(), "tools/axe_2");
        assert_eq!(name.to_string(), "heartstead:tools/axe_2");
    }

    #[test]
    fn names_with_missing_parts_are_refused() {
        let parse = |text: &str| text.parse::<Name>().unwrap_err();
        assert_eq!(parse("oak_log"), NameError::NoNamespace("oak_log".into()));
        assert_eq!(parse(""), NameError::NoNamespace("".into()));
        for text in [":oak", "heartstead:", ":", "a:/b", "a:b/", "a:b//c"] {
            assert_eq!(parse(text), NameError::EmptyPart(text.into()));
        }
    }

    #[test]
    fn unusual_characters_are_refused_by_name() {
        for (text, bad) in [
            ("Heartstead:oak", 'H'),
            ("heartstead:oak log", ' '),
            ("heartstead:oak-log", '-'),
            ("heart/stead:oak", '/'),
            ("a:b:c", ':'),
            ("a:b\n", '\n'),
            ("heartstead:o\u{0430}k", '\u{0430}'), // a Cyrillic letter that looks like "a"
        ] {
            let name = text.to_owned();
            assert_eq!(
                text.parse::<Name>().unwrap_err(),
                NameError::BadCharacter { name, bad }
            );
        }
    }

    #[test]
    fn names_have_a_length_limit() {
        let longest = format!("a:{}", "b".repeat(MAX_NAME_LEN - 2));
        assert!(longest.parse::<Name>().is_ok());
        assert_eq!(
            format!("{longest}b").parse::<Name>().unwrap_err(),
            NameError::TooLong(MAX_NAME_LEN + 1)
        );
    }
}
