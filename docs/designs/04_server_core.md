# Chunk 4: server core

**Date:** 2026-12-28
**Status:** Approved
**Spec:** sections 8.1, 10.1, 10.2, and 11.4 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

A server that owns the world, and a client that holds a copy of it. The client asks for changes, the server decides, and the copy follows. The two talk only through messages, also when they run in the same program.

Nothing visible yet: the client in this chunk has no window.

**Not included:** loading or generating chunks around players (chunk 6), movement, prediction, and reach checks (7), mods as command handlers (9), saving (11), and real network connections, logins, and timeouts (22).

## Approaches

Measured with a throwaway program on the development machine.

### Undoing a failed transaction

| | 1 edit | 1,000 edits | 10 edits in a chunk with 4,096 refined voxels |
|---|---:|---:|---:|
| No protection | 0.08 us | 43 us | 0.7 us |
| Collect the writes, apply them at the end | 0.17 us | 101 us | 1.2 us |
| Copy each chunk before its first change | 0.42 us | 43 us | 12.6 us |
| **Change the world directly, and log the old values** | 0.11 us | 82 us | 1.2 us |

I'd go with the log. Most transactions will be small, where it is the fastest. It also knows exactly which voxels changed, which is what clients need to be told.

It changes one rule for mods. The spec says that a handler sees its own writes when it reads a single cell, but not in a raycast or area query. With the log, it sees them in every voxel query. Only derived data, such as light, still shows the state from before the handler.

### Keeping the copy up to date

- **Send every change as it happens.** Simple, but a client on a slow connection builds up an endless backlog.
- **Send the current state of whatever changed.** The server remembers per client which voxels are out of date, and sends their latest content when the connection has room. A slow client skips the steps in between, and nothing piles up.

I'd go with the current state.

### Sending chunks

| | Plain | Compressed | Write / read |
|---|---:|---:|---:|
| Test terrain, average | 10.8 KiB | 0.5 KiB | 10 / 20 us |
| Carved tunnel with a rough surface | 498 KiB | 15 KiB | 0.3 / 1.5 ms |
| 4,096 different refined voxels | 2,084 KiB | 25 KiB | 0.9 / 7 ms |

I'd compress from the start, with `zstd` at its fastest normal level. A full view of 10,625 chunks shrinks from 112 to about 5 MiB, and chunk 11 can use the same format for saves. The 7 ms are an extreme case. If it shows up as a stutter in chunk 6, reading moves to a background thread.

## What gets built

Three new crates: `hs_net` (messages and connections), `hs_server`, and `hs_client`.

### Transactions
- A transaction either commits or leaves no trace: same content, same revisions, no report, and nothing sent. Forgetting to commit counts as failing.
- At most 65,536 edits each by default. One more makes it fail. The largest one takes about 5 ms of a 33 ms tick, or 9 ms if it fails at the very end.
- Every later store (objects, items, and so on) gets its own log and joins the same transaction.

### Commands
- A command has a number, a name such as `sandbox:place_voxel`, and up to 64 KiB of content that only its handler understands. The engine itself has no command for changing the world. Handlers are registered from outside: by tests now, by mods from chunk 9.
- For each command, the server checks the permission and then runs the handler in one transaction. Permission is a single yes-or-no hook for now, given the player's ID and the command.
- The client gets an answer for every command, in the same update as its effects.
- A tick runs at most 64 commands per player, and players take turns going first. The rest waits, and a client that keeps flooding is slowed down by its own full connection.

### Tick
1. Read messages and run commands.
2. Advance `world_time`. Physics, events, and mods join here later.
3. Send updates.

One tick is a plain function call, so tests run thousands without waiting. In the game, the server has its own thread at 30 ticks per second, and a slow frame cannot hold it up. If the server falls behind, it catches up by at most 5 ticks. Beyond that, the world runs slower than real time instead of freezing in a spiral.

### Updates to the client
- The client says where it is and how far it wants to see, up to a limit set by the server. It receives the loaded chunks in that range, nearest first, and is told when one leaves it.
- **The guarantee:** after the update for a tick, every chunk the client has is identical to the server's at the end of that tick. A transaction never shows up half finished, even across chunks.
- Above 512 changed voxels, a chunk is sent whole, because from about there on that is smaller. A changed refined voxel is always sent whole.
- Newly visible chunks are limited to 2 ms of work and 256 KiB per tick and client, but always at least one chunk. Changes to chunks the client already has go first and have no such limit, up to 8 MiB for one update. Beyond that, a changed chunk is treated as newly visible.
- The copy uses the same grid as the server, so chunk 6 gets the same change reports for meshing.

### Connection
- Two kinds of messages, as in QUIC: **reliable**, which arrive in order, and **quick**, which may be lost or overtake each other. World updates and commands are reliable. Quick ones are for movement in chunk 7.
- A connection has a fixed capacity and says when it is full.
- The in-memory version can simulate delay, jitter, and loss. A lost reliable message arrives late and holds up the ones behind it, as in QUIC. So loss can delay the world state but never damage it.
- Simulated connections use a clock that the test controls, and a seed, so a failure can be replayed exactly.
- Everything received is checked, on both sides. Broken data closes the connection with a reason and cannot crash the program or make it reserve more memory than the limits allow.

**Dependencies:** `serde` and `postcard` 1 for messages, with a small, documented format, and `zstd`. The last one is C code, so building needs a C compiler. SQLite will require that in chunk 11 anyway.

## Changes to the engine spec

- A handler sees its own writes in every voxel query, and derived data from before it ran. Writes go straight into the stores, with a log to undo them (11.4, and section 4 of the overview).
- The guarantee for updates, and latest state instead of history (10.2).
- An overloaded server slows the world down, with at most 5 ticks of catching up (8.1).

## Done when

- Random transactions, many of them failing on purpose, match a simple model. After each failure, content and revisions are exactly as before, and nothing is reported.
- Two windowless clients send thousands of random commands while moving around, with 100 to 300 ms of delay and up to 20% loss. After every single update, each chunk they have is identical to the server's at that tick.
- A client that stops reading does not make the server's memory grow. When it reads again, it catches up.
- Commands without permission, unknown commands, and commands over a limit are refused and change nothing.
- Random, cut-off, and altered messages never cause a crash or an oversized allocation.
- A server that is made too slow on purpose lets the world run slower and never catches up by more than 5 ticks.
- A benchmark covers small and large transactions, a full view of 10,625 chunks, and a busy tick with 8 clients. Results go into Project Status.
- `cargo xtask check` passes on Windows and Linux.
