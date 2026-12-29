//! What the code of a mod can ask about the content. It makes no difference which interface it
//! uses for that, or whether it runs in a sandbox.

use std::sync::Arc;

use hs_world::material::MaterialId;

use crate::{
    content::Content,
    value::{Kind, Value},
};

/// A value as code sees it: a choice is a text, and a material is a number.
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

    /// Fails in words for the author of the mod if `what` is of another kind.
    pub fn check(self, what: &str, kind: &Kind) -> Result<(), String> {
        match self == Self::of(kind) {
            true => Ok(()),
            false => {
                let (found, wanted) = (kind.name(), self.name());
                Err(format!("{what} has the type `{found}`, not `{wanted}`"))
            }
        }
    }
}

/// Answers the questions of one mod. Whatever goes wrong is said in words for its author.
#[derive(Debug, Clone)]
pub struct Lookup {
    content: Arc<Content>,
    /// The place of the mod in there.
    by: usize,
}

impl Lookup {
    /// `by` is the place of the mod in the content.
    pub fn new(content: Arc<Content>, by: usize) -> Self {
        Self { content, by }
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    /// The ID of the mod that asks.
    pub fn id(&self) -> &str {
        &self.content.mods()[self.by].id
    }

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

    /// Fails if this name is from a mod that this one must not use, or that is not there.
    pub fn knows(&self, name: &str) -> Result<(), String> {
        let id = name.split_once(':').map(|(id, _)| id);
        let id = id.ok_or_else(|| format!("`{name}` does not say which mod it is from"))?;
        match self.has(id)? {
            true => Ok(()),
            false => Err(format!("the mod `{id}` is not there")),
        }
    }

    pub fn plain(&self, value: &Value) -> Plain {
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
}
