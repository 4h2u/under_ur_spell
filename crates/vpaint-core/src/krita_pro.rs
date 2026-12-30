//! Advanced Krita-parity studio tools:
//! - Gamut Masking (James Gurney color harmonies)
//! - Linear 32-bit Float HDR Surface + ACES Filmic Tonemapping
//! - CMYK Conversion & Soft-Proof preview
//! - Animation Keyframe Easing Curves
//! - Serializable Action Macro Recorder / Batch Runner

use serde::{Deserialize, Serialize};

use crate::{
    color::Rgba8,
    effects::{EffectSpec, apply_effect, hsl_to_rgb, rgb_to_hsl},
    layer_styles::{LayerStyleConfig, apply_layer_styles},
    surface::Surface,
};

// ------------------------------------------------------------ Gamut Masking

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamutMaskKind {
    #[default]
    AtmosphericTriad,
    Complementary,
    SplitComplementary,
    Analogous,
    WarmCool,
}

impl GamutMaskKind {
    pub const ALL: [Self; 5] = [
        Self::AtmosphericTriad,
        Self::Complementary,
        Self::SplitComplementary,
        Self::Analogous,
        Self::WarmCool,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AtmosphericTriad => "Atmospheric Triad",
            Self::Complementary => "Complementary",
            Self::SplitComplementary => "Split Complementary",
            Self::Analogous => "Moody Analogous (±35°)",
            Self::WarmCool => "Warm / Cool Split",
        }
    }
}

fn hue_distance_deg(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// Constrain `color` into the chosen color-harmony gamut mask centered around
/// `anchor_hue_deg`. Hues outside the mask smoothly desaturate toward neutral.
pub fn apply_gamut_mask(color: Rgba8, mask: GamutMaskKind, anchor_hue_deg: f32) -> Rgba8 {
    if color.a == 0 {
        return color;
    }
    let anchor = anchor_hue_deg.rem_euclid(360.0);
    let [h_norm, s, l] = rgb_to_hsl(
        f32::from(color.r) / 255.0,
        f32::from(color.g) / 255.0,
        f32::from(color.b) / 255.0,
    );
    let h = h_norm * 360.0;
    let (centers, half_width): (&[f32], f32) = match mask {
        GamutMaskKind::AtmosphericTriad => (&[0.0, 120.0, 240.0], 26.0),
        GamutMaskKind::Complementary => (&[0.0, 180.0], 24.0),
        GamutMaskKind::SplitComplementary => (&[0.0, 150.0, 210.0], 22.0),
        GamutMaskKind::Analogous => (&[0.0], 35.0),
        GamutMaskKind::WarmCool => (&[30.0, 210.0], 40.0),
    };
    let min_dist = centers
        .iter()
        .map(|&off| hue_distance_deg(h, (anchor + off).rem_euclid(360.0)))
        .fold(360.0_f32, f32::min);
    let sat_scale = if min_dist <= half_width {
        1.0
    } else {
        (1.0 - ((min_dist - half_width) / 45.0).clamp(0.0, 0.88)).clamp(0.12, 1.0)
    };
    let [r, g, b] = hsl_to_rgb(h_norm, (s * sat_scale).clamp(0.0, 1.0), l);
    Rgba8::new(
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
        color.a,
    )
}

pub fn apply_gamut_mask_to_surface(
    surface: &Surface,
    mask: GamutMaskKind,
    anchor_hue_deg: f32,
) -> Surface {
    let mut out = surface.clone();
    for px in out.pixels_mut() {
        *px = apply_gamut_mask(*px, mask, anchor_hue_deg);
    }
    out
}

// ------------------------------------------------------ Linear Float HDR + CMYK

#[inline]
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn aces_tonemap(x: f32) -> f32 {
    let x = x.max(0.0);
    ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0)
}

/// 32-bit Linear Float HDR image surface (foundation for 16-bit/32-bit HDR workflows).
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceF32 {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 4]>,
}

impl SurfaceF32 {
    pub fn from_srgb_surface(surface: &Surface) -> Self {
        let pixels = surface
            .pixels()
            .iter()
            .map(|p| {
                [
                    srgb_to_linear(f32::from(p.r) / 255.0),
                    srgb_to_linear(f32::from(p.g) / 255.0),
                    srgb_to_linear(f32::from(p.b) / 255.0),
                    f32::from(p.a) / 255.0,
                ]
            })
            .collect();
        Self {
            width: surface.width(),
            height: surface.height(),
            pixels,
        }
    }

    /// Apply linear exposure (in EV stops) and ACES filmic tone mapping back to RGBA8 sRGB.
    pub fn to_srgb_surface_tonemapped(&self, exposure_ev: f32) -> Surface {
        let mut out = Surface::transparent(self.width, self.height);
        let gain = 2.0_f32.powf(exposure_ev.clamp(-8.0, 8.0));
        for (dst, &p) in out.pixels_mut().iter_mut().zip(&self.pixels) {
            let r = linear_to_srgb(aces_tonemap(p[0] * gain));
            let g = linear_to_srgb(aces_tonemap(p[1] * gain));
            let b = linear_to_srgb(aces_tonemap(p[2] * gain));
            let a = p[3].clamp(0.0, 1.0);
            *dst = Rgba8::new(
                (r * 255.0).round() as u8,
                (g * 255.0).round() as u8,
                (b * 255.0).round() as u8,
                (a * 255.0).round() as u8,
            );
        }
        out
    }
}

