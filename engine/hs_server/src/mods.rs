//! Tells mods what has happened, and lets their handlers change the world.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use hs_core::{
    id::Name,
    pos::{InSpace, VoxelPos},
};
use hs_mod::{Content, Problem, Problems};
use hs_world::{grid::ChunkChange, material::MaterialId};

use crate::{
    server::{BadCommands, Caller, Settings},
    transaction::{Changes, Limits, Transaction, World, WriteError},
};

/// Handlers of one mod, for changes and for commands together.
const MAX_HANDLERS: usize = 1000;
/// How many lines about one mod the log gets per tick.
const MAX_LINES: usize = 20;
/// The most bytes of a text from a mod, whether it is for the log or for a player.
const MAX_TEXT: usize = 1024;

/// The code of one mod, either in a sandbox or, when testing a mod, as a part of the program.
pub trait Code: Send {
    /// Forgets everything that it keeps in its own memory, and says what it wants to handle.
    fn start(&mut self) -> Result<Handlers, String>;

    /// Runs one handler. `handler` is its place in the list that belongs to the call.
    ///
    /// If it breaks, everything that it kept in its own memory is gone, and it can be called again.
    fn call(
        &mut self,
        handler: usize,
        call: Call<'_>,
        transaction: Transaction,
    ) -> (Transaction, Result<(), Fault>);

    /// What it wanted to have in the log since this was asked the last time.
    fn log(&mut self) -> Vec<String>;
}

/// The names of handlers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Handlers {
    /// Only for the log and similar.
    pub changes: Vec<String>,
    /// Without the ID of the mod.
    pub commands: Vec<String>,
}

/// A voxel that has changed, or whose fluid has. Meanwhile, it may have changed again, or back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub at: InSpace<VoxelPos>,
    /// Its solid material before that. For a refined voxel, its parent.
    pub before: MaterialId,
}

/// What a handler has to deal with.
#[derive(Debug, Clone, Copy)]
pub enum Call<'a> {
    Change(Change),
    Command(&'a Caller, &'a [u8]),
}

/// Why a handler did not work, in words for the author of the mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// It said so itself.
    Refused(String),
    /// It never got to its end.
    Broken(String),
}

pub(crate) fn shorten(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(MAX_TEXT));
    text
}

impl From<WriteError> for Fault {
    fn from(error: WriteError) -> Self {
        Self::Refused(error.to_string())
    }
}

/// How a mod is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModStatus {
    pub id: String,
    /// What it needs per tick, on average.
    pub time: Duration,
    /// How often a handler has failed.
    pub failures: u64,
    /// The last time that happened: which handler it was, and why.
    pub last: Option<String>,
    /// Handlers that are switched off, because they failed too often.
    pub off: Vec<String>,
}

/// All mods that have code, and the changes that they still have to hear of.
#[derive(Default)]
pub struct Mods {
    content: Option<Arc<Content>>,
    /// In the order in which they load.
    list: Vec<One>,
    /// Who hears of changes, in this order: the place of the mod, and that of the handler.
    listeners: Vec<(usize, usize)>,
    commands: BTreeMap<Name, (usize, usize)>,
    /// The first ones are told first.
    waiting: VecDeque<Change>,
    /// How many of them are told in this tick. What handlers change meanwhile has to wait, or one
    /// thing could lead to another forever.
    due: usize,
    /// How many listeners have already heard of the first one.
    told: usize,
    /// What all calls in this tick have taken.
    spent: Duration,
    /// Whether anybody has heard of a change in this tick.
    has_told: bool,
}

/// A mod.
struct One {
    id: String,
    code: Box<dyn Code>,
    changes: Vec<Handler>,
    commands: Vec<Handler>,
    spent: Duration,
    /// Per tick, in seconds, on average.
    time: f64,
    failures: u64,
    last: Option<String>,
    /// How many lines the log got in this tick.
    lines: usize,
}

struct Handler {
    name: String,
    /// How often it has failed since it worked the last time.
    failed: u32,
}

impl Handler {
    fn new(name: String) -> Self {
        Self { name, failed: 0 }
    }

    fn is_off(&self, settings: &Settings) -> bool {
        self.failed >= settings.max_failures
    }
}

