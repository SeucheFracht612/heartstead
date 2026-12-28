# Heartstead — World Generator Specification

**Status:** Working draft 0.1  
**Parent document:** [Game Specification](heartstead_game_spec_draft_0.5.md), currently draft 0.5  
**Purpose:** Define the intended world, its large-scale organization, the kinds of places and phenomena it must contain, and the player experience the world generator must support.  
**Authority:** This document records the current design direction and translates it into world-generation requirements. It is not an implementation plan, a guarantee that every example will ship, or a claim that the generator already supports these capabilities.

> **The player begins in a world they understand, then travels outward into a world they could never have expected.**

---

## 1. Purpose and scope

The world generator is responsible for creating the world in which Heartstead's exploration, survival, settlement development, production, and progression take place.

It must do more than create attractive terrain. The generated world needs to provide a coherent long-term structure for the game:

- A relatively familiar and welcoming starting region where players can establish their first home.
- A broad spatial progression from grounded environments near the spawn toward increasingly magical, corrupted, extreme, and unfamiliar environments farther away.
- Multiple distinct biomes and routes within each broad progression stage.
- Large-scale three-dimensional geography, including substantial vertical terrain and meaningful underground spaces.
- Natural, geological, ecological, and magical features that create reasons to explore and prepare.
- Discoveries and resources that can be transported back to one growing home settlement and turned into new capabilities.
- Enough consistency and systemic structure that the world feels like a place, rather than a collection of unrelated procedural set pieces.

This document describes **what the generated world should be like and what it must make possible**. It intentionally does not choose terrain algorithms, noise functions, chunk sizes, data structures, file formats, or specific Rust crates. Those belong in the [Engine Specification](engine_spec.md) and later technical design documents.

### 1.1 Relationship to the Game Specification

The Game Specification defines Heartstead's overall identity and gameplay pillars. This document elaborates on the world-facing requirements that follow from those pillars.

When a world-generation detail is not explicitly decided, this document labels it as an example, a working direction, or an open question. Examples must not quietly become implementation requirements simply because they appear in this document.

### 1.2 Design language used in this document

- **Requirement / intended:** A player-facing quality the world generator should support.
- **Working direction:** The current best interpretation of the design, subject to revision.
- **Example:** An illustration of the desired experience, not a mandatory content item.
- **Open question:** A decision that still needs a dedicated design discussion.

---

## 2. The intended world experience

### 2.1 A grounded beginning and an extraordinary journey

The starting area should be recognizable as a natural voxel-world environment. A player should be able to look at the landscape and understand its broad character: forest, meadow, hills, water, perhaps mountains in the distance. It should feel like a plausible place to gather wood and stone, find food, build shelter, and begin a settlement.

The world should not reveal all of its fantastical content immediately. The sense of discovery depends on contrast. The first journey beyond familiar surroundings should expose something unusual; later journeys should reveal environments that are stranger in their geography, ecology, materials, and underlying rules.

The distant world should feel like a genuine escalation of wonder, not merely a set of higher-level zones with stronger enemies and better ore.

### 2.2 The world is a progression structure

The world is organized broadly around the player's starting point. The spawn is near the centre of the progression structure. Moving farther from that centre generally brings the player into regions associated with later ages and more advanced capabilities.

This creates a direct relationship between geography and progression:

- The player begins in the central, relatively ordinary world.
- New capabilities make farther expeditions practical.
- Farther expeditions reveal new environments, resources, phenomena, and dangers.
- Discoveries are brought home and transformed into new settlement capabilities.
- Those capabilities enable more ambitious expeditions.

The spatial structure should help players understand the broad direction of progression without turning the world into a rigid sequence of corridors or a list of mandatory biome visits.

### 2.3 The world is meant to be explored, not merely crossed

Travel should expose the player to interesting geography, local ecology, landmarks, resource formations, ruins, caves, unusual natural phenomena, and unexpected discoveries.

The generator should create memorable places and useful navigational landmarks. Not every location needs to contain a reward, and not every journey needs to be event-dense. Empty space, ordinary terrain, and quiet stretches are important to give discoveries contrast and make the world feel large.

However, large areas should not become meaningless filler. Regional character, geography, resource distribution, and route choices should make travel feel like moving through a coherent world.

---

## 3. Core world-generation principles

These principles should guide decisions throughout the generator's design.

### 3.1 Spatial progression, not a flat list of biomes

The distribution of environments must express the world's broad progression. A biome should not be selected independently of its location, neighbouring regions, terrain, resources, and progression role.

### 3.2 Many places within each progression stage

A progression ring is not a single biome. Each broad stage should contain multiple distinct biomes, subregions, and local variations. Players should be able to discover different environments and pursue different routes without every playthrough requiring exactly the same sequence.

### 3.3 Coherent geography with room for the extraordinary

The world should have understandable large-scale structure: connected terrain, valleys, ridges, drainage systems where applicable, coastlines, caves, and transitions between environments. As the player travels outward, the generator can increasingly bend or violate familiar expectations, but those departures should feel intentional and distinctive.

### 3.4 Three-dimensional world, not a surface with decoration

The world must have meaningful volume above and below its surface. Mountains should be substantial; caves should connect to actual underground spaces; deep pits should have real depth; and selected natural objects should contain meaningful interiors.

### 3.5 Geography creates advantages and challenges, not mandatory chores