/// Convert sRGB `Rgba8` to CMYK `[C, M, Y, K]` in `[0, 1]`.
pub fn rgba_to_cmyk(c: Rgba8) -> [f32; 4] {
    let r = f32::from(c.r) / 255.0;
    let g = f32::from(c.g) / 255.0;
    let b = f32::from(c.b) / 255.0;
    let k = 1.0 - r.max(g).max(b);
    if k >= 1.0 - 1e-6 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let inv = 1.0 / (1.0 - k);
    [(1.0 - r - k) * inv, (1.0 - g - k) * inv, (1.0 - b - k) * inv, k]
}

/// Convert CMYK `[C, M, Y, K]` in `[0, 1]` back to `Rgba8`.
pub fn cmyk_to_rgba(cmyk: [f32; 4], alpha: u8) -> Rgba8 {
    let c = cmyk[0].clamp(0.0, 1.0);
    let m = cmyk[1].clamp(0.0, 1.0);
    let y = cmyk[2].clamp(0.0, 1.0);
    let k = cmyk[3].clamp(0.0, 1.0);
    let r = (1.0 - c) * (1.0 - k);
    let g = (1.0 - m) * (1.0 - k);
    let b = (1.0 - y) * (1.0 - k);
    Rgba8::new(
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
        alpha,
    )
}

// ------------------------------------------------------ Animation Easing Curves

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EasingCurve {
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Step,
    CubicBezier {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
    },
}

impl EasingCurve {
    pub fn evaluate(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t * t,
            Self::EaseOut => {
                let u = 1.0 - t;
                1.0 - u * u * u
            }
            Self::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) * 0.5
                }
            }
            Self::Step => if t >= 1.0 { 1.0 } else { 0.0 },
            Self::CubicBezier { y1, y2, .. } => {
                let u = 1.0 - t;
                (3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t).clamp(0.0, 1.0)
            }
        }
    }
}

// ------------------------------------------------------ Action Macro Recorder

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacroStep {
    ApplyEffect(EffectSpec),
    ApplyGamutMask {
        mask: GamutMaskKind,
        anchor_hue_deg: f32,
    },
    ApplyLayerStyles(LayerStyleConfig),
    HdrTonemap {
        exposure_ev: f32,
    },
    FlipHorizontal,
    FlipVertical,
}

impl MacroStep {
    pub fn label(&self) -> String {
        match self {
            Self::ApplyEffect(spec) => format!("Effect: {spec:?}"),
            Self::ApplyGamutMask { mask, anchor_hue_deg } => {
                format!("Gamut Mask: {} ({:.0}°)", mask.label(), anchor_hue_deg)
            }
            Self::ApplyLayerStyles(_) => "Apply Layer Styles".to_owned(),
            Self::HdrTonemap { exposure_ev } => format!("HDR ACES Tonemap ({exposure_ev:+.1} EV)"),
            Self::FlipHorizontal => "Flip Horizontal".to_owned(),
            Self::FlipVertical => "Flip Vertical".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionMacro {
    pub name: String,
    pub steps: Vec<MacroStep>,
}

/// Execute a sequence of recorded macro steps deterministically on a `Surface`.
pub fn run_macro_on_surface(surface: &Surface, steps: &[MacroStep]) -> Surface {
    let mut cur = surface.clone();
    for step in steps {
        cur = match step {
            MacroStep::ApplyEffect(spec) => apply_effect(&cur, spec),
            MacroStep::ApplyGamutMask {
                mask,
                anchor_hue_deg,
            } => apply_gamut_mask_to_surface(&cur, *mask, *anchor_hue_deg),
            MacroStep::ApplyLayerStyles(cfg) => apply_layer_styles(&cur, cfg),
            MacroStep::HdrTonemap { exposure_ev } => {
                SurfaceF32::from_srgb_surface(&cur).to_srgb_surface_tonemapped(*exposure_ev)
            }
            MacroStep::FlipHorizontal => cur.flipped_horizontal(),
            MacroStep::FlipVertical => cur.flipped_vertical(),
        };
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gamut_mask_hdr_cmyk_easing_and_macro_work() {
        let red = Rgba8::new(240, 30, 30, 255);
        let cmyk = rgba_to_cmyk(red);
        let back = cmyk_to_rgba(cmyk, 255);
        assert!(back.r.abs_diff(red.r) <= 1 && back.g.abs_diff(red.g) <= 1);

        let masked = apply_gamut_mask(red, GamutMaskKind::Analogous, 210.0);
        // Red (0°) is far from 210° blue analogous mask -> desaturated
        assert!(masked.r < red.r || masked.g > red.g);

        assert!((EasingCurve::EaseInOut.evaluate(0.5) - 0.5).abs() < 1e-4);
        assert!((EasingCurve::EaseIn.evaluate(0.5) - 0.125).abs() < 1e-4);

        let s = Surface::new(8, 8, Rgba8::new(180, 120, 60, 255));
        let macro_rec = ActionMacro {
            name: "Warm HDR".into(),
            steps: vec![
                MacroStep::HdrTonemap { exposure_ev: 0.5 },
                MacroStep::ApplyGamutMask {
                    mask: GamutMaskKind::WarmCool,
                    anchor_hue_deg: 30.0,
                },
                MacroStep::FlipHorizontal,
            ],
        };
        let json = serde_json::to_string(&macro_rec).unwrap();
        let parsed: ActionMacro = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, macro_rec);
        let out = run_macro_on_surface(&s, &parsed.steps);
        assert_eq!(out.width(), 8);
    }
}
