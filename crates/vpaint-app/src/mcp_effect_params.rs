//! Per-effect metadata, sensible initial values, and egui parameter editors
//! for the `MCP Workchains` dialog (`mcp_ui.rs`).

use eframe::egui;
use serde_json::{Map, Value, json};
use vpaint_core::ai_models::{PackKind, builtin_registry};
use vpaint_core::glitch_effects::{
    BITCRUSH_MAX_SHIFT, CHROMA_BLEED_MAX_RADIUS, DROPOUT_MAX_BARS, DROPOUT_MAX_WIDTH,
    ECHO_MAX_COUNT, ECHO_MAX_OFFSET, EDGE_DISPLACE_MAX_AMOUNT, EDGE_DISPLACE_MAX_SHIFT,
    HIGHLIGHT_STREAK_MAX_LENGTH, MACROBLOCK_MAX_AMOUNT, MACROBLOCK_MAX_CELL, MACROBLOCK_MIN_CELL,
    RGB_SPLIT_MAX, TRACKING_MAX_AMOUNT, TRACKING_MAX_BAND, TRACKING_MAX_BAR, TRACKING_MAX_SKEW,
    TRACKING_MIN_BAND,
};
use vpaint_core::photo_effects::{
    CHANNEL_MIXER_MAX_WEIGHT, CHANNEL_MIXER_MIN_WEIGHT, CLARITY_MAX_RADIUS, CLARITY_MIN_RADIUS,
    DEHAZE_MAX_RADIUS, DEHAZE_MIN_RADIUS, DISPLACE_MAX_FREQ, DISPLACE_MAX_SCALE, DISPLACE_MIN_FREQ,
    FILM_GRAIN_MAX_SIZE, FILM_GRAIN_MIN_SIZE, HALATION_MAX_INTENSITY, HALATION_MAX_RADIUS,
    HALATION_MIN_RADIUS, HIGH_PASS_MAX_RADIUS, HIGH_PASS_MAX_STRENGTH, INNER_GLOW_MAX_RADIUS,
    INNER_SHADOW_MAX_OFFSET, INNER_SHADOW_MAX_RADIUS, LENS_BLUR_MAX_BLADES,
    LENS_BLUR_MAX_HIGHLIGHT_BOOST, LENS_BLUR_MAX_RADIUS, LENS_BLUR_MIN_BLADES,
    POLAR_COORDS_POLAR_TO_RECT, POLAR_COORDS_RECT_TO_POLAR, TILT_SHIFT_MAX_RADIUS,
    UNSHARP_MASK_MAX_AMOUNT, UNSHARP_MASK_MAX_RADIUS,
};
use vpaint_core::{EffectSpec, Rgba8};
use vpaint_headless::AiEffectKind;

use crate::effect_menu::{EffectCategory, EffectMenuId};

/// Maps every classical [`EffectSpec`] variant to its [`EffectCategory`].
pub(crate) fn effect_category(spec: &EffectSpec) -> EffectCategory {
    if let Some(menu_id) = EffectMenuId::from_spec(spec) {
        return menu_id.category();
    }
    match spec {
        EffectSpec::SharpenLaplacian { .. } => EffectCategory::Photo,
        EffectSpec::DirectionalEmboss { .. } => EffectCategory::Stylize,
        _ => unreachable!("EffectMenuId::from_spec covers all other EffectSpec variants"),
    }
}

/// Human-readable display title for every classical [`EffectSpec`] variant.
pub(crate) fn effect_display_name(spec: &EffectSpec) -> &'static str {
    match spec {
        EffectSpec::BrightnessContrast { .. } => "Brightness & Contrast",
        EffectSpec::HueSaturation { .. } => "Hue & Saturation",
        EffectSpec::TemperatureTint { .. } => "Temperature & Tint",
        EffectSpec::Bayer { .. } => "Ordered Dither (Bayer)",
        EffectSpec::FloydSteinberg { .. } => "Floyd–Steinberg Dither",
        _ => spec.label(),
    }
}

/// Human-readable display title for an AI effect name (`ALL_AI_EFFECT_NAMES`).
pub(crate) fn ai_effect_display_name(effect: &str) -> &'static str {
    match effect {
        "inpaint" => "AI Object Eraser (Inpaint)",
        "matte" => "AI Remove Background (Matte)",
        "colorize" => "AI Colorize",
        "reference_colorize" => "AI Reference Colorize",
        "upscale" => "AI Super-Resolution (Upscale)",
        "segment" => "AI Smart Select (Segment)",
        "lineart" => "AI Line-Art Extraction",
        "depth" => "AI Depth / Bokeh",
        "deblur" => "AI Neural Deblur",
        "face_restore" => "AI Face Restore",
        "interpolate" => "AI Frame Interpolation",
        _ => "AI Effect",
    }
}

/// Returns a sensible visible starting value for effects whose `EffectSpec::ALL`
/// entry is a neutral no-op, so users immediately see an effect when testing
/// a newly added Workchain step.
pub(crate) fn initial_workchain_spec(spec: EffectSpec) -> EffectSpec {
    match spec {
        EffectSpec::BrightnessContrast { .. } => EffectSpec::BrightnessContrast {
            brightness: 0.0,
            contrast: 0.15,
        },
        EffectSpec::GaussianBlur { .. } => EffectSpec::GaussianBlur { radius: 4.0 },
        EffectSpec::Levels { .. } => EffectSpec::Levels {
            black: 0.05,
            white: 0.95,
            gamma: 1.0,
        },
        EffectSpec::Curves { .. } => EffectSpec::Curves {
            points: [0, 52, 128, 204, 255],
        },
        EffectSpec::HueSaturation { .. } => EffectSpec::HueSaturation {
            hue: 0.0,
            saturation: 0.25,
            lightness: 0.0,
        },
        EffectSpec::Exposure { .. } => EffectSpec::Exposure { amount: 0.3 },
        EffectSpec::TemperatureTint { .. } => EffectSpec::TemperatureTint {
            temperature: 0.25,
            tint: 0.0,
        },
        EffectSpec::Desaturate { .. } => EffectSpec::Desaturate { amount: 0.5 },
        EffectSpec::ColorBalance { .. } => EffectSpec::ColorBalance {
            cyan_red: 0.2,
            magenta_green: 0.0,
            yellow_blue: -0.15,
        },
        EffectSpec::HighlightsShadows { .. } => EffectSpec::HighlightsShadows {
            highlights: 0.0,
            shadows: 0.25,
        },
        EffectSpec::Lens { .. } => EffectSpec::Lens { amount: 0.3 },
        EffectSpec::PolarInversion { .. } => EffectSpec::PolarInversion { amount: 0.5 },
        EffectSpec::Soften { .. } => EffectSpec::Soften { amount: 0.35 },
        EffectSpec::Vibrance { amount } if amount == 0.0 => EffectSpec::Vibrance { amount: 0.35 },
        EffectSpec::PaletteMap {
            colors,
            softness,
            preserve_luminance,
            ..
        } => EffectSpec::PaletteMap {
            colors,
            softness,
            strength: 0.75,
            preserve_luminance,
        },
        EffectSpec::ColorTransfer {
            moments,
            preserve_luminance,
            ..
        } => EffectSpec::ColorTransfer {
            moments,
            preserve_luminance,
            strength: 0.5,
        },
        EffectSpec::HistogramMatch {
            target_quantiles,
            preserve_luminance,
            ..
        } => EffectSpec::HistogramMatch {
            target_quantiles,
            preserve_luminance,
            strength: 0.5,
        },
        EffectSpec::CubeLut {
            size,
            table,
            domain_min,
            domain_max,
            ..
        } => EffectSpec::CubeLut {
            size,
            table,
            domain_min,
            domain_max,
            strength: 0.5,
        },
        EffectSpec::SelectiveChroma {
            source_hue,
            hue_width,
            target_hue,
            chroma_scale,
            neutral_threshold,
            ..
        } => EffectSpec::SelectiveChroma {
            source_hue,
            hue_width,
            target_hue,
            chroma_scale,
            neutral_threshold,
            strength: 0.6,
        },
        EffectSpec::ChannelMixer { .. } => EffectSpec::ChannelMixer {
            red: [0.2, 0.8, 0.0],
            green: [0.0, 0.9, 0.1],
            blue: [0.15, 0.0, 0.85],
            monochrome: false,
        },
        other => other,
    }
    .sanitized()
}

