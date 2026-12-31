//! Pure CPU operations the UI needs in addition to the core.
//!
//! Deliberately free of egui/wgpu types so they can be tested without a window
//! and without a GPU. The core crate stays the source of truth for the
//! document; only edits the UI offers as tools live here.

use vpaint_core::{
    BlendMode, Rgba8,
    blend::blend_over,
    brush::BrushSettings,
    geom::{Point, Rect},
    selection::Selection,
    surface::Surface,
};

/// Copies `src` shifted by `(dx, dy)` into a new transparent surface.
///
/// Used by the move tool: always translate from the original state,
/// so repeated back-and-forth moves do not lose pixels.
pub(crate) fn translated_surface(src: &Surface, dx: i32, dy: i32) -> Surface {
    let mut out = Surface::transparent(src.width(), src.height());
    translated_surface_into(src, dx, dy, &mut out);
    out
}

pub(crate) fn alpha_bounds(surface: &Surface) -> Option<Rect> {
    let mut min_x = surface.width();
    let mut min_y = surface.height();
    let mut max_x = 0;
    let mut max_y = 0;
    let mut found = false;
    for (index, pixel) in surface.pixels().iter().enumerate() {
        if pixel.a == 0 {
            continue;
        }
        let x = index as u32 % surface.width();
        let y = index as u32 / surface.width();
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
        found = true;
    }
    found.then(|| {
        Rect::new(
            min_x as i32,
            min_y as i32,
            max_x - min_x + 1,
            max_y - min_y + 1,
        )
    })
}

/// Same translation, reusing an existing surface allocation across drag events.
pub(crate) fn translated_surface_into(src: &Surface, dx: i32, dy: i32, out: &mut Surface) {
    if out.width() != src.width() || out.height() != src.height() {
        *out = Surface::transparent(src.width(), src.height());
    }
    let w = src.width() as i32;
    let h = src.height() as i32;
    if w == 0 || h == 0 {
        out.clear();
        return;
    }

    let ty_start = dy.max(0);
    let ty_end = (h + dy).min(h);
    let tx_start = dx.max(0);
    let tx_end = (w + dx).min(w);
    if ty_end <= ty_start || tx_end <= tx_start {
        out.clear();
        return;
    }

    let src_pixels = src.pixels();
    let dst_pixels = out.pixels_mut();
    let len = (tx_end - tx_start) as usize;
    let sx = (tx_start - dx) as usize;
    for ty in 0..h {
        let row_start = ty as usize * src.width() as usize;
        let dst_row = &mut dst_pixels[row_start..row_start + src.width() as usize];
        if ty < ty_start || ty >= ty_end {
            dst_row.fill(Rgba8::TRANSPARENT);
            continue;
        }
        dst_row[..tx_start as usize].fill(Rgba8::TRANSPARENT);
        let sy = (ty - dy) as usize;
        let src_row = &src_pixels[sy * src.width() as usize + sx..][..len];
        dst_row[tx_start as usize..tx_end as usize].copy_from_slice(src_row);
        dst_row[tx_end as usize..].fill(Rgba8::TRANSPARENT);
    }
}

#[inline]
fn bit_is_set(bits: &[u64], idx: usize) -> bool {
    (bits[idx >> 6] & (1u64 << (idx & 63))) != 0
}

#[inline]
fn bit_set(bits: &mut [u64], idx: usize) {
    bits[idx >> 6] |= 1u64 << (idx & 63);
}

/// Checks whether a pixel still belongs to the fill region (same color as the
/// start point and allowed by the selection).
#[inline]
fn fill_candidate(
    sample_pixels: &[Rgba8],
    width: usize,
    selection: Option<&Selection>,
    seed: Rgba8,
    tolerance: u8,
    visited: &[u64],
    x: i32,
    y: i32,
) -> bool {
    let idx = y as usize * width + x as usize;
    if bit_is_set(visited, idx) {
        return false;
    }
    vpaint_core::recolor_matches(sample_pixels[idx], seed, tolerance)
        && selection.is_none_or(|s| s.coverage(Point::new(x, y)) > 0)
}

/// Simple scanline flood fill (4-neighborhood) on a surface.
///
/// Honors the selection mask. Returns `false` when there was nothing to fill
/// (start point outside, not selected/covered, color already identical).
#[cfg(test)]
pub(crate) fn flood_fill(
    surface: &mut Surface,
    selection: Option<&Selection>,
    start: Point,
    color: Rgba8,
    tolerance: u8,
) -> bool {
    flood_fill_ex(surface, None, selection, start, color, tolerance, true).is_some()
}

fn flood_fill_pixel(base: Rgba8, replacement: Rgba8, cov: u8) -> Rgba8 {
    if replacement.a == 0 {
        if base.a == 0 {
            base
        } else if cov == 255 {
            Rgba8::TRANSPARENT
        } else {
            let new_a = (f32::from(base.a) * (1.0 - f32::from(cov) / 255.0))
                .round()
                .clamp(0.0, 255.0) as u8;
            if new_a == 0 {
                Rgba8::TRANSPARENT
            } else {
                base.with_alpha(new_a)
            }
        }
    } else if cov == 255 {
        replacement
    } else {
        blend_over(base, replacement, BlendMode::Normal, cov as f32 / 255.0)
    }
}

