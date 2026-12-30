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
    Content, Problems, Stamp,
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
    pub seed: Seed,
    folders: Vec<PathBuf>,
    /// From just before they were read, so that no edit can be missed.
    stamp: Stamp,
}

impl Loaded {
    /// Loads all mods in these folders, and finds out where their world with this seed begins.
    /// Reports everything that is wrong with them, in words for their author.
    pub fn from(folders: &[PathBuf], seed: Seed) -> Result<Self, String> {
        Self::replacing(None, folders, seed)
    }

    fn replacing(old: Option<&Content>, folders: &[PathBuf], seed: Seed) -> Result<Self, String> {
        let words = |problems: Problems| problems.to_string();
        let stamp = stamp(folders);
        let content = Content::load(folders).map_err(words)?;
        let content = Arc::new(match old {
            Some(old) => content.after(old).map_err(words)?,
            None => content,
        });
        let abilities = content.player().map_err(words)?;
        let mods = Mods::load(content.clone(), Limits::default()).map_err(words)?;
        let worldgen = Worldgen::load(&content, seed, worldgen::Settings::default());
        let worldgen = worldgen.map_err(words)?;
        let materials = Arc::new(content.materials());
        Ok(Self {
            beginning: Beginning::find(&worldgen, &materials, &abilities)?,
            abilities,
            mods,
            worldgen,
            content,
            seed,
            folders: folders.to_vec(),
            stamp,
        })
    }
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
        let (folders, seed) = (now.folders.clone(), now.seed);
        let watch = move || {
            while stopped.recv_timeout(CHECK_TIME) == Err(RecvTimeoutError::Timeout) {
                let stamp = stamp(&folders);
                if stamp == seen {
                    continue;
                }
                seen = stamp;
                let load = || -> New {
                    let new = Loaded::replacing(Some(&content), &folders, seed)?;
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
