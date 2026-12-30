# Heartstead — Project Status

What is implemented, verified, and measured. The plan is in the [Roadmap](roadmap.md), the rules in the [Engine Specification](core_vision/engine_spec.md).

## Progress

| Chunk | State |
|---|---|
| 0. Engine spec v0.4 | Done, 2026-12-28 |
| 1. Risk tests | Done, 2026-12-28, except Windows against Linux (see below) |
| 2. Workspace and core | Done, 2026-12-28: [design](designs/02_workspace_and_core.md), [plan](plans/02_workspace_and_core.md) |
| 3. Voxel storage | Done, 2026-12-28: [design](designs/03_voxel_storage.md), [plan](plans/03_voxel_storage.md) |
| 4. Server core | Done, 2026-12-28: [design](designs/04_server_core.md), [plan](plans/04_server_core.md) |
| 5. Vulkan and debug view | Done, 2026-12-28: [design](designs/05_vulkan_and_debug_view.md), [plan](plans/05_vulkan_and_debug_view.md) |
| 6. Meshing and streaming | Done, 2026-12-29: [design](designs/06_meshing_and_streaming.md), [plan](plans/06_meshing_and_streaming.md) |
| 7. Movement and editing | Done, 2026-12-29, except for how it feels: [design](designs/07_movement_and_editing.md), [plan](plans/07_movement_and_editing.md) |
| 8. Content pipeline | Done, 2026-12-29: [design](designs/08_content_pipeline.md), [plan](plans/08_content_pipeline.md) |
| 9. Wasm host and mod SDK | Done, 2026-12-29: [design](designs/09_wasm_host_and_sdk.md), [plan](plans/09_wasm_host_and_sdk.md) |
| 10. World generation framework | Done, 2026-12-30: [design](designs/10_world_generation.md), [plan](plans/10_world_generation.md) |
| 11. Saves | Built, 2026-12-30, but not tried on the laptop yet: [design](designs/11_saves.md), [plan](plans/11_saves.md) |

The engine code so far:

- `hs_core`: positions, IDs, time, randomness, the job pool, and budgets
- `hs_world`: chunks, microvoxels, fluid storage, batched edits, raycasts, sweeping boxes, and chunks as bytes
- `hs_mod`: reads mods, sorts them, works out what they define together, with a record of who set what, runs their code in a sandbox with limits, and makes the world with their generators
- `hs_persist`: the database of a world, with checksums for everything in it, saved in the background
- `hs_sim`: how players move, the same for client and server
- `hs_net`: messages, and connections inside one program that can imitate a bad network
- `hs_server`: the world, players, commands, updates to clients, loading chunks around players, saving, where new players appear, and what the code of mods can see and change
- `hs_client`: a copy of the world that follows the server, the player's own steps and edits ahead of it, and which surfaces to redo
- `hs_render`: what to draw, as plain data, the checks that every frame has to pass, and turning chunks into surfaces
- `hs_render_vk`: draws it with Vulkan, into a window or an image
- `hs_render_headless`: draws nothing, for tests of the client
- `apps/client`: a window in which you walk, dig, and build in the world that the mods make, with a server of its own and the debug overlay
- `wit`: the interface between the engine and mods
- `sdk`: the crate `heartstead`, with which mods and their worlds are written and tested in Rust
- `tools/world`: draws maps and sections of a world, and checks its generators
- `mods/sandbox`: a small test world with its materials, what players can do, and code that lets gravel fall and blasts holes

Play with `cargo xtask play`. It builds the mods, starts the client, and builds the mods again whenever their code is saved. The overlay lists the controls, and `cargo xtask play --help` the options. `cargo xtask play --delay 100` shows how it plays on a slow connection. The client loads the mods in `mods` in the current folder, or in the folders given with `--mods`. It does not start if their code has never been built, which `cargo xtask mods` does without playing. Without more options, every start begins with a new copy of the same world, which is gone in the end. `cargo xtask play --seed 5` begins with another one.

`cargo xtask play --world saves/test` goes on in the world in this folder, or creates it. A world keeps its mods and its land, whatever happens to `mods`. `--add` and `--remove` change its mods, and `--new-land` its land. With `--save-all`, land that somebody has seen stays the same forever.

`cargo xtask world map` and `cargo xtask world section` draw a world without starting the game, and `cargo xtask world check` looks for mistakes in its generators.

Run `cargo xtask check` before pushing. GitHub runs the same command on Windows and Linux. The tests of the renderer need the Vulkan SDK. Without it, they are skipped and say so.

