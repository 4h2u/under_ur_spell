//! Classic photo, stylize, grading, and distortion effects.
//!
//! Covers:
//! - Sharpen / detail: [`unsharp_mask`], [`high_pass`], [`clarity`], [`dehaze`]
//! - Alpha-interior layer styles: [`inner_shadow`], [`inner_glow`]
//! - Optical / film blur & look: [`tilt_shift`], [`lens_blur`], [`channel_mixer`],
//!   [`film_grain`], [`halation`]
//! - Geometric / procedural distort: [`polar_coordinates`], [`displacement_map`]
//!
//! Every effect is deterministic, NaN-safe, and returns a byte-identical clone
//! when its identity condition holds.

use std::collections::VecDeque;

use crate::effects::{blend_amount_byte, blend_byte, gaussian_blur, luma_byte, noise_hash};
use crate::{Rgba8, Surface};

// ----------------------------------------------------------------- Constants

pub const UNSHARP_MASK_MAX_RADIUS: f32 = 64.0;
pub const UNSHARP_MASK_MAX_AMOUNT: f32 = 5.0;
pub const UNSHARP_MASK_DEFAULT_RADIUS: f32 = 2.0;
pub const UNSHARP_MASK_DEFAULT_AMOUNT: f32 = 1.2;
pub const UNSHARP_MASK_DEFAULT_THRESHOLD: u8 = 4;

pub const HIGH_PASS_MAX_RADIUS: f32 = 64.0;
pub const HIGH_PASS_MAX_STRENGTH: f32 = 4.0;
pub const HIGH_PASS_DEFAULT_RADIUS: f32 = 4.0;
pub const HIGH_PASS_DEFAULT_STRENGTH: f32 = 1.0;

pub const CLARITY_MIN_RADIUS: f32 = 1.0;
pub const CLARITY_MAX_RADIUS: f32 = 64.0;
pub const CLARITY_DEFAULT_AMOUNT: f32 = 0.45;
pub const CLARITY_DEFAULT_RADIUS: f32 = 18.0;

pub const DEHAZE_MIN_RADIUS: u32 = 4;
pub const DEHAZE_MAX_RADIUS: u32 = 48;
pub const DEHAZE_DEFAULT_AMOUNT: f32 = 0.55;
pub const DEHAZE_DEFAULT_RADIUS: u32 = 12;

pub const INNER_SHADOW_MAX_OFFSET: i32 = 128;
pub const INNER_SHADOW_MAX_RADIUS: f32 = 64.0;
pub const INNER_SHADOW_DEFAULT_OFFSET_X: i32 = 4;
pub const INNER_SHADOW_DEFAULT_OFFSET_Y: i32 = 4;
pub const INNER_SHADOW_DEFAULT_RADIUS: f32 = 8.0;
pub const INNER_SHADOW_DEFAULT_OPACITY: f32 = 0.65;
pub const INNER_SHADOW_DEFAULT_COLOR: Rgba8 = Rgba8::new(0, 0, 0, 255);

pub const INNER_GLOW_MAX_RADIUS: f32 = 64.0;
pub const INNER_GLOW_DEFAULT_RADIUS: f32 = 12.0;
pub const INNER_GLOW_DEFAULT_OPACITY: f32 = 0.75;
pub const INNER_GLOW_DEFAULT_COLOR: Rgba8 = Rgba8::new(255, 220, 120, 255);

pub const TILT_SHIFT_MAX_RADIUS: f32 = 48.0;
pub const TILT_SHIFT_DEFAULT_FOCUS_Y: f32 = 0.5;
pub const TILT_SHIFT_DEFAULT_BAND_WIDTH: f32 = 0.22;
pub const TILT_SHIFT_DEFAULT_ANGLE: f32 = 0.0;
pub const TILT_SHIFT_DEFAULT_RADIUS: f32 = 12.0;

pub const LENS_BLUR_MAX_RADIUS: f32 = 32.0;
pub const LENS_BLUR_MIN_BLADES: u32 = 5;
pub const LENS_BLUR_MAX_BLADES: u32 = 8;
pub const LENS_BLUR_MAX_HIGHLIGHT_BOOST: f32 = 2.0;
pub const LENS_BLUR_DEFAULT_RADIUS: f32 = 6.0;
pub const LENS_BLUR_DEFAULT_BLADES: u32 = 6;
pub const LENS_BLUR_DEFAULT_HIGHLIGHT_BOOST: f32 = 0.5;

pub const CHANNEL_MIXER_MIN_WEIGHT: f32 = -2.0;
pub const CHANNEL_MIXER_MAX_WEIGHT: f32 = 2.0;
pub const CHANNEL_MIXER_IDENTITY_RED: [f32; 3] = [1.0, 0.0, 0.0];
pub const CHANNEL_MIXER_IDENTITY_GREEN: [f32; 3] = [0.0, 1.0, 0.0];
pub const CHANNEL_MIXER_IDENTITY_BLUE: [f32; 3] = [0.0, 0.0, 1.0];

pub const FILM_GRAIN_MIN_SIZE: f32 = 1.0;
pub const FILM_GRAIN_MAX_SIZE: f32 = 6.0;
pub const FILM_GRAIN_DEFAULT_AMOUNT: f32 = 0.25;
pub const FILM_GRAIN_DEFAULT_SIZE: f32 = 1.8;
pub const FILM_GRAIN_DEFAULT_SEED: u32 = 1;

pub const HALATION_MIN_RADIUS: f32 = 1.0;
pub const HALATION_MAX_RADIUS: f32 = 48.0;
pub const HALATION_MAX_INTENSITY: f32 = 2.0;
pub const HALATION_DEFAULT_THRESHOLD: f32 = 0.78;
pub const HALATION_DEFAULT_RADIUS: f32 = 14.0;
pub const HALATION_DEFAULT_INTENSITY: f32 = 0.85;

pub const POLAR_COORDS_RECT_TO_POLAR: u32 = 0;
pub const POLAR_COORDS_POLAR_TO_RECT: u32 = 1;
pub const POLAR_COORDS_DEFAULT_MODE: u32 = POLAR_COORDS_RECT_TO_POLAR;
pub const POLAR_COORDS_DEFAULT_AMOUNT: f32 = 1.0;

pub const DISPLACE_MAX_SCALE: f32 = 128.0;
pub const DISPLACE_MIN_FREQ: f32 = 1.0;
pub const DISPLACE_MAX_FREQ: f32 = 64.0;
pub const DISPLACE_DEFAULT_SCALE_X: f32 = 18.0;
pub const DISPLACE_DEFAULT_SCALE_Y: f32 = 18.0;
pub const DISPLACE_DEFAULT_FREQ: f32 = 6.0;
pub const DISPLACE_DEFAULT_SEED: u32 = 1;

