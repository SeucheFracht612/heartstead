//! Working out what all mods define together.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map},
    mem,
    str::FromStr,
    sync::Arc,
};

use hs_core::id::Name;

use crate::{
    content::{Mod, Origin, Setting},
    fields::{Fields, File, Node},
    manifest::ENGINE,
    merge::{self, Merge, Merged},
    player::Player,
    problem::Report,
    source::{MANIFEST, Source},
    state::{Owner, State},
    value::{Kind, Value},
};

pub(crate) const AIR: &str = "engine:air";
pub(crate) const COLOR: &str = "color";
pub(crate) const SOLID: &str = "solid";
/// Materials besides air. Their numbers have 16 bits.
pub(crate) const MAX_MATERIALS: usize = u16::MAX as usize;

/// Every type that a property can have.
const TYPES: &[&str] = &["bool", "integer", "number", "text", "choice", "material"];

/// What a material can say about itself.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Property {
    pub kind: Kind,
    /// For materials that say nothing about it.
    pub default: Option<Setting>,
}

/// By field, everything that was set, in the order in which mods load.
pub(crate) type Settings = BTreeMap<Arc<str>, Vec<Setting>>;

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Material {
    pub settings: Settings,
    /// What else it is called, and who said so.
    pub merged: Vec<(Name, Origin)>,
}

/// What all mods define together.
pub(crate) struct Resolved {
    pub properties: BTreeMap<Arc<str>, Property>,
    /// Also air, but not those that are merged into others.
    pub materials: BTreeMap<Name, Material>,
    /// What the materials of the past are called now.
    pub renamed: BTreeMap<Name, Name>,
    pub states: Vec<State>,
    pub player: Player,
}

/// `sources` belong to `mods`, which are in the order in which they load. If anything is wrong, the
/// report says so, and the result is useless.
pub(crate) fn resolve(mods: &[Mod], sources: &[Source], report: &Report) -> Option<Resolved> {
    let files = sources.iter().enumerate().flat_map(|(by, source)| {
        let files = source.files.iter().filter(|(path, _)| *path != MANIFEST);
        files.map(move |(path, text)| {
            let path = format!("{}/{path}", source.folder);
            let file = File::new(path.into(), text, report);
            let table = file.parse();
            (by, file, table)
        })
    });
    let files: Vec<_> = files.collect();
    let mut tables = Tables::default();
    for (by, file, table) in &files {
        // Whatever is in a broken file would seem to be missing everywhere else.
        tables.read(*by, Fields::of(file, table.as_ref()?));
    }
    let resolver = Resolver {
        mods,
        installed: mods.iter().map(|one| one.id.as_str()).collect(),
        seen: BTreeMap::new(),
        properties: BTreeMap::new(),
        materials: BTreeMap::new(),
        merged: BTreeMap::new(),
    };
    let player = Player::read(mem::take(&mut tables.players), report);
    let resolved = resolver.run(tables, player);
    let count = resolved.materials.len() - 1;
    if count > MAX_MATERIALS {
        let message =
            format!("there are {count} materials, but a world can only have {MAX_MATERIALS}");
        report.about("all mods", message);
    }
    Some(resolved)
}

/// Something that the mod at a place defines or changes, and its name there.
type Entry<'t> = (usize, &'t str, Node<'t>);

/// What stands in the files, in the order in which the mods load.
#[derive(Default)]
struct Tables<'t> {
    properties: Vec<Entry<'t>>,
    materials: Vec<Entry<'t>>,
    patches: Vec<Entry<'t>>,
    merges: Vec<Entry<'t>>,
    renames: Vec<Entry<'t>>,
    states: Vec<(Owner, Entry<'t>)>,
    players: Vec<(usize, Fields<'t>)>,
}

impl<'t> Tables<'t> {
    /// Adds one more file.
    fn read(&mut self, by: usize, mut file: Fields<'t>) {
        let table = |node: Option<Node<'t>>| node.and_then(|node| node.table());
        // So far, only materials have properties, and can be changed, merged, and renamed.
        let of_materials = |node| {
            let mut kinds = table(node)?;
            let materials = table(kinds.get("material"));
            kinds.finish();
            materials
        };
        let entries = |table: Option<Fields<'t>>| -> Vec<Entry<'t>> {
            let entries = table.iter().flat_map(Fields::all);
            entries.map(|(name, node)| (by, name, node)).collect()
        };
        (self.materials).extend(entries(table(file.get("material"))));
        (self.merges).extend(entries(of_materials(file.get("merge"))));
        (self.patches).extend(entries(of_materials(file.get("patch"))));
        (self.properties).extend(entries(of_materials(file.get("property"))));
        (self.renames).extend(entries(of_materials(file.get("renamed"))));
        (self.players).extend(table(file.get("player")).map(|table| (by, table)));
        if let Some(mut owners) = table(file.get("state")) {
            for (name, owner) in Owner::ALL {
                let states = entries(table(owners.get(name)));
                (self.states).extend(states.into_iter().map(|state| (owner, state)));
            }
            owners.finish();
        }
        file.finish();
    }
}

/// What is broken is remembered as `None`, so that nobody is blamed for using it.
pub(crate) struct Resolver<'t> {
    mods: &'t [Mod],
    installed: BTreeSet<&'t str>,
    /// Where each mod defines what, by the path of the field.
    seen: BTreeMap<(usize, String), Origin>,
    properties: BTreeMap<Arc<str>, Option<Property>>,
    materials: BTreeMap<Name, Option<Material>>,
    merged: Merged,
}

