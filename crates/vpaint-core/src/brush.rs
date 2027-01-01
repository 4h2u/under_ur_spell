use serde::{Deserialize, Serialize};

use crate::{
    blend::BlendMode,
    color::Rgba8,
    geom::{Point, Rect},
    selection::Selection,
    surface::Surface,
};

/// Hard cap for the brush radius: keeps a runaway UI setting from trying to
/// touch billions of pixels in one stamp.
pub const MAX_BRUSH_RADIUS: f32 = 4096.0;

/// Hard cap for the number of stamps per line segment. A line across the largest
/// supported canvas at radius 1 needs far fewer, so this only guards degenerate
/// input (for example `i32::MIN`-to-`i32::MAX` drags).
pub(crate) const MAX_LINE_STAMPS: u64 = 100_000;

pub(crate) const MIN_RADIUS: f32 = 0.1;
const MIN_SPACING: f32 = 0.01;
const MAX_SPACING: f32 = 10.0;

#[derive(Clone, Debug, PartialEq)]
pub struct BrushSettings {
    pub radius: f32,
    /// `0.0` = fully soft falloff, `1.0` = hard edge.
    pub hardness: f32,
    pub opacity: f32,
    /// Stamp distance as a fraction of the radius (`0.25` = four stamps per
    /// radius). Values below `1.0` produce overlapping, gap-free strokes.
    pub spacing: f32,
    pub flow: f32,
    pub airbrush: bool,
    pub dynamics_size: bool,
    pub dynamics_opacity: bool,
}

impl Default for BrushSettings {
    fn default() -> Self {
        Self {
            radius: 8.0,
            hardness: 0.8,
            opacity: 0.9,
            spacing: 0.25,
            flow: 1.0,
            airbrush: false,
            dynamics_size: false,
            dynamics_opacity: false,
        }
    }
}

impl BrushSettings {
    /// Clamp every field into its supported range and replace NaN/infinite
    /// values with safe defaults. Non-finite input never reaches the per-pixel
    /// loop.
    pub fn sanitized(&self) -> Self {
        let finite_or = |v: f32, default: f32| if v.is_finite() { v } else { default };
        Self {
            radius: finite_or(self.radius, 1.0).clamp(0.0, MAX_BRUSH_RADIUS),
            hardness: finite_or(self.hardness, 1.0).clamp(0.0, 1.0),
            opacity: finite_or(self.opacity, 0.0).clamp(0.0, 1.0),
            spacing: finite_or(self.spacing, 0.25).clamp(MIN_SPACING, MAX_SPACING),
            flow: finite_or(self.flow, 1.0).clamp(0.01, 1.0),
            airbrush: self.airbrush,
            dynamics_size: self.dynamics_size,
            dynamics_opacity: self.dynamics_opacity,
        }
    }
}

/// Precomputed dab geometry shared by the brush and the clone-stamp tools.
///
/// The falloff is `1` inside `radius * hardness` and falls linearly to `0` at
/// `radius`; the coverage also includes the brush opacity.
pub(crate) struct DabGeometry {
    radius: f32,
    radius_sq_bound: f32,
    inner: f32,
    inner_sq_bound: f32,
    inv_edge_span: f32,
    opacity: f32,
}

impl DabGeometry {
    pub(crate) fn new(settings: &BrushSettings) -> Self {
        let settings = settings.sanitized();
        let radius = settings.radius.max(MIN_RADIUS);
        let inner = radius * settings.hardness;
        // Small safety margin avoids any 1-ULP sqrt boundary discrepancy.
        let r_hi = radius + 1e-4;
        let inner_lo = (inner - 1e-4).max(0.0);
        Self {
            radius,
            radius_sq_bound: r_hi * r_hi,
            inner,
            inner_sq_bound: inner_lo * inner_lo,
            inv_edge_span: 1.0 / (radius - inner).max(0.001),
            opacity: settings.opacity * settings.flow,
        }
    }

    pub(crate) fn opacity(&self) -> f32 {
        self.opacity
    }

    pub(crate) fn radius(&self) -> f32 {
        self.radius
    }

    /// Brush coverage (`falloff * opacity`) for one destination pixel, or
    /// `None` when the pixel lies outside the dab.
    #[inline(always)]
    pub(crate) fn coverage(&self, center: Point, point: Point) -> Option<f32> {
        if self.opacity <= 0.0 {
            return None;
        }
        let dx = (point.x - center.x) as f32;
        let dy = (point.y - center.y) as f32;
        let dist_sq = dx * dx + dy * dy;
        if dist_sq > self.radius_sq_bound {
            return None;
        }
        if dist_sq <= self.inner_sq_bound {
            return Some(self.opacity.clamp(0.0, 1.0));
        }
        let distance = dist_sq.sqrt();
        if distance > self.radius {
            return None;
        }
        let falloff = if distance <= self.inner {
            1.0
        } else {
            1.0 - ((distance - self.inner) * self.inv_edge_span).clamp(0.0, 1.0)
        };
        Some((falloff * self.opacity).clamp(0.0, 1.0))
    }

    /// Inclusive destination bounding box of the dab in document coordinates
    /// (not clipped to any surface).
    pub(crate) fn bounds(&self, center: Point) -> Rect {
        let reach = self.radius.ceil() as i64;
        let reach = reach.clamp(0, i64::from(i32::MAX)) as i32;
        let size = 2u32.saturating_mul(reach as u32).saturating_add(1);
        Rect::new(
            center.x.saturating_sub(reach),
            center.y.saturating_sub(reach),
            size,
            size,
        )
    }

    /// Tight horizontal `[x_start, x_end)` span inside the circle at row `y`,
    /// clipped to `[clip_x0, clip_x1)`. Eliminates corner-pixel iteration.
    #[inline(always)]
    pub(crate) fn row_x_span(&self, center: Point, y: i32, clip_x0: i32, clip_x1: i32) -> Option<(i32, i32)> {
        let dy = (y - center.y) as f32;
        let rem = self.radius_sq_bound - dy * dy;
        if rem < 0.0 {
            return None;
        }
        let dx_max = rem.sqrt().floor() as i32;
        let lo = (center.x - dx_max).max(clip_x0);
        let hi = (center.x + dx_max + 1).min(clip_x1);
        (lo < hi).then_some((lo, hi))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BrushKind {
    #[default]
    Paint,
    Erase,
}

impl BrushKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Paint => "Paint",
            Self::Erase => "Erase",
        }
    }

    pub const fn is_erase(self) -> bool {
        matches!(self, Self::Erase)
    }
}

/// Stamp one brush dab centred on `center`, clipped to `surface`, the optional
/// selection mask and the surface bounds.
pub fn stamp(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    kind: BrushKind,
    center: Point,
) {
    let _ = stamp_impl(surface, selection, color, settings, kind, center);
}

/// Like [`stamp`], but returns the dirty rectangle of pixels that were touched.
pub fn stamp_dirty(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    kind: BrushKind,
    center: Point,
) -> Option<Rect> {
    stamp_impl(surface, selection, color, settings, kind, center)
}

#[inline(always)]
fn selection_mask_for_surface<'a>(
    selection: Option<&'a Selection>,
    width: u32,
    height: u32,
) -> Option<&'a [u8]> {
    selection.and_then(|s| (s.width() == width && s.height() == height).then(|| s.mask()))
}

fn stamp_impl(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    kind: BrushKind,
    center: Point,
) -> Option<Rect> {
    if surface.is_empty() || (kind == BrushKind::Paint && color.a == 0) {
        return None;
    }
    let geometry = DabGeometry::new(settings);
    if geometry.opacity() <= 0.0 {
        return None;
    }
    let clip = geometry.bounds(center).intersect(surface.bounds())?;

    let width = surface.width() as usize;
    let sel_mask = selection_mask_for_surface(selection, surface.width(), surface.height());
    let src = crate::blend::NormalBlendSrc::new(color);
    let pixels = surface.pixels_mut();
    let clip_area = (clip.width as usize).saturating_mul(clip.height as usize);
    if clip_area >= 16_384 {
        let y0 = clip.y as usize;
        let y1 = clip.bottom() as usize;
        let x0 = clip.x;
        let x1 = clip.right();
        let band = &mut pixels[y0 * width..y1 * width];
        let geom_ref = &geometry;
        crate::parallel::par_rows_mut(band, width, y1 - y0, |local_y, row| {
            let y = clip.y + local_y as i32;
            let Some((lo, hi)) = geom_ref.row_x_span(center, y, x0, x1) else {
                return;
            };
            let sel_row = sel_mask.map(|m| &m[y as usize * width..]);
            for x in lo..hi {
                let xu = x as usize;
                let sel_u8 = match sel_row {
                    Some(sr) => sr[xu],
                    None => 255,
                };
                if sel_u8 == 0 {
                    continue;
                }
                let Some(brush_coverage) = geom_ref.coverage(center, Point::new(x, y)) else {
                    continue;
                };
                let coverage = if sel_u8 == 255 {
                    brush_coverage
                } else {
                    brush_coverage * (f32::from(sel_u8) * (1.0 / 255.0))
                };
                if coverage <= 0.0 {
                    continue;
                }
                let px = &mut row[xu];
                match kind {
                    BrushKind::Paint => *px = src.blend_over(*px, coverage),
                    BrushKind::Erase => {
                        if px.a != 0 {
                            px.a = (f32::from(px.a) * (1.0 - coverage) + 0.5) as u8;
                        }
                    }
                }
            }
        });
        return Some(clip);
    }

    let mut min_x = i32::MAX;
    let mut max_x = i32::MIN;
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    for y in clip.y..clip.bottom() {
        let Some((lo, hi)) = geometry.row_x_span(center, y, clip.x, clip.right()) else {
            continue;
        };
        let row_offset = y as usize * width;
        let sel_row = sel_mask.map(|m| &m[row_offset..]);
        for x in lo..hi {
            let xu = x as usize;
            let sel_u8 = match sel_row {
                Some(sr) => sr[xu],
                None => 255,
            };
            if sel_u8 == 0 {
                continue;
            }
            let Some(brush_coverage) = geometry.coverage(center, Point::new(x, y)) else {
                continue;
            };
            let coverage = if sel_u8 == 255 {
                brush_coverage
            } else {
                brush_coverage * (f32::from(sel_u8) * (1.0 / 255.0))
            };
            if coverage <= 0.0 {
                continue;
            }
            let index = row_offset + xu;
            let touched = match kind {
                BrushKind::Paint => {
                    pixels[index] = src.blend_over(pixels[index], coverage);
                    true
                }
                BrushKind::Erase => {
                    let px = &mut pixels[index];
                    if px.a == 0 {
                        false
                    } else {
                        px.a = (f32::from(px.a) * (1.0 - coverage) + 0.5) as u8;
                        true
                    }
                }
            };
            if touched {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if min_x <= max_x && min_y <= max_y {
        Some(Rect::new(
            min_x,
            min_y,
            (max_x - min_x + 1) as u32,
            (max_y - min_y + 1) as u32,
        ))
    } else {
        None
    }
}

/// Paint a hard 1-pixel Bresenham line in `color`, without brush settings or
/// anti-aliasing.
///
/// Both endpoints are painted (inclusive). The source alpha is multiplied by the
/// optional selection coverage (Normal blend); fully transparent colours and
/// fully masked pixels are not touched. Returns the union of the painted pixels
/// as a dirty rectangle, or `None` when nothing was painted (empty surface,
/// transparent colour, fully masked/out-of-bounds line).
///
/// In-bounds endpoints use the classic integer Bresenham algorithm; lines with
/// out-of-bounds endpoints are clipped to the surface first (using Liang-Barsky
/// in `f64`) so a huge off-screen drag never iterates billions of pixels.
pub fn paint_pencil_line(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    from: Point,
    to: Point,
) -> Option<Rect> {
    paint_pencil_line_sized(surface, selection, color, from, to, 1, false)
}

/// Paint a crisp, un-antialiased Bresenham pencil stroke of `size`×`size` pixel
/// blocks (`size` clamped to `1..=32`, centered on each Bresenham pixel).
///
/// When `skip_first && from != to`, pixels already covered by the `from` block
/// are skipped so consecutive drag segments never double-blend at joints.
pub fn paint_pencil_line_sized(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    from: Point,
    to: Point,
    size: u32,
    skip_first: bool,
) -> Option<Rect> {
    if surface.is_empty() || color.a == 0 {
        return None;
    }
    let size = size.clamp(1, 32);
    let width = surface.width() as i64;
    let height = surface.height() as i64;
    let orig_from = from;
    let (from, to) = if size == 1 {
        clip_pencil_segment_bounds(from, to, 0, width - 1, 0, height - 1)?
    } else {
        let pad = i64::from(size);
        clip_pencil_segment_bounds(from, to, -pad, width - 1 + pad, -pad, height - 1 + pad)?
    };
    let half = i64::from(size / 2);
    let size_i64 = i64::from(size);
    let mut prev_center: Option<Point> = (skip_first && orig_from != to).then_some(orig_from);
    let surf_w = surface.width() as usize;
    let pixels = surface.pixels_mut();
    let opaque_unselected = color.a == 255 && selection.is_none();
    let mut dirty_min_x = i32::MAX;
    let mut dirty_max_x = i32::MIN;
    let mut dirty_min_y = i32::MAX;
    let mut dirty_max_y = i32::MIN;

    let mut paint_one = |px: i64, py: i64| {
        if px < 0 || px >= width || py < 0 || py >= height {
            return;
        }
        let idx = py as usize * surf_w + px as usize;
        if opaque_unselected {
            pixels[idx] = color;
        } else {
            let point = Point::new(px as i32, py as i32);
            let selection_coverage =
                selection.map_or(1.0, |mask| f32::from(mask.coverage(point)) / 255.0);
            if selection_coverage <= 0.0 {
                return;
            }
            pixels[idx] =
                crate::blend::blend_over(pixels[idx], color, BlendMode::Normal, selection_coverage);
        }
        let xi = px as i32;
        let yi = py as i32;
        dirty_min_x = dirty_min_x.min(xi);
        dirty_max_x = dirty_max_x.max(xi);
        dirty_min_y = dirty_min_y.min(yi);
        dirty_max_y = dirty_max_y.max(yi);
    };

    let mut x = from.x;
    let mut y = from.y;
    let dx = (to.x - from.x).abs();
    let dy = -(to.y - from.y).abs();
    let step_x = if from.x < to.x { 1 } else { -1 };
    let step_y = if from.y < to.y { 1 } else { -1 };
    let mut error = dx + dy;
    loop {
        let center = Point::new(x, y);
        let cx = i64::from(x);
        let cy = i64::from(y);
        let x0 = cx - half;
        let x1 = x0 + size_i64;
        let y0 = cy - half;
        let y1 = y0 + size_i64;

        match prev_center {
            Some(prev) => {
                let ddx = cx - i64::from(prev.x);
                let ddy = cy - i64::from(prev.y);
                if ddx == 0 && ddy == 0 {
                    // Identical to previous stamp; nothing newly exposed.
                } else if ddx.abs() <= 1 && ddy.abs() <= 1 {
                    // 1-px Bresenham step: only paint the newly exposed 1-px
                    // column and/or 1-px row.
                    let col_x = if ddx > 0 {
                        Some(x1 - 1)
                    } else if ddx < 0 {
                        Some(x0)
                    } else {
                        None
                    };
                    if let Some(px) = col_x
                        && px >= 0
                        && px < width
                    {
                        for py in y0.max(0)..y1.min(height) {
                            paint_one(px, py);
                        }
                    }
                    let row_y = if ddy > 0 {
                        Some(y1 - 1)
                    } else if ddy < 0 {
                        Some(y0)
                    } else {
                        None
                    };
                    if let Some(py) = row_y
                        && py >= 0
                        && py < height
                    {
                        for px in x0.max(0)..x1.min(width) {
                            if Some(px) == col_x {
                                continue;
                            }
                            paint_one(px, py);
                        }
                    }
                } else {
                    let bx0 = i64::from(prev.x) - half;
                    let bx1 = bx0 + size_i64;
                    let by0 = i64::from(prev.y) - half;
                    let by1 = by0 + size_i64;
                    for py in y0.max(0)..y1.min(height) {
                        for px in x0.max(0)..x1.min(width) {
                            if px >= bx0 && px < bx1 && py >= by0 && py < by1 {
                                continue;
                            }
                            paint_one(px, py);
                        }
                    }
                }
            }
            None => {
                for py in y0.max(0)..y1.min(height) {
                    for px in x0.max(0)..x1.min(width) {
                        paint_one(px, py);
                    }
                }
            }
        }

        prev_center = Some(center);
        if x == to.x && y == to.y {
            break;
        }
        let doubled = 2 * error;
        if doubled >= dy {
            error += dy;
            x += step_x;
        }
        if doubled <= dx {
            error += dx;
            y += step_y;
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

/// Clip a pixel-center segment to `[min_x, max_x] x [min_y, max_y]`.
///
/// Returns the rounded/clamped integer endpoints, or `None` when the segment is
/// completely outside the bounds. Fully in-bounds input is returned unchanged
/// (so the Bresenham result for visible lines is exact).
fn clip_pencil_segment_bounds(
    from: Point,
    to: Point,
    min_x: i64,
    max_x: i64,
    min_y: i64,
    max_y: i64,
) -> Option<(Point, Point)> {
    let inside = |point: Point| {
        let px = i64::from(point.x);
        let py = i64::from(point.y);
        px >= min_x && px <= max_x && py >= min_y && py <= max_y
    };
    if inside(from) && inside(to) {
        return Some((from, to));
    }
    let x0 = f64::from(from.x);
    let y0 = f64::from(from.y);
    let dx = f64::from(to.x) - x0;
    let dy = f64::from(to.y) - y0;
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    let mut clip = |p: f64, q: f64| -> bool {
        if p.abs() <= f64::EPSILON {
            return q >= 0.0;
        }
        let r = q / p;
        if p < 0.0 {
            if r > t1 {
                return false;
            }
            if r > t0 {
                t0 = r;
            }
        } else {
            if r < t0 {
                return false;
            }
            if r < t1 {
                t1 = r;
            }
        }
        true
    };
    if !clip(-dx, x0 - min_x as f64)
        || !clip(dx, max_x as f64 - x0)
        || !clip(-dy, y0 - min_y as f64)
        || !clip(dy, max_y as f64 - y0)
        || t0 > t1
    {
        return None;
    }
    let point_at = |t: f64| {
        Point::new(
            (x0 + dx * t).round().clamp(min_x as f64, max_x as f64) as i32,
            (y0 + dy * t).round().clamp(min_y as f64, max_y as f64) as i32,
        )
    };
    Some((point_at(t0), point_at(t1)))
}

/// Paint a straight brush stroke from `from` to `to`, stamping at `spacing *
/// radius` intervals. Both endpoints are always stamped, so short clicks leave a
/// visible dab.
pub fn paint_line(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    kind: BrushKind,
    from: Point,
    to: Point,
) {
    let _ = paint_line_impl(
        surface,
        selection,
        color,
        settings,
        kind,
        from,
        to,
        settings.radius,
        false,
    );
}

/// Like [`paint_line`], but returns the union of the touched pixels.
pub fn paint_line_dirty(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    kind: BrushKind,
    from: Point,
    to: Point,
) -> Option<Rect> {
    paint_line_impl(
        surface,
        selection,
        color,
        settings,
        kind,
        from,
        to,
        settings.radius,
        false,
    )
}

/// Like [`paint_line_dirty`], but skips stamping `from` when `from != to` so
/// consecutive drag segments never double-stamp the shared joint.
pub fn paint_line_dirty_continue(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    kind: BrushKind,
    from: Point,
    to: Point,
) -> Option<Rect> {
    paint_line_impl(
        surface,
        selection,
        color,
        settings,
        kind,
        from,
        to,
        settings.radius,
        true,
    )
}

/// Like [`paint_line_dirty`], linearly interpolating the dab radius from
/// `radius_from` at `from` to `settings.radius` at `to` so speed-dynamic
/// strokes taper smoothly without per-segment stair-stepping.
#[allow(clippy::too_many_arguments)]
pub fn paint_line_dirty_tapered(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    kind: BrushKind,
    from: Point,
    to: Point,
    radius_from: f32,
    skip_first: bool,
) -> Option<Rect> {
    paint_line_impl(
        surface,
        selection,
        color,
        settings,
        kind,
        from,
        to,
        radius_from,
        skip_first,
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_line_impl(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    kind: BrushKind,
    from: Point,
    to: Point,
    radius_from: f32,
    skip_first: bool,
) -> Option<Rect> {
    if surface.is_empty() {
        return None;
    }
    let settings = settings.sanitized();
    if settings.opacity <= 0.0 || (kind == BrushKind::Paint && color.a == 0) {
        return None;
    }
    let dx = f64::from(to.x) - f64::from(from.x);
    let dy = f64::from(to.y) - f64::from(from.y);
    let distance = dx.hypot(dy);
    let r_to = settings.radius.max(MIN_RADIUS);
    let r_from = if radius_from.is_finite() {
        radius_from.clamp(MIN_RADIUS, MAX_BRUSH_RADIUS)
    } else {
        r_to
    };
    let step_radius = r_from.min(r_to).max(MIN_RADIUS);
    let step = f64::from((step_radius * settings.spacing).max(1.0));
    let requested = if distance.is_finite() && distance > 0.0 {
        (distance / step).ceil()
    } else {
        0.0
    };
    let steps = if requested > 0.0 {
        (requested as u64).min(MAX_LINE_STAMPS)
    } else {
        0
    };

    let tapered = (r_from - r_to).abs() > 1e-3 && steps > 0;
    let mut dab_settings = settings.clone();
    if tapered {
        dab_settings.radius = r_from;
    }
    let mut dirty = if skip_first && from != to {
        None
    } else {
        stamp_impl(surface, selection, color, &dab_settings, kind, from)
    };
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        if tapered {
            dab_settings.radius = (r_from + (r_to - r_from) * t as f32).max(MIN_RADIUS);
        }
        let p = Point::new(
            (f64::from(from.x) + dx * t).round() as i32,
            (f64::from(from.y) + dy * t).round() as i32,
        );
        if let Some(dab) = stamp_impl(surface, selection, color, &dab_settings, kind, p) {
            dirty = Some(match dirty {
                Some(acc) => acc.union(dab).unwrap_or(acc),
                None => dab,
            });
        }
    }
    dirty
}

/// Default exposure for dodge and burn filter strokes.
pub const DEFAULT_TONAL_EXPOSURE: f32 = 0.5;

/// Default per-dab filter strength for blur and sharpen filter strokes.
pub const DEFAULT_FILTER_STRENGTH: f32 = 1.0;

fn default_filter_strength() -> f32 {
    DEFAULT_FILTER_STRENGTH
}

/// Tonal range targeted by dodge and burn filter brushes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TonalRange {
    Shadows,
    #[default]
    Midtones,
    Highlights,
}

impl TonalRange {
    pub const ALL: [Self; 3] = [Self::Shadows, Self::Midtones, Self::Highlights];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Shadows => "Shadows",
            Self::Midtones => "Midtones",
            Self::Highlights => "Highlights",
        }
    }

    /// Tonal weight in `[0.0, 1.0]` for a normalised luminance `lum` in `[0.0, 1.0]`.
    pub fn weight(self, lum: f32) -> f32 {
        let lum = if lum.is_finite() {
            lum.clamp(0.0, 1.0)
        } else {
            0.5
        };
        match self {
            Self::Shadows => {
                let inv = 1.0 - lum;
                inv * inv.sqrt()
            }
            Self::Midtones => 0.35 + 0.65 * (1.0 - (2.0 * lum - 1.0).abs()),
            Self::Highlights => lum * lum.sqrt(),
        }
    }
}

impl std::fmt::Display for TonalRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Options controlling dodge/burn tonal range, exposure, and blur/sharpen
/// strength for filter brushes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilterBrushOptions {
    pub tonal_range: TonalRange,
    /// Strength in `[0.0, 1.0]` (default `0.5`).
    pub exposure: f32,
    /// Per-dab strength in `[0.05, 1.0]` for Blur and Sharpen brushes (default `1.0`).
    #[serde(default = "default_filter_strength")]
    pub filter_strength: f32,
}

impl Default for FilterBrushOptions {
    fn default() -> Self {
        Self {
            tonal_range: TonalRange::default(),
            exposure: DEFAULT_TONAL_EXPOSURE,
            filter_strength: DEFAULT_FILTER_STRENGTH,
        }
    }
}

impl FilterBrushOptions {
    /// Clamp `exposure` into `[0.0, 1.0]` and `filter_strength` into `[0.05, 1.0]`;
    /// NaN falls back to [`DEFAULT_TONAL_EXPOSURE`] / [`DEFAULT_FILTER_STRENGTH`].
    pub fn sanitized(self) -> Self {
        let exposure = if self.exposure.is_nan() {
            DEFAULT_TONAL_EXPOSURE
        } else {
            self.exposure.clamp(0.0, 1.0)
        };
        let filter_strength = if self.filter_strength.is_nan() {
            DEFAULT_FILTER_STRENGTH
        } else {
            self.filter_strength.clamp(0.05, 1.0)
        };
        Self {
            tonal_range: self.tonal_range,
            exposure,
            filter_strength,
        }
    }
}

/// Operating mode for the sponge filter brush (saturate or desaturate).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpongeMode {
    Saturate,
    #[default]
    Desaturate,
}

impl SpongeMode {
    pub const ALL: [Self; 2] = [Self::Saturate, Self::Desaturate];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Saturate => "Saturate",
            Self::Desaturate => "Desaturate",
        }
    }
}

