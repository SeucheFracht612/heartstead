//! Runs generators in a sandbox, and answers what they ask for.

use std::{
    mem,
    sync::{Arc, LazyLock},
};

use hs_core::rng::Seed;
use hs_world::material::MaterialId;
use wasmtime::{Store, component::Linker};

use super::{
    Area, Code, Fault, FeatureKind, Halted, Handlers, Limits, NOT_AT_THE_START, NOT_YET,
    NewGenerator, PlanKind, Questions, Running, Settings, Solids, Started, StoredWorldgen, Work,
    Worldgen,
};
use crate::{
    access::{Plain, PlainKind},
    content::Content,
    problem::{Problems, Report},
    sandbox::{self, Inside, Interface, NoNumber, Owes, Runtime, offer, offer_all, stop},
    source::{BUILT_WORLD, Module, WORLD},
};

use bindings::{WorldMod, WorldModPre, heartstead::worldgen::types};

mod bindings {
    wasmtime::component::bindgen!({
        world: "world-mod",
        path: "../../wit/worldgen.wit",
    });
}

static INTERFACE: LazyLock<Interface> = LazyLock::new(|| {
    let file = include_str!("../../../../wit/worldgen.wit");
    Interface::of(file).expect("it says which version it has")
});

// How many instructions something counts as, on top of the call itself. `cargo bench -p hs_mod`
// fails if a generator could take longer by calling the engine than by calculating.

/// For a question about the mods.
const QUESTION: u64 = 20_000;
/// For the value that one material has for a property.
const VALUE: u64 = 2_500;
/// For looking up the area.
const AREA: u64 = 500;
/// For reading a cell of a plan.
const PLAN: u64 = 2_000;
/// For each cell of a plan that has to be there.
const NEEDED: u64 = 800;
/// For each voxel of an area that is handed out or replaced.
const VOXEL: u64 = 20;
/// For changing all microvoxels of a voxel.
const BRICK: u64 = 100_000;
/// For each material in them, because every microvoxel is compared with those before.
const MATERIAL: u64 = 25_000;

type InMod = Inside<Guest>;

/// What belongs to a running generator.
struct Guest {
    task: Task,
    /// How many instructions the current call to the engine counts as.
    owed: u64,
}

/// What it does right now.
enum Task {
    Nothing,
    Start(Questions),
    Work(Box<Work>),
}

/// The generator of one mod.
struct Sandboxed {
    runtime: Runtime,
    program: WorldModPre<InMod>,
    bytes: Arc<[u8]>,
    limits: Limits,
}

/// Makes generators out of files.
struct Compiler {
    runtime: Runtime,
    linker: Linker<InMod>,
    limits: Limits,
}

struct Copy {
    runtime: Runtime,
    limits: Limits,
    store: Store<InMod>,
    code: WorldMod,
}

impl Compiler {
    fn new(settings: Settings) -> Self {
        let no_number = match settings.same_nan {
            true => NoNumber::Same,
            false => NoNumber::AsItComes,
        };
        let runtime = Runtime::new(no_number);
        let mut linker = Linker::new(runtime.engine());
        link(&mut linker).expect("the interface has everything that is linked");
        Self {
            runtime,
            linker,
            limits: settings.limits,
        }
    }

    fn compile(&self, bytes: Arc<[u8]>) -> Result<Box<dyn Code>, String> {
        let component = self.runtime.compile(&bytes, &INTERFACE)?;
        let program = self.linker.instantiate_pre(&component);
        let program = program.and_then(WorldModPre::new);
        Ok(Box::new(Sandboxed {
            runtime: self.runtime.clone(),
            program: program.map_err(|error| format!("the code does not fit: {error:#}"))?,
            bytes,
            limits: self.limits,
        }))
    }
}

impl Worldgen {
    /// Loads the generators of all mods, and starts them. Reports everything that is wrong with
    /// any of them.
    pub fn load(content: &Arc<Content>, seed: Seed, settings: Settings) -> Result<Self, Problems> {
        let compiler = Compiler::new(settings);
        let report = Report::default();
        let mut codes = vec![];
        for (by, one) in content.mods().iter().enumerate() {
            let bytes = match &one.world {
                Module::None => continue,
                Module::NotBuilt => {
                    let how = "`cargo xtask play` builds the code of all mods and starts the game";
                    let file = format!("{}/{WORLD}", one.folder);
                    report.about(&file, format!("it is not built; {how}"));
                    continue;
                }
                Module::Built(bytes) => bytes.clone(),
            };
            match compiler.compile(bytes) {
                Ok(code) => codes.push((by, code)),
                Err(why) => report.about(&format!("{}/{BUILT_WORLD}", one.folder), why),
            }
        }
        report.check()?;
        Self::new(content, seed, settings, codes)
    }