After changes to the renderer or the window, also run `pwsh tools/window_test.ps1`. It needs a screen, so GitHub cannot run it.

## The reference laptop

Measured on 2026-12-30, after chunk 10: Core Ultra 7 258V, Arc 140V, 32 GB, Debian 13 with KDE on Wayland, kernel 7.3, Mesa 25.0, plugged in, with the "balanced" power profile. `pwsh tools/laptop.ps1` copies the working tree there and runs any command in it.

- **Tests:** all of them pass there, as do the dependency rules, formatting, and lints.
- **Window** (last looked at after chunk 9): it opens on Wayland and draws 1920x1080 at the full 120 fps of the screen, or about 470 without vsync. The validation layers found nothing. This was only standing still: nobody has tried resizing, minimizing, or the controls there yet, and `tools/window_test.ps1` only works on Windows.

| Per picture at 1920x1080, of 16.7 ms | Processor, median (99%) | Graphics, median (99%) |
|---|---:|---:|
| Full view, looking around | 0.27 ms (0.80) | 1.74 ms (3.50) |
| Flying at 50 m/s | 0.38 ms (2.37) | 3.86 ms (5.34) |
| Flying at 200 m/s | 0.49 ms (4.33) | 3.76 ms (5.23) |
| While holes appear | 0.29 ms (2.15) | 1.59 ms (2.83) |
| Most boxes and lines allowed, and overlay | 0.56 ms | 0.57 ms |

| Other | Result |
|---|---:|
| Full view appears, first chunk / all | 0.42 / 5.9 s |
| Catching up after flying at 200 m/s | 3.5 s |
| A dug voxel is on the screen | 14 ms |
| A rough hole of 3 m is on the screen | 49 ms (longest 63) |
| Tick with 8 clients that walk and dig | 1.1 ms |
| The same, and all in a new chunk on every tick | 22 ms |
| Merging 1,000 / 65,530 materials | 3.3 / 243 ms |

Since chunk 10, this is another world, with trees. So these times cannot be compared with older ones exactly.

## Chunk 11: Saves

**Still missing,** mostly because the laptop could not be reached:

- Nothing of this has run on Linux yet.
- Nothing is measured there: how fast a full view appears, how much saving delays a tick, and how much memory a long flight takes.
- No disk has really been full yet. The tests only have a database that may not grow any more, and a save that fails while somebody plays.
- `tools/window_test.ps1` has not run on Windows since this chunk, because it needs a computer that nobody is using.

**What works:**

- **Worlds last.** What was built, where everybody stands, what mods remember, and what they have not been told about yet: everything is saved every ten seconds and at the end, all from the same moment. A world that is closed at random moments goes on tick by tick exactly like one that is never closed.
- **Killed 100 times** while saving nonstop, at random moments. Each time, the world opens, and everything in it is from the same moment.
- **Mods come and go.** In random orders, with chunks that change meanwhile, compared with a simpler program that only knows names: every place has the material that it had, and mods find everything that they remembered. Without their mod, materials are bright pink and otherwise stay as they were. I looked at pictures of a wall before, without, and after its mod.
- **Old land stays.** The same 702 chunks, by hash, after a mod of the world was changed, reordered, taken out, or deleted. With `--save-all`, places that somebody has seen stay the same, also with new land.
- **Every damage is noticed.** For each of about 900 flipped bits in a save, either everything that was saved is still the same, or the save is refused with a reason. No record ever changes or disappears without a word.
- **Messages:** a save that fails, a damaged one, a second game in the same world, a save from a newer version, a missing mod, and another number for an old world each end with a sentence that says what is wrong and what to do. If it happens while playing, a window in the middle says why the game has ended.
- **State of voxels** works like what mods remember about players, and is gone as soon as the voxel gets another material.
- **Memory no longer grows with what somebody has changed.** After a flight of 17 km, client and server take 957 MiB, with and without `--save-all`.
- **Deliberate bugs:** 181 were planted, and 43 went unnoticed at first. Five of those showed code that was not needed, which is gone, and one makes no difference. For the other 37 there are tests now, and each one was planted again and caught.

The most important of those bugs: without one of the checks when a world is opened, a single flipped bit in the index of the database would have hidden a changed chunk, and the game would have made a new one over it.

| Measured on a Ryzen 5 7500F | Time |
|---|---:|
| What saving adds to a tick with 1,000 changed chunks, longest of all | 0.45 ms |
| The same with 10 or 100 | 0.17 ms |
| Saving 2,200 records with 5.6 MiB, in the background | 114 ms |
| Full view appears, all of it | 4.3 s |
| The longest save while flying at 50 m/s and digging, in the background | 32 ms |
| The longest one while flying at 100 m/s with `--save-all`, 13,611 records | 1.2 s |
| Closing the world after that, 657 MiB | 0.7 s |

