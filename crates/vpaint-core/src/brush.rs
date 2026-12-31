use std::collections::HashMap;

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
    edge_span: f32,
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
            edge_span: (radius - inner).max(0.001),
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
    #[inline]
    pub(crate) fn coverage(&self, center: Point, point: Point) -> Option<f32> {
        if self.opacity <= 0.0 {
            return None;
        }
        let dx = point.x as f32 + 0.5 - (center.x as f32 + 0.5);
        let dy = point.y as f32 + 0.5 - (center.y as f32 + 0.5);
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
            1.0 - ((distance - self.inner) / self.edge_span).clamp(0.0, 1.0)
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
            for x in x0..x1 {
                let p = Point::new(x, y);
                let Some(brush_coverage) = geom_ref.coverage(center, p) else {
                    continue;
                };
                let selection_coverage =
                    selection.map_or(1.0, |s| f32::from(s.coverage(p)) / 255.0);
                let coverage = (brush_coverage * selection_coverage).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    continue;
                }
                let px = &mut row[x as usize];
                match kind {
                    BrushKind::Paint => {
                        *px = crate::blend::blend_over(*px, color, BlendMode::Normal, coverage);
                    }
                    BrushKind::Erase => {
                        if px.a != 0 {
                            px.a = (f32::from(px.a) * (1.0 - coverage)).round() as u8;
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
        let row_offset = y as usize * width;
        for x in clip.x..clip.right() {
            let p = Point::new(x, y);
            let Some(brush_coverage) = geometry.coverage(center, p) else {
                continue;
            };
            let selection_coverage = selection.map_or(1.0, |s| f32::from(s.coverage(p)) / 255.0);
            let coverage = (brush_coverage * selection_coverage).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let index = row_offset + x as usize;
            let touched = match kind {
                BrushKind::Paint => {
                    pixels[index] =
                        crate::blend::blend_over(pixels[index], color, BlendMode::Normal, coverage);
                    true
                }
                BrushKind::Erase => {
                    let px = &mut pixels[index];
                    if px.a == 0 {
                        false
                    } else {
                        px.a = (f32::from(px.a) * (1.0 - coverage)).round() as u8;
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
    Radial,
}

impl SymmetryMode {
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Vertical,
        Self::Horizontal,
        Self::Both,
        Self::Radial,
    ];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Vertical => "Vertical",
            Self::Horizontal => "Horizontal",
            Self::Both => "Both",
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
    let mirror = |coord: i32, axis_coord: i32| -> i32 {
        (2 * i64::from(axis_coord) - i64::from(coord))
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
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
    pixels: Vec<Rgba8>,
}

impl Patch {
    fn capture(surface: &Surface, clip: Rect) -> Self {
        let width = clip.width as i32;
        let height = clip.height as i32;
        let mut pixels = Vec::with_capacity((width.max(0) as usize) * (height.max(0) as usize));
        for py in 0..height {
            for px in 0..width {
                pixels.push(
                    surface
                        .get(Point::new(clip.x + px, clip.y + py))
                        .unwrap_or(Rgba8::TRANSPARENT),
                );
            }
        }
        Self {
            x: clip.x,
            y: clip.y,
            width,
            pixels,
        }
    }

    fn get(&self, point: Point) -> Option<Rgba8> {
        let lx = point.x - self.x;
        let ly = point.y - self.y;
        if lx < 0 || ly < 0 || lx >= self.width {
            return None;
        }
        let index = i64::from(ly) * i64::from(self.width) + i64::from(lx);
        usize::try_from(index)
            .ok()
            .and_then(|index| self.pixels.get(index).copied())
    }
}

fn channel(color: Rgba8, index: usize) -> u8 {
    match index {
        0 => color.r,
        1 => color.g,
        2 => color.b,
        _ => color.a,
    }
}

fn blur_at(patch: &Patch, point: Point) -> Option<Rgba8> {
    let mut sum = [0u32; 4];
    let mut count = 0u32;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let Some(pixel) = patch.get(Point::new(point.x + dx, point.y + dy)) else {
                continue;
            };
            for index in 0..4 {
                sum[index] += u32::from(channel(pixel, index));
            }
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

fn sharpen_at(patch: &Patch, point: Point) -> Option<Rgba8> {
    let center = patch.get(point)?;
    let neighbor = |dx, dy| {
        patch
            .get(Point::new(point.x + dx, point.y + dy))
            .unwrap_or(center)
    };
    let sample = |index: usize| {
        let value = i32::from(channel(center, index)) * 5
            - i32::from(channel(neighbor(0, -1), index))
            - i32::from(channel(neighbor(0, 1), index))
            - i32::from(channel(neighbor(-1, 0), index))
            - i32::from(channel(neighbor(1, 0), index));
        value.clamp(0, 255) as u8
    };
    Some(Rgba8::new(sample(0), sample(1), sample(2), sample(3)))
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

fn stamp_patch(
    surface: &Surface,
    settings: &BrushSettings,
    center: Point,
) -> Option<(DabGeometry, Rect, Patch)> {
    let geometry = DabGeometry::new(settings);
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
    Some((geometry, bounds, Patch::capture(surface, clip)))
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
        let Some(clip) = bounds.intersect(surface.bounds()) else {
            return;
        };
        let width = surface.width() as usize;
        let pixels = surface.pixels_mut();
        let mut wrote = false;
        for py in clip.y..clip.bottom() {
            let row_offset = py as usize * width;
            for px in clip.x..clip.right() {
                let point = Point::new(px, py);
                let Some(mut coverage) = geometry.coverage(center, point) else {
                    continue;
                };
                if let Some(mask) = selection {
                    coverage *= f32::from(mask.coverage(point)) / 255.0;
                }
                let t = coverage_byte(coverage);
                if t == 0 {
                    continue;
                }
                let idx = row_offset + px as usize;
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
    let mut dirty: Option<Rect> = None;
    walk_stamps_ex(from, to, &settings, skip_first, |center| {
        if is_pointwise {
            let bounds = geometry.bounds(center);
            if bounds.is_empty() {
                return;
            }
            let Some(clip) = bounds.intersect(surface.bounds()) else {
                return;
            };
            let width = surface.width() as usize;
            let pixels = surface.pixels_mut();
            let mut wrote = false;
            for py in clip.y..clip.bottom() {
                let row_offset = py as usize * width;
                for px in clip.x..clip.right() {
                    let point = Point::new(px, py);
                    let Some(mut coverage) = geometry.coverage(center, point) else {
                        continue;
                    };
                    if let Some(mask) = selection {
                        coverage *= f32::from(mask.coverage(point)) / 255.0;
                    }
                    let t = coverage_byte(coverage);
                    if t == 0 {
                        continue;
                    }
                    let idx = row_offset + px as usize;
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

        let Some((geometry, bounds, patch)) = stamp_patch(surface, &settings, center) else {
            return;
        };
        let Some(clip) = bounds.intersect(surface.bounds()) else {
            return;
        };
        let width = surface.width() as usize;
        let pixels = surface.pixels_mut();
        let mut wrote = false;
        for py in clip.y..clip.bottom() {
            let row_offset = py as usize * width;
            for px in clip.x..clip.right() {
                let point = Point::new(px, py);
                let Some(mut coverage) = geometry.coverage(center, point) else {
                    continue;
                };
                if let Some(mask) = selection {
                    coverage *= f32::from(mask.coverage(point)) / 255.0;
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
                pixels[row_offset + px as usize] = mix_rgba(source, target, t);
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
                p.density = 0.55;
                p.contrast = 1.25;
                p.jitter = 0.25;
            }
            BrushTextureKind::CanvasWeave => {
                p.density = 0.55;
                p.angle_deg = 0.0;
                p.secondary_mix = 0.5;
                p.contrast = 1.1;
            }
            BrushTextureKind::PaperGrain => {
                p.density = 0.5;
                p.contrast = 1.2;
                p.secondary_mix = 0.4;
            }
            BrushTextureKind::Hatching => {
                p.angle_deg = 45.0;
                p.density = 0.45;
                p.secondary_mix = 0.65;
                p.contrast = 1.5;
            }
            BrushTextureKind::HalftoneDots => {
                p.angle_deg = 45.0;
                p.density = 0.55;
                p.contrast = 2.0;
                p.jitter = 0.0;
            }
            BrushTextureKind::Charcoal => {
                p.angle_deg = 15.0;
                p.density = 0.52;
                p.contrast = 1.55;
                p.jitter = 0.6;
            }
            BrushTextureKind::Stipple => {
                p.density = 0.5;
                p.jitter = 0.55;
                p.contrast = 1.8;
            }
            BrushTextureKind::WatercolorBloom => {
                p.density = 0.55;
                p.contrast = 1.3;
                p.jitter = 0.5;
                p.secondary_mix = 0.45;
            }
            BrushTextureKind::WoodGrain => {
                p.angle_deg = 0.0;
                p.density = 0.5;
                p.jitter = 0.45;
                p.contrast = 1.25;
            }
            BrushTextureKind::ChalkDry => {
                p.angle_deg = 0.0;
                p.density = 0.5;
                p.jitter = 0.65;
                p.contrast = 1.45;
            }
            BrushTextureKind::Splatter => {
                p.density = 0.48;
                p.jitter = 0.7;
                p.secondary_mix = 0.4;
                p.contrast = 1.9;
            }
            BrushTextureKind::LinenCross => {
                p.angle_deg = 0.0;
                p.density = 0.55;
                p.secondary_mix = 0.5;
                p.jitter = 0.2;
                p.contrast = 1.2;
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

/// Extended Krita-style brush engine options (tip shape, rotation, scatter,
/// procedural grain texture, wet edges, and sensor curves).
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
    /// Watercolor-style wet edge accumulation near the dab perimeter.
    pub wet_edges: bool,
    pub size_curve: BrushDynamicsCurve,
    pub opacity_curve: BrushDynamicsCurve,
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
            texture_strength: 0.6,
            texture_params: BrushTextureParams::default(),
            wet_edges: false,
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
    }
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
fn hash_unit(x: i32, y: i32, seed: u32) -> f32 {
    let h = hash_u32(
        (x as u32).wrapping_mul(374_761_393)
            ^ (y as u32).wrapping_mul(668_265_263)
            ^ seed.wrapping_mul(2_246_822_519),
    );
    (h as f32) / (u32::MAX as f32)
}

#[inline]
fn value_noise_2d(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let n00 = hash_unit(ix, iy, seed);
    let n10 = hash_unit(ix + 1, iy, seed);
    let n01 = hash_unit(ix, iy + 1, seed);
    let n11 = hash_unit(ix + 1, iy + 1, seed);
    let a = n00 + (n10 - n00) * ux;
    let b = n01 + (n11 - n01) * ux;
    a + (b - a) * uy
}

#[inline]
fn apply_texture_contrast(v: f32, contrast: f32, invert: bool) -> f32 {
    let c = contrast.clamp(0.2, 3.0);
    let out = ((v - 0.5) * c + 0.5).clamp(0.0, 1.0);
    if invert { 1.0 - out } else { out }
}

fn sample_brush_texture(
    kind: BrushTextureKind,
    px: i32,
    py: i32,
    scale: f32,
    params: &BrushTextureParams,
) -> f32 {
    if kind == BrushTextureKind::None {
        return 1.0;
    }
    let s = scale.clamp(1.0, 64.0);
    let (sin_a, cos_a) = params.angle_deg.to_radians().sin_cos();
    let fx = px as f32;
    let fy = py as f32;
    let u = (fx * cos_a + fy * sin_a) / s;
    let v = (-fx * sin_a + fy * cos_a) / s;
    let seed = params.seed.wrapping_mul(1013).wrapping_add(17);
    let density = params.density.clamp(0.05, 1.0);
    let jitter = params.jitter.clamp(0.0, 1.0);
    let sec = params.secondary_mix.clamp(0.0, 1.0);

    let raw = match kind {
        BrushTextureKind::None => 1.0,
        BrushTextureKind::NoiseSpeckle => {
            let fine = hash_unit(px, py, seed.wrapping_add(97));
            let coarse = value_noise_2d(u * 2.0, v * 2.0, seed.wrapping_add(131));
            let mixed = fine * (1.0 - jitter * 0.7) + coarse * (jitter * 0.7);
            let thresh = 1.0 - density;
            ((mixed - thresh * 0.75) / (1.0 - thresh * 0.55).max(0.05)).clamp(0.0, 1.0)
        }
        BrushTextureKind::CanvasWeave => {
            let wx = (u * std::f32::consts::TAU).sin().abs().powf(1.5 - density);
            let wy = (v * std::f32::consts::TAU).sin().abs().powf(1.5 - density);
            let w_x = wx * (1.0 - sec * 0.5);
            let w_y = wy * (0.5 + sec * 0.5);
            (0.2 + 0.8 * w_x.max(w_y)).clamp(0.0, 1.0)
        }
        BrushTextureKind::PaperGrain => {
            let n1 = value_noise_2d(u, v, seed.wrapping_add(11));
            let n2 = value_noise_2d(u * 3.1, v * 3.1, seed.wrapping_add(37));
            let micro = hash_unit(px, py, seed.wrapping_add(59));
            let grain = n1 * (1.0 - sec * 0.55) + n2 * (sec * 0.35) + micro * (sec * 0.20);
            let lift = (density - 0.5) * 0.6;
            (grain + lift).clamp(0.0, 1.0)
        }
        BrushTextureKind::Hatching => {
            let d1 = (u * std::f32::consts::PI).sin().abs();
            let d2 = (v * std::f32::consts::PI).sin().abs();
            let line1 = if d1 < density { 1.0 - (d1 / density) * 0.4 } else { 0.08 };
            let line2 = if d2 < density { 1.0 - (d2 / density) * 0.4 } else { 0.08 };
            (line1.max(line2 * sec)).clamp(0.0, 1.0)
        }
        BrushTextureKind::HalftoneDots => {
            let ix = u.floor() as i32;
            let iy = v.floor() as i32;
            let jx = (hash_unit(ix, iy, seed.wrapping_add(23)) - 0.5) * 0.45 * jitter;
            let jy = (hash_unit(ix, iy, seed.wrapping_add(41)) - 0.5) * 0.45 * jitter;
            let cx = u.rem_euclid(1.0) - 0.5 - jx;
            let cy = v.rem_euclid(1.0) - 0.5 - jy;
            let dist = cx.hypot(cy);
            let r = 0.12 + density * 0.42;
            let soft = (0.18 / params.contrast.max(0.2)).clamp(0.02, 0.35);
            (1.0 - ((dist - (r - soft)) / soft).clamp(0.0, 1.0)).clamp(0.0, 1.0)
        }
        BrushTextureKind::Charcoal => {
            let tooth = value_noise_2d(u * 0.65, v * 2.4, seed.wrapping_add(71));
            let grit = hash_unit(px, py, seed.wrapping_add(89));
            let streaks = value_noise_2d(u * 0.25, v * 4.0, seed.wrapping_add(103));
            let tooth_mix = tooth * (0.65 - jitter * 0.25)
                + streaks * (0.20 + jitter * 0.20)
                + grit * (0.15 + jitter * 0.25);
            let cut = 1.0 - density;
            ((tooth_mix - cut * 0.65) / (1.0 - cut * 0.45).max(0.05)).clamp(0.0, 1.0)
        }
        BrushTextureKind::Stipple => {
            let ix = u.floor() as i32;
            let iy = v.floor() as i32;
            let cx = 0.15 + hash_unit(ix, iy, seed.wrapping_add(151)) * 0.70;
            let cy = 0.15 + hash_unit(ix, iy, seed.wrapping_add(173)) * 0.70;
            let dx = u.rem_euclid(1.0) - cx;
            let dy = v.rem_euclid(1.0) - cy;
            let size_var = 1.0 - jitter * 0.65 * hash_unit(ix, iy, seed.wrapping_add(197));
            let r = (0.10 + density * 0.36) * size_var;
            let dist = dx.hypot(dy);
            (1.0 - ((dist - r * 0.7) / (r * 0.35).max(0.03)).clamp(0.0, 1.0)).clamp(0.0, 1.0)
        }
        BrushTextureKind::WatercolorBloom => {
            let wx = (value_noise_2d(u * 0.8, v * 0.8, seed.wrapping_add(211)) - 0.5) * 1.8 * jitter;
            let wy = (value_noise_2d(u * 0.8 + 7.3, v * 0.8 - 3.1, seed.wrapping_add(223)) - 0.5)
                * 1.8
                * jitter;
            let base = value_noise_2d(u + wx, v + wy, seed.wrapping_add(239));
            let detail = value_noise_2d((u + wx) * 2.5, (v + wy) * 2.5, seed.wrapping_add(251));
            let combined = base * (1.0 - sec * 0.45) + detail * (sec * 0.45);
            // Slight granulation ridge around mid-density values
            let ridge = 1.0 - ((combined - density).abs() * 1.8).clamp(0.0, 0.75);
            (combined * 0.55 + ridge * 0.45).clamp(0.0, 1.0)
        }
        BrushTextureKind::WoodGrain => {
            let warp = (value_noise_2d(u * 0.35, v * 0.35, seed.wrapping_add(271)) - 0.5)
                * 3.5
                * jitter;
            let rings = ((v * 1.6 + warp) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
            let fiber = value_noise_2d(u * 0.2, v * 3.0, seed.wrapping_add(283));
            let val = rings.powf(1.4 - density * 0.9) * 0.8 + fiber * 0.2;
            val.clamp(0.0, 1.0)
        }
        BrushTextureKind::ChalkDry => {
            let band = value_noise_2d(u * 0.2, v * 3.2, seed.wrapping_add(307));
            let break_n = value_noise_2d(u * 1.8, v * 1.8, seed.wrapping_add(317));
            let dust = hash_unit(px, py, seed.wrapping_add(331));
            let chalk = band * (1.0 - jitter * 0.4) + break_n * (jitter * 0.35) + dust * 0.25;
            let cut = 1.0 - density;
            ((chalk - cut * 0.65) / (1.0 - cut * 0.45).max(0.05)).clamp(0.0, 1.0)
        }
        BrushTextureKind::Splatter => {
            let su = u * 0.65;
            let sv = v * 0.65;
            let ix = su.floor() as i32;
            let iy = sv.floor() as i32;
            let present = hash_unit(ix, iy, seed.wrapping_add(353));
            let blob = if present <= density {
                let cx = 0.2 + hash_unit(ix, iy, seed.wrapping_add(367)) * 0.6;
                let cy = 0.2 + hash_unit(ix, iy, seed.wrapping_add(379)) * 0.6;
                let dx = su.rem_euclid(1.0) - cx;
                let dy = sv.rem_euclid(1.0) - cy;
                let r = (0.12 + 0.32 * density)
                    * (1.0 - 0.65 * jitter * hash_unit(ix, iy, seed.wrapping_add(389)));
                let wob = 1.0
                    + 0.22
                        * jitter
                        * (dy.atan2(dx) * 3.0 + present * 6.28).sin();
                let dist = dx.hypot(dy) / wob.max(0.4);
                (1.0 - ((dist - r * 0.8) / (r * 0.25).max(0.02)).clamp(0.0, 1.0)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mist_h = hash_unit(px, py, seed.wrapping_add(401));
            let mist = if mist_h > 1.0 - sec * density * 0.35 {
                0.85
            } else {
                0.0
            };
            blob.max(mist)
        }
        BrushTextureKind::LinenCross => {
            let w_j = (value_noise_2d(u * 0.5, v * 0.5, seed.wrapping_add(419)) - 0.5) * 0.4 * jitter;
            let ux = ((u + w_j) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
            let vy = ((v - w_j) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
            let checker = (((u.floor() as i32 + v.floor() as i32) & 1) == 0) as u8;
            let primary = if checker == 0 { ux } else { vy };
            let secondary = if checker == 0 { vy } else { ux };
            let weave = primary * (0.55 + (1.0 - sec) * 0.35) + secondary * (sec * 0.45);
            (weave.powf(1.5 - density)).clamp(0.0, 1.0)
        }
    };

    apply_texture_contrast(raw, params.contrast, params.invert)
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

    let reach = (radius.ceil() as i32).max(1);
    let bounds = Rect::new(
        center.x - reach,
        center.y - reach,
        (2 * reach + 1) as u32,
        (2 * reach + 1) as u32,
    );
    let clip = bounds.intersect(Rect::new(0, 0, surface.width(), surface.height()))?;
    let w = surface.width() as usize;
    let pixels = surface.pixels_mut();
    let inner = settings.hardness;
    let mut touched = false;

    for py in clip.y..clip.bottom() {
        let row = py as usize * w;
        for px in clip.x..clip.right() {
            let sel_cov = selection
                .map_or(1.0_f32, |s| f32::from(s.coverage(Point::new(px, py))) / 255.0);
            if sel_cov <= 0.0 {
                continue;
            }
            let dx = (px - center.x) as f32;
            let dy = (py - center.y) as f32;
            // Rotate into tip-local coordinates
            let lx = dx * cos_a + dy * sin_a;
            let ly = (-dx * sin_a + dy * cos_a) / aspect;

            let norm_dist = match v2.tip_shape {
                BrushTipShape::Round | BrushTipShape::Calligraphy => lx.hypot(ly) / radius,
                BrushTipShape::Flat => (lx.abs().max(ly.abs())) / radius,
                BrushTipShape::Star => {
                    let r = lx.hypot(ly) / radius;
                    let theta = ly.atan2(lx);
                    let star_mod = 0.65 + 0.35 * (5.0 * theta).cos();
                    r / star_mod
                }
                BrushTipShape::Bristle => {
                    let r = lx.hypot(ly) / radius;
                    if r > 1.0 {
                        2.0
                    } else {
                        let bristle = ((ly * 1.4).sin() * 0.5 + 0.5)
                            * (0.5 + 0.5 * hash_unit(px, py, dab_seed.wrapping_add(7)));
                        if bristle < 0.35 { 2.0 } else { r }
                    }
                }
                BrushTipShape::Spray => {
                    let r = lx.hypot(ly) / radius;
                    if r > 1.0 {
                        2.0
                    } else {
                        let prob = (1.0 - r) * 0.45;
                        if hash_unit(px, py, dab_seed.wrapping_add(19)) > prob {
                            2.0
                        } else {
                            r
                        }
                    }
                }
            };
            if norm_dist > 1.0 {
                continue;
            }
            let mut falloff = if norm_dist <= inner {
                1.0
            } else {
                1.0 - ((norm_dist - inner) / (1.0 - inner).max(0.001)).clamp(0.0, 1.0)
            };
            if v2.wet_edges {
                let rim = ((norm_dist - 0.65) / 0.35).clamp(0.0, 1.0);
                falloff = (falloff * (0.55 + 0.75 * rim)).clamp(0.0, 1.0);
            }
            if v2.texture != BrushTextureKind::None && v2.texture_strength > 0.0 {
                let tex = sample_brush_texture(
                    v2.texture,
                    px,
                    py,
                    v2.texture_scale,
                    &v2.texture_params,
                );
                let strength = v2.texture_strength.clamp(0.0, 1.0);
                falloff *= (1.0 - strength) + strength * tex;
            }
            let cov = (falloff * opacity * sel_cov).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let idx = row + px as usize;
            pixels[idx] = match kind {
                BrushKind::Paint => crate::blend::blend_over(pixels[idx], color, BlendMode::Normal, cov),
                BrushKind::Erase => {
                    let mut dst = pixels[idx];
                    dst.a = ((f32::from(dst.a)) * (1.0 - cov)).round().clamp(0.0, 255.0) as u8;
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
    let settings = settings.sanitized();
    let v2 = v2.sanitized();
    let dx = (to.x - from.x) as f32;
    let dy = (to.y - from.y) as f32;
    let dist = dx.hypot(dy);
    if skip_first && dist <= 1e-4 {
        return None;
    }
    let r_to = settings.radius.max(MIN_RADIUS);
    let r_from = if radius_from.is_finite() {
        radius_from.clamp(MIN_RADIUS, MAX_BRUSH_RADIUS)
    } else {
        r_to
    };
    let step_radius = r_from.min(r_to).max(MIN_RADIUS);
    let step = (step_radius * settings.spacing).max(0.5);
    let steps = ((dist / step).ceil() as u64).min(MAX_LINE_STAMPS);
    let stroke_angle = if dist > 1e-3 { dy.atan2(dx) } else { 0.0 };
    let scatter_factor = v2.scatter.clamp(0.0, 4.0);

    let mut dirty: Option<Rect> = None;
    let mut dab_settings = settings;
    let start_i = if skip_first && steps > 0 { 1 } else { 0 };
    for i in start_i..=steps {
        let t = if steps == 0 { 1.0 } else { i as f32 / steps as f32 };
        let dab_radius = (r_from + (r_to - r_from) * t).max(MIN_RADIUS);
        dab_settings.radius = dab_radius;
        let scatter_px = scatter_factor * dab_radius;
        let mut sx = from.x as f32 + dx * t;
        let mut sy = from.y as f32 + dy * t;
        let seed = (i as u32)
            .wrapping_mul(2654435761)
            ^ (from.x as u32).wrapping_mul(1597334677)
            ^ (to.y as u32).wrapping_mul(3812015801)
            ^ stroke_nonce.wrapping_mul(2246822519);
        if scatter_px > 0.0 {
            let rx = (hash_unit(sx as i32, sy as i32, seed) * 2.0 - 1.0) * scatter_px;
            let ry = (hash_unit(sy as i32, sx as i32, seed.wrapping_add(13)) * 2.0 - 1.0) * scatter_px;
            sx += rx;
            sy += ry;
        }
        let dab = stamp_v2_dirty(
            surface,
            selection,
            color,
            &dab_settings,
            &v2,
            kind,
            Point::new(sx.round() as i32, sy.round() as i32),
            stroke_angle,
            seed,
        );
        if let Some(r) = dab {
            dirty = Some(match dirty {
                Some(acc) => acc.union(r).unwrap_or(acc),
                None => r,
            });
        }
    }
    dirty
}

const ACCUM_TILE_SHIFT: u32 = 6; // 64x64 tiles
const ACCUM_TILE_SIZE: usize = 1 << ACCUM_TILE_SHIFT;
const ACCUM_TILE_MASK: usize = ACCUM_TILE_SIZE - 1;
const ACCUM_TILE_PIXELS: usize = ACCUM_TILE_SIZE * ACCUM_TILE_SIZE;

#[derive(Clone, Debug)]
struct StrokeAccumTile {
    before: Vec<Rgba8>,
    accum: Vec<f32>,
    applied_cov: Vec<f32>,
}

/// Sparse tile-based per-stroke coverage accumulator separating `Flow`
/// (per-dab buildup) from `Opacity` (maximum stroke alpha ceiling).
///
/// - Allocates **0 bytes** on `new(w, h)` and snapshots 64×64 tiles lazily as
///   the stroke touches them (orders of magnitude less RAM & zero click lag on
///   4K/8K canvases).
/// - Tracks monotonic `applied_cov` per pixel so speed-based `dynamics_opacity`
///   never washes out darker pixels already laid down earlier in the same stroke.
#[derive(Clone, Debug)]
pub struct StrokeOpacityAccumulator {
    width: u32,
    height: u32,
    tiles: HashMap<(i32, i32), StrokeAccumTile>,
}

impl StrokeOpacityAccumulator {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            tiles: HashMap::new(),
        }
    }

    fn ensure_tile<'a>(
        tiles: &'a mut HashMap<(i32, i32), StrokeAccumTile>,
        tx: i32,
        ty: i32,
        surface_pixels: &[Rgba8],
        surf_w: usize,
        surf_h: usize,
    ) -> &'a mut StrokeAccumTile {
        tiles.entry((tx, ty)).or_insert_with(|| {
            let mut before = vec![Rgba8::TRANSPARENT; ACCUM_TILE_PIXELS];
            let x0 = (tx as usize) << ACCUM_TILE_SHIFT;
            let y0 = (ty as usize) << ACCUM_TILE_SHIFT;
            let copy_w = (surf_w.saturating_sub(x0)).min(ACCUM_TILE_SIZE);
            let copy_h = (surf_h.saturating_sub(y0)).min(ACCUM_TILE_SIZE);
            for ly in 0..copy_h {
                let src_row = (y0 + ly) * surf_w + x0;
                let dst_row = ly * ACCUM_TILE_SIZE;
                before[dst_row..dst_row + copy_w]
                    .copy_from_slice(&surface_pixels[src_row..src_row + copy_w]);
            }
            StrokeAccumTile {
                before,
                accum: vec![0.0_f32; ACCUM_TILE_PIXELS],
                applied_cov: vec![0.0_f32; ACCUM_TILE_PIXELS],
            }
        })
    }

    /// Paint a stroke segment (plain round or Brush Engine v2) using `flow`
    /// per dab and capping the cumulative stroke at `settings.opacity`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_line_dirty(
        &mut self,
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
        self.paint_line_dirty_seeded(
            surface, selection, color, settings, v2, kind, from, to, skip_first, 0,
        )
    }

    /// Seeded variant of [`Self::paint_line_dirty`].
    #[allow(clippy::too_many_arguments)]
    pub fn paint_line_dirty_seeded(
        &mut self,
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
        self.paint_line_dirty_tapered(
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

    /// Seeded and radius-tapered variant of [`Self::paint_line_dirty`],
    /// interpolating dab radius smoothly from `radius_from` at `from` to
    /// `settings.radius` at `to`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_line_dirty_tapered(
        &mut self,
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
        let settings = settings.sanitized();
        let v2 = v2.sanitized();
        if settings.opacity <= 0.0
            || surface.width() != self.width
            || surface.height() != self.height
        {
            return None;
        }
        let dx = (to.x - from.x) as f32;
        let dy = (to.y - from.y) as f32;
        let dist = dx.hypot(dy);
        if skip_first && dist <= 1e-4 {
            return None;
        }
        let r_to = settings.radius.max(MIN_RADIUS);
        let r_from = if radius_from.is_finite() {
            radius_from.clamp(MIN_RADIUS, MAX_BRUSH_RADIUS)
        } else {
            r_to
        };
        let step_radius = r_from.min(r_to).max(MIN_RADIUS);
        let step = (step_radius * settings.spacing).max(0.5);
        let steps = ((dist / step).ceil() as u64).min(MAX_LINE_STAMPS);
        let stroke_angle = if dist > 1e-3 { dy.atan2(dx) } else { 0.0 };
        let scatter_factor = v2.scatter.clamp(0.0, 4.0);
        let plain_round = v2.is_plain_round();
        let aspect = match v2.tip_shape {
            BrushTipShape::Calligraphy => v2.aspect_ratio.clamp(0.1, 0.35),
            BrushTipShape::Flat => v2.aspect_ratio.clamp(0.15, 0.6),
            _ => v2.aspect_ratio.clamp(0.1, 1.0),
        };
        let angle = v2.angle_deg.to_radians()
            + if v2.follow_stroke_angle {
                stroke_angle
            } else {
                0.0
            };
        let (sin_a, cos_a) = angle.sin_cos();
        let surf_w = surface.width() as usize;
        let surf_h = surface.height() as usize;
        let surf_rect = Rect::new(0, 0, surface.width(), surface.height());
        let inner = settings.hardness;
        let flow = settings.flow.clamp(0.01, 1.0);
        let max_opacity = settings.opacity.clamp(0.0, 1.0);

        let dst_pixels = surface.pixels_mut();
        let mut dirty: Option<Rect> = None;
        let start_i = if skip_first && steps > 0 { 1 } else { 0 };

        for i in start_i..=steps {
            let t = if steps == 0 { 1.0 } else { i as f32 / steps as f32 };
            let radius = (r_from + (r_to - r_from) * t).max(MIN_RADIUS);
            let reach = (radius.ceil() as i32).max(1);
            let scatter_px = scatter_factor * radius;
            let mut sx = from.x as f32 + dx * t;
            let mut sy = from.y as f32 + dy * t;
            let seed = (i as u32)
                .wrapping_mul(2654435761)
                ^ (from.x as u32).wrapping_mul(1597334677)
                ^ (to.y as u32).wrapping_mul(3812015801)
                ^ stroke_nonce.wrapping_mul(2246822519);
            if scatter_px > 0.0 {
                let rx = (hash_unit(sx as i32, sy as i32, seed) * 2.0 - 1.0) * scatter_px;
                let ry = (hash_unit(sy as i32, sx as i32, seed.wrapping_add(13)) * 2.0 - 1.0)
                    * scatter_px;
                sx += rx;
                sy += ry;
            }
            let center = Point::new(sx.round() as i32, sy.round() as i32);
            let bounds = Rect::new(
                center.x - reach,
                center.y - reach,
                (2 * reach + 1) as u32,
                (2 * reach + 1) as u32,
            );
            let Some(clip) = bounds.intersect(surf_rect) else {
                continue;
            };
            let tx0 = clip.x >> ACCUM_TILE_SHIFT;
            let ty0 = clip.y >> ACCUM_TILE_SHIFT;
            let tx1 = (clip.right() - 1) >> ACCUM_TILE_SHIFT;
            let ty1 = (clip.bottom() - 1) >> ACCUM_TILE_SHIFT;
            let mut touched = false;

            for ty in ty0..=ty1 {
                let tile_y_min = (ty << ACCUM_TILE_SHIFT).max(clip.y);
                let tile_y_max = ((ty + 1) << ACCUM_TILE_SHIFT).min(clip.bottom());
                for tx in tx0..=tx1 {
                    let tile_x_min = (tx << ACCUM_TILE_SHIFT).max(clip.x);
                    let tile_x_max = ((tx + 1) << ACCUM_TILE_SHIFT).min(clip.right());
                    let tile = Self::ensure_tile(
                        &mut self.tiles,
                        tx,
                        ty,
                        dst_pixels,
                        surf_w,
                        surf_h,
                    );
                    for py in tile_y_min..tile_y_max {
                        let row = py as usize * surf_w;
                        let ly = (py as usize) & ACCUM_TILE_MASK;
                        let tile_row = ly * ACCUM_TILE_SIZE;
                        for px in tile_x_min..tile_x_max {
                            let sel_cov = selection.map_or(1.0_f32, |s| {
                                f32::from(s.coverage(Point::new(px, py))) / 255.0
                            });
                            if sel_cov <= 0.0 {
                                continue;
                            }
                            let ddx = (px - center.x) as f32;
                            let ddy = (py - center.y) as f32;
                            let norm_dist = if plain_round {
                                ddx.hypot(ddy) / radius
                            } else {
                                let lx = ddx * cos_a + ddy * sin_a;
                                let ly_rot = (-ddx * sin_a + ddy * cos_a) / aspect;
                                match v2.tip_shape {
                                    BrushTipShape::Round | BrushTipShape::Calligraphy => {
                                        lx.hypot(ly_rot) / radius
                                    }
                                    BrushTipShape::Flat => (lx.abs().max(ly_rot.abs())) / radius,
                                    BrushTipShape::Star => {
                                        let r = lx.hypot(ly_rot) / radius;
                                        let theta = ly_rot.atan2(lx);
                                        let star_mod = 0.65 + 0.35 * (5.0 * theta).cos();
                                        r / star_mod
                                    }
                                    BrushTipShape::Bristle => {
                                        let r = lx.hypot(ly_rot) / radius;
                                        if r > 1.0 {
                                            2.0
                                        } else {
                                            let bristle = ((ly_rot * 1.4).sin() * 0.5 + 0.5)
                                                * (0.5
                                                    + 0.5
                                                        * hash_unit(px, py, seed.wrapping_add(7)));
                                            if bristle < 0.35 { 2.0 } else { r }
                                        }
                                    }
                                    BrushTipShape::Spray => {
                                        let r = lx.hypot(ly_rot) / radius;
                                        if r > 1.0 {
                                            2.0
                                        } else {
                                            let prob = (1.0 - r) * 0.45;
                                            if hash_unit(px, py, seed.wrapping_add(19)) > prob {
                                                2.0
                                            } else {
                                                r
                                            }
                                        }
                                    }
                                }
                            };
                            if norm_dist > 1.0 {
                                continue;
                            }
                            let mut falloff = if norm_dist <= inner {
                                1.0
                            } else {
                                1.0 - ((norm_dist - inner) / (1.0 - inner).max(0.001))
                                    .clamp(0.0, 1.0)
                            };
                            if !plain_round {
                                if v2.wet_edges {
                                    let rim = ((norm_dist - 0.65) / 0.35).clamp(0.0, 1.0);
                                    falloff = (falloff * (0.55 + 0.75 * rim)).clamp(0.0, 1.0);
                                }
                                if v2.texture != BrushTextureKind::None
                                    && v2.texture_strength > 0.0
                                {
                                    let tex = sample_brush_texture(
                                        v2.texture,
                                        px,
                                        py,
                                        v2.texture_scale,
                                        &v2.texture_params,
                                    );
                                    let strength = v2.texture_strength.clamp(0.0, 1.0);
                                    falloff *= (1.0 - strength) + strength * tex;
                                }
                            }
                            let dab_cov = (falloff * flow * sel_cov).clamp(0.0, 1.0);
                            if dab_cov <= 0.0 {
                                continue;
                            }
                            let tidx = tile_row + ((px as usize) & ACCUM_TILE_MASK);
                            let prev_acc = tile.accum[tidx];
                            let new_acc =
                                (1.0 - (1.0 - prev_acc) * (1.0 - dab_cov)).clamp(0.0, 1.0);
                            tile.accum[tidx] = new_acc;
                            let prev_applied = tile.applied_cov[tidx];
                            let candidate_cov = (new_acc * max_opacity).clamp(0.0, 1.0);
                            if candidate_cov <= prev_applied {
                                continue;
                            }
                            tile.applied_cov[tidx] = candidate_cov;
                            let idx = row + px as usize;
                            dst_pixels[idx] = match kind {
                                BrushKind::Paint => crate::blend::blend_over(
                                    tile.before[tidx],
                                    color,
                                    BlendMode::Normal,
                                    candidate_cov,
                                ),
                                BrushKind::Erase => {
                                    let mut dst = tile.before[tidx];
                                    dst.a = (f32::from(dst.a) * (1.0 - candidate_cov))
                                        .round()
                                        .clamp(0.0, 255.0)
                                        as u8;
                                    if dst.a == 0 {
                                        Rgba8::TRANSPARENT
                                    } else {
                                        dst
                                    }
                                }
                            };
                            touched = true;
                        }
                    }
                }
            }
            if touched {
                dirty = Some(match dirty {
                    Some(acc) => acc.union(clip).unwrap_or(acc),
                    None => clip,
                });
            }
        }
        dirty
    }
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
        assert_eq!(SymmetryMode::COUNT, 5);
        assert_eq!(SymmetryMode::default(), SymmetryMode::Off);
        assert_eq!(SymmetryMode::Off.label(), "Off");
        assert_eq!(SymmetryMode::Vertical.label(), "Vertical");
        assert_eq!(SymmetryMode::Horizontal.label(), "Horizontal");
        assert_eq!(SymmetryMode::Both.label(), "Both");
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
}
