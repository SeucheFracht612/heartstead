//! The messages between client and server.

use hs_core::{
    id::{Name, PlayerId},
    pos::{ChunkPos, InSpace, SpaceId},
    time::WorldTime,
};
use hs_sim::movement::{Abilities, Body, Input, Target};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Changes whenever the messages do. Both sides must have the same.
pub const VERSION: u32 = 2;

/// The most bytes a command can contain.
pub const MAX_COMMAND: usize = 64 * 1024;

/// The most steps that a client can be ahead of the server. All of them fit into one quick
/// message.
pub const MAX_AHEAD: usize = 120;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToServer {
    /// Has to be the first message.
    ///
    /// This must never change, and has to stay in first place. Otherwise a server could not tell
    /// a client with another version what is wrong.
    Hello { version: u32, player: PlayerId },
    /// How far around the player the client wants to see, in chunks.
    Look { radius: u8, height: u8 },
    /// How the player moves. The only message that is a quick one. It repeats all steps that the
    /// server has not confirmed yet, so nothing is missing when some of these messages get lost.
    Steps {
        /// The number of the first step in this message. Each step has the number after the one
        /// before.
        first: u64,
        /// The number of the last command before these steps, or 0.
        command: u64,
        steps: Vec<Step>,
    },
    Command {
        /// The first one is 1, and each of the others has the number after the one before.
        number: u64,
        /// The last step that the player made before this command. The command runs after that
        /// step and before the next one.
        after: u64,
        /// A place in the list from [`ToClient::Welcome`].
        kind: u16,
        /// Has to be within the player's reach.
        target: Option<Target>,
        /// Only the handler of the command knows what this means.
        #[serde(with = "serde_bytes")]
        content: Vec<u8>,
    },
}

/// What a player did in one sixtieth of a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub input: Input,
    /// How many commands the client has sent since the step before, or since
    /// [`ToServer::Steps::command`]. The server waits for them.
    pub commands: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToClient {
    /// The answer to [`ToServer::Hello`].
    Welcome {
        time: WorldTime,
        /// All commands that the server knows.
        commands: Vec<Name>,
        /// How many refined voxels a chunk can have in this world.
        max_refined: u32,
    },
    Update(Box<Update>),
    /// The server ends the connection, for this reason. For clients with another version, this
    /// must never change, and has to stay in third place.
    Goodbye(String),
}

/// Everything that is new for a client. Applying it in this order brings all chunks that the
/// client has to the state at the end of one tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub time: WorldTime,
    pub you: You,
    /// Chunks that the client has to forget.
    pub left: Vec<InSpace<ChunkPos>>,
    /// Patches for chunks that the client has.
    pub changed: Vec<ChunkBytes>,
    /// Whole chunks. They replace the ones that the client may have.
    pub entered: Vec<ChunkBytes>,
    pub answers: Vec<Answer>,
    /// More commands that the server knows from now on. Their numbers follow those from before.
    pub commands: Vec<Name>,
}

/// The client's own player at the end of a tick.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct You {
    /// The last step that is part of this. After a while without any, the server goes on without
    /// the client. That does not count, but some steps may be left out for it if they come late.
    pub step: u64,
    pub space: SpaceId,
    pub body: Body,
    /// Only if they are new.
    pub abilities: Option<Abilities>,
}

/// A chunk or a patch, as written by `hs_world`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkBytes {
    pub at: InSpace<ChunkPos>,
    #[serde(with = "serde_bytes")]
    pub bytes: Vec<u8>,
}

/// What became of a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The number that the client gave to the command.
    pub number: u64,
    pub result: Result<(), Refusal>,
}

/// Why a command was refused. It has changed nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Refusal {
    #[error("the server does not know this command")]
    Unknown,
    #[error("you are not allowed to do this")]
    Forbidden,
    #[error("this is too far away")]
    OutOfReach,
    /// In the words of the handler.
    #[error("{0}")]
    Failed(String),
}

/// Something that can be sent.
pub trait Message: Serialize + DeserializeOwned {
    /// The most bytes it can have.
    const MAX_BYTES: usize;
}

impl Message for ToServer {
    const MAX_BYTES: usize = MAX_COMMAND + 64;
}

impl Message for ToClient {
    /// An update can have 8 MiB plus one chunk, and the largest chunk has about 33 MiB.
    const MAX_BYTES: usize = 64 << 20;
}

/// The bytes are not a valid message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BadMessage {
    #[error("the message is too large")]
    TooLarge,
    #[error("the message is damaged")]
    Damaged,
}

pub fn write<T: Message>(message: &T) -> Vec<u8> {
    postcard::to_stdvec(message).expect("every message can be written")
}

