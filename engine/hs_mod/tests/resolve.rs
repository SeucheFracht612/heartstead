//! What mods define together, compared with a program that notes down one line after another.

use std::collections::{BTreeMap, BTreeSet};

use hs_core::rng::{Rng, Seed};
use hs_mod::{Content, Field, Kind, Origin, Owner, Source, Value, Visible};
use hs_world::material::{MaterialId, Materials};

/// Writes the files of a mod and knows in which line it is.
struct Writer {
    id: String,
    /// The number of the file, and its text.
    files: Vec<String>,
}

impl Writer {
    /// Adds a line to a file, and returns its place as `mods/a/data/0.toml:1`.
    fn line(&mut self, file: usize, text: &str) -> String {
        let to = &mut self.files[file];
        *to += text;
        *to += "\n";
        format!(
            "mods/{}/data/{file}.toml:{}",
            self.id,
            to.matches('\n').count()
        )
    }

    fn source(self, manifest: String) -> Source {
        let files = self.files.into_iter().enumerate();
        let mut files: BTreeMap<_, _> = files
            .map(|(n, text)| (format!("data/{n}.toml"), text))
            .collect();
        files.insert("mod.toml".into(), manifest);
        Source {
            folder: format!("mods/{}", self.id),
            files,
            ..Source::default()
        }
    }
}

/// A random value of some kind, as it is written in a file and as it should be read.
fn value(rng: &mut Rng, kind: u32, materials: &[String]) -> (String, String) {
    let number = rng.below(100);
    match kind {
        0 => ["true", "false"].map(|text| (text.to_owned(), format!("Bool({text})")))
            [rng.below(2) as usize]
            .clone(),
        1 => (
            format!("-{number}"),
            format!("Integer({})", -i64::from(number)),
        ),
        2 if number < 50 => (number.to_string(), format!("Number({number}.0)")),
        2 => (format!("{number}.25"), format!("Number({number}.25)")),
        3 => (format!("\"t {number}\""), format!("Text(\"t {number}\")")),
        4 => {
            let choice = ["low", "high"][rng.below(2) as usize];
            (format!("'{choice}'"), format!("Choice(\"{choice}\")"))
        }
        _ => {
            let name = &materials[rng.below(materials.len() as u32) as usize];
            (format!("\"{name}\""), format!("Material(Name({name}))"))
        }
    }
}

const KINDS: [&str; 6] = [
    "\"bool\"",
    "\"integer\"",
    "\"number\"",
    "\"text\"",
    "\"choice\"\nchoices = [\"low\", \"high\"]",
    "\"material\"",
];

/// What the simple program knows: for each material and field, all values and where they are from.
type Known = BTreeMap<(String, String), Vec<(String, String)>>;

