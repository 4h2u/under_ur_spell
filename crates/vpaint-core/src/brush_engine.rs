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
const MAX_TIP_CACHE_ENTRIES: usize = 256;
const MAX_TIP_CACHE_BYTES: usize = 8 * 1024 * 1024;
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
    // Quintic C2 smoothstep eliminates bilinear diamond/grid artifacts.
    let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);
    let n00 = hash_unit(ix, iy, seed);
    let n10 = hash_unit(ix + 1, iy, seed);
    let n01 = hash_unit(ix, iy + 1, seed);
    let n11 = hash_unit(ix + 1, iy + 1, seed);
    let a = n00 + (n10 - n00) * ux;
    let b = n01 + (n11 - n01) * ux;
    a + (b - a) * uy
}

/// 3-octave golden-angle rotated fBm normalized to span the full `[0.0, 1.0]`
/// dynamic range without axis-aligned grid pillows.
#[inline(always)]
fn fbm3_rotated(u: f32, v: f32, seed: u32) -> f32 {
    let n0 = value_noise_2d(u, v, seed);
    let u1 = (u * 0.8 - v * 0.6) * 2.07;
    let v1 = (u * 0.6 + v * 0.8) * 2.07;
    let n1 = value_noise_2d(u1, v1, seed.wrapping_add(31));
    let u2 = (u1 * 0.8 - v1 * 0.6) * 2.11;
    let v2 = (u1 * 0.6 + v1 * 0.8) * 2.11;
    let n2 = value_noise_2d(u2, v2, seed.wrapping_add(67));
    let raw = n0 * 0.50 + n1 * 0.32 + n2 * 0.18;
    ((raw - 0.22) * (1.0 / 0.56)).clamp(0.0, 1.0)
}

/// True for dry-media paper-tooth textures that transfer pigment via a paper
/// height-map (`Charcoal`, `ChalkDry`, `PaperGrain`) so light passes and soft
/// brush edges catch crisp paper peaks while leaving deep valleys open.
#[inline(always)]
pub(crate) fn texture_uses_height_map(kind: BrushTextureKind) -> bool {
    matches!(
        kind,
        BrushTextureKind::Charcoal | BrushTextureKind::ChalkDry | BrushTextureKind::PaperGrain
    )
}

#[inline(always)]
fn pow080_lut(v: f32) -> f32 {
    use std::sync::OnceLock;
    static LUT: OnceLock<[f32; 257]> = OnceLock::new();
    let table = LUT.get_or_init(|| {
        let mut t = [0.0f32; 257];
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = (i as f32 / 256.0).powf(0.80);
        }
        t
    });
    let x = v.clamp(0.0, 1.0) * 256.0;
    let idx = (x as usize).min(255);
    let frac = x - idx as f32;
    table[idx] + (table[idx + 1] - table[idx]) * frac
}

#[inline(always)]
fn splatter_sin_cos_lut() -> &'static [(f32, f32); 256] {
    use std::sync::OnceLock;
    static LUT: OnceLock<[(f32, f32); 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [(0.0f32, 1.0f32); 256];
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = (i as f32 * (std::f32::consts::TAU / 256.0)).sin_cos();
        }
        t
    })
}

/// Fast exact `(prod + 0x8000) / 65535` integer division without hardware div.
#[inline(always)]
fn div_65535(prod: u32) -> u32 {
    (prod + 1 + (prod >> 16)) >> 16
}

/// Compute `u16` Porter-Duff accumulation: `65535 - (65535 - prev) * (65535 - dab) / 65535`.
#[inline(always)]
fn accum_u16(prev: u16, dab_q16: u32) -> u16 {
    let inv_prev = 65_535u32 - u32::from(prev);
    let inv_dab = 65_535u32 - dab_q16.min(65_535);
    let rem = div_65535(inv_prev * inv_dab);
    let mut next = 65_535u32.saturating_sub(rem) as u16;
    if next == prev && prev < u16::MAX {
        next = prev + 1;
    }
    next
}

/// Dry-media paper-tooth height transfer (`load`, `height`, `strength` in `[0, 1]`).
/// Uses a gentle tooth-pickup curve so light Flow passes lay down crisp sketchy
/// ridges on paper peaks while heavy passes build velvety tone with open pores.
#[inline(always)]
pub(crate) fn eval_height_map_transfer(load: f32, height: f32, strength: f32) -> f32 {
    if load <= 0.0 {
        return 0.0;
    }
    let eff_load = pow080_lut(load);
    let valley = (1.0 - height) * strength * 0.90;
    let denom = (1.0 - valley * 0.68).max(0.16);
    ((eff_load - valley) / denom).clamp(0.0, 1.0)
}

/// Effective inner flat-zone hardness when Procreate-style `wet_edges` or
/// `burnt_edges` is enabled. Gently clamps very hard brushes so the boundary
/// retains a smooth transition zone for feathering or edge darkening.
#[inline(always)]
pub(crate) fn wet_edges_effective_inner(
    inner: f32,
    wet_edges: bool,
    wet_amount: f32,
    has_burnt_edges: bool,
) -> f32 {
    if wet_edges {
        let max_inner = 0.85 - wet_amount.clamp(0.0, 1.0) * 0.45;
        inner.min(max_inner)
    } else if has_burnt_edges {
        inner.min(0.76)
    } else {
        inner
    }
}

/// Procreate-style **Wet Edges**: softens and organically feathers the outer
/// stroke boundary into damp paper with subtle canvas-locked grain — **never**
/// adds a dark cartoon outline.
#[inline(always)]
pub(crate) fn eval_wet_edges_soften(
    load: f32,
    ref_load: f32,
    amount: f32,
    px: i32,
    py: i32,
) -> f32 {
    if load <= 0.0 || amount <= 0.0 {
        return load;
    }
    let ref_l = ref_load.clamp(0.05, 0.99);
    let u = (load / ref_l).clamp(0.0, 1.0);
    // Soft organic bleed noise along the boundary (vanishes deep inside the stroke).
    let fx = px as f32;
    let fy = py as f32;
    let bleed_noise = value_noise_2d(fx * 0.08, fy * 0.08, 731) * 0.65
        + value_noise_2d(fx * 0.25, fy * 0.25, 1907) * 0.35;
    let amt = amount.clamp(0.0, 1.0);
    let edge_zone = 4.0 * u * (1.0 - u);
    let warp = (bleed_noise - 0.50) * 0.32 * amt * edge_zone;
    let uw = (u + warp).clamp(0.0, 1.0);
    // Smooth damp-paper feathering curve (concave soften near outer edge).
    let gamma = 1.0 + amt * 1.15;
    let softened = uw.powf(gamma);
    if load > ref_l {
        (load * (1.0 - amt * 0.08)).clamp(0.0, 1.0)
    } else {
        (softened * ref_l).clamp(0.0, 1.0)
    }
}

