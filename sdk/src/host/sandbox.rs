//! Calls the engine from inside its sandbox. Everything here only translates types.

use std::{
    cell::OnceCell,
    panic::{self, PanicHookInfo},
};

use hs_core::{
    id::PlayerId,
    pos::{MicroPos, SpaceId},
    time::WorldTime,
};

use crate::{
    start::{Mod, Running},
    types::{Brick, Caller, Cell, Change, Material, Place, Player, Target},
    value::{Any, Kind, Owner, Subject},
};

use bindings::heartstead::server::{content, game, report, types};

#[allow(
    unsafe_code,
    clippy::all,
    missing_debug_implementations,
    reason = "it is generated"
)]
pub mod bindings {
    wit_bindgen::generate!({
        world: "server-mod",
        path: "../wit/server.wit",
        pub_export_macro: true,
        default_bindings_module: "heartstead::internal::bindings",
    });

    pub use exports::heartstead::server::code::{Caller, Change, Guest, Handlers};
}

// What the engine calls

/// The code of a mod after it has started.
pub struct Exports<M>(OnceCell<Running<M>>);

impl<M: Mod> Exports<M> {
    #[expect(clippy::new_without_default, reason = "a static needs a constant")]
    pub const fn new() -> Self {
        Self(OnceCell::new())
    }

    pub fn start(&self) -> Result<types::Handlers, String> {
        panic::set_hook(Box::new(|info| report::stop(&describe(info))));
        let running = Running::start().map_err(|error| error.0)?;
        let names = running.names();
        let is_first = self.0.set(running).is_ok();
        assert!(is_first, "a mod only starts once");
        Ok(types::Handlers {
            changes: names.changes,
            commands: names.commands,
        })
    }

    pub fn change(&self, handler: u32, change: types::Change) -> Result<(), String> {
        let change = Change {
            at: place(change.at),
            before: Material(change.before),
        };
        let result = self.running().change(handler as usize, &change);
        result.map_err(|error| error.0)
    }

    pub fn command(
        &self,
        handler: u32,
        caller: types::Caller,
        content: &[u8],
    ) -> Result<(), String> {
        let target = |target: types::Target| Target {
            at: place(target.at),
            micro: target.micro.map(micro_pos),
        };
        let caller = Caller {
            player: player_id(caller.player),
            target: caller.target.map(target),
        };
        let result = self.running().command(handler as usize, &caller, content);
        result.map_err(|error| error.0)
    }

    fn running(&self) -> &Running<M> {
        self.0.get().expect("the engine starts a mod first")
    }
}

/// Why a mod has crashed. Otherwise, nobody would ever see it.
pub(crate) fn describe(info: &PanicHookInfo<'_>) -> String {
    let what = info.payload_as_str().unwrap_or("it panicked");
    match info.location() {
        Some(at) => {
            let file = at.file().replace('\\', "/");
            format!("{file}:{}: {what}", at.line())
        }
        None => what.to_owned(),
    }
}

// What a mod calls

pub fn material(name: &str) -> Result<Material, String> {
    content::find_material(name).map(Material)
}

pub fn has(id: &str) -> Result<bool, String> {
    content::has_mod(id)
}

pub fn property(name: &str, kind: Kind) -> Result<Vec<Option<Any>>, String> {
    let values = content::get_property(name, to_kind(kind))?;
    Ok(values.into_iter().map(|value| value.map(any)).collect())
}

pub fn field(owner: Owner, state: &str, name: &str, kind: Kind) -> Result<u32, String> {
    let owner = match owner {
        Owner::World => types::Owner::World,
        Owner::Player => types::Owner::Player,
        Owner::Voxel => types::Owner::Voxel,
    };
    content::find_field(owner, state, name, to_kind(kind))
}

pub fn cell(at: Place) -> Option<Cell> {
    Some(match game::get_cell(to_place(at))? {
        types::Cell::Whole(material) => Cell::Whole(Material(material)),
        types::Cell::Refined(parent) => Cell::Refined(Material(parent)),
    })
}