pub fn read<T: Message>(bytes: &[u8]) -> Result<T, BadMessage> {
    if bytes.len() > T::MAX_BYTES {
        return Err(BadMessage::TooLarge);
    }
    match postcard::take_from_bytes(bytes) {
        Ok((message, [])) => Ok(message),
        _ => Err(BadMessage::Damaged),
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;
    use hs_core::pos::{MicroPos, VoxelPos};
    use proptest::prelude::*;

    use super::*;
    use crate::connection::MAX_QUICK;

    fn at(x: i64) -> InSpace<ChunkPos> {
        InSpace {
            space: SpaceId(1),
            pos: ChunkPos::new(x, -2, 3).unwrap(),
        }
    }

    fn to_server() -> Vec<ToServer> {
        let command = |content| ToServer::Command {
            number: 900,
            after: 12,
            kind: 3,
            target: Some(Target {
                at: InSpace {
                    space: SpaceId(1),
                    pos: VoxelPos::new(-5, 6, 7).unwrap(),
                },
                micro: MicroPos::new(1, 2, 3),
            }),
            content,
        };
        vec![
            ToServer::Hello {
                version: VERSION,
                player: PlayerId(u128::MAX - 1),
            },
            ToServer::Look {
                radius: 12,
                height: 8,
            },
            steps(MAX_AHEAD),
            command(vec![]),
            command(vec![7; MAX_COMMAND]),
        ]
    }

    fn steps(count: usize) -> ToServer {
        let input = Input {
            toward: [-128, 127],
            jump: true,
            crouch: true,
            sprint: true,
            drop: true,
        };
        ToServer::Steps {
            first: u64::MAX,
            command: u64::MAX,
            steps: vec![
                Step {
                    input,
                    commands: 64
                };
                count
            ],
        }
    }

    fn you() -> You {
        let body = Body::new(DVec3::new(1.0, -1.0 / 3.0, 1e8));
        You {
            step: 123_456,
            space: SpaceId(1),
            body,
            abilities: None,
        }
    }

    fn empty() -> Update {
        Update {
            time: WorldTime(1 << 40),
            you: you(),
            left: vec![],
            changed: vec![],
            entered: vec![],
            answers: vec![],
            commands: vec![],
        }
    }

    fn to_client() -> Vec<ToClient> {
        let answer = |number, result| Answer { number, result };
        let update = Update {
            time: WorldTime(12),
            you: you(),
            left: vec![at(0), at(1)],
            changed: vec![ChunkBytes {
                at: at(2),
                bytes: vec![1, 2, 3],
            }],
            entered: vec![ChunkBytes {
                at: at(3),
                bytes: vec![0; 1000],
            }],
            answers: vec![
                answer(1, Ok(())),
                answer(2, Err(Refusal::Unknown)),
                answer(3, Err(Refusal::Failed("too far away".to_owned()))),
            ],
            commands: vec!["sandbox:dig".parse().unwrap()],
        };
        vec![
            ToClient::Welcome {
                time: WorldTime(5),
                commands: vec!["sandbox:place".parse().unwrap()],
                max_refined: 4096,
            },
            ToClient::Update(Box::new(update)),
            ToClient::Update(Box::new(empty())),
            ToClient::Goodbye("wrong version".to_owned()),
        ]
    }

    #[test]
    fn messages_survive_a_round_trip() {
        for message in to_server() {
            assert_eq!(read(&write(&message)), Ok(message));
        }
        for message in to_client() {
            assert_eq!(read(&write(&message)), Ok(message));
        }
    }

    #[test]
    fn an_empty_update_is_small() {
        let bytes = write(&ToClient::Update(Box::new(empty())));
        assert!(bytes.len() < 80, "{} bytes", bytes.len());
    }

    #[test]
    fn as_many_steps_as_there_can_be_fit_into_a_quick_message() {
        let bytes = write(&steps(MAX_AHEAD));
        assert!(bytes.len() <= MAX_QUICK, "{} bytes", bytes.len());
    }

    #[test]
    fn a_message_beyond_its_limit_is_refused() {
        let content = vec![0; MAX_COMMAND + 100];
        let bytes = write(&ToServer::Command {
            number: 0,
            after: 0,
            kind: 0,
            target: None,
            content,
        });
        assert_eq!(read::<ToServer>(&bytes), Err(BadMessage::TooLarge));
    }

    #[test]
    fn leftover_bytes_are_refused() {
        let mut bytes = write(&to_server()[0]);
        bytes.push(0);
        assert_eq!(read::<ToServer>(&bytes), Err(BadMessage::Damaged));
    }

    #[test]
    fn a_position_outside_the_world_is_refused() {
        /// The same shape as [`ToServer`], but with any numbers.
        #[derive(Serialize)]
        enum Fake {
            _Hello,
            _Look,
            _Steps,
            Command((u64, u64, u16, Option<Place>, Vec<u8>)),
        }
        /// The same shape as [`Target`].
        type Place = (SpaceId, (i64, i64, i64), Option<u16>);
        let command = |x, micro| {
            let place = (SpaceId::DEFAULT, (x, 0, 0), micro);
            let fake = Fake::Command((1, 1, 1, Some(place), vec![]));
            read::<ToServer>(&postcard::to_stdvec(&fake).unwrap())
        };
        let last = VoxelPos::MAX.x();
        assert!(matches!(
            command(last, Some(4095)),
            Ok(ToServer::Command { .. })
        ));
        assert_eq!(command(last + 1, None), Err(BadMessage::Damaged));
        assert_eq!(command(5, Some(4096)), Err(BadMessage::Damaged));
    }

    proptest! {
        #[test]
        fn altered_messages_never_do_harm(
            which in 0usize..5,
            changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..4),
            cut in any::<prop::sample::Index>(),
        ) {
            for mut bytes in [write(&to_server()[which]), write(&to_client()[which % 4])] {
                for (index, value) in &changes {
                    let index = index.index(bytes.len().min(60));
                    bytes[index] = *value;
                }
                let _ = read::<ToServer>(&bytes);
                let _ = read::<ToClient>(&bytes);
                bytes.truncate(cut.index(bytes.len()));
                let _ = read::<ToServer>(&bytes);
                let _ = read::<ToClient>(&bytes);
            }
        }

        #[test]
        fn random_bytes_never_do_harm(bytes in prop::collection::vec(any::<u8>(), 0..100)) {
            let _ = read::<ToServer>(&bytes);
            let _ = read::<ToClient>(&bytes);
        }
    }
}
