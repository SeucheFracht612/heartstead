//! Content that replaces other content while a world is loaded.

use std::collections::BTreeSet;

use hs_core::rng::Seed;
use hs_mod::{Content, Source};
use hs_world::material::MaterialId;

fn content(data: &str) -> Content {
    let manifest = "id = \"m\"\nname = \"m\"\nversion = \"1.0.0\"";
    let files = [("mod.toml", manifest), ("data/x.toml", data)];
    let source = Source {
        folder: "mods/m".to_owned(),
        files: files.map(|(path, text)| (path.into(), text.into())).into(),
        ..Source::default()
    };
    Content::resolve(vec![source]).unwrap()
}

fn materials(names: &BTreeSet<String>, red: u32) -> Content {
    let one = |name: &String| format!("[material.{name}]\ncolor = \"#{red:02x}0000\"\n");
    content(&names.iter().map(one).collect::<String>())
}

/// Materials with these names, and more data after that.
fn plain(names: &[&str], more: &str) -> Content {
    let one = |name: &&str| format!("[material.{name}]\ncolor = \"#000000\"\n");
    content(&(names.iter().map(one).collect::<String>() + more))
}

/// The names of all materials without air, by number.
fn names(content: &Content) -> Vec<String> {
    let numbers = (1..content.material_count()).map(|number| MaterialId(number as u16));
    let names = numbers.map(|number| content.name(number).to_string());
    names.collect()
}

#[test]
fn materials_keep_their_numbers_and_new_ones_come_last() {
    let mut rng = Seed(9).at(1, 2, 3);
    for _ in 0..200 {
        let mut now = BTreeSet::new();
        let mut loaded = materials(&now, 0);
        // The same in the simplest way: a list that only ever grows.
        let mut expected: Vec<String> = vec![];
        for round in 1..5 {
            let new: BTreeSet<_> = (0..rng.below(4))
                .map(|_| format!("a{}", rng.below(30)))
                .collect();
            expected.extend(new.difference(&now).map(|name| format!("m:{name}")));
            now.extend(new);
            loaded = materials(&now, round).after(&loaded).unwrap();
            assert_eq!(names(&loaded), expected);
            assert_eq!(loaded.name(MaterialId::AIR).as_str(), "engine:air");
            for (place, name) in expected.iter().enumerate() {
                let number = MaterialId(place as u16 + 1);
                assert_eq!(loaded.find(name), Some(number));
                // Everything about them is new.
                assert_eq!(loaded.color(number), Some([round as u8, 0, 0]));
            }
        }
    }
}

#[test]
fn a_material_cannot_disappear_from_a_loaded_world() {
    let old = plain(&["a", "b", "c"], "");
    let gone = |name: &str| {
        format!(
            "mods/m: the material `{name}` is gone, but the world may still contain it. Start the \
             game again to go on without it"
        )
    };
    let new = plain(&["b", "d"], "").after(&old);
    let expected = [gone("m:a"), gone("m:c")].join("\n");
    assert_eq!(new.unwrap_err().to_string(), expected);
    let new = plain(&["a", "b", "c"], "[merge.material]\n\"m:c\" = \"m:a\"\n");
    assert_eq!(new.after(&old).unwrap_err().to_string(), gone("m:c"));
}

#[test]
fn a_material_that_is_not_merged_any_more_is_a_new_one() {
    let all = ["a", "b", "c"];
    let old = plain(&all, "[merge.material]\n\"m:a\" = \"m:b\"\n");
    assert_eq!(names(&old), ["m:b", "m:c"]);
    let new = plain(&all, "").after(&old).unwrap();
    assert_eq!(names(&new), ["m:b", "m:c", "m:a"]);
    assert_eq!(new.find("m:a"), Some(MaterialId(3)));
}
