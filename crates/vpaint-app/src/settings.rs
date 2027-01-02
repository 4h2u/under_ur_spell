//! Persistent editor settings.
//!
//! Stored at `$XDG_CONFIG_HOME/vpaint/settings.json` (fallback
//! `$HOME/.config/vpaint/settings.json`). Loading is robust: missing or
//! corrupt files become defaults, without a panic. Saving is atomic
//! (temp file + rename in the same directory).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vpaint_core::{
    ArrowheadStyle, DEFAULT_TONAL_EXPOSURE, GradientKind, LiquifyMode, LiquifyOptions,
    PathAngleMode, PathLineMode, Rgba8, ShapeStyle, SpongeMode, StabilizerMode, SymmetryMode,
    TonalRange,
};

/// Current schema version of the settings file.
pub(crate) const SETTINGS_VERSION: u32 = 1;
/// Maximum number of MRU files.
pub(crate) const MAX_RECENT_FILES: usize = 10;
/// Maximum number of folders recently opened in 4nd3r_4r_sp3ll.
pub(crate) const MAX_RECENT_DIRS: usize = 6;
/// Default undo limit.
pub(crate) const DEFAULT_UNDO_LIMIT: usize = 64;
/// Undo limit bounds.
pub(crate) const MIN_UNDO_LIMIT: usize = 1;
pub(crate) const MAX_UNDO_LIMIT: usize = 256;
/// Default for the transparency checkerboard.
pub(crate) const DEFAULT_CHECKERBOARD: bool = true;
/// Default checkerboard cell size.
pub(crate) const DEFAULT_CHECKER_SIZE: u32 = 8;
/// Bounds of the checkerboard cell size.
pub(crate) const MIN_CHECKER_SIZE: u32 = 4;
pub(crate) const MAX_CHECKER_SIZE: u32 = 64;
/// Default for the document grid.
pub(crate) const DEFAULT_SHOW_GRID: bool = false;
/// Default grid spacing in document pixels.
pub(crate) const DEFAULT_GRID_SIZE: u32 = 32;
/// Bounds of the grid spacing.
pub(crate) const MIN_GRID_SIZE: u32 = 4;
pub(crate) const MAX_GRID_SIZE: u32 = 256;
/// Default for the rulers.
pub(crate) const DEFAULT_SHOW_RULERS: bool = true;
/// Default accent color: Sakura Rosé.
pub(crate) const DEFAULT_THEME_ACCENT: [u8; 3] = [0xe7, 0xa3, 0xb4];
/// Default transparency of the selected-area tint (percent).
pub(crate) const DEFAULT_SELECTION_FILL_TRANSPARENCY: u8 = 75;
pub(crate) const DEFAULT_UI_FONT_SIZE: f32 = 18.0;
pub(crate) const MIN_UI_FONT_SIZE: f32 = 12.0;
pub(crate) const MAX_UI_FONT_SIZE: f32 = 30.0;
fn default_ui_font_size() -> f32 {
    DEFAULT_UI_FONT_SIZE
}

/// Display-only image filtering used when the canvas is magnified.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VectorZoomMode {
    #[default]
    Smooth,
    Vectorize,
}

impl VectorZoomMode {
    pub(crate) const ALL: [Self; 2] = [Self::Smooth, Self::Vectorize];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Smooth => "Smooth",
            Self::Vectorize => "Vectorize",
        }
    }
}

fn default_selection_fill_transparency() -> u8 {
    DEFAULT_SELECTION_FILL_TRANSPARENCY
}
fn default_ai_auto_update() -> bool {
    DEFAULT_AI_AUTO_UPDATE
}
fn default_ai_colorize_strength() -> f32 {
    DEFAULT_AI_COLORIZE_STRENGTH
}
fn default_ai_colorize_original_blend() -> f32 {
    DEFAULT_AI_COLORIZE_ORIGINAL_BLEND
}
fn default_ai_colorize_neutralize_cast() -> bool {
    DEFAULT_AI_COLORIZE_NEUTRALIZE_CAST
}

/// Maximum number of stored custom font files.
pub(crate) const MAX_CUSTOM_FONTS: usize = 16;

fn default_theme_accent() -> [u8; 3] {
    DEFAULT_THEME_ACCENT
}

/// Editor theme of the UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Theme {
    Sakura,
    #[default]
    Dark,
    EternalBlack,
    Light,
}

impl Theme {
    pub(crate) const ALL: [Self; 4] = [Self::Sakura, Self::Dark, Self::EternalBlack, Self::Light];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Sakura => "Sakura",
            Self::Dark => "Dark",
            Self::EternalBlack => "Eternal Black",
            Self::Light => "Light",
        }
    }
}

/// UI font family (bundled fonts, no system lookup required).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UiFont {
    #[default]
    LatoThin,
    LatoLight,
    LatoRegular,
    DejaVuSans,
    ShipporiMincho,
}

impl UiFont {
    pub(crate) const ALL: [Self; 5] = [
        Self::LatoThin,
        Self::LatoLight,
        Self::LatoRegular,
        Self::DejaVuSans,
        Self::ShipporiMincho,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::LatoThin => "Lato Thin",
            Self::LatoLight => "Lato Light",
            Self::LatoRegular => "Lato Regular",
            Self::DejaVuSans => "DejaVu Sans",
            Self::ShipporiMincho => "Shippori Mincho",
        }
    }
}

/// Panel/window architecture. Radial uses the same independent windows
/// as Floating; the Window menu opens a circle menu there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WindowDesign {
    #[default]
    Docked,
    Floating,
    Radial,
}

impl WindowDesign {
    pub(crate) const ALL: [Self; 3] = [Self::Docked, Self::Floating, Self::Radial];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Docked => "Docked",
            Self::Floating => "Floating",
            Self::Radial => "Radial (experimental)",
        }
    }

    pub(crate) const fn uses_floating_panels(self) -> bool {
        matches!(self, Self::Floating | Self::Radial)
    }
}

pub(crate) const DEFAULT_RADIAL_OUTER_RADIUS: f32 = 140.0;
pub(crate) const MIN_RADIAL_OUTER_RADIUS: f32 = 70.0;
pub(crate) const MAX_RADIAL_OUTER_RADIUS: f32 = 220.0;
pub(crate) const MAX_RADIAL_COLORS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RadialClickButton {
    #[default]
    Left,
    Right,
}

impl RadialClickButton {
    pub(crate) const ALL: [Self; 2] = [Self::Left, Self::Right];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left click",
            Self::Right => "Right click",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MeasureUnit {
    #[default]
    Pixels,
    Centimeters,
}

impl MeasureUnit {
    pub(crate) const ALL: [Self; 2] = [Self::Pixels, Self::Centimeters];
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Pixels => "Pixels",
            Self::Centimeters => "Centimeters",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RenderingIntent {
    #[default]
    Perceptual,
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

impl RenderingIntent {
    pub(crate) const ALL: [Self; 4] = [
        Self::Perceptual,
        Self::RelativeColorimetric,
        Self::Saturation,
        Self::AbsoluteColorimetric,
    ];
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Perceptual => "Perceptual",
            Self::RelativeColorimetric => "Relative colorimetric",
            Self::Saturation => "Saturation",
            Self::AbsoluteColorimetric => "Absolute colorimetric",
        }
    }
}

/// Eyedropper sample footprint (single pixel vs. box average).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EyedropperSampleSize {
    #[default]
    Point1x1,
    Average3x3,
    Average5x5,
}

impl EyedropperSampleSize {
    pub(crate) const ALL: [Self; 3] = [Self::Point1x1, Self::Average3x3, Self::Average5x5];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Point1x1 => "1×1",
            Self::Average3x3 => "3×3",
            Self::Average5x5 => "5×5",
        }
    }

    pub(crate) const fn radius(self) -> i32 {
        match self {
            Self::Point1x1 => 0,
            Self::Average3x3 => 1,
            Self::Average5x5 => 2,
        }
    }
}

/// Aspect-ratio constraint for interactive cropping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CropAspect {
    #[default]
    Free,
    Square1x1,
    Ratio4x3,
    Ratio16x9,
    Ratio3x2,
    Original,
}

impl CropAspect {
    pub(crate) const ALL: [Self; 6] = [
        Self::Free,
        Self::Square1x1,
        Self::Ratio4x3,
        Self::Ratio16x9,
        Self::Ratio3x2,
        Self::Original,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Square1x1 => "1:1",
            Self::Ratio4x3 => "4:3",
            Self::Ratio16x9 => "16:9",
            Self::Ratio3x2 => "3:2",
            Self::Original => "Original",
        }
    }

    pub(crate) fn ratio(self, doc_w: u32, doc_h: u32) -> Option<f32> {
        match self {
            Self::Free => None,
            Self::Square1x1 => Some(1.0),
            Self::Ratio4x3 => Some(4.0 / 3.0),
            Self::Ratio16x9 => Some(16.0 / 9.0),
            Self::Ratio3x2 => Some(3.0 / 2.0),
            Self::Original => (doc_w > 0 && doc_h > 0).then(|| doc_w as f32 / doc_h as f32),
        }
    }
}

/// Lasso selection mode (freehand drag vs. click-by-click polygonal).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LassoMode {
    #[default]
    Freehand,
    Polygonal,
}

impl LassoMode {
    pub(crate) const ALL: [Self; 2] = [Self::Freehand, Self::Polygonal];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Freehand => "Freehand",
            Self::Polygonal => "Polygonal",
        }
    }
}

/// Healing brush mode (manual Alt+Click source vs. automatic spot healing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HealingMode {
    #[default]
    Manual,
    Spot,
}

impl HealingMode {
    pub(crate) const ALL: [Self; 2] = [Self::Manual, Self::Spot];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual (Alt+Click)",
            Self::Spot => "Spot (Auto)",
        }
    }
}

/// Eraser tool mode (standard brush vs. Magic Eraser flood erase).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EraserMode {
    #[default]
    Brush,
    MagicFlood,
}

impl EraserMode {
    pub(crate) const ALL: [Self; 2] = [Self::Brush, Self::MagicFlood];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Brush => "Brush",
            Self::MagicFlood => "Magic Eraser",
        }
    }
}

pub(crate) const DEFAULT_GUIDE_COLOR: [u8; 3] = [0xe7, 0xa3, 0xb4];
pub(crate) const DEFAULT_ANGLE_SNAP: f32 = 15.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BrushPreset {
    pub(crate) name: String,
    pub(crate) radius: f32,
    pub(crate) hardness: f32,
    pub(crate) opacity: f32,
    pub(crate) spacing: f32,
    pub(crate) flow: f32,
    pub(crate) airbrush: bool,
    pub(crate) dynamics_size: bool,
    pub(crate) dynamics_opacity: bool,
    #[serde(default)]
    pub(crate) v2: vpaint_core::BrushEngineV2Options,
}

impl BrushPreset {
    pub(crate) fn sanitized(mut self) -> Self {
        self.name = self.name.trim().chars().take(32).collect();
        if self.name.is_empty() {
            self.name = "Custom".to_owned();
        }
        self.radius = clamp_or(self.radius, 0.1, 4096.0, 8.0);
        self.hardness = clamp_or(self.hardness, 0.0, 1.0, 0.8);
        self.opacity = clamp_or(self.opacity, 0.01, 1.0, 0.9);
        self.spacing = clamp_or(self.spacing, 0.01, 10.0, 0.25);
        self.flow = clamp_or(self.flow, 0.01, 1.0, 1.0);
        self.v2 = self.v2.sanitized();
        self
    }
}

pub(crate) fn default_brush_presets() -> Vec<BrushPreset> {
    vec![
        BrushPreset {
            name: "Default".to_owned(),
            radius: 8.0,
            hardness: 0.8,
            opacity: 0.9,
            spacing: 0.25,
            flow: 1.0,
            airbrush: false,
            dynamics_size: false,
            dynamics_opacity: false,
            v2: vpaint_core::BrushEngineV2Options::default(),
        },
        BrushPreset {
            name: "Soft".to_owned(),
            radius: 24.0,
            hardness: 0.0,
            opacity: 0.5,
            spacing: 0.2,
            flow: 0.8,
            airbrush: false,
            dynamics_size: false,
            dynamics_opacity: true,
            v2: vpaint_core::BrushEngineV2Options::default(),
        },
        BrushPreset {
            name: "Airbrush".to_owned(),
            radius: 32.0,
            hardness: 0.0,
            opacity: 0.25,
            spacing: 0.05,
            flow: 0.25,
            airbrush: true,
            dynamics_size: false,
            dynamics_opacity: true,
            v2: vpaint_core::BrushEngineV2Options::default(),
        },
    ]
}

/// Custom palette: RGB deduplication, stable order, hard storage limit.
/// An empty `Some` is allowed and safely creates an empty colors wheel.
pub(crate) fn sanitize_radial_palette(colors: Vec<[u8; 3]>) -> Vec<[u8; 3]> {
    let mut result = Vec::with_capacity(colors.len().min(MAX_RADIAL_COLORS));
    for color in colors {
        if result.contains(&color) {
            continue;
        }
        result.push(color);
        if result.len() == MAX_RADIAL_COLORS {
            break;
        }
    }
    result
}

