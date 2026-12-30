# Chunk 11: Saves

**Date:** 2026-12-30
**Status:** Approved
**Spec:** sections 4.1, 11.5, and 12 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

Worlds last. You quit, come back, and everything is exactly as it was: what was built, where everybody stood, what mods remembered. If the game crashes, at most the last ten seconds are gone, and never the world.

Each world has its own list of mods and its own land. An update of a mod doesn't move mountains in a world that already exists, and taking a mod out doesn't destroy what was built with it.

**Not included:** a menu to choose worlds and mods (chunk 17), so this works with options on the command line for now. Objects, items, and machines are saved by the chunks that add them (12 to 15). Clients don't see the state of voxels before they have code that could use it (17). Regular backups.

## What I tried out

With throwaway code, on the laptop. The chunks are from the sandbox, each with 200 random edits and ten chiselled voxels. The world had 150,000 of them.

| | Result |
|---|---:|
| Size of a changed chunk in the save | 4.9 KB |
| Packing it harder, for 8 times the work | 6% smaller |
| Saving 256 chunks, safe even if the power fails: median / slowest 1% | 5 / 17 ms |
| Reading one chunk while saving nonstop, with 6 threads | 5 us |
| Finding out that a chunk was never changed | 1.5 us |
| What the tick pays for each changed chunk | 0.1 us |
| Copy of the sandbox's generator, packed | 0.7 MB |
| A full view of 10,625 chunks, if unchanged ones are saved, too | 19 MB |
| Copying the whole world of 790 MB | 0.4 s |

- The format from the network is good enough for saves, so there will be only one.
- The obvious way to store chunks, with their position as the key of the table, made the file 1.7 times as large and reading 6 times as slow as a separate index (measured on this computer).
- Chunk 1 already killed a program 40 times while it was saving. The database was intact each time.

## Approaches

### Numbers of materials

In memory, a material is a number, and the numbers change with the mods.

- **Each chunk stores the names of its materials.** Simple, but every chunk has to be translated when it is loaded, and the old generator still thinks in old numbers.
- **The world has one list of names and numbers, and the game uses the same numbers.** New materials are added at the end, and a number is never used for something else. Chunks and the generator fit without translating anything.

I'd use one list. Reloading mods while playing already works like this.

### Land after an update of a mod

The spec says that a world keeps its generator until somebody explicitly wants the new one. What that does is open:

- **Everything that nobody has changed is made again.** Small saves, and new ores also appear close to home. But the hill next to your house may be gone.
- **Only places where nobody has been yet get new land.** What you know stays, with cliffs where old and new meet. For that, the world would have to run all of its old generators next to the new one.
- **The same, but by saving everything that somebody has seen,** also if nobody has changed it. Larger saves, and no old generators.

A world makes everything again by default, as after an edit of `world/` today, and only when you ask for it. With `--save-all`, it saves everything instead, from then on.

### A mod that is missing

- **Go on without it.** Then a folder that you moved by accident shows up as pink holes in your house.
- **Don't start, and say what is missing.** Taking a mod out is a step of its own.

I'd not start. Nothing would be lost either way, but mistakes should not look like decisions.

### State of a voxel when the voxel changes

- **It stays at the place** until a mod removes it. Then a stone that somebody puts where a crop was has the crop's growth.
- **It goes with the material.** Another material means that the state is gone. A mod that turns grass into dirt and wants to keep the moisture reads it before and writes it after.

I'd let it go with the material. Forgetting about it then does no harm.

## What it looks like

```text
saves/test/
├── world.db              everything
├── before_new_land.db    a copy, only after --new-land
└── lock                  so that no second game opens it
```

```powershell
cargo xtask play                                      # as before: a new world that is gone when you quit
cargo xtask play --world saves/test                   # goes on in this world, or creates it
cargo xtask play --world saves/test --remove copper   # takes a mod out, --add puts one in
cargo xtask play --world saves/test --new-land        # uses the land of the mods as they are now
cargo xtask play --world saves/test --save-all        # from now on, land that somebody has seen stays forever
```

```toml
# A material that has another name since the last version
[renamed.material]
oak = "oak_log"

[state.voxel.crop]
version = 1

[state.voxel.crop.fields.growth]
type = "integer"
max = 7
default = 0
visible = "everyone"
```

```rust
// In `start`
growth: start.voxel_value("crop", "growth")?,

// In a handler
let growth = world.get_at(self.growth, at)?;
world.put_at(self.growth, at, growth + 1)?;
```

## What gets built

A new crate, `hs_persist`, knows the database. `hs_server` decides what to save and when.

### What is in a save
- The seed, the time, and the limit for refined voxels.
- The list of mods with their versions, and the names and numbers of all materials and fields.
- Each generator as it was when the world was created, with everything that it had asked for.
- Every chunk that somebody has changed, as a whole, with the state of its voxels.
- Everybody who has ever been there: where they are, how they move, and what mods remember about them. If something is in their place when they come back, they start where the world begins.
- What mods remember about the world.
- Changes that mods have not been told about yet. Without them, gravel would hang in the air after loading.

