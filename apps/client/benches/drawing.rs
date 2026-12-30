//! Measures how long a picture at 1080p takes, for the processor and for the graphics card, and
//! how fast the world around a player appears.
//!
//! Run with `cargo bench -p client`. Takes about half a minute and needs a graphics card. Results
//! are recorded in `docs/project_status.md`.

use std::{
    error::Error,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

use client::{
    Button, Client, Hold, Input,
    game::{self, Game},
    tools::Size,
    world::{Opened, Start},
};
use glam::Vec3;
use hs_core::{
    pos::{ChunkPos, InSpace, SpaceId, VoxelPos},
    rng::{Rng, Seed},
};
use hs_render::{
    Around, Box3, Color, Detail, Frame, ImageChanges, Line, Mesher, Point, RenderError, Renderer,
    limits,
};
use hs_render_headless::Headless;
use hs_render_vk::{Offscreen, Settings, Stats};
use hs_world::{
    chunk::Chunk,
    grid::{DEFAULT_MAX_REFINED, Grid, Rules},
    material::MaterialId,
};

const SIZE: [u32; 2] = [1920, 1080];
const STEP: f64 = 1.0 / 60.0;
const FRAMES: usize = 600;
/// Not even the fullest picture may take longer than this, for either of the two.
const LIMIT: Duration = Duration::from_micros(16_667);
/// Everything in view: 25 by 25 chunks, 17 high.
const FULL_VIEW: usize = 25 * 25 * 17;

/// Draws the same kind of picture many times. `false` if it was too slow.
fn measure(
    name: &str,
    renderer: &mut Offscreen,
    mut draw: impl FnMut(&mut Offscreen) -> Result<(), RenderError>,
) -> Result<bool, RenderError> {
    let (mut processor, mut graphics) = (vec![], vec![]);
    for i in 0..FRAMES {
        let start = Instant::now();
        draw(renderer)?;
        let time = start.elapsed();
        let stats = renderer.stats();
        // The first pictures still set things up.
        if i >= FRAMES / 10 {
            processor.push(time.saturating_sub(stats.waited));
            graphics.extend(stats.gpu_time);
        }
    }
    Ok(print(name, &mut processor, &mut graphics))
}

/// Prints how long pictures took. `false` if that was too long.
fn print(name: &str, processor: &mut [Duration], graphics: &mut [Duration]) -> bool {
    let mut fine = true;
    let mut text = format!("{name:<44}");
    for (what, times) in [("processor", processor), ("graphics", graphics)] {
        times.sort();
        let at = |share: f64| times[(times.len() as f64 * share) as usize];
        let (middle, slow) = (at(0.5), at(0.99));
        fine &= middle < LIMIT;
        text += &format!("  {what} {:6.2} ms (99 %: {:6.2})", ms(middle), ms(slow));
    }
    println!("{text}");
    fine
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

/// How long one thread needs for the surfaces of some kinds of chunks.
fn make_meshes() -> Result<(), Box<dyn Error>> {
    let here = |x: i64, y: i64, z: i64| InSpace {
        space: SpaceId::DEFAULT,
        pos: ChunkPos::new(x, y, z).expect("it is close to the origin"),
    };
    let worldgen = opened()?.loaded.worldgen;
    let from_terrain = |at: InSpace<ChunkPos>| worldgen.chunk(at.pos).expect("it can be made");
    let checkered = |_: InSpace<ChunkPos>| {
        let solids: Vec<_> = (0..32_768)
            .map(|i| MaterialId(((i + i / 32 + i / 1024) % 2) as u16))
            .collect();
        Chunk::from_solids(&solids)
    };
    let columns = 24;
    type Fill<'a> = &'a dyn Fn(InSpace<ChunkPos>) -> Chunk;
    let kinds: [(&str, i64, Fill, Detail); 4] = [
        (
            "hills, and caves close to them",
            0,
            &from_terrain,
            Detail::FULL,
        ),
        ("caves", -1, &from_terrain, Detail::FULL),
        (
            "hills with half the detail",
            0,
            &from_terrain,
            Detail::FULL.coarser().expect("there is less"),
        ),
        (
            "nothing but corners, the worst case",
            0,
            &checkered,
            Detail::FULL,
        ),
    ];
    let mut mesher = Mesher::new();
    for (name, y, content, detail) in kinds {
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        for (x, z) in (0..columns * columns).map(|i| (i % columns, i / columns)) {
            for y in y - 1..=y + 1 {
                let at = here(x, y, z);
                grid.insert(at, content(at));
            }
        }
        let all: Vec<_> = (grid.positions())
            .filter(|at| at.pos.y() == y)
            .filter_map(|at| Around::of(&grid, at))
            .collect();
        let (mut times, mut quads, mut bytes) = (vec![], 0, 0);
        for around in &all {
            let start = Instant::now();
            let mesh = mesher.mesh(around, detail);
            times.push(start.elapsed());
            quads += mesh.quads().len();
            bytes += mesh.bytes();
        }
        times.sort();
        let average = times.iter().sum::<Duration>() / times.len() as u32;
        println!(
            "{name:<44}  {:6.2} ms per chunk (longest {:6.2})  {:7} rectangles, {:4} KiB",
            ms(average),
            ms(*times.last().expect("there are chunks")),
            quads / all.len(),
            (bytes / all.len()) >> 10,
        );
    }
    Ok(())
}

/// Plays like a real player: loads everything in view, looks around, flies, and digs.
fn play() -> Result<bool, Box<dyn Error>> {
    let mut renderer = Offscreen::new(SIZE, &Settings::default())?;
    let settings = game::Settings::default();
    let start = Instant::now();
    let mut client = Client::new(Game::start(opened()?, settings)?);
    client.input(Input::ToggleOverlay);
    // So that they stay in the air until the ground is there.
    client.fly(Some(1.0));
    let mut fine = true;

    let mut frames = Frames::default();
    let complete = |client: &Client| {
        client.game().grid().positions().count() == FULL_VIEW && client.game().surfaces().is_quiet()
    };
    let mut first = None;
    while !complete(&client) {
        frames.draw(&mut client, &mut renderer)?;
        if first.is_none() && client.view.shown > 0 {
            first = Some(start.elapsed());
        }
    }
    let (first, all) = (first.unwrap_or_default(), start.elapsed());
    let stats = client.game().surfaces().stats();
    println!(
        "{FULL_VIEW} chunks with {} threads: something after {:.0} ms, everything after {:.0} ms",
        settings.threads,
        ms(first),
        ms(all),
    );
    println!(
        "{} chunks have something to see, in {:.1} MiB",
        client.view.shown,
        stats.bytes as f64 / f64::from(1 << 20)
    );
    fine &= frames.print("while everything appears");

    let mut frames = Frames::default();
    for i in 0..FRAMES {
        client.view.look.yaw = i as f32 / FRAMES as f32 * std::f32::consts::TAU;
        frames.draw(&mut client, &mut renderer)?;
    }
    fine &= frames.print("full view, looking around");

    for speed in [50.0, 200.0] {
        // In real time, because the server is, too.
        client.view.look.yaw = 0.0;
        client.fly(Some(speed));
        client.input(Input::Hold(Hold::Forward, true));
        let (mut frames, mut most) = (Frames::default(), 0);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            frames.draw(&mut client, &mut renderer)?;
            most = most.max(FULL_VIEW.saturating_sub(client.view.surfaces.chunks));
        }
        client.input(Input::Hold(Hold::Forward, false));
        let start = Instant::now();
        while !complete(&client) {
            frames.draw(&mut client, &mut renderer)?;
        }
        fine &= frames.print(&format!("flying with {speed} m/s"));
        println!(
            "    at most {most} chunks behind, {:.0} ms to catch up",
            ms(start.elapsed())
        );
    }

    // Down to the ground, where there is something to hit. The first click captures the mouse.
    client.fly(None);
    client.input(Input::Go(0));
    // Straight down, because there is always something below whoever stands. Beside them, there
    // may be a cave.
    client.view.look.pitch = -std::f32::consts::FRAC_PI_2;
    client.input(Input::Button(Button::Left, true));
    client.input(Input::Button(Button::Left, false));
    let mut frames = Frames::default();
    let start = Instant::now();
    let is_back = |client: &Client| (client.view.feet).is_some_and(|at| at.x == 0.5);
    while !is_back(&client) {
        if start.elapsed() > Duration::from_secs(10) {
            return Err("the player never comes back".into());
        }
        frames.draw(&mut client, &mut renderer)?;
    }
    // The server decides about the rough hole. Everything else is visible before it knows.
    for (name, size) in [("voxel", Size::Voxel), ("rough hole", Size::Hole)] {
        client.view.size = size;
        let (mut times, mut rounds) = (vec![], vec![]);
        for _ in 0..40 {
            let stands = |client: &Client| {
                let player = client.game().player();
                player.is_some_and(|player| player.body().on_ground)
            };
            // Not always at the same moment of a tick, and never before they fall into the hole.
            for _ in 0..5 + times.len() % 7 {
                frames.draw(&mut client, &mut renderer)?;
            }
            let start = Instant::now();
            while !(complete(&client) && stands(&client)) {
                if start.elapsed() > Duration::from_secs(10) {
                    return Err("the player never lands".into());
                }
                frames.draw(&mut client, &mut renderer)?;
            }
            let before = client.game().surfaces().stats().rounds;
            let start = Instant::now();
            client.input(Input::Button(Button::Left, true));
            client.input(Input::Button(Button::Left, false));
            while client.game().surfaces().stats().rounds == before {
                if start.elapsed() > Duration::from_secs(2) {
                    return Err("the hole never appears".into());
                }
                frames.draw(&mut client, &mut renderer)?;
            }
            times.push(start.elapsed());
            rounds.push(client.game().surfaces().stats().last_round);
        }
        times.sort();
        rounds.sort();
        println!(
            "a dug {name:<10} is visible after {:4.1} ms (longest {:4.1}), \
             {:4.1} ms (longest {:4.1}) of that for its surface",
            ms(times[times.len() / 2]),
            ms(times[times.len() - 1]),
            ms(rounds[rounds.len() / 2]),
            ms(rounds[rounds.len() - 1]),
        );
    }
    fine &= frames.print("while digging");
    println!(
        "{} mistakes found by Vulkan",
        renderer.problems().list().len()
    );
    Ok(fine)
}

/// Draws in real time, at 144 pictures per second.
struct Frames {
    last: Instant,
    processor: Vec<Duration>,
    graphics: Vec<Duration>,
}

impl Default for Frames {
    fn default() -> Self {
        Self {
            last: Instant::now(),
            processor: vec![],
            graphics: vec![],
        }
    }
}

impl Frames {
    fn draw(&mut self, client: &mut Client, renderer: &mut Offscreen) -> Result<(), RenderError> {
        const PACE: Duration = Duration::from_micros(6_944);
        let start = Instant::now();
        client.frame((start - self.last).as_secs_f64(), SIZE, 1.0, renderer)?;
        self.last = start;
        let (time, stats) = (start.elapsed(), renderer.stats());
        self.processor.push(time.saturating_sub(stats.waited));
        self.graphics.extend(stats.gpu_time);
        std::thread::sleep(PACE.saturating_sub(time));
        Ok(())
    }

    fn print(&mut self, name: &str) -> bool {
        print(name, &mut self.processor, &mut self.graphics)
    }
}

/// As many boxes and lines as one picture may contain, all of them in view.
fn full() -> (Vec<Box3>, Vec<Line>) {
    let mut rng = Rng::new(Seed(1));
    let mut number = |low: f32, high: f32| low + rng.unit_f32() * (high - low);
    let voxel = VoxelPos::new(0, 0, 0).unwrap();
    let mut point = || {
        let far = number(5.0, 100.0);
        let place = [number(-0.6, 0.6), number(-0.4, 0.4)].map(|n| n * far);
        let offset = Vec3::new(place[0], place[1], -far);
        Point { voxel, offset }
    };
    let color = |i: usize| Color([i as u8, (i >> 4) as u8, (i >> 8) as u8]);
    let boxes = (0..limits::BOXES).map(|i| Box3 {
        at: point(),
        size: Vec3::splat(0.2 + (i % 8) as f32 * 0.1),
        color: color(i),
    });
    let boxes = boxes.collect();
    let lines = (0..limits::LINES).map(|i| {
        let from = point();
        let to = Point {
            offset: from.offset + Vec3::new(1.0, (i % 3) as f32 - 1.0, 0.5),
            ..from
        };
        let color = color(i);
        Line { from, to, color }
    });
    (boxes, lines.collect())
}

fn run() -> Result<bool, Box<dyn Error>> {
    let mut renderer = Offscreen::new(SIZE, &Settings::default())?;
    let Stats { gpu_name, .. } = renderer.stats();
    println!("{}x{} on {gpu_name}", SIZE[0], SIZE[1]);

    let mut client = small_client()?;
    let mut fine = measure("client with overlay", &mut renderer, |renderer| {
        client.frame(STEP, SIZE, 1.0, renderer)?;
        client.measured(
            Duration::from_millis(7),
            Duration::from_millis(1),
            renderer.stats(),
        );
        Ok(())
    })?;
    client.input(Input::ToggleOverlay);
    fine &= measure("client without overlay", &mut renderer, |renderer| {
        client.frame(STEP, SIZE, 1.0, renderer).map(drop)
    })?;

    // The overlay of a real client, on top of the fullest picture.
    let mut headless = Headless::new(SIZE);
    let mut client = small_client()?;
    let mut renderer = Offscreen::new(SIZE, &Settings::default())?;
    for _ in 0..3 {
        client.frame(STEP, SIZE, 1.0, &mut headless)?;
    }
    let shown = headless.last().ok_or("nothing was drawn")?.clone();
    // Its images are not needed for the measurement, only something with the same names.
    renderer.change_images(&stand_ins(&shown))?;
    let (boxes, lines) = full();
    let frame = Frame {
        meshes: vec![],
        boxes,
        lines,
        ..shown
    };
    fine &= measure(
        "65,536 boxes, 65,536 lines, and overlay",
        &mut renderer,
        |r| r.draw(&frame).map(drop),
    )?;
    make_meshes()?;
    fine &= play()?;
    Ok(fine)
}

/// What the client loads when it is started normally.
fn opened() -> Result<Opened, Box<dyn Error>> {
    let mods = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    xtask::build_mods(&mods)?;
    Ok(Opened::new(&Start {
        mods: vec![mods],
        ..Start::default()
    })?)
}

/// Sees almost nothing of the world.
fn small_client() -> Result<Client, Box<dyn Error>> {
    let settings = game::Settings {
        threads: 1,
        radius: 1,
        height: 1,
        ..game::Settings::default()
    };
    Ok(Client::new(Game::start(opened()?, settings)?))
}

fn stand_ins(frame: &Frame) -> ImageChanges {
    let mut images: Vec<_> = frame.overlay.parts.iter().map(|part| part.image).collect();
    images.sort();
    images.dedup();
    let set = images.into_iter().map(|image| hs_render::ImageChange {
        image,
        at: None,
        size: [512, 512],
        pixels: vec![[200; 4]; 512 * 512],
    });
    ImageChanges {
        set: set.collect(),
        remove: vec![],
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("FAILED: a picture took longer than {LIMIT:?}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
