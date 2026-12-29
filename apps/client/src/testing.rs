use std::{path::Path, sync::Arc};

use hs_mod::Content;

use crate::reload::Loaded;

/// What the client loads when it is started normally.
pub fn loaded() -> Loaded {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&mods).unwrap();
    Loaded::from(&[mods]).unwrap()
}

pub fn sandbox() -> Arc<Content> {
    loaded().content
}
