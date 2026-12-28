//! The messages between client and server.

use hs_core::{
    id::{Name, PlayerId},
    pos::{ChunkPos, InSpace},
    time::WorldTime,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Changes whenever the messages do. Both sides must have the same.
pub const VERSION: u32 = 1;

/// The most bytes a command can contain.
pub const MAX_COMMAND: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToServer {
    /// Has to be the first message.
    ///
    /// This must never change, and has to stay in first place. Otherwise a server could not tell
    /// a client with another version what is wrong.
    Hello { version: u32, player: PlayerId },
    /// Which part of the world the client wants to see.
    Look(View),
    Command {
        /// Chosen by the client. Each has to be higher than the one before.
        number: u64,
        /// A place in the list from [`ToClient::Welcome`].
        kind: u16,
        /// Only the handler of the command knows what this means.
        #[serde(with = "serde_bytes")]
        content: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToClient {
    /// The answer to [`ToServer::Hello`].
    Welcome {
        time: WorldTime,
        /// All commands that the server knows.
        commands: Vec<Name>,
        /// How many refined voxels a chunk can have in this world.
        max_refined: u32,
    },
    Update(Update),
    /// The server ends the connection, for this reason. For clients with another version, this
    /// must never change, and has to stay in third place.
    Goodbye(String),
}

/// Everything that is new for a client. Applying it in this order brings all chunks that the
/// client has to the state at the end of one tick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Update {
    pub time: WorldTime,
    /// Chunks that the client has to forget.
    pub left: Vec<InSpace<ChunkPos>>,
    /// Patches for chunks that the client has.
    pub changed: Vec<ChunkBytes>,
    /// Whole chunks. They replace the ones that the client may have.
    pub entered: Vec<ChunkBytes>,
    pub answers: Vec<Answer>,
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
    /// In the words of the handler.
    #[error("{0}")]
    Failed(String),
}

/// The part of the world around a chunk that a client wants to see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    pub center: InSpace<ChunkPos>,
    /// In chunks, to the north, south, east, and west.
    pub radius: u8,
    /// In chunks, up and down.
    pub height: u8,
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
    use hs_core::pos::{SpaceId, VoxelPos};
    use proptest::prelude::*;

    use super::*;

    fn at(x: i64) -> InSpace<ChunkPos> {
        InSpace {
            space: SpaceId(1),
            pos: ChunkPos::new(x, -2, 3).unwrap(),
        }
    }

    fn to_server() -> Vec<ToServer> {
        let view = View {
            center: at(-7),
            radius: 12,
            height: 8,
        };
        let command = |content| ToServer::Command {
            number: 900,
            kind: 3,
            content,
        };
        vec![
            ToServer::Hello {
                version: VERSION,
                player: PlayerId(u128::MAX - 1),
            },
            ToServer::Look(view),
            command(vec![]),
            command(vec![7; MAX_COMMAND]),
        ]
    }

    fn to_client() -> Vec<ToClient> {
        let answer = |number, result| Answer { number, result };
        let update = Update {
            time: WorldTime(12),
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
        };
        vec![
            ToClient::Welcome {
                time: WorldTime(5),
                commands: vec!["sandbox:place".parse().unwrap()],
                max_refined: 4096,
            },
            ToClient::Update(update),
            ToClient::Update(Update::default()),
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
        let bytes = write(&ToClient::Update(Update::default()));
        assert!(bytes.len() < 10, "{} bytes", bytes.len());
    }

    #[test]
    fn a_message_beyond_its_limit_is_refused() {
        let content = vec![0; MAX_COMMAND + 100];
        let bytes = write(&ToServer::Command {
            number: 0,
            kind: 0,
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
        /// The same shape as [`ToServer`], with a kind of position that reaches further.
        #[derive(Serialize)]
        enum Fake {
            _Hello,
            Look((InSpace<VoxelPos>, u8, u8)),
        }
        let look = |x| {
            let pos = VoxelPos::new(x, 0, 0).unwrap();
            let space = SpaceId::DEFAULT;
            let fake = Fake::Look((InSpace { space, pos }, 1, 1));
            read::<ToServer>(&postcard::to_stdvec(&fake).unwrap())
        };
        assert!(matches!(look(5), Ok(ToServer::Look(_))));
        assert_eq!(look(VoxelPos::MAX.x()), Err(BadMessage::Damaged));
    }

    proptest! {
        #[test]
        fn altered_messages_never_do_harm(
            which in 0usize..4,
            changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..4),
            cut in any::<prop::sample::Index>(),
        ) {
            for mut bytes in [write(&to_server()[which]), write(&to_client()[which])] {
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