/// Concise one-line parameter summary displayed on a Workchain step card header.
pub(crate) fn effect_spec_summary(spec: &EffectSpec) -> String {
    match *spec {
        EffectSpec::Invert
        | EffectSpec::Grayscale
        | EffectSpec::Sepia
        | EffectSpec::InvertAlpha
        | EffectSpec::AutoLevel => String::new(),
        EffectSpec::BrightnessContrast {
            brightness,
            contrast,
        } => format!("B {brightness:+.2}, C {contrast:+.2}"),
        EffectSpec::GaussianBlur { radius } => format!("radius {radius:.1}"),
        EffectSpec::Levels {
            black,
            white,
            gamma,
        } => format!("{black:.2}–{white:.2}, γ {gamma:.2}"),
        EffectSpec::Posterize { levels } => format!("{levels} levels"),
        EffectSpec::Pixelate { size } => format!("{size} px"),
        EffectSpec::EdgeDetect { strength }
        | EffectSpec::PencilSketch { strength }
        | EffectSpec::InkSketch { strength } => format!("strength {strength:.2}"),
        EffectSpec::Threshold { level } => format!("level {level:.2}"),
        EffectSpec::Noise { amount, monochrome } => {
            if monochrome {
                format!("{amount:.2}, mono")
            } else {
                format!("{amount:.2}, color")
            }
        }
        EffectSpec::Sharpen { amount }
        | EffectSpec::Emboss { amount }
        | EffectSpec::SharpenLaplacian { amount }
        | EffectSpec::ZoomBlur { amount }
        | EffectSpec::Bulge { amount }
        | EffectSpec::RedEyeRemoval { amount }
        | EffectSpec::Lens { amount }
        | EffectSpec::PolarInversion { amount }
        | EffectSpec::Soften { amount }
        | EffectSpec::Vibrance { amount }
        | EffectSpec::Thermal { amount }
        | EffectSpec::BleachBypass { amount }
        | EffectSpec::Cyanotype { amount }
        | EffectSpec::NightVision { amount }
        | EffectSpec::Desaturate { amount } => format!("{amount:.2}"),
        EffectSpec::Exposure { amount } => format!("{amount:+.2} EV"),
        EffectSpec::Curves { points } => format!("{points:?}"),
        EffectSpec::Glow { radius, intensity } => {
            format!("r {radius:.1}, int {intensity:.2}")
        }
        EffectSpec::OilPaint { brush_size } => format!("brush {brush_size}"),
        EffectSpec::MotionBlur { distance, angle } => {
            format!("{distance:.1} px @ {angle:.0}°")
        }
        EffectSpec::HueSaturation {
            hue,
            saturation,
            lightness,
        } => format!("H {hue:+.0}°, S {saturation:+.2}, L {lightness:+.2}"),
        EffectSpec::TemperatureTint { temperature, tint } => {
            format!("T {temperature:+.2}, tint {tint:+.2}")
        }
        EffectSpec::Vignette { amount, radius } => {
            format!("{amount:.2}, r {radius:.2}")
        }
        EffectSpec::Clouds { scale, seed } => format!("scale {scale:.0}, seed {seed}"),
        EffectSpec::DropShadow {
            offset_x,
            offset_y,
            radius,
            ..
        } => format!("({offset_x}, {offset_y}), r {radius:.1}"),
        EffectSpec::Outline { width, .. } => format!("{width} px"),
        EffectSpec::DirectionalEmboss { angle, strength } => {
            format!("{angle:.0}°, {strength:.2}")
        }
        EffectSpec::RadialBlur { angle_degrees } | EffectSpec::Twist { angle_degrees } => {
            format!("{angle_degrees:.0}°")
        }
        EffectSpec::BlackAndWhite { red, green, blue } => {
            format!("R {red:.2} G {green:.2} B {blue:.2}")
        }
        EffectSpec::MedianBlur { radius } => format!("r {radius}"),
        EffectSpec::SurfaceBlur { radius, threshold } => {
            format!("r {radius}, thr {threshold}")
        }
        EffectSpec::FragmentBlur {
            fragments,
            distance,
            ..
        } => format!("{fragments}×, {distance:.1} px"),
        EffectSpec::Tile {
            tile_size,
            intensity,
            ..
        } => format!("{tile_size} px, {intensity:.1}"),
        EffectSpec::ColorBalance {
            cyan_red,
            magenta_green,
            yellow_blue,
        } => format!("R {cyan_red:+.2} G {magenta_green:+.2} B {yellow_blue:+.2}"),
        EffectSpec::HighlightsShadows {
            highlights,
            shadows,
        } => format!("H {highlights:+.2}, S {shadows:+.2}"),
        EffectSpec::JuliaFractal {
            zoom, iterations, ..
        } => format!("zoom {zoom:.2}, {iterations} it"),
        EffectSpec::Mandelbrot { zoom, .. } => format!("zoom {zoom:.2}"),
        EffectSpec::Dents { scale, depth } => format!("scale {scale:.0}, depth {depth:.2}"),
        EffectSpec::Bevel {
            angle_degrees,
            strength,
        } => format!("{angle_degrees:.0}°, {strength:.2}"),
        EffectSpec::ReduceNoise { radius, strength } => format!("r {radius}, {strength:.2}"),
        EffectSpec::Solarize { threshold } => format!("thr {threshold:.2}"),
        EffectSpec::Colorize {
            hue,
            saturation,
            amount,
        } => format!("H {hue:.0}°, S {saturation:.2}, {amount:.2}"),
        EffectSpec::Scanlines { spacing, strength } => format!("{spacing} px, {strength:.2}"),
        EffectSpec::ChromaticAberration { offset } => format!("{offset:.1} px"),
        EffectSpec::FrostedGlass { radius, .. } => format!("r {radius}"),
        EffectSpec::Wave {
            wavelength,
            amplitude,
        }
        | EffectSpec::Ripple {
            wavelength,
            amplitude,
        } => format!("λ {wavelength}, amp {amplitude}"),
        EffectSpec::Kaleidoscope { tile, amount } => format!("tile {tile}, {amount:.2}"),
        EffectSpec::Halftone { cell, strength } => format!("cell {cell}, {strength:.2}"),
        EffectSpec::Duotone { amount, .. } | EffectSpec::SplitTone { amount, .. } => {
            format!("{amount:.2}")
        }
        EffectSpec::Slice { band, amount, .. } => format!("band {band}, {amount} px"),
        EffectSpec::Mirror { axis, amount } => {
            let dir = if axis == 0 { "H" } else { "V" };
            format!("{dir}, {amount:.2}")
        }
        EffectSpec::Offset { dx, dy } => format!("({dx}, {dy})"),
        EffectSpec::Shear { amount } => format!("{amount}"),
        EffectSpec::Bayer { levels, amount } => format!("{levels} lvl, {amount:.2}"),
        EffectSpec::BlockShift { cell, amount, .. } => format!("cell {cell}, {amount}"),
        EffectSpec::XdogInk { sigma, tau, .. } => format!("σ {sigma:.2}, τ {tau:.2}"),
        EffectSpec::SobelLines {
            strength,
            threshold,
            ..
        } => format!("{strength:.2}, thr {threshold:.2}"),
        EffectSpec::Hatching {
            angle,
            spacing,
            cross,
            ..
        } => {
            if cross != 0 {
                format!("{angle:.0}°, {spacing:.1} px, cross")
            } else {
                format!("{angle:.0}°, {spacing:.1} px")
            }
        }
        EffectSpec::Contour { levels, thickness } => format!("{levels} lvl, {thickness} px"),
        EffectSpec::GradientMap { amount, .. } => format!("{amount:.2}"),
        EffectSpec::OklchTint { hue, strength, .. } => format!("H {hue:.0}°, {strength:.2}"),
        EffectSpec::PaletteMap {
            softness, strength, ..
        } => format!("soft {softness:.2}, {strength:.2}"),
        EffectSpec::ColorTransfer { strength, .. }
        | EffectSpec::HistogramMatch { strength, .. }
        | EffectSpec::CubeLut { strength, .. } => format!("strength {strength:.2}"),
        EffectSpec::SelectiveChroma {
            source_hue,
            target_hue,
            strength,
            ..
        } => format!("{source_hue:.0}°→{target_hue:.0}°, {strength:.2}"),
        EffectSpec::Neonfy { strength, glow, .. } => format!("{strength:.2}, glow {glow:.2}"),
        EffectSpec::HighlightStreak {
            length, threshold, ..
        } => format!("len {length}, thr {threshold}"),
        EffectSpec::PixelSort { lo, hi, amount, .. } => format!("{lo}–{hi}, {amount:.2}"),
        EffectSpec::TrackingTear { chance, amount, .. } => format!("chance {chance}, {amount} px"),
        EffectSpec::RgbSplit { rx, bx, .. } => format!("R {rx:+}, B {bx:+}"),
        EffectSpec::ChromaBleed { radius, .. } => format!("r {radius}"),
        EffectSpec::EchoTrail { count, dx, dy, .. } => format!("{count}× ({dx}, {dy})"),
        EffectSpec::EdgeDisplace {
            amount, max_shift, ..
        } => format!("{amount}, max {max_shift}"),
        EffectSpec::MacroblockCopy {
            cell,
            chance,
            amount,
            ..
        } => format!("cell {cell}, chance {chance}, {amount}"),
        EffectSpec::BitCrush { amount, .. } => format!("{amount:.2}"),
        EffectSpec::SignalDropout {
            chance, max_bars, ..
        } => format!("chance {chance}, {max_bars} bars"),
        EffectSpec::Atkinson {
            threshold,
            amount,
            color,
        }
        | EffectSpec::FloydSteinberg {
            threshold,
            amount,
            color,
        } => {
            let mode = if color { "color" } else { "mono" };
            format!("thr {threshold:.2}, {amount:.2}, {mode}")
        }
        EffectSpec::PaletteDither {
            kernel,
            amount,
            palette,
        } => {
            let k = if kernel == 0 { "FS" } else { "Atk" };
            let p = if palette == 0 { "6c" } else { "16c" };
            format!("{k}, {p}, {amount:.2}")
        }
        EffectSpec::BlueNoise {
            levels,
            amount,
            color,
        } => {
            let mode = if color { "color" } else { "mono" };
            format!("{levels} lvl, {amount:.2}, {mode}")
        }
        EffectSpec::UnsharpMask {
            radius,
            amount,
            threshold,
        } => format!("r {radius:.1}, {amount:.2}, thr {threshold}"),
        EffectSpec::HighPass { radius, strength } => format!("r {radius:.1}, {strength:.2}"),
        EffectSpec::Clarity { amount, radius } => format!("{amount:+.2}, r {radius:.1}"),
        EffectSpec::Dehaze { amount, radius } => format!("{amount:.2}, r {radius}"),
        EffectSpec::InnerShadow {
            offset_x,
            offset_y,
            radius,
            ..
        } => format!("({offset_x}, {offset_y}), r {radius:.1}"),
        EffectSpec::InnerGlow {
            radius, opacity, ..
        } => format!("r {radius:.1}, {opacity:.2}"),
        EffectSpec::TiltShift {
            focus_y,
            angle_degrees,
            radius,
            ..
        } => format!("y {focus_y:.2}, {angle_degrees:+.0}°, r {radius:.1}"),
        EffectSpec::LensBlur { radius, blades, .. } => format!("r {radius:.1}, {blades} blades"),
        EffectSpec::ChannelMixer {
            red,
            green,
            blue,
            monochrome,
        } => {
            if monochrome {
                format!("mono R {:.2} G {:.2} B {:.2}", red[0], red[1], red[2])
            } else {
                format!("R {:.2} G {:.2} B {:.2}", red[0], green[1], blue[2])
            }
        }
        EffectSpec::FilmGrain {
            amount,
            size,
            monochrome,
            ..
        } => {
            let mode = if monochrome { "mono" } else { "color" };
            format!("{amount:.2}, sz {size:.1}, {mode}")
        }
        EffectSpec::Halation {
            threshold,
            radius,
            intensity,
        } => format!("thr {threshold:.2}, r {radius:.1}, {intensity:.2}"),
        EffectSpec::PolarCoordinates { mode, amount } => {
            let dir = if mode == POLAR_COORDS_RECT_TO_POLAR {
                "Rect→Polar"
            } else {
                "Polar→Rect"
            };
            format!("{dir}, {amount:.2}")
        }
        EffectSpec::DisplacementMap {
            scale_x,
            scale_y,
            frequency,
            ..
        } => format!("({scale_x:+.1}, {scale_y:+.1}), f {frequency:.1}"),
        EffectSpec::Cyberpsychosis {
            origin,
            spread_mode,
            radius,
            spread,
            block_size,
            hue_shift,
            ..
        } => {
            let orig = match origin {
                0 => "Center",
                1 => "Left",
                2 => "Right",
                3 => "Top",
                4 => "Bottom",
                5 => "Edges",
                _ => "Diagonal",
            };
            let sm = match spread_mode {
                0 => "Radial",
                1 => "Scatter",
                2 => "Stream",
                3 => "Spiral",
                _ => "Tear",
            };
            format!(
                "{orig}/{sm}, r {:.0}%, sp {:.0}%, {}px, hue {:+.0}°",
                radius * 100.0,
                spread * 100.0,
                block_size,
                hue_shift
            )
        }
    }
}

