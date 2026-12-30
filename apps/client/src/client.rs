use std::{
    collections::{BTreeSet, VecDeque},
    mem::{discriminant, take},
    sync::Arc,
    time::Duration,
};

use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase};
use hs_client::Disconnected;
use hs_core::pos::{ChunkPos, InSpace, VoxelPos};
use hs_mod::Content;
use hs_render::{Color, Drawn, Frame, RenderError, Renderer};
use hs_render_vk::Stats;
use hs_server::{Report, Unmade};
use hs_sim::movement::Input as Movement;
use hs_world::material::MaterialId;

use crate::{
    camera::Look,
    edge::Edge,
    game::Game,
    inspector,
    overlay::{self, View},
    sandbox::{FLYING, Request},
    scene::{self, Borders},
    times::Times,
    tools::{self, Aim, Part, SIZES, Size},
    ui::Ui,
};

/// What a held key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hold {
    Forward,
    Back,
    Left,
    Right,
    /// Or up, while flying.
    Jump,
    /// Or down, while flying.
    Crouch,
    Sprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// Something that the player did. Fixed keys until the real controls exist.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Hold(Hold, bool),
    /// Starts or stops flying.
    ToggleFlight,
    /// Goes to one of the places in `scene::SITES`.
    Go(usize),
    /// Shows or hides the debug overlay.
    ToggleOverlay,
    NextBorders,
    ToggleVsync,
    /// Shows or hides lines around chunks that have just changed.
    ToggleOutlines,
    /// Shows or hides where the fields of a material come from.
    ToggleInspector,
    /// The mouse moved by some pixels, even if the pointer is hidden or at the edge of the screen.
    MouseMoved {
        right: f64,
        down: f64,
    },
    /// The pointer is now here, in pixels from the top left corner of the window.
    PointerAt([f64; 2]),
    PointerGone,
    /// The first click beside the overlay captures the mouse. From then on, the buttons are for
    /// the tools.
    Button(Button, bool),
    /// Steps away from the player.
    Wheel(f32),
    /// Lets go of the mouse.
    Release,
    FocusLost,
}

/// Radians per pixel.
const MOUSE_SPEED: f64 = 0.002;
/// From the top to the bottom of the picture, in radians.
const FIELD_OF_VIEW: f32 = 1.2;
/// The first speed for flying, in metres per second.
const FLYING_SPEED: f64 = 10.0;
/// How often a tool is used while its button is held, in seconds.
const REPEAT: f64 = 0.2;

/// How long the lines around a changed chunk are visible, in seconds, and for how many chunks.
const OUTLINE_TIME: f64 = 0.5;
const MAX_OUTLINES: usize = 1_000;

pub struct Client {
    pub view: View,
    game: Game,
    ui: Ui,
    /// Whether the renderer knows the current colours of the materials.
    colored: bool,
    /// Chunks that have just changed, and for how long that will still be visible.
    outlines: VecDeque<(ChunkPos, f64)>,
    held: BTreeSet<Hold>,
    /// Everything that was pressed since the last step, so that even the shortest press counts.
    pressed: BTreeSet<Hold>,
    edge: Edge,
    dig: Trigger,
    place: Trigger,
    pick: bool,
    /// What the player wants to do next, apart from walking and using tools.
    requests: Vec<Request>,
    /// What is left of the wheel until its next whole step.
    wheel: f32,
    captured: bool,
    /// In pixels.
    pointer: [f64; 2],
    scale: f32,
}

/// The colour of each material, by number.
fn colors(content: &Content) -> Vec<Color> {
    let numbers = (0..content.material_count()).map(|number| MaterialId(number as u16));
    // Nobody can see air, but it has a number, too.
    let colors = numbers.map(|number| content.color(number).unwrap_or_default());
    colors.map(Color).collect()
}

/// The button of a tool.
#[derive(Debug, Clone, Copy, Default)]
struct Trigger {
    held: bool,
    /// Whether it was pressed since it was last used.
    pressed: bool,
    /// How long it is until a held button counts again.
    wait: f64,
}

impl Trigger {
    fn press(&mut self, pressed: bool) {
        self.held = pressed;
        self.pressed |= pressed;
    }

