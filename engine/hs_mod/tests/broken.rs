//! What is wrong with a mod, in exactly the words that its author gets to read.

use hs_core::rng::{Rng, Seed};
use hs_mod::{Content, Problems, Source};

/// A mod with one file.
fn source(id: &str, manifest: &str, data: &str) -> Source {
    let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{manifest}");
    let files = [("mod.toml", manifest), ("data/x.toml", data.to_owned())];
    Source {
        folder: format!("mods/{id}"),
        files: files.map(|(path, text)| (path.to_owned(), text)).into(),
        ..Source::default()
    }
}

/// Everything that the mods below can use.
const BASE: &str = r##"
[property.material]
hardness = { type = "number", min = 0, max = 10, default = 1 }
burns = { type = "bool" }
level = { type = "integer", min = 1 }
size = { type = "integer", max = -1 }
note = { type = "text" }
tool = { type = "choice", choices = ["axe", "pick"] }
becomes = { type = "material" }

[material]
stone.color = "#808080"
"##;

/// What the mod `a` gets to hear, without the name of its file. It needs `base`, and `magic` is
/// optional and missing.
fn problems(data: &str) -> Vec<String> {
    let uses = "[needs]\nbase = \"1\"\n[optional]\nmagic = \"1\"";
    let sources = vec![source("base", "", BASE), source("a", uses, data)];
    let problems = Content::resolve(sources).expect_err(data);
    let strip = |problem: String| -> String {
        let rest = problem.strip_prefix("mods/a/data/x.toml:");
        rest.unwrap_or(&problem).to_owned()
    };
    let list = problems.list.iter().map(ToString::to_string);
    list.map(strip).collect()
}

/// The same for the fields of one material, each in a line of its own from the second one on.
fn in_material(fields: &str) -> Vec<String> {
    problems(&format!("[material.x]\n{fields}"))
}

#[track_caller]
fn check(found: Vec<String>, expected: &[&str]) {
    assert_eq!(found, expected);
}

#[test]
fn a_broken_file() {
    check(problems("x = = 1"), &["1: extra `=`, expected nothing"]);
    check(
        problems("[materials.x]\n[patch.block.x]\n[property.item.x]"),
        &[
            "1: materials: there is no such field here, only `material`, `merge`, `patch`, `player`, `property`, `renamed`, `state`",
            "2: patch.block: there is no such field here, only `material`",
            "3: property.item: there is no such field here, only `material`",
        ],
    );
    check(
        problems("material = 1"),
        &["1: material: expected a table, found 1"],
    );
    check(
        problems("[material]\nx = 1"),
        &["2: material.x: expected a table, found 1"],
    );
}

#[test]
fn a_broken_material() {
    let color = "expected a colour like \"#3c3c46\"";
    check(
        problems("[material.x]"),
        &["1: material.x: `color` is missing"],
    );
    for (value, found) in [
        ("\"grey\"", "\"grey\""),
        ("\"#12345\"", "\"#12345\""),
        ("\"#1234567\"", "\"#1234567\""),
        ("\"#12345g\"", "\"#12345g\""),
        ("\"#+12345\"", "\"#+12345\""),
        ("\"0123456\"", "\"0123456\""),
        ("\"#é1234\"", "\"#é1234\""),
        ("0x3c3c46", "0x3c3c46"),
        ("[60, 60, 70]", "a list"),
        ("1979-05-27", "a date"),
    ] {
        let expected = format!("2: material.x.color: {color}, found {found}");
        check(in_material(&format!("color = {value}")), &[&expected]);
    }
    check(
        in_material("color = \"#000000\"\nsolid = \"no\"\ncolour = 1"),
        &[
            "3: material.x.solid: expected true or false, found \"no\"",
            "4: material.x.colour: there is no such field here, only `color`, `solid`, and properties like `some_mod:hardness`",
        ],
    );
    check(
        problems("[material.Big]\n[material.\"\"]\n[material.\"base:x\"]\n[material.\"a//b\"]"),
        &[
            "1: material.Big: `a:Big` contains 'B': only a-z, 0-9, and _ are allowed, and / after the colon",
            "2: material.\"\": `a:` has an empty part",
            "3: material.\"base:x\": `a:base:x` contains ':': only a-z, 0-9, and _ are allowed, and / after the colon",
            "4: material.\"a//b\": `a:a//b` has an empty part",
        ],
    );
}

