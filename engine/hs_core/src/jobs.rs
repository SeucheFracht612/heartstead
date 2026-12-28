//! Background work with hard limits.
//!
//! A [`JobPool`] runs jobs on a fixed number of threads, the most important first. Each subsystem
//! opens a [`Lane`] to submit its jobs and collect their results on its own thread. Nothing grows
//! without limit: when the queue or a lane is full, submitting fails and the caller tries again
//! later.
//!
//! Every accepted job produces exactly one result, even if it is cancelled or panics.

use std::{
    any::Any,
    collections::{BTreeMap, VecDeque},
    fmt, io, mem,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Which waiting job runs first. Jobs of equal priority run in the order they were submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Someone is waiting for this right now.
    Urgent,
    /// Close to a player.
    Near,
    /// Inside a player's view, but not close.
    Far,
    /// Nice to have. May wait as long as there is anything else to do.
    Idle,
}

/// Identifies a job within its pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(u64);

/// Tells a running job that its result is no longer wanted.
#[derive(Debug, Clone)]
pub struct Cancel {
    job: Arc<AtomicBool>,
    /// Set when the whole lane is gone.
    lane: Arc<AtomicBool>,
}

impl Cancel {
    /// Long jobs should check this now and then, and return early with any value.
    pub fn requested(&self) -> bool {
        self.job.load(Ordering::Relaxed) || self.lane.load(Ordering::Relaxed)
    }

    fn request(&self) {
        self.job.store(true, Ordering::Relaxed);
    }
}

/// The result of one job.
#[derive(Debug, PartialEq, Eq)]
pub struct Finished<T> {
    pub job: JobId,
    pub outcome: Outcome<T>,
}

/// How a job ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<T> {
    Done(T),
    /// It never ran, or its value was thrown away.
    Cancelled,
    /// It panicked with this message.
    Panicked(String),
}

/// Why a job was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubmitError {
    #[error("too many jobs are waiting")]
    QueueFull,
    #[error("too many results of this lane are pending or not collected")]
    LaneFull,
    #[error("the job pool has shut down")]
    Closed,
}

/// What a pool is doing now, and what it has done since it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PoolStats {
    pub waiting: usize,
    pub running: usize,
    pub accepted: u64,
    pub rejected: u64,
    pub started: u64,
    pub done: u64,
    pub cancelled: u64,
    pub panicked: u64,
    /// Time that all started jobs together spent waiting.
    pub total_wait: Duration,
}

/// A fixed set of worker threads.
///
/// Dropping it cancels waiting jobs, asks running ones to stop, and waits for them.
pub struct JobPool {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl JobPool {
    /// # Panics
    /// If either number is 0.
    pub fn new(threads: usize, max_waiting: usize) -> io::Result<Self> {
        assert!(threads > 0, "a job pool needs at least one thread");
        assert!(max_waiting > 0, "a job pool needs room for waiting jobs");
        let mut pool = Self {
            shared: Arc::new(Shared {
                queue: Mutex::default(),
                work_ready: Condvar::new(),
                max_waiting,
            }),
            threads: Vec::with_capacity(threads),
        };
        for number in 0..threads {
            let shared = pool.shared.clone();
            // If this fails, dropping `pool` stops the threads that did start.
            let thread = thread::Builder::new()
                .name(format!("job-{number}"))
                .spawn(move || shared.work())?;
            pool.threads.push(thread);
        }
        Ok(pool)
    }

    /// Opens a lane that may have up to `capacity` jobs between submission and collection.
    ///
    /// # Panics
    /// If `capacity` is 0.
    pub fn lane<T: Send + 'static>(&self, capacity: usize) -> Lane<T> {
        assert!(capacity > 0, "a lane needs room for at least one job");
        Lane {
            shared: self.shared.clone(),
            mailbox: Arc::new(Mailbox {
                state: Mutex::new(MailboxState {
                    finished: VecDeque::new(),
                    outstanding: 0,
                }),
                changed: Condvar::new(),
                capacity,
            }),
            closed: Arc::default(),
        }
    }

    pub fn stats(&self) -> PoolStats {
        let queue = self.shared.lock();
        PoolStats {
            waiting: queue.waiting.len(),
            running: queue.running.len(),
            ..queue.stats
        }
    }
}

