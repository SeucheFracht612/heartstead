//! Draws on a real graphics card, or with a software renderer, and looks at the pixels. The
//! Vulkan validation layers watch, and any message from them fails the test.

use std::{
    io::Write,
    ops::{Deref, DerefMut},
    time::Duration,
};

use glam::Vec3;
use hs_core::{
    pos::{SpaceId, VoxelPos, WORLD_LIMIT},
    rng::{Rng, Seed},
};
use hs_render::{
    Box3, Camera, Color, Drawn, Frame, ImageChange, ImageChanges, ImageId, Line, Overlay,
    OverlayPart, OverlayVertex, Point, RenderError, Renderer, limits,
};
use hs_render_vk::{Offscreen, Problems, Settings, VulkanError};

const SIZE: [u32; 2] = [320, 200];
const BACKGROUND: Color = Color([20, 40, 60]);

/// A renderer that fails the test on any message from the validation layers, also from cleaning
/// up.
struct Checked {
    renderer: Option<Offscreen>,
    problems: Problems,
}

impl Deref for Checked {
    type Target = Offscreen;

    fn deref(&self) -> &Offscreen {
        self.renderer.as_ref().unwrap()
    }
}

impl DerefMut for Checked {
    fn deref_mut(&mut self) -> &mut Offscreen {
        self.renderer.as_mut().unwrap()
    }
}

impl Drop for Checked {
    fn drop(&mut self) {
        self.renderer = None;
        if !std::thread::panicking() {
            assert_eq!(self.problems.list(), Vec::<String>::new());
        }
    }
}

