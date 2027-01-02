//! Advanced Krita-parity studio tools:
//! - Gamut Masking (James Gurney color harmonies)
//! - Linear 32-bit Float HDR Surface + ACES Filmic Tonemapping
//! - CMYK Conversion & Soft-Proof preview
//! - Animation Keyframe Easing Curves
//! - Serializable Action Macro Recorder / Batch Runner

use serde::{Deserialize, Serialize};

use std::sync::OnceLock;

use crate::{
    color::Rgba8,
    effects::{EffectSpec, apply_effect},
    layer_styles::{LayerStyleConfig, apply_layer_styles},
    parallel::par_rows_mut,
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

    #[inline]
    const fn centers_and_half_width(self) -> (&'static [f32], f32) {
        match self {
            Self::AtmosphericTriad => (&[0.0, 120.0, 240.0], 26.0),
            Self::Complementary => (&[0.0, 180.0], 24.0),
            Self::SplitComplementary => (&[0.0, 150.0, 210.0], 22.0),
            Self::Analogous => (&[0.0], 35.0),
            Self::WarmCool => (&[30.0, 210.0], 40.0),
        }
    }
}

#[derive(Clone, Copy)]
struct CompiledGamutMask {
    centers: [f32; 3],
    center_count: usize,
    half_width: f32,
}

impl CompiledGamutMask {
    #[inline]
    fn new(mask: GamutMaskKind, anchor_hue_deg: f32) -> Self {
        let anchor = anchor_hue_deg.rem_euclid(360.0);
        let (offsets, half_width) = mask.centers_and_half_width();
        let mut centers = [0.0_f32; 3];
        for (i, &off) in offsets.iter().enumerate() {
            let mut c = anchor + off;
            if c >= 360.0 {
                c -= 360.0;
            }
            centers[i] = c;
        }
        Self {
            centers,
            center_count: offsets.len(),
            half_width,
        }
    }

    #[inline]
    fn sat_scale_for_hue_deg(self, h_deg: f32) -> f32 {
        let mut min_dist = 360.0_f32;
        for &c in &self.centers[..self.center_count] {
            let mut d = (h_deg - c).abs();
            if d > 180.0 {
                d = 360.0 - d;
            }
            if d < min_dist {
                min_dist = d;
            }
        }
        if min_dist <= self.half_width {
            1.0
        } else {
            (1.0 - ((min_dist - self.half_width) * (1.0 / 45.0)).clamp(0.0, 0.88)).clamp(0.12, 1.0)
        }
    }

    /// Exact branchless gamut mask on a single pixel.
    /// Scaling HSL saturation by `k` while preserving hue `h` and lightness `l`
    /// is algebraically identical to `c' = l + (c - l) * k` — zero `hsl_to_rgb`,
    /// zero `rem_euclid`, and zero division for neutral/transparent pixels.
    #[inline]
    fn apply_pixel(self, color: Rgba8) -> Rgba8 {
        if color.a == 0 {
            return color;
        }
        let max_u8 = color.r.max(color.g).max(color.b);
        let min_u8 = color.r.min(color.g).min(color.b);
        if max_u8 == min_u8 {
            return color;
        }
        let r = f32::from(color.r);
        let g = f32::from(color.g);
        let b = f32::from(color.b);
        let max = f32::from(max_u8);
        let min = f32::from(min_u8);
        let delta = max - min;

        let mut h_deg = if max_u8 == color.r {
            60.0 * ((g - b) / delta)
        } else if max_u8 == color.g {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };
        if h_deg < 0.0 {
            h_deg += 360.0;
        }

        let sat_scale = self.sat_scale_for_hue_deg(h_deg);
        if sat_scale >= 1.0 {
            return color;
        }
        let l = 0.5 * (max + min);
        Rgba8::new(
            (l + (r - l) * sat_scale).round().clamp(0.0, 255.0) as u8,
            (l + (g - l) * sat_scale).round().clamp(0.0, 255.0) as u8,
            (l + (b - l) * sat_scale).round().clamp(0.0, 255.0) as u8,
            color.a,
        )
    }
}