    /// Goes on with generators that a world has kept. With the same seed, they make the same land
    /// as before, whatever has happened to the mods.
    pub fn from_stored(
        stored: StoredWorldgen,
        seed: Seed,
        settings: Settings,
    ) -> Result<Self, Problems> {
        let compiler = Compiler::new(settings);
        let report = Report::default();
        let mut codes = vec![];
        for one in stored.generators {
            let name = format!("`{}` as this world keeps it", one.mod_id);
            match compiler.compile(one.code) {
                Ok(code) => codes.push(NewGenerator {
                    name,
                    mod_id: one.mod_id,
                    code,
                    questions: Questions::again(one.asked),
                }),
                Err(why) => report.about(&name, why),
            }
        }
        report.check()?;
        Self::start(seed, settings, stored.materials, codes)
    }
}

/// What a call can use up that is not about chunks.
fn limits_of_plans(limits: &Limits) -> sandbox::Limits {
    sandbox::Limits {
        instructions: limits.plan,
        memory: limits.memory,
        // If it is only a little too much, the message about plans says so.
        handed_over: 2 * limits.plan_bytes,
    }
}

fn limits_of_chunks(limits: &Limits, area: &Area) -> sandbox::Limits {
    sandbox::Limits {
        instructions: limits.chunk * area.chunk_count(),
        memory: limits.memory,
        // The whole area at once.
        handed_over: 2 * area.volume() * size_of::<u16>(),
    }
}

impl Code for Sandboxed {
    fn start(&self, seed: Seed, questions: Questions) -> (Questions, Result<Started, String>) {
        let mut store = self.runtime.store(Guest {
            task: Task::Start(questions),
            owed: 0,
        });
        self.runtime
            .refill(&mut store, limits_of_plans(&self.limits));
        let started = (self.program.instantiate(&mut store)).and_then(|code| {
            let handlers = code
                .heartstead_worldgen_code()
                .call_start(&mut store, seed.0)?;
            Ok((code, handlers))
        });
        let task = mem::replace(&mut store.data_mut().data.task, Task::Nothing);
        let Task::Start(questions) = task else {
            unreachable!("nobody has changed it");
        };
        let started = match started {
            Err(error) => Err(self.runtime.explain(&store, &error)),
            Ok((_, Err(why))) => Err(why),
            Ok((code, Ok(handlers))) => Ok(Started {
                handlers: from_handlers(handlers),
                copy: Box::new(Copy {
                    runtime: self.runtime.clone(),
                    limits: self.limits,
                    store,
                    code,
                }),
            }),
        };
        (questions, started)
    }

    fn content(&self) -> &[u8] {
        &self.bytes
    }
}

impl Copy {
    fn call<T>(
        &mut self,
        work: Work,
        limits: sandbox::Limits,
        run: impl FnOnce(&WorldMod, &mut Store<InMod>) -> wasmtime::Result<Result<T, String>>,
    ) -> (Work, Result<T, Fault>) {
        self.runtime.refill(&mut self.store, limits);
        self.store.data_mut().data.task = Task::Work(Box::new(work));
        let result = run(&self.code, &mut self.store);
        let task = mem::replace(&mut self.store.data_mut().data.task, Task::Nothing);
        let Task::Work(mut work) = task else {
            unreachable!("nobody has changed it");
        };
        let left = self.store.get_fuel().expect("it counts instructions");
        work.instructions = limits.instructions - left;
        let result = match result {
            Ok(result) => result.map_err(Fault::Refused),
            Err(error) => Err(Fault::Broken(self.runtime.explain(&self.store, &error))),
        };
        (*work, result)
    }

    /// The same for an area, whose size decides how much it can use up.
    fn change(
        &mut self,
        mut work: Work,
        run: impl FnOnce(&WorldMod, &mut Store<InMod>) -> wasmtime::Result<Result<(), String>>,
    ) -> (Work, Result<(), Fault>) {
        let area = work.area().expect("only areas are changed");
        let limits = limits_of_chunks(&self.limits, &area);
        self.call(work, limits, run)
    }
}

