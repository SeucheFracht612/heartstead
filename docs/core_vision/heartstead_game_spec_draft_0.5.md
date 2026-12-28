# Heartstead — Game Specification

**Status:** Working draft 0.5  
**Purpose:** Establish the game's identity, intended player experience, and major gameplay pillars before specifying the engine architecture.  
**Authority:** This document records the current design direction from discussion. It is not a claim that the listed systems are implemented or that every open question has been decided. Technical questions are settled by the [Engine Specification](engine_spec.md).

> **The world provides the challenges and possibilities. Your settlement turns your discoveries into lasting capabilities.**

---

## 1. Game identity

Heartstead is an exploration-driven voxel survival adventure that gradually evolves into a complex settlement, manufacturing, and engineering game.

The player begins in a relatively familiar, grounded voxel world. They gather basic resources, make primitive tools, find food, build shelter, and establish a first home. Over time, that home develops into a settlement with specialized rooms, workshops, production areas, storage, and increasingly sophisticated machines.

Progression is not primarily a sequence of abstract research unlocks. New capabilities emerge from discovering materials and knowledge in the world, bringing them home, and developing the practical infrastructure needed to process and use them. New materials enable new tools, building blocks, machines, and ways to interact with the world. Those capabilities in turn make more distant or difficult regions accessible.

The game combines two mutually reinforcing forms of progression:

- **Horizontal progression — exploration:** discovering regions, resources, materials, creatures, environmental challenges, and alternative ways to overcome them.
- **Vertical progression — settlement development:** expanding the home, improving rooms and production, developing material-processing capabilities, building machines, and creating infrastructure that multiplies what the player can accomplish.

These are not separate modes. Exploration feeds the settlement; the settlement enables more ambitious exploration. The things discovered in the world become tangible capabilities back at home.

### 1.1 Short description

A useful shorthand for the intended experience is **Minecraft meets Vintage Story meets Valheim, evolving into Factorio and Create** — with Hytale also among the references for the broader world and adventure experience.

These are inspirations, not feature checklists. Heartstead should develop its own identity rather than reproduce the exact systems, pacing, or content of any one reference.

---

## 2. Design pillars

The following pillars describe the current intended identity of the game.

### 2.1 A familiar beginning and an extraordinary journey

The opening should be immediately understandable. The player starts in a relatively ordinary, recognizable voxel environment and can begin doing useful things without first learning a complicated technology system.

The first hours should revolve around familiar survival and building activities: gathering wood and stone, making basic tools, finding or producing food, establishing shelter, and beginning a small farm or workshop.

The world should gradually reveal greater depth and variety. The game can become fantastical and technologically elaborate without making the starting experience feel alien or overwhelming.

### 2.2 Exploration creates meaningful progression

The world is not just a source of scenery or an endless supply of generic resources. Discovering and reaching new regions should expose the player to new materials, production opportunities, environmental conditions, and challenges.

Exploration should feel like an adventure: the player prepares, travels away from home, encounters unfamiliar conditions, finds valuable things, and brings discoveries back to the settlement.

New regions should not simply be higher-level versions of old ones. They should present different problems and invite different approaches. A region's identity should come from more than stronger enemies or larger resource quantities.

### 2.3 The settlement is a real place, not a collection of menus

The player's home should develop into a functional place with distinct spaces and infrastructure.

Rooms matter. Different activities, stations, or production processes can have different environmental and spatial requirements. A room is therefore more than decoration or a convenient bonus radius: its construction and condition should matter to what can happen inside it.

Workshops, storage, production areas, and other specialized spaces should become legible parts of the settlement. The player should be able to understand the purpose of the settlement by looking at it and moving through it.

The exact room categories, metrics, and requirements remain to be designed.

### 2.4 Crafting and production happen in the world

Important crafting and industrial processes should be represented by things that physically exist in the world: work areas, stations, furnaces, machines, transport infrastructure, and their outputs.

The player should interact with materials and machinery rather than treating every recipe as a button in a universal crafting menu. Processes may depend on such things as material quantities, ratios, temperatures, timing, tools, room conditions, or machine configuration where those dependencies create interesting gameplay.

This does not mean every trivial action needs a detailed minigame. Physical interaction and simulation should be used where they create meaningful decisions, a satisfying activity, or a visible result.

### 2.5 Complexity grows through capability, not arbitrary busywork

The game should become more sophisticated as the settlement develops. New ages introduce genuinely new production methods and forms of infrastructure, not merely longer ingredient lists.

Automation should reduce repetitive work and make larger operations possible. It should not remove the need to understand, design, or maintain the production system. The player's growing capabilities should create interesting new opportunities and problems to solve.

### 2.6 A world with depth and internal structure

The world should feel like a three-dimensional place rather than a thin terrain surface with decorative objects placed on top.

