//! Measurements once per second, for tests that watch the client from outside.

use std::time::Duration;

/// Collects frames until a second has passed.
#[derive(Debug, Default)]
pub struct Report {
    time: Duration,
    frames: u32,
    longest: Duration,
}

impl Report {
    /// Notes a frame that was shown, and how long after the one before it. After a break without
    /// frames, that is `None`.
    pub fn shown(&mut self, after: Option<Duration>) {
        self.frames += 1;
        self.longest = self.longest.max(after.unwrap_or_default());
    }

    /// Notes that time has passed. Once per second, this returns a line with everything since the
    /// last one: how many frames there were, and the longest time between two, in milliseconds.
    pub fn passed(&mut self, time: Duration) -> Option<String> {
        self.time += time;
        if self.time < Duration::from_secs(1) {
            return None;
        }
        let Self {
            frames, longest, ..
        } = std::mem::take(self);
        let longest = longest.as_millis();
        Some(format!("frames={frames} longest_ms={longest}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn reports_once_per_second() {
        let mut report = Report::default();
        report.shown(None);
        assert_eq!(report.passed(ms(400)), None);
        report.shown(Some(ms(400)));
        assert_eq!(report.passed(ms(590)), None);
        report.shown(Some(ms(590)));
        let line = report.passed(ms(20));
        assert_eq!(line.as_deref(), Some("frames=3 longest_ms=590"));
        // The next second starts from zero.
        assert_eq!(report.passed(ms(999)), None);
        let line = report.passed(ms(1));
        assert_eq!(line.as_deref(), Some("frames=0 longest_ms=0"));
    }
}
