//! How a world is written down.
//!
//! These types are what stands in the saves of players, so they are not those that the server
//! works with. Whoever changes one of them has to raise [`FORMAT`], keep the old one, and convert
//! what older versions of the game have written.

use std::{borrow::Cow, collections::BTreeMap};

use glam::DVec3;
use hs_core::{
    id::{Name, PlayerId},
    pos::{ChunkPos, InSpace, LocalPos, SpaceId, VoxelPos},
    rng::Seed,
    time::WorldTime,
};
use hs_mod::{
    FieldId, KnownField, KnownMaterial, Numbers, Owner, Plain, PlainKind, Value,
    worldgen::{Asked, StoredGenerator, StoredWorldgen},
};
use hs_persist::{Reader, Record, Records, SaveError, Table};
use hs_sim::movement::{Abilities, Ability, Body, Button, Climb, Flight, Mover};
use hs_world::{chunk::Chunk, encode::Codec, material::MaterialId};
use serde::{Deserialize, Serialize};

use super::{About, UsedMod};
use crate::{
    memory::{ChunkState, Subject},
    mods::Change,
};

/// Of new records. Older ones can still be read.
pub const FORMAT: u32 = 1;

// The records about the world as a whole
const ABOUT: &[u8] = b"about";
const MODS: &[u8] = b"mods";
const LAND: &[u8] = b"land";
const TIME: &[u8] = b"time";
const WAITING: &[u8] = b"waiting";
const ABILITIES: &[u8] = b"abilities";

#[derive(Serialize, Deserialize)]
struct AboutRecord {
    seed: u64,
    max_refined: u64,
    save_all: bool,
}

#[derive(Serialize, Deserialize)]
struct ModRecord<'a> {
    id: Cow<'a, str>,
    version: Cow<'a, str>,
}

#[derive(Serialize, Deserialize)]
struct MaterialRecord {
    name: Name,
    solid: bool,
}

#[derive(Serialize, Deserialize)]
struct FieldRecord<'a> {
    owner: OwnerRecord,
    state: Name,
    name: Cow<'a, str>,
}

#[derive(Serialize, Deserialize)]
enum OwnerRecord {
    Voxel,
    Object,
    Entity,
    Item,
    Player,
    World,
}

#[derive(Serialize, Deserialize)]
struct LandRecord {
    materials: u32,
}

/// Compressed.
#[derive(Serialize, Deserialize)]
struct GeneratorRecord<'a> {
    mod_id: Cow<'a, str>,
    #[serde(borrow, with = "serde_bytes")]
    code: &'a [u8],
    asked: Vec<AskedRecord<'a>>,
}

#[derive(Serialize, Deserialize)]
enum AskedRecord<'a> {
    Material(Cow<'a, str>, Result<u16, Cow<'a, str>>),
    Mod(Cow<'a, str>, Result<bool, Cow<'a, str>>),
    Property {
        name: Cow<'a, str>,
        kind: PlainKindRecord,
        #[serde(borrow)]
        values: Result<Vec<Option<PlainRecord<'a>>>, Cow<'a, str>>,
    },
}

#[derive(Serialize, Deserialize)]
enum PlainKindRecord {
    Bool,
    Integer,
    Number,
    Text,
    Material,
    Color,
    Bytes,
}

#[derive(Serialize, Deserialize)]
enum PlainRecord<'a> {
    Bool(bool),
    Integer(i64),
    Number(f64),
    Text(Cow<'a, str>),
    Material(u16),
    Color([u8; 3]),
    #[serde(borrow, with = "serde_bytes")]
    Bytes(&'a [u8]),
}

#[derive(Serialize, Deserialize)]
enum ValueRecord<'a> {
    Bool(bool),
    Integer(i64),
    Number(f64),
    Text(Cow<'a, str>),
    Choice(Cow<'a, str>),
    Material(Name),
    Color([u8; 3]),
    #[serde(borrow, with = "serde_bytes")]
    Bytes(&'a [u8]),
}

#[derive(Serialize, Deserialize)]
struct PlayerRecord<'a> {
    space: u32,
    at: [f64; 3],
    velocity: [f64; 3],
    on_ground: bool,
    crouched: bool,
    at_edge: bool,
    button: ButtonRecord,
    climb: Option<ClimbRecord>,
    /// `None` if they are those that everybody has.
    #[serde(borrow)]
    abilities: Option<AbilitiesRecord<'a>>,
}

#[derive(Serialize, Deserialize)]
enum ButtonRecord {
    Free,
    Jumping,
    Reaching,
    Used,
}

#[derive(Serialize, Deserialize)]
struct ClimbRecord {
    along_x: bool,
    edge: f64,
    top: f64,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct AbilitiesRecord<'a> {
    #[serde(borrow)]
    numbers: BTreeMap<Cow<'a, str>, f64>,
    /// The speed, and the speed while sprinting.
    flying: Option<[f64; 2]>,
}

/// The place in a chunk, the field, and its value. All of them together are compressed.
type StateRecord<'a> = Vec<(u16, u32, ValueRecord<'a>)>;

/// The space, the place, and what was there before. All of them together are compressed.
type WaitingRecord = Vec<(u32, [i64; 3], u16)>;

#[derive(Serialize, Deserialize)]
struct ChunkRecord<'a> {
    /// In the format of the network.
    #[serde(borrow, with = "serde_bytes")]
    voxels: &'a [u8],
    /// Empty if there is none.
    #[serde(borrow, with = "serde_bytes")]
    state: &'a [u8],
}

