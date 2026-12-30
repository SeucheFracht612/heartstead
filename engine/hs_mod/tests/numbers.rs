//! Numbers of materials and fields, which stay the same whatever happens to the mods of a world.

use std::collections::{BTreeMap, BTreeSet};

use hs_core::rng::{Rng, Seed};
use hs_mod::{Content, FieldId, Numbers, Owner, Source, Value};
use hs_world::material::MaterialId;

fn source(id: &str, manifest: &str, data: &str) -> Source {
    let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{manifest}");
    let files = [("mod.toml", manifest.as_str()), ("data/x.toml", data)];
    Source {
        folder: format!("mods/{id}"),
        files: files.map(|(path, text)| (path.into(), text.into())).into(),
        ..Source::default()
    }
}

fn content(data: &str) -> Content {
    Content::resolve(vec![source("m", "", data)]).unwrap()
}

/// Materials with these names, and more data after that.
fn plain(names: &[&str], more: &str) -> Content {
    let one = |name: &&str| format!("[material.{name}]\ncolor = \"#000000\"\n");
    content(&(names.iter().map(one).collect::<String>() + more))
}

fn numbers(content: &Content) -> impl Iterator<Item = MaterialId> {
    (0..content.material_count()).map(|number| MaterialId(number as u16))
}

/// The names of all materials without air, by number.
fn names(content: &Content) -> Vec<&str> {
    let names = numbers(content).map(|number| content.name(number).as_str());
    names.skip(1).collect()
}

/// Mods with random materials, and what they say about them.
#[derive(Default)]
struct Mods {
    /// With whether it is solid.
    materials: BTreeMap<String, bool>,
    /// What else something is called now.
    renamed: BTreeMap<String, String>,
    merged: BTreeMap<String, String>,
}

impl Mods {
    fn new(rng: &mut Rng) -> Self {
        let mut mods = Self::default();
        for id in ["a", "b"] {
            if rng.below(4) == 0 {
                continue;
            }
            let mut later: Vec<String> = vec![];
            // From the last one, so that others can only become one of those after them.
            for number in (0..6).rev() {
                let name = format!("{id}:m{number}");
                let any = |rng: &mut Rng, names: &[String]| {
                    names[rng.below(names.len() as u32) as usize].clone()
                };
                if rng.below(3) > 0 {
                    mods.materials.insert(name.clone(), rng.below(2) == 0);
                } else if !later.is_empty() && rng.below(2) == 0 {
                    mods.renamed.insert(name.clone(), any(rng, &later));
                } else {
                    continue;
                }
                later.push(name);
            }
        }
        let all: Vec<_> = mods.materials.keys().cloned().collect();
        for (place, name) in all.iter().enumerate() {
            let later = &all[place + 1..];
            if !later.is_empty() && rng.below(6) == 0 {
                let into = later[rng.below(later.len() as u32) as usize].clone();
                mods.merged.insert(name.clone(), into);
            }
        }
        mods
    }

    fn content(&self) -> Content {
        let mut data: BTreeMap<&str, String> = BTreeMap::new();
        for (name, solid) in &self.materials {
            let (id, path) = name.split_once(':').unwrap();
            let line = format!("[material.{path}]\ncolor = \"#102030\"\nsolid = {solid}\n");
            data.entry(id).or_default().push_str(&line);
        }
        for (name, into) in &self.renamed {
            let (id, path) = name.split_once(':').unwrap();
            let (_, into) = into.split_once(':').unwrap();
            let line = format!("[renamed]\nmaterial.{path} = \"{into}\"\n");
            // The table can only begin once.
            let all = data.entry(id).or_default();
            let start = all.contains("[renamed]").then(|| "[renamed]\n".len());
            all.push_str(&line[start.unwrap_or(0)..]);
        }
        let merges = self.merged.iter();
        let merges = merges.map(|(name, into)| format!("\"{name}\" = \"{into}\"\n"));
        let merges = format!("[merge.material]\n{}", merges.collect::<String>());
        let mut sources: Vec<_> = data.iter().map(|(id, data)| source(id, "", data)).collect();
        sources.push(source("c", "optional = { a = \"1\", b = \"1\" }", &merges));
        Content::resolve(sources).unwrap()
    }

    /// What a material is today, only by its name.
    fn now(&self, name: &str) -> String {
        let mut name = name.to_owned();
        while let Some(next) = self.renamed.get(&name).or(self.merged.get(&name)) {
            name = next.clone();
        }
        name
    }
}

