//! For tests of a mod, which run outside of any sandbox. The answers come from the same code of
//! the server as those for a sandbox. Everything here only translates types.

use std::{cell::RefCell, sync::Arc};

use hs_core::{
    pos::{InSpace, MicroPos, VoxelPos},
    time::WorldTime,
};
use hs_mod::{FieldId, Plain, PlainKind};
use hs_server::{Access, Person, Shape, Transaction, inside, voxel};
use hs_world::material::MaterialId;

use crate::{
    types::{Brick, Cell, Material, Place, Player},
    value::{Any, Kind, Owner, Subject},
};

thread_local! {
    /// Whose code is running on this thread.
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

struct Current {
    access: Arc<Access>,
    /// Only there while a handler runs.
    transaction: Option<Transaction>,
}

struct Leave;

impl Drop for Leave {
    fn drop(&mut self) {
        CURRENT.take();
    }
}

/// Runs something that may call the functions below. The world can only be used if there is a
/// transaction, which is given back.
pub(crate) fn enter<R>(
    access: &Arc<Access>,
    transaction: Option<Transaction>,
    run: impl FnOnce() -> R,
) -> (Option<Transaction>, R) {
    let current = Current {
        access: access.clone(),
        transaction,
    };
    let before = CURRENT.replace(Some(current));
    assert!(
        before.is_none(),
        "code of a mod cannot run inside of other code"
    );
    // The next test may run on the same thread, even if this one panics.
    let _leave = Leave;
    let result = run();
    let current = CURRENT.take().expect("nobody else takes it away");
    (current.transaction, result)
}

fn ask<R>(ask: impl FnOnce(&Access) -> R) -> R {
    CURRENT.with_borrow(|current| {
        let current = current.as_ref().expect("only the game can start a mod");
        ask(&current.access)
    })
}

fn read<R>(read: impl FnOnce(&Access, &Transaction) -> R) -> R {
    write(|access, transaction| read(access, transaction))
}

fn write<R>(write: impl FnOnce(&Access, &mut Transaction) -> R) -> R {
    CURRENT.with_borrow_mut(|current| {
        let Some(Current {
            access,
            transaction: Some(transaction),
        }) = current
        else {
            panic!("the world can only be used while a handler runs");
        };
        write(access, transaction)
    })
}

// What a mod calls

pub fn material(name: &str) -> Result<Material, String> {
    ask(|access| access.lookup.material(name)).map(from_id)
}

pub fn has(id: &str) -> Result<bool, String> {
    ask(|access| access.lookup.has(id))
}

pub fn property(name: &str, kind: Kind) -> Result<Vec<Option<Any>>, String> {
    let values = ask(|access| access.lookup.property(name, plain_kind(kind)))?;
    Ok(values.into_iter().map(|value| value.map(any)).collect())
}

pub fn field(owner: Owner, state: &str, name: &str, kind: Kind) -> Result<u32, String> {
    let owner = match owner {
        Owner::World => hs_mod::Owner::World,
        Owner::Player => hs_mod::Owner::Player,
        Owner::Voxel => hs_mod::Owner::Voxel,
    };
    let field = ask(|access| access.field(owner, state, name, plain_kind(kind)))?;
    Ok(field.0)
}

pub fn cell(at: Place) -> Option<Cell> {
    Some(match read(|access, world| access.cell(world, pos(at)))? {
        Shape::Whole(material) => Cell::Whole(from_id(material)),
        Shape::Refined(parent) => Cell::Refined(from_id(parent)),
    })
}

pub fn set(at: Place, material: Material) -> Result<bool, String> {
    write(|access, world| access.set(world, pos(at), id(material)))
}

pub fn micro(at: Place, micro: MicroPos) -> Option<Material> {
    read(|access, world| access.micro(world, pos(at), micro)).map(from_id)
}

pub fn set_micro(at: Place, micro: MicroPos, material: Material) -> Result<bool, String> {
    write(|access, world| access.set_micro(world, pos(at), micro, id(material)))
}

pub fn brick(at: Place) -> Option<Brick> {
    let cells = read(|access, world| access.brick(world, pos(at)))?;
    let cells = cells.into_iter().map(from_id).collect();
    Some(Brick { cells })
}

pub fn set_brick(at: Place, parent: Material, brick: &Brick) -> Result<bool, String> {
    let cells: Vec<_> = brick.cells.iter().copied().map(id).collect();
    write(|access, world| access.set_brick(world, pos(at), id(parent), &cells))
}

pub fn players() -> Vec<Player> {
    let player = |person: Person| Player {
        id: person.id,
        space: person.space,
        feet: person.feet.into(),
        width: person.width,
        height: person.height,
    };
    let people = read(|access, world| access.players(world));
    people.into_iter().map(player).collect()
}

pub fn time() -> WorldTime {
    read(|access, world| access.time(world))
}

pub fn get(field: u32, of: Subject) -> Result<Any, String> {
    let of = subject(of)?;
    read(|access, world| access.get(world, FieldId(field), of)).map(any)
}

pub fn put(field: u32, of: Subject, value: Any) -> Result<(), String> {
    let of = subject(of)?;
    let value = match value {
        Any::Bool(value) => Plain::Bool(value),
        Any::Integer(number) => Plain::Integer(number),
        Any::Number(number) => Plain::Number(number),
        Any::Text(text) => Plain::Text(text.into()),
        Any::Material(material) => Plain::Material(id(material)),
        Any::Color(color) => Plain::Color(color),
        Any::Bytes(bytes) => Plain::Bytes(bytes.into()),
    };
    write(|access, world| access.put(world, FieldId(field), of, value))
}

pub fn log(line: &str) {
    println!("{line}");
}

// Types

pub(crate) fn from_pos(at: InSpace<VoxelPos>) -> Place {
    Place {
        space: at.space,
        x: at.pos.x(),
        y: at.pos.y(),
        z: at.pos.z(),
    }
}

pub(crate) fn pos(at: Place) -> Option<InSpace<VoxelPos>> {
    voxel(at.space.0, [at.x, at.y, at.z])
}

fn subject(of: Subject) -> Result<hs_server::Subject, String> {
    Ok(match of {
        Subject::World => hs_server::Subject::World,
        Subject::Player(player) => hs_server::Subject::Player(player),
        Subject::Voxel(at) => hs_server::Subject::Voxel(inside(pos(at))?),
    })
}

pub(crate) fn from_id(material: MaterialId) -> Material {
    Material(material.0)
}

pub(crate) fn id(material: Material) -> MaterialId {
    MaterialId(material.0)
}

pub(crate) fn plain_kind(kind: Kind) -> PlainKind {
    match kind {
        Kind::Bool => PlainKind::Bool,
        Kind::Integer => PlainKind::Integer,
        Kind::Number => PlainKind::Number,
        Kind::Text => PlainKind::Text,
        Kind::Material => PlainKind::Material,
        Kind::Color => PlainKind::Color,
        Kind::Bytes => PlainKind::Bytes,
    }
}

pub(crate) fn any(value: Plain) -> Any {
    match value {
        Plain::Bool(value) => Any::Bool(value),
        Plain::Integer(number) => Any::Integer(number),
        Plain::Number(number) => Any::Number(number),
        Plain::Text(text) => Any::Text(text.to_string()),
        Plain::Material(material) => Any::Material(from_id(material)),
        Plain::Color(color) => Any::Color(color),
        Plain::Bytes(bytes) => Any::Bytes(bytes.to_vec()),
    }
}