A region may be the best place to obtain a resource or perform a particular activity, but the game should generally allow the player to bring materials home and integrate them into the main settlement. The generator should support optional outposts and logistics without requiring several independent settlements for normal progression.

### 3.6 Multiple viable paths

A resource or capability essential to progression should not be obtainable through exactly one easily missed, one-off location unless that exclusivity is an intentional and carefully supported design choice. Where route choice is promised, the generated world must actually provide alternatives.

### 3.7 The extraordinary should be systemic where possible

Magical and unusual regions should not be only visual reskins. They should have properties that affect traversal, resource acquisition, ecology, construction, or preparation. A region's special identity should matter to how the player interacts with it.

### 3.8 Variation must preserve playability

Procedural variation should create different worlds, not randomly invalidate the game's progression, strand critical resources, create impossible routes, or make the starting experience unreasonably hostile.

---

## 4. Macro structure: progression rings

### 4.1 The spawn is near the centre

The world begins around a defined central reference point, with the initial spawn located in or close to the innermost progression region.

The starting location should be selected to provide a broadly viable beginning. It should have access to ordinary early-game materials, food opportunities, buildable terrain, and at least some nearby environmental variety. It should not routinely place a new player in an extreme hazard, isolated resource pocket, or region that makes basic settlement development unusually difficult.

The exact spawn-selection rules, safety radius, and starting resource guarantees remain to be designed.

### 4.2 Broad rings correspond to ages

**Working direction:** The five-age progression concept is reflected in roughly five broad world rings or progression bands, with the central band corresponding to the primitive/stone beginning and the outermost band associated with advanced magical engineering.

The correspondence should be legible but not mechanically simplistic. A ring expresses the general level of environmental and magical strangeness, the capabilities likely to be useful there, and the kinds of discoveries available. It should not mean that every point in a ring has identical difficulty or that crossing a geometric boundary automatically requires a particular age.

The final number of bands, their widths, and their exact relationship to the five ages can be revised as the progression design develops.

### 4.3 Schematic overview

The following is conceptual only. It is not a map projection or a statement about exact distances.

```text
                  OUTER WORLD
       ┌───────────────────────────────────┐
       │  Age V — Advanced Magical         │
       │  Engineering                      │
       │  Alien, corrupted, spatially      │
       │  extraordinary environments       │
       │   ┌───────────────────────────┐   │
       │   │ Age IV — Mechanical       │   │
       │   │ Extreme terrain and       │   │
       │   │ increasingly unusual      │   │
       │   │ natural systems           │   │
       │   │  ┌─────────────────────┐  │   │
       │   │  │ Age III — Advanced  │  │   │
       │   │  │ Metallurgy          │  │   │
       │   │  │ Unusual geology,    │  │   │
       │   │  │ hazards and life    │  │   │
       │   │  │  ┌───────────────┐  │  │   │
       │   │  │  │ Age II —     │  │  │   │
       │   │  │  │ Copper       │  │  │   │
       │   │  │  │ More demanding│ │  │   │
       │   │  │  │ environments  │ │  │   │
       │   │  │  │  ┌─────────┐  │ │  │   │
       │   │  │  │  │ Age I   │  │ │  │   │
       │   │  │  │  │ Familiar │  │ │  │   │
       │   │  │  │  │ world    │  │ │  │   │
       │   │  │  │  │ Spawn ●  │  │ │  │   │
       │   │  │  │  └─────────┘  │ │  │   │
       │   │  │  └───────────────┘  │  │   │
       │   │  └─────────────────────┘  │   │
       │   └───────────────────────────┘   │
       └───────────────────────────────────┘
```

### 4.4 Rings are broad regions, not perfect circles

The word *ring* describes the broad spatial progression around the spawn. It does not require mathematically perfect circles, uniform radial widths, or a flat circular world.

The actual world may contain continents, oceans, peninsulas, mountain chains, inland seas, deep ravines, and other features that distort or interrupt the apparent rings. Progression bands may therefore become irregular, overlap in their edges, or form arms and corridors shaped by geography.

The player should still be able to understand the general pattern: in broad terms, farther from the centre means entering more advanced and extraordinary parts of the world.

### 4.5 Avoid obvious concentric repetition

The ring structure must not make the world look like a target, a set of perfect coloured bands, or a sequence of circular walls. The progression should be expressed through the actual content and character of regions rather than an artificial visible border.

Biome transitions should follow plausible or intentionally designed geography. A forest should not abruptly become a corrupted wasteland merely because a coordinate crossed a clean radius threshold. Gradual transitions, borderlands, local exceptions, and geographical shaping should help the structure feel organic.

### 4.6 No mandatory one-biome-per-age structure

Every progression band should contain several potential environments and routes. The central region is expected to contain a small handful of familiar biomes — perhaps three to five, such as forests, meadows, and rolling hills. These are examples rather than a finalized biome list.

Later bands should likewise contain multiple distinct environments. An age should not correspond to one biome, one resource, or one boss-like gate.

### 4.7 The rings must support route choice

Players should be able to reach later progression opportunities through more than one geographical route where the design promises alternatives. Oceans, mountain ranges, ravines, dangerous zones, and unusual spatial features can make routes meaningfully different, but the generator should avoid creating worlds where one essential route is almost always the only viable route.

The exact rule for how many regions a player needs to explore — for example, reaching a subset of a larger set — is not decided. The generator should be designed so that such a rule remains possible.

