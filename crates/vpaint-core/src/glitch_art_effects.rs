//! Glitch Art, Distort, and Dither effect suite.
//!
//! Covers 17 CPU-parallelized effects across three categories:
//! - Glitch: [`databend`], [`jpeg_crush`], [`datamosh`], [`slit_scan`],
//!   [`crt_phosphor`], [`interlace_tear`], [`ntsc_phase`]
//! - Distort: [`domain_warp`], [`shatter_glass`], [`pixel_melt`], [`droste`],
//!   [`rolling_shutter`]
//! - Dither: [`riemersma_dither`], [`clustered_dot`], [`line_mod_dither`],
//!   [`glitch_dither`], [`error_diffuse_dither`]

use std::f32::consts::{PI, TAU};

use crate::parallel::{par_for_index, par_rows_mut};
use crate::{Rgba8, Surface};

// ============================================================================
// Constants & sanitizers
// ============================================================================

// 1. Databend
pub const DATABEND_DEFAULT_MODE: u32 = 0;
pub const DATABEND_MAX_MODE: u32 = 4;
pub const DATABEND_DEFAULT_AMOUNT: f32 = 0.45;
pub const DATABEND_MIN_CHUNK: u32 = 4;
pub const DATABEND_MAX_CHUNK: u32 = 256;
pub const DATABEND_DEFAULT_CHUNK: u32 = 32;
pub const DATABEND_DEFAULT_CORRUPT_RATE: f32 = 0.35;
pub const DATABEND_DEFAULT_SEED: u32 = 1;

// 2. JPEG Crush
pub const JPEG_CRUSH_MIN_QUALITY: u32 = 1;
pub const JPEG_CRUSH_MAX_QUALITY: u32 = 100;
pub const JPEG_CRUSH_DEFAULT_QUALITY: u32 = 12;
pub const JPEG_CRUSH_MAX_CHROMA_SUB: u32 = 3;
pub const JPEG_CRUSH_DEFAULT_CHROMA_SUB: u32 = 2;
pub const JPEG_CRUSH_DEFAULT_TABLE_CORRUPT: f32 = 0.30;
pub const JPEG_CRUSH_MIN_PASSES: u32 = 1;
pub const JPEG_CRUSH_MAX_PASSES: u32 = 6;
pub const JPEG_CRUSH_DEFAULT_PASSES: u32 = 2;
pub const JPEG_CRUSH_DEFAULT_SEED: u32 = 1;

// 3. Datamosh
pub const DATAMOSH_MIN_BLOCK: u32 = 4;
pub const DATAMOSH_MAX_BLOCK: u32 = 48;
pub const DATAMOSH_DEFAULT_BLOCK: u32 = 16;
pub const DATAMOSH_DEFAULT_STRENGTH: f32 = 0.65;
pub const DATAMOSH_MAX_MODE: u32 = 3;
pub const DATAMOSH_DEFAULT_MODE: u32 = 0;
pub const DATAMOSH_DEFAULT_ANGLE: f32 = 25.0;
pub const DATAMOSH_MIN_ITERATIONS: u32 = 1;
pub const DATAMOSH_MAX_ITERATIONS: u32 = 12;
pub const DATAMOSH_DEFAULT_ITERATIONS: u32 = 5;
pub const DATAMOSH_DEFAULT_SEED: u32 = 1;

// 4. Slit-Scan Stretch
pub const SLIT_SCAN_MAX_AXIS: u32 = 2;
pub const SLIT_SCAN_DEFAULT_AXIS: u32 = 0;
pub const SLIT_SCAN_DEFAULT_POSITION: f32 = 0.50;
pub const SLIT_SCAN_MAX_SIDE: u32 = 2;
pub const SLIT_SCAN_DEFAULT_SIDE: u32 = 0;
pub const SLIT_SCAN_DEFAULT_WOBBLE: f32 = 0.15;
pub const SLIT_SCAN_MIN_FREQ: f32 = 0.5;
pub const SLIT_SCAN_MAX_FREQ: f32 = 20.0;
pub const SLIT_SCAN_DEFAULT_FREQ: f32 = 4.0;
pub const SLIT_SCAN_DEFAULT_AMOUNT: f32 = 1.0;

// 5. CRT Phosphor
pub const CRT_MAX_MASK_TYPE: u32 = 2;
pub const CRT_DEFAULT_MASK_TYPE: u32 = 0;
pub const CRT_DEFAULT_CURVATURE: f32 = 0.28;
pub const CRT_DEFAULT_SCANLINE: f32 = 0.45;
pub const CRT_MIN_PHOSPHOR_SCALE: u32 = 1;
pub const CRT_MAX_PHOSPHOR_SCALE: u32 = 8;
pub const CRT_DEFAULT_PHOSPHOR_SCALE: u32 = 2;
pub const CRT_DEFAULT_BLOOM: f32 = 0.35;
pub const CRT_DEFAULT_V_HOLD: f32 = 0.0;
pub const CRT_DEFAULT_AMOUNT: f32 = 1.0;

// 6. Interlace Tear
pub const INTERLACE_MAX_SHIFT: i32 = 120;
pub const INTERLACE_DEFAULT_SHIFT: i32 = 10;
pub const INTERLACE_MIN_FIELD_H: u32 = 1;
pub const INTERLACE_MAX_FIELD_H: u32 = 8;
pub const INTERLACE_DEFAULT_FIELD_H: u32 = 1;
pub const INTERLACE_DEFAULT_CHROMA_OFFSET: f32 = 0.35;
pub const INTERLACE_DEFAULT_JITTER: f32 = 0.25;
pub const INTERLACE_DEFAULT_VERTICAL: bool = false;
pub const INTERLACE_DEFAULT_SEED: u32 = 1;

// 7. NTSC Phase Glitch
pub const NTSC_DEFAULT_PHASE_SHIFT: f32 = 48.0;
pub const NTSC_DEFAULT_CROSSTALK: f32 = 0.55;
pub const NTSC_MAX_CHROMA_BLUR: u32 = 16;
pub const NTSC_DEFAULT_CHROMA_BLUR: u32 = 4;
pub const NTSC_DEFAULT_LINE_JITTER: f32 = 0.35;
pub const NTSC_DEFAULT_AMOUNT: f32 = 0.85;
pub const NTSC_DEFAULT_SEED: u32 = 1;

// 8. Liquid Domain Warp
pub const DOMAIN_WARP_MAX_STRENGTH: f32 = 150.0;
pub const DOMAIN_WARP_DEFAULT_STRENGTH: f32 = 32.0;
pub const DOMAIN_WARP_MIN_SCALE: f32 = 0.5;
pub const DOMAIN_WARP_MAX_SCALE: f32 = 20.0;
pub const DOMAIN_WARP_DEFAULT_SCALE: f32 = 4.0;
pub const DOMAIN_WARP_MIN_OCTAVES: u32 = 1;
pub const DOMAIN_WARP_MAX_OCTAVES: u32 = 5;
pub const DOMAIN_WARP_DEFAULT_OCTAVES: u32 = 3;
pub const DOMAIN_WARP_MIN_DEPTH: u32 = 1;
pub const DOMAIN_WARP_MAX_DEPTH: u32 = 3;
pub const DOMAIN_WARP_DEFAULT_DEPTH: u32 = 2;
pub const DOMAIN_WARP_DEFAULT_CURL: bool = true;
pub const DOMAIN_WARP_DEFAULT_SEED: u32 = 1;

// 9. Shatter Glass
pub const SHATTER_MIN_CELL: u32 = 8;
pub const SHATTER_MAX_CELL: u32 = 160;
pub const SHATTER_DEFAULT_CELL: u32 = 42;
pub const SHATTER_DEFAULT_SCATTER: f32 = 0.45;
pub const SHATTER_DEFAULT_ROTATION: f32 = 0.25;
pub const SHATTER_DEFAULT_REFRACTION: f32 = 0.40;
pub const SHATTER_DEFAULT_EDGE_HIGHLIGHT: f32 = 0.35;
pub const SHATTER_DEFAULT_SEED: u32 = 1;

// 10. Pixel Melt
pub const PIXEL_MELT_DEFAULT_AMOUNT: f32 = 0.55;
pub const PIXEL_MELT_DEFAULT_THRESHOLD: f32 = 0.35;
pub const PIXEL_MELT_MIN_COL_WIDTH: u32 = 1;
pub const PIXEL_MELT_MAX_COL_WIDTH: u32 = 24;
pub const PIXEL_MELT_DEFAULT_COL_WIDTH: u32 = 3;
pub const PIXEL_MELT_DEFAULT_ANGLE: f32 = 90.0;
pub const PIXEL_MELT_DEFAULT_MELT_DARK: bool = false;
pub const PIXEL_MELT_DEFAULT_SEED: u32 = 1;

// 11. Droste Spiral
pub const DROSTE_MIN_INNER: f32 = 0.05;
pub const DROSTE_MAX_INNER: f32 = 0.80;
pub const DROSTE_DEFAULT_INNER: f32 = 0.25;
pub const DROSTE_MIN_OUTER: f32 = 0.20;
pub const DROSTE_MAX_OUTER: f32 = 1.0;
pub const DROSTE_DEFAULT_OUTER: f32 = 0.90;
pub const DROSTE_MIN_STRANDS: i32 = -4;
pub const DROSTE_MAX_STRANDS: i32 = 4;
pub const DROSTE_DEFAULT_STRANDS: i32 = 1;
pub const DROSTE_MIN_ZOOM: f32 = -2.0;
pub const DROSTE_MAX_ZOOM: f32 = 2.0;
pub const DROSTE_DEFAULT_ZOOM: f32 = 0.0;
pub const DROSTE_MIN_TWIST: f32 = -2.0;
pub const DROSTE_MAX_TWIST: f32 = 2.0;
pub const DROSTE_DEFAULT_TWIST: f32 = 1.0;
pub const DROSTE_DEFAULT_AMOUNT: f32 = 1.0;

// 12. Rolling Shutter
pub const ROLLING_SHUTTER_DEFAULT_SKEW: f32 = 0.25;
pub const ROLLING_SHUTTER_DEFAULT_WOBBLE: f32 = 0.35;
pub const ROLLING_SHUTTER_MIN_FREQ: f32 = 0.5;
pub const ROLLING_SHUTTER_MAX_FREQ: f32 = 24.0;
pub const ROLLING_SHUTTER_DEFAULT_FREQ: f32 = 3.5;
pub const ROLLING_SHUTTER_DEFAULT_PHASE: f32 = 0.0;
pub const ROLLING_SHUTTER_DEFAULT_VERTICAL: bool = false;
pub const ROLLING_SHUTTER_DEFAULT_WRAP: bool = false;

// 13. Riemersma Dither
pub const RIEMERSMA_MIN_LEVELS: u32 = 2;
pub const RIEMERSMA_MAX_LEVELS: u32 = 16;
pub const RIEMERSMA_DEFAULT_LEVELS: u32 = 2;
pub const RIEMERSMA_MIN_QUEUE: u32 = 4;
pub const RIEMERSMA_MAX_QUEUE: u32 = 32;
pub const RIEMERSMA_DEFAULT_QUEUE: u32 = 16;
pub const RIEMERSMA_MIN_DECAY: f32 = 0.05;
pub const RIEMERSMA_MAX_DECAY: f32 = 0.50;
pub const RIEMERSMA_DEFAULT_DECAY: f32 = 0.125;
pub const RIEMERSMA_DEFAULT_COLOR: bool = false;
pub const RIEMERSMA_DEFAULT_AMOUNT: f32 = 1.0;

// 14. Clustered-Dot Screen
pub const CLUSTERED_MAX_MODE: u32 = 3;
pub const CLUSTERED_DEFAULT_MODE: u32 = 2;
pub const CLUSTERED_MIN_SCALE: u32 = 1;
pub const CLUSTERED_MAX_SCALE: u32 = 12;
pub const CLUSTERED_DEFAULT_SCALE: u32 = 2;
pub const CLUSTERED_DEFAULT_ANGLE: f32 = 15.0;
pub const CLUSTERED_DEFAULT_MISREGISTER: f32 = 0.20;
pub const CLUSTERED_DEFAULT_AMOUNT: f32 = 1.0;

// 15. Line Modulation Dither
pub const LINE_MOD_MAX_STYLE: u32 = 3;
pub const LINE_MOD_DEFAULT_STYLE: u32 = 1;
pub const LINE_MOD_MIN_SPACING: u32 = 2;
pub const LINE_MOD_MAX_SPACING: u32 = 24;
pub const LINE_MOD_DEFAULT_SPACING: u32 = 6;
pub const LINE_MOD_DEFAULT_ANGLE: f32 = 0.0;
pub const LINE_MOD_MIN_CONTRAST: f32 = 0.5;
pub const LINE_MOD_MAX_CONTRAST: f32 = 2.5;
pub const LINE_MOD_DEFAULT_CONTRAST: f32 = 1.25;
pub const LINE_MOD_DEFAULT_COLOR: bool = false;
pub const LINE_MOD_DEFAULT_AMOUNT: f32 = 1.0;

// 16. Glitch Dither
pub const GLITCH_DITHER_MIN_LEVELS: u32 = 2;
pub const GLITCH_DITHER_MAX_LEVELS: u32 = 8;
pub const GLITCH_DITHER_DEFAULT_LEVELS: u32 = 3;
pub const GLITCH_DITHER_DEFAULT_BLOCK_JITTER: f32 = 0.55;
pub const GLITCH_DITHER_MAX_CHANNEL_OFFSET: i32 = 24;
pub const GLITCH_DITHER_DEFAULT_CHANNEL_OFFSET: i32 = 4;
pub const GLITCH_DITHER_MAX_BITPLANE_DROP: u32 = 3;
pub const GLITCH_DITHER_DEFAULT_BITPLANE_DROP: u32 = 1;
pub const GLITCH_DITHER_DEFAULT_AMOUNT: f32 = 1.0;
pub const GLITCH_DITHER_DEFAULT_SEED: u32 = 1;

