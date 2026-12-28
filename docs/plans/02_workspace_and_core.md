# Chunk 2 plan: workspace and core

**Goal:** the workspace, one check command, and `hs_core`: positions, IDs, time, randomness, jobs, budgets.  
**Design:** [designs/02_workspace_and_core.md](../designs/02_workspace_and_core.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- Rust 1.99.1, edition 2024. Windows and Linux on x86-64.
- `unsafe` is forbidden through the workspace lints. Warnings are errors in `cargo xtask check`.
- `hs_core` depends only on `blake3`, `thiserror`, `tracing`, and `proptest` in tests.
- Anything that affects world generation has its output pinned by reference values.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. Moving a position by an extreme amount, such as `i64::MAX`: returns nothing, never wraps or panics (task 2).
2. Names with capitals, spaces, missing parts, or lookalike letters: refused with the offending character named (task 2).
3. Asking how long ago something in the future happened, as after loading an odd save: returns nothing, never a huge number (task 2).
4. Jobs that submit other jobs, or a pool that is dropped while jobs run: no deadlock (task 3).
5. Cancelling a job that already finished: its result is still delivered once (task 3).

## Task 1: workspace and check command

**Files:** `Cargo.toml`, `rust-toolchain.toml`, `.cargo/config.toml`, `.gitignore`, `.gitattributes`, `xtask/src/main.rs`, `xtask/src/rules.rs`

`rules::violations(&[Crate]) -> Vec<String>`, where a `Crate` has a name, a directory, its direct workspace dependencies, and whether it uses the workspace lints. The rules:

- `hs_core` depends on no other workspace crate.
- Nothing in `engine/`, and not `apps/server`, reaches anything in `mods/`.
- `apps/server` does not reach `hs_client`, `hs_ui`, `hs_audio`, or any `hs_render*`, directly or through others. Test-only dependencies do not count here.
- Mods depend on workspace crates only from `sdk/`.
- Every crate uses the workspace lints, except those on a list in `rules.rs`, which starts empty.

`cargo xtask check` runs formatting, clippy, tests, and the rules. It runs all four even if one fails, and exits with an error if any did.

**Proof:** unit tests for each rule, and one real run against a copy of the workspace with a forbidden dependency added.

## Task 2: positions, IDs, time, randomness

**Files:** `engine/hs_core/src/{lib,pos,id,time,rng}.rs`

| Module | Interface |
|---|---|
| `pos` | `VoxelPos`, `ChunkPos`, `RegionPos`: `new(x, y, z) -> Result<Self, OutOfWorld>`, `x()`, `y()`, `z()`, `offset(dx, dy, dz) -> Option<Self>`, `distance_squared(other) -> i64`, `MIN`, `MAX` |
| | `VoxelPos::{chunk, local}`, `ChunkPos::{region, origin, voxel}`, `RegionPos::origin` |
| | `LocalPos` (0..32) and `MicroPos` (0..16): `new(x, y, z) -> Option<Self>`, `from_index`, `index`, `x()`, `y()`, `z()` |
| | `SpaceId`, `InSpace<T> { space, pos }` |
| `id` | `PersistentId::{generated, is_generated, to_bits, from_bits}`, `IdAllocator::{starting_at, allocate, next}` |
| | `Name`: parsed from text; `namespace()`, `path()`, `as_str()` |
| | `Revision::{next, bump}` |
| `time` | `TICKS_PER_SECOND = 30`, `WorldTime`, `Ticks`, `WorldTime + Ticks`, `WorldTime::since(earlier) -> Option<Ticks>` |
| `rng` | `Seed::{derive(label), at(x, y, z)}`, `Rng::{next_u64, below, unit_f32}` |

- Legal voxels are -2^29 up to but not including 2^29, so chunks are ±2^24 and regions ±2^21 in the same way.
- Index order is `y`, then `z`, then `x` fastest.
- `Rng` is SplitMix64, checked against its published reference output. `below` is unbiased.
- Names allow `a-z`, `0-9`, and `_`, with `/` inside the path, up to 128 bytes.

**Proof:** property tests for conversions both ways, including world and region borders. Reference values for IDs and randomness.

## Task 3: jobs and budgets

**Files:** `engine/hs_core/src/{jobs,budget}.rs`

```rust
JobPool::new(threads, max_waiting)
JobPool::lane::<T>(capacity) -> Lane<T>
JobPool::stats() -> PoolStats
Lane::submit(Priority, FnOnce(&Cancel) -> T) -> Result<JobHandle, SubmitError>
Lane::try_next() -> Option<Finished<T>>
Lane::wait_next(timeout) -> Option<Finished<T>>
JobHandle::{id, cancel}
Budget::{new(items, time), take() -> bool}
```

- Each subsystem owns a lane with its own result type. A lane counts every job from submission until its result is collected, so finished results can never exceed its capacity and workers never block on a full mailbox.
- **Every accepted job produces exactly one result:** `Done(T)`, `Cancelled`, or `Panicked(message)`.
- Priorities are `Urgent`, `Near`, `Far`, `Idle`; equal ones run in submission order.
- Cancelling a waiting job removes it from the queue at once. A running job sees the flag and its value is discarded.
- Dropping the pool cancels waiting jobs, flags running ones, and joins every thread.
- No lock is held while running or dropping anything a job owns.
- A budget always allows its first item, so an overrun elsewhere cannot stop progress completely.

**Proof:** the tests named in the design, plus a stress test that submits, cancels, and panics at random and checks that every accepted job is accounted for.

## Task 4: CI

**Files:** `.github/workflows/check.yml`, `docs/project_status.md`

One job, `cargo xtask check`, on Windows and Ubuntu, with read-only permissions.

**Proof:** a green run on both after pushing.
