//! Zero-dependency multi-core parallel row/slice execution using
//! `std::thread::scope`, plus $O(W \cdot H)$ 2-pass Felzenszwalb–Huttenlocher
//! Euclidean Distance Transform (EDT) for radius-independent dilation/erosion.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;

/// Minimum total elements before dispatching to worker threads (avoids sync
/// overhead on tiny surfaces, icons, and unit tests).
const PAR_THRESHOLD: usize = 16_384;

/// Maximum total threads (1 caller + up to 31 background workers).
const MAX_THREADS: usize = 32;

/// Brief spin-wait before parking on the condvar cuts wake latency on multi-pass filters.
const SPIN_ITERS: usize = 64;

#[repr(align(64))]
struct AlignedAtomic(AtomicUsize);

#[repr(align(64))]
struct AlignedAtomicU64(AtomicU64);

thread_local! {
    /// Prevents nested parallel calls from contending on the global pool lock.
    static IN_POOL_WORKER: Cell<bool> = const { Cell::new(false) };
}

struct JobSlot {
    generation: u64,
    task_count: usize,
    workers_to_wake: usize,
    job_fn: unsafe fn(*const (), usize),
    job_data: *const (),
    panic_payload: Option<Box<dyn std::any::Any + Send>>,
}

// Safety: `job_data` only points to `Sync` closure state while `dispatch` holds
// `dispatch_lock` and blocks until every woken worker finishes the generation.
unsafe impl Send for JobSlot {}

struct PoolShared {
    state: Mutex<JobSlot>,
    wake_workers: Condvar,
    wake_caller: Condvar,
    /// Isolated on its own 64-byte cache line for low-latency worker spin-wait.
    published_gen: AlignedAtomicU64,
    /// Isolated on its own 64-byte cache line so worker `fetch_add` never
    /// invalidates the mutex/condvar line.
    next_task: AlignedAtomic,
    /// Atomic countdown so workers only lock `state` when the final worker finishes.
    remaining_workers: AlignedAtomic,
}

struct ThreadPool {
    /// Serializes top-level callers; if another thread already holds it (e.g.
    /// parallel unit tests), callers fall back cleanly to inline execution.
    dispatch_lock: Mutex<()>,
    shared: &'static PoolShared,
    num_workers: usize,
}

unsafe fn noop_job(_: *const (), _: usize) {}

