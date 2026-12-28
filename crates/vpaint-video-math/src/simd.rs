//! Runtime-dispatched AVX2+FMA image kernels with portable scalar fallbacks.

use crate::MathError;

/// Returns `true` when the current CPU supports both AVX2 and FMA instructions.
#[inline]
pub fn avx2_fma_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// Generates a normalized symmetric 1D Gaussian kernel of odd length.
///
/// For `sigma <= 0.0` (or non-finite `sigma`), returns `[1.0]`.
pub fn gaussian_kernel_1d(sigma: f32) -> Vec<f32> {
    if !sigma.is_finite() || sigma <= 0.0 {
        return vec![1.0];
    }

    let sigma_f64 = f64::from(sigma);
    let radius = (sigma_f64 * 3.0).ceil().max(1.0) as usize;
    let len = radius * 2 + 1;
    let mut weights = vec![0.0_f64; len];
    let inv_two_sigma_sq = 0.5 / (sigma_f64 * sigma_f64);

    let mut sum = 1.0_f64;
    weights[radius] = 1.0;
    for i in 1..=radius {
        let x = i as f64;
        let w = (-x * x * inv_two_sigma_sq).exp();
        weights[radius - i] = w;
        weights[radius + i] = w;
        sum += 2.0 * w;
    }

    let inv_sum = 1.0 / sum;
    weights.into_iter().map(|w| (w * inv_sum) as f32).collect()
}

fn checked_rgba_len(width: usize, height: usize) -> Result<usize, MathError> {
    width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .ok_or(MathError::DimensionOverflow)
}

/// Applies a separable 1D Gaussian blur to an RGBA `f32` image with clamp-to-edge borders.
///
/// Performs zero heap allocations when `scratch.len() >= width * height * 4`.
pub fn separable_gaussian_blur_rgba_f32(
    src: &[f32],
    dst: &mut [f32],
    scratch: &mut [f32],
    width: usize,
    height: usize,
    kernel: &[f32],
) -> Result<(), MathError> {
    if kernel.is_empty() || kernel.len().is_multiple_of(2) {
        return Err(MathError::InvalidKernelLength(kernel.len()));
    }

    let expected = checked_rgba_len(width, height)?;
    if src.len() != expected {
        return Err(MathError::InvalidBufferLength {
            name: "src",
            expected,
            actual: src.len(),
        });
    }
    if dst.len() != expected {
        return Err(MathError::InvalidBufferLength {
            name: "dst",
            expected,
            actual: dst.len(),
        });
    }
    if scratch.len() < expected {
        return Err(MathError::InvalidBufferLength {
            name: "scratch",
            expected,
            actual: scratch.len(),
        });
    }

    if width == 0 || height == 0 {
        return Ok(());
    }

    let scratch = &mut scratch[..expected];

    #[cfg(target_arch = "x86_64")]
    if avx2_fma_available() {
        // Safety: runtime feature check verified AVX2 and FMA availability, and slice
        // lengths were validated against `width * height * 4` above.
        unsafe {
            separable_gaussian_blur_rgba_f32_avx2(src, dst, scratch, width, height, kernel);
        }
        return Ok(());
    }

    separable_gaussian_blur_rgba_f32_scalar(src, dst, scratch, width, height, kernel);
    Ok(())
}

