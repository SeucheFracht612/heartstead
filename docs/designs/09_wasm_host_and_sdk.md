# Chunk 9: Wasm host and mod SDK

**Date:** 2026-12-29
**Status:** Approved
**Spec:** sections 4.1, 10.2, and 11 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

Mods get code. They react when the world changes, answer commands of players, and remember things. Whatever a mod does wrong, its call is taken back and the world goes on. You can edit a mod while the game runs and see the result a second later.

Mods can also say that two materials are the same, so that ten mods with copper don't lead to ten coppers.

**Not included:** world generation by mods (chunk 10), saving what they remember and state of voxels (11), items and objects (12, 13), acting at a certain time (14), and code on the client (17). What players can do and where they start stays in the client for now, and becomes data in chunk 10. Depending on a part of a mod is dropped, as we agreed.

## What I tried out

With throwaway code: a mod in Rust that lets gravel fall and blasts the rough hole of 3 m.

| | Result |
|---|---:|
| The hole: native / Wasm / Wasm that counts instructions | 2.6 / 2.9 / 3.0 ms |
| One call for one change, without doing anything | 0.18 us |
| The same in batches where each change can fail on its own | 0.10 us |
| Loading a small mod / a fresh instance of it | 13 ms / 13 us |
| From saving a file until the mod is built | 0.5 s |

Endless loops, crashes, and too much memory were all stopped, and a crash names the file and line. A mod can forbid `unsafe` for itself, although the code that connects it to the engine needs it.

## Approaches

### Stopping a mod that takes too long

- **By the clock.** That is what the spec says now. But when the computer is busy, it also stops mods that did nothing wrong, and nobody can reproduce it.
- **By counting instructions.** The same call always stops at the same place, on every computer. The spec decided against it because it cost 7 to 13% in world generation. For handlers, I can't measure a difference.

I'd count instructions. Calls to the engine count, too, by how much work they are. World generation decides for itself in chunk 10.

### Telling mods what has changed

- **In batches,** as the spec says. One mistake then takes back everything that the mod did about hundreds of changes, unless the engine keeps track of each one.
- **One call per change.** Each is its own transaction, so a mistake costs one reaction. After the hole, that is about 250 calls per handler, or 0.05 ms.

I'd make one call per change. Batches would only be worth it for whole chunks.

### Getting an edit into the running game

- **The game builds mods itself.** Then starting a mod from the internet could run anything on your computer before the sandbox even exists.
- **You build, and the game notices.** Safe, but one more command after every edit.
- **A tool next to the game.** `cargo xtask play` builds the mods, starts the game, and builds again whenever you save. The game only sees finished files.

I'd build the tool. It also replaces `cargo run -p client` for daily use, because the game now needs built mods. Without them, it stops and names the command.

### The same material in several mods

- **Groups,** like "any copper" in Minecraft. Recipes then work, but there are still ten kinds of ore in the ground.
- **Merging.** One line makes two materials one. It can stand in either mod or in a third one, so nobody has to wait for an author.

I'd merge. Groups may still make sense later for things that really differ, like "any wood".

## What it looks like

```text
mods/sandbox/
├── mod.toml
├── data/                   as before
├── code/                   a Rust crate, optional
│   ├── Cargo.toml
│   └── src/lib.rs
└── server.wasm             built from it, not in Git
```

```rust
use heartstead::prelude::*;

struct Sandbox {
    gravel: Material,
}

heartstead::register!(Sandbox);

impl Mod for Sandbox {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.on_change(Self::fall);
        start.on_command("blast", Self::blast);
        Ok(Self { gravel: start.material("sandbox:gravel")? })
    }
}

impl Sandbox {
    /// Gravel falls if there is nothing below it.
    fn fall(&self, world: &mut World, change: &Change) -> Result {
        for at in [change.at, change.at.up()] {
            if world.is(at, self.gravel) && world.is(at.down(), Material::AIR) {
                world.set(at, Material::AIR)?;
                world.set(at.down(), self.gravel)?;
            }
        }
        Ok(())
    }
}
```

```toml
# In any mod that lists both
[merge.material]
"copper_tools:copper" = "base:copper"
```

## What gets built

The part that loads and limits Wasm goes into `hs_mod`. `hs_server` connects it to its transactions. New are `wit/` with the interface and `sdk/` with the library for mods.