impl Drop for JobPool {
    fn drop(&mut self) {
        let waiting = {
            let mut queue = self.shared.lock();
            queue.stopping = true;
            for cancel in queue.running.values() {
                cancel.request();
            }
            mem::take(&mut queue.waiting)
        };
        self.shared.work_ready.notify_all();
        for ((_, id), job) in waiting {
            job.cancel.request();
            self.shared.finish(id, job.task);
        }
        for thread in self.threads.drain(..) {
            // A job may own the last reference to its pool, and a thread cannot wait for itself.
            if thread.thread().id() != thread::current().id() && thread.join().is_err() {
                tracing::error!("a job thread had died");
            }
        }
    }
}

/// Submits jobs with results of one type, and collects those results.
///
/// Dropping it cancels its jobs, because nobody could collect them.
pub struct Lane<T> {
    shared: Arc<Shared>,
    mailbox: Arc<Mailbox<T>>,
    closed: Arc<AtomicBool>,
}

impl<T: Send + 'static> Lane<T> {
    /// Hands a job to the pool. Never blocks on other jobs.
    pub fn submit<F>(&self, priority: Priority, work: F) -> Result<JobHandle, SubmitError>
    where
        F: FnOnce(&Cancel) -> T + Send + 'static,
    {
        if !self.mailbox.reserve() {
            self.shared.lock().stats.rejected += 1;
            return Err(SubmitError::LaneFull);
        }
        let mut queue = self.shared.lock();
        let refused = if queue.stopping {
            Some(SubmitError::Closed)
        } else if queue.waiting.len() >= self.shared.max_waiting {
            Some(SubmitError::QueueFull)
        } else {
            None
        };
        if let Some(refused) = refused {
            queue.stats.rejected += 1;
            drop(queue);
            self.mailbox.release();
            return Err(refused);
        }

        queue.stats.accepted += 1;
        let id = JobId(queue.stats.accepted);
        let cancel = Cancel {
            job: Arc::default(),
            lane: self.closed.clone(),
        };
        let job = Waiting {
            task: Box::new(TypedTask {
                id,
                work: Some(work),
                cancel: cancel.clone(),
                outcome: Outcome::Cancelled,
                mailbox: self.mailbox.clone(),
            }),
            cancel: cancel.clone(),
            since: Instant::now(),
        };
        queue.waiting.insert((priority, id), job);
        drop(queue);
        self.shared.work_ready.notify_one();
        Ok(JobHandle {
            priority,
            id,
            cancel,
            shared: self.shared.clone(),
        })
    }

    /// The next result, if one is ready.
    pub fn try_next(&self) -> Option<Finished<T>> {
        self.mailbox.collect(self.mailbox.lock())
    }

    /// Waits for the next result. Returns `None` when time is up, or at once if no job is left.
    pub fn wait_next(&self, timeout: Duration) -> Option<Finished<T>> {
        let (state, _) = self
            .mailbox
            .changed
            .wait_timeout_while(self.mailbox.lock(), timeout, |state| {
                state.finished.is_empty() && state.outstanding > 0
            })
            .expect(NEVER_POISONED);
        self.mailbox.collect(state)
    }
}

impl<T> Drop for Lane<T> {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

/// Refers to a submitted job. Dropping it does not affect the job.
pub struct JobHandle {
    priority: Priority,
    id: JobId,
    cancel: Cancel,
    shared: Arc<Shared>,
}

impl JobHandle {
    pub fn id(&self) -> JobId {
        self.id
    }

    /// Removes the job if it is still waiting, or asks it to stop if it is running.
    ///
    /// A job that has already finished, or finishes at the same moment, still delivers its value.
    pub fn cancel(&self) {
        self.cancel.request();
        let removed = self.shared.lock().waiting.remove(&(self.priority, self.id));
        if let Some(job) = removed {
            self.shared.finish(self.id, job.task);
        }
    }
}

impl fmt::Debug for JobHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("JobHandle").field(&self.id).finish()
    }
}

// Jobs, and the values they own, never run or drop while one of these locks is held. That keeps
// them free to use the pool themselves, and means that a panic cannot poison a lock.
const NEVER_POISONED: &str = "no job code runs under this lock";

/// What the pool, its threads, lanes, and handles have in common.
struct Shared {
    queue: Mutex<Queue>,
    work_ready: Condvar,
    max_waiting: usize,
}

