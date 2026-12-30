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
    numbers::{FieldId, KnownField, KnownMaterial, Numbers},
    order::{self, Reason},
    player::Player,
    problem::{Problems, Report},
    resolve::{self, AIR, COLOR, MAX_MATERIALS, Material, Property, SOLID},
    source::{self, Module, Source},
    state::{Owner, State, StateField},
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

fn id(number: usize) -> MaterialId {
    MaterialId(number.try_into().expect("there are not more materials"))
}

/// What is left of a material that no mod defines any more.
fn gone(known: &KnownMaterial) -> Material {
    let settings = [
        (COLOR, Value::Color(Content::MISSING)),
        (SOLID, Value::Bool(known.solid)),
    ];
    let settings = settings.map(|(name, value)| {
        let setting = Setting {
            value,
            about: None,
            origin: None,
        };
        (name.into(), vec![setting])
    });
    Material {
        settings: settings.into(),
        merged: vec![],
    }
}

/// Everything that the mods of a world define, and what the world still knows from other mods.
/// Never changes while the world is loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    mods: Vec<Mod>,
    properties: BTreeMap<Arc<str>, Property>,
    /// By number, also those that no mod defines any more.
    materials: Vec<(Name, Material)>,
    /// What mods can ask for: all materials that are there, and those that are merged into them.
    numbers: BTreeMap<Name, MaterialId>,
    /// What the materials of the past are called now.
    renamed: BTreeMap<Name, Name>,
    /// Every material that no mod defines any more, and what stands for it: the one that it is
    /// now, or itself if it is missing.
    gone: BTreeMap<Name, MaterialId>,
    /// Those of them that are another one now.
    replaced: Arc<BTreeMap<MaterialId, MaterialId>>,
    states: Vec<State>,
    /// By number, also those that no state has any more.
    fields: Vec<KnownField>,
    player: Player,
}

