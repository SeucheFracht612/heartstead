//! The contents of the debug overlay, and the cross in the middle of the picture.

use std::{sync::Arc, time::Duration};

use egui::{Align2, Color32, Grid, RichText, ScrollArea, Sense, Stroke, Window, vec2};
use glam::DVec3;
use hs_client::surfaces;
use hs_core::pos::InSpace;
use hs_mod::Content;
use hs_render_vk::Stats;
use hs_server::{ModStatus, Saved, Unmade};
use hs_sim::movement::STEP;
use hs_world::material::MaterialId;

use crate::{
    camera::{self, Look},
    game::{Corrections, SAVED},
    scene::{Borders, SITES},
    times::{KEPT, Times},
    tools::Size,
};

/// What the overlay shows and changes.
pub struct View {
    /// Where the picture is seen from.
    pub eyes: InSpace<DVec3>,
    pub look: Look,
    /// Where the player stands. `None` until the server has said so.
    pub feet: Option<DVec3>,
    /// How fast the player moves, in metres per second.
    pub moving: f64,
    /// How fast the player wants to fly, if they do.
    pub flying: Option<f64>,
    /// How fast they will fly the next time.
    pub flying_speed: f64,
    /// What the tools change at once, and what the right one places.
    pub size: Size,
    pub material: MaterialId,
    /// What the player looks at from close enough to touch it.
    pub aimed: Option<MaterialId>,
    /// Steps that the server has not confirmed yet.
    pub behind: usize,
    pub corrections: Corrections,
    /// Why the server has refused something just now.
    pub refusal: Option<String>,
    /// How all mods that have code were doing a moment ago.
    pub mods: Vec<ModStatus>,
    /// What was missing in the world a moment ago, because the mods could not make it.
    pub unmade: Unmade,
    /// How long ago the world was saved, and what that has written.
    pub saved: Option<(Duration, Saved)>,
    /// What is wrong with the files of the mods, so that the game still uses older ones.
    pub mistake: Option<String>,
    /// Whether the overlay is visible.
    pub overlay: bool,
    pub borders: Borders,
    pub vsync: bool,
    /// A place in `SITES` to go to next.
    pub go: Option<usize>,
    pub frame_times: Times,
    pub work_times: Times,
    pub stats: Option<Stats>,
    /// Whether to draw lines around chunks that have just changed.
    pub outlines: bool,
    /// Whether to show where the fields of a material come from.
    pub inspector: bool,
    pub content: Arc<Content>,
    pub surfaces: surfaces::Stats,
    /// Chunks that have something to see.
    pub shown: usize,
    /// Why the game has ended, if it has.
    pub end: Option<String>,
}

impl View {
    /// Everything that is shown as text, as name and value.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        let place = self.feet.unwrap_or(self.eyes.pos);
        let camera::Voxel { voxel, inside } = camera::Voxel::of(place);
        let chunk = voxel.chunk();
        let region = chunk.region();
        // Cut off instead of rounded, so that it never seems to be in the next voxel.
        let [x, y, z] = (inside.to_array()).map(|n| (n * 1000.0).floor() / 1000.0);
        let yaw = self.look.yaw.to_degrees().round();
        let pitch = self.look.pitch.to_degrees().round();
        let up = if pitch < 0.0 { "down" } else { "up" };
        let speed = |speed: f64| {
            let digits = usize::from(speed < 10.0) * 2;
            format!("{speed:.digits$} m/s")
        };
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
            ("Space", self.eyes.space.0.to_string()),
            (
                "Chunk",
                format!(
                    "{} in region {}",
                    list(chunk.x(), chunk.y(), chunk.z()),
                    list(region.x(), region.y(), region.z())
                ),
            ),
            (
                "Direction",
                format!("{yaw}° right of -z, {}° {up}", pitch.abs()),
            ),
            (
                "Speed",
                match self.flying {
                    Some(wanted) => {
                        format!("{}, flies with {}", speed(self.moving), speed(wanted))
                    }
                    None => speed(self.moving),
                },
            ),
            ("Tools", self.tools()),
            ("Server", self.server()),
            ("Corrected", self.corrected()),
            ("Saved", self.saved()),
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
        if self.unmade.count > 0 {
            facts.push(("Missing", format!("{} chunks", self.unmade.count)));
            let why = self.unmade.last.as_deref();
            facts.extend(why.map(|why| ("", short(why))));
        }
        if surfaces.rounds > 0 {
            let time = ms(surfaces.last_round);
            facts.push(("Last change", format!("visible after {time}")));
        }
        if let Some(refusal) = &self.refusal {
            facts.push(("Refused", refusal.clone()));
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

    /// One line for each mod, and more for what is wrong with it.
    pub fn mods(&self) -> String {
        /// Nobody reads more than this.
        const MAX_LINES: usize = 20;
        let mut lines = vec![];
        for one in self.content.mods() {
            let Some(status) = self.mods.iter().find(|status| status.id == one.id) else {
                lines.push(format!("{}: only data", one.id));
                continue;
            };
            let time = ms(status.time);
            lines.push(match status.failures {
                0 => format!("{}: {time} per tick", one.id),
                1 => format!("{}: {time} per tick, failed once", one.id),
                many => format!("{}: {time} per tick, failed {many} times", one.id),
            });
            lines.extend(status.last.iter().map(|why| format!("  {why}")));
            if !status.off.is_empty() {
                lines.push(format!("  switched off: {}", status.off.join(", ")));
            }
        }
        let more = lines.len().saturating_sub(MAX_LINES);
        lines.truncate(MAX_LINES);
        if more > 0 {
            lines.push(format!("and {more} more lines"));
        }
        let short = lines.iter().map(|line| short(line));
        short.collect::<Vec<_>>().join("\n")
    }

    fn tools(&self) -> String {
        let material = self.content.name(self.material);
        match self.size {
            Size::Cube(1) => format!("single microvoxels, {material}"),
            Size::Cube(edge) => format!("cubes of {edge} microvoxels, {material}"),
            Size::Voxel => format!("whole voxels, {material}"),
            Size::Hole => "rough holes".to_owned(),
        }
    }

    fn server(&self) -> String {
        let steps = self.behind;
        let time = steps as f64 * STEP * 1000.0;
        format!("{time:.0} ms behind ({steps} steps)")
    }

    fn saved(&self) -> String {
        let Some((ago, saved)) = self.saved else {
            return "not yet".to_owned();
        };
        let Saved {
            records,
            bytes,
            time,
        } = saved;
        let (ago, kib, time) = (ago.as_secs(), bytes.div_ceil(1024), ms(time));
        format!("{ago} s ago, {records} records with {kib} KiB in {time}")
    }

    fn corrected(&self) -> String {
        let Corrections { count, last } = self.corrections;
        match last {
            Some(distance) => format!("{count} times, the last by {distance:.2} m"),
            None => format!("{count} times"),
        }
    }
}

/// The first line of a message from a mod, as far as it fits.
fn short(message: &str) -> String {
    const MAX_LENGTH: usize = 80;
    let line = message.lines().next().unwrap_or_default();
    match line.char_indices().nth(MAX_LENGTH) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line.to_owned(),
    }
}

