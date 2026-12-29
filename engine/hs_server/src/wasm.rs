//! Runs the code of mods in a sandbox, and answers what it asks for.

use std::sync::{Arc, LazyLock};

use hs_core::{
    id::PlayerId,
    pos::{InSpace, MicroPos, VoxelPos},
};
use hs_mod::{
    Content, Module, Plain, PlainKind, Problem, Problems,
    sandbox::{Inside, Interface, Limits, Runtime, Stopped, charge},
};
use hs_world::material::MaterialId;
use wasmtime::{
    Store, StoreContextMut,
    component::{ComponentNamedList, Lift, Linker, LinkerInstance, Lower},
};

use crate::{
    access::{Access, Person, Shape, voxel},
    memory::FieldId,
    mods::{Call, Code, Fault, Handlers, Mods},
    transaction::Transaction,
};

use bindings::{ServerMod, ServerModPre, heartstead::server::types};

mod bindings {
    wasmtime::component::bindgen!({
        world: "server-mod",
        path: "../../wit",
    });
}

static INTERFACE: LazyLock<Interface> = LazyLock::new(|| {
    let file = include_str!("../../../wit/server.wit");
    Interface::of(file).expect("it says which version it has")
});

// How many instructions a call to the engine counts as. Measured, so that a mod cannot take longer
// by calling the engine than by calculating.

/// For anything at all.
const CALL: u64 = 1_000;
/// For finding something in the world.
const WORLD: u64 = 1_500;
/// For changing something in the world.
const CHANGE: u64 = 3_000;
/// For looking at all microvoxels of a voxel.
const BRICK: u64 = 50_000;
/// For changing all of them.
const NEW_BRICK: u64 = 600_000;
/// For one player.
const PLAYER: u64 = 1_000;
/// For one value of a list.
const ENTRY: u64 = 500;
/// For each byte of texts and similar.
const BYTE: u64 = 2;

/// Bytes of a line that a mod writes to the log. The rest is left out.
const MAX_LINE: usize = 4096;
/// How many lines a call can write to the log. The rest is left out.
const MAX_LINES: usize = 1000;

type InMod = Inside<Guest>;

/// What belongs to a running mod.
struct Guest {
    access: Arc<Access>,
    /// Only there while a handler runs.
    transaction: Option<Transaction>,
    lines: Vec<String>,
    /// How many instructions the current call to the engine counts as.
    owed: u64,
}

/// The code of one mod.
struct Sandboxed {
    runtime: Runtime,
    program: ServerModPre<InMod>,
    access: Arc<Access>,
    /// `None` after a crash, because its memory can then hold anything.
    running: Option<(Store<InMod>, ServerMod)>,
    lines: Vec<String>,
}

impl Mods {
    /// Loads the code of all mods, and starts it. Reports everything that is wrong with any of
    /// them.
    pub fn load(content: Arc<Content>, limits: Limits) -> Result<Self, Problems> {
        let runtime = Runtime::new(limits);
        let mut linker = Linker::new(runtime.engine());
        link(&mut linker).expect("the interface has everything that is linked");
        let mut codes: Vec<(usize, Box<dyn Code>)> = vec![];
        let mut problems = vec![];
        for (by, one) in content.mods().iter().enumerate() {
            let result = match &one.code {
                Module::None => continue,
                Module::NotBuilt => {
                    let how = "`cargo xtask play` builds the code of all mods and starts the game";
                    Err((one.folder.clone(), format!("its code is not built; {how}")))
                }
                Module::Built(bytes) => {
                    let program = runtime.compile(bytes, &INTERFACE).and_then(|component| {
                        let program = linker.instantiate_pre(&component);
                        let program = program.and_then(ServerModPre::new);
                        program.map_err(|error| format!("the code does not fit: {error:#}"))
                    });
                    program.map_err(|problem| (format!("{}/server.wasm", one.folder), problem))
                }
            };
            match result {
                Ok(program) => {
                    let code = Sandboxed {
                        runtime: runtime.clone(),
                        program,
                        access: Arc::new(Access::new(content.clone(), by)),
                        running: None,
                        lines: vec![],
                    };
                    codes.push((by, Box::new(code)));
                }
                Err((file, message)) => problems.push(Problem {
                    file,
                    line: None,
                    field: String::new(),
                    message,
                }),
            }
        }
        match problems.is_empty() {
            true => Self::new(content, codes),
            false => Err(Problems {
                list: problems,
                more: 0,
            }),
        }
    }
}