// ----------------------------------------------------------------- Sanitizers

fn clamp_finite(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

pub fn sanitize_unsharp_mask(radius: f32, amount: f32, threshold: u8) -> (f32, f32, u8) {
    (
        clamp_finite(radius, 0.0, UNSHARP_MASK_MAX_RADIUS, 0.0),
        clamp_finite(amount, 0.0, UNSHARP_MASK_MAX_AMOUNT, 0.0),
        threshold,
    )
}

pub fn sanitize_high_pass(radius: f32, strength: f32) -> (f32, f32) {
    (
        clamp_finite(radius, 0.0, HIGH_PASS_MAX_RADIUS, 0.0),
        clamp_finite(strength, 0.0, HIGH_PASS_MAX_STRENGTH, 0.0),
    )
}

pub fn sanitize_clarity(amount: f32, radius: f32) -> (f32, f32) {
    (
        clamp_finite(amount, -1.0, 1.0, 0.0),
        clamp_finite(
            radius,
            CLARITY_MIN_RADIUS,
            CLARITY_MAX_RADIUS,
            CLARITY_DEFAULT_RADIUS,
        ),
    )
}

pub fn sanitize_dehaze(amount: f32, radius: u32) -> (f32, u32) {
    (
        clamp_finite(amount, 0.0, 1.0, 0.0),
        radius.clamp(DEHAZE_MIN_RADIUS, DEHAZE_MAX_RADIUS),
    )
}

pub fn sanitize_inner_shadow(
    offset_x: i32,
    offset_y: i32,
    radius: f32,
    opacity: f32,
) -> (i32, i32, f32, f32) {
    (
        offset_x.clamp(-INNER_SHADOW_MAX_OFFSET, INNER_SHADOW_MAX_OFFSET),
        offset_y.clamp(-INNER_SHADOW_MAX_OFFSET, INNER_SHADOW_MAX_OFFSET),
        clamp_finite(radius, 0.0, INNER_SHADOW_MAX_RADIUS, 0.0),
        clamp_finite(opacity, 0.0, 1.0, 0.0),
    )
}

pub fn sanitize_inner_glow(radius: f32, opacity: f32) -> (f32, f32) {
    (
        clamp_finite(radius, 0.0, INNER_GLOW_MAX_RADIUS, 0.0),
        clamp_finite(opacity, 0.0, 1.0, 0.0),
    )
}

pub fn sanitize_tilt_shift(
    focus_y: f32,
    band_width: f32,
    angle_degrees: f32,
    radius: f32,
) -> (f32, f32, f32, f32) {
    (
        clamp_finite(focus_y, 0.0, 1.0, TILT_SHIFT_DEFAULT_FOCUS_Y),
        clamp_finite(band_width, 0.0, 1.0, TILT_SHIFT_DEFAULT_BAND_WIDTH),
        clamp_finite(angle_degrees, -90.0, 90.0, 0.0),
        clamp_finite(radius, 0.0, TILT_SHIFT_MAX_RADIUS, 0.0),
    )
}

pub fn sanitize_lens_blur(radius: f32, blades: u32, highlight_boost: f32) -> (f32, u32, f32) {
    (
        clamp_finite(radius, 0.0, LENS_BLUR_MAX_RADIUS, 0.0),
        blades.clamp(LENS_BLUR_MIN_BLADES, LENS_BLUR_MAX_BLADES),
        clamp_finite(highlight_boost, 0.0, LENS_BLUR_MAX_HIGHLIGHT_BOOST, 0.0),
    )
}

pub fn sanitize_channel_row(row: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    [
        clamp_finite(
            row[0],
            CHANNEL_MIXER_MIN_WEIGHT,
            CHANNEL_MIXER_MAX_WEIGHT,
            fallback[0],
        ),
        clamp_finite(
            row[1],
            CHANNEL_MIXER_MIN_WEIGHT,
            CHANNEL_MIXER_MAX_WEIGHT,
            fallback[1],
        ),
        clamp_finite(
            row[2],
            CHANNEL_MIXER_MIN_WEIGHT,
            CHANNEL_MIXER_MAX_WEIGHT,
            fallback[2],
        ),
    ]
}

pub fn channel_mixer_is_identity(
    red: [f32; 3],
    green: [f32; 3],
    blue: [f32; 3],
    monochrome: bool,
) -> bool {
    !monochrome
        && red == CHANNEL_MIXER_IDENTITY_RED
        && green == CHANNEL_MIXER_IDENTITY_GREEN
        && blue == CHANNEL_MIXER_IDENTITY_BLUE
}

pub fn sanitize_film_grain(amount: f32, size: f32) -> (f32, f32) {
    (
        clamp_finite(amount, 0.0, 1.0, 0.0),
        clamp_finite(
            size,
            FILM_GRAIN_MIN_SIZE,
            FILM_GRAIN_MAX_SIZE,
            FILM_GRAIN_DEFAULT_SIZE,
        ),
    )
}

pub fn sanitize_halation(threshold: f32, radius: f32, intensity: f32) -> (f32, f32, f32) {
    (
        clamp_finite(threshold, 0.0, 1.0, HALATION_DEFAULT_THRESHOLD),
        clamp_finite(
            radius,
            HALATION_MIN_RADIUS,
            HALATION_MAX_RADIUS,
            HALATION_DEFAULT_RADIUS,
        ),
        clamp_finite(intensity, 0.0, HALATION_MAX_INTENSITY, 0.0),
    )
}

pub fn sanitize_polar_coords(mode: u32, amount: f32) -> (u32, f32) {
    (
        mode.min(POLAR_COORDS_POLAR_TO_RECT),
        clamp_finite(amount, 0.0, 1.0, 0.0),
    )
}

pub fn sanitize_displacement_map(scale_x: f32, scale_y: f32, frequency: f32) -> (f32, f32, f32) {
    (
        clamp_finite(scale_x, -DISPLACE_MAX_SCALE, DISPLACE_MAX_SCALE, 0.0),
        clamp_finite(scale_y, -DISPLACE_MAX_SCALE, DISPLACE_MAX_SCALE, 0.0),
        clamp_finite(
            frequency,
            DISPLACE_MIN_FREQ,
            DISPLACE_MAX_FREQ,
            DISPLACE_DEFAULT_FREQ,
        ),
    )
}

// ----------------------------------------------------------------- Helpers

#[inline]
fn round_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

#[inline]
fn sample_bilinear_rgb(pixels: &[Rgba8], w: usize, h: usize, fx: f32, fy: f32) -> (u8, u8, u8) {
    let max_x = (w - 1) as f32;
    let max_y = (h - 1) as f32;
    let cx = fx.clamp(0.0, max_x);
    let cy = fy.clamp(0.0, max_y);
    let x0 = cx.floor() as usize;
    let y0 = cy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = cx - x0 as f32;
    let ty = cy - y0 as f32;
    let p00 = pixels[y0 * w + x0];
    let p10 = pixels[y0 * w + x1];
    let p01 = pixels[y1 * w + x0];
    let p11 = pixels[y1 * w + x1];
    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;
    let r = f32::from(p00.r) * w00
        + f32::from(p10.r) * w10
        + f32::from(p01.r) * w01
        + f32::from(p11.r) * w11;
    let g = f32::from(p00.g) * w00
        + f32::from(p10.g) * w10
        + f32::from(p01.g) * w01
        + f32::from(p11.g) * w11;
    let b = f32::from(p00.b) * w00
        + f32::from(p10.b) * w10
        + f32::from(p01.b) * w01
        + f32::from(p11.b) * w11;
    (round_u8(r), round_u8(g), round_u8(b))
}

#[inline]
fn hash_signed(x: i32, y: i32, seed: u32) -> f32 {
    let h = noise_hash(x as u32, y as u32, seed);
    (h as f32 / (u32::MAX as f32)) * 2.0 - 1.0
}

#[inline]
fn smooth_value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let n00 = hash_signed(x0, y0, seed);
    let n10 = hash_signed(x0.wrapping_add(1), y0, seed);
    let n01 = hash_signed(x0, y0.wrapping_add(1), seed);
    let n11 = hash_signed(x0.wrapping_add(1), y0.wrapping_add(1), seed);
    let nx0 = n00 + (n10 - n00) * sx;
    let nx1 = n01 + (n11 - n01) * sx;
    nx0 + (nx1 - nx0) * sy
}

