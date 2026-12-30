//! Reading folders from the disk, with everything that can be wrong with them.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use hs_mod::{Module, Source, Stamp, read, stamp};

/// A folder that disappears in the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("hs_mod-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // An older process with the same number may have crashed.
        _ = fs::remove_dir_all(&path);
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
fn a_mod_can_have_code() {
    let folder = Folder::new();
    for id in ["a", "b", "c", "d"] {
        folder.write(&format!("{id}/mod.toml"), "");
    }
    folder.write("b/code/src/lib.rs", "");
    // Whoever installs a mod does not need its source.
    folder.write("c/server.wasm", [0xff]);
    folder.write("d/code/src/lib.rs", "");
    folder.write("d/server.wasm", [0xfe]);
    // The same for the code that makes the world.
    folder.write("a/world.wasm", [1]);
    folder.write("c/world/src/lib.rs", "");
    folder.write("d/world.wasm", [2]);
    folder.write("d/world/src/lib.rs", "");
    let sources = folder.read().unwrap();
    let built = |byte: u8| Module::Built([byte].into());
    let modules = sources
        .into_iter()
        .map(|source| [source.code, source.world]);
    let expected = [
        [Module::None, built(1)],
        [Module::NotBuilt, Module::None],
        [built(0xff), Module::NotBuilt],
        [built(0xfe), built(2)],
    ];
    assert!(modules.eq(expected));

    for file in ["server.wasm", "world.wasm"] {
        let path = folder.0.join("c").join(file);
        let large = fs::File::create(&path).unwrap();
        large.set_len(32 << 20).unwrap();
        folder.read().unwrap();
        large.set_len((32 << 20) + 1).unwrap();
        let expected = [format!("mods/c/{file}: the file has more than 32 MiB")];
        assert_eq!(folder.read().unwrap_err(), expected);
        drop(large);
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn every_edit_of_a_mod_can_be_noticed() {
    let folder = Folder::new();
    folder.write("a/mod.toml", "");
    folder.write("a/data/deep/x.toml", "x = 1");
    folder.write("a/code/src/lib.rs", "");
    let now = || stamp(std::slice::from_ref(&folder.0));
    let mut before = now();
    let mut has_changed = |what: &str| {
        let after = now();
        let has_changed = std::mem::replace(&mut before, after.clone()) != after;
        assert_eq!(now(), after, "{what}");
        has_changed
    };
    assert!(!has_changed("nothing"));
    // None of this is ever read.
    folder.write("a/code/src/other.rs", "");
    folder.write("a/readme.md", "?");
    folder.write("a/server.wasm.123", "?");
    assert!(!has_changed("other files"));

    for (what, path, content) in [
        ("a longer file", "a/data/deep/x.toml", "x = 10"),
        ("a new file", "a/data/y.toml", ""),
        ("a new folder", "a/data/deeper/x.toml", ""),
        ("code", "a/server.wasm", "1"),
        ("code for the world", "a/world.wasm", "1"),
        ("the manifest", "a/mod.toml", "id = 1"),
        ("a new mod", "b/mod.toml", ""),
        ("code that is not built", "b/code/x.rs", ""),
        ("the same for the world", "b/world/x.rs", ""),
    ] {
        folder.write(path, content);
        assert!(has_changed(what), "{what}");
    }
    // As long as before, but written later.
    let file = folder.0.join("a/data/deep/x.toml");
    let written = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(&file, "x = 11").unwrap();
    let file = fs::File::options().write(true).open(&file).unwrap();
    file.set_modified(written + std::time::Duration::from_millis(20))
        .unwrap();
    assert!(has_changed("a file of the same length"));
    // The clock of some file systems is slow.
    let file = folder.0.join("a/data/deep/x.toml");
    let written = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(&file, "x = 111").unwrap();
    let file = fs::File::options().write(true).open(&file).unwrap();
    file.set_modified(written).unwrap();
    assert!(has_changed("a file that was written at the same time"));

    fs::remove_file(folder.0.join("a/data/y.toml")).unwrap();
    assert!(has_changed("a missing file"));
    fs::remove_dir_all(folder.0.join("b")).unwrap();
    assert!(has_changed("a missing mod"));
    let nothing: Stamp = stamp(&[folder.0.join("nothing")]);
    assert_eq!(nothing, stamp(&[]));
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

    // Somebody may type it like this.
    let folder = PathBuf::from(format!("{}/", shown(&folder.0)));
    let problems = read(std::slice::from_ref(&folder)).unwrap_err().to_string();
    assert!(!problems.contains("//"), "{problems}");
    let missing = folder.join("nothing");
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
    (0..10_003).for_each(|n| folder.write(&format!("a/data/{n}.toml"), ""));
    // It stops there, and says so once.
    let expected = ["mods/a/data/9997.toml: the mod has more than 10000 files"];
    assert_eq!(folder.read().unwrap_err(), expected);
    for n in 9997..10_000 {
        fs::remove_file(folder.0.join(format!("a/data/{n}.toml"))).unwrap();
    }
    assert_eq!(folder.read().unwrap()[0].files.len(), 10_001);
}

#[test]
fn there_cannot_be_endless_mods() {
    let folder = Folder::new();
    (0..1001).for_each(|n| folder.write(&format!("m{n}/mod.toml"), ""));
    assert_eq!(
        folder.read().unwrap_err(),
        ["mods: there are more than 1000 mods"]
    );
    fs::remove_dir_all(folder.0.join("m7")).unwrap();
    assert_eq!(folder.read().unwrap().len(), 1000);
}

#[test]
fn all_mods_together_have_a_limit() {
    let folder = Folder::new();
    // Nothing is written into these files, so they only take up room while they are read.
    for number in 10..76 {
        let path = format!("{}/data/x.toml", number % 2);
        folder.write(&format!("{}/mod.toml", number % 2), "");
        let path = path.replace('x', &number.to_string());
        folder.write(&path, "");
        let file = fs::File::create(folder.0.join(path)).unwrap();
        file.set_len(4 << 20).unwrap();
    }
    // Nothing is read after that, so nothing else is reported.
    let expected = ["mods/1/data/73.toml: all mods together have more than 256 MiB"];
    assert_eq!(folder.read().unwrap_err(), expected);
    for number in [73, 75] {
        fs::remove_file(folder.0.join(format!("1/data/{number}.toml"))).unwrap();
    }
    assert_eq!(folder.read().unwrap().len(), 2);
}
