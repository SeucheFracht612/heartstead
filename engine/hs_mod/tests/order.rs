//! In which order mods load, compared with a program that tries all orders.

use std::collections::BTreeSet;

use hs_core::rng::{Rng, Seed};
use hs_mod::{Content, Reason, Source};

/// A mod without any content.
fn source(folder: &str, manifest: &str) -> Source {
    Source {
        folder: folder.to_owned(),
        files: [("mod.toml".to_owned(), manifest.to_owned())].into(),
        ..Source::default()
    }
}

fn ids(content: &Content) -> Vec<&str> {
    content.mods().iter().map(|one| one.id.as_str()).collect()
}

#[derive(Debug, Clone)]
struct Simple {
    id: String,
    version: u32,
    /// The other mod, the version that it has to have, and whether it is optional.
    uses: Vec<(String, u32, bool)>,
}

impl Simple {
    fn source(&self) -> Source {
        let list = |optional: bool| -> String {
            let uses = self.uses.iter().filter(|(_, _, is)| *is == optional);
            uses.map(|(id, version, _)| format!("{id} = \"={version}\"\n"))
                .collect()
        };
        let text = format!(
            "id = \"{0}\"\nname = \"{0}\"\nversion = \"{1}.0.0\"\n[needs]\n{2}[optional]\n{3}",
            self.id,
            self.version,
            list(false),
            list(true)
        );
        source(&format!("mods/{}", self.id), &text)
    }
}

/// All orders of some numbers, the lowest first.
fn orders(rest: &[usize]) -> Vec<Vec<usize>> {
    if rest.is_empty() {
        return vec![vec![]];
    }
    let mut all = vec![];
    for first in rest {
        let others: Vec<_> = rest.iter().copied().filter(|n| n != first).collect();
        for mut order in orders(&others) {
            order.insert(0, *first);
            all.push(order);
        }
    }
    all
}

fn check_reasons(content: &Content, mods: &[Simple]) {
    let order = ids(content);
    let uses = |id: &str| -> BTreeSet<&str> {
        let one = mods.iter().find(|one| one.id == id).unwrap();
        one.uses.iter().map(|(id, ..)| id.as_str()).collect()
    };
    // Through how many others at least one mod uses another one, if it does.
    let between = |from: usize, to: usize| {
        let mut found = uses(order[from]);
        for count in 0..order.len() {
            if found.contains(order[to]) {
                return Some(count);
            }
            let more: Vec<_> = found.iter().filter(|id| order.contains(id)).collect();
            let more: Vec<_> = more.into_iter().flat_map(|id| uses(id)).collect();
            found.extend(more);
        }
        None
    };
    for later in 0..order.len() {
        for earlier in 0..later {
            let reason = content.reason(later, earlier);
            match &reason {
                Reason::Uses(others) => {
                    assert_eq!(between(later, earlier), Some(others.len()));
                    let mut way = vec![order[later]];
                    way.extend(others.iter().map(String::as_str));
                    way.push(order[earlier]);
                    assert!(way.windows(2).all(|two| uses(two[0]).contains(two[1])));
                }
                Reason::Waits(other) => {
                    let place = order.iter().position(|id| id == other).unwrap();
                    assert!(between(later, earlier).is_none() && place > earlier);
                    assert!(uses(order[later]).contains(other.as_str()));
                }
                Reason::Id => {
                    assert!(between(later, earlier).is_none());
                    assert!(order[later] > order[earlier], "{reason:?} is not true");
                }
            }
        }
    }
}

