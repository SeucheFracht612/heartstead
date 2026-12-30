# Chunk 11 plan: Saves

**Goal:** a world is closed and opened again, and everything is as it was. A crash costs ten seconds at most. Each world has its own mods and its own land.  
**Design:** [designs/11_saves.md](../designs/11_saves.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- One save is one transaction, with everything from the same moment between two ticks.
- Numbers of materials and fields are never used for something else, neither in a save nor in memory. So nothing has to be translated, except what was merged or renamed.
- Whatever is unknown stays as it is. Nothing drops it, and nothing guesses.
- A save is data from outside. Whatever is read is checked once, and a mistake in it is an error with words, never a panic.
- The formats of saves are types of their own. Changing a type of the engine must not change them by accident.
- `wit/worldgen.wit` does not change.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. A chunk that is unloaded and needed again while the save that contains it is still being written (task 5).
2. A mod that is taken out, whose chunks are changed meanwhile, and that comes back with its materials in another order (tasks 2 and 6).
3. A player who comes back to a place where there is a wall now, or that cannot be loaded (task 5).
4. A disk that is full in the middle of a save, and one that is full when the game is closed (tasks 1 and 5).
5. An edit of `world/` in a world that keeps its land (task 6).

## Task 1: the database

**Files:** `engine/hs_persist/{Cargo.toml, src/lib.rs, src/database.rs, src/saver.rs, tests/database.rs}`, `Cargo.toml`

```rust
Database::{open(&Path) -> Result<Self, OpenError>, temporary() -> Result<Self, OpenError>, reader() -> Reader, copy(name) -> Result<(), SaveError>, write(FnOnce(&mut Records))}
enum Table { World, Materials, Fields, Generators, Players, Values, Chunks }
Records::{put(Table, key: &[u8], data: &[u8]), remove(Table, key)}          // in one transaction
Reader::{get(Table, key) -> Result<Option<Vec<u8>>, SaveError>, all(Table) -> Result<Vec<(Vec<u8>, Vec<u8>)>, SaveError>}   // any thread
Saver::{new(Database), begin(FnOnce(&mut Records) + Send), poll() -> Option<Result<Saved, SaveError>>, wait(), copy(name)}      // one save at a time
```

- Each table has a key and a record. A record begins with the version of its format and a checksum of its key and content.
- A second game is kept out by a lock on a file, which the system releases if the program dies.
- Temporary folders disappear with their database. Those of programs that were killed are removed when the next one is made.
- Safe if the power fails: write-ahead log, and every save waits for the disk.

**Proof:** random writes, removals, failures, and new starts against a map. Every single damaged byte in a record is noticed.

## Task 2: numbers that stay

**Files:** `engine/hs_mod/src/{numbers.rs, content.rs, resolve.rs, merge.rs, access.rs, worldgen.rs}`, `engine/hs_world/src/chunk.rs`, `engine/hs_server/src/memory.rs`, `apps/client/src/{inspector.rs, sandbox.rs, reload.rs}`

```rust
Numbers { materials: Vec<KnownMaterial { name, solid }>, fields: Vec<KnownField { owner, state, name, kind }> }
Content::{numbers() -> Numbers, continuing(self, &Numbers) -> Result<Self, Problems>, after(self, old: &Self) -> Result<Self, Problems>, is_missing(MaterialId), replaced() -> &Replaced}
Chunk::replace_materials(&Replaced)
```

- `continuing` is for a world that is opened, `after` for one that is running. Only the first one can handle materials that were merged or renamed since.
- A missing material is pink, and as solid as it was. Mods cannot find it by name.
- `FieldId` is the number of a field in `Numbers`. Values stay in memory if their field is gone, has another type, or can no longer have them. Whoever asks gets the default.
- `[renamed.material]` is for the own materials of a mod. The new one may itself be renamed or merged.

**Proof:** random sequences of mod sets against names as the only truth: every place has the material that it had by name, whatever was loaded in between.

## Task 3: state of voxels

**Files:** `engine/hs_server/src/{memory.rs, transaction.rs, access.rs, wasm.rs, loader.rs}`, `wit/server.wit`, `sdk/src/{host.rs, host/*, start.rs, value.rs, world.rs}`, `sdk/tests/mods/actions`

```rust
Memory::{get_at(FieldId, InSpace<VoxelPos>), chunk(InSpace<ChunkPos>) -> Option<&Arc<ChunkState>>};  Transaction::remember_at(by, field, at, value)
Start::voxel_value::<T>(state, field) -> Result<VoxelValue<T>>;  World::{get_at(VoxelValue<T>, at) -> Result<T>, put_at(VoxelValue<T>, at, T) -> Result}
```

- Setting another material removes the state of that voxel at once, also in the same handler. Undone changes bring it back.
- At most 1 MiB per chunk. State comes and goes with its chunk, and makes it a changed one.

**Proof:** the random actions of the test mod include voxel state, natively and in the sandbox. Random transactions against a plain map, with failures.

## Task 4: generators that can be stored

**Files:** `engine/hs_mod/src/{worldgen.rs, worldgen/wasm.rs}`, `engine/hs_mod/tests/worldgen.rs`

```rust
Worldgen::stored(&self) -> Vec<StoredGenerator { mod_id, code: Arc<[u8]>, answers: Answers }>
Worldgen::from_stored(&Content, Seed, Settings, Vec<StoredGenerator>) -> Result<Self, Problems>
```

- The answers of the first start are kept, and every further copy gets the same ones. So there is one way for new and for stored generators.

**Proof:** the 700 chunks of the contract test, with the stored generator, after materials were added, reordered, merged, and taken away.

## Task 5: the server saves

**Files:** `engine/hs_server/src/{save.rs, save/format.rs, loader.rs, server.rs, thread.rs, players.rs, mods.rs, session.rs}`, `engine/hs_server/tests/{saving.rs, killed.rs}`

```rust
Save::{open(&Path) | temporary() -> Result<Save, OpenError>, about() -> Option<&About { seed, max_refined, save_all }>, mods(), numbers(), generators()}
Save::create(About);  Save::world(&Content, &Abilities) -> Result<World, SaveError>
Server::save_with(Save);  Server::save() -> Result<(), SaveError>             // waits, for the end
Settings { save_time: Duration, max_unloaded: usize };  Report { saved: Option<Saved>, .. };  End::NoSave(String)
```

- A chunk is looked up in the save by the job that would otherwise make it. Unloaded chunks stay in memory until a save that contains them is finished.
- Whoever comes back waits until the chunks around them are there, and gets their old place if it is free. Otherwise, they begin where everyone does.
- After a failure or a damaged record, the server says goodbye with the reason, and never writes again.
- Dropping the thread of a server waits for the last save.

**Proof:** a world that is closed at random moments and goes on, against one that is never closed, tick by tick. A child process that saves nonstop is killed 100 times. A small world in the repository opens.

## Task 6: a world and its mods

**Files:** `engine/hs_mod/src/choice.rs`, `apps/client/src/{options.rs, reload.rs, game.rs, overlay.rs, main.rs}`

```rust
Choice { now: Option<BTreeSet<String>>, add: Vec<String>, remove: Vec<String> }::apply(Vec<Source>) -> Result<Chosen { sources, unused }, Problems>
--world FOLDER, --add MOD, --remove MOD, --new-land, --save-all
```

- A world without `--world` is temporary and always follows the land of the mods.
- The world is copied before its generators are replaced for the first time.
- F3 shows the last save. The last picture shows why a game has ended.

**Proof:** the game without a window: play, close, take a mod out, build, put it back. I look at pictures of missing materials.

## Task 7: results

- Planted bugs in every new file, each caught by a test or closed with a new one.
- Measured on the laptop: the full view with and without a large save, ticks while saving, memory after digging for a long time, and `--save-all` while flying.
- Results in Project Status.
