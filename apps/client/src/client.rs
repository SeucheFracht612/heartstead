use std::{
    collections::{BTreeSet, VecDeque},
    time::Duration,
};

use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase};
use glam::dvec3;
use hs_core::pos::ChunkPos;
use hs_render::{Color, Drawn, Frame, RenderError, Renderer};
use hs_render_vk::Stats;

use crate::{
    camera::Flyer,
    game::Game,
    overlay::{self, View},
    scene::{self, Borders},
    terrain,
    times::Times,
    ui::Ui,
};

/// What a held key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hold {
    Forward,
    Back,
    Left,
    Right,
    Up,
    Down,
    Faster,
}

/// Something that the player did. Fixed keys until the real controls exist.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Hold(Hold, bool),
    /// Shows or hides the debug overlay.
    ToggleOverlay,
    NextBorders,
    ToggleVsync,
    /// Shows or hides lines around chunks that have just changed.
    ToggleOutlines,
    /// Blasts a hole where the camera looks.
    Blast,
    /// Jumps to one of the places in `scene::SITES`.
    Jump(usize),
    /// The mouse moved by some pixels, even if the pointer is hidden or at the edge of the screen.
    MouseMoved {
        right: f64,
        down: f64,
    },
    /// The pointer is now here, in pixels from the top left corner of the window.
    PointerAt([f64; 2]),
    PointerGone,
    LeftButton(bool),
    /// While this one is held, the mouse turns the camera.
    RightButton(bool),
    /// Steps away from the player.
    Wheel(f32),
    FocusLost,
}

/// Radians per pixel.
const MOUSE_SPEED: f64 = 0.002;
/// From the top to the bottom of the picture, in radians.
const FIELD_OF_VIEW: f32 = 1.2;
/// The slowest and fastest flight, in metres per second.
const SPEEDS: (f64, f64) = (0.05, 100_000.0);

/// How long the lines around a changed chunk are visible, in seconds, and for how many chunks.
const OUTLINE_TIME: f64 = 0.5;
const MAX_OUTLINES: usize = 1_000;

pub struct Client {
    pub view: View,
    game: Game,
    ui: Ui,
    /// Whether the renderer knows the colours of the materials.
    colored: bool,
    blast: bool,
    /// Chunks that have just changed, and for how long that will still be visible.
    outlines: VecDeque<(ChunkPos, f64)>,
    held: BTreeSet<Hold>,
    looking: bool,
    /// In pixels.
    pointer: [f64; 2],
    scale: f32,
}

impl Client {
    pub fn new(game: Game) -> Self {
        Self {
            view: View {
                flyer: Flyer::new(scene::site(0)),
                overlay: true,
                borders: Borders::None,
                vsync: true,
                jump: None,
                frame_times: Times::default(),
                work_times: Times::default(),
                stats: None,
                outlines: false,
                surfaces: game.surfaces().stats(),
                shown: 0,
                end: None,
            },
            game,
            ui: Ui::default(),
            colored: false,
            blast: false,
            outlines: VecDeque::new(),
            held: BTreeSet::new(),
            looking: false,
            pointer: [0.0; 2],
            scale: 1.0,
        }
    }

    pub fn game(&self) -> &Game {
        &self.game
    }

