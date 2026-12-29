# Chunk 7 plan: movement and editing

**Goal:** walk, sprint, crouch, jump, mantle, dig, and carve in first person, and notice nothing of 100 ms of delay in each direction.  
**Design:** [designs/07_movement_and_editing.md](../designs/07_movement_and_editing.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- New crate `hs_sim`, which depends on `hs_core` and `hs_world`. `hs_net`, `hs_server`, and `hs_client` depend on it. It knows nothing about drawing, input devices, or connections.
- Client and server run the same `Mover::step`. It uses only `+ - * /`, square roots, and comparisons, so its results are identical on every machine.
- The confirmed copy stays what chunk 4 guarantees: identical to the server at that tick. Guesses never get into it.
- The engine has no values for movement. The sandbox has some, in one place.
- An unknown chunk is solid. Every queue, and the work per frame and tick, has a limit.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. A player at the edge of the world, or enclosed in something that was not there before (tasks 1 and 2).
2. Two edges at once: mantling below a ceiling, into a gap that is only high enough for crouching, or while the edge is dug away (task 2).
3. A client that sends too many steps, none, the same ones again, impossible numbers, or commands for steps that never come (task 3).
4. A message with a command gets lost while its player walks on through the hole (task 4).
5. A guess touches a chunk that leaves, arrives, or changes in the same update, or the command is refused (task 4).
6. The window stands still for a while, and then hundreds of steps are due at once (task 5).

## Task 1: sweeping a box

**Files:** `engine/hs_world/src/sweep.rs`

```rust
Aabb { min: DVec3, max: DVec3 }
// Moves the side of the box that faces `face` up to `end`. Returns where it has to stop, if anything is in the way.
Grid::sweep(&self, SpaceId, &Aabb, Face, end: f64, stops: impl Fn(MaterialId) -> bool) -> Option<f64>
Grid::is_free(&self, SpaceId, &Aabb, stops: impl Fn(MaterialId) -> bool) -> bool
```

- Cells that the box already overlaps stop it at once in every direction in which its front side is inside them.
- Unknown chunks and everything outside the world stop it at their border.

**Proof:** random cells, boxes, and directions, compared with a program that looks at every single microvoxel. The same at the edges of the world.

## Task 2: moving

**Files:** `engine/hs_sim/{Cargo.toml, src/lib.rs, src/movement.rs, src/mantle.rs, tests/movement.rs}`

```rust
STEPS_PER_TICK: u32 = 2, STEP: f64 = 1.0 / 60.0
Input { toward: [i8; 2], jump: bool, crouch: bool, sprint: bool }     // toward: x and z, 127 is full speed
Abilities { width, height, crouched_height, eyes, speed, sprint_speed, crouch_speed, ground_acceleration,
            air_acceleration, gravity, jump_speed, max_fall, step, mantle, mantle_speed, reach, flying: Option<Flight> }
Flight { speed, sprint_speed }
Body { at: DVec3, velocity: DVec3, on_ground: bool, crouched: bool, .. }      // at: middle of the underside
Mover::{new(SpaceId, Body, Abilities) -> Result<_, BadMover>, set_abilities(Abilities), place(InSpace<DVec3>),
        step(&mut self, &Grid, Input), bounds() -> Aabb, eyes() -> DVec3, reaches(&self, &Target) -> bool}
Target { at: InSpace<VoxelPos>, micro: Option<MicroPos> }
```

- One step: stand up or crouch, start or continue mantling, change the speed, move up or down, sideways, up a step if that gets further, then down to the ground if the player was on it and did not jump.
- A step has to be at least 1/4 m deep. Otherwise, players could walk up every wall that is a bit rough.
- Mantling starts with a new press of jump in the air, with a wall within 1/4 m in the direction of walking. It takes the lowest edge above the feet with room to stand, then climbs and moves onto it. If something gets in the way, it ends there.
- Sizes are multiples of 1/1024 m and at most 4 m, speeds at most 100 m/s, flying at most 100,000 m/s.

**Proof:** a second, simpler program never finds a player inside anything, in random terrain and at the edge of the world. Jumps clear 1 block and not 2, mantling 2 and not 3, for every moment of the second press. Rough ground is walked without leaving it. Two copies that get the same input stay equal to the last bit.

## Task 3: players on the server

**Files:** `engine/hs_net/src/message.rs`, `engine/hs_server/src/{walk,players,session,server,transaction,copy}.rs`, `tests/{messages,loading,walking}.rs`

```rust
ToServer::Look { radius: u8, height: u8 }
ToServer::Steps { first: u64, command: u64, steps: Vec<Step { input: Input, commands: u32 }> }
// Quick. `command` is the last one before the first step, and `commands` are new ones just before each step.
ToServer::Command { number, after: u64, kind, target: Option<Target>, content }              // after: the last step before it
Update { .., you: You { step: u64, space, body, abilities: Option<Abilities> } }             // abilities only if they changed
Refusal::OutOfReach
Server::new(World, Settings, spawn: impl FnMut(PlayerId) -> Mover + Send)
Caller { player: PlayerId, target: Option<Target> }
World { .., players: Players }
Transaction::{players(), set_abilities(PlayerId, Abilities), move_player(PlayerId, InSpace<DVec3>)}
Players::{get(PlayerId), iter(), are_in(SpaceId, &Aabb) -> bool}
```

- At most 120 steps ahead of the server. More is a broken client.
- Each tick gives a player 2.02 steps, saved up to 30. If they are 30 steps behind, the server goes on without them: with the next step if it only waits for a command, otherwise without input. Such extra steps use up a number, and the client continues after them. They are 2 steps behind per tick while nothing has arrived, and otherwise 1.9, so that small gaps never add up.
- The numbers of commands are consecutive. Anything else is a broken client.
- 64 commands wait at most. If more come, the first one no longer waits for its step.
- A second connection for a player who is already there is refused.

**Proof:** commands and steps that arrive in any order run in the order in which they were made. A client twice as fast gains no more than 30 steps and 1%, a silent one falls, and clocks that differ by 0.05% never add up. Everything a client can send that makes no sense ends its connection, and never the server. Taking back a transaction also takes back changes to players.

## Task 4: prediction

**Files:** `engine/hs_client/src/{lib,predict}.rs`, `tests/{together,walking}.rs`

```rust
Client::step(&mut self, Input) -> bool                 // false while 120 steps are unconfirmed
Client::player(&self) -> Option<&Mover>
Client::command(&mut self, &Name, Option<Target>, content: Vec<u8>, guess: &[Change]) -> Result<Sent, CommandError>
Sent { number: u64, changes: Vec<ChunkChange> }
Change::{Voxel(InSpace<VoxelPos>, MaterialId), Micro(InSpace<VoxelPos>, MicroPos, MaterialId)}
Client::{grid(), confirmed(), unconfirmed() -> usize}  // grid: what is confirmed, plus the guesses
Client::look(radius: u8, height: u8)
Applied { .., corrected: Option<InSpace<DVec3>> }      // where the player was thought to be, if that was wrong
Surfaces::note_changes(&[ChunkChange])
```

- After every update: take back all guesses, apply the update, then repeat the unconfirmed steps and guesses in their order. Only voxels that look different in the end are reported as changed.
- The client has two grids, one with what is confirmed and one with what is shown. Chunks share their contents, so the second one costs little.
- At most 4,096 changes in all open guesses. A command beyond that goes out without a guess.

**Proof:** several clients with 100 to 120 ms of delay and 3% loss walk, sprint, crouch, jump, mantle, dig, carve, and place at random. Alone, not one is ever corrected, not even in the last bit. Together, with refusals and with chunks coming and going, everyone ends up identical to the server. A guess that turns out right reports no change.

## Task 5: the client program

**Files:** `engine/hs_client/src/smooth.rs`, `apps/client/src/{game,client,camera,tools,sandbox,terrain,keys,overlay,scene,options,main}.rs`, `tests/headless.rs`, `tools/window_test.ps1`

```rust
Smooth::{new(&Mover), stepped(&Mover), corrected(&Mover), advance(seconds: f64), eyes(share: f64) -> InSpace<DVec3>}
```

- At most 30 steps per frame. What is due beyond that is dropped.
- Commands of the sandbox: `sandbox:dig`, `sandbox:place`, `sandbox:fly`, and `sandbox:go`. The free camera and the blast of chunk 6 go away.
- A click captures the mouse, and Escape or losing the focus releases it.

**Proof:** a player walks through the real test terrain, digs a tunnel, builds a pillar, and stands where they should, without a window. The picture never jumps while walking over steps. I look at pictures of the cross, the outline, and both kinds of holes.

## Task 6: results

- Planted bugs in every new file, each caught by a test or closed with a new one.
- `cargo bench`: one step, 8 players on the server, repeating 120 steps, and the time from a click to the hole in the picture.
- The window test walks and digs, too.
- Results and limits go into Project Status.
