# Chunk 6: meshing and streaming

**Date:** 2026-12-29
**Status:** Approved
**Spec:** sections 2.3, 2.4, 3.2, 10.2, 13.1, and 13.5 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

The window shows the real voxel world from the server. You can fly through it in any direction, chunks appear and disappear around you, and changes show up without holes or flicker.

**Not included:** walking, collision, and proper digging and placing (chunk 7), materials from content files (8), generators written as mods (10), saving to disk (11), light (16), terrain beyond the normal view distance (19), textures and transparent materials (20), and fluids (24). Every material gets a plain colour for now.

## Approaches

Measured with a throwaway program on the development machine (RTX 4070 SUPER, 12 threads).

### From voxels to surfaces

Only faces between solid and empty cells are drawn, and neighbouring faces of the same material are merged into one rectangle.

| Chunk | Single faces | Merged | Time | Size |
|---|---:|---:|---:|---:|
| Hills, at the surface | 1,410 | 316 | 0.08 ms | 2 KiB |
| Random voxels | 50,440 | 47,490 | 0.4 ms | 0.4 MiB |
| Rough ground, 1,024 refined voxels | 565,191 | 218,478 | 9 ms | 1.7 MiB |
| Carved tunnel, 3,749 refined voxels | 1,040,709 | 412,770 | 28 ms | 3.2 MiB |

I'd merge, and test whole rows of cells at once as bits. My first version, with bits in columns, found the same faces but took 68 ms for the tunnel. Merging microvoxels across the borders of their voxels would save only another 8%, so each refined voxel stays separate.

### Cracks

Where a long edge meets several short ones, rounding leaves tiny gaps. In 400 pictures from inside a closed cave, 383 had pixels where the background showed through, about 18 per picture. While moving, that flickers.

| | Pixels showing through |
|---|---:|
| Nothing | 7,330 |
| Push the edges of each rectangle out by 1/16 pixel | 2 |
| **Push them out by 1/8 pixel** | 0 |

The alternative is not to merge, which costs 2.5 to 4.5 times as many rectangles and still left a few gaps. I'd push the edges out, which is far too little to see.

### Microvoxels in the distance

If every voxel on the surface were refined, one full view would need about 1 GiB. Beyond about 64 m, a microvoxel is smaller than a pixel at 1080p. So I'd halve the detail there, and again with each doubling of the distance:

| Full detail up to | Memory | Graphics card, per picture |
|---|---:|---:|
| Everywhere (calculated) | 1 GiB | |
| 128 m | 200 MiB | 1.0 ms |
| **64 m** | 59 MiB | 0.35 ms |
| 32 m | 20 MiB | 0.15 ms |

A coarser cell is solid if anything in it is. So coarser chunks only ever cover more, and chunks of different detail fit together. With random detail per chunk, the 400 cave pictures had no gaps either.

### Showing changes

An edit at the border of a chunk changes the surface of its neighbour too.

- **Show each new surface as soon as it is ready.** The simplest, but if one chunk is ready a frame earlier, you see a hole.
- **Let the empty side own the face.** Fixes digging, but then placing has the same problem.
- **Work in rounds.** All chunks affected by the latest changes are redone together, from the same moment, and all swap in the same frame. Whatever changes in the meantime goes into the next round.

I'd go with rounds. They also cannot starve: a chunk that changes on every tick still gets a new surface with every round. This needs a change to the spec, which currently throws away any result that is not the newest.

### Unpacking new chunks

Unpacking 256 KiB of chunks takes 14 to 25 ms on one thread, too much for a frame. With 4 threads in the background it is 5 to 8 ms. I'd keep updates whole and in order: one that brings new chunks waits until they are unpacked, and the ones after it wait too. So the guarantee from chunk 4 stays exactly as it is, and updates should arrive no more than a frame or two later.

## What gets built

No new crates. Meshing goes into `hs_render`, drawing into `hs_render_vk`, loading into `hs_server`, and deciding what to redo into `hs_client`.

### Loading on the server
- The server loads every chunk that a player can see, nearest first, and unloads it once it is two chunks outside everyone's view.
- Chunks come from a generator, which is a plain Rust function for now. It runs in the background. The server spends at most 2 ms per tick on taking in finished chunks.
- A chunk that was changed is never lost. Until saves exist (11), it stays in memory in packed form when it is unloaded, and comes back from there. That memory has no limit yet, and closing the program loses the changes.

### Making surfaces
- A chunk needs its six direct neighbours. Until all of them are known, the chunk waits, so the outermost layer of chunks does not appear. If one is unloaded later, what it looked like last still counts, so the chunk stays visible and can still change. Beyond the edge of the world, everything counts as solid.
- An edit redoes its own chunk, and a neighbour only if the edit touches the shared border.
- A rectangle takes 8 bytes. Light will need more in chunk 16.
- At most about 1 million rectangles (8 MiB) per chunk. A chunk with more gets coarser microvoxels until it fits. Whole voxels alone can never exceed 98,304.
- Everything runs on one pool of background threads, shared with the server in single-player. Changes go first, then the nearest chunks.

### Drawing
- Surfaces are uploaded once and then stay on the graphics card. A frame only lists which ones to draw.
- At most 4 MiB are uploaded per frame, which takes about 0.2 ms. A round that needs more is spread over several frames and appears when all of it has arrived.
- Chunks outside the view are skipped, and so are the sides that face away. In a full view of caves with 2.7 million rectangles, that leaves 400,000. Drawing them takes 0.18 ms on the graphics card and 0.06 ms on the processor.
- Surfaces use at most 512 MiB of graphics memory by default. When that is full, the farthest chunks are left out, and the overlay says so.
- Positions stay whole numbers until the camera is subtracted, so the picture is still the same anywhere in the world.
- Two optional Vulkan features become required, for drawing many chunks with one command. As far as I know, every desktop card with Vulkan 1.3 has them.

### The client program
- Starts a server in the same program and connects to it, as single-player will. The boxes of chunk 5 are replaced by simple test terrain: hills, caves, and some areas with microvoxels.
- One key blasts a rough hole where you look, to try out changes. Chunk 7 replaces it.
- The overlay also shows how many chunks are loaded, waiting, and drawn, the memory for surfaces, and the time per round. Chunks that were just redone can be outlined.

**Dependencies:** none.

## Changes to the engine spec

- A finished result that is no longer the newest may still be shown, if it is newer than what is on screen. Surfaces that touch swap together (2.3, 13.1, rule 5 in 15, and section 4 of the overview).
- Microvoxels get coarser with distance, and may only cover more, never less (13.1).
- The server loads what players can see, and never drops a changed chunk (10.2).

## Done when

- For random chunks with refined voxels, the surface is exactly the one that a second, much simpler program finds cell by cell, including at chunk borders.
- From hundreds of places inside a closed cave, not a single background pixel shows through, also with different detail per chunk.
- Random edits on faces, edges, and corners of chunks never open a gap, checked in every single frame. After the last edit, every surface is the same as one made from scratch.
- While flying fast through the terrain, every chunk in range appears, and frames stay below 16.7 ms on this machine. After returning, earlier changes are still there.
- After a long flight, neither the server, the client, nor the graphics card uses more memory than before.
- The view at the edge of the world is identical to the same terrain at the origin.
- A benchmark covers making surfaces, a full view, and the time from an edit to the picture. Results go into Project Status.
- `cargo xtask check` passes on Windows and Linux.
