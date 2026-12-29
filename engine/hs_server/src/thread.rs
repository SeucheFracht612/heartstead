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
use hs_sim::movement::Abilities;

use crate::{
    mods::{ModStatus, Mods},
    pace::{Due, Pace},
    server::Server,
};

/// How often it can be seen from outside how mods are doing.
const REPORT_TIME: Duration = Duration::from_millis(500);

/// A server in its own thread, so that a slow frame of the game cannot hold it up.
///
/// Dropping this ends the server, but only [`Self::stop`] gives it back.
#[derive(Debug)]
pub struct ServerThread {
    requests: Sender<Request>,
    mods: Arc<Mutex<Vec<ModStatus>>>,
    thread: JoinHandle<Server>,
}

enum Request {
    Connect(Box<dyn Connection>),
    UseMods(Box<Mods>, Abilities),
    Stop,
}

impl ServerThread {
    pub fn start(server: Server) -> Self {
        let (requests, receiver) = channel();
        let mods = Arc::new(Mutex::new(server.mods()));
        let report = mods.clone();
        let thread = thread::Builder::new().name("server".to_owned());
        let thread = thread.spawn(move || run(server, receiver, &report));
        Self {
            requests,
            mods,
            thread: thread.expect("the system cannot start another thread"),
        }
    }

    /// Adds a client. If the server has crashed, this closes the connection.
    pub fn connect(&self, connection: Box<dyn Connection>) {
        // On failure, the connection comes back and is dropped.
        let _ = self.requests.send(Request::Connect(connection));
    }

    /// See [`Server::use_mods`] and [`Server::set_abilities`]. This happens between two ticks. If
    /// it fails, that is only in the log.
    pub fn use_mods(&self, mods: Mods, abilities: Abilities) {
        let request = Request::UseMods(Box::new(mods), abilities);
        // On failure, the server has crashed, and its clients know.
        let _ = self.requests.send(request);
    }

    /// How all mods that have code were doing a moment ago.
    pub fn mods(&self) -> Vec<ModStatus> {
        self.mods.lock().expect(NEVER_POISONED).clone()
    }

    /// Lets the server finish its tick, and returns it.
    ///
    /// # Panics
    /// If the server has panicked.
    pub fn stop(self) -> Server {
        // On failure, the thread has already ended.
        let _ = self.requests.send(Request::Stop);
        let result = self.thread.join();
        result.unwrap_or_else(|payload| panic::resume_unwind(payload))
    }
}

const NEVER_POISONED: &str = "nothing can panic while this is locked";

fn run(mut server: Server, requests: Receiver<Request>, mods: &Mutex<Vec<ModStatus>>) -> Server {
    let clock = Clock::real();
    let mut pace = Pace::new(clock.now());
    let mut reported = Duration::ZERO;
    let mut next_report = clock.now() + REPORT_TIME;
    loop {
        if clock.now() >= next_report {
            let now = server.mods();
            *mods.lock().expect(NEVER_POISONED) = now;
            next_report = clock.now() + REPORT_TIME;
        }
        loop {
            match requests.try_recv() {
                Ok(Request::Connect(connection)) => server.connect(connection),
                Ok(Request::UseMods(mods, abilities)) => {
                    if let Err(error) = server.use_mods(*mods) {
                        tracing::error!("the new mods cannot be used: {error}");
                    }
                    if let Err(error) = server.set_abilities(abilities) {
                        tracing::error!("nobody can have the new abilities: {error}");
                    }
                }
                Err(TryRecvError::Empty) => break,
                Ok(Request::Stop) | Err(TryRecvError::Disconnected) => return server,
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