#[inline]
fn fbm3(x: f32, y: f32, seed: u32) -> f32 {
    let a = smooth_value_noise(x, y, seed);
    let b = smooth_value_noise(x * 2.03 + 17.1, y * 2.03 - 9.4, seed.wrapping_add(1013));
    let c = smooth_value_noise(x * 4.07 - 5.3, y * 4.07 + 23.7, seed.wrapping_add(2027));
    (a * 0.57 + b * 0.29 + c * 0.14).clamp(-1.0, 1.0)
}

/// 1D sliding window minimum over `input` with half-window `radius` in O(n).
fn sliding_min_1d(input: &[f32], radius: usize, out: &mut [f32]) {
    let n = input.len();
    if n == 0 {
        return;
    }
    let mut deque: VecDeque<usize> = VecDeque::with_capacity(radius * 2 + 2);
    let initial_end = radius.min(n - 1);
    for i in 0..=initial_end {
        let val = input[i];
        while let Some(&back) = deque.back() {
            if input[back] >= val {
                deque.pop_back();
            } else {
                break;
            }
        }
        deque.push_back(i);
    }
    for (i, slot) in out.iter_mut().enumerate() {
        let right = i + radius;
        if right < n && right > initial_end {
            let val = input[right];
            while let Some(&back) = deque.back() {
                if input[back] >= val {
                    deque.pop_back();
                } else {
                    break;
                }
            }
            deque.push_back(right);
        }
        let left = i.saturating_sub(radius);
        while let Some(&front) = deque.front() {
            if front < left {
                deque.pop_front();
            } else {
                break;
            }
        }
        *slot = input[*deque.front().unwrap()];
    }
}

/// Separable 2D sliding minimum filter on a flat `w × h` f32 plane.
fn min_filter_2d(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut horiz = vec![0.0f32; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out_row = &mut horiz[y * w..(y + 1) * w];
        sliding_min_1d(row, radius, out_row);
    }
    let mut out = vec![0.0f32; w * h];
    let mut col_in = vec![0.0f32; h];
    let mut col_out = vec![0.0f32; h];
    for x in 0..w {
        for y in 0..h {
            col_in[y] = horiz[y * w + x];
        }
        sliding_min_1d(&col_in, radius, &mut col_out);
        for y in 0..h {
            out[y * w + x] = col_out[y];
        }
    }
    out
}

/// Separable 2D box blur on a flat `w × h` f32 plane in O(w * h).
fn box_blur_2d(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut horiz = vec![0.0f32; w * h];
    crate::parallel::par_rows_mut(&mut horiz, w, h, |y, dst| {
        let row = &src[y * w..(y + 1) * w];
        let mut prefix = vec![0.0f32; w + 1];
        for x in 0..w {
            prefix[x + 1] = prefix[x] + row[x];
        }
        for x in 0..w {
            let l = x.saturating_sub(radius);
            let r = (x + radius + 1).min(w);
            dst[x] = (prefix[r] - prefix[l]) / (r - l) as f32;
        }
    });
    let mut out = vec![0.0f32; w * h];
    let mut col_prefix = vec![0.0f32; h + 1];
    for x in 0..w {
        col_prefix[0] = 0.0;
        for y in 0..h {
            col_prefix[y + 1] = col_prefix[y] + horiz[y * w + x];
        }
        for y in 0..h {
            let t = y.saturating_sub(radius);
            let b = (y + radius + 1).min(h);
            out[y * w + x] = (col_prefix[b] - col_prefix[t]) / (b - t) as f32;
        }
    }
    out
}

// ----------------------------------------------------------------- Effects

/// Classic Unsharp Mask: amplifies details above `threshold` using a Gaussian
/// blur of `radius` and strength `amount`. Preserves alpha.
pub fn unsharp_mask(input: &Surface, radius: f32, amount: f32, threshold: u8) -> Surface {
    let (radius, amount, threshold) = sanitize_unsharp_mask(radius, amount, threshold);
    if radius <= 0.0 || amount <= 0.0 || input.width() == 0 || input.height() == 0 {
        return input.clone();
    }
    let blurred = gaussian_blur(input, radius);
    unsharp_mask_with_blurred(input, &blurred, amount, threshold)
}

pub fn unsharp_mask_with_blurred(
    input: &Surface,
    blurred: &Surface,
    amount: f32,
    threshold: u8,
) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let thresh = f32::from(threshold);
    let src_px = input.pixels();
    let blur_px = blurred.pixels();
    let mut out = input.clone();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let row = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let src = src_px[row + x];
            let blur = blur_px[row + x];
            let dr = f32::from(src.r) - f32::from(blur.r);
            let dg = f32::from(src.g) - f32::from(blur.g);
            let db = f32::from(src.b) - f32::from(blur.b);
            let r = if dr.abs() >= thresh {
                round_u8(f32::from(src.r) + dr * amount)
            } else {
                src.r
            };
            let g = if dg.abs() >= thresh {
                round_u8(f32::from(src.g) + dg * amount)
            } else {
                src.g
            };
            let b = if db.abs() >= thresh {
                round_u8(f32::from(src.b) + db * amount)
            } else {
                src.b
            };
            *dst = Rgba8::new(r, g, b, src.a);
        }
    });
    out
}

