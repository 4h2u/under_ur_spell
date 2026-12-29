//! Geometry transforms (`resize`, `crop`, `rotate`, `flip`, `pad`) and layer
//! compositing (`over` / `under` with blend modes and opacity) for `vpaint-mcp`.

use image::RgbaImage;
use image::imageops::FilterType;
use vpaint_core::geom::{Point, Rect};
use vpaint_core::{BlendMode, Rgba8, Surface};

const MAX_DIMENSION: u32 = 16_384;

/// High-quality Lanczos3 resize. If only `width` or only `height` is provided,
/// preserves the original aspect ratio.
pub fn resize_lanczos3(
    surface: &Surface,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<Surface, String> {
    let sw = surface.width();
    let sh = surface.height();
    if sw == 0 || sh == 0 {
        return Err("cannot resize empty surface".to_owned());
    }
    let (target_w, target_h) = match (width, height) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => {
            if w == 0 {
                return Err("resize `width` must be > 0".to_owned());
            }
            let h = ((f64::from(w) / f64::from(sw)) * f64::from(sh))
                .round()
                .max(1.0) as u32;
            (w, h)
        }
        (None, Some(h)) => {
            if h == 0 {
                return Err("resize `height` must be > 0".to_owned());
            }
            let w = ((f64::from(h) / f64::from(sh)) * f64::from(sw))
                .round()
                .max(1.0) as u32;
            (w, h)
        }
        (None, None) => {
            return Err("resize requires at least one of `width` or `height`".to_owned());
        }
    };

    if target_w == 0 || target_h == 0 {
        return Err("resize `width` and `height` must be > 0".to_owned());
    }
    if target_w > MAX_DIMENSION || target_h > MAX_DIMENSION {
        return Err(format!(
            "resize target ({target_w}x{target_h}) exceeds maximum allowed dimension ({MAX_DIMENSION})"
        ));
    }
    if target_w == sw && target_h == sh {
        return Ok(surface.clone());
    }

    let img = RgbaImage::from_raw(sw, sh, surface.to_rgba_bytes())
        .ok_or_else(|| "failed to build RGBA buffer for Lanczos3 resize".to_owned())?;
    let resized = image::imageops::resize(&img, target_w, target_h, FilterType::Lanczos3);
    let pixels: Vec<Rgba8> = resized
        .pixels()
        .map(|p| Rgba8::new(p[0], p[1], p[2], p[3]))
        .collect();
    Surface::from_pixels(target_w, target_h, pixels)
        .ok_or_else(|| "failed to construct resized surface".to_owned())
}