#[test]
fn every_mod_comes_after_those_that_it_uses() {
    let mut rng = Rng::new(Seed(1));
    let (mut good, mut bad) = (0, 0);
    for _ in 0..3000 {
        let count = 1 + rng.below(6) as usize;
        let mut mods: Vec<_> = (0..count)
            .map(|n| Simple {
                id: format!("m{n}"),
                version: 1 + rng.below(8) / 7,
                uses: vec![],
            })
            .collect();
        for one in &mut mods {
            // Sometimes the last one, which is not there.
            for other in 0..=count {
                if rng.below(5) == 0 && one.id != format!("m{other}") {
                    let use_ = (format!("m{other}"), 1, rng.below(2) == 0);
                    one.uses.push(use_);
                }
            }
        }
        let place = |id: &str| mods.iter().position(|one| one.id == id);
        let is_there = mods
            .iter()
            .flat_map(|one| &one.uses)
            .all(|(id, version, optional)| {
                place(id).map_or(*optional, |place| mods[place].version == *version)
            });
        let fits = |order: &Vec<usize>| {
            order.iter().enumerate().all(|(at, one)| {
                let mut uses = mods[*one].uses.iter().filter_map(|(id, ..)| place(id));
                uses.all(|other| order[..at].contains(&other))
            })
        };
        let all: Vec<_> = (0..count).collect();
        let expected = orders(&all).into_iter().find(fits).filter(|_| is_there);

        let mut sources: Vec<_> = mods.iter().map(Simple::source).collect();
        let found = Content::resolve(sources.clone());
        sources.reverse();
        assert_eq!(found, Content::resolve(sources), "the order matters");
        match (found, expected) {
            (Ok(content), Some(expected)) => {
                let expected: Vec<_> = expected.iter().map(|n| format!("m{n}")).collect();
                assert_eq!(ids(&content), expected);
                check_reasons(&content, &mods);
                good += 1;
            }
            (Err(_), None) => bad += 1,
            (found, expected) => panic!("{mods:?}: {found:?} instead of {expected:?}"),
        }
    }
    assert!(good > 1000 && bad > 1000, "{good}, {bad}");
}

#[test]
fn a_reason_names_the_shortest_way() {
    let one = |id: &str, uses: &str| {
        let text = format!("id = \"{id}\"\nname = \"x\"\nversion = \"1.0.0\"\n[needs]\n{uses}");
        source(&format!("mods/{id}"), &text)
    };
    let sources = vec![
        one("a", "z = \"1\""),
        one("b", ""),
        one("c", "b = \"1\""),
        one("d", "c = \"1\""),
        one("e", "a = \"1\"\nd = \"1\"\nc = \"1\""),
        one("z", ""),
    ];
    let content = Content::resolve(sources).unwrap();
    assert_eq!(ids(&content), ["b", "c", "d", "z", "a", "e"]);
    let reason = |later, earlier| {
        let place = |id| ids(&content).iter().position(|other| *other == id).unwrap();
        content.reason(place(later), place(earlier))
    };
    assert_eq!(reason("c", "b"), Reason::Uses(vec![]));
    assert_eq!(reason("e", "b"), Reason::Uses(vec!["c".into()]));
    assert_eq!(reason("e", "z"), Reason::Uses(vec!["a".into()]));
    // By its ID alone, it would come first.
    assert_eq!(reason("a", "b"), Reason::Waits("z".into()));
    assert_eq!(reason("z", "b"), Reason::Id);
}

/// Resolves mods that consist of a manifest, in folders called `mods/0`, `mods/1`, and so on, and
/// returns what is wrong with them.
fn problems(manifests: &[&str]) -> Vec<String> {
    let sources = manifests.iter().enumerate();
    let sources = sources.map(|(n, text)| source(&format!("mods/{n}"), text));
    let problems = Content::resolve(sources.collect()).unwrap_err();
    problems.list.iter().map(ToString::to_string).collect()
}

const A: &str = "id = \"a\"\nname = \"A\"\nversion = \"1.2.0\"\n";
const B: &str = "id = \"b\"\nname = \"B\"\nversion = \"1.2.0\"\n";