pub fn set(at: Place, material: Material) -> Result<bool, String> {
    game::set_cell(to_place(at), material.0)
}

pub fn micro(at: Place, micro: MicroPos) -> Option<Material> {
    game::get_micro(to_place(at), micro.into()).map(Material)
}

pub fn set_micro(at: Place, micro: MicroPos, material: Material) -> Result<bool, String> {
    game::set_micro(to_place(at), micro.into(), material.0)
}

pub fn brick(at: Place) -> Option<Brick> {
    let cells = game::get_brick(to_place(at))?;
    let cells = cells.into_iter().map(Material).collect();
    Some(Brick { cells })
}

pub fn set_brick(at: Place, parent: Material, brick: &Brick) -> Result<bool, String> {
    let cells: Vec<_> = brick.cells.iter().map(|material| material.0).collect();
    game::set_brick(to_place(at), parent.0, &cells)
}

pub fn players() -> Vec<Player> {
    let player = |player: types::Player| Player {
        id: player_id(player.id),
        space: SpaceId(player.space),
        feet: player.feet.into(),
        width: player.width,
        height: player.height,
    };
    game::get_players().into_iter().map(player).collect()
}

pub fn time() -> WorldTime {
    WorldTime(game::get_time())
}

pub fn get(field: u32, of: Subject) -> Result<Any, String> {
    game::get_value(field, subject(of)).map(any)
}

pub fn put(field: u32, of: Subject, value: Any) -> Result<(), String> {
    let value = match value {
        Any::Bool(value) => types::Value::Boolean(value),
        Any::Integer(number) => types::Value::Integer(number),
        Any::Number(number) => types::Value::Number(number),
        Any::Text(text) => types::Value::Text(text),
        Any::Material(material) => types::Value::Material(material.0),
        Any::Color(color) => types::Value::Color(color.into()),
        Any::Bytes(bytes) => types::Value::Bytes(bytes),
    };
    game::set_value(field, subject(of), &value)
}

pub fn log(line: &str) {
    report::log(line);
}

// Types

fn place(at: types::Place) -> Place {
    Place {
        space: SpaceId(at.space),
        x: at.x,
        y: at.y,
        z: at.z,
    }
}

fn to_place(at: Place) -> types::Place {
    types::Place {
        space: at.space.0,
        x: at.x,
        y: at.y,
        z: at.z,
    }
}

fn micro_pos(index: u16) -> MicroPos {
    MicroPos::try_from(index).expect("the engine only gives microvoxels that exist")
}

fn player_id(id: types::PlayerId) -> PlayerId {
    PlayerId(u128::from(id.high) << 64 | u128::from(id.low))
}

fn to_player_id(id: PlayerId) -> types::PlayerId {
    types::PlayerId {
        high: (id.0 >> 64) as u64,
        low: id.0 as u64,
    }
}

fn subject(of: Subject) -> types::Subject {
    match of {
        Subject::World => types::Subject::World,
        Subject::Player(player) => types::Subject::Player(to_player_id(player)),
        Subject::Voxel(at) => types::Subject::Voxel(to_place(at)),
    }
}

fn to_kind(kind: Kind) -> types::Kind {
    match kind {
        Kind::Bool => types::Kind::Boolean,
        Kind::Integer => types::Kind::Integer,
        Kind::Number => types::Kind::Number,
        Kind::Text => types::Kind::Text,
        Kind::Material => types::Kind::Material,
        Kind::Color => types::Kind::Color,
        Kind::Bytes => types::Kind::Bytes,
    }
}

fn any(value: types::Value) -> Any {
    match value {
        types::Value::Boolean(value) => Any::Bool(value),
        types::Value::Integer(number) => Any::Integer(number),
        types::Value::Number(number) => Any::Number(number),
        types::Value::Text(text) => Any::Text(text),
        types::Value::Material(material) => Any::Material(Material(material)),
        types::Value::Color(color) => Any::Color(color.into()),
        types::Value::Bytes(bytes) => Any::Bytes(bytes),
    }
}