/// Extended flood fill supporting an optional external `sample_surface` (e.g.
/// `doc.composite()` for sample-all-layers line-art fills) and non-contiguous
/// (`contiguous == false`) global color replacement.
///
/// Pixels are matched against `sample_surface.unwrap_or(surface)` while
/// `replacement` is always written to `surface` (honoring `selection`).
/// Returns the tight dirty rectangle of modified pixels, or `None` when
/// nothing changed.
pub(crate) fn flood_fill_ex(
    surface: &mut Surface,
    sample_surface: Option<&Surface>,
    selection: Option<&Selection>,
    start: Point,
    replacement: Rgba8,
    tolerance: u8,
    contiguous: bool,
) -> Option<Rect> {
    let w = surface.width() as i32;
    let h = surface.height() as i32;
    if start.x < 0 || start.y < 0 || start.x >= w || start.y >= h {
        return None;
    }
    if let Some(src) = sample_surface
        && (src.width() != surface.width() || src.height() != surface.height())
    {
        return None;
    }
    let seed = sample_surface.map_or_else(|| surface.get(start), |src| src.get(start))?;
    if sample_surface.is_none() && (seed == replacement || (replacement.a == 0 && seed.a == 0)) {
        return None;
    }
    if selection.is_some_and(|s| s.coverage(start) == 0) {
        return None;
    }

    let surf_w = surface.width() as usize;
    let mut dirty_min_x = i32::MAX;
    let mut dirty_max_x = i32::MIN;
    let mut dirty_min_y = i32::MAX;
    let mut dirty_max_y = i32::MIN;

    if !contiguous {
        let scan = match selection {
            Some(sel) => sel.bounds()?.intersect(surface.bounds())?,
            None => surface.bounds(),
        };
        let sel_same_size = selection
            .filter(|s| s.width() == surface.width() && s.height() == surface.height())
            .map(Selection::mask);
        let sample_slice = sample_surface.map(Surface::pixels);
        let dst_pixels = surface.pixels_mut();
        for y in scan.y..scan.bottom() {
            let row = y as usize * surf_w;
            for x in scan.x..scan.right() {
                let idx = row + x as usize;
                let cov = match (sel_same_size, selection) {
                    (Some(mask), _) => mask[idx],
                    (None, Some(sel)) => sel.coverage(Point::new(x, y)),
                    (None, None) => 255,
                };
                if cov == 0 {
                    continue;
                }
                let px = match sample_slice {
                    Some(src) => src[idx],
                    None => dst_pixels[idx],
                };
                if !vpaint_core::recolor_matches(px, seed, tolerance) {
                    continue;
                }
                let base = dst_pixels[idx];
                let out = flood_fill_pixel(base, replacement, cov);
                if out != base {
                    dst_pixels[idx] = out;
                    dirty_min_x = dirty_min_x.min(x);
                    dirty_max_x = dirty_max_x.max(x);
                    dirty_min_y = dirty_min_y.min(y);
                    dirty_max_y = dirty_max_y.max(y);
                }
            }
        }
        return if dirty_min_x <= dirty_max_x && dirty_min_y <= dirty_max_y {
            Some(Rect::new(
                dirty_min_x,
                dirty_min_y,
                (dirty_max_x - dirty_min_x + 1) as u32,
                (dirty_max_y - dirty_min_y + 1) as u32,
            ))
        } else {
            None
        };
    }

    let len = surface.pixels().len();
    let mut visited = vec![0u64; len.div_ceil(64)];
    let mut stack: Vec<Point> = vec![start];
    while let Some(p) = stack.pop() {
        let (xl, xr) = {
            let sample_pixels = sample_surface.unwrap_or(surface).pixels();
            if !fill_candidate(
                sample_pixels,
                surf_w,
                selection,
                seed,
                tolerance,
                &visited,
                p.x,
                p.y,
            ) {
                continue;
            }
            let mut xl = p.x;
            while xl > 0
                && fill_candidate(
                    sample_pixels,
                    surf_w,
                    selection,
                    seed,
                    tolerance,
                    &visited,
                    xl - 1,
                    p.y,
                )
            {
                xl -= 1;
            }
            let mut xr = p.x;
            while xr + 1 < w
                && fill_candidate(
                    sample_pixels,
                    surf_w,
                    selection,
                    seed,
                    tolerance,
                    &visited,
                    xr + 1,
                    p.y,
                )
            {
                xr += 1;
            }
            (xl, xr)
        };
        {
            let row = p.y as usize * surf_w;
            let dst_pixels = surface.pixels_mut();
            for x in xl..=xr {
                let idx = row + x as usize;
                let cov = selection.map_or(255u8, |s| s.coverage(Point::new(x, p.y)));
                let base = dst_pixels[idx];
                let out = flood_fill_pixel(base, replacement, cov);
                if out != base {
                    dst_pixels[idx] = out;
                    dirty_min_x = dirty_min_x.min(x);
                    dirty_max_x = dirty_max_x.max(x);
                    dirty_min_y = dirty_min_y.min(p.y);
                    dirty_max_y = dirty_max_y.max(p.y);
                }
                bit_set(&mut visited, idx);
            }
        }
        let sample_pixels = sample_surface.unwrap_or(surface).pixels();
        for ny in [p.y - 1, p.y + 1] {
            if ny < 0 || ny >= h {
                continue;
            }
            let mut x = xl;
            while x <= xr {
                if fill_candidate(
                    sample_pixels,
                    surf_w,
                    selection,
                    seed,
                    tolerance,
                    &visited,
                    x,
                    ny,
                ) {
                    stack.push(Point::new(x, ny));
                    x += 1;
                    while x <= xr
                        && fill_candidate(
                            sample_pixels,
                            surf_w,
                            selection,
                            seed,
                            tolerance,
                            &visited,
                            x,
                            ny,
                        )
                    {
                        x += 1;
                    }
                } else {
                    x += 1;
                }
            }
        }
    }
    if dirty_min_x <= dirty_max_x && dirty_min_y <= dirty_max_y {
        Some(Rect::new(
            dirty_min_x,
            dirty_min_y,
            (dirty_max_x - dirty_min_x + 1) as u32,
            (dirty_max_y - dirty_min_y + 1) as u32,
        ))
    } else {
        None
    }
}

/// Forces every pixel in the fill region to `color`.
///
/// Unlike [`flood_fill`], color distance, tolerance and coverage blending are
/// ignored. The region is the selection (every pixel with coverage > 0) when
/// one exists, otherwise the whole surface. The click must still land inside
/// that region. Returns `false` when the start is outside or every target
/// pixel is already `color`.
pub(crate) fn aggressive_fill(
    surface: &mut Surface,
    selection: Option<&Selection>,
    start: Point,
    color: Rgba8,
) -> bool {
    let width = surface.width() as i32;
    let height = surface.height() as i32;
    if start.x < 0 || start.y < 0 || start.x >= width || start.y >= height {
        return false;
    }
    if selection.is_some_and(|mask| mask.coverage(start) == 0) {
        return false;
    }
    let mut changed = false;
    for y in 0..height {
        for x in 0..width {
            let point = Point::new(x, y);
            if selection.is_some_and(|mask| mask.coverage(point) == 0) {
                continue;
            }
            if surface.get(point) == Some(color) {
                continue;
            }
            if surface.set(point, color) {
                changed = true;
            }
        }
    }
    changed
}

/// Clears surface pixels (alpha to 0), optionally only inside the selection.
///
/// Returns `false` when nothing changed (for example already empty).
pub(crate) fn clear_surface(surface: &mut Surface, selection: Option<&Selection>) -> bool {
    match selection {
        None => {
            let changed = surface.pixels().iter().any(|p| *p != Rgba8::TRANSPARENT);
            if changed {
                surface.fill(Rgba8::TRANSPARENT);
            }
            changed
        }
        Some(sel) if sel.is_empty() => false,
        Some(sel) => {
            let w = surface.width() as i32;
            let h = surface.height() as i32;
            let mut changed = false;
            for y in 0..h {
                for x in 0..w {
                    let pt = Point::new(x, y);
                    let cov = sel.coverage(pt);
                    if cov == 0 {
                        continue;
                    }
                    let Some(i) = surface.index(pt) else {
                        continue;
                    };
                    let px = &mut surface.pixels_mut()[i];
                    let new_a = (px.a as f32 * (1.0 - cov as f32 / 255.0)).round() as u8;
                    if new_a != px.a {
                        px.a = new_a;
                        changed = true;
                    }
                }
            }
            changed
        }
    }
}

// ---------------------------------------------------------------- Zoom-Mathe

/// Zooms around an anchor point (screen coordinates) and returns the new zoom
/// and offset. `offset` is the screen position of the document origin relative
/// to the top-left corner of the canvas.
pub(crate) fn zoom_at_math(
    zoom: f32,
    offset: (f32, f32),
    pointer: (f32, f32),
    rect_min: (f32, f32),
    factor: f32,
    min_zoom: f32,
    max_zoom: f32,
) -> (f32, (f32, f32)) {
    if !factor.is_finite() || factor <= 0.0 || zoom <= 0.0 {
        return (zoom, offset);
    }
    let new_zoom = (zoom * factor).clamp(min_zoom, max_zoom);
    if (new_zoom - zoom).abs() < f32::EPSILON {
        return (new_zoom, offset);
    }
    let origin = (rect_min.0 + offset.0, rect_min.1 + offset.1);
    let doc_x = (pointer.0 - origin.0) / zoom;
    let doc_y = (pointer.1 - origin.1) / zoom;
    let new_offset = (
        pointer.0 - rect_min.0 - doc_x * new_zoom,
        pointer.1 - rect_min.1 - doc_y * new_zoom,
    );
    (new_zoom, new_offset)
}

/// How long a single mouse-wheel tick waits before panning.
/// A second event in this window is a trackpad stream and zooms.
pub(crate) const TRACKPAD_HOLD_SECS: f64 = 0.05;
const POINT_ZOOM_SPEED: f32 = 1.0 / 200.0;
const LINE_NOTCH_ZOOM_SPEED: f32 = 8.0 / 200.0;
const LINE_PAN_SPEED: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScrollStep {
    pub zoom: Option<f32>,
    pub pan: Option<(f32, f32)>,
    pub hold: Option<(f64, (f32, f32))>,
}

fn finite_factor(raw: f32) -> f32 {
    if raw.is_finite() {
        raw.clamp(0.25, 4.0)
    } else {
        1.0
    }
}

fn is_mouse_notch(line: (f32, f32)) -> bool {
    let one = |v: f32| (v.abs() - 1.0).abs() < 0.05;
    (line.0.abs() < 0.05 && one(line.1)) || (line.1.abs() < 0.05 && one(line.0))
}

fn add_pan(pan: &mut Option<(f32, f32)>, x: f32, y: f32) {
    if x == 0.0 && y == 0.0 {
        return;
    }
    let (px, py) = pan.unwrap_or((0.0, 0.0));
    *pan = Some((px + x, py + y));
}

