# Chunk 7: movement and editing

**Date:** 2026-12-29
**Status:** Approved, with sprinting, crouching, and mantling added
**Spec:** sections 2.3, 7.1, 7.3, 10.1, 10.2, and 14 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

You walk, sprint, crouch, jump, and pull yourself up through the world in first person, and dig and place, with whole voxels and with microvoxels. The server decides about everything, but you never wait for it: with 100 ms of delay in each direction, it feels the same as without.

**Not included:** mods that define tools (chunk 9), saving where a player was (11), seeing other players and creatures (12), items (13), swimming (24), and climbing, which needs materials or objects that can be climbed. How long digging takes, and what it yields, is up to the game.

## Approaches

Measured with a throwaway program on the development machine.

### The shape of a player

- **A capsule** slides over edges by itself, but its height above an edge depends on how far it hangs over. That is hard to predict for someone who builds with cubes.
- **An upright box** fits a world of cubes exactly. It needs a rule for steps.

I'd take the box. Each step moves it along one axis at a time, up to the first solid cell. If something low is in the way, it tries again from a bit higher up. One step takes about 2 us on normal and on rough ground, and about 55 us at 90 m/s through nothing but microvoxels.

Usually, such code keeps a small distance from every surface, because of rounding. That is not needed here: if all sizes are multiples of 1/1024 m, and touching a surface means taking over its exact position, rounding cannot push the box inside. In 630,000 random steps through whole voxels and microvoxels, also at the edge of the world, it was never inside anything. With 0.3 m and 1.8 m, it was in 0.7 to 2.6% of them.

### Rough ground

Three seconds straight ahead, from 300 places on the rough test terrain:

| Climbs up to | Follows the ground down | Distance | In the air |
|---|---|---:|---:|
| Nothing | no | 62% | 16% |
| 9/16 m | no | 99% | 18% |
| **9/16 m** | **yes** | 99.5% | 0% |

In the air you cannot jump, so without the last rule, jumps would often come late. Even 1/16 m of climbing is enough for this terrain. 9/16 m also covers stairs made of half voxels.

### Prediction

The client moves the player at once, and sends every step to the server, which repeats it. The server's answer is old when it arrives, so the client starts from there and repeats all steps that the server has not confirmed yet. If both did the same, nothing is visible. If not, the player is corrected.

Digging makes this harder. If the client waits for the server before it shows a hole, you run into a wall that is no longer there on the server. So the client has to guess the result of its own edits. Six players, one minute each, with 100 to 120 ms of delay in each direction and 3% loss. Each cell shows corrections per minute, and the largest one:

| | Digging a tunnel | Digging downwards | Jumping and building upwards |
|---|---:|---:|---:|
| Edits are not guessed | 58, 2.5 m | 82, 1.1 m | 55, 1.0 m |
| Guessed, but their order is ignored | 42, 1.3 m | 454, 6.6 m | 15, 1.0 m |
| The server runs each edit after the right step, or late if it arrives late | 30, 1.3 m | 24, 0.3 m | 2, 1.0 m |
| **The server waits before each step for the edits that came before it** | 0 | 0 | 0 |

I'd go with the last one. It is hardly more work than the others, and it also means that the server knows exactly where a player stood when they dug. So reach can be checked without any tolerance. The price: when an edit gets lost on the way, the server falls behind by up to 0.3 s until it arrives again. The player does not notice, but others will see them stop for a moment.

### How steps travel

| | Corrections per minute | The server is behind by |
|---|---:|---:|
| Reliable messages | 0 | up to 350 ms |
| Quick ones, only the newest step | 3.5 | up to 133 ms |
| **Quick ones, with all steps that are not confirmed yet** | 0 | up to 133 ms |

### Clocks

Nobody may move faster by sending more steps, so the server allows 60 per second. But no two clocks run equally fast: with one that is 0.05% too fast, the server was 0.6 s behind after 20 minutes. If it allows 1% more, it stays at 133 ms. Cheating gains no more than that 1%.

## What gets built

One new crate, `hs_sim`, with the movement that client and server share. Sweeping a box through voxels goes into `hs_world`, next to raycasts.

