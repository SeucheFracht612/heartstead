# Chunk 12: Objects and entities

**Date:** 2026-12-30
**Status:** Approved
**Spec:** sections 5.1 to 5.3, 7.1, and 7.3 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

The world gets things that are not voxels. **Objects** stay where they are: doors, tables, flowers. **Entities** move: creatures, and players, who can now see each other. Mods say what they look like and what they do. Players walk into them, stand on them, and point at them.

A door across two chunks is one door, whichever chunk is loaded. A meadow with thousands of flowers takes no space in a save until somebody picks one.

**Not included:** items and dropped items (chunk 13), growing and everything else that happens at a certain time (14), machines out of several parts (15), light (16), a preview before you place something and opening doors without waiting for the server (17), real models and animation (18), vehicles (23), and finding paths (24).

## What I tried out

With throwaway code, on the laptop. The spec expects 187,500 plants in a full view, 300 per column of chunks. A plant here is three boxes.

| | Result |
|---|---:|
| Drawing a full view: without plants / with about 375,000, twice as many as expected | 1.8 / 4.5 ms |
| How much longer it takes until everything is there | not at all |
| Sending 187,500 plants to a client | 0.7 MB |
| What 300 plants add to a changed chunk in the save / the same with stored IDs | 1.1 / 6.1 KB |
| Finding what is in one voxel, if its chunk has 300 objects / by going through all of them | 14 / 89 ns |
| Asking a save with 200,000 objects for those of a chunk: none / two there | 0.8 / 5.2 us |
| Moving 1,000 creatures for a tick, calculated from one step of a player | 1.1 ms |

- A generator that was built before the engine offered a new function still runs. So generators can place plants from now on, and worlds that already exist keep theirs.
- I looked at a picture of a sandbox full of plants. As simple boxes, they fit in well.

## Approaches

### Shape

- **Any shape at any angle.** Then a chair can stand at 37 degrees. But walking is exact today, and client and server always agree, because everything lies on a grid. Slanted walls would need tolerances everywhere, and the spec has measurements on what that leads to.
- **Boxes on the grid of the microvoxels,** in quarter turns around every axis. This stays exact, and doors, walls, and floors share the same rules.

I'd use boxes, for looks and collisions alike. Chunk 18 adds real models for the looks, which can then have any shape, and the boxes stay for collisions. Creatures turn freely, because they collide as upright boxes, like players.

### Drawing objects

- **One by one, every frame.** The renderer would need something new for that, and a second way to keep up with changes.
- **As part of the surfaces of their chunk.** Nothing new in the renderer, and a door and the wall around it change in the same picture. Each change redoes the chunk, as digging does.

I'd make them part of the chunk. Many equal plants get something faster in chunk 18, together with their models.

### The ID of a plant that nobody has touched

- **From the chunk and a number,** as the spec says. But a bush across a border is worked out by both of its chunks, and they would count differently.
- **From what it is and where.** Every chunk gets the same answer. Two equal flowers in exactly the same place are then one flower, which is fine.

I'd use the second. The ID doesn't have to be stored or sent either, because everybody can work it out.

### How creatures decide

- **One call per tick for everything.** The mod goes through its creatures, and one mistake takes back what all of them did.
- **One call per creature,** every so many ticks, as the mod wishes. A mistake costs one decision of one creature. The engine spreads the calls, so not all of them think in the same tick.

I'd make one call per creature, as with changes of voxels. In between, it keeps walking where it was told to, with the same native movement as players.

### Asking for the biome

Generators have plans, for example of the climate, and game code should be able to read them. A plan that is not at hand first has to be made, which can take longer than a tick.

- **Wait for it.** Then a mod can stop the whole server.
- **Answer "not yet",** and make it in the background. The mod asks again later.

I'd answer "not yet". Close to players, the answer is usually there, because the land was just made from it.

## What it looks like

