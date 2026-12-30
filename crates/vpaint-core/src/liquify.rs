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

#[inline]
fn sample_patch(
    patch: &[Rgba8],
    patch_x: i32,
    patch_y: i32,
    patch_w: usize,
    patch_h: usize,
    x: f32,
    y: f32,
) -> Rgba8 {
    let max_lx = (patch_w - 1) as f32;
    let max_ly = (patch_h - 1) as f32;
    let lx = (x - patch_x as f32).clamp(0.0, max_lx);
    let ly = (y - patch_y as f32).clamp(0.0, max_ly);
    let x0 = lx.floor() as usize;
    let y0 = ly.floor() as usize;
    let x1 = (x0 + 1).min(patch_w - 1);
    let y1 = (y0 + 1).min(patch_h - 1);
    let fx = lx - x0 as f32;
    let fy = ly - y0 as f32;

    let row0 = y0 * patch_w;
    let row1 = y1 * patch_w;
    let p00 = patch[row0 + x0];
    let p10 = patch[row0 + x1];
    let p01 = patch[row1 + x0];
    let p11 = patch[row1 + x1];

    let inv_fx = 1.0 - fx;
    let inv_fy = 1.0 - fy;
    let wa00 = inv_fx * inv_fy * f32::from(p00.a);
    let wa10 = fx * inv_fy * f32::from(p10.a);
    let wa01 = inv_fx * fy * f32::from(p01.a);
    let wa11 = fx * fy * f32::from(p11.a);

    let a = wa00 + wa10 + wa01 + wa11;
    let a_u8 = a.round().clamp(0.0, 255.0) as u8;
    if a_u8 == 0 {
        return Rgba8::TRANSPARENT;
    }
    let inv_a = 1.0 / a;
    let r = ((f32::from(p00.r) * wa00
        + f32::from(p10.r) * wa10
        + f32::from(p01.r) * wa01
        + f32::from(p11.r) * wa11)
        * inv_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = ((f32::from(p00.g) * wa00
        + f32::from(p10.g) * wa10
        + f32::from(p01.g) * wa01
        + f32::from(p11.g) * wa11)
        * inv_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    let b = ((f32::from(p00.b) * wa00
        + f32::from(p10.b) * wa10
        + f32::from(p01.b) * wa01
        + f32::from(p11.b) * wa11)
        * inv_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    Rgba8::new(r, g, b, a_u8)
}

pub fn liquify_dab(
    surface: &mut Surface,
    selection: Option<&Selection>,
    center: Point,
    delta: Point,
    mode: LiquifyMode,
    options: LiquifyOptions,
) -> Option<Rect> {
    let mut scratch = Vec::new();
    liquify_dab_f32(
        surface,
        selection,
        center.x as f32,
        center.y as f32,
        delta.x as f32,
        delta.y as f32,
        mode,
        options,
        &mut scratch,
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
    scratch: &mut Vec<Rgba8>,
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
    let surf_w = surface.width();
    let surf_h = surface.height();
    if left >= surf_w as i64 || top >= surf_h as i64 || left + extent <= 0 || top + extent <= 0 {
        return None;
    }
    let bounds = Rect::new(
        left.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        top.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        extent as u32,
        extent as u32,
    )
    .intersect(surface.bounds())?;

    // Compute the tight source patch needed for this dab and copy only that
    // local region into the reusable scratch buffer.
    let pad_f = match mode {
        LiquifyMode::Push => {
            (delta_x.abs() * strength)
                .ceil()
                .max((delta_y.abs() * strength).ceil())
                + 2.0
        }
        LiquifyMode::Pinch => (radius * strength).ceil() + 2.0,
        LiquifyMode::Twirl => 2.0,
    };
    let max_pad = f64::from(surf_w.max(surf_h)) + 2.0;
    let pad = f64::from(pad_f).min(max_pad) as i64;
    let patch_x0 = (i64::from(bounds.x) - pad).max(0) as i32;
    let patch_y0 = (i64::from(bounds.y) - pad).max(0) as i32;
    let patch_x1 = (i64::from(bounds.right()) + pad).min(i64::from(surf_w)) as i32;
    let patch_y1 = (i64::from(bounds.bottom()) + pad).min(i64::from(surf_h)) as i32;
    let patch_w = (patch_x1 - patch_x0) as usize;
    let patch_h = (patch_y1 - patch_y0) as usize;
    let surf_w_usize = surf_w as usize;

    scratch.clear();
    scratch.reserve(patch_w * patch_h);
    {
        let src_pixels = surface.pixels();
        for py in patch_y0..patch_y1 {
            let row = py as usize * surf_w_usize;
            scratch
                .extend_from_slice(&src_pixels[row + patch_x0 as usize..row + patch_x1 as usize]);
        }
    }

    let radius_sq = radius * radius;
    let inner = radius * hardness;
    let inner_sq = inner * inner;
    let (full_twirl_sin, full_twirl_cos) = if mode == LiquifyMode::Twirl {
        (strength * 1.5).sin_cos()
    } else {
        (0.0, 1.0)
    };
    let no_selection = selection.is_none();

    let dst_pixels = surface.pixels_mut();
    let mut min_x = i32::MAX;
    let mut max_x = i32::MIN;
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    for y in bounds.y..bounds.bottom() {
        let dy = y as f32 - center_y;
        let dy_sq = dy * dy;
        let row_offset = y as usize * surf_w_usize;
        for x in bounds.x..bounds.right() {
            let dx = x as f32 - center_x;
            let dist_sq = dx * dx + dy_sq;
            if dist_sq > radius_sq {
                continue;
            }
            let sel_scale = match selection {
                Some(mask) => {
                    let cov = mask.coverage(Point::new(x, y));
                    if cov == 0 {
                        continue;
                    }
                    f32::from(cov) / 255.0
                }
                None => 1.0,
            };
            let is_full_inner = dist_sq <= inner_sq;
            let falloff = if is_full_inner {
                sel_scale
            } else {
                liquify_falloff(dist_sq.sqrt(), radius, hardness) * sel_scale
            };
            if falloff <= 0.0 {
                continue;
            }
            let (sx, sy) = match mode {
                LiquifyMode::Push => (
                    x as f32 - delta_x * strength * falloff,
                    y as f32 - delta_y * strength * falloff,
                ),
                LiquifyMode::Twirl => {
                    let (sin, cos) = if no_selection && is_full_inner {
                        (full_twirl_sin, full_twirl_cos)
                    } else {
                        (strength * falloff * 1.5).sin_cos()
                    };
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
            dst_pixels[row_offset + x as usize] =
                sample_patch(scratch, patch_x0, patch_y0, patch_w, patch_h, sx, sy);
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
    let mut scratch = Vec::new();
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
                &mut scratch,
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
        if let Some(rect) = liquify_dab_f32(
            surface,
            selection,
            cx,
            cy,
            dab_dx,
            dab_dy,
            mode,
            options,
            &mut scratch,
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

    #[test]
    fn liquify_premultiplied_alpha_no_dark_fringe_and_edge_clamp() {
        // Place opaque pure white next to transparent black; pushing by a
        // fractional offset must interpolate to pure white at partial alpha
        // (r=g=b=255), never a darkened gray fringe.
        let mut surface = Surface::transparent(16, 16);
        for y in 0..16 {
            for x in 0..8 {
                surface.set(Point::new(x, y), Rgba8::WHITE);
            }
        }
        let dirty = liquify_dab(
            &mut surface,
            None,
            Point::new(8, 8),
            Point::new(1, 0),
            LiquifyMode::Push,
            LiquifyOptions {
                radius: 6.0,
                strength: 0.5,
                hardness: 1.0,
            },
        );
        assert!(dirty.is_some());
        // Pixel (8, 8) samples x = 7.5 (midpoint between white (7,8) and transparent (8,8)).
        let edge = surface.get(Point::new(8, 8)).unwrap();
        assert!(
            edge.a > 100 && edge.a < 160,
            "expected ~50% alpha at boundary, got {edge:?}"
        );
        assert_eq!(
            (edge.r, edge.g, edge.b),
            (255, 255, 255),
            "premultiplied bilinear must not introduce dark fringe: {edge:?}"
        );

        // Pushing from the left edge must clamp-to-edge (preserving white)
        // instead of pulling OOB black transparent.
        let mut edge_surf = Surface::new(12, 12, Rgba8::WHITE);
        let dirty_edge = liquify_line(
            &mut edge_surf,
            None,
            Point::new(0, 6),
            Point::new(4, 6),
            LiquifyMode::Push,
            LiquifyOptions {
                radius: 4.0,
                strength: 1.0,
                hardness: 1.0,
            },
        );
        assert!(dirty_edge.is_some());
        assert_eq!(
            edge_surf.get(Point::new(0, 6)),
            Some(Rgba8::WHITE),
            "clamp-to-edge must preserve border color instead of pulling OOB transparent"
        );
    }
}
