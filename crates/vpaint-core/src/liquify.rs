//! Interactive liquify warp brush: push, twirl and pinch with inverse mapping.

use serde::{Deserialize, Serialize};

use crate::{
    color::Rgba8,
    geom::{Point, Rect},
    selection::Selection,
    surface::Surface,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiquifyMode {
    #[default]
    Push,
    Twirl,
    Pinch,
}

impl LiquifyMode {
    pub const ALL: [Self; 3] = [Self::Push, Self::Twirl, Self::Pinch];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Push => "Push",
            Self::Twirl => "Twirl",
            Self::Pinch => "Pinch",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiquifyOptions {
    pub radius: f32,
    pub strength: f32,
    pub hardness: f32,
}
impl Default for LiquifyOptions {
    fn default() -> Self {
        Self {
            radius: 32.0,
            strength: 0.5,
            hardness: 0.5,
        }
    }
}

/// Radial falloff matching [`crate::brush::DabGeometry`] hardness semantics:
/// full `1.0` inside `radius * hardness`, with a smooth C1 falloff to `0.0` at `radius`.
fn liquify_falloff(distance: f32, radius: f32, hardness: f32) -> f32 {
    if distance > radius {
        return 0.0;
    }
    let inner = radius * hardness;
    if distance <= inner || radius - inner <= 1e-6 {
        return 1.0;
    }
    let t = ((distance - inner) / (radius - inner)).clamp(0.0, 1.0);
    let u = 1.0 - t;
    u * u * (3.0 - 2.0 * u)
}

fn sample(surface: &Surface, x: f32, y: f32) -> Rgba8 {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let get = |px, py| {
        surface
            .get(Point::new(px, py))
            .unwrap_or(Rgba8::TRANSPARENT)
    };
    let a = get(x0, y0);
    let b = get(x0 + 1, y0);
    let c = get(x0, y0 + 1);
    let d = get(x0 + 1, y0 + 1);
    let channel = |select: fn(Rgba8) -> u8| {
        let top = select(a) as f32 * (1.0 - fx) + select(b) as f32 * fx;
        let bottom = select(c) as f32 * (1.0 - fx) + select(d) as f32 * fx;
        (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8
    };
    Rgba8::new(
        channel(|p| p.r),
        channel(|p| p.g),
        channel(|p| p.b),
        channel(|p| p.a),
    )
}

pub fn liquify_dab(
    surface: &mut Surface,
    selection: Option<&Selection>,
    center: Point,
    delta: Point,
    mode: LiquifyMode,
    options: LiquifyOptions,
) -> Option<Rect> {
    liquify_dab_f32(
        surface,
        selection,
        center.x as f32,
        center.y as f32,
        delta.x as f32,
        delta.y as f32,
        mode,
        options,
    )
}

#[allow(clippy::too_many_arguments)]
fn liquify_dab_f32(
    surface: &mut Surface,
    selection: Option<&Selection>,
    center_x: f32,
    center_y: f32,
    delta_x: f32,
    delta_y: f32,
    mode: LiquifyMode,
    options: LiquifyOptions,
) -> Option<Rect> {
    if surface.is_empty()
        || options.radius.is_nan()
        || options.strength.is_nan()
        || options.hardness.is_nan()
        || !center_x.is_finite()
        || !center_y.is_finite()
        || !delta_x.is_finite()
        || !delta_y.is_finite()
    {
        return None;
    }
    let radius = options.radius.clamp(1.0, 512.0);
    let strength = options.strength.clamp(0.0, 1.0);
    let hardness = options.hardness.clamp(0.0, 1.0);
    if strength == 0.0 {
        return None;
    }
    if mode == LiquifyMode::Push && delta_x == 0.0 && delta_y == 0.0 {
        return None;
    }
    let extent = (radius * 2.0).ceil() as i64 + 1;
    let left = center_x.floor() as i64 - radius.ceil() as i64;
    let top = center_y.floor() as i64 - radius.ceil() as i64;
    if left >= surface.width() as i64
        || top >= surface.height() as i64
        || left + extent <= 0
        || top + extent <= 0
    {
        return None;
    }
    let bounds = Rect::new(
        left.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        top.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        extent as u32,
        extent as u32,
    )
    .intersect(surface.bounds())?;
    let original = surface.clone();
    let mut min_x = i32::MAX;
    let mut max_x = i32::MIN;
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    for y in bounds.y..bounds.bottom() {
        for x in bounds.x..bounds.right() {
            let dx = x as f32 - center_x;
            let dy = y as f32 - center_y;
            let distance = dx.hypot(dy);
            if distance > radius {
                continue;
            }
            let point = Point::new(x, y);
            let sel_scale = match selection {
                Some(mask) => {
                    let cov = mask.coverage(point);
                    if cov == 0 {
                        continue;
                    }
                    f32::from(cov) / 255.0
                }
                None => 1.0,
            };
            let falloff = liquify_falloff(distance, radius, hardness) * sel_scale;
            if falloff <= 0.0 {
                continue;
            }
            let (sx, sy) = match mode {
                LiquifyMode::Push => (
                    x as f32 - delta_x * strength * falloff,
                    y as f32 - delta_y * strength * falloff,
                ),
                LiquifyMode::Twirl => {
                    let angle = strength * falloff * 1.5;
                    let (sin, cos) = angle.sin_cos();
                    (
                        center_x + dx * cos - dy * sin,
                        center_y + dx * sin + dy * cos,
                    )
                }
                LiquifyMode::Pinch => {
                    let factor = 1.0 + strength * falloff;
                    (center_x + dx * factor, center_y + dy * factor)
                }
            };
            surface.set(point, sample(&original, sx, sy));
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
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

/// Interpolate liquify smoothly along `from..=to` so fast drags never leave gaps.
///
/// For `Push`, each interpolated step applies a proportional slice of the drag
/// vector; for `Twirl` and `Pinch`, each step applies a dab (and `from == to`
/// still applies a single dab).
pub fn liquify_line(
    surface: &mut Surface,
    selection: Option<&Selection>,
    from: Point,
    to: Point,
    mode: LiquifyMode,
    options: LiquifyOptions,
) -> Option<Rect> {
    if surface.is_empty()
        || options.radius.is_nan()
        || options.strength.is_nan()
        || options.hardness.is_nan()
    {
        return None;
    }
    let radius = options.radius.clamp(1.0, 512.0);
    let strength = options.strength.clamp(0.0, 1.0);
    if strength == 0.0 {
        return None;
    }
    let dx = f64::from(to.x) - f64::from(from.x);
    let dy = f64::from(to.y) - f64::from(from.y);
    let distance = dx.hypot(dy);
    if distance == 0.0 {
        return match mode {
            LiquifyMode::Push => None,
            LiquifyMode::Twirl | LiquifyMode::Pinch => liquify_dab_f32(
                surface,
                selection,
                from.x as f32,
                from.y as f32,
                0.0,
                0.0,
                mode,
                options,
            ),
        };
    }
    let step = f64::from((radius * 0.25).max(1.0));
    let steps = (distance / step).ceil().clamp(1.0, 4096.0) as usize;
    let step_dx = (dx / steps as f64) as f32;
    let step_dy = (dy / steps as f64) as f32;
    let mut dirty: Option<Rect> = None;
    for index in 1..=steps {
        let t = index as f64 / steps as f64;
        let cx = (f64::from(from.x) + dx * t) as f32;
        let cy = (f64::from(from.y) + dy * t) as f32;
        let (dab_dx, dab_dy) = match mode {
            LiquifyMode::Push => (step_dx, step_dy),
            LiquifyMode::Twirl | LiquifyMode::Pinch => (0.0, 0.0),
        };
        if let Some(rect) =
            liquify_dab_f32(surface, selection, cx, cy, dab_dx, dab_dy, mode, options)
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
    fn liquify_push_and_twirl_change_pixels_without_resizing() {
        let mut surface = Surface::transparent(8, 8);
        surface.set(Point::new(4, 4), Rgba8::RED);
        let mut pushed = surface.clone();
        assert!(
            liquify_dab(
                &mut pushed,
                None,
                Point::new(4, 4),
                Point::new(2, 0),
                LiquifyMode::Push,
                LiquifyOptions::default()
            )
            .is_some()
        );
        assert_eq!((pushed.width(), pushed.height()), (8, 8));
        assert_ne!(pushed, surface);
        let mut twirled = surface;
        assert!(
            liquify_dab(
                &mut twirled,
                None,
                Point::new(4, 4),
                Point::ZERO,
                LiquifyMode::Twirl,
                LiquifyOptions::default()
            )
            .is_some()
        );
    }

    #[test]
    fn liquify_nan_and_extreme_centers_are_safe_noops() {
        let original = Surface::new(1, 1, Rgba8::RED);
        for options in [
            LiquifyOptions {
                radius: f32::NAN,
                ..LiquifyOptions::default()
            },
            LiquifyOptions {
                strength: f32::NAN,
                ..LiquifyOptions::default()
            },
            LiquifyOptions {
                hardness: f32::NAN,
                ..LiquifyOptions::default()
            },
        ] {
            let mut surface = original.clone();
            assert_eq!(
                liquify_dab(
                    &mut surface,
                    None,
                    Point::ZERO,
                    Point::ZERO,
                    LiquifyMode::Push,
                    options
                ),
                None
            );
            assert_eq!(surface, original);
        }
        let mut surface = original.clone();
        assert_eq!(
            liquify_dab(
                &mut surface,
                None,
                Point::new(i32::MIN, i32::MAX),
                Point::ZERO,
                LiquifyMode::Push,
                LiquifyOptions::default()
            ),
            None
        );
        assert_eq!(surface, original);
    }

    #[test]
    fn liquify_higher_hardness_produces_stronger_mid_radius_effect() {
        let radius = 10.0;
        let soft = liquify_falloff(0.5 * radius, radius, 0.0);
        let hard = liquify_falloff(0.5 * radius, radius, 1.0);
        assert!(
            hard > soft && (hard - 1.0).abs() < 1e-6,
            "hardness=1.0 should stay at 1.0 at mid-radius, got hard={hard} soft={soft}"
        );
        assert!(
            liquify_falloff(0.75 * radius, radius, 0.5)
                > liquify_falloff(0.75 * radius, radius, 0.0),
            "mid hardness must exceed soft hardness at 0.75*radius"
        );

        // Linear horizontal gradient: pushing +4px shifts pixel value down by 4*strength*falloff.
        let mut base = Surface::new(25, 25, Rgba8::BLACK);
        for y in 0..25 {
            for x in 0..25 {
                base.set(Point::new(x, y), Rgba8::opaque((x * 10) as u8, 0, 0));
            }
        }
        let mut soft_surface = base.clone();
        let mut hard_surface = base.clone();
        liquify_dab(
            &mut soft_surface,
            None,
            Point::new(12, 12),
            Point::new(4, 0),
            LiquifyMode::Push,
            LiquifyOptions {
                radius,
                strength: 1.0,
                hardness: 0.0,
            },
        );
        liquify_dab(
            &mut hard_surface,
            None,
            Point::new(12, 12),
            Point::new(4, 0),
            LiquifyMode::Push,
            LiquifyOptions {
                radius,
                strength: 1.0,
                hardness: 1.0,
            },
        );
        // At mid-radius (x=17, y=12 -> distance 5 = 0.5 * radius), the hard brush
        // pushes further right, pulling a smaller x-value (lower red channel).
        let orig_r = base.get(Point::new(17, 12)).unwrap().r;
        let soft_r = soft_surface.get(Point::new(17, 12)).unwrap().r;
        let hard_r = hard_surface.get(Point::new(17, 12)).unwrap().r;
        let soft_delta = orig_r.abs_diff(soft_r);
        let hard_delta = orig_r.abs_diff(hard_r);
        assert!(
            hard_delta > soft_delta,
            "higher hardness must displace more at mid-radius: hard_delta={hard_delta} soft_delta={soft_delta}"
        );
    }

    #[test]
    fn liquify_respects_selection_mask() {
        let mut surface = Surface::new(16, 16, Rgba8::BLACK);
        for y in 0..16 {
            for x in 0..16 {
                surface.set(Point::new(x, y), Rgba8::opaque((x * 15) as u8, 0, 0));
            }
        }
        let original = surface.clone();
        let selection = Selection::rectangle(16, 16, Rect::new(0, 0, 8, 16));
        let dirty = liquify_dab(
            &mut surface,
            Some(&selection),
            Point::new(8, 8),
            Point::new(4, 0),
            LiquifyMode::Push,
            LiquifyOptions {
                radius: 6.0,
                strength: 1.0,
                hardness: 1.0,
            },
        );
        assert!(dirty.is_some());
        for y in 0..16 {
            for x in 8..16 {
                assert_eq!(
                    surface.get(Point::new(x, y)),
                    original.get(Point::new(x, y)),
                    "unselected pixel ({x}, {y}) must stay unchanged"
                );
            }
        }
        assert_ne!(
            surface.get(Point::new(6, 8)),
            original.get(Point::new(6, 8)),
            "selected pixel inside radius should be warped"
        );
    }

    #[test]
    fn liquify_line_interpolates_push_and_stamps_single_point_twirl_and_pinch() {
        // Horizontal stripe pattern: dragging Push across a long distance must affect the midpoint.
        let mut surface = Surface::new(40, 12, Rgba8::BLACK);
        for y in 0..12 {
            for x in 0..40 {
                surface.set(Point::new(x, y), Rgba8::opaque((x * 6) as u8, 0, 0));
            }
        }
        let before = surface.clone();
        let opts = LiquifyOptions {
            radius: 4.0,
            strength: 1.0,
            hardness: 1.0,
        };
        let dirty = liquify_line(
            &mut surface,
            None,
            Point::new(4, 6),
            Point::new(34, 6),
            LiquifyMode::Push,
            opts,
        );
        assert!(dirty.is_some());
        // Midpoint x=19 is far from both endpoints (distance 15 > radius 4) and
        // would be completely untouched without interpolation.
        assert_ne!(
            surface.get(Point::new(19, 6)),
            before.get(Point::new(19, 6)),
            "fast push drag must interpolate across the midpoint"
        );

        // Single-point from == to: Push is a no-op, Twirl and Pinch still apply a dab.
        let mut single = Surface::transparent(12, 12);
        single.set(Point::new(7, 6), Rgba8::RED);
        single.set(Point::new(8, 6), Rgba8::BLUE);
        assert_eq!(
            liquify_line(
                &mut single,
                None,
                Point::new(6, 6),
                Point::new(6, 6),
                LiquifyMode::Push,
                opts,
            ),
            None
        );
        let mut twirl = single.clone();
        assert!(
            liquify_line(
                &mut twirl,
                None,
                Point::new(6, 6),
                Point::new(6, 6),
                LiquifyMode::Twirl,
                opts,
            )
            .is_some()
        );
        assert_ne!(twirl, single);
        let mut pinch = single.clone();
        assert!(
            liquify_line(
                &mut pinch,
                None,
                Point::new(6, 6),
                Point::new(6, 6),
                LiquifyMode::Pinch,
                opts,
            )
            .is_some()
        );
        assert_ne!(pinch, single);
    }

    #[test]
    fn liquify_serde_roundtrip() {
        assert_eq!(
            serde_json::to_string(&LiquifyMode::Push).unwrap(),
            "\"push\""
        );
        assert_eq!(
            serde_json::to_string(&LiquifyMode::Twirl).unwrap(),
            "\"twirl\""
        );
        assert_eq!(
            serde_json::to_string(&LiquifyMode::Pinch).unwrap(),
            "\"pinch\""
        );
        for mode in LiquifyMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<LiquifyMode>(&json).unwrap(), mode);
        }
        let options = LiquifyOptions {
            radius: 48.0,
            strength: 0.75,
            hardness: 0.25,
        };
        let json = serde_json::to_string(&options).unwrap();
        assert_eq!(
            serde_json::from_str::<LiquifyOptions>(&json).unwrap(),
            options
        );
    }
}
