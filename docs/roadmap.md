# Heartstead engine roadmap

**Date:** 2026-12-28
**Status:** Approved. Section numbers (§) refer to the [Engine Specification](core_vision/engine_spec.md). Progress and measurements are in [Project Status](project_status.md).

## How the chunks work

Each chunk is small enough to design, plan, build and test on its own, and ends with something that runs. Before each one I write a short design for you to approve. A chunk is finished when its "done when" passes as an automated test, or as something you can try yourself where it is about look or feel.

The split of work: I build the engine and a tiny `mods/sandbox`. Heartstead itself, in `mods/base`, is yours. The sandbox stays at a handful of materials, one simple terrain generator, a door, a chest, a test machine and a two-part structure. It never grows into game design.

Size is relative: S, M or L.

## Overview

| # | Chunk | Size | Needs |
|---|---|---|---|
| **A** | **Settle the risky questions** | | |
| 0 | Engine spec v0.4 | S | |
| 1 | Risk tests | S | 0 |
| **B** | **Walk and dig** | | |
| 2 | Workspace and core | S | 1 |
| 3 | Voxel storage | M | 2 |
| 4 | Server core | M | 3 |
| 5 | Vulkan and debug view | M | 2 |
| 6 | Meshing and streaming | L | 4, 5 |
| 7 | Movement and editing | M | 6 |
| **C** | **A modded world that saves** | | |
| 8 | Content pipeline | M | 4 |
| 9 | Wasm host and mod SDK | L | 8 |
| 10 | World generation framework | L | 9 |
| 11 | Saves | M | 10 |
| **D** | **A world with things in it** | | |
| 12 | Objects and entities | L | 11 |
| 13 | Items and containers | M | 12 |
| 14 | Time and processes | M | 12 |
| 15 | Assemblies and ports | M | 13, 14 |
| 16 | Light and enclosed spaces | L | 12 |
| **E** | **A client worth playing on** | | |
| 17 | Client mods, input and UI | L | 13 |
| 18 | Models, animation and plants | L | 12 |
| 19 | Far terrain | L | 10 |
| 20 | Environment and packs | L | 16, 18 |
| 21 | Audio and particles | M | 17 |
| **F** | **Scale and depth** | | |
| 22 | Network multiplayer | L | 13 |
| 23 | Physics and vehicles | L | 12 |
| 24 | Fluids and pathfinding | L | 16 |
| 25 | Hardening | M | all |

**When you can start on the game:**

- After **10**: materials, terrain, biomes and rings.
- After **15**: machines, processing and production chains, tested without a proper UI.
- After **17**: the actual crafting and survival loop, with screens and controls.

Phases A to C cover the same ground as the four milestones in earlier versions of the architecture overview, except that placing an object across chunks moves to chunk 12. The main difference in order is that Wasm is tested first instead of third, because it is the decision everything else leans on.

---

## A. Settle the risky questions

### 0. Engine spec v0.4
Fold the decisions of the architecture review into the engine spec and overview, and fix the broken links.
**Done when:** the spec has no open contradictions, and you have approved it.

### 1. Risk tests
Throwaway programs that answer five questions:

1. How fast is Wasm world generation compared with the same code run natively?
2. What does it cost to pass chunk buffers across the boundary, and to make many small calls?
3. What do epochs and fuel cost on our workload?
4. Is output identical across fresh and reused instances, threads, and operating systems?
5. Can SQLite keep up with chunk-sized records while the world is streaming?

If Wasm generation is more than about 3 times slower than native, the first remedy is native noise functions that mods call in bulk. That adds one interface and changes nothing else.
**Done when:** every question has a number, and any decision that fails is revised. The code is then deleted.

---

## B. Walk and dig

### 2. Workspace and core
Workspace layout, coordinates and spaces (§2), IDs, a prioritized and bounded job pool, logging, and CI on Windows and Linux.
**Done when:** coordinate math passes property tests on negative values and at the world limits, and CI is green on both systems.

### 3. Voxel storage
Chunks, palettes, microvoxel bricks and the fluid layer's storage (§3), revisions, copy-on-write snapshots (§2.4), and raycasts.
**Done when:** random edits match a naive reference model exactly, and benchmarks show no slow case for very mixed chunks.

### 4. Server core
The tick loop, commands, transactions with rollback (§10.2), the in-process transport with simulated delay and loss (§10.1), and a client copy of the world.
**Done when:** a windowless client edits the world through the server, stays identical to it under simulated packet loss, and a failed transaction leaves no trace.

### 5. Vulkan and debug view
Window, frame loop, memory, WGSL shaders (§13), camera-relative rendering, and the debug overlay.
**Done when:** test shapes render steadily at the origin and at the edge of the world, and resizing and minimizing work with no validation errors.
**Needs from you:** nothing. The Vulkan SDK, which the tests of the renderer need, is installed.

### 6. Meshing and streaming
Greedy meshing for voxels and microvoxels, chunk loading around the player, uploads within a frame budget, and rejection of outdated results.
**Done when:** flying through test terrain shows no seams or holes, and edits on chunk corners update every affected chunk.