/// `None` if this machine cannot draw. That is an error where `HEARTSTEAD_NEEDS_GPU` is set, so
/// that CI cannot silently skip these tests.
fn renderer(size: [u32; 2]) -> Option<Checked> {
    let settings = Settings {
        validation: true,
        ..Settings::default()
    };
    match Offscreen::new(size, &settings) {
        Ok(renderer) => Some(Checked {
            problems: renderer.problems(),
            renderer: Some(renderer),
        }),
        Err(
            error @ (VulkanError::NotInstalled(_)
            | VulkanError::NoValidation
            | VulkanError::NoUsableGpu { .. }),
        ) if std::env::var_os("HEARTSTEAD_NEEDS_GPU").is_none() => {
            // Unlike `eprintln`, this also shows up when the test passes.
            let name = std::thread::current().name().unwrap_or("?").to_owned();
            let _ = writeln!(std::io::stderr(), "SKIPPED {name}: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

fn point(x: i64, y: i64, z: i64) -> Point {
    Point {
        voxel: VoxelPos::new(x, y, z).unwrap(),
        offset: Vec3::ZERO,
    }
}

/// Looks along -z from the middle of a voxel.
fn empty(at: Point) -> Frame {
    Frame {
        camera: Camera {
            space: SpaceId::DEFAULT,
            at: Point {
                offset: Vec3::splat(0.5),
                ..at
            },
            yaw: 0.0,
            pitch: 0.0,
            fov: 1.2,
        },
        background: BACKGROUND,
        boxes: vec![],
        lines: vec![],
        overlay: Overlay::default(),
    }
}

fn cube(x: i64, y: i64, z: i64, color: [u8; 3]) -> Box3 {
    Box3 {
        at: point(x, y, z),
        size: Vec3::ONE,
        color: Color(color),
    }
}

impl Checked {
    fn picture(&mut self, frame: &Frame) -> Vec<[u8; 4]> {
        assert_eq!(self.draw(frame).unwrap(), Drawn::Shown);
        self.pixels().unwrap()
    }
}

fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 3] {
    let [r, g, b, a] = pixels[(y * SIZE[0] + x) as usize];
    assert_eq!(a, 255);
    [r, g, b]
}

fn centre(pixels: &[[u8; 4]]) -> [u8; 3] {
    at(pixels, SIZE[0] / 2, SIZE[1] / 2)
}

/// Colours pass through floating point, so the last bit may differ between graphics cards.
#[track_caller]
fn assert_close(found: [u8; 3], expected: [u8; 3]) {
    let close = (0..3).all(|i| found[i].abs_diff(expected[i]) <= 1);
    assert!(close, "{found:?} instead of {expected:?}");
}

#[test]
fn an_empty_frame_shows_exactly_the_background() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    for color in [[0, 0, 0], [10, 5, 7], [20, 40, 60], [255, 128, 1]] {
        let mut frame = empty(point(0, 0, 0));
        frame.background = Color(color);
        let pixels = renderer.picture(&frame);
        assert_eq!(pixels.len(), (SIZE[0] * SIZE[1]) as usize);
        for pixel in pixels {
            assert_close([pixel[0], pixel[1], pixel[2]], color);
        }
    }
}

#[test]
fn a_box_is_where_it_should_be_and_not_mirrored() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut frame = empty(point(0, 0, 0));
    // One ahead, one to the right, and one above, 6 metres away.
    frame.boxes = vec![
        cube(0, 0, -6, [200, 0, 0]),
        cube(3, 0, -6, [0, 200, 0]),
        cube(0, 2, -6, [0, 0, 200]),
    ];
    let pixels = renderer.picture(&frame);
    let brightest = |color: [u8; 3]| (0..3).max_by_key(|&i| color[i]).unwrap();
    assert_eq!(brightest(centre(&pixels)), 0);
    // A box 3 metres to the side is 5.5 metres away: 100 / tan(0.6) * 3 / 5.5 = 80 pixels.
    assert_eq!(brightest(at(&pixels, 160 + 80, 100)), 1);
    assert_close(at(&pixels, 160 - 80, 100), BACKGROUND.0);
    assert_eq!(brightest(at(&pixels, 160, 100 - 53)), 2);
    assert_close(at(&pixels, 160, 100 + 53), BACKGROUND.0);
}

#[test]
fn every_side_of_a_box_can_be_seen_from_outside() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    use std::f32::consts::{FRAC_PI_2, PI};
    // The camera stands on each side of the box and looks at it.
    let mut found = vec![];
    for (from, yaw, pitch) in [
        (point(-5, 0, 0), FRAC_PI_2, 0.0),
        (point(5, 0, 0), -FRAC_PI_2, 0.0),
        (point(0, -5, 0), 0.0, FRAC_PI_2),
        (point(0, 5, 0), 0.0, -FRAC_PI_2),
        (point(0, 0, -5), PI, 0.0),
        (point(0, 0, 5), 0.0, 0.0),
    ] {
        let mut frame = empty(from);
        (frame.camera.yaw, frame.camera.pitch) = (yaw, pitch);
        frame.boxes = vec![cube(0, 0, 0, [250, 250, 250])];
        found.push(centre(&renderer.picture(&frame))[0]);
    }
    // The top shows the exact colour, and every other side its own darker shade.
    assert!(found[3].abs_diff(250) <= 1, "{found:?}");
    let mut shades = found.clone();
    shades.sort_unstable();
    shades.dedup();
    assert_eq!(shades.len(), 6, "{found:?}");
    let from_dark_to_bright = [2, 0, 1, 4, 5, 3].map(|side| found[side]);
    assert_eq!(shades, from_dark_to_bright, "{found:?}");
    assert!(shades[0] > BACKGROUND.0[2], "{found:?}");
}

#[test]
fn near_boxes_hide_far_ones_in_any_order() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut frame = empty(point(0, 0, 0));
    let wall = |z, size: f32, color| Box3 {
        at: Point {
            voxel: VoxelPos::new(0, 0, z).unwrap(),
            offset: Vec3::new(-size / 2.0, -size / 2.0, 0.0),
        },
        size: Vec3::new(size, size, 0.25),
        color: Color(color),
    };
    // A pair at 5 metres, and one 30 km away that is only one metre apart.
    for (near, far, size) in [(-5, -6, 4.0), (-30_000, -30_001, 4_000.0)] {
        let (red, green) = ([200, 0, 0], [0, 200, 0]);
        frame.boxes = vec![wall(near, size, red), wall(far, size, green)];
        let one = centre(&renderer.picture(&frame));
        frame.boxes.reverse();
        let other = centre(&renderer.picture(&frame));
        assert_eq!(one, other);
        assert!(one[0] > 100 && one[1] == 0, "{one:?} at {near}");
    }
}