pub(crate) fn separable_gaussian_blur_rgba_f32_scalar(
    src: &[f32],
    dst: &mut [f32],
    scratch: &mut [f32],
    width: usize,
    height: usize,
    kernel: &[f32],
) {
    let radius = (kernel.len() / 2) as isize;
    let row_floats = width * 4;
    let max_x = (width - 1) as isize;
    let max_y = (height - 1) as isize;

    // Horizontal pass: src -> scratch
    for y in 0..height {
        let row_off = y * row_floats;
        let src_row = &src[row_off..row_off + row_floats];
        let tmp_row = &mut scratch[row_off..row_off + row_floats];

        for x in 0..width {
            let mut acc = [0.0_f32; 4];
            if x as isize >= radius && (x as isize + radius) <= max_x {
                let start = (x as isize - radius) as usize;
                for (ki, &w) in kernel.iter().enumerate() {
                    let s_off = (start + ki) * 4;
                    acc[0] += src_row[s_off] * w;
                    acc[1] += src_row[s_off + 1] * w;
                    acc[2] += src_row[s_off + 2] * w;
                    acc[3] += src_row[s_off + 3] * w;
                }
            } else {
                for (ki, &w) in kernel.iter().enumerate() {
                    let sx = (x as isize + ki as isize - radius).clamp(0, max_x) as usize;
                    let s_off = sx * 4;
                    acc[0] += src_row[s_off] * w;
                    acc[1] += src_row[s_off + 1] * w;
                    acc[2] += src_row[s_off + 2] * w;
                    acc[3] += src_row[s_off + 3] * w;
                }
            }
            let d_off = x * 4;
            tmp_row[d_off..d_off + 4].copy_from_slice(&acc);
        }
    }

    // Vertical pass: scratch -> dst
    for y in 0..height {
        let dst_row = &mut dst[y * row_floats..(y + 1) * row_floats];
        if y as isize >= radius && (y as isize + radius) <= max_y {
            let start_y = (y as isize - radius) as usize;
            dst_row.fill(0.0);
            for (ki, &w) in kernel.iter().enumerate() {
                let src_row =
                    &scratch[(start_y + ki) * row_floats..(start_y + ki + 1) * row_floats];
                for (d, &s) in dst_row.iter_mut().zip(src_row.iter()) {
                    *d += s * w;
                }
            }
        } else {
            dst_row.fill(0.0);
            for (ki, &w) in kernel.iter().enumerate() {
                let sy = (y as isize + ki as isize - radius).clamp(0, max_y) as usize;
                let src_row = &scratch[sy * row_floats..(sy + 1) * row_floats];
                for (d, &s) in dst_row.iter_mut().zip(src_row.iter()) {
                    *d += s * w;
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
pub(crate) unsafe fn separable_gaussian_blur_rgba_f32_avx2(
    src: &[f32],
    dst: &mut [f32],
    scratch: &mut [f32],
    width: usize,
    height: usize,
    kernel: &[f32],
) {
    use std::arch::x86_64::*;

    let radius = (kernel.len() / 2) as isize;
    let row_floats = width * 4;
    let max_x = (width - 1) as isize;
    let max_y = (height - 1) as isize;

    // Horizontal pass: src -> scratch
    for y in 0..height {
        let row_off = y * row_floats;
        let src_row = &src[row_off..row_off + row_floats];
        let tmp_row = &mut scratch[row_off..row_off + row_floats];

        let inner_start = (radius as usize).min(width);
        let inner_end = width.saturating_sub(radius as usize);

        // Left border
        for x in 0..inner_start {
            let mut acc = [0.0_f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sx = (x as isize + ki as isize - radius).clamp(0, max_x) as usize;
                let s_off = sx * 4;
                acc[0] = src_row[s_off].mul_add(w, acc[0]);
                acc[1] = src_row[s_off + 1].mul_add(w, acc[1]);
                acc[2] = src_row[s_off + 2].mul_add(w, acc[2]);
                acc[3] = src_row[s_off + 3].mul_add(w, acc[3]);
            }
            tmp_row[x * 4..x * 4 + 4].copy_from_slice(&acc);
        }

        // Interior: 2 RGBA pixels (8 f32) at a time with AVX2+FMA
        let mut x = inner_start;
        while x + 2 <= inner_end {
            let mut acc = _mm256_setzero_ps();
            let base_x = (x as isize - radius) as usize;
            for (ki, &w) in kernel.iter().enumerate() {
                let wv = _mm256_set1_ps(w);
                let s_off = (base_x + ki) * 4;
                let sv = unsafe { _mm256_loadu_ps(src_row.as_ptr().add(s_off)) };
                acc = _mm256_fmadd_ps(sv, wv, acc);
            }
            unsafe {
                _mm256_storeu_ps(tmp_row.as_mut_ptr().add(x * 4), acc);
            }
            x += 2;
        }

        // Leftover interior single pixel
        if x < inner_end {
            let mut acc = [0.0_f32; 4];
            let base_x = (x as isize - radius) as usize;
            for (ki, &w) in kernel.iter().enumerate() {
                let s_off = (base_x + ki) * 4;
                acc[0] = src_row[s_off].mul_add(w, acc[0]);
                acc[1] = src_row[s_off + 1].mul_add(w, acc[1]);
                acc[2] = src_row[s_off + 2].mul_add(w, acc[2]);
                acc[3] = src_row[s_off + 3].mul_add(w, acc[3]);
            }
            tmp_row[x * 4..x * 4 + 4].copy_from_slice(&acc);
        }

        // Right border (avoid double-processing when width <= 2 * radius)
        let right_start = inner_end.max(inner_start);
        for x in right_start..width {
            let mut acc = [0.0_f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sx = (x as isize + ki as isize - radius).clamp(0, max_x) as usize;
                let s_off = sx * 4;
                acc[0] = src_row[s_off].mul_add(w, acc[0]);
                acc[1] = src_row[s_off + 1].mul_add(w, acc[1]);
                acc[2] = src_row[s_off + 2].mul_add(w, acc[2]);
                acc[3] = src_row[s_off + 3].mul_add(w, acc[3]);
            }
            tmp_row[x * 4..x * 4 + 4].copy_from_slice(&acc);
        }
    }

    // Vertical pass: scratch -> dst (8 floats = 2 RGBA pixels at a time)
    let simd_end = row_floats & !7;
    for y in 0..height {
        let dst_row = &mut dst[y * row_floats..(y + 1) * row_floats];
        let mut col = 0;
        while col < simd_end {
            let mut acc = _mm256_setzero_ps();
            for (ki, &w) in kernel.iter().enumerate() {
                let sy = (y as isize + ki as isize - radius).clamp(0, max_y) as usize;
                let wv = _mm256_set1_ps(w);
                let sv = unsafe { _mm256_loadu_ps(scratch.as_ptr().add(sy * row_floats + col)) };
                acc = _mm256_fmadd_ps(sv, wv, acc);
            }
            unsafe {
                _mm256_storeu_ps(dst_row.as_mut_ptr().add(col), acc);
            }
            col += 8;
        }
        // Tail (at most 1 RGBA pixel when width is odd)
        if col < row_floats {
            let mut acc = [0.0_f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sy = (y as isize + ki as isize - radius).clamp(0, max_y) as usize;
                let s_off = sy * row_floats + col;
                acc[0] = scratch[s_off].mul_add(w, acc[0]);
                acc[1] = scratch[s_off + 1].mul_add(w, acc[1]);
                acc[2] = scratch[s_off + 2].mul_add(w, acc[2]);
                acc[3] = scratch[s_off + 3].mul_add(w, acc[3]);
            }
            dst_row[col..col + 4].copy_from_slice(&acc);
        }
    }
}

/// Resizes an RGBA `f32` image using bilinear interpolation with pixel-center mapping.
pub fn bilinear_resize_rgba_f32(
    src: &[f32],
    src_w: usize,
    src_h: usize,
    dst: &mut [f32],
    dst_w: usize,
    dst_h: usize,
) -> Result<(), MathError> {
    if src_w == 0 || src_h == 0 {
        return Err(MathError::InvalidDimensions {
            width: src_w,
            height: src_h,
        });
    }
    if dst_w == 0 || dst_h == 0 {
        return Err(MathError::InvalidDimensions {
            width: dst_w,
            height: dst_h,
        });
    }

    let src_expected = checked_rgba_len(src_w, src_h)?;
    let dst_expected = checked_rgba_len(dst_w, dst_h)?;
    if src.len() != src_expected {
        return Err(MathError::InvalidBufferLength {
            name: "src",
            expected: src_expected,
            actual: src.len(),
        });
    }
    if dst.len() != dst_expected {
        return Err(MathError::InvalidBufferLength {
            name: "dst",
            expected: dst_expected,
            actual: dst.len(),
        });
    }

    #[cfg(target_arch = "x86_64")]
    if avx2_fma_available() {
        // Safety: runtime feature check verified AVX2 and FMA availability, and slice
        // lengths / non-zero dimensions were validated above.
        unsafe {
            bilinear_resize_rgba_f32_avx2(src, src_w, src_h, dst, dst_w, dst_h);
        }
        return Ok(());
    }

    bilinear_resize_rgba_f32_scalar(src, src_w, src_h, dst, dst_w, dst_h);
    Ok(())
}

pub(crate) fn bilinear_resize_rgba_f32_scalar(
    src: &[f32],
    src_w: usize,
    src_h: usize,
    dst: &mut [f32],
    dst_w: usize,
    dst_h: usize,
) {
    let scale_x = src_w as f32 / dst_w as f32;
    let scale_y = src_h as f32 / dst_h as f32;
    let max_x = (src_w - 1) as f32;
    let max_y = (src_h - 1) as f32;

    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, max_y);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f32;

        let row0 = &src[y0 * src_w * 4..(y0 + 1) * src_w * 4];
        let row1 = &src[y1 * src_w * 4..(y1 + 1) * src_w * 4];
        let dst_row = &mut dst[dy * dst_w * 4..(dy + 1) * dst_w * 4];

        for dx in 0..dst_w {
            let sx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, max_x);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f32;

            let i0 = x0 * 4;
            let i1 = x1 * 4;
            let d = dx * 4;
            for c in 0..4 {
                let p00 = row0[i0 + c];
                let p10 = row0[i1 + c];
                let p01 = row1[i0 + c];
                let p11 = row1[i1 + c];
                let top = p00 + fx * (p10 - p00);
                let bot = p01 + fx * (p11 - p01);
                dst_row[d + c] = top + fy * (bot - top);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
pub(crate) unsafe fn bilinear_resize_rgba_f32_avx2(
    src: &[f32],
    src_w: usize,
    src_h: usize,
    dst: &mut [f32],
    dst_w: usize,
    dst_h: usize,
) {
    use std::arch::x86_64::*;

    let scale_x = src_w as f32 / dst_w as f32;
    let scale_y = src_h as f32 / dst_h as f32;
    let max_x = (src_w - 1) as f32;
    let max_y = (src_h - 1) as f32;

    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, max_y);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f32;
        let fy_v = _mm256_set1_ps(fy);

        let row0 = &src[y0 * src_w * 4..(y0 + 1) * src_w * 4];
        let row1 = &src[y1 * src_w * 4..(y1 + 1) * src_w * 4];
        let dst_row = &mut dst[dy * dst_w * 4..(dy + 1) * dst_w * 4];

        let mut dx = 0;
        while dx + 2 <= dst_w {
            let sx_a = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, max_x);
            let x0_a = sx_a.floor() as usize;
            let x1_a = (x0_a + 1).min(src_w - 1);
            let fx_a = sx_a - x0_a as f32;

            let sx_b = (((dx + 1) as f32 + 0.5) * scale_x - 0.5).clamp(0.0, max_x);
            let x0_b = sx_b.floor() as usize;
            let x1_b = (x0_b + 1).min(src_w - 1);
            let fx_b = sx_b - x0_b as f32;

            let fx_v = _mm256_set_ps(fx_b, fx_b, fx_b, fx_b, fx_a, fx_a, fx_a, fx_a);

            let (p00, p10, p01, p11) = unsafe {
                let p00_a = _mm_loadu_ps(row0.as_ptr().add(x0_a * 4));
                let p00_b = _mm_loadu_ps(row0.as_ptr().add(x0_b * 4));
                let p10_a = _mm_loadu_ps(row0.as_ptr().add(x1_a * 4));
                let p10_b = _mm_loadu_ps(row0.as_ptr().add(x1_b * 4));
                let p01_a = _mm_loadu_ps(row1.as_ptr().add(x0_a * 4));
                let p01_b = _mm_loadu_ps(row1.as_ptr().add(x0_b * 4));
                let p11_a = _mm_loadu_ps(row1.as_ptr().add(x1_a * 4));
                let p11_b = _mm_loadu_ps(row1.as_ptr().add(x1_b * 4));
                (
                    _mm256_set_m128(p00_b, p00_a),
                    _mm256_set_m128(p10_b, p10_a),
                    _mm256_set_m128(p01_b, p01_a),
                    _mm256_set_m128(p11_b, p11_a),
                )
            };

            let top = _mm256_fmadd_ps(fx_v, _mm256_sub_ps(p10, p00), p00);
            let bot = _mm256_fmadd_ps(fx_v, _mm256_sub_ps(p11, p01), p01);
            let out = _mm256_fmadd_ps(fy_v, _mm256_sub_ps(bot, top), top);

            unsafe {
                _mm256_storeu_ps(dst_row.as_mut_ptr().add(dx * 4), out);
            }
            dx += 2;
        }

        if dx < dst_w {
            let sx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, max_x);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f32;
            let i0 = x0 * 4;
            let i1 = x1 * 4;
            let d = dx * 4;
            for c in 0..4 {
                let p00 = row0[i0 + c];
                let p10 = row0[i1 + c];
                let p01 = row1[i0 + c];
                let p11 = row1[i1 + c];
                let top = fx.mul_add(p10 - p00, p00);
                let bot = fx.mul_add(p11 - p01, p01);
                dst_row[d + c] = fy.mul_add(bot - top, top);
            }
        }
    }
}

/// Applies per-channel lift, gamma, and gain to RGBA `f32` pixels in place.
///
/// Uses an affine linear pass `x * gain + lift` (accelerated with AVX2+FMA on x86_64),
/// followed by a safe scalar gamma curve `v.max(0.0).powf(1.0 / gamma)` for channels where
/// `gamma != 1.0`. The alpha channel is left bit-for-bit untouched.
pub fn apply_lift_gamma_gain_rgba_f32(
    pixels: &mut [f32],
    lift: [f32; 3],
    gamma: [f32; 3],
    gain: [f32; 3],
) {
    #[cfg(target_arch = "x86_64")]
    if avx2_fma_available() {
        // Safety: runtime feature check verified AVX2 and FMA availability.
        unsafe {
            apply_lift_gamma_gain_rgba_f32_avx2(pixels, lift, gamma, gain);
        }
        return;
    }

    apply_lift_gamma_gain_rgba_f32_scalar(pixels, lift, gamma, gain);
}

pub(crate) fn apply_lift_gamma_gain_rgba_f32_scalar(
    pixels: &mut [f32],
    lift: [f32; 3],
    gamma: [f32; 3],
    gain: [f32; 3],
) {
    let apply_gamma = [gamma[0] != 1.0, gamma[1] != 1.0, gamma[2] != 1.0];
    let inv_gamma = [
        1.0 / gamma[0].max(1e-6),
        1.0 / gamma[1].max(1e-6),
        1.0 / gamma[2].max(1e-6),
    ];

    for px in pixels.as_chunks_mut::<4>().0 {
        for c in 0..3 {
            let lin = px[c] * gain[c] + lift[c];
            px[c] = if apply_gamma[c] {
                lin.max(0.0).powf(inv_gamma[c])
            } else {
                lin
            };
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
pub(crate) unsafe fn apply_lift_gamma_gain_rgba_f32_avx2(
    pixels: &mut [f32],
    lift: [f32; 3],
    gamma: [f32; 3],
    gain: [f32; 3],
) {
    use std::arch::x86_64::*;

    let apply_gamma = [gamma[0] != 1.0, gamma[1] != 1.0, gamma[2] != 1.0];
    let any_gamma = apply_gamma[0] || apply_gamma[1] || apply_gamma[2];
    let inv_gamma = [
        1.0 / gamma[0].max(1e-6),
        1.0 / gamma[1].max(1e-6),
        1.0 / gamma[2].max(1e-6),
    ];

    let gain_v = _mm256_set_ps(
        1.0, gain[2], gain[1], gain[0], 1.0, gain[2], gain[1], gain[0],
    );
    let lift_v = _mm256_set_ps(
        0.0, lift[2], lift[1], lift[0], 0.0, lift[2], lift[1], lift[0],
    );

    let full_pixels = pixels.len() / 4;
    let simd_floats = (full_pixels & !1) * 4;
    let mut i = 0;

    while i < simd_floats {
        unsafe {
            let ptr = pixels.as_mut_ptr().add(i);
            let orig = _mm256_loadu_ps(ptr);
            let res = _mm256_fmadd_ps(orig, gain_v, lift_v);
            // Preserve both alpha lanes (indices 3 and 7) bit-for-bit.
            let blended = _mm256_blend_ps(res, orig, 0b1000_1000);
            _mm256_storeu_ps(ptr, blended);
        }
        if any_gamma {
            for px_off in [i, i + 4] {
                for c in 0..3 {
                    if apply_gamma[c] {
                        pixels[px_off + c] = pixels[px_off + c].max(0.0).powf(inv_gamma[c]);
                    }
                }
            }
        }
        i += 8;
    }

    // Trailing single pixel (if pixel count is odd)
    if i + 4 <= pixels.len() {
        for c in 0..3 {
            let lin = pixels[i + c].mul_add(gain[c], lift[c]);
            pixels[i + c] = if apply_gamma[c] {
                lin.max(0.0).powf(inv_gamma[c])
            } else {
                lin
            };
        }
    }
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Applies deterministic monochrome per-pixel film grain to an RGBA `f32` image.
///
/// The noise offset for each pixel lies in `[-strength, +strength]`.
/// Alpha values are left untouched.
pub fn apply_film_grain_rgba_f32(
    pixels: &mut [f32],
    width: usize,
    height: usize,
    strength: f32,
    seed: u64,
) {
    if strength == 0.0 || width == 0 || height == 0 {
        return;
    }

    let max_pixels = pixels.len() / 4;
    let total_pixels = width.saturating_mul(height).min(max_pixels);
    const INV_24BIT: f32 = 2.0 / 16_777_215.0;

    for idx in 0..total_pixels {
        let x = (idx % width) as u64;
        let y = (idx / width) as u64;
        let h = splitmix64(
            x.wrapping_mul(0x517c_c1b7_2722_0a95) ^ y.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ seed,
        );
        let noise = ((h >> 40) as f32 * INV_24BIT - 1.0) * strength;
        let off = idx * 4;
        pixels[off] += noise;
        pixels[off + 1] += noise;
        pixels[off + 2] += noise;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_image(width: usize, height: usize) -> Vec<f32> {
        let mut img = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let fx = x as f32 / width.max(1) as f32;
                let fy = y as f32 / height.max(1) as f32;
                img.push((fx * 3.1).sin() * 0.5 + 0.5);
                img.push((fy * 2.7).cos() * 0.5 + 0.5);
                img.push(((fx + fy) * 1.9).sin() * 0.5 + 0.5);
                img.push(0.25 + 0.5 * fx);
            }
        }
        img
    }

    fn assert_slices_close(a: &[f32], b: &[f32], tol: f32) {
        assert_eq!(a.len(), b.len());
        for (i, (&va, &vb)) in a.iter().zip(b.iter()).enumerate() {
            assert!(
                (va - vb).abs() <= tol,
                "mismatch at index {i}: {va} vs {vb} (diff={})",
                (va - vb).abs()
            );
        }
    }

    #[test]
    fn gaussian_kernel_properties() {
        assert_eq!(gaussian_kernel_1d(0.0), vec![1.0]);
        assert_eq!(gaussian_kernel_1d(-2.5), vec![1.0]);
        assert_eq!(gaussian_kernel_1d(f32::NAN), vec![1.0]);
        assert_eq!(gaussian_kernel_1d(f32::INFINITY), vec![1.0]);

        for sigma in [0.5, 1.0, 2.25, 4.0] {
            let k = gaussian_kernel_1d(sigma);
            assert!(k.len() % 2 == 1);
            assert!(k.len() >= 3);
            let sum: f32 = k.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5, "sigma={sigma} sum={sum}");
            for i in 0..k.len() / 2 {
                assert_eq!(k[i], k[k.len() - 1 - i]);
            }
        }
    }

    #[test]
    fn gaussian_blur_mass_conservation_and_constant() {
        let w = 25;
        let h = 23;
        let kernel = gaussian_kernel_1d(1.8);
        let mut src = vec![0.0_f32; w * h * 4];
        let center = (h / 2 * w + w / 2) * 4;
        src[center] = 1.0;
        src[center + 1] = 2.0;
        src[center + 2] = 0.5;
        src[center + 3] = 1.0;

        let mut dst = vec![0.0_f32; w * h * 4];
        let mut scratch = vec![0.0_f32; w * h * 4];
        separable_gaussian_blur_rgba_f32(&src, &mut dst, &mut scratch, w, h, &kernel).unwrap();

        let mut sum_src = [0.0_f64; 4];
        let mut sum_dst = [0.0_f64; 4];
        for px in src.as_chunks::<4>().0 {
            for c in 0..4 {
                sum_src[c] += f64::from(px[c]);
            }
        }
        for px in dst.as_chunks::<4>().0 {
            for c in 0..4 {
                sum_dst[c] += f64::from(px[c]);
            }
        }
        for c in 0..4 {
            assert!(
                (sum_src[c] - sum_dst[c]).abs() < 1e-4,
                "channel {c}: src={} dst={}",
                sum_src[c],
                sum_dst[c]
            );
        }

        // Constant image stays constant everywhere including borders.
        let constant_src = [0.2_f32, 0.4, 0.6, 0.8].repeat(w * h);
        let mut constant_dst = vec![0.0_f32; w * h * 4];
        separable_gaussian_blur_rgba_f32(
            &constant_src,
            &mut constant_dst,
            &mut scratch,
            w,
            h,
            &kernel,
        )
        .unwrap();
        assert_slices_close(&constant_src, &constant_dst, 1e-5);
    }

    #[test]
    fn gaussian_blur_validation_errors() {
        let src = vec![0.0_f32; 4 * 4 * 4];
        let mut dst = vec![0.0_f32; 4 * 4 * 4];
        let mut scratch = vec![0.0_f32; 4 * 4 * 4];
        assert!(matches!(
            separable_gaussian_blur_rgba_f32(&src, &mut dst, &mut scratch, 4, 4, &[]),
            Err(MathError::InvalidKernelLength(0))
        ));
        assert!(matches!(
            separable_gaussian_blur_rgba_f32(&src, &mut dst, &mut scratch, 4, 4, &[0.5, 0.5]),
            Err(MathError::InvalidKernelLength(2))
        ));
        let mut short_scratch = vec![0.0_f32; 4 * 4 * 4 - 1];
        assert!(matches!(
            separable_gaussian_blur_rgba_f32(&src, &mut dst, &mut short_scratch, 4, 4, &[1.0]),
            Err(MathError::InvalidBufferLength {
                name: "scratch",
                ..
            })
        ));
        let short_src = vec![0.0_f32; 12];
        assert!(matches!(
            separable_gaussian_blur_rgba_f32(&short_src, &mut dst, &mut scratch, 4, 4, &[1.0]),
            Err(MathError::InvalidBufferLength { name: "src", .. })
        ));
    }

    #[test]
    fn gaussian_blur_scalar_and_avx2_parity() {
        let kernel = gaussian_kernel_1d(1.6);
        for (w, h) in [(1, 1), (3, 3), (7, 5), (16, 9), (21, 13)] {
            let src = make_test_image(w, h);
            let mut dst_scalar = vec![0.0_f32; w * h * 4];
            let mut scratch_scalar = vec![0.0_f32; w * h * 4];
            separable_gaussian_blur_rgba_f32_scalar(
                &src,
                &mut dst_scalar,
                &mut scratch_scalar,
                w,
                h,
                &kernel,
            );

            #[cfg(target_arch = "x86_64")]
            if avx2_fma_available() {
                let mut dst_avx2 = vec![0.0_f32; w * h * 4];
                let mut scratch_avx2 = vec![0.0_f32; w * h * 4];
                unsafe {
                    separable_gaussian_blur_rgba_f32_avx2(
                        &src,
                        &mut dst_avx2,
                        &mut scratch_avx2,
                        w,
                        h,
                        &kernel,
                    );
                }
                assert_slices_close(&dst_scalar, &dst_avx2, 1e-5);
            }
        }
    }

    #[test]
    fn bilinear_resize_center_constant_and_identity() {
        // 3x3 -> 1x1 returns exact center pixel.
        let mut src3 = vec![0.0_f32; 3 * 3 * 4];
        src3[(3 + 1) * 4..((3 + 1) * 4 + 4)].copy_from_slice(&[0.9, 0.3, 0.1, 0.7]);
        let mut dst1 = vec![0.0_f32; 4];
        bilinear_resize_rgba_f32(&src3, 3, 3, &mut dst1, 1, 1).unwrap();
        assert_slices_close(&dst1, &[0.9, 0.3, 0.1, 0.7], 1e-6);

        // 2x2 -> 1x1 returns exact average.
        let src2 = vec![
            0.0, 0.0, 0.0, 1.0, //
            1.0, 0.0, 0.5, 1.0, //
            0.0, 1.0, 0.5, 1.0, //
            1.0, 1.0, 1.0, 1.0,
        ];
        bilinear_resize_rgba_f32(&src2, 2, 2, &mut dst1, 1, 1).unwrap();
        assert_slices_close(&dst1, &[0.5, 0.5, 0.5, 1.0], 1e-6);

        // Constant preservation.
        let constant = [0.12_f32, 0.34, 0.56, 0.78].repeat(5 * 4);
        let mut resized = vec![0.0_f32; 11 * 7 * 4];
        bilinear_resize_rgba_f32(&constant, 5, 4, &mut resized, 11, 7).unwrap();
        let expected = [0.12_f32, 0.34, 0.56, 0.78].repeat(11 * 7);
        assert_slices_close(&resized, &expected, 1e-5);

        // Identity resize.
        let src = make_test_image(9, 6);
        let mut same = vec![0.0_f32; 9 * 6 * 4];
        bilinear_resize_rgba_f32(&src, 9, 6, &mut same, 9, 6).unwrap();
        assert_slices_close(&src, &same, 1e-6);

        // Zero-dimension error.
        assert!(matches!(
            bilinear_resize_rgba_f32(&[], 0, 4, &mut dst1, 1, 1),
            Err(MathError::InvalidDimensions {
                width: 0,
                height: 4
            })
        ));
    }

    #[test]
    fn bilinear_resize_scalar_and_avx2_parity() {
        for ((sw, sh), (dw, dh)) in [
            ((4, 4), (7, 5)),
            ((11, 9), (4, 3)),
            ((8, 6), (16, 12)),
            ((3, 5), (1, 1)),
        ] {
            let src = make_test_image(sw, sh);
            let mut dst_scalar = vec![0.0_f32; dw * dh * 4];
            bilinear_resize_rgba_f32_scalar(&src, sw, sh, &mut dst_scalar, dw, dh);

            #[cfg(target_arch = "x86_64")]
            if avx2_fma_available() {
                let mut dst_avx2 = vec![0.0_f32; dw * dh * 4];
                unsafe {
                    bilinear_resize_rgba_f32_avx2(&src, sw, sh, &mut dst_avx2, dw, dh);
                }
                assert_slices_close(&dst_scalar, &dst_avx2, 1e-5);
            }
        }
    }

    #[test]
    fn lift_gamma_gain_alpha_and_parity() {
        let base = make_test_image(7, 3); // 21 pixels (odd count exercises scalar tail)
        for (lift, gamma, gain) in [
            ([0.05, -0.02, 0.01], [1.0, 1.0, 1.0], [1.2, 0.9, 1.05]),
            ([0.02, 0.0, -0.05], [0.8, 1.0, 2.2], [1.1, 1.3, 0.95]),
        ] {
            let mut scalar = base.clone();
            apply_lift_gamma_gain_rgba_f32_scalar(&mut scalar, lift, gamma, gain);

            // Alpha must be bit-for-bit untouched.
            for (orig, out) in base
                .as_chunks::<4>()
                .0
                .iter()
                .zip(scalar.as_chunks::<4>().0.iter())
            {
                assert_eq!(orig[3].to_bits(), out[3].to_bits());
            }

            #[cfg(target_arch = "x86_64")]
            if avx2_fma_available() {
                let mut avx2 = base.clone();
                unsafe {
                    apply_lift_gamma_gain_rgba_f32_avx2(&mut avx2, lift, gamma, gain);
                }
                assert_slices_close(&scalar, &avx2, 1e-5);
                for (orig, out) in base
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(avx2.as_chunks::<4>().0.iter())
                {
                    assert_eq!(orig[3].to_bits(), out[3].to_bits());
                }
            }
        }

        // Preserve -0.0 alpha bit pattern through AVX2 fast path too.
        let mut neg_zero_alpha = vec![0.2, 0.3, 0.4, -0.0_f32, 0.5, 0.6, 0.7, -0.0_f32];
        apply_lift_gamma_gain_rgba_f32(&mut neg_zero_alpha, [0.1; 3], [1.0; 3], [1.5; 3]);
        assert_eq!(neg_zero_alpha[3].to_bits(), (-0.0_f32).to_bits());
        assert_eq!(neg_zero_alpha[7].to_bits(), (-0.0_f32).to_bits());
    }

    #[test]
    fn film_grain_deterministic_bounded_and_preserves_alpha() {
        let base = vec![0.5_f32; 8 * 8 * 4];
        let mut a = base.clone();
        let mut b = base.clone();
        let mut c = base.clone();
        let strength = 0.05;

        apply_film_grain_rgba_f32(&mut a, 8, 8, strength, 42);
        apply_film_grain_rgba_f32(&mut b, 8, 8, strength, 42);
        apply_film_grain_rgba_f32(&mut c, 8, 8, strength, 43);

        assert_eq!(a, b);
        assert_ne!(a, c);

        for (orig, grained) in base
            .as_chunks::<4>()
            .0
            .iter()
            .zip(a.as_chunks::<4>().0.iter())
        {
            assert_eq!(orig[3], grained[3]);
            for ch in 0..3 {
                assert!((grained[ch] - orig[ch]).abs() <= strength + 1e-6);
            }
        }

        let mut noop = base.clone();
        apply_film_grain_rgba_f32(&mut noop, 8, 8, 0.0, 99);
        assert_eq!(noop, base);
    }
}
