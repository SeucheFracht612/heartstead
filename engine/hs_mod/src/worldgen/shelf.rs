//! Keeps for a while what was made, because others will need it soon.

use std::{
    collections::BTreeMap,
    fmt,
    hash::Hash,
    sync::{Arc, Condvar, Mutex, MutexGuard},
};

use hs_core::hash::FixedHashMap;

/// Something that somebody is making right now.
#[derive(Clone, Default)]
pub struct Pending(Arc<(Mutex<bool>, Condvar)>);

impl Pending {
    /// Whether they are done, or have given up.
    pub fn is_over(&self) -> bool {
        *self.0.0.lock().expect(NEVER_POISONED)
    }

    /// Waits until they are done, or have given up.
    pub fn wait(&self) {
        let (is_over, changed) = &*self.0;
        let is_over = is_over.lock().expect(NEVER_POISONED);
        let result = changed.wait_while(is_over, |is_over| !*is_over);
        drop(result.expect(NEVER_POISONED));
    }

    fn end(&self) {
        *self.0.0.lock().expect(NEVER_POISONED) = true;
        self.0.1.notify_all();
    }
}

impl fmt::Debug for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pending(is over: {})", self.is_over())
    }
}

const NEVER_POISONED: &str = "nothing can panic while this is locked";

/// Everything that was used lately, up to a number of bytes.
pub struct Shelf<K, V> {
    state: Mutex<State<K, V>>,
    max_bytes: usize,
}

struct State<K, V> {
    items: FixedHashMap<K, Item<V>>,
    /// Only what is made. The first one was not used for the longest time.
    order: BTreeMap<u64, K>,
    /// How often anything was used.
    uses: u64,
    bytes: usize,
}

enum Item<V> {
    Making(Pending),
    Made { value: V, bytes: usize, used: u64 },
}

/// What somebody gets who wants something.
pub enum Taken<'s, K: Copy + Eq + Hash, V> {
    Made(V),
    /// Somebody else is making it.
    Pending(Pending),
    /// Whoever asked has to make it.
    Yours(Ticket<'s, K, V>),
}

/// The task to make something. Dropping it gives up, and whoever wants it next has to make it.
pub struct Ticket<'s, K: Copy + Eq + Hash, V> {
    shelf: &'s Shelf<K, V>,
    key: K,
    pending: Pending,
}

impl<K: Copy + Eq + Hash, V: Clone> Shelf<K, V> {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            state: Mutex::new(State {
                items: FixedHashMap::default(),
                order: BTreeMap::new(),
                uses: 0,
                bytes: 0,
            }),
            max_bytes,
        }
    }

    /// Only what is already there.
    pub fn get(&self, key: K) -> Option<V> {
        self.lock().get(key)
    }

    pub fn take(&self, key: K) -> Taken<'_, K, V> {
        let state = &mut *self.lock();
        if let Some(value) = state.get(key) {
            return Taken::Made(value);
        }
        match state.items.get(&key) {
            Some(Item::Making(pending)) => Taken::Pending(pending.clone()),
            _ => {
                let pending = Pending::default();
                state.items.insert(key, Item::Making(pending.clone()));
                Taken::Yours(Ticket {
                    shelf: self,
                    key,
                    pending,
                })
            }
        }
    }
}

impl<K: Copy + Eq + Hash, V: Clone> State<K, V> {
    fn get(&mut self, key: K) -> Option<V> {
        let Some(Item::Made { value, used, .. }) = self.items.get_mut(&key) else {
            return None;
        };
        self.uses += 1;
        self.order.remove(used);
        self.order.insert(self.uses, key);
        *used = self.uses;
        Some(value.clone())
    }
}

impl<K, V> Shelf<K, V> {
    fn lock(&self) -> MutexGuard<'_, State<K, V>> {
        self.state.lock().expect(NEVER_POISONED)
    }
}

impl<K: Copy + Eq + Hash, V: Clone> Ticket<'_, K, V> {
    /// Hands it over. It takes up this many bytes.
    pub fn put(self, value: V, bytes: usize) {
        let state = &mut *self.shelf.lock();
        state.uses += 1;
        let used = state.uses;
        (state.items).insert(self.key, Item::Made { value, bytes, used });
        state.order.insert(used, self.key);
        state.bytes += bytes;
        while state.bytes > self.shelf.max_bytes {
            let (_, oldest) = state.order.pop_first().expect("something needs the bytes");
            let Some(Item::Made { bytes, .. }) = state.items.remove(&oldest) else {
                unreachable!("only what is made is in this order");
            };
            state.bytes -= bytes;
        }
    }
}

impl<K: Copy + Eq + Hash, V> Drop for Ticket<'_, K, V> {
    fn drop(&mut self) {
        let mut state = self.shelf.lock();
        if let Some(Item::Making(_)) = state.items.get(&self.key) {
            state.items.remove(&self.key);
        }
        drop(state);
        self.pending.end();
    }
}

#[cfg(test)]
mod tests {
    use hs_core::rng::{Rng, Seed};

    use super::*;

    #[test]
    fn only_what_was_used_lately_is_kept() {
        const MAX: usize = 100;
        for seed in 0..50 {
            let mut rng = Rng::new(Seed(seed));
            let shelf = Shelf::new(MAX);
            // Everything that should be there, in the order in which it was used.
            let mut model: Vec<(u32, u32, usize)> = vec![];
            for round in 0..500 {
                let key = rng.below(30);
                let place = model.iter().position(|(other, ..)| *other == key);
                match (shelf.take(key), place) {
                    (Taken::Made(value), Some(place)) => {
                        let item = model.remove(place);
                        assert_eq!(value, item.1);
                        model.push(item);
                    }
                    (Taken::Yours(ticket), None) => {
                        if rng.below(4) == 0 {
                            continue;
                        }
                        let bytes = rng.below(60) as usize;
                        ticket.put(round, bytes);
                        model.push((key, round, bytes));
                        while model.iter().map(|(.., bytes)| bytes).sum::<usize>() > MAX {
                            model.remove(0);
                        }
                    }
                    _ => panic!("{key} should be there: {}", place.is_some()),
                }
                let state = shelf.lock();
                assert_eq!(state.items.len(), model.len());
                assert_eq!(state.order.len(), model.len());
            }
        }
    }

    #[test]
    fn whoever_comes_later_waits_for_the_first_one() {
        let shelf = Shelf::new(100);
        let Taken::Yours(ticket) = shelf.take(1) else {
            panic!("nobody has made it");
        };
        let Taken::Pending(pending) = shelf.take(1) else {
            panic!("somebody is making it");
        };
        assert!(!pending.is_over());
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| {
                pending.wait();
                shelf.get(1)
            });
            ticket.put(7, 1);
            assert_eq!(waits.join().unwrap(), Some(7));
        });
        assert!(pending.is_over());

        // Even if somebody panics, nobody waits forever.
        let Taken::Yours(ticket) = shelf.take(2) else {
            panic!("nobody has made it");
        };
        let Taken::Pending(pending) = shelf.take(2) else {
            panic!("somebody is making it");
        };
        drop(ticket);
        pending.wait();
        assert_eq!(shelf.get(2), None);
        assert!(matches!(shelf.take(2), Taken::Yours(_)));
    }
}
