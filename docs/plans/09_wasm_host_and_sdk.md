# Chunk 9 plan: Wasm host and mod SDK

**Goal:** mods in Rust react to changes and commands, cannot harm the world, and are replaced while the game runs. Mods can say that two materials are the same.  
**Design:** [designs/09_wasm_host_and_sdk.md](../designs/09_wasm_host_and_sdk.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- `wit/server.wit` is the only description of the interface. The engine and the SDK both generate their types from it.
- Only the feature `wasm` of `hs_mod` and `hs_server` needs Wasmtime. The SDK does without it, so nobody who tests a mod has to compile Wasmtime.
- Tests of a mod run it on the code of the real server, not on an imitation, so the two cannot drift apart. The server therefore does not care whether the code of a mod is in a sandbox or a part of the program.
- A mod is data from outside. Whatever it returns or asks for is checked, and never leads to a panic.
- Everything that a call can use up has a limit: instructions, memory, changes, lines in the log, and the length of texts and values.
- The game never runs Cargo. Only `xtask` does.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. A mod that ignores a refused change and returns success (task 2).
2. A chain of changes that never ends, such as two handlers that undo each other (task 2).
3. A change that is still waiting when its chunk is unloaded, or when the mods are replaced (tasks 2 and 6).
4. A `server.wasm` that is missing, empty, half written, or from another version of the interface (tasks 4 and 6).
5. A player who leaves while a mod still remembers something about them (task 2).

## Task 1: merging materials

**Files:** `engine/hs_mod/src/{merge.rs, resolve.rs, content.rs}`, `engine/hs_mod/tests/{merge.rs, broken.rs}`, `apps/client/src/{options.rs, main.rs, inspector.rs}`

```rust
Content::find(&str) -> Option<MaterialId>                        // also finds merged names
Content::merged(MaterialId) -> &[(Name, Origin)]                 // into this one, and who said so
Content::duplicates() -> Vec<(&Name, &Name)>                     // same path in two mods, not merged
```

- `[merge.material]`, the name that disappears on the left. The mod has to list both owners, or be one of them. If an optional one is missing, the line does nothing.
- Everything that was said about a merged material, also by patches, comes before everything that was said about the remaining one. Among several merged ones, the mod that loads later counts more, then the later name.
- Air can be on neither side.
- `--check` prints all problems or all duplicates, and ends.

**Proof:** random merges against a second, much simpler program that replaces names in a list until nothing changes.

## Task 2: the server and its mods

**Files:** `engine/hs_world/src/grid.rs`, `engine/hs_mod/src/{content.rs, value.rs}`, `engine/hs_server/src/{mods.rs, memory.rs, transaction.rs, server.rs, walk.rs}`, `engine/hs_server/tests/{mods.rs, log.rs}`

```rust
Edit::pause(self) -> Batch;  Grid::resume(&mut self, Batch) -> Edit
ChunkChange.voxels: Vec<Changed { pos, before: MaterialId }>
trait Code { start() -> Result<Handlers, String>; call(handler, Call, Transaction) -> (Transaction, Result<(), Fault>); log() -> Vec<String> }
Call::{Change(Change { at, before }), Command(&Caller, &[u8])};  Fault::{Refused(String), Broken(String)}
Mods::new(Arc<Content>, codes) -> Result<Mods, Problems>;  Server::use_mods(Mods);  Server::mods() -> Vec<ModStatus>
ModStatus { id, time: Duration, failures: u64, last: Option<String>, off: Vec<String> }
Memory::{find(owner, state, field) -> Option<FieldId>, get(FieldId, Option<PlayerId>)};  Transaction::remember(..)
Settings { mod_time, max_waiting, max_failures, .. }
```

- A transaction owns the world for as long as it runs, because a sandbox can only be given what it can keep.
- The order of a tick: players, then waiting changes, then everything else. Changes that handlers make wait for the next tick.
- A transaction fails if its changes do not fit into the queue any more. Nothing waits if no mod listens.
- If the time of the mods is used up by commands, players go on in the next tick. At least one change is always told.
- Failures of a handler count until one call works. A command that refuses has worked.

**Proof:** random changes by random handlers, told in the same order as a simple list says, with and without enough time.

## Task 3: interface, SDK, and build tool

**Files:** `wit/server.wit`, `sdk/{Cargo.toml, src/*}`, `sdk/tests/mods/{trouble, actions}`, `xtask/src/{lib.rs, mods.rs, main.rs, rules.rs}`, `Cargo.toml`, `rust-toolchain.toml`, `.gitignore`

```rust
xtask::build_mods(folder: &Path) -> Result<(), String>           // all mods in the folder that have code
trait Mod: Sized + 'static { fn start(start: &mut Start<Self>) -> Result<Self>; }
Start::{on_change(fn), on_command(name, fn), material(name), has(id), property::<T>(name), world_value::<T>(state, field), player_value::<T>(state, field)}
World::{cell, is, set, micro, set_micro, brick, set_brick, players, time, get, put, get_of, put_of}
testing::Game::<M>::{new(), world(|world| ..), tick(), command(name, &Caller, &[u8]), material(name), join(Player)}
```

- The crate in `sdk/` is called `heartstead`. The code of a mod is in `<mod>/code`, and all of them belong to the workspace.
- Profile `mods`: like `release`, with line numbers. Built in `target/mods`, so that nothing else is rebuilt.
- `server.wasm` is only written if it is different, and always as a whole.
- `cargo xtask mods` builds the mods in `mods/` and ends.
- `cargo xtask check` also runs the lints for the Wasm target.

## Task 4: loading and limiting code

**Files:** `engine/hs_mod/src/{code.rs, source.rs}`, `engine/hs_server/src/wasm.rs`, `engine/hs_server/tests/wasm.rs`

```rust
Limits { instructions: u64, memory: usize }
Mods::load(Arc<Content>, Limits) -> Result<Mods, Problems>
```

- Every call starts with all its instructions. Calls to the engine take some of them, by how much work they are.
- The text of a `Fault` says what was exceeded, or where the code crashed. The next call gets a new instance.

**Proof:** loops, crashes, memory, recursion, and nonsense from the mod `trouble`, each with its message. A mod is stopped after a random number of instructions, and the world and all values are as before; then the same call works. Damaged files never panic.

## Task 5: the same in tests and in the game

**Files:** `sdk/tests/same.rs`

**Proof:** the mod `actions` carries out random lists of actions, once as a part of the program and once as Wasm. Everything it sees and everything that is left is the same.

## Task 6: reloading

**Files:** `engine/hs_mod/src/{content.rs, watch.rs}`, `engine/hs_world/src/{grid.rs, material.rs}`, `engine/hs_client/src/lib.rs`, `engine/hs_server/src/{server.rs, loader.rs, thread.rs}`, `apps/client/src/{reload.rs, game.rs, client.rs}`, `xtask/src/play.rs`

```rust
Content::after(self, old: &Content) -> Result<Content, Problems>  // keeps the numbers of `old`
hs_mod::stamp(folders: &[PathBuf]) -> Stamp                      // changes whenever a file of a mod does
Grid::set_materials(Arc<Materials>);  Client::set_materials(Arc<Materials>)
ServerThread::reload(Mods)
```

- Loading, compiling, and starting happen in the background. If anything fails, nothing is replaced.
- The client learns about new materials before the server does. Otherwise, it would leave at the first one that it does not know.
- `cargo xtask play` builds, starts the game, and builds again after every edit in `mods`, `sdk`, or `wit`. Whatever follows the command goes to the game.

**Proof:** without a window, a copied mod is edited while its game runs: a colour, a new material, new code, a mistake, and the correction.

## Task 7: the sandbox

**Files:** `mods/sandbox/code/*`, `apps/client/src/{sandbox.rs, tools.rs, overlay.rs}`

- `sandbox:blast`: the target, and the radius as `f32`. The client keeps the radius, because it draws the circles.
- The tests of the hole move to the mod.
- F3 lists the mods.

**Proof:** a player places gravel in the air without a window, and it lands. I look at pictures of falling gravel, a hole, and the list of mods.

## Task 8: results

- Planted bugs in every new file, each caught by a test or closed with a new one.
- Measured on the laptop: a call that does nothing, the hole, loading, and how long the first build takes.
- The time limit on GitHub, results in Project Status.
