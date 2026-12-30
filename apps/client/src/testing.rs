use std::{
    path::Path,
    sync::{Arc, LazyLock},
};

use glam::DVec3;
use hs_core::{pos::InSpace, rng::Seed};
use hs_mod::Content;
use hs_sim::movement::{Abilities, Body, Mover};

use crate::world::{Opened, Start};

/// What the client loads when it is started normally.
pub fn opened() -> Opened {
    opened_with(Seed(0))
}

pub fn opened_with(seed: Seed) -> Opened {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&mods).unwrap();
    Opened::new(&Start {
        mods: vec![mods],
        seed: Some(seed),
        ..Start::default()
    })
    .unwrap()
}

pub fn sandbox() -> Arc<Content> {
    opened().loaded.content
}

/// Someone who can do what players of the sandbox can.
pub fn player_at(place: InSpace<DVec3>) -> Mover {
    static ABILITIES: LazyLock<Abilities> = LazyLock::new(|| sandbox().player().unwrap());
    Mover::new(place.space, Body::new(place.pos), *ABILITIES).unwrap()
}
