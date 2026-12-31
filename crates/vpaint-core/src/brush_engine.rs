//! High-performance tile-batched multi-core brush rasterizer, canvas-locked
//! procedural texture tile cache, 2D tip-mask cache, and sparse stroke footprint.
//!
//! Design goals:
//! - Zero `HashMap`/SipHash lookups in hot loops (flat O(1) tile directories).
//! - Zero per-pixel `sincosf`, `hypotf`, `atan2f`, `fmodf`, or `powf` calls.
//! - Zero per-dab heap allocations (counting-sort flat tile bins reused across frames).
//! - L1-cache-resident 64×64 tile-major execution parallelized over the persistent
//!   worker pool (`crate::parallel::par_for_index`).
//! - In `StrokeOpacityAccumulator` mode, all overlapping dabs in a frame accumulate
//!   into compact 32 KB `u16` tiles first, then blend against `before` at most ONCE
//!   per modified pixel.
//! - Inline 1-bit-per-pixel `StrokeFootprint` eliminates the 2× full brush
//!   re-rasterization and full-canvas `Surface` allocation previously required by
//!   "Auto-select drawn pixels".

use crate::{
    blend::NormalBlendSrc,
    brush::{
        BrushEngineV2Options, BrushKind, BrushSettings, BrushTextureKind, BrushTextureParams,
        BrushTipShape, MAX_BRUSH_RADIUS, MAX_LINE_STAMPS, MIN_RADIUS,
    },
    color::Rgba8,
    geom::{Point, Rect},
    parallel::par_for_index,
    selection::Selection,
    surface::Surface,
};

pub(crate) const TILE_SHIFT: u32 = 6; // 64×64 tiles
pub(crate) const TILE_SIZE: usize = 1 << TILE_SHIFT;
pub(crate) const TILE_MASK: usize = TILE_SIZE - 1;
pub(crate) const TILE_PIXELS: usize = TILE_SIZE * TILE_SIZE;

const INV_U24: f32 = 1.0 / 16_777_216.0;
const INV_255: f32 = 1.0 / 255.0;
const INV_65535: f32 = 1.0 / 65_535.0;
const MAX_CACHED_TIP_RADIUS: f32 = 160.0;
const MAX_TIP_CACHE_ENTRIES: usize = 64;
const MAX_TIP_CACHE_BYTES: usize = 4 * 1024 * 1024;
const EMPTY_SLOT: u32 = u32::MAX;

struct SendMutPtr<T>(*mut T);
impl<T> Clone for SendMutPtr<T> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for SendMutPtr<T> {}
impl<T> SendMutPtr<T> {
    #[inline(always)]
    fn ptr(self) -> *mut T {
        self.0
    }
}
unsafe impl<T: Send> Send for SendMutPtr<T> {}
unsafe impl<T: Send> Sync for SendMutPtr<T> {}

#[inline(always)]
pub(crate) fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Fast uniform `[0.0, 1.0)` hash using exact IEEE-754 `2^-24` multiply (zero `divss`).
#[inline(always)]
pub(crate) fn hash_unit(x: i32, y: i32, seed: u32) -> f32 {
    let h = hash_u32(
        (x as u32).wrapping_mul(374_761_393)
            ^ (y as u32).wrapping_mul(668_265_263)
            ^ seed.wrapping_mul(2_246_822_519),
    );
    ((h >> 8) as f32) * INV_U24
}

#[inline(always)]
fn hash_raw_xy(x: i32, y: i32, seed: u32) -> u32 {
    hash_u32(
        (x as u32).wrapping_mul(374_761_393)
            ^ (y as u32).wrapping_mul(668_265_263)
            ^ seed.wrapping_mul(2_246_822_519),
    )
}

#[inline(always)]
fn value_noise_2d(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let n00 = hash_unit(ix, iy, seed);
    let n10 = hash_unit(ix + 1, iy, seed);
    let n01 = hash_unit(ix, iy + 1, seed);
    let n11 = hash_unit(ix + 1, iy + 1, seed);
    let a = n00 + (n10 - n00) * ux;
    let b = n01 + (n11 - n01) * ux;
    a + (b - a) * uy
}

/// Pre-hoisted procedural texture evaluator: computes trig, inverse scale,
/// thresholds, and 256-entry `pow` LUT ONCE per texture configuration instead of
/// per pixel.
#[derive(Clone, Debug)]
pub(crate) struct PreparedBrushTexture {
    kind: BrushTextureKind,
    cos_s: f32,
    sin_s: f32,
    seed: u32,
    density: f32,
    inv_density: f32,
    jitter: f32,
    sec: f32,
    contrast: f32,
    invert: bool,
    strength: f32,
    one_minus_strength: f32,
    // Pre-hoisted texture-specific constants:
    cut: f32,
    inv_noise_denom: f32,
    inv_charcoal_denom: f32,
    halftone_r: f32,
    halftone_r_minus_soft: f32,
    halftone_inv_soft: f32,
    pow_lut: [f32; 256],
}

impl PreparedBrushTexture {
    pub(crate) fn new(
        kind: BrushTextureKind,
        scale: f32,
        params: &BrushTextureParams,
        strength: f32,
    ) -> Self {
        let s = scale.clamp(1.0, 64.0);
        let inv_s = 1.0 / s;
        let (sin_a, cos_a) = params.angle_deg.to_radians().sin_cos();
        let density = params.density.clamp(0.05, 1.0);
        let jitter = params.jitter.clamp(0.0, 1.0);
        let sec = params.secondary_mix.clamp(0.0, 1.0);
        let contrast = params.contrast.clamp(0.2, 3.0);
        let strength = strength.clamp(0.0, 1.0);
        let cut = 1.0 - density;
        let halftone_r = 0.12 + density * 0.42;
        let halftone_soft = (0.18 / contrast.max(0.2)).clamp(0.02, 0.35);

        let pow_exp = match kind {
            BrushTextureKind::CanvasWeave | BrushTextureKind::LinenCross => 1.5 - density,
            BrushTextureKind::WoodGrain => 1.4 - density * 0.9,
            _ => 1.0,
        };
        let mut pow_lut = [0.0_f32; 256];
        if matches!(
            kind,
            BrushTextureKind::CanvasWeave
                | BrushTextureKind::WoodGrain
                | BrushTextureKind::LinenCross
        ) {
            for (i, slot) in pow_lut.iter_mut().enumerate() {
                *slot = (i as f32 * INV_255).powf(pow_exp);
            }
        }

        Self {
            kind,
            cos_s: cos_a * inv_s,
            sin_s: sin_a * inv_s,
            seed: params.seed.wrapping_mul(1013).wrapping_add(17),
            density,
            inv_density: 1.0 / density,
            jitter,
            sec,
            contrast,
            invert: params.invert,
            strength,
            one_minus_strength: 1.0 - strength,
            cut,
            inv_noise_denom: 1.0 / (1.0 - cut * 0.55).max(0.05),
            inv_charcoal_denom: 1.0 / (1.0 - cut * 0.45).max(0.05),
            halftone_r,
            halftone_r_minus_soft: halftone_r - halftone_soft,
            halftone_inv_soft: 1.0 / halftone_soft,
            pow_lut,
        }
    }

    #[inline(always)]
    fn pow_fast(&self, v: f32) -> f32 {
        let idx = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as usize;
        self.pow_lut[idx.min(255)]
    }

    #[inline(always)]
    fn apply_contrast(&self, raw: f32) -> f32 {
        let out = ((raw - 0.5) * self.contrast + 0.5).clamp(0.0, 1.0);
        if self.invert { 1.0 - out } else { out }
    }