#[test]
fn a_line_is_one_pixel_wide_and_hidden_by_boxes() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut frame = empty(point(0, 0, 0));
    let color = [90, 255, 7];
    // Runs across the picture just above its middle, 5 metres away.
    frame.lines = vec![Line {
        from: Point {
            offset: Vec3::new(0.0, 0.51, 0.5),
            ..point(-20, 0, -5)
        },
        to: Point {
            offset: Vec3::new(0.0, 0.51, 0.5),
            ..point(20, 0, -5)
        },
        color: Color(color),
    }];
    let pixels = renderer.picture(&frame);
    for x in [0, 80, 160, 319] {
        let rows: Vec<u32> = (0..SIZE[1])
            .filter(|&y| at(&pixels, x, y)[1] > 200)
            .collect();
        assert_eq!(rows, [99], "column {x}");
        assert_close(at(&pixels, x, 99), color);
    }

    frame.boxes = vec![cube(0, 0, -3, [200, 0, 0])];
    let pixels = renderer.picture(&frame);
    assert_eq!(at(&pixels, 160, 99)[1], 0);
    assert_close(at(&pixels, 0, 99), color);
}

/// Boxes and lines within about 60 metres of `base`.
fn scene(base: [i64; 3], rng: &mut Rng) -> Frame {
    let mut place = |range: u32| {
        let mut axis = |i: usize| base[i] + i64::from(rng.below(range)) - i64::from(range) / 2;
        let (x, y, z) = (axis(0), axis(1), axis(2));
        let mut part = || rng.unit_f32();
        let offset = Vec3::new(part(), part(), part());
        let voxel = VoxelPos::new(x, y, z).unwrap();
        (Point { voxel, offset }, Vec3::new(part(), part(), part()))
    };
    let (camera, look) = place(8);
    let mut frame = empty(camera);
    frame.camera.at = camera;
    frame.camera.yaw = look.x * 6.0;
    frame.camera.pitch = look.y * 2.0 - 1.0;
    frame.camera.fov = 0.5 + look.z;
    let color = |v: Vec3| Color((v * 255.0).to_array().map(|c| c as u8));
    for i in 0..600 {
        let ((at, size), (_, tint)) = (place(120), place(2));
        // Every eighth is as small as a microvoxel.
        let size = if i % 8 == 0 {
            Vec3::splat(1.0 / 16.0)
        } else {
            size * 3.0
        };
        let color = color(tint);
        frame.boxes.push(Box3 { at, size, color });
        let (from, to) = (place(60).0, place(60).0);
        frame.lines.push(Line { from, to, color });
    }
    frame
}

#[test]
fn the_same_view_gives_the_same_picture_anywhere_in_the_world() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let edge = WORLD_LIMIT - 100;
    for seed in 0..25 {
        let here = renderer.picture(&scene([0; 3], &mut Rng::new(Seed(seed))));
        let background = here.iter().filter(|p| p[..3] == BACKGROUND.0).count();
        assert!(background < here.len() * 9 / 10, "too little to see");
        for corner in 0..8 {
            let base = [0, 1, 2].map(|i| if corner >> i & 1 == 1 { edge } else { -edge });
            let there = renderer.picture(&scene(base, &mut Rng::new(Seed(seed))));
            let different = (0..here.len()).filter(|&i| here[i] != there[i]).count();
            assert_eq!(different, 0, "seed {seed} at {base:?}");
        }
    }
}

fn rectangle(area: [f32; 4], uv: [f32; 4], color: [u8; 4]) -> Vec<OverlayVertex> {
    let [left, top, right, bottom] = area;
    let [u0, v0, u1, v1] = uv;
    let corner = |x, y, u, v| OverlayVertex {
        pos: [x, y],
        uv: [u, v],
        color,
    };
    vec![
        corner(left, top, u0, v0),
        corner(right, top, u1, v0),
        corner(right, bottom, u1, v1),
        corner(left, bottom, u0, v1),
    ]
}

/// Adds a rectangle that shows an image.
fn add(frame: &mut Frame, area: [f32; 4], clip: [f32; 4], image: u64, color: [u8; 4]) {
    let overlay = &mut frame.overlay;
    let (vertex, index) = (overlay.vertices.len() as u32, overlay.indices.len() as u32);
    (overlay.vertices).extend(rectangle(area, [0.0, 0.0, 1.0, 1.0], color));
    (overlay.indices).extend([0, 1, 2, 0, 2, 3].map(|i| vertex + i));
    overlay.parts.push(OverlayPart {
        clip,
        image: ImageId(image),
        indices: index..index + 6,
    });
}

