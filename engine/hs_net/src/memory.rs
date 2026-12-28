//! A connection inside one program, which can behave as badly as a real network.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use hs_core::rng::{Rng, Seed};

use crate::{
    clock::Clock,
    connection::{Closed, Connection, Kind, MAX_QUICK, SendError},
};

/// What the connection is like. The same in both directions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Link {
    /// How long a message takes at least.
    pub delay: Duration,
    /// How much longer it can take, by chance.
    pub jitter: Duration,
    /// How many packets get lost, from 0 to 0.9.
    pub loss: f32,
    /// How many bytes can be on their way.
    pub capacity: usize,
    /// Decides about everything that happens by chance.
    pub seed: Seed,
}

impl Default for Link {
    /// As fast as possible, for playing alone.
    fn default() -> Self {
        Self {
            delay: Duration::ZERO,
            jitter: Duration::ZERO,
            loss: 0.0,
            capacity: 1 << 20,
            seed: Seed(0),
        }
    }
}

/// One end of a connection made by [`pair`].
#[derive(Debug)]
pub struct MemoryConnection {
    clock: Clock,
    outgoing: Arc<Mutex<Pipe>>,
    incoming: Arc<Mutex<Pipe>>,
}

/// Creates both ends of a connection.
///
/// # Panics
/// If the loss is not between 0 and 0.9. Beyond that, hardly anything would ever arrive.
pub fn pair(clock: &Clock, link: Link) -> (MemoryConnection, MemoryConnection) {
    assert!((0.0..=0.9).contains(&link.loss), "unusable loss");
    let pipe = |purpose| {
        Arc::new(Mutex::new(Pipe {
            link,
            rng: Rng::new(link.seed.derive(purpose)),
            reliable: VecDeque::new(),
            quick: BTreeMap::new(),
            sent: 0,
            bytes: 0,
            closed: false,
        }))
    };
    let (there, back) = (pipe("there"), pipe("back"));
    let end = |outgoing: &Arc<_>, incoming: &Arc<_>| MemoryConnection {
        clock: clock.clone(),
        outgoing: Arc::clone(outgoing),
        incoming: Arc::clone(incoming),
    };
    (end(&there, &back), end(&back, &there))
}

/// One direction of a connection.
#[derive(Debug)]
struct Pipe {
    link: Link,
    rng: Rng,
    /// With the time at which each message arrives.
    reliable: VecDeque<(Duration, Vec<u8>)>,
    /// By the time at which they arrive. The number keeps those with the same time apart.
    quick: BTreeMap<(Duration, u64), Vec<u8>>,
    /// Counts quick messages.
    sent: u64,
    /// The size of everything that is on its way.
    bytes: usize,
    closed: bool,
}

impl Pipe {
    fn has_room(&self) -> bool {
        self.bytes < self.link.capacity
    }

    fn send(&mut self, now: Duration, kind: Kind, message: Vec<u8>) -> Result<(), SendError> {
        if self.closed {
            return Err(Closed.into());
        }
        let link = self.link;
        let on_time = now + link.delay + link.jitter.mul_f32(self.rng.unit_f32());
        match kind {
            Kind::Quick => {
                if message.len() > MAX_QUICK {
                    return Err(SendError::TooLarge);
                }
                if self.is_lost() || !self.has_room() {
                    return Ok(());
                }
                self.sent += 1;
                self.bytes += size(&message);
                self.quick.insert((on_time, self.sent), message);
            }
            Kind::Reliable => {
                if !self.has_room() {
                    return Err(SendError::Full);
                }
                // What gets lost is sent again after a round trip, until everything is there.
                let round_trip = (link.delay + link.jitter) * 2;
                let packets = message.len().div_ceil(MAX_QUICK).max(1);
                let mut again = 0;
                for _ in 0..packets {
                    let mut lost = 0;
                    while self.is_lost() {
                        lost += 1;
                    }
                    again = lost.max(again);
                }
                // A late message holds up the ones behind it.
                let last = self.reliable.back().map_or(Duration::ZERO, |(at, _)| *at);
                let arrival = (on_time + round_trip * again).max(last);
                self.bytes += size(&message);
                self.reliable.push_back((arrival, message));
            }
        }
        Ok(())
    }

