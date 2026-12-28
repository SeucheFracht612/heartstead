# Chunk 3: voxel storage

**Date:** 2026-12-28
**Status:** Approved
**Spec:** sections 2.3, 2.4, and 3 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

A new crate, `hs_world`, that holds the voxel world in memory: chunks, microvoxels, and fluids. Editing, reading, copying for a background job, and casting a ray through it must all stay fast, whatever players build.

**Not included:** material names and properties (chunk 8), mod state on voxels (8), the format for network and disk (4 and 11), meshing and neighbour snapshots (6), sweeping shapes (7), light, and fluid behaviour (24). Until chunk 8, a material is only a number, and 0 is air.

## Approaches

Measured with a throwaway program on the development machine. "Slow case" means an edit that costs far more than its neighbours.

**Storing a chunk.** Three ways to store the 32,768 material numbers:

| | Edit | Memory per chunk of test terrain | Slow case |
|---|---:|---:|---|
| Always a plain array | 1 to 2 ns | 46 KiB | None |
| Palette | 7 to 34 ns | 10.5 KiB | About 70 us per edit once the palette is exactly full |
| **Palette that counts uses** | 8 to 35 ns | 10.5 KiB | None found; 110 ns with a full palette of 256 |

I'd go with the palette that counts how many voxels use each entry. A freed entry can then be reused at once, instead of searching the whole chunk for one. At a view radius of 12 chunks, 8 up and down, that is about 110 MiB instead of 480.

Palette indices take 1, 2, 4, or 8 bits. Using the exact width (3 bits for 6 materials) would save another fifth, but makes the code more complicated for about 23 MiB. Above 256 materials, the chunk becomes a plain array.

**Sharing with background jobs.** Copying a pointer to the whole chunk is simplest, but then changing one fluid cell copies the solid voxels too, and in a heavily carved chunk also 4,096 brick pointers (23 us). **Sharing voxels, microvoxels, and fluid separately** costs three pointers instead of one and copies only the part that changes. I'd go with separate parts.

**Finding a microvoxel brick.** A sorted list takes 2 to 9 ns per lookup, a bit mask with counts 1 to 2 ns, a tree 11 to 38 ns. I'd go with the sorted list. It is the simplest, and the mask would only help in chunks with thousands of carved voxels.

## What gets built

### One packed grid, used three times
`PackedGrid` stores a cube of values: a single value if they are all the same, otherwise a palette, otherwise a plain array. Copies share memory until one of them is edited. Chunks use it for solid voxels, for each `16^3` brick, and for fluid. A chunk of pure air or stone allocates nothing.

Edits widen the storage when needed but never shrink it, so building and removing at a boundary cannot cause repeated conversions. `compact()` shrinks it again and merges identical bricks. It is meant for background work, such as before saving.

### Chunk
- **Solid voxels:** one material per voxel. `MaterialId` has 16 bits, so a world can have 65,535 materials besides air.
- **Bricks:** the refined voxels.
- **Fluid:** normally absent. One material and 8 bits of state per voxel, which mods define, for example as level and direction.

### Microvoxel rules
- Changing one microvoxel refines its voxel. The voxel keeps its original material as the parent.
- When all 4,096 microvoxels are the same material, the voxel turns back into a normal one. Carving away the last bit leaves air.
- Replacing the whole voxel discards its brick.
- Refining a 4,097th voxel in one chunk fails with an error and changes nothing. A chunk at that limit takes 2 to 32 MiB, depending on how many materials each brick mixes.
- Solid and fluid may share a voxel. Storage does not judge whether that makes sense. The rules for it come from mods.

### World grid
- Holds the loaded chunks of all spaces. Looking up anything in a chunk that is not loaded returns nothing, which is a different answer from air.
- **Edits happen in batches.** At the end, each changed chunk gets one new revision and a report: which chunk, which box inside it, and whether solids or fluid changed. Each subsystem widens that box by the distance it cares about to find the neighbours it has to refresh. Setting a voxel to what it already is does not count as a change.
- **Revisions are never reused.** They come from one counter for the whole grid. With a counter per chunk, a chunk that unloads and reloads could accept a result computed for its earlier self.
- Keeping the old copy of a chunk is cheap, so chunk 4 can undo a failed transaction by putting it back.

### Raycast
- Steps from voxel to voxel, and through the microvoxels of refined ones. The caller decides which materials stop the ray.
- Returns one of three answers: a hit (voxel, microvoxel, material, face, and distance), an unloaded chunk in the way, or nothing within range.
- Rays pass through fluid for now. Aiming at water comes with fluids in chunk 24.
- Range is limited to 1,024 m. A direction of zero or an invalid number is refused.

**Dependencies:** `hs_core`, and `glam` 0.33 for vectors, the version our physics library uses.

## Changes to the engine spec

These were not settled before and are now part of the spec:

- Revisions are never reused (2.3).
- A snapshot copies three pointers, not one (2.4).
- The microvoxel rules above (3.2).
- Fluid state has 8 bits per voxel (3.3).
- A world can have 65,535 materials (4).

## Done when

- Long random sequences of edits, copies, and `compact()` match a naive model made of plain arrays exactly, and copies taken along the way never change.
- Between two calls to `compact()`, a grid converts its storage at most five times, whatever the edits. A test counts this, so it does not depend on timing.
- A benchmark covers 1 to 32,768 materials per chunk, palettes that are exactly full, and 4,096 refined voxels. No edit case averages more than 500 ns, except the first edit after a snapshot, which has to copy. Results go into Project Status.
- Raycasts match a brute-force check of every solid box, including along axes, through edges and corners, from inside a solid, at negative positions, and at the world limit.
- A ray or lookup that reaches an unloaded chunk never reports air.
- `cargo xtask check` passes on Windows and Linux.
