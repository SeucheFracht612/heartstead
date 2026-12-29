//! What `--check` says about mods without mistakes.

use std::fmt::Write;

use hs_mod::Content;

/// Lists materials that probably exist twice, with everything needed to merge them.
pub fn text(content: &Content) -> String {
    let (mods, materials) = (content.mods().len(), content.material_count() - 1);
    let mut text = format!("{mods} mods with {materials} materials, and no mistakes.\n");
    let duplicates = content.duplicates();
    if duplicates.is_empty() {
        return text;
    }
    text += "\nSeveral mods have materials with the same name. If they are meant to be the same, \
             merge them in a mod that has all of these mods in `needs` or `optional`:\n\n\
             [merge.material]\n";
    for (name, into) in duplicates {
        writeln!(text, "\"{name}\" = \"{into}\"").expect("writing to a text never fails");
    }
    text
}

#[cfg(test)]
mod tests {
    use hs_mod::Source;

    use super::*;

    fn content(mods: &[(&str, &str, &str)]) -> Content {
        let sources = mods.iter().map(|(id, uses, data)| {
            let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{uses}");
            Source {
                folder: format!("mods/{id}"),
                files: [("mod.toml", manifest.as_str()), ("data/x.toml", data)]
                    .map(|(path, text)| (path.into(), text.into()))
                    .into(),
                ..Source::default()
            }
        });
        Content::resolve(sources.collect()).unwrap()
    }

    #[test]
    fn following_the_advice_helps() {
        let copper = "[material.copper]\ncolor = \"#ff8040\"";
        let mut mods = vec![("base", "", copper), ("tools", "", copper)];
        let before = text(&content(&mods));
        assert!(before.starts_with("2 mods with 2 materials, and no mistakes.\n"));
        let (_, advice) = before.split_once("optional`:\n\n").unwrap();
        assert_eq!(
            advice,
            "[merge.material]\n\"tools:copper\" = \"base:copper\"\n"
        );
        mods.push(("pack", "[needs]\nbase = \"1\"\ntools = \"1\"", advice));
        let after = text(&content(&mods));
        assert_eq!(after, "3 mods with 1 materials, and no mistakes.\n");
    }
}
