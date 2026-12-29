# Chunk 10: World generation framework

**Date:** 2026-12-29
**Status:** Approved
**Spec:** sections 9, 11.2, and 12.2 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

The world comes from mods. You write how the land looks, and the engine calls that code for every chunk, on all processor cores, in any order, and always with the same result. You can look at a whole region as a map without starting the game, and see an edit in the running game a second later.

What players can do and where they start comes from mods, too.

**Not included:** Heartstead's own world, which is yours. Saving (chunk 11), generated objects such as plants and doors (12), sky exposure (16), the coarse world in the distance (19), water (24), and settings for a new world (17). Several spaces follow when a mod needs one.

## What I tried out

With throwaway code: hills from a plan of 1 km², caves, ores, and trees that cross borders. Measured on the laptop, with 6 threads for the full view.

| | Result |
|---|---:|
| Land of one chunk: native / Wasm / Wasm that counts instructions | 0.26 / 0.32 / 0.37 ms |
| Trees and ores of one chunk, which look at 16 neighbours | 0.20 ms |
| Full view of 10,625 chunks: limited by the clock / by instructions | 1.34 / 1.38 s |
| Work for land if neighbours share it / if every chunk makes its own | 1.3 / 27 times |
| 1,000 voxels with microvoxels in one chunk | 12 ms |

- Native code and Wasm gave exactly the same chunks.
- Of the 12 ms for microvoxels, 9 are the engine putting them into its storage, not Wasm.
- Making an area in one piece and again in chunks finds cut-off trees by itself. I planted two typical mistakes, and both showed up. The correct version had no difference in 27 chunks.

## Approaches

### Stopping a generator that takes too long

- **By the clock.** 3% faster. But then a chunk could be missing just because the computer was busy.
- **By counting instructions,** as for all other code of mods.

I'd count instructions. The spec left this open until now.

### Trees and other things that cross borders

- **Each chunk pushes the rest of a tree into its neighbours.** The result then depends on which chunk came first. The spec rules that out.
- **Each chunk works out all trees that reach into it,** and writes only its own part. To do that, it can look at the land around it, but not at trees of other mods, because those may not exist yet.
- **The same in several rounds,** where each round sees the one before. Then a mushroom could grow on another mod's tree. Every round needs the land of one more ring of chunks around the view, which I estimate at 30% more work.

I'd make one round. More rounds can be added later without breaking any mod.

### Where the code goes

- **Together with the rest of the mod's code.** One file less. But a world keeps a copy of its generator forever (12.2), and that copy would contain the whole mod, and would stop working when the interface for game code changes.
- **In its own file,** `world.wasm`, with an interface that has its own version.

I'd give it its own file. An edit of game code then doesn't rebuild the world either.

### Checking worlds

- **A list of rules in data,** like "there is wood within 200 m of the start". It never has the rule that you need next.
- **Tests in the mod.** Small ones in Rust, which can make any part of any world and ask whatever they like, for as many seeds as they like.

I'd use tests, plus a tool for maps and for checking what every generator has to fulfil.

## What it looks like

```text
mods/sandbox/
├── mod.toml
├── data/
├── code/  → server.wasm        game code, as before
└── world/ → world.wasm         a second Rust crate, optional
```

```rust
use heartstead::worldgen::prelude::*;

struct Land {
    grass: Material,
    stone: Material,
    tree: [Material; 2],
    relief: Plan<Relief>,
}

heartstead::register_world!(Land);

impl Generator for Land {
    fn start(start: &mut Start<Self>) -> Result<Self> {
        start.terrain(Self::hills);
        start.features(Self::trees).looks(16);  // metres around the chunk
        start.begin_at(Self::meadow);
        Ok(Self {
            relief: start.plan(1024, Self::relief),
            grass: start.material("sandbox:grass")?,
            // ...
        })
    }
}

impl Land {
    /// Large shapes, once per square kilometre.
    fn relief(&self, cell: &Cell) -> Result<Relief> { /* ... */ }

    /// Fills one chunk.
    fn hills(&self, area: &mut Terrain) -> Result { /* ... */ }

    /// Trees that stand in other chunks count, too. What lies outside of this one is ignored.
    fn trees(&self, area: &mut Features) -> Result {
        for (spot, mut rng) in area.scatter("trees", 8) {
            // ...
        }
        Ok(())
    }
}
```

```toml
# Any file below data/
[player]
speed = 5.0
jump_speed = 8.4
reach = 5.0
# ...
```

## What gets built

### Three stages
- **Plans** are for everything larger than a few chunks, such as continents, rivers, chasms, and biomes. A mod chooses how large a cell is and what it stores there. A cell reaches from the bottom to the top of the world. Plans can use other plans of the same mod that were declared before them.
- **Terrain** fills one chunk, and can read plans.
- **Features** add trees, ores, burrows, and buildings to one chunk. They can read plans, and the finished terrain up to 32 m around the chunk.
- Terrain and features can use microvoxels.
- Several mods can take part. Their terrain runs in load order, each on what the one before has made, and then their features in the same order. So a mod can add caves or ores to the world of another one. If no mod makes any terrain, the game says so and does not start.