#[test]
fn a_broken_manifest_is_explained() {
    let with = |text: &str| format!("{A}{text}");
    for (manifest, expected) in [
        (
            String::new(),
            &[
                "mods/0/mod.toml:1: `id` is missing",
                "mods/0/mod.toml:1: `name` is missing",
                "mods/0/mod.toml:1: `version` is missing",
            ][..],
        ),
        (
            "id = \"Aa\"\nname = \"\"\nversion = \"1\"".into(),
            &[
                "mods/0/mod.toml:1: id: expected an ID of 1 to 32 characters from a-z, 0-9, and _, found \"Aa\"",
                "mods/0/mod.toml:2: name: expected 1 to 64 characters, found \"\"",
                "mods/0/mod.toml:3: version: expected a version like \"1.2.0\", found \"1\"",
            ],
        ),
        (
            "id = \"engine\"\nname = \"x\"\nversion = \"1.0.0\"".into(),
            &["mods/0/mod.toml:1: id: this ID is reserved"],
        ),
        (
            "id = 7\nname = [1]\nversion = 1.5".into(),
            &[
                "mods/0/mod.toml:1: id: expected an ID of 1 to 32 characters from a-z, 0-9, and _, found 7",
                "mods/0/mod.toml:2: name: expected 1 to 64 characters, found a list",
                "mods/0/mod.toml:3: version: expected a version like \"1.2.0\", found 1.5",
            ],
        ),
        (
            with("author = \"me\""),
            &[
                "mods/0/mod.toml:4: author: there is no such field here, only `id`, `name`, `needs`, `optional`, `version`",
            ],
        ),
        (
            with("needs = \"b\""),
            &["mods/0/mod.toml:4: needs: expected a table, found \"b\""],
        ),
        (
            with("[needs]\nb = \"new\""),
            &[
                "mods/0/mod.toml:5: needs.b: expected a range of versions like \"1.2\" or \">=1.2, <1.5\", found \"new\"",
            ],
        ),
        (
            with("[needs]\n\nb = \"1\""),
            &["mods/0/mod.toml:6: needs.b: the mod `b` is not installed"],
        ),
        (
            with("[needs]\na = \"1\""),
            &["mods/0/mod.toml:5: needs.a: a mod cannot use itself"],
        ),
        (
            with("[needs]\nb = \"1\"\n[optional]\nb = \"1\""),
            &["mods/0/mod.toml:7: optional.b: a mod is either needed or optional, not both"],
        ),
        (with("id = \"b\""), &["mods/0/mod.toml:4: duplicate key"]),
        (
            format!(
                "id = \"\"\nname = \"{}\"\nversion = \"1.0.0\"",
                "ä".repeat(65)
            ),
            &[
                "mods/0/mod.toml:1: id: expected an ID of 1 to 32 characters from a-z, 0-9, and _, found \"\"",
                &format!(
                    "mods/0/mod.toml:2: name: expected 1 to 64 characters, found \"{}...\"",
                    "ä".repeat(40)
                ),
            ],
        ),
        (
            format!(
                "id = \"{}\"\nname = \"x\"\nversion = \"1.0.0\"",
                "a".repeat(33)
            ),
            &[
                "mods/0/mod.toml:1: id: expected an ID of 1 to 32 characters from a-z, 0-9, and _, found \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"",
            ],
        ),
    ] {
        assert_eq!(problems(&[&manifest]), expected, "{manifest}");
    }
    let (id, name) = ("a".repeat(32), "ä".repeat(64));
    let longest = format!("id = \"{id}\"\nname = \"{name}\"\nversion = \"1.0.0\"");
    let content = Content::resolve(vec![source("x", &longest)]).unwrap();
    assert_eq!(
        (&content.mods()[0].id, &content.mods()[0].name),
        (&id, &name)
    );
}

#[test]
fn mods_that_do_not_fit_together_are_explained() {
    let b = |text: &str| format!("{B}{text}");
    let c = "id = \"c\"\nname = \"C\"\nversion = \"3.0.0\"\n[needs]\na = \"1\"";
    let same = ["mods/1/mod.toml: mods/0/mod.toml has the same ID `a`"];
    assert_eq!(problems(&[A, A]), same);
    // In whatever order they are found.
    let sources = vec![source("mods/1", A), source("mods/0", A)];
    assert_eq!(Content::resolve(sources).unwrap_err().to_string(), same[0]);
    for list in ["needs", "optional"] {
        assert_eq!(
            problems(&[A, &b(&format!("[{list}]\na = \"1.3\""))]),
            [format!(
                "mods/1/mod.toml:5: {list}.a: version 1.2.0 of `a` is installed, but it has to be ^1.3"
            )]
        );
    }
    assert_eq!(
        problems(&[
            &format!("{A}[needs]\nb = \"1\""),
            &b("[optional]\na = \"1\""),
            c
        ]),
        ["mods/0/mod.toml:5: needs.b: these mods use each other in a circle: `a`, `b`, `a`"]
    );
    // Whoever only leads into the circle is not blamed.
    assert_eq!(
        problems(&[
            &format!("{A}[needs]\nb = \"1\""),
            &b("[needs]\nc = \"3\""),
            &c.replace("a = \"1\"", "b = \"1\""),
        ]),
        ["mods/1/mod.toml:5: needs.c: these mods use each other in a circle: `b`, `c`, `b`"]
    );
    // An optional mod that is missing is fine.
    let sources = vec![source("x", &format!("{A}[optional]\nb = \"1\""))];
    assert_eq!(ids(&Content::resolve(sources).unwrap()), ["a"]);
}

#[test]
fn endless_problems_are_only_counted() {
    let mut text = A.to_owned();
    (0..150).for_each(|n| text += &format!("x{n} = 1\n"));
    let problems = Content::resolve(vec![source("mods/a", &text)]).unwrap_err();
    assert_eq!((problems.list.len(), problems.more), (100, 50));
    let text = problems.to_string();
    assert_eq!(text.lines().count(), 101);
    assert!(text.ends_with("\nand 50 more"));
}
