# Heartstead — Engine Specification

**Status:** Normative architecture contract (v0.4, approved 2026-12-28)  
**Parent documents:** [Game Specification](heartstead_game_spec_draft_0.5.md); [World Generator Specification](heartstead_world_generator_spec_draft_0.1.md)  
**Scope:** Reusable engine infrastructure and public contracts. Heartstead gameplay rules and content are deliberately out of scope and live in `mods/base`.  
**Authority:** This document defines the durable engine architecture and non-negotiable invariants. The [Architecture Overview](architecture_overview.md) summarises it, and this document wins if they differ. Build order lives in the [Roadmap](../roadmap.md); what is implemented and measured lives in [Project Status](../project_status.md). Section 16 records why the less obvious choices were made.

> **The engine provides the world, the boundaries, and the execution mechanisms. Every game—including Heartstead itself—is a mod built on top of them.**

---

## 1. Foundational Architecture Law

The engine keeps distinct simulation and presentation domains strictly separated:

```text
WorldGrid        3D cubic chunks, normal voxels, 16^3 microvoxel refinement, fluid layer,
                 generation stamps, revisions
MaterialLayer    namespaced definitions, minimal engine physics tags, sparse normal-voxel
                 instance state, mod-defined extension hooks
PlacementWorld   static spatial objects (furniture, machines, foliage, build pieces) and the
                 cells they occupy
EntityWorld      things that move: players, creatures, vehicles, projectiles, dropped items
ItemStore        item stacks, containers, slots, transfers
AssemblyWorld    multi-part logical constructions, typed ports, connected networks, shared state
DerivedVolumes   light, sky exposure, enclosed volumes: rebuildable, never saved
SimulationWorld  monotonic world_time, active/background/suspended policies, lazy elapsed-time
                 processes, scheduled events, physics, spatial queries
Replication      server authority, intents/commands, interest-filtered replication, sessions,
                 mod compatibility
ModWorld         content discovery, validation, provenance, sandboxed Wasm component runtime
                 (server and client), resource/shader pack pipeline
Persistence      one transactional database per world
Presentation     Vulkan + headless rendering, audio, UI, particles, debug overlays
```

Core invariants:

1. **The engine is a platform, not the game.** `engine/` must never depend on `mods/` or hardcode `mods/base` content IDs, materials, crafting mechanics, or progression rules.
2. **Terrain and construction share one voxel model.** Gameplay distinctions (ownership, hardness, permissions) live in metadata/mod rules, not incompatible geometry systems. Placed objects that act like walls or doors take part through the occupancy layer (5.3).
3. **Chunks are storage/streaming cells, never object owners.** Entities, spatial objects, items, assemblies, global time, and server state live in their own authoritative stores.
4. **Render, collision, selection, light, and occlusion are independent derived views.** None of them own authoritative world truth.
5. **Every world runs an authoritative server.** Single-player, player-hosted co-op, and headless dedicated servers execute the exact same server runtime and command boundary.
6. **Mods own meaning, the engine owns state.** No lasting state lives in Wasm memory (11.3).

---

## 2. Spaces, Coordinates, Chunks, and Regions

All authoritative world cell and chunk positions use signed 64-bit integer components, inside a named space.

```text
SpaceId          which space a position belongs to; one default space to begin with
VoxelCoord       x/y/z: i64        (1 normal voxel = 1 metre)
MicroCoord       x/y/z: 0..15      (16 x 16 x 16 sub-grid within one normal voxel; 6.25 cm)
ChunkCoord       x/y/z: i64
LocalCoord       x/y/z: 0..31
Chunk            32 x 32 x 32 normal voxels
Region           8 x 8 x 8 chunks  (256 x 256 x 256 normal voxels)
```

### 2.1 Coordinate rules

- **World limit:** legal voxel positions lie within ±2^29 (±536,870,912) per axis. Positions are validated against this limit once, when a coordinate value is created from untrusted or computed input. Within it, sums, microvoxel positions, and squared distances in voxels cannot overflow `i64`, so inner loops need no checked arithmetic. A world may configure a smaller border.
- Negative coordinate conversions must use **floor division** (`div_euclid` / `rem_euclid`), never truncating division.
- No authoritative subsystem may truncate world coordinates into 32-bit floats or integers.
- Rendering derives **camera-relative floating-point coordinates** from integer anchors.
- Physics and movement use `f64` positions, which resolve better than a micrometre at the world limit.
- Spatial objects requiring sub-voxel transforms store an `i64` world anchor plus a bounded local offset.

### 2.2 Spaces

Every world position, chunk key, save key, and interest set carries a `SpaceId`. Unusual places from the game spec—disconnected floating islands, folded interiors, teleport destinations—can be separate spaces joined by portals. True non-Euclidean geometry is out of scope. Only the default space is required until a mod declares another.

### 2.3 Chunk ownership and seamless boundaries