---

## 5. Geography, landmasses, and large-scale terrain

### 5.1 The world should feel geographically connected

The generator should create large-scale arrangements that are understandable when explored or viewed from a map: landmasses, coastlines, islands, valleys, basins, ridges, plateaus, mountain systems, and bodies of water.

The precise world shape is unresolved. A world might be finite and bounded, wrap around, use an effectively endless or very large generated extent, or combine a fixed playable region with streaming generation. The game design does not yet decide this technical question.

Whatever form is chosen, the world must provide enough navigable area for the progression rings and the intended sense of distance.

### 5.2 Large terrain features need real scale

The terrain should support substantial three-dimensional forms rather than small height variations over a mostly flat surface.

Examples of desired scale include:

- Large mountain ranges with meaningful relief and difficult approaches.
- Valleys, basins, plateaus, escarpments, and deep canyons.
- Natural pits and chasms that may descend hundreds of blocks and, in extreme cases, around a thousand blocks or more.
- Significant underground regions and cave systems.
- Large differences in elevation within a single region.

The thousand-block chasm is an aspirational example of the kind of scale the world may eventually support, not a finalized global vertical limit or a requirement that every world contain one.

### 5.3 Terrain should communicate place

Terrain is part of a biome's identity. A meadow, forest, volcanic region, alien wasteland, and corrupted ravine should not be distinguished only by surface textures or foliage. Their landforms, geological structure, vegetation patterns, water, visibility, and traversal should contribute to their identity.

A biome may contain local variation and subregions. A single biome should not be a uniform procedural texture spread across a large area.

### 5.4 Buildable and useful terrain matters

The world is also the foundation of the player's settlement. The generator should create places where building can be satisfying and practical, including relatively gentle terrain near the starting area and interesting terrain that invites adaptation later.

Steep slopes, cliffs, mountainsides, terraces, caves, and elevated sites are valuable, but the world should not make all useful building locations inconvenient. Terrain variation should create choices rather than a constant fight against the generator.

The generator does not need to flatten land for the player. It should create a mixture of natural terrain shapes that can be adapted through the game's building and terrain tools.

### 5.5 Water and drainage

Water bodies and their relationship to terrain should contribute to geographical coherence. Rivers, lakes, wetlands, seas, waterfalls, underground water, and unusual water phenomena are all potential world features.

Their exact simulation and generation are unresolved. At minimum, water placement should avoid looking wholly arbitrary where the surrounding geography implies a clear drainage pattern. The world should support meaningful water-based traversal and location choices if those systems are part of the final game.

---

## 6. Vertical world and underground spaces

### 6.1 Underground is a world, not just occasional holes

Caves and underground regions should be more than isolated pockets of empty space beneath the surface. They should be capable of forming coherent and explorable environments with their own geography, resources, hazards, routes, and inhabitants.

The desired world includes substantial caves, tunnels, chambers, underground ravines, deep pits, and other spaces connected to the broader terrain.

### 6.2 Vertical scale is a first-class requirement

The generator should be designed around a genuinely three-dimensional world volume. It should not assume that interesting content exists only on or near a two-dimensional surface.

Important places may exist:

- High above the ordinary surface, on ridges, peaks, cliffs, or floating landforms.
- Within mountains and other large geological structures.
- At ordinary cave depth below the surface.
- Far underground, in deep caverns or immense shafts.
- In connected or disconnected spaces that do not follow ordinary terrain expectations.

The exact playable vertical range and the practical depth of generated content remain open.

### 6.3 Vertical journeys should create different challenges

Descending into a deep region should not merely be the same experience with a darker skybox. Depth may affect navigation, lighting, temperature, pressure, environmental hazards, available resources, creature populations, and the ability to return safely. Which of these variables become actual mechanics is a gameplay decision still to be made.

The generator should make room for vertical expeditions that require preparation, equipment, infrastructure, or a considered route home.

### 6.4 Surface and underground should relate meaningfully

Where possible, caves, ore deposits, water systems, geological layers, and surface features should have visible or discoverable relationships. A large mountain might contain different geological formations from its surrounding lowlands; a sinkhole might open into a much larger underground space.

This does not require a fully realistic geological simulation. It requires enough structure that underground discoveries feel like parts of the same world.

---

## 7. Biomes and regional identity

### 7.1 A biome is a collection of interacting properties

A biome should be understood as more than a palette of blocks. Its identity can emerge from a combination of:

- Climate and local environmental conditions.
- Terrain forms and geological composition.
- Soil, vegetation, and natural resources.
- Wildlife, creatures, and ecological relationships.
- Visibility, traversal, and environmental hazards.
- Magical influence, corruption, and unusual phenomena.
- Distinctive landmarks, structures, and points of interest.

Not every biome needs a unique mechanic in every category. The goal is for biomes to feel like distinct places with meaningful combinations of properties.

### 7.2 Multiple biomes per ring

The central ring should offer several relatively familiar environments suitable for a grounded beginning. Later rings should also contain multiple environments rather than one dominant biome representing an entire age.

Examples for the central area include forests, meadows, and rolling hills. Examples for later stages might include unusual highlands, mineral-rich regions, hostile wetlands, unstable magical landscapes, corrupted forests, vast underground systems, or alien outer environments. These are illustrative categories, not a committed biome roster.

### 7.3 Biomes need distinct challenges and opportunities

