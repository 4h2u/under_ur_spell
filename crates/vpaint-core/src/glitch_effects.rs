//! Deterministic still-image glitch effects.
//!
//! Every effect keeps the destination alpha byte and is a byte-identical clone
//! when its identity condition holds. Neighborhood math is integer so the WGSL
//! port can match without `pow` or a YUV roundtrip. [`pixel_sort`] is CPU-only:
//! a segmented sort is not dispatched to the GPU.

use crate::effects::{blend_amount_byte, blend_byte, luma_byte, noise_hash};
use crate::{Rgba8, Surface};

pub const HIGHLIGHT_STREAK_MAX_LENGTH: u32 = 48;
pub const HIGHLIGHT_STREAK_DEFAULT_LENGTH: u32 = 24;
pub const HIGHLIGHT_STREAK_DEFAULT_THRESHOLD: u8 = 220;
pub const HIGHLIGHT_STREAK_DEFAULT_DECAY: u8 = 220;
/// `2` walks both vertical directions. `0` is +Y, `1` is -Y, `3` is both X.
pub const HIGHLIGHT_STREAK_DEFAULT_AXIS: u32 = 2;

pub const PIXEL_SORT_DEFAULT_LO: u8 = 0;
pub const PIXEL_SORT_DEFAULT_HI: u8 = 200;
/// `1` sorts columns. `0` sorts rows.
pub const PIXEL_SORT_DEFAULT_DIRECTION: u32 = 1;
/// `1` sorts pixels at or above `hi`. `0` sorts the closed window `[lo, hi]`.
pub const PIXEL_SORT_DEFAULT_MODE: u32 = 1;
pub const PIXEL_SORT_DEFAULT_AMOUNT: f32 = 1.0;

pub const TRACKING_MIN_BAND: u32 = 4;
pub const TRACKING_MAX_BAND: u32 = 32;
pub const TRACKING_DEFAULT_BAND: u32 = 8;
pub const TRACKING_DEFAULT_CHANCE: u8 = 40;
pub const TRACKING_MAX_AMOUNT: u32 = 128;
pub const TRACKING_DEFAULT_AMOUNT: u32 = 24;
pub const TRACKING_MAX_BAR: u8 = 2;
pub const TRACKING_DEFAULT_BAR: u8 = 1;
pub const TRACKING_MAX_SKEW: u8 = 8;
pub const TRACKING_DEFAULT_SKEW: u8 = 2;
pub const TRACKING_DEFAULT_WRAP: u8 = 0;
pub const TRACKING_DEFAULT_SEED: u32 = 1;

pub const RGB_SPLIT_MAX: i32 = 32;
pub const RGB_SPLIT_DEFAULT_RX: i32 = -4;
pub const RGB_SPLIT_DEFAULT_RY: i32 = 2;
pub const RGB_SPLIT_DEFAULT_GX: i32 = 0;
pub const RGB_SPLIT_DEFAULT_GY: i32 = 0;
pub const RGB_SPLIT_DEFAULT_BX: i32 = 4;
pub const RGB_SPLIT_DEFAULT_BY: i32 = -2;

pub const CHROMA_BLEED_MAX_RADIUS: u32 = 64;
pub const CHROMA_BLEED_DEFAULT_RADIUS: u32 = 8;
pub const CHROMA_BLEED_DEFAULT_SUBSAMPLE: u8 = 0;

pub const ECHO_MAX_OFFSET: i32 = 16;
pub const ECHO_MAX_COUNT: u32 = 6;
pub const ECHO_DEFAULT_DX: i32 = 0;
pub const ECHO_DEFAULT_DY: i32 = 3;
pub const ECHO_DEFAULT_COUNT: u32 = 4;
pub const ECHO_DEFAULT_DECAY: u8 = 180;

pub const EDGE_DISPLACE_MAX_AMOUNT: u32 = 16;
pub const EDGE_DISPLACE_DEFAULT_AMOUNT: u32 = 6;
pub const EDGE_DISPLACE_DEFAULT_THRESHOLD: u8 = 24;
pub const EDGE_DISPLACE_MAX_SHIFT: u32 = 16;
pub const EDGE_DISPLACE_DEFAULT_SHIFT: u32 = 8;
/// `2` shifts vertically only. `0` follows the gradient, `1` is horizontal.
pub const EDGE_DISPLACE_DEFAULT_AXIS: u32 = 2;

pub const MACROBLOCK_MIN_CELL: u32 = 4;
pub const MACROBLOCK_MAX_CELL: u32 = 16;
pub const MACROBLOCK_DEFAULT_CELL: u32 = 8;
pub const MACROBLOCK_DEFAULT_CHANCE: u8 = 24;
pub const MACROBLOCK_MAX_AMOUNT: u32 = 8;
pub const MACROBLOCK_DEFAULT_AMOUNT: u32 = 2;
pub const MACROBLOCK_DEFAULT_SEED: u32 = 1;

pub const BITCRUSH_MAX_SHIFT: u8 = 6;
pub const BITCRUSH_DEFAULT_SHIFT_R: u8 = 2;
pub const BITCRUSH_DEFAULT_SHIFT_G: u8 = 1;
pub const BITCRUSH_DEFAULT_SHIFT_B: u8 = 0;
pub const BITCRUSH_DEFAULT_MASK: u8 = 15;
pub const BITCRUSH_DEFAULT_XOR_X: u8 = 1;
pub const BITCRUSH_DEFAULT_XOR_Y: u8 = 0;
pub const BITCRUSH_DEFAULT_AMOUNT: f32 = 0.65;

pub const DROPOUT_DEFAULT_CHANCE: u8 = 18;
pub const DROPOUT_MAX_BARS: u8 = 3;
pub const DROPOUT_DEFAULT_BARS: u8 = 1;
pub const DROPOUT_MAX_WIDTH: u32 = 256;
pub const DROPOUT_DEFAULT_WIDTH: u32 = 48;
/// `3` repeats the bar start pixel. `0` black, `1` white, `2` invert.
pub const DROPOUT_DEFAULT_MODE: u32 = 3;
pub const DROPOUT_DEFAULT_SEED: u32 = 1;

pub const CYBERPSYCHOSIS_MIN_BLOCK: u32 = 2;
pub const CYBERPSYCHOSIS_MAX_BLOCK: u32 = 64;
pub const CYBERPSYCHOSIS_DEFAULT_BLOCK: u32 = 14;
/// `0`: Center (Radius), `1`: Left, `2`: Right, `3`: Top, `4`: Bottom,
/// `5`: Edges (Border), `6`: Diagonal.
pub const CYBERPSYCHOSIS_DEFAULT_ORIGIN: u32 = 0;
pub const CYBERPSYCHOSIS_MAX_ORIGIN: u32 = 6;
/// `0`: Radial Burst, `1`: Random Scatter, `2`: Directional Stream,
/// `3`: Spiral Vortex, `4`: Horizontal Tear.
pub const CYBERPSYCHOSIS_DEFAULT_SPREAD_MODE: u32 = 0;
pub const CYBERPSYCHOSIS_MAX_SPREAD_MODE: u32 = 4;
pub const CYBERPSYCHOSIS_DEFAULT_ORIGIN_X: f32 = 0.5;
pub const CYBERPSYCHOSIS_DEFAULT_ORIGIN_Y: f32 = 0.5;
pub const CYBERPSYCHOSIS_DEFAULT_RADIUS: f32 = 0.30;
pub const CYBERPSYCHOSIS_DEFAULT_SPREAD: f32 = 0.34;
pub const CYBERPSYCHOSIS_DEFAULT_DENSITY: f32 = 0.88;
pub const CYBERPSYCHOSIS_DEFAULT_HUE_SHIFT: f32 = 0.0;
pub const CYBERPSYCHOSIS_DEFAULT_HUE_JITTER: f32 = 0.0;
pub const CYBERPSYCHOSIS_DEFAULT_SEED: u32 = 1;

pub fn sanitize_cyberpsychosis_origin(value: u32) -> u32 {
    value.min(CYBERPSYCHOSIS_MAX_ORIGIN)
}

pub fn sanitize_cyberpsychosis_spread_mode(value: u32) -> u32 {
    value.min(CYBERPSYCHOSIS_MAX_SPREAD_MODE)
}

pub fn sanitize_cyberpsychosis_block(value: u32) -> u32 {
    value.clamp(CYBERPSYCHOSIS_MIN_BLOCK, CYBERPSYCHOSIS_MAX_BLOCK)
}

pub fn sanitize_cyberpsychosis_unit(value: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        default
    }
}

pub fn sanitize_cyberpsychosis_hue(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-180.0, 180.0)
    } else {
        0.0
    }
}

pub fn sanitize_highlight_length(value: u32) -> u32 {
    value.min(HIGHLIGHT_STREAK_MAX_LENGTH)
}

pub fn sanitize_highlight_axis(value: u32) -> u32 {
    value.min(3)
}

pub fn sanitize_pixel_sort_direction(value: u32) -> u32 {
    u32::from(value != 0)
}

pub fn sanitize_pixel_sort_mode(value: u32) -> u32 {
    u32::from(value != 0)
}

pub fn sanitize_pixel_sort_window(lo: u8, hi: u8) -> (u8, u8) {
    if lo <= hi { (lo, hi) } else { (hi, lo) }
}

pub fn sanitize_tracking_band(value: u32) -> u32 {
    value.clamp(TRACKING_MIN_BAND, TRACKING_MAX_BAND)
}