#[test]
fn a_broken_value() {
    for (field, expected) in [
        ("hardness = 11", "expected a number from 0 to 10, found 11"),
        (
            "hardness = -0.5",
            "expected a number from 0 to 10, found -0.5",
        ),
        (
            "hardness = nan",
            "expected a number from 0 to 10, found nan",
        ),
        (
            "hardness = inf",
            "expected a number from 0 to 10, found inf",
        ),
        (
            "hardness = 1e999",
            "expected a number from 0 to 10, found 1e999",
        ),
        (
            "hardness = \"1\"",
            "expected a number from 0 to 10, found \"1\"",
        ),
        ("burns = 1", "expected true or false, found 1"),
        (
            "level = 0",
            "expected a whole number of at least 1, found 0",
        ),
        (
            "level = 1.0",
            "expected a whole number of at least 1, found 1.0",
        ),
        ("size = 0", "expected a whole number of at most -1, found 0"),
        (
            "level = 9223372036854775808",
            "expected a whole number of at least 1, found 9223372036854775808",
        ),
        (
            "note = true",
            "expected a text of at most 1000 characters, found true",
        ),
        (
            "tool = \"spoon\"",
            "expected one of `axe`, `pick`, found \"spoon\"",
        ),
        (
            "becomes = \"stone\"",
            "expected the name of a material like \"some_mod:granite\", found \"stone\"",
        ),
        (
            "becomes = \"base:ston\"",
            "there is no material `base:ston`",
        ),
        (
            "becomes = \"engine:stone\"",
            "there is no material `engine:stone`",
        ),
        (
            "becomes = \"b:stone\"",
            "`b` is not one of the mods in `needs` or `optional`",
        ),
        (
            "becomes = \"becomes:x\"",
            "`becomes` is not one of the mods in `needs` or `optional`",
        ),
    ] {
        let name = field.split(' ').next().unwrap();
        let text = field.replacen(name, &format!("\"base:{name}\""), 1);
        let expected = format!("3: material.x.\"base:{name}\": {expected}");
        check(
            in_material(&format!("color = \"#000000\"\n{text}")),
            &[&expected],
        );
    }
    let long = "x".repeat(1001);
    let shown = "x".repeat(40);
    let expected = format!(
        "2: patch.material.\"base:stone\".\"base:note\": expected a text of at most 1000 characters, found \"{shown}...\""
    );
    let text = format!("[patch.material.\"base:stone\"]\n\"base:note\" = \"{long}\"");
    check(problems(&text), &[&expected]);
}

#[test]
fn a_property_that_cannot_be_used() {
    let with = |name: &str| in_material(&format!("color = \"#000000\"\n\"{name}\" = 1"));
    check(
        with("base:hard"),
        &["3: material.x.\"base:hard\": there is no property `base:hard`"],
    );
    check(
        with("other:hardness"),
        &[
            "3: material.x.\"other:hardness\": `other` is not one of the mods in `needs` or `optional`",
        ],
    );
    check(
        with("engine:color"),
        &["3: material.x.\"engine:color\": there is no property `engine:color`"],
    );
    check(
        with("a:hardness"),
        &["3: material.x.\"a:hardness\": there is no property `a:hardness`"],
    );
}

