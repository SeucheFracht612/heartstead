//! Runs the code of mods where it can do no harm.
//!
//! What it can ask for is up to others. Here is what every sandbox has in common: how much a call
//! can use up, which code can run at all, and what went wrong if it did not work.

use std::fmt;

use semver::{Version, VersionReq};
use wasmtime::{
    AsContext, AsContextMut, Config, Engine, ResourceLimiter, Store, StoreContextMut, Trap,
    WasmBacktrace, WasmBacktraceDetails,
    component::{Component, ComponentNamedList, Lift, LinkerInstance, Lower},
};

use crate::source::{CODE, WORLD};

/// For the stack of a mod, in bytes.
const MAX_STACK: usize = 512 << 10;
/// Tables and memories that one mod can have. What the compiler builds needs one or two.
const MAX_PARTS: usize = 16;
/// Entries of a table. There is about one for each function whose address is taken.
const MAX_ENTRIES: usize = 100_000;
// How many instructions a call to the engine counts as. Measured, so that a mod cannot take longer
// by calling the engine than by calculating.

/// For anything at all.
const CALL: u64 = 1_000;
/// For one value of a list.
pub const ENTRY: u64 = 500;
/// For each byte of texts and similar.
const BYTE: u64 = 2;

/// How many functions a message about a crash names.
const MAX_FRAMES: usize = 3;

/// How much a call of code can use up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The same call always needs the same number, on every computer.
    pub instructions: u64,
    /// Bytes of memory. What it has needed before counts, too.
    pub memory: usize,
    /// How many bytes it can hand over to the engine at once.
    pub handed_over: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            instructions: 500_000_000,
            memory: 64 << 20,
            handed_over: 256 << 10,
        }
    }
}

/// A package of interfaces that the engine offers to mods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// Such as `heartstead:server`.
    pub package: String,
    pub version: Version,
}

impl Interface {
    /// Reads the beginning of a WIT file. `None` if it has no version.
    pub fn of(file: &str) -> Option<Self> {
        let line = file.lines().find_map(|line| line.strip_prefix("package "));
        let (package, version) = line?.strip_suffix(';')?.split_once('@')?;
        Some(Self {
            package: package.to_owned(),
            version: Version::parse(version).ok()?,
        })
    }

    /// Fails in words for the author of the mod if this name is not part of the interface, or if
    /// it is from a version that the engine cannot replace.
    fn check(&self, name: &str) -> Result<(), String> {
        let known = name.strip_prefix(&self.package);
        let known = known.and_then(|name| name.strip_prefix('/'));
        let version = known.and_then(|name| name.split_once('@'));
        let Some((_, version)) = version else {
            return Err(format!(
                "the code needs `{name}`, which does not exist here"
            ));
        };
        let range = VersionReq::parse(&format!("^{version}"));
        match range.is_ok_and(|range| range.matches(&self.version)) {
            true => Ok(()),
            false => Err(format!(
                "the code was made for version {version} of the interface, but this game has {}",
                self.version
            )),
        }
    }
}

/// Runs code. Copies share what they have compiled.
#[derive(Clone)]
pub struct Runtime {
    engine: Engine,
}

/// What happens to floating-point values that are no numbers. Computers have many of them, and may
/// disagree about which one they mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoNumber {
    /// Whatever the processor does. The code must not look at their bits.
    AsItComes,
    /// They are all the same one. This makes calculating much slower.
    Same,
}

/// What belongs to a running mod.
pub struct Inside<T> {
    pub data: T,
    /// For the current call, or the last one.
    limits: Limits,
    memory: Memory,
}

struct Memory {
    max: usize,
    used: usize,
    /// Whether this call wanted more than there is.
    refused: bool,
}

/// The engine ends a call with this, and says why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped(pub String);

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for Stopped {}

