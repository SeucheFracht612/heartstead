//! Calls the engine from inside its sandbox. Everything here only translates types.

use std::{cell::OnceCell, panic};

use hs_core::rng::Seed;

use crate::{
    host::describe,
    types::{Brick, Material},
    value::{Any, Kind},
    worldgen::{
        area::{Area, Solids},
        start::{Generator, Running},
    },
};

use bindings::heartstead::worldgen::{content, land, report, types};

#[allow(
    unsafe_code,
    clippy::all,
    missing_debug_implementations,
    reason = "it is generated"
)]
pub mod bindings {
    wit_bindgen::generate!({
        world: "world-mod",
        path: "../wit/worldgen.wit",
        pub_export_macro: true,
        default_bindings_module: "heartstead::worldgen::internal::bindings",
    });

    pub use exports::heartstead::worldgen::code::{Cell, Guest, Handlers};
}

// What the engine calls

/// A generator after it has started.
pub struct Exports<G>(OnceCell<Running<G>>);

impl<G: Generator> Exports<G> {
    #[expect(clippy::new_without_default, reason = "a static needs a constant")]
    pub const fn new() -> Self {
        Self(OnceCell::new())
    }

    pub fn start(&self, seed: u64) -> Result<types::Handlers, String> {
        panic::set_hook(Box::new(|info| stop(&describe(info))));
        let running = Running::start(Seed(seed)).map_err(|error| error.0)?;
        let names = running.names();
        let is_first = self.0.set(running).is_ok();
        assert!(is_first, "a generator only starts once");
        let plan = |(name, size)| types::PlanKind { name, size };
        let feature = |(name, looks)| types::FeatureKind { name, looks };
        Ok(types::Handlers {
            plans: names.plans.into_iter().map(plan).collect(),
            terrain: names.terrain,
            features: names.features.into_iter().map(feature).collect(),
            beginning: names.beginning,
        })
    }

    pub fn plan(&self, plan: u32, cell: types::Cell) -> Result<Vec<u8>, String> {
        let made = self.running().plan(plan as usize, [cell.x, cell.z]);
        made.map_err(|error| error.0)
    }

    pub fn terrain(&self, function: u32) -> Result<(), String> {
        let done = self.running().terrain(function as usize);
        done.map_err(|error| error.0)
    }

    pub fn features(&self, function: u32) -> Result<(), String> {
        let done = self.running().features(function as usize);
        done.map_err(|error| error.0)
    }

    pub fn beginning(&self) -> Result<(i64, i64, i64), String> {
        let [x, y, z] = self.running().beginning().map_err(|error| error.0)?;
        Ok((x, y, z))
    }

    fn running(&self) -> &Running<G> {
        self.0.get().expect("the engine starts a generator first")
    }
}

// What a generator calls

pub fn material(name: &str) -> Result<Material, String> {
    content::find_material(name).map(Material)
}

pub fn has(id: &str) -> Result<bool, String> {
    content::has_mod(id)
}

pub fn property(name: &str, kind: Kind) -> Result<Vec<Option<Any>>, String> {
    let kind = match kind {
        Kind::Bool => types::Kind::Boolean,
        Kind::Integer => types::Kind::Integer,
        Kind::Number => types::Kind::Number,
        Kind::Text => types::Kind::Text,
        Kind::Material => types::Kind::Material,
        Kind::Color => types::Kind::Color,
        Kind::Bytes => types::Kind::Bytes,
    };
    let any = |value: types::Value| match value {
        types::Value::Boolean(value) => Any::Bool(value),
        types::Value::Integer(number) => Any::Integer(number),
        types::Value::Number(number) => Any::Number(number),
        types::Value::Text(text) => Any::Text(text),
        types::Value::Material(material) => Any::Material(Material(material)),
        types::Value::Color(color) => Any::Color(color.into()),
        types::Value::Bytes(bytes) => Any::Bytes(bytes),
    };
    let values = content::get_property(name, kind)?;
    Ok(values.into_iter().map(|value| value.map(any)).collect())
}

pub fn need_plans(plan: u32, low: [i64; 2], high: [i64; 2]) {
    let cell = |[x, z]: [i64; 2]| types::Cell { x, z };
    land::need_plans(plan, cell(low), cell(high));
}

pub fn plan(plan: u32, [x, z]: [i64; 2]) -> Vec<u8> {
    land::get_plan(plan, types::Cell { x, z })
}

pub fn area() -> Area {
    let area = land::get_area();
    Area {
        low: [area.x, area.y, area.z],
        size: area.size.into(),
        step: area.step.into(),
    }
}

pub fn solids() -> Solids {
    from_solids(land::get_solids())
}

pub fn near([x, y, z]: [i32; 3]) -> Solids {
    from_solids(land::get_near(x, y, z))
}

pub fn write(solids: Solids) {
    land::set_solids(&match solids {
        Solids::Uniform(material) => types::Solids::Uniform(material.0),
        Solids::Each(cells) => types::Solids::Each(numbers(&cells)),
    });
}

pub fn write_cell(index: usize, material: Material) {
    land::set_cell(index as u32, material.0);
}

pub fn write_brick(index: usize, parent: Material, brick: &Brick) {
    land::set_brick(index as u32, parent.0, &numbers(&brick.cells));
}

pub fn stop(why: &str) -> ! {
    report::stop(why);
    unreachable!("the engine ends the call");
}

// Types

fn from_solids(solids: types::Solids) -> Solids {
    match solids {
        types::Solids::Uniform(material) => Solids::Uniform(Material(material)),
        types::Solids::Each(cells) => Solids::Each(cells.into_iter().map(Material).collect()),
    }
}

fn numbers(cells: &[Material]) -> Vec<u16> {
    cells.iter().map(|material| material.0).collect()
}
