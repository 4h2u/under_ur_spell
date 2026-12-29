//! Session selection mask creation, modification, statistics, and sakura overlay previews.

use std::path::Path;

use serde::Serialize;
use vpaint_core::geom::Rect;
use vpaint_core::{Rgba8, Selection, Surface};
use vpaint_headless::load_mask;

use crate::contact_sheet::{
    CheckerboardMode, composite_checkerboard, draw_coordinate_grid, fit_within,
};

const SAKURA_OVERLAY: Rgba8 = Rgba8::new(232, 155, 174, 255); // #E89BAE

/// Summary statistics for a session's active mask.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct MaskStats {
    pub has_mask: bool,
    pub masked_pct: f32,
    pub unmasked_pct: f32,
    pub width: u32,
    pub height: u32,
}

#[inline]
fn round2(v: f64) -> f32 {
    ((v * 100.0).round() / 100.0) as f32
}

/// Computes `MaskStats` for an optional [`Selection`] on a surface of size `(width, height)`.
pub fn compute_mask_stats(mask: Option<&Selection>, width: u32, height: u32) -> MaskStats {
    let Some(sel) = mask else {
        return MaskStats {
            has_mask: false,
            masked_pct: 0.0,
            unmasked_pct: 100.0,
            width,
            height,
        };
    };
    let bytes = sel.mask();
    if bytes.is_empty() {
        return MaskStats {
            has_mask: true,
            masked_pct: 0.0,
            unmasked_pct: 100.0,
            width: sel.width(),
            height: sel.height(),
        };
    }
    let sum: u64 = bytes.iter().map(|&b| u64::from(b)).sum();
    let pct = (sum as f64 / (bytes.len() as f64 * 255.0)) * 100.0;
    let masked_pct = round2(pct);
    let unmasked_pct = round2((100.0 - f64::from(masked_pct)).clamp(0.0, 100.0));
    MaskStats {
        has_mask: true,
        masked_pct,
        unmasked_pct,
        width: sel.width(),
        height: sel.height(),
    }
}

/// Applies optional feathering and inversion to a [`Selection`].
fn finalize_mask(mut sel: Selection, feather: f32, invert: bool) -> Result<Selection, String> {
    if !feather.is_finite() || feather < 0.0 {
        return Err(format!("`feather` must be >= 0.0 (got {feather})"));
    }
    if feather > 0.0 {
        sel = sel.feather(feather);
    }
    if invert {
        sel.invert();
    }
    Ok(sel)
}

/// Creates a rectangular selection mask.
#[allow(clippy::too_many_arguments)]
pub fn mask_rect(
    img_w: u32,
    img_h: u32,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    feather: f32,
    invert: bool,
) -> Result<Selection, String> {
    if width == 0 || height == 0 {
        return Err("rect mask `width` and `height` must be > 0".to_owned());
    }
    let sel = Selection::rectangle(img_w, img_h, Rect::new(x, y, width, height));
    finalize_mask(sel, feather, invert)
}

/// Creates an elliptical selection mask centered at `(cx, cy)` with radii `(rx, ry)`.
#[allow(clippy::too_many_arguments)]
pub fn mask_ellipse(
    img_w: u32,
    img_h: u32,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    feather: f32,
    invert: bool,
) -> Result<Selection, String> {
    if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
        return Err(format!(
            "ellipse mask `rx` and `ry` must be > 0 (got rx={rx}, ry={ry})"
        ));
    }
    if !cx.is_finite() || !cy.is_finite() {
        return Err("ellipse mask `cx` and `cy` must be finite numbers".to_owned());
    }
    let mut data = vec![0u8; (img_w as usize).saturating_mul(img_h as usize)];
    // Anti-aliased edge band width in normalized radius units (~1px at boundary).
    let edge = (0.5 / rx.min(ry)).clamp(0.001, 0.25);
    for y in 0..img_h {
        let ny = (y as f32 + 0.5 - cy) / ry;
        let ny2 = ny * ny;
        let row = y as usize * img_w as usize;
        for x in 0..img_w {
            let nx = (x as f32 + 0.5 - cx) / rx;
            let d = (nx * nx + ny2).sqrt();
            let cov = if d <= 1.0 - edge {
                1.0
            } else if d >= 1.0 + edge {
                0.0
            } else {
                (1.0 + edge - d) / (2.0 * edge)
            };
            data[row + x as usize] = (cov * 255.0).round() as u8;
        }
    }
    let sel = Selection::from_mask(img_w, img_h, data)
        .ok_or_else(|| "failed to allocate ellipse mask".to_owned())?;
    finalize_mask(sel, feather, invert)
}

