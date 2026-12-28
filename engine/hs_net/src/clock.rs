//! Time for connections, which tests can control.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// Tells how much time has passed since it was created. Copies share the same time.
#[derive(Debug, Clone)]
pub struct Clock(Source);

#[derive(Debug, Clone)]
enum Source {
    Real(Instant),
    /// In nanoseconds.
    Manual(Arc<AtomicU64>),
}

impl Clock {
    pub fn real() -> Self {
        Self(Source::Real(Instant::now()))
    }

    /// Stands still until [`Self::advance`] is called.
    pub fn manual() -> Self {
        Self(Source::Manual(Arc::default()))
    }

    pub fn now(&self) -> Duration {
        match &self.0 {
            Source::Real(start) => start.elapsed(),
            Source::Manual(nanos) => Duration::from_nanos(nanos.load(Ordering::Relaxed)),
        }
    }

    /// # Panics
    /// If this is the real time.
    pub fn advance(&self, by: Duration) {
        match &self.0 {
            Source::Real(_) => panic!("real time cannot be changed"),
            Source::Manual(nanos) => {
                nanos.fetch_add(by.as_nanos() as u64, Ordering::Relaxed);
            }
        }
    }
}