`cargo bench -p hs_server --bench saving` measures the first three. It fails if saving adds more than 1 ms to a tick.

**An old mistake that came up:** with 60 ms of delay, a computer that stood still for two seconds was enough, and its player could not move any more. The server goes on without players who say nothing for half a second, and it counted what it made up as their steps. So everything that they did afterwards came too late, for good. This has been there since chunk 7. Now only a player's own steps are counted, and they can go on as soon as the server hears of them, also with 100 to 120 ms of delay and 3% loss.

One test should have noticed: "a player can go on after a long silence". It only counted the steps on the player's own screen, while not a single one happened on the server. Now the server has to confirm them.

**Good to know:**

- After opening a world, its time already goes on while the chunks around players are still loading.
- What a mod only keeps in its own memory is gone when a world is closed, as it is when the mod is loaded again.
- If the game crashes, a mod may hear again of the first change that was waiting for it.
- A mod that drops an entry in `renamed` turns that material pink again in chunks that have not been saved since.

**Different from the design and the plan:**

- When a mod changes what everybody can do, this also counts for those who were away. As while playing, it replaces what a mod had given to single players. Only whoever was flying still is.
- F3 shows the chunk and its region in one line, because it has a new one for saving.

**For later:**

- Choosing mods, the seed, and the options of a world without the command line (chunk 17). It should ask whether the world gets new land when somebody adds a mod.
- Mods converting their old values with code (chunk 14).
- Regular backups.

## Chunk 10: World generation framework

- **The world is a mod now.** Hills, caves, ores, bushes, rough ground, trees, and a ravine per square kilometre come from `mods/sandbox/world`, and so does the place where players start. What players can do comes from the data of mods. The generator in the client is gone, and any mods will do if one of them makes a world and one says what players can do.
- **Always the same world:** 702 chunks of the sandbox, 162 of them at the edges of the world, are the same on fresh and used copies of the generator, on one thread and many, with both ways to treat NaN, in one piece, and in native code. Windows and Linux get the hash that is stored in the repository.
- **Nothing is cut off:** trees, caves, and the ravine are the same in one piece and in chunks. A test mod makes a different land for every seed, with everything that the SDK offers, and holds up in the same way. Each planted mistake of a generator was found and called what it is.
- **Bad generators** leave a missing chunk, and the game goes on. A test mod does about 50 things wrong, such as running forever, crashing, or writing nonsense. The messages name the mod, the function, and, after a crash, the line.
- **Editing while playing:** after an edit of the generator, new land is next to the player 0.9 to 1.4 s after saving on the laptop, the sum of the parts below. All of the view follows in 7 s, the nearest first. Random digging, moving, and replacing of the generator lost no change. An edited speed counts at once.
- **Maps:** I looked at maps and sections of the sandbox, close and from far away. 1 km takes 2 s, and 16 km with a pixel for every 16 m takes 20 s.
- **Window:** 143 to 144 fps while walking, flying, and digging. The longest gap between two pictures was 58 ms, while resizing. Client and server take 1.27 GiB of memory, with the validation layers.
- **Deliberate bugs:** 173 were planted, and 41 went unnoticed at first. Three of those showed code that was not needed, which is gone. One makes a call too cheap for mods, which only the new benchmark notices. For the other 37 there are tests now, and each one was planted again and caught.

Three mistakes only came up while measuring and checking on the laptop:

- After an edit of the generator, the new land took more than 23 s to appear. The server compared old and new chunks cell by cell, so that nobody gets what they already have. Comparing two chunks full of microvoxels now takes 0.1 ms instead of 28.
- Some things that a generator can ask of the engine counted as too few instructions, so a chunk could take up to six times as long as intended. A new benchmark spends everything that a function has on one such thing at a time.
- When several threads built the same mod for the first time, one of them could fail. That would have hit GitHub now and then.

**Slower than before:** a chunk of rough ground takes 12 ms instead of 9 on the development machine, because microvoxels now go through the sandbox. The full view still appears as fast as before, but after a flight at 200 m/s, it takes 3.5 s instead of 1.8 to catch up.