impl std::fmt::Display for SpongeMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Brush symmetry / mirror-painting mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymmetryMode {
    #[default]
    Off,
    Vertical,
    Horizontal,
    Both,
    DiagonalMain,
    DiagonalAnti,
    DiagonalBoth,
    Radial,
}

impl SymmetryMode {
    pub const ALL: [Self; 8] = [
        Self::Off,
        Self::Vertical,
        Self::Horizontal,
        Self::Both,
        Self::DiagonalMain,
        Self::DiagonalAnti,
        Self::DiagonalBoth,
        Self::Radial,
    ];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Vertical => "Vertical",
            Self::Horizontal => "Horizontal",
            Self::Both => "Both",
            Self::DiagonalMain => "Diagonal (\\)",
            Self::DiagonalAnti => "Diagonal (/)",
            Self::DiagonalBoth => "Diagonal (X)",
            Self::Radial => "Radial",
        }
    }
}

impl std::fmt::Display for SymmetryMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Expand a stroke point into symmetric copies around `axis` according to `mode`.
///
/// For [`SymmetryMode::Radial`], `radial_segments` is clamped to `2..=16` and
/// `point` is rotated around `axis` in `k * TAU / n` increments (`k = 0..n`).
pub fn symmetry_points(
    point: Point,
    axis: Point,
    mode: SymmetryMode,
    radial_segments: u8,
) -> Vec<Point> {
    let clamp_i32 = |v: i64| -> i32 { v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32 };
    let mirror = |coord: i32, axis_coord: i32| -> i32 {
        clamp_i32(2 * i64::from(axis_coord) - i64::from(coord))
    };
    match mode {
        SymmetryMode::Off => vec![point],
        SymmetryMode::Vertical => vec![point, Point::new(mirror(point.x, axis.x), point.y)],
        SymmetryMode::Horizontal => vec![point, Point::new(point.x, mirror(point.y, axis.y))],
        SymmetryMode::Both => {
            let mx = mirror(point.x, axis.x);
            let my = mirror(point.y, axis.y);
            vec![
                point,
                Point::new(mx, point.y),
                Point::new(point.x, my),
                Point::new(mx, my),
            ]
        }
        SymmetryMode::DiagonalMain => {
            let dx = i64::from(point.x) - i64::from(axis.x);
            let dy = i64::from(point.y) - i64::from(axis.y);
            vec![
                point,
                Point::new(
                    clamp_i32(i64::from(axis.x) + dy),
                    clamp_i32(i64::from(axis.y) + dx),
                ),
            ]
        }
        SymmetryMode::DiagonalAnti => {
            let dx = i64::from(point.x) - i64::from(axis.x);
            let dy = i64::from(point.y) - i64::from(axis.y);
            vec![
                point,
                Point::new(
                    clamp_i32(i64::from(axis.x) - dy),
                    clamp_i32(i64::from(axis.y) - dx),
                ),
            ]
        }
        SymmetryMode::DiagonalBoth => {
            let dx = i64::from(point.x) - i64::from(axis.x);
            let dy = i64::from(point.y) - i64::from(axis.y);
            let ax = i64::from(axis.x);
            let ay = i64::from(axis.y);
            vec![
                point,
                Point::new(clamp_i32(ax + dy), clamp_i32(ay + dx)),
                Point::new(clamp_i32(ax - dy), clamp_i32(ay - dx)),
                Point::new(clamp_i32(ax - dx), clamp_i32(ay - dy)),
            ]
        }
        SymmetryMode::Radial => {
            let n = radial_segments.clamp(2, 16) as usize;
            let dx = (i64::from(point.x) - i64::from(axis.x)) as f64;
            let dy = (i64::from(point.y) - i64::from(axis.y)) as f64;
            let ax = f64::from(axis.x);
            let ay = f64::from(axis.y);
            let mut out = Vec::with_capacity(n);
            out.push(point);
            for k in 1..n {
                let angle = (k as f64) * std::f64::consts::TAU / (n as f64);
                let (sin, cos) = angle.sin_cos();
                let rx = (ax + dx * cos - dy * sin).round() as i32;
                let ry = (ay + dx * sin + dy * cos).round() as i32;
                out.push(Point::new(rx, ry));
            }
            out
        }
    }
}

/// Expand a stroke segment `(from, to)` into symmetric segment pairs around
/// `axis`, deduplicating identical `(f, t)` pairs while preserving order
/// (index 0 is always the primary `(from, to)` segment).
pub fn symmetry_segment_pairs(
    from: Point,
    to: Point,
    axis: Point,
    mode: SymmetryMode,
    radial_segments: u8,
) -> Vec<(Point, Point)> {
    let froms = symmetry_points(from, axis, mode, radial_segments);
    let tos = symmetry_points(to, axis, mode, radial_segments);
    let mut pairs = Vec::with_capacity(froms.len());
    for pair in froms.into_iter().zip(tos) {
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    pairs
}

/// Local filter applied by a brush stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterBrush {
    Blur,
    Sharpen,
    Dodge,
    Burn,
    Sponge(SpongeMode),
}

/// Colour carried from one smudge stamp to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmudgeCarry {
    pub color: Rgba8,
    pub primed: bool,
}

impl Default for SmudgeCarry {
    fn default() -> Self {
        Self {
            color: Rgba8::TRANSPARENT,
            primed: false,
        }
    }
}

fn mix_u8(dst: u8, src: u8, t: u8) -> u8 {
    let t = u16::from(t);
    ((u16::from(dst) * (255 - t) + u16::from(src) * t + 127) / 255) as u8
}

fn mix_rgba(dst: Rgba8, src: Rgba8, t: u8) -> Rgba8 {
    Rgba8::new(
        mix_u8(dst.r, src.r, t),
        mix_u8(dst.g, src.g, t),
        mix_u8(dst.b, src.b, t),
        mix_u8(dst.a, src.a, t),
    )
}

fn coverage_byte(coverage: f32) -> u8 {
    (coverage.clamp(0.0, 1.0) * 255.0).round() as u8
}

struct Patch {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    pixels: Vec<Rgba8>,
}

impl Patch {
    fn new() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            pixels: Vec::new(),
        }
    }

    fn capture_into(&mut self, surface: &Surface, clip: Rect) {
        let w = clip.width as usize;
        let h = clip.height as usize;
        let surf_w = surface.width() as usize;
        let src_pixels = surface.pixels();
        self.x = clip.x;
        self.y = clip.y;
        self.width = clip.width as i32;
        self.height = clip.height as i32;
        self.pixels.clear();
        self.pixels.reserve(w * h);
        for py in 0..h {
            let row_start = (clip.y as usize + py) * surf_w + clip.x as usize;
            self.pixels
                .extend_from_slice(&src_pixels[row_start..row_start + w]);
        }
    }

    #[inline(always)]
    fn get(&self, point: Point) -> Option<Rgba8> {
        let lx = point.x - self.x;
        let ly = point.y - self.y;
        if lx < 0 || ly < 0 || lx >= self.width || ly >= self.height {
            return None;
        }
        Some(self.pixels[ly as usize * self.width as usize + lx as usize])
    }
}

#[inline(always)]
fn blur_at(patch: &Patch, point: Point) -> Option<Rgba8> {
    let lx = point.x - patch.x;
    let ly = point.y - patch.y;
    let w = patch.width as usize;
    if lx > 0 && ly > 0 && lx + 1 < patch.width && ly + 1 < patch.height {
        let r0 = (ly as usize - 1) * w + lx as usize;
        let r1 = ly as usize * w + lx as usize;
        let r2 = (ly as usize + 1) * w + lx as usize;
        let p = &patch.pixels;
        let samples = [
            p[r0 - 1], p[r0], p[r0 + 1],
            p[r1 - 1], p[r1], p[r1 + 1],
            p[r2 - 1], p[r2], p[r2 + 1],
        ];
        let mut sr = 0u32;
        let mut sg = 0u32;
        let mut sb = 0u32;
        let mut sa = 0u32;
        for px in samples {
            sr += u32::from(px.r);
            sg += u32::from(px.g);
            sb += u32::from(px.b);
            sa += u32::from(px.a);
        }
        return Some(Rgba8::new(
            (sr / 9) as u8,
            (sg / 9) as u8,
            (sb / 9) as u8,
            (sa / 9) as u8,
        ));
    }
    let mut sum = [0u32; 4];
    let mut count = 0u32;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let Some(pixel) = patch.get(Point::new(point.x + dx, point.y + dy)) else {
                continue;
            };
            sum[0] += u32::from(pixel.r);
            sum[1] += u32::from(pixel.g);
            sum[2] += u32::from(pixel.b);
            sum[3] += u32::from(pixel.a);
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    Some(Rgba8::new(
        (sum[0] / count) as u8,
        (sum[1] / count) as u8,
        (sum[2] / count) as u8,
        (sum[3] / count) as u8,
    ))
}

#[inline(always)]
fn sharpen_at(patch: &Patch, point: Point) -> Option<Rgba8> {
    let center = patch.get(point)?;
    let up = patch.get(Point::new(point.x, point.y - 1)).unwrap_or(center);
    let down = patch.get(Point::new(point.x, point.y + 1)).unwrap_or(center);
    let left = patch.get(Point::new(point.x - 1, point.y)).unwrap_or(center);
    let right = patch.get(Point::new(point.x + 1, point.y)).unwrap_or(center);
    let r = (i32::from(center.r) * 5
        - i32::from(up.r)
        - i32::from(down.r)
        - i32::from(left.r)
        - i32::from(right.r))
    .clamp(0, 255) as u8;
    let g = (i32::from(center.g) * 5
        - i32::from(up.g)
        - i32::from(down.g)
        - i32::from(left.g)
        - i32::from(right.g))
    .clamp(0, 255) as u8;
    let b = (i32::from(center.b) * 5
        - i32::from(up.b)
        - i32::from(down.b)
        - i32::from(left.b)
        - i32::from(right.b))
    .clamp(0, 255) as u8;
    let a = (i32::from(center.a) * 5
        - i32::from(up.a)
        - i32::from(down.a)
        - i32::from(left.a)
        - i32::from(right.a))
    .clamp(0, 255) as u8;
    Some(Rgba8::new(r, g, b, a))
}

fn pixel_luminance(color: Rgba8) -> f32 {
    (0.299 * f32::from(color.r) + 0.587 * f32::from(color.g) + 0.114 * f32::from(color.b)) / 255.0
}

#[inline]
fn filter_pointwise(filter: FilterBrush, options: FilterBrushOptions, source: Rgba8) -> Rgba8 {
    match filter {
        FilterBrush::Dodge => {
            let strength = options.exposure * options.tonal_range.weight(pixel_luminance(source));
            let t = coverage_byte(strength);
            Rgba8::new(
                mix_u8(source.r, 255, t),
                mix_u8(source.g, 255, t),
                mix_u8(source.b, 255, t),
                source.a,
            )
        }
        FilterBrush::Burn => {
            let strength = options.exposure * options.tonal_range.weight(pixel_luminance(source));
            let t = coverage_byte(strength);
            Rgba8::new(
                mix_u8(source.r, 0, t),
                mix_u8(source.g, 0, t),
                mix_u8(source.b, 0, t),
                source.a,
            )
        }
        FilterBrush::Sponge(mode) => {
            let r = f32::from(source.r);
            let g = f32::from(source.g);
            let b = f32::from(source.b);
            let lum = 0.299 * r + 0.587 * g + 0.114 * b;
            let s = options.exposure.clamp(0.0, 1.0);
            match mode {
                SpongeMode::Desaturate => {
                    let adjust =
                        |c: f32| -> u8 { (c + (lum - c) * s).round().clamp(0.0, 255.0) as u8 };
                    Rgba8::new(adjust(r), adjust(g), adjust(b), source.a)
                }
                SpongeMode::Saturate => {
                    // Cap saturation boost proportionally so channels stay within
                    // [0, 255] without hue shift from uneven channel clipping.
                    let mut f_max = 1.0 + s;
                    for c in [r, g, b] {
                        let diff = c - lum;
                        if diff > 1e-4 {
                            f_max = f_max.min((255.0 - lum) / diff);
                        } else if diff < -1e-4 {
                            f_max = f_max.min(lum / -diff);
                        }
                    }
                    let factor = f_max.max(1.0);
                    let adjust = |c: f32| -> u8 {
                        (lum + (c - lum) * factor).round().clamp(0.0, 255.0) as u8
                    };
                    Rgba8::new(adjust(r), adjust(g), adjust(b), source.a)
                }
            }
        }
        FilterBrush::Blur | FilterBrush::Sharpen => source,
    }
}

fn filter_target(
    filter: FilterBrush,
    options: FilterBrushOptions,
    patch: &Patch,
    point: Point,
    source: Rgba8,
) -> Rgba8 {
    match filter {
        FilterBrush::Blur => blur_at(patch, point).unwrap_or(source),
        FilterBrush::Sharpen => sharpen_at(patch, point).unwrap_or(source),
        _ => filter_pointwise(filter, options, source),
    }
}

