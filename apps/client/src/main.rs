use std::{
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

use client::{
    Button, Client, Input, check,
    game::{self, Game},
    keys,
    options::{HELP, Options},
    report::Report,
    world::Opened,
};
use hs_net::memory::Link;
use hs_render::Drawn;
use hs_render_vk::{Problems, Settings, WindowRenderer};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition},
    event::{
        DeviceEvent, DeviceId, ElementState, KeyEvent, MouseButton, MouseScrollDelta, StartCause,
        WindowEvent,
    },
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::PhysicalKey,
    window::{CursorGrabMode, Window, WindowId},
};

type Error = Box<dyn std::error::Error>;

/// How often a minimized window checks whether there is something to do.
const PAUSE: Duration = Duration::from_millis(100);

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Error> {
    let words = std::env::args_os().skip(1);
    let options = Options::read(words.map(|word| word.to_string_lossy().into_owned()))?;
    if options.help {
        println!("{HELP}");
        return Ok(());
    }
    let opened = Opened::new(&options.start)?;
    let content = &opened.loaded.content;
    if options.check {
        print!("{}", check::text(content));
        return Ok(());
    }
    match content.duplicates().len() {
        0 => {}
        count => tracing::info!("{count} materials probably exist twice. --check lists them"),
    }
    let mut app = App::new(options, opened)?;
    EventLoop::new()?.run_app(&mut app)?;
    let closed = app.client.close();
    match (app.error, closed) {
        (None, Ok(())) => {}
        (Some(error), Ok(())) => return Err(error),
        (None, Err(broken)) => return Err(broken.into()),
        (Some(error), Err(broken)) => return Err(format!("{error}\n{broken}").into()),
    }
    // By now, everything is freed, which is a common source of mistakes as well.
    match app.problems.map_or(0, |problems| problems.list().len()) {
        0 => Ok(()),
        count => Err(format!("Vulkan found {count} mistakes.").into()),
    }
}

struct App {
    options: Options,
    client: Client,
    report: Report,
    screen: Option<Screen>,
    problems: Option<Problems>,
    error: Option<Error>,
}

struct Screen {
    window: Arc<Window>,
    renderer: WindowRenderer,
    /// When the last frame began.
    last: Instant,
    /// Whether that one was shown.
    shown: bool,
    /// Where the pointer was before it was hidden.
    pointer: Option<PhysicalPosition<f64>>,
}

impl App {
    fn new(options: Options, opened: Opened) -> Result<Self, Error> {
        let link = Link {
            delay: options.delay,
            loss: options.loss,
            ..Link::default()
        };
        let settings = game::Settings {
            link,
            ..game::Settings::default()
        };
        let mut client = Client::new(Game::start(opened, settings)?);
        client.view.vsync = options.vsync;
        Ok(Self {
            options,
            client,
            report: Report::default(),
            screen: None,
            problems: None,
            error: None,
        })
    }

    fn open(&mut self, events: &ActiveEventLoop) -> Result<(), Error> {
        let attributes = Window::default_attributes()
            .with_title("Heartstead")
            .with_inner_size(LogicalSize::new(1280, 720));
        let window = Arc::new(events.create_window(attributes)?);
        let settings = Settings {
            validation: self.options.validation,
            vsync: self.options.vsync,
            gpu: self.options.gpu.clone(),
        };
        let renderer = WindowRenderer::new(window.clone(), window.inner_size().into(), &settings)?;
        self.problems = Some(renderer.problems());
        window.request_redraw();
        self.screen = Some(Screen {
            window,
            renderer,
            last: Instant::now(),
            shown: false,
            pointer: None,
        });
        Ok(())
    }

