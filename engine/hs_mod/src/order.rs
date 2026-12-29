//! In which order mods load.

use std::collections::{BTreeMap, BTreeSet, VecDeque, btree_map::Entry};

use crate::{content::Mod, manifest::Manifest, problem::Report};

/// Why one mod loads after another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// It uses the other one. If only indirectly, these are the mods in between.
    Uses(Vec<String>),
    /// Nothing connects the two, but it uses this mod, which loads even later than the other one.
    Waits(String),
    /// Nothing connects the two, so their IDs decide.
    Id,
}

/// Sorts mods so that each one comes after everything that it uses. Where that leaves a choice, the
/// lowest ID is next. `None` if that is impossible.
pub(crate) fn sort(mods: Vec<Manifest>, report: &Report) -> Option<Vec<Manifest>> {
    let mut waiting = BTreeMap::new();
    for one in mods {
        match waiting.entry(one.id.clone()) {
            Entry::Vacant(entry) => _ = entry.insert(one),
            Entry::Occupied(entry) => {
                let other: &Manifest = entry.get();
                let message = format!("{} has the same ID `{}`", other.file, one.id);
                report.about(&one.file, message);
            }
        }
    }
    let mut complete = true;
    for one in waiting.values() {
        for (id, entry) in &one.uses {
            let problem = match waiting.get(id) {
                Some(_) if *id == one.id => "a mod cannot use itself".to_owned(),
                Some(other) if !entry.versions.matches(&other.version) => format!(
                    "version {} of `{id}` is installed, but it has to be {}",
                    other.version, entry.versions
                ),
                None if !entry.optional => format!("the mod `{id}` is not installed"),
                _ => continue,
            };
            entry.report(one, report, problem);
            complete = false;
        }
    }
    if !complete {
        return None;
    }

    let mut order: Vec<Manifest> = vec![];
    let mut done = BTreeSet::new();
    loop {
        let is_ready = |one: &Manifest| {
            let mut uses = one.uses.keys();
            uses.all(|id| done.contains(id) || !waiting.contains_key(id))
        };
        let Some(id) = waiting
            .values()
            .find(|one| is_ready(one))
            .map(|one| one.id.clone())
        else {
            break;
        };
        order.extend(waiting.remove(&id));
        done.insert(id);
    }
    if !waiting.is_empty() {
        report_circle(&waiting, report);
        return None;
    }
    Some(order)
}

/// Every one of these mods uses another one of them.
fn report_circle(waiting: &BTreeMap<String, Manifest>, report: &Report) {
    let next = |id: &str| -> &str {
        let mut uses = waiting[id].uses.keys();
        let next = uses.find(|id| waiting.contains_key(*id));
        next.expect("otherwise it would not wait")
    };
    let mut path: Vec<&str> = waiting.keys().take(1).map(String::as_str).collect();
    let start = loop {
        let id = next(path[path.len() - 1]);
        if let Some(start) = path.iter().position(|old| *old == id) {
            break start;
        }
        path.push(id);
    };
    let first = path[start];
    path.push(first);
    let circle: Vec<_> = path[start..].iter().map(|id| format!("`{id}`")).collect();
    let message = format!(
        "these mods use each other in a circle: {}",
        circle.join(", ")
    );
    let one = &waiting[first];
    one.uses[next(first)].report(one, report, message);
}

/// Why the mod at place `later` loads after the one at place `earlier`.
pub(crate) fn reason(mods: &[Mod], later: usize, earlier: usize) -> Reason {
    let place = |id: &str| mods.iter().position(|one| one.id == id);
    // The shortest way from one to the other.
    let mut from: BTreeMap<usize, usize> = BTreeMap::new();
    let mut open = VecDeque::from([later]);
    while let Some(at) = open.pop_front() {
        for next in mods[at].uses().filter_map(|id| place(id)) {
            if next != later && !from.contains_key(&next) {
                from.insert(next, at);
                open.push_back(next);
            }
        }
    }
    if from.contains_key(&earlier) {
        let mut between = vec![];
        let mut at = from[&earlier];
        while at != later {
            between.push(mods[at].id.clone());
            at = from[&at];
        }
        between.reverse();
        return Reason::Uses(between);
    }
    let mut uses = mods[later].uses();
    match uses.find(|id| place(id).is_some_and(|place| place > earlier)) {
        Some(id) => Reason::Waits(id.clone()),
        None => Reason::Id,
    }
}
