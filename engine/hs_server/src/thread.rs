//! Runs a server at its own pace.

use std::{
    panic,
    sync::mpsc::{Receiver, Sender, TryRecvError, channel},
    thread::{self, JoinHandle},
    time::Duration,
};

use hs_net::{clock::Clock, connection::Connection};

use crate::{
    pace::{Due, Pace},
    server::Server,
};

/// A server in its own thread, so that a slow frame of the game cannot hold it up.
///
/// Dropping this ends the server, but only [`Self::stop`] gives it back.
#[derive(Debug)]
pub struct ServerThread {
    requests: Sender<Request>,
    thread: JoinHandle<Server>,
}

enum Request {
    Connect(Box<dyn Connection>),
    Stop,
}

impl ServerThread {
    pub fn start(server: Server) -> Self {
        let (requests, receiver) = channel();
        let thread = thread::Builder::new().name("server".to_owned());
        let thread = thread.spawn(|| run(server, receiver));
        Self {
            requests,
            thread: thread.expect("the system cannot start another thread"),
        }
    }

    /// Adds a client. If the server has crashed, this closes the connection.
    pub fn connect(&self, connection: Box<dyn Connection>) {
        // On failure, the connection comes back and is dropped.
        let _ = self.requests.send(Request::Connect(connection));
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

fn run(mut server: Server, requests: Receiver<Request>) -> Server {
    let clock = Clock::real();
    let mut pace = Pace::new(clock.now());
    let mut reported = Duration::ZERO;
    loop {
        loop {
            match requests.try_recv() {
                Ok(Request::Connect(connection)) => server.connect(connection),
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