// 17. Error Diffusion (JJN/Stucki/Sierra Lite/Burkes)
pub const ERROR_DIFFUSE_MAX_KERNEL: u32 = 3;
pub const ERROR_DIFFUSE_DEFAULT_KERNEL: u32 = 0;
pub const ERROR_DIFFUSE_MIN_LEVELS: u32 = 2;
pub const ERROR_DIFFUSE_MAX_LEVELS: u32 = 16;
pub const ERROR_DIFFUSE_DEFAULT_LEVELS: u32 = 2;
pub const ERROR_DIFFUSE_DEFAULT_SERPENTINE: bool = true;
pub const ERROR_DIFFUSE_DEFAULT_COLOR: bool = false;
pub const ERROR_DIFFUSE_DEFAULT_AMOUNT: f32 = 1.0;

#[inline]
pub fn sanitize_unit(v: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        default
    }
}

#[inline]
pub fn sanitize_range(v: f32, min: f32, max: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        default
    }
}

pub fn sanitize_databend(
    mode: u32,
    amount: f32,
    chunk_size: u32,
    corrupt_rate: f32,
) -> (u32, f32, u32, f32) {
    (
        mode.min(DATABEND_MAX_MODE),
        sanitize_unit(amount, DATABEND_DEFAULT_AMOUNT),
        chunk_size.clamp(DATABEND_MIN_CHUNK, DATABEND_MAX_CHUNK),
        sanitize_unit(corrupt_rate, DATABEND_DEFAULT_CORRUPT_RATE),
    )
}

pub fn sanitize_jpeg_crush(
    quality: u32,
    chroma_sub: u32,
    table_corrupt: f32,
    passes: u32,
) -> (u32, u32, f32, u32) {
    (
        quality.clamp(JPEG_CRUSH_MIN_QUALITY, JPEG_CRUSH_MAX_QUALITY),
        chroma_sub.min(JPEG_CRUSH_MAX_CHROMA_SUB),
        sanitize_unit(table_corrupt, JPEG_CRUSH_DEFAULT_TABLE_CORRUPT),
        passes.clamp(JPEG_CRUSH_MIN_PASSES, JPEG_CRUSH_MAX_PASSES),
    )
}

pub fn sanitize_datamosh(
    block_size: u32,
    strength: f32,
    mode: u32,
    angle_deg: f32,
    iterations: u32,
) -> (u32, f32, u32, f32, u32) {
    (
        block_size.clamp(DATAMOSH_MIN_BLOCK, DATAMOSH_MAX_BLOCK),
        sanitize_unit(strength, DATAMOSH_DEFAULT_STRENGTH),
        mode.min(DATAMOSH_MAX_MODE),
        sanitize_range(angle_deg, -180.0, 180.0, DATAMOSH_DEFAULT_ANGLE),
        iterations.clamp(DATAMOSH_MIN_ITERATIONS, DATAMOSH_MAX_ITERATIONS),
    )
}

pub fn sanitize_slit_scan(
    axis: u32,
    position: f32,
    stretch_side: u32,
    wobble: f32,
    frequency: f32,
    amount: f32,
) -> (u32, f32, u32, f32, f32, f32) {
    (
        axis.min(SLIT_SCAN_MAX_AXIS),
        sanitize_unit(position, SLIT_SCAN_DEFAULT_POSITION),
        stretch_side.min(SLIT_SCAN_MAX_SIDE),
        sanitize_unit(wobble, SLIT_SCAN_DEFAULT_WOBBLE),
        sanitize_range(
            frequency,
            SLIT_SCAN_MIN_FREQ,
            SLIT_SCAN_MAX_FREQ,
            SLIT_SCAN_DEFAULT_FREQ,
        ),
        sanitize_unit(amount, SLIT_SCAN_DEFAULT_AMOUNT),
    )
}

pub fn sanitize_crt_phosphor(
    mask_type: u32,
    curvature: f32,
    scanline: f32,
    phosphor_scale: u32,
    bloom: f32,
    v_hold: f32,
    amount: f32,
) -> (u32, f32, f32, u32, f32, f32, f32) {
    (
        mask_type.min(CRT_MAX_MASK_TYPE),
        sanitize_unit(curvature, CRT_DEFAULT_CURVATURE),
        sanitize_unit(scanline, CRT_DEFAULT_SCANLINE),
        phosphor_scale.clamp(CRT_MIN_PHOSPHOR_SCALE, CRT_MAX_PHOSPHOR_SCALE),
        sanitize_unit(bloom, CRT_DEFAULT_BLOOM),
        sanitize_range(v_hold, -1.0, 1.0, CRT_DEFAULT_V_HOLD),
        sanitize_unit(amount, CRT_DEFAULT_AMOUNT),
    )
}

pub fn sanitize_interlace_tear(
    shift: i32,
    field_height: u32,
    chroma_offset: f32,
    jitter: f32,
) -> (i32, u32, f32, f32) {
    (
        shift.clamp(-INTERLACE_MAX_SHIFT, INTERLACE_MAX_SHIFT),
        field_height.clamp(INTERLACE_MIN_FIELD_H, INTERLACE_MAX_FIELD_H),
        sanitize_unit(chroma_offset, INTERLACE_DEFAULT_CHROMA_OFFSET),
        sanitize_unit(jitter, INTERLACE_DEFAULT_JITTER),
    )
}

pub fn sanitize_ntsc_phase(
    phase_shift: f32,
    crosstalk: f32,
    chroma_blur: u32,
    line_jitter: f32,
    amount: f32,
) -> (f32, f32, u32, f32, f32) {
    (
        sanitize_range(phase_shift, -180.0, 180.0, NTSC_DEFAULT_PHASE_SHIFT),
        sanitize_unit(crosstalk, NTSC_DEFAULT_CROSSTALK),
        chroma_blur.min(NTSC_MAX_CHROMA_BLUR),
        sanitize_unit(line_jitter, NTSC_DEFAULT_LINE_JITTER),
        sanitize_unit(amount, NTSC_DEFAULT_AMOUNT),
    )
}

pub fn sanitize_domain_warp(
    strength: f32,
    scale: f32,
    octaves: u32,
    warp_depth: u32,
) -> (f32, f32, u32, u32) {
    (
        sanitize_range(
            strength,
            0.0,
            DOMAIN_WARP_MAX_STRENGTH,
            DOMAIN_WARP_DEFAULT_STRENGTH,
        ),
        sanitize_range(
            scale,
            DOMAIN_WARP_MIN_SCALE,
            DOMAIN_WARP_MAX_SCALE,
            DOMAIN_WARP_DEFAULT_SCALE,
        ),
        octaves.clamp(DOMAIN_WARP_MIN_OCTAVES, DOMAIN_WARP_MAX_OCTAVES),
        warp_depth.clamp(DOMAIN_WARP_MIN_DEPTH, DOMAIN_WARP_MAX_DEPTH),
    )
}

pub fn sanitize_shatter_glass(
    cell_size: u32,
    scatter: f32,
    rotation: f32,
    refraction: f32,
    edge_highlight: f32,
) -> (u32, f32, f32, f32, f32) {
    (
        cell_size.clamp(SHATTER_MIN_CELL, SHATTER_MAX_CELL),
        sanitize_unit(scatter, SHATTER_DEFAULT_SCATTER),
        sanitize_unit(rotation, SHATTER_DEFAULT_ROTATION),
        sanitize_unit(refraction, SHATTER_DEFAULT_REFRACTION),
        sanitize_unit(edge_highlight, SHATTER_DEFAULT_EDGE_HIGHLIGHT),
    )
}

pub fn sanitize_pixel_melt(
    amount: f32,
    threshold: f32,
    column_width: u32,
    angle_deg: f32,
) -> (f32, f32, u32, f32) {
    (
        sanitize_unit(amount, PIXEL_MELT_DEFAULT_AMOUNT),
        sanitize_unit(threshold, PIXEL_MELT_DEFAULT_THRESHOLD),
        column_width.clamp(PIXEL_MELT_MIN_COL_WIDTH, PIXEL_MELT_MAX_COL_WIDTH),
        sanitize_range(angle_deg, -180.0, 180.0, PIXEL_MELT_DEFAULT_ANGLE),
    )
}

pub fn sanitize_droste(
    inner_radius: f32,
    outer_radius: f32,
    strands: i32,
    zoom: f32,
    twist: f32,
    amount: f32,
) -> (f32, f32, i32, f32, f32, f32) {
    let inner = sanitize_range(
        inner_radius,
        DROSTE_MIN_INNER,
        DROSTE_MAX_INNER,
        DROSTE_DEFAULT_INNER,
    );
    let mut outer = sanitize_range(
        outer_radius,
        DROSTE_MIN_OUTER,
        DROSTE_MAX_OUTER,
        DROSTE_DEFAULT_OUTER,
    );
    if outer < inner + 0.05 {
        outer = (inner + 0.05).min(DROSTE_MAX_OUTER);
    }
    (
        inner,
        outer,
        strands.clamp(DROSTE_MIN_STRANDS, DROSTE_MAX_STRANDS),
        sanitize_range(zoom, DROSTE_MIN_ZOOM, DROSTE_MAX_ZOOM, DROSTE_DEFAULT_ZOOM),
        sanitize_range(
            twist,
            DROSTE_MIN_TWIST,
            DROSTE_MAX_TWIST,
            DROSTE_DEFAULT_TWIST,
        ),
        sanitize_unit(amount, DROSTE_DEFAULT_AMOUNT),
    )
}

pub fn sanitize_rolling_shutter(
    skew: f32,
    wobble: f32,
    frequency: f32,
    phase: f32,
) -> (f32, f32, f32, f32) {
    let ph = if phase.is_finite() {
        phase.rem_euclid(TAU)
    } else {
        ROLLING_SHUTTER_DEFAULT_PHASE
    };
    (
        sanitize_range(skew, -1.0, 1.0, ROLLING_SHUTTER_DEFAULT_SKEW),
        sanitize_unit(wobble, ROLLING_SHUTTER_DEFAULT_WOBBLE),
        sanitize_range(
            frequency,
            ROLLING_SHUTTER_MIN_FREQ,
            ROLLING_SHUTTER_MAX_FREQ,
            ROLLING_SHUTTER_DEFAULT_FREQ,
        ),
        ph,
    )
}

pub fn sanitize_riemersma(
    levels: u32,
    queue_size: u32,
    decay: f32,
    amount: f32,
) -> (u32, u32, f32, f32) {
    (
        levels.clamp(RIEMERSMA_MIN_LEVELS, RIEMERSMA_MAX_LEVELS),
        queue_size.clamp(RIEMERSMA_MIN_QUEUE, RIEMERSMA_MAX_QUEUE),
        sanitize_range(
            decay,
            RIEMERSMA_MIN_DECAY,
            RIEMERSMA_MAX_DECAY,
            RIEMERSMA_DEFAULT_DECAY,
        ),
        sanitize_unit(amount, RIEMERSMA_DEFAULT_AMOUNT),
    )
}

pub fn sanitize_clustered_dot(
    mode: u32,
    scale: u32,
    angle_deg: f32,
    misregister: f32,
    amount: f32,
) -> (u32, u32, f32, f32, f32) {
    (
        mode.min(CLUSTERED_MAX_MODE),
        scale.clamp(CLUSTERED_MIN_SCALE, CLUSTERED_MAX_SCALE),
        sanitize_range(angle_deg, -90.0, 90.0, CLUSTERED_DEFAULT_ANGLE),
        sanitize_unit(misregister, CLUSTERED_DEFAULT_MISREGISTER),
        sanitize_unit(amount, CLUSTERED_DEFAULT_AMOUNT),
    )
}

pub fn sanitize_line_mod(
    style: u32,
    spacing: u32,
    angle_deg: f32,
    contrast: f32,
    amount: f32,
) -> (u32, u32, f32, f32, f32) {
    (
        style.min(LINE_MOD_MAX_STYLE),
        spacing.clamp(LINE_MOD_MIN_SPACING, LINE_MOD_MAX_SPACING),
        sanitize_range(angle_deg, -90.0, 90.0, LINE_MOD_DEFAULT_ANGLE),
        sanitize_range(
            contrast,
            LINE_MOD_MIN_CONTRAST,
            LINE_MOD_MAX_CONTRAST,
            LINE_MOD_DEFAULT_CONTRAST,
        ),
        sanitize_unit(amount, LINE_MOD_DEFAULT_AMOUNT),
    )
}

pub fn sanitize_glitch_dither(
    levels: u32,
    block_jitter: f32,
    channel_offset: i32,
    bitplane_drop: u32,
    amount: f32,
) -> (u32, f32, i32, u32, f32) {
    (
        levels.clamp(GLITCH_DITHER_MIN_LEVELS, GLITCH_DITHER_MAX_LEVELS),
        sanitize_unit(block_jitter, GLITCH_DITHER_DEFAULT_BLOCK_JITTER),
        channel_offset.clamp(0, GLITCH_DITHER_MAX_CHANNEL_OFFSET),
        bitplane_drop.min(GLITCH_DITHER_MAX_BITPLANE_DROP),
        sanitize_unit(amount, GLITCH_DITHER_DEFAULT_AMOUNT),
    )
}

pub fn sanitize_error_diffuse(kernel: u32, levels: u32, amount: f32) -> (u32, u32, f32) {
    (
        kernel.min(ERROR_DIFFUSE_MAX_KERNEL),
        levels.clamp(ERROR_DIFFUSE_MIN_LEVELS, ERROR_DIFFUSE_MAX_LEVELS),
        sanitize_unit(amount, ERROR_DIFFUSE_DEFAULT_AMOUNT),
    )
}

// ============================================================================
// Shared math & sampling helpers
// ============================================================================

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
fn hash2_u32(x: u32, y: u32, seed: u32) -> u32 {
    hash_u32(
        x.wrapping_mul(0x9e37_79b9)
            ^ y.wrapping_mul(0x85eb_ca6b)
            ^ seed.wrapping_mul(0xc2b2_ae35),
    )
}