/// High-Pass filter centered at 50% gray (`128 + (orig - blur) * strength`),
/// ready for non-destructive sharpening via Overlay / Soft Light layers.
/// Identity when `radius == 0` or `strength == 0`. Preserves alpha.
pub fn high_pass(input: &Surface, radius: f32, strength: f32) -> Surface {
    let (radius, strength) = sanitize_high_pass(radius, strength);
    if radius <= 0.0 || strength <= 0.0 || input.width() == 0 || input.height() == 0 {
        return input.clone();
    }
    let blurred = gaussian_blur(input, radius);
    high_pass_with_blurred(input, &blurred, strength)
}

pub fn high_pass_with_blurred(input: &Surface, blurred: &Surface, strength: f32) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src_px = input.pixels();
    let blur_px = blurred.pixels();
    let mut out = input.clone();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let row = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let src = src_px[row + x];
            let blur = blur_px[row + x];
            let r = round_u8(128.0 + (f32::from(src.r) - f32::from(blur.r)) * strength);
            let g = round_u8(128.0 + (f32::from(src.g) - f32::from(blur.g)) * strength);
            let b = round_u8(128.0 + (f32::from(src.b) - f32::from(blur.b)) * strength);
            *dst = Rgba8::new(r, g, b, src.a);
        }
    });
    out
}

/// Midtone-weighted local contrast enhancement (`amount > 0`) or dreamy
/// micro-contrast softening (`amount < 0`). Preserves alpha.
pub fn clarity(input: &Surface, amount: f32, radius: f32) -> Surface {
    let (amount, radius) = sanitize_clarity(amount, radius);
    if amount == 0.0 || input.width() == 0 || input.height() == 0 {
        return input.clone();
    }
    let blurred = gaussian_blur(input, radius);
    clarity_with_blurred(input, &blurred, amount)
}

pub fn clarity_with_blurred(input: &Surface, blurred: &Surface, amount: f32) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src_px = input.pixels();
    let blur_px = blurred.pixels();
    let mut out = input.clone();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let row = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let src = src_px[row + x];
            let blur = blur_px[row + x];
            let src_luma = f32::from(luma_byte(src.r, src.g, src.b));
            let blur_luma = f32::from(luma_byte(blur.r, blur.g, blur.b));
            let norm = src_luma / 255.0;
            let mid_weight = (4.0 * norm * (1.0 - norm)).clamp(0.0, 1.0);
            let delta = (src_luma - blur_luma) * amount * 1.5 * mid_weight;
            let sat_boost = 1.0 + amount * 0.15 * mid_weight;
            let apply_ch = |c: u8| -> u8 {
                let lifted = f32::from(c) + delta;
                let mid = src_luma + delta;
                round_u8(mid + (lifted - mid) * sat_boost)
            };
            *dst = Rgba8::new(apply_ch(src.r), apply_ch(src.g), apply_ch(src.b), src.a);
        }
    });
    out
}

/// Atmospheric haze removal using the Dark Channel Prior with smoothed
/// transmission recovery. Preserves alpha.
pub fn dehaze(input: &Surface, amount: f32, radius: u32) -> Surface {
    let (amount, radius) = sanitize_dehaze(amount, radius);
    let w = input.width() as usize;
    let h = input.height() as usize;
    if amount <= 0.0 || w == 0 || h == 0 {
        return input.clone();
    }
    let n = w * h;
    let pixels = input.pixels();

    // 1. Dark channel on RGB in [0, 1].
    let inv_255 = 1.0 / 255.0;
    let mut min_rgb = vec![0.0f32; n];
    crate::parallel::par_chunks_mut(&mut min_rgb, 4096, |chunk_idx, dst| {
        let start = chunk_idx * 4096;
        let len = dst.len();
        for (slot, p) in dst.iter_mut().zip(&pixels[start..start + len]) {
            *slot = f32::from(p.r.min(p.g).min(p.b)) * inv_255;
        }
    });
    let r = (radius as usize).min(w.max(h));
    let dark = min_filter_2d(&min_rgb, w, h, r);

    // 2. Atmospheric light A from the brightest pixels in the top 0.2% of dark channel.
    let mut indices: Vec<usize> = (0..n).collect();
    let top_k = (n / 500).clamp(1, 256);
    indices.select_nth_unstable_by(n - top_k, |&a, &b| dark[a].total_cmp(&dark[b]));
    let mut atmo = [0.65f32, 0.65f32, 0.65f32];
    let mut best_luma = -1.0f32;
    for &idx in &indices[n - top_k..] {
        let p = pixels[idx];
        let l = f32::from(luma_byte(p.r, p.g, p.b));
        if l > best_luma {
            best_luma = l;
            atmo = [
                (f32::from(p.r) * inv_255).max(0.55),
                (f32::from(p.g) * inv_255).max(0.55),
                (f32::from(p.b) * inv_255).max(0.55),
            ];
        }
    }

    // 3. Normalized dark channel -> smooth transmission map t(x).
    let inv_atmo = [
        inv_255 / atmo[0],
        inv_255 / atmo[1],
        inv_255 / atmo[2],
    ];
    let mut norm_min = vec![0.0f32; n];
    crate::parallel::par_chunks_mut(&mut norm_min, 4096, |chunk_idx, dst| {
        let start = chunk_idx * 4096;
        let len = dst.len();
        for (slot, p) in dst.iter_mut().zip(&pixels[start..start + len]) {
            let nr = f32::from(p.r) * inv_atmo[0];
            let ng = f32::from(p.g) * inv_atmo[1];
            let nb = f32::from(p.b) * inv_atmo[2];
            *slot = nr.min(ng).min(nb).clamp(0.0, 1.0);
        }
    });
    let dark_norm = min_filter_2d(&norm_min, w, h, r);
    let smooth_dark = box_blur_2d(&dark_norm, w, h, r.max(2));
    let omega = amount * 0.90;

    let mut out = input.clone();
    crate::parallel::par_chunks_mut(out.pixels_mut(), 4096, |chunk_idx, dst_slice| {
        let start = chunk_idx * 4096;
        let len = dst_slice.len();
        for ((dst, &p), &sd) in dst_slice
            .iter_mut()
            .zip(&pixels[start..start + len])
            .zip(&smooth_dark[start..start + len])
        {
            let inv_t = 1.0 / (1.0 - omega * sd).clamp(0.18, 1.0);
            let nr = (((f32::from(p.r) * inv_255 - atmo[0]) * inv_t + atmo[0]).clamp(0.0, 1.0)) * 255.0;
            let ng = (((f32::from(p.g) * inv_255 - atmo[1]) * inv_t + atmo[1]).clamp(0.0, 1.0)) * 255.0;
            let nb = (((f32::from(p.b) * inv_255 - atmo[2]) * inv_t + atmo[2]).clamp(0.0, 1.0)) * 255.0;
            *dst = Rgba8::new(round_u8(nr), round_u8(ng), round_u8(nb), p.a);
        }
    });
    out
}

