//! On-demand visual effect gallery (live contact sheets by category) and
//! zero-asset synthetic reference image for `vpaint-mcp`.

use vpaint_core::geom::Point;
use vpaint_core::{EffectSpec, Rgba8, Surface};
use vpaint_headless::effect_name;

/// Available curated effect gallery categories.
pub const GALLERY_CATEGORIES: &[&str] = &[
    "stylize", "dither", "color", "distort", "retro", "glitch", "blur", "tone", "photo", "lineart",
    "render", "all",
];

/// Returns a visible, non-identity demo [`EffectSpec`] for gallery previews.
///
/// Effects whose `EffectSpec::ALL` defaults are identity/zero-strength (such as
/// `brightness_contrast`, `levels`, `curves`, `gaussian_blur`, etc.) receive
/// curated demo parameters so every gallery tile clearly demonstrates its look.
fn demo_spec_for(name: &str, default: EffectSpec) -> EffectSpec {
    match name {
        "gaussian_blur" => EffectSpec::GaussianBlur { radius: 4.0 },
        "brightness_contrast" => EffectSpec::BrightnessContrast {
            brightness: 0.12,
            contrast: 0.35,
        },
        "levels" => EffectSpec::Levels {
            black: 0.10,
            white: 0.88,
            gamma: 1.25,
        },
        "curves" => EffectSpec::Curves {
            points: [0, 32, 128, 224, 255],
        },
        "hue_saturation" => EffectSpec::HueSaturation {
            hue: 45.0,
            saturation: 0.35,
            lightness: 0.0,
        },
        "exposure" => EffectSpec::Exposure { amount: 0.8 },
        "temperature_tint" => EffectSpec::TemperatureTint {
            temperature: 0.55,
            tint: 0.15,
        },
        "desaturate" => EffectSpec::Desaturate { amount: 0.85 },
        "color_balance" => EffectSpec::ColorBalance {
            cyan_red: 0.35,
            magenta_green: -0.1,
            yellow_blue: -0.3,
        },
        "highlights_shadows" => EffectSpec::HighlightsShadows {
            highlights: -0.45,
            shadows: 0.45,
        },
        "lens" => EffectSpec::Lens { amount: 0.55 },
        "polar_inversion" => EffectSpec::PolarInversion { amount: 0.75 },
        "soften" => EffectSpec::Soften { amount: 0.75 },
        "vibrance" => EffectSpec::Vibrance { amount: 0.75 },
        "palette_map" => match default {
            EffectSpec::PaletteMap {
                colors,
                softness,
                preserve_luminance,
                ..
            } => EffectSpec::PaletteMap {
                colors,
                softness,
                strength: 0.85,
                preserve_luminance,
            },
            other => other,
        },
        "color_transfer" => EffectSpec::ColorTransfer {
            moments: [0.55, 0.12, -0.08, 1.1, 1.15, 1.1],
            preserve_luminance: true,
            strength: 0.85,
        },
        "histogram_match" => match default {
            EffectSpec::HistogramMatch {
                mut target_quantiles,
                ..
            } => {
                // Boost contrast in L and warm up a/b quantiles for a visible grade.
                let denom = target_quantiles[0].len().saturating_sub(1).max(1) as f32;
                for (i, slot) in target_quantiles[0].iter_mut().enumerate() {
                    let t = i as f32 / denom;
                    let s = t * t * (3.0 - 2.0 * t);
                    *slot = (s * 255.0).round().clamp(0.0, 255.0) as u8;
                }
                for slot in &mut target_quantiles[1] {
                    *slot = slot.saturating_add(18);
                }
                for slot in &mut target_quantiles[2] {
                    *slot = slot.saturating_add(22);
                }
                EffectSpec::HistogramMatch {
                    target_quantiles,
                    preserve_luminance: false,
                    strength: 0.85,
                }
            }
            other => other,
        },
        "cube_lut" => match default {
            EffectSpec::CubeLut {
                mut table,
                domain_min,
                domain_max,
                ..
            } => {
                // 2x2x2 warm/teal cinematic LUT: index = r + 2 * (g + 2 * b).
                let corners = [
                    Rgba8::new(12, 16, 32, 255),
                    Rgba8::new(245, 70, 50, 255),
                    Rgba8::new(60, 220, 120, 255),
                    Rgba8::new(255, 225, 95, 255),
                    Rgba8::new(40, 95, 220, 255),
                    Rgba8::new(230, 85, 195, 255),
                    Rgba8::new(80, 225, 235, 255),
                    Rgba8::new(255, 246, 230, 255),
                ];
                table[..8].copy_from_slice(&corners);
                EffectSpec::CubeLut {
                    size: 2,
                    table,
                    domain_min,
                    domain_max,
                    strength: 0.85,
                }
            }
            other => other,
        },
        "selective_chroma" => EffectSpec::SelectiveChroma {
            source_hue: 15.0,
            hue_width: 45.0,
            target_hue: 210.0,
            chroma_scale: 1.25,
            neutral_threshold: 0.02,
            strength: 0.9,
        },
        "channel_mixer" => EffectSpec::ChannelMixer {
            red: [0.2, 0.8, 0.0],
            green: [0.0, 0.9, 0.1],
            blue: [0.15, 0.0, 0.85],
            monochrome: false,
        },
        _ => default,
    }
}