impl Resolver<'_> {
    fn run(mut self, tables: Tables<'_>, player: Player) -> Resolved {
        self.add_engine();
        // Names first, because everything can use them.
        let mut materials = vec![];
        for (by, path, node) in tables.materials {
            if let Some(name) = self.define(by, path, &node) {
                self.materials.insert(name.clone(), None);
                materials.push((by, name, node));
            }
        }
        self.merged = self.merges(tables.merges);
        let renamed = self.renames(tables.renames);
        for (by, path, node) in tables.properties {
            if let Some(name) = self.define(by, path, &node) {
                let property = node.table().and_then(|fields| self.property(by, fields));
                self.properties.insert(name.as_str().into(), property);
            }
        }
        let mut states = vec![];
        for (owner, (by, path, node)) in tables.states {
            if let Some(name) = self.define(by, path, &node) {
                states.extend(State::read(owner, name, &self, by, &node));
            }
        }
        states.sort_by(|a, b| (a.owner, &a.name).cmp(&(b.owner, &b.name)));
        for (by, name, node) in materials {
            if let Some(mut fields) = node.table() {
                fields.need(COLOR);
                let mut settings = Settings::new();
                self.set(by, &fields, Some(&mut settings));
                let merged = vec![];
                (self.materials).insert(name, Some(Material { settings, merged }));
            }
        }
        for (by, name, node) in tables.patches {
            self.patch(by, name, &node);
        }
        let places = self.mods.iter().enumerate();
        let places: BTreeMap<_, _> = places.map(|(at, one)| (one.id.as_str(), at)).collect();
        merge::apply(self.merged, &mut self.materials, |id| places[id]);
        let properties = self.properties.into_iter();
        let materials = self.materials.into_iter();
        Resolved {
            properties: properties
                .filter_map(|(name, it)| Some((name, it?)))
                .collect(),
            materials: materials
                .filter_map(|(name, it)| Some((name, it?)))
                .collect(),
            renamed,
            states,
            player,
        }
    }

    /// Adds what is there without any mod.
    fn add_engine(&mut self) {
        let setting = |value| Setting {
            value,
            about: None,
            origin: None,
        };
        for (name, kind, default) in [
            (COLOR, Kind::Color, None),
            (SOLID, Kind::Bool, Some(setting(Value::Bool(true)))),
        ] {
            self.properties
                .insert(name.into(), Some(Property { kind, default }));
        }
        let air = [(SOLID.into(), vec![setting(Value::Bool(false))])];
        let name = Name::from_str(AIR).expect("it is a name");
        let air = Material {
            settings: air.into(),
            merged: vec![],
        };
        self.materials.insert(name, Some(air));
    }

    /// Everything that the mods merge. If several of them say something about the same material,
    /// the last one is right.
    fn merges(&self, entries: Vec<Entry<'_>>) -> Merged {
        let mut merges: BTreeMap<Name, Merge<'_>> = BTreeMap::new();
        for (by, name, node) in entries {
            let name = match Name::from_str(name) {
                Ok(name) => name,
                Err(error) => {
                    node.report(error.to_string());
                    continue;
                }
            };
            let Some(Value::Material(into)) = Kind::Material.value(&node) else {
                continue;
            };
            if [&name, &into].iter().any(|name| name.as_str() == AIR) {
                node.report("air cannot be merged");
                continue;
            }
            let there = |name| self.find(by, name, &node).is_some();
            if !there(&name) || !there(&into) {
                continue;
            }
            if let Some(last) = merges.get(&name).filter(|last| last.by == by) {
                node.report(set_twice(&last.node.origin(by)));
            }
            merges.insert(name, Merge { by, into, node });
        }
        merge::follow(merges, "merged into")
    }

    /// The new names of all materials that the mods have renamed.
    fn renames(&mut self, entries: Vec<Entry<'_>>) -> BTreeMap<Name, Name> {
        let mut renames: BTreeMap<Name, Merge<'_>> = BTreeMap::new();
        for (by, path, node) in entries {
            let Some(name) = self.define(by, path, &node) else {
                continue;
            };
            let Some(new) = node.expect("the new name, like \"oak_log\"", node.text()) else {
                continue;
            };
            let into = match Name::from_str(&format!("{}:{new}", self.mods[by].id)) {
                Ok(into) => into,
                Err(error) => {
                    node.report(error.to_string());
                    continue;
                }
            };
            if self.materials.contains_key(&name) {
                node.report("there still is a material with this name");
                continue;
            }
            renames.insert(name, Merge { by, into, node });
        }
        for Merge { into, node, .. } in renames.values() {
            if !self.materials.contains_key(into) && !renames.contains_key(into) {
                node.report(format!("there is no material `{into}`"));
            }
        }
        let ends = merge::follow(renames, "now").into_iter();
        ends.map(|(name, (end, _))| (name, end)).collect()
    }

    /// The whole name of something that a mod defines.
    fn define(&mut self, by: usize, path: &str, node: &Node<'_>) -> Option<Name> {
        let name = Name::from_str(&format!("{}:{path}", self.mods[by].id));
        let name = name.map_err(|error| node.report(error.to_string())).ok()?;
        match self.seen.entry((by, node.field.clone())) {
            btree_map::Entry::Vacant(entry) => _ = entry.insert(node.origin(by)),
            btree_map::Entry::Occupied(entry) => {
                node.report(format!("this is already defined in {}", entry.get()));
            }
        }
        Some(name)
    }

    fn property(&self, by: usize, mut fields: Fields<'_>) -> Option<Property> {
        let kind = Kind::read(&mut fields, TYPES)?;
        let default = fields.get("default");
        fields.finish();
        let default = match default {
            Some(node) => Some(Setting {
                value: self.default(by, &kind, &node)?,
                about: None,
                origin: Some(node.origin(by)),
            }),
            None => None,
        };
        Some(Property { kind, default })
    }

    /// A value that has to be there whichever mods are installed.
    pub fn default(&self, by: usize, kind: &Kind, node: &Node<'_>) -> Option<Value> {
        let value = kind.value(node)?;
        if let Value::Material(name) = &value {
            if self.mods[by].optional.contains(name.namespace()) {
                node.report("a default cannot come from an optional mod");
                return None;
            }
            self.find(by, name, node)?;
        }
        Some(self.remaining(value))
    }

    /// The same value, but never a material that is merged into another one.
    fn remaining(&self, value: Value) -> Value {
        match &value {
            Value::Material(name) => match self.merged.get(name) {
                Some((into, _)) => Value::Material(into.clone()),
                None => value,
            },
            _ => value,
        }
    }

    /// `None` if there is no such material, which is only fine if its mod is optional.
    fn find(&self, by: usize, name: &Name, node: &Node<'_>) -> Option<()> {
        self.check_owner(by, name.namespace(), node)?;
        let found = self.materials.contains_key(name);
        if !found {
            node.report(format!("there is no material `{name}`"));
        }
        found.then_some(())
    }

    /// `None` if the mod must not use names of the mod `id`, or if that one is optional and not
    /// there.
    fn check_owner(&self, by: usize, id: &str, node: &Node<'_>) -> Option<()> {
        if let Err(problem) = self.mods[by].may_use(id) {
            node.report(problem);
            return None;
        }
        (id == ENGINE || self.installed.contains(id)).then_some(())
    }

    fn patch(&mut self, by: usize, name: &str, node: &Node<'_>) {
        let Some(fields) = node.table() else {
            return;
        };
        let name = match Name::from_str(name) {
            Ok(name) => name,
            Err(error) => return node.report(error.to_string()),
        };
        if name.as_str() == AIR {
            return node.report("air cannot be changed");
        }
        if name.namespace() == self.mods[by].id {
            return node.report(
                "this material belongs to the mod itself, so it can be changed where it is defined",
            );
        }
        let found = self.find(by, &name, node);
        // Taken out for a moment, so that the others can be looked at meanwhile.
        let mut material = found.and_then(|()| self.materials.get_mut(&name)?.take());
        // A mistake is a mistake, whether the other mod is there or not.
        let settings = material.as_mut().map(|material| &mut material.settings);
        self.set(by, &fields, settings);
        if material.is_some() {
            self.materials.insert(name, material);
        }
    }

    /// Adds what one table says about a material.
    fn set(&self, by: usize, fields: &Fields<'_>, mut settings: Option<&mut Settings>) {
        for (name, node) in fields.all() {
            let owner = name.split_once(':').map(|(id, _)| id);
            if owner.is_some_and(|id| self.check_owner(by, id, &node).is_none()) {
                continue;
            }
            let Some((name, property)) = self.properties.get_key_value(name) else {
                node.report(match owner {
                    Some(_) => format!("there is no property `{name}`"),
                    None => format!(
                        "there is no such field here, only `{COLOR}`, `{SOLID}`, and properties \
                         like `some_mod:hardness`"
                    ),
                });
                continue;
            };
            let Some(value) = property
                .as_ref()
                .and_then(|property| property.kind.value(&node))
            else {
                continue;
            };
            if let Value::Material(name) = &value
                && self.find(by, name, &node).is_none()
            {
                continue;
            }
            let Some(settings) = &mut settings else {
                continue;
            };
            let all = settings.entry(name.clone()).or_default();
            let last = all
                .last()
                .and_then(|setting: &Setting| setting.origin.as_ref());
            if let Some(last) = last.filter(|last| last.by == by) {
                node.report(set_twice(last));
            }
            all.push(Setting {
                value: self.remaining(value),
                about: None,
                origin: Some(node.origin(by)),
            });
        }
    }
}

pub(crate) fn set_twice(other: &Origin) -> String {
    format!("the same mod sets this in {other}")
}