#[inline]
fn hash_f32(x: u32, y: u32, seed: u32) -> f32 {
    (hash2_u32(x, y, seed) >> 8) as f32 * (1.0 / 16_777_216.0)
}

#[inline]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let af = a as f32;
    (af + (b as f32 - af) * t + 0.5).clamp(0.0, 255.0) as u8
}

#[inline]
fn lerp_rgb_keep_alpha(orig: Rgba8, r: u8, g: u8, b: u8, t: f32) -> Rgba8 {
    Rgba8::new(
        lerp_u8(orig.r, r, t),
        lerp_u8(orig.g, g, t),
        lerp_u8(orig.b, b, t),
        orig.a,
    )
}

#[inline]
fn lerp_rgba(a: Rgba8, b: Rgba8, t: f32) -> Rgba8 {
    Rgba8::new(
        lerp_u8(a.r, b.r, t),
        lerp_u8(a.g, b.g, t),
        lerp_u8(a.b, b.b, t),
        lerp_u8(a.a, b.a, t),
    )
}

#[inline]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

#[inline]
fn luma_f32(p: Rgba8) -> f32 {
    (0.299 * p.r as f32 + 0.587 * p.g as f32 + 0.114 * p.b as f32) * (1.0 / 255.0)
}

#[inline]
fn sample_nearest_rgba(pixels: &[Rgba8], w: usize, h: usize, x: i32, y: i32) -> Rgba8 {
    let cx = x.clamp(0, w.saturating_sub(1) as i32) as usize;
    let cy = y.clamp(0, h.saturating_sub(1) as i32) as usize;
    pixels[cy * w + cx]
}

#[inline]
fn sample_bilinear_rgba(pixels: &[Rgba8], w: usize, h: usize, x: f32, y: f32) -> Rgba8 {
    let max_x = w.saturating_sub(1) as f32;
    let max_y = h.saturating_sub(1) as f32;
    let xc = x.clamp(0.0, max_x);
    let yc = y.clamp(0.0, max_y);
    let x0 = xc.floor() as usize;
    let y0 = yc.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = xc - x0 as f32;
    let fy = yc - y0 as f32;

    let p00 = pixels[y0 * w + x0];
    let p10 = pixels[y0 * w + x1];
    let p01 = pixels[y1 * w + x0];
    let p11 = pixels[y1 * w + x1];

    let bilerp = |c00: u8, c10: u8, c01: u8, c11: u8| -> u8 {
        let top = c00 as f32 + (c10 as f32 - c00 as f32) * fx;
        let bot = c01 as f32 + (c11 as f32 - c01 as f32) * fx;
        (top + (bot - top) * fy + 0.5).clamp(0.0, 255.0) as u8
    };
    Rgba8::new(
        bilerp(p00.r, p10.r, p01.r, p11.r),
        bilerp(p00.g, p10.g, p01.g, p11.g),
        bilerp(p00.b, p10.b, p01.b, p11.b),
        bilerp(p00.a, p10.a, p01.a, p11.a),
    )
}

#[inline]
fn value_noise_2d(x: f32, y: f32, seed: u32) -> f32 {
    let xi = x.floor();
    let yi = y.floor();
    let fx = x - xi;
    let fy = y - yi;
    let u = fx * fx * (3.0 - 2.0 * fx);
    let v = fy * fy * (3.0 - 2.0 * fy);
    let ix = xi as i32 as u32;
    let iy = yi as i32 as u32;
    let a = hash_f32(ix, iy, seed);
    let b = hash_f32(ix.wrapping_add(1), iy, seed);
    let c = hash_f32(ix, iy.wrapping_add(1), seed);
    let d = hash_f32(ix.wrapping_add(1), iy.wrapping_add(1), seed);
    let top = a + (b - a) * u;
    let bot = c + (d - c) * u;
    (top + (bot - top) * v) * 2.0 - 1.0
}

fn fbm_2d(mut x: f32, mut y: f32, octaves: u32, seed: u32) -> f32 {
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut norm = 0.0_f32;
    for oct in 0..octaves {
        sum += value_noise_2d(x, y, seed.wrapping_add(oct.wrapping_mul(0x9e37_79b9))) * amp;
        norm += amp;
        // Rotate slightly per octave to suppress axis-aligned grid artifacts.
        let nx = x * 1.62 - y * 1.18 + 11.3;
        let ny = x * 1.18 + y * 1.62 - 7.1;
        x = nx;
        y = ny;
        amp *= 0.5;
    }
    if norm > 1e-6 { sum / norm } else { 0.0 }
}

#[inline]
fn rgb_to_yiq(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let i = 0.596 * r - 0.274 * g - 0.322 * b;
    let q = 0.211 * r - 0.523 * g + 0.312 * b;
    (y, i, q)
}

#[inline]
fn yiq_to_rgb(y: f32, i: f32, q: f32) -> (f32, f32, f32) {
    let r = y + 0.956 * i + 0.621 * q;
    let g = y - 0.272 * i - 0.647 * q;
    let b = y - 1.106 * i + 1.703 * q;
    (r, g, b)
}

#[inline]
fn quantize_unit(v: f32, levels: u32) -> f32 {
    let max_idx = (levels.max(2) - 1) as f32;
    (v.clamp(0.0, 1.0) * max_idx).round() / max_idx
}

// ============================================================================
// 1. Databend (Audacity-style raw RGB byte-stream corruption)
// ============================================================================

pub fn databend(
    surface: &Surface,
    mode: u32,
    amount: f32,
    chunk_size: u32,
    corrupt_rate: f32,
    seed: u32,
) -> Surface {
    let (mode, amount, chunk_size, corrupt_rate) =
        sanitize_databend(mode, amount, chunk_size, corrupt_rate);
    if surface.is_empty() || amount <= 0.001 || corrupt_rate <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let src = surface.pixels();
    let byte_len = src.len() * 3;
    let mut bytes = Vec::with_capacity(byte_len);
    for p in src {
        bytes.push(p.r);
        bytes.push(p.g);
        bytes.push(p.b);
    }
    let mut bent = bytes.clone();
    let chunk = (chunk_size as usize).max(4);

    match mode {
        // 0: Byte Shift — inserts/shifts raw bytes causing authentic RGB swaps & sync drift.
        0 => {
            let num_chunks = byte_len.div_ceil(chunk);
            let mut offset: isize = 0;
            for c in 0..num_chunks {
                let r = hash_f32(c as u32, 0, seed);
                if r < corrupt_rate * 0.65 {
                    let delta = ((hash_f32(c as u32, 1, seed) - 0.5) * 2.0 * (chunk as f32 * 0.75))
                        .round() as isize;
                    // Deliberately allow non-multiple-of-3 shifts for true channel swapping.
                    offset = (offset + delta).clamp(-(chunk as isize * 6), chunk as isize * 6);
                }
                let start = c * chunk;
                let end = (start + chunk).min(byte_len);
                for i in start..end {
                    let si = (i as isize + offset).rem_euclid(byte_len as isize) as usize;
                    bent[i] = bytes[si];
                }
            }
        }
        // 1: Bit Flip — XOR runs & inverted bitplanes across raw chunks.
        1 => {
            let num_chunks = byte_len.div_ceil(chunk);
            for c in 0..num_chunks {
                if hash_f32(c as u32, 2, seed) >= corrupt_rate {
                    continue;
                }
                let xor_mask = (hash2_u32(c as u32, 3, seed) & 0x7f) as u8 | 0x08;
                let start = c * chunk;
                let end = (start + chunk).min(byte_len);
                let run_len = ((hash_f32(c as u32, 4, seed) * (end - start) as f32) as usize)
                    .max(1)
                    .min(end - start);
                for i in start..(start + run_len) {
                    bent[i] = bytes[i] ^ xor_mask;
                }
            }
        }
        // 2: Echo Reverb — Audacity-style wrapping byte feedback delay.
        2 => {
            let delay = (chunk * 3 + 1).min(byte_len.max(1));
            let feedback = (0.35 + corrupt_rate * 0.55).clamp(0.1, 0.9);
            let mut acc = vec![0.0_f32; byte_len];
            for i in 0..byte_len {
                let dry = bytes[i] as f32;
                let wet = if i >= delay { acc[i - delay] } else { 0.0 };
                let mixed = dry * (1.0 - corrupt_rate * 0.35) + wet * feedback;
                // Wrapping byte overflow creates the signature psychedelic Audacity echo bands.
                acc[i] = mixed.rem_euclid(256.0);
                bent[i] = acc[i] as u8;
            }
        }
        // 3: Phaser Crush — sinusoidal phase-modulated byte delay.
        3 => {
            let amp = (chunk as f32) * (0.5 + corrupt_rate * 2.5);
            let freq = TAU / ((chunk * 12).max(32) as f32);
            let phase0 = hash_f32(0, 7, seed) * TAU;
            for i in 0..byte_len {
                let m = ((i as f32 * freq + phase0).sin() * 0.5 + 0.5) * amp;
                let si = (i as f32 - m).round().rem_euclid(byte_len as f32) as usize;
                let s = bytes[si.min(byte_len - 1)];
                bent[i] = s.wrapping_add(((m * 0.35) as u8) & 0x3f);
            }
        }
        // 4: Row Sync Tear — per-row raw byte drift mimicking broken decoder line sync.
        _ => {
            let row_bytes = w * 3;
            let mut row_shift: isize = 0;
            for y in 0..h {
                if hash_f32(0, y as u32, seed) < corrupt_rate * 0.45 {
                    let step =
                        ((hash_f32(1, y as u32, seed) - 0.5) * 2.0 * (chunk as f32)).round()
                            as isize;
                    row_shift =
                        (row_shift + step).clamp(-(row_bytes as isize / 2), row_bytes as isize / 2);
                } else {
                    // Gently pull back toward 0 for authentic tearing bursts.
                    row_shift = (row_shift * 3) / 4;
                }
                let row_start = y * row_bytes;
                for x in 0..row_bytes {
                    let sx = (x as isize + row_shift).rem_euclid(row_bytes as isize) as usize;
                    bent[row_start + x] = bytes[row_start + sx];
                }
            }
        }
    }

    let mut out = src.to_vec();
    for (i, dst) in out.iter_mut().enumerate() {
        let base = i * 3;
        *dst = lerp_rgb_keep_alpha(src[i], bent[base], bent[base + 1], bent[base + 2], amount);
    }
    Surface::from_pixels(surface.width(), surface.height(), out).expect("databend size")
}

// ============================================================================
// 2. JPEG Crush (authentic 8×8 DCT-II / IDCT-II + quantization table corruption)
// ============================================================================

const JPEG_LUMA_Q: [f32; 64] = [
    16.0, 11.0, 10.0, 16.0, 24.0, 40.0, 51.0, 61.0, 12.0, 12.0, 14.0, 19.0, 26.0, 58.0, 60.0, 55.0,
    14.0, 13.0, 16.0, 24.0, 40.0, 57.0, 69.0, 56.0, 14.0, 17.0, 22.0, 29.0, 51.0, 87.0, 80.0, 62.0,
    18.0, 22.0, 37.0, 56.0, 68.0, 109.0, 103.0, 77.0, 24.0, 35.0, 55.0, 64.0, 81.0, 104.0, 113.0,
    92.0, 49.0, 64.0, 78.0, 87.0, 103.0, 121.0, 120.0, 101.0, 72.0, 92.0, 95.0, 98.0, 112.0, 100.0,
    103.0, 99.0,
];

const JPEG_CHROMA_Q: [f32; 64] = [
    17.0, 18.0, 24.0, 47.0, 99.0, 99.0, 99.0, 99.0, 18.0, 21.0, 26.0, 66.0, 99.0, 99.0, 99.0, 99.0,
    24.0, 26.0, 56.0, 99.0, 99.0, 99.0, 99.0, 99.0, 47.0, 66.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0,
    99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0,
    99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0,
];

fn build_dct8_matrix() -> [f32; 64] {
    let mut m = [0.0_f32; 64];
    for u in 0..8 {
        let cu = if u == 0 {
            (1.0_f32 / 8.0).sqrt()
        } else {
            (2.0_f32 / 8.0).sqrt()
        };
        for x in 0..8 {
            m[u * 8 + x] = cu * (((2 * x + 1) * u) as f32 * PI / 16.0).cos();
        }
    }
    m
}

fn dct8_2d(block: &mut [f32; 64], cos_t: &[f32; 64]) {
    let mut tmp = [0.0_f32; 64];
    for y in 0..8 {
        for u in 0..8 {
            let mut s = 0.0_f32;
            for x in 0..8 {
                s += block[y * 8 + x] * cos_t[u * 8 + x];
            }
            tmp[y * 8 + u] = s;
        }
    }
    for u in 0..8 {
        for v in 0..8 {
            let mut s = 0.0_f32;
            for y in 0..8 {
                s += tmp[y * 8 + u] * cos_t[v * 8 + y];
            }
            block[v * 8 + u] = s;
        }
    }
}

fn idct8_2d(block: &mut [f32; 64], cos_t: &[f32; 64]) {
    let mut tmp = [0.0_f32; 64];
    for v in 0..8 {
        for x in 0..8 {
            let mut s = 0.0_f32;
            for u in 0..8 {
                s += block[v * 8 + u] * cos_t[u * 8 + x];
            }
            tmp[v * 8 + x] = s;
        }
    }
    for x in 0..8 {
        for y in 0..8 {
            let mut s = 0.0_f32;
            for v in 0..8 {
                s += tmp[v * 8 + x] * cos_t[v * 8 + y];
            }
            block[y * 8 + x] = s;
        }
    }
}

