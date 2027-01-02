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

use crate::parallel::{par_chunks_mut, par_rows_mut};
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

/// Evaluates cubic-Hermite value noise and its exact analytical partial derivatives.
#[inline]
fn value_noise_2d_grad(x: f32, y: f32, seed: u32) -> (f32, f32, f32) {
    let xi = x.floor();
    let yi = y.floor();
    let fx = x - xi;
    let fy = y - yi;
    let u = fx * fx * (3.0 - 2.0 * fx);
    let v = fy * fy * (3.0 - 2.0 * fy);
    let du = 6.0 * fx * (1.0 - fx);
    let dv = 6.0 * fy * (1.0 - fy);
    let ix = xi as i32 as u32;
    let iy = yi as i32 as u32;
    let a = hash_f32(ix, iy, seed);
    let b = hash_f32(ix.wrapping_add(1), iy, seed);
    let c = hash_f32(ix, iy.wrapping_add(1), seed);
    let d = hash_f32(ix.wrapping_add(1), iy.wrapping_add(1), seed);
    let ab = b - a;
    let ac = c - a;
    let k = a - b - c + d;
    let val = (a + ab * u + ac * v + k * u * v) * 2.0 - 1.0;
    let df_dx = 2.0 * du * (ab + k * v);
    let df_dy = 2.0 * dv * (ac + k * u);
    (val, df_dx, df_dy)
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

/// Evaluates rotated multi-octave fBM and its exact analytical gradient `(val, df_dx, df_dy)`
/// by propagating the 2×2 octave-rotation Jacobian across octaves.
fn fbm_2d_grad(mut x: f32, mut y: f32, octaves: u32, seed: u32) -> (f32, f32, f32) {
    let mut sum = 0.0_f32;
    let mut dsum_x = 0.0_f32;
    let mut dsum_y = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut norm = 0.0_f32;
    // Jacobian J of current octave coordinates (x, y) w.r.t. input coordinates.
    let (mut j00, mut j01, mut j10, mut j11) = (1.0_f32, 0.0_f32, 0.0_f32, 1.0_f32);
    for oct in 0..octaves {
        let (v, gx, gy) =
            value_noise_2d_grad(x, y, seed.wrapping_add(oct.wrapping_mul(0x9e37_79b9)));
        sum += v * amp;
        // Chain rule: grad_input = J^T * [gx, gy]
        dsum_x += (gx * j00 + gy * j10) * amp;
        dsum_y += (gx * j01 + gy * j11) * amp;
        norm += amp;
        let nx = x * 1.62 - y * 1.18 + 11.3;
        let ny = x * 1.18 + y * 1.62 - 7.1;
        x = nx;
        y = ny;
        let nj00 = 1.62 * j00 - 1.18 * j10;
        let nj01 = 1.62 * j01 - 1.18 * j11;
        let nj10 = 1.18 * j00 + 1.62 * j10;
        let nj11 = 1.18 * j01 + 1.62 * j11;
        j00 = nj00;
        j01 = nj01;
        j10 = nj10;
        j11 = nj11;
        amp *= 0.5;
    }
    if norm > 1e-6 {
        let inv = 1.0 / norm;
        (sum * inv, dsum_x * inv, dsum_y * inv)
    } else {
        (0.0, 0.0, 0.0)
    }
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
fn quantize_unit_fast(v: f32, max_idx: f32, inv_max_idx: f32) -> f32 {
    (v.clamp(0.0, 1.0) * max_idx).round() * inv_max_idx
}

#[inline]
fn rgb_byte(pixels: &[Rgba8], byte_idx: usize) -> u8 {
    let p = pixels[byte_idx / 3];
    match byte_idx % 3 {
        0 => p.r,
        1 => p.g,
        _ => p.b,
    }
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
    let byte_len_i = byte_len as isize;
    let chunk = (chunk_size as usize).max(4);
    let mut out = src.to_vec();
    let full_amount = amount >= 0.999;

    match mode {
        // 0: Byte Shift — inserts/shifts raw bytes causing authentic RGB swaps & sync drift.
        0 => {
            let num_chunks = byte_len.div_ceil(chunk);
            let mut chunk_offsets = Vec::with_capacity(num_chunks);
            let mut offset: isize = 0;
            for c in 0..num_chunks {
                let r = hash_f32(c as u32, 0, seed);
                if r < corrupt_rate * 0.65 {
                    let delta = ((hash_f32(c as u32, 1, seed) - 0.5) * 2.0 * (chunk as f32 * 0.75))
                        .round() as isize;
                    // Deliberately allow non-multiple-of-3 shifts for true channel swapping.
                    offset = (offset + delta).clamp(-(chunk as isize * 6), chunk as isize * 6);
                }
                chunk_offsets.push(offset);
            }
            par_rows_mut(&mut out, w, h, |y, row_out| {
                let row_px = y * w;
                let row_byte = row_px * 3;
                for (x, dst) in row_out.iter_mut().enumerate() {
                    let base = row_byte + x * 3;
                    let off0 = chunk_offsets[base / chunk];
                    let off1 = chunk_offsets[(base + 1) / chunk];
                    let off2 = chunk_offsets[(base + 2) / chunk];
                    let r = rgb_byte(src, (base as isize + off0).rem_euclid(byte_len_i) as usize);
                    let g =
                        rgb_byte(src, (base as isize + 1 + off1).rem_euclid(byte_len_i) as usize);
                    let b =
                        rgb_byte(src, (base as isize + 2 + off2).rem_euclid(byte_len_i) as usize);
                    let orig = src[row_px + x];
                    *dst = if full_amount {
                        Rgba8::new(r, g, b, orig.a)
                    } else {
                        lerp_rgb_keep_alpha(orig, r, g, b, amount)
                    };
                }
            });
        }
        // 1: Bit Flip — XOR runs & inverted bitplanes across raw chunks.
        1 => {
            par_rows_mut(&mut out, w, h, |y, row_out| {
                let row_px = y * w;
                let row_byte = row_px * 3;
                let xor_byte = |idx: usize, val: u8| -> u8 {
                    let c = idx / chunk;
                    if hash_f32(c as u32, 2, seed) >= corrupt_rate {
                        return val;
                    }
                    let start = c * chunk;
                    let end = (start + chunk).min(byte_len);
                    let run_len = ((hash_f32(c as u32, 4, seed) * (end - start) as f32) as usize)
                        .max(1)
                        .min(end - start);
                    if idx < start + run_len {
                        let xor_mask = (hash2_u32(c as u32, 3, seed) & 0x7f) as u8 | 0x08;
                        val ^ xor_mask
                    } else {
                        val
                    }
                };
                for (x, dst) in row_out.iter_mut().enumerate() {
                    let base = row_byte + x * 3;
                    let orig = src[row_px + x];
                    let r = xor_byte(base, orig.r);
                    let g = xor_byte(base + 1, orig.g);
                    let b = xor_byte(base + 2, orig.b);
                    *dst = if full_amount {
                        Rgba8::new(r, g, b, orig.a)
                    } else {
                        lerp_rgb_keep_alpha(orig, r, g, b, amount)
                    };
                }
            });
        }
        // 2: Echo Reverb — Audacity-style wrapping byte feedback delay using an L1 ring buffer.
        2 => {
            let delay = (chunk * 3 + 1).min(byte_len.max(1));
            let feedback = (0.35 + corrupt_rate * 0.55).clamp(0.1, 0.9);
            let dry_gain = 1.0 - corrupt_rate * 0.35;
            let mut ring = vec![0.0_f32; delay];
            let mut ri = 0usize;
            let mut step = |dry_u8: u8| -> u8 {
                let wet = ring[ri];
                let mut mixed = dry_u8 as f32 * dry_gain + wet * feedback;
                if mixed >= 256.0 {
                    mixed -= (mixed * (1.0 / 256.0)).floor() * 256.0;
                } else if mixed < 0.0 {
                    mixed += ((-mixed) * (1.0 / 256.0)).ceil() * 256.0;
                }
                ring[ri] = mixed;
                ri += 1;
                if ri == delay {
                    ri = 0;
                }
                mixed as u8
            };
            for (dst, &orig) in out.iter_mut().zip(src.iter()) {
                let r = step(orig.r);
                let g = step(orig.g);
                let b = step(orig.b);
                *dst = if full_amount {
                    Rgba8::new(r, g, b, orig.a)
                } else {
                    lerp_rgb_keep_alpha(orig, r, g, b, amount)
                };
            }
        }
        // 3: Phaser Crush — sinusoidal phase-modulated byte delay with exact integer indexing.
        3 => {
            let amp = (chunk as f32) * (0.5 + corrupt_rate * 2.5);
            let freq = TAU / ((chunk * 12).max(32) as f32);
            let phase0 = hash_f32(0, 7, seed) * TAU;
            let (step_s, step_c) = freq.sin_cos();
            let sample_byte = |i: usize, m: f32| -> u8 {
                let si = (i as isize - m.round() as isize).rem_euclid(byte_len_i) as usize;
                rgb_byte(src, si).wrapping_add(((m * 0.35) as u8) & 0x3f)
            };
            par_rows_mut(&mut out, w, h, |y, row_out| {
                let row_px = y * w;
                let row_byte = row_px * 3;
                let (mut s, mut c) = (row_byte as f32 * freq + phase0).sin_cos();
                for (x, dst) in row_out.iter_mut().enumerate() {
                    if x & 255 == 0 {
                        (s, c) = ((row_byte + x * 3) as f32 * freq + phase0).sin_cos();
                    }
                    let base = row_byte + x * 3;
                    let m0 = (s * 0.5 + 0.5) * amp;
                    let ns = s * step_c + c * step_s;
                    c = c * step_c - s * step_s;
                    s = ns;
                    let m1 = (s * 0.5 + 0.5) * amp;
                    let ns = s * step_c + c * step_s;
                    c = c * step_c - s * step_s;
                    s = ns;
                    let m2 = (s * 0.5 + 0.5) * amp;
                    let ns = s * step_c + c * step_s;
                    c = c * step_c - s * step_s;
                    s = ns;

                    let orig = src[row_px + x];
                    let r = sample_byte(base, m0);
                    let g = sample_byte(base + 1, m1);
                    let b = sample_byte(base + 2, m2);
                    *dst = if full_amount {
                        Rgba8::new(r, g, b, orig.a)
                    } else {
                        lerp_rgb_keep_alpha(orig, r, g, b, amount)
                    };
                }
            });
        }
        // 4: Row Sync Tear — per-row raw byte drift mimicking broken decoder line sync.
        _ => {
            let row_bytes = w * 3;
            let row_bytes_i = row_bytes as isize;
            let mut row_shifts = Vec::with_capacity(h);
            let mut row_shift: isize = 0;
            for y in 0..h {
                if hash_f32(0, y as u32, seed) < corrupt_rate * 0.45 {
                    let step =
                        ((hash_f32(1, y as u32, seed) - 0.5) * 2.0 * (chunk as f32)).round()
                            as isize;
                    row_shift = (row_shift + step).clamp(-(row_bytes_i / 2), row_bytes_i / 2);
                } else {
                    // Gently pull back toward 0 for authentic tearing bursts.
                    row_shift = (row_shift * 3) / 4;
                }
                row_shifts.push(row_shift);
            }
            par_rows_mut(&mut out, w, h, |y, row_out| {
                let row_px = y * w;
                let src_row = &src[row_px..row_px + w];
                let sh = row_shifts[y];
                for (x, dst) in row_out.iter_mut().enumerate() {
                    let bx = (x * 3) as isize;
                    let r = rgb_byte(src_row, (bx + sh).rem_euclid(row_bytes_i) as usize);
                    let g = rgb_byte(src_row, (bx + 1 + sh).rem_euclid(row_bytes_i) as usize);
                    let b = rgb_byte(src_row, (bx + 2 + sh).rem_euclid(row_bytes_i) as usize);
                    let orig = src_row[x];
                    *dst = if full_amount {
                        Rgba8::new(r, g, b, orig.a)
                    } else {
                        lerp_rgb_keep_alpha(orig, r, g, b, amount)
                    };
                }
            });
        }
    }

    Surface::from_pixels(surface.width(), surface.height(), out).expect("databend size")
}

// ============================================================================
// 2. JPEG Crush (fast orthonormal 8×8 DCT-II / IDCT-II + quant corruption)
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

// Exact orthonormal 8-point DCT-II / IDCT-II constants.
const DCT_INV_SQRT8: f32 = 0.353_553_38; // 1 / sqrt(8)
const DCT_C2: f32 = 0.461_939_75; // 0.5 * cos(pi/8)
const DCT_S2: f32 = 0.191_341_71; // 0.5 * sin(pi/8)
const DCT_A1: f32 = 0.490_392_63; // 0.5 * cos(1*pi/16)
const DCT_A3: f32 = 0.415_734_80; // 0.5 * cos(3*pi/16)
const DCT_A5: f32 = 0.277_785_12; // 0.5 * cos(5*pi/16)
const DCT_A7: f32 = 0.097_545_16; // 0.5 * cos(7*pi/16)

#[inline]
fn dct8_1d(x0: f32, x1: f32, x2: f32, x3: f32, x4: f32, x5: f32, x6: f32, x7: f32) -> [f32; 8] {
    let t0 = x0 + x7;
    let t7 = x0 - x7;
    let t1 = x1 + x6;
    let t6 = x1 - x6;
    let t2 = x2 + x5;
    let t5 = x2 - x5;
    let t3 = x3 + x4;
    let t4 = x3 - x4;

    let t10 = t0 + t3;
    let t13 = t0 - t3;
    let t11 = t1 + t2;
    let t12 = t1 - t2;

    [
        (t10 + t11) * DCT_INV_SQRT8,
        t7 * DCT_A1 + t6 * DCT_A3 + t5 * DCT_A5 + t4 * DCT_A7,
        t13 * DCT_C2 + t12 * DCT_S2,
        t7 * DCT_A3 - t6 * DCT_A7 - t5 * DCT_A1 - t4 * DCT_A5,
        (t10 - t11) * DCT_INV_SQRT8,
        t7 * DCT_A5 - t6 * DCT_A1 + t5 * DCT_A7 + t4 * DCT_A3,
        t13 * DCT_S2 - t12 * DCT_C2,
        t7 * DCT_A7 - t6 * DCT_A5 + t5 * DCT_A3 - t4 * DCT_A1,
    ]
}

#[inline]
fn idct8_1d(y0: f32, y1: f32, y2: f32, y3: f32, y4: f32, y5: f32, y6: f32, y7: f32) -> [f32; 8] {
    let s0 = (y0 + y4) * DCT_INV_SQRT8;
    let s1 = (y0 - y4) * DCT_INV_SQRT8;
    let s2 = y2 * DCT_S2 - y6 * DCT_C2;
    let s3 = y2 * DCT_C2 + y6 * DCT_S2;

    let t0 = s0 + s3;
    let t3 = s0 - s3;
    let t1 = s1 + s2;
    let t2 = s1 - s2;

    let t7 = y1 * DCT_A1 + y3 * DCT_A3 + y5 * DCT_A5 + y7 * DCT_A7;
    let t6 = y1 * DCT_A3 - y3 * DCT_A7 - y5 * DCT_A1 - y7 * DCT_A5;
    let t5 = y1 * DCT_A5 - y3 * DCT_A1 + y5 * DCT_A7 + y7 * DCT_A3;
    let t4 = y1 * DCT_A7 - y3 * DCT_A5 + y5 * DCT_A3 - y7 * DCT_A1;

    [
        t0 + t7,
        t1 + t6,
        t2 + t5,
        t3 + t4,
        t3 - t4,
        t2 - t5,
        t1 - t6,
        t0 - t7,
    ]
}

fn dct8_2d(block: &mut [f32; 64]) {
    let mut tmp = [0.0_f32; 64];
    for y in 0..8 {
        let r = y * 8;
        let out = dct8_1d(
            block[r],
            block[r + 1],
            block[r + 2],
            block[r + 3],
            block[r + 4],
            block[r + 5],
            block[r + 6],
            block[r + 7],
        );
        tmp[r..r + 8].copy_from_slice(&out);
    }
    for u in 0..8 {
        let out = dct8_1d(
            tmp[u],
            tmp[8 + u],
            tmp[16 + u],
            tmp[24 + u],
            tmp[32 + u],
            tmp[40 + u],
            tmp[48 + u],
            tmp[56 + u],
        );
        for v in 0..8 {
            block[v * 8 + u] = out[v];
        }
    }
}

fn idct8_2d(block: &mut [f32; 64]) {
    let mut tmp = [0.0_f32; 64];
    for v in 0..8 {
        let r = v * 8;
        let out = idct8_1d(
            block[r],
            block[r + 1],
            block[r + 2],
            block[r + 3],
            block[r + 4],
            block[r + 5],
            block[r + 6],
            block[r + 7],
        );
        tmp[r..r + 8].copy_from_slice(&out);
    }
    for x in 0..8 {
        let out = idct8_1d(
            tmp[x],
            tmp[8 + x],
            tmp[16 + x],
            tmp[24 + x],
            tmp[32 + x],
            tmp[40 + x],
            tmp[48 + x],
            tmp[56 + x],
        );
        for y in 0..8 {
            block[y * 8 + x] = out[y];
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn jpeg_crush_strip(
    strip_idx: usize,
    base_y: isize,
    band: &mut [Rgba8],
    in_px: &[Rgba8],
    src_orig: &[Rgba8],
    w: usize,
    h: usize,
    off: usize,
    sub_x: usize,
    sub_y: usize,
    luma_q: &[f32; 64],
    inv_luma_q: &[f32; 64],
    chroma_q: &[f32; 64],
    inv_chroma_q: &[f32; 64],
    table_corrupt: f32,
    pass_seed: u32,
) {
    let band_rows = band.len() / w;
    let blocks_x = (w + off).div_ceil(8);
    let mut yb = [0.0_f32; 64];
    let mut cbb = [0.0_f32; 64];
    let mut crb = [0.0_f32; 64];
    let band_start_y = base_y.max(0) as usize;
    let sub_inv = 1.0 / (sub_x * sub_y) as f32;

    for bx in 0..blocks_x {
        let base_x = bx as isize * 8 - off as isize;
        for ly in 0..8 {
            let py = (base_y + ly as isize).clamp(0, h as isize - 1) as usize;
            let row_off = py * w;
            let b_off = ly * 8;
            for lx in 0..8 {
                let px = (base_x + lx as isize).clamp(0, w as isize - 1) as usize;
                let p = in_px[row_off + px];
                let rf = p.r as f32;
                let gf = p.g as f32;
                let bf = p.b as f32;
                yb[b_off + lx] = 0.299 * rf + 0.587 * gf + 0.114 * bf - 128.0;
                cbb[b_off + lx] = -0.168_736 * rf - 0.331_264 * gf + 0.5 * bf;
                crb[b_off + lx] = 0.5 * rf - 0.418_688 * gf - 0.081_312 * bf;
            }
        }

        // Chroma subsampling via block averaging.
        if sub_x > 1 || sub_y > 1 {
            for by0 in (0..8).step_by(sub_y) {
                for bx0 in (0..8).step_by(sub_x) {
                    let mut scb = 0.0_f32;
                    let mut scr = 0.0_f32;
                    for dy in 0..sub_y {
                        for dx in 0..sub_x {
                            let idx = (by0 + dy) * 8 + (bx0 + dx);
                            scb += cbb[idx];
                            scr += crb[idx];
                        }
                    }
                    let acb = scb * sub_inv;
                    let acr = scr * sub_inv;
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

        dct8_2d(&mut yb);
        dct8_2d(&mut cbb);
        dct8_2d(&mut crb);

        let block_hit = hash_f32(bx as u32, strip_idx as u32, pass_seed);
        let spike_block = table_corrupt > 0.05 && block_hit < table_corrupt * 0.18;
        let spike_idx =
            1 + (hash2_u32(bx as u32, strip_idx as u32, pass_seed ^ 77) % 18) as usize;

        for i in 0..64 {
            yb[i] = (yb[i] * inv_luma_q[i]).round() * luma_q[i];
            cbb[i] = (cbb[i] * inv_chroma_q[i]).round() * chroma_q[i];
            crb[i] = (crb[i] * inv_chroma_q[i]).round() * chroma_q[i];
        }
        if spike_block {
            let s = (hash_f32(bx as u32 + spike_idx as u32, strip_idx as u32, pass_seed) - 0.5)
                * 2.0;
            yb[spike_idx] += s * table_corrupt * 95.0;
        }

        idct8_2d(&mut yb);
        idct8_2d(&mut cbb);
        idct8_2d(&mut crb);

        for ly in 0..8 {
            let py = base_y + ly as isize;
            if py < 0 || py >= h as isize {
                continue;
            }
            let local_y = py as usize - band_start_y;
            if local_y >= band_rows {
                continue;
            }
            let band_row = local_y * w;
            let orig_row = py as usize * w;
            let b_off = ly * 8;
            for lx in 0..8 {
                let px = base_x + lx as isize;
                if px < 0 || px >= w as isize {
                    continue;
                }
                let pxu = px as usize;
                let idx = b_off + lx;
                let y = yb[idx] + 128.0;
                let cb = cbb[idx];
                let cr = crb[idx];
                let r = (y + 1.402 * cr + 0.5).clamp(0.0, 255.0) as u8;
                let g = (y - 0.344_136 * cb - 0.714_136 * cr + 0.5).clamp(0.0, 255.0) as u8;
                let b = (y + 1.772 * cb + 0.5).clamp(0.0, 255.0) as u8;
                band[band_row + pxu] = Rgba8::new(r, g, b, src_orig[orig_row + pxu].a);
            }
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

    // Standard libjpeg quality scaling.
    let qf = quality as f32;
    let scale = if qf < 50.0 {
        5000.0 / qf
    } else {
        200.0 - 2.0 * qf
    };

    let mut luma_q = [1.0_f32; 64];
    let mut inv_luma_q = [1.0_f32; 64];
    let mut chroma_q = [1.0_f32; 64];
    let mut inv_chroma_q = [1.0_f32; 64];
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
        inv_luma_q[i] = 1.0 / luma_q[i];
        inv_chroma_q[i] = 1.0 / chroma_q[i];
    }

    let (sub_x, sub_y) = match chroma_sub {
        1 => (2usize, 1usize),
        2 => (2usize, 2usize),
        3 => (4usize, 2usize),
        _ => (1usize, 1usize),
    };

    let mut buf_a = src_orig.to_vec();
    let mut buf_b = src_orig.to_vec();
    let band_elems = 8 * w;

    for pass in 0..passes {
        let off = if pass == 0 { 0usize } else { pass as usize % 3 };
        let pass_seed = seed.wrapping_add(pass.wrapping_mul(0x5bd1_e995));
        let in_px = &buf_a;

        if off == 0 {
            par_chunks_mut(&mut buf_b, band_elems, |strip_idx, band| {
                jpeg_crush_strip(
                    strip_idx,
                    (strip_idx * 8) as isize,
                    band,
                    in_px,
                    src_orig,
                    w,
                    h,
                    0,
                    sub_x,
                    sub_y,
                    &luma_q,
                    &inv_luma_q,
                    &chroma_q,
                    &inv_chroma_q,
                    table_corrupt,
                    pass_seed,
                );
            });
        } else {
            let first_rows = (8 - off).min(h);
            let (first_band, rest) = buf_b.split_at_mut(first_rows * w);
            jpeg_crush_strip(
                0,
                -(off as isize),
                first_band,
                in_px,
                src_orig,
                w,
                h,
                off,
                sub_x,
                sub_y,
                &luma_q,
                &inv_luma_q,
                &chroma_q,
                &inv_chroma_q,
                table_corrupt,
                pass_seed,
            );
            par_chunks_mut(rest, band_elems, |idx, band| {
                let strip_idx = idx + 1;
                let base_y = strip_idx as isize * 8 - off as isize;
                jpeg_crush_strip(
                    strip_idx,
                    base_y,
                    band,
                    in_px,
                    src_orig,
                    w,
                    h,
                    off,
                    sub_x,
                    sub_y,
                    &luma_q,
                    &inv_luma_q,
                    &chroma_q,
                    &inv_chroma_q,
                    table_corrupt,
                    pass_seed,
                );
            });
        }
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
    par_rows_mut(&mut vectors, bx_count, by_count, |by, row_vecs| {
        let y0 = by * bs;
        let y1 = (y0 + bs).min(h);
        let my = (y0 + y1) as f32 * 0.5;
        for (bx, slot) in row_vecs.iter_mut().enumerate() {
            let x0 = bx * bs;
            let x1 = (x0 + bs).min(w);
            let mx = (x0 + x1) as f32 * 0.5;
            let h0 = hash_f32(bx as u32, by as u32, seed);
            let h1 = hash_f32(bx as u32, by as u32, seed.wrapping_add(17));

            *slot = match mode {
                // 0: Edge Flow — Sobel gradient/tangent motion vectors per macroblock.
                0 => {
                    let mut gx = 0.0_f32;
                    let mut gy = 0.0_f32;
                    let mut cnt = 0.0_f32;
                    for y in (y0..y1).step_by(2) {
                        for x in (x0..x1).step_by(2) {
                            let l =
                                luma_f32(sample_nearest_rgba(src, w, h, x as i32 - 1, y as i32));
                            let r =
                                luma_f32(sample_nearest_rgba(src, w, h, x as i32 + 1, y as i32));
                            let u =
                                luma_f32(sample_nearest_rgba(src, w, h, x as i32, y as i32 - 1));
                            let d =
                                luma_f32(sample_nearest_rgba(src, w, h, x as i32, y as i32 + 1));
                            gx += r - l;
                            gy += d - u;
                            cnt += 1.0;
                        }
                    }
                    let inv = if cnt > 0.0 { 1.0 / cnt } else { 0.0 };
                    gx *= inv;
                    gy *= inv;
                    let mag = (gx * gx + gy * gy).sqrt();
                    if mag > 1e-4 {
                        let tx = (gx * 0.7 - gy * 0.7) / mag;
                        let ty = (gx * 0.7 + gy * 0.7) / mag;
                        let gain = (mag * 3.8).clamp(0.15, 1.0) * max_vec;
                        (
                            tx * gain + dir_x * max_vec * 0.2,
                            ty * gain + dir_y * max_vec * 0.2,
                        )
                    } else if h0 < 0.35 * strength {
                        (dir_x * max_vec * 0.35 * h1, dir_y * max_vec * 0.35 * h1)
                    } else {
                        (0.0, 0.0)
                    }
                }
                // 1: Directional Drift — luminance-weighted melt along angle_deg.
                1 => {
                    let center_l =
                        luma_f32(sample_nearest_rgba(src, w, h, mx as i32, my as i32));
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
                    let len = (dx * dx + dy * dy).sqrt().max(1.0);
                    let rx = dx / len;
                    let ry = dy / len;
                    let scale = (0.35 + 0.65 * h0) * max_vec;
                    (
                        (rx * 0.8 - ry * 0.35) * scale,
                        (ry * 0.8 + rx * 0.35) * scale,
                    )
                }
                // 3: Chaos Vectors — clustered broken MPEG jump vectors.
                _ => {
                    if h0 < 0.25 + 0.65 * strength {
                        let (sa, ca) = (h1 * TAU).sin_cos();
                        let r = (0.4 + 0.6 * hash_f32(bx as u32, by as u32, seed ^ 99)) * max_vec;
                        (ca * r, sa * r)
                    } else {
                        (0.0, 0.0)
                    }
                }
            };
        }
    });

    let mut cur = src.to_vec();
    let mut next = src.to_vec();
    let max_x = w.saturating_sub(1) as i32;
    let max_y = h.saturating_sub(1) as i32;

    for iter in 0..iterations {
        let prev = &cur;
        let iter_gain = 1.0 - (iter as f32 / (iterations as f32 + 2.0)) * 0.22;
        let row_shifts: Vec<(i32, i32, bool)> = vectors
            .iter()
            .map(|&(vx, vy)| {
                let active = vx.abs() >= 0.25 || vy.abs() >= 0.25;
                (
                    (vx * iter_gain).round() as i32,
                    (vy * iter_gain).round() as i32,
                    active,
                )
            })
            .collect();

        par_rows_mut(&mut next, w, h, |y, row_out| {
            let by = (y / bs).min(by_count - 1);
            let row_vec = &row_shifts[by * bx_count..(by + 1) * bx_count];
            let dst_row_off = y * w;
            let yi = y as i32;
            for (bx, &(ivx, ivy, active)) in row_vec.iter().enumerate() {
                let x0 = bx * bs;
                let x1 = (x0 + bs).min(w);
                if !active {
                    row_out[x0..x1].copy_from_slice(&prev[dst_row_off + x0..dst_row_off + x1]);
                    continue;
                }
                let sy = (yi - ivy).clamp(0, max_y) as usize;
                let src_row = &prev[sy * w..(sy + 1) * w];
                for x in x0..x1 {
                    let sx = (x as i32 - ivx).clamp(0, max_x) as usize;
                    row_out[x] = src_row[sx];
                }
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
    let wm1 = (wf - 1.0).max(0.0);
    let hm1 = (hf - 1.0).max(0.0);
    let inv_wf = 1.0 / wf.max(1.0);
    let inv_hf = 1.0 / hf.max(1.0);
    let src = surface.pixels();
    let mut out = src.to_vec();
    let full_amount = amount >= 0.999;

    match axis {
        // 0: Horizontal slit line (hoist slit_x once per row).
        0 => {
            par_rows_mut(&mut out, w, h, |y, row_out| {
                let yf = y as f32;
                let ny = yf * inv_hf;
                let wob = (ny * frequency * TAU).sin() * 0.65
                    + (ny * frequency * 2.13 * TAU + 1.4).sin() * 0.35;
                let slit_x = ((position + wob * wobble * 0.22) * wm1).clamp(0.0, wm1);
                let row_off = y * w;
                for (x, slot) in row_out.iter_mut().enumerate() {
                    let xf = x as f32;
                    let sx = match stretch_side {
                        0 => xf.min(slit_x),
                        1 => xf.max(slit_x),
                        _ => slit_x,
                    };
                    let sampled = sample_bilinear_rgba(src, w, h, sx, yf);
                    *slot = if full_amount {
                        sampled
                    } else {
                        lerp_rgba(src[row_off + x], sampled, amount)
                    };
                }
            });
        }
        // 1: Vertical slit line (precompute slit_ys once per column).
        1 => {
            let slit_ys: Vec<f32> = (0..w)
                .map(|x| {
                    let nx = x as f32 * inv_wf;
                    let wob = (nx * frequency * TAU).sin() * 0.65
                        + (nx * frequency * 2.13 * TAU + 1.4).sin() * 0.35;
                    ((position + wob * wobble * 0.22) * hm1).clamp(0.0, hm1)
                })
                .collect();
            par_rows_mut(&mut out, w, h, |y, row_out| {
                let yf = y as f32;
                let row_off = y * w;
                for (x, slot) in row_out.iter_mut().enumerate() {
                    let slit_y = slit_ys[x];
                    let sy = match stretch_side {
                        0 => yf.min(slit_y),
                        1 => yf.max(slit_y),
                        _ => slit_y,
                    };
                    let sampled = sample_bilinear_rgba(src, w, h, x as f32, sy);
                    *slot = if full_amount {
                        sampled
                    } else {
                        lerp_rgba(src[row_off + x], sampled, amount)
                    };
                }
            });
        }
        // 2: Radial slit circle (fixed center dot when stretch_side != 0).
        _ => {
            let cx = wf * 0.5;
            let cy = hf * 0.5;
            let max_r = cx.min(cy).max(1.0);
            let freq_r = frequency.round().max(1.0);
            let wob_amp = wobble * 0.18;
            par_rows_mut(&mut out, w, h, |y, row_out| {
                let dy = y as f32 - cy;
                let dy2 = dy * dy;
                let row_off = y * w;
                for (x, slot) in row_out.iter_mut().enumerate() {
                    let orig = src[row_off + x];
                    let dx = x as f32 - cx;
                    let r = (dx * dx + dy2).sqrt();
                    let sampled = if r > 1e-4 {
                        let ang = dy.atan2(dx);
                        let wob = (ang * freq_r).sin() * wob_amp;
                        let slit_r = (position + wob).clamp(0.02, 1.0) * max_r;
                        let sr = match stretch_side {
                            0 => r.min(slit_r),
                            1 => r.max(slit_r),
                            _ => slit_r,
                        };
                        let k = sr / r;
                        sample_bilinear_rgba(src, w, h, cx + dx * k, cy + dy * k)
                    } else if stretch_side != 0 {
                        let slit_r = position.clamp(0.02, 1.0) * max_r;
                        sample_bilinear_rgba(src, w, h, cx + slit_r, cy)
                    } else {
                        orig
                    };
                    *slot = if full_amount {
                        sampled
                    } else {
                        lerp_rgba(orig, sampled, amount)
                    };
                }
            });
        }
    }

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
    let inv_wf = 1.0 / wf;
    let inv_hf = 1.0 / hf;
    let wm1 = (wf - 1.0).max(0.0);
    let hm1 = (hf - 1.0).max(0.0);
    let src = surface.pixels();
    let mut out = src.to_vec();
    let pscale = phosphor_scale as usize;
    let misconv = (0.5 + bloom * 1.6).max(0.0);
    let k_24 = curvature * 0.85 * 2.4;
    let has_bloom = bloom > 0.001;
    let bloom_spread = 1.5 + bloom * 3.5;
    let bloom_gain = bloom * (0.5 * 0.45 / 255.0);
    let has_v_hold = v_hold.abs() > 0.001;
    let scan_k = hf * PI / (pscale.max(1) as f32);
    let bezel_k = curvature * 0.45;
    let inv_255 = 1.0 / 255.0;
    let full_amount = amount >= 0.999;

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let ny0 = (y as f32 + 0.5) * inv_hf - 0.5;
        let ny0_sq = ny0 * ny0;
        let my = y / pscale;
        let row_off = y * w;
        let row_dim_shadow = if mask_type == 1 && (y % pscale) == 0 && pscale >= 2 {
            0.72
        } else {
            1.0
        };
        let slot_shift = if (my / 2) % 2 == 1 { 1 } else { 0 };
        let slot_gap = if mask_type == 2 && my % 2 == 1 && (y % pscale) == pscale - 1 {
            0.68
        } else {
            1.0
        };

        for (x, slot) in row_out.iter_mut().enumerate() {
            let orig = src[row_off + x];
            let nx0 = (x as f32 + 0.5) * inv_wf - 0.5;
            let warp = 1.0 + k_24 * (nx0 * nx0 + ny0_sq);
            let u = nx0 * warp + 0.5;
            let mut v = ny0 * warp + 0.5;

            // Outside CRT curved bezel -> deep CRT frame black.
            if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                *slot = if full_amount {
                    Rgba8::new(4, 4, 6, orig.a)
                } else {
                    lerp_rgb_keep_alpha(orig, 4, 4, 6, amount)
                };
                continue;
            }
            if has_v_hold {
                v = (v + v_hold).rem_euclid(1.0);
            }
            let sx = u * wm1;
            let sy = v * hm1;

            // Slight RGB gun misconvergence.
            let pr = sample_bilinear_rgba(src, w, h, sx + misconv, sy);
            let pg = sample_bilinear_rgba(src, w, h, sx, sy);
            let pb = sample_bilinear_rgba(src, w, h, sx - misconv, sy);
            let mut rf = pr.r as f32 * inv_255;
            let mut gf = pg.g as f32 * inv_255;
            let mut bf = pb.b as f32 * inv_255;

            // 3-tap horizontal phosphor bloom.
            if has_bloom {
                let bl = sample_bilinear_rgba(src, w, h, sx - bloom_spread, sy);
                let br = sample_bilinear_rgba(src, w, h, sx + bloom_spread, sy);
                rf += (bl.r as f32 + br.r as f32) * bloom_gain;
                gf += (bl.g as f32 + br.g as f32) * bloom_gain;
                bf += (bl.b as f32 + br.b as f32) * bloom_gain;
            }

            // RGB triad subpixel mask.
            let xp = x / pscale;
            let (mr, mg, mb) = match mask_type {
                0 => match xp % 3 {
                    0 => (1.28, 0.72, 0.72),
                    1 => (0.72, 1.28, 0.72),
                    _ => (0.72, 0.72, 1.28),
                },
                1 => {
                    let t = match (xp + (my & 1)) % 3 {
                        0 => (1.30, 0.68, 0.68),
                        1 => (0.68, 1.30, 0.68),
                        _ => (0.68, 0.68, 1.30),
                    };
                    (
                        t.0 * row_dim_shadow,
                        t.1 * row_dim_shadow,
                        t.2 * row_dim_shadow,
                    )
                }
                _ => {
                    let t = match (xp + slot_shift) % 3 {
                        0 => (1.32, 0.70, 0.70),
                        1 => (0.70, 1.32, 0.70),
                        _ => (0.70, 0.70, 1.32),
                    };
                    (t.0 * slot_gap, t.1 * slot_gap, t.2 * slot_gap)
                }
            };

            // Sinusoidal scanline darkening + corner bezel vignette.
            let scan_mul = 1.0 - scanline * (0.5 - 0.5 * (v * scan_k).sin().abs());
            let ex = (0.5 - (u - 0.5).abs()).min(0.5 - (v - 0.5).abs());
            let vig = (ex * 14.0).clamp(0.0, 1.0);
            let sv_mul = scan_mul * (1.0 - bezel_k * (1.0 - vig));

            // Carry warped alpha so transparent-layer artwork curves cleanly inside the bezel.
            let warped = Rgba8::new(
                to_u8(rf * mr * sv_mul),
                to_u8(gf * mg * sv_mul),
                to_u8(bf * mb * sv_mul),
                pg.a,
            );
            *slot = if full_amount {
                warped
            } else {
                lerp_rgba(orig, warped, amount)
            };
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
    let has_chroma = chroma_offset > 0.001;
    let chroma_amp = chroma_offset * 18.0;
    let max_x = w.saturating_sub(1) as i32;
    let max_y = h.saturating_sub(1) as i32;

    if vertical {
        let col_shifts: Vec<(i32, f32)> = (0..w)
            .map(|x| {
                let field_idx = x / fh;
                let sign = if (field_idx & 1) == 1 { -1.0_f32 } else { 1.0_f32 };
                let jit = (hash_f32(field_idx as u32, 1, seed) - 0.5) * 2.0 * jit_amp;
                ((half_shift * sign + jit).round() as i32, chroma_amp * sign)
            })
            .collect();
        par_rows_mut(&mut out, w, h, |y, row_out| {
            let yi = y as i32;
            for (x, slot) in row_out.iter_mut().enumerate() {
                let (d, cshift) = col_shifts[x];
                let sy = (yi + d).clamp(0, max_y) as usize;
                let p = src[sy * w + x];
                *slot = if has_chroma && p.a > 0 {
                    Rgba8::new(
                        (p.r as f32 + cshift).clamp(0.0, 255.0) as u8,
                        p.g,
                        (p.b as f32 - cshift).clamp(0.0, 255.0) as u8,
                        p.a,
                    )
                } else {
                    p
                };
            }
        });
    } else {
        par_rows_mut(&mut out, w, h, |y, row_out| {
            let field_idx = y / fh;
            let sign = if (field_idx & 1) == 1 { -1.0_f32 } else { 1.0_f32 };
            let jit = (hash_f32(field_idx as u32, 0, seed) - 0.5) * 2.0 * jit_amp;
            let d = (half_shift * sign + jit).round() as i32;
            let cshift = chroma_amp * sign;
            let src_row = &src[y * w..(y + 1) * w];
            for (x, slot) in row_out.iter_mut().enumerate() {
                let sx = (x as i32 + d).clamp(0, max_x) as usize;
                let p = src_row[sx];
                *slot = if has_chroma && p.a > 0 {
                    Rgba8::new(
                        (p.r as f32 + cshift).clamp(0.0, 255.0) as u8,
                        p.g,
                        (p.b as f32 - cshift).clamp(0.0, 255.0) as u8,
                        p.a,
                    )
                } else {
                    p
                };
            }
        });
    }

    Surface::from_pixels(surface.width(), surface.height(), out).expect("interlace_tear size")
}

// ============================================================================
// 7. NTSC / YIQ Phase Glitch (O(1) prefix-sum chroma blur + oscillator)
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
    let carrier_freq = TAU * 0.27;
    let (step_s, step_c) = carrier_freq.sin_cos();
    let inv_255 = 1.0 / 255.0;
    let has_crosstalk = crosstalk > 0.001 && w > 1;
    let full_amount = amount >= 0.999;

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let mut ys = vec![0.0_f32; w];
        let mut is = vec![0.0_f32; w];
        let mut qs = vec![0.0_f32; w];
        let mut pref_i = vec![0.0_f32; w + 1];
        let mut pref_q = vec![0.0_f32; w + 1];
        let row_off = y * w;
        let src_row = &src[row_off..row_off + w];

        for x in 0..w {
            let p = src_row[x];
            let (yy, ii, qq) = rgb_to_yiq(
                p.r as f32 * inv_255,
                p.g as f32 * inv_255,
                p.b as f32 * inv_255,
            );
            ys[x] = yy;
            is[x] = ii;
            qs[x] = qq;
        }

        // Inject luma-to-chroma rainbow crosstalk using a 2-mul oscillator recurrence.
        if has_crosstalk {
            let row_phase = (y as f32) * 1.15 + hash_f32(0, y as u32, seed) * TAU;
            let ct_gain = crosstalk * 1.45;
            let (mut sc, mut cc) = row_phase.sin_cos();
            for x in 0..w {
                if x & 255 == 0 && x > 0 {
                    (sc, cc) = (x as f32 * carrier_freq + row_phase).sin_cos();
                }
                let yl = ys[x.saturating_sub(1)];
                let yr = ys[(x + 1).min(w - 1)];
                let leak = (yr - yl) * ct_gain;
                is[x] += leak * cc;
                qs[x] += leak * sc;
                let nsc = sc * step_c + cc * step_s;
                cc = cc * step_c - sc * step_s;
                sc = nsc;
            }
        }

        for x in 0..w {
            pref_i[x + 1] = pref_i[x] + is[x];
            pref_q[x + 1] = pref_q[x] + qs[x];
        }

        let r_jit = (hash_f32(1, y as u32, seed) - 0.5) * 2.0 * line_jitter * PI;
        let (sin_p, cos_p) = (base_rad + r_jit).sin_cos();
        let x_jit = ((hash_f32(2, y as u32, seed) - 0.5) * 2.0 * line_jitter * 6.0).round() as isize;
        let wm1 = w as isize - 1;
        let edge_i0 = is[0];
        let edge_i1 = is[w - 1];
        let edge_q0 = qs[0];
        let edge_q1 = qs[w - 1];
        let inv_win = 1.0 / (2 * blur_r + 1) as f32;

        for (x, slot) in row_out.iter_mut().enumerate() {
            let sx = (x as isize + x_jit).clamp(0, wm1);
            let lo_raw = sx - blur_r;
            let hi_raw = sx + blur_r;
            let (bi, bq) = if blur_r == 0 {
                let sxi = sx as usize;
                (is[sxi], qs[sxi])
            } else {
                let pad_l = (-lo_raw).max(0) as f32;
                let pad_r = (hi_raw - wm1).max(0) as f32;
                let lo = lo_raw.clamp(0, wm1) as usize;
                let hi = hi_raw.clamp(0, wm1) as usize;
                let si = (pref_i[hi + 1] - pref_i[lo]) + pad_l * edge_i0 + pad_r * edge_i1;
                let sq = (pref_q[hi + 1] - pref_q[lo]) + pad_l * edge_q0 + pad_r * edge_q1;
                (si * inv_win, sq * inv_win)
            };
            let ri = bi * cos_p - bq * sin_p;
            let rq = bi * sin_p + bq * cos_p;
            let (rr, gg, bb) = yiq_to_rgb(ys[x], ri, rq);
            let orig = src_row[x];
            let (ru, gu, bu) = (to_u8(rr), to_u8(gg), to_u8(bb));
            *slot = if full_amount {
                Rgba8::new(ru, gu, bu, orig.a)
            } else {
                lerp_rgb_keep_alpha(orig, ru, gu, bu, amount)
            };
        }
    });

    Surface::from_pixels(surface.width(), surface.height(), out).expect("ntsc_phase size")
}

// ============================================================================
// 8. Liquid / Domain Warp (analytical curl / multi-octave fBM warping)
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

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let ny0 = y as f32 * freq;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let mut px = x as f32 * freq;
            let mut py = ny0;
            let mut dx = 0.0_f32;
            let mut dy = 0.0_f32;

            for d in 0..warp_depth {
                let sd = seed.wrapping_add(d.wrapping_mul(0x517c_c1b7));
                if curl {
                    // Single analytical gradient pass (4× faster than central finite differences).
                    let (_v, df_dx, df_dy) = fbm_2d_grad(px, py, octaves, sd);
                    dx = df_dy.clamp(-2.0, 2.0) * 0.55;
                    dy = (-df_dx).clamp(-2.0, 2.0) * 0.55;
                } else {
                    let sdy = seed_y.wrapping_add(d.wrapping_mul(0x517c_c1b7));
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
    let inv_cs = 1.0 / cs;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let max_rot = rotation * 35.0_f32.to_radians();
    let has_refract = refraction > 0.001;
    let has_edge = edge_highlight > 0.001;
    let refr_px = refraction * cs * 0.14;
    let scatter_amp = 2.0 * scatter * cs * 0.55;

    #[derive(Clone, Copy)]
    struct ShardCell {
        sx: f32,
        sy: f32,
        tx: f32,
        ty: f32,
        sa: f32,
        ca: f32,
        h0: f32,
    }

    // Cells span [-1 ..= cells_x] × [-1 ..= cells_y] so every 3×3 lookup is in bounds.
    let cells_x = (w as f32 * inv_cs).floor() as i32 + 1;
    let cells_y = (h as f32 * inv_cs).floor() as i32 + 1;
    let grid_w = (cells_x + 2) as usize;
    let grid_h = (cells_y + 2) as usize;
    let mut cells = Vec::with_capacity(grid_w * grid_h);
    let seed_y = seed.wrapping_add(31);
    let seed_id = seed ^ 0x9e37_79b9;
    for gy in 0..grid_h {
        let ny = gy as i32 - 1;
        for gx in 0..grid_w {
            let nx = gx as i32 - 1;
            let jx = hash_f32(nx as u32, ny as u32, seed);
            let jy = hash_f32(nx as u32, ny as u32, seed_y);
            let sx = (nx as f32 + 0.12 + jx * 0.76) * cs;
            let sy = (ny as f32 + 0.12 + jy * 0.76) * cs;
            let id = hash2_u32(nx as u32, ny as u32, seed_id);
            let h0 = (id & 0xffff) as f32 * (1.0 / 65_535.0);
            let h1 = ((id >> 16) & 0xffff) as f32 * (1.0 / 65_535.0);
            let h2 = hash_f32(id, 5, seed);
            let tx = (h0 - 0.5) * scatter_amp;
            let ty = (h1 - 0.5) * scatter_amp;
            let (sa, ca) = ((h2 - 0.5) * 2.0 * max_rot).sin_cos();
            cells.push(ShardCell {
                sx,
                sy,
                tx,
                ty,
                sa,
                ca,
                h0,
            });
        }
    }

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let yf = y as f32;
        let cy_g = (yf * inv_cs).floor() as usize + 1; // offset by +1 for border cell -1
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f32;
            let cx_g = (xf * inv_cs).floor() as usize + 1;

            let mut d1_sq = f32::MAX;
            let mut d2_sq = f32::MAX;
            let mut best = cells[cy_g * grid_w + cx_g];

            for oy in 0..3usize {
                let row_g = (cy_g + oy - 1) * grid_w;
                for ox in 0..3usize {
                    let cell = cells[row_g + (cx_g + ox - 1)];
                    let dx = xf - cell.sx;
                    let dy = yf - cell.sy;
                    let dist_sq = dx * dx + dy * dy;
                    if dist_sq < d1_sq {
                        d2_sq = d1_sq;
                        d1_sq = dist_sq;
                        best = cell;
                    } else if dist_sq < d2_sq {
                        d2_sq = dist_sq;
                    }
                }
            }

            let lx = xf - best.sx;
            let ly = yf - best.sy;
            let rx = best.sx + lx * best.ca - ly * best.sa + best.tx;
            let ry = best.sy + lx * best.sa + ly * best.ca + best.ty;

            let p_g = sample_bilinear_rgba(src, w, h, rx, ry);
            let a = p_g.a;
            let (mut r, mut g, mut b) = if has_refract && a > 0 {
                let nlen = (lx * lx + ly * ly).sqrt().max(1.0);
                let nx = lx / nlen;
                let ny = ly / nlen;
                let p_r = sample_bilinear_rgba(src, w, h, rx + nx * refr_px, ry + ny * refr_px);
                let p_b = sample_bilinear_rgba(src, w, h, rx - nx * refr_px, ry - ny * refr_px);
                // Avoid dark chromatic fringes when refraction reaches transparent space.
                let cr = if p_r.a > 0 { p_r.r } else { p_g.r };
                let cb = if p_b.a > 0 { p_b.b } else { p_g.b };
                (cr as f32, p_g.g as f32, cb as f32)
            } else {
                (p_g.r as f32, p_g.g as f32, p_g.b as f32)
            };

            if has_edge && a > 0 {
                let edge_dist = d2_sq.sqrt() - d1_sq.sqrt();
                if edge_dist < 1.9 {
                    let bevel = (1.0 - edge_dist * (1.0 / 1.9)) * edge_highlight;
                    let lift = bevel * (155.0 + 70.0 * best.h0);
                    r += lift;
                    g += lift;
                    b += lift * 1.08;
                }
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
// 10. Pixel Melt / Gravity Drip (exact O(W×H) carry sweep)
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
    let inv_cw = 1.0 / (column_width as f32);
    let phase = hash_f32(0, 11, seed) * TAU;
    let col_drip_len = |col: i32| -> f32 {
        let ch = hash_f32(col as u32, 0, seed);
        let wave = (col as f32 * 0.37 + phase).sin() * 0.5 + 0.5;
        max_drip * (0.18 + 0.42 * wave + 0.40 * ch)
    };
    let dark_thresh = 1.0 - threshold;

    if dy.abs() >= dx.abs() {
        // Vertical-ish sweep (including default 90° and -90°).
        let sx_step = dx / dy.abs().max(1e-5);
        let step_dist = (1.0 + sx_step * sx_step).sqrt();
        let cardinal_v = dx.abs() < 1e-4;
        let col_drips: Vec<f32> = if cardinal_v {
            (0..w)
                .map(|x| {
                    let col = ((x as f32 * px_axis) * inv_cw).floor() as i32;
                    col_drip_len(col)
                })
                .collect()
        } else {
            Vec::new()
        };

        let mut prev_carry = vec![(Rgba8::new(0, 0, 0, 0), 0.0_f32, 0.0_f32); w];
        let mut next_carry = vec![(Rgba8::new(0, 0, 0, 0), 0.0_f32, 0.0_f32); w];
        let mut prev_shift = 0i32;

        for step in 0..h {
            let y = if dy >= 0.0 { step } else { h - 1 - step };
            let target_shift = (step as f32 * sx_step).round() as i32;
            let delta_x = target_shift - prev_shift;
            prev_shift = target_shift;
            let row_off = y * w;
            let yf = y as f32;

            for x in 0..w {
                let sp = src[row_off + x];
                let lum = luma_f32(sp);
                let qualifies = sp.a > 0
                    && if melt_dark {
                        lum <= dark_thresh
                    } else {
                        lum >= threshold
                    };

                let up_x = x as i32 - delta_x;
                let (c_px, c_lum, c_rem) = if step > 0 && up_x >= 0 && up_x < w as i32 {
                    let (p, l, r) = prev_carry[up_x as usize];
                    (p, l, r - step_dist)
                } else {
                    (sp, 0.0, 0.0)
                };

                let carry_wins = c_rem > 0.0
                    && (!qualifies
                        || if melt_dark {
                            lum > c_lum + 0.04
                        } else {
                            lum < c_lum - 0.04
                        });

                if carry_wins {
                    out[row_off + x] = c_px;
                    next_carry[x] = (c_px, c_lum, c_rem);
                } else if qualifies {
                    let dlen = if cardinal_v {
                        col_drips[x]
                    } else {
                        let col = ((x as f32 * px_axis + yf * py_axis) * inv_cw).floor() as i32;
                        col_drip_len(col)
                    };
                    out[row_off + x] = sp;
                    next_carry[x] = (sp, lum, dlen);
                } else {
                    out[row_off + x] = sp;
                    next_carry[x] = (sp, 0.0, 0.0);
                }
            }
            std::mem::swap(&mut prev_carry, &mut next_carry);
        }
    } else if dy.abs() < 1e-4 {
        // Cardinal horizontal (0° / 180°): every row is completely independent -> parallel!
        let fwd = dx >= 0.0;
        par_rows_mut(&mut out, w, h, |y, row_out| {
            let row_off = y * w;
            let col = ((y as f32 * py_axis) * inv_cw).floor() as i32;
            let dlen = col_drip_len(col);
            let mut c_px = Rgba8::new(0, 0, 0, 0);
            let mut c_lum = 0.0_f32;
            let mut c_rem = 0.0_f32;
            for step in 0..w {
                let x = if fwd { step } else { w - 1 - step };
                let sp = src[row_off + x];
                let lum = luma_f32(sp);
                let qualifies = sp.a > 0
                    && if melt_dark {
                        lum <= dark_thresh
                    } else {
                        lum >= threshold
                    };
                c_rem -= 1.0;
                let carry_wins = c_rem > 0.0
                    && (!qualifies
                        || if melt_dark {
                            lum > c_lum + 0.04
                        } else {
                            lum < c_lum - 0.04
                        });
                if carry_wins {
                    row_out[x] = c_px;
                } else if qualifies {
                    row_out[x] = sp;
                    c_px = sp;
                    c_lum = lum;
                    c_rem = dlen;
                } else {
                    row_out[x] = sp;
                    c_rem = 0.0;
                }
            }
        });
    } else {
        // Oblique horizontal-ish sweep with two h-length carry columns.
        let sy_step = dy / dx.abs().max(1e-5);
        let step_dist = (1.0 + sy_step * sy_step).sqrt();
        let mut prev_carry = vec![(Rgba8::new(0, 0, 0, 0), 0.0_f32, 0.0_f32); h];
        let mut next_carry = vec![(Rgba8::new(0, 0, 0, 0), 0.0_f32, 0.0_f32); h];
        let mut prev_shift = 0i32;

        for step in 0..w {
            let x = if dx >= 0.0 { step } else { w - 1 - step };
            let target_shift = (step as f32 * sy_step).round() as i32;
            let delta_y = target_shift - prev_shift;
            prev_shift = target_shift;
            let xf = x as f32;

            for y in 0..h {
                let idx = y * w + x;
                let sp = src[idx];
                let lum = luma_f32(sp);
                let qualifies = sp.a > 0
                    && if melt_dark {
                        lum <= dark_thresh
                    } else {
                        lum >= threshold
                    };
                let up_y = y as i32 - delta_y;
                let (c_px, c_lum, c_rem) = if step > 0 && up_y >= 0 && up_y < h as i32 {
                    let (p, l, r) = prev_carry[up_y as usize];
                    (p, l, r - step_dist)
                } else {
                    (sp, 0.0, 0.0)
                };
                let carry_wins = c_rem > 0.0
                    && (!qualifies
                        || if melt_dark {
                            lum > c_lum + 0.04
                        } else {
                            lum < c_lum - 0.04
                        });
                if carry_wins {
                    out[idx] = c_px;
                    next_carry[y] = (c_px, c_lum, c_rem);
                } else if qualifies {
                    let col = ((xf * px_axis + y as f32 * py_axis) * inv_cw).floor() as i32;
                    let dlen = col_drip_len(col);
                    out[idx] = sp;
                    next_carry[y] = (sp, lum, dlen);
                } else {
                    out[idx] = sp;
                    next_carry[y] = (sp, 0.0, 0.0);
                }
            }
            std::mem::swap(&mut prev_carry, &mut next_carry);
        }
    }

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
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let half_min = cx.min(cy).max(1.0);
    let inv_half_min = 1.0 / half_min;
    let log_inner = inner_r.ln();
    let log_ratio = (outer_r / inner_r).ln().max(0.05);
    let alpha = ((strands as f32) * log_ratio / TAU).atan() * twist;
    let (sin_a, cos_a) = alpha.sin_cos();
    let inv_scale_f = 1.0 / cos_a.abs().max(0.15);
    let zoom_off = zoom * log_ratio;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let full_amount = amount >= 0.999;

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let ny = (y as f32 - cy) * inv_half_min;
        let ny2 = ny * ny;
        let row_off = y * w;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let nx = (x as f32 - cx) * inv_half_min;
            let r = (nx * nx + ny2).sqrt().max(1e-5);
            let theta = ny.atan2(nx);
            let lr = r.ln();

            let mut u = (lr * cos_a - theta * sin_a) * inv_scale_f + zoom_off;
            let v = (lr * sin_a + theta * cos_a) * inv_scale_f;

            u = u.rem_euclid(log_ratio) + log_inner;
            let sr = u.exp() * half_min;
            let (sv, cv) = v.sin_cos();
            let sx = cx + sr * cv;
            let sy = cy + sr * sv;
            let sampled = sample_bilinear_rgba(src, w, h, sx, sy);
            *slot = if full_amount {
                sampled
            } else {
                lerp_rgba(src[row_off + x], sampled, amount)
            };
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

    let eval_delta = |t: f32, span: f32| -> f32 {
        let lin = (t - 0.5) * skew * span * 0.6;
        let wob = ((t * frequency * TAU + phase).sin()
            + 0.35 * (t * frequency * 2.35 * TAU + phase * 1.7).sin())
            * wobble
            * span
            * 0.12;
        lin + wob
    };

    if vertical {
        let inv_wf = 1.0 / wf.max(1.0);
        let col_deltas: Vec<f32> = (0..w).map(|x| eval_delta(x as f32 * inv_wf, hf)).collect();
        par_rows_mut(&mut out, w, h, |y, row_out| {
            let yf = y as f32;
            for (x, slot) in row_out.iter_mut().enumerate() {
                let mut sy = yf + col_deltas[x];
                if wrap {
                    sy = sy.rem_euclid(hf.max(1.0));
                }
                *slot = sample_bilinear_rgba(src, w, h, x as f32, sy);
            }
        });
    } else {
        let inv_hf = 1.0 / hf.max(1.0);
        par_rows_mut(&mut out, w, h, |y, row_out| {
            let delta = eval_delta(y as f32 * inv_hf, wf);
            let yf = y as f32;
            for (x, slot) in row_out.iter_mut().enumerate() {
                let mut sx = x as f32 + delta;
                if wrap {
                    sx = sx.rem_euclid(wf.max(1.0));
                }
                *slot = sample_bilinear_rgba(src, w, h, sx, yf);
            }
        });
    }

    Surface::from_pixels(surface.width(), surface.height(), out).expect("rolling_shutter size")
}

// ============================================================================
// 13. Riemersma Dither (recursive Hilbert curve + branchless double ring buf)
// ============================================================================

struct RiemersmaState<'a> {
    src: &'a [Rgba8],
    out: &'a mut [Rgba8],
    w: usize,
    h: usize,
    qlen: usize,
    weights: [f32; 32],
    err_r: [f32; 64],
    err_g: [f32; 64],
    err_b: [f32; 64],
    head: usize,
    max_idx: f32,
    inv_max_idx: f32,
    color: bool,
    amount: f32,
    full_amount: bool,
}

impl RiemersmaState<'_> {
    #[inline]
    fn visit(&mut self, x: usize, y: usize) {
        if x >= self.w || y >= self.h {
            return;
        }
        let idx = y * self.w + x;
        let p = self.src[idx];
        let qlen = self.qlen;
        let h = self.head;
        let wt_slice = &self.weights[..qlen];

        let next_h = if h == 0 { qlen - 1 } else { h - 1 };
        self.head = next_h;

        if self.color {
            let mut dr = 0.0_f32;
            let mut dg = 0.0_f32;
            let mut db = 0.0_f32;
            let er_win = &self.err_r[h..h + qlen];
            let eg_win = &self.err_g[h..h + qlen];
            let eb_win = &self.err_b[h..h + qlen];
            for i in 0..qlen {
                let wt = wt_slice[i];
                dr += er_win[i] * wt;
                dg += eg_win[i] * wt;
                db += eb_win[i] * wt;
            }
            let rf = (p.r as f32 * (1.0 / 255.0) + dr).clamp(0.0, 1.0);
            let gf = (p.g as f32 * (1.0 / 255.0) + dg).clamp(0.0, 1.0);
            let bf = (p.b as f32 * (1.0 / 255.0) + db).clamp(0.0, 1.0);
            let qr = quantize_unit_fast(rf, self.max_idx, self.inv_max_idx);
            let qg = quantize_unit_fast(gf, self.max_idx, self.inv_max_idx);
            let qb = quantize_unit_fast(bf, self.max_idx, self.inv_max_idx);
            let er = rf - qr;
            let eg = gf - qg;
            let eb = bf - qb;
            self.err_r[next_h] = er;
            self.err_r[next_h + qlen] = er;
            self.err_g[next_h] = eg;
            self.err_g[next_h + qlen] = eg;
            self.err_b[next_h] = eb;
            self.err_b[next_h + qlen] = eb;
            let (ru, gu, bu) = (to_u8(qr), to_u8(qg), to_u8(qb));
            self.out[idx] = if self.full_amount {
                Rgba8::new(ru, gu, bu, p.a)
            } else {
                lerp_rgb_keep_alpha(p, ru, gu, bu, self.amount)
            };
        } else {
            let mut dr = 0.0_f32;
            let er_win = &self.err_r[h..h + qlen];
            for i in 0..qlen {
                dr += er_win[i] * wt_slice[i];
            }
            let lum = (luma_f32(p) + dr).clamp(0.0, 1.0);
            let ql = quantize_unit_fast(lum, self.max_idx, self.inv_max_idx);
            let er = lum - ql;
            self.err_r[next_h] = er;
            self.err_r[next_h + qlen] = er;
            let v = to_u8(ql);
            self.out[idx] = if self.full_amount {
                Rgba8::new(v, v, v, p.a)
            } else {
                lerp_rgb_keep_alpha(p, v, v, v, self.amount)
            };
        }
    }

    /// Recursively walks a power-of-two Hilbert quadrant, pruning blocks
    /// completely outside `[0..w) × [0..h)`.
    fn walk(&mut self, x: isize, y: isize, xi: isize, xj: isize, yi: isize, yj: isize, n: usize) {
        if n <= 1 {
            if x >= 0 && y >= 0 {
                self.visit(x as usize, y as usize);
            }
            return;
        }
        // Bounding box of the quadrant spanned by (x, y) + [0..n)*(xi,xj) + [0..n)*(yi,yj).
        let span = (n - 1) as isize;
        let x0 = x;
        let x1 = x + span * xi;
        let x2 = x + span * yi;
        let x3 = x + span * (xi + yi);
        let min_x = x0.min(x1).min(x2).min(x3);
        let max_x = x0.max(x1).max(x2).max(x3);
        if max_x < 0 || min_x >= self.w as isize {
            return;
        }
        let y0 = y;
        let y1 = y + span * xj;
        let y2 = y + span * yj;
        let y3 = y + span * (xj + yj);
        let min_y = y0.min(y1).min(y2).min(y3);
        let max_y = y0.max(y1).max(y2).max(y3);
        if max_y < 0 || min_y >= self.h as isize {
            return;
        }

        let half = n / 2;
        let hs = half as isize;
        self.walk(x, y, yi, yj, xi, xj, half);
        self.walk(x + hs * xi, y + hs * xj, xi, xj, yi, yj, half);
        self.walk(
            x + hs * (xi + yi),
            y + hs * (xj + yj),
            xi,
            xj,
            yi,
            yj,
            half,
        );
        self.walk(
            x + hs * xi + (n as isize - 1) * yi,
            y + hs * xj + (n as isize - 1) * yj,
            -yi,
            -yj,
            -xi,
            -xj,
            half,
        );
    }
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
    let mut weights = [0.0_f32; 32];
    let mut wsum = 0.0_f32;
    let mut wt = 1.0_f32;
    for slot in &mut weights[..qlen] {
        *slot = wt;
        wsum += wt;
        wt *= ratio;
    }
    if wsum > 1e-6 {
        let inv = 1.0 / wsum;
        for slot in &mut weights[..qlen] {
            *slot *= inv;
        }
    }

    let max_idx = (levels.max(2) - 1) as f32;
    let inv_max_idx = 1.0 / max_idx;
    let src = surface.pixels();
    let mut out = src.to_vec();

    let mut state = RiemersmaState {
        src,
        out: &mut out,
        w,
        h,
        qlen,
        weights,
        err_r: [0.0_f32; 64],
        err_g: [0.0_f32; 64],
        err_b: [0.0_f32; 64],
        head: 0,
        max_idx,
        inv_max_idx,
        color,
        amount,
        full_amount: amount >= 0.999,
    };
    state.walk(0, 0, 1, 0, 0, 1, n);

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
fn sample_cluster_threshold(x: f32, y: f32, sa: f32, ca: f32, inv_scale: f32, use_8x8: bool) -> f32 {
    let u = (x * ca - y * sa) * inv_scale;
    let v = (x * sa + y * ca) * inv_scale;
    if use_8x8 {
        let mx = (u.floor() as i32 & 7) as usize;
        let my = (v.floor() as i32 & 7) as usize;
        (CLUSTER_8X8[my * 8 + mx] + 0.5) * (1.0 / 64.0)
    } else {
        let mx = (u.floor() as i32 & 3) as usize;
        let my = (v.floor() as i32 & 3) as usize;
        (CLUSTER_4X4[my * 4 + mx] + 0.5) * (1.0 / 16.0)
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
    let inv_scale = 1.0 / sf;
    let base_rad = angle_deg.to_radians();
    let (sa0, ca0) = base_rad.sin_cos();
    let (sa15, ca15) = (base_rad + 15.0_f32.to_radians()).sin_cos();
    let (sa45, ca45) = (base_rad + 45.0_f32.to_radians()).sin_cos();
    let (sa75, ca75) = (base_rad + 75.0_f32.to_radians()).sin_cos();
    let off = misregister * sf * 4.0;
    let inv_255 = 1.0 / 255.0;
    let full_amount = amount >= 0.999;
    let src = surface.pixels();
    let mut out = src.to_vec();

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let yf = y as f32;
        let src_row = &src[y * w..(y + 1) * w];
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f32;
            let orig = src_row[x];
            let (r, g, b) = match mode {
                0 | 1 => {
                    let t = sample_cluster_threshold(xf, yf, sa0, ca0, inv_scale, mode == 1);
                    let v = if luma_f32(orig) >= t { 255u8 } else { 0u8 };
                    (v, v, v)
                }
                // 2: CMYK halftone plate screening with optional risograph misregistration.
                2 => {
                    let rf = orig.r as f32 * inv_255;
                    let gf = orig.g as f32 * inv_255;
                    let bf = orig.b as f32 * inv_255;
                    let k = 1.0 - rf.max(gf).max(bf);
                    let inv_denom = 1.0 / (1.0 - k).max(1e-4);
                    let c = (1.0 - rf - k) * inv_denom;
                    let m = (1.0 - gf - k) * inv_denom;
                    let yv = (1.0 - bf - k) * inv_denom;

                    let tc = sample_cluster_threshold(xf - off, yf, sa15, ca15, inv_scale, true);
                    let tm = sample_cluster_threshold(
                        xf + off,
                        yf - off * 0.5,
                        sa75,
                        ca75,
                        inv_scale,
                        true,
                    );
                    let ty = sample_cluster_threshold(xf, yf + off, sa0, ca0, inv_scale, true);
                    let tk = sample_cluster_threshold(xf, yf, sa45, ca45, inv_scale, true);

                    if k > tk {
                        (0u8, 0u8, 0u8)
                    } else {
                        (
                            if c > tc { 0u8 } else { 255u8 },
                            if m > tm { 0u8 } else { 255u8 },
                            if yv > ty { 0u8 } else { 255u8 },
                        )
                    }
                }
                // 3: RGB Glitch Screen (offset angled screens per RGB channel).
                _ => {
                    let tr = sample_cluster_threshold(xf - off, yf, sa15, ca15, inv_scale, false);
                    let tg = sample_cluster_threshold(
                        xf,
                        yf + off * 0.5,
                        sa45,
                        ca45,
                        inv_scale,
                        false,
                    );
                    let tb = sample_cluster_threshold(xf + off, yf, sa75, ca75, inv_scale, false);
                    (
                        if orig.r as f32 * inv_255 >= tr { 255 } else { 0 },
                        if orig.g as f32 * inv_255 >= tg { 255 } else { 0 },
                        if orig.b as f32 * inv_255 >= tb { 255 } else { 0 },
                    )
                }
            };
            *slot = if full_amount {
                Rgba8::new(r, g, b, orig.a)
            } else {
                lerp_rgb_keep_alpha(orig, r, g, b, amount)
            };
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
    inv_spacing: f32,
    wave_freq: f32,
    sa: f32,
    ca: f32,
) -> u8 {
    let u = xf * ca - yf * sa;
    let v = xf * sa + yf * ca;
    let d = dark.clamp(0.0, 1.0);
    let ink = match style {
        // 0: Width Lines (engraved variable-thickness lines)
        0 => {
            let p = v * inv_spacing;
            let phase = (p - p.floor()) - 0.5;
            phase.abs() < d * 0.48
        }
        // 1: Wave Frequency (smooth constant-carrier FM wave lines without phase aliasing)
        1 => {
            let p = v * inv_spacing;
            let band = (p - p.floor()) - 0.5;
            let wave = (u * wave_freq).sin() * (d * 0.42);
            let dist = (band - wave).abs();
            let thick = 0.05 + d * 0.34;
            dist < thick
        }
        // 2: Crosshatch (two orthogonal screens activated by darkness thresholds)
        2 => {
            let v1 = v * inv_spacing;
            let v2 = u * inv_spacing;
            let p1 = (v1 - v1.floor()) - 0.5;
            let p2 = (v2 - v2.floor()) - 0.5;
            let h1 = d > 0.15 && p1.abs() < (d - 0.1) * 0.42;
            let h2 = d > 0.48 && p2.abs() < (d - 0.4) * 0.42;
            h1 || h2
        }
        // 3: Concentric Rings
        _ => {
            let dx = xf - cx;
            let dy = yf - cy;
            let r = (dx * dx + dy * dy).sqrt();
            let rp = r * inv_spacing;
            let ring = (rp - rp.floor()) - 0.5;
            ring.abs() < d * 0.48
        }
    };
    if ink { 0 } else { 255 }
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
    let inv_spacing = 1.0 / sp;
    let wave_freq = TAU / (sp * 2.4).max(4.0);
    let (sa, ca) = angle_deg.to_radians().sin_cos();
    let inv_255 = 1.0 / 255.0;
    let full_amount = amount >= 0.999;
    let src = surface.pixels();
    let mut out = src.to_vec();

    let shape = |lum: f32| -> f32 {
        let c = ((lum - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        1.0 - c
    };

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let yf = y as f32;
        let src_row = &src[y * w..(y + 1) * w];
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f32;
            let orig = src_row[x];
            let (r, g, b) = if color {
                (
                    eval_line_mod(
                        xf,
                        yf,
                        cx,
                        cy,
                        shape(orig.r as f32 * inv_255),
                        style,
                        inv_spacing,
                        wave_freq,
                        sa,
                        ca,
                    ),
                    eval_line_mod(
                        xf,
                        yf,
                        cx,
                        cy,
                        shape(orig.g as f32 * inv_255),
                        style,
                        inv_spacing,
                        wave_freq,
                        sa,
                        ca,
                    ),
                    eval_line_mod(
                        xf,
                        yf,
                        cx,
                        cy,
                        shape(orig.b as f32 * inv_255),
                        style,
                        inv_spacing,
                        wave_freq,
                        sa,
                        ca,
                    ),
                )
            } else {
                let v = eval_line_mod(
                    xf,
                    yf,
                    cx,
                    cy,
                    shape(luma_f32(orig)),
                    style,
                    inv_spacing,
                    wave_freq,
                    sa,
                    ca,
                );
                (v, v, v)
            };
            *slot = if full_amount {
                Rgba8::new(r, g, b, orig.a)
            } else {
                lerp_rgb_keep_alpha(orig, r, g, b, amount)
            };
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
    let max_x = w.saturating_sub(1) as i32;
    let src = surface.pixels();
    let mut out = src.to_vec();
    let max_idx = (levels.max(2) - 1) as f32;
    let inv_max_idx = 1.0 / max_idx;
    let spread = inv_max_idx * 1.15;
    let bit_mask = match bitplane_drop {
        0 => 0xffu8,
        1 => 0xfdu8,
        2 => 0xf9u8,
        _ => 0xf1u8,
    };
    let has_jitter = block_jitter > 0.001;
    let drop_bits = bitplane_drop > 0;
    let inv_255 = 1.0 / 255.0;
    let full_amount = amount >= 0.999;

    par_rows_mut(&mut out, w, h, |y, row_out| {
        let by = (y / 8) as u32;
        let line_jit = if has_jitter && hash_f32(0, y as u32, seed) < block_jitter * 0.45 {
            ((hash_f32(1, y as u32, seed) - 0.5) * 14.0 * block_jitter).round() as i32
        } else {
            0
        };
        let src_row = &src[y * w..(y + 1) * w];
        let g_jit = line_jit / 2;
        let bx_count = w.div_ceil(8);
        for bx in 0..bx_count {
            let (jx, jy) = if has_jitter {
                let bj = hash2_u32(bx as u32, by, seed);
                (
                    ((bj & 7) as f32 * block_jitter).round() as usize,
                    (((bj >> 3) & 7) as f32 * block_jitter).round() as usize,
                )
            } else {
                (0, 0)
            };
            let bayer_row = ((y + jy) & 7) * 8;
            let x0 = bx * 8;
            let x1 = (x0 + 8).min(w);
            for x in x0..x1 {
                let orig = src_row[x];
                let t = (BAYER_8X8[bayer_row + ((x + jx) & 7)] + 0.5) * (1.0 / 64.0) - 0.5;
                let xi = x as i32;
                let r_in = src_row[(xi - channel_offset + line_jit).clamp(0, max_x) as usize].r;
                let g_in = src_row[(xi + g_jit).clamp(0, max_x) as usize].g;
                let b_in = src_row[(xi + channel_offset + line_jit).clamp(0, max_x) as usize].b;

                let quant = |c: u8, bias: f32| -> u8 {
                    let v = (c as f32 * inv_255 + bias * spread).clamp(0.0, 1.0);
                    let mut q = to_u8(quantize_unit_fast(v, max_idx, inv_max_idx));
                    if drop_bits {
                        q &= bit_mask;
                    }
                    q
                };
                let qr = quant(r_in, t);
                let qg = quant(g_in, t * 0.92);
                let qb = quant(b_in, -t * 0.85);
                row_out[x] = if full_amount {
                    Rgba8::new(qr, qg, qb, orig.a)
                } else {
                    lerp_rgb_keep_alpha(orig, qr, qg, qb, amount)
                };
            }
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

    let (raw_taps, denom): (&[(i32, usize, f32)], f32) = match kernel {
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

    // Pre-divide tap weights once so inner loop does pure multiply-add.
    let inv_denom = 1.0 / denom;
    let mut taps_buf = [(0i32, 0usize, 0.0_f32); 12];
    let tap_count = raw_taps.len();
    for (i, &(dx, dy, wt)) in raw_taps.iter().enumerate() {
        taps_buf[i] = (dx, dy, wt * inv_denom);
    }
    let taps = &taps_buf[..tap_count];

    let max_idx = (levels.max(2) - 1) as f32;
    let inv_max_idx = 1.0 / max_idx;
    let inv_255 = 1.0 / 255.0;
    let full_amount = amount >= 0.999;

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
                let rf = (p.r as f32 * inv_255 + rows[0][b0]).clamp(0.0, 1.0);
                let gf = (p.g as f32 * inv_255 + rows[0][b0 + 1]).clamp(0.0, 1.0);
                let bf = (p.b as f32 * inv_255 + rows[0][b0 + 2]).clamp(0.0, 1.0);
                let qr = quantize_unit_fast(rf, max_idx, inv_max_idx);
                let qg = quantize_unit_fast(gf, max_idx, inv_max_idx);
                let qb = quantize_unit_fast(bf, max_idx, inv_max_idx);
                let er = rf - qr;
                let eg = gf - qg;
                let eb = bf - qb;
                for &(dx, dy, wt) in taps {
                    let tb = (bx as i32 + dx * dir) as usize * 3;
                    rows[dy][tb] += er * wt;
                    rows[dy][tb + 1] += eg * wt;
                    rows[dy][tb + 2] += eb * wt;
                }
                let (ru, gu, bu) = (to_u8(qr), to_u8(qg), to_u8(qb));
                out[idx] = if full_amount {
                    Rgba8::new(ru, gu, bu, p.a)
                } else {
                    lerp_rgb_keep_alpha(p, ru, gu, bu, amount)
                };
            } else {
                let lum = (luma_f32(p) + rows[0][bx]).clamp(0.0, 1.0);
                let ql = quantize_unit_fast(lum, max_idx, inv_max_idx);
                let err = lum - ql;
                for &(dx, dy, wt) in taps {
                    let tx = (bx as i32 + dx * dir) as usize;
                    rows[dy][tx] += err * wt;
                }
                let v = to_u8(ql);
                out[idx] = if full_amount {
                    Rgba8::new(v, v, v, p.a)
                } else {
                    lerp_rgb_keep_alpha(p, v, v, v, amount)
                };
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

    #[test]
    fn fast_dct8_roundtrip_matches_identity() {
        let mut block = [0.0_f32; 64];
        for i in 0..64 {
            block[i] = (hash_f32(i as u32, 42, 7) - 0.5) * 255.0;
        }
        let orig = block;
        dct8_2d(&mut block);
        idct8_2d(&mut block);
        let max_err = block
            .iter()
            .zip(orig.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_err < 1e-4,
            "fast 8x8 DCT/IDCT roundtrip error too large: {max_err}"
        );
    }

    #[test]
    fn domain_warp_analytical_curl_matches_finite_difference() {
        let eps = 1e-3_f32;
        let pts = [(0.31_f32, 0.77_f32), (1.42, 0.19), (2.15, 3.08), (-0.73, 1.54)];
        for &(x, y) in &pts {
            let (v, gx, gy) = fbm_2d_grad(x, y, 3, 1);
            let v_ref = fbm_2d(x, y, 3, 1);
            assert!((v - v_ref).abs() < 1e-4, "value mismatch: {v} vs {v_ref}");
            let fd_x = (fbm_2d(x + eps, y, 3, 1) - fbm_2d(x - eps, y, 3, 1)) / (2.0 * eps);
            let fd_y = (fbm_2d(x, y + eps, 3, 1) - fbm_2d(x, y - eps, 3, 1)) / (2.0 * eps);
            assert!(
                (gx - fd_x).abs() < 1e-2 && (gy - fd_y).abs() < 1e-2,
                "gradient mismatch at ({x}, {y}): analytical=({gx}, {gy}) vs fd=({fd_x}, {fd_y})"
            );
        }
    }

    #[test]
    fn crt_phosphor_carries_alpha_on_transparent_canvas() {
        let w = 96u32;
        let h = 96u32;
        let mut pixels = vec![Rgba8::new(0, 0, 0, 0); (w * h) as usize];
        // Horizontal band near top edge: v_hold + curvature must carry opaque alpha downward.
        for y in 4..20 {
            for x in 16..80 {
                pixels[(y * w + x) as usize] = Rgba8::new(0, 240, 220, 255);
            }
        }
        let s = Surface::from_pixels(w, h, pixels).expect("crt alpha scene");
        let out = crt_phosphor(&s, 0, 0.35, 0.3, 2, 0.2, 0.45, 1.0);
        let mut shifted_opaque = 0usize;
        for y in 45..70 {
            for x in 20..76 {
                if out.pixels()[(y * w + x) as usize].a > 0 {
                    shifted_opaque += 1;
                }
            }
        }
        assert!(
            shifted_opaque > 200,
            "expected CRT curvature/v-hold to carry alpha onto transparent canvas, got {shifted_opaque}"
        );
    }

    #[test]
    fn pixel_melt_preserves_thin_lines_on_large_canvas() {
        let w = 512u32;
        let h = 512u32;
        let mut pixels = vec![Rgba8::new(10, 10, 15, 255); (w * h) as usize];
        // 1-px bright horizontal line at y = 20 across the whole 512px width.
        for x in 0..w {
            pixels[(20 * w + x) as usize] = Rgba8::new(255, 245, 180, 255);
        }
        let s = Surface::from_pixels(w, h, pixels).expect("thin line scene");
        let out = pixel_melt(&s, 0.55, 0.5, 3, 90.0, false, 1);
        // Every column must drip continuously downward without a single dark gap over the first 25 px.
        for x in 0..w {
            for y in 20..45 {
                let p = out.pixels()[(y * w + x) as usize];
                assert!(
                    p.r > 200,
                    "expected continuous melt drip without gaps at ({x}, {y}), got {p:?}"
                );
            }
        }
    }

    #[test]
    #[ignore = "manual 1080p release benchmark"]
    fn bench_1080p_glitch_art_effects() {
        let s = synthetic_scene(1920, 1080, 210);
        let run = |name: &str, f: &dyn Fn() -> Surface| {
            let t0 = std::time::Instant::now();
            let out = f();
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            std::hint::black_box(out.pixels()[0]);
            println!("{name:24} {ms:8.2} ms");
        };
        println!("--- 1920x1080 release benchmark ---");
        run("cyberpsychosis", &|| {
            crate::glitch_effects::cyberpsychosis_in_bounds(
                &s,
                None,
                0,
                0,
                0.5,
                0.5,
                0.30,
                0.34,
                14,
                0.88,
                35.0,
                0.25,
                1,
            )
        });
        run("databend_m0_shift", &|| databend(&s, 0, 0.45, 32, 0.35, 1));
        run("databend_m1_bitflip", &|| databend(&s, 1, 0.45, 32, 0.35, 1));
        run("databend_m2_echo", &|| databend(&s, 2, 0.45, 32, 0.35, 1));
        run("databend_m3_phaser", &|| databend(&s, 3, 0.45, 32, 0.35, 1));
        run("databend_m4_rowsync", &|| databend(&s, 4, 0.45, 32, 0.35, 1));
        run("jpeg_crush", &|| jpeg_crush(&s, 12, 2, 0.30, 2, 1));
        run("datamosh", &|| datamosh(&s, 16, 0.65, 0, 25.0, 5, 1));
        run("slit_scan_h", &|| slit_scan(&s, 0, 0.50, 0, 0.15, 4.0, 1.0));
        run("slit_scan_v", &|| slit_scan(&s, 1, 0.50, 0, 0.15, 4.0, 1.0));
        run("slit_scan_r", &|| slit_scan(&s, 2, 0.50, 0, 0.15, 4.0, 1.0));
        run("crt_phosphor", &|| crt_phosphor(&s, 0, 0.28, 0.45, 2, 0.35, 0.0, 1.0));
        run("interlace_tear", &|| interlace_tear(&s, 10, 1, 0.35, 0.25, false, 1));
        run("ntsc_phase", &|| ntsc_phase(&s, 48.0, 0.55, 8, 0.35, 0.85, 1));
        run("domain_warp_curl", &|| domain_warp(&s, 32.0, 4.0, 3, 2, true, 1));
        run("domain_warp_fbm", &|| domain_warp(&s, 32.0, 4.0, 3, 2, false, 1));
        run("shatter_glass", &|| shatter_glass(&s, 42, 0.45, 0.25, 0.40, 0.35, 1));
        run("pixel_melt_vert", &|| pixel_melt(&s, 0.55, 0.35, 3, 90.0, false, 1));
        run("pixel_melt_diag", &|| pixel_melt(&s, 0.55, 0.35, 3, 45.0, false, 1));
        run("droste", &|| droste(&s, 0.25, 0.90, 1, 0.0, 1.0, 1.0));
        run("rolling_shutter", &|| rolling_shutter(&s, 0.25, 0.35, 3.5, 0.0, false, false));
        run("riemersma_dither", &|| riemersma_dither(&s, 2, 16, 0.125, false, 1.0));
        run("clustered_dot_cmyk", &|| clustered_dot(&s, 2, 2, 15.0, 0.20, 1.0));
        run("line_mod_dither_wave", &|| line_mod_dither(&s, 1, 6, 0.0, 1.25, false, 1.0));
        run("glitch_dither", &|| glitch_dither(&s, 3, 0.55, 4, 1, 1.0, 1));
        run("error_diffuse_jjn", &|| error_diffuse_dither(&s, 0, 2, true, false, 1.0));
    }
}
