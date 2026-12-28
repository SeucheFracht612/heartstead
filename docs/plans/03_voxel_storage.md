# Chunk 3 plan: voxel storage

**Goal:** `hs_world`: chunks, microvoxel bricks, fluid storage, batched edits, snapshots, and raycasts.  
**Design:** [designs/03_voxel_storage.md](../designs/03_voxel_storage.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- `hs_world` depends only on `hs_core`, `glam` 0.33, and `thiserror`, and on `proptest` in tests.
- Only the grid changes a loaded chunk, so no edit can miss its revision or its report.
- The order inside a hash map never influences a result.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. A palette that is exactly full, where every edit swaps one material for a new one: no conversion (task 1).
2. Setting something to what it already is: no copy, no new revision, no report (tasks 1 and 2).
3. The last microvoxel of the old material disappears: the voxel becomes normal again, also when the brick holds more than 256 materials (task 1).
4. A job finishes for a chunk that was unloaded and loaded again: its result is recognised as old (task 2).
5. A ray along an axis exactly on a voxel border, through an edge or a corner, or starting inside a solid (task 3).

## Task 1: packed storage and chunks

**Files:** `engine/hs_core/src/{pos,hash}.rs`, `engine/hs_world/src/{lib,material,packed,chunk}.rs`

| Module | Interface |
|---|---|
| `hs_core::hash` | `FixedHashMap<K, V>`: a hash map with a fixed, fast hash |
| `hs_core::pos` | `Face`: the six sides of a voxel, with `normal()` |
| `material` | `MaterialId(u16)`, `MaterialId::AIR` |
| `packed` (private) | `PackedGrid<V, CELLS>`: `uniform`, `from_cells`, `get`, `set`, `read`, `uniform_value`, `compact`, `memory` |
| `chunk` | `Chunk::{uniform, from_solids, cell, read_solids, refined, uniform_solid, compact, memory}` |
| | `Cell { solid: Solid, fluid: Option<Fluid> }`, `Solid::{Whole(material), Refined { parent, brick }}` |
| | `Brick::{filled, from_cells, get, set, read}`, `Fluid { material, state }` |

- Index widths are 1, 2, 4, and 8 bits, then a plain array.
- An edit that replaces the only use of an entry overwrites that entry. Otherwise a freed entry is reused before a new one is added.
- Copying a chunk copies three pointers. Methods that change its content are private to the crate, except `compact`.

**Proof:** random operations against plain arrays, for the packed grid and for whole chunks, including copies taken along the way.

## Task 2: grid and edit batches

**Files:** `engine/hs_world/src/grid.rs`

```rust
Grid::new(max_refined_per_chunk)
Grid::{insert, remove, chunk, revision, snapshot, cell}
Grid::edit(|edit: &mut Edit| ...) -> (R, Vec<ChunkChange>)
Edit::{set, set_micro, set_brick, set_fluid, cell}
Grid::adopt_compacted(at, Snapshot) -> bool
```

- `ChunkChange` has the chunk, its new revision, and one box each for solids and fluid.
- Edits inside a batch see the ones before them. A failed edit changes nothing, and the batch goes on.
- `adopt_compacted` takes over the smaller storage of a snapshot if the chunk has not changed since. It is not a change and does not touch the revision.

**Proof:** tests for reports, revisions, unloaded chunks, limits, and separate spaces.

## Task 3: raycast

**Files:** `engine/hs_world/src/raycast.rs`

```rust
Ray::new(origin: DVec3, direction: DVec3, range: f64) -> Result<Ray, RayError>
Grid::raycast(space, &Ray, stops: impl Fn(MaterialId) -> bool) -> RayEnd
RayEnd::{Hit(RayHit), Unknown { chunk, distance }, Nothing}
```

- A position belongs to the voxel at its lower side, so a ray lying exactly on a floor does not hit the floor.
- A ray never slips between two solids that touch only along an edge.
- Distances are computed from whole steps, never added up, so errors do not grow with length.
- Air never stops a ray, whatever the caller says. A ray that leaves the world ends in `Nothing`.

**Proof:** random rays against a brute-force check of every solid box, plus the exact cases above.

## Task 4: benchmark and review

**Files:** `engine/hs_world/benches/storage.rs`, `docs/project_status.md`

`cargo bench -p hs_world` prints every case in the design and fails if an edit averages more than 500 ns. Deliberate bugs, as in chunk 2, show whether the tests notice.
