//! Hash maps for keys such as positions.

use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
};

use crate::rng::{GAMMA, mix};

/// A hash map that is faster than the standard one for small keys and hashes the same way on
/// every machine.
///
/// The order of its entries still means nothing. Sort them before they influence a result. Do not
/// use it for keys that a stranger can choose freely, such as names sent by a client.
pub type FixedHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FixedHasher>>;

#[derive(Debug, Default, Clone, Copy)]
pub struct FixedHasher(u64);

impl Hasher for FixedHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
        self.write_u64(bytes.len() as u64);
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(value.into());
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = mix(self.0.wrapping_add(GAMMA) ^ value);
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, hash::Hash};

    use super::*;
    use crate::pos::{ChunkPos, InSpace, SpaceId};

    fn hash(value: impl Hash) -> u64 {
        let mut hasher = FixedHasher::default();
        value.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn neighbouring_chunks_spread_over_a_table() {
        // A table uses the lowest bits. 4,096 keys in 4,096 places fill about 63% at random.
        let mut places = HashSet::new();
        for index in 0..4096 {
            let pos = ChunkPos::new(index % 16 - 8, index / 256 - 8, index / 16 % 16 - 8).unwrap();
            let space = SpaceId::DEFAULT;
            places.insert(hash(InSpace { space, pos }) % 4096);
        }
        assert!((2400..2800).contains(&places.len()), "{}", places.len());
    }

    #[test]
    fn text_and_lengths_that_are_no_multiple_of_eight_work() {
        let hashes = ["", "a", "b", "aaaaaaaa", "aaaaaaaaa", "aaaaaaaab"].map(hash);
        assert_eq!(HashSet::from(hashes).len(), 6);
    }

    #[test]
    fn works_as_a_map() {
        let mut map = FixedHashMap::default();
        map.insert(ChunkPos::MIN, 1);
        map.insert(ChunkPos::MAX, 2);
        assert_eq!((map[&ChunkPos::MIN], map[&ChunkPos::MAX]), (1, 2));
    }
}
