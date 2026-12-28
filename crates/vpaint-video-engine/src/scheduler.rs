//! Bounded priority job scheduler with backpressure, worker pools, and cooperative cancellation.

use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

/// Execution urgency for scheduled jobs.
///
/// Lower numeric discriminant means higher priority: [`Self::Playback`] (`0`) is
/// the highest priority and [`Self::Export`] (`3`) is the lowest.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum JobPriority {
    Playback = 0,
    VisiblePreview = 1,
    BackgroundRender = 2,
    Export = 3,
}

/// Dedicated worker pool category isolating interactive work from background I/O and renders.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum JobPoolKind {
    Interactive,
    Background,
    Io,
}

impl JobPoolKind {
    #[inline]
    const fn index(self) -> usize {
        match self {
            Self::Interactive => 0,
            Self::Background => 1,
            Self::Io => 2,
        }
    }

    const ALL: [Self; 3] = [Self::Interactive, Self::Background, Self::Io];
}

/// Monotonic identifier assigned to a submitted job.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(pub u64);

/// Cooperative cancellation flag shared between scheduler callers and running workers.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    /// Creates a new non-cancelled token.
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Requests cancellation.
    #[inline]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Returns `true` if cancellation has been requested.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Metadata describing a submitted job.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct JobSubmission {
    pub id: JobId,
    pub priority: JobPriority,
    pub pool: JobPoolKind,
}

/// Handle returned from [`JobScheduler::submit`] for inspecting or cancelling a job.
#[derive(Clone, Debug)]
pub struct JobHandle {
    pub id: JobId,
    pub priority: JobPriority,
    pub pool: JobPoolKind,
    pub cancel: CancellationToken,
}

/// Point-in-time scheduler throughput and queue depth metrics.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SchedulerStats {
    pub submitted: u64,
    pub completed: u64,
    pub cancelled: u64,
    pub in_flight: usize,
    pub queued: usize,
}

type JobTask = Box<dyn FnOnce(&CancellationToken) + Send + 'static>;

struct QueuedJob {
    id: JobId,
    seq: u64,
    priority: JobPriority,
    cancel: CancellationToken,
    task: JobTask,
}

impl PartialEq for QueuedJob {
    fn eq(&self, other: &Self) -> bool {
        self.priority == other.priority && self.seq == other.seq
    }
}

impl Eq for QueuedJob {}

impl PartialOrd for QueuedJob {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for QueuedJob {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        // BinaryHeap is a max-heap, so invert comparison: lower JobPriority value
        // (Playback = 0) and earlier sequence number pop first.
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

struct SchedulerState {
    queues: [BinaryHeap<QueuedJob>; 3],
    active: HashMap<JobId, (JobPriority, CancellationToken)>,
    submitted: u64,
    completed: u64,
    cancelled: u64,
    in_flight: usize,
    max_in_flight: usize,
    next_seq: u64,
    shutting_down: bool,
}

impl SchedulerState {
    fn queued_count(&self) -> usize {
        self.queues.iter().map(BinaryHeap::len).sum()
    }
}

struct SchedulerShared {
    state: Mutex<SchedulerState>,
    pool_cvs: [Condvar; 3],
    idle_cv: Condvar,
}

/// Bounded multi-pool priority scheduler with global in-flight backpressure.
pub struct JobScheduler {
    shared: Arc<SchedulerShared>,
    next_id: AtomicU64,
    workers: Vec<JoinHandle<()>>,
}

impl Default for JobScheduler {
    fn default() -> Self {
        Self::new(8, 2, 2, 1)
    }
}

impl JobScheduler {
    /// Creates a new scheduler with bounded concurrency `max_in_flight` and dedicated
    /// worker pools for interactive, background, and I/O tasks.
    pub fn new(
        max_in_flight: usize,
        interactive_threads: usize,
        background_threads: usize,
        io_threads: usize,
    ) -> Self {
        let shared = Arc::new(SchedulerShared {
            state: Mutex::new(SchedulerState {
                queues: [BinaryHeap::new(), BinaryHeap::new(), BinaryHeap::new()],
                active: HashMap::new(),
                submitted: 0,
                completed: 0,
                cancelled: 0,
                in_flight: 0,
                max_in_flight: max_in_flight.max(1),
                next_seq: 0,
                shutting_down: false,
            }),
            pool_cvs: [Condvar::new(), Condvar::new(), Condvar::new()],
            idle_cv: Condvar::new(),
        });

        let counts = [
            (JobPoolKind::Interactive, interactive_threads.max(1)),
            (JobPoolKind::Background, background_threads.max(1)),
            (JobPoolKind::Io, io_threads.max(1)),
        ];

        let mut workers = Vec::new();
        for (pool, count) in counts {
            for idx in 0..count {
                let shared_clone = Arc::clone(&shared);
                let name = format!("vpaint-vid-{pool:?}-{idx}").to_ascii_lowercase();
                let handle = thread::Builder::new()
                    .name(name)
                    .spawn(move || worker_loop(shared_clone, pool))
                    .expect("failed to spawn scheduler worker thread");
                workers.push(handle);
            }
        }

        Self {
            shared,
            next_id: AtomicU64::new(1),
            workers,
        }
    }

