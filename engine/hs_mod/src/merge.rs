//! Materials that are the same as another one, because a mod said so.

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use hs_core::id::Name;

use crate::{
    content::{Origin, Setting},
    fields::Node,
    resolve::{Material, Settings},
};

/// What the mod at a place says about a material that is to disappear, or that has another name
/// now.
pub(crate) struct Merge<'t> {
    pub by: usize,
    /// It can be merged into yet another one.
    pub into: Name,
    pub node: Node<'t>,
}

/// Which material a merged one is in the end, and who said that it is merged.
pub(crate) type Merged = BTreeMap<Name, (Name, Origin)>;

/// Follows all merges to their end. One that leads back to itself is reported. `what` says in words
/// what happens to such a material.
pub(crate) fn follow(merges: BTreeMap<Name, Merge<'_>>, what: &str) -> Merged {
    let mut ends: BTreeMap<&Name, &Name> = BTreeMap::new();
    for start in merges.keys() {
        let mut path = BTreeSet::new();
        let mut at = start;
        let end = loop {
            if let Some(end) = ends.get(at) {
                break *end;
            }
            let Some(merge) = merges.get(at) else {
                break at;
            };
            if !path.insert(at) {
                let into = &merge.into;
                (merge.node).report(format!("this is {what} `{into}`, which leads back to it"));
                break at;
            }
            at = &merge.into;
        };
        ends.extend(path.into_iter().map(|name| (name, end)));
    }
    let merged = merges.iter().map(|(name, merge)| {
        let end = (ends[name].clone(), merge.node.origin(merge.by));
        (name.clone(), end)
    });
    merged.collect()
}

/// Moves everything that was said about merged materials to the ones that remain, where it only
/// counts if nobody said anything about those. `place` says where the mod with an ID is among all.
pub(crate) fn apply(
    merged: Merged,
    materials: &mut BTreeMap<Name, Option<Material>>,
    place: impl Fn(&str) -> usize,
) {
    let mut merged: Vec<_> = merged.into_iter().collect();
    // What comes last counts most.
    merged.sort_by_cached_key(|(name, _)| (place(name.namespace()), name.clone()));
    let mut into: BTreeMap<Name, Material> = BTreeMap::new();
    for (name, (end, origin)) in merged {
        let old = materials.remove(&name).flatten();
        let to = into.entry(end).or_default();
        for (field, settings) in old.map(|old| old.settings).unwrap_or_default() {
            let settings = settings.into_iter().map(|setting| Setting {
                about: Some(name.clone()),
                ..setting
            });
            to.settings.entry(field).or_default().extend(settings);
        }
        to.merged.push((name, origin));
    }
    for (name, mut to) in into {
        // Otherwise it is broken or merged into itself, which somebody already knows.
        if let Some(Some(material)) = materials.get_mut(&name) {
            for (field, own) in mem::take::<Settings>(&mut material.settings) {
                to.settings.entry(field).or_default().extend(own);
            }
            *material = to;
        }
    }
}