/// Procreate-style **Burnt Edges** rim factor in `[0.0, 1.0]`.
/// Peaks smoothly along the stroke boundary transition (`u ≈ 0.38`) and fades
/// cleanly to `0.0` deep inside the stroke and at the outermost feathered edge.
#[inline(always)]
pub(crate) fn eval_burnt_edges_factor(
    load: f32,
    ref_load: f32,
    amount: f32,
    px: i32,
    py: i32,
) -> f32 {
    if load <= 0.0 || amount <= 0.0 {
        return 0.0;
    }
    let ref_l = ref_load.clamp(0.05, 0.99);
    let u = (load / ref_l).clamp(0.0, 1.0);
    if u >= 0.96 {
        return 0.0;
    }
    // Smooth asymmetric bell peaking at `u = 0.38`.
    let band = if u < 0.38 {
        let t = u * (1.0 / 0.38);
        t * t * (3.0 - 2.0 * t)
    } else {
        let d = (u - 0.38) * (1.0 / (0.96 - 0.38));
        let inv = 1.0 - d;
        inv * inv * (3.0 - 2.0 * inv)
    };
    let grain = value_noise_2d(px as f32 * 0.14, py as f32 * 0.14, 2411);
    let organic = 0.72 + 0.28 * grain;
    (band * amount.clamp(0.0, 1.0) * organic).clamp(0.0, 1.0)
}