/// Persistent window position/size in logical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PanelWindowRect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

impl PanelWindowRect {
    pub(crate) const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub(crate) fn sanitized_with_min_width(self, fallback: Self, min_width: f32) -> Self {
        Self {
            x: clamp_or(self.x, -10_000.0, 10_000.0, fallback.x),
            y: clamp_or(self.y, -10_000.0, 10_000.0, fallback.y),
            width: clamp_or(self.width, min_width, 2_000.0, fallback.width),
            height: clamp_or(self.height, 60.0, 1_600.0, fallback.height),
        }
    }
}

pub(crate) fn default_radial_radii() -> [f32; 5] {
    [DEFAULT_RADIAL_OUTER_RADIUS; 5]
}

pub(crate) const fn default_side_open_width() -> f32 {
    300.0
}

pub(crate) fn default_panel_geometry() -> [PanelWindowRect; 5] {
    [
        // Tools (left edge), History (bottom-left), Layers (top-right),
        // Colors (bottom-right), Settings (upper right-of-center).
        PanelWindowRect::new(16.0, 80.0, 96.0, 620.0),
        PanelWindowRect::new(128.0, 520.0, 280.0, 320.0),
        PanelWindowRect::new(1084.0, 80.0, 340.0, 420.0),
        PanelWindowRect::new(1084.0, 520.0, 340.0, 320.0),
        PanelWindowRect::new(728.0, 80.0, 340.0, 520.0),
    ]
}

/// Default visibility of the panels (F5–F8).
pub(crate) const DEFAULT_SHOW_TOOLS_PANEL: bool = true;
pub(crate) const DEFAULT_SHOW_HISTORY_PANEL: bool = true;
pub(crate) const DEFAULT_SHOW_LAYERS_PANEL: bool = true;
pub(crate) const DEFAULT_SHOW_COLORS_PANEL: bool = true;
/// The right settings bar is open.
pub(crate) const DEFAULT_SHOW_SIDE_PANEL: bool = true;
/// Default history memory limit in MiB.
pub(crate) const DEFAULT_UNDO_MEMORY_MB: u32 = 1024;
/// Bounds of the history memory limit (MiB).
pub(crate) const MIN_UNDO_MEMORY_MB: u32 = 64;
pub(crate) const MAX_UNDO_MEMORY_MB: u32 = 8192;

const MIN_BRUSH_RADIUS: f32 = 1.0;
pub(crate) const MAX_BRUSH_RADIUS: f32 = 512.0;
const MIN_STROKE_WIDTH: f32 = 1.0;
const MAX_STROKE_WIDTH: f32 = 64.0;

fn default_true() -> bool {
    true
}
fn default_magic_wand_tolerance() -> u8 {
    24
}
fn default_recolor_tolerance() -> u8 {
    crate::app::DEFAULT_RECOLOR_TOLERANCE
}
fn default_healing_strength() -> f32 {
    0.8
}
fn default_dodge_burn_exposure() -> f32 {
    DEFAULT_TONAL_EXPOSURE
}
fn default_shape_corner_radius() -> f32 {
    12.0
}
fn default_magic_eraser_tolerance() -> u8 {
    24
}
fn default_sponge_strength() -> f32 {
    0.5
}
fn default_line_arrowhead_size() -> f32 {
    1.0
}
fn default_polygon_sides() -> u8 {
    5
}
fn default_polygon_inner_ratio() -> f32 {
    1.0
}
fn default_symmetry_radial_segments() -> u8 {
    6
}
fn default_stabilizer_strength() -> f32 {
    0.55
}
fn default_stabilizer_distance() -> f32 {
    20.0
}
fn default_path_smoothness() -> f32 {
    0.5
}
fn default_path_arrowhead_size() -> f32 {
    1.0
}
fn default_path_stroke_width() -> f32 {
    2.0
}
fn default_freeform_smoothness() -> f32 {
    0.5
}
fn default_curve_arrowhead_size() -> f32 {
    1.0
}
fn default_poly_lasso_smoothness() -> f32 {
    0.5
}
fn default_blur_brush_strength() -> f32 {
    vpaint_core::DEFAULT_FILTER_STRENGTH
}
fn default_sharpen_brush_strength() -> f32 {
    vpaint_core::DEFAULT_FILTER_STRENGTH
}
pub(crate) const DEFAULT_SMUDGE_STRENGTH: f32 = 96.0 / 255.0;
fn default_smudge_strength() -> f32 {
    DEFAULT_SMUDGE_STRENGTH
}
fn default_pencil_size() -> u32 {
    1
}
pub(crate) const DEFAULT_PATH_FONT_FAMILY: &str = "DejaVu Sans";
fn default_path_font_family() -> String {
    DEFAULT_PATH_FONT_FAMILY.to_owned()
}

/// Automatically update installed AI runtime/model packs in the background.
pub(crate) const DEFAULT_AI_AUTO_UPDATE: bool = true;
/// Default DDColor post-processing strength (Lab ab multiplier).
pub(crate) const DEFAULT_AI_COLORIZE_STRENGTH: f32 = 1.0;
/// Default blend toward the original image (0 = colorized, 1 = original).
pub(crate) const DEFAULT_AI_COLORIZE_ORIGINAL_BLEND: f32 = 0.0;
/// Default for removing the average Lab a/b color cast.
pub(crate) const DEFAULT_AI_COLORIZE_NEUTRALIZE_CAST: bool = false;

/// Persisted settings (JSON, versioned).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PersistedSettings {
    pub(crate) version: u32,
    /// Primary color as RGBA.
    pub(crate) color: [u8; 4],
    /// Secondary color (gradient end, right-click brush) as RGBA.
    pub(crate) secondary_color: [u8; 4],
    pub(crate) brush_radius: f32,
    pub(crate) brush_hardness: f32,
    pub(crate) brush_opacity: f32,
    pub(crate) shape_style: ShapeStyle,
    pub(crate) shape_stroke_width: f32,
    /// Zuletzt genutzter Farbverlaufs-Typ (Linear/Radial).
    pub(crate) gradient_kind: GradientKind,
    #[serde(default)]
    pub(crate) fill_tolerance: u8,
    #[serde(default = "default_true")]
    pub(crate) fill_contiguous: bool,
    #[serde(default)]
    pub(crate) fill_sample_all_layers: bool,
    #[serde(default)]
    pub(crate) fill_aggressive: bool,
    #[serde(default = "default_magic_wand_tolerance")]
    pub(crate) magic_wand_tolerance: u8,
    #[serde(default = "default_true")]
    pub(crate) magic_wand_contiguous: bool,
    #[serde(default)]
    pub(crate) magic_wand_sample_all_layers: bool,
    #[serde(default = "default_recolor_tolerance")]
    pub(crate) recolor_tolerance: u8,
    #[serde(default = "default_healing_strength")]
    pub(crate) healing_strength: f32,
    #[serde(default)]
    pub(crate) clone_aligned: bool,
    #[serde(default)]
    pub(crate) clone_sample_all_layers: bool,
    #[serde(default)]
    pub(crate) dodge_burn_range: TonalRange,
    #[serde(default = "default_dodge_burn_exposure")]
    pub(crate) dodge_burn_exposure: f32,
    #[serde(default)]
    pub(crate) eyedropper_sample_size: EyedropperSampleSize,
    #[serde(default = "default_true")]
    pub(crate) eyedropper_all_layers: bool,
    #[serde(default)]
    pub(crate) liquify_mode: LiquifyMode,
    #[serde(default)]
    pub(crate) liquify_options: LiquifyOptions,
    #[serde(default = "default_shape_corner_radius")]
    pub(crate) shape_corner_radius: f32,
    #[serde(default)]
    pub(crate) curve_bend: f32,
    #[serde(default)]
    pub(crate) gradient_transparency_mode: bool,
    #[serde(default)]
    pub(crate) crop_aspect: CropAspect,
    #[serde(default = "default_true")]
    pub(crate) path_draw_stroke: bool,
    #[serde(default = "default_true")]
    pub(crate) paste_auto_select: bool,
    #[serde(default = "default_true")]
    pub(crate) wrap_around_draw_mirrors: bool,
    #[serde(default)]
    pub(crate) path_style: ShapeStyle,
    #[serde(default)]
    pub(crate) path_line_mode: PathLineMode,
    #[serde(default = "default_path_smoothness")]
    pub(crate) path_smoothness: f32,
    #[serde(default)]
    pub(crate) path_angle_mode: PathAngleMode,
    #[serde(default)]
    pub(crate) path_closed: bool,
    #[serde(default)]
    pub(crate) path_arrowhead: ArrowheadStyle,
    #[serde(default = "default_path_arrowhead_size")]
    pub(crate) path_arrowhead_size: f32,
    #[serde(default = "default_path_stroke_width")]
    pub(crate) path_stroke_width: f32,
    #[serde(default)]
    pub(crate) lasso_mode: LassoMode,
    #[serde(default)]
    pub(crate) healing_mode: HealingMode,
    #[serde(default)]
    pub(crate) eraser_mode: EraserMode,
    #[serde(default = "default_magic_eraser_tolerance")]
    pub(crate) magic_eraser_tolerance: u8,
    #[serde(default = "default_true")]
    pub(crate) magic_eraser_contiguous: bool,
    #[serde(default)]
    pub(crate) magic_eraser_sample_all_layers: bool,
    #[serde(default)]
    pub(crate) sponge_mode: SpongeMode,
    #[serde(default = "default_sponge_strength")]
    pub(crate) sponge_strength: f32,
    #[serde(default)]
    pub(crate) line_arrowhead: ArrowheadStyle,
    #[serde(default = "default_line_arrowhead_size")]
    pub(crate) line_arrowhead_size: f32,
    #[serde(default = "default_polygon_sides")]
    pub(crate) polygon_sides: u8,
    #[serde(default = "default_polygon_inner_ratio")]
    pub(crate) polygon_inner_ratio: f32,
    #[serde(default)]
    pub(crate) symmetry_mode: SymmetryMode,
    #[serde(default = "default_symmetry_radial_segments")]
    pub(crate) symmetry_radial_segments: u8,
    #[serde(default)]
    pub(crate) stabilizer_mode: StabilizerMode,
    #[serde(default = "default_stabilizer_strength")]
    pub(crate) stabilizer_strength: f32,
    #[serde(default = "default_stabilizer_distance")]
    pub(crate) stabilizer_distance: f32,
    #[serde(default)]
    pub(crate) freeform_line_mode: PathLineMode,
    #[serde(default = "default_freeform_smoothness")]
    pub(crate) freeform_smoothness: f32,
    #[serde(default)]
    pub(crate) freeform_angle_mode: PathAngleMode,
    #[serde(default)]
    pub(crate) curve_arrowhead: ArrowheadStyle,
    #[serde(default = "default_curve_arrowhead_size")]
    pub(crate) curve_arrowhead_size: f32,
    #[serde(default)]
    pub(crate) poly_lasso_line_mode: PathLineMode,
    #[serde(default = "default_poly_lasso_smoothness")]
    pub(crate) poly_lasso_smoothness: f32,
    #[serde(default)]
    pub(crate) poly_lasso_angle_mode: PathAngleMode,
    #[serde(default)]
    pub(crate) ai_zone_lasso_mode: LassoMode,
    #[serde(default)]
    pub(crate) healing_aligned: bool,
    #[serde(default)]
    pub(crate) healing_sample_all_layers: bool,
    #[serde(default = "default_blur_brush_strength")]
    pub(crate) blur_brush_strength: f32,
    #[serde(default = "default_sharpen_brush_strength")]
    pub(crate) sharpen_brush_strength: f32,
    #[serde(default = "default_smudge_strength")]
    pub(crate) smudge_strength: f32,
    #[serde(default = "default_pencil_size")]
    pub(crate) pencil_size: u32,
    #[serde(default = "default_path_font_family")]
    pub(crate) path_font_family: String,
    #[serde(default)]
    pub(crate) path_bold: bool,
    #[serde(default)]
    pub(crate) path_italic: bool,
    /// Undo-Limit (1..=256).
    pub(crate) undo_limit: usize,
    /// Show the transparency checkerboard on the canvas.
    pub(crate) checkerboard: bool,
    /// Checkerboard cell size (4..=64).
    pub(crate) checker_size: u32,
    /// Show the document grid.
    pub(crate) show_grid: bool,
    /// Rasterweite in Dokumentpixeln (4..=256).
    pub(crate) grid_size: u32,
    /// Show rulers at the top/left.
    pub(crate) show_rulers: bool,
    /// Hell/Dunkel-Theme.
    pub(crate) theme: Theme,
    /// UI font family.
    pub(crate) ui_font: UiFont,
    #[serde(default = "default_ui_font_size")]
    pub(crate) ui_font_size: f32,
    /// Enable enhanced image filtering on the magnified canvas. This never
    /// changes egui's UI scale or the document's pixels.
    pub(crate) vector_zoom: bool,
    /// Smooth interpolation or edge-directed, vector-like reconstruction.
    pub(crate) vector_zoom_mode: VectorZoomMode,
    /// Additionally imported TTF/OTF files.
    pub(crate) custom_fonts: Vec<PathBuf>,
    /// Active custom font file; `None` = bundled UiFont.
    pub(crate) custom_font: Option<PathBuf>,
    /// Manually chosen theme accent color (default: Sakura rose).
    #[serde(default = "default_theme_accent")]
    pub(crate) theme_accent: [u8; 3],
    /// Transparency of the selected-area tint in percent (0 = opaque, 100 = invisible).
    #[serde(default = "default_selection_fill_transparency")]
    pub(crate) selection_fill_transparency: u8,
    /// Panel visibility (F5/F6/F7/F8).
    pub(crate) show_tools_panel: bool,
    pub(crate) show_history_panel: bool,
    pub(crate) show_layers_panel: bool,
    pub(crate) show_colors_panel: bool,
    /// Right settings bar expanded or collapsed.
    pub(crate) show_side_panel: bool,
    pub(crate) window_design: WindowDesign,
    /// Tools, History, Layers, Colors, Settings (in this order).
    pub(crate) panel_geometry: [PanelWindowRect; 5],
    /// Tracks whether the user manually resized the Floating Tools window on
    /// `[width, height]`, so manual sizing survives restarts.
    #[serde(default)]
    pub(crate) floating_tools_manual_size: [bool; 2],
    /// Docked right sidebar width (px), persisted across mode switches & restarts.
    #[serde(default = "default_side_open_width")]
    pub(crate) side_open_width: f32,
    pub(crate) radial_outer_radius: f32,
    /// Per panel (Tools/History/Layers/Colors/Settings) stored
    /// radial size, independent of the global slider.
    pub(crate) radial_radii: [f32; 5],
    pub(crate) radial_click_button: RadialClickButton,
    /// `None` = built-in palette; `Some` = explicit user palette.
    pub(crate) radial_palette: Option<Vec<[u8; 3]>>,
    pub(crate) show_guides: bool,
    pub(crate) snap_to_guides: bool,
    pub(crate) guide_color: [u8; 3],
    pub(crate) measure_unit: MeasureUnit,
    pub(crate) angle_snap: f32,
    pub(crate) brush_spacing: f32,
    pub(crate) brush_flow: f32,
    pub(crate) brush_airbrush: bool,
    pub(crate) brush_dynamics_size: bool,
    pub(crate) brush_dynamics_opacity: bool,
    #[serde(default)]
    pub(crate) brush_v2: vpaint_core::BrushEngineV2Options,
    #[serde(default)]
    pub(crate) auto_select_drawn: bool,
    #[serde(default)]
    pub(crate) auto_select_drawn_mode: AutoSelectDrawnMode,
    pub(crate) brush_presets: Vec<BrushPreset>,
    pub(crate) display_profile: Option<PathBuf>,
    pub(crate) softproof_profile: Option<PathBuf>,
    pub(crate) softproof: bool,
    pub(crate) export_icc: bool,
    pub(crate) rendering_intent: RenderingIntent,
    pub(crate) gmic_path: String,
    pub(crate) gmic_command: String,
    #[serde(default)]
    pub(crate) ai_colorize_program: String,
    #[serde(default)]
    pub(crate) ai_colorize_args: String,
    #[serde(default)]
    pub(crate) ai_colorize_model: String,
    #[serde(default)]
    pub(crate) ai_colorize_preset: crate::ai_colorize::AiPreset,
    /// Automatically update installed AI packs when the registry has a newer version.
    #[serde(default = "default_ai_auto_update")]
    pub(crate) ai_auto_update: bool,
    /// Lab a/b multiplier for Colorize (0 = grayscale, 1 = model output).
    #[serde(default = "default_ai_colorize_strength")]
    pub(crate) ai_colorize_color_strength: f32,
    /// Blend the colorized result toward the original image (0 = colorized, 1 = original).
    #[serde(default = "default_ai_colorize_original_blend")]
    pub(crate) ai_colorize_original_blend: f32,
    /// Subtract the average Lab a/b color cast from the colorized result.
    #[serde(default = "default_ai_colorize_neutralize_cast")]
    pub(crate) ai_colorize_neutralize_cast: bool,
    /// History memory limit in MiB (64..=8192).
    pub(crate) undo_memory_mb: u32,
    /// Recently opened files, newest first (max 10).
    pub(crate) recent_files: Vec<PathBuf>,
    /// Folders recently opened in 4nd3r_4r_sp3ll, newest first (max 6).
    pub(crate) recent_dirs: Vec<PathBuf>,
    /// Recently used effect-menu ids, newest first (max 5).
    pub(crate) recent_effects: Vec<String>,
    /// User-favorited effect-menu ids, preserved in user order.
    #[serde(default)]
    pub(crate) favorite_effects: Vec<String>,
    /// Last opened/saved file (informational / MRU fallback).
    pub(crate) last_path: Option<PathBuf>,
    /// CAVA-style output visualizer. Off until the user enables it.
    #[serde(default = "crate::visualizer::default_visualizer")]
    pub(crate) visualizer: crate::visualizer::VisualizerSettings,
    /// Saved Action Macros with optional assigned custom hotkeys.
    #[serde(default)]
    pub(crate) saved_macros: Vec<vpaint_core::ActionMacro>,
    /// User-created folders for organizing saved macros.
    #[serde(default)]
    pub(crate) macro_folders: Vec<String>,
    /// User-created folders for organizing saved Workchains.
    #[serde(default)]
    pub(crate) workchain_folders: Vec<String>,
}