impl Running for Copy {
    fn plan(&mut self, plan: usize, cell: [i64; 2], work: Work) -> (Work, Result<Vec<u8>, Fault>) {
        let limits = limits_of_plans(&self.limits);
        self.call(work, limits, |code, store| {
            let [x, z] = cell;
            let code = code.heartstead_worldgen_code();
            code.call_make_plan(store, place(plan), types::Cell { x, z })
        })
    }

    fn terrain(&mut self, function: usize, work: Work) -> (Work, Result<(), Fault>) {
        self.change(work, |code, store| {
            let code = code.heartstead_worldgen_code();
            code.call_make_terrain(store, place(function))
        })
    }

    fn features(&mut self, function: usize, work: Work) -> (Work, Result<(), Fault>) {
        self.change(work, |code, store| {
            let code = code.heartstead_worldgen_code();
            code.call_make_features(store, place(function))
        })
    }

    fn beginning(&mut self, work: Work) -> (Work, Result<[i64; 3], Fault>) {
        let limits = limits_of_plans(&self.limits);
        let (work, result) = self.call(work, limits, |code, store| {
            code.heartstead_worldgen_code().call_find_beginning(store)
        });
        (work, result.map(|(x, y, z)| [x, y, z]))
    }
}

fn place(function: usize) -> u32 {
    u32::try_from(function).expect("their number is limited")
}

// What a generator can call

fn link(linker: &mut Linker<InMod>) -> wasmtime::Result<()> {
    let name = |interface: &str| format!("{}/{interface}@{}", INTERFACE.package, INTERFACE.version);

    let mut content = linker.instance(&name("content"))?;
    let to = &mut content;
    offer(
        to,
        "find-material",
        QUESTION,
        |guest, (name,): (String,)| {
            guest.owe_bytes(name.len());
            let material = guest.questions()?.material(&name);
            Ok(material.map(|material| material.0))
        },
    )?;
    offer(to, "has-mod", QUESTION, |guest, (id,): (String,)| {
        guest.owe_bytes(id.len());
        Ok(guest.questions()?.has(&id))
    })?;
    offer(
        to,
        "get-property",
        QUESTION,
        |guest, (name, kind): (String, types::Kind)| {
            guest.owe_bytes(name.len());
            let values = guest.questions()?.property(&name, plain_kind(kind));
            Ok(values.map(|values| {
                let values: Vec<_> = values
                    .into_iter()
                    .map(|value| value.map(from_plain))
                    .collect();
                for value in &values {
                    guest.owed += VALUE;
                    guest.owe_bytes(value.as_ref().map_or(0, size));
                }
                values
            }))
        },
    )?;

    let mut land = linker.instance(&name("land"))?;
    let to = &mut land;
    offer(
        to,
        "get-plan",
        PLAN,
        |guest, (plan, cell): (u32, types::Cell)| {
            let plan = guest.work()?.plan(plan as usize, [cell.x, cell.z]);
            let plan = plan.map_err(halted)?;
            guest.owe_bytes(plan.len());
            Ok(plan.to_vec())
        },
    )?;
    type Cells = (u32, types::Cell, types::Cell);
    offer_all(to, "need-plans", 0, |guest, (plan, low, high): Cells| {
        let (low, high) = ([low.x, low.z], [high.x, high.z]);
        let count = guest.work()?.need_plans(plan as usize, low, high);
        guest.owed += NEEDED * count.map_err(halted)? as u64;
        Ok(())
    })?;
    offer(to, "get-area", AREA, |guest, (): ()| {
        let area = guest.work()?.area().map_err(halted)?;
        let [x, y, z] = area.low;
        Ok(types::Area {
            x,
            y,
            z,
            size: u32::try_from(area.size).expect("this many would not fit into any memory"),
            step: u32::try_from(area.step).expect("steps are small"),
        })
    })?;
    offer(to, "get-solids", 0, |guest, (): ()| {
        let solids = guest.work()?.solids().map_err(halted)?;
        Ok(guest.hand_out(solids))
    })?;
    offer(to, "get-near", 0, |guest, (x, y, z): (i32, i32, i32)| {
        let solids = guest.work()?.near([x, y, z]).map_err(halted)?;
        Ok(guest.hand_out(solids))
    })?;
    offer_all(to, "set-solids", 0, |guest, (solids,): (types::Solids,)| {
        let solids = match solids {
            types::Solids::Uniform(material) => Solids::Uniform(MaterialId(material)),
            types::Solids::Each(cells) => {
                Solids::Cells(cells.into_iter().map(MaterialId).collect())
            }
        };
        let work = guest.work()?;
        let volume = work.area().map_err(halted)?.volume();
        work.write(solids).map_err(halted)?;
        // Also for only one material. As soon as a single voxel is changed, there are many.
        guest.owed += VOXEL * volume as u64;
        Ok(())
    })?;
    offer_all(to, "set-cell", 0, |guest, (index, material): (u32, u16)| {
        let done = (guest.work()?).write_cell(index as usize, MaterialId(material));
        done.map_err(halted)
    })?;
    type Brick = (u32, u16, Vec<u16>);
    offer_all(
        to,
        "set-brick",
        BRICK,
        |guest, (index, parent, cells): Brick| {
            let cells: Vec<_> = cells.into_iter().map(MaterialId).collect();
            let work = guest.work()?;
            let count = work.write_brick(index as usize, MaterialId(parent), &cells);
            guest.owed += MATERIAL * count.map_err(halted)? as u64;
            Ok(())
        },
    )?;

    let mut report = linker.instance(&name("report"))?;
    offer_all(&mut report, "stop", 0, |_, (why,): (String,)| {
        Err::<(), _>(stop(why))
    })
}