impl Runtime {
    pub fn new(no_number: NoNumber) -> Self {
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .consume_fuel(true)
            // Its results may be different on another computer.
            .wasm_relaxed_simd(false)
            .cranelift_nan_canonicalization(no_number == NoNumber::Same)
            .wasm_backtrace_details(WasmBacktraceDetails::Enable)
            .max_wasm_stack(MAX_STACK);
        let engine = Engine::new(&config).expect("these settings fit together");
        Self { engine }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Prepares code from outside. Fails in words for the author of the mod.
    pub fn compile(&self, code: &[u8], interface: &Interface) -> Result<Component, String> {
        let component = Component::from_binary(&self.engine, code)
            .map_err(|error| format!("this is not the code of a mod: {}", error.root_cause()))?;
        let parts = component.component_type();
        for (name, _) in parts.imports(&self.engine) {
            interface.check(name)?;
        }
        for (name, _) in parts.exports(&self.engine) {
            interface.check(name)?;
        }
        Ok(component)
    }

    /// A place where one mod can run. Nothing can happen there before the first
    /// [`refill`](Self::refill).
    pub fn store<T: 'static>(&self, data: T) -> Store<Inside<T>> {
        let nothing = Limits {
            instructions: 0,
            memory: 0,
            handed_over: 0,
        };
        let memory = Memory {
            max: 0,
            used: 0,
            refused: false,
        };
        let inside = Inside {
            data,
            limits: nothing,
            memory,
        };
        let mut store = Store::new(&self.engine, inside);
        store.limiter(|inside| &mut inside.memory);
        store
    }

    /// Before every call: gives it everything that this call can use up.
    pub fn refill<T: 'static>(&self, store: &mut Store<Inside<T>>, limits: Limits) {
        store
            .set_fuel(limits.instructions)
            .expect("it counts instructions");
        store.set_hostcall_fuel(limits.handed_over);
        let inside = store.data_mut();
        inside.limits = limits;
        inside.memory.max = limits.memory;
        inside.memory.refused = false;
    }

    /// Why a call has not come to its end, in words for the author of the mod.
    pub fn explain<T: 'static>(&self, store: &Store<Inside<T>>, error: &wasmtime::Error) -> String {
        if let Some(Stopped(why)) = error.downcast_ref() {
            return why.clone();
        }
        let limits = &store.data().limits;
        let what = match error.downcast_ref::<Trap>() {
            Some(Trap::OutOfFuel) => {
                let instructions = limits.instructions;
                format!("it needs more than {instructions} instructions")
            }
            Some(Trap::StackOverflow) => "functions call each other without end".to_owned(),
            Some(Trap::HostcallFuelExhausted) => {
                let most = limits.handed_over >> 10;
                format!("it hands over more than {most} KiB at once")
            }
            Some(Trap::UnreachableCodeReached) if store.data().memory.refused => {
                let memory = limits.memory >> 20;
                format!("it needs more than {memory} MiB of memory")
            }
            Some(trap) => trap.to_string(),
            None => error.root_cause().to_string(),
        };
        match error.downcast_ref::<WasmBacktrace>().map(places) {
            Some(places) if !places.is_empty() => format!("{what}, in {}", places.join(", in ")),
            _ => what,
        }
    }
}

/// The innermost functions that the mod itself contains. Everything else is of little use to its
/// author.
fn places(backtrace: &WasmBacktrace) -> Vec<String> {
    let symbols = backtrace.frames().iter().flat_map(|frame| frame.symbols());
    let places = symbols.filter_map(|symbol| {
        let (file, line) = (symbol.file()?.replace('\\', "/"), symbol.line()?);
        let name = symbol.name().unwrap_or("a function");
        let is_own = [CODE, WORLD]
            .iter()
            .any(|part| file.contains(&format!("/{part}/")));
        is_own.then(|| format!("{name} ({file}:{line})"))
    });
    places.take(MAX_FRAMES).collect()
}