Large-scale landscapes should have convincing volume: substantial mountains, deep pits, caves, underground spaces, and meaningful vertical geography. At smaller scales, selected natural objects and habitats should also have internal structure. For example, a small animal's burrow could extend beneath the surface, and a woodpecker could inhabit a cavity within a tree rather than existing only as an exterior decoration.

The intended result is a world that rewards curiosity at multiple scales.


### 2.7 One growing home settlement

The default settlement fantasy is to develop **one primary home settlement** over the course of the game. It begins modestly — perhaps with a house, a shed, a cellar, a small farm, and an animal pen — and grows as new capabilities create new needs.

Progression should be visible in the physical expansion of this place. The player may add a smithy when metalworking becomes important, then larger furnaces and specialized workshops when advanced metallurgy becomes possible, and eventually substantial mechanical or magical infrastructure. Earlier buildings and spaces should remain part of the lived-in settlement rather than becoming disposable starter-tier structures.

The game should not force players to establish and maintain several independent settlements just to access ordinary progression or produce basic goods. Remote outposts, mines, resource camps, farms, stations, and other satellite facilities are welcome as optional tools for convenience, efficiency, specialization, or roleplay. They should extend the main settlement, not replace it as the mandatory centre of progression.

### 2.8 A magical world worth exploring

Heartstead's world should be genuinely magical, mysterious, and full of things worth seeking out. Its opening can be relatively familiar and grounded, but the wider world should gradually reveal phenomena, creatures, places, materials, and dangers that feel extraordinary. Magic exists in the world from the beginning; it is not invented or introduced only when the player reaches the final age. What develops over time is the player's ability to understand, manipulate, store, direct, and apply it deliberately.

The player should initially encounter magic more as a property of the world than as a fully available personal power. Meaningful practical use should emerge gradually as the player gains the knowledge, rare materials, workstations, tools, and infrastructure needed to handle it. The fifth age can therefore represent mature magical engineering without implying that magic itself was absent in earlier ages.

Exploration should include discoveries that are rare, memorable, and capable of meaningfully changing what a player can do. Examples raised so far include:

- **Dangerous magical resources:** an ore or other material that is unstable and may explode if extracted without first establishing a suitable magical stabilization field. Obtaining it is therefore an expedition and preparation problem, not simply a mining-speed check.
- **Exceptional creatures:** rare, distinctive monsters that exist as part of the world rather than appearing only as conventional arena bosses. One possibility is a creature that appears only once in a given biome or world, making its discovery and defeat a memorable event. Such creatures could yield exceptionally rare materials with important uses. The exact spawning and uniqueness rules remain open.
- **Creature-derived materials:** valuable monster parts may need to be harvested and processed through dedicated methods. For example, late-game magical inscription might require special inks made from rare creature-derived ingredients. Hunting, extraction, preservation, refining, and crafting could form a production chain of their own.
- **Dungeons and extraordinary places:** the world may contain substantial dungeons and other unusual locations to discover and explore. Some could become accessible or appear as the player reaches later stages, creating fresh reasons to venture out even after the initial regions have been explored.

These examples are not a finalized content list. They establish the desired character of exploration: the world should contain singular discoveries and strange systems that invite curiosity, preparation, experimentation, and stories worth remembering. Rare rewards should be consequential, but the design must avoid making one unrepeatable drop a frustrating single point of failure for essential progression or multiplayer groups.

### 2.9 Magic is a craft and an infrastructure discipline

Magic should be treated as something the player learns to work with through physical processes, tools, materials, and constructed systems. It should not be reduced to selecting an enchantment from a menu or placing a generic book on an object. Magical effects should have an understandable process behind them, and substantial effects should demand proportionate preparation and infrastructure.

Some magical applications can be relatively modest and practical. One example is enchanting a backpack to reduce the weight of the items stored inside it. This would affect the burden of carried contents rather than simply adding more inventory slots: it is a distinct utility effect with a tangible gameplay consequence.

More involved magic should require dedicated workspaces and deliberate player interaction. Inscribing an item or object might involve preparing the surface and materials at a workstation, manually carving or applying a rune, and then stabilizing the inscription. The exact sequence and number of stages are not fixed, but the intended experience is a physical craft with multiple meaningful steps, not an instant recipe result.

Large magical constructions should scale up into engineering projects. A late-game teleportation platform, for example, could be a multi-block structure requiring many specialized ingredients, stabilization frames, and a reliable supply of magical power. Each teleport may consume or otherwise require a continuing supply of that power; constructing the platform alone should not make transport permanently free. Such a structure should feel like a major settlement and logistics project.

Magic must also come from somewhere. Possible approaches include drawing power from natural ley lines, capturing it in constructed artifacts, or storing it in dedicated devices for later use. These are candidate directions rather than settled rules. Whatever form the system takes, sourcing, collecting, storing, stabilizing, and supplying magical power should create tangible design and logistical decisions. The source, storage model, transmission rules, and exact costs remain open.