A region should offer reasons to visit beyond the fact that its resources have a higher progression tier. Differences can come from terrain, climate, navigation, visibility, local ecology, hazards, resource accessibility, or the infrastructure needed to extract and transport materials.

A biome should ideally invite a different approach. Two regions can contain materials relevant to the same age while presenting different challenges and advantages.

### 7.4 Environmental conditions should be meaningful, not needlessly restrictive

Environmental variation may affect the growth of crops, suitability of animals, local resource abundance, and the efficiency of certain processes. However, the game should avoid arbitrary hard restrictions that force the player to establish another full settlement just to maintain a basic supply chain.

For example, a crop may naturally grow better in a particular climate, while still being possible to cultivate elsewhere with reduced productivity or suitable infrastructure. A later greenhouse or magical climate-control system could recreate the conditions needed for plants from distant regions.

The generator should provide environmental diversity that gives the player choices and goals. It should not silently turn every regional difference into a permanent logistical obligation.

### 7.5 Natural transitions and ecotones

Biome boundaries should be shaped by terrain and environmental conditions where appropriate. Transition zones can contain mixtures of neighbouring biome characteristics and create their own local identity.

The world should avoid excessive hard-edged biome tiling, abrupt checkerboard patterns, or repetitive biome blobs. A more unusual or magical transition can be abrupt when the fiction supports it, but should feel deliberate rather than like a procedural seam.

---

## 8. Magic, corruption, and the changing nature of the world

### 8.1 Magic exists throughout the world

Magic is present from the beginning of the game. The player initially has limited ability to recognize, understand, or use it deliberately. The generator should therefore not treat magic as something that only appears in the outermost ring.

Near the centre, magical properties may be subtle, rare, dormant, or difficult to interpret. Farther away, magical influence can become more obvious, concentrated, dangerous, and structurally important to the environment.

This should create a gradual revelation: the familiar world was never entirely ordinary; the player simply lacked the means to perceive or interact with its deeper properties.

### 8.2 Magical intensity broadly increases outward

The overall tendency is for magical influence and environmental strangeness to increase with distance from the spawn. This is a broad progression gradient, not a rule that every location farther out must be more magical than every location closer in.

Local exceptions are desirable. A quiet central forest might contain an ancient magical spring, a ley-line junction, a sealed ruin, or a rare creature. A region in an outer ring might contain surprisingly calm or stable pockets. Such exceptions make the world feel discovered rather than mechanically sorted.

### 8.3 Corruption is a possible expression of magical influence

Some outer regions may be corrupted or transformed by unusual forces. Corruption should affect the character of a place, not merely change its block palette. It may influence terrain, vegetation, creatures, weather, resources, and local physical rules.

The relationship between magic and corruption remains open. Corruption should not automatically mean evil, and magical regions should not all share the same visual or mechanical language.

### 8.4 Magical phenomena should be world features

The generator should support unusual phenomena that can be found, studied, approached, avoided, exploited, or transformed by the player. Possibilities include:

- Ley lines or regions where magical energy is concentrated.
- Magical ore or other resources with unstable properties.
- Areas where natural processes behave differently.
- Unusual growths, altered ecosystems, or creatures adapted to magical conditions.
- Ancient structures, seals, ruins, or sites of concentrated magical activity.
- Places where gravity, orientation, distance, or spatial relationships behave unusually.

These are examples and candidate systems. The generator should not hardcode a single mandatory set of magical features before the magic design is settled.

### 8.5 Unstable resources should require preparation and infrastructure

One example of the desired interaction is a magical ore that becomes explosive or otherwise dangerous when mined without first being stabilized. The player would need to construct or deploy a suitable stabilization field around the deposit before extraction.

This expresses several world-generation requirements:

- The resource needs to exist in identifiable geological or magical contexts.
- Its danger should be discoverable through observation, experimentation, or knowledge.
- The deposit should occupy a physical location that can be approached and worked on.
- The player should have room to build the required infrastructure around it.
- The resource should create a meaningful expedition and logistics challenge.

The exact ore, hazard, and stabilization mechanics are not finalized.

### 8.6 Spatial anomalies are an aspirational frontier

The outer world may contain places where ordinary spatial expectations break down. An example is a group of floating islands that do not behave as though they are arranged in a simple, continuous three-dimensional landscape.

This is an important creative direction, but not a commitment to non-Euclidean geometry or any particular technical method. The player-facing goal is to create places that feel genuinely alien and surprising. They might be represented through unusual connections, portals, transitions, orientation changes, nested spaces, or other techniques if those can deliver the experience.

The architecture document must later evaluate what kinds of such spaces are technically and operationally supportable, especially for construction, world persistence, navigation, and multiplayer. The world design should preserve the ambition without prescribing an implementation prematurely.

---

## 9. Resources and progression geography

### 9.1 Resources belong to the world

Resources should have meaningful geographical contexts. Their locations may depend on geology, climate, ecology, magical influence, depth, or other regional properties.

The generator should avoid placing all progression resources as interchangeable surface nodes. Different materials should invite different kinds of exploration and extraction.

### 9.2 Avoid single-point progression failures

When the progression design allows multiple routes, the world generator must support those routes in actual generated worlds. Essential materials or capabilities should not depend on one tiny, one-off deposit hidden in one specific biome unless the game deliberately chooses that kind of unique gate and includes safeguards for it.