/// Constrain `color` into the chosen color-harmony gamut mask centered around
/// `anchor_hue_deg`. Hues outside the mask smoothly desaturate toward neutral.
#[inline]
pub fn apply_gamut_mask(color: Rgba8, mask: GamutMaskKind, anchor_hue_deg: f32) -> Rgba8 {
    CompiledGamutMask::new(mask, anchor_hue_deg).apply_pixel(color)
}

/// Apply a gamut mask from `src` into `dst` (reusing `dst`'s allocation when sized
/// identically). Runs across worker threads for large canvases.
pub fn apply_gamut_mask_into(
    src: &Surface,
    dst: &mut Surface,
    mask: GamutMaskKind,
    anchor_hue_deg: f32,
) {
    let w = src.width() as usize;
    let h = src.height() as usize;
    if dst.width() != src.width() || dst.height() != src.height() {
        *dst = Surface::transparent(src.width(), src.height());
    }
    if w == 0 || h == 0 {
        return;
    }
    let compiled = CompiledGamutMask::new(mask, anchor_hue_deg);
    let src_pixels = src.pixels();
    par_rows_mut(dst.pixels_mut(), w, h, |y, dst_row| {
        let row_start = y * w;
        let src_row = &src_pixels[row_start..row_start + w];
        for (out, &px) in dst_row.iter_mut().zip(src_row) {
            *out = compiled.apply_pixel(px);
        }
    });
}

pub fn apply_gamut_mask_to_surface(
    surface: &Surface,
    mask: GamutMaskKind,
    anchor_hue_deg: f32,
) -> Surface {
    let mut out = Surface::transparent(surface.width(), surface.height());
    apply_gamut_mask_into(surface, &mut out, mask, anchor_hue_deg);
    out
}

// ------------------------------------------------------ Linear Float HDR + CMYK

const LINEAR_TO_SRGB_LUT_SIZE: usize = 4096;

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

fn srgb_to_linear_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

fn linear_to_srgb_lut() -> &'static [u8; LINEAR_TO_SRGB_LUT_SIZE + 1] {
    static LUT: OnceLock<[u8; LINEAR_TO_SRGB_LUT_SIZE + 1]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let lin = i as f32 / LINEAR_TO_SRGB_LUT_SIZE as f32;
            (linear_to_srgb(lin) * 255.0).round().clamp(0.0, 255.0) as u8
        })
    })
}

#[inline]
fn aces_tonemap(x: f32) -> f32 {
    let x = x.max(0.0);
    ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0)
}

