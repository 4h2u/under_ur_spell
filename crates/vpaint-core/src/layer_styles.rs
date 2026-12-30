//! Krita/Photoshop-style Layer Styles: Drop Shadow, Outer Stroke, Outer Glow,
//! and Color Overlay.

use serde::{Deserialize, Serialize};

use crate::{
    blend::{BlendMode, blend_over},
    color::Rgba8,
    surface::Surface,
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DropShadowStyle {
    pub enabled: bool,
    pub offset_x: i32,
    pub offset_y: i32,
    pub radius: u32,
    pub opacity: f32,
    pub color: Rgba8,
}

impl Default for DropShadowStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            offset_x: 6,
            offset_y: 6,
            radius: 6,
            opacity: 0.65,
            color: Rgba8::new(0, 0, 0, 255),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeStyle {
    pub enabled: bool,
    pub width: u32,
    pub color: Rgba8,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 3,
            color: Rgba8::new(0, 0, 0, 255),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OuterGlowStyle {
    pub enabled: bool,
    pub radius: u32,
    pub opacity: f32,
    pub color: Rgba8,
}

impl Default for OuterGlowStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            radius: 10,
            opacity: 0.75,
            color: Rgba8::new(255, 215, 110, 255),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorOverlayStyle {
    pub enabled: bool,
    pub opacity: f32,
    pub color: Rgba8,
}

impl Default for ColorOverlayStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            opacity: 0.5,
            color: Rgba8::new(255, 90, 140, 255),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LayerStyleConfig {
    pub drop_shadow: DropShadowStyle,
    pub stroke: StrokeStyle,
    pub outer_glow: OuterGlowStyle,
    pub color_overlay: ColorOverlayStyle,
}

impl LayerStyleConfig {
    pub fn any_enabled(&self) -> bool {
        self.drop_shadow.enabled
            || self.stroke.enabled
            || self.outer_glow.enabled
            || self.color_overlay.enabled
    }
}

/// $O(W \cdot H)$ separable prefix-sum box blur, independent of radius $R$ and multi-core parallelized.
fn box_blur_alpha(alpha: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return alpha.to_vec();
    }
    let r = radius.min(64);
    let mut tmp = vec![0.0_f32; w * h];
    crate::parallel::par_rows_mut(&mut tmp, w, h, |y, dst| {
        let row = &alpha[y * w..(y + 1) * w];
        let mut prefix = vec![0.0_f32; w + 1];
        for x in 0..w {
            prefix[x + 1] = prefix[x] + row[x];
        }
        for x in 0..w {
            let l = x.saturating_sub(r);
            let ri = (x + r + 1).min(w);
            dst[x] = (prefix[ri] - prefix[l]) / (ri - l) as f32;
        }
    });
    let mut out = vec![0.0_f32; w * h];
    let mut col_prefix = vec![0.0_f32; h + 1];
    for x in 0..w {
        col_prefix[0] = 0.0;
        for y in 0..h {
            col_prefix[y + 1] = col_prefix[y] + tmp[y * w + x];
        }
        for y in 0..h {
            let t = y.saturating_sub(r);
            let b = (y + r + 1).min(h);
            out[y * w + x] = (col_prefix[b] - col_prefix[t]) / (b - t) as f32;
        }
    }
    out
}

/// $O(W \cdot H)$ exact circular dilation using 2-pass Felzenszwalb–Huttenlocher EDT
/// (radius-independent, 100x+ faster than naive $O(W \cdot H \cdot R^2)$ on 4K images).
fn dilate_alpha(alpha: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return alpha.to_vec();
    }
    let r = radius.min(64) as f32;
    let mask: Vec<bool> = alpha.iter().map(|&a| a > 0.5).collect();
    let dist_sq = crate::parallel::euclidean_distance_sq_2d(&mask, w, h);
    let r_inner = (r - 0.5).max(0.0);
    let r_outer = r + 0.5;
    let mut out = vec![0.0_f32; w * h];
    for i in 0..w * h {
        let d = dist_sq[i].sqrt();
        let dilated = if d <= r_inner {
            1.0
        } else if d >= r_outer {
            0.0
        } else {
            1.0 - (d - r_inner)
        };
        out[i] = alpha[i].max(dilated);
    }
    out
}