impl Sandboxed {
    /// Starts it from the beginning, with nothing in its memory. The same code in the same game
    /// wants to handle the same every time.
    fn restart(&mut self) -> Result<Handlers, String> {
        let mut store = self.runtime.store(Guest {
            access: self.access.clone(),
            transaction: None,
            lines: vec![],
            owed: 0,
        });
        self.runtime.refill(&mut store);
        let started = (self.program.instantiate(&mut store)).and_then(|instance| {
            let handlers = instance.heartstead_server_code().call_start(&mut store)?;
            Ok((instance, handlers))
        });
        self.lines.append(&mut store.data_mut().data.lines);
        let (instance, handlers) = started.map_err(|error| self.runtime.explain(&store, &error))?;
        let handlers = handlers?;
        self.running = Some((store, instance));
        Ok(Handlers {
            changes: handlers.changes,
            commands: handlers.commands,
        })
    }
}

impl Code for Sandboxed {
    fn start(&mut self) -> Result<Handlers, String> {
        self.restart()
    }

    fn call(
        &mut self,
        handler: usize,
        call: Call<'_>,
        transaction: Transaction,
    ) -> (Transaction, Result<(), Fault>) {
        if self.running.is_none()
            && let Err(why) = self.restart()
        {
            let why = format!("it does not start any more: {why}");
            return (transaction, Err(Fault::Broken(why)));
        }
        let (store, instance) = self.running.as_mut().expect("it was just started");
        self.runtime.refill(store);
        store.data_mut().data.transaction = Some(transaction);
        let handler = u32::try_from(handler).expect("their number is limited");
        let code = instance.heartstead_server_code();
        let result = match call {
            Call::Change(change) => {
                let change = types::Change {
                    at: to_place(change.at),
                    before: change.before.0,
                };
                code.call_handle_change(&mut *store, handler, change)
            }
            Call::Command(caller, content) => {
                let target = |target: hs_sim::movement::Target| types::Target {
                    at: to_place(target.at),
                    micro: target.micro.map(Into::into),
                };
                let caller = types::Caller {
                    player: to_player_id(caller.player),
                    target: caller.target.map(target),
                };
                code.call_handle_command(&mut *store, handler, caller, content)
            }
        };
        let guest = &mut store.data_mut().data;
        let transaction = guest.transaction.take().expect("it was there before");
        self.lines.append(&mut guest.lines);
        let result = match result {
            Ok(result) => result.map_err(Fault::Refused),
            Err(error) => {
                let why = self.runtime.explain(store, &error);
                self.running = None;
                Err(Fault::Broken(why))
            }
        };
        (transaction, result)
    }

    fn log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }
}

// What a mod can call

/// Offers a function that returns something to mods.
fn offer<P, R>(
    to: &mut LinkerInstance<'_, InMod>,
    name: &str,
    cost: u64,
    run: impl Fn(&mut Guest, P) -> wasmtime::Result<R> + Send + Sync + 'static,
) -> wasmtime::Result<()>
where
    P: ComponentNamedList + Lift + 'static,
    (R,): ComponentNamedList + Lower + 'static,
{
    offer_all(to, name, cost, move |guest, params| {
        Ok((run(guest, params)?,))
    })
}

/// Offers a function that returns any number of things. What it needs is taken from the
/// instructions of the mod: a part before, and afterwards what it owes.
fn offer_all<P, R>(
    to: &mut LinkerInstance<'_, InMod>,
    name: &str,
    cost: u64,
    run: impl Fn(&mut Guest, P) -> wasmtime::Result<R> + Send + Sync + 'static,
) -> wasmtime::Result<()>
where
    P: ComponentNamedList + Lift + 'static,
    R: ComponentNamedList + Lower + 'static,
{
    to.func_wrap(
        name,
        move |mut store: StoreContextMut<'_, InMod>, params: P| {
            charge(&mut store, CALL + cost)?;
            let guest = &mut store.data_mut().data;
            guest.owed = 0;
            let result = run(guest, params)?;
            let owed = guest.owed;
            charge(&mut store, owed)?;
            Ok(result)
        },
    )
}