/// Returns `(label, EffectSpec)` presets for the requested gallery category.
///
/// Each preset pulls the authoritative default `EffectSpec` from
/// `EffectSpec::ALL` (overriding zero-strength identity defaults so every tile
/// demonstrates a visible effect).
pub fn category_presets(category: &str) -> Result<Vec<(String, EffectSpec)>, String> {
    if category == "all" {
        let mut out = Vec::with_capacity(EffectSpec::ALL.len());
        for spec in EffectSpec::ALL.iter() {
            let name = effect_name(spec);
            let spec = demo_spec_for(&name, *spec);
            out.push((name, spec.sanitized()));
        }
        return Ok(out);
    }

    let names: &[&str] = match category {
        "stylize" => &[
            "oil_paint",
            "glow",
            "neonfy",
            "vignette",
            "drop_shadow",
            "inner_shadow",
            "inner_glow",
            "outline",
            "bevel",
            "pixelate",
            "emboss",
            "edge_detect",
            "noise",
            "film_grain",
            "halation",
            "frosted_glass",
            "halftone",
            "pencil_sketch",
            "ink_sketch",
            "xdog_ink",
            "hatching",
            "contour",
        ],
        "dither" => &[
            "halftone",
            "bayer",
            "atkinson",
            "floyd_steinberg",
            "blue_noise",
            "posterize",
            "palette_dither",
            "riemersma_dither",
            "clustered_dot",
            "line_mod_dither",
            "glitch_dither",
            "error_diffuse_dither",
            "c64_dither",
        ],
        "color" => &[
            "sepia",
            "hue_saturation",
            "temperature_tint",
            "desaturate",
            "color_balance",
            "channel_mixer",
            "vibrance",
            "colorize",
            "gradient_map",
            "oklch_tint",
            "palette_map",
            "color_transfer",
            "histogram_match",
            "cube_lut",
            "selective_chroma",
            "duotone",
            "thermal",
            "split_tone",
            "bleach_bypass",
            "cyanotype",
            "night_vision",
            "solarize",
        ],
        "distort" => &[
            "wave",
            "ripple",
            "kaleidoscope",
            "frosted_glass",
            "dents",
            "bulge",
            "twist",
            "block_shift",
            "tile",
            "lens",
            "polar_inversion",
            "polar_coordinates",
            "displacement_map",
            "mirror",
            "offset",
            "shear",
            "domain_warp",
            "shatter_glass",
            "pixel_melt",
            "droste",
            "rolling_shutter",
            "low_poly",
            "flow_field_art",
            "primitive_shapes",
        ],
        "retro" => &[
            "scanlines",
            "chromatic_aberration",
            "pixelate",
            "slice",
            "noise",
            "film_grain",
            "halation",
            "vignette",
            "emboss",
            "edge_detect",
        ],
        "glitch" => &[
            "rgb_split",
            "tracking_tear",
            "pixel_sort",
            "chroma_bleed",
            "highlight_streak",
            "echo_trail",
            "scanlines",
            "slice",
            "block_shift",
            "chromatic_aberration",
            "edge_displace",
            "macroblock_copy",
            "bit_crush",
            "signal_dropout",
            "cyberpsychosis",
            "databend",
            "jpeg_crush",
            "datamosh",
            "slit_scan",
            "crt_phosphor",
            "interlace_tear",
            "ntsc_phase",
            "rutt_etra",
            "sonification",
            "pixel_encrypt",
            "raw_format_bend",
        ],
        "blur" => &[
            "gaussian_blur",
            "motion_blur",
            "radial_blur",
            "zoom_blur",
            "median_blur",
            "surface_blur",
            "fragment_blur",
            "tilt_shift",
            "lens_blur",
            "soften",
        ],
        "tone" => &[
            "invert",
            "grayscale",
            "brightness_contrast",
            "levels",
            "posterize",
            "curves",
            "exposure",
            "invert_alpha",
            "auto_level",
            "black_and_white",
            "threshold",
            "highlights_shadows",
            "clarity",
            "dehaze",
            "solarize",
        ],
        "photo" => &[
            "red_eye_removal",
            "reduce_noise",
            "sharpen",
            "sharpen_laplacian",
            "unsharp_mask",
            "high_pass",
            "clarity",
            "dehaze",
            "tilt_shift",
            "lens_blur",
            "film_grain",
            "halation",
            "directional_emboss",
            "bleach_bypass",
        ],
        "lineart" => &[
            "pencil_sketch",
            "ink_sketch",
            "xdog_ink",
            "sobel_lines",
            "hatching",
            "contour",
        ],
        "render" => &["clouds", "julia_fractal", "mandelbrot"],
        other => {
            return Err(format!(
                "unknown gallery category `{other}`; valid categories are: {}",
                GALLERY_CATEGORIES.join(", ")
            ));
        }
    };

    let mut out = Vec::with_capacity(names.len());
    for &name in names {
        let Some(found) = EffectSpec::ALL
            .iter()
            .find(|spec| effect_name(spec) == name)
            .cloned()
        else {
            continue;
        };
        let spec = demo_spec_for(name, found);
        out.push((name.to_owned(), spec.sanitized()));
    }
    Ok(out)
}