pub fn sanitize_tracking_amount(value: u32) -> u32 {
    value.min(TRACKING_MAX_AMOUNT)
}

pub fn sanitize_tracking_bar(value: u8) -> u8 {
    value.min(TRACKING_MAX_BAR)
}

pub fn sanitize_tracking_skew(value: u8) -> u8 {
    value.min(TRACKING_MAX_SKEW)
}

pub fn sanitize_tracking_wrap(value: u8) -> u8 {
    u32::from(value != 0) as u8
}

pub fn sanitize_rgb_split(value: i32) -> i32 {
    value.clamp(-RGB_SPLIT_MAX, RGB_SPLIT_MAX)
}

pub fn sanitize_chroma_radius(value: u32) -> u32 {
    value.min(CHROMA_BLEED_MAX_RADIUS)
}

pub fn sanitize_chroma_subsample(value: u8) -> u8 {
    u32::from(value != 0) as u8
}

pub fn sanitize_echo_offset(value: i32) -> i32 {
    value.clamp(-ECHO_MAX_OFFSET, ECHO_MAX_OFFSET)
}

pub fn sanitize_echo_count(value: u32) -> u32 {
    value.min(ECHO_MAX_COUNT)
}

pub fn sanitize_edge_amount(value: u32) -> u32 {
    value.min(EDGE_DISPLACE_MAX_AMOUNT)
}

pub fn sanitize_edge_shift(value: u32) -> u32 {
    value.min(EDGE_DISPLACE_MAX_SHIFT)
}

pub fn sanitize_edge_axis(value: u32) -> u32 {
    value.min(2)
}

pub fn sanitize_macro_cell(value: u32) -> u32 {
    value.clamp(MACROBLOCK_MIN_CELL, MACROBLOCK_MAX_CELL)
}

pub fn sanitize_macro_amount(value: u32) -> u32 {
    value.min(MACROBLOCK_MAX_AMOUNT)
}

pub fn sanitize_bit_shift(value: u8) -> u8 {
    value.min(BITCRUSH_MAX_SHIFT)
}

pub fn sanitize_dropout_bars(value: u8) -> u8 {
    value.clamp(1, DROPOUT_MAX_BARS)
}

pub fn sanitize_dropout_width(value: u32) -> u32 {
    value.clamp(1, DROPOUT_MAX_WIDTH)
}

pub fn sanitize_dropout_mode(value: u32) -> u32 {
    value.min(3)
}

pub fn sanitize_dropout_axis(value: u32) -> u32 {
    value.min(1)
}

fn clamp_index(index: i32, len: u32) -> usize {
    if len == 0 {
        return 0;
    }
    index.clamp(0, len as i32 - 1) as usize
}

fn wrap_index(index: i32, len: u32) -> usize {
    if len == 0 {
        return 0;
    }
    let size = len as i32;
    let mut wrapped = index % size;
    if wrapped < 0 {
        wrapped += size;
    }
    wrapped as usize
}

fn sample(src: &[Rgba8], width: u32, height: u32, x: i32, y: i32) -> Rgba8 {
    src[clamp_index(y, height) * width as usize + clamp_index(x, width)]
}

fn sample_x(src: &[Rgba8], width: u32, y: u32, x: i32, wrap: bool) -> Rgba8 {
    let index = if wrap {
        wrap_index(x, width)
    } else {
        clamp_index(x, width)
    };
    src[y as usize * width as usize + index]
}

fn put_rgb(dst: &mut Rgba8, rgb: [u8; 3]) {
    dst.r = rgb[0];
    dst.g = rgb[1];
    dst.b = rgb[2];
}

/// Integer screen of `sample` scaled by `weight` onto `base`. Weight `0` is `base`.
pub fn screen_byte(base: u8, sample: u8, weight: u8) -> u8 {
    let scaled = u32::from(sample) * u32::from(weight) / 255;
    (255 - (255 - u32::from(base)) * (255 - scaled) / 255) as u8
}

fn next_weight(weight: u32, decay: u8) -> u32 {
    weight * u32::from(decay) / 255
}

fn screen_rgb(acc: [u8; 3], sample: Rgba8, weight: u8) -> [u8; 3] {
    [
        screen_byte(acc[0], sample.r, weight),
        screen_byte(acc[1], sample.g, weight),
        screen_byte(acc[2], sample.b, weight),
    ]
}

fn walk_streak(
    src: &[Rgba8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    step_x: i32,
    step_y: i32,
    length: u32,
    threshold: u8,
    decay: u8,
    mut acc: [u8; 3],
) -> [u8; 3] {
    let mut weight = 255u32;
    for step in 1..=length {
        weight = next_weight(weight, decay);
        let sample = sample(
            src,
            width,
            height,
            x + step_x * step as i32,
            y + step_y * step as i32,
        );
        if luma_byte(sample.r, sample.g, sample.b) < threshold {
            break;
        }
        acc = screen_rgb(acc, sample, weight as u8);
    }
    acc
}

/// Screen clipped highlights along an axis. `length == 0` or `decay == 0` clones.
pub fn highlight_streak(
    input: &Surface,
    length: u32,
    threshold: u8,
    decay: u8,
    axis: u32,
) -> Surface {
    let length = sanitize_highlight_length(length);
    let axis = sanitize_highlight_axis(axis);
    let mut out = input.clone();
    if length == 0 || decay == 0 || input.is_empty() {
        return out;
    }
    let width = input.width();
    let height = input.height();
    let w = width as usize;
    let h = height as usize;
    let src = input.pixels();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let yi = y as i32;
        let row_off = y * w;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let pixel = src[row_off + x];
            let mut acc = [pixel.r, pixel.g, pixel.b];
            let xi = x as i32;
            if axis == 0 || axis == 2 {
                acc = walk_streak(
                    src, width, height, xi, yi, 0, 1, length, threshold, decay, acc,
                );
            }
            if axis == 1 || axis == 2 {
                acc = walk_streak(
                    src, width, height, xi, yi, 0, -1, length, threshold, decay, acc,
                );
            }
            if axis == 3 {
                acc = walk_streak(
                    src, width, height, xi, yi, 1, 0, length, threshold, decay, acc,
                );
                acc = walk_streak(
                    src, width, height, xi, yi, -1, 0, length, threshold, decay, acc,
                );
            }
            put_rgb(dst, acc);
        }
    });
    out
}

fn in_sort_window(luma: u8, lo: u8, hi: u8, mode: u32) -> bool {
    if mode == 0 {
        luma >= lo && luma <= hi
    } else {
        luma >= hi
    }
}

fn sort_less(src: &[Rgba8], a: usize, b: usize) -> std::cmp::Ordering {
    let pa = src[a];
    let pb = src[b];
    let la = luma_byte(pa.r, pa.g, pa.b);
    let lb = luma_byte(pb.r, pb.g, pb.b);
    la.cmp(&lb)
        .then(pa.r.cmp(&pb.r))
        .then(pa.g.cmp(&pb.g))
        .then(pa.b.cmp(&pb.b))
        .then(a.cmp(&b))
}

fn write_sorted_run(
    src: &[Rgba8],
    out: &mut [Rgba8],
    order: &[usize],
    destinations: &[usize],
    amount: u8,
) {
    for (slot, &src_index) in order.iter().enumerate() {
        let dst_index = destinations[slot];
        let sample = src[src_index];
        let dest = src[dst_index];
        out[dst_index] = Rgba8::new(
            blend_byte(dest.r, sample.r, amount),
            blend_byte(dest.g, sample.g, amount),
            blend_byte(dest.b, sample.b, amount),
            dest.a,
        );
    }
}