/// Interior shadow cast inward from transparent edges along `(offset_x, offset_y)`.
/// Preserves the original alpha silhouette.
pub fn inner_shadow(
    input: &Surface,
    offset_x: i32,
    offset_y: i32,
    radius: f32,
    opacity: f32,
    color: Rgba8,
) -> Surface {
    let (ox, oy, radius, opacity) = sanitize_inner_shadow(offset_x, offset_y, radius, opacity);
    let w = input.width() as i32;
    let h = input.height() as i32;
    if opacity <= 0.0 || color.a == 0 || w == 0 || h == 0 {
        return input.clone();
    }
    let inv_mask = inner_shadow_mask(input, ox, oy);
    let blurred = if radius > 0.0 {
        gaussian_blur(&inv_mask, radius)
    } else {
        inv_mask
    };
    inner_shadow_with_blurred(input, &blurred, opacity, color)
}

pub fn inner_shadow_mask(input: &Surface, ox: i32, oy: i32) -> Surface {
    let w = input.width() as i32;
    let h = input.height() as i32;
    let src_pixels = input.pixels();
    let mut inv_mask = Surface::transparent(input.width(), input.height());
    crate::parallel::par_rows_mut(inv_mask.pixels_mut(), w as usize, h as usize, |yu, row_out| {
        let sy = yu as i32 - oy;
        for (xu, dst) in row_out.iter_mut().enumerate() {
            let sx = xu as i32 - ox;
            let alpha = if sx >= 0 && sx < w && sy >= 0 && sy < h {
                src_pixels[(sy * w + sx) as usize].a
            } else {
                0
            };
            let inv = 255 - alpha;
            *dst = Rgba8::new(inv, inv, inv, 255);
        }
    });
    inv_mask
}

pub fn inner_shadow_with_blurred(
    input: &Surface,
    blurred: &Surface,
    opacity: f32,
    color: Rgba8,
) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let strength = opacity * (f32::from(color.a) / 255.0);
    let src_pixels = input.pixels();
    let blur_pixels = blurred.pixels();
    let mut out = input.clone();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let row = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let src = src_pixels[row + x];
            if src.a == 0 {
                continue;
            }
            let mask = blur_pixels[row + x];
            let w_blend = ((f32::from(mask.r) / 255.0) * strength).clamp(0.0, 1.0);
            let r = round_u8(f32::from(src.r) + (f32::from(color.r) - f32::from(src.r)) * w_blend);
            let g = round_u8(f32::from(src.g) + (f32::from(color.g) - f32::from(src.g)) * w_blend);
            let b = round_u8(f32::from(src.b) + (f32::from(color.b) - f32::from(src.b)) * w_blend);
            *dst = Rgba8::new(r, g, b, src.a);
        }
    });
    out
}

/// Interior glow bleeding inward from transparent edges (and canvas borders).
/// Preserves the original alpha silhouette.
pub fn inner_glow(input: &Surface, radius: f32, opacity: f32, color: Rgba8) -> Surface {
    let (radius, opacity) = sanitize_inner_glow(radius, opacity);
    let w = input.width() as usize;
    let h = input.height() as usize;
    if radius <= 0.0 || opacity <= 0.0 || color.a == 0 || w == 0 || h == 0 {
        return input.clone();
    }
    let inv_mask = inner_glow_mask(input);
    let blurred = gaussian_blur(&inv_mask, radius);
    inner_glow_with_blurred(input, &blurred, opacity, color)
}

pub fn inner_glow_mask(input: &Surface) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src_pixels = input.pixels();
    let has_transparency = src_pixels.iter().any(|p| p.a < 255);
    let mut inv_mask = Surface::transparent(input.width(), input.height());
    crate::parallel::par_rows_mut(inv_mask.pixels_mut(), w, h, |y, row_out| {
        let row = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let on_border = !has_transparency && (x == 0 || y == 0 || x + 1 == w || y + 1 == h);
            let inv = if on_border {
                255
            } else {
                255 - src_pixels[row + x].a
            };
            *dst = Rgba8::new(inv, inv, inv, 255);
        }
    });
    inv_mask
}

pub fn inner_glow_with_blurred(
    input: &Surface,
    blurred: &Surface,
    opacity: f32,
    color: Rgba8,
) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let strength = opacity * (f32::from(color.a) / 255.0);
    let src_pixels = input.pixels();
    let blur_pixels = blurred.pixels();
    let mut out = input.clone();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let row = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let src = src_pixels[row + x];
            if src.a == 0 {
                continue;
            }
            let mask = blur_pixels[row + x];
            let w_blend = ((f32::from(mask.r) / 255.0) * strength * 1.4).clamp(0.0, 1.0);
            let r = round_u8(f32::from(src.r) + (f32::from(color.r) - f32::from(src.r)) * w_blend);
            let g = round_u8(f32::from(src.g) + (f32::from(color.g) - f32::from(src.g)) * w_blend);
            let b = round_u8(f32::from(src.b) + (f32::from(color.b) - f32::from(src.b)) * w_blend);
            *dst = Rgba8::new(r, g, b, src.a);
        }
    });
    out
}

/// Tilt-Shift miniature blur: keeps a tilted band around `focus_y` sharp and
/// smoothly ramps Gaussian blur up to `radius` outside the band.
pub fn tilt_shift(
    input: &Surface,
    focus_y: f32,
    band_width: f32,
    angle_degrees: f32,
    radius: f32,
) -> Surface {
    let (focus_y, band_width, angle_degrees, radius) =
        sanitize_tilt_shift(focus_y, band_width, angle_degrees, radius);
    let w = input.width() as usize;
    let h = input.height() as usize;
    if radius <= 0.0 || w == 0 || h == 0 {
        return input.clone();
    }
    let b1 = gaussian_blur(input, radius * 0.25);
    let b2 = gaussian_blur(input, radius * 0.5);
    let b3 = gaussian_blur(input, radius * 0.75);
    let b4 = gaussian_blur(input, radius);
    tilt_shift_with_blurs(input, [&b1, &b2, &b3, &b4], focus_y, band_width, angle_degrees)
}