### Moving
- 60 steps per second. The same code runs on both sides, and uses only arithmetic that gives the same result on every machine. So client and server agree to the last bit, and any difference between them has a reason.
- Sprinting is faster, crouching slower. A crouching player is lower and fits through lower gaps. They stand up again once there is room above them.
- Edges stop whoever crouches. An edge is where the ground gets lower by more than a step within 1/4 m, so steep slopes count, too. Letting go of the direction and quickly pressing it again leads over it, and jumping does as well.
- Mantling: jump against a wall and press jump again in the air. The player then climbs up to an edge that is at most 1 11/16 m above their feet, and onto it. Together with the jump, that is enough for walls of 2 blocks at any time during the jump, and never for 3. There has to be room for the player on top, at least crouched, and half their width to stand on. What a jump from the ground below would reach is never climbed, so that hopping up blocks stays hopping.
- None of this uses up stamina.
- The server sets sizes, eye height, all speeds, acceleration on the ground and in the air, gravity, step height, mantling height, and reach for each player, and can change them at any time. The engine has no values of its own. The sandbox gets some to test with, such as 0.625 x 1.75 m (1.25 m crouched), 5 m/s (8 sprinting, 2 crouched), and jumps of 1.25 m.
- A second way of moving flies through everything, for testing. It replaces the free camera.
- Chunks that are not loaded count as solid. A player in one stays where they are until it arrives.
- If a voxel appears inside a player, they can move out of it but not further in. Someone who is completely enclosed has to dig.
- Until materials have properties (8), everything except air is solid.

### Server
- Each connected player has a position. It starts where the sandbox says, and is forgotten when the player leaves. Chunk 12 moves players into the store for everything that moves.
- Every step says which commands came before it, and the server waits for those, at most half a second.
- At most 30 steps per player and tick, so that a player can catch up after a gap. If nothing arrives for half a second, the server goes on without input. Otherwise, a player could hang in the air by staying silent.
- The confirmed position travels with the world update of the same tick. So the client never sees a position that belongs to a different state of the world.
- The server decides which chunks a client gets from where the player is. Until now, the client could ask for any place.

### Commands with a place
- A command can name the voxel or microvoxel that it is about. The server refuses it if that is further from the player's eyes than their reach. Whether something is in between is not checked.
- Handlers learn where the player is, and can ask whether a player is in the way of a new voxel.

### Guesses
- Whoever sends a command can add the changes that they expect. The client shows them at once and walks on them, but keeps them apart from what the server has confirmed.
- With the answer, the guess goes away and the real result takes its place, in the same frame. If both are the same, no surface is made again. If the command was refused, the voxel is back, and the overlay says why.
- At most 4,096 changed cells in all open guesses together. A command beyond that still works, but shows up only with the answer.
- The client can be 120 steps ahead of the server. After that, the player stops until the server answers.

### The picture
- Corrections happen at once in the calculation. The picture follows within about a tenth of a second, and jumps only if the distance is large. Climbing a step is smoothed the same way.
- Between two steps, the picture shows a position in between, so that it is smooth at 144 Hz. This delays walking by at most 17 ms. Looking around is never delayed.

### The client program
- WASD walks, Space jumps and mantles, Ctrl sprints, and Shift crouches. A click captures the mouse, and Escape releases it. F switches to flying and back. The keys 1 to 8 still jump to the test sites.
- The left button digs and the right one places, repeated while held. The middle one picks the material that you look at.
- The wheel changes the size: cubes of 1, 2, 4, or 8 microvoxels, a whole voxel, or a rough hole of 3 m. The latter replaces the blast from chunk 6. While flying, the wheel changes the speed, as before.
- A cross in the middle, and an outline around what would be changed. For a rough hole, three circles show its size.
- `--delay` and `--loss` make the connection worse, to try it out. The overlay shows how far the server is behind, and how often and how much it corrected the player.

**Dependencies:** none.

## Changes to the engine spec

- All sizes of moving shapes are multiples of 1/1024 m, and movement includes sprinting, crouching, and mantling, without stamina (7.1).
- A player's steps and commands run on the server in the order in which the player made them (10.2).
- A client may show the expected result of its own commands until the answer arrives. It keeps them apart from the confirmed copy, which stays identical to the server (10.2).
- Steps travel in quick messages, but the confirmed position of one's own player belongs to the world update (10.1). So far, the spec has all movement in quick messages.
- The server decides from the player's position which chunks a client gets (10.2).

## Done when

- In random terrain with microvoxels, a player is never inside anything solid, checked by a second, much simpler program, also at the edge of the world.
- With 100 to 120 ms of delay in each direction and 3% loss, a player who walks, sprints, crouches, jumps, mantles, digs, carves, and places at random is never corrected, not even in the last bit. When somebody else changes the ground, or a command is refused, client and server agree again as soon as the answers are there.
- A player gets up a wall of 2 blocks by jumping and pressing jump again, whenever they press it during the jump, and never up one of 3.
- A client that sends twice as many steps gets ahead by no more than the catch-up of half a second and 1%. One that sends nothing falls to the ground.
- A command out of reach changes nothing. A guess that was wrong leaves nothing behind.
- With a guess, a hole is visible within the few frames that its surface takes, whatever the delay is.
- A benchmark covers the cost of a step, of 8 players on the server, and of repeating 120 steps on the client. Results go into Project Status.
- The window test also walks and digs, and frames stay below 16.7 ms on this machine.
- You have tried it with and without 100 ms of delay, and it feels right. That is the one thing I cannot check.
- `cargo xtask check` passes on Windows and Linux.
