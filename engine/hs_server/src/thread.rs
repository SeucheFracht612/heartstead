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

use crate::{
    loader::Unmade,
    mods::ModStatus,
    pace::{Due, Pace},
    server::Server,
};

/// How often it can be seen from outside how the server is doing.
const REPORT_TIME: Duration = Duration::from_millis(500);

/// A server in its own thread, so that a slow frame of the game cannot hold it up.
///
/// Dropping this ends the server, but only [`Self::stop`] gives it back.
#[derive(Debug)]
pub struct ServerThread {
    requests: Sender<Request>,
    report: Arc<Mutex<Report>>,
    thread: JoinHandle<Server>,
}

type Request = Box<dyn FnOnce(&mut Server) + Send>;

/// How a server was doing a moment ago.
#[derive(Debug, Clone)]
pub struct Report {
    /// All mods that have code.
    pub mods: Vec<ModStatus>,
    pub unmade: Unmade,
}

impl Report {
    fn new(server: &Server) -> Self {
        Self {
            mods: server.mods(),
            unmade: server.unmade(),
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
            requests,
            report,
            thread: thread.expect("the system cannot start another thread"),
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
        let _ = self.requests.send(Box::new(run));
    }

    pub fn report(&self) -> Report {
        self.report.lock().expect(NEVER_POISONED).clone()
    }

    /// Lets the server finish its tick, and returns it.
    ///
    /// # Panics
    /// If the server has panicked.
    pub fn stop(self) -> Server {
        drop(self.requests);
        let result = self.thread.join();
        result.unwrap_or_else(|payload| panic::resume_unwind(payload))
    }
}

const NEVER_POISONED: &str = "nothing can panic while this is locked";

/// Goes on until nobody can ask for anything any more.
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
                Err(TryRecvError::Disconnected) => return server,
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