impl ThreadPool {
    fn global() -> &'static Self {
        static POOL: OnceLock<ThreadPool> = OnceLock::new();
        POOL.get_or_init(|| {
            let total_threads = thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, MAX_THREADS);
            let num_workers = total_threads.saturating_sub(1);
            let shared: &'static PoolShared = Box::leak(Box::new(PoolShared {
                state: Mutex::new(JobSlot {
                    generation: 0,
                    task_count: 0,
                    workers_to_wake: 0,
                    job_fn: noop_job,
                    job_data: std::ptr::null(),
                    panic_payload: None,
                }),
                wake_workers: Condvar::new(),
                wake_caller: Condvar::new(),
                published_gen: AlignedAtomicU64(AtomicU64::new(0)),
                next_task: AlignedAtomic(AtomicUsize::new(0)),
                remaining_workers: AlignedAtomic(AtomicUsize::new(0)),
            }));
            let mut spawned = 0usize;
            for worker_idx in 0..num_workers {
                if thread::Builder::new()
                    .name(format!("vpaint-worker-{worker_idx}"))
                    .spawn(move || worker_loop(shared, worker_idx))
                    .is_ok()
                {
                    spawned += 1;
                }
            }
            ThreadPool {
                dispatch_lock: Mutex::new(()),
                shared,
                num_workers: spawned,
            }
        })
    }

    /// Execute `f(0..task_count)` across persistent worker threads + the caller
    /// using dynamic atomic work-stealing.
    fn execute<F>(&self, task_count: usize, f: &F)
    where
        F: Fn(usize) + Sync,
    {
        if task_count <= 1 || self.num_workers == 0 || IN_POOL_WORKER.with(Cell::get) {
            for idx in 0..task_count {
                f(idx);
            }
            return;
        }
        let Ok(_dispatch_guard) = self.dispatch_lock.try_lock() else {
            for idx in 0..task_count {
                f(idx);
            }
            return;
        };

        unsafe fn trampoline<F: Fn(usize) + Sync>(data: *const (), idx: usize) {
            // Safety: caller guarantees `data` points to a live `&F` for the
            // entire duration until `remaining_workers` reaches 0.
            let func = unsafe { &*data.cast::<F>() };
            func(idx);
        }

        let workers_to_wake = (task_count - 1).min(self.num_workers);
        self.shared.next_task.0.store(0, Ordering::Relaxed);
        self.shared
            .remaining_workers
            .0
            .store(workers_to_wake, Ordering::Release);
        {
            let mut slot = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            slot.task_count = task_count;
            slot.workers_to_wake = workers_to_wake;
            slot.job_fn = trampoline::<F>;
            slot.job_data = (f as *const F).cast::<()>();
            slot.panic_payload = None;
            let next_gen = slot.generation.wrapping_add(1);
            slot.generation = next_gen;
            self.shared
                .published_gen
                .0
                .store(next_gen, Ordering::Release);
            self.shared.wake_workers.notify_all();
        }

        // Wait guard guarantees all workers finish reading `f` before `execute`
        // returns, even if the caller's own work panics.
        struct WaitGuard<'a> {
            shared: &'a PoolShared,
            panic_out: &'a mut Option<Box<dyn std::any::Any + Send>>,
        }
        impl Drop for WaitGuard<'_> {
            fn drop(&mut self) {
                for _ in 0..SPIN_ITERS {
                    if self.shared.remaining_workers.0.load(Ordering::Acquire) == 0 {
                        break;
                    }
                    std::hint::spin_loop();
                }
                let mut slot = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                while self.shared.remaining_workers.0.load(Ordering::Acquire) > 0 {
                    slot = self
                        .shared
                        .wake_caller
                        .wait(slot)
                        .unwrap_or_else(|e| e.into_inner());
                }
                slot.job_data = std::ptr::null();
                slot.job_fn = noop_job;
                slot.task_count = 0;
                slot.workers_to_wake = 0;
                *self.panic_out = slot.panic_payload.take();
            }
        }

        let mut worker_panic: Option<Box<dyn std::any::Any + Send>> = None;
        let wait_guard = WaitGuard {
            shared: self.shared,
            panic_out: &mut worker_panic,
        };

        // Calling thread participates directly so we never waste a core.
        let caller_result = catch_unwind(AssertUnwindSafe(|| {
            IN_POOL_WORKER.with(|flag| flag.set(true));
            loop {
                let idx = self.shared.next_task.0.fetch_add(1, Ordering::Relaxed);
                if idx >= task_count {
                    break;
                }
                f(idx);
            }
            IN_POOL_WORKER.with(|flag| flag.set(false));
        }));
        if caller_result.is_err() {
            IN_POOL_WORKER.with(|flag| flag.set(false));
        }

        drop(wait_guard);

        if let Err(payload) = caller_result {
            resume_unwind(payload);
        }
        if let Some(payload) = worker_panic {
            resume_unwind(payload);
        }
    }
}

fn worker_loop(shared: &'static PoolShared, worker_idx: usize) {
    IN_POOL_WORKER.with(|flag| flag.set(true));
    let mut last_gen = 0u64;
    loop {
        for _ in 0..SPIN_ITERS {
            if shared.published_gen.0.load(Ordering::Acquire) != last_gen {
                break;
            }
            std::hint::spin_loop();
        }
        let (job_fn, job_data, task_count, generation) = {
            let mut slot = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            while slot.generation == last_gen || worker_idx >= slot.workers_to_wake {
                slot = shared
                    .wake_workers
                    .wait(slot)
                    .unwrap_or_else(|e| e.into_inner());
            }
            (slot.job_fn, slot.job_data, slot.task_count, slot.generation)
        };
        last_gen = generation;

        let res = catch_unwind(AssertUnwindSafe(|| {
            loop {
                let idx = shared.next_task.0.fetch_add(1, Ordering::Relaxed);
                if idx >= task_count {
                    break;
                }
                // Safety: valid until `remaining_workers` reaches 0.
                unsafe { job_fn(job_data, idx) };
            }
        }));

        if let Err(payload) = res {
            let mut slot = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if slot.panic_payload.is_none() {
                slot.panic_payload = Some(payload);
            }
        }
        if shared.remaining_workers.0.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _guard = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            shared.wake_caller.notify_one();
        }
    }
}

/// Return the number of worker threads to use for `total_items`.
#[inline]
pub fn worker_count(total_items: usize, row_count: usize) -> usize {
    if total_items < PAR_THRESHOLD || row_count < 4 {
        return 1;
    }
    (ThreadPool::global().num_workers + 1).min(row_count)
}

/// Execute `f(idx)` for every `idx in 0..count` across the persistent worker
/// pool (with dynamic work-stealing across heterogeneous tasks such as 64×64
/// brush tiles).
pub fn par_for_index<F>(count: usize, f: F)
where
    F: Fn(usize) + Sync,
{
    if count <= 1 {
        if count == 1 {
            f(0);
        }
        return;
    }
    ThreadPool::global().execute(count, &f);
}

