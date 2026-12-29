//! What a mod says about itself in `mod.toml`.

use std::collections::BTreeMap;

use semver::{Version, VersionReq};

use crate::{
    content::Mod,
    fields::{Fields, File, Node},
    problem::{Problem, Report},
    source::{MANIFEST, Source},
};

const MAX_ID: usize = 32;
/// Characters.
const MAX_TITLE: usize = 64;
/// Things that belong to no mod may get this name one day.
pub(crate) const ENGINE: &str = "engine";

pub(crate) struct Manifest {
    pub id: String,
    pub name: String,
    pub version: Version,
    /// The other mods that this one knows.
    pub uses: BTreeMap<String, Use>,
    /// The file that says so, for messages.
    pub file: String,
    pub source: Source,
}

/// How one mod relies on another one.
pub(crate) struct Use {
    pub versions: VersionReq,
    /// Whether it can do without it.
    pub optional: bool,
    pub line: usize,
    pub field: String,
}

impl Use {
    pub fn report(&self, by: &Manifest, report: &Report, message: String) {
        report.add(Problem {
            file: by.file.clone(),
            line: Some(self.line),
            field: self.field.clone(),
            message,
        });
    }
}

impl Manifest {
    /// `None` if there are problems with it.
    pub fn read(source: Source, report: &Report) -> Option<Self> {
        let path = format!("{}/{MANIFEST}", source.folder);
        let Some(text) = source.files.get(MANIFEST) else {
            report.about(&path, "the file is missing");
            return None;
        };
        let file = File::new(path.as_str().into(), text, report);
        let table = file.parse()?;
        let mut fields = Fields::of(&file, &table);
        let id = fields.need("id").and_then(|node| id(&node));
        let name = fields.need("name").and_then(|node| {
            let fits = |name: &&str| (1..=MAX_TITLE).contains(&name.chars().count());
            let what = format!("1 to {MAX_TITLE} characters");
            node.expect(&what, node.text().filter(fits))
        });
        let version = fields.need("version").and_then(|node| {
            let version = node.text().and_then(|text| Version::parse(text).ok());
            node.expect("a version like \"1.2.0\"", version)
        });
        let mut uses = BTreeMap::new();
        for (list, optional) in [("needs", false), ("optional", true)] {
            let Some(list) = fields.get(list).and_then(|node| node.table()) else {
                continue;
            };
            for (other, node) in list.all() {
                let what = "a range of versions like \"1.2\" or \">=1.2, <1.5\"";
                let versions = node.text().and_then(|text| VersionReq::parse(text).ok());
                let Some(versions) = node.expect(what, versions) else {
                    continue;
                };
                if uses.contains_key(other) {
                    node.report("a mod is either needed or optional, not both");
                }
                let one = Use {
                    versions,
                    optional,
                    line: node.line,
                    field: node.field,
                };
                uses.insert(other.to_owned(), one);
            }
        }
        fields.finish();
        Some(Self {
            id: id?,
            name: name?.to_owned(),
            version: version?,
            uses,
            file: path,
            source,
        })
    }
}

impl Manifest {
    /// What stays of it once the order is known.
    pub fn split(self) -> (Mod, Source) {
        let uses = |optional: bool| {
            let uses = self
                .uses
                .iter()
                .filter(move |(_, one)| one.optional == optional);
            uses.map(|(id, _)| id.clone()).collect()
        };
        let one = Mod {
            needs: uses(false),
            optional: uses(true),
            id: self.id,
            name: self.name,
            version: self.version,
            folder: self.source.folder.clone(),
            code: self.source.code.clone(),
            world: self.source.world.clone(),
        };
        (one, self.source)
    }
}

fn id(node: &Node<'_>) -> Option<String> {
    let what = format!("an ID of 1 to {MAX_ID} characters from a-z, 0-9, and _");
    let id = node.expect(&what, node.text().filter(|id| is_plain(id, MAX_ID)))?;
    if id == ENGINE {
        node.report("this ID is reserved");
        return None;
    }
    Some(id.to_owned())
}

/// Whether this has only characters that are allowed in every part of a name, and not too many.
pub(crate) fn is_plain(text: &str, longest: usize) -> bool {
    let fits = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_');
    (1..=longest).contains(&text.len()) && text.chars().all(fits)
}
