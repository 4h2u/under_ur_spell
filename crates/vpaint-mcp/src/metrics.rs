//! Numerical image metrics for Vision-LLM comparison alongside visual tiles.

use serde::Serialize;
use vpaint_core::Surface;

/// Compact quality & exposure metrics computed from a [`Surface`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ImageMetrics {
    pub width: u32,
    pub height: u32,
    /// Mean BT.709 luminance in `0.0..=1.0` over visible (`a > 0`) pixels.
    pub mean_luma: f32,
    /// Standard deviation of BT.709 luminance in `0.0..=1.0` over visible pixels.
    pub contrast_std: f32,
    /// Percentage (`0.0..=100.0`) of visible pixels with luminance `<= 0.02`.
    pub clipped_shadows_pct: f32,
    /// Percentage (`0.0..=100.0`) of visible pixels with luminance `>= 0.98`.
    pub clipped_highlights_pct: f32,
    /// Percentage (`0.0..=100.0`) of pixels with `a == 255`.
    pub opaque_pct: f32,
    /// Percentage (`0.0..=100.0`) of pixels with `a == 0`.
    pub transparent_pct: f32,
    /// Mean absolute finite-difference luminance gradient (`0.0..=1.0`).
    /// Higher values indicate crisper edges/detail; blur lowers it.
    pub sharpness: f32,
    /// Mean absolute RGBA channel difference (`0.0..=1.0`) against `base`,
    /// when `base` is provided and has the same dimensions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean_abs_diff_vs_base: Option<f32>,
}