fn write(record: &impl Serialize) -> Vec<u8> {
    postcard::to_stdvec(record).expect("everything in here can be written")
}

fn write_packed(record: &impl Serialize) -> Vec<u8> {
    const FASTEST: i32 = 1;
    zstd::encode_all(&*write(record), FASTEST).expect("the output grows as needed")
}

fn damaged(what: impl Into<String>) -> SaveError {
    SaveError::Damaged(what.into())
}

fn read<'a, T: Deserialize<'a>>(bytes: &'a [u8], what: &str) -> Result<T, SaveError> {
    match postcard::take_from_bytes(bytes) {
        Ok((record, [])) => Ok(record),
        _ => Err(damaged(what)),
    }
}

/// The content of a record.
fn data<'a>(record: &'a Record, what: &str) -> Result<&'a [u8], SaveError> {
    match record.format {
        FORMAT => Ok(&record.data),
        _ => Err(damaged(what)),
    }
}

fn unpack(bytes: &[u8], what: &str) -> Result<Vec<u8>, SaveError> {
    zstd::decode_all(bytes).map_err(|_| damaged(what))
}

fn number_key(number: usize) -> [u8; 4] {
    u32::try_from(number)
        .expect("nothing has so many")
        .to_be_bytes()
}

/// All records of a table whose keys are the numbers from 0.
fn numbered(reader: &Reader, table: Table) -> Result<Vec<Record>, SaveError> {
    let all = reader.all(table)?.into_iter().enumerate();
    let checked = all.map(|(number, (key, record))| match key == number_key(number) {
        true => Ok(record),
        false => Err(damaged(format!("number {number} of {table:?}"))),
    });
    checked.collect()
}

pub fn put_about(records: &mut Records, about: &About) -> Result<(), SaveError> {
    let record = AboutRecord {
        seed: about.seed.0,
        max_refined: about.max_refined as u64,
        save_all: about.save_all,
    };
    records.put(Table::World, ABOUT, &write(&record))
}

/// `None` if nobody has created a world in there yet.
pub fn about(reader: &Reader) -> Result<Option<About>, SaveError> {
    let what = "what the world is like";
    let Some(record) = reader.get(Table::World, ABOUT)? else {
        return Ok(None);
    };
    let record: AboutRecord = read(data(&record, what)?, what)?;
    Ok(Some(About {
        seed: Seed(record.seed),
        max_refined: usize::try_from(record.max_refined).map_err(|_| damaged(what))?,
        save_all: record.save_all,
    }))
}

pub fn put_mods(records: &mut Records, mods: &[UsedMod]) -> Result<(), SaveError> {
    let list = mods.iter().map(|one| ModRecord {
        id: (&one.id).into(),
        version: (&one.version).into(),
    });
    records.put(Table::World, MODS, &write(&list.collect::<Vec<_>>()))
}

pub fn mods(reader: &Reader) -> Result<Vec<UsedMod>, SaveError> {
    let what = "the list of mods";
    let Some(record) = reader.get(Table::World, MODS)? else {
        return Ok(vec![]);
    };
    let list: Vec<ModRecord> = read(data(&record, what)?, what)?;
    let mods = list.into_iter().map(|one| UsedMod {
        id: one.id.into(),
        version: one.version.into(),
    });
    Ok(mods.collect())
}