fn ms(time: Duration) -> String {
    format!("{:.2} ms", time.as_secs_f64() * 1000.0)
}

/// Marks what the player points at.
pub fn cross(ui: &mut egui::Ui) {
    const LENGTH: f32 = 7.0;
    let painter = ui.ctx().debug_painter();
    let middle = ui.ctx().content_rect().center();
    // Dark edges, so that it can be seen in front of everything.
    for (width, more, color) in [
        (4.0, 1.0, Color32::from_black_alpha(140)),
        (2.0, 0.0, Color32::from_white_alpha(230)),
    ] {
        let reach = LENGTH + more;
        let stroke = Stroke::new(width, color);
        painter.hline(middle.x - reach..=middle.x + reach, middle.y, stroke);
        painter.vline(middle.x, middle.y - reach..=middle.y + reach, stroke);
    }
}

/// Lists the mods. What is wrong with the files of one is visible even without the overlay,
/// because whoever edits a mod has to see it.
pub fn show_mods(ui: &mut egui::Ui, view: &View) {
    if !view.overlay && view.mistake.is_none() {
        return;
    }
    Window::new("Mods")
        .anchor(Align2::RIGHT_BOTTOM, [-8.0, -8.0])
        .collapsible(false)
        .auto_sized()
        .show(ui.ctx(), |ui| {
            ui.set_max_width(600.0);
            ui.label(RichText::new(view.mods()).monospace());
            if let Some(mistake) = &view.mistake {
                ui.separator();
                ui.label("These are still the mods from before, because the files have mistakes:");
                ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                    ui.label(RichText::new(mistake).monospace());
                });
            }
        });
}

/// Says why the game has ended, whether the overlay is there or not.
pub fn show_end(ui: &mut egui::Ui, view: &View) {
    let Some(end) = &view.end else {
        return;
    };
    Window::new("The game has ended")
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .auto_sized()
        .show(ui.ctx(), |ui| {
            ui.set_max_width(500.0);
            ui.label(RichText::new(end).strong());
            ui.label(SAVED);
        });
}

pub fn show(ui: &mut egui::Ui, view: &mut View) {
    Window::new("Debug")
        .default_pos([8.0, 8.0])
        .resizable(false)
        .collapsible(false)
        .show(ui.ctx(), |ui| {
            // Close together, so that everything fits into a small window.
            let facts = Grid::new("facts").num_columns(2).min_row_height(0.0);
            facts.spacing([10.0, 2.0]).show(ui, |ui| {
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
                        view.go = Some(site);
                    }
                }
            });
            ui.separator();
            ui.label(
                "Click beside this window to play, Escape to get the mouse back.\n\
                 W A S D to walk, Ctrl to sprint, Shift to crouch, Space to jump.\n\
                 Jump against a wall and press Space again to climb it.\n\
                 Crouching stops at edges. Quickly press again to drop.\n\
                 Left digs, right places, the middle button picks a material.\n\
                 The mouse wheel changes the size, or the speed while flying.\n\
                 F starts and stops flying: Space goes up, Shift goes down.\n\
                 F3 hides this window, F4 changes the borders, F5 switches vsync.\n\
                 I shows where the properties of a material come from.\n\
                 F6 outlines changed chunks, 1 to 8 go to another place.",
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