    /// Submits a job with the given `priority` into `pool`.
    pub fn submit<F>(&self, priority: JobPriority, pool: JobPoolKind, f: F) -> JobHandle
    where
        F: FnOnce(&CancellationToken) + Send + 'static,
    {
        let id = JobId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let cancel = CancellationToken::new();

        {
            let mut state = self.shared.state.lock().expect("scheduler mutex poisoned");
            let seq = state.next_seq;
            state.next_seq = state.next_seq.wrapping_add(1);
            state.submitted += 1;
            state.queues[pool.index()].push(QueuedJob {
                id,
                seq,
                priority,
                cancel: cancel.clone(),
                task: Box::new(f),
            });
            self.shared.pool_cvs[pool.index()].notify_one();
        }

        JobHandle {
            id,
            priority,
            pool,
            cancel,
        }
    }

    /// Cancels all queued and in-flight jobs strictly less urgent than `min_priority`
    /// (i.e. `job.priority > min_priority`).
    pub fn cancel_priority_below(&self, min_priority: JobPriority) {
        let mut state = self.shared.state.lock().expect("scheduler mutex poisoned");
        let mut dropped = 0u64;

        for pool in JobPoolKind::ALL {
            let queue = &mut state.queues[pool.index()];
            let old = std::mem::take(queue);
            for job in old {
                if job.priority > min_priority {
                    job.cancel.cancel();
                    dropped += 1;
                } else {
                    queue.push(job);
                }
            }
        }

        for (priority, token) in state.active.values() {
            if *priority > min_priority {
                token.cancel();
            }
        }

        state.cancelled += dropped;
        if state.in_flight == 0 && state.queued_count() == 0 {
            self.shared.idle_cv.notify_all();
        }
    }

    /// Returns a snapshot of current scheduler metrics.
    pub fn stats(&self) -> SchedulerStats {
        let state = self.shared.state.lock().expect("scheduler mutex poisoned");
        SchedulerStats {
            submitted: state.submitted,
            completed: state.completed,
            cancelled: state.cancelled,
            in_flight: state.in_flight,
            queued: state.queued_count(),
        }
    }

    /// Blocks until all queued and in-flight jobs have finished.
    pub fn drain(&self) {
        let mut state = self.shared.state.lock().expect("scheduler mutex poisoned");
        while state.in_flight > 0 || state.queued_count() > 0 {
            state = self
                .shared
                .idle_cv
                .wait(state)
                .expect("scheduler mutex poisoned");
        }
    }
}

impl Drop for JobScheduler {
    fn drop(&mut self) {
        {
            let mut state = self.shared.state.lock().expect("scheduler mutex poisoned");
            state.shutting_down = true;
            for cv in &self.shared.pool_cvs {
                cv.notify_all();
            }
            self.shared.idle_cv.notify_all();
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn worker_loop(shared: Arc<SchedulerShared>, pool: JobPoolKind) {
    let pool_idx = pool.index();
    loop {
        let job = {
            let mut state = shared.state.lock().expect("scheduler mutex poisoned");
            loop {
                if state.shutting_down && state.queues[pool_idx].is_empty() {
                    return;
                }
                if state.in_flight < state.max_in_flight
                    && let Some(candidate) = state.queues[pool_idx].pop()
                {
                    if candidate.cancel.is_cancelled() {
                        state.cancelled += 1;
                        if state.in_flight == 0 && state.queued_count() == 0 {
                            shared.idle_cv.notify_all();
                        }
                        continue;
                    }
                    state.in_flight += 1;
                    state
                        .active
                        .insert(candidate.id, (candidate.priority, candidate.cancel.clone()));
                    break candidate;
                }
                state = shared.pool_cvs[pool_idx]
                    .wait(state)
                    .expect("scheduler mutex poisoned");
            }
        };

        // Run task outside lock so submissions, stats queries, and cancellations never block.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (job.task)(&job.cancel);
        }));

        {
            let mut state = shared.state.lock().expect("scheduler mutex poisoned");
            state.active.remove(&job.id);
            state.in_flight = state.in_flight.saturating_sub(1);
            if job.cancel.is_cancelled() {
                state.cancelled += 1;
            } else {
                state.completed += 1;
            }

            if state.in_flight == 0 && state.queued_count() == 0 {
                shared.idle_cv.notify_all();
            }
            // Release backpressure slot to waiting jobs across all pools.
            for cv in &shared.pool_cvs {
                cv.notify_one();
            }
        }
    }
}