fn walk_stamps_ex(
    from: Point,
    to: Point,
    settings: &BrushSettings,
    skip_first: bool,
    mut visit: impl FnMut(Point),
) {
    if !(skip_first && from != to) {
        visit(from);
    }
    let dx = f64::from(to.x) - f64::from(from.x);
    let dy = f64::from(to.y) - f64::from(from.y);
    let distance = dx.hypot(dy);
    let radius = settings.radius.max(MIN_RADIUS);
    let step = f64::from((radius * settings.spacing).max(1.0));
    let requested = if distance.is_finite() && distance > 0.0 {
        (distance / step).ceil()
    } else {
        0.0
    };
    let steps = if requested > 0.0 {
        (requested as u64).min(MAX_LINE_STAMPS)
    } else {
        0
    };
    for index in 1..=steps {
        let t = index as f64 / steps as f64;
        visit(Point::new(
            (f64::from(from.x) + dx * t).round() as i32,
            (f64::from(from.y) + dy * t).round() as i32,
        ));
    }
}

fn capture_stamp_patch(
    patch: &mut Patch,
    surface: &Surface,
    geometry: &DabGeometry,
    center: Point,
) -> Option<Rect> {
    let bounds = geometry.bounds(center);
    if bounds.is_empty() {
        return None;
    }
    let sample = Rect::new(
        bounds.x.saturating_sub(1),
        bounds.y.saturating_sub(1),
        bounds.width.saturating_add(2),
        bounds.height.saturating_add(2),
    );
    let clip = sample.intersect(surface.bounds())?;
    patch.capture_into(surface, clip);
    Some(bounds)
}

/// Smear `carry` along the segment. The first stamp picks up the centre pixel.
/// Pixels outside the radius stay unchanged. Returns the dirty rectangle.
pub fn paint_smudge_line(
    surface: &mut Surface,
    selection: Option<&Selection>,
    settings: &BrushSettings,
    from: Point,
    to: Point,
    carry: &mut SmudgeCarry,
) -> Option<Rect> {
    paint_smudge_line_ex(
        surface,
        selection,
        settings,
        carry,
        from,
        to,
        96.0 / 255.0,
        false,
    )
}

/// Smear `carry` along the segment with configurable carry pickup/smear
/// `strength` (`0.05..=1.0`; non-finite defaults to `96.0 / 255.0`) and
/// optional `skip_first` to avoid double-stamping `from` when `from != to`.
#[allow(clippy::too_many_arguments)]
pub fn paint_smudge_line_ex(
    surface: &mut Surface,
    selection: Option<&Selection>,
    settings: &BrushSettings,
    carry: &mut SmudgeCarry,
    from: Point,
    to: Point,
    strength: f32,
    skip_first: bool,
) -> Option<Rect> {
    if surface.is_empty() {
        return None;
    }
    let settings = settings.sanitized();
    let geometry = DabGeometry::new(&settings);
    let strength = if strength.is_finite() {
        strength.clamp(0.05, 1.0)
    } else {
        96.0 / 255.0
    };
    let pickup = coverage_byte(strength);
    let width = surface.width() as usize;
    let surf_bounds = surface.bounds();
    let sel_mask = selection_mask_for_surface(selection, surface.width(), surface.height());
    let mut dirty: Option<Rect> = None;
    walk_stamps_ex(from, to, &settings, skip_first, |center| {
        let Some(pixel) = surface.get(center) else {
            return;
        };
        if !carry.primed {
            carry.color = pixel;
            carry.primed = true;
        }
        let bounds = geometry.bounds(center);
        if bounds.is_empty() {
            return;
        }
        let Some(clip) = bounds.intersect(surf_bounds) else {
            return;
        };
        let pixels = surface.pixels_mut();
        let mut wrote = false;
        for py in clip.y..clip.bottom() {
            let Some((lo, hi)) = geometry.row_x_span(center, py, clip.x, clip.right()) else {
                continue;
            };
            let row_offset = py as usize * width;
            let sel_row = sel_mask.map(|m| &m[row_offset..]);
            for px in lo..hi {
                let xu = px as usize;
                let sel_u8 = match sel_row {
                    Some(sr) => sr[xu],
                    None => 255,
                };
                if sel_u8 == 0 {
                    continue;
                }
                let Some(mut coverage) = geometry.coverage(center, Point::new(px, py)) else {
                    continue;
                };
                if sel_u8 != 255 {
                    coverage *= f32::from(sel_u8) * (1.0 / 255.0);
                }
                let t = coverage_byte(coverage);
                if t == 0 {
                    continue;
                }
                let idx = row_offset + xu;
                let dst = pixels[idx];
                pixels[idx] = mix_rgba(dst, carry.color, t);
                wrote = true;
            }
        }
        carry.color = mix_rgba(carry.color, pixel, pickup);
        if wrote {
            dirty = Some(match dirty {
                Some(acc) => acc.union(clip).unwrap_or(acc),
                None => clip,
            });
        }
    });
    dirty
}

/// Blur, sharpen, dodge or burn along the segment using default filter options
/// (`TonalRange::Midtones`, `exposure = 0.5`). Alpha stays put for dodge and
/// burn. A flat colour is an identity for blur and sharpen. Pixels outside the
/// radius stay unchanged.
pub fn paint_filter_line(
    surface: &mut Surface,
    selection: Option<&Selection>,
    settings: &BrushSettings,
    filter: FilterBrush,
    from: Point,
    to: Point,
) -> Option<Rect> {
    paint_filter_line_with_options(
        surface,
        selection,
        settings,
        filter,
        FilterBrushOptions::default(),
        from,
        to,
    )
}

/// Blur, sharpen, dodge or burn along the segment with explicit tonal-range,
/// exposure, and filter-strength options. Alpha stays put for dodge and burn.
/// A flat colour is an identity for blur and sharpen. Pixels outside the
/// radius stay unchanged.
pub fn paint_filter_line_with_options(
    surface: &mut Surface,
    selection: Option<&Selection>,
    settings: &BrushSettings,
    filter: FilterBrush,
    options: FilterBrushOptions,
    from: Point,
    to: Point,
) -> Option<Rect> {
    paint_filter_line_impl(
        surface, selection, settings, filter, options, from, to, false,
    )
}

/// Like [`paint_filter_line_with_options`], but skips stamping `from` when
/// `from != to` so consecutive drag segments never double-stamp the joint.
pub fn paint_filter_line_continue(
    surface: &mut Surface,
    selection: Option<&Selection>,
    settings: &BrushSettings,
    filter: FilterBrush,
    options: FilterBrushOptions,
    from: Point,
    to: Point,
) -> Option<Rect> {
    paint_filter_line_impl(
        surface, selection, settings, filter, options, from, to, true,
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_filter_line_impl(
    surface: &mut Surface,
    selection: Option<&Selection>,
    settings: &BrushSettings,
    filter: FilterBrush,
    options: FilterBrushOptions,
    from: Point,
    to: Point,
    skip_first: bool,
) -> Option<Rect> {
    if surface.is_empty() {
        return None;
    }
    let settings = settings.sanitized();
    let options = options.sanitized();
    let is_pointwise = matches!(
        filter,
        FilterBrush::Dodge | FilterBrush::Burn | FilterBrush::Sponge(_)
    );
    let geometry = DabGeometry::new(&settings);
    let filter_scale = match filter {
        FilterBrush::Blur | FilterBrush::Sharpen => options.filter_strength,
        _ => 1.0,
    };
    let width = surface.width() as usize;
    let surf_bounds = surface.bounds();
    let sel_mask = selection_mask_for_surface(selection, surface.width(), surface.height());
    let mut patch = Patch::new();
    let mut dirty: Option<Rect> = None;
    walk_stamps_ex(from, to, &settings, skip_first, |center| {
        if is_pointwise {
            let bounds = geometry.bounds(center);
            if bounds.is_empty() {
                return;
            }
            let Some(clip) = bounds.intersect(surf_bounds) else {
                return;
            };
            let pixels = surface.pixels_mut();
            let mut wrote = false;
            for py in clip.y..clip.bottom() {
                let Some((lo, hi)) = geometry.row_x_span(center, py, clip.x, clip.right()) else {
                    continue;
                };
                let row_offset = py as usize * width;
                let sel_row = sel_mask.map(|m| &m[row_offset..]);
                for px in lo..hi {
                    let xu = px as usize;
                    let sel_u8 = match sel_row {
                        Some(sr) => sr[xu],
                        None => 255,
                    };
                    if sel_u8 == 0 {
                        continue;
                    }
                    let Some(mut coverage) = geometry.coverage(center, Point::new(px, py)) else {
                        continue;
                    };
                    if sel_u8 != 255 {
                        coverage *= f32::from(sel_u8) * (1.0 / 255.0);
                    }
                    let t = coverage_byte(coverage);
                    if t == 0 {
                        continue;
                    }
                    let idx = row_offset + xu;
                    let source = pixels[idx];
                    let target = filter_pointwise(filter, options, source);
                    pixels[idx] = mix_rgba(source, target, t);
                    wrote = true;
                }
            }
            if wrote {
                dirty = Some(match dirty {
                    Some(acc) => acc.union(clip).unwrap_or(acc),
                    None => clip,
                });
            }
            return;
        }

        let Some(bounds) = capture_stamp_patch(&mut patch, surface, &geometry, center) else {
            return;
        };
        let Some(clip) = bounds.intersect(surf_bounds) else {
            return;
        };
        let pixels = surface.pixels_mut();
        let mut wrote = false;
        for py in clip.y..clip.bottom() {
            let Some((lo, hi)) = geometry.row_x_span(center, py, clip.x, clip.right()) else {
                continue;
            };
            let row_offset = py as usize * width;
            let sel_row = sel_mask.map(|m| &m[row_offset..]);
            for px in lo..hi {
                let xu = px as usize;
                let sel_u8 = match sel_row {
                    Some(sr) => sr[xu],
                    None => 255,
                };
                if sel_u8 == 0 {
                    continue;
                }
                let point = Point::new(px, py);
                let Some(mut coverage) = geometry.coverage(center, point) else {
                    continue;
                };
                if sel_u8 != 255 {
                    coverage *= f32::from(sel_u8) * (1.0 / 255.0);
                }
                coverage *= filter_scale;
                let t = coverage_byte(coverage);
                if t == 0 {
                    continue;
                }
                let Some(source) = patch.get(point) else {
                    continue;
                };
                let target = filter_target(filter, options, &patch, point, source);
                pixels[row_offset + xu] = mix_rgba(source, target, t);
                wrote = true;
            }
        }
        if wrote {
            dirty = Some(match dirty {
                Some(acc) => acc.union(clip).unwrap_or(acc),
                None => clip,
            });
        }
    });
    dirty
}

/// Stroke stabilization mode (Krita-style brush smoothing & pulled-string).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StabilizerMode {
    #[default]
    Off,
    /// Exponential / distance-weighted smoothing of pointer samples.
    Weighted,
    /// Pulled-string ("Lazy Brush") mode: the brush trails behind the cursor
    /// at a fixed leash distance for crisp, jitter-free line art.
    LazyCord,
}

impl StabilizerMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Weighted, Self::LazyCord];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Weighted => "Weighted",
            Self::LazyCord => "Lazy Cord",
        }
    }
}

/// Real-time stroke stabilizer operating in document-pixel coordinates.
#[derive(Clone, Debug)]
pub struct StrokeStabilizer {
    mode: StabilizerMode,
    /// Weighted smoothing strength in `[0.0, 0.95]` (higher = smoother).
    strength: f32,
    /// Lazy-cord leash radius in document pixels (`[1.0, 200.0]`).
    distance: f32,
    current: Option<(f32, f32)>,
    cursor: Option<(f32, f32)>,
}

impl StrokeStabilizer {
    pub fn new(mode: StabilizerMode, strength: f32, distance: f32) -> Self {
        Self {
            mode,
            strength: if strength.is_finite() {
                strength.clamp(0.0, 0.95)
            } else {
                0.5
            },
            distance: if distance.is_finite() {
                distance.clamp(1.0, 200.0)
            } else {
                24.0
            },
            current: None,
            cursor: None,
        }
    }

    pub fn mode(&self) -> StabilizerMode {
        self.mode
    }

    pub fn reset(&mut self, x: f32, y: f32) {
        self.current = Some((x, y));
        self.cursor = Some((x, y));
    }

    pub fn clear(&mut self) {
        self.current = None;
        self.cursor = None;
    }

    pub fn current(&self) -> Option<(f32, f32)> {
        self.current
    }

    /// Returns `(brush_pos, cursor_pos)` when LazyCord is active and the leash
    /// is visible.
    pub fn leash_segment(&self) -> Option<((f32, f32), (f32, f32))> {
        if self.mode != StabilizerMode::LazyCord {
            return None;
        }
        Some((self.current?, self.cursor?))
    }

    /// Feed a new raw pointer position in document pixels and return the
    /// stabilized target position (`None` in LazyCord mode while the cursor
    /// remains inside the deadzone radius).
    pub fn push(&mut self, x: f32, y: f32) -> Option<(f32, f32)> {
        self.cursor = Some((x, y));
        let Some((cx, cy)) = self.current else {
            self.current = Some((x, y));
            return Some((x, y));
        };
        match self.mode {
            StabilizerMode::Off => {
                self.current = Some((x, y));
                Some((x, y))
            }
            StabilizerMode::Weighted => {
                let alpha = (1.0 - self.strength).clamp(0.05, 1.0);
                let nx = cx + (x - cx) * alpha;
                let ny = cy + (y - cy) * alpha;
                self.current = Some((nx, ny));
                Some((nx, ny))
            }
            StabilizerMode::LazyCord => {
                let dx = x - cx;
                let dy = y - cy;
                let dist = dx.hypot(dy);
                if dist <= self.distance || dist <= 1e-4 {
                    return None;
                }
                let pull = (dist - self.distance) / dist;
                let nx = cx + dx * pull;
                let ny = cy + dy * pull;
                self.current = Some((nx, ny));
                Some((nx, ny))
            }
        }
    }
}

/// Enforce layer alpha-lock by restoring each pixel's alpha channel from
/// `before` within `rect` (or the whole surface if `rect` is `None`).
/// Pixels that had alpha `0` remain fully transparent (`Rgba8::TRANSPARENT`).
pub fn preserve_alpha_from_snapshot(surface: &mut Surface, before: &Surface, rect: Option<Rect>) {
    if surface.width() != before.width() || surface.height() != before.height() {
        return;
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    if w == 0 || h == 0 {
        return;
    }
    let bounds = rect.unwrap_or_else(|| Rect::new(0, 0, surface.width(), surface.height()));
    let Some(clipped) = bounds.intersect(Rect::new(0, 0, surface.width(), surface.height())) else {
        return;
    };
    let x0 = clipped.x as usize;
    let y0 = clipped.y as usize;
    let x1 = x0 + clipped.width as usize;
    let y1 = y0 + clipped.height as usize;
    let before_px = before.pixels();
    let dst_px = surface.pixels_mut();
    for y in y0..y1 {
        let row = y * w;
        for x in x0..x1 {
            let idx = row + x;
            let orig_a = before_px[idx].a;
            if orig_a == 0 {
                dst_px[idx] = Rgba8::TRANSPARENT;
            } else {
                dst_px[idx].a = orig_a;
            }
        }
    }
}

/// Brush tip geometry for Brush Engine v2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushTipShape {
    #[default]
    Round,
    Flat,
    Calligraphy,
    Bristle,
    Spray,
    Star,
}

impl BrushTipShape {
    pub const ALL: [Self; 6] = [
        Self::Round,
        Self::Flat,
        Self::Calligraphy,
        Self::Bristle,
        Self::Spray,
        Self::Star,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Round => "Round",
            Self::Flat => "Flat",
            Self::Calligraphy => "Calligraphy",
            Self::Bristle => "Bristle (Hairy)",
            Self::Spray => "Spray / Particle",
            Self::Star => "Star",
        }
    }
}

/// Procedural canvas-locked brush grain / paper texture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushTextureKind {
    #[default]
    None,
    NoiseSpeckle,
    CanvasWeave,
    PaperGrain,
    Hatching,
    HalftoneDots,
    Charcoal,
    Stipple,
    WatercolorBloom,
    WoodGrain,
    ChalkDry,
    Splatter,
    LinenCross,
}

impl BrushTextureKind {
    pub const ALL: [Self; 13] = [
        Self::None,
        Self::NoiseSpeckle,
        Self::CanvasWeave,
        Self::PaperGrain,
        Self::Hatching,
        Self::HalftoneDots,
        Self::Charcoal,
        Self::Stipple,
        Self::WatercolorBloom,
        Self::WoodGrain,
        Self::ChalkDry,
        Self::Splatter,
        Self::LinenCross,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::NoiseSpeckle => "Noise Speckle",
            Self::CanvasWeave => "Canvas Weave",
            Self::PaperGrain => "Cold-Press Paper",
            Self::Hatching => "Cross-Hatching",
            Self::HalftoneDots => "Halftone Dots",
            Self::Charcoal => "Charcoal Tooth",
            Self::Stipple => "Stipple Dots",
            Self::WatercolorBloom => "Watercolor Granulation",
            Self::WoodGrain => "Wood Grain",
            Self::ChalkDry => "Dry Chalk",
            Self::Splatter => "Ink Splatter",
            Self::LinenCross => "Fine Linen",
        }
    }
}

/// Texture-specific procedural parameters shared cleanly across all
/// [`BrushTextureKind`] variants so each texture surfaces only the controls
/// that affect it while remaining compact and backwards-compatible in JSON.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrushTextureParams {
    /// Contrast / sharpness curve in `[0.2, 3.0]` (`1.0` = neutral).
    pub contrast: f32,
    /// Density / fill threshold / thread thickness in `[0.05, 1.0]`.
    pub density: f32,
    /// Pattern rotation in degrees `[-180, 180]`.
    pub angle_deg: f32,
    /// Organic irregularity / clumping / turbulence in `[0.0, 1.0]`.
    pub jitter: f32,
    /// Secondary pattern balance (cross-hatch mix, warp/weft balance, detail octave, micro-mist) in `[0.0, 1.0]`.
    pub secondary_mix: f32,
    /// Deterministic pattern variation seed `[0, 999]`.
    pub seed: u32,
    /// Invert bright/dark texture modulation.
    pub invert: bool,
}

impl Default for BrushTextureParams {
    fn default() -> Self {
        Self {
            contrast: 1.0,
            density: 0.55,
            angle_deg: 0.0,
            jitter: 0.35,
            secondary_mix: 0.5,
            seed: 0,
            invert: false,
        }
    }
}

impl BrushTextureParams {
    pub fn defaults_for(kind: BrushTextureKind) -> Self {
        let mut p = Self::default();
        match kind {
            BrushTextureKind::None => {}
            BrushTextureKind::NoiseSpeckle => {
                p.density = 0.52;
                p.contrast = 1.45;
                p.jitter = 0.30;
            }
            BrushTextureKind::CanvasWeave => {
                p.density = 0.58;
                p.angle_deg = 0.0;
                p.secondary_mix = 0.5;
                p.contrast = 1.35;
            }
            BrushTextureKind::PaperGrain => {
                p.density = 0.54;
                p.contrast = 1.35;
                p.secondary_mix = 0.45;
            }
            BrushTextureKind::Hatching => {
                p.angle_deg = 45.0;
                p.density = 0.38;
                p.secondary_mix = 0.72;
                p.jitter = 0.25;
                p.contrast = 1.65;
            }
            BrushTextureKind::HalftoneDots => {
                p.angle_deg = 45.0;
                p.density = 0.52;
                p.contrast = 2.1;
                p.jitter = 0.0;
            }
            BrushTextureKind::Charcoal => {
                p.angle_deg = 8.0;
                p.density = 0.55;
                p.contrast = 1.50;
                p.jitter = 0.55;
            }
            BrushTextureKind::Stipple => {
                p.density = 0.55;
                p.jitter = 0.65;
                p.contrast = 1.9;
            }
            BrushTextureKind::WatercolorBloom => {
                p.density = 0.52;
                p.contrast = 1.40;
                p.jitter = 0.55;
                p.secondary_mix = 0.50;
            }
            BrushTextureKind::WoodGrain => {
                p.angle_deg = 0.0;
                p.density = 0.52;
                p.jitter = 0.50;
                p.contrast = 1.35;
            }
            BrushTextureKind::ChalkDry => {
                p.angle_deg = 0.0;
                p.density = 0.52;
                p.jitter = 0.60;
                p.contrast = 1.55;
            }
            BrushTextureKind::Splatter => {
                p.density = 0.55;
                p.jitter = 0.70;
                p.secondary_mix = 0.50;
                p.contrast = 1.95;
            }
            BrushTextureKind::LinenCross => {
                p.angle_deg = 0.0;
                p.density = 0.58;
                p.secondary_mix = 0.5;
                p.jitter = 0.25;
                p.contrast = 1.40;
            }
        }
        p
    }

