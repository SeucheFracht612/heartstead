//! Does whatever a test tells it, and writes down everything that it sees meanwhile.

use std::fmt::Write;

use heartstead::{SpaceId, prelude::*};

pub struct Actions {
    materials: Vec<Material>,
    trace: WorldValue<Vec<u8>>,
    digest: WorldValue<i64>,
    level: WorldValue<i64>,
    weight: WorldValue<f64>,
    note: WorldValue<String>,
    tool: WorldValue<String>,
    is_on: WorldValue<bool>,
    best: WorldValue<Material>,
    foreign: WorldValue<i64>,
    score: PlayerValue<i64>,
    marks: VoxelValue<i64>,
    label: VoxelValue<String>,
    /// Everything that it has seen when it started.
    seen: String,
}

heartstead::register!(Actions);

impl Mod for Actions {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.on_change(Self::react);
        start.on_change(Self::count);
        start.on_command("act", Self::act);
        start.on_command("tell", |this, world, _, _| {
            world.put(this.trace, this.seen.clone().into_bytes())
        });
        let names = ["actions:marble", "actions:moss", "trouble:stone"];
        let materials = names.map(|name| start.material(name));
        let materials: Vec<_> = materials.into_iter().collect::<Result<_>>()?;
        Ok(Self {
            materials: [Material::AIR].into_iter().chain(materials).collect(),
            trace: start.world_value("actions:all", "trace")?,
            digest: start.world_value("actions:all", "digest")?,
            level: start.world_value("actions:all", "level")?,
            weight: start.world_value("actions:all", "weight")?,
            note: start.world_value("actions:all", "note")?,
            tool: start.world_value("actions:all", "tool")?,
            is_on: start.world_value("actions:all", "is_on")?,
            best: start.world_value("actions:all", "best")?,
            foreign: start.world_value("trouble:all", "count")?,
            score: start.player_value("actions:each", "score")?,
            marks: start.voxel_value("actions:mark", "count")?,
            label: start.voxel_value("actions:mark", "label")?,
            seen: look_around(start)?,
        })
    }
}

/// Everything that a mod can find out when it starts, right and wrong.
fn look_around(start: &Start<Actions>) -> Result<String> {
    let mut seen = String::new();
    for id in ["actions", "engine", "trouble", "missing", "unknown", ""] {
        writeln!(seen, "{id}: {:?}", start.has(id))?;
    }
    let names = [
        "engine:air",
        "trouble:nothing",
        "missing:x",
        "unknown:x",
        "x",
        "actions:Ü",
    ];
    for name in names {
        writeln!(seen, "{name}: {:?}", start.material(name))?;
    }
    writeln!(seen, "{:?}", start.property::<f64>("actions:hardness"))?;
    writeln!(seen, "{:?}", start.property::<i64>("actions:level"))?;
    writeln!(seen, "{:?}", start.property::<String>("actions:label"))?;
    writeln!(seen, "{:?}", start.property::<String>("actions:tool"))?;
    writeln!(seen, "{:?}", start.property::<bool>("actions:smooth"))?;
    writeln!(seen, "{:?}", start.property::<bool>("solid"))?;
    writeln!(seen, "{:?}", start.property::<[u8; 3]>("color"))?;
    writeln!(
        seen,
        "{:?}",
        start.property::<Material>("actions:turns_into")
    )?;
    writeln!(seen, "{:?}", start.property::<i64>("actions:hardness"))?;
    writeln!(seen, "{:?}", start.property::<i64>("actions:nothing"))?;
    writeln!(seen, "{:?}", start.property::<i64>("unknown:nothing"))?;
    writeln!(
        seen,
        "{:?}",
        start.world_value::<i64>("actions:all", "note")
    )?;
    writeln!(
        seen,
        "{:?}",
        start.world_value::<i64>("actions:each", "score")
    )?;
    writeln!(
        seen,
        "{:?}",
        start.player_value::<i64>("actions:all", "level")
    )?;
    writeln!(
        seen,
        "{:?}",
        start.player_value::<i64>("missing:all", "level")
    )?;
    writeln!(
        seen,
        "{:?}",
        start.voxel_value::<i64>("actions:mark", "label")
    )?;
    writeln!(
        seen,
        "{:?}",
        start.voxel_value::<i64>("actions:all", "level")
    )?;
    Ok(seen)
}

