//! What is wrong with a mod, in words for its author.

use std::{cell::RefCell, fmt};

/// Problems beyond this are only counted.
const MAX_PROBLEMS: usize = 100;

/// Something that is wrong with a mod.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    /// The file or folder, as somebody would type it.
    pub file: String,
    /// Counted from 1. `None` if it is about the whole file.
    pub line: Option<usize>,
    /// Such as `material.granite.color`. Empty if it is not about a field.
    pub field: String,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.file)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        if !self.field.is_empty() {
            write!(f, ": {}", self.field)?;
        }
        write!(f, ": {}", self.message)
    }
}

/// Everything that is wrong, one line for each. Never empty.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub struct Problems {
    /// By file and line.
    pub list: Vec<Problem>,
    /// How many more there are.
    pub more: usize,
}

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, problem) in self.list.iter().enumerate() {
            let separator = if index == 0 { "" } else { "\n" };
            write!(f, "{separator}{problem}")?;
        }
        match self.more {
            0 => Ok(()),
            more => write!(f, "\nand {more} more"),
        }
    }
}

/// Collects problems, so that all of them can be reported at once.
#[derive(Debug, Default)]
pub(crate) struct Report {
    found: RefCell<(Vec<Problem>, usize)>,
}

impl Report {
    pub fn add(&self, problem: Problem) {
        let (list, more) = &mut *self.found.borrow_mut();
        match list.len() < MAX_PROBLEMS {
            true => list.push(problem),
            false => *more += 1,
        }
    }

    /// Something that is not about a certain line.
    pub fn about(&self, file: &str, message: impl Into<String>) {
        self.add(Problem {
            file: file.to_owned(),
            line: None,
            field: String::new(),
            message: message.into(),
        });
    }

    /// Fails if anything has been reported so far.
    pub fn check(&self) -> Result<(), Problems> {
        let (mut list, more) = self.found.borrow().clone();
        list.sort();
        match list.is_empty() {
            true => Ok(()),
            false => Err(Problems { list, more }),
        }
    }
}