- Every normal voxel—and its entire optional `16^3` microvoxel refinement—belongs to exactly one owning chunk.
- Chunk boundaries align to normal voxel boundaries.
- Subsystems requiring neighbour data receive **read-only halo snapshots** sized to the requesting subsystem's needs (a universal 1-voxel halo must not be assumed).
- An unloaded or unresolved neighbour must **never** be treated as empty space; APIs must distinguish `Air/Empty` from `Unknown`. `Unknown` is solid for movement, postpones meshing and light, and is reported as unknown to mods.
- Mutations at or near boundaries must invalidate affected derived meshes, collision shapes, light, and spatial caches across all overlapping chunks via revision counters.
- **Overtaken results:** a finished result that is no longer the newest may still be shown, if it is newer than what is on screen. Otherwise, a chunk that changes on every tick would never update. It never counts as current, so the next one is already on its way.
- **Revisions are never reused.** They come from one counter for the whole grid, so a result computed for a chunk before it was unloaded cannot pass as current after it is loaded again.
- **Regions are a logical unit** for streaming, generation plans, and activity. They are not a file format (section 12).

### 2.4 Snapshots

Chunk contents are shared copy-on-write, separately for solid voxels, microvoxel bricks, and fluid. Taking a snapshot copies three pointers. Memory is duplicated only if the owner edits a chunk while a snapshot of it is still held, and then only the part that changes.

---

## 3. Voxel World & Microvoxels

### 3.1 Normal voxels and 16^3 microvoxel refinement

- Ordinary terrain and voxel construction default to compact normal voxels referencing a chunk-local palette mapped to stable namespaced material IDs.
- Any normal voxel may be refined into a `16 x 16 x 16` microvoxel grid (4,096 logical cells; smallest geometric unit = 1/16 voxel edge).
- Refinement is native to `WorldGrid` and available identically to procedural world generation and player/mod editing.
- Recursive subdivision below `16^3` is out of scope.

### 3.2 Storage and limits

- **Normal voxels:** a uniform chunk stores one value. Other chunks store a palette with bit-packed indices. A chunk whose palette grows past the break-even point switches to a dense array, so edit cost never depends on palette size.
- **Refined voxels:** logically a parent material plus per-cell material overrides, including `empty`. Physically a small-palette, bit-packed `16^3` brick; identical bricks are shared. A two-material brick takes 512 bytes.
- Unrefined normal voxels pay zero microvoxel storage cost.
- **Refining and unrefining:** changing one microvoxel refines its voxel, which keeps its material as the parent even if none of it is left. When all 4,096 cells hold the same material, the voxel becomes a normal voxel of that material, or air. Replacing the whole voxel discards its refinement.
- **Refinement cap:** at most 4,096 refined voxels per chunk by default, configurable per world. An edit beyond it is rejected with a clear error.
- **State ceiling:** mod-defined mutable state is stored sparsely at the **normal-voxel**, **object**, or **entity** level. Microvoxels inherit their parent voxel's state and override **material identity** only.

### 3.3 Fluids and other non-solid substances

- Each chunk has a separate, normally empty **fluid layer**: one non-solid material (liquid, gas, custom substance) plus 8 bits of mod-defined state (such as level and flow) per normal voxel.
- Fluid may share a cell with a refined voxel. It passes through a face when enough of that face is open.
- The engine does not hardcode a continuous CFD solver. Discrete cell-based fluid rules (Minecraft-like baseline) and alternative gas/substance behaviours are implemented by mods through engine scheduling, neighbour queries, and batch mutation APIs.

---

## 4. Materials & Mod-Defined State

- **Mod-defined definitions:** All materials are registered by `mods/base` or third-party mods using stable namespaced identifiers (e.g., `heartstead:granite`, `example:ward_stone`). Runtime numeric palette IDs are strictly session/chunk-local. A world can have 65,535 materials besides air.
- **Minimal engine schema:** The engine understands only a small core set of generic properties required by native subsystems: render/visual binding, opacity and light emission, collision class, generic physical scalars (e.g., density/friction), and non-solid flags.
- **Extensible mod properties:** Gameplay attributes (hardness, melting point, thermal/magical conductivity, tool tier, transformation rules) live in mod-owned schemas attached to material definitions and queried by mods.
- **Material transformations:** Reactions, phase changes, decay, and environmental transformations are mod-defined behaviours driven via engine mutation commands and scheduling hooks.

### 4.1 State schemas

Mods declare the mutable state they attach to voxels, objects, entities, items, players, and the world as **typed fields in data**. Each schema has a version, and each field has a visibility:

```text
everyone       replicated to every client that can see the owner
owner          replicated only to the owning player
server         never leaves the server
```

The engine stores, saves, replicates, and inspects state from this declaration. A raw-bytes field type exists as an escape hatch and is always `server`. Voxels without state allocate nothing. State belonging to a missing mod is preserved untouched (12.4).

The state of a voxel belongs to its material: it is gone as soon as the voxel gets another one. A chunk can have at most 1 MiB of it.

---

## 5. Objects, Entities, Items, and Assemblies

Not everything in the world is voxel geometry. Static objects and moving entities live in separate stores that share one persistent ID type and one spatial query service (7.3).

