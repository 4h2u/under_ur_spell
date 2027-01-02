//! Session selection mask creation, modification, statistics, and sakura overlay previews.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;
use vpaint_ai::invoke::{SamPromptPoint, mask_surface_to_selection};
use vpaint_core::geom::{Point, Rect};
use vpaint_core::{
    BlendMode, ContentFillOptions, MagicWandOptions, Rgba8, Selection, SelectionCombineMode,
    Surface, blend_over, content_aware_fill, magic_wand,
};
use vpaint_headless::load_mask;

use crate::contact_sheet::{
    CheckerboardMode, CropRect, composite_checkerboard, draw_coordinate_grid, fit_within,
};
use crate::image_ops::pad_surface;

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

/// Creates a polygon (lasso) selection mask from 3+ `[x, y]` vertices via `Selection::from_polygon`.
pub fn mask_polygon(
    img_w: u32,
    img_h: u32,
    points: &[Point],
    feather: f32,
    invert: bool,
) -> Result<Selection, String> {
    if points.len() < 3 {
        return Err(format!(
            "polygon mask requires at least 3 points (got {})",
            points.len()
        ));
    }
    let sel = Selection::from_polygon(img_w, img_h, points);
    finalize_mask(sel, feather, invert)
}

/// Creates a color-similarity selection mask from seed `(x, y)` via `vpaint_core::magic_wand`.
#[allow(clippy::too_many_arguments)]
pub fn mask_magic_wand(
    surface: &Surface,
    x: u32,
    y: u32,
    tolerance: u8,
    contiguous: bool,
    feather: f32,
    invert: bool,
) -> Result<Selection, String> {
    if x >= surface.width() || y >= surface.height() {
        return Err(format!(
            "magic_wand seed ({x}, {y}) is outside image bounds ({}x{})",
            surface.width(),
            surface.height()
        ));
    }
    let opts = if contiguous {
        MagicWandOptions::Contiguous
    } else {
        MagicWandOptions::Global
    };
    let sel = magic_wand(surface, Point::new(x as i32, y as i32), tolerance, opts);
    finalize_mask(sel, feather, invert)
}

/// Parses optional `combine` mode (`replace`, `add`, `subtract`, `intersect`, `xor`).
pub fn parse_selection_combine_mode(args: &Value) -> Result<SelectionCombineMode, String> {
    let Some(raw) = args.get("combine").filter(|v| !v.is_null()) else {
        return Ok(SelectionCombineMode::Replace);
    };
    let s = raw
        .as_str()
        .ok_or_else(|| "`combine` must be a string (replace, add, subtract, intersect, or xor)".to_owned())?;
    match s.trim().to_ascii_lowercase().as_str() {
        "replace" => Ok(SelectionCombineMode::Replace),
        "add" => Ok(SelectionCombineMode::Add),
        "subtract" => Ok(SelectionCombineMode::Subtract),
        "intersect" => Ok(SelectionCombineMode::Intersect),
        "xor" => Ok(SelectionCombineMode::Xor),
        other => Err(format!(
            "invalid `combine` mode `{other}` (expected replace, add, subtract, intersect, or xor)"
        )),
    }
}

/// Combines a newly generated mask with an optional existing mask.
pub fn combine_optional_mask(
    existing: Option<&Selection>,
    incoming: Selection,
    mode: SelectionCombineMode,
) -> Option<Selection> {
    if mode == SelectionCombineMode::Replace {
        return Some(incoming);
    }
    match existing {
        Some(cur) if cur.width() == incoming.width() && cur.height() == incoming.height() => {
            cur.combined(&incoming, mode)
        }
        _ => match mode {
            SelectionCombineMode::Add | SelectionCombineMode::Xor | SelectionCombineMode::Replace => {
                Some(incoming)
            }
            SelectionCombineMode::Subtract | SelectionCombineMode::Intersect => None,
        },
    }
}

