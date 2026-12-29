//! What mods say about players, compared with a program that notes down one line after another.

use std::collections::BTreeMap;

use hs_core::rng::{Rng, Seed};
use hs_mod::{Content, Source};

/// Every field, and values that fit to all others.
const FIELDS: [(&str, [f64; 2]); 16] = [
    ("width", [0.5, 0.625]),
    ("height", [1.75, 2.0]),
    ("crouched_height", [1.25, 1.5]),
    ("eyes", [1.0, 1.625]),
    ("speed", [0.0, 5.0]),
    ("sprint_speed", [8.0, 100.0]),
    ("crouch_speed", [2.0, 3.0]),
    ("ground_acceleration", [60.0, 10_000.0]),
    ("air_acceleration", [12.0, 0.5]),
    ("gravity", [28.0, 0.0]),
    ("jump_speed", [8.4, 0.1]),
    ("max_fall", [60.0, 55.5]),
    ("step", [0.5625, 0.0]),
    ("mantle", [1.6875, 0.0]),
    ("mantle_speed", [4.5, 100.0]),
    ("reach", [5.0, 1000.0]),
];

fn source(id: &str, files: Vec<(String, String)>) -> Source {
    let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"");
    Source {
        folder: format!("mods/{id}"),
        files: files
            .into_iter()
            .chain([("mod.toml".to_owned(), manifest)])
            .collect(),
        ..Source::default()
    }
}

#[test]
fn the_last_mod_wins_and_everything_that_is_missing_is_named() {
    let (mut complete, mut incomplete) = (0, 0);
    for seed in 0..400 {
        let mut rng = Rng::new(Seed(seed));
        let mut expected: BTreeMap<&str, f64> = BTreeMap::new();
        // Without any needs, mods load in the order of their IDs.
        let mods = ["a", "b", "c"].map(|id| {
            let mut files = [const { String::new() }; 2];
            for (name, values) in FIELDS {
                if rng.below(3) > 0 {
                    let value = values[rng.below(2) as usize];
                    expected.insert(name, value);
                    // Each file has its own table, and whole numbers are fine, too.
                    files[rng.below(2) as usize] += &format!("{name} = {value}\n");
                }
            }
            let files = files.into_iter().enumerate().filter_map(|(n, text)| {
                (!text.is_empty()).then(|| (format!("data/{n}.toml"), format!("[player]\n{text}")))
            });
            source(id, files.collect())
        });
        let content = Content::resolve(mods.into()).unwrap();
        let missing: Vec<_> = (FIELDS.iter())
            .filter(|(name, _)| !expected.contains_key(name))
            .map(|(name, _)| format!("`{name}`"))
            .collect();
        match content.player() {
            Ok(player) => {
                complete += 1;
                assert!(missing.is_empty(), "{missing:?}");
                let text = format!("{player:#?}");
                for (name, value) in expected {
                    assert!(
                        text.contains(&format!("\n    {name}: {value:?},")),
                        "{text}"
                    );
                }
                assert_eq!(player.flying, None);
            }
            Err(problems) => {
                incomplete += 1;
                let missing = missing.join(", ");
                assert_eq!(
                    problems.to_string(),
                    format!(
                        "all mods: nobody says in `[player]` what players can do: {missing} is \
                         missing"
                    )
                );
            }
        }
    }
    assert!(complete > 50 && incomplete > 50, "{complete} {incomplete}");
}