/// Concise summary for an AI step JSON value.
pub(crate) fn ai_step_summary(step_value: &Value) -> String {
    let Some(ai) = step_value.get("ai").and_then(Value::as_object) else {
        return String::new();
    };
    let model = ai
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    match model {
        Some(m) => m.to_owned(),
        None => "auto model".to_owned(),
    }
}

/// Models registered in `builtin_registry()` for an AI effect name, returning
/// `(pack_id, formatted_label)` where the label includes `display_name()` and
/// `storage_and_memory_label()`.
pub(crate) fn ai_models_with_labels(effect_name: &str) -> Vec<(String, String)> {
    let Some(kind) = AiEffectKind::from_name(effect_name) else {
        return Vec::new();
    };
    let task = kind.task();
    builtin_registry()
        .into_iter()
        .filter(|p| {
            !p.test_only
                && p.kind == PackKind::Model
                && p.task == Some(task)
                && p.id != "mobilesam-decoder"
        })
        .map(|p| {
            let label = format!("{} ({})", p.display_name(), p.storage_and_memory_label());
            (p.id.to_owned(), label)
        })
        .collect()
}

fn edit_rgb_bytes(ui: &mut egui::Ui, label: &str, r: &mut u8, g: &mut u8, b: &mut u8) -> bool {
    let mut rgb = [*r, *g, *b];
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            *r = rgb[0];
            *g = rgb[1];
            *b = rgb[2];
            changed = true;
        }
    });
    changed
}

fn edit_rgba8(ui: &mut egui::Ui, label: &str, color: &mut Rgba8, with_alpha: bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        if with_alpha {
            let mut rgba = [color.r, color.g, color.b, color.a];
            if ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed() {
                *color = Rgba8::new(rgba[0], rgba[1], rgba[2], rgba[3]);
                changed = true;
            }
        } else {
            let mut rgb = [color.r, color.g, color.b];
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                *color = Rgba8::opaque(rgb[0], rgb[1], rgb[2]);
                changed = true;
            }
        }
    });
    changed
}

fn edit_channel_mixer_row(ui: &mut egui::Ui, label: &str, row: &mut [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        for (val, prefix) in row.iter_mut().zip(["R ", "G ", "B "]) {
            changed |= ui
                .add(
                    egui::DragValue::new(val)
                        .speed(0.02_f32)
                        .range(CHANNEL_MIXER_MIN_WEIGHT..=CHANNEL_MIXER_MAX_WEIGHT)
                        .prefix(prefix),
                )
                .changed();
        }
    });
    changed
}