### 5.1 PlacementWorld (static spatial objects)

- Covers furniture, machines, workbenches, vegetation/foliage, and build pieces.
- Every object has a **stable persistent ID** and independent authoritative state stored outside chunks.
- Objects may span multiple chunks. Chunks hold **spatial-index references only**—never duplicate authoritative copies.
- Unloading a chunk from rendering or active simulation must never implicitly delete or fragment an overlapping object.
- **Placement rules are object-defined:** The engine provides generic transforms, grid snapping, surface attachment, free placement, and port attachment primitives; mods declare which modes apply to each prototype.
- **Independent representations:** Visual models (including out-of-cell meshes/glTF-style assets) and collision shapes are managed independently of each other and of voxel geometry, grounded in authoritative object state.
- **Generated objects cost nothing until touched.** A tree or plant placed by world generation gets an ID derived from seed, space, chunk, and index, and is regenerated like terrain. It is stored only once something changes or removes it, or when its chunk is saved whole (12.2).

### 5.2 EntityWorld (things that move)

- Covers players, creatures, vehicles, projectiles, and dropped items.
- Entities have persistent IDs and state in their own store, laid out for per-tick updates.
- Entities do not require loaded chunks. A vehicle may continue through unloaded areas under background policy (section 8).

### 5.3 Occupancy

A placed object may declare which voxel cells it occupies and, per cell face, whether it blocks **light, air, fluid, and movement**. This can change with object state, such as a door opening. The engine keeps the result as a derived layer that light, enclosure, fluids, placement, and pathfinding all read.

### 5.4 Items and containers

- The engine natively provides item stacks, optional per-stack state (4.1), containers, and slots. Containers can belong to objects, entities, or players.
- Moving, splitting, merging, creating, and consuming items are engine operations inside transactions (10.2). No failure or crash may duplicate or lose an item.
- Mods define item prototypes, stack sizes, slot filters, weight, and all meaning.

### 5.5 AssemblyWorld (large objects & multiblocks)

- Supports both single large multi-chunk objects and multi-part **assemblies** composed of distinct voxels and/or placed components.
- Components retain individual identity while participating in shared assembly validation, state, and process slots.
- **Explicit typed connections:** Physical adjacency does not imply functional linkage. Objects declare named, typed **ports/interfaces** (e.g., mechanical, fluid, item, power, or arbitrary mod-defined port types). Compatibility and optional automatic connection detection are mod-defined over engine port primitives.
- The engine maintains which ports form one connected network and updates it natively as parts change. Mods define what flows through it.
- Construction blueprints/ghosts, spatial validation rules, and state transitions are data/mod-defined rather than hardcoded engine scans.

---

## 6. Light and Enclosed Volumes

Both are derived data: solved natively and asynchronously, rejected when stale, and never saved.

### 6.1 Light

- Sunlight and block light are stored per normal voxel, from material opacity and emission and the occupancy layer.
- Refined voxels pass light according to how open each of their six faces is.
- **Sky exposure:** a per-column summary, seeded by world generation and updated by edits, answers whether there is open sky above a position even when the chunks above are not loaded.
- The server solves light where gameplay asks for it. Each client solves its own for rendering. Light is not replicated.

### 6.2 Enclosed volumes

- A native service finds bounded volumes and reports their size, boundary materials, openings, and contained objects, updating incrementally as voxels and occupancy change.
- Searches have an explicit size limit; anything larger is reported as not enclosed.
- The engine has no notion of a room type. Mods decide what an enclosed volume means.

---

## 7. Collision, Physics, and Spatial Queries

### 7.1 Movement

- Players and creatures are upright boxes that move by sweeping against voxels, microvoxels, and objects. They are not rigid bodies. Their sizes are multiples of 1/1024 m, so rounding can never push them into anything.
- The movement controller is native and driven by server-set parameters (size, speed, sprinting, crouching, jumping, mantling, swimming, climbing, carried weight). There is no stamina. Client and server run the same code at 60 steps per second, so prediction never needs mod code.

### 7.2 Rigid bodies

- Vehicles, dynamic objects, and bounded debris use one double-precision physics world per space (`rapier3d-f64`). There are no local coordinate islands.
- Only active areas contain physics bodies. Static terrain contributes collision shapes there and is never simulated as a rigid body.
- Collision geometry is derived asynchronously from authoritative voxel, microvoxel, and object geometry and may be simplified relative to rendered geometry.
- Physics integration respects server authority for gameplay outcomes. It does not need to be deterministic across machines.

### 7.3 Common spatial query framework

All native systems and mods share one unified spatial query service supporting:

- Normal-voxel and `16^3` microvoxel point queries.
- Raycasts and swept/overlap shape queries against voxels, microvoxels, objects, and entities.
- Region/volume occupancy and neighbour queries.
- Path queries over voxels and the occupancy layer.
- Mod-registered query filters (by tag, material class, port type, or collision layer).

---

## 8. Authoritative Time & Selective Simulation

### 8.1 Single monotonic clock

