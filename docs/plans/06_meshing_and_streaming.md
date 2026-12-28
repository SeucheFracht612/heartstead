# Chunk 6 plan: meshing and streaming

**Goal:** fly through the real voxel world from the server, without holes, flicker, or stutter.  
**Design:** [designs/06_meshing_and_streaming.md](../designs/06_meshing_and_streaming.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- `hs_render` also depends on `hs_world` now, and `hs_client` on `hs_render`. The server still contains no client code.
- Both backends refuse exactly the same things. So even the decision where a mesh goes in graphics memory is made in `hs_render`.
- The guarantee from chunk 4 stays: after each applied update, every chunk that a client has is identical to the server's at that tick.
- Nothing waits for a background job. Every queue, and the work per frame and tick, has a limit.
- An unknown chunk is never treated as air.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. A chunk with so much detail that its mesh would take hundreds of MiB (task 1).
2. A mesh is removed and its memory reused while the graphics card still draws with it (task 3).
3. A generator panics, returns too many refined voxels, or gets asked for places that do not exist (task 4).
4. Someone flies away and comes back while chunks are still being loaded or unpacked (tasks 4 and 5).
5. Chunks change on every single tick, also while they load for the first time (task 5).

## Task 1: from chunks to meshes

**Files:** `engine/hs_render/src/mesh.rs`, `engine/hs_render/tests/mesh.rs`

```rust
Quad                                    // 8 bytes: position, size, material
Mesh::{side(Face) -> &[Quad], quads(), detail() -> Detail}
Detail::{FULL, coarser() -> Option<Detail>, cells() -> usize}      // 16, 8, 4, 2, or 1 per voxel edge
Around::of(&Grid, InSpace<ChunkPos>) -> Option<Around>             // None while a neighbour is unknown
Around::is_hidden() -> bool                                        // nothing to draw, found out without work
Mesher::{new(), mesh(&Around, Detail) -> Mesh}
```

- Only a `Mesher` can make a `Mesh`, so a backend can trust every number in it.
- Above 1,048,576 quads, it starts again with less detail.
- A coarse cell takes the material of its uppermost solid cell. At the border to another chunk, a coarse face is left out only if the real cells next to it cover all of it.

**Proof:** random chunks, refined voxels, neighbours, and details, compared cell by cell with a much simpler program. Every open face exists exactly once with the right material, and no face exists that could be seen from inside something solid.

## Task 2: meshes in frames

**Files:** `engine/hs_render/src/{lib,frame,check,room}.rs`, `engine/hs_render_headless/src/lib.rs`

```rust
Frame { .., meshes: Vec<MeshAt { mesh: MeshId, chunk: ChunkPos }> }
MeshChanges { add: Vec<(MeshId, Arc<Mesh>)>, remove: Vec<MeshId> }
Renderer::{change_meshes(&MeshChanges), set_materials(&[Color])}
Room::{new(blocks, size), take(count) -> Option<Place>, give_back(Place)}
Prepared::draws() -> &[MeshDraw { origin: [i32; 3], face, block, quads: Range<u32> }]
```

- 8 blocks of 64 MiB. When a mesh does not fit, the change is refused with `Refused::NoRoom` and nothing happens.
- Chunks outside the view and sides that face away are left out, the rest is sorted by block and then from near to far.

**Proof:** a random model of `Room` finds no overlaps and no lost space. Nothing that a slow but simple test of every quad finds visible is ever left out.

## Task 3: drawing them

**Files:** `engine/hs_render_vk/src/{painter,pipeline,shader,meshes}.rs`, `src/shaders/meshes.wgsl`, `tests/{offscreen,meshes}.rs`

- New meshes are copied at the start of the next frame, or on their own if there are more than 8 MiB of them.
- One indirect command per block. An index list for 16,384 quads is shared by all, so larger sides take several draws.

**Proof:** no background pixel from hundreds of places inside a closed cave, with equal and with mixed detail. Identical pixels at the origin and at all corners of the world. Known materials arrive in exactly their colours. Memory is reused under load without wrong pixels or validation messages.

## Task 4: loading on the server

**Files:** `engine/hs_server/src/{loader,server,copy}.rs`, `tests/loading.rs`

```rust
Server::load_with(&mut self, &JobPool, impl Fn(InSpace<ChunkPos>) -> Option<Chunk> + Send + Sync + 'static)
Settings { .., keep_chunks: u8 = 2, load_time: Duration = 2 ms }
```

- Players take turns, each with the nearest missing chunk first. Jobs for chunks that nobody needs any more are cancelled.
- Changed chunks are packed when they are unloaded, and unpacked by a job when someone returns.
- A generator that fails is reported once, and that chunk stays unknown.

**Proof:** random players move and change things for thousands of ticks. In the end, every chunk in view is loaded, no chunk out of range is, and each one equals the generated one plus all of its changes.

## Task 5: unpacking and rounds

**Files:** `engine/hs_client/src/{lib,unpack,surfaces}.rs`, `tests/{together,surfaces}.rs`

```rust
Client::unpack_with(&mut self, &JobPool)
Surfaces::{new(&JobPool), note(&Applied), update(&Grid, InSpace<VoxelPos>, &mut dyn Renderer), shown(), stats()}
```

- Updates are applied in order. One whose chunks are still packed holds up those behind it, and at most 8 are waiting.
- A change marks its own chunk, and a neighbour if it touches the shared border. Marked chunks that are on screen, or on their way, go into the next round. All of a round is made from the same moment and swaps in one frame.
- New chunks and new detail do not need a round, unless a neighbour is part of one.

**Proof:** the test from chunk 4, now with background unpacking. For the meshes, a closed world is edited at random, mostly at the corners and edges of chunks. In every single frame, each line through the world enters and leaves the surface equally often. When all is quiet, every mesh equals one made from scratch.

## Task 6: the client program

**Files:** `apps/client/src/{terrain,game,client,scene,overlay,keys,main}.rs`, `tests/headless.rs`, `tools/window_test.ps1`

- `Game` starts the pool, a server in its own thread, and the connection.
- Test terrain with hills, caves, and areas with microvoxels, repeated upwards, so that there is something to see at every edge of the world.
- E blasts a rough hole through the command `sandbox:blast`.

**Proof:** a fast flight leaves no chunk in range without a mesh and no growing memory. Holes are still there after flying away and back.

## Task 7: results

- Planted bugs in every new file, each caught by a test or closed with a new one.
- `cargo bench -p client`: making meshes, a full view, flying, and the time from an edit to the picture.
- Results and limits go into Project Status.
