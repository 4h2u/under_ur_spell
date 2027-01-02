//! Shape rasterisation helpers: filled/outlined rectangles and ellipses plus
//! stroked lines.
//!
//! All helpers paint with straight-alpha [`Rgba8`] colors using
//! `BlendMode::Normal`, multiply coverage by an optional [`Selection`] mask and
//! clip to the surface. Anti-aliasing is analytic for axis-aligned rectangles
//! (pixel/rectangle overlap) and 4x4 supersampling for ellipses; lines use an
//! analytic distance-to-segment coverage.
//!
//! Coordinate conventions:
//! * `Rect` geometry uses continuous coordinates: `(x, y)` is the top-left
//!   pixel's top-left corner, so `Rect::new(1, 1, 2, 2)` covers pixels `(1,1)`
//!   and `(2,2)` completely.
//! * `Point` endpoints of [`paint_line_shape`] address pixel centers
//!   (`pixel (x, y)` has its center at `(x + 0.5, y + 0.5)`), like the brush.
//!
//! Zero-sized surfaces/rects, huge or NaN stroke widths and out-of-bounds
//! coordinates are handled without panicking.

use serde::{Deserialize, Serialize};

use crate::{
    blend::BlendMode,
    color::Rgba8,
    geom::{Point, Rect},
    selection::Selection,
    surface::Surface,
};

/// Largest accepted stroke width; keeps pathological UI values finite.
pub const MAX_STROKE_WIDTH: f32 = 16384.0;

/// Largest accepted curve bend factor.
pub const CURVE_BEND_MAX: f32 = 2.0;
/// Minimum number of Bézier polyline segments painted by [`paint_curve_shape`].
pub const CURVE_MIN_SEGMENTS: u32 = 16;
/// Maximum number of Bézier polyline segments painted by [`paint_curve_shape`].
pub const CURVE_MAX_SEGMENTS: u32 = 256;

/// Whether a shape is solid, outlined, or both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeStyle {
    /// Solid interior.
    #[default]
    Filled,
    /// Border of `stroke_width` pixels.
    Outline,
    /// Solid interior with a `stroke_width`-pixel border.
    FilledAndOutline,
}

impl ShapeStyle {
    pub const ALL: [Self; 3] = [Self::Filled, Self::Outline, Self::FilledAndOutline];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Filled => "Filled",
            Self::Outline => "Outline",
            Self::FilledAndOutline => "Filled + Outline",
        }
    }
}

impl std::fmt::Display for ShapeStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Style + stroke width for [`paint_rect`] and [`paint_ellipse`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShapeOptions {
    pub style: ShapeStyle,
    /// Outline thickness in pixels; clamped to `[1, MAX_STROKE_WIDTH]`.
    pub stroke_width: f32,
}

impl Default for ShapeOptions {
    fn default() -> Self {
        Self {
            style: ShapeStyle::Filled,
            stroke_width: 1.0,
        }
    }
}

impl ShapeOptions {
    pub const fn filled() -> Self {
        Self {
            style: ShapeStyle::Filled,
            stroke_width: 1.0,
        }
    }

    pub const fn outline(stroke_width: f32) -> Self {
        Self {
            style: ShapeStyle::Outline,
            stroke_width,
        }
    }

    pub const fn filled_and_outline(stroke_width: f32) -> Self {
        Self {
            style: ShapeStyle::FilledAndOutline,
            stroke_width,
        }
    }

    /// Clamp the stroke width into `[1, MAX_STROKE_WIDTH]`; NaN -> 1,
    /// infinities saturate.
    pub fn sanitized(&self) -> Self {
        Self {
            style: self.style,
            stroke_width: sanitize_stroke_width(self.stroke_width),
        }
    }
}

/// Clamp a curve bend into `[-2, 2]`; NaN -> 0.
pub fn sanitize_curve_bend(bend: f32) -> f32 {
    if bend.is_nan() {
        0.0
    } else {
        bend.clamp(-CURVE_BEND_MAX, CURVE_BEND_MAX)
    }
}

/// Clamp a stroke width into `[1, MAX_STROKE_WIDTH]`; NaN -> 1, infinities
/// saturate.
pub fn sanitize_stroke_width(width: f32) -> f32 {
    if width.is_nan() {
        1.0
    } else {
        width.clamp(1.0, MAX_STROKE_WIDTH)
    }
}

/// Blend `color` into one pixel with `coverage` (0..=1), multiplied by the
/// selection coverage. Out-of-bounds pixels are ignored. Returns whether the
/// pixel was touched.
fn paint_pixel_slice(
    pixels: &mut [Rgba8],
    width: u32,
    selection: Option<&Selection>,
    point: Point,
    color: Rgba8,
    coverage: f32,
) -> bool {
    let coverage = coverage.clamp(0.0, 1.0);
    if coverage <= 0.0 || color.a == 0 {
        return false;
    }
    let selection_coverage = selection.map_or(1.0, |mask| f32::from(mask.coverage(point)) / 255.0);
    let effective = coverage * selection_coverage;
    if effective <= 0.0 {
        return false;
    }
    if point.x < 0 || point.y < 0 || point.x >= width as i32 {
        return false;
    }
    let index = point.y as usize * width as usize + point.x as usize;
    let Some(pixel) = pixels.get_mut(index) else {
        return false;
    };
    *pixel = crate::blend::blend_over(*pixel, color, BlendMode::Normal, effective);
    true
}

/// Coverage of pixel `(px, py)` by the axis-aligned rectangle
/// `[x0, x1] x [y0, y1]` in continuous coordinates (exact area overlap).
fn rect_pixel_coverage(px: i32, py: i32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let left = (px as f32).max(x0);
    let right = (px as f32 + 1.0).min(x1);
    let top = (py as f32).max(y0);
    let bottom = (py as f32 + 1.0).min(y1);
    if right <= left || bottom <= top {
        return 0.0;
    }
    (right - left).clamp(0.0, 1.0) * (bottom - top).clamp(0.0, 1.0)
}

/// Paint a filled or outlined rectangle.
pub fn paint_rect(
    surface: &mut Surface,
    selection: Option<&Selection>,
    rect: Rect,
    color: Rgba8,
    options: ShapeOptions,
) {
    if rect.is_empty() || surface.is_empty() {
        return;
    }
    let options = options.sanitized();
    let x0 = rect.x as f32;
    let y0 = rect.y as f32;
    let x1 = x0 + rect.width as f32;
    let y1 = y0 + rect.height as f32;
    let Some(clip) = rect.intersect(surface.bounds()) else {
        return;
    };
    let (inner_x0, inner_y0, inner_x1, inner_y1) = match options.style {
        ShapeStyle::Filled | ShapeStyle::FilledAndOutline => (0.0, 0.0, -1.0, -1.0),
        ShapeStyle::Outline => {
            let inset = options.stroke_width;
            (x0 + inset, y0 + inset, x1 - inset, y1 - inset)
        }
    };
    let has_inner = inner_x1 > inner_x0 && inner_y1 > inner_y0;
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    let is_outline_with_hole = matches!(options.style, ShapeStyle::Outline) && has_inner;
    let hole_x0 = inner_x0.ceil() as i32;
    let hole_y0 = inner_y0.ceil() as i32;
    let hole_x1 = inner_x1.floor() as i32;
    let hole_y1 = inner_y1.floor() as i32;
    for py in clip.y..clip.bottom() {
        let in_hole_y = is_outline_with_hole && py >= hole_y0 && py < hole_y1 && hole_x1 > hole_x0;
        let visit_pixel = |pixels: &mut [Rgba8], px: i32| {
            let outer = rect_pixel_coverage(px, py, x0, y0, x1, y1);
            let coverage = match options.style {
                ShapeStyle::Filled | ShapeStyle::FilledAndOutline => outer,
                ShapeStyle::Outline => {
                    let inner = if has_inner {
                        rect_pixel_coverage(px, py, inner_x0, inner_y0, inner_x1, inner_y1)
                    } else {
                        0.0
                    };
                    (outer - inner).clamp(0.0, 1.0)
                }
            };
            paint_pixel_slice(
                pixels,
                surface_width,
                selection,
                Point::new(px, py),
                color,
                coverage,
            );
        };
        if in_hole_y {
            let left_end = hole_x0.min(clip.right());
            let right_start = hole_x1.max(left_end).max(clip.x);
            for px in clip.x..left_end {
                visit_pixel(pixels, px);
            }
            for px in right_start..clip.right() {
                visit_pixel(pixels, px);
            }
        } else {
            for px in clip.x..clip.right() {
                visit_pixel(pixels, px);
            }
        }
    }
}

/// Hard cap for a rounded-rectangle corner radius.
pub const ROUNDED_RADIUS_MAX: f32 = 256.0;

/// Clamp a corner radius into `[0, ROUNDED_RADIUS_MAX]`; NaN -> 0.
pub fn sanitize_corner_radius(radius: f32) -> f32 {
    if radius.is_nan() {
        0.0
    } else {
        radius.clamp(0.0, ROUNDED_RADIUS_MAX)
    }
}

/// Coverage of pixel `(px, py)` by a rounded rectangle, sampled at the pixel
/// centre. `radius` is clamped to the half-extents so a huge radius stays a pill.
fn rounded_coverage(px: i32, py: i32, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) -> f32 {
    let hx = (x1 - x0) * 0.5;
    let hy = (y1 - y0) * 0.5;
    if hx <= 0.0 || hy <= 0.0 {
        return 0.0;
    }
    let radius = radius.min(hx).min(hy).max(0.0);
    let dx = (px as f32 + 0.5 - (x0 + x1) * 0.5).abs() - (hx - radius);
    let dy = (py as f32 + 0.5 - (y0 + y1) * 0.5).abs() - (hy - radius);
    let outside = if dx > 0.0 && dy > 0.0 {
        (dx * dx + dy * dy).sqrt()
    } else {
        dx.max(dy).max(0.0)
    };
    let inside = dx.max(dy).min(0.0);
    (0.5 - (outside + inside - radius)).clamp(0.0, 1.0)
}

/// Paint a filled or outlined rounded rectangle.
///
/// `radius` 0 is a normal rectangle. Outline insets by the stroke width and
/// keeps the inner corner radius; a stroke wider than the shape fills it.
pub fn paint_rounded_rect(
    surface: &mut Surface,
    selection: Option<&Selection>,
    rect: Rect,
    color: Rgba8,
    options: ShapeOptions,
    radius: f32,
) {
    if rect.is_empty() || surface.is_empty() {
        return;
    }
    let options = options.sanitized();
    let radius = sanitize_corner_radius(radius);
    let x0 = rect.x as f32;
    let y0 = rect.y as f32;
    let x1 = x0 + rect.width as f32;
    let y1 = y0 + rect.height as f32;
    let expanded = Rect::new(
        rect.x.saturating_sub(1),
        rect.y.saturating_sub(1),
        rect.width.saturating_add(2),
        rect.height.saturating_add(2),
    );
    let Some(clip) = expanded.intersect(surface.bounds()) else {
        return;
    };
    let (inner_x0, inner_y0, inner_x1, inner_y1, inner_radius) = match options.style {
        ShapeStyle::Filled | ShapeStyle::FilledAndOutline => (0.0, 0.0, -1.0, -1.0, 0.0),
        ShapeStyle::Outline => {
            let inset = options.stroke_width;
            (
                x0 + inset,
                y0 + inset,
                x1 - inset,
                y1 - inset,
                (radius - inset).max(0.0),
            )
        }
    };
    let has_inner = inner_x1 > inner_x0 && inner_y1 > inner_y0;
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    for py in clip.y..clip.bottom() {
        for px in clip.x..clip.right() {
            let outer = rounded_coverage(px, py, x0, y0, x1, y1, radius);
            let coverage = match options.style {
                ShapeStyle::Filled | ShapeStyle::FilledAndOutline => outer,
                ShapeStyle::Outline => {
                    let inner = if has_inner {
                        rounded_coverage(
                            px,
                            py,
                            inner_x0,
                            inner_y0,
                            inner_x1,
                            inner_y1,
                            inner_radius,
                        )
                    } else {
                        0.0
                    };
                    (outer - inner).clamp(0.0, 1.0)
                }
            };
            paint_pixel_slice(
                pixels,
                surface_width,
                selection,
                Point::new(px, py),
                color,
                coverage,
            );
        }
    }
}

/// Paint a filled or outlined ellipse inscribed in `rect`.
///
/// Anti-aliasing uses 4x4 supersampling per pixel. For outlines the inner
/// ellipse is the outer one shrunk by `stroke_width` on both axes. If the
/// stroke exceeds either radius the outline is empty; it never falls back to
/// a silently filled ellipse.
pub fn paint_ellipse(
    surface: &mut Surface,
    selection: Option<&Selection>,
    rect: Rect,
    color: Rgba8,
    options: ShapeOptions,
) {
    if rect.is_empty() || surface.is_empty() {
        return;
    }
    let options = options.sanitized();
    let Some(clip) = rect.intersect(surface.bounds()) else {
        return;
    };
    let center_x = rect.x as f32 + rect.width as f32 / 2.0;
    let center_y = rect.y as f32 + rect.height as f32 / 2.0;
    let radius_x = (rect.width as f32 / 2.0).max(1e-6);
    let radius_y = (rect.height as f32 / 2.0).max(1e-6);
    let filled = matches!(
        options.style,
        ShapeStyle::Filled | ShapeStyle::FilledAndOutline
    );
    let inner = match options.style {
        ShapeStyle::Filled | ShapeStyle::FilledAndOutline => None,
        ShapeStyle::Outline => {
            let inset = options.stroke_width;
            let inner_x = radius_x - inset;
            let inner_y = radius_y - inset;
            (inner_x > 0.0 && inner_y > 0.0).then_some((inner_x, inner_y))
        }
    };
    let inv_rx = 1.0 / radius_x;
    let inv_ry = 1.0 / radius_y;
    let inner_inv = inner.map(|(ix, iy)| (1.0 / ix, 1.0 / iy));
    const SAMPLES: u32 = 4;
    const INV_SAMPLES: f32 = 1.0 / SAMPLES as f32;
    const INV_TOTAL: f32 = 1.0 / (SAMPLES * SAMPLES) as f32;
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    for py in clip.y..clip.bottom() {
        let fy0 = py as f32 - center_y;
        let fy1 = fy0 + 1.0;
        let dy0 = fy0 * inv_ry;
        let dy1 = fy1 * inv_ry;
        let dy_max = dy0.abs().max(dy1.abs());
        let dy_min = if fy0 <= 0.0 && fy1 >= 0.0 {
            0.0
        } else {
            dy0.abs().min(dy1.abs())
        };
        let dy_min_sq = dy_min * dy_min;
        let dy_max_sq = dy_max * dy_max;
        if dy_min_sq > 1.0 {
            continue;
        }
        for px in clip.x..clip.right() {
            let fx0 = px as f32 - center_x;
            let fx1 = fx0 + 1.0;
            let dx0 = fx0 * inv_rx;
            let dx1 = fx1 * inv_rx;
            let dx_max = dx0.abs().max(dx1.abs());
            let dx_min = if fx0 <= 0.0 && fx1 >= 0.0 {
                0.0
            } else {
                dx0.abs().min(dx1.abs())
            };
            let min_r2 = dx_min * dx_min + dy_min_sq;
            if min_r2 > 1.0 {
                continue;
            }
            let max_r2 = dx_max * dx_max + dy_max_sq;
            let coverage = if max_r2 <= 1.0 {
                if filled {
                    1.0
                } else if let Some((iix, iiy)) = inner_inv {
                    let idx0 = fx0 * iix;
                    let idx1 = fx1 * iix;
                    let idy0 = fy0 * iiy;
                    let idy1 = fy1 * iiy;
                    let idx_max = idx0.abs().max(idx1.abs());
                    let idy_max = idy0.abs().max(idy1.abs());
                    let idx_min = if fx0 <= 0.0 && fx1 >= 0.0 {
                        0.0
                    } else {
                        idx0.abs().min(idx1.abs())
                    };
                    let idy_min = if fy0 <= 0.0 && fy1 >= 0.0 {
                        0.0
                    } else {
                        idy0.abs().min(idy1.abs())
                    };
                    if idx_max * idx_max + idy_max * idy_max <= 1.0 {
                        // Completely inside inner hole.
                        continue;
                    } else if idx_min * idx_min + idy_min * idy_min > 1.0 {
                        // Completely inside stroke ring.
                        1.0
                    } else {
                        let mut hits = 0u32;
                        for sample_y in 0..SAMPLES {
                            let fy = fy0 + (sample_y as f32 + 0.5) * INV_SAMPLES;
                            let idy = fy * iiy;
                            let idy_sq = idy * idy;
                            for sample_x in 0..SAMPLES {
                                let fx = fx0 + (sample_x as f32 + 0.5) * INV_SAMPLES;
                                let idx = fx * iix;
                                if idx * idx + idy_sq > 1.0 {
                                    hits += 1;
                                }
                            }
                        }
                        hits as f32 * INV_TOTAL
                    }
                } else {
                    continue;
                }
            } else {
                let mut hits = 0u32;
                for sample_y in 0..SAMPLES {
                    let fy = fy0 + (sample_y as f32 + 0.5) * INV_SAMPLES;
                    let dy = fy * inv_ry;
                    let dy_sq = dy * dy;
                    for sample_x in 0..SAMPLES {
                        let fx = fx0 + (sample_x as f32 + 0.5) * INV_SAMPLES;
                        let dx = fx * inv_rx;
                        if dx * dx + dy_sq > 1.0 {
                            continue;
                        }
                        let covered = if filled {
                            true
                        } else if let Some((iix, iiy)) = inner_inv {
                            let idx = fx * iix;
                            let idy = fy * iiy;
                            idx * idx + idy * idy > 1.0
                        } else {
                            false
                        };
                        if covered {
                            hits += 1;
                        }
                    }
                }
                if hits == 0 {
                    continue;
                }
                hits as f32 * INV_TOTAL
            };
            paint_pixel_slice(
                pixels,
                surface_width,
                selection,
                Point::new(px, py),
                color,
                coverage,
            );
        }
    }
}

/// Squared distance from point `(px, py)` to the segment `(ax, ay)`-`(bx, by)`.
fn distance_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let length_sq = dx * dx + dy * dy;
    if length_sq <= f32::EPSILON {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / length_sq).clamp(0.0, 1.0);
    let nearest_x = ax + t * dx;
    let nearest_y = ay + t * dy;
    ((px - nearest_x).powi(2) + (py - nearest_y).powi(2)).sqrt()
}

