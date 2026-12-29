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

The engine code so far:

- `hs_core`: positions, IDs, time, randomness, the job pool, and budgets
- `hs_world`: chunks, microvoxels, fluid storage, batched edits, raycasts, sweeping boxes, and chunks as bytes
- `hs_mod`: reads mods, sorts them, and works out what they define together, with a record of who set what
- `hs_sim`: how players move, the same for client and server
- `hs_net`: messages, and connections inside one program that can imitate a bad network
- `hs_server`: the world, players, commands, updates to clients, and loading chunks around players
- `hs_client`: a copy of the world that follows the server, the player's own steps and edits ahead of it, and which surfaces to redo
- `hs_render`: what to draw, as plain data, the checks that every frame has to pass, and turning chunks into surfaces
- `hs_render_vk`: draws it with Vulkan, into a window or an image
- `hs_render_headless`: draws nothing, for tests of the client
- `apps/client`: a window in which you walk, dig, and build in a small test world, with a server of its own and the debug overlay
- `mods/sandbox`: the materials of that test world

Start the client with `cargo run --release -p client`. The overlay lists the controls, and `-- --help` the options. `-- --delay 100` shows how it plays on a slow connection. It loads the mods in `mods` in the current folder, or in the folders given with `--mods`. Nothing is saved yet, so every start begins with the same terrain.

Run `cargo xtask check` before pushing. GitHub runs the same command on Windows and Linux. The tests of the renderer need the Vulkan SDK. Without it, they are skipped and say so.

After changes to the renderer or the window, also run `pwsh tools/window_test.ps1`. It needs a screen, so GitHub cannot run it.

## The reference laptop

Measured for the first time on 2026-12-29, after chunk 8: Core Ultra 7 258V, Arc 140V, 32 GB, Debian 13 with KDE on Wayland, kernel 7.3, Mesa 25.0, plugged in, with the "balanced" power profile. `pwsh tools/laptop.ps1` copies the working tree there and runs any command in it.

- **Tests:** all of them pass there, as do the dependency rules, formatting, and lints.
- **Window:** it opens on Wayland and draws 1920x1080 at the full 120 fps of the screen, or about 470 without vsync. The validation layers found nothing. This was only standing still: nobody has tried resizing, minimizing, or the controls there yet, and `tools/window_test.ps1` only works on Windows.

| Per picture at 1920x1080, of 16.7 ms | Processor, median (99%) | Graphics, median (99%) |
|---|---:|---:|
| Full view, looking around | 0.43 ms (0.75) | 2.50 ms (5.42) |
| Flying at 50 m/s | 0.30 ms (2.08) | 1.94 ms (2.60) |
| Flying at 200 m/s | 0.58 ms (4.23) | 1.75 ms (5.31) |
| While holes appear | 0.35 ms (2.25) | 2.01 ms (3.86) |
| Most boxes and lines allowed, and overlay | 0.58 ms (0.73) | 0.57 ms (0.61) |

| Other | Result |
|---|---:|
| Full view appears, first chunk / all | 0.25 / 5.5 s |
| Catching up after flying at 200 m/s | 2.0 s |
| Tick with 8 clients that walk and dig | 1.1 ms |
| The same, and all in a new chunk on every tick | 22 ms |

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
- Schemas for state are read and checked, but nothing stores such state yet (chunk 9).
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
- Changed chunks stay in memory without a limit until there are saves (chunk 11).
- The limit for refined voxels per chunk has to be saved with the world, or a changed chunk might not fit any more (chunk 11).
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
