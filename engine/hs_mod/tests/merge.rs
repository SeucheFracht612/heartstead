//! Materials that are the same as another one, compared with a program that replaces names in a
//! list until nothing changes any more.

use hs_core::rng::{Rng, Seed};
use hs_mod::{Content, Setting, Source, Value};
use hs_world::material::MaterialId;

fn source(id: &str, manifest: &str, data: &str) -> Source {
    let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{manifest}");
    let files = [("mod.toml", manifest), ("data/x.toml", data.to_owned())];
    Source {
        folder: format!("mods/{id}"),
        files: files.map(|(path, text)| (path.to_owned(), text)).into(),
        ..Source::default()
    }
}

/// A mod that says something about the field of a material.
#[derive(Debug, Clone)]
struct Said {
    /// Which material it meant, and which one that is in the end.
    about: String,
    now: String,
    field: &'static str,
    value: String,
}

/// The first one is called `m0`. The others load in an order that is not the one of their names.
fn mod_id(place: usize) -> String {
    match place {
        0 => "m0".to_owned(),
        place => format!("m{}", 10 - place),
    }
}

/// Mods that all know each other, so that they load in this order.
struct World {
    sources: Vec<Source>,
    said: Vec<Said>,
    /// The name that disappears, and what it is merged into, in the order in which mods load.
    merges: Vec<(String, String)>,
}

impl World {
    fn random(rng: &mut Rng) -> Self {
        let count = 1 + rng.below(5) as usize;
        let (mut names, mut said, mut merges) = (vec![], vec![], vec![]);
        let mut sources = vec![];
        for n in 0..count {
            let mut data = String::new();
            if n == 0 {
                data += "[property.material]\nw = { type = \"integer\" }\nm = { type = \"material\", default = \"m0:a0\" }\n";
            }
            let own: Vec<_> = (0..1 + rng.below(4))
                .map(|a| format!("{}:a{a}", mod_id(n)))
                .collect();
            names.extend(own.clone());
            for name in &names {
                match own.contains(name) {
                    true => data += &format!("[material.{}]\n", name.split_once(':').unwrap().1),
                    false if rng.below(3) == 0 => data += &format!("[patch.material.\"{name}\"]\n"),
                    false => continue,
                }
                let mut say = |field, value: String| {
                    data += &format!("\"{field}\" = {value}\n");
                    said.push(Said {
                        about: name.clone(),
                        now: name.clone(),
                        field,
                        value,
                    });
                };
                if own.contains(name) {
                    say("color", format!("\"#{:06x}\"", rng.below(1 << 24)));
                }
                if rng.below(3) == 0 {
                    say("m0:w", rng.below(1000).to_string());
                }
                if rng.below(3) == 0 {
                    let other = &names[rng.below(names.len() as u32) as usize];
                    say("m0:m", format!("\"{other}\""));
                }
            }
            if rng.below(2) == 0 {
                data += "[merge.material]\n";
                for name in &names {
                    let into = &names[rng.below(names.len() as u32) as usize];
                    if rng.below(4) == 0 && into != name {
                        data += &format!("\"{name}\" = \"{into}\"\n");
                        merges.retain(|(old, _)| old != name);
                        merges.push((name.clone(), into.clone()));
                    }
                }
            }
            let needs = (0..n).map(|m| format!("{} = \"1\"\n", mod_id(m)));
            let needs = format!("[needs]\n{}", needs.collect::<String>());
            sources.push(source(&mod_id(n), &needs, &data));
        }
        Self {
            sources,
            said,
            merges,
        }
    }

    /// Replaces names until nothing changes. `false` if that never ends.
    fn replace(&mut self) -> bool {
        for _ in 0..=self.merges.len() {
            let mut changed = false;
            for one in &mut self.said {
                for (name, into) in &self.merges {
                    if one.now == *name {
                        one.now = into.clone();
                        changed = true;
                    }
                    if one.field == "m0:m" && one.value == format!("\"{name}\"") {
                        one.value = format!("\"{into}\"");
                        changed = true;
                    }
                }
            }
            if !changed {
                return true;
            }
        }
        false
    }
}