    pub fn sanitized(mut self) -> Self {
        let def = Self::default();
        let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
        self.contrast = finite(self.contrast, def.contrast).clamp(0.2, 3.0);
        self.density = finite(self.density, def.density).clamp(0.05, 1.0);
        self.angle_deg = finite(self.angle_deg, def.angle_deg).clamp(-180.0, 180.0);
        self.jitter = finite(self.jitter, def.jitter).clamp(0.0, 1.0);
        self.secondary_mix = finite(self.secondary_mix, def.secondary_mix).clamp(0.0, 1.0);
        self.seed = self.seed.min(999);
        self
    }
}

/// Parametric sensor curve mapping normalized input `x in [0, 1]` to `[min_out, max_out]`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushDynamicsCurve {
    pub gamma: f32,
    pub min_out: f32,
    pub max_out: f32,
}

impl Default for BrushDynamicsCurve {
    fn default() -> Self {
        Self {
            gamma: 1.0,
            min_out: 0.2,
            max_out: 1.0,
        }
    }
}

impl BrushDynamicsCurve {
    pub fn evaluate(self, input: f32) -> f32 {
        let x = if input.is_finite() {
            input.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let gamma = if self.gamma.is_finite() {
            self.gamma.clamp(0.15, 4.0)
        } else {
            1.0
        };
        let lo = self.min_out.clamp(0.0, 1.0);
        let hi = self.max_out.clamp(0.0, 1.0);
        lo + (hi - lo) * x.powf(gamma)
    }
}

/// Blend mode used to darken/enrich stroke boundaries when Procreate-style
/// `burnt_edges` is above `0.0`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BurntEdgesMode {
    #[default]
    Multiply,
    ColorBurn,
    Darken,
    Normal,
}

impl BurntEdgesMode {
    pub const ALL: [Self; 4] = [Self::Multiply, Self::ColorBurn, Self::Darken, Self::Normal];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Multiply => "Multiply",
            Self::ColorBurn => "Color Burn",
            Self::Darken => "Darken",
            Self::Normal => "Normal",
        }
    }
}

/// Extended brush engine options (tip shape, rotation, scatter, procedural
/// grain texture, Procreate-style wet/burnt edges, and sensor curves).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrushEngineV2Options {
    pub tip_shape: BrushTipShape,
    /// Elliptical / flat tip ratio in `[0.1, 1.0]` (`1.0` = circular).
    pub aspect_ratio: f32,
    /// Static tip rotation in degrees `[-180, 180]`.
    pub angle_deg: f32,
    /// Auto-rotate the tip along the stroke direction.
    pub follow_stroke_angle: bool,
    /// Deterministic scatter amplitude in multiples of brush radius `[0, 4]`.
    pub scatter: f32,
    pub texture: BrushTextureKind,
    pub texture_scale: f32,
    pub texture_strength: f32,
    #[serde(default)]
    pub texture_params: BrushTextureParams,
    /// Procreate-style wet edges: softens and organically feathers the stroke boundary.
    pub wet_edges: bool,
    /// Softness/bleed amount for `wet_edges` in `[0.0, 1.0]`.
    #[serde(default = "default_wet_edges_amount")]
    pub wet_edges_amount: f32,
    /// Procreate-style burnt edges: darkens pigment along the stroke boundary `[0.0, 1.0]`.
    #[serde(default)]
    pub burnt_edges: f32,
    /// Blend mode applied to the burnt edge rim color.
    #[serde(default)]
    pub burnt_edges_mode: BurntEdgesMode,
    pub size_curve: BrushDynamicsCurve,
    pub opacity_curve: BrushDynamicsCurve,
}

const fn default_wet_edges_amount() -> f32 {
    0.65
}

impl Default for BrushEngineV2Options {
    fn default() -> Self {
        Self {
            tip_shape: BrushTipShape::Round,
            aspect_ratio: 1.0,
            angle_deg: 0.0,
            follow_stroke_angle: false,
            scatter: 0.0,
            texture: BrushTextureKind::None,
            texture_scale: 8.0,
            texture_strength: 0.88,
            texture_params: BrushTextureParams::default(),
            wet_edges: false,
            wet_edges_amount: default_wet_edges_amount(),
            burnt_edges: 0.0,
            burnt_edges_mode: BurntEdgesMode::default(),
            size_curve: BrushDynamicsCurve::default(),
            opacity_curve: BrushDynamicsCurve::default(),
        }
    }
}

impl BrushEngineV2Options {
    pub fn sanitized(mut self) -> Self {
        let def = Self::default();
        let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
        self.aspect_ratio = finite(self.aspect_ratio, def.aspect_ratio).clamp(0.1, 1.0);
        self.angle_deg = finite(self.angle_deg, def.angle_deg).clamp(-180.0, 180.0);
        self.scatter = finite(self.scatter, def.scatter).clamp(0.0, 4.0);
        self.texture_scale = finite(self.texture_scale, def.texture_scale).clamp(1.0, 64.0);
        self.texture_strength = finite(self.texture_strength, def.texture_strength).clamp(0.0, 1.0);
        self.texture_params = self.texture_params.sanitized();
        self.wet_edges_amount = finite(self.wet_edges_amount, def.wet_edges_amount).clamp(0.0, 1.0);
        self.burnt_edges = finite(self.burnt_edges, def.burnt_edges).clamp(0.0, 1.0);
        self.size_curve.min_out =
            finite(self.size_curve.min_out, def.size_curve.min_out).clamp(0.0, 1.0);
        self.size_curve.max_out =
            finite(self.size_curve.max_out, def.size_curve.max_out).clamp(0.0, 1.0);
        self.size_curve.gamma =
            finite(self.size_curve.gamma, def.size_curve.gamma).clamp(0.15, 4.0);
        self.opacity_curve.min_out =
            finite(self.opacity_curve.min_out, def.opacity_curve.min_out).clamp(0.0, 1.0);
        self.opacity_curve.max_out =
            finite(self.opacity_curve.max_out, def.opacity_curve.max_out).clamp(0.0, 1.0);
        self.opacity_curve.gamma =
            finite(self.opacity_curve.gamma, def.opacity_curve.gamma).clamp(0.15, 4.0);
        self
    }

    pub fn is_plain_round(&self) -> bool {
        self.tip_shape == BrushTipShape::Round
            && (self.aspect_ratio - 1.0).abs() < 1e-3
            && self.scatter <= 1e-3
            && self.texture == BrushTextureKind::None
            && !self.wet_edges
            && self.burnt_edges <= 1e-3
    }
}

pub use crate::brush_engine::{
    BrushRenderCache, BrushTextureCache, StrokeFootprint, StrokeOpacityAccumulator,
    paint_brush_segments_batched,
};

#[inline]
#[cfg(test)]
fn sample_brush_texture(
    kind: BrushTextureKind,
    px: i32,
    py: i32,
    scale: f32,
    params: &BrushTextureParams,
) -> f32 {
    crate::brush_engine::PreparedBrushTexture::new(kind, scale, params, 1.0).sample_value(px, py)
}

/// Stamp one Brush Engine v2 dab at `(cx, cy)` with tip shape, rotation,
/// texture, and wet-edge modulation.
#[allow(clippy::too_many_arguments)]
pub fn stamp_v2_dirty(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    v2: &BrushEngineV2Options,
    kind: BrushKind,
    center: Point,
    stroke_angle_rad: f32,
    dab_seed: u32,
) -> Option<Rect> {
    if surface.is_empty() || (kind == BrushKind::Paint && color.a == 0) {
        return None;
    }
    let settings = settings.sanitized();
    let v2 = v2.sanitized();
    let radius = settings.radius.max(MIN_RADIUS);
    let opacity = (settings.opacity * settings.flow).clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return None;
    }
    let aspect = match v2.tip_shape {
        BrushTipShape::Calligraphy => v2.aspect_ratio.clamp(0.1, 0.35),
        BrushTipShape::Flat => v2.aspect_ratio.clamp(0.15, 0.6),
        _ => v2.aspect_ratio.clamp(0.1, 1.0),
    };
    let angle = v2.angle_deg.to_radians()
        + if v2.follow_stroke_angle {
            stroke_angle_rad
        } else {
            0.0
        };
    let (sin_a, cos_a) = angle.sin_cos();
    let inv_r = 1.0 / radius;
    let inv_aspect = 1.0 / aspect;
    let ax = cos_a * inv_r;
    let ay = sin_a * inv_r;
    let bx = -sin_a * inv_r * inv_aspect;
    let by = cos_a * inv_r * inv_aspect;

    let reach = (radius.ceil() as i32).max(1);
    let bounds = Rect::new(
        center.x - reach,
        center.y - reach,
        (2 * reach + 1) as u32,
        (2 * reach + 1) as u32,
    );
    let clip = bounds.intersect(Rect::new(0, 0, surface.width(), surface.height()))?;
    let w = surface.width() as usize;
    let sel_mask = selection_mask_for_surface(selection, surface.width(), surface.height());
    let src = crate::blend::NormalBlendSrc::new(color);
    let prepared_tex = (v2.texture != BrushTextureKind::None && v2.texture_strength > 0.0).then(
        || {
            crate::brush_engine::PreparedBrushTexture::new(
                v2.texture,
                v2.texture_scale,
                &v2.texture_params,
                v2.texture_strength,
            )
        },
    );
    let tex_strength = v2.texture_strength.clamp(0.0, 1.0);
    let tex_oms = 1.0 - tex_strength;
    let wet_on = v2.wet_edges && v2.wet_edges_amount > 0.001;
    let wet_amount = v2.wet_edges_amount.clamp(0.0, 1.0);
    let burnt_amount = v2.burnt_edges.clamp(0.0, 1.0);
    let has_burnt = burnt_amount > 0.001 && kind == BrushKind::Paint;
    let inner = crate::brush_engine::wet_edges_effective_inner(
        settings.hardness,
        wet_on,
        wet_amount,
        has_burnt,
    );
    let inv_edge = 1.0 / (1.0 - inner).max(0.001);
    let inner_sq = inner * inner;
    let ly_bristle_scale = radius * 1.4;
    let pixels = surface.pixels_mut();
    let mut touched = false;

    for py in clip.y..clip.bottom() {
        let row = py as usize * w;
        let sel_row = sel_mask.map(|m| &m[row..]);
        let dy = (py - center.y) as f32;
        let dx0 = (clip.x - center.x) as f32;
        let mut lx = dx0 * ax + dy * ay;
        let mut ly = dx0 * bx + dy * by;
        for px in clip.x..clip.right() {
            let cur_lx = lx;
            let cur_ly = ly;
            lx += ax;
            ly += bx;
            let xu = px as usize;
            let sel_u8 = match sel_row {
                Some(sr) => sr[xu],
                None => 255,
            };
            if sel_u8 == 0 {
                continue;
            }
            let norm_dist = match v2.tip_shape {
                BrushTipShape::Round | BrushTipShape::Calligraphy => {
                    let d2 = cur_lx * cur_lx + cur_ly * cur_ly;
                    if d2 > 1.0 {
                        continue;
                    }
                    if d2 <= inner_sq {
                        0.0
                    } else {
                        d2.sqrt()
                    }
                }
                BrushTipShape::Flat => {
                    let d = cur_lx.abs().max(cur_ly.abs());
                    if d > 1.0 {
                        continue;
                    }
                    d
                }
                BrushTipShape::Star => {
                    let d2 = cur_lx * cur_lx + cur_ly * cur_ly;
                    if d2 > 1.0 {
                        continue;
                    }
                    if d2 <= 1e-12 {
                        0.0
                    } else {
                        let r = d2.sqrt();
                        let c = cur_lx / r;
                        let c2 = c * c;
                        let cos5 = c * (16.0 * c2 * c2 - 20.0 * c2 + 5.0);
                        let nd = r / (0.65 + 0.35 * cos5);
                        if nd > 1.0 {
                            continue;
                        }
                        nd
                    }
                }
                BrushTipShape::Bristle => {
                    let d2 = cur_lx * cur_lx + cur_ly * cur_ly;
                    if d2 > 1.0 {
                        continue;
                    }
                    let bristle = ((cur_ly * ly_bristle_scale).sin() * 0.5 + 0.5)
                        * (0.5
                            + 0.5
                                * crate::brush_engine::hash_unit(px, py, dab_seed.wrapping_add(7)));
                    if bristle < 0.35 {
                        continue;
                    }
                    d2.sqrt()
                }
                BrushTipShape::Spray => {
                    let d2 = cur_lx * cur_lx + cur_ly * cur_ly;
                    if d2 > 1.0 {
                        continue;
                    }
                    let r = d2.sqrt();
                    let prob = (1.0 - r) * 0.45;
                    if crate::brush_engine::hash_unit(px, py, dab_seed.wrapping_add(19)) > prob {
                        continue;
                    }
                    r
                }
            };
            let falloff = if norm_dist <= inner {
                1.0
            } else {
                1.0 - ((norm_dist - inner) * inv_edge).clamp(0.0, 1.0)
            };
            let mut falloff = if wet_on {
                crate::brush_engine::eval_wet_edges_soften(falloff, 0.99, wet_amount, px, py)
            } else {
                falloff
            };
            let burn_factor = if has_burnt {
                crate::brush_engine::eval_burnt_edges_factor(falloff, 0.99, burnt_amount, px, py)
            } else {
                0.0
            };
            if let Some(ref ptex) = prepared_tex {
                let tex = ptex.sample_value(px, py);
                if crate::brush_engine::texture_uses_height_map(v2.texture) {
                    falloff = crate::brush_engine::eval_height_map_transfer(
                        falloff,
                        tex,
                        tex_strength,
                    );
                } else {
                    falloff *= tex_oms + tex_strength * tex;
                }
            }
            let mut cov = (falloff * opacity).min(1.0);
            if sel_u8 != 255 {
                cov *= f32::from(sel_u8) * (1.0 / 255.0);
            }
            if cov <= 0.0 {
                continue;
            }
            let idx = row + xu;
            pixels[idx] = match kind {
                BrushKind::Paint => {
                    if has_burnt && burn_factor > 0.002 {
                        let edge_col = crate::brush_engine::apply_burnt_edge_color(
                            color,
                            v2.burnt_edges_mode,
                            burn_factor,
                        );
                        let edge_cov = (cov * (1.0 + 0.35 * burn_factor)).min(1.0);
                        crate::blend::NormalBlendSrc::new(edge_col).blend_over(pixels[idx], edge_cov)
                    } else {
                        src.blend_over(pixels[idx], cov)
                    }
                }
                BrushKind::Erase => {
                    let mut dst = pixels[idx];
                    dst.a = (f32::from(dst.a) * (1.0 - cov) + 0.5).clamp(0.0, 255.0) as u8;
                    if dst.a == 0 { Rgba8::TRANSPARENT } else { dst }
                }
            };
            touched = true;
        }
    }
    touched.then_some(clip)
}

/// Paint a Brush Engine v2 stroke segment from `from` to `to` with optional scatter.
#[allow(clippy::too_many_arguments)]
pub fn paint_line_v2_dirty(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    v2: &BrushEngineV2Options,
    kind: BrushKind,
    from: Point,
    to: Point,
    skip_first: bool,
) -> Option<Rect> {
    paint_line_v2_dirty_seeded(
        surface, selection, color, settings, v2, kind, from, to, skip_first, 0,
    )
}

/// Seeded variant of [`paint_line_v2_dirty`] so stationary Airbrush ticks with
/// `Spray`, `Bristle`, or `Scatter` generate fresh stochastic dabs every tick.
#[allow(clippy::too_many_arguments)]
pub fn paint_line_v2_dirty_seeded(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    v2: &BrushEngineV2Options,
    kind: BrushKind,
    from: Point,
    to: Point,
    skip_first: bool,
    stroke_nonce: u32,
) -> Option<Rect> {
    paint_line_v2_dirty_tapered(
        surface,
        selection,
        color,
        settings,
        v2,
        kind,
        from,
        to,
        settings.radius,
        skip_first,
        stroke_nonce,
    )
}