/// Sort luma runs along rows or columns. `amount == 0` clones. CPU-only.
pub fn pixel_sort(
    input: &Surface,
    lo: u8,
    hi: u8,
    direction: u32,
    mode: u32,
    amount: f32,
) -> Surface {
    let (lo, hi) = sanitize_pixel_sort_window(lo, hi);
    let direction = sanitize_pixel_sort_direction(direction);
    let mode = sanitize_pixel_sort_mode(mode);
    let amount = blend_amount_byte(amount);
    let mut out = input.clone();
    if amount == 0 || input.is_empty() {
        return out;
    }
    let width = input.width();
    let height = input.height();
    let src = input.pixels();
    if direction == 0 {
        let w = width as usize;
        let h = height as usize;
        let workers = crate::parallel::worker_count(w * h, h);
        let rows_per_band = if workers <= 1 {
            h
        } else {
            h.div_ceil((workers * 4).min(h))
        };
        crate::parallel::par_chunks_mut(out.pixels_mut(), rows_per_band * w, |band_idx, band_out| {
            let y_start = band_idx * rows_per_band;
            let mut run: Vec<(u8, u8, u8, u8, usize)> = Vec::new();
            for (local_y, row_out) in band_out.chunks_exact_mut(w).enumerate() {
                let y = y_start + local_y;
                let src_row = &src[y * w..(y + 1) * w];
                let mut x = 0usize;
                while x < w {
                    let p = src_row[x];
                    let l = luma_byte(p.r, p.g, p.b);
                    if !in_sort_window(l, lo, hi, mode) {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    run.clear();
                    while x < w {
                        let q = src_row[x];
                        let ql = luma_byte(q.r, q.g, q.b);
                        if !in_sort_window(ql, lo, hi, mode) {
                            break;
                        }
                        run.push((ql, q.r, q.g, q.b, x));
                        x += 1;
                    }
                    if x - start < 2 {
                        continue;
                    }
                    run.sort_unstable();
                    for (offset, &(_, sr, sg, sb, _)) in run.iter().enumerate() {
                        let dst_x = start + offset;
                        let dest = src_row[dst_x];
                        row_out[dst_x] = Rgba8::new(
                            blend_byte(dest.r, sr, amount),
                            blend_byte(dest.g, sg, amount),
                            blend_byte(dest.b, sb, amount),
                            dest.a,
                        );
                    }
                }
            }
        });
    } else {
        let mut run = Vec::new();
        let mut destinations = Vec::new();
        for x in 0..width {
            let mut y = 0u32;
            while y < height {
                let index = y as usize * width as usize + x as usize;
                if !in_sort_window(
                    luma_byte(src[index].r, src[index].g, src[index].b),
                    lo,
                    hi,
                    mode,
                ) {
                    y += 1;
                    continue;
                }
                let start = y;
                while y < height {
                    let cursor = y as usize * width as usize + x as usize;
                    if !in_sort_window(
                        luma_byte(src[cursor].r, src[cursor].g, src[cursor].b),
                        lo,
                        hi,
                        mode,
                    ) {
                        break;
                    }
                    y += 1;
                }
                if y - start < 2 {
                    continue;
                }
                run.clear();
                destinations.clear();
                for slot in start..y {
                    let index = slot as usize * width as usize + x as usize;
                    run.push(index);
                    destinations.push(index);
                }
                run.sort_by(|&a, &b| sort_less(src, a, b));
                write_sorted_run(src, out.pixels_mut(), &run, &destinations, amount);
            }
        }
    }
    out
}

/// Sparse horizontal tears. `chance == 0` clones. Active bands shift, then an
/// optional head-switch bar repeats or inverts.
pub fn tracking_tear(
    input: &Surface,
    band: u32,
    chance: u8,
    amount: u32,
    bar: u8,
    skew: u8,
    wrap: u8,
    seed: u32,
) -> Surface {
    let band = sanitize_tracking_band(band);
    let amount = sanitize_tracking_amount(amount);
    let bar = sanitize_tracking_bar(bar);
    let skew = i32::from(sanitize_tracking_skew(skew));
    let wrap = sanitize_tracking_wrap(wrap) != 0;
    let mut out = input.clone();
    if chance == 0 || input.is_empty() {
        return out;
    }
    let width = input.width();
    let height = input.height();
    let src = input.pixels();
    for y in 0..height {
        let band_index = y / band;
        let gate = noise_hash(band_index, 0, seed);
        if (gate % 256) as u8 >= chance {
            continue;
        }
        let span = amount * 2 + 1;
        let shift_hash = noise_hash(band_index, 1, seed);
        let shift = (shift_hash % span) as i32 - amount as i32;
        let hold_x = noise_hash(band_index, 2, seed) % width.max(1);
        let invert_bar = noise_hash(band_index, 3, seed) % 2 == 1;
        let local = y % band;
        let is_bar = bar > 0 && local >= band - u32::from(bar);
        let row = y as usize * width as usize;
        let dst_row = &mut out.pixels_mut()[row..row + width as usize];
        for (x, dst) in dst_row.iter_mut().enumerate() {
            let shifted = x as i32 + shift;
            let rgb = if is_bar {
                if invert_bar {
                    let sample = sample_x(src, width, y, shifted, wrap);
                    [255 - sample.r, 255 - sample.g, 255 - sample.b]
                } else {
                    let sample = sample_x(src, width, y, hold_x as i32, wrap);
                    [sample.r, sample.g, sample.b]
                }
            } else {
                let green = sample_x(src, width, y, shifted, wrap);
                let red = sample_x(src, width, y, shifted - skew, wrap);
                let blue = sample_x(src, width, y, shifted + skew, wrap);
                [red.r, green.g, blue.b]
            };
            put_rgb(dst, rgb);
        }
    }
    out
}

/// Independent per-channel integer offsets. All zeros clones.
pub fn rgb_split(input: &Surface, rx: i32, ry: i32, gx: i32, gy: i32, bx: i32, by: i32) -> Surface {
    let rx = sanitize_rgb_split(rx);
    let ry = sanitize_rgb_split(ry);
    let gx = sanitize_rgb_split(gx);
    let gy = sanitize_rgb_split(gy);
    let bx = sanitize_rgb_split(bx);
    let by = sanitize_rgb_split(by);
    let mut out = input.clone();
    if input.is_empty() || (rx == 0 && ry == 0 && gx == 0 && gy == 0 && bx == 0 && by == 0) {
        return out;
    }
    let width = input.width();
    let height = input.height();
    let w = width as usize;
    let h = height as usize;
    let src = input.pixels();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let yi = y as i32;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let xi = x as i32;
            let red = sample(src, width, height, xi + rx, yi + ry);
            let green = sample(src, width, height, xi + gx, yi + gy);
            let blue = sample(src, width, height, xi + bx, yi + by);
            put_rgb(dst, [red.r, green.g, blue.b]);
        }
    });
    out
}

fn restore_luma(src: Rgba8, blurred: [u8; 3]) -> [u8; 3] {
    let delta = i32::from(luma_byte(src.r, src.g, src.b))
        - i32::from(luma_byte(blurred[0], blurred[1], blurred[2]));
    [
        (i32::from(blurred[0]) + delta).clamp(0, 255) as u8,
        (i32::from(blurred[1]) + delta).clamp(0, 255) as u8,
        (i32::from(blurred[2]) + delta).clamp(0, 255) as u8,
    ]
}

/// Horizontal chroma smear with luma restored. `radius == 0` and `subsample == 0`
/// clones, with no colour roundtrip. When `subsample != 0`, chroma is quantized
/// into discrete horizontal blocks of width `max(radius, 2)` (2-pixel 4:2:2 pairs
/// at radius 0..=2, scaling up to chunky chroma macroblocks at larger radii) while
/// keeping luma pixel-sharp (identical to the GPU shader).
/// A uniform image stays byte-identical.
pub fn chroma_bleed(input: &Surface, radius: u32, subsample: u8) -> Surface {
    let radius = sanitize_chroma_radius(radius);
    let subsample = sanitize_chroma_subsample(subsample);
    let mut out = input.clone();
    if input.is_empty() || (radius == 0 && subsample == 0) {
        return out;
    }
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src = input.pixels();
    let max_x = (w - 1) as i32;
    let span = radius as i32;
    let blocky = subsample != 0;

    let workers = crate::parallel::worker_count(w * h, h);
    let rows_per_band = if workers <= 1 {
        h
    } else {
        h.div_ceil((workers * 4).min(h))
    };
    crate::parallel::par_chunks_mut(out.pixels_mut(), rows_per_band * w, |band_idx, band_out| {
        let y_start = band_idx * rows_per_band;
        let mut pref_r = vec![0u32; w + 1];
        let mut pref_g = vec![0u32; w + 1];
        let mut pref_b = vec![0u32; w + 1];
        for (local_y, row_out) in band_out.chunks_exact_mut(w).enumerate() {
            let y = y_start + local_y;
            let src_row = &src[y * w..(y + 1) * w];
            for (x, p) in src_row.iter().enumerate() {
                pref_r[x + 1] = pref_r[x] + u32::from(p.r);
                pref_g[x + 1] = pref_g[x] + u32::from(p.g);
                pref_b[x + 1] = pref_b[x] + u32::from(p.b);
            }
            let first = src_row[0];
            let last = src_row[w - 1];
            let (r0, g0, b0) = (u32::from(first.r), u32::from(first.g), u32::from(first.b));
            let (r1, g1, b1) = (u32::from(last.r), u32::from(last.g), u32::from(last.b));

            for (x, dst) in row_out.iter_mut().enumerate() {
                let xi = x as i32;
                let (lo, hi) = if blocky {
                    let block = span.max(2);
                    let x0 = (xi / block) * block;
                    let x1 = (x0 + block - 1).min(max_x);
                    (x0, x1)
                } else {
                    (xi - span, xi + span)
                };
                let pad_l = (-lo).max(0) as u32;
                let pad_r = (hi - max_x).max(0) as u32;
                let clo = lo.clamp(0, max_x) as usize;
                let chi = hi.clamp(0, max_x) as usize;
                let count = (hi - lo + 1) as u32;
                let sr = (pref_r[chi + 1] - pref_r[clo]) + pad_l * r0 + pad_r * r1;
                let sg = (pref_g[chi + 1] - pref_g[clo]) + pad_l * g0 + pad_r * g1;
                let sb = (pref_b[chi + 1] - pref_b[clo]) + pad_l * b0 + pad_r * b1;
                let blurred = [(sr / count) as u8, (sg / count) as u8, (sb / count) as u8];
                put_rgb(dst, restore_luma(src_row[x], blurred));
            }
        }
    });
    out
}

/// Directional ghosts with falling `blend_byte` weight. Zero count, decay, or
/// offset clones.
pub fn echo_trail(input: &Surface, dx: i32, dy: i32, count: u32, decay: u8) -> Surface {
    let dx = sanitize_echo_offset(dx);
    let dy = sanitize_echo_offset(dy);
    let count = sanitize_echo_count(count);
    let mut out = input.clone();
    if input.is_empty() || count == 0 || decay == 0 || (dx == 0 && dy == 0) {
        return out;
    }
    let width = input.width();
    let height = input.height();
    let w = width as usize;
    let h = height as usize;
    let src = input.pixels();
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let row_off = y * w;
        let yi = y as i32;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let pixel = src[row_off + x];
            let mut acc = [pixel.r, pixel.g, pixel.b];
            let mut weight = 255u32;
            for step in 1..=count {
                weight = next_weight(weight, decay);
                let sample = sample(
                    src,
                    width,
                    height,
                    x as i32 + dx * step as i32,
                    yi + dy * step as i32,
                );
                let blend = weight as u8;
                acc = [
                    blend_byte(acc[0], sample.r, blend),
                    blend_byte(acc[1], sample.g, blend),
                    blend_byte(acc[2], sample.b, blend),
                ];
            }
            put_rgb(dst, acc);
        }
    });
    out
}

