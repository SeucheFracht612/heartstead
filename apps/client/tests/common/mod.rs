//! A world and its mods in a folder of their own.

#![allow(dead_code, reason = "not every test needs everything")]

use std::{
    fs,
    path::{Path, PathBuf},
    process,
    sync::LazyLock,
};

use client::world::Start;

/// The folders of the sandbox, and of a mod that makes land as well.
static MODS: LazyLock<[PathBuf; 2]> = LazyLock::new(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folders = ["mods", "sdk/tests/mods"].map(|folder| root.join(folder));
    for folder in &folders {
        xtask::build_mods(folder).unwrap();
    }
    [folders[0].join("sandbox"), folders[1].join("lands")]
});

/// Mods and a world of its own for a test, which are gone in the end.
pub struct Place(pub PathBuf);

impl Place {
    pub fn new(name: &str) -> Self {
        let name = format!("{name}-{}", process::id());
        let new = Self(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name));
        // An older process with the same number may have crashed.
        let _ = fs::remove_dir_all(&new.0);
        for folder in &*MODS {
            new.install(folder);
        }
        new
    }

    /// Everything that the game needs, and none of the sources.
    fn install(&self, from: &Path) {
        let to = self.a_mod(from.file_name().unwrap().to_str().unwrap());
        fs::create_dir_all(to.join("data")).unwrap();
        for entry in fs::read_dir(from.join("data")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), to.join("data").join(entry.file_name())).unwrap();
        }
        for file in ["mod.toml", "server.wasm", "world.wasm"] {
            if from.join(file).exists() {
                fs::copy(from.join(file), to.join(file)).unwrap();
            }
        }
    }

    /// Adds a mod that is nothing but this manifest.
    pub fn write_mod(&self, id: &str, more: &str) {
        fs::create_dir_all(self.a_mod(id)).unwrap();
        let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{more}");
        fs::write(self.a_mod(id).join("mod.toml"), manifest).unwrap();
    }

    pub fn a_mod(&self, id: &str) -> PathBuf {
        self.0.join("mods").join(id)
    }

    pub fn world(&self) -> PathBuf {
        self.0.join("world")
    }

    pub fn start(&self) -> Start {
        Start {
            mods: vec![self.0.join("mods")],
            world: Some(self.world()),
            ..Start::default()
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // Only temporary files.
        _ = fs::remove_dir_all(&self.0);
    }
}