pub fn tilt_shift_with_blurs(
    input: &Surface,
    blurs: [&Surface; 4],
    focus_y: f32,
    band_width: f32,
    angle_degrees: f32,
) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let levels: [&[Rgba8]; 5] = [
        input.pixels(),
        blurs[0].pixels(),
        blurs[1].pixels(),
        blurs[2].pixels(),
        blurs[3].pixels(),
    ];
    let rad = angle_degrees.to_radians();
    let sin_a = rad.sin();
    let cos_a = rad.cos();
    let half_band = band_width * 0.5;
    let transition = 0.35f32;
    let wf = (w.max(1)) as f32;
    let hf = (h.max(1)) as f32;
    let src_px = input.pixels();

    let mut out = input.clone();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let ny = (y as f32 + 0.5) / hf - focus_y;
        let row = y * w;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let nx = (x as f32 + 0.5) / wf - 0.5;
            let dist = (-nx * sin_a + ny * cos_a).abs();
            let linear = ((dist - half_band) / transition).clamp(0.0, 1.0);
            let smooth = linear * linear * (3.0 - 2.0 * linear);
            let scaled = smooth * 4.0;
            let lo = (scaled.floor() as usize).min(3);
            let hi = lo + 1;
            let frac = (scaled - lo as f32).clamp(0.0, 1.0);
            let idx = row + x;
            let a = levels[lo][idx];
            let b = levels[hi][idx];
            let r = round_u8(f32::from(a.r) + (f32::from(b.r) - f32::from(a.r)) * frac);
            let g = round_u8(f32::from(a.g) + (f32::from(b.g) - f32::from(a.g)) * frac);
            let bl = round_u8(f32::from(a.b) + (f32::from(b.b) - f32::from(a.b)) * frac);
            *slot = Rgba8::new(r, g, bl, src_px[idx].a);
        }
    });
    out
}

/// Polygonal-aperture optical Lens Blur with specular bokeh highlight bloom.
pub fn lens_blur(input: &Surface, radius: f32, blades: u32, highlight_boost: f32) -> Surface {
    let (radius, blades, highlight_boost) = sanitize_lens_blur(radius, blades, highlight_boost);
    let w = input.width() as i32;
    let h = input.height() as i32;
    if radius < 0.5 || w == 0 || h == 0 {
        return input.clone();
    }
    let ri = radius.ceil() as i32;
    // Keep tap count bounded for responsive interactive previews at large radii.
    let step = if ri > 18 {
        3
    } else if ri > 9 {
        2
    } else {
        1
    };
    let n = blades as f32;
    let half_sector = std::f32::consts::PI / n;
    let cos_half = half_sector.cos();
    let mut offsets: Vec<(i32, i32)> = Vec::new();
    let mut dy = -ri;
    while dy <= ri {
        let mut dx = -ri;
        while dx <= ri {
            let fx = dx as f32;
            let fy = dy as f32;
            let dist = fx.hypot(fy);
            let inside = if dist <= 1e-4 {
                true
            } else {
                let angle = fy.atan2(fx);
                let sector = (angle.rem_euclid(2.0 * half_sector)) - half_sector;
                let max_r = radius * cos_half / sector.cos().max(1e-3);
                dist <= max_r
            };
            if inside {
                offsets.push((dx, dy));
            }
            dx += step;
        }
        dy += step;
    }
    if offsets.is_empty() {
        return input.clone();
    }

    let pixels = input.pixels();
    let weights: Vec<f32> = pixels
        .iter()
        .map(|p| {
            let l = f32::from(luma_byte(p.r, p.g, p.b)) / 255.0;
            1.0 + highlight_boost * 6.0 * l * l * l
        })
        .collect();

    let mut out = input.clone();
    let wu = w as usize;
    let hu = h as usize;
    let offsets_ref = &offsets;
    let weights_ref = &weights;
    crate::parallel::par_rows_mut(out.pixels_mut(), wu, hu, |yu, row_out| {
        let y = yu as i32;
        for (xu, slot) in row_out.iter_mut().enumerate() {
            let x = xu as i32;
            let mut sum_r = 0.0f32;
            let mut sum_g = 0.0f32;
            let mut sum_b = 0.0f32;
            let mut sum_w = 0.0f32;
            for &(ox, oy) in offsets_ref {
                let sx = (x + ox).clamp(0, w - 1);
                let sy = (y + oy).clamp(0, h - 1);
                let idx = (sy * w + sx) as usize;
                let p = pixels[idx];
                let wt = weights_ref[idx];
                sum_r += f32::from(p.r) * wt;
                sum_g += f32::from(p.g) * wt;
                sum_b += f32::from(p.b) * wt;
                sum_w += wt;
            }
            let inv = 1.0 / sum_w.max(1e-6);
            let idx = yu * wu + xu;
            *slot = Rgba8::new(
                round_u8(sum_r * inv),
                round_u8(sum_g * inv),
                round_u8(sum_b * inv),
                pixels[idx].a,
            );
        }
    });
    out
}

/// 3×3 RGB Channel Mixer with optional monochrome output (using the red row).
pub fn channel_mixer(
    input: &Surface,
    red: [f32; 3],
    green: [f32; 3],
    blue: [f32; 3],
    monochrome: bool,
) -> Surface {
    let red = sanitize_channel_row(red, CHANNEL_MIXER_IDENTITY_RED);
    let green = sanitize_channel_row(green, CHANNEL_MIXER_IDENTITY_GREEN);
    let blue = sanitize_channel_row(blue, CHANNEL_MIXER_IDENTITY_BLUE);
    if channel_mixer_is_identity(red, green, blue, monochrome) {
        return input.clone();
    }
    let mut out = input.clone();
    crate::parallel::par_chunks_mut(out.pixels_mut(), 4096, |_, slice| {
        if monochrome {
            for dst in slice {
                let v = round_u8(
                    f32::from(dst.r) * red[0]
                        + f32::from(dst.g) * red[1]
                        + f32::from(dst.b) * red[2],
                );
                *dst = Rgba8::new(v, v, v, dst.a);
            }
        } else {
            for dst in slice {
                let r = f32::from(dst.r);
                let g = f32::from(dst.g);
                let b = f32::from(dst.b);
                let nr = round_u8(r * red[0] + g * red[1] + b * red[2]);
                let ng = round_u8(r * green[0] + g * green[1] + b * green[2]);
                let nb = round_u8(r * blue[0] + g * blue[1] + b * blue[2]);
                *dst = Rgba8::new(nr, ng, nb, dst.a);
            }
        }
    });
    out
}