The server owns one authoritative monotonic simulation clock:

```text
world_time: u64   // simulation ticks, 30 per second, fixed for the life of the format
```

Saved times are stored in ticks, so the rate cannot change later.

An overloaded server catches up by at most 5 ticks. Beyond that, `world_time` runs slower than real time. No tick is skipped.

Calendars, daylight, seasons, weather, and mod time cycles derive deterministically from `world_time`, world seed, and configuration.

### 8.2 Activity tiers

Chunk residency, presentation visibility, and simulation activity are independent concerns. Systems choose from three policy tiers per region/object:

1. **Active:** Full simulation (physics, AI, fine-grained updates) around active players or explicitly pinned anchors.
2. **Background:** Reduced-fidelity or event-driven progression for distant areas (e.g., industrial machines consuming inputs and producing outputs without rendering, animations, or detailed collision). Voxel reads in unloaded chunks return `Unknown`.
3. **Suspended:** Authoritative state persisted cleanly with zero ongoing CPU cost until re-activated.

### 8.3 Hybrid advancement model

The engine does not force every system to tick every frame. Mods may register:

- **Fixed-step active systems** for entities or local real-time interactions.
- **Lazy elapsed-time processes** for self-contained things such as a crop or a single furnace, evaluated on load, interaction, or inspection from `current_world_time - last_evaluated_time`.
- **Scheduled future events** persisted in a server-authoritative priority queue. Anything that affects another object uses these, so connected production stays correct across chunk unloads and server restarts.

Rules for lazy processes:

- Evaluating from time 1 to 3 must equal evaluating from 1 to 2 and then 2 to 3. Every process type is tested for this.
- Budgets spread work across ticks. They never discard elapsed time.
- Saving evaluates nothing; it stores the last evaluated time.

---

## 9. Deterministic Cubic World Generation

### 9.1 Staged generation

World generation is a pure function of seed, generator component, world config, generation-affecting mod content, and position. It runs in stages:

```text
plans      coarse cells much larger than a chunk, from the seed alone
           (rings, continents, rivers, chasms, dungeon sites)
terrain    fills one chunk; reads plans
features   trees, ores, burrows, structures, generated objects; reads plans and earlier
           stages of neighbouring chunks
```

- **A stage writes only to its own chunk.** It may read earlier stages of neighbours within a radius it declares up front. Something crossing a border is evaluated by every chunk it touches, and each writes its own part. No stage sends output to another chunk.
- **Several mods can take part.** Their terrain runs in load order, each on what the one before has made, and then their features in the same order. Features only see the finished terrain around them, never other features, because those may not exist yet.
- The engine schedules stages and their dependencies. Output must be **identical regardless of request or exploration order, and of where chunks begin**.
- Anything larger than the maximum feature radius must be a plan.

### 9.2 Contract

- **Batched:** hooks exchange whole chunk-sized buffers with the engine, never per-voxel calls.
- **Sampling step:** every terrain request carries a step (1, 2, 4, 8, ...), so distant terrain can be generated coarsely by the same code (13.3).
- Generation runs **authoritatively on the server**. Clients run it only for distant terrain. Near terrain always comes from the server.
- Generation also outputs sky exposure (6.1) and generated objects (5.1).
- The generator says where the world begins. The engine finds the ground there.
- A generator can only ask for materials and their properties when it starts, so a save can store the answers with it (12.2).
- A chunk whose generator fails stays missing. It is never replaced by an empty one, and never saved.
- **Validation tooling:** Mods validate their worlds in their own tests, which can generate any part of any seed (starting viability, route connectivity). The engine provides maps, cross-sections, and a check of what every generator has to fulfil (9.3, seams).

### 9.3 What must be deterministic

World generation and lazy processes must produce **bit-identical results across machines and operating systems**, because unmodified chunks are regenerated instead of saved. Physics, AI, and general simulation need not, because one server decides.

The engine enforces this for mods as follows:

- Relaxed SIMD is off.
- NaN bit patterns must not reach the output. Generators return materials, not floating-point values, but could hide one in a plan. The contract test finds that. Wasmtime's own NaN canonicalization stays off in play, because it more than doubles generation time.
- No clock, random, or WASI imports. Randomness derives from the seed.
- The mod SDK supplies a hash map with fixed ordering. Rust's standard one seeds itself from memory addresses on the Wasm target, which makes iteration order depend on what the instance did before.
- Native code on these paths uses the `libm` crate for functions such as `sin` and `pow`, and never the platform's version.
- A contract test generates the same chunks on fresh and reused instances, in shuffled order, across threads, with NaN canonicalization on and off, and on Windows and Linux, and compares hashes. A difference between the two NaN modes means a mod leaked NaN bits.

---

## 10. Server Authority, Multiplayer, and Streaming

### 10.1 Server-first execution