/// Takes instructions away for something that the engine does for a mod. Ends the call if there
/// are not enough left.
fn charge<T: 'static>(
    store: &mut StoreContextMut<'_, Inside<T>>,
    instructions: u64,
) -> wasmtime::Result<()> {
    let left = store.as_context().get_fuel()?;
    let rest = left.checked_sub(instructions);
    store.as_context_mut().set_fuel(rest.unwrap_or(0))?;
    match rest {
        Some(_) => Ok(()),
        None => Err(Trap::OutOfFuel.into()),
    }
}

/// What belongs to a running mod, if the engine does things for it.
pub trait Owes {
    /// How many instructions the current call to the engine counts as, on top of its fixed part.
    fn owed(&mut self) -> &mut u64;

    fn owe_bytes(&mut self, count: usize) {
        *self.owed() += BYTE * count as u64;
    }
}

/// Offers a function that returns something to mods.
pub fn offer<T, P, R>(
    to: &mut LinkerInstance<'_, Inside<T>>,
    name: &str,
    cost: u64,
    run: impl Fn(&mut T, P) -> wasmtime::Result<R> + Send + Sync + 'static,
) -> wasmtime::Result<()>
where
    T: Owes + 'static,
    P: ComponentNamedList + Lift + 'static,
    (R,): ComponentNamedList + Lower + 'static,
{
    offer_all(to, name, cost, move |guest, params| {
        Ok((run(guest, params)?,))
    })
}

/// Offers a function that returns any number of things. What it needs is taken from the
/// instructions of the mod: a part before, and afterwards what it owes.
pub fn offer_all<T, P, R>(
    to: &mut LinkerInstance<'_, Inside<T>>,
    name: &str,
    cost: u64,
    run: impl Fn(&mut T, P) -> wasmtime::Result<R> + Send + Sync + 'static,
) -> wasmtime::Result<()>
where
    T: Owes + 'static,
    P: ComponentNamedList + Lift + 'static,
    R: ComponentNamedList + Lower + 'static,
{
    to.func_wrap(
        name,
        move |mut store: StoreContextMut<'_, Inside<T>>, params: P| {
            charge(&mut store, CALL + cost)?;
            let guest = &mut store.data_mut().data;
            *guest.owed() = 0;
            let result = run(guest, params)?;
            let owed = *guest.owed();
            charge(&mut store, owed)?;
            Ok(result)
        },
    )
}

/// Ends the call. The author of the mod gets this text.
pub fn stop(why: impl Into<String>) -> wasmtime::Error {
    Stopped(why.into()).into()
}