fn luma_at(src: &[Rgba8], width: u32, height: u32, x: i32, y: i32) -> i32 {
    let pixel = sample(src, width, height, x, y);
    i32::from(luma_byte(pixel.r, pixel.g, pixel.b))
}

/// Sobel `(gx, gy)` on Rec.601 luma bytes. Matches the GPU port.
pub fn sobel_luma(src: &[Rgba8], width: u32, height: u32, x: i32, y: i32) -> (i32, i32) {
    let l00 = luma_at(src, width, height, x - 1, y - 1);
    let l10 = luma_at(src, width, height, x, y - 1);
    let l20 = luma_at(src, width, height, x + 1, y - 1);
    let l01 = luma_at(src, width, height, x - 1, y);
    let l21 = luma_at(src, width, height, x + 1, y);
    let l02 = luma_at(src, width, height, x - 1, y + 1);
    let l12 = luma_at(src, width, height, x, y + 1);
    let l22 = luma_at(src, width, height, x + 1, y + 1);
    let gx = (l20 + 2 * l21 + l22) - (l00 + 2 * l01 + l02);
    let gy = (l02 + 2 * l12 + l22) - (l00 + 2 * l10 + l20);
    (gx, gy)
}

fn displace_delta(gradient: i32, amount: i32, max_shift: i32) -> i32 {
    ((gradient * amount) / 255).clamp(-max_shift, max_shift)
}

/// Shift along the integer Sobel gradient. `amount == 0` or `max_shift == 0` clones.
pub fn edge_displace(
    input: &Surface,
    amount: u32,
    threshold: u8,
    max_shift: u32,
    axis: u32,
) -> Surface {
    let amount = sanitize_edge_amount(amount);
    let max_shift = sanitize_edge_shift(max_shift);
    let axis = sanitize_edge_axis(axis);
    let mut out = input.clone();
    if input.is_empty() || amount == 0 || max_shift == 0 {
        return out;
    }
    let width = input.width();
    let height = input.height();
    let w = width as usize;
    let h = height as usize;
    let src = input.pixels();
    let limit = i32::from(threshold) * 4;
    let amount_i = amount as i32;
    let max_i = max_shift as i32;
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let yi = y as i32;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let (gx, gy) = sobel_luma(src, width, height, x as i32, yi);
            if gx.abs() + gy.abs() < limit {
                continue;
            }
            let mut dx = displace_delta(gx, amount_i, max_i);
            let mut dy = displace_delta(gy, amount_i, max_i);
            if axis == 1 {
                dy = 0;
            } else if axis == 2 {
                dx = 0;
            }
            let sample = sample(src, width, height, x as i32 + dx, yi + dy);
            put_rgb(dst, [sample.r, sample.g, sample.b]);
        }
    });
    out
}

/// Copy sparse blocks from a hash neighbour. `chance == 0` or `amount == 0` clones.
pub fn macroblock_copy(input: &Surface, cell: u32, chance: u8, amount: u32, seed: u32) -> Surface {
    let cell = sanitize_macro_cell(cell);
    let amount = sanitize_macro_amount(amount);
    let mut out = input.clone();
    if input.is_empty() || chance == 0 || amount == 0 {
        return out;
    }
    let width = input.width();
    let height = input.height();
    let w = width as usize;
    let h = height as usize;
    let src = input.pixels();
    let span = amount * 2 + 1;
    crate::parallel::par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let cell_y = y as u32 / cell;
        let yi = y as i32;
        for (x, dst) in row_out.iter_mut().enumerate() {
            let xu = x as u32;
            let hash = noise_hash(xu / cell, cell_y, seed);
            if (hash & 255) as u8 >= chance {
                continue;
            }
            let dx = (hash % span) as i32 - amount as i32;
            let dy = ((hash / span) % span) as i32 - amount as i32;
            if dx == 0 && dy == 0 {
                continue;
            }
            let sample = sample(
                src,
                width,
                height,
                x as i32 + dx * cell as i32,
                yi + dy * cell as i32,
            );
            put_rgb(dst, [sample.r, sample.g, sample.b]);
        }
    });
    out
}

#[cfg(test)]
fn crush_channel(channel: u8, shift: u8) -> u8 {
    let shift = u32::from(sanitize_bit_shift(shift));
    ((u32::from(channel) >> shift) << shift) as u8
}

#[cfg(test)]
fn bend_pattern(x: u32, y: u32, xor_x: u8, xor_y: u8, mask: u8) -> u8 {
    (x.wrapping_mul(u32::from(xor_x))
        .wrapping_add(y.wrapping_mul(u32::from(xor_y)))
        & u32::from(mask)) as u8
}

/// Bit shift plus a coordinate XOR, blended by `amount`. `amount == 0` clones.
pub fn bit_crush(
    input: &Surface,
    shift_r: u8,
    shift_g: u8,
    shift_b: u8,
    mask: u8,
    xor_x: u8,
    xor_y: u8,
    amount: f32,
) -> Surface {
    let amount = blend_amount_byte(amount);
    let mut out = input.clone();
    if amount == 0 || input.is_empty() {
        return out;
    }
    let width = input.width() as usize;
    let height = input.height() as usize;
    let shift_r = u32::from(sanitize_bit_shift(shift_r));
    let shift_g = u32::from(sanitize_bit_shift(shift_g));
    let shift_b = u32::from(sanitize_bit_shift(shift_b));
    let shift_mask = |shift: u32| ((u32::from(u8::MAX) >> shift) << shift) as u8;
    let mask_r = shift_mask(shift_r);
    let mask_g = shift_mask(shift_g);
    let mask_b = shift_mask(shift_b);
    let xor_x_u32 = u32::from(xor_x);
    let xor_y_u32 = u32::from(xor_y);
    let mask_u32 = u32::from(mask);
    let source = input.pixels();
    crate::parallel::par_rows_mut(out.pixels_mut(), width, height, |y, row| {
        let y_term = (y as u32).wrapping_mul(xor_y_u32);
        let src_row = &source[y * width..(y + 1) * width];
        if amount == 255 {
            for (x, (output, &pixel)) in row.iter_mut().zip(src_row).enumerate() {
                let pattern = ((x as u32).wrapping_mul(xor_x_u32).wrapping_add(y_term) & mask_u32) as u8;
                *output = Rgba8::new(
                    pixel.r & mask_r ^ pattern,
                    pixel.g & mask_g ^ pattern,
                    pixel.b & mask_b ^ pattern,
                    pixel.a,
                );
            }
        } else {
            for (x, (output, &pixel)) in row.iter_mut().zip(src_row).enumerate() {
                let pattern = ((x as u32).wrapping_mul(xor_x_u32).wrapping_add(y_term) & mask_u32) as u8;
                let br = pixel.r & mask_r ^ pattern;
                let bg = pixel.g & mask_g ^ pattern;
                let bb = pixel.b & mask_b ^ pattern;
                *output = Rgba8::new(
                    blend_byte(pixel.r, br, amount),
                    blend_byte(pixel.g, bg, amount),
                    blend_byte(pixel.b, bb, amount),
                    pixel.a,
                );
            }
        }
    });
    out
}

fn dropout_hits(
    x: u32,
    y: u32,
    width: u32,
    max_bars: u8,
    max_width: u32,
    seed: u32,
) -> Option<u32> {
    let bars = 1 + noise_hash(1, y, seed) % u32::from(max_bars);
    for bar in 0..bars {
        let start = noise_hash(2 + bar, y, seed) % width;
        let span = 1 + noise_hash(8 + bar, y, seed) % max_width;
        if x >= start && x < start.saturating_add(span) && x < width {
            return Some(start);
        }
    }
    None
}

/// Sparse partial-width bars. `chance == 0` clones. Mode `3` holds the start pixel.
pub fn signal_dropout(
    input: &Surface,
    chance: u8,
    max_bars: u8,
    max_width: u32,
    mode: u32,
    seed: u32,
) -> Surface {
    signal_dropout_axis(input, chance, max_bars, max_width, mode, seed, 0)
}