### 7. Movement and editing
Native movement with prediction (§7.1), collision with voxels and microvoxels, and digging and placing at both scales.
**Done when:** you can walk, jump, dig and carve, and it still feels right with 100 ms of simulated delay.

---

## C. A modded world that saves

### 8. Content pipeline
Finding mods, dependency order, schemas including mod state fields (§4.1), patches, and a record of which mod set each value.
**Done when:** two test mods change the same material, and the inspector shows who won and why. Broken content gives an error that names the file and field.

### 9. Wasm host and mod SDK
Versioned interfaces, sandbox limits, event handlers as transactions, instances that can be discarded, the Rust SDK, and hot reload (§11).
**Done when:** a sandbox mod reacts to a placed voxel. A mod that loops forever or crashes is stopped without harming the world. Editing a mod updates the running game.

### 10. World generation framework
Staged generation, sampling steps, and instance pools (§9), plus a windowless tool for validation, maps and cross-sections. What players can do becomes data of mods, and generators say where the world begins.
**Done when:** the determinism contract test (§9.3) passes, including border-crossing trees and caves, on Windows and Linux with the same hashes.

### 11. Saves
SQLite storage, whole modified chunks and the stored generator (§12), autosave, format versions, and missing-mod placeholders. Each world has its own list of mods. State of voxels (§4.1) is stored, too.
**Done when:** a world reloads bit-exact, survives the process being killed mid-save, and keeps unknown content intact after a mod is removed and added back.

---

## D. A world with things in it

### 12. Objects and entities
Static objects and entities as separate stores (§5), objects spanning chunks, the occupancy layer (§5.3), and one query service for everything (§7.3). Game code can read plans of the generator, for example to know the biome of a place.
**Done when:** a door spanning two chunks survives either one unloading, and generated plants use no save space until touched.

### 13. Items and containers
Stacks, containers, slots, transfers and dropped items (§5.4).
**Done when:** a randomized test of thousands of transfers, failures and crashes never creates or loses an item.

### 14. Time and processes
Scheduled events, lazy processes, and active, background and suspended areas (§8). Mods can convert values that an older version of them has saved.
**Done when:** a test machine produces the same output whether watched, ignored, unloaded or restarted midway.

### 15. Assemblies and ports
Multi-part structures, validation, typed connections, and connected networks solved natively (§5.5).
**Done when:** a two-part test structure forms, works and breaks correctly across a chunk border, and splitting a large network stays within the tick budget.

### 16. Light and enclosed spaces
Sun and block light, sky exposure, and the enclosure service (§6).
**Done when:** closing a door darkens the room and is reported as an enclosed volume, and carving a hole undoes both.

---

## E. A client worth playing on

### 17. Client mods, input and UI
Client-side mod components, rebindable named actions, widgets, layout and text (§11.2, §13.4), and a screen to create worlds and to choose their mods, which also asks about new land.
**Done when:** the sandbox chest has a working screen written entirely as a mod.

### 18. Models, animation and plants
glTF import and cooking, skeletal animation, attachment points, and instanced vegetation.
**Done when:** a forest and an animated test creature run within the frame budget.

### 19. Far terrain
Distant levels of detail generated on the client, plus server summaries of changed areas (§13.3).
**Done when:** a mountain several kilometres away is visible, blends into near terrain without popping, and shows a large player-built tower.

### 20. Environment and packs
Sky, sun, shadows, fog, water and post-processing, plus resource and shader packs.
**Done when:** a pack replaces textures and a shader without touching gameplay, and a broken shader falls back safely.

### 21. Audio and particles
Positional sound, occlusion, music, and particles, all triggered by mods.
**Done when:** a sandbox machine hums, sparks, and sounds muffled behind a wall.

---

## F. Scale and depth

### 22. Network multiplayer
QUIC transport (§10), per-player interest, the server ops spec (§10.3), joining and mod checks, player identity and permissions, and the dedicated server.
**Done when:** 8 test clients share a world for an hour with bad connections and end up identical to the server, and hidden fields never appear in captured traffic.

### 23. Physics and vehicles
Rigid bodies (§7.2), measured in double precision first, moving platforms, and vehicles that follow tracks and keep going through unloaded areas.
**Done when:** a test cart carries a player and cargo across unloaded terrain and arrives on time.

### 24. Fluids and pathfinding
Batched fluid rules driven by mods (§3.3), and native path queries over voxels and occupancy (§7.3).
**Done when:** draining a lake stays within the tick budget, and a creature finds its way through a door that opens and closes.

### 25. Hardening
Long soak tests, performance on the reference hardware, save upgrades, and mod author documentation.
**Done when:** the budgets hold on the reference hardware, and someone new can write a working mod from the docs alone.

---

## What can move

The order is firm through chunk 12. After that it follows what you want to work on:

- **17** can come right after 13 if you want to build crafting screens early.
- **16** can come before 13 if rooms matter more to you than machines.
- **22** can come any time after 13. The earlier it lands, the sooner real co-op problems show up.
- **19** can come any time after 10, once you are designing landscapes.