    /// Draws a frame and makes sure that another one follows.
    fn frame(&mut self, events: &ActiveEventLoop) -> Result<(), Error> {
        let Some(screen) = &mut self.screen else {
            return Ok(());
        };
        let start = Instant::now();
        let since = start - screen.last;
        screen.last = start;

        let size: [u32; 2] = screen.window.inner_size().into();
        let scale = screen.window.scale_factor() as f32;
        screen.renderer.resize(size);
        screen.renderer.set_vsync(self.client.view.vsync);
        let seconds = since.as_secs_f64();
        let drawn = (self.client).frame(seconds, size, scale, &mut screen.renderer)?;

        let shown = drawn == Drawn::Shown;
        let after = screen.shown.then_some(since);
        screen.shown = shown;
        if shown {
            let stats = screen.renderer.stats();
            let work = start.elapsed().saturating_sub(stats.waited);
            if let Some(after) = after {
                self.client.measured(after, work, stats);
            }
            self.report.shown(after);
        }
        if let Some(line) = self.report.passed(since).filter(|_| self.options.report) {
            let stats = screen.renderer.stats();
            let problems = screen.renderer.problems().list().len();
            let ([width, height], used, reserved) =
                (size, stats.memory_used, stats.memory_reserved);
            let (chunks, waiting) = (
                self.client.view.surfaces.chunks,
                self.client.view.surfaces.waiting,
            );
            println!(
                "{line} width={width} height={height} gpu_used={used} gpu_reserved={reserved} \
                 chunks={chunks} waiting={waiting} problems={problems}"
            );
        }

        if size.contains(&0) {
            events.set_control_flow(ControlFlow::WaitUntil(start + PAUSE));
        } else {
            // Asking here, and not when all events are handled, keeps the picture moving while the
            // window is being dragged. Windows stops the usual event loop then.
            events.set_control_flow(ControlFlow::Wait);
            screen.window.request_redraw();
        }
        Ok(())
    }

    fn input(&mut self, input: Input) {
        let before = self.client.captured();
        self.client.input(input);
        let captured = self.client.captured();
        if before != captured
            && let Some(screen) = &mut self.screen
        {
            screen.hide_pointer(captured);
        }
    }

    /// Ends the program if something failed.
    fn check(&mut self, events: &ActiveEventLoop, result: Result<(), Error>) {
        if let Err(error) = result {
            self.error = Some(error);
            events.exit();
        }
    }
}

impl Screen {
    /// Hides the pointer and keeps it in the window, or undoes both. Without support by the
    /// system, looking around still works, but the pointer can leave the window.
    fn hide_pointer(&self, hidden: bool) {
        let window = &self.window;
        window.set_cursor_visible(!hidden);
        let result = if hidden {
            (window.set_cursor_grab(CursorGrabMode::Locked))
                .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
        } else {
            window.set_cursor_grab(CursorGrabMode::None)
        };
        if let Err(error) = result {
            tracing::warn!("cannot hold the mouse pointer: {error}");
        }
        if let Some(pointer) = self.pointer.filter(|_| !hidden) {
            // Not possible everywhere, and only a detail.
            _ = window.set_cursor_position(pointer);
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.screen.is_none() {
            let result = self.open(events);
            self.check(events, result);
        }
    }

    fn new_events(&mut self, events: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            let result = self.frame(events);
            self.check(events, result);
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::RedrawRequested => {
                let result = self.frame(events);
                self.check(events, result);
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(key),
                        state,
                        repeat: false,
                        ..
                    },
                ..
            } => {
                if let Some(input) = keys::input(key, state == ElementState::Pressed) {
                    self.input(input);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if !self.client.captured()
                    && let Some(screen) = &mut self.screen
                {
                    screen.pointer = Some(position);
                }
                self.input(Input::PointerAt(position.into()));
            }
            WindowEvent::CursorLeft { .. } => self.input(Input::PointerGone),
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = state == ElementState::Pressed;
                match button {
                    MouseButton::Left => self.input(Input::Button(Button::Left, pressed)),
                    MouseButton::Middle => self.input(Input::Button(Button::Middle, pressed)),
                    MouseButton::Right => self.input(Input::Button(Button::Right, pressed)),
                    _ => {}
                }
            }
            WindowEvent::MouseWheel { delta, .. } => self.input(Input::Wheel(match delta {
                MouseScrollDelta::LineDelta(_, lines) => lines,
                // About the height of a line.
                MouseScrollDelta::PixelDelta(way) => (way.y / 40.0) as f32,
            })),
            WindowEvent::Focused(false) => self.input(Input::FocusLost),
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion {
            delta: (right, down),
        } = event
        {
            self.input(Input::MouseMoved { right, down });
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.screen = None;
    }
}