/// Process a mutable flat `width × height` buffer in parallel row bands using
/// the persistent worker pool (zero OS thread-spawn overhead per call).
/// Calls `f(y, row_slice)` for each row `y in 0..height`.
pub fn par_rows_mut<T, F>(buf: &mut [T], width: usize, height: usize, f: F)
where
    T: Send,
    F: Fn(usize, &mut [T]) + Sync,
{
    if width == 0 || height == 0 {
        return;
    }
    let expected = width
        .checked_mul(height)
        .expect("par_rows_mut dimensions overflow");
    assert_eq!(buf.len(), expected, "par_rows_mut buffer length mismatch");
    let workers = worker_count(buf.len(), height);
    if workers <= 1 {
        for (y, row) in buf.chunks_exact_mut(width).enumerate() {
            f(y, row);
        }
        return;
    }
    // Slice into finer bands (up to 4× workers) for smooth load balancing.
    let band_count = (workers * 4).min(height);
    let rows_per_band = height.div_ceil(band_count);
    let actual_bands = height.div_ceil(rows_per_band);
    let base_ptr = buf.as_mut_ptr() as usize;
    let f_ref = &f;
    par_for_index(actual_bands, |band_idx| {
        let y_start = band_idx * rows_per_band;
        let y_end = (y_start + rows_per_band).min(height);
        let row_count = y_end - y_start;
        // Safety: each band `[y_start..y_end)` covers a disjoint sub-slice of
        // `buf`, and `par_for_index` joins all workers before returning.
        let band = unsafe {
            std::slice::from_raw_parts_mut(
                (base_ptr as *mut T).add(y_start * width),
                row_count * width,
            )
        };
        for (local_y, row) in band.chunks_exact_mut(width).enumerate() {
            f_ref(y_start + local_y, row);
        }
    });
}

/// Process a mutable slice in disjoint chunks of `chunk_len` elements (final
/// chunk may be shorter) across the persistent worker pool.
pub fn par_chunks_mut<T, F>(buf: &mut [T], chunk_len: usize, f: F)
where
    T: Send,
    F: Fn(usize, &mut [T]) + Sync,
{
    if buf.is_empty() || chunk_len == 0 {
        return;
    }
    let chunk_count = buf.len().div_ceil(chunk_len);
    let workers = worker_count(buf.len(), chunk_count);
    if workers <= 1 {
        for (idx, chunk) in buf.chunks_mut(chunk_len).enumerate() {
            f(idx, chunk);
        }
        return;
    }
    let total_len = buf.len();
    let base_ptr = buf.as_mut_ptr() as usize;
    let f_ref = &f;
    par_for_index(chunk_count, |chunk_idx| {
        let start = chunk_idx * chunk_len;
        let len = (total_len - start).min(chunk_len);
        // Safety: each chunk `[start..start + len)` is strictly disjoint, and
        // `par_for_index` joins all workers before returning.
        let slice = unsafe { std::slice::from_raw_parts_mut((base_ptr as *mut T).add(start), len) };
        f_ref(chunk_idx, slice);
    });
}