Possible safeguards include multiple deposits, several eligible regions, alternative materials or processes, recurring sources, or other progression routes. The appropriate solution depends on the resource and progression system.

### 9.3 Rarity should create excitement without making progress brittle

Rare resources and discoveries can be valuable and memorable. However, a randomly generated world should not become impossible to complete because a rare item spawned somewhere inaccessible, was destroyed, or was permanently lost.

The design must distinguish between:

- **Common production resources**, which should be available reliably enough to support ordinary building and manufacturing.
- **Regional resources**, which create reasons to visit particular environments but should generally have viable alternatives or multiple locations where progression requires them.
- **Rare discoveries**, which may unlock unusual options or powerful improvements without necessarily being mandatory.
- **Unique world events or creatures**, whose one-off status requires explicit rules for multiplayer, recovery, and progression safety.

These categories are a design tool, not a finalized resource taxonomy.

### 9.4 Extraction and processing are separate concerns

The location of a resource deposit does not imply that the entire production chain must happen there. In keeping with the primary-settlement philosophy, players should generally be able to extract raw materials in the world, transport them home, and process them in their main settlement.

Some resources may require local infrastructure for safe extraction, initial processing, or preservation. That should be a meaningful property of the resource or region, not a blanket rule that forces independent industrial settlements everywhere.

### 9.5 Resource placement should account for logistics

Distance, terrain, water, elevation, hazards, and route availability should influence how difficult it is to bring materials home. A distant deposit can be worthwhile because of its output, but the generator should not make every valuable resource so remote or inaccessible that transport becomes a repetitive punishment.

Later transport systems such as railways should be able to change the value of geography by making long-distance movement more efficient.

---

## 10. Wildlife, monsters, and ecology

### 10.1 Ordinary life establishes the world's baseline

The central world should contain recognizable ecosystems and wildlife that make it feel inhabited. The outer world can introduce increasingly unusual species and ecological relationships.

Creatures should belong to places. Their presence, behaviour, and habitat should make sense within the region's conditions, even when those conditions are fantastical.

### 10.2 Exceptional creatures should be discoveries, not just bosses

The world may contain rare and distinctive monsters that are encountered through exploration rather than appearing only as conventional progression bosses in an arena.

Some might be extremely rare or unique to a biome or world. Their exact frequency and uniqueness rules remain open. The key intended qualities are:

- They are part of the world's ecology or history, not simply a menu-driven encounter.
- Finding one is a memorable discovery.
- Their behaviour and habitat are distinctive.
- Preparing to confront or interact with them is part of the adventure.
- Their remains or products may be valuable materials for specialized crafting or magical processes.

### 10.3 Rare creature rewards need robust rules

A creature that exists only once in a world can create a powerful story, but it can also create multiplayer and progression problems. The game must eventually decide whether rare creatures are unique per world, biome, region, player, or group; whether they can return; and what happens if their drops are lost or a player joins later.

The world generator should not assume that an irreplaceable drop from a one-off creature can be a mandatory ingredient for essential progression until these questions have been resolved.

### 10.4 Small ecological spaces

The world should support selected creatures and habitats that occupy internal spaces rather than only the outside surface of objects. Examples include:

- Burrows that extend below the ground and may connect to small tunnel systems.
- Birds, such as woodpeckers, living inside cavities in trees.
- Nests, dens, hollows, and other habitat spaces integrated into terrain or natural structures.

This does not mean every tree, animal, or small object needs a fully simulated interior. Internal detail should be selective and used where it meaningfully contributes to ecology, discovery, interaction, or immersion.

---

## 11. Dungeons, ruins, and points of interest

### 11.1 The world should contain places with a history

The generator should support authored, procedural, or hybrid points of interest that give players reasons to investigate particular locations. These may include ruins, abandoned structures, ancient facilities, shrines, caves, dungeons, and sites connected to unusual natural or magical phenomena.

Their exact content and generation methods remain open.

### 11.2 Dungeons should feel integrated into geography

Dungeons may be built into mountains, hidden underground, located within chasms, surrounded by unusual terrain, or situated in other distinctive environments. They should feel like places in the world rather than disconnected instances pasted onto it.

A dungeon's surroundings can contribute to its identity and the challenge of reaching it.

### 11.3 Progression and accessibility remain open

Some locations may be discoverable before the player has the equipment or knowledge to deal with them. Others may become accessible only after the world changes or the player develops a specific capability.

The design must later decide how much dungeon content is repeatable, how discoveries persist, whether locations can change, and how dungeons contribute to age progression. The generator should not assume that every dungeon is a one-time boss arena or that every dungeon is infinitely repeatable.

---

## 12. Internal detail at multiple scales

### 12.1 The world should reward curiosity at more than one scale

Heartstead's world is intended to have both enormous landscapes and small internal natural spaces. A player might explore a mountain range, descend into a deep cave, then discover a small animal burrow or a cavity inside a tree.

These scales should coexist in one world rather than being treated as unrelated visual tricks.

### 12.2 Selective internal structure

Some objects and habitats should have meaningful internal geometry or space. Examples include burrows, tree hollows, nests, and perhaps selected root systems or geological pockets.

The generator should prioritize internal detail based on gameplay value. It is not a requirement that every natural object be fully hollow, enterable, destructible, and independently simulated.

### 12.3 Do not decide the representation here

The desired player-facing result does not prescribe whether internal spaces are implemented through finer voxels, nested local grids, generated interiors, separate spatial representations, or another approach.