| Measured on the laptop | Time |
|---|---:|
| Full view of 10,625 chunks, making them only, with 6 threads | 2.6 s |
| Noticing a saved edit of the generator | up to 0.3 s |
| Building it | 0.5 s |
| From then to new land next to the player / everywhere | 0.4 to 0.6 / 7 s |
| Everything that a function may use up for one chunk, 2 billion instructions | 4 to 91 ms |
| Loading all mods, including their code | 0.16 s |
| Comparing two chunks with 16 materials / with 4,096 bricks | 0.1 / 120 us |
| `cargo xtask world check` with 702 chunks | 9 s |

**Different from the design and the plan:**

- If a new generator cannot make a chunk that is there already, it disappears. The design did not say so, but old land would hide that something is wrong.
- `check` makes chunks with used copies only in a random order, not in their normal order, too. No mistake was found by only one of the two.

**For later:**

- Game code cannot read plans yet, for example to find out which biome a place is in (chunk 12).
- The seed can only be chosen on the command line (chunk 17).
- A cell of a plan reaches from the bottom to the top of the world. If something deep below needs plans of its own, they would have to be cubes.
- Generators cannot write to the log. Whatever is wrong has to be an error.

## Chunk 9: Wasm host and mod SDK

- **Gravel falls** when it is placed in the air or loses its ground, and the rough hole now comes from the mod. A player without a window did both, and I looked at pictures of them.
- **Bad mods are stopped:** a test mod runs forever, crashes, calls itself without end, takes all memory, floods the log, changes too much, and hands over nonsense. Each time, the world was exactly as before, and the message named the function, file, and line. 40 calls that were stopped at random places changed either everything or nothing.
- **Switched off:** a handler that fails 10 times in a row no longer runs until the mod is loaded again. F3 lists all mods, their time per tick, and their failures.
- **Editing while playing:** with `cargo xtask play`, saved code ran after 1.0 to 1.4 s, building included. Code that does not compile and data with mistakes changed nothing, and the game shows what is wrong with the data.
- **The same everywhere:** random actions of a mod had the same result in the SDK's small world for tests and on a real server.
- **Merged materials** are the same as in a second, much simpler program, in 3,000 random sets of mods.
- **Window:** 142 to 145 fps while walking, flying, digging, and dragging, and the same 1.2 GiB of memory as before this chunk. The longest gap between two pictures was 64 ms, while flying.
- **Deliberate bugs:** 105 were planted, and 24 went unnoticed at first. Three of those showed code that was not needed, which is gone, and one makes no difference with this version of Wasmtime. For the other 20 there are tests now, and each one was planted again and caught.

Two mistakes were only found by measuring on the laptop. Setting all microvoxels of a voxel counted as too few instructions, so a mod could take twice as long as intended. And the mod offered holes of up to 8 m, which always needed more instructions than one call has. The limit is 4 m now, and a test tries every size with the real limits.

Not possible yet: mods cannot see or change fluids, and a hole appears only when the server has answered, because the client cannot run the code of mods before chunk 17. Digging and building single voxels are still shown at once.

| Measured on the laptop | Time |
|---|---:|
| A call that does nothing (limit 1 us) | 0.31 us |
| A hole of 3 m (limit 10 ms) | 4.6 ms |
| Telling a mod about its 251 changes | 0.1 ms |
| Everything that one call may use up, 500 million instructions | 7 to 24 ms |
| Loading the sandbox, including its code | 22 to 30 ms |
| Building the sandbox after an edit | 0.4 s |
| Building all mods for the first time, including what they need | 27 s |

The first two come from `cargo bench -p hs_server` and `cargo bench -p client`, which fail above these limits.

## Chunk 8: content pipeline

- **Who won and why:** two test mods change the colour of the same stone. The world shows the later one, and the inspector names both, with file, line, and the reason for their order.
- **The same as a simple program:** thousands of random sets of mods, with circles, missing mods, optional mods, and patches, gave the same order and the same materials as a second, much simpler program, in whatever order the folders were found.
- **Mistakes are explained:** about 100 broken mods give exactly the expected messages, with file, line, and field. 20,000 randomly damaged ones never crashed the program and never led to a message about a line that does not exist.
- **Not solid:** the random players from chunk 7 now also walk through bushes, and are still never corrected.
- **Unknown materials** are refused wherever they could come in: in commands, from generators, and in messages from the server.
- **Deliberate bugs:** 107 were planted, and 24 went unnoticed at first. Two of those showed code that was not needed, which is gone. For the others there are tests now, and each one was planted again and caught. Of 8 more in the fix described below, 2 went unnoticed, one for each of these reasons.

Measured with `cargo bench -p hs_mod` on a Ryzen 5 7500F. The files are already in the memory of the system.