/// Renders typed egui parameter controls for every single [`EffectSpec`] variant.
///
/// Exhaustively matches all 112 variants (compiler-checked). Calls
/// `*spec = spec.sanitized()` whenever modified and returns `true`.
pub(crate) fn edit_effect_spec_ui(ui: &mut egui::Ui, spec: &mut EffectSpec) -> bool {
    let mut changed = false;

    match spec {
        EffectSpec::Invert
        | EffectSpec::Grayscale
        | EffectSpec::Sepia
        | EffectSpec::InvertAlpha
        | EffectSpec::AutoLevel => {
            ui.label(
                egui::RichText::new("No adjustable parameters.")
                    .weak()
                    .small(),
            );
        }
        EffectSpec::BrightnessContrast {
            brightness,
            contrast,
        } => {
            changed |= ui
                .add(egui::Slider::new(brightness, -1.0..=1.0).text("Brightness"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(contrast, -1.0..=1.0).text("Contrast"))
                .changed();
        }
        EffectSpec::GaussianBlur { radius } => {
            changed |= ui
                .add(egui::Slider::new(radius, 0.0..=64.0).text("Radius"))
                .changed();
        }
        EffectSpec::Levels {
            black,
            white,
            gamma,
        } => {
            changed |= ui
                .add(egui::Slider::new(black, 0.0..=1.0).text("Black point"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(white, 0.0..=1.0).text("White point"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(gamma, 0.1..=10.0)
                        .logarithmic(true)
                        .text("Gamma"),
                )
                .changed();
        }
        EffectSpec::Posterize { levels } => {
            changed |= ui
                .add(egui::Slider::new(levels, 2..=32).text("Levels"))
                .changed();
        }
        EffectSpec::Pixelate { size } => {
            changed |= ui
                .add(egui::Slider::new(size, 2..=64).text("Block size"))
                .changed();
        }
        EffectSpec::EdgeDetect { strength } => {
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=4.0).text("Strength"))
                .changed();
        }
        EffectSpec::Threshold { level } => {
            changed |= ui
                .add(egui::Slider::new(level, 0.0..=1.0).text("Level"))
                .changed();
        }
        EffectSpec::Noise { amount, monochrome } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
            changed |= ui.checkbox(monochrome, "Monochrome").changed();
        }
        EffectSpec::Sharpen { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=2.0).text("Amount"))
                .changed();
        }
        EffectSpec::Emboss { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=2.0).text("Amount"))
                .changed();
        }
        EffectSpec::Curves { points } => {
            let labels = [
                "0% (Shadows)",
                "25%",
                "50% (Midtones)",
                "75%",
                "100% (Highlights)",
            ];
            for (pt, label) in points.iter_mut().zip(labels) {
                changed |= ui.add(egui::Slider::new(pt, 0..=255).text(label)).changed();
            }
        }
        EffectSpec::Glow { radius, intensity } => {
            changed |= ui
                .add(egui::Slider::new(radius, 0.0..=64.0).text("Radius"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(intensity, 0.0..=4.0).text("Intensity"))
                .changed();
        }
        EffectSpec::OilPaint { brush_size } => {
            changed |= ui
                .add(egui::Slider::new(brush_size, 1..=8).text("Brush size"))
                .changed();
        }
        EffectSpec::MotionBlur { distance, angle } => {
            changed |= ui
                .add(egui::Slider::new(distance, 0.0..=64.0).text("Distance"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(angle, 0.0..=360.0)
                        .suffix("°")
                        .text("Angle"),
                )
                .changed();
        }
        EffectSpec::PencilSketch { strength } => {
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=4.0).text("Strength"))
                .changed();
        }
        EffectSpec::HueSaturation {
            hue,
            saturation,
            lightness,
        } => {
            changed |= ui
                .add(
                    egui::Slider::new(hue, -180.0..=180.0)
                        .suffix("°")
                        .text("Hue"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(saturation, -1.0..=1.0).text("Saturation"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(lightness, -1.0..=1.0).text("Lightness"))
                .changed();
        }
        EffectSpec::Exposure { amount } => {
            changed |= ui
                .add(
                    egui::Slider::new(amount, -5.0..=5.0)
                        .suffix(" EV")
                        .text("Exposure"),
                )
                .changed();
        }
        EffectSpec::TemperatureTint { temperature, tint } => {
            changed |= ui
                .add(egui::Slider::new(temperature, -1.0..=1.0).text("Temperature"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(tint, -1.0..=1.0).text("Tint"))
                .changed();
        }
        EffectSpec::Desaturate { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Vignette { amount, radius } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(radius, 0.0..=1.0).text("Radius"))
                .changed();
        }
        EffectSpec::InkSketch { strength } => {
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=4.0).text("Strength"))
                .changed();
        }
        EffectSpec::Clouds { scale, seed } => {
            changed |= ui
                .add(egui::Slider::new(scale, 4.0..=256.0).text("Scale"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
        }
        EffectSpec::DropShadow {
            offset_x,
            offset_y,
            radius,
            opacity,
            color,
        } => {
            changed |= ui
                .add(egui::Slider::new(offset_x, -512..=512).text("Offset X"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(offset_y, -512..=512).text("Offset Y"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(radius, 0.0..=64.0).text("Blur radius"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(opacity, 0.0..=1.0).text("Opacity"))
                .changed();
            changed |= edit_rgba8(ui, "Shadow color:", color, true);
        }
        EffectSpec::Outline { width, color } => {
            changed |= ui
                .add(egui::Slider::new(width, 1..=64).text("Width"))
                .changed();
            changed |= edit_rgba8(ui, "Outline color:", color, true);
        }
        EffectSpec::SharpenLaplacian { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=10.0).text("Amount"))
                .changed();
        }
        EffectSpec::DirectionalEmboss { angle, strength } => {
            changed |= ui
                .add(
                    egui::Slider::new(angle, 0.0..=360.0)
                        .suffix("°")
                        .text("Angle"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=10.0).text("Strength"))
                .changed();
        }
        EffectSpec::RadialBlur { angle_degrees } => {
            changed |= ui
                .add(
                    egui::Slider::new(angle_degrees, 0.0..=360.0)
                        .suffix("°")
                        .text("Angle"),
                )
                .changed();
        }
        EffectSpec::ZoomBlur { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Bulge { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, -1.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Twist { angle_degrees } => {
            changed |= ui
                .add(
                    egui::Slider::new(angle_degrees, -360.0..=360.0)
                        .suffix("°")
                        .text("Angle"),
                )
                .changed();
        }
        EffectSpec::BlackAndWhite { red, green, blue } => {
            changed |= ui
                .add(egui::Slider::new(red, 0.0..=2.0).text("Red weight"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(green, 0.0..=2.0).text("Green weight"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(blue, 0.0..=2.0).text("Blue weight"))
                .changed();
        }
        EffectSpec::MedianBlur { radius } => {
            changed |= ui
                .add(egui::Slider::new(radius, 1..=5).text("Radius"))
                .changed();
        }
        EffectSpec::SurfaceBlur { radius, threshold } => {
            changed |= ui
                .add(egui::Slider::new(radius, 1..=5).text("Radius"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(threshold, 0..=255).text("Threshold"))
                .changed();
        }
        EffectSpec::RedEyeRemoval { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::FragmentBlur {
            fragments,
            distance,
            rotation_degrees,
        } => {
            changed |= ui
                .add(egui::Slider::new(fragments, 2..=50).text("Fragments"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(distance, 0.0..=100.0).text("Distance"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(rotation_degrees, 0.0..=360.0)
                        .suffix("°")
                        .text("Rotation"),
                )
                .changed();
        }
        EffectSpec::Tile {
            tile_size,
            intensity,
            rotation_degrees,
        } => {
            changed |= ui
                .add(egui::Slider::new(tile_size, 2..=200).text("Tile size"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(intensity, -20.0..=20.0).text("Intensity"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(rotation_degrees, -45.0..=45.0)
                        .suffix("°")
                        .text("Rotation"),
                )
                .changed();
        }
        EffectSpec::ColorBalance {
            cyan_red,
            magenta_green,
            yellow_blue,
        } => {
            changed |= ui
                .add(egui::Slider::new(cyan_red, -1.0..=1.0).text("Cyan / Red"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(magenta_green, -1.0..=1.0).text("Magenta / Green"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(yellow_blue, -1.0..=1.0).text("Yellow / Blue"))
                .changed();
        }
        EffectSpec::HighlightsShadows {
            highlights,
            shadows,
        } => {
            changed |= ui
                .add(egui::Slider::new(highlights, -1.0..=1.0).text("Highlights"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(shadows, -1.0..=1.0).text("Shadows"))
                .changed();
        }
        EffectSpec::JuliaFractal {
            zoom,
            angle_degrees,
            iterations,
        } => {
            changed |= ui
                .add(egui::Slider::new(zoom, 0.1..=8.0).text("Zoom"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(angle_degrees, 0.0..=360.0)
                        .suffix("°")
                        .text("Angle"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(iterations, 16..=256).text("Iterations"))
                .changed();
        }
        EffectSpec::Mandelbrot {
            zoom,
            center_x,
            center_y,
        } => {
            changed |= ui
                .add(egui::Slider::new(zoom, 0.1..=8.0).text("Zoom"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(center_x, -2.5..=2.5).text("Center X"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(center_y, -2.5..=2.5).text("Center Y"))
                .changed();
        }
        EffectSpec::Lens { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, -1.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Dents { scale, depth } => {
            changed |= ui
                .add(egui::Slider::new(scale, 4.0..=256.0).text("Scale"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(depth, 0.0..=32.0).text("Depth"))
                .changed();
        }
        EffectSpec::Bevel {
            angle_degrees,
            strength,
        } => {
            changed |= ui
                .add(
                    egui::Slider::new(angle_degrees, 0.0..=360.0)
                        .suffix("°")
                        .text("Angle"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=2.0).text("Strength"))
                .changed();
        }
        EffectSpec::PolarInversion { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, -4.0..=4.0).text("Amount"))
                .changed();
        }
        EffectSpec::Soften { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::ReduceNoise { radius, strength } => {
            changed |= ui
                .add(egui::Slider::new(radius, 1..=5).text("Radius"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
        }
        EffectSpec::Solarize { threshold } => {
            changed |= ui
                .add(egui::Slider::new(threshold, 0.0..=1.0).text("Threshold"))
                .changed();
        }
        EffectSpec::Vibrance { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, -1.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Colorize {
            hue,
            saturation,
            amount,
        } => {
            changed |= ui
                .add(egui::Slider::new(hue, 0.0..=360.0).suffix("°").text("Hue"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(saturation, 0.0..=1.0).text("Saturation"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Scanlines { spacing, strength } => {
            changed |= ui
                .add(egui::Slider::new(spacing, 1..=16).text("Spacing"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
        }
        EffectSpec::ChromaticAberration { offset } => {
            changed |= ui
                .add(egui::Slider::new(offset, -32.0..=32.0).text("Offset"))
                .changed();
        }
        EffectSpec::FrostedGlass { radius, seed } => {
            changed |= ui
                .add(egui::Slider::new(radius, 0..=16).text("Radius"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
        }
        EffectSpec::Wave {
            wavelength,
            amplitude,
        } => {
            changed |= ui
                .add(egui::Slider::new(wavelength, 4..=64).text("Wavelength"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amplitude, 0..=32).text("Amplitude"))
                .changed();
        }
        EffectSpec::Kaleidoscope { tile, amount } => {
            changed |= ui
                .add(egui::Slider::new(tile, 4..=128).text("Tile size"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Halftone { cell, strength } => {
            changed |= ui
                .add(egui::Slider::new(cell, 4..=16).text("Cell size"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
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
            ui.horizontal(|ui| {
                changed |= edit_rgb_bytes(ui, "Shadows:", shadow_r, shadow_g, shadow_b);
                ui.add_space(12.0);
                changed |= edit_rgb_bytes(ui, "Highlights:", highlight_r, highlight_g, highlight_b);
            });
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Slice { band, amount, seed } => {
            changed |= ui
                .add(egui::Slider::new(band, 2..=64).text("Band height"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0..=48).text("Shift amount"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
        }
        EffectSpec::Thermal { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Mirror { axis, amount } => {
            ui.horizontal(|ui| {
                ui.label("Axis:");
                changed |= ui.selectable_value(axis, 0, "Horizontal").changed();
                changed |= ui.selectable_value(axis, 1, "Vertical").changed();
            });
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Offset { dx, dy } => {
            changed |= ui
                .add(egui::Slider::new(dx, -64..=64).text("Offset X"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(dy, -64..=64).text("Offset Y"))
                .changed();
        }
        EffectSpec::Shear { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, -32..=32).text("Amount"))
                .changed();
        }
        EffectSpec::Ripple {
            wavelength,
            amplitude,
        } => {
            changed |= ui
                .add(egui::Slider::new(wavelength, 4..=64).text("Wavelength"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amplitude, 0..=16).text("Amplitude"))
                .changed();
        }
        EffectSpec::Bayer { levels, amount } => {
            changed |= ui
                .add(egui::Slider::new(levels, 2..=8).text("Levels"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::BlockShift { cell, amount, seed } => {
            changed |= ui
                .add(egui::Slider::new(cell, 4..=32).text("Cell size"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0..=16).text("Amount"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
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
            ui.horizontal(|ui| {
                changed |= edit_rgb_bytes(ui, "Shadows:", shadow_r, shadow_g, shadow_b);
                ui.add_space(12.0);
                changed |= edit_rgb_bytes(ui, "Highlights:", highlight_r, highlight_g, highlight_b);
            });
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::BleachBypass { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::Cyanotype { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::NightVision { amount } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::XdogInk {
            sigma,
            tau,
            epsilon,
            phi,
            paper,
        } => {
            changed |= ui
                .add(egui::Slider::new(sigma, 0.4..=6.0).text("Sigma"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(tau, 0.8..=1.0).text("Tau"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(epsilon, -0.05..=0.1).text("Epsilon"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(phi, 0.5..=20.0).text("Phi"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Paper:");
                changed |= ui.selectable_value(paper, 0, "White").changed();
                changed |= ui
                    .selectable_value(paper, 1, "Keep source colour")
                    .changed();
            });
        }
        EffectSpec::SobelLines {
            strength,
            threshold,
            paper,
        } => {
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=4.0).text("Strength"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(threshold, 0.0..=1.0).text("Threshold"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Paper:");
                changed |= ui.selectable_value(paper, 0, "White").changed();
                changed |= ui
                    .selectable_value(paper, 1, "Keep source colour")
                    .changed();
            });
        }
        EffectSpec::Hatching {
            angle,
            spacing,
            thickness,
            density,
            cross,
        } => {
            changed |= ui
                .add(
                    egui::Slider::new(angle, -180.0..=180.0)
                        .suffix("°")
                        .text("Angle"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(spacing, 2.0..=16.0).text("Spacing"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(thickness, 1.0..=3.0).text("Thickness"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(density, 0.0..=1.0).text("Density"))
                .changed();
            let mut cross_bool = *cross != 0;
            if ui.checkbox(&mut cross_bool, "Cross-hatching").changed() {
                *cross = u8::from(cross_bool);
                changed = true;
            }
        }
        EffectSpec::Contour { levels, thickness } => {
            changed |= ui
                .add(egui::Slider::new(levels, 2..=12).text("Levels"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(thickness, 1..=3).text("Thickness"))
                .changed();
        }
        EffectSpec::GradientMap {
            positions,
            colors,
            amount,
        } => {
            for i in 0..4 {
                ui.horizontal(|ui| {
                    changed |= edit_rgba8(ui, &format!("Stop {}:", i + 1), &mut colors[i], false);
                    if i == 1 || i == 2 {
                        changed |= ui
                            .add(egui::Slider::new(&mut positions[i], 0..=255).text("Pos"))
                            .changed();
                    }
                });
            }
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::OklchTint {
            hue,
            chroma,
            neutral_threshold,
            strength,
            neutrals_only,
        } => {
            changed |= ui
                .add(egui::Slider::new(hue, 0.0..=359.5).suffix("°").text("Hue"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(chroma, 0.0..=0.4).text("Chroma"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(neutral_threshold, 0.0..=0.2).text("Neutral threshold"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
            changed |= ui.checkbox(neutrals_only, "Neutrals only").changed();
        }
        EffectSpec::PaletteMap {
            colors,
            softness,
            strength,
            preserve_luminance,
        } => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Palette:");
                for (i, color) in colors.iter_mut().enumerate() {
                    let mut rgb = [color.r, color.g, color.b];
                    if ui
                        .color_edit_button_srgb(&mut rgb)
                        .on_hover_text(format!("Color {}", i + 1))
                        .changed()
                    {
                        *color = Rgba8::opaque(rgb[0], rgb[1], rgb[2]);
                        changed = true;
                    }
                }
            });
            changed |= ui
                .add(egui::Slider::new(softness, 0.0..=1.0).text("Softness"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
            changed |= ui
                .checkbox(preserve_luminance, "Preserve luminance")
                .changed();
        }
        EffectSpec::ColorTransfer {
            moments,
            preserve_luminance,
            strength,
        } => {
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
            changed |= ui
                .checkbox(preserve_luminance, "Preserve luminance")
                .changed();
            ui.horizontal_wrapped(|ui| {
                ui.label("OkLab target mean (L/a/b):");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut moments[0])
                            .speed(0.01)
                            .range(0.0..=1.0),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut moments[1])
                            .speed(0.01)
                            .range(-0.5..=0.5),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut moments[2])
                            .speed(0.01)
                            .range(-0.5..=0.5),
                    )
                    .changed();
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Std ratio (L/a/b):");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut moments[3])
                            .speed(0.02)
                            .range(0.0..=3.0),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut moments[4])
                            .speed(0.02)
                            .range(0.0..=3.0),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut moments[5])
                            .speed(0.02)
                            .range(0.0..=3.0),
                    )
                    .changed();
            });
        }
        EffectSpec::HistogramMatch {
            target_quantiles: _,
            preserve_luminance,
            strength,
        } => {
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
            changed |= ui
                .checkbox(preserve_luminance, "Preserve luminance")
                .changed();
            ui.label(
                egui::RichText::new("Target quantiles can be edited via Advanced JSON.")
                    .weak()
                    .small(),
            );
        }
        EffectSpec::CubeLut {
            size,
            table: _,
            domain_min: _,
            domain_max: _,
            strength,
        } => {
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
            ui.label(
                egui::RichText::new(format!(
                    "3D LUT grid size: {size}³ (edit LUT table in Advanced JSON)."
                ))
                .weak()
                .small(),
            );
        }
        EffectSpec::SelectiveChroma {
            source_hue,
            hue_width,
            target_hue,
            chroma_scale,
            neutral_threshold,
            strength,
        } => {
            changed |= ui
                .add(
                    egui::Slider::new(source_hue, 0.0..=359.5)
                        .suffix("°")
                        .text("Source hue"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(hue_width, 1.0..=180.0)
                        .suffix("°")
                        .text("Hue width"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(target_hue, 0.0..=359.5)
                        .suffix("°")
                        .text("Target hue"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(chroma_scale, 0.0..=2.0).text("Chroma scale"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(neutral_threshold, 0.0..=0.2).text("Neutral threshold"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
        }
        EffectSpec::Neonfy {
            strength,
            whiteness,
            neonization,
            cool_tint,
            glow,
        } => {
            changed |= ui
                .add(egui::Slider::new(strength, 0.0..=1.0).text("Strength"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(whiteness, 0.0..=1.0).text("Whiteness"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(neonization, 0.0..=3.0).text("Neonization"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(cool_tint, 0.0..=1.0).text("Cool tint"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(glow, 0.0..=3.0).text("Glow"))
                .changed();
        }
        EffectSpec::HighlightStreak {
            length,
            threshold,
            decay,
            axis,
        } => {
            changed |= ui
                .add(egui::Slider::new(length, 0..=HIGHLIGHT_STREAK_MAX_LENGTH).text("Length"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(threshold, 0..=255).text("Threshold"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(decay, 0..=255).text("Decay"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Axis:");
                changed |= ui.selectable_value(axis, 0, "+Y").changed();
                changed |= ui.selectable_value(axis, 1, "-Y").changed();
                changed |= ui.selectable_value(axis, 2, "Vertical").changed();
                changed |= ui.selectable_value(axis, 3, "Horizontal").changed();
            });
        }
        EffectSpec::PixelSort {
            lo,
            hi,
            direction,
            mode,
            amount,
        } => {
            changed |= ui.add(egui::Slider::new(lo, 0..=255).text("Low")).changed();
            changed |= ui
                .add(egui::Slider::new(hi, 0..=255).text("High"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Direction:");
                changed |= ui.selectable_value(direction, 0, "Rows").changed();
                changed |= ui.selectable_value(direction, 1, "Columns").changed();
            });
            ui.horizontal(|ui| {
                ui.label("Mode:");
                changed |= ui.selectable_value(mode, 0, "Range").changed();
                changed |= ui.selectable_value(mode, 1, "Bright").changed();
            });
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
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
            changed |= ui
                .add(egui::Slider::new(band, TRACKING_MIN_BAND..=TRACKING_MAX_BAND).text("Band"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(chance, 0..=255).text("Chance"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0..=TRACKING_MAX_AMOUNT).text("Amount"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(bar, 0..=TRACKING_MAX_BAR).text("Bar"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(skew, 0..=TRACKING_MAX_SKEW).text("Skew"))
                .changed();
            let mut wrap_bool = *wrap != 0;
            if ui.checkbox(&mut wrap_bool, "Wrap edges").changed() {
                *wrap = u8::from(wrap_bool);
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
        }
        EffectSpec::RgbSplit {
            rx,
            ry,
            gx,
            gy,
            bx,
            by,
        } => {
            changed |= ui
                .add(egui::Slider::new(rx, -RGB_SPLIT_MAX..=RGB_SPLIT_MAX).text("Red X"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(ry, -RGB_SPLIT_MAX..=RGB_SPLIT_MAX).text("Red Y"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(gx, -RGB_SPLIT_MAX..=RGB_SPLIT_MAX).text("Green X"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(gy, -RGB_SPLIT_MAX..=RGB_SPLIT_MAX).text("Green Y"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(bx, -RGB_SPLIT_MAX..=RGB_SPLIT_MAX).text("Blue X"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(by, -RGB_SPLIT_MAX..=RGB_SPLIT_MAX).text("Blue Y"))
                .changed();
        }
        EffectSpec::ChromaBleed { radius, subsample } => {
            changed |= ui
                .add(egui::Slider::new(radius, 0..=CHROMA_BLEED_MAX_RADIUS).text("Radius"))
                .changed();
            let mut sub_bool = *subsample != 0;
            if ui.checkbox(&mut sub_bool, "Chroma subsample").changed() {
                *subsample = u8::from(sub_bool);
                changed = true;
            }
        }
        EffectSpec::EchoTrail {
            dx,
            dy,
            count,
            decay,
        } => {
            changed |= ui
                .add(egui::Slider::new(dx, -ECHO_MAX_OFFSET..=ECHO_MAX_OFFSET).text("Offset X"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(dy, -ECHO_MAX_OFFSET..=ECHO_MAX_OFFSET).text("Offset Y"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(count, 0..=ECHO_MAX_COUNT).text("Count"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(decay, 0..=255).text("Decay"))
                .changed();
        }
        EffectSpec::EdgeDisplace {
            amount,
            threshold,
            max_shift,
            axis,
        } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0..=EDGE_DISPLACE_MAX_AMOUNT).text("Amount"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(threshold, 0..=255).text("Threshold"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(max_shift, 0..=EDGE_DISPLACE_MAX_SHIFT).text("Max shift"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Axis:");
                changed |= ui.selectable_value(axis, 0, "Gradient").changed();
                changed |= ui.selectable_value(axis, 1, "Horizontal").changed();
                changed |= ui.selectable_value(axis, 2, "Vertical").changed();
            });
        }
        EffectSpec::MacroblockCopy {
            cell,
            chance,
            amount,
            seed,
        } => {
            changed |= ui
                .add(
                    egui::Slider::new(cell, MACROBLOCK_MIN_CELL..=MACROBLOCK_MAX_CELL).text("Cell"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(chance, 0..=255).text("Chance"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0..=MACROBLOCK_MAX_AMOUNT).text("Blocks"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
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
            changed |= ui
                .add(egui::Slider::new(shift_r, 0..=BITCRUSH_MAX_SHIFT).text("Red shift"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(shift_g, 0..=BITCRUSH_MAX_SHIFT).text("Green shift"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(shift_b, 0..=BITCRUSH_MAX_SHIFT).text("Blue shift"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(mask, 0..=255).text("XOR mask"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(xor_x, 0..=255).text("XOR X"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(xor_y, 0..=255).text("XOR Y"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
        }
        EffectSpec::SignalDropout {
            chance,
            max_bars,
            max_width,
            mode,
            seed,
            axis,
        } => {
            changed |= ui
                .add(egui::Slider::new(chance, 0..=255).text("Chance"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(max_bars, 1..=DROPOUT_MAX_BARS).text("Bars"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(max_width, 1..=DROPOUT_MAX_WIDTH).text("Max width"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Mode:");
                changed |= ui.selectable_value(mode, 0, "Black").changed();
                changed |= ui.selectable_value(mode, 1, "White").changed();
                changed |= ui.selectable_value(mode, 2, "Invert").changed();
                changed |= ui.selectable_value(mode, 3, "Hold").changed();
            });
            ui.horizontal(|ui| {
                ui.label("Axis:");
                changed |= ui.selectable_value(axis, 0, "Horizontal").changed();
                changed |= ui.selectable_value(axis, 1, "Vertical").changed();
            });
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
        }
        EffectSpec::Atkinson {
            threshold,
            amount,
            color,
        }
        | EffectSpec::FloydSteinberg {
            threshold,
            amount,
            color,
        } => {
            changed |= ui
                .add(egui::Slider::new(threshold, 0.0..=1.0).text("Threshold"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
            changed |= ui.checkbox(color, "Color dither").changed();
        }
        EffectSpec::PaletteDither {
            kernel,
            amount,
            palette,
        } => {
            ui.horizontal(|ui| {
                ui.label("Palette:");
                changed |= ui.selectable_value(palette, 0, "Default 6").changed();
                changed |= ui.selectable_value(palette, 1, "Extended 16").changed();
            });
            ui.horizontal(|ui| {
                ui.label("Kernel:");
                changed |= ui.selectable_value(kernel, 0, "Floyd–Steinberg").changed();
                changed |= ui.selectable_value(kernel, 1, "Atkinson").changed();
            });
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Strength"))
                .changed();
        }
        EffectSpec::BlueNoise {
            levels,
            amount,
            color,
        } => {
            changed |= ui
                .add(egui::Slider::new(levels, 2..=4).text("Levels"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0.0..=1.0).text("Amount"))
                .changed();
            changed |= ui.checkbox(color, "Color dither").changed();
        }
        EffectSpec::UnsharpMask {
            radius,
            amount,
            threshold,
        } => {
            changed |= ui
                .add(egui::Slider::new(radius, 0.0_f32..=UNSHARP_MASK_MAX_RADIUS).text("Radius"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(amount, 0.0_f32..=UNSHARP_MASK_MAX_AMOUNT).text("Amount"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(threshold, 0..=255).text("Threshold"))
                .changed();
        }
        EffectSpec::HighPass { radius, strength } => {
            changed |= ui
                .add(egui::Slider::new(radius, 0.0_f32..=HIGH_PASS_MAX_RADIUS).text("Radius"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(strength, 0.0_f32..=HIGH_PASS_MAX_STRENGTH).text("Strength"))
                .changed();
        }
        EffectSpec::Clarity { amount, radius } => {
            changed |= ui
                .add(egui::Slider::new(amount, -1.0_f32..=1.0_f32).text("Amount"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(radius, CLARITY_MIN_RADIUS..=CLARITY_MAX_RADIUS)
                        .text("Radius"),
                )
                .changed();
        }
        EffectSpec::Dehaze { amount, radius } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0_f32..=1.0_f32).text("Amount"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(radius, DEHAZE_MIN_RADIUS..=DEHAZE_MAX_RADIUS).text("Radius"),
                )
                .changed();
        }
        EffectSpec::InnerShadow {
            offset_x,
            offset_y,
            radius,
            opacity,
            color,
        } => {
            changed |= ui
                .add(
                    egui::Slider::new(offset_x, -INNER_SHADOW_MAX_OFFSET..=INNER_SHADOW_MAX_OFFSET)
                        .text("Offset X"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(offset_y, -INNER_SHADOW_MAX_OFFSET..=INNER_SHADOW_MAX_OFFSET)
                        .text("Offset Y"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(radius, 0.0_f32..=INNER_SHADOW_MAX_RADIUS)
                        .text("Blur radius"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(opacity, 0.0_f32..=1.0_f32).text("Opacity"))
                .changed();
            changed |= edit_rgba8(ui, "Shadow color:", color, true);
        }
        EffectSpec::InnerGlow {
            radius,
            opacity,
            color,
        } => {
            changed |= ui
                .add(egui::Slider::new(radius, 0.0_f32..=INNER_GLOW_MAX_RADIUS).text("Blur radius"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(opacity, 0.0_f32..=1.0_f32).text("Opacity"))
                .changed();
            changed |= edit_rgba8(ui, "Glow color:", color, true);
        }
        EffectSpec::TiltShift {
            focus_y,
            band_width,
            angle_degrees,
            radius,
        } => {
            changed |= ui
                .add(egui::Slider::new(focus_y, 0.0_f32..=1.0_f32).text("Focus Y"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(band_width, 0.0_f32..=1.0_f32).text("Band width"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(angle_degrees, -90.0_f32..=90.0_f32)
                        .suffix("°")
                        .text("Angle"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(radius, 0.0_f32..=TILT_SHIFT_MAX_RADIUS).text("Blur radius"))
                .changed();
        }
        EffectSpec::LensBlur {
            radius,
            blades,
            highlight_boost,
        } => {
            changed |= ui
                .add(egui::Slider::new(radius, 0.0_f32..=LENS_BLUR_MAX_RADIUS).text("Radius"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(blades, LENS_BLUR_MIN_BLADES..=LENS_BLUR_MAX_BLADES)
                        .text("Blades"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(highlight_boost, 0.0_f32..=LENS_BLUR_MAX_HIGHLIGHT_BOOST)
                        .text("Highlight boost"),
                )
                .changed();
        }
        EffectSpec::ChannelMixer {
            red,
            green,
            blue,
            monochrome,
        } => {
            changed |= ui.checkbox(monochrome, "Monochrome").changed();
            let red_label = if *monochrome {
                "Gray out (R/G/B):"
            } else {
                "Red out (R/G/B):"
            };
            changed |= edit_channel_mixer_row(ui, red_label, red);
            if !*monochrome {
                changed |= edit_channel_mixer_row(ui, "Green out (R/G/B):", green);
                changed |= edit_channel_mixer_row(ui, "Blue out (R/G/B):", blue);
            }
        }
        EffectSpec::FilmGrain {
            amount,
            size,
            seed,
            monochrome,
        } => {
            changed |= ui
                .add(egui::Slider::new(amount, 0.0_f32..=1.0_f32).text("Amount"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(size, FILM_GRAIN_MIN_SIZE..=FILM_GRAIN_MAX_SIZE)
                        .text("Grain size"),
                )
                .changed();
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
            changed |= ui.checkbox(monochrome, "Monochrome").changed();
        }
        EffectSpec::Halation {
            threshold,
            radius,
            intensity,
        } => {
            changed |= ui
                .add(egui::Slider::new(threshold, 0.0_f32..=1.0_f32).text("Threshold"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(radius, HALATION_MIN_RADIUS..=HALATION_MAX_RADIUS)
                        .text("Radius"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(intensity, 0.0_f32..=HALATION_MAX_INTENSITY)
                        .text("Intensity"),
                )
                .changed();
        }
        EffectSpec::PolarCoordinates { mode, amount } => {
            ui.horizontal(|ui| {
                ui.label("Mode:");
                changed |= ui
                    .selectable_value(mode, POLAR_COORDS_RECT_TO_POLAR, "Rect → Polar")
                    .changed();
                changed |= ui
                    .selectable_value(mode, POLAR_COORDS_POLAR_TO_RECT, "Polar → Rect")
                    .changed();
            });
            changed |= ui
                .add(egui::Slider::new(amount, 0.0_f32..=1.0_f32).text("Amount"))
                .changed();
        }
        EffectSpec::DisplacementMap {
            scale_x,
            scale_y,
            frequency,
            seed,
        } => {
            changed |= ui
                .add(
                    egui::Slider::new(scale_x, -DISPLACE_MAX_SCALE..=DISPLACE_MAX_SCALE)
                        .text("Scale X"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(scale_y, -DISPLACE_MAX_SCALE..=DISPLACE_MAX_SCALE)
                        .text("Scale Y"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(frequency, DISPLACE_MIN_FREQ..=DISPLACE_MAX_FREQ)
                        .text("Frequency"),
                )
                .changed();
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
        }
        EffectSpec::Cyberpsychosis {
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
        } => {
            let origin_labels = [
                "Center (Radius)",
                "Left Side",
                "Right Side",
                "Top Side",
                "Bottom Side",
                "Edges (Border)",
                "Diagonal",
            ];
            let spread_labels = [
                "Radial Burst",
                "Random Scatter",
                "Directional Stream",
                "Spiral Vortex",
                "Horizontal Tear",
            ];
            egui::ComboBox::from_id_salt("mcp_cyberpsychosis_origin")
                .selected_text(origin_labels[(*origin as usize).min(origin_labels.len() - 1)])
                .show_ui(ui, |ui| {
                    for (idx, lbl) in origin_labels.iter().enumerate() {
                        changed |= ui.selectable_value(origin, idx as u32, *lbl).changed();
                    }
                });
            egui::ComboBox::from_id_salt("mcp_cyberpsychosis_spread_mode")
                .selected_text(
                    spread_labels[(*spread_mode as usize).min(spread_labels.len() - 1)],
                )
                .show_ui(ui, |ui| {
                    for (idx, lbl) in spread_labels.iter().enumerate() {
                        changed |= ui.selectable_value(spread_mode, idx as u32, *lbl).changed();
                    }
                });
            if *origin == 0 || *spread_mode == 3 {
                changed |= ui
                    .add(egui::Slider::new(origin_x, 0.0_f32..=1.0_f32).text("Origin X"))
                    .changed();
                changed |= ui
                    .add(egui::Slider::new(origin_y, 0.0_f32..=1.0_f32).text("Origin Y"))
                    .changed();
            }
            changed |= ui
                .add(egui::Slider::new(radius, 0.0_f32..=1.0_f32).text("Radius"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(spread, 0.0_f32..=1.0_f32).text("Spread"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(
                        block_size,
                        vpaint_core::glitch_effects::CYBERPSYCHOSIS_MIN_BLOCK
                            ..=vpaint_core::glitch_effects::CYBERPSYCHOSIS_MAX_BLOCK,
                    )
                    .text("Block size")
                    .suffix(" px"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(density, 0.0_f32..=1.0_f32).text("Density"))
                .changed();
            changed |= ui
                .add(
                    egui::Slider::new(hue_shift, -180.0_f32..=180.0_f32)
                        .text("Hue shift")
                        .suffix("°"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(hue_jitter, 0.0_f32..=1.0_f32).text("Hue jitter"))
                .changed();
            ui.horizontal(|ui| {
                ui.label("Seed:");
                changed |= ui.add(egui::DragValue::new(seed)).changed();
            });
        }
    }

    if changed {
        *spec = spec.sanitized();
    }
    changed
}

/// Renders typed egui controls for an AI Workchain step (`{"ai": { ... }}`).
///
/// Updates `step_value` in place and returns `true` whenever a field changes.
pub(crate) fn edit_ai_step_ui(ui: &mut egui::Ui, step_value: &mut Value) -> bool {
    let Some(ai_obj) = step_value.get_mut("ai").and_then(Value::as_object_mut) else {
        return false;
    };
    let Some(effect_str) = ai_obj
        .get("effect")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return false;
    };

    let mut changed = false;

    // --- Model selector ---
    let models = ai_models_with_labels(&effect_str);
    let mut selected_model = ai_obj
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let selected_label = if selected_model.is_empty() {
        "(auto model)".to_owned()
    } else {
        models
            .iter()
            .find(|(id, _)| id == &selected_model)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| selected_model.clone())
    };

    ui.horizontal(|ui| {
        ui.label("Model:");
        let prev = selected_model.clone();
        egui::ComboBox::from_id_salt(ui.make_persistent_id(("ai_step_model", &effect_str)))
            .width(300.0)
            .selected_text(selected_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected_model, String::new(), "(auto model)");
                for (id, label) in &models {
                    ui.selectable_value(&mut selected_model, id.clone(), label);
                }
            });
        if selected_model != prev {
            if selected_model.is_empty() {
                ai_obj.remove("model");
            } else {
                ai_obj.insert("model".to_owned(), Value::String(selected_model));
            }
            changed = true;
        }
    });

    // --- Effect-specific parameters ---
    let mut params = ai_obj
        .get("params")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut params_changed = false;

    match AiEffectKind::from_name(&effect_str) {
        Some(AiEffectKind::Upscale) => {
            let mut scale: Option<u32> = params
                .get("scale")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let prev = scale;
            ui.horizontal(|ui| {
                ui.label("Scale:");
                ui.selectable_value(&mut scale, None, "Auto");
                ui.selectable_value(&mut scale, Some(2), "2×");
                ui.selectable_value(&mut scale, Some(4), "4×");
            });
            if scale != prev {
                match scale {
                    Some(s) => {
                        params.insert("scale".to_owned(), json!(s));
                    }
                    None => {
                        params.remove("scale");
                    }
                }
                params_changed = true;
            }
        }
        Some(AiEffectKind::Depth) => {
            let mut bokeh = params
                .get("bokeh")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| {
                    params.contains_key("focus") || params.contains_key("depth_blur")
                });
            let mut focus = params
                .get("focus")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            let mut blur_radius = params
                .get("depth_blur")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(8.0)
                .clamp(0.0, 64.0);

            if ui.checkbox(&mut bokeh, "Bokeh blur").changed() {
                if bokeh {
                    params.insert("bokeh".to_owned(), json!(true));
                    params.insert("focus".to_owned(), json!(focus));
                    params.insert("depth_blur".to_owned(), json!(blur_radius));
                } else {
                    params.remove("bokeh");
                    params.remove("focus");
                    params.remove("depth_blur");
                }
                params_changed = true;
            }
            if bokeh {
                if ui
                    .add(egui::Slider::new(&mut focus, 0.0..=1.0).text("Focus"))
                    .changed()
                {
                    params.insert("bokeh".to_owned(), json!(true));
                    params.insert("focus".to_owned(), json!(focus));
                    params_changed = true;
                }
                if ui
                    .add(egui::Slider::new(&mut blur_radius, 0.0..=64.0).text("Blur radius"))
                    .changed()
                {
                    params.insert("bokeh".to_owned(), json!(true));
                    params.insert("depth_blur".to_owned(), json!(blur_radius));
                    params_changed = true;
                }
            }
        }
        Some(AiEffectKind::FaceRestore) => {
            let mut blend = params
                .get("blend")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            if ui
                .add(egui::Slider::new(&mut blend, 0.0..=1.0).text("Blend"))
                .changed()
            {
                params.insert("blend".to_owned(), json!(blend));
                params_changed = true;
            }
        }
        Some(AiEffectKind::Interpolate) => {
            let mut timestep = params
                .get("timestep")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(0.5)
                .clamp(0.0, 1.0);
            if ui
                .add(egui::Slider::new(&mut timestep, 0.0..=1.0).text("Timestep"))
                .changed()
            {
                params.insert("timestep".to_owned(), json!(timestep));
                params_changed = true;
            }
            let mut input2 = params
                .get("input2")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            ui.horizontal(|ui| {
                ui.label("Second frame (input2):");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut input2)
                            .desired_width(240.0)
                            .hint_text("/path/to/frame2.png"),
                    )
                    .changed()
                {
                    if input2.trim().is_empty() {
                        params.remove("input2");
                    } else {
                        params.insert("input2".to_owned(), Value::String(input2));
                    }
                    params_changed = true;
                }
            });
        }
        Some(AiEffectKind::Inpaint) => {
            let mut mask = params
                .get("mask")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            ui.horizontal(|ui| {
                ui.label("Mask path (optional):");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut mask)
                            .desired_width(240.0)
                            .hint_text("Optional mask image path"),
                    )
                    .changed()
                {
                    if mask.trim().is_empty() {
                        params.remove("mask");
                    } else {
                        params.insert("mask".to_owned(), Value::String(mask));
                    }
                    params_changed = true;
                }
            });
        }
        Some(AiEffectKind::Colorize) => {
            params_changed |= edit_colorize_common_params(ui, &mut params);
        }
        Some(AiEffectKind::ReferenceColorize) => {
            let mut reference = params
                .get("reference")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            ui.horizontal(|ui| {
                ui.label("Reference image:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut reference)
                            .desired_width(240.0)
                            .hint_text("/path/to/reference.png"),
                    )
                    .changed()
                {
                    if reference.trim().is_empty() {
                        params.remove("reference");
                    } else {
                        params.insert("reference".to_owned(), Value::String(reference));
                    }
                    params_changed = true;
                }
            });
            params_changed |= edit_colorize_common_params(ui, &mut params);
        }
        Some(AiEffectKind::Segment) => {
            let mut points_text = params
                .get("points")
                .map(format_segment_points_for_edit)
                .unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label("Points:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut points_text)
                            .desired_width(240.0)
                            .hint_text("x,y,1;x,y,0 (1=fg, 0=bg)"),
                    )
                    .changed()
                {
                    if points_text.trim().is_empty() {
                        params.remove("points");
                    } else if let Some(canonical) = parse_segment_points_text(&points_text) {
                        params.insert("points".to_owned(), canonical);
                    } else {
                        params.insert("points".to_owned(), Value::String(points_text));
                    }
                    params_changed = true;
                }
            });
            ui.label(
                egui::RichText::new(
                    "Format: x,y,1 (foreground) or x,y,0 (background), separated by `;`",
                )
                .weak()
                .small(),
            );
        }
        Some(AiEffectKind::Matte | AiEffectKind::LineArt | AiEffectKind::Deblur) => {
            ui.label(
                egui::RichText::new("No additional parameters (select model above).")
                    .weak()
                    .small(),
            );
        }
        None => {}
    }

    if params_changed {
        if params.is_empty() {
            ai_obj.remove("params");
        } else {
            ai_obj.insert("params".to_owned(), Value::Object(params));
        }
        changed = true;
    }

    changed
}

fn edit_colorize_common_params(ui: &mut egui::Ui, params: &mut Map<String, Value>) -> bool {
    let mut changed = false;
    let mut color_strength = params
        .get("color_strength")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(1.0)
        .clamp(0.0, 2.0);
    if ui
        .add(egui::Slider::new(&mut color_strength, 0.0..=2.0).text("Color strength"))
        .changed()
    {
        params.insert("color_strength".to_owned(), json!(color_strength));
        changed = true;
    }
    let mut original_blend = params
        .get("original_blend")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    if ui
        .add(egui::Slider::new(&mut original_blend, 0.0..=1.0).text("Original blend"))
        .changed()
    {
        params.insert("original_blend".to_owned(), json!(original_blend));
        changed = true;
    }
    let mut neutralize_cast = params
        .get("neutralize_cast")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if ui
        .checkbox(&mut neutralize_cast, "Neutralize cast")
        .changed()
    {
        params.insert("neutralize_cast".to_owned(), json!(neutralize_cast));
        changed = true;
    }
    changed
}

/// Formats `params.points` (canonical JSON array of `{x, y, foreground}` or
/// `[x, y, fg]`, or an existing string) into `x,y,1;x,y,0` for the inline editor.
fn format_segment_points_for_edit(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut formatted = Vec::with_capacity(items.len());
            for item in items {
                let parsed = match item {
                    Value::Object(obj) => {
                        let x = obj.get("x").and_then(Value::as_i64);
                        let y = obj.get("y").and_then(Value::as_i64);
                        let fg = match obj.get("foreground") {
                            Some(Value::Bool(b)) => Some(*b),
                            Some(Value::Number(n)) => n.as_i64().map(|v| v != 0),
                            None => Some(true),
                            _ => None,
                        };
                        match (x, y, fg) {
                            (Some(x), Some(y), Some(fg)) => Some((x, y, fg)),
                            _ => None,
                        }
                    }
                    Value::Array(tuple) if tuple.len() == 3 => {
                        let x = tuple[0].as_i64();
                        let y = tuple[1].as_i64();
                        let fg = match &tuple[2] {
                            Value::Bool(b) => Some(*b),
                            Value::Number(n) => n.as_i64().map(|v| v != 0),
                            _ => None,
                        };
                        match (x, y, fg) {
                            (Some(x), Some(y), Some(fg)) => Some((x, y, fg)),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some((x, y, fg)) = parsed {
                    formatted.push(format!("{x},{y},{}", if fg { 1 } else { 0 }));
                } else {
                    return value.to_string();
                }
            }
            formatted.join(";")
        }
        other => other.to_string(),
    }
}

/// Parses `x,y,1;x,y,0` text into the canonical JSON array of
/// `{"x": x, "y": y, "foreground": bool}` objects. Returns `None` if the text
/// is incomplete or malformed (so in-progress edits are preserved).
fn parse_segment_points_text(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for entry in trimmed.split(';') {
        let parts: Vec<&str> = entry.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return None;
        }
        let x: i32 = parts[0].parse().ok()?;
        let y: i32 = parts[1].parse().ok()?;
        let fg = match parts[2] {
            "1" | "true" => true,
            "0" | "false" => false,
            _ => return None,
        };
        out.push(json!({ "x": x, "y": y, "foreground": fg }));
    }
    (!out.is_empty()).then_some(Value::Array(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::photo_effects::{
        CHANNEL_MIXER_IDENTITY_BLUE, CHANNEL_MIXER_IDENTITY_GREEN, CHANNEL_MIXER_IDENTITY_RED,
    };
    use vpaint_headless::ALL_AI_EFFECT_NAMES;

    #[test]
    fn mcp_all_effect_specs_have_category_and_display_name() {
        assert_eq!(EffectSpec::ALL.len(), 112);
        for spec in EffectSpec::ALL {
            let cat = effect_category(&spec);
            assert_ne!(
                cat,
                EffectCategory::Ai,
                "classical effect {:?} must not map to AI category",
                spec
            );
            let title = effect_display_name(&spec);
            assert!(
                !title.trim().is_empty(),
                "effect {:?} must have a non-empty display name",
                spec
            );
            let init = initial_workchain_spec(spec);
            assert_eq!(init, init.sanitized());
        }
        for &spec in &EffectSpec::ALL[99..] {
            let init = initial_workchain_spec(spec);
            assert!(
                !init.is_identity(),
                "new photo effect {:?} should have a visible initial workchain spec",
                spec
            );
            assert!(
                !effect_spec_summary(&init).trim().is_empty(),
                "new photo effect {:?} should produce a non-empty summary",
                spec
            );
        }
    }

    #[test]
    fn mcp_noop_defaults_get_visible_initial_values() {
        let samples = [
            EffectSpec::GaussianBlur { radius: 0.0 },
            EffectSpec::BrightnessContrast {
                brightness: 0.0,
                contrast: 0.0,
            },
            EffectSpec::Exposure { amount: 0.0 },
            EffectSpec::Soften { amount: 0.0 },
            EffectSpec::Lens { amount: 0.0 },
            EffectSpec::HueSaturation {
                hue: 0.0,
                saturation: 0.0,
                lightness: 0.0,
            },
            EffectSpec::Desaturate { amount: 0.0 },
            EffectSpec::TemperatureTint {
                temperature: 0.0,
                tint: 0.0,
            },
            EffectSpec::ColorBalance {
                cyan_red: 0.0,
                magenta_green: 0.0,
                yellow_blue: 0.0,
            },
            EffectSpec::HighlightsShadows {
                highlights: 0.0,
                shadows: 0.0,
            },
            EffectSpec::Levels {
                black: 0.0,
                white: 1.0,
                gamma: 1.0,
            },
            EffectSpec::PolarInversion { amount: 0.0 },
            EffectSpec::ChannelMixer {
                red: CHANNEL_MIXER_IDENTITY_RED,
                green: CHANNEL_MIXER_IDENTITY_GREEN,
                blue: CHANNEL_MIXER_IDENTITY_BLUE,
                monochrome: false,
            },
        ];
        for spec in samples {
            let init = initial_workchain_spec(spec);
            assert!(
                !init.is_identity(),
                "expected non-identity initial spec for {:?}",
                spec
            );
        }
    }

    #[test]
    fn mcp_all_ai_effects_have_display_names() {
        for &name in ALL_AI_EFFECT_NAMES {
            let title = ai_effect_display_name(name);
            assert!(!title.trim().is_empty());
            assert_ne!(
                title, "AI Effect",
                "missing display name for AI effect {name}"
            );
        }
    }

    #[test]
    fn mcp_segment_points_roundtrip_and_decoder_filtered() {
        let models = ai_models_with_labels("segment");
        assert!(
            !models.iter().any(|(id, _)| id == "mobilesam-decoder"),
            "mobilesam-decoder must not be selectable as a primary segment model"
        );
        let canonical = json!([
            { "x": 10, "y": 20, "foreground": true },
            { "x": 30, "y": 40, "foreground": false }
        ]);
        let formatted = format_segment_points_for_edit(&canonical);
        assert_eq!(formatted, "10,20,1;30,40,0");
        assert_eq!(parse_segment_points_text(&formatted), Some(canonical));
        assert_eq!(parse_segment_points_text("10,20,"), None);
    }
}
