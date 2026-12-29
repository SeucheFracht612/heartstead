//! Reading the files of all mods.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{MAIN_SEPARATOR_STR, Path, PathBuf},
};

use crate::problem::{Problems, Report};

const MAX_MODS: usize = 1000;
/// Files per mod.
const MAX_FILES: usize = 10_000;
/// How many folders can be inside each other, below `data`.
const MAX_DEPTH: usize = 16;
/// Bytes per file.
const MAX_FILE: u64 = 4 << 20;
/// Bytes of all files of all mods.
const MAX_TOTAL: u64 = 256 << 20;

pub(crate) const MANIFEST: &str = "mod.toml";
const DATA: &str = "data";

/// The files of one mod.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Source {
    /// Only for messages.
    pub folder: String,
    /// The content of `mod.toml`, and of everything below `data`. Their paths start in the folder
    /// of the mod and use `/`.
    pub files: BTreeMap<String, String>,
}

/// Reads all mods in these folders. Each folder in one of them is a mod.
pub fn read(folders: &[PathBuf]) -> Result<Vec<Source>, Problems> {
    let mut reader = Reader {
        report: Report::default(),
        total: 0,
    };
    let mut mods = vec![];
    for folder in folders {
        for (name, path) in reader.entries(folder) {
            if !path.is_dir() {
                continue;
            }
            if mods.len() == MAX_MODS {
                let message = format!("there are more than {MAX_MODS} mods");
                reader.report.about(&shown(folder), message);
                break;
            }
            let mut source = Source {
                folder: format!("{}/{name}", shown(folder).trim_end_matches('/')),
                files: BTreeMap::new(),
            };
            reader.read_mod(&path, &mut source);
            mods.push(source);
        }
    }
    reader.report.check()?;
    Ok(mods)
}

/// As somebody would type it on any system.
fn shown(path: &Path) -> String {
    path.to_string_lossy().replace(MAIN_SEPARATOR_STR, "/")
}

struct Reader {
    report: Report,
    /// Bytes that have been read so far.
    total: u64,
}

impl Reader {
    /// Everything in a folder that is not hidden, by name.
    fn entries(&self, folder: &Path) -> BTreeMap<String, PathBuf> {
        let list = || -> io::Result<Vec<_>> { fs::read_dir(folder)?.collect() };
        let list = list().unwrap_or_else(|error| {
            (self.report).about(
                &shown(folder),
                format!("the folder cannot be read: {error}"),
            );
            vec![]
        });
        let mut entries = BTreeMap::new();
        for entry in list {
            match entry.file_name().into_string() {
                Ok(name) if name.starts_with('.') => {}
                Ok(name) => _ = entries.insert(name, entry.path()),
                Err(_) => (self.report).about(&shown(&entry.path()), "the name is not Unicode"),
            }
        }
        entries
    }

    fn read_mod(&mut self, folder: &Path, source: &mut Source) {
        let manifest = folder.join(MANIFEST);
        if !manifest.is_file() {
            let message = format!("this is not a mod, because it has no {MANIFEST}");
            self.report.about(&source.folder, message);
            return;
        }
        self.read_file(&manifest, MANIFEST.to_owned(), source);
        let data = folder.join(DATA);
        if data.exists() {
            self.read_data(&data, DATA, 0, source);
        }
    }

    fn read_data(&mut self, folder: &Path, name: &str, depth: usize, source: &mut Source) {
        for (inner, path) in self.entries(folder) {
            let name = format!("{name}/{inner}");
            let problem = if path.is_dir() {
                if depth < MAX_DEPTH {
                    self.read_data(&path, &name, depth + 1, source);
                    continue;
                }
                format!("more than {MAX_DEPTH} folders inside each other")
            } else if !name.ends_with(".toml") {
                format!("only files that end in .toml belong into `{DATA}`")
            } else if source.files.len() > MAX_FILES {
                format!("the mod has more than {MAX_FILES} files")
            } else {
                self.read_file(&path, name, source);
                continue;
            };
            let file = format!("{}/{name}", source.folder);
            self.report.about(&file, problem);
            if source.files.len() > MAX_FILES {
                return;
            }
        }
    }

    fn read_file(&mut self, path: &Path, name: String, source: &mut Source) {
        if self.total > MAX_TOTAL {
            // This has been reported, and reading on could take forever.
            return;
        }
        let mut bytes = vec![];
        let read =
            File::open(path).and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut bytes));
        self.total += bytes.len() as u64;
        let problem = match (read, String::from_utf8(bytes)) {
            (Err(error), _) => format!("the file cannot be read: {error}"),
            (Ok(_), _) if self.total > MAX_TOTAL => {
                format!("all mods together have more than {} MiB", MAX_TOTAL >> 20)
            }
            (Ok(length), _) if length as u64 > MAX_FILE => {
                format!("the file has more than {} MiB", MAX_FILE >> 20)
            }
            (Ok(_), Err(_)) => "the file is not UTF-8 text".to_owned(),
            (Ok(_), Ok(text)) => {
                source.files.insert(name, text);
                return;
            }
        };
        let file = format!("{}/{name}", source.folder);
        self.report.about(&file, problem);
    }
}