/// Ends the call.
fn stop(why: impl Into<String>) -> wasmtime::Error {
    Stopped(why.into()).into()
}

fn link(linker: &mut Linker<InMod>) -> wasmtime::Result<()> {
    let name = |interface: &str| format!("{}/{interface}@{}", INTERFACE.package, INTERFACE.version);

    let mut content = linker.instance(&name("content"))?;
    let to = &mut content;
    offer(to, "find-material", 0, |guest, (name,): (String,)| {
        guest.owe_bytes(name.len());
        Ok(guest
            .access
            .lookup
            .material(&name)
            .map(|material| material.0))
    })?;
    offer(to, "has-mod", 0, |guest, (id,): (String,)| {
        guest.owe_bytes(id.len());
        Ok(guest.access.lookup.has(&id))
    })?;
    offer(
        to,
        "get-property",
        0,
        |guest, (name, kind): (String, types::Kind)| {
            guest.owe_bytes(name.len());
            let values = guest.access.lookup.property(&name, plain_kind(kind));
            Ok(values.map(|values| {
                let values: Vec<_> = values
                    .into_iter()
                    .map(|value| value.map(from_plain))
                    .collect();
                for value in &values {
                    guest.owed += ENTRY;
                    guest.owe_bytes(value.as_ref().map_or(0, size));
                }
                values
            }))
        },
    )?;
    type Field = (types::Owner, String, String, types::Kind);
    offer(
        to,
        "find-field",
        0,
        |guest, (owner, state, name, kind): Field| {
            guest.owe_bytes(state.len() + name.len());
            let owner = match owner {
                types::Owner::World => hs_mod::Owner::World,
                types::Owner::Player => hs_mod::Owner::Player,
            };
            let field = guest.access.field(owner, &state, &name, plain_kind(kind));
            Ok(field.map(|field| field.0))
        },
    )?;

    let mut game = linker.instance(&name("game"))?;
    let to = &mut game;
    offer(to, "get-cell", WORLD, |guest, (at,): (types::Place,)| {
        let (access, world) = guest.world()?;
        Ok(access.cell(world, place(at)).map(|cell| match cell {
            Shape::Whole(material) => types::Cell::Whole(material.0),
            Shape::Refined(parent) => types::Cell::Refined(parent.0),
        }))
    })?;
    offer(
        to,
        "set-cell",
        CHANGE,
        |guest, (at, material): (types::Place, u16)| {
            let (access, world) = guest.world()?;
            Ok(access.set(world, place(at), MaterialId(material)))
        },
    )?;
    offer(
        to,
        "get-micro",
        WORLD,
        |guest, (at, micro): (types::Place, u16)| {
            let (access, world) = guest.world()?;
            let material = access.micro(world, place(at), micro_pos(micro)?);
            Ok(material.map(|material| material.0))
        },
    )?;
    type Micro = (types::Place, u16, u16);
    offer(
        to,
        "set-micro",
        CHANGE,
        |guest, (at, micro, material): Micro| {
            let (access, world) = guest.world()?;
            let micro = micro_pos(micro)?;
            Ok(access.set_micro(world, place(at), micro, MaterialId(material)))
        },
    )?;
    offer(to, "get-brick", BRICK, |guest, (at,): (types::Place,)| {
        let (access, world) = guest.world()?;
        let cells = access.brick(world, place(at));
        Ok(cells.map(|cells| {
            cells
                .into_iter()
                .map(|material| material.0)
                .collect::<Vec<_>>()
        }))
    })?;
    type Brick = (types::Place, u16, Vec<u16>);
    offer(
        to,
        "set-brick",
        NEW_BRICK,
        |guest, (at, parent, cells): Brick| {
            let (access, world) = guest.world()?;
            if cells.len() != MicroPos::COUNT {
                let wrong = format!(
                    "a voxel has {} microvoxels, not {}",
                    MicroPos::COUNT,
                    cells.len()
                );
                return Err(stop(wrong));
            }
            let cells: Vec<_> = cells.into_iter().map(MaterialId).collect();
            Ok(access.set_brick(world, place(at), MaterialId(parent), &cells))
        },
    )?;
    offer(to, "get-players", WORLD, |guest, (): ()| {
        let (access, world) = guest.world()?;
        let players = access.players(world);
        guest.owed += PLAYER * players.len() as u64;
        Ok(players.into_iter().map(player).collect::<Vec<_>>())
    })?;
    offer(to, "get-time", 0, |guest, (): ()| {
        let (access, world) = guest.world()?;
        Ok(access.time(world).0)
    })?;
    type Get = (u32, Option<types::PlayerId>);
    offer(to, "get-value", WORLD, |guest, (field, player): Get| {
        let (access, world) = guest.world()?;
        let value = access.get(world, FieldId(field), player.map(player_id));
        let value = value.map(from_plain);
        guest.owe_bytes(value.as_ref().map_or(0, size));
        Ok(value)
    })?;
    type Set = (u32, Option<types::PlayerId>, types::Value);
    offer(
        to,
        "set-value",
        WORLD,
        |guest, (field, player, value): Set| {
            guest.owe_bytes(size(&value));
            let (access, world) = guest.world()?;
            let (field, player) = (FieldId(field), player.map(player_id));
            Ok(access.put(world, field, player, to_plain(value)))
        },
    )?;

    let mut report = linker.instance(&name("report"))?;
    let to = &mut report;
    offer_all(to, "log", 0, |guest, (line,): (String,)| {
        guest.owe_bytes(line.len());
        add(&mut guest.lines, line);
        Ok(())
    })?;
    offer_all(to, "stop", 0, |_, (why,): (String,)| {
        Err::<(), _>(stop(why))
    })
}