#[test]
fn a_broken_property() {
    let property = |text: &str| problems(&format!("[property.material.p]\n{text}"));
    let types = "expected one of `bool`, `integer`, `number`, `text`, `choice`, `material`";
    check(property(""), &["1: property.material.p: `type` is missing"]);
    let expected = format!("2: property.material.p.type: {types}, found \"float\"");
    check(property("type = \"float\"\nmin = \"x\""), &[&expected]);
    // Only state can have it.
    let expected = format!("2: property.material.p.type: {types}, found \"bytes\"");
    check(property("type = \"bytes\""), &[&expected]);
    check(
        property("type = \"bool\"\nmin = 0"),
        &["3: property.material.p.min: there is no such field here, only `default`, `type`"],
    );
    check(
        property("type = \"integer\"\nmin = 0.5\nmax = \"x\""),
        &[
            "3: property.material.p.min: expected a whole number, found 0.5",
            "4: property.material.p.max: expected a whole number, found \"x\"",
        ],
    );
    check(
        property("type = \"number\"\nmin = 2\nmax = 1"),
        &["4: property.material.p.max: it is lower than `min`"],
    );
    check(
        property("type = \"number\"\nmin = -inf"),
        &["3: property.material.p.min: expected a number, found -inf"],
    );
    check(
        property("type = \"integer\"\nmin = 1\ndefault = 0"),
        &["4: property.material.p.default: expected a whole number of at least 1, found 0"],
    );
    check(
        property("type = \"choice\""),
        &["1: property.material.p: `choices` is missing"],
    );
    let choices = "expected a list of different names from a-z, 0-9, and _";
    for (list, found) in [
        ("[]", "a list"),
        ("[\"a\", \"a\"]", "a list"),
        ("[\"a\", \"\"]", "a list"),
        ("[\"A\"]", "a list"),
        ("[1]", "a list"),
        ("\"a\"", "\"a\""),
    ] {
        let expected = format!("3: property.material.p.choices: {choices}, found {found}");
        check(
            property(&format!("type = \"choice\"\nchoices = {list}")),
            &[&expected],
        );
    }
    check(
        property("type = \"material\"\ndefault = \"magic:dust\""),
        &["3: property.material.p.default: a default cannot come from an optional mod"],
    );
    check(
        property("type = \"material\"\ndefault = \"a:dust\""),
        &["3: property.material.p.default: there is no material `a:dust`"],
    );
    check(
        problems("[property.material.P]\ntype = \"bool\""),
        &[
            "1: property.material.P: `a:P` contains 'P': only a-z, 0-9, and _ are allowed, and / after the colon",
        ],
    );
}

/// Otherwise, one mistake would hide among all that follows from it.
#[test]
fn whatever_uses_something_broken_is_not_reported() {
    check(
        problems(
            "[property.material.p]\ntype = \"float\"\n[material.x]\ncolor = 1\n\"a:p\" = 1\n[material.y]\ncolor = \"#000000\"\n\"base:becomes\" = \"a:x\"",
        ),
        &[
            "2: property.material.p.type: expected one of `bool`, `integer`, `number`, `text`, `choice`, `material`, found \"float\"",
            "4: material.x.color: expected a colour like \"#3c3c46\", found 1",
        ],
    );
}

#[test]
fn a_broken_patch() {
    let patch = |name: &str| {
        problems(&format!(
            "[material.x]\ncolor = \"#000000\"\n[patch.material.\"{name}\"]\nsolid = true"
        ))
    };
    check(
        patch("base:stnoe"),
        &["3: patch.material.\"base:stnoe\": there is no material `base:stnoe`"],
    );
    check(
        patch("a:x"),
        &[
            "3: patch.material.\"a:x\": this material belongs to the mod itself, so it can be changed where it is defined",
        ],
    );
    check(
        patch("b:x"),
        &["3: patch.material.\"b:x\": `b` is not one of the mods in `needs` or `optional`"],
    );
    check(
        patch("engine:air"),
        &["3: patch.material.\"engine:air\": air cannot be changed"],
    );
    check(
        patch("x"),
        &["3: patch.material.x: `x` has no namespace: write it like `heartstead:oak_log`"],
    );
    // Whether the other mod is there or not, a mistake is a mistake.
    for name in ["base:stone", "magic:dust"] {
        let text = format!("[patch.material.\"{name}\"]\nsolid = 1\n\"base:x\" = 1");
        check(
            problems(&text),
            &[
                &format!("2: patch.material.\"{name}\".solid: expected true or false, found 1"),
                &format!("3: patch.material.\"{name}\".\"base:x\": there is no property `base:x`"),
            ],
        );
    }
}

