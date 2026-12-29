//! Reading the files of all mods.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{MAIN_SEPARATOR_STR, Path, PathBuf},
    sync::Arc,
};

use crate::problem::{Problems, Report};

pub(crate) const MAX_MODS: usize = 1000;
/// Files per mod.
pub(crate) const MAX_FILES: usize = 10_000;
/// How many folders can be inside each other, below `data`.
pub(crate) const MAX_DEPTH: usize = 16;
/// Bytes per file.
const MAX_FILE: u64 = 4 << 20;
/// Bytes of each file with code of a mod.
const MAX_CODE: u64 = 32 << 20;
/// Bytes of all files of all mods.
const MAX_TOTAL: u64 = 256 << 20;

pub(crate) const MANIFEST: &str = "mod.toml";
pub(crate) const DATA: &str = "data";
/// The code of a mod as its author wrote it, and what was built from it.
pub(crate) const CODE: &str = "code";
pub(crate) const BUILT_CODE: &str = "server.wasm";
/// The same for the code that makes the world.
pub(crate) const WORLD: &str = "world";
pub(crate) const BUILT_WORLD: &str = "world.wasm";

/// The files of one mod.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Source {
    /// Only for messages.
    pub folder: String,
    /// The content of `mod.toml`, and of everything below `data`. Their paths start in the folder
    /// of the mod and use `/`.
    pub files: BTreeMap<String, String>,
    /// What runs while somebody plays.
    pub code: Module,
    /// What makes the world.
    pub world: Module,
}

/// Code of a mod.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Module {
    #[default]
    None,
    /// It is there, but nobody has built it.
    NotBuilt,
    /// What stands in the file. Nobody has checked it yet.
    Built(Arc<[u8]>),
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
                ..Source::default()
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
        source.code = self.read_module(folder, CODE, BUILT_CODE, source);
        source.world = self.read_module(folder, WORLD, BUILT_WORLD, source);
    }

    fn read_module(&mut self, folder: &Path, code: &str, built: &str, source: &Source) -> Module {
        let file = folder.join(built);
        if file.exists() {
            let bytes = self.read_bytes(&file, built, MAX_CODE, source);
            return bytes.map_or(Module::None, |bytes| Module::Built(bytes.into()));
        }
        match folder.join(code).exists() {
            true => Module::NotBuilt,
            false => Module::None,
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
        let Some(bytes) = self.read_bytes(path, &name, MAX_FILE, source) else {
            return;
        };
        match String::from_utf8(bytes) {
            Ok(text) => _ = source.files.insert(name, text),
            Err(_) => {
                let file = format!("{}/{name}", source.folder);
                self.report.about(&file, "the file is not UTF-8 text");
            }
        }
    }

    /// Reports it if this is not possible.
    fn read_bytes(
        &mut self,
        path: &Path,
        name: &str,
        max: u64,
        source: &Source,
    ) -> Option<Vec<u8>> {
        if self.total > MAX_TOTAL {
            // This has been reported, and reading on could take forever.
            return None;
        }
        let mut bytes = vec![];
        let read = File::open(path).and_then(|file| file.take(max + 1).read_to_end(&mut bytes));
        self.total += bytes.len() as u64;
        let problem = match read {
            Err(error) => format!("the file cannot be read: {error}"),
            Ok(_) if self.total > MAX_TOTAL => {
                format!("all mods together have more than {} MiB", MAX_TOTAL >> 20)
            }
            Ok(length) if length as u64 > max => {
                format!("the file has more than {} MiB", max >> 20)
            }
            Ok(_) => return Some(bytes),
        };
        let file = format!("{}/{name}", source.folder);
        self.report.about(&file, problem);
        None
    }
}
