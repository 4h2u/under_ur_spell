//! Generative, Audio-DSP, Retro-Hardware, and Encryption Glitch Effects.
//!
//! Covers 8 CPU-parallelized effects (100% safe Rust, zero `unsafe`):
//! - [`rutt_etra`] — Rutt-Etra scanline displacement with 3D projection & hidden-line occlusion
//! - [`sonification`] — 1D audio DSP on pixel scanlines (Echo, Phaser, Reverb, Filter, BitCrush+RingMod)
//! - [`low_poly`] — Edge-biased Bowyer-Watson Delaunay triangulation with mean-color fill
//! - [`flow_field_art`] — Gradient / edge-tangent / curl flow-field particle line art
//! - [`primitive_shapes`] — Iterative hill-climbing primitive shape reconstruction (Triangles/Ellipses/Rects)
//! - [`pixel_encrypt`] — Bit-exact reversible keyed block/row+col/pixel+XOR permutation
//! - [`c64_dither`] — Authentic C64 Hi-Res / Multicolor & ZX Spectrum 8×8 attribute-cell dithering
//! - [`raw_format_bend`] — Packed RGB24 raw stride & pixel-format misinterpretation

use std::f32::consts::{PI, TAU};

use crate::parallel::{par_chunks_mut, par_rows_mut};
use crate::{Rgba8, Surface};

// ============================================================================
// Constants & sanitizers
// ============================================================================

// 1. Rutt-Etra Scanlines
pub const RUTT_ETRA_MIN_SPACING: u32 = 2;
pub const RUTT_ETRA_MAX_SPACING: u32 = 24;
pub const RUTT_ETRA_DEFAULT_SPACING: u32 = 6;
pub const RUTT_ETRA_MIN_DEPTH: f32 = -120.0;
pub const RUTT_ETRA_MAX_DEPTH: f32 = 120.0;
pub const RUTT_ETRA_DEFAULT_DEPTH: f32 = 36.0;
pub const RUTT_ETRA_MIN_TILT: f32 = -60.0;
pub const RUTT_ETRA_MAX_TILT: f32 = 60.0;
pub const RUTT_ETRA_DEFAULT_TILT: f32 = 22.0;
pub const RUTT_ETRA_MIN_YAW: f32 = -45.0;
pub const RUTT_ETRA_MAX_YAW: f32 = 45.0;
pub const RUTT_ETRA_DEFAULT_YAW: f32 = 0.0;
pub const RUTT_ETRA_MIN_THICKNESS: u32 = 1;
pub const RUTT_ETRA_MAX_THICKNESS: u32 = 4;
pub const RUTT_ETRA_DEFAULT_THICKNESS: u32 = 1;
pub const RUTT_ETRA_MAX_STYLE: u8 = 2;
pub const RUTT_ETRA_DEFAULT_STYLE: u8 = 0;
pub const RUTT_ETRA_DEFAULT_BG_FADE: f32 = 0.15;

pub fn sanitize_rutt_etra(
    line_spacing: u32,
    depth: f32,
    tilt_deg: f32,
    yaw_deg: f32,
    line_thickness: u32,
    style: u8,
    bg_fade: f32,
) -> (u32, f32, f32, f32, u32, u8, f32) {
    (
        line_spacing.clamp(RUTT_ETRA_MIN_SPACING, RUTT_ETRA_MAX_SPACING),
        safe_f32(depth, RUTT_ETRA_DEFAULT_DEPTH)
            .clamp(RUTT_ETRA_MIN_DEPTH, RUTT_ETRA_MAX_DEPTH),
        safe_f32(tilt_deg, RUTT_ETRA_DEFAULT_TILT)
            .clamp(RUTT_ETRA_MIN_TILT, RUTT_ETRA_MAX_TILT),
        safe_f32(yaw_deg, RUTT_ETRA_DEFAULT_YAW).clamp(RUTT_ETRA_MIN_YAW, RUTT_ETRA_MAX_YAW),
        line_thickness.clamp(RUTT_ETRA_MIN_THICKNESS, RUTT_ETRA_MAX_THICKNESS),
        style.min(RUTT_ETRA_MAX_STYLE),
        safe_f32(bg_fade, RUTT_ETRA_DEFAULT_BG_FADE).clamp(0.0, 1.0),
    )
}

// 2. Sonification (Audio DSP)
pub const SONIFICATION_MAX_DSP_MODE: u8 = 4;
pub const SONIFICATION_DEFAULT_DSP_MODE: u8 = 0;
pub const SONIFICATION_DEFAULT_INTENSITY: f32 = 0.65;
pub const SONIFICATION_MIN_DELAY_MS: u32 = 1;
pub const SONIFICATION_MAX_DELAY_MS: u32 = 200;
pub const SONIFICATION_DEFAULT_DELAY_MS: u32 = 24;
pub const SONIFICATION_MAX_CHANNEL_MODE: u8 = 2;
pub const SONIFICATION_DEFAULT_CHANNEL_MODE: u8 = 0;
pub const SONIFICATION_DEFAULT_MIX: f32 = 1.0;

pub fn sanitize_sonification(
    dsp_mode: u8,
    intensity: f32,
    delay_ms: u32,
    channel_mode: u8,
    mix: f32,
) -> (u8, f32, u32, u8, f32) {
    (
        dsp_mode.min(SONIFICATION_MAX_DSP_MODE),
        safe_f32(intensity, SONIFICATION_DEFAULT_INTENSITY).clamp(0.0, 1.0),
        delay_ms.clamp(SONIFICATION_MIN_DELAY_MS, SONIFICATION_MAX_DELAY_MS),
        channel_mode.min(SONIFICATION_MAX_CHANNEL_MODE),
        safe_f32(mix, SONIFICATION_DEFAULT_MIX).clamp(0.0, 1.0),
    )
}

// 3. Delaunay Low-Poly
pub const LOW_POLY_MIN_POINTS: u32 = 40;
pub const LOW_POLY_MAX_POINTS: u32 = 3000;
pub const LOW_POLY_DEFAULT_POINTS: u32 = 400;
pub const LOW_POLY_DEFAULT_EDGE_BIAS: f32 = 0.75;
pub const LOW_POLY_DEFAULT_WIREFRAME: f32 = 0.0;
pub const LOW_POLY_DEFAULT_SEED: u32 = 42;

pub fn sanitize_low_poly(point_count: u32, edge_bias: f32, wireframe: f32) -> (u32, f32, f32) {
    (
        point_count.clamp(LOW_POLY_MIN_POINTS, LOW_POLY_MAX_POINTS),
        safe_f32(edge_bias, LOW_POLY_DEFAULT_EDGE_BIAS).clamp(0.0, 1.0),
        safe_f32(wireframe, LOW_POLY_DEFAULT_WIREFRAME).clamp(0.0, 1.0),
    )
}

// 4. Flow-Field Line Art
pub const FLOW_FIELD_MIN_AGENTS: u32 = 50;
pub const FLOW_FIELD_MAX_AGENTS: u32 = 4000;
pub const FLOW_FIELD_DEFAULT_AGENTS: u32 = 800;
pub const FLOW_FIELD_MIN_STEPS: u32 = 10;
pub const FLOW_FIELD_MAX_STEPS: u32 = 200;
pub const FLOW_FIELD_DEFAULT_STEPS: u32 = 60;
pub const FLOW_FIELD_MIN_WIDTH: f32 = 0.5;
pub const FLOW_FIELD_MAX_WIDTH: f32 = 4.0;
pub const FLOW_FIELD_DEFAULT_WIDTH: f32 = 1.2;
pub const FLOW_FIELD_MAX_MODE: u8 = 2;
pub const FLOW_FIELD_DEFAULT_MODE: u8 = 0;
pub const FLOW_FIELD_MAX_BACKDROP: u8 = 2;
pub const FLOW_FIELD_DEFAULT_BACKDROP: u8 = 0;
pub const FLOW_FIELD_DEFAULT_SEED: u32 = 7;

pub fn sanitize_flow_field(
    agent_count: u32,
    steps: u32,
    line_width: f32,
    flow_mode: u8,
    backdrop: u8,
) -> (u32, u32, f32, u8, u8) {
    (
        agent_count.clamp(FLOW_FIELD_MIN_AGENTS, FLOW_FIELD_MAX_AGENTS),
        steps.clamp(FLOW_FIELD_MIN_STEPS, FLOW_FIELD_MAX_STEPS),
        safe_f32(line_width, FLOW_FIELD_DEFAULT_WIDTH)
            .clamp(FLOW_FIELD_MIN_WIDTH, FLOW_FIELD_MAX_WIDTH),
        flow_mode.min(FLOW_FIELD_MAX_MODE),
        backdrop.min(FLOW_FIELD_MAX_BACKDROP),
    )
}

// 5. Primitive Shape Reconstruct
pub const PRIMITIVE_MIN_SHAPES: u32 = 10;
pub const PRIMITIVE_MAX_SHAPES: u32 = 400;
pub const PRIMITIVE_DEFAULT_SHAPES: u32 = 120;
pub const PRIMITIVE_MAX_KIND: u8 = 3;
pub const PRIMITIVE_DEFAULT_KIND: u8 = 0;
pub const PRIMITIVE_MIN_OPACITY: f32 = 0.2;
pub const PRIMITIVE_MAX_OPACITY: f32 = 1.0;
pub const PRIMITIVE_DEFAULT_OPACITY: f32 = 0.65;
pub const PRIMITIVE_DEFAULT_SEED: u32 = 1;

pub fn sanitize_primitive_shapes(shape_count: u32, shape_kind: u8, opacity: f32) -> (u32, u8, f32) {
    (
        shape_count.clamp(PRIMITIVE_MIN_SHAPES, PRIMITIVE_MAX_SHAPES),
        shape_kind.min(PRIMITIVE_MAX_KIND),
        safe_f32(opacity, PRIMITIVE_DEFAULT_OPACITY)
            .clamp(PRIMITIVE_MIN_OPACITY, PRIMITIVE_MAX_OPACITY),
    )
}

// 6. Keyed Pixel Encrypt
pub const PIXEL_ENCRYPT_MAX_KEY: u32 = 999_999;
pub const PIXEL_ENCRYPT_DEFAULT_KEY: u32 = 1337;
pub const PIXEL_ENCRYPT_MIN_BLOCK: u32 = 1;
pub const PIXEL_ENCRYPT_MAX_BLOCK: u32 = 128;
pub const PIXEL_ENCRYPT_DEFAULT_BLOCK: u32 = 16;
pub const PIXEL_ENCRYPT_MAX_MODE: u8 = 2;
pub const PIXEL_ENCRYPT_DEFAULT_MODE: u8 = 0;
pub const PIXEL_ENCRYPT_DEFAULT_DECRYPT: bool = false;

pub fn sanitize_pixel_encrypt(key: u32, block_size: u32, mode: u8) -> (u32, u32, u8) {
    (
        key.min(PIXEL_ENCRYPT_MAX_KEY),
        block_size.clamp(PIXEL_ENCRYPT_MIN_BLOCK, PIXEL_ENCRYPT_MAX_BLOCK),
        mode.min(PIXEL_ENCRYPT_MAX_MODE),
    )
}

// 7. C64 Attribute-Cell Dither
pub const C64_MAX_MODE: u8 = 2;
pub const C64_DEFAULT_MODE: u8 = 0;
pub const C64_MAX_DITHER: u8 = 2;
pub const C64_DEFAULT_DITHER: u8 = 0;
pub const C64_DEFAULT_STRENGTH: f32 = 0.75;

pub fn sanitize_c64_dither(mode: u8, dither: u8, dither_strength: f32) -> (u8, u8, f32) {
    (
        mode.min(C64_MAX_MODE),
        dither.min(C64_MAX_DITHER),
        safe_f32(dither_strength, C64_DEFAULT_STRENGTH).clamp(0.0, 1.0),
    )
}

// 8. Raw Stride / Format Bend
pub const RAW_FORMAT_MAX_MODE: u8 = 3;
pub const RAW_FORMAT_DEFAULT_MODE: u8 = 0;
pub const RAW_FORMAT_MIN_OFFSET: i32 = -64;
pub const RAW_FORMAT_MAX_OFFSET: i32 = 64;
pub const RAW_FORMAT_DEFAULT_OFFSET: i32 = 0;
pub const RAW_FORMAT_MIN_SKEW: i32 = -32;
pub const RAW_FORMAT_MAX_SKEW: i32 = 32;
pub const RAW_FORMAT_DEFAULT_SKEW: i32 = 0;
pub const RAW_FORMAT_DEFAULT_MIX: f32 = 1.0;