#[test]
fn a_broken_merge() {
    let merge = |line: &str| {
        problems(&format!(
            "[material]\nx.color = \"#000000\"\ny.color = \"#000000\"\n[merge.material]\n{line}"
        ))
    };
    check(
        merge("\"a:x\" = \"base:stnoe\""),
        &["5: merge.material.\"a:x\": there is no material `base:stnoe`"],
    );
    check(
        merge("\"base:stnoe\" = \"a:x\""),
        &["5: merge.material.\"base:stnoe\": there is no material `base:stnoe`"],
    );
    check(
        merge("\"b:x\" = \"a:x\"\n\"a:x\" = \"b:x\""),
        &[
            "5: merge.material.\"b:x\": `b` is not one of the mods in `needs` or `optional`",
            "6: merge.material.\"a:x\": `b` is not one of the mods in `needs` or `optional`",
        ],
    );
    check(
        merge("x = \"a:y\""),
        &["5: merge.material.x: `x` has no namespace: write it like `heartstead:oak_log`"],
    );
    check(
        merge("\"a:x\" = 1"),
        &[
            "5: merge.material.\"a:x\": expected the name of a material like \"some_mod:granite\", found 1",
        ],
    );
    for line in ["\"engine:air\" = \"a:x\"", "\"a:x\" = \"engine:air\""] {
        let field = line.split_once(" =").unwrap().0;
        let expected = format!("5: merge.material.{field}: air cannot be merged");
        check(merge(line), &[&expected]);
    }
    check(
        merge("\"a:x\" = \"a:x\""),
        &["5: merge.material.\"a:x\": this is merged into `a:x`, which leads back to it"],
    );
    // Once for the circle, and not for what only leads into it.
    check(
        merge("\"base:stone\" = \"a:x\"\n\"a:y\" = \"a:x\"\n\"a:x\" = \"a:y\""),
        &["7: merge.material.\"a:x\": this is merged into `a:y`, which leads back to it"],
    );
}

#[test]
fn a_broken_new_name() {
    let renamed = |line: &str| {
        problems(&format!(
            "[material]\nx.color = \"#000000\"\n[renamed.material]\n{line}"
        ))
    };
    check(
        renamed("y = \"z\""),
        &["4: renamed.material.y: there is no material `a:z`"],
    );
    check(
        renamed("x = \"x\""),
        &["4: renamed.material.x: there still is a material with this name"],
    );
    check(
        renamed("y = \"base:stone\""),
        &[
            "4: renamed.material.y: `a:base:stone` contains ':': only a-z, 0-9, and _ are allowed, and / after the colon",
        ],
    );
    check(
        renamed("Y = \"x\""),
        &[
            "4: renamed.material.Y: `a:Y` contains 'Y': only a-z, 0-9, and _ are allowed, and / after the colon",
        ],
    );
    check(
        renamed("y = 1"),
        &["4: renamed.material.y: expected the new name, like \"oak_log\", found 1"],
    );
    check(
        problems("[renamed.block]\nx = \"y\""),
        &["1: renamed.block: there is no such field here, only `material`"],
    );
    // Once for the circle, and not for what only leads into it.
    check(
        renamed("a = \"b\"\nb = \"c\"\nc = \"b\"\nd = \"x\""),
        &["5: renamed.material.b: this is now `a:c`, which leads back to it"],
    );
}