This approach does not rule out personal magical abilities, but the examples established so far emphasize applied, crafted, and engineered magic. Whether players also learn to perform magic directly, and how that would relate to tools and infrastructure, remains unresolved.

### 2.10 Environmental variety should create advantages, not permanent chores

Different biomes should offer different environmental conditions and opportunities. A crop may grow faster or more reliably in a suitable climate; a resource may be easier to obtain near its natural source; a particular outpost may be an efficient place to process or stage materials.

However, the game should be careful about hard-locking ordinary production to a distant biome. The player should generally be able to bring resources and knowledge home and continue developing their main settlement. Where a plant or process genuinely depends on environmental conditions, later capabilities may let the player recreate those conditions at home — for example, a magical greenhouse that provides the climate needed to grow crops from otherwise unsuitable regions.

The goal is not to erase geographic differences or make every location equally good. It is to preserve the value of geography without turning it into a recurring obligation to maintain multiple mandatory bases.

---

## 3. The central gameplay loop

The intended loop is a cycle between the home settlement and the wider world:

1. **Establish and improve a home.** Gather basic resources, make tools, build shelter, secure food, and create the first useful workspaces.
2. **Identify a new need or opportunity.** A desired material, tool, building capability, or production method gives the player a reason to venture farther.
3. **Prepare an expedition.** Bring suitable tools, supplies, equipment, and transport for the destination and its particular challenges.
4. **Explore and overcome regional challenges.** Discover resources and knowledge, learn how the environment works, and choose how to deal with its obstacles.
5. **Bring discoveries home.** Valuable materials and findings become part of the settlement's stock, knowledge, and future production options.
6. **Develop the required production capability.** Build or improve rooms, stations, furnaces, machines, and other infrastructure needed to turn discoveries into useful outputs.
7. **Create new capabilities.** Produce better equipment, new building materials, advanced components, or infrastructure that opens further possibilities.
8. **Repeat at a larger scale.** The settlement becomes more capable, expeditions reach farther, and production becomes more sophisticated and interconnected.

The loop should remain recognizable from the first stone tools to the later mechanical and magical stages. Its scale and available tools change, but the relationship between discovery, processing, and capability remains central.

---

## 4. Age-based progression

The current concept contains five broad ages. They are intended as major stages in what the player can practically accomplish, rather than as a conventional list of technology unlocks.

The names are provisional. The descriptions below capture the currently stated direction, not a complete progression design.

### Age I — Primitive / Stone

The starting experience. The player gathers basic natural resources, makes primitive tools, establishes shelter, finds or produces food, and begins shaping a home.

The starting environment should be relatively familiar and grounded. Early construction and crafting should be accessible, while still introducing the principle that materials and physical processes matter.

### Age II — Copper

Copper becomes an important new material and expands the player's toolmaking and production capabilities.

The player begins to move beyond the simplest stone-and-wood foundation. The exact copper extraction, smelting, forming, and progression systems remain open.

### Age III — Advanced Metallurgy

The player gains the ability to work with multiple metals and create alloys, including bronze and other material combinations.

Material transformation becomes more demanding and controlled. For example, producing an alloy may require particular ingredient ratios and a sufficiently high or carefully controlled temperature. Furnaces and other in-world production equipment become central to achieving reliable results.

This age should represent a qualitative increase in the player's ability to control material properties and production, rather than simply making stronger versions of existing tools.

### Age IV — Mechanical

The player develops sophisticated mechanical infrastructure and large-scale production capabilities.

An example of the intended scale is the ability to build railways and trains, laying track through the world and connecting distant locations. Mechanical systems should make it possible to move materials and coordinate production at a scale that would be impractical through manual transport alone.

The exact machinery, power transmission, automation depth, and logistical systems remain open.

### Age V — Advanced Magical Engineering

The fifth age represents the point at which the player can apply magic in sophisticated, reliable, and large-scale ways. It is not the point at which magic first exists: magic is present in the world from the beginning, but the player gradually develops the means to use it deliberately.

The player can create and stabilize complex inscriptions, build substantial magical devices, and construct infrastructure such as teleportation platforms. These capabilities should depend on specialized materials, physical workstations, multi-stage processes, and a dependable source of magical power. The exact limits, costs, rules, and relationship between magic and mechanical technology remain to be designed.

### 4.1 What an age should mean

An age should mark a meaningful change in the player's available methods and capabilities. It should affect what they can make, how they make it, what infrastructure they can build, and which new opportunities become practical.

An age should not merely mean:

- larger numerical values;
- stronger enemies with proportionally stronger equipment;
- another set of materials that are processed in exactly the same way;
- a longer linear crafting recipe;
- an abstract research point threshold disconnected from the world.

