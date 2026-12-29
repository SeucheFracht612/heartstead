//! Reading tables field by field. Every problem is reported with its place, and reading goes on.

use std::{collections::BTreeSet, ops::Range, sync::Arc};

use toml::{
    Spanned,
    de::{DeString, DeTable, DeValue},
};

use crate::{
    content::Origin,
    problem::{Problem, Report},
};

/// A text from a mod.
pub(crate) struct File<'a> {
    /// The whole path, for messages.
    pub path: Arc<str>,
    pub text: &'a str,
    report: &'a Report,
    /// Where each line starts, except the first one.
    lines: Vec<usize>,
}

impl<'a> File<'a> {
    pub fn new(path: Arc<str>, text: &'a str, report: &'a Report) -> Self {
        let ends = text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n');
        Self {
            path,
            text,
            report,
            lines: ends.map(|(at, _)| at + 1).collect(),
        }
    }

    /// `None` if there are mistakes in the grammar. Of each line, only the first one is reported,
    /// because the others usually follow from it.
    pub fn parse(&self) -> Option<Spanned<DeTable<'a>>> {
        let (table, errors) = DeTable::parse_recoverable(self.text);
        let mut lines = BTreeSet::new();
        for error in &errors {
            let line = error.span().map(|span| self.line(&span));
            if lines.insert(line) {
                self.report.add(Problem {
                    file: self.path.to_string(),
                    line,
                    field: String::new(),
                    message: error.message().to_owned(),
                });
            }
        }
        errors.is_empty().then_some(table)
    }

    fn line(&self, span: &Range<usize>) -> usize {
        self.lines.partition_point(|start| *start <= span.start) + 1
    }
}

/// A value in a file.
#[derive(Clone)]
pub(crate) struct Node<'t> {
    file: &'t File<'t>,
    pub line: usize,
    /// Such as `material.granite.color`.
    pub field: String,
    value: &'t DeValue<'t>,
}

impl<'t> Node<'t> {
    pub fn report(&self, message: impl Into<String>) {
        self.file.report.add(Problem {
            file: self.file.path.to_string(),
            line: Some(self.line),
            field: self.field.clone(),
            message: message.into(),
        });
    }

    /// Reports it if there is no result, because the value is not `what`.
    pub fn expect<T>(&self, what: &str, result: Option<T>) -> Option<T> {
        if result.is_none() {
            self.report(format!("expected {what}, found {}", found(self.value)));
        }
        result
    }

    pub fn text(&self) -> Option<&'t str> {
        match self.value {
            DeValue::String(text) => Some(text),
            _ => None,
        }
    }

    pub fn bool(&self) -> Option<bool> {
        self.value.as_bool()
    }

    pub fn integer(&self) -> Option<i64> {
        let number = self.value.as_integer()?;
        i64::from_str_radix(number.as_str(), number.radix()).ok()
    }

    /// Never infinite. Whole numbers are fine, too.
    pub fn number(&self) -> Option<f64> {
        if let Some(number) = self.integer() {
            return Some(number as f64);
        }
        let number: f64 = self.value.as_float()?.as_str().parse().ok()?;
        number.is_finite().then_some(number)
    }

    pub fn list(&self) -> Option<Vec<Node<'t>>> {
        let DeValue::Array(list) = self.value else {
            return None;
        };
        let node = |(index, value): (usize, &'t Spanned<DeValue<'t>>)| Node {
            file: self.file,
            line: self.file.line(&value.span()),
            field: format!("{}[{index}]", self.field),
            value: value.get_ref(),
        };
        Some(list.iter().enumerate().map(node).collect())
    }

    /// Reports it if this is no table.
    pub fn table(&self) -> Option<Fields<'t>> {
        let table = match self.value {
            DeValue::Table(table) => Some(table),
            _ => None,
        };
        Some(Fields {
            file: self.file,
            line: self.line,
            field: self.field.clone(),
            table: self.expect("a table", table)?,
            known: BTreeSet::new(),
        })
    }

    /// `by` is the place of the mod that wrote this.
    pub fn origin(&self, by: usize) -> Origin {
        Origin {
            by,
            file: self.file.path.clone(),
            line: self.line,
        }
    }
}

/// The fields of a table.
pub(crate) struct Fields<'t> {
    file: &'t File<'t>,
    line: usize,
    /// The path of the table. Empty for the whole file.
    field: String,
    table: &'t DeTable<'t>,
    /// Everything that somebody has asked for.
    known: BTreeSet<&'static str>,
}

impl<'t> Fields<'t> {
    /// The outermost table of a file.
    pub fn of(file: &'t File<'t>, table: &'t Spanned<DeTable<'t>>) -> Self {
        Self {
            file,
            line: 1,
            field: String::new(),
            table: table.get_ref(),
            known: BTreeSet::new(),
        }
    }

    pub fn get(&mut self, name: &'static str) -> Option<Node<'t>> {
        self.known.insert(name);
        let (key, value) = self.table.get_key_value(name)?;
        Some(self.node(key, value))
    }

    fn node(&self, key: &'t Spanned<DeString<'t>>, value: &'t Spanned<DeValue<'t>>) -> Node<'t> {
        let name = key.get_ref();
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
        let dot = if self.field.is_empty() { "" } else { "." };
        let field = match !name.is_empty() && name.chars().all(plain) {
            true => format!("{}{dot}{name}", self.field),
            false => format!("{}{dot}{name:?}", self.field),
        };
        Node {
            file: self.file,
            line: self.file.line(&key.span()),
            field,
            value: value.get_ref(),
        }
    }

    /// Reports it if there is no such field.
    pub fn need(&mut self, name: &'static str) -> Option<Node<'t>> {
        let node = self.get(name);
        if node.is_none() {
            self.file.report.add(Problem {
                file: self.file.path.to_string(),
                line: Some(self.line),
                field: self.field.clone(),
                message: format!("`{name}` is missing"),
            });
        }
        node
    }

    /// All fields, by name.
    pub fn all(&self) -> impl Iterator<Item = (&'t str, Node<'t>)> {
        let fields = self.table.iter();
        fields.map(|(key, value)| (key.get_ref().as_ref(), self.node(key, value)))
    }

    /// Reports every field that nobody has asked for. Otherwise, a typo would do nothing, and
    /// nobody would know why.
    pub fn finish(self) {
        for (_, node) in self.all().filter(|(name, _)| !self.known.contains(name)) {
            let known: Vec<_> = self.known.iter().map(|name| format!("`{name}`")).collect();
            let known = known.join(", ");
            node.report(format!("there is no such field here, only {known}"));
        }
    }
}

/// A value in a few words.
fn found(value: &DeValue<'_>) -> String {
    const LONGEST: usize = 40;
    let short = |text: &str| match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    };
    match value {
        DeValue::String(text) => format!("{:?}", short(text)),
        DeValue::Integer(n) => short(&n.to_string()),
        DeValue::Float(n) => short(&n.to_string()),
        DeValue::Boolean(value) => value.to_string(),
        DeValue::Datetime(_) => "a date".to_owned(),
        DeValue::Array(_) => "a list".to_owned(),
        DeValue::Table(_) => "a table".to_owned(),
    }
}