#[test]
fn the_same_thing_twice() {
    let first = "[material.x]\ncolor = \"#000000\"\n[property.material.p]\ntype = \"bool\"\n[state.voxel.s]\nversion = 1\n[patch.material.\"base:stone\"]\nsolid = false\n\"base:burns\" = true\n[merge.material]\n\"a:x\" = \"base:stone\"\n[renamed.material]\nold = \"x\"";
    let second = "[patch.material.\"base:stone\"]\n\"base:level\" = 3\n\"base:burns\" = true\n[state.item.s]\nversion = 1\n[state.voxel.s]\nversion = 1\n[property.material.p]\ntype = \"bool\"\n[material.x]\ncolor = \"#000000\"\n[merge.material]\n\"a:x\" = \"base:stone\"\n[renamed.material]\nold = \"x\"";
    let mut one = source("a", "[needs]\nbase = \"1\"", first);
    one.files.insert("data/y.toml".into(), second.into());
    let problems = Content::resolve(vec![source("base", "", BASE), one]).unwrap_err();
    let expected = [
        "mods/a/data/y.toml:3: patch.material.\"base:stone\".\"base:burns\": the same mod sets this in mods/a/data/x.toml:9",
        "mods/a/data/y.toml:6: state.voxel.s: this is already defined in mods/a/data/x.toml:5",
        "mods/a/data/y.toml:8: property.material.p: this is already defined in mods/a/data/x.toml:3",
        "mods/a/data/y.toml:10: material.x: this is already defined in mods/a/data/x.toml:1",
        "mods/a/data/y.toml:13: merge.material.\"a:x\": the same mod sets this in mods/a/data/x.toml:11",
        "mods/a/data/y.toml:15: renamed.material.old: this is already defined in mods/a/data/x.toml:13",
    ];
    assert_eq!(problems.to_string().lines().collect::<Vec<_>>(), expected);
}

#[test]
fn broken_state() {
    check(
        problems("[state.block.x]\nversion = 1"),
        &[
            "1: state.block: there is no such field here, only `entity`, `item`, `object`, `player`, `voxel`, `world`",
        ],
    );
    let state = |text: &str| problems(&format!("[state.player.s]\n{text}"));
    check(state(""), &["1: state.player.s: `version` is missing"]);
    check(
        state("version = 0"),
        &["2: state.player.s.version: expected a whole number from 1 to 4294967295, found 0"],
    );
    check(
        state("version = 1\nx = 1"),
        &["3: state.player.s.x: there is no such field here, only `fields`, `version`"],
    );
    let field = |text: &str| state(&format!("version = 1\n[state.player.s.fields.f]\n{text}"));
    let path = "state.player.s.fields.f";
    check(
        field("type = \"bool\""),
        &[
            &format!("3: {path}: `default` is missing"),
            &format!("3: {path}: `visible` is missing"),
        ],
    );
    check(
        field("type = \"bool\"\ndefault = 0\nvisible = \"all\""),
        &[
            &format!("5: {path}.default: expected true or false, found 0"),
            &format!(
                "6: {path}.visible: expected one of `everyone`, `owner`, `server`, found \"all\""
            ),
        ],
    );
    check(
        field("type = \"bytes\"\ndefault = 1\nvisible = \"everyone\""),
        &[
            &format!("5: {path}.default: there is no such field here, only `type`"),
            &format!("6: {path}.visible: there is no such field here, only `type`"),
        ],
    );
    check(
        field("type = \"blob\""),
        &[&format!(
            "4: {path}.type: expected one of `bool`, `integer`, `number`, `text`, `choice`, `material`, `bytes`, found \"blob\""
        )],
    );
    check(
        state("version = 1\nfields.F = { type = \"bytes\" }"),
        &[
            "3: state.player.s.fields.F: the name of a field has 1 to 64 characters from a-z, 0-9, and _",
        ],
    );
    for owner in ["voxel", "world"] {
        let text = format!(
            "[state.{owner}.s]\nversion = 1\nfields.f = {{ type = \"bool\", default = true, visible = \"owner\" }}"
        );
        let expected = format!(
            "3: state.{owner}.s.fields.f.visible: nobody owns this, so it can only be `everyone` or `server`"
        );
        check(problems(&text), &[&expected]);
    }
}