    pub fn input(&mut self, input: Input) {
        match input {
            Input::Hold(key, true) => _ = self.held.insert(key),
            Input::Hold(key, false) => _ = self.held.remove(&key),
            Input::ToggleOverlay => self.view.overlay = !self.view.overlay,
            Input::NextBorders => self.view.borders = self.view.borders.next(),
            Input::ToggleVsync => self.view.vsync = !self.view.vsync,
            Input::ToggleOutlines => self.view.outlines = !self.view.outlines,
            Input::Blast => self.blast = true,
            Input::Jump(site) => self.view.jump = Some(site),
            Input::MouseMoved { right, down } => {
                if self.looking {
                    let [right, up] = [right, -down].map(|n| (n * MOUSE_SPEED) as f32);
                    self.view.flyer.turn(right, up);
                }
            }
            Input::PointerAt(at) => {
                self.pointer = at;
                self.ui.event(Event::PointerMoved(self.pointer_in_ui()));
            }
            Input::PointerGone => self.ui.event(Event::PointerGone),
            Input::LeftButton(pressed) => {
                // Without the release, the overlay would believe that the button is still held.
                if !(pressed && self.looking) {
                    self.ui.event(Event::PointerButton {
                        pos: self.pointer_in_ui(),
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
            Input::RightButton(pressed) => self.looking = pressed && !self.ui.uses_mouse(),
            Input::Wheel(steps) => {
                if self.ui.uses_mouse() && !self.looking {
                    self.ui.event(Event::MouseWheel {
                        unit: MouseWheelUnit::Line,
                        delta: egui::vec2(0.0, steps),
                        phase: TouchPhase::Move,
                        source: MouseWheelSource::Unknown,
                        modifiers: Modifiers::NONE,
                    });
                } else {
                    let speed = self.view.flyer.speed * 1.25f64.powf(steps.into());
                    self.view.flyer.speed = speed.clamp(SPEEDS.0, SPEEDS.1);
                }
            }
            Input::FocusLost => {
                self.held.clear();
                self.looking = false;
                self.ui.event(Event::PointerGone);
            }
        }
    }

    fn pointer_in_ui(&self) -> Pos2 {
        let scale = f64::from(self.scale);
        self.pointer.map(|n| (n / scale) as f32).into()
    }

    /// Whether the mouse currently turns the camera, so that the pointer should be hidden.
    pub fn looking(&self) -> bool {
        self.looking
    }

    /// Notes how long the last frame took, how much of that was work instead of waiting, and what
    /// the renderer said about it.
    pub fn measured(&mut self, frame: Duration, work: Duration, stats: Stats) {
        self.view.frame_times.add(frame);
        self.view.work_times.add(work);
        self.view.stats = Some(stats);
    }

    /// Moves everything forward by some seconds, and draws the result for a window of this size.
    /// `scale` is the system's setting for the size of text.
    pub fn frame(
        &mut self,
        seconds: f64,
        size: [u32; 2],
        scale: f32,
        renderer: &mut dyn Renderer,
    ) -> Result<Drawn, RenderError> {
        self.scale = scale;
        if let Some(site) = self.view.jump.take() {
            let speed = self.view.flyer.speed;
            self.view.flyer = Flyer {
                speed,
                ..Flyer::new(scene::site(site))
            };
        }
        let on = |key| f64::from(u8::from(self.held.contains(&key)));
        let direction = dvec3(
            on(Hold::Right) - on(Hold::Left),
            on(Hold::Up) - on(Hold::Down),
            on(Hold::Forward) - on(Hold::Back),
        );
        let faster = 1.0 + 4.0 * on(Hold::Faster);
        self.view.flyer.fly(direction, seconds * faster);
        self.play(seconds, renderer)?;
        // `egui` would squeeze its windows into a picture without any room.
        if size.contains(&0) {
            return Ok(Drawn::Skipped);
        }

        let layout = self.ui.layout(size, scale, seconds, |ui| {
            if self.view.overlay {
                overlay::show(ui, &mut self.view);
            }
        });
        renderer.change_images(&layout.before)?;
        let mut lines = scene::borders(self.view.flyer.voxel.pos, self.view.borders);
        if self.view.outlines {
            for (chunk, left) in &self.outlines {
                lines.extend(scene::outline(*chunk, left / OUTLINE_TIME));
            }
        }
        let drawn = renderer.draw(&Frame {
            camera: self.view.flyer.camera(FIELD_OF_VIEW),
            background: Color([140, 180, 220]),
            meshes: self.game.surfaces().shown().to_vec(),
            boxes: vec![],
            lines,
            overlay: layout.overlay,
        });
        renderer.change_images(&layout.after)?;
        drawn
    }

    /// Everything that has to do with the world. This goes on while the window is minimized.
    fn play(&mut self, seconds: f64, renderer: &mut dyn Renderer) -> Result<(), RenderError> {
        if !self.colored {
            renderer.set_materials(&terrain::COLORS)?;
            self.colored = true;
        }
        self.game.update(self.view.flyer.voxel, renderer)?;
        if std::mem::take(&mut self.blast) {
            self.game.blast(&self.view.flyer);
        }

        self.outlines
            .iter_mut()
            .for_each(|(_, left)| *left -= seconds);
        let redone = self.game.surfaces().redone().iter();
        let redone = redone.map(|at| (at.pos, OUTLINE_TIME));
        self.outlines.extend(redone.take(MAX_OUTLINES));
        let too_many = self.outlines.len().saturating_sub(MAX_OUTLINES);
        self.outlines.drain(..too_many);
        while self.outlines.front().is_some_and(|(_, left)| *left <= 0.0) {
            self.outlines.pop_front();
        }

        self.view.surfaces = self.game.surfaces().stats();
        self.view.shown = self.game.surfaces().shown().len();
        self.view.end = self.game.end().map(ToString::to_string);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{thread, time::Instant};

    use hs_render_headless::Headless;

    use super::*;
    use crate::game::Settings;

    #[test]
    fn the_overlay_says_why_the_game_has_ended() {
        let game = Game::start(Settings {
            threads: 1,
            radius: 1,
            height: 1,
        });
        let mut client = Client::new(game.unwrap());
        let mut renderer = Headless::new([800, 600]);
        let mut frame = |client: &mut Client| {
            let drawn = client.frame(0.01, [800, 600], 1.0, &mut renderer);
            assert_eq!(drawn.unwrap(), Drawn::Shown);
            thread::sleep(Duration::from_millis(1));
            let mut facts = client.view.facts().into_iter();
            facts.find(|(name, _)| *name == "Game over")
        };
        while client.view.surfaces.chunks < 27 {
            assert_eq!(frame(&mut client), None);
        }
        client.game.stop_server();
        let start = Instant::now();
        let reason = loop {
            assert!(start.elapsed() < Duration::from_secs(10));
            if let Some((_, reason)) = frame(&mut client) {
                break reason;
            }
        };
        assert!(!reason.is_empty());
        // What was there can still be looked at.
        client.input(Input::Blast);
        frame(&mut client);
        assert_eq!(client.view.surfaces.chunks, 27);
    }
}
