//! Limits on how much work one tick or frame may do.

use std::time::{Duration, Instant};

/// Allows work until a number of items or an amount of time is used up.
///
/// Work that does not fit waits for the next tick or frame; a budget never drops anything itself.
#[derive(Debug)]
pub struct Budget {
    items_left: usize,
    /// `None` if the time limit lies beyond what the clock can express.
    deadline: Option<Instant>,
    started: bool,
}

impl Budget {
    /// Starts the clock now.
    pub fn new(items: usize, time: Duration) -> Self {
        Self {
            items_left: items,
            deadline: Instant::now().checked_add(time),
            started: false,
        }
    }

    /// Whether one more item may be processed. Call it before each item.
    ///
    /// The first item is allowed even if the time is already up. Otherwise one slow system could
    /// stop another from ever making progress.
    pub fn take(&mut self) -> bool {
        let late = self.started && self.deadline.is_some_and(|end| Instant::now() >= end);
        if late || self.items_left == 0 {
            return false;
        }
        self.started = true;
        self.items_left -= 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn stops_after_the_given_number_of_items() {
        let mut budget = Budget::new(3, HOUR);
        let taken: Vec<bool> = (0..5).map(|_| budget.take()).collect();
        assert_eq!(taken, [true, true, true, false, false]);
    }

    #[test]
    fn stops_when_time_is_up_but_allows_the_first_item() {
        let mut budget = Budget::new(100, Duration::ZERO);
        let taken: Vec<bool> = (0..3).map(|_| budget.take()).collect();
        assert_eq!(taken, [true, false, false]);
    }

    #[test]
    fn zero_items_means_no_work_at_all() {
        assert!(!Budget::new(0, HOUR).take());
    }

    #[test]
    fn an_unlimited_time_is_allowed() {
        let mut budget = Budget::new(2, Duration::MAX);
        assert!(budget.take() && budget.take());
    }
}
