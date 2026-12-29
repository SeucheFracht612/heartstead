//! The contents of the debug overlay.

use std::time::Duration;

use egui::{Color32, Grid, RichText, Sense, Stroke, Window, vec2};
use hs_client::surfaces;
use hs_render_vk::Stats;

use crate::{
    camera::Flyer,
    scene::{Borders, SITES},
    times::{KEPT, Times},
};

/// What the overlay shows and changes.
pub struct View {
    pub flyer: Flyer,
    /// Whether the overlay is visible.
    pub overlay: bool,
    pub borders: Borders,
    pub vsync: bool,
    /// A place in `SITES` to go to next.
    pub jump: Option<usize>,
    pub frame_times: Times,
    pub work_times: Times,
    pub stats: Option<Stats>,
    /// Whether to draw lines around chunks that have just changed.
    pub outlines: bool,
    pub surfaces: surfaces::Stats,
    /// Chunks that have something to see.
    pub shown: usize,
    /// Why the game has ended, if it has.
    pub end: Option<String>,
}

impl View {
    /// Everything that is shown as text, as name and value.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        let flyer = &self.flyer;
        let voxel = flyer.voxel.pos;
        let chunk = voxel.chunk();
        let region = chunk.region();
        // Cut off instead of rounded, so that it never seems to be in the next voxel.
        let [x, y, z] = (flyer.offset.to_array()).map(|n| (n * 1000.0).floor() / 1000.0);
        let yaw = flyer.yaw.to_degrees().round();
        let pitch = flyer.pitch.to_degrees().round();
        let up = if pitch < 0.0 { "down" } else { "up" };
        let speed = flyer.speed;
        let digits = usize::from(speed < 10.0) * 2;
        let frame = self.frame_times.average().as_secs_f64();
        let rate = if frame > 0.0 { 1.0 / frame } else { 0.0 };
        let times = |times: &Times| {
            let (average, longest) = (ms(times.average()), ms(times.longest()));
            format!("{average}, longest {longest}")
        };
        let list = |x: i64, y: i64, z: i64| format!("{x}, {y}, {z}");

        let mut facts = vec![
            (
                "Position",
                format!(
                    "{} + {x:.3}, {y:.3}, {z:.3}",
                    list(voxel.x(), voxel.y(), voxel.z())
                ),
            ),
            ("Space", flyer.voxel.space.0.to_string()),
            ("Chunk", list(chunk.x(), chunk.y(), chunk.z())),
            ("Region", list(region.x(), region.y(), region.z())),
            (
                "Direction",
                format!("{yaw}° right of -z, {}° {up}", pitch.abs()),
            ),
            ("Speed", format!("{speed:.digits$} m/s")),
            (
                "Frame",
                format!("{} ({rate:.0} fps)", times(&self.frame_times)),
            ),
            ("Processor", times(&self.work_times)),
        ];
        let mib = |bytes: u64| bytes >> 20;
        let surfaces = &self.surfaces;
        let (loaded, waiting) = (surfaces.chunks, surfaces.waiting);
        facts.push((
            "Chunks",
            format!("{loaded} loaded, {waiting} waiting, {} to see", self.shown),
        ));
        let mut memory = format!("{} MiB", mib(surfaces.bytes as u64));
        if surfaces.left_out > 0 {
            memory += &format!(", no room for {} chunks", surfaces.left_out);
        }
        facts.push(("Surfaces", memory));
        if surfaces.rounds > 0 {
            let time = ms(surfaces.last_round);
            facts.push(("Last change", format!("visible after {time}")));
        }
        if let Some(end) = &self.end {
            facts.push(("Game over", end.clone()));
        }
        if let Some(stats) = &self.stats {
            let time = stats.gpu_time.map_or("unknown time".to_owned(), ms);
            facts.push(("Graphics", format!("{time} on {}", stats.gpu_name)));
            facts.push((
                "Memory",
                format!(
                    "{} MiB used, {} MiB reserved",
                    mib(stats.memory_used),
                    mib(stats.memory_reserved)
                ),
            ));
        }
        facts
    }
}

fn ms(time: Duration) -> String {
    format!("{:.2} ms", time.as_secs_f64() * 1000.0)
}

pub fn show(ui: &mut egui::Ui, view: &mut View) {
    Window::new("Debug")
        .default_pos([8.0, 8.0])
        .resizable(false)
        .collapsible(false)
        .show(ui.ctx(), |ui| {
            Grid::new("facts").num_columns(2).show(ui, |ui| {
                for (name, value) in view.facts() {
                    ui.label(name);
                    ui.label(RichText::new(value).monospace());
                    ui.end_row();
                }
            });
            graph(ui, &view.frame_times);

            ui.horizontal(|ui| {
                ui.label("Borders");
                for (borders, name) in [
                    (Borders::None, "None"),
                    (Borders::Chunks, "Chunks"),
                    (Borders::Regions, "Regions"),
                ] {
                    ui.selectable_value(&mut view.borders, borders, name);
                }
            });
            ui.checkbox(&mut view.vsync, "Wait for the screen (vsync)");
            ui.checkbox(&mut view.outlines, "Outline chunks that have just changed");
            ui.horizontal_wrapped(|ui| {
                for (site, (name, _)) in SITES.iter().enumerate() {
                    if ui.button(*name).clicked() {
                        view.jump = Some(site);
                    }
                }
            });
            ui.separator();
            ui.label(
                "Hold the right mouse button to look around.\n\
                 W A S D, Space, and Shift to fly, Ctrl to fly faster.\n\
                 The mouse wheel changes the speed.\n\
                 E blasts a hole where you look.\n\
                 F3 hides this window, F4 changes the borders, F5 switches vsync.\n\
                 F6 outlines chunks that have just changed.\n\
                 1 to 8 jump to another place.",
            );
        });
}

/// One bar per frame. The line marks 60 frames per second.
fn graph(ui: &mut egui::Ui, times: &Times) {
    /// The time that fills the whole height, in seconds.
    const FULL: f32 = 1.0 / 30.0;
    let (area, _) = ui.allocate_exact_size(vec2(KEPT as f32, 50.0), Sense::hover());
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, Color32::from_black_alpha(120));
    for (i, time) in times.iter().enumerate() {
        let share = (time.as_secs_f32() / FULL).min(1.0);
        let color = if share <= 0.55 {
            Color32::from_rgb(90, 200, 90)
        } else {
            Color32::from_rgb(230, 110, 60)
        };
        let x = area.left() + i as f32 + 0.5;
        let top = area.bottom() - share * area.height();
        painter.vline(x, top..=area.bottom(), Stroke::new(1.0, color));
    }
    let middle = Stroke::new(1.0, Color32::from_white_alpha(90));
    painter.hline(area.x_range(), area.center().y, middle);
}