### Always the same world
- The result depends on the seed, the mods, and the place, and on nothing else. Not even on where chunks begin: nothing tells a mod that, and the tests find out if it matters anyway.
- Terrain is asked for with a step of 1, 2, 4, and so on up to 256 m. The game uses 1, and maps use the others, as the distant world will (chunk 19).
- A generator can only ask for materials and their properties when it starts. So chunk 11 can store the answers with the code, and an old world stays as it is when mods change.

### Limits

| | Limit |
|---|---|
| Terrain or features of one chunk, per mod | 2 billion instructions, about 0.1 s |
| One cell of a plan | 25 billion instructions, about 1 s, and 1 MiB |
| Memory per copy of a generator | 64 MiB. There is one copy per thread, and another one while a thread makes a plan |
| Plans and terrain kept for neighbours | 64 MiB each |

A plan that takes long keeps one thread busy, and only the chunks that need it wait.

### Failures
- If the code crashes, runs too long, or writes nonsense, the chunk stays missing. It looks missing, nobody can walk into it, and nothing of it is ever saved. An error says which mod, which function, and why. After an edit, it is tried again.
- The game never replaces it with an empty chunk, because then somebody could build there.

### Reloading
- After an edit of `world/`, every chunk that nobody has changed is made again, the nearest first. Until the new one is ready, the old one stays. Chunks that players changed stay as they are, so there can be a step between old and new land.
- That is only for a game that runs on your own computer, as in chunk 9.

### Players
- `[player]` has all sizes and speeds that are in the client's code now. Every value has to come from some mod, and the last one wins, as for materials. Impossible values are errors with file and line.
- An edit counts at once, also for players who are already there. So you can tune jumping while you jump.
- The generator says where the world begins, since only it knows where a good place is for a seed. The engine finds the ground there, and free places next to each other if several players join. If there is no ground within 256 m, the game does not start and says so.

### SDK
- Noise in two and three dimensions, which is as exact at the edge of the world as in the middle, and a helper that works it out for every fourth voxel and fills in the rest. In the tests of chunk 1, that was twelve times as fast.
- `scatter`, which finds every random spot whose tree could reach into the chunk. That is where such mistakes usually happen.
- `sin`, `pow`, and others that give the same result on every computer. The normal ones don't, so a lint forbids them in mods.
- For tests of a mod: make any part of a world, ask what is where, and compare it in one piece and in chunks.
- The interface for game code from chunk 9 does not change.

### Tool
- `cargo xtask world map` draws an area from above into a PNG file, with the height as shading.
- `cargo xtask world section` cuts through the ground.
- `cargo xtask world check` makes several hundred chunks in every way that must not matter, and says which ones differ, which are missing, and how close the slowest one comes to the limits.
- `--seed`, `--at`, and `--size` choose what to look at. `cargo xtask play --seed` plays there. Without it, the seed is always the same until there is a menu.

### Sandbox
- The hills, caves, ores, bushes, and rough ground move from the client into the mod. New are trees, with the materials `wood` and `leaves`, and one ravine per square kilometre, to test things that cross borders. The old generator in the client goes away.
- If the rough ground gets slower than it is now, I'll make storing microvoxels faster. That is where the time goes.

**Dependencies:** `png` for the tool, with about six small crates. The SDK also uses `libm`, `serde`, and `postcard`, which are already part of the engine.

## Changes to the engine spec

- **9.1:** what several mods do together, that features see only terrain around them, and that the result must not depend on where chunks begin.
- **9.2:** the generator says where the world begins. Checks are tests in mods, and the tool only checks what counts for all of them.
- **9.3:** the sentence about cleaning up floating-point values goes. Generators no longer return any, and the contract test finds those hidden in plans.
- **11.2 and 16:** world generation has its own component and counts instructions, with the measurement as the reason.
- **Architecture overview, section 7:** `mods/*/world`, and the tool in `tools/world`.

**Roadmap:** chunk 10 says that where players start becomes data. It becomes code, for the reason above. Chunk 12 also gets a way for game code to ask for plans, for example which biome a place is in, because creatures and plants will need it.

## What I'm least sure about

- **Features can't see each other.** It keeps everything simple and fast, but mods can't decorate each other's trees or ruins. Within one mod, it is no problem, because it knows where its own trees are.
- **Mods can't read each other's plans.** A mod that adds ore only sees stone and grass, not "this is a volcano". It would need a common format for plans, and I'd rather wait until a mod really needs it.

## Done when

- About 700 chunks, some of them at the edge of the world, are the same on fresh and used copies, in any order, on one thread and many, with both ways to treat NaN, and in native code. Windows and Linux get the hash that is stored in the repository.
- Trees, caves, and the ravine are the same in one piece and in chunks. Planted mistakes are found.
- Generators that loop, crash, take too much memory, or write nonsense leave a missing chunk with an explanation, and the game goes on.
- A saved edit of the generator shows next to the player within 2 seconds, and nothing that players built is lost. An edited speed counts at once.
- The tool draws a map and a section of the sandbox, and I have looked at them.
- On the laptop, the full view appears as fast as now, in about 6 s. Results go into Project Status.
- `cargo xtask check` passes on Windows and Linux.
