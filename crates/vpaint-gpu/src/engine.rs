//! `wgpu`-based compositor for 4nd3r_4r_sp3ll.
//!
//! The engine keeps one `Rgba8Unorm` texture per visible layer, two ping-pong
//! `Rgba8Unorm` accumulator textures and one `Rgba8UnormSrgb` display texture.
//! [`GpuEngine::composite`] re-uploads the visible layers, runs one compute
//! dispatch per layer (see `shaders/blend.wgsl`) and copies the final
//! accumulator into the display texture, which egui/eframe samples directly.
//! All textures are re-created when the document size changes.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Waker};

use vpaint_core::{
    BLACK_AND_WHITE_DEFAULT_BLUE, BLACK_AND_WHITE_DEFAULT_GREEN, BLACK_AND_WHITE_DEFAULT_RED,
    Document, EffectSpec, LayerId, LayerRevision, MAX_GAUSSIAN_RADIUS, Rect, Rgba8, Surface,
    auto_level_channel_stats, blend_amount_byte, curves_lut, gaussian_kernel, levels_lut, luma,
    posterize_lut, sanitize_bayer_levels, sanitize_bevel_angle, sanitize_bevel_strength,
    sanitize_block_amount, sanitize_block_cell, sanitize_chromatic_offset,
    sanitize_colorize_amount, sanitize_colorize_hue, sanitize_colorize_saturation,
    sanitize_dents_depth, sanitize_dents_scale, sanitize_fractal_zoom, sanitize_frosted_radius,
    sanitize_halftone_cell, sanitize_julia_angle, sanitize_julia_iterations, sanitize_kaleido_tile,
    sanitize_lens_amount, sanitize_mandelbrot_center_x, sanitize_mandelbrot_center_y,
    sanitize_mirror_axis, sanitize_offset, sanitize_polar_inversion_amount,
    sanitize_reduce_noise_radius, sanitize_reduce_noise_strength, sanitize_ripple_amplitude,
    sanitize_ripple_wavelength, sanitize_scanline_spacing, sanitize_scanline_strength,
    sanitize_shear, sanitize_slice_amount, sanitize_slice_band, sanitize_soften_amount,
    sanitize_solarize_threshold, sanitize_vibrance_amount, sanitize_wave_amplitude,
    sanitize_wave_wavelength,
};

use crate::error::GpuError;

mod adjustments;
mod ai_resources;
mod ai_restore;
mod ai_upscale;

/// Size of the `LayerParams` uniform struct (8x 32-bit fields = 32 bytes).
const PARAMS_SIZE: u64 = 48;
/// Maximum number of VRAM frame/ghost textures retained in `onion_cache`.
const MAX_ONION_CACHE_TEXTURES: usize = 32;
/// Maximum total VRAM budget (256 MiB) for cached timeline frame/ghost textures.
const MAX_ONION_CACHE_BYTES: usize = 512 * 1024 * 1024;
/// Size of the `EffectParams` uniform struct (`u32`, 4x `f32`, 3x pad).
const EFFECT_PARAMS_SIZE: u64 = 32;
/// Number of entries in the per-channel u8 effect LUT (Levels/Posterize).
const EFFECT_LUT_ENTRIES: usize = 256;
/// The LUT is uploaded as `u32` so the shader can bind `array<u32>`.
const EFFECT_LUT_SIZE: u64 = (EFFECT_LUT_ENTRIES as u64) * 4;
/// Size of the `BlurParams` uniform struct (`vec2<i32>`, `i32`, `i32`).
const BLUR_PARAMS_SIZE: u64 = 16;
/// Size of the `NeighborhoodParams` uniform struct (32 bytes: see the struct).
const NEIGHBORHOOD_PARAMS_SIZE: u64 = 32;
/// Per-step RadialBlur/ZoomBlur values in the separate storage buffer.
const NEIGHBORHOOD_ROTATION_SIZE: u64 = 32 * 4;
/// Size of the `GlowParams` uniform struct (`f32` + 3x pad).
const GLOW_PARAMS_SIZE: u64 = 16;
/// Size of the `DropShadowParams` uniform struct (`vec2<i32>`, `f32`, pad,
/// `vec4<f32>`).
const DROP_SHADOW_PARAMS_SIZE: u64 = 32;
/// Must match `@workgroup_size(8, 8)` in `shaders/blend.wgsl`/`effect.wgsl`.
const WORKGROUP_SIZE: u32 = 8;
/// Hard upper bound from `docs/API-CONTRACT.md` (vpaint-io max. image size).
const MAX_CANVAS_DIMENSION: u32 = 16_384;

const SHADER_SRC: &str = include_str!("../shaders/blend.wgsl");
const EFFECT_SHADER_SRC: &str = include_str!("../shaders/effect.wgsl");
const PALETTE_MAP_SHADER_SRC: &str = include_str!("../shaders/palette_map.wgsl");
const GRADIENT_MAP_SHADER_SRC: &str = include_str!("../shaders/gradient_map.wgsl");
const BLUR_SHADER_SRC: &str = include_str!("../shaders/blur.wgsl");
const BLUR32_SHADER_SRC: &str = include_str!("../shaders/blur32.wgsl");
const NEIGHBORHOOD_SHADER_SRC: &str = include_str!("../shaders/neighborhood.wgsl");
const GLOW_SHADER_SRC: &str = include_str!("../shaders/glow.wgsl");
const DROP_SHADOW_SHADER_SRC: &str = include_str!("../shaders/drop_shadow.wgsl");

const ACCUMULATOR_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::STORAGE_BINDING
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);
const LAYER_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::TEXTURE_BINDING.union(wgpu::TextureUsages::COPY_DST);
const EFFECT_SOURCE_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::TEXTURE_BINDING
    .union(wgpu::TextureUsages::STORAGE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);
const EFFECT_OUTPUT_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::TEXTURE_BINDING
    .union(wgpu::TextureUsages::STORAGE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);
// Blur ping-pong textures serve as both storage target and sampled source.
const EFFECT_PING_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::STORAGE_BINDING
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_DST)
    .union(wgpu::TextureUsages::COPY_SRC);
// f32 blur accumulators for Glow (no copy needed).
const GLOW_BLUR_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::STORAGE_BINDING.union(wgpu::TextureUsages::TEXTURE_BINDING);
// Outline dilation mask: written by the neighborhood pass, sampled by the
// combine pass.
const OUTLINE_MASK_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::STORAGE_BINDING.union(wgpu::TextureUsages::TEXTURE_BINDING);
// `Rgba8UnormSrgb` is an egui requirement (see docs/API-CONTRACT.md).
// `COPY_SRC` is only used by the headless read-back tests.
const DISPLAY_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::TEXTURE_BINDING
    .union(wgpu::TextureUsages::COPY_DST)
    .union(wgpu::TextureUsages::COPY_SRC);

/// `std140`-compatible uniform block; must match `LayerParams` in blend.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct LayerParams {
    mode: u32,
    first: u32,
    has_layer: u32,
    opacity: f32,
    tint_r: u32,
    tint_g: u32,
    tint_b: u32,
    tint_enabled: u32,
    origin_x: u32,
    origin_y: u32,
    region_w: u32,
    region_h: u32,
}

impl LayerParams {
    const fn untinted(mode: u32, first: u32, has_layer: u32, opacity: f32) -> Self {
        Self {
            mode,
            first,
            has_layer,
            opacity,
            tint_r: 0,
            tint_g: 0,
            tint_b: 0,
            tint_enabled: 0,
            origin_x: 0,
            origin_y: 0,
            region_w: 0,
            region_h: 0,
        }
    }

    const fn with_region(mut self, origin_x: u32, origin_y: u32, region_w: u32, region_h: u32) -> Self {
        self.origin_x = origin_x;
        self.origin_y = origin_y;
        self.region_w = region_w;
        self.region_h = region_h;
        self
    }

    const fn with_tint(
        mode: u32,
        first: u32,
        has_layer: u32,
        opacity: f32,
        tint: Option<[u8; 3]>,
    ) -> Self {
        match tint {
            Some([r, g, b]) => Self {
                mode,
                first,
                has_layer,
                opacity,
                tint_r: r as u32,
                tint_g: g as u32,
                tint_b: b as u32,
                tint_enabled: 1,
                origin_x: 0,
                origin_y: 0,
                region_w: 0,
                region_h: 0,
            },
            None => Self::untinted(mode, first, has_layer, opacity),
        }
    }

    const fn for_layer(
        mode: u32,
        first: u32,
        has_layer: u32,
        opacity: f32,
        greyout: Option<[u8; 3]>,
    ) -> Self {
        match greyout {
            Some([r, g, b]) => Self {
                mode,
                first,
                has_layer,
                opacity,
                tint_r: r as u32,
                tint_g: g as u32,
                tint_b: b as u32,
                tint_enabled: 2,
                origin_x: 0,
                origin_y: 0,
                region_w: 0,
                region_h: 0,
            },
            None => Self::untinted(mode, first, has_layer, opacity),
        }
    }
}

/// `std140`-compatible uniform block; must match `EffectParams` in effect.wgsl.
///
/// `p0..p3` are interpreted per mode (already sanitized by the CPU side):
/// * mode 2 `BrightnessContrast`: `p0 = brightness`, `p1 = contrast`
/// * mode 5 `Levels`: `p0 = black`, `p1 = white`, `p2 = gamma`
/// * mode 6 `Posterize`: `p0 = levels`
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct EffectParams {
    mode: u32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
    // AutoLevel: per-channel (min, span) for B in m0/m1 (R/G use p0..p3).
    m0: f32,
    m1: f32,
    // Clouds: the wrapping hash seed.
    seed: u32,
}

impl EffectParams {
    /// Maps an [`EffectSpec`] to shader uniforms.
    ///
    /// The spec is sanitized with `vpaint_core::EffectSpec::sanitized()` before
    /// it reaches the shader, so the GPU computes the same values as
    /// `apply_effect_pixel`. The mode id comes from `EffectSpec::mode_id()`,
    /// which is the stable numeric contract shared with `effect.wgsl`.
    fn from_spec(spec: &EffectSpec) -> Self {
        let sanitized = spec.sanitized();
        let mut params = Self {
            mode: sanitized.mode_id(),
            p0: 0.0,
            p1: 0.0,
            p2: 0.0,
            p3: 0.0,
            m0: 0.0,
            m1: 0.0,
            seed: 0,
        };
        match sanitized {
            EffectSpec::BrightnessContrast {
                brightness,
                contrast,
            } => {
                params.p0 = brightness;
                params.p1 = contrast;
            }
            EffectSpec::Levels {
                black,
                white,
                gamma,
            } => {
                params.p0 = black;
                params.p1 = white;
                params.p2 = gamma;
            }
            EffectSpec::Posterize { levels } => {
                params.p0 = levels as f32;
            }
            EffectSpec::Pixelate { size } => {
                params.p0 = size as f32;
            }
            EffectSpec::EdgeDetect { strength } => {
                params.p0 = strength;
            }
            EffectSpec::Threshold { level } => {
                params.p0 = level;
            }
            EffectSpec::Noise { amount, monochrome } => {
                params.p0 = amount;
                params.p1 = if monochrome { 1.0 } else { 0.0 };
            }
            EffectSpec::Sharpen { amount } => {
                params.p0 = amount;
            }
            EffectSpec::Emboss { amount } => {
                params.p0 = amount;
            }
            EffectSpec::HueSaturation {
                hue,
                saturation,
                lightness,
            } => {
                params.p0 = hue;
                params.p1 = saturation;
                params.p2 = lightness;
            }
            EffectSpec::Exposure { amount } => {
                // Precompute the CPU factor `2^amount` so the GPU does not
                // depend on its own powf/exp2 implementation.
                params.p0 = 2.0f32.powf(amount);
            }
            EffectSpec::TemperatureTint { temperature, tint } => {
                // Precompute the same factors the CPU reference uses so the
                // shader only multiplies and cannot fuse the factor math.
                params.p0 = 1.0 + 0.3 * temperature;
                params.p1 = 1.0 + 0.3 * tint;
                params.p2 = 1.0 - 0.3 * temperature;
            }
            EffectSpec::Desaturate { amount } => {
                params.p0 = amount;
            }
            EffectSpec::Vignette { amount, radius } => {
                params.p0 = amount;
                params.p1 = radius;
            }
            EffectSpec::Clouds { scale, seed } => {
                params.p0 = scale;
                params.seed = seed;
            }
            EffectSpec::BlackAndWhite { red, green, blue } => {
                // Resolve the weights and their sum on the CPU, including the
                // `sum <= f32::EPSILON` fallback to the Rec.601 defaults, so the
                // shader only evaluates the weighted grey value.
                let mut weights = [red, green, blue];
                let mut sum = weights[0] + weights[1] + weights[2];
                if sum <= f32::EPSILON {
                    weights = [
                        BLACK_AND_WHITE_DEFAULT_RED,
                        BLACK_AND_WHITE_DEFAULT_GREEN,
                        BLACK_AND_WHITE_DEFAULT_BLUE,
                    ];
                    sum = weights[0] + weights[1] + weights[2];
                }
                params.p0 = weights[0];
                params.p1 = weights[1];
                params.p2 = weights[2];
                params.p3 = sum;
            }
            EffectSpec::RedEyeRemoval { amount } => {
                params.p0 = amount;
            }
            EffectSpec::ColorBalance {
                cyan_red,
                magenta_green,
                yellow_blue,
            } => {
                params.p0 = cyan_red;
                params.p1 = magenta_green;
                params.p2 = yellow_blue;
            }
            EffectSpec::HighlightsShadows {
                highlights,
                shadows,
            } => {
                params.p0 = highlights;
                params.p1 = shadows;
            }
            EffectSpec::Lens { amount } => {
                params.p0 = sanitize_lens_amount(amount);
            }
            EffectSpec::Dents { scale, depth } => {
                params.p0 = sanitize_dents_scale(scale);
                params.p1 = sanitize_dents_depth(depth);
            }
            EffectSpec::PolarInversion { amount } => {
                params.p0 = sanitize_polar_inversion_amount(amount);
            }
            EffectSpec::Solarize { threshold } => {
                params.p0 = sanitize_solarize_threshold(threshold);
            }
            EffectSpec::Vibrance { amount } => {
                params.p0 = sanitize_vibrance_amount(amount);
            }
            EffectSpec::Colorize {
                hue,
                saturation,
                amount,
            } => {
                params.p0 = sanitize_colorize_hue(hue);
                params.p1 = sanitize_colorize_saturation(saturation);
                params.p2 = sanitize_colorize_amount(amount);
            }
            EffectSpec::Scanlines { spacing, strength } => {
                params.p0 = sanitize_scanline_spacing(spacing) as f32;
                params.p1 = sanitize_scanline_strength(strength);
            }
            EffectSpec::ChromaticAberration { offset } => {
                params.p0 = sanitize_chromatic_offset(offset);
            }
            EffectSpec::FrostedGlass { radius, seed } => {
                params.p0 = sanitize_frosted_radius(radius) as f32;
                params.seed = seed;
            }
            EffectSpec::Wave {
                wavelength,
                amplitude,
            } => {
                params.p0 = sanitize_wave_wavelength(wavelength) as f32;
                params.p1 = sanitize_wave_amplitude(amplitude) as f32;
            }
            EffectSpec::Kaleidoscope { tile, amount } => {
                params.p0 = sanitize_kaleido_tile(tile) as f32;
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::Halftone { cell, strength } => {
                params.p0 = sanitize_halftone_cell(cell) as f32;
                params.seed = u32::from(blend_amount_byte(strength));
            }
            EffectSpec::Duotone {
                shadow_r,
                shadow_g,
                shadow_b,
                highlight_r,
                highlight_g,
                highlight_b,
                amount,
            } => {
                params.p0 = f32::from(shadow_r);
                params.p1 = f32::from(shadow_g);
                params.p2 = f32::from(shadow_b);
                params.p3 = f32::from(highlight_r);
                params.m0 = f32::from(highlight_g);
                params.m1 = f32::from(highlight_b);
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::Slice { band, amount, seed } => {
                params.p0 = sanitize_slice_band(band) as f32;
                params.p1 = sanitize_slice_amount(amount) as f32;
                params.seed = seed;
            }
            EffectSpec::Thermal { amount } => {
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::Mirror { axis, amount } => {
                params.p0 = sanitize_mirror_axis(axis) as f32;
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::Offset { dx, dy } => {
                params.p0 = sanitize_offset(dx) as f32;
                params.p1 = sanitize_offset(dy) as f32;
            }
            EffectSpec::Shear { amount } => {
                params.p0 = sanitize_shear(amount) as f32;
            }
            EffectSpec::Ripple {
                wavelength,
                amplitude,
            } => {
                params.p0 = sanitize_ripple_wavelength(wavelength) as f32;
                params.p1 = sanitize_ripple_amplitude(amplitude) as f32;
            }
            EffectSpec::Bayer { levels, amount } => {
                params.p0 = sanitize_bayer_levels(levels) as f32;
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::BlueNoise {
                levels,
                amount,
                color,
            } => {
                params.p0 = levels.clamp(2, 4) as f32;
                params.p1 = if color { 1.0 } else { 0.0 };
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::BlockShift { cell, amount, seed } => {
                params.p0 = sanitize_block_cell(cell) as f32;
                params.p1 = sanitize_block_amount(amount) as f32;
                params.seed = seed;
            }
            EffectSpec::SplitTone {
                shadow_r,
                shadow_g,
                shadow_b,
                highlight_r,
                highlight_g,
                highlight_b,
                amount,
            } => {
                params.p0 = f32::from(shadow_r);
                params.p1 = f32::from(shadow_g);
                params.p2 = f32::from(shadow_b);
                params.p3 = f32::from(highlight_r);
                params.m0 = f32::from(highlight_g);
                params.m1 = f32::from(highlight_b);
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::BleachBypass { amount }
            | EffectSpec::Cyanotype { amount }
            | EffectSpec::NightVision { amount } => {
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::HighlightStreak {
                length,
                threshold,
                decay,
                axis,
            } => {
                params.p0 = vpaint_core::glitch_effects::sanitize_highlight_length(length) as f32;
                params.p1 = f32::from(threshold);
                params.p2 = f32::from(decay);
                params.p3 = vpaint_core::glitch_effects::sanitize_highlight_axis(axis) as f32;
            }
            EffectSpec::TrackingTear {
                band,
                chance,
                amount,
                bar,
                skew,
                wrap,
                seed,
            } => {
                params.p0 = vpaint_core::glitch_effects::sanitize_tracking_band(band) as f32;
                params.p1 = vpaint_core::glitch_effects::sanitize_tracking_amount(amount) as f32;
                params.p2 = f32::from(chance);
                params.p3 = f32::from(vpaint_core::glitch_effects::sanitize_tracking_bar(bar));
                params.m0 = f32::from(vpaint_core::glitch_effects::sanitize_tracking_skew(skew));
                params.m1 = f32::from(vpaint_core::glitch_effects::sanitize_tracking_wrap(wrap));
                params.seed = seed;
            }
            EffectSpec::RgbSplit {
                rx,
                ry,
                gx,
                gy,
                bx,
                by,
            } => {
                params.p0 = vpaint_core::glitch_effects::sanitize_rgb_split(rx) as f32;
                params.p1 = vpaint_core::glitch_effects::sanitize_rgb_split(ry) as f32;
                params.p2 = vpaint_core::glitch_effects::sanitize_rgb_split(gx) as f32;
                params.p3 = vpaint_core::glitch_effects::sanitize_rgb_split(gy) as f32;
                params.m0 = vpaint_core::glitch_effects::sanitize_rgb_split(bx) as f32;
                params.m1 = vpaint_core::glitch_effects::sanitize_rgb_split(by) as f32;
            }
            EffectSpec::ChromaBleed { radius, subsample } => {
                params.p0 = vpaint_core::glitch_effects::sanitize_chroma_radius(radius) as f32;
                params.p1 = f32::from(vpaint_core::glitch_effects::sanitize_chroma_subsample(
                    subsample,
                ));
            }
            EffectSpec::EchoTrail {
                dx,
                dy,
                count,
                decay,
            } => {
                params.p0 = vpaint_core::glitch_effects::sanitize_echo_offset(dx) as f32;
                params.p1 = vpaint_core::glitch_effects::sanitize_echo_offset(dy) as f32;
                params.p2 = vpaint_core::glitch_effects::sanitize_echo_count(count) as f32;
                params.p3 = f32::from(decay);
            }
            EffectSpec::EdgeDisplace {
                amount,
                threshold,
                max_shift,
                axis,
            } => {
                params.p0 = vpaint_core::glitch_effects::sanitize_edge_amount(amount) as f32;
                params.p1 = f32::from(threshold);
                params.p2 = vpaint_core::glitch_effects::sanitize_edge_shift(max_shift) as f32;
                params.p3 = vpaint_core::glitch_effects::sanitize_edge_axis(axis) as f32;
            }
            EffectSpec::MacroblockCopy {
                cell,
                chance,
                amount,
                seed,
            } => {
                params.p0 = vpaint_core::glitch_effects::sanitize_macro_cell(cell) as f32;
                params.p1 = f32::from(chance);
                params.p2 = vpaint_core::glitch_effects::sanitize_macro_amount(amount) as f32;
                params.seed = seed;
            }
            EffectSpec::BitCrush {
                shift_r,
                shift_g,
                shift_b,
                mask,
                xor_x,
                xor_y,
                amount,
            } => {
                params.p0 = f32::from(vpaint_core::glitch_effects::sanitize_bit_shift(shift_r));
                params.p1 = f32::from(vpaint_core::glitch_effects::sanitize_bit_shift(shift_g));
                params.p2 = f32::from(vpaint_core::glitch_effects::sanitize_bit_shift(shift_b));
                params.p3 = f32::from(mask);
                params.m0 = f32::from(xor_x);
                params.m1 = f32::from(xor_y);
                params.seed = u32::from(blend_amount_byte(amount));
            }
            EffectSpec::SignalDropout {
                chance,
                max_bars,
                max_width,
                mode,
                seed,
                axis,
            } => {
                params.p0 = f32::from(chance);
                params.p1 = f32::from(vpaint_core::glitch_effects::sanitize_dropout_bars(max_bars));
                params.p2 = vpaint_core::glitch_effects::sanitize_dropout_width(max_width) as f32;
                params.p3 = vpaint_core::glitch_effects::sanitize_dropout_mode(mode) as f32;
                params.m0 = vpaint_core::glitch_effects::sanitize_dropout_axis(axis) as f32;
                params.seed = seed;
            }
            _ => {}
        };
        params
    }
}

/// Returns the CPU-computed 256-entry LUT for the quantizing effects
/// (`Levels`, `Posterize`). The GPU indexes this LUT, which makes those effects
/// bit-exact with the CPU reference.
fn effect_lut(spec: &EffectSpec) -> Option<[u8; EFFECT_LUT_ENTRIES]> {
    match *spec {
        EffectSpec::Levels {
            black,
            white,
            gamma,
        } => Some(levels_lut(black, white, gamma)),
        EffectSpec::Posterize { levels } => Some(posterize_lut(levels)),
        EffectSpec::Curves { points } => Some(curves_lut(points)),
        _ => None,
    }
}

/// `std140`-compatible uniform block; must match `BlurParams` in blur.wgsl/blur32.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct BlurParams {
    /// (1, 0) for the horizontal pass, (0, 1) for the vertical pass.
    direction: [i32; 2],
    /// Integer kernel radius; the taps buffer holds `radius + 1` weights.
    radius: i32,
    /// When non-zero (`blur32.wgsl` only), samples source alpha into RGB
    /// directly so DropShadow avoids building/uploading a CPU Rgba32Float mask.
    source_alpha_as_rgb: i32,
}

/// `std140`-compatible uniform block; must match `NeighborhoodParams` in
/// neighborhood.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct NeighborhoodParams {
    /// Effect mode: 7 Pixelate, 8 EdgeDetect, 11 Sharpen, 12 Emboss,
    /// 15 OilPaint, 16 MotionBlur, 17 PencilSketch.
    mode: u32,
    /// Pixelate block size (2..=64), OilPaint brush size (1..=8) or
    /// MotionBlur tap radius `d` (0..=64).
    block_size: u32,
    /// Scalar parameter: EdgeDetect strength (0..=4), Sharpen/Emboss amount
    /// (0..=2) or PencilSketch strength (0..=4); sanitized by the CPU side.
    strength: f32,
    _padding: u32,
    /// MotionBlur direction `(cos(angle), sin(angle))`, computed by the CPU so
    /// the tap offsets match the CPU reference bit for bit.
    direction: [f32; 2],
    _padding2: [f32; 2],
}

/// `std140`-compatible uniform block; must match `GlowParams` in glow.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct GlowParams {
    /// Screen-blend intensity, sanitized by the CPU side to `0..=4`.
    intensity: f32,
    _padding: [u32; 3],
}

/// `std140`-compatible uniform block; must match `DropShadowParams` in
/// drop_shadow.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct DropShadowParams {
    offset: [i32; 2],
    opacity: f32,
    _padding: f32,
    color: [f32; 4],
}

/// Geometry and readback layout shared by the GPU effect compute paths.
#[derive(Clone, Copy, Debug)]
struct EffectTarget {
    width: u32,
    height: u32,
    padded_row: u64,
    readback_size: u64,
}

/// Sanitized DropShadow parameters (compact argument bundle for the GPU path).
#[derive(Clone, Copy, Debug)]
struct DropShadowSettings {
    offset_x: i32,
    offset_y: i32,
    radius: f32,
    opacity: f32,
    color: Rgba8,
}

/// A texture together with its default (full-resource) view.
struct GpuTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl GpuTexture {
    fn new(
        device: &wgpu::Device,
        label: &str,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view }
    }

    fn size(&self) -> (u32, u32) {
        let extent = self.texture.size();
        (extent.width, extent.height)
    }
}

/// Cached GPU texture of one layer surface.
struct CachedLayerTexture {
    /// Structural surface/mask/group revision; no full-surface byte hashing.
    revision: LayerRevision,
    width: u32,
    height: u32,
    texture: GpuTexture,
    bind_groups: [Option<wgpu::BindGroup>; 2],
    bind_gen: u64,
}

/// Cached GPU texture of one composited timeline frame / onion-skin ghost surface.
/// Keyed by globally unique `SurfaceRevision` (`identity` + `generation`), so
/// neighbor frames stay resident in VRAM across active brush strokes, opacity
/// slider drags, frame flips, and loop playback.
struct CachedOnionTexture {
    revision: vpaint_core::SurfaceRevision,
    width: u32,
    height: u32,
    last_used: u64,
    texture: GpuTexture,
    bind_groups: [Option<wgpu::BindGroup>; 2],
    bind_gen: u64,
}

/// One onion-skin ghost frame to blend over the active frame on the GPU.
#[derive(Clone, Copy, Debug)]
pub struct OnionGhost<'a> {
    pub surface: &'a Surface,
    pub opacity: f32,
    pub tint: Option<[u8; 3]>,
}

/// Dirty rectangle for [`GpuEngine::composite_with_partial`]: only this region
/// of the cached texture of `layer_id` is re-uploaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartialUpload {
    pub layer_id: LayerId,
    pub rect: Rect,
}

/// Clamps a dirty rect to a `width x height` surface; `None` when nothing
/// remains (empty, inverted or fully outside).
fn clip_rect_to_surface(rect: Rect, width: u32, height: u32) -> Option<Rect> {
    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let x0 = i64::from(rect.x).max(0);
    let y0 = i64::from(rect.y).max(0);
    let x1 = (i64::from(rect.x) + i64::from(rect.width)).min(i64::from(width));
    let y1 = (i64::from(rect.y) + i64::from(rect.height)).min(i64::from(height));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Rect::new(
        x0 as i32,
        y0 as i32,
        (x1 - x0) as u32,
        (y1 - y0) as u32,
    ))
}