The progression should be visible in the settlement and its production infrastructure.

---

## 5. Exploration, regions, and progression routes

The exploration loop takes inspiration particularly from Valheim: the player ventures into distinct regions, faces their particular challenges, discovers materials and opportunities, and returns home with things that enable further development.

### 5.1 The world becomes stranger in broad rings

The world should have a broad radial progression structure centered on the initial spawn area. The starting settlement and the surrounding central region sit in a relatively familiar, grounded world. As the player travels farther from this center, they move through increasingly extraordinary regions. Broad world rings should roughly correspond to the game's progression stages and ages, so geographical distance becomes one of the ways the player experiences the world's growing scale and strangeness.

The central ring should contain a small handful of recognizably natural, relatively realistic biomes — perhaps three to five, such as forests, meadows, and rolling hills. These are illustrative starting-region examples, not a finalized biome list. The outer rings should become progressively more extreme, magical, and in some areas corrupted or fundamentally unfamiliar. This should be a qualitative transformation of the world, not just a sequence of colder, hotter, or more hostile versions of ordinary biomes.

At the far end of progression, regions may challenge the player's expectations of what a landscape or place can be. Aspirational examples include enormous chasms extending perhaps a thousand blocks downward, places inhabited by void creatures, and floating islands or other environments in which spatial relationships do not behave in an ordinary, continuous way. These examples communicate the intended degree of wonder and strangeness; they are not yet literal world-generation requirements or settled mechanics.

The rings should give the world a legible large-scale structure: the player begins in a place that feels understandable, then deliberately ventures farther into a world that becomes less familiar and more demanding. The structure should still allow variety and discovery within each band. It should not collapse into one biome per age, nor imply that every location at a given distance is identical or equally accessible.

The exact geometry remains open. “Rings” describes the broad progression and spatial organization; it does not yet require perfect mathematical circles, uniform radial bands, or a particular map shape. The world-generation design must decide how the structure works with continents, oceans, terrain, caves, procedural variation, and alternative routes.

### 5.2 Multiple regions per progression stage

The intended structure is not one biome per age. Each broad progression stage should have access to several relevant biomes or regions — perhaps three, four, five, or another number determined by the design.

These regions should have distinct characteristics and challenges. They should encourage different preparations, equipment, strategies, and approaches to obtaining what the player needs.

### 5.3 Choice rather than a mandatory checklist

A current design possibility is that the player should not need to visit every region in a progression group. They might need to explore and succeed in only a subset — for example, three out of five — to acquire the capabilities needed to advance.

This is a proposal to preserve meaningful route choice, not a finalized rule.

For this to work, progression cannot depend on one irreplaceable resource being available in exactly one mandatory region. Alternative routes must provide viable ways forward. The routes may differ in difficulty, logistics, risks, efficiency, or the capabilities they emphasize; they should not feel like interchangeable reskins.

### 5.4 Regional challenges should be systemic

A region's challenge should ideally emerge from its actual conditions and resources, not just from assigning it a higher difficulty number. Possible dimensions to consider include climate, terrain, traversal, visibility, hazards, resource accessibility, hostile life, and the practical difficulty of transporting materials home.

These are design dimensions to explore, not a finalized biome list.

### 5.5 Returning home should matter

Expeditions should create a meaningful connection to the home settlement. The player should have reasons to transport resources back, expand storage, improve transport, establish routes or outposts, and adapt production to newly discovered materials.

The railway example in Age IV is one expression of this relationship: infrastructure changes how the player interacts with geography and makes previously expensive logistical connections practical. It may make remote outposts more attractive, but should not make a network of fully independent settlements compulsory.

---

## 6. Rooms, workspaces, and in-world production

The settlement should gradually develop from a basic shelter into a collection of useful spaces and production infrastructure.

### 6.1 Rooms have functional requirements

Different activities or processes may require different room conditions. These requirements should be grounded in the fiction and the process being performed. Room construction and condition should create understandable choices for the player.

The exact requirements are not yet specified. The design should avoid turning rooms into arbitrary checklists of decorative blocks. Requirements should make spatial and architectural sense and should produce interesting trade-offs.

### 6.2 The settlement grows by accretion

The intended long-term shape is one large, evolving settlement rather than a chain of mandatory independent bases.

Its growth should feel organic and cumulative. The player begins with a small domestic core: a house, a shed, a cellar, perhaps a first plot of crops and a simple animal pen. New production requirements then give reasons to expand outward or upward: a smithy, dedicated storage, larger barns, specialized workshops, increasingly capable furnaces, mechanical halls, railway facilities, and eventually magical rooms or structures.

This should create a visible history of the player's progress. New facilities are added because the settlement has developed new needs and capabilities. The player should not be routinely asked to abandon the old home and rebuild the same infrastructure elsewhere just because the next biome or age has arrived.