pub fn jpeg_crush(
    surface: &Surface,
    quality: u32,
    chroma_sub: u32,
    table_corrupt: f32,
    passes: u32,
    seed: u32,
) -> Surface {
    let (quality, chroma_sub, table_corrupt, passes) =
        sanitize_jpeg_crush(quality, chroma_sub, table_corrupt, passes);
    if surface.is_empty() || (quality >= 100 && chroma_sub == 0 && table_corrupt <= 0.001) {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let src_orig = surface.pixels();
    let cos_t = build_dct8_matrix();

    // Standard libjpeg quality scaling.
    let qf = quality as f32;
    let scale = if qf < 50.0 {
        5000.0 / qf
    } else {
        200.0 - 2.0 * qf
    };

    let mut luma_q = [1.0_f32; 64];
    let mut chroma_q = [1.0_f32; 64];
    for i in 0..64 {
        let lq = ((JPEG_LUMA_Q[i] * scale + 50.0) / 100.0).clamp(1.0, 255.0);
        let cq = ((JPEG_CHROMA_Q[i] * scale + 50.0) / 100.0).clamp(1.0, 255.0);
        if table_corrupt > 0.001 && i > 0 {
            let j1 = hash_f32(i as u32, 0, seed);
            let j2 = hash_f32(i as u32, 1, seed);
            let lm = if j1 < table_corrupt * 0.65 {
                0.22 + j2 * 2.9
            } else {
                1.0
            };
            let cm = if j2 < table_corrupt * 0.75 {
                0.20 + j1 * 3.2
            } else {
                1.0
            };
            luma_q[i] = (lq * lm).clamp(1.0, 255.0);
            chroma_q[i] = (cq * cm).clamp(1.0, 255.0);
        } else {
            luma_q[i] = lq;
            chroma_q[i] = cq;
        }
    }

    let (sub_x, sub_y) = match chroma_sub {
        1 => (2usize, 1usize),
        2 => (2usize, 2usize),
        3 => (4usize, 2usize),
        _ => (1usize, 1usize),
    };

    let mut buf_a = src_orig.to_vec();
    let mut buf_b = src_orig.to_vec();

    for pass in 0..passes {
        let off = if pass == 0 { 0usize } else { pass as usize % 3 };
        let pass_seed = seed.wrapping_add(pass.wrapping_mul(0x5bd1_e995));
        let in_px = &buf_a;
        let out_ptr = buf_b.as_mut_ptr() as usize;
        let strips = (h + off).div_ceil(8);

        par_for_index(strips, |strip_idx| {
            let base_y = strip_idx as isize * 8 - off as isize;
            let dst = out_ptr as *mut Rgba8;
            let blocks_x = (w + off).div_ceil(8);

            let mut yb = [0.0_f32; 64];
            let mut cbb = [0.0_f32; 64];
            let mut crb = [0.0_f32; 64];

            for bx in 0..blocks_x {
                let base_x = bx as isize * 8 - off as isize;
                for ly in 0..8 {
                    let py = (base_y + ly as isize).clamp(0, h as isize - 1) as usize;
                    for lx in 0..8 {
                        let px = (base_x + lx as isize).clamp(0, w as isize - 1) as usize;
                        let p = in_px[py * w + px];
                        let rf = p.r as f32;
                        let gf = p.g as f32;
                        let bf = p.b as f32;
                        let y = 0.299 * rf + 0.587 * gf + 0.114 * bf - 128.0;
                        let cb = -0.168_736 * rf - 0.331_264 * gf + 0.5 * bf;
                        let cr = 0.5 * rf - 0.418_688 * gf - 0.081_312 * bf;
                        yb[ly * 8 + lx] = y;
                        cbb[ly * 8 + lx] = cb;
                        crb[ly * 8 + lx] = cr;
                    }
                }

                // Chroma subsampling via block averaging.
                if sub_x > 1 || sub_y > 1 {
                    for by0 in (0..8).step_by(sub_y) {
                        for bx0 in (0..8).step_by(sub_x) {
                            let mut scb = 0.0_f32;
                            let mut scr = 0.0_f32;
                            let mut cnt = 0.0_f32;
                            for dy in 0..sub_y {
                                for dx in 0..sub_x {
                                    let idx = (by0 + dy) * 8 + (bx0 + dx);
                                    scb += cbb[idx];
                                    scr += crb[idx];
                                    cnt += 1.0;
                                }
                            }
                            let acb = scb / cnt;
                            let acr = scr / cnt;
                            for dy in 0..sub_y {
                                for dx in 0..sub_x {
                                    let idx = (by0 + dy) * 8 + (bx0 + dx);
                                    cbb[idx] = acb;
                                    crb[idx] = acr;
                                }
                            }
                        }
                    }
                }

                dct8_2d(&mut yb, &cos_t);
                dct8_2d(&mut cbb, &cos_t);
                dct8_2d(&mut crb, &cos_t);

                let block_hit = hash_f32(bx as u32, strip_idx as u32, pass_seed);
                let spike_block = table_corrupt > 0.05 && block_hit < table_corrupt * 0.18;
                let spike_idx = 1 + (hash2_u32(bx as u32, strip_idx as u32, pass_seed ^ 77) % 18) as usize;

                for i in 0..64 {
                    yb[i] = (yb[i] / luma_q[i]).round() * luma_q[i];
                    cbb[i] = (cbb[i] / chroma_q[i]).round() * chroma_q[i];
                    crb[i] = (crb[i] / chroma_q[i]).round() * chroma_q[i];
                    if spike_block && i == spike_idx {
                        let s = (hash_f32(bx as u32 + i as u32, strip_idx as u32, pass_seed) - 0.5) * 2.0;
                        yb[i] += s * table_corrupt * 95.0;
                    }
                }

                idct8_2d(&mut yb, &cos_t);
                idct8_2d(&mut cbb, &cos_t);
                idct8_2d(&mut crb, &cos_t);

                for ly in 0..8 {
                    let py = base_y + ly as isize;
                    if py < 0 || py >= h as isize {
                        continue;
                    }
                    let pyu = py as usize;
                    for lx in 0..8 {
                        let px = base_x + lx as isize;
                        if px < 0 || px >= w as isize {
                            continue;
                        }
                        let pxu = px as usize;
                        let idx = ly * 8 + lx;
                        let y = yb[idx] + 128.0;
                        let cb = cbb[idx];
                        let cr = crb[idx];
                        let r = (y + 1.402 * cr + 0.5).clamp(0.0, 255.0) as u8;
                        let g = (y - 0.344_136 * cb - 0.714_136 * cr + 0.5).clamp(0.0, 255.0) as u8;
                        let b = (y + 1.772 * cb + 0.5).clamp(0.0, 255.0) as u8;
                        let p_idx = pyu * w + pxu;
                        unsafe {
                            *dst.add(p_idx) = Rgba8::new(r, g, b, src_orig[p_idx].a);
                        }
                    }
                }
            }
        });
        std::mem::swap(&mut buf_a, &mut buf_b);
    }

    Surface::from_pixels(surface.width(), surface.height(), buf_a).expect("jpeg_crush size")
}

// ============================================================================
// 3. Datamosh (broken MPEG P-frame macroblock motion-vector melt)
// ============================================================================

pub fn datamosh(
    surface: &Surface,
    block_size: u32,
    strength: f32,
    mode: u32,
    angle_deg: f32,
    iterations: u32,
    seed: u32,
) -> Surface {
    let (block_size, strength, mode, angle_deg, iterations) =
        sanitize_datamosh(block_size, strength, mode, angle_deg, iterations);
    if surface.is_empty() || strength <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let bs = block_size as usize;
    let bx_count = w.div_ceil(bs);
    let by_count = h.div_ceil(bs);
    let src = surface.pixels();
    let max_vec = (block_size as f32) * (0.25 + strength * 0.95);
    let angle = angle_deg.to_radians();
    let (dir_x, dir_y) = (angle.cos(), angle.sin());
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;

    let mut vectors = vec![(0.0_f32, 0.0_f32); bx_count * by_count];
    for by in 0..by_count {
        for bx in 0..bx_count {
            let x0 = bx * bs;
            let y0 = by * bs;
            let x1 = (x0 + bs).min(w);
            let y1 = (y0 + bs).min(h);
            let mx = (x0 + x1) as f32 * 0.5;
            let my = (y0 + y1) as f32 * 0.5;
            let h0 = hash_f32(bx as u32, by as u32, seed);
            let h1 = hash_f32(bx as u32, by as u32, seed.wrapping_add(17));

            let (vx, vy) = match mode {
                // 0: Edge Flow — Sobel gradient/tangent motion vectors per macroblock.
                0 => {
                    let mut gx = 0.0_f32;
                    let mut gy = 0.0_f32;
                    let mut cnt = 0.0_f32;
                    for y in (y0..y1).step_by(2) {
                        for x in (x0..x1).step_by(2) {
                            let l = luma_f32(sample_nearest_rgba(src, w, h, x as i32 - 1, y as i32));
                            let r = luma_f32(sample_nearest_rgba(src, w, h, x as i32 + 1, y as i32));
                            let u = luma_f32(sample_nearest_rgba(src, w, h, x as i32, y as i32 - 1));
                            let d = luma_f32(sample_nearest_rgba(src, w, h, x as i32, y as i32 + 1));
                            gx += r - l;
                            gy += d - u;
                            cnt += 1.0;
                        }
                    }
                    let inv = if cnt > 0.0 { 1.0 / cnt } else { 0.0 };
                    gx *= inv;
                    gy *= inv;
                    let mag = gx.hypot(gy);
                    if mag > 1e-4 {
                        // Mix tangent & gradient flow with slight bias for crisp P-frame trails.
                        let tx = (gx * 0.7 - gy * 0.7) / mag;
                        let ty = (gx * 0.7 + gy * 0.7) / mag;
                        let gain = (mag * 3.8).clamp(0.15, 1.0) * max_vec;
                        (tx * gain + dir_x * max_vec * 0.2, ty * gain + dir_y * max_vec * 0.2)
                    } else if h0 < 0.35 * strength {
                        (dir_x * max_vec * 0.35 * h1, dir_y * max_vec * 0.35 * h1)
                    } else {
                        (0.0, 0.0)
                    }
                }
                // 1: Directional Drift — luminance-weighted melt along angle_deg.
                1 => {
                    let center_l = luma_f32(sample_nearest_rgba(src, w, h, mx as i32, my as i32));
                    let gate = if h0 < 0.15 + 0.85 * strength {
                        0.35 + center_l * 0.85
                    } else {
                        0.0
                    };
                    let jitter = (h1 - 0.5) * 0.35 * max_vec;
                    (
                        dir_x * max_vec * gate - dir_y * jitter,
                        dir_y * max_vec * gate + dir_x * jitter,
                    )
                }
                // 2: Radial Melt — outward swirl melt from center.
                2 => {
                    let dx = mx - cx;
                    let dy = my - cy;
                    let len = dx.hypot(dy).max(1.0);
                    let rx = dx / len;
                    let ry = dy / len;
                    let scale = (0.35 + 0.65 * h0) * max_vec;
                    ((rx * 0.8 - ry * 0.35) * scale, (ry * 0.8 + rx * 0.35) * scale)
                }
                // 3: Chaos Vectors — clustered broken MPEG jump vectors.
                _ => {
                    if h0 < 0.25 + 0.65 * strength {
                        let a = h1 * TAU;
                        let r = (0.4 + 0.6 * hash_f32(bx as u32, by as u32, seed ^ 99)) * max_vec;
                        (a.cos() * r, a.sin() * r)
                    } else {
                        (0.0, 0.0)
                    }
                }
            };
            vectors[by * bx_count + bx] = (vx, vy);
        }
    }

    let mut cur = src.to_vec();
    let mut next = src.to_vec();

    for iter in 0..iterations {
        let prev = &cur;
        let iter_gain = 1.0 - (iter as f32 / (iterations as f32 + 2.0)) * 0.22;
        par_rows_mut(&mut next, w, h, |y, row_out| {
            let by = (y / bs).min(by_count - 1);
            let row_vec = by * bx_count;
            for (x, slot) in row_out.iter_mut().enumerate() {
                let bx = (x / bs).min(bx_count - 1);
                let (vx, vy) = vectors[row_vec + bx];
                if vx.abs() < 0.25 && vy.abs() < 0.25 {
                    *slot = prev[y * w + x];
                    continue;
                }
                let sx = (x as f32 - vx * iter_gain).round() as i32;
                let sy = (y as f32 - vy * iter_gain).round() as i32;
                *slot = sample_nearest_rgba(prev, w, h, sx, sy);
            }
        });
        std::mem::swap(&mut cur, &mut next);
    }

    Surface::from_pixels(surface.width(), surface.height(), cur).expect("datamosh size")
}

// ============================================================================
// 4. Slit-Scan Stretch
// ============================================================================

pub fn slit_scan(
    surface: &Surface,
    axis: u32,
    position: f32,
    stretch_side: u32,
    wobble: f32,
    frequency: f32,
    amount: f32,
) -> Surface {
    let (axis, position, stretch_side, wobble, frequency, amount) =
        sanitize_slit_scan(axis, position, stretch_side, wobble, frequency, amount);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let wf = w as f32;
    let hf = h as f32;
    let src = surface.pixels();
    let mut out = src.to_vec();

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let yf = y as f32;
        let ny = yf / hf.max(1.0);
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f32;
            let nx = xf / wf.max(1.0);
            let orig = src[y * w + x];

            let sampled = match axis {
                // 0: Horizontal slit line (stretches columns horizontally from vertical slit).
                0 => {
                    let wob = (ny * frequency * TAU).sin() * 0.65
                        + (ny * frequency * 2.13 * TAU + 1.4).sin() * 0.35;
                    let slit_x = ((position + wob * wobble * 0.22) * (wf - 1.0)).clamp(0.0, wf - 1.0);
                    let sx = match stretch_side {
                        0 => xf.min(slit_x),
                        1 => xf.max(slit_x),
                        _ => slit_x,
                    };
                    sample_bilinear_rgba(src, w, h, sx, yf)
                }
                // 1: Vertical slit line (stretches rows vertically from horizontal slit).
                1 => {
                    let wob = (nx * frequency * TAU).sin() * 0.65
                        + (nx * frequency * 2.13 * TAU + 1.4).sin() * 0.35;
                    let slit_y = ((position + wob * wobble * 0.22) * (hf - 1.0)).clamp(0.0, hf - 1.0);
                    let sy = match stretch_side {
                        0 => yf.min(slit_y),
                        1 => yf.max(slit_y),
                        _ => slit_y,
                    };
                    sample_bilinear_rgba(src, w, h, xf, sy)
                }
                // 2: Radial slit circle.
                _ => {
                    let cx = wf * 0.5;
                    let cy = hf * 0.5;
                    let dx = xf - cx;
                    let dy = yf - cy;
                    let r = dx.hypot(dy);
                    let ang = dy.atan2(dx);
                    let max_r = (cx.min(cy)).max(1.0);
                    let wob = (ang * frequency.round().max(1.0)).sin() * wobble * 0.18;
                    let slit_r = (position + wob).clamp(0.02, 1.0) * max_r;
                    let sr = match stretch_side {
                        0 => r.min(slit_r),
                        1 => r.max(slit_r),
                        _ => slit_r,
                    };
                    if r > 1e-4 {
                        let k = sr / r;
                        sample_bilinear_rgba(src, w, h, cx + dx * k, cy + dy * k)
                    } else {
                        orig
                    }
                }
            };
            *slot = lerp_rgba(orig, sampled, amount);
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("slit_scan size")
}

// ============================================================================
// 5. CRT Phosphor & Curvature
// ============================================================================

#[allow(clippy::too_many_arguments)]
pub fn crt_phosphor(
    surface: &Surface,
    mask_type: u32,
    curvature: f32,
    scanline: f32,
    phosphor_scale: u32,
    bloom: f32,
    v_hold: f32,
    amount: f32,
) -> Surface {
    let (mask_type, curvature, scanline, phosphor_scale, bloom, v_hold, amount) =
        sanitize_crt_phosphor(
            mask_type,
            curvature,
            scanline,
            phosphor_scale,
            bloom,
            v_hold,
            amount,
        );
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let wf = w as f32;
    let hf = h as f32;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let pscale = phosphor_scale as usize;
    let misconv = (0.5 + bloom * 1.6).max(0.0);

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let ny0 = (y as f32 + 0.5) / hf - 0.5;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let orig = src[y * w + x];
            let nx0 = (x as f32 + 0.5) / wf - 0.5;
            let r2 = nx0 * nx0 + ny0 * ny0;
            let k = curvature * 0.85;
            let warp = 1.0 + k * r2 * 2.4;
            let u = nx0 * warp + 0.5;
            let mut v = ny0 * warp + 0.5;

            // Outside CRT curved bezel -> deep CRT frame black.
            if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                *slot = lerp_rgb_keep_alpha(orig, 4, 4, 6, amount);
                continue;
            }
            if v_hold.abs() > 0.001 {
                v = (v + v_hold).rem_euclid(1.0);
            }
            let sx = u * (wf - 1.0);
            let sy = v * (hf - 1.0);

            // Slight RGB gun misconvergence.
            let pr = sample_bilinear_rgba(src, w, h, sx + misconv, sy);
            let pg = sample_bilinear_rgba(src, w, h, sx, sy);
            let pb = sample_bilinear_rgba(src, w, h, sx - misconv, sy);
            let mut rf = pr.r as f32 / 255.0;
            let mut gf = pg.g as f32 / 255.0;
            let mut bf = pb.b as f32 / 255.0;

            // 3-tap horizontal phosphor bloom.
            if bloom > 0.001 {
                let spread = 1.5 + bloom * 3.5;
                let bl = sample_bilinear_rgba(src, w, h, sx - spread, sy);
                let br = sample_bilinear_rgba(src, w, h, sx + spread, sy);
                let bl_r = (bl.r as f32 + br.r as f32) * (0.5 / 255.0);
                let bl_g = (bl.g as f32 + br.g as f32) * (0.5 / 255.0);
                let bl_b = (bl.b as f32 + br.b as f32) * (0.5 / 255.0);
                rf = rf + bl_r * bloom * 0.45;
                gf = gf + bl_g * bloom * 0.45;
                bf = bf + bl_b * bloom * 0.45;
            }

            // RGB triad subpixel mask.
            let mx = (x / pscale) % 3;
            let my = y / pscale;
            let (mr, mg, mb) = match mask_type {
                // 0: Aperture Grille (Trinitron vertical phosphor stripes)
                0 => match mx {
                    0 => (1.28, 0.72, 0.72),
                    1 => (0.72, 1.28, 0.72),
                    _ => (0.72, 0.72, 1.28),
                },
                // 1: Shadow Mask (staggered dot triad)
                1 => {
                    let s = ((x / pscale) + (my & 1)) % 3;
                    let row_dim = if (y % pscale) == 0 && pscale >= 2 {
                        0.72
                    } else {
                        1.0
                    };
                    let t = match s {
                        0 => (1.30, 0.68, 0.68),
                        1 => (0.68, 1.30, 0.68),
                        _ => (0.68, 0.68, 1.30),
                    };
                    (t.0 * row_dim, t.1 * row_dim, t.2 * row_dim)
                }
                // 2: Slot Mask (staggered brick slots)
                _ => {
                    let shift = if (my / 2) % 2 == 1 { 1 } else { 0 };
                    let s = ((x / pscale) + shift) % 3;
                    let gap = if my % 2 == 1 && (y % pscale) == pscale - 1 {
                        0.68
                    } else {
                        1.0
                    };
                    let t = match s {
                        0 => (1.32, 0.70, 0.70),
                        1 => (0.70, 1.32, 0.70),
                        _ => (0.70, 0.70, 1.32),
                    };
                    (t.0 * gap, t.1 * gap, t.2 * gap)
                }
            };

            // Sinusoidal scanline darkening.
            let scan_phase = (v * hf * PI / (pscale.max(1) as f32)).sin();
            let scan_mul = 1.0 - scanline * (0.5 - 0.5 * scan_phase.abs());

            // Corner bezel vignette.
            let ex = (0.5 - (u - 0.5).abs()).min(0.5 - (v - 0.5).abs());
            let vig = (ex * 14.0).clamp(0.0, 1.0);
            let vig_mul = 1.0 - curvature * 0.45 * (1.0 - vig);

            let out_r = to_u8(rf * mr * scan_mul * vig_mul);
            let out_g = to_u8(gf * mg * scan_mul * vig_mul);
            let out_b = to_u8(bf * mb * scan_mul * vig_mul);
            *slot = lerp_rgb_keep_alpha(orig, out_r, out_g, out_b, amount);
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("crt_phosphor size")
}