| Loading ten mods with four properties each | Time |
|---|---:|
| 1,000 materials | 8 ms |
| 65,530 materials, almost the most allowed | 0.43 s |

A step of a player takes as long as before, 0.5 us.

Client and server together settle at 1.0 to 1.2 GiB of memory after about five flights, the same as before this chunk. After that, only the holes that players dig are added, until there are saves. The window test warmed up for just two flights and sometimes took the rest for a leak. Now it waits for five.

**Found on the way, from chunk 7:** when the server was held up, for example for 1.5 seconds, players stayed 1.5 seconds behind it for minutes. Walking and digging were guessed, so only everything else came late. The server allowed them just 1% more steps than normal, and that was all they could catch up with. Now it allows them exactly the steps that it was too late for. Two tests of the client also failed on a very busy computer without anything being wrong, and wait for the right thing now.

**For later:**

- All mods in the folder are loaded. Choosing some of them needs a menu or a world to choose them for (chunks 11 and 17).
- Inside a bush, the ground next to it has holes, because it is drawn as if the bush hid it. That needs transparency (chunk 16 or 20).
- Client and server do not compare their mods yet (chunk 23). If they differ, the client leaves at the first material that it does not know.

## Chunk 7: movement and editing

- **Never inside anything:** random players in random mazes of voxels and microvoxels, also at the edges of the world, are never inside anything solid. A second, much simpler program checks every step.
- **Never corrected:** with 100 to 120 ms of delay in each direction and 3% loss, three players walked, sprinted, crouched, jumped, climbed, dug, and built at random for a minute each. The server agreed with every one of their 10,800 steps, to the last bit.
- **Agrees again after a surprise:** when players get in each other's way, or the delay is longer than the client can bridge, they are corrected. Once everything has arrived, client and server are identical again.
- **Two blocks, never three:** pressing jump again climbs a wall of two blocks at every moment of a jump, and never one of three. Only a very short tap in the last tenth of a second comes too late.
- **No gain from cheating:** sending twice as many steps gets a player half a second and 1% ahead. Sending none lets them fall like everyone else.
- **Window:** 144 fps while walking, digging, and resizing. The longest gap between two pictures was 66 ms, while flying.
- **Deliberate bugs:** at first, the tests missed 38 of 150. Of those, 29 showed gaps in the tests, now closed, and nine showed code that was not needed, now removed.

Measured with `cargo bench -p hs_client` and `cargo bench -p client`, on the same machine as below.

| Movement | Time |
|---|---:|
| One step | 0.5 us |
| Repeating 120 steps on the client after a correction | 0.06 ms |
| The same with 4,096 guessed microvoxels | 0.5 ms |

| Tick with 8 clients, each seeing 10,625 chunks | Average |
|---|---:|
| Everyone walks | 0.2 ms |
| The same, with 4 commands each, up to 100 voxels per command | 1.2 ms |
| The same, and all moving at 32 m/s | 2.1 ms |
| The same, and all in a new chunk on every tick | 21 ms |

| From the click to the picture, on a connection without delay | Median | Longest |
|---|---:|---:|
| Digging a voxel | 28 ms | 29 ms |
| A rough hole of 3 m | 49 ms | 86 ms |

The voxel is guessed, so it takes no longer on a slow connection. A test with 400 ms of delay checks that.

**The crash on Linux** that CI showed now and then was not ours, but we have to live with it. Before version 1.4.345, the system's Vulkan loader reads a list without protection while another thread changes it. That only happens with several renderers in one program, like in the tests. The renderer now lets only one thread at a time do any of the calls involved.

A small program that does nothing but these calls crashed in 15 of 16 runs without that rule, and in none of 48 with it. There is no test for it here: our tests create graphics devices so rarely that they passed hundreds of times without the fix, too.

**For later:**

- Beyond about two seconds from the client to the server and back, the player is corrected all the time.
- A rough hole usually changes more than the 4,096 cells that a client may guess. It then only shows up with the answer.

## Chunk 6: meshing and streaming