/// Creates a linear gradient mask: 255 (selected) at `(x0, y0)` fading linearly to 0 at `(x1, y1)`.
#[allow(clippy::too_many_arguments)]
pub fn mask_linear_gradient(
    img_w: u32,
    img_h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    invert: bool,
) -> Result<Selection, String> {
    if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
        return Err("linear_gradient coordinates must be finite numbers".to_owned());
    }
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-6 {
        return Err("linear_gradient endpoints (x0, y0) and (x1, y1) must be distinct".to_owned());
    }
    let mut data = vec![0u8; (img_w as usize).saturating_mul(img_h as usize)];
    for y in 0..img_h {
        let py = y as f32 + 0.5 - y0;
        let row = y as usize * img_w as usize;
        for x in 0..img_w {
            let px = x as f32 + 0.5 - x0;
            let t = ((px * dx + py * dy) / len_sq).clamp(0.0, 1.0);
            let cov = 1.0 - t;
            data[row + x as usize] = (cov * 255.0).round() as u8;
        }
    }
    let sel = Selection::from_mask(img_w, img_h, data)
        .ok_or_else(|| "failed to allocate linear_gradient mask".to_owned())?;
    finalize_mask(sel, 0.0, invert)
}

/// Creates a radial gradient mask: 255 inside `inner_radius`, fading linearly to 0 at `outer_radius`.
#[allow(clippy::too_many_arguments)]
pub fn mask_radial_gradient(
    img_w: u32,
    img_h: u32,
    cx: f32,
    cy: f32,
    inner_radius: f32,
    outer_radius: f32,
    invert: bool,
) -> Result<Selection, String> {
    if !cx.is_finite() || !cy.is_finite() || !inner_radius.is_finite() || !outer_radius.is_finite()
    {
        return Err("radial_gradient parameters must be finite numbers".to_owned());
    }
    if inner_radius < 0.0 || outer_radius <= 0.0 || outer_radius < inner_radius {
        return Err(format!(
            "radial_gradient requires 0 <= inner_radius <= outer_radius and outer_radius > 0 (got inner={inner_radius}, outer={outer_radius})"
        ));
    }
    let span = outer_radius - inner_radius;
    let mut data = vec![0u8; (img_w as usize).saturating_mul(img_h as usize)];
    for y in 0..img_h {
        let dy = y as f32 + 0.5 - cy;
        let row = y as usize * img_w as usize;
        for x in 0..img_w {
            let dx = x as f32 + 0.5 - cx;
            let dist = dx.hypot(dy);
            let cov = if dist <= inner_radius {
                1.0
            } else if dist >= outer_radius {
                0.0
            } else if span > 1e-6 {
                1.0 - (dist - inner_radius) / span
            } else {
                0.0
            };
            data[row + x as usize] = (cov * 255.0).round() as u8;
        }
    }
    let sel = Selection::from_mask(img_w, img_h, data)
        .ok_or_else(|| "failed to allocate radial_gradient mask".to_owned())?;
    finalize_mask(sel, 0.0, invert)
}

/// Creates a luminance range mask (BT.709 luminance in `0.0..=1.0`).
pub fn mask_luma_range(
    surface: &Surface,
    min: f32,
    max: f32,
    softness: f32,
    invert: bool,
) -> Result<Selection, String> {
    if !min.is_finite() || !max.is_finite() || !softness.is_finite() {
        return Err("luma_range parameters must be finite numbers".to_owned());
    }
    if !(0.0..=1.0).contains(&min) || !(0.0..=1.0).contains(&max) || min > max {
        return Err(format!(
            "luma_range requires 0.0 <= min <= max <= 1.0 (got min={min}, max={max})"
        ));
    }
    if softness < 0.0 {
        return Err(format!(
            "luma_range `softness` must be >= 0.0 (got {softness})"
        ));
    }
    let pixels = surface.pixels();
    let mut data = Vec::with_capacity(pixels.len());
    for px in pixels {
        let luma = (0.2126 * f32::from(px.r) + 0.7152 * f32::from(px.g) + 0.0722 * f32::from(px.b))
            / 255.0;
        let cov = if luma >= min && luma <= max {
            1.0
        } else if softness > 1e-6 {
            if luma < min {
                ((luma - (min - softness)) / softness).clamp(0.0, 1.0)
            } else {
                (((max + softness) - luma) / softness).clamp(0.0, 1.0)
            }
        } else {
            0.0
        };
        data.push((cov * 255.0).round() as u8);
    }
    let sel = Selection::from_mask(surface.width(), surface.height(), data)
        .ok_or_else(|| "failed to allocate luma_range mask".to_owned())?;
    finalize_mask(sel, 0.0, invert)
}