impl Mods {
    /// Starts code that belongs to these mods, given by their place in the content. It fails if
    /// one of them does not start.
    pub fn new(
        content: Arc<Content>,
        codes: impl IntoIterator<Item = (usize, Box<dyn Code>)>,
    ) -> Result<Self, Problems> {
        let mut codes: Vec<_> = codes.into_iter().collect();
        codes.sort_by_key(|(by, _)| *by);
        let mut mods = Self::default();
        let mut problems = vec![];
        for (by, code) in codes {
            let one = &content.mods()[by];
            if let Err(message) = mods.add(&one.id, code) {
                problems.push(Problem {
                    file: one.folder.clone(),
                    line: None,
                    field: String::new(),
                    message,
                });
            }
        }
        mods.content = Some(content);
        match problems.is_empty() {
            true => Ok(mods),
            false => Err(Problems {
                list: problems,
                more: 0,
            }),
        }
    }

    fn add(&mut self, id: &str, mut code: Box<dyn Code>) -> Result<(), String> {
        let result = code.start();
        let mut one = One {
            id: id.to_owned(),
            code,
            changes: vec![],
            commands: vec![],
            spent: Duration::ZERO,
            time: 0.0,
            failures: 0,
            last: None,
            lines: 0,
        };
        one.write_log();
        let handlers = result?;
        if handlers.changes.len() + handlers.commands.len() > MAX_HANDLERS {
            return Err(format!("it has more than {MAX_HANDLERS} handlers"));
        }
        let place = self.list.len();
        for (handler, name) in handlers.commands.iter().enumerate() {
            let full: Name = format!("{id}:{name}")
                .parse()
                .map_err(|error| format!("the command {name:?} has no proper name: {error}"))?;
            if self.commands.insert(full, (place, handler)).is_some() {
                return Err(format!("there are two commands called `{name}`"));
            }
        }
        let changes = 0..handlers.changes.len();
        self.listeners
            .extend(changes.map(|handler| (place, handler)));
        one.changes = handlers.changes.into_iter().map(Handler::new).collect();
        one.commands = handlers.commands.into_iter().map(Handler::new).collect();
        self.list.push(one);
        Ok(())
    }

    /// What all mods define. `None` if there are no mods at all.
    pub fn content(&self) -> Option<&Arc<Content>> {
        self.content.as_ref()
    }

    /// The names of all commands.
    pub fn commands(&self) -> impl Iterator<Item = &Name> {
        self.commands.keys()
    }

    /// Fails if one of them has the name of a command that does not belong to a mod.
    pub fn check_commands(&self, native: &BTreeSet<Name>) -> Result<(), BadCommands> {
        match self.commands().find(|name| native.contains(name)) {
            Some(name) => Err(BadCommands::Taken(name.clone())),
            None => Ok(()),
        }
    }

    /// All mods that have code, in the order in which they load.
    pub fn status(&self, settings: &Settings) -> Vec<ModStatus> {
        let status = |one: &One| {
            let handlers = one.changes.iter().chain(&one.commands);
            let off = handlers.filter(|handler| handler.is_off(settings));
            ModStatus {
                id: one.id.clone(),
                time: Duration::from_secs_f64(one.time),
                failures: one.failures,
                last: one.last.clone(),
                off: off.map(|handler| handler.name.clone()).collect(),
            }
        };
        self.list.iter().map(status).collect()
    }

    /// Takes over the changes that wait in the mods before these. Their handlers start with the
    /// first one again, even if some have already heard of it.
    pub fn take_over(&mut self, before: Self) {
        if !self.listeners.is_empty() {
            self.waiting = before.waiting;
        }
    }

    /// These changes are told before all others.
    pub fn resume(&mut self, mut waiting: Vec<Change>) {
        waiting.extend(self.waiting.drain(..));
        self.waiting = waiting.into();
    }

    /// Everything that mods still have to hear of.
    pub fn waiting(&self) -> impl ExactSizeIterator<Item = &Change> {
        self.waiting.iter()
    }

    /// From now on, everything counts for a new tick.
    pub fn begin_tick(&mut self) {
        /// About a second.
        const SMOOTH: f64 = 1.0 / 30.0;
        for one in &mut self.list {
            let spent = std::mem::take(&mut one.spent).as_secs_f64();
            one.time += (spent - one.time) * SMOOTH;
            if let Some(more) = one.lines.checked_sub(MAX_LINES + 1) {
                tracing::warn!("`{}` had {} more lines for the log", one.id, more + 1);
            }
            one.lines = 0;
        }
        self.spent = Duration::ZERO;
        self.has_told = false;
    }

    /// Whether there is still time for a command in this tick.
    pub fn has_time(&self, settings: &Settings) -> bool {
        self.spent < settings.mod_time
    }

    /// How much a transaction can change now, by whomever.
    pub fn limits(&self, settings: &Settings) -> Limits {
        let room = match self.listeners.is_empty() {
            true => usize::MAX,
            false => settings.max_waiting.saturating_sub(self.waiting.len()),
        };
        let edits = settings.max_edits;
        Limits { edits, room }
    }

