//! Everyone who has ever been in the world.

use std::collections::BTreeMap;

use hs_core::{id::PlayerId, pos::SpaceId};
use hs_sim::movement::Mover;
use hs_world::sweep::Aabb;

/// The players who are connected, and what those were like who have gone.
#[derive(Debug, Default)]
pub struct Players {
    here: BTreeMap<PlayerId, Mover>,
    away: BTreeMap<PlayerId, Mover>,
}

impl Players {
    /// `None` if the player is not connected.
    pub fn get(&self, player: PlayerId) -> Option<&Mover> {
        self.here.get(&player)
    }

    /// Everyone who is connected, ordered by ID.
    pub fn iter(&self) -> impl Iterator<Item = (PlayerId, &Mover)> {
        self.here.iter().map(|(player, mover)| (*player, mover))
    }

    /// Whether a part of any player is in there.
    pub fn are_in(&self, space: SpaceId, place: &Aabb) -> bool {
        (self.here.values()).any(|mover| mover.space() == space && mover.bounds().overlaps(place))
    }

    /// Everyone who has gone, ordered by ID.
    pub fn away(&self) -> impl Iterator<Item = (PlayerId, &Mover)> {
        self.away.iter().map(|(player, mover)| (*player, mover))
    }

    /// Somebody who has gone, as they were at that moment.
    pub fn find_away(&self, player: PlayerId) -> Option<&Mover> {
        self.away.get(&player)
    }

    pub(crate) fn get_mut(&mut self, player: PlayerId) -> Option<&mut Mover> {
        self.here.get_mut(&player)
    }

    /// Also those who have gone.
    pub(crate) fn all_mut(&mut self) -> impl Iterator<Item = &mut Mover> {
        self.here.values_mut().chain(self.away.values_mut())
    }

    pub(crate) fn insert(&mut self, player: PlayerId, mover: Mover) {
        self.away.remove(&player);
        self.here.insert(player, mover);
    }

    pub(crate) fn leave(&mut self, player: PlayerId) {
        if let Some(mover) = self.here.remove(&player) {
            self.away.insert(player, mover);
        }
    }
}
