# Chunk 5: Vulkan and debug view

**Date:** 2026-12-28
**Status:** Approved
**Spec:** sections 2.1, 13.1, 13.2, 13.4, 13.5, and 14 of the [Engine Specification](../core_vision/engine_spec.md)

## Goal

The first window. It shows simple test shapes and a debug overlay, and it looks exactly the same at the origin and at the edge of the world.

**Not included:** drawing voxels, connecting the window to a server, and uploads within a frame budget (chunk 6), real controls (7 and 17), textures and models (18), and shadows, antialiasing, and shader packs (20).

## Approaches

Measured with a throwaway program on the development machine (RTX 4070 SUPER, 144 Hz).

### Driving the window

Windows stops a program's normal loop while its window is being dragged. I compared three ways of drawing, one run each, with the dragging triggered by code instead of a real mouse:

| | Steady | Dragging | Constant resizing |
|---|---:|---:|---:|
| Ask for the next frame when the loop is idle | 144 fps | 0 fps | 128 fps |
| **Ask for the next frame at the end of each frame** | 144 fps | 144 fps | 133 fps |
| Draw on a separate thread | 144 fps | 145 fps | 139 fps |

I'd go with the second. A separate thread gains almost nothing here and makes everything that touches the window harder. The renderer can still move to its own thread later. The server already has its own thread, so a stuck window never stops the world.

For the window itself I'd use `winit` 0.30. The alternative is SDL3, which I did not test. It is a large C library, and its main advantage, gamepads, can come from a separate library if you want them.

### Debug tools

- **Own text and boxes.** Few dependencies, but every inspector in later chunks needs its own layout, scrolling, and input code.
- **`egui`.** A ready-made UI for tools, with windows, tables, and graphs. It adds about 40 libraries to the client, and 40 lines of text cost about 0.2 ms of CPU time per frame.

I'd go with `egui`, for debug tools only. The game's own UI (17) stays separate, as the spec says. We draw its triangles ourselves, because the existing Vulkan adapter does not support the current version.

### GPU memory

I'd use `gpu-allocator`, which is pure Rust and worked without problems. The alternative is AMD's C++ library, which has more features, but none that we need. Writing our own only makes sense if chunk 6 shows a need for it.

### Shaders

`naga` compiles a small shader in about 0.1 ms, so the engine compiles its shaders at startup and needs no extra build step. The test shader needed no optional GPU features.

There is one catch. `naga` 31 has a [known bug](https://github.com/gfx-rs/wgpu/issues/7696): with its newer output formats, the validation layers reject ordinary code such as a local array. In its SPIR-V 1.4 output, everything I tried passed, with and without the bounds checks for packs, except arrays shared inside a compute shader. So I'd use 1.4 and allow no exceptions from validation. Nothing needs such a shared array yet. The first compute shader that does has to look at this again.

## What gets built

Three crates and a program: `hs_render`, `hs_render_vk`, `hs_render_headless`, and `apps/client`.

### What to draw (`hs_render`)
- A frame is plain data: a camera, boxes, lines, and the overlay's triangles. It contains nothing about Vulkan.
- The camera is a space, a whole voxel position, an offset within that voxel, and a direction. Positions are subtracted as whole numbers first and only then turned into `f32`. In the test, the pictures at the origin and at both edges were identical in every pixel. With plain `f32` positions, nothing at the edge was recognizable, because they jump in steps of 32 voxels there.
- Everything has a limit, such as 65,536 boxes per frame. A frame over a limit, or with a broken number in it, is refused with an error and never reaches the GPU.

### How to draw it (`hs_render_vk`)
- Requires Vulkan 1.3. If it is missing, the program says so in plain words instead of crashing. With several GPUs it takes the dedicated one, and a setting can override that.
- Two frames in progress at most. Vsync is on by default and can be turned off.
- Depth uses reversed 32-bit floats with no far limit, so far terrain (19) does not flicker.
- Resizing rebuilds the images behind the window, which took about 8 ms. A minimized window draws nothing and uses next to no CPU time.
- Can draw into an image instead of a window, for tests and screenshots.
- If the GPU driver crashes, the client closes with a clear error. Recovering without a restart is not part of this chunk.
- This is the only crate that may use `unsafe`, because every Vulkan call needs it. `cargo xtask check` enforces that, and its public functions are safe to call.

### Without a GPU (`hs_render_headless`)
Accepts the same frames, applies the same checks, and keeps the last one, so client tests can look at what would have been drawn.

### The client program (`apps/client`)
- Shows a test scene, with a simple flying camera and keys to jump to the origin and the edges. The scene and controls are placeholders for testing.
- The overlay, toggled with a key, shows the position as whole numbers plus offset, the space, chunk, and region, CPU and GPU time per frame with a graph, and GPU memory in use.
- Chunk and region borders can be shown as lines.
- The other inspectors in 13.5 arrive together with the systems they inspect.

### Tests on a real GPU
- Offscreen tests run with the validation layers on, and any message makes them fail. Overlays from other programs (this machine has Steam, Epic, GOG, and others) are switched off there, so they cannot affect the result.
- On the Linux CI machine, they would run with Mesa's software renderer and the validation layers, both available as Ubuntu packages. I could not try this from here. The Windows CI machine only builds the code and runs the tests without a GPU.
- Tests that need a GPU say so when they are skipped, and the Linux CI machine treats skipping as a failure.

**Dependencies:** `ash` 0.38, `ash-window` 0.13, `winit` 0.30, `gpu-allocator` 0.28, `naga` 31, `egui` 0.38, and `bytemuck` 1. The dedicated server gets none of them.

## Changes to the engine spec

- The same view must give the same picture anywhere in the world (13.1).
- Every compiled shader must pass full validation, without exceptions (13.2).
- Debug tools use `egui`, and each inspector arrives with its system (13.4, 13.5).
- The client needs a GPU with Vulkan 1.3 (14).
- `hs_render_vk` is the only crate that may use `unsafe` (section 7 of the overview).

## Done when

- The same scene, seen from many random cameras, gives identical pictures at the origin and at all edges of the world.
- A test on this machine steadily resizes, minimizes, restores, and drags the window, with no validation messages and no growing memory. You also try it once with a real mouse.
- Frames over a limit or with broken numbers are refused by both backends in the same way.
- Every engine shader passes full validation, and a broken shader gives a readable error instead of a crash.
- A missing or too old Vulkan gives a clear message.
- A benchmark at 1080p with the most boxes allowed and the overlay open records CPU and GPU time. Results go into Project Status. They only cover this machine, since the reference GTX 1060 is much slower.
- `cargo xtask check` passes on Windows and Linux, with the offscreen tests running on Linux. Opening a window on Linux stays untested until someone tries it on a real Linux machine.
