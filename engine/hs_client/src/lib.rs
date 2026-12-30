//! The client's side of the game.
//!
//! This is a copy of the world that follows the server, the own player, who does not wait for the
//! server, and the surfaces and eyes for the picture.

mod predict;
pub mod smooth;
pub mod surfaces;
mod unpack;

use std::{collections::VecDeque, sync::Arc};

use glam::DVec3;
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
        self, Answer, BadMessage, ChunkBytes, MAX_AHEAD, MAX_COMMAND, ToClient, ToServer, VERSION,
        You,
    },
};
use hs_sim::movement::{Input, Mover, Target};
use hs_world::{
    encode::{BadData, Codec},
    grid::{ChunkChange, EditError, Grid, Rules},
    material::Materials,
};

pub use crate::predict::Change;
use crate::{
    predict::Prediction,
    unpack::{Incoming, Unpacker},
};

/// How many updates can wait until their chunks are unpacked. The others wait in the connection.
const MAX_WAITING: usize = 8;

/// Follows a server and holds a copy of the part of the world that it can see.
///
/// The own player moves at once, and commands can show at once what they are expected to do. When
/// the server decides differently, both are corrected.
pub struct Client {
    connection: Box<dyn Connection>,
    /// `None` until the server has welcomed the client.
    welcome: Option<Welcome>,
    /// What the server has confirmed, together with all guesses.
    grid: Grid,
    /// `None` until the first update.
    prediction: Option<Prediction>,
    time: WorldTime,
    /// How far the player wants to see, if the server does not know yet.
    new_sight: Option<(u8, u8)>,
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
    /// The part of the world that the client knows, exactly as it is on the server.
    confirmed: Grid,
}

/// What one update from the server has done to the copy.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    /// The copy now looks like the world at this time.
    pub time: WorldTime,
    /// Chunks that are gone. This comes first: a chunk can leave and enter in one update.
    pub left: Vec<InSpace<ChunkPos>>,
    /// What looks different now, except for what is new. Whatever a command has already shown is
    /// not listed again.
    pub changes: Vec<ChunkChange>,
    /// Chunks that are new, or have been replaced.
    pub entered: Vec<InSpace<ChunkPos>>,
    /// What became of earlier commands. Their effects are part of this update.
    pub answers: Vec<Answer>,
    /// Where the player was thought to be, if that was not exactly right.
    pub corrected: Option<InSpace<DVec3>>,
}