```toml
[object.door.forms.closed]
boxes = [{ from = [0, 0, 0], to = [16, 32, 3], material = "wood" }]

[object.door.forms.open]
boxes = [{ from = [0, 0, 0], to = [3, 32, 16], material = "wood" }]

# Creatures have the same settings as players. Most of them can be left out.
[entity.critter]
width = 0.5
height = 0.5
speed = 2
gravity = 28
# How much it holds up whoever walks into it: 0 is air, 1 is a wall.
resistance = 0.6
boxes = [{ from = [-4, 0, -6], to = [4, 8, 6], material = "gravel" }]
```

Sizes of boxes are in microvoxels. Whether players can walk through one depends on its material, like bushes today.

```rust
// Opens or closes the door that the player points at.
fn use_door(&self, world: &mut World, caller: &Caller, _: &[u8]) -> Result {
    let door = caller.object().ok_or("there is no door")?;
    let now = world.object(door)?;
    let next = if now.form == self.closed { self.open } else { self.closed };
    if !world.has_room(next, now.pose, door)? {
        return Err("somebody is in the way".into());
    }
    world.set_form(door, next)
}

// In `start`
closed: start.form("sandbox:door", "closed")?,
// Every critter decides twice per second.
start.every("sandbox:critter", 15, Self::wander);

// In a generator
for ([x, z], mut rng) in area.scatter("flowers", 40) {
    for (ground, material) in area.surfaces(x, z) {
        if material == self.grass {
            area.place(self.flower, [x, ground + 1, z], Turn::around_y(rng.below(4)));
        }
    }
}
```

## What gets built

A new crate, `hs_objects`, knows objects and where they are. Entities live in `hs_sim`, next to the movement that they share with players.

### Objects
- An object has a kind, a form, a place, a turn, and values that mods remember about it (`[state.object.door]`, as for voxels).
- **Each one exists once,** under its ID. Chunks only know which objects reach into them. It stays in memory as long as one of its chunks is there.
- Placing, removing, or changing the form needs all chunks that it touches to be loaded, like changing a voxel. For its values, one is enough.
- The engine doesn't stop things from overlapping. Mods can ask whether there is room, and decide themselves.
- Mods are told when an object appears, gets another form, or disappears, just like changes of voxels. That is how a vase can fall when its table is gone.

### Plants and other generated objects
- Generators place them. As with trees, every chunk that one touches works it out for itself, and `cargo xtask world check` finds those that one of the chunks has forgotten.
- As long as nobody has touched one, it is only a short entry in its chunk.
- Changing or removing one, or giving it a value, counts as a change of the chunks that it touches. A changed chunk is saved whole, now with its plants.

### Entities
- Creatures and players share one store and the same movement.
- **Resistance:** each kind says how much it holds up whoever walks into it, from 0 to 1. You push your way through a cow slowly, and a monster with 1 stops you. It only counts towards the middle of the other one, never away from it. So nobody can get stuck in somebody else, not even if both have 1.
- Clients count with it for their own player, so walking through a cow feels the same with a delay. They see others slightly late, so if one of them moves, small corrections remain.
- Mods let creatures appear and disappear, move them, tell them where to walk, and remember values about them (`[state.entity.critter]`).
- A creature belongs to the chunk that it stands in. When nobody is near any more, it stops, is saved, and goes on when somebody comes back. Whatever should happen meanwhile is up to chunk 14.
- Clients get them with the same updates as the world and draw them a tenth of a second late, so that they move smoothly.
- The renderer learns to draw turned boxes for them.

### Asking the world
- One service for rays, free space, and "what is in this box", over voxels, objects, and entities together. Movement uses it on client and server, so does pointing at things, and so do mods.
- A command now says whether the player points at a voxel, an object, or an entity, and which side of it.
- Mods cannot add filters of their own yet. They say which of the three they want, and look at the results.

### Plans for game code
- `start.plan("sandbox", "ravines")` names a plan, and `world.plan(...)` reads it. The type stands in a small crate that both parts of the mod use.
- The world asks its own generator, also if the mod has a newer one. If a plan has changed its content, the mod gives it a new name. Old worlds then answer that they don't have it.

### Kinds that are missing
- They stay, like materials: in place, bright pink, and with the boxes and values that they had last. When the mod comes back, everything is as before.
- `[renamed.object]` and `[renamed.entity]` work as for materials.

