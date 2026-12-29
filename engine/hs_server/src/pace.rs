//! When the next tick is due.

use std::time::Duration;

use hs_core::time::TICKS_PER_SECOND;

/// How many ticks may follow each other without a pause to make up for lost time.
pub const MAX_CATCH_UP: u32 = 5;

/// Keeps ticks at a steady rate.
///
/// After a delay, ticks follow each other faster, but only up to [`MAX_CATCH_UP`]. The rest of
/// the delay is given up: the world then runs slower than real time. Trying to make up for all of
/// it would make an overloaded server fall behind further and further.
#[derive(Debug)]
pub struct Pace {
    /// When the ticks started to be on time.
    start: Duration,
    /// How many ticks have been dealt with since then.
    ticks: u64,
    /// How many of those never happened.
    given_up: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Now {
        /// How many ticks were given up just now.
        given_up: u64,
    },
    In(Duration),
}

impl Pace {
    /// The first tick is due right away.
    pub fn new(now: Duration) -> Self {
        Self {
            start: now,
            ticks: 0,
            given_up: 0,
        }
    }

    /// Tells whether to run a tick now. If so, it counts as done.
    pub fn next(&mut self, now: Duration) -> Due {
        let passed = now.saturating_sub(self.start).as_nanos();
        let expected = (passed * u128::from(TICKS_PER_SECOND) / NANOS_PER_SECOND) as u64 + 1;
        let late = expected.saturating_sub(self.ticks);
        if late == 0 {
            return Due::In(self.start + duration(self.ticks) - now);
        }
        let too_late = late.saturating_sub(1 + u64::from(MAX_CATCH_UP));
        self.given_up += too_late;
        self.ticks += too_late + 1;
        Due::Now { given_up: too_late }
    }

    /// How far the world has fallen behind real time.
    pub fn given_up(&self) -> Duration {
        duration(self.given_up)
    }
}

const NANOS_PER_SECOND: u128 = 1_000_000_000;

fn duration(ticks: u64) -> Duration {
    let nanos = (u128::from(ticks) * NANOS_PER_SECOND).div_ceil(TICKS_PER_SECOND.into());
    Duration::from_nanos(nanos as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// Runs ticks that take `cost` each until `end`. Returns when each one started.
    fn run(pace: &mut Pace, mut now: Duration, end: Duration, cost: Duration) -> Vec<Duration> {
        let mut starts = Vec::new();
        let (before, mut all) = (pace.given_up, 0);
        while now < end {
            match pace.next(now) {
                Due::Now { given_up } => {
                    all += given_up;
                    starts.push(now);
                    now += cost;
                }
                Due::In(wait) => {
                    assert!(wait > Duration::ZERO);
                    now += wait;
                }
            }
        }
        assert_eq!(pace.given_up - before, all);
        starts
    }

    #[test]
    fn ticks_stay_on_time_for_hours() {
        let mut pace = Pace::new(7 * MS);
        let hour = Duration::from_secs(3600);
        let starts = run(&mut pace, 7 * MS, 7 * MS + hour, 3 * MS);
        assert_eq!(starts.len(), 3600 * 30);
        let last = *starts.last().unwrap();
        assert!(
            7 * MS + hour - last < 34 * MS,
            "the last one was at {last:?}"
        );
        assert_eq!(pace.given_up(), Duration::ZERO);
    }

    #[test]
    fn a_short_delay_is_made_up_for() {
        let mut pace = Pace::new(Duration::ZERO);
        run(&mut pace, Duration::ZERO, 1000 * MS, MS);
        let starts = run(&mut pace, 1100 * MS, 2000 * MS, MS);
        assert_eq!(30 + starts.len(), 60);
        assert_eq!(pace.given_up(), Duration::ZERO);
    }

    #[test]
    fn a_long_delay_is_given_up() {
        let mut pace = Pace::new(Duration::ZERO);
        run(&mut pace, Duration::ZERO, 1000 * MS, MS);
        let starts = run(&mut pace, 11_000 * MS, 12_000 * MS, MS);
        // One is due anyway, and five more make up for lost time.
        let hurried = starts
            .windows(2)
            .take_while(|pair| pair[1] - pair[0] < 5 * MS)
            .count();
        assert_eq!(hurried, 5);
        assert!((34..=36).contains(&starts.len()), "{} ticks", starts.len());
        let given_up = pace.given_up().as_millis();
        assert!((9_700..9_900).contains(&given_up), "{given_up} ms");
    }

    #[test]
    fn an_overloaded_server_runs_slower() {
        let mut pace = Pace::new(Duration::ZERO);
        let starts = run(&mut pace, Duration::ZERO, 10_000 * MS, 50 * MS);
        assert_eq!(starts.len(), 200, "it should run without a pause");
        // Once ticks are fast again, only a few follow each other.
        let after = run(&mut pace, 10_000 * MS, 11_000 * MS, MS);
        assert!(after.len() <= 36, "{} ticks", after.len());
    }
}