/// Organic film grain with controllable clump size and midtone-weighted response.
pub fn film_grain(input: &Surface, amount: f32, size: f32, seed: u32, monochrome: bool) -> Surface {
    let (amount, size) = sanitize_film_grain(amount, size);
    let w = input.width() as usize;
    let h = input.height() as usize;
    if amount <= 0.0 || w == 0 || h == 0 {
        return input.clone();
    }
    let inv_size = 1.0 / size;
    let scale = amount * 68.0;
    let seed_g = seed.wrapping_add(16_645_251);
    let seed_b = seed.wrapping_add(37_359_285);
    let mut out = input.clone();
    let pixels = input.pixels();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let ny = y as f32 * inv_size;
        let row = y * w;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let nx = x as f32 * inv_size;
            let src = pixels[row + x];
            let lum = f32::from(luma_byte(src.r, src.g, src.b)) / 255.0;
            let response = 0.25 + 0.75 * (4.0 * lum * (1.0 - lum)).clamp(0.0, 1.0);
            let amp = scale * response;
            if monochrome {
                let n = smooth_value_noise(nx, ny, seed) * amp;
                *slot = Rgba8::new(
                    round_u8(f32::from(src.r) + n),
                    round_u8(f32::from(src.g) + n),
                    round_u8(f32::from(src.b) + n),
                    src.a,
                );
            } else {
                let nr = smooth_value_noise(nx, ny, seed) * amp;
                let ng = smooth_value_noise(nx, ny, seed_g) * amp;
                let nb = smooth_value_noise(nx, ny, seed_b) * amp;
                *slot = Rgba8::new(
                    round_u8(f32::from(src.r) + nr),
                    round_u8(f32::from(src.g) + ng),
                    round_u8(f32::from(src.b) + nb),
                    src.a,
                );
            }
        }
    });
    out
}

/// Film-base red/orange halation scatter around bright highlights.
pub fn halation(input: &Surface, threshold: f32, radius: f32, intensity: f32) -> Surface {
    let (threshold, radius, intensity) = sanitize_halation(threshold, radius, intensity);
    let w = input.width();
    let h = input.height();
    if intensity <= 0.0 || w == 0 || h == 0 {
        return input.clone();
    }
    let bright = halation_bright_mask(input, threshold);
    let halo = gaussian_blur(&bright, radius);
    halation_with_blurred(input, &halo, intensity)
}

pub fn halation_bright_mask(input: &Surface, threshold: f32) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let denom = (1.0 - threshold).max(0.02);
    let src_px = input.pixels();
    let mut bright = Surface::transparent(input.width(), input.height());
    crate::parallel::par_rows_mut(bright.pixels_mut(), w, h, |y, row_out| {
        let row = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let src = src_px[row + x];
            let luma = f32::from(luma_byte(src.r, src.g, src.b)) / 255.0;
            let peak = f32::from(src.r.max(src.g).max(src.b)) / 255.0;
            let energy = ((luma * 0.5 + peak * 0.5 - threshold) / denom).clamp(0.0, 1.0);
            if energy > 0.0 {
                let e = energy * energy;
                *dst = Rgba8::new(
                    round_u8(e * 255.0),
                    round_u8(e * 0.28 * 255.0),
                    round_u8(e * 0.06 * 255.0),
                    255,
                );
            } else {
                *dst = Rgba8::new(0, 0, 0, 255);
            }
        }
    });
    bright
}

pub fn halation_with_blurred(input: &Surface, halo: &Surface, intensity: f32) -> Surface {
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src_px = input.pixels();
    let halo_px = halo.pixels();
    let mut out = input.clone();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let row = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let src = src_px[row + x];
            let glow = halo_px[row + x];
            let screen = |s: u8, g: u8| -> u8 {
                let sf = f32::from(s) / 255.0;
                let gf = (f32::from(g) / 255.0 * intensity).clamp(0.0, 1.0);
                round_u8((1.0 - (1.0 - sf) * (1.0 - gf)) * 255.0)
            };
            *dst = Rgba8::new(
                screen(src.r, glow.r),
                screen(src.g, glow.g),
                screen(src.b, glow.b),
                src.a,
            );
        }
    });
    out
}

/// Polar Coordinates warp: `mode = 0` maps Rectangular → Polar ("tiny planet"),
/// `mode = 1` maps Polar → Rectangular ("unwrap"). Preserves destination alpha.
pub fn polar_coordinates(input: &Surface, mode: u32, amount: f32) -> Surface {
    let (mode, amount) = sanitize_polar_coords(mode, amount);
    let w = input.width() as usize;
    let h = input.height() as usize;
    let blend = blend_amount_byte(amount);
    if blend == 0 || w == 0 || h == 0 {
        return input.clone();
    }
    let wf = w as f32;
    let hf = h as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let max_r = cx.min(cy).max(1.0);
    let pixels = input.pixels();
    let mut out = input.clone();

    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let fy = y as f32 + 0.5;
        let row = y * w;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let fx = x as f32 + 0.5;
            let (sx, sy) = if mode == POLAR_COORDS_RECT_TO_POLAR {
                let dx = fx - cx;
                let dy = fy - cy;
                let r = dx.hypot(dy);
                let angle =
                    (dy.atan2(dx) + std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU);
                let u = angle / std::f32::consts::TAU;
                let v = (r / max_r).clamp(0.0, 1.0);
                (u * (wf - 1.0), v * (hf - 1.0))
            } else {
                let u = fx / wf;
                let v = fy / hf;
                let angle = u * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let r = v * max_r;
                (cx + r * angle.cos() - 0.5, cy + r * angle.sin() - 0.5)
            };
            let (sr, sg, sb) = sample_bilinear_rgb(pixels, w, h, sx, sy);
            let orig = pixels[row + x];
            *slot = Rgba8::new(
                blend_byte(orig.r, sr, blend),
                blend_byte(orig.g, sg, blend),
                blend_byte(orig.b, sb, blend),
                orig.a,
            );
        }
    });
    out
}