/// Random mods without any mistakes, and what they should lead to.
fn random_mods(rng: &mut Rng) -> (Vec<Source>, Known, Known) {
    let count = 1 + rng.below(6) as usize;
    let id = |n: usize| format!("m{n}");
    let optional = |m: usize| m == count || m.is_multiple_of(3);
    // One more mod is never there.
    let uses: Vec<BTreeSet<usize>> = (0..count)
        .map(|n| {
            (0..n)
                .chain([count])
                .filter(|_| rng.below(2) == 0)
                .collect()
        })
        .collect();
    let mut sources = vec![];
    let (mut known, mut defaults) = (Known::new(), Known::new());
    // By mod: its materials, and its properties with their kind.
    let mut materials: Vec<Vec<String>> = vec![];
    let mut properties: Vec<Vec<(String, u32)>> = vec![];
    for (n, uses) in uses.iter().enumerate() {
        let mut writer = Writer {
            id: id(n),
            files: vec![String::new(); 1 + rng.below(3) as usize],
        };
        let files = writer.files.len() as u32;
        let own: Vec<_> = (0..rng.below(4))
            .map(|m| format!("{}:a{m}", id(n)))
            .collect();
        materials.push(own.clone());
        let there: Vec<_> = uses.iter().copied().filter(|m| *m < count).collect();
        // The materials that it can use, and those that are there whatever is installed.
        let (mut known_here, mut sure) = (vec!["engine:air".to_owned()], vec![]);
        for m in there.iter().chain([&n]) {
            known_here.extend(materials[*m].clone());
            if *m == n || !optional(*m) {
                sure.extend(materials[*m].clone());
            }
        }
        sure.push("engine:air".to_owned());

        let mut declared = vec![];
        for p in 0..rng.below(3) {
            let (name, kind) = (format!("p{p}"), rng.below(6));
            let file = rng.below(files) as usize;
            let head = format!(
                "[property.material.{name}]\ntype = {}",
                KINDS[kind as usize]
            );
            writer.line(file, &head);
            let name = format!("{}:{name}", id(n));
            if rng.below(2) == 0 {
                let (text, value) = value(rng, kind, &sure);
                let place = writer.line(file, &format!("default = {text}"));
                defaults.insert((String::new(), name.clone()), vec![(value, place)]);
            }
            declared.push((name, kind));
        }
        properties.push(declared);

        // Sometimes writes a line for each field, and notes it down.
        let mut fields = |rng: &mut Rng, writer: &mut Writer, file, target: &str, all: bool| {
            let mut note = |field: &str, value: String, place: String| {
                let key = (target.to_owned(), field.to_owned());
                known.entry(key).or_default().push((value, place));
            };
            if all || rng.below(3) == 0 {
                let (r, g, b) = (rng.below(256), rng.below(256), rng.below(256));
                let place = writer.line(file, &format!("color = \"#{r:02X}{g:02x}{b:02x}\""));
                note("color", format!("Color([{r}, {g}, {b}])"), place);
            }
            if rng.below(3) == 0 {
                let (text, value) = value(rng, 0, &[]);
                let place = writer.line(file, &format!("solid = {text}"));
                note("solid", value, place);
            }
            for (name, kind) in there.iter().chain([&n]).flat_map(|m| &properties[*m]) {
                if rng.below(2) == 0 {
                    let (text, value) = value(rng, *kind, &known_here);
                    let place = writer.line(file, &format!("\"{name}\" = {text}"));
                    note(name, value, place);
                }
            }
            if uses.contains(&count) && rng.below(3) == 0 {
                // Nobody can know whether that is right.
                writer.line(file, &format!("\"{}:x\" = [1]", id(count)));
            }
        };
        for name in &own {
            let file = rng.below(files) as usize;
            let path = name.split_once(':').unwrap().1;
            writer.line(file, &format!("[material.{path}]"));
            fields(rng, &mut writer, file, name, true);
        }
        for other in there.iter().flat_map(|m| &materials[*m]) {
            if rng.below(2) == 0 {
                let file = rng.below(files) as usize;
                writer.line(file, &format!("[patch.material.\"{other}\"]"));
                fields(rng, &mut writer, file, other, false);
            }
        }
        if uses.contains(&count) {
            let missing = id(count);
            writer.line(
                0,
                &format!("[patch.material.\"{missing}:x\"]\nsolid = true"),
            );
        }

        let mut manifest = format!("id = \"{0}\"\nname = \"{0}\"\nversion = \"1.0.0\"\n", id(n));
        for (list, is) in [("needs", false), ("optional", true)] {
            manifest += &format!("[{list}]\n");
            for m in uses.iter().filter(|m| optional(**m) == is) {
                manifest += &format!("{} = \"1\"\n", id(*m));
            }
        }
        sources.push(writer.source(manifest));
    }
    (sources, known, defaults)
}

fn shown(content: &Content, value: &Value, origin: Option<&Origin>) -> (String, String) {
    let place = origin.map_or(String::new(), |origin| {
        let id = &content.mods()[origin.by].id;
        assert!(origin.file.starts_with(&format!("mods/{id}/")));
        format!("{}:{}", origin.file, origin.line)
    });
    (format!("{value:?}"), place)
}

#[test]
fn mods_define_together_what_a_simple_program_expects() {
    let mut rng = Rng::new(Seed(1));
    let (mut fought, mut most) = (0, 0);
    for _ in 0..1500 {
        let (mut sources, known, defaults) = random_mods(&mut rng);
        let content = Content::resolve(sources.clone()).unwrap_or_else(|error| panic!("{error}"));
        for at in (1..sources.len()).rev() {
            sources.swap(at, rng.below(at as u32 + 1) as usize);
        }
        assert_eq!(
            content,
            Content::resolve(sources).unwrap(),
            "the order matters"
        );

        // Mods are numbered so that each one only uses those before it.
        let names: BTreeSet<_> = known.keys().map(|(name, _)| name.as_str()).collect();
        let found: Vec<_> = (1..content.material_count())
            .map(|n| content.name(MaterialId(n as u16)).as_str())
            .collect();
        assert_eq!(found, names.iter().copied().collect::<Vec<_>>());

        let mut seen = 0;
        for name in names {
            let id = content.find(name).unwrap();
            for Field {
                name: field,
                settings,
                default,
            } in content.fields(id)
            {
                let settings: Vec<_> = settings
                    .iter()
                    .map(|one| shown(&content, &one.value, one.origin.as_ref()))
                    .collect();
                let key = (name.to_owned(), field.to_owned());
                let mut expected = known.get(&key).cloned().unwrap_or_default();
                // Of mods that do not know each other, the one with the lower ID comes first.
                expected.sort_by_key(|(_, place)| {
                    content
                        .mods()
                        .iter()
                        .position(|one| place.starts_with(&format!("mods/{}/", one.id)))
                });
                assert_eq!(settings, expected, "{key:?}");
                let default = default.map(|one| shown(&content, &one.value, one.origin.as_ref()));
                let expected = match field {
                    "color" => None,
                    "solid" => Some(("Bool(true)".into(), String::new())),
                    _ => defaults
                        .get(&(String::new(), key.1))
                        .map(|list| list[0].clone()),
                };
                assert_eq!(default, expected);
                let wins = settings.last().cloned().or(default).map(|(value, _)| value);
                let value = content.value(id, field).map(|value| format!("{value:?}"));
                assert_eq!(value, wins);
                seen += !settings.is_empty() as usize;
                fought += (settings.len() > 1) as usize;
                most = most.max(settings.len());
            }
        }
        assert_eq!(seen, known.len(), "a field is missing");
    }
    assert!(fought > 1000 && most >= 4, "{fought}, {most}");
}