/// Paint a stroked line from `from` to `to` with `width` pixels.
///
/// Endpoints address pixel centers. Coverage is
/// `clamp(width/2 + 0.5 - distance, 0, 1)`, giving one pixel of anti-aliased
/// feathering; a zero-length line paints a dot.
pub fn paint_line_shape(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    color: Rgba8,
    width: f32,
) {
    let _ = paint_line_shape_dirty(surface, selection, from, to, color, width);
}

pub fn paint_line_shape_styled(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    color: Rgba8,
    options: ShapeOptions,
) {
    let options = options.sanitized();
    let _ = paint_line_shape_dirty_style(
        surface,
        selection,
        from,
        to,
        color,
        options.stroke_width,
        options.style,
    );
}

/// Like [`paint_line_shape`], but returns the union of the touched pixels as a
/// dirty rectangle (`None` when nothing was painted).
pub fn paint_line_shape_dirty(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    color: Rgba8,
    width: f32,
) -> Option<Rect> {
    paint_line_shape_dirty_style(
        surface,
        selection,
        from,
        to,
        color,
        width,
        ShapeStyle::Filled,
    )
}
fn paint_line_shape_dirty_style(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    color: Rgba8,
    width: f32,
    style: ShapeStyle,
) -> Option<Rect> {
    if surface.is_empty() || color.a == 0 {
        return None;
    }
    let width = sanitize_stroke_width(width);
    let half = width / 2.0;
    let start_x = from.x as f32 + 0.5;
    let start_y = from.y as f32 + 0.5;
    let end_x = to.x as f32 + 0.5;
    let end_y = to.y as f32 + 0.5;

    // Clamped bounding box (inclusive) of the stroke, using i64 to avoid i32
    // overflow for extreme coordinates.
    let reach = f64::from(half) + 1.0;
    let min_x = (f64::from(start_x.min(end_x)) - reach).floor() as i64;
    let max_x = (f64::from(start_x.max(end_x)) + reach).ceil() as i64;
    let min_y = (f64::from(start_y.min(end_y)) - reach).floor() as i64;
    let max_y = (f64::from(start_y.max(end_y)) + reach).ceil() as i64;
    let x0 = min_x.max(0);
    let x1 = max_x.min(i64::from(surface.width()) - 1);
    let y0 = min_y.max(0);
    let y1 = max_y.min(i64::from(surface.height()) - 1);
    if x1 < x0 || y1 < y0 {
        return None;
    }
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    let mut dirty: Option<Rect> = None;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let center_x = px as f32 + 0.5;
            let center_y = py as f32 + 0.5;
            let distance = distance_to_segment(center_x, center_y, start_x, start_y, end_x, end_y);
            let outer = (half + 0.5 - distance).clamp(0.0, 1.0);
            let inner = if style == ShapeStyle::Outline && width > 2.0 {
                (half - 1.0 + 0.5 - distance).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let coverage = if style == ShapeStyle::Outline {
                (outer - inner).clamp(0.0, 1.0)
            } else {
                outer
            };
            if paint_pixel_slice(
                pixels,
                surface_width,
                selection,
                Point::new(px as i32, py as i32),
                color,
                coverage,
            ) {
                let pixel = Rect::new(px as i32, py as i32, 1, 1);
                dirty = Some(match dirty {
                    Some(acc) => acc.union(pixel).unwrap_or(acc),
                    None => pixel,
                });
            }
        }
    }
    dirty
}

/// Squared distance from point `(px, py)` to the segment starting at `(ax, ay)`
/// with precomputed direction `(vx, vy)` and inverse squared length `inv_len_sq`
/// (`0.0` for degenerate zero-length segments).
#[inline]
fn distance_to_segment_sq(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    vx: f32,
    vy: f32,
    inv_len_sq: f32,
) -> f32 {
    let rx = px - ax;
    let ry = py - ay;
    if inv_len_sq == 0.0 {
        return rx * rx + ry * ry;
    }
    let t = ((rx * vx + ry * vy) * inv_len_sq).clamp(0.0, 1.0);
    let dx = rx - t * vx;
    let dy = ry - t * vy;
    dx * dx + dy * dy
}

/// Rasterise an implicitly closed polygon into a tight `bounds`-sized mask
/// (`0` or `255`) using the exact same even-odd scanline rule as
/// [`Selection::from_polygon`], without allocating a full-canvas buffer.
fn rasterize_polygon_local(points: &[Point], bounds: Rect) -> Vec<u8> {
    let bw = bounds.width as usize;
    let bh = bounds.height as usize;
    let mut mask = vec![0u8; bw * bh];
    if points.len() < 3 || bw == 0 || bh == 0 {
        return mask;
    }
    let mut edges = Vec::with_capacity(points.len());
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        if a.y == b.y {
            continue;
        }
        edges.push((
            f64::from(a.x),
            f64::from(a.y),
            f64::from(b.x),
            f64::from(b.y),
        ));
    }
    if edges.is_empty() {
        return mask;
    }
    let min_y = points.iter().map(|p| p.y).min().unwrap_or(0);
    let max_y = points.iter().map(|p| p.y).max().unwrap_or(0);
    let y_start = min_y.max(bounds.y);
    let y_end = max_y.min(bounds.bottom().saturating_sub(1));
    if y_end < y_start {
        return mask;
    }
    let bx0 = f64::from(bounds.x);
    let bx1 = f64::from(bounds.right());
    let mut crossings: Vec<f64> = Vec::with_capacity(edges.len());
    for y in y_start..=y_end {
        let sample_y = f64::from(y) + 0.5;
        crossings.clear();
        for &(ax, ay, bx, by) in &edges {
            // Half-open rule: counts each vertex exactly once per row.
            if (ay <= sample_y) != (by <= sample_y) {
                let x = ax + (sample_y - ay) / (by - ay) * (bx - ax);
                if x.is_finite() {
                    crossings.push(x);
                }
            }
        }
        if crossings.len() < 2 {
            continue;
        }
        crossings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let row = (y - bounds.y) as usize * bw;
        for pair in crossings.as_chunks::<2>().0 {
            // Pixel x is covered when its center x+0.5 lies in [x0, x1).
            let start = ((pair[0] - 0.5).ceil()).clamp(bx0, bx1) as i64 - i64::from(bounds.x);
            let end = ((pair[1] - 0.5).ceil()).clamp(bx0, bx1) as i64 - i64::from(bounds.x);
            if start < end {
                mask[row + start as usize..row + end as usize].fill(255);
            }
        }
    }
    mask
}