    #[inline(always)]
    fn eval_raw_uv(&self, px: i32, py: i32, u: f32, v: f32) -> f32 {
        let seed = self.seed;
        match self.kind {
            BrushTextureKind::None => 1.0,
            BrushTextureKind::NoiseSpeckle => {
                let fine = hash_unit(px, py, seed.wrapping_add(97));
                let coarse = value_noise_2d(u * 2.0, v * 2.0, seed.wrapping_add(131));
                let w_coarse = self.jitter * 0.7;
                let mixed = fine * (1.0 - w_coarse) + coarse * w_coarse;
                ((mixed - self.cut * 0.75) * self.inv_noise_denom).clamp(0.0, 1.0)
            }
            BrushTextureKind::CanvasWeave => {
                let wx = self.pow_fast((u * std::f32::consts::TAU).sin().abs());
                let wy = self.pow_fast((v * std::f32::consts::TAU).sin().abs());
                let w_x = wx * (1.0 - self.sec * 0.5);
                let w_y = wy * (0.5 + self.sec * 0.5);
                (0.2 + 0.8 * w_x.max(w_y)).clamp(0.0, 1.0)
            }
            BrushTextureKind::PaperGrain => {
                let n1 = value_noise_2d(u, v, seed.wrapping_add(11));
                let n2 = value_noise_2d(u * 3.1, v * 3.1, seed.wrapping_add(37));
                let micro = hash_unit(px, py, seed.wrapping_add(59));
                let grain = n1 * (1.0 - self.sec * 0.55)
                    + n2 * (self.sec * 0.35)
                    + micro * (self.sec * 0.20);
                let lift = (self.density - 0.5) * 0.6;
                (grain + lift).clamp(0.0, 1.0)
            }
            BrushTextureKind::Hatching => {
                let d1 = (u * std::f32::consts::PI).sin().abs();
                let d2 = (v * std::f32::consts::PI).sin().abs();
                let line1 = if d1 < self.density {
                    1.0 - (d1 * self.inv_density) * 0.4
                } else {
                    0.08
                };
                let line2 = if d2 < self.density {
                    1.0 - (d2 * self.inv_density) * 0.4
                } else {
                    0.08
                };
                line1.max(line2 * self.sec).clamp(0.0, 1.0)
            }
            BrushTextureKind::HalftoneDots => {
                let ix = u.floor() as i32;
                let iy = v.floor() as i32;
                let fu = u - ix as f32;
                let fv = v - iy as f32;
                let jx = (hash_unit(ix, iy, seed.wrapping_add(23)) - 0.5) * 0.45 * self.jitter;
                let jy = (hash_unit(ix, iy, seed.wrapping_add(41)) - 0.5) * 0.45 * self.jitter;
                let cx = fu - 0.5 - jx;
                let cy = fv - 0.5 - jy;
                let dist_sq = cx * cx + cy * cy;
                if dist_sq >= self.halftone_r * self.halftone_r {
                    0.0
                } else {
                    let dist = dist_sq.sqrt();
                    (1.0 - ((dist - self.halftone_r_minus_soft) * self.halftone_inv_soft)
                        .clamp(0.0, 1.0))
                    .clamp(0.0, 1.0)
                }
            }
            BrushTextureKind::Charcoal => {
                let tooth = value_noise_2d(u * 0.65, v * 2.4, seed.wrapping_add(71));
                let grit = hash_unit(px, py, seed.wrapping_add(89));
                let streaks = value_noise_2d(u * 0.25, v * 4.0, seed.wrapping_add(103));
                let tooth_mix = tooth * (0.65 - self.jitter * 0.25)
                    + streaks * (0.20 + self.jitter * 0.20)
                    + grit * (0.15 + self.jitter * 0.25);
                ((tooth_mix - self.cut * 0.65) * self.inv_charcoal_denom).clamp(0.0, 1.0)
            }
            BrushTextureKind::Stipple => {
                let ix = u.floor() as i32;
                let iy = v.floor() as i32;
                let fu = u - ix as f32;
                let fv = v - iy as f32;
                let cx = 0.15 + hash_unit(ix, iy, seed.wrapping_add(151)) * 0.70;
                let cy = 0.15 + hash_unit(ix, iy, seed.wrapping_add(173)) * 0.70;
                let dx = fu - cx;
                let dy = fv - cy;
                let size_var =
                    1.0 - self.jitter * 0.65 * hash_unit(ix, iy, seed.wrapping_add(197));
                let r = (0.10 + self.density * 0.36) * size_var;
                let outer = r * 0.7 + (r * 0.35).max(0.03);
                let dist_sq = dx * dx + dy * dy;
                if dist_sq >= outer * outer {
                    0.0
                } else {
                    let dist = dist_sq.sqrt();
                    (1.0 - ((dist - r * 0.7) / (r * 0.35).max(0.03)).clamp(0.0, 1.0))
                        .clamp(0.0, 1.0)
                }
            }
            BrushTextureKind::WatercolorBloom => {
                let wx = (value_noise_2d(u * 0.8, v * 0.8, seed.wrapping_add(211)) - 0.5)
                    * 1.8
                    * self.jitter;
                let wy =
                    (value_noise_2d(u * 0.8 + 7.3, v * 0.8 - 3.1, seed.wrapping_add(223)) - 0.5)
                        * 1.8
                        * self.jitter;
                let uw = u + wx;
                let vw = v + wy;
                let base = value_noise_2d(uw, vw, seed.wrapping_add(239));
                let detail = value_noise_2d(uw * 2.5, vw * 2.5, seed.wrapping_add(251));
                let combined = base * (1.0 - self.sec * 0.45) + detail * (self.sec * 0.45);
                let ridge = 1.0 - ((combined - self.density).abs() * 1.8).clamp(0.0, 0.75);
                (combined * 0.55 + ridge * 0.45).clamp(0.0, 1.0)
            }
            BrushTextureKind::WoodGrain => {
                let warp = (value_noise_2d(u * 0.35, v * 0.35, seed.wrapping_add(271)) - 0.5)
                    * 3.5
                    * self.jitter;
                let rings = ((v * 1.6 + warp) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
                let fiber = value_noise_2d(u * 0.2, v * 3.0, seed.wrapping_add(283));
                (self.pow_fast(rings) * 0.8 + fiber * 0.2).clamp(0.0, 1.0)
            }
            BrushTextureKind::ChalkDry => {
                let band = value_noise_2d(u * 0.2, v * 3.2, seed.wrapping_add(307));
                let break_n = value_noise_2d(u * 1.8, v * 1.8, seed.wrapping_add(317));
                let dust = hash_unit(px, py, seed.wrapping_add(331));
                let chalk = band * (1.0 - self.jitter * 0.4)
                    + break_n * (self.jitter * 0.35)
                    + dust * 0.25;
                ((chalk - self.cut * 0.65) * self.inv_charcoal_denom).clamp(0.0, 1.0)
            }
            BrushTextureKind::Splatter => {
                let su = u * 0.65;
                let sv = v * 0.65;
                let ix = su.floor() as i32;
                let iy = sv.floor() as i32;
                let present = hash_unit(ix, iy, seed.wrapping_add(353));
                let blob = if present <= self.density {
                    let cx = 0.2 + hash_unit(ix, iy, seed.wrapping_add(367)) * 0.6;
                    let cy = 0.2 + hash_unit(ix, iy, seed.wrapping_add(379)) * 0.6;
                    let dx = (su - ix as f32) - cx;
                    let dy = (sv - iy as f32) - cy;
                    let r = (0.12 + 0.32 * self.density)
                        * (1.0 - 0.65 * self.jitter * hash_unit(ix, iy, seed.wrapping_add(389)));
                    let edge = (r * 0.25).max(0.02);
                    let max_r = (r * 0.8 + edge) * (1.0 + 0.22 * self.jitter);
                    let dist_sq = dx * dx + dy * dy;
                    if dist_sq >= max_r * max_r {
                        0.0
                    } else if dist_sq <= 1e-12 {
                        1.0
                    } else {
                        // Algebraic triple-angle sin(3*atan2(dy, dx) + phase): zero atan2f.
                        let d = dist_sq.sqrt();
                        let inv_d = 1.0 / d;
                        let ux = dx * inv_d;
                        let uy = dy * inv_d;
                        let cos3 = ux * (ux * ux - 3.0 * uy * uy);
                        let sin3 = uy * (3.0 * ux * ux - uy * uy);
                        let (sin_p, cos_p) = (present * 6.28).sin_cos();
                        let wob = (1.0 + 0.22 * self.jitter * (sin3 * cos_p + cos3 * sin_p))
                            .max(0.4);
                        let dist = d / wob;
                        (1.0 - ((dist - r * 0.8) / edge).clamp(0.0, 1.0)).clamp(0.0, 1.0)
                    }
                } else {
                    0.0
                };
                let mist_h = hash_unit(px, py, seed.wrapping_add(401));
                let mist = if mist_h > 1.0 - self.sec * self.density * 0.35 {
                    0.85
                } else {
                    0.0
                };
                blob.max(mist)
            }
            BrushTextureKind::LinenCross => {
                let w_j = (value_noise_2d(u * 0.5, v * 0.5, seed.wrapping_add(419)) - 0.5)
                    * 0.4
                    * self.jitter;
                let ux = ((u + w_j) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
                let vy = ((v - w_j) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
                let checker = (((u.floor() as i32 + v.floor() as i32) & 1) == 0) as u8;
                let primary = if checker == 0 { ux } else { vy };
                let secondary = if checker == 0 { vy } else { ux };
                let weave = primary * (0.55 + (1.0 - self.sec) * 0.35) + secondary * (self.sec * 0.45);
                self.pow_fast(weave).clamp(0.0, 1.0)
            }
        }
    }

    /// Evaluate the `[0.0, 1.0]` texture value at `(px, py)` (used by tests and single-sample callers).
    #[inline]
    pub(crate) fn sample_value(&self, px: i32, py: i32) -> f32 {
        if self.kind == BrushTextureKind::None {
            return 1.0;
        }
        let fx = px as f32;
        let fy = py as f32;
        let u = fx * self.cos_s + fy * self.sin_s;
        let v = -fx * self.sin_s + fy * self.cos_s;
        self.apply_contrast(self.eval_raw_uv(px, py, u, v))
    }

    /// Fill one 64×64 canvas-locked tile with quantized `((1 - strength) + strength * tex) * 255`.
    /// Dispatches texture kind outside the inner loop and scanline-steps `(u, v)`.
    fn fill_tile_64(&self, tx: i32, ty: i32, out: &mut [u8; TILE_PIXELS]) {
        let x0 = tx << TILE_SHIFT;
        let y0 = ty << TILE_SHIFT;
        let cos_s = self.cos_s;
        let sin_s = self.sin_s;
        let oms = self.one_minus_strength;
        let strg = self.strength;

        macro_rules! fill_loop {
            ($eval:expr) => {{
                for ly in 0..TILE_SIZE {
                    let py = y0 + ly as i32;
                    let fy = py as f32;
                    let fx0 = x0 as f32;
                    let mut u = fx0 * cos_s + fy * sin_s;
                    let mut v = -fx0 * sin_s + fy * cos_s;
                    let row = &mut out[ly * TILE_SIZE..(ly + 1) * TILE_SIZE];
                    for (lx, dst) in row.iter_mut().enumerate() {
                        let px = x0 + lx as i32;
                        let raw = $eval(px, py, u, v);
                        let tex = self.apply_contrast(raw);
                        let factor = oms + strg * tex;
                        *dst = (factor * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        u += cos_s;
                        v -= sin_s;
                    }
                }
            }};
        }

        // Specialize outer match so LLVM keeps each 64×64 fill loop branch-free on `kind`.
        match self.kind {
            BrushTextureKind::None => out.fill(255),
            BrushTextureKind::Charcoal => fill_loop!(|px, py, u, v| {
                let tooth = value_noise_2d(u * 0.65, v * 2.4, self.seed.wrapping_add(71));
                let grit = hash_unit(px, py, self.seed.wrapping_add(89));
                let streaks = value_noise_2d(u * 0.25, v * 4.0, self.seed.wrapping_add(103));
                let tooth_mix = tooth * (0.65 - self.jitter * 0.25)
                    + streaks * (0.20 + self.jitter * 0.20)
                    + grit * (0.15 + self.jitter * 0.25);
                ((tooth_mix - self.cut * 0.65) * self.inv_charcoal_denom).clamp(0.0, 1.0)
            }),
            BrushTextureKind::NoiseSpeckle => fill_loop!(|px, py, u, v| {
                let fine = hash_unit(px, py, self.seed.wrapping_add(97));
                let coarse = value_noise_2d(u * 2.0, v * 2.0, self.seed.wrapping_add(131));
                let w_coarse = self.jitter * 0.7;
                let mixed = fine * (1.0 - w_coarse) + coarse * w_coarse;
                ((mixed - self.cut * 0.75) * self.inv_noise_denom).clamp(0.0, 1.0)
            }),
            BrushTextureKind::PaperGrain => fill_loop!(|px, py, u, v| {
                let n1 = value_noise_2d(u, v, self.seed.wrapping_add(11));
                let n2 = value_noise_2d(u * 3.1, v * 3.1, self.seed.wrapping_add(37));
                let micro = hash_unit(px, py, self.seed.wrapping_add(59));
                let grain = n1 * (1.0 - self.sec * 0.55)
                    + n2 * (self.sec * 0.35)
                    + micro * (self.sec * 0.20);
                (grain + (self.density - 0.5) * 0.6).clamp(0.0, 1.0)
            }),
            BrushTextureKind::ChalkDry => fill_loop!(|px, py, u, v| {
                let band = value_noise_2d(u * 0.2, v * 3.2, self.seed.wrapping_add(307));
                let break_n = value_noise_2d(u * 1.8, v * 1.8, self.seed.wrapping_add(317));
                let dust = hash_unit(px, py, self.seed.wrapping_add(331));
                let chalk = band * (1.0 - self.jitter * 0.4)
                    + break_n * (self.jitter * 0.35)
                    + dust * 0.25;
                ((chalk - self.cut * 0.65) * self.inv_charcoal_denom).clamp(0.0, 1.0)
            }),
            BrushTextureKind::WatercolorBloom => fill_loop!(|_px, _py, u, v| {
                let wx = (value_noise_2d(u * 0.8, v * 0.8, self.seed.wrapping_add(211)) - 0.5)
                    * 1.8
                    * self.jitter;
                let wy =
                    (value_noise_2d(u * 0.8 + 7.3, v * 0.8 - 3.1, self.seed.wrapping_add(223))
                        - 0.5)
                        * 1.8
                        * self.jitter;
                let uw = u + wx;
                let vw = v + wy;
                let base = value_noise_2d(uw, vw, self.seed.wrapping_add(239));
                let detail = value_noise_2d(uw * 2.5, vw * 2.5, self.seed.wrapping_add(251));
                let combined = base * (1.0 - self.sec * 0.45) + detail * (self.sec * 0.45);
                let ridge = 1.0 - ((combined - self.density).abs() * 1.8).clamp(0.0, 0.75);
                (combined * 0.55 + ridge * 0.45).clamp(0.0, 1.0)
            }),
            _ => fill_loop!(|px, py, u, v| self.eval_raw_uv(px, py, u, v)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TextureCacheKey {
    width: u32,
    height: u32,
    kind: BrushTextureKind,
    scale_bits: u32,
    strength_bits: u32,
    contrast_bits: u32,
    density_bits: u32,
    angle_bits: u32,
    jitter_bits: u32,
    sec_bits: u32,
    seed: u32,
    invert: bool,
}

impl TextureCacheKey {
    fn new(width: u32, height: u32, v2: &BrushEngineV2Options) -> Self {
        Self {
            width,
            height,
            kind: v2.texture,
            scale_bits: v2.texture_scale.to_bits(),
            strength_bits: v2.texture_strength.to_bits(),
            contrast_bits: v2.texture_params.contrast.to_bits(),
            density_bits: v2.texture_params.density.to_bits(),
            angle_bits: v2.texture_params.angle_deg.to_bits(),
            jitter_bits: v2.texture_params.jitter.to_bits(),
            sec_bits: v2.texture_params.secondary_mix.to_bits(),
            seed: v2.texture_params.seed,
            invert: v2.texture_params.invert,
        }
    }
}

/// Persistent canvas-locked sparse 64×64 procedural texture tile cache.
///
/// Each touched 64×64 tile is evaluated ONCE (in parallel across cores) and
/// stored as 4 KB of quantized `u8` modulation factors, turning overlapping dab
/// texture lookups into single-byte L1 reads across the entire stroke and across
/// consecutive strokes using the same texture settings.
#[derive(Clone, Debug, Default)]
pub struct BrushTextureCache {
    key: Option<TextureCacheKey>,
    tiles_x: usize,
    tiles_y: usize,
    tile_dir: Vec<u32>,
    tiles: Vec<Box<[u8; TILE_PIXELS]>>,
}

impl BrushTextureCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.key = None;
        self.tiles.clear();
        self.tile_dir.fill(EMPTY_SLOT);
    }

    fn sync_config(&mut self, width: u32, height: u32, v2: &BrushEngineV2Options) {
        let key = TextureCacheKey::new(width, height, v2);
        if self.key == Some(key) {
            return;
        }
        let tiles_x = (width as usize).div_ceil(TILE_SIZE);
        let tiles_y = (height as usize).div_ceil(TILE_SIZE);
        let dir_len = tiles_x * tiles_y;
        if self.tile_dir.len() != dir_len {
            self.tile_dir.resize(dir_len, EMPTY_SLOT);
        }
        self.tile_dir.fill(EMPTY_SLOT);
        self.tiles.clear();
        self.tiles_x = tiles_x;
        self.tiles_y = tiles_y;
        self.key = Some(key);
    }

    /// Ensure all `(tx, ty)` tiles exist, baking newly missing tiles in parallel.
    fn ensure_tiles_parallel(
        &mut self,
        width: u32,
        height: u32,
        v2: &BrushEngineV2Options,
        coords: &[(i32, i32)],
    ) {
        self.sync_config(width, height, v2);
        let mut to_bake: Vec<(i32, i32, usize)> = Vec::new();
        for &(tx, ty) in coords {
            let dir_idx = ty as usize * self.tiles_x + tx as usize;
            if self.tile_dir[dir_idx] == EMPTY_SLOT {
                let slot = self.tiles.len();
                self.tile_dir[dir_idx] = slot as u32;
                self.tiles.push(Box::new([255u8; TILE_PIXELS]));
                to_bake.push((tx, ty, slot));
            }
        }
        if to_bake.is_empty() {
            return;
        }
        let prepared = PreparedBrushTexture::new(
            v2.texture,
            v2.texture_scale,
            &v2.texture_params,
            v2.texture_strength,
        );
        let tiles_ptr = SendMutPtr(self.tiles.as_mut_ptr());
        if to_bake.len() >= 2 {
            par_for_index(to_bake.len(), |i| {
                let (tx, ty, slot) = to_bake[i];
                // Safety: each `slot` in `to_bake` is strictly unique.
                let tile: &mut [u8; TILE_PIXELS] = unsafe { &mut **tiles_ptr.ptr().add(slot) };
                prepared.fill_tile_64(tx, ty, tile);
            });
        } else {
            let (tx, ty, slot) = to_bake[0];
            prepared.fill_tile_64(tx, ty, &mut self.tiles[slot]);
        }
    }

    #[inline(always)]
    fn tile_slot(&self, tx: i32, ty: i32) -> u32 {
        self.tile_dir[ty as usize * self.tiles_x + tx as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TipMaskKey {
    tip_shape: BrushTipShape,
    radius_q: u32,
    aspect_q: u16,
    angle_q: u16,
    hardness_q: u16,
    wet_edges: bool,
}

#[derive(Clone, Debug)]
struct PreparedTipMask {
    key: TipMaskKey,
    reach: i32,
    side: usize,
    row_spans: Vec<(u16, u16)>,
    data: Vec<u8>,
}

impl PreparedTipMask {
    fn build(
        key: TipMaskKey,
        radius: f32,
        aspect: f32,
        sin_a: f32,
        cos_a: f32,
        inner: f32,
        wet_edges: bool,
    ) -> Self {
        let reach = (radius.ceil() as i32).max(1);
        let side = (2 * reach + 1) as usize;
        let inv_r = 1.0 / radius;
        let inv_aspect = 1.0 / aspect;
        let ax = cos_a * inv_r;
        let ay = sin_a * inv_r;
        let bx = -sin_a * inv_r * inv_aspect;
        let by = cos_a * inv_r * inv_aspect;
        let inv_edge = 1.0 / (1.0 - inner).max(0.001);
        let inner_sq = inner * inner;

        let mut data = vec![0u8; side * side];
        let mut row_spans = vec![(0u16, 0u16); side];

        for row_idx in 0..side {
            let dy = row_idx as i32 - reach;
            let dyf = dy as f32;
            let dxf0 = (-reach) as f32;
            let mut lx = dxf0 * ax + dyf * ay;
            let mut ly = dxf0 * bx + dyf * by;
            let row = &mut data[row_idx * side..(row_idx + 1) * side];
            let mut span_lo = u16::MAX;
            let mut span_hi = 0u16;

            for (col_idx, dst) in row.iter_mut().enumerate() {
                let norm_dist = match key.tip_shape {
                    BrushTipShape::Round | BrushTipShape::Calligraphy => {
                        let d2 = lx * lx + ly * ly;
                        if d2 > 1.0 {
                            2.0
                        } else if d2 <= inner_sq && !wet_edges {
                            0.0
                        } else {
                            d2.sqrt()
                        }
                    }
                    BrushTipShape::Flat => lx.abs().max(ly.abs()),
                    BrushTipShape::Star => {
                        let d2 = lx * lx + ly * ly;
                        if d2 > 1.0 {
                            2.0
                        } else if d2 <= 1e-12 {
                            0.0
                        } else {
                            let r = d2.sqrt();
                            let c = lx / r;
                            let c2 = c * c;
                            let cos5 = c * (16.0 * c2 * c2 - 20.0 * c2 + 5.0);
                            let star_mod = 0.65 + 0.35 * cos5;
                            r / star_mod
                        }
                    }
                    BrushTipShape::Bristle | BrushTipShape::Spray => 2.0,
                };
                if norm_dist <= 1.0 {
                    let mut falloff = if norm_dist <= inner {
                        1.0
                    } else {
                        1.0 - ((norm_dist - inner) * inv_edge).clamp(0.0, 1.0)
                    };
                    if wet_edges {
                        let rim = ((norm_dist - 0.65) * (1.0 / 0.35)).clamp(0.0, 1.0);
                        falloff = (falloff * (0.55 + 0.75 * rim)).clamp(0.0, 1.0);
                    }
                    let v = (falloff * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    if v > 0 {
                        *dst = v;
                        let c = col_idx as u16;
                        if span_lo == u16::MAX {
                            span_lo = c;
                        }
                        span_hi = c + 1;
                    }
                }
                lx += ax;
                ly += bx;
            }
            if span_lo != u16::MAX {
                row_spans[row_idx] = (span_lo, span_hi);
            }
        }

        Self {
            key,
            reach,
            side,
            row_spans,
            data,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct BrushTipCache {
    masks: Vec<PreparedTipMask>,
    total_bytes: usize,
}

impl BrushTipCache {
    fn trim_before_batch(&mut self) {
        while !self.masks.is_empty()
            && (self.masks.len() > MAX_TIP_CACHE_ENTRIES || self.total_bytes > MAX_TIP_CACHE_BYTES)
        {
            let removed = self.masks.remove(0);
            self.total_bytes = self
                .total_bytes
                .saturating_sub(removed.data.len() + removed.row_spans.len() * 4);
        }
    }

    fn get_or_build(
        &mut self,
        tip_shape: BrushTipShape,
        radius: f32,
        aspect: f32,
        angle_rad: f32,
        inner: f32,
        wet_edges: bool,
    ) -> Option<usize> {
        if matches!(tip_shape, BrushTipShape::Bristle | BrushTipShape::Spray)
            || radius > MAX_CACHED_TIP_RADIUS
        {
            return None;
        }
        let radius_q = if radius <= 32.0 {
            (radius * 4.0).round() as u32
        } else {
            (radius * 2.0).round() as u32
        };
        let q_radius = if radius <= 32.0 {
            (radius_q as f32 * 0.25).max(MIN_RADIUS)
        } else {
            (radius_q as f32 * 0.5).max(MIN_RADIUS)
        };
        let rotation_invariant = tip_shape == BrushTipShape::Round && (aspect - 1.0).abs() < 1e-3;
        let angle_q = if rotation_invariant {
            0
        } else {
            let norm = angle_rad.rem_euclid(std::f32::consts::TAU);
            ((norm * (720.0 / std::f32::consts::TAU)).round() as u16) % 720
        };
        let q_angle = if rotation_invariant {
            0.0
        } else {
            (angle_q as f32) * (std::f32::consts::TAU / 720.0)
        };
        let key = TipMaskKey {
            tip_shape,
            radius_q,
            aspect_q: (aspect * 200.0).round() as u16,
            angle_q,
            hardness_q: (inner * 255.0).round() as u16,
            wet_edges,
        };
        if let Some(idx) = self.masks.iter().position(|m| m.key == key) {
            return Some(idx);
        }
        let (sin_a, cos_a) = q_angle.sin_cos();
        let mask = PreparedTipMask::build(key, q_radius, aspect, sin_a, cos_a, inner, wet_edges);
        let bytes = mask.data.len() + mask.row_spans.len() * 4;
        self.total_bytes += bytes;
        self.masks.push(mask);
        Some(self.masks.len() - 1)
    }
}

/// Reusable scratch & cache container persisted on `EditorApp` across frames
/// and strokes. Holds:
/// - Canvas-locked sparse 64×64 procedural texture tiles (`BrushTextureCache`)
/// - Pre-baked 2D tip falloff masks (`BrushTipCache`)
/// - Reusable flat tile-binning scratch buffers (zero per-frame heap churn)
#[derive(Clone, Debug, Default)]
pub struct BrushRenderCache {
    texture: BrushTextureCache,
    tips: BrushTipCache,
    // Reusable scratch for tile-major binning:
    bin_dir_w: usize,
    bin_dir_h: usize,
    bin_dir: Vec<u32>,
    work_tiles: Vec<TileWork>,
    work_coords: Vec<(i32, i32)>,
    dab_bins: Vec<u32>,
    write_cursors: Vec<u32>,
    dabs: Vec<PreparedDab>,
    tile_dirty: Vec<Option<Rect>>,
}

impl BrushRenderCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.texture.clear();
        self.tips.masks.clear();
        self.tips.total_bytes = 0;
    }

    fn prepare_bin_dir(&mut self, tiles_x: usize, tiles_y: usize) {
        let len = tiles_x * tiles_y;
        if self.bin_dir.len() != len {
            self.bin_dir.resize(len, EMPTY_SLOT);
        }
        self.bin_dir_w = tiles_x;
        self.bin_dir_h = tiles_y;
    }
}

/// Sparse 64×64 bitset recording every pixel that received non-zero brush
/// coverage during a stroke (`512 bytes` per touched tile).
///
/// Populated inline inside the brush rasterizer so "Auto-select drawn pixels"
/// requires ZERO full-canvas Surface allocation and ZERO second brush pass.
#[derive(Clone, Debug)]
pub struct StrokeFootprint {
    width: u32,
    height: u32,
    tiles_x: usize,
    tiles_y: usize,
    tile_dir: Vec<u32>,
    tiles: Vec<Box<[u64; TILE_SIZE]>>,
    tile_coords: Vec<(i32, i32)>,
    dirty_bounds: Option<Rect>,
}

impl StrokeFootprint {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            tiles_x: (width as usize).div_ceil(TILE_SIZE),
            tiles_y: (height as usize).div_ceil(TILE_SIZE),
            tile_dir: Vec::new(),
            tiles: Vec::new(),
            tile_coords: Vec::new(),
            dirty_bounds: None,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty() && self.dirty_bounds.is_none()
    }

    pub fn dirty_bounds(&self) -> Option<Rect> {
        self.dirty_bounds
    }

    pub fn note_dirty_rect(&mut self, rect: Option<Rect>) {
        if let Some(r) = rect {
            self.dirty_bounds = Some(match self.dirty_bounds {
                Some(acc) => acc.union(r).unwrap_or(acc),
                None => r,
            });
        }
    }

    fn ensure_tiles(&mut self, coords: &[(i32, i32)]) {
        if self.tile_dir.is_empty() && !coords.is_empty() {
            self.tile_dir.resize(self.tiles_x * self.tiles_y, EMPTY_SLOT);
        }
        for &(tx, ty) in coords {
            let dir_idx = ty as usize * self.tiles_x + tx as usize;
            if self.tile_dir[dir_idx] == EMPTY_SLOT {
                let slot = self.tiles.len() as u32;
                self.tile_dir[dir_idx] = slot;
                self.tiles.push(Box::new([0u64; TILE_SIZE]));
                self.tile_coords.push((tx, ty));
            }
        }
    }

    #[inline(always)]
    fn tile_slot(&self, tx: i32, ty: i32) -> u32 {
        self.tile_dir[ty as usize * self.tiles_x + tx as usize]
    }

    #[inline(always)]
    fn mark_pixel(&mut self, px: i32, py: i32) {
        if px < 0 || py < 0 || px >= self.width as i32 || py >= self.height as i32 {
            return;
        }
        if self.tile_dir.is_empty() {
            self.tile_dir.resize(self.tiles_x * self.tiles_y, EMPTY_SLOT);
        }
        let tx = px >> TILE_SHIFT;
        let ty = py >> TILE_SHIFT;
        let dir_idx = ty as usize * self.tiles_x + tx as usize;
        let slot = if self.tile_dir[dir_idx] == EMPTY_SLOT {
            let s = self.tiles.len() as u32;
            self.tile_dir[dir_idx] = s;
            self.tiles.push(Box::new([0u64; TILE_SIZE]));
            self.tile_coords.push((tx, ty));
            s as usize
        } else {
            self.tile_dir[dir_idx] as usize
        };
        let lx = (px as usize) & TILE_MASK;
        let ly = (py as usize) & TILE_MASK;
        self.tiles[slot][ly] |= 1u64 << lx;
    }

    /// Record a Bresenham sized pencil segment into this sparse footprint (zero
    /// full-canvas Surface allocation).
    pub fn mark_pencil_line_sized(
        &mut self,
        selection: Option<&Selection>,
        from: Point,
        to: Point,
        size: u32,
        skip_first: bool,
    ) {
        let size = size.clamp(1, 32) as i32;
        let half = size / 2;
        let w = self.width as i32;
        let h = self.height as i32;
        let sel_mask = selection.and_then(|s| {
            (s.width() == self.width && s.height() == self.height).then(|| s.mask())
        });
        let surf_w = self.width as usize;

        let mut stamp_sq = |cx: i32, cy: i32| {
            let x0 = (cx - half).max(0);
            let y0 = (cy - half).max(0);
            let x1 = (cx - half + size).min(w);
            let y1 = (cy - half + size).min(h);
            for py in y0..y1 {
                let row = py as usize * surf_w;
                for px in x0..x1 {
                    if let Some(m) = sel_mask
                        && m[row + px as usize] == 0
                    {
                        continue;
                    }
                    self.mark_pixel(px, py);
                }
            }
        };

        let mut x0 = from.x;
        let mut y0 = from.y;
        let x1 = to.x;
        let y1 = to.y;
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut first = true;
        loop {
            if !(first && skip_first && from != to) {
                stamp_sq(x0, y0);
            }
            first = false;
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                if x0 == x1 {
                    break;
                }
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                if y0 == y1 {
                    break;
                }
                err += dx;
                y0 += sy;
            }
        }
    }

    /// Build the combined `(surface_diff ∪ footprint)` selection by scanning ONLY
    /// the touched tiles (or `dirty_bounds` fallback when no tiles were recorded).
    pub fn build_drawn_selection(
        &self,
        before: &Surface,
        after: &Surface,
        alpha_lock: bool,
    ) -> Option<Selection> {
        let w = self.width;
        let h = self.height;
        if w == 0
            || h == 0
            || before.width() != w
            || before.height() != h
            || after.width() != w
            || after.height() != h
            || (self.tile_coords.is_empty() && self.dirty_bounds.is_none())
        {
            return None;
        }
        let surf_w = w as usize;
        let before_px = before.pixels();
        let after_px = after.pixels();
        let mut mask = vec![0u8; surf_w * h as usize];
        let mut any = false;

        // 1. Mark every bit recorded in the sparse footprint tiles (handles same-color overlap
        // and covers every pixel modified by brush/pencil without scanning empty bbox area).
        for (slot, &(tx, ty)) in self.tile_coords.iter().enumerate() {
            let x0 = (tx as usize) << TILE_SHIFT;
            let y0 = (ty as usize) << TILE_SHIFT;
            let max_ly = (h as usize).saturating_sub(y0).min(TILE_SIZE);
            let max_lx = (w as usize).saturating_sub(x0).min(TILE_SIZE);
            let bits = &*self.tiles[slot];
            for ly in 0..max_ly {
                let mut word = bits[ly];
                if word == 0 {
                    continue;
                }
                let row_base = (y0 + ly) * surf_w + x0;
                while word != 0 {
                    let lx = word.trailing_zeros() as usize;
                    word &= word - 1;
                    if lx >= max_lx {
                        break;
                    }
                    let idx = row_base + lx;
                    if !alpha_lock || before_px[idx].a > 0 {
                        mask[idx] = 255;
                        any = true;
                    }
                }
            }
        }

        // 2. Fallback diff scan inside `dirty_bounds` only when no footprint tiles were recorded.
        if self.tile_coords.is_empty()
            && let Some(bounds) = self
                .dirty_bounds
                .and_then(|r| r.intersect(Rect::new(0, 0, w, h)))
        {
            let x0 = bounds.x as usize;
            let x1 = bounds.right() as usize;
            for py in bounds.y as usize..bounds.bottom() as usize {
                let row = py * surf_w;
                for px in x0..x1 {
                    let idx = row + px;
                    if before_px[idx] != after_px[idx] {
                        mask[idx] = 255;
                        any = true;
                    }
                }
            }
        }

        if !any {
            return None;
        }
        Selection::from_mask(w, h, mask).filter(|s| !s.is_empty())
    }
}

/// Compact 32 KB per-tile accumulator (down from 48 KB across 3 heap `Vec`s).
/// Fits cleanly in L1d cache and eliminates all per-pixel `Vec` bounds checks.
#[derive(Clone, Debug)]
pub(crate) struct StrokeAccumTile {
    before: [Rgba8; TILE_PIXELS],
    accum: [u16; TILE_PIXELS],
    applied_cov: [u16; TILE_PIXELS],
}

/// Sparse tile-based per-stroke coverage accumulator separating `Flow`
/// (per-dab buildup) from `Opacity` (maximum stroke alpha ceiling).
///
/// - Allocates **0 bytes** on `new(w, h)` and snapshots compact 32 KB 64×64 tiles
///   lazily via an O(1) flat tile directory (zero SipHash overhead).
/// - Tracks monotonic `applied_cov` per pixel (`u16` fixed-point, 256× finer than
///   8-bit alpha) so speed-based `dynamics_opacity` never washes out darker pixels
///   already laid down earlier in the same stroke.
/// - Accumulates all overlapping dabs within a frame in L1 cache and blends against
///   `before` at most ONCE per modified pixel per frame.
#[derive(Clone, Debug)]
pub struct StrokeOpacityAccumulator {
    width: u32,
    height: u32,
    tiles_x: usize,
    tiles_y: usize,
    tile_dir: Vec<u32>,
    pub(crate) tiles: Vec<Box<StrokeAccumTile>>,
}

impl StrokeOpacityAccumulator {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            tiles_x: (width as usize).div_ceil(TILE_SIZE),
            tiles_y: (height as usize).div_ceil(TILE_SIZE),
            tile_dir: Vec::new(),
            tiles: Vec::new(),
        }
    }

    fn ensure_tiles_parallel(
        &mut self,
        coords: &[(i32, i32)],
        surface_pixels: &[Rgba8],
        surf_w: usize,
        surf_h: usize,
    ) {
        if self.tile_dir.is_empty() && !coords.is_empty() {
            self.tile_dir.resize(self.tiles_x * self.tiles_y, EMPTY_SLOT);
        }
        let mut to_snap: Vec<(i32, i32, usize)> = Vec::new();
        for &(tx, ty) in coords {
            let dir_idx = ty as usize * self.tiles_x + tx as usize;
            if self.tile_dir[dir_idx] == EMPTY_SLOT {
                let slot = self.tiles.len();
                self.tile_dir[dir_idx] = slot as u32;
                self.tiles.push(Box::new(StrokeAccumTile {
                    before: [Rgba8::TRANSPARENT; TILE_PIXELS],
                    accum: [0u16; TILE_PIXELS],
                    applied_cov: [0u16; TILE_PIXELS],
                }));
                to_snap.push((tx, ty, slot));
            }
        }
        if to_snap.is_empty() {
            return;
        }
        let snap_one = |tx: i32, ty: i32, tile: &mut StrokeAccumTile| {
            let x0 = (tx as usize) << TILE_SHIFT;
            let y0 = (ty as usize) << TILE_SHIFT;
            let copy_w = surf_w.saturating_sub(x0).min(TILE_SIZE);
            let copy_h = surf_h.saturating_sub(y0).min(TILE_SIZE);
            for ly in 0..copy_h {
                let src_row = (y0 + ly) * surf_w + x0;
                let dst_row = ly * TILE_SIZE;
                tile.before[dst_row..dst_row + copy_w]
                    .copy_from_slice(&surface_pixels[src_row..src_row + copy_w]);
            }
        };
        if to_snap.len() >= 4 {
            let tiles_ptr = SendMutPtr(self.tiles.as_mut_ptr());
            par_for_index(to_snap.len(), |i| {
                let (tx, ty, slot) = to_snap[i];
                // Safety: each `slot` in `to_snap` is unique; `surface_pixels` is read-only.
                let tile: &mut StrokeAccumTile = unsafe { &mut **tiles_ptr.ptr().add(slot) };
                snap_one(tx, ty, tile);
            });
        } else {
            for (tx, ty, slot) in to_snap {
                snap_one(tx, ty, &mut self.tiles[slot]);
            }
        }
    }

    #[inline(always)]
    fn tile_slot(&self, tx: i32, ty: i32) -> u32 {
        self.tile_dir[ty as usize * self.tiles_x + tx as usize]
    }

    /// Paint a stroke segment (plain round or Brush Engine v2) using `flow`
    /// per dab and capping the cumulative stroke at `settings.opacity`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_line_dirty(
        &mut self,
        surface: &mut Surface,
        selection: Option<&Selection>,
        color: Rgba8,
        settings: &BrushSettings,
        v2: &BrushEngineV2Options,
        kind: BrushKind,
        from: Point,
        to: Point,
        skip_first: bool,
    ) -> Option<Rect> {
        self.paint_line_dirty_seeded(
            surface, selection, color, settings, v2, kind, from, to, skip_first, 0,
        )
    }

    /// Seeded variant of [`Self::paint_line_dirty`].
    #[allow(clippy::too_many_arguments)]
    pub fn paint_line_dirty_seeded(
        &mut self,
        surface: &mut Surface,
        selection: Option<&Selection>,
        color: Rgba8,
        settings: &BrushSettings,
        v2: &BrushEngineV2Options,
        kind: BrushKind,
        from: Point,
        to: Point,
        skip_first: bool,
        stroke_nonce: u32,
    ) -> Option<Rect> {
        self.paint_line_dirty_tapered(
            surface,
            selection,
            color,
            settings,
            v2,
            kind,
            from,
            to,
            settings.radius,
            skip_first,
            stroke_nonce,
        )
    }

    /// Seeded and radius-tapered variant of [`Self::paint_line_dirty`],
    /// interpolating dab radius smoothly from `radius_from` at `from` to
    /// `settings.radius` at `to`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_line_dirty_tapered(
        &mut self,
        surface: &mut Surface,
        selection: Option<&Selection>,
        color: Rgba8,
        settings: &BrushSettings,
        v2: &BrushEngineV2Options,
        kind: BrushKind,
        from: Point,
        to: Point,
        radius_from: f32,
        skip_first: bool,
        stroke_nonce: u32,
    ) -> Option<Rect> {
        let mut local_cache = BrushRenderCache::new();
        paint_brush_segments_batched(
            surface,
            selection,
            color,
            settings,
            v2,
            kind,
            &[(from, to)],
            radius_from,
            skip_first,
            stroke_nonce,
            Some(self),
            None,
            None,
            &mut local_cache,
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct PreparedDab {
    cx: i32,
    cy: i32,
    radius_sq: f32,
    inner_sq: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    ly_bristle_scale: f32,
    seed: u32,
    clip: Rect,
    tip_mask_idx: u32,
}

#[derive(Clone, Copy, Debug)]
struct TileWork {
    tx: i32,
    ty: i32,
    dab_start: u32,
    dab_len: u32,
    accum_slot: u32,
    tex_slot: u32,
    fp_slot: u32,
}

#[inline(always)]
fn eval_analytical_falloff(
    dab: &PreparedDab,
    tip_shape: BrushTipShape,
    plain_round: bool,
    inner: f32,
    inv_edge: f32,
    wet_edges: bool,
    px: i32,
    py: i32,
) -> f32 {
    let ddx = (px - dab.cx) as f32;
    let ddy = (py - dab.cy) as f32;
    let norm_dist = if plain_round {
        let d2 = ddx * ddx + ddy * ddy;
        if d2 > dab.radius_sq {
            return 0.0;
        }
        if d2 <= dab.inner_sq {
            return 1.0;
        }
        d2.sqrt() * dab.ax
    } else {
        let lx = ddx * dab.ax + ddy * dab.ay;
        let ly = ddx * dab.bx + ddy * dab.by;
        match tip_shape {
            BrushTipShape::Round | BrushTipShape::Calligraphy => {
                let d2 = lx * lx + ly * ly;
                if d2 > 1.0 {
                    return 0.0;
                }
                if d2 <= inner * inner && !wet_edges {
                    return 1.0;
                }
                d2.sqrt()
            }
            BrushTipShape::Flat => {
                let d = lx.abs().max(ly.abs());
                if d > 1.0 {
                    return 0.0;
                }
                d
            }
            BrushTipShape::Star => {
                let d2 = lx * lx + ly * ly;
                if d2 > 1.0 {
                    return 0.0;
                }
                if d2 <= 1e-12 {
                    0.0
                } else {
                    let r = d2.sqrt();
                    let c = lx / r;
                    let c2 = c * c;
                    let cos5 = c * (16.0 * c2 * c2 - 20.0 * c2 + 5.0);
                    let star_mod = 0.65 + 0.35 * cos5;
                    let nd = r / star_mod;
                    if nd > 1.0 {
                        return 0.0;
                    }
                    nd
                }
            }
            BrushTipShape::Bristle => {
                let d2 = lx * lx + ly * ly;
                if d2 > 1.0 {
                    return 0.0;
                }
                let ly_px = ly * dab.ly_bristle_scale;
                let bristle = (ly_px.sin() * 0.5 + 0.5)
                    * (0.5 + 0.5 * hash_unit(px, py, dab.seed.wrapping_add(7)));
                if bristle < 0.35 {
                    return 0.0;
                }
                d2.sqrt()
            }
            BrushTipShape::Spray => {
                let d2 = lx * lx + ly * ly;
                if d2 > 1.0 {
                    return 0.0;
                }
                // Reject >55% of disk pixels with cheap integer hash BEFORE calling sqrt!
                let h = hash_raw_xy(px, py, dab.seed.wrapping_add(19));
                const MAX_PROB_U32: u32 = ((0.45_f64 * 4_294_967_296.0) as u64) as u32;
                if h > MAX_PROB_U32 {
                    return 0.0;
                }
                let r = d2.sqrt();
                let prob = (1.0 - r) * 0.45;
                if ((h >> 8) as f32) * INV_U24 > prob {
                    return 0.0;
                }
                r
            }
        }
    };
    let mut falloff = if norm_dist <= inner {
        1.0
    } else {
        1.0 - ((norm_dist - inner) * inv_edge).clamp(0.0, 1.0)
    };
    if wet_edges {
        let rim = ((norm_dist - 0.65) * (1.0 / 0.35)).clamp(0.0, 1.0);
        falloff = (falloff * (0.55 + 0.75 * rim)).clamp(0.0, 1.0);
    }
    falloff
}

/// Generate variable-step arc-length dabs for one segment `(from -> to)`.
#[allow(clippy::too_many_arguments)]
fn emit_segment_dabs(
    from: Point,
    to: Point,
    r_from: f32,
    r_to: f32,
    spacing: f32,
    min_step: f32,
    skip_first: bool,
    scatter_factor: f32,
    base_angle_rad: f32,
    follow_stroke_angle: bool,
    aspect: f32,
    inner: f32,
    wet_edges: bool,
    tip_shape: BrushTipShape,
    plain_round: bool,
    stroke_nonce: u32,
    seg_idx: u32,
    surf_rect: Rect,
    spacing_carry: Option<&mut f32>,
    tip_cache: &mut BrushTipCache,
    out_dabs: &mut Vec<PreparedDab>,
) {
    let dx = (to.x - from.x) as f32;
    let dy = (to.y - from.y) as f32;
    let dist = dx.hypot(dy);
    if skip_first && dist <= 1e-4 {
        return;
    }
    let stroke_angle = if dist > 1e-3 { dy.atan2(dx) } else { 0.0 };
    let angle = base_angle_rad + if follow_stroke_angle { stroke_angle } else { 0.0 };
    let (sin_a, cos_a) = angle.sin_cos();
    let inv_aspect = 1.0 / aspect;

    let mut push_dab = |t: f32, dab_idx: u32| {
        let radius = (r_from + (r_to - r_from) * t).max(MIN_RADIUS);
        let reach = (radius.ceil() as i32).max(1);
        let mut sx = from.x as f32 + dx * t;
        let mut sy = from.y as f32 + dy * t;
        let seed = dab_idx
            .wrapping_mul(2_654_435_761)
            ^ (from.x as u32).wrapping_mul(1_597_334_677)
            ^ (to.y as u32).wrapping_mul(3_812_015_801)
            ^ stroke_nonce.wrapping_mul(2_246_822_519)
            ^ seg_idx.wrapping_mul(1_013_904_223);
        let scatter_px = scatter_factor * radius;
        if scatter_px > 0.0 {
            let rx = (hash_unit(sx as i32, sy as i32, seed) * 2.0 - 1.0) * scatter_px;
            let ry = (hash_unit(sy as i32, sx as i32, seed.wrapping_add(13)) * 2.0 - 1.0)
                * scatter_px;
            sx += rx;
            sy += ry;
        }
        let cx = sx.round() as i32;
        let cy = sy.round() as i32;
        let tip_mask_idx = tip_cache
            .get_or_build(tip_shape, radius, aspect, angle, inner, wet_edges)
            .map_or(EMPTY_SLOT, |i| i as u32);
        let eff_reach = if tip_mask_idx != EMPTY_SLOT {
            tip_cache.masks[tip_mask_idx as usize].reach
        } else {
            reach
        };
        let bounds = Rect::new(
            cx.saturating_sub(eff_reach),
            cy.saturating_sub(eff_reach),
            (2 * eff_reach + 1) as u32,
            (2 * eff_reach + 1) as u32,
        );
        let Some(clip) = bounds.intersect(surf_rect) else {
            return;
        };
        let inv_r = 1.0 / radius;
        let r_inner = radius * inner;
        out_dabs.push(PreparedDab {
            cx,
            cy,
            radius_sq: (radius + 1e-4) * (radius + 1e-4),
            inner_sq: (r_inner - 1e-4).max(0.0) * (r_inner - 1e-4).max(0.0),
            ax: if plain_round { inv_r } else { cos_a * inv_r },
            ay: if plain_round { 0.0 } else { sin_a * inv_r },
            bx: if plain_round { 0.0 } else { -sin_a * inv_r * inv_aspect },
            by: if plain_round { inv_r } else { cos_a * inv_r * inv_aspect },
            ly_bristle_scale: radius * 1.4,
            seed,
            clip,
            tip_mask_idx,
        });
    };

    if dist <= 1e-4 {
        if let Some(carry) = spacing_carry {
            *carry = 0.0;
        }
        push_dab(1.0, 0);
        return;
    }

    if let Some(carry) = spacing_carry {
        if !skip_first {
            push_dab(0.0, 0);
            *carry = 0.0;
        }
        let mut dab_idx = 1u32;
        let first_step = (r_from * spacing).max(min_step);
        let mut s = if *carry >= first_step {
            0.001_f32.min(dist)
        } else {
            first_step - *carry
        };
        if s > dist {
            *carry += dist;
            return;
        }
        let mut last_s = 0.0_f32;
        let inv_dist = 1.0 / dist;
        while s <= dist && u64::from(dab_idx) <= MAX_LINE_STAMPS {
            let t = (s * inv_dist).clamp(0.0, 1.0);
            push_dab(t, dab_idx);
            last_s = s;
            let r_here = (r_from + (r_to - r_from) * t).max(MIN_RADIUS);
            let step = (r_here * spacing).max(min_step);
            s += step;
            dab_idx += 1;
        }
        *carry = (dist - last_s).max(0.0);
        return;
    }

    // Standalone line API (no cross-frame carryover): stamps both endpoints
    // (or skips `from` when `skip_first == true`) with variable-step arc-length
    // spacing along tapered segments so fat-to-thin tapers never over-stamp.
    let uniform_radius = (r_from - r_to).abs() <= 1e-3;
    if uniform_radius {
        let step = (r_to * spacing).max(min_step);
        let steps = ((dist / step).ceil() as u64).min(MAX_LINE_STAMPS);
        let start_i = if skip_first && steps > 0 { 1 } else { 0 };
        for i in start_i..=steps {
            let t = if steps == 0 { 1.0 } else { i as f32 / steps as f32 };
            push_dab(t, i as u32);
        }
    } else {
        let inv_dist = 1.0 / dist;
        let mut dab_idx = 0u32;
        if !skip_first {
            push_dab(0.0, 0);
            dab_idx = 1;
        }
        let mut s = (r_from * spacing).max(min_step);
        let mut stamped_end = false;
        while s < dist && u64::from(dab_idx) < MAX_LINE_STAMPS {
            let t = (s * inv_dist).clamp(0.0, 1.0);
            push_dab(t, dab_idx);
            let r_here = (r_from + (r_to - r_from) * t).max(MIN_RADIUS);
            s += (r_here * spacing).max(min_step);
            dab_idx += 1;
        }
        if !stamped_end {
            push_dab(1.0, dab_idx);
            stamped_end = true;
        }
        let _ = stamped_end;
    }
}

/// Unified high-performance tile-batched multi-core brush engine.
///
/// Handles ALL combinations in a single L1-resident parallel pass:
/// - Plain round & Brush Engine v2 (all 6 tips, all 12 cached textures, wet edges, scatter)
/// - Direct mode (airbrush / opacity 100%) AND `StrokeOpacityAccumulator` mode
/// - Multiple symmetry / wrap-around segments batched together into one parallel dispatch
/// - Inline 1-bit `StrokeFootprint` recording (eliminates 2× auto-select re-rasterization)
/// - Optional cross-frame `spacing_carry` for FPS-independent spacing
#[allow(clippy::too_many_arguments)]
pub fn paint_brush_segments_batched(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    v2: &BrushEngineV2Options,
    kind: BrushKind,
    segments: &[(Point, Point)],
    radius_from: f32,
    skip_first: bool,
    stroke_nonce: u32,
    mut accumulator: Option<&mut StrokeOpacityAccumulator>,
    mut footprint: Option<&mut StrokeFootprint>,
    mut spacing_carry: Option<&mut f32>,
    cache: &mut BrushRenderCache,
) -> Option<Rect> {
    if surface.is_empty() || segments.is_empty() {
        return None;
    }
    let settings = settings.sanitized();
    let v2 = v2.sanitized();
    if settings.opacity <= 0.0 || (kind == BrushKind::Paint && color.a == 0) {
        return None;
    }
    let surf_w_u32 = surface.width();
    let surf_h_u32 = surface.height();
    if let Some(acc) = accumulator.as_deref()
        && (acc.width != surf_w_u32 || acc.height != surf_h_u32)
    {
        return None;
    }
    let surf_w = surf_w_u32 as usize;
    let surf_h = surf_h_u32 as usize;
    let surf_rect = Rect::new(0, 0, surf_w_u32, surf_h_u32);

    let r_to = settings.radius.max(MIN_RADIUS);
    let r_from = if radius_from.is_finite() {
        radius_from.clamp(MIN_RADIUS, MAX_BRUSH_RADIUS)
    } else {
        r_to
    };
    let plain_round = v2.is_plain_round();
    let tip_shape = v2.tip_shape;
    let aspect = match tip_shape {
        BrushTipShape::Calligraphy => v2.aspect_ratio.clamp(0.1, 0.35),
        BrushTipShape::Flat => v2.aspect_ratio.clamp(0.15, 0.6),
        _ => v2.aspect_ratio.clamp(0.1, 1.0),
    };
    let base_angle_rad = v2.angle_deg.to_radians();
    let scatter_factor = v2.scatter.clamp(0.0, 4.0);
    let inner = settings.hardness;
    let inv_edge = 1.0 / (1.0 - inner).max(0.001);
    let wet_edges = !plain_round && v2.wet_edges;
    let has_texture = !plain_round && v2.texture != BrushTextureKind::None && v2.texture_strength > 0.0;
    let min_step = if plain_round && accumulator.is_none() { 1.0 } else { 0.5 };

    // 1. Emit all clipped dabs across every segment (primary + symmetry + wrap-around).
    // Trim tip cache BEFORE emission so indices stored in `cache.dabs` never shift.
    cache.tips.trim_before_batch();
    cache.dabs.clear();
    let initial_carry = spacing_carry.as_deref().copied();
    let mut final_carry = initial_carry;
    for (seg_idx, &(from, to)) in segments.iter().enumerate() {
        let seg_skip = skip_first && from != to;
        let mut local_carry = initial_carry;
        emit_segment_dabs(
            from,
            to,
            r_from,
            r_to,
            settings.spacing,
            min_step,
            seg_skip,
            scatter_factor,
            base_angle_rad,
            v2.follow_stroke_angle,
            aspect,
            inner,
            wet_edges,
            tip_shape,
            plain_round,
            stroke_nonce,
            seg_idx as u32,
            surf_rect,
            local_carry.as_mut(),
            &mut cache.tips,
            &mut cache.dabs,
        );
        if seg_idx == 0 {
            final_carry = local_carry;
        }
    }
    if let (Some(out_carry), Some(val)) = (spacing_carry.as_deref_mut(), final_carry) {
        *out_carry = val;
    }
    if cache.dabs.is_empty() {
        return None;
    }

    // 2. Counting-sort dabs into 64×64 tile bins (zero HashMap, zero per-tile Vec allocs).
    let tiles_x = surf_w.div_ceil(TILE_SIZE);
    let tiles_y = surf_h.div_ceil(TILE_SIZE);
    cache.prepare_bin_dir(tiles_x, tiles_y);
    cache.work_tiles.clear();
    cache.work_coords.clear();

    for dab in &cache.dabs {
        let tx0 = dab.clip.x >> TILE_SHIFT;
        let ty0 = dab.clip.y >> TILE_SHIFT;
        let tx1 = (dab.clip.right() - 1) >> TILE_SHIFT;
        let ty1 = (dab.clip.bottom() - 1) >> TILE_SHIFT;
        for ty in ty0..=ty1 {
            let row_off = ty as usize * tiles_x;
            for tx in tx0..=tx1 {
                let dir_idx = row_off + tx as usize;
                let slot = cache.bin_dir[dir_idx];
                if slot == EMPTY_SLOT {
                    let new_slot = cache.work_tiles.len() as u32;
                    cache.bin_dir[dir_idx] = new_slot;
                    cache.work_tiles.push(TileWork {
                        tx,
                        ty,
                        dab_start: 0,
                        dab_len: 1,
                        accum_slot: EMPTY_SLOT,
                        tex_slot: EMPTY_SLOT,
                        fp_slot: EMPTY_SLOT,
                    });
                    cache.work_coords.push((tx, ty));
                } else {
                    cache.work_tiles[slot as usize].dab_len += 1;
                }
            }
        }
    }

    let mut total_refs = 0u32;
    cache.write_cursors.clear();
    cache.write_cursors.reserve(cache.work_tiles.len());
    for tile in &mut cache.work_tiles {
        tile.dab_start = total_refs;
        cache.write_cursors.push(total_refs);
        total_refs += tile.dab_len;
    }
    cache.dab_bins.resize(total_refs as usize, 0);
    for (dab_idx, dab) in cache.dabs.iter().enumerate() {
        let tx0 = dab.clip.x >> TILE_SHIFT;
        let ty0 = dab.clip.y >> TILE_SHIFT;
        let tx1 = (dab.clip.right() - 1) >> TILE_SHIFT;
        let ty1 = (dab.clip.bottom() - 1) >> TILE_SHIFT;
        for ty in ty0..=ty1 {
            let row_off = ty as usize * tiles_x;
            for tx in tx0..=tx1 {
                let slot = cache.bin_dir[row_off + tx as usize] as usize;
                let pos = cache.write_cursors[slot] as usize;
                cache.dab_bins[pos] = dab_idx as u32;
                cache.write_cursors[slot] += 1;
            }
        }
    }
    // Reset only the touched directory slots (O(touched_tiles), never full memset).
    for &(tx, ty) in &cache.work_coords {
        cache.bin_dir[ty as usize * tiles_x + tx as usize] = EMPTY_SLOT;
    }

    // 3. Ensure texture cache tiles, accumulator tiles, and footprint tiles upfront.
    if has_texture {
        cache
            .texture
            .ensure_tiles_parallel(surf_w_u32, surf_h_u32, &v2, &cache.work_coords);
        for tile in &mut cache.work_tiles {
            tile.tex_slot = cache.texture.tile_slot(tile.tx, tile.ty);
        }
    }
    let dst_pixels = surface.pixels_mut();
    if let Some(acc) = accumulator.as_deref_mut() {
        acc.ensure_tiles_parallel(&cache.work_coords, dst_pixels, surf_w, surf_h);
        for tile in &mut cache.work_tiles {
            tile.accum_slot = acc.tile_slot(tile.tx, tile.ty);
        }
    }
    if let Some(fp) = footprint.as_deref_mut() {
        fp.ensure_tiles(&cache.work_coords);
        for tile in &mut cache.work_tiles {
            tile.fp_slot = fp.tile_slot(tile.tx, tile.ty);
        }
    }

    // 4. Execute all disjoint 64×64 tiles (in parallel via persistent worker pool).
    let sel_mask = selection
        .and_then(|s| (s.width() == surf_w_u32 && s.height() == surf_h_u32).then(|| s.mask()));
    let src_blend = NormalBlendSrc::new(color);
    let flow = settings.flow.clamp(0.01, 1.0);
    let max_opacity = settings.opacity.clamp(0.0, 1.0);
    let direct_opacity = (max_opacity * flow).clamp(0.0, 1.0);
    let flow_inv255 = flow * INV_255;
    let max_op_inv255 = max_opacity * INV_255;
    let direct_inv255 = direct_opacity * INV_255;
    let direct_inv65025 = direct_opacity * (INV_255 * INV_255);
    let max_op_u16 = (max_opacity * 65_535.0 + 0.5).clamp(0.0, 65_535.0) as u16;
    let use_accum = accumulator.is_some();

    let work_count = cache.work_tiles.len();
    cache.tile_dirty.resize(work_count, None);
    cache.tile_dirty.fill(None);

    let dst_ptr = SendMutPtr(dst_pixels.as_mut_ptr());
    let accum_ptr = accumulator
        .as_deref_mut()
        .map(|acc| SendMutPtr(acc.tiles.as_mut_ptr()));
    let fp_ptr = footprint
        .as_deref_mut()
        .map(|fp| SendMutPtr(fp.tiles.as_mut_ptr()));
    let dirty_ptr = SendMutPtr(cache.tile_dirty.as_mut_ptr());

    let work_tiles = &cache.work_tiles;
    let dabs = &cache.dabs;
    let dab_bins = &cache.dab_bins;
    let tip_masks = &cache.tips.masks;
    let tex_tiles = &cache.texture.tiles;

    let process_tile = |work_idx: usize| {
        let tw = work_tiles[work_idx];
        let tile_x0 = tw.tx << TILE_SHIFT;
        let tile_y0 = tw.ty << TILE_SHIFT;
        let tile_x1 = (tile_x0 + TILE_SIZE as i32).min(surf_w_u32 as i32);
        let tile_y1 = (tile_y0 + TILE_SIZE as i32).min(surf_h_u32 as i32);
        let tex_tile: Option<&[u8; TILE_PIXELS]> = if tw.tex_slot != EMPTY_SLOT {
            Some(&tex_tiles[tw.tex_slot as usize])
        } else {
            None
        };
        // Safety: each `work_idx` owns a unique `(tx, ty)`, so its pixel region in
        // `dst_ptr`, its `accum_slot`, its `fp_slot`, and `dirty_ptr[work_idx]` are
        // strictly disjoint from every other worker.
        let mut accum_tile: Option<&mut StrokeAccumTile> =
            accum_ptr.map(|p| unsafe { &mut **p.ptr().add(tw.accum_slot as usize) });
        let mut fp_tile: Option<&mut [u64; TILE_SIZE]> =
            fp_ptr.map(|p| unsafe { &mut **p.ptr().add(tw.fp_slot as usize) });

        let dab_slice = &dab_bins[tw.dab_start as usize..(tw.dab_start + tw.dab_len) as usize];
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;

        if let Some(acc) = accum_tile.as_deref_mut() {
            // Accumulator mode: accumulate ALL overlapping dabs in L1 cache first,
            // then blend against `acc.before` ONCE per modified pixel!
            // When a procedural paper/grain texture is active, it acts as a
            // canvas-locked coverage ceiling (`max_opacity * tex_mod`) so dense
            // overlapping dabs (even Spacing=0.01) preserve crisp interior texture
            // instead of washing out to flat solid fill.
            let mut changed_mask = [0u64; TILE_SIZE];
            let mut any_changed = false;

            for &dab_idx in dab_slice {
                let dab = &dabs[dab_idx as usize];
                let y_start = dab.clip.y.max(tile_y0);
                let y_end = dab.clip.bottom().min(tile_y1);
                let x_clip_lo = dab.clip.x.max(tile_x0);
                let x_clip_hi = dab.clip.right().min(tile_x1);
                if y_start >= y_end || x_clip_lo >= x_clip_hi {
                    continue;
                }

                if dab.tip_mask_idx != EMPTY_SLOT {
                    let mask = &tip_masks[dab.tip_mask_idx as usize];
                    let mask_origin_x = dab.cx - mask.reach;
                    let mask_origin_y = dab.cy - mask.reach;
                    for py in y_start..y_end {
                        let mask_y = (py - mask_origin_y) as usize;
                        let (span_lo, span_hi) = mask.row_spans[mask_y];
                        if span_lo >= span_hi {
                            continue;
                        }
                        let x_start = (mask_origin_x + span_lo as i32).max(x_clip_lo);
                        let x_end = (mask_origin_x + span_hi as i32).min(x_clip_hi);
                        if x_start >= x_end {
                            continue;
                        }
                        let ly = (py as usize) & TILE_MASK;
                        let tile_row = ly * TILE_SIZE;
                        let sel_row = sel_mask.map(|m| &m[py as usize * surf_w..]);
                        let mask_row_off = mask_y * mask.side;
                        let mask_x_off = (x_start - mask_origin_x) as usize;
                        let mask_slice = &mask.data[mask_row_off + mask_x_off..];
                        let mut changed_word = changed_mask[ly];
                        let mut fp_word = fp_tile.as_deref().map_or(0u64, |ft| ft[ly]);

                        for (i, px) in (x_start..x_end).enumerate() {
                            let lx = (px as usize) & TILE_MASK;
                            let tidx = tile_row + lx;
                            let bit = 1u64 << lx;
                            let tex_u8 = match tex_tile {
                                Some(tt) => {
                                    let t = tt[tidx];
                                    if t == 0 {
                                        continue;
                                    }
                                    t
                                }
                                None => 255,
                            };
                            let eff_max_op_u16 = if tex_u8 == 255 {
                                max_op_u16
                            } else {
                                ((u32::from(max_op_u16) * u32::from(tex_u8) + 127) / 255) as u16
                            };
                            // Early saturation skip when pixel already hit paper-grain ceiling.
                            let saturated = acc.accum[tidx] == u16::MAX
                                && acc.applied_cov[tidx] >= eff_max_op_u16;
                            if saturated && (fp_tile.is_none() || (fp_word & bit) != 0) {
                                continue;
                            }
                            if kind == BrushKind::Erase && acc.before[tidx].a == 0 {
                                continue;
                            }
                            let tip_u8 = mask_slice[i];
                            if tip_u8 == 0 {
                                continue;
                            }
                            let sel_u8 = match sel_row {
                                Some(sr) => sr[px as usize],
                                None => 255,
                            };
                            if sel_u8 == 0 {
                                continue;
                            }
                            let mut dab_cov = f32::from(tip_u8) * flow_inv255;
                            if sel_u8 != 255 {
                                dab_cov *= f32::from(sel_u8) * INV_255;
                            }
                            if dab_cov <= 0.0 {
                                continue;
                            }
                            if fp_tile.is_some() {
                                fp_word |= bit;
                            }
                            if saturated {
                                continue;
                            }
                            let prev_acc = acc.accum[tidx];
                            let inv_prev = 65_535.0_f32 - f32::from(prev_acc);
                            let mut new_acc =
                                (65_535.0_f32 - inv_prev * (1.0 - dab_cov)).clamp(0.0, 65_535.0)
                                    as u16;
                            if new_acc == prev_acc && prev_acc < u16::MAX {
                                new_acc = prev_acc + 1;
                            }
                            acc.accum[tidx] = new_acc;
                            let cand_cov = if tex_u8 == 255 {
                                (f32::from(new_acc) * max_opacity + 0.5).min(65_535.0) as u16
                            } else {
                                (f32::from(new_acc) * max_op_inv255 * f32::from(tex_u8) + 0.5)
                                    .min(65_535.0) as u16
                            };
                            if cand_cov > acc.applied_cov[tidx] {
                                acc.applied_cov[tidx] = cand_cov;
                                changed_word |= bit;
                                any_changed = true;
                            }
                        }
                        changed_mask[ly] = changed_word;
                        if let Some(ft) = fp_tile.as_deref_mut() {
                            ft[ly] = fp_word;
                        }
                    }
                } else {
                    // Analytical path (Bristle, Spray, or giant radius > 160).
                    for py in y_start..y_end {
                        let (x_start, x_end) = if plain_round {
                            let ddy = (py - dab.cy) as f32;
                            let rem = dab.radius_sq - ddy * ddy;
                            if rem < 0.0 {
                                continue;
                            }
                            let dx_max = rem.sqrt().floor() as i32;
                            let lo = (dab.cx - dx_max).max(x_clip_lo);
                            let hi = (dab.cx + dx_max + 1).min(x_clip_hi);
                            if lo >= hi {
                                continue;
                            }
                            (lo, hi)
                        } else {
                            (x_clip_lo, x_clip_hi)
                        };
                        let ly = (py as usize) & TILE_MASK;
                        let tile_row = ly * TILE_SIZE;
                        let sel_row = sel_mask.map(|m| &m[py as usize * surf_w..]);
                        let mut changed_word = changed_mask[ly];
                        let mut fp_word = fp_tile.as_deref().map_or(0u64, |ft| ft[ly]);

                        for px in x_start..x_end {
                            let lx = (px as usize) & TILE_MASK;
                            let tidx = tile_row + lx;
                            let bit = 1u64 << lx;
                            let tex_u8 = match tex_tile {
                                Some(tt) => {
                                    let t = tt[tidx];
                                    if t == 0 {
                                        continue;
                                    }
                                    t
                                }
                                None => 255,
                            };
                            let eff_max_op_u16 = if tex_u8 == 255 {
                                max_op_u16
                            } else {
                                ((u32::from(max_op_u16) * u32::from(tex_u8) + 127) / 255) as u16
                            };
                            let saturated = acc.accum[tidx] == u16::MAX
                                && acc.applied_cov[tidx] >= eff_max_op_u16;
                            if saturated && (fp_tile.is_none() || (fp_word & bit) != 0) {
                                continue;
                            }
                            if kind == BrushKind::Erase && acc.before[tidx].a == 0 {
                                continue;
                            }
                            let sel_u8 = match sel_row {
                                Some(sr) => sr[px as usize],
                                None => 255,
                            };
                            if sel_u8 == 0 {
                                continue;
                            }
                            let falloff = eval_analytical_falloff(
                                dab,
                                tip_shape,
                                plain_round,
                                inner,
                                inv_edge,
                                wet_edges,
                                px,
                                py,
                            );
                            if falloff <= 0.0 {
                                continue;
                            }
                            let mut dab_cov = (falloff * flow).min(1.0);
                            if sel_u8 != 255 {
                                dab_cov *= f32::from(sel_u8) * INV_255;
                            }
                            if dab_cov <= 0.0 {
                                continue;
                            }
                            if fp_tile.is_some() {
                                fp_word |= bit;
                            }
                            if saturated {
                                continue;
                            }
                            let prev_acc = acc.accum[tidx];
                            let inv_prev = 65_535.0_f32 - f32::from(prev_acc);
                            let mut new_acc =
                                (65_535.0_f32 - inv_prev * (1.0 - dab_cov)).clamp(0.0, 65_535.0)
                                    as u16;
                            if new_acc == prev_acc && prev_acc < u16::MAX {
                                new_acc = prev_acc + 1;
                            }
                            acc.accum[tidx] = new_acc;
                            let cand_cov = if tex_u8 == 255 {
                                (f32::from(new_acc) * max_opacity + 0.5).min(65_535.0) as u16
                            } else {
                                (f32::from(new_acc) * max_op_inv255 * f32::from(tex_u8) + 0.5)
                                    .min(65_535.0) as u16
                            };
                            if cand_cov > acc.applied_cov[tidx] {
                                acc.applied_cov[tidx] = cand_cov;
                                changed_word |= bit;
                                any_changed = true;
                            }
                        }
                        changed_mask[ly] = changed_word;
                        if let Some(ft) = fp_tile.as_deref_mut() {
                            ft[ly] = fp_word;
                        }
                    }
                }
            }

            // Single final composite pass for pixels modified in this tile.
            if any_changed {
                let max_ly = (tile_y1 - tile_y0) as usize;
                for ly in 0..max_ly {
                    let mut word = changed_mask[ly];
                    if word == 0 {
                        continue;
                    }
                    let py = tile_y0 + ly as i32;
                    let row_off = py as usize * surf_w;
                    let tile_row = ly * TILE_SIZE;
                    min_y = min_y.min(py);
                    max_y = max_y.max(py);
                    while word != 0 {
                        let lx = word.trailing_zeros() as usize;
                        word &= word - 1;
                        let px = tile_x0 + lx as i32;
                        min_x = min_x.min(px);
                        max_x = max_x.max(px);
                        let tidx = tile_row + lx;
                        let cov = f32::from(acc.applied_cov[tidx]) * INV_65535;
                        let out = match kind {
                            BrushKind::Paint => src_blend.blend_over(acc.before[tidx], cov),
                            BrushKind::Erase => {
                                let mut dst = acc.before[tidx];
                                dst.a = (f32::from(dst.a) * (1.0 - cov) + 0.5)
                                    .clamp(0.0, 255.0) as u8;
                                if dst.a == 0 { Rgba8::TRANSPARENT } else { dst }
                            }
                        };
                        unsafe {
                            *dst_ptr.ptr().add(row_off + px as usize) = out;
                        }
                    }
                }
            }
        } else {
            // Direct mode (airbrush or opacity == 1.0): stamp all overlapping dabs
            // sequentially inside this tile while its 64×64 pixels stay hot in L1!
            let full_opaque_paint =
                kind == BrushKind::Paint && color.a == 255 && direct_opacity >= 0.9999;
            for &dab_idx in dab_slice {
                let dab = &dabs[dab_idx as usize];
                let y_start = dab.clip.y.max(tile_y0);
                let y_end = dab.clip.bottom().min(tile_y1);
                let x_clip_lo = dab.clip.x.max(tile_x0);
                let x_clip_hi = dab.clip.right().min(tile_x1);
                if y_start >= y_end || x_clip_lo >= x_clip_hi {
                    continue;
                }

                if dab.tip_mask_idx != EMPTY_SLOT {
                    let mask = &tip_masks[dab.tip_mask_idx as usize];
                    let mask_origin_x = dab.cx - mask.reach;
                    let mask_origin_y = dab.cy - mask.reach;
                    for py in y_start..y_end {
                        let mask_y = (py - mask_origin_y) as usize;
                        let (span_lo, span_hi) = mask.row_spans[mask_y];
                        if span_lo >= span_hi {
                            continue;
                        }
                        let x_start = (mask_origin_x + span_lo as i32).max(x_clip_lo);
                        let x_end = (mask_origin_x + span_hi as i32).min(x_clip_hi);
                        if x_start >= x_end {
                            continue;
                        }
                        let ly = (py as usize) & TILE_MASK;
                        let tile_row = ly * TILE_SIZE;
                        let row_off = py as usize * surf_w;
                        let sel_row = sel_mask.map(|m| &m[row_off..]);
                        let mask_row_off = mask_y * mask.side;
                        let mask_x_off = (x_start - mask_origin_x) as usize;
                        let mask_slice = &mask.data[mask_row_off + mask_x_off..];
                        let mut fp_word = fp_tile.as_deref().map_or(0u64, |ft| ft[ly]);
                        let mut row_touched = false;

                        for (i, px) in (x_start..x_end).enumerate() {
                            let tip_u8 = mask_slice[i];
                            if tip_u8 == 0 {
                                continue;
                            }
                            let xu = px as usize;
                            let sel_u8 = match sel_row {
                                Some(sr) => sr[xu],
                                None => 255,
                            };
                            if sel_u8 == 0 {
                                continue;
                            }
                            let lx = xu & TILE_MASK;
                            let tidx = tile_row + lx;
                            let px_ptr = unsafe { dst_ptr.ptr().add(row_off + xu) };
                            let cur = unsafe { *px_ptr };
                            if kind == BrushKind::Erase && cur.a == 0 {
                                continue;
                            }
                            if full_opaque_paint
                                && cur == color
                                && (fp_tile.is_none() || (fp_word & (1u64 << lx)) != 0)
                            {
                                continue;
                            }
                            let mut cov = if let Some(tt) = tex_tile {
                                let tex_u8 = tt[tidx];
                                if tex_u8 == 0 {
                                    continue;
                                }
                                f32::from(u16::from(tip_u8) * u16::from(tex_u8)) * direct_inv65025
                            } else {
                                f32::from(tip_u8) * direct_inv255
                            };
                            if sel_u8 != 255 {
                                cov *= f32::from(sel_u8) * INV_255;
                            }
                            if cov <= 0.0 {
                                continue;
                            }
                            if fp_tile.is_some() {
                                fp_word |= 1u64 << lx;
                            }
                            let out = match kind {
                                BrushKind::Paint => src_blend.blend_over(cur, cov),
                                BrushKind::Erase => {
                                    let a = (f32::from(cur.a) * (1.0 - cov) + 0.5)
                                        .clamp(0.0, 255.0) as u8;
                                    if a == 0 {
                                        Rgba8::TRANSPARENT
                                    } else {
                                        Rgba8::new(cur.r, cur.g, cur.b, a)
                                    }
                                }
                            };
                            unsafe { *px_ptr = out };
                            min_x = min_x.min(px);
                            max_x = max_x.max(px);
                            row_touched = true;
                        }
                        if row_touched {
                            min_y = min_y.min(py);
                            max_y = max_y.max(py);
                        }
                        if let Some(ft) = fp_tile.as_deref_mut() {
                            ft[ly] = fp_word;
                        }
                    }
                } else {
                    for py in y_start..y_end {
                        let (x_start, x_end) = if plain_round {
                            let ddy = (py - dab.cy) as f32;
                            let rem = dab.radius_sq - ddy * ddy;
                            if rem < 0.0 {
                                continue;
                            }
                            let dx_max = rem.sqrt().floor() as i32;
                            let lo = (dab.cx - dx_max).max(x_clip_lo);
                            let hi = (dab.cx + dx_max + 1).min(x_clip_hi);
                            if lo >= hi {
                                continue;
                            }
                            (lo, hi)
                        } else {
                            (x_clip_lo, x_clip_hi)
                        };
                        let ly = (py as usize) & TILE_MASK;
                        let tile_row = ly * TILE_SIZE;
                        let row_off = py as usize * surf_w;
                        let sel_row = sel_mask.map(|m| &m[row_off..]);
                        let mut fp_word = fp_tile.as_deref().map_or(0u64, |ft| ft[ly]);
                        let mut row_touched = false;

                        for px in x_start..x_end {
                            let xu = px as usize;
                            let sel_u8 = match sel_row {
                                Some(sr) => sr[xu],
                                None => 255,
                            };
                            if sel_u8 == 0 {
                                continue;
                            }
                            let lx = xu & TILE_MASK;
                            let tidx = tile_row + lx;
                            let px_ptr = unsafe { dst_ptr.ptr().add(row_off + xu) };
                            let cur = unsafe { *px_ptr };
                            if kind == BrushKind::Erase && cur.a == 0 {
                                continue;
                            }
                            let mut falloff = eval_analytical_falloff(
                                dab,
                                tip_shape,
                                plain_round,
                                inner,
                                inv_edge,
                                wet_edges,
                                px,
                                py,
                            );
                            if falloff <= 0.0 {
                                continue;
                            }
                            if let Some(tt) = tex_tile {
                                let tex_u8 = tt[tidx];
                                if tex_u8 == 0 {
                                    continue;
                                }
                                falloff *= f32::from(tex_u8) * INV_255;
                            }
                            let mut cov = (falloff * direct_opacity).min(1.0);
                            if sel_u8 != 255 {
                                cov *= f32::from(sel_u8) * INV_255;
                            }
                            if cov <= 0.0 {
                                continue;
                            }
                            if fp_tile.is_some() {
                                fp_word |= 1u64 << lx;
                            }
                            let out = match kind {
                                BrushKind::Paint => src_blend.blend_over(cur, cov),
                                BrushKind::Erase => {
                                    let a = (f32::from(cur.a) * (1.0 - cov) + 0.5)
                                        .clamp(0.0, 255.0) as u8;
                                    if a == 0 {
                                        Rgba8::TRANSPARENT
                                    } else {
                                        Rgba8::new(cur.r, cur.g, cur.b, a)
                                    }
                                }
                            };
                            unsafe { *px_ptr = out };
                            min_x = min_x.min(px);
                            max_x = max_x.max(px);
                            row_touched = true;
                        }
                        if row_touched {
                            min_y = min_y.min(py);
                            max_y = max_y.max(py);
                        }
                        if let Some(ft) = fp_tile.as_deref_mut() {
                            ft[ly] = fp_word;
                        }
                    }
                }
            }
        }

        if min_x <= max_x && min_y <= max_y {
            let rect = Rect::new(
                min_x,
                min_y,
                (max_x - min_x + 1) as u32,
                (max_y - min_y + 1) as u32,
            );
            unsafe {
                *dirty_ptr.ptr().add(work_idx) = Some(rect);
            }
        }
    };

    // Dispatch across persistent worker pool when >= 2 tiles (and enough work to justify sync).
    let use_parallel = work_count >= 2
        && (total_refs >= 4 || work_count >= 4 || use_accum);
    if use_parallel {
        par_for_index(work_count, process_tile);
    } else {
        for idx in 0..work_count {
            process_tile(idx);
        }
    }

    let mut dirty: Option<Rect> = None;
    for rect in cache.tile_dirty.iter().copied().flatten() {
        dirty = Some(match dirty {
            Some(acc) => acc.union(rect).unwrap_or(acc),
            None => rect,
        });
    }
    if let Some(fp) = footprint {
        fp.note_dirty_rect(dirty);
    }
    dirty
}