Those are architecture decisions. They must be evaluated against editing, collision, persistence, performance, world generation, and multiplayer requirements.

---

## 13. Coherence, variety, and procedural quality

### 13.1 Generated worlds should feel composed

A world should contain surprising combinations, but it should not feel like unrelated features have been scattered randomly across a map. Large-scale geography, regional identity, resources, ecology, magical phenomena, and points of interest should reinforce one another.

For example, a deep geological formation might influence nearby terrain and ore distribution; a magical anomaly might affect local vegetation and creature behaviour; a natural chasm might expose geological layers and lead into a distinct underground region.

These are examples of relationships the generator could create, not a mandate for a fully coupled physical simulation.

### 13.2 Variation should be meaningful

Different seeds should produce worlds with different geography, regional arrangements, routes, resource locations, and discoveries. The goal is not merely to move identical points of interest to different coordinates.

Variation should change the player's decisions: which route looks attractive, where a useful resource is found, which regions are easy to reach, and where an outpost might be worthwhile.

### 13.3 Avoid repetitive procedural signatures

The generator should be evaluated for repeated shapes, obvious noise patterns, evenly spaced landmarks, repetitive cave layouts, and other artefacts that make the world feel algorithmically assembled.

No specific algorithm is selected by this document. The requirement is that the output should feel varied and intentional at both local and global scales.

### 13.4 Empty space is allowed

The world does not need to place a point of interest, resource deposit, or creature encounter at every interval. Quiet regions create scale and make exceptional discoveries more meaningful.

However, emptiness should be a deliberate part of pacing and geography, not the result of large regions lacking identity or useful interaction.

---

## 14. Conceptual generation responsibilities

This section describes logical responsibilities the generator will need to fulfil. It is not a required execution order or a prescribed algorithm.

### 14.1 Establish the world-wide progression field

The world needs a consistent way to determine its broad progression position relative to the spawn or world centre. This is the basis for distributing age-associated environmental character and content.

The final representation might be geometric distance, irregular regions, a blended field, or a more complex spatial organization. The important property is that the broad progression gradient remains coherent while allowing local exceptions.

### 14.2 Establish large-scale geography

The world needs continents or other large landmasses, oceans and water bodies where applicable, major elevations, basins, mountain systems, and other large-scale structures.

Their placement should interact with the progression field so that geography creates interesting routes through the rings rather than simply being generated independently and painted with age bands afterward.

### 14.3 Establish terrain volume and underground structure

The generator needs to create surface terrain and the solid volume below and above it, including caves, deep spaces, and unusual formations. It must support the intended vertical scale and the relationship between surface and underground environments.

### 14.4 Establish regional environmental conditions and biomes

Climate and other environmental conditions should contribute to biome distribution. Biome placement should account for geography, progression stage, and local variation rather than being selected from distance alone.

### 14.5 Establish geology and resources

Geological structure and regional identity should influence resource placement. Resource distribution should support the progression routes and safeguards described above.

### 14.6 Establish magical influence and anomalies

Magical properties should be distributed through the world in ways that support both subtle early discoveries and increasingly extraordinary outer environments. This can include broad magical gradients as well as local anomalies and concentrated sources.

### 14.7 Establish ecology and points of interest

Wildlife, exceptional creatures, dungeons, ruins, and other discoveries should be placed in ways that make sense for their habitat, region, geography, and progression role.

### 14.8 Validate the resulting world

The generator needs checks for basic viability and for higher-level design constraints. At minimum, validation should eventually cover:

- A viable starting area and access to ordinary early resources.
- Multiple plausible routes into later progression regions.
- Availability of progression-critical resource categories.
- No unintended hard barriers that isolate essential content.
- Coherent transitions between neighbouring regions.
- Valid connections between surface and underground spaces where connections are expected.
- No accidental placement of important structures inside inaccessible or invalid terrain.
- No severe generation defects at world or streaming boundaries.

The exact validation system belongs to technical design, but the world must be judged against these kinds of outcomes.

---

## 15. World scale, seeds, and player-facing generation settings

### 15.1 World size is unresolved

The world must be large enough for the progression rings, meaningful exploration, and the intended sense of geographical distance. The final dimensions, vertical limits, and whether the world is finite, wrapped, or effectively unbounded have not been decided.

These decisions should be made alongside travel speed, progression pacing, multiplayer needs, storage, and the expected length of a world.

### 15.2 Repeatable generation is strongly desirable

A world seed or equivalent reproducible generation identity would be valuable for testing, sharing worlds, debugging, and multiplayer consistency. The exact seed model and how it interacts with version changes and saved modifications remain technical decisions.

The generator should avoid relying on nondeterministic behaviour that produces incompatible worlds for players expected to share the same world.

### 15.3 Settings should expose meaningful world variation

It may be valuable to offer world-generation settings that change the character of a world, such as world size, terrain extremes, region distribution, or the abundance of particular environmental conditions. However, a settings menu should not be designed before the underlying world parameters and their gameplay implications are understood.

No specific list of player-facing settings is committed in this draft.

### 15.4 Preview and inspection tools

During development, the team will benefit from ways to inspect a generated world at several scales: a broad map of progression regions and landmasses, regional terrain previews, vertical cross-sections, and views of underground structure. Such tools would help identify broken routes, poor biome distribution, and repetitive generation.