fn zoom_from_vertical(
    point_y: f32,
    notch_y: f32,
    pixel_line_y: f32,
    pinch: Option<f32>,
) -> Option<f32> {
    let mut factor = pinch.unwrap_or(1.0);
    if point_y != 0.0 || pixel_line_y != 0.0 {
        factor *= (POINT_ZOOM_SPEED * (point_y + pixel_line_y * LINE_PAN_SPEED)).exp();
    }
    if notch_y != 0.0 {
        factor *= (LINE_NOTCH_ZOOM_SPEED * notch_y).exp();
    }
    if (factor - 1.0).abs() > 0.001 {
        Some(finite_factor(factor))
    } else {
        None
    }
}

/// Vertical two-finger scroll zooms; horizontal scroll pans the surface.
/// A single mouse-wheel tick waits and pans if no stream follows.
pub(crate) fn step_scroll(
    now: f64,
    hold: Option<(f64, (f32, f32))>,
    zoom_delta: f32,
    point: (f32, f32),
    line: (f32, f32),
) -> ScrollStep {
    let mut pan = None;
    let mut hold = hold;
    if let Some((since, pending)) = hold {
        if now - since >= TRACKPAD_HOLD_SECS {
            add_pan(
                &mut pan,
                pending.0 * LINE_PAN_SPEED,
                pending.1 * LINE_PAN_SPEED,
            );
            hold = None;
        }
    }

    let pinch = zoom_delta.is_finite() && (zoom_delta - 1.0).abs() > 0.001;
    let (px, py) = if point.0.is_finite() && point.1.is_finite() {
        (point.0, point.1)
    } else {
        (0.0, 0.0)
    };
    let line = if line.0.is_finite() && line.1.is_finite() {
        line
    } else {
        (0.0, 0.0)
    };
    let line_ok = line.0 != 0.0 || line.1 != 0.0;
    add_pan(&mut pan, px, 0.0);

    if line_ok && is_mouse_notch(line) && py == 0.0 && !pinch {
        if let Some((_, pending)) = hold {
            let combined = (pending.0 + line.0, pending.1 + line.1);
            add_pan(&mut pan, combined.0 * LINE_PAN_SPEED, 0.0);
            let zoom = if combined.1.abs() >= combined.0.abs() && combined.1 != 0.0 {
                zoom_from_vertical(0.0, combined.1, 0.0, None)
            } else {
                None
            };
            return ScrollStep {
                zoom,
                pan,
                hold: None,
            };
        }
        return ScrollStep {
            zoom: None,
            pan,
            hold: Some((now, line)),
        };
    }

    let (mut notch_y, pixel_line_y) = if line_ok {
        add_pan(&mut pan, line.0 * LINE_PAN_SPEED, 0.0);
        if line.1 == 0.0 {
            (0.0, 0.0)
        } else if line.1.abs() >= 0.95 {
            (line.1, 0.0)
        } else {
            (0.0, line.1)
        }
    } else {
        (0.0, 0.0)
    };
    if let Some((_, pending)) = hold {
        if pending.0.abs() > pending.1.abs() {
            add_pan(&mut pan, pending.0 * LINE_PAN_SPEED, 0.0);
        } else {
            notch_y += pending.1;
        }
    }
    ScrollStep {
        zoom: zoom_from_vertical(py, notch_y, pixel_line_y, pinch.then_some(zoom_delta)),
        pan,
        hold: None,
    }
}

/// Screen position -> document pixel (rounded down).
pub(crate) fn screen_to_doc_math(
    pos: (f32, f32),
    rect_min: (f32, f32),
    offset: (f32, f32),
    zoom: f32,
) -> (i32, i32) {
    let zoom = zoom.max(f32::EPSILON);
    (
        ((pos.0 - rect_min.0 - offset.0) / zoom).floor() as i32,
        ((pos.1 - rect_min.1 - offset.1) / zoom).floor() as i32,
    )
}

/// Document pixel -> screen position.
pub(crate) fn doc_to_screen_math(
    p: (f32, f32),
    rect_min: (f32, f32),
    offset: (f32, f32),
    zoom: f32,
) -> (f32, f32) {
    (
        rect_min.0 + offset.0 + p.0 * zoom,
        rect_min.1 + offset.1 + p.1 * zoom,
    )
}

// ------------------------------------------------- Moving selected pixels

/// Result of a selection lift for moving selected pixels.
#[derive(Clone, Debug)]
pub(crate) struct LiftedSelection {
    /// Only the selected pixels (color, alpha × coverage), bounds-sized.
    pub(crate) floating: Surface,
    /// Base in which the selected pixels are reduced by their coverage.
    pub(crate) cleared: Surface,
    /// Bounding box of the selection at the time of the lift.
    pub(crate) bounds: Rect,
    /// Original selection (moved along during the drag).
    pub(crate) selection: Selection,
}

/// Lifts the selected pixels of the active layer into a floating surface and
/// reduces them in the base by the selection coverage.
///
/// Returns `None` for an empty selection or when the selection does not
/// intersect the surface (normal layer moving stays active then).
pub(crate) fn lift_selection(base: &Surface, selection: &Selection) -> Option<LiftedSelection> {
    let bounds = selection.bounds()?.intersect(base.bounds())?;
    if bounds.is_empty() {
        return None;
    }
    let mut floating = Surface::transparent(bounds.width, bounds.height);
    let mut cleared = base.clone();
    for y in 0..bounds.height {
        for x in 0..bounds.width {
            let point = Point::new(bounds.x + x as i32, bounds.y + y as i32);
            let Some(pixel) = base.get(point) else {
                continue;
            };
            let coverage = u32::from(selection.coverage(point));
            if coverage == 0 {
                continue;
            }
            let lifted_alpha = (u32::from(pixel.a) * coverage / 255) as u8;
            if lifted_alpha > 0 {
                floating.set(
                    Point::new(x as i32, y as i32),
                    pixel.with_alpha(lifted_alpha),
                );
            }
            let rest_alpha = (u32::from(pixel.a) * (255 - coverage) / 255) as u8;
            cleared.set(point, pixel.with_alpha(rest_alpha));
        }
    }
    Some(LiftedSelection {
        floating,
        cleared,
        bounds,
        selection: selection.clone(),
    })
}

/// Composites the cleared base with the floating surface at the drag offset.
#[cfg(test)]
pub(crate) fn compose_lifted(
    cleared: &Surface,
    floating: &Surface,
    bounds: Rect,
    dx: i32,
    dy: i32,
) -> Surface {
    let mut out = cleared.clone();
    let at = Point::new(bounds.x.saturating_add(dx), bounds.y.saturating_add(dy));
    let _ = out.blit(floating, at, BlendMode::Normal, 1.0);
    out
}

/// Surface for the current drag offset; at `(0, 0)` exactly the original.
#[cfg(test)]
pub(crate) fn moved_selection_surface(
    original: &Surface,
    lifted: &LiftedSelection,
    dx: i32,
    dy: i32,
) -> Surface {
    if dx == 0 && dy == 0 {
        original.clone()
    } else {
        compose_lifted(&lifted.cleared, &lifted.floating, lifted.bounds, dx, dy)
    }
}

pub(crate) fn moved_selection_surface_into(
    original: &Surface,
    lifted: &LiftedSelection,
    dx: i32,
    dy: i32,
    out: &mut Surface,
) {
    out.pixels_mut().copy_from_slice(original.pixels());
    if dx != 0 || dy != 0 {
        out.pixels_mut().copy_from_slice(lifted.cleared.pixels());
        let at = Point::new(
            lifted.bounds.x.saturating_add(dx),
            lifted.bounds.y.saturating_add(dy),
        );
        let _ = out.blit(&lifted.floating, at, BlendMode::Normal, 1.0);
    }
}

/// Shifts a selection mask by `(dx, dy)`; outside the canvas it is
/// abgeschnitten (Coverage 0).
pub(crate) fn translated_selection(selection: &Selection, dx: i32, dy: i32) -> Selection {
    let width = selection.width();
    let height = selection.height();
    if width == 0 || height == 0 {
        return Selection::empty(width, height);
    }
    let mut mask = vec![0u8; width as usize * height as usize];
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let source = Point::new(x - dx, y - dy);
            if source.x < 0 || source.y < 0 || source.x >= width as i32 || source.y >= height as i32
            {
                continue;
            }
            mask[(y as u32 * width + x as u32) as usize] = selection.coverage(source);
        }
    }
    Selection::from_mask(width, height, mask).unwrap_or_else(|| Selection::empty(width, height))
}

