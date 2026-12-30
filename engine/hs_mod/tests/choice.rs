//! Which mods a world gets.

use std::collections::{BTreeMap, BTreeSet};

use hs_core::rng::{Rng, Seed};
use hs_mod::{Choice, Content, Source};

type Ids = BTreeSet<String>;

fn ids(ids: &str) -> Ids {
    ids.split_whitespace().map(str::to_owned).collect()
}

fn source(id: &str, needs: &str, optional: &str) -> Source {
    let list = |ids: &str| {
        let all = ids.split_whitespace().map(|id| format!("{id} = \"1\""));
        all.collect::<Vec<_>>().join(", ")
    };
    let manifest = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nneeds = {{ {} }}\noptional = {{ {} }}",
        list(needs),
        list(optional)
    );
    Source {
        folder: format!("mods/{id}"),
        files: BTreeMap::from([("mod.toml".to_owned(), manifest)]),
        ..Source::default()
    }
}

/// `tools` needs `copper`, which needs `base`, and `lamps` knows `copper`.
fn installed() -> Vec<Source> {
    vec![
        source("base", "", ""),
        source("copper", "base", ""),
        source("tools", "copper", ""),
        source("lamps", "base", "copper"),
    ]
}

fn choice(now: Option<&str>, add: &str, remove: &str) -> Choice {
    Choice {
        now: now.map(ids),
        add: ids(add),
        remove: ids(remove),
    }
}

/// The mods that a world gets, and what is left.
#[track_caller]
fn apply(now: Option<&str>, add: &str, remove: &str) -> [Ids; 2] {
    let chosen = choice(now, add, remove).apply(installed());
    let chosen = chosen.unwrap_or_else(|problems| panic!("{problems}"));
    let content = Content::resolve(chosen.sources).unwrap();
    let used = content.mods().iter().map(|one| one.id.clone()).collect();
    [used, chosen.unused]
}

#[track_caller]
fn refused(now: Option<&str>, add: &str, remove: &str) -> Vec<String> {
    let problems = choice(now, add, remove).apply(installed()).unwrap_err();
    problems.list.iter().map(ToString::to_string).collect()
}

#[test]
fn a_new_world_gets_everything_that_is_not_left_out() {
    let all = ids("base copper lamps tools");
    assert_eq!(apply(None, "", ""), [all.clone(), ids("")]);
    assert_eq!(apply(None, "tools", ""), [all, ids("")]);
    let without = [ids("base lamps"), ids("copper tools")];
    assert_eq!(apply(None, "", "tools copper"), without);
}

#[test]
fn a_world_keeps_its_mods_until_somebody_changes_them() {
    let small = [ids("base lamps"), ids("copper tools")];
    assert_eq!(apply(Some("base lamps"), "", ""), small);
    // The same again changes nothing.
    assert_eq!(apply(Some("base lamps"), "lamps", "copper"), small);
    let all = [ids("base copper lamps tools"), ids("")];
    assert_eq!(apply(Some("base lamps"), "tools", ""), all);
    assert_eq!(
        apply(Some("base copper lamps tools"), "", "tools copper"),
        small
    );
    // Also if it is not installed any more.
    assert_eq!(apply(Some("base lamps gone"), "", "gone"), small);
    // Since the last time, it needs something new.
    let new = [ids("base copper"), ids("lamps tools")];
    assert_eq!(apply(Some("copper"), "", ""), new);
}

#[test]
fn whatever_does_not_work_is_explained() {
    let about = |message: &str| vec![format!("the mods of this world: {message}")];
    assert_eq!(
        refused(Some("base gone"), "", ""),
        about("`gone` is one of them, but not installed")
    );
    assert_eq!(
        refused(Some("base"), "gone", ""),
        about("`gone` is not installed, so it cannot be added")
    );
    assert_eq!(
        refused(Some("base"), "", "bose"),
        about("there is no `bose` that could be removed")
    );
    let needed = about("`tools` needs `copper`, so it has to stay");
    assert_eq!(refused(None, "", "copper"), needed);
    assert_eq!(refused(Some("base copper tools"), "", "copper"), needed);
    assert_eq!(refused(Some("base"), "tools", "copper"), needed);
    assert_eq!(
        refused(Some("base"), "lamps", "lamps"),
        about("`lamps` cannot be added and removed at once")
    );
    let broken = Source {
        folder: "mods/broken".into(),
        ..Source::default()
    };
    let problems = choice(None, "", "").apply(vec![broken]).unwrap_err();
    assert_eq!(
        problems.to_string(),
        "mods/broken/mod.toml: the file is missing"
    );
}

/// If it works, nothing that a mod needs is missing, nobody gets more than that, and nothing that
/// is installed gets lost.
#[test]
fn nothing_is_missing_and_nothing_is_there_without_a_reason() {
    let mut rng = Rng::new(Seed(4));
    let names = ["a", "b", "c", "d", "e", "f"];
    let (mut good, mut bad) = (0, 0);
    for _ in 0..3000 {
        let mut some = |share: u32| -> Ids {
            let some = names.iter().filter(|_| rng.below(6) < share);
            some.map(|name| name.to_string()).collect()
        };
        let here = some(5);
        // Only on those before, so that there are no circles.
        let needs: BTreeMap<_, Ids> = (here.iter())
            .map(|id| {
                (
                    id.clone(),
                    some(2).into_iter().filter(|other| other < id).collect(),
                )
            })
            .collect();
        let choice = Choice {
            now: (!some(3).is_empty()).then(|| some(3)),
            add: some(1),
            remove: some(1),
        };
        let sources = needs.iter().map(|(id, needs)| {
            let needs: Vec<_> = needs.iter().cloned().collect();
            source(id, &needs.join(" "), "")
        });
        let result = choice.apply(sources.collect());

        // Adds what is needed until nothing is missing.
        let mut wanted = choice.now.clone().unwrap_or(here.clone());
        wanted.extend(choice.add.clone());
        wanted.retain(|id| !choice.remove.contains(id));
        for _ in 0..names.len() {
            let more = wanted.iter().filter_map(|id| needs.get(id)).flatten();
            let more: Vec<_> = more.filter(|id| here.contains(*id)).cloned().collect();
            wanted.extend(more);
        }
        let needed = wanted.iter().filter_map(|id| needs.get(id)).flatten();
        let is_lost = { needed }.any(|id| choice.remove.contains(id));
        let known: Ids = here
            .union(choice.now.as_ref().unwrap_or(&here))
            .cloned()
            .collect();
        let works = wanted.is_subset(&here)
            && !is_lost
            && choice.add.is_disjoint(&choice.remove)
            && choice.remove.is_subset(&known);
        assert_eq!(result.is_ok(), works, "{here:?} {needs:?} {choice:?}");
        let Ok(chosen) = result else {
            bad += 1;
            continue;
        };
        good += 1;
        let used = chosen
            .sources
            .iter()
            .map(|one| one.folder.replace("mods/", ""));
        assert_eq!(used.collect::<Ids>(), wanted);
        assert_eq!(chosen.unused, here.difference(&wanted).cloned().collect());
    }
    assert!(good > 300 && bad > 300, "{good} {bad}");
}