    /// Whether the tool should be used now.
    fn pull(&mut self, seconds: f64) -> bool {
        self.wait -= seconds;
        let due = self.pressed || self.held && self.wait <= 0.0;
        self.pressed = false;
        if due {
            self.wait = REPEAT;
        }
        due
    }
}

impl Client {
    pub fn new(game: Game) -> Self {
        let content = game.content().clone();
        let materials = content.materials();
        let all = (0..content.material_count()).map(|number| MaterialId(number as u16));
        let is_useful = |one: &_| materials.is_solid(*one) && !content.is_missing(*one);
        let useful = { all }.find(is_useful);
        Self {
            view: View {
                eyes: scene::site(0).expect("there is a first site"),
                look: Look::default(),
                feet: None,
                moving: 0.0,
                flying: None,
                flying_speed: FLYING_SPEED,
                size: Size::Voxel,
                material: useful.unwrap_or(MaterialId::AIR),
                aimed: None,
                behind: 0,
                corrections: game.corrections(),
                refusal: None,
                mistake: None,
                mods: vec![],
                unmade: Unmade::default(),
                saved: None,
                overlay: true,
                borders: Borders::None,
                vsync: true,
                go: None,
                frame_times: Times::default(),
                work_times: Times::default(),
                stats: None,
                outlines: false,
                inspector: false,
                content,
                surfaces: game.surfaces().stats(),
                shown: 0,
                end: None,
            },
            game,
            ui: Ui::default(),
            colored: false,
            outlines: VecDeque::new(),
            held: BTreeSet::new(),
            pressed: BTreeSet::new(),
            edge: Edge::default(),
            dig: Trigger::default(),
            place: Trigger::default(),
            pick: false,
            requests: vec![],
            wheel: 0.0,
            captured: false,
            pointer: [0.0; 2],
            scale: 1.0,
        }
    }

    pub fn game(&self) -> &Game {
        &self.game
    }

