# Heartstead

A voxel game engine in Rust, drawn with Vulkan. You build the engine. I build the game itself, in `mods/base`. Gameplay you need to test a system stays a minimal sandbox: don't design real Heartstead content, balancing, or progression.

## Where things are decided

- [engine_spec.md](docs/core_vision/engine_spec.md) is binding. Section 15 has the hard rules, section 16 the settled decisions with their reasons. If the work needs something the spec rules out, tell me instead of working around it.
- Work follows the chunks in [roadmap.md](docs/roadmap.md), one at a time: a short design in `docs/designs/`, my approval, a plan in `docs/plans/`, the build with one commit per task, then results in `docs/project_status.md`. Name the files like the existing ones, whatever a skill suggests.
- Don't build a chunk before I approve its design. Fixes and small changes need no design.
- Commit and push only when I say so. Approving a design doesn't include either.
- The design lists new dependencies and changes to the spec, so approving it covers them. Ask about any that come up later.
- Work happens on `fresh-start`. `main` is GitHub's default branch but still holds the old C++ engine, so don't branch from it, merge into it, or open pull requests against it.
- The repository is public.

## Commands

```powershell
cargo test -p hs_client                                              # one crate
cargo test -p hs_client --test surfaces no_change_ever_opens_a_gap   # one test
cargo xtask check                # what CI runs: dependency rules, formatting, lints, all tests
cargo xtask play                 # builds the mods, plays, and builds them again when their code is saved; `--help` lists the options
cargo xtask play --world saves/test   # the same in a world that is kept, with its own mods and its own land
cargo xtask world check          # looks for mistakes in world generators; `map` and `section` draw pictures
pwsh tools/window_test.ps1       # after changes to the renderer or window; needs a screen, takes a minute
cargo bench -p client            # also hs_client, hs_mod, hs_server, and hs_world; fails above its own limits
pwsh tools/laptop.ps1 cargo bench -p client   # the same on the Linux laptop; takes any command
```

- While working, test the crates you changed. Run `cargo xtask check` once when the work is done; it has to pass before a push. Repeat passing tests only for bugs that depend on timing or threads.
- Without the Vulkan SDK, renderer tests print `SKIPPED` and pass. Set `HEARTSTEAD_NEEDS_GPU=1` to make them fail instead.
- Run benchmarks with nothing else running. The target is the Linux laptop, a Core Ultra 7 258V with built-in graphics, several times slower than this machine. Measure there, with `tools/laptop.ps1`.
- If a change is visible, look at a picture of it yourself. Leave me only what has to be judged by feel.

## Code

- Before writing a helper, look in `hs_core` (budgets, job pool, positions, IDs, randomness, hash maps). What both render backends must agree on belongs in `hs_render`. If an existing pattern is bad, tell me instead of starting a second one.
- Every rule, formula, and limit lives in one place. Code that only looks alike but changes for different reasons stays separate.
- Values a program may want to change go in the crate's `Settings`, with a default. Fixed ones are named constants next to the code that owns them.
- Every queue, buffer, and piece of work per frame or tick has an upper limit. If you add one, add its limit.
- `engine/` knows no content: no material, item, or mod by name, and no branch for a particular one.
- Never special-case an input or a test value to get the right result.
- No stubs or fake data outside tests. `todo!()` fails the lints, so leave unfinished parts out and tell me what is missing.
- No trait for a single implementation, no options nobody asked for, no old version kept next to the new one. (`Connection` in `hs_net` has one implementation on purpose: QUIC follows in chunk 22.)
- Ask before changing one of these: the format of saves (every world in `engine/hs_server/tests/worlds` has to open in every later version), `wit/worldgen.wit` (worlds contain code that was built for it), and the interface for mods (`wit/server.wit` and `sdk/`). Nothing is released yet, so change everything else freely and update every caller.
- The order of a hash map must never influence a result. World generation has to be identical on every machine.
- Dependencies are often newer than what you remember, and several versions may be on disk. Look up the version in `Cargo.lock` and read its source in `~/.cargo/registry/src` instead of guessing.
- `///` says what something means or guarantees. `//` only says why. Neither describes the change you just made.

## When something goes wrong

Fail fast and loudly inside a subsystem, and stop the failure at its border.

- A broken assumption panics with an `expect` that states it, like `expect("it is loaded")`. No swallowed errors, and no defaults that hide a failure.
- Failures are caught in one place per subsystem, as `JobPool` does, not with fallbacks spread through the code. What happens then depends on what broke:
  - **The world, meaning everything a save contains:** the server stops, and what it holds is never saved. A crash costs minutes, a broken save costs the world.
  - **Anything that can be rebuilt from the world** (surfaces, light, sound, UI): log an error, throw it away, and rebuild it. If that fails too, leave it out instead of trying forever. The game goes on, and what is missing looks missing.
  - **A mod:** its call is taken back and reported.
  - **Data from outside** (network, files, players): checked once, where it comes in, and refused with a typed error, never a panic.
  - **Anything at startup:** stop, with a message that says what to do.
- A failure that was caught still has to fail the tests.

## Tests

- Prefer random cases compared with a second, much simpler implementation, as in `engine/hs_render/tests/mesh.rs`. Keep that one independent: never let it share code with what it checks, even if that repeats something.
- At the end of a chunk, plant bugs in the new code, in a copy of the repository, and see whether the tests catch them. Close the gaps, or remove the code if it turns out not to be needed.
- CI machines are much slower than this one. Wait for a condition, not for a time or a number of frames.
- Never weaken, skip, or delete a test to make it pass. If the test is wrong, explain why first.
- For a bug, write the failing test first. Then look for the same mistake elsewhere and fix it there too.
- Don't hide a symptom with a retry, a sleep, or an extra check. After two failed fixes, undo them and start again from what you know.

## Working with me

- Do what I asked, completely. List other things you notice at the end and leave them alone.
- If a request has two readings that lead to different designs, ask. Otherwise decide, and tell me what you chose.
- Be direct. If my idea is bad, say so, and say what you'd do instead.
- "Done" means you ran it. Say what you checked, what you didn't, and what still fails. Keep it short.
- If I correct the same thing twice, propose a one-line rule for this file.