#[test]
fn a_world_has_a_limited_number_of_materials() {
    let resolve = |count: usize| -> Result<Content, Problems> {
        let one = |n| format!("[material.m{n}]\ncolor = \"#000000\"\n");
        let text: String = (0..count).map(one).collect();
        Content::resolve(vec![source("a", "", &text)])
    };
    let content = resolve(65_535).unwrap();
    assert_eq!(content.material_count(), 65_536);
    let last = content.find("a:m9999").expect("the last one by name");
    assert_eq!(last.0, u16::MAX);
    assert_eq!(content.name(last).as_str(), "a:m9999");
    assert_eq!(
        resolve(65_536).unwrap_err().to_string(),
        "all mods: there are 65536 materials, but a world can only have 65535"
    );
}

/// Whatever happens to a file, there is a message about a line that exists.
#[test]
fn damage_never_crashes() {
    const PIECES: &[&str] = &[
        "\"",
        "'",
        "[",
        "]",
        "[[",
        "]]",
        "{",
        "}",
        "=",
        ".",
        ",",
        "\n",
        "#",
        "-",
        "0x",
        "1e999",
        "nan",
        "\"\"\"",
        "\\",
        "é",
        "\u{1f98a}",
        "\0",
        "\r",
        "a:x",
        "base:",
        ":",
        "type",
        "default",
        "[material.x]",
        "1979-05-27",
    ];
    let data = r##"
[property.material.weight]
type = "number"
min = 0.5
default = 2.5
[property.material.kind]
type = "choice"
choices = ["soft", "hard"]
[material]
"x/y" = { color = "#102030", "a:weight" = 7, "base:becomes" = "a:z" }
[material.z]
color = '#ffffff'
solid = false
"a:kind" = "soft"
"base:note" = """two
lines"""
[patch.material."base:stone"]
"base:hardness" = 0x7
[patch.material."magic:dust"]
"magic:x" = [1, 2, { x = 1 }]
[merge.material]
"a:z" = "a:x/y"
[renamed.material]
"x/old" = "x/y"
[state.voxel.heat]
version = 1
fields.value = { type = "integer", default = 0, visible = "everyone" }
fields.raw.type = "bytes"
"##;
    let uses = "[needs]\nbase = \"1\"\n[optional]\nmagic = \"1\"\n";
    let whole = [source("base", "", BASE), source("a", uses, data)];
    Content::resolve(whole.to_vec()).expect("nothing is broken yet");
    let mut rng = Rng::new(Seed(1));
    let mut broken = 0;
    for _ in 0..20_000 {
        let mut sources = whole.to_vec();
        let source = &mut sources[1 - (rng.below(8) / 7) as usize];
        let file = ["mod.toml", "data/x.toml"][(rng.below(4) != 0) as usize];
        let text = source.files.get_mut(file).unwrap();
        for _ in 0..=rng.below(3) {
            let mut place = || loop {
                let at = rng.below(text.len() as u32 + 1) as usize;
                if text.is_char_boundary(at) {
                    return at;
                }
            };
            let (a, b) = (place(), place());
            let range = a.min(b)..a.max(b).min(a.min(b) + 30);
            if !text.is_char_boundary(range.end) {
                continue;
            }
            match rng.below(3) {
                0 => text.replace_range(range, ""),
                1 => text.insert_str(a, PIECES[rng.below(PIECES.len() as u32) as usize]),
                _ => {
                    let piece = text[range].to_owned();
                    text.insert_str(a, &piece);
                }
            }
        }
        let Err(problems) = Content::resolve(sources.clone()) else {
            continue;
        };
        broken += 1;
        for problem in &problems.list {
            let files = sources.iter().flat_map(|source| {
                let path = |(path, text)| (format!("{}/{path}", source.folder), text);
                source.files.iter().map(path)
            });
            let (_, text) = files
                .into_iter()
                .find(|(path, _)| *path == problem.file)
                .expect("the file exists");
            let lines = text.matches('\n').count() + 1;
            assert!(
                problem.line.is_none_or(|line| (1..=lines).contains(&line)),
                "{problem}"
            );
            assert!(!problem.message.is_empty());
        }
    }
    assert!(broken > 10_000, "{broken}");
}

