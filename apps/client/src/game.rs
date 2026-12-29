//! A game for one player: a server in its own thread, and a client that is connected to it.

use std::{io, thread};

use hs_client::{
    Client, Disconnected,
    surfaces::{self, Surfaces},
};
use hs_core::{
    id::{Name, PlayerId},
    jobs::JobPool,
    pos::{InSpace, VoxelPos},
};
use hs_net::{
    clock::Clock,
    memory::{Link, pair},
    message::View,
};
use hs_render::{RenderError, Renderer};
use hs_server::{Server, ServerThread, World};
use hs_world::grid::Grid;

use crate::{blast, camera::Flyer, terrain};

/// Jobs that can wait at once, from the server and the client together.
const MAX_WAITING: usize = 4_096;

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// Threads for work in the background.
    pub threads: usize,
    /// How far the player can see, in chunks.
    pub radius: u8,
    /// The same, up and down.
    pub height: u8,
}

impl Default for Settings {
    fn default() -> Self {
        // Leaves room for the picture and the server.
        let threads = thread::available_parallelism().map_or(1, |all| all.get());
        Self {
            threads: threads.saturating_sub(2).max(1),
            radius: 12,
            height: 8,
        }
    }
}

pub struct Game {
    settings: Settings,
    client: Client,
    surfaces: Surfaces,
    /// What the server knows about where the player looks.
    view: Option<View>,
    end: Option<Disconnected>,
    blast: Name,
    // Ends when it is dropped, as does the work in the background.
    _server: ServerThread,
    _pool: JobPool,
}

impl Game {
    pub fn start(settings: Settings) -> io::Result<Self> {
        let pool = JobPool::new(settings.threads, MAX_WAITING)?;
        let mut server = Server::new(World::default(), hs_server::Settings::default());
        let blast: Name = blast::COMMAND.parse().expect("this is a name");
        server.register(blast.clone(), blast::handle);
        server.load_with(&pool, terrain::generate);
        let server = ServerThread::start(server);
        let (ours, theirs) = pair(&Clock::real(), Link::default());
        server.connect(Box::new(theirs));
        let mut client = Client::connect(Box::new(ours), PlayerId(1));
        client.unpack_with(&pool);
        Ok(Self {
            settings,
            client,
            surfaces: Surfaces::new(&pool, surfaces::Settings::default()),
            view: None,
            end: None,
            blast,
            _server: server,
            _pool: pool,
        })
    }

    /// Takes in what the server has sent, and gets everything ready for the next picture.
    pub fn update(
        &mut self,
        camera: InSpace<VoxelPos>,
        renderer: &mut dyn Renderer,
    ) -> Result<(), RenderError> {
        let view = View {
            center: InSpace {
                space: camera.space,
                pos: camera.pos.chunk(),
            },
            radius: self.settings.radius,
            height: self.settings.height,
        };
        if self.view != Some(view) {
            self.client.look(view);
            self.view = Some(view);
        }
        while self.end.is_none() {
            match self.client.poll() {
                Ok(Some(applied)) => {
                    for answer in &applied.answers {
                        if let Err(refusal) = &answer.result {
                            tracing::warn!("the server refused a command: {refusal}");
                        }
                    }
                    self.surfaces.note(&applied);
                }
                Ok(None) => break,
                Err(end) => {
                    tracing::error!("the game has ended: {end}");
                    self.end = Some(end);
                }
            }
        }
        self.surfaces.update(self.client.grid(), camera, renderer)
    }

    /// Asks the server for a hole where the camera looks.
    pub fn blast(&mut self, camera: &Flyer) {
        let Some((at, micro)) = blast::aim(self.client.grid(), camera) else {
            return;
        };
        let command = self.client.command(&self.blast, blast::request(at, micro));
        if let Err(error) = command {
            tracing::warn!("nothing happens: {error}");
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The part of the world that the player knows.
    pub fn grid(&self) -> &Grid {
        self.client.grid()
    }

    pub fn surfaces(&self) -> &Surfaces {
        &self.surfaces
    }

    /// Lets the server end, as if something had gone wrong.
    #[cfg(test)]
    pub fn stop_server(&mut self) {
        let other = Server::new(World::default(), hs_server::Settings::default());
        self._server = ServerThread::start(other);
    }

    /// Why the game has ended, if it has.
    pub fn end(&self) -> Option<&Disconnected> {
        self.end.as_ref()
    }
}