### Saving
- Every ten seconds and when you quit. Between two ticks, the server only notes what has changed. A thread of its own packs and writes it, so ticks don't wait for the disk, except at the limit below.
- One save is one transaction. It has everything from the same moment, or it doesn't exist.
- Changed chunks that nobody is near no longer stay in memory after they are saved. That was open since chunk 6.
- A world without `--world` is saved in the same way, in a temporary folder. So there is only one way for everything.
- F3 shows when the world was saved last, how much that was, and how long it took.

### The list of mods
- A new world gets all mods that are in `mods/`. `--remove` leaves some out.
- A mod that you install later has to be added with `--add`. Whatever it needs comes with it. The log says which mods are there but not used.
- A mod that others need cannot be taken out before them.

### Without a mod
- Its materials stay where they are. They keep their name and number, still stop players or not, and are bright pink. You can dig them out. For other mods, they are materials that nobody has said anything about.
- What it remembered stays in the save, untouched, also in chunks that change meanwhile.
- When the mod comes back, everything is as before.
- The same happens to a single material that a mod no longer has, also while you play. Until now, that needed a restart. Merging or renaming one still does.
- `renamed` turns an old material into a new one instead. Otherwise, renaming one would make every wall of it pink.

### State of voxels
- Mods read and write it like what they remember about players, and only the mod that declared it can change it. It is taken back like everything else if a handler fails.
- Voxels without state take no memory. A chunk with state counts as changed.

### Old values
- If a field gets another type, or a range that an old value is not in, the field starts with its default. The old value stays in the save until something else is written there.
- Mods cannot convert old values with code yet. No mod has any, and nothing is lost until then. I'd add it in chunk 14, together with catching up on time in areas that were not loaded, because both have to happen when a chunk is loaded.

### The land
- The world runs its own copies of the generators, whatever the mods contain now, and even if a mod is gone. The log says so when you edit `world/` in a world that keeps its land.
- With `--new-land`, the world follows the mods, also after every edit while you play. This is how to work on land in a saved world. It cannot be undone, so the world is copied before the first change.
- `--save-all` is remembered by the world, so it is only needed once, best when the world is created. What was seen before that is not saved. After that, new land only appears where nobody has been, and an edit of `world/` doesn't show in places that you have seen.

### Limits

| | Limit |
|---|---|
| Changed chunks that are not saved yet, but already unloaded | 1,024. Then the world is saved early, and if the disk is too slow for that, the server waits |
| State of the voxels in one chunk | 1 MiB |
| Materials that a world has ever had | 65,535 |

### Failures
- **The world cannot be written,** for example because the disk is full: the game ends and says why. Everything up to the last save is there.
- **The server crashes:** it saves nothing more, because nobody knows what state the world is in.
- **A save is damaged:** everything in it has a checksum. The game ends and says which part is damaged. It never makes a new chunk in its place, and doesn't touch the file.
- **The world is open already, or was saved by a newer version:** the game says so and doesn't start.
- **An old generator no longer fits the engine:** the same, and `--new-land` is the way out. What players built stays.

From now on, these are promises: the format of saves, and the interface for generators (`wit/worldgen.wit`), because worlds contain code that was made for it. A small world in the repository has to open in every later version. The interface for game code gets voxel state, so mods have to be built again, which `cargo xtask play` does.

**Dependencies:** `rusqlite` with SQLite 3.55 built in, in C, like zstd. With it come five small crates that are new: `libsqlite3-sys`, `hashlink`, `fallible-iterator`, `fallible-streaming-iterator`, and, only for building, `vcpkg`.

## Changes to the engine spec

- **4.1:** the state of a voxel is gone when its material changes. The limit per chunk.
- **11.5:** `renamed`. A material that disappears while playing no longer needs a restart.
- **12.1:** how often worlds are saved, that each world has its own list of mods, and that changes which mods have not been told about are saved, too.
- **12.2:** the answers that a generator got are stored with it. New land replaces everything that nobody has changed, or, if a world saves everything, only what nobody has seen.
- **12.3:** values that no longer fit stay in the save.
- **12.4:** a missing mod has to be taken out explicitly. Unknown materials keep their number and whether they are solid.
- **16:** one list of numbers for the save and the game, and the separate index, with the measurements as the reason.
- **Roadmap:** chunk 14 gets converting old values.

## Decided

- An old world doesn't get new land by itself, for example the ores of a mod that is added later. The menu in chunk 17 should ask when a mod is added.
- A full disk ends the game with a clear message, instead of a warning that somebody overlooks.
- Converting old values with code waits until chunk 14.

## Done when

- A world with random actions of players and mods is closed and opened again. Every chunk, value, and player is the same, and it goes on for hundreds of ticks exactly like one that was never closed.
- A server that saves nonstop is killed 100 times at random moments. Each time, the world opens, and everything in it is from the same moment.
- Taking mods out, changing chunks around their materials, and putting them back leaves everything intact, in random orders, compared with a second, much simpler program.
- An old world has the same land after its mods were updated, reordered, or taken out: the same 700 chunks as in chunk 10, by hash. With `--save-all`, places that somebody has seen stay the same, even with new land.
- Full disks, damaged files, and a second game that opens the same world each end with a message that says what is wrong, and leave the save as it was.
- On the laptop, a full view appears as fast as now, saving never delays a tick by more than 1 ms, and changed chunks no longer pile up in memory. Results go into Project Status.
- `cargo xtask check` passes on Windows and Linux.