impl Content {
    /// The colour of materials that are missing, in sRGB. Nobody can take it for an ordinary one.
    pub const MISSING: [u8; 3] = [255, 0, 220];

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
        let content = Self {
            mods,
            properties: resolved.properties,
            materials,
            numbers: BTreeMap::new(),
            renamed: resolved.renamed,
            gone: BTreeMap::new(),
            replaced: Arc::default(),
            states: resolved.states,
            fields: vec![],
            player: resolved.player,
        };
        content.continuing(&Numbers::default())
    }

    /// The same, but for a world that already knows these materials and fields. They keep their
    /// numbers, and new ones come after them. Fails if there are not enough numbers.
    ///
    /// # Panics
    /// If it already knows materials that are gone.
    pub fn continuing(mut self, known: &Numbers) -> Result<Self, Problems> {
        assert!(self.gone.is_empty(), "this is for another world");
        let mut new: BTreeMap<Name, (usize, Material)> = BTreeMap::new();
        for (place, (name, material)) in self.materials.into_iter().enumerate() {
            new.insert(name, (place, material));
        }
        let mut missing = vec![];
        self.materials = vec![];
        for one in &known.materials {
            let here = new.remove(&one.name).map(|(_, material)| material);
            if here.is_none() {
                missing.push((one.name.clone(), id(self.materials.len())));
            }
            let material = here.unwrap_or_else(|| gone(one));
            self.materials.push((one.name.clone(), material));
        }
        let (count, total) = (new.len(), self.materials.len() + new.len() - 1);
        if total > MAX_MATERIALS {
            let report = Report::default();
            let message = format!(
                "with {count} new materials, this world would have had {total} since it was \
                 created, but it can only have {MAX_MATERIALS}"
            );
            report.about("all mods", message);
            report.check()?;
        }
        // They stay in the order that they had.
        let mut new: Vec<_> = new.into_iter().collect();
        new.sort_by_key(|(_, (place, _))| *place);
        let new = new.into_iter();
        (self.materials).extend(new.map(|(name, (_, material))| (name, material)));

        let missing_ones: BTreeSet<_> = missing.iter().map(|(_, number)| *number).collect();
        self.numbers = BTreeMap::new();
        for (number, (name, material)) in self.materials.iter().enumerate() {
            let number = id(number);
            if !missing_ones.contains(&number) {
                let others = material.merged.iter().map(|(name, _)| name);
                (self.numbers).extend(others.chain([name]).map(|name| (name.clone(), number)));
            }
        }
        let mut replaced = BTreeMap::new();
        for (name, number) in missing {
            let now = self.renamed.get(&name).unwrap_or(&name);
            let now = self.numbers.get(now).copied();
            replaced.extend(now.map(|now| (number, now)));
            self.gone.insert(name, now.unwrap_or(number));
        }
        self.replaced = Arc::new(replaced);

        self.fields = known.fields.clone();
        let old: BTreeSet<_> = known.fields.iter().collect();
        let fields = self.states.iter().flat_map(|state| {
            state.fields.keys().map(|name| KnownField {
                owner: state.owner,
                state: state.name.clone(),
                name: name.clone(),
            })
        });
        (self.fields).extend(fields.filter(|field| !old.contains(field)));
        Ok(self)
    }

    /// What a world has to remember, so that other content can continue it one day.
    pub fn numbers(&self) -> Numbers {
        let solid = self.materials();
        let known = |(number, (name, _)): (usize, &(Name, _))| KnownMaterial {
            name: name.clone(),
            solid: solid.is_solid(id(number)),
        };
        Numbers {
            materials: self.materials.iter().enumerate().map(known).collect(),
            fields: self.fields.clone(),
        }
    }

    /// The same, but it can take the place of `old` while a world is loaded. Fails if a material
    /// is another one now, because the world may be full of it.
    pub fn after(self, old: &Self) -> Result<Self, Problems> {
        let new = self.continuing(&old.numbers())?;
        let report = Report::default();
        let changed = new.replaced.iter();
        for (from, to) in changed.filter(|(from, _)| !old.replaced.contains_key(from)) {
            let [from, to] = [from, to].map(|material| new.name(*material));
            let owner = new.mods.iter().find(|one| one.id == from.namespace());
            let owner = owner.expect("whatever is renamed or merged has a mod");
            let message = format!(
                "the material `{from}` is now `{to}`, but the world may still contain it. Start \
                 the game again to replace it"
            );
            report.about(&owner.folder, message);
        }
        report.check()?;
        Ok(new)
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

    /// Including air and those that are gone. All numbers below this one are a material.
    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    /// If it is merged into another one, it is that one. `None` if no mod defines it.
    pub fn find(&self, name: &str) -> Option<MaterialId> {
        self.numbers.get(&name.parse().ok()?).copied()
    }

    /// The same, but also finds what only the world still knows.
    pub fn number(&self, name: &Name) -> Option<MaterialId> {
        let found = self.numbers.get(name).or_else(|| self.gone.get(name));
        found.copied()
    }

    /// Whether no mod defines this material any more.
    pub fn is_missing(&self, material: MaterialId) -> bool {
        self.gone.contains_key(self.name(material))
    }

    /// Materials that are another one now, because they have been merged or renamed. They have to
    /// be replaced wherever they are.
    pub fn replaced(&self) -> &Arc<BTreeMap<MaterialId, MaterialId>> {
        &self.replaced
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
        let names = self.materials[1..].iter().map(|(name, _)| name);
        let mut names: Vec<_> = names
            .filter(|name| !self.gone.contains_key(*name))
            .collect();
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
        let numbers = (1..self.materials.len()).map(id);
        Materials::new(numbers.map(|number| self.value(number, SOLID) == Some(&Value::Bool(true))))
    }

    /// The field with this number, the state that it belongs to, and its name there. `None` if no
    /// mod has it any more.
    pub fn field(&self, field: FieldId) -> Option<(&State, &str, &StateField)> {
        let known = self.fields.get(field.0 as usize)?;
        let mut states = self.states.iter();
        let state = states.find(|one| (one.owner, &one.name) == (known.owner, &known.state))?;
        let (name, field) = state.fields.get_key_value(&known.name)?;
        Some((state, name, field))
    }

    /// Including those that are gone. All numbers below this one are a field.
    pub fn field_count(&self) -> usize {
        self.fields.len()
    }

    /// `None` if no mod has it.
    pub fn find_field(&self, owner: Owner, state: &str, name: &str) -> Option<FieldId> {
        let is_it = |field: &KnownField| {
            field.owner == owner && field.state.as_str() == state && field.name == name
        };
        let place = self.fields.iter().position(is_it)?;
        let field = FieldId(place.try_into().expect("nobody has so many fields"));
        self.field(field).map(|_| field)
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
