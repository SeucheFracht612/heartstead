# Chunk 8 plan: content pipeline

**Goal:** materials come from folders in `mods/`, mods can change each other's materials, and you can see who won and why.  
**Design:** [designs/08_content_pipeline.md](../designs/08_content_pipeline.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- New crate `hs_mod`, which depends on `hs_core` and `hs_world`, and on nothing that draws.
- Only `source.rs` touches the disk. Everything else works on texts in memory.
- `engine/` knows no property, material, or mod by name.
- The order in which folders are found never matters.
- Every problem names file, line, and field. All of them are listed, up to 100, and none of them panics.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. One mistake that causes ten others, such as a broken property that every material uses (task 2).
2. A name of an optional mod that is missing: as the target of a patch, as a property, and as a value (task 2).
3. The same thing defined or changed twice by one mod, in two files (task 2).
4. Numbers that look right but are not: infinity, a whole number where a fraction is expected, a default outside its own limits (task 2).
5. A player who is inside a material that is not solid when it is replaced by a solid one, and the other way around (task 3).
6. A chunk, a command, or a generator with a material that nobody has defined (task 3).

## Task 1: mods and their order

**Files:** `engine/hs_mod/{Cargo.toml, src/lib.rs, src/source.rs, src/problem.rs, src/fields.rs, src/manifest.rs, src/order.rs}`

```rust
Source { folder: String, files: BTreeMap<String, String> }                       // by path in the folder, with /
source::read(folders: &[PathBuf]) -> Result<Vec<Source>, Problems>
Problem { file: String, line: Option<usize>, field: String, message: String }
Problems                                                                         // Display: one line each, and how many more
Manifest { id, name, version, needs: BTreeMap<String, VersionReq>, optional: BTreeMap<String, VersionReq> }
order::sort(Vec<Manifest>) -> Result<Vec<Manifest>, Problems>
Reason::{Uses(Vec<String>), Waits(String), Id}                                   // why a mod loads after another one
```

- An ID has at most 32 characters of a-z, 0-9, and `_`. `engine` is taken.
- Of all mods whose needs are loaded, the one with the lowest ID is next.
- `Waits(x)`: nothing connects the two, but the later one has to wait for `x`, which comes even later than the other.
- Limits: 1,000 mods, 10,000 files per mod, folders 16 deep, 4 MiB per file, 256 MiB in total.
- Hidden files are ignored, and everything in a mod besides `mod.toml` and `data`. Any other file in `data` that does not end in `.toml` is an error.

**Proof:** random needs, with circles and missing mods, against a program that tries all orders of up to six mods. Folders on the disk with everything that can be wrong with them.

## Task 2: properties, materials, patches, and state

**Files:** `engine/hs_mod/src/{value.rs, content.rs, resolve.rs, state.rs}`, `tests/{resolve.rs, broken.rs}`

```rust
Value::{Bool(bool), Integer(i64), Number(f64), Text(Arc<str>), Choice(Arc<str>), Material(Name), Color([u8; 3])}
Kind::{Bool, Integer { min, max }, Number { min, max }, Text, Choice(Vec<Arc<str>>), Material, Color, Bytes}
Content::load(folders: &[PathBuf]) -> Result<Content, Problems>
Content::resolve(Vec<Source>) -> Result<Content, Problems>
Content::{mods() -> &[Mod], reason(later, earlier) -> Reason, states() -> &[State], materials() -> Materials,
          material_count(), find(&str) -> Option<MaterialId>, name(MaterialId) -> &Name, color(MaterialId) -> Option<[u8; 3]>,
          value(MaterialId, field: &str) -> Option<&Value>, fields(MaterialId) -> impl Iterator<Item = Field>}
Field { name: &str, settings: &[Setting], default: Option<&Setting> }            // the last setting wins
Setting { value: Value, origin: Option<Origin { by, file, line }> }              // none: the engine's own default
```

- Everything is read in stages: declarations, then materials, then patches, then references. A name whose declaration is broken is not reported again where it is used.
- Defaults are looked up, not copied into every material. So the memory that content takes depends only on how much is written down.
- Within one mod, setting the same field twice is an error. Between mods, the later one wins.

**Proof:** random mods against a second, much simpler program that applies one line after another. A table of broken contents with the exact message of each. Random damage to valid files never panics, and every message names an existing line.

## Task 3: the world knows its materials

**Files:** `engine/hs_world/src/{material.rs, grid.rs, encode.rs, chunk.rs}`, `engine/hs_sim/src/*`, `engine/hs_server/src/{transaction.rs, loader.rs, server.rs}`, `engine/hs_client/src/*`

```rust
Materials::new(solid: impl IntoIterator<Item = bool>)                            // from number 1 on
Materials::{knows(MaterialId) -> bool, is_solid(MaterialId) -> bool}
Rules { max_refined: usize, materials: Arc<Materials> }                          // of a grid
Rules::check(&Chunk) -> Result<(), BadChunk>
Grid::{new(Rules), rules() -> &Rules}
Chunk::materials(&self) -> impl Iterator<Item = MaterialId>                      // may repeat, and may list some that are gone
Codec::new(Rules)
World::new(Grid)
Client::connect(connection, PlayerId, Arc<Materials>)
EditError::UnknownMaterial(MaterialId)
```

- The grid owns its rules. So movement, edits, and messages all ask the same object, and nobody can pass one that does not fit.
- Unknown materials are refused where they come in: by transactions, from generators, and in messages.

**Proof:** the random players from chunk 7, now with materials that are not solid, are never inside anything solid and never corrected. A server and a client with different materials: the client leaves instead of crashing.

## Task 4: the client program

**Files:** `mods/sandbox/*`, `apps/client/src/{terrain.rs, sandbox.rs, client.rs, overlay.rs, inspector.rs, options.rs, keys.rs, game.rs, main.rs}`, `apps/client/tests/{headless.rs, mods/*}`

- The terrain looks up its materials by name once at the start. A missing one stops the program.
- Bushes: `sandbox:bush`, not solid, on some of the grass.
- `--mods <folder>`, several times if needed. Without it, `mods` in the current folder.
- The inspector, with the key I: the material you look at, or the chosen one if you look at nothing.

**Proof:** without a window, two test mods change the same material, and the inspector names the winner, the loser, and the reason. A player walks through a bush without being corrected. I look at pictures of the bushes and the inspector.

## Task 5: results

- Planted bugs in every new file, each caught by a test or closed with a new one.
- Measured: reading 1,000 and 65,535 materials, and whether steps became slower.
- Results and limits go into Project Status.