fn one_mod(data: &str) -> Content {
    let manifest = "id = \"a\"\nname = \"a\"\nversion = \"1.0.0\"";
    let files = [("mod.toml", manifest), ("data/x.toml", data)];
    let source = Source {
        folder: "mods/a".into(),
        files: files.map(|(path, text)| (path.into(), text.into())).into(),
        ..Source::default()
    };
    Content::resolve(vec![source]).unwrap()
}

#[test]
fn air_is_always_there() {
    let content = one_mod("[property.material.weight]\ntype = \"number\"\ndefault = 1.5");
    assert_eq!(content.material_count(), 1);
    assert_eq!(content.name(MaterialId::AIR).as_str(), "engine:air");
    assert_eq!(content.find("engine:air"), Some(MaterialId::AIR));
    assert_eq!(
        content.value(MaterialId::AIR, "solid"),
        Some(&Value::Bool(false))
    );
    assert_eq!(content.value(MaterialId::AIR, "color"), None);
    assert_eq!(content.color(MaterialId::AIR), None);
    assert_eq!(content.materials(), Materials::new([]));
    // Like every other material that says nothing about it.
    assert_eq!(
        content.value(MaterialId::AIR, "a:weight"),
        Some(&Value::Number(1.5))
    );
    assert_eq!(content.value(MaterialId::AIR, "a:x"), None);
    assert_eq!(content.find("a:x"), None);
}

#[test]
fn the_engine_gets_what_it_needs_by_number() {
    let content = one_mod(
        "[material.z]\ncolor = \"#010203\"\n\
         [material.y]\ncolor = \"#ff0000\"\nsolid = false\n\
         [material.x]\ncolor = \"#00ff00\"\nsolid = true",
    );
    assert_eq!(content.materials(), Materials::new([true, false, true]));
    let colors = [1, 2, 3].map(|number| content.color(MaterialId(number)));
    let expected = [[0, 255, 0], [255, 0, 0], [1, 2, 3]];
    assert_eq!(colors, expected.map(Some));
}

/// What stands in a message can be copied into a file.
#[test]
fn values_look_like_in_a_file() {
    let content = one_mod(
        r##"
[property.material]
yes = { type = "bool" }
whole = { type = "integer" }
part = { type = "number" }
even = { type = "number" }
text = { type = "text" }
choice = { type = "choice", choices = ["soft", "hard"] }
other = { type = "material" }
[material.x]
color = "#0a0b0c"
"a:yes" = true
"a:whole" = -5
"a:part" = 0.25
"a:even" = 2
"a:text" = "a \"b\"\n\u00e4"
"a:choice" = "hard"
"a:other" = "a:x"
"##,
    );
    let shown = |name| content.value(MaterialId(1), name).unwrap().to_string();
    for (name, expected) in [
        ("color", "\"#0a0b0c\""),
        ("a:yes", "true"),
        ("a:whole", "-5"),
        ("a:part", "0.25"),
        ("a:even", "2.0"),
        ("a:text", "\"a \\\"b\\\"\\nä\""),
        ("a:choice", "\"hard\""),
        ("a:other", "\"a:x\""),
    ] {
        assert_eq!(shown(name), expected, "{name}");
    }
}