#[derive(Default)]
struct Queue {
    /// Sorted by priority, then by age, because IDs count up.
    waiting: BTreeMap<(Priority, JobId), Waiting>,
    running: BTreeMap<JobId, Cancel>,
    stopping: bool,
    /// `waiting` and `running` are filled in on request.
    stats: PoolStats,
}

struct Waiting {
    task: Box<dyn Task>,
    cancel: Cancel,
    since: Instant,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().expect(NEVER_POISONED)
    }

    /// The life of a worker thread.
    fn work(&self) {
        let mut queue = self.lock();
        loop {
            if let Some(((_, id), job)) = queue.waiting.pop_first() {
                queue.running.insert(id, job.cancel);
                queue.stats.started += 1;
                queue.stats.total_wait += job.since.elapsed();
                drop(queue);
                self.finish(id, job.task);
                queue = self.lock();
            } else if queue.stopping {
                return;
            } else {
                queue = self.work_ready.wait(queue).expect(NEVER_POISONED);
            }
        }
    }

    /// Runs a job, or discards it if it was cancelled, and delivers its one result.
    fn finish(&self, id: JobId, mut task: Box<dyn Task>) {
        let end = task.run();
        let mut queue = self.lock();
        queue.running.remove(&id);
        match end {
            End::Done => queue.stats.done += 1,
            End::Cancelled => queue.stats.cancelled += 1,
            End::Panicked => queue.stats.panicked += 1,
        }
        drop(queue);
        // Delivered last, so whoever receives the result also sees it in the stats.
        if let Err(message) = contain(|| task.deliver()) {
            tracing::error!(job = id.0, message, "an abandoned job result panicked");
        }
    }
}

/// A job without its result type, so that jobs of all lanes fit in one queue.
trait Task: Send {
    fn run(&mut self) -> End;
    fn deliver(self: Box<Self>);
}

enum End {
    Done,
    Cancelled,
    Panicked,
}

struct TypedTask<T, F> {
    id: JobId,
    work: Option<F>,
    cancel: Cancel,
    outcome: Outcome<T>,
    mailbox: Arc<Mailbox<T>>,
}

impl<T, F> Task for TypedTask<T, F>
where
    T: Send,
    F: FnOnce(&Cancel) -> T + Send,
{
    fn run(&mut self) -> End {
        let work = self.work.take();
        let cancel = &self.cancel;
        // Unwanted work and values are dropped in here too, because that can panic as well.
        let result = contain(|| {
            let work = work.filter(|_| !cancel.requested())?;
            let value = work(cancel);
            (!cancel.requested()).then_some(value)
        });
        let (outcome, end) = match result {
            Ok(Some(value)) => (Outcome::Done(value), End::Done),
            Ok(None) => (Outcome::Cancelled, End::Cancelled),
            Err(message) => {
                tracing::error!(job = self.id.0, message, "a job panicked");
                (Outcome::Panicked(message), End::Panicked)
            }
        };
        self.outcome = outcome;
        end
    }

    fn deliver(self: Box<Self>) {
        self.mailbox.deliver(Finished {
            job: self.id,
            outcome: self.outcome,
        });
    }
}

/// Runs `f` and turns a panic into its message.
fn contain<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    // Nothing that `f` touched is used again after a panic.
    catch_unwind(AssertUnwindSafe(f)).map_err(|payload: Box<dyn Any + Send>| {
        match payload.downcast::<String>() {
            Ok(text) => *text,
            Err(payload) => match payload.downcast_ref::<&str>() {
                Some(text) => (*text).to_owned(),
                None => "panicked without a message".to_owned(),
            },
        }
    })
}

/// Where the results of one lane wait to be collected.
struct Mailbox<T> {
    state: Mutex<MailboxState<T>>,
    changed: Condvar,
    capacity: usize,
}

struct MailboxState<T> {
    finished: VecDeque<Finished<T>>,
    /// Jobs between submission and collection, including the finished ones.
    outstanding: usize,
}

