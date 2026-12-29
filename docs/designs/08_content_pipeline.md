# Chunk 8: content pipeline

**Date:** 2026-12-29
**Status:** Built without your approval, as agreed. What I'm unsure about is in the list of open decisions.
**Spec:** sections 4, 4.1, 11.5, and 13.5 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

Materials no longer stand in the code. They come from folders in `mods/`, where a mod can add its own, give them its own properties, and change those of other mods. If two mods change the same thing, you can see who won and why. If something is wrong, the message names the file, the line, and the field.

**Not included:** code in mods, and reloading them while the game runs (chunk 9), storing state (9 and 11), objects and items (12, 13), comparing the mods of client and server (22), and textures and models (18, 20).

## Approaches

### The format

- **RON** can express more, but few editors and people know it.
- **JSON** has no comments.
- **TOML** is known from Cargo, is easy to read when nested only a little, and its parser can say on which line each value is.

I'd take TOML. Reading 1,000 materials with five fields each takes 2 ms, and the 65,535 that a world can have take 125 ms.

### When two mods want the same thing

- **An error** is the safest, but then the player has to repair mods that others wrote.
- **The last one wins, silently.** That is how most games do it, and why modders spend evenings looking for the one that broke theirs.
- **The last one wins, and everything is recorded.** The order is fixed, and every value remembers who set it, who was overridden, and why the one came after the other.

I'd go with the last one, as the spec says.

### How a mod gives materials its own properties

- **Anything goes.** A mod writes whatever it likes, and a typo is only noticed when something feels wrong in the game.
- **Declared first.** A mod declares `hardness` as a number from 0 to 100. Every material that sets it is checked against that, also those of other mods.

I'd declare them. The engine does not know what hardness is, but can tell that `"hard"` is not a number.

## What it looks like

```text
mods/
└── sandbox/
    ├── mod.toml
    └── data/
        └── materials.toml          any names and folders below `data`
```

```toml
# mod.toml
id = "deep_rocks"
name = "Deep Rocks"
version = "1.2.0"

[needs]                             # has to be there, and loads first
base = "1.4"

[optional]                          # loads first if it is there
magic = "2"
```

```toml
# data/anything.toml
[property.material.hardness]        # becomes `deep_rocks:hardness`
type = "number"
min = 0
max = 100
default = 1

[material.basalt]                   # becomes `deep_rocks:basalt`
color = "#3c3c46"
"deep_rocks:hardness" = 7.5
"magic:conductivity" = 0.2          # ignored if the optional mod is missing

[patch.material."base:granite"]     # changes only what is listed
"deep_rocks:hardness" = 6

[state.voxel.burning]
version = 1

[state.voxel.burning.fields.heat]
type = "integer"
min = 0
max = 1000
default = 0
visible = "everyone"                # or "owner", "server"
```

## What gets built

One new crate, `hs_mod`. It reads the folders into memory first, and works everything out from there, so tests do not need a disk.

### Mods and their order
- Every folder in `mods/` with a `mod.toml` is loaded. `--mods <folder>` uses other folders, and can be given several times.
- Whatever a mod needs loads before it. Where that leaves a choice, the order of the IDs decides. So the order is the same on every computer.
- Missing mods, wrong versions, circles, and two mods with the same ID are errors.
- A mod can only use names of mods that it lists.

### Materials
- The engine reads two fields: `color`, and `solid`, which says whether players are stopped by it. Opacity, light, and friction follow with the systems that use them (16, 23).
- Properties can be yes or no, a whole number, a number, a text, one of several choices, or a material.
- Only materials exist so far. Objects, items, and creatures use the same rules later.
- In a running world, materials are numbers, in the order of their names. Air is always 0 and belongs to the engine.

### State
- The schemas from section 4.1 of the spec are read and checked, with version, fields, defaults, and who can see them. Nothing stores such state yet.

### Errors
- All problems are listed at once, up to 100, and the program does not start:
  `mods/deep_rocks/data/rocks.toml:14: material.basalt.color: expected a colour like "#3c3c46", found "grey"`
- An unknown field is an error, not a warning. Otherwise, a typo would silently do nothing.
- Files, folders, texts, and numbers of things have limits, so that a broken mod cannot fill the memory.

### In the game
- The sandbox materials move from the code to `mods/sandbox`. One new one is not solid: bushes that you can walk through. The real game stays yours, so there is no `mods/base`.
- Client and server share one unchangeable set of content. Both ask it whether a material stops a player, so prediction keeps working.
- A chunk with an unknown material is refused by the client, instead of leading to a crash later.
- **Inspector:** the key I opens a window for the material you look at. For every field, it shows the value, the mod, file, and line that set it, whom that overrode, and why this mod comes later.

**Dependencies:** `toml` 1.2 and `semver` 1.0. Both are maintained and widely used. `toml` brings two small parts of its own along, `serde_spanned` and `toml_writer`.

## Changes to the engine spec

None.

## Done when

- Two test mods change the same material, and the inspector shows who won and why, also in a test.
- Random mods with random needs and patches give the same content as a second, much simpler program, in whatever order the folders are found.
- A table of broken contents gives exactly the expected messages, each with file, line, and field. Random damage never crashes the program.
- Players walk through a material that is not solid, and are never corrected there.
- Reading 1,000 materials takes less than 50 ms. Results go into Project Status.
- `cargo xtask check` passes on Windows and Linux.
