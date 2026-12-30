//! Healing/spot repair: weighted clone from a source region, preserving alpha.

use crate::{
    brush::{BrushSettings, DabGeometry},
    color::Rgba8,
    geom::{Point, Rect},
    selection::Selection,
    surface::Surface,
};

/// Apply one healing dab. The source is sampled through `source - target` and
/// blended with the existing destination by falloff × opacity × strength ×
/// selection coverage.
#[allow(clippy::too_many_arguments)]
pub fn healing_stamp(
    surface: &mut Surface,
    selection: Option<&Selection>,
    source: &Surface,
    source_origin: Point,
    target: Point,
    settings: &BrushSettings,
    strength: f32,
) -> Option<Rect> {
    let geometry = DabGeometry::new(settings);
    let offset_x = i64::from(source_origin.x) - i64::from(target.x);
    let offset_y = i64::from(source_origin.y) - i64::from(target.y);
    healing_stamp_offset(
        surface, selection, source, offset_x, offset_y, target, &geometry, strength,
    )
}

#[allow(clippy::too_many_arguments)]
fn healing_stamp_offset(
    surface: &mut Surface,
    selection: Option<&Selection>,
    source: &Surface,
    offset_x: i64,
    offset_y: i64,
    target: Point,
    geometry: &DabGeometry,
    strength: f32,
) -> Option<Rect> {
    if surface.is_empty() || source.is_empty() {
        return None;
    }
    let strength = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        0.8
    };
    let clip = geometry.bounds(target).intersect(surface.bounds())?;
    let width = surface.width() as usize;
    let pixels = surface.pixels_mut();
    let mut dirty_min_x = i32::MAX;
    let mut dirty_max_x = i32::MIN;
    let mut dirty_min_y = i32::MAX;
    let mut dirty_max_y = i32::MIN;
    for y in clip.y..clip.bottom() {
        let row_offset = y as usize * width;
        for x in clip.x..clip.right() {
            let point = Point::new(x, y);
            let Some(coverage) = geometry.coverage(target, point) else {
                continue;
            };
            let selection_cov = match selection {
                Some(mask) => {
                    let cov = mask.coverage(point);
                    if cov == 0 {
                        continue;
                    }
                    f32::from(cov) / 255.0
                }
                None => 1.0,
            };
            let source_x = i64::from(x) + offset_x;
            let source_y = i64::from(y) + offset_y;
            if source_x < i32::MIN as i64
                || source_x > i32::MAX as i64
                || source_y < i32::MIN as i64
                || source_y > i32::MAX as i64
            {
                continue;
            }
            let Some(sample) = source.get(Point::new(source_x as i32, source_y as i32)) else {
                continue;
            };
            let idx = row_offset + x as usize;
            let original = pixels[idx];
            let amount = (coverage * strength * selection_cov).clamp(0.0, 1.0);
            let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
            let updated = Rgba8::new(
                mix(original.r, sample.r),
                mix(original.g, sample.g),
                mix(original.b, sample.b),
                original.a,
            );
            if updated != original {
                pixels[idx] = updated;
                dirty_min_x = dirty_min_x.min(x);
                dirty_max_x = dirty_max_x.max(x);
                dirty_min_y = dirty_min_y.min(y);
                dirty_max_y = dirty_max_y.max(y);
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

#[allow(clippy::too_many_arguments)]
pub fn healing_line(
    surface: &mut Surface,
    selection: Option<&Selection>,
    source: &Surface,
    source_origin: Point,
    from: Point,
    to: Point,
    settings: &BrushSettings,
    strength: f32,
) -> Option<Rect> {
    healing_line_impl(
        surface,
        selection,
        source,
        source_origin,
        from,
        to,
        settings,
        strength,
        false,
    )
}

/// Like [`healing_line`], but skips stamping `from` when `from != to` so
/// consecutive drag segments never double-stamp the shared joint.
#[allow(clippy::too_many_arguments)]
pub fn healing_line_continue(
    surface: &mut Surface,
    selection: Option<&Selection>,
    source: &Surface,
    source_origin: Point,
    from: Point,
    to: Point,
    settings: &BrushSettings,
    strength: f32,
) -> Option<Rect> {
    healing_line_impl(
        surface,
        selection,
        source,
        source_origin,
        from,
        to,
        settings,
        strength,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn healing_line_impl(
    surface: &mut Surface,
    selection: Option<&Selection>,
    source: &Surface,
    source_origin: Point,
    from: Point,
    to: Point,
    settings: &BrushSettings,
    strength: f32,
    skip_first: bool,
) -> Option<Rect> {
    let geometry = DabGeometry::new(settings);
    if from == to {
        let offset_x = i64::from(source_origin.x) - i64::from(from.x);
        let offset_y = i64::from(source_origin.y) - i64::from(from.y);
        return healing_stamp_offset(
            surface, selection, source, offset_x, offset_y, from, &geometry, strength,
        );
    }
    let dx = i64::from(to.x) - i64::from(from.x);
    let dy = i64::from(to.y) - i64::from(from.y);
    let distance = (dx as f32).hypot(dy as f32);
    let sanitized = settings.sanitized();
    let step = (sanitized.radius * sanitized.spacing).max(1.0);
    let steps = (distance / step).ceil().clamp(1.0, 100_000.0) as usize;
    let offset_x = i64::from(source_origin.x) - i64::from(from.x);
    let offset_y = i64::from(source_origin.y) - i64::from(from.y);
    let start_index = if skip_first { 1 } else { 0 };
    let mut dirty: Option<Rect> = None;
    for index in start_index..=steps {
        let t = index as f32 / steps as f32;
        let point = Point::new(
            (from.x as f32 + dx as f32 * t).round() as i32,
            (from.y as f32 + dy as f32 * t).round() as i32,
        );
        if let Some(rect) = healing_stamp_offset(
            surface, selection, source, offset_x, offset_y, point, &geometry, strength,
        ) {
            dirty = Some(match dirty {
                Some(current) => current.union(rect).unwrap_or(current),
                None => rect,
            });
        }
    }
    dirty
}

const SPOT_RING_DIRS: [(f32, f32); 8] = [
    (1.0, 0.0),
    (
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    ),
    (0.0, 1.0),
    (
        -std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    ),
    (-1.0, 0.0),
    (
        -std::f32::consts::FRAC_1_SQRT_2,
        -std::f32::consts::FRAC_1_SQRT_2,
    ),
    (0.0, -1.0),
    (
        std::f32::consts::FRAC_1_SQRT_2,
        -std::f32::consts::FRAC_1_SQRT_2,
    ),
];

/// Untouched cropped snapshot of `surface` used for spot-healing ring sampling.
struct SpotSnapshot {
    x0: i64,
    y0: i64,
    width: i64,
    height: i64,
    pixels: Vec<Rgba8>,
}

impl SpotSnapshot {
    fn capture(surface: &Surface, target: Point, pad: i64) -> Option<Self> {
        let max_x = i64::from(surface.width()) - 1;
        let max_y = i64::from(surface.height()) - 1;
        let x0 = (i64::from(target.x) - pad).max(0);
        let x1 = (i64::from(target.x) + pad).min(max_x);
        let y0 = (i64::from(target.y) - pad).max(0);
        let y1 = (i64::from(target.y) + pad).min(max_y);
        if x1 < x0 || y1 < y0 {
            return None;
        }
        let width = x1 - x0 + 1;
        let height = y1 - y0 + 1;
        let surf_w = surface.width() as usize;
        let src = surface.pixels();
        let mut pixels = Vec::with_capacity((width as usize).saturating_mul(height as usize));
        for y in y0..=y1 {
            let row = y as usize * surf_w;
            pixels.extend_from_slice(&src[row + x0 as usize..=row + x1 as usize]);
        }
        Some(Self {
            x0,
            y0,
            width,
            height,
            pixels,
        })
    }

    #[inline]
    fn get(&self, x: i64, y: i64) -> Option<Rgba8> {
        let lx = x - self.x0;
        let ly = y - self.y0;
        if lx < 0 || ly < 0 || lx >= self.width || ly >= self.height {
            return None;
        }
        let idx = (ly * self.width + lx) as usize;
        self.pixels.get(idx).copied()
    }
}

/// Apply one automatic spot-healing dab without a manual source anchor.
///
/// Samples 8 evenly spaced ring points just outside the brush radius from an
/// untouched snapshot of the surrounding area (preserving local color and
/// gentle texture while removing blemishes inside `target`) and blends RGB
/// by `coverage * strength * selection_coverage`, preserving destination alpha.
pub fn spot_healing_stamp(
    surface: &mut Surface,
    selection: Option<&Selection>,
    target: Point,
    settings: &BrushSettings,
    strength: f32,
) -> Option<Rect> {
    let geometry = DabGeometry::new(settings);
    spot_healing_stamp_with_geometry(surface, selection, target, &geometry, strength)
}

fn spot_healing_stamp_with_geometry(
    surface: &mut Surface,
    selection: Option<&Selection>,
    target: Point,
    geometry: &DabGeometry,
    strength: f32,
) -> Option<Rect> {
    if surface.is_empty() {
        return None;
    }
    let strength = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        0.8
    };
    if strength <= 0.0 || geometry.opacity() <= 0.0 {
        return None;
    }
    let clip = geometry.bounds(target).intersect(surface.bounds())?;
    let radius = geometry.radius();
    let ring_r = radius + 2.0;
    let pad = (f64::from(ring_r) + f64::from(radius) * 0.35 + 2.0).ceil() as i64;
    let snapshot = SpotSnapshot::capture(surface, target, pad)?;
    let ring_offsets: [(f32, f32); 8] =
        std::array::from_fn(|i| (SPOT_RING_DIRS[i].0 * ring_r, SPOT_RING_DIRS[i].1 * ring_r));

    let width = surface.width() as usize;
    let pixels = surface.pixels_mut();
    let target_x_f64 = f64::from(target.x);
    let target_y_f64 = f64::from(target.y);
    let mut dirty_min_x = i32::MAX;
    let mut dirty_max_x = i32::MIN;
    let mut dirty_min_y = i32::MAX;
    let mut dirty_max_y = i32::MIN;

    for y in clip.y..clip.bottom() {
        let row_offset = y as usize * width;
        let ly = (i64::from(y) - i64::from(target.y)) as f32;
        let ly_scaled = ly * 0.35;
        for x in clip.x..clip.right() {
            let point = Point::new(x, y);
            let Some(coverage) = geometry.coverage(target, point) else {
                continue;
            };
            let selection_cov = match selection {
                Some(mask) => {
                    let cov = mask.coverage(point);
                    if cov == 0 {
                        continue;
                    }
                    f32::from(cov) / 255.0
                }
                None => 1.0,
            };
            let lx = (i64::from(x) - i64::from(target.x)) as f32;
            let lx_scaled = lx * 0.35;

            let mut sum_r = 0.0_f32;
            let mut sum_g = 0.0_f32;
            let mut sum_b = 0.0_f32;
            let mut sum_w = 0.0_f32;

            for &(rx, ry) in &ring_offsets {
                let sx = (target_x_f64 + f64::from(rx + lx_scaled)).round() as i64;
                let sy = (target_y_f64 + f64::from(ry + ly_scaled)).round() as i64;
                let Some(sample) = snapshot.get(sx, sy) else {
                    continue;
                };
                if sample.a == 0 {
                    continue;
                }
                let ddx = rx - lx;
                let ddy = ry - ly;
                let dist = (ddx * ddx + ddy * ddy).sqrt().max(1.0);
                let w = 1.0 / dist;
                sum_r += f32::from(sample.r) * w;
                sum_g += f32::from(sample.g) * w;
                sum_b += f32::from(sample.b) * w;
                sum_w += w;
            }
            if sum_w <= 0.0 {
                continue;
            }

            let sample_r = (sum_r / sum_w).clamp(0.0, 255.0);
            let sample_g = (sum_g / sum_w).clamp(0.0, 255.0);
            let sample_b = (sum_b / sum_w).clamp(0.0, 255.0);
            let idx = row_offset + x as usize;
            let original = pixels[idx];
            let amount = (coverage * strength * selection_cov).clamp(0.0, 1.0);
            let mix = |a: u8, b: f32| {
                (f32::from(a) + (b - f32::from(a)) * amount)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            let updated = Rgba8::new(
                mix(original.r, sample_r),
                mix(original.g, sample_g),
                mix(original.b, sample_b),
                original.a,
            );
            if updated != original {
                pixels[idx] = updated;
                dirty_min_x = dirty_min_x.min(x);
                dirty_max_x = dirty_max_x.max(x);
                dirty_min_y = dirty_min_y.min(y);
                dirty_max_y = dirty_max_y.max(y);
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

/// Apply automatic spot healing along the stroke segment from `from` to `to`.
pub fn spot_healing_line(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    settings: &BrushSettings,
    strength: f32,
) -> Option<Rect> {
    spot_healing_line_impl(surface, selection, from, to, settings, strength, false)
}

/// Like [`spot_healing_line`], but skips stamping `from` when `from != to` so
/// consecutive drag segments never double-stamp the shared joint.
pub fn spot_healing_line_continue(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    settings: &BrushSettings,
    strength: f32,
) -> Option<Rect> {
    spot_healing_line_impl(surface, selection, from, to, settings, strength, true)
}

fn spot_healing_line_impl(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    settings: &BrushSettings,
    strength: f32,
    skip_first: bool,
) -> Option<Rect> {
    if surface.is_empty() {
        return None;
    }
    let geometry = DabGeometry::new(settings);
    if from == to {
        return spot_healing_stamp_with_geometry(surface, selection, from, &geometry, strength);
    }
    let dx = i64::from(to.x) - i64::from(from.x);
    let dy = i64::from(to.y) - i64::from(from.y);
    let distance = (dx as f64).hypot(dy as f64);
    let sanitized = settings.sanitized();
    let step = f64::from((sanitized.radius * sanitized.spacing).max(1.0));
    let steps = (distance / step).ceil().clamp(1.0, 100_000.0) as usize;
    let start_index = if skip_first { 1 } else { 0 };
    let mut dirty: Option<Rect> = None;
    for index in start_index..=steps {
        let t = index as f64 / steps as f64;
        let point = Point::new(
            (f64::from(from.x) + dx as f64 * t).round() as i32,
            (f64::from(from.y) + dy as f64 * t).round() as i32,
        );
        if let Some(rect) =
            spot_healing_stamp_with_geometry(surface, selection, point, &geometry, strength)
        {
            dirty = Some(match dirty {
                Some(current) => current.union(rect).unwrap_or(current),
                None => rect,
            });
        }
    }
    dirty
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn healing_blends_source_and_preserves_alpha() {
        let source = Surface::new(1, 1, Rgba8::new(100, 0, 0, 255));
        let mut target = Surface::new(1, 1, Rgba8::new(0, 100, 0, 128));
        let settings = BrushSettings {
            radius: 1.0,
            hardness: 1.0,
            opacity: 1.0,
            ..BrushSettings::default()
        };
        assert!(
            healing_stamp(
                &mut target,
                None,
                &source,
                Point::ZERO,
                Point::ZERO,
                &settings,
                0.5
            )
            .is_some()
        );
        let pixel = target.pixels()[0];
        assert_eq!(pixel, Rgba8::new(50, 50, 0, 128));
        assert!(
            healing_stamp(
                &mut target,
                None,
                &source,
                Point::new(10, 10),
                Point::ZERO,
                &settings,
                1.0
            )
            .is_none()
        );
    }

    #[test]
    fn healing_extreme_origins_never_overflow() {
        let mut target = Surface::new(2, 1, Rgba8::GREEN);
        let source = target.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            healing_stamp(
                &mut target,
                None,
                &source,
                Point::new(i32::MIN, 0),
                Point::new(1, 0),
                &BrushSettings::default(),
                1.0,
            )
        }));
        assert!(matches!(result, Ok(None)));
        assert_eq!(target, source);
    }

    #[test]
    fn healing_respects_selection_mask() {
        let source = Surface::new(4, 1, Rgba8::new(200, 0, 0, 255));
        let mut target = Surface::new(4, 1, Rgba8::new(0, 0, 0, 255));
        let mut selection = Selection::empty(4, 1);
        assert!(selection.set_coverage(Point::new(1, 0), 128));
        assert!(selection.set_coverage(Point::new(2, 0), 255));
        let settings = BrushSettings {
            radius: 3.0,
            hardness: 1.0,
            opacity: 1.0,
            ..BrushSettings::default()
        };
        let dirty = healing_stamp(
            &mut target,
            Some(&selection),
            &source,
            Point::new(1, 0),
            Point::new(1, 0),
            &settings,
            1.0,
        );
        assert!(dirty.is_some());
        assert_eq!(
            target.get(Point::new(0, 0)),
            Some(Rgba8::new(0, 0, 0, 255)),
            "unselected pixel must stay untouched"
        );
        let half = target.get(Point::new(1, 0)).unwrap().r;
        assert!(
            (99..=101).contains(&half),
            "half selection coverage should blend ~50% (got {half})"
        );
        assert_eq!(
            target.get(Point::new(2, 0)),
            Some(Rgba8::new(200, 0, 0, 255)),
            "fully selected pixel should heal completely"
        );
        assert_eq!(
            target.get(Point::new(3, 0)),
            Some(Rgba8::new(0, 0, 0, 255)),
            "unselected pixel must stay untouched"
        );
    }

    #[test]
    fn healing_line_keeps_offset_consistent_across_steps() {
        let mut source = Surface::new(12, 4, Rgba8::BLACK);
        for x in 0..12 {
            source.set(Point::new(x, 0), Rgba8::opaque((x * 20) as u8, 0, 0));
        }
        let mut target = Surface::new(12, 4, Rgba8::new(0, 255, 0, 255));
        let settings = BrushSettings {
            radius: 0.5,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 0.5,
            ..BrushSettings::default()
        };
        // Destination x=0..=5 samples source x=4..=9 (constant offset +4).
        let dirty = healing_line(
            &mut target,
            None,
            &source,
            Point::new(4, 0),
            Point::new(0, 0),
            Point::new(5, 0),
            &settings,
            1.0,
        );
        assert!(dirty.is_some());
        for x in 0..=5 {
            assert_eq!(
                target.get(Point::new(x, 0)),
                source.get(Point::new(x + 4, 0)),
                "pixel at x={x} should sample constant offset x+4"
            );
        }
    }

    #[test]
    fn spot_healing_removes_red_dot_on_blue_surface_and_preserves_alpha() {
        let blue = Rgba8::new(0, 0, 255, 255);
        let mut surface = Surface::new(25, 25, blue);
        let center = Point::new(12, 12);
        // Place a bright red blemish with custom alpha at the center.
        for dy in -1..=1 {
            for dx in -1..=1 {
                surface.set(
                    Point::new(center.x + dx, center.y + dy),
                    Rgba8::new(255, 0, 0, 200),
                );
            }
        }
        let settings = BrushSettings {
            radius: 3.0,
            hardness: 1.0,
            opacity: 1.0,
            ..BrushSettings::default()
        };
        let dirty = spot_healing_stamp(&mut surface, None, center, &settings, 1.0);
        assert!(dirty.is_some());
        let healed = surface.get(center).unwrap();
        assert_eq!(
            healed,
            Rgba8::new(0, 0, 255, 200),
            "spot should heal to surrounding blue while preserving alpha"
        );
        // Distant background pixel stays untouched.
        assert_eq!(surface.get(Point::new(0, 0)), Some(blue));
    }

    #[test]
    fn spot_healing_respects_selection_mask_and_line() {
        let blue = Rgba8::new(0, 0, 255, 255);
        let red = Rgba8::new(255, 0, 0, 255);
        let mut surface = Surface::new(24, 24, blue);
        surface.set(Point::new(11, 12), red);
        surface.set(Point::new(12, 12), red);
        let mut selection = Selection::empty(24, 24);
        assert!(selection.set_coverage(Point::new(12, 12), 255));
        let settings = BrushSettings {
            radius: 3.0,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 0.5,
            ..BrushSettings::default()
        };
        let dirty = spot_healing_stamp(
            &mut surface,
            Some(&selection),
            Point::new(12, 12),
            &settings,
            1.0,
        );
        assert!(dirty.is_some());
        assert_eq!(
            surface.get(Point::new(12, 12)),
            Some(blue),
            "selected blemish pixel must be healed"
        );
        assert_eq!(
            surface.get(Point::new(11, 12)),
            Some(red),
            "unselected pixel must stay untouched"
        );

        // Test spot_healing_line across a short horizontal red blemish.
        let mut line_surface = Surface::new(32, 24, blue);
        for x in 10..=16 {
            line_surface.set(Point::new(x, 12), red);
        }
        let line_dirty = spot_healing_line(
            &mut line_surface,
            None,
            Point::new(10, 12),
            Point::new(16, 12),
            &settings,
            1.0,
        );
        assert!(line_dirty.is_some());
        for x in 10..=16 {
            let p = line_surface.get(Point::new(x, 12)).unwrap();
            assert!(
                p.b > 200 && p.r < 50,
                "pixel ({x}, 12) should be healed toward blue, got {p:?}"
            );
        }
    }

    #[test]
    fn healing_line_single_click_stamps_exactly_once_and_continue_skips_joint() {
        let source = Surface::new(16, 8, Rgba8::opaque(200, 0, 0));
        let settings = BrushSettings {
            radius: 1.0,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 1.0,
            ..BrushSettings::default()
        };

        // Single click (from == to) must match healing_stamp exactly (not double-stamp).
        let mut via_stamp = Surface::new(16, 8, Rgba8::opaque(0, 200, 0));
        healing_stamp(
            &mut via_stamp,
            None,
            &source,
            Point::new(4, 4),
            Point::new(4, 4),
            &settings,
            0.5,
        );
        let mut via_line = Surface::new(16, 8, Rgba8::opaque(0, 200, 0));
        healing_line(
            &mut via_line,
            None,
            &source,
            Point::new(4, 4),
            Point::new(4, 4),
            Point::new(4, 4),
            &settings,
            0.5,
        );
        assert_eq!(via_line, via_stamp);
        assert_eq!(
            via_line.get(Point::new(4, 4)),
            Some(Rgba8::opaque(100, 100, 0))
        );

        // Chained healing_line + healing_line_continue matches a single stroke.
        let p0 = Point::new(2, 4);
        let p1 = Point::new(6, 4);
        let p2 = Point::new(10, 4);
        let mut single = Surface::new(16, 8, Rgba8::opaque(0, 200, 0));
        healing_line(&mut single, None, &source, p0, p0, p2, &settings, 0.5);

        let mut chained = Surface::new(16, 8, Rgba8::opaque(0, 200, 0));
        healing_line(&mut chained, None, &source, p0, p0, p1, &settings, 0.5);
        healing_line_continue(&mut chained, None, &source, p1, p1, p2, &settings, 0.5);
        assert_eq!(chained, single);

        // Chained spot_healing_line + spot_healing_line_continue matches a single stroke.
        let make_blemish = || {
            let mut s = Surface::new(24, 16, Rgba8::BLUE);
            for x in 6..=14 {
                s.set(Point::new(x, 8), Rgba8::RED);
            }
            s
        };
        let sp0 = Point::new(6, 8);
        let sp1 = Point::new(10, 8);
        let sp2 = Point::new(14, 8);
        let spot_settings = BrushSettings {
            radius: 2.0,
            hardness: 1.0,
            opacity: 1.0,
            spacing: 1.0,
            ..BrushSettings::default()
        };
        let mut spot_single = make_blemish();
        spot_healing_line(&mut spot_single, None, sp0, sp2, &spot_settings, 0.5);
        let mut spot_chained = make_blemish();
        spot_healing_line(&mut spot_chained, None, sp0, sp1, &spot_settings, 0.5);
        spot_healing_line_continue(&mut spot_chained, None, sp1, sp2, &spot_settings, 0.5);
        assert_eq!(spot_chained, spot_single);
    }
}