- **Exact surfaces:** for random chunks with refined voxels, at every level of detail and at the edges of the world, the surface is the one that a second, much simpler program finds cell by cell.
- **No gaps in pictures:** from 450 places inside closed caves, with different detail per chunk, not a single background pixel shows through.
- **No gaps while the world changes:** random edits, replaced chunks, and chunks that leave and return never open a gap, checked in every frame that shows the whole test world. Afterwards, every surface is the same as one made from scratch.
- **Changes survive:** the server never drops a changed chunk. After flying away and back, every hole is still there.
- **Memory** settles at 850 to 985 MiB for client and server together in the test world, plus 110 or 174 MiB on the graphics card. That depends on whether a flight ever needs a second block of 64 MiB for surfaces, which is then kept. In three runs with six long flights each, the last three flights added at most 8 MiB.
- **Edge of the world:** the view there matches the voxels like anywhere else, and the same terrain looks identical there and at the origin.
- **Window:** 144 fps while flying and blasting holes. The longest gap between two pictures was 28 ms.
- **Deliberate bugs:** at first, the tests missed 28 of 133. Of those, 20 showed gaps in the tests, now closed, and four showed code that was not needed, now removed. Two led to the real bugs below. One only shows in a window, so the window test catches it and CI cannot. The last one makes the edge of a hole in the test world slightly smoother, and stays.

The validation layers now also check what shaders read. Until now, they missed any mistake there.

Three real bugs came up on the way, all when the memory for surfaces is full:

- A chunk close by could push out one far away in the same frame in which the far one was finished. The client crashed.
- After a large change, most chunks close to the camera disappeared for a moment.
- The same surfaces were made again and again, sometimes without end. This one was only found when a test failed on a slow CI machine. Now each chunk is tried once until the camera moves or a lot of memory becomes free.

Measured with `cargo bench -p client` at 1920x1080 on an RTX 4070 SUPER and a Ryzen 5 7500F. It fails if a picture takes longer than 16.7 ms in the median, or if Vulkan reports a mistake.

| Making a surface, on one thread | Average | Rectangles |
|---|---:|---:|
| Hills with many microvoxels | 1.5 ms | 38,168 |
| The same with half the detail | 0.7 ms | 4,526 |
| Caves | 0.09 ms | 1,130 |
| Every second voxel solid, the worst case without microvoxels | 1.2 ms | 98,304 |

| Per picture | Processor, median (99%) | Graphics card, median (99%) |
|---|---:|---:|
| Full view, looking around | 0.20 ms (0.49) | 0.61 ms (5.60) |
| Flying at 50 m/s | 0.35 ms (1.40) | 0.71 ms (4.16) |
| Flying at 200 m/s | 0.48 ms (4.86) | 0.35 ms (2.63) |
| While holes appear | 0.35 ms (1.62) | 2.13 ms (3.97) |

- A full view has 10,625 chunks. The first ones are visible after 0.2 seconds, all of them after 3.6. Of those, 2,758 have a surface, which takes 59 MiB.
- A hole is visible 57 ms after the key press on average, and after 85 ms at most. Up to 50 ms of that is waiting for the next tick of the server.
- At 50 m/s, nothing is left to catch up on when the flight stops. At 200 m/s, it takes 0.4 seconds.

**Different from the design:** a chunk whose neighbour is unloaded stays visible and can still change. It uses what the neighbour looked like last. The design would have left it as it was, and an edit there would have opened a gap.

**For later:**

- Where the detail of microvoxels changes, about 64 m away, the step is visible if you look for it.
- A chunk with more than a million rectangles gets coarser, even right next to the camera.
- Light needs more than the 8 bytes per rectangle (chunk 16).
- The edges of voxels are not smoothed yet (chunk 20).

## Chunk 5: Vulkan and debug view

- **Same picture everywhere:** 25 random scenes looked identical, pixel by pixel, at the origin and at all eight corners of the world. This holds on the graphics card here and on the software renderer in the Linux CI.
- **Window:** resizing, dragging, minimizing, and restoring from outside gave no validation messages and no growing memory. Dragging keeps the full 144 fps, and a minimized window uses no measurable CPU time.
- **Overlays of other programs** cause no problems. The window test also passed with them switched on.
- **Random input:** in 12,000 frames of random keys, clicks, jumps, and window sizes, no frame was refused.
- **Missing Vulkan**, an unknown graphics card, and missing validation layers each give a readable message.
- **Deliberate bugs:** at first, the tests missed 39 of 138. Of those, 33 showed gaps in the tests, now closed, and two showed code that was not needed, now removed. The last four cannot be caught here: one changes nothing, one only matters on Linux with Wayland, and two break a rule of Vulkan without a message or a wrong picture on this graphics card.
- **A real bug** came up on the way: after releasing the left mouse button while holding the right one, the overlay no longer reacted.

Measured with `cargo bench -p client` at 1920x1080 on an RTX 4070 SUPER. It fails if any of these takes longer than 16.7 ms. The times of the graphics card agree with a stopwatch within 3%.