- **Single-player:** Runs the authoritative server **in-process** alongside the client over an in-memory transport using the exact same serialization/command contract as network sockets. This transport can simulate delay and packet loss.
- **Player-hosted & dedicated multiplayer:** Uses the exact same server runtime over **QUIC** (`quinn`), with reliable streams for world state and unreliable datagrams for movement. The confirmed position of a client's own player travels with the world updates, so both always belong to the same moment. Dedicated servers run **fully headless** with zero rendering, windowing, or audio dependencies.
- Worlds are portable between local, player-hosted, and dedicated servers without format conversion.

### 10.2 Authoritative mutation & replication

All authoritative world mutations pass through one pipeline:

```text
client intent or mod event
  -> command envelope
  -> permission, reach, & precondition validation
  -> atomic transaction on authoritative stores
  -> commit/rollback + revision bumps + deterministic events
  -> persistence dirtying & interest-filtered replication
```

- Replication uses a server-owned stream sequence independent of client command sequences.
- After applying the update for a tick, every chunk a client has is identical to the server's at the end of that tick. A transaction never shows up in part.
- Updates carry the latest state of whatever changed, not its history, so a slow client never builds up a backlog.
- The server loads the chunks that players can see, nearest first, and unloads those that nobody has been near for a while. It decides that from where the players are, not from what clients ask for. A changed chunk is never dropped: it is stored first and comes back from there.
- Interest management operates in **3D, per space, across multiple independent players** simultaneously; fields a client may not see (4.1) are stripped before serialization.
- Clients predict their own movement, converging smoothly on server corrections. They may also show the expected result of their own commands until the answer arrives, but keep it apart from the confirmed copy.
- The steps and commands of a player run in the order in which the player made them. A step waits for the commands before it, for at most half a second.

### 10.3 Server operations & diagnostics (scoped boundary)

Server-side player profiles, persistent discovery state, structured UTC + `world_time` admin/chat logs, permissions, and crash-safe rotation belong to the dedicated server/ops layer, to be specified when network multiplayer is built. The core engine reserves clean hooks for stable Player UUIDs, command permission checks, and structured server event sinks from day one.

---

## 11. Mod-First Architecture (Strict Sandboxed Boundary)

### 11.1 Official game as an ordinary mod

- `mods/base` loads through the exact same discovery, validation, provenance, and execution pipeline as third-party mods.
- No privileged native Rust backdoors exist for Heartstead gameplay inside `engine/`.

### 11.2 Sandboxed WebAssembly component runtime

- Behaviour mods—including `mods/base`—compile to **WebAssembly Components** executed by the engine's embedded Wasm runtime (`wasmtime`) against versioned **WIT (WebAssembly Interface Types)** contracts. The world-generation contract is versioned separately, because saves depend on it (12.2).
- A mod may contain a **server component**, a **world component**, and a **client component**.
  - The **server component** owns gameplay rules.
  - The **world component** generates the world. It is a component of its own, because a save keeps a copy of it forever (12.2), and an edit of gameplay rules must not rebuild the world.
  - The **client component** reads replicated state, responds to named input actions, builds UI from engine widgets, triggers sound and particles, and sends requests to the server. It can never change the world.
- Mods receive **zero raw access** to the filesystem, network sockets, OS processes, raw Vulkan handles, or arbitrary engine memory.
- Every invocation runs under a **limit of instructions and a memory limit**; runaway or faulting mods fail visibly without crashing the server. Server handlers and world generation count instructions (fuel), and calls to the engine count by how much work they are, so the same call stops at the same place on every computer.
- **Performance rule:** Engine-to-mod interfaces are **data-oriented and batched** (chunk buffers, query batches). Changes of voxels are told one by one, so that each reaction is its own transaction and one mistake costs only one of them. Hot inner loops (meshing, light, culling, broadphase collision, spatial indexing, pathfinding, compression, network framing) remain native Rust inside `engine/`.

### 11.3 No lasting state in Wasm memory

All lasting mod state lives in engine stores (4.1). Wasm memory is only a cache, and the engine may discard an instance at any time. This is what makes recovery after a trap, pools of parallel instances, and hot reload safe.

### 11.4 Handlers are transactions

- Each handler call is one transaction. Writes go straight into the engine's stores, which log the old values.
- Reads of a single cell, object, entity, or container, and all voxel queries, see the handler's own writes. Derived data, such as light and enclosed volumes, shows the state from before the handler ran.
- When the handler returns, the engine validates and commits everything. A trap or failed check takes everything back, including revisions, and nothing is reported or sent.
- Handlers run in mod load order, then registration order.

### 11.5 Content pipeline & compatibility

- Content loads in deterministic stages: `discovery -> dependency/order resolution -> schema & semantic validation -> data patches & provenance trace -> asset/shader cooking -> Wasm component instantiation -> save migration hooks`.
- The resolved prototype database is immutable for a world session and records per-field provenance for debugging and conflict inspection. During development, hot reload replaces the whole database and all mod code at a tick boundary. Materials keep their runtime numbers, new ones are added at the end, and one that disappeared becomes a placeholder (12.4). Merging or renaming a material needs a restart.
- **Merging:** any mod that lists both can declare that one material is another one. Its name then means the remaining material everywhere, in data and in code. Values of the remaining one win, and gaps are filled from the merged one. The engine reports materials that probably exist twice.
- **Renaming:** a mod can say which name one of its materials had before. Existing worlds then have the new one.
- Multiplayer handshakes verify compatible mod sets, versions, and content fingerprints before session join. Players install mods themselves; downloading them from a server is out of scope for now, because it is a security project of its own.

