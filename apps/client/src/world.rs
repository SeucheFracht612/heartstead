//! Opens the world that somebody wants to play in, or creates it.

use std::path::PathBuf;

use hs_core::rng::Seed;
use hs_mod::{
    Choice,
    worldgen::{self, StoredWorldgen, Worldgen},
};
use hs_server::{About, Save};
use hs_world::grid::DEFAULT_MAX_REFINED;

use crate::reload::{Basis, Loaded};

/// Which world to play in, and what it should be like.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Start {
    /// Each folder in one of these is a mod.
    pub mods: Vec<PathBuf>,
    /// The folder of the world. Without one, the world is new, gone in the end, and always like
    /// the mods.
    pub world: Option<PathBuf>,
    /// Which world to create. The one with the number 0 if nobody cares.
    pub seed: Option<Seed>,
    /// Mods that the world gets. New ones have all of them.
    pub add: Vec<String>,
    /// Mods that the world loses, or never gets.
    pub remove: Vec<String>,
    /// Whether the land of the mods replaces the one that the world has.
    pub new_land: bool,
    /// Whether everything that somebody sees stays forever, from now on.
    pub save_all: bool,
}

/// A world, and the mods that it uses.
pub struct Opened {
    pub save: Save,
    pub loaded: Loaded,
}

impl Opened {
    /// The world itself only changes once it is saved, but there can be a copy of it, see
    /// [`Save::set_land`]. The error is meant for the player.
    pub fn new(start: &Start) -> Result<Self, String> {
        let save = match &start.world {
            Some(folder) => Save::open(folder),
            None => Save::temporary(),
        };
        let mut save = save.map_err(|error| error.to_string())?;
        let about = save.about().cloned();
        let seed = match (&about, start.seed) {
            (Some(about), Some(seed)) if about.seed != seed => {
                return Err(format!(
                    "This world was created with the number {}. --seed is only for new ones.",
                    about.seed.0
                ));
            }
            (Some(about), _) => about.seed,
            (None, seed) => seed.unwrap_or(Seed(0)),
        };
        let land = match save.land() {
            Some(land) if !start.new_land => Some(kept(land.clone(), seed)?),
            _ => None,
        };
        let mods = save.mods().iter().map(|one| one.id.clone());
        let basis = Basis {
            folders: start.mods.clone(),
            choice: Choice {
                now: about.is_some().then(|| mods.collect()),
                add: start.add.iter().cloned().collect(),
                remove: start.remove.iter().cloned().collect(),
            },
            seed,
            land,
        };
        let mut loaded = Loaded::new(basis, save.numbers()).map_err(|mistakes| {
            format!(
                "{mistakes}\n\n--mods loads the mods in another folder. --add and --remove change \
                 which of them a world has."
            )
        })?;
        if start.world.is_some() {
            loaded.keep_mods();
            if !start.new_land {
                loaded.keep_land();
            }
        }
        match about {
            None => save.create(About {
                seed,
                max_refined: DEFAULT_MAX_REFINED,
                save_all: start.save_all,
            }),
            Some(_) if start.save_all => save.save_all(),
            Some(_) => {}
        }
        let land = loaded.worldgen.stored();
        save.set_land(land).map_err(|error| {
            format!(
                "The world cannot be copied, which has to happen before its land changes: {error}"
            )
        })?;
        Ok(Self { save, loaded })
    }
}

/// The land that the world has had from its beginning.
fn kept(land: StoredWorldgen, seed: Seed) -> Result<Worldgen, String> {
    let land = Worldgen::from_stored(land, seed, worldgen::Settings::default());
    land.map_err(|problems| {
        format!(
            "{problems}\n\nThis version of the game cannot make the land of this world any more. \
             --new-land replaces it with the land of the mods. Everything that somebody has \
             changed stays."
        )
    })
}