pub fn put_material(
    records: &mut Records,
    number: usize,
    material: &KnownMaterial,
) -> Result<(), SaveError> {
    let record = MaterialRecord {
        name: material.name.clone(),
        solid: material.solid,
    };
    records.put(Table::Materials, &number_key(number), &write(&record))
}

pub fn put_field(
    records: &mut Records,
    number: usize,
    field: &KnownField,
) -> Result<(), SaveError> {
    let record = FieldRecord {
        owner: match field.owner {
            Owner::Voxel => OwnerRecord::Voxel,
            Owner::Object => OwnerRecord::Object,
            Owner::Entity => OwnerRecord::Entity,
            Owner::Item => OwnerRecord::Item,
            Owner::Player => OwnerRecord::Player,
            Owner::World => OwnerRecord::World,
        },
        state: field.state.clone(),
        name: (&field.name).into(),
    };
    records.put(Table::Fields, &number_key(number), &write(&record))
}

pub fn numbers(reader: &Reader) -> Result<Numbers, SaveError> {
    let what = "the names of all materials";
    let materials = numbered(reader, Table::Materials)?.into_iter().map(|one| {
        let record: MaterialRecord = read(data(&one, what)?, what)?;
        Ok(KnownMaterial {
            name: record.name,
            solid: record.solid,
        })
    });
    let what = "the names of all fields";
    let fields = numbered(reader, Table::Fields)?.into_iter().map(|one| {
        let record: FieldRecord = read(data(&one, what)?, what)?;
        Ok(KnownField {
            owner: match record.owner {
                OwnerRecord::Voxel => Owner::Voxel,
                OwnerRecord::Object => Owner::Object,
                OwnerRecord::Entity => Owner::Entity,
                OwnerRecord::Item => Owner::Item,
                OwnerRecord::Player => Owner::Player,
                OwnerRecord::World => Owner::World,
            },
            state: record.state,
            name: record.name.into(),
        })
    });
    Ok(Numbers {
        materials: materials.collect::<Result<_, SaveError>>()?,
        fields: fields.collect::<Result<_, SaveError>>()?,
    })
}

/// `before` is how many generators the save has until then.
pub fn put_land(
    records: &mut Records,
    land: &StoredWorldgen,
    before: usize,
) -> Result<(), SaveError> {
    let materials = u32::try_from(land.materials).expect("a world has fewer materials");
    records.put(Table::World, LAND, &write(&LandRecord { materials }))?;
    for (number, one) in land.generators.iter().enumerate() {
        let record = GeneratorRecord {
            mod_id: (&one.mod_id).into(),
            code: &one.code,
            asked: one.asked.iter().map(asked_record).collect(),
        };
        let record = write_packed(&record);
        records.put(Table::Generators, &number_key(number), &record)?;
    }
    for number in land.generators.len()..before {
        records.remove(Table::Generators, &number_key(number))?;
    }
    Ok(())
}

pub fn land(reader: &Reader) -> Result<Option<StoredWorldgen>, SaveError> {
    let what = "the generators of the world";
    let Some(record) = reader.get(Table::World, LAND)? else {
        return Ok(None);
    };
    let LandRecord { materials } = read(data(&record, what)?, what)?;
    let generators = numbered(reader, Table::Generators)?.into_iter().map(|one| {
        let plain = unpack(data(&one, what)?, what)?;
        let record: GeneratorRecord = read(&plain, what)?;
        Ok(StoredGenerator {
            mod_id: record.mod_id.into(),
            code: record.code.into(),
            asked: record.asked.into_iter().map(asked).collect(),
        })
    });
    Ok(Some(StoredWorldgen {
        materials: materials as usize,
        generators: generators.collect::<Result<_, SaveError>>()?,
    }))
}

fn asked_record(asked: &Asked) -> AskedRecord<'_> {
    fn answer<T: Copy, U>(
        answer: &Result<T, String>,
        write: impl FnOnce(T) -> U,
    ) -> Result<U, Cow<'_, str>> {
        answer
            .as_ref()
            .map(|value| write(*value))
            .map_err(Cow::from)
    }
    match asked {
        Asked::Material(name, material) => {
            AskedRecord::Material(name.into(), answer(material, |material| material.0))
        }
        Asked::Mod(id, is_there) => AskedRecord::Mod(id.into(), answer(is_there, |it| it)),
        Asked::Property(name, kind, values) => {
            let kind = match kind {
                PlainKind::Bool => PlainKindRecord::Bool,
                PlainKind::Integer => PlainKindRecord::Integer,
                PlainKind::Number => PlainKindRecord::Number,
                PlainKind::Text => PlainKindRecord::Text,
                PlainKind::Material => PlainKindRecord::Material,
                PlainKind::Color => PlainKindRecord::Color,
                PlainKind::Bytes => PlainKindRecord::Bytes,
            };
            let values = values.as_ref().map(|values| {
                let all = values.iter().map(|one| one.as_ref().map(plain_record));
                all.collect()
            });
            AskedRecord::Property {
                name: name.into(),
                kind,
                values: values.map_err(Cow::from),
            }
        }
    }
}