/// The fields of players that fit to each other, except for these.
fn player_with(other: &[(&str, &str)]) -> String {
    let fields = [
        ("width", "0.625"),
        ("height", "1.75"),
        ("crouched_height", "1.25"),
        ("eyes", "1.625"),
        ("speed", "5"),
        ("sprint_speed", "8"),
        ("crouch_speed", "2"),
        ("ground_acceleration", "60"),
        ("air_acceleration", "12"),
        ("gravity", "28"),
        ("jump_speed", "8.4"),
        ("max_fall", "60"),
        ("step", "0.5625"),
        ("mantle", "1.6875"),
        ("mantle_speed", "4.5"),
        ("reach", "5"),
    ];
    let line = |(name, value)| {
        let other = other.iter().find(|(other, _)| *other == name);
        format!("{name} = {}\n", other.map_or(value, |(_, value)| *value))
    };
    "[player]\n".to_owned() + &fields.map(line).concat()
}

#[test]
fn broken_players() {
    assert_eq!(
        problems("[player]\nspeed = 5\nweight = 3")[0]
            .split_once(", only")
            .unwrap()
            .0,
        "3: player.weight: there is no such field here"
    );
    check(
        problems("player = 7"),
        &["1: player: expected a table, found 7"],
    );
    let size = "expected a size of up to 4 m, in steps of 1/1024 m";
    let length = "expected a length from 0 to 4 m";
    let speed = "expected a speed from 0 to 100 m/s";
    let acceleration = "expected an acceleration from 0 to 10000 m/s²";
    for (line, name, value, expected) in [
        (2, "width", "0.3", size),
        (3, "height", "0", size),
        (3, "height", "4.5", size),
        (4, "crouched_height", "\"low\"", size),
        (5, "eyes", "-1", length),
        (6, "speed", "101", speed),
        (7, "sprint_speed", "-1", speed),
        (9, "ground_acceleration", "20_000", acceleration),
        (11, "gravity", "-28.0", acceleration),
        (13, "max_fall", "100.5", speed),
        (14, "step", "5", length),
        (
            16,
            "mantle_speed",
            "0",
            "expected a speed of more than 0 and up to 100 m/s",
        ),
        (17, "reach", "1001", "expected a length from 0 to 1000 m"),
    ] {
        let start = format!("{line}: player.{name}: {expected}, found ");
        let problems = problems(&player_with(&[(name, value)]));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with(&start), "{problems:?}");
    }
    // Every value is possible, but not together.
    check(
        problems(&player_with(&[("crouched_height", "2")])),
        &["4: player.crouched_height: nobody can be higher while crouching than while standing"],
    );
    let eyes = "player.eyes: the eyes have to be inside the body, also while crouching";
    check(
        problems(&player_with(&[("eyes", "1.8")])),
        &[&format!("5: {eyes}")],
    );
    check(
        problems(&player_with(&[("eyes", "0.4")])),
        &[&format!("5: {eyes}")],
    );
    // A table can only stand in a file once, but a mod has several files.
    let mut twice = source("a", "", "[player]\nspeed = 5\nreach = 1");
    let other = "[player]\nreach = 2".to_owned();
    twice.files.insert("data/y.toml".to_owned(), other);
    let problems = Content::resolve(vec![twice]).unwrap_err();
    assert_eq!(
        problems.to_string(),
        "mods/a/data/y.toml:2: player.reach: the same mod sets this in mods/a/data/x.toml:3"
    );
}
