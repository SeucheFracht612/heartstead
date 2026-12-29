//! The client's side of the game.
//!
//! For now, this is a copy of the world that follows the server, and the surfaces that show it.

pub mod surfaces;
mod unpack;

use std::collections::VecDeque;

use hs_core::{
    hash::FixedHashMap,
    id::{Name, PlayerId},
    jobs::JobPool,
    pos::{ChunkPos, InSpace, LocalPos},
    time::WorldTime,
};
use hs_net::{
    connection::{Closed, Connection, Kind, SendError},
    message::{
        self, Answer, BadMessage, ChunkBytes, MAX_COMMAND, ToClient, ToServer, VERSION, View,
    },
};
use hs_world::{
    encode::{BadData, Codec},
    grid::{ChunkChange, Grid},
};

use crate::unpack::{Incoming, Unpacker};

/// How many updates can wait until their chunks are unpacked. The others wait in the connection.
const MAX_WAITING: usize = 8;

/// Follows a server and holds a copy of the part of the world that it can see.
pub struct Client {
    connection: Box<dyn Connection>,
    /// `None` until the server has welcomed the client.
    welcome: Option<Welcome>,
    grid: Grid,
    time: WorldTime,
    /// What the server should send, if it does not know yet.
    new_view: Option<View>,
    last_number: u64,
    /// Updates that have arrived but are not part of the copy yet.
    waiting: VecDeque<Incoming>,
    /// Ends the connection once everything that is still waiting has been applied.
    last_words: Option<Disconnected>,
    unpacker: Option<Unpacker>,
    /// Why the connection has ended, if it has.
    end: Option<Disconnected>,
}

struct Welcome {
    commands: FixedHashMap<Name, u16>,
    codec: Codec,
}

/// What one update from the server has done to the copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    /// The copy now looks like the world at this time.
    pub time: WorldTime,
    /// Chunks that are gone. This comes first: a chunk can leave and enter in one update.
    pub left: Vec<InSpace<ChunkPos>>,
    /// Changes to chunks that the client already had.
    pub changes: Vec<ChunkChange>,
    /// Chunks that are new, or have been replaced.
    pub entered: Vec<InSpace<ChunkPos>>,
    /// What became of earlier commands. Their effects are part of this update.
    pub answers: Vec<Answer>,
}