#[test]
fn values_can_be_as_large_as_their_limits() {
    let long = format!("\"{}\"", "ä".repeat(1000));
    let text = |text: &str| Value::Text(text.into());
    for (field, value, expected) in [
        ("whole", "-5", Value::Integer(-5)),
        ("whole", "16", Value::Integer(16)),
        ("whole", "+7", Value::Integer(7)),
        ("whole", "1_0", Value::Integer(10)),
        ("whole", "0x1_0", Value::Integer(16)),
        ("whole", "0o17", Value::Integer(15)),
        ("whole", "0b11", Value::Integer(3)),
        ("part", "0.5", Value::Number(0.5)),
        ("part", "2", Value::Number(2.0)),
        ("one", "5e-1", Value::Number(0.5)),
        ("text", &long, text(&"ä".repeat(1000))),
        ("text", "\"\"", text("")),
    ] {
        let content = one_mod(&format!(
            "[property.material]\n\
             whole = {{ type = \"integer\", min = -5, max = 16 }}\n\
             part = {{ type = \"number\", min = 0.5, max = 2 }}\n\
             one = {{ type = \"number\", min = 0.5, max = 0.5 }}\n\
             text = {{ type = \"text\" }}\n\
             [material.x]\ncolor = \"#000000\"\n\"a:{field}\" = {value}"
        ));
        let found = content.value(MaterialId(1), &format!("a:{field}"));
        assert_eq!(found, Some(&expected), "{value}");
        // Whatever nobody has set is left out.
        let fields = content.fields(MaterialId(1)).map(|field| field.name);
        let expected = ["a", "color", "solid"].map(|name| match name {
            "a" => format!("a:{field}"),
            _ => name.to_owned(),
        });
        assert_eq!(fields.collect::<Vec<_>>(), expected);
    }
}

#[test]
fn state_is_sorted_by_owner_and_name() {
    let source = |id: &str, states: &str| Source {
        folder: id.into(),
        files: [
            (
                "mod.toml".into(),
                format!("id = \"{id}\"\nname = \"x\"\nversion = \"1.0.0\"\n"),
            ),
            ("data/x.toml".into(), states.into()),
        ]
        .into(),
        ..Source::default()
    };
    let content = Content::resolve(vec![
        source(
            "a",
            "[state.world.b]\nversion = 1\n[state.voxel.b]\nversion = 1",
        ),
        source(
            "b",
            "[state.world.a]\nversion = 1\n[state.voxel.a]\nversion = 1",
        ),
    ]);
    let content = content.unwrap();
    let states = content.states().iter();
    let states: Vec<_> = states.map(|one| (one.owner, one.name.as_str())).collect();
    let expected = [
        (Owner::Voxel, "a:b"),
        (Owner::Voxel, "b:a"),
        (Owner::World, "a:b"),
        (Owner::World, "b:a"),
    ];
    assert_eq!(states, expected);
}

#[test]
fn state_is_described() {
    let content = one_mod(
        r#"
[state.voxel.burning]
version = 3
[state.voxel.burning.fields.heat]
type = "integer"
min = 0
max = 1000
default = 20
visible = "everyone"
[state.voxel.burning.fields.notes]
type = "bytes"
[state.player.mana]
version = 1
fields.left = { type = "number", default = 1, visible = "owner" }
fields.secret = { type = "bool", default = false, visible = "server" }
"#,
    );
    let states: Vec<_> = content.states().iter().collect();
    let [burning, mana] = states[..] else {
        panic!("{states:?}");
    };
    assert_eq!(
        (burning.owner, burning.name.as_str(), burning.version),
        (Owner::Voxel, "a:burning", 3)
    );
    assert_eq!(
        (&*burning.origin.file, burning.origin.line),
        ("mods/a/data/x.toml", 2)
    );
    let heat = &burning.fields["heat"];
    assert_eq!(heat.kind, Kind::Integer { min: 0, max: 1000 });
    assert_eq!(
        (&heat.default, heat.visible),
        (&Value::Integer(20), Visible::Everyone)
    );
    let notes = &burning.fields["notes"];
    assert_eq!(
        (&notes.kind, &notes.default, notes.visible),
        (&Kind::Bytes, &Value::Bytes([].into()), Visible::Server)
    );
    assert_eq!((mana.owner, mana.name.as_str()), (Owner::Player, "a:mana"));
    assert_eq!(mana.fields["left"].default, Value::Number(1.0));
    assert_eq!(mana.fields["left"].visible, Visible::Owner);
    assert_eq!(mana.fields["secret"].visible, Visible::Server);
}