const EVERYWHERE: [f32; 4] = [0.0, 0.0, SIZE[0] as f32, SIZE[1] as f32];

fn image(id: u64, at: Option<[u32; 2]>, size: [u32; 2], color: [u8; 4]) -> ImageChange {
    ImageChange {
        image: ImageId(id),
        at,
        size,
        pixels: vec![color; (size[0] * size[1]) as usize],
    }
}

fn set(changes: Vec<ImageChange>) -> ImageChanges {
    ImageChanges {
        set: changes,
        remove: vec![],
    }
}

#[test]
fn the_overlay_lies_on_top_inside_its_visible_area() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let white = [255; 4];
    renderer
        .change_images(&set(vec![image(1, None, [2, 2], white)]))
        .unwrap();
    let mut frame = empty(point(0, 0, 0));
    frame.boxes = vec![cube(0, 0, -1, [200, 0, 0])];
    let color = [30, 160, 220];
    let [r, g, b] = color;
    add(
        &mut frame,
        [50.0, 20.0, 250.0, 180.0],
        [100.0, 0.0, 200.0, 200.0],
        1,
        [r, g, b, 255],
    );
    let pixels = renderer.picture(&frame);
    for (x, y, inside) in [
        (100, 20, true),
        (199, 179, true),
        (160, 100, true),
        (99, 100, false),
        (200, 100, false),
        (150, 19, false),
        (150, 180, false),
    ] {
        let found = at(&pixels, x, y);
        if inside {
            assert_close(found, color);
        } else {
            assert!(found[2].abs_diff(color[2]) > 50, "{found:?} at {x}, {y}");
        }
    }

    // Later parts cover earlier ones, and what is transparent lets them shine through.
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [255, 255, 0, 255]);
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [0; 4]);
    let pixels = renderer.picture(&frame);
    assert_close(at(&pixels, 160, 100), [255, 255, 0]);
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [0, 0, 0, 128]);
    let half = at(&renderer.picture(&frame), 160, 100);
    assert!((100..240).contains(&half[0]) && half[2] == 0, "{half:?}");
}

#[test]
fn an_image_is_shown_the_right_way_round() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    // Four quarters: red and green above, blue and white below.
    let quarter = |at, color: [u8; 3]| {
        let [r, g, b] = color;
        image(1, Some(at), [8, 8], [r, g, b, 255])
    };
    let changes = set(vec![
        image(1, None, [16, 16], [0; 4]),
        quarter([0, 0], [255, 0, 0]),
        quarter([8, 0], [0, 255, 0]),
        quarter([0, 8], [0, 0, 255]),
        quarter([8, 8], [255, 255, 255]),
    ]);
    renderer.change_images(&changes).unwrap();
    let mut frame = empty(point(0, 0, 0));
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [255; 4]);
    let pixels = renderer.picture(&frame);
    assert_close(at(&pixels, 40, 25), [255, 0, 0]);
    assert_close(at(&pixels, 280, 25), [0, 255, 0]);
    assert_close(at(&pixels, 40, 175), [0, 0, 255]);
    assert_close(at(&pixels, 280, 175), [255, 255, 255]);
}

#[test]
fn images_can_change_while_earlier_frames_still_use_them() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut frame = empty(point(0, 0, 0));
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [255; 4]);
    add(&mut frame, [0.0, 0.0, 9.0, 9.0], EVERYWHERE, 2, [255; 4]);
    renderer
        .change_images(&set(vec![image(2, None, [1, 1], [9, 9, 9, 255])]))
        .unwrap();
    for round in 0..60u8 {
        let color = [round * 4, 255 - round * 4, 100, 255];
        // Replaced, changed in part, and replaced twice at once. Never waits in between.
        let changes = match round % 3 {
            0 => vec![image(1, None, [64, 64], color)],
            1 => vec![
                image(1, Some([0, 0]), [32, 64], color),
                image(1, Some([32, 0]), [32, 64], color),
            ],
            _ => vec![
                image(1, None, [8, 8], [0; 4]),
                image(1, None, [64, 64], color),
            ],
        };
        renderer.change_images(&set(changes)).unwrap();
        renderer.draw(&frame).unwrap();
        if round % 7 == 0 {
            let pixels = renderer.pixels().unwrap();
            assert_close(centre(&pixels), [color[0], color[1], color[2]]);
        }
        if round % 10 == 9 {
            let mut changes = set(vec![image(1, None, [64, 64], color)]);
            changes.remove = vec![ImageId(1)];
            renderer.change_images(&changes).unwrap();
            assert!(matches!(
                renderer.draw(&frame),
                Err(RenderError::Refused(_))
            ));
            renderer
                .change_images(&set(vec![image(1, None, [64, 64], color)]))
                .unwrap();
        }
    }
}