### What mods can do
- Find materials, and read their properties, also those of other mods.
- Read and change voxels, microvoxels, and whole bricks. See who is where.
- Remember values for the world and for each player, in the fields that they declared in their data (chunk 8). A wrong name or type is an error at the start, not later. Other mods can read them, but not change them. They last until the game ends, and stay on the server.
- Use repeatable randomness, positions, and hash maps from `hs_core`, and write to the log. There is no clock, no files, and no network.

### Calls
- Every call is a transaction. If it returns an error or crashes, everything it did is taken back.
- Changes are told in the tick in which they happened, and after the players had their turn. What a handler changes itself is told in the next tick. So one thing can lead to another without ever blocking a tick.
- A change says where it was and which material was there before.
- After a crash, the instance is thrown away, and the next call gets a fresh one.

### Limits

| | Limit |
|---|---|
| Per call | 500 million instructions, which is about 20 ms, and 65,536 changes |
| Memory per mod | 64 MiB |
| All mods per tick | 8 ms. The rest waits for the next tick |
| Changes that wait | 1 million. Whatever would go beyond that fails |
| Failures in a row | 10. Then the handler is switched off until the mod is loaded again |

### Failures
- The log says which mod, which handler, and why, for a crash with file and line.
- F3 lists all mods with their time per tick, and those that failed or were switched off.

### Reloading
- Code, data, and `mod.toml` are all noticed. Files are checked twice per second, in the background, and the switch happens between two ticks.
- The world stays as it is, and values that mods remember stay if their field still has the same type.
- If the new version has a mistake, the old one keeps running, and the message says what is wrong.
- Materials keep their numbers, and new ones are added at the end. A material that no longer exists needs a restart, until saves know what to do with it (chunk 11).
- Only for a game that runs on your own computer. Others can't join it with different mods anyway.

### SDK
- The interface has a version. A mod for another one is refused, with both versions in the message.
- Mods can be tested without the engine: `cargo test` in a mod uses a small world in memory. Our own tests make sure that it behaves like the real one.

### Merging
- Wherever the merged name stands, in data or in code, the other material is meant.
- What was said about the remaining one counts. What nobody said about it is taken from the merged one. The inspector shows both.
- Circles are an error. If two mods disagree, the later one wins, as always.
- `--check` lists all mistakes in the mods and all materials that probably exist twice, with the lines that would merge them, and ends. That means the same name in different mods. Starting the game mentions how many there are.

### Sandbox
- The sandbox mod gets code. Gravel falls, and the rough hole moves there from the client. Digging, placing, and flying stay in the client, because it has to guess their result, and mods can't do that before chunk 17.

**Dependencies:** `wasmtime` 52 runs Wasm, `wit-component` packs it, and `wit-bindgen` connects mods to the interface. Together, they bring about 65 more crates. The first build takes some 2 minutes longer, and more on GitHub, where the limit of 20 minutes probably has to go up. `rust-toolchain.toml` gets the target `wasm32-unknown-unknown`.

## Changes to the engine spec

- **11.2:** server handlers are limited by instructions instead of time. Section 16 gets the new reason in place of the old one.
- **11.2:** changes are told one by one. Batches stay the rule for chunks and queries. The same in section 5 of the architecture overview.
- **11.5:** materials can be merged, and what reloading can't do.
- **Architecture overview, section 7:** `sdk/` may contain `unsafe`, in the generated code that connects mods to the engine. Mods themselves don't need any.

**Roadmap:** chunk 10 also gets what players can do and where they start, as data. Chunk 11 gets the list of mods per world and state of voxels, and chunk 17 the screen to choose mods.

## What I'm least sure about

- **Switching off a handler after 10 failures in a row.** It keeps a broken mod from slowing everyone down, but then gravel hangs in the air until someone looks at the log. The alternative is to keep calling it, or to stop the server.
- **Reading what other mods remember.** It makes mods work together without asking each other, but a mod that renames a field breaks others. Since both have to list each other and versions say what fits, I think that is fine.

## Done when

- In the sandbox, gravel falls when it is placed in the air or loses its ground.
- Mods that loop, crash, take too much memory, change too much, or send nonsense are stopped at random moments. The world is then exactly as it was before the call, and the next call works.
- A saved edit of code or data is in the running game within 2 seconds. A broken edit changes nothing.
- Random actions have the same result in the small world of the SDK and on the real server.
- Random merges give the same content as a second, much simpler program.
- On the laptop, a call that does nothing takes less than 1 us, and the hole less than 10 ms. Results go into Project Status.
- `cargo xtask check` passes on Windows and Linux.