/// Parses MobileSAM prompt `points` (`[[x, y]]` or `[[x, y, label]]`, labels 0..=3)
/// and/or `box` (`[x0, y0, x1, y1]`). Requires at least one point or box.
pub fn parse_sam_prompt_points_and_box(args: &Value) -> Result<Vec<SamPromptPoint>, String> {
    let mut prompts = Vec::new();

    if let Some(raw_pts) = args.get("points").filter(|v| !v.is_null()) {
        let arr = raw_pts
            .as_array()
            .ok_or_else(|| "segment/smart_select `points` must be an array of [x, y] or [x, y, label]".to_owned())?;
        for (i, item) in arr.iter().enumerate() {
            let entry = item.as_array().ok_or_else(|| {
                format!("segment/smart_select `points[{i}]` must be [x, y] or [x, y, label]")
            })?;
            if entry.len() != 2 && entry.len() != 3 {
                return Err(format!(
                    "segment/smart_select `points[{i}]` must have 2 or 3 elements (got {})",
                    entry.len()
                ));
            }
            let x = entry[0].as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                format!("segment/smart_select `points[{i}][0]` must be a finite number")
            })?;
            let y = entry[1].as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                format!("segment/smart_select `points[{i}][1]` must be a finite number")
            })?;
            let label = if entry.len() == 3 {
                let raw_label = entry[2].as_u64().ok_or_else(|| {
                    format!("segment/smart_select `points[{i}][2]` must be an integer label in 0..=3")
                })?;
                if raw_label > 3 {
                    return Err(format!(
                        "segment/smart_select `points[{i}][2]` must be in 0..=3 (0=bg, 1=fg, 2=box_tl, 3=box_br; got {raw_label})"
                    ));
                }
                raw_label as u8
            } else {
                SamPromptPoint::LABEL_FG
            };
            prompts.push(SamPromptPoint {
                x: x.round() as i32,
                y: y.round() as i32,
                label,
            });
        }
    }

    if let Some(raw_box) = args.get("box").filter(|v| !v.is_null()) {
        let b = raw_box.as_array().ok_or_else(|| {
            "segment/smart_select `box` must be an array [x0, y0, x1, y1]".to_owned()
        })?;
        if b.len() != 4 {
            return Err(format!(
                "segment/smart_select `box` must have exactly 4 elements [x0, y0, x1, y1] (got {})",
                b.len()
            ));
        }
        let coords: Vec<f64> = b
            .iter()
            .enumerate()
            .map(|(i, v)| {
                v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                    format!("segment/smart_select `box[{i}]` must be a finite number")
                })
            })
            .collect::<Result<_, _>>()?;
        let x0 = coords[0].min(coords[2]).round() as i32;
        let y0 = coords[1].min(coords[3]).round() as i32;
        let x1 = coords[0].max(coords[2]).round() as i32;
        let y1 = coords[1].max(coords[3]).round() as i32;
        if x0 >= x1 || y0 >= y1 {
            return Err(
                "segment/smart_select `box` must have non-zero width and height".to_owned(),
            );
        }
        prompts.push(SamPromptPoint::box_tl(x0, y0));
        prompts.push(SamPromptPoint::box_br(x1, y1));
    }

    if prompts.is_empty() {
        return Err(
            "segment/smart_select requires at least one prompt in `points` or a `box` [x0, y0, x1, y1]"
                .to_owned(),
        );
    }

    Ok(prompts)
}

/// Parses optional non-negative `mask_index` for MobileSAM candidate selection.
pub fn parse_optional_mask_index(args: &Value) -> Result<Option<usize>, String> {
    let Some(raw) = args.get("mask_index").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let idx = raw
        .as_u64()
        .ok_or_else(|| "segment/smart_select `mask_index` must be a non-negative integer".to_owned())?;
    usize::try_from(idx)
        .map(Some)
        .map_err(|_| "segment/smart_select `mask_index` is out of range".to_owned())
}

/// Converts a sidecar mask output surface into a [`Selection`] with optional feather/invert.
pub fn finalize_ai_mask(surface: &Surface, feather: f32, invert: bool) -> Result<Selection, String> {
    let sel = mask_surface_to_selection(surface)
        .ok_or_else(|| "AI sidecar returned an empty or invalid mask surface".to_owned())?;
    finalize_mask(sel, feather, invert)
}

/// Hole-filling strategy for [`move_selection`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoleFillMode {
    Transparent,
    ContentAware,
    Color(Rgba8),
}