The exact spatial organization is not prescribed. Players may create districts, courtyards, industrial areas, farms, underground spaces, vertical structures, or a more dispersed village. The important point is that these can remain parts of one coherent home settlement.

### 6.3 Outposts are optional extensions

Outposts can be useful and should be supported. A remote mine, logging camp, small farm, expedition shelter, railway depot, or resource-processing site may reduce transport costs or make remote work more convenient. A player who enjoys building a network of settlements should be able to do so.

But the game should not require a second or third fully functioning settlement simply to grow ordinary crops, satisfy basic production chains, or unlock the next age. A player who prefers to concentrate their effort in one main settlement should remain viable throughout the game.

Geographically fixed extraction is compatible with this principle: ore still needs to be mined where it exists, for example. The intended freedom is that the player can transport the resulting material home and integrate it into the main settlement's production, rather than being forced to build and maintain a complete remote industrial economy.

### 6.4 Environmental adaptation and bringing the world home

Biomes should retain meaningful environmental identities. Local conditions can give regional farms, species, or processes natural advantages. The design should prefer meaningful gradients and trade-offs over absolute prohibitions wherever reasonable.

A crop from a cold region might grow slowly or unreliably in a warm starting biome, while a suitable greenhouse, climate-control system, soil treatment, or later magical infrastructure could reproduce the conditions it needs. The magical greenhouse is a representative example of a broader progression pattern: players first encounter a limitation in the world, then develop the capability to overcome or recreate the relevant condition at home.

This should not mean every environmental challenge can be bypassed immediately or cheaply. The point is to make adaptation a satisfying progression path rather than making permanent relocation the only answer.

### 6.5 Stations and machines occupy the world

Production equipment should be physically placed and spatially integrated into the settlement. Its position, access, layout, connections, and environment may matter depending on the machine and process.

The player should be able to see production taking place and understand how materials move through a workshop or factory.

### 6.6 Material processing should have meaningful constraints

Advanced production may depend on real process variables represented in understandable gameplay terms. The alloying example illustrates the intended direction:

- the desired metal or alloy determines the required ingredients;
- ingredient quantities or ratios matter;
- the process requires a particular temperature range or heat profile;
- the player needs appropriate in-world equipment to achieve those conditions;
- the resulting material enables new tools, parts, building blocks, or machines.

This is an example of a desired design pattern, not a final specification of metallurgy.

### 6.7 Automation should grow naturally from the world

The Factorio and Create references point toward production systems made of machines that exist and interact in the world. Automation should emerge as the player gains the ability to build and connect more sophisticated equipment.

A central progression principle is that **a task that is laborious or manual early in the game should become automatable at scale later**. The player should gradually replace repetitive personal effort with infrastructure, machinery, and time. This is not simply a convenience option: it is a major expression of technological progress.

For example, the first quantities of a metal such as steel might be difficult and time-consuming to produce, but later the player may need large amounts of that same material for rails, machines, and structural components. The answer should be to develop furnaces, material handling, power, transport, and production lines that can make it in bulk — not to repeat the original manual process hundreds of times. Early materials and processes can remain relevant as the scale of demand changes.

Automation does not mean every activity should become hands-off. Some high-value, bespoke activities — such as crafting a particularly important weapon or completing a specialized magical inscription — may remain deliberately involved and skillful. The distinction should be based on the nature of the activity: repetitive throughput should be automatable, while exceptional, personal, or precision work can retain meaningful direct interaction.

A useful working model is:

- **Early:** the player personally gathers, prepares, combines, and processes many things. Production volumes are small.
- **Middle:** dedicated stations and specialized machines reduce manual steps and improve reliability or throughput.
- **Late:** interconnected machinery automates entire production chains, allowing the player to supply large projects and infrastructure.
- **At every stage:** the player still makes meaningful decisions about design, setup, inputs, layout, quality, and what to produce.

This is a progression ladder inspired by Factorio, expressed through Heartstead's physical in-world machines and settlement spaces. It should not turn every task into a factory puzzle, nor should it erase tactile crafting where that interaction is the point. The exact balance between direct player interaction, station processes, mechanical automation, and large production networks remains open.

### 6.8 Magic is worked, supplied, and engineered

Magical effects should arise from processes and systems that exist in the world. The player should work with magic through materials, workstations, tools, constructed devices, and sources of magical power rather than relying on a universal enchantment interface.

The intended interaction can range from a relatively small utility enchantment to a major piece of infrastructure:

- **Practical enchantments:** an enchantment might reduce the weight of items stored inside a backpack. This is different from increasing the backpack's number of slots; it changes the weight burden of its contents.
- **Manual inscription:** applying a rune to equipment or another object should be a physical process performed at an appropriate workstation. It may involve preparing materials, manually inscribing the rune, and stabilizing the finished effect. High-value or bespoke inscriptions can remain deliberately hands-on even when other production chains become automated.
- **Large magical structures:** a teleportation platform is an example of a late-game, multi-block construction. It could require numerous specialized components, stabilization frames, and a continuing supply of magical power for each use. Its construction and operation should create meaningful material, spatial, and logistical demands.
- **Magical power infrastructure:** the player needs a way to obtain and manage the power that magical devices use. Tapping natural ley lines and building artifacts or devices that store power are possible approaches, not final decisions. Generating, collecting, storing, transmitting, and supplying power may each create their own constraints and infrastructure.

Magic should fit into the wider progression from manual work to capable infrastructure, but not every magical activity needs to become an automated factory line. Repetitive support processes may be candidates for automation; individual, precision-based inscriptions may retain direct player involvement. The exact boundary is unresolved.

---

## 7. World scale and multi-scale detail

The intended world has meaningful structure at both large and small scales.

### 7.1 Large-scale three-dimensional geography

The world should support substantial vertical features and fully three-dimensional terrain. Examples include very large mountains, deep pits, extensive caves, and underground spaces that have meaningful volume.

The original project explored cubic chunk architecture and 64-bit world coordinates to support this kind of world. Those are historical technical decisions to reconsider in the new architecture specification; this game document records the world-scale requirement, not a binding implementation choice.

### 7.2 Small-scale natural structure

The world should also support details that are smaller than the normal terrain scale. The intended examples include:

- animal burrows that extend below the surface rather than being a decorative hole;
- birds such as woodpeckers living inside cavities in trees;
- other small habitats or natural structures with internal spaces and features.

The exact term and representation — sub-voxels, microvoxels, nested local grids, procedural interiors, or another technique — are not decided here.

### 7.3 A multi-scale world, not universal maximum detail

The design goal is not necessarily to represent every object at the smallest possible voxel scale. It is to make the world feel internally coherent and reward close inspection where that detail matters.

The architecture should eventually distinguish the needs of large-scale terrain, ordinary world objects, and selected small-scale habitats. The representation is decided in the [Engine Specification](engine_spec.md), section 3: ordinary voxels, any of which can be refined into a `16 x 16 x 16` microvoxel grid.

### 7.4 Places where space itself behaves strangely

The outer world should be allowed to contain places that challenge ordinary expectations of spatial continuity and geometry. Floating islands that do not appear to obey normal spatial relationships are one example. This is part of the desired late-game sense of wonder: the player is not merely travelling through increasingly extreme conventional terrain, but may eventually encounter places whose structure feels magical or alien.

This is a world-design aspiration, not a decision about a specific non-Euclidean geometry system. It remains open whether such places should be implemented through genuinely unusual spatial topology, carefully designed transitions and illusions, local rule changes, or another technique. The player-facing result matters first; the technical approach must be evaluated later for navigation, building, physics, world editing, persistence, and multiplayer consistency.

---

## 8. Inspirations and their intended roles

The reference games describe different parts of the intended experience. They should guide design discussions without becoming requirements to copy every feature.

| Reference | Intended inspiration |
|---|---|
| Minecraft | An accessible voxel world, immediate interaction with terrain and materials, and freedom to build. |
| Vintage Story | Grounded survival and material progression, meaningful rooms and workspaces, and tactile in-world crafting and processing. |
| Valheim | An exploration-led adventure loop built around distinct regions, preparation, discovery, and bringing rewards home. |
| Hytale | One of the references for a richer world and adventure experience; the exact design contribution still needs to be articulated. |
| Factorio | Interconnected production chains, automation, and the satisfaction of scaling up manufacturing. |
| Create | Physical, spatially integrated machinery and visible mechanisms that exist in the world. |

The intended combination is more important than any individual reference: an approachable voxel beginning, an adventurous world, tactile production, and a settlement that develops into a sophisticated physical system.

---

## 9. Design principles to preserve

The following principles are derived from the current discussion and should guide future feature design:

1. **Discovery must lead to capability.** Exploration should produce things the player can meaningfully use, learn, build, or process at home.
2. **The settlement must remain tangible.** Important production and infrastructure should exist in the world, not only in menus.
3. **New ages must change methods.** Progression should introduce new forms of interaction and production, not only stronger statistics.
4. **Regions must offer different problems and approaches.** Biome progression should create choices rather than a mandatory tour of identical resource tiers.
5. **The world must have meaningful volume.** Both large-scale geography and selected small-scale natural spaces should be part of the world model.
6. **Complexity must earn its place.** Detailed simulation is valuable when it creates understandable decisions, visible results, or meaningful possibilities. Detail for its own sake is not a goal.
7. **Automation should expand agency.** It should reduce repetitive labour and enable larger systems while preserving the player's role in designing and operating the settlement.
8. **One home should be enough.** Players should be able to develop one primary settlement throughout the game. Outposts are optional extensions, not mandatory parallel economies.
9. **Geography should offer advantages, not impose permanent chores.** Different climates and regions should matter, but players should have ways to transport resources home and eventually recreate useful environmental conditions at their main settlement.
10. **Progression should accumulate in the world.** New ages should add to the player's existing home and infrastructure instead of routinely invalidating or replacing it.
11. **The world should reward curiosity with extraordinary discoveries.** Rare creatures, magical resources, dungeons, and unusual phenomena should make exploration memorable and give players reasons to investigate beyond the next required resource.
12. **Automation should turn effort into infrastructure.** Repetitive early-game work should become scalable through later machinery, while bespoke and high-value activities may remain hands-on.
13. **The world should grow stranger with distance from its familiar center.** Its broad rings should make exploration feel like a journey from a grounded home region toward increasingly magical, corrupted, extreme, and ultimately reality-bending places.