/// Crops `surface` strictly within image bounds.
pub fn crop_surface(
    surface: &Surface,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<Surface, String> {
    if width == 0 || height == 0 {
        return Err("crop `width` and `height` must be > 0".to_owned());
    }
    let sw = surface.width();
    let sh = surface.height();
    let end_x = x.checked_add(width);
    let end_y = y.checked_add(height);
    if x >= sw || y >= sh || end_x.is_none_or(|ex| ex > sw) || end_y.is_none_or(|ey| ey > sh) {
        return Err(format!(
            "crop rect ({x}, {y}, {width}x{height}) exceeds image bounds ({sw}x{sh})"
        ));
    }
    surface
        .cropped(Rect::new(x as i32, y as i32, width, height))
        .ok_or_else(|| "crop rectangle did not intersect image".to_owned())
}

/// Rotates `surface` clockwise by `90`, `180`, or `270` degrees.
pub fn rotate_surface(surface: &Surface, degrees: i32) -> Result<Surface, String> {
    match degrees {
        90 => Ok(surface.rotated_90_cw()),
        180 => Ok(surface.flipped_horizontal().flipped_vertical()),
        270 => Ok(surface.rotated_90_ccw()),
        other => Err(format!(
            "invalid rotate `degrees` {other} (expected 90, 180, or 270 clockwise)"
        )),
    }
}

/// Flips `surface` along `"horizontal"` or `"vertical"`.
pub fn flip_surface(surface: &Surface, axis: &str) -> Result<Surface, String> {
    match axis.trim().to_ascii_lowercase().as_str() {
        "horizontal" | "h" => Ok(surface.flipped_horizontal()),
        "vertical" | "v" => Ok(surface.flipped_vertical()),
        other => Err(format!(
            "invalid flip `axis` `{other}` (expected \"horizontal\" or \"vertical\")"
        )),
    }
}

/// Pads `surface` on each side with `color`.
pub fn pad_surface(
    surface: &Surface,
    top: u32,
    right: u32,
    bottom: u32,
    left: u32,
    color: Rgba8,
) -> Result<Surface, String> {
    let new_w = surface
        .width()
        .checked_add(left)
        .and_then(|v| v.checked_add(right))
        .ok_or_else(|| "padded width overflow".to_owned())?;
    let new_h = surface
        .height()
        .checked_add(top)
        .and_then(|v| v.checked_add(bottom))
        .ok_or_else(|| "padded height overflow".to_owned())?;
    if new_w == 0 || new_h == 0 || new_w > MAX_DIMENSION || new_h > MAX_DIMENSION {
        return Err(format!(
            "padded dimensions ({new_w}x{new_h}) exceed maximum allowed ({MAX_DIMENSION})"
        ));
    }
    let mut out = Surface::new(new_w, new_h, color);
    out.copy_from(surface, Point::new(left as i32, top as i32));
    Ok(out)
}

/// Placement mode for `composite`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompositePlacement {
    #[default]
    Over,
    Under,
}

impl CompositePlacement {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "over" => Ok(Self::Over),
            "under" => Ok(Self::Under),
            other => Err(format!(
                "invalid placement `{other}` (expected \"over\" or \"under\")"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Over => "over",
            Self::Under => "under",
        }
    }
}

/// Parses a `composite` blend mode string into [`vpaint_core::BlendMode`].
pub fn parse_blend_mode(value: &str) -> Result<BlendMode, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "normal" => Ok(BlendMode::Normal),
        "multiply" => Ok(BlendMode::Multiply),
        "screen" => Ok(BlendMode::Screen),
        "overlay" => Ok(BlendMode::Overlay),
        "darken" => Ok(BlendMode::Darken),
        "lighten" => Ok(BlendMode::Lighten),
        "add" => Ok(BlendMode::Add),
        other => Err(format!(
            "invalid blend_mode `{other}` (expected \"normal\", \"multiply\", \"screen\", \"overlay\", \"darken\", \"lighten\", or \"add\")"
        )),
    }
}