impl ResourceLimiter for Memory {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let used = self.used - current + desired;
        let fits = used <= self.max;
        match fits {
            true => self.used = used,
            false => self.refused = true,
        }
        Ok(fits)
    }

    fn table_growing(
        &mut self,
        _: usize,
        desired: usize,
        _: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= MAX_ENTRIES)
    }

    fn instances(&self) -> usize {
        MAX_PARTS
    }

    fn tables(&self) -> usize {
        MAX_PARTS
    }

    fn memories(&self) -> usize {
        MAX_PARTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_code_for_an_older_or_the_same_interface_fits() {
        let file = "/// Something.\npackage some:thing@0.3.2;\n\ninterface a {}\n";
        let interface = Interface::of(file).unwrap();
        assert_eq!(interface.package, "some:thing");
        assert_eq!(interface.version, Version::new(0, 3, 2));
        for fine in ["some:thing/world@0.3.2", "some:thing/other@0.3.0"] {
            assert_eq!(interface.check(fine), Ok(()));
        }
        for version in ["0.3.3", "0.4.0", "0.2.9", "1.0.0", "x"] {
            let expected = format!(
                "the code was made for version {version} of the interface, but this game has 0.3.2"
            );
            let name = format!("some:thing/world@{version}");
            assert_eq!(interface.check(&name), Err(expected));
        }
        for name in [
            "wasi:clocks/wall@0.3.2",
            "some:things/world@0.3.2",
            "run",
            "",
        ] {
            let expected = format!("the code needs `{name}`, which does not exist here");
            assert_eq!(interface.check(name), Err(expected));
        }
        for nothing in ["", "package some:thing;", "interface a {}"] {
            assert_eq!(Interface::of(nothing), None);
        }
    }

    #[test]
    fn all_memories_together_have_a_limit() {
        let mut memory = Memory {
            max: 100,
            used: 0,
            refused: false,
        };
        assert!(memory.memory_growing(0, 60, None).unwrap());
        assert!(memory.memory_growing(0, 40, None).unwrap());
        assert!(!memory.refused);
        assert!(!memory.memory_growing(40, 41, None).unwrap());
        assert!(memory.refused);
        assert!(memory.memory_growing(60, 60, None).unwrap());
        assert!(!memory.table_growing(0, MAX_ENTRIES + 1, None).unwrap());
    }

    #[test]
    fn a_call_ends_as_soon_as_the_engine_has_used_up_its_instructions() {
        let runtime = Runtime::new(NoNumber::AsItComes);
        let mut store = runtime.store(());
        for _ in 0..2 {
            let limits = Limits {
                instructions: 1000,
                ..Limits::default()
            };
            runtime.refill(&mut store, limits);
            assert!(charge(&mut store.as_context_mut(), 400).is_ok());
            assert!(charge(&mut store.as_context_mut(), 600).is_ok());
            let error = charge(&mut store.as_context_mut(), 1).unwrap_err();
            let why = runtime.explain(&store, &error);
            assert_eq!(why, "it needs more than 1000 instructions");
        }
    }

    /// A component with a function that does this, and nothing else.
    fn component(instructions: &[u8]) -> Vec<u8> {
        let part = |id: &[u8], content: &[u8]| {
            let size = u8::try_from(content.len()).unwrap();
            assert!(size < 128, "larger ones are written in another way");
            [id, &[size], content].concat()
        };
        let body = part(&[], &[&[0], instructions, &[0x0b]].concat());
        let module = [
            &b"\0asm\x01\0\0\0"[..],
            &part(&[1], &[1, 0x60, 0, 0]),
            &part(&[3], &[1, 0]),
            &part(&[10], &[&[1], &body[..]].concat()),
        ];
        [&b"\0asm\x0d\0\x01\0"[..], &part(&[1], &module.concat())].concat()
    }

    #[test]
    fn code_that_could_do_something_else_on_other_computers_is_refused() {
        let runtime = Runtime::new(NoNumber::AsItComes);
        let interface = Interface::of("package some:thing@0.1.0;").unwrap();
        // Two constants of 16 bytes, one of the two operations, and nothing remains.
        let constants = [[0xfd, 0x0c].as_slice(), &[7; 16]].concat().repeat(2);
        let (swizzle, relaxed_swizzle) = ([0xfd, 0x0e].as_slice(), [0xfd, 0x80, 0x02].as_slice());
        let compile = |operation| {
            let code = component(&[&constants[..], operation, &[0x1a]].concat());
            runtime.compile(&code, &interface).map(drop)
        };
        assert_eq!(compile(swizzle), Ok(()));
        let problem = compile(relaxed_swizzle).unwrap_err();
        assert!(problem.contains("relaxed"), "{problem}");
    }

    #[test]
    fn whatever_is_no_code_is_refused() {
        let runtime = Runtime::new(NoNumber::AsItComes);
        let interface = Interface::of("package some:thing@0.1.0;").unwrap();
        // The beginning of a module, which is not a component.
        let module = b"\0asm\x01\0\0\0";
        for code in [&b""[..], b"hello", b"\0asm", module] {
            let problem = runtime.compile(code, &interface).err().unwrap();
            let expected = "this is not the code of a mod: ";
            assert!(problem.starts_with(expected), "{problem}");
        }
    }
}