/// Takes one number after the other out of a list of bytes.
struct Script<'a>(&'a [u8]);

impl Script<'_> {
    /// Below `end`, and 0 when there is nothing left.
    fn below(&mut self, end: u16) -> u16 {
        let Some((bytes, rest)) = self.0.split_first_chunk() else {
            self.0 = &[];
            return 0;
        };
        self.0 = rest;
        u16::from_le_bytes(*bytes) % end
    }

    /// Mostly close to the origin, sometimes not loaded, and sometimes outside the world.
    fn place(&mut self) -> Place {
        let mut near = || i64::from(self.below(6)) - 3;
        let near = Place::new(near(), near(), near());
        match self.below(40) {
            0 => Place { x: 100, ..near },
            1 => Place {
                y: i64::from(self.below(9)) << 60,
                ..near
            },
            2 => Place {
                space: SpaceId(1),
                ..near
            },
            _ => near,
        }
    }

    fn micro(&mut self) -> MicroPos {
        let index = self.below(4096);
        MicroPos::try_from(index).expect("it is below their number")
    }

    /// Mostly someone who is here, or has been.
    fn player(&mut self) -> PlayerId {
        PlayerId(u128::from(self.below(4)) << 64 | 7)
    }
}

impl Actions {
    fn material(&self, script: &mut Script<'_>) -> Material {
        self.materials[usize::from(script.below(self.materials.len() as u16))]
    }

    fn act(&self, world: &mut World, caller: &Caller, content: &[u8]) -> Result {
        let mut script = Script(content);
        let mut seen = format!("{caller:?}\n");
        while !script.0.is_empty() {
            self.act_once(world, &mut script, &mut seen)?;
        }
        world.put(self.trace, seen.into_bytes())
    }