/// Creates a color-similarity mask based on normalized Euclidean RGB distance (`0.0..=1.0`).
#[allow(clippy::too_many_arguments)]
pub fn mask_color_range(
    surface: &Surface,
    r: u8,
    g: u8,
    b: u8,
    tolerance: f32,
    softness: f32,
    invert: bool,
) -> Result<Selection, String> {
    if !tolerance.is_finite() || tolerance < 0.0 {
        return Err(format!(
            "color_range `tolerance` must be >= 0.0 (got {tolerance})"
        ));
    }
    if !softness.is_finite() || softness < 0.0 {
        return Err(format!(
            "color_range `softness` must be >= 0.0 (got {softness})"
        ));
    }
    let tr = f32::from(r) / 255.0;
    let tg = f32::from(g) / 255.0;
    let tb = f32::from(b) / 255.0;
    let inv_sqrt3 = 1.0 / 3.0_f32.sqrt();
    let pixels = surface.pixels();
    let mut data = Vec::with_capacity(pixels.len());
    for px in pixels {
        let dr = f32::from(px.r) / 255.0 - tr;
        let dg = f32::from(px.g) / 255.0 - tg;
        let db = f32::from(px.b) / 255.0 - tb;
        let dist = (dr * dr + dg * dg + db * db).sqrt() * inv_sqrt3;
        let cov = if dist <= tolerance {
            1.0
        } else if softness > 1e-6 {
            (1.0 - (dist - tolerance) / softness).clamp(0.0, 1.0)
        } else {
            0.0
        };
        data.push((cov * 255.0).round() as u8);
    }
    let sel = Selection::from_mask(surface.width(), surface.height(), data)
        .ok_or_else(|| "failed to allocate color_range mask".to_owned())?;
    finalize_mask(sel, 0.0, invert)
}

/// Extracts a selection mask from the current surface's alpha channel.
pub fn mask_from_alpha(surface: &Surface, feather: f32, invert: bool) -> Result<Selection, String> {
    let data: Vec<u8> = surface.pixels().iter().map(|px| px.a).collect();
    let sel = Selection::from_mask(surface.width(), surface.height(), data)
        .ok_or_else(|| "failed to allocate from_alpha mask".to_owned())?;
    finalize_mask(sel, feather, invert)
}

/// Loads a selection mask from an image file matching the surface's dimensions.
pub fn mask_from_file(
    path: &Path,
    img_w: u32,
    img_h: u32,
    invert: bool,
) -> Result<Selection, String> {
    let (sel, _) = load_mask(path, img_w, img_h).map_err(|err| err.to_string())?;
    finalize_mask(sel, 0.0, invert)
}