pub(crate) fn document_contains_point(point: Point, width: u32, height: u32) -> bool {
    point.x >= 0 && point.y >= 0 && (point.x as u32) < width && (point.y as u32) < height
}

pub(crate) fn clamp_point_to_document(point: Point, width: u32, height: u32) -> Point {
    if width == 0 || height == 0 {
        return Point::ZERO;
    }
    Point::new(
        point.x.clamp(0, width as i32 - 1),
        point.y.clamp(0, height as i32 - 1),
    )
}

/// Distance in the chosen unit and angle clockwise from +X.
pub(crate) fn measure_line(
    start: Point,
    end: Point,
    dpi_x: f32,
    unit: crate::settings::MeasureUnit,
) -> (f32, f32) {
    let dx = (end.x - start.x) as f32;
    let dy = (end.y - start.y) as f32;
    let pixels = dx.hypot(dy);
    let distance = match unit {
        crate::settings::MeasureUnit::Pixels => pixels,
        crate::settings::MeasureUnit::Centimeters => pixels / dpi_x.max(1.0) * 2.54,
    };
    (distance, dy.atan2(dx).to_degrees())
}

pub(crate) fn snap_measurement_angle(start: Point, end: Point, degrees: f32) -> Point {
    if degrees <= 0.0 || !degrees.is_finite() {
        return end;
    }
    let dx = (end.x - start.x) as f32;
    let dy = (end.y - start.y) as f32;
    let distance = dx.hypot(dy);
    let angle = dy.atan2(dx);
    let step = degrees.to_radians();
    let snapped = (angle / step).round() * step;
    Point::new(
        (start.x as f32 + snapped.cos() * distance).round() as i32,
        (start.y as f32 + snapped.sin() * distance).round() as i32,
    )
}

pub(crate) fn snap_point_to_guides(point: Point, guides: &[crate::app::Guide], zoom: f32) -> Point {
    if !zoom.is_finite() || zoom <= 0.0 {
        return point;
    }
    let threshold = (6.0 / zoom).max(0.5);
    let mut result = point;
    let mut best = threshold;
    for guide in guides {
        let distance = if guide.vertical {
            (point.x as f32 - guide.position).abs()
        } else {
            (point.y as f32 - guide.position).abs()
        };
        if distance <= best {
            best = distance;
            if guide.vertical {
                result.x = guide.position.round() as i32;
            } else {
                result.y = guide.position.round() as i32;
            }
        }
    }
    result
}

/// Reference fast hand-sweep speed in screen pixels per second (`1.0` normalized speed).
pub(crate) const MAX_DYNAMIC_SPEED_SCREEN_PX_PER_SEC: f32 = 1600.0;

const SPEED_HISTORY_LEN: usize = 8;

/// FPS- and zoom-independent per-stroke pointer speed tracker using an 80 ms
/// sliding-window velocity estimator (`window_arc_length / window_dt`) and an
/// asymmetric exponential moving average (fast attack when accelerating, slow
/// release when decelerating) so touchpad bursts, frame hitches, and end-of-line
/// deceleration never pop round balls into strokes.
#[derive(Clone, Debug)]
pub(crate) struct StrokeSpeedTracker {
    last_raw_doc: Point,
    last_time: std::time::Instant,
    smoothed_speed: f32,
    pub(crate) last_radius: f32,
    /// Fixed-size ring buffer of recent `(doc_pos, timestamp)` samples.
    history: [(Point, std::time::Instant); SPEED_HISTORY_LEN],
    history_head: usize,
    history_count: usize,
}

impl Default for StrokeSpeedTracker {
    fn default() -> Self {
        let now = std::time::Instant::now();
        Self {
            last_raw_doc: Point::ZERO,
            last_time: now,
            smoothed_speed: 0.0,
            last_radius: 1.0,
            history: [(Point::ZERO, now); SPEED_HISTORY_LEN],
            history_head: 0,
            history_count: 0,
        }
    }
}

impl StrokeSpeedTracker {
    pub(crate) fn reset(&mut self, start_doc: Point, initial_radius: f32, now: std::time::Instant) {
        self.last_raw_doc = start_doc;
        self.last_time = now;
        self.smoothed_speed = 0.0;
        self.last_radius = initial_radius.max(0.5);
        self.history = [(start_doc, now); SPEED_HISTORY_LEN];
        self.history_head = 0;
        self.history_count = 1;
    }

    /// Samples a raw (pre-stabilizer) pointer move in document pixels and
    /// returns the smoothed normalized speed in `[0.0, 1.0]`.
    pub(crate) fn sample_move(
        &mut self,
        raw_doc: Point,
        zoom: f32,
        now: std::time::Instant,
    ) -> f32 {
        let step_dt = now
            .saturating_duration_since(self.last_time)
            .as_secs_f32()
            .clamp(0.002, 0.25);

        // Push current sample into ring buffer.
        self.history_head = (self.history_head + 1) % SPEED_HISTORY_LEN;
        self.history[self.history_head] = (raw_doc, now);
        self.history_count = (self.history_count + 1).min(SPEED_HISTORY_LEN);

        // Compute arc-length velocity over up to ~80 ms of history so 1-frame
        // OS packet bursts / skipped frames cannot cause wild speed drops.
        let mut total_doc_dist = 0.0_f32;
        let mut oldest_time = now;
        let mut cur_idx = self.history_head;
        for _ in 1..self.history_count {
            let prev_idx = (cur_idx + SPEED_HISTORY_LEN - 1) % SPEED_HISTORY_LEN;
            let (p_cur, _) = self.history[cur_idx];
            let (p_prev, t_prev) = self.history[prev_idx];
            let seg = ((p_cur.x - p_prev.x) as f32).hypot((p_cur.y - p_prev.y) as f32);
            let span = now.saturating_duration_since(t_prev).as_secs_f32();
            if total_doc_dist > 0.0 && span > 0.085 {
                break;
            }
            total_doc_dist += seg;
            oldest_time = t_prev;
            cur_idx = prev_idx;
        }
        let window_dt = now
            .saturating_duration_since(oldest_time)
            .as_secs_f32()
            .clamp(0.002, 0.25);
        let screen_dist = total_doc_dist * zoom.clamp(0.05, 64.0);
        let raw_speed = (screen_dist / window_dt) / MAX_DYNAMIC_SPEED_SCREEN_PX_PER_SEC;
        let norm_speed = raw_speed.clamp(0.0, 1.0);

        // Asymmetric EMA: snappy thinning when speeding up (`tau = 55 ms`),
        // calm smooth recovery when slowing down (`tau = 200 ms`) so brief
        // hesitations and end-of-stroke deceleration never pop a round ball.
        let ema_dt = step_dt.min(0.05);
        let tau = if norm_speed >= self.smoothed_speed {
            0.055_f32
        } else {
            0.200_f32
        };
        let alpha = 1.0 - (-ema_dt / tau).exp();
        self.smoothed_speed = (self.smoothed_speed + (norm_speed - self.smoothed_speed) * alpha)
            .clamp(0.0, 1.0);
        self.last_raw_doc = raw_doc;
        self.last_time = now;
        self.smoothed_speed
    }

    /// Gently decays smoothed speed toward `0.0` during stationary airbrush
    /// spray ticks so radius ramps smoothly instead of popping to 100% on one tick.
    pub(crate) fn sample_airbrush_decay(&mut self, now: std::time::Instant) -> f32 {
        let dt = now
            .saturating_duration_since(self.last_time)
            .as_secs_f32()
            .clamp(0.002, 0.25);
        let decay = (-dt / 0.16_f32).exp();
        self.smoothed_speed = (self.smoothed_speed * decay).clamp(0.0, 1.0);
        self.last_time = now;
        self.smoothed_speed
    }

    pub(crate) fn smoothed_speed(&self) -> f32 {
        self.smoothed_speed
    }

    pub(crate) fn last_raw_doc(&self) -> Point {
        self.last_raw_doc
    }
}

