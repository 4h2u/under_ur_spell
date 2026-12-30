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
    let offset_x = i64::from(source_origin.x) - i64::from(target.x);
    let offset_y = i64::from(source_origin.y) - i64::from(target.y);
    healing_stamp_offset(
        surface, selection, source, offset_x, offset_y, target, settings, strength,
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
    settings: &BrushSettings,
    strength: f32,
) -> Option<Rect> {
    if surface.is_empty() || source.is_empty() {
        return None;
    }
    let geometry = DabGeometry::new(settings);
    let strength = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        0.8
    };
    let clip = geometry.bounds(target).intersect(surface.bounds())?;
    let width = surface.width() as usize;
    let pixels = surface.pixels_mut();
    let mut dirty: Option<Rect> = None;
    for y in clip.y..clip.bottom() {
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
            let original = pixels[y as usize * width + x as usize];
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
            let amount = (coverage * strength * selection_cov).clamp(0.0, 1.0);
            let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
            let updated = Rgba8::new(
                mix(original.r, sample.r),
                mix(original.g, sample.g),
                mix(original.b, sample.b),
                original.a,
            );
            if updated != original {
                pixels[y as usize * width + x as usize] = updated;
                let rect = Rect::new(x, y, 1, 1);
                dirty = Some(match dirty {
                    Some(current) => current.union(rect).unwrap_or(current),
                    None => rect,
                });
            }
        }
    }
    dirty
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
    let dx = i64::from(to.x) - i64::from(from.x);
    let dy = i64::from(to.y) - i64::from(from.y);
    let distance = (dx as f32).hypot(dy as f32);
    let step = (settings.sanitized().radius * settings.sanitized().spacing).max(1.0);
    let steps = (distance / step).ceil().clamp(1.0, 100_000.0) as usize;
    let offset_x = i64::from(source_origin.x) - i64::from(from.x);
    let offset_y = i64::from(source_origin.y) - i64::from(from.y);
    let mut dirty: Option<Rect> = None;
    for index in 0..=steps {
        let t = index as f32 / steps as f32;
        let point = Point::new(
            (from.x as f32 + dx as f32 * t).round() as i32,
            (from.y as f32 + dy as f32 * t).round() as i32,
        );
        if let Some(rect) = healing_stamp_offset(
            surface, selection, source, offset_x, offset_y, point, settings, strength,
        ) {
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
}
