//! What the code of a mod can ask the engine for. It makes no difference whether that code is in
//! a sandbox or, when testing a mod, a part of the program.

use std::sync::Arc;

use glam::DVec3;
use hs_core::{
    id::{Name, PlayerId},
    pos::{InSpace, MicroPos, SpaceId, VoxelPos},
    time::WorldTime,
};
use hs_mod::{Content, Kind, Owner, Value};
use hs_world::{
    chunk::{Brick, Solid},
    material::MaterialId,
};

use crate::{
    memory::{FieldId, Fields},
    transaction::{Transaction, WriteError},
};

/// A value as mods see it: a choice is a text, and a material is a number.
#[derive(Debug, Clone, PartialEq)]
pub enum Plain {
    Bool(bool),
    Integer(i64),
    Number(f64),
    Text(Arc<str>),
    Material(MaterialId),
    Color([u8; 3]),
    Bytes(Arc<[u8]>),
}

/// Which of them it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainKind {
    Bool,
    Integer,
    Number,
    Text,
    Material,
    Color,
    Bytes,
}

/// The solid part of a voxel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Whole(MaterialId),
    /// With its parent.
    Refined(MaterialId),
}

/// Someone who is here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Person {
    pub id: PlayerId,
    pub space: SpaceId,
    /// The middle between both feet.
    pub feet: DVec3,
    pub width: f64,
    pub height: f64,
}

/// Answers the questions of one mod. Whatever goes wrong is said in words for its author.
#[derive(Debug)]
pub struct Access {
    content: Arc<Content>,
    /// The place of the mod in there.
    by: usize,
    fields: Fields,
}

/// A voxel, or `None` outside the world.
pub fn voxel(space: u32, [x, y, z]: [i64; 3]) -> Option<InSpace<VoxelPos>> {
    let pos = VoxelPos::new(x, y, z).ok()?;
    let space = SpaceId(space);
    Some(InSpace { space, pos })
}

impl PlainKind {
    fn of(kind: &Kind) -> Self {
        match kind {
            Kind::Bool => Self::Bool,
            Kind::Integer { .. } => Self::Integer,
            Kind::Number { .. } => Self::Number,
            Kind::Text | Kind::Choice(_) => Self::Text,
            Kind::Material => Self::Material,
            Kind::Color => Self::Color,
            Kind::Bytes => Self::Bytes,
        }
    }

    /// As it is called in the files of a mod.
    fn name(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Text => "text",
            Self::Material => "material",
            Self::Color => "color",
            Self::Bytes => "bytes",
        }
    }

    fn check(self, what: &str, kind: &Kind) -> Result<(), String> {
        match self == Self::of(kind) {
            true => Ok(()),
            false => {
                let (found, wanted) = (kind.name(), self.name());
                Err(format!("{what} has the type `{found}`, not `{wanted}`"))
            }
        }
    }
}

impl Access {
    /// `by` is the place of the mod in the content.
    pub fn new(content: Arc<Content>, by: usize) -> Self {
        Self {
            fields: Fields::new(&content),
            content,
            by,
        }
    }

    // What mods define

    pub fn material(&self, name: &str) -> Result<MaterialId, String> {
        self.knows(name)?;
        let material = self.content.find(name);
        material.ok_or_else(|| format!("there is no material `{name}`"))
    }

    /// Whether a mod is there.
    pub fn has(&self, id: &str) -> Result<bool, String> {
        self.content.is_there(self.by, id)
    }

    /// The values of a property, by the number of the material.
    pub fn property(&self, name: &str, kind: PlainKind) -> Result<Vec<Option<Plain>>, String> {
        if name.contains(':') {
            self.knows(name)?;
        }
        let found = self.content.kind(name);
        let found = found.ok_or_else(|| format!("there is no property `{name}`"))?;
        kind.check(&format!("the property `{name}`"), found)?;
        let value = |number| {
            let value = self.content.value(MaterialId(number), name)?;
            Some(self.plain(value))
        };
        Ok((0..)
            .take(self.content.material_count())
            .map(value)
            .collect())
    }

    pub fn field(
        &self,
        owner: Owner,
        state: &str,
        name: &str,
        kind: PlainKind,
    ) -> Result<FieldId, String> {
        self.knows(state)?;
        let found = self.fields.find(owner, state, name);
        let found = found.ok_or_else(|| {
            let of = match owner {
                Owner::Player => "players",
                _ => "the world",
            };
            format!("there is no field `{name}` in a state `{state}` of {of}")
        })?;
        let has = self.fields.kind(found).expect("it was just found");
        kind.check(&format!("the field `{name}`"), has)?;
        Ok(found)
    }

    /// Fails if this name is from a mod that this one must not use, or that is not there.
    fn knows(&self, name: &str) -> Result<(), String> {
        let id = name.split_once(':').map(|(id, _)| id);
        let id = id.ok_or_else(|| format!("`{name}` does not say which mod it is from"))?;
        match self.has(id)? {
            true => Ok(()),
            false => Err(format!("the mod `{id}` is not there")),
        }
    }