/// Paint a freeform polygon (freeform-shape tool).
///
/// `points` are pixel-center vertices of an implicitly closed polygon. With
/// `fill = true` the interior is filled using the
/// [`Selection::from_polygon`] coverage mask (soft coverage multiplied by the
/// optional selection mask, Normal blend, like the other shape helpers). With
/// `fill = false` only the outline is stroked: the closed polyline (including
/// the closing edge) is painted in a single seamless SDF pass via
/// [`paint_polyline_styled`] with `stroke_width` (sanitized to
/// `[1, MAX_STROKE_WIDTH]`) so vertices never double-blend.
///
/// Fewer than three points, an empty surface, a fully transparent colour or a
/// polygon entirely outside the surface paint nothing and return `None`.
/// Returns the union of painted pixels as a dirty rectangle.
pub fn paint_polygon_shape(
    surface: &mut Surface,
    selection: Option<&Selection>,
    points: &[Point],
    color: Rgba8,
    fill: bool,
    stroke_width: f32,
) -> Option<Rect> {
    if points.len() < 3 || surface.is_empty() || color.a == 0 {
        return None;
    }
    if fill {
        let mut min_x = i64::MAX;
        let mut max_x = i64::MIN;
        let mut min_y = i64::MAX;
        let mut max_y = i64::MIN;
        for p in points {
            min_x = min_x.min(i64::from(p.x));
            max_x = max_x.max(i64::from(p.x));
            min_y = min_y.min(i64::from(p.y));
            max_y = max_y.max(i64::from(p.y));
        }
        let x0 = min_x.max(0);
        let x1 = max_x.min(i64::from(surface.width()) - 1);
        let y0 = min_y.max(0);
        let y1 = max_y.min(i64::from(surface.height()) - 1);
        if x1 < x0 || y1 < y0 {
            return None;
        }
        let clip = Rect::new(
            x0 as i32,
            y0 as i32,
            (x1 - x0 + 1) as u32,
            (y1 - y0 + 1) as u32,
        );
        let mask = rasterize_polygon_local(points, clip);
        let clip_w = clip.width as usize;
        let surface_width = surface.width();
        let pixels = surface.pixels_mut();
        let mut dirty_min_x = i32::MAX;
        let mut dirty_max_x = i32::MIN;
        let mut dirty_min_y = i32::MAX;
        let mut dirty_max_y = i32::MIN;
        for py in clip.y..clip.bottom() {
            let row = (py - clip.y) as usize * clip_w;
            for px in clip.x..clip.right() {
                let cov_byte = mask[row + (px - clip.x) as usize];
                if cov_byte == 0 {
                    continue;
                }
                let point = Point::new(px, py);
                if paint_pixel_slice(
                    pixels,
                    surface_width,
                    selection,
                    point,
                    color,
                    f32::from(cov_byte) / 255.0,
                ) {
                    dirty_min_x = dirty_min_x.min(px);
                    dirty_max_x = dirty_max_x.max(px);
                    dirty_min_y = dirty_min_y.min(py);
                    dirty_max_y = dirty_max_y.max(py);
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
    } else {
        let mut closed = Vec::with_capacity(points.len() + 1);
        closed.extend_from_slice(points);
        closed.push(points[0]);
        paint_polyline_styled(
            surface,
            selection,
            &closed,
            color,
            color,
            ShapeStyle::Filled,
            stroke_width,
        )
    }
}

/// Control point of the quadratic Bézier for a curve from `from` to `to`.
///
/// `control = midpoint + normal * bend * |to - from| / 2` with the left normal
/// `(-dy, dx) / |d|` (positive `bend` bulges towards the positive-normal side).
fn curve_control(from: Point, to: Point, bend: f32) -> (f32, f32) {
    let dx = to.x as f32 - from.x as f32;
    let dy = to.y as f32 - from.y as f32;
    let length = (dx * dx + dy * dy).sqrt();
    let mid_x = (from.x as f32 + to.x as f32) / 2.0;
    let mid_y = (from.y as f32 + to.y as f32) / 2.0;
    if length <= 0.0 {
        return (mid_x, mid_y);
    }
    let normal_x = -dy / length;
    let normal_y = dx / length;
    let reach = bend * length / 2.0;
    (mid_x + normal_x * reach, mid_y + normal_y * reach)
}

/// Number of polyline segments for a curve: the control-polygon length, rounded
/// up and clamped to `[CURVE_MIN_SEGMENTS, CURVE_MAX_SEGMENTS]`.
fn curve_segments(from: Point, to: Point, bend: f32) -> u32 {
    let (control_x, control_y) = curve_control(from, to, bend);
    let from_x = from.x as f32;
    let from_y = from.y as f32;
    let to_x = to.x as f32;
    let to_y = to.y as f32;
    let first = ((control_x - from_x).powi(2) + (control_y - from_y).powi(2)).sqrt();
    let second = ((to_x - control_x).powi(2) + (to_y - control_y).powi(2)).sqrt();
    let estimate = (first + second).ceil();
    if estimate.is_finite() {
        (estimate as u32).clamp(CURVE_MIN_SEGMENTS, CURVE_MAX_SEGMENTS)
    } else {
        CURVE_MAX_SEGMENTS
    }
}

/// Integer sample points of the quadratic Bézier curve (inclusive endpoints).
///
/// Samples `CURVE_MIN_SEGMENTS..=CURVE_MAX_SEGMENTS` points at uniform `t` and
/// rounds them to the nearest pixel center.
fn curve_sample_points(from: Point, to: Point, bend: f32) -> Vec<Point> {
    let (control_x, control_y) = curve_control(from, to, bend);
    let segments = curve_segments(from, to, bend) as usize;
    let mut points = Vec::with_capacity(segments + 1);
    let from_x = from.x as f32;
    let from_y = from.y as f32;
    let to_x = to.x as f32;
    let to_y = to.y as f32;
    for index in 0..=segments {
        let t = index as f32 / segments as f32;
        let one_minus_t = 1.0 - t;
        let a = one_minus_t * one_minus_t;
        let b = 2.0 * one_minus_t * t;
        let c = t * t;
        let x = a * from_x + b * control_x + c * to_x;
        let y = a * from_y + b * control_y + c * to_y;
        points.push(Point::new(x.round() as i32, y.round() as i32));
    }
    points
}

/// Paint a quadratic Bézier curve from `from` to `to`.
///
/// `bend` (clamped to `[-2, 2]`, NaN -> 0) controls the control point
/// `midpoint + normal * bend * |to - from| / 2`; the curve is sampled as a
/// polyline with `CURVE_MIN_SEGMENTS..=CURVE_MAX_SEGMENTS` segments and
/// painted in a single seamless SDF pass via [`paint_polyline_styled`] (same
/// selection/alpha rule as the line shape without segment joint double-blending).
/// `bend == 0` delegates to the straight line shape byte-exactly; coincident
/// endpoints paint a line-shape dot. Returns the union of painted pixels as a
/// dirty rectangle, or `None` for empty surfaces, transparent colours or curves
/// that are fully clipped away.
pub fn paint_curve_shape(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    bend: f32,
    color: Rgba8,
    stroke_width: f32,
) -> Option<Rect> {
    let bend = sanitize_curve_bend(bend);
    if surface.is_empty() || color.a == 0 {
        return None;
    }
    // `bend == 0` (and the degenerate single point) is exactly the line shape.
    if bend == 0.0 || from == to {
        return paint_line_shape_dirty(surface, selection, from, to, color, stroke_width);
    }
    let points = curve_sample_points(from, to, bend);
    paint_polyline_styled(
        surface,
        selection,
        &points,
        color,
        color,
        ShapeStyle::Filled,
        stroke_width,
    )
}

fn union_dirty(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(ra), Some(rb)) => Some(ra.union(rb).unwrap_or(ra)),
        (Some(ra), None) => Some(ra),
        (None, Some(rb)) => Some(rb),
        (None, None) => None,
    }
}

/// Paint a filled rectangle with `fill_color` and an outline with
/// `outline_color` of `stroke_width` pixels in a single pass.
pub fn paint_rect_with_outline(
    surface: &mut Surface,
    selection: Option<&Selection>,
    rect: Rect,
    fill_color: Rgba8,
    outline_color: Rgba8,
    stroke_width: f32,
) {
    if rect.is_empty() || surface.is_empty() || (fill_color.a == 0 && outline_color.a == 0) {
        return;
    }
    let inset = sanitize_stroke_width(stroke_width);
    let x0 = rect.x as f32;
    let y0 = rect.y as f32;
    let x1 = x0 + rect.width as f32;
    let y1 = y0 + rect.height as f32;
    let Some(clip) = rect.intersect(surface.bounds()) else {
        return;
    };
    let inner_x0 = x0 + inset;
    let inner_y0 = y0 + inset;
    let inner_x1 = x1 - inset;
    let inner_y1 = y1 - inset;
    let has_inner = inner_x1 > inner_x0 && inner_y1 > inner_y0;
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    for py in clip.y..clip.bottom() {
        for px in clip.x..clip.right() {
            let outer = rect_pixel_coverage(px, py, x0, y0, x1, y1);
            if outer <= 0.0 {
                continue;
            }
            let inner = if has_inner {
                rect_pixel_coverage(px, py, inner_x0, inner_y0, inner_x1, inner_y1)
            } else {
                0.0
            };
            paint_fill_and_outline_pixel(
                pixels,
                surface_width,
                selection,
                Point::new(px, py),
                fill_color,
                outline_color,
                outer,
                inner,
            );
        }
    }
}

/// Paint a filled rounded rectangle with `fill_color` and an outline with
/// `outline_color` of `stroke_width` pixels in a single pass.
pub fn paint_rounded_rect_with_outline(
    surface: &mut Surface,
    selection: Option<&Selection>,
    rect: Rect,
    fill_color: Rgba8,
    outline_color: Rgba8,
    stroke_width: f32,
    radius: f32,
) {
    if rect.is_empty() || surface.is_empty() || (fill_color.a == 0 && outline_color.a == 0) {
        return;
    }
    let inset = sanitize_stroke_width(stroke_width);
    let radius = sanitize_corner_radius(radius);
    let x0 = rect.x as f32;
    let y0 = rect.y as f32;
    let x1 = x0 + rect.width as f32;
    let y1 = y0 + rect.height as f32;
    let expanded = Rect::new(
        rect.x.saturating_sub(1),
        rect.y.saturating_sub(1),
        rect.width.saturating_add(2),
        rect.height.saturating_add(2),
    );
    let Some(clip) = expanded.intersect(surface.bounds()) else {
        return;
    };
    let inner_x0 = x0 + inset;
    let inner_y0 = y0 + inset;
    let inner_x1 = x1 - inset;
    let inner_y1 = y1 - inset;
    let inner_radius = (radius - inset).max(0.0);
    let has_inner = inner_x1 > inner_x0 && inner_y1 > inner_y0;
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    for py in clip.y..clip.bottom() {
        for px in clip.x..clip.right() {
            let outer = rounded_coverage(px, py, x0, y0, x1, y1, radius);
            if outer <= 0.0 {
                continue;
            }
            let inner = if has_inner {
                rounded_coverage(px, py, inner_x0, inner_y0, inner_x1, inner_y1, inner_radius)
            } else {
                0.0
            };
            paint_fill_and_outline_pixel(
                pixels,
                surface_width,
                selection,
                Point::new(px, py),
                fill_color,
                outline_color,
                outer,
                inner,
            );
        }
    }
}

/// Paint a filled ellipse with `fill_color` and an outline with
/// `outline_color` of `stroke_width` pixels in a single pass.
///
/// When `stroke_width` consumes the entire interior (`inner_x <= 0` or
/// `inner_y <= 0`), the whole ellipse is painted with `outline_color`.
pub fn paint_ellipse_with_outline(
    surface: &mut Surface,
    selection: Option<&Selection>,
    rect: Rect,
    fill_color: Rgba8,
    outline_color: Rgba8,
    stroke_width: f32,
) {
    if rect.is_empty() || surface.is_empty() || (fill_color.a == 0 && outline_color.a == 0) {
        return;
    }
    let inset = sanitize_stroke_width(stroke_width);
    let Some(clip) = rect.intersect(surface.bounds()) else {
        return;
    };
    let center_x = rect.x as f32 + rect.width as f32 / 2.0;
    let center_y = rect.y as f32 + rect.height as f32 / 2.0;
    let radius_x = (rect.width as f32 / 2.0).max(1e-6);
    let radius_y = (rect.height as f32 / 2.0).max(1e-6);
    let inv_rx = 1.0 / radius_x;
    let inv_ry = 1.0 / radius_y;
    let inner_x = radius_x - inset;
    let inner_y = radius_y - inset;
    let inv_inner = (inner_x > 0.0 && inner_y > 0.0).then_some((1.0 / inner_x, 1.0 / inner_y));

    const SAMPLES: usize = 4;
    const OFFSETS: [f32; SAMPLES] = [0.125, 0.375, 0.625, 0.875];
    let inv_samples = 1.0 / (SAMPLES * SAMPLES) as f32;
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    for py in clip.y..clip.bottom() {
        let py0 = py as f32;
        let py1 = py0 + 1.0;
        let dy0 = (py0 - center_y) * inv_ry;
        let dy1 = (py1 - center_y) * inv_ry;
        let dy0_sq = dy0 * dy0;
        let dy1_sq = dy1 * dy1;
        let min_dy_sq = if py0 < center_y && center_y < py1 {
            0.0
        } else {
            dy0_sq.min(dy1_sq)
        };
        let max_dy_sq = dy0_sq.max(dy1_sq);
        let max_idy_sq = inv_inner.map(|(_, inv_iy)| {
            let idy0 = (py0 - center_y) * inv_iy;
            let idy1 = (py1 - center_y) * inv_iy;
            (idy0 * idy0).max(idy1 * idy1)
        });

        let mut sample_dy_sq = [0.0f32; SAMPLES];
        let mut sample_idy_sq = [0.0f32; SAMPLES];
        for s in 0..SAMPLES {
            let fy = py0 + OFFSETS[s];
            let dy = (fy - center_y) * inv_ry;
            sample_dy_sq[s] = dy * dy;
            if let Some((_, inv_iy)) = inv_inner {
                let idy = (fy - center_y) * inv_iy;
                sample_idy_sq[s] = idy * idy;
            }
        }

        for px in clip.x..clip.right() {
            let px0 = px as f32;
            let px1 = px0 + 1.0;
            let dx0 = (px0 - center_x) * inv_rx;
            let dx1 = (px1 - center_x) * inv_rx;
            let dx0_sq = dx0 * dx0;
            let dx1_sq = dx1 * dx1;
            let min_dx_sq = if px0 < center_x && center_x < px1 {
                0.0
            } else {
                dx0_sq.min(dx1_sq)
            };
            if min_dx_sq + min_dy_sq > 1.0 {
                continue;
            }

            let (outer_cov, inner_cov) =
                if let (Some((inv_ix, _)), Some(max_idy_sq)) = (inv_inner, max_idy_sq) {
                    let idx0 = (px0 - center_x) * inv_ix;
                    let idx1 = (px1 - center_x) * inv_ix;
                    let max_idx_sq = (idx0 * idx0).max(idx1 * idx1);
                    if max_idx_sq + max_idy_sq <= 1.0 {
                        (1.0, 1.0)
                    } else {
                        let mut sample_dx_sq = [0.0f32; SAMPLES];
                        let mut sample_idx_sq = [0.0f32; SAMPLES];
                        for s in 0..SAMPLES {
                            let fx = px0 + OFFSETS[s];
                            let dx = (fx - center_x) * inv_rx;
                            sample_dx_sq[s] = dx * dx;
                            let idx = (fx - center_x) * inv_ix;
                            sample_idx_sq[s] = idx * idx;
                        }
                        let mut outer_hits = 0u32;
                        let mut inner_hits = 0u32;
                        for sy in 0..SAMPLES {
                            let dy_sq = sample_dy_sq[sy];
                            let idy_sq = sample_idy_sq[sy];
                            for sx in 0..SAMPLES {
                                if sample_dx_sq[sx] + dy_sq > 1.0 {
                                    continue;
                                }
                                outer_hits += 1;
                                if sample_idx_sq[sx] + idy_sq <= 1.0 {
                                    inner_hits += 1;
                                }
                            }
                        }
                        if outer_hits == 0 {
                            continue;
                        }
                        (
                            outer_hits as f32 * inv_samples,
                            inner_hits as f32 * inv_samples,
                        )
                    }
                } else if dx0_sq.max(dx1_sq) + max_dy_sq <= 1.0 {
                    (1.0, 0.0)
                } else {
                    let mut sample_dx_sq = [0.0f32; SAMPLES];
                    for s in 0..SAMPLES {
                        let fx = px0 + OFFSETS[s];
                        let dx = (fx - center_x) * inv_rx;
                        sample_dx_sq[s] = dx * dx;
                    }
                    let mut outer_hits = 0u32;
                    for &dy_sq in &sample_dy_sq {
                        for &dx_sq in &sample_dx_sq {
                            if dx_sq + dy_sq <= 1.0 {
                                outer_hits += 1;
                            }
                        }
                    }
                    if outer_hits == 0 {
                        continue;
                    }
                    (outer_hits as f32 * inv_samples, 0.0)
                };

            paint_fill_and_outline_pixel(
                pixels,
                surface_width,
                selection,
                Point::new(px, py),
                fill_color,
                outline_color,
                outer_cov,
                inner_cov,
            );
        }
    }
}

/// Paint a filled freeform polygon with `fill_color` and stroke its edges with
/// `outline_color` of `stroke_width` pixels in a single pass.
///
/// Combines the polygon interior coverage and closed-edge SDF coverage so
/// semi-transparent `outline_color` never blends over `fill_color` and vertices
/// never double-blend.
pub fn paint_polygon_shape_with_outline(
    surface: &mut Surface,
    selection: Option<&Selection>,
    points: &[Point],
    fill_color: Rgba8,
    outline_color: Rgba8,
    stroke_width: f32,
) -> Option<Rect> {
    if points.len() < 3 || surface.is_empty() || (fill_color.a == 0 && outline_color.a == 0) {
        return None;
    }
    let width = sanitize_stroke_width(stroke_width);
    let half = width / 2.0;
    let reach = f64::from(half) + 1.0;

    let max_surface_x = i64::from(surface.width()) - 1;
    let max_surface_y = i64::from(surface.height()) - 1;

    let mut min_x = i64::MAX;
    let mut max_x = i64::MIN;
    let mut min_y = i64::MAX;
    let mut max_y = i64::MIN;
    for p in points {
        let px = f64::from(p.x) + 0.5;
        let py = f64::from(p.y) + 0.5;
        min_x = min_x.min((px - reach).floor() as i64);
        max_x = max_x.max((px + reach).ceil() as i64);
        min_y = min_y.min((py - reach).floor() as i64);
        max_y = max_y.max((py + reach).ceil() as i64);
    }
    let x0 = min_x.max(0);
    let x1 = max_x.min(max_surface_x);
    let y0 = min_y.max(0);
    let y1 = max_y.min(max_surface_y);
    if x1 < x0 || y1 < y0 {
        return None;
    }

    let clip_w = (x1 - x0 + 1) as usize;
    let clip_h = (y1 - y0 + 1) as usize;
    let clip = Rect::new(x0 as i32, y0 as i32, clip_w as u32, clip_h as u32);
    let fill_mask = rasterize_polygon_local(points, clip);
    let mut min_dist_sq = vec![f32::INFINITY; clip_w * clip_h];

    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        let start_x = a.x as f32 + 0.5;
        let start_y = a.y as f32 + 0.5;
        let end_x = b.x as f32 + 0.5;
        let end_y = b.y as f32 + 0.5;
        let sx0 = ((f64::from(start_x.min(end_x)) - reach).floor() as i64).max(x0);
        let sx1 = ((f64::from(start_x.max(end_x)) + reach).ceil() as i64).min(x1);
        let sy0 = ((f64::from(start_y.min(end_y)) - reach).floor() as i64).max(y0);
        let sy1 = ((f64::from(start_y.max(end_y)) + reach).ceil() as i64).min(y1);
        if sx1 < sx0 || sy1 < sy0 {
            continue;
        }
        let vx = end_x - start_x;
        let vy = end_y - start_y;
        let len_sq = vx * vx + vy * vy;
        let inv_len_sq = if len_sq <= f32::EPSILON {
            0.0
        } else {
            1.0 / len_sq
        };
        for py in sy0..=sy1 {
            let row = (py - y0) as usize * clip_w;
            let center_y = py as f32 + 0.5;
            for px in sx0..=sx1 {
                let center_x = px as f32 + 0.5;
                let d_sq = distance_to_segment_sq(
                    center_x, center_y, start_x, start_y, vx, vy, inv_len_sq,
                );
                let idx = row + (px - x0) as usize;
                if d_sq < min_dist_sq[idx] {
                    min_dist_sq[idx] = d_sq;
                }
            }
        }
    }

    let max_stroke_dist = half + 0.5;
    let max_stroke_dist_sq = max_stroke_dist * max_stroke_dist;
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    let mut dirty_min_x = i32::MAX;
    let mut dirty_max_x = i32::MIN;
    let mut dirty_min_y = i32::MAX;
    let mut dirty_max_y = i32::MIN;
    for py in y0..=y1 {
        let row = (py - y0) as usize * clip_w;
        for px in x0..=x1 {
            let idx = row + (px - x0) as usize;
            let fill_cov = f32::from(fill_mask[idx]) / 255.0;
            let d_sq = min_dist_sq[idx];
            let stroke_cov = if d_sq < max_stroke_dist_sq {
                (max_stroke_dist - d_sq.sqrt()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let outer = fill_cov.max(stroke_cov);
            if outer <= 0.0 {
                continue;
            }
            let inner = (outer - stroke_cov).clamp(0.0, outer);
            let point = Point::new(px as i32, py as i32);
            if paint_fill_and_outline_pixel(
                pixels,
                surface_width,
                selection,
                point,
                fill_color,
                outline_color,
                outer,
                inner,
            ) {
                dirty_min_x = dirty_min_x.min(point.x);
                dirty_max_x = dirty_max_x.max(point.x);
                dirty_min_y = dirty_min_y.min(point.y);
                dirty_max_y = dirty_max_y.max(point.y);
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

/// Composite disjoint fill (`inner`) and outline (`outer - inner`) area
/// fractions onto a single pixel without bleeding fill color into anti-aliased
/// outline edges or double-counting edge alpha.
#[allow(clippy::too_many_arguments)]
fn paint_fill_and_outline_pixel(
    pixels: &mut [Rgba8],
    surface_width: u32,
    selection: Option<&Selection>,
    point: Point,
    fill_color: Rgba8,
    outline_color: Rgba8,
    outer: f32,
    inner: f32,
) -> bool {
    let outer = outer.clamp(0.0, 1.0);
    let inner = inner.clamp(0.0, outer);
    let outline_cov = (outer - inner).clamp(0.0, 1.0);
    let a_fill = inner * (f32::from(fill_color.a) / 255.0);
    let a_out = outline_cov * (f32::from(outline_color.a) / 255.0);
    let a_total = (a_fill + a_out).clamp(0.0, 1.0);
    if a_total <= 0.0 {
        return false;
    }
    let blend_ch = |fc: u8, oc: u8| -> u8 {
        ((f32::from(fc) * a_fill + f32::from(oc) * a_out) / a_total)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    let combined = Rgba8::new(
        blend_ch(fill_color.r, outline_color.r),
        blend_ch(fill_color.g, outline_color.g),
        blend_ch(fill_color.b, outline_color.b),
        255,
    );
    paint_pixel_slice(pixels, surface_width, selection, point, combined, a_total)
}

/// Paint a stroked line filled with `fill_color` and bordered by
/// `outline_color` at `stroke_width` pixels.
pub fn paint_line_shape_with_outline(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    fill_color: Rgba8,
    outline_color: Rgba8,
    stroke_width: f32,
) -> Option<Rect> {
    if surface.is_empty() || (fill_color.a == 0 && outline_color.a == 0) {
        return None;
    }
    let width = sanitize_stroke_width(stroke_width);
    let half = width / 2.0;
    let start_x = from.x as f32 + 0.5;
    let start_y = from.y as f32 + 0.5;
    let end_x = to.x as f32 + 0.5;
    let end_y = to.y as f32 + 0.5;

    let reach = f64::from(half) + 1.0;
    let min_x = (f64::from(start_x.min(end_x)) - reach).floor() as i64;
    let max_x = (f64::from(start_x.max(end_x)) + reach).ceil() as i64;
    let min_y = (f64::from(start_y.min(end_y)) - reach).floor() as i64;
    let max_y = (f64::from(start_y.max(end_y)) + reach).ceil() as i64;
    let x0 = min_x.max(0);
    let x1 = max_x.min(i64::from(surface.width()) - 1);
    let y0 = min_y.max(0);
    let y1 = max_y.min(i64::from(surface.height()) - 1);
    if x1 < x0 || y1 < y0 {
        return None;
    }
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    let mut dirty: Option<Rect> = None;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let center_x = px as f32 + 0.5;
            let center_y = py as f32 + 0.5;
            let distance = distance_to_segment(center_x, center_y, start_x, start_y, end_x, end_y);
            let outer = (half + 0.5 - distance).clamp(0.0, 1.0);
            if outer <= 0.0 {
                continue;
            }
            let inner = if width > 2.0 {
                (half - 1.0 + 0.5 - distance).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let point = Point::new(px as i32, py as i32);
            if paint_fill_and_outline_pixel(
                pixels,
                surface_width,
                selection,
                point,
                fill_color,
                outline_color,
                outer,
                inner,
            ) {
                let pixel = Rect::new(point.x, point.y, 1, 1);
                dirty = Some(match dirty {
                    Some(acc) => acc.union(pixel).unwrap_or(acc),
                    None => pixel,
                });
            }
        }
    }
    dirty
}

/// Paint a multi-segment polyline with a single seamless signed-distance pass.
///
/// Computes per-pixel maximum outer/inner capsule coverage across all segments
/// simultaneously so joints and curves never double-blend or show internal
/// rounded caps inside hollow outlines.
///
/// - [`ShapeStyle::Filled`]: blends `fill_color` with outer coverage.
/// - [`ShapeStyle::Outline`]: blends `fill_color` with hollow ring coverage
///   `(outer - inner)` when `stroke_width > 2.0`, or solid `outer` otherwise.
/// - [`ShapeStyle::FilledAndOutline`]: composites `fill_color` inside `inner`
///   and `outline_color` along `(outer - inner)` in one pass.
///
/// Returns the tight dirty [`Rect`] union of touched pixels, or `None` when
/// nothing was painted.
#[allow(clippy::too_many_arguments)]
pub fn paint_polyline_styled(
    surface: &mut Surface,
    selection: Option<&Selection>,
    points: &[Point],
    fill_color: Rgba8,
    outline_color: Rgba8,
    style: ShapeStyle,
    stroke_width: f32,
) -> Option<Rect> {
    if surface.is_empty() || points.len() < 2 {
        return None;
    }
    let has_visible_color = match style {
        ShapeStyle::Filled | ShapeStyle::Outline => fill_color.a > 0,
        ShapeStyle::FilledAndOutline => fill_color.a > 0 || outline_color.a > 0,
    };
    if !has_visible_color {
        return None;
    }
    if points.len() == 2 {
        return match style {
            ShapeStyle::Filled => paint_line_shape_dirty(
                surface,
                selection,
                points[0],
                points[1],
                fill_color,
                stroke_width,
            ),
            ShapeStyle::Outline => paint_line_shape_dirty_style(
                surface,
                selection,
                points[0],
                points[1],
                fill_color,
                stroke_width,
                ShapeStyle::Outline,
            ),
            ShapeStyle::FilledAndOutline => paint_line_shape_with_outline(
                surface,
                selection,
                points[0],
                points[1],
                fill_color,
                outline_color,
                stroke_width,
            ),
        };
    }

    let width = sanitize_stroke_width(stroke_width);
    let half = width / 2.0;
    let reach = f64::from(half) + 1.0;
    let max_surface_x = i64::from(surface.width()) - 1;
    let max_surface_y = i64::from(surface.height()) - 1;

    let mut min_x = i64::MAX;
    let mut max_x = i64::MIN;
    let mut min_y = i64::MAX;
    let mut max_y = i64::MIN;
    for p in points {
        let px = f64::from(p.x) + 0.5;
        let py = f64::from(p.y) + 0.5;
        min_x = min_x.min((px - reach).floor() as i64);
        max_x = max_x.max((px + reach).ceil() as i64);
        min_y = min_y.min((py - reach).floor() as i64);
        max_y = max_y.max((py + reach).ceil() as i64);
    }
    let x0 = min_x.max(0);
    let x1 = max_x.min(max_surface_x);
    let y0 = min_y.max(0);
    let y1 = max_y.min(max_surface_y);
    if x1 < x0 || y1 < y0 {
        return None;
    }

    let clip_w = (x1 - x0 + 1) as usize;
    let clip_h = (y1 - y0 + 1) as usize;
    let needs_inner = style != ShapeStyle::Filled && width > 2.0;
    let mut min_dist_sq = vec![f32::INFINITY; clip_w * clip_h];

    for pair in points.windows(2) {
        let start_x = pair[0].x as f32 + 0.5;
        let start_y = pair[0].y as f32 + 0.5;
        let end_x = pair[1].x as f32 + 0.5;
        let end_y = pair[1].y as f32 + 0.5;
        let sx0 = ((f64::from(start_x.min(end_x)) - reach).floor() as i64).max(x0);
        let sx1 = ((f64::from(start_x.max(end_x)) + reach).ceil() as i64).min(x1);
        let sy0 = ((f64::from(start_y.min(end_y)) - reach).floor() as i64).max(y0);
        let sy1 = ((f64::from(start_y.max(end_y)) + reach).ceil() as i64).min(y1);
        if sx1 < sx0 || sy1 < sy0 {
            continue;
        }
        let vx = end_x - start_x;
        let vy = end_y - start_y;
        let len_sq = vx * vx + vy * vy;
        let inv_len_sq = if len_sq <= f32::EPSILON {
            0.0
        } else {
            1.0 / len_sq
        };
        for py in sy0..=sy1 {
            let row = (py - y0) as usize * clip_w;
            let center_y = py as f32 + 0.5;
            for px in sx0..=sx1 {
                let center_x = px as f32 + 0.5;
                let d_sq = distance_to_segment_sq(
                    center_x, center_y, start_x, start_y, vx, vy, inv_len_sq,
                );
                let idx = row + (px - x0) as usize;
                if d_sq < min_dist_sq[idx] {
                    min_dist_sq[idx] = d_sq;
                }
            }
        }
    }

    let max_dist = half + 0.5;
    let max_dist_sq = max_dist * max_dist;
    let surface_width = surface.width();
    let pixels = surface.pixels_mut();
    let mut dirty_min_x = i32::MAX;
    let mut dirty_max_x = i32::MIN;
    let mut dirty_min_y = i32::MAX;
    let mut dirty_max_y = i32::MIN;
    for py in y0..=y1 {
        let row = (py - y0) as usize * clip_w;
        for px in x0..=x1 {
            let idx = row + (px - x0) as usize;
            let d_sq = min_dist_sq[idx];
            if d_sq >= max_dist_sq {
                continue;
            }
            let dist = d_sq.sqrt();
            let outer = (max_dist - dist).clamp(0.0, 1.0);
            if outer <= 0.0 {
                continue;
            }
            let inner = if needs_inner {
                (half - 0.5 - dist).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let point = Point::new(px as i32, py as i32);
            let painted = match style {
                ShapeStyle::Filled => {
                    paint_pixel_slice(pixels, surface_width, selection, point, fill_color, outer)
                }
                ShapeStyle::Outline => {
                    let ring = (outer - inner).clamp(0.0, 1.0);
                    paint_pixel_slice(pixels, surface_width, selection, point, fill_color, ring)
                }
                ShapeStyle::FilledAndOutline => paint_fill_and_outline_pixel(
                    pixels,
                    surface_width,
                    selection,
                    point,
                    fill_color,
                    outline_color,
                    outer,
                    inner,
                ),
            };
            if painted {
                dirty_min_x = dirty_min_x.min(point.x);
                dirty_max_x = dirty_max_x.max(point.x);
                dirty_min_y = dirty_min_y.min(point.y);
                dirty_max_y = dirty_max_y.max(point.y);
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

/// Paint a styled quadratic Bézier curve from `from` to `to`.
///
/// When `bend == 0.0` or `from == to`, delegates to the straight-line styled
/// rasteriser (returning the dirty rectangle). Otherwise samples the quadratic
/// Bézier and renders it through [`paint_polyline_styled`] so outlines are
/// seamlessly hollow without internal segment caps.
pub fn paint_curve_shape_styled(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    bend: f32,
    color: Rgba8,
    options: ShapeOptions,
) -> Option<Rect> {
    let bend = sanitize_curve_bend(bend);
    let options = options.sanitized();
    if surface.is_empty() || color.a == 0 {
        return None;
    }
    if bend == 0.0 || from == to {
        return paint_line_shape_dirty_style(
            surface,
            selection,
            from,
            to,
            color,
            options.stroke_width,
            options.style,
        );
    }
    let points = curve_sample_points(from, to, bend);
    paint_polyline_styled(
        surface,
        selection,
        &points,
        color,
        color,
        options.style,
        options.stroke_width,
    )
}

/// Paint a quadratic Bézier curve filled with `fill_color` and bordered by
/// `outline_color` at `stroke_width` pixels.
#[allow(clippy::too_many_arguments)]
pub fn paint_curve_shape_with_outline(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    bend: f32,
    fill_color: Rgba8,
    outline_color: Rgba8,
    stroke_width: f32,
) -> Option<Rect> {
    let bend = sanitize_curve_bend(bend);
    if surface.is_empty() || (fill_color.a == 0 && outline_color.a == 0) {
        return None;
    }
    if bend == 0.0 || from == to {
        return paint_line_shape_with_outline(
            surface,
            selection,
            from,
            to,
            fill_color,
            outline_color,
            stroke_width,
        );
    }
    let points = curve_sample_points(from, to, bend);
    paint_polyline_styled(
        surface,
        selection,
        &points,
        fill_color,
        outline_color,
        ShapeStyle::FilledAndOutline,
        stroke_width,
    )
}

/// Arrowhead placement style for line shapes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArrowheadStyle {
    #[default]
    None,
    End,
    Both,
}

impl ArrowheadStyle {
    pub const ALL: [Self; 3] = [Self::None, Self::End, Self::Both];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::End => "End",
            Self::Both => "Both",
        }
    }
}

impl std::fmt::Display for ArrowheadStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Compute a triangular arrowhead with its apex at `tip`, pointing from `tail`
/// toward `tip`.
///
/// Returns `None` if `tip == tail`. Length is
/// `(stroke_width * 3.2 + 8.0) * size_scale.clamp(0.5, 3.0)` and half-width is
/// `0.48 * length`.
pub fn arrowhead_triangle(
    tip: Point,
    tail: Point,
    stroke_width: f32,
    size_scale: f32,
) -> Option<[Point; 3]> {
    if tip == tail {
        return None;
    }
    let dx = f64::from(tip.x) - f64::from(tail.x);
    let dy = f64::from(tip.y) - f64::from(tail.y);
    let dist = dx.hypot(dy);
    if !dist.is_finite() || dist <= 0.0 {
        return None;
    }
    let width = f64::from(sanitize_stroke_width(stroke_width));
    let scale = if size_scale.is_finite() {
        f64::from(size_scale.clamp(0.5, 3.0))
    } else {
        1.0
    };
    let length = (width * 3.2 + 8.0) * scale;
    let half_width = length * 0.48;
    let ux = dx / dist;
    let uy = dy / dist;
    let px = -uy;
    let py = ux;
    let base_x = f64::from(tip.x) - ux * length;
    let base_y = f64::from(tip.y) - uy * length;
    let wing_a = Point::new(
        (base_x + px * half_width).round() as i32,
        (base_y + py * half_width).round() as i32,
    );
    let wing_b = Point::new(
        (base_x - px * half_width).round() as i32,
        (base_y - py * half_width).round() as i32,
    );
    Some([tip, wing_a, wing_b])
}

/// Trim a polyline's ends back along its arc length so a line shaft meets
/// arrowhead bases cleanly without overlapping hollow arrowhead interiors or
/// double-blending semi-transparent paint inside the arrowhead.
///
/// - When `arrowhead == ArrowheadStyle::None` or `points.len() < 2`, returns
///   `points.to_vec()`.
/// - Computes arrowhead length
///   `L = (sanitize_stroke_width(stroke_width) * 3.2 + 8.0) * size_scale.clamp(0.5, 3.0)`
///   and trims by `0.92 * L` from the end (for [`ArrowheadStyle::End`] and
///   [`ArrowheadStyle::Both`]) and from the start (for [`ArrowheadStyle::Both`]),
///   clamping so the polyline never collapses below a minimal segment.
pub fn trim_polyline_for_arrowheads(
    points: &[Point],
    stroke_width: f32,
    arrowhead: ArrowheadStyle,
    size_scale: f32,
) -> Vec<Point> {
    if arrowhead == ArrowheadStyle::None || points.len() < 2 {
        return points.to_vec();
    }

    let mut seg_lens = Vec::with_capacity(points.len() - 1);
    let mut total_len = 0.0_f64;
    for pair in points.windows(2) {
        let dx = f64::from(pair[1].x) - f64::from(pair[0].x);
        let dy = f64::from(pair[1].y) - f64::from(pair[0].y);
        let len = dx.hypot(dy);
        seg_lens.push(len);
        total_len += len;
    }
    if !total_len.is_finite() || total_len <= 1e-6 {
        return points.to_vec();
    }

    let width = f64::from(sanitize_stroke_width(stroke_width));
    let scale = if size_scale.is_finite() {
        f64::from(size_scale.clamp(0.5, 3.0))
    } else {
        1.0
    };
    let length = (width * 3.2 + 8.0) * scale;
    let trim = length * 0.92;
    let min_remain = 1.0_f64.min(total_len);

    let (start_dist, end_dist) = match arrowhead {
        ArrowheadStyle::None => (0.0, total_len),
        ArrowheadStyle::End => {
            let trim_end = trim.min((total_len - min_remain).max(0.0));
            (0.0, (total_len - trim_end).max(min_remain.min(total_len)))
        }
        ArrowheadStyle::Both => {
            let max_each = ((total_len - min_remain) * 0.5).max(0.0);
            let t = trim.min(max_each);
            (t, (total_len - t).max(t))
        }
    };

    let round_i32 =
        |v: f64| -> i32 { v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32 };
    let point_at = |dist: f64| -> Point {
        if dist <= 0.0 {
            return points[0];
        }
        let mut acc = 0.0_f64;
        for (idx, &len) in seg_lens.iter().enumerate() {
            if len > 0.0 && acc + len >= dist {
                let t = ((dist - acc) / len).clamp(0.0, 1.0);
                let a = points[idx];
                let b = points[idx + 1];
                let x = f64::from(a.x) + (f64::from(b.x) - f64::from(a.x)) * t;
                let y = f64::from(a.y) + (f64::from(b.y) - f64::from(a.y)) * t;
                return Point::new(round_i32(x), round_i32(y));
            }
            acc += len;
        }
        *points.last().unwrap()
    };

    let start_pt = if start_dist <= 0.0 {
        points[0]
    } else {
        point_at(start_dist)
    };
    let end_pt = if end_dist >= total_len {
        *points.last().unwrap()
    } else {
        point_at(end_dist)
    };

    let mut out = Vec::with_capacity(points.len());
    out.push(start_pt);
    let mut acc = 0.0_f64;
    for (idx, &len) in seg_lens.iter().enumerate() {
        acc += len;
        if idx + 1 < points.len() - 1 && acc > start_dist + 1e-6 && acc < end_dist - 1e-6 {
            let pt = points[idx + 1];
            if out.last() != Some(&pt) {
                out.push(pt);
            }
        }
    }
    if out.last() != Some(&end_pt) || out.len() < 2 {
        out.push(end_pt);
    }
    out
}

/// Paint line arrowheads at `to` (for [`ArrowheadStyle::End`] and
/// [`ArrowheadStyle::Both`]) and at `from` (for [`ArrowheadStyle::Both`]),
/// honoring `style`.
#[allow(clippy::too_many_arguments)]
pub fn paint_line_arrowheads(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    fill_color: Rgba8,
    outline_color: Option<Rgba8>,
    style: ShapeStyle,
    stroke_width: f32,
    arrowhead: ArrowheadStyle,
    size_scale: f32,
) -> Option<Rect> {
    if arrowhead == ArrowheadStyle::None || surface.is_empty() || from == to {
        return None;
    }
    let outline = outline_color.unwrap_or(fill_color);
    let mut paint_head = |tip: Point, tail: Point| -> Option<Rect> {
        let tri = arrowhead_triangle(tip, tail, stroke_width, size_scale)?;
        match style {
            ShapeStyle::Filled => {
                paint_polygon_shape(surface, selection, &tri, fill_color, true, stroke_width)
            }
            ShapeStyle::Outline => {
                paint_polygon_shape(surface, selection, &tri, outline, false, stroke_width)
            }
            ShapeStyle::FilledAndOutline => paint_polygon_shape_with_outline(
                surface,
                selection,
                &tri,
                fill_color,
                outline,
                stroke_width,
            ),
        }
    };
    match arrowhead {
        ArrowheadStyle::None => None,
        ArrowheadStyle::End => paint_head(to, from),
        ArrowheadStyle::Both => {
            let end_dirty = paint_head(to, from);
            let start_dirty = paint_head(from, to);
            union_dirty(end_dirty, start_dirty)
        }
    }
}

/// Generate vertices for a regular polygon or star inscribed in the ellipse of
/// `rect`.
///
/// `sides` is clamped to `3..=16` and `inner_ratio` to `0.15..=1.0` (NaN falls
/// back to `1.0`). The first vertex is always at the top (`-PI / 2`). When
/// `inner_ratio >= 0.999`, emits `sides` polygon vertices; otherwise emits
/// `2 * sides` alternating outer and inner star vertices.
pub fn regular_polygon_points(rect: Rect, sides: u8, inner_ratio: f32) -> Vec<Point> {
    if rect.is_empty() {
        return Vec::new();
    }
    let sides = sides.clamp(3, 16) as usize;
    let ratio = if inner_ratio.is_nan() {
        1.0
    } else {
        inner_ratio.clamp(0.15, 1.0)
    };
    let cx = f64::from(rect.x) + f64::from(rect.width) * 0.5;
    let cy = f64::from(rect.y) + f64::from(rect.height) * 0.5;
    let rx = f64::from(rect.width) * 0.5;
    let ry = f64::from(rect.height) * 0.5;
    let start = -std::f64::consts::FRAC_PI_2;

    if ratio >= 0.999 {
        let mut points = Vec::with_capacity(sides);
        for index in 0..sides {
            let angle = start + (index as f64) * std::f64::consts::TAU / (sides as f64);
            let (sin, cos) = angle.sin_cos();
            points.push(Point::new(
                (cx + rx * cos).round() as i32,
                (cy + ry * sin).round() as i32,
            ));
        }
        points
    } else {
        let count = sides * 2;
        let inner = f64::from(ratio);
        let mut points = Vec::with_capacity(count);
        for index in 0..count {
            let angle = start + (index as f64) * std::f64::consts::TAU / (count as f64);
            let scale = if index % 2 == 0 { 1.0 } else { inner };
            let (sin, cos) = angle.sin_cos();
            points.push(Point::new(
                (cx + rx * scale * cos).round() as i32,
                (cy + ry * scale * sin).round() as i32,
            ));
        }
        points
    }
}

/// Line interpolation mode for multi-point paths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathLineMode {
    #[default]
    Straight,
    Smooth,
}

impl PathLineMode {
    pub const ALL: [Self; 2] = [Self::Straight, Self::Smooth];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Straight => "Straight",
            Self::Smooth => "Smooth curve",
        }
    }
}

impl std::fmt::Display for PathLineMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Angle constraint mode for path segments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathAngleMode {
    #[default]
    Free,
    Snap45,
    Orthogonal,
}

impl PathAngleMode {
    pub const ALL: [Self; 3] = [Self::Free, Self::Snap45, Self::Orthogonal];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Snap45 => "45°",
            Self::Orthogonal => "90° (Ortho)",
        }
    }
}

impl std::fmt::Display for PathAngleMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Sample a multi-point path into a rasterisable polyline.
///
/// - [`PathLineMode::Straight`] returns `points` as-is, appending `points[0]`
///   when `closed && points.len() >= 3` and the path does not already end at
///   `points[0]`.
/// - [`PathLineMode::Smooth`] evaluates a smooth cubic Catmull-Rom spline
///   passing through every control point with tangent scale `smoothness`
///   (clamped to `0.0..=1.0`; non-finite defaults to `0.5`). At `0.5` this is
///   the classic Catmull-Rom spline (`0.5 * (p_{i+1} - p_{i-1})`); values
///   `<= 0.001` or paths with fewer than 3 control points fall back to straight
///   segments. Consecutive identical rounded [`Point`]s are deduplicated while
///   preserving exact start and end points.
pub fn sample_path_points(
    points: &[Point],
    mode: PathLineMode,
    smoothness: f32,
    closed: bool,
) -> Vec<Point> {
    if points.len() < 2 {
        return points.to_vec();
    }

    let straight = || {
        let mut out = points.to_vec();
        if closed && points.len() >= 3 && out.last() != Some(&points[0]) {
            out.push(points[0]);
        }
        out
    };

    if mode == PathLineMode::Straight {
        return straight();
    }

    let smoothness = if smoothness.is_finite() {
        smoothness.clamp(0.0, 1.0)
    } else {
        0.5
    };
    if points.len() == 2 || smoothness <= 0.001 {
        return straight();
    }

    // Avoid a degenerate zero-length closing span if the caller already
    // appended the opening point on a closed loop.
    let ctrl = if closed && points.len() > 3 && points.last() == Some(&points[0]) {
        &points[..points.len() - 1]
    } else {
        points
    };
    let n = ctrl.len();
    if n < 3 {
        return straight();
    }

    let blend = if smoothness <= 0.5 {
        f64::from(smoothness) * 2.0
    } else {
        1.0 + (f64::from(smoothness) - 0.5) * 0.8
    };
    let span_count = if closed { n } else { n - 1 };
    let mut out = Vec::with_capacity(span_count * 16 + 1);
    out.push(ctrl[0]);

    let as_f64 = |p: Point| (f64::from(p.x), f64::from(p.y));
    let round_i32 =
        |v: f64| -> i32 { v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32 };

    for i in 0..span_count {
        let p1_pt = ctrl[i];
        let p2_pt = ctrl[(i + 1) % n];
        let (x1, y1) = as_f64(p1_pt);
        let (x2, y2) = as_f64(p2_pt);

        let (x0, y0) = if closed {
            as_f64(ctrl[(i + n - 1) % n])
        } else if i == 0 {
            (2.0 * x1 - x2, 2.0 * y1 - y2)
        } else {
            as_f64(ctrl[i - 1])
        };

        let (x3, y3) = if closed {
            as_f64(ctrl[(i + 2) % n])
        } else if i + 2 >= n {
            (2.0 * x2 - x1, 2.0 * y2 - y1)
        } else {
            as_f64(ctrl[i + 2])
        };

        // Centripetal Catmull-Rom (alpha = 0.5): knot spacing dt = |p_{i+1} - p_i|^0.5.
        let chord_x = x2 - x1;
        let chord_y = y2 - y1;
        let chord_len = chord_x.hypot(chord_y);
        let dt0 = (x1 - x0).hypot(y1 - y0).sqrt().max(1e-4);
        let dt1 = chord_len.sqrt().max(1e-4);
        let dt2 = (x3 - x2).hypot(y3 - y2).sqrt().max(1e-4);

        let m1_cr_x = dt1 * ((x1 - x0) / dt0 - (x2 - x0) / (dt0 + dt1) + chord_x / dt1);
        let m1_cr_y = dt1 * ((y1 - y0) / dt0 - (y2 - y0) / (dt0 + dt1) + chord_y / dt1);
        let m2_cr_x = dt1 * (chord_x / dt1 - (x3 - x1) / (dt1 + dt2) + (x3 - x2) / dt2);
        let m2_cr_y = dt1 * (chord_y / dt1 - (y3 - y1) / (dt1 + dt2) + (y3 - y2) / dt2);

        let m1x = chord_x + (m1_cr_x - chord_x) * blend;
        let m1y = chord_y + (m1_cr_y - chord_y) * blend;
        let m2x = chord_x + (m2_cr_x - chord_x) * blend;
        let m2y = chord_y + (m2_cr_y - chord_y) * blend;

        let steps = if chord_len.is_finite() {
            (chord_len / 3.0).ceil().clamp(8.0, 256.0) as usize
        } else {
            256
        };

        for step in 1..=steps {
            let pt = if step == steps {
                p2_pt
            } else {
                let t = step as f64 / steps as f64;
                let t2 = t * t;
                let t3 = t2 * t;
                let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
                let h10 = t3 - 2.0 * t2 + t;
                let h01 = -2.0 * t3 + 3.0 * t2;
                let h11 = t3 - t2;
                let x = h00 * x1 + h10 * m1x + h01 * x2 + h11 * m2x;
                let y = h00 * y1 + h10 * m1y + h01 * y2 + h11 * m2y;
                Point::new(round_i32(x), round_i32(y))
            };
            if out.last() != Some(&pt) {
                out.push(pt);
            }
        }
    }

    let expected_end = if closed { ctrl[0] } else { ctrl[n - 1] };
    if out.last() != Some(&expected_end) || out.len() < 2 {
        out.push(expected_end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(surface: &Surface, x: i32, y: i32) -> u8 {
        surface.get(Point::new(x, y)).map_or(0, |p| p.a)
    }

    #[test]
    fn shape_style_and_options_metadata() {
        assert_eq!(ShapeStyle::ALL.len(), ShapeStyle::COUNT);
        assert_eq!(ShapeStyle::COUNT, 3);
        assert_eq!(ShapeStyle::default(), ShapeStyle::Filled);
        assert_eq!(ShapeStyle::Filled.label(), "Filled");
        assert_eq!(format!("{}", ShapeStyle::Outline), "Outline");
        assert_eq!(
            format!("{}", ShapeStyle::FilledAndOutline),
            "Filled + Outline"
        );
        assert_eq!(ShapeOptions::default(), ShapeOptions::filled());
        assert_eq!(ShapeOptions::default().stroke_width, 1.0);
        assert_eq!(
            ShapeOptions::filled_and_outline(4.0),
            ShapeOptions {
                style: ShapeStyle::FilledAndOutline,
                stroke_width: 4.0,
            }
        );
        for style in ShapeStyle::ALL {
            let json = serde_json::to_string(&style).unwrap();
            assert_eq!(serde_json::from_str::<ShapeStyle>(&json).unwrap(), style);
        }
        assert_eq!(
            serde_json::to_string(&ShapeStyle::Outline).unwrap(),
            "\"outline\""
        );
        assert_eq!(
            serde_json::to_string(&ShapeStyle::FilledAndOutline).unwrap(),
            "\"filled_and_outline\""
        );
        assert_eq!(
            serde_json::to_string(&ShapeOptions::outline(3.0)).unwrap(),
            "{\"style\":\"outline\",\"stroke_width\":3.0}"
        );
        assert_eq!(
            serde_json::to_string(&ShapeOptions::filled_and_outline(2.0)).unwrap(),
            "{\"style\":\"filled_and_outline\",\"stroke_width\":2.0}"
        );
    }

    #[test]
    fn stroke_width_is_sanitized() {
        assert_eq!(sanitize_stroke_width(f32::NAN), 1.0);
        assert_eq!(sanitize_stroke_width(0.0), 1.0);
        assert_eq!(sanitize_stroke_width(-5.0), 1.0);
        assert_eq!(sanitize_stroke_width(0.5), 1.0);
        assert_eq!(sanitize_stroke_width(3.5), 3.5);
        assert_eq!(sanitize_stroke_width(f32::INFINITY), MAX_STROKE_WIDTH);
        assert_eq!(
            ShapeOptions::outline(f32::NAN).sanitized().stroke_width,
            1.0
        );
    }

    #[test]
    fn filled_rect_paints_exact_pixels() {
        let mut surface = Surface::transparent(8, 8);
        paint_rect(
            &mut surface,
            None,
            Rect::new(2, 2, 3, 2),
            Rgba8::RED,
            ShapeOptions::filled(),
        );
        for y in 0..8 {
            for x in 0..8 {
                let inside = (2..5).contains(&x) && (2..4).contains(&y);
                let expected = if inside {
                    Rgba8::RED
                } else {
                    Rgba8::TRANSPARENT
                };
                assert_eq!(
                    surface.get(Point::new(x, y)),
                    Some(expected),
                    "pixel ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn filled_rect_respects_color_alpha_and_selection() {
        let mut surface = Surface::transparent(8, 8);
        let selection = Selection::rectangle(8, 8, Rect::new(0, 0, 4, 8));
        paint_rect(
            &mut surface,
            Some(&selection),
            Rect::new(0, 0, 8, 8),
            Rgba8::new(10, 20, 30, 128),
            ShapeOptions::filled(),
        );
        let inside = surface.get(Point::new(1, 1)).unwrap();
        assert_eq!(inside.a, 128);
        assert_eq!((inside.r, inside.g, inside.b), (10, 20, 30));
        assert_eq!(alpha_at(&surface, 5, 1), 0, "outside selection");
    }

    #[test]
    fn outlined_rect_paints_only_the_border() {
        let mut surface = Surface::transparent(10, 10);
        paint_rect(
            &mut surface,
            None,
            Rect::new(1, 1, 6, 6),
            Rgba8::WHITE,
            ShapeOptions::outline(2.0),
        );
        // Pixel index 1..=6 is the rectangle; stroke 2 covers a 2px frame.
        assert_eq!(alpha_at(&surface, 1, 1), 255, "corner");
        assert_eq!(alpha_at(&surface, 2, 2), 255, "border interior");
        assert_eq!(alpha_at(&surface, 3, 3), 0, "interior is hollow");
        assert_eq!(alpha_at(&surface, 0, 0), 0, "outside");
        assert_eq!(alpha_at(&surface, 4, 1), 255, "top edge");
        assert_eq!(alpha_at(&surface, 1, 4), 255, "left edge");
        assert_eq!(alpha_at(&surface, 6, 6), 255, "bottom-right corner");
    }

    #[test]
    fn outlined_rect_with_fractional_stroke_is_anti_aliased() {
        let mut surface = Surface::transparent(8, 8);
        paint_rect(
            &mut surface,
            None,
            Rect::new(1, 1, 6, 6),
            Rgba8::WHITE,
            ShapeOptions::outline(1.5),
        );
        // Inner rectangle starts at 2.5, so pixel 2 is half covered.
        let edge = alpha_at(&surface, 2, 3);
        assert!((100..=160).contains(&edge), "fractional stroke edge {edge}");
        assert_eq!(alpha_at(&surface, 3, 3), 0, "interior hollow");
        assert_eq!(alpha_at(&surface, 1, 3), 255, "outer stroke full");
    }

    #[test]
    fn filled_ellipse_has_soft_edges() {
        let mut surface = Surface::transparent(11, 11);
        paint_ellipse(
            &mut surface,
            None,
            Rect::new(0, 0, 11, 11),
            Rgba8::WHITE,
            ShapeOptions::filled(),
        );
        assert_eq!(alpha_at(&surface, 5, 5), 255, "centre");
        assert_eq!(alpha_at(&surface, 0, 0), 0, "corner outside");
        assert_eq!(alpha_at(&surface, 10, 10), 0, "corner outside");
        let has_aa = surface.pixels().iter().any(|p| p.a > 0 && p.a < 255);
        assert!(has_aa, "ellipse edge must be anti-aliased");
        assert!(surface.pixels().iter().any(|p| p.a == 255));
    }

    #[test]
    fn outlined_ellipse_is_hollow() {
        let mut surface = Surface::transparent(15, 15);
        paint_ellipse(
            &mut surface,
            None,
            Rect::new(0, 0, 15, 15),
            Rgba8::WHITE,
            ShapeOptions::outline(2.0),
        );
        assert_eq!(alpha_at(&surface, 7, 7), 0, "centre is hollow");
        assert_eq!(alpha_at(&surface, 7, 0), 255, "top edge of the ring");
        assert_eq!(alpha_at(&surface, 0, 0), 0, "corner outside");
        assert!(surface.pixels().iter().any(|p| p.a > 0));
    }

    #[test]
    fn thick_ellipse_and_line_outlines_never_silently_become_filled() {
        let mut ellipse = Surface::transparent(8, 8);
        paint_ellipse(
            &mut ellipse,
            None,
            Rect::new(1, 1, 6, 6),
            Rgba8::WHITE,
            ShapeOptions::outline(20.0),
        );
        assert!(ellipse.pixels().iter().all(|p| p.a == 0));
        let mut filled = Surface::transparent(8, 8);
        paint_ellipse(
            &mut filled,
            None,
            Rect::new(1, 1, 6, 6),
            Rgba8::WHITE,
            ShapeOptions::filled(),
        );
        assert!(filled.pixels().iter().any(|p| p.a > 0));

        let from = Point::new(1, 4);
        let to = Point::new(10, 4);
        let mut line = Surface::transparent(12, 9);
        paint_line_shape_styled(
            &mut line,
            None,
            from,
            to,
            Rgba8::WHITE,
            ShapeOptions::outline(5.0),
        );
        assert_eq!(line.get(Point::new(5, 4)).unwrap().a, 0);
        assert!(line.pixels().iter().any(|p| p.a > 0));
        let mut solid = Surface::transparent(12, 9);
        paint_line_shape_styled(
            &mut solid,
            None,
            from,
            to,
            Rgba8::WHITE,
            ShapeOptions {
                style: ShapeStyle::Filled,
                stroke_width: 5.0,
            },
        );
        assert!(solid.get(Point::new(5, 4)).unwrap().a > 0);
    }

    #[test]
    fn ellipse_handles_tiny_and_degenerate_rects() {
        let mut surface = Surface::transparent(4, 4);
        paint_ellipse(
            &mut surface,
            None,
            Rect::new(0, 0, 0, 4),
            Rgba8::WHITE,
            ShapeOptions::filled(),
        );
        assert!(surface.pixels().iter().all(|p| p.a == 0), "empty rect");
        paint_ellipse(
            &mut surface,
            None,
            Rect::new(1, 1, 1, 1),
            Rgba8::WHITE,
            ShapeOptions::filled(),
        );
        assert!(alpha_at(&surface, 1, 1) > 0, "1x1 ellipse paints its pixel");
    }

    #[test]
    fn line_paints_the_expected_width() {
        let mut surface = Surface::transparent(12, 12);
        paint_line_shape(
            &mut surface,
            None,
            Point::new(1, 5),
            Point::new(8, 5),
            Rgba8::WHITE,
            1.0,
        );
        for x in 0..12 {
            let expected = if (1..=8).contains(&x) { 255 } else { 0 };
            assert_eq!(alpha_at(&surface, x, 5), expected, "row 5, x={x}");
        }
        for y in [4, 6] {
            assert!(
                (0..12).all(|x| alpha_at(&surface, x, y) == 0),
                "width 1 must not bleed into row {y}"
            );
        }

        let mut wide = Surface::transparent(12, 12);
        paint_line_shape(
            &mut wide,
            None,
            Point::new(1, 5),
            Point::new(8, 5),
            Rgba8::WHITE,
            3.0,
        );
        for y in 4..=6 {
            assert_eq!(alpha_at(&wide, 4, y), 255, "width 3 covers row {y}");
        }
        for y in [3, 7] {
            assert_eq!(alpha_at(&wide, 4, y), 0, "width 3 stops before row {y}");
        }
    }

    #[test]
    fn zero_length_line_paints_a_dot() {
        let mut surface = Surface::transparent(5, 5);
        paint_line_shape(
            &mut surface,
            None,
            Point::new(2, 2),
            Point::new(2, 2),
            Rgba8::WHITE,
            1.0,
        );
        assert_eq!(alpha_at(&surface, 2, 2), 255);
        assert_eq!(alpha_at(&surface, 1, 2), 0);
        assert_eq!(alpha_at(&surface, 2, 1), 0);
    }

    #[test]
    fn line_is_anti_aliased_on_a_diagonal() {
        let mut surface = Surface::transparent(10, 10);
        paint_line_shape(
            &mut surface,
            None,
            Point::new(0, 0),
            Point::new(9, 9),
            Rgba8::WHITE,
            1.0,
        );
        assert_eq!(alpha_at(&surface, 4, 4), 255);
        let partial = surface
            .pixels()
            .iter()
            .filter(|p| p.a > 0 && p.a < 255)
            .count();
        assert!(partial > 0, "diagonal line must have AA pixels");
    }

    #[test]
    fn line_respects_selection_and_color_alpha() {
        let mut surface = Surface::transparent(10, 10);
        let selection = Selection::rectangle(10, 10, Rect::new(0, 0, 5, 10));
        paint_line_shape(
            &mut surface,
            Some(&selection),
            Point::new(0, 5),
            Point::new(9, 5),
            Rgba8::new(200, 100, 50, 64),
            2.0,
        );
        let inside = surface.get(Point::new(2, 5)).unwrap();
        assert!(inside.a > 0);
        assert_eq!((inside.r, inside.g, inside.b), (200, 100, 50));
        assert_eq!(alpha_at(&surface, 7, 5), 0, "outside selection");
    }

    #[test]
    fn shapes_handle_empty_surfaces_extreme_coordinates_and_bad_widths() {
        let mut empty = Surface::transparent(0, 0);
        paint_rect(
            &mut empty,
            None,
            Rect::new(0, 0, 4, 4),
            Rgba8::WHITE,
            ShapeOptions::filled(),
        );
        paint_ellipse(
            &mut empty,
            None,
            Rect::new(0, 0, 4, 4),
            Rgba8::WHITE,
            ShapeOptions::filled(),
        );
        paint_line_shape(
            &mut empty,
            None,
            Point::ZERO,
            Point::new(3, 3),
            Rgba8::WHITE,
            2.0,
        );
        assert!(empty.pixels().is_empty());

        let mut surface = Surface::transparent(4, 4);
        // Huge / off-surface geometry must clip without panicking.
        paint_rect(
            &mut surface,
            None,
            Rect::new(-1_000_000, -1_000_000, 2_000_000, 2_000_000),
            Rgba8::WHITE,
            ShapeOptions::outline(3.0),
        );
        paint_line_shape(
            &mut surface,
            None,
            Point::new(i32::MIN, 2),
            Point::new(i32::MAX, 2),
            Rgba8::WHITE,
            1.0,
        );
        // Extreme coordinates lose f32 precision in the distance math, but the
        // stroke must still land inside the clipped bounds without panicking.
        assert!((0..4).any(|x| alpha_at(&surface, x, 2) > 0));

        let mut surface = Surface::transparent(6, 6);
        for width in [f32::NAN, 0.0, -2.0, f32::INFINITY] {
            paint_line_shape(
                &mut surface,
                None,
                Point::new(0, 3),
                Point::new(5, 3),
                Rgba8::WHITE,
                width,
            );
        }
        assert!(alpha_at(&surface, 3, 3) > 0, "sanitized widths still paint");
    }

    // -----------------------------------------------------------------------
    // Freeform polygon shapes
    // -----------------------------------------------------------------------

    fn painted(surface: &Surface) -> Vec<Point> {
        surface
            .pixels()
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel.a > 0)
            .map(|(index, _)| {
                Point::new(
                    (index % surface.width() as usize) as i32,
                    (index / surface.width() as usize) as i32,
                )
            })
            .collect()
    }

    fn triangle() -> [Point; 3] {
        [Point::new(1, 1), Point::new(8, 1), Point::new(1, 8)]
    }

    #[test]
    fn polygon_needs_three_points_and_a_real_surface() {
        let mut surface = Surface::transparent(10, 10);
        for points in [
            vec![],
            vec![Point::new(1, 1)],
            vec![Point::new(1, 1), Point::new(5, 1)],
        ] {
            assert_eq!(
                paint_polygon_shape(&mut surface, None, &points, Rgba8::WHITE, true, 1.0),
                None
            );
            assert_eq!(
                paint_polygon_shape(&mut surface, None, &points, Rgba8::WHITE, false, 1.0),
                None
            );
        }
        assert!(surface.pixels().iter().all(|pixel| pixel.a == 0));
        // Empty surface / transparent colour.
        let mut empty = Surface::transparent(0, 0);
        assert_eq!(
            paint_polygon_shape(&mut empty, None, &triangle(), Rgba8::WHITE, true, 1.0),
            None
        );
        assert_eq!(
            paint_polygon_shape(
                &mut surface,
                None,
                &triangle(),
                Rgba8::TRANSPARENT,
                true,
                1.0
            ),
            None
        );
        // Entirely off-screen polygon.
        let off_screen = [
            Point::new(-50, -50),
            Point::new(-40, -50),
            Point::new(-50, -40),
        ];
        assert_eq!(
            paint_polygon_shape(&mut surface, None, &off_screen, Rgba8::WHITE, true, 1.0),
            None
        );
    }

    #[test]
    fn polygon_fill_uses_the_polygon_mask_coverage() {
        let mut surface = Surface::transparent(10, 10);
        let dirty = paint_polygon_shape(&mut surface, None, &triangle(), Rgba8::WHITE, true, 1.0);
        let dirty = dirty.expect("triangle fill paints");
        assert!(dirty.width > 0 && dirty.height > 0);
        // Exactly the pixels of the polygon mask are painted.
        let mask = Selection::from_polygon(10, 10, &triangle());
        let mut mask_pixels: Vec<Point> = (0..10)
            .flat_map(|y| (0..10).map(move |x| Point::new(x, y)))
            .filter(|point| mask.coverage(*point) > 0)
            .collect();
        mask_pixels.sort_by_key(|p| (p.x, p.y));
        let mut painted_pixels = painted(&surface);
        painted_pixels.sort_by_key(|p| (p.x, p.y));
        assert_eq!(painted_pixels, mask_pixels);
        // Inside / outside spot checks (triangle with hypotenuse x + y = 9).
        assert_eq!(surface.get(Point::new(2, 2)).unwrap(), Rgba8::WHITE);
        assert_eq!(surface.get(Point::new(8, 8)).unwrap().a, 0);
        assert_eq!(surface.get(Point::new(7, 7)).unwrap().a, 0);
        // Fill alpha honours the source alpha on a transparent base.
        let mut soft = Surface::transparent(10, 10);
        paint_polygon_shape(
            &mut soft,
            None,
            &triangle(),
            Rgba8::opaque(10, 20, 30).with_alpha(128),
            true,
            1.0,
        );
        assert_eq!(soft.get(Point::new(2, 2)).unwrap().a, 128);
    }

    #[test]
    fn polygon_stroke_paints_all_edges_including_the_closing_one() {
        let mut surface = Surface::transparent(10, 10);
        let dirty = paint_polygon_shape(&mut surface, None, &triangle(), Rgba8::WHITE, false, 1.0);
        let dirty = dirty.expect("triangle stroke paints");
        assert!(dirty.width > 0 && dirty.height > 0);
        let points = painted(&surface);
        // The interior stays empty for a thin outline.
        assert_eq!(surface.get(Point::new(3, 3)).unwrap().a, 0);
        // Every edge has painted pixels: top (y=1), left (x=1), hypotenuse.
        assert!(points.iter().any(|p| p.y == 1 && (1..=8).contains(&p.x)));
        assert!(points.iter().any(|p| p.x == 1 && (1..=8).contains(&p.y)));
        assert!(
            points
                .iter()
                .any(|p| p.x <= 7 && p.y <= 7 && p.x + p.y >= 6)
        );
        // The closing edge (last -> first) is the left edge and is painted at
        // its midpoint.
        assert_eq!(surface.get(Point::new(1, 8)).unwrap(), Rgba8::WHITE);
        // Stroke width 3 paints more pixels than a 1px outline.
        let mut wide = Surface::transparent(10, 10);
        paint_polygon_shape(&mut wide, None, &triangle(), Rgba8::WHITE, false, 3.0);
        assert!(painted(&wide).len() > points.len());
        // Stroke width is sanitized: 0 / NaN behave like 1.
        let mut zero = Surface::transparent(10, 10);
        assert!(
            paint_polygon_shape(&mut zero, None, &triangle(), Rgba8::WHITE, false, 0.0).is_some()
        );
        let mut nan = Surface::transparent(10, 10);
        assert!(
            paint_polygon_shape(&mut nan, None, &triangle(), Rgba8::WHITE, false, f32::NAN)
                .is_some()
        );
    }

    #[test]
    fn polygon_respects_the_selection_mask() {
        let mut surface = Surface::transparent(10, 10);
        let selection = Selection::rectangle(10, 10, Rect::new(0, 0, 5, 10));
        paint_polygon_shape(
            &mut surface,
            Some(&selection),
            &triangle(),
            Rgba8::WHITE,
            true,
            1.0,
        );
        // Masked side (x >= 5) stays transparent even though the triangle covers it.
        for y in 0..10 {
            for x in 5..10 {
                assert_eq!(surface.get(Point::new(x, y)).unwrap().a, 0, "({x},{y})");
            }
        }
        assert!(surface.get(Point::new(2, 2)).unwrap().a > 0);
        // Fully masked-out polygon paints nothing.
        let empty = Selection::empty(10, 10);
        assert_eq!(
            paint_polygon_shape(
                &mut surface,
                Some(&empty),
                &triangle(),
                Rgba8::WHITE,
                true,
                1.0
            ),
            None
        );
        assert_eq!(
            paint_polygon_shape(
                &mut surface,
                Some(&empty),
                &triangle(),
                Rgba8::WHITE,
                false,
                1.0
            ),
            None
        );
    }

    #[test]
    fn polygon_dirty_rectangle_matches_painted_pixels() {
        let mut surface = Surface::transparent(10, 10);
        let dirty = paint_polygon_shape(&mut surface, None, &triangle(), Rgba8::WHITE, true, 1.0)
            .expect("painted");
        for point in painted(&surface) {
            assert!(
                dirty.contains(point),
                "painted pixel {point:?} outside dirty {dirty:?}"
            );
        }
        assert_eq!(dirty, dirty.intersect(surface.bounds()).unwrap_or(dirty));
    }

    #[test]
    fn paint_line_shape_dirty_matches_the_plain_helper() {
        let mut plain = Surface::transparent(8, 5);
        paint_line_shape(
            &mut plain,
            None,
            Point::new(1, 1),
            Point::new(6, 3),
            Rgba8::WHITE,
            2.0,
        );
        let mut dirty_surface = Surface::transparent(8, 5);
        let dirty = paint_line_shape_dirty(
            &mut dirty_surface,
            None,
            Point::new(1, 1),
            Point::new(6, 3),
            Rgba8::WHITE,
            2.0,
        )
        .expect("line paints");
        assert_eq!(dirty_surface, plain);
        for point in painted(&dirty_surface) {
            assert!(dirty.contains(point));
        }
        // Transparent colour / empty surface -> None.
        assert_eq!(
            paint_line_shape_dirty(
                &mut dirty_surface,
                None,
                Point::new(1, 1),
                Point::new(6, 3),
                Rgba8::TRANSPARENT,
                1.0
            ),
            None
        );
        let mut empty = Surface::transparent(0, 0);
        assert_eq!(
            paint_line_shape_dirty(
                &mut empty,
                None,
                Point::new(0, 0),
                Point::new(1, 1),
                Rgba8::WHITE,
                1.0
            ),
            None
        );
    }

    // -----------------------------------------------------------------------
    // Curve shape
    // -----------------------------------------------------------------------

    #[test]
    fn curve_control_and_sampling_are_symmetric() {
        // from -> to along +x, bend 1: normal (0, 1) -> control below the chord.
        let control = curve_control(Point::new(0, 0), Point::new(10, 0), 1.0);
        assert!((control.0 - 5.0).abs() < 1e-6, "control x {control:?}");
        assert!((control.1 - 5.0).abs() < 1e-6, "control y {control:?}");
        // Negative bend mirrors the control point.
        let mirrored = curve_control(Point::new(0, 0), Point::new(10, 0), -1.0);
        assert!((mirrored.0 - 5.0).abs() < 1e-6);
        assert!((mirrored.1 + 5.0).abs() < 1e-6);
        // Reversing the endpoints flips the normal, so the same positive bend
        // bulges to the other side (the control point mirrors vertically).
        let reversed = curve_control(Point::new(10, 0), Point::new(0, 0), 1.0);
        assert!((reversed.0 - 5.0).abs() < 1e-6);
        assert!(
            (reversed.1 + 5.0).abs() < 1e-6,
            "reversed control {reversed:?}"
        );
        // Segment counts stay within the contract bounds.
        for (from, to, bend) in [
            (Point::new(0, 0), Point::new(1, 0), 0.0f32),
            (Point::new(0, 0), Point::new(4, 3), 2.0),
            (Point::new(-100, -100), Point::new(100, 100), -1.5),
            (Point::new(i32::MIN, 0), Point::new(i32::MAX, 0), 1.0),
        ] {
            let segments = curve_segments(from, to, bend);
            assert!(
                (CURVE_MIN_SEGMENTS..=CURVE_MAX_SEGMENTS).contains(&segments),
                "segments {segments}"
            );
        }
        // Endpoints are hit exactly and the midpoint of the quadratic is
        // B(0.5) = (from + 2*control + to) / 4.
        let points = curve_sample_points(Point::new(0, 0), Point::new(10, 0), 1.0);
        assert_eq!(points.first(), Some(&Point::new(0, 0)));
        assert_eq!(points.last(), Some(&Point::new(10, 0)));
        assert!(
            points.contains(&Point::new(5, 3)),
            "round(2.5) = 3: {points:?}"
        );
    }

    #[test]
    fn curve_bend_zero_is_the_line_shape() {
        let from = Point::new(1, 2);
        let to = Point::new(6, 5);
        let mut line_surface = Surface::transparent(8, 8);
        paint_line_shape(&mut line_surface, None, from, to, Rgba8::WHITE, 2.0);
        let mut curve_surface = Surface::transparent(8, 8);
        let curve_dirty =
            paint_curve_shape(&mut curve_surface, None, from, to, 0.0, Rgba8::WHITE, 2.0);
        assert_eq!(curve_surface, line_surface, "bend 0 == line shape");
        let mut reference = Surface::transparent(8, 8);
        let reference_dirty =
            paint_line_shape_dirty(&mut reference, None, from, to, Rgba8::WHITE, 2.0);
        assert_eq!(curve_dirty, reference_dirty);
        // NaN bend sanitizes to 0.
        let mut nan = Surface::transparent(8, 8);
        paint_curve_shape(&mut nan, None, from, to, f32::NAN, Rgba8::WHITE, 2.0);
        assert_eq!(nan, line_surface);
        // Coincident endpoints paint the line-shape dot.
        let mut dot = Surface::transparent(8, 8);
        let mut reference_dot = Surface::transparent(8, 8);
        assert_eq!(
            paint_curve_shape(
                &mut dot,
                None,
                Point::new(3, 4),
                Point::new(3, 4),
                1.5,
                Rgba8::WHITE,
                1.0
            ),
            paint_line_shape_dirty(
                &mut reference_dot,
                None,
                Point::new(3, 4),
                Point::new(3, 4),
                Rgba8::WHITE,
                1.0
            )
        );
        assert_eq!(dot, reference_dot);
        // Clamps.
        let mut clamped = Surface::transparent(20, 20);
        let mut strong = Surface::transparent(20, 20);
        paint_curve_shape(
            &mut clamped,
            None,
            Point::new(2, 5),
            Point::new(18, 5),
            100.0,
            Rgba8::WHITE,
            1.0,
        );
        paint_curve_shape(
            &mut strong,
            None,
            Point::new(2, 5),
            Point::new(18, 5),
            2.0,
            Rgba8::WHITE,
            1.0,
        );
        assert_eq!(clamped, strong);
        let mut negative = Surface::transparent(20, 20);
        let mut negative_strong = Surface::transparent(20, 20);
        paint_curve_shape(
            &mut negative,
            None,
            Point::new(2, 5),
            Point::new(18, 5),
            -100.0,
            Rgba8::WHITE,
            1.0,
        );
        paint_curve_shape(
            &mut negative_strong,
            None,
            Point::new(2, 5),
            Point::new(18, 5),
            -2.0,
            Rgba8::WHITE,
            1.0,
        );
        assert_eq!(negative, negative_strong);
    }

    #[test]
    fn curve_bulges_and_is_vertically_symmetric() {
        // from (2,8) to (18,8), bend 1: control (10,16), midpoint B(0.5)=(10,12).
        let mut downward = Surface::transparent(21, 17);
        paint_curve_shape(
            &mut downward,
            None,
            Point::new(2, 8),
            Point::new(18, 8),
            1.0,
            Rgba8::WHITE,
            1.0,
        );
        assert!(alpha_at(&downward, 2, 8) > 0, "start painted");
        assert!(alpha_at(&downward, 18, 8) > 0, "end painted");
        assert!(alpha_at(&downward, 10, 12) > 0, "midpoint of the Bézier");
        assert_eq!(alpha_at(&downward, 10, 8), 0, "chord is not painted");
        // The mirrored curve around the chord y=8 matches exactly.
        let mut upward = Surface::transparent(21, 17);
        paint_curve_shape(
            &mut upward,
            None,
            Point::new(2, 8),
            Point::new(18, 8),
            -1.0,
            Rgba8::WHITE,
            1.0,
        );
        for y in 0..17 {
            for x in 0..21 {
                assert_eq!(
                    alpha_at(&downward, x, y),
                    alpha_at(&upward, x, 16 - y),
                    "mirror ({x},{y})"
                );
            }
        }
        // Painted pixels stay inside the dirty rectangle; deterministic.
        let mut again = Surface::transparent(21, 17);
        let dirty = paint_curve_shape(
            &mut again,
            None,
            Point::new(2, 8),
            Point::new(18, 8),
            1.0,
            Rgba8::WHITE,
            1.0,
        )
        .expect("curve paints");
        assert_eq!(again, downward);
        for y in 0..17 {
            for x in 0..21 {
                if alpha_at(&downward, x, y) > 0 {
                    assert!(dirty.contains(Point::new(x, y)), "dirty misses ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn curve_respects_selection_width_and_empty_inputs() {
        let from = Point::new(2, 6);
        let to = Point::new(18, 6);
        // Selection covering the left half: nothing is painted on the right.
        let mut surface = Surface::transparent(21, 13);
        let selection = Selection::rectangle(21, 13, Rect::new(0, 0, 10, 13));
        paint_curve_shape(
            &mut surface,
            Some(&selection),
            from,
            to,
            1.0,
            Rgba8::WHITE,
            1.0,
        );
        for y in 0..13 {
            for x in 10..21 {
                assert_eq!(alpha_at(&surface, x, y), 0, "masked ({x},{y})");
            }
        }
        assert!(alpha_at(&surface, 5, 8) > 0, "left side painted");
        // Fully masked / empty surface / transparent colour -> None.
        let empty_selection = Selection::empty(21, 13);
        assert_eq!(
            paint_curve_shape(
                &mut surface,
                Some(&empty_selection),
                from,
                to,
                1.0,
                Rgba8::WHITE,
                1.0
            ),
            None
        );
        let mut empty_surface = Surface::transparent(0, 0);
        assert_eq!(
            paint_curve_shape(&mut empty_surface, None, from, to, 1.0, Rgba8::WHITE, 1.0),
            None
        );
        assert_eq!(
            paint_curve_shape(&mut surface, None, from, to, 1.0, Rgba8::TRANSPARENT, 1.0),
            None
        );
        // Wider strokes paint more pixels.
        let mut thin = Surface::transparent(21, 13);
        paint_curve_shape(&mut thin, None, from, to, 1.0, Rgba8::WHITE, 1.0);
        let mut wide = Surface::transparent(21, 13);
        paint_curve_shape(&mut wide, None, from, to, 1.0, Rgba8::WHITE, 4.0);
        let count = |surface: &Surface| surface.pixels().iter().filter(|p| p.a > 0).count();
        assert!(
            count(&wide) > count(&thin),
            "wide {} > thin {}",
            count(&wide),
            count(&thin)
        );
        // Stroke widths 0/NaN sanitize to 1 and still paint.
        let mut zero = Surface::transparent(21, 13);
        assert!(paint_curve_shape(&mut zero, None, from, to, 1.0, Rgba8::WHITE, 0.0).is_some());
        let mut nan = Surface::transparent(21, 13);
        assert!(paint_curve_shape(&mut nan, None, from, to, 1.0, Rgba8::WHITE, f32::NAN).is_some());
        // Extreme coordinates never panic.
        let mut extreme = Surface::transparent(16, 16);
        let _ = paint_curve_shape(
            &mut extreme,
            None,
            Point::new(i32::MIN, i32::MIN),
            Point::new(i32::MAX, i32::MAX),
            1.0,
            Rgba8::WHITE,
            1.0,
        );
        let _ = paint_curve_shape(
            &mut extreme,
            None,
            Point::new(i32::MIN, 5),
            Point::new(i32::MAX, 5),
            -2.0,
            Rgba8::WHITE,
            1024.0,
        );
    }

    #[test]
    fn rounded_rect_radius_zero_fills_the_corner_and_a_large_radius_does_not() {
        let rect = Rect::new(2, 2, 16, 16);
        let filled = ShapeOptions {
            style: ShapeStyle::Filled,
            stroke_width: 1.0,
        };
        let mut sharp = Surface::transparent(24, 24);
        paint_rounded_rect(&mut sharp, None, rect, Rgba8::WHITE, filled, 0.0);
        assert_eq!(sharp.get(Point::new(2, 2)), Some(Rgba8::WHITE));
        assert_eq!(sharp.get(Point::new(9, 9)), Some(Rgba8::WHITE));
        assert_eq!(sharp.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));

        let mut round = Surface::transparent(24, 24);
        paint_rounded_rect(&mut round, None, rect, Rgba8::WHITE, filled, 8.0);
        assert_eq!(round.get(Point::new(2, 2)), Some(Rgba8::TRANSPARENT));
        assert_eq!(round.get(Point::new(9, 9)), Some(Rgba8::WHITE));

        let mut nan = Surface::transparent(24, 24);
        paint_rounded_rect(&mut nan, None, rect, Rgba8::WHITE, filled, f32::NAN);
        assert_eq!(nan.get(Point::new(2, 2)), Some(Rgba8::WHITE));

        let outline = ShapeOptions {
            style: ShapeStyle::Outline,
            stroke_width: 2.0,
        };
        let mut stroked = Surface::transparent(24, 24);
        paint_rounded_rect(&mut stroked, None, rect, Rgba8::WHITE, outline, 4.0);
        assert_eq!(stroked.get(Point::new(9, 9)), Some(Rgba8::TRANSPARENT));
        assert!(stroked.get(Point::new(2, 8)).unwrap().a > 0);
    }

    #[test]
    fn filled_and_outline_shapes_paint_interior_fill_and_border_outline() {
        let fill = Rgba8::RED;
        let outline = Rgba8::BLUE;

        // Rectangle
        let mut rect_surface = Surface::transparent(20, 20);
        paint_rect_with_outline(
            &mut rect_surface,
            None,
            Rect::new(2, 2, 16, 16),
            fill,
            outline,
            2.0,
        );
        assert_eq!(rect_surface.get(Point::new(10, 10)), Some(fill));
        assert_eq!(rect_surface.get(Point::new(2, 2)), Some(outline));
        assert_eq!(rect_surface.get(Point::new(17, 17)), Some(outline));
        assert_eq!(rect_surface.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));

        // Single-color paint_rect with FilledAndOutline falls back to filled.
        let mut rect_single = Surface::transparent(20, 20);
        paint_rect(
            &mut rect_single,
            None,
            Rect::new(2, 2, 16, 16),
            fill,
            ShapeOptions::filled_and_outline(2.0),
        );
        assert_eq!(rect_single.get(Point::new(10, 10)), Some(fill));
        assert_eq!(rect_single.get(Point::new(2, 2)), Some(fill));

        // Rounded rectangle
        let mut rrect_surface = Surface::transparent(24, 24);
        paint_rounded_rect_with_outline(
            &mut rrect_surface,
            None,
            Rect::new(2, 2, 20, 20),
            fill,
            outline,
            2.0,
            4.0,
        );
        assert_eq!(rrect_surface.get(Point::new(12, 12)), Some(fill));
        assert_eq!(rrect_surface.get(Point::new(2, 12)), Some(outline));
        assert_eq!(
            rrect_surface.get(Point::new(0, 0)),
            Some(Rgba8::TRANSPARENT)
        );

        // Ellipse
        let mut ellipse_surface = Surface::transparent(24, 24);
        paint_ellipse_with_outline(
            &mut ellipse_surface,
            None,
            Rect::new(2, 2, 20, 20),
            fill,
            outline,
            3.0,
        );
        assert_eq!(ellipse_surface.get(Point::new(12, 12)), Some(fill));
        assert_eq!(ellipse_surface.get(Point::new(3, 12)), Some(outline));
        assert_eq!(
            ellipse_surface.get(Point::new(0, 0)),
            Some(Rgba8::TRANSPARENT)
        );

        // Freeform polygon
        let mut poly_surface = Surface::transparent(24, 24);
        let poly = [
            Point::new(4, 4),
            Point::new(20, 4),
            Point::new(20, 20),
            Point::new(4, 20),
        ];
        let poly_dirty =
            paint_polygon_shape_with_outline(&mut poly_surface, None, &poly, fill, outline, 2.0);
        assert!(poly_dirty.is_some());
        assert_eq!(poly_surface.get(Point::new(12, 12)), Some(fill));
        assert_eq!(poly_surface.get(Point::new(4, 12)), Some(outline));
        assert_eq!(poly_surface.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));

        // Line (odd width = 7.0 aligns full-coverage outline pixels at distance = 3)
        let mut line_surface = Surface::transparent(32, 20);
        let line_dirty = paint_line_shape_with_outline(
            &mut line_surface,
            None,
            Point::new(4, 10),
            Point::new(28, 10),
            fill,
            outline,
            7.0,
        );
        assert!(line_dirty.is_some());
        assert_eq!(line_surface.get(Point::new(16, 10)), Some(fill));
        assert_eq!(line_surface.get(Point::new(16, 7)), Some(outline));
        assert_eq!(line_surface.get(Point::new(16, 13)), Some(outline));
        assert_eq!(
            line_surface.get(Point::new(16, 5)),
            Some(Rgba8::TRANSPARENT)
        );

        // Curve
        let mut curve_surface = Surface::transparent(40, 32);
        let curve_dirty = paint_curve_shape_with_outline(
            &mut curve_surface,
            None,
            Point::new(4, 16),
            Point::new(36, 16),
            0.5,
            fill,
            outline,
            7.0,
        );
        assert!(curve_dirty.is_some());
        // Midpoint of quadratic Bezier with bend=0.5 bulges toward +y (around y=24 at x=20).
        let mid_col: Vec<Rgba8> = (0..32)
            .map(|y| curve_surface.get(Point::new(20, y)).unwrap())
            .collect();
        assert!(
            mid_col.contains(&fill),
            "curve interior should contain fill color"
        );
        assert!(
            mid_col.contains(&outline),
            "curve border should contain outline color"
        );
    }

    #[test]
    fn arrowhead_style_serde_and_triangle_geometry() {
        assert_eq!(ArrowheadStyle::ALL.len(), ArrowheadStyle::COUNT);
        assert_eq!(ArrowheadStyle::COUNT, 3);
        assert_eq!(ArrowheadStyle::default(), ArrowheadStyle::None);
        assert_eq!(ArrowheadStyle::None.label(), "None");
        assert_eq!(ArrowheadStyle::End.label(), "End");
        assert_eq!(ArrowheadStyle::Both.label(), "Both");
        assert_eq!(format!("{}", ArrowheadStyle::Both), "Both");
        for style in ArrowheadStyle::ALL {
            let json = serde_json::to_string(&style).unwrap();
            assert_eq!(
                serde_json::from_str::<ArrowheadStyle>(&json).unwrap(),
                style
            );
        }

        // Coincident tip and tail produce None.
        assert_eq!(
            arrowhead_triangle(Point::new(10, 10), Point::new(10, 10), 2.0, 1.0),
            None
        );

        // Horizontal arrow pointing right: tip at (50, 20), tail at (10, 20).
        // stroke_width = 2.0, scale = 1.0 -> L = 2*3.2 + 8 = 14.4, W = 14.4 * 0.48 = 6.912.
        let tri = arrowhead_triangle(Point::new(50, 20), Point::new(10, 20), 2.0, 1.0).unwrap();
        assert_eq!(tri[0], Point::new(50, 20));
        assert!(tri[1].x < 50 && tri[2].x < 50, "wings must be behind tip");
        assert_eq!(tri[1].x, tri[2].x, "wings symmetric along x");
        assert!(tri[1].y > 20 && tri[2].y < 20, "wings straddle axis");
        assert_eq!(tri[1].y - 20, 20 - tri[2].y, "wings symmetric around y");

        // Size scale clamps to 0.5..=3.0.
        let clamped_lo =
            arrowhead_triangle(Point::new(50, 20), Point::new(10, 20), 2.0, 0.1).unwrap();
        let exact_lo =
            arrowhead_triangle(Point::new(50, 20), Point::new(10, 20), 2.0, 0.5).unwrap();
        assert_eq!(clamped_lo, exact_lo);
        let clamped_hi =
            arrowhead_triangle(Point::new(50, 20), Point::new(10, 20), 2.0, 10.0).unwrap();
        let exact_hi =
            arrowhead_triangle(Point::new(50, 20), Point::new(10, 20), 2.0, 3.0).unwrap();
        assert_eq!(clamped_hi, exact_hi);
    }

    #[test]
    fn paint_line_arrowheads_honors_style_and_placement() {
        let from = Point::new(10, 32);
        let to = Point::new(54, 32);
        let fill = Rgba8::RED;
        let outline = Rgba8::BLUE;

        // None paints nothing.
        let mut none_s = Surface::transparent(64, 64);
        assert_eq!(
            paint_line_arrowheads(
                &mut none_s,
                None,
                from,
                to,
                fill,
                Some(outline),
                ShapeStyle::Filled,
                2.0,
                ArrowheadStyle::None,
                1.0,
            ),
            None
        );

        // End paints only near `to`, not near `from`.
        let mut end_s = Surface::transparent(64, 64);
        let end_dirty = paint_line_arrowheads(
            &mut end_s,
            None,
            from,
            to,
            fill,
            None,
            ShapeStyle::Filled,
            2.0,
            ArrowheadStyle::End,
            1.0,
        )
        .expect("End arrowhead should paint pixels");
        assert!(end_dirty.x > 30, "End arrowhead should be near `to`");
        assert_eq!(end_s.get(Point::new(14, 32)), Some(Rgba8::TRANSPARENT));
        assert_eq!(end_s.get(Point::new(45, 32)), Some(fill));

        // Both paints at both ends with FilledAndOutline.
        let mut both_s = Surface::transparent(64, 64);
        let both_dirty = paint_line_arrowheads(
            &mut both_s,
            None,
            from,
            to,
            fill,
            Some(outline),
            ShapeStyle::FilledAndOutline,
            2.0,
            ArrowheadStyle::Both,
            1.0,
        )
        .expect("Both arrowheads should paint pixels");
        assert!(both_dirty.x <= 15 && both_dirty.right() >= 50);
        let mut saw_fill = false;
        let mut saw_outline = false;
        for px in both_s.pixels() {
            if *px == fill {
                saw_fill = true;
            }
            if *px == outline {
                saw_outline = true;
            }
        }
        assert!(saw_fill && saw_outline);

        // Outline style uses outline_color when provided.
        let mut out_s = Surface::transparent(64, 64);
        let out_dirty = paint_line_arrowheads(
            &mut out_s,
            None,
            from,
            to,
            fill,
            Some(outline),
            ShapeStyle::Outline,
            2.0,
            ArrowheadStyle::End,
            1.0,
        );
        assert!(out_dirty.is_some());
        assert!(out_s.pixels().contains(&outline));
        assert!(!out_s.pixels().contains(&fill));
    }

    #[test]
    fn regular_polygon_points_polygon_and_star_counts_and_bounds() {
        let rect = Rect::new(10, 20, 40, 30);

        // Empty rect produces empty vec.
        assert!(regular_polygon_points(Rect::new(0, 0, 0, 10), 5, 1.0).is_empty());

        // Polygon mode (inner_ratio >= 0.999).
        let hex = regular_polygon_points(rect, 6, 1.0);
        assert_eq!(hex.len(), 6);
        // Top vertex is at (-PI/2) -> (cx, rect.y) = (30, 20).
        assert_eq!(hex[0], Point::new(30, 20));
        for p in &hex {
            assert!(
                p.x >= rect.x && p.x <= rect.right() && p.y >= rect.y && p.y <= rect.bottom(),
                "vertex {p:?} outside {rect:?}"
            );
        }

        // Star mode (inner_ratio < 0.999) emits 2 * sides alternating outer and inner vertices.
        let star = regular_polygon_points(rect, 5, 0.45);
        assert_eq!(star.len(), 10);
        assert_eq!(star[0], Point::new(30, 20));
        let cx = 30.0_f64;
        let cy = 35.0_f64;
        let outer_dist =
            ((f64::from(star[0].x) - cx) / 20.0).hypot((f64::from(star[0].y) - cy) / 15.0);
        let inner_dist =
            ((f64::from(star[1].x) - cx) / 20.0).hypot((f64::from(star[1].y) - cy) / 15.0);
        assert!(
            outer_dist > 0.95 && inner_dist < 0.55,
            "star should alternate outer ({outer_dist}) and inner ({inner_dist}) radii"
        );
        for p in &star {
            assert!(
                p.x >= rect.x && p.x <= rect.right() && p.y >= rect.y && p.y <= rect.bottom(),
                "star vertex {p:?} outside {rect:?}"
            );
        }

        // Sides clamped to 3..=16.
        assert_eq!(regular_polygon_points(rect, 1, 1.0).len(), 3);
        assert_eq!(regular_polygon_points(rect, 50, 1.0).len(), 16);
        assert_eq!(regular_polygon_points(rect, 50, 0.5).len(), 32);
    }

    #[test]
    fn curve_outline_is_hollow_along_interior_with_no_segment_caps() {
        let from = Point::new(12, 32);
        let to = Point::new(84, 32);
        let bend = 0.8;
        let stroke_width = 12.0;
        let half = stroke_width / 2.0;

        let mut surface = Surface::transparent(96, 96);
        let dirty = paint_curve_shape_styled(
            &mut surface,
            None,
            from,
            to,
            bend,
            Rgba8::WHITE,
            ShapeOptions::outline(stroke_width),
        )
        .expect("curved outline should paint pixels");
        assert!(dirty.width > 0 && dirty.height > 0);

        let samples = curve_sample_points(from, to, bend);
        let mut interior_checked = 0usize;
        for pt in &samples {
            let dist_from = ((pt.x - from.x) as f32).hypot((pt.y - from.y) as f32);
            let dist_to = ((pt.x - to.x) as f32).hypot((pt.y - to.y) as f32);
            // Well inside the curve away from the rounded start/end caps.
            if dist_from > half + 2.0 && dist_to > half + 2.0 {
                assert_eq!(
                    alpha_at(&surface, pt.x, pt.y),
                    0,
                    "centerline pixel {pt:?} must stay completely hollow (no internal segment caps)"
                );
                interior_checked += 1;
            }
        }
        assert!(
            interior_checked >= 10,
            "should inspect many centerline points, checked {interior_checked}"
        );

        // At the horizontal midpoint (x = 48), the Bézier midpoint y is:
        // control_y = 32 + 0.8 * 72 / 2 = 60.8; B(0.5)_y = (32 + 2*60.8 + 32)/4 = 46.4.
        let mid_y = 46;
        assert_eq!(alpha_at(&surface, 48, mid_y), 0, "midpoint interior hollow");
        let top_rim_painted = ((mid_y - 8)..=(mid_y - 4)).any(|y| alpha_at(&surface, 48, y) > 0);
        let bottom_rim_painted = ((mid_y + 4)..=(mid_y + 8)).any(|y| alpha_at(&surface, 48, y) > 0);
        assert!(top_rim_painted, "upper rim ~half away should be painted");
        assert!(bottom_rim_painted, "lower rim ~half away should be painted");

        // Straight fallback (bend == 0.0) also stays hollow and returns a dirty rect.
        let mut straight = Surface::transparent(96, 96);
        let straight_dirty = paint_curve_shape_styled(
            &mut straight,
            None,
            from,
            to,
            0.0,
            Rgba8::WHITE,
            ShapeOptions::outline(stroke_width),
        )
        .expect("straight outline should paint");
        assert!(straight_dirty.width > 0);
        assert_eq!(alpha_at(&straight, 48, 32), 0, "straight center hollow");
        assert!(alpha_at(&straight, 48, 26) > 0 || alpha_at(&straight, 48, 27) > 0);
    }

    #[test]
    fn polyline_styled_supports_filled_outline_and_filled_and_outline() {
        let path = [
            Point::new(8, 28),
            Point::new(28, 12),
            Point::new(48, 36),
            Point::new(68, 20),
        ];
        let fill = Rgba8::RED;
        let outline = Rgba8::BLUE;
        let stroke_width = 11.0;

        // Degenerate inputs return None.
        let mut empty_surface = Surface::transparent(0, 0);
        assert_eq!(
            paint_polyline_styled(
                &mut empty_surface,
                None,
                &path,
                fill,
                outline,
                ShapeStyle::Filled,
                stroke_width
            ),
            None
        );
        let mut blank = Surface::transparent(80, 56);
        assert_eq!(
            paint_polyline_styled(
                &mut blank,
                None,
                &[Point::new(10, 10)],
                fill,
                outline,
                ShapeStyle::Filled,
                stroke_width
            ),
            None
        );

        // Filled: solid along segments & joints, and semi-transparent paint does
        // not double-blend at joints.
        let mut filled = Surface::transparent(80, 56);
        let filled_dirty = paint_polyline_styled(
            &mut filled,
            None,
            &path,
            Rgba8::new(255, 0, 0, 128),
            outline,
            ShapeStyle::Filled,
            stroke_width,
        )
        .expect("filled polyline paints");
        assert!(filled_dirty.width > 0 && filled_dirty.height > 0);
        assert_eq!(
            alpha_at(&filled, 28, 12),
            128,
            "joint must not double-blend"
        );
        assert_eq!(
            alpha_at(&filled, 48, 36),
            128,
            "second joint must not double-blend"
        );
        assert_eq!(alpha_at(&filled, 18, 20), 128, "segment interior");
        assert_eq!(alpha_at(&filled, 0, 0), 0, "far outside");

        // Outline: hollow along both segments and bend joints, painted along rim.
        let mut outlined = Surface::transparent(80, 56);
        let outline_dirty = paint_polyline_styled(
            &mut outlined,
            None,
            &path,
            fill,
            outline,
            ShapeStyle::Outline,
            stroke_width,
        )
        .expect("outlined polyline paints");
        assert!(outline_dirty.width > 0 && outline_dirty.height > 0);
        assert_eq!(alpha_at(&outlined, 28, 12), 0, "first joint hollow");
        assert_eq!(alpha_at(&outlined, 48, 36), 0, "second joint hollow");
        assert_eq!(alpha_at(&outlined, 18, 20), 0, "segment midpoint hollow");
        assert_eq!(alpha_at(&outlined, 38, 24), 0, "middle segment hollow");
        // Odd width = 11.0 (half = 5.5) aligns full-coverage rim pixel at distance 5 (y = 7).
        assert_eq!(
            outlined.get(Point::new(28, 7)),
            Some(fill),
            "outer rim above joint should be painted with fill color"
        );

        // FilledAndOutline: interior filled with `fill`, rim bordered with `outline`.
        let mut both = Surface::transparent(80, 56);
        let both_dirty = paint_polyline_styled(
            &mut both,
            None,
            &path,
            fill,
            outline,
            ShapeStyle::FilledAndOutline,
            stroke_width,
        )
        .expect("filled+outline polyline paints");
        assert!(both_dirty.width > 0 && both_dirty.height > 0);
        assert_eq!(both.get(Point::new(28, 12)), Some(fill));
        assert_eq!(both.get(Point::new(48, 36)), Some(fill));
        assert!(
            both.pixels().contains(&outline),
            "outer rim should contain outline color"
        );
        assert_eq!(both.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));

        // 2-point polyline delegates cleanly for all three styles.
        let seg = [Point::new(10, 20), Point::new(50, 20)];
        let mut two_out = Surface::transparent(64, 40);
        let two_dirty = paint_polyline_styled(
            &mut two_out,
            None,
            &seg,
            fill,
            outline,
            ShapeStyle::Outline,
            9.0,
        )
        .expect("2-point outline paints");
        assert!(two_dirty.width > 0);
        assert_eq!(alpha_at(&two_out, 30, 20), 0, "2-point outline hollow");
        assert!(
            alpha_at(&two_out, 30, 16) > 0,
            "2-point outline rim painted"
        );
    }

    #[test]
    fn sample_path_points_smooth_produces_curved_intermediate_points_and_closed_loop() {
        // Fewer than 2 points returned unchanged.
        assert_eq!(
            sample_path_points(&[], PathLineMode::Smooth, 0.5, false),
            Vec::<Point>::new()
        );
        let single = [Point::new(5, 5)];
        assert_eq!(
            sample_path_points(&single, PathLineMode::Smooth, 0.5, true),
            single.to_vec()
        );

        // Straight mode preserves points and closes when requested.
        let open_ctrl = [
            Point::new(10, 40),
            Point::new(40, 10),
            Point::new(70, 40),
            Point::new(100, 10),
        ];
        assert_eq!(
            sample_path_points(&open_ctrl, PathLineMode::Straight, 0.5, false),
            open_ctrl.to_vec()
        );
        let closed_straight = sample_path_points(&open_ctrl, PathLineMode::Straight, 0.5, true);
        assert_eq!(closed_straight.len(), open_ctrl.len() + 1);
        assert_eq!(closed_straight.last(), Some(&open_ctrl[0]));

        // Open smooth Catmull-Rom curve.
        let open_smooth = sample_path_points(&open_ctrl, PathLineMode::Smooth, 0.5, false);
        assert_eq!(open_smooth.first(), Some(&open_ctrl[0]));
        assert_eq!(open_smooth.last(), Some(&open_ctrl[open_ctrl.len() - 1]));
        assert!(
            open_smooth.len() > open_ctrl.len() * 4,
            "smooth sampling should emit curved intermediate points"
        );
        assert!(
            open_smooth.windows(2).all(|w| w[0] != w[1]),
            "consecutive duplicate points must be collapsed"
        );
        for ctrl in &open_ctrl {
            assert!(
                open_smooth.contains(ctrl),
                "smooth spline must pass through control point {ctrl:?}"
            );
        }
        // First chord connects (10, 40) to (40, 10), where x + y == 50.
        // The Catmull-Rom spline bends away from the straight chord.
        let first_span_deviates = open_smooth
            .iter()
            .take_while(|&&p| p != open_ctrl[1])
            .any(|p| p.x > 12 && p.x < 38 && (p.x + p.y - 50).abs() >= 2);
        assert!(
            first_span_deviates,
            "smooth curve should deviate smoothly from straight chord: {open_smooth:?}"
        );

        // Smoothness <= 0.001 falls back to straight; NaN defaults to 0.5.
        assert_eq!(
            sample_path_points(&open_ctrl, PathLineMode::Smooth, 0.0, false),
            open_ctrl.to_vec()
        );
        assert_eq!(
            sample_path_points(&open_ctrl, PathLineMode::Smooth, f32::NAN, false),
            open_smooth
        );

        // Closed smooth loop wraps seamlessly back to the start and bulges
        // smoothly outside the square chords.
        let square = [
            Point::new(20, 20),
            Point::new(80, 20),
            Point::new(80, 80),
            Point::new(20, 80),
        ];
        let closed_smooth = sample_path_points(&square, PathLineMode::Smooth, 0.5, true);
        assert_eq!(closed_smooth.first(), Some(&square[0]));
        assert_eq!(closed_smooth.last(), Some(&square[0]));
        assert!(closed_smooth.windows(2).all(|w| w[0] != w[1]));
        for corner in &square {
            assert!(
                closed_smooth.contains(corner),
                "closed spline must pass through {corner:?}"
            );
        }
        assert!(
            closed_smooth.iter().any(|p| p.y < 20),
            "closed square spline should bulge above top chord"
        );
        assert!(
            closed_smooth.iter().any(|p| p.x > 80),
            "closed square spline should bulge right of right chord"
        );
        assert!(
            closed_smooth.iter().any(|p| p.y > 80),
            "closed square spline should bulge below bottom chord"
        );
        assert!(
            closed_smooth.iter().any(|p| p.x < 20),
            "closed square spline should bulge left of left chord"
        );
    }

    #[test]
    fn path_mode_enums_serde_roundtrip() {
        assert_eq!(PathLineMode::ALL.len(), PathLineMode::COUNT);
        assert_eq!(PathLineMode::COUNT, 2);
        assert_eq!(PathLineMode::default(), PathLineMode::Straight);
        assert_eq!(PathLineMode::Straight.label(), "Straight");
        assert_eq!(PathLineMode::Smooth.label(), "Smooth curve");
        assert_eq!(format!("{}", PathLineMode::Straight), "Straight");
        assert_eq!(format!("{}", PathLineMode::Smooth), "Smooth curve");
        assert_eq!(
            serde_json::to_string(&PathLineMode::Straight).unwrap(),
            "\"straight\""
        );
        assert_eq!(
            serde_json::to_string(&PathLineMode::Smooth).unwrap(),
            "\"smooth\""
        );
        for mode in PathLineMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<PathLineMode>(&json).unwrap(), mode);
        }

        assert_eq!(PathAngleMode::ALL.len(), PathAngleMode::COUNT);
        assert_eq!(PathAngleMode::COUNT, 3);
        assert_eq!(PathAngleMode::default(), PathAngleMode::Free);
        assert_eq!(PathAngleMode::Free.label(), "Free");
        assert_eq!(PathAngleMode::Snap45.label(), "45°");
        assert_eq!(PathAngleMode::Orthogonal.label(), "90° (Ortho)");
        assert_eq!(format!("{}", PathAngleMode::Free), "Free");
        assert_eq!(format!("{}", PathAngleMode::Snap45), "45°");
        assert_eq!(format!("{}", PathAngleMode::Orthogonal), "90° (Ortho)");
        assert_eq!(
            serde_json::to_string(&PathAngleMode::Free).unwrap(),
            "\"free\""
        );
        assert_eq!(
            serde_json::to_string(&PathAngleMode::Snap45).unwrap(),
            "\"snap45\""
        );
        assert_eq!(
            serde_json::to_string(&PathAngleMode::Orthogonal).unwrap(),
            "\"orthogonal\""
        );
        for mode in PathAngleMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<PathAngleMode>(&json).unwrap(), mode);
        }
    }

    #[test]
    fn semi_transparent_polygon_outline_does_not_double_blend_at_vertices() {
        let mut surface = Surface::transparent(32, 32);
        let poly = [
            Point::new(6, 6),
            Point::new(26, 6),
            Point::new(26, 26),
            Point::new(6, 26),
        ];
        let color = Rgba8::new(255, 0, 0, 128);
        let dirty = paint_polygon_shape(&mut surface, None, &poly, color, false, 3.0);
        assert!(dirty.is_some());
        for &vertex in &poly {
            assert_eq!(
                alpha_at(&surface, vertex.x, vertex.y),
                128,
                "vertex {vertex:?} must not double-blend"
            );
        }
        assert_eq!(alpha_at(&surface, 16, 6), 128, "edge midpoint");
        assert_eq!(alpha_at(&surface, 16, 16), 0, "interior stays empty");
    }

    #[test]
    fn semi_transparent_shapes_with_outline_separate_fill_and_outline_single_pass() {
        let fill = Rgba8::new(255, 0, 0, 128);
        let outline = Rgba8::new(0, 0, 255, 128);

        // Rect: interior is pure fill (a=128), border is pure outline (a=128, r=0).
        let mut rect_s = Surface::transparent(24, 24);
        paint_rect_with_outline(
            &mut rect_s,
            None,
            Rect::new(2, 2, 20, 20),
            fill,
            outline,
            3.0,
        );
        assert_eq!(rect_s.get(Point::new(12, 12)), Some(fill));
        assert_eq!(rect_s.get(Point::new(3, 3)), Some(outline));
        assert_eq!(rect_s.get(Point::new(2, 12)), Some(outline));

        // Thick rect outline consumes interior cleanly -> solid outline, zero fill bleed.
        let mut thick_rect = Surface::transparent(16, 16);
        paint_rect_with_outline(
            &mut thick_rect,
            None,
            Rect::new(2, 2, 8, 8),
            fill,
            outline,
            20.0,
        );
        assert_eq!(thick_rect.get(Point::new(6, 6)), Some(outline));
        assert!(thick_rect.pixels().iter().all(|p| p.r == 0));

        // Rounded rect: border is pure outline (a=128, r=0), outer AA fringe has zero fill bleed.
        let mut rrect_s = Surface::transparent(28, 28);
        paint_rounded_rect_with_outline(
            &mut rrect_s,
            None,
            Rect::new(2, 2, 24, 24),
            fill,
            outline,
            3.0,
            6.0,
        );
        assert_eq!(rrect_s.get(Point::new(14, 14)), Some(fill));
        assert_eq!(rrect_s.get(Point::new(2, 14)), Some(outline));
        for px in rrect_s.pixels() {
            assert!(
                px.a <= 128,
                "single-pass rounded rect must never double-blend alpha: {px:?}"
            );
        }

        // Ellipse: interior is pure fill (a=128), rim is pure outline (a=128, r=0).
        let mut ellipse_s = Surface::transparent(28, 28);
        paint_ellipse_with_outline(
            &mut ellipse_s,
            None,
            Rect::new(2, 2, 24, 24),
            fill,
            outline,
            4.0,
        );
        assert_eq!(ellipse_s.get(Point::new(14, 14)), Some(fill));
        assert_eq!(ellipse_s.get(Point::new(4, 14)), Some(outline));
        for px in ellipse_s.pixels() {
            assert!(
                px.a <= 128,
                "single-pass ellipse must never double-blend alpha: {px:?}"
            );
        }

        // Thick ellipse FilledAndOutline paints solid outline_color instead of dropping outline!
        let mut thick_ellipse = Surface::transparent(16, 16);
        paint_ellipse_with_outline(
            &mut thick_ellipse,
            None,
            Rect::new(2, 2, 10, 10),
            fill,
            outline,
            20.0,
        );
        assert_eq!(thick_ellipse.get(Point::new(7, 7)), Some(outline));
        assert!(
            thick_ellipse.pixels().iter().all(|p| p.r == 0),
            "thick ellipse outline must not drop outline or leak fill color"
        );

        // Polygon with outline: interior pure fill, edges and vertices pure outline (a=128, r=0).
        let mut poly_s = Surface::transparent(32, 32);
        let poly = [
            Point::new(6, 6),
            Point::new(26, 6),
            Point::new(26, 26),
            Point::new(6, 26),
        ];
        let dirty = paint_polygon_shape_with_outline(&mut poly_s, None, &poly, fill, outline, 3.0);
        assert!(dirty.is_some());
        assert_eq!(poly_s.get(Point::new(16, 16)), Some(fill));
        assert_eq!(poly_s.get(Point::new(6, 16)), Some(outline));
        for &vertex in &poly {
            assert_eq!(
                poly_s.get(vertex),
                Some(outline),
                "polygon vertex {vertex:?} must not double-blend or blend over fill"
            );
        }
        for px in poly_s.pixels() {
            assert!(
                px.a <= 128,
                "single-pass polygon with outline must never exceed alpha 128: {px:?}"
            );
        }
    }

    #[test]
    fn semi_transparent_curve_shape_does_not_double_blend_at_joints() {
        let mut surface = Surface::transparent(48, 32);
        let color = Rgba8::new(0, 180, 255, 128);
        let dirty = paint_curve_shape(
            &mut surface,
            None,
            Point::new(4, 16),
            Point::new(44, 16),
            0.8,
            color,
            5.0,
        );
        assert!(dirty.is_some());
        for px in surface.pixels() {
            assert!(
                px.a <= 128,
                "single-pass curve must not double-blend segment joints: {px:?}"
            );
        }
    }

    #[test]
    fn trim_polyline_for_arrowheads_trims_cleanly_for_hollow_arrowheads() {
        let line = [Point::new(10, 32), Point::new(80, 32)];
        // None leaves polyline untouched.
        assert_eq!(
            trim_polyline_for_arrowheads(&line, 4.0, ArrowheadStyle::None, 1.0),
            line.to_vec()
        );
        // End trims only the tail end back by 0.92 * L (L = 4*3.2 + 8 = 20.8, trim = 19.136).
        let trimmed_end = trim_polyline_for_arrowheads(&line, 4.0, ArrowheadStyle::End, 1.0);
        assert_eq!(trimmed_end.len(), 2);
        assert_eq!(trimmed_end[0], line[0]);
        assert!(
            trimmed_end[1].x <= 62 && trimmed_end[1].x >= 59,
            "expected end x around 61, got {:?}",
            trimmed_end[1]
        );
        // Both trims both start and end symmetrically.
        let trimmed_both = trim_polyline_for_arrowheads(&line, 4.0, ArrowheadStyle::Both, 1.0);
        assert_eq!(trimmed_both.len(), 2);
        assert!(
            trimmed_both[0].x >= 28 && trimmed_both[0].x <= 31,
            "expected start x around 29, got {:?}",
            trimmed_both[0]
        );
        assert!(
            trimmed_both[1].x <= 62 && trimmed_both[1].x >= 59,
            "expected end x around 61, got {:?}",
            trimmed_both[1]
        );

        // Short polyline never collapses below 2 points.
        let short = [Point::new(10, 10), Point::new(16, 10)];
        let short_end = trim_polyline_for_arrowheads(&short, 4.0, ArrowheadStyle::End, 1.0);
        assert_eq!(short_end.len(), 2);
        assert_eq!(short_end[0], short[0]);
        let short_both = trim_polyline_for_arrowheads(&short, 4.0, ArrowheadStyle::Both, 1.0);
        assert_eq!(short_both.len(), 2);

        // Painting trimmed outline shaft + outline arrowhead leaves hollow arrowhead interior clear!
        let mut s = Surface::transparent(96, 64);
        let sw = 6.0;
        let shaft = trim_polyline_for_arrowheads(&line, sw, ArrowheadStyle::End, 1.0);
        paint_polyline_styled(
            &mut s,
            None,
            &shaft,
            Rgba8::WHITE,
            Rgba8::WHITE,
            ShapeStyle::Outline,
            sw,
        );
        paint_line_arrowheads(
            &mut s,
            None,
            line[0],
            line[1],
            Rgba8::WHITE,
            Some(Rgba8::WHITE),
            ShapeStyle::Outline,
            sw,
            ArrowheadStyle::End,
            1.0,
        );
        // Arrowhead L = 6*3.2 + 8 = 27.2, base at x ≈ 53, tip at x = 80.
        // Interior of hollow arrowhead around (65, 32) must stay transparent (no shaft rails inside).
        assert_eq!(
            alpha_at(&s, 65, 32),
            0,
            "hollow arrowhead interior must not contain shaft rails"
        );
    }

    #[test]
    fn sample_path_points_centripetal_no_overshoot_on_uneven_points() {
        let uneven = [
            Point::new(0, 0),
            Point::new(10, 0),
            Point::new(12, 0),
            Point::new(112, 0),
        ];
        for smoothness in [0.25_f32, 0.5, 1.0] {
            let sampled = sample_path_points(&uneven, PathLineMode::Smooth, smoothness, false);
            assert_eq!(sampled.first(), Some(&uneven[0]));
            assert_eq!(sampled.last(), Some(&uneven[3]));
            for pair in sampled.windows(2) {
                assert!(
                    pair[1].x >= pair[0].x,
                    "centripetal Catmull-Rom (smoothness={smoothness}) must not shoot backwards: {pair:?} in {sampled:?}"
                );
                assert_eq!(pair[1].y, 0);
            }
            assert!(
                sampled.iter().all(|p| p.x >= 0 && p.x <= 112),
                "centripetal Catmull-Rom (smoothness={smoothness}) must not overshoot [0, 112]: {sampled:?}"
            );
        }
    }
}