/// CPU-precomputed axis maps for the fractal modes: the first `width` entries
/// are `(x - cx) / scale / zoom`, the next `height` entries the same for `y`.
/// Computing them here (same f32 operation order as the core) keeps the chaotic
/// iteration mapping bit-identical, which GPU division cannot guarantee.
fn fractal_axis_maps(width: u32, height: u32, zoom: f32) -> Vec<f32> {
    let centre_x = (width as f32 - 1.0) / 2.0;
    let centre_y = (height as f32 - 1.0) / 2.0;
    let scale = width.min(height) as f32 / 2.0;
    let mut maps = Vec::with_capacity(width as usize + height as usize);
    for x in 0..width {
        maps.push((x as f32 - centre_x) / scale / zoom);
    }
    for y in 0..height {
        maps.push((y as f32 - centre_y) / scale / zoom);
    }
    maps
}

/// GPU compositor for one eframe/egui `wgpu` device.
///
/// Created from the `Arc<wgpu::Device>`/`Arc<wgpu::Queue>` that eframe's
/// `RenderState` provides. Every [`Self::composite`] call synchronously uploads
/// the visible layers and submits one compute command buffer; there is no
/// separate render thread (see `docs/ARCHITECTURE.md`).
pub struct GpuEngine {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pipeline: wgpu::ComputePipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    effect_pipeline: wgpu::ComputePipeline,
    palette_map_pipeline: wgpu::ComputePipeline,
    gradient_map_pipeline: wgpu::ComputePipeline,
    effect_bind_group_layout: wgpu::BindGroupLayout,
    effect_uniform_buffer: wgpu::Buffer,
    /// 256-entry per-channel LUT for the quantizing effects (Levels/Posterize).
    effect_lut_buffer: wgpu::Buffer,
    /// Fractal axis maps (or zero padding) for the pointwise shader.
    effect_aux_buffer: wgpu::Buffer,
    effect_aux_capacity: u64,
    blur_h_pipeline: wgpu::ComputePipeline,
    blur_v_pipeline: wgpu::ComputePipeline,
    blur_bind_group_layout: wgpu::BindGroupLayout,
    // Two uniform blocks (horizontal/vertical) addressed via dynamic offset.
    blur_uniform_buffer: wgpu::Buffer,
    // Normalized 1-D Gaussian taps uploaded by the CPU reference.
    blur_weights_buffer: wgpu::Buffer,
    blur32_h_pipeline: wgpu::ComputePipeline,
    blur32_v_pipeline: wgpu::ComputePipeline,
    blur32_bind_group_layout: wgpu::BindGroupLayout,
    neighborhood_pipeline: wgpu::ComputePipeline,
    median_pipeline: wgpu::ComputePipeline,
    neighborhood_bind_group_layout: wgpu::BindGroupLayout,
    neighborhood_uniform_buffer: wgpu::Buffer,
    neighborhood_rotation_buffer: wgpu::Buffer,
    neighborhood_rotation_capacity: u64,
    glow_pipeline: wgpu::ComputePipeline,
    glow_bind_group_layout: wgpu::BindGroupLayout,
    glow_uniform_buffer: wgpu::Buffer,
    drop_shadow_pipeline: wgpu::ComputePipeline,
    drop_shadow_bind_group_layout: wgpu::BindGroupLayout,
    drop_shadow_uniform_buffer: wgpu::Buffer,
    uniform_stride: u64,
    uniform_buffer: wgpu::Buffer,
    uniform_capacity: usize,
    ping: Option<[GpuTexture; 2]>,
    ping_gen: u64,
    clear_bind_group: Option<(u64, wgpu::BindGroup)>,
    effect_source: Option<GpuTexture>,
    effect_output: Option<GpuTexture>,
    blur_ping: Option<[GpuTexture; 2]>,
    blur32_temp: Option<[GpuTexture; 2]>,
    outline_mask: Option<GpuTexture>,
    effect_readback: Option<wgpu::Buffer>,
    adjustment_scratch: Option<GpuTexture>,
    last_adjustment_passes: usize,
    /// Layer textures keyed by layer id, with structural revisions so unchanged
    /// layers are not re-uploaded or scanned pixel by pixel.
    ///
    /// Ids are per document. A tab switch must clear this cache; otherwise a
    /// new document that reuses layer id 1 can display the previous image.
    layer_cache: HashMap<u64, CachedLayerTexture>,
    /// Separate texture cache for group children so editing one child does not
    /// re-upload unchanged sibling bitmaps, while `cached_layer_count()` keeps
    /// reporting top-level layers and synthetic group textures.
    child_layer_cache: HashMap<u64, CachedLayerTexture>,
    /// Bounded VRAM LRU cache of composited timeline frame / onion-skin textures.
    onion_cache: Vec<CachedOnionTexture>,
    onion_clock: u64,
    last_onion_uploads: usize,
    /// Number of layer textures uploaded during the last `composite` call.
    last_layer_uploads: usize,
    /// Number of bytes uploaded during the last `composite` call.
    last_upload_bytes: usize,
    /// Layout fingerprint of the last full display composite; when matching and
    /// only one layer changed via a partial rect, GPU compositing scissors to
    /// that dirty rect instead of dispatching full-canvas workgroups.
    last_composite_layout: Option<u64>,
    /// Reusable CPU staging buffer for dynamic uniform blocks (avoids per-frame Vec alloc).
    uniform_scratch: Vec<u8>,
    /// Reusable CPU staging buffer for unfeathered masked-layer partial dirty-rect uploads.
    partial_mask_scratch: Vec<u8>,
    display: GpuTexture,
    size: (u32, u32),
    max_dimension: u32,
    backend_info: OnceLock<String>,
    /// Anime4K pipelines, created on the first upscale so a shader failure
    /// cannot take down compositing.
    ai_kernels: Option<ai_upscale::GpuKernels>,
    ai_restore: Option<ai_restore::RestorePipeline>,
    /// Test override for `max_storage_buffer_binding_size`. Production stays `None`.
    ai_binding_override: Option<u64>,
}

impl GpuEngine {
    /// Creates the compute pipeline and the initial 1x1 display texture.
    ///
    /// `device`/`queue` come from eframe's `RenderState` (`Arc`). Shader
    /// compilation and pipeline creation failures are reported as
    /// [`GpuError`] instead of panicking.
    pub fn new(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> Result<Self, GpuError> {
        // Shader module: catch naga/WGSL compile errors instead of treating
        // them as an uncaptured device error.
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint blend compositor"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;

        // Pipeline + layouts.
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vpaint compositor bind group layout"),
            entries: &[
                // Per-layer parameters, bound with a dynamic offset.
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(PARAMS_SIZE),
                    },
                    count: None,
                },
                // Accumulator read (previous ping-pong texture).
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // Accumulator write (next ping-pong texture).
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                // Source layer texture.
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vpaint compositor pipeline layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint compositor pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        pop_error_scope(&device, GpuError::Pipeline)?;

        // Pointwise effect pipeline (Invert/Grayscale/BrightnessContrast/Sepia).
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let effect_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint pointwise effect"),
            source: wgpu::ShaderSource::Wgsl(EFFECT_SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let effect_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vpaint effect bind group layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(EFFECT_PARAMS_SIZE),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                    // Per-channel u8 LUT (256 u32 entries) for Levels/Posterize.
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // Fractal axis maps (or zero padding).
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let effect_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("vpaint effect pipeline layout"),
                bind_group_layouts: &[&effect_bind_group_layout],
                push_constant_ranges: &[],
            });
        let effect_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint effect pipeline"),
            layout: Some(&effect_pipeline_layout),
            module: &effect_shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        pop_error_scope(&device, GpuError::Pipeline)?;