fn asked(record: AskedRecord) -> Asked {
    match record {
        AskedRecord::Material(name, answer) => {
            Asked::Material(name.into(), answer.map(MaterialId).map_err(Cow::into_owned))
        }
        AskedRecord::Mod(id, answer) => Asked::Mod(id.into(), answer.map_err(Cow::into_owned)),
        AskedRecord::Property { name, kind, values } => {
            let kind = match kind {
                PlainKindRecord::Bool => PlainKind::Bool,
                PlainKindRecord::Integer => PlainKind::Integer,
                PlainKindRecord::Number => PlainKind::Number,
                PlainKindRecord::Text => PlainKind::Text,
                PlainKindRecord::Material => PlainKind::Material,
                PlainKindRecord::Color => PlainKind::Color,
                PlainKindRecord::Bytes => PlainKind::Bytes,
            };
            let values = values.map(|values| {
                let all = values.into_iter().map(|one| one.map(plain));
                all.collect()
            });
            Asked::Property(name.into(), kind, values.map_err(Cow::into_owned))
        }
    }
}

fn plain_record(value: &Plain) -> PlainRecord<'_> {
    match value {
        Plain::Bool(value) => PlainRecord::Bool(*value),
        Plain::Integer(number) => PlainRecord::Integer(*number),
        Plain::Number(number) => PlainRecord::Number(*number),
        Plain::Text(text) => PlainRecord::Text((&**text).into()),
        Plain::Material(material) => PlainRecord::Material(material.0),
        Plain::Color(color) => PlainRecord::Color(*color),
        Plain::Bytes(bytes) => PlainRecord::Bytes(bytes),
    }
}

fn plain(record: PlainRecord) -> Plain {
    match record {
        PlainRecord::Bool(value) => Plain::Bool(value),
        PlainRecord::Integer(number) => Plain::Integer(number),
        PlainRecord::Number(number) => Plain::Number(number),
        PlainRecord::Text(text) => Plain::Text((&*text).into()),
        PlainRecord::Material(number) => Plain::Material(MaterialId(number)),
        PlainRecord::Color(color) => Plain::Color(color),
        PlainRecord::Bytes(bytes) => Plain::Bytes(bytes.into()),
    }
}

fn value_record(value: &Value) -> ValueRecord<'_> {
    match value {
        Value::Bool(value) => ValueRecord::Bool(*value),
        Value::Integer(number) => ValueRecord::Integer(*number),
        Value::Number(number) => ValueRecord::Number(*number),
        Value::Text(text) => ValueRecord::Text((&**text).into()),
        Value::Choice(text) => ValueRecord::Choice((&**text).into()),
        Value::Material(name) => ValueRecord::Material(name.clone()),
        Value::Color(color) => ValueRecord::Color(*color),
        Value::Bytes(bytes) => ValueRecord::Bytes(bytes),
    }
}

fn value(record: ValueRecord) -> Value {
    match record {
        ValueRecord::Bool(value) => Value::Bool(value),
        ValueRecord::Integer(number) => Value::Integer(number),
        ValueRecord::Number(number) => Value::Number(number),
        ValueRecord::Text(text) => Value::Text((&*text).into()),
        ValueRecord::Choice(text) => Value::Choice((&*text).into()),
        ValueRecord::Material(name) => Value::Material(name),
        ValueRecord::Color(color) => Value::Color(color),
        ValueRecord::Bytes(bytes) => Value::Bytes(bytes.into()),
    }
}

pub fn put_time(records: &mut Records, time: WorldTime) -> Result<(), SaveError> {
    records.put(Table::World, TIME, &write(&time.0))
}

/// The beginning if nobody has written it yet.
pub fn time(reader: &Reader) -> Result<WorldTime, SaveError> {
    let what = "the time";
    let record = reader.get(Table::World, TIME)?;
    let time = record.map(|record| read(data(&record, what)?, what));
    Ok(time.transpose()?.map_or_else(WorldTime::default, WorldTime))
}

