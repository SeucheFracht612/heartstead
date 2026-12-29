//! Everything that the mods of a world define.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
    sync::Arc,
};

use hs_core::id::Name;
use hs_world::material::{MaterialId, Materials};
use semver::Version;

use crate::{
    manifest::Manifest,
    order::{self, Reason},
    problem::{Problems, Report},
    resolve::{self, AIR, COLOR, Property, SOLID, Settings},
    source::{self, Source},
    state::State,
    value::Value,
};

/// A mod that is loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mod {
    pub id: String,
    /// For players.
    pub name: String,
    pub version: Version,
    /// Where it was found.
    pub folder: String,
    /// The mods without which it does not work.
    pub needs: BTreeSet<String>,
    /// The mods that it knows, but which may be missing.
    pub optional: BTreeSet<String>,
}

impl Mod {
    /// All other mods that it knows.
    pub fn uses(&self) -> impl Iterator<Item = &String> {
        self.needs.iter().chain(&self.optional)
    }
}

/// Where something was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// The place of the mod in [`Content::mods`].
    pub by: usize,
    pub file: Arc<str>,
    pub line: usize,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file, self.line)
    }
}

/// A value, and who wanted it.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub value: Value,
    /// `None` if it comes from the engine itself.
    pub origin: Option<Origin>,
}

/// What is known about one field of a material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Field<'a> {
    pub name: &'a str,
    /// Everyone who set it, in the order in which their mods load. The last one wins.
    pub settings: &'a [Setting],
    /// Counts if nobody set it.
    pub default: Option<&'a Setting>,
}

impl<'a> Field<'a> {
    /// What counts in the end.
    pub fn setting(&self) -> Option<&'a Setting> {
        self.settings.last().or(self.default)
    }
}

/// Everything that the mods of a world define. Never changes while the world is loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    mods: Vec<Mod>,
    properties: BTreeMap<Arc<str>, Property>,
    /// By number.
    materials: Vec<(Name, Settings)>,
    states: Vec<State>,
}

impl Content {
    /// Loads all mods in these folders. Each folder in one of them is a mod.
    pub fn load(folders: &[PathBuf]) -> Result<Self, Problems> {
        Self::resolve(source::read(folders)?)
    }

    /// The result does not depend on the order of the mods.
    pub fn resolve(mut sources: Vec<Source>) -> Result<Self, Problems> {
        let report = Report::default();
        // So that problems are always the same, too.
        sources.sort_by(|a, b| a.folder.cmp(&b.folder));
        let read = |source| Manifest::read(source, &report);
        let manifests: Vec<_> = sources.into_iter().filter_map(read).collect();
        report.check()?;
        let order = order::sort(manifests, &report);
        report.check()?;
        let order = order.expect("there are no problems");
        let (mods, sources): (Vec<_>, Vec<_>) = order.into_iter().map(Manifest::split).unzip();
        let resolved = resolve::resolve(&mods, &sources, &report);
        report.check()?;
        let resolved = resolved.expect("there are no problems");
        let mut materials: Vec<_> = resolved.materials.into_iter().collect();
        // Everything else stays in the order of the names.
        let air = materials.iter().position(|(name, _)| name.as_str() == AIR);
        materials[..=air.expect("it is always there")].rotate_right(1);
        Ok(Self {
            mods,
            properties: resolved.properties,
            materials,
            states: resolved.states,
        })
    }

    /// In the order in which they load.
    pub fn mods(&self) -> &[Mod] {
        &self.mods
    }

    /// Why the mod at place `later` in [`Self::mods`] loads after the one at place `earlier`.
    pub fn reason(&self, later: usize, earlier: usize) -> Reason {
        order::reason(&self.mods, later, earlier)
    }

    /// Including air. All numbers below this one are a material.
    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    pub fn find(&self, name: &str) -> Option<MaterialId> {
        if name == AIR {
            return Some(MaterialId::AIR);
        }
        let others = &self.materials[1..];
        let place = others.binary_search_by(|(other, _)| other.as_str().cmp(name));
        let number = place.ok()? + 1;
        Some(MaterialId(
            number.try_into().expect("their number is limited"),
        ))
    }

    /// The material has to be one of this content, here and below.
    pub fn name(&self, material: MaterialId) -> &Name {
        &self.materials[usize::from(material.0)].0
    }

    /// All fields that somebody set or that have a default, by name.
    pub fn fields(&self, material: MaterialId) -> impl Iterator<Item = Field<'_>> {
        let (_, settings) = &self.materials[usize::from(material.0)];
        let fields = self.properties.iter().map(|(name, property)| Field {
            name,
            settings: settings.get(name).map_or(&[], Vec::as_slice),
            default: property.default.as_ref(),
        });
        fields.filter(|field| field.setting().is_some())
    }

    /// `None` if there is no such field, or if nobody set it and it has no default.
    pub fn value(&self, material: MaterialId, field: &str) -> Option<&Value> {
        let (_, settings) = &self.materials[usize::from(material.0)];
        let last = settings.get(field).and_then(|settings| settings.last());
        let setting = last.or_else(|| self.properties.get(field)?.default.as_ref());
        setting.map(|setting| &setting.value)
    }

    /// What the world has to know about them.
    pub fn materials(&self) -> Materials {
        // Air is not one of them.
        let numbers = (1..self.materials.len()).map(|number| MaterialId(number as u16));
        Materials::new(numbers.map(|number| self.value(number, SOLID) == Some(&Value::Bool(true))))
    }

    /// Red, green, and blue, in sRGB. `None` for air, which nobody can see.
    pub fn color(&self, material: MaterialId) -> Option<[u8; 3]> {
        match self.value(material, COLOR)? {
            Value::Color(color) => Some(*color),
            other => unreachable!("`{COLOR}` is a colour, not {other}"),
        }
    }

    /// By owner and name.
    pub fn states(&self) -> &[State] {
        &self.states
    }
}