/// Axis 0 draws horizontal bars; axis 1 draws vertical bars using columns.
pub fn signal_dropout_axis(
    input: &Surface,
    chance: u8,
    max_bars: u8,
    max_width: u32,
    mode: u32,
    seed: u32,
    axis: u32,
) -> Surface {
    let max_bars = sanitize_dropout_bars(max_bars);
    let max_width = sanitize_dropout_width(max_width);
    let mode = sanitize_dropout_mode(mode);
    let axis = sanitize_dropout_axis(axis);
    let mut out = input.clone();
    if chance == 0 || input.is_empty() {
        return out;
    }
    let width = input.width();
    let height = input.height();
    let src = input.pixels();
    let destination = out.pixels_mut();
    let lines = if axis == 0 { height } else { width };
    let positions = if axis == 0 { width } else { height };
    for line in 0..lines {
        if (noise_hash(0, line, seed) % 256) as u8 >= chance {
            continue;
        }
        for position in 0..positions {
            let Some(start) = dropout_hits(position, line, positions, max_bars, max_width, seed)
            else {
                continue;
            };
            let index = if axis == 0 {
                line as usize * width as usize + position as usize
            } else {
                position as usize * width as usize + line as usize
            };
            let rgb = match mode {
                0 => [0, 0, 0],
                1 => [255, 255, 255],
                2 => {
                    let pixel = src[index];
                    [255 - pixel.r, 255 - pixel.g, 255 - pixel.b]
                }
                _ => {
                    let held_index = if axis == 0 {
                        line as usize * width as usize + start as usize
                    } else {
                        start as usize * width as usize + line as usize
                    };
                    let held = src[held_index];
                    [held.r, held.g, held.b]
                }
            };
            destination[index] = Rgba8::new(rgb[0], rgb[1], rgb[2], src[index].a);
        }
    }
    out
}