### In the sandbox
- A door, flowers that disappear when the ground below them does, and a critter that wanders around. `E` uses what you point at.
- F3 shows what you point at and how many objects and entities there are. The frame around it now fits objects, too.

### Limits

| | Limit |
|---|---|
| Size of an object | 32 m in each direction, and 4,096 voxels that it reaches into |
| Boxes of a form / forms of a kind | 64 / 64 |
| Objects in a chunk | 4,096, with 65,536 boxes altogether |
| Values of one object or entity | 64 KiB |
| Creatures that are awake | 2,000, can be set |
| Results of one question | 1,024. If there is more, it fails and says so |

### Failures
- **A generator places nonsense or too much:** its chunk is missing, as with voxels.
- **An object or entity in a save is damaged:** the game ends and says so, as for every other record.
- **Surfaces, and the index of what is where,** are only worked out from the objects, and never saved.

## Interfaces and saves

You wanted to be asked before one of these changes:

- **Saves** get a new version, with tables for objects and entities. Worlds from chunk 11 still open, and are turned into the new version then. After that, older versions of the game refuse them. A second small world in the repository stands for the new version.
- **`wit/worldgen.wit`** only gets additional functions. Nothing that is there changes, so the generators in existing worlds run on.
- **`wit/server.wit` and the SDK** get everything above, and what a player points at (`Target`) changes. Mods have to be built again, which `cargo xtask play` does.

**Dependencies:** none.

## Changes to the engine spec

- **5.1:** objects lie on the grid of the microvoxels, in quarter turns. The ID of a generated object comes from what it is and where. Changing one counts as a change of its chunks.
- **5.2:** creatures stop and are saved when nobody is near, until background rules exist (8.2).
- **5.3:** which sides of a voxel an object closes for light, air, and fluids is worked out in chunk 16, not now. The boxes already contain the answer, but nothing would read it before, and whether glass closes a side for light is only decided there.
- **7.1:** the resistance of creatures and players.
- **7.3:** filters by mods wait until something needs them.
- **8.3:** the regular calls for entities. Everything else in there stays in chunk 14.
- **9.1:** generators place objects under the same rule as voxels.
- **12.1, 12.2:** objects and entities have their own records. The untouched plants of a changed chunk are saved with it, and those that reach into another chunk get a record of their own.
- **12.4:** missing objects and entities keep their last boxes.
- **16:** the reasons for the grid and for the new IDs.
- **Architecture overview:** `hs_objects` without entities, which are in `hs_sim`.
- **Roadmap:** the closed sides move from chunk 12 to 16, and the regular calls for entities from 14 to 12.

## Decided

- Objects only turn in quarter turns. That is the one thing here that is hard to change later, because doors and walls will be built around it. Free angles are still possible for things that nobody can bump into, such as plants, with the models in chunk 18.
- Creatures offer resistance, and each kind says how much.

## Done when

- A door across two chunks is opened and closed while its chunks are unloaded and loaded in random orders. There is always exactly one, with its form and values, compared with a second, much simpler program. While one of the chunks is missing, its form stays as it is.
- A full view with 187,500 plants leaves the save as small as without them. After picking one, only the chunks that it touched are in there.
- Worlds with random objects and creatures are closed and opened, and killed while saving. Nothing is lost, doubled, or from another moment.
- Walking into, over, and along random boxes gives exactly the same steps as with microvoxels of the same shape. The same goes for rays.
- With random crowds, everybody can always get away from everybody else, resistance 1 lets nobody through, and 0 changes nothing.
- After each update, clients have the same objects and entities as the server.
- Objects survive without their mod, and are as before when it comes back.
- The world from chunk 11 in the repository opens, and its generator makes the same land.
- On the laptop, a full view with 187,500 plants appears as fast as one without, and drawing it takes the graphics at most 4 ms. A tick with 1,000 creatures that walk around takes at most 3 ms, including what the client is told about them. Results go into Project Status.
- `cargo xtask check` passes on Windows and Linux.