---

## 10. Explicitly unresolved design questions

These topics must not be silently treated as decided. They should be explored in future design sessions and either resolved or deliberately deferred.

### Game structure and player experience

- ~~Is cooperative multiplayer still a core requirement, and what player count should the game target?~~ **Decided:** yes, up to 8 players ([Engine Specification](engine_spec.md), section 14).
- Is solo play expected to offer the same full experience?
- What is the intended balance between survival pressure, adventure, building, and engineering?
- What are the consequences of player death, equipment loss, and expedition failure?
- Is there a defined endgame, or should the world support open-ended settlement development?
- How magical and fantastical should the world become, and how early should extraordinary phenomena appear?
- Which discoveries should be one-off world events, renewable encounters, or rare recurring phenomena?
- Can unique creatures be defeated only once per world, once per biome, or once per player/group? What happens if a rare drop is lost or a player joins later?
- How should monster-derived materials be harvested, preserved, and processed? Which are ingredients for magical inks, inscriptions, or other systems?
- How are dungeons generated, discovered, revisited, and integrated with age progression?

### Ages and progression

- What are the final names and boundaries of the five ages?
- What precisely must a player accomplish to advance between ages?
- Are ages strictly sequential, or can some capabilities be developed in parallel?
- How many regions should exist per progression stage, and how many should a player need to visit?
- What prevents an optional route from making an essential material or capability inaccessible?
- Do different routes converge on shared capabilities, or can they produce genuinely different long-term specializations?

### Exploration and world structure

- What are the starting biomes and the intended tone of the starting world?
- How are regions distributed and connected across the world?
- How many broad world rings should there be, and how closely should their boundaries correspond to age transitions?
- Should the rings be roughly concentric around the spawn, irregular bands shaped by continents and oceans, or a looser progression gradient with multiple routes?
- How should progression distance interact with world size, exploration freedom, shortcuts, and late-game transportation?
- What makes each region challenging beyond combat difficulty?
- How important are caves, underground regions, oceans, and vertical traversal?
- Which outer regions should feature corrupted or radically unfamiliar environments, and how should their challenges differ from ordinary biome hazards?
- What outpost types are useful, and what should make them worthwhile without making them mandatory?
- Which resources must be extracted at fixed locations, and which production stages should be practical at the main settlement?
- How should transport costs and distance create meaningful choices without forcing multiple full settlements?

### Settlement and production

- Which room types exist, and what properties determine whether a room is suitable?
- Which processes require dedicated rooms, and which can happen outdoors or in simpler workspaces?
- How should environmental requirements (temperature, humidity, season, soil, light, etc.) work, and which can later be recreated through infrastructure?
- How should the main settlement's footprint and districts evolve as the player adds farms, animals, workshops, heavy industry, rail facilities, and magical structures?
- Which activities should remain deliberately hands-on even in late game, and which should become automatable?
- How does the automation ladder evolve from manual early production to high-throughput late-game factories?
- How much physical interaction should individual crafting processes require?
- Which production stages are manual, station-based, or fully automated?
- What mechanical systems, power sources, and transport networks are in scope for the mechanical age?
- How do magical systems interact with mechanical production and infrastructure?
- What is the first point in progression at which players can deliberately use magic, and which modest utility applications are available before advanced magical engineering?
- Is magic exclusively an applied craft and infrastructure discipline, or can players also perform personal magical abilities directly?
- What are the sources of magical power? Are ley lines, stored artifacts, and other sources complementary, mutually exclusive, or suited to different scales of use?
- How is magical power captured, stored, stabilized, transmitted, and consumed? Does each device have a continuous draw, a per-use cost, or both?
- Which parts of magical production can be automated, and which should remain manual or precision-based?

### World scale and detail