/// A command that is on its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    /// The answer will have the same.
    pub number: u64,
    /// What looks different now, because the command is expected to do it.
    pub changes: Vec<ChunkChange>,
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
    ///
    /// `materials` have to be the same as on the server. If a number is unknown here, the client
    /// leaves.
    pub fn connect(
        mut connection: Box<dyn Connection>,
        player: PlayerId,
        materials: Arc<Materials>,
    ) -> Self {
        let hello = message::write(&ToServer::Hello {
            version: VERSION,
            player,
        });
        // If the connection is already closed, the first call of `poll` tells.
        let _ = connection.send(Kind::Reliable, hello);
        Self {
            connection,
            welcome: None,
            // The server makes sure that there are not too many refined voxels. While guesses
            // change, there can be more for a moment.
            grid: Grid::new(Rules {
                max_refined: LocalPos::COUNT,
                materials,
            }),
            prediction: None,
            time: WorldTime::default(),
            new_sight: None,
            last_number: 0,
            waiting: VecDeque::new(),
            last_words: None,
            unpacker: None,
            end: None,
        }
    }

    /// From now on, there are more materials, or the same ones are different. The server must not
    /// use a new one before that, and every number still has to mean the same.
    pub fn set_materials(&mut self, materials: Arc<Materials>) {
        self.grid.set_materials(materials.clone());
        if let Some(Welcome {
            codec, confirmed, ..
        }) = &mut self.welcome
        {
            confirmed.set_materials(materials);
            *codec = Codec::new(confirmed.rules().clone());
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

    /// The part of the world that the client knows, with everything that its own commands are
    /// expected to change.
    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// The part of the world that the client knows, exactly as it was at [`Self::time`]. `None`
    /// before the server has welcomed the client.
    pub fn confirmed(&self) -> Option<&Grid> {
        self.welcome.as_ref().map(|welcome| &welcome.confirmed)
    }

    /// The own player after the last step. `None` until the server has said where they are.
    pub fn player(&self) -> Option<&Mover> {
        self.prediction.as_ref().map(Prediction::player)
    }

    /// How many steps the server has not confirmed yet.
    pub fn unconfirmed(&self) -> usize {
        self.prediction.as_ref().map_or(0, Prediction::unconfirmed)
    }

    pub fn time(&self) -> WorldTime {
        self.time
    }

    /// Asks for the chunks around the player, this many in every direction, and up and down. The
    /// server may send fewer than that.
    pub fn look(&mut self, radius: u8, height: u8) {
        self.new_sight = Some((radius, height));
        self.send_sight();
    }

    /// Moves the player for one [`STEP`](hs_sim::movement::STEP).
    ///
    /// Returns `false` if nobody knows yet where they are, or if the server is so far behind that
    /// they have to wait.
    pub fn step(&mut self, input: Input) -> bool {
        let Some(prediction) = &mut self.prediction else {
            return false;
        };
        if prediction.unconfirmed() >= MAX_AHEAD {
            return false;
        }
        prediction.step(&self.grid, input, self.last_number);
        // If this gets lost, the next message has the same steps.
        let steps = message::write(&prediction.message());
        let _ = self.connection.send(Kind::Quick, steps);
        true
    }

    /// Asks the server to do something, right after the last step.
    ///
    /// `target` is the place that this is about, and has to be within the player's reach.
    /// `guess` is what the server will probably change, in the same order. It shows at once, but
    /// not if it is more than all open commands together may guess. If the server decides
    /// something else, that replaces the guess together with the answer.
    pub fn command(
        &mut self,
        name: &Name,
        target: Option<Target>,
        content: Vec<u8>,
        guess: &[Change],
    ) -> Result<Sent, CommandError> {
        let welcome = self.welcome.as_mut().ok_or(CommandError::TooEarly)?;
        let kind = welcome.commands.get(name).ok_or(CommandError::Unknown)?;
        if content.len() > MAX_COMMAND {
            return Err(CommandError::TooLarge);
        }
        let number = self.last_number + 1;
        let command = message::write(&ToServer::Command {
            number,
            after: self.prediction.as_ref().map_or(0, Prediction::last_step),
            kind: *kind,
            target,
            content,
        });
        self.connection.send(Kind::Reliable, command)?;
        self.last_number = number;
        let mut changes = vec![];
        if let Some(prediction) = &mut self.prediction
            && prediction.guess(number, target, guess)
        {
            changes = prediction.replay(&mut welcome.confirmed, &mut self.grid, vec![]);
        }
        Ok(Sent { number, changes })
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
    fn send_sight(&mut self) {
        if let Some((radius, height)) = self.new_sight {
            let look = message::write(&ToServer::Look { radius, height });
            if self.connection.send(Kind::Reliable, look).is_ok() {
                self.new_sight = None;
            }
        }
    }

    fn next_update(&mut self) -> Result<Option<Applied>, Disconnected> {
        self.send_sight();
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
                    let incoming = Incoming::new(*update, unpacker, codec.rules());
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
        let rules = Rules {
            max_refined,
            ..self.grid.rules().clone()
        };
        self.time = time;
        self.welcome = Some(Welcome {
            commands: commands.into_iter().zip(0..=u16::MAX).collect(),
            codec: Codec::new(rules.clone()),
            confirmed: Grid::new(rules),
        });
        Ok(())
    }

    fn apply(&mut self, incoming: Incoming) -> Result<Applied, Disconnected> {
        let Some(Welcome {
            commands,
            codec,
            confirmed,
        }) = &mut self.welcome
        else {
            return Err(Disconnected::Unexpected("an update before the welcome"));
        };
        let (update, chunks) = incoming.unpack(codec)?;
        if update.time <= self.time {
            return Err(Disconnected::Unexpected("an update from the past"));
        }
        self.time = update.time;
        for name in update.commands {
            let number = commands.len().try_into();
            let number = number.map_err(|_| Disconnected::Unexpected("too many commands"))?;
            commands.insert(name, number);
        }

        const MISSING: Disconnected = Disconnected::Unexpected("a change to a missing chunk");
        for at in &update.left {
            confirmed.remove(*at).ok_or(MISSING)?;
            self.grid.remove(*at);
        }
        let mut edit = confirmed.edit();
        for ChunkBytes { at, bytes } in &update.changed {
            let patch = codec.read_patch(bytes)?;
            edit.apply(*at, &patch).map_err(|error| match error {
                EditError::Unloaded { .. } => MISSING,
                EditError::TooManyRefined { .. } => {
                    Disconnected::Unexpected("too many refined voxels")
                }
                EditError::UnknownMaterial(_) => Disconnected::Unexpected("an unknown material"),
            })?;
        }
        let mut changed = vec![];
        for ChunkChange { at, voxels, .. } in edit.commit() {
            let voxels = voxels.into_iter().map(|voxel| InSpace {
                space: at.space,
                pos: at.pos.voxel(voxel.pos),
            });
            changed.extend(voxels);
        }
        let mut entered = Vec::with_capacity(chunks.len());
        for (at, chunk) in chunks {
            confirmed.insert(at, chunk.clone());
            self.grid.insert(at, chunk);
            entered.push(at);
        }

        let before = self.prediction.as_ref().map(|old| *old.player());
        let answered = update.answers.last().map(|answer| answer.number);
        let prediction = confirm(&mut self.prediction, &update.you, answered)?;
        let changes = prediction.replay(confirmed, &mut self.grid, changed);
        let now = prediction.player();
        let corrected = before
            .filter(|before| (before.space(), before.body()) != (now.space(), now.body()))
            .map(|before| InSpace {
                space: before.space(),
                pos: before.body().at,
            });
        Ok(Applied {
            time: update.time,
            left: update.left,
            changes,
            entered,
            answers: update.answers,
            corrected,
        })
    }
}

/// Takes in what the server says about the player.
fn confirm<'a>(
    prediction: &'a mut Option<Prediction>,
    you: &You,
    answered: Option<u64>,
) -> Result<&'a mut Prediction, Disconnected> {
    let known = prediction.as_ref().map(|old| *old.known().abilities());
    let abilities = you.abilities.or(known);
    let abilities = abilities.ok_or(Disconnected::Unexpected("a player without abilities"))?;
    let player = Mover::new(you.space, you.body, abilities)
        .map_err(|_| Disconnected::Unexpected("an impossible player"))?;
    match prediction {
        Some(old) if you.step < old.confirmed() => {
            Err(Disconnected::Unexpected("a step from the past"))
        }
        Some(old) if you.step > old.last_step() => {
            Err(Disconnected::Unexpected("a step that nobody has made"))
        }
        Some(old) => {
            old.confirm(player, you.step, answered);
            Ok(old)
        }
        None => Ok(prediction.insert(Prediction::new(player, you.step))),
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
        message::{Step, Update},
    };
    use hs_sim::movement::{Abilities, Body};
    use hs_world::{
        chunk::{Brick, Chunk, Solid},
        grid::DEFAULT_MAX_REFINED,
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

    const ABILITIES: Abilities = Abilities {
        width: 0.5,
        height: 1.75,
        crouched_height: 1.0,
        eyes: 1.5,
        speed: 5.0,
        sprint_speed: 8.0,
        crouch_speed: 2.0,
        ground_acceleration: 60.0,
        air_acceleration: 12.0,
        gravity: 28.0,
        jump_speed: 8.0,
        max_fall: 60.0,
        step: 0.5,
        mantle: 1.5,
        mantle_speed: 4.0,
        reach: 5.0,
        flying: None,
    };

    /// In a place where nothing is loaded, so they stay there.
    fn you(step: u64) -> You {
        You {
            step,
            space: SpaceId(9),
            body: Body::new(DVec3::new(0.5, 0.0, 0.5)),
            abilities: Some(ABILITIES),
        }
    }

    /// An update without any news.
    fn empty(time: u64) -> Update {
        Update {
            time: WorldTime(time),
            you: you(0),
            left: vec![],
            changed: vec![],
            entered: vec![],
            answers: vec![],
            commands: vec![],
        }
    }

    fn tell(update: Update) -> ToClient {
        ToClient::Update(Box::new(update))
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
        knowing(Materials::all_solid(), link)
    }

    fn knowing(materials: Materials, link: Link) -> (Client, Server) {
        let (ours, theirs) = pair(&Clock::real(), link);
        let client = Client::connect(Box::new(ours), PLAYER, Arc::new(materials));
        (client, Server(theirs))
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
            bytes: Codec::new(Rules::all_solid(10)).write_chunk(&Chunk::uniform(STONE)),
        }
    }

    fn patch(x: i64) -> ChunkBytes {
        let chunk = Chunk::uniform(MaterialId(2));
        ChunkBytes {
            at: at(x),
            bytes: Codec::new(Rules::all_solid(10))
                .write_patch(&chunk, &[LocalPos::from_index(4).unwrap()]),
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

    /// Sends a command without a guess, and returns its number.
    fn send(client: &mut Client, name: &Name, content: Vec<u8>) -> Result<u64, CommandError> {
        let sent = client.command(name, None, content, &[])?;
        assert_eq!(sent.changes, []);
        Ok(sent.number)
    }

    #[test]
    fn commands_are_numbered_and_checked_before_they_are_sent() {
        let (mut client, mut server) = connected(Link::default());
        let [a, b, c] = ["test:a", "test:b", "test:c"].map(|name| name.parse().unwrap());
        assert_eq!(send(&mut client, &a, vec![]), Err(CommandError::TooEarly));
        server.say(&welcome());
        client.poll().unwrap();
        server.hear();
        assert_eq!(send(&mut client, &c, vec![]), Err(CommandError::Unknown));
        assert_eq!(
            send(&mut client, &a, vec![0; MAX_COMMAND + 1]),
            Err(CommandError::TooLarge)
        );
        assert_eq!(send(&mut client, &b, vec![3]), Ok(1));
        assert_eq!(send(&mut client, &a, vec![0; MAX_COMMAND]), Ok(2));
        server.say(&tell(Update {
            commands: vec!["test:0".parse().unwrap(), c.clone()],
            ..empty(6)
        }));
        client.poll().unwrap();
        assert_eq!(send(&mut client, &c, vec![4]), Ok(3));
        let sent = [
            (1, 1, vec![3]),
            (2, 0, vec![0; MAX_COMMAND]),
            (3, 3, vec![4]),
        ];
        for (expected, kind, content) in sent {
            let command = ToServer::Command {
                number: expected,
                after: 0,
                kind,
                target: None,
                content,
            };
            assert_eq!(server.hear(), Some(command));
        }
    }

    #[test]
    fn a_full_connection_delays_a_wish_but_refuses_commands() {
        let link = Link {
            capacity: 60,
            ..Link::default()
        };
        let (mut client, mut server) = connected(link);
        (1..=20).for_each(|radius| client.look(radius, 3));
        server.say(&welcome());
        client.poll().unwrap();
        let command = send(&mut client, &"test:a".parse().unwrap(), vec![]);
        assert_eq!(command, Err(CommandError::Send(SendError::Full)));
        server.hear().unwrap();
        // There was room for some of them, and the last one is still waiting.
        let look = |radius| ToServer::Look { radius, height: 3 };
        let heard: Vec<_> = std::iter::from_fn(|| server.hear()).collect();
        assert!((1..19).contains(&heard.len()), "{heard:?}");
        assert_eq!(heard[0], look(1));
        client.poll().unwrap();
        assert_eq!(server.hear(), Some(look(20)));
        client.poll().unwrap();
        assert_eq!(server.hear(), None);
    }

    #[test]
    fn an_update_is_applied_and_reported() {
        let (mut client, mut server) = welcomed();
        let first = Update {
            entered: vec![whole(1), whole(2)],
            ..empty(6)
        };
        let answer = Answer {
            number: 1,
            result: Ok(()),
        };
        let second = Update {
            left: vec![at(1)],
            changed: vec![patch(2)],
            entered: vec![whole(1)],
            answers: vec![answer.clone()],
            ..empty(9)
        };
        server.say(&tell(first));
        server.say(&tell(second));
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

    #[test]
    fn steps_are_repeated_until_the_server_has_confirmed_them() {
        let (mut client, mut server) = welcomed();
        let steps = |client: &mut Client, server: &mut Server| {
            assert!(client.step(Input::default()));
            let Some(ToServer::Steps {
                first,
                command,
                steps,
            }) = server.hear()
            else {
                panic!("these are not steps");
            };
            let commands: Vec<_> = steps.iter().map(|step: &Step| step.commands).collect();
            (first, command, commands)
        };
        assert!(!client.step(Input::default()), "nobody knows where");
        assert_eq!((client.player(), client.unconfirmed()), (None, 0));
        let confirm = |client: &mut Client, server: &mut Server, time, step| {
            let you = you(step);
            server.say(&tell(Update { you, ..empty(time) }));
            client.poll().unwrap().unwrap()
        };
        confirm(&mut client, &mut server, 6, 10);
        assert_eq!(steps(&mut client, &mut server), (11, 0, vec![0]));
        assert_eq!(steps(&mut client, &mut server), (11, 0, vec![0, 0]));
        let a = "test:a".parse().unwrap();
        for number in [1, 2] {
            assert_eq!(send(&mut client, &a, vec![]), Ok(number));
            let Some(ToServer::Command { after, .. }) = server.hear() else {
                panic!("this is not a command");
            };
            assert_eq!(after, 12);
        }
        assert_eq!(steps(&mut client, &mut server), (11, 0, vec![0, 0, 2]));
        assert_eq!(steps(&mut client, &mut server), (11, 0, vec![0, 0, 2, 0]));
        assert_eq!(confirm(&mut client, &mut server, 7, 12).corrected, None);
        assert_eq!(client.unconfirmed(), 2);
        assert_eq!(steps(&mut client, &mut server), (13, 2, vec![0, 0, 0]));
        confirm(&mut client, &mut server, 8, 15);
        assert_eq!(client.unconfirmed(), 0);
        assert_eq!(steps(&mut client, &mut server), (16, 2, vec![0]));
        // Now it stops, so the player has to wait at some point.
        let count = (0..500).filter(|_| client.step(Input::default())).count();
        assert_eq!((count, client.unconfirmed()), (MAX_AHEAD - 1, MAX_AHEAD));
        confirm(&mut client, &mut server, 9, 18);
        let count = (0..500).filter(|_| client.step(Input::default())).count();
        assert_eq!(count, 3);
    }

    #[test]
    fn a_guess_shows_at_once_and_gives_way_to_the_answer() {
        const WOOD: MaterialId = MaterialId(2);
        const GLASS: MaterialId = MaterialId(3);
        let voxel = |x, index| InSpace {
            space: SpaceId::DEFAULT,
            pos: at(x).pos.voxel(LocalPos::from_index(index).unwrap()),
        };
        let material = |grid: &Grid, at| grid.cell(at).unwrap().solid.material();
        let a = "test:a".parse().unwrap();
        let wood = [Change::Voxel(voxel(1, 4), WOOD)];
        let elsewhere = Target {
            at: voxel(1, 4),
            micro: None,
        };
        let too_many = vec![wood[0]; 4097];
        let half = [wood[0], Change::Voxel(voxel(7, 4), WOOD)];
        let answer = |number| Answer {
            number,
            result: Ok(()),
        };
        for (target, guess, shows) in [
            (None, &wood[..], true),
            (None, &too_many[..4096], true),
            (None, &too_many[..], false),
            (None, &half[..], false),
            (Some(elsewhere), &wood[..], false),
        ] {
            // The server does the same, nothing, or something else.
            for result in [Some(WOOD), None, Some(GLASS)] {
                let (mut client, mut server) = welcomed();
                server.say(&update(6, vec![whole(1), whole(2)]));
                client.poll().unwrap();
                let before = client.grid().revision(at(1)).unwrap();
                let sent = client.command(&a, target, vec![], guess).unwrap();
                let shown = if shows { WOOD } else { STONE };
                assert_eq!(material(client.grid(), voxel(1, 4)), shown);
                assert_eq!(sent.changes.len(), usize::from(shows));
                let confirmed = client.confirmed().unwrap();
                assert_eq!(material(confirmed, voxel(1, 4)), STONE);
                let now = client.grid().revision(at(1)).unwrap();
                assert_eq!(now > before, shows);

                // News about something else change nothing here.
                server.say(&tell(Update {
                    changed: vec![patch(2)],
                    ..empty(7)
                }));
                let changes = client.poll().unwrap().unwrap().changes;
                assert_eq!((changes.len(), changes[0].at), (1, at(2)));
                assert_eq!(material(client.grid(), voxel(1, 4)), shown);
                assert_eq!(client.grid().revision(at(1)), Some(now));

                let end = result.unwrap_or(STONE);
                let chunk = Chunk::uniform(end);
                let bytes = Codec::new(Rules::all_solid(10))
                    .write_patch(&chunk, &[LocalPos::from_index(4).unwrap()]);
                let patch = result.map(|_| ChunkBytes { at: at(1), bytes });
                server.say(&tell(Update {
                    changed: patch.into_iter().collect(),
                    answers: vec![answer(1)],
                    ..empty(8)
                }));
                let changes = client.poll().unwrap().unwrap().changes;
                assert_eq!(changes.len(), usize::from(end != shown));
                assert_eq!(material(client.grid(), voxel(1, 4)), end);
                let same = client.grid().revision(at(1)) == Some(now);
                assert_eq!(same, end == shown);
            }
        }
    }

    #[test]
    fn a_guess_that_fails_halfway_leaves_nothing_for_the_next_one() {
        let (mut client, mut server) = welcomed();
        server.say(&update(6, vec![whole(1)]));
        client.poll().unwrap();
        let voxel = |x| InSpace {
            space: SpaceId::DEFAULT,
            pos: at(x).pos.voxel(LocalPos::from_index(4).unwrap()),
        };
        let a = "test:a".parse().unwrap();
        // Nobody knows the other chunk.
        let half = [1, 7].map(|x| Change::Voxel(voxel(x), MaterialId(2)));
        client.command(&a, None, vec![], &half).unwrap();
        let micro = MicroPos::new(1, 2, 3).unwrap();
        let next = [Change::Micro(voxel(1), micro, MaterialId::AIR)];
        client.command(&a, None, vec![], &next).unwrap();
        let Solid::Refined { parent, brick } = client.grid().cell(voxel(1)).unwrap().solid else {
            panic!("there is no hole in it");
        };
        let other = MicroPos::new(0, 0, 0).unwrap();
        let found = [parent, brick.get(micro), brick.get(other)];
        assert_eq!(found, [STONE, MaterialId::AIR, STONE]);
    }

    #[test]
    fn a_player_who_only_moves_differently_is_corrected_too() {
        let (mut client, mut server) = welcomed();
        let mut velocity = DVec3::ZERO;
        for (time, faster, corrected) in [(6, 0.0, false), (7, 1.0, true), (8, 0.0, false)] {
            velocity.x += faster;
            let mut you = you(0);
            you.body.velocity = velocity;
            server.say(&tell(Update { you, ..empty(time) }));
            let applied = client.poll().unwrap().unwrap();
            assert_eq!(applied.corrected.is_some(), corrected, "{time}");
        }
    }

    #[test]
    fn guesses_survive_when_their_chunk_is_sent_again_and_end_when_it_leaves() {
        const WOOD: MaterialId = MaterialId(2);
        let (mut client, mut server) = welcomed();
        server.say(&update(6, vec![whole(1)]));
        client.poll().unwrap();
        let place = InSpace {
            space: SpaceId::DEFAULT,
            pos: at(1).pos.voxel(LocalPos::from_index(4).unwrap()),
        };
        let guess = [Change::Voxel(place, WOOD)];
        let a = "test:a".parse().unwrap();
        client.command(&a, None, vec![], &guess).unwrap();
        for (time, news) in [
            update(7, vec![whole(1)]),
            tell(Update {
                left: vec![at(1)],
                ..empty(8)
            }),
            update(9, vec![whole(1)]),
        ]
        .into_iter()
        .enumerate()
        {
            server.say(&news);
            client.poll().unwrap().unwrap();
            let cell = client.grid().cell(place);
            let found = cell.map(|cell| cell.solid.material());
            assert_eq!(found, (time != 1).then_some(WOOD));
        }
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
        tell(Update {
            entered,
            ..empty(time)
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
        server.say(&tell(Update {
            left: vec![at(2)],
            changed: vec![patch(1)],
            ..empty(8)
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
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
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
        let bytes = Codec::new(Rules::all_solid(10)).write_chunk(grid.chunk(at(1)).unwrap());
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

    /// Both share threads, so neither may read chunks with the materials of the other.
    #[test]
    fn a_client_leaves_if_it_does_not_know_a_material() {
        let pool = JobPool::new(1, 100).unwrap();
        for in_background in [false, true] {
            // The patch contains material 2, the whole chunk only 1.
            for (count, reads, applies) in [(0, false, false), (1, true, false), (2, true, true)] {
                let materials = Materials::new(vec![true; count]);
                let (mut client, mut server) = knowing(materials, Link::default());
                if in_background {
                    client.unpack_with(&pool);
                }
                server.say(&welcome());
                server.say(&update(6, vec![whole(1)]));
                let entered = wait(&mut client);
                assert_eq!(entered.is_ok(), reads, "{count}: {entered:?}");
                if !reads {
                    assert!(matches!(entered, Err(Disconnected::BadData(_))));
                    continue;
                }
                server.say(&ToClient::Update(Box::new(Update {
                    changed: vec![patch(1)],
                    ..empty(7)
                })));
                let changed = wait(&mut client);
                assert_eq!(changed.is_ok(), applies, "{count}: {changed:?}");
                if !applies {
                    let end = Disconnected::Unexpected("an unknown material");
                    assert_eq!(changed, Err(end));
                    let left = client.grid().chunk(at(1));
                    assert_eq!(left, Some(&Chunk::uniform(STONE)));
                }
            }
        }
    }

    #[test]
    fn a_client_can_learn_about_new_materials_later() {
        let pool = JobPool::new(1, 100).unwrap();
        for in_background in [false, true] {
            let (mut client, mut server) = knowing(Materials::new([true]), Link::default());
            if in_background {
                client.unpack_with(&pool);
            }
            server.say(&welcome());
            server.say(&update(6, vec![whole(1)]));
            assert_eq!(wait(&mut client).unwrap().entered, [at(1)]);
            client.set_materials(Arc::new(Materials::new([true, false])));
            let is_solid = |grid: &Grid| grid.rules().materials.is_solid(MaterialId(2));
            assert!(!is_solid(client.grid()) && !is_solid(client.confirmed().unwrap()));
            assert_eq!(client.confirmed().unwrap().rules().max_refined, 10);

            // Now it can be part of a change and of a new chunk.
            let new = ChunkBytes {
                at: at(2),
                bytes: Codec::new(Rules::all_solid(10)).write_chunk(&Chunk::uniform(MaterialId(2))),
            };
            server.say(&tell(Update {
                changed: vec![patch(1)],
                entered: vec![new],
                ..empty(7)
            }));
            wait(&mut client).unwrap();
            let changed = client.grid().chunk(at(1)).unwrap();
            let changed = changed.cell(LocalPos::from_index(4).unwrap());
            assert_eq!(changed.solid.material(), MaterialId(2));
            assert_eq!(
                client.grid().chunk(at(2)),
                Some(&Chunk::uniform(MaterialId(2)))
            );
        }
        // Before the welcome, nothing is lost either.
        let (mut client, mut server) = knowing(Materials::new([]), Link::default());
        client.set_materials(Arc::new(Materials::new([true])));
        server.say(&welcome());
        server.say(&update(6, vec![whole(1)]));
        assert!(wait(&mut client).is_ok());
    }

    #[test]
    fn a_goodbye_is_final() {
        let (mut client, mut server) = welcomed();
        server.say(&ToClient::Goodbye("maintenance".to_owned()));
        server.0.close();
        let reason = Err(Disconnected::Goodbye("maintenance".to_owned()));
        assert_eq!(client.poll(), reason);
        assert_eq!(client.poll(), reason);
        let command = send(&mut client, &"test:a".parse().unwrap(), vec![]);
        assert_eq!(command, Err(CommandError::Send(SendError::Closed(Closed))));
        client.look(1, 1);
    }

    #[test]
    fn a_server_that_talks_nonsense_is_left() {
        let damaged = || ChunkBytes {
            at: at(1),
            bytes: vec![1, 2, 3],
        };
        let endless = ToClient::Welcome {
            time: WorldTime(5),
            commands: vec![],
            max_refined: 1 << 30,
        };
        let after_welcome = [
            empty(5),
            Update {
                left: vec![at(1)],
                ..empty(6)
            },
            Update {
                changed: vec![patch(1)],
                ..empty(6)
            },
            Update {
                entered: vec![whole(1), damaged()],
                ..empty(6)
            },
            Update {
                entered: vec![whole(1)],
                changed: vec![damaged()],
                ..empty(6)
            },
            Update {
                you: You {
                    abilities: None,
                    ..you(0)
                },
                ..empty(6)
            },
            Update {
                you: You {
                    body: Body::new(DVec3::NAN),
                    ..you(0)
                },
                ..empty(6)
            },
        ];
        let mut cases = vec![(false, tell(empty(6))), (false, endless), (true, welcome())];
        cases.extend(after_welcome.map(|update| (true, tell(update))));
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

        // Steps never become unconfirmed again, and only the client makes new ones.
        for next in [4, 6] {
            let (mut client, mut server) = welcomed();
            for (time, step) in [(6, 5), (7, next)] {
                let you = you(step);
                server.say(&tell(Update { you, ..empty(time) }));
            }
            assert!(client.poll().unwrap().is_some());
            assert!(matches!(client.poll(), Err(Disconnected::Unexpected(_))));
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