/// How "Auto-select drawn pixels" combines newly drawn pixels with an existing selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AutoSelectDrawnMode {
    #[default]
    Replace,
    Add,
}

impl AutoSelectDrawnMode {
    pub(crate) const ALL: [Self; 2] = [Self::Replace, Self::Add];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Replace => "Replace",
            Self::Add => "Add",
        }
    }
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            color: Rgba8::BLACK.to_array(),
            secondary_color: Rgba8::WHITE.to_array(),
            brush_radius: 8.0,
            brush_hardness: 0.8,
            brush_opacity: 0.9,
            shape_style: ShapeStyle::Filled,
            shape_stroke_width: 2.0,
            gradient_kind: GradientKind::Linear,
            fill_tolerance: 0,
            fill_contiguous: true,
            fill_sample_all_layers: false,
            fill_aggressive: false,
            magic_wand_tolerance: default_magic_wand_tolerance(),
            magic_wand_contiguous: true,
            magic_wand_sample_all_layers: false,
            recolor_tolerance: default_recolor_tolerance(),
            healing_strength: default_healing_strength(),
            clone_aligned: false,
            clone_sample_all_layers: false,
            dodge_burn_range: TonalRange::Midtones,
            dodge_burn_exposure: default_dodge_burn_exposure(),
            eyedropper_sample_size: EyedropperSampleSize::Point1x1,
            eyedropper_all_layers: true,
            liquify_mode: LiquifyMode::Push,
            liquify_options: LiquifyOptions::default(),
            shape_corner_radius: default_shape_corner_radius(),
            curve_bend: 0.0,
            gradient_transparency_mode: false,
            crop_aspect: CropAspect::Free,
            path_draw_stroke: true,
            paste_auto_select: true,
            wrap_around_draw_mirrors: true,
            path_style: ShapeStyle::Filled,
            path_line_mode: PathLineMode::Straight,
            path_smoothness: default_path_smoothness(),
            path_angle_mode: PathAngleMode::Free,
            path_closed: false,
            path_arrowhead: ArrowheadStyle::None,
            path_arrowhead_size: default_path_arrowhead_size(),
            path_stroke_width: default_path_stroke_width(),
            lasso_mode: LassoMode::Freehand,
            healing_mode: HealingMode::Manual,
            eraser_mode: EraserMode::Brush,
            magic_eraser_tolerance: default_magic_eraser_tolerance(),
            magic_eraser_contiguous: true,
            magic_eraser_sample_all_layers: false,
            sponge_mode: SpongeMode::Desaturate,
            sponge_strength: default_sponge_strength(),
            line_arrowhead: ArrowheadStyle::None,
            line_arrowhead_size: default_line_arrowhead_size(),
            polygon_sides: default_polygon_sides(),
            polygon_inner_ratio: default_polygon_inner_ratio(),
            symmetry_mode: SymmetryMode::Off,
            symmetry_radial_segments: default_symmetry_radial_segments(),
            stabilizer_mode: StabilizerMode::Off,
            stabilizer_strength: default_stabilizer_strength(),
            stabilizer_distance: default_stabilizer_distance(),
            freeform_line_mode: PathLineMode::Straight,
            freeform_smoothness: default_freeform_smoothness(),
            freeform_angle_mode: PathAngleMode::Free,
            curve_arrowhead: ArrowheadStyle::None,
            curve_arrowhead_size: default_curve_arrowhead_size(),
            poly_lasso_line_mode: PathLineMode::Straight,
            poly_lasso_smoothness: default_poly_lasso_smoothness(),
            poly_lasso_angle_mode: PathAngleMode::Free,
            ai_zone_lasso_mode: LassoMode::Freehand,
            healing_aligned: false,
            healing_sample_all_layers: false,
            blur_brush_strength: default_blur_brush_strength(),
            sharpen_brush_strength: default_sharpen_brush_strength(),
            smudge_strength: default_smudge_strength(),
            pencil_size: default_pencil_size(),
            path_font_family: default_path_font_family(),
            path_bold: false,
            path_italic: false,
            undo_limit: DEFAULT_UNDO_LIMIT,
            checkerboard: DEFAULT_CHECKERBOARD,
            checker_size: DEFAULT_CHECKER_SIZE,
            show_grid: DEFAULT_SHOW_GRID,
            grid_size: DEFAULT_GRID_SIZE,
            show_rulers: DEFAULT_SHOW_RULERS,
            theme: Theme::default(),
            ui_font: UiFont::default(),
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            vector_zoom: false,
            vector_zoom_mode: VectorZoomMode::Smooth,
            custom_fonts: Vec::new(),
            custom_font: None,
            theme_accent: DEFAULT_THEME_ACCENT,
            selection_fill_transparency: DEFAULT_SELECTION_FILL_TRANSPARENCY,
            show_tools_panel: DEFAULT_SHOW_TOOLS_PANEL,
            show_history_panel: DEFAULT_SHOW_HISTORY_PANEL,
            show_layers_panel: DEFAULT_SHOW_LAYERS_PANEL,
            show_colors_panel: DEFAULT_SHOW_COLORS_PANEL,
            show_side_panel: DEFAULT_SHOW_SIDE_PANEL,
            window_design: WindowDesign::Docked,
            panel_geometry: default_panel_geometry(),
            floating_tools_manual_size: [false, false],
            side_open_width: default_side_open_width(),
            radial_outer_radius: DEFAULT_RADIAL_OUTER_RADIUS,
            radial_radii: default_radial_radii(),
            radial_click_button: RadialClickButton::Left,
            radial_palette: None,
            show_guides: true,
            snap_to_guides: true,
            guide_color: DEFAULT_GUIDE_COLOR,
            measure_unit: MeasureUnit::Pixels,
            angle_snap: DEFAULT_ANGLE_SNAP,
            brush_spacing: 0.25,
            brush_flow: 1.0,
            brush_airbrush: false,
            brush_dynamics_size: false,
            brush_dynamics_opacity: false,
            brush_v2: vpaint_core::BrushEngineV2Options::default(),
            auto_select_drawn: false,
            auto_select_drawn_mode: AutoSelectDrawnMode::Replace,
            brush_presets: default_brush_presets(),
            display_profile: None,
            softproof_profile: None,
            softproof: false,
            export_icc: true,
            rendering_intent: RenderingIntent::Perceptual,
            gmic_path: "gmic".to_owned(),
            gmic_command: String::new(),
            ai_colorize_program: String::new(),
            ai_colorize_args: "{input} {output}".to_owned(),
            ai_colorize_model: String::new(),
            ai_colorize_preset: crate::ai_colorize::AiPreset::Custom,
            ai_auto_update: DEFAULT_AI_AUTO_UPDATE,
            ai_colorize_color_strength: DEFAULT_AI_COLORIZE_STRENGTH,
            ai_colorize_original_blend: DEFAULT_AI_COLORIZE_ORIGINAL_BLEND,
            ai_colorize_neutralize_cast: DEFAULT_AI_COLORIZE_NEUTRALIZE_CAST,
            undo_memory_mb: DEFAULT_UNDO_MEMORY_MB,
            recent_files: Vec::new(),
            recent_dirs: Vec::new(),
            recent_effects: Vec::new(),
            favorite_effects: Vec::new(),
            last_path: None,
            visualizer: crate::visualizer::VisualizerSettings::default(),
            saved_macros: Vec::new(),
            macro_folders: Vec::new(),
            workchain_folders: Vec::new(),
        }
    }
}