#[test]
fn memory_does_not_grow_with_the_number_of_frames() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut frame = empty(point(0, 0, 0));
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [255; 4]);
    let round = |renderer: &mut Checked| {
        for _ in 0..20 {
            renderer
                .change_images(&set(vec![image(1, None, [512, 512], [255; 4])]))
                .unwrap();
            renderer.draw(&frame).unwrap();
        }
        renderer.stats()
    };
    let early = round(&mut renderer);
    for _ in 0..10 {
        round(&mut renderer);
    }
    let late = round(&mut renderer);
    assert!(early.memory_used > 0);
    assert_eq!(late.memory_used, early.memory_used);
    assert_eq!(late.memory_reserved, early.memory_reserved);
    assert!(late.memory_used <= late.memory_reserved);
}

#[test]
fn a_completely_full_frame_can_be_drawn() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    renderer
        .change_images(&set(vec![image(1, None, [1, 1], [255; 4])]))
        .unwrap();
    let mut frame = empty(point(0, 0, 0));
    // Only the very last of each kind can be seen.
    let behind = cube(0, 0, 50, [0; 3]);
    frame.boxes = vec![behind; limits::BOXES];
    *frame.boxes.last_mut().unwrap() = cube(0, 0, -6, [250, 0, 0]);
    let line = |y| Line {
        from: Point {
            offset: Vec3::new(0.0, y, 0.0),
            ..point(-20, 0, -5)
        },
        to: Point {
            offset: Vec3::new(0.0, y, 0.0),
            ..point(20, 0, -5)
        },
        color: Color([0, 255, 0]),
    };
    frame.lines = vec![line(1_000.0); limits::LINES];
    *frame.lines.last_mut().unwrap() = line(1.7);

    let overlay = &mut frame.overlay;
    let hidden = rectangle([-9.0; 4], [0.0; 4], [0; 4])[0];
    overlay.vertices = vec![hidden; limits::OVERLAY_VERTICES];
    let last = limits::OVERLAY_VERTICES - 4;
    let blue = [0, 0, 255, 255];
    overlay.vertices[last..].copy_from_slice(&rectangle([0.0, 0.0, 20.0, 20.0], [0.0; 4], blue));
    overlay.indices = vec![0; limits::OVERLAY_INDICES];
    let end = limits::OVERLAY_INDICES;
    let last = last as u32;
    overlay.indices[end - 6..].copy_from_slice(&[0, 1, 2, 0, 2, 3].map(|i| last + i));
    let part = OverlayPart {
        clip: EVERYWHERE,
        image: ImageId(1),
        indices: 0..3,
    };
    overlay.parts = vec![part; limits::OVERLAY_PARTS];
    overlay.parts.last_mut().unwrap().indices = 3..end as u32;

    let pixels = renderer.picture(&frame);
    assert!(centre(&pixels)[0] > 200);
    assert_close(at(&pixels, 10, 10), [0, 0, 255]);
    assert!((0..100).any(|y| at(&pixels, 200, y) == [0, 255, 0]));
}

#[test]
fn a_refused_frame_changes_nothing_and_the_next_one_works() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut frame = empty(point(0, 0, 0));
    frame.boxes = vec![cube(0, 0, -6, [250, 0, 0])];
    let good = renderer.picture(&frame);
    let mut broken = frame.clone();
    broken.boxes[0].size.x = f32::NAN;
    assert!(matches!(
        renderer.draw(&broken),
        Err(RenderError::Refused(_))
    ));
    assert_eq!(renderer.pixels().unwrap(), good);
    assert_eq!(renderer.picture(&frame), good);
}

