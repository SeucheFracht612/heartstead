# Chunk 2: workspace and core

**Date:** 2026-12-28
**Status:** Approved
**Spec:** sections 2, 8.1, 9.3, and 14 of the [Engine Specification](../core_vision/engine_spec.md), and section 3 of the [Architecture Overview](../core_vision/architecture_overview.md)

## Goal

The foundation every later crate imports: positions that cannot be wrong, IDs, time, and a job pool that cannot grow without limit. Plus one command that checks everything, on Windows and Linux.

Nothing visible comes out of this chunk. The first window is chunk 5.

**Not included:** voxels, rendering, Wasm, and any crate other than `hs_core`. Later crates are created when their chunk starts.

## Approaches

**Coordinates.** Plain `i64` triples with helper functions are quick to write, but a chunk position passed as a voxel position compiles and fails at runtime. **Separate types for each kind of position** turn that into a compile error. I'd go with separate types. They cost nothing at runtime.

**Job pool.** `rayon` is excellent for splitting one large task, but has no priorities and no limit on queued work. Streaming needs both: chunks near the player first, and no backlog of thousands of stale jobs. **A small pool of our own** on standard threads is a few hundred lines. I'd go with our own, and can still use `rayon` inside tools.

## What gets built

### Workspace
- Rust pinned to 1.99.1, edition 2024, one shared lint setup. `unsafe` is forbidden by default, and a crate has to opt in visibly. Only the Vulkan crate is expected to.
- `cargo xtask check` runs formatting, lints, tests, and a check of the dependency rules in section 7 of the overview, so a forbidden dependency fails the build.
- GitHub Actions runs that same command on Windows and Linux.

### `hs_core`

**Positions**
- `VoxelPos`, `ChunkPos`, `RegionPos`: `i64`, only constructible through a validity check. The legal range is -2^29 up to but not including 2^29, which lines up exactly with chunk and region borders.
- `LocalPos` and `MicroPos`: a position inside a chunk or a refined voxel, stored as a small index. Horizontal layers are contiguous in memory.
- Conversions between them, and moving by an offset, which returns nothing when it would leave the world.
- `InSpace<T>`: a position plus its `SpaceId`. Used for keys, so a chunk key without a space cannot exist.

**Identity**
- `PersistentId`: 128 bits. Either allocated from a counter in the world save, or derived by hashing seed, space, chunk, stage, and index for generated objects. One bit tells the two apart, so they can never collide.
- `Name`: a validated `namespace:path`, such as `heartstead:oak_log`.
- `Revision`: a counter that only goes up, for rejecting stale results.

**Time**
- `WorldTime` and `Ticks` as separate types, at 30 per second.

**Randomness**
- A small, fixed algorithm derived from a seed and a position. Its output is pinned by tests, because changing it would change every world.

**Job pool**
- Priority levels, a hard limit on waiting jobs and on finished results, and an explicit "full" answer to the caller instead of silent growth.
- Cancelling waiting jobs, and a flag that running jobs can check.
- A panicking job is reported and does not take down its thread or the pool.
- Counters for queue length, waiting time, and rejected jobs, for the debug overlay later.

**Budgets**
- A small helper that limits work per tick or frame by count and by time.

**Dependencies:** `blake3`, `thiserror`, `tracing`, and `proptest` for tests.

## Done when

- Property tests hold for conversions between all position types, including negative values, chunk and region borders, and both ends of the world.
- Squared distance between the two farthest corners of the world is computed without overflow.
- Randomness and generated IDs match stored reference values on Windows and Linux.
- Job pool tests show: limits are never exceeded under load, urgent jobs overtake waiting ones, cancelled jobs do not run, a panic is contained, and shutdown leaves nothing behind.
- `cargo xtask check` passes on both systems, and fails when a forbidden dependency is added on purpose.