    fn is_lost(&mut self) -> bool {
        self.rng.unit_f32() < self.link.loss
    }

    fn receive(&mut self, now: Duration) -> Result<Option<(Kind, Vec<u8>)>, Closed> {
        let reliable = self.reliable.front().map(|(at, _)| *at);
        let quick = self.quick.keys().next().map(|(at, _)| *at);
        let next = reliable.into_iter().chain(quick).min();
        let Some(next) = next else {
            return if self.closed { Err(Closed) } else { Ok(None) };
        };
        if next > now {
            return Ok(None);
        }
        let (kind, message) = if reliable == Some(next) {
            (Kind::Reliable, self.reliable.pop_front().map(|(_, m)| m))
        } else {
            (Kind::Quick, self.quick.pop_first().map(|(_, m)| m))
        };
        let message = message.expect("it was the next one");
        self.bytes -= size(&message);
        Ok(Some((kind, message)))
    }
}

/// What a message counts for, including what it takes to manage it.
fn size(message: &[u8]) -> usize {
    message.len() + 40
}

fn lock(pipe: &Mutex<Pipe>) -> MutexGuard<'_, Pipe> {
    // Nothing can panic halfway through a change.
    pipe.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Connection for MemoryConnection {
    fn has_room(&self) -> bool {
        lock(&self.outgoing).has_room()
    }

    fn send(&mut self, kind: Kind, message: Vec<u8>) -> Result<(), SendError> {
        lock(&self.outgoing).send(self.clock.now(), kind, message)
    }

    fn receive(&mut self) -> Result<Option<(Kind, Vec<u8>)>, Closed> {
        lock(&self.incoming).receive(self.clock.now())
    }

    fn close(&mut self) {
        lock(&self.outgoing).closed = true;
        // Nobody will read this any more.
        let mut incoming = lock(&self.incoming);
        incoming.closed = true;
        incoming.reliable.clear();
        incoming.quick.clear();
        incoming.bytes = 0;
    }
}

impl Drop for MemoryConnection {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn bad_link() -> Link {
        Link {
            delay: 50 * MS,
            jitter: 30 * MS,
            loss: 0.3,
            seed: Seed(4),
            ..Link::default()
        }
    }

    /// Sends numbered messages 10 ms apart. Returns when each one arrived, in milliseconds.
    fn exchange(link: Link, kind: Kind, count: u32, bytes: usize) -> Vec<(u32, u128)> {
        let clock = Clock::manual();
        let (mut a, mut b) = pair(&clock, link);
        let mut arrived = Vec::new();
        for step in 0..count + 1000 {
            if step < count {
                let mut message = step.to_le_bytes().to_vec();
                message.resize(bytes, 0);
                a.send(kind, message).unwrap();
            }
            while let Some((received, message)) = b.receive().unwrap() {
                assert_eq!((received, message.len()), (kind, bytes));
                let number = u32::from_le_bytes(message[..4].try_into().unwrap());
                arrived.push((number, clock.now().as_millis()));
            }
            clock.advance(10 * MS);
        }
        arrived
    }

    #[test]
    fn works_in_both_directions() {
        let (mut a, mut b) = pair(&Clock::real(), Link::default());
        a.send(Kind::Reliable, vec![1]).unwrap();
        b.send(Kind::Reliable, vec![2]).unwrap();
        b.send(Kind::Quick, vec![3]).unwrap();
        assert_eq!(b.receive(), Ok(Some((Kind::Reliable, vec![1]))));
        assert_eq!(b.receive(), Ok(None));
        assert_eq!(a.receive(), Ok(Some((Kind::Reliable, vec![2]))));
        assert_eq!(a.receive(), Ok(Some((Kind::Quick, vec![3]))));
        assert_eq!(a.receive(), Ok(None));
    }

    #[test]
    fn messages_take_their_time() {
        let clock = Clock::manual();
        let link = Link {
            delay: 50 * MS,
            ..Link::default()
        };
        let (mut a, mut b) = pair(&clock, link);
        a.send(Kind::Reliable, vec![1]).unwrap();
        clock.advance(49 * MS);
        assert_eq!(b.receive(), Ok(None));
        clock.advance(MS);
        assert_eq!(b.receive(), Ok(Some((Kind::Reliable, vec![1]))));
    }

