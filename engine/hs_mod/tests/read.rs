//! Reading folders from the disk, with everything that can be wrong with them.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use hs_mod::{Source, read};

/// A folder that disappears in the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("hs_mod-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn read(&self) -> Result<Vec<Source>, Vec<String>> {
        let folder = shown(&self.0);
        read(std::slice::from_ref(&self.0)).map_err(|problems| {
            let text = problems.to_string().replace(&folder, "mods");
            text.lines().map(str::to_owned).collect()
        })
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Whatever stays behind is in a folder for temporary things.
        _ = fs::remove_dir_all(&self.0);
    }
}

fn shown(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

#[test]
fn every_folder_is_a_mod() {
    let folder = Folder::new();
    folder.write("b/mod.toml", "id = 1");
    folder.write("a/mod.toml", "id = 2");
    folder.write("a/data/deep/down/x.toml", "x = 1");
    folder.write("a/data/y.toml", "y = \"ü\"");
    // All of this does not matter.
    folder.write("a/data/.hidden", "?");
    folder.write("a/readme.md", "?");
    folder.write("a/sounds/x.ogg", [0xff]);
    folder.write(".git/config", "?");
    folder.write("notes.txt", "?");
    let sources = folder.read().unwrap();
    let path = shown(&folder.0);
    let folders: Vec<_> = sources.iter().map(|source| &source.folder).collect();
    assert_eq!(folders, [&format!("{path}/a"), &format!("{path}/b")]);
    let files: Vec<_> = sources[0].files.iter().collect();
    let expected = [
        ("data/deep/down/x.toml", "x = 1"),
        ("data/y.toml", "y = \"ü\""),
        ("mod.toml", "id = 2"),
    ];
    let expected = expected.map(|(path, text)| (path.to_owned(), text.to_owned()));
    assert!(
        files
            .into_iter()
            .eq(expected.iter().map(|(path, text)| (path, text)))
    );
    assert_eq!(sources[1].files.len(), 1);
}

#[test]
fn several_folders_can_be_read_together() {
    let (one, two) = (Folder::new(), Folder::new());
    one.write("a/mod.toml", "");
    two.write("a/mod.toml", "");
    let sources = read(&[one.0.clone(), two.0.clone()]).unwrap();
    let folders: Vec<_> = sources.iter().map(|source| source.folder.clone()).collect();
    assert_eq!(
        folders,
        [&one, &two].map(|folder| format!("{}/a", shown(&folder.0)))
    );
}

#[test]
fn whatever_cannot_be_read_is_explained() {
    let folder = Folder::new();
    folder.write("a/mod.toml", "");
    folder.write("a/data/x.tmol", "");
    folder.write("a/data/latin.toml", [b'x', 0xfc]);
    folder.write("a/data/large.toml", vec![b' '; (4 << 20) + 1]);
    folder.write("a/data/fits.toml", vec![b' '; 4 << 20]);
    let deep = "x/".repeat(17);
    folder.write(&format!("a/data/{deep}x.toml"), "");
    folder.write("b/data/x.toml", "");
    let mut expected = vec![
        "mods/a/data/large.toml: the file has more than 4 MiB".to_owned(),
        "mods/a/data/latin.toml: the file is not UTF-8 text".to_owned(),
        "mods/a/data/x.tmol: only files that end in .toml belong into `data`".to_owned(),
        format!(
            "mods/a/data/{}: more than 16 folders inside each other",
            deep.trim_end_matches('/')
        ),
        "mods/b: this is not a mod, because it has no mod.toml".to_owned(),
    ];
    expected.sort();
    assert_eq!(folder.read().unwrap_err(), expected);

    let missing = folder.0.join("nothing");
    let problems = read(&[missing]).unwrap_err();
    assert_eq!(problems.list.len(), 1);
    assert!(
        problems
            .to_string()
            .contains("/nothing: the folder cannot be read: ")
    );
}

#[test]
fn a_mod_cannot_have_endless_files() {
    let folder = Folder::new();
    folder.write("a/mod.toml", "");
    (0..10_001).for_each(|n| folder.write(&format!("a/data/{n}.toml"), ""));
    let expected = ["mods/a/data/9999.toml: the mod has more than 10000 files"];
    assert_eq!(folder.read().unwrap_err(), expected);
    fs::remove_file(folder.0.join("a/data/9999.toml")).unwrap();
    assert_eq!(folder.read().unwrap()[0].files.len(), 10_001);
}