### 11.6 Mod SDK

`sdk/` contains the Rust library mods are written against. It is a supported product with its own documentation. Mod logic must be testable natively, without starting the engine.

---

## 12. Persistence & Long-Lived Saves

### 12.1 One transactional database

- Each world is one SQLite database. A save is **one transaction across every store**, so a crash leaves either the previous save or the new one, never a mixture.
- Only changed records are written. Snapshots are taken from immutable views and written on a background thread, every ten seconds and at the end.
- Each world has its own list of mods. A mod that is installed later has to be added to it.
- It stores: world metadata (seed, `world_time`, config), the active mod set with its versions, a table mapping stable namespaced IDs to compact save-local numbers, modified chunks, objects, entities, items, assemblies, scheduled events and processes, changes that mods have not been told about yet, per-mod world state, and player profiles.
- Materials and fields of mods have the same numbers in the save and in the running game. A number is never used for something else.
- If a save cannot be written, the server ends with the reason. A server that has crashed never saves.

### 12.2 Saves do not depend on today's generator

- Unmodified chunks are not saved. They are regenerated.
- A **modified chunk is saved whole**, including its generated objects, and never as a delta against generated terrain.
- The save stores **a copy of the generator component** it was created with, together with the answers that it got when it started, and keeps using it. A mod update does not change an existing world's terrain unless someone explicitly upgrades the world. Then, everything that nobody has changed is made again.
- A world can also save every chunk that somebody has seen. Then, an upgrade only affects places where nobody has been.

### 12.3 Format rules

- Records carry version headers and checksums. Schemas have explicit migrations. Values that a field can no longer have stay in the save until something else is written there.
- **Derived data is disposable:** Visual meshes, collision shapes, light, enclosed volumes, and spatial acceleration structures are never treated as authoritative save state.

### 12.4 Missing prototypes

If a mod is removed or fails to load, unknown materials, items, objects, entities, or assemblies are preserved as `MissingPrototypeObject` placeholders retaining their original namespaced ID and payload—never silently deleted or reinterpreted. Materials keep their number and whether they are solid, and look like something is missing.

A mod that is on the world's list but not installed is an error. Taking it out is an explicit step.

---

## 13. Client, Rendering, UI, and Debug Tools

### 13.1 Scene-level boundary with a Vulkan backend

- Presentation consumes read-only extracted snapshots; it never owns or mutates authoritative state.
- The same view gives the same picture anywhere in the world, pixel for pixel. Positions are subtracted as integers before they become `f32`.
- `hs_render` describes **what** to draw, plus backend-neutral work such as meshing. Backends decide **how**:
  - **Vulkan 1.3** (primary GPU backend via `ash`, owning all GPU handles, memory allocation, pipelines, and command submission privately). There is no general GPU abstraction layer around it.
  - **Headless backend** for client tests in CI. The dedicated server contains no renderer at all.
- Supports greedy/culled normal-voxel and `16^3` microvoxel meshing, out-of-cell `PlacementWorld` meshes, foliage, emissives, camera-relative transforms, and async background mesh building.
- **Closed surfaces:** the surface of the world never shows a gap, in any frame. Meshes that a change affects together swap together, and merged faces are drawn very slightly larger, so that rounding leaves no cracks between them.
- **Distant microvoxels** are drawn coarser, about where they get smaller than a pixel. A coarser cell is solid if anything in it is. So less detail only ever covers more, and chunks of different detail fit together.

### 13.2 Shaders, resource packs, and shader packs

- Shaders are written in WGSL and compiled by the engine with `naga`, both for the engine and for packs. Every compiled shader must pass full validation, without exceptions.
- Resource packs override textures, meshes, audio, UI skins, and material parameters via logical IDs without altering gameplay authority.
- Shader packs plug into validated engine extension points (surface materials, water, foliage, sky, post-processing) and are compiled/validated by the engine, with bounds checks inserted. A pack that fails falls back to the engine's shader. Mods never receive raw Vulkan access.

### 13.3 Far terrain

Beyond the full-detail radius, clients generate coarse terrain themselves using larger sampling steps (9.2). The server sends summaries of areas players have changed, so large builds stay visible from a distance.

### 13.4 UI, input, and audio

- Game screens, HUD, and controls are built by client mod components from engine widgets, layout, and text. Input arrives as named, rebindable actions.
- The engine provides positional audio with occlusion, music, and particles, triggered by mods.
- Debug tools use a separate UI (`egui`) that does not depend on mods.

### 13.5 Built-in debug infrastructure

Debug inspection is first-class engine infrastructure from the first window onward. Each overlay or inspector arrives together with the system it inspects:

- `i64` coordinates, spaces, chunk/region boundaries, and halo/dirty-revision state.
- Normal vs. microvoxel cell inspection and palette/provenance trace.
- Render vs. collision bounds, occupancy, light, enclosed volumes, assembly parts/ports, and spatial query rays.
- Simulation activity tier (`active` / `background` / `suspended`), scheduled events, and per-subsystem frame/tick profiling.
- Server vs. client replication state and network interest volumes.

---

## 14. Targets

| Topic | Target |
|---|---|
| Simulation | 30 ticks per second |
| Player movement | 60 steps per second, two per tick |
| Multiplayer | 8 players |
| Platforms | Windows and Linux |
| Reference hardware | A Linux laptop with a Core Ultra 7 258V, its built-in Arc 140V graphics, and 32 GB of memory, plugged in |
| Best quality | 60 fps at 1080p |
| Medium quality | 120 fps at 1080p, also in the slowest 1% of frames |
| Processor time per frame | At most 4 ms, also in the slowest 1% of frames |
| Required graphics | A GPU and driver with Vulkan 1.3 |
| World size | Configured per world, within the limit in 2.1 |

Performance is judged on the reference hardware, not on a faster development machine.

Every queue, allocation, payload, per-frame budget, and Wasm call has an explicit upper bound. Budgets are set from measurements and recorded in Project Status.

---

## 15. Change Rules & Non-Negotiable Constraints

1. All authoritative world/chunk coordinates are signed `i64` inside a `SpaceId`, use floor division, and are validated against the ±2^29 world limit on creation.
2. Chunks (`32^3`) and regions (`8^3` chunks) are strictly cubic.
3. Microvoxel refinement is `16^3` and overrides material identity only; mutable state lives on normal voxels, objects, entities, items, players, and the world.
4. Terrain, spatial objects, entities, items, assemblies, and derived data remain separate stores.
5. Worker threads consume immutable bounded snapshots; owner threads check their revision, and never treat an overtaken result as current (2.3).
6. All queues, allocations, payloads, per-frame budgets, and Wasm executions enforce explicit upper bounds.
7. `mods/base` uses the exact same data + sandboxed Wasm component pipeline as third-party mods.
8. Mods keep no lasting state in Wasm memory. Each handler call is one transaction.
9. A world-generation stage writes only its own chunk.
10. World generation and lazy processes are bit-identical across machines.
11. Every world runs an authoritative server; headless execution is always first-class.
12. A save is one atomic transaction. It preserves stable namespaced IDs, versioned schemas, and `MissingPrototypeObject` placeholders, and does not depend on the current generator.
13. Vulkan types remain strictly private behind the renderer boundary.

---

## 16. Why These Choices

Recorded so they are not reopened by accident. "Old engine" means measurements from this repository's previous C++ version, taken on a Linux laptop: a direction, not a target.