// ============================================================================
// 6. Interlace / Field Tear
// ============================================================================

pub fn interlace_tear(
    surface: &Surface,
    shift: i32,
    field_height: u32,
    chroma_offset: f32,
    jitter: f32,
    vertical: bool,
    seed: u32,
) -> Surface {
    let (shift, field_height, chroma_offset, jitter) =
        sanitize_interlace_tear(shift, field_height, chroma_offset, jitter);
    if surface.is_empty() || (shift == 0 && jitter <= 0.001) {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let fh = field_height as usize;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let half_shift = shift as f32 * 0.5;
    let jit_amp = jitter * (shift.unsigned_abs().max(8) as f32) * 1.4;

    par_rows_mut(&mut out, w, h, |y, row_out| {
        for (x, slot) in row_out.iter_mut().enumerate() {
            let line = if vertical { x } else { y };
            let field_idx = line / fh;
            let odd = (field_idx & 1) == 1;
            let sign = if odd { -1.0_f32 } else { 1.0_f32 };
            let jit = (hash_f32(field_idx as u32, if vertical { 1 } else { 0 }, seed) - 0.5)
                * 2.0
                * jit_amp;
            let d = (half_shift * sign + jit).round() as i32;
            let (sx, sy) = if vertical {
                (x as i32, y as i32 + d)
            } else {
                (x as i32 + d, y as i32)
            };
            let p = sample_nearest_rgba(src, w, h, sx, sy);
            if chroma_offset > 0.001 && p.a > 0 {
                let cshift = (chroma_offset * 18.0) * sign;
                let r = (p.r as f32 + cshift).clamp(0.0, 255.0) as u8;
                let b = (p.b as f32 - cshift).clamp(0.0, 255.0) as u8;
                *slot = Rgba8::new(r, p.g, b, p.a);
            } else {
                *slot = p;
            }
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("interlace_tear size")
}

// ============================================================================
// 7. NTSC / YIQ Phase Glitch
// ============================================================================

pub fn ntsc_phase(
    surface: &Surface,
    phase_shift: f32,
    crosstalk: f32,
    chroma_blur: u32,
    line_jitter: f32,
    amount: f32,
    seed: u32,
) -> Surface {
    let (phase_shift, crosstalk, chroma_blur, line_jitter, amount) =
        sanitize_ntsc_phase(phase_shift, crosstalk, chroma_blur, line_jitter, amount);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let base_rad = phase_shift.to_radians();
    let blur_r = chroma_blur as isize;
    // NTSC 3.58 MHz subcarrier approximation across scanline pixels.
    let carrier_freq = TAU * 0.27;

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let mut ys = vec![0.0_f32; w];
        let mut is = vec![0.0_f32; w];
        let mut qs = vec![0.0_f32; w];
        let row_off = y * w;

        for x in 0..w {
            let p = src[row_off + x];
            let (yy, ii, qq) = rgb_to_yiq(
                p.r as f32 / 255.0,
                p.g as f32 / 255.0,
                p.b as f32 / 255.0,
            );
            ys[x] = yy;
            is[x] = ii;
            qs[x] = qq;
        }

        // Inject luma-to-chroma rainbow crosstalk on sharp horizontal edges.
        if crosstalk > 0.001 && w > 1 {
            let row_phase = (y as f32) * 1.15 + hash_f32(0, y as u32, seed) * TAU;
            for x in 0..w {
                let yl = ys[x.saturating_sub(1)];
                let yr = ys[(x + 1).min(w - 1)];
                let dy = yr - yl;
                let (sc, cc) = (x as f32 * carrier_freq + row_phase).sin_cos();
                let leak = dy * crosstalk * 1.45;
                is[x] += leak * cc;
                qs[x] += leak * sc;
            }
        }

        let r_jit = (hash_f32(1, y as u32, seed) - 0.5) * 2.0 * line_jitter * PI;
        let phi = base_rad + r_jit;
        let (sin_p, cos_p) = phi.sin_cos();
        let x_jit = ((hash_f32(2, y as u32, seed) - 0.5) * 2.0 * line_jitter * 6.0).round() as isize;

        for (x, slot) in row_out.iter_mut().enumerate() {
            let sx = (x as isize + x_jit).clamp(0, w as isize - 1) as isize;
            let mut bi = 0.0_f32;
            let mut bq = 0.0_f32;
            let mut cnt = 0.0_f32;
            for dx in -blur_r..=blur_r {
                let xx = (sx + dx).clamp(0, w as isize - 1) as usize;
                bi += is[xx];
                bq += qs[xx];
                cnt += 1.0;
            }
            if cnt > 0.0 {
                bi /= cnt;
                bq /= cnt;
            }
            let ri = bi * cos_p - bq * sin_p;
            let rq = bi * sin_p + bq * cos_p;
            let (rr, gg, bb) = yiq_to_rgb(ys[x], ri, rq);
            *slot = lerp_rgb_keep_alpha(src[row_off + x], to_u8(rr), to_u8(gg), to_u8(bb), amount);
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("ntsc_phase size")
}

// ============================================================================
// 8. Liquid / Domain Warp (multi-octave curl/fBM warping)
// ============================================================================

pub fn domain_warp(
    surface: &Surface,
    strength: f32,
    scale: f32,
    octaves: u32,
    warp_depth: u32,
    curl: bool,
    seed: u32,
) -> Surface {
    let (strength, scale, octaves, warp_depth) =
        sanitize_domain_warp(strength, scale, octaves, warp_depth);
    if surface.is_empty() || strength <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let min_dim = (w.min(h).max(1)) as f32;
    let freq = scale / min_dim;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let seed_y = seed.wrapping_add(0x9e37_79b9);
    let eps = 0.035_f32;

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let ny0 = y as f32 * freq;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let mut px = x as f32 * freq;
            let mut py = ny0;
            let mut dx = 0.0_f32;
            let mut dy = 0.0_f32;

            for d in 0..warp_depth {
                let sd = seed.wrapping_add(d.wrapping_mul(0x517c_c1b7));
                let sdy = seed_y.wrapping_add(d.wrapping_mul(0x517c_c1b7));
                if curl {
                    let nx1 = fbm_2d(px, py + eps, octaves, sd);
                    let nx0 = fbm_2d(px, py - eps, octaves, sd);
                    let ny1 = fbm_2d(px + eps, py, octaves, sd);
                    let ny0v = fbm_2d(px - eps, py, octaves, sd);
                    dx = ((nx1 - nx0) / (2.0 * eps)).clamp(-2.0, 2.0) * 0.55;
                    dy = (-(ny1 - ny0v) / (2.0 * eps)).clamp(-2.0, 2.0) * 0.55;
                } else {
                    dx = fbm_2d(px, py, octaves, sd);
                    dy = fbm_2d(px + 5.2, py + 1.3, octaves, sdy);
                }
                px += dx * 1.35;
                py += dy * 1.35;
            }
            *slot = sample_bilinear_rgba(
                src,
                w,
                h,
                x as f32 + dx * strength,
                y as f32 + dy * strength,
            );
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("domain_warp size")
}

// ============================================================================
// 9. Shatter / Voronoi Glass
// ============================================================================

pub fn shatter_glass(
    surface: &Surface,
    cell_size: u32,
    scatter: f32,
    rotation: f32,
    refraction: f32,
    edge_highlight: f32,
    seed: u32,
) -> Surface {
    let (cell_size, scatter, rotation, refraction, edge_highlight) =
        sanitize_shatter_glass(cell_size, scatter, rotation, refraction, edge_highlight);
    if surface.is_empty()
        || (scatter <= 0.001
            && rotation <= 0.001
            && refraction <= 0.001
            && edge_highlight <= 0.001)
    {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let cs = cell_size as f32;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let max_rot = rotation * 35.0_f32.to_radians();

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let yf = y as f32;
        let cy_cell = (yf / cs).floor() as i32;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f32;
            let cx_cell = (xf / cs).floor() as i32;

            let mut d1 = f32::MAX;
            let mut d2 = f32::MAX;
            let mut best_sx = xf;
            let mut best_sy = yf;
            let mut best_id = 0u32;

            for oy in -1..=1 {
                let ny = cy_cell + oy;
                for ox in -1..=1 {
                    let nx = cx_cell + ox;
                    let jx = hash_f32(nx as u32, ny as u32, seed);
                    let jy = hash_f32(nx as u32, ny as u32, seed.wrapping_add(31));
                    let sx = (nx as f32 + 0.12 + jx * 0.76) * cs;
                    let sy = (ny as f32 + 0.12 + jy * 0.76) * cs;
                    let dist = (xf - sx).hypot(yf - sy);
                    if dist < d1 {
                        d2 = d1;
                        d1 = dist;
                        best_sx = sx;
                        best_sy = sy;
                        best_id = hash2_u32(nx as u32, ny as u32, seed ^ 0x9e37_79b9);
                    } else if dist < d2 {
                        d2 = dist;
                    }
                }
            }

            let h0 = (best_id & 0xffff) as f32 / 65535.0;
            let h1 = ((best_id >> 16) & 0xffff) as f32 / 65535.0;
            let h2 = hash_f32(best_id, 5, seed);

            let tx = (h0 - 0.5) * 2.0 * scatter * cs * 0.55;
            let ty = (h1 - 0.5) * 2.0 * scatter * cs * 0.55;
            let ang = (h2 - 0.5) * 2.0 * max_rot;
            let (sa, ca) = ang.sin_cos();

            let lx = xf - best_sx;
            let ly = yf - best_sy;
            let rx = best_sx + lx * ca - ly * sa + tx;
            let ry = best_sy + lx * sa + ly * ca + ty;

            let refr_px = refraction * cs * 0.14;
            let nlen = lx.hypot(ly).max(1.0);
            let nx = lx / nlen;
            let ny = ly / nlen;

            let p_r = sample_bilinear_rgba(src, w, h, rx + nx * refr_px, ry + ny * refr_px);
            let p_g = sample_bilinear_rgba(src, w, h, rx, ry);
            let p_b = sample_bilinear_rgba(src, w, h, rx - nx * refr_px, ry - ny * refr_px);

            let mut r = p_r.r as f32;
            let mut g = p_g.g as f32;
            let mut b = p_b.b as f32;
            let a = p_g.a;

            let edge_dist = d2 - d1;
            if edge_highlight > 0.001 && edge_dist < 1.9 && a > 0 {
                let bevel = (1.0 - edge_dist / 1.9) * edge_highlight;
                let lift = bevel * (155.0 + 70.0 * h0);
                r += lift;
                g += lift;
                b += lift * 1.08;
            }
            *slot = Rgba8::new(
                r.clamp(0.0, 255.0) as u8,
                g.clamp(0.0, 255.0) as u8,
                b.clamp(0.0, 255.0) as u8,
                a,
            );
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("shatter_glass size")
}

// ============================================================================
// 10. Pixel Melt / Gravity Drip
// ============================================================================

pub fn pixel_melt(
    surface: &Surface,
    amount: f32,
    threshold: f32,
    column_width: u32,
    angle_deg: f32,
    melt_dark: bool,
    seed: u32,
) -> Surface {
    let (amount, threshold, column_width, angle_deg) =
        sanitize_pixel_melt(amount, threshold, column_width, angle_deg);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let rad = angle_deg.to_radians();
    let (dx, dy) = (rad.cos(), rad.sin());
    let (px_axis, py_axis) = (-dy, dx);
    let max_drip = (w.max(h) as f32) * amount * 0.48;
    let cw = column_width as f32;
    let phase = hash_f32(0, 11, seed) * TAU;

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let yf = y as f32;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f32;
            let perp = xf * px_axis + yf * py_axis;
            let col = (perp / cw).floor() as i32;
            let ch = hash_f32(col as u32, 0, seed);
            let wave = (col as f32 * 0.37 + phase).sin() * 0.5 + 0.5;
            let drip_len = max_drip * (0.18 + 0.42 * wave + 0.40 * ch);
            if drip_len < 1.0 {
                continue;
            }
            let steps = (drip_len.ceil() as usize).clamp(4, 36);
            let step_px = drip_len / steps as f32;
            let mut found = None;
            for s in 1..=steps {
                let dist = s as f32 * step_px;
                let sx = (xf - dx * dist).round() as i32;
                let sy = (yf - dy * dist).round() as i32;
                if sx < 0 || sy < 0 || sx >= w as i32 || sy >= h as i32 {
                    break;
                }
                let sp = src[sy as usize * w + sx as usize];
                if sp.a == 0 {
                    continue;
                }
                let lum = luma_f32(sp);
                let qualifies = if melt_dark {
                    lum <= 1.0 - threshold
                } else {
                    lum >= threshold
                };
                if qualifies {
                    found = Some(sp);
                    break;
                }
            }
            if let Some(p) = found {
                *slot = p;
            }
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("pixel_melt size")
}

// ============================================================================
// 11. Droste Spiral (conformal log-polar recursion)
// ============================================================================

pub fn droste(
    surface: &Surface,
    inner_radius: f32,
    outer_radius: f32,
    strands: i32,
    zoom: f32,
    twist: f32,
    amount: f32,
) -> Surface {
    let (inner_r, outer_r, strands, zoom, twist, amount) =
        sanitize_droste(inner_radius, outer_radius, strands, zoom, twist, amount);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let wf = w as f32;
    let hf = h as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let half_min = (cx.min(cy)).max(1.0);
    let log_ratio = (outer_r / inner_r).ln().max(0.05);
    let alpha = ((strands as f32) * log_ratio / TAU).atan() * twist;
    let (sin_a, cos_a) = alpha.sin_cos();
    let scale_f = cos_a.abs().max(0.15);
    let src = surface.pixels();
    let mut out = src.to_vec();

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let ny = (y as f32 - cy) / half_min;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let orig = src[y * w + x];
            let nx = (x as f32 - cx) / half_min;
            let r = nx.hypot(ny).max(1e-5);
            let theta = ny.atan2(nx);
            let lr = r.ln();

            // Conformal complex rotation in log-polar plane.
            let mut u = (lr * cos_a - theta * sin_a) / scale_f + zoom * log_ratio;
            let v = (lr * sin_a + theta * cos_a) / scale_f;

            u = u.rem_euclid(log_ratio) + inner_r.ln();
            let sr = u.exp();
            let sx = cx + sr * v.cos() * half_min;
            let sy = cy + sr * v.sin() * half_min;
            let sampled = sample_bilinear_rgba(src, w, h, sx, sy);
            *slot = lerp_rgba(orig, sampled, amount);
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("droste size")
}

// ============================================================================
// 12. Rolling Shutter / Skew-Wave
// ============================================================================

pub fn rolling_shutter(
    surface: &Surface,
    skew: f32,
    wobble: f32,
    frequency: f32,
    phase: f32,
    vertical: bool,
    wrap: bool,
) -> Surface {
    let (skew, wobble, frequency, phase) =
        sanitize_rolling_shutter(skew, wobble, frequency, phase);
    if surface.is_empty() || (skew.abs() <= 0.001 && wobble <= 0.001) {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let wf = w as f32;
    let hf = h as f32;
    let src = surface.pixels();
    let mut out = src.to_vec();

    par_rows_mut(&mut out, w, h, |y, row_out| {
        for (x, slot) in row_out.iter_mut().enumerate() {
            let (t, span) = if vertical {
                (x as f32 / wf.max(1.0), hf)
            } else {
                (y as f32 / hf.max(1.0), wf)
            };
            let lin = (t - 0.5) * skew * span * 0.6;
            let wob = ((t * frequency * TAU + phase).sin()
                + 0.35 * (t * frequency * 2.35 * TAU + phase * 1.7).sin())
                * wobble
                * span
                * 0.12;
            let delta = lin + wob;
            let (mut sx, mut sy) = if vertical {
                (x as f32, y as f32 + delta)
            } else {
                (x as f32 + delta, y as f32)
            };
            if wrap {
                sx = sx.rem_euclid(wf.max(1.0));
                sy = sy.rem_euclid(hf.max(1.0));
            }
            *slot = sample_bilinear_rgba(src, w, h, sx, sy);
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("rolling_shutter size")
}

// ============================================================================
// 13. Riemersma Dither (Hilbert space-filling curve error diffusion)
// ============================================================================

#[inline]
fn hilbert_d2xy(n: usize, mut d: usize) -> (usize, usize) {
    let mut x = 0usize;
    let mut y = 0usize;
    let mut s = 1usize;
    while s < n {
        let rx = 1 & (d / 2);
        let ry = 1 & (d ^ rx);
        if ry == 0 {
            if rx == 1 {
                x = s - 1 - x;
                y = s - 1 - y;
            }
            std::mem::swap(&mut x, &mut y);
        }
        x += s * rx;
        y += s * ry;
        d /= 4;
        s *= 2;
    }
    (x, y)
}

pub fn riemersma_dither(
    surface: &Surface,
    levels: u32,
    queue_size: u32,
    decay: f32,
    color: bool,
    amount: f32,
) -> Surface {
    let (levels, queue_size, decay, amount) =
        sanitize_riemersma(levels, queue_size, decay, amount);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let n = w.max(h).next_power_of_two().max(1);
    let qlen = queue_size as usize;
    let ratio = decay.powf(1.0 / (qlen.saturating_sub(1).max(1) as f32));
    let mut weights = vec![0.0_f32; qlen];
    let mut wsum = 0.0_f32;
    for (i, slot) in weights.iter_mut().enumerate() {
        // weights[0] = newest error, weights[qlen-1] = oldest error.
        let wt = ratio.powi(i as i32);
        *slot = wt;
        wsum += wt;
    }
    if wsum > 1e-6 {
        for wt in &mut weights {
            *wt /= wsum;
        }
    }

    let src = surface.pixels();
    let mut out = src.to_vec();
    let mut err_r = vec![0.0_f32; qlen];
    let mut err_g = vec![0.0_f32; qlen];
    let mut err_b = vec![0.0_f32; qlen];
    let mut head = 0usize;

    let total = n * n;
    for d in 0..total {
        let (x, y) = hilbert_d2xy(n, d);
        if x >= w || y >= h {
            continue;
        }
        let idx = y * w + x;
        let p = src[idx];

        let mut dr = 0.0_f32;
        let mut dg = 0.0_f32;
        let mut db = 0.0_f32;
        for (i, &wt) in weights.iter().enumerate() {
            let qi = (head + qlen - i) % qlen;
            dr += err_r[qi] * wt;
            if color {
                dg += err_g[qi] * wt;
                db += err_b[qi] * wt;
            }
        }

        head = (head + 1) % qlen;
        if color {
            let rf = (p.r as f32 / 255.0 + dr).clamp(0.0, 1.0);
            let gf = (p.g as f32 / 255.0 + dg).clamp(0.0, 1.0);
            let bf = (p.b as f32 / 255.0 + db).clamp(0.0, 1.0);
            let qr = quantize_unit(rf, levels);
            let qg = quantize_unit(gf, levels);
            let qb = quantize_unit(bf, levels);
            err_r[head] = rf - qr;
            err_g[head] = gf - qg;
            err_b[head] = bf - qb;
            out[idx] = lerp_rgb_keep_alpha(p, to_u8(qr), to_u8(qg), to_u8(qb), amount);
        } else {
            let lum = (luma_f32(p) + dr).clamp(0.0, 1.0);
            let ql = quantize_unit(lum, levels);
            err_r[head] = lum - ql;
            let v = to_u8(ql);
            out[idx] = lerp_rgb_keep_alpha(p, v, v, v, amount);
        }
    }

    Surface::from_pixels(surface.width(), surface.height(), out).expect("riemersma_dither size")
}

// ============================================================================
// 14. Clustered-Dot / CMYK-Screen Dither
// ============================================================================

const CLUSTER_4X4: [f32; 16] = [
    12.0, 5.0, 6.0, 13.0, 4.0, 0.0, 1.0, 7.0, 11.0, 3.0, 2.0, 8.0, 15.0, 10.0, 9.0, 14.0,
];

const CLUSTER_8X8: [f32; 64] = [
    24.0, 10.0, 12.0, 26.0, 35.0, 47.0, 49.0, 37.0, 8.0, 0.0, 2.0, 14.0, 45.0, 59.0, 61.0, 51.0,
    22.0, 6.0, 4.0, 16.0, 43.0, 57.0, 63.0, 53.0, 30.0, 20.0, 18.0, 28.0, 33.0, 41.0, 55.0, 39.0,
    34.0, 46.0, 48.0, 36.0, 25.0, 11.0, 13.0, 27.0, 44.0, 58.0, 60.0, 50.0, 9.0, 1.0, 3.0, 15.0,
    42.0, 56.0, 62.0, 52.0, 23.0, 7.0, 5.0, 17.0, 32.0, 40.0, 54.0, 38.0, 31.0, 21.0, 19.0, 29.0,
];

#[inline]
fn sample_cluster_threshold(x: f32, y: f32, angle_rad: f32, scale: f32, use_8x8: bool) -> f32 {
    let (sa, ca) = angle_rad.sin_cos();
    let u = (x * ca - y * sa) / scale;
    let v = (x * sa + y * ca) / scale;
    if use_8x8 {
        let mx = (u.floor() as i32).rem_euclid(8) as usize;
        let my = (v.floor() as i32).rem_euclid(8) as usize;
        (CLUSTER_8X8[my * 8 + mx] + 0.5) / 64.0
    } else {
        let mx = (u.floor() as i32).rem_euclid(4) as usize;
        let my = (v.floor() as i32).rem_euclid(4) as usize;
        (CLUSTER_4X4[my * 4 + mx] + 0.5) / 16.0
    }
}

pub fn clustered_dot(
    surface: &Surface,
    mode: u32,
    scale: u32,
    angle_deg: f32,
    misregister: f32,
    amount: f32,
) -> Surface {
    let (mode, scale, angle_deg, misregister, amount) =
        sanitize_clustered_dot(mode, scale, angle_deg, misregister, amount);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let sf = scale as f32;
    let base_rad = angle_deg.to_radians();
    let off = misregister * sf * 4.0;
    let src = surface.pixels();
    let mut out = src.to_vec();

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let yf = y as f32;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f32;
            let orig = src[y * w + x];
            let (r, g, b) = match mode {
                0 | 1 => {
                    let t = sample_cluster_threshold(xf, yf, base_rad, sf, mode == 1);
                    let v = if luma_f32(orig) >= t { 255u8 } else { 0u8 };
                    (v, v, v)
                }
                // 2: CMYK halftone plate screening with optional risograph misregistration.
                2 => {
                    let rf = orig.r as f32 / 255.0;
                    let gf = orig.g as f32 / 255.0;
                    let bf = orig.b as f32 / 255.0;
                    let k = 1.0 - rf.max(gf).max(bf);
                    let denom = (1.0 - k).max(1e-4);
                    let c = (1.0 - rf - k) / denom;
                    let m = (1.0 - gf - k) / denom;
                    let yv = (1.0 - bf - k) / denom;

                    let tc = sample_cluster_threshold(xf - off, yf, base_rad + 15.0_f32.to_radians(), sf, true);
                    let tm = sample_cluster_threshold(xf + off, yf - off * 0.5, base_rad + 75.0_f32.to_radians(), sf, true);
                    let ty = sample_cluster_threshold(xf, yf + off, base_rad, sf, true);
                    let tk = sample_cluster_threshold(xf, yf, base_rad + 45.0_f32.to_radians(), sf, true);

                    let cc = if c > tc { 1.0 } else { 0.0 };
                    let cm = if m > tm { 1.0 } else { 0.0 };
                    let cy = if yv > ty { 1.0 } else { 0.0 };
                    let ck = if k > tk { 1.0 } else { 0.0 };
                    let inv_k = 1.0 - ck;
                    (
                        to_u8((1.0 - cc) * inv_k),
                        to_u8((1.0 - cm) * inv_k),
                        to_u8((1.0 - cy) * inv_k),
                    )
                }
                // 3: RGB Glitch Screen (offset angled screens per RGB channel).
                _ => {
                    let tr = sample_cluster_threshold(xf - off, yf, base_rad + 15.0_f32.to_radians(), sf, false);
                    let tg = sample_cluster_threshold(xf, yf + off * 0.5, base_rad + 45.0_f32.to_radians(), sf, false);
                    let tb = sample_cluster_threshold(xf + off, yf, base_rad + 75.0_f32.to_radians(), sf, false);
                    (
                        if orig.r as f32 / 255.0 >= tr { 255 } else { 0 },
                        if orig.g as f32 / 255.0 >= tg { 255 } else { 0 },
                        if orig.b as f32 / 255.0 >= tb { 255 } else { 0 },
                    )
                }
            };
            *slot = lerp_rgb_keep_alpha(orig, r, g, b, amount);
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("clustered_dot size")
}

// ============================================================================
// 15. Line / Wave Modulation Dither
// ============================================================================

#[inline]
fn eval_line_mod(
    xf: f32,
    yf: f32,
    cx: f32,
    cy: f32,
    dark: f32,
    style: u32,
    spacing: f32,
    sa: f32,
    ca: f32,
) -> f32 {
    let u = xf * ca - yf * sa;
    let v = xf * sa + yf * ca;
    let d = dark.clamp(0.0, 1.0);
    match style {
        // 0: Width Lines (engraved variable-thickness lines)
        0 => {
            let phase = (v / spacing).rem_euclid(1.0) - 0.5;
            if phase.abs() < d * 0.48 { 0.0 } else { 1.0 }
        }
        // 1: Wave Frequency (Playdate / oscilloscope FM wave lines)
        1 => {
            let band = (v / spacing).rem_euclid(1.0) - 0.5;
            let freq = 0.08 + d * 0.38;
            let amp = d * 0.42;
            let wave = (u * freq * TAU).sin() * amp;
            let dist = (band - wave).abs();
            let thick = 0.08 + d * 0.14;
            if dist < thick { 0.0 } else { 1.0 }
        }
        // 2: Crosshatch (two orthogonal screens activated by darkness thresholds)
        2 => {
            let p1 = (v / spacing).rem_euclid(1.0) - 0.5;
            let p2 = (u / spacing).rem_euclid(1.0) - 0.5;
            let h1 = d > 0.15 && p1.abs() < (d - 0.1) * 0.42;
            let h2 = d > 0.48 && p2.abs() < (d - 0.4) * 0.42;
            if h1 || h2 { 0.0 } else { 1.0 }
        }
        // 3: Concentric Rings
        _ => {
            let r = (xf - cx).hypot(yf - cy);
            let ring = (r / spacing).rem_euclid(1.0) - 0.5;
            if ring.abs() < d * 0.48 { 0.0 } else { 1.0 }
        }
    }
}

pub fn line_mod_dither(
    surface: &Surface,
    style: u32,
    spacing: u32,
    angle_deg: f32,
    contrast: f32,
    color: bool,
    amount: f32,
) -> Surface {
    let (style, spacing, angle_deg, contrast, amount) =
        sanitize_line_mod(style, spacing, angle_deg, contrast, amount);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let sp = spacing as f32;
    let (sa, ca) = angle_deg.to_radians().sin_cos();
    let src = surface.pixels();
    let mut out = src.to_vec();

    let shape = |lum: f32| -> f32 {
        let c = ((lum - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        1.0 - c
    };

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let yf = y as f32;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f32;
            let orig = src[y * w + x];
            let (r, g, b) = if color {
                let rv = eval_line_mod(xf, yf, cx, cy, shape(orig.r as f32 / 255.0), style, sp, sa, ca);
                let gv = eval_line_mod(xf, yf, cx, cy, shape(orig.g as f32 / 255.0), style, sp, sa, ca);
                let bv = eval_line_mod(xf, yf, cx, cy, shape(orig.b as f32 / 255.0), style, sp, sa, ca);
                (to_u8(rv), to_u8(gv), to_u8(bv))
            } else {
                let v = to_u8(eval_line_mod(xf, yf, cx, cy, shape(luma_f32(orig)), style, sp, sa, ca));
                (v, v, v)
            };
            *slot = lerp_rgb_keep_alpha(orig, r, g, b, amount);
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("line_mod_dither size")
}

// ============================================================================
// 16. Glitch Dither (PC-98 / PS1 style jittered Bayer + bitplane drop)
// ============================================================================

const BAYER_8X8: [f32; 64] = [
    0.0, 32.0, 8.0, 40.0, 2.0, 34.0, 10.0, 42.0, 48.0, 16.0, 56.0, 24.0, 50.0, 18.0, 58.0, 26.0,
    12.0, 44.0, 4.0, 36.0, 14.0, 46.0, 6.0, 38.0, 60.0, 28.0, 52.0, 20.0, 62.0, 30.0, 54.0, 22.0,
    3.0, 35.0, 11.0, 43.0, 1.0, 33.0, 9.0, 41.0, 51.0, 19.0, 59.0, 27.0, 49.0, 17.0, 57.0, 25.0,
    15.0, 47.0, 7.0, 39.0, 13.0, 45.0, 5.0, 37.0, 63.0, 31.0, 55.0, 23.0, 61.0, 29.0, 53.0, 21.0,
];

pub fn glitch_dither(
    surface: &Surface,
    levels: u32,
    block_jitter: f32,
    channel_offset: i32,
    bitplane_drop: u32,
    amount: f32,
    seed: u32,
) -> Surface {
    let (levels, block_jitter, channel_offset, bitplane_drop, amount) =
        sanitize_glitch_dither(levels, block_jitter, channel_offset, bitplane_drop, amount);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let spread = 1.0 / (levels.max(2) - 1) as f32;
    let bit_mask = match bitplane_drop {
        0 => 0xffu8,
        1 => 0xfdu8,
        2 => 0xf9u8,
        _ => 0xf1u8,
    };

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let by = (y / 8) as u32;
        let line_jit = if hash_f32(0, y as u32, seed) < block_jitter * 0.45 {
            ((hash_f32(1, y as u32, seed) - 0.5) * 14.0 * block_jitter).round() as i32
        } else {
            0
        };
        for (x, slot) in row_out.iter_mut().enumerate() {
            let bx = (x / 8) as u32;
            let orig = src[y * w + x];
            let bj = hash2_u32(bx, by, seed);
            let jx = if block_jitter > 0.001 {
                ((bj & 7) as f32 * block_jitter).round() as usize
            } else {
                0
            };
            let jy = if block_jitter > 0.001 {
                (((bj >> 3) & 7) as f32 * block_jitter).round() as usize
            } else {
                0
            };
            let t = (BAYER_8X8[((y + jy) & 7) * 8 + ((x + jx) & 7)] + 0.5) / 64.0 - 0.5;

            let pr = sample_nearest_rgba(src, w, h, x as i32 - channel_offset + line_jit, y as i32);
            let pg = sample_nearest_rgba(src, w, h, x as i32 + line_jit / 2, y as i32);
            let pb = sample_nearest_rgba(src, w, h, x as i32 + channel_offset + line_jit, y as i32);

            let quant = |c: u8, bias: f32| -> u8 {
                let v = (c as f32 / 255.0 + bias * spread * 1.15).clamp(0.0, 1.0);
                let mut q = to_u8(quantize_unit(v, levels));
                if bitplane_drop > 0 {
                    q &= bit_mask;
                }
                q
            };
            let qr = quant(pr.r, t);
            let qg = quant(pg.g, t * 0.92);
            let qb = quant(pb.b, -t * 0.85);
            *slot = lerp_rgb_keep_alpha(orig, qr, qg, qb, amount);
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("glitch_dither size")
}

// ============================================================================
// 17. Error Diffusion Dither (JJN / Stucki / Sierra Lite / Burkes)
// ============================================================================

pub fn error_diffuse_dither(
    surface: &Surface,
    kernel: u32,
    levels: u32,
    serpentine: bool,
    color: bool,
    amount: f32,
) -> Surface {
    let (kernel, levels, amount) = sanitize_error_diffuse(kernel, levels, amount);
    if surface.is_empty() || amount <= 0.001 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let src = surface.pixels();
    let mut out = src.to_vec();

    let (taps, denom): (&[(i32, usize, f32)], f32) = match kernel {
        // 0: Jarvis-Judice-Ninke
        0 => (
            &[
                (1, 0, 7.0),
                (2, 0, 5.0),
                (-2, 1, 3.0),
                (-1, 1, 5.0),
                (0, 1, 7.0),
                (1, 1, 5.0),
                (2, 1, 3.0),
                (-2, 2, 1.0),
                (-1, 2, 3.0),
                (0, 2, 5.0),
                (1, 2, 3.0),
                (2, 2, 1.0),
            ],
            48.0,
        ),
        // 1: Stucki
        1 => (
            &[
                (1, 0, 8.0),
                (2, 0, 4.0),
                (-2, 1, 2.0),
                (-1, 1, 4.0),
                (0, 1, 8.0),
                (1, 1, 4.0),
                (2, 1, 2.0),
                (-2, 2, 1.0),
                (-1, 2, 2.0),
                (0, 2, 4.0),
                (1, 2, 2.0),
                (2, 2, 1.0),
            ],
            42.0,
        ),
        // 2: Sierra Lite
        2 => (&[(1, 0, 2.0), (-1, 1, 1.0), (0, 1, 1.0)], 4.0),
        // 3: Burkes
        _ => (
            &[
                (1, 0, 8.0),
                (2, 0, 4.0),
                (-2, 1, 2.0),
                (-1, 1, 4.0),
                (0, 1, 8.0),
                (1, 1, 4.0),
                (2, 1, 2.0),
            ],
            32.0,
        ),
    };

    let channels = if color { 3usize } else { 1usize };
    let stride = w + 4;
    let mut rows = [
        vec![0.0_f32; stride * channels],
        vec![0.0_f32; stride * channels],
        vec![0.0_f32; stride * channels],
    ];

    for y in 0..h {
        let rev = serpentine && (y & 1) == 1;
        let dir: i32 = if rev { -1 } else { 1 };
        let row_off = y * w;

        for step in 0..w {
            let x = if rev { w - 1 - step } else { step };
            let bx = x + 2;
            let idx = row_off + x;
            let p = src[idx];

            if color {
                let b0 = bx * 3;
                let rf = (p.r as f32 / 255.0 + rows[0][b0]).clamp(0.0, 1.0);
                let gf = (p.g as f32 / 255.0 + rows[0][b0 + 1]).clamp(0.0, 1.0);
                let bf = (p.b as f32 / 255.0 + rows[0][b0 + 2]).clamp(0.0, 1.0);
                let qr = quantize_unit(rf, levels);
                let qg = quantize_unit(gf, levels);
                let qb = quantize_unit(bf, levels);
                let er = (rf - qr) / denom;
                let eg = (gf - qg) / denom;
                let eb = (bf - qb) / denom;
                for &(dx, dy, wt) in taps {
                    let tx = (bx as i32 + dx * dir) as usize;
                    let tb = tx * 3;
                    rows[dy][tb] += er * wt;
                    rows[dy][tb + 1] += eg * wt;
                    rows[dy][tb + 2] += eb * wt;
                }
                out[idx] = lerp_rgb_keep_alpha(p, to_u8(qr), to_u8(qg), to_u8(qb), amount);
            } else {
                let lum = (luma_f32(p) + rows[0][bx]).clamp(0.0, 1.0);
                let ql = quantize_unit(lum, levels);
                let err = (lum - ql) / denom;
                for &(dx, dy, wt) in taps {
                    let tx = (bx as i32 + dx * dir) as usize;
                    rows[dy][tx] += err * wt;
                }
                let v = to_u8(ql);
                out[idx] = lerp_rgb_keep_alpha(p, v, v, v, amount);
            }
        }
        rows.rotate_left(1);
        rows[2].fill(0.0);
    }

    Surface::from_pixels(surface.width(), surface.height(), out).expect("error_diffuse_dither size")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_scene(w: u32, h: u32, alpha: u8) -> Surface {
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let checker = if ((x / 8) + (y / 8)) % 2 == 0 { 40 } else { 0 };
                let r = ((x * 255 / w.max(1)).saturating_add(checker)).min(255) as u8;
                let g = ((y * 255 / h.max(1)) ^ (checker * 2)).min(255) as u8;
                let b = (((x + y) * 180 / (w + h).max(1)).saturating_add(50)).min(255) as u8;
                let p = if x > w / 3 && x < (w * 2) / 3 && y > h / 3 && y < (h * 2) / 3 {
                    Rgba8::new(245, 220, 60, alpha)
                } else {
                    Rgba8::new(r, g, b, alpha)
                };
                pixels.push(p);
            }
        }
        Surface::from_pixels(w, h, pixels).expect("scene")
    }

    fn apply_all_17(s: &Surface) -> Vec<(&'static str, Surface)> {
        vec![
            (
                "databend",
                databend(
                    s,
                    DATABEND_DEFAULT_MODE,
                    DATABEND_DEFAULT_AMOUNT,
                    DATABEND_DEFAULT_CHUNK,
                    DATABEND_DEFAULT_CORRUPT_RATE,
                    DATABEND_DEFAULT_SEED,
                ),
            ),
            (
                "jpeg_crush",
                jpeg_crush(
                    s,
                    JPEG_CRUSH_DEFAULT_QUALITY,
                    JPEG_CRUSH_DEFAULT_CHROMA_SUB,
                    JPEG_CRUSH_DEFAULT_TABLE_CORRUPT,
                    JPEG_CRUSH_DEFAULT_PASSES,
                    JPEG_CRUSH_DEFAULT_SEED,
                ),
            ),
            (
                "datamosh",
                datamosh(
                    s,
                    DATAMOSH_DEFAULT_BLOCK,
                    DATAMOSH_DEFAULT_STRENGTH,
                    DATAMOSH_DEFAULT_MODE,
                    DATAMOSH_DEFAULT_ANGLE,
                    DATAMOSH_DEFAULT_ITERATIONS,
                    DATAMOSH_DEFAULT_SEED,
                ),
            ),
            (
                "slit_scan",
                slit_scan(
                    s,
                    SLIT_SCAN_DEFAULT_AXIS,
                    SLIT_SCAN_DEFAULT_POSITION,
                    SLIT_SCAN_DEFAULT_SIDE,
                    SLIT_SCAN_DEFAULT_WOBBLE,
                    SLIT_SCAN_DEFAULT_FREQ,
                    SLIT_SCAN_DEFAULT_AMOUNT,
                ),
            ),
            (
                "crt_phosphor",
                crt_phosphor(
                    s,
                    CRT_DEFAULT_MASK_TYPE,
                    CRT_DEFAULT_CURVATURE,
                    CRT_DEFAULT_SCANLINE,
                    CRT_DEFAULT_PHOSPHOR_SCALE,
                    CRT_DEFAULT_BLOOM,
                    CRT_DEFAULT_V_HOLD,
                    CRT_DEFAULT_AMOUNT,
                ),
            ),
            (
                "interlace_tear",
                interlace_tear(
                    s,
                    INTERLACE_DEFAULT_SHIFT,
                    INTERLACE_DEFAULT_FIELD_H,
                    INTERLACE_DEFAULT_CHROMA_OFFSET,
                    INTERLACE_DEFAULT_JITTER,
                    INTERLACE_DEFAULT_VERTICAL,
                    INTERLACE_DEFAULT_SEED,
                ),
            ),
            (
                "ntsc_phase",
                ntsc_phase(
                    s,
                    NTSC_DEFAULT_PHASE_SHIFT,
                    NTSC_DEFAULT_CROSSTALK,
                    NTSC_DEFAULT_CHROMA_BLUR,
                    NTSC_DEFAULT_LINE_JITTER,
                    NTSC_DEFAULT_AMOUNT,
                    NTSC_DEFAULT_SEED,
                ),
            ),
            (
                "domain_warp",
                domain_warp(
                    s,
                    DOMAIN_WARP_DEFAULT_STRENGTH,
                    DOMAIN_WARP_DEFAULT_SCALE,
                    DOMAIN_WARP_DEFAULT_OCTAVES,
                    DOMAIN_WARP_DEFAULT_DEPTH,
                    DOMAIN_WARP_DEFAULT_CURL,
                    DOMAIN_WARP_DEFAULT_SEED,
                ),
            ),
            (
                "shatter_glass",
                shatter_glass(
                    s,
                    SHATTER_DEFAULT_CELL,
                    SHATTER_DEFAULT_SCATTER,
                    SHATTER_DEFAULT_ROTATION,
                    SHATTER_DEFAULT_REFRACTION,
                    SHATTER_DEFAULT_EDGE_HIGHLIGHT,
                    SHATTER_DEFAULT_SEED,
                ),
            ),
            (
                "pixel_melt",
                pixel_melt(
                    s,
                    PIXEL_MELT_DEFAULT_AMOUNT,
                    PIXEL_MELT_DEFAULT_THRESHOLD,
                    PIXEL_MELT_DEFAULT_COL_WIDTH,
                    PIXEL_MELT_DEFAULT_ANGLE,
                    PIXEL_MELT_DEFAULT_MELT_DARK,
                    PIXEL_MELT_DEFAULT_SEED,
                ),
            ),
            (
                "droste",
                droste(
                    s,
                    DROSTE_DEFAULT_INNER,
                    DROSTE_DEFAULT_OUTER,
                    DROSTE_DEFAULT_STRANDS,
                    DROSTE_DEFAULT_ZOOM,
                    DROSTE_DEFAULT_TWIST,
                    DROSTE_DEFAULT_AMOUNT,
                ),
            ),
            (
                "rolling_shutter",
                rolling_shutter(
                    s,
                    ROLLING_SHUTTER_DEFAULT_SKEW,
                    ROLLING_SHUTTER_DEFAULT_WOBBLE,
                    ROLLING_SHUTTER_DEFAULT_FREQ,
                    ROLLING_SHUTTER_DEFAULT_PHASE,
                    ROLLING_SHUTTER_DEFAULT_VERTICAL,
                    ROLLING_SHUTTER_DEFAULT_WRAP,
                ),
            ),
            (
                "riemersma_dither",
                riemersma_dither(
                    s,
                    RIEMERSMA_DEFAULT_LEVELS,
                    RIEMERSMA_DEFAULT_QUEUE,
                    RIEMERSMA_DEFAULT_DECAY,
                    RIEMERSMA_DEFAULT_COLOR,
                    RIEMERSMA_DEFAULT_AMOUNT,
                ),
            ),
            (
                "clustered_dot",
                clustered_dot(
                    s,
                    CLUSTERED_DEFAULT_MODE,
                    CLUSTERED_DEFAULT_SCALE,
                    CLUSTERED_DEFAULT_ANGLE,
                    CLUSTERED_DEFAULT_MISREGISTER,
                    CLUSTERED_DEFAULT_AMOUNT,
                ),
            ),
            (
                "line_mod_dither",
                line_mod_dither(
                    s,
                    LINE_MOD_DEFAULT_STYLE,
                    LINE_MOD_DEFAULT_SPACING,
                    LINE_MOD_DEFAULT_ANGLE,
                    LINE_MOD_DEFAULT_CONTRAST,
                    LINE_MOD_DEFAULT_COLOR,
                    LINE_MOD_DEFAULT_AMOUNT,
                ),
            ),
            (
                "glitch_dither",
                glitch_dither(
                    s,
                    GLITCH_DITHER_DEFAULT_LEVELS,
                    GLITCH_DITHER_DEFAULT_BLOCK_JITTER,
                    GLITCH_DITHER_DEFAULT_CHANNEL_OFFSET,
                    GLITCH_DITHER_DEFAULT_BITPLANE_DROP,
                    GLITCH_DITHER_DEFAULT_AMOUNT,
                    GLITCH_DITHER_DEFAULT_SEED,
                ),
            ),
            (
                "error_diffuse_dither",
                error_diffuse_dither(
                    s,
                    ERROR_DIFFUSE_DEFAULT_KERNEL,
                    ERROR_DIFFUSE_DEFAULT_LEVELS,
                    ERROR_DIFFUSE_DEFAULT_SERPENTINE,
                    ERROR_DIFFUSE_DEFAULT_COLOR,
                    ERROR_DIFFUSE_DEFAULT_AMOUNT,
                ),
            ),
        ]
    }

    #[test]
    fn empty_and_one_pixel_surfaces_do_not_panic() {
        let empty = Surface::new(0, 0, Rgba8::BLACK);
        for (name, out) in apply_all_17(&empty) {
            assert!(out.is_empty(), "{name} should return empty for 0x0");
        }
        let one = Surface::new(1, 1, Rgba8::new(120, 80, 200, 177));
        for (name, out) in apply_all_17(&one) {
            assert_eq!(out.width(), 1, "{name} width");
            assert_eq!(out.height(), 1, "{name} height");
        }
    }

    #[test]
    fn identities_return_exact_clone() {
        let s = synthetic_scene(32, 32, 200);
        let px = s.pixels();
        assert_eq!(databend(&s, 0, 0.0, 32, 0.5, 1).pixels(), px);
        assert_eq!(jpeg_crush(&s, 100, 0, 0.0, 1, 1).pixels(), px);
        assert_eq!(datamosh(&s, 16, 0.0, 0, 0.0, 3, 1).pixels(), px);
        assert_eq!(slit_scan(&s, 0, 0.5, 0, 0.2, 4.0, 0.0).pixels(), px);
        assert_eq!(crt_phosphor(&s, 0, 0.3, 0.4, 2, 0.3, 0.0, 0.0).pixels(), px);
        assert_eq!(interlace_tear(&s, 0, 1, 0.5, 0.0, false, 1).pixels(), px);
        assert_eq!(ntsc_phase(&s, 45.0, 0.5, 4, 0.3, 0.0, 1).pixels(), px);
        assert_eq!(domain_warp(&s, 0.0, 4.0, 3, 2, true, 1).pixels(), px);
        assert_eq!(shatter_glass(&s, 32, 0.0, 0.0, 0.0, 0.0, 1).pixels(), px);
        assert_eq!(pixel_melt(&s, 0.0, 0.3, 3, 90.0, false, 1).pixels(), px);
        assert_eq!(droste(&s, 0.25, 0.9, 1, 0.0, 1.0, 0.0).pixels(), px);
        assert_eq!(rolling_shutter(&s, 0.0, 0.0, 4.0, 0.0, false, false).pixels(), px);
        assert_eq!(riemersma_dither(&s, 2, 16, 0.125, false, 0.0).pixels(), px);
        assert_eq!(clustered_dot(&s, 2, 2, 15.0, 0.2, 0.0).pixels(), px);
        assert_eq!(line_mod_dither(&s, 1, 6, 0.0, 1.2, false, 0.0).pixels(), px);
        assert_eq!(glitch_dither(&s, 3, 0.5, 4, 1, 0.0, 1).pixels(), px);
        assert_eq!(error_diffuse_dither(&s, 0, 2, true, false, 0.0).pixels(), px);
    }

    #[test]
    fn all_17_effects_modify_synthetic_scene_and_preserve_uniform_alpha() {
        let s = synthetic_scene(64, 64, 210);
        for (name, out) in apply_all_17(&s) {
            assert_eq!(out.width(), 64, "{name} width");
            assert_eq!(out.height(), 64, "{name} height");
            assert!(
                out.pixels().iter().all(|p| p.a == 210),
                "{name} did not preserve uniform alpha"
            );
            assert_ne!(out.pixels(), s.pixels(), "{name} produced no visible change");
        }
    }

    #[test]
    fn spatial_effects_carry_alpha_onto_transparent_canvas() {
        let w = 96u32;
        let h = 96u32;
        let mut pixels = vec![Rgba8::new(0, 0, 0, 0); (w * h) as usize];
        for y in 28..68 {
            for x in 28..68 {
                pixels[(y * w + x) as usize] = Rgba8::new(240, 180, 90, 255);
            }
        }
        let s = Surface::from_pixels(w, h, pixels).expect("transparent scene");
        let outside_alpha = |out: &Surface| -> usize {
            let mut hits = 0usize;
            for y in 0..h {
                for x in 0..w {
                    if !(28..68).contains(&x) || !(28..68).contains(&y) {
                        if out.pixels()[(y * w + x) as usize].a > 0 {
                            hits += 1;
                        }
                    }
                }
            }
            hits
        };
        assert!(outside_alpha(&domain_warp(&s, 36.0, 4.0, 3, 2, true, 1)) > 20);
        assert!(outside_alpha(&shatter_glass(&s, 20, 0.75, 0.3, 0.4, 0.3, 1)) > 20);
        assert!(outside_alpha(&pixel_melt(&s, 0.65, 0.25, 3, 90.0, false, 1)) > 20);
        assert!(outside_alpha(&datamosh(&s, 12, 0.85, 1, 35.0, 6, 1)) > 20);
    }
}