#[inline]
fn pixel_luma(r: u8, g: u8, b: u8) -> f64 {
    (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0
}

#[inline]
fn round4(v: f64) -> f32 {
    ((v * 10_000.0).round() / 10_000.0) as f32
}

#[inline]
fn round2(v: f64) -> f32 {
    ((v * 100.0).round() / 100.0) as f32
}

/// Computes [`ImageMetrics`] for `surface`, optionally comparing pixelwise
/// against `base` (when dimensions match).
pub fn compute_metrics(surface: &Surface, base: Option<&Surface>) -> ImageMetrics {
    let width = surface.width();
    let height = surface.height();
    let pixels = surface.pixels();
    let total = pixels.len();
    if total == 0 {
        return ImageMetrics {
            width,
            height,
            mean_luma: 0.0,
            contrast_std: 0.0,
            clipped_shadows_pct: 0.0,
            clipped_highlights_pct: 0.0,
            opaque_pct: 0.0,
            transparent_pct: 0.0,
            sharpness: 0.0,
            mean_abs_diff_vs_base: None,
        };
    }

    let mut visible_count: u64 = 0;
    let mut opaque_count: u64 = 0;
    let mut transparent_count: u64 = 0;
    let mut clipped_shadows: u64 = 0;
    let mut clipped_highlights: u64 = 0;
    let mut luma_sum: f64 = 0.0;
    let mut luma_sq_sum: f64 = 0.0;

    let mut luma_buf = Vec::with_capacity(total);
    for px in pixels {
        let luma = pixel_luma(px.r, px.g, px.b);
        luma_buf.push(luma);
        if px.a == 255 {
            opaque_count += 1;
        } else if px.a == 0 {
            transparent_count += 1;
        }
        if px.a > 0 {
            visible_count += 1;
            luma_sum += luma;
            luma_sq_sum += luma * luma;
            if luma <= 0.02 {
                clipped_shadows += 1;
            }
            if luma >= 0.98 {
                clipped_highlights += 1;
            }
        }
    }

    let (mean_luma, contrast_std, clipped_shadows_pct, clipped_highlights_pct) =
        if visible_count > 0 {
            let n = visible_count as f64;
            let mean = luma_sum / n;
            let var = (luma_sq_sum / n - mean * mean).max(0.0);
            (
                mean,
                var.sqrt(),
                (clipped_shadows as f64 / n) * 100.0,
                (clipped_highlights as f64 / n) * 100.0,
            )
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };

    // Mean absolute gradient across horizontal and vertical neighbors.
    let w = width as usize;
    let h = height as usize;
    let mut grad_sum = 0.0f64;
    let mut grad_count: u64 = 0;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = row + x;
            let l0 = luma_buf[idx];
            if x + 1 < w {
                grad_sum += (luma_buf[idx + 1] - l0).abs();
                grad_count += 1;
            }
            if y + 1 < h {
                grad_sum += (luma_buf[idx + w] - l0).abs();
                grad_count += 1;
            }
        }
    }
    let sharpness = if grad_count > 0 {
        grad_sum / grad_count as f64
    } else {
        0.0
    };

    let mean_abs_diff_vs_base = base.and_then(|b| {
        if b.width() != width || b.height() != height {
            return None;
        }
        let mut diff_sum: u64 = 0;
        for (a, bp) in pixels.iter().zip(b.pixels().iter()) {
            diff_sum += u64::from(a.r.abs_diff(bp.r))
                + u64::from(a.g.abs_diff(bp.g))
                + u64::from(a.b.abs_diff(bp.b))
                + u64::from(a.a.abs_diff(bp.a));
        }
        let norm = diff_sum as f64 / (total as f64 * 4.0 * 255.0);
        Some(round4(norm))
    });

    let total_f = total as f64;
    ImageMetrics {
        width,
        height,
        mean_luma: round4(mean_luma),
        contrast_std: round4(contrast_std),
        clipped_shadows_pct: round2(clipped_shadows_pct),
        clipped_highlights_pct: round2(clipped_highlights_pct),
        opaque_pct: round2((opaque_count as f64 / total_f) * 100.0),
        transparent_pct: round2((transparent_count as f64 / total_f) * 100.0),
        sharpness: round4(sharpness),
        mean_abs_diff_vs_base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::Rgba8;

    #[test]
    fn metrics_for_solid_white_and_black_and_transparent() {
        let white = Surface::new(16, 16, Rgba8::WHITE);
        let m = compute_metrics(&white, None);
        assert_eq!(m.width, 16);
        assert_eq!(m.height, 16);
        assert!((m.mean_luma - 1.0).abs() < 1e-4);
        assert!(m.contrast_std < 1e-4);
        assert_eq!(m.clipped_highlights_pct, 100.0);
        assert_eq!(m.clipped_shadows_pct, 0.0);
        assert_eq!(m.opaque_pct, 100.0);
        assert_eq!(m.transparent_pct, 0.0);
        assert_eq!(m.sharpness, 0.0);
        assert!(m.mean_abs_diff_vs_base.is_none());

        let black = Surface::new(16, 16, Rgba8::BLACK);
        let mb = compute_metrics(&black, Some(&white));
        assert_eq!(mb.clipped_shadows_pct, 100.0);
        assert_eq!(mb.clipped_highlights_pct, 0.0);
        // RGB differs by 255 each, A is equal -> 3/4 = 0.75.
        assert!((mb.mean_abs_diff_vs_base.unwrap() - 0.75).abs() < 1e-4);

        let clear = Surface::transparent(8, 8);
        let mc = compute_metrics(&clear, None);
        assert_eq!(mc.opaque_pct, 0.0);
        assert_eq!(mc.transparent_pct, 100.0);
        assert_eq!(mc.mean_luma, 0.0);
    }

    #[test]
    fn sharpness_higher_for_checkerboard_than_flat() {
        let mut pixels = Vec::with_capacity(64);
        for y in 0..8 {
            for x in 0..8 {
                let c = if (x + y) % 2 == 0 {
                    Rgba8::WHITE
                } else {
                    Rgba8::BLACK
                };
                pixels.push(c);
            }
        }
        let checker = Surface::from_pixels(8, 8, pixels).unwrap();
        let flat = Surface::new(8, 8, Rgba8::new(128, 128, 128, 255));
        let m_check = compute_metrics(&checker, None);
        let m_flat = compute_metrics(&flat, None);
        assert!(m_check.sharpness > 0.9);
        assert_eq!(m_flat.sharpness, 0.0);
        assert!(m_check.contrast_std > 0.45);
    }
}