impl<T> Mailbox<T> {
    fn lock(&self) -> MutexGuard<'_, MailboxState<T>> {
        self.state.lock().expect(NEVER_POISONED)
    }

    /// Makes room for one future result, or returns `false` if there is none.
    fn reserve(&self) -> bool {
        let mut state = self.lock();
        let free = state.outstanding < self.capacity;
        state.outstanding += usize::from(free);
        free
    }

    /// Gives back the room of a job that was not accepted after all.
    fn release(&self) {
        self.lock().outstanding -= 1;
        self.changed.notify_all();
    }

    fn deliver(&self, finished: Finished<T>) {
        // Wakes everyone, because whoever misses the last result has to stop waiting.
        self.lock().finished.push_back(finished);
        self.changed.notify_all();
    }

    fn collect(&self, mut state: MutexGuard<'_, MailboxState<T>>) -> Option<Finished<T>> {
        let finished = state.finished.pop_front()?;
        state.outstanding -= 1;
        Some(finished)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashSet,
        sync::{
            atomic::AtomicUsize,
            mpsc::{self, Receiver, Sender},
        },
    };

    use super::*;
    use crate::rng::{Rng, Seed};

    /// Far longer than any test needs, so only a real hang reaches it.
    const LONG: Duration = Duration::from_secs(20);

    fn pool(threads: usize, max_waiting: usize) -> JobPool {
        JobPool::new(threads, max_waiting).unwrap()
    }

    #[track_caller]
    fn next<T: Send + 'static>(lane: &Lane<T>) -> Finished<T> {
        let start = Instant::now();
        let finished = lane.wait_next(LONG).expect("a job should have finished");
        assert!(
            start.elapsed() < LONG,
            "the result arrived without a wake-up"
        );
        finished
    }

    #[track_caller]
    fn assert_nothing_left<T: Send + 'static>(lane: &Lane<T>) {
        let start = Instant::now();
        assert!(lane.wait_next(LONG).is_none(), "an unexpected result");
        assert!(start.elapsed() < LONG, "waited although no job was left");
    }

    /// Occupies one thread until the returned sender is used or dropped.
    fn occupy(pool: &JobPool) -> (Lane<()>, Sender<()>) {
        let lane = pool.lane(1);
        let (started, has_started) = mpsc::channel();
        let (release, released): (Sender<()>, Receiver<()>) = mpsc::channel();
        lane.submit(Priority::Urgent, move |_| {
            started.send(()).unwrap();
            let _ = released.recv();
        })
        .unwrap();
        has_started.recv_timeout(LONG).unwrap();
        (lane, release)
    }

    #[test]
    fn a_result_comes_back_with_the_id_of_its_job() {
        let pool = pool(2, 8);
        let lane = pool.lane(8);
        let job = lane.submit(Priority::Near, |_| 6 * 7).unwrap();
        let finished = next(&lane);
        assert_eq!(finished.job, job.id());
        assert_eq!(finished.outcome, Outcome::Done(42));
        assert!(lane.try_next().is_none());
    }

    #[test]
    fn urgent_jobs_overtake_and_equal_ones_keep_their_order() {
        let pool = pool(1, 8);
        let lane = pool.lane(8);
        let (_busy, release) = occupy(&pool);
        for (priority, name) in [
            (Priority::Idle, "idle"),
            (Priority::Far, "far"),
            (Priority::Near, "near 1"),
            (Priority::Near, "near 2"),
            (Priority::Urgent, "urgent"),
        ] {
            lane.submit(priority, move |_| name).unwrap();
        }
        drop(release);
        let order: Vec<_> = (0..5).map(|_| next(&lane).outcome).collect();
        let expected = ["urgent", "near 1", "near 2", "far", "idle"].map(Outcome::Done);
        assert_eq!(order, expected);
    }

    #[test]
    fn a_full_queue_refuses_work_until_there_is_room() {
        let pool = pool(1, 2);
        let lane = pool.lane(8);
        let (_busy, release) = occupy(&pool);
        lane.submit(Priority::Near, |_| 1).unwrap();
        lane.submit(Priority::Near, |_| 2).unwrap();
        let refused = lane.submit(Priority::Urgent, |_| 3).unwrap_err();
        assert_eq!(refused, SubmitError::QueueFull);
        assert_eq!((pool.stats().waiting, pool.stats().rejected), (2, 1));

        drop(release);
        assert_eq!(next(&lane).outcome, Outcome::Done(1));
        assert_eq!(next(&lane).outcome, Outcome::Done(2));
        assert_nothing_left(&lane);
        lane.submit(Priority::Near, |_| 4).unwrap();
        assert_eq!(next(&lane).outcome, Outcome::Done(4));
    }

    #[test]
    fn uncollected_results_count_against_their_own_lane_only() {
        let pool = pool(1, 8);
        let (full, other) = (pool.lane(2), pool.lane(2));
        full.submit(Priority::Near, |_| 1).unwrap();
        full.submit(Priority::Near, |_| 2).unwrap();
        // With one thread, this finishes after both of them.
        other.submit(Priority::Near, |_| 3).unwrap();
        assert_eq!(next(&other).outcome, Outcome::Done(3));

        let refused = full.submit(Priority::Urgent, |_| 4).unwrap_err();
        assert_eq!(refused, SubmitError::LaneFull);
        assert_eq!(pool.stats().rejected, 1);
        assert_eq!(next(&full).outcome, Outcome::Done(1));
        full.submit(Priority::Near, |_| 5).unwrap();
        assert_eq!(next(&full).outcome, Outcome::Done(2));
        assert_eq!(next(&full).outcome, Outcome::Done(5));
    }

    #[test]
    fn a_cancelled_waiting_job_never_runs_and_frees_its_place() {
        let pool = pool(1, 1);
        let lane = pool.lane(8);
        let (_busy, release) = occupy(&pool);
        let ran = Arc::new(AtomicBool::new(false));
        let job = lane
            .submit(Priority::Near, {
                let ran = ran.clone();
                move |_| ran.store(true, Ordering::SeqCst)
            })
            .unwrap();
        job.cancel();
        // Reported right away, although the only thread is still busy.
        let finished = lane.try_next().unwrap();
        assert_eq!(
            (finished.job, finished.outcome),
            (job.id(), Outcome::Cancelled)
        );
        lane.submit(Priority::Near, |_| ()).unwrap();

        drop(release);
        assert_eq!(next(&lane).outcome, Outcome::Done(()));
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(pool.stats().cancelled, 1);
    }

    #[test]
    fn a_running_job_sees_the_request_and_its_value_is_discarded() {
        let pool = pool(1, 1);
        let lane = pool.lane(1);
        let (started, has_started) = mpsc::channel();
        let job = lane
            .submit(Priority::Near, move |cancel| {
                started.send(()).unwrap();
                while !cancel.requested() {
                    thread::yield_now();
                }
                "half finished"
            })
            .unwrap();
        has_started.recv_timeout(LONG).unwrap();
        job.cancel();
        assert_eq!(next(&lane).outcome, Outcome::Cancelled);
    }

    #[test]
    fn cancelling_a_finished_job_changes_nothing() {
        let pool = pool(1, 8);
        let lane = pool.lane(8);
        let job = lane.submit(Priority::Near, |_| 1).unwrap();
        // With one thread, the first job is done once the second is.
        let other = pool.lane(1);
        other.submit(Priority::Near, |_| ()).unwrap();
        next(&other);

        job.cancel();
        job.cancel();
        assert_eq!(next(&lane).outcome, Outcome::Done(1));
        assert!(lane.try_next().is_none());
        assert_eq!(pool.stats().cancelled, 0);
    }

    #[test]
    fn a_panic_is_reported_and_the_thread_keeps_working() {
        let pool = pool(1, 8);
        let lane = pool.lane::<i32>(8);
        lane.submit(Priority::Near, |_| panic!("plain")).unwrap();
        let chunk = 7;
        lane.submit(Priority::Near, move |_| panic!("chunk {chunk}"))
            .unwrap();
        lane.submit(Priority::Near, |_| 3).unwrap();
        assert_eq!(next(&lane).outcome, Outcome::Panicked("plain".into()));
        assert_eq!(next(&lane).outcome, Outcome::Panicked("chunk 7".into()));
        assert_eq!(next(&lane).outcome, Outcome::Done(3));
        assert_eq!(pool.stats().panicked, 2);
    }

    #[test]
    fn a_panic_while_discarding_work_is_contained_too() {
        struct Explosive;
        impl Drop for Explosive {
            fn drop(&mut self) {
                panic!("exploded");
            }
        }
        let pool = pool(1, 8);
        let lane = pool.lane(8);
        let (_busy, release) = occupy(&pool);
        let explosive = Explosive;
        let job = lane
            .submit(Priority::Near, move |_| {
                let _keep = &explosive;
            })
            .unwrap();
        job.cancel();
        assert_eq!(next(&lane).outcome, Outcome::Panicked("exploded".into()));
        drop(release);
        lane.submit(Priority::Near, |_| ()).unwrap();
        assert_eq!(next(&lane).outcome, Outcome::Done(()));
    }

    #[test]
    fn dropping_the_pool_leaves_nothing_behind() {
        let pool = pool(2, 64);
        let lane = pool.lane(64);
        let alive = Arc::new(());
        let (started, has_started) = mpsc::channel();
        for _ in 0..20 {
            let (alive, started) = (alive.clone(), started.clone());
            lane.submit(Priority::Near, move |cancel| {
                let _alive = alive;
                started.send(()).unwrap();
                while !cancel.requested() {
                    thread::yield_now();
                }
                // Slow to stop, so that a pool that does not wait for its threads is noticed.
                thread::sleep(Duration::from_millis(20));
            })
            .unwrap();
        }
        for _ in 0..2 {
            has_started.recv_timeout(LONG).unwrap();
        }
        drop(pool);

        assert_eq!(Arc::strong_count(&alive), 1, "a job is still around");
        assert!(has_started.try_recv().is_err(), "a waiting job was started");
        for _ in 0..20 {
            assert_eq!(lane.try_next().unwrap().outcome, Outcome::Cancelled);
        }
        assert!(lane.try_next().is_none());
        let refused = lane.submit(Priority::Near, |_| ()).unwrap_err();
        assert_eq!(refused, SubmitError::Closed);
    }

    #[test]
    fn a_job_may_drop_the_pool_it_runs_on() {
        let pool = Arc::new(pool(2, 8));
        let lane = pool.lane(8);
        let (hand_over, receive) = mpsc::channel::<Arc<JobPool>>();
        lane.submit(Priority::Near, move |_| drop(receive.recv()))
            .unwrap();
        hand_over.send(pool).unwrap();
        // Shutting down asks every running job to stop, including this one.
        assert_eq!(next(&lane).outcome, Outcome::Cancelled);
    }

    #[test]
    fn jobs_may_submit_more_jobs() {
        fn countdown(lane: &Arc<Lane<u32>>, left: u32) {
            let next = lane.clone();
            lane.submit(Priority::Near, move |_| {
                if left > 0 {
                    countdown(&next, left - 1);
                }
                left
            })
            .unwrap();
        }
        let pool = pool(1, 1);
        let lane = Arc::new(pool.lane(8));
        countdown(&lane, 5);
        let mut seen: Vec<_> = (0..6).map(|_| next(&lane).outcome).collect();
        seen.sort_by_key(|o| if let Outcome::Done(n) = o { *n } else { 99 });
        assert_eq!(seen, [0, 1, 2, 3, 4, 5].map(Outcome::Done));
    }

    #[test]
    fn jobs_are_skipped_once_nobody_can_collect_them() {
        let pool = pool(1, 8);
        let (_busy, release) = occupy(&pool);
        let ran = Arc::new(AtomicUsize::new(0));
        let lane = pool.lane(8);
        for _ in 0..5 {
            let ran = ran.clone();
            let count = move |_: &Cancel| ran.fetch_add(1, Ordering::SeqCst);
            lane.submit(Priority::Near, count).unwrap();
        }
        drop(lane);
        let last = pool.lane(1);
        last.submit(Priority::Idle, |_| ()).unwrap();
        drop(release);
        next(&last);
        assert_eq!(ran.load(Ordering::SeqCst), 0);
        assert_eq!(pool.stats().cancelled, 5);
    }

    #[test]
    fn waiting_for_results_ends_when_there_is_nothing_to_wait_for() {
        let pool = pool(1, 1);
        let lane = pool.lane::<()>(1);
        assert_nothing_left(&lane);

        let (busy, _release) = occupy(&pool);
        assert!(
            busy.wait_next(Duration::from_millis(5)).is_none(),
            "still running"
        );
    }

    #[test]
    fn everyone_waiting_wakes_up_when_the_last_result_is_collected() {
        let pool = pool(1, 1);
        let (lane, release) = occupy(&pool);
        let start = Instant::now();
        let collected: usize = thread::scope(|scope| {
            let waiters: Vec<_> = (0..3)
                .map(|_| scope.spawn(|| usize::from(lane.wait_next(LONG).is_some())))
                .collect();
            // Usually enough for all three to be waiting. If not, the test proves less but holds.
            thread::sleep(Duration::from_millis(20));
            drop(release);
            waiters.into_iter().map(|w| w.join().unwrap()).sum()
        });
        assert_eq!(collected, 1);
        assert!(start.elapsed() < LONG, "a waiter was left behind");
    }

    #[test]
    fn stats_show_what_happened_and_how_long_jobs_waited() {
        let pool = pool(1, 8);
        let (busy, release) = occupy(&pool);
        let lane = pool.lane(8);
        lane.submit(Priority::Near, |_| ()).unwrap();
        let before = pool.stats();
        assert_eq!((before.waiting, before.running, before.accepted), (1, 1, 2));

        thread::sleep(Duration::from_millis(5));
        drop(release);
        next(&busy);
        next(&lane);
        let after = pool.stats();
        assert_eq!((after.waiting, after.running, after.done), (0, 0, 2));
        assert_eq!(after.started, 2);
        assert!(after.total_wait >= Duration::from_millis(5));
    }

    /// Several threads submit, cancel, and collect at random while some jobs panic.
    #[test]
    fn every_accepted_job_is_accounted_for_under_load() {
        const LANES: u64 = 4;
        const CAPACITY: usize = 16;
        const MAX_WAITING: usize = 24;
        let pool = pool(4, MAX_WAITING);
        let accepted = AtomicUsize::new(0);
        let refused = AtomicUsize::new(0);
        thread::scope(|scope| {
            for number in 0..LANES {
                let (pool, accepted, refused) = (&pool, &accepted, &refused);
                scope.spawn(move || {
                    let mut rng = Rng::new(Seed(number));
                    let lane = pool.lane(CAPACITY);
                    let mut open = HashSet::new();
                    let mut handles = Vec::new();
                    let collect = |open: &mut HashSet<JobId>, finished: Finished<u64>| {
                        assert!(open.remove(&finished.job), "unknown or repeated result");
                        if let Outcome::Panicked(message) = finished.outcome {
                            assert_eq!(message, "on purpose");
                        }
                    };
                    for _ in 0..5_000 {
                        let priority = [
                            Priority::Urgent,
                            Priority::Near,
                            Priority::Far,
                            Priority::Idle,
                        ][rng.below(4) as usize];
                        let (spins, fails) = (rng.below(300), rng.below(20) == 0);
                        let work = move |cancel: &Cancel| {
                            assert!(!fails, "on purpose");
                            (0..spins)
                                .take_while(|_| !cancel.requested())
                                .map(u64::from)
                                .sum()
                        };
                        match lane.submit(priority, work) {
                            Ok(handle) => {
                                accepted.fetch_add(1, Ordering::Relaxed);
                                assert!(open.insert(handle.id()), "an ID was used twice");
                                handles.push(handle);
                            }
                            Err(SubmitError::Closed) => panic!("the pool is still open"),
                            Err(SubmitError::LaneFull | SubmitError::QueueFull) => {
                                refused.fetch_add(1, Ordering::Relaxed);
                                if let Some(finished) = lane.wait_next(LONG) {
                                    collect(&mut open, finished);
                                }
                            }
                        }
                        assert!(open.len() <= CAPACITY, "more results than allowed");
                        assert!(pool.stats().waiting <= MAX_WAITING);
                        if !handles.is_empty() && rng.below(5) == 0 {
                            let pick = rng.below(handles.len() as u32) as usize;
                            handles.swap_remove(pick).cancel();
                        }
                        if rng.below(2) == 0
                            && let Some(finished) = lane.try_next()
                        {
                            collect(&mut open, finished);
                        }
                    }
                    while let Some(finished) = lane.wait_next(LONG) {
                        collect(&mut open, finished);
                    }
                    assert!(open.is_empty(), "{} jobs never reported", open.len());
                });
            }
        });
        let stats = pool.stats();
        let accepted = accepted.into_inner() as u64;
        assert_eq!((stats.waiting, stats.running), (0, 0));
        assert_eq!(stats.accepted, accepted);
        assert_eq!(stats.done + stats.cancelled + stats.panicked, accepted);
        assert_eq!(stats.rejected, refused.into_inner() as u64);
        assert!(
            stats.cancelled > 0 && stats.panicked > 0 && stats.rejected > 0,
            "{stats:?}"
        );
    }
}