pub fn put_waiting(records: &mut Records, waiting: &[Change]) -> Result<(), SaveError> {
    let list = waiting.iter().map(|Change { at, before }| {
        let InSpace { space, pos } = at;
        (space.0, [pos.x(), pos.y(), pos.z()], before.0)
    });
    let list: WaitingRecord = list.collect();
    records.put(Table::World, WAITING, &write_packed(&list))
}

pub fn waiting(reader: &Reader) -> Result<Vec<Change>, SaveError> {
    let what = "the changes that mods still have to hear of";
    let Some(record) = reader.get(Table::World, WAITING)? else {
        return Ok(vec![]);
    };
    let plain = unpack(data(&record, what)?, what)?;
    let list: WaitingRecord = read(&plain, what)?;
    let changes = list.into_iter().map(|(space, [x, y, z], before)| {
        let pos = VoxelPos::new(x, y, z).map_err(|_| damaged(what))?;
        let space = SpaceId(space);
        Ok(Change {
            at: InSpace { space, pos },
            before: MaterialId(before),
        })
    });
    changes.collect()
}

/// A value about a player or the world.
fn value_key(field: FieldId, player: Option<PlayerId>) -> Vec<u8> {
    let mut key = vec![];
    key.extend(player.iter().flat_map(|player| player.0.to_be_bytes()));
    key.extend(field.0.to_be_bytes());
    key
}

/// `None` if it is the default again.
pub fn put_value(
    records: &mut Records,
    field: FieldId,
    player: Option<PlayerId>,
    value: Option<&Value>,
) -> Result<(), SaveError> {
    let key = value_key(field, player);
    match value {
        Some(value) => records.put(Table::Values, &key, &write(&value_record(value))),
        None => records.remove(Table::Values, &key),
    }
}

/// Everything about players and the world.
pub fn values(reader: &Reader) -> Result<Vec<(FieldId, Subject, Value)>, SaveError> {
    let what = "what mods remember";
    let values = reader.all(Table::Values)?.into_iter().map(|(key, record)| {
        let (player, field) = key.split_last_chunk().ok_or_else(|| damaged(what))?;
        let subject = match player {
            [] => Subject::World,
            player => {
                let player = player.try_into().map_err(|_| damaged(what))?;
                Subject::Player(PlayerId(u128::from_be_bytes(player)))
            }
        };
        let field = FieldId(u32::from_be_bytes(*field));
        let value = value(read(data(&record, what)?, what)?);
        Ok((field, subject, value))
    });
    values.collect()
}

fn abilities_record(abilities: &Abilities) -> AbilitiesRecord<'static> {
    let numbers = Ability::ALL.iter();
    AbilitiesRecord {
        numbers: numbers
            .map(|ability| (ability.name.into(), ability.of(abilities)))
            .collect(),
        flying: (abilities.flying).map(|flight| [flight.speed, flight.sprint_speed]),
    }
}

pub fn put_player(
    records: &mut Records,
    player: PlayerId,
    mover: &Mover,
    usual: &Abilities,
) -> Result<(), SaveError> {
    let Body {
        at,
        velocity,
        on_ground,
        crouched,
        at_edge,
        button,
        climb,
    } = *mover.body();
    let own = Some(mover.abilities()).filter(|own| *own != usual);
    let record = PlayerRecord {
        space: mover.space().0,
        at: at.into(),
        velocity: velocity.into(),
        on_ground,
        crouched,
        at_edge,
        button: match button {
            Button::Free => ButtonRecord::Free,
            Button::Jumping => ButtonRecord::Jumping,
            Button::Reaching => ButtonRecord::Reaching,
            Button::Used => ButtonRecord::Used,
        },
        climb: climb.map(|Climb { along_x, edge, top }| ClimbRecord { along_x, edge, top }),
        abilities: own.map(abilities_record),
    };
    records.put(Table::Players, &player.0.to_be_bytes(), &write(&record))
}

/// What everybody can do unless there is something else about them. All players have to be written
/// again when that changes.
pub fn put_abilities(records: &mut Records, usual: &Abilities) -> Result<(), SaveError> {
    records.put(Table::World, ABILITIES, &write(&abilities_record(usual)))
}