        // PaletteMap lives in its own shader module: the pointwise shader is
        // already large, and adding OkLab helpers there overflows Naga's compile
        // stack on 2 MiB debug-test threads.
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let palette_map_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint palette map"),
            source: wgpu::ShaderSource::Wgsl(PALETTE_MAP_SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let palette_map_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("vpaint palette map pipeline"),
                layout: Some(&effect_pipeline_layout),
                module: &palette_map_shader,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
        pop_error_scope(&device, GpuError::Pipeline)?;

        // GradientMap lives in its own shader module for the same reason as
        // PaletteMap: the pointwise shader is already large enough.
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let gradient_map_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint gradient map"),
            source: wgpu::ShaderSource::Wgsl(GRADIENT_MAP_SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let gradient_map_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("vpaint gradient map pipeline"),
                layout: Some(&effect_pipeline_layout),
                module: &gradient_map_shader,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
        pop_error_scope(&device, GpuError::Pipeline)?;

        let effect_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint effect params"),
            size: EFFECT_PARAMS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let effect_lut_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint effect lut"),
            size: EFFECT_LUT_SIZE,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let effect_aux_capacity = 128u64;
        let effect_aux_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint effect aux"),
            size: effect_aux_capacity,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&effect_aux_buffer, 0, &[0u8; 128]);

        // Separable Gaussian blur pipeline (two passes, one shader).
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let blur_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint gaussian blur"),
            source: wgpu::ShaderSource::Wgsl(BLUR_SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let blur_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vpaint blur bind group layout"),
                entries: &[
                    // Horizontal/vertical parameters, bound with a dynamic offset.
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: wgpu::BufferSize::new(BLUR_PARAMS_SIZE),
                        },
                        count: None,
                    },
                    // CPU-computed normalized Gaussian taps.
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                ],
            });
        let blur_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vpaint blur pipeline layout"),
            bind_group_layouts: &[&blur_bind_group_layout],
            push_constant_ranges: &[],
        });
        let blur_h_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint blur h pipeline"),
            layout: Some(&blur_pipeline_layout),
            module: &blur_shader,
            entry_point: Some("main_h"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let blur_v_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint blur v pipeline"),
            layout: Some(&blur_pipeline_layout),
            module: &blur_shader,
            entry_point: Some("main_v"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        pop_error_scope(&device, GpuError::Pipeline)?;

        // f32 blur pipeline for Glow (stores the raw f32 accumulator so the
        // intensity-scaled screen blend matches the CPU reference).
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let blur32_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint gaussian blur f32"),
            source: wgpu::ShaderSource::Wgsl(BLUR32_SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let blur32_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vpaint blur f32 bind group layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: wgpu::BufferSize::new(BLUR_PARAMS_SIZE),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba32Float,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                ],
            });
        let blur32_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("vpaint blur f32 pipeline layout"),
                bind_group_layouts: &[&blur32_bind_group_layout],
                push_constant_ranges: &[],
            });
        let blur32_h_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint blur f32 h pipeline"),
            layout: Some(&blur32_pipeline_layout),
            module: &blur32_shader,
            entry_point: Some("main_h"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let blur32_v_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint blur f32 v pipeline"),
            layout: Some(&blur32_pipeline_layout),
            module: &blur32_shader,
            entry_point: Some("main_v"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        pop_error_scope(&device, GpuError::Pipeline)?;

        // Neighborhood effect pipeline (Pixelate / EdgeDetect).
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let neighborhood_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint neighborhood effects"),
            source: wgpu::ShaderSource::Wgsl(NEIGHBORHOOD_SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let neighborhood_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vpaint neighborhood bind group layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(NEIGHBORHOOD_PARAMS_SIZE),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                    // Per-step RadialBlur sin/cos pairs or ZoomBlur factors.
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let neighborhood_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("vpaint neighborhood pipeline layout"),
                bind_group_layouts: &[&neighborhood_bind_group_layout],
                push_constant_ranges: &[],
            });
        let neighborhood_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("vpaint neighborhood pipeline"),
                layout: Some(&neighborhood_pipeline_layout),
                module: &neighborhood_shader,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
        let median_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint median pipeline"),
            layout: Some(&neighborhood_pipeline_layout),
            module: &neighborhood_shader,
            entry_point: Some("main_median"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        pop_error_scope(&device, GpuError::Pipeline)?;

        // Glow combine pipeline (blur runs through the existing blur pipeline).
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let glow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint glow combine"),
            source: wgpu::ShaderSource::Wgsl(GLOW_SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let glow_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vpaint glow bind group layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(GLOW_PARAMS_SIZE),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                ],
            });
        let glow_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vpaint glow pipeline layout"),
            bind_group_layouts: &[&glow_bind_group_layout],
            push_constant_ranges: &[],
        });
        let glow_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint glow pipeline"),
            layout: Some(&glow_pipeline_layout),
            module: &glow_shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        pop_error_scope(&device, GpuError::Pipeline)?;

        // Drop shadow combine pipeline (blur runs through the f32 blur pipeline).
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let drop_shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint drop shadow combine"),
            source: wgpu::ShaderSource::Wgsl(DROP_SHADOW_SHADER_SRC.into()),
        });
        pop_error_scope(&device, GpuError::Shader)?;

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let drop_shadow_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vpaint drop shadow bind group layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(DROP_SHADOW_PARAMS_SIZE),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                ],
            });
        let drop_shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("vpaint drop shadow pipeline layout"),
                bind_group_layouts: &[&drop_shadow_bind_group_layout],
                push_constant_ranges: &[],
            });
        let drop_shadow_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("vpaint drop shadow pipeline"),
                layout: Some(&drop_shadow_pipeline_layout),
                module: &drop_shadow_shader,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
        pop_error_scope(&device, GpuError::Pipeline)?;

        let uniform_stride = uniform_stride(&device);
        let uniform_buffer = create_uniform_buffer(&device, uniform_stride, 1);
        // Two uniformly aligned blocks: horizontal pass and vertical pass.
        let blur_uniform_buffer = create_uniform_buffer(&device, uniform_stride, 2);
        // One f32 tap per integer radius k in 0..=MAX_GAUSSIAN_RADIUS.
        let max_blur_taps = MAX_GAUSSIAN_RADIUS as usize + 1;
        let blur_weights_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint blur taps"),
            size: (max_blur_taps * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let neighborhood_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint neighborhood params"),
            size: NEIGHBORHOOD_PARAMS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let neighborhood_rotation_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint neighborhood rotation"),
            size: NEIGHBORHOOD_ROTATION_SIZE,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let glow_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint glow params"),
            size: GLOW_PARAMS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let drop_shadow_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint drop shadow params"),
            size: DROP_SHADOW_PARAMS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let display = GpuTexture::new(
            &device,
            "vpaint display (Rgba8UnormSrgb)",
            1,
            1,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            DISPLAY_USAGE,
        );
        // Start from a defined fully transparent 1x1 texture.
        queue.write_texture(
            display.texture.as_image_copy(),
            &[0, 0, 0, 0],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );

        let max_dimension = device
            .limits()
            .max_texture_dimension_2d
            .min(MAX_CANVAS_DIMENSION);

        Ok(Self {
            device,
            queue,
            pipeline,
            bind_group_layout,
            effect_pipeline,
            palette_map_pipeline,
            gradient_map_pipeline,
            effect_bind_group_layout,
            effect_uniform_buffer,
            effect_lut_buffer,
            effect_aux_buffer,
            effect_aux_capacity,
            blur_h_pipeline,
            blur_v_pipeline,
            blur_bind_group_layout,
            blur_uniform_buffer,
            blur_weights_buffer,
            blur32_h_pipeline,
            blur32_v_pipeline,
            blur32_bind_group_layout,
            neighborhood_pipeline,
            median_pipeline,
            neighborhood_bind_group_layout,
            neighborhood_uniform_buffer,
            neighborhood_rotation_buffer,
            neighborhood_rotation_capacity: NEIGHBORHOOD_ROTATION_SIZE,
            glow_pipeline,
            glow_bind_group_layout,
            glow_uniform_buffer,
            drop_shadow_pipeline,
            drop_shadow_bind_group_layout,
            drop_shadow_uniform_buffer,
            uniform_stride,
            uniform_buffer,
            uniform_capacity: 1,
            ping: None,
            ping_gen: 0,
            clear_bind_group: None,
            effect_source: None,
            effect_output: None,
            blur_ping: None,
            blur32_temp: None,
            outline_mask: None,
            effect_readback: None,
            adjustment_scratch: None,
            last_adjustment_passes: 0,
            layer_cache: HashMap::new(),
            child_layer_cache: HashMap::new(),
            onion_cache: Vec::new(),
            onion_clock: 0,
            last_onion_uploads: 0,
            last_layer_uploads: 0,
            last_upload_bytes: 0,
            last_composite_layout: None,
            uniform_scratch: Vec::new(),
            partial_mask_scratch: Vec::new(),
            display,
            size: (1, 1),
            max_dimension,
            backend_info: OnceLock::new(),
            ai_kernels: None,
            ai_restore: None,
            ai_binding_override: None,
        })
    }

    /// Uploads all visible layers, composites them on the GPU (Vulkan compute)
    /// and returns the `Rgba8UnormSrgb` display texture view for egui.
    ///
    /// If the document size changed, the internal textures are re-created.
    /// Documents with a size of 0 or larger than the device limit are rejected
    /// without panicking; the previous display texture stays valid and is
    /// returned instead.
    pub fn composite(&mut self, doc: &Document) -> &wgpu::TextureView {
        self.composite_with_partial(doc, None)
    }

    /// Drop cached layer and onion-skin textures. Call when the active document
    /// or session tab changes.
    pub fn invalidate_layer_cache(&mut self) {
        self.layer_cache.clear();
        self.child_layer_cache.clear();
        self.onion_cache.clear();
        self.ping_gen = self.ping_gen.wrapping_add(1);
        self.clear_bind_group = None;
        self.effect_source = None;
        self.effect_output = None;
        self.blur_ping = None;
        self.blur32_temp = None;
        self.outline_mask = None;
        self.adjustment_scratch = None;
        self.last_composite_layout = None;
    }

    pub fn composite_with_partial(
        &mut self,
        doc: &Document,
        partial: Option<PartialUpload>,
    ) -> &wgpu::TextureView {
        // Errors are represented by leaving the previous (valid) display
        // frame in place; the API contract has no error channel here.
        self.last_onion_uploads = 0;
        let _ = self.composite_inner(doc, partial);
        &self.display.view
    }

    /// Composites the active document (preserving dirty-rect `partial` uploads
    /// for brush strokes, or using `precomposited_active` from the VRAM frame
    /// cache during loop playback) and blends `onion_ghosts` (with optional
    /// warm/cool tinting) directly on the GPU in VRAM.
    pub fn composite_with_onion(
        &mut self,
        doc: &Document,
        partial: Option<PartialUpload>,
        precomposited_active: Option<&Surface>,
        onion_ghosts: &[OnionGhost<'_>],
    ) -> &wgpu::TextureView {
        self.last_onion_uploads = 0;
        let _ = self.composite_with_onion_inner(doc, partial, precomposited_active, onion_ghosts);
        &self.display.view
    }

    /// The display texture view that egui samples.
    pub fn display_view(&self) -> &wgpu::TextureView {
        &self.display.view
    }

    /// Size of the last successfully composited document (initially `1x1`).
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Number of layer textures that were uploaded during the last
    /// [`Self::composite`] call. `0` means the whole composite was served from
    /// the layer texture cache.
    pub fn last_layer_uploads(&self) -> usize {
        self.last_layer_uploads
    }

    /// Number of onion-skin / precomposited frame textures uploaded during the
    /// last [`Self::composite_with_onion`] call (`0` when all ghost frames hit
    /// the VRAM `onion_cache`).
    pub fn last_onion_uploads(&self) -> usize {
        self.last_onion_uploads
    }

    /// Number of frame/ghost textures currently held in the VRAM `onion_cache`.
    pub fn cached_onion_count(&self) -> usize {
        self.onion_cache.len()
    }

    /// Number of bytes uploaded during the last composite call (`0` when every
    /// layer texture was served from the cache).
    pub fn last_upload_bytes(&self) -> usize {
        self.last_upload_bytes
    }

    pub fn last_adjustment_passes(&self) -> usize {
        self.last_adjustment_passes
    }

    /// Number of layer textures currently held by the cache (all layers of the
    /// last rendered document, including hidden ones).
    pub fn cached_layer_count(&self) -> usize {
        self.layer_cache.len()
    }

    /// Human-readable backend/adapter description, e.g. for the status bar.
    ///
    /// `GpuEngine::new` only receives the eframe `Arc<Device>`/`Arc<Queue>`, so
    /// the adapter description is queried lazily from a throwaway Vulkan
    /// instance the first time this is called.
    pub fn backend_info(&self) -> String {
        self.backend_info.get_or_init(probe_backend_info).clone()
    }

    /// Applies a pointwise effect (`Invert`, `Grayscale`,
    /// `BrightnessContrast`, `Sepia`) on the GPU and reads the result back into
    /// a new CPU [`Surface`].
    ///
    /// The call is synchronous (upload -> compute dispatch -> copy into a
    /// padded readback buffer -> map) because the CPU document stays the source
    /// of truth and the UI applies the result as one action. Shader, readback and
    /// size failures are reported as [`GpuError`]. Specs marked
    /// `runs_on_cpu_only` (Neonfy, PixelSort, Atkinson, line art, recolor) are delegated
    /// to the CPU reference so they cannot be hidden by the identity fallback.
    ///
    /// The output has the same dimensions as `input`; the effect never changes
    /// alpha (matching `vpaint_core::effects::apply_effect`).
    #[inline(never)]
    fn try_apply_gpu_photo_blur_effect(
        &mut self,
        input: &Surface,
        sanitized: &EffectSpec,
        width: u32,
        height: u32,
        padded_row: u64,
        readback_size: u64,
    ) -> Option<Result<Surface, GpuError>> {
        match *sanitized {
            EffectSpec::GaussianBlur { radius } => Some(self.apply_gaussian_blur(
                input,
                width,
                height,
                padded_row,
                readback_size,
                radius,
            )),
            EffectSpec::UnsharpMask {
                radius,
                amount,
                threshold,
            } => {
                let (radius, amount, threshold) =
                    vpaint_core::photo_effects::sanitize_unsharp_mask(radius, amount, threshold);
                if radius <= 0.0 || amount <= 0.0 {
                    return Some(Ok(input.clone()));
                }
                Some(
                    self.apply_gaussian_blur(
                        input,
                        width,
                        height,
                        padded_row,
                        readback_size,
                        radius,
                    )
                    .map(|blurred| {
                        vpaint_core::photo_effects::unsharp_mask_with_blurred(
                            input, &blurred, amount, threshold,
                        )
                    }),
                )
            }
            EffectSpec::HighPass { radius, strength } => {
                let (radius, strength) =
                    vpaint_core::photo_effects::sanitize_high_pass(radius, strength);
                if radius <= 0.0 || strength <= 0.0 {
                    return Some(Ok(input.clone()));
                }
                Some(
                    self.apply_gaussian_blur(
                        input,
                        width,
                        height,
                        padded_row,
                        readback_size,
                        radius,
                    )
                    .map(|blurred| {
                        vpaint_core::photo_effects::high_pass_with_blurred(
                            input, &blurred, strength,
                        )
                    }),
                )
            }
            EffectSpec::Clarity { amount, radius } => {
                let (amount, radius) =
                    vpaint_core::photo_effects::sanitize_clarity(amount, radius);
                if amount == 0.0 {
                    return Some(Ok(input.clone()));
                }
                Some(
                    self.apply_gaussian_blur(
                        input,
                        width,
                        height,
                        padded_row,
                        readback_size,
                        radius,
                    )
                    .map(|blurred| {
                        vpaint_core::photo_effects::clarity_with_blurred(input, &blurred, amount)
                    }),
                )
            }
            EffectSpec::InnerShadow {
                offset_x,
                offset_y,
                radius,
                opacity,
                color,
            } => {
                let (ox, oy, radius, opacity) = vpaint_core::photo_effects::sanitize_inner_shadow(
                    offset_x, offset_y, radius, opacity,
                );
                if opacity <= 0.0 || color.a == 0 {
                    return Some(Ok(input.clone()));
                }
                let inv_mask = vpaint_core::photo_effects::inner_shadow_mask(input, ox, oy);
                let blurred = if radius > 0.0 {
                    match self.apply_gaussian_blur(
                        &inv_mask,
                        width,
                        height,
                        padded_row,
                        readback_size,
                        radius,
                    ) {
                        Ok(b) => b,
                        Err(e) => return Some(Err(e)),
                    }
                } else {
                    inv_mask
                };
                Some(Ok(vpaint_core::photo_effects::inner_shadow_with_blurred(
                    input, &blurred, opacity, color,
                )))
            }
            EffectSpec::InnerGlow {
                radius,
                opacity,
                color,
            } => {
                let (radius, opacity) =
                    vpaint_core::photo_effects::sanitize_inner_glow(radius, opacity);
                if radius <= 0.0 || opacity <= 0.0 || color.a == 0 {
                    return Some(Ok(input.clone()));
                }
                let inv_mask = vpaint_core::photo_effects::inner_glow_mask(input);
                Some(
                    self.apply_gaussian_blur(
                        &inv_mask,
                        width,
                        height,
                        padded_row,
                        readback_size,
                        radius,
                    )
                    .map(|blurred| {
                        vpaint_core::photo_effects::inner_glow_with_blurred(
                            input, &blurred, opacity, color,
                        )
                    }),
                )
            }
            EffectSpec::TiltShift {
                focus_y,
                band_width,
                angle_degrees,
                radius,
            } => {
                let (focus_y, band_width, angle_degrees, radius) =
                    vpaint_core::photo_effects::sanitize_tilt_shift(
                        focus_y,
                        band_width,
                        angle_degrees,
                        radius,
                    );
                if radius <= 0.0 {
                    return Some(Ok(input.clone()));
                }
                let run = |this: &mut Self, r: f32| {
                    this.apply_gaussian_blur(input, width, height, padded_row, readback_size, r)
                };
                let b1 = match run(self, radius * 0.25) {
                    Ok(b) => b,
                    Err(e) => return Some(Err(e)),
                };
                let b2 = match run(self, radius * 0.5) {
                    Ok(b) => b,
                    Err(e) => return Some(Err(e)),
                };
                let b3 = match run(self, radius * 0.75) {
                    Ok(b) => b,
                    Err(e) => return Some(Err(e)),
                };
                let b4 = match run(self, radius) {
                    Ok(b) => b,
                    Err(e) => return Some(Err(e)),
                };
                Some(Ok(vpaint_core::photo_effects::tilt_shift_with_blurs(
                    input,
                    [&b1, &b2, &b3, &b4],
                    focus_y,
                    band_width,
                    angle_degrees,
                )))
            }
            EffectSpec::Halation {
                threshold,
                radius,
                intensity,
            } => {
                let (threshold, radius, intensity) =
                    vpaint_core::photo_effects::sanitize_halation(threshold, radius, intensity);
                if intensity <= 0.0 {
                    return Some(Ok(input.clone()));
                }
                let bright = vpaint_core::photo_effects::halation_bright_mask(input, threshold);
                Some(
                    self.apply_gaussian_blur(
                        &bright,
                        width,
                        height,
                        padded_row,
                        readback_size,
                        radius,
                    )
                    .map(|halo| {
                        vpaint_core::photo_effects::halation_with_blurred(input, &halo, intensity)
                    }),
                )
            }
            _ => None,
        }
    }

    pub fn apply_effect(
        &mut self,
        input: &Surface,
        spec: &EffectSpec,
    ) -> Result<Surface, GpuError> {
        if spec.runs_on_cpu_only() {
            return Ok(vpaint_core::apply_effect(input, spec));
        }
        let (width, height) = (input.width(), input.height());
        if width == 0 || height == 0 {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: "width and height must be greater than 0".into(),
            });
        }
        if width > self.max_dimension || height > self.max_dimension {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: format!(
                    "exceeds the maximum texture size of {} px",
                    self.max_dimension
                ),
            });
        }

        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // Texture -> buffer copies need rows padded to 256 bytes.
        let row_bytes = u64::from(width) * 4;
        let alignment = u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let padded_row = row_bytes.div_ceil(alignment) * alignment;
        let readback_size = padded_row * u64::from(height);
        let max_buffer_size = self.device.limits().max_buffer_size;
        if readback_size > max_buffer_size {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: format!(
                    "effect readback needs {readback_size} bytes, \
                     max_buffer_size is {max_buffer_size}"
                ),
            });
        }

        // Dispatch the separable Gaussian blur (and GPU-blur-backed Photo Effects)
        // to the two-pass Vulkan compute blur pipeline.
        let sanitized = spec.sanitized();
        if let Some(res) = self.try_apply_gpu_photo_blur_effect(
            input,
            &sanitized,
            width,
            height,
            padded_row,
            readback_size,
        ) {
            return res;
        }

        // Neighborhood effects need neighbour sampling, so they run through
        // their own compute pass; Threshold stays in the pointwise pass.
        let mode = sanitized.mode_id();
        let is_palette_map = matches!(&sanitized, EffectSpec::PaletteMap { .. });
        let is_gradient_map = matches!(&sanitized, EffectSpec::GradientMap { .. });
        let target = EffectTarget {
            width,
            height,
            padded_row,
            readback_size,
        };
        match sanitized {
            EffectSpec::Pixelate { size } => {
                return self.apply_neighborhood_effect(input, target, mode, size, 0.0, [0.0, 0.0]);
            }
            EffectSpec::EdgeDetect { strength } => {
                return self.apply_neighborhood_effect(
                    input,
                    target,
                    mode,
                    0,
                    strength,
                    [0.0, 0.0],
                );
            }
            EffectSpec::Sharpen { amount } => {
                return self.apply_neighborhood_effect(input, target, mode, 0, amount, [0.0, 0.0]);
            }
            EffectSpec::Emboss { amount } => {
                return self.apply_neighborhood_effect(input, target, mode, 0, amount, [0.0, 0.0]);
            }
            EffectSpec::Glow { radius, intensity } => {
                return self.apply_glow_effect(input, target, radius, intensity);
            }
            EffectSpec::DropShadow {
                offset_x,
                offset_y,
                radius,
                opacity,
                color,
            } => {
                return self.apply_drop_shadow_effect(
                    input,
                    target,
                    DropShadowSettings {
                        offset_x,
                        offset_y,
                        radius,
                        opacity,
                        color,
                    },
                );
            }
            EffectSpec::OilPaint { brush_size } => {
                return self.apply_neighborhood_effect(
                    input,
                    target,
                    mode,
                    brush_size,
                    0.0,
                    [0.0, 0.0],
                );
            }
            EffectSpec::MotionBlur { distance, angle } => {
                // `d = round(distance)` and the direction are CPU-computed so
                // the tap offsets match the reference bit for bit.
                let tap_radius = distance.round().clamp(0.0, 64.0) as u32;
                let radians = angle.to_radians();
                let (sin, cos) = radians.sin_cos();
                return self.apply_neighborhood_effect(
                    input,
                    target,
                    mode,
                    tap_radius,
                    0.0,
                    [cos, sin],
                );
            }
            EffectSpec::PencilSketch { strength } => {
                return self.apply_neighborhood_effect(
                    input,
                    target,
                    mode,
                    0,
                    strength,
                    [0.0, 0.0],
                );
            }
            EffectSpec::InkSketch { strength } => {
                return self.apply_neighborhood_effect(
                    input,
                    target,
                    mode,
                    0,
                    strength,
                    [0.0, 0.0],
                );
            }
            EffectSpec::Outline { width, color } => {
                return self.apply_outline_effect(input, target, mode, width, color);
            }
            EffectSpec::SharpenLaplacian { amount } => {
                if amount <= 0.0 {
                    return Ok(input.clone());
                }
                return self.apply_neighborhood_effect(input, target, mode, 0, amount, [0.0, 0.0]);
            }
            EffectSpec::DirectionalEmboss { angle, strength } => {
                // The integer offset is CPU-computed so the GPU does not depend
                // on its own round/sin/cos tie behaviour.
                let (sin, cos) = angle.to_radians().sin_cos();
                let offset_x = cos.round();
                let offset_y = sin.round();
                return self.apply_neighborhood_effect(
                    input,
                    target,
                    mode,
                    0,
                    strength,
                    [offset_x, offset_y],
                );
            }
            EffectSpec::RadialBlur { angle_degrees } => {
                if angle_degrees <= 0.0 {
                    return Ok(input.clone());
                }
                // Precompute the 16 `(t*angle).sin_cos()` pairs on the CPU so
                // the shader uses exactly the reference f32 values (one
                // `(sin, cos)` pair per step, stored consecutively).
                let angle = angle_degrees.to_radians();
                let mut rotation = [0.0f32; 32];
                for (step, pair) in rotation.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let t = step as f32 / 15.0;
                    let (sine, cosine) = (t * angle).sin_cos();
                    pair[0] = sine;
                    pair[1] = cosine;
                }
                return self.run_neighborhood(
                    input,
                    target,
                    NeighborhoodParams {
                        mode,
                        block_size: 0,
                        strength: angle,
                        _padding: 0,
                        direction: [0.0, 0.0],
                        _padding2: [0.0, 0.0],
                    },
                    &rotation,
                );
            }
            EffectSpec::ZoomBlur { amount } => {
                if amount <= 0.0 {
                    return Ok(input.clone());
                }
                // Precompute the per-step factors `1 - t*amount` on the CPU.
                let mut rotation = [0.0f32; 32];
                for (step, slot) in rotation.iter_mut().take(16).enumerate() {
                    let t = step as f32 / 15.0;
                    *slot = 1.0 - t * amount;
                }
                return self.run_neighborhood(
                    input,
                    target,
                    NeighborhoodParams {
                        mode,
                        block_size: 0,
                        strength: amount,
                        _padding: 0,
                        direction: [0.0, 0.0],
                        _padding2: [0.0, 0.0],
                    },
                    &rotation,
                );
            }
            EffectSpec::Bulge { amount } => {
                if amount == 0.0 {
                    return Ok(input.clone());
                }
                // `r_src = r^(1/(1+amount))`: precompute the exponent so the
                // shader does not depend on its own fdiv rounding. `amount` is
                // passed too, for the `amount == -1` special case.
                let exponent = if amount <= -1.0 {
                    0.0
                } else {
                    1.0 / (1.0 + amount)
                };
                return self.run_neighborhood(
                    input,
                    target,
                    NeighborhoodParams {
                        mode,
                        block_size: 0,
                        strength: exponent,
                        _padding: 0,
                        direction: [amount, 0.0],
                        _padding2: [0.0, 0.0],
                    },
                    &[0.0f32; 32],
                );
            }
            EffectSpec::Twist { angle_degrees } => {
                if angle_degrees == 0.0 {
                    return Ok(input.clone());
                }
                let angle = angle_degrees.to_radians();
                return self.run_neighborhood(
                    input,
                    target,
                    NeighborhoodParams {
                        mode,
                        block_size: 0,
                        strength: angle,
                        _padding: 0,
                        direction: [0.0, 0.0],
                        _padding2: [0.0, 0.0],
                    },
                    &[0.0f32; 32],
                );
            }
            EffectSpec::Bevel {
                angle_degrees,
                strength,
            } => {
                let angle = sanitize_bevel_angle(angle_degrees);
                let strength = sanitize_bevel_strength(strength);
                if strength == 0.0 {
                    return Ok(input.clone());
                }
                // Light vector CPU-computed so the GPU does not re-round it.
                let (sine, cosine) = angle.to_radians().sin_cos();
                return self.apply_neighborhood_effect(
                    input,
                    target,
                    mode,
                    0,
                    strength,
                    [cosine, sine],
                );
            }
            EffectSpec::Soften { amount } => {
                let amount = sanitize_soften_amount(amount);
                if amount == 0.0 {
                    return Ok(input.clone());
                }
                // Same separable Gaussian path as the GaussianBlur effect.
                let radius = amount * vpaint_core::SOFTEN_MAX_RADIUS;
                return self.apply_gaussian_blur(
                    input,
                    width,
                    height,
                    padded_row,
                    readback_size,
                    radius,
                );
            }
            EffectSpec::MedianBlur { radius } => {
                return self.apply_neighborhood_effect(
                    input,
                    target,
                    mode,
                    radius,
                    0.0,
                    [0.0, 0.0],
                );
            }
            EffectSpec::FragmentBlur {
                fragments,
                distance,
                rotation_degrees,
            } => {
                if distance <= 0.0 {
                    return Ok(input.clone());
                }
                // Precompute the original + fragments offset vectors exactly
                // like the CPU (evenly spread angles rotated by rotation).
                let rotation = rotation_degrees.to_radians();
                let step = std::f32::consts::TAU / fragments as f32;
                let mut offsets = vec![0.0f32; fragments as usize * 2];
                for fragment in 0..fragments as usize {
                    let angle = rotation + step * fragment as f32;
                    let (sine, cosine) = angle.sin_cos();
                    offsets[fragment * 2] = cosine * distance;
                    offsets[fragment * 2 + 1] = sine * distance;
                }
                return self.run_neighborhood(
                    input,
                    target,
                    NeighborhoodParams {
                        mode,
                        block_size: fragments,
                        strength: distance,
                        _padding: 0,
                        direction: [0.0, 0.0],
                        _padding2: [0.0, 0.0],
                    },
                    &offsets,
                );
            }
            EffectSpec::Tile {
                tile_size,
                intensity,
                rotation_degrees,
            } => {
                if intensity == 0.0 {
                    return Ok(input.clone());
                }
                // CPU-precomputed Pinta parameters: scale, rotation sin/cos and
                // the signed quadratic strength. `_padding2.x` carries scale.
                let scale = std::f32::consts::PI / tile_size as f32;
                let rotation = rotation_degrees.to_radians();
                let (sine_theta, cosine_theta) = rotation.sin_cos();
                let sign = if intensity < 0.0 { -1.0 } else { 1.0 };
                let strength = intensity * intensity / 10.0 * sign;
                return self.run_neighborhood(
                    input,
                    target,
                    NeighborhoodParams {
                        mode,
                        block_size: 0,
                        strength,
                        _padding: 0,
                        direction: [sine_theta, cosine_theta],
                        _padding2: [scale, 0.0],
                    },
                    &[0.0f32; 32],
                );
            }
            EffectSpec::ReduceNoise { radius, strength } => {
                let radius = sanitize_reduce_noise_radius(radius);
                let strength = sanitize_reduce_noise_strength(strength);
                if strength <= 0.0 {
                    return Ok(input.clone());
                }
                // Weighted mean uses exact CPU `luma255` values; precompute the
                // luma plane (same helper/order as the core) in the aux buffer.
                let width = target.width;
                let height = target.height;
                let mut luma_plane = vec![0.0f32; width as usize * height as usize];
                for (slot, pixel) in input.pixels().iter().enumerate() {
                    luma_plane[slot] = luma(*pixel) * 255.0;
                }
                return self.run_neighborhood(
                    input,
                    target,
                    NeighborhoodParams {
                        mode,
                        block_size: radius,
                        strength,
                        _padding: 0,
                        direction: [0.0, 0.0],
                        _padding2: [0.0, 0.0],
                    },
                    &luma_plane,
                );
            }
            EffectSpec::SurfaceBlur { radius, threshold } => {
                // The CPU compares exact f32 `luma255` values; the GPU luma
                // expression can round one ULP differently, which would flip
                // the `<= threshold` test. Precompute the luma plane with the
                // core helper and pass it through the auxiliary storage buffer.
                let width = target.width;
                let height = target.height;
                let mut luma_plane = vec![0.0f32; width as usize * height as usize];
                for (slot, pixel) in input.pixels().iter().enumerate() {
                    luma_plane[slot] = luma(*pixel) * 255.0;
                }
                return self.run_neighborhood(
                    input,
                    target,
                    NeighborhoodParams {
                        mode,
                        block_size: radius,
                        strength: f32::from(threshold),
                        _padding: 0,
                        direction: [0.0, 0.0],
                        _padding2: [0.0, 0.0],
                    },
                    &luma_plane,
                );
            }
            _ => {}
        }

        // Pointwise pass: raw RGBA8 in -> raw RGBA8 out (no sRGB conversion,
        // exactly like the CPU reference which works on encoded channels).
        self.ensure_pointwise_resources(width, height);
        self.ensure_effect_readback(readback_size);
        let source = self.effect_source.take().expect("effect source");
        self.queue.write_texture(
            source.texture.as_image_copy(),
            input.as_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            extent,
        );
        let output = self.effect_output.take().expect("effect output");

        // Levels/Posterize upload the exact CPU LUT so the GPU result is
        // bit-exact with `vpaint_core::apply_effect`.
        if let Some(lut) = effect_lut(&sanitized) {
            let mut lut_words = [0u32; EFFECT_LUT_ENTRIES];
            for (slot, value) in lut.iter().enumerate() {
                lut_words[slot] = u32::from(*value);
            }
            self.queue
                .write_buffer(&self.effect_lut_buffer, 0, bytemuck::bytes_of(&lut_words));
        }

        let mut params = EffectParams::from_spec(&sanitized);
        // Fractal modes: sanitize (the core spec has no `sanitized()` arms for
        // them yet) and precompute the axis maps so the chaotic mapping is
        // bit-identical to the CPU (GPU division can round one ULP off).
        let mut aux_data: Vec<f32> = Vec::new();
        match &sanitized {
            EffectSpec::CubeLut {
                size,
                table,
                domain_min,
                domain_max,
                strength,
            } => {
                params.p0 = domain_min[0];
                params.p1 = domain_min[1];
                params.p2 = domain_min[2];
                params.p3 = domain_max[0];
                params.m0 = domain_max[1];
                params.m1 = domain_max[2];
                params.seed = u32::from(*size);
                let mut words = [0u32; EFFECT_LUT_ENTRIES];
                let n = usize::from(*size);
                if (2..=4).contains(&n) {
                    for b in 0..n {
                        for g in 0..n {
                            for r in 0..n {
                                let index = r + n * (g + n * b);
                                let color = table[index];
                                words[index] = u32::from(color.r)
                                    | (u32::from(color.g) << 8)
                                    | (u32::from(color.b) << 16);
                            }
                        }
                    }
                }
                self.queue
                    .write_buffer(&self.effect_lut_buffer, 0, bytemuck::bytes_of(&words));
                aux_data = vec![*strength, 0.0, 0.0, 0.0];
            }
            EffectSpec::JuliaFractal {
                zoom,
                angle_degrees,
                iterations,
            } => {
                let zoom = sanitize_fractal_zoom(*zoom);
                let angle = sanitize_julia_angle(*angle_degrees);
                let iterations = sanitize_julia_iterations(*iterations);
                let (sine, cosine) = angle.to_radians().sin_cos();
                params.p0 = 0.7885 * cosine;
                params.p1 = 0.7885 * sine;
                params.p2 = zoom;
                params.seed = iterations;
                aux_data = fractal_axis_maps(width, height, zoom);
            }
            EffectSpec::Mandelbrot {
                zoom,
                center_x,
                center_y,
            } => {
                params.p0 = sanitize_mandelbrot_center_x(*center_x);
                params.p1 = sanitize_mandelbrot_center_y(*center_y);
                let zoom = sanitize_fractal_zoom(*zoom);
                params.p2 = zoom;
                params.seed = vpaint_core::MANDELBROT_ITERATIONS;
                aux_data = fractal_axis_maps(width, height, zoom);
            }
            EffectSpec::ChannelMixer {
                red,
                green,
                blue,
                monochrome,
            } => {
                let r = vpaint_core::photo_effects::sanitize_channel_row(
                    *red,
                    vpaint_core::photo_effects::CHANNEL_MIXER_IDENTITY_RED,
                );
                let g = vpaint_core::photo_effects::sanitize_channel_row(
                    *green,
                    vpaint_core::photo_effects::CHANNEL_MIXER_IDENTITY_GREEN,
                );
                let b = vpaint_core::photo_effects::sanitize_channel_row(
                    *blue,
                    vpaint_core::photo_effects::CHANNEL_MIXER_IDENTITY_BLUE,
                );
                params.p0 = if *monochrome { 1.0 } else { 0.0 };
                aux_data = vec![r[0], r[1], r[2], g[0], g[1], g[2], b[0], b[1], b[2]];
            }
            _ => {}
        }
        if matches!(spec, EffectSpec::BlueNoise { .. }) {
            aux_data = vpaint_core::effects::BLUE_NOISE_64
                .iter()
                .map(|v| *v as f32)
                .collect();
        }
        if let EffectSpec::PaletteMap {
            colors,
            softness,
            strength,
            preserve_luminance,
        } = &sanitized
        {
            // Upload the six palette colors as OkLab (L,a,b) triples, followed
            // by softness, strength and the preserve_luminance flag.
            aux_data = Vec::with_capacity(21);
            for color in colors {
                let lab = vpaint_core::recolor_effects::rgba_to_oklab(*color);
                aux_data.push(lab[0]);
                aux_data.push(lab[1]);
                aux_data.push(lab[2]);
            }
            aux_data.push(*softness);
            aux_data.push(*strength);
            aux_data.push(if *preserve_luminance { 1.0 } else { 0.0 });
        }
        if let EffectSpec::GradientMap {
            positions,
            colors,
            amount,
        } = &sanitized
        {
            // Upload the precomputed 256-entry gradient LUT as packed RGBA8.
            let lut = vpaint_core::recolor_effects::gradient_map_lut(*positions, *colors);
            let mut words = [0u32; EFFECT_LUT_ENTRIES];
            for (i, color) in lut.iter().enumerate() {
                words[i] = u32::from(color.r)
                    | (u32::from(color.g) << 8)
                    | (u32::from(color.b) << 16)
                    | (u32::from(color.a) << 24);
            }
            self.queue
                .write_buffer(&self.effect_lut_buffer, 0, bytemuck::bytes_of(&words));
            // The amount is passed via params.p0 (as a float of the byte value).
            params.p0 = vpaint_core::effects::blend_amount_byte(*amount) as f32;
        }
        if !aux_data.is_empty() {
            self.write_effect_aux(&aux_data);
        }
        if matches!(sanitized, EffectSpec::AutoLevel) {
            // AutoLevel is not parameterized by the spec: the CPU computes the
            // per-channel (min, span) statistics of this input surface and the
            // shader applies the same stretch. The span decision mirrors the
            // CPU exactly, i.e. in 8-bit steps: a one-step channel (100/101) is
            // stretched, only a zero-step channel is passed as span 0 and kept.
            let stats = auto_level_channel_stats(input);
            let mut channels = [(0.0f32, 0.0f32); 3];
            for (channel, (min, max)) in stats.iter().enumerate() {
                let span_steps = (max * 255.0).round() - (min * 255.0).round();
                let span = if span_steps < 1.0 {
                    0.0
                } else {
                    span_steps / 255.0
                };
                channels[channel] = (*min, span);
            }
            params.p0 = channels[0].0;
            params.p1 = channels[0].1;
            params.p2 = channels[1].0;
            params.p3 = channels[1].1;
            params.m0 = channels[2].0;
            params.m1 = channels[2].1;
        }
        self.queue
            .write_buffer(&self.effect_uniform_buffer, 0, bytemuck::bytes_of(&params));

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint effect bind group"),
            layout: &self.effect_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.effect_uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(EFFECT_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&output.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.effect_lut_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(EFFECT_LUT_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.effect_aux_buffer,
                        offset: 0,
                        size: None,
                    }),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint effect"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint effect pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(if is_palette_map {
                &self.palette_map_pipeline
            } else if is_gradient_map {
                &self.gradient_map_pipeline
            } else {
                &self.effect_pipeline
            });
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(
                width.div_ceil(WORKGROUP_SIZE),
                height.div_ceil(WORKGROUP_SIZE),
                1,
            );
        }
        let result =
            self.submit_and_read_surface(encoder, &output.texture, width, height, padded_row);
        self.effect_source = Some(source);
        self.effect_output = Some(output);
        result
    }

    /// Runs a sequence of effects, keeping textures resident in VRAM across
    /// contiguous runs of single-pass GPU (and separable Gaussian blur) effects
    /// by ping-ponging `effect_source`/`effect_output` with no intermediate
    /// CPU readbacks or `Maintain::Wait` stalls.
    ///
    /// Effects that require CPU statistics/masks (`AutoLevel`, `SurfaceBlur`,
    /// `ReduceNoise`), multi-pass photo effects, `Outline`/`Glow`/`DropShadow`,
    /// and `runs_on_cpu_only` effects are executed via [`Self::apply_effect`].
    pub fn apply_effect_chain(
        &mut self,
        input: &Surface,
        specs: &[EffectSpec],
    ) -> Result<Surface, GpuError> {
        if specs.is_empty() {
            return Ok(input.clone());
        }
        let mut current = input.clone();
        let mut idx = 0usize;
        while idx < specs.len() {
            let first = specs[idx].sanitized();
            if !is_vram_chainable(&first) {
                current = self.apply_effect(&current, &first)?;
                idx += 1;
                continue;
            }
            let mut end = idx + 1;
            while end < specs.len() && is_vram_chainable(&specs[end].sanitized()) {
                end += 1;
            }
            if end - idx == 1 {
                current = self.apply_effect(&current, &first)?;
            } else {
                let run: Vec<EffectSpec> = specs[idx..end].iter().map(EffectSpec::sanitized).collect();
                current = self.apply_effect_chain_run(&current, &run)?;
            }
            idx = end;
        }
        Ok(current)
    }

    fn apply_effect_chain_run(
        &mut self,
        input: &Surface,
        run: &[EffectSpec],
    ) -> Result<Surface, GpuError> {
        let (width, height) = (input.width(), input.height());
        if width == 0 || height == 0 {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: "width and height must be greater than 0".into(),
            });
        }
        if width > self.max_dimension || height > self.max_dimension {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: format!(
                    "exceeds the maximum texture size of {} px",
                    self.max_dimension
                ),
            });
        }
        let row_bytes = u64::from(width) * 4;
        let alignment = u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let padded_row = row_bytes.div_ceil(alignment) * alignment;
        let readback_size = padded_row * u64::from(height);
        let max_buffer_size = self.device.limits().max_buffer_size;
        if readback_size > max_buffer_size {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: format!(
                    "effect readback needs {readback_size} bytes, \
                     max_buffer_size is {max_buffer_size}"
                ),
            });
        }

        let needs_blur = run
            .iter()
            .any(|spec| matches!(spec, EffectSpec::GaussianBlur { .. } | EffectSpec::Soften { .. }));
        self.ensure_pointwise_resources(width, height);
        self.ensure_effect_readback(readback_size);
        if needs_blur {
            self.ensure_blur_ping(width, height);
        }

        // Upload the input surface once into effect_source (slot 0).
        {
            let source = self.effect_source.as_ref().expect("effect source");
            self.queue.write_texture(
                source.texture.as_image_copy(),
                input.as_bytes(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }

        let mut cur = 0usize; // 0 => effect_source, 1 => effect_output
        let mut dispatched_any = false;
        for spec in run {
            let dst = 1 - cur;
            // 1. Separable Gaussian blur / Soften (H: cur -> blur_ping[1], V: blur_ping[1] -> dst).
            if let Some(radius) = match *spec {
                EffectSpec::GaussianBlur { radius } => Some(radius),
                EffectSpec::Soften { amount } => {
                    let amount = sanitize_soften_amount(amount);
                    if amount == 0.0 {
                        None
                    } else {
                        Some(amount * vpaint_core::SOFTEN_MAX_RADIUS)
                    }
                }
                _ => None,
            } {
                if matches!(spec, EffectSpec::Soften { amount } if sanitize_soften_amount(*amount) == 0.0)
                {
                    continue;
                }
                let kernel = gaussian_kernel(radius);
                let integer_radius = kernel.len().saturating_sub(1);
                debug_assert!(integer_radius <= MAX_GAUSSIAN_RADIUS as usize);
                self.queue
                    .write_buffer(&self.blur_weights_buffer, 0, bytemuck::cast_slice(&kernel));
                let stride = self.uniform_stride as usize;
                let horizontal = BlurParams {
                    direction: [1, 0],
                    radius: integer_radius as i32,
                    source_alpha_as_rgb: 0,
                };
                let vertical = BlurParams {
                    direction: [0, 1],
                    radius: integer_radius as i32,
                    source_alpha_as_rgb: 0,
                };
                let uniform_len = stride * 2;
                if self.uniform_scratch.len() < uniform_len {
                    self.uniform_scratch.resize(uniform_len, 0);
                }
                let uniform_bytes = &mut self.uniform_scratch[..uniform_len];
                uniform_bytes.fill(0);
                uniform_bytes[..BLUR_PARAMS_SIZE as usize]
                    .copy_from_slice(bytemuck::bytes_of(&horizontal));
                uniform_bytes[stride..stride + BLUR_PARAMS_SIZE as usize]
                    .copy_from_slice(bytemuck::bytes_of(&vertical));
                self.queue
                    .write_buffer(&self.blur_uniform_buffer, 0, uniform_bytes);

                let src_tex = if cur == 0 {
                    self.effect_source.as_ref().expect("effect source")
                } else {
                    self.effect_output.as_ref().expect("effect output")
                };
                let dst_tex = if dst == 0 {
                    self.effect_source.as_ref().expect("effect source")
                } else {
                    self.effect_output.as_ref().expect("effect output")
                };
                let ping = self.blur_ping.as_ref().expect("blur ping");
                let weights_size = (kernel.len() * 4) as u64;
                let bind_group_h =
                    self.create_blur_bind_group(&src_tex.view, &ping[1].view, weights_size);
                let bind_group_v =
                    self.create_blur_bind_group(&ping[1].view, &dst_tex.view, weights_size);

                let mut encoder =
                    self.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("vpaint effect chain blur"),
                        });
                for (pipeline, bind_group, offset, wg_x, wg_y) in [
                    (
                        &self.blur_h_pipeline,
                        &bind_group_h,
                        0u32,
                        width.div_ceil(64),
                        height,
                    ),
                    (
                        &self.blur_v_pipeline,
                        &bind_group_v,
                        self.uniform_stride as u32,
                        width,
                        height.div_ceil(64),
                    ),
                ] {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("vpaint effect chain blur pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, bind_group, &[offset]);
                    pass.dispatch_workgroups(wg_x, wg_y, 1);
                }
                self.queue.submit(Some(encoder.finish()));
                cur = dst;
                dispatched_any = true;
                continue;
            }
            if matches!(spec, EffectSpec::Soften { .. }) {
                continue;
            }

            // 2. Single-pass neighborhood effects.
            if let Some(maybe_nb) = prepare_chain_neighborhood_step(spec) {
                let Some((params, aux)) = maybe_nb else {
                    continue;
                };
                let aux_bytes = (aux.len() as u64) * 4;
                if aux_bytes > self.neighborhood_rotation_capacity {
                    self.neighborhood_rotation_buffer =
                        self.device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("vpaint neighborhood rotation"),
                            size: aux_bytes,
                            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        });
                    self.neighborhood_rotation_capacity = aux_bytes;
                }
                self.queue.write_buffer(
                    &self.neighborhood_uniform_buffer,
                    0,
                    bytemuck::bytes_of(&params),
                );
                self.queue.write_buffer(
                    &self.neighborhood_rotation_buffer,
                    0,
                    bytemuck::cast_slice(&aux),
                );
                let src_tex = if cur == 0 {
                    self.effect_source.as_ref().expect("effect source")
                } else {
                    self.effect_output.as_ref().expect("effect output")
                };
                let dst_tex = if dst == 0 {
                    self.effect_source.as_ref().expect("effect source")
                } else {
                    self.effect_output.as_ref().expect("effect output")
                };
                let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("vpaint effect chain neighborhood bind group"),
                    layout: &self.neighborhood_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &self.neighborhood_uniform_buffer,
                                offset: 0,
                                size: wgpu::BufferSize::new(NEIGHBORHOOD_PARAMS_SIZE),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&src_tex.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&dst_tex.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &self.neighborhood_rotation_buffer,
                                offset: 0,
                                size: None,
                            }),
                        },
                    ],
                });
                let mut encoder =
                    self.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("vpaint effect chain neighborhood"),
                        });
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("vpaint effect chain neighborhood pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(if params.mode == 36 {
                        &self.median_pipeline
                    } else {
                        &self.neighborhood_pipeline
                    });
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.dispatch_workgroups(
                        width.div_ceil(WORKGROUP_SIZE),
                        height.div_ceil(WORKGROUP_SIZE),
                        1,
                    );
                }
                self.queue.submit(Some(encoder.finish()));
                cur = dst;
                dispatched_any = true;
                continue;
            }

            // 3. Single-pass pointwise effects (incl. PaletteMap / GradientMap).
            if let Some(lut) = effect_lut(spec) {
                let mut lut_words = [0u32; EFFECT_LUT_ENTRIES];
                for (slot, value) in lut.iter().enumerate() {
                    lut_words[slot] = u32::from(*value);
                }
                self.queue
                    .write_buffer(&self.effect_lut_buffer, 0, bytemuck::bytes_of(&lut_words));
            }
            let is_palette_map = matches!(spec, EffectSpec::PaletteMap { .. });
            let is_gradient_map = matches!(spec, EffectSpec::GradientMap { .. });
            let mut params = EffectParams::from_spec(spec);
            let mut aux_data: Vec<f32> = Vec::new();
            match spec {
                EffectSpec::CubeLut {
                    size,
                    table,
                    domain_min,
                    domain_max,
                    strength,
                } => {
                    params.p0 = domain_min[0];
                    params.p1 = domain_min[1];
                    params.p2 = domain_min[2];
                    params.p3 = domain_max[0];
                    params.m0 = domain_max[1];
                    params.m1 = domain_max[2];
                    params.seed = u32::from(*size);
                    let mut words = [0u32; EFFECT_LUT_ENTRIES];
                    let n = usize::from(*size);
                    if (2..=4).contains(&n) {
                        for b in 0..n {
                            for g in 0..n {
                                for r in 0..n {
                                    let index = r + n * (g + n * b);
                                    let color = table[index];
                                    words[index] = u32::from(color.r)
                                        | (u32::from(color.g) << 8)
                                        | (u32::from(color.b) << 16);
                                }
                            }
                        }
                    }
                    self.queue
                        .write_buffer(&self.effect_lut_buffer, 0, bytemuck::bytes_of(&words));
                    aux_data = vec![*strength, 0.0, 0.0, 0.0];
                }
                EffectSpec::JuliaFractal {
                    zoom,
                    angle_degrees,
                    iterations,
                } => {
                    let zoom = sanitize_fractal_zoom(*zoom);
                    let angle = sanitize_julia_angle(*angle_degrees);
                    let iterations = sanitize_julia_iterations(*iterations);
                    let (sine, cosine) = angle.to_radians().sin_cos();
                    params.p0 = 0.7885 * cosine;
                    params.p1 = 0.7885 * sine;
                    params.p2 = zoom;
                    params.seed = iterations;
                    aux_data = fractal_axis_maps(width, height, zoom);
                }
                EffectSpec::Mandelbrot {
                    zoom,
                    center_x,
                    center_y,
                } => {
                    params.p0 = sanitize_mandelbrot_center_x(*center_x);
                    params.p1 = sanitize_mandelbrot_center_y(*center_y);
                    let zoom = sanitize_fractal_zoom(*zoom);
                    params.p2 = zoom;
                    params.seed = vpaint_core::MANDELBROT_ITERATIONS;
                    aux_data = fractal_axis_maps(width, height, zoom);
                }
                EffectSpec::ChannelMixer {
                    red,
                    green,
                    blue,
                    monochrome,
                } => {
                    let r = vpaint_core::photo_effects::sanitize_channel_row(
                        *red,
                        vpaint_core::photo_effects::CHANNEL_MIXER_IDENTITY_RED,
                    );
                    let g = vpaint_core::photo_effects::sanitize_channel_row(
                        *green,
                        vpaint_core::photo_effects::CHANNEL_MIXER_IDENTITY_GREEN,
                    );
                    let b = vpaint_core::photo_effects::sanitize_channel_row(
                        *blue,
                        vpaint_core::photo_effects::CHANNEL_MIXER_IDENTITY_BLUE,
                    );
                    params.p0 = if *monochrome { 1.0 } else { 0.0 };
                    aux_data = vec![r[0], r[1], r[2], g[0], g[1], g[2], b[0], b[1], b[2]];
                }
                EffectSpec::BlueNoise { .. } => {
                    aux_data = vpaint_core::effects::BLUE_NOISE_64
                        .iter()
                        .map(|v| *v as f32)
                        .collect();
                }
                EffectSpec::PaletteMap {
                    colors,
                    softness,
                    strength,
                    preserve_luminance,
                } => {
                    aux_data = Vec::with_capacity(21);
                    for color in colors {
                        let lab = vpaint_core::recolor_effects::rgba_to_oklab(*color);
                        aux_data.push(lab[0]);
                        aux_data.push(lab[1]);
                        aux_data.push(lab[2]);
                    }
                    aux_data.push(*softness);
                    aux_data.push(*strength);
                    aux_data.push(if *preserve_luminance { 1.0 } else { 0.0 });
                }
                EffectSpec::GradientMap {
                    positions,
                    colors,
                    amount,
                } => {
                    let lut = vpaint_core::recolor_effects::gradient_map_lut(*positions, *colors);
                    let mut words = [0u32; EFFECT_LUT_ENTRIES];
                    for (i, color) in lut.iter().enumerate() {
                        words[i] = u32::from(color.r)
                            | (u32::from(color.g) << 8)
                            | (u32::from(color.b) << 16)
                            | (u32::from(color.a) << 24);
                    }
                    self.queue
                        .write_buffer(&self.effect_lut_buffer, 0, bytemuck::bytes_of(&words));
                    params.p0 = vpaint_core::effects::blend_amount_byte(*amount) as f32;
                }
                _ => {}
            }
            if !aux_data.is_empty() {
                self.write_effect_aux(&aux_data);
            }
            self.queue
                .write_buffer(&self.effect_uniform_buffer, 0, bytemuck::bytes_of(&params));

            let src_tex = if cur == 0 {
                self.effect_source.as_ref().expect("effect source")
            } else {
                self.effect_output.as_ref().expect("effect output")
            };
            let dst_tex = if dst == 0 {
                self.effect_source.as_ref().expect("effect source")
            } else {
                self.effect_output.as_ref().expect("effect output")
            };
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("vpaint effect chain bind group"),
                layout: &self.effect_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.effect_uniform_buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(EFFECT_PARAMS_SIZE),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&src_tex.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&dst_tex.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.effect_lut_buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(EFFECT_LUT_SIZE),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.effect_aux_buffer,
                            offset: 0,
                            size: None,
                        }),
                    },
                ],
            });
            let mut encoder =
                self.device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("vpaint effect chain pointwise"),
                    });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("vpaint effect chain pointwise pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(if is_palette_map {
                    &self.palette_map_pipeline
                } else if is_gradient_map {
                    &self.gradient_map_pipeline
                } else {
                    &self.effect_pipeline
                });
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(
                    width.div_ceil(WORKGROUP_SIZE),
                    height.div_ceil(WORKGROUP_SIZE),
                    1,
                );
            }
            self.queue.submit(Some(encoder.finish()));
            cur = dst;
            dispatched_any = true;
        }

        if !dispatched_any {
            return Ok(input.clone());
        }
        let encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint effect chain readback"),
            });
        // Borrow final texture and pass to submit_and_read_surface.
        let source = self.effect_source.take().expect("effect source");
        let output = self.effect_output.take().expect("effect output");
        let final_tex = if cur == 0 {
            &source.texture
        } else {
            &output.texture
        };
        let result = self.submit_and_read_surface(encoder, final_tex, width, height, padded_row);
        self.effect_source = Some(source);
        self.effect_output = Some(output);
        result
    }

    /// Two-pass separable Gaussian blur: horizontal into ping-pong texture 1,
    /// vertical back into texture 0, then the shared readback.
    ///
    /// The taps are taken unchanged from
    /// `vpaint_core::effects::gaussian_kernel` (the CPU reference), so the GPU
    /// convolution is numerically identical to
    /// `vpaint_core::effects::gaussian_blur` apart from the unorm intermediate
    /// rounding. Sampling is edge-repeat and alpha is copied, never filtered.
    fn apply_gaussian_blur(
        &mut self,
        input: &Surface,
        width: u32,
        height: u32,
        padded_row: u64,
        readback_size: u64,
        radius: f32,
    ) -> Result<Surface, GpuError> {
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // `radius` is already sanitized to [0, 64]; the helper clamps again and
        // produces exactly the CPU reference taps.
        let kernel = gaussian_kernel(radius);
        let integer_radius = kernel.len().saturating_sub(1);
        debug_assert!(integer_radius <= MAX_GAUSSIAN_RADIUS as usize);

        // Reusable ping-pong textures: upload into texture 0, H writes 1, V writes 0.
        self.ensure_blur_ping(width, height);
        self.ensure_effect_readback(readback_size);
        let ping = self.blur_ping.as_ref().expect("blur ping");
        self.queue.write_texture(
            ping[0].texture.as_image_copy(),
            input.as_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            extent,
        );

        // Upload the normalized CPU kernel taps as f32 little-endian.
        self.queue
            .write_buffer(&self.blur_weights_buffer, 0, bytemuck::cast_slice(&kernel));

        // Horizontal/vertical parameters in one uniform buffer, addressed by
        // dynamic offset so both passes can live in one command buffer.
        let stride = self.uniform_stride as usize;
        let horizontal = BlurParams {
            direction: [1, 0],
            radius: integer_radius as i32,
            source_alpha_as_rgb: 0,
        };
        let vertical = BlurParams {
            direction: [0, 1],
            radius: integer_radius as i32,
            source_alpha_as_rgb: 0,
        };
        let uniform_len = stride * 2;
        if self.uniform_scratch.len() < uniform_len {
            self.uniform_scratch.resize(uniform_len, 0);
        }
        let uniform_bytes = &mut self.uniform_scratch[..uniform_len];
        uniform_bytes.fill(0);
        uniform_bytes[..BLUR_PARAMS_SIZE as usize].copy_from_slice(bytemuck::bytes_of(&horizontal));
        uniform_bytes[stride..stride + BLUR_PARAMS_SIZE as usize]
            .copy_from_slice(bytemuck::bytes_of(&vertical));
        self.queue
            .write_buffer(&self.blur_uniform_buffer, 0, uniform_bytes);

        let ping = self.blur_ping.as_ref().expect("blur ping");
        let weights_size = (kernel.len() * 4) as u64;
        let bind_group_horizontal =
            self.create_blur_bind_group(&ping[0].view, &ping[1].view, weights_size);
        let bind_group_vertical =
            self.create_blur_bind_group(&ping[1].view, &ping[0].view, weights_size);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint gaussian blur"),
            });
        for (pipeline, bind_group, offset, wg_x, wg_y) in [
            (
                &self.blur_h_pipeline,
                &bind_group_horizontal,
                0u32,
                width.div_ceil(64),
                height,
            ),
            (
                &self.blur_v_pipeline,
                &bind_group_vertical,
                self.uniform_stride as u32,
                width,
                height.div_ceil(64),
            ),
        ] {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint gaussian blur pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[offset]);
            pass.dispatch_workgroups(wg_x, wg_y, 1);
        }

        self.submit_and_read_surface(encoder, &ping[0].texture, width, height, padded_row)
    }

    /// One-shot neighborhood pass for `Pixelate` (mode 7) and `EdgeDetect`
    /// (mode 8): upload -> block/Sobel compute -> shared readback. Alpha is
    /// copied byte-identically from the source pixel.
    fn apply_neighborhood_effect(
        &mut self,
        input: &Surface,
        target: EffectTarget,
        mode: u32,
        block_size: u32,
        strength: f32,
        direction: [f32; 2],
    ) -> Result<Surface, GpuError> {
        self.run_neighborhood(
            input,
            target,
            NeighborhoodParams {
                mode,
                block_size,
                strength,
                _padding: 0,
                direction,
                _padding2: [0.0; 2],
            },
            &[0.0f32; 32],
        )
    }

    /// Runs the neighborhood compute pass with fully prepared uniforms.
    fn run_neighborhood(
        &mut self,
        input: &Surface,
        target: EffectTarget,
        params: NeighborhoodParams,
        aux: &[f32],
    ) -> Result<Surface, GpuError> {
        let EffectTarget {
            width,
            height,
            padded_row,
            readback_size,
        } = target;
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // Auxiliary f32 data: RadialBlur/ZoomBlur tables or the SurfaceBlur
        // luma plane. The storage buffer grows on demand.
        let aux_bytes = (aux.len() as u64) * 4;
        if aux_bytes > self.neighborhood_rotation_capacity {
            self.neighborhood_rotation_buffer =
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("vpaint neighborhood rotation"),
                    size: aux_bytes,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            self.neighborhood_rotation_capacity = aux_bytes;
        }
        self.ensure_pointwise_resources(width, height);
        self.ensure_effect_readback(readback_size);
        let source = self.effect_source.as_ref().expect("effect source");
        let output = self.effect_output.as_ref().expect("effect output");

        self.queue.write_texture(
            source.texture.as_image_copy(),
            input.as_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            extent,
        );
        self.queue.write_buffer(
            &self.neighborhood_uniform_buffer,
            0,
            bytemuck::bytes_of(&params),
        );
        self.queue.write_buffer(
            &self.neighborhood_rotation_buffer,
            0,
            bytemuck::cast_slice(aux),
        );

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint neighborhood bind group"),
            layout: &self.neighborhood_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.neighborhood_uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(NEIGHBORHOOD_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&output.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.neighborhood_rotation_buffer,
                        offset: 0,
                        size: None,
                    }),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint neighborhood effect"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint neighborhood effect pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(if params.mode == 36 {
                &self.median_pipeline
            } else {
                &self.neighborhood_pipeline
            });
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(
                width.div_ceil(WORKGROUP_SIZE),
                height.div_ceil(WORKGROUP_SIZE),
                1,
            );
        }

        self.submit_and_read_surface(encoder, &output.texture, width, height, padded_row)
    }

    /// Glow effect: Gaussian blur of the RGB channels (existing blur pipeline)
    /// followed by the screen-combine pass in glow.wgsl.
    ///
    /// `radius <= 0` or `intensity <= 0` is the identity (matching
    /// `vpaint_core::glow`); all real work runs on the GPU.
    fn apply_glow_effect(
        &mut self,
        input: &Surface,
        target: EffectTarget,
        radius: f32,
        intensity: f32,
    ) -> Result<Surface, GpuError> {
        if radius <= 0.0 || intensity <= 0.0 {
            return Ok(input.clone());
        }
        let EffectTarget {
            width,
            height,
            padded_row,
            readback_size,
        } = target;
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let kernel = gaussian_kernel(radius);
        let integer_radius = kernel.len().saturating_sub(1);

        self.ensure_pointwise_resources(width, height);
        self.ensure_blur32_temp(width, height);
        self.ensure_effect_readback(readback_size);
        let base = self.effect_source.as_ref().expect("effect source");
        let output = self.effect_output.as_ref().expect("effect output");
        let temp = self.blur32_temp.as_ref().expect("blur32 temp");

        self.queue.write_texture(
            base.texture.as_image_copy(),
            input.as_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            extent,
        );

        // Upload the same normalized CPU Gaussian taps the blur path uses.
        self.queue
            .write_buffer(&self.blur_weights_buffer, 0, bytemuck::cast_slice(&kernel));

        let stride = self.uniform_stride as usize;
        let horizontal = BlurParams {
            direction: [1, 0],
            radius: integer_radius as i32,
            source_alpha_as_rgb: 0,
        };
        let vertical = BlurParams {
            direction: [0, 1],
            radius: integer_radius as i32,
            source_alpha_as_rgb: 0,
        };
        let uniform_len = stride * 2;
        if self.uniform_scratch.len() < uniform_len {
            self.uniform_scratch.resize(uniform_len, 0);
        }
        let uniform_bytes = &mut self.uniform_scratch[..uniform_len];
        uniform_bytes.fill(0);
        uniform_bytes[..BLUR_PARAMS_SIZE as usize].copy_from_slice(bytemuck::bytes_of(&horizontal));
        uniform_bytes[stride..stride + BLUR_PARAMS_SIZE as usize]
            .copy_from_slice(bytemuck::bytes_of(&vertical));
        self.queue
            .write_buffer(&self.blur_uniform_buffer, 0, uniform_bytes);

        let base = self.effect_source.as_ref().expect("effect source");
        let output = self.effect_output.as_ref().expect("effect output");
        let temp = self.blur32_temp.as_ref().expect("blur32 temp");

        let weights_size = (kernel.len() * 4) as u64;
        let bind_group_horizontal =
            self.create_blur32_bind_group(&base.view, &temp[0].view, weights_size);
        let bind_group_vertical =
            self.create_blur32_bind_group(&temp[0].view, &temp[1].view, weights_size);

        let glow_params = GlowParams {
            intensity,
            _padding: [0; 3],
        };
        self.queue.write_buffer(
            &self.glow_uniform_buffer,
            0,
            bytemuck::bytes_of(&glow_params),
        );
        let glow_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint glow bind group"),
            layout: &self.glow_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.glow_uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(GLOW_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&base.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&temp[1].view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&output.view),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint glow"),
            });
        for (pipeline, bind_group, offset, wg_x, wg_y) in [
            (
                &self.blur32_h_pipeline,
                &bind_group_horizontal,
                0u32,
                width.div_ceil(64),
                height,
            ),
            (
                &self.blur32_v_pipeline,
                &bind_group_vertical,
                self.uniform_stride as u32,
                width,
                height.div_ceil(64),
            ),
        ] {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint glow blur pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[offset]);
            pass.dispatch_workgroups(wg_x, wg_y, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint glow combine pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.glow_pipeline);
            pass.set_bind_group(0, &glow_bind_group, &[]);
            pass.dispatch_workgroups(
                width.div_ceil(WORKGROUP_SIZE),
                height.div_ceil(WORKGROUP_SIZE),
                1,
            );
        }

        self.submit_and_read_surface(encoder, &output.texture, width, height, padded_row)
    }

    /// Drop shadow: Gaussian blur of the source alpha mask (`blur32.wgsl`, f32
    /// accumulators like the CPU) and a combine pass (`drop_shadow.wgsl`) that
    /// shifts the mask, tints it and composes the source Normal over it.
    ///
    /// Mirrors `vpaint_core::effects::drop_shadow`: the identity
    /// (`radius < 0.5 && opacity <= 0`) returns a byte-exact clone, the blurred
    /// mask is quantized to u8 before the shadow alpha is computed, and pixels
    /// without shadow copy the source byte-exactly.
    fn apply_drop_shadow_effect(
        &mut self,
        input: &Surface,
        target: EffectTarget,
        shadow: DropShadowSettings,
    ) -> Result<Surface, GpuError> {
        let DropShadowSettings {
            offset_x,
            offset_y,
            radius,
            opacity,
            color,
        } = shadow;
        if radius < 0.5 && opacity <= 0.0 {
            return Ok(input.clone());
        }
        let EffectTarget {
            width,
            height,
            padded_row,
            readback_size,
        } = target;
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        self.ensure_pointwise_resources(width, height);
        self.ensure_blur32_temp(width, height);
        self.ensure_effect_readback(readback_size);
        let source = self.effect_source.as_ref().expect("effect source");
        let output = self.effect_output.as_ref().expect("effect output");
        let temp = self.blur32_temp.as_ref().expect("blur32 temp");

        // Upload RGBA8 source once; the horizontal blur pass reads `source.a`
        // directly on the GPU (`source_alpha_as_rgb = 1`), avoiding a 16 B/px
        // CPU f32 mask allocation and upload.
        self.queue.write_texture(
            source.texture.as_image_copy(),
            input.as_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            extent,
        );

        // Same normalized CPU Gaussian taps the CPU `gaussian_blur` uses.
        let kernel = gaussian_kernel(radius);
        let integer_radius = kernel.len().saturating_sub(1);
        self.queue
            .write_buffer(&self.blur_weights_buffer, 0, bytemuck::cast_slice(&kernel));

        let stride = self.uniform_stride as usize;
        let horizontal = BlurParams {
            direction: [1, 0],
            radius: integer_radius as i32,
            source_alpha_as_rgb: 1,
        };
        let vertical = BlurParams {
            direction: [0, 1],
            radius: integer_radius as i32,
            source_alpha_as_rgb: 0,
        };
        let uniform_len = stride * 2;
        if self.uniform_scratch.len() < uniform_len {
            self.uniform_scratch.resize(uniform_len, 0);
        }
        let uniform_bytes = &mut self.uniform_scratch[..uniform_len];
        uniform_bytes.fill(0);
        uniform_bytes[..BLUR_PARAMS_SIZE as usize].copy_from_slice(bytemuck::bytes_of(&horizontal));
        uniform_bytes[stride..stride + BLUR_PARAMS_SIZE as usize]
            .copy_from_slice(bytemuck::bytes_of(&vertical));
        self.queue
            .write_buffer(&self.blur_uniform_buffer, 0, uniform_bytes);

        let source = self.effect_source.as_ref().expect("effect source");
        let output = self.effect_output.as_ref().expect("effect output");
        let temp = self.blur32_temp.as_ref().expect("blur32 temp");

        let weights_size = (kernel.len() * 4) as u64;
        let bind_group_horizontal =
            self.create_blur32_bind_group(&source.view, &temp[0].view, weights_size);
        let bind_group_vertical =
            self.create_blur32_bind_group(&temp[0].view, &temp[1].view, weights_size);

        let params = DropShadowParams {
            offset: [offset_x, offset_y],
            opacity,
            _padding: 0.0,
            color: [
                f32::from(color.r) / 255.0,
                f32::from(color.g) / 255.0,
                f32::from(color.b) / 255.0,
                f32::from(color.a) / 255.0,
            ],
        };
        self.queue.write_buffer(
            &self.drop_shadow_uniform_buffer,
            0,
            bytemuck::bytes_of(&params),
        );
        let combine_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint drop shadow bind group"),
            layout: &self.drop_shadow_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.drop_shadow_uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(DROP_SHADOW_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&temp[1].view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&output.view),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint drop shadow"),
            });
        for (pipeline, bind_group, offset, wg_x, wg_y) in [
            (
                &self.blur32_h_pipeline,
                &bind_group_horizontal,
                0u32,
                width.div_ceil(64),
                height,
            ),
            (
                &self.blur32_v_pipeline,
                &bind_group_vertical,
                self.uniform_stride as u32,
                width,
                height.div_ceil(64),
            ),
        ] {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint drop shadow blur pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[offset]);
            pass.dispatch_workgroups(wg_x, wg_y, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint drop shadow combine pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.drop_shadow_pipeline);
            pass.set_bind_group(0, &combine_bind_group, &[]);
            pass.dispatch_workgroups(
                width.div_ceil(WORKGROUP_SIZE),
                height.div_ceil(WORKGROUP_SIZE),
                1,
            );
        }

        self.submit_and_read_surface(encoder, &output.texture, width, height, padded_row)
    }

    /// Outline: dilate the source alpha mask with a circular maximum filter
    /// (neighborhood mode 28, edge-repeat) and compose the source Normal over
    /// the tinted outline with the shared drop-shadow combine shader.
    ///
    /// Mirrors `vpaint_core::effects::outline`: the dilated mask value is
    /// quantized exactly like `Rgba8::from_f32`, `outline_alpha =
    /// clamp(dilated * color.a/255, 0, 1)`, pixels without outline copy the
    /// source byte-exactly and the source is composed over the outline.
    fn apply_outline_effect(
        &mut self,
        input: &Surface,
        target: EffectTarget,
        mode: u32,
        width: u32,
        color: Rgba8,
    ) -> Result<Surface, GpuError> {
        let EffectTarget {
            width: canvas_width,
            height,
            padded_row,
            readback_size,
        } = target;
        let extent = wgpu::Extent3d {
            width: canvas_width,
            height,
            depth_or_array_layers: 1,
        };

        self.ensure_pointwise_resources(canvas_width, height);
        self.ensure_outline_mask(canvas_width, height);
        self.ensure_effect_readback(readback_size);
        let source = self.effect_source.as_ref().expect("effect source");
        let output = self.effect_output.as_ref().expect("effect output");
        let mask = self.outline_mask.as_ref().expect("outline mask");

        self.queue.write_texture(
            source.texture.as_image_copy(),
            input.as_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(canvas_width * 4),
                rows_per_image: None,
            },
            extent,
        );

        let params = NeighborhoodParams {
            mode,
            block_size: width,
            strength: 0.0,
            _padding: 0,
            direction: [0.0, 0.0],
            _padding2: [0.0, 0.0],
        };
        self.queue.write_buffer(
            &self.neighborhood_uniform_buffer,
            0,
            bytemuck::bytes_of(&params),
        );
        let dilate_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint outline dilation bind group"),
            layout: &self.neighborhood_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.neighborhood_uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(NEIGHBORHOOD_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&mask.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.neighborhood_rotation_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(NEIGHBORHOOD_ROTATION_SIZE),
                    }),
                },
            ],
        });

        // Reuse the drop-shadow combine with offset (0,0) and opacity 1: its
        // shadow alpha is exactly `dilated * color.a`.
        let combine_params = DropShadowParams {
            offset: [0, 0],
            opacity: 1.0,
            _padding: 0.0,
            color: [
                f32::from(color.r) / 255.0,
                f32::from(color.g) / 255.0,
                f32::from(color.b) / 255.0,
                f32::from(color.a) / 255.0,
            ],
        };
        self.queue.write_buffer(
            &self.drop_shadow_uniform_buffer,
            0,
            bytemuck::bytes_of(&combine_params),
        );
        let combine_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint outline combine bind group"),
            layout: &self.drop_shadow_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.drop_shadow_uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(DROP_SHADOW_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&mask.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&output.view),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint outline"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint outline dilation pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.neighborhood_pipeline);
            pass.set_bind_group(0, &dilate_bind_group, &[]);
            pass.dispatch_workgroups(
                canvas_width.div_ceil(WORKGROUP_SIZE),
                height.div_ceil(WORKGROUP_SIZE),
                1,
            );
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint outline combine pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.drop_shadow_pipeline);
            pass.set_bind_group(0, &combine_bind_group, &[]);
            pass.dispatch_workgroups(
                canvas_width.div_ceil(WORKGROUP_SIZE),
                height.div_ceil(WORKGROUP_SIZE),
                1,
            );
        }

        self.submit_and_read_surface(encoder, &output.texture, canvas_width, height, padded_row)
    }

    /// Uploads the pointwise shader's auxiliary f32 data (fractal axis maps),
    /// growing the storage buffer on demand.
    fn write_effect_aux(&mut self, data: &[f32]) {
        let bytes = (data.len() as u64) * 4;
        if bytes > self.effect_aux_capacity {
            self.effect_aux_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vpaint effect aux"),
                size: bytes,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.effect_aux_capacity = bytes;
        }
        self.queue
            .write_buffer(&self.effect_aux_buffer, 0, bytemuck::cast_slice(data));
    }

    /// Builds the per-pass blur bind group (uniform + taps + source + target).
    fn create_blur_bind_group(
        &self,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        weights_size: u64,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint blur bind group"),
            layout: &self.blur_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.blur_uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(BLUR_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.blur_weights_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(weights_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(target),
                },
            ],
        })
    }

    /// Builds a Glow f32-blur bind group (uniform + taps + source + target).
    fn create_blur32_bind_group(
        &self,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        weights_size: u64,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint blur f32 bind group"),
            layout: &self.blur32_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.blur_uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(BLUR_PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.blur_weights_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(weights_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(target),
                },
            ],
        })
    }

    fn ensure_pointwise_resources(&mut self, width: u32, height: u32) {
        if self
            .effect_source
            .as_ref()
            .is_none_or(|texture| texture.size() != (width, height))
        {
            self.effect_source = Some(GpuTexture::new(
                &self.device,
                "vpaint effect source",
                width,
                height,
                wgpu::TextureFormat::Rgba8Unorm,
                EFFECT_SOURCE_USAGE,
            ));
        }
        if self
            .effect_output
            .as_ref()
            .is_none_or(|texture| texture.size() != (width, height))
        {
            self.effect_output = Some(GpuTexture::new(
                &self.device,
                "vpaint effect output",
                width,
                height,
                wgpu::TextureFormat::Rgba8Unorm,
                EFFECT_OUTPUT_USAGE,
            ));
        }
    }

    fn ensure_blur_ping(&mut self, width: u32, height: u32) {
        if self
            .blur_ping
            .as_ref()
            .is_none_or(|pair| pair[0].size() != (width, height))
        {
            self.blur_ping = Some([
                GpuTexture::new(
                    &self.device,
                    "vpaint blur ping 0",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba8Unorm,
                    EFFECT_PING_USAGE,
                ),
                GpuTexture::new(
                    &self.device,
                    "vpaint blur ping 1",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba8Unorm,
                    EFFECT_PING_USAGE,
                ),
            ]);
        }
    }

    fn ensure_blur32_temp(&mut self, width: u32, height: u32) {
        if self
            .blur32_temp
            .as_ref()
            .is_none_or(|pair| pair[0].size() != (width, height))
        {
            self.blur32_temp = Some([
                GpuTexture::new(
                    &self.device,
                    "vpaint blur f32 temp 0",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba32Float,
                    GLOW_BLUR_USAGE,
                ),
                GpuTexture::new(
                    &self.device,
                    "vpaint blur f32 temp 1",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba32Float,
                    GLOW_BLUR_USAGE,
                ),
            ]);
        }
    }

    fn ensure_outline_mask(&mut self, width: u32, height: u32) {
        if self
            .outline_mask
            .as_ref()
            .is_none_or(|texture| texture.size() != (width, height))
        {
            self.outline_mask = Some(GpuTexture::new(
                &self.device,
                "vpaint outline mask",
                width,
                height,
                wgpu::TextureFormat::Rgba8Unorm,
                OUTLINE_MASK_USAGE,
            ));
        }
    }

    fn ensure_effect_readback(&mut self, readback_size: u64) {
        if self
            .effect_readback
            .as_ref()
            .is_none_or(|buffer| buffer.size() < readback_size)
        {
            self.effect_readback = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vpaint effect readback"),
                size: readback_size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
    }

    /// Appends the texture-to-buffer copy onto `encoder`, submits once, maps
    /// the readback buffer and returns the resulting CPU [`Surface`].
    fn submit_and_read_surface(
        &self,
        mut encoder: wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        width: u32,
        height: u32,
        padded_row: u64,
    ) -> Result<Surface, GpuError> {
        let readback = self.effect_readback.as_ref().expect("readback buffer");
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row as u32),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        self.readback_surface(readback, width, height, padded_row)
    }

    /// Maps a texture readback buffer, waits for completion and strips the
    /// 256-byte row padding directly into a tightly packed RGBA8 [`Surface`].
    fn readback_surface(
        &self,
        buffer: &wgpu::Buffer,
        width: u32,
        height: u32,
        padded_row: u64,
    ) -> Result<Surface, GpuError> {
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let _ = self.device.poll(wgpu::Maintain::Wait);
        let map_result = receiver
            .recv()
            .map_err(|_| GpuError::Readback("map callback was not invoked".into()))?;
        map_result.map_err(|error| GpuError::Readback(error.to_string()))?;

        let row_bytes = width as usize * 4;
        let padded = padded_row as usize;
        let data = slice.get_mapped_range();
        let mut surface = Surface::transparent(width, height);
        let dst = surface.as_bytes_mut();
        if padded == row_bytes {
            dst.copy_from_slice(&data[..row_bytes * height as usize]);
        } else {
            for (row, dst_row) in dst.chunks_exact_mut(row_bytes).enumerate() {
                let start = row * padded;
                dst_row.copy_from_slice(&data[start..start + row_bytes]);
            }
        }
        drop(data);
        buffer.unmap();
        Ok(surface)
    }

    fn composite_inner(
        &mut self,
        doc: &Document,
        partial: Option<PartialUpload>,
    ) -> Result<(), GpuError> {
        let (width, height) = (doc.width(), doc.height());
        if width == 0 || height == 0 {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: "width and height must be greater than 0".into(),
            });
        }
        if width > self.max_dimension || height > self.max_dimension {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: format!(
                    "exceeds the maximum texture size of {} px",
                    self.max_dimension
                ),
            });
        }

        self.last_adjustment_passes = 0;
        if doc.has_adjustments() || doc.has_groups() {
            self.last_composite_layout = None;
            return self.composite_adjustment_layers(doc, partial);
        }

        // Fast path: no groups and no adjustment layers, so every entry in
        // `doc.layers()` is a top-level bitmap layer. Evaluating masks lazily
        // (only on cache misses) avoids re-running CPU mask application/feather
        // on unchanged layers.
        let layers = doc.layers();
        let visible: Vec<_> = layers
            .iter()
            .filter(|layer| {
                layer.visible
                    && layer.opacity.is_finite()
                    && layer.opacity > 0.0
                    && layer.surface.width() == width
                    && layer.surface.height() == height
            })
            .collect();

        // Compute structural layout fingerprint for hardware dirty-rect scissoring.
        let layout_hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            width.hash(&mut h);
            height.hash(&mut h);
            visible.len().hash(&mut h);
            for layer in &visible {
                layer.id.hash(&mut h);
                layer.blend_mode.shader_id().hash(&mut h);
                layer.opacity.clamp(0.0, 1.0).to_bits().hash(&mut h);
                layer.greyout.hash(&mut h);
                if layer.greyout {
                    layer.greyout_color.hash(&mut h);
                }
            }
            h.finish()
        };

        // Cache invalidation: a canvas resize invalidates every cached layer
        // texture (the textures are re-created at the new size below).
        let size_changed = self.size != (width, height) || self.display.size() != (width, height);
        if size_changed {
            self.layer_cache.clear();
            self.child_layer_cache.clear();
            self.last_composite_layout = None;
        }
        self.ensure_resources(width, height, visible.len());

        // Partial upload is valid for any top-level bitmap layer that is either
        // unmasked OR has an unfeathered mask matching canvas dimensions (feathered
        // masks have nonlocal blur footprints and take the full upload path).
        let partial = partial.filter(|upload| {
            layers.iter().any(|layer| {
                layer.id == upload.layer_id
                    && !layer.is_group()
                    && !layer.mask.as_ref().is_some_and(|mask| {
                        mask.enabled
                            && (mask.feather > 0.0
                                || mask.surface.width() != width
                                || mask.surface.height() != height)
                    })
            })
        });

        // Upload only changed layer surfaces as raw RGBA8 bytes: the layer
        // textures use `Rgba8Unorm` (not `*Srgb`) so the shader receives the
        // stored encoded values exactly like the CPU reference does.
        // Structural revisions skip unchanged layers without reading pixels.
        self.last_layer_uploads = 0;
        self.last_upload_bytes = 0;
        let mut partial_rect_used: Option<vpaint_core::Rect> = None;
        let mut full_upload_occurred = false;
        for layer in &visible {
            let revision = layer.render_revision();
            let cached_matches_size = self
                .layer_cache
                .get(&layer.id)
                .is_some_and(|cached| cached.width == width && cached.height == height);

            if let Some(upload) = partial
                && upload.layer_id == layer.id
                && cached_matches_size
                && let Some(rect) = clip_rect_to_surface(upload.rect, width, height)
            {
                // Update only the dirty rect. Even when the signature is
                // already current, the partial path stays authoritative (the
                // caller promised the change is inside the rect).
                let cached = self.layer_cache.get_mut(&layer.id).ok_or_else(|| {
                    GpuError::Resource(format!("Layer-Textur {} fehlt im Cache", layer.id))
                })?;
                if let Some(mask) = layer.mask.as_ref().filter(|m| m.enabled) {
                    // Apply unfeathered mask ONLY inside the dirty rect into reusable scratch.
                    let density = if mask.density.is_finite() {
                        mask.density.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let invert = mask.invert;
                    let rw = rect.width as usize;
                    let rh = rect.height as usize;
                    let surf_w = width as usize;
                    let src_px = layer.surface.pixels();
                    let mask_px = mask.surface.pixels();
                    self.partial_mask_scratch.clear();
                    self.partial_mask_scratch.reserve(rw * rh * 4);
                    for ly in 0..rh {
                        let row = (rect.y as usize + ly) * surf_w + rect.x as usize;
                        for lx in 0..rw {
                            let mut px = src_px[row + lx];
                            if px.a != 0 {
                                let cov = f32::from(mask_px[row + lx].a) * (1.0 / 255.0);
                                let cov = if invert { 1.0 - cov } else { cov };
                                px.a = (f32::from(px.a) * cov * density).round() as u8;
                            }
                            self.partial_mask_scratch
                                .extend_from_slice(&[px.r, px.g, px.b, px.a]);
                        }
                    }
                    self.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &cached.texture.texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: rect.x as u32,
                                y: rect.y as u32,
                                z: 0,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        &self.partial_mask_scratch,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(rect.width * 4),
                            rows_per_image: Some(rect.height),
                        },
                        wgpu::Extent3d {
                            width: rect.width,
                            height: rect.height,
                            depth_or_array_layers: 1,
                        },
                    );
                } else {
                    let row_bytes = width * 4;
                    let offset = (rect.y as usize * width as usize + rect.x as usize) * 4;
                    let data = &layer.surface.as_bytes()[offset..];
                    self.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &cached.texture.texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: rect.x as u32,
                                y: rect.y as u32,
                                z: 0,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        data,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(row_bytes),
                            rows_per_image: Some(rect.height),
                        },
                        wgpu::Extent3d {
                            width: rect.width,
                            height: rect.height,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                cached.revision = revision;
                self.last_layer_uploads += 1;
                self.last_upload_bytes += (rect.width as usize) * (rect.height as usize) * 4;
                partial_rect_used = Some(rect);
                continue;
            }
            // Empty/clipped-away rect falls through to a full upload.

            let needs_upload = match self.layer_cache.get(&layer.id) {
                Some(cached) => {
                    cached.revision != revision || cached.width != width || cached.height != height
                }
                None => true,
            };
            if !needs_upload {
                continue;
            }
            full_upload_occurred = true;
            let masked_surface = layer
                .mask
                .as_ref()
                .is_some_and(|mask| mask.enabled)
                .then(|| layer.masked_surface());
            let bytes = masked_surface
                .as_ref()
                .map_or_else(|| layer.surface.as_bytes(), Surface::as_bytes);
            if let Some(cached) = self
                .layer_cache
                .get_mut(&layer.id)
                .filter(|cached| cached.width == width && cached.height == height)
            {
                // Reuse the existing GPU texture allocation in-place.
                self.queue.write_texture(
                    cached.texture.texture.as_image_copy(),
                    bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                cached.revision = revision;
            } else {
                let texture = GpuTexture::new(
                    &self.device,
                    "vpaint layer",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba8Unorm,
                    LAYER_USAGE,
                );
                self.queue.write_texture(
                    texture.texture.as_image_copy(),
                    bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                self.layer_cache.insert(
                    layer.id,
                    CachedLayerTexture {
                        revision,
                        width,
                        height,
                        texture,
                        bind_groups: [None, None],
                        bind_gen: 0,
                    },
                );
            }
            self.last_layer_uploads += 1;
            self.last_upload_bytes += (width as usize) * (height as usize) * 4;
        }

        // Prune layers that no longer exist in the document. Hidden layers stay
        // cached so toggling visibility does not force a re-upload.
        if layers.len() <= 32 {
            self.layer_cache
                .retain(|id, _| layers.iter().any(|layer| layer.id == *id));
        } else {
            let current_ids: HashSet<u64> = layers.iter().map(|layer| layer.id).collect();
            self.layer_cache.retain(|id, _| current_ids.contains(id));
        }
        self.child_layer_cache.clear();

        // Hardware dirty-rect scissoring: when the display texture already holds
        // a valid composite of this exact layer layout and ONLY one partial rect
        // changed, dispatch compute & copy strictly within that dirty rect!
        let scissor = if !full_upload_occurred
            && !size_changed
            && !visible.is_empty()
            && self.last_composite_layout == Some(layout_hash)
        {
            partial_rect_used
        } else {
            None
        };
        let (disp_x, disp_y, disp_w, disp_h) = match scissor {
            Some(r) => (r.x as u32, r.y as u32, r.width, r.height),
            None => (0, 0, width, height),
        };

        let ping = self
            .ping
            .as_ref()
            .ok_or_else(|| GpuError::Resource("Ping-Pong-Texturen fehlen".into()))?;
        let uniform_buffer = &self.uniform_buffer;

        let pass_count = visible.len().max(1);
        let stride = self.uniform_stride as usize;
        let uniform_len = pass_count * stride;
        if self.uniform_scratch.len() < uniform_len {
            self.uniform_scratch.resize(uniform_len, 0);
        }
        let uniform_bytes = &mut self.uniform_scratch[..uniform_len];
        uniform_bytes.fill(0);
        for (slot, layer) in visible.iter().enumerate() {
            let mut params = LayerParams::for_layer(
                layer.blend_mode.shader_id(),
                u32::from(slot == 0),
                1,
                layer.opacity.clamp(0.0, 1.0),
                layer.greyout.then_some(layer.greyout_color),
            );
            if scissor.is_some() {
                params = params.with_region(disp_x, disp_y, disp_w, disp_h);
            }
            let start = slot * stride;
            uniform_bytes[start..start + PARAMS_SIZE as usize]
                .copy_from_slice(bytemuck::bytes_of(&params));
        }
        if visible.is_empty() {
            let params = LayerParams::untinted(0, 1, 0, 0.0);
            uniform_bytes[..PARAMS_SIZE as usize].copy_from_slice(bytemuck::bytes_of(&params));
        }
        self.queue.write_buffer(uniform_buffer, 0, uniform_bytes);

        let ping_gen = self.ping_gen;
        let device = &self.device;
        let layout = &self.bind_group_layout;
        let layer_cache = &mut self.layer_cache;
        let clear_bind_group = &mut self.clear_bind_group;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vpaint composite"),
        });

        let wg_x = disp_w.div_ceil(WORKGROUP_SIZE);
        let wg_y = disp_h.div_ceil(WORKGROUP_SIZE);
        let mut src = 0usize;
        let mut dst = 1usize;
        for slot in 0..pass_count {
            let uniform_offset = (slot as u64 * self.uniform_stride) as u32;
            if slot < visible.len() {
                let layer_id = visible[slot].id;
                let cached = layer_cache.get_mut(&layer_id).ok_or_else(|| {
                    GpuError::Resource(format!("Layer-Textur {} fehlt im Cache", layer_id))
                })?;
                if cached.bind_gen != ping_gen {
                    cached.bind_groups = [None, None];
                    cached.bind_gen = ping_gen;
                }
                let bind_group = cached.bind_groups[src].get_or_insert_with(|| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("vpaint composite bind group"),
                        layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: uniform_buffer,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(PARAMS_SIZE),
                                }),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(&ping[src].view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(&ping[dst].view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::TextureView(&cached.texture.view),
                            },
                        ],
                    })
                });
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("vpaint composite pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &*bind_group, &[uniform_offset]);
                pass.dispatch_workgroups(wg_x, wg_y, 1);
            } else {
                // Only used by the clear pass; the shader returns early there.
                if clear_bind_group.as_ref().is_none_or(|(g, _)| *g != ping_gen) {
                    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("vpaint clear bind group"),
                        layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: uniform_buffer,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(PARAMS_SIZE),
                                }),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(&ping[0].view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(&ping[1].view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::TextureView(&ping[0].view),
                            },
                        ],
                    });
                    *clear_bind_group = Some((ping_gen, bg));
                }
                let (_, bg) = clear_bind_group.as_ref().unwrap();
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("vpaint composite clear pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, bg, &[uniform_offset]);
                pass.dispatch_workgroups(wg_x, wg_y, 1);
            }
            std::mem::swap(&mut src, &mut dst);
        }

        // The compositor writes `Rgba8Unorm` (storage texture formats cannot be
        // sRGB); copy only the scissored dirty rect (or full canvas) into display.
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &ping[src].texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: disp_x,
                    y: disp_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &self.display.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: disp_x,
                    y: disp_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: disp_w,
                height: disp_h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        self.size = (width, height);
        self.last_composite_layout = Some(layout_hash);
        Ok(())
    }

    /// Ensures `surface` is uploaded in [`Self::onion_cache`] and returns its
    /// index. Reuses existing `GpuTexture` allocations in-place on LRU eviction
    /// to avoid Vulkan image allocation churn when scrubbing long timelines.
    fn ensure_onion_texture(&mut self, surface: &Surface) -> usize {
        let width = surface.width();
        let height = surface.height();
        let rev = surface.revision();
        self.onion_clock = self.onion_clock.wrapping_add(1);
        let tick = self.onion_clock;

        if let Some(idx) = self.onion_cache.iter().position(|entry| {
            entry.revision == rev && entry.width == width && entry.height == height
        }) {
            self.onion_cache[idx].last_used = tick;
            return idx;
        }

        let frame_bytes = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        // Always allow at least 8 concurrent textures so active + up to 6 onion
        // ghosts never self-evict within a single command submission.
        let max_entries = (MAX_ONION_CACHE_BYTES / frame_bytes.max(1))
            .clamp(4, MAX_ONION_CACHE_TEXTURES);

        self.last_onion_uploads += 1;
        self.last_upload_bytes += frame_bytes;

        if self.onion_cache.len() >= max_entries
            && let Some((evict_idx, _)) = self
                .onion_cache
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_used)
        {
            if self.onion_cache[evict_idx].width == width
                && self.onion_cache[evict_idx].height == height
            {
                let entry = &mut self.onion_cache[evict_idx];
                self.queue.write_texture(
                    entry.texture.texture.as_image_copy(),
                    surface.as_bytes(),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                entry.revision = rev;
                entry.last_used = tick;
                return evict_idx;
            }
            self.onion_cache.swap_remove(evict_idx);
        }

        let texture = GpuTexture::new(
            &self.device,
            "vpaint onion frame",
            width,
            height,
            wgpu::TextureFormat::Rgba8Unorm,
            LAYER_USAGE,
        );
        self.queue.write_texture(
            texture.texture.as_image_copy(),
            surface.as_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.onion_cache.push(CachedOnionTexture {
            revision: rev,
            width,
            height,
            last_used: tick,
            texture,
            bind_groups: [None, None],
            bind_gen: 0,
        });
        self.onion_cache.len() - 1
    }

    fn composite_with_onion_inner(
        &mut self,
        doc: &Document,
        partial: Option<PartialUpload>,
        precomposited_active: Option<&Surface>,
        onion_ghosts: &[OnionGhost<'_>],
    ) -> Result<(), GpuError> {
        let (width, height) = (doc.width(), doc.height());
        if width == 0 || height == 0 || width > self.max_dimension || height > self.max_dimension {
            return self.composite_inner(doc, partial);
        }

        let valid_ghosts: Vec<OnionGhost<'_>> = onion_ghosts
            .iter()
            .copied()
            .filter(|g| {
                g.surface.width() == width
                    && g.surface.height() == height
                    && g.opacity.is_finite()
                    && g.opacity > 0.0
            })
            .collect();
        if precomposited_active.is_some() || !valid_ghosts.is_empty() {
            self.last_composite_layout = None;
        }

        // Fast playback/frame-flip path: if the caller supplied a precomposited
        // active frame (e.g. during timeline Play), serve BOTH the active frame
        // and any onion ghosts straight from `onion_cache` in VRAM!
        if let Some(active_surface) = precomposited_active
            .filter(|s| s.width() == width && s.height() == height)
        {
            self.last_layer_uploads = 0;
            self.last_upload_bytes = 0;
            self.last_adjustment_passes = 0;
            let size_changed =
                self.size != (width, height) || self.display.size() != (width, height);
            if size_changed {
                self.layer_cache.clear();
                self.child_layer_cache.clear();
                self.onion_cache.clear();
            }
            let total_passes = 1 + valid_ghosts.len();
            self.ensure_resources(width, height, total_passes);

            let active_rev = active_surface.revision();
            self.ensure_onion_texture(active_surface);
            let mut ghost_revs = Vec::with_capacity(valid_ghosts.len());
            for ghost in &valid_ghosts {
                self.ensure_onion_texture(ghost.surface);
                ghost_revs.push((
                    ghost.surface.revision(),
                    ghost.opacity.clamp(0.0, 1.0),
                    ghost.tint,
                ));
            }

            let stride = self.uniform_stride as usize;
            let uniform_len = total_passes * stride;
            if self.uniform_scratch.len() < uniform_len {
                self.uniform_scratch.resize(uniform_len, 0);
            }
            let uniform_bytes = &mut self.uniform_scratch[..uniform_len];
            uniform_bytes.fill(0);
            let active_params = LayerParams::untinted(0, 1, 1, 1.0);
            uniform_bytes[..PARAMS_SIZE as usize]
                .copy_from_slice(bytemuck::bytes_of(&active_params));
            for (i, &(_, opacity, tint)) in ghost_revs.iter().enumerate() {
                let params = LayerParams::with_tint(0, 0, 1, opacity, tint);
                let start = (i + 1) * stride;
                uniform_bytes[start..start + PARAMS_SIZE as usize]
                    .copy_from_slice(bytemuck::bytes_of(&params));
            }
            self.queue
                .write_buffer(&self.uniform_buffer, 0, uniform_bytes);

            let ping = self
                .ping
                .as_ref()
                .ok_or_else(|| GpuError::Resource("Ping-Pong-Texturen fehlen".into()))?;
            let ping_gen = self.ping_gen;
            let uniform_buffer = &self.uniform_buffer;
            let device = &self.device;
            let layout = &self.bind_group_layout;
            let onion_cache = &mut self.onion_cache;
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint playback+onion composite"),
            });

            let mut src = 0usize;
            let mut dst = 1usize;
            for slot in 0..total_passes {
                let rev = if slot == 0 {
                    active_rev
                } else {
                    ghost_revs[slot - 1].0
                };
                let entry = onion_cache
                    .iter_mut()
                    .find(|e| e.revision == rev && e.width == width && e.height == height)
                    .ok_or_else(|| GpuError::Resource("Onion-Textur fehlt im Cache".into()))?;
                if entry.bind_gen != ping_gen {
                    entry.bind_groups = [None, None];
                    entry.bind_gen = ping_gen;
                }
                let bind_group = entry.bind_groups[src].get_or_insert_with(|| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("vpaint onion bind group"),
                        layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: uniform_buffer,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(PARAMS_SIZE),
                                }),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(&ping[src].view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(&ping[dst].view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::TextureView(&entry.texture.view),
                            },
                        ],
                    })
                });
                let uniform_offset = (slot as u64 * self.uniform_stride) as u32;
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("vpaint onion pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &*bind_group, &[uniform_offset]);
                pass.dispatch_workgroups(
                    width.div_ceil(WORKGROUP_SIZE),
                    height.div_ceil(WORKGROUP_SIZE),
                    1,
                );
                drop(pass);
                std::mem::swap(&mut src, &mut dst);
            }

            encoder.copy_texture_to_texture(
                ping[src].texture.as_image_copy(),
                self.display.texture.as_image_copy(),
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            self.queue.submit(Some(encoder.finish()));
            self.size = (width, height);
            return Ok(());
        }

        // Standard active editing path: composite `doc` (using `partial` dirty-rect
        // upload when painting!) into `self.display`, then blend cached VRAM onion
        // ghosts on top if any are active.
        self.composite_inner(doc, partial)?;
        if valid_ghosts.is_empty() {
            return Ok(());
        }

        self.ensure_resources(width, height, valid_ghosts.len());
        let mut ghost_revs = Vec::with_capacity(valid_ghosts.len());
        for ghost in &valid_ghosts {
            self.ensure_onion_texture(ghost.surface);
            ghost_revs.push((
                ghost.surface.revision(),
                ghost.opacity.clamp(0.0, 1.0),
                ghost.tint,
            ));
        }

        let stride = self.uniform_stride as usize;
        let uniform_len = ghost_revs.len() * stride;
        if self.uniform_scratch.len() < uniform_len {
            self.uniform_scratch.resize(uniform_len, 0);
        }
        let uniform_bytes = &mut self.uniform_scratch[..uniform_len];
        uniform_bytes.fill(0);
        for (slot, &(_, opacity, tint)) in ghost_revs.iter().enumerate() {
            let params = LayerParams::with_tint(0, 0, 1, opacity, tint);
            let start = slot * stride;
            uniform_bytes[start..start + PARAMS_SIZE as usize]
                .copy_from_slice(bytemuck::bytes_of(&params));
        }
        self.queue
            .write_buffer(&self.uniform_buffer, 0, uniform_bytes);

        let ping = self
            .ping
            .as_ref()
            .ok_or_else(|| GpuError::Resource("Ping-Pong-Texturen fehlen".into()))?;
        let ping_gen = self.ping_gen;
        let uniform_buffer = &self.uniform_buffer;
        let device = &self.device;
        let layout = &self.bind_group_layout;
        let onion_cache = &mut self.onion_cache;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vpaint onion overlay"),
        });

        // Seed ping[0] from the freshly composited active frame in VRAM.
        encoder.copy_texture_to_texture(
            self.display.texture.as_image_copy(),
            ping[0].texture.as_image_copy(),
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        let mut src = 0usize;
        let mut dst = 1usize;
        for (slot, &(rev, _, _)) in ghost_revs.iter().enumerate() {
            let entry = onion_cache
                .iter_mut()
                .find(|e| e.revision == rev && e.width == width && e.height == height)
                .ok_or_else(|| GpuError::Resource("Onion-Textur fehlt im Cache".into()))?;
            if entry.bind_gen != ping_gen {
                entry.bind_groups = [None, None];
                entry.bind_gen = ping_gen;
            }
            let bind_group = entry.bind_groups[src].get_or_insert_with(|| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("vpaint onion overlay bind group"),
                    layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: uniform_buffer,
                                offset: 0,
                                size: wgpu::BufferSize::new(PARAMS_SIZE),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&ping[src].view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&ping[dst].view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&entry.texture.view),
                        },
                    ],
                })
            });
            let uniform_offset = (slot as u64 * self.uniform_stride) as u32;
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint onion overlay pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &*bind_group, &[uniform_offset]);
            pass.dispatch_workgroups(
                width.div_ceil(WORKGROUP_SIZE),
                height.div_ceil(WORKGROUP_SIZE),
                1,
            );
            drop(pass);
            std::mem::swap(&mut src, &mut dst);
        }

        encoder.copy_texture_to_texture(
            ping[src].texture.as_image_copy(),
            self.display.texture.as_image_copy(),
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Re-creates the ping-pong/display textures when the document size changed
    /// and grows the per-layer uniform buffer as needed. Layer textures live in
    /// [`Self::layer_cache`] and are managed by `composite_inner`.
    fn ensure_resources(&mut self, width: u32, height: u32, layer_count: usize) {
        if self.size != (width, height) || self.display.size() != (width, height) {
            self.onion_cache.clear();
            self.ping = Some([
                GpuTexture::new(
                    &self.device,
                    "vpaint accumulator 0",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba8Unorm,
                    ACCUMULATOR_USAGE,
                ),
                GpuTexture::new(
                    &self.device,
                    "vpaint accumulator 1",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba8Unorm,
                    ACCUMULATOR_USAGE,
                ),
            ]);
            self.display = GpuTexture::new(
                &self.device,
                "vpaint display (Rgba8UnormSrgb)",
                width,
                height,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                DISPLAY_USAGE,
            );
            self.ping_gen = self.ping_gen.wrapping_add(1);
            self.clear_bind_group = None;
        } else if self.ping.is_none() {
            // First composite for the initial 1x1 display texture.
            self.ping = Some([
                GpuTexture::new(
                    &self.device,
                    "vpaint accumulator 0",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba8Unorm,
                    ACCUMULATOR_USAGE,
                ),
                GpuTexture::new(
                    &self.device,
                    "vpaint accumulator 1",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba8Unorm,
                    ACCUMULATOR_USAGE,
                ),
            ]);
            self.ping_gen = self.ping_gen.wrapping_add(1);
            self.clear_bind_group = None;
        }

        let needed_capacity = layer_count.max(1);
        if self.uniform_capacity < needed_capacity {
            self.uniform_buffer =
                create_uniform_buffer(&self.device, self.uniform_stride, needed_capacity);
            self.uniform_capacity = needed_capacity;
            self.ping_gen = self.ping_gen.wrapping_add(1);
            self.clear_bind_group = None;
        }
    }

    /// Reads back the current display texture. Test-only helper for the
    /// headless Vulkan tests.
    #[cfg(test)]
    pub(crate) fn read_display_rgba(&self) -> Vec<u8> {
        let (width, height) = self.size;
        let unpadded_row = width as usize * 4;
        let row_alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
        let padded_row = unpadded_row.div_ceil(row_alignment) * row_alignment;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint display readback"),
            size: (padded_row * height as usize) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint display readback"),
            });
        encoder.copy_texture_to_buffer(
            self.display.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row as u32),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let _ = self.device.poll(wgpu::Maintain::Wait);
        let map_result = receiver.recv().expect("readback map callback");
        map_result.expect("readback buffer mapping failed");

        let data = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity(unpadded_row * height as usize);
        for row in 0..height as usize {
            let start = row * padded_row;
            pixels.extend_from_slice(&data[start..start + unpadded_row]);
        }
        drop(data);
        buffer.unmap();
        pixels
    }

    /// Format of the display texture; must be `Rgba8UnormSrgb` for egui.
    #[cfg(test)]
    pub(crate) fn display_format(&self) -> wgpu::TextureFormat {
        self.display.texture.format()
    }
}

