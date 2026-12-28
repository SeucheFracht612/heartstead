//! Decides where each mesh goes in graphics memory.

use std::collections::{BTreeMap, BTreeSet};

/// A part of one block, counted in quads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub block: u32,
    pub start: u32,
    pub count: u32,
}

/// Several blocks of the same size, and which parts of them are free.
#[derive(Debug, Clone)]
pub(crate) struct Room {
    /// The length of each free part by its block and start.
    free: BTreeMap<(u32, u32), u32>,
    /// The same parts as length, block, and start.
    by_length: BTreeSet<(u32, u32, u32)>,
}

impl Room {
    pub fn new(blocks: usize, size: usize) -> Self {
        let mut room = Self {
            free: BTreeMap::new(),
            by_length: BTreeSet::new(),
        };
        (0..blocks as u32).for_each(|block| room.add_free(block, 0, size as u32));
        room
    }

    /// Uses the smallest free part that is large enough, so that large ones stay whole.
    pub fn take(&mut self, count: u32) -> Option<Place> {
        if count == 0 {
            return Some(Place {
                block: 0,
                start: 0,
                count,
            });
        }
        let (length, block, start) = *self.by_length.range((count, 0, 0)..).next()?;
        self.remove_free(block, start, length);
        if length > count {
            self.add_free(block, start + count, length - count);
        }
        Some(Place {
            block,
            start,
            count,
        })
    }

    /// Joins the place with the free parts next to it.
    pub fn give_back(&mut self, place: Place) {
        let Place {
            block,
            mut start,
            count,
        } = place;
        if count == 0 {
            return;
        }
        let mut end = start + count;
        let before = self.free.range((block, 0)..(block, start)).next_back();
        if let Some((&(_, at), &length)) = before
            && at + length == start
        {
            self.remove_free(block, at, length);
            start = at;
        }
        if let Some(&length) = self.free.get(&(block, end)) {
            self.remove_free(block, end, length);
            end += length;
        }
        self.add_free(block, start, end - start);
    }

    fn add_free(&mut self, block: u32, start: u32, length: u32) {
        self.free.insert((block, start), length);
        self.by_length.insert((length, block, start));
    }

    fn remove_free(&mut self, block: u32, start: u32, length: u32) {
        self.free.remove(&(block, start));
        self.by_length.remove(&(length, block, start));
    }
}

#[cfg(test)]
mod tests {
    use hs_core::rng::{Rng, Seed};

    use super::*;

    const BLOCKS: usize = 3;
    const SIZE: usize = 50;

    /// Which quads are free according to the room.
    fn free(room: &Room) -> [[bool; SIZE]; BLOCKS] {
        let mut free = [[false; SIZE]; BLOCKS];
        for (&(block, start), &length) in &room.free {
            assert!(length > 0);
            for quad in &mut free[block as usize][start as usize..][..length as usize] {
                assert!(!*quad, "two free parts overlap");
                *quad = true;
            }
            let next = (block, start + length);
            assert!(!room.free.contains_key(&next), "two free parts touch");
        }
        let sorted: BTreeSet<_> = (room.free.iter()).map(|(&(b, s), &l)| (l, b, s)).collect();
        assert_eq!(sorted, room.by_length);
        free
    }

    #[test]
    fn nothing_overlaps_and_nothing_gets_lost() {
        let mut rng = Rng::new(Seed(1));
        let mut room = Room::new(BLOCKS, SIZE);
        let mut expected = [[true; SIZE]; BLOCKS];
        let mut taken = vec![];
        let (mut full, mut fits) = (0, 0);
        for _ in 0..20_000 {
            // Sometimes almost empty, and sometimes almost full.
            let filling = rng.below(1000) < 500 + u32::from(full < 100) * 200;
            if filling {
                let count = rng.below(14);
                let longest = (expected.iter())
                    .flat_map(|block| block.split(|free| !free))
                    .map(<[bool]>::len)
                    .max();
                let Some(place) = room.take(count) else {
                    assert!(longest.unwrap() < count as usize, "there was room");
                    full += 1;
                    continue;
                };
                fits += 1;
                assert_eq!(place.count, count);
                let part = &mut expected[place.block as usize];
                for quad in &mut part[place.start as usize..][..count as usize] {
                    assert!(*quad, "this is already taken");
                    *quad = false;
                }
                taken.push(place);
            } else if !taken.is_empty() {
                let place = taken.swap_remove(rng.below(taken.len() as u32) as usize);
                let part = &mut expected[place.block as usize];
                part[place.start as usize..][..place.count as usize].fill(true);
                room.give_back(place);
            }
            assert_eq!(free(&room), expected);
        }
        assert!(full > 100 && fits > 5000, "{full} {fits}");
        taken.into_iter().for_each(|place| room.give_back(place));
        assert_eq!(room.free.len(), BLOCKS);
        assert!(room.free.values().all(|&length| length as usize == SIZE));
    }
}