- ~~What is the normal terrain voxel scale?~~ **Decided:** 1 metre, with optional 6.25 cm microvoxels ([Engine Specification](engine_spec.md), sections 2 and 3).
- Which objects or habitats need sub-voxel or nested interior detail?
- Can players enter and modify these small-scale spaces, or are some primarily ecological simulation spaces?
- How should small-scale spaces interact with ordinary terrain edits, physics, persistence, and multiplayer?
- What is the intended world size and vertical range?
- How should extraordinary spatial environments — such as floating islands with unusual spatial relationships — work from the player's perspective?
- Can unusual spatial structures be built in, traversed, edited, and shared in multiplayer, and what technical compromises would be acceptable to support them?

---

## 11. Relationship to the old project

The previous Heartstead repository is useful historical material, but it is not automatically authoritative for the new design.

In particular:

- The old project's C++23 language and build-system decision is not carried forward. The current direction is to use **Rust**, with the new technical architecture to be designed separately.
- The previous engine/game/mod separation is a useful concept to evaluate and likely preserve in some form, but its exact boundaries are not yet re-approved.
- The old distinctions between terrain voxels, build pieces, assemblies, workpieces, entities, items, cargo, rooms, networks, and processes are historical design candidates. They should be assessed against this game's requirements rather than copied blindly.
- Old implementation status, performance results, and subsystem designs describe the previous codebase. They do not establish that the new project should retain the same implementation.

The new Game Specification defines desired player-facing capabilities. A separate Engine & Architecture Specification will define how those capabilities should be supported. A Project Status document will describe what has actually been implemented and verified.

---

## 12. Current decisions and confidence

### Confirmed direction from the current discussion

- Heartstead combines a familiar voxel survival beginning with exploration-led adventure and increasingly sophisticated settlement engineering.
- The opening includes basic resource gathering, stone tools, shelter, and potentially early agriculture.
- The settlement develops through functional rooms, workspaces, in-world stations, and physical machines.
- The game has a five-age concept in this order: primitive/stone, copper, advanced metallurgy, mechanical, magical.
- Advanced metallurgy should involve meaningful process constraints such as ingredient ratios and temperature.
- The mechanical stage should enable major infrastructure such as trains and railways.
- Magic exists in the world from the beginning, while the player's ability to use it deliberately develops over time.
- The magical age should represent advanced magical engineering rather than the first appearance of magic.
- Practical magic should be a physical craft and infrastructure discipline: examples include utility enchantments, manually inscribed and stabilized runes, and large multi-block magical structures.
- Powerful magical devices should require a tangible source and supply of magical power. Ley lines and artifacts that store power are candidate approaches, not settled mechanics.
- An illustrative late-game teleportation platform would require many components and stabilization structures, and would need magical power supplied for its operation or each use.
- Personal spellcasting or other direct player abilities have not yet been decided.
- Exploration should involve multiple distinct regions with different challenges and approaches, rather than one biome per age.
- The broad world structure should be organized in progression rings around the spawn: a familiar, relatively grounded central region, with increasingly magical, corrupted, extreme, and unfamiliar regions farther out. The exact layout and age boundaries are not yet specified.
- The farthest regions may include radically unusual environments, such as immense vertical chasms, void creatures, and floating islands with non-standard spatial relationships. These are aspirational examples of the intended atmosphere, not locked implementation requirements.
- The world should contain magical phenomena, rare and potentially unique creatures, dangerous resources, and dungeons that make exploration rewarding beyond routine resource collection.
- It should be possible that only a subset of available regions is required for progression; the exact rule is not decided.
- The world should have substantial three-dimensional geography and selected sub-voxel-scale internal natural spaces, such as burrows and tree cavities.
- The current technical direction is to use Rust rather than inherit the old C++ decision.
- The preferred settlement model is one primary home settlement that grows organically and cumulatively through the ages.
- The game should not force players to establish multiple full settlements to access ordinary progression or maintain basic production.
- Outposts are allowed and should be useful, but remain optional extensions for resource extraction, logistics, convenience, or specialization.
- Biome-specific conditions should generally create local advantages rather than permanent hard restrictions on ordinary production at the main settlement.
- Later progression may let players recreate environmental conditions at home, such as a magical greenhouse for crops from other climates.

### Working interpretations that should be validated

- The game's central loop is a repeated journey from settlement to expedition and back, with discoveries converted into production capability.
- Ages are best understood as qualitative capability stages rather than conventional research tiers.
- Regional progression should allow alternative viable routes, not simply optional visits to regions that contain no important progression value.
- The world likely needs a deliberate multi-scale representation, rather than forcing every feature into one uniform voxel resolution.
- The ring structure is likely best treated as a broad progression gradient rather than a set of perfectly circular, uniform biome bands. The exact world layout should be validated during world-generation design.

### Not yet decided

Everything still open in Section 10, plus any detailed content, balance values, and exact world dimensions. Chunk sizes, data formats, library choices, and implementation architecture are decided in the [Engine Specification](engine_spec.md).

---

*End of working draft 0.5.*
