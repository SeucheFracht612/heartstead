//! How long the last frames took.

use std::{collections::VecDeque, time::Duration};

/// How many times are kept. About four seconds at 60 frames per second.
pub const KEPT: usize = 240;

#[derive(Debug, Clone, Default)]
pub struct Times(VecDeque<Duration>);

impl Times {
    pub fn add(&mut self, time: Duration) {
        if self.0.len() == KEPT {
            self.0.pop_front();
        }
        self.0.push_back(time);
    }

    /// The last times, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = Duration> {
        self.0.iter().copied()
    }

    pub fn average(&self) -> Duration {
        self.iter().sum::<Duration>() / self.0.len().max(1) as u32
    }

    pub fn longest(&self) -> Duration {
        self.iter().max().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(ms: usize) -> Duration {
        Duration::from_millis(ms as u64)
    }

    #[test]
    fn knows_the_average_and_the_longest() {
        let mut times = Times::default();
        assert_eq!((times.average(), times.longest()), (ms(0), ms(0)));
        for time in [2, 9, 4] {
            times.add(ms(time));
        }
        assert_eq!((times.average(), times.longest()), (ms(5), ms(9)));
        assert!(times.iter().eq([ms(2), ms(9), ms(4)]));
    }

    #[test]
    fn forgets_what_is_too_old() {
        let mut times = Times::default();
        times.add(ms(1000));
        for _ in 0..KEPT {
            times.add(ms(1));
        }
        assert_eq!((times.average(), times.longest()), (ms(1), ms(1)));
        assert_eq!(times.iter().count(), KEPT);
    }
}
