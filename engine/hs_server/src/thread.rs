//! Runs a server at its own pace.

use std::{
    panic,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use hs_net::{clock::Clock, connection::Connection};
use hs_persist::Saved;

use crate::{
    loader::Unmade,
    mods::ModStatus,
    pace::{Due, Pace},
    save::Save,
    server::Server,
};

/// How often it can be seen from outside how the server is doing.
const REPORT_TIME: Duration = Duration::from_millis(500);

/// A server in its own thread, so that a slow frame of the game cannot hold it up.
///
/// Dropping this ends the server and waits until everything is saved, but only [`Self::stop`]
/// gives the server back.
#[derive(Debug)]
pub struct ServerThread {
    /// `None` if it has to end.
    requests: Option<Sender<Request>>,
    report: Arc<Mutex<Report>>,
    /// `None` if it has ended.
    thread: Option<JoinHandle<Server>>,
}

type Request = Box<dyn FnOnce(&mut Server) + Send>;

/// How a server was doing a moment ago.
#[derive(Debug, Clone)]
pub struct Report {
    /// All mods that have code.
    pub mods: Vec<ModStatus>,
    pub unmade: Unmade,
    /// How long ago the last save was, and what it has written.
    pub saved: Option<(Duration, Saved)>,
}

impl Report {
    fn new(server: &Server) -> Self {
        Self {
            mods: server.mods(),
            unmade: server.unmade(),
            saved: server.storage().and_then(Save::last),
        }
    }
}

impl ServerThread {
    pub fn start(server: Server) -> Self {
        let (requests, receiver) = channel();
        let report = Arc::new(Mutex::new(Report::new(&server)));
        let own = report.clone();
        let thread = thread::Builder::new().name("server".to_owned());
        let thread = thread.spawn(move || run(server, receiver, &own));
        Self {
            requests: Some(requests),
            report,
            thread: Some(thread.expect("the system cannot start another thread")),
        }
    }

    /// Adds a client. If the server has crashed, this closes the connection.
    pub fn connect(&self, connection: Box<dyn Connection>) {
        self.between_ticks(|server| server.connect(connection));
    }

    /// Does something with the server as soon as its current tick is over. Never happens if the
    /// server has crashed.
    pub fn between_ticks(&self, run: impl FnOnce(&mut Server) + Send + 'static) {
        // On failure, it comes back and is dropped.
        let requests = self.requests.as_ref().expect("it only ends with this");
        let _ = requests.send(Box::new(run));
    }

    pub fn report(&self) -> Report {
        self.report.lock().expect(NEVER_POISONED).clone()
    }

    /// Lets the server finish its tick and [save](Server::save), and returns it.
    ///
    /// # Panics
    /// If the server has panicked.
    pub fn stop(mut self) -> Server {
        let result = self.join().expect("it only ends with this");
        result.unwrap_or_else(|payload| panic::resume_unwind(payload))
    }

    /// `None` if it has ended before.
    fn join(&mut self) -> Option<thread::Result<Server>> {
        self.requests = None;
        self.thread.take().map(JoinHandle::join)
    }
}

impl Drop for ServerThread {
    fn drop(&mut self) {
        // If it has panicked, the log says so, and nothing can be saved.
        let _ = self.join();
    }
}

const NEVER_POISONED: &str = "nothing can panic while this is locked";

/// Goes on until nobody can ask for anything any more, and then saves.
fn run(mut server: Server, requests: Receiver<Request>, report: &Mutex<Report>) -> Server {
    let clock = Clock::real();
    let mut pace = Pace::new(clock.now());
    let mut reported = Duration::ZERO;
    let mut next_report = clock.now() + REPORT_TIME;
    loop {
        if clock.now() >= next_report {
            let now = Report::new(&server);
            *report.lock().expect(NEVER_POISONED) = now;
            next_report = clock.now() + REPORT_TIME;
        }
        loop {
            match requests.try_recv() {
                Ok(request) => request(&mut server),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The server remembers if that fails.
                    let _ = server.save();
                    return server;
                }
            }
        }
        match pace.next(clock.now()) {
            Due::Now { given_up } => {
                server.make_up_for(given_up);
                server.tick();
            }
            // Waiting for a request instead would be much less precise on Windows.
            Due::In(wait) => thread::sleep(wait),
        }
        let given_up = pace.given_up();
        if given_up - reported >= Duration::from_secs(1) {
            tracing::warn!(behind = ?given_up, "the server is too slow, so the world is too");
            reported = given_up;
        }
    }
}
