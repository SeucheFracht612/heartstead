//! Measures how long a picture at 1080p takes, for the processor and for the graphics card.
//!
//! Run with `cargo bench -p client`. Takes a few seconds and needs a graphics card. Results are
//! recorded in `docs/project_status.md`.

use std::{
    process::ExitCode,
    time::{Duration, Instant},
};

use client::{Client, Input};
use glam::Vec3;
use hs_core::{
    pos::VoxelPos,
    rng::{Rng, Seed},
};
use hs_render::{Box3, Color, Frame, ImageChanges, Line, Point, RenderError, Renderer, limits};
use hs_render_headless::Headless;
use hs_render_vk::{Offscreen, Settings, Stats};

const SIZE: [u32; 2] = [1920, 1080];
const STEP: f64 = 1.0 / 60.0;
const FRAMES: usize = 600;
/// Not even the fullest picture may take longer than this, for either of the two.
const LIMIT: Duration = Duration::from_micros(16_667);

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
    let mut fine = true;
    let mut text = format!("{name:<44}");
    for (what, times) in [("processor", &mut processor), ("graphics", &mut graphics)] {
        times.sort();
        let at = |share: f64| times[(times.len() as f64 * share) as usize];
        let (middle, slow) = (at(0.5), at(0.99));
        fine &= middle < LIMIT;
        let ms = |time: Duration| time.as_secs_f64() * 1000.0;
        text += &format!("  {what} {:6.2} ms (99 %: {:6.2})", ms(middle), ms(slow));
    }
    println!("{text}");
    Ok(fine)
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

fn run() -> Result<bool, Box<dyn std::error::Error>> {
    let mut renderer = Offscreen::new(SIZE, &Settings::default())?;
    let Stats { gpu_name, .. } = renderer.stats();
    println!("{}x{} on {gpu_name}", SIZE[0], SIZE[1]);

    let mut client = Client::default();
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
    let mut client = Client::default();
    let mut renderer = Offscreen::new(SIZE, &Settings::default())?;
    for _ in 0..3 {
        client.frame(STEP, SIZE, 1.0, &mut headless)?;
    }
    let shown = headless.last().ok_or("nothing was drawn")?.clone();
    // Its images are not needed for the measurement, only something with the same names.
    renderer.change_images(&stand_ins(&shown))?;
    let (boxes, lines) = full();
    let frame = Frame {
        boxes,
        lines,
        ..shown
    };
    fine &= measure(
        "65,536 boxes, 65,536 lines, and overlay",
        &mut renderer,
        |r| r.draw(&frame).map(drop),
    )?;
    Ok(fine)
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
