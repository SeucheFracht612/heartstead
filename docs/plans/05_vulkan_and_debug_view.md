# Chunk 5 plan: Vulkan and debug view

**Goal:** the first window, with test shapes and a debug overlay that look the same at the origin and at the edge of the world.  
**Design:** [designs/05_vulkan_and_debug_view.md](../designs/05_vulkan_and_debug_view.md)  
**Method:** test first, in order, one commit per task.

## Constraints for every task

- `hs_render` depends on `hs_core` only. The two backends depend on `hs_render` and `hs_core`, never on each other.
- No Vulkan type appears in the public functions of `hs_render_vk`, and only this crate may use `unsafe`.
- Both backends refuse exactly the same frames, because they run the same checks from `hs_render`.
- Everything per frame has a limit, and a test that reaches it.
- GPU tests run with the validation layers. Any message fails the test, including messages while cleaning up.

## Inputs most likely to cause trouble

Each has a test in the task that owns the code.

1. A frame contains NaN, an infinite number, or one item more than allowed (task 1).
2. An overlay uses an image that was never sent, was already removed, or changes outside its bounds (task 1).
3. An image is replaced or removed while the GPU still draws an earlier frame with it (task 3).
4. A minimized window has size 0, and frames skipped in the meantime carried image changes (tasks 3 and 4).
5. The camera flies past the edge of the world (task 4).

## Task 1: what to draw

**Files:** `engine/hs_render/src/{lib,frame,overlay,check}.rs`, `engine/hs_render_headless/src/lib.rs`

```rust
Point { voxel: VoxelPos, offset: Vec3 }
Camera { space: SpaceId, at: Point, yaw: f32, pitch: f32, fov: f32 }
Frame { camera, background: Color, boxes: Vec<Box3>, lines: Vec<Line>, overlay: Overlay }
Overlay { vertices, indices, parts: Vec<OverlayPart { clip, image, indices }> }
ImageChanges { set: Vec<ImageChange>, remove: Vec<ImageId> }

trait Renderer { fn change_images(&ImageChanges) -> Result<(), RenderError>;
                 fn draw(&Frame) -> Result<Drawn, RenderError>; }
Checker::{images(&ImageChanges), frame(&Frame, size, &mut Prepared)} -> Result<(), Refused>
Headless::{new(size), last(&self) -> Option<&Frame>}
```

- `Prepared` holds what a GPU needs: a matrix and `f32` values relative to the camera. It can only be filled by a `Checker`.
- A refused change to the images changes nothing.

**Proof:** random frames at random places give the same `Prepared` bytes when everything moves by the same whole number of voxels.

## Task 2: Vulkan basics

**Files:** `engine/hs_render_vk/src/{lib,error,gpu,choose,memory,shader}.rs`, `xtask/src/{main,rules}.rs`, `.cargo/config.toml`

- Finding a GPU, the validation layers and their messages, memory, and shaders from WGSL to SPIR-V 1.4.
- The choice of a GPU is a plain function over a list, so it is tested without one.
- Every object frees itself, so a failure halfway through a setup leaves nothing behind.
- `cargo xtask check` lets only `hs_render_vk` set its own lints.
- Overlays from other programs are off for everything started through Cargo.

**Proof:** each engine shader passes validation. A broken one gives an error with its name and line. Structures have the same size in Rust and WGSL.

## Task 3: drawing

**Files:** `engine/hs_render_vk/src/{frames,images,painter,offscreen}.rs`, `src/shaders/*.wgsl`, `tests/offscreen.rs`

```rust
Settings { validation: bool, vsync: bool, gpu: Option<String> }
Offscreen::{new(size, &Settings), pixels() -> Result<Vec<[u8; 4]>>}   // and Renderer
Stats { gpu_name, gpu_time: Option<Duration>, memory_used: u64, memory_reserved: u64 }
Problems::list() -> Vec<String>                                       // outlives the renderer
```

- Two frames in progress, counted with one timeline semaphore. Whatever a frame may still use is freed once that frame is done.
- One fixed upload buffer per frame, large enough for every limit.

**Proof:** the same scene through random cameras gives identical pixels at the origin and at all eight corners of the world. Boxes hide each other correctly, near and far, and known colours arrive exactly.

## Task 4: the window and the client

**Files:** `engine/hs_render_vk/src/window.rs`, `apps/client/src/{main,lib,camera,scene,overlay,times}.rs`, `tools/window_test.ps1`

- `WindowRenderer::new(window, size, &Settings)`, `resize`, `set_vsync`. It keeps the window alive for as long as it draws into it.
- Everything except the event loop is a library that runs without a window, tested with `hs_render_headless`.
- `tools/window_test.ps1` starts the real client, resizes, drags, minimizes, and restores its window from outside, and reads the client's own report.

**Proof:** thousands of headless frames with random input and jumps to every edge, none refused. The window test ends with no validation messages, no growing memory, and next to no CPU time while minimized.

## Task 5: results

- Planted bugs in every file, each caught by a test or closed with a new one.
- `cargo bench -p client`: 1080p with the most boxes and lines allowed and the overlay open.
- Linux CI installs Mesa's software renderer and the validation layers, and fails if GPU tests are skipped.
- Results and limits go into Project Status.
