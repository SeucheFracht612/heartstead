//! Unpacks new chunks in the background, without changing the order of updates.

use std::{cell::RefCell, collections::VecDeque, mem, ops::Range, sync::Arc};

use hs_core::{
    jobs::{Finished, JobId, JobPool, Lane, Outcome, Priority},
    pos::{ChunkPos, InSpace},
};
use hs_net::message::{ChunkBytes, Update};
use hs_world::{
    chunk::Chunk,
    encode::{BadData, Codec},
};

/// Small chunks share a job until it has this many bytes.
const JOB_BYTES: usize = 4 << 10;
/// More jobs than this are never on their way.
const JOBS: usize = 1_024;

type Unpacked = Result<Vec<Chunk>, BadData>;
type Entering = (InSpace<ChunkPos>, Chunk);

thread_local! {
    static CODEC: RefCell<Option<Codec>> = const { RefCell::new(None) };
}

pub struct Unpacker {
    lane: Lane<Unpacked>,
}

/// An update that waits for its turn.
pub struct Incoming {
    /// Without the chunks that enter.
    update: Update,
    entered: Arc<Vec<ChunkBytes>>,
    /// Together, they cover all of `entered`.
    parts: Vec<Part>,
}

struct Part {
    range: Range<usize>,
    state: State,
}

enum State {
    Running(JobId),
    Done(Unpacked),
    /// Nobody has done it in the background, so it happens when it is needed.
    Later,
}

impl Unpacker {
    pub fn new(pool: &JobPool) -> Self {
        Self {
            lane: pool.lane(JOBS),
        }
    }

    /// Takes in what the threads have finished.
    pub fn collect(&self, waiting: &mut VecDeque<Incoming>) {
        while let Some(Finished { job, outcome }) = self.lane.try_next() {
            let parts = waiting.iter_mut().flat_map(|incoming| &mut incoming.parts);
            for part in parts {
                if matches!(part.state, State::Running(running) if running == job) {
                    part.state = match outcome {
                        Outcome::Done(chunks) => State::Done(chunks),
                        Outcome::Cancelled | Outcome::Panicked(_) => State::Later,
                    };
                    break;
                }
            }
        }
    }

    fn submit(
        &self,
        entered: &Arc<Vec<ChunkBytes>>,
        range: Range<usize>,
        max_refined: usize,
    ) -> State {
        let entered = entered.clone();
        let job = self.lane.submit(Priority::Urgent, move |_| {
            CODEC.with_borrow_mut(|codec| {
                let codec = match codec {
                    Some(codec) if codec.max_refined() == max_refined => codec,
                    _ => codec.insert(Codec::new(max_refined)),
                };
                unpack(&entered[range], codec)
            })
        });
        job.map_or(State::Later, |job| State::Running(job.id()))
    }
}

impl Incoming {
    /// Starts to unpack the chunks if there is someone to do it.
    pub fn new(mut update: Update, unpacker: Option<&mut Unpacker>, max_refined: usize) -> Self {
        let entered = Arc::new(mem::take(&mut update.entered));
        let mut parts = vec![];
        let mut start = 0;
        let mut bytes = 0;
        for (index, chunk) in entered.iter().enumerate() {
            bytes += chunk.bytes.len();
            if bytes >= JOB_BYTES || index + 1 == entered.len() {
                let range = start..index + 1;
                let state = match &unpacker {
                    Some(unpacker) => unpacker.submit(&entered, range.clone(), max_refined),
                    None => State::Later,
                };
                parts.push(Part { range, state });
                (start, bytes) = (index + 1, 0);
            }
        }
        Self {
            update,
            entered,
            parts,
        }
    }

    pub fn is_ready(&self) -> bool {
        (self.parts.iter()).all(|part| !matches!(part.state, State::Running(_)))
    }

    /// The update without the chunks that enter, and those chunks.
    pub fn unpack(self, codec: &mut Codec) -> Result<(Update, Vec<Entering>), BadData> {
        let mut chunks = Vec::with_capacity(self.entered.len());
        for part in self.parts {
            chunks.extend(match part.state {
                State::Done(chunks) => chunks?,
                State::Running(_) | State::Later => unpack(&self.entered[part.range], codec)?,
            });
        }
        let places = self.entered.iter().map(|chunk| chunk.at);
        Ok((self.update, places.zip(chunks).collect()))
    }
}

fn unpack(chunks: &[ChunkBytes], codec: &mut Codec) -> Unpacked {
    (chunks.iter())
        .map(|chunk| codec.read_chunk(&chunk.bytes))
        .collect()
}
