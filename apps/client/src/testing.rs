use std::{
    path::Path,
    sync::{Arc, LazyLock},
};

use glam::DVec3;
use hs_core::{pos::InSpace, rng::Seed};
use hs_mod::Content;
use hs_sim::movement::{Abilities, Body, Mover};

use crate::reload::Loaded;

/// What the client loads when it is started normally.
pub fn loaded() -> Loaded {
    loaded_with(Seed(0))
}

pub fn loaded_with(seed: Seed) -> Loaded {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&mods).unwrap();
    Loaded::from(&[mods], seed).unwrap()
}

pub fn sandbox() -> Arc<Content> {
    loaded().content
}

/// Someone who can do what players of the sandbox can.
pub fn player_at(place: InSpace<DVec3>) -> Mover {
    static ABILITIES: LazyLock<Abilities> = LazyLock::new(|| sandbox().player().unwrap());
    Mover::new(place.space, Body::new(place.pos), *ABILITIES).unwrap()
}