pub fn sanitize_raw_format_bend(
    format_mode: u8,
    byte_offset: i32,
    stride_skew: i32,
    mix: f32,
) -> (u8, i32, i32, f32) {
    (
        format_mode.min(RAW_FORMAT_MAX_MODE),
        byte_offset.clamp(RAW_FORMAT_MIN_OFFSET, RAW_FORMAT_MAX_OFFSET),
        stride_skew.clamp(RAW_FORMAT_MIN_SKEW, RAW_FORMAT_MAX_SKEW),
        safe_f32(mix, RAW_FORMAT_DEFAULT_MIX).clamp(0.0, 1.0),
    )
}

// ============================================================================
// Shared deterministic helpers
// ============================================================================

#[inline]
fn safe_f32(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

#[inline]
fn luma01(p: Rgba8) -> f32 {
    (0.2126 * f32::from(p.r) + 0.7152 * f32::from(p.g) + 0.0722 * f32::from(p.b)) / 255.0
}

#[inline]
fn to_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

#[inline]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    to_u8(f32::from(a) + (f32::from(b) - f32::from(a)) * t)
}

struct Rng(u64);

impl Rng {
    #[inline]
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let mut z = self.0;
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    #[inline]
    fn range_usize(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }

    #[inline]
    fn signed_f32(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

fn build_permutation(len: usize, seed: u64) -> Vec<usize> {
    let mut perm: Vec<usize> = (0..len).collect();
    let mut rng = Rng::new(seed);
    for i in (1..len).rev() {
        let j = rng.range_usize(i + 1);
        perm.swap(i, j);
    }
    perm
}

fn invert_permutation(perm: &[usize]) -> Vec<usize> {
    let mut inv = vec![0usize; perm.len()];
    for (i, &p) in perm.iter().enumerate() {
        inv[p] = i;
    }
    inv
}

fn compute_sobel_grid(surface: &Surface, max_dim: usize) -> (usize, usize, Vec<f32>, Vec<f32>) {
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let scale = (w.max(h) as f32 / max_dim as f32).max(1.0);
    let gw = ((w as f32 / scale).round() as usize).clamp(2, w.max(2));
    let gh = ((h as f32 / scale).round() as usize).clamp(2, h.max(2));
    let src = surface.pixels();

    let mut luma = vec![0.0_f32; gw * gh];
    par_rows_mut(&mut luma, gw, gh, |gy, row| {
        let sy = ((gy * h) / gh).min(h - 1);
        let srow = &src[sy * w..(sy + 1) * w];
        for (gx, dst) in row.iter_mut().enumerate() {
            let sx = ((gx * w) / gw).min(w - 1);
            *dst = luma01(srow[sx]);
        }
    });

    let mut grad_x = vec![0.0_f32; gw * gh];
    let mut grad_y = vec![0.0_f32; gw * gh];
    let luma_ref = &luma;
    let sample_l = |x: i32, y: i32| -> f32 {
        let cx = x.clamp(0, gw as i32 - 1) as usize;
        let cy = y.clamp(0, gh as i32 - 1) as usize;
        luma_ref[cy * gw + cx]
    };

    for y in 0..gh {
        let yi = y as i32;
        for x in 0..gw {
            let xi = x as i32;
            let tl = sample_l(xi - 1, yi - 1);
            let tc = sample_l(xi, yi - 1);
            let tr = sample_l(xi + 1, yi - 1);
            let ml = sample_l(xi - 1, yi);
            let mr = sample_l(xi + 1, yi);
            let bl = sample_l(xi - 1, yi + 1);
            let bc = sample_l(xi, yi + 1);
            let br = sample_l(xi + 1, yi + 1);
            let idx = y * gw + x;
            grad_x[idx] = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
            grad_y[idx] = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
        }
    }
    (gw, gh, grad_x, grad_y)
}

#[inline]
fn sample_bilinear(src: &[Rgba8], w: usize, h: usize, x: f32, y: f32) -> [f32; 3] {
    let cx = x.clamp(0.0, (w - 1) as f32);
    let cy = y.clamp(0.0, (h - 1) as f32);
    let x0 = cx.floor() as usize;
    let y0 = cy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;
    let p00 = src[y0 * w + x0];
    let p10 = src[y0 * w + x1];
    let p01 = src[y1 * w + x0];
    let p11 = src[y1 * w + x1];
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    [
        f32::from(p00.r) * w00
            + f32::from(p10.r) * w10
            + f32::from(p01.r) * w01
            + f32::from(p11.r) * w11,
        f32::from(p00.g) * w00
            + f32::from(p10.g) * w10
            + f32::from(p01.g) * w01
            + f32::from(p11.g) * w11,
        f32::from(p00.b) * w00
            + f32::from(p10.b) * w10
            + f32::from(p01.b) * w01
            + f32::from(p11.b) * w11,
    ]
}

// ============================================================================
// 1. Rutt-Etra Scanline Displacement
// ============================================================================

/// Projects horizontal scanlines into 3D using pixel luma as Z-displacement.
/// `style == 0` performs back-to-front hidden-line occlusion against a horizon buffer.
pub fn rutt_etra(
    input: &Surface,
    line_spacing: u32,
    depth: f32,
    tilt_deg: f32,
    yaw_deg: f32,
    line_thickness: u32,
    style: u8,
    bg_fade: f32,
) -> Surface {
    if input.is_empty() {
        return input.clone();
    }
    let (spacing, depth, tilt_deg, yaw_deg, thickness, style, bg_fade) = sanitize_rutt_etra(
        line_spacing,
        depth,
        tilt_deg,
        yaw_deg,
        line_thickness,
        style,
        bg_fade,
    );
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src = input.pixels();
    let mut out = vec![Rgba8::BLACK; w * h];

    // Prepare backdrop (preserving alpha from source)
    par_rows_mut(&mut out, w, h, |y, row| {
        let srow = &src[y * w..(y + 1) * w];
        for (dst, &sp) in row.iter_mut().zip(srow.iter()) {
            let fade = if style == 2 { bg_fade * 0.45 } else { bg_fade };
            if fade > 0.001 {
                *dst = Rgba8::new(
                    to_u8(f32::from(sp.r) * fade),
                    to_u8(f32::from(sp.g) * fade),
                    to_u8(f32::from(sp.b) * fade),
                    sp.a,
                );
            } else {
                *dst = Rgba8::new(0, 0, 0, sp.a);
            }
        }
    });

    let cx = (w - 1) as f32 * 0.5;
    let cy = (h - 1) as f32 * 0.5;
    let tilt = tilt_deg.to_radians();
    let yaw = yaw_deg.to_radians();
    let cos_t = tilt.cos();
    let sin_t = tilt.sin();
    let cos_y = yaw.cos();
    let sin_y = yaw.sin();
    let fov = (w.max(h) as f32 * 1.45).max(160.0);
    let step_y = spacing as usize;
    let step_x = if w > 1280 { 2usize } else { 1usize };
    let half_thick = (thickness as i32 - 1) / 2;

    // Collect scanline indices ordered front-to-back for horizon occlusion.
    let mut rows: Vec<usize> = (0..h).step_by(step_y).collect();
    if rows.last().copied() != Some(h - 1) && h > 1 {
        rows.push(h - 1);
    }
    if style == 0 && tilt_deg >= 0.0 {
        // Bottom rows are closer when tilted forward; process front-to-back.
        rows.reverse();
    }

    // `horizon[x]` holds the highest (smallest y) scanline drawn so far at screen column x.
    // For occluded CRT mode, only draw pixels strictly above the horizon, then raise horizon.
    let mut horizon = vec![h as i32 + 100; w];
    let mut next_horizon = if style == 0 {
        vec![h as i32 + 100; w]
    } else {
        Vec::new()
    };
    let scale_depth = depth * (h as f32 / 360.0).clamp(0.4, 3.0);

    let plot_pixel = |buf: &mut [Rgba8], px: i32, py: i32, col: [f32; 3], cov: f32, additive: bool| {
        if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 || cov <= 0.004 {
            return;
        }
        let idx = py as usize * w + px as usize;
        let dst = &mut buf[idx];
        if additive {
            dst.r = to_u8(f32::from(dst.r) + col[0] * cov);
            dst.g = to_u8(f32::from(dst.g) + col[1] * cov);
            dst.b = to_u8(f32::from(dst.b) + col[2] * cov);
        } else {
            let k = cov.clamp(0.0, 1.0);
            dst.r = to_u8(f32::from(dst.r) * (1.0 - k) + col[0] * k);
            dst.g = to_u8(f32::from(dst.g) * (1.0 - k) + col[1] * k);
            dst.b = to_u8(f32::from(dst.b) * (1.0 - k) + col[2] * k);
        }
    };

    let sample_count = (w + step_x - 1) / step_x;
    let mut proj = vec![(0.0_f32, 0.0_f32, [0.0_f32; 3]); sample_count];

    for &sy in &rows {
        let srow = &src[sy * w..(sy + 1) * w];
        let y0 = sy as f32 - cy;
        for (i, slot) in proj.iter_mut().enumerate() {
            let sx = (i * step_x).min(w - 1);
            let p = srow[sx];
            let lum = luma01(p);
            let x0 = sx as f32 - cx;
            let z0 = (lum - 0.5) * scale_depth * 2.0;

            // Rotate around Y (yaw)
            let xr = x0 * cos_y + z0 * sin_y;
            let zr = -x0 * sin_y + z0 * cos_y;
            // Rotate around X (tilt) and lift peaks upward
            let yr = y0 * cos_t - zr * sin_t - lum * scale_depth;
            let zf = y0 * sin_t + zr * cos_t;

            let persp = fov / (fov + zf).max(fov * 0.25);
            let px = cx + xr * persp;
            let py = cy + yr * persp;

            let col = match style {
                2 => {
                    // Neon phosphor: boost saturation/brightness and slight cyan/magenta tint by luma
                    let boost = 0.35 + lum * 1.15;
                    [
                        (f32::from(p.r) * boost + 45.0 * lum).min(255.0),
                        (f32::from(p.g) * boost + 18.0 * lum).min(255.0),
                        (f32::from(p.b) * boost + 70.0 * lum).min(255.0),
                    ]
                }
                1 => {
                    let boost = 0.45 + lum * 0.85;
                    [
                        (f32::from(p.r) * boost).min(255.0),
                        (f32::from(p.g) * boost).min(255.0),
                        (f32::from(p.b) * boost).min(255.0),
                    ]
                }
                _ => [
                    (f32::from(p.r) * (0.28 + lum * 0.88)).min(255.0),
                    (f32::from(p.g) * (0.28 + lum * 0.88)).min(255.0),
                    (f32::from(p.b) * (0.28 + lum * 0.88)).min(255.0),
                ],
            };
            *slot = (px, py, col);
        }

        // Snapshot horizon update for this scanline so consecutive segments don't self-occlude.
        if style == 0 {
            next_horizon.copy_from_slice(&horizon);
        }

        let additive = style != 0;
        for i in 0..proj.len().saturating_sub(1) {
            let (x0, y0, c0) = proj[i];
            let (x1, y1, c1) = proj[i + 1];
            let dx = x1 - x0;
            let dy = y1 - y0;
            let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as usize;
            let inv_steps = 1.0 / steps as f32;
            for s in 0..=steps {
                let t = s as f32 * inv_steps;
                let fx = x0 + dx * t;
                let fy = y0 + dy * t;
                let ix = fx.round() as i32;
                let iy = fy.floor() as i32;
                if ix < 0 || ix >= w as i32 {
                    continue;
                }
                if style == 0 && iy >= horizon[ix as usize] {
                    continue;
                }
                let col = [
                    c0[0] + (c1[0] - c0[0]) * t,
                    c0[1] + (c1[1] - c0[1]) * t,
                    c0[2] + (c1[2] - c0[2]) * t,
                ];
                let frac = fy - fy.floor();
                if thickness == 1 {
                    plot_pixel(&mut out, ix, iy, col, 1.0 - frac * 0.65, additive);
                    if style != 0 || iy + 1 < horizon[ix as usize] {
                        plot_pixel(&mut out, ix, iy + 1, col, frac * 0.85, additive);
                    }
                } else {
                    for ot in -half_thick..=(thickness as i32 - 1 - half_thick) {
                        let py = iy + ot;
                        if style == 0 && py >= horizon[ix as usize] {
                            continue;
                        }
                        plot_pixel(&mut out, ix, py, col, 0.92, additive);
                    }
                }
                if style == 2 {
                    // Subtle vertical phosphor halo
                    plot_pixel(&mut out, ix, iy - 1, col, 0.24, true);
                    plot_pixel(&mut out, ix, iy + thickness as i32, col, 0.24, true);
                }
                if style == 0 && iy < next_horizon[ix as usize] {
                    next_horizon[ix as usize] = iy;
                }
            }
        }
        if style == 0 {
            std::mem::swap(&mut horizon, &mut next_horizon);
        }
    }

    Surface::from_pixels(input.width(), input.height(), out).expect("rutt_etra size")
}

// ============================================================================
// 2. Sonification (Audio DSP on pixel scanlines)
// ============================================================================

fn apply_audio_dsp_1d(samples: &mut [f32], dsp_mode: u8, intensity: f32, delay_samples: usize) {
    let n = samples.len();
    if n == 0 || intensity <= 0.001 {
        return;
    }
    let delay = delay_samples.clamp(1, (n / 2).max(1));

    match dsp_mode {
        // 0: Echo (feedback delay line)
        0 => {
            let mut buf = vec![0.0_f32; delay];
            let mut idx = 0usize;
            let feedback = (0.15 + intensity * 0.72).clamp(0.0, 0.88);
            let wet = 0.25 + intensity * 0.65;
            for s in samples.iter_mut() {
                let dry = *s;
                let delayed = buf[idx];
                let out = (dry + delayed * wet).clamp(-1.0, 1.0);
                buf[idx] = (dry + delayed * feedback).clamp(-1.0, 1.0);
                idx += 1;
                if idx == delay {
                    idx = 0;
                }
                *s = out;
            }
        }
        // 1: Phaser (4-stage first-order allpass cascade with LFO)
        1 => {
            let mut z = [0.0_f32; 4];
            let lfo_rate = TAU * (1.0 + intensity * 5.0) / n.max(1) as f32;
            let mut fb_sample = 0.0_f32;
            let fb_gain = intensity * 0.68;
            let depth = 0.25 + intensity * 0.65;
            for (i, s) in samples.iter_mut().enumerate() {
                let dry = *s;
                let lfo = 0.5 + 0.5 * (i as f32 * lfo_rate + (delay as f32 * 0.13)).sin();
                let a = (0.15 + lfo * 0.72).clamp(0.05, 0.92);
                let mut x = (dry + fb_sample * fb_gain).clamp(-1.0, 1.0);
                for st in &mut z {
                    let y = -a * x + *st;
                    *st = x + a * y;
                    x = y;
                }
                fb_sample = x;
                *s = (dry * (1.0 - depth * 0.5) + x * depth).clamp(-1.0, 1.0);
            }
        }
        // 2: Reverb (Schroeder 2 parallel comb filters + 1 series allpass)
        2 => {
            let d1 = delay.max(3);
            let d2 = ((delay as f32 * 1.37).round() as usize).clamp(5, (n / 2).max(5));
            let da = ((delay as f32 * 0.43).round() as usize).clamp(2, (n / 3).max(2));
            let mut c1 = vec![0.0_f32; d1];
            let mut c2 = vec![0.0_f32; d2];
            let mut ap = vec![0.0_f32; da];
            let (mut i1, mut i2, mut ia) = (0usize, 0usize, 0usize);
            let g1 = 0.42 + intensity * 0.42;
            let g2 = 0.36 + intensity * 0.44;
            let ga = 0.5;
            let wet = 0.2 + intensity * 0.72;
            for s in samples.iter_mut() {
                let dry = *s;
                let y1 = c1[i1];
                let y2 = c2[i2];
                c1[i1] = (dry + y1 * g1).clamp(-1.0, 1.0);
                c2[i2] = (dry + y2 * g2).clamp(-1.0, 1.0);
                i1 += 1;
                if i1 == d1 {
                    i1 = 0;
                }
                i2 += 1;
                if i2 == d2 {
                    i2 = 0;
                }
                let comb_sum = 0.5 * (y1 + y2);
                let buf_a = ap[ia];
                let ap_out = -ga * comb_sum + buf_a;
                ap[ia] = (comb_sum + ga * ap_out).clamp(-1.0, 1.0);
                ia += 1;
                if ia == da {
                    ia = 0;
                }
                *s = (dry * (1.0 - wet * 0.45) + ap_out * wet).clamp(-1.0, 1.0);
            }
        }
        // 3: Filter (resonant state-variable lowpass/highpass morph)
        3 => {
            let cutoff = (0.04 + (1.0 - intensity) * 0.42).clamp(0.02, 0.55);
            let f = 2.0 * (PI * cutoff * 0.5).sin().clamp(0.02, 0.85);
            let q = (1.0 - intensity * 0.82).clamp(0.14, 1.0);
            let mut low = 0.0_f32;
            let mut band = 0.0_f32;
            let high_mix = (delay_samples as f32 / 200.0).clamp(0.0, 1.0);
            for s in samples.iter_mut() {
                let x = *s;
                low += f * band;
                let high = x - low - q * band;
                band += f * high;
                let y = low * (1.0 - high_mix) + (high * 1.4) * high_mix;
                *s = y.clamp(-1.0, 1.0);
            }
        }
        // 4: BitCrush + RingMod
        _ => {
            let steps = (16.0 - intensity * 13.0).max(2.0);
            let freq = TAU * (2.0 + (delay_samples as f32 * 0.25)) / n.max(1) as f32;
            let wet = 0.25 + intensity * 0.75;
            for (i, s) in samples.iter_mut().enumerate() {
                let dry = *s;
                let carrier = (i as f32 * freq).sin();
                let ring = dry * (1.0 - wet * 0.65 + carrier * wet * 0.85);
                let crushed = (ring * steps).round() / steps;
                *s = (dry * (1.0 - wet) + crushed * wet).clamp(-1.0, 1.0);
            }
        }
    }
}

/// Treats each horizontal scanline as a 1D audio signal and applies DSP effects.
pub fn sonification(
    input: &Surface,
    dsp_mode: u8,
    intensity: f32,
    delay_ms: u32,
    channel_mode: u8,
    mix: f32,
) -> Surface {
    if input.is_empty() {
        return input.clone();
    }
    let (dsp_mode, intensity, delay_ms, channel_mode, mix) =
        sanitize_sonification(dsp_mode, intensity, delay_ms, channel_mode, mix);
    if mix <= 0.001 || intensity <= 0.001 {
        return input.clone();
    }
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src = input.pixels();
    let mut out = input.clone();

    // Scale delay proportionally to row width so thumbnails & 1080p match visually.
    let delay_samples = ((delay_ms as f32 / 200.0) * (w as f32 * 0.35)).round() as usize;
    let delay_samples = delay_samples.max(2);

    let workers = crate::parallel::worker_count(w * h, h);
    let rows_per_band = if workers <= 1 {
        h
    } else {
        h.div_ceil((workers * 4).min(h))
    };
    let inv_127_5 = 1.0 / 127.5;
    par_chunks_mut(out.pixels_mut(), rows_per_band * w, |band_idx, band_out| {
        let y_start = band_idx * rows_per_band;
        let mut ch = if channel_mode == 0 {
            vec![0.0_f32; w]
        } else {
            Vec::new()
        };
        let mut stream = if channel_mode == 1 {
            vec![0.0_f32; w * 3]
        } else {
            Vec::new()
        };
        let mut lum = if channel_mode != 0 && channel_mode != 1 {
            vec![0.0_f32; w]
        } else {
            Vec::new()
        };
        let mut orig_lum = if channel_mode != 0 && channel_mode != 1 {
            vec![0.0_f32; w]
        } else {
            Vec::new()
        };
        for (local_y, row_out) in band_out.chunks_exact_mut(w).enumerate() {
            let y = y_start + local_y;
            let row_in = &src[y * w..(y + 1) * w];
            match channel_mode {
                // 0: Planar RGB
                0 => {
                    for c in 0..3 {
                        for (x, p) in row_in.iter().enumerate() {
                            let byte = match c {
                                0 => p.r,
                                1 => p.g,
                                _ => p.b,
                            };
                            ch[x] = (f32::from(byte) * inv_127_5) - 1.0;
                        }
                        // Slight per-channel phase/delay spread for analog tape color fringing
                        let ch_delay = delay_samples + c * (delay_samples / 7).max(1);
                        apply_audio_dsp_1d(&mut ch, dsp_mode, intensity, ch_delay);
                        for (x, dst) in row_out.iter_mut().enumerate() {
                            let processed = to_u8((ch[x] + 1.0) * 127.5);
                            match c {
                                0 => dst.r = lerp_u8(row_in[x].r, processed, mix),
                                1 => dst.g = lerp_u8(row_in[x].g, processed, mix),
                                _ => dst.b = lerp_u8(row_in[x].b, processed, mix),
                            }
                            dst.a = row_in[x].a;
                        }
                    }
                }
                // 1: Interleaved RGB (causes authentic cross-channel audio bleeding!)
                1 => {
                    for (x, p) in row_in.iter().enumerate() {
                        stream[x * 3] = (f32::from(p.r) * inv_127_5) - 1.0;
                        stream[x * 3 + 1] = (f32::from(p.g) * inv_127_5) - 1.0;
                        stream[x * 3 + 2] = (f32::from(p.b) * inv_127_5) - 1.0;
                    }
                    apply_audio_dsp_1d(&mut stream, dsp_mode, intensity, delay_samples * 3);
                    for (x, dst) in row_out.iter_mut().enumerate() {
                        let r = to_u8((stream[x * 3] + 1.0) * 127.5);
                        let g = to_u8((stream[x * 3 + 1] + 1.0) * 127.5);
                        let b = to_u8((stream[x * 3 + 2] + 1.0) * 127.5);
                        dst.r = lerp_u8(row_in[x].r, r, mix);
                        dst.g = lerp_u8(row_in[x].g, g, mix);
                        dst.b = lerp_u8(row_in[x].b, b, mix);
                        dst.a = row_in[x].a;
                    }
                }
                // 2: Luma Only (applies DSP delta onto brightness, preserving hue feel)
                _ => {
                    for (x, p) in row_in.iter().enumerate() {
                        let l = luma01(*p) * 2.0 - 1.0;
                        lum[x] = l;
                        orig_lum[x] = l;
                    }
                    apply_audio_dsp_1d(&mut lum, dsp_mode, intensity, delay_samples);
                    for (x, dst) in row_out.iter_mut().enumerate() {
                        let delta = (lum[x] - orig_lum[x]) * 127.5;
                        let r = to_u8(f32::from(row_in[x].r) + delta);
                        let g = to_u8(f32::from(row_in[x].g) + delta);
                        let b = to_u8(f32::from(row_in[x].b) + delta);
                        dst.r = lerp_u8(row_in[x].r, r, mix);
                        dst.g = lerp_u8(row_in[x].g, g, mix);
                        dst.b = lerp_u8(row_in[x].b, b, mix);
                        dst.a = row_in[x].a;
                    }
                }
            }
        }
    });

    out
}

// ============================================================================
// 3. Delaunay Triangulation / Low-Poly
// ============================================================================

#[derive(Clone, Copy)]
struct Tri {
    a: usize,
    b: usize,
    c: usize,
    cx: f64,
    cy: f64,
    r2: f64,
}

fn make_tri(pts: &[[f64; 2]], a: usize, b: usize, c: usize) -> Option<Tri> {
    let [ax, ay] = pts[a];
    let [bx, by] = pts[b];
    let [cx, cy] = pts[c];
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1e-9 {
        return None;
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    let r2 = (ax - ux) * (ax - ux) + (ay - uy) * (ay - uy);
    if !r2.is_finite() {
        return None;
    }
    Some(Tri {
        a,
        b,
        c,
        cx: ux,
        cy: uy,
        r2,
    })
}

fn bowyer_watson(pts: &[[f64; 2]], w: f64, h: f64) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    let mut all = pts.to_vec();
    let max_dim = w.max(h).max(1.0) * 12.0;
    let s0 = all.len();
    all.push([-max_dim, -max_dim]);
    all.push([max_dim * 2.5, -max_dim]);
    all.push([-max_dim, max_dim * 2.5]);

    let mut tris = Vec::with_capacity(n * 2 + 8);
    if let Some(super_tri) = make_tri(&all, s0, s0 + 1, s0 + 2) {
        tris.push(super_tri);
    }

    let mut bad_flags = Vec::new();
    let mut edges: Vec<(usize, usize)> = Vec::new();

    for pi in 0..n {
        let [px, py] = all[pi];
        bad_flags.clear();
        bad_flags.resize(tris.len(), false);
        edges.clear();

        let mut any_bad = false;
        for (ti, tri) in tris.iter().enumerate() {
            let dx = px - tri.cx;
            let dy = py - tri.cy;
            if dx * dx + dy * dy <= tri.r2 * (1.0 + 1e-10) {
                bad_flags[ti] = true;
                any_bad = true;
                edges.push((tri.a, tri.b));
                edges.push((tri.b, tri.c));
                edges.push((tri.c, tri.a));
            }
        }
        if !any_bad {
            continue;
        }

        // Remove bad triangles
        let mut keep = 0usize;
        for ti in 0..tris.len() {
            if !bad_flags[ti] {
                tris[keep] = tris[ti];
                keep += 1;
            }
        }
        tris.truncate(keep);

        // Find unique boundary edges (appearing exactly once)
        for edge in &mut edges {
            if edge.0 > edge.1 {
                std::mem::swap(&mut edge.0, &mut edge.1);
            }
        }
        edges.sort_unstable();
        let mut i = 0usize;
        while i < edges.len() {
            let e = edges[i];
            let mut j = i + 1;
            while j < edges.len() && edges[j] == e {
                j += 1;
            }
            if j == i + 1
                && let Some(t) = make_tri(&all, e.0, e.1, pi)
            {
                tris.push(t);
            }
            i = j;
        }
    }

    tris.into_iter()
        .filter(|t| t.a < s0 && t.b < s0 && t.c < s0)
        .map(|t| [t.a, t.b, t.c])
        .collect()
}

/// Edge-biased Delaunay triangulation filled with each triangle's average source RGB.
pub fn low_poly(
    input: &Surface,
    point_count: u32,
    edge_bias: f32,
    wireframe: f32,
    seed: u32,
) -> Surface {
    if input.is_empty() {
        return input.clone();
    }
    let w = input.width() as usize;
    let h = input.height() as usize;
    if w < 2 || h < 2 {
        return input.clone();
    }
    let (point_count, edge_bias, wireframe) = sanitize_low_poly(point_count, edge_bias, wireframe);
    let src = input.pixels();
    let wf = (w - 1) as f64;
    let hf = (h - 1) as f64;

    // 1. Edge magnitude grid for adaptive point placement
    let (gw, gh, gx, gy) = compute_sobel_grid(input, 280);
    let mut mag = vec![0.0_f32; gw * gh];
    let mut max_mag = 1e-4_f32;
    for i in 0..mag.len() {
        let m = (gx[i] * gx[i] + gy[i] * gy[i]).sqrt();
        mag[i] = m;
        if m > max_mag {
            max_mag = m;
        }
    }

    // 2. Corners + border anchors so triangulation covers the entire canvas cleanly
    let mut rng = Rng::new((seed as u64) ^ 0xA24B_AED4_963E_E407);
    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(point_count as usize + 64);
    pts.push([0.0, 0.0]);
    pts.push([wf, 0.0]);
    pts.push([wf, hf]);
    pts.push([0.0, hf]);

    let border_per_side = ((point_count as f32).sqrt() * 0.45).round().clamp(2.0, 24.0) as usize;
    for i in 1..border_per_side {
        let t = i as f64 / border_per_side as f64;
        let j1 = (rng.signed_f32() as f64) * (0.25 / border_per_side as f64);
        let j2 = (rng.signed_f32() as f64) * (0.25 / border_per_side as f64);
        pts.push([(t + j1).clamp(0.01, 0.99) * wf, 0.0]);
        pts.push([(t + j2).clamp(0.01, 0.99) * wf, hf]);
        pts.push([0.0, (t + j2).clamp(0.01, 0.99) * hf]);
        pts.push([wf, (t + j1).clamp(0.01, 0.99) * hf]);
    }

    // 3. Stratified + edge-weighted interior vertices
    let target = point_count as usize;
    let mut attempts = 0usize;
    let max_attempts = target * 12;
    while pts.len() < target + 4 && attempts < max_attempts {
        attempts += 1;
        let u = rng.next_f32();
        let v = rng.next_f32();
        let gx_i = ((u * (gw - 1) as f32).round() as usize).min(gw - 1);
        let gy_i = ((v * (gh - 1) as f32).round() as usize).min(gh - 1);
        let norm_edge = (mag[gy_i * gw + gx_i] / max_mag).clamp(0.0, 1.0);
        let accept_prob = (1.0 - edge_bias) + edge_bias * (0.06 + norm_edge.powf(0.85) * 0.94);
        if rng.next_f32() <= accept_prob {
            pts.push([(u as f64) * wf, (v as f64) * hf]);
        }
    }
    while pts.len() < target.min(w * h) {
        pts.push([rng.next_f32() as f64 * wf, rng.next_f32() as f64 * hf]);
    }

    // 4. Bowyer-Watson triangulation
    let tris = bowyer_watson(&pts, wf, hf);
    if tris.is_empty() {
        return input.clone();
    }

    // 5. Precompute triangle descriptors (parallel fill sampling) and rasterize by horizontal row bands.
    #[derive(Clone, Copy)]
    struct TriDraw {
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        cx: f32,
        cy: f32,
        area_abs: f32,
        inv_area: f32,
        min_x: i32,
        max_x: i32,
        min_y: i32,
        max_y: i32,
        fill: [u8; 3],
        inv_len_bc: f32,
        inv_len_ca: f32,
        inv_len_ab: f32,
    }

    let wi = w as i32;
    let hi = h as i32;
    let mut prepared: Vec<Option<TriDraw>> = vec![None; tris.len()];
    let pts_ref = &pts;
    let tris_ref = &tris;
    let tri_workers = crate::parallel::worker_count(tris.len() * 64, tris.len());
    let tri_chunk = if tri_workers <= 1 {
        tris.len().max(1)
    } else {
        tris.len().div_ceil(tri_workers * 2).max(16)
    };
    crate::parallel::par_chunks_mut(&mut prepared, tri_chunk, |chunk_idx, slice| {
        let base = chunk_idx * tri_chunk;
        for (offset, slot) in slice.iter_mut().enumerate() {
            let &[ia, ib, ic] = &tris_ref[base + offset];
            let [ax, ay] = pts_ref[ia];
            let [bx, by] = pts_ref[ib];
            let [cx, cy] = pts_ref[ic];
            let (ax, ay, bx, by, cx, cy) = (
                ax as f32, ay as f32, bx as f32, by as f32, cx as f32, cy as f32,
            );
            let area = (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
            let area_abs = area.abs();
            if area_abs < 1e-3 {
                continue;
            }
            let inv_area = 1.0 / area;

            let min_x = ax.min(bx).min(cx).floor().max(0.0) as i32;
            let max_x = ax.max(bx).max(cx).ceil().min((wi - 1) as f32) as i32;
            let min_y = ay.min(by).min(cy).floor().max(0.0) as i32;
            let max_y = ay.max(by).max(cy).ceil().min((hi - 1) as f32) as i32;
            if min_x > max_x || min_y > max_y {
                continue;
            }

            // Fast average RGB sampling (strided on large triangles)
            let box_w = (max_x - min_x + 1) as usize;
            let box_h = (max_y - min_y + 1) as usize;
            let sample_step = ((box_w * box_h) as f32 / 96.0).sqrt().ceil().max(1.0) as i32;
            let mut sr = 0u64;
            let mut sg = 0u64;
            let mut sb = 0u64;
            let mut count = 0u64;

            let mut y = min_y;
            while y <= max_y {
                let py = y as f32 + 0.5;
                let row_off = y as usize * w;
                let mut x = min_x;
                while x <= max_x {
                    let px = x as f32 + 0.5;
                    let w0 = ((bx - px) * (cy - py) - (by - py) * (cx - px)) * inv_area;
                    let w1 = ((cx - px) * (ay - py) - (cy - py) * (ax - px)) * inv_area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 >= -0.02 && w1 >= -0.02 && w2 >= -0.02 {
                        let p = src[row_off + x as usize];
                        sr += u64::from(p.r);
                        sg += u64::from(p.g);
                        sb += u64::from(p.b);
                        count += 1;
                    }
                    x += sample_step;
                }
                y += sample_step;
            }

            let fill = if count > 0 {
                [
                    (sr / count) as u8,
                    (sg / count) as u8,
                    (sb / count) as u8,
                ]
            } else {
                let mx = (((ax + bx + cx) / 3.0).round() as i32).clamp(0, wi - 1) as usize;
                let my = (((ay + by + cy) / 3.0).round() as i32).clamp(0, hi - 1) as usize;
                let p = src[my * w + mx];
                [p.r, p.g, p.b]
            };

            let len_ab = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt().max(1.0);
            let len_bc = ((cx - bx).powi(2) + (cy - by).powi(2)).sqrt().max(1.0);
            let len_ca = ((ax - cx).powi(2) + (ay - cy).powi(2)).sqrt().max(1.0);

            *slot = Some(TriDraw {
                ax,
                ay,
                bx,
                by,
                cx,
                cy,
                area_abs,
                inv_area,
                min_x,
                max_x,
                min_y,
                max_y,
                fill,
                inv_len_bc: 1.0 / len_bc,
                inv_len_ca: 1.0 / len_ca,
                inv_len_ab: 1.0 / len_ab,
            });
        }
    });

    let active_tris: Vec<TriDraw> = prepared.into_iter().flatten().collect();
    let mut out = src.to_vec();
    let draw_wire = wireframe > 0.005;
    let total_px = w * h;
    let workers = crate::parallel::worker_count(total_px, h);
    let band_h = if workers <= 1 {
        h
    } else {
        (h.div_ceil(workers * 4)).max(16)
    };
    let num_bands = h.div_ceil(band_h);
    let mut band_bins: Vec<Vec<u32>> = vec![Vec::new(); num_bands];
    for (ti, tri) in active_tris.iter().enumerate() {
        let b0 = (tri.min_y as usize) / band_h;
        let b1 = (tri.max_y as usize) / band_h;
        for bin in &mut band_bins[b0..=b1.min(num_bands - 1)] {
            bin.push(ti as u32);
        }
    }

    let active_ref = &active_tris;
    let bins_ref = &band_bins;
    crate::parallel::par_chunks_mut(&mut out, band_h * w, |band_idx, band_slice| {
        let band_y0 = (band_idx * band_h) as i32;
        let band_rows = (band_slice.len() / w) as i32;
        let band_y1 = band_y0 + band_rows - 1;
        for &ti in &bins_ref[band_idx] {
            let tri = &active_ref[ti as usize];
            let y0 = tri.min_y.max(band_y0);
            let y1 = tri.max_y.min(band_y1);
            let fill = tri.fill;
            let fill_r = f32::from(fill[0]);
            let fill_g = f32::from(fill[1]);
            let fill_b = f32::from(fill[2]);
            let dw0_dx = (tri.by - tri.cy) * tri.inv_area;
            let dw1_dx = (tri.cy - tri.ay) * tri.inv_area;
            let start_px = tri.min_x as f32 + 0.5;
            for py_i in y0..=y1 {
                let py = py_i as f32 + 0.5;
                let row_off = (py_i - band_y0) as usize * w;
                let row = &mut band_slice[row_off..row_off + w];
                let mut w0 = ((tri.bx - start_px) * (tri.cy - py)
                    - (tri.by - py) * (tri.cx - start_px))
                    * tri.inv_area;
                let mut w1 = ((tri.cx - start_px) * (tri.ay - py)
                    - (tri.cy - py) * (tri.ax - start_px))
                    * tri.inv_area;
                for px_i in tri.min_x..=tri.max_x {
                    let w2 = 1.0 - w0 - w1;
                    if w0 >= -0.005 && w1 >= -0.005 && w2 >= -0.005 {
                        let dst = &mut row[px_i as usize];
                        if draw_wire {
                            let d0 = w0 * tri.area_abs * tri.inv_len_bc;
                            let d1 = w1 * tri.area_abs * tri.inv_len_ca;
                            let d2 = w2 * tri.area_abs * tri.inv_len_ab;
                            let min_d = d0.min(d1).min(d2);
                            let edge = (1.0 - (min_d * (1.0 / 1.35))).clamp(0.0, 1.0) * wireframe;
                            dst.r = to_u8(fill_r * (1.0 - edge) + 255.0 * edge * 0.85);
                            dst.g = to_u8(fill_g * (1.0 - edge) + 255.0 * edge * 0.85);
                            dst.b = to_u8(fill_b * (1.0 - edge) + 255.0 * edge * 0.85);
                        } else {
                            dst.r = fill[0];
                            dst.g = fill[1];
                            dst.b = fill[2];
                        }
                    }
                    w0 += dw0_dx;
                    w1 += dw1_dx;
                }
            }
        }
    });

    Surface::from_pixels(input.width(), input.height(), out).expect("low_poly size")
}

// ============================================================================
// 4. Flow-Field / Edge-Following Line Art (Chromata-style)
// ============================================================================

#[inline]
fn curl_angle(x: f32, y: f32, seed: f32) -> f32 {
    let a = (x * 0.017 + seed).sin() * (y * 0.013 - seed * 0.7).cos();
    let b = (x * 0.011 - y * 0.019 + seed * 1.3).sin();
    (a + b) * PI
}

/// Advects particles along image edge tangents, gradients, or curl-noise hybrid fields.
pub fn flow_field_art(
    input: &Surface,
    agent_count: u32,
    steps: u32,
    line_width: f32,
    flow_mode: u8,
    backdrop: u8,
    seed: u32,
) -> Surface {
    if input.is_empty() {
        return input.clone();
    }
    let (agent_count, steps, line_width, flow_mode, backdrop) =
        sanitize_flow_field(agent_count, steps, line_width, flow_mode, backdrop);
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src = input.pixels();
    let (gw, gh, gx, gy) = compute_sobel_grid(input, 320);

    let mut out = vec![Rgba8::BLACK; w * h];
    par_rows_mut(&mut out, w, h, |y, row| {
        let srow = &src[y * w..(y + 1) * w];
        for (dst, &sp) in row.iter_mut().zip(srow.iter()) {
            *dst = match backdrop {
                1 => Rgba8::new(246, 244, 240, sp.a),
                2 => Rgba8::new(
                    to_u8(f32::from(sp.r) * 0.25),
                    to_u8(f32::from(sp.g) * 0.25),
                    to_u8(f32::from(sp.b) * 0.25),
                    sp.a,
                ),
                _ => Rgba8::new(10, 10, 14, sp.a),
            };
        }
    });

    let mut rng = Rng::new((seed as u64) ^ 0xD1B5_4A32_D192_ED03);
    let seed_f = (seed % 10_000) as f32 * 0.137;
    let step_len = (w.max(h) as f32 / 360.0).clamp(1.2, 4.5);
    let radius = (line_width * 0.5).max(0.45);
    let irad = radius.ceil() as i32;
    let alpha_ink = if backdrop == 1 { 0.42 } else { 0.55 };

    let mut draw_disc = |cx: f32, cy: f32, col: [f32; 3]| {
        let x0 = cx.floor() as i32 - irad;
        let x1 = cx.ceil() as i32 + irad;
        let y0 = cy.floor() as i32 - irad;
        let y1 = cy.ceil() as i32 + irad;
        for py in y0..=y1 {
            if py < 0 || py >= h as i32 {
                continue;
            }
            for px in x0..=x1 {
                if px < 0 || px >= w as i32 {
                    continue;
                }
                let dx = px as f32 - cx;
                let dy = py as f32 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = ((radius + 0.55 - dist) / 1.1).clamp(0.0, 1.0) * alpha_ink;
                if cov > 0.005 {
                    let dst = &mut out[py as usize * w + px as usize];
                    dst.r = to_u8(f32::from(dst.r) * (1.0 - cov) + col[0] * cov);
                    dst.g = to_u8(f32::from(dst.g) * (1.0 - cov) + col[1] * cov);
                    dst.b = to_u8(f32::from(dst.b) * (1.0 - cov) + col[2] * cov);
                }
            }
        }
    };

    let sx_scale = (gw - 1) as f32 / (w - 1).max(1) as f32;
    let sy_scale = (gh - 1) as f32 / (h - 1).max(1) as f32;

    for _ in 0..agent_count {
        let mut x = rng.next_f32() * (w - 1) as f32;
        let mut y = rng.next_f32() * (h - 1) as f32;
        let dir_sign = if rng.next_u64() & 1 == 0 { 1.0 } else { -1.0 };
        let col = sample_bilinear(src, w, h, x, y);

        for _ in 0..steps {
            let gxi = (x * sx_scale).round().clamp(0.0, (gw - 1) as f32) as usize;
            let gyi = (y * sy_scale).round().clamp(0.0, (gh - 1) as f32) as usize;
            let gi = gyi * gw + gxi;
            let vx_g = gx[gi];
            let vy_g = gy[gi];
            let mag = (vx_g * vx_g + vy_g * vy_g).sqrt();

            let (dx, dy) = match flow_mode {
                // 0: Edge Tangent (follows contours!)
                0 => {
                    if mag > 0.04 {
                        (-vy_g / mag * dir_sign, vx_g / mag * dir_sign)
                    } else {
                        let a = curl_angle(x, y, seed_f);
                        (a.cos(), a.sin())
                    }
                }
                // 1: Gradient Flow (radiates perpendicular to contours)
                1 => {
                    if mag > 0.04 {
                        (vx_g / mag * dir_sign, vy_g / mag * dir_sign)
                    } else {
                        let a = curl_angle(x * 0.8, y * 0.8, seed_f + 3.1);
                        (a.cos(), a.sin())
                    }
                }
                // 2: Curl + Edge Hybrid
                _ => {
                    let a = curl_angle(x, y, seed_f);
                    let (cx, cy) = (a.cos(), a.sin());
                    if mag > 0.05 {
                        let tx = -vy_g / mag * dir_sign;
                        let ty = vx_g / mag * dir_sign;
                        let bx = cx * 0.45 + tx * 0.55;
                        let by = cy * 0.45 + ty * 0.55;
                        let blen = (bx * bx + by * by).sqrt().max(1e-4);
                        (bx / blen, by / blen)
                    } else {
                        (cx, cy)
                    }
                }
            };

            let nx = x + dx * step_len;
            let ny = y + dy * step_len;
            if nx < 0.0 || ny < 0.0 || nx >= w as f32 || ny >= h as f32 {
                break;
            }
            // Gently blend ink color toward local source color for crisp readability
            let local = sample_bilinear(src, w, h, nx, ny);
            let ink = [
                col[0] * 0.55 + local[0] * 0.45,
                col[1] * 0.55 + local[1] * 0.45,
                col[2] * 0.55 + local[2] * 0.45,
            ];
            let sub = step_len.ceil().max(1.0) as usize;
            for s in 0..sub {
                let t = s as f32 / sub as f32;
                draw_disc(x + (nx - x) * t, y + (ny - y) * t, ink);
            }
            x = nx;
            y = ny;
        }
    }

    Surface::from_pixels(input.width(), input.height(), out).expect("flow_field_art size")
}

// ============================================================================
// 5. Primitive Shape Reconstruction (primitive.js-style hill climbing)
// ============================================================================

#[derive(Clone, Copy)]
struct NormShape {
    kind: u8, // 0 = triangle, 1 = ellipse, 2 = rectangle
    // Coordinates normalized to [0.0, 1.0]
    p: [f32; 6],
    color: [u8; 3],
    opacity: f32,
}

impl NormShape {
    fn random(rng: &mut Rng, kind_mode: u8, opacity: f32) -> Self {
        let kind = if kind_mode == 3 {
            (rng.next_u64() % 3) as u8
        } else {
            kind_mode
        };
        let p = match kind {
            0 => {
                let cx = rng.next_f32();
                let cy = rng.next_f32();
                let span = 0.08 + rng.next_f32() * 0.28;
                [
                    (cx + rng.signed_f32() * span).clamp(0.0, 1.0),
                    (cy + rng.signed_f32() * span).clamp(0.0, 1.0),
                    (cx + rng.signed_f32() * span).clamp(0.0, 1.0),
                    (cy + rng.signed_f32() * span).clamp(0.0, 1.0),
                    (cx + rng.signed_f32() * span).clamp(0.0, 1.0),
                    (cy + rng.signed_f32() * span).clamp(0.0, 1.0),
                ]
            }
            1 => [
                rng.next_f32(),
                rng.next_f32(),
                0.03 + rng.next_f32() * 0.20,
                0.03 + rng.next_f32() * 0.20,
                0.0,
                0.0,
            ],
            _ => {
                let x0 = rng.next_f32();
                let y0 = rng.next_f32();
                let rw = 0.04 + rng.next_f32() * 0.28;
                let rh = 0.04 + rng.next_f32() * 0.28;
                [
                    (x0 - rw * 0.5).clamp(0.0, 1.0),
                    (y0 - rh * 0.5).clamp(0.0, 1.0),
                    (x0 + rw * 0.5).clamp(0.0, 1.0),
                    (y0 + rh * 0.5).clamp(0.0, 1.0),
                    0.0,
                    0.0,
                ]
            }
        };
        Self {
            kind,
            p,
            color: [128, 128, 128],
            opacity,
        }
    }

    fn mutate(&self, rng: &mut Rng) -> Self {
        let mut s = *self;
        let idx = rng.range_usize(match s.kind {
            0 => 6,
            _ => 4,
        });
        let delta = rng.signed_f32() * 0.09;
        s.p[idx] = match (s.kind, idx) {
            (1, 2 | 3) => (s.p[idx] + delta).clamp(0.015, 0.35),
            _ => (s.p[idx] + delta).clamp(0.0, 1.0),
        };
        if s.kind == 2 {
            if s.p[0] > s.p[2] {
                s.p.swap(0, 2);
            }
            if s.p[1] > s.p[3] {
                s.p.swap(1, 3);
            }
        }
        s
    }

    fn bounds_px(&self, w: usize, h: usize) -> (usize, usize, usize, usize) {
        let wf = (w - 1) as f32;
        let hf = (h - 1) as f32;
        let (x0, y0, x1, y1) = match self.kind {
            0 => (
                self.p[0].min(self.p[2]).min(self.p[4]) * wf,
                self.p[1].min(self.p[3]).min(self.p[5]) * hf,
                self.p[0].max(self.p[2]).max(self.p[4]) * wf,
                self.p[1].max(self.p[3]).max(self.p[5]) * hf,
            ),
            1 => (
                (self.p[0] - self.p[2]) * wf,
                (self.p[1] - self.p[3]) * hf,
                (self.p[0] + self.p[2]) * wf,
                (self.p[1] + self.p[3]) * hf,
            ),
            _ => (
                self.p[0] * wf,
                self.p[1] * hf,
                self.p[2] * wf,
                self.p[3] * hf,
            ),
        };
        (
            x0.floor().max(0.0) as usize,
            y0.floor().max(0.0) as usize,
            x1.ceil().clamp(0.0, wf) as usize,
            y1.ceil().clamp(0.0, hf) as usize,
        )
    }

    #[inline]
    fn contains(&self, nx: f32, ny: f32) -> bool {
        match self.kind {
            0 => {
                let (ax, ay) = (self.p[0], self.p[1]);
                let (bx, by) = (self.p[2], self.p[3]);
                let (cx, cy) = (self.p[4], self.p[5]);
                let d1 = (nx - bx) * (ay - by) - (ax - bx) * (ny - by);
                let d2 = (nx - cx) * (by - cy) - (bx - cx) * (ny - cy);
                let d3 = (nx - ax) * (cy - ay) - (cx - ax) * (ny - ay);
                let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
                let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
                !(has_neg && has_pos)
            }
            1 => {
                let rx = self.p[2].max(0.005);
                let ry = self.p[3].max(0.005);
                let dx = (nx - self.p[0]) / rx;
                let dy = (ny - self.p[1]) / ry;
                dx * dx + dy * dy <= 1.0
            }
            _ => nx >= self.p[0] && nx <= self.p[2] && ny >= self.p[1] && ny <= self.p[3],
        }
    }
}

/// Evaluates optimal shape color analytically and returns `(color, delta_error)` in a single pass.
fn eval_shape_candidate(
    shape: &NormShape,
    target: &[[f32; 3]],
    current: &[[f32; 3]],
    gw: usize,
    gh: usize,
) -> ([u8; 3], f32) {
    let (x0, y0, x1, y1) = shape.bounds_px(gw, gh);
    let inv_w = 1.0 / (gw - 1).max(1) as f32;
    let inv_h = 1.0 / (gh - 1).max(1) as f32;
    let alpha = shape.opacity as f64;
    let inv_a = 1.0 / shape.opacity.max(0.01) as f64;

    let mut sum_c = [0.0_f64; 3];
    let mut sum_c2 = [0.0_f64; 3];
    let mut sum_d = [0.0_f64; 3];
    let mut sum_dc = [0.0_f64; 3];
    let mut count = 0u64;

    for y in y0..=y1 {
        let ny = y as f32 * inv_h;
        let row = y * gw;
        for x in x0..=x1 {
            let nx = x as f32 * inv_w;
            if shape.contains(nx, ny) {
                let t = target[row + x];
                let c = current[row + x];
                let c0 = f64::from(c[0]);
                let c1 = f64::from(c[1]);
                let c2 = f64::from(c[2]);
                let d0 = f64::from(t[0]) - c0;
                let d1 = f64::from(t[1]) - c1;
                let d2 = f64::from(t[2]) - c2;
                sum_c[0] += c0;
                sum_c[1] += c1;
                sum_c[2] += c2;
                sum_c2[0] += c0 * c0;
                sum_c2[1] += c1 * c1;
                sum_c2[2] += c2 * c2;
                sum_d[0] += d0;
                sum_d[1] += d1;
                sum_d[2] += d2;
                sum_dc[0] += d0 * c0;
                sum_dc[1] += d1 * c1;
                sum_dc[2] += d2 * c2;
                count += 1;
            }
        }
    }
    if count == 0 {
        return ([128, 128, 128], 0.0);
    }
    let n = count as f64;
    let inv_n = 1.0 / n;
    let a2 = alpha * alpha;
    let two_a = 2.0 * alpha;

    let mut col = [0.0_f64; 3];
    let mut delta = 0.0_f64;
    for k in 0..3 {
        let q = ((sum_d[k] * inv_a + sum_c[k]) * inv_n).clamp(0.0, 255.0);
        col[k] = q;
        delta += a2 * (n * q * q - 2.0 * q * sum_c[k] + sum_c2[k])
            - two_a * (q * sum_d[k] - sum_dc[k]);
    }
    (
        [
            to_u8(col[0] as f32),
            to_u8(col[1] as f32),
            to_u8(col[2] as f32),
        ],
        delta as f32,
    )
}

/// Iteratively reconstructs the image from triangles, ellipses, or rectangles using
/// fast downsampled hill-climbing and full-resolution parallel rasterization.
pub fn primitive_shapes(
    input: &Surface,
    shape_count: u32,
    shape_kind: u8,
    opacity: f32,
    seed: u32,
) -> Surface {
    if input.is_empty() {
        return input.clone();
    }
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src = input.pixels();
    let (shape_count, shape_kind, opacity) =
        sanitize_primitive_shapes(shape_count, shape_kind, opacity);

    // Downsample working target to max 108px on longest side for responsive live preview.
    let scale = (w.max(h) as f32 / 108.0).max(1.0);
    let gw = ((w as f32 / scale).round() as usize).clamp(4, w.max(4));
    let gh = ((h as f32 / scale).round() as usize).clamp(4, h.max(4));
    let mut target = vec![[0.0_f32; 3]; gw * gh];
    let mut avg_r = 0.0_f64;
    let mut avg_g = 0.0_f64;
    let mut avg_b = 0.0_f64;

    for gy in 0..gh {
        let sy = ((gy * h) / gh).min(h - 1);
        for gx in 0..gw {
            let sx = ((gx * w) / gw).min(w - 1);
            let p = src[sy * w + sx];
            target[gy * gw + gx] = [f32::from(p.r), f32::from(p.g), f32::from(p.b)];
            avg_r += f64::from(p.r);
            avg_g += f64::from(p.g);
            avg_b += f64::from(p.b);
        }
    }
    let inv_n = 1.0 / (gw * gh) as f64;
    let bg = [
        (avg_r * inv_n) as f32,
        (avg_g * inv_n) as f32,
        (avg_b * inv_n) as f32,
    ];
    let bg_u8 = [to_u8(bg[0]), to_u8(bg[1]), to_u8(bg[2])];

    let mut current = vec![bg; gw * gh];
    let mut rng = Rng::new((seed as u64) ^ 0x94D0_49BB_1331_11EB);
    let mut winning = Vec::with_capacity(shape_count as usize);

    for _ in 0..shape_count {
        let mut best_shape = NormShape::random(&mut rng, shape_kind, opacity);
        let (bc, mut best_delta) = eval_shape_candidate(&best_shape, &target, &current, gw, gh);
        best_shape.color = bc;

        for _ in 1..14 {
            let mut cand = NormShape::random(&mut rng, shape_kind, opacity);
            let (cc, cd) = eval_shape_candidate(&cand, &target, &current, gw, gh);
            if cd < best_delta {
                cand.color = cc;
                best_shape = cand;
                best_delta = cd;
            }
        }

        for _ in 0..8 {
            let mut cand = best_shape.mutate(&mut rng);
            let (cc, cd) = eval_shape_candidate(&cand, &target, &current, gw, gh);
            if cd < best_delta {
                cand.color = cc;
                best_shape = cand;
                best_delta = cd;
            }
        }

        if best_delta < -1.0 {
            let (x0, y0, x1, y1) = best_shape.bounds_px(gw, gh);
            let inv_w = 1.0 / (gw - 1).max(1) as f32;
            let inv_h = 1.0 / (gh - 1).max(1) as f32;
            let cf = [
                f32::from(best_shape.color[0]),
                f32::from(best_shape.color[1]),
                f32::from(best_shape.color[2]),
            ];
            for y in y0..=y1 {
                let ny = y as f32 * inv_h;
                let row = y * gw;
                for x in x0..=x1 {
                    let nx = x as f32 * inv_w;
                    if best_shape.contains(nx, ny) {
                        let dst = &mut current[row + x];
                        dst[0] += (cf[0] - dst[0]) * opacity;
                        dst[1] += (cf[1] - dst[1]) * opacity;
                        dst[2] += (cf[2] - dst[2]) * opacity;
                    }
                }
            }
            winning.push(best_shape);
        }
    }

    // Parallel full-resolution rasterization of winning shapes!
    let mut out = vec![Rgba8::new(bg_u8[0], bg_u8[1], bg_u8[2], 255); w * h];
    let inv_w = 1.0 / (w - 1).max(1) as f32;
    let inv_h = 1.0 / (h - 1).max(1) as f32;
    let shape_bounds: Vec<(usize, usize, usize, usize)> =
        winning.iter().map(|s| s.bounds_px(w, h)).collect();

    par_rows_mut(&mut out, w, h, |y, row| {
        let ny = y as f32 * inv_h;
        let srow = &src[y * w..(y + 1) * w];
        for (x, dst) in row.iter_mut().enumerate() {
            dst.a = srow[x].a;
        }
        for (si, shape) in winning.iter().enumerate() {
            let (x0, y0, x1, y1) = shape_bounds[si];
            if y < y0 || y > y1 {
                continue;
            }
            let a = shape.opacity;
            let inv_a = 1.0 - a;
            let sr = f32::from(shape.color[0]) * a;
            let sg = f32::from(shape.color[1]) * a;
            let sb = f32::from(shape.color[2]) * a;
            for x in x0..=x1 {
                let nx = x as f32 * inv_w;
                if shape.contains(nx, ny) {
                    let dst = &mut row[x];
                    dst.r = to_u8(f32::from(dst.r) * inv_a + sr);
                    dst.g = to_u8(f32::from(dst.g) * inv_a + sg);
                    dst.b = to_u8(f32::from(dst.b) * inv_a + sb);
                }
            }
        }
    });

    Surface::from_pixels(input.width(), input.height(), out).expect("primitive_shapes size")
}

// ============================================================================
// 6. Keyed Block / Pixel Encryption (100% lossless & bit-exact reversible!)
// ============================================================================

/// Deterministic keyed permutation / XOR stream cipher.
/// Guarantee: `pixel_encrypt(&pixel_encrypt(s, k, b, m, false), k, b, m, true) == s`
/// for all modes and arbitrary (including odd) image dimensions.
pub fn pixel_encrypt(
    input: &Surface,
    key: u32,
    block_size: u32,
    mode: u8,
    decrypt: bool,
) -> Surface {
    if input.is_empty() {
        return input.clone();
    }
    let (key, block_size, mode) = sanitize_pixel_encrypt(key, block_size, mode);
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src = input.pixels();
    let seed = (key as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(0x517C_C1B7_2722_0A95);
    let mut out = src.to_vec();

    match mode {
        // 0: Block Permutation (full interior b×b blocks + separate right/bottom strips)
        0 => {
            let b = (block_size as usize).max(1);
            let cols = w / b;
            let rows = h / b;
            let full_blocks = cols * rows;
            if full_blocks > 1 {
                let perm = build_permutation(full_blocks, seed ^ 0x1111_2222_3333_4444);
                let map = if decrypt {
                    invert_permutation(&perm)
                } else {
                    perm
                };
                let block_row_elems = b * w;
                let full_elems = rows * block_row_elems;
                par_chunks_mut(&mut out[..full_elems], block_row_elems, |dst_by, row_slice| {
                    let base_bi = dst_by * cols;
                    for dst_bx in 0..cols {
                        let src_bi = map[base_bi + dst_bx];
                        let dx0 = dst_bx * b;
                        let sx0 = (src_bi % cols) * b;
                        let sy0 = (src_bi / cols) * b;
                        for ly in 0..b {
                            let d_off = ly * w + dx0;
                            let s_off = (sy0 + ly) * w + sx0;
                            row_slice[d_off..d_off + b].copy_from_slice(&src[s_off..s_off + b]);
                        }
                    }
                });
            }
            // Right edge strip permutation (if w % b != 0)
            let rem_w = w - cols * b;
            if rem_w > 0 && rows > 1 {
                let perm_r = build_permutation(rows, seed ^ 0x5555_6666_7777_8888);
                let map_r = if decrypt {
                    invert_permutation(&perm_r)
                } else {
                    perm_r
                };
                let x0 = cols * b;
                for (dst_ry, &src_ry) in map_r.iter().enumerate() {
                    let dy0 = dst_ry * b;
                    let sy0 = src_ry * b;
                    for ly in 0..b {
                        let d_off = (dy0 + ly) * w + x0;
                        let s_off = (sy0 + ly) * w + x0;
                        out[d_off..d_off + rem_w].copy_from_slice(&src[s_off..s_off + rem_w]);
                    }
                }
            }
            // Bottom edge strip permutation (if h % b != 0)
            let rem_h = h - rows * b;
            if rem_h > 0 && cols > 1 {
                let perm_b = build_permutation(cols, seed ^ 0x9999_AAAA_BBBB_CCCC);
                let map_b = if decrypt {
                    invert_permutation(&perm_b)
                } else {
                    perm_b
                };
                let y0 = rows * b;
                for (dst_cx, &src_cx) in map_b.iter().enumerate() {
                    let dx0 = dst_cx * b;
                    let sx0 = src_cx * b;
                    for ly in 0..rem_h {
                        let d_off = (y0 + ly) * w + dx0;
                        let s_off = (y0 + ly) * w + sx0;
                        out[d_off..d_off + b].copy_from_slice(&src[s_off..s_off + b]);
                    }
                }
            }
        }
        // 1: Row + Column Scramble (fused single parallel pass, zero tmp buffer)
        1 => {
            let row_perm = build_permutation(h, seed ^ 0x243F_6A88_85A3_08D3);
            let col_perm = build_permutation(w, seed ^ 0x1319_8A2E_0370_7344);
            let (rmap, cmap) = if !decrypt {
                (row_perm, col_perm)
            } else {
                (invert_permutation(&row_perm), invert_permutation(&col_perm))
            };
            par_rows_mut(&mut out, w, h, |dy, row_out| {
                let row_in = &src[rmap[dy] * w..(rmap[dy] + 1) * w];
                for (dx, &sx) in cmap.iter().enumerate() {
                    row_out[dx] = row_in[sx];
                }
            });
        }
        // 2: Pixel Permutation + XOR Stream
        _ => {
            let n = w * h;
            let perm_usize = build_permutation(n, seed ^ 0xCAFE_BABE_DEAD_BEEF);
            let mut rng = Rng::new(seed ^ 0xF00D_FACE_B00C_1234);
            let mut masks = vec![[0u8; 3]; n];
            for m in &mut masks {
                let r = rng.next_u64();
                m[0] = (r & 0xFF) as u8;
                m[1] = ((r >> 8) & 0xFF) as u8;
                m[2] = ((r >> 16) & 0xFF) as u8;
            }
            if !decrypt {
                let perm: Vec<u32> = perm_usize.into_iter().map(|i| i as u32).collect();
                // Encrypt: XOR RGB by keystream at original index, then permute pixels
                par_chunks_mut(&mut out, 4096, |chunk_idx, slice| {
                    let base = chunk_idx * 4096;
                    for (off, dst) in slice.iter_mut().enumerate() {
                        let di = base + off;
                        let si = perm[di] as usize;
                        let p = src[si];
                        let m = masks[si];
                        dst.r = p.r ^ m[0];
                        dst.g = p.g ^ m[1];
                        dst.b = p.b ^ m[2];
                        dst.a = p.a;
                    }
                });
            } else {
                // Decrypt: inverse permute pixels, then XOR RGB by original-index keystream
                let mut inv = vec![0u32; n];
                for (i, p) in perm_usize.into_iter().enumerate() {
                    inv[p] = i as u32;
                }
                par_chunks_mut(&mut out, 4096, |chunk_idx, slice| {
                    let base = chunk_idx * 4096;
                    for (off, dst) in slice.iter_mut().enumerate() {
                        let di = base + off;
                        let si = inv[di] as usize;
                        let p = src[si];
                        let m = masks[di];
                        dst.r = p.r ^ m[0];
                        dst.g = p.g ^ m[1];
                        dst.b = p.b ^ m[2];
                        dst.a = p.a;
                    }
                });
            }
        }
    }

    Surface::from_pixels(input.width(), input.height(), out).expect("pixel_encrypt size")
}

// ============================================================================
// 7. C64 Attribute-Cell Dithering (& ZX Spectrum)
// ============================================================================

/// Authentic Colodore / Pepto-inspired Commodore 64 16-color palette.
pub const C64_PALETTE: [[u8; 3]; 16] = [
    [0, 0, 0],       // Black
    [255, 255, 255], // White
    [129, 51, 56],   // Red
    [117, 206, 200], // Cyan
    [142, 60, 151],  // Purple
    [86, 172, 77],   // Green
    [46, 44, 155],   // Blue
    [237, 241, 113], // Yellow
    [142, 80, 41],   // Orange
    [85, 56, 0],     // Brown
    [196, 108, 113], // Light Red
    [74, 74, 74],    // Dark Grey
    [123, 123, 123], // Grey
    [169, 255, 159], // Light Green
    [112, 109, 235], // Light Blue
    [178, 178, 178], // Light Grey
];

/// Authentic ZX Spectrum 15-color palette (normal + bright, deduplicated black).
pub const ZX_SPECTRUM_PALETTE: [[u8; 3]; 15] = [
    [0, 0, 0],       // Black
    [0, 0, 215],     // Blue
    [215, 0, 0],     // Red
    [215, 0, 215],   // Magenta
    [0, 215, 0],     // Green
    [0, 215, 215],   // Cyan
    [215, 215, 0],   // Yellow
    [215, 215, 215], // White
    [0, 0, 255],     // Bright Blue
    [255, 0, 0],     // Bright Red
    [255, 0, 255],   // Bright Magenta
    [0, 255, 0],     // Bright Green
    [0, 255, 255],   // Bright Cyan
    [255, 255, 0],   // Bright Yellow
    [255, 255, 255], // Bright White
];

const BAYER4: [[f32; 4]; 4] = [
    [-0.46875, 0.03125, -0.34375, 0.15625],
    [0.28125, -0.21875, 0.40625, -0.09375],
    [-0.28125, 0.21875, -0.40625, 0.09375],
    [0.46875, -0.03125, 0.34375, -0.15625],
];

#[inline]
fn color_dist2(a: [f32; 3], b: [u8; 3]) -> f32 {
    let dr = a[0] - f32::from(b[0]);
    let dg = a[1] - f32::from(b[1]);
    let db = a[2] - f32::from(b[2]);
    // Perceptually weighted RGB distance (redmean-inspired)
    0.299 * dr * dr + 0.587 * dg * dg + 0.114 * db * db
}

#[inline]
fn nearest_in_subset(rgb: [f32; 3], palette: &[[u8; 3]], subset: &[usize]) -> [u8; 3] {
    let mut best = palette[subset[0]];
    let mut best_d = f32::INFINITY;
    for &idx in subset {
        let c = palette[idx];
        let d = color_dist2(rgb, c);
        if d < best_d {
            best_d = d;
            best = c;
        }
    }
    best
}

fn pick_cell_palette_2(cell: &[[f32; 3]], palette: &[[u8; 3]]) -> [usize; 2] {
    // Score each palette color by how often it is nearest and pick top 2 distinct anchors,
    // then refine against all pairs among top-6 candidates for high accuracy & speed.
    let mut hist = [0u32; 16];
    for &px in cell {
        let mut bi = 0usize;
        let mut bd = f32::INFINITY;
        for (i, &c) in palette.iter().enumerate() {
            let d = color_dist2(px, c);
            if d < bd {
                bd = d;
                bi = i;
            }
        }
        hist[bi] += 1;
    }
    let mut order = [0usize; 16];
    for (i, slot) in order[..palette.len()].iter_mut().enumerate() {
        *slot = i;
    }
    let ord = &mut order[..palette.len()];
    ord.sort_by(|&a, &b| hist[b].cmp(&hist[a]));
    let top = ord.len().min(6);
    let mut best_pair = [ord[0], ord[1.min(ord.len() - 1)]];
    let mut best_err = f32::INFINITY;
    for i in 0..top {
        for j in (i + 1)..top {
            let a = palette[ord[i]];
            let b = palette[ord[j]];
            let mut err = 0.0_f32;
            for &px in cell {
                err += color_dist2(px, a).min(color_dist2(px, b));
            }
            if err < best_err {
                best_err = err;
                best_pair = [ord[i], ord[j]];
            }
        }
    }
    best_pair
}

fn pick_cell_palette_4(cell: &[[f32; 3]], palette: &[[u8; 3]], bg_idx: usize) -> [usize; 4] {
    let mut hist = [0u32; 16];
    for &px in cell {
        let mut bi = 0usize;
        let mut bd = f32::INFINITY;
        for (i, &c) in palette.iter().enumerate() {
            if i == bg_idx {
                continue;
            }
            let d = color_dist2(px, c);
            if d < bd {
                bd = d;
                bi = i;
            }
        }
        hist[bi] += 1;
    }
    let mut order = [0usize; 16];
    let mut ord_len = 0usize;
    for i in 0..palette.len() {
        if i != bg_idx {
            order[ord_len] = i;
            ord_len += 1;
        }
    }
    let ord = &mut order[..ord_len];
    ord.sort_by(|&a, &b| hist[b].cmp(&hist[a]));
    [bg_idx, ord[0], ord[1], ord[2]]
}

/// Hardware-authentic 8×8 attribute-cell dithering (C64 Hi-Res, C64 Multicolor, ZX Spectrum).
pub fn c64_dither(input: &Surface, mode: u8, dither: u8, dither_strength: f32) -> Surface {
    if input.is_empty() {
        return input.clone();
    }
    let (mode, dither, strength) = sanitize_c64_dither(mode, dither, dither_strength);
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src = input.pixels();
    let mut out = src.to_vec();

    let palette: &[[u8; 3]] = if mode == 2 {
        &ZX_SPECTRUM_PALETTE
    } else {
        &C64_PALETTE
    };

    // For C64 Multicolor, pick the global most-common palette color as shared background.
    let global_bg = if mode == 1 {
        let mut hist = [0u64; 16];
        let step = ((w * h) as f32 / 8000.0).sqrt().ceil().max(1.0) as usize;
        for y in (0..h).step_by(step) {
            for x in (0..w).step_by(step) {
                let p = src[y * w + x];
                let rgb = [f32::from(p.r), f32::from(p.g), f32::from(p.b)];
                let mut bi = 0usize;
                let mut bd = f32::INFINITY;
                for (i, &c) in palette.iter().enumerate() {
                    let d = color_dist2(rgb, c);
                    if d < bd {
                        bd = d;
                        bi = i;
                    }
                }
                hist[bi] += 1;
            }
        }
        hist.iter()
            .enumerate()
            .max_by_key(|&(_, count)| count)
            .map(|(i, _)| i)
            .unwrap_or(0)
    } else {
        0
    };

    let cell_h = 8usize;
    let cell_w = 8usize;
    let spread = strength * 68.0;

    // Parallelize across disjoint 8-pixel-tall cell bands!
    par_chunks_mut(&mut out, w * cell_h, |band_idx, band_out| {
        let y0 = band_idx * cell_h;
        let bh = (h - y0).min(cell_h);
        let cells_x = w.div_ceil(cell_w);

        for cx in 0..cells_x {
            let x0 = cx * cell_w;
            let bw = (w - x0).min(cell_w);
            let mut cell_rgb = [[0.0_f32; 3]; 64];
            let mut cell_len = 0usize;
            for ly in 0..bh {
                let srow = &src[(y0 + ly) * w..];
                for lx in 0..bw {
                    let p = srow[x0 + lx];
                    cell_rgb[cell_len] = [f32::from(p.r), f32::from(p.g), f32::from(p.b)];
                    cell_len += 1;
                }
            }
            let cell_slice = &cell_rgb[..cell_len];

            let subset_buf: [usize; 4];
            let subset: &[usize] = if mode == 1 {
                subset_buf = pick_cell_palette_4(cell_slice, palette, global_bg);
                &subset_buf[..4]
            } else {
                let pair = pick_cell_palette_2(cell_slice, palette);
                subset_buf = [pair[0], pair[1], 0, 0];
                &subset_buf[..2]
            };

            if dither == 1 {
                // Floyd-Steinberg error diffusion restricted cleanly to this cell
                let err_buf = &mut cell_rgb[..cell_len];
                let step_x = if mode == 1 { 2usize } else { 1usize };
                for ly in 0..bh {
                    let mut lx = 0usize;
                    while lx < bw {
                        let idx = ly * bw + lx;
                        let target = if step_x == 2 && lx + 1 < bw {
                            let b = err_buf[idx + 1];
                            [
                                (err_buf[idx][0] + b[0]) * 0.5,
                                (err_buf[idx][1] + b[1]) * 0.5,
                                (err_buf[idx][2] + b[2]) * 0.5,
                            ]
                        } else {
                            err_buf[idx]
                        };
                        let chosen = nearest_in_subset(target, palette, subset);
                        let er = (target[0] - f32::from(chosen[0])) * strength;
                        let eg = (target[1] - f32::from(chosen[1])) * strength;
                        let eb = (target[2] - f32::from(chosen[2])) * strength;

                        let span = step_x.min(bw - lx);
                        for ox in 0..span {
                            let dst = &mut band_out[ly * w + x0 + lx + ox];
                            dst.r = chosen[0];
                            dst.g = chosen[1];
                            dst.b = chosen[2];
                            dst.a = src[(y0 + ly) * w + x0 + lx + ox].a;
                        }

                        // Diffuse error
                        let mut add_err = |nx: isize, ny: isize, wt: f32| {
                            if nx >= 0 && ny >= 0 && (nx as usize) < bw && (ny as usize) < bh {
                                let p = &mut err_buf[ny as usize * bw + nx as usize];
                                p[0] = (p[0] + er * wt).clamp(0.0, 255.0);
                                p[1] = (p[1] + eg * wt).clamp(0.0, 255.0);
                                p[2] = (p[2] + eb * wt).clamp(0.0, 255.0);
                            }
                        };
                        let nx = lx as isize + span as isize;
                        add_err(nx, ly as isize, 7.0 / 16.0);
                        add_err(lx as isize - 1, ly as isize + 1, 3.0 / 16.0);
                        add_err(lx as isize, ly as isize + 1, 5.0 / 16.0);
                        add_err(nx, ly as isize + 1, 1.0 / 16.0);
                        lx += step_x;
                    }
                }
            } else {
                // Bayer 4×4 (mode 0) or Nearest (mode 2)
                let step_x = if mode == 1 { 2usize } else { 1usize };
                for ly in 0..bh {
                    let mut lx = 0usize;
                    while lx < bw {
                        let span = step_x.min(bw - lx);
                        let mut avg = [0.0_f32; 3];
                        for ox in 0..span {
                            let c = cell_rgb[ly * bw + lx + ox];
                            avg[0] += c[0];
                            avg[1] += c[1];
                            avg[2] += c[2];
                        }
                        let inv_s = 1.0 / span as f32;
                        let bias = if dither == 0 {
                            BAYER4[(y0 + ly) & 3][((x0 + lx) / step_x) & 3] * spread
                        } else {
                            0.0
                        };
                        let target = [
                            (avg[0] * inv_s + bias).clamp(0.0, 255.0),
                            (avg[1] * inv_s + bias).clamp(0.0, 255.0),
                            (avg[2] * inv_s + bias).clamp(0.0, 255.0),
                        ];
                        let chosen = nearest_in_subset(target, palette, subset);
                        for ox in 0..span {
                            let dst = &mut band_out[ly * w + x0 + lx + ox];
                            dst.r = chosen[0];
                            dst.g = chosen[1];
                            dst.b = chosen[2];
                            dst.a = src[(y0 + ly) * w + x0 + lx + ox].a;
                        }
                        lx += step_x;
                    }
                }
            }
        }
    });

    Surface::from_pixels(input.width(), input.height(), out).expect("c64_dither size")
}

// ============================================================================
// 8. Raw Stride / Pixel-Format Misinterpretation
// ============================================================================

/// Reinterprets the packed RGB24 buffer with shifted byte offset and per-row stride skew.
pub fn raw_format_bend(
    input: &Surface,
    format_mode: u8,
    byte_offset: i32,
    stride_skew: i32,
    mix: f32,
) -> Surface {
    if input.is_empty() {
        return input.clone();
    }
    let (format_mode, byte_offset, stride_skew, mix) =
        sanitize_raw_format_bend(format_mode, byte_offset, stride_skew, mix);
    if mix <= 0.001 {
        return input.clone();
    }
    let w = input.width() as usize;
    let h = input.height() as usize;
    let src = input.pixels();
    let row_bytes = w * 3;
    let total_bytes = (row_bytes * h) as isize;
    let mut out = input.clone();

    par_rows_mut(out.pixels_mut(), w, h, |y, row_out| {
        let srow = &src[y * w..(y + 1) * w];
        let base =
            (y * row_bytes) as isize + byte_offset as isize + (y as isize * stride_skew as isize);
        let total_px = w * h;

        let init_cursor = |bi: isize| -> (usize, u8) {
            let wrapped = bi.rem_euclid(total_bytes) as usize;
            (wrapped / 3, (wrapped % 3) as u8)
        };
        let next_byte = |px_idx: &mut usize, ch: &mut u8| -> u8 {
            let pix = src[*px_idx];
            let val = match *ch {
                0 => pix.r,
                1 => {
                    *ch = 2;
                    return pix.g;
                }
                _ => {
                    *ch = 0;
                    *px_idx += 1;
                    if *px_idx == total_px {
                        *px_idx = 0;
                    }
                    return pix.b;
                }
            };
            *ch = 1;
            val
        };

        let (mut px0, mut ch0) = init_cursor(base);

        match format_mode {
            // 0: Interpret packed RGB24 bytes as YUV444 (BT.601)
            0 => {
                for (x, dst) in row_out.iter_mut().enumerate() {
                    let b0 = next_byte(&mut px0, &mut ch0);
                    let b1 = next_byte(&mut px0, &mut ch0);
                    let b2 = next_byte(&mut px0, &mut ch0);
                    let yv = f32::from(b0);
                    let u = f32::from(b1) - 128.0;
                    let v = f32::from(b2) - 128.0;
                    let sp = srow[x];
                    dst.r = lerp_u8(sp.r, to_u8(yv + 1.402 * v), mix);
                    dst.g = lerp_u8(sp.g, to_u8(yv - 0.344136 * u - 0.714136 * v), mix);
                    dst.b = lerp_u8(sp.b, to_u8(yv + 1.772 * u), mix);
                    dst.a = sp.a;
                }
            }
            // 1: Interpret consecutive byte pairs as little-endian RGB565
            1 => {
                for (x, dst) in row_out.iter_mut().enumerate() {
                    let b0 = next_byte(&mut px0, &mut ch0);
                    let b1 = next_byte(&mut px0, &mut ch0);
                    let _ = next_byte(&mut px0, &mut ch0);
                    let word = u16::from(b0) | (u16::from(b1) << 8);
                    let r = ((word >> 11) & 0x1F) as u8;
                    let g = ((word >> 5) & 0x3F) as u8;
                    let b = (word & 0x1F) as u8;
                    let sp = srow[x];
                    dst.r = lerp_u8(sp.r, (r << 3) | (r >> 2), mix);
                    dst.g = lerp_u8(sp.g, (g << 2) | (g >> 4), mix);
                    dst.b = lerp_u8(sp.b, (b << 3) | (b >> 2), mix);
                    dst.a = sp.a;
                }
            }
            // 2: Interpret packed RGB24 bytes as YUYV 4:2:2 macropixels
            2 => {
                let mut pair_y1 = 0.0f32;
                let mut pair_u = 0.0f32;
                let mut pair_v = 0.0f32;
                for (x, dst) in row_out.iter_mut().enumerate() {
                    let yv = if x & 1 == 0 {
                        let y0 = f32::from(next_byte(&mut px0, &mut ch0));
                        pair_u = f32::from(next_byte(&mut px0, &mut ch0)) - 128.0;
                        pair_y1 = f32::from(next_byte(&mut px0, &mut ch0));
                        pair_v = f32::from(next_byte(&mut px0, &mut ch0)) - 128.0;
                        let _ = next_byte(&mut px0, &mut ch0);
                        let _ = next_byte(&mut px0, &mut ch0);
                        y0
                    } else {
                        pair_y1
                    };
                    let sp = srow[x];
                    dst.r = lerp_u8(sp.r, to_u8(yv + 1.402 * pair_v), mix);
                    dst.g = lerp_u8(
                        sp.g,
                        to_u8(yv - 0.344136 * pair_u - 0.714136 * pair_v),
                        mix,
                    );
                    dst.b = lerp_u8(sp.b, to_u8(yv + 1.772 * pair_u), mix);
                    dst.a = sp.a;
                }
            }
            // 3: Planar / Channel-Order Bend (GBR + shifted channel stride)
            _ => {
                let (mut pxp, mut chp) = init_cursor(base + (w as isize));
                for (x, dst) in row_out.iter_mut().enumerate() {
                    let b0 = next_byte(&mut px0, &mut ch0);
                    let _b1 = next_byte(&mut px0, &mut ch0);
                    let b2 = next_byte(&mut px0, &mut ch0);
                    let b3 = next_byte(&mut pxp, &mut chp);
                    let sp = srow[x];
                    dst.r = lerp_u8(sp.r, b2, mix);
                    dst.g = lerp_u8(sp.g, b0, mix);
                    dst.b = lerp_u8(sp.b, b3, mix);
                    dst.a = sp.a;
                }
            }
        }
    });

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn sample_surface(w: u32, h: u32) -> Surface {
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = ((x * 255) / w.max(1)) as u8;
                let g = ((y * 255) / h.max(1)) as u8;
                let b = (((x ^ y) * 19) % 256) as u8;
                let a = if (x + y) % 17 == 0 { 180 } else { 255 };
                pixels.push(Rgba8::new(r, g, b, a));
            }
        }
        Surface::from_pixels(w, h, pixels).expect("sample surface")
    }

    #[test]
    fn empty_and_one_pixel_surfaces_do_not_panic() {
        let empty = Surface::new(0, 0, Rgba8::BLACK);
        let one = Surface::from_pixels(1, 1, vec![Rgba8::new(100, 150, 200, 210)]).unwrap();

        for s in [&empty, &one] {
            let w = s.width();
            let h = s.height();
            assert_eq!((rutt_etra(s, 6, 36.0, 22.0, 0.0, 1, 0, 0.15).width(), rutt_etra(s, 6, 36.0, 22.0, 0.0, 1, 0, 0.15).height()), (w, h));
            assert_eq!(sonification(s, 0, 0.65, 24, 0, 1.0).pixels().len(), s.pixels().len());
            assert_eq!(low_poly(s, 40, 0.75, 0.0, 42).pixels().len(), s.pixels().len());
            assert_eq!(flow_field_art(s, 50, 10, 1.2, 0, 0, 7).pixels().len(), s.pixels().len());
            assert_eq!(primitive_shapes(s, 10, 0, 0.65, 1).pixels().len(), s.pixels().len());
            assert_eq!(pixel_encrypt(s, 1337, 16, 0, false).pixels().len(), s.pixels().len());
            assert_eq!(c64_dither(s, 0, 0, 0.75).pixels().len(), s.pixels().len());
            assert_eq!(raw_format_bend(s, 0, 0, 0, 1.0).pixels().len(), s.pixels().len());
        }
    }

    #[test]
    fn all_eight_effects_modify_non_trivial_image_and_preserve_alpha() {
        let src = sample_surface(64, 48);
        let outputs = [
            ("rutt_etra", rutt_etra(&src, 4, 40.0, 24.0, 5.0, 1, 0, 0.1)),
            ("sonification_echo", sonification(&src, 0, 0.75, 30, 0, 1.0)),
            ("sonification_phaser", sonification(&src, 1, 0.75, 30, 1, 1.0)),
            ("sonification_reverb", sonification(&src, 2, 0.75, 30, 0, 1.0)),
            ("sonification_filter", sonification(&src, 3, 0.75, 30, 2, 1.0)),
            ("sonification_crush", sonification(&src, 4, 0.75, 30, 0, 1.0)),
            ("low_poly", low_poly(&src, 120, 0.75, 0.25, 42)),
            ("flow_field_art", flow_field_art(&src, 160, 30, 1.2, 0, 0, 7)),
            ("primitive_shapes", primitive_shapes(&src, 35, 3, 0.65, 1)),
            ("pixel_encrypt", pixel_encrypt(&src, 1337, 16, 0, false)),
            ("c64_dither", c64_dither(&src, 0, 0, 0.75)),
            ("raw_format_bend", raw_format_bend(&src, 0, 3, 2, 1.0)),
        ];
        for (name, out) in outputs {
            assert_eq!(out.width(), src.width(), "{name} width");
            assert_eq!(out.height(), src.height(), "{name} height");
            assert_ne!(out.pixels(), src.pixels(), "{name} must visibly alter image");
            if name == "pixel_encrypt" {
                // Permutation modes move each pixel's alpha with its RGB losslessly.
                let mut src_a: Vec<u8> = src.pixels().iter().map(|p| p.a).collect();
                let mut out_a: Vec<u8> = out.pixels().iter().map(|p| p.a).collect();
                src_a.sort_unstable();
                out_a.sort_unstable();
                assert_eq!(src_a, out_a, "{name} must preserve exact alpha multiset");
            } else {
                for (a, b) in src.pixels().iter().zip(out.pixels().iter()) {
                    assert_eq!(a.a, b.a, "{name} must preserve alpha");
                }
            }
        }
    }

    #[test]
    fn pixel_encrypt_roundtrips_bit_exact_across_all_modes_and_odd_sizes() {
        for (w, h) in [(37, 29), (64, 48), (19, 1)] {
            let src = sample_surface(w, h);
            for mode in 0..=2u8 {
                let enc = pixel_encrypt(&src, 424242, 8, mode, false);
                let dec = pixel_encrypt(&enc, 424242, 8, mode, true);
                assert_eq!(
                    dec.pixels(),
                    src.pixels(),
                    "mode {mode} failed bit-exact roundtrip for {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn c64_dither_strictly_respects_hardware_cell_color_limits() {
        let src = sample_surface(40, 32);
        let c64_set: HashSet<[u8; 3]> = C64_PALETTE.iter().copied().collect();
        let zx_set: HashSet<[u8; 3]> = ZX_SPECTRUM_PALETTE.iter().copied().collect();

        for (mode, limit, pal) in [(0u8, 2usize, &c64_set), (1, 4, &c64_set), (2, 2, &zx_set)] {
            let out = c64_dither(&src, mode, 0, 0.75);
            for p in out.pixels() {
                assert!(pal.contains(&[p.r, p.g, p.b]), "mode {mode} emitted off-palette color");
            }
            for cy in (0..out.height() as usize).step_by(8) {
                for cx in (0..out.width() as usize).step_by(8) {
                    let mut colors = HashSet::new();
                    for ly in 0..8.min(out.height() as usize - cy) {
                        for lx in 0..8.min(out.width() as usize - cx) {
                            let p = out.pixels()[(cy + ly) * out.width() as usize + cx + lx];
                            colors.insert([p.r, p.g, p.b]);
                        }
                    }
                    assert!(
                        colors.len() <= limit,
                        "mode {mode} cell ({cx},{cy}) used {} colors (limit {limit})",
                        colors.len()
                    );
                }
            }
        }
    }
}
