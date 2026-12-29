//! Notices when somebody edits a mod.

use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::source::{
    BUILT_CODE, BUILT_WORLD, CODE, DATA, MANIFEST, MAX_DEPTH, MAX_FILES, MAX_MODS, WORLD,
};

/// Looks different as soon as anything changes that [`read`](crate::read) reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp(Vec<File>);

/// Its path, how large it is, and when it was written.
type File = (PathBuf, u64, Option<SystemTime>);

/// The state of all mods in these folders. Reads no files, so this can be done again and again.
/// Whatever cannot be read is missing, because loading the mods says what is wrong with it.
pub fn stamp(folders: &[PathBuf]) -> Stamp {
    let mut all = vec![];
    for folder in folders {
        for one in entries(folder).take(MAX_MODS + 1) {
            let mut files = vec![];
            add(one.join(MANIFEST), &mut files);
            for (code, built) in [(CODE, BUILT_CODE), (WORLD, BUILT_WORLD)] {
                add(one.join(built), &mut files);
                if one.join(code).is_dir() {
                    // What is inside only matters once it has been built.
                    files.push((one.join(code), 0, None));
                }
            }
            add_all(&one.join(DATA), 0, &mut files);
            all.append(&mut files);
        }
    }
    all.sort();
    Stamp(all)
}

fn entries(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path())
}

fn add(path: PathBuf, files: &mut Vec<File>) {
    if let Ok(about) = fs::metadata(&path) {
        files.push((path, about.len(), about.modified().ok()));
    }
}

fn add_all(folder: &Path, depth: usize, files: &mut Vec<File>) {
    for path in entries(folder) {
        // Reading them fails, so the rest does not matter.
        if files.len() > MAX_FILES || depth > MAX_DEPTH {
            return;
        }
        match path.is_dir() {
            true => add_all(&path, depth + 1, files),
            false => add(path, files),
        }
    }
}