/// Compute burnt-edge darkened/enriched pigment color using the selected blend mode.
#[inline(always)]
pub(crate) fn apply_burnt_edge_color(
    color: Rgba8,
    mode: crate::brush::BurntEdgesMode,
    burn: f32,
) -> Rgba8 {
    if burn <= 0.002 || matches!(mode, crate::brush::BurntEdgesMode::Normal) {
        return color;
    }
    let b = burn.clamp(0.0, 1.0);
    let ch = |v: u8| -> u8 {
        let c = f32::from(v) * INV_255;
        let target = match mode {
            crate::brush::BurntEdgesMode::Multiply => c * c,
            crate::brush::BurntEdgesMode::ColorBurn => {
                (1.0 - (1.0 - c) / c.max(0.20)).clamp(0.0, 1.0)
            }
            crate::brush::BurntEdgesMode::Darken => c * 0.50,
            crate::brush::BurntEdgesMode::Normal => c,
        };
        let out = c + (target - c) * b;
        (out * 255.0 + 0.5).clamp(0.0, 255.0) as u8
    };
    Rgba8::new(ch(color.r), ch(color.g), ch(color.b), color.a)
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
    jitter: f32,
    sec: f32,
    contrast: f32,
    invert: bool,
    // Pre-hoisted texture-specific constants:
    cut: f32,
    inv_noise_denom: f32,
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
        _strength: f32,
    ) -> Self {
        let s = scale.clamp(1.0, 64.0);
        let inv_s = 1.0 / s;
        let (sin_a, cos_a) = params.angle_deg.to_radians().sin_cos();
        let density = params.density.clamp(0.05, 1.0);
        let jitter = params.jitter.clamp(0.0, 1.0);
        let sec = params.secondary_mix.clamp(0.0, 1.0);
        let contrast = params.contrast.clamp(0.2, 3.0);
        let cut = 1.0 - density;
        let halftone_r = 0.14 + density * 0.38;
        let halftone_soft = (0.14 / contrast.max(0.2)).clamp(0.02, 0.30);

        let pow_exp = match kind {
            BrushTextureKind::CanvasWeave | BrushTextureKind::LinenCross => {
                (1.65 - density * 0.95).clamp(0.45, 2.0)
            }
            BrushTextureKind::WoodGrain => (2.6 - density * 1.4).clamp(0.6, 3.0),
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
            jitter,
            sec,
            contrast,
            invert: params.invert,
            cut,
            inv_noise_denom: 1.0 / (1.0 - cut * 0.65).max(0.08),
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

    /// Smooth interlocking over-under woven fabric height (zero cell-border seams).
    #[inline(always)]
    fn eval_woven_fabric(&self, u: f32, v: f32, slub: f32) -> f32 {
        let su = (u * std::f32::consts::PI).sin();
        let sv = (v * std::f32::consts::PI).sin();
        let tx = self.pow_fast(su.abs());
        let ty = self.pow_fast(sv.abs());
        // `su * sv` changes sign cleanly ONLY where `tx == 0` or `ty == 0`, so
        // alternating over/under threads interlock with zero blocky seams!
        let warp_over = (su * sv) >= 0.0;
        let warp_w = 0.65 + (1.0 - self.sec) * 0.35;
        let weft_w = 0.65 + self.sec * 0.35;
        let (over_t, under_t) = if warp_over {
            (tx * warp_w, ty * weft_w)
        } else {
            (ty * weft_w, tx * warp_w)
        };
        // Over-thread arches brightly on top, under-thread dips cleanly beneath,
        // and the corner gap where both threads approach zero opens to 0.0 pore!
        let woven = over_t.max(under_t * 0.42);
        // Subtle weave-crossing shadow dip along the over-thread edge.
        let arch = 0.72 + 0.28 * (if warp_over { sv.abs() } else { su.abs() });
        (woven * arch + slub).clamp(0.0, 1.0)
    }

    #[inline(always)]
    fn eval_raw_uv(&self, px: i32, py: i32, u: f32, v: f32) -> f32 {
        let seed = self.seed;
        match self.kind {
            BrushTextureKind::None => 1.0,
            BrushTextureKind::NoiseSpeckle => {
                // Crisp full-range stippled mineral/film grain.
                let fine = hash_unit(px, py, seed.wrapping_add(97));
                let coarse = fbm3_rotated(u * 2.2, v * 2.2, seed.wrapping_add(131));
                let w_coarse = self.jitter * 0.55;
                let mixed = fine * (1.0 - w_coarse) + coarse * w_coarse;
                ((mixed - self.cut * 0.65) * self.inv_noise_denom).clamp(0.0, 1.0)
            }
            BrushTextureKind::CanvasWeave => {
                // Primed artist canvas: clear woven warp/weft pillows with crisp corner pores.
                let slub = (value_noise_2d(u * 0.4, v * 0.4, seed.wrapping_add(47)) - 0.5) * 0.12;
                self.eval_woven_fabric(u * 0.9, v * 0.9, slub)
            }
            BrushTextureKind::PaperGrain => {
                // Cold-press watercolor paper: crisp fine isotropic hills & dimpled pits.
                let hills = fbm3_rotated(u * 2.2, v * 2.2, seed.wrapping_add(11));
                let pits = 1.0 - (value_noise_2d(u * 4.4, v * 4.4, seed.wrapping_add(37)) - 0.5).abs() * 2.0;
                let micro = hash_unit(px, py, seed.wrapping_add(59));
                let grain = hills * (0.68 - self.sec * 0.25)
                    + pits * (0.20 + self.sec * 0.15)
                    + micro * (0.12 + self.sec * 0.10);
                let lift = (self.density - 0.5) * 0.55;
                (grain + lift).clamp(0.0, 1.0)
            }
            BrushTextureKind::Hatching => {
                // Hand-drawn ink cross-hatching with organic wobble & clean open paper gaps.
                let wob1 = (value_noise_2d(u * 0.25, v * 0.35, seed.wrapping_add(19)) - 0.5)
                    * 0.35
                    * self.jitter;
                let wob2 = (value_noise_2d(u * 0.35 + 5.1, v * 0.25 - 2.3, seed.wrapping_add(29))
                    - 0.5)
                    * 0.35
                    * self.jitter;
                let d1 = ((u + wob1) * std::f32::consts::PI).sin().abs();
                let d2 = ((v + wob2) * std::f32::consts::PI).sin().abs();
                let width = (self.density * 0.55).clamp(0.06, 0.72);
                let aa = (width * 0.28).max(0.03);
                let line1 = (1.0 - ((d1 - (width - aa)) / aa).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                let line2 = (1.0 - ((d2 - (width - aa)) / aa).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                // Slight ink nib pressure variation along each hatch stroke.
                let ink_var =
                    0.82 + 0.18 * value_noise_2d(u * 0.5, v * 0.5, seed.wrapping_add(43));
                (line1.max(line2 * self.sec) * ink_var).clamp(0.0, 1.0)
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
                // Authentic charcoal on textured laid/cold-press paper:
                // isotropic granular paper tooth + crisp micro carbon grit +
                // subtle laid-paper ribs (NO stretched diagonal zebra camo!).
                let tooth = fbm3_rotated(u * 2.4, v * 2.4, seed.wrapping_add(71));
                let micro_tooth = value_noise_2d(u * 5.8, v * 5.8, seed.wrapping_add(103));
                let grit = hash_unit(px, py, seed.wrapping_add(89));
                // Subtle laid-paper rib undulating gently with the tooth.
                let rib = ((v * 1.15 + (tooth - 0.5) * 0.65) * std::f32::consts::TAU).sin() * 0.5
                    + 0.5;
                let j = self.jitter;
                let w_tooth = 0.48 - j * 0.10;
                let w_micro = 0.24 + j * 0.06;
                let w_grit = 0.16 + j * 0.10;
                let w_rib = 0.12 - j * 0.06;
                let raw = tooth * w_tooth + micro_tooth * w_micro + grit * w_grit + rib * w_rib;
                let shift = (self.density - 0.5) * 0.55;
                ((raw + shift - 0.14) * (1.0 / 0.72)).clamp(0.0, 1.0)
            }
            BrushTextureKind::Stipple => {
                // Two-layer jittered organic pen stippling on clean open paper.
                let eval_layer = |su: f32, sv: f32, lseed: u32, r_scale: f32| -> f32 {
                    let ix = su.floor() as i32;
                    let iy = sv.floor() as i32;
                    let fu = su - ix as f32;
                    let fv = sv - iy as f32;
                    let cx = 0.18 + hash_unit(ix, iy, lseed.wrapping_add(151)) * 0.64;
                    let cy = 0.18 + hash_unit(ix, iy, lseed.wrapping_add(173)) * 0.64;
                    let dx = fu - cx;
                    let dy = fv - cy;
                    let size_var =
                        1.0 - self.jitter * 0.55 * hash_unit(ix, iy, lseed.wrapping_add(197));
                    let r = (0.12 + self.density * 0.28) * size_var * r_scale;
                    let edge = (r * 0.30).max(0.03);
                    let outer = r * 0.75 + edge;
                    let dist_sq = dx * dx + dy * dy;
                    if dist_sq >= outer * outer {
                        0.0
                    } else {
                        let dist = dist_sq.sqrt();
                        (1.0 - ((dist - r * 0.75) / edge).clamp(0.0, 1.0)).clamp(0.0, 1.0)
                    }
                };
                let d1 = eval_layer(u * 1.15, v * 1.15, seed, 1.0);
                let d2 = eval_layer(
                    u * 1.55 + 3.7,
                    v * 1.55 - 2.1,
                    seed.wrapping_add(509),
                    0.78,
                );
                d1.max(d2)
            }
            BrushTextureKind::WatercolorBloom => {
                // Organic pigment granulation with rotated fBm warping (zero diamond
                // bilinear artifacts) + dark mineral-settling caustics + fine flecks.
                let wx = (fbm3_rotated(u * 0.75, v * 0.75, seed.wrapping_add(211)) - 0.5)
                    * 1.9
                    * self.jitter;
                let wy = (fbm3_rotated(u * 0.75 + 7.3, v * 0.75 - 3.1, seed.wrapping_add(223))
                    - 0.5)
                    * 1.9
                    * self.jitter;
                let uw = u + wx;
                let vw = v + wy;
                let wash = fbm3_rotated(uw * 1.05, vw * 1.05, seed.wrapping_add(239));
                let sediment = value_noise_2d(uw * 3.8, vw * 3.8, seed.wrapping_add(251));
                let combined = wash * (1.0 - self.sec * 0.42) + sediment * (self.sec * 0.42);
                // Caustic rim pooling along pigment-density contour.
                let rim = 1.0 - ((combined - self.density).abs() * 2.4).clamp(0.0, 1.0);
                let fleck = hash_unit(px, py, seed.wrapping_add(263));
                (combined * 0.52 + rim * 0.36 + fleck * 0.12).clamp(0.0, 1.0)
            }
            BrushTextureKind::WoodGrain => {
                // Authentic organic wood grain: asymmetric latewood rings + fine
                // longitudinal vessel fibers (not hypnotic zebra sine stripes).
                let warp = (fbm3_rotated(u * 0.25, v * 0.35, seed.wrapping_add(271)) - 0.5)
                    * 2.8
                    * self.jitter;
                let phase = (v * 1.05 + warp).rem_euclid(1.0);
                // Asymmetric sawtooth-like ring profile: gradual earlywood, crisp dark latewood.
                let ring_wave = if phase < 0.78 {
                    phase * (1.0 / 0.78)
                } else {
                    1.0 - (phase - 0.78) * (1.0 / 0.22)
                };
                let rings = self.pow_fast(ring_wave);
                let fiber = fbm3_rotated(u * 0.45, v * 5.2, seed.wrapping_add(283));
                let pores = hash_unit(px, py, seed.wrapping_add(293));
                (rings * 0.62 + fiber * 0.28 + pores * 0.10).clamp(0.0, 1.0)
            }
            BrushTextureKind::ChalkDry => {
                // Chunky dry pastel/chalk skips over bumpy tooth + powdery crumb dust.
                let skip = fbm3_rotated(u * 0.95, v * 2.3, seed.wrapping_add(307));
                let crumb = fbm3_rotated(u * 3.4, v * 3.4, seed.wrapping_add(317));
                let dust = hash_unit(px, py, seed.wrapping_add(331));
                let j = self.jitter;
                let chalk = skip * (0.50 - j * 0.12)
                    + crumb * (0.30 + j * 0.08)
                    + dust * (0.20 + j * 0.04);
                let shift = (self.density - 0.5) * 0.55;
                ((chalk + shift - 0.15) * (1.0 / 0.70)).clamp(0.0, 1.0)
            }
            BrushTextureKind::Splatter => {
                // 3×3 cell-neighborhood organic ink droplets (never clipped at cell seams!)
                // plus crisp satellite micro-mist on clean open paper.
                let su = u * 0.62;
                let sv = v * 0.62;
                let ix0 = su.floor() as i32;
                let iy0 = sv.floor() as i32;
                let mut blob = 0.0_f32;
                for dy_c in -1..=1 {
                    let iy = iy0 + dy_c;
                    for dx_c in -1..=1 {
                        let ix = ix0 + dx_c;
                        let present = hash_unit(ix, iy, seed.wrapping_add(353));
                        if present > self.density {
                            continue;
                        }
                        let cx = ix as f32 + 0.15 + hash_unit(ix, iy, seed.wrapping_add(367)) * 0.70;
                        let cy = iy as f32 + 0.15 + hash_unit(ix, iy, seed.wrapping_add(379)) * 0.70;
                        let dx = su - cx;
                        let dy = sv - cy;
                        let size_r = hash_unit(ix, iy, seed.wrapping_add(389));
                        // Power-distributed drop sizes: occasional bold splashes + small drops.
                        let r = (0.10 + 0.42 * self.density * (0.35 + 0.65 * size_r * size_r))
                            * (1.0 - 0.45 * self.jitter * (1.0 - size_r));
                        let edge = (r * 0.20).max(0.02);
                        let max_r = (r * 0.85 + edge) * (1.0 + 0.26 * self.jitter);
                        let dist_sq = dx * dx + dy * dy;
                        if dist_sq >= max_r * max_r {
                            continue;
                        }
                        let cov = if dist_sq <= 1e-12 {
                            1.0
                        } else {
                            let d = dist_sq.sqrt();
                            let inv_d = 1.0 / d;
                            let ux = dx * inv_d;
                            let uy = dy * inv_d;
                            let cos3 = ux * (ux * ux - 3.0 * uy * uy);
                            let sin3 = uy * (3.0 * ux * ux - uy * uy);
                            let lut = splatter_sin_cos_lut();
                            let (sin_p, cos_p) = lut[((present * 256.0) as usize) & 255];
                            let wob = (1.0 + 0.26 * self.jitter * (sin3 * cos_p + cos3 * sin_p))
                                .max(0.4);
                            let dist = d / wob;
                            (1.0 - ((dist - r * 0.85) / edge).clamp(0.0, 1.0)).clamp(0.0, 1.0)
                        };
                        if cov > blob {
                            blob = cov;
                        }
                    }
                }
                let mist_h = hash_unit(px, py, seed.wrapping_add(401));
                let mist_thresh = 1.0 - self.sec * self.density * 0.14;
                let mist = if mist_h > mist_thresh { 0.90 } else { 0.0 };
                blob.max(mist)
            }
            BrushTextureKind::LinenCross => {
                // Fine woven Belgian linen: smooth high-frequency interlocking threads
                // with gentle organic slub wobble (zero blocky checker seams!).
                let w_j = (value_noise_2d(u * 0.5, v * 0.5, seed.wrapping_add(419)) - 0.5)
                    * 0.28
                    * self.jitter;
                let slub = (value_noise_2d(u * 0.3, v * 1.4, seed.wrapping_add(433)) - 0.5)
                    * 0.22
                    * self.jitter;
                self.eval_woven_fabric((u + w_j) * 1.45, (v - w_j) * 1.45, slub)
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

    /// Fill one 64×64 canvas-locked tile with quantized raw contrast-adjusted
    /// texture height `[0..255]` (independent of `texture_strength` so tweaking
    /// Strength reuses the cached tiles and supports dry-media height transfer).
    fn fill_tile_64(&self, tx: i32, ty: i32, out: &mut [u8; TILE_PIXELS]) {
        if self.kind == BrushTextureKind::None {
            out.fill(255);
            return;
        }
        let x0 = tx << TILE_SHIFT;
        let y0 = ty << TILE_SHIFT;
        let cos_s = self.cos_s;
        let sin_s = self.sin_s;

        for ly in 0..TILE_SIZE {
            let py = y0 + ly as i32;
            let fy = py as f32;
            let fx0 = x0 as f32;
            let mut u = fx0 * cos_s + fy * sin_s;
            let mut v = -fx0 * sin_s + fy * cos_s;
            let row = &mut out[ly * TILE_SIZE..(ly + 1) * TILE_SIZE];
            for (lx, dst) in row.iter_mut().enumerate() {
                let px = x0 + lx as i32;
                let tex = self.apply_contrast(self.eval_raw_uv(px, py, u, v));
                *dst = (tex * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                u += cos_s;
                v -= sin_s;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TextureCacheKey {
    width: u32,
    height: u32,
    kind: BrushTextureKind,
    scale_bits: u32,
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
/// stored as 4 KB of quantized `u8` height/pattern values, turning overlapping
/// dab texture lookups into single-byte L1 reads across the entire stroke and
/// across consecutive strokes using the same texture settings.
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
                        } else if d2 <= inner_sq {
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
                    let falloff = if norm_dist <= inner {
                        1.0
                    } else {
                        1.0 - ((norm_dist - inner) * inv_edge).clamp(0.0, 1.0)
                    };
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
    last_hit: usize,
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
            self.last_hit = self.last_hit.saturating_sub(1);
        }
    }

    fn get_or_build(
        &mut self,
        tip_shape: BrushTipShape,
        radius: f32,
        aspect: f32,
        angle_rad: f32,
        inner: f32,
    ) -> Option<usize> {
        if matches!(tip_shape, BrushTipShape::Bristle | BrushTipShape::Spray)
            || radius > MAX_CACHED_TIP_RADIUS
        {
            return None;
        }
        // Quantize in 0.25 px steps up to r = 12 px, 0.5 px steps up to r = 40 px,
        // and 1.0 px steps above, ALWAYS encoding `radius_q` in uniform 0.25 px
        // units so no two radii can EVER collide in `TipMaskKey` while cutting
        // mask rebuilds by 3-4× on fast `dynamics_size` sweeps!
        let radius_q = if radius <= 12.0 {
            (radius * 4.0).round() as u32
        } else if radius <= 40.0 {
            ((radius * 2.0).round() as u32) * 2
        } else {
            (radius.round() as u32) * 4
        };
        let q_radius = (radius_q as f32 * 0.25).max(MIN_RADIUS);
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
        };
        if let Some(m) = self.masks.get(self.last_hit)
            && m.key == key
        {
            return Some(self.last_hit);
        }
        if let Some(idx) = self.masks.iter().position(|m| m.key == key) {
            self.last_hit = idx;
            return Some(idx);
        }
        let (sin_a, cos_a) = q_angle.sin_cos();
        let mask = PreparedTipMask::build(key, q_radius, aspect, sin_a, cos_a, inner);
        let bytes = mask.data.len() + mask.row_spans.len() * 4;
        self.total_bytes += bytes;
        let idx = self.masks.len();
        self.masks.push(mask);
        self.last_hit = idx;
        Some(idx)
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
        Selection::from_mask(w, h, mask)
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
                if d2 <= inner * inner {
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
    if norm_dist <= inner {
        1.0
    } else {
        1.0 - ((norm_dist - inner) * inv_edge).clamp(0.0, 1.0)
    }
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
            .get_or_build(tip_shape, radius, aspect, angle, inner)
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
    let wet_edges = !plain_round && v2.wet_edges && v2.wet_edges_amount > 0.001;
    let wet_amount = v2.wet_edges_amount.clamp(0.0, 1.0);
    let burnt_amount = if plain_round { 0.0 } else { v2.burnt_edges.clamp(0.0, 1.0) };
    let has_burnt_edges = burnt_amount > 0.001 && kind == BrushKind::Paint;
    let burnt_mode = v2.burnt_edges_mode;
    let has_edge_fx = wet_edges || has_burnt_edges;
    let inner = wet_edges_effective_inner(settings.hardness, wet_edges, wet_amount, has_burnt_edges);
    let inv_edge = 1.0 / (1.0 - inner).max(0.001);
    let has_texture = !plain_round && v2.texture != BrushTextureKind::None && v2.texture_strength > 0.0;
    let max_seg_dist = segments
        .iter()
        .map(|(a, b)| ((b.x - a.x) as f32).hypot((b.y - a.y) as f32))
        .fold(0.0_f32, f32::max);
    let r_avg_est = ((r_from + r_to) * 0.5).max(MIN_RADIUS);
    // For large brushes with tiny spacing (e.g. R=50, spacing=0.01), stepping at
    // 0.5 px creates 100× overlap and millions of redundant pixel writes per frame,
    // triggering a frame-time death spiral on long continuous strokes.
    // A 4% radius floor keeps >=25× overlap (visually indistinguishable because
    // `n_eff` compensates flow), and a per-batch pixel budget caps worst-case
    // frame work while staying <= 0.22 * R so lines never bead.
    let radius_floor_step = if r_avg_est >= 8.0 {
        (r_avg_est * 0.04).max(0.5)
    } else {
        0.5
    };
    let dab_area = (2.0 * r_avg_est + 1.0).powi(2);
    let max_dabs_for_budget = (900_000.0 / dab_area).clamp(16.0, 256.0);
    let budget_step = (max_seg_dist / max_dabs_for_budget).min(r_avg_est * 0.22);
    let base_min_step = if plain_round && accumulator.is_none() {
        1.0_f32
    } else {
        0.5_f32
    };
    let min_step = base_min_step.max(radius_floor_step).max(budget_step);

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
    let user_flow = settings.flow.clamp(0.01, 1.0);
    let max_opacity = settings.opacity.clamp(0.0, 1.0);
    let any_moving = segments.iter().any(|(a, b)| a != b);
    let is_airbrush_tick = !any_moving && skip_first;
    let r_avg = ((r_from + r_to) * 0.5).max(MIN_RADIUS);
    let step_eff = (r_avg * settings.spacing).max(min_step);
    // Integrated linear-falloff chord overlap across a round dab: R * (1 + hardness) / step.
    let n_eff = if any_moving {
        ((r_avg * (1.0 + inner)) / step_eff).max(1.0)
    } else {
        1.0
    };
    let is_start_click = !any_moving && !is_airbrush_tick;
    let pass_flow = if user_flow >= 0.999 && inner >= 0.999 {
        1.0
    } else {
        (user_flow.powf(1.25) * 0.99).clamp(0.005, 0.99)
    };
    // Airbrush mode builds continuously without an Opacity ceiling (up to 100%),
    // with Opacity and Flow jointly controlling the spray rate per pass.
    // Using sub-linear exponents prevents low-opacity + low-flow presets
    // (like the built-in Airbrush: opacity=0.25, flow=0.25, dynamics_opacity=on)
    // from collapsing into an invisible ~2% whisper while still keeping
    // single passes soft and buildable.
    let airbrush_pass_rate =
        (max_opacity.powf(0.60) * user_flow.powf(0.80) * 0.99).clamp(0.015, 0.99);
    let eff_pass_flow = if settings.airbrush {
        airbrush_pass_rate
    } else {
        pass_flow
    };
    let eff_ceiling = if settings.airbrush { 1.0 } else { max_opacity };
    // On mouse-down (`is_start_click`), non-airbrush strokes immediately show
    // a crisp `pass_flow` click dot in `applied_cov`, while seeding `acc.accum`
    // with only `0.28 * (1 - inner)` of a pass so dragging merges into the
    // body with ZERO dark start dot, ZERO overshoot ring, and ZERO 1px blink.
    let start_display_flow = if user_flow >= 0.999 && !has_edge_fx && !settings.airbrush {
        1.0
    } else if settings.airbrush {
        (1.0 - (1.0 - airbrush_pass_rate).powf(0.45)).clamp(0.015, 1.0)
    } else {
        pass_flow
    };
    let start_accum_flow = if settings.airbrush || has_edge_fx {
        start_display_flow
    } else {
        let seed_frac = 0.28 * (1.0 - inner);
        if seed_frac <= 1e-4 {
            0.0
        } else if pass_flow >= 1.0 {
            1.0
        } else {
            (1.0 - (1.0 - pass_flow).powf(seed_frac)).clamp(0.0, 1.0)
        }
    };
    let accum_dab_flow = if is_start_click {
        start_accum_flow
    } else if is_airbrush_tick {
        (airbrush_pass_rate * 0.35).clamp(0.01, 0.50)
    } else if eff_pass_flow >= 1.0 || n_eff <= 1.05 {
        eff_pass_flow
    } else {
        (1.0 - (1.0 - eff_pass_flow).powf(1.0 / n_eff)).clamp(0.0005, 1.0)
    };
    let display_dab_flow = if is_start_click {
        start_display_flow
    } else {
        0.0
    };
    let direct_pass_cov = if settings.airbrush {
        airbrush_pass_rate
    } else {
        (max_opacity * pass_flow).clamp(0.0, 1.0)
    };
    let start_direct_cov = if user_flow >= 0.999 && !settings.airbrush {
        max_opacity
    } else if settings.airbrush {
        (1.0 - (1.0 - direct_pass_cov).powf(0.45)).clamp(0.015, 1.0)
    } else {
        direct_pass_cov
    };
    let direct_opacity = if is_start_click {
        start_direct_cov
    } else if is_airbrush_tick {
        (airbrush_pass_rate * 0.35).clamp(0.01, 0.50)
    } else if direct_pass_cov >= 1.0 || n_eff <= 1.05 {
        direct_pass_cov
    } else {
        (1.0 - (1.0 - direct_pass_cov).powf(1.0 / n_eff)).clamp(0.0005, 1.0)
    };

    let flow_rcp = ((accum_dab_flow as f64) * 65_535.0 * (4_294_967_296.0 / 65_025.0)).round() as u64;
    let disp_rcp = ((display_dab_flow as f64) * 65_535.0 * (4_294_967_296.0 / 65_025.0)).round() as u64;
    let direct_rcp = ((direct_opacity as f64) * 65_535.0 * (4_294_967_296.0 / 65_025.0)).round() as u64;
    let has_disp = disp_rcp > 0;
    let tex_strength = if has_texture {
        v2.texture_strength.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let tex_oms = 1.0 - tex_strength;
    let use_height_map = has_texture && texture_uses_height_map(v2.texture);
    let wet_ref_load = eff_pass_flow.clamp(0.05, 0.99);
    let max_op_u16 = (eff_ceiling * 65_535.0 + 0.5).clamp(0.0, 65_535.0) as u16;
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

        let eval_tex_cov_u16 = |load: f32, tex_u8: u8, px: i32, py: i32| -> u16 {
            let eff_load = if wet_edges {
                eval_wet_edges_soften(load, wet_ref_load, wet_amount, px, py)
            } else {
                load
            };
            let deposit = if tex_tile.is_none() {
                eff_load
            } else if use_height_map {
                eval_height_map_transfer(eff_load, f32::from(tex_u8) * INV_255, tex_strength)
            } else {
                eff_load * (tex_oms + tex_strength * (f32::from(tex_u8) * INV_255))
            };
            (deposit * eff_ceiling * 65_535.0 + 0.5).clamp(0.0, 65_535.0) as u16
        };

        if let Some(acc) = accum_tile.as_deref_mut() {
            // Accumulator mode: accumulate ALL overlapping dabs in L1 cache first
            // using integer fixed-point math, then evaluate texture/wet_edges and
            // blend against `acc.before` ONCE per modified pixel!
            let mut changed_mask = [0u64; TILE_SIZE];
            let mut touched_mask = [0u64; TILE_SIZE];
            let mut disp_tile = has_disp.then(|| Box::new([0u16; TILE_PIXELS]));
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
                        let mut touched_word = touched_mask[ly];

                        for (i, px) in (x_start..x_end).enumerate() {
                            let tip_u8 = mask_slice[i];
                            if tip_u8 == 0 {
                                continue;
                            }
                            let lx = (px as usize) & TILE_MASK;
                            let tidx = tile_row + lx;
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
                            let bit = 1u64 << lx;
                            let prev_acc = acc.accum[tidx];
                            if prev_acc == u16::MAX && !has_disp {
                                touched_word |= bit;
                                continue;
                            }
                            let ts = u64::from(tip_u8) * u64::from(sel_u8);
                            let dab_q16 = ((ts * flow_rcp + (1 << 31)) >> 32).min(65_535) as u32;
                            let disp_q16 = if has_disp {
                                ((ts * disp_rcp + (1 << 31)) >> 32).min(65_535) as u16
                            } else {
                                0
                            };
                            if dab_q16 == 0 && disp_q16 == 0 {
                                continue;
                            }
                            touched_word |= bit;
                            let mut pixel_dirty = false;
                            if dab_q16 > 0 && prev_acc < u16::MAX {
                                let na = accum_u16(prev_acc, dab_q16);
                                if na != prev_acc {
                                    acc.accum[tidx] = na;
                                    pixel_dirty = true;
                                }
                            }
                            if let Some(dt) = disp_tile.as_deref_mut()
                                && disp_q16 > dt[tidx]
                            {
                                dt[tidx] = disp_q16;
                                pixel_dirty = true;
                            }
                            if pixel_dirty {
                                changed_word |= bit;
                                any_changed = true;
                            }
                        }
                        changed_mask[ly] = changed_word;
                        touched_mask[ly] = touched_word;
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
                        let mut touched_word = touched_mask[ly];

                        for px in x_start..x_end {
                            let lx = (px as usize) & TILE_MASK;
                            let tidx = tile_row + lx;
                            let bit = 1u64 << lx;
                            let prev_acc = acc.accum[tidx];
                            if prev_acc == u16::MAX && !has_disp {
                                touched_word |= bit;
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
                                px,
                                py,
                            );
                            if falloff <= 0.0 {
                                continue;
                            }
                            let sel_scale = if sel_u8 == 255 {
                                1.0
                            } else {
                                f32::from(sel_u8) * INV_255
                            };
                            let dab_cov = (falloff * accum_dab_flow).min(1.0) * sel_scale;
                            let disp_cov = (falloff * display_dab_flow).min(1.0) * sel_scale;
                            let dab_q16 = (dab_cov * 65_535.0 + 0.5).clamp(0.0, 65_535.0) as u32;
                            let disp_q16 = (disp_cov * 65_535.0 + 0.5).clamp(0.0, 65_535.0) as u16;
                            if dab_q16 == 0 && disp_q16 == 0 {
                                continue;
                            }
                            touched_word |= bit;
                            let mut pixel_dirty = false;
                            if dab_q16 > 0 && prev_acc < u16::MAX {
                                let na = accum_u16(prev_acc, dab_q16);
                                if na != prev_acc {
                                    acc.accum[tidx] = na;
                                    pixel_dirty = true;
                                }
                            }
                            if let Some(dt) = disp_tile.as_deref_mut()
                                && disp_q16 > dt[tidx]
                            {
                                dt[tidx] = disp_q16;
                                pixel_dirty = true;
                            }
                            if pixel_dirty {
                                changed_word |= bit;
                                any_changed = true;
                            }
                        }
                        changed_mask[ly] = changed_word;
                        touched_mask[ly] = touched_word;
                    }
                }
            }

            // Update footprint bits for saturated/touched pixels when needed.
            if let Some(ft) = fp_tile.as_deref_mut() {
                let max_ly = (tile_y1 - tile_y0) as usize;
                for ly in 0..max_ly {
                    let mut word = touched_mask[ly] & !ft[ly];
                    if word == 0 {
                        continue;
                    }
                    let py = tile_y0 + ly as i32;
                    let tile_row = ly * TILE_SIZE;
                    let mut fp_word = ft[ly];
                    while word != 0 {
                        let lx = word.trailing_zeros() as usize;
                        word &= word - 1;
                        let px = tile_x0 + lx as i32;
                        let tidx = tile_row + lx;
                        let tex_u8 = match tex_tile {
                            Some(tt) => tt[tidx],
                            None => 255,
                        };
                        let eff_max = if tex_tile.is_none() && !wet_edges {
                            max_op_u16
                        } else {
                            eval_tex_cov_u16(1.0, tex_u8, px, py)
                        };
                        if eff_max > 0 {
                            let disp_q16 = disp_tile.as_deref().map_or(0, |dt| dt[tidx]);
                            let load = f32::from(acc.accum[tidx].max(disp_q16)) * INV_65535;
                            let cand = eval_tex_cov_u16(load, tex_u8, px, py);
                            if cand > 0 {
                                fp_word |= 1u64 << lx;
                            }
                        }
                    }
                    ft[ly] = fp_word;
                }
            }

            // Single final texture + edge-fx + composite pass for pixels modified in this tile.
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
                    while word != 0 {
                        let lx = word.trailing_zeros() as usize;
                        word &= word - 1;
                        let px = tile_x0 + lx as i32;
                        let tidx = tile_row + lx;
                        let tex_u8 = match tex_tile {
                            Some(tt) => tt[tidx],
                            None => 255,
                        };
                        let eff_max_op_u16 = if tex_tile.is_none() && !wet_edges {
                            max_op_u16
                        } else {
                            eval_tex_cov_u16(1.0, tex_u8, px, py)
                        };
                        if eff_max_op_u16 == 0 {
                            continue;
                        }
                        let disp_q16 = disp_tile.as_deref().map_or(0, |dt| dt[tidx]);
                        let load = f32::from(acc.accum[tidx].max(disp_q16)) * INV_65535;
                        let cand_cov = eval_tex_cov_u16(load, tex_u8, px, py);
                        let should_update = if has_burnt_edges {
                            true
                        } else {
                            cand_cov > acc.applied_cov[tidx]
                        };
                        if !should_update {
                            continue;
                        }
                        acc.applied_cov[tidx] = cand_cov;
                        min_y = min_y.min(py);
                        max_y = max_y.max(py);
                        min_x = min_x.min(px);
                        max_x = max_x.max(px);
                        let cov = f32::from(cand_cov) * INV_65535;
                        let out = match kind {
                            BrushKind::Paint => {
                                if has_burnt_edges {
                                    let raw_load = f32::from(acc.accum[tidx]) * INV_65535;
                                    let burn = eval_burnt_edges_factor(
                                        raw_load,
                                        wet_ref_load,
                                        burnt_amount,
                                        px,
                                        py,
                                    );
                                    if burn > 0.002 {
                                        let edge_col =
                                            apply_burnt_edge_color(color, burnt_mode, burn);
                                        let edge_cov = (cov * (1.0 + 0.35 * burn)).min(eff_ceiling);
                                        NormalBlendSrc::new(edge_col)
                                            .blend_over(acc.before[tidx], edge_cov)
                                    } else {
                                        src_blend.blend_over(acc.before[tidx], cov)
                                    }
                                } else {
                                    src_blend.blend_over(acc.before[tidx], cov)
                                }
                            }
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
            // Direct mode (airbrush / standalone line API):
            // Accumulate all overlapping dabs in this tile into a lossless 8 KB
            // stack-local `u16` coverage tile first (exact integer fixed-point
            // Porter-Duff SrcOver identity), then blend against `dst_ptr` ONCE!
            let mut local_cov = [0u16; TILE_PIXELS];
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
                        let row_off = py as usize * surf_w;
                        let sel_row = sel_mask.map(|m| &m[row_off..]);
                        let mask_row_off = mask_y * mask.side;
                        let mask_x_off = (x_start - mask_origin_x) as usize;
                        let mask_slice = &mask.data[mask_row_off + mask_x_off..];
                        let mut changed_word = changed_mask[ly];

                        for (i, px) in (x_start..x_end).enumerate() {
                            let lx = (px as usize) & TILE_MASK;
                            let tidx = tile_row + lx;
                            let prev = local_cov[tidx];
                            if prev == u16::MAX {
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
                            let ts = u64::from(tip_u8) * u64::from(sel_u8);
                            let dab_q16 = ((ts * direct_rcp + (1 << 31)) >> 32).min(65_535) as u32;
                            if dab_q16 == 0 {
                                continue;
                            }
                            local_cov[tidx] = accum_u16(prev, dab_q16);
                            changed_word |= 1u64 << lx;
                            any_changed = true;
                        }
                        changed_mask[ly] = changed_word;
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
                        let mut changed_word = changed_mask[ly];

                        for px in x_start..x_end {
                            let lx = (px as usize) & TILE_MASK;
                            let tidx = tile_row + lx;
                            if local_cov[tidx] == u16::MAX {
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
                                px,
                                py,
                            );
                            if falloff <= 0.0 {
                                continue;
                            }
                            let mut cov = (falloff * direct_opacity).min(1.0);
                            if sel_u8 != 255 {
                                cov *= f32::from(sel_u8) * INV_255;
                            }
                            if cov <= 0.0 {
                                continue;
                            }
                            let prev = local_cov[tidx];
                            let inv_prev = 65_535.0_f32 - f32::from(prev);
                            let mut next =
                                (65_535.0_f32 - inv_prev * (1.0 - cov)).clamp(0.0, 65_535.0) as u16;
                            if next == prev && prev < u16::MAX {
                                next = prev + 1;
                            }
                            local_cov[tidx] = next;
                            changed_word |= 1u64 << lx;
                            any_changed = true;
                        }
                        changed_mask[ly] = changed_word;
                    }
                }
            }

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
                    let mut fp_word = fp_tile.as_deref().map_or(0u64, |ft| ft[ly]);
                    let mut row_touched = false;
                    while word != 0 {
                        let lx = word.trailing_zeros() as usize;
                        word &= word - 1;
                        let px = tile_x0 + lx as i32;
                        let tidx = tile_row + lx;
                        let raw_cov = f32::from(local_cov[tidx]) * INV_65535;
                        let mut cov = if wet_edges {
                            eval_wet_edges_soften(raw_cov, direct_pass_cov, wet_amount, px, py)
                                .min(eff_ceiling)
                        } else {
                            raw_cov
                        };
                        if let Some(tt) = tex_tile {
                            let h = f32::from(tt[tidx]) * INV_255;
                            cov = if use_height_map {
                                eval_height_map_transfer(cov, h, tex_strength)
                            } else {
                                cov * (tex_oms + tex_strength * h)
                            };
                        }
                        if cov <= 0.0 {
                            continue;
                        }
                        let px_ptr = unsafe { dst_ptr.ptr().add(row_off + px as usize) };
                        let cur = unsafe { *px_ptr };
                        if kind == BrushKind::Erase && cur.a == 0 {
                            continue;
                        }
                        if fp_tile.is_some() {
                            fp_word |= 1u64 << lx;
                        }
                        let out = match kind {
                            BrushKind::Paint => {
                                if has_burnt_edges {
                                    let burn = eval_burnt_edges_factor(
                                        raw_cov,
                                        direct_pass_cov,
                                        burnt_amount,
                                        px,
                                        py,
                                    );
                                    if burn > 0.002 {
                                        let edge_col =
                                            apply_burnt_edge_color(color, burnt_mode, burn);
                                        let edge_cov = (cov * (1.0 + 0.35 * burn)).min(eff_ceiling);
                                        NormalBlendSrc::new(edge_col).blend_over(cur, edge_cov)
                                    } else {
                                        src_blend.blend_over(cur, cov)
                                    }
                                } else {
                                    src_blend.blend_over(cur, cov)
                                }
                            }
                            BrushKind::Erase => {
                                let a = (f32::from(cur.a) * (1.0 - cov) + 0.5).clamp(0.0, 255.0)
                                    as u8;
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
