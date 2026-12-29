//! What mods want to remember about things in the world.

use std::collections::BTreeMap;

use hs_core::id::Name;

use crate::{
    content::Origin,
    fields::Node,
    manifest::is_plain,
    resolve::Resolver,
    value::{Kind, Value, one_of},
};

/// Characters in the name of a field.
const MAX_FIELD: usize = 64;

/// Every type that a field can have.
const TYPES: &[&str] = &[
    "bool", "integer", "number", "text", "choice", "material", "bytes",
];

/// What a state belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    Voxel,
    Object,
    Entity,
    Item,
    Player,
    World,
}

impl Owner {
    pub(crate) const ALL: [(&'static str, Self); 6] = [
        ("voxel", Self::Voxel),
        ("object", Self::Object),
        ("entity", Self::Entity),
        ("item", Self::Item),
        ("player", Self::Player),
        ("world", Self::World),
    ];
}

/// Who gets to know a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visible {
    /// Whoever can see the thing.
    Everyone,
    /// Only the player it belongs to.
    Owner,
    /// It never leaves the server.
    Server,
}

const VISIBLE: [(&str, Visible); 3] = [
    ("everyone", Visible::Everyone),
    ("owner", Visible::Owner),
    ("server", Visible::Server),
];

/// Something that a mod remembers about voxels, players, or others.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub owner: Owner,
    pub name: Name,
    /// Grows whenever the fields change, so that old values can be converted.
    pub version: u32,
    pub fields: BTreeMap<String, StateField>,
    pub origin: Origin,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateField {
    pub kind: Kind,
    /// Only bytes have none. They are empty at first.
    pub default: Option<Value>,
    pub visible: Visible,
}

impl State {
    /// `None` if there are problems with it.
    pub(crate) fn read(
        owner: Owner,
        name: Name,
        resolver: &Resolver<'_>,
        by: usize,
        node: &Node<'_>,
    ) -> Option<Self> {
        let mut table = node.table()?;
        let versions = Kind::Integer {
            min: 1,
            max: u32::MAX.into(),
        };
        let version = table.need("version").and_then(|node| versions.value(&node));
        let mut fields = BTreeMap::new();
        let list = table.get("fields").and_then(|node| node.table());
        for (name, node) in list.iter().flat_map(|list| list.all()) {
            if !is_plain(name, MAX_FIELD) {
                node.report(format!(
                    "the name of a field has 1 to {MAX_FIELD} characters from a-z, 0-9, and _"
                ));
            }
            if let Some(field) = StateField::read(owner, resolver, by, &node) {
                fields.insert(name.to_owned(), field);
            }
        }
        table.finish();
        let Value::Integer(version) = version? else {
            unreachable!("it is a whole number");
        };
        Some(Self {
            owner,
            name,
            version: version.try_into().expect("it is in the range"),
            fields,
            origin: node.origin(by),
        })
    }
}

impl StateField {
    fn read(owner: Owner, resolver: &Resolver<'_>, by: usize, node: &Node<'_>) -> Option<Self> {
        let mut fields = node.table()?;
        let kind = Kind::read(&mut fields, TYPES)?;
        if kind == Kind::Bytes {
            // The engine cannot tell what is in there, so it cannot tell who may see it.
            fields.finish();
            return Some(Self {
                kind,
                default: None,
                visible: Visible::Server,
            });
        }
        let default = fields
            .need("default")
            .and_then(|node| resolver.default(by, &kind, &node));
        let visible = fields.need("visible").and_then(|node| {
            let found = VISIBLE.iter().find(|(name, _)| node.text() == Some(name));
            let (_, visible) = node.expect(&one_of(&VISIBLE.map(|(name, _)| name)), found)?;
            if *visible == Visible::Owner && matches!(owner, Owner::Voxel | Owner::World) {
                node.report("nobody owns this, so it can only be `everyone` or `server`");
            }
            Some(*visible)
        });
        fields.finish();
        Some(Self {
            kind,
            default: Some(default?),
            visible: visible?,
        })
    }
}