#[test]
fn it_says_what_it_uses() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut frame = empty(point(0, 0, 0));
    frame.boxes = vec![cube(0, 0, -6, [250, 0, 0]); 1000];
    let mut waited = Duration::ZERO;
    for _ in 0..5 {
        renderer.draw(&frame).unwrap();
        waited = waited.max(renderer.stats().waited);
    }
    assert!(waited > Duration::ZERO);
    let stats = renderer.stats();
    assert!(!stats.gpu_name.is_empty());
    if let Some(time) = stats.gpu_time {
        assert!(time.as_nanos() > 0 && time.as_secs() < 1, "{time:?}");
    }
}

#[test]
fn a_picture_needs_a_sensible_size() {
    if renderer(SIZE).is_none() {
        return;
    }
    for size in [[0, 10], [10, 0], [1 << 20, 1], [u32::MAX, 10]] {
        let Err(error) = Offscreen::new(size, &Settings::default()) else {
            panic!("{size:?} was accepted");
        };
        assert!(matches!(error, VulkanError::PictureSize(_)), "{error}");
    }
}

#[test]
fn an_unknown_graphics_card_is_reported_with_the_ones_that_exist() {
    let Some(renderer) = renderer(SIZE) else {
        return;
    };
    let settings = Settings {
        gpu: Some("Voodoo 2".to_owned()),
        ..Settings::default()
    };
    let error = Offscreen::new(SIZE, &settings).err().unwrap().to_string();
    assert!(error.contains("Voodoo 2"), "{error}");
    assert!(error.contains(&renderer.stats().gpu_name), "{error}");
}

#[test]
fn a_box_around_the_camera_is_invisible() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut frame = empty(point(0, 0, 0));
    frame.boxes = vec![cube(0, 0, 0, [250, 0, 0])];
    assert_close(centre(&renderer.picture(&frame)), BACKGROUND.0);
}

#[test]
fn near_lines_hide_far_ones_in_any_order() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    // Both run along the same row of the picture.
    let line = |z, color| {
        let end = |x| Point {
            offset: Vec3::new(0.0, 0.51, 0.5),
            ..point(x, 0, z)
        };
        Line {
            from: end(-20),
            to: end(20),
            color: Color(color),
        }
    };
    let mut frame = empty(point(0, 0, 0));
    frame.lines = vec![line(-5, [250, 0, 0]), line(-9, [0, 0, 250])];
    assert_close(at(&renderer.picture(&frame), 160, 99), [250, 0, 0]);
    frame.lines.reverse();
    assert_close(at(&renderer.picture(&frame), 160, 99), [250, 0, 0]);
}

#[test]
fn enlarged_images_are_smooth_except_at_their_edges() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    let mut change = image(1, None, [2, 1], [255, 0, 0, 255]);
    change.pixels[1] = [0, 0, 255, 255];
    renderer.change_images(&set(vec![change])).unwrap();
    let mut frame = empty(point(0, 0, 0));
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [255; 4]);
    let pixels = renderer.picture(&frame);
    assert_close(at(&pixels, 0, 100), [255, 0, 0]);
    assert_close(at(&pixels, 319, 100), [0, 0, 255]);
    let [red, _, blue] = at(&pixels, 160, 100);
    assert!(red > 100 && blue > 100, "{red} and {blue}");
}

#[test]
fn overlay_colours_are_exact_and_mix_with_what_is_below() {
    let Some(mut renderer) = renderer(SIZE) else {
        return;
    };
    renderer
        .change_images(&set(vec![image(1, None, [1, 1], [255; 4])]))
        .unwrap();
    let mut frame = empty(point(0, 0, 0));
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [10, 5, 7, 255]);
    assert_close(centre(&renderer.picture(&frame)), [10, 5, 7]);

    // Light adds up in linear numbers. These are the sRGB formulas.
    let linear = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let srgb = |c: f32| ((1.055 * c.powf(1.0 / 2.4) - 0.055) * 255.0).round() as u8;
    // Half transparent, and the colour is already multiplied with that.
    let color = [100, 60, 80];
    let mixed = [0, 1, 2].map(|i| srgb(linear(color[i]) + linear(200) * (1.0 - 128.0 / 255.0)));
    frame.background = Color([200; 3]);
    frame.overlay = Overlay::default();
    add(&mut frame, EVERYWHERE, EVERYWHERE, 1, [100, 60, 80, 128]);
    assert_close(centre(&renderer.picture(&frame)), mixed);
}
