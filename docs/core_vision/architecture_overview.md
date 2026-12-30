# Heartstead — Architecture Overview

Heartstead separates durable server-authoritative simulation from client presentation, keeps all gameplay meaning outside the engine, and enforces a strict sandboxed WebAssembly boundary for both the official game (`mods/base`) and third-party mods.

This is a summary. The [Engine Specification](engine_spec.md) is normative, and wins if the two differ. For build order see the [Roadmap](../roadmap.md). For what is currently implemented and measured, see [Project Status](../project_status.md).

---

## 1. System Data Flow

```text
mods/base + third-party mods + resource packs
        |
        v
[ModWorld] discovery -> dependency order -> schema validation -> provenance DB
        |                                        |
        | server components                      | client components, cooked assets,
        | (Wasm + WIT)                           | validated shaders
        v                                        v
[Authoritative Server]                     [Client Presentation]
  intents/commands                           client replica state
    -> validation & transaction                -> client mods: UI, input, effects
    -> WorldGrid / Placement / Entity          -> native light, meshing, far terrain
       / Item / Assembly stores                -> immutable render extraction
    -> SimulationWorld (world_time)            -> Vulkan (or headless) renderer
    -> dirty revisions & events                -> audio / UI / debug overlays
         |                  |
         v                  v
  [Persistence]      [Replication]
  one transactional  in-memory (SP) or QUIC (MP)
  database per world 3D interest-filtered replication
```

---

## 2. Core Representation Split

| Store | Owns | Explicitly Does NOT Own |
|---|---|---|
| **WorldGrid** | Cubic `32^3` chunks, normal voxels, `16^3` microvoxel bricks, fluid layer, revisions | Entities, spatial objects, assemblies, global time, light, render meshes |
| **MaterialLayer** | Immutable resolved material definitions, sparse normal-voxel mutable state | Hardcoded Heartstead ores, temperatures, or recipes |
| **PlacementWorld** | Static spatial objects (furniture, machines, foliage, build pieces) and the cells they occupy | Chunk terrain cells, duplicate per-chunk object copies, anything that moves |
| **EntityWorld** | Players, creatures, vehicles, projectiles, dropped items | Static objects |
| **ItemStore** | Item stacks, containers, slots, transfers | What an item means, recipes |
| **AssemblyWorld** | Multi-part machine/structure graphs, typed ports, connected networks, validation state | Hardcoded kiln/furnace/railway rules |
| **DerivedVolumes** | Light, sky exposure, enclosed volumes | Room types, anything saved |
| **SimulationWorld** | Monotonic `world_time`, activity tiers, lazy elapsed processes, scheduled event queue, physics, spatial queries | Client frame rate or camera state |
| **Replication** | Sessions, commands, server stream sequence, 3D interest sets, mod handshake | Presentation assets or save file formats |
| **ModWorld** | Prototype provenance DB, Wasmtime host/component pool, WIT bindings, resource/shader registry | Lasting mod state; direct OS, filesystem, or Vulkan access |

---

## 3. Three Identity Domains

Conflating identity domains causes save corruption and multiplayer desyncs. The codebase enforces strict separation:

- **Persistent Identity:** Namespaced string IDs (`heartstead:oak_log`), persistent object/entity/assembly IDs, player UUIDs, and `SpaceId` + `i64` world coordinates. Survives restarts, machines, and mod load-order changes. IDs of generated objects are derived from seed and position.
- **Runtime Identity:** Chunk-local palette indices, generational arena handles, revision numbers, job IDs, and network `NetId`s. Valid only inside their owning session/lifetime.
- **Presentation Identity:** Vulkan buffers/images/pipelines, mesh handles, audio voices, and UI widget IDs. Disposable and fully rebuildable from authoritative state.

---

## 4. Authoritative Mutation & Async Worker Model

### Single mutation path

```text
player input / Wasm mod event
  -> CommandEnvelope
  -> permission + reach + precondition validation
  -> atomic transaction on authoritative stores
  -> commit (bump revisions, emit events, mark persistence dirty) OR rollback
  -> interest-filtered replication to subscribed clients
```

Wasm mods cannot mutate engine memory directly. Each handler call is one transaction that passes through the same validation boundary as player intents. Its writes go straight into the stores, which log the old values, so the handler sees its own writes in every voxel query. A trap takes them all back.

### Immutable snapshots & overtaken results

