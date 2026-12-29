//! Materials as the voxel world sees them: numbers.

use std::iter;

/// A material, valid while the world is loaded. Saves and mods use its name instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MaterialId(pub u16);

impl MaterialId {
    /// Nothing at all. Also the default.
    pub const AIR: Self = Self(0);
}

/// Which materials a world has, and what the engine has to know about them all the time.
#[derive(Debug, PartialEq, Eq)]
pub struct Materials {
    /// By number.
    solid: Vec<bool>,
}

impl Materials {
    /// `solid` says for each material whether players are stopped by it. It starts with number 1,
    /// because air never stops anyone.
    ///
    /// # Panics
    /// If there are more materials than numbers.
    pub fn new(solid: impl IntoIterator<Item = bool>) -> Self {
        let solid: Vec<_> = iter::once(false).chain(solid).collect();
        assert!(solid.len() <= 1 << 16, "there are too many materials");
        Self { solid }
    }

    /// Every number is a material, and all except air are solid. For a world that has no content,
    /// as in many tests.
    pub fn all_solid() -> Self {
        Self::new(iter::repeat_n(true, u16::MAX.into()))
    }

    pub fn knows(&self, material: MaterialId) -> bool {
        usize::from(material.0) < self.solid.len()
    }

    /// The material has to be known.
    pub fn is_solid(&self, material: MaterialId) -> bool {
        self.solid[usize::from(material.0)]
    }
}