| Median time per picture | Processor | Graphics card |
|---|---:|---:|
| Test scene | 0.02 ms | 0.02 ms |
| Test scene with overlay | 0.19 ms | 0.03 ms |
| 65,536 boxes, 65,536 lines, and overlay, the most allowed | 0.76 ms | 0.18 ms |

The client takes about 220 MiB of memory with the validation layers, and 64 MiB of graphics memory, of which it uses 20.

**For later:**

- An error at the start is only printed. A player who starts the game with a double click would not see it and needs a message box before release.

## Chunk 4: server core

- **Exact copies:** in 300 random runs, two clients followed a server through 2.4 million updates and 910,000 commands, on networks with up to 450 ms of delay, 29% loss, and very little capacity. After every update, every chunk that a client had was identical to the server's at that tick.
- **Failed transactions** leave the same content and revisions as before, and nothing is reported or sent.
- **Slow clients:** one that stops reading is not read from either. It later gets the latest state in one update, however much has happened.
- **Damaged data:** random, cut-off, and altered messages, chunks, and patches are refused without a crash.
- **Deliberate bugs:** at first, the tests caught 53 of 56. Two of the others showed gaps in the tests, now closed. The third showed a line that was not needed, now removed. With two more bugs added, all 58 are caught.

Measured with `cargo bench -p hs_client`. It fails if a tick with 8 clients that move and send commands averages more than 16 ms.

| Transaction | Kept | Failed at the end |
|---|---:|---:|
| 1 voxel | 0.3 us | 0.3 us |
| 1,000 voxels | 64 us | 86 us |
| 65,536 voxels, the most allowed | 5.4 ms | 7.1 ms |

| Tick with 8 clients, each seeing 10,625 chunks | Average | Slowest |
|---|---:|---:|
| 4 commands each, up to 100 voxels per command | 1.1 ms | 1.7 ms |
| The same, and all moving at 32 m/s | 2.1 ms | 7.6 ms |
| The same, and all in a new chunk on every tick | 25 ms | 36 ms |

A full view for one client on a connection without delay takes 23 ticks, or 0.8 seconds.

**For later:**

- The 2 ms for new chunks are per client, so 8 clients that all load at once take most of a tick, as the last row shows. This is fine while a tick does little else. Once physics and creatures share the tick, there has to be a limit for all clients together. Encoding a chunk once for several clients would also help (chunk 22).
- Applying 256 KiB of new chunks took the client about 11 ms, too long for a single frame. Since chunk 6, that happens in the background.
- Two clients can use the same player ID until there are logins (chunk 22).

Debug builds are now lightly optimised. This made the slowest test seven times faster.

## Chunk 3: voxel storage

- **Storage:** random edits, copies, and `compact()` match plain arrays exactly, and copies taken along the way never change.
- **Edit reports:** every voxel that a batch changed lies inside the reported box, for solids and fluid.
- **Raycasts:** about 6 million random rays agreed with a check of every solid box. Separate tests cover axes, edges, starts inside a solid, negative positions, the world limit, and unloaded chunks.
- **Deliberate bugs:** the tests caught 25 of 28. Two of the others showed gaps in the tests, now closed. The third showed code that was not needed, now removed.

Measured with `cargo bench -p hs_world` on the machine described under chunk 1. It fails if any kind of edit averages more than 500 ns. The edits were measured again in chunk 4, because each one now also logs what it replaces. That added about 10 to 130 ns.

| Average edit in a batch | Time |
|---|---:|
| Random voxels, 2 to 32,768 materials per chunk | 54 to 111 ns |
| Palette exactly full, each edit a new material | 58 to 173 ns |
| One voxel per batch | 204 ns |
| Random fluid | 97 ns |
| Random microvoxels, 4,096 refined voxels in the chunk | 135 ns |
| Refining and unrefining a voxel next to 4,095 others | 392 ns |

| Other | Result |
|---|---:|
| First edit after a snapshot | up to 1.1 us |
| The same for a microvoxel among 4,096 refined voxels | 12 us |
| Read one voxel / a whole chunk | 18 ns / 10 us |
| Ray through 100 m of air / of refined voxels | 3.3 / 51 us |
| `compact()` on a mixed chunk / on 4,096 bricks | 0.2 / 18 ms |
| Memory of test terrain | 10.7 KiB per chunk, 112 MiB for 10,625 chunks |
| Memory of 4,096 different bricks with two materials each | 2.1 MiB |

The benchmark caught one mistake: refining a voxel in a heavily carved chunk took 1.3 us, because it moved every brick behind it. Bricks now stay in place, and only a list of positions moves.

