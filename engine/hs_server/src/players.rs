//! Everyone who is in the world right now.

use std::collections::BTreeMap;

use hs_core::{id::PlayerId, pos::SpaceId};
use hs_sim::movement::Mover;
use hs_world::sweep::Aabb;

/// The players who are connected. Whoever leaves is forgotten.
#[derive(Debug, Default)]
pub struct Players(BTreeMap<PlayerId, Mover>);

impl Players {
    pub fn get(&self, player: PlayerId) -> Option<&Mover> {
        self.0.get(&player)
    }

    /// Ordered by ID.
    pub fn iter(&self) -> impl Iterator<Item = (PlayerId, &Mover)> {
        self.0.iter().map(|(player, mover)| (*player, mover))
    }

    /// Whether a part of any player is in there.
    pub fn are_in(&self, space: SpaceId, place: &Aabb) -> bool {
        (self.0.values()).any(|mover| mover.space() == space && mover.bounds().overlaps(place))
    }

    pub(crate) fn get_mut(&mut self, player: PlayerId) -> Option<&mut Mover> {
        self.0.get_mut(&player)
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Mover> {
        self.0.values_mut()
    }

    pub(crate) fn insert(&mut self, player: PlayerId, mover: Mover) {
        self.0.insert(player, mover);
    }

    pub(crate) fn remove(&mut self, player: PlayerId) {
        self.0.remove(&player);
    }
}
