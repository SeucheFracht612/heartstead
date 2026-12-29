use std::{path::Path, sync::Arc};

use hs_mod::Content;

/// What the client loads when it is started normally.
pub fn sandbox() -> Arc<Content> {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    Arc::new(Content::load(&[mods]).unwrap())
}
