//! The whole client, drawing to a renderer that only checks what it gets.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use client::{
    Client, Hold, Input,
    game::{Game, Settings},
    scene::SITES,
    terrain,
};
use hs_core::{
    pos::{ChunkPos, VoxelPos},
    rng::{Rng, Seed},
};
use hs_render::{Drawn, Frame, Mesh, Overlay};
use hs_render_headless::Headless;
use hs_render_vk::Stats;

const SIZE: [u32; 2] = [1280, 720];
const STEP: f64 = 1.0 / 60.0;

struct Tester {
    client: Client,
    renderer: Headless,
}

impl Tester {
    /// Sees almost nothing of the world.
    fn new() -> Self {
        Self::with_view(1, 1)
    }

    fn with_view(radius: u8, height: u8) -> Self {
        let game = Game::start(Settings {
            threads: 2,
            radius,
            height,
        });
        Self {
            client: Client::new(game.unwrap()),
            renderer: Headless::new(SIZE),
        }
    }

    /// Draws frames in real time, because the server runs at its own pace.
    fn play_until(&mut self, what: &str, done: impl Fn(&Client) -> bool) {
        let start = Instant::now();
        while !done(&self.client) {
            assert!(start.elapsed() < Duration::from_secs(30), "never: {what}");
            self.frame();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Waits until the server has sent every chunk in view, and all of them are shown.
    fn arrive(&mut self) {
        let settings = |client: &Client| {
            let center = client.view.flyer.voxel.pos.chunk();
            let settings = client.game().settings();
            let (radius, height) = (i64::from(settings.radius), i64::from(settings.height));
            let along = |center: i64, reach: i64| {
                let all = center - reach..=center + reach;
                all.filter(|n| (ChunkPos::MIN.x()..=ChunkPos::MAX.x()).contains(n))
                    .count()
            };
            along(center.x(), radius) * along(center.y(), height) * along(center.z(), radius)
        };
        self.play_until("everything is there", |client| {
            let grid = client.game().grid();
            let center = client.view.flyer.voxel.pos.chunk();
            grid.positions().count() == settings(client)
                && grid.positions().any(|at| at.pos == center)
                && client.game().surfaces().is_quiet()
        });
        // The outermost chunks have to wait for others.
        let game = self.client.game();
        for at in game.grid().positions() {
            let known = hs_render::Around::of(game.grid(), at).is_some();
            assert!(!known || game.surfaces().is_shown(at), "{at} is missing");
        }
    }

    /// The meshes on the screen, by their place.
    fn meshes(&self) -> BTreeMap<ChunkPos, Mesh> {
        let shown = self.client.game().surfaces().shown().iter();
        let mesh = |id| Mesh::clone(self.renderer.mesh(id).unwrap());
        shown.map(|at| (at.chunk, mesh(at.mesh))).collect()
    }

    fn fact(&self, name: &str) -> Option<String> {
        let facts = self.client.view.facts();
        facts
            .into_iter()
            .find(|(n, _)| *n == name)
            .map(|(_, value)| value)
    }

    fn frame(&mut self) -> &Frame {
        let drawn = self.client.frame(STEP, SIZE, 1.0, &mut self.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
        self.renderer.last().unwrap()
    }

    fn position(&self) -> [f64; 3] {
        let flyer = self.client.view.flyer;
        let pos = flyer.voxel.pos;
        [
            pos.x() as f64 + flyer.offset.x,
            pos.y() as f64 + flyer.offset.y,
            pos.z() as f64 + flyer.offset.z,
        ]
    }
}

#[test]
fn the_overlay_is_there_from_the_start() {
    let mut game = Tester::new();
    let frame = game.frame();
    let at = frame.camera.at.voxel;
    assert_eq!([at.x(), at.y(), at.z()], SITES[0].1);
    assert_eq!(game.renderer.materials(), terrain::COLORS);
    // `egui` measures new windows for one frame before it shows them.
    let frame = game.frame();
    assert!(!frame.overlay.parts.is_empty());
    // Something of the overlay is inside the picture.
    let corner = frame.overlay.vertices[0].pos;
    assert!(corner[0] < 1280.0 && corner[1] < 720.0, "{corner:?}");
}

#[test]
fn the_overlay_can_be_hidden_and_shown_again() {
    let mut game = Tester::new();
    game.frame();
    game.client.input(Input::ToggleOverlay);
    assert!(game.frame().overlay.parts.is_empty());
    game.client.input(Input::ToggleOverlay);
    assert!(!game.frame().overlay.parts.is_empty());
}

#[test]
fn text_follows_the_scale_of_the_system() {
    let height = |scale: f32| {
        let mut game = Tester::new();
        for _ in 0..3 {
            let drawn = game.client.frame(STEP, SIZE, scale, &mut game.renderer);
            assert_eq!(drawn.unwrap(), Drawn::Shown);
        }
        let vertices = &game.renderer.last().unwrap().overlay.vertices;
        vertices.iter().map(|v| v.pos[0]).fold(0.0, f32::max)
    };
    let (small, large) = (height(1.0), height(1.5));
    assert!((large / small - 1.5).abs() < 0.1, "{small} and {large}");
}

#[test]
fn held_keys_move_the_camera_until_they_are_released() {
    let mut game = Tester::new();
    game.frame();
    let start = game.position();
    game.client.input(Input::Hold(Hold::Forward, true));
    (0..60).for_each(|_| _ = game.frame());
    let moved = game.position();
    assert!((start[2] - moved[2] - 10.0).abs() < 0.01, "{moved:?}");
    game.client.input(Input::Hold(Hold::Forward, false));
    game.frame();
    assert_eq!(game.position(), moved);

    for (key, axis, sign) in [
        (Hold::Back, 2, 1.0),
        (Hold::Right, 0, 1.0),
        (Hold::Left, 0, -1.0),
        (Hold::Up, 1, 1.0),
        (Hold::Down, 1, -1.0),
    ] {
        let before = game.position();
        game.client.input(Input::Hold(key, true));
        game.frame();
        game.client.input(Input::Hold(key, false));
        let way = game.position()[axis] - before[axis];
        assert!(way * sign > 0.1, "{key:?} moved by {way}");
    }
}

#[test]
fn one_key_makes_it_faster_but_moves_nothing_alone() {
    let mut game = Tester::new();
    let start = game.position();
    game.client.input(Input::Hold(Hold::Faster, true));
    game.frame();
    assert_eq!(game.position(), start);
    game.client.input(Input::Hold(Hold::Right, true));
    (0..60).for_each(|_| _ = game.frame());
    let way = game.position()[0] - start[0];
    assert!((way - 50.0).abs() < 0.01, "{way}");
}

#[test]
fn losing_the_window_releases_everything() {
    let mut game = Tester::new();
    game.client.input(Input::Hold(Hold::Forward, true));
    game.client.input(Input::RightButton(true));
    game.frame();
    assert!(game.client.looking());
    game.client.input(Input::FocusLost);
    assert!(!game.client.looking());
    let before = game.position();
    game.frame();
    assert_eq!(game.position(), before);
}

#[test]
fn the_mouse_turns_the_camera_only_while_the_right_button_is_held() {
    let mut game = Tester::new();
    // Away from the overlay.
    game.client.input(Input::PointerAt([1200.0, 700.0]));
    let moved = Input::MouseMoved {
        right: 100.0,
        down: 50.0,
    };
    game.client.input(moved);
    let camera = game.frame().camera;
    assert_eq!((camera.yaw, camera.pitch), (0.0, 0.0));
    game.client.input(Input::RightButton(true));
    game.client.input(moved);
    let camera = game.frame().camera;
    assert!((camera.yaw - 0.2).abs() < 1e-6, "{}", camera.yaw);
    assert!((camera.pitch + 0.1).abs() < 1e-6, "{}", camera.pitch);
    game.client.input(Input::RightButton(false));
    game.client.input(moved);
    assert_eq!(game.frame().camera, camera);
}

#[test]
fn the_wheel_changes_the_speed_within_limits() {
    let mut game = Tester::new();
    game.client.input(Input::PointerAt([1200.0, 700.0]));
    game.frame();
    let normal = game.client.view.flyer.speed;
    game.client.input(Input::Wheel(1.0));
    assert!(game.client.view.flyer.speed > normal);
    for (step, low, high) in [(1.0, 1e3, 1e6), (-1.0, 0.01, 1.0)] {
        (0..500).for_each(|_| game.client.input(Input::Wheel(step)));
        let speed = game.client.view.flyer.speed;
        assert!(speed >= low && speed <= high, "{speed}");
    }
}

#[test]
fn every_site_can_be_visited_and_has_something_to_see() {
    let mut game = Tester::with_view(3, 3);
    game.frame();
    for (index, (name, middle)) in SITES.iter().enumerate().rev() {
        game.client.input(Input::Jump(index));
        let frame = game.frame();
        let at = frame.camera.at.voxel;
        assert_eq!([at.x(), at.y(), at.z()], *middle, "{name}");
        let text = game.fact("Position").unwrap();
        assert!(text.contains(&middle[0].to_string()), "{name}");
        game.arrive();
        let meshes = game.meshes();
        assert!(meshes.len() > 10, "{name} has only {}", meshes.len());
        assert!(meshes.values().all(|mesh| !mesh.quads().is_empty()));
        assert_eq!(game.renderer.meshes(), meshes.len(), "{name}");
    }
}

#[test]
fn borders_can_be_switched_on() {
    let mut game = Tester::new();
    assert!(game.frame().lines.is_empty());
    game.client.input(Input::NextBorders);
    let chunks = game.frame().lines.clone();
    game.client.input(Input::NextBorders);
    let regions = game.frame().lines.clone();
    assert!(!chunks.is_empty() && !regions.is_empty() && chunks != regions);
    game.client.input(Input::NextBorders);
    assert!(game.frame().lines.is_empty());
}

#[test]
fn vsync_can_be_switched_with_a_key() {
    let mut game = Tester::new();
    assert!(game.client.view.vsync);
    game.client.input(Input::ToggleVsync);
    assert!(!game.client.view.vsync);
    game.client.input(Input::ToggleVsync);
    assert!(game.client.view.vsync);
}

#[test]
fn the_facts_are_exact_at_negative_positions() {
    let mut game = Tester::new();
    let flyer = &mut game.client.view.flyer;
    flyer.voxel.pos = VoxelPos::new(-1, 64, -536_870_912).unwrap();
    flyer.offset = [0.999_999, 0.25, 0.0].into();
    flyer.yaw = 1.0;
    flyer.pitch = -0.5;
    let (frame, work) = (Duration::from_micros(8_000), Duration::from_micros(500));
    game.client.measured(
        frame,
        work,
        Stats {
            gpu_name: "Test Card".to_owned(),
            gpu_time: Some(Duration::from_micros(1_250)),
            waited: Duration::ZERO,
            memory_used: 3 << 20,
            memory_reserved: 64 << 20,
        },
    );
    let surfaces = &mut game.client.view.surfaces;
    surfaces.chunks = 27;
    surfaces.waiting = 3;
    surfaces.bytes = 5 << 20;
    surfaces.left_out = 2;
    surfaces.rounds = 1;
    surfaces.last_round = Duration::from_micros(12_340);
    game.client.view.shown = 9;
    let facts = game.client.view.facts();
    for (name, expected) in [
        ("Chunks", "27 loaded, 3 waiting, 9 to see"),
        ("Surfaces", "5 MiB, no room for 2 chunks"),
        ("Last change", "visible after 12.34 ms"),
        // Cut off instead of rounded, so that it never shows the wrong voxel.
        ("Position", "-1, 64, -536870912 + 0.999, 0.250, 0.000"),
        ("Space", "0"),
        ("Chunk", "-1, 2, -16777216"),
        ("Region", "-1, 0, -2097152"),
        ("Direction", "57° right of -z, 29° down"),
        ("Speed", "10 m/s"),
        ("Frame", "8.00 ms, longest 8.00 ms (125 fps)"),
        ("Processor", "0.50 ms, longest 0.50 ms"),
        ("Graphics", "1.25 ms on Test Card"),
        ("Memory", "3 MiB used, 64 MiB reserved"),
    ] {
        let found = facts
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, value)| value.as_str());
        assert_eq!(found, Some(expected), "{name}");
    }
}

/// Clicks its way down the left side of the overlay until something has happened, and returns how
/// far down that was.
fn click_until(game: &mut Tester, scale: f32, done: impl Fn(&Client) -> bool) -> f64 {
    let frame = |game: &mut Tester| {
        let drawn = game.client.frame(STEP, SIZE, scale, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Shown);
    };
    (0..3).for_each(|_| frame(game));
    let mut y = 0.0;
    while !done(&game.client) {
        y += 4.0;
        assert!(y < 720.0, "nothing happened");
        let x = 30.0 * f64::from(scale);
        game.client.input(Input::PointerAt([x, y]));
        frame(game);
        game.client.input(Input::LeftButton(true));
        frame(game);
        game.client.input(Input::LeftButton(false));
        frame(game);
    }
    y
}

#[test]
fn the_overlay_reacts_to_clicks_at_any_scale() {
    let mut found = vec![];
    for scale in [1.0, 1.4] {
        let mut game = Tester::new();
        found.push(click_until(&mut game, scale, |client| !client.view.vsync));
        // The first button of the second row.
        click_until(&mut game, scale, |client| {
            client.view.flyer.voxel.pos.z() > 0
        });
        let at = game.client.view.flyer.voxel.pos;
        let edge = SITES.iter().find(|(name, _)| *name == "Edge +z").unwrap().1;
        assert_eq!([at.x(), at.y(), at.z()], edge);
    }
    // The larger the text, the further down.
    assert!((found[1] / found[0] - 1.4).abs() < 0.05, "{found:?}");
}

const ON_THE_OVERLAY: Input = Input::PointerAt([100.0, 100.0]);
const BESIDE_THE_OVERLAY: Input = Input::PointerAt([1200.0, 700.0]);

#[test]
fn the_mouse_does_one_thing_at_a_time() {
    let mut game = Tester::new();
    (0..3).for_each(|_| _ = game.frame());
    let speed = game.client.view.flyer.speed;
    game.client.input(ON_THE_OVERLAY);
    game.frame();
    game.client.input(Input::Wheel(1.0));
    assert_eq!(game.client.view.flyer.speed, speed);
    game.client.input(Input::RightButton(true));
    assert!(!game.client.looking());
    game.client.input(Input::RightButton(false));

    // While looking around, everything belongs to the camera.
    game.client.input(BESIDE_THE_OVERLAY);
    game.frame();
    game.client.input(Input::RightButton(true));
    assert!(game.client.looking());
    game.client.input(ON_THE_OVERLAY);
    game.frame();
    game.client.input(Input::Wheel(1.0));
    assert!(game.client.view.flyer.speed > speed);
    let before = game.frame().overlay.clone();
    game.client.input(Input::PointerAt([400.0, 300.0]));
    game.client.input(Input::PointerAt([100.0, 20.0]));
    game.client.input(Input::LeftButton(true));
    game.frame();
    game.client.input(Input::PointerAt([500.0, 220.0]));
    (0..2).for_each(|_| _ = game.frame());
    let left = |overlay: &Overlay| overlay.vertices.iter().map(|v| v.pos[0] as i32).min();
    assert_eq!(
        left(&game.frame().overlay),
        left(&before),
        "the overlay was dragged"
    );
}

#[test]
fn a_button_released_while_looking_around_is_released() {
    let mut game = Tester::new();
    (0..3).for_each(|_| _ = game.frame());
    game.client.input(BESIDE_THE_OVERLAY);
    game.client.input(Input::LeftButton(true));
    game.frame();
    game.client.input(Input::RightButton(true));
    game.client.input(Input::LeftButton(false));
    game.frame();
    game.client.input(Input::RightButton(false));
    game.client.input(ON_THE_OVERLAY);
    (0..2).for_each(|_| _ = game.frame());
    // The overlay ignores the wheel while it thinks that something is being dragged.
    let speed = game.client.view.flyer.speed;
    game.client.input(Input::Wheel(1.0));
    assert_eq!(game.client.view.flyer.speed, speed);
}

#[test]
fn a_jump_keeps_the_speed_but_not_the_direction() {
    let mut game = Tester::new();
    game.client.view.flyer.speed = 123.0;
    game.client.view.flyer.yaw = 1.0;
    game.client.input(Input::Jump(1));
    game.frame();
    let flyer = game.client.view.flyer;
    assert_eq!((flyer.speed, flyer.yaw), (123.0, 0.0));
}

#[test]
fn a_minimized_window_leaves_the_overlay_where_it_was() {
    let mut game = Tester::new();
    (0..60).for_each(|_| _ = game.frame());
    // Moves the overlay by its title.
    game.client.input(Input::PointerAt([100.0, 20.0]));
    game.frame();
    game.client.input(Input::LeftButton(true));
    game.frame();
    game.client.input(Input::PointerAt([400.0, 120.0]));
    game.frame();
    game.client.input(Input::LeftButton(false));
    game.client.input(Input::PointerGone);
    (0..60).for_each(|_| _ = game.frame());
    let left = |frame: &Frame| frame.overlay.vertices.iter().map(|v| v.pos[0] as i32).min();
    let before = left(game.frame());
    assert!(before > Some(200), "it did not move: {before:?}");

    game.renderer.resize([0, 0]);
    let drawn = game.client.frame(STEP, [0, 0], 1.0, &mut game.renderer);
    assert_eq!(drawn.unwrap(), Drawn::Skipped);
    game.renderer.resize(SIZE);
    assert_eq!(left(game.frame()), before);
}

#[test]
fn starting_minimized_loses_nothing() {
    let mut game = Tester::new();
    game.renderer.resize([0, 0]);
    for _ in 0..10 {
        let drawn = game.client.frame(STEP, [0, 0], 1.0, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Skipped);
    }
    game.renderer.resize(SIZE);
    game.frame();
    assert!(!game.frame().overlay.parts.is_empty());
}

#[test]
fn no_input_ever_leads_to_a_refused_frame() {
    let holds = [
        Hold::Forward,
        Hold::Back,
        Hold::Left,
        Hold::Right,
        Hold::Up,
        Hold::Down,
        Hold::Faster,
    ];
    let sizes = [
        SIZE,
        [0, 0],
        [1, 1],
        [5, 3000],
        [3840, 2160],
        [300, 0],
        [200, 100],
    ];
    for seed in 0..8 {
        let mut rng = Rng::new(Seed(seed));
        let mut game = Tester::new();
        let (mut size, mut scale) = (SIZE, 1.0);
        for step in 0..1_500 {
            for _ in 0..rng.below(4) {
                let on = rng.below(2) == 0;
                let far = f64::from(rng.unit_f32()) * 3_000.0 - 500.0;
                let other = f64::from(rng.unit_f32()) * 2_000.0 - 500.0;
                let input = match rng.below(16) {
                    0..4 => Input::Hold(holds[rng.below(7) as usize], on),
                    4 => Input::ToggleOverlay,
                    5 => Input::NextBorders,
                    6 => Input::Jump(rng.below(20) as usize),
                    7 => Input::MouseMoved {
                        right: far,
                        down: other,
                    },
                    8 => Input::PointerAt([far, other]),
                    9 => Input::PointerGone,
                    10 => Input::LeftButton(on),
                    11 => Input::RightButton(on),
                    12 => Input::Wheel(if on { 3.0 } else { -2.0 }),
                    13 => Input::Blast,
                    14 => Input::ToggleOutlines,
                    _ => Input::FocusLost,
                };
                game.client.input(input);
            }
            if rng.below(20) == 0 {
                size = sizes[rng.below(sizes.len() as u32) as usize];
                scale = [1.0, 1.25, 2.0, 3.0][rng.below(4) as usize];
                game.renderer.resize(size);
            }
            let seconds = f64::from(rng.unit_f32()) * 0.1;
            let drawn = game.client.frame(seconds, size, scale, &mut game.renderer);
            match drawn {
                Ok(drawn) => assert_eq!(drawn == Drawn::Skipped, size.contains(&0)),
                Err(error) => panic!("seed {seed}, step {step}: {error}"),
            }
        }
    }
}

#[test]
fn a_blast_leaves_a_hole_that_is_still_there_after_a_long_flight() {
    let mut game = Tester::with_view(4, 2);
    game.arrive();
    let untouched = game.meshes();
    // Down, a bit forward.
    game.client.view.flyer.pitch = -1.2;
    game.client.input(Input::ToggleOutlines);
    game.client.input(Input::Blast);
    let stats = |client: &Client| client.game().surfaces().stats();
    game.play_until("the hole is there", |client| stats(client).rounds == 1);
    assert!(!game.frame().lines.is_empty(), "nothing is outlined");
    // Only for a moment.
    (0..40).for_each(|_| _ = game.frame());
    assert!(game.frame().lines.is_empty(), "it stays outlined");
    game.arrive();
    let blasted = game.meshes();
    let changed = blasted
        .iter()
        .filter(|(at, mesh)| untouched.get(at) != Some(mesh));
    let changed: Vec<_> = changed.map(|(at, _)| *at).collect();
    assert!((1..=4).contains(&changed.len()), "{changed:?}");
    let time = game.fact("Last change").unwrap();
    assert!(time.starts_with("visible after "), "{time}");

    // Fast and far, so that nothing of it stays loaded, and back.
    let home = game.client.view.flyer;
    game.client.view.flyer.speed = 400.0;
    for key in [Hold::Right, Hold::Left] {
        game.client.input(Input::Hold(key, true));
        let mut longest = 0;
        for _ in 0..120 {
            game.frame();
            std::thread::sleep(Duration::from_millis(5));
            longest = longest.max(stats(&game.client).chunks);
        }
        // The server may have sent the new ones before it takes the old ones away.
        assert!(longest < 3 * 9 * 9 * 5, "{longest} chunks are loaded");
        game.client.input(Input::Hold(key, false));
        game.arrive();
        let far = key == Hold::Right;
        assert_eq!(
            game.client
                .game()
                .grid()
                .chunk(home_chunk(&home, changed[0]))
                .is_none(),
            far
        );
    }
    game.client.view.flyer = home;
    game.arrive();
    let now = game.meshes();
    let center = home.voxel.pos.chunk();
    for (at, old) in &blasted {
        let new = now.get(at).expect("everything is still there");
        // Further away, the detail also depends on where the camera comes from.
        if at.distance_squared(center) <= 2 * 2 {
            assert!(old == new, "{at} looks different now");
        }
    }
    assert!(
        changed
            .iter()
            .any(|at| at.distance_squared(center) <= 2 * 2)
    );
    // Nothing is left of what was far away.
    assert_eq!(game.renderer.meshes(), now.len());
    let bytes: usize = now.values().map(|mesh| mesh.bytes()).sum();
    assert_eq!(stats(&game.client).bytes, bytes);
}

fn home_chunk(home: &client::camera::Flyer, pos: ChunkPos) -> hs_core::pos::InSpace<ChunkPos> {
    hs_core::pos::InSpace {
        space: home.voxel.space,
        pos,
    }
}

#[test]
fn the_world_goes_on_while_the_window_is_minimized() {
    let mut game = Tester::with_view(3, 2);
    game.renderer.resize([0, 0]);
    let start = Instant::now();
    while !game.client.game().surfaces().is_quiet() || game.client.view.surfaces.chunks < 7 * 7 * 5
    {
        assert!(start.elapsed() < Duration::from_secs(30));
        let drawn = game.client.frame(STEP, [0, 0], 1.0, &mut game.renderer);
        assert_eq!(drawn.unwrap(), Drawn::Skipped);
        std::thread::sleep(Duration::from_millis(1));
    }
    game.renderer.resize(SIZE);
    assert!(!game.frame().meshes.is_empty());
}

#[test]
fn a_blast_into_nothing_is_no_problem() {
    let mut game = Tester::new();
    // Nothing is loaded yet, and later, there is only sky.
    game.client.input(Input::Blast);
    game.frame();
    game.client.view.flyer.pitch = 1.5;
    game.arrive();
    game.client.input(Input::Blast);
    for _ in 0..30 {
        game.frame();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(game.client.view.surfaces.rounds, 0);
    assert_eq!(game.client.view.end, None);
    assert_eq!(game.fact("Game over"), None);
}