/// The work knows why it has to end, so nobody ever reads this.
fn halted(halted: Halted) -> wasmtime::Error {
    stop(halted.to_string())
}

impl Guest {
    fn questions(&mut self) -> wasmtime::Result<&mut Questions> {
        match &mut self.task {
            Task::Start(questions) => Ok(questions),
            _ => Err(stop(NOT_AT_THE_START)),
        }
    }

    fn work(&mut self) -> wasmtime::Result<&mut Work> {
        match &mut self.task {
            Task::Work(work) => Ok(work),
            _ => Err(stop(NOT_YET)),
        }
    }

    fn hand_out(&mut self, solids: Solids) -> types::Solids {
        match solids {
            Solids::Uniform(material) => types::Solids::Uniform(material.0),
            Solids::Cells(cells) => {
                self.owed += VOXEL * cells.len() as u64;
                types::Solids::Each(cells.into_iter().map(|material| material.0).collect())
            }
        }
    }
}

impl Owes for Guest {
    fn owed(&mut self) -> &mut u64 {
        &mut self.owed
    }
}

// Types

fn from_handlers(handlers: types::Handlers) -> Handlers {
    let plan = |plan: types::PlanKind| PlanKind {
        name: plan.name,
        size: plan.size,
    };
    let feature = |feature: types::FeatureKind| FeatureKind {
        name: feature.name,
        looks: feature.looks,
    };
    Handlers {
        plans: handlers.plans.into_iter().map(plan).collect(),
        terrain: handlers.terrain,
        features: handlers.features.into_iter().map(feature).collect(),
        beginning: handlers.beginning,
    }
}

fn plain_kind(kind: types::Kind) -> PlainKind {
    match kind {
        types::Kind::Boolean => PlainKind::Bool,
        types::Kind::Integer => PlainKind::Integer,
        types::Kind::Number => PlainKind::Number,
        types::Kind::Text => PlainKind::Text,
        types::Kind::Material => PlainKind::Material,
        types::Kind::Color => PlainKind::Color,
        types::Kind::Bytes => PlainKind::Bytes,
    }
}

fn from_plain(value: Plain) -> types::Value {
    match value {
        Plain::Bool(value) => types::Value::Boolean(value),
        Plain::Integer(number) => types::Value::Integer(number),
        Plain::Number(number) => types::Value::Number(number),
        Plain::Text(text) => types::Value::Text(text.to_string()),
        Plain::Material(material) => types::Value::Material(material.0),
        Plain::Color(color) => types::Value::Color(color.into()),
        Plain::Bytes(bytes) => types::Value::Bytes(bytes.to_vec()),
    }
}

fn size(value: &types::Value) -> usize {
    match value {
        types::Value::Text(text) => text.len(),
        types::Value::Bytes(bytes) => bytes.len(),
        _ => 0,
    }
}