    /// Remembers what mods have to hear of. The changes are told in the order in which they come.
    pub fn note(&mut self, changes: &[ChunkChange]) {
        if self.listeners.is_empty() {
            return;
        }
        for ChunkChange { at, voxels, .. } in changes {
            self.waiting.extend(voxels.iter().map(|voxel| Change {
                at: InSpace {
                    space: at.space,
                    pos: at.pos.voxel(voxel.pos),
                },
                before: voxel.before,
            }));
        }
    }

    /// From now on, all changes that wait are told in this tick.
    pub fn begin_telling(&mut self) {
        self.due = self.waiting.len();
    }

    /// Tells one handler about one change, and returns what it has changed in turn. `None` if
    /// there is nothing left to do in this tick, or no time.
    pub fn tell(&mut self, world: &mut World, settings: &Settings) -> Option<Changes> {
        while self.due > 0 {
            let Some(&(of, handler)) = self.listeners.get(self.told) else {
                self.waiting.pop_front();
                self.due -= 1;
                self.told = 0;
                continue;
            };
            if self.list[of].changes[handler].is_off(settings) {
                self.told += 1;
                continue;
            }
            // Commands must not be able to use up the time every time.
            if self.has_told && !self.has_time(settings) {
                return None;
            }
            self.told += 1;
            self.has_told = true;
            let change = self.waiting[0];
            let result = self.call(world, settings, (of, handler), Call::Change(change));
            return Some(result.unwrap_or_default());
        }
        None
    }

    /// Runs a command for a player, and returns what it has changed. `None` if no mod has this
    /// command.
    pub fn command(
        &mut self,
        world: &mut World,
        settings: &Settings,
        name: &Name,
        caller: &Caller,
        content: &[u8],
    ) -> Option<Result<Changes, String>> {
        let &(of, handler) = self.commands.get(name)?;
        if self.list[of].commands[handler].is_off(settings) {
            return Some(Err(format!(
                "{name} is switched off, because it failed too often"
            )));
        }
        let result = self.call(
            world,
            settings,
            (of, handler),
            Call::Command(caller, content),
        );
        Some(result.map_err(|fault| match fault {
            Fault::Refused(reason) => reason,
            // The rest is not for players.
            Fault::Broken(_) => format!("{name} is broken"),
        }))
    }

    fn call(
        &mut self,
        world: &mut World,
        settings: &Settings,
        (of, handler): (usize, usize),
        call: Call<'_>,
    ) -> Result<Changes, Fault> {
        let limits = self.limits(settings);
        let one = &mut self.list[of];
        let start = Instant::now();
        let (transaction, result) = one.code.call(handler, call, world.begin(limits));
        let result = world.end(transaction, result);
        let spent = start.elapsed();
        one.spent += spent;
        self.spent += spent;

        one.write_log();
        let is_change = matches!(call, Call::Change(_));
        let failed = match &result {
            Err(Fault::Broken(why)) => Some(why.clone()),
            // For a command, that is a normal answer.
            Err(Fault::Refused(why)) if is_change => Some(why.clone()),
            _ => None,
        };
        one.settle(is_change, handler, failed, settings);
        result.map(|((), changes)| changes)
    }
}

impl One {
    /// Remembers how a call ended.
    fn settle(
        &mut self,
        is_change: bool,
        handler: usize,
        failed: Option<String>,
        settings: &Settings,
    ) {
        let handler = match is_change {
            true => &mut self.changes[handler],
            false => &mut self.commands[handler],
        };
        let Some(why) = failed else {
            handler.failed = 0;
            return;
        };
        handler.failed += 1;
        let is_off = handler.is_off(settings);
        let name = handler.name.clone();
        let last = format!("{name}: {why}");
        self.failures += 1;
        let last = shorten(last);
        self.write(|id| tracing::error!("`{id}` failed in {last}"));
        self.last = Some(last);
        if is_off {
            let times = settings.max_failures;
            tracing::error!(
                "`{}` failed in {name} {times} times in a row, so that is switched off until the \
                 mod is loaded again",
                self.id
            );
        }
    }

    fn write_log(&mut self) {
        for line in self.code.log() {
            let line = shorten(line);
            self.write(|id| tracing::info!("`{id}`: {line}"));
        }
    }

    /// Writes a line to the log if there is room for it in this tick.
    fn write(&mut self, write: impl FnOnce(&str)) {
        self.lines += 1;
        if self.lines <= MAX_LINES {
            write(&self.id);
        }
    }
}
