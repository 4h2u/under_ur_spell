//! Zero-dependency multi-core parallel row/slice execution using
//! `std::thread::scope`, plus $O(W \cdot H)$ 2-pass Felzenszwalb–Huttenlocher
//! Euclidean Distance Transform (EDT) for radius-independent dilation/erosion.

use std::thread;

/// Minimum total elements before spawning worker threads (avoids thread-spawn
/// overhead on tiny surfaces, icons, and unit tests).
const PAR_THRESHOLD: usize = 16_384;

/// Return the number of worker threads to use for `total_items`.
#[inline]
pub fn worker_count(total_items: usize, row_count: usize) -> usize {
    if total_items < PAR_THRESHOLD || row_count < 4 {
        return 1;
    }
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(row_count)
        .min(16)
}

/// Process a mutable flat `width × height` buffer in parallel row bands.
/// Calls `f(y, row_slice)` for each row `y in 0..height`.
pub fn par_rows_mut<T, F>(buf: &mut [T], width: usize, height: usize, f: F)
where
    T: Send,
    F: Fn(usize, &mut [T]) + Sync,
{
    if width == 0 || height == 0 {
        return;
    }
    debug_assert_eq!(buf.len(), width * height);
    let workers = worker_count(buf.len(), height);
    if workers <= 1 {
        for (y, row) in buf.chunks_exact_mut(width).enumerate() {
            f(y, row);
        }
        return;
    }
    let rows_per_chunk = height.div_ceil(workers);
    let elems_per_chunk = rows_per_chunk * width;
    let f_ref = &f;
    thread::scope(|s| {
        for (chunk_idx, chunk) in buf.chunks_mut(elems_per_chunk).enumerate() {
            let y_start = chunk_idx * rows_per_chunk;
            s.spawn(move || {
                for (local_y, row) in chunk.chunks_exact_mut(width).enumerate() {
                    f_ref(y_start + local_y, row);
                }
            });
        }
    });
}

/// Exact 1D squared Euclidean distance transform (Felzenszwalb & Huttenlocher 2012)
/// in $O(n)$ time. `f` contains initial squared distances (`0.0` for feature pixels,
/// `INF` for background). Writes squared distances into `out`.
fn edt_1d(f: &[f32], out: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;

    for q in 1..n {
        let fq = f[q];
        let mut s;
        loop {
            let vk = v[k];
            let fvk = f[vk];
            s = ((fq + (q * q) as f32) - (fvk + (vk * vk) as f32))
                / (2.0 * (q as f32 - vk as f32));
            if s > z[k] {
                break;
            }
            if k == 0 {
                break;
            }
            k -= 1;
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }

    let mut k = 0usize;
    for (q, dst) in out.iter_mut().enumerate() {
        let qf = q as f32;
        while z[k + 1] < qf {
            k += 1;
        }
        let d = qf - v[k] as f32;
        *dst = d * d + f[v[k]];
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

    // Pass 1: 1D EDT along each row (parallelized!)
    par_rows_mut(&mut horiz, width, height, |y, row_out| {
        let row_in = &mask[y * width..(y + 1) * width];
        let mut f = vec![INF; width];
        for x in 0..width {
            if row_in[x] {
                f[x] = 0.0;
            }
        }
        let mut v = vec![0usize; width];
        let mut z = vec![0.0_f32; width + 1];
        edt_1d(&f, row_out, &mut v, &mut z);
    });

    // Pass 2: 1D EDT along each column (transpose-friendly column bands)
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
        // Transpose horiz -> horiz_t so column workers write contiguous rows!
        let mut horiz_t = vec![0.0_f32; n];
        for y in 0..height {
            let row = &horiz[y * width..(y + 1) * width];
            for x in 0..width {
                horiz_t[x * height + y] = row[x];
            }
        }
        let mut out_t = vec![0.0_f32; n];
        par_rows_mut(&mut out_t, height, width, |x, col_out| {
            let col_in = &horiz_t[x * height..(x + 1) * height];
            let mut v = vec![0usize; height];
            let mut z = vec![0.0_f32; height + 1];
            edt_1d(col_in, col_out, &mut v, &mut z);
        });
        for x in 0..width {
            let col = &out_t[x * height..(x + 1) * height];
            for y in 0..height {
                out[y * width + x] = col[y];
            }
        }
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