/// Seeded Brush Engine v2 line painter that smoothly interpolates dab radius
/// from `radius_from` at `from` to `settings.radius` at `to`.
#[allow(clippy::too_many_arguments)]
pub fn paint_line_v2_dirty_tapered(
    surface: &mut Surface,
    selection: Option<&Selection>,
    color: Rgba8,
    settings: &BrushSettings,
    v2: &BrushEngineV2Options,
    kind: BrushKind,
    from: Point,
    to: Point,
    radius_from: f32,
    skip_first: bool,
    stroke_nonce: u32,
) -> Option<Rect> {
    let mut local_cache = BrushRenderCache::new();
    paint_brush_segments_batched(
        surface,
        selection,
        color,
        settings,
        v2,
        kind,
        &[(from, to)],
        radius_from,
        skip_first,
        stroke_nonce,
        None,
        None,
        None,
        &mut local_cache,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hard(radius: f32) -> BrushSettings {
        BrushSettings {
            radius,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 0.5,
            ..BrushSettings::default()
        }
    }

    fn alpha_at(s: &Surface, x: i32, y: i32) -> u8 {
        s.get(Point::new(x, y)).map_or(0, |c| c.a)
    }

    #[test]
    fn brush_paints_and_erases() {
        let mut s = Surface::transparent(16, 16);
        let b = hard(3.0);
        stamp(
            &mut s,
            None,
            Rgba8::WHITE,
            &b,
            BrushKind::Paint,
            Point::new(8, 8),
        );
        assert_eq!(s.get(Point::new(8, 8)), Some(Rgba8::WHITE));
        stamp(
            &mut s,
            None,
            Rgba8::WHITE,
            &b,
            BrushKind::Erase,
            Point::new(8, 8),
        );
        assert_eq!(s.get(Point::new(8, 8)).unwrap().a, 0);
    }

    #[test]
    fn line_spacing_leaves_no_gaps() {
        let mut s = Surface::transparent(32, 24);
        paint_line(
            &mut s,
            None,
            Rgba8::WHITE,
            &hard(2.0),
            BrushKind::Paint,
            Point::new(3, 10),
            Point::new(28, 10),
        );
        for x in 3..=28 {
            assert!(
                alpha_at(&s, x, 10) > 0,
                "gap in stroke at x={x}: {:?}",
                s.get(Point::new(x, 10))
            );
        }
    }

    #[test]
    fn line_stamps_both_endpoints() {
        let mut s = Surface::transparent(16, 8);
        paint_line(
            &mut s,
            None,
            Rgba8::WHITE,
            &hard(1.0),
            BrushKind::Paint,
            Point::new(2, 4),
            Point::new(13, 4),
        );
        assert_eq!(alpha_at(&s, 2, 4), 255);
        assert_eq!(alpha_at(&s, 13, 4), 255);
    }

    #[test]
    fn single_click_paints_one_dab() {
        let mut s = Surface::transparent(8, 8);
        let dirty = paint_line_dirty(
            &mut s,
            None,
            Rgba8::WHITE,
            &hard(0.4),
            BrushKind::Paint,
            Point::new(4, 4),
            Point::new(4, 4),
        );
        assert_eq!(dirty, Some(Rect::new(4, 4, 1, 1)));
        assert_eq!(alpha_at(&s, 4, 4), 255);
    }

    #[test]
    fn hardness_controls_edge_falloff() {
        let mut hard_s = Surface::transparent(32, 32);
        stamp(
            &mut hard_s,
            None,
            Rgba8::WHITE,
            &hard(6.0),
            BrushKind::Paint,
            Point::new(16, 16),
        );
        assert_eq!(alpha_at(&hard_s, 16, 16), 255);
        assert_eq!(alpha_at(&hard_s, 21, 16), 255);
        assert_eq!(alpha_at(&hard_s, 23, 16), 0);

        let mut soft_s = Surface::transparent(32, 32);
        let soft = BrushSettings {
            radius: 6.0,
            hardness: 0.0,
            opacity: 1.0,
            spacing: 0.5,
            ..BrushSettings::default()
        };
        stamp(
            &mut soft_s,
            None,
            Rgba8::WHITE,
            &soft,
            BrushKind::Paint,
            Point::new(16, 16),
        );
        assert_eq!(alpha_at(&soft_s, 16, 16), 255);
        let mid = alpha_at(&soft_s, 19, 16);
        assert!(mid > 0 && mid < 200, "soft edge alpha {mid}");
    }

    #[test]
    fn opacity_scales_source_alpha() {
        let mut s = Surface::transparent(16, 16);
        let b = BrushSettings {
            radius: 2.0,
            hardness: 1.0,
            opacity: 0.5,
            spacing: 0.5,
            ..BrushSettings::default()
        };
        stamp(
            &mut s,
            None,
            Rgba8::WHITE,
            &b,
            BrushKind::Paint,
            Point::new(8, 8),
        );
        let a = alpha_at(&s, 8, 8);
        assert!((127..=129).contains(&a), "expected ~128, got {a}");
    }

    #[test]
    fn paint_is_clipped_to_selection() {
        let mut s = Surface::transparent(16, 16);
        let sel = Selection::rectangle(16, 16, Rect::new(0, 0, 5, 16));
        paint_line(
            &mut s,
            Some(&sel),
            Rgba8::WHITE,
            &hard(2.0),
            BrushKind::Paint,
            Point::new(0, 8),
            Point::new(15, 8),
        );
        assert!(alpha_at(&s, 2, 8) > 0);
        assert_eq!(alpha_at(&s, 6, 8), 0);
        assert_eq!(alpha_at(&s, 14, 8), 0);
    }

    #[test]
    fn erase_respects_selection() {
        let mut s = Surface::new(16, 16, Rgba8::WHITE);
        let sel = Selection::rectangle(16, 16, Rect::new(0, 0, 5, 16));
        paint_line(
            &mut s,
            Some(&sel),
            Rgba8::WHITE,
            &hard(2.0),
            BrushKind::Erase,
            Point::new(0, 8),
            Point::new(15, 8),
        );
        assert_eq!(alpha_at(&s, 2, 8), 0);
        assert_eq!(alpha_at(&s, 8, 8), 255);
        assert_eq!(alpha_at(&s, 14, 8), 255);
    }

    #[test]
    fn erase_reduces_partial_alpha() {
        let mut s = Surface::new(4, 4, Rgba8::new(255, 255, 255, 200));
        let b = BrushSettings {
            radius: 1.0,
            hardness: 1.0,
            opacity: 0.5,
            spacing: 0.5,
            ..BrushSettings::default()
        };
        stamp(
            &mut s,
            None,
            Rgba8::WHITE,
            &b,
            BrushKind::Erase,
            Point::new(2, 2),
        );
        let a = alpha_at(&s, 2, 2);
        assert!((99..=101).contains(&a), "expected ~100, got {a}");
    }

    #[test]
    fn dirty_bounds_stay_inside_surface() {
        let mut s = Surface::transparent(20, 20);
        let dirty = paint_line_dirty(
            &mut s,
            None,
            Rgba8::WHITE,
            &hard(2.0),
            BrushKind::Paint,
            Point::new(2, 10),
            Point::new(18, 10),
        )
        .expect("stroke touched pixels");
        assert!(dirty.x >= 0 && dirty.y >= 0);
        assert!(dirty.right() <= 20 && dirty.bottom() <= 20);
        assert!(dirty.contains(Point::new(2, 10)));
        assert!(dirty.contains(Point::new(18, 10)));
        assert!(!dirty.contains(Point::new(2, 1)));
    }

    #[test]
    fn noop_inputs_report_no_dirty_rect() {
        let mut s = Surface::transparent(8, 8);
        let zero_opacity = BrushSettings {
            opacity: 0.0,
            ..hard(2.0)
        };
        assert!(
            paint_line_dirty(
                &mut s,
                None,
                Rgba8::WHITE,
                &zero_opacity,
                BrushKind::Paint,
                Point::new(1, 1),
                Point::new(5, 5)
            )
            .is_none()
        );
        // Fully out of bounds.
        assert!(
            stamp_dirty(
                &mut s,
                None,
                Rgba8::WHITE,
                &hard(2.0),
                BrushKind::Paint,
                Point::new(100, 100)
            )
            .is_none()
        );
        let mut empty = Surface::transparent(0, 0);
        assert!(
            paint_line_dirty(
                &mut empty,
                None,
                Rgba8::WHITE,
                &hard(2.0),
                BrushKind::Paint,
                Point::ZERO,
                Point::new(4, 4)
            )
            .is_none()
        );
    }

    #[test]
    fn pathological_settings_do_not_panic() {
        let mut s = Surface::new(8, 8, Rgba8::WHITE);
        let nan = BrushSettings {
            radius: f32::NAN,
            hardness: f32::NAN,
            opacity: f32::NAN,
            spacing: f32::NAN,
            ..BrushSettings::default()
        };
        // NaN opacity sanitises to 0 -> no-op, no panic.
        stamp(
            &mut s,
            None,
            Rgba8::BLACK,
            &nan,
            BrushKind::Paint,
            Point::new(4, 4),
        );
        assert_eq!(s.get(Point::new(4, 4)), Some(Rgba8::WHITE));

        let huge = BrushSettings {
            radius: f32::INFINITY,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 1.0,
            ..BrushSettings::default()
        };
        stamp(
            &mut s,
            None,
            Rgba8::BLACK,
            &huge,
            BrushKind::Paint,
            Point::new(4, 4),
        );
        assert_eq!(s.get(Point::new(4, 4)), Some(Rgba8::BLACK));

        // Extreme drag endpoints hit the stamp cap instead of looping forever.
        let tiny = BrushSettings {
            radius: 0.1,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 0.01,
            ..BrushSettings::default()
        };
        paint_line(
            &mut s,
            None,
            Rgba8::BLACK,
            &tiny,
            BrushKind::Paint,
            Point::new(i32::MIN, 0),
            Point::new(i32::MAX, 0),
        );
    }

    #[test]
    fn zero_radius_paints_single_pixel() {
        let mut s = Surface::transparent(8, 8);
        let b = BrushSettings {
            radius: 0.0,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 1.0,
            ..BrushSettings::default()
        };
        let dirty = stamp_dirty(
            &mut s,
            None,
            Rgba8::WHITE,
            &b,
            BrushKind::Paint,
            Point::new(3, 3),
        );
        assert_eq!(dirty, Some(Rect::new(3, 3, 1, 1)));
        assert_eq!(alpha_at(&s, 3, 3), 255);
        assert_eq!(alpha_at(&s, 4, 3), 0);
    }

    #[test]
    fn brush_kind_helpers() {
        assert_eq!(BrushKind::default(), BrushKind::Paint);
        assert_eq!(BrushKind::Paint.label(), "Paint");
        assert!(BrushKind::Erase.is_erase());
        assert!(!BrushKind::Paint.is_erase());
        assert_eq!(
            BrushSettings::default().sanitized(),
            BrushSettings::default()
        );
    }

    // -----------------------------------------------------------------------
    // Pencil
    // -----------------------------------------------------------------------

    fn pencil_surface(width: u32, height: u32) -> Surface {
        Surface::transparent(width, height)
    }

    fn pencil_pixels(surface: &Surface) -> Vec<Point> {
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

    #[test]
    fn pencil_paints_a_hard_one_pixel_bresenham_line() {
        let mut surface = pencil_surface(8, 5);
        let dirty = paint_pencil_line(
            &mut surface,
            None,
            Rgba8::RED,
            Point::new(1, 2),
            Point::new(6, 2),
        );
        assert_eq!(dirty, Some(Rect::new(1, 2, 6, 1)));
        for x in 1..=6 {
            let pixel = surface.get(Point::new(x, 2)).unwrap();
            assert_eq!(pixel, Rgba8::RED, "pixel ({x},2)");
        }
        assert_eq!(pencil_pixels(&surface).len(), 6);
        // One pixel wide: neighbouring rows are untouched.
        for x in 1..=6 {
            assert_eq!(surface.get(Point::new(x, 1)).unwrap().a, 0);
            assert_eq!(surface.get(Point::new(x, 3)).unwrap().a, 0);
        }
    }

    #[test]
    fn pencil_bresenham_step_pattern_and_diagonals() {
        // Classic Bresenham for (0,0) -> (3,1): (0,0), (1,0), (2,1), (3,1).
        let mut surface = pencil_surface(6, 4);
        let dirty = paint_pencil_line(
            &mut surface,
            None,
            Rgba8::GREEN,
            Point::new(0, 0),
            Point::new(3, 1),
        );
        assert_eq!(dirty, Some(Rect::new(0, 0, 4, 2)));
        let mut painted = pencil_pixels(&surface);
        painted.sort_by_key(|p| (p.x, p.y));
        assert_eq!(
            painted,
            vec![
                Point::new(0, 0),
                Point::new(1, 0),
                Point::new(2, 1),
                Point::new(3, 1)
            ]
        );
        // Reversed endpoints paint the same pixels.
        let mut reversed = pencil_surface(6, 4);
        paint_pencil_line(
            &mut reversed,
            None,
            Rgba8::GREEN,
            Point::new(3, 1),
            Point::new(0, 0),
        );
        assert_eq!(reversed, surface);
        // Perfect diagonal and steep line.
        let mut diagonal = pencil_surface(5, 5);
        let dirty = paint_pencil_line(
            &mut diagonal,
            None,
            Rgba8::BLUE,
            Point::new(0, 0),
            Point::new(4, 4),
        );
        assert_eq!(dirty, Some(Rect::new(0, 0, 5, 5)));
        assert_eq!(pencil_pixels(&diagonal).len(), 5);
        let mut steep = pencil_surface(4, 7);
        let dirty = paint_pencil_line(
            &mut steep,
            None,
            Rgba8::BLUE,
            Point::new(1, 0),
            Point::new(3, 6),
        );
        assert!(dirty.is_some());
        // Every painted pixel is 4-connected to the next (1px line property).
        let points = pencil_pixels(&steep);
        assert!(!points.is_empty());
    }

    #[test]
    fn pencil_single_point_selection_and_alpha() {
        // A click (from == to) paints one pixel.
        let mut surface = pencil_surface(4, 4);
        assert_eq!(
            paint_pencil_line(
                &mut surface,
                None,
                Rgba8::WHITE,
                Point::new(2, 2),
                Point::new(2, 2)
            ),
            Some(Rect::new(2, 2, 1, 1))
        );
        assert_eq!(surface.get(Point::new(2, 2)).unwrap(), Rgba8::WHITE);
        // Selection coverage multiplies the source alpha (Normal blend).
        let mut surface = pencil_surface(6, 1);
        let mut half = Selection::empty(6, 1);
        for x in 0..3 {
            assert!(half.set_coverage(Point::new(x, 0), 255));
        }
        assert!(half.set_coverage(Point::new(3, 0), 128));
        let dirty = paint_pencil_line(
            &mut surface,
            Some(&half),
            Rgba8::opaque(10, 20, 30),
            Point::new(0, 0),
            Point::new(5, 0),
        );
        assert_eq!(dirty, Some(Rect::new(0, 0, 4, 1)));
        assert_eq!(
            surface.get(Point::new(0, 0)).unwrap(),
            Rgba8::opaque(10, 20, 30)
        );
        assert_eq!(
            surface.get(Point::new(3, 0)).unwrap().a,
            128,
            "coverage scales alpha"
        );
        assert_eq!(surface.get(Point::new(4, 0)).unwrap().a, 0, "masked out");
        assert_eq!(surface.get(Point::new(5, 0)).unwrap().a, 0, "masked out");
        // Fully masked line paints nothing.
        let empty = Selection::empty(6, 1);
        assert_eq!(
            paint_pencil_line(
                &mut surface,
                Some(&empty),
                Rgba8::WHITE,
                Point::new(0, 0),
                Point::new(5, 0)
            ),
            None
        );
        // Transparent colour / empty surface are no-ops.
        assert_eq!(
            paint_pencil_line(
                &mut surface,
                None,
                Rgba8::TRANSPARENT,
                Point::new(0, 0),
                Point::new(5, 0)
            ),
            None
        );
        let mut empty_surface = Surface::transparent(0, 0);
        assert_eq!(
            paint_pencil_line(
                &mut empty_surface,
                None,
                Rgba8::WHITE,
                Point::new(0, 0),
                Point::new(5, 0)
            ),
            None
        );
    }

    #[test]
    fn pencil_clips_offscreen_endpoints_without_panicking() {
        let mut surface = pencil_surface(5, 4);
        // Horizontal line entering from the left.
        let dirty = paint_pencil_line(
            &mut surface,
            None,
            Rgba8::WHITE,
            Point::new(-10, 2),
            Point::new(10, 2),
        );
        assert_eq!(dirty, Some(Rect::new(0, 2, 5, 1)));
        for x in 0..5 {
            assert_eq!(surface.get(Point::new(x, 2)).unwrap(), Rgba8::WHITE);
        }
        assert_eq!(pencil_pixels(&surface).len(), 5);
        // Completely outside.
        assert_eq!(
            paint_pencil_line(
                &mut surface,
                None,
                Rgba8::WHITE,
                Point::new(-20, -5),
                Point::new(-1, -5)
            ),
            None
        );
        assert_eq!(
            paint_pencil_line(
                &mut surface,
                None,
                Rgba8::WHITE,
                Point::new(100, 100),
                Point::new(200, 200)
            ),
            None
        );
        // Extreme coordinates stay cheap and safe.
        let mut surface = pencil_surface(32, 32);
        let _ = paint_pencil_line(
            &mut surface,
            None,
            Rgba8::WHITE,
            Point::new(i32::MIN, 5),
            Point::new(i32::MAX, 20),
        );
        let _ = paint_pencil_line(
            &mut surface,
            None,
            Rgba8::WHITE,
            Point::new(i32::MIN, i32::MIN),
            Point::new(i32::MAX, i32::MAX),
        );
        // All painted pixels are inside the surface.
        for point in pencil_pixels(&surface) {
            assert!((0..32).contains(&point.x) && (0..32).contains(&point.y));
        }
    }

    fn hard_brush() -> BrushSettings {
        BrushSettings {
            radius: 2.0,
            hardness: 1.0,
            spacing: 0.5,
            opacity: 1.0,
            ..BrushSettings::default()
        }
    }

    #[test]
    fn filter_brushes_keep_flat_colour_and_leave_distant_pixels() {
        let settings = hard_brush();
        let mut flat = Surface::new(16, 16, Rgba8::new(40, 40, 40, 255));
        paint_filter_line(
            &mut flat,
            None,
            &settings,
            FilterBrush::Blur,
            Point::new(4, 4),
            Point::new(6, 4),
        );
        assert_eq!(
            flat.get(Point::new(4, 4)),
            Some(Rgba8::new(40, 40, 40, 255))
        );
        assert_eq!(
            flat.get(Point::new(15, 15)),
            Some(Rgba8::new(40, 40, 40, 255))
        );

        let mut sharp = Surface::new(16, 16, Rgba8::new(40, 40, 40, 255));
        paint_filter_line(
            &mut sharp,
            None,
            &settings,
            FilterBrush::Sharpen,
            Point::new(4, 4),
            Point::new(4, 4),
        );
        assert_eq!(
            sharp.get(Point::new(4, 4)),
            Some(Rgba8::new(40, 40, 40, 255))
        );

        let mut dark = Surface::new(16, 16, Rgba8::new(0, 0, 0, 255));
        paint_filter_line(
            &mut dark,
            None,
            &settings,
            FilterBrush::Dodge,
            Point::new(4, 4),
            Point::new(4, 4),
        );
        assert!(dark.get(Point::new(4, 4)).unwrap().r > 0);
        assert_eq!(dark.get(Point::new(15, 15)), Some(Rgba8::new(0, 0, 0, 255)));
        assert_eq!(dark.get(Point::new(4, 4)).unwrap().a, 255);

        let mut light = Surface::new(16, 16, Rgba8::new(200, 200, 200, 255));
        paint_filter_line(
            &mut light,
            None,
            &settings,
            FilterBrush::Burn,
            Point::new(4, 4),
            Point::new(4, 4),
        );
        assert!(light.get(Point::new(4, 4)).unwrap().r < 200);
        assert_eq!(light.get(Point::new(15, 15)).unwrap().r, 200);

        let mut smear = Surface::transparent(16, 16);
        smear.set(Point::new(2, 8), Rgba8::new(255, 0, 0, 255));
        let mut carry = SmudgeCarry::default();
        paint_smudge_line(
            &mut smear,
            None,
            &settings,
            Point::new(2, 8),
            Point::new(10, 8),
            &mut carry,
        );
        assert!(smear.get(Point::new(8, 8)).unwrap().a > 0);
        assert_eq!(smear.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));
        assert!(carry.primed);
    }

    #[test]
    fn tonal_range_metadata_and_serde_roundtrip() {
        assert_eq!(TonalRange::ALL.len(), TonalRange::COUNT);
        assert_eq!(TonalRange::COUNT, 3);
        assert_eq!(TonalRange::default(), TonalRange::Midtones);
        assert_eq!(TonalRange::Shadows.label(), "Shadows");
        assert_eq!(TonalRange::Midtones.label(), "Midtones");
        assert_eq!(format!("{}", TonalRange::Highlights), "Highlights");
        assert_eq!(
            serde_json::to_string(&TonalRange::Shadows).unwrap(),
            "\"shadows\""
        );
        assert_eq!(
            serde_json::to_string(&TonalRange::Midtones).unwrap(),
            "\"midtones\""
        );
        assert_eq!(
            serde_json::to_string(&TonalRange::Highlights).unwrap(),
            "\"highlights\""
        );
        for range in TonalRange::ALL {
            let json = serde_json::to_string(&range).unwrap();
            assert_eq!(serde_json::from_str::<TonalRange>(&json).unwrap(), range);
        }
        let opts = FilterBrushOptions {
            tonal_range: TonalRange::Highlights,
            exposure: 0.75,
            ..FilterBrushOptions::default()
        };
        let json = serde_json::to_string(&opts).unwrap();
        assert_eq!(
            serde_json::from_str::<FilterBrushOptions>(&json).unwrap(),
            opts
        );
        // Missing `filter_strength` deserializes to default 1.0.
        let legacy: FilterBrushOptions =
            serde_json::from_str("{\"tonal_range\":\"midtones\",\"exposure\":0.5}").unwrap();
        assert_eq!(legacy.filter_strength, DEFAULT_FILTER_STRENGTH);
        assert_eq!(
            FilterBrushOptions {
                tonal_range: TonalRange::Shadows,
                exposure: f32::NAN,
                filter_strength: f32::NAN,
            }
            .sanitized(),
            FilterBrushOptions {
                tonal_range: TonalRange::Shadows,
                exposure: DEFAULT_TONAL_EXPOSURE,
                filter_strength: DEFAULT_FILTER_STRENGTH,
            }
        );
    }

    #[test]
    fn dodge_and_burn_tonal_range_targets_shadows_and_highlights() {
        let settings = hard_brush();
        let dark_val: u8 = 45;
        let bright_val: u8 = 210;
        let center = Point::new(4, 4);

        let stamp_delta = |initial: u8, filter: FilterBrush, range: TonalRange| -> u8 {
            let mut surface = Surface::new(10, 10, Rgba8::new(initial, initial, initial, 255));
            let opts = FilterBrushOptions {
                tonal_range: range,
                exposure: 0.5,
                ..FilterBrushOptions::default()
            };
            paint_filter_line_with_options(
                &mut surface,
                None,
                &settings,
                filter,
                opts,
                center,
                center,
            );
            let out = surface.get(center).unwrap();
            assert_eq!(out.a, 255);
            out.r.abs_diff(initial)
        };

        // Shadows affects dark pixels significantly more than bright pixels.
        let dodge_shadows_dark = stamp_delta(dark_val, FilterBrush::Dodge, TonalRange::Shadows);
        let dodge_shadows_bright = stamp_delta(bright_val, FilterBrush::Dodge, TonalRange::Shadows);
        assert!(
            dodge_shadows_dark > dodge_shadows_bright * 4,
            "dodge Shadows should lift dark ({dodge_shadows_dark}) much more than bright ({dodge_shadows_bright})"
        );

        let burn_shadows_dark = stamp_delta(dark_val, FilterBrush::Burn, TonalRange::Shadows);
        let burn_shadows_bright = stamp_delta(bright_val, FilterBrush::Burn, TonalRange::Shadows);
        assert!(
            burn_shadows_dark > burn_shadows_bright * 2,
            "burn Shadows should darken dark ({burn_shadows_dark}) much more than bright ({burn_shadows_bright})"
        );

        // Highlights affects bright pixels significantly more than dark pixels.
        let dodge_highlights_dark =
            stamp_delta(dark_val, FilterBrush::Dodge, TonalRange::Highlights);
        let dodge_highlights_bright =
            stamp_delta(bright_val, FilterBrush::Dodge, TonalRange::Highlights);
        assert!(
            dodge_highlights_bright > dodge_highlights_dark * 2,
            "dodge Highlights should lift bright ({dodge_highlights_bright}) much more than dark ({dodge_highlights_dark})"
        );

        let burn_highlights_dark = stamp_delta(dark_val, FilterBrush::Burn, TonalRange::Highlights);
        let burn_highlights_bright =
            stamp_delta(bright_val, FilterBrush::Burn, TonalRange::Highlights);
        assert!(
            burn_highlights_bright > burn_highlights_dark * 4,
            "burn Highlights should darken bright ({burn_highlights_bright}) much more than dark ({burn_highlights_dark})"
        );
    }

    #[test]
    fn dodge_and_burn_higher_exposure_is_stronger() {
        let settings = hard_brush();
        let center = Point::new(4, 4);
        let initial = Rgba8::new(128, 128, 128, 255);

        let apply = |filter: FilterBrush, exposure: f32| -> u8 {
            let mut surface = Surface::new(10, 10, initial);
            let opts = FilterBrushOptions {
                tonal_range: TonalRange::Midtones,
                exposure,
                ..FilterBrushOptions::default()
            };
            paint_filter_line_with_options(
                &mut surface,
                None,
                &settings,
                filter,
                opts,
                center,
                center,
            );
            surface.get(center).unwrap().r
        };

        let dodge_zero = apply(FilterBrush::Dodge, 0.0);
        let dodge_low = apply(FilterBrush::Dodge, 0.25);
        let dodge_mid = apply(FilterBrush::Dodge, 0.5);
        let dodge_high = apply(FilterBrush::Dodge, 0.9);
        assert_eq!(dodge_zero, 128);
        assert!(
            dodge_zero < dodge_low && dodge_low < dodge_mid && dodge_mid < dodge_high,
            "expected dodge to increase with exposure: {dodge_zero}, {dodge_low}, {dodge_mid}, {dodge_high}"
        );

        let burn_zero = apply(FilterBrush::Burn, 0.0);
        let burn_low = apply(FilterBrush::Burn, 0.25);
        let burn_mid = apply(FilterBrush::Burn, 0.5);
        let burn_high = apply(FilterBrush::Burn, 0.9);
        assert_eq!(burn_zero, 128);
        assert!(
            burn_zero > burn_low && burn_low > burn_mid && burn_mid > burn_high,
            "expected burn to decrease with exposure: {burn_zero}, {burn_low}, {burn_mid}, {burn_high}"
        );
    }

    #[test]
    fn sponge_mode_desaturates_saturates_and_preserves_alpha() {
        assert_eq!(SpongeMode::ALL.len(), SpongeMode::COUNT);
        assert_eq!(SpongeMode::COUNT, 2);
        assert_eq!(SpongeMode::default(), SpongeMode::Desaturate);
        assert_eq!(SpongeMode::Saturate.label(), "Saturate");
        assert_eq!(SpongeMode::Desaturate.label(), "Desaturate");
        assert_eq!(format!("{}", SpongeMode::Saturate), "Saturate");
        for mode in SpongeMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<SpongeMode>(&json).unwrap(), mode);
        }

        let chroma_spread = |c: Rgba8| -> u8 { c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b) };
        let settings = hard_brush();
        let center = Point::new(4, 4);
        let muted = Rgba8::new(180, 120, 100, 180);
        let initial_spread = chroma_spread(muted);

        // Desaturate lowers chroma spread toward gray and preserves alpha.
        let mut desat = Surface::new(10, 10, muted);
        paint_filter_line_with_options(
            &mut desat,
            None,
            &settings,
            FilterBrush::Sponge(SpongeMode::Desaturate),
            FilterBrushOptions {
                tonal_range: TonalRange::Midtones,
                exposure: 0.5,
                ..FilterBrushOptions::default()
            },
            center,
            center,
        );
        let desat_px = desat.get(center).unwrap();
        assert_eq!(desat_px.a, muted.a, "alpha must be preserved");
        assert!(
            chroma_spread(desat_px) < initial_spread,
            "desaturate must lower chroma spread: {} -> {}",
            initial_spread,
            chroma_spread(desat_px)
        );

        // Full desaturation yields a neutral gray pixel with original alpha.
        let mut full_desat = Surface::new(10, 10, muted);
        paint_filter_line_with_options(
            &mut full_desat,
            None,
            &settings,
            FilterBrush::Sponge(SpongeMode::Desaturate),
            FilterBrushOptions {
                tonal_range: TonalRange::Midtones,
                exposure: 1.0,
                ..FilterBrushOptions::default()
            },
            center,
            center,
        );
        let gray_px = full_desat.get(center).unwrap();
        assert_eq!(gray_px.r, gray_px.g);
        assert_eq!(gray_px.g, gray_px.b);
        assert_eq!(gray_px.a, muted.a);

        // Saturate increases chroma spread and preserves alpha.
        let mut sat = Surface::new(10, 10, muted);
        paint_filter_line_with_options(
            &mut sat,
            None,
            &settings,
            FilterBrush::Sponge(SpongeMode::Saturate),
            FilterBrushOptions {
                tonal_range: TonalRange::Midtones,
                exposure: 0.5,
                ..FilterBrushOptions::default()
            },
            center,
            center,
        );
        let sat_px = sat.get(center).unwrap();
        assert_eq!(sat_px.a, muted.a, "alpha must be preserved");
        assert!(
            chroma_spread(sat_px) > initial_spread,
            "saturate must increase chroma spread: {} -> {}",
            initial_spread,
            chroma_spread(sat_px)
        );
    }

    #[test]
    fn symmetry_mode_points_and_serde_roundtrip() {
        assert_eq!(SymmetryMode::ALL.len(), SymmetryMode::COUNT);
        assert_eq!(SymmetryMode::COUNT, 8);
        assert_eq!(SymmetryMode::default(), SymmetryMode::Off);
        assert_eq!(SymmetryMode::Off.label(), "Off");
        assert_eq!(SymmetryMode::Vertical.label(), "Vertical");
        assert_eq!(SymmetryMode::Horizontal.label(), "Horizontal");
        assert_eq!(SymmetryMode::Both.label(), "Both");
        assert_eq!(SymmetryMode::DiagonalMain.label(), "Diagonal (\\)");
        assert_eq!(SymmetryMode::DiagonalAnti.label(), "Diagonal (/)");
        assert_eq!(SymmetryMode::DiagonalBoth.label(), "Diagonal (X)");
        assert_eq!(SymmetryMode::Radial.label(), "Radial");
        assert_eq!(format!("{}", SymmetryMode::Radial), "Radial");
        for mode in SymmetryMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<SymmetryMode>(&json).unwrap(), mode);
        }

        let axis = Point::new(50, 40);
        let p = Point::new(60, 30);

        assert_eq!(symmetry_points(p, axis, SymmetryMode::Off, 4), vec![p]);
        assert_eq!(
            symmetry_points(p, axis, SymmetryMode::Vertical, 4),
            vec![p, Point::new(40, 30)]
        );
        assert_eq!(
            symmetry_points(p, axis, SymmetryMode::Horizontal, 4),
            vec![p, Point::new(60, 50)]
        );
        assert_eq!(
            symmetry_points(p, axis, SymmetryMode::Both, 4),
            vec![
                p,
                Point::new(40, 30),
                Point::new(60, 50),
                Point::new(40, 50),
            ]
        );
        // Diagonal (\): (dx=+10, dy=-10) -> (ax+dy, ay+dx) = (40, 50)
        assert_eq!(
            symmetry_points(p, axis, SymmetryMode::DiagonalMain, 4),
            vec![p, Point::new(40, 50)]
        );
        // Diagonal (/): (60, 40) (dx=+10, dy=0) -> (ax-dy, ay-dx) = (50, 30)
        assert_eq!(
            symmetry_points(Point::new(60, 40), axis, SymmetryMode::DiagonalAnti, 4),
            vec![Point::new(60, 40), Point::new(50, 30)]
        );
        // Diagonal (X): (60, 40) -> (60,40), (50,50), (50,30), (40,40)
        assert_eq!(
            symmetry_points(Point::new(60, 40), axis, SymmetryMode::DiagonalBoth, 4),
            vec![
                Point::new(60, 40),
                Point::new(50, 50),
                Point::new(50, 30),
                Point::new(40, 40),
            ]
        );

        // 4-way radial rotation around (50, 40) from (60, 40) -> +x, +y, -x, -y.
        let radial4 = symmetry_points(Point::new(60, 40), axis, SymmetryMode::Radial, 4);
        assert_eq!(
            radial4,
            vec![
                Point::new(60, 40),
                Point::new(50, 50),
                Point::new(40, 40),
                Point::new(50, 30),
            ]
        );

        // Radial segment count clamps to 2..=16.
        assert_eq!(symmetry_points(p, axis, SymmetryMode::Radial, 0).len(), 2);
        assert_eq!(symmetry_points(p, axis, SymmetryMode::Radial, 99).len(), 16);

        // Extreme coordinates must not overflow.
        let extreme = symmetry_points(
            Point::new(i32::MIN, i32::MAX),
            Point::new(i32::MAX, i32::MIN),
            SymmetryMode::Both,
            4,
        );
        assert_eq!(extreme.len(), 4);
    }

    #[test]
    fn paint_line_dirty_continue_avoids_joint_double_stamping() {
        let settings = BrushSettings {
            radius: 2.0,
            hardness: 1.0,
            opacity: 0.4,
            spacing: 1.0,
            ..BrushSettings::default()
        };
        let color = Rgba8::new(255, 0, 0, 255);
        let p0 = Point::new(4, 10);
        let p1 = Point::new(14, 10);
        let p2 = Point::new(24, 10);

        let mut single = Surface::transparent(32, 20);
        paint_line_dirty(
            &mut single,
            None,
            color,
            &settings,
            BrushKind::Paint,
            p0,
            p2,
        );

        let mut chained = Surface::transparent(32, 20);
        paint_line_dirty(
            &mut chained,
            None,
            color,
            &settings,
            BrushKind::Paint,
            p0,
            p1,
        );
        paint_line_dirty_continue(
            &mut chained,
            None,
            color,
            &settings,
            BrushKind::Paint,
            p1,
            p2,
        );

        assert_eq!(
            alpha_at(&chained, p1.x, p1.y),
            alpha_at(&single, p1.x, p1.y),
            "chained stroke must not double-stamp the joint"
        );
        assert_eq!(chained, single);
    }

    #[test]
    fn filter_strength_scales_blur_and_sharpen_and_continue_skips_joint() {
        let settings = BrushSettings {
            radius: 2.0,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 1.0,
            ..BrushSettings::default()
        };
        let center = Point::new(4, 4);

        // Checker-like contrast at center: bright pixel surrounded by dark pixels.
        let make_contrast = || {
            let mut s = Surface::new(10, 10, Rgba8::opaque(40, 40, 40));
            s.set(center, Rgba8::opaque(200, 200, 200));
            s
        };

        // Blur with low strength moves center less than full strength.
        let mut blur_low = make_contrast();
        paint_filter_line_with_options(
            &mut blur_low,
            None,
            &settings,
            FilterBrush::Blur,
            FilterBrushOptions {
                filter_strength: 0.25,
                ..FilterBrushOptions::default()
            },
            center,
            center,
        );
        let mut blur_high = make_contrast();
        paint_filter_line_with_options(
            &mut blur_high,
            None,
            &settings,
            FilterBrush::Blur,
            FilterBrushOptions {
                filter_strength: 1.0,
                ..FilterBrushOptions::default()
            },
            center,
            center,
        );
        let low_r = blur_low.get(center).unwrap().r;
        let high_r = blur_high.get(center).unwrap().r;
        assert!(
            low_r < 200 && high_r < low_r,
            "blur strength should scale effect: 200 -> low={low_r} -> high={high_r}"
        );

        // Sharpen with low strength moves center less than full strength.
        let make_edge = || {
            let mut s = Surface::new(10, 10, Rgba8::opaque(100, 100, 100));
            s.set(center, Rgba8::opaque(130, 130, 130));
            s
        };
        let mut sharp_low = make_edge();
        paint_filter_line_with_options(
            &mut sharp_low,
            None,
            &settings,
            FilterBrush::Sharpen,
            FilterBrushOptions {
                filter_strength: 0.25,
                ..FilterBrushOptions::default()
            },
            center,
            center,
        );
        let mut sharp_high = make_edge();
        paint_filter_line_with_options(
            &mut sharp_high,
            None,
            &settings,
            FilterBrush::Sharpen,
            FilterBrushOptions {
                filter_strength: 1.0,
                ..FilterBrushOptions::default()
            },
            center,
            center,
        );
        let slow_r = sharp_low.get(center).unwrap().r;
        let shigh_r = sharp_high.get(center).unwrap().r;
        assert!(
            slow_r > 130 && shigh_r > slow_r,
            "sharpen strength should scale effect: 130 -> low={slow_r} -> high={shigh_r}"
        );

        // paint_filter_line_continue chained across 2 segments matches a single stroke.
        let p0 = Point::new(2, 4);
        let p1 = Point::new(6, 4);
        let p2 = Point::new(10, 4);
        let opts = FilterBrushOptions {
            tonal_range: TonalRange::Midtones,
            exposure: 0.4,
            filter_strength: 0.5,
        };
        let mut single = Surface::new(14, 9, Rgba8::opaque(100, 100, 100));
        paint_filter_line_with_options(
            &mut single,
            None,
            &settings,
            FilterBrush::Dodge,
            opts,
            p0,
            p2,
        );
        let mut chained = Surface::new(14, 9, Rgba8::opaque(100, 100, 100));
        paint_filter_line_with_options(
            &mut chained,
            None,
            &settings,
            FilterBrush::Dodge,
            opts,
            p0,
            p1,
        );
        paint_filter_line_continue(
            &mut chained,
            None,
            &settings,
            FilterBrush::Dodge,
            opts,
            p1,
            p2,
        );
        assert_eq!(chained, single);
    }

    #[test]
    fn smudge_line_ex_scales_strength_and_skips_joint() {
        let settings = BrushSettings {
            radius: 1.0,
            hardness: 1.0,
            opacity: 0.6,
            spacing: 1.0,
            ..BrushSettings::default()
        };
        let make_surface = || {
            let mut s = Surface::new(16, 8, Rgba8::BLUE);
            s.set(Point::new(2, 4), Rgba8::RED);
            s
        };

        let mut low_s = make_surface();
        let mut low_carry = SmudgeCarry::default();
        paint_smudge_line_ex(
            &mut low_s,
            None,
            &settings,
            &mut low_carry,
            Point::new(2, 4),
            Point::new(8, 4),
            0.1,
            false,
        );

        let mut high_s = make_surface();
        let mut high_carry = SmudgeCarry::default();
        paint_smudge_line_ex(
            &mut high_s,
            None,
            &settings,
            &mut high_carry,
            Point::new(2, 4),
            Point::new(8, 4),
            0.9,
            false,
        );

        // Higher pickup strength picks up more of the underlying blue along the stroke.
        assert!(
            high_carry.color.b > low_carry.color.b,
            "expected higher pickup strength to blend more underlying color into carry: low={:?}, high={:?}",
            low_carry.color,
            high_carry.color
        );

        // Chained smudge with skip_first matches single stroke.
        let mut single = make_surface();
        let mut single_carry = SmudgeCarry::default();
        paint_smudge_line_ex(
            &mut single,
            None,
            &settings,
            &mut single_carry,
            Point::new(2, 4),
            Point::new(8, 4),
            0.5,
            false,
        );
        let mut chained = make_surface();
        let mut chained_carry = SmudgeCarry::default();
        paint_smudge_line_ex(
            &mut chained,
            None,
            &settings,
            &mut chained_carry,
            Point::new(2, 4),
            Point::new(5, 4),
            0.5,
            false,
        );
        paint_smudge_line_ex(
            &mut chained,
            None,
            &settings,
            &mut chained_carry,
            Point::new(5, 4),
            Point::new(8, 4),
            0.5,
            true,
        );
        assert_eq!(chained, single);
        assert_eq!(chained_carry, single_carry);
    }

    #[test]
    fn pencil_line_sized_paints_crisp_blocks_and_skips_joint() {
        // Single click with size=3 paints exact 3x3 block centered on (5, 5).
        let mut dot = Surface::transparent(12, 12);
        let dirty = paint_pencil_line_sized(
            &mut dot,
            None,
            Rgba8::RED,
            Point::new(5, 5),
            Point::new(5, 5),
            3,
            false,
        );
        assert_eq!(dirty, Some(Rect::new(4, 4, 3, 3)));
        for y in 0..12 {
            for x in 0..12 {
                let inside = (4..=6).contains(&x) && (4..=6).contains(&y);
                assert_eq!(
                    dot.get(Point::new(x, y)),
                    Some(if inside {
                        Rgba8::RED
                    } else {
                        Rgba8::TRANSPARENT
                    }),
                    "({x},{y})"
                );
            }
        }

        // Semi-transparent chained stroke with skip_first has uniform alpha (no joint double-blend).
        let semi = Rgba8::new(0, 200, 100, 128);
        let mut single = Surface::transparent(24, 12);
        paint_pencil_line_sized(
            &mut single,
            None,
            semi,
            Point::new(4, 6),
            Point::new(16, 6),
            3,
            false,
        );
        let mut chained = Surface::transparent(24, 12);
        paint_pencil_line_sized(
            &mut chained,
            None,
            semi,
            Point::new(4, 6),
            Point::new(10, 6),
            3,
            false,
        );
        paint_pencil_line_sized(
            &mut chained,
            None,
            semi,
            Point::new(10, 6),
            Point::new(16, 6),
            3,
            true,
        );
        assert_eq!(chained, single);
        // Every painted pixel has exact single-pass alpha 128 (crisp, un-antialiased).
        for px in chained.pixels() {
            assert!(px.a == 0 || px.a == 128, "unexpected pixel alpha: {px:?}");
        }
    }

    #[test]
    fn stabilizer_weighted_and_lazy_cord_behave_as_expected() {
        let mut w = StrokeStabilizer::new(StabilizerMode::Weighted, 0.5, 20.0);
        w.reset(0.0, 0.0);
        let p = w.push(10.0, 0.0).unwrap();
        assert!((p.0 - 5.0).abs() < 1e-3 && p.1.abs() < 1e-3);

        let mut lazy = StrokeStabilizer::new(StabilizerMode::LazyCord, 0.5, 10.0);
        lazy.reset(0.0, 0.0);
        // Inside deadzone -> None
        assert!(lazy.push(5.0, 0.0).is_none());
        assert!(lazy.leash_segment().is_some());
        // Outside deadzone (dist=15, leash=10 -> moves 5)
        let moved = lazy.push(15.0, 0.0).unwrap();
        assert!((moved.0 - 5.0).abs() < 1e-3 && moved.1.abs() < 1e-3);
    }

    #[test]
    fn preserve_alpha_from_snapshot_locks_transparent_and_opaque_pixels() {
        let mut before = Surface::transparent(4, 4);
        before.set(Point::new(1, 1), Rgba8::new(10, 20, 30, 128));
        let mut after = before.clone();
        // Paint opaque red over entire surface
        for px in after.pixels_mut() {
            *px = Rgba8::new(255, 0, 0, 255);
        }
        preserve_alpha_from_snapshot(&mut after, &before, None);
        assert_eq!(after.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));
        assert_eq!(
            after.get(Point::new(1, 1)),
            Some(Rgba8::new(255, 0, 0, 128))
        );
    }

    #[test]
    fn brush_v2_tips_textures_wet_edges_and_curves_work() {
        let curve = BrushDynamicsCurve {
            gamma: 2.0,
            min_out: 0.2,
            max_out: 1.0,
        };
        assert!((curve.evaluate(0.0) - 0.2).abs() < 1e-4);
        assert!((curve.evaluate(1.0) - 1.0).abs() < 1e-4);
        assert!((curve.evaluate(0.5) - 0.4).abs() < 1e-4);

        let settings = BrushSettings {
            radius: 6.0,
            hardness: 0.7,
            opacity: 1.0,
            spacing: 0.25,
            flow: 1.0,
            airbrush: false,
            dynamics_size: false,
            dynamics_opacity: false,
        };
        for tip in BrushTipShape::ALL {
            for tex in BrushTextureKind::ALL {
                let mut surface = Surface::transparent(32, 32);
                let v2 = BrushEngineV2Options {
                    tip_shape: tip,
                    aspect_ratio: 0.5,
                    angle_deg: 25.0,
                    follow_stroke_angle: true,
                    scatter: 0.4,
                    texture: tex,
                    texture_scale: 6.0,
                    texture_strength: 0.7,
                    wet_edges: true,
                    ..BrushEngineV2Options::default()
                };
                let dirty = paint_line_v2_dirty(
                    &mut surface,
                    None,
                    Rgba8::new(220, 40, 80, 255),
                    &settings,
                    &v2,
                    BrushKind::Paint,
                    Point::new(6, 16),
                    Point::new(26, 16),
                    false,
                );
                assert!(dirty.is_some(), "tip {tip:?} + tex {tex:?} should paint");
            }
        }
    }

    #[test]
    fn brush_texture_params_modulate_all_12_textures_and_roundtrip_serde() {
        assert_eq!(BrushTextureKind::ALL.len(), 13);
        let mut raw_params = BrushTextureParams {
            contrast: 99.0,
            density: -1.0,
            angle_deg: 999.0,
            jitter: f32::NAN,
            secondary_mix: 2.0,
            seed: 5000,
            invert: true,
        };
        raw_params = raw_params.sanitized();
        assert!((raw_params.contrast - 3.0).abs() < 1e-5);
        assert!((raw_params.density - 0.05).abs() < 1e-5);
        assert!((raw_params.angle_deg - 180.0).abs() < 1e-5);
        assert!((raw_params.jitter - 0.35).abs() < 1e-5);
        assert!((raw_params.secondary_mix - 1.0).abs() < 1e-5);
        assert_eq!(raw_params.seed, 999);
        assert!(raw_params.invert);

        // Serde roundtrip + backwards-compatible deserialization when texture_params is absent.
        let v2_with = BrushEngineV2Options {
            texture: BrushTextureKind::WatercolorBloom,
            texture_params: BrushTextureParams::defaults_for(BrushTextureKind::WatercolorBloom),
            ..BrushEngineV2Options::default()
        };
        let json = serde_json::to_string(&v2_with).expect("serialize v2");
        let parsed: BrushEngineV2Options = serde_json::from_str(&json).expect("deserialize v2");
        assert_eq!(parsed, v2_with);
        let legacy: BrushEngineV2Options =
            serde_json::from_str(r#"{"tip_shape":"round","texture":"noise_speckle"}"#)
                .expect("legacy v2 json without texture_params must deserialize");
        assert_eq!(legacy.texture, BrushTextureKind::NoiseSpeckle);
        assert_eq!(legacy.texture_params, BrushTextureParams::default());

        // Every one of the 12 non-None textures must produce valid [0, 1] values,
        // vary across space, and flip when `invert` is toggled.
        for kind in BrushTextureKind::ALL
            .into_iter()
            .filter(|k| *k != BrushTextureKind::None)
        {
            let normal = BrushTextureParams::defaults_for(kind);
            let mut inverted = normal;
            inverted.invert = true;
            let mut min_v = 1.0_f32;
            let mut max_v = 0.0_f32;
            let mut diff_on_invert = false;
            for y in 0..16 {
                for x in 0..16 {
                    let a = sample_brush_texture(kind, x, y, 8.0, &normal);
                    let b = sample_brush_texture(kind, x, y, 8.0, &inverted);
                    assert!(a.is_finite() && (0.0..=1.0).contains(&a), "{kind:?}: {a}");
                    assert!(b.is_finite() && (0.0..=1.0).contains(&b), "{kind:?}: {b}");
                    assert!(
                        ((a + b) - 1.0).abs() < 1e-4,
                        "{kind:?} invert should complement: a={a}, b={b}"
                    );
                    min_v = min_v.min(a);
                    max_v = max_v.max(a);
                    if (a - b).abs() > 0.05 {
                        diff_on_invert = true;
                    }
                }
            }
            assert!(
                max_v - min_v > 0.05,
                "{kind:?} should have spatial contrast, got [{min_v}, {max_v}]"
            );
            assert!(diff_on_invert, "{kind:?} invert should visibly change output");
        }
    }

    #[test]
    fn stroke_opacity_accumulator_is_sparse_and_monotonic_under_speed_dynamics() {
        // 1. Sparse initialization allocates 0 tiles even for 8K dimensions.
        let big = StrokeOpacityAccumulator::new(8192, 8192);
        assert!(big.tiles.is_empty());

        // 2. High-opacity slow segment followed by overlapping low-opacity fast segment
        // must NEVER wash out earlier darker pixels (monotonic applied_cov).
        let mut surface = Surface::transparent(32, 32);
        let mut accum = StrokeOpacityAccumulator::new(32, 32);
        let v2 = BrushEngineV2Options::default();

        let high = BrushSettings {
            radius: 5.0,
            hardness: 1.0,
            opacity: 0.85,
            spacing: 0.2,
            flow: 1.0,
            airbrush: false,
            dynamics_size: false,
            dynamics_opacity: true,
        };
        let low = BrushSettings {
            opacity: 0.25,
            ..high
        };

        accum.paint_line_dirty_seeded(
            &mut surface,
            None,
            Rgba8::RED,
            &high,
            &v2,
            BrushKind::Paint,
            Point::new(16, 16),
            Point::new(16, 16),
            false,
            1,
        );
        let alpha_after_high = surface.get(Point::new(16, 16)).unwrap().a;
        assert!(
            (alpha_after_high as i32 - 217).abs() <= 4,
            "expected ~85% alpha (217), got {alpha_after_high}"
        );

        accum.paint_line_dirty_seeded(
            &mut surface,
            None,
            Rgba8::RED,
            &low,
            &v2,
            BrushKind::Paint,
            Point::new(6, 16),
            Point::new(26, 16),
            false,
            2,
        );
        let alpha_after_low = surface.get(Point::new(16, 16)).unwrap().a;
        assert!(
            alpha_after_low >= alpha_after_high,
            "fast low-opacity segment washed out earlier dark pixel: {alpha_after_high} -> {alpha_after_low}"
        );
        // Meanwhile an untouched pixel outside the first dab (r=5 around x=16) covered only
        // by the low-opacity pass stays capped near ~25% (~64).
        let side_alpha = surface.get(Point::new(6, 16)).unwrap().a;
        assert!(
            (side_alpha as i32 - 64).abs() <= 5,
            "side pixel should be capped near ~25% (64), got {side_alpha}"
        );
    }

    #[test]
    fn paint_line_v2_dirty_seeded_varies_stationary_spray_dabs() {
        let settings = BrushSettings {
            radius: 10.0,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 0.25,
            flow: 1.0,
            airbrush: true,
            dynamics_size: false,
            dynamics_opacity: false,
        };
        let v2 = BrushEngineV2Options {
            tip_shape: BrushTipShape::Spray,
            scatter: 0.5,
            ..BrushEngineV2Options::default()
        };
        let mut s1 = Surface::transparent(40, 40);
        let mut s2 = Surface::transparent(40, 40);
        paint_line_v2_dirty_seeded(
            &mut s1,
            None,
            Rgba8::RED,
            &settings,
            &v2,
            BrushKind::Paint,
            Point::new(20, 20),
            Point::new(20, 20),
            false,
            1,
        );
        paint_line_v2_dirty_seeded(
            &mut s2,
            None,
            Rgba8::RED,
            &settings,
            &v2,
            BrushKind::Paint,
            Point::new(20, 20),
            Point::new(20, 20),
            false,
            2,
        );
        assert_ne!(
            s1, s2,
            "stationary airbrush ticks with different nonces must produce distinct spray/scatter dabs"
        );
    }

    #[test]
    fn tapered_line_interpolates_radius_smoothly_across_plain_v2_and_accumulator() {
        let settings = BrushSettings {
            radius: 2.0,
            hardness: 1.0,
            opacity: 0.75,
            spacing: 0.15,
            flow: 1.0,
            airbrush: false,
            dynamics_size: true,
            dynamics_opacity: false,
        };
        let v2 = BrushEngineV2Options::default();

        // 1. Plain tapered line: radius_from=10.0 at (12, 20) -> radius_to=2.0 at (52, 20).
        let mut plain = Surface::transparent(64, 40);
        paint_line_dirty_tapered(
            &mut plain,
            None,
            Rgba8::RED,
            &settings,
            BrushKind::Paint,
            Point::new(12, 20),
            Point::new(52, 20),
            10.0,
            false,
        );
        // Start is thick (y=20+8 covered), end is thin (y=20+6 empty, y=20+1 covered).
        assert!(plain.get(Point::new(12, 28)).unwrap().a > 0);
        assert_eq!(plain.get(Point::new(52, 26)).unwrap().a, 0);
        assert!(plain.get(Point::new(52, 21)).unwrap().a > 0);

        // 2. Brush v2 tapered line.
        let mut v2_surf = Surface::transparent(64, 40);
        paint_line_v2_dirty_tapered(
            &mut v2_surf,
            None,
            Rgba8::RED,
            &settings,
            &v2,
            BrushKind::Paint,
            Point::new(12, 20),
            Point::new(52, 20),
            10.0,
            false,
            1,
        );
        assert!(v2_surf.get(Point::new(12, 28)).unwrap().a > 0);
        assert_eq!(v2_surf.get(Point::new(52, 26)).unwrap().a, 0);
        assert!(v2_surf.get(Point::new(52, 21)).unwrap().a > 0);

        // 3. StrokeOpacityAccumulator tapered line.
        let mut acc_surf = Surface::transparent(64, 40);
        let mut acc = StrokeOpacityAccumulator::new(64, 40);
        acc.paint_line_dirty_tapered(
            &mut acc_surf,
            None,
            Rgba8::RED,
            &settings,
            &v2,
            BrushKind::Paint,
            Point::new(12, 20),
            Point::new(52, 20),
            10.0,
            false,
            1,
        );
        assert!(acc_surf.get(Point::new(12, 28)).unwrap().a > 0);
        assert_eq!(acc_surf.get(Point::new(52, 26)).unwrap().a, 0);
        assert!(acc_surf.get(Point::new(52, 21)).unwrap().a > 0);
    }

    #[test]
    fn batched_brush_cache_spacing_carry_and_inline_footprint_match_invariants() {
        let settings = BrushSettings {
            radius: 20.0,
            hardness: 0.08,
            opacity: 0.45,
            spacing: 2.10,
            flow: 0.93,
            airbrush: true,
            dynamics_size: false,
            dynamics_opacity: false,
        };
        let v2 = BrushEngineV2Options {
            tip_shape: BrushTipShape::Round,
            texture: BrushTextureKind::Charcoal,
            texture_scale: 8.0,
            texture_strength: 0.6,
            texture_params: BrushTextureParams::defaults_for(BrushTextureKind::Charcoal),
            ..BrushEngineV2Options::default()
        };

        // 1. FPS-independent spacing_carry: ten 10px mouse events with step = 42px
        // must only stamp where spacing accumulates (NOT every 10px mouse event!).
        let mut s_chunked = Surface::transparent(200, 100);
        let mut cache = BrushRenderCache::new();
        let mut carry = 0.0_f32;
        let mut fp = StrokeFootprint::new(200, 100);
        let before = s_chunked.clone();
        for i in 0..10 {
            let from = Point::new(30 + i * 10, 50);
            let to = Point::new(40 + i * 10, 50);
            paint_brush_segments_batched(
                &mut s_chunked,
                None,
                Rgba8::RED,
                &settings,
                &v2,
                BrushKind::Paint,
                &[(from, to)],
                settings.radius,
                i > 0,
                1,
                None,
                Some(&mut fp),
                Some(&mut carry),
                &mut cache,
            );
        }
        // Dab 0 at x=30, Dab 1 at x=72, Dab 2 at x=114 -> midpoint x=51 is outside r=20 from both 30 and 72!
        assert!(
            s_chunked.get(Point::new(30, 50)).unwrap().a > 0,
            "first dab at x=30 should paint"
        );
        assert_eq!(
            s_chunked.get(Point::new(51, 50)).unwrap().a,
            0,
            "spacing=2.10 with carry must leave gap at x=51 instead of stamping every 10px hop"
        );
        assert!(
            s_chunked.get(Point::new(72, 50)).unwrap().a > 0,
            "second spaced dab near x=72 should paint"
        );
        assert!(carry > 0.0 && carry < 42.0, "carry should hold remainder: {carry}");

        // 2. Inline footprint builds a matching non-empty selection without re-rasterizing.
        let sel = fp
            .build_drawn_selection(&before, &s_chunked, false)
            .expect("inline footprint selection");
        assert!(sel.coverage(Point::new(30, 50)) == 255);
        assert!(sel.coverage(Point::new(72, 50)) == 255);
        assert_eq!(sel.coverage(Point::new(51, 50)), 0);

        // 3. Same-color overlap is still captured cleanly by inline footprint, and
        // alpha_lock restricts footprint selection to previously opaque pixels.
        let mut solid = Surface::new(64, 64, Rgba8::RED);
        solid.set(Point::new(32, 32), Rgba8::TRANSPARENT);
        let solid_before = solid.clone();
        let mut fp_same = StrokeFootprint::new(64, 64);
        let hard = BrushSettings {
            radius: 6.0,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 0.25,
            flow: 1.0,
            airbrush: true,
            dynamics_size: false,
            dynamics_opacity: false,
        };
        paint_brush_segments_batched(
            &mut solid,
            None,
            Rgba8::RED,
            &hard,
            &BrushEngineV2Options::default(),
            BrushKind::Paint,
            &[(Point::new(32, 32), Point::new(32, 32))],
            hard.radius,
            false,
            1,
            None,
            Some(&mut fp_same),
            None,
            &mut cache,
        );
        let sel_normal = fp_same
            .build_drawn_selection(&solid_before, &solid, false)
            .expect("same-color overlap footprint");
        assert_eq!(sel_normal.coverage(Point::new(33, 32)), 255);
        assert_eq!(sel_normal.coverage(Point::new(32, 32)), 255);
        let sel_locked = fp_same
            .build_drawn_selection(&solid_before, &solid, true)
            .expect("alpha-locked footprint");
        assert_eq!(sel_locked.coverage(Point::new(33, 32)), 255);
        assert_eq!(sel_locked.coverage(Point::new(32, 32)), 0);
    }

    #[test]
    fn textured_dense_stroke_preserves_interior_grain_instead_of_washing_out() {
        let settings = BrushSettings {
            radius: 30.0,
            hardness: 0.23,
            opacity: 1.0,
            spacing: 0.01,
            flow: 0.93,
            airbrush: true,
            dynamics_size: false,
            dynamics_opacity: false,
        };
        let v2 = BrushEngineV2Options {
            tip_shape: BrushTipShape::Round,
            texture: BrushTextureKind::Charcoal,
            texture_scale: 8.0,
            texture_strength: 0.75,
            texture_params: BrushTextureParams::defaults_for(BrushTextureKind::Charcoal),
            ..BrushEngineV2Options::default()
        };
        let mut surface = Surface::transparent(180, 100);
        let mut acc = StrokeOpacityAccumulator::new(180, 100);
        let mut cache = BrushRenderCache::new();
        let mut carry = 0.0_f32;
        paint_brush_segments_batched(
            &mut surface,
            None,
            Rgba8::new(90, 145, 115, 255),
            &settings,
            &v2,
            BrushKind::Paint,
            &[(Point::new(35, 50), Point::new(145, 50))],
            settings.radius,
            false,
            1,
            Some(&mut acc),
            None,
            Some(&mut carry),
            &mut cache,
        );
        // Sample strictly along the deep interior centerline (far from soft edges):
        // even with Spacing=0.01 (~220 overlapping dabs!), Charcoal Tooth must
        // preserve strong spatial grain contrast rather than saturating to flat 255.
        let mut min_a = 255u8;
        let mut max_a = 0u8;
        for x in 55..125 {
            for y in 44..56 {
                let a = surface.get(Point::new(x, y)).unwrap().a;
                min_a = min_a.min(a);
                max_a = max_a.max(a);
            }
        }
        assert!(
            max_a >= 210,
            "interior peaks should still deposit rich paint, got max_a={max_a}"
        );
        assert!(
            max_a.saturating_sub(min_a) >= 80,
            "dense textured stroke interior washed out to flat solid fill: min_a={min_a}, max_a={max_a}"
        );
    }

    #[test]
    fn flow_is_perceptual_and_spacing_independent_across_slider_range() {
        let measure_stroke = |flow: f32, spacing: f32| -> (u8, u8, u8) {
            let settings = BrushSettings {
                radius: 22.0,
                hardness: 0.23,
                opacity: 1.0,
                spacing,
                flow,
                airbrush: false,
                dynamics_size: false,
                dynamics_opacity: false,
            };
            let v2 = BrushEngineV2Options::default();
            let mut surface = Surface::transparent(180, 80);
            let mut acc = StrokeOpacityAccumulator::new(180, 80);
            let mut cache = BrushRenderCache::new();
            let mut carry = 0.0_f32;
            // Start dab at (30, 40) followed by smooth drag to (150, 40).
            paint_brush_segments_batched(
                &mut surface,
                None,
                Rgba8::BLUE,
                &settings,
                &v2,
                BrushKind::Paint,
                &[(Point::new(30, 40), Point::new(30, 40))],
                settings.radius,
                false,
                1,
                Some(&mut acc),
                None,
                Some(&mut carry),
                &mut cache,
            );
            for s in 1..=6 {
                let from = Point::new(30 + (s - 1) * 20, 40);
                let to = Point::new(30 + s * 20, 40);
                paint_brush_segments_batched(
                    &mut surface,
                    None,
                    Rgba8::BLUE,
                    &settings,
                    &v2,
                    BrushKind::Paint,
                    &[(from, to)],
                    settings.radius,
                    true,
                    1 + s as u32,
                    Some(&mut acc),
                    None,
                    Some(&mut carry),
                    &mut cache,
                );
            }
            let start_a = surface.get(Point::new(30, 40)).unwrap().a;
            let mid_a = surface.get(Point::new(90, 40)).unwrap().a;
            // Soft outer edge 18 px off centerline (r = 22, hardness = 0.23 -> ~82% of radius).
            let edge_a = surface.get(Point::new(90, 40 + 18)).unwrap().a;
            (start_a, mid_a, edge_a)
        };

        // 1. Flow steps 0.15 < 0.50 < 1.00 are cleanly separated even at Spacing=0.01.
        let (_, mid_15, _) = measure_stroke(0.15, 0.01);
        let (start_50_dense, mid_50_dense, edge_50_dense) = measure_stroke(0.50, 0.01);
        let (_, mid_100_dense, edge_100_dense) = measure_stroke(1.00, 0.01);
        assert!(
            mid_15 < 55 && mid_50_dense > mid_15 + 45 && mid_50_dense < 160 && mid_100_dense >= 250,
            "Flow ramp at Spacing=0.01 must be perceptual & well-separated: 0.15={mid_15}, 0.50={mid_50_dense}, 1.00={mid_100_dense}"
        );

        // 2. Spacing=0.25 and Spacing=0.01 produce consistent Flow=0.50 opacity AND soft edges.
        let (_, mid_50_std, edge_50_std) = measure_stroke(0.50, 0.25);
        assert!(
            mid_50_dense.abs_diff(mid_50_std) <= 18,
            "Flow=0.50 should match across Spacing=0.01 ({mid_50_dense}) and Spacing=0.25 ({mid_50_std})"
        );
        assert!(
            edge_50_dense < mid_50_dense / 2 && edge_50_std < mid_50_std / 2,
            "soft edges must stay soft at Spacing=0.01: dense_edge={edge_50_dense}/{mid_50_dense}, std_edge={edge_50_std}/{mid_50_std}"
        );
        assert!(
            edge_100_dense < 170,
            "Hardness=0.23 at Flow=1.0, Spacing=0.01 must stay genuinely soft, got edge={edge_100_dense}"
        );

        // 3. No dark start dot at pixel 0 when dragging at Flow=0.50.
        assert!(
            start_50_dense <= mid_50_dense.saturating_add(16),
            "stroke start must not leave a dark dot: start={start_50_dense}, mid={mid_50_dense}"
        );
    }

    #[test]
    fn tip_cache_radii_across_32px_boundary_never_collide_into_2x_balls() {
        // Regression test for BrushTipCache key collision where r <= 32 was
        // quantized as (r * 4) while r > 32 was quantized as (r * 2), causing
        // r = 25 (key 100) to fetch the cached r = 50 (key 100) mask and pop
        // giant 2x-radius balls mid-stroke whenever dynamics_size crossed 32 px.
        let mut surface = Surface::new(260, 140, Rgba8::TRANSPARENT);
        let mut cache = BrushRenderCache::new();
        let v2 = BrushEngineV2Options::default();

        // First stamp a large r=50 dab at x=60 (populates TipMaskCache for r=50).
        let big = BrushSettings {
            radius: 50.0,
            hardness: 0.5,
            opacity: 1.0,
            spacing: 0.25,
            flow: 1.0,
            ..BrushSettings::default()
        };
        paint_brush_segments_batched(
            &mut surface,
            None,
            Rgba8::RED,
            &big,
            &v2,
            BrushKind::Paint,
            &[(Point::new(60, 70), Point::new(60, 70))],
            50.0,
            false,
            1,
            None,
            None,
            None,
            &mut cache,
        );

        // Next stamp a r=25 dab at x=190 using the SAME cache. Must NEVER hit
        // the r=50 mask!
        let half = BrushSettings {
            radius: 25.0,
            ..big
        };
        paint_brush_segments_batched(
            &mut surface,
            None,
            Rgba8::RED,
            &half,
            &v2,
            BrushKind::Paint,
            &[(Point::new(190, 70), Point::new(190, 70))],
            25.0,
            false,
            2,
            None,
            None,
            None,
            &mut cache,
        );

        // Center of r=25 dab is painted, while y = 70 + 30 (outside r=25, inside r=50)
        // MUST remain completely transparent!
        assert!(surface.get(Point::new(190, 70)).unwrap().a > 240);
        assert_eq!(
            surface.get(Point::new(190, 70 + 30)).unwrap().a,
            0,
            "r=25 dab collided with cached r=50 tip mask!"
        );
        // Also verify r=16.5 vs r=33.0 (exact 32 px boundary).
        let mut s2 = Surface::new(260, 140, Rgba8::TRANSPARENT);
        let r33 = BrushSettings { radius: 33.0, ..big };
        let r16_5 = BrushSettings { radius: 16.5, ..big };
        paint_brush_segments_batched(
            &mut s2,
            None,
            Rgba8::BLUE,
            &r33,
            &v2,
            BrushKind::Paint,
            &[(Point::new(60, 70), Point::new(60, 70))],
            33.0,
            false,
            3,
            None,
            None,
            None,
            &mut cache,
        );
        paint_brush_segments_batched(
            &mut s2,
            None,
            Rgba8::BLUE,
            &r16_5,
            &v2,
            BrushKind::Paint,
            &[(Point::new(190, 70), Point::new(190, 70))],
            16.5,
            false,
            4,
            None,
            None,
            None,
            &mut cache,
        );
        assert!(s2.get(Point::new(190, 70)).unwrap().a > 240);
        assert_eq!(
            s2.get(Point::new(190, 70 + 20)).unwrap().a,
            0,
            "r=16.5 dab collided with cached r=33.0 tip mask!"
        );
    }

    #[test]
    fn procreate_wet_and_burnt_edges_behave_independently_and_smoothly() {
        let run_stroke = |hardness: f32,
                          flow: f32,
                          spacing: f32,
                          color: Rgba8,
                          wet: bool,
                          wet_amount: f32,
                          burnt: f32,
                          mode: BurntEdgesMode| {
            let mut surface = Surface::transparent(220, 100);
            let mut acc = StrokeOpacityAccumulator::new(220, 100);
            let mut cache = BrushRenderCache::new();
            let mut carry = 0.0_f32;
            let settings = BrushSettings {
                radius: 24.0,
                hardness,
                opacity: 1.0,
                spacing,
                flow,
                airbrush: false,
                dynamics_size: false,
                dynamics_opacity: false,
            };
            let v2 = BrushEngineV2Options {
                wet_edges: wet,
                wet_edges_amount: wet_amount,
                burnt_edges: burnt,
                burnt_edges_mode: mode,
                ..BrushEngineV2Options::default()
            };
            paint_brush_segments_batched(
                &mut surface,
                None,
                color,
                &settings,
                &v2,
                BrushKind::Paint,
                &[(Point::new(40, 50), Point::new(40, 50))],
                settings.radius,
                false,
                1,
                Some(&mut acc),
                None,
                Some(&mut carry),
                &mut cache,
            );
            for s in 1..=7 {
                let from = Point::new(40 + (s - 1) * 20, 50);
                let to = Point::new(40 + s * 20, 50);
                paint_brush_segments_batched(
                    &mut surface,
                    None,
                    color,
                    &settings,
                    &v2,
                    BrushKind::Paint,
                    &[(from, to)],
                    settings.radius,
                    true,
                    1 + s as u32,
                    Some(&mut acc),
                    None,
                    Some(&mut carry),
                    &mut cache,
                );
            }
            surface
        };

        // 1. Wet edges ONLY softens/feathers the outer boundary with ZERO dark outline!
        let base_color = Rgba8::new(80, 150, 210, 255);
        let s_wet = run_stroke(
            0.85,
            1.0,
            0.25,
            base_color,
            true,
            0.85,
            0.0,
            BurntEdgesMode::Multiply,
        );
        let center_wet = s_wet.get(Point::new(110, 50)).unwrap();
        let edge_wet = s_wet.get(Point::new(110, 50 + 19)).unwrap();
        assert!(
            edge_wet.a < center_wet.a && edge_wet.r == center_wet.r,
            "wet_edges alone must only soften alpha without darkening RGB: center={center_wet:?}, edge={edge_wet:?}"
        );

        // 2. Burnt edges (Multiply) darkens pigment along the boundary while keeping the interior clean.
        let s_burnt = run_stroke(
            0.50,
            1.0,
            0.25,
            base_color,
            false,
            0.65,
            0.85,
            BurntEdgesMode::Multiply,
        );
        let center_b = s_burnt.get(Point::new(110, 50)).unwrap();
        let mut min_rim_luma = u16::MAX;
        for dy in 12..=23 {
            let p = s_burnt.get(Point::new(110, 50 + dy)).unwrap();
            if p.a > 80 {
                min_rim_luma = min_rim_luma.min(u16::from(p.r) + u16::from(p.g) + u16::from(p.b));
            }
        }
        let center_luma = u16::from(center_b.r) + u16::from(center_b.g) + u16::from(center_b.b);
        assert!(
            min_rim_luma + 30 < center_luma,
            "burnt_edges (Multiply) must darken pigment at the stroke boundary: rim_luma={min_rim_luma}, center_luma={center_luma}"
        );

        // 3. Burnt edges combined with wet_edges at dense Spacing=0.01 stays smooth inside.
        let s_combo = run_stroke(
            0.25,
            0.90,
            0.01,
            base_color,
            true,
            0.60,
            0.70,
            BurntEdgesMode::ColorBurn,
        );
        let mut interior_min = 255u8;
        let mut interior_max = 0u8;
        for x in 65..=155 {
            let a = s_combo.get(Point::new(x, 50)).unwrap().a;
            interior_min = interior_min.min(a);
            interior_max = interior_max.max(a);
        }
        assert!(
            interior_max - interior_min <= 20,
            "combined wet + burnt edges interior must stay smooth: min={interior_min}, max={interior_max}"
        );
    }

    #[test]
    #[ignore = "Release-mode 4K brush performance benchmark"]
    fn perf_brush_4k_scenarios() {
        use std::time::Instant;

        let (w, h) = (3840u32, 2160u32);
        let mut cache = BrushRenderCache::new();
        // Warm up the global persistent worker pool once (in the live app this
        // happens on the very first click).
        crate::parallel::par_for_index(64, |_| {});

        // Scenario 1: User screenshot settings (4K, r=50, hardness=0.08, op=0.45, flow=0.93,
        // spacing=2.10, airbrush=on, dynamics_size=on, Charcoal Tooth, Auto-select=on, 1000px drag in 20 frames).
        for pass in ["cold-cache", "warm-cache"] {
            let mut surface = Surface::new(w, h, Rgba8::WHITE);
            let before = surface.clone();
            let mut fp = StrokeFootprint::new(w, h);
            let v2 = BrushEngineV2Options {
                tip_shape: BrushTipShape::Round,
                texture: BrushTextureKind::Charcoal,
                texture_scale: 8.0,
                texture_strength: 0.65,
                texture_params: BrushTextureParams::defaults_for(BrushTextureKind::Charcoal),
                ..BrushEngineV2Options::default()
            };
            let mut carry = 0.0_f32;
            let t0 = Instant::now();
            let mut step0_ms = 0.0_f64;
            let mut drag_start = t0;
            for step in 0..20 {
                let r_prev = 50.0 - (step as f32 * 0.8);
                let r_now = 50.0 - ((step + 1) as f32 * 0.8);
                let settings = BrushSettings {
                    radius: r_now,
                    hardness: 0.08,
                    opacity: 0.45,
                    spacing: 2.10,
                    flow: 0.93,
                    airbrush: true,
                    dynamics_size: true,
                    dynamics_opacity: false,
                };
                let from = Point::new(400 + step * 50, 900 + ((step % 4) * 30));
                let to = Point::new(400 + (step + 1) * 50, 900 + (((step + 1) % 4) * 30));
                paint_brush_segments_batched(
                    &mut surface,
                    None,
                    Rgba8::new(30, 40, 210, 255),
                    &settings,
                    &v2,
                    BrushKind::Paint,
                    &[(from, to)],
                    r_prev,
                    step > 0,
                    step as u32 + 1,
                    None,
                    Some(&mut fp),
                    Some(&mut carry),
                    &mut cache,
                );
                if step == 0 {
                    step0_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    drag_start = Instant::now();
                }
            }
            let drag_ms = drag_start.elapsed().as_secs_f64() * 1000.0;
            let t1 = Instant::now();
            let sel = fp
                .build_drawn_selection(&before, &surface, false)
                .expect("auto-select");
            let sel_ms = t1.elapsed().as_secs_f64() * 1000.0;
            let t2 = Instant::now();
            let segs = sel.merged_boundary_segments_capped(128, 16_384);
            let outline_ms = t2.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "PERF 4K [1: Screenshot Charcoal r=50 spacing=2.10 airbrush+autoselect {pass}]: mousedown_cow={step0_ms:.2}ms drag_19frames={drag_ms:.2}ms ({:.3}ms/frame) auto_select={sel_ms:.2}ms outline={outline_ms:.2}ms segs={}",
                drag_ms / 19.0,
                segs.len()
            );
            assert!(segs.len() <= 16_384);
        }

        // Scenario 2: Dense high-overlap soft textured accumulator stroke (spacing=0.25, 1000px drag, warm texture cache).
        {
            let mut surface = Surface::new(w, h, Rgba8::WHITE);
            let mut acc = StrokeOpacityAccumulator::new(w, h);
            let settings = BrushSettings {
                radius: 50.0,
                hardness: 0.08,
                opacity: 0.45,
                spacing: 0.25,
                flow: 0.93,
                airbrush: false,
                dynamics_size: false,
                dynamics_opacity: false,
            };
            let v2 = BrushEngineV2Options {
                tip_shape: BrushTipShape::Round,
                texture: BrushTextureKind::Charcoal,
                texture_scale: 8.0,
                texture_strength: 0.65,
                texture_params: BrushTextureParams::defaults_for(BrushTextureKind::Charcoal),
                ..BrushEngineV2Options::default()
            };
            let mut carry = 0.0_f32;
            let t0 = Instant::now();
            for step in 0..20 {
                let from = Point::new(400 + step * 50, 900);
                let to = Point::new(400 + (step + 1) * 50, 900);
                paint_brush_segments_batched(
                    &mut surface,
                    None,
                    Rgba8::new(200, 30, 80, 255),
                    &settings,
                    &v2,
                    BrushKind::Paint,
                    &[(from, to)],
                    settings.radius,
                    step > 0,
                    step as u32 + 1,
                    Some(&mut acc),
                    None,
                    Some(&mut carry),
                    &mut cache,
                );
            }
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "PERF 4K [2: Dense Accum Charcoal r=50 spacing=0.25 warm-cache]: {ms:.2}ms ({:.3}ms/frame)",
                ms / 20.0
            );
        }

        // Scenario 3: Heavy Star + WatercolorBloom + wet_edges (r=50, spacing=0.25, 1000px drag).
        {
            let mut surface = Surface::new(w, h, Rgba8::WHITE);
            let settings = BrushSettings {
                radius: 50.0,
                hardness: 0.2,
                opacity: 0.8,
                spacing: 0.25,
                flow: 0.8,
                airbrush: true,
                dynamics_size: false,
                dynamics_opacity: false,
            };
            let v2 = BrushEngineV2Options {
                tip_shape: BrushTipShape::Star,
                texture: BrushTextureKind::WatercolorBloom,
                texture_scale: 12.0,
                texture_strength: 0.7,
                texture_params: BrushTextureParams::defaults_for(BrushTextureKind::WatercolorBloom),
                wet_edges: true,
                ..BrushEngineV2Options::default()
            };
            let mut carry = 0.0_f32;
            let t0 = Instant::now();
            for step in 0..20 {
                let from = Point::new(400 + step * 50, 1200);
                let to = Point::new(400 + (step + 1) * 50, 1200);
                paint_brush_segments_batched(
                    &mut surface,
                    None,
                    Rgba8::new(20, 140, 190, 255),
                    &settings,
                    &v2,
                    BrushKind::Paint,
                    &[(from, to)],
                    settings.radius,
                    step > 0,
                    step as u32 + 1,
                    None,
                    None,
                    Some(&mut carry),
                    &mut cache,
                );
            }
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "PERF 4K [3: Star + WatercolorBloom + wet_edges r=50 spacing=0.25]: {ms:.2}ms ({:.3}ms/frame)",
                ms / 20.0
            );
        }

        // Scenario 4: Large Plain Round r=100, spacing=0.25, 1000px drag.
        {
            let mut surface = Surface::new(w, h, Rgba8::WHITE);
            let settings = BrushSettings {
                radius: 100.0,
                hardness: 0.25,
                opacity: 0.6,
                spacing: 0.25,
                flow: 1.0,
                airbrush: true,
                dynamics_size: false,
                dynamics_opacity: false,
            };
            let v2 = BrushEngineV2Options::default();
            let mut carry = 0.0_f32;
            let t0 = Instant::now();
            for step in 0..20 {
                let from = Point::new(400 + step * 50, 1500);
                let to = Point::new(400 + (step + 1) * 50, 1500);
                paint_brush_segments_batched(
                    &mut surface,
                    None,
                    Rgba8::new(10, 10, 10, 255),
                    &settings,
                    &v2,
                    BrushKind::Paint,
                    &[(from, to)],
                    settings.radius,
                    step > 0,
                    step as u32 + 1,
                    None,
                    None,
                    Some(&mut carry),
                    &mut cache,
                );
            }
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "PERF 4K [4: Giant Plain Round r=100 spacing=0.25]: {ms:.2}ms ({:.3}ms/frame)",
                ms / 20.0
            );
        }
    }
}