/// Fast parallel ACES Filmic Linear-HDR tonemap directly from sRGB `src` into
/// `dst` using precomputed sRGB<->linear LUTs (zero intermediate `SurfaceF32` allocation).
pub fn apply_hdr_tonemap_into(src: &Surface, dst: &mut Surface, exposure_ev: f32) {
    let w = src.width() as usize;
    let h = src.height() as usize;
    if dst.width() != src.width() || dst.height() != src.height() {
        *dst = Surface::transparent(src.width(), src.height());
    }
    if w == 0 || h == 0 {
        return;
    }
    let gain = 2.0_f32.powf(exposure_ev.clamp(-8.0, 8.0));
    let s2l = srgb_to_linear_lut();
    let l2s = linear_to_srgb_lut();
    let mut tone_u8: [u8; 256] = [0; 256];
    for (i, slot) in tone_u8.iter_mut().enumerate() {
        let mapped = aces_tonemap(s2l[i] * gain);
        let idx = (mapped * LINEAR_TO_SRGB_LUT_SIZE as f32).round() as usize;
        *slot = l2s[idx.min(LINEAR_TO_SRGB_LUT_SIZE)];
    }
    let src_pixels = src.pixels();
    par_rows_mut(dst.pixels_mut(), w, h, |y, dst_row| {
        let row_start = y * w;
        let src_row = &src_pixels[row_start..row_start + w];
        for (out, &px) in dst_row.iter_mut().zip(src_row) {
            *out = if px.a == 0 {
                px
            } else {
                Rgba8::new(
                    tone_u8[px.r as usize],
                    tone_u8[px.g as usize],
                    tone_u8[px.b as usize],
                    px.a,
                )
            };
        }
    });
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
        let s2l = srgb_to_linear_lut();
        let pixels = surface
            .pixels()
            .iter()
            .map(|p| {
                [
                    s2l[p.r as usize],
                    s2l[p.g as usize],
                    s2l[p.b as usize],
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
        let l2s = linear_to_srgb_lut();
        let w = self.width as usize;
        let h = self.height as usize;
        let src_pixels = &self.pixels;
        par_rows_mut(out.pixels_mut(), w, h, |y, dst_row| {
            let row_start = y * w;
            let src_row = &src_pixels[row_start..row_start + w];
            for (dst, &p) in dst_row.iter_mut().zip(src_row) {
                let r = l2s[((aces_tonemap(p[0] * gain) * LINEAR_TO_SRGB_LUT_SIZE as f32).round()
                    as usize)
                    .min(LINEAR_TO_SRGB_LUT_SIZE)];
                let g = l2s[((aces_tonemap(p[1] * gain) * LINEAR_TO_SRGB_LUT_SIZE as f32).round()
                    as usize)
                    .min(LINEAR_TO_SRGB_LUT_SIZE)];
                let b = l2s[((aces_tonemap(p[2] * gain) * LINEAR_TO_SRGB_LUT_SIZE as f32).round()
                    as usize)
                    .min(LINEAR_TO_SRGB_LUT_SIZE)];
                let a = (p[3].clamp(0.0, 1.0) * 255.0).round() as u8;
                *dst = Rgba8::new(r, g, b, a);
            }
        });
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

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MacroHotkey {
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    pub key: String,
}

impl MacroHotkey {
    pub fn new(ctrl: bool, alt: bool, shift: bool, key: impl Into<String>) -> Self {
        Self {
            ctrl,
            alt,
            shift,
            key: key.into(),
        }
    }

    pub fn format_label(&self) -> String {
        let mut parts = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(self.key.as_str());
        parts.join("+")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacroLayerAction {
    AddLayer,
    DuplicateLayer,
    DeleteLayer,
    MergeDown,
    Flatten,
    ToggleVisibility,
    SetOpacity(f32),
    ToggleGreyout,
}

impl MacroLayerAction {
    pub fn label(self) -> String {
        match self {
            Self::AddLayer => "Layer: New".to_owned(),
            Self::DuplicateLayer => "Layer: Duplicate".to_owned(),
            Self::DeleteLayer => "Layer: Delete".to_owned(),
            Self::MergeDown => "Layer: Merge Down".to_owned(),
            Self::Flatten => "Layer: Flatten".to_owned(),
            Self::ToggleVisibility => "Layer: Toggle Visibility".to_owned(),
            Self::SetOpacity(v) => format!("Layer: Opacity {:.0}%", v.clamp(0.0, 1.0) * 100.0),
            Self::ToggleGreyout => "Layer: Toggle Greyout".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacroViewAction {
    SetSymmetry(crate::brush::SymmetryMode),
    ToggleWrapAround,
    ToggleMirrorX,
    ToggleMirrorY,
    ZoomReset,
    FitToWindow,
}

impl MacroViewAction {
    pub fn label(self) -> String {
        match self {
            Self::SetSymmetry(m) => format!("View: Symmetry ({})", m.label()),
            Self::ToggleWrapAround => "View: Toggle Wrap-Around".to_owned(),
            Self::ToggleMirrorX => "View: Toggle Mirror X".to_owned(),
            Self::ToggleMirrorY => "View: Toggle Mirror Y".to_owned(),
            Self::ZoomReset => "View: Zoom 100%".to_owned(),
            Self::FitToWindow => "View: Fit to Window".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacroSelectionAction {
    SelectAll,
    Deselect,
    InvertSelection,
    DeleteSelection,
    FillSelectionPrimary,
}

impl MacroSelectionAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::SelectAll => "Selection: Select All",
            Self::Deselect => "Selection: Deselect",
            Self::InvertSelection => "Selection: Invert",
            Self::DeleteSelection => "Selection: Delete",
            Self::FillSelectionPrimary => "Selection: Fill Primary",
        }
    }
}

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
    RotateLayer {
        degrees: f32,
    },
    RotateImage {
        clockwise: bool,
    },
    PaintStroke {
        points: Vec<(i32, i32)>,
        color: Rgba8,
        radius: f32,
        hardness: f32,
        opacity: f32,
        erase: bool,
    },
    FloodFill {
        x: i32,
        y: i32,
        color: Rgba8,
        tolerance: u8,
        contiguous: bool,
    },
    SelectTool(crate::tool::Tool),
    SetColor {
        primary: Option<Rgba8>,
        secondary: Option<Rgba8>,
    },
    LayerAction(MacroLayerAction),
    ViewAction(MacroViewAction),
    SelectionAction(MacroSelectionAction),
    /// Universal lossless RLE pixel diff patch for any drawing/shape/text/transform/plugin edit.
    PaintPatch {
        label: String,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        rgba_rle: Vec<(u32, Rgba8)>,
    },
}

impl MacroStep {
    pub fn label(&self) -> String {
        match self {
            Self::ApplyEffect(spec) => format!("Effect: {}", spec.label()),
            Self::ApplyGamutMask {
                mask,
                anchor_hue_deg,
            } => format!("Gamut Mask: {} ({:.0}°)", mask.label(), anchor_hue_deg),
            Self::ApplyLayerStyles(_) => "Apply Layer Styles".to_owned(),
            Self::HdrTonemap { exposure_ev } => format!("HDR ACES Tonemap ({exposure_ev:+.1} EV)"),
            Self::FlipHorizontal => "Flip Horizontal".to_owned(),
            Self::FlipVertical => "Flip Vertical".to_owned(),
            Self::RotateLayer { degrees } => format!("Rotate Layer ({degrees:.0}°)"),
            Self::RotateImage { clockwise } => {
                if *clockwise {
                    "Rotate Image 90° CW".to_owned()
                } else {
                    "Rotate Image 90° CCW".to_owned()
                }
            }
            Self::PaintStroke {
                points,
                radius,
                erase,
                ..
            } => format!(
                "{} Stroke ({} pts, r={radius:.1})",
                if *erase { "Eraser" } else { "Brush" },
                points.len()
            ),
            Self::FloodFill {
                x, y, tolerance, ..
            } => format!("Flood Fill at ({x}, {y}) tol={tolerance}"),
            Self::SelectTool(tool) => format!("Tool: {}", tool.label()),
            Self::SetColor { primary, secondary } => match (primary, secondary) {
                (Some(c), _) => format!("Set Primary #{:02X}{:02X}{:02X}", c.r, c.g, c.b),
                (None, Some(c)) => format!("Set Secondary #{:02X}{:02X}{:02X}", c.r, c.g, c.b),
                (None, None) => "Set Color".to_owned(),
            },
            Self::LayerAction(act) => act.label(),
            Self::ViewAction(act) => act.label(),
            Self::SelectionAction(act) => act.label().to_owned(),
            Self::PaintPatch {
                label,
                width,
                height,
                ..
            } => format!("{label} ({width}×{height})"),
        }
    }
}

/// Compute a minimal bounding-box RLE diff patch between `before` and `after`.
/// Returns `None` if both surfaces are identical or have mismatched dimensions.
pub fn encode_surface_diff_patch(
    before: &Surface,
    after: &Surface,
    label: impl Into<String>,
) -> Option<MacroStep> {
    if before.width() != after.width() || before.height() != after.height() {
        return None;
    }
    if before.shares_pixels_with(after) || before.revision() == after.revision() {
        return None;
    }
    let w = before.width();
    let h = before.height();
    let b_px = before.pixels();
    let a_px = after.pixels();
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any = false;
    let w_usize = w as usize;
    for y in 0..h {
        let row_start = y as usize * w_usize;
        let b_row = &b_px[row_start..row_start + w_usize];
        let a_row = &a_px[row_start..row_start + w_usize];
        if b_row == a_row {
            continue;
        }
        for x in 0..w_usize {
            if b_row[x] != a_row[x] {
                let xu = x as u32;
                any = true;
                min_x = min_x.min(xu);
                min_y = min_y.min(y);
                max_x = max_x.max(xu);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    let pw = max_x - min_x + 1;
    let ph = max_y - min_y + 1;
    let mut rle: Vec<(u32, Rgba8)> = Vec::new();
    for py in 0..ph {
        let src_row = (min_y + py) as usize * w_usize + min_x as usize;
        for &px in &a_px[src_row..src_row + pw as usize] {
            if let Some(last) = rle.last_mut()
                && last.1 == px
            {
                last.0 += 1;
            } else {
                rle.push((1, px));
            }
        }
    }
    Some(MacroStep::PaintPatch {
        label: label.into(),
        x: min_x as i32,
        y: min_y as i32,
        width: pw,
        height: ph,
        rgba_rle: rle,
    })
}

/// Apply a previously encoded RLE `PaintPatch` onto `surface` (clamped safely to bounds).
pub fn apply_paint_patch(
    surface: &mut Surface,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    rgba_rle: &[(u32, Rgba8)],
) {
    if width == 0 || height == 0 {
        return;
    }
    let sw = surface.width() as i32;
    let sh = surface.height() as i32;
    let sw_usize = surface.width() as usize;
    let pixels = surface.pixels_mut();
    let total = (width as usize).saturating_mul(height as usize);
    let mut idx = 0usize;
    for &(count, px) in rgba_rle {
        let end = idx.saturating_add(count as usize).min(total);
        while idx < end {
            let lx = (idx % width as usize) as i32;
            let ly = (idx / width as usize) as i32;
            let dx = x + lx;
            let dy = y + ly;
            if dx >= 0 && dx < sw && dy >= 0 && dy < sh {
                pixels[dy as usize * sw_usize + dx as usize] = px;
            }
            idx += 1;
        }
        if idx >= total {
            break;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionMacro {
    pub name: String,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub hotkey: Option<MacroHotkey>,
    pub steps: Vec<MacroStep>,
}

/// Execute a sequence of recorded macro steps deterministically on a `Surface`.
pub fn run_macro_on_surface(surface: &Surface, steps: &[MacroStep]) -> Surface {
    let mut cur = surface.clone();
    for step in steps {
        match step {
            MacroStep::ApplyEffect(spec) => cur = apply_effect(&cur, spec),
            MacroStep::ApplyGamutMask {
                mask,
                anchor_hue_deg,
            } => cur = apply_gamut_mask_to_surface(&cur, *mask, *anchor_hue_deg),
            MacroStep::ApplyLayerStyles(cfg) => cur = apply_layer_styles(&cur, cfg),
            MacroStep::HdrTonemap { exposure_ev } => {
                let mut out = Surface::transparent(cur.width(), cur.height());
                apply_hdr_tonemap_into(&cur, &mut out, *exposure_ev);
                cur = out;
            }
            MacroStep::FlipHorizontal => cur = cur.flipped_horizontal(),
            MacroStep::FlipVertical => cur = cur.flipped_vertical(),
            MacroStep::PaintStroke {
                points,
                color,
                radius,
                hardness,
                opacity,
                erase,
            } => {
                let settings = crate::brush::BrushSettings {
                    radius: *radius,
                    hardness: *hardness,
                    opacity: *opacity,
                    ..crate::brush::BrushSettings::default()
                };
                let kind = if *erase {
                    crate::brush::BrushKind::Erase
                } else {
                    crate::brush::BrushKind::Paint
                };
                if let Some(&(x0, y0)) = points.first() {
                    if points.len() == 1 {
                        let p = crate::Point::new(x0, y0);
                        let _ = crate::brush::paint_line_dirty(
                            &mut cur, None, *color, &settings, kind, p, p,
                        );
                    } else {
                        for (i, w) in points.windows(2).enumerate() {
                            let from = crate::Point::new(w[0].0, w[0].1);
                            let to = crate::Point::new(w[1].0, w[1].1);
                            if i == 0 {
                                let _ = crate::brush::paint_line_dirty(
                                    &mut cur, None, *color, &settings, kind, from, to,
                                );
                            } else {
                                let _ = crate::brush::paint_line_dirty_continue(
                                    &mut cur, None, *color, &settings, kind, from, to,
                                );
                            }
                        }
                    }
                }
            }
            MacroStep::PaintPatch {
                x,
                y,
                width,
                height,
                rgba_rle,
                ..
            } => {
                apply_paint_patch(&mut cur, *x, *y, *width, *height, rgba_rle);
            }
            MacroStep::FloodFill { .. }
            | MacroStep::RotateLayer { .. }
            | MacroStep::RotateImage { .. }
            | MacroStep::SelectTool(_)
            | MacroStep::SetColor { .. }
            | MacroStep::LayerAction(_)
            | MacroStep::ViewAction(_)
            | MacroStep::SelectionAction(_) => {}
        }
    }
    cur
}

/// Curated, chainable multi-step glitch art macro presets that users can run
/// in one click, customize in the Macro Recorder, chain further, or bind to hotkeys.
pub fn builtin_glitch_macros() -> Vec<ActionMacro> {
    vec![
        ActionMacro {
            name: "VHS Tape Rot".to_owned(),
            folder: Some("Glitch Chains".to_owned()),
            hotkey: None,
            steps: vec![
                MacroStep::ApplyEffect(EffectSpec::ChromaBleed {
                    radius: 18,
                    subsample: 1,
                }),
                MacroStep::ApplyEffect(EffectSpec::TrackingTear {
                    band: 12,
                    chance: 28,
                    amount: 22,
                    bar: 6,
                    skew: 4,
                    wrap: 1,
                    seed: 77,
                }),
                MacroStep::ApplyEffect(EffectSpec::NtscPhase {
                    phase_shift: 42.0,
                    crosstalk: 0.55,
                    chroma_blur: 4,
                    line_jitter: 0.35,
                    amount: 0.75,
                    seed: 13,
                }),
            ],
        },
        ActionMacro {
            name: "Corrupted Broadcast".to_owned(),
            folder: Some("Glitch Chains".to_owned()),
            hotkey: None,
            steps: vec![
                MacroStep::ApplyEffect(EffectSpec::RawFormatBend {
                    format_mode: 2,
                    byte_offset: 3,
                    stride_skew: 1,
                    mix: 0.65,
                }),
                MacroStep::ApplyEffect(EffectSpec::InterlaceTear {
                    shift: 12,
                    field_height: 2,
                    chroma_offset: 0.45,
                    jitter: 0.35,
                    vertical: false,
                    seed: 29,
                }),
                MacroStep::ApplyEffect(EffectSpec::SignalDropout {
                    chance: 18,
                    max_bars: 5,
                    max_width: 24,
                    mode: 1,
                    seed: 101,
                    axis: 0,
                }),
            ],
        },
        ActionMacro {
            name: "Cyberpunk CRT".to_owned(),
            folder: Some("Glitch Chains".to_owned()),
            hotkey: None,
            steps: vec![
                MacroStep::ApplyEffect(EffectSpec::RgbSplit {
                    rx: -5,
                    ry: 0,
                    gx: 0,
                    gy: 0,
                    bx: 5,
                    by: 1,
                }),
                MacroStep::ApplyEffect(EffectSpec::RuttEtra {
                    line_spacing: 5,
                    depth: 38.0,
                    tilt_deg: 20.0,
                    yaw_deg: 4.0,
                    line_thickness: 1,
                    style: 2,
                    bg_fade: 0.18,
                }),
                MacroStep::ApplyEffect(EffectSpec::CrtPhosphor {
                    mask_type: 0,
                    curvature: 0.22,
                    scanline: 0.45,
                    phosphor_scale: 2,
                    bloom: 0.42,
                    v_hold: 0.0,
                    amount: 0.85,
                }),
            ],
        },
        ActionMacro {
            name: "8-Bit C64 Glitch".to_owned(),
            folder: Some("Glitch Chains".to_owned()),
            hotkey: None,
            steps: vec![
                MacroStep::ApplyEffect(EffectSpec::RawFormatBend {
                    format_mode: 1,
                    byte_offset: 1,
                    stride_skew: 0,
                    mix: 0.45,
                }),
                MacroStep::ApplyEffect(EffectSpec::C64Dither {
                    mode: 1,
                    dither: 0,
                    dither_strength: 0.8,
                }),
                MacroStep::ApplyEffect(EffectSpec::RgbSplit {
                    rx: -2,
                    ry: 0,
                    gx: 0,
                    gy: 0,
                    bx: 2,
                    by: 0,
                }),
            ],
        },
        ActionMacro {
            name: "Audio-Bent Datamosh".to_owned(),
            folder: Some("Glitch Chains".to_owned()),
            hotkey: None,
            steps: vec![
                MacroStep::ApplyEffect(EffectSpec::Sonification {
                    dsp_mode: 0,
                    intensity: 0.72,
                    delay_ms: 28,
                    channel_mode: 1,
                    mix: 0.85,
                }),
                MacroStep::ApplyEffect(EffectSpec::Datamosh {
                    block_size: 16,
                    strength: 0.65,
                    mode: 0,
                    angle_deg: 18.0,
                    iterations: 4,
                    seed: 55,
                }),
            ],
        },
        ActionMacro {
            name: "Low-Poly Neon".to_owned(),
            folder: Some("Glitch Chains".to_owned()),
            hotkey: None,
            steps: vec![
                MacroStep::ApplyEffect(EffectSpec::LowPoly {
                    point_count: 360,
                    edge_bias: 0.82,
                    wireframe: 0.35,
                    seed: 42,
                }),
                MacroStep::ApplyEffect(EffectSpec::RgbSplit {
                    rx: -3,
                    ry: 0,
                    gx: 0,
                    gy: 0,
                    bx: 3,
                    by: 0,
                }),
            ],
        },
        ActionMacro {
            name: "Chromata Ink Flow".to_owned(),
            folder: Some("Glitch Chains".to_owned()),
            hotkey: None,
            steps: vec![
                MacroStep::ApplyEffect(EffectSpec::FlowFieldArt {
                    agent_count: 900,
                    steps: 55,
                    line_width: 1.2,
                    flow_mode: 0,
                    backdrop: 2,
                    seed: 7,
                }),
                MacroStep::ApplyEffect(EffectSpec::ChromaBleed {
                    radius: 8,
                    subsample: 0,
                }),
            ],
        },
        ActionMacro {
            name: "Encrypted Signal Leak".to_owned(),
            folder: Some("Glitch Chains".to_owned()),
            hotkey: None,
            steps: vec![
                MacroStep::ApplyEffect(EffectSpec::PixelEncrypt {
                    key: 2077,
                    block_size: 24,
                    mode: 0,
                    decrypt: false,
                }),
                MacroStep::ApplyEffect(EffectSpec::PixelSort {
                    lo: 80,
                    hi: 220,
                    direction: 0,
                    mode: 0,
                    amount: 0.55,
                }),
                MacroStep::ApplyEffect(EffectSpec::BitCrush {
                    shift_r: 2,
                    shift_g: 1,
                    shift_b: 2,
                    mask: 0xFC,
                    xor_x: 0,
                    xor_y: 0,
                    amount: 0.55,
                }),
            ],
        },
    ]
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
            folder: None,
            hotkey: Some(MacroHotkey::new(false, true, false, "1")),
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
        assert_eq!(parsed.hotkey.as_ref().unwrap().format_label(), "Alt+1");
        let out = run_macro_on_surface(&s, &parsed.steps);
        assert_eq!(out.width(), 8);

        // Verify RLE PaintPatch roundtrip
        let mut modified = s.clone();
        modified.set(crate::Point::new(2, 3), Rgba8::opaque(10, 20, 30));
        modified.set(crate::Point::new(5, 6), Rgba8::opaque(40, 50, 60));
        let patch = encode_surface_diff_patch(&s, &modified, "Draw Test").expect("diff patch");
        let replayed = run_macro_on_surface(&s, &[patch]);
        assert_eq!(replayed, modified);
    }

    #[test]
    fn gamut_mask_matches_hsl_reference_and_hdr_lut_matches_float() {
        for mask in GamutMaskKind::ALL {
            for &anchor in &[0.0_f32, 37.5, 180.0, 315.0] {
                for &(r, g, b, a) in &[
                    (240, 30, 30, 255),
                    (30, 220, 90, 200),
                    (40, 70, 230, 255),
                    (128, 128, 128, 255),
                    (200, 100, 50, 0),
                ] {
                    let px = Rgba8::new(r, g, b, a);
                    let fast = apply_gamut_mask(px, mask, anchor);
                    let [h_deg, s, l] = crate::effects::rgb_to_hsl(
                        f32::from(r) / 255.0,
                        f32::from(g) / 255.0,
                        f32::from(b) / 255.0,
                    );
                    let (offsets, hw) = mask.centers_and_half_width();
                    let a_norm = anchor.rem_euclid(360.0);
                    let min_d = offsets
                        .iter()
                        .map(|&off| {
                            let d = (h_deg - (a_norm + off).rem_euclid(360.0))
                                .rem_euclid(360.0);
                            d.min(360.0 - d)
                        })
                        .fold(360.0_f32, f32::min);
                    let k = if min_d <= hw {
                        1.0
                    } else {
                        (1.0 - ((min_d - hw) / 45.0).clamp(0.0, 0.88)).clamp(0.12, 1.0)
                    };
                    let [rr, gg, bb] = crate::effects::hsl_to_rgb(h_deg, (s * k).clamp(0.0, 1.0), l);
                    let ref_px = if a == 0 {
                        px
                    } else {
                        Rgba8::new(
                            (rr * 255.0).round().clamp(0.0, 255.0) as u8,
                            (gg * 255.0).round().clamp(0.0, 255.0) as u8,
                            (bb * 255.0).round().clamp(0.0, 255.0) as u8,
                            a,
                        )
                    };
                    assert!(
                        fast.r.abs_diff(ref_px.r) <= 1
                            && fast.g.abs_diff(ref_px.g) <= 1
                            && fast.b.abs_diff(ref_px.b) <= 1
                            && fast.a == ref_px.a,
                        "mismatch {mask:?} anchor={anchor} px={px:?} fast={fast:?} ref={ref_px:?}"
                    );
                }
            }
        }

        let mut src = Surface::transparent(16, 16);
        for (i, px) in src.pixels_mut().iter_mut().enumerate() {
            *px = Rgba8::new((i * 13) as u8, (i * 29) as u8, (i * 7) as u8, 255);
        }
        let mut fast_hdr = Surface::transparent(16, 16);
        apply_hdr_tonemap_into(&src, &mut fast_hdr, 1.25);
        let ref_hdr = SurfaceF32::from_srgb_surface(&src).to_srgb_surface_tonemapped(1.25);
        for (f, r) in fast_hdr.pixels().iter().zip(ref_hdr.pixels()) {
            assert!(
                f.r.abs_diff(r.r) <= 1
                    && f.g.abs_diff(r.g) <= 1
                    && f.b.abs_diff(r.b) <= 1
                    && f.a == r.a
            );
        }
    }

    #[test]
    fn builtin_glitch_macros_execute_cleanly() {
        let macros = builtin_glitch_macros();
        assert_eq!(macros.len(), 8);
        let mut src = Surface::transparent(32, 24);
        for (i, px) in src.pixels_mut().iter_mut().enumerate() {
            *px = Rgba8::new((i * 17) as u8, (i * 31) as u8, (i * 11) as u8, 255);
        }
        for m in &macros {
            assert!(!m.name.is_empty());
            assert!(!m.steps.is_empty());
            let out = run_macro_on_surface(&src, &m.steps);
            assert_eq!((out.width(), out.height()), (src.width(), src.height()), "{}", m.name);
            assert_ne!(out.pixels(), src.pixels(), "{} should visibly modify image", m.name);
        }
    }
}