/// Returns `true` when `sanitized` can run inside a VRAM-resident ping-pong
/// chain without intermediate CPU readbacks or dedicated multi-pass textures.
fn is_vram_chainable(sanitized: &EffectSpec) -> bool {
    if sanitized.runs_on_cpu_only() {
        return false;
    }
    !matches!(
        sanitized,
        EffectSpec::AutoLevel
            | EffectSpec::SurfaceBlur { .. }
            | EffectSpec::ReduceNoise { .. }
            | EffectSpec::Outline { .. }
            | EffectSpec::Glow { .. }
            | EffectSpec::DropShadow { .. }
            | EffectSpec::UnsharpMask { .. }
            | EffectSpec::HighPass { .. }
            | EffectSpec::Clarity { .. }
            | EffectSpec::InnerShadow { .. }
            | EffectSpec::InnerGlow { .. }
            | EffectSpec::TiltShift { .. }
            | EffectSpec::Halation { .. }
    )
}

/// Prepares `(NeighborhoodParams, aux_floats)` for a single-pass neighborhood
/// effect inside `apply_effect_chain`. Returns `None` if `spec` is not a
/// neighborhood effect, `Some(None)` if it is a no-op, and `Some(Some(...))`
/// when it should be dispatched.
fn prepare_chain_neighborhood_step(
    spec: &EffectSpec,
) -> Option<Option<(NeighborhoodParams, Vec<f32>)>> {
    let mode = spec.mode_id();
    let zeroes = || vec![0.0f32; 32];
    let params = |block_size, strength, direction, _padding2| NeighborhoodParams {
        mode,
        block_size,
        strength,
        _padding: 0,
        direction,
        _padding2,
    };
    match *spec {
        EffectSpec::Pixelate { size } => Some(Some((params(size, 0.0, [0.0, 0.0], [0.0, 0.0]), zeroes()))),
        EffectSpec::EdgeDetect { strength } => Some(Some((params(0, strength, [0.0, 0.0], [0.0, 0.0]), zeroes()))),
        EffectSpec::Sharpen { amount } => Some(Some((params(0, amount, [0.0, 0.0], [0.0, 0.0]), zeroes()))),
        EffectSpec::Emboss { amount } => Some(Some((params(0, amount, [0.0, 0.0], [0.0, 0.0]), zeroes()))),
        EffectSpec::OilPaint { brush_size } => Some(Some((params(brush_size, 0.0, [0.0, 0.0], [0.0, 0.0]), zeroes()))),
        EffectSpec::MotionBlur { distance, angle } => {
            let tap_radius = distance.round().clamp(0.0, 64.0) as u32;
            let (sin, cos) = angle.to_radians().sin_cos();
            Some(Some((params(tap_radius, 0.0, [cos, sin], [0.0, 0.0]), zeroes())))
        }
        EffectSpec::PencilSketch { strength } => Some(Some((params(0, strength, [0.0, 0.0], [0.0, 0.0]), zeroes()))),
        EffectSpec::InkSketch { strength } => Some(Some((params(0, strength, [0.0, 0.0], [0.0, 0.0]), zeroes()))),
        EffectSpec::SharpenLaplacian { amount } => {
            if amount <= 0.0 {
                Some(None)
            } else {
                Some(Some((params(0, amount, [0.0, 0.0], [0.0, 0.0]), zeroes())))
            }
        }
        EffectSpec::DirectionalEmboss { angle, strength } => {
            let (sin, cos) = angle.to_radians().sin_cos();
            Some(Some((
                params(0, strength, [cos.round(), sin.round()], [0.0, 0.0]),
                zeroes(),
            )))
        }
        EffectSpec::RadialBlur { angle_degrees } => {
            if angle_degrees <= 0.0 {
                Some(None)
            } else {
                let angle = angle_degrees.to_radians();
                let mut rotation = vec![0.0f32; 32];
                for (step, pair) in rotation.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let t = step as f32 / 15.0;
                    let (sine, cosine) = (t * angle).sin_cos();
                    pair[0] = sine;
                    pair[1] = cosine;
                }
                Some(Some((params(0, angle, [0.0, 0.0], [0.0, 0.0]), rotation)))
            }
        }
        EffectSpec::ZoomBlur { amount } => {
            if amount <= 0.0 {
                Some(None)
            } else {
                let mut rotation = vec![0.0f32; 32];
                for (step, slot) in rotation.iter_mut().take(16).enumerate() {
                    let t = step as f32 / 15.0;
                    *slot = 1.0 - t * amount;
                }
                Some(Some((params(0, amount, [0.0, 0.0], [0.0, 0.0]), rotation)))
            }
        }
        EffectSpec::Bulge { amount } => {
            if amount == 0.0 {
                Some(None)
            } else {
                let exponent = if amount <= -1.0 {
                    0.0
                } else {
                    1.0 / (1.0 + amount)
                };
                Some(Some((params(0, exponent, [amount, 0.0], [0.0, 0.0]), zeroes())))
            }
        }
        EffectSpec::Twist { angle_degrees } => {
            if angle_degrees == 0.0 {
                Some(None)
            } else {
                Some(Some((
                    params(0, angle_degrees.to_radians(), [0.0, 0.0], [0.0, 0.0]),
                    zeroes(),
                )))
            }
        }
        EffectSpec::Bevel {
            angle_degrees,
            strength,
        } => {
            let angle = sanitize_bevel_angle(angle_degrees);
            let strength = sanitize_bevel_strength(strength);
            if strength == 0.0 {
                Some(None)
            } else {
                let (sine, cosine) = angle.to_radians().sin_cos();
                Some(Some((params(0, strength, [cosine, sine], [0.0, 0.0]), zeroes())))
            }
        }
        EffectSpec::MedianBlur { radius } => {
            Some(Some((params(radius, 0.0, [0.0, 0.0], [0.0, 0.0]), zeroes())))
        }
        EffectSpec::FragmentBlur {
            fragments,
            distance,
            rotation_degrees,
        } => {
            if distance <= 0.0 {
                Some(None)
            } else {
                let rotation = rotation_degrees.to_radians();
                let step = std::f32::consts::TAU / fragments as f32;
                let mut offsets = vec![0.0f32; fragments as usize * 2];
                for fragment in 0..fragments as usize {
                    let angle = rotation + step * fragment as f32;
                    let (sine, cosine) = angle.sin_cos();
                    offsets[fragment * 2] = cosine * distance;
                    offsets[fragment * 2 + 1] = sine * distance;
                }
                Some(Some((
                    params(fragments, distance, [0.0, 0.0], [0.0, 0.0]),
                    offsets,
                )))
            }
        }
        EffectSpec::Tile {
            tile_size,
            intensity,
            rotation_degrees,
        } => {
            if intensity == 0.0 {
                Some(None)
            } else {
                let scale = std::f32::consts::PI / tile_size as f32;
                let (sine_theta, cosine_theta) = rotation_degrees.to_radians().sin_cos();
                let sign = if intensity < 0.0 { -1.0 } else { 1.0 };
                let strength = intensity * intensity / 10.0 * sign;
                Some(Some((
                    params(0, strength, [sine_theta, cosine_theta], [scale, 0.0]),
                    zeroes(),
                )))
            }
        }
        _ => None,
    }
}