Whether any of these tools become part of the shipped game is a separate decision. Developer inspection capabilities are a practical requirement for tuning a generator of this complexity, but their implementation belongs in the development-tooling plan.

---

## 16. Technical qualities the world design depends on

This document does not specify the engine architecture, but the intended world places real demands on it. The [Engine Specification](engine_spec.md) now answers the technical ones, and takes precedence over this section where it still calls them open: streaming and saved modifications (sections 9 and 12), borders between chunks (9.1), multiplayer consistency (9.3 and 10), and unusual spaces (2.2).

### 16.1 Large, genuinely three-dimensional terrain

The world representation must be capable of handling significant vertical range, deep underground spaces, large mountains, and unusual spatial environments. A surface-height-only model would not satisfy the intended world.

### 16.2 Streaming and persistent modification

The game is expected to support a large world in which players explore, build, mine, modify terrain, and create persistent infrastructure. The technical design will need to reconcile procedural generation, streaming or loading, and persistence of player modifications.

The exact world size and streaming model remain open.

### 16.3 Stable boundaries between generated regions

Generation must not create visible or functional seams when adjacent chunks, regions, or world sections are generated at different times or loaded independently. This includes terrain, caves, resources, biomes, and other features that cross boundaries.

The appropriate technical unit and boundary strategy are not decided here.

### 16.4 Multiplayer consistency

The game concept has previously included cooperative multiplayer, but the final multiplayer requirements for the new project still need to be confirmed in the Game Specification. If players share a world, generation and persistent world state must be consistent across participants.

This document therefore records consistency as a likely architectural need without declaring a finalized networking model.

### 16.5 Unusual spaces must be evaluated honestly

Floating islands, deep chasms, nested spaces, and potentially non-standard spatial relationships may be expensive or difficult to support in a mutable multiplayer voxel world. They should be investigated as design and architecture questions rather than dismissed or assumed solved.

A visually convincing approximation may be acceptable if it delivers the intended exploration experience and remains compatible with building, editing, navigation, persistence, and multiplayer.

---

## 17. Example player journey through the world

This example illustrates how the world structure and settlement progression should reinforce each other. It is not a fixed sequence of mandatory locations.

### 17.1 Establishing the first home

The player spawns in the central region near several familiar biomes. The surrounding terrain offers wood, stone, water, food opportunities, and a place to build. The player establishes a small home and begins learning the world.

The immediate environment feels relatively ordinary, but occasional discoveries suggest that the world has deeper properties: an unusual mineral, a strange natural formation, a creature that behaves unexpectedly, or a subtle magical feature.

### 17.2 First outward expeditions

As the player develops better tools and basic production, they venture beyond the familiar starting landscape. They encounter new climates, terrain forms, resources, and creatures. Several routes may be available, with different risks and advantages.

The player does not need to visit every biome in the band. They make choices based on what they need, what they have prepared for, and what they discover.

### 17.3 Developing regional capability at home

The player brings new materials back to the original settlement and expands it with new workspaces and production equipment. The home becomes more capable without needing to be abandoned. Remote deposits may justify a mine or transport outpost, but the main production centre can remain at home.

### 17.4 Reaching increasingly strange environments

Later expeditions may involve unstable resources that require field infrastructure, environments altered by magical forces, rare creatures, or large dungeons. The player has to understand the region and prepare appropriately rather than simply carrying a stronger weapon.

### 17.5 The outer world

At the far end of progression, the player may encounter landscapes that are fundamentally unlike the starting world: vast chasms, enormous underground spaces, void-adapted creatures, floating landforms, or places where spatial relationships behave strangely.

By this stage, the settlement has developed machinery and magical infrastructure that allow the player to operate in places that would have been incomprehensible or inaccessible at the beginning. The outer world should feel like a destination earned through exploration and growing capability.

---

## 18. Open questions

The following decisions should be revisited in dedicated design sessions. Leaving them open is intentional.

### Macro structure and world dimensions

- Is the world finite, wrapped, or effectively unbounded? The engine allows up to about 537 million blocks from the centre in each direction, and a smaller border can be set per world. The size Heartstead should use is still open.
- What is the intended playable horizontal extent and vertical range?
- Are there exactly five major rings, or should the five ages map to a more flexible number of spatial bands?
- How wide are the rings, and how quickly does progression difficulty or magical intensity increase with distance?
- Is the progression centre a single spawn point, a broad starting region, or a configurable starting area?
- Can players spawn at different locations in multiplayer, and how does that affect the progression geography?

### Geography and traversal

- What broad landmass model is desired: continents, islands, one large landmass, or a mixture?
- How prominent should oceans and water travel be?
- How should major mountain ranges, deep chasms, and other barriers interact with the radial progression structure?
- What are the intended roles of caves, underground regions, and vertical traversal in the main progression loop?
- How much of the world should be accessible by ordinary traversal before mechanical or magical infrastructure changes travel?

### Biomes and ecology

- What are the final central biomes and their resource opportunities?
- How many distinct biomes or subregions should each progression band contain?
- What makes each biome mechanically distinct beyond visual identity?
- Which environmental properties affect farming, animals, or production?
- How should ordinary wildlife distributions change across progression bands?
- Which natural objects or habitats deserve internal spaces, and which are visual or abstract representations?

### Magic and extraordinary environments