/// Procedural multi-octave heightfield displacement along X and Y.
/// Identity when `scale_x == 0 && scale_y == 0`. Preserves destination alpha.
pub fn displacement_map(
    input: &Surface,
    scale_x: f32,
    scale_y: f32,
    frequency: f32,
    seed: u32,
) -> Surface {
    let (scale_x, scale_y, frequency) = sanitize_displacement_map(scale_x, scale_y, frequency);
    let w = input.width() as usize;
    let h = input.height() as usize;
    if (scale_x == 0.0 && scale_y == 0.0) || w == 0 || h == 0 {
        return input.clone();
    }
    let min_dim = (w.min(h).max(1)) as f32;
    let coord_scale = frequency / min_dim;
    let seed_y = seed.wrapping_add(0x9e37_79b9);
    let pixels = input.pixels();
    let mut out = input.clone();

    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let ny = y as f32 * coord_scale;
        let row = y * w;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let nx = x as f32 * coord_scale;
            let dx = fbm3(nx, ny, seed) * scale_x;
            let dy = fbm3(nx + 13.7, ny - 7.3, seed_y) * scale_y;
            let (sr, sg, sb) = sample_bilinear_rgb(pixels, w, h, x as f32 + dx, y as f32 + dy);
            *slot = Rgba8::new(sr, sg, sb, pixels[row + x].a);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point;

    fn sample_scene() -> Surface {
        let mut s = Surface::new(32, 32, Rgba8::new(90, 110, 130, 255));
        for y in 0..32 {
            for x in 0..32 {
                let r = ((x * 8).min(255)) as u8;
                let g = ((y * 8).min(255)) as u8;
                let b = (((x + y) * 4).min(255)) as u8;
                s.set(Point::new(x, y), Rgba8::new(r, g, b, 255));
            }
        }
        // Bright highlight square for halation / lens blur.
        for y in 12..18 {
            for x in 12..18 {
                s.set(Point::new(x, y), Rgba8::new(255, 252, 245, 255));
            }
        }
        s
    }

    fn sample_alpha_shape() -> Surface {
        let mut s = Surface::transparent(32, 32);
        for y in 6..26 {
            for x in 6..26 {
                s.set(Point::new(x, y), Rgba8::new(180, 190, 210, 255));
            }
        }
        s
    }

    #[test]
    fn all_thirteen_effects_respect_identity_and_produce_visible_changes() {
        let scene = sample_scene();
        let shape = sample_alpha_shape();

        // Identity checks
        assert_eq!(unsharp_mask(&scene, 2.0, 0.0, 0), scene);
        assert_eq!(high_pass(&scene, 4.0, 0.0), scene);
        assert_eq!(clarity(&scene, 0.0, 16.0), scene);
        assert_eq!(dehaze(&scene, 0.0, 8), scene);
        assert_eq!(
            inner_shadow(&shape, 4, 4, 6.0, 0.0, INNER_SHADOW_DEFAULT_COLOR),
            shape
        );
        assert_eq!(
            inner_glow(&shape, 8.0, 0.0, INNER_GLOW_DEFAULT_COLOR),
            shape
        );
        assert_eq!(tilt_shift(&scene, 0.5, 0.2, 0.0, 0.0), scene);
        assert_eq!(lens_blur(&scene, 0.0, 6, 0.5), scene);
        assert_eq!(
            channel_mixer(
                &scene,
                CHANNEL_MIXER_IDENTITY_RED,
                CHANNEL_MIXER_IDENTITY_GREEN,
                CHANNEL_MIXER_IDENTITY_BLUE,
                false
            ),
            scene
        );
        assert_eq!(film_grain(&scene, 0.0, 2.0, 1, true), scene);
        assert_eq!(halation(&scene, 0.8, 10.0, 0.0), scene);
        assert_eq!(polar_coordinates(&scene, 0, 0.0), scene);
        assert_eq!(displacement_map(&scene, 0.0, 0.0, 6.0, 1), scene);

        // Non-identity visual changes + alpha preservation
        assert_ne!(unsharp_mask(&scene, 2.0, 1.5, 2), scene);
        assert_ne!(high_pass(&scene, 4.0, 1.0), scene);
        assert_ne!(clarity(&scene, 0.6, 12.0), scene);
        assert_ne!(dehaze(&scene, 0.6, 8), scene);

        let is = inner_shadow(&shape, 4, 4, 6.0, 0.7, Rgba8::new(0, 0, 0, 255));
        assert_ne!(is, shape);
        assert_eq!(is.get(Point::new(0, 0)).unwrap().a, 0);
        assert_eq!(is.get(Point::new(16, 16)).unwrap().a, 255);

        let ig = inner_glow(&shape, 8.0, 0.8, Rgba8::new(255, 220, 100, 255));
        assert_ne!(ig, shape);
        assert_eq!(ig.get(Point::new(0, 0)).unwrap().a, 0);

        assert_ne!(tilt_shift(&scene, 0.5, 0.2, 10.0, 8.0), scene);
        assert_ne!(lens_blur(&scene, 4.0, 6, 0.8), scene);
        assert_ne!(
            channel_mixer(
                &scene,
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
                false
            ),
            scene
        );
        let mono = channel_mixer(
            &scene,
            [0.3, 0.6, 0.1],
            CHANNEL_MIXER_IDENTITY_GREEN,
            CHANNEL_MIXER_IDENTITY_BLUE,
            true,
        );
        for px in mono.pixels() {
            assert_eq!(px.r, px.g);
            assert_eq!(px.g, px.b);
        }
        assert_ne!(film_grain(&scene, 0.35, 1.5, 7, true), scene);
        assert_ne!(film_grain(&scene, 0.35, 1.5, 7, false), scene);
        assert_ne!(halation(&scene, 0.7, 8.0, 1.0), scene);
        assert_ne!(polar_coordinates(&scene, 0, 1.0), scene);
        assert_ne!(polar_coordinates(&scene, 1, 1.0), scene);
        assert_ne!(displacement_map(&scene, 12.0, 12.0, 5.0, 3), scene);
    }

    #[test]
    fn nan_parameters_sanitize_without_panicking() {
        let scene = sample_scene();
        assert_eq!(unsharp_mask(&scene, f32::NAN, f32::NAN, 0), scene);
        assert_eq!(high_pass(&scene, f32::NAN, f32::NAN), scene);
        assert_eq!(clarity(&scene, f32::NAN, f32::NAN), scene);
        assert_eq!(dehaze(&scene, f32::NAN, 0), scene);
        assert_eq!(
            inner_shadow(
                &scene,
                999,
                -999,
                f32::NAN,
                f32::NAN,
                INNER_SHADOW_DEFAULT_COLOR
            ),
            scene
        );
        assert_eq!(
            inner_glow(&scene, f32::NAN, f32::NAN, INNER_GLOW_DEFAULT_COLOR),
            scene
        );
        assert_eq!(
            tilt_shift(&scene, f32::NAN, f32::NAN, f32::NAN, f32::NAN),
            scene
        );
        assert_eq!(lens_blur(&scene, f32::NAN, 99, f32::NAN), scene);
        assert_eq!(film_grain(&scene, f32::NAN, f32::NAN, 0, true), scene);
        assert_eq!(halation(&scene, f32::NAN, f32::NAN, f32::NAN), scene);
        assert_eq!(polar_coordinates(&scene, 99, f32::NAN), scene);
        assert_eq!(
            displacement_map(&scene, f32::NAN, f32::NAN, f32::NAN, 0),
            scene
        );
    }
}