Expensive work—chunk generation, voxel/microvoxel meshing, light, collision baking, save serialization, and asset cooking—runs on background worker threads using **immutable, bounded snapshots**. Chunks are copy-on-write, so taking a snapshot copies only a few pointers. Workers never hold locks on live world stores or Vulkan handles. Results are checked against the current revisions on the owner thread. One that newer edits have overtaken never counts as current. A mesh may still be shown until the next one is ready.

---

## 5. Making Strict Wasm Fast (The Batching Rule)

Running `mods/base` inside sandboxed WebAssembly components gives Heartstead true mod parity, deterministic isolation, and crash containment from day one. To prevent FFI/boundary overhead from bottlenecking the engine:

1. **Coarse-grained WIT calls:** World generation passes an entire `32^3` chunk buffer across the boundary in one call; simulation passes batches of due events and queries. Changes of single voxels are the exception: each is its own call and transaction, because a mistake then costs only one reaction.
2. **Native inner loops:** Meshing, light, enclosure, frustum/occlusion culling, broadphase spatial indexing, pathfinding, collision shape generation, compression, and network serialization stay native Rust in `engine/`.
3. **Data-first prototypes:** Static material/object/port definitions resolve into native engine lookup tables at load time so hot native queries never need to call into Wasm.
4. **Disposable instances:** No lasting state lives in Wasm memory, so world generation can run on a pool of instances in parallel.

---

## 6. Runtime Topology

All execution modes share the same server core:

- **Single-Player:** Client and Server run in one process, connected via a bounded in-memory transport implementing the same `Transport` trait as networking. It can simulate delay and packet loss.
- **Player-Hosted Co-op:** Local client attaches over in-memory transport while remote peers connect over QUIC to the same server instance.
- **Dedicated Server:** Headless binary (`apps/server`) compiled without any rendering, windowing, or audio crates, exposing only the QUIC transport and admin/diagnostic console.

---

## 7. Rust Workspace Layout

```text
heartstead/
├── Cargo.toml                  # Workspace root
├── engine/                     # Reusable platform crates (zero gameplay knowledge)
│   ├── hs_core/                # Spaces, i64 coords, IDs, clock, budgets, job pool
│   ├── hs_world/               # Chunks, palettes, microvoxel bricks, fluid layer, voxel raycasts and sweeps
│   ├── hs_objects/             # PlacementWorld, occupancy, EntityWorld, ItemStore, AssemblyWorld
│   ├── hs_sim/                 # Movement, light, enclosure, activity tiers, processes, events, physics, queries
│   ├── hs_mod/                 # Content discovery, provenance DB, Wasmtime + WIT host
│   ├── hs_persist/             # The database of a world: records, checksums, saving in the background
│   ├── hs_net/                 # Message framing, in-memory & QUIC transports
│   ├── hs_server/              # Tick loop, transactions, interest, replication
│   ├── hs_client/              # Replica, prediction, streaming, client mod host
│   ├── hs_assets/              # Asset import and cooking
│   ├── hs_ui/                  # Widgets, layout, text
│   ├── hs_audio/               # Positional audio and music
│   ├── hs_render/              # Render extraction, meshing, scene interface
│   ├── hs_render_vk/           # Private Vulkan backend (ash + allocator + WGSL via naga)
│   └── hs_render_headless/     # Contract-verifying backend for client tests
├── wit/                        # Versioned WIT interface contracts shared by engine & mods
├── sdk/                        # Rust library that mods are written against
├── mods/
│   ├── base/                   # Official Heartstead game (data + Rust->Wasm components)
│   └── sandbox/                # Minimal content for testing the engine: `data`, `code`, and `world`
├── apps/
│   ├── client/                 # Graphical client + optional in-process local server
│   └── server/                 # Headless dedicated server
├── tools/
│   └── world/                  # Maps, cross-sections, and checks of world generators
├── tests/                      # Determinism, boundary-carve, save-reload, & MP contract tests
└── docs/                       # Specifications, roadmap, and project status
```

Crates are created when the roadmap reaches them, not all at once.

Dependencies point strictly inward toward `hs_core` and `wit/`. Neither `engine/*` nor `apps/server` may depend on anything in `mods/`. `apps/server` may not depend on `hs_client`, `hs_ui`, `hs_audio`, or any `hs_render*` crate. Mods depend only on `sdk/`. Only `hs_render_vk` and `sdk/` may contain `unsafe` code, the latter in the generated code that connects mods to the engine. Mods need none.

---

## 8. Build Sequence

The build order, with an exit test for every step, is the [Roadmap](../roadmap.md). It replaces the four milestones of earlier versions and covers the same ground in its first three phases.
