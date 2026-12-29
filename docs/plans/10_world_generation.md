# Chunk 10 plan: World generation framework

**Goal:** mods write how the land looks, and the engine calls that code for every chunk, on all cores, in any order, and always with the same result. A tool draws maps and checks generators.  
**Design:** [designs/10_world_generation.md](../designs/10_world_generation.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- `wit/worldgen.wit` is the only description of the interface. It has its own version, and the interface for game code does not change.
- Stages, caches, and limits do not care whether a generator is in a sandbox or a part of the program. So the tests of a mod run on the code of the real engine.
- A generator is data from outside. Whatever it returns or asks for is checked, and never leads to a panic.
- Nothing tells a generator which chunk it fills, how large that is, or what else has been made.
- No thread ever waits for a plan while others could use it.
- A missing chunk is never replaced by an empty one.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. A plan that fails or takes a second, and thousands of chunks that need it (tasks 2 and 4).
2. A generator that is replaced while chunks of the old one are still being made, or while a player digs (task 4).
3. Trees, caves, and plans at the edge of the world (tasks 2 and 7).
4. A generator that keeps something in its memory from one call to the next (tasks 6 and 7).
5. A start inside a mountain, above an abyss, or where somebody has built something (task 4).

## Task 1: players as data

**Files:** `engine/hs_mod/src/{player.rs, resolve.rs, content.rs}`, `engine/hs_server/src/{server.rs, session.rs}`, `apps/client/src/{sandbox.rs, reload.rs, game.rs}`, `mods/sandbox/data/player.toml`

```rust
Content::player(&self) -> Result<Abilities, String>              // what is missing, if anything is
Server::new(world, settings, abilities, spawn: FnMut(PlayerId, &World, &Abilities) -> Option<InSpace<DVec3>>)
```

- Fields: `width`, `height`, `crouched_height`, `eyes`, `speed`, `sprint_speed`, `crouch_speed`, `ground_acceleration`, `air_acceleration`, `gravity`, `jump_speed`, `max_fall`, `step`, `mantle`, `mantle_speed`, `reach`. `hs_sim` decides which values are possible, and says which field is wrong.
- `Server::use_mods` gives everyone the new abilities at once. Whoever flies goes on flying.
- Without a place, a newcomer waits and is asked for again in the next tick.

## Task 2: three stages

**Files:** `engine/hs_mod/src/{access.rs, worldgen.rs, worldgen/{shelf.rs, work.rs}}`, `engine/hs_mod/tests/worldgen.rs`, `engine/hs_world/src/chunk.rs`

```rust
trait Code: Send + Sync { start(&self, Seed, Questions) -> Result<(Handlers, Box<dyn Running>), String> }
trait Running: Send { plan(..) -> Vec<u8>; terrain(..); features(..); beginning(..) -> [i64; 3] }  // each with a `Work`
Handlers { plans: Vec<PlanKind { name, size }>, terrain: Vec<String>, features: Vec<FeatureKind { name, looks }>, beginning: Option<String> }
Worldgen::new(&Arc<Content>, Seed, Settings, codes) -> Result<Worldgen, Problems>
Worldgen::{chunk(ChunkPos), try_chunk(ChunkPos)} -> Result<Chunk, Missing>;  Missing::{Failed(Arc<str>), Waits(Pending)}
Worldgen::{piece(ChunkPos, size) -> Vec<Chunk>, samples([i64; 3], step) -> Vec<MaterialId>, beginning() -> [i64; 3], makes_same_as(&Worldgen) -> bool, usage() -> Vec<Usage>}
```

- `Work` answers whatever a generator can ask for. It is given to the code and comes back, as transactions do in chunk 9.
- `try_chunk` never waits for a plan that another thread is making. `chunk` does, for tools and tests.
- Failures of plans and terrain are kept like results, so that each happens once.
- What mods can ask about content moves from `hs_server` to `hs_mod`, because both interfaces need it.
- The answers to all questions at the start belong to the identity of a generator.

**Proof:** random generators as small programs, against a second implementation without caches, neighbours, or threads. Requests in random order, on several threads, and with tiny caches.

## Task 3: interface, sandbox, SDK

**Files:** `wit/worldgen.wit`, `engine/hs_mod/src/{sandbox.rs, source.rs, watch.rs, worldgen/wasm.rs}`, `sdk/src/worldgen/*`, `sdk/tests/mods/lands`, `xtask/src/{mods.rs, play.rs}`, `mods/clippy.toml`

```rust
Worldgen::load(&Arc<Content>, Seed, Settings) -> Result<Worldgen, Problems>
Settings { limits: Limits { chunk, plan, plan_bytes, memory }, kept_bytes, reuse: bool, canonical_nans: bool }
trait Generator: Sized { fn start(start: &mut Start<Self>) -> Result<Self>; }
Start::{plan, terrain, features(..).looks(m), begin_at, seed, noise, material, has, property}
Plan::<T>::{at(x, z), within([x, z], [x, z])}
Terrain::{low, high, step, columns, volume, fill, set_brick};  Features::{get, surfaces, scatter, scatter_3d, set, replace, set_brick}
Noise::{at(x, z), at_3d(x, y, z)};  heartstead::math                // the functions of `libm`
worldgen::testing::World::<G>::{new(seed), get, begins_at, check_seams}
```

- `<mod>/world` becomes `world.wasm`.
- `Features::get` always sees the terrain, never what a feature has made. Looking further than announced ends the call with a message that says so.

**Proof:** every message about a generator that loops, crashes, or writes nonsense. Random generators of the test mod are the same natively and in the sandbox.

## Task 4: the server

**Files:** `engine/hs_server/src/{loader.rs, copy.rs, server.rs, thread.rs, beginning.rs}`, `engine/hs_server/tests/loading.rs`

```rust
Server::load_with(&JobPool, generate: Fn(InSpace<ChunkPos>) -> Result<Option<Chunk>, Missing>)
Server::generate_anew(generate);  Server::keep_loaded(InSpace<ChunkPos>);  Server::missing() -> Missing { count, last }
Beginning::find(&Worldgen, &Materials, &Abilities) -> Result<Beginning, String>;  Beginning::place(&World, &Abilities) -> Option<InSpace<DVec3>>
ServerThread::reload(Mods, Option<Worldgen>)
```

- A chunk that waits for a plan leaves the job pool, and is asked for again when the plan is there.
- After `generate_anew`, missing chunks come first, then unchanged ones, the nearest first. Results of the old generator are thrown away.
- Each reason for a missing chunk is logged once.
- The chunks around the beginning stay loaded, so newcomers find a free place in the world as it is now.

**Proof:** random digging, moving, and replacing of the generator. In the end, every chunk is what the last generator makes, plus all changes.

## Task 5: the sandbox and the game

**Files:** `mods/sandbox/world/*`, `mods/sandbox/data/materials.toml`, `apps/client/src/{reload.rs, game.rs, options.rs, overlay.rs}`, without `apps/client/src/terrain.rs`

- Hills from a plan, caves, ore, bushes, rough ground, trees, and one ravine per plan cell, which may reach into the next one. The land repeats every 256 m upwards, as before.
- `--seed NUMBER`. F3 shows how many chunks are missing and why.

**Proof:** tests in the mod, and the tests of the client. I look at pictures.

## Task 6: the tool

**Files:** `tools/world/*`, `xtask/src/main.rs`

- `map`: from above, coloured by material and shaded by slope. `section`: a cut along x. Both take `--seed`, `--at X,Y,Z`, `--size`, `--step`, and `--out`.
- `check`: several hundred chunks with fresh and used copies, in order and shuffled, on one thread and many, with both ways to treat NaN, and in one piece. Lists what differs, what is missing, and how close each function comes to its limit.

**Proof:** a generator with planted mistakes, each of which is found and named.

## Task 7: the contract

**Files:** `tools/world/tests/contract.rs`

- About 700 chunks of the sandbox, some at every edge of the world. Everything that `check` does, also in native code, and one hash for all systems.

## Task 8: results

- Planted bugs in every new file, each caught by a test or closed with a new one.
- Measured on the laptop: the full view, generating alone, and from a saved edit to the new land.
- Results in Project Status.
