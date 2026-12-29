//! The mod `lands` of the SDK, which does something wrong if its data says so.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use hs_mod::{Content, Source};

fn mods() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/tests/mods")
}

static LANDS: LazyLock<Source> = LazyLock::new(|| {
    xtask::build_mods(&mods()).unwrap();
    let all = hs_mod::read(&[mods()]).unwrap();
    let is_lands = |source: &Source| source.folder.ends_with("/lands");
    let mut lands = all.into_iter().find(is_lands).unwrap();
    lands.folder = "mods/lands".to_owned();
    // Nobody else says what players can do.
    let player = include_str!("../../../../mods/sandbox/data/player.toml");
    lands.files.insert("data/player.toml".into(), player.into());
    lands
});

pub fn lands(trouble: &str) -> Arc<Content> {
    let mut lands = LANDS.clone();
    let old = "default = \"nothing\"";
    let text = lands.files.get_mut("data/lands.toml").unwrap();
    assert_eq!(text.matches(old).count(), 1);
    *text = text.replace(old, &format!("default = {trouble:?}"));
    Arc::new(Content::resolve(vec![lands]).unwrap())
}