impl Guest {
    fn world(&mut self) -> wasmtime::Result<(&Access, &mut Transaction)> {
        match &mut self.transaction {
            Some(transaction) => Ok((&self.access, transaction)),
            None => Err(stop("the world can only be used while a handler runs")),
        }
    }

    fn owe_bytes(&mut self, count: usize) {
        self.owed += BYTE * count as u64;
    }
}

/// Leaves out whatever is too much for the memory of the server.
fn add(lines: &mut Vec<String>, line: String) {
    if lines.len() < MAX_LINES {
        // A copy, because a shortened text still takes as much memory as before.
        lines.push(line[..line.floor_char_boundary(MAX_LINE)].to_owned());
    }
}

// Types

fn place(at: types::Place) -> Option<InSpace<VoxelPos>> {
    voxel(at.space, [at.x, at.y, at.z])
}

fn to_place(at: InSpace<VoxelPos>) -> types::Place {
    types::Place {
        space: at.space.0,
        x: at.pos.x(),
        y: at.pos.y(),
        z: at.pos.z(),
    }
}

fn micro_pos(index: u16) -> wasmtime::Result<MicroPos> {
    MicroPos::try_from(index).map_err(|error| stop(error.to_string()))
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

fn player(person: Person) -> types::Player {
    types::Player {
        id: to_player_id(person.id),
        space: person.space.0,
        feet: person.feet.into(),
        width: person.width,
        height: person.height,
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

fn to_plain(value: types::Value) -> Plain {
    match value {
        types::Value::Boolean(value) => Plain::Bool(value),
        types::Value::Integer(number) => Plain::Integer(number),
        types::Value::Number(number) => Plain::Number(number),
        types::Value::Text(text) => Plain::Text(text.into()),
        types::Value::Material(material) => Plain::Material(MaterialId(material)),
        types::Value::Color(color) => Plain::Color(color.into()),
        types::Value::Bytes(bytes) => Plain::Bytes(bytes.into()),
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

/// The bytes that have to be copied.
fn size(value: &types::Value) -> usize {
    match value {
        types::Value::Text(text) => text.len(),
        types::Value::Bytes(bytes) => bytes.len(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_call_writes_to_the_log_takes_little_memory() {
        let mut lines = vec![];
        // The limit is in the middle of a letter.
        let long = format!("a{}", "\u{e4}".repeat(MAX_LINE));
        for _ in 0..MAX_LINES + 5 {
            add(&mut lines, long.clone());
        }
        let bytes: usize = lines.iter().map(String::capacity).sum();
        assert_eq!((lines.len(), lines[0].len()), (MAX_LINES, MAX_LINE - 1));
        assert!(bytes <= MAX_LINES * MAX_LINE);
        lines.clear();
        add(&mut lines, "short".into());
        assert_eq!(lines, ["short"]);
    }
}