- **Stages pull, never push (9.1).** v0.3 let chunks emit features into their neighbours. A chunk's contents then depended on which neighbours had already been generated, contradicting order independence.
- **No state in Wasm memory (11.3).** After a trap, an instance's memory cannot be trusted, and anything kept there was never saved.
- **Whole chunks and a stored generator (12.2).** A delta only makes sense on the exact terrain it was made against. Generators change constantly during development, and every change would have damaged existing builds.
- **Bounded determinism (9.3).** Requiring it everywhere would be very expensive, above all in physics. Leaving it vague means it gets skipped where it matters.
- **NaN canonicalization off (9.3).** First approved as on. Measured at 2.5 to 3 times native speed, against 1.3 without it, so a test now does that job.
- **Lazy process rules (8.3).** v0.3 capped catch-up work and evaluated on inspection and saving. Results could then depend on the budget, or on how often someone looked.
- **State schemas (4.1).** The engine cannot strip private fields from, or inspect, bytes it cannot read.
- **SQLite over region files (12.1).** Several files cannot be replaced atomically together, so a crash could duplicate or delete items. The usual answer is a custom journal; the old engine had one, and a full checkpoint of 16,384 chunk records took about 48 seconds. `redb` was the pure-Rust alternative, but it has already dropped support for an older file format, while SQLite commits to its format through 2050.
- **One list of numbers for the save and the game (12.1).** With names in every chunk, or with other numbers in memory, each chunk would have to be translated, and the stored generator would still use the old numbers.
- **The position of a chunk is a separate index (12.1).** As the key of the table itself, it made the file 1.7 times as large, and reading 6 times as slow, because the records are too large for it.
- **Coordinate limit (2.1).** Checked arithmetic at every step is slow and easy to forget, and squared distances overflow long before positions do. Reaching the limit at 5 m/s takes over three years.
- **Bit-packed bricks over sparse lists (3.2).** A sparse list at two bytes per entry is larger than a full two-material brick once 6.25% of cells differ, which burrows and chiselled blocks pass at once.
- **Refinement cap (3.2).** One fully refined chunk would hold 134 million microvoxels.
- **Dense fallback (3.2).** In the old engine, palette-only storage made edits in very mixed chunks over 1,700 times slower than dense storage. The fallback removed that.
- **Palettes count uses (3.2).** Without counts, every edit in a chunk whose palette is exactly full has to search the whole chunk for a free entry. That took about 70 us per edit instead of 12 ns.
- **One revision counter (2.3).** With a counter per chunk, a chunk that unloads and reloads starts again at 1 and could accept a mesh made for its earlier self.
- **Separate object and entity stores (5).** Furniture rarely changes and belongs to a place; entities move every tick.
- **Generated objects stored on change (5.1).** At 300 plants per column and a radius of 12 chunks, about 187,500 are in view.
- **Native items (5.4).** If every mod built its own, each would need its own duplication-proof transfer, and mods could not share a chest.
- **Occupancy (5.3).** A door is an object, not a voxel. Without this it could not block light, hold back water, or complete a room.
- **Native enclosure (6.2).** Rooms are a core pillar of the game, and flood-filling volumes is exactly the kind of inner loop that must stay native.
- **Separate fluid layer (3.3).** If a cell were either solid or fluid, water could not enter a burrow, surround a fence, or sit in a carved basin.
- **Sizes in 1/1024 m (7.1).** Within the legal range, adding and subtracting them at a surface is exact. In 630,000 random steps, no box ever ended up inside anything. With 0.3 m, up to 2.6% did, and hiding that takes a tolerance everywhere.
- **Steps wait for commands (10.2).** In a simulation with 100 to 120 ms of delay each way and 3% loss, digging a tunnel gave 58 visible corrections per minute without guessed edits, 30 when commands could arrive late, and none this way.
- **Double-precision physics (7.2).** Local islands must be created, merged when players meet, and split again. `f64` covers the whole legal range without any of that.
- **Fuel over epochs (11.2).** A deadline also stops healthy mods when the computer is busy, and nobody can reproduce it. In handlers, the cost of counting instructions was too small to measure. Generating a full view took 1.38 s instead of 1.34 s, and with a deadline, a chunk could be missing just because the computer was busy.
- **One call per change (11.2).** In batches, one mistake would take back the reactions to hundreds of changes. A call costs about 0.2 us, and separate transactions inside a batch would save only half of that.
- **Merging instead of groups of materials (11.5).** With "any copper", recipes work, but the ground still has ten kinds of copper ore. Merging leaves one.
- **Transactions with read-your-own-writes (11.4).** If handlers only returned a list of commands, a mod could not place a block and check it in the same handler.
- **Undo log over a write buffer (11.4).** v0.4 first had handlers write into a buffer, so raycasts could not see what the handler had just built. The log was also faster for small transactions, and it knows exactly which voxels to send to clients.
- **Latest state over a change history (10.2).** Sending every change makes a backlog grow without limit when a connection is slower than the world changes.
- **Client components (11.2).** With server-only mods and no gameplay in the engine, the base game could not have an inventory screen.
- **Sampling step from the start (9.2).** Full detail cannot reach the horizon: a radius of 12 chunks, 8 up and down, is already 10,625 chunks. Adding the step once generators exist would mean rewriting them.
- **Spaces from the start (2.2).** Adding them later would touch coordinates, saves, networking, and every mod.
- **No general GPU layer (13.1).** Rendering was by far the largest part of the old engine, at 180 files. A second GPU backend is not planned.
- **WGSL and `naga` (13.2).** Pure Rust, no toolchain to install, and able to validate shader packs at runtime.
- **Vulkan 1.3 (13.1).** The last `ash` release is from April 2024 and covers 1.3 fully.
- **`egui` for debug tools (13.4).** Every inspector would otherwise need its own layout, scrolling, and input code.
- **A laptop we have as reference hardware (14).** It was a GTX 1060 before, which nobody could measure on. On the laptop, processor and graphics also share one power limit and one memory, so work saved on either side helps both.
- **120 fps at medium quality, not at the best (14).** It leaves room for graphics half as fast to reach about 60 fps. Asking the same of the best quality would cost light, shadows, and view distance, and help nobody, because players with slow machines turn those down anyway.
- **A limit for the processor alone (14).** The laptop is slow at graphics, but its cores are as fast as those of a good desktop. Without this limit, the game could run well there and stutter on older processors without anyone noticing. With it, one half as fast still manages 120 fps.
- **"Replication", not "NetworkWorld" (1).** "Network" means power, fluid, and item networks in this engine.
- **QUIC (10.1).** Encryption and congestion control come with it. The old engine's own UDP protocol lacked both.

**Challenged and kept:**

- **Strict Wasm for the base game.** The highest-risk choice, so it was tested first. World generation runs at about 1.3 times native time.
- **Direct Vulkan over `wgpu`.** `wgpu` would be less work. Vulkan gives more control over streaming and indirect drawing.
- **`32^3` chunks.** The old engine's comparison with `16^3` found no reason to change.
- **One voxel model for terrain and construction.** Occupancy covers the objects that act like walls.
- **Full serialization in single-player.** It costs a little and prevents a whole class of multiplayer-only bugs.