#[test]
fn merged_materials_are_what_a_simple_program_expects() {
    let mut rng = Rng::new(Seed(1));
    let (mut circles, mut filled, mut beaten, mut chains) = (0, 0, 0, 0);
    for _ in 0..3000 {
        let mut world = World::random(&mut rng);
        let content = Content::resolve(world.sources.clone());
        if !world.replace() {
            let problems = content.expect_err("there is a circle").to_string();
            assert!(problems.contains("leads back"), "{problems}");
            circles += 1;
            continue;
        }
        let content = content.unwrap_or_else(|problems| panic!("{problems}"));
        let mut left: Vec<_> = world.said.iter().map(|one| one.now.as_str()).collect();
        left.sort_unstable();
        left.dedup();
        assert_eq!(content.material_count(), left.len() + 1);

        for one in &world.said {
            // Both names are the same material now.
            let id = content.find(&one.now).unwrap();
            assert_eq!(content.name(id).as_str(), one.now);
            assert_eq!(content.find(&one.about), Some(id));
            let merged = content.merged(id);
            let place = merged
                .iter()
                .find(|(name, _)| name.as_str() == one.about)
                .map(|(_, origin)| origin.by);
            // Whoever loads last has decided about it.
            let decided = world.sources.iter().rposition(|source| {
                source.files["data/x.toml"].contains(&format!("\n\"{}\" = \"m", one.about))
            });
            assert_eq!(place, decided.filter(|_| one.about != one.now), "{one:?}");

            // The lowest rank first: other names by mod and name, then the name that remains. The
            // sort keeps what is said about the same name in the order in which mods load.
            let mut all: Vec<_> = world.said.iter().collect();
            all.retain(|other| other.now == one.now && other.field == one.field);
            let place =
                |name: &str| (0..5).position(|n| name.starts_with(&format!("{}:", mod_id(n))));
            all.sort_by_key(|other| {
                let about = &other.about;
                (*about == other.now, place(about), about)
            });
            let fields: Vec<_> = content.fields(id).collect();
            let field = fields.iter().find(|field| field.name == one.field);
            let settings = field.unwrap().settings;
            let shown = |setting: &Setting| {
                let about = setting.about.as_ref().map(ToString::to_string);
                (about, setting.value.to_string())
            };
            let expected = all.iter().map(|other| {
                let about = (other.about != other.now).then(|| other.about.clone());
                (about, other.value.clone())
            });
            let found: Vec<_> = settings.iter().map(shown).collect();
            assert_eq!(found, expected.collect::<Vec<_>>());
            let last = all[all.len() - 1];
            filled += (last.about != last.now) as usize;
            beaten += (all[0].about != last.about) as usize;
        }
        for (name, into) in &world.merges {
            chains += (content.find(name).map(|id| content.name(id).as_str()) != Some(into)) as u32;
        }
        // Defaults mean the remaining one, too.
        let default = content.value(MaterialId::AIR, "m0:m");
        let expected = content.name(content.find("m0:a0").unwrap()).clone();
        assert_eq!(default, Some(&Value::Material(expected)));
    }
    let seen = [circles, filled, beaten, chains as usize];
    assert!(seen.iter().all(|count| *count > 100), "{seen:?}");
}

#[test]
fn merging_does_nothing_without_the_optional_mod() {
    let copper = "[material]\ncopper.color = \"#ff8040\"";
    let pack = source(
        "pack",
        "[optional]\nbase = \"1\"\ntools = \"1\"",
        "[merge.material]\n\"tools:copper\" = \"base:copper\"",
    );
    let count = |others: &[&str]| {
        let mut sources = vec![pack.clone()];
        sources.extend(others.iter().map(|id| source(id, "", copper)));
        Content::resolve(sources).unwrap().material_count() - 1
    };
    assert_eq!(count(&[]), 0);
    assert_eq!(count(&["base"]), 1);
    assert_eq!(count(&["tools"]), 1);
    assert_eq!(count(&["base", "tools"]), 1);
}

#[test]
fn the_same_name_in_several_mods_is_suspicious() {
    let one = |path: &str| format!("[material.\"{path}\"]\ncolor = \"#ff8040\"\n");
    let base = source("m", "", &(one("copper") + &one("ore/tin") + &one("only")));
    let later = source("a", "[needs]\nm = \"1\"", &(one("copper") + &one("tin")));
    let last = source("z", "", &(one("ore/tin") + &one("copper") + &one("tin")));
    let found = |merge: &str| -> Vec<String> {
        let uses = "[needs]\na = \"1\"\nm = \"1\"\nz = \"1\"";
        let pack = source("pack", uses, &format!("[merge.material]\n{merge}"));
        let sources = vec![pack, last.clone(), later.clone(), base.clone()];
        let content = Content::resolve(sources).unwrap();
        let pairs = content.duplicates().into_iter();
        pairs
            .map(|(name, into)| format!("{name} = {into}"))
            .collect()
    };
    // The mod that loads first keeps its material, because others are built on it.
    let all = [
        "a:copper = m:copper",
        "z:copper = m:copper",
        "z:ore/tin = m:ore/tin",
        "z:tin = a:tin",
    ];
    assert_eq!(found(""), all);
    assert_eq!(found("\"a:copper\" = \"m:copper\""), all[1..]);
    // Following the advice always helps.
    let mut lines = String::new();
    for line in all {
        let (name, into) = line.split_once(" = ").unwrap();
        lines += &format!("\"{name}\" = \"{into}\"\n");
    }
    assert_eq!(found(&lines), [""; 0]);
}
