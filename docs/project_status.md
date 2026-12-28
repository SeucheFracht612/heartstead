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

The engine code so far:

- `hs_core`: positions, IDs, time, randomness, the job pool, and budgets
- `hs_world`: chunks, microvoxels, fluid storage, batched edits, raycasts, and chunks as bytes
- `hs_net`: messages, and connections inside one program that can imitate a bad network
- `hs_server`: the world, commands, and updates to clients
- `hs_client`: a copy of the world that follows the server
- `hs_render`: what to draw, as plain data, and the checks that every frame has to pass
- `hs_render_vk`: draws it with Vulkan, into a window or an image
- `hs_render_headless`: draws nothing, for tests of the client
- `apps/client`: a window with a test scene, a flying camera, and the debug overlay

Start the client with `cargo run --release -p client`. The overlay lists the controls, and `-- --help` the options. It is not connected to a server yet.

Run `cargo xtask check` before pushing. GitHub runs the same command on Windows and Linux. The tests of the renderer need the Vulkan SDK. Without it, they are skipped and say so.

After changes to the renderer or the window, also run `pwsh tools/window_test.ps1`. It needs a screen, so GitHub cannot run it.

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

- Opening a window on Linux is untested. CI only draws into images there.
- These speeds say little about the GTX 1060 in the spec, which is several times slower. That comparison belongs to chunk 25.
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
- Applying 256 KiB of new chunks takes the client about 11 ms, too long for a single frame. Chunk 6 should spread it out or move it to a background thread.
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