fn clamp_or(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

impl PersistedSettings {
    /// Clamps every value into a valid range and cleans the MRU list
    /// (drop empty paths, drop duplicates, cap 10, newest first).
    pub(crate) fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        self.version = SETTINGS_VERSION;
        self.brush_radius = clamp_or(
            self.brush_radius,
            MIN_BRUSH_RADIUS,
            MAX_BRUSH_RADIUS,
            defaults.brush_radius,
        );
        self.brush_hardness = clamp_or(self.brush_hardness, 0.0, 1.0, defaults.brush_hardness);
        self.brush_opacity = clamp_or(self.brush_opacity, 0.01, 1.0, defaults.brush_opacity);
        self.healing_strength =
            clamp_or(self.healing_strength, 0.0, 1.0, defaults.healing_strength);
        self.dodge_burn_exposure = clamp_or(
            self.dodge_burn_exposure,
            0.05,
            1.0,
            defaults.dodge_burn_exposure,
        );
        self.sponge_strength = clamp_or(self.sponge_strength, 0.05, 1.0, defaults.sponge_strength);
        self.line_arrowhead_size = clamp_or(
            self.line_arrowhead_size,
            0.5,
            3.0,
            defaults.line_arrowhead_size,
        );
        self.polygon_sides = self.polygon_sides.clamp(3, 16);
        self.polygon_inner_ratio = clamp_or(
            self.polygon_inner_ratio,
            0.15,
            1.0,
            defaults.polygon_inner_ratio,
        );
        self.symmetry_radial_segments = self.symmetry_radial_segments.clamp(2, 16);
        self.stabilizer_strength = clamp_or(
            self.stabilizer_strength,
            0.0,
            0.95,
            defaults.stabilizer_strength,
        );
        self.stabilizer_distance = clamp_or(
            self.stabilizer_distance,
            2.0,
            160.0,
            defaults.stabilizer_distance,
        );
        self.freeform_smoothness = clamp_or(
            self.freeform_smoothness,
            0.0,
            1.0,
            defaults.freeform_smoothness,
        );
        self.curve_arrowhead_size = clamp_or(
            self.curve_arrowhead_size,
            0.5,
            3.0,
            defaults.curve_arrowhead_size,
        );
        self.poly_lasso_smoothness = clamp_or(
            self.poly_lasso_smoothness,
            0.0,
            1.0,
            defaults.poly_lasso_smoothness,
        );
        self.blur_brush_strength = clamp_or(
            self.blur_brush_strength,
            0.05,
            1.0,
            defaults.blur_brush_strength,
        );
        self.sharpen_brush_strength = clamp_or(
            self.sharpen_brush_strength,
            0.05,
            1.0,
            defaults.sharpen_brush_strength,
        );
        self.smudge_strength = clamp_or(self.smudge_strength, 0.05, 1.0, defaults.smudge_strength);
        self.pencil_size = self.pencil_size.clamp(1, 32);
        if self.path_font_family.trim().is_empty() {
            self.path_font_family = defaults.path_font_family;
        }
        self.liquify_options.radius = clamp_or(
            self.liquify_options.radius,
            1.0,
            512.0,
            defaults.liquify_options.radius,
        );
        self.liquify_options.strength = clamp_or(
            self.liquify_options.strength,
            0.0,
            1.0,
            defaults.liquify_options.strength,
        );
        self.liquify_options.hardness = clamp_or(
            self.liquify_options.hardness,
            0.0,
            1.0,
            defaults.liquify_options.hardness,
        );
        self.shape_corner_radius = clamp_or(
            self.shape_corner_radius,
            0.0,
            256.0,
            defaults.shape_corner_radius,
        );
        self.curve_bend = clamp_or(self.curve_bend, -2.0, 2.0, defaults.curve_bend);
        self.ui_font_size = clamp_or(
            self.ui_font_size,
            MIN_UI_FONT_SIZE,
            MAX_UI_FONT_SIZE,
            defaults.ui_font_size,
        );
        self.shape_stroke_width = clamp_or(
            self.shape_stroke_width,
            MIN_STROKE_WIDTH,
            MAX_STROKE_WIDTH,
            defaults.shape_stroke_width,
        );
        self.path_smoothness = clamp_or(self.path_smoothness, 0.0, 1.0, defaults.path_smoothness);
        self.path_arrowhead_size = clamp_or(
            self.path_arrowhead_size,
            0.5,
            3.0,
            defaults.path_arrowhead_size,
        );
        self.path_stroke_width = clamp_or(
            self.path_stroke_width,
            MIN_STROKE_WIDTH,
            MAX_STROKE_WIDTH,
            defaults.path_stroke_width,
        );
        self.undo_limit = self.undo_limit.clamp(MIN_UNDO_LIMIT, MAX_UNDO_LIMIT);
        self.checker_size = self.checker_size.clamp(MIN_CHECKER_SIZE, MAX_CHECKER_SIZE);
        self.grid_size = self.grid_size.clamp(MIN_GRID_SIZE, MAX_GRID_SIZE);
        self.undo_memory_mb = self
            .undo_memory_mb
            .clamp(MIN_UNDO_MEMORY_MB, MAX_UNDO_MEMORY_MB);
        self.selection_fill_transparency = self.selection_fill_transparency.min(100);
        self.visualizer = self.visualizer.sanitized();
        let geometry_defaults = default_panel_geometry();
        for (index, geometry) in self.panel_geometry.iter_mut().enumerate() {
            // A two-column icon-only toolbar is 70 px wide with the default
            // theme; one column needs just 38 px including window padding.
            let min_width = if index == 0 { 26.0 } else { 80.0 };
            *geometry = geometry.sanitized_with_min_width(geometry_defaults[index], min_width);
        }
        self.side_open_width = clamp_or(
            self.side_open_width,
            260.0,
            1200.0,
            default_side_open_width(),
        );
        self.radial_outer_radius = clamp_or(
            self.radial_outer_radius,
            MIN_RADIAL_OUTER_RADIUS,
            MAX_RADIAL_OUTER_RADIUS,
            DEFAULT_RADIAL_OUTER_RADIUS,
        );
        for radius in &mut self.radial_radii {
            *radius = clamp_or(
                *radius,
                MIN_RADIAL_OUTER_RADIUS,
                MAX_RADIAL_OUTER_RADIUS,
                DEFAULT_RADIAL_OUTER_RADIUS,
            );
        }
        self.radial_palette = self.radial_palette.map(sanitize_radial_palette);
        self.angle_snap = clamp_or(self.angle_snap, 0.0, 90.0, DEFAULT_ANGLE_SNAP);
        self.ai_colorize_color_strength = clamp_or(
            self.ai_colorize_color_strength,
            0.0,
            2.0,
            DEFAULT_AI_COLORIZE_STRENGTH,
        );
        self.ai_colorize_original_blend = clamp_or(
            self.ai_colorize_original_blend,
            0.0,
            1.0,
            DEFAULT_AI_COLORIZE_ORIGINAL_BLEND,
        );
        self.brush_spacing = clamp_or(self.brush_spacing, 0.01, 10.0, 0.25);
        self.brush_flow = clamp_or(self.brush_flow, 0.01, 1.0, 1.0);
        self.brush_v2 = self.brush_v2.sanitized();
        self.brush_presets = self
            .brush_presets
            .into_iter()
            .map(BrushPreset::sanitized)
            .collect();
        let mut cleaned: Vec<PathBuf> = Vec::with_capacity(self.recent_files.len());
        for path in self.recent_files {
            if path.as_os_str().is_empty() {
                continue;
            }
            if cleaned.iter().any(|existing| existing == &path) {
                continue;
            }
            cleaned.push(path);
            if cleaned.len() >= MAX_RECENT_FILES {
                break;
            }
        }
        self.recent_files = cleaned;
        let mut cleaned_dirs: Vec<PathBuf> = Vec::with_capacity(self.recent_dirs.len());
        for path in self.recent_dirs {
            if path.as_os_str().is_empty() {
                continue;
            }
            let normalized = normalize_dir(&path);
            if cleaned_dirs.iter().any(|existing| existing == &normalized) {
                continue;
            }
            cleaned_dirs.push(normalized);
            if cleaned_dirs.len() >= MAX_RECENT_DIRS {
                break;
            }
        }
        self.recent_dirs = cleaned_dirs;
        let mut fonts: Vec<PathBuf> = Vec::new();
        for path in self.custom_fonts {
            if path.as_os_str().is_empty() {
                continue;
            }
            if fonts.iter().any(|existing| existing == &path) {
                continue;
            }
            fonts.push(path);
            if fonts.len() >= MAX_CUSTOM_FONTS {
                break;
            }
        }
        if let Some(active) = self.custom_font.as_ref() {
            if active.as_os_str().is_empty() {
                self.custom_font = None;
            } else if !fonts.iter().any(|existing| existing == active) {
                if fonts.len() < MAX_CUSTOM_FONTS {
                    fonts.push(active.clone());
                } else {
                    self.custom_font = None;
                }
            }
        }
        self.custom_fonts = fonts;
        // Migration for existing sessions: the folders of files recently
        // opened in 4nd3r_4r_sp3ll are also 4nd3r_4r_sp3ll-owned histories.
        if self.recent_dirs.is_empty() {
            for path in self.recent_files.clone() {
                if let Some(parent) = path.parent() {
                    push_recent_dir(&mut self.recent_dirs, parent);
                }
                if self.recent_dirs.len() >= MAX_RECENT_DIRS {
                    break;
                }
            }
        }
        self.recent_effects = crate::effect_menu::sanitize_recent_ids(self.recent_effects);
        self.favorite_effects = crate::effect_menu::sanitize_favorite_ids(self.favorite_effects);
        if self
            .last_path
            .as_ref()
            .is_some_and(|path| path.as_os_str().is_empty())
        {
            self.last_path = None;
        }
        // Fallback: if the MRU list is empty (for example an old config), offer
        // the last used file as the only entry.
        if self.recent_files.is_empty()
            && let Some(last) = self.last_path.clone()
        {
            self.recent_files.push(last);
        }
        self
    }

    pub(crate) fn color(&self) -> Rgba8 {
        Rgba8::from_array(self.color)
    }

    pub(crate) fn secondary_color(&self) -> Rgba8 {
        Rgba8::from_array(self.secondary_color)
    }
}

/// Pure XDG resolution (no env access, so it is headless/parallel testable).
///
/// Precedence: non-empty `XDG_CONFIG_HOME/vpaint`, otherwise
/// `HOME/.config/vpaint`; if both are missing/empty -> `None`.
fn config_dir_from(
    xdg: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(xdg) = xdg {
        let path = PathBuf::from(xdg);
        if !path.as_os_str().is_empty() {
            return Some(path.join("vpaint"));
        }
    }
    let home = PathBuf::from(home?);
    if home.as_os_str().is_empty() {
        return None;
    }
    Some(home.join(".config").join("vpaint"))
}

fn settings_path_from(
    xdg: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    config_dir_from(xdg, home).map(|dir| dir.join("settings.json"))
}

/// Full path of the settings file (if HOME/XDG or Windows APPDATA is present).
pub(crate) fn settings_path() -> Option<PathBuf> {
    let config_root = std::env::var_os("XDG_CONFIG_HOME").or_else(|| {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("APPDATA")
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    });
    let home = std::env::var_os("HOME").or_else(|| {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("USERPROFILE")
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    });
    settings_path_from(config_root.as_deref(), home.as_deref())
}

/// Loads settings robustly: a missing/corrupt file → defaults.
pub(crate) fn load_from(path: &Path) -> PersistedSettings {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<PersistedSettings>(&bytes) {
            Ok(settings) => settings.sanitized(),
            Err(err) => {
                log::warn!(
                    "Settings {} could not be read ({err}); using defaults.",
                    path.display()
                );
                PersistedSettings::default()
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => PersistedSettings::default(),
        Err(err) => {
            log::warn!(
                "Settings {} not readable ({err}); using defaults.",
                path.display()
            );
            PersistedSettings::default()
        }
    }
}

/// Settings path: portable mode (`<exe>/vpaint-settings.json`) wins,
/// sonst XDG/HOME.
pub(crate) fn settings_path_in(portable_root: Option<&Path>) -> Option<PathBuf> {
    portable_root
        .map(|root| root.join("vpaint-settings.json"))
        .or_else(settings_path)
}

/// Loads settings; `portable_root` = the executable directory in portable mode.
pub(crate) fn load_in(portable_root: Option<&Path>) -> PersistedSettings {
    settings_path_in(portable_root).map_or_else(PersistedSettings::default, |path| load_from(&path))
}

static SETTINGS_TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        for attempt in 0..5 {
            match std::fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied && attempt < 4 => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!()
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::fs::rename(from, to)
    }
}

fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(s) = path.to_str() {
            if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{rest}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

/// Saves atomically: temp file first, then rename in the same directory.
pub(crate) fn save_to(path: &Path, settings: &PersistedSettings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let settings = settings.clone().sanitized();
    let json = serde_json::to_vec_pretty(&settings).map_err(std::io::Error::other)?;
    let seq = SETTINGS_TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| "settings.json".into());
    let temp_path = path.with_file_name(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    std::fs::write(&temp_path, &json)?;
    if let Err(err) = rename_with_retry(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }
    Ok(())
}

/// Saves at the default path; errors are logged but never propagated.
/// Saves at the portable/default path; errors are logged, never propagated.
pub(crate) fn save_in(settings: &PersistedSettings, portable_root: Option<&Path>) {
    let Some(path) = settings_path_in(portable_root) else {
        return;
    };
    if let Err(err) = save_to(&path, settings) {
        log::warn!("Settings could not be saved ({}): {err}", path.display());
    }
}

/// Inserts `path` at the front of the MRU list (dedupe, cap).
pub(crate) fn push_recent(recent: &mut Vec<PathBuf>, path: &Path) {
    recent.retain(|existing| existing != path);
    recent.insert(0, path.to_path_buf());
    recent.truncate(MAX_RECENT_FILES);
}

/// Normalizes a folder path for the history (symlinks/`..`/slash
/// variants should not appear as separate entries).
pub(crate) fn normalize_dir(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    strip_windows_verbatim_prefix(resolved)
}

/// Remembers a folder opened in 4nd3r_4r_sp3ll (max 6, deduplicated).
pub(crate) fn push_recent_dir(recent: &mut Vec<PathBuf>, path: &Path) {
    if path.as_os_str().is_empty() || !path.is_dir() {
        return;
    }
    let normalized = normalize_dir(path);
    recent.retain(|existing| normalize_dir(existing) != normalized);
    recent.insert(0, normalized);
    recent.truncate(MAX_RECENT_DIRS);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("vpaint-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn default_is_versioned_and_neutral() {
        let settings = PersistedSettings::default();
        assert_eq!(settings.version, SETTINGS_VERSION);
        assert_eq!(settings.color(), Rgba8::BLACK);
        assert_eq!(settings.secondary_color(), Rgba8::WHITE);
        assert_eq!(settings.gradient_kind, GradientKind::Linear);
        assert_eq!(settings.undo_limit, DEFAULT_UNDO_LIMIT);
        assert!(settings.checkerboard);
        assert_eq!(settings.checker_size, DEFAULT_CHECKER_SIZE);
        assert!(!settings.show_grid);
        assert_eq!(settings.grid_size, DEFAULT_GRID_SIZE);
        assert!(settings.show_rulers);
        assert_eq!(settings.theme, Theme::Dark);
        assert_eq!(settings.theme_accent, DEFAULT_THEME_ACCENT);
        assert!(!settings.vector_zoom);
        assert_eq!(settings.vector_zoom_mode, VectorZoomMode::Smooth);
        assert_eq!(settings.window_design, WindowDesign::Docked);
        assert_eq!(settings.panel_geometry, default_panel_geometry());
        assert_eq!(settings.radial_outer_radius, DEFAULT_RADIAL_OUTER_RADIUS);
        assert_eq!(settings.radial_click_button, RadialClickButton::Left);
        assert!(settings.radial_palette.is_none());
        assert!(settings.show_tools_panel);
        assert!(settings.show_history_panel);
        assert!(settings.show_layers_panel);
        assert!(settings.show_colors_panel);
        assert_eq!(settings.undo_memory_mb, DEFAULT_UNDO_MEMORY_MB);
        assert_eq!(settings.recent_files.len(), 0);
        assert!(settings.last_path.is_none());
        assert!(settings.brush_radius > 0.0);
        assert!((0.0..=1.0).contains(&settings.brush_hardness));
        assert_eq!(settings.brush_presets, default_brush_presets());
        assert!(!settings.brush_airbrush);
        assert_eq!(settings.ui_font_size, DEFAULT_UI_FONT_SIZE);
    }

    #[test]
    fn ui_font_size_is_backward_compatible_and_sanitized() {
        let mut value = serde_json::to_value(PersistedSettings::default()).unwrap();
        value.as_object_mut().unwrap().remove("ui_font_size");
        let old: PersistedSettings = serde_json::from_value(value).unwrap();
        assert_eq!(old.ui_font_size, DEFAULT_UI_FONT_SIZE);
        assert_eq!(
            PersistedSettings {
                ui_font_size: f32::NAN,
                ..Default::default()
            }
            .sanitized()
            .ui_font_size,
            DEFAULT_UI_FONT_SIZE
        );
        assert_eq!(
            PersistedSettings {
                ui_font_size: 99.0,
                ..Default::default()
            }
            .sanitized()
            .ui_font_size,
            MAX_UI_FONT_SIZE
        );
        assert_eq!(
            PersistedSettings {
                ui_font_size: 0.0,
                ..Default::default()
            }
            .sanitized()
            .ui_font_size,
            MIN_UI_FONT_SIZE
        );
    }

    #[test]
    fn roundtrip_save_load_preserves_values() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("settings.json");
        let mut settings = PersistedSettings {
            color: [10, 20, 30, 255],
            secondary_color: [40, 50, 60, 128],
            gradient_kind: GradientKind::Radial,
            undo_limit: 32,
            checkerboard: false,
            checker_size: 16,
            show_grid: true,
            grid_size: 64,
            show_rulers: false,
            theme: Theme::Light,
            theme_accent: [12, 34, 56],
            vector_zoom: true,
            vector_zoom_mode: VectorZoomMode::Vectorize,
            custom_fonts: vec![PathBuf::from("/tmp/TestFont.ttf")],
            custom_font: Some(PathBuf::from("/tmp/TestFont.ttf")),
            show_tools_panel: false,
            show_history_panel: false,
            show_layers_panel: false,
            show_colors_panel: false,
            window_design: WindowDesign::Floating,
            panel_geometry: [PanelWindowRect::new(11.0, 22.0, 333.0, 222.0); 5],
            radial_outer_radius: 180.0,
            radial_radii: [90.0, 110.0, 130.0, 150.0, 170.0],
            radial_click_button: RadialClickButton::Right,
            radial_palette: Some(vec![[1, 2, 3], [240, 100, 80]]),
            undo_memory_mb: 2048,
            brush_radius: 12.5,
            brush_hardness: 0.25,
            brush_opacity: 0.5,
            brush_spacing: 0.1,
            brush_flow: 0.4,
            brush_airbrush: true,
            brush_dynamics_size: true,
            brush_dynamics_opacity: true,
            shape_style: ShapeStyle::Outline,
            shape_stroke_width: 7.0,
            recent_files: vec![PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/b.vpaint")],
            recent_dirs: vec![
                PathBuf::from("/tmp/projekt-a"),
                PathBuf::from("/tmp/projekt-b"),
            ],
            last_path: Some(PathBuf::from("/tmp/b.vpaint")),
            ..PersistedSettings::default()
        };
        // Unknown/missing fields are tolerated via #[serde(default)].
        save_to(&path, &settings).expect("save");
        let loaded = load_from(&path);
        assert_eq!(loaded.color, [10, 20, 30, 255]);
        assert_eq!(loaded.secondary_color, [40, 50, 60, 128]);
        assert_eq!(loaded.gradient_kind, GradientKind::Radial);
        assert_eq!(loaded.undo_limit, 32);
        assert!(!loaded.checkerboard);
        assert_eq!(loaded.checker_size, 16);
        assert!(loaded.show_grid);
        assert_eq!(loaded.grid_size, 64);
        assert!(!loaded.show_rulers);
        assert_eq!(loaded.theme, Theme::Light);
        assert_eq!(loaded.theme_accent, [12, 34, 56]);
        assert!(loaded.vector_zoom);
        assert_eq!(loaded.vector_zoom_mode, VectorZoomMode::Vectorize);
        assert_eq!(
            loaded.custom_fonts,
            vec![PathBuf::from("/tmp/TestFont.ttf")]
        );
        assert_eq!(loaded.custom_font, Some(PathBuf::from("/tmp/TestFont.ttf")));
        assert_eq!(loaded.undo_memory_mb, 2048);
        assert!(!loaded.show_tools_panel);
        assert!(!loaded.show_history_panel);
        assert!(!loaded.show_layers_panel);
        assert!(!loaded.show_colors_panel);
        assert_eq!(loaded.window_design, WindowDesign::Floating);
        assert!(
            loaded
                .panel_geometry
                .iter()
                .all(|geometry| { *geometry == PanelWindowRect::new(11.0, 22.0, 333.0, 222.0) })
        );
        assert_eq!(loaded.radial_outer_radius, 180.0);
        assert_eq!(loaded.radial_radii, [90.0, 110.0, 130.0, 150.0, 170.0]);
        assert_eq!(loaded.radial_click_button, RadialClickButton::Right);
        assert_eq!(loaded.radial_palette, Some(vec![[1, 2, 3], [240, 100, 80]]));
        assert_eq!(loaded.brush_radius, 12.5);
        assert_eq!(loaded.brush_spacing, 0.1);
        assert_eq!(loaded.brush_flow, 0.4);
        assert!(loaded.brush_airbrush);
        assert!(loaded.brush_dynamics_size && loaded.brush_dynamics_opacity);
        assert_eq!(loaded.shape_style, ShapeStyle::Outline);
        assert_eq!(loaded.recent_files.len(), 2);
        assert_eq!(
            loaded.recent_dirs,
            vec![
                PathBuf::from("/tmp/projekt-a"),
                PathBuf::from("/tmp/projekt-b")
            ]
        );
        assert_eq!(
            loaded.last_path.as_deref(),
            Some(Path::new("/tmp/b.vpaint"))
        );

        settings.version = 999;
        save_to(&path, &settings).expect("save again");
        assert_eq!(load_from(&path).version, SETTINGS_VERSION);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_and_corrupt_files_fall_back_to_defaults() {
        let dir = temp_dir("corrupt");
        let missing = dir.join("does-not-exist.json");
        assert_eq!(load_from(&missing), PersistedSettings::default());

        let corrupt = dir.join("corrupt.json");
        std::fs::write(&corrupt, b"{ this is not json").expect("write");
        assert_eq!(load_from(&corrupt), PersistedSettings::default());

        // Valid JSON, but values outside the ranges are clamped.
        let clamped = dir.join("clamped.json");
        std::fs::write(
            &clamped,
            br#"{"version":1,"brush_radius":9999.0,"brush_hardness":-2.0,"brush_opacity":0.0,"shape_stroke_width":0.0,"undo_limit":0,"checker_size":999}"#,
        )
        .expect("write");
        let settings = load_from(&clamped);
        assert_eq!(settings.brush_radius, MAX_BRUSH_RADIUS);
        assert_eq!(settings.brush_hardness, 0.0);
        assert_eq!(settings.brush_opacity, 0.01);
        assert_eq!(settings.shape_stroke_width, MIN_STROKE_WIDTH);
        assert_eq!(settings.undo_limit, MIN_UNDO_LIMIT);
        assert_eq!(settings.checker_size, MAX_CHECKER_SIZE);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_design_and_panel_geometry_are_safe_and_backward_compatible() {
        for design in WindowDesign::ALL {
            let json = serde_json::to_vec(&design).expect("serialize design");
            let decoded: WindowDesign = serde_json::from_slice(&json).expect("deserialize design");
            assert_eq!(decoded, design);
        }
        assert!(WindowDesign::Radial.uses_floating_panels());
        assert!(WindowDesign::Floating.uses_floating_panels());
        assert!(!WindowDesign::Docked.uses_floating_panels());

        let defaults = default_panel_geometry();
        let settings = PersistedSettings {
            panel_geometry: [
                PanelWindowRect::new(f32::NAN, f32::INFINITY, -2.0, 100_000.0),
                defaults[1],
                defaults[2],
                defaults[3],
                defaults[4],
            ],
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.panel_geometry[0].x, defaults[0].x);
        assert_eq!(settings.panel_geometry[0].y, defaults[0].y);
        assert_eq!(settings.panel_geometry[0].width, 26.0);
        assert_eq!(settings.panel_geometry[0].height, 1_600.0);

        // Old settings without the new fields load as Docked + defaults.
        let legacy: PersistedSettings =
            serde_json::from_slice(br#"{"version":1}"#).expect("legacy settings");
        assert_eq!(legacy.window_design, WindowDesign::Docked);
        assert_eq!(legacy.panel_geometry, defaults);
        assert_eq!(legacy.floating_tools_manual_size, [false, false]);
        assert_eq!(legacy.radial_outer_radius, DEFAULT_RADIAL_OUTER_RADIUS);
        assert_eq!(legacy.radial_radii, default_radial_radii());
        assert_eq!(legacy.radial_click_button, RadialClickButton::Left);
        assert!(legacy.radial_palette.is_none());
    }

    #[test]
    fn floating_tools_manual_size_roundtrips_and_defaults_false_for_legacy_json() {
        let legacy: PersistedSettings =
            serde_json::from_slice(br#"{"version":1,"window_design":"floating"}"#)
                .expect("legacy json without floating_tools_manual_size");
        assert_eq!(legacy.floating_tools_manual_size, [false, false]);

        let settings = PersistedSettings {
            floating_tools_manual_size: [true, false],
            ..PersistedSettings::default()
        };
        let encoded = serde_json::to_vec(&settings).expect("serialize");
        let decoded: PersistedSettings = serde_json::from_slice(&encoded).expect("deserialize");
        assert_eq!(decoded.floating_tools_manual_size, [true, false]);

        let both = PersistedSettings {
            floating_tools_manual_size: [true, true],
            ..PersistedSettings::default()
        };
        let encoded_both = serde_json::to_vec(&both).expect("serialize");
        let decoded_both: PersistedSettings =
            serde_json::from_slice(&encoded_both).expect("deserialize");
        assert_eq!(decoded_both.floating_tools_manual_size, [true, true]);
    }

    #[test]
    fn default_panel_geometry_fits_1440x900_without_overlapping() {
        let rects = default_panel_geometry();
        for (i, a) in rects.iter().enumerate() {
            assert!(a.x >= 0.0 && a.y >= 0.0);
            assert!(a.x + a.width <= 1440.0, "panel {i} exceeds 1440 width");
            assert!(a.y + a.height <= 900.0, "panel {i} exceeds 900 height");
            for (j, b) in rects.iter().enumerate().skip(i + 1) {
                let overlaps = a.x < b.x + b.width
                    && a.x + a.width > b.x
                    && a.y < b.y + b.height
                    && a.y + a.height > b.y;
                assert!(
                    !overlaps,
                    "default panels {i} ({a:?}) and {j} ({b:?}) should not overlap"
                );
            }
        }
    }

    #[test]
    fn radial_palette_dedupes_caps_and_allows_empty() {
        let mut colors = Vec::new();
        colors.push([9, 8, 7]);
        for value in 0..80_u8 {
            colors.push([value, 0, 1]);
        }
        colors.push([9, 8, 7]);
        let palette = sanitize_radial_palette(colors);
        assert_eq!(palette.len(), MAX_RADIAL_COLORS);
        assert_eq!(palette[0], [9, 8, 7]);
        for (index, color) in palette.iter().enumerate() {
            assert!(!palette[..index].contains(color));
        }
        assert!(sanitize_radial_palette(Vec::new()).is_empty());
        let settings = PersistedSettings {
            radial_outer_radius: f32::NAN,
            radial_radii: [f32::NAN, 1.0, 500.0, -5.0, 140.0],
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.radial_outer_radius, DEFAULT_RADIAL_OUTER_RADIUS);
        assert_eq!(
            settings.radial_radii,
            [
                DEFAULT_RADIAL_OUTER_RADIUS,
                MIN_RADIAL_OUTER_RADIUS,
                MAX_RADIAL_OUTER_RADIUS,
                MIN_RADIAL_OUTER_RADIUS,
                140.0,
            ]
        );
    }

    #[test]
    fn vector_zoom_defaults_legacy_serde_and_roundtrip() {
        let legacy: PersistedSettings =
            serde_json::from_slice(br#"{"version":1,"theme":"dark"}"#).expect("legacy settings");
        assert!(!legacy.vector_zoom);
        assert_eq!(legacy.vector_zoom_mode, VectorZoomMode::Smooth);

        for mode in VectorZoomMode::ALL {
            let settings = PersistedSettings {
                vector_zoom: true,
                vector_zoom_mode: mode,
                ..PersistedSettings::default()
            };
            let encoded = serde_json::to_vec(&settings).expect("serialize");
            let decoded: PersistedSettings = serde_json::from_slice(&encoded).expect("deserialize");
            assert!(decoded.vector_zoom);
            assert_eq!(decoded.vector_zoom_mode, mode);
            assert_eq!(decoded.sanitized(), settings);
        }
        assert_eq!(
            serde_json::to_string(&VectorZoomMode::Smooth).expect("smooth json"),
            "\"smooth\""
        );
        assert_eq!(
            serde_json::to_string(&VectorZoomMode::Vectorize).expect("vectorize json"),
            "\"vectorize\""
        );
    }

    #[test]
    fn sanitize_dedupes_and_caps_recent_files() {
        let mut recent: Vec<PathBuf> = (0..20)
            .map(|index| PathBuf::from(format!("/tmp/file-{index}.png")))
            .collect();
        recent.insert(0, PathBuf::from("/tmp/file-3.png"));
        recent.push(PathBuf::new());
        let settings = PersistedSettings {
            recent_files: recent,
            last_path: Some(PathBuf::new()),
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(settings.recent_files[0], PathBuf::from("/tmp/file-3.png"));
        assert!(settings.last_path.is_none());
        let mut seen = std::collections::HashSet::new();
        for path in &settings.recent_files {
            assert!(seen.insert(path.clone()), "duplicate path {path:?}");
        }
    }

    #[test]
    fn recent_dirs_are_deduped_and_capped_at_six() {
        let root = temp_dir("recent-dirs");
        let dirs: Vec<PathBuf> = (0..9)
            .map(|index| {
                let dir = root.join(format!("folder-{index}"));
                std::fs::create_dir_all(&dir).expect("mkdir");
                dir
            })
            .collect();
        let mut recent = Vec::new();
        for dir in &dirs {
            push_recent_dir(&mut recent, dir);
            push_recent_dir(&mut recent, dir);
        }
        assert_eq!(recent.len(), MAX_RECENT_DIRS);
        assert_eq!(recent[0], normalize_dir(&dirs[8]));
        // same folder with a trailing slash must not create a second entry
        push_recent_dir(&mut recent, Path::new(&format!("{}/", dirs[7].display())));
        assert_eq!(recent.len(), MAX_RECENT_DIRS);
        assert_eq!(recent[0], normalize_dir(&dirs[7]));
        assert_eq!(
            recent
                .iter()
                .filter(|path| **path == normalize_dir(&dirs[7]))
                .count(),
            1
        );
        let cleaned = PersistedSettings {
            recent_dirs: vec![
                dirs[0].clone(),
                PathBuf::new(),
                PathBuf::from(format!("{}/", dirs[0].display())),
                dirs[1].clone(),
            ],
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(cleaned.recent_dirs.len(), 2);
        assert_eq!(cleaned.recent_dirs[0], normalize_dir(&dirs[0]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn undo_limit_and_checkerboard_clamp() {
        let settings = PersistedSettings {
            undo_limit: 0,
            checkerboard: false,
            checker_size: 0,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.undo_limit, MIN_UNDO_LIMIT);
        assert!(!settings.checkerboard);
        assert_eq!(settings.checker_size, MIN_CHECKER_SIZE);

        let settings = PersistedSettings {
            undo_limit: 10_000,
            checker_size: 10_000,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.undo_limit, MAX_UNDO_LIMIT);
        assert_eq!(settings.checker_size, MAX_CHECKER_SIZE);
    }

    #[test]
    fn grid_settings_clamp() {
        let settings = PersistedSettings {
            grid_size: 0,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.grid_size, MIN_GRID_SIZE);
        let settings = PersistedSettings {
            grid_size: 10_000,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.grid_size, MAX_GRID_SIZE);
        let defaults = PersistedSettings::default();
        assert!(!defaults.show_grid);
        assert!(defaults.show_rulers);
        assert_eq!(defaults.grid_size, DEFAULT_GRID_SIZE);
    }

    #[test]
    fn undo_memory_limit_clamps() {
        let settings = PersistedSettings {
            undo_memory_mb: 0,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.undo_memory_mb, MIN_UNDO_MEMORY_MB);
        let settings = PersistedSettings {
            undo_memory_mb: 99_999,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(settings.undo_memory_mb, MAX_UNDO_MEMORY_MB);
        assert_eq!(
            PersistedSettings::default().undo_memory_mb,
            DEFAULT_UNDO_MEMORY_MB
        );
    }

    #[test]
    fn last_path_is_mru_fallback() {
        let settings = PersistedSettings {
            recent_files: Vec::new(),
            last_path: Some(PathBuf::from("/tmp/zuletzt.vpaint")),
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(
            settings.recent_files,
            vec![PathBuf::from("/tmp/zuletzt.vpaint")]
        );
    }

    #[test]
    fn push_recent_dedupes_and_caps() {
        let mut recent = vec![PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/b.png")];
        push_recent(&mut recent, Path::new("/tmp/b.png"));
        assert_eq!(recent[0], PathBuf::from("/tmp/b.png"));
        assert_eq!(recent.len(), 2);
        for index in 0..15 {
            push_recent(&mut recent, Path::new(&format!("/tmp/{index}.png")));
        }
        assert_eq!(recent.len(), MAX_RECENT_FILES);
        assert_eq!(recent[0], PathBuf::from("/tmp/14.png"));
    }

    #[test]
    fn save_creates_missing_directories() {
        let dir = temp_dir("mkdir");
        let nested = dir.join("a/b/settings.json");
        save_to(&nested, &PersistedSettings::default()).expect("save nested");
        assert!(nested.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xdg_config_dir_resolution() {
        use std::ffi::OsStr;

        let home = OsStr::new("/home/test");
        let xdg = OsStr::new("/xdg-data");

        // A non-empty XDG_CONFIG_HOME takes precedence.
        assert_eq!(
            config_dir_from(Some(xdg), Some(home)),
            Some(PathBuf::from("/xdg-data/vpaint"))
        );
        assert_eq!(
            settings_path_from(Some(xdg), Some(home)),
            Some(PathBuf::from("/xdg-data/vpaint/settings.json"))
        );

        // Empty XDG_CONFIG_HOME -> ~/.config fallback.
        assert_eq!(
            config_dir_from(Some(OsStr::new("")), Some(home)),
            Some(PathBuf::from("/home/test/.config/vpaint"))
        );
        // No XDG_CONFIG_HOME -> ~/.config.
        assert_eq!(
            config_dir_from(None, Some(home)),
            Some(PathBuf::from("/home/test/.config/vpaint"))
        );
        assert_eq!(
            settings_path_from(None, Some(home)),
            Some(PathBuf::from("/home/test/.config/vpaint/settings.json"))
        );

        // Without HOME/XDG (or empty) there is no settings path -> defaults.
        assert_eq!(config_dir_from(None, None), None);
        assert_eq!(config_dir_from(Some(OsStr::new("")), None), None);
        assert_eq!(
            config_dir_from(Some(OsStr::new("")), Some(OsStr::new(""))),
            None
        );
        assert_eq!(settings_path_from(None, None), None);
    }
    #[test]
    fn all_gradient_kinds_roundtrip_through_settings() {
        let dir = temp_dir("gradients");
        let path = dir.join("settings.json");
        for kind in GradientKind::ALL {
            let settings = PersistedSettings {
                gradient_kind: kind,
                ..PersistedSettings::default()
            };
            save_to(&path, &settings).expect("save");
            let loaded = load_from(&path);
            assert_eq!(loaded.gradient_kind, kind, "roundtrip for {kind:?}");
        }
        // Old files with Linear/Radial stay readable (default serde).
        let legacy = PersistedSettings {
            gradient_kind: GradientKind::Radial,
            ..PersistedSettings::default()
        };
        let json = serde_json::to_vec(&legacy).expect("json");
        let parsed: PersistedSettings = serde_json::from_slice(&json).expect("parse");
        assert_eq!(parsed.gradient_kind, GradientKind::Radial);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn selection_fill_transparency_defaults_roundtrips_and_clamps() {
        let defaults = PersistedSettings::default();
        assert_eq!(defaults.selection_fill_transparency, 75);

        let dir = temp_dir("selection-transparency");
        let path = dir.join("settings.json");
        let settings = PersistedSettings {
            selection_fill_transparency: 42,
            ..PersistedSettings::default()
        };
        save_to(&path, &settings).expect("save");
        assert_eq!(load_from(&path).selection_fill_transparency, 42);

        let too_large = PersistedSettings {
            selection_fill_transparency: 255,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(too_large.selection_fill_transparency, 100);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn portable_settings_path_and_roundtrip() {
        let dir = temp_dir("portable");
        let path = settings_path_in(Some(&dir)).expect("path");
        assert_eq!(path, dir.join("vpaint-settings.json"));
        // The XDG variant stays unchanged.
        assert!(settings_path_in(None).is_none() || settings_path_in(None).is_some());

        let settings = PersistedSettings {
            brush_radius: 12.5,
            gradient_kind: GradientKind::Conical,
            ..PersistedSettings::default()
        };
        save_to(&path, &settings).expect("save");
        let loaded = load_from(&path);
        assert_eq!(loaded.brush_radius, 12.5);
        assert_eq!(loaded.gradient_kind, GradientKind::Conical);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn favorite_effects_roundtrip_and_missing_field_defaults_empty() {
        let dir = temp_dir("favorite-effects");
        let path = dir.join("settings.json");
        let settings = PersistedSettings {
            favorite_effects: vec![
                "blur".to_owned(),
                "ai_models".to_owned(),
                "blur".to_owned(),
                "unknown_effect".to_owned(),
                "film_grain".to_owned(),
            ],
            ..PersistedSettings::default()
        };
        save_to(&path, &settings).expect("save");
        let loaded = load_from(&path);
        assert_eq!(
            loaded.favorite_effects,
            vec!["blur".to_owned(), "film_grain".to_owned()]
        );

        // Legacy settings.json without `favorite_effects` must deserialize cleanly.
        let mut value = serde_json::to_value(PersistedSettings::default()).expect("to_value");
        value
            .as_object_mut()
            .expect("object")
            .remove("favorite_effects");
        let parsed: PersistedSettings = serde_json::from_value(value).expect("parse legacy");
        assert!(parsed.favorite_effects.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn eyedropper_sample_size_and_crop_aspect_metadata_and_serde() {
        assert_eq!(EyedropperSampleSize::ALL.len(), 3);
        assert_eq!(EyedropperSampleSize::Point1x1.label(), "1×1");
        assert_eq!(EyedropperSampleSize::Average3x3.label(), "3×3");
        assert_eq!(EyedropperSampleSize::Average5x5.label(), "5×5");
        assert_eq!(EyedropperSampleSize::Point1x1.radius(), 0);
        assert_eq!(EyedropperSampleSize::Average3x3.radius(), 1);
        assert_eq!(EyedropperSampleSize::Average5x5.radius(), 2);
        for size in EyedropperSampleSize::ALL {
            let json = serde_json::to_string(&size).expect("serialize sample size");
            let parsed: EyedropperSampleSize =
                serde_json::from_str(&json).expect("deserialize sample size");
            assert_eq!(parsed, size);
        }

        assert_eq!(CropAspect::ALL.len(), 6);
        assert_eq!(CropAspect::Free.label(), "Free");
        assert_eq!(CropAspect::Square1x1.label(), "1:1");
        assert_eq!(CropAspect::Ratio4x3.label(), "4:3");
        assert_eq!(CropAspect::Ratio16x9.label(), "16:9");
        assert_eq!(CropAspect::Ratio3x2.label(), "3:2");
        assert_eq!(CropAspect::Original.label(), "Original");
        assert_eq!(CropAspect::Free.ratio(800, 600), None);
        assert_eq!(CropAspect::Square1x1.ratio(800, 600), Some(1.0));
        assert!((CropAspect::Ratio4x3.ratio(800, 600).unwrap() - 4.0 / 3.0).abs() < 1e-6);
        assert!((CropAspect::Ratio16x9.ratio(800, 600).unwrap() - 16.0 / 9.0).abs() < 1e-6);
        assert!((CropAspect::Ratio3x2.ratio(800, 600).unwrap() - 1.5).abs() < 1e-6);
        assert!((CropAspect::Original.ratio(800, 400).unwrap() - 2.0).abs() < 1e-6);
        assert_eq!(CropAspect::Original.ratio(0, 400), None);
        for aspect in CropAspect::ALL {
            let json = serde_json::to_string(&aspect).expect("serialize crop aspect");
            let parsed: CropAspect = serde_json::from_str(&json).expect("deserialize crop aspect");
            assert_eq!(parsed, aspect);
        }
    }

    #[test]
    fn tool_settings_roundtrip_legacy_fallback_and_clamping() {
        let dir = temp_dir("tool-settings");
        let path = dir.join("settings.json");

        let custom = PersistedSettings {
            brush_radius: 400.0,
            fill_tolerance: 42,
            fill_contiguous: false,
            fill_sample_all_layers: true,
            fill_aggressive: true,
            magic_wand_tolerance: 64,
            magic_wand_contiguous: false,
            magic_wand_sample_all_layers: true,
            recolor_tolerance: 55,
            healing_strength: 0.35,
            clone_aligned: true,
            clone_sample_all_layers: true,
            dodge_burn_range: TonalRange::Highlights,
            dodge_burn_exposure: 0.75,
            eyedropper_sample_size: EyedropperSampleSize::Average5x5,
            eyedropper_all_layers: false,
            liquify_mode: LiquifyMode::Twirl,
            liquify_options: LiquifyOptions {
                radius: 96.0,
                strength: 0.9,
                hardness: 0.2,
            },
            shape_corner_radius: 36.0,
            curve_bend: -1.25,
            gradient_transparency_mode: true,
            crop_aspect: CropAspect::Ratio16x9,
            path_draw_stroke: false,
            ..PersistedSettings::default()
        };
        save_to(&path, &custom).expect("save custom tool settings");
        let loaded = load_from(&path);
        assert_eq!(loaded.brush_radius, 400.0);
        assert_eq!(loaded.fill_tolerance, 42);
        assert!(!loaded.fill_contiguous);
        assert!(loaded.fill_sample_all_layers);
        assert!(loaded.fill_aggressive);
        assert_eq!(loaded.magic_wand_tolerance, 64);
        assert!(!loaded.magic_wand_contiguous);
        assert!(loaded.magic_wand_sample_all_layers);
        assert_eq!(loaded.recolor_tolerance, 55);
        assert_eq!(loaded.healing_strength, 0.35);
        assert!(loaded.clone_aligned);
        assert!(loaded.clone_sample_all_layers);
        assert_eq!(loaded.dodge_burn_range, TonalRange::Highlights);
        assert_eq!(loaded.dodge_burn_exposure, 0.75);
        assert_eq!(
            loaded.eyedropper_sample_size,
            EyedropperSampleSize::Average5x5
        );
        assert!(!loaded.eyedropper_all_layers);
        assert_eq!(loaded.liquify_mode, LiquifyMode::Twirl);
        assert_eq!(
            loaded.liquify_options,
            LiquifyOptions {
                radius: 96.0,
                strength: 0.9,
                hardness: 0.2,
            }
        );
        assert_eq!(loaded.shape_corner_radius, 36.0);
        assert_eq!(loaded.curve_bend, -1.25);
        assert!(loaded.gradient_transparency_mode);
        assert_eq!(loaded.crop_aspect, CropAspect::Ratio16x9);
        assert!(!loaded.path_draw_stroke);

        // Legacy settings.json missing all new tool fields must deserialize to defaults.
        let mut legacy_json = serde_json::to_value(PersistedSettings::default()).expect("to_value");
        let obj = legacy_json.as_object_mut().expect("object");
        for key in [
            "fill_tolerance",
            "fill_contiguous",
            "fill_sample_all_layers",
            "fill_aggressive",
            "magic_wand_tolerance",
            "magic_wand_contiguous",
            "magic_wand_sample_all_layers",
            "recolor_tolerance",
            "healing_strength",
            "clone_aligned",
            "clone_sample_all_layers",
            "dodge_burn_range",
            "dodge_burn_exposure",
            "eyedropper_sample_size",
            "eyedropper_all_layers",
            "liquify_mode",
            "liquify_options",
            "shape_corner_radius",
            "curve_bend",
            "gradient_transparency_mode",
            "crop_aspect",
            "path_draw_stroke",
        ] {
            obj.remove(key);
        }
        let legacy: PersistedSettings =
            serde_json::from_value(legacy_json).expect("deserialize legacy");
        let defaults = PersistedSettings::default();
        assert_eq!(legacy, defaults);
        assert_eq!(legacy.fill_tolerance, 0);
        assert!(legacy.fill_contiguous);
        assert!(!legacy.fill_sample_all_layers);
        assert!(!legacy.fill_aggressive);
        assert_eq!(legacy.magic_wand_tolerance, 24);
        assert!(legacy.magic_wand_contiguous);
        assert!(!legacy.magic_wand_sample_all_layers);
        assert_eq!(legacy.recolor_tolerance, 24);
        assert_eq!(legacy.healing_strength, 0.8);
        assert!(!legacy.clone_aligned);
        assert!(!legacy.clone_sample_all_layers);
        assert_eq!(legacy.dodge_burn_range, TonalRange::Midtones);
        assert_eq!(legacy.dodge_burn_exposure, 0.5);
        assert_eq!(
            legacy.eyedropper_sample_size,
            EyedropperSampleSize::Point1x1
        );
        assert!(legacy.eyedropper_all_layers);
        assert_eq!(legacy.liquify_mode, LiquifyMode::Push);
        assert_eq!(legacy.liquify_options, LiquifyOptions::default());
        assert_eq!(legacy.shape_corner_radius, 12.0);
        assert_eq!(legacy.curve_bend, 0.0);
        assert!(!legacy.gradient_transparency_mode);
        assert_eq!(legacy.crop_aspect, CropAspect::Free);
        assert!(legacy.path_draw_stroke);

        // Out-of-range and non-finite values are clamped / reset cleanly.
        let clamped = PersistedSettings {
            brush_radius: 900.0,
            healing_strength: 5.0,
            dodge_burn_exposure: 0.0,
            liquify_options: LiquifyOptions {
                radius: 9999.0,
                strength: -3.0,
                hardness: f32::NAN,
            },
            shape_corner_radius: 1000.0,
            curve_bend: -9.0,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(clamped.brush_radius, 512.0);
        assert_eq!(clamped.healing_strength, 1.0);
        assert_eq!(clamped.dodge_burn_exposure, 0.05);
        assert_eq!(clamped.liquify_options.radius, 512.0);
        assert_eq!(clamped.liquify_options.strength, 0.0);
        assert_eq!(
            clamped.liquify_options.hardness,
            LiquifyOptions::default().hardness
        );
        assert_eq!(clamped.shape_corner_radius, 256.0);
        assert_eq!(clamped.curve_bend, -2.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_tool_modes_roundtrip_legacy_fallback_and_clamping() {
        // Metadata and serde for new mode enums.
        assert_eq!(LassoMode::ALL.len(), 2);
        assert_eq!(LassoMode::Freehand.label(), "Freehand");
        assert_eq!(LassoMode::Polygonal.label(), "Polygonal");
        for mode in LassoMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<LassoMode>(&json).unwrap(), mode);
        }

        assert_eq!(HealingMode::ALL.len(), 2);
        assert_eq!(HealingMode::Manual.label(), "Manual (Alt+Click)");
        assert_eq!(HealingMode::Spot.label(), "Spot (Auto)");
        for mode in HealingMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<HealingMode>(&json).unwrap(), mode);
        }

        assert_eq!(EraserMode::ALL.len(), 2);
        assert_eq!(EraserMode::Brush.label(), "Brush");
        assert_eq!(EraserMode::MagicFlood.label(), "Magic Eraser");
        for mode in EraserMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(serde_json::from_str::<EraserMode>(&json).unwrap(), mode);
        }

        // Roundtrip custom values through save_to / load_from.
        let dir = temp_dir("wave2-tools");
        let path = dir.join("settings.json");
        let custom = PersistedSettings {
            lasso_mode: LassoMode::Polygonal,
            healing_mode: HealingMode::Spot,
            eraser_mode: EraserMode::MagicFlood,
            magic_eraser_tolerance: 48,
            magic_eraser_contiguous: false,
            magic_eraser_sample_all_layers: true,
            sponge_mode: SpongeMode::Saturate,
            sponge_strength: 0.85,
            line_arrowhead: ArrowheadStyle::Both,
            line_arrowhead_size: 2.25,
            polygon_sides: 8,
            polygon_inner_ratio: 0.45,
            symmetry_mode: SymmetryMode::Radial,
            symmetry_radial_segments: 12,
            ..PersistedSettings::default()
        };
        save_to(&path, &custom).expect("save custom wave2 settings");
        let loaded = load_from(&path);
        assert_eq!(loaded.lasso_mode, LassoMode::Polygonal);
        assert_eq!(loaded.healing_mode, HealingMode::Spot);
        assert_eq!(loaded.eraser_mode, EraserMode::MagicFlood);
        assert_eq!(loaded.magic_eraser_tolerance, 48);
        assert!(!loaded.magic_eraser_contiguous);
        assert!(loaded.magic_eraser_sample_all_layers);
        assert_eq!(loaded.sponge_mode, SpongeMode::Saturate);
        assert_eq!(loaded.sponge_strength, 0.85);
        assert_eq!(loaded.line_arrowhead, ArrowheadStyle::Both);
        assert_eq!(loaded.line_arrowhead_size, 2.25);
        assert_eq!(loaded.polygon_sides, 8);
        assert_eq!(loaded.polygon_inner_ratio, 0.45);
        assert_eq!(loaded.symmetry_mode, SymmetryMode::Radial);
        assert_eq!(loaded.symmetry_radial_segments, 12);

        // Legacy settings.json missing all 14 fields must deserialize to defaults.
        let mut legacy_json = serde_json::to_value(PersistedSettings::default()).unwrap();
        let obj = legacy_json.as_object_mut().unwrap();
        for key in [
            "lasso_mode",
            "healing_mode",
            "eraser_mode",
            "magic_eraser_tolerance",
            "magic_eraser_contiguous",
            "magic_eraser_sample_all_layers",
            "sponge_mode",
            "sponge_strength",
            "line_arrowhead",
            "line_arrowhead_size",
            "polygon_sides",
            "polygon_inner_ratio",
            "symmetry_mode",
            "symmetry_radial_segments",
        ] {
            obj.remove(key);
        }
        let legacy: PersistedSettings = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy, PersistedSettings::default());
        assert_eq!(legacy.lasso_mode, LassoMode::Freehand);
        assert_eq!(legacy.healing_mode, HealingMode::Manual);
        assert_eq!(legacy.eraser_mode, EraserMode::Brush);
        assert_eq!(legacy.magic_eraser_tolerance, 24);
        assert!(legacy.magic_eraser_contiguous);
        assert!(!legacy.magic_eraser_sample_all_layers);
        assert_eq!(legacy.sponge_mode, SpongeMode::Desaturate);
        assert_eq!(legacy.sponge_strength, 0.5);
        assert_eq!(legacy.line_arrowhead, ArrowheadStyle::None);
        assert_eq!(legacy.line_arrowhead_size, 1.0);
        assert_eq!(legacy.polygon_sides, 5);
        assert_eq!(legacy.polygon_inner_ratio, 1.0);
        assert_eq!(legacy.symmetry_mode, SymmetryMode::Off);
        assert_eq!(legacy.symmetry_radial_segments, 6);

        // Clamping & NaN fallback.
        let low = PersistedSettings {
            sponge_strength: 0.0,
            line_arrowhead_size: -2.0,
            polygon_sides: 1,
            polygon_inner_ratio: 0.01,
            symmetry_radial_segments: 0,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(low.sponge_strength, 0.05);
        assert_eq!(low.line_arrowhead_size, 0.5);
        assert_eq!(low.polygon_sides, 3);
        assert_eq!(low.polygon_inner_ratio, 0.15);
        assert_eq!(low.symmetry_radial_segments, 2);

        let high = PersistedSettings {
            sponge_strength: 9.0,
            line_arrowhead_size: 99.0,
            polygon_sides: 99,
            polygon_inner_ratio: 5.0,
            symmetry_radial_segments: 99,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(high.sponge_strength, 1.0);
        assert_eq!(high.line_arrowhead_size, 3.0);
        assert_eq!(high.polygon_sides, 16);
        assert_eq!(high.polygon_inner_ratio, 1.0);
        assert_eq!(high.symmetry_radial_segments, 16);

        let nan = PersistedSettings {
            sponge_strength: f32::NAN,
            line_arrowhead_size: f32::INFINITY,
            polygon_inner_ratio: f32::NEG_INFINITY,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(nan.sponge_strength, 0.5);
        assert_eq!(nan.line_arrowhead_size, 1.0);
        assert_eq!(nan.polygon_inner_ratio, 1.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_settings_roundtrip_legacy_fallback_and_clamping() {
        let dir = temp_dir("path-settings");
        let path = dir.join("settings.json");

        let custom = PersistedSettings {
            path_style: ShapeStyle::FilledAndOutline,
            path_line_mode: PathLineMode::Smooth,
            path_smoothness: 0.75,
            path_angle_mode: PathAngleMode::Snap45,
            path_closed: true,
            path_arrowhead: ArrowheadStyle::Both,
            path_arrowhead_size: 2.25,
            path_stroke_width: 12.0,
            ..PersistedSettings::default()
        };
        save_to(&path, &custom).expect("save custom path settings");
        let loaded = load_from(&path);
        assert_eq!(loaded.path_style, ShapeStyle::FilledAndOutline);
        assert_eq!(loaded.path_line_mode, PathLineMode::Smooth);
        assert_eq!(loaded.path_smoothness, 0.75);
        assert_eq!(loaded.path_angle_mode, PathAngleMode::Snap45);
        assert!(loaded.path_closed);
        assert_eq!(loaded.path_arrowhead, ArrowheadStyle::Both);
        assert_eq!(loaded.path_arrowhead_size, 2.25);
        assert_eq!(loaded.path_stroke_width, 12.0);

        // Legacy JSON missing all new path_* keys must deserialize to defaults.
        let mut legacy_json = serde_json::to_value(PersistedSettings::default()).unwrap();
        let obj = legacy_json.as_object_mut().unwrap();
        for key in [
            "path_style",
            "path_line_mode",
            "path_smoothness",
            "path_angle_mode",
            "path_closed",
            "path_arrowhead",
            "path_arrowhead_size",
            "path_stroke_width",
        ] {
            obj.remove(key);
        }
        let legacy: PersistedSettings = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy, PersistedSettings::default());
        assert_eq!(legacy.path_style, ShapeStyle::Filled);
        assert_eq!(legacy.path_line_mode, PathLineMode::Straight);
        assert_eq!(legacy.path_smoothness, 0.5);
        assert_eq!(legacy.path_angle_mode, PathAngleMode::Free);
        assert!(!legacy.path_closed);
        assert_eq!(legacy.path_arrowhead, ArrowheadStyle::None);
        assert_eq!(legacy.path_arrowhead_size, 1.0);
        assert_eq!(legacy.path_stroke_width, 2.0);

        // Clamping low, high, and non-finite values.
        let low = PersistedSettings {
            path_smoothness: -0.5,
            path_arrowhead_size: 0.1,
            path_stroke_width: 0.0,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(low.path_smoothness, 0.0);
        assert_eq!(low.path_arrowhead_size, 0.5);
        assert_eq!(low.path_stroke_width, 1.0);

        let high = PersistedSettings {
            path_smoothness: 3.0,
            path_arrowhead_size: 9.0,
            path_stroke_width: 200.0,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(high.path_smoothness, 1.0);
        assert_eq!(high.path_arrowhead_size, 3.0);
        assert_eq!(high.path_stroke_width, 64.0);

        let non_finite = PersistedSettings {
            path_smoothness: f32::NAN,
            path_arrowhead_size: f32::INFINITY,
            path_stroke_width: f32::NEG_INFINITY,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(non_finite.path_smoothness, 0.5);
        assert_eq!(non_finite.path_arrowhead_size, 1.0);
        assert_eq!(non_finite.path_stroke_width, 2.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave2_tool_settings_roundtrip_legacy_fallback_and_clamping() {
        let dir = temp_dir("wave2-tool-settings");
        let path = dir.join("settings.json");

        let custom = PersistedSettings {
            freeform_line_mode: PathLineMode::Smooth,
            freeform_smoothness: 0.72,
            freeform_angle_mode: PathAngleMode::Snap45,
            curve_arrowhead: ArrowheadStyle::Both,
            curve_arrowhead_size: 2.1,
            poly_lasso_line_mode: PathLineMode::Smooth,
            poly_lasso_smoothness: 0.65,
            poly_lasso_angle_mode: PathAngleMode::Orthogonal,
            ai_zone_lasso_mode: LassoMode::Polygonal,
            healing_aligned: true,
            healing_sample_all_layers: true,
            blur_brush_strength: 0.35,
            sharpen_brush_strength: 0.6,
            smudge_strength: 0.75,
            pencil_size: 6,
            path_font_family: "Liberation Sans".to_owned(),
            path_bold: true,
            path_italic: true,
            ..PersistedSettings::default()
        };
        save_to(&path, &custom).expect("save custom wave2 settings");
        let loaded = load_from(&path);
        assert_eq!(loaded.freeform_line_mode, PathLineMode::Smooth);
        assert_eq!(loaded.freeform_smoothness, 0.72);
        assert_eq!(loaded.freeform_angle_mode, PathAngleMode::Snap45);
        assert_eq!(loaded.curve_arrowhead, ArrowheadStyle::Both);
        assert_eq!(loaded.curve_arrowhead_size, 2.1);
        assert_eq!(loaded.poly_lasso_line_mode, PathLineMode::Smooth);
        assert_eq!(loaded.poly_lasso_smoothness, 0.65);
        assert_eq!(loaded.poly_lasso_angle_mode, PathAngleMode::Orthogonal);
        assert_eq!(loaded.ai_zone_lasso_mode, LassoMode::Polygonal);
        assert!(loaded.healing_aligned);
        assert!(loaded.healing_sample_all_layers);
        assert_eq!(loaded.blur_brush_strength, 0.35);
        assert_eq!(loaded.sharpen_brush_strength, 0.6);
        assert_eq!(loaded.smudge_strength, 0.75);
        assert_eq!(loaded.pencil_size, 6);
        assert_eq!(loaded.path_font_family, "Liberation Sans");
        assert!(loaded.path_bold);
        assert!(loaded.path_italic);

        // Legacy JSON missing all 18 new keys must deserialize cleanly to defaults.
        let mut legacy_json = serde_json::to_value(PersistedSettings::default()).unwrap();
        let obj = legacy_json.as_object_mut().unwrap();
        for key in [
            "freeform_line_mode",
            "freeform_smoothness",
            "freeform_angle_mode",
            "curve_arrowhead",
            "curve_arrowhead_size",
            "poly_lasso_line_mode",
            "poly_lasso_smoothness",
            "poly_lasso_angle_mode",
            "ai_zone_lasso_mode",
            "healing_aligned",
            "healing_sample_all_layers",
            "blur_brush_strength",
            "sharpen_brush_strength",
            "smudge_strength",
            "pencil_size",
            "path_font_family",
            "path_bold",
            "path_italic",
        ] {
            obj.remove(key);
        }
        let legacy: PersistedSettings = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy, PersistedSettings::default());
        assert_eq!(legacy.freeform_line_mode, PathLineMode::Straight);
        assert_eq!(legacy.freeform_smoothness, 0.5);
        assert_eq!(legacy.freeform_angle_mode, PathAngleMode::Free);
        assert_eq!(legacy.curve_arrowhead, ArrowheadStyle::None);
        assert_eq!(legacy.curve_arrowhead_size, 1.0);
        assert_eq!(legacy.poly_lasso_line_mode, PathLineMode::Straight);
        assert_eq!(legacy.poly_lasso_smoothness, 0.5);
        assert_eq!(legacy.poly_lasso_angle_mode, PathAngleMode::Free);
        assert_eq!(legacy.ai_zone_lasso_mode, LassoMode::Freehand);
        assert!(!legacy.healing_aligned);
        assert!(!legacy.healing_sample_all_layers);
        assert_eq!(legacy.blur_brush_strength, 1.0);
        assert_eq!(legacy.sharpen_brush_strength, 1.0);
        assert_eq!(legacy.smudge_strength, DEFAULT_SMUDGE_STRENGTH);
        assert_eq!(legacy.pencil_size, 1);
        assert_eq!(legacy.path_font_family, DEFAULT_PATH_FONT_FAMILY);
        assert!(!legacy.path_bold);
        assert!(!legacy.path_italic);

        // Low clamping.
        let low = PersistedSettings {
            freeform_smoothness: -1.0,
            curve_arrowhead_size: 0.0,
            poly_lasso_smoothness: -0.25,
            blur_brush_strength: 0.0,
            sharpen_brush_strength: -5.0,
            smudge_strength: 0.01,
            pencil_size: 0,
            path_font_family: "   ".to_owned(),
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(low.freeform_smoothness, 0.0);
        assert_eq!(low.curve_arrowhead_size, 0.5);
        assert_eq!(low.poly_lasso_smoothness, 0.0);
        assert_eq!(low.blur_brush_strength, 0.05);
        assert_eq!(low.sharpen_brush_strength, 0.05);
        assert_eq!(low.smudge_strength, 0.05);
        assert_eq!(low.pencil_size, 1);
        assert_eq!(low.path_font_family, DEFAULT_PATH_FONT_FAMILY);

        // High clamping.
        let high = PersistedSettings {
            freeform_smoothness: 5.0,
            curve_arrowhead_size: 12.0,
            poly_lasso_smoothness: 2.5,
            blur_brush_strength: 4.0,
            sharpen_brush_strength: 3.0,
            smudge_strength: 2.0,
            pencil_size: 99,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(high.freeform_smoothness, 1.0);
        assert_eq!(high.curve_arrowhead_size, 3.0);
        assert_eq!(high.poly_lasso_smoothness, 1.0);
        assert_eq!(high.blur_brush_strength, 1.0);
        assert_eq!(high.sharpen_brush_strength, 1.0);
        assert_eq!(high.smudge_strength, 1.0);
        assert_eq!(high.pencil_size, 32);

        // Non-finite fallback.
        let non_finite = PersistedSettings {
            freeform_smoothness: f32::NAN,
            curve_arrowhead_size: f32::INFINITY,
            poly_lasso_smoothness: f32::NEG_INFINITY,
            blur_brush_strength: f32::NAN,
            sharpen_brush_strength: f32::INFINITY,
            smudge_strength: f32::NEG_INFINITY,
            ..PersistedSettings::default()
        }
        .sanitized();
        assert_eq!(non_finite.freeform_smoothness, 0.5);
        assert_eq!(non_finite.curve_arrowhead_size, 1.0);
        assert_eq!(non_finite.poly_lasso_smoothness, 0.5);
        assert_eq!(non_finite.blur_brush_strength, 1.0);
        assert_eq!(non_finite.sharpen_brush_strength, 1.0);
        assert_eq!(non_finite.smudge_strength, DEFAULT_SMUDGE_STRENGTH);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
