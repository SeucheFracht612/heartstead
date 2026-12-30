//! Starts the game, and builds the code of mods again whenever somebody saves it.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, SystemTime},
};

use crate::{build_mods, mods::PARTS};

/// How often to look for saved files.
const CHECK_TIME: Duration = Duration::from_millis(300);

/// Builds all mods and plays until the game ends. Returns whether it ended well. The game gets
/// these arguments.
///
/// It notices new code by itself. While the code has mistakes, it keeps the version from before.
pub fn play(args: &[String]) -> Result<bool, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    // Whatever mods are made of.
    let sources = ["mods", "sdk", "wit"].map(|folder| root.join(folder));
    let mut built = sources_in(&sources);
    build_mods(&root.join("mods"))?;
    let mut game = Command::new(env!("CARGO"))
        .args(["run", "--release", "--package", "client", "--"])
        .args(args)
        .spawn()
        .map_err(|error| format!("cannot start Cargo: {error}"))?;
    loop {
        let end = game.try_wait();
        if let Some(status) = end.map_err(|error| format!("lost the game: {error}"))? {
            return Ok(status.success());
        }
        thread::sleep(CHECK_TIME);
        let now = sources_in(&sources);
        if now == built {
            continue;
        }
        built = now;
        match build_mods(&root.join("mods")) {
            Ok(()) => println!("The mods are built."),
            Err(error) => println!("The game goes on with the code from before: {error}"),
        }
    }
}

/// Its path, how large it is, and when it was written.
type File = (PathBuf, u64, Option<SystemTime>);

/// All files in these folders that code can be made of. What the game reads itself, and what was
/// built, is left out.
fn sources_in(folders: &[PathBuf]) -> Vec<File> {
    let mut files = vec![];
    let mut waiting = folders.to_vec();
    while let Some(folder) = waiting.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(about) = entry.metadata() else {
                continue;
            };
            let is_built = PARTS.iter().any(|(_, built)| name.starts_with(built));
            let is_other = name.starts_with('.') || is_built;
            match about.is_dir() {
                _ if is_other => {}
                true if ["data", "target"].contains(&name.as_str()) => {}
                true => waiting.push(entry.path()),
                false => files.push((entry.path(), about.len(), about.modified().ok())),
            }
        }
    }
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use std::process;

    use super::*;

    #[test]
    fn only_saved_code_is_built_again() {
        let folder = std::env::temp_dir().join(format!("heartstead-play-{}", process::id()));
        // An older process with the same number may have crashed.
        let _ = fs::remove_dir_all(&folder);
        let write = |path: &str, content: &str| {
            let path = folder.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        };
        write("a/code/src/lib.rs", "1");
        let mut before = sources_in(std::slice::from_ref(&folder));
        assert_eq!(before.len(), 1);
        for (path, content, matters) in [
            ("a/code/src/lib.rs", "12", true),
            ("a/code/src/new.rs", "", true),
            ("b/code/Cargo.toml", "", true),
            ("a/data/materials.toml", "", false),
            ("a/server.wasm", "", false),
            ("a/server.wasm.12", "", false),
            ("a/world/src/lib.rs", "", true),
            ("a/world.wasm", "", false),
            ("a/code/target/debug/x", "", false),
            ("a/code/src/.lib.rs.swp", "", false),
        ] {
            write(path, content);
            let after = sources_in(std::slice::from_ref(&folder));
            assert_eq!(before != after, matters, "{path}");
            before = after;
        }
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(sources_in(&[folder]), []);
    }
}