/// Keeps pixels inside `mask` (multiplying alpha by mask coverage so soft edges stay smooth)
/// and makes everything outside transparent. When `trim_transparent` is true, crops tightly to
/// the non-transparent bounding box and optionally pads all four sides with `padding` transparent
/// pixels.
///
/// Returns `(cutout_surface, optional_crop_rect, mask_invalidated)`.
pub fn extract_cutout(
    surface: &Surface,
    mask: &Selection,
    trim_transparent: bool,
    padding: u32,
) -> Result<(Surface, Option<CropRect>, bool), String> {
    let mut out = surface.clone();
    let pixels = out.pixels_mut();
    for (px, &cov) in pixels.iter_mut().zip(mask.mask().iter()) {
        let new_a = ((u32::from(px.a) * u32::from(cov) + 127) / 255) as u8;
        if new_a == 0 {
            *px = Rgba8::TRANSPARENT;
        } else {
            px.a = new_a;
        }
    }

    if !trim_transparent {
        return Ok((out, None, false));
    }

    let w = out.width();
    let h = out.height();
    let mut min_x = w;
    let mut max_x = 0u32;
    let mut min_y = h;
    let mut max_y = 0u32;
    let mut found = false;
    let px_slice = out.pixels();
    for y in 0..h {
        let row = y as usize * w as usize;
        for x in 0..w {
            if px_slice[row + x as usize].a > 0 {
                found = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if !found {
        return Err(
            "extract_cutout with trim_transparent=true produced a fully transparent cutout"
                .to_owned(),
        );
    }

    let crop_w = max_x - min_x + 1;
    let crop_h = max_y - min_y + 1;
    let crop_rect = CropRect {
        x: min_x,
        y: min_y,
        width: crop_w,
        height: crop_h,
    };
    let mut trimmed = out
        .cropped(Rect::new(min_x as i32, min_y as i32, crop_w, crop_h))
        .ok_or_else(|| "failed to crop trimmed cutout".to_owned())?;
    if padding > 0 {
        trimmed = pad_surface(
            &trimmed,
            padding,
            padding,
            padding,
            padding,
            Rgba8::TRANSPARENT,
        )?;
    }
    let invalidated = min_x != 0 || min_y != 0 || trimmed.width() != w || trimmed.height() != h;
    Ok((trimmed, Some(crop_rect), invalidated))
}

/// Erases pixels inside `mask` to transparent, proportional to soft mask coverage.
pub fn clear_masked(surface: &Surface, mask: &Selection) -> Surface {
    let mut out = surface.clone();
    let pixels = out.pixels_mut();
    for (px, &cov) in pixels.iter_mut().zip(mask.mask().iter()) {
        if cov == 0 || px.a == 0 {
            continue;
        }
        let inv = 255 - u32::from(cov);
        let new_a = ((u32::from(px.a) * inv + 127) / 255) as u8;
        if new_a == 0 {
            *px = Rgba8::TRANSPARENT;
        } else {
            px.a = new_a;
        }
    }
    out
}

/// Fills pixels inside `mask` with `color`, respecting soft mask coverage.
pub fn fill_masked_color(surface: &Surface, mask: &Selection, color: Rgba8) -> Surface {
    if color.a == 0 {
        return clear_masked(surface, mask);
    }
    let mut out = surface.clone();
    let pixels = out.pixels_mut();
    for (px, &cov) in pixels.iter_mut().zip(mask.mask().iter()) {
        if cov == 0 {
            continue;
        }
        *px = blend_over(*px, color, BlendMode::Normal, f32::from(cov) / 255.0);
    }
    out
}

/// Heals/fills pixels inside `mask` using `vpaint_core::content_aware_fill`.
pub fn fill_masked_content_aware(
    surface: &Surface,
    mask: &Selection,
    sample_radius: u32,
    patch_size: u32,
    seed: u64,
) -> Surface {
    let mut out = surface.clone();
    let _ = content_aware_fill(
        &mut out,
        mask,
        ContentFillOptions {
            sample_radius,
            patch_size,
            seed,
            blend: 1.0,
        },
    );
    out
}

/// Lifts the masked region, optionally fills or clears the original hole (unless
/// `keep_original` is true), composites the lifted pixels at `(dx, dy)`, and returns
/// the updated surface along with the translated selection mask.
pub fn move_selection(
    surface: &Surface,
    mask: &Selection,
    dx: i32,
    dy: i32,
    fill_hole: HoleFillMode,
    keep_original: bool,
) -> (Surface, Selection) {
    // 1. Lift masked object into a transparent layer (soft edges preserved).
    let mut lifted = Surface::transparent(surface.width(), surface.height());
    {
        let src_px = surface.pixels();
        let dst_px = lifted.pixels_mut();
        for ((dst, &src), &cov) in dst_px.iter_mut().zip(src_px.iter()).zip(mask.mask().iter()) {
            let a = ((u32::from(src.a) * u32::from(cov) + 127) / 255) as u8;
            if a > 0 {
                *dst = Rgba8::new(src.r, src.g, src.b, a);
            }
        }
    }

    // 2. Prepare base surface (leave original intact if keep_original, else clear/fill hole).
    let mut base = if keep_original {
        surface.clone()
    } else {
        match fill_hole {
            HoleFillMode::Transparent => clear_masked(surface, mask),
            HoleFillMode::Color(c) => fill_masked_color(surface, mask, c),
            HoleFillMode::ContentAware => fill_masked_content_aware(surface, mask, 32, 2, 0),
        }
    };

    // 3. Composite lifted pixels at (dx, dy) and shift active mask by (dx, dy).
    base.blit(&lifted, Point::new(dx, dy), BlendMode::Normal, 1.0);
    let shifted_mask = mask.translate(dx, dy);
    (base, shifted_mask)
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

    #[test]
    fn polygon_magic_wand_and_selection_edits() {
        let mut surf = Surface::new(32, 32, Rgba8::new(20, 40, 60, 255));
        surf.fill_rect(Rect::new(4, 4, 8, 8), Rgba8::RED);
        surf.fill_rect(Rect::new(20, 4, 8, 8), Rgba8::RED);

        // Polygon triangle mask.
        let poly = mask_polygon(
            32,
            32,
            &[Point::new(2, 2), Point::new(14, 2), Point::new(8, 14)],
            0.0,
            false,
        )
        .unwrap();
        assert_eq!(poly.coverage(Point::new(8, 6)), 255);
        assert_eq!(poly.coverage(Point::new(28, 28)), 0);

        // Magic wand contiguous vs global.
        let wand_c = mask_magic_wand(&surf, 6, 6, 8, true, 0.0, false).unwrap();
        assert_eq!(wand_c.coverage(Point::new(6, 6)), 255);
        assert_eq!(wand_c.coverage(Point::new(22, 6)), 0);

        let wand_g = mask_magic_wand(&surf, 6, 6, 8, false, 0.0, false).unwrap();
        assert_eq!(wand_g.coverage(Point::new(6, 6)), 255);
        assert_eq!(wand_g.coverage(Point::new(22, 6)), 255);

        // extract_cutout without and with trim_transparent + padding.
        let (cut_full, crop_none, inv_false) = extract_cutout(&surf, &wand_c, false, 0).unwrap();
        assert!(crop_none.is_none());
        assert!(!inv_false);
        assert_eq!((cut_full.width(), cut_full.height()), (32, 32));
        assert_eq!(cut_full.get(Point::new(6, 6)).unwrap(), Rgba8::RED);
        assert_eq!(cut_full.get(Point::new(0, 0)).unwrap().a, 0);

        let (cut_trim, crop_box, inv_true) = extract_cutout(&surf, &wand_c, true, 2).unwrap();
        assert!(inv_true);
        assert_eq!(
            crop_box,
            Some(CropRect {
                x: 4,
                y: 4,
                width: 8,
                height: 8
            })
        );
        assert_eq!((cut_trim.width(), cut_trim.height()), (12, 12));
        assert_eq!(cut_trim.get(Point::new(0, 0)).unwrap().a, 0);
        assert_eq!(cut_trim.get(Point::new(2, 2)).unwrap(), Rgba8::RED);

        // clear_masked.
        let cleared = clear_masked(&surf, &wand_c);
        assert_eq!(cleared.get(Point::new(6, 6)).unwrap().a, 0);
        assert_eq!(cleared.get(Point::new(22, 6)).unwrap(), Rgba8::RED);

        // fill_masked_color & fill_masked_content_aware.
        let filled_col = fill_masked_color(&surf, &wand_c, Rgba8::GREEN);
        assert_eq!(filled_col.get(Point::new(6, 6)).unwrap(), Rgba8::GREEN);
        assert_eq!(
            filled_col.get(Point::new(0, 0)).unwrap(),
            Rgba8::new(20, 40, 60, 255)
        );

        let healed = fill_masked_content_aware(&surf, &wand_c, 12, 2, 0);
        assert_ne!(healed.get(Point::new(6, 6)).unwrap(), Rgba8::RED);

        // move_selection (cut + shift mask).
        let (moved, shifted_mask) =
            move_selection(&surf, &wand_c, 0, 12, HoleFillMode::Transparent, false);
        assert_eq!(moved.get(Point::new(6, 6)).unwrap().a, 0);
        assert_eq!(moved.get(Point::new(6, 18)).unwrap(), Rgba8::RED);
        assert_eq!(shifted_mask.coverage(Point::new(6, 6)), 0);
        assert_eq!(shifted_mask.coverage(Point::new(6, 18)), 255);

        // move_selection with keep_original=true (duplicate).
        let (duped, _) = move_selection(&surf, &wand_c, 0, 12, HoleFillMode::Transparent, true);
        assert_eq!(duped.get(Point::new(6, 6)).unwrap(), Rgba8::RED);
        assert_eq!(duped.get(Point::new(6, 18)).unwrap(), Rgba8::RED);
    }
}