#[test]
fn every_place_keeps_its_material_whatever_happens_to_the_mods() {
    let mut rng = Rng::new(Seed(11));
    let (mut missing, mut replaced, mut back) = (0, 0, 0);
    for _ in 0..200 {
        let mut known = Numbers::default();
        // A world: what is saved, and what it is according to the names.
        let mut places: Vec<(MaterialId, String)> = vec![];
        let mut was_solid: BTreeMap<String, bool> = BTreeMap::new();
        let mut was_missing: BTreeSet<String> = BTreeSet::new();
        for _ in 0..8 {
            let mods = Mods::new(&mut rng);
            let content = mods.content().continuing(&known).unwrap();
            let before = known.materials.iter().map(|one| one.name.as_str());
            let before: Vec<_> = before.collect();
            assert_eq!(content.name(MaterialId::AIR).as_str(), "engine:air");
            assert!(before.is_empty() || names(&content).starts_with(&before[1..]));
            // Those that are another one now have nothing to say.
            let own = mods.materials.iter();
            let own = own.filter(|(name, _)| mods.now(name) == **name);
            was_solid.extend(own.map(|(name, solid)| (name.clone(), *solid)));

            for (number, name) in &mut places {
                let found = content.replaced().get(number).copied();
                let found = found.unwrap_or(*number);
                let now = mods.now(name);
                assert_eq!(content.name(found).as_str(), now);
                // Values can still contain the old name.
                assert_eq!(content.number(&name.parse().unwrap()), Some(found));
                let is_there = mods.materials.contains_key(&now);
                assert_eq!(content.is_missing(found), !is_there);
                assert_eq!(content.materials().is_solid(found), was_solid[&now]);
                let color = if is_there {
                    [16, 32, 48]
                } else {
                    Content::MISSING
                };
                assert_eq!(content.color(found), Some(color));
                let by_name = is_there.then_some(found);
                assert_eq!(content.find(&now), by_name);
                missing += u32::from(!is_there);
                replaced += u32::from(found != *number);
                match is_there {
                    true => back += u32::from(was_missing.remove(&now)),
                    false => _ = was_missing.insert(now.clone()),
                }
                // Sometimes, the place is saved again.
                if rng.below(3) == 0 {
                    (*number, *name) = (found, now);
                }
            }
            for name in mods
                .materials
                .keys()
                .filter(|name| mods.now(name) == **name)
            {
                let number = content.find(name).unwrap();
                assert!(!content.is_missing(number));
                places.push((number, name.clone()));
            }
            known = content.numbers();
        }
    }
    assert!(missing > 1000 && replaced > 1000 && back > 1000);
}

#[test]
fn others_only_see_that_nobody_says_anything_about_a_missing_material() {
    let old = plain(&["a", "b", "c"], "").numbers();
    let property = "[property.material]\nhard = { type = \"integer\", default = 3 }\n\
                    near = { type = \"bool\" }\n";
    let new = plain(&["b"], property).continuing(&old).unwrap();
    assert_eq!(names(&new), ["m:a", "m:b", "m:c"]);
    let a = MaterialId(1);
    assert_eq!(new.value(a, "m:hard"), Some(&Value::Integer(3)));
    assert_eq!(new.value(a, "m:near"), None);
    assert!(new.merged(a).is_empty());
    assert!(new.duplicates().is_empty());
}

#[test]
fn nobody_can_merge_what_is_missing() {
    let one = |id| source(id, "", "[material.copper]\ncolor = \"#000000\"\n");
    let both = Content::resolve(vec![one("a"), one("b")]).unwrap();
    let pairs = |content: &Content| {
        let pairs = content.duplicates().into_iter();
        let pairs = pairs.map(|(one, other)| (one.to_string(), other.to_string()));
        pairs.collect::<Vec<_>>()
    };
    assert_eq!(pairs(&both), [("b:copper".into(), "a:copper".into())]);
    let left = Content::resolve(vec![one("b")]).unwrap();
    let left = left.continuing(&both.numbers()).unwrap();
    assert_eq!(names(&left), ["a:copper", "b:copper"]);
    assert_eq!(pairs(&left), []);
}