/// Generates a rich procedural test image (zero bytes stored in git) with:
/// - sunset-to-teal color gradient (for color grading, dithering, blur),
/// - shaded sphere with specular highlight (for glow, neonfy, thermal, levels),
/// - crisp diagonal lines & fine stripes (for sharpen, ink, edge, distort),
/// - semi-transparent corner badge (for alpha & checkerboard visibility).
pub fn synthetic_reference_surface(width: u32, height: u32) -> Surface {
    let w = width.max(64);
    let h = height.max(64);
    let mut surface = Surface::new(w, h, Rgba8::TRANSPARENT);
    let cx = w as f32 * 0.36;
    let cy = h as f32 * 0.48;
    let radius = (w.min(h) as f32) * 0.26;

    for y in 0..h {
        let ny = y as f32 / (h.saturating_sub(1).max(1) as f32);
        for x in 0..w {
            let nx = x as f32 / (w.saturating_sub(1).max(1) as f32);

            // Smooth sky-to-sunset gradient.
            let mut r = (24.0 + 215.0 * ny.powf(1.2) + 35.0 * nx).clamp(0.0, 255.0);
            let mut g = (48.0 + 130.0 * (1.0 - (ny - 0.5).abs() * 1.6) + 30.0 * (1.0 - nx))
                .clamp(0.0, 255.0);
            let mut b = (115.0 + 110.0 * (1.0 - ny) + 25.0 * nx).clamp(0.0, 255.0);
            let mut a = 255u8;

            // Crisp high-contrast stripes in top-right quadrant (for edge/distort/dither).
            if nx > 0.62 && ny < 0.38 {
                let stripe = ((x + y) / 6) % 2 == 0;
                if stripe {
                    r = 242.0;
                    g = 242.0;
                    b = 246.0;
                } else {
                    r = 28.0;
                    g = 30.0;
                    b = 38.0;
                }
            }

            // Color swatches bar along bottom-right (for color grading / duotone / LUTs).
            if nx > 0.56 && ny > 0.70 && ny < 0.90 {
                let idx = (((nx - 0.56) / 0.44) * 5.0).floor().clamp(0.0, 4.0) as usize;
                let swatches = [
                    (225.0, 55.0, 75.0),
                    (240.0, 175.0, 45.0),
                    (65.0, 195.0, 125.0),
                    (55.0, 145.0, 235.0),
                    (190.0, 95.0, 225.0),
                ];
                let (sr, sg, sb) = swatches[idx];
                r = sr;
                g = sg;
                b = sb;
            }

            // Shaded 3D sphere with specular highlight (for glow, neonfy, sketch, blur).
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= radius {
                let sx = dx / radius;
                let sy = dy / radius;
                let sz = (1.0 - sx * sx - sy * sy).max(0.0).sqrt();
                let lx = -0.45f32;
                let ly = -0.50f32;
                let lz = 0.74f32;
                let diff = (sx * lx + sy * ly + sz * lz).max(0.0);
                let spec = diff.powf(18.0);
                r = (36.0 + 195.0 * diff + 210.0 * spec).clamp(0.0, 255.0);
                g = (28.0 + 115.0 * diff + 210.0 * spec).clamp(0.0, 255.0);
                b = (52.0 + 150.0 * diff + 215.0 * spec).clamp(0.0, 255.0);
            }

            // Semi-transparent cutout corner in bottom-left (for alpha preservation).
            if nx < 0.16 && ny > 0.80 {
                a = 128;
            }

            surface.set(
                Point::new(x as i32, y as i32),
                Rgba8::new(r as u8, g as u8, b as u8, a),
            );
        }
    }
    surface
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_gallery_category_resolves_non_empty_presets() {
        for &cat in GALLERY_CATEGORIES {
            let presets = category_presets(cat).expect("valid category");
            assert!(
                presets.len() >= 3,
                "category `{cat}` should have at least 3 presets, got {}",
                presets.len()
            );
        }
        let err = category_presets("nope").unwrap_err();
        assert!(err.contains("stylize"));
    }

    #[test]
    fn every_effect_is_represented_in_the_gallery() {
        let mut seen = std::collections::HashSet::new();
        for &cat in GALLERY_CATEGORIES {
            for (name, _) in category_presets(cat).expect("valid category") {
                seen.insert(name);
            }
        }
        for spec in EffectSpec::ALL {
            let name = effect_name(&spec);
            assert!(seen.contains(&name), "gallery is missing effect `{name}`");
        }
    }

    #[test]
    fn synthetic_reference_has_expected_dimensions_and_alpha() {
        let s = synthetic_reference_surface(128, 128);
        assert_eq!((s.width(), s.height()), (128, 128));
        assert_eq!(s.get(Point::new(64, 64)).unwrap().a, 255);
        assert_eq!(s.get(Point::new(4, 120)).unwrap().a, 128);
    }

    #[test]
    fn every_gallery_preset_is_non_identity() {
        let presets = category_presets("all").expect("all category");
        for (name, spec) in presets {
            assert!(
                !spec.is_identity(),
                "gallery preset `{name}` is still an identity no-op: {spec:?}"
            );
        }
    }

    #[test]
    fn classical_photo_effects_are_curated_and_visible_on_reference() {
        let curated: std::collections::HashSet<String> = GALLERY_CATEGORIES
            .iter()
            .copied()
            .filter(|&cat| cat != "all")
            .flat_map(|cat| category_presets(cat).expect("valid category"))
            .map(|(name, _)| name)
            .collect();
        let all_presets: std::collections::HashMap<String, EffectSpec> = category_presets("all")
            .expect("all category")
            .into_iter()
            .collect();
        let reference = synthetic_reference_surface(96, 96);

        for name in [
            "unsharp_mask",
            "high_pass",
            "clarity",
            "dehaze",
            "inner_shadow",
            "inner_glow",
            "tilt_shift",
            "lens_blur",
            "channel_mixer",
            "film_grain",
            "halation",
            "polar_coordinates",
            "displacement_map",
        ] {
            assert!(
                curated.contains(name),
                "curated gallery categories are missing `{name}`"
            );
            let spec = all_presets
                .get(name)
                .unwrap_or_else(|| panic!("`all` gallery is missing `{name}`"));
            let out = vpaint_core::apply_effect(&reference, spec);
            assert_ne!(
                out.pixels(),
                reference.pixels(),
                "gallery preset `{name}` produced no visible change on synthetic_reference_surface"
            );
        }
    }
}