/// Composites `overlay` over or under `base` at `(x, y)` with `blend_mode` and `opacity`.
pub fn composite_surfaces(
    base: &Surface,
    overlay: &Surface,
    placement: CompositePlacement,
    x: i32,
    y: i32,
    blend_mode: BlendMode,
    opacity: f32,
) -> Result<Surface, String> {
    if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
        return Err(format!(
            "`opacity` must be between 0.0 and 1.0 (got {opacity})"
        ));
    }
    match placement {
        CompositePlacement::Over => {
            let mut out = base.clone();
            out.blit(overlay, Point::new(x, y), blend_mode, opacity);
            Ok(out)
        }
        CompositePlacement::Under => {
            let mut bg = Surface::transparent(base.width(), base.height());
            bg.blit(overlay, Point::new(x, y), BlendMode::Normal, opacity);
            bg.blit(base, Point::new(0, 0), blend_mode, 1.0);
            Ok(bg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_preserves_aspect_and_validates() {
        let s = Surface::new(100, 50, Rgba8::new(120, 60, 30, 255));
        let r1 = resize_lanczos3(&s, Some(50), None).unwrap();
        assert_eq!((r1.width(), r1.height()), (50, 25));

        let r2 = resize_lanczos3(&s, None, Some(100)).unwrap();
        assert_eq!((r2.width(), r2.height()), (200, 100));

        assert!(resize_lanczos3(&s, None, None).is_err());
        assert!(resize_lanczos3(&s, Some(0), Some(10)).is_err());
    }

    #[test]
    fn crop_rotate_flip_and_pad() {
        // 4x2 surface with distinct corners.
        let mut s = Surface::new(4, 2, Rgba8::BLACK);
        s.set(Point::new(0, 0), Rgba8::new(255, 0, 0, 255)); // TL red
        s.set(Point::new(3, 0), Rgba8::new(0, 255, 0, 255)); // TR green
        s.set(Point::new(0, 1), Rgba8::new(0, 0, 255, 255)); // BL blue

        let cropped = crop_surface(&s, 1, 0, 3, 2).unwrap();
        assert_eq!((cropped.width(), cropped.height()), (3, 2));
        assert_eq!(
            cropped.get(Point::new(2, 0)).unwrap(),
            Rgba8::new(0, 255, 0, 255)
        );
        assert!(crop_surface(&s, 2, 0, 3, 2).is_err());

        let r90 = rotate_surface(&s, 90).unwrap();
        assert_eq!((r90.width(), r90.height()), (2, 4));
        // TL (0,0) moves to TR (1,0) on 90° CW.
        assert_eq!(
            r90.get(Point::new(1, 0)).unwrap(),
            Rgba8::new(255, 0, 0, 255)
        );

        let r180 = rotate_surface(&s, 180).unwrap();
        assert_eq!((r180.width(), r180.height()), (4, 2));
        assert_eq!(
            r180.get(Point::new(3, 1)).unwrap(),
            Rgba8::new(255, 0, 0, 255)
        );

        let r270 = rotate_surface(&s, 270).unwrap();
        assert_eq!((r270.width(), r270.height()), (2, 4));
        assert!(rotate_surface(&s, 45).is_err());

        let fh = flip_surface(&s, "horizontal").unwrap();
        assert_eq!(
            fh.get(Point::new(3, 0)).unwrap(),
            Rgba8::new(255, 0, 0, 255)
        );
        let fv = flip_surface(&s, "vertical").unwrap();
        assert_eq!(
            fv.get(Point::new(0, 1)).unwrap(),
            Rgba8::new(255, 0, 0, 255)
        );

        let padded = pad_surface(&s, 2, 3, 1, 4, Rgba8::WHITE).unwrap();
        assert_eq!((padded.width(), padded.height()), (4 + 4 + 3, 2 + 2 + 1));
        assert_eq!(padded.get(Point::new(0, 0)).unwrap(), Rgba8::WHITE);
        assert_eq!(
            padded.get(Point::new(4, 2)).unwrap(),
            Rgba8::new(255, 0, 0, 255)
        );
    }

    #[test]
    fn composite_over_and_under() {
        // Cutout: left half opaque red, right half transparent.
        let mut cutout = Surface::transparent(8, 4);
        cutout.fill_rect(Rect::new(0, 0, 4, 4), Rgba8::new(220, 40, 40, 255));

        // Put solid white background UNDER the cutout.
        let white_bg = Surface::new(8, 4, Rgba8::WHITE);
        let under = composite_surfaces(
            &cutout,
            &white_bg,
            CompositePlacement::Under,
            0,
            0,
            BlendMode::Normal,
            1.0,
        )
        .unwrap();
        assert_eq!(
            under.get(Point::new(1, 1)).unwrap(),
            Rgba8::new(220, 40, 40, 255)
        );
        assert_eq!(under.get(Point::new(6, 1)).unwrap(), Rgba8::WHITE);

        // Put a semi-transparent blue patch OVER the result at (0, 0).
        let patch = Surface::new(4, 4, Rgba8::new(0, 0, 200, 255));
        let over = composite_surfaces(
            &under,
            &patch,
            CompositePlacement::Over,
            0,
            0,
            BlendMode::Normal,
            0.5,
        )
        .unwrap();
        let blended = over.get(Point::new(1, 1)).unwrap();
        assert!(blended.b > 80 && blended.r > 80);
        // Right side untouched.
        assert_eq!(over.get(Point::new(6, 1)).unwrap(), Rgba8::WHITE);
    }
}
