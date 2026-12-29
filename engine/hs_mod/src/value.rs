//! The values that fields can have.

use std::{
    collections::BTreeSet,
    fmt::{self, Display},
    str::FromStr,
    sync::Arc,
};

use hs_core::id::Name;

use crate::{
    fields::{Fields, Node},
    manifest::is_plain,
};

/// Characters.
const MAX_TEXT: usize = 1000;
const MAX_CHOICE: usize = 64;
const MAX_BYTES: usize = 64 << 10;

/// The value of a field.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Integer(i64),
    /// Never infinite, and always a number.
    Number(f64),
    Text(Arc<str>),
    Choice(Arc<str>),
    Material(Name),
    /// Red, green, and blue, in sRGB.
    Color([u8; 3]),
    /// Cannot stand in a file.
    Bytes(Arc<[u8]>),
}

/// As it would stand in a file.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(value) => write!(f, "{value}"),
            Self::Integer(number) => write!(f, "{number}"),
            Self::Number(number) => write!(f, "{number:?}"),
            Self::Text(text) | Self::Choice(text) => write!(f, "{text:?}"),
            Self::Material(name) => write!(f, "\"{name}\""),
            Self::Color([red, green, blue]) => write!(f, "\"#{red:02x}{green:02x}{blue:02x}\""),
            Self::Bytes(bytes) => write!(f, "{} bytes", bytes.len()),
        }
    }
}

/// Which values a field can have.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Bool,
    Integer {
        min: i64,
        max: i64,
    },
    Number {
        min: f64,
        max: f64,
    },
    Text,
    Choice(Vec<Arc<str>>),
    Material,
    Color,
    /// Only the mod knows what they mean.
    Bytes,
}

impl Kind {
    /// Reads `type` and whatever belongs to it.
    pub(crate) fn read(fields: &mut Fields<'_>, types: &[&str]) -> Option<Self> {
        let kind = fields.need("type")?;
        let name = types.iter().find(|name| kind.text() == Some(name));
        Some(match *kind.expect(&one_of(types), name)? {
            "bool" => Self::Bool,
            "integer" => {
                let (min, max) = range(
                    fields,
                    (i64::MIN, i64::MAX),
                    "a whole number",
                    Node::integer,
                )?;
                Self::Integer { min, max }
            }
            "number" => {
                let (min, max) = range(fields, (f64::MIN, f64::MAX), "a number", Node::number)?;
                Self::Number { min, max }
            }
            "text" => Self::Text,
            "choice" => {
                let node = fields.need("choices")?;
                let what = "a list of different names from a-z, 0-9, and _";
                Self::Choice(node.expect(what, choices(&node))?)
            }
            "material" => Self::Material,
            "bytes" => Self::Bytes,
            other => unreachable!("`{other}` is offered as a type, but nobody reads it"),
        })
    }

    /// What stands behind `type`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Integer { .. } => "integer",
            Self::Number { .. } => "number",
            Self::Text => "text",
            Self::Choice(_) => "choice",
            Self::Material => "material",
            Self::Color => "color",
            Self::Bytes => "bytes",
        }
    }

    /// Fails in words for the author of a mod if a field of this kind cannot have this value.
    /// Whether a material exists has to be checked by others.
    pub fn check(&self, value: &Value) -> Result<(), String> {
        match self.fits(value) {
            true => Ok(()),
            false => Err(format!("expected {}, found {value}", self.describe())),
        }
    }

    fn fits(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::Integer { min, max }, Value::Integer(number)) => (min..=max).contains(&number),
            (Self::Number { min, max }, Value::Number(number)) => (min..=max).contains(&number),
            (Self::Text, Value::Text(text)) => text.chars().count() <= MAX_TEXT,
            (Self::Choice(choices), Value::Choice(choice)) => choices.contains(choice),
            (Self::Bytes, Value::Bytes(bytes)) => bytes.len() <= MAX_BYTES,
            (Self::Bool, Value::Bool(_))
            | (Self::Material, Value::Material(_))
            | (Self::Color, Value::Color(_)) => true,
            _ => false,
        }
    }

    /// Reports it if the value does not fit. Whether a material exists has to be checked by others.
    pub(crate) fn value(&self, node: &Node<'_>) -> Option<Value> {
        let value = match self {
            Self::Bool => node.bool().map(Value::Bool),
            Self::Integer { .. } => node.integer().map(Value::Integer),
            Self::Number { .. } => node.number().map(Value::Number),
            Self::Text => node.text().map(|text| Value::Text(text.into())),
            Self::Choice(_) => node.text().map(|text| Value::Choice(text.into())),
            Self::Material => {
                let name = node.text().and_then(|name| Name::from_str(name).ok());
                name.map(Value::Material)
            }
            Self::Color => node.text().and_then(color).map(Value::Color),
            Self::Bytes => None,
        };
        node.expect(&self.describe(), value.filter(|value| self.fits(value)))
    }

    fn describe(&self) -> String {
        match self {
            Self::Bool => "true or false".to_owned(),
            Self::Integer { min, max } => {
                let limits = [
                    (*min > i64::MIN).then_some(min),
                    (*max < i64::MAX).then_some(max),
                ];
                format!("a whole number{}", between(limits))
            }
            Self::Number { min, max } => {
                let limits = [
                    (*min > f64::MIN).then_some(min),
                    (*max < f64::MAX).then_some(max),
                ];
                format!("a number{}", between(limits))
            }
            Self::Text => format!("a text of at most {MAX_TEXT} characters"),
            Self::Choice(choices) => one_of(choices),
            Self::Material => "the name of a material like \"some_mod:granite\"".to_owned(),
            Self::Color => "a colour like \"#3c3c46\"".to_owned(),
            Self::Bytes => format!("at most {MAX_BYTES} bytes"),
        }
    }
}

pub(crate) fn one_of(names: &[impl Display]) -> String {
    let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
    format!("one of {}", names.join(", "))
}

fn between<T: Display>(limits: [Option<T>; 2]) -> String {
    match limits {
        [Some(min), Some(max)] => format!(" from {min} to {max}"),
        [Some(min), None] => format!(" of at least {min}"),
        [None, Some(max)] => format!(" of at most {max}"),
        [None, None] => String::new(),
    }
}

/// Reads `min` and `max`, which do not have to be there.
fn range<'t, T: PartialOrd>(
    fields: &mut Fields<'t>,
    (lowest, highest): (T, T),
    what: &str,
    read: impl Fn(&Node<'t>) -> Option<T>,
) -> Option<(T, T)> {
    let mut limit = |name, otherwise| match fields.get(name) {
        Some(node) => node.expect(what, read(&node)),
        None => Some(otherwise),
    };
    let (min, max) = (limit("min", lowest), limit("max", highest));
    let (min, max) = (min?, max?);
    if min > max {
        let node = fields.get("max").or(fields.get("min"));
        node.expect("one of them is there")
            .report("it is lower than `min`");
        return None;
    }
    Some((min, max))
}

fn choices(node: &Node<'_>) -> Option<Vec<Arc<str>>> {
    let list = node.list()?;
    let choices: Vec<_> = list.iter().map(Node::text).collect::<Option<_>>()?;
    let different: BTreeSet<_> = choices.iter().collect();
    let fits = !choices.is_empty()
        && different.len() == choices.len()
        && choices.iter().all(|choice| is_plain(choice, MAX_CHOICE));
    fits.then(|| choices.into_iter().map(Into::into).collect())
}

fn color(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}
