//! Materials as the voxel world sees them: numbers.

/// A material, valid while the world is loaded. Saves and mods use its name instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MaterialId(pub u16);

impl MaterialId {
    /// Nothing at all. Also the default.
    pub const AIR: Self = Self(0);
}
