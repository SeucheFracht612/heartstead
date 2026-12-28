# Chunk 4 plan: server core

**Goal:** a server that owns the world, and a windowless client whose copy of it is exact after every update.  
**Design:** [designs/04_server_core.md](../designs/04_server_core.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- `hs_net` depends on `hs_core` only. `hs_server` and `hs_client` depend on `hs_core`, `hs_world`, and `hs_net`, and on each other only in tests.
- Nothing in these crates knows what a command means.
- Every queue, message, and transaction has a limit, and a test that reaches it.
- Tests never wait for real time, except the one for the server's own thread.
- The order inside a hash map never influences what is sent.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. A transaction refines a voxel, changes it back, and then fails: revisions, bricks, and parents are exactly as before (task 1).
2. A message claims to be far larger than it is, or repeats a palette entry (task 2).
3. One tick frees a refined voxel and creates another in a chunk that is at its limit. The client applies them in the other order (task 5).
4. A chunk leaves a client's view and comes back, or is unloaded and loaded again, before the client could be told (task 4).
5. A client sends commands but never reads the answers (task 4).

## Task 1: transactions in the grid

**Files:** `engine/hs_world/src/{grid,chunk,bricks}.rs`

```rust
Grid::edit(&mut self) -> Edit
Edit::{set, set_micro, set_brick, set_fluid}    // as before
Edit::grid(&self) -> &Grid                      // sees the edits so far
Edit::len(&self) -> usize                       // changes made so far
Edit::commit(self) -> Vec<ChunkChange>          // dropping it instead takes everything back
ChunkChange::voxels: Vec<LocalPos>              // every changed voxel, possibly repeated
```

- Changing something returns the old content, which goes into a log. Undoing walks the log backwards.
- A failed transaction also restores the revisions. The numbers it used are never used again.

**Proof:** random transactions against plain arrays. After every failed one, all chunks and revisions equal the copies taken before.

## Task 2: chunks as bytes

**Files:** `engine/hs_world/src/{encode,packed,chunk}.rs`, `engine/hs_core/src/{pos,id,time}.rs`

```rust
Codec::new() -> Codec                                    // keeps the compressor's working memory
Codec::{write_chunk(&Chunk) -> Vec<u8>, read_chunk(&[u8]) -> Result<Chunk, BadData>}
Codec::{write_patch(&Chunk, &[LocalPos]) -> Vec<u8>, read_patch(&[u8]) -> Result<Patch, BadData>}
Edit::apply(at: InSpace<ChunkPos>, &Patch) -> Result<(), EditError>
hs_core::id::PlayerId(u128)
```

- A patch holds the complete current content of some voxels in one chunk.
- Identical bricks are written once and share memory again after reading.
- Reading checks everything that the storage relies on: known widths, indices inside the palette, no repeated palette entries, no refined voxel of a single material, rising positions, nothing left over.
- Positions, names, and IDs can be sent as well. A position outside the world fails while reading.

**Proof:** round trips of random chunks, and thousands of altered and cut-off inputs.

## Task 3: messages and connections

**Files:** `engine/hs_net/src/{lib,message,connection,memory}.rs`

```rust
ToServer::{Hello { version, player }, Look(View), Command { number, kind, content }}
ToClient::{Welcome { time, commands }, Update(Update), Goodbye(String)}
Update { time, left, changed, entered, answers }
Answer { number, result: Result<(), Refusal> }
Refusal::{Unknown, Forbidden, Failed(String)}
View { center: InSpace<ChunkPos>, radius: u8, height: u8 }

trait Connection: Send { has_room, send(Kind, Vec<u8>), receive, close }
Kind::{Reliable, Quick}
memory::pair(&Clock, Link) -> (MemoryConnection, MemoryConnection)
Link { delay, jitter, loss, capacity, seed }
Clock::{real, manual, now, advance}
```

- A reliable message is cut into packets of 1,200 bytes. Each lost packet costs one more round trip, and nothing overtakes it.
- A connection has room while less than its capacity is on the way. One message may exceed the rest.

**Proof:** reliable messages arrive complete and in order under heavy loss. Quick ones get lost and overtake each other. The same seed gives the same result.

## Task 4: server

**Files:** `engine/hs_server/src/{lib,transaction,session,pace,thread}.rs`

```rust
Server::new(World, Settings)
Server::{register(Name, handler), connect(Box<dyn Connection>), tick, world, transact, insert_chunk, remove_chunk}
handler: FnMut(&mut Transaction, &Caller, &[u8]) -> Result<(), String>
Settings { max_edits, messages_per_tick, max_view, chunk_time, chunk_bytes, allowed }
Pace::next(now) -> Due::{Now, In(Duration)}
ServerThread::{start(Server), connect, stop}
```

- Each session knows which chunks its client has, and which voxels in them are out of date.
- A client whose connection is full is neither sent anything nor read from.
- An update beyond 8 MiB does not grow further. The remaining changed chunks leave the client's view and come back as newly visible ones.

**Proof:** tests that speak the messages directly, for refusals, limits, order, views, and slow clients. The pace is tested with made-up times.

## Task 5: client and both together

**Files:** `engine/hs_client/src/lib.rs`, `engine/hs_client/tests/together.rs`

```rust
Client::connect(Box<dyn Connection>, PlayerId)
Client::{look(View), command(&Name, Vec<u8>) -> Result<u64, _>, poll() -> Result<Option<Applied>, Disconnected>, grid, time}
Applied { time, changes, entered, left, answers }
```

**Proof:** the second item under "Done when" in the design, with every chunk compared after every update.

## Task 6: benchmark and review

**Files:** `engine/hs_client/benches/server.rs`, `docs/project_status.md`

Benchmark, deliberate bugs, and long random runs, as in chunk 3.
