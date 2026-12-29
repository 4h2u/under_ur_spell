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

/// Returns `(label, EffectSpec)` presets for the requested gallery category.
///
/// Each preset pulls the authoritative default `EffectSpec` from
/// `EffectSpec::ALL` (overriding zero-strength identity defaults such as
/// `gaussian_blur` so every tile demonstrates a visible effect).
pub fn category_presets(category: &str) -> Result<Vec<(String, EffectSpec)>, String> {
    if category == "all" {
        let mut out = Vec::with_capacity(EffectSpec::ALL.len());
        for spec in EffectSpec::ALL.iter() {
            let name = effect_name(spec);
            let spec = if name == "gaussian_blur" {
                EffectSpec::GaussianBlur { radius: 4.0 }
            } else {
                spec.clone()
            };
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
            "outline",
            "bevel",
            "pixelate",
            "emboss",
            "edge_detect",
            "noise",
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
        ],
        "color" => &[
            "sepia",
            "hue_saturation",
            "temperature_tint",
            "desaturate",
            "color_balance",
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
            "mirror",
            "offset",
            "shear",
        ],
        "retro" => &[
            "scanlines",
            "chromatic_aberration",
            "pixelate",
            "slice",
            "noise",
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
        ],
        "blur" => &[
            "gaussian_blur",
            "motion_blur",
            "radial_blur",
            "zoom_blur",
            "median_blur",
            "surface_blur",
            "fragment_blur",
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
            "solarize",
        ],
        "photo" => &[
            "red_eye_removal",
            "reduce_noise",
            "sharpen",
            "sharpen_laplacian",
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
        let spec = if name == "gaussian_blur" {
            EffectSpec::GaussianBlur { radius: 4.0 }
        } else if let Some(found) = EffectSpec::ALL
            .iter()
            .find(|spec| effect_name(spec) == name)
            .cloned()
        {
            found
        } else {
            continue;
        };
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
}