    fn act_once(&self, world: &mut World, script: &mut Script<'_>, seen: &mut String) -> Result {
        match script.below(21) {
            0..=2 => {
                let (at, material) = (script.place(), self.material(script));
                writeln!(seen, "set: {:?}", world.set(at, material))?;
            }
            3..=5 => {
                let (at, micro) = (script.place(), script.micro());
                let material = self.material(script);
                writeln!(
                    seen,
                    "set_micro: {:?}",
                    world.set_micro(at, micro, material)
                )?;
            }
            6 => {
                let (at, parent) = (script.place(), self.material(script));
                let mut brick = world.brick(at).unwrap_or(Brick::filled(parent));
                let step = 1 + usize::from(script.below(500));
                for (_, cell) in brick.iter_mut().step_by(step) {
                    *cell = self.material(script);
                }
                writeln!(seen, "set_brick: {:?}", world.set_brick(at, parent, &brick))?;
            }
            7 => {
                let brick = world.brick(script.place());
                let count = |brick: &Brick, material| {
                    let cells = brick.iter().filter(|(_, other)| *other == material);
                    cells.map(|(at, _)| at.index()).sum::<usize>()
                };
                let sums = brick.map(|brick| {
                    let sums = self
                        .materials
                        .iter()
                        .map(|material| count(&brick, *material));
                    sums.collect::<Vec<_>>()
                });
                writeln!(seen, "brick: {sums:?}")?;
            }
            8 => {
                let at = script.place();
                let cells = at.neighbors().map(|at| world.cell(at));
                let micro = world.micro(at, script.micro());
                writeln!(seen, "cells: {:?} {cells:?} {micro:?}", world.cell(at))?;
            }
            9 => writeln!(seen, "players: {:?} at {:?}", world.players(), world.time())?,
            10 => {
                let to = i64::from(script.below(300));
                writeln!(seen, "level: {:?}", world.put(self.level, to))?;
                let to = f64::from(script.below(300)) / 2.0;
                writeln!(seen, "weight: {:?}", world.put(self.weight, to))?;
                let to = [f64::NAN, f64::INFINITY, -0.0][usize::from(script.below(3))];
                writeln!(seen, "weight: {:?}", world.put(self.weight, to))?;
            }
            11 => {
                let note = "ä".repeat(usize::from(script.below(1200)));
                writeln!(seen, "note: {:?}", world.put(self.note, note))?;
                let tool = ["axe", "pick", "saw"][usize::from(script.below(3))];
                writeln!(seen, "tool: {:?}", world.put(self.tool, tool.to_owned()))?;
                let bytes = vec![7; usize::from(script.below(u16::MAX)) * 2];
                writeln!(seen, "bytes: {:?}", world.put(self.trace, bytes))?;
            }
            12 => {
                let is_on = script.below(2) == 0;
                writeln!(seen, "is_on: {:?}", world.put(self.is_on, is_on))?;
                let best = self.material(script);
                writeln!(seen, "best: {:?}", world.put(self.best, best))?;
                writeln!(seen, "foreign: {:?}", world.put(self.foreign, 1))?;
            }
            13 => {
                let player = script.player();
                let score = world.get_of(self.score, player);
                writeln!(seen, "score: {score:?}")?;
                let score = score.unwrap_or(0) + 1;
                writeln!(seen, "score: {:?}", world.put_of(self.score, player, score))?;
            }
            14 | 15 => {
                let numbers = (world.get(self.level), world.get(self.weight));
                let texts = (world.get(self.note), world.get(self.tool));
                let others = (world.get(self.is_on), world.get(self.best));
                let foreign = world.get(self.foreign);
                writeln!(seen, "{numbers:?} {texts:?} {others:?} {foreign}")?;
            }
            16 => {
                let mut rng = Seed(script.below(9).into()).at(1, -2, 3);
                writeln!(seen, "random: {} {:?}", rng.below(1000), rng.unit_f32())?;
            }
            // Often in the same places, so that some are changed, and some lose what they have.
            17..=19 => {
                let at = script.place();
                let (marks, label) = (self.marks, self.label);
                writeln!(seen, "marks: {:?}", self.marks_at(world, at))?;
                let more = world.get_at(marks, at).unwrap_or(0) + 1;
                writeln!(seen, "marks: {:?}", world.put_at(marks, at, more))?;
                let long = "ö".repeat(usize::from(script.below(505)));
                writeln!(seen, "label: {:?}", world.put_at(label, at, long))?;
                if script.below(3) == 0 {
                    let material = self.material(script);
                    writeln!(seen, "set: {:?}", world.set(at, material))?;
                    writeln!(seen, "marks: {:?}", self.marks_at(world, at))?;
                }
            }
            _ if script.below(6) == 0 => {
                return Err(format!("gave up after {} characters", seen.len()).into());
            }
            _ => {}
        }
        Ok(())
    }

    fn marks_at(&self, world: &World, at: Place) -> (Result<i64>, Result<String>) {
        (world.get_at(self.marks, at), world.get_at(self.label, at))
    }

    /// Sometimes changes something next to it, and sometimes gives up. Dies out by itself.
    fn react(&self, world: &mut World, change: &Change) -> Result {
        let Place { x, y, z, .. } = change.at;
        let mut rng = Seed(world.time().0).at(x, y, z);
        for at in change.at.neighbors() {
            if rng.below(12) == 0 {
                let material = self.materials[rng.below(4) as usize];
                world.set(at, material)?;
            }
        }
        match rng.below(6) {
            0 => Err(format!("no reaction at {x}, {y}, {z}").into()),
            _ => Ok(()),
        }
    }

    /// Remembers all changes and their order.
    fn count(&self, world: &mut World, change: &Change) -> Result {
        let seen = format!("{change:?} {:?} {:?}", world.cell(change.at), world.time());
        let digest = seen.bytes().fold(world.get(self.digest), |digest, byte| {
            digest.wrapping_mul(31).wrapping_add(byte.into())
        });
        world.put(self.digest, digest)
    }
}
