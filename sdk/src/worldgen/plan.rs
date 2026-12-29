//! Data about large parts of the world.

use std::sync::{Arc, Mutex};

use serde::de::DeserializeOwned;

use super::host;

/// How many cells of a plan stay in memory, and how many bytes they had in total. The engine has
/// more of them, but it takes a while to read them again.
const MAX_KNOWN: usize = 16;
const MAX_KNOWN_BYTES: usize = 1 << 20;

/// One cell of a plan. It reaches from the bottom to the top of the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// Its number. The next one towards the east has one more.
    pub x: i64,
    pub z: i64,
    pub(super) size: i64,
}

impl Cell {
    /// The first column in it, as `[x, z]`.
    pub fn low(&self) -> [i64; 2] {
        [self.x * self.size, self.z * self.size]
    }

    /// Along each side, in metres.
    pub fn size(&self) -> i64 {
        self.size
    }
}

/// Reads a plan. See [`Start::plan`](super::Start::plan).
#[derive(Debug)]
pub struct Plan<T> {
    pub(super) index: u32,
    pub(super) size: i64,
    /// This only makes it faster. The engine always gives the same.
    pub(super) known: Arc<Mutex<Known<T>>>,
}

/// The one that was used last comes first.
#[derive(Debug)]
pub(super) struct Known<T>(Vec<Item<T>>);

#[derive(Debug)]
struct Item<T> {
    cell: [i64; 2],
    plan: Arc<T>,
    bytes: usize,
}

impl<T> Default for Known<T> {
    fn default() -> Self {
        Self(vec![])
    }
}

impl<T> Clone for Plan<T> {
    fn clone(&self) -> Self {
        Self {
            index: self.index,
            size: self.size,
            known: self.known.clone(),
        }
    }
}

impl<T> Known<T> {
    fn get(&mut self, cell: [i64; 2]) -> Option<Arc<T>> {
        let place = self.0.iter().position(|item| item.cell == cell)?;
        self.0[..=place].rotate_right(1);
        Some(self.0[0].plan.clone())
    }

    fn add(&mut self, item: Item<T>) {
        self.0.insert(0, item);
        let mut bytes = 0;
        let fitting = self.0.iter().take(MAX_KNOWN).take_while(|item| {
            bytes += item.bytes;
            bytes <= MAX_KNOWN_BYTES
        });
        let count = fitting.count();
        self.0.truncate(count);
    }
}

impl<T: DeserializeOwned> Plan<T> {
    /// What the cell with this column contains.
    pub fn at(&self, x: i64, z: i64) -> Arc<T> {
        self.cell([x.div_euclid(self.size), z.div_euclid(self.size)])
    }

    /// All cells that touch the columns from `low` to `high`, which are `[x, z]`. At most 256.
    ///
    /// Use it for what can reach from one cell into the next one, such as a river.
    pub fn within(&self, low: [i64; 2], high: [i64; 2]) -> Vec<(Cell, Arc<T>)> {
        let [low, high] = [low, high].map(|at| at.map(|n| n.div_euclid(self.size)));
        // Otherwise, the call could start again for each of them.
        host::need_plans(self.index, low, high);
        let cells = (low[1]..=high[1]).flat_map(|z| (low[0]..=high[0]).map(move |x| [x, z]));
        let plan = |[x, z]: [i64; 2]| {
            let size = self.size;
            (Cell { x, z, size }, self.cell([x, z]))
        };
        cells.map(plan).collect()
    }

    fn cell(&self, cell: [i64; 2]) -> Arc<T> {
        const FREE: &str = "nothing can panic while this is locked";
        if let Some(plan) = self.known.lock().expect(FREE).get(cell) {
            return plan;
        }
        let bytes = host::plan(self.index, cell);
        let plan = postcard::from_bytes(&bytes);
        let plan = Arc::new(plan.expect("the engine only gives back what the plan has returned"));
        let item = Item {
            cell,
            plan: Arc::clone(&plan),
            bytes: bytes.len(),
        };
        self.known.lock().expect(FREE).add(item);
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::Seed;

    #[test]
    fn only_the_cells_that_were_used_last_stay_in_memory() {
        let mut rng = Seed(1).at(0, 0, 0);
        for most in [10, 1 << 17, MAX_KNOWN_BYTES + 10] {
            let sizes: Vec<_> = (0..30).map(|_| rng.below(most as u32) as usize).collect();
            let mut known = Known::default();
            // All that were ever used, the last one at the end.
            let mut used: Vec<usize> = vec![];
            for _ in 0..500 {
                let number = rng.below(30) as usize;
                let place = used.iter().rev().position(|other| *other == number);
                // It is there if it fits together with all that were used after it.
                let is_known = place.is_some_and(|place| {
                    let bytes = used.iter().rev().take(place + 1).map(|other| sizes[*other]);
                    place < MAX_KNOWN && bytes.sum::<usize>() <= MAX_KNOWN_BYTES
                });
                let cell = [number as i64, 7];
                let found = known.get(cell);
                assert_eq!(found.map(|plan| *plan), is_known.then_some(number));
                if !is_known {
                    known.add(Item {
                        cell,
                        plan: Arc::new(number),
                        bytes: sizes[number],
                    });
                }
                used.retain(|other| *other != number);
                used.push(number);
            }
        }
    }
}