/// Everybody who has ever been here. If everyone can do something else now, so can they, but
/// whoever was flying still is.
pub fn players(reader: &Reader, usual: &Abilities) -> Result<Vec<(PlayerId, Mover)>, SaveError> {
    let what = "what players can do";
    let is_same = match reader.get(Table::World, ABILITIES)? {
        Some(record) => abilities_record(usual) == read(data(&record, what)?, what)?,
        None => true,
    };
    let what = "a player";
    let players = reader
        .all(Table::Players)?
        .into_iter()
        .map(|(key, record)| {
            let player = <[u8; 16]>::try_from(key).map_err(|_| damaged(what))?;
            let record: PlayerRecord = read(data(&record, what)?, what)?;
            let abilities = match record.abilities {
                None => *usual,
                Some(own) => {
                    let number = |ability: &Ability| {
                        let own = own.numbers.get(ability.name).filter(|_| is_same);
                        own.copied().unwrap_or_else(|| ability.of(usual))
                    };
                    let flight = |[speed, sprint_speed]: [f64; 2]| Flight {
                        speed,
                        sprint_speed,
                    };
                    Abilities {
                        flying: own.flying.map(flight),
                        ..Abilities::from_fn(number)
                    }
                }
            };
            let climb = |ClimbRecord { along_x, edge, top }| Climb { along_x, edge, top };
            let body = Body {
                at: DVec3::from(record.at),
                velocity: DVec3::from(record.velocity),
                on_ground: record.on_ground,
                crouched: record.crouched,
                at_edge: record.at_edge,
                button: match record.button {
                    ButtonRecord::Free => Button::Free,
                    ButtonRecord::Jumping => Button::Jumping,
                    ButtonRecord::Reaching => Button::Reaching,
                    ButtonRecord::Used => Button::Used,
                },
                climb: record.climb.map(climb),
            };
            let mover = Mover::new(SpaceId(record.space), body, abilities);
            let mover = mover.map_err(|_| damaged(what))?;
            Ok((PlayerId(u128::from_be_bytes(player)), mover))
        });
    players.collect()
}

fn chunk_key(InSpace { space, pos }: InSpace<ChunkPos>) -> [u8; 16] {
    let mut key = [0; 16];
    let numbers = [pos.x(), pos.y(), pos.z()].map(|n| {
        let n = i32::try_from(n).expect("the world is smaller than that");
        n.to_be_bytes()
    });
    let parts = [space.0.to_be_bytes()].into_iter().chain(numbers);
    for (part, out) in parts.zip(key.as_chunks_mut().0) {
        *out = part;
    }
    key
}

pub fn put_chunk(
    records: &mut Records,
    at: InSpace<ChunkPos>,
    chunk: &Chunk,
    state: Option<&ChunkState>,
    codec: &mut Codec,
) -> Result<(), SaveError> {
    let state = state.map_or_else(Vec::new, |state| {
        let values = state.iter().map(|(at, field, value)| {
            let index = u16::try_from(at.index()).expect("a chunk has fewer voxels");
            (index, field.0, value_record(value))
        });
        write_packed(&values.collect::<StateRecord>())
    });
    let record = ChunkRecord {
        voxels: &codec.write_chunk(chunk),
        state: &state,
    };
    records.put(Table::Chunks, &chunk_key(at), &write(&record))
}

pub fn remove_chunk(records: &mut Records, at: InSpace<ChunkPos>) -> Result<(), SaveError> {
    records.remove(Table::Chunks, &chunk_key(at))
}

/// `None` if nobody has saved it.
pub fn chunk(
    reader: &Reader,
    at: InSpace<ChunkPos>,
    codec: &mut Codec,
) -> Result<Option<(Chunk, Option<ChunkState>)>, SaveError> {
    let Some(record) = reader.get(Table::Chunks, &chunk_key(at))? else {
        return Ok(None);
    };
    let corner = at.pos.origin();
    let [x, y, z] = [corner.x(), corner.y(), corner.z()];
    let what = format!("the chunk at {x}, {y}, {z} in space {}", at.space.0);
    let record: ChunkRecord = read(data(&record, &what)?, &what)?;
    let chunk = codec.read_chunk(record.voxels);
    let chunk = chunk.map_err(|why| damaged(format!("{what}: {why}")))?;
    if record.state.is_empty() {
        return Ok(Some((chunk, None)));
    }
    let plain = unpack(record.state, &what)?;
    let list: StateRecord = read(&plain, &what)?;
    let values = list.into_iter().map(|(index, field, record)| {
        let at = LocalPos::from_index(index.into()).ok_or_else(|| damaged(&*what))?;
        Ok((at, FieldId(field), value(record)))
    });
    let state = values.collect::<Result<_, SaveError>>()?;
    Ok(Some((chunk, Some(state))))
}
