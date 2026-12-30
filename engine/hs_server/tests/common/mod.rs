//! What several tests need.

#![allow(dead_code, reason = "not every test needs everything")]

pub mod land;

use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use glam::DVec3;
use hs_core::{
    pos::{ChunkPos, InSpace, LocalPos, SpaceId, VoxelPos},
    rng::Seed,
};
use hs_mod::{Content, Source};
use hs_server::{
    About, Call, Change, Code, Fault, Handlers, Mods, Save, Server, Settings, Transaction, World,
    WriteError,
};
use hs_sim::movement::{Abilities, Body, Mover};
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
};

pub const ABILITIES: Abilities = Abilities {
    width: 0.625,
    height: 1.75,
    crouched_height: 1.25,
    eyes: 1.625,
    speed: 5.0,
    sprint_speed: 8.0,
    crouch_speed: 2.0,
    ground_acceleration: 60.0,
    air_acceleration: 12.0,
    gravity: 28.0,
    jump_speed: 8.4,
    max_fall: 60.0,
    step: 0.5625,
    mantle: 1.6875,
    mantle_speed: 4.5,
    reach: 5.0,
    flying: None,
};

pub fn mover(at: InSpace<DVec3>) -> Mover {
    Mover::new(at.space, Body::new(at.pos), ABILITIES).unwrap()
}

/// A new world that disappears with the server.
pub fn save() -> Save {
    let mut save = Save::temporary().unwrap();
    save.create(About {
        seed: Seed(0),
        max_refined: DEFAULT_MAX_REFINED,
        save_all: false,
    });
    save
}

/// A folder for a world, which disappears with everything in it.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("hs_server-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // An older process with the same number may have crashed.
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A mod that only consists of data. `more` is about how it uses others.
pub fn source(id: &str, more: &str, data: &str) -> Source {
    let manifest = format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{more}");
    let files = [("mod.toml", manifest), ("data/x.toml", data.to_owned())];
    Source {
        folder: format!("mods/{id}"),
        files: files.map(|(path, text)| (path.to_owned(), text)).into(),
        ..Source::default()
    }
}

pub fn material(name: &str, solid: bool) -> String {
    format!("[material.{name}]\ncolor = \"#102030\"\nsolid = {solid}\n")
}

/// A state with one field.
pub fn state(of: &str, name: &str, kind: &str, default: &str) -> String {
    format!(
        "[state.{of}]\nversion = 1\n[state.{of}.fields.{name}]\ntype = \"{kind}\"\n\
         default = {default}\nvisible = \"server\"\n"
    )
}

/// The place in the middle of a chunk.
pub fn middle(chunk: InSpace<ChunkPos>) -> InSpace<DVec3> {
    let voxel = chunk.pos.voxel(LocalPos::new(16, 16, 16).unwrap());
    let pos = [voxel.x(), voxel.y(), voxel.z()].map(|n| n as f64);
    InSpace {
        space: chunk.space,
        pos: pos.into(),
    }
}

// For tests of mods

pub const STONE: MaterialId = MaterialId(1);
pub const WOOD: MaterialId = MaterialId(2);
pub const SAND: MaterialId = MaterialId(3);

/// The chunk that holds the origin, and its neighbor along x.
pub fn chunk(x: i64) -> InSpace<ChunkPos> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(x, 0, 0).unwrap(),
    }
}

/// Voxel `x` of a row that starts at the origin.
pub fn voxel(x: i64) -> InSpace<VoxelPos> {
    InSpace {
        space: SpaceId::DEFAULT,
        pos: VoxelPos::new(x, 0, 0).unwrap(),
    }
}

/// Two mods, `a` and `b`, which can remember something. The first one has all materials.
pub fn content() -> Arc<Content> {
    content_with(&["m1", "m2", "m3"])
}

/// The same with other materials, by number.
pub fn content_with(materials: &[&str]) -> Arc<Content> {
    let materials = materials.iter().map(|name| material(name, true));
    let count = |of, name| state(of, name, "integer", "0");
    let data = count("world.all", "count") + &count("player.each", "score");
    let a = materials.collect::<String>() + &data;
    Arc::new(Content::resolve(vec![source("a", "", &a), source("b", "", &data)]).unwrap())
}

pub type Run = Box<dyn FnMut(usize, Call<'_>, &mut Transaction) -> Result<(), Fault> + Send>;

/// The code of a mod.
pub struct Script {
    pub handlers: Handlers,
    pub run: Run,
    pub lines: Vec<String>,
}

impl Code for Script {
    fn start(&mut self) -> Result<Handlers, String> {
        Ok(self.handlers.clone())
    }

    fn call(
        &mut self,
        handler: usize,
        call: Call<'_>,
        mut transaction: Transaction,
    ) -> (Transaction, Result<(), Fault>) {
        let result = (self.run)(handler, call, &mut transaction);
        (transaction, result)
    }

    fn log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }
}

pub fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

pub fn script(
    changes: &[&str],
    commands: &[&str],
    run: impl FnMut(usize, Call<'_>, &mut Transaction) -> Result<(), Fault> + Send + 'static,
) -> Box<dyn Code> {
    let handlers = Handlers {
        changes: names(changes),
        commands: names(commands),
    };
    Box::new(Script {
        handlers,
        run: Box::new(run),
        lines: vec![],
    })
}

/// One that only hears of changes.
pub fn listener(
    mut run: impl FnMut(Change, &mut Transaction) -> Result<(), Fault> + Send + 'static,
) -> Box<dyn Code> {
    script(&["listen"], &[], move |_, call, transaction| match call {
        Call::Change(change) => run(change, transaction),
        Call::Command(..) => panic!("it has no commands"),
    })
}

/// Code of the mod `a`, and of the mod `b` if there is a second one.
pub fn mods(codes: Vec<Box<dyn Code>>) -> Mods {
    mods_with(content(), codes)
}

pub fn mods_with(content: Arc<Content>, codes: Vec<Box<dyn Code>>) -> Mods {
    Mods::new(content, codes.into_iter().enumerate()).unwrap()
}

/// Has enough time for everything, no matter how slow the machine is.
pub fn patient() -> Settings {
    Settings {
        mod_time: Duration::from_secs(1000),
        ..Settings::default()
    }
}

/// A server with one chunk of stone.
pub fn server(settings: Settings, mods: Mods) -> Server {
    let world = World::new(Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED)));
    let mut server = Server::new(world, settings, ABILITIES, |_, _, _| Some(middle(chunk(0))));
    server.insert_chunk(chunk(0), Chunk::uniform(STONE));
    server.use_mods(mods).unwrap();
    server
}

pub fn set(server: &mut Server, x: i64, to: MaterialId) {
    let result: Result<_, WriteError> = server.transact(|change| change.set(voxel(x), to));
    result.unwrap();
}

/// Collects something from code that has been given away.
pub struct Heard<T>(pub Arc<Mutex<Vec<T>>>);

impl<T> Heard<T> {
    pub fn new() -> Self {
        Self(Arc::default())
    }

    pub fn add(&self, one: T) {
        self.0.lock().unwrap().push(one);
    }

    pub fn take(&self) -> Vec<T> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl<T> Clone for Heard<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
