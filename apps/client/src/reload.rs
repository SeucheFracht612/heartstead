//! Loads mods, and loads them again as soon as somebody has edited them.

use std::{
    collections::BTreeSet,
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use hs_core::{id::Name, rng::Seed};
use hs_mod::{
    Choice, Chosen, Content, Module, Numbers, Problems, Stamp, read,
    sandbox::Limits,
    stamp,
    worldgen::{self, Worldgen},
};
use hs_server::{Beginning, Mods};
use hs_sim::movement::Abilities;

/// How often to look for edited files.
const CHECK_TIME: Duration = Duration::from_millis(500);

/// Mods whose code has been started and waits for a world.
pub struct Loaded {
    pub content: Arc<Content>,
    pub abilities: Abilities,
    pub mods: Mods,
    pub worldgen: Worldgen,
    pub beginning: Beginning,
    basis: Basis,
    /// From just before they were read, so that no edit can be missed.
    stamp: Stamp,
}

/// What stays the same if mods are loaded again.
#[derive(Clone)]
pub struct Basis {
    /// Each folder in one of these is a mod.
    pub folders: Vec<PathBuf>,
    pub choice: Choice,
    pub seed: Seed,
    /// What makes the land of the world, whatever the mods contain. `None` if they decide.
    pub land: Option<Worldgen>,
}

impl Loaded {
    /// Loads the mods of a world that knows these materials and fields, and finds out where it
    /// begins. Reports everything that is wrong with them, in words for their author.
    pub fn new(basis: Basis, known: &Numbers) -> Result<Self, String> {
        let (loaded, unused) = Self::load(basis, |content| content.continuing(known))?;
        if !unused.is_empty() {
            let unused: Vec<_> = unused.into_iter().collect();
            tracing::info!("not in this world, but installed: {}", unused.join(", "));
        }
        if let Some(land) = &loaded.basis.land {
            let kept = land.stored().generators;
            let kept: Vec<_> = kept.into_iter().map(|one| (one.mod_id, one.code)).collect();
            if kept != land_of(&loaded.content) {
                tracing::info!("{KEEPS_LAND}");
            }
        }
        Ok(loaded)
    }

    /// The same mods again, while a world with the `old` content is running.
    fn again(basis: Basis, old: &Content) -> Result<Self, String> {
        let keeps_land = basis.land.is_some();
        let (loaded, _) = Self::load(basis, |content| content.after(old))?;
        if keeps_land && land_of(&loaded.content) != land_of(old) {
            tracing::info!("{KEEPS_LAND}");
        }
        Ok(loaded)
    }

    /// Also returns the IDs of mods that are there, but not in the world.
    fn load(
        basis: Basis,
        fit: impl FnOnce(Content) -> Result<Content, Problems>,
    ) -> Result<(Self, BTreeSet<String>), String> {
        let words = |problems: Problems| problems.to_string();
        let stamp = stamp(&basis.folders);
        let installed = read(&basis.folders).map_err(words)?;
        let Chosen { sources, unused } = basis.choice.apply(installed).map_err(words)?;
        let content = Content::resolve(sources).and_then(fit);
        let content = Arc::new(content.map_err(words)?);
        let abilities = content.player().map_err(words)?;
        let mods = Mods::load(content.clone(), Limits::default()).map_err(words)?;
        let worldgen = match &basis.land {
            Some(land) => land.clone(),
            None => Worldgen::load(&content, basis.seed, worldgen::Settings::default())
                .map_err(words)?,
        };
        let materials = Arc::new(content.materials());
        let loaded = Self {
            beginning: Beginning::find(&worldgen, &materials, &abilities)?,
            abilities,
            mods,
            worldgen,
            content,
            basis,
            stamp,
        };
        Ok((loaded, unused))
    }

    /// From now on, the world always has these mods, and no others.
    pub fn keep_mods(&mut self) {
        let mods = self.content.mods().iter().map(|one| one.id.clone());
        self.basis.choice = Choice {
            now: Some(mods.collect()),
            ..Choice::default()
        };
    }

    /// From now on, the world always has this land.
    pub fn keep_land(&mut self) {
        self.basis.land = Some(self.worldgen.clone());
    }
}

const KEEPS_LAND: &str = "this world keeps its land, although that of the mods is different now. \
                          --new-land replaces it";

/// The code that makes the land of these mods.
fn land_of(content: &Content) -> Vec<(String, Arc<[u8]>)> {
    let all = content.mods().iter();
    let with_code = all.filter_map(|one| match &one.world {
        Module::Built(code) => Some((one.id.clone(), code.clone())),
        Module::None | Module::NotBuilt => None,
    });
    with_code.collect()
}

/// Mods to go on with, or what is wrong with them.
type New = Result<Loaded, String>;

/// Looks after the files of mods in the background.
pub struct Watcher {
    /// `None` only while this is being dropped.
    ends: Option<(Sender<()>, Receiver<New>)>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    /// These mods are running now. Mods with a command that is one of `native` are never handed
    /// over, because the server could not use them.
    pub fn new(now: &Loaded, native: BTreeSet<Name>) -> Self {
        let (stop, stopped) = channel();
        // Only one, because nobody needs old versions while the game is busy.
        let (results, ready) = sync_channel(1);
        let (mut content, mut seen) = (now.content.clone(), now.stamp.clone());
        let basis = now.basis.clone();
        let watch = move || {
            while stopped.recv_timeout(CHECK_TIME) == Err(RecvTimeoutError::Timeout) {
                let stamp = stamp(&basis.folders);
                if stamp == seen {
                    continue;
                }
                seen = stamp;
                let load = || -> New {
                    let new = Loaded::again(basis.clone(), &content)?;
                    let commands = new.mods.check_commands(&native);
                    commands.map_err(|error| error.to_string())?;
                    Ok(new)
                };
                // Nothing that it uses is changed before it succeeds.
                let loaded = panic::catch_unwind(AssertUnwindSafe(load));
                let loaded = loaded.unwrap_or_else(|_| Err("loading them has crashed".to_owned()));
                if let Ok(new) = &loaded {
                    (content, seen) = (new.content.clone(), new.stamp.clone());
                }
                if results.send(loaded).is_err() {
                    return;
                }
            }
        };
        let thread = thread::Builder::new().name("mods".to_owned()).spawn(watch);
        Self {
            ends: Some((stop, ready)),
            thread: Some(thread.expect("the system cannot start another thread")),
        }
    }

    /// The new version of all mods, if somebody has edited one, or what is wrong with it. Every
    /// version that is handed over has to be used, because the next one builds upon it.
    pub fn poll(&self) -> Option<New> {
        let (_, ready) = self.ends.as_ref().expect("it is still there");
        ready.try_recv().ok()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.ends = None;
        if let Some(thread) = self.thread.take() {
            // Ends as soon as it has loaded what it is loading now.
            thread.join().expect("it catches everything");
        }
    }
}
