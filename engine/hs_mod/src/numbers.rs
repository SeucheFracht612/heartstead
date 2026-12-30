//! What a world has to remember about its content, so that everything in it keeps its meaning.

use hs_core::id::Name;

use crate::{resolve::AIR, state::Owner};

/// Every material and field that a world has ever had, by number. Both lists only ever grow.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Numbers {
    /// The first one is air. Empty for a new world.
    pub materials: Vec<KnownMaterial>,
    pub fields: Vec<KnownField>,
}

impl Numbers {
    /// Whether a world can have these.
    pub fn is_possible(&self) -> bool {
        let first = self.materials.first();
        first.is_none_or(|first| first.name.as_str() == AIR)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownMaterial {
    pub name: Name,
    /// Whether it stopped players when it was there the last time.
    pub solid: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KnownField {
    pub owner: Owner,
    pub state: Name,
    pub name: String,
}

/// Identifies a field of a state for as long as the world exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FieldId(pub u32);
