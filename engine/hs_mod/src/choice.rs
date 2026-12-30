//! Which of the installed mods a world uses.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    manifest::Manifest,
    problem::{Problems, Report},
    source::Source,
};

/// What somebody wants to have in a world.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Choice {
    /// The IDs of all mods that the world had until now. `None` if it is new, and gets all that
    /// are installed.
    pub now: Option<BTreeSet<String>>,
    /// More of them.
    pub add: BTreeSet<String>,
    /// Those that the world does not get any more, or never.
    pub remove: BTreeSet<String>,
}

/// The mods of a world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub sources: Vec<Source>,
    /// The IDs of all others that are installed.
    pub unused: BTreeSet<String>,
}

impl Choice {
    /// Finds the mods among all that are installed. Whatever a mod needs comes with it. Fails if
    /// one is not there, or if it needs another one that should not be in the world.
    pub fn apply(&self, installed: Vec<Source>) -> Result<Chosen, Problems> {
        /// Where problems are that no file is to blame for.
        const LIST: &str = "the mods of this world";
        let report = Report::default();
        let read = |source| Manifest::read(source, &report);
        let manifests: Vec<_> = installed.into_iter().filter_map(read).collect();
        report.check()?;
        let mut needs: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for one in &manifests {
            let needed = one.uses.iter().filter(|(_, other)| !other.optional);
            let needed = needed.map(|(id, _)| &id[..]);
            needs.entry(&one.id).or_default().extend(needed);
        }

        for id in self.add.intersection(&self.remove) {
            report.about(LIST, format!("`{id}` cannot be added and removed at once"));
        }
        for id in self.add.iter().filter(|id| !needs.contains_key(&id[..])) {
            report.about(
                LIST,
                format!("`{id}` is not installed, so it cannot be added"),
            );
        }
        let has = |id: &String| self.now.as_ref().is_some_and(|now| now.contains(id));
        for id in &self.remove {
            if !needs.contains_key(&id[..]) && !has(id) {
                report.about(LIST, format!("there is no `{id}` that could be removed"));
            }
        }
        let mut chosen: BTreeSet<&str> = match &self.now {
            Some(now) => now.iter().map(String::as_str).collect(),
            None => needs.keys().copied().collect(),
        };
        chosen.extend(self.add.iter().map(String::as_str));
        chosen.retain(|id| !self.remove.contains(*id));
        let mut open: Vec<_> = chosen.iter().copied().collect();
        while let Some(id) = open.pop() {
            let Some(needed) = needs.get(id) else {
                if !self.add.contains(id) {
                    report.about(LIST, format!("`{id}` is one of them, but not installed"));
                }
                continue;
            };
            for other in needed {
                if self.remove.contains(*other) {
                    report.about(LIST, format!("`{id}` needs `{other}`, so it has to stay"));
                } else if needs.contains_key(other) && chosen.insert(other) {
                    open.push(other);
                }
            }
        }
        report.check()?;
        let chosen: BTreeSet<_> = chosen.into_iter().map(str::to_owned).collect();
        let (used, others): (Vec<_>, Vec<_>) =
            (manifests.into_iter()).partition(|one| chosen.contains(&one.id));
        Ok(Chosen {
            sources: used.into_iter().map(|one| one.source).collect(),
            unused: others.into_iter().map(|one| one.id).collect(),
        })
    }
}
