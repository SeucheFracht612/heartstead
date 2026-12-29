//! Everything that the mods of a world define.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
    sync::Arc,
};

use hs_core::id::Name;
use hs_sim::movement::Abilities;
use hs_world::material::{MaterialId, Materials};
use semver::Version;

use crate::{
    manifest::{ENGINE, Manifest},
    order::{self, Reason},
    player::Player,
    problem::{Problems, Report},
    resolve::{self, AIR, COLOR, Material, Property, SOLID},
    source::{self, Module, Source},
    state::State,
    value::{Kind, Value},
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
    /// What runs while somebody plays.
    pub code: Module,
    /// What makes the world.
    pub world: Module,
}

impl Mod {
    /// All other mods that it knows.
    pub fn uses(&self) -> impl Iterator<Item = &String> {
        self.needs.iter().chain(&self.optional)
    }

    /// Fails in words for its author if it must not use anything from the mod `id`, because it
    /// does not say that it knows it.
    pub(crate) fn may_use(&self, id: &str) -> Result<(), String> {
        match id == self.id || id == ENGINE || self.uses().any(|other| other == id) {
            true => Ok(()),
            false => Err(format!(
                "`{id}` is not one of the mods in `needs` or `optional`"
            )),
        }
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
    /// The merged material that it was about. `None` if it was the one that remains.
    pub about: Option<Name>,
    /// `None` if it comes from the engine itself.
    pub origin: Option<Origin>,
}

/// What is known about one field of a material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Field<'a> {
    pub name: &'a str,
    /// Everyone who set it. The last one wins. First comes what is about merged materials, by the
    /// order in which the mods of these materials load, and then by name. What is about the same
    /// material is in the order in which the mods load that say it.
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

/// The number of each material, also of merged ones.
fn numbers(materials: &[(Name, Material)]) -> BTreeMap<Name, MaterialId> {
    let mut numbers = BTreeMap::new();
    for (number, (name, material)) in materials.iter().enumerate() {
        let number = MaterialId(number.try_into().expect("their number is limited"));
        let others = material.merged.iter().map(|(name, _)| name);
        numbers.extend(others.chain([name]).map(|name| (name.clone(), number)));
    }
    numbers
}

/// Everything that the mods of a world define. Never changes while the world is loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    mods: Vec<Mod>,
    properties: BTreeMap<Arc<str>, Property>,
    /// By number.
    materials: Vec<(Name, Material)>,
    /// Also of merged materials.
    numbers: BTreeMap<Name, MaterialId>,
    states: Vec<State>,
    player: Player,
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
            numbers: numbers(&materials),
            materials,
            states: resolved.states,
            player: resolved.player,
        })
    }

    /// The same, but it can take the place of `old` while a world is loaded: all materials of
    /// `old` keep their numbers, and new ones come after them. Fails if one of them is gone, or
    /// merged into another one.
    pub fn after(mut self, old: &Self) -> Result<Self, Problems> {
        let report = Report::default();
        for (name, _) in &old.materials {
            if self
                .numbers
                .get(name)
                .is_none_or(|new| self.name(*new) != name)
            {
                let from = old.mods.iter().find(|one| one.id == name.namespace());
                let message = format!(
                    "the material `{name}` is gone, but the world may still contain it. Start the \
                     game again to go on without it"
                );
                report.about(&from.expect("it is from one of the mods").folder, message);
            }
        }
        report.check()?;
        self.materials.sort_by_key(|(name, _)| {
            let number = old
                .numbers
                .get(name)
                .filter(|old_one| old.name(**old_one) == name);
            // The others stay in the order of their names.
            number.map_or(usize::MAX, |number| number.0.into())
        });
        self.numbers = numbers(&self.materials);
        Ok(self)
    }

    /// In the order in which they load.
    pub fn mods(&self) -> &[Mod] {
        &self.mods
    }

    /// Whether the mod `id` is there, for the mod at place `by`. Fails in words for its author if
    /// that one does not say that it knows it.
    pub fn is_there(&self, by: usize, id: &str) -> Result<bool, String> {
        self.mods[by].may_use(id)?;
        Ok(id == ENGINE || self.mods.iter().any(|one| one.id == id))
    }

    /// Which values a property has. `None` if there is no such property.
    pub fn kind(&self, property: &str) -> Option<&Kind> {
        Some(&self.properties.get(property)?.kind)
    }

    /// Why the mod at place `later` in [`Self::mods`] loads after the one at place `earlier`.
    pub fn reason(&self, later: usize, earlier: usize) -> Reason {
        order::reason(&self.mods, later, earlier)
    }

    /// Including air. All numbers below this one are a material.
    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    /// If it is merged into another one, it is that one.
    pub fn find(&self, name: &str) -> Option<MaterialId> {
        self.numbers.get(&name.parse().ok()?).copied()
    }

    /// The material has to be one of this content, here and below.
    pub fn name(&self, material: MaterialId) -> &Name {
        &self.materials[usize::from(material.0)].0
    }

    /// Every other material that is merged into this one, and who said so.
    pub fn merged(&self, material: MaterialId) -> &[(Name, Origin)] {
        &self.materials[usize::from(material.0)].1.merged
    }

    /// Materials that are probably the same, because several mods have one with this name. The
    /// first one of each pair could be merged into the second one.
    pub fn duplicates(&self) -> Vec<(&Name, &Name)> {
        let place = |name: &Name| self.mods.iter().position(|one| one.id == name.namespace());
        let mut names: Vec<_> = self.materials[1..].iter().map(|(name, _)| name).collect();
        names.sort_by_cached_key(|name| (name.path(), place(name)));
        let groups = names.chunk_by(|a, b| a.path() == b.path());
        let pairs = groups.flat_map(|group| group[1..].iter().map(|name| (*name, group[0])));
        pairs.collect()
    }

    /// All fields that somebody set or that have a default, by name.
    pub fn fields(&self, material: MaterialId) -> impl Iterator<Item = Field<'_>> {
        let settings = &self.materials[usize::from(material.0)].1.settings;
        let fields = self.properties.iter().map(|(name, property)| Field {
            name,
            settings: settings.get(name).map_or(&[], Vec::as_slice),
            default: property.default.as_ref(),
        });
        fields.filter(|field| field.setting().is_some())
    }

    /// `None` if there is no such field, or if nobody set it and it has no default.
    pub fn value(&self, material: MaterialId, field: &str) -> Option<&Value> {
        let settings = &self.materials[usize::from(material.0)].1.settings;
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

    /// What players can do. Fails if the mods do not say everything about it. Then, nobody can
    /// play with them.
    pub fn player(&self) -> Result<Abilities, Problems> {
        self.player.abilities()
    }
}
