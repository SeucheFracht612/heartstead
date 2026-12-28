//! Simulation time, counted in ticks.

use std::ops::Add;

use serde::{Deserialize, Serialize};

/// Fixed for the life of the save format, because saved times are stored in ticks.
pub const TICKS_PER_SECOND: u64 = 30;

/// A length of simulation time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Ticks(pub u64);

impl Ticks {
    pub fn from_seconds(seconds: u64) -> Self {
        Self(seconds.saturating_mul(TICKS_PER_SECOND))
    }
}

/// A moment in a world: the number of ticks since it was created.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct WorldTime(pub u64);

impl WorldTime {
    /// How long ago `earlier` was, or `None` if it has not happened yet.
    pub fn since(self, earlier: Self) -> Option<Ticks> {
        self.0.checked_sub(earlier.0).map(Ticks)
    }
}

/// Stops at the end of time instead of wrapping around to the beginning.
impl Add<Ticks> for WorldTime {
    type Output = Self;

    fn add(self, by: Ticks) -> Self {
        Self(self.0.saturating_add(by.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_is_thirty_ticks() {
        assert_eq!(Ticks::from_seconds(2), Ticks(60));
    }

    #[test]
    fn elapsed_time_is_the_difference() {
        let start = WorldTime(100);
        assert_eq!((start + Ticks(5)).since(start), Some(Ticks(5)));
        assert_eq!(start.since(start), Some(Ticks(0)));
    }

    #[test]
    fn the_future_has_no_elapsed_time() {
        assert_eq!(WorldTime(5).since(WorldTime(6)), None);
    }

    #[test]
    fn huge_durations_do_not_wrap_around() {
        assert_eq!(WorldTime(10) + Ticks(u64::MAX), WorldTime(u64::MAX));
        assert_eq!(Ticks::from_seconds(u64::MAX), Ticks(u64::MAX));
    }
}