/// Exact 1D squared Euclidean distance transform (Felzenszwalb & Huttenlocher 2012)
/// in $O(n)$ time. `f` contains initial squared distances (`0.0` for feature pixels,
/// `INF` for background). Writes squared distances into `out`.
fn edt_1d(f: &[f32], out: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    const INF: f32 = 1e15;
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    let mut found_first = false;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;

    for q in 0..n {
        let fq = f[q];
        if fq >= INF {
            continue;
        }
        if !found_first {
            v[0] = q;
            z[0] = f32::NEG_INFINITY;
            z[1] = f32::INFINITY;
            k = 0;
            found_first = true;
            continue;
        }
        let mut s;
        loop {
            let vk = v[k];
            let fvk = f[vk];
            s = ((fq + (q * q) as f32) - (fvk + (vk * vk) as f32))
                / (2.0 * (q as f32 - vk as f32));
            if s > z[k] || k == 0 {
                break;
            }
            k -= 1;
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }

    if !found_first {
        out.fill(INF);
        return;
    }

    let mut k = 0usize;
    for (q, dst) in out.iter_mut().enumerate() {
        let qf = q as f32;
        while z[k + 1] < qf {
            k += 1;
        }
        let vk = v[k];
        let d = qf - vk as f32;
        *dst = d * d + f[vk];
    }
}

/// Pass 1 binary 1D squared distance transform: simple forward + backward
/// linear scan with zero scratch allocations and zero divisions.
#[inline]
fn edt_binary_row_sq(row_in: &[bool], row_out: &mut [f32]) {
    const INF: f32 = 1e15;
    let width = row_in.len();
    let mut best = INF;
    for x in 0..width {
        if row_in[x] {
            best = 0.0;
        } else if best < INF {
            best += 1.0;
        }
        row_out[x] = best;
    }
    best = INF;
    for x in (0..width).rev() {
        if row_in[x] {
            best = 0.0;
            row_out[x] = 0.0;
        } else {
            if best < INF {
                best += 1.0;
            }
            let d = row_out[x].min(best);
            row_out[x] = if d < INF { d * d } else { INF };
        }
    }
}

/// Compute exact 2D squared Euclidean distance to the nearest `true` pixel in a
/// `width × height` binary grid, in $O(W \cdot H)$ time independent of radius!
pub fn euclidean_distance_sq_2d(mask: &[bool], width: usize, height: usize) -> Vec<f32> {
    let n = width * height;
    if n == 0 {
        return Vec::new();
    }
    const INF: f32 = 1e15;
    let mut horiz = vec![INF; n];

    // Pass 1: O(W) linear binary scan along each row (zero scratch buffers).
    par_rows_mut(&mut horiz, width, height, |y, row_out| {
        let row_in = &mask[y * width..(y + 1) * width];
        edt_binary_row_sq(row_in, row_out);
    });

    // Pass 2: 1D EDT along each column (transpose-friendly column bands).
    let mut out = vec![INF; n];
    let workers = worker_count(n, width);
    if workers <= 1 {
        let mut col_in = vec![0.0_f32; height];
        let mut col_out = vec![0.0_f32; height];
        let mut v = vec![0usize; height];
        let mut z = vec![0.0_f32; height + 1];
        for x in 0..width {
            for y in 0..height {
                col_in[y] = horiz[y * width + x];
            }
            edt_1d(&col_in, &mut col_out, &mut v, &mut z);
            for y in 0..height {
                out[y * width + x] = col_out[y];
            }
        }
    } else {
        // Parallel tiled transpose: horiz -> horiz_t (reusing `out` allocation).
        const TILE: usize = 32;
        let horiz_ref = &horiz;
        let mut horiz_t = out;
        let out_t_ptr = horiz_t.as_mut_ptr() as usize;
        let col_tiles = width.div_ceil(TILE);
        par_for_index(col_tiles, |tx| {
            let x0 = tx * TILE;
            let x1 = (x0 + TILE).min(width);
            for y0 in (0..height).step_by(TILE) {
                let y1 = (y0 + TILE).min(height);
                for y in y0..y1 {
                    let row = &horiz_ref[y * width..];
                    for x in x0..x1 {
                        // Safety: each worker owns disjoint columns `x in x0..x1`.
                        unsafe {
                            *(out_t_ptr as *mut f32).add(x * height + y) = row[x];
                        }
                    }
                }
            }
        });
        // Run Pass 2 writing directly back into `horiz` (now reused as `out_t` — only 2 buffers total!).
        let band_count = (workers * 4).min(width);
        let cols_per_band = width.div_ceil(band_count);
        let horiz_t_ref = &horiz_t;
        par_chunks_mut(&mut horiz, cols_per_band * height, |band_idx, band_out| {
            let x_start = band_idx * cols_per_band;
            let mut v = vec![0usize; height];
            let mut z = vec![0.0_f32; height + 1];
            for (local_x, col_out) in band_out.chunks_exact_mut(height).enumerate() {
                let x = x_start + local_x;
                let col_in = &horiz_t_ref[x * height..(x + 1) * height];
                edt_1d(col_in, col_out, &mut v, &mut z);
            }
        });
        // Parallel tiled transpose back: horiz (out_t) -> horiz_t (final row-major out)
        let out_ptr = horiz_t.as_mut_ptr() as usize;
        let out_t_ref = &horiz;
        let row_tiles = height.div_ceil(TILE);
        par_for_index(row_tiles, |ty| {
            let y0 = ty * TILE;
            let y1 = (y0 + TILE).min(height);
            for x0 in (0..width).step_by(TILE) {
                let x1 = (x0 + TILE).min(width);
                for x in x0..x1 {
                    let col = &out_t_ref[x * height..];
                    for y in y0..y1 {
                        // Safety: each worker owns disjoint rows `y in y0..y1`.
                        unsafe {
                            *(out_ptr as *mut f32).add(y * width + x) = col[y];
                        }
                    }
                }
            }
        });
        out = horiz_t;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edt_2d_computes_exact_squared_euclidean_distances() {
        let w = 9;
        let h = 9;
        let mut mask = vec![false; w * h];
        mask[4 * w + 4] = true;
        let dist_sq = euclidean_distance_sq_2d(&mask, w, h);
        assert_eq!(dist_sq[4 * w + 4], 0.0);
        assert!((dist_sq[4 * w + 6] - 4.0).abs() < 1e-4);
        assert!((dist_sq[7 * w + 8] - 25.0).abs() < 1e-4);
    }
}