/// Renders a preview PNG surface showing `surface` with a sakura-tinted translucent
/// mask overlay (and optional coordinate grid).
pub fn render_mask_preview(
    surface: &Surface,
    mask: Option<&Selection>,
    max_dim: u32,
    grid_overlay: bool,
) -> Surface {
    let max_dim = max_dim.clamp(64, 1536);
    let mut base = composite_checkerboard(surface, CheckerboardMode::Auto);

    if let Some(sel) = mask
        && sel.width() == base.width()
        && sel.height() == base.height()
    {
        let pixels = base.pixels_mut();
        let mask_bytes = sel.mask();
        for (px, &cov) in pixels.iter_mut().zip(mask_bytes.iter()) {
            if cov == 0 {
                // Slightly dim unselected regions so selected sakura-tinted regions pop clearly.
                px.r = ((u32::from(px.r) * 204 + 127) / 255) as u8;
                px.g = ((u32::from(px.g) * 204 + 127) / 255) as u8;
                px.b = ((u32::from(px.b) * 204 + 127) / 255) as u8;
            } else {
                // Blend translucent sakura tint proportional to mask coverage (up to 48%).
                let alpha = (u32::from(cov) * 122 + 127) / 255;
                let inv = 255 - alpha;
                px.r = ((u32::from(SAKURA_OVERLAY.r) * alpha + u32::from(px.r) * inv + 127) / 255)
                    as u8;
                px.g = ((u32::from(SAKURA_OVERLAY.g) * alpha + u32::from(px.g) * inv + 127) / 255)
                    as u8;
                px.b = ((u32::from(SAKURA_OVERLAY.b) * alpha + u32::from(px.b) * inv + 127) / 255)
                    as u8;
            }
        }
    }

    let mut preview = fit_within(&base, max_dim, max_dim);
    if grid_overlay {
        draw_coordinate_grid(&mut preview, surface.width(), surface.height());
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::geom::Point;

    #[test]
    fn rect_ellipse_gradients_and_stats() {
        let r = mask_rect(64, 64, 0, 0, 32, 64, 0.0, false).unwrap();
        let st = compute_mask_stats(Some(&r), 64, 64);
        assert!(st.has_mask);
        assert_eq!(st.masked_pct, 50.0);
        assert_eq!(st.unmasked_pct, 50.0);

        let e = mask_ellipse(64, 64, 32.0, 32.0, 20.0, 10.0, 0.0, false).unwrap();
        assert_eq!(e.coverage(Point::new(32, 32)), 255);
        assert_eq!(e.coverage(Point::new(0, 0)), 0);

        let lg = mask_linear_gradient(64, 16, 0.0, 0.0, 64.0, 0.0, false).unwrap();
        assert!(lg.coverage(Point::new(0, 0)) > 240);
        assert!(lg.coverage(Point::new(63, 0)) < 15);
        assert!(lg.coverage(Point::new(32, 0)) > 100 && lg.coverage(Point::new(32, 0)) < 155);

        let rg = mask_radial_gradient(64, 64, 32.0, 32.0, 8.0, 24.0, false).unwrap();
        assert_eq!(rg.coverage(Point::new(32, 32)), 255);
        assert_eq!(rg.coverage(Point::new(0, 0)), 0);
        let mid = rg.coverage(Point::new(48, 32));
        assert!(mid > 80 && mid < 175, "mid radial coverage={mid}");
    }

    #[test]
    fn luma_color_alpha_feather_and_invert() {
        // Left half bright red opaque, right half dark blue transparent.
        let mut pixels = Vec::with_capacity(32 * 16);
        for _y in 0..16 {
            for x in 0..32 {
                if x < 16 {
                    pixels.push(Rgba8::new(240, 220, 220, 255));
                } else {
                    pixels.push(Rgba8::new(10, 20, 40, 0));
                }
            }
        }
        let surf = Surface::from_pixels(32, 16, pixels).unwrap();

        let luma = mask_luma_range(&surf, 0.5, 1.0, 0.0, false).unwrap();
        assert_eq!(compute_mask_stats(Some(&luma), 32, 16).masked_pct, 50.0);

        let col = mask_color_range(&surf, 240, 220, 220, 0.05, 0.0, false).unwrap();
        assert_eq!(compute_mask_stats(Some(&col), 32, 16).masked_pct, 50.0);

        let alpha = mask_from_alpha(&surf, 0.0, false).unwrap();
        assert_eq!(alpha.coverage(Point::new(4, 4)), 255);
        assert_eq!(alpha.coverage(Point::new(24, 4)), 0);

        let alpha_inv = mask_from_alpha(&surf, 0.0, true).unwrap();
        assert_eq!(alpha_inv.coverage(Point::new(4, 4)), 0);
        assert_eq!(alpha_inv.coverage(Point::new(24, 4)), 255);

        let feathered = alpha.feather(3.0);
        // Boundary pixel x=15 should now have intermediate coverage < 255.
        let edge_cov = feathered.coverage(Point::new(15, 8));
        assert!(edge_cov > 0 && edge_cov < 255, "edge_cov={edge_cov}");

        // Preview overlay renders cleanly with and without grid.
        let p1 = render_mask_preview(&surf, Some(&alpha), 256, false);
        let p2 = render_mask_preview(&surf, Some(&alpha), 256, true);
        assert_eq!((p1.width(), p1.height()), (32, 16));
        assert_ne!(p1.pixels(), p2.pixels());
    }
}