/// Rounds `PARAMS_SIZE` up to the device's uniform dynamic-offset alignment and
/// returns the per-layer stride inside the uniform buffer.
fn uniform_stride(device: &wgpu::Device) -> u64 {
    let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(1);
    PARAMS_SIZE.div_ceil(alignment) * alignment
}

fn create_uniform_buffer(device: &wgpu::Device, stride: u64, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("vpaint layer params"),
        size: stride * capacity as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Pops an error scope and converts a captured error into [`GpuError`].
fn pop_error_scope(
    device: &wgpu::Device,
    make_error: fn(String) -> GpuError,
) -> Result<(), GpuError> {
    match block_on_ready(device.pop_error_scope()) {
        Some(Some(error)) => Err(make_error(error.to_string())),
        Some(None) => Ok(()),
        None => Err(make_error(
            "wgpu error-scope future was not resolved".into(),
        )),
    }
}

/// Minimal executor for `wgpu`'s error-scope futures (the native backend
/// resolves them immediately) without adding an async runtime dependency.
fn block_on_ready<F: Future>(future: F) -> Option<F::Output> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut future = std::pin::pin!(future);
    for _ in 0..1024 {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return Some(output);
        }
        std::thread::yield_now();
    }
    None
}

/// Queries the Vulkan adapter description out-of-band. `GpuEngine::new` only
/// receives eframe's device/queue, and `wgpu` 24 does not expose the adapter
/// info on `Device`, so this creates a short-lived instance for the status text.
fn probe_backend_info() -> String {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
    };
    match block_on_ready(instance.request_adapter(&options)) {
        Some(Some(adapter)) => {
            let info = adapter.get_info();
            format!(
                "{} | {} ({:?}) | Treiber: {} {}",
                info.backend.to_str(),
                info.name,
                info.device_type,
                info.driver,
                info.driver_info
            )
        }
        Some(None) => "vulkan | no Vulkan adapter enumerable".to_string(),
        None => "vulkan | adapter query did not complete".to_string(),
    }
}