    fn plain(&self, value: &Value) -> Plain {
        match value {
            Value::Bool(value) => Plain::Bool(*value),
            Value::Integer(number) => Plain::Integer(*number),
            Value::Number(number) => Plain::Number(*number),
            Value::Text(text) | Value::Choice(text) => Plain::Text(text.clone()),
            Value::Material(name) => {
                let material = self.content.find(name.as_str());
                Plain::Material(material.expect("every name in a value is checked"))
            }
            Value::Color(color) => Plain::Color(*color),
            Value::Bytes(bytes) => Plain::Bytes(bytes.clone()),
        }
    }

    // The world

    /// `None` if that place is not loaded.
    pub fn cell(&self, world: &Transaction, at: Option<InSpace<VoxelPos>>) -> Option<Shape> {
        Some(match world.grid().cell(at?)?.solid {
            Solid::Whole(material) => Shape::Whole(material),
            Solid::Refined { parent, .. } => Shape::Refined(parent),
        })
    }

    pub fn set(
        &self,
        world: &mut Transaction,
        at: Option<InSpace<VoxelPos>>,
        material: MaterialId,
    ) -> Result<bool, String> {
        done(world.set(inside(at)?, material))
    }

    pub fn micro(
        &self,
        world: &Transaction,
        at: Option<InSpace<VoxelPos>>,
        micro: MicroPos,
    ) -> Option<MaterialId> {
        Some(match world.grid().cell(at?)?.solid {
            Solid::Whole(material) => material,
            Solid::Refined { brick, .. } => brick.get(micro),
        })
    }

    pub fn set_micro(
        &self,
        world: &mut Transaction,
        at: Option<InSpace<VoxelPos>>,
        micro: MicroPos,
        material: MaterialId,
    ) -> Result<bool, String> {
        done(world.set_micro(inside(at)?, micro, material))
    }

    /// All microvoxels, by index.
    pub fn brick(
        &self,
        world: &Transaction,
        at: Option<InSpace<VoxelPos>>,
    ) -> Option<Vec<MaterialId>> {
        Some(match world.grid().cell(at?)?.solid {
            Solid::Whole(material) => vec![material; MicroPos::COUNT],
            Solid::Refined { brick, .. } => {
                let mut cells = vec![MaterialId::AIR; MicroPos::COUNT];
                brick.read(&mut cells);
                cells
            }
        })
    }

    /// `cells` has to have one material for each microvoxel.
    pub fn set_brick(
        &self,
        world: &mut Transaction,
        at: Option<InSpace<VoxelPos>>,
        parent: MaterialId,
        cells: &[MaterialId],
    ) -> Result<bool, String> {
        done(world.set_brick(inside(at)?, parent, Brick::from_cells(cells)))
    }

    /// Everyone who is here, by ID.
    pub fn players(&self, world: &Transaction) -> Vec<Person> {
        let person = |(id, mover): (PlayerId, &hs_sim::movement::Mover)| {
            let size = mover.bounds().max - mover.bounds().min;
            Person {
                id,
                space: mover.space(),
                feet: mover.body().at,
                width: size.x,
                height: size.y,
            }
        };
        world.players().iter().map(person).collect()
    }

    pub fn time(&self, world: &Transaction) -> WorldTime {
        world.time()
    }

    pub fn get(
        &self,
        world: &Transaction,
        field: FieldId,
        player: Option<PlayerId>,
    ) -> Result<Plain, String> {
        let value = world.memory().get(field, player);
        let value = value.map_err(|error| error.to_string())?;
        Ok(self.plain(value))
    }

    pub fn put(
        &self,
        world: &mut Transaction,
        field: FieldId,
        player: Option<PlayerId>,
        value: Plain,
    ) -> Result<(), String> {
        let value = match value {
            Plain::Bool(value) => Value::Bool(value),
            Plain::Integer(number) => Value::Integer(number),
            Plain::Number(number) => Value::Number(number),
            Plain::Text(text) => match self.fields.kind(field) {
                Some(Kind::Choice(_)) => Value::Choice(text),
                _ => Value::Text(text),
            },
            Plain::Material(material) => Value::Material(self.name(material)?),
            Plain::Color(color) => Value::Color(color),
            Plain::Bytes(bytes) => Value::Bytes(bytes),
        };
        let by = &self.content.mods()[self.by].id;
        done(world.remember(by, field, player, value))
    }

    fn name(&self, material: MaterialId) -> Result<Name, String> {
        match usize::from(material.0) < self.content.material_count() {
            true => Ok(self.content.name(material).clone()),
            false => Err(format!("{} is not the number of a material", material.0)),
        }
    }
}

fn inside(at: Option<InSpace<VoxelPos>>) -> Result<InSpace<VoxelPos>, String> {
    at.ok_or_else(|| "this is outside the world".to_owned())
}

fn done<T>(result: Result<T, WriteError>) -> Result<T, String> {
    result.map_err(|error| error.to_string())
}