- What is the relationship between magical intensity, corruption, and the age bands?
- Which magical phenomena can occur near the centre, and how rare should they be?
- How are ley lines or other magical power sources distributed?
- What types of spatial anomalies are valuable to the player experience? The engine supports separate spaces joined by portals, and not true non-Euclidean geometry ([Engine Specification](engine_spec.md), section 2.2).
- Should floating islands and other unusual places be physically connected, disconnected, or linked through special traversal rules?
- How should a world communicate that a region has unusual physical rules before the player is endangered by them?

### Resources, creatures, and points of interest

- What resource categories are common, regional, rare, or unique?
- Which resources are mandatory for progression, and what safeguards guarantee alternatives?
- How many exceptional creatures can exist in a world or biome?
- Are rare creatures unique per world, per region, per player, or renewable after a long interval?
- What happens to unique creature rewards when lost, destroyed, or needed by a late-joining multiplayer participant?
- How are dungeons distributed, discovered, revisited, and connected to age progression?
- How much authored content should be used alongside procedural generation?

### Generation and tooling

- Which player-facing world-generation settings are important?
- ~~How should seed identity and generation versioning work?~~ **Decided:** a world keeps the exact generator it was created with, inside its save ([Engine Specification](engine_spec.md), section 12.2).
- What map, cross-section, and inspection tools are needed during development?
- What quality checks should a generated world pass before it is considered playable?

---

## 19. Current direction and confidence

### Established design direction

- The player starts in a relatively familiar, grounded voxel world.
- The spawn is near the centre of a broad radial progression structure.
- The world becomes increasingly magical, corrupted, extreme, and unfamiliar farther from the centre.
- Broad world rings correspond roughly to the game's age progression, with the outermost regions associated with advanced magical engineering.
- The central area should contain a small handful of familiar biomes, perhaps three to five; forests, meadows, and rolling hills are examples.
- Every progression band should contain multiple potential biomes and routes. The design is explicitly not one biome per age.
- The rings are a broad spatial organization, not necessarily perfect circles or hard biome borders.
- The world should have substantial three-dimensional terrain, including large mountains, deep chasms, caves, and underground spaces.
- The far outer world may contain radically unusual environments, including immense vertical pits, void creatures, floating islands, and unusual spatial relationships. These are aspirational examples rather than finalized implementation requirements.
- Magic exists throughout the world from the beginning, but the player's ability to use it deliberately develops over time.
- Magical influence generally becomes more pronounced farther from the centre, while local exceptions are welcome.
- Biomes should have meaningful identities shaped by more than surface appearance.
- Resources should have geographical contexts, but progression should avoid brittle single-location dependencies.
- The world should support rare creatures, magical phenomena, dungeons, and other memorable discoveries.
- Selected small-scale natural spaces, such as animal burrows and tree cavities, should have internal structure.
- The world should support one growing primary settlement, with optional outposts and meaningful resource transport.

### Working interpretations

- The five ages will likely map to five broad progression bands, but exact count, geometry, width, and age boundaries remain adjustable.
- The progression bands will likely be irregular and shaped by landmasses, terrain, and traversal routes.
- The world will likely combine a broad outward magical gradient with local anomalies and exceptions.
- Some progression resources will need multiple viable sources or alternative acquisition routes.
- A conceptual generation process will need to coordinate progression geography, landforms, terrain volume, biomes, geology, resources, magic, ecology, and points of interest. The actual dependency graph and execution order remain technical decisions.

### Explicitly unresolved

- World dimensions, vertical limits, finite or infinite structure, and map topology.
- Exact ring count, layout, and relation to age transitions.
- Final biome list and biome distribution rules.
- Exact climate, hydrology, geology, and ecological simulation depth.
- Exact distribution and mechanics of magical influence and corruption.
- The implementation and gameplay rules for non-standard spatial environments.
- Unique creature frequency and reward guarantees.
- Dungeon content, placement, and progression role.
- The representation of small-scale internal habitats.
- The world-generation algorithm. The chunk model, storage model, and generation contract are decided in the [Engine Specification](engine_spec.md), sections 2, 3, 9, and 12.

---

## 20. What this document does not decide

This specification intentionally does not settle:

- The terrain-generation algorithm or mathematical representation.
- The use of noise, cellular methods, simulation, handcrafted masks, tectonic models, or combinations thereof.
- Chunk dimensions, voxel dimensions, vertical storage, or world-coordinate types.
- Rendering, meshing, collision, physics, or LOD implementation.
- The exact world data model or how terrain, objects, habitats, and entities are represented.
- The storage and persistence format for generated terrain and player edits.
- The networking and authority model.
- The exact biome roster, resource tables, creature rosters, or dungeon catalogue.
- The full progression recipes or age-unlock conditions.

These are decided in the [Engine Specification](engine_spec.md) where they concern the engine, and in later design documents where they concern the game. The purpose of this specification is to ensure those decisions are made in service of a clear world and player experience.

---

## 21. Guiding test

A generated Heartstead world should pass this high-level test:

> A player can establish a believable home in a familiar landscape, gradually discover that the world is stranger and deeper than it first appeared, choose among multiple routes into increasingly extraordinary regions, bring meaningful discoveries back to their growing settlement, and eventually reach places whose geography and natural rules feel almost alien — without the world becoming a collection of arbitrary biome tiles or forcing the player to abandon their home.

If a generation feature does not contribute to that experience, it should justify its complexity carefully.
