//! Finding the microvoxels of a refined voxel.

use std::mem;

use hs_core::pos::LocalPos;

use crate::{chunk::Brick, material::MaterialId};

/// The bricks of one chunk, by position.
///
/// Bricks stay where they are, and only small references to them are kept in order. A chunk can
/// have thousands, and moving them all to make room for one took over a microsecond.
#[derive(Debug, Clone, Default)]
pub(crate) struct BrickMap {
    /// Sorted by position. The number is a place in `bricks`.
    order: Vec<(LocalPos, u16)>,
    /// Unused places hold an empty brick, which takes no memory of its own.
    bricks: Vec<Brick>,
    unused: Vec<u16>,
}

impl BrickMap {
    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn get(&self, pos: LocalPos) -> Option<&Brick> {
        let index = self.find(pos).ok()?;
        Some(&self.bricks[usize::from(self.order[index].1)])
    }

    pub fn get_mut(&mut self, pos: LocalPos) -> Option<&mut Brick> {
        let index = self.find(pos).ok()?;
        Some(&mut self.bricks[usize::from(self.order[index].1)])
    }

    /// Adds a brick. Returns the one that was there before.
    pub fn insert(&mut self, pos: LocalPos, brick: Brick) -> Option<Brick> {
        let index = match self.find(pos) {
            Ok(index) => {
                let place = usize::from(self.order[index].1);
                return Some(mem::replace(&mut self.bricks[place], brick));
            }
            Err(index) => index,
        };
        let place = match self.unused.pop() {
            Some(place) => {
                self.bricks[usize::from(place)] = brick;
                place
            }
            None => {
                self.bricks.push(brick);
                (self.bricks.len() - 1) as u16
            }
        };
        self.order.insert(index, (pos, place));
        None
    }

    pub fn remove(&mut self, pos: LocalPos) -> Option<Brick> {
        let index = self.find(pos).ok()?;
        let (_, place) = self.order.remove(index);
        self.unused.push(place);
        let empty = Brick::filled(MaterialId::AIR);
        Some(mem::replace(&mut self.bricks[usize::from(place)], empty))
    }

    /// All bricks in index order.
    pub fn iter(&self) -> impl Iterator<Item = (LocalPos, &Brick)> {
        let brick = |place: u16| &self.bricks[usize::from(place)];
        self.order
            .iter()
            .map(move |(pos, place)| (*pos, brick(*place)))
    }

    /// All bricks in no particular order. Unused places show up as empty ones.
    pub fn bricks_mut(&mut self) -> impl Iterator<Item = &mut Brick> {
        self.bricks.iter_mut()
    }

    /// Gives back places that are no longer used.
    pub fn compact(&mut self) {
        if self.unused.is_empty() {
            return;
        }
        let bricks: Vec<_> = self.iter().map(|(_, brick)| brick.clone()).collect();
        for (place, (_, stored)) in self.order.iter_mut().enumerate() {
            *stored = place as u16;
        }
        self.bricks = bricks;
        self.unused = Vec::new();
    }

    /// Bytes on the heap, without the content of the bricks.
    pub fn memory(&self) -> usize {
        size_of_val(&self.order[..]) + size_of_val(&self.bricks[..]) + size_of_val(&self.unused[..])
    }

    fn find(&self, pos: LocalPos) -> Result<usize, usize> {
        self.order.binary_search_by_key(&pos, |(pos, _)| *pos)
    }
}

impl PartialEq for BrickMap {
    /// Compares the content, not where it is stored.
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use proptest::prelude::*;

    use super::*;

    fn at(index: usize) -> LocalPos {
        LocalPos::from_index(index).unwrap()
    }

    #[test]
    fn places_are_used_again() {
        let mut map = BrickMap::default();
        for round in 0..1000 {
            map.insert(at(round), Brick::filled(MaterialId(1)));
            map.insert(at(round + 1000), Brick::filled(MaterialId(2)));
            assert!(map.remove(at(round)).is_some());
            assert!(map.remove(at(round + 1000)).is_some());
        }
        assert_eq!(map.bricks.len(), 2);
    }

    #[test]
    fn compact_gives_back_unused_places() {
        let mut map = BrickMap::default();
        for index in 0..100 {
            map.insert(at(index), Brick::filled(MaterialId(index as u16)));
        }
        for index in (0..100).filter(|index| index % 10 != 3) {
            map.remove(at(index));
        }
        let before = map.clone();
        map.compact();
        assert_eq!(map, before);
        assert_eq!((map.bricks.len(), map.unused.len()), (10, 0));
        map.insert(at(0), Brick::filled(MaterialId(500)));
        assert_eq!(map.get(at(0)), Some(&Brick::filled(MaterialId(500))));
        assert_eq!(map.get(at(93)), Some(&Brick::filled(MaterialId(93))));
    }

    proptest! {
        #[test]
        fn behaves_like_a_sorted_map(
            ops in prop::collection::vec((0usize..60, prop::option::weighted(0.6, 1u16..9)), 0..400),
        ) {
            let mut map = BrickMap::default();
            let mut model = BTreeMap::new();
            for (index, material) in ops {
                match material {
                    Some(material) => {
                        let brick = Brick::filled(MaterialId(material));
                        let old = map.insert(at(index), brick.clone());
                        prop_assert_eq!(old, model.insert(at(index), brick));
                    }
                    None => prop_assert_eq!(map.remove(at(index)), model.remove(&at(index))),
                }
                prop_assert_eq!(map.len(), model.len());
            }
            for index in 0..60 {
                prop_assert_eq!(map.get(at(index)), model.get(&at(index)));
                prop_assert_eq!(map.get_mut(at(index)), model.get_mut(&at(index)));
            }
            let all: Vec<_> = map.iter().collect();
            prop_assert_eq!(all, model.iter().map(|(pos, brick)| (*pos, brick)).collect::<Vec<_>>());
        }
    }
}