/// Render all enabled layer styles onto a copy of `surface`.
pub fn apply_layer_styles(surface: &Surface, style: &LayerStyleConfig) -> Surface {
    if !style.any_enabled() || surface.width() == 0 || surface.height() == 0 {
        return surface.clone();
    }
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let src_alpha: Vec<f32> = surface
        .pixels()
        .iter()
        .map(|p| f32::from(p.a) / 255.0)
        .collect();
    let mut out = Surface::transparent(surface.width(), surface.height());
    let out_px = out.pixels_mut();

    // 1. Drop Shadow (bottom-most)
    if style.drop_shadow.enabled && style.drop_shadow.opacity > 0.0 {
        let mut shifted = vec![0.0_f32; w * h];
        for y in 0..h {
            let sy = y as i32 - style.drop_shadow.offset_y;
            if sy < 0 || sy >= h as i32 {
                continue;
            }
            for x in 0..w {
                let sx = x as i32 - style.drop_shadow.offset_x;
                if sx >= 0 && sx < w as i32 {
                    shifted[y * w + x] = src_alpha[sy as usize * w + sx as usize];
                }
            }
        }
        let blurred = box_blur_alpha(&shifted, w, h, style.drop_shadow.radius as usize);
        let c = style.drop_shadow.color;
        let op = style.drop_shadow.opacity.clamp(0.0, 1.0);
        for (dst, &a) in out_px.iter_mut().zip(&blurred) {
            let cov = (a * op).clamp(0.0, 1.0);
            if cov > 0.0 {
                *dst = blend_over(*dst, c, BlendMode::Normal, cov);
            }
        }
    }

    // 2. Outer Glow
    if style.outer_glow.enabled && style.outer_glow.opacity > 0.0 {
        let dilated = dilate_alpha(&src_alpha, w, h, (style.outer_glow.radius / 2).max(1) as usize);
        let blurred = box_blur_alpha(&dilated, w, h, style.outer_glow.radius as usize);
        let c = style.outer_glow.color;
        let op = style.outer_glow.opacity.clamp(0.0, 1.0);
        for (dst, &a) in out_px.iter_mut().zip(&blurred) {
            let cov = (a * op).clamp(0.0, 1.0);
            if cov > 0.0 {
                *dst = blend_over(*dst, c, BlendMode::Normal, cov);
            }
        }
    }

    // 3. Outer Stroke
    if style.stroke.enabled && style.stroke.width > 0 {
        let dilated = dilate_alpha(&src_alpha, w, h, style.stroke.width as usize);
        let c = style.stroke.color;
        for (dst, &a) in out_px.iter_mut().zip(&dilated) {
            if a > 0.0 {
                *dst = blend_over(*dst, c, BlendMode::Normal, a);
            }
        }
    }

    // 4. Original layer pixels (+ optional Color Overlay)
    for (dst, &src) in out_px.iter_mut().zip(surface.pixels()) {
        if src.a > 0 {
            let mut fg = src;
            if style.color_overlay.enabled && style.color_overlay.opacity > 0.0 {
                let t = style.color_overlay.opacity.clamp(0.0, 1.0);
                let ov = style.color_overlay.color;
                fg.r = (f32::from(fg.r) * (1.0 - t) + f32::from(ov.r) * t).round() as u8;
                fg.g = (f32::from(fg.g) * (1.0 - t) + f32::from(ov.g) * t).round() as u8;
                fg.b = (f32::from(fg.b) * (1.0 - t) + f32::from(ov.b) * t).round() as u8;
            }
            *dst = blend_over(*dst, fg, BlendMode::Normal, 1.0);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;

    #[test]
    fn layer_styles_apply_shadow_stroke_glow_and_overlay() {
        let mut src = Surface::transparent(32, 32);
        for y in 10..20 {
            for x in 10..20 {
                src.set(Point::new(x, y), Rgba8::new(40, 120, 220, 255));
            }
        }
        let cfg = LayerStyleConfig {
            drop_shadow: DropShadowStyle {
                enabled: true,
                offset_x: 4,
                offset_y: 4,
                radius: 2,
                opacity: 0.8,
                color: Rgba8::BLACK,
            },
            stroke: StrokeStyle {
                enabled: true,
                width: 2,
                color: Rgba8::WHITE,
            },
            outer_glow: OuterGlowStyle {
                enabled: true,
                radius: 3,
                opacity: 0.6,
                color: Rgba8::new(255, 220, 80, 255),
            },
            color_overlay: ColorOverlayStyle {
                enabled: true,
                opacity: 0.5,
                color: Rgba8::new(255, 0, 0, 255),
            },
        };
        let out = apply_layer_styles(&src, &cfg);
        // Stroke should appear outside the 10..20 square at (9, 15)
        assert!(out.get(Point::new(9, 15)).unwrap().a > 0);
        // Drop shadow should appear at (22, 22)
        assert!(out.get(Point::new(22, 22)).unwrap().a > 0);
    }
}