#[test]
fn a_running_world_cannot_merge_or_rename_what_it_may_contain() {
    let old = plain(&["a", "b", "c"], "");
    let merge = "[merge.material]\n\"m:c\" = \"m:a\"\n";
    let refused = |new: Content| new.after(&old).unwrap_err().to_string();
    let expected = "mods/m: the material `m:c` is now `m:a`, but the world may still contain it. \
                    Start the game again to replace it";
    assert_eq!(refused(plain(&["a", "b", "c"], merge)), expected);
    let renamed = "[renamed.material]\nc = \"a\"\n";
    assert_eq!(refused(plain(&["a", "b"], renamed)), expected);

    // Everything else is fine.
    let new = plain(&["b", "d"], "").after(&old).unwrap();
    assert_eq!(names(&new), ["m:a", "m:b", "m:c", "m:d"]);
    assert!(new.is_missing(MaterialId(1)) && !new.is_missing(MaterialId(2)));
    let merged = plain(&["a", "b", "c", "d"], merge);
    assert_eq!(names(&merged), ["m:a", "m:b", "m:d"]);
    let new = plain(&["a", "b", "c", "d"], "").after(&merged).unwrap();
    assert_eq!(names(&new), ["m:a", "m:b", "m:d", "m:c"]);
    // This world has begun without the old name, so nothing in it can still have that.
    let old = plain(&["a", "b"], renamed).continuing(&old.numbers());
    let new = plain(&["a", "b", "d"], renamed).after(&old.unwrap());
    let replaced = BTreeMap::from([(MaterialId(3), MaterialId(1))]);
    assert_eq!(**new.unwrap().replaced(), replaced);
}

#[test]
#[should_panic(expected = "this is for another world")]
fn content_only_fits_one_world() {
    let known = |names: &[&str]| plain(names, "").numbers();
    let one = plain(&["a"], "").continuing(&known(&["b"])).unwrap();
    let _ = one.continuing(&known(&["c"]));
}

#[test]
fn a_world_cannot_have_more_materials_than_there_are_numbers() {
    let many = |from: u32, count: u32| {
        let one = |number| format!("m{number}.color = \"#000000\"\n");
        let all: String = (from..from + count).map(one).collect();
        content(&format!("[material]\n{all}"))
    };
    let old = many(0, 40_000).numbers();
    let known = many(40_000, 25_535).continuing(&old).unwrap().numbers();
    assert_eq!(known.materials.len(), 65_536);
    assert!(many(0, 40_000).continuing(&known).is_ok());
    let problem = many(65_535, 2).continuing(&known).unwrap_err();
    assert_eq!(
        problem.to_string(),
        "all mods: with 2 new materials, this world would have had 65537 since it was created, \
         but it can only have 65535"
    );
}

#[test]
fn fields_keep_their_numbers() {
    let mut rng = Rng::new(Seed(12));
    let owners = ["voxel", "player", "world"];
    let mut known = Numbers::default();
    // The same in the simplest way: a list that only ever grows.
    let mut expected: Vec<(String, String, String)> = vec![];
    for _ in 0..200 {
        let mut fields = BTreeSet::new();
        for _ in 0..rng.below(6) {
            fields.insert((rng.below(3), rng.below(3), rng.below(3)));
        }
        let states: BTreeSet<_> = fields
            .iter()
            .map(|(owner, state, _)| (owner, state))
            .collect();
        let mut data = String::new();
        for (owner, state) in states {
            let place = format!("state.{}.s{state}", owners[*owner as usize]);
            data += &format!("[{place}]\nversion = 1\n");
            for (_, _, field) in fields
                .iter()
                .filter(|one| (&one.0, &one.1) == (owner, state))
            {
                data += &format!("[{place}.fields.f{field}]\ntype = \"bytes\"\n");
            }
        }
        let content = content(&data).continuing(&known).unwrap();
        let mut found = vec![];
        for (owner, state, field) in &fields {
            let name = (
                owners[*owner as usize].to_owned(),
                format!("m:s{state}"),
                format!("f{field}"),
            );
            let owner = [Owner::Voxel, Owner::Player, Owner::World][*owner as usize];
            let id = content.find_field(owner, &name.1, &name.2);
            found.push((id.unwrap(), name));
        }
        found.sort();
        for (id, name) in found {
            match expected.get(id.0 as usize) {
                Some(known) => assert_eq!(*known, name),
                None => {
                    assert_eq!(expected.len(), id.0 as usize);
                    assert!(!expected.contains(&name));
                    expected.push(name);
                }
            }
        }
        let is_there = |id: u32| content.field(FieldId(id)).is_some();
        let there = (0..expected.len() as u32)
            .filter(|id| is_there(*id))
            .count();
        assert_eq!(there, fields.len());
        known = content.numbers();
        assert_eq!(known.fields.len(), expected.len());
    }
}