/// Why the client is not connected any more.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Disconnected {
    #[error(transparent)]
    Closed(#[from] Closed),
    #[error("the server has ended the connection: {0}")]
    Goodbye(String),
    #[error(transparent)]
    BadMessage(#[from] BadMessage),
    #[error(transparent)]
    BadData(#[from] BadData),
    #[error("the server has sent something unexpected: {0}")]
    Unexpected(&'static str),
}

/// Why a command was not even sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    #[error("the server has not welcomed the client yet")]
    TooEarly,
    #[error("the server does not know this command")]
    Unknown,
    #[error("a command can have at most {MAX_COMMAND} bytes")]
    TooLarge,
    #[error(transparent)]
    Send(#[from] SendError),
}

impl Client {
    /// Introduces the player to the server at the other end of the connection.
    pub fn connect(mut connection: Box<dyn Connection>, player: PlayerId) -> Self {
        let hello = message::write(&ToServer::Hello {
            version: VERSION,
            player,
        });
        // If the connection is already closed, the first call of `poll` tells.
        let _ = connection.send(Kind::Reliable, hello);
        Self {
            connection,
            welcome: None,
            // The server makes sure that there are not too many refined voxels. While an update is
            // being applied, there can be more for a moment.
            grid: Grid::new(LocalPos::COUNT),
            time: WorldTime::default(),
            new_view: None,
            last_number: 0,
            waiting: VecDeque::new(),
            last_words: None,
            unpacker: None,
            end: None,
        }
    }

    /// From now on, unpacks new chunks in the background. Updates still take effect as a whole and
    /// in order, so those with new chunks hold up all others for a moment.
    pub fn unpack_with(&mut self, pool: &JobPool) {
        self.unpacker = Some(Unpacker::new(pool));
    }

    /// How many updates have arrived but have to wait for their chunks.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Whether the server has answered, so that it can receive commands.
    pub fn is_welcome(&self) -> bool {
        self.welcome.is_some()
    }

    /// The part of the world that the client knows, as it was at [`Self::time`].
    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    pub fn time(&self) -> WorldTime {
        self.time
    }

    /// Asks for the chunks around a place. The server may send fewer than that.
    pub fn look(&mut self, view: View) {
        self.new_view = Some(view);
        self.send_view();
    }

    /// Asks the server to do something. Returns the number that the answer will have.
    ///
    /// Nothing happens here until the server has decided.
    pub fn command(&mut self, name: &Name, content: Vec<u8>) -> Result<u64, CommandError> {
        let welcome = self.welcome.as_ref().ok_or(CommandError::TooEarly)?;
        let kind = welcome.commands.get(name).ok_or(CommandError::Unknown)?;
        if content.len() > MAX_COMMAND {
            return Err(CommandError::TooLarge);
        }
        let number = self.last_number + 1;
        let command = message::write(&ToServer::Command {
            number,
            kind: *kind,
            content,
        });
        self.connection.send(Kind::Reliable, command)?;
        self.last_number = number;
        Ok(number)
    }

    /// Applies the next update that has arrived, if any. Call this until it returns `None`.
    ///
    /// Once this has failed, the connection is closed, and it keeps failing for the same reason.
    pub fn poll(&mut self) -> Result<Option<Applied>, Disconnected> {
        if let Some(end) = &self.end {
            return Err(end.clone());
        }
        let result = self.next_update();
        if let Err(end) = &result {
            tracing::debug!(reason = %end, "disconnected");
            self.connection.close();
            self.end = Some(end.clone());
        }
        result
    }

    /// Does nothing if the connection is full. Then the next call of `poll` tries again.
    fn send_view(&mut self) {
        if let Some(view) = self.new_view {
            let look = message::write(&ToServer::Look(view));
            if self.connection.send(Kind::Reliable, look).is_ok() {
                self.new_view = None;
            }
        }
    }

    fn next_update(&mut self) -> Result<Option<Applied>, Disconnected> {
        self.send_view();
        if self.last_words.is_none()
            && let Err(end) = self.receive()
        {
            self.last_words = Some(end);
        }
        if let Some(unpacker) = &self.unpacker {
            unpacker.collect(&mut self.waiting);
        }
        match self.waiting.front() {
            Some(first) if !first.is_ready() => Ok(None),
            Some(_) => {
                let first = self.waiting.pop_front();
                self.apply(first.expect("it was just there")).map(Some)
            }
            None => self.last_words.clone().map_or(Ok(None), Err),
        }
    }

    /// Reads messages until enough updates are waiting.
    fn receive(&mut self) -> Result<(), Disconnected> {
        let max_waiting = self.unpacker.as_ref().map_or(1, |_| MAX_WAITING);
        while self.waiting.len() < max_waiting
            && let Some((kind, bytes)) = self.connection.receive()?
        {
            if kind != Kind::Reliable {
                return Err(Disconnected::Unexpected("a quick message"));
            }
            match message::read(&bytes)? {
                ToClient::Welcome {
                    time,
                    commands,
                    max_refined,
                } => self.enter(time, commands, max_refined)?,
                ToClient::Update(update) => {
                    let Some(Welcome { codec, .. }) = &self.welcome else {
                        return Err(Disconnected::Unexpected("an update before the welcome"));
                    };
                    let unpacker = self.unpacker.as_mut();
                    let incoming = Incoming::new(update, unpacker, codec.max_refined());
                    self.waiting.push_back(incoming);
                }
                ToClient::Goodbye(reason) => return Err(Disconnected::Goodbye(reason)),
            }
        }
        Ok(())
    }

    fn enter(
        &mut self,
        time: WorldTime,
        commands: Vec<Name>,
        max_refined: u32,
    ) -> Result<(), Disconnected> {
        if self.is_welcome() {
            return Err(Disconnected::Unexpected("a second welcome"));
        }
        let max_refined = max_refined as usize;
        if max_refined > LocalPos::COUNT {
            return Err(Disconnected::Unexpected("an impossible limit"));
        }
        self.time = time;
        self.welcome = Some(Welcome {
            commands: commands.into_iter().zip(0..=u16::MAX).collect(),
            codec: Codec::new(max_refined),
        });
        Ok(())
    }

    fn apply(&mut self, incoming: Incoming) -> Result<Applied, Disconnected> {
        let Some(Welcome { codec, .. }) = &mut self.welcome else {
            return Err(Disconnected::Unexpected("an update before the welcome"));
        };
        let (update, chunks) = incoming.unpack(codec)?;
        if update.time <= self.time {
            return Err(Disconnected::Unexpected("an update from the past"));
        }
        self.time = update.time;

        const MISSING: Disconnected = Disconnected::Unexpected("a change to a missing chunk");
        for at in &update.left {
            self.grid.remove(*at).ok_or(MISSING)?;
        }
        let mut edit = self.grid.edit();
        for ChunkBytes { at, bytes } in &update.changed {
            let patch = codec.read_patch(bytes)?;
            edit.apply(*at, &patch).map_err(|_| MISSING)?;
        }
        let changes = edit.commit();
        let mut entered = Vec::with_capacity(chunks.len());
        for (at, chunk) in chunks {
            self.grid.insert(at, chunk);
            entered.push(at);
        }
        Ok(Applied {
            time: update.time,
            left: update.left,
            changes,
            entered,
            answers: update.answers,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    use hs_core::{
        jobs::{Lane, Priority},
        pos::{MicroPos, SpaceId},
    };
    use hs_net::{
        clock::Clock,
        memory::{Link, MemoryConnection, pair},
        message::Update,
    };
    use hs_world::{
        chunk::{Brick, Chunk},
        material::MaterialId,
    };

    use super::*;

    const PLAYER: PlayerId = PlayerId(7);
    const STONE: MaterialId = MaterialId(1);

    fn at(x: i64) -> InSpace<ChunkPos> {
        InSpace {
            space: SpaceId::DEFAULT,
            pos: ChunkPos::new(x, 0, 0).unwrap(),
        }
    }

    fn view(x: i64) -> View {
        View {
            center: at(x),
            radius: 1,
            height: 1,
        }
    }

    /// The other end of the connection.
    struct Server(MemoryConnection);

    impl Server {
        fn say(&mut self, message: &ToClient) {
            self.0
                .send(Kind::Reliable, message::write(message))
                .unwrap();
        }

        fn hear(&mut self) -> Option<ToServer> {
            let (_, bytes) = self.0.receive().unwrap()?;
            Some(message::read(&bytes).unwrap())
        }
    }

    fn welcome() -> ToClient {
        ToClient::Welcome {
            time: WorldTime(5),
            commands: ["test:a", "test:b"]
                .map(|name| name.parse().unwrap())
                .to_vec(),
            max_refined: 10,
        }
    }

    fn connected(link: Link) -> (Client, Server) {
        let (ours, theirs) = pair(&Clock::real(), link);
        (Client::connect(Box::new(ours), PLAYER), Server(theirs))
    }

    fn welcomed() -> (Client, Server) {
        let (mut client, mut server) = connected(Link::default());
        server.say(&welcome());
        assert_eq!(client.poll(), Ok(None));
        server.hear().unwrap();
        (client, server)
    }

    fn whole(x: i64) -> ChunkBytes {
        ChunkBytes {
            at: at(x),
            bytes: Codec::new(10).write_chunk(&Chunk::uniform(STONE)),
        }
    }

    fn patch(x: i64) -> ChunkBytes {
        let chunk = Chunk::uniform(MaterialId(2));
        ChunkBytes {
            at: at(x),
            bytes: Codec::new(10).write_patch(&chunk, &[LocalPos::from_index(4).unwrap()]),
        }
    }

    #[test]
    fn introduces_itself_and_learns_about_the_server() {
        let (mut client, mut server) = connected(Link::default());
        let hello = ToServer::Hello {
            version: VERSION,
            player: PLAYER,
        };
        assert_eq!(server.hear(), Some(hello));
        assert!(!client.is_welcome());
        server.say(&welcome());
        assert_eq!(client.poll(), Ok(None));
        assert!(client.is_welcome());
        assert_eq!(client.time(), WorldTime(5));
    }

    #[test]
    fn commands_are_numbered_and_checked_before_they_are_sent() {
        let (mut client, mut server) = connected(Link::default());
        let [a, b, c] = ["test:a", "test:b", "test:c"].map(|name| name.parse().unwrap());
        assert_eq!(client.command(&a, vec![]), Err(CommandError::TooEarly));
        server.say(&welcome());
        client.poll().unwrap();
        server.hear();
        assert_eq!(client.command(&c, vec![]), Err(CommandError::Unknown));
        assert_eq!(
            client.command(&a, vec![0; MAX_COMMAND + 1]),
            Err(CommandError::TooLarge)
        );
        assert_eq!(client.command(&b, vec![3]), Ok(1));
        assert_eq!(client.command(&a, vec![0; MAX_COMMAND]), Ok(2));
        for (expected, kind, content) in [(1, 1, vec![3]), (2, 0, vec![0; MAX_COMMAND])] {
            let command = ToServer::Command {
                number: expected,
                kind,
                content,
            };
            assert_eq!(server.hear(), Some(command));
        }
    }

    #[test]
    fn a_full_connection_delays_the_view_but_refuses_commands() {
        let link = Link {
            capacity: 80,
            ..Link::default()
        };
        let (mut client, mut server) = connected(link);
        client.look(view(1));
        client.look(view(2));
        client.look(view(3));
        server.say(&welcome());
        client.poll().unwrap();
        let command = client.command(&"test:a".parse().unwrap(), vec![]);
        assert_eq!(command, Err(CommandError::Send(SendError::Full)));
        server.hear().unwrap();
        // There was room for one of them, and the last one is still waiting.
        assert_eq!(server.hear(), Some(ToServer::Look(view(1))));
        assert_eq!(server.hear(), None);
        client.poll().unwrap();
        assert_eq!(server.hear(), Some(ToServer::Look(view(3))));
        client.poll().unwrap();
        assert_eq!(server.hear(), None);
    }

    #[test]
    fn an_update_is_applied_and_reported() {
        let (mut client, mut server) = welcomed();
        let first = Update {
            time: WorldTime(6),
            entered: vec![whole(1), whole(2)],
            ..Update::default()
        };
        let answer = Answer {
            number: 1,
            result: Ok(()),
        };
        let second = Update {
            time: WorldTime(9),
            left: vec![at(1)],
            changed: vec![patch(2)],
            entered: vec![whole(1)],
            answers: vec![answer.clone()],
        };
        server.say(&ToClient::Update(first));
        server.say(&ToClient::Update(second));
        let applied = client.poll().unwrap().unwrap();
        assert_eq!(applied.entered, [at(1), at(2)]);
        assert_eq!(
            client.time(),
            WorldTime(6),
            "updates are applied one by one"
        );
        let applied = client.poll().unwrap().unwrap();
        assert_eq!((applied.time, client.time()), (WorldTime(9), WorldTime(9)));
        assert_eq!((applied.left, applied.entered), (vec![at(1)], vec![at(1)]));
        assert_eq!(applied.answers, [answer]);
        assert_eq!(applied.changes[0].at, at(2));
        assert_eq!(
            Some(applied.changes[0].revision),
            client.grid().revision(at(2))
        );
        let changed = client.grid().chunk(at(2)).unwrap();
        let cell = changed.cell(LocalPos::from_index(4).unwrap());
        assert_eq!(cell.solid.material(), MaterialId(2));
        assert_eq!(client.poll(), Ok(None));
    }

    /// A pool with one thread that does nothing until told.
    struct Asleep {
        pool: JobPool,
        lane: Lane<()>,
        wake: mpsc::Sender<()>,
    }

    impl Asleep {
        fn new(max_waiting: usize) -> Self {
            let pool = JobPool::new(1, max_waiting).unwrap();
            let lane = pool.lane(max_waiting + 1);
            let (wake, asleep) = mpsc::channel();
            let sleep = move |_: &_| asleep.recv().unwrap();
            lane.submit(Priority::Urgent, sleep).unwrap();
            while pool.stats().running == 0 {
                std::thread::yield_now();
            }
            Self { pool, lane, wake }
        }
    }

    fn update(time: u64, entered: Vec<ChunkBytes>) -> ToClient {
        ToClient::Update(Update {
            time: WorldTime(time),
            entered,
            ..Update::default()
        })
    }

    /// Polls until something happens.
    fn wait(client: &mut Client) -> Result<Applied, Disconnected> {
        let start = Instant::now();
        loop {
            if let Some(applied) = client.poll()? {
                return Ok(applied);
            }
            assert!(start.elapsed() < Duration::from_secs(20), "nothing happens");
            std::thread::yield_now();
        }
    }

    #[test]
    fn updates_stay_in_order_while_chunks_are_unpacked() {
        let asleep = Asleep::new(100);
        let (mut client, mut server) = welcomed();
        client.unpack_with(&asleep.pool);
        server.say(&update(6, vec![]));
        server.say(&update(7, vec![whole(1), whole(2)]));
        server.say(&ToClient::Update(Update {
            time: WorldTime(8),
            left: vec![at(2)],
            changed: vec![patch(1)],
            ..Update::default()
        }));
        server.say(&ToClient::Goodbye("maintenance".to_owned()));
        server.0.close();
        assert_eq!(client.poll().unwrap().unwrap().time, WorldTime(6));
        for _ in 0..3 {
            assert_eq!(client.poll(), Ok(None));
            assert_eq!((client.time(), client.waiting()), (WorldTime(6), 2));
            assert_eq!(client.grid().positions().count(), 0);
        }
        asleep.wake.send(()).unwrap();
        assert_eq!(wait(&mut client).unwrap().entered, [at(1), at(2)]);
        assert_eq!(client.time(), WorldTime(7));
        assert_eq!(client.grid().positions().count(), 2);
        // Has nothing to unpack, so it comes at once.
        let last = client.poll().unwrap().unwrap();
        assert_eq!((last.left, last.changes.len()), (vec![at(2)], 1));
        let end = Disconnected::Goodbye("maintenance".to_owned());
        assert_eq!(client.poll(), Err(end));
    }

    #[test]
    fn clients_can_share_threads_even_if_their_worlds_have_other_limits() {
        let pool = JobPool::new(1, 100).unwrap();
        let mut brick = Brick::filled(STONE);
        brick.set(MicroPos::from_index(3).unwrap(), MaterialId(2));
        let mut grid = Grid::default();
        grid.insert(at(1), Chunk::uniform(STONE));
        let mut edit = grid.edit();
        for index in 0..5 {
            let voxel = at(1).pos.voxel(LocalPos::from_index(index).unwrap());
            let voxel = InSpace {
                space: SpaceId::DEFAULT,
                pos: voxel,
            };
            edit.set_brick(voxel, STONE, brick.clone()).unwrap();
        }
        edit.commit();
        let bytes = Codec::new(10).write_chunk(grid.chunk(at(1)).unwrap());
        for (max_refined, is_fine) in [(10, true), (4, false), (5, true)] {
            let (mut client, mut server) = connected(Link::default());
            client.unpack_with(&pool);
            server.say(&ToClient::Welcome {
                time: WorldTime(5),
                commands: vec![],
                max_refined,
            });
            let bytes = bytes.clone();
            server.say(&update(6, vec![ChunkBytes { at: at(1), bytes }]));
            assert_eq!(wait(&mut client).is_ok(), is_fine, "{max_refined}");
        }
    }

    #[test]
    fn only_a_few_updates_wait_in_memory() {
        let asleep = Asleep::new(100);
        let (mut client, mut server) = welcomed();
        client.unpack_with(&asleep.pool);
        for x in 0..30 {
            server.say(&update(6 + x, vec![whole(x as i64)]));
        }
        for _ in 0..3 {
            assert_eq!(client.poll(), Ok(None));
            assert_eq!(client.waiting(), 8);
        }
        asleep.wake.send(()).unwrap();
        for x in 0..30 {
            assert_eq!(wait(&mut client).unwrap().entered, [at(x)]);
        }
        assert_eq!((client.poll(), client.waiting()), (Ok(None), 0));
    }

    #[test]
    fn a_pool_without_room_changes_nothing() {
        let asleep = Asleep::new(1);
        let nothing = |_: &_| {};
        asleep.lane.submit(Priority::Idle, nothing).unwrap();
        let (mut client, mut server) = welcomed();
        client.unpack_with(&asleep.pool);
        server.say(&update(6, vec![whole(1), whole(2)]));
        assert_eq!(client.poll().unwrap().unwrap().entered, [at(1), at(2)]);
        assert_eq!(client.grid().chunk(at(2)), Some(&Chunk::uniform(STONE)));
        asleep.wake.send(()).unwrap();

        // The pool disappears while something is being unpacked.
        let asleep = Asleep::new(100);
        client.unpack_with(&asleep.pool);
        server.say(&update(7, vec![whole(3)]));
        assert_eq!(client.poll(), Ok(None));
        asleep.wake.send(()).unwrap();
        drop(asleep);
        assert_eq!(wait(&mut client).unwrap().entered, [at(3)]);
        assert_eq!(client.grid().chunk(at(3)), Some(&Chunk::uniform(STONE)));
    }

    #[test]
    fn damage_that_is_found_in_the_background_ends_the_connection() {
        let pool = JobPool::new(2, 100).unwrap();
        let damaged = ChunkBytes {
            at: at(3),
            bytes: vec![1, 2, 3],
        };
        let many = (10..100).map(whole).chain([damaged]).collect();
        for (first, second) in [(vec![whole(1)], many), (vec![], vec![whole(1), patch(2)])] {
            let (mut client, mut server) = welcomed();
            client.unpack_with(&pool);
            server.say(&update(6, first));
            server.say(&update(7, second));
            assert_eq!(wait(&mut client).unwrap().time, WorldTime(6));
            let end = wait(&mut client).unwrap_err();
            assert!(matches!(end, Disconnected::BadData(_)), "{end:?}");
            assert_eq!(client.poll(), Err(end));
        }
        // Reading ahead does not let a client overlook mistakes.
        let (mut client, mut server) = connected(Link::default());
        client.unpack_with(&pool);
        server.say(&update(6, vec![]));
        server.say(&welcome());
        assert!(matches!(client.poll(), Err(Disconnected::Unexpected(_))));
    }

    #[test]
    fn a_goodbye_is_final() {
        let (mut client, mut server) = welcomed();
        server.say(&ToClient::Goodbye("maintenance".to_owned()));
        server.0.close();
        let reason = Err(Disconnected::Goodbye("maintenance".to_owned()));
        assert_eq!(client.poll(), reason);
        assert_eq!(client.poll(), reason);
        let command = client.command(&"test:a".parse().unwrap(), vec![]);
        assert_eq!(command, Err(CommandError::Send(SendError::Closed(Closed))));
        client.look(view(1));
    }

    #[test]
    fn a_server_that_talks_nonsense_is_left() {
        let update = |update| {
            let time = WorldTime(6);
            ToClient::Update(Update { time, ..update })
        };
        let old = Update {
            time: WorldTime(5),
            ..Update::default()
        };
        let damaged = || ChunkBytes {
            at: at(1),
            bytes: vec![1, 2, 3],
        };
        let endless = ToClient::Welcome {
            time: WorldTime(5),
            commands: vec![],
            max_refined: 1 << 30,
        };
        let cases = [
            (false, update(Update::default())),
            (false, endless),
            (true, welcome()),
            (true, ToClient::Update(old)),
            (
                true,
                update(Update {
                    left: vec![at(1)],
                    ..Update::default()
                }),
            ),
            (
                true,
                update(Update {
                    changed: vec![patch(1)],
                    ..Update::default()
                }),
            ),
            (
                true,
                update(Update {
                    entered: vec![whole(1), damaged()],
                    ..Update::default()
                }),
            ),
            (
                true,
                update(Update {
                    entered: vec![whole(1)],
                    changed: vec![damaged()],
                    ..Update::default()
                }),
            ),
        ];
        for (greeted, message) in cases {
            let (mut client, mut server) = connected(Link::default());
            if greeted {
                server.say(&welcome());
            }
            server.say(&message);
            let polls = std::iter::repeat_with(|| client.poll()).take(5);
            let end = polls.filter_map(Result::err).next();
            let end = end.unwrap_or_else(|| panic!("{message:?} was accepted"));
            let expected = matches!(end, Disconnected::Unexpected(_) | Disconnected::BadData(_));
            assert!(expected, "{message:?} led to {end:?}");
            assert_eq!(
                server.0.send(Kind::Reliable, vec![]),
                Err(SendError::Closed(Closed))
            );
        }

        let (mut client, mut server) = welcomed();
        server.0.send(Kind::Reliable, vec![99]).unwrap();
        assert_eq!(
            client.poll(),
            Err(Disconnected::BadMessage(BadMessage::Damaged))
        );
        let (mut client, mut server) = welcomed();
        server.0.send(Kind::Quick, vec![0]).unwrap();
        assert!(matches!(client.poll(), Err(Disconnected::Unexpected(_))));
    }
}