    #[test]
    fn reliable_messages_all_arrive_in_order_but_late() {
        let arrived = exchange(bad_link(), Kind::Reliable, 500, 4000);
        let numbers: Vec<_> = arrived.iter().map(|(number, _)| *number).collect();
        assert_eq!(numbers, (0..500).collect::<Vec<_>>());
        let delay = |(number, at): &(u32, u128)| at - u128::from(*number) * 10;
        let late = arrived.iter().filter(|arrival| delay(arrival) > 90).count();
        assert!(
            late > 200,
            "loss should cost time, but only {late} were late"
        );
    }

    #[test]
    fn quick_messages_get_lost_and_overtake_each_other() {
        let arrived = exchange(bad_link(), Kind::Quick, 1000, 100);
        assert!(
            (650..750).contains(&arrived.len()),
            "{} arrived",
            arrived.len()
        );
        let overtaken = arrived
            .windows(2)
            .filter(|pair| pair[0].0 > pair[1].0)
            .count();
        assert!(overtaken > 50, "only {overtaken} were overtaken");
        let late = arrived
            .iter()
            .map(|(number, at)| at - u128::from(*number) * 10)
            .max();
        assert!(late.unwrap() <= 90, "quick messages are not sent again");
    }

    #[test]
    fn the_same_seed_gives_the_same_result() {
        let run = |seed| {
            let link = Link {
                seed: Seed(seed),
                ..bad_link()
            };
            exchange(link, Kind::Quick, 100, 10)
        };
        assert_eq!(run(1), run(1));
        assert_ne!(run(1), run(2));
    }

    #[test]
    fn a_full_connection_says_so() {
        let link = Link {
            capacity: 200,
            ..Link::default()
        };
        let (mut a, mut b) = pair(&Clock::real(), link);
        a.send(Kind::Reliable, vec![0; 99]).unwrap();
        assert!(a.has_room());
        a.send(Kind::Reliable, vec![0; 500]).unwrap();
        assert!(!a.has_room());
        assert_eq!(a.send(Kind::Reliable, vec![0]), Err(SendError::Full));
        a.send(Kind::Quick, vec![0]).unwrap();
        assert!(b.has_room(), "the other direction is separate");
        b.receive().unwrap();
        assert!(!a.has_room());
        b.receive().unwrap();
        assert!(a.has_room());
        assert_eq!(b.receive(), Ok(None), "the quick one was dropped");
    }

    #[test]
    fn empty_messages_take_up_room_too() {
        let (mut a, _b) = pair(&Clock::real(), Link::default());
        let sent = (0..1_000_000).take_while(|_| a.send(Kind::Reliable, vec![]).is_ok());
        assert!(sent.count() < 100_000);
    }

    #[test]
    fn a_quick_message_has_to_fit_into_a_packet() {
        let (mut a, _b) = pair(&Clock::real(), Link::default());
        assert_eq!(a.send(Kind::Quick, vec![0; MAX_QUICK]), Ok(()));
        assert_eq!(
            a.send(Kind::Quick, vec![0; MAX_QUICK + 1]),
            Err(SendError::TooLarge)
        );
    }

    #[test]
    fn what_was_sent_before_closing_still_arrives() {
        for drop_it in [false, true] {
            let clock = Clock::manual();
            let (mut a, mut b) = pair(&clock, bad_link());
            b.send(Kind::Reliable, vec![9]).unwrap();
            a.send(Kind::Reliable, vec![1]).unwrap();
            if drop_it {
                drop(a);
            } else {
                a.close();
                assert_eq!(
                    a.send(Kind::Reliable, vec![2]),
                    Err(SendError::Closed(Closed))
                );
                assert_eq!(a.receive(), Err(Closed));
            }
            assert_eq!(b.receive(), Ok(None), "it is still on its way");
            assert_eq!(
                b.send(Kind::Reliable, vec![3]),
                Err(SendError::Closed(Closed))
            );
            clock.advance(100_000 * MS);
            assert_eq!(b.receive(), Ok(Some((Kind::Reliable, vec![1]))));
            assert_eq!(b.receive(), Err(Closed));
        }
    }
}