#[test]
fn a_value_from_code_has_to_fit_like_one_from_a_file() {
    let content = one_mod(
        r##"
[property.material]
level = { type = "integer", min = 1, max = 9 }
size = { type = "number", max = 2.5 }
note = { type = "text" }
tool = { type = "choice", choices = ["axe", "pick"] }
"##,
    );
    let check = |field: &str, value: Value| content.kind(field).unwrap().check(&value);
    let text = |length: usize| Value::Text("é".repeat(length).into());
    let choice = |name: &str| Value::Choice(name.into());
    let fine = [
        ("a:level", Value::Integer(1)),
        ("a:level", Value::Integer(9)),
        ("a:size", Value::Number(-1e300)),
        ("a:note", text(1000)),
        ("a:tool", choice("pick")),
        ("solid", Value::Bool(false)),
        ("color", Value::Color([1, 2, 3])),
    ];
    for (field, value) in fine {
        assert_eq!(check(field, value), Ok(()), "{field}");
    }
    let wrong = [
        (
            "a:level",
            Value::Integer(10),
            "expected a whole number from 1 to 9, found 10",
        ),
        (
            "a:level",
            Value::Number(3.0),
            "expected a whole number from 1 to 9, found 3.0",
        ),
        (
            "a:size",
            Value::Number(f64::NAN),
            "expected a number of at most 2.5, found NaN",
        ),
        (
            "a:size",
            Value::Number(f64::NEG_INFINITY),
            "expected a number of at most 2.5, found -inf",
        ),
        (
            "a:tool",
            choice("saw"),
            "expected one of `axe`, `pick`, found \"saw\"",
        ),
        (
            "a:tool",
            Value::Text("axe".into()),
            "expected one of `axe`, `pick`, found \"axe\"",
        ),
        (
            "solid",
            Value::Integer(1),
            "expected true or false, found 1",
        ),
    ];
    for (field, value, expected) in wrong {
        assert_eq!(check(field, value), Err(expected.to_owned()));
    }
    let long = check("a:note", text(1001)).unwrap_err();
    assert!(long.starts_with("expected a text of at most 1000 characters, found \"é"));
    let bytes = |count: usize| Kind::Bytes.check(&Value::Bytes(vec![0; count].into()));
    assert_eq!(bytes(65_536), Ok(()));
    let expected = "expected at most 65536 bytes, found 65537 bytes";
    assert_eq!(bytes(65_537), Err(expected.to_owned()));
    assert_eq!(content.kind("a:x"), None);
    let names = ["a:level", "a:size", "a:note", "a:tool", "solid", "color"];
    let kinds = names.map(|name| content.kind(name).unwrap().name());
    assert_eq!(
        kinds,
        ["integer", "number", "text", "choice", "bool", "color"]
    );
}

/// The other mod is there, but nobody said that it is used.
#[test]
fn optional_mods_only_count_if_they_are_there() {
    let source = |id: &str, uses: &str, data: &str| Source {
        folder: format!("mods/{id}"),
        files: [
            (
                "mod.toml".into(),
                format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n[optional]\n{uses}"),
            ),
            ("data/x.toml".into(), data.into()),
        ]
        .into(),
        ..Source::default()
    };
    let a = source(
        "a",
        "z = \"1\"",
        "[property.material.q]\ntype = \"material\"\n[material.x]\ncolor = \"#000000\"\n\"z:p\" = \"z:y\"\n\"a:q\" = \"z:y\"\n[patch.material.\"z:y\"]\nsolid = false",
    );
    let z = source(
        "z",
        "",
        "[property.material.p]\ntype = \"material\"\n[material.y]\ncolor = \"#ffffff\"",
    );
    let alone = Content::resolve(vec![a.clone()]).unwrap();
    assert_eq!(alone.is_there(0, "z"), Ok(false));
    let x = alone.find("a:x").unwrap();
    assert_eq!(
        alone.fields(x).map(|field| field.name).collect::<Vec<_>>(),
        ["color", "solid"]
    );
    assert_eq!(alone.value(x, "a:q"), None, "there is no such material");
    let both = Content::resolve(vec![a, z]).unwrap();
    // `z` loads first, and does not know the other one.
    for (by, id, expected) in [(1, "z", true), (1, "a", true), (0, "engine", true)] {
        assert_eq!(both.is_there(by, id), Ok(expected));
    }
    let unknown = "`a` is not one of the mods in `needs` or `optional`";
    assert_eq!(both.is_there(0, "a"), Err(unknown.to_owned()));
    let [x, y] = ["a:x", "z:y"].map(|name| both.find(name).unwrap());
    assert_eq!(
        both.value(x, "z:p"),
        Some(&Value::Material("z:y".parse().unwrap()))
    );
    assert_eq!(both.value(x, "a:q"), both.value(x, "z:p"));
    assert_eq!(both.value(y, "solid"), Some(&Value::Bool(false)));
}