    pub fn input(&mut self, input: Input) {
        match input {
            Input::Hold(key, held) => {
                self.edge.hold(key, held);
                if held {
                    self.held.insert(key);
                    self.pressed.insert(key);
                } else {
                    self.held.remove(&key);
                }
            }
            Input::ToggleFlight => self.fly(match self.view.flying {
                Some(_) => None,
                None => Some(self.view.flying_speed),
            }),
            Input::Go(site) => self.view.go = Some(site),
            Input::ToggleOverlay => self.view.overlay = !self.view.overlay,
            Input::NextBorders => self.view.borders = self.view.borders.next(),
            Input::ToggleVsync => self.view.vsync = !self.view.vsync,
            Input::ToggleOutlines => self.view.outlines = !self.view.outlines,
            Input::ToggleInspector => self.view.inspector = !self.view.inspector,
            Input::MouseMoved { right, down } => {
                if self.captured {
                    let [right, up] = [right, -down].map(|n| (n * MOUSE_SPEED) as f32);
                    self.view.look.turn(right, up);
                }
            }
            Input::PointerAt(at) => {
                self.pointer = at;
                if !self.captured {
                    self.ui.event(Event::PointerMoved(self.pointer_in_ui()));
                }
            }
            Input::PointerGone => self.ui.event(Event::PointerGone),
            Input::Button(button, pressed) => self.button(button, pressed),
            Input::Wheel(steps) if self.captured || !self.ui.uses_mouse() => {
                self.wheel += steps;
                let whole = self.wheel.trunc();
                self.wheel -= whole;
                if whole != 0.0 {
                    self.turn_wheel(whole as i32);
                }
            }
            Input::Wheel(steps) => self.ui.event(Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: egui::vec2(0.0, steps),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            }),
            Input::Release => self.release(),
            Input::FocusLost => {
                self.release();
                self.held.clear();
                self.pressed.clear();
                self.ui.event(Event::PointerGone);
            }
        }
    }

    fn button(&mut self, button: Button, pressed: bool) {
        if self.captured {
            match button {
                Button::Left => self.dig.press(pressed),
                Button::Right => self.place.press(pressed),
                Button::Middle => self.pick |= pressed,
            }
        } else if pressed && !self.ui.uses_mouse() {
            self.captured = true;
            return;
        }
        // Without the release, the overlay would believe that the button is still held.
        if button == Button::Left && !(pressed && self.captured) {
            self.ui.event(Event::PointerButton {
                pos: self.pointer_in_ui(),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
    }

    fn release(&mut self) {
        self.captured = false;
        (self.dig, self.place) = (Trigger::default(), Trigger::default());
        self.pick = false;
    }

    fn turn_wheel(&mut self, steps: i32) {
        if self.view.flying.is_some() {
            let speed = self.view.flying_speed * 1.25f64.powi(steps);
            self.view.flying_speed = speed.clamp(FLYING.0, FLYING.1);
            self.fly(Some(self.view.flying_speed));
        } else {
            let now = SIZES.iter().position(|size| *size == self.view.size);
            let now = now.expect("there are no other sizes") as i32;
            let last = SIZES.len() as i32 - 1;
            let next = now.saturating_add(steps).clamp(0, last);
            self.view.size = SIZES[next as usize];
        }
    }

    /// Flies with a speed, or walks.
    pub fn fly(&mut self, speed: Option<f64>) {
        self.view.flying = speed;
        self.view.flying_speed = speed.unwrap_or(self.view.flying_speed);
        self.request(Request::Fly(speed));
    }

    /// Of each kind, only the last one matters.
    fn request(&mut self, request: Request) {
        let kind = discriminant(&request);
        self.requests.retain(|old| discriminant(old) != kind);
        self.requests.push(request);
    }

    fn pointer_in_ui(&self) -> Pos2 {
        let scale = f64::from(self.scale);
        self.pointer.map(|n| (n / scale) as f32).into()
    }

    /// See [`Game::close`].
    pub fn close(self) -> Result<(), String> {
        self.game.close()
    }

    /// Whether the mouse currently belongs to the game, so that the pointer should be hidden.
    pub fn captured(&self) -> bool {
        self.captured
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
        let aim = self.play(seconds);
        let camera = self.view.look.camera(self.view.eyes, FIELD_OF_VIEW);
        let place = InSpace {
            space: camera.space,
            pos: camera.at.voxel,
        };
        self.surfaces(seconds, place, renderer)?;
        // `egui` would squeeze its windows into a picture without any room.
        if size.contains(&0) {
            return Ok(Drawn::Skipped);
        }

        let layout = self.ui.layout(size, scale, seconds, |ui| {
            if self.view.end.is_none() {
                overlay::cross(ui);
            }
            if self.view.overlay {
                overlay::show(ui, &mut self.view);
            }
            overlay::show_mods(ui, &self.view);
            overlay::show_end(ui, &self.view);
            if self.view.inspector {
                let material = self.view.aimed.unwrap_or(self.view.material);
                inspector::show(ui, &self.view.content, material);
            }
        });
        renderer.change_images(&layout.before)?;
        let mut lines = scene::borders(camera.at.voxel, self.view.borders);
        if self.view.outlines {
            for (chunk, left) in &self.outlines {
                lines.extend(scene::outline(*chunk, left / OUTLINE_TIME));
            }
        }
        if let Some(aim) = aim {
            if let Some(part) = Part::of(&aim.dig, self.view.size) {
                lines.extend(scene::frame(&part.bounds()));
            } else if let Some(micro) = aim.dig.micro {
                let (middle, radius) = tools::hole(aim.dig.at.pos, micro);
                lines.extend(scene::ball(middle, radius));
            }
        }
        let drawn = renderer.draw(&Frame {
            camera,
            background: Color([140, 180, 220]),
            meshes: self.game.surfaces().shown().to_vec(),
            boxes: vec![],
            lines,
            overlay: layout.overlay,
        });
        renderer.change_images(&layout.after)?;
        drawn
    }

    /// Everything that has to do with the player. This goes on while the window is minimized.
    /// Returns what they point at in the end.
    fn play(&mut self, seconds: f64) -> Option<Aim> {
        self.game.listen();
        if !Arc::ptr_eq(&self.view.content, self.game.content()) {
            self.view.content = self.game.content().clone();
            self.colored = false;
        }
        self.view.mistake = self.game.mistake().map(str::to_owned);
        Report {
            mods: self.view.mods,
            unmade: self.view.unmade,
            saved: self.view.saved,
        } = self.game.report();
        let steps = self.game.advance(seconds, self.movement());
        if steps > 0 {
            self.pressed.clear();
        }
        let player = self.game.player();
        self.edge
            .pass(seconds, player.is_some_and(|player| player.body().at_edge));
        if let Some(site) = self.view.go.take() {
            self.request(Request::Go(site));
        }
        if self.game.end().is_some() {
            // Nobody will ever answer them.
            self.requests.clear();
        }
        // If the connection is full, the next frame tries again.
        self.requests.retain(|request| !self.game.ask(request));
        self.view.eyes = self.game.eyes().unwrap_or(self.view.eyes);
        self.use_tools(seconds);

        let player = self.game.player();
        self.view.feet = player.map(|player| player.body().at);
        self.view.moving = player.map_or(0.0, |player| player.body().velocity.length());
        self.view.behind = self.game.unconfirmed();
        self.view.corrections = self.game.corrections();
        self.view.refusal = self.game.refusal().map(str::to_owned);
        self.view.end = self.game.end().map(|end| match end {
            // Nobody has to know that there is a connection.
            Disconnected::Goodbye(why) => why.clone(),
            other => other.to_string(),
        });
        let aim = self.aim();
        self.view.aimed = aim.map(|aim| aim.material);
        aim
    }

    fn movement(&self) -> Movement {
        let on = |key| self.held.contains(&key) || self.pressed.contains(&key);
        let along = |plus, minus| f64::from(i8::from(on(plus)) - i8::from(on(minus)));
        let right = along(Hold::Right, Hold::Left);
        let forward = along(Hold::Forward, Hold::Back);
        Movement {
            toward: self.view.look.toward(right, forward),
            jump: on(Hold::Jump),
            crouch: on(Hold::Crouch),
            sprint: on(Hold::Sprint),
            drop: self.edge.drops(),
        }
    }

    fn aim(&self) -> Option<Aim> {
        let View {
            eyes, look, size, ..
        } = self.view;
        let direction = look.camera(eyes, FIELD_OF_VIEW).direction().as_dvec3();
        tools::aim(self.game.grid(), self.game.player()?, eyes, direction, size)
    }

    fn use_tools(&mut self, seconds: f64) {
        let size = self.view.size;
        if take(&mut self.pick)
            && let Some(aim) = self.aim()
        {
            self.view.material = aim.material;
        }
        if self.dig.pull(seconds)
            && let Some(aim) = self.aim()
        {
            self.game.ask(&match size {
                Size::Hole => Request::Blast(aim.dig),
                _ => Request::Dig(aim.dig, size),
            });
        }
        if self.place.pull(seconds)
            && let Some(place) = self.aim().and_then(|aim| aim.place)
        {
            let material = self.view.material;
            self.game.ask(&Request::Place(place, size, material));
        }
    }

    fn surfaces(
        &mut self,
        seconds: f64,
        camera: InSpace<VoxelPos>,
        renderer: &mut dyn Renderer,
    ) -> Result<(), RenderError> {
        if !self.colored {
            renderer.set_materials(&colors(&self.view.content))?;
            self.colored = true;
        }
        self.game.show(camera, renderer)?;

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
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{thread, time::Instant};

    use hs_net::memory::Link;
    use hs_render_headless::Headless;

    use super::*;
    use crate::{game::Settings, scene::SITES, testing};

    #[test]
    fn the_overlay_says_why_the_game_has_ended() {
        let game = Game::start(
            testing::opened(),
            Settings {
                threads: 1,
                radius: 1,
                height: 1,
                ..Settings::default()
            },
        );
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
        client.input(Input::Hold(Hold::Forward, true));
        client.input(Input::ToggleFlight);
        frame(&mut client);
        assert_eq!(client.view.surfaces.chunks, 27);
        assert_eq!(client.requests, [], "nobody answers them any more");
    }

    #[test]
    fn a_request_waits_while_the_connection_is_full() {
        let game = Game::start(
            testing::opened(),
            Settings {
                threads: 1,
                radius: 1,
                height: 1,
                link: Link {
                    delay: Duration::from_millis(100),
                    capacity: 1000,
                    ..Link::default()
                },
            },
        );
        let mut client = Client::new(game.unwrap());
        let mut renderer = Headless::new([800, 600]);
        let start = Instant::now();
        let mut frame = |client: &mut Client| {
            assert!(start.elapsed() < Duration::from_secs(60));
            let drawn = client.frame(0.001, [800, 600], 1.0, &mut renderer);
            assert_eq!(drawn.unwrap(), Drawn::Shown);
            thread::sleep(Duration::from_millis(1));
        };
        while client.game.player().is_none() {
            frame(&mut client);
        }
        let mut sent = 0;
        while client.game.ask(&Request::Go(200)) {
            sent += 1;
        }
        assert!((5..60).contains(&sent), "{sent}");
        client.input(Input::Go(2));
        let [x, _, z] = SITES[2].1.map(|n| n as f64);
        while (client.view.feet).is_none_or(|at| (at.x - x).abs() > 9.0 || (at.z - z).abs() > 9.0) {
            frame(&mut client);
        }
        assert_eq!(client.requests, []);
    }

    #[test]
    fn only_the_last_request_of_each_kind_waits() {
        let game = Game::start(
            testing::opened(),
            Settings {
                threads: 1,
                radius: 1,
                height: 1,
                ..Settings::default()
            },
        );
        let mut client = Client::new(game.unwrap());
        client.input(Input::ToggleFlight);
        for steps in 1..=100 {
            client.input(Input::Wheel(1.0));
            client.request(Request::Go(steps));
        }
        let fly = Request::Fly(Some(FLYING.1));
        assert_eq!(client.requests, [fly, Request::Go(100)]);
    }

    #[test]
    fn a_button_counts_once_per_click_and_again_while_it_is_held() {
        const FRAME: f64 = 1.0 / 144.0;
        let uses = |trigger: &mut Trigger, frames: usize| {
            (0..frames).filter(|_| trigger.pull(FRAME)).count()
        };
        let mut trigger = Trigger::default();
        assert_eq!(uses(&mut trigger, 1000), 0);
        // Even if the whole click happens between two frames.
        trigger.press(true);
        trigger.press(false);
        assert_eq!(uses(&mut trigger, 1000), 1);
        // Clicking faster than the repetition works.
        for _ in 0..10 {
            trigger.press(true);
            assert_eq!(uses(&mut trigger, 3), 1);
            trigger.press(false);
            assert_eq!(uses(&mut trigger, 3), 0);
        }
        trigger.press(true);
        let times = uses(&mut trigger, 288);
        assert!((9..=11).contains(&times), "{times} times in two seconds");
    }

    #[test]
    fn the_overlay_says_why_something_was_refused() {
        let game = Game::start(
            testing::opened(),
            Settings {
                threads: 1,
                radius: 1,
                height: 1,
                ..Settings::default()
            },
        );
        let mut client = Client::new(game.unwrap());
        let mut renderer = Headless::new([800, 600]);
        let start = Instant::now();
        client.input(Input::Go(200));
        while client.view.refusal.is_none() {
            assert!(start.elapsed() < Duration::from_secs(10));
            let drawn = client.frame(0.001, [800, 600], 1.0, &mut renderer);
            assert_eq!(drawn.unwrap(), Drawn::Shown);
            thread::sleep(Duration::from_millis(1));
        }
        let facts = client.view.facts();
        let fact = facts.into_iter().find(|(name, _)| *name == "Refused");
        assert_eq!(fact.unwrap().1, "there is no such place");
        // It goes away again.
        while client.view.refusal.is_some() {
            assert!(start.elapsed() < Duration::from_secs(30));
            let drawn = client.frame(0.001, [800, 600], 1.0, &mut renderer);
            assert_eq!(drawn.unwrap(), Drawn::Shown);
            thread::sleep(Duration::from_millis(1));
        }
    }
}