pub(crate) fn dynamic_brush_settings_for_speed(
    settings: &BrushSettings,
    v2: &vpaint_core::BrushEngineV2Options,
    normalized_speed: f32,
) -> BrushSettings {
    let mut result = settings.sanitized();
    let speed = if normalized_speed.is_finite() {
        normalized_speed.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let slowness = 1.0 - speed;
    if result.dynamics_size {
        result.radius = (result.radius * v2.size_curve.evaluate(slowness)).max(0.5);
    }
    if result.dynamics_opacity {
        result.opacity = (result.opacity * v2.opacity_curve.evaluate(slowness)).clamp(0.01, 1.0);
    }
    result
}

pub(crate) fn dynamic_brush_settings(
    settings: &BrushSettings,
    from: Point,
    to: Point,
) -> BrushSettings {
    dynamic_brush_settings_with_curves(
        settings,
        &vpaint_core::BrushEngineV2Options::default(),
        from,
        to,
    )
}

pub(crate) fn dynamic_brush_settings_with_curves(
    settings: &BrushSettings,
    v2: &vpaint_core::BrushEngineV2Options,
    from: Point,
    to: Point,
) -> BrushSettings {
    // Radius-independent fallback assuming a nominal 60 Hz frame (~16.7 ms) at 100% zoom:
    // 1600 px/s * (1/60 s) ~= 26.7 px/frame.
    let distance = ((to.x - from.x) as f32).hypot((to.y - from.y) as f32);
    let speed = (distance / (MAX_DYNAMIC_SPEED_SCREEN_PX_PER_SEC / 60.0)).clamp(0.0, 1.0);
    dynamic_brush_settings_for_speed(settings, v2, speed)
}

pub(crate) use vpaint_ai::colorize::split_external_command;

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::geom::Rect;

    #[test]
    fn guides_measure_distance_angle_units_and_snap() {
        let (distance, angle) = crate::ops::measure_line(
            Point::ZERO,
            Point::new(3, 4),
            127.0,
            crate::settings::MeasureUnit::Pixels,
        );
        assert_eq!(distance, 5.0);
        assert!((angle - 53.13).abs() < 0.01);
        let (centimeters, _) = crate::ops::measure_line(
            Point::ZERO,
            Point::new(127, 0),
            127.0,
            crate::settings::MeasureUnit::Centimeters,
        );
        assert!((centimeters - 2.54).abs() < 1e-5);
        let snapped = snap_measurement_angle(Point::ZERO, Point::new(10, 1), 45.0);
        assert_eq!(snapped, Point::new(10, 0));
        let guides = [crate::app::Guide {
            vertical: true,
            position: 10.0,
        }];
        assert_eq!(
            snap_point_to_guides(Point::new(8, 3), &guides, 1.0),
            Point::new(10, 3)
        );
        assert_eq!(
            snap_point_to_guides(Point::new(2, 3), &guides, 1.0),
            Point::new(2, 3)
        );
    }

    #[test]
    fn document_point_acceptance_and_clamping_cover_all_edges() {
        assert!(document_contains_point(Point::ZERO, 4, 3));
        assert!(document_contains_point(Point::new(3, 2), 4, 3));
        for point in [
            Point::new(-1, 0),
            Point::new(0, -1),
            Point::new(4, 0),
            Point::new(0, 3),
        ] {
            assert!(!document_contains_point(point, 4, 3));
        }
        assert_eq!(
            clamp_point_to_document(Point::new(-5, 9), 4, 3),
            Point::new(0, 2)
        );
        assert_eq!(
            clamp_point_to_document(Point::new(9, -5), 4, 3),
            Point::new(3, 0)
        );
        assert_eq!(clamp_point_to_document(Point::new(9, 9), 0, 0), Point::ZERO);
    }

    #[test]
    fn brush_airbrush_and_velocity_dynamics_change_real_settings() {
        let mut brush = BrushSettings::default();
        brush.airbrush = true;
        brush.dynamics_size = true;
        brush.dynamics_opacity = true;
        let slow = dynamic_brush_settings(&brush, Point::ZERO, Point::ZERO);
        let fast = dynamic_brush_settings(&brush, Point::ZERO, Point::new(100, 0));
        assert!(slow.airbrush);
        assert!((slow.spacing - brush.spacing).abs() < 1e-6);
        assert!(fast.radius < slow.radius);
        assert!(fast.opacity < slow.opacity);
        assert_eq!(split_external_command("blur 2"), vec!["blur", "2"]);
        assert_eq!(
            split_external_command("cmd \"two words\""),
            vec!["cmd", "two words"]
        );
    }

    #[test]
    fn stroke_speed_tracker_is_fps_zoom_and_radius_independent_with_smooth_decay() {
        let t0 = std::time::Instant::now();

        // 1. FPS independence: 1000 screen-px/s over 64 ms at 60 Hz (4x 16ms, 16px)
        // vs 240 Hz (16x 4ms, 4px) must converge to the same smoothed speed.
        let mut t60 = StrokeSpeedTracker::default();
        t60.reset(Point::ZERO, 10.0, t0);
        for step in 1..=4 {
            t60.sample_move(
                Point::new(step * 16, 0),
                1.0,
                t0 + std::time::Duration::from_millis(step as u64 * 16),
            );
        }
        let mut t240 = StrokeSpeedTracker::default();
        t240.reset(Point::ZERO, 10.0, t0);
        for step in 1..=16 {
            t240.sample_move(
                Point::new(step * 4, 0),
                1.0,
                t0 + std::time::Duration::from_millis(step as u64 * 4),
            );
        }
        assert!(
            (t60.smoothed_speed() - t240.smoothed_speed()).abs() < 0.03,
            "60 Hz ({}) and 240 Hz ({}) should match for same hand speed",
            t60.smoothed_speed(),
            t240.smoothed_speed()
        );

        // 2. Zoom independence: 4 doc-px at 400% zoom == 16 doc-px at 100% zoom.
        let mut tz1 = StrokeSpeedTracker::default();
        tz1.reset(Point::ZERO, 10.0, t0);
        let s_z1 = tz1.sample_move(
            Point::new(16, 0),
            1.0,
            t0 + std::time::Duration::from_millis(16),
        );
        let mut tz4 = StrokeSpeedTracker::default();
        tz4.reset(Point::ZERO, 10.0, t0);
        let s_z4 = tz4.sample_move(
            Point::new(4, 0),
            4.0,
            t0 + std::time::Duration::from_millis(16),
        );
        assert!(
            (s_z1 - s_z4).abs() < 1e-4,
            "zoom 100% ({s_z1}) and 400% ({s_z4}) must yield identical normalized speed"
        );

        // 3. Radius independence: small (2 px) and large (120 px) brush scale by the exact same ratio.
        let v2 = vpaint_core::BrushEngineV2Options::default();
        let small = BrushSettings {
            radius: 2.0,
            dynamics_size: true,
            ..BrushSettings::default()
        };
        let large = BrushSettings {
            radius: 120.0,
            dynamics_size: true,
            ..BrushSettings::default()
        };
        let r_small = dynamic_brush_settings_for_speed(&small, &v2, 0.5).radius / small.radius;
        let r_large = dynamic_brush_settings_for_speed(&large, &v2, 0.5).radius / large.radius;
        assert!(
            (r_small - r_large).abs() < 1e-4,
            "small ({r_small}) and large ({r_large}) brush must scale identically at same speed"
        );

        // 4. Smooth airbrush decay: after 45ms stationary tick, speed decays smoothly (not instant 0).
        let before_decay = t60.smoothed_speed();
        let after_decay =
            t60.sample_airbrush_decay(t0 + std::time::Duration::from_millis(64 + 45));
        assert!(
            after_decay < before_decay && after_decay > before_decay * 0.5,
            "airbrush decay should ramp smoothly: {before_decay} -> {after_decay}"
        );
    }

    #[test]
    fn translate_moves_pixels_without_changing_them() {
        let mut src = Surface::transparent(5, 4);
        src.set(Point::new(0, 0), Rgba8::opaque(1, 2, 3));
        src.set(Point::new(3, 2), Rgba8::opaque(4, 5, 6));

        let moved = translated_surface(&src, 1, 1);
        assert_eq!(moved.get(Point::new(1, 1)), Some(Rgba8::opaque(1, 2, 3)));
        assert_eq!(moved.get(Point::new(4, 3)), Some(Rgba8::opaque(4, 5, 6)));
        assert_eq!(moved.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));

        let back = translated_surface(&moved, -1, -1);
        assert_eq!(back.get(Point::new(0, 0)), Some(Rgba8::opaque(1, 2, 3)));
        assert_eq!(back.get(Point::new(3, 2)), Some(Rgba8::opaque(4, 5, 6)));

        // Out-of-bounds pixels are clipped away.
        let clipped = translated_surface(&src, 2, 0);
        assert_eq!(clipped.get(Point::new(2, 0)), Some(Rgba8::opaque(1, 2, 3)));
        assert_eq!(clipped.get(Point::new(4, 2)), Some(Rgba8::TRANSPARENT));
    }

    #[test]
    fn flood_fill_fills_connected_region_only() {
        let mut s = Surface::new(5, 5, Rgba8::WHITE);
        // Vertical barrier splits the surface.
        for y in 0..5 {
            s.set(Point::new(2, y), Rgba8::BLACK);
        }
        assert!(flood_fill(
            &mut s,
            None,
            Point::new(0, 0),
            Rgba8::opaque(255, 0, 0),
            0
        ));
        assert_eq!(s.get(Point::new(0, 0)), Some(Rgba8::opaque(255, 0, 0)));
        assert_eq!(s.get(Point::new(1, 4)), Some(Rgba8::opaque(255, 0, 0)));
        assert_eq!(s.get(Point::new(2, 0)), Some(Rgba8::BLACK));
        assert_eq!(s.get(Point::new(3, 0)), Some(Rgba8::WHITE));

        // Clicking the already filled area again is a no-op.
        assert!(!flood_fill(
            &mut s,
            None,
            Point::new(0, 0),
            Rgba8::opaque(255, 0, 0),
            0
        ));
        // Clicking the barrier fills only the barrier.
        assert!(flood_fill(
            &mut s,
            None,
            Point::new(2, 0),
            Rgba8::opaque(0, 255, 0),
            0
        ));
        assert_eq!(s.get(Point::new(2, 4)), Some(Rgba8::opaque(0, 255, 0)));
        assert_eq!(s.get(Point::new(3, 0)), Some(Rgba8::WHITE));
    }

    #[test]
    fn flood_fill_respects_selection_mask() {
        let mut s = Surface::new(4, 4, Rgba8::WHITE);
        let sel = Selection::rectangle(4, 4, Rect::new(0, 0, 2, 4));
        assert!(flood_fill(
            &mut s,
            Some(&sel),
            Point::new(0, 0),
            Rgba8::BLACK,
            0
        ));
        assert_eq!(s.get(Point::new(1, 3)), Some(Rgba8::BLACK));
        assert_eq!(s.get(Point::new(2, 0)), Some(Rgba8::WHITE));

        // Start outside the selection does nothing.
        assert!(!flood_fill(
            &mut s,
            Some(&sel),
            Point::new(3, 0),
            Rgba8::BLACK,
            0
        ));
    }

    #[test]
    fn aggressive_fill_forces_the_region_and_ignores_tolerance_and_blending() {
        let mut varied = Surface::from_pixels(
            3,
            2,
            vec![
                Rgba8::new(10, 20, 30, 255),
                Rgba8::new(200, 10, 10, 128),
                Rgba8::new(1, 2, 3, 40),
                Rgba8::WHITE,
                Rgba8::new(9, 9, 9, 9),
                Rgba8::BLACK,
            ],
        )
        .unwrap();
        let color = Rgba8::new(4, 5, 6, 7);
        assert!(aggressive_fill(&mut varied, None, Point::new(1, 1), color));
        assert!(varied.pixels().iter().all(|pixel| *pixel == color));
        assert!(!aggressive_fill(&mut varied, None, Point::ZERO, color));

        let mut masked = Surface::new(3, 2, Rgba8::new(11, 22, 33, 255));
        let mut selection = Selection::empty(3, 2);
        selection.set_coverage(Point::new(0, 0), 255);
        selection.set_coverage(Point::new(1, 0), 12);
        selection.set_coverage(Point::new(2, 1), 200);
        assert!(!aggressive_fill(
            &mut masked,
            Some(&selection),
            Point::new(2, 0),
            color
        ));
        assert!(aggressive_fill(
            &mut masked,
            Some(&selection),
            Point::new(1, 0),
            color
        ));
        assert_eq!(masked.get(Point::new(0, 0)), Some(color));
        assert_eq!(masked.get(Point::new(1, 0)), Some(color));
        assert_eq!(masked.get(Point::new(2, 1)), Some(color));
        assert_eq!(
            masked.get(Point::new(2, 0)),
            Some(Rgba8::new(11, 22, 33, 255))
        );
        assert_eq!(
            masked.get(Point::new(0, 1)),
            Some(Rgba8::new(11, 22, 33, 255))
        );
    }

    #[test]
    fn clear_surface_respects_selection() {
        let mut s = Surface::new(4, 2, Rgba8::WHITE);
        let sel = Selection::rectangle(4, 2, Rect::new(1, 0, 2, 2));
        assert!(clear_surface(&mut s, Some(&sel)));
        assert_eq!(s.get(Point::new(0, 0)).unwrap().a, 255);
        assert_eq!(s.get(Point::new(1, 0)).unwrap().a, 0);
        assert_eq!(s.get(Point::new(2, 1)).unwrap().a, 0);
        assert_eq!(s.get(Point::new(3, 1)).unwrap().a, 255);

        let mut empty = Surface::transparent(2, 2);
        assert!(!clear_surface(&mut empty, None));
        assert!(clear_surface(&mut s, None));
        assert_eq!(s.get(Point::new(0, 0)).unwrap().a, 0);
    }

    #[test]
    fn flood_fill_tolerance_rgba_boundaries_and_visited_are_exact() {
        let seed = Rgba8::new(100, 100, 100, 100);
        let target = Rgba8::new(105, 105, 105, 105);
        let mut s = Surface::from_pixels(
            4,
            1,
            vec![
                seed,
                Rgba8::new(109, 109, 109, 110),
                Rgba8::new(111, 100, 100, 100),
                seed,
            ],
        )
        .unwrap();
        assert!(flood_fill(&mut s, None, Point::new(0, 0), target, 10));
        assert_eq!(s.pixels()[0], target);
        assert_eq!(s.pixels()[1], target);
        assert_eq!(s.pixels()[2], Rgba8::new(111, 100, 100, 100));
        assert_eq!(s.pixels()[3], seed);
        assert!(!flood_fill(&mut s, None, Point::new(0, 0), target, 10));

        let mut exact =
            Surface::from_pixels(2, 1, vec![seed, Rgba8::new(101, 100, 100, 100)]).unwrap();
        assert!(flood_fill(
            &mut exact,
            None,
            Point::new(0, 0),
            Rgba8::RED,
            0
        ));
        assert_eq!(exact.pixels()[0], Rgba8::RED);
        assert_eq!(exact.pixels()[1], Rgba8::new(101, 100, 100, 100));

        let mut selected = Surface::new(3, 1, seed);
        let selection = Selection::rectangle(3, 1, Rect::new(0, 0, 2, 1));
        assert!(flood_fill(
            &mut selected,
            Some(&selection),
            Point::new(0, 0),
            target,
            20
        ));
        assert_eq!(selected.pixels()[0], target);
        assert_eq!(selected.pixels()[1], target);
        assert_eq!(selected.pixels()[2], seed);
    }

    #[test]
    fn zoom_keeps_pointer_anchor() {
        let rect_min = (10.0, 20.0);
        let offset = (100.0, 50.0);
        let pointer = (400.0, 300.0);
        let (z0, _) = (1.0_f32, offset);
        let before = screen_to_doc_math(pointer, rect_min, offset, z0);
        let (z1, offset1) = zoom_at_math(z0, offset, pointer, rect_min, 2.0, 0.05, 32.0);
        assert!((z1 - 2.0).abs() < 1e-6);
        let after = screen_to_doc_math(pointer, rect_min, offset1, z1);
        assert_eq!(before, after);
    }

    #[test]
    fn trackpad_point_scroll_zooms_immediately() {
        let step = step_scroll(1.0, None, 1.0, (0.0, 40.0), (0.0, 0.0));
        let zoom = step.zoom.expect("point scroll zooms");
        assert!(zoom > 1.0);
        assert!(step.pan.is_none());
        assert!(step.hold.is_none());
    }

    #[test]
    fn trackpad_second_notch_zooms_instead_of_panning() {
        let first = step_scroll(1.0, None, 1.0, (0.0, 0.0), (0.0, -1.0));
        assert!(first.zoom.is_none());
        assert!(first.hold.is_some());
        let second = step_scroll(1.02, first.hold, 1.0, (0.0, 0.0), (0.0, -1.0));
        assert!(second.zoom.is_some());
        assert!(second.pan.is_none());
        assert!(second.hold.is_none());
    }

    #[test]
    fn lone_mouse_notch_pans_after_the_hold() {
        let first = step_scroll(1.0, None, 1.0, (0.0, 0.0), (0.0, -1.0));
        let later = step_scroll(
            1.0 + TRACKPAD_HOLD_SECS,
            first.hold,
            1.0,
            (0.0, 0.0),
            (0.0, 0.0),
        );
        assert!(later.zoom.is_none());
        assert_eq!(later.pan, Some((0.0, -40.0)));
        assert!(later.hold.is_none());
    }

    #[test]
    fn fractional_line_scroll_is_a_trackpad_zoom() {
        let step = step_scroll(1.0, None, 1.0, (0.0, 0.0), (0.0, -0.4));
        assert!(step.zoom.is_some());
        assert!(step.pan.is_none());
        assert!(step.hold.is_none());
    }

    #[test]
    fn batched_trackpad_notches_zoom_without_waiting() {
        let step = step_scroll(1.0, None, 1.0, (0.0, 0.0), (0.0, -3.0));
        assert!(step.zoom.is_some());
        assert!(step.hold.is_none());
        assert!(step.pan.is_none());
    }

    #[test]
    fn horizontal_point_scroll_pans_without_zooming() {
        let step = step_scroll(1.0, None, 1.0, (30.0, 0.0), (0.0, 0.0));
        assert!(step.zoom.is_none());
        assert_eq!(step.pan, Some((30.0, 0.0)));
        assert!(step.hold.is_none());
    }

    #[test]
    fn horizontal_line_scroll_pans_without_zooming() {
        let step = step_scroll(1.0, None, 1.0, (0.0, 0.0), (0.5, 0.0));
        assert!(step.zoom.is_none());
        assert_eq!(step.pan, Some((20.0, 0.0)));
        assert!(step.hold.is_none());
    }

    #[test]
    fn second_horizontal_notch_pans() {
        let first = step_scroll(1.0, None, 1.0, (0.0, 0.0), (-1.0, 0.0));
        assert!(first.hold.is_some());
        let second = step_scroll(1.02, first.hold, 1.0, (0.0, 0.0), (-1.0, 0.0));
        assert!(second.zoom.is_none());
        assert_eq!(second.pan, Some((-80.0, 0.0)));
        assert!(second.hold.is_none());
    }

    #[test]
    fn pinch_factor_is_kept() {
        let step = step_scroll(1.0, None, 1.25, (0.0, 0.0), (0.0, 0.0));
        let zoom = step.zoom.expect("pinch zooms");
        assert!((zoom - 1.25).abs() < 1e-4);
    }

    #[test]
    fn zoom_is_clamped_and_rejects_bad_factors() {
        let (z, _) = zoom_at_math(1.0, (0.0, 0.0), (5.0, 5.0), (0.0, 0.0), 1e9, 0.05, 32.0);
        assert!((z - 32.0).abs() < 1e-6);
        let (z, _) = zoom_at_math(1.0, (0.0, 0.0), (5.0, 5.0), (0.0, 0.0), 0.0, 0.05, 32.0);
        assert!((z - 1.0).abs() < 1e-6);
    }

    #[test]
    fn screen_roundtrip_maps_doc_pixels() {
        let rect_min = (10.0, 20.0);
        let offset = (30.0, 40.0);
        let zoom = 2.5;
        for p in [(7.0, 9.0), (0.0, 0.0), (-3.0, -2.0), (123.0, 456.0)] {
            let screen = doc_to_screen_math(p, rect_min, offset, zoom);
            let back = screen_to_doc_math(screen, rect_min, offset, zoom);
            assert_eq!(
                (back.0 as f32, back.1 as f32),
                p,
                "roundtrip failed for {p:?}"
            );
        }
    }
    #[test]
    fn lift_full_coverage_moves_pixels_and_clears_source() {
        let mut base = Surface::new(8, 8, Rgba8::BLACK);
        base.set(Point::new(2, 2), Rgba8::opaque(10, 20, 30));
        let selection = Selection::rectangle(8, 8, Rect::new(1, 1, 3, 3));
        let lifted = lift_selection(&base, &selection).expect("lift");
        assert_eq!(lifted.bounds, Rect::new(1, 1, 3, 3));
        // The floating surface has the bounds size; pixel (2,2) lies at (1,1) in it.
        assert_eq!((lifted.floating.width(), lifted.floating.height()), (3, 3));
        assert_eq!(
            lifted.floating.get(Point::new(1, 1)),
            Some(Rgba8::opaque(10, 20, 30))
        );
        // The source is transparent there (the color is kept),
        // and unchanged outside.
        let cleared_pixel = lifted.cleared.get(Point::new(2, 2)).expect("cleared");
        assert_eq!(cleared_pixel.a, 0);
        assert_eq!(
            (cleared_pixel.r, cleared_pixel.g, cleared_pixel.b),
            (10, 20, 30)
        );
        assert_eq!(lifted.cleared.get(Point::new(0, 0)), Some(Rgba8::BLACK));
    }

    #[test]
    fn lift_partial_coverage_splits_alpha() {
        let mut base = Surface::new(2, 2, Rgba8::opaque(200, 100, 50));
        base.set(Point::new(1, 1), Rgba8::opaque(200, 100, 50));
        let selection = Selection::from_mask(2, 2, vec![0, 0, 0, 128]).expect("mask");
        let lifted = lift_selection(&base, &selection).expect("lift");
        let floating = lifted.floating.get(Point::new(0, 0)).expect("floating");
        let cleared = lifted.cleared.get(Point::new(1, 1)).expect("cleared");
        assert_eq!(floating.a, (255 * 128 / 255) as u8);
        assert_eq!(cleared.a, (255 * (255 - 128) / 255) as u8);
        // The color is kept in both parts.
        assert_eq!((floating.r, floating.g, floating.b), (200, 100, 50));
        assert_eq!((cleared.r, cleared.g, cleared.b), (200, 100, 50));
    }

    #[test]
    fn compose_lifted_offsets_and_zero_offset_keeps_original() {
        let mut base = Surface::new(8, 8, Rgba8::BLACK);
        base.set(Point::new(2, 2), Rgba8::opaque(10, 20, 30));
        let selection = Selection::rectangle(8, 8, Rect::new(2, 2, 1, 1));
        let lifted = lift_selection(&base, &selection).expect("lift");

        // With no movement, exactly the original.
        assert_eq!(moved_selection_surface(&base, &lifted, 0, 0), base);

        let moved = moved_selection_surface(&base, &lifted, 2, 1);
        assert_eq!(
            moved.get(Point::new(4, 3)),
            Some(Rgba8::opaque(10, 20, 30)),
            "pixel must lie at the offset"
        );
        let source = moved.get(Point::new(2, 2)).expect("source pixel");
        assert_eq!(source.a, 0, "source must be transparent");
        assert_eq!(moved.get(Point::new(0, 0)), Some(Rgba8::BLACK));
    }

    #[test]
    fn translated_selection_moves_and_clips_mask() {
        let selection = Selection::rectangle(8, 8, Rect::new(2, 3, 1, 1));
        let moved = translated_selection(&selection, 2, -1);
        assert_eq!(moved.coverage(Point::new(4, 2)), 255);
        assert_eq!(moved.coverage(Point::new(2, 3)), 0);
        // A large shift: the mask leaves the canvas -> empty.
        let outside = translated_selection(&selection, 100, 100);
        assert!(outside.is_empty());
        assert!(outside.bounds().is_none());
    }

    #[test]
    fn lift_empty_or_zero_sized_is_rejected() {
        let base = Surface::new(8, 8, Rgba8::BLACK);
        let empty = Selection::empty(8, 8);
        assert!(lift_selection(&base, &empty).is_none());
        let zero = Surface::new(0, 0, Rgba8::BLACK);
        let selection = Selection::rectangle(0, 0, Rect::new(0, 0, 1, 1));
        assert!(lift_selection(&zero, &selection).is_none());
    }

    #[test]
    fn move_selection_commit_and_undo_restore_state() {
        let mut doc = vpaint_core::Document::new(8, 8);
        doc.active_layer_mut()
            .surface
            .set(Point::new(2, 2), Rgba8::opaque(9, 9, 9));
        let selection = Selection::rectangle(8, 8, Rect::new(2, 2, 1, 1));
        doc.set_selection(Some(selection.clone()));

        let before = doc.snapshot();
        let original = doc.active_layer().surface.clone();
        let lifted = lift_selection(&original, &selection).expect("lift");
        let moved = moved_selection_surface(&original, &lifted, 2, 1);
        doc.active_layer_mut().surface = moved;
        doc.set_selection(Some(translated_selection(&selection, 2, 1)));

        let mut history = vpaint_core::History::new(4);
        history.record_labeled(before, "Move selection");
        assert_eq!(history.undo_len(), 1);

        let snapshot = history.undo(&doc).expect("undo");
        doc.restore(snapshot);
        assert_eq!(
            doc.active_layer().surface.get(Point::new(2, 2)),
            Some(Rgba8::opaque(9, 9, 9)),
            "undo must restore the original"
        );
        assert_eq!(
            doc.selection()
                .expect("selection")
                .coverage(Point::new(2, 2)),
            255
        );
    }

    #[test]
    fn flood_fill_ex_non_contiguous_fills_across_barriers_and_respects_selection() {
        let mut s = Surface::new(5, 3, Rgba8::WHITE);
        for y in 0..3 {
            s.set(Point::new(2, y), Rgba8::BLACK);
        }
        assert_eq!(
            flood_fill_ex(&mut s, None, None, Point::new(0, 0), Rgba8::RED, 0, false),
            Some(Rect::new(0, 0, 5, 3))
        );
        assert_eq!(s.get(Point::new(0, 0)), Some(Rgba8::RED));
        assert_eq!(s.get(Point::new(1, 2)), Some(Rgba8::RED));
        assert_eq!(s.get(Point::new(2, 1)), Some(Rgba8::BLACK));
        assert_eq!(s.get(Point::new(3, 0)), Some(Rgba8::RED));
        assert_eq!(s.get(Point::new(4, 2)), Some(Rgba8::RED));

        // Selection restricts non-contiguous fill as well.
        let mut masked = Surface::new(5, 1, Rgba8::WHITE);
        masked.set(Point::new(2, 0), Rgba8::BLACK);
        let sel = Selection::rectangle(5, 1, Rect::new(0, 0, 4, 1));
        assert_eq!(
            flood_fill_ex(
                &mut masked,
                None,
                Some(&sel),
                Point::new(0, 0),
                Rgba8::BLUE,
                0,
                false
            ),
            Some(Rect::new(0, 0, 4, 1))
        );
        assert_eq!(masked.get(Point::new(0, 0)), Some(Rgba8::BLUE));
        assert_eq!(masked.get(Point::new(2, 0)), Some(Rgba8::BLACK));
        assert_eq!(masked.get(Point::new(3, 0)), Some(Rgba8::BLUE));
        assert_eq!(masked.get(Point::new(4, 0)), Some(Rgba8::WHITE));
    }

    #[test]
    fn flood_fill_ex_sample_surface_uses_composite_lineart_boundary() {
        // Composite has a vertical black line-art barrier on a white background.
        let mut composite = Surface::new(5, 3, Rgba8::WHITE);
        for y in 0..3 {
            composite.set(Point::new(2, y), Rgba8::BLACK);
        }
        // Target color layer starts completely transparent.
        let mut target = Surface::transparent(5, 3);
        assert_eq!(
            flood_fill_ex(
                &mut target,
                Some(&composite),
                None,
                Point::new(0, 0),
                Rgba8::WHITE,
                0,
                true
            ),
            Some(Rect::new(0, 0, 2, 3))
        );
        // Left side is filled on the target layer (even though replacement == composite seed!).
        assert_eq!(target.get(Point::new(0, 0)), Some(Rgba8::WHITE));
        assert_eq!(target.get(Point::new(1, 2)), Some(Rgba8::WHITE));
        // Barrier and right side stay untouched on the target layer.
        assert_eq!(target.get(Point::new(2, 1)), Some(Rgba8::TRANSPARENT));
        assert_eq!(target.get(Point::new(3, 0)), Some(Rgba8::TRANSPARENT));

        // Repeating the exact same fill returns None (already filled).
        assert_eq!(
            flood_fill_ex(
                &mut target,
                Some(&composite),
                None,
                Point::new(0, 0),
                Rgba8::WHITE,
                0,
                true
            ),
            None
        );
    }

    #[test]
    fn flood_fill_ex_magic_eraser_erases_full_and_feathered_selection() {
        let color = Rgba8::new(200, 100, 50, 255);
        // Contiguous full erase + barrier.
        let mut s = Surface::new(5, 1, color);
        s.set(Point::new(2, 0), Rgba8::BLACK);
        assert_eq!(
            flood_fill_ex(
                &mut s,
                None,
                None,
                Point::new(0, 0),
                Rgba8::TRANSPARENT,
                0,
                true
            ),
            Some(Rect::new(0, 0, 2, 1))
        );
        assert_eq!(s.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));
        assert_eq!(s.get(Point::new(1, 0)), Some(Rgba8::TRANSPARENT));
        assert_eq!(s.get(Point::new(2, 0)), Some(Rgba8::BLACK));
        assert_eq!(s.get(Point::new(3, 0)), Some(color));

        // Clicking an already transparent pixel is a no-op.
        assert_eq!(
            flood_fill_ex(
                &mut s,
                None,
                None,
                Point::new(0, 0),
                Rgba8::TRANSPARENT,
                0,
                true
            ),
            None
        );

        // Feathered/soft selection (contiguous): partial coverage reduces alpha proportionally,
        // full coverage erases to TRANSPARENT, zero coverage stays untouched.
        let mut feathered = Surface::new(4, 1, color);
        let sel = Selection::from_mask(4, 1, vec![255, 128, 64, 0]).unwrap();
        assert_eq!(
            flood_fill_ex(
                &mut feathered,
                None,
                Some(&sel),
                Point::new(0, 0),
                Rgba8::TRANSPARENT,
                0,
                true
            ),
            Some(Rect::new(0, 0, 3, 1))
        );
        assert_eq!(feathered.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));
        assert_eq!(feathered.get(Point::new(1, 0)), Some(color.with_alpha(127)));
        assert_eq!(feathered.get(Point::new(2, 0)), Some(color.with_alpha(191)));
        assert_eq!(feathered.get(Point::new(3, 0)), Some(color));

        // Feathered/soft selection (non-contiguous): reduces alpha across barriers too.
        let mut non_contig = Surface::new(4, 1, color);
        non_contig.set(Point::new(1, 0), Rgba8::BLACK);
        let sel_nc = Selection::from_mask(4, 1, vec![128, 255, 128, 0]).unwrap();
        assert_eq!(
            flood_fill_ex(
                &mut non_contig,
                None,
                Some(&sel_nc),
                Point::new(0, 0),
                Rgba8::TRANSPARENT,
                0,
                false
            ),
            Some(Rect::new(0, 0, 3, 1))
        );
        assert_eq!(
            non_contig.get(Point::new(0, 0)),
            Some(color.with_alpha(127))
        );
        assert_eq!(non_contig.get(Point::new(1, 0)), Some(Rgba8::BLACK));
        assert_eq!(
            non_contig.get(Point::new(2, 0)),
            Some(color.with_alpha(127))
        );
        assert_eq!(non_contig.get(Point::new(3, 0)), Some(color));
    }
}