#[inline]
fn cyber_hash_u32(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x
        .wrapping_mul(0x27d4_eb2d)
        ^ y.wrapping_mul(0x1656_67b1)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

#[inline]
fn cyber_hash_f32(x: u32, y: u32, seed: u32) -> f32 {
    ((cyber_hash_u32(x, y, seed) >> 8) as f32) * (1.0 / 16_777_216.0)
}

/// Cyberpsychosis multi-scale block corruption and outward shard dispersal.
///
/// Breaks the image into 3 overlapping block scales inside a configurable origin
/// zone (`Center`, `Left`, `Right`, `Top`, `Bottom`, `Edges`, `Diagonal`) and
/// scatters displaced pixel shards outward along the chosen `spread_mode`
/// (`Radial Burst`, `Random Scatter`, `Directional Stream`, `Spiral Vortex`,
/// `Horizontal Tear`), with optional `hue_shift` and per-block `hue_jitter`.
#[allow(clippy::too_many_arguments)]
pub fn cyberpsychosis(
    surface: &Surface,
    origin: u32,
    spread_mode: u32,
    origin_x: f32,
    origin_y: f32,
    radius: f32,
    spread: f32,
    block_size: u32,
    density: f32,
    hue_shift: f32,
    hue_jitter: f32,
    seed: u32,
) -> Surface {
    cyberpsychosis_in_bounds(
        surface,
        None,
        origin,
        spread_mode,
        origin_x,
        origin_y,
        radius,
        spread,
        block_size,
        density,
        hue_shift,
        hue_jitter,
        seed,
    )
}

/// Same as [`cyberpsychosis`], but anchors `origin`, `origin_x`/`origin_y`,
/// `radius`, and `spread` to an optional `(x, y, width, height)` region (such
/// as the active selection's bounding box) instead of the full canvas.
#[allow(clippy::too_many_arguments)]
pub fn cyberpsychosis_in_bounds(
    surface: &Surface,
    bounds: Option<(u32, u32, u32, u32)>,
    origin: u32,
    spread_mode: u32,
    origin_x: f32,
    origin_y: f32,
    radius: f32,
    spread: f32,
    block_size: u32,
    density: f32,
    hue_shift: f32,
    hue_jitter: f32,
    seed: u32,
) -> Surface {
    let origin = sanitize_cyberpsychosis_origin(origin);
    let spread_mode = sanitize_cyberpsychosis_spread_mode(spread_mode);
    let ox_n = sanitize_cyberpsychosis_unit(origin_x, CYBERPSYCHOSIS_DEFAULT_ORIGIN_X);
    let oy_n = sanitize_cyberpsychosis_unit(origin_y, CYBERPSYCHOSIS_DEFAULT_ORIGIN_Y);
    let radius = sanitize_cyberpsychosis_unit(radius, CYBERPSYCHOSIS_DEFAULT_RADIUS);
    let spread = sanitize_cyberpsychosis_unit(spread, CYBERPSYCHOSIS_DEFAULT_SPREAD);
    let block_size = sanitize_cyberpsychosis_block(block_size);
    let density = sanitize_cyberpsychosis_unit(density, CYBERPSYCHOSIS_DEFAULT_DENSITY);
    let hue_shift = sanitize_cyberpsychosis_hue(hue_shift);
    let hue_jitter = sanitize_cyberpsychosis_unit(hue_jitter, CYBERPSYCHOSIS_DEFAULT_HUE_JITTER);

    if surface.is_empty() || density <= 0.001 || (radius <= 0.001 && spread <= 0.001) {
        return surface.clone();
    }

    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let (rx0, ry0, rw, rh) = bounds
        .filter(|&(_, _, bw, bh)| bw > 0 && bh > 0)
        .unwrap_or((0, 0, surface.width(), surface.height()));
    let rx0f = rx0 as f32;
    let ry0f = ry0 as f32;
    let rwf = (rw as f32).max(1.0);
    let rhf = (rh as f32).max(1.0);
    let cx0 = rx0f + ox_n * rwf;
    let cy0 = ry0f + oy_n * rhf;
    let half_min = (rwf.min(rhf) * 0.5).max(1.0);
    let src = surface.pixels();
    let mut out = src.to_vec();

    // 3 overlapping multi-scale block grids: coarse, medium (offset), fine.
    let c0 = block_size.max(2) as i32;
    let c1 = ((block_size as f32 * 0.56).round() as i32).max(2);
    let c2 = ((block_size as f32 * 0.30).round() as i32).max(2);
    let is_tear = spread_mode == 4;
    let layers: [(i32, i32, i32, i32, f32, u32); 3] = [
        (if is_tear { (c0 * 5) / 2 } else { c0 }, c0, 0, 0, 1.00, 0x11a3),
        (
            if is_tear { (c1 * 2).max(3) } else { c1 },
            c1,
            c1 / 2,
            c1 / 2,
            0.78,
            0x5c29,
        ),
        (c2, c2, c2 / 3, (c2 * 2) / 3, 0.58, 0x9f71),
    ];

    let origin_metric = |px: f32, py: f32| -> (f32, f32, f32) {
        // Returns (normalized_distance, outward_dir_x, outward_dir_y) relative to
        // the active region (selection bounds if present, else full surface).
        let lx = px - rx0f;
        let ly = py - ry0f;
        match origin {
            0 => {
                let dx = px - cx0;
                let dy = py - cy0;
                let len = dx.hypot(dy);
                let inv = if len > 1e-4 { 1.0 / len } else { 0.0 };
                (len / half_min, dx * inv, dy * inv)
            }
            1 => (lx.max(0.0) / rwf, 1.0, 0.0),
            2 => ((rwf - 1.0 - lx).max(0.0) / rwf, -1.0, 0.0),
            3 => (ly.max(0.0) / rhf, 0.0, 1.0),
            4 => ((rhf - 1.0 - ly).max(0.0) / rhf, 0.0, -1.0),
            5 => {
                let dl = lx.max(0.0) / rwf;
                let dr = (rwf - 1.0 - lx).max(0.0) / rwf;
                let dt = ly.max(0.0) / rhf;
                let db = (rhf - 1.0 - ly).max(0.0) / rhf;
                let m = dl.min(dr).min(dt).min(db);
                let (ux, uy) = if (m - dl).abs() < 1e-6 {
                    (1.0, 0.0)
                } else if (m - dr).abs() < 1e-6 {
                    (-1.0, 0.0)
                } else if (m - dt).abs() < 1e-6 {
                    (0.0, 1.0)
                } else {
                    (0.0, -1.0)
                };
                (m * 2.0, ux, uy)
            }
            _ => {
                let u = lx.clamp(0.0, rwf) / rwf;
                let v = ly.clamp(0.0, rhf) / rhf;
                ((u + v) * 0.5, 0.7071, 0.7071)
            }
        }
    };

    #[derive(Clone, Copy)]
    struct BlockDesc {
        active: bool,
        src_x0: i32,
        src_y0: i32,
        flip_x: bool,
        m: [f32; 9],
        bias: [f32; 3],
    }

    impl BlockDesc {
        const INACTIVE: Self = Self {
            active: false,
            src_x0: 0,
            src_y0: 0,
            flip_x: false,
            m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            bias: [0.0; 3],
        };
    }

    struct LayerGrid {
        cw: i32,
        ch: i32,
        ox: i32,
        oy: i32,
        bx_min: i32,
        by_min: i32,
        cols: usize,
        blocks: Vec<BlockDesc>,
    }

    let max_reach = radius + spread * 1.45;
    let seed_f = seed as f32;
    let wi = w as i32;
    let hi = h as i32;
    let grids: [LayerGrid; 3] = layers.map(|(cw, ch, ox, oy, layer_weight, salt)| {
        let bx_min = ox.div_euclid(cw);
        let bx_max = (wi - 1 + ox).div_euclid(cw);
        let by_min = oy.div_euclid(ch);
        let by_max = (hi - 1 + oy).div_euclid(ch);
        let cols = (bx_max - bx_min + 1).max(0) as usize;
        let rows = (by_max - by_min + 1).max(0) as usize;
        let mut blocks = vec![BlockDesc::INACTIVE; cols * rows];
        let lseed = seed.wrapping_add(salt);
        let max_x0 = (wi - cw).max(0);
        let max_y0 = (hi - ch).max(0);
        let jitter_amp = (cw.max(ch) as f32) * 1.45;
        let min_shift = (cw.min(ch) as f32 * 0.38).max(2.0);
        let inv_255 = 1.0 / 255.0;

        for ry in 0..rows {
            let by = by_min + ry as i32;
            let b_y0 = by * ch - oy;
            let b_cy = (b_y0 + ch / 2) as f32;
            for rx in 0..cols {
                let bx = bx_min + rx as i32;
                let b_x0 = bx * cw - ox;
                let b_cx = (b_x0 + cw / 2) as f32;

                let (dist, mut dir_x, mut dir_y) = origin_metric(b_cx, b_cy);
                if dist > max_reach + 0.05 {
                    continue;
                }

                let h0 = cyber_hash_f32(bx as u32, by as u32, lseed);
                let h1 = cyber_hash_f32(bx as u32, by as u32, lseed.wrapping_add(17));
                let h2 = cyber_hash_f32(bx as u32, by as u32, lseed.wrapping_add(53));
                let h3 = cyber_hash_f32(bx as u32, by as u32, lseed.wrapping_add(97));

                let angle = (b_cy - cy0).atan2(b_cx - cx0);
                let edge_wobble = (angle * 5.0 + seed_f * 0.7).sin() * 0.045
                    + (angle * 11.0 - seed_f * 1.3).cos() * 0.025
                    + (h1 - 0.5) * 0.06;
                let eff_radius = (radius + edge_wobble).max(0.0);

                let prob = if dist <= eff_radius {
                    let core_t = if eff_radius > 1e-4 {
                        (dist / eff_radius).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    density * layer_weight * (0.96 - 0.14 * core_t)
                } else if spread > 0.001 {
                    let t = ((dist - eff_radius) / spread).max(0.0);
                    match spread_mode {
                        0 => {
                            if t > 1.35 {
                                0.0
                            } else {
                                let fall = (-t.powf(1.55) * 2.75).exp();
                                density * layer_weight * fall * 0.92
                            }
                        }
                        1 => {
                            if t > 1.45 {
                                0.0
                            } else {
                                let base = (1.0 - t / 1.45).max(0.0).powf(1.4);
                                let cluster = if h2 > 0.62 { 1.35 } else { 0.45 };
                                (density * layer_weight * base * cluster).min(0.95)
                            }
                        }
                        2 => {
                            let stream_dot = dir_x * 0.82 + dir_y * 0.57;
                            let bias = (0.35 + 0.65 * (stream_dot * 0.5 + 0.5)).clamp(0.15, 1.0);
                            let fall = (-t.powf(1.35) * (2.6 - 1.35 * bias)).exp();
                            dir_x = 0.82;
                            dir_y = 0.57;
                            density * layer_weight * fall * bias
                        }
                        3 => {
                            let spiral = (angle * 3.0 + dist * 9.5 + seed_f * 0.4).sin() * 0.5 + 0.5;
                            let fall = (-t.powf(1.4) * 2.4).exp();
                            let tx = -dir_y;
                            let ty = dir_x;
                            dir_x = dir_x * 0.65 + tx * 0.75;
                            dir_y = dir_y * 0.65 + ty * 0.75;
                            density * layer_weight * fall * (0.30 + 0.95 * spiral)
                        }
                        _ => {
                            let band_h = cyber_hash_f32(0, by as u32, lseed.wrapping_add(211));
                            let fall = (-t.powf(1.3) * 2.5).exp();
                            dir_x = if band_h > 0.5 { 1.0 } else { -1.0 };
                            dir_y = 0.0;
                            density * layer_weight * fall * (0.35 + 0.90 * band_h)
                        }
                    }
                } else {
                    0.0
                };

                if h0 >= prob {
                    continue;
                }

                let excess_dist = (dist - eff_radius * 0.35).max(0.0);
                let radial_pull = excess_dist * half_min * (0.72 + 0.48 * h2);
                let mut shift_x = -dir_x * radial_pull + (h1 - 0.5) * 2.0 * jitter_amp;
                let mut shift_y = -dir_y * radial_pull + (h2 - 0.5) * 2.0 * jitter_amp;
                if shift_x * shift_x + shift_y * shift_y < min_shift * min_shift {
                    let a = h0 * std::f32::consts::TAU;
                    shift_x = a.cos() * min_shift;
                    shift_y = a.sin() * min_shift;
                }

                let src_x0 = ((b_x0 as f32 + shift_x).round() as i32).clamp(0, max_x0);
                let src_y0 = ((b_y0 as f32 + shift_y).round() as i32).clamp(0, max_y0);

                // Precompute 3×3 Rodrigues hue-rotation matrix folded with tone_gain * (1/255).
                let tone_gain = 0.93 + h3 * 0.14;
                let block_hue = hue_shift + (h1 - 0.5) * 360.0 * hue_jitter;
                let rad = block_hue.to_radians();
                let (s, c) = rad.sin_cos();
                let g = tone_gain * inv_255;
                let k = (1.0 - c) * (1.0 / 3.0);
                let sr = s * 0.577_350_26;
                let m = [
                    (c + k) * g,
                    (k - sr) * g,
                    (k + sr) * g,
                    (k + sr) * g,
                    (c + k) * g,
                    (k - sr) * g,
                    (k - sr) * g,
                    (k + sr) * g,
                    (c + k) * g,
                ];
                let shift_mag = (block_hue.abs() / 180.0).min(1.0);
                let bias = if shift_mag > 0.01 {
                    let t_rad = rad;
                    let amp = 0.06 * shift_mag;
                    [
                        t_rad.cos() * amp,
                        (t_rad - 2.094_395_2).cos() * amp,
                        (t_rad + 2.094_395_2).cos() * amp,
                    ]
                } else {
                    [0.0; 3]
                };

                blocks[ry * cols + rx] = BlockDesc {
                    active: true,
                    src_x0,
                    src_y0,
                    flip_x: h3 > 0.84,
                    m,
                    bias,
                };
            }
        }

        LayerGrid {
            cw,
            ch,
            ox,
            oy,
            bx_min,
            by_min,
            cols,
            blocks,
        }
    });

    crate::parallel::par_rows_mut(&mut out, w, h, |y, row_out| {
        let yi = y as i32;
        let row_off = y * w;
        // Pre-resolve row metadata for each layer once per scanline.
        let row_info = [0, 1, 2].map(|li| {
            let lg = &grids[li];
            let by = (yi + lg.oy).div_euclid(lg.ch);
            let ry = (by - lg.by_min) as usize;
            let ly = yi - (by * lg.ch - lg.oy);
            (lg, ry * lg.cols, ly)
        });

        for (x, slot) in row_out.iter_mut().enumerate() {
            let xi = x as i32;
            let mut picked: Option<Rgba8> = None;

            // Walk finest -> coarsest so the first opaque active shard wins immediately.
            for &li in &[2usize, 1, 0] {
                let (lg, r_base, ly) = row_info[li];
                let bx = (xi + lg.ox).div_euclid(lg.cw);
                let rx = (bx - lg.bx_min) as usize;
                let desc = &lg.blocks[r_base + rx];
                if !desc.active {
                    continue;
                }
                let mut lx = xi - (bx * lg.cw - lg.ox);
                if desc.flip_x {
                    lx = lg.cw - 1 - lx;
                }
                let sx = (desc.src_x0 + lx).clamp(0, wi - 1) as usize;
                let sy = (desc.src_y0 + ly).clamp(0, hi - 1) as usize;
                let sample = src[sy * w + sx];
                if sample.a == 0 {
                    continue;
                }
                let rf = sample.r as f32;
                let gf = sample.g as f32;
                let bf = sample.b as f32;
                let m = &desc.m;
                let b = &desc.bias;
                let nr = (m[0] * rf + m[1] * gf + m[2] * bf + b[0]).clamp(0.0, 1.0);
                let ng = (m[3] * rf + m[4] * gf + m[5] * bf + b[1]).clamp(0.0, 1.0);
                let nb = (m[6] * rf + m[7] * gf + m[8] * bf + b[2]).clamp(0.0, 1.0);
                picked = Some(Rgba8::new(
                    (nr * 255.0 + 0.5) as u8,
                    (ng * 255.0 + 0.5) as u8,
                    (nb * 255.0 + 0.5) as u8,
                    sample.a,
                ));
                break;
            }

            if let Some(shard) = picked {
                let dst = src[row_off + x];
                *slot = if dst.a == 0 || shard.a >= dst.a {
                    shard
                } else {
                    let sa = shard.a as f32 * (1.0 / 255.0);
                    let da = dst.a as f32 * (1.0 / 255.0);
                    let out_a = sa + da * (1.0 - sa);
                    let inv = if out_a > 1e-5 { 1.0 / out_a } else { 0.0 };
                    let blend = |sc: u8, dc: u8| -> u8 {
                        (((sc as f32 * sa + dc as f32 * da * (1.0 - sa)) * inv) + 0.5)
                            .clamp(0.0, 255.0) as u8
                    };
                    Rgba8::new(
                        blend(shard.r, dst.r),
                        blend(shard.g, dst.g),
                        blend(shard.b, dst.b),
                        (out_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                    )
                };
            }
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("cyberpsychosis size")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, color: Rgba8) -> Surface {
        Surface::new(width, height, color)
    }

    fn assert_clone(input: &Surface, output: &Surface) {
        assert_eq!(output.width(), input.width());
        assert_eq!(output.height(), input.height());
        assert_eq!(output.pixels(), input.pixels());
    }

    #[test]
    fn identities_are_byte_clones_and_keep_alpha() {
        let mut input = solid(6, 4, Rgba8::new(10, 20, 30, 77));
        input.pixels_mut()[3] = Rgba8::new(255, 255, 255, 12);
        assert_clone(&input, &highlight_streak(&input, 0, 220, 220, 2));
        assert_clone(&input, &highlight_streak(&input, 24, 220, 0, 2));
        assert_clone(&input, &pixel_sort(&input, 0, 200, 1, 1, 0.0));
        assert_clone(&input, &tracking_tear(&input, 8, 0, 24, 1, 2, 0, 1));
        assert_clone(&input, &rgb_split(&input, 0, 0, 0, 0, 0, 0));
        assert_clone(&input, &chroma_bleed(&input, 0, 0));
        assert_clone(&input, &echo_trail(&input, 0, 3, 0, 180));
        assert_clone(&input, &echo_trail(&input, 0, 0, 4, 180));
        assert_clone(&input, &edge_displace(&input, 0, 24, 8, 2));
        assert_clone(&input, &macroblock_copy(&input, 8, 0, 2, 1));
        assert_clone(&input, &bit_crush(&input, 2, 1, 0, 15, 1, 0, 0.0));
        assert_clone(&input, &signal_dropout(&input, 0, 1, 48, 3, 1));
        let streak = highlight_streak(&input, 8, 200, 255, 0);
        assert!(
            streak
                .pixels()
                .iter()
                .all(|pixel| pixel.a == input.pixels()[0].a || pixel.a == 12 || pixel.a == 77)
        );
        assert_eq!(streak.pixels()[3].a, 12);
    }

    #[test]
    fn bit_crush_edges_match_scalar_reference_and_keep_alpha() {
        let mut input = Surface::transparent(7, 3);
        for (index, pixel) in input.pixels_mut().iter_mut().enumerate() {
            *pixel = Rgba8::new(
                (index * 37) as u8,
                (index * 61) as u8,
                (index * 97) as u8,
                (index * 19) as u8,
            );
        }
        for (shift, mask, amount) in [(0, 0, 1.0), (6, 255, 1.0), (2, 15, 0.5), (6, 255, 0.0)] {
            let output = bit_crush(&input, shift, shift, shift, mask, 3, 5, amount);
            let amount_byte = blend_amount_byte(amount);
            for (index, (source, result)) in input.pixels().iter().zip(output.pixels()).enumerate()
            {
                let x = index as u32 % input.width();
                let y = index as u32 / input.width();
                let pattern = bend_pattern(x, y, 3, 5, mask);
                let expected = [
                    blend_byte(
                        source.r,
                        crush_channel(source.r, shift) ^ pattern,
                        amount_byte,
                    ),
                    blend_byte(
                        source.g,
                        crush_channel(source.g, shift) ^ pattern,
                        amount_byte,
                    ),
                    blend_byte(
                        source.b,
                        crush_channel(source.b, shift) ^ pattern,
                        amount_byte,
                    ),
                ];
                assert_eq!([result.r, result.g, result.b], expected);
                assert_eq!(result.a, source.a);
            }
        }
    }

    #[test]
    fn signal_dropout_vertical_uses_columns_and_preserves_horizontal_and_alpha() {
        let mut input = Surface::transparent(7, 5);
        for (index, pixel) in input.pixels_mut().iter_mut().enumerate() {
            *pixel = Rgba8::new(
                (index * 29) as u8,
                (index * 43) as u8,
                (index * 71) as u8,
                (index * 17) as u8,
            );
        }
        assert_clone(&input, &signal_dropout_axis(&input, 0, 2, 3, 0, 7, 1));
        assert_eq!(
            signal_dropout(&input, 255, 2, 3, 2, 7),
            signal_dropout_axis(&input, 255, 2, 3, 2, 7, 0)
        );
        let horizontal = signal_dropout_axis(&input, 255, 1, 2, 0, 7, 0);
        let vertical = signal_dropout_axis(&input, 255, 1, 2, 0, 7, 1);
        assert_ne!(horizontal, vertical);
        for mode in 0..=3 {
            let output = signal_dropout_axis(&input, 255, 2, 3, mode, 7, 1);
            for (source, result) in input.pixels().iter().zip(output.pixels()) {
                assert_eq!(source.a, result.a);
            }
        }
    }

    #[test]
    fn highlight_streak_smears_only_clipped_whites_downward() {
        let mut input = solid(1, 5, Rgba8::new(0, 0, 0, 9));
        input.pixels_mut()[1] = Rgba8::new(255, 255, 255, 9);
        let down_sample = highlight_streak(&input, 3, 220, 255, 0);
        assert!(
            down_sample.pixels()[0].r > 0,
            "pixel above pulls the white below it"
        );
        assert_eq!(down_sample.pixels()[1].r, 255);
        assert_eq!(
            down_sample.pixels()[2].r,
            0,
            "first downward sample is black, so the walk stops"
        );
        let up_sample = highlight_streak(&input, 3, 220, 255, 1);
        assert_eq!(up_sample.pixels()[0].r, 0);
        assert!(
            up_sample.pixels()[2].r > 0,
            "pixel below pulls the white above it"
        );
        assert_eq!(up_sample.pixels()[3].r, 0, "next sample is black");
        assert!(down_sample.pixels().iter().all(|pixel| pixel.a == 9));
    }

    #[test]
    fn pixel_sort_orders_a_highlight_run_and_keeps_alpha() {
        let mut input = solid(4, 1, Rgba8::new(0, 0, 0, 3));
        input.pixels_mut()[1] = Rgba8::new(250, 250, 250, 4);
        input.pixels_mut()[2] = Rgba8::new(230, 230, 230, 5);
        let out = pixel_sort(&input, 0, 200, 0, 1, 1.0);
        assert_eq!(out.pixels()[0].r, 0);
        assert_eq!(out.pixels()[1].r, 230);
        assert_eq!(out.pixels()[2].r, 250);
        assert_eq!(out.pixels()[1].a, 4);
        assert_eq!(out.pixels()[2].a, 5);
        assert_eq!(out.pixels()[3].a, 3);
    }

    #[test]
    fn chroma_bleed_keeps_a_uniform_image_and_skips_radius_zero() {
        let input = solid(5, 3, Rgba8::new(0, 255, 255, 8));
        assert_clone(&input, &chroma_bleed(&input, 0, 0));
        assert_clone(&input, &chroma_bleed(&input, 4, 0));
        assert_clone(&input, &chroma_bleed(&input, 0, 1));
    }

    #[test]
    fn chroma_bleed_changes_colored_edges_with_visible_radius() {
        let mut input = solid(9, 1, Rgba8::new(0, 0, 0, 255));
        input.pixels_mut()[4] = Rgba8::new(0, 0, 255, 255);
        let out = chroma_bleed(&input, CHROMA_BLEED_DEFAULT_RADIUS, 0);
        assert_ne!(out.pixels(), input.pixels());
        assert_eq!(out.pixels()[4].a, 255);
        // The white/blue fringe must reach beyond the source pixel.
        assert_ne!(out.pixels()[0], input.pixels()[0]);
        let high_radius = chroma_bleed(&input, CHROMA_BLEED_MAX_RADIUS, 0);
        assert_ne!(high_radius.pixels(), input.pixels());
    }

    #[test]
    fn chroma_bleed_combines_pair_subsample_with_radius_up_to_max() {
        let mut input = solid(129, 1, Rgba8::new(128, 128, 128, 255));
        for x in 62..=66 {
            input.pixels_mut()[x] = Rgba8::new(255, 0, 255, 255);
        }

        let pair_only = chroma_bleed(&input, 0, 1);
        assert_eq!(
            pair_only.pixels()[40],
            Rgba8::new(128, 128, 128, 255),
            "radius 0 with subsample only averages within 2-pixel pairs"
        );

        let smooth_r32 = chroma_bleed(&input, 32, 0);
        let blocky_r32 = chroma_bleed(&input, 32, 1);
        assert_ne!(
            blocky_r32.pixels()[40],
            Rgba8::new(128, 128, 128, 255),
            "radius 32 blocky subsample must bleed chroma across the 32-pixel block"
        );
        assert_eq!(
            blocky_r32.pixels()[32], blocky_r32.pixels()[61],
            "all equal-luma pixels in the same 32-pixel chroma block must share identical chroma"
        );
        assert_ne!(
            blocky_r32.pixels(),
            smooth_r32.pixels(),
            "blocky chroma subsample must visibly differ from smooth chroma bleed"
        );

        let blocky_max = chroma_bleed(&input, CHROMA_BLEED_MAX_RADIUS, 1);
        assert_ne!(
            blocky_max.pixels()[0],
            Rgba8::new(128, 128, 128, 255),
            "max radius (64) block [0..64] must receive bleed from pixels 62..64"
        );
        assert_ne!(
            blocky_max.pixels()[127],
            Rgba8::new(128, 128, 128, 255),
            "max radius (64) block [64..128] must receive bleed from pixels 64..66"
        );
        assert_eq!(blocky_max.pixels()[128].a, 255);

        let one = solid(1, 1, Rgba8::new(10, 200, 50, 123));
        assert_clone(&one, &chroma_bleed(&one, CHROMA_BLEED_MAX_RADIUS, 1));
    }

    #[test]
    fn rgb_split_moves_only_the_named_channel() {
        let mut input = solid(3, 1, Rgba8::new(0, 0, 0, 6));
        input.pixels_mut()[0] = Rgba8::new(255, 0, 0, 6);
        let out = rgb_split(&input, -1, 0, 0, 0, 0, 0);
        assert_eq!(
            out.pixels()[1].r,
            255,
            "negative rx samples the pixel to the left"
        );
        assert_eq!(out.pixels()[1].g, 0);
        assert_eq!(out.pixels()[1].b, 0);
        assert_eq!(out.pixels()[1].a, 6);
    }

    #[test]
    fn empty_and_one_pixel_surfaces_do_not_panic() {
        let empty = Surface::new(0, 0, Rgba8::BLACK);
        assert!(highlight_streak(&empty, 8, 220, 220, 2).is_empty());
        let one = solid(1, 1, Rgba8::new(1, 2, 3, 4));
        assert_clone(&one, &pixel_sort(&one, 0, 1, 1, 1, 1.0));
        let dropped = signal_dropout(&one, 255, 1, 8, 0, 1);
        assert_eq!(dropped.width(), 1);
        assert_eq!(dropped.height(), 1);
        assert_eq!(dropped.pixels()[0].a, 4);
    }

    #[test]
    fn medium_frame_keeps_size_and_alpha() {
        let width = 160u32;
        let height = 100u32;
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let luma = ((x * 3 + y * 5) % 256) as u8;
                pixels.push(Rgba8::new(luma, 255 - luma, 40, 200));
            }
        }
        let input = Surface::from_pixels(width, height, pixels).expect("size");
        let effects = [
            highlight_streak(&input, 12, 200, 200, 2),
            pixel_sort(&input, 0, 180, 1, 1, 1.0),
            tracking_tear(&input, 8, 80, 16, 1, 2, 0, 3),
            rgb_split(&input, -2, 1, 0, 0, 2, -1),
            chroma_bleed(&input, 2, 0),
            echo_trail(&input, 0, 2, 3, 160),
            edge_displace(&input, 4, 16, 6, 2),
            macroblock_copy(&input, 8, 40, 2, 9),
            bit_crush(&input, 2, 1, 0, 15, 1, 0, 0.5),
            signal_dropout(&input, 30, 2, 24, 3, 5),
            cyberpsychosis(
                &input,
                CYBERPSYCHOSIS_DEFAULT_ORIGIN,
                CYBERPSYCHOSIS_DEFAULT_SPREAD_MODE,
                CYBERPSYCHOSIS_DEFAULT_ORIGIN_X,
                CYBERPSYCHOSIS_DEFAULT_ORIGIN_Y,
                CYBERPSYCHOSIS_DEFAULT_RADIUS,
                CYBERPSYCHOSIS_DEFAULT_SPREAD,
                CYBERPSYCHOSIS_DEFAULT_BLOCK,
                CYBERPSYCHOSIS_DEFAULT_DENSITY,
                CYBERPSYCHOSIS_DEFAULT_HUE_SHIFT,
                CYBERPSYCHOSIS_DEFAULT_HUE_JITTER,
                CYBERPSYCHOSIS_DEFAULT_SEED,
            ),
        ];
        for output in &effects {
            assert_eq!(output.width(), width);
            assert_eq!(output.height(), height);
            assert!(output.pixels().iter().all(|pixel| pixel.a == 200));
        }
    }

    #[test]
    fn cyberpsychosis_identity_and_small_surfaces() {
        let empty = Surface::new(0, 0, Rgba8::BLACK);
        assert!(cyberpsychosis(&empty, 0, 0, 0.5, 0.5, 0.3, 0.3, 12, 0.8, 0.0, 0.0, 1).is_empty());

        let one = solid(1, 1, Rgba8::new(12, 34, 56, 78));
        let out_one = cyberpsychosis(&one, 0, 0, 0.5, 0.5, 0.3, 0.3, 12, 0.8, 0.0, 0.0, 1);
        assert_eq!(out_one.pixels()[0].a, 78);

        let img = solid(32, 32, Rgba8::new(100, 150, 200, 180));
        assert_clone(
            &img,
            &cyberpsychosis(&img, 0, 0, 0.5, 0.5, 0.3, 0.3, 12, 0.0, 45.0, 0.5, 1),
        );
        assert_clone(
            &img,
            &cyberpsychosis(&img, 0, 0, 0.5, 0.5, 0.0, 0.0, 12, 0.9, 45.0, 0.5, 1),
        );
    }

    #[test]
    fn cyberpsychosis_all_origins_and_spread_modes_preserve_alpha_and_modify_image() {
        let width = 96u32;
        let height = 96u32;
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let dx = x as f32 - 48.0;
                let dy = y as f32 - 48.0;
                let dist = (dx * dx + dy * dy).sqrt();
                let rgb = if dist < 18.0 {
                    (20, 24, 32)
                } else {
                    (((x * 2) % 255) as u8, ((y * 2) % 255) as u8, 210)
                };
                pixels.push(Rgba8::new(rgb.0, rgb.1, rgb.2, 222));
            }
        }
        let input = Surface::from_pixels(width, height, pixels).expect("size");

        for origin in 0..=CYBERPSYCHOSIS_MAX_ORIGIN {
            for spread_mode in 0..=CYBERPSYCHOSIS_MAX_SPREAD_MODE {
                let out = cyberpsychosis(
                    &input,
                    origin,
                    spread_mode,
                    0.5,
                    0.5,
                    0.30,
                    0.35,
                    10,
                    0.90,
                    0.0,
                    0.0,
                    7,
                );
                assert_eq!(out.width(), width);
                assert_eq!(out.height(), height);
                assert!(
                    out.pixels().iter().all(|p| p.a == 222),
                    "alpha changed for origin={origin} spread_mode={spread_mode}"
                );
                assert_ne!(
                    out.pixels(),
                    input.pixels(),
                    "no visible effect for origin={origin} spread_mode={spread_mode}"
                );
            }
        }

        let neutral = cyberpsychosis(&input, 0, 0, 0.5, 0.5, 0.30, 0.35, 10, 0.90, 0.0, 0.0, 7);
        let shifted =
            cyberpsychosis(&input, 0, 0, 0.5, 0.5, 0.30, 0.35, 10, 0.90, 120.0, 0.3, 7);
        assert_ne!(
            neutral.pixels(),
            shifted.pixels(),
            "hue shift/jitter should visibly recolor corrupted blocks"
        );
    }

    #[test]
    fn cyberpsychosis_scatters_textured_cutouts_onto_transparent_areas() {
        let width = 128u32;
        let height = 128u32;
        let mut pixels = vec![Rgba8::new(0, 0, 0, 0); (width * height) as usize];
        // Draw a detailed striped circle in the center surrounded by full transparency.
        for y in 0..height {
            for x in 0..width {
                let dx = x as f32 - 64.0;
                let dy = y as f32 - 64.0;
                if dx.hypot(dy) <= 22.0 {
                    let stripe = if ((x + y) / 2) % 2 == 0 { 240 } else { 30 };
                    pixels[(y * width + x) as usize] = Rgba8::new(stripe, 90, 255 - stripe, 255);
                }
            }
        }
        let input = Surface::from_pixels(width, height, pixels).expect("size");
        let out = cyberpsychosis(&input, 0, 0, 0.5, 0.5, 0.32, 0.45, 12, 0.92, 0.0, 0.0, 3);

        // Verify opaque shards actually spread into the originally transparent ring (dist > 26).
        let mut transparent_hits = 0usize;
        let mut unique_colors = std::collections::HashSet::new();
        for y in 0..height {
            for x in 0..width {
                let dx = x as f32 - 64.0;
                let dy = y as f32 - 64.0;
                if dx.hypot(dy) > 26.0 {
                    let p = out.pixels()[(y * width + x) as usize];
                    if p.a > 0 {
                        transparent_hits += 1;
                        unique_colors.insert((p.r, p.g, p.b));
                    }
                }
            }
        }
        assert!(
            transparent_hits > 60,
            "expected shards to scatter onto transparent area, got only {transparent_hits} px"
        );
        assert!(
            unique_colors.len() >= 4,
            "expected textured multi-color cutouts, got only {} unique colors",
            unique_colors.len()
        );
    }

    #[test]
    fn cyberpsychosis_centers_on_active_selection_bounds() {
        let width = 120u32;
        let height = 240u32;
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                pixels.push(Rgba8::new(
                    ((x * 5) % 255) as u8,
                    ((y * 3) % 255) as u8,
                    180,
                    255,
                ));
            }
        }
        let input = Surface::from_pixels(width, height, pixels).expect("size");
        // Selection covers only the top third (y = 0..80, center at y = 40).
        let mut sel = crate::Selection::empty(width, height);
        sel.add_rect(crate::geom::Rect::new(0, 0, width, 80));

        let spec = crate::EffectSpec::Cyberpsychosis {
            origin: 0,
            spread_mode: 0,
            origin_x: 0.5,
            origin_y: 0.5,
            radius: 0.35,
            spread: 0.20,
            block_size: 10,
            density: 0.95,
            hue_shift: 90.0,
            hue_jitter: 0.2,
            seed: 1,
        };
        let out = crate::apply_effect_with_selection(&input, &spec, Some(&sel));

        // Center of the top selection (around x=60, y=40) must have strong changes.
        let mut changed_in_top_center = 0usize;
        for y in 25..55 {
            for x in 45..75 {
                let idx = (y * width + x) as usize;
                if out.pixels()[idx] != input.pixels()[idx] {
                    changed_in_top_center += 1;
                }
            }
        }
        assert!(
            changed_in_top_center > 200,
            "expected Cyberpsychosis to center on selection (y=40), got only {changed_in_top_center} changed px"
        );
    }
}
