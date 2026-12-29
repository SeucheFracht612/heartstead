//! For tests of a generator, which run outside of any sandbox. The answers come from the same code
//! of the engine as those for a sandbox. Everything here only translates types.

use std::{
    cell::RefCell,
    panic::{self, AssertUnwindSafe},
};

use hs_mod::worldgen::{self as engine, Halted, NOT_AT_THE_START, NOT_YET, Questions, Work};
use hs_world::material::MaterialId;

use crate::{
    host::{any, from_id, id, plain_kind},
    types::{Brick, Material},
    value::{Any, Kind},
    worldgen::area::{Area, Solids},
};

thread_local! {
    /// What the generator on this thread does right now.
    static CURRENT: RefCell<Option<Task>> = const { RefCell::new(None) };
}

enum Task {
    Start(Questions),
    Work(Box<Work>),
}

/// Runs something that may ask about the mods.
pub(crate) fn enter_start<R>(questions: Questions, run: impl FnOnce() -> R) -> (Questions, R) {
    let (task, result) = enter(Task::Start(questions), run);
    let Task::Start(questions) = task else {
        unreachable!("nobody has changed it");
    };
    (questions, result.expect("only work is ended by the engine"))
}

/// Runs something that may use the world. There is no result if the engine has ended it.
pub(crate) fn enter_work<R>(work: Work, run: impl FnOnce() -> R) -> (Work, Result<R, Halted>) {
    let (task, result) = enter(Task::Work(Box::new(work)), run);
    let Task::Work(work) = task else {
        unreachable!("nobody has changed it");
    };
    (*work, result)
}

fn enter<R>(task: Task, run: impl FnOnce() -> R) -> (Task, Result<R, Halted>) {
    let before = CURRENT.replace(Some(task));
    assert!(before.is_none(), "a generator cannot run inside of another");
    // It only leaves the world behind, which belongs to this call.
    let result = panic::catch_unwind(AssertUnwindSafe(run));
    let task = CURRENT.take().expect("nobody else takes it away");
    let result = result.or_else(|payload| match payload.downcast() {
        Ok(halted) => Err(*halted),
        // The generator has panicked, and the test with it.
        Err(payload) => panic::resume_unwind(payload),
    });
    (task, result)
}

fn ask<R>(ask: impl FnOnce(&mut Questions) -> R) -> R {
    CURRENT.with_borrow_mut(|task| match task {
        Some(Task::Start(questions)) => ask(questions),
        _ => panic!("{NOT_AT_THE_START}"),
    })
}

fn work<R>(work: impl FnOnce(&mut Work) -> Result<R, Halted>) -> R {
    let result = CURRENT.with_borrow_mut(|task| match task {
        Some(Task::Work(current)) => work(current),
        _ => panic!("{NOT_YET}"),
    });
    // Just like in a sandbox, nothing of the generator runs after this.
    result.unwrap_or_else(|halted| panic::resume_unwind(Box::new(halted)))
}

// What a generator calls

pub fn material(name: &str) -> Result<Material, String> {
    ask(|questions| questions.material(name)).map(from_id)
}

pub fn has(id: &str) -> Result<bool, String> {
    ask(|questions| questions.has(id))
}

pub fn property(name: &str, kind: Kind) -> Result<Vec<Option<Any>>, String> {
    let values = ask(|questions| questions.property(name, plain_kind(kind)))?;
    Ok(values.into_iter().map(|value| value.map(any)).collect())
}

pub fn need_plans(plan: u32, low: [i64; 2], high: [i64; 2]) {
    work(|work| work.need_plans(plan as usize, low, high));
}

pub fn plan(plan: u32, cell: [i64; 2]) -> Vec<u8> {
    work(|work| work.plan(plan as usize, cell)).to_vec()
}

pub fn area() -> Area {
    let area = work(Work::area);
    Area {
        low: area.low,
        size: area.size as i64,
        step: area.step,
    }
}

pub fn solids() -> Solids {
    from_solids(work(Work::solids))
}

pub fn near(at: [i32; 3]) -> Solids {
    from_solids(work(|work| work.near(at)))
}

pub fn write(solids: Solids) {
    let solids = match solids {
        Solids::Uniform(material) => engine::Solids::Uniform(id(material)),
        Solids::Each(cells) => engine::Solids::Cells(ids(&cells)),
    };
    work(|work| work.write(solids));
}

pub fn write_cell(index: usize, material: Material) {
    work(|work| work.write_cell(index, id(material)));
}

pub fn write_brick(index: usize, parent: Material, brick: &Brick) {
    work(|work| work.write_brick(index, id(parent), &ids(&brick.cells)));
}

pub fn stop(why: &str) -> ! {
    work(|work| work.stop(why))
}

// Types

pub(crate) fn from_solids(solids: engine::Solids) -> Solids {
    match solids {
        engine::Solids::Uniform(material) => Solids::Uniform(from_id(material)),
        engine::Solids::Cells(cells) => Solids::Each(cells.into_iter().map(from_id).collect()),
    }
}

fn ids(cells: &[Material]) -> Vec<MaterialId> {
    cells.iter().copied().map(id).collect()
}