**For later:** compacting a chunk full of bricks takes 18 ms, so it must stay in the background, as the design says.

## Chunk 2: workspace and core

- **Positions:** property tests hold for negative values, chunk and region borders, and both ends of the world.
- **Same results on both systems:** IDs and randomness match reference values computed separately in Python, on Windows and Linux.
- **Randomness is fair:** the averages of 200,000 separate streams spread as theory predicts.
- **Job pool:** no failure in about 1,380 repeated runs. The tests were also run against 15 deliberate bugs, such as an ignored limit or a lost wake-up, and caught all of them.
- **Dependency rules:** a forbidden dependency added on purpose failed the check, also when it was hidden behind another crate.

## Chunk 1: risk tests

Measured on 2026-12-28 with throwaway code, since deleted. Ryzen 5 7500F (6 cores, 12 threads), Windows 11, Rust 1.99.1, Wasmtime 52.0.1, SQLite through `rusqlite` 0.44. The machine is faster than the reference hardware, so ratios carry over better than absolute times.

The test generator produced 3D terrain with caves, ores, and border-crossing trees in `32^3` chunks. "Per-voxel" evaluates eight octaves of 3D noise for every voxel, which is a worst case. "Lattice" samples every fourth voxel and interpolates, which is the normal technique.

### 1. Wasm against native: good

Median milliseconds per chunk on one thread.

| | Per-voxel | Lattice |
|---|---:|---:|
| Native | 4.69 | 0.38 |
| Wasm with epoch deadlines | 6.25 (1.33x) | 0.52 (1.35x) |
| Wasm with fuel | 6.53 (1.39x) | 0.57 (1.48x) |
| Wasm with epochs and NaN canonicalization | 11.73 (2.50x) | 1.17 (3.05x) |

With 12 threads, lattice generation reached about 13,500 chunks per second. All 10,625 chunks within a radius of 12, 8 up and down, would take under a second to generate. Native noise functions for mods are not needed.

**Decision revised:** NaN canonicalization is off in play. A contract test covers it instead (spec 9.3).

### 2. Boundary cost: good

| Operation | Median |
|---|---:|
| Return a 64 KiB chunk buffer from a mod | 6.5 us |
| Pass a 64 KiB chunk buffer to a mod | 1.1 us |
| One event per call | 56 ns |
| 1,000 events per call, with commands back | 40 ns per event |
| Mod reads one voxel from the engine | 31 ns |
| Create a fresh instance | 28 us |

Single calls are cheaper than expected. Batching still matters for chunk-sized data, but an occasional single read from a handler is fine. These calls did almost no work, so real handlers will cost more.

### 3. Limits: good

An endless loop was stopped at its deadline, and unlimited allocation at the memory limit. Wasmtime refuses to reuse the trapped instance, and a fresh one works. Overhead was 2 to 3% for epochs and 7 to 13% for fuel. Fuel use for the same chunk was identical in every run.

**To settle in chunk 9:** the gap between the two is smaller than expected. A time deadline can stop a healthy mod on an overloaded machine, while fuel cannot. Deadlines must be generous, or server handlers should use fuel.

### 4. Determinism: good on Windows, Linux not tested

704 chunks, including 64 at the world limit, matched native output exactly in every mode: reused instances in shuffled order on 12 threads, a fresh instance per chunk, fuel, NaN canonicalization on, a SIMD build, and code generated for a generic x86-64 CPU.

Picking ore by the iteration order of Rust's standard `HashMap` gave a different result in 199 of 200 chunks when the instance had done other work first. The fixed-order map gave none. The SDK's replacement map is therefore required.

**Open:** there is no Linux on the development machine. The comparison runs in CI from chunk 10, where the contract test is built.

### 5. SQLite: good

16,384 generated chunks with 200 scattered edits each, using full sync.

| Operation | Result |
|---|---:|
| Average size of a chunk, compressed with zstd level 1 | 1.4 KB |
| Compress / decompress one chunk | 22 / 11 us |
| Write all 16,384 chunks in one transaction | 0.19 s |
| Autosave of 256 chunks and 2,000 objects | 7 ms median, 33 ms worst |
| Read one random chunk while saving nonstop | 11 us median, 62 us at the 99th percentile |

For scale, the old engine's checkpoint of the same number of chunk records took about 48 seconds, on different hardware and data.

A process moving items between a chest and a player was killed 40 times across 6,639 saves. Every reopened database was intact, with no item lost or duplicated. This covers crashes, not power loss.
