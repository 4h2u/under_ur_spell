//! Effect menu: categories and the five most recently used entries.
//!
//! IDs are stable (settings JSON). Labels stay the existing menu
//! text, including the shortcut suffix.

use vpaint_core::EffectSpec;

use crate::app::EditorApp;

/// Number of entries under “Recently used”.
pub(crate) const MAX_RECENT_EFFECTS: usize = 5;

/// Menu category. The order is the display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EffectCategory {
    Color,
    Tone,
    Blur,
    Photo,
    Stylize,
    Glitch,
    Dither,
    LineArt,
    Distort,
    Render,
    Ai,
}

impl EffectCategory {
    pub(crate) const ALL: [Self; 11] = [
        Self::Color,
        Self::Tone,
        Self::Blur,
        Self::Photo,
        Self::Stylize,
        Self::Glitch,
        Self::Dither,
        Self::LineArt,
        Self::Distort,
        Self::Render,
        Self::Ai,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::Tone => "Tone",
            Self::Blur => "Blur",
            Self::Photo => "Photo",
            Self::Stylize => "Stylize",
            Self::Glitch => "Glitch",
            Self::Dither => "Dither",
            Self::LineArt => "Line Art",
            Self::Distort => "Distort",
            Self::Render => "Render",
            Self::Ai => "AI Effects",
        }
    }
}

/// One effect-menu entry (not the parameterized [`EffectSpec`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum EffectMenuId {
    Invert,
    Grayscale,
    BrightnessContrast,
    Sepia,
    Levels,
    Posterize,
    Curves,
    HueSaturation,
    Exposure,
    TemperatureTint,
    Desaturate,
    InvertAlpha,
    AutoLevel,
    BlackAndWhite,
    ColorBalance,
    HighlightsShadows,
    Threshold,
    Blur,
    MotionBlur,
    RadialBlur,
    ZoomBlur,
    Median,
    SurfaceBlur,
    Fragment,
    Soften,
    RedEye,
    ReduceNoise,
    Sharpen,
    Glow,
    OilPaint,
    PencilSketch,
    InkSketch,
    Vignette,
    DropShadow,
    Outline,
    Bevel,
    Pixelate,
    Emboss,
    EdgeDetect,
    Noise,
    Bulge,
    Twist,
    Tile,
    Lens,
    Dents,
    PolarInversion,
    Clouds,
    Julia,
    Mandelbrot,
    Solarize,
    Vibrance,
    Colorize,
    GradientMap,
    OklchTint,
    PaletteMap,
    ColorTransfer,
    HistogramMatch,
    CubeLut,
    SelectiveChroma,
    Scanlines,
    ChromaticAberration,
    FrostedGlass,
    Wave,
    Kaleidoscope,
    Halftone,
    Duotone,
    Slice,
    Thermal,
    Mirror,
    Offset,
    Shear,
    Ripple,
    Bayer,
    BlockShift,
    SplitTone,
    BleachBypass,
    Cyanotype,
    NightVision,
    XdogInk,
    SobelLines,
    Hatching,
    Contour,
    Neonfy,
    HighlightStreak,
    PixelSort,
    TrackingTear,
    RgbSplit,
    ChromaBleed,
    EchoTrail,
    EdgeDisplace,
    MacroblockCopy,
    BitCrush,
    SignalDropout,
    Atkinson,
    FloydSteinberg,
    PaletteDither,
    BlueNoise,
    UnsharpMask,
    HighPass,
    Clarity,
    Dehaze,
    InnerShadow,
    InnerGlow,
    TiltShift,
    LensBlur,
    ChannelMixer,
    FilmGrain,
    Halation,
    PolarCoordinates,
    DisplacementMap,
    AiUpscale,
    AiDenoise,
    AiSharpen,
    AiColorize,
    ObjectEraser,
    RemoveBackground,
    AiSuperResolution,
    AiSmartSelect,
    AiLineArt,
    AiDepth,
    AiDeblur,
    AiFaceRestore,
    AiInterpolate,
    AiModels,
}

impl EffectMenuId {
    pub(crate) const ALL: [Self; 124] = [
        Self::Invert,
        Self::Grayscale,
        Self::BrightnessContrast,
        Self::Sepia,
        Self::Levels,
        Self::Posterize,
        Self::Curves,
        Self::HueSaturation,
        Self::Exposure,
        Self::TemperatureTint,
        Self::Desaturate,
        Self::InvertAlpha,
        Self::AutoLevel,
        Self::BlackAndWhite,
        Self::ColorBalance,
        Self::HighlightsShadows,
        Self::Threshold,
        Self::Blur,
        Self::MotionBlur,
        Self::RadialBlur,
        Self::ZoomBlur,
        Self::Median,
        Self::SurfaceBlur,
        Self::Fragment,
        Self::Soften,
        Self::RedEye,
        Self::ReduceNoise,
        Self::Sharpen,
        Self::Glow,
        Self::OilPaint,
        Self::PencilSketch,
        Self::InkSketch,
        Self::Vignette,
        Self::DropShadow,
        Self::Outline,
        Self::Bevel,
        Self::Pixelate,
        Self::Emboss,
        Self::EdgeDetect,
        Self::Noise,
        Self::Bulge,
        Self::Twist,
        Self::Tile,
        Self::Lens,
        Self::Dents,
        Self::PolarInversion,
        Self::Clouds,
        Self::Julia,
        Self::Mandelbrot,
        Self::Solarize,
        Self::Vibrance,
        Self::Colorize,
        Self::GradientMap,
        Self::OklchTint,
        Self::PaletteMap,
        Self::ColorTransfer,
        Self::HistogramMatch,
        Self::CubeLut,
        Self::SelectiveChroma,
        Self::Scanlines,
        Self::ChromaticAberration,
        Self::FrostedGlass,
        Self::Wave,
        Self::Kaleidoscope,
        Self::Halftone,
        Self::Duotone,
        Self::Slice,
        Self::Thermal,
        Self::Mirror,
        Self::Offset,
        Self::Shear,
        Self::Ripple,
        Self::Bayer,
        Self::BlockShift,
        Self::SplitTone,
        Self::BleachBypass,
        Self::Cyanotype,
        Self::NightVision,
        Self::XdogInk,
        Self::SobelLines,
        Self::Hatching,
        Self::Contour,
        Self::Neonfy,
        Self::HighlightStreak,
        Self::PixelSort,
        Self::TrackingTear,
        Self::RgbSplit,
        Self::ChromaBleed,
        Self::EchoTrail,
        Self::EdgeDisplace,
        Self::MacroblockCopy,
        Self::BitCrush,
        Self::SignalDropout,
        Self::Atkinson,
        Self::FloydSteinberg,
        Self::PaletteDither,
        Self::BlueNoise,
        Self::UnsharpMask,
        Self::HighPass,
        Self::Clarity,
        Self::Dehaze,
        Self::InnerShadow,
        Self::InnerGlow,
        Self::TiltShift,
        Self::LensBlur,
        Self::ChannelMixer,
        Self::FilmGrain,
        Self::Halation,
        Self::PolarCoordinates,
        Self::DisplacementMap,
        Self::AiUpscale,
        Self::AiDenoise,
        Self::AiSharpen,
        Self::AiColorize,
        Self::ObjectEraser,
        Self::RemoveBackground,
        Self::AiSuperResolution,
        Self::AiSmartSelect,
        Self::AiLineArt,
        Self::AiDepth,
        Self::AiDeblur,
        Self::AiFaceRestore,
        Self::AiInterpolate,
        Self::AiModels,
    ];

    pub(crate) const fn category(self) -> EffectCategory {
        match self {
            Self::Invert
            | Self::Grayscale
            | Self::BrightnessContrast
            | Self::Levels
            | Self::Posterize
            | Self::Curves
            | Self::Exposure
            | Self::InvertAlpha
            | Self::AutoLevel
            | Self::BlackAndWhite
            | Self::HighlightsShadows
            | Self::Threshold
            | Self::Solarize => EffectCategory::Tone,
            Self::Sepia
            | Self::HueSaturation
            | Self::TemperatureTint
            | Self::Desaturate
            | Self::ColorBalance
            | Self::Vibrance
            | Self::Colorize
            | Self::GradientMap
            | Self::OklchTint
            | Self::PaletteMap
            | Self::ColorTransfer
            | Self::HistogramMatch
            | Self::CubeLut
            | Self::SelectiveChroma
            | Self::Duotone
            | Self::Thermal
            | Self::SplitTone
            | Self::Cyanotype
            | Self::NightVision
            | Self::ChannelMixer => EffectCategory::Color,
            Self::Blur
            | Self::MotionBlur
            | Self::RadialBlur
            | Self::ZoomBlur
            | Self::Median
            | Self::SurfaceBlur
            | Self::Fragment
            | Self::Soften
            | Self::TiltShift
            | Self::LensBlur => EffectCategory::Blur,
            Self::RedEye
            | Self::ReduceNoise
            | Self::Sharpen
            | Self::BleachBypass
            | Self::UnsharpMask
            | Self::HighPass
            | Self::Clarity
            | Self::Dehaze
            | Self::FilmGrain
            | Self::Halation => EffectCategory::Photo,
            Self::Glow
            | Self::OilPaint
            | Self::Vignette
            | Self::DropShadow
            | Self::Outline
            | Self::Bevel
            | Self::Pixelate
            | Self::Emboss
            | Self::EdgeDetect
            | Self::Noise
            | Self::FrostedGlass
            | Self::Halftone
            | Self::Neonfy
            | Self::InnerShadow
            | Self::InnerGlow => EffectCategory::Stylize,
            Self::Scanlines
            | Self::Slice
            | Self::BlockShift
            | Self::ChromaticAberration
            | Self::HighlightStreak
            | Self::PixelSort
            | Self::TrackingTear
            | Self::RgbSplit
            | Self::ChromaBleed
            | Self::EchoTrail
            | Self::EdgeDisplace
            | Self::MacroblockCopy
            | Self::BitCrush
            | Self::SignalDropout => EffectCategory::Glitch,
            Self::Bayer
            | Self::Atkinson
            | Self::FloydSteinberg
            | Self::PaletteDither
            | Self::BlueNoise => EffectCategory::Dither,
            Self::PencilSketch
            | Self::InkSketch
            | Self::XdogInk
            | Self::SobelLines
            | Self::Hatching
            | Self::Contour => EffectCategory::LineArt,
            Self::Bulge
            | Self::Twist
            | Self::Tile
            | Self::Lens
            | Self::Dents
            | Self::PolarInversion
            | Self::Wave
            | Self::Kaleidoscope
            | Self::Mirror
            | Self::Offset
            | Self::Shear
            | Self::Ripple
            | Self::PolarCoordinates
            | Self::DisplacementMap => EffectCategory::Distort,
            Self::Clouds | Self::Julia | Self::Mandelbrot => EffectCategory::Render,
            Self::AiUpscale
            | Self::AiDenoise
            | Self::AiSharpen
            | Self::AiColorize
            | Self::ObjectEraser
            | Self::RemoveBackground
            | Self::AiSuperResolution
            | Self::AiSmartSelect
            | Self::AiLineArt
            | Self::AiDepth
            | Self::AiDeblur
            | Self::AiFaceRestore
            | Self::AiInterpolate
            | Self::AiModels => EffectCategory::Ai,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Invert => "Invert    Ctrl+Shift+I",
            Self::Grayscale => "Grayscale",
            Self::BrightnessContrast => "Brightness / Contrast…    Ctrl+Shift+T",
            Self::Sepia => "Sepia    Ctrl+Shift+E",
            Self::Levels => "Levels…    Ctrl+L",
            Self::Posterize => "Posterize…    Ctrl+Shift+P",
            Self::Curves => "Curves…    Ctrl+Shift+M",
            Self::HueSaturation => "Hue/Saturation…    Ctrl+Shift+U",
            Self::Exposure => "Exposure…",
            Self::TemperatureTint => "Temperature/Tint…",
            Self::Desaturate => "Desaturate…",
            Self::InvertAlpha => "Invert Alpha    Ctrl+Alt+I",
            Self::AutoLevel => "Auto Contrast    Ctrl+Shift+L",
            Self::BlackAndWhite => "Black and White…    Ctrl+Shift+G",
            Self::ColorBalance => "Color Balance…",
            Self::HighlightsShadows => "Highlights & Shadows…",
            Self::Threshold => "Threshold…",
            Self::Blur => "Gaussian Blur…",
            Self::MotionBlur => "Motion Blur…",
            Self::RadialBlur => "Radial Blur…",
            Self::ZoomBlur => "Zoom Blur…",
            Self::Median => "Median…",
            Self::SurfaceBlur => "Surface Blur…",
            Self::Fragment => "Fragment…",
            Self::Soften => "Blur…",
            Self::RedEye => "Red Eye Removal…",
            Self::ReduceNoise => "Reduce Noise…",
            Self::Sharpen => "Sharpen…",
            Self::Glow => "Glow…",
            Self::OilPaint => "Oil Paint…",
            Self::PencilSketch => "Pencil Sketch…",
            Self::InkSketch => "Ink Sketch…",
            Self::Vignette => "Vignette…",
            Self::DropShadow => "Drop Shadow…",
            Self::Outline => "Outline…",
            Self::Bevel => "Bevel…",
            Self::Pixelate => "Pixelate…",
            Self::Emboss => "Emboss…",
            Self::EdgeDetect => "Edge Detect…",
            Self::Noise => "Noise…",
            Self::Bulge => "Bulge…",
            Self::Twist => "Twist…",
            Self::Tile => "Tile…",
            Self::Lens => "Lens…",
            Self::Dents => "Dents…",
            Self::PolarInversion => "Polar Inversion…",
            Self::Clouds => "Clouds…",
            Self::Julia => "Julia Fractal…",
            Self::Mandelbrot => "Mandelbrot…",
            Self::Solarize => "Solarize…",
            Self::Vibrance => "Vibrance…",
            Self::Colorize => "Colorize…",
            Self::GradientMap => "Gradient Map…",
            Self::OklchTint => "OkLCh Tint…",
            Self::PaletteMap => "Palette Map…",
            Self::ColorTransfer => "Color Transfer…",
            Self::HistogramMatch => "Histogram Match…",
            Self::CubeLut => "3D LUT (.cube)…",
            Self::SelectiveChroma => "Selective Hue/Chroma…",
            Self::Scanlines => "Scanlines…",
            Self::ChromaticAberration => "Chromatic Aberration…",
            Self::FrostedGlass => "Frosted Glass…",
            Self::Wave => "Wave…",
            Self::Kaleidoscope => "Kaleidoscope…",
            Self::Halftone => "Halftone Dots…",
            Self::Duotone => "Duotone…",
            Self::Slice => "Slice…",
            Self::Thermal => "Warmth…",
            Self::Mirror => "Flip…",
            Self::Offset => "Offset…",
            Self::Shear => "Shear…",
            Self::Ripple => "Ripple…",
            Self::Bayer => "Ordered Dither…",
            Self::BlockShift => "Block Shift…",
            Self::SplitTone => "Split Tone…",
            Self::BleachBypass => "Bleach Bypass…",
            Self::Cyanotype => "Cyanotype…",
            Self::NightVision => "Night Vision…",
            Self::HighlightStreak => "Highlight Streak…",
            Self::PixelSort => "Pixel Sort…",
            Self::TrackingTear => "Tracking Tear…",
            Self::RgbSplit => "RGB Split…",
            Self::ChromaBleed => "Chroma Bleed…",
            Self::EchoTrail => "Echo Trail…",
            Self::EdgeDisplace => "Edge Displace…",
            Self::MacroblockCopy => "Macroblock Copy…",
            Self::BitCrush => "Bit Crush…",
            Self::SignalDropout => "Signal Dropout…",
            Self::Atkinson => "Atkinson Dither…",
            Self::FloydSteinberg => "Floyd–Steinberg Dither…",
            Self::PaletteDither => "Palette Dither…",
            Self::BlueNoise => "Blue-Noise Dither…",
            Self::UnsharpMask => "Unsharp Mask…",
            Self::HighPass => "High-Pass…",
            Self::Clarity => "Clarity…",
            Self::Dehaze => "Dehaze…",
            Self::InnerShadow => "Inner Shadow…",
            Self::InnerGlow => "Inner Glow…",
            Self::TiltShift => "Tilt-Shift…",
            Self::LensBlur => "Lens Blur…",
            Self::ChannelMixer => "Channel Mixer…",
            Self::FilmGrain => "Film Grain…",
            Self::Halation => "Halation…",
            Self::PolarCoordinates => "Polar Coordinates…",
            Self::DisplacementMap => "Displacement Map…",
            Self::AiUpscale => "AI Upscale…",
            Self::AiDenoise => "AI Denoise…",
            Self::AiSharpen => "AI Sharpen…",
            Self::AiColorize => "AI Colorize…",
            Self::ObjectEraser => "Object Eraser…",
            Self::RemoveBackground => "Remove Background…",
            Self::AiSuperResolution => "AI Super-Resolution (Real-ESRGAN)…",
            Self::AiSmartSelect => "AI Smart Select (SAM)…",
            Self::AiLineArt => "AI Line-Art Extraction…",
            Self::AiDepth => "AI Depth / Bokeh…",
            Self::AiDeblur => "AI Neural Deblur…",
            Self::AiFaceRestore => "AI Face Restore…",
            Self::AiInterpolate => "AI Frame Interpolation (RIFE)…",
            Self::AiModels => "Model Installer…",
            Self::XdogInk => "XDoG Ink…",
            Self::SobelLines => "Sobel Lines…",
            Self::Hatching => "Hatching…",
            Self::Contour => "Contour…",
            Self::Neonfy => "Neonfy…",
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Invert => "invert",
            Self::Grayscale => "grayscale",
            Self::BrightnessContrast => "brightness_contrast",
            Self::Sepia => "sepia",
            Self::Levels => "levels",
            Self::Posterize => "posterize",
            Self::Curves => "curves",
            Self::HueSaturation => "hue_saturation",
            Self::Exposure => "exposure",
            Self::TemperatureTint => "temperature_tint",
            Self::Desaturate => "desaturate",
            Self::InvertAlpha => "invert_alpha",
            Self::AutoLevel => "auto_level",
            Self::BlackAndWhite => "black_and_white",
            Self::ColorBalance => "color_balance",
            Self::HighlightsShadows => "highlights_shadows",
            Self::Threshold => "threshold",
            Self::Blur => "blur",
            Self::MotionBlur => "motion_blur",
            Self::RadialBlur => "radial_blur",
            Self::ZoomBlur => "zoom_blur",
            Self::Median => "median",
            Self::SurfaceBlur => "surface_blur",
            Self::Fragment => "fragment",
            Self::Soften => "soften",
            Self::RedEye => "red_eye",
            Self::ReduceNoise => "reduce_noise",
            Self::Sharpen => "sharpen",
            Self::Glow => "glow",
            Self::OilPaint => "oil_paint",
            Self::PencilSketch => "pencil_sketch",
            Self::InkSketch => "ink_sketch",
            Self::Vignette => "vignette",
            Self::DropShadow => "drop_shadow",
            Self::Outline => "outline",
            Self::Bevel => "bevel",
            Self::Pixelate => "pixelate",
            Self::Emboss => "emboss",
            Self::EdgeDetect => "edge_detect",
            Self::Noise => "noise",
            Self::Bulge => "bulge",
            Self::Twist => "twist",
            Self::Tile => "tile",
            Self::Lens => "lens",
            Self::Dents => "dents",
            Self::PolarInversion => "polar_inversion",
            Self::Clouds => "clouds",
            Self::Julia => "julia",
            Self::Mandelbrot => "mandelbrot",
            Self::Solarize => "solarize",
            Self::Vibrance => "vibrance",
            Self::Colorize => "colorize",
            Self::GradientMap => "gradient_map",
            Self::OklchTint => "oklch_tint",
            Self::PaletteMap => "palette_map",
            Self::ColorTransfer => "color_transfer",
            Self::HistogramMatch => "histogram_match",
            Self::CubeLut => "cube_lut",
            Self::SelectiveChroma => "selective_chroma",
            Self::Scanlines => "scanlines",
            Self::ChromaticAberration => "chromatic_aberration",
            Self::FrostedGlass => "frosted_glass",
            Self::Wave => "wave",
            Self::Kaleidoscope => "kaleidoscope",
            Self::Halftone => "halftone",
            Self::Duotone => "duotone",
            Self::Slice => "slice",
            Self::Thermal => "thermal",
            Self::Mirror => "mirror",
            Self::Offset => "offset",
            Self::Shear => "shear",
            Self::Ripple => "ripple",
            Self::Bayer => "bayer",
            Self::BlockShift => "block_shift",
            Self::SplitTone => "split_tone",
            Self::BleachBypass => "bleach_bypass",
            Self::Cyanotype => "cyanotype",
            Self::NightVision => "night_vision",
            Self::XdogInk => "xdog_ink",
            Self::SobelLines => "sobel_lines",
            Self::Hatching => "hatching",
            Self::Contour => "contour",
            Self::Neonfy => "neonfy",
            Self::HighlightStreak => "highlight_streak",
            Self::PixelSort => "pixel_sort",
            Self::TrackingTear => "tracking_tear",
            Self::RgbSplit => "rgb_split",
            Self::ChromaBleed => "chroma_bleed",
            Self::EchoTrail => "echo_trail",
            Self::EdgeDisplace => "edge_displace",
            Self::MacroblockCopy => "macroblock_copy",
            Self::BitCrush => "bit_crush",
            Self::SignalDropout => "signal_dropout",
            Self::Atkinson => "atkinson",
            Self::FloydSteinberg => "floyd_steinberg",
            Self::PaletteDither => "palette_dither",
            Self::BlueNoise => "blue_noise",
            Self::UnsharpMask => "unsharp_mask",
            Self::HighPass => "high_pass",
            Self::Clarity => "clarity",
            Self::Dehaze => "dehaze",
            Self::InnerShadow => "inner_shadow",
            Self::InnerGlow => "inner_glow",
            Self::TiltShift => "tilt_shift",
            Self::LensBlur => "lens_blur",
            Self::ChannelMixer => "channel_mixer",
            Self::FilmGrain => "film_grain",
            Self::Halation => "halation",
            Self::PolarCoordinates => "polar_coordinates",
            Self::DisplacementMap => "displacement_map",
            Self::AiUpscale => "ai_upscale",
            Self::AiDenoise => "ai_denoise",
            Self::AiSharpen => "ai_sharpen",
            Self::AiColorize => "ai_colorize",
            Self::ObjectEraser => "object_eraser",
            Self::RemoveBackground => "remove_background",
            Self::AiSuperResolution => "ai_super_resolution",
            Self::AiSmartSelect => "ai_smart_select",
            Self::AiLineArt => "ai_line_art",
            Self::AiDepth => "ai_depth",
            Self::AiDeblur => "ai_deblur",
            Self::AiFaceRestore => "ai_face_restore",
            Self::AiInterpolate => "ai_interpolate",
            Self::AiModels => "ai_models",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.as_str() == value)
    }

    /// Menu entry for an applied spec. Variants without a menu entry
    /// (Laplacian sharpen, directional emboss) return `None`.
    pub(crate) fn from_spec(spec: &EffectSpec) -> Option<Self> {
        Some(match spec {
            EffectSpec::Invert => Self::Invert,
            EffectSpec::Grayscale => Self::Grayscale,
            EffectSpec::BrightnessContrast { .. } => Self::BrightnessContrast,
            EffectSpec::Sepia => Self::Sepia,
            EffectSpec::GaussianBlur { .. } => Self::Blur,
            EffectSpec::Levels { .. } => Self::Levels,
            EffectSpec::Posterize { .. } => Self::Posterize,
            EffectSpec::Pixelate { .. } => Self::Pixelate,
            EffectSpec::EdgeDetect { .. } => Self::EdgeDetect,
            EffectSpec::Threshold { .. } => Self::Threshold,
            EffectSpec::Noise { .. } => Self::Noise,
            EffectSpec::Sharpen { .. } => Self::Sharpen,
            EffectSpec::Emboss { .. } => Self::Emboss,
            EffectSpec::Curves { .. } => Self::Curves,
            EffectSpec::Glow { .. } => Self::Glow,
            EffectSpec::OilPaint { .. } => Self::OilPaint,
            EffectSpec::MotionBlur { .. } => Self::MotionBlur,
            EffectSpec::PencilSketch { .. } => Self::PencilSketch,
            EffectSpec::HueSaturation { .. } => Self::HueSaturation,
            EffectSpec::Exposure { .. } => Self::Exposure,
            EffectSpec::TemperatureTint { .. } => Self::TemperatureTint,
            EffectSpec::Desaturate { .. } => Self::Desaturate,
            EffectSpec::InvertAlpha => Self::InvertAlpha,
            EffectSpec::AutoLevel => Self::AutoLevel,
            EffectSpec::Vignette { .. } => Self::Vignette,
            EffectSpec::InkSketch { .. } => Self::InkSketch,
            EffectSpec::Clouds { .. } => Self::Clouds,
            EffectSpec::DropShadow { .. } => Self::DropShadow,
            EffectSpec::Outline { .. } => Self::Outline,
            EffectSpec::SharpenLaplacian { .. } | EffectSpec::DirectionalEmboss { .. } => {
                return None;
            }
            EffectSpec::RadialBlur { .. } => Self::RadialBlur,
            EffectSpec::ZoomBlur { .. } => Self::ZoomBlur,
            EffectSpec::Bulge { .. } => Self::Bulge,
            EffectSpec::Twist { .. } => Self::Twist,
            EffectSpec::BlackAndWhite { .. } => Self::BlackAndWhite,
            EffectSpec::MedianBlur { .. } => Self::Median,
            EffectSpec::SurfaceBlur { .. } => Self::SurfaceBlur,
            EffectSpec::RedEyeRemoval { .. } => Self::RedEye,
            EffectSpec::FragmentBlur { .. } => Self::Fragment,
            EffectSpec::Tile { .. } => Self::Tile,
            EffectSpec::ColorBalance { .. } => Self::ColorBalance,
            EffectSpec::HighlightsShadows { .. } => Self::HighlightsShadows,
            EffectSpec::JuliaFractal { .. } => Self::Julia,
            EffectSpec::Mandelbrot { .. } => Self::Mandelbrot,
            EffectSpec::Lens { .. } => Self::Lens,
            EffectSpec::Dents { .. } => Self::Dents,
            EffectSpec::Bevel { .. } => Self::Bevel,
            EffectSpec::PolarInversion { .. } => Self::PolarInversion,
            EffectSpec::Soften { .. } => Self::Soften,
            EffectSpec::ReduceNoise { .. } => Self::ReduceNoise,
            EffectSpec::Solarize { .. } => Self::Solarize,
            EffectSpec::Vibrance { .. } => Self::Vibrance,
            EffectSpec::Colorize { .. } => Self::Colorize,
            EffectSpec::GradientMap { .. } => Self::GradientMap,
            EffectSpec::OklchTint { .. } => Self::OklchTint,
            EffectSpec::PaletteMap { .. } => Self::PaletteMap,
            EffectSpec::ColorTransfer { .. } => Self::ColorTransfer,
            EffectSpec::HistogramMatch { .. } => Self::HistogramMatch,
            EffectSpec::CubeLut { .. } => Self::CubeLut,
            EffectSpec::SelectiveChroma { .. } => Self::SelectiveChroma,
            EffectSpec::Scanlines { .. } => Self::Scanlines,
            EffectSpec::ChromaticAberration { .. } => Self::ChromaticAberration,
            EffectSpec::FrostedGlass { .. } => Self::FrostedGlass,
            EffectSpec::Wave { .. } => Self::Wave,
            EffectSpec::Kaleidoscope { .. } => Self::Kaleidoscope,
            EffectSpec::Halftone { .. } => Self::Halftone,
            EffectSpec::Duotone { .. } => Self::Duotone,
            EffectSpec::Slice { .. } => Self::Slice,
            EffectSpec::Thermal { .. } => Self::Thermal,
            EffectSpec::Mirror { .. } => Self::Mirror,
            EffectSpec::Offset { .. } => Self::Offset,
            EffectSpec::Shear { .. } => Self::Shear,
            EffectSpec::Ripple { .. } => Self::Ripple,
            EffectSpec::Bayer { .. } => Self::Bayer,
            EffectSpec::BlockShift { .. } => Self::BlockShift,
            EffectSpec::SplitTone { .. } => Self::SplitTone,
            EffectSpec::BleachBypass { .. } => Self::BleachBypass,
            EffectSpec::Cyanotype { .. } => Self::Cyanotype,
            EffectSpec::NightVision { .. } => Self::NightVision,
            EffectSpec::XdogInk { .. } => Self::XdogInk,
            EffectSpec::SobelLines { .. } => Self::SobelLines,
            EffectSpec::Hatching { .. } => Self::Hatching,
            EffectSpec::Contour { .. } => Self::Contour,
            EffectSpec::Neonfy { .. } => Self::Neonfy,
            EffectSpec::HighlightStreak { .. } => Self::HighlightStreak,
            EffectSpec::PixelSort { .. } => Self::PixelSort,
            EffectSpec::TrackingTear { .. } => Self::TrackingTear,
            EffectSpec::RgbSplit { .. } => Self::RgbSplit,
            EffectSpec::ChromaBleed { .. } => Self::ChromaBleed,
            EffectSpec::EchoTrail { .. } => Self::EchoTrail,
            EffectSpec::EdgeDisplace { .. } => Self::EdgeDisplace,
            EffectSpec::MacroblockCopy { .. } => Self::MacroblockCopy,
            EffectSpec::BitCrush { .. } => Self::BitCrush,
            EffectSpec::SignalDropout { .. } => Self::SignalDropout,
            EffectSpec::Atkinson { .. } => Self::Atkinson,
            EffectSpec::FloydSteinberg { .. } => Self::FloydSteinberg,
            EffectSpec::PaletteDither { .. } => Self::PaletteDither,
            EffectSpec::BlueNoise { .. } => Self::BlueNoise,
            EffectSpec::UnsharpMask { .. } => Self::UnsharpMask,
            EffectSpec::HighPass { .. } => Self::HighPass,
            EffectSpec::Clarity { .. } => Self::Clarity,
            EffectSpec::Dehaze { .. } => Self::Dehaze,
            EffectSpec::InnerShadow { .. } => Self::InnerShadow,
            EffectSpec::InnerGlow { .. } => Self::InnerGlow,
            EffectSpec::TiltShift { .. } => Self::TiltShift,
            EffectSpec::LensBlur { .. } => Self::LensBlur,
            EffectSpec::ChannelMixer { .. } => Self::ChannelMixer,
            EffectSpec::FilmGrain { .. } => Self::FilmGrain,
            EffectSpec::Halation { .. } => Self::Halation,
            EffectSpec::PolarCoordinates { .. } => Self::PolarCoordinates,
            EffectSpec::DisplacementMap { .. } => Self::DisplacementMap,
        })
    }

    pub(crate) fn in_category(category: EffectCategory) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(move |id| id.category() == category)
    }

    /// Utility entries such as the AI Model Installer are not image effects
    /// and therefore do not show a favorite heart or enter the Favorites list.
    pub(crate) const fn is_favoritable(self) -> bool {
        !matches!(self, Self::AiModels)
    }
}

/// Newest first, duplicates move to the front, capped at [`MAX_RECENT_EFFECTS`].
pub(crate) fn push_recent(recent: &mut Vec<EffectMenuId>, id: EffectMenuId) {
    recent.retain(|existing| *existing != id);
    recent.insert(0, id);
    recent.truncate(MAX_RECENT_EFFECTS);
}

/// Toggles `id` in `favorites` while preserving user insertion order.
/// Non-favoritable utility entries are ignored and return `false`.
pub(crate) fn toggle_favorite(favorites: &mut Vec<EffectMenuId>, id: EffectMenuId) -> bool {
    if !id.is_favoritable() {
        return false;
    }
    if let Some(pos) = favorites.iter().position(|existing| *existing == id) {
        favorites.remove(pos);
        false
    } else {
        favorites.push(id);
        true
    }
}

/// Settings list: drop unknown ids, drop duplicates, cap 5, order stays.
pub(crate) fn sanitize_recent_ids(ids: Vec<String>) -> Vec<String> {
    let mut cleaned = Vec::with_capacity(ids.len().min(MAX_RECENT_EFFECTS));
    for id in ids {
        let Some(parsed) = EffectMenuId::parse(&id) else {
            continue;
        };
        let token = parsed.as_str();
        if cleaned.iter().any(|existing| existing == token) {
            continue;
        }
        cleaned.push(token.to_owned());
        if cleaned.len() >= MAX_RECENT_EFFECTS {
            break;
        }
    }
    cleaned
}

/// Settings list: drop unknown, non-favoritable, and duplicate ids; order stays.
pub(crate) fn sanitize_favorite_ids(ids: Vec<String>) -> Vec<String> {
    let mut cleaned = Vec::with_capacity(ids.len().min(EffectMenuId::ALL.len()));
    for id in ids {
        let Some(parsed) = EffectMenuId::parse(&id) else {
            continue;
        };
        if !parsed.is_favoritable() {
            continue;
        }
        let token = parsed.as_str();
        if cleaned.iter().any(|existing| existing == token) {
            continue;
        }
        cleaned.push(token.to_owned());
        if cleaned.len() >= EffectMenuId::ALL.len() {
            break;
        }
    }
    cleaned
}

pub(crate) fn ids_from_settings(ids: &[String]) -> Vec<EffectMenuId> {
    ids.iter()
        .filter_map(|id| EffectMenuId::parse(id))
        .collect()
}

pub(crate) fn favorite_ids_from_settings(ids: &[String]) -> Vec<EffectMenuId> {
    let mut out = Vec::with_capacity(ids.len().min(EffectMenuId::ALL.len()));
    for id in ids {
        let Some(parsed) = EffectMenuId::parse(id) else {
            continue;
        };
        if !parsed.is_favoritable() || out.contains(&parsed) {
            continue;
        }
        out.push(parsed);
    }
    out
}

impl EditorApp {
    pub(crate) fn note_recent_effect(&mut self, id: EffectMenuId) {
        let before = self.recent_effects.clone();
        push_recent(&mut self.recent_effects, id);
        if self.recent_effects != before {
            self.settings_dirty = true;
        }
    }

    pub(crate) fn is_favorite_effect(&self, id: EffectMenuId) -> bool {
        self.favorite_effects.contains(&id)
    }

    pub(crate) fn toggle_favorite_effect(&mut self, id: EffectMenuId) -> bool {
        if !id.is_favoritable() {
            return false;
        }
        let now_favorite = toggle_favorite(&mut self.favorite_effects, id);
        self.settings_dirty = true;
        let clean_name = clean_effect_name(id.label());
        self.status = if now_favorite {
            format!("Added {clean_name} to Favorites.")
        } else {
            format!("Removed {clean_name} from Favorites.")
        };
        now_favorite
    }

    /// Menu or Recently click: remember it and trigger the same action as before.
    pub(crate) fn invoke_effect_menu(&mut self, id: EffectMenuId) {
        self.note_recent_effect(id);
        match id {
            EffectMenuId::Invert => self.request_direct_effect(EffectSpec::Invert),
            EffectMenuId::Grayscale => self.request_direct_effect(EffectSpec::Grayscale),
            EffectMenuId::BrightnessContrast => self.open_brightness_contrast_dialog(),
            EffectMenuId::Sepia => self.request_direct_effect(EffectSpec::Sepia),
            EffectMenuId::Levels => self.open_levels_dialog(),
            EffectMenuId::Posterize => self.open_posterize_dialog(),
            EffectMenuId::Curves => self.open_curves_dialog(),
            EffectMenuId::HueSaturation => self.open_hue_saturation_dialog(),
            EffectMenuId::Exposure => self.open_exposure_dialog(),
            EffectMenuId::TemperatureTint => self.open_temperature_tint_dialog(),
            EffectMenuId::Desaturate => self.open_desaturate_dialog(),
            EffectMenuId::InvertAlpha => self.request_direct_effect(EffectSpec::InvertAlpha),
            EffectMenuId::AutoLevel => self.request_direct_effect(EffectSpec::AutoLevel),
            EffectMenuId::BlackAndWhite => self.open_black_and_white_dialog(),
            EffectMenuId::ColorBalance => self.open_color_balance_dialog(),
            EffectMenuId::HighlightsShadows => self.open_highlights_shadows_dialog(),
            EffectMenuId::Threshold => self.open_threshold_dialog(),
            EffectMenuId::Blur => self.open_blur_dialog(),
            EffectMenuId::MotionBlur => self.open_motion_blur_dialog(),
            EffectMenuId::RadialBlur => self.open_radial_blur_dialog(),
            EffectMenuId::ZoomBlur => self.open_zoom_blur_dialog(),
            EffectMenuId::Median => self.open_median_dialog(),
            EffectMenuId::SurfaceBlur => self.open_surface_blur_dialog(),
            EffectMenuId::Fragment => self.open_fragment_blur_dialog(),
            EffectMenuId::Soften => self.open_soften_dialog(),
            EffectMenuId::RedEye => self.open_red_eye_dialog(),
            EffectMenuId::ReduceNoise => self.open_reduce_noise_dialog(),
            EffectMenuId::Sharpen => self.open_sharpen_dialog(),
            EffectMenuId::Glow => self.open_glow_dialog(),
            EffectMenuId::OilPaint => self.open_oil_paint_dialog(),
            EffectMenuId::PencilSketch => self.open_pencil_sketch_dialog(),
            EffectMenuId::InkSketch => self.open_ink_sketch_dialog(),
            EffectMenuId::XdogInk => self.open_xdog_dialog(),
            EffectMenuId::SobelLines => self.open_sobel_line_dialog(),
            EffectMenuId::Hatching => self.open_hatching_dialog(),
            EffectMenuId::Contour => self.open_contour_dialog(),
            EffectMenuId::Neonfy => self.open_neonfy_dialog(),
            EffectMenuId::Vignette => self.open_vignette_dialog(),
            EffectMenuId::DropShadow => self.open_drop_shadow_dialog(),
            EffectMenuId::Outline => self.open_outline_dialog(),
            EffectMenuId::Bevel => self.open_bevel_dialog(),
            EffectMenuId::Pixelate => self.open_pixelate_dialog(),
            EffectMenuId::Emboss => self.open_emboss_dialog(),
            EffectMenuId::EdgeDetect => self.open_edge_detect_dialog(),
            EffectMenuId::Noise => self.open_noise_dialog(),
            EffectMenuId::Bulge => self.open_bulge_dialog(),
            EffectMenuId::Twist => self.open_twist_dialog(),
            EffectMenuId::Tile => self.open_tile_dialog(),
            EffectMenuId::Lens => self.open_lens_dialog(),
            EffectMenuId::Dents => self.open_dents_dialog(),
            EffectMenuId::PolarInversion => self.open_polar_inversion_dialog(),
            EffectMenuId::Clouds => self.open_clouds_dialog(),
            EffectMenuId::Julia => self.open_julia_dialog(),
            EffectMenuId::Mandelbrot => self.open_mandelbrot_dialog(),
            EffectMenuId::Solarize => self.open_solarize_dialog(),
            EffectMenuId::Vibrance => self.open_vibrance_dialog(),
            EffectMenuId::Colorize => self.open_colorize_dialog(),
            EffectMenuId::GradientMap => self.open_gradient_map_dialog(),
            EffectMenuId::OklchTint => self.open_oklch_tint_dialog(),
            EffectMenuId::PaletteMap => self.open_palette_map_dialog(),
            EffectMenuId::ColorTransfer => self.open_color_transfer_dialog(),
            EffectMenuId::HistogramMatch => self.open_histogram_match_dialog(),
            EffectMenuId::CubeLut => self.open_cube_lut_dialog(),
            EffectMenuId::SelectiveChroma => self.open_selective_chroma_dialog(),
            EffectMenuId::Scanlines => self.open_scanlines_dialog(),
            EffectMenuId::ChromaticAberration => self.open_chromatic_dialog(),
            EffectMenuId::FrostedGlass => self.open_frosted_dialog(),
            EffectMenuId::Wave => self.open_wave_dialog(),
            EffectMenuId::Kaleidoscope => self.open_kaleidoscope_dialog(),
            EffectMenuId::Halftone => self.open_halftone_dialog(),
            EffectMenuId::Duotone => self.open_duotone_dialog(),
            EffectMenuId::Slice => self.open_slice_dialog(),
            EffectMenuId::Thermal => self.open_thermal_dialog(),
            EffectMenuId::Mirror => self.open_mirror_dialog(),
            EffectMenuId::Offset => self.open_offset_dialog(),
            EffectMenuId::Shear => self.open_shear_dialog(),
            EffectMenuId::Ripple => self.open_ripple_dialog(),
            EffectMenuId::Bayer => self.open_bayer_dialog(),
            EffectMenuId::BlockShift => self.open_block_shift_dialog(),
            EffectMenuId::SplitTone => self.open_split_tone_dialog(),
            EffectMenuId::BleachBypass => self.open_bleach_dialog(),
            EffectMenuId::Cyanotype => self.open_cyanotype_dialog(),
            EffectMenuId::NightVision => self.open_night_dialog(),
            EffectMenuId::HighlightStreak => self.open_highlight_streak_dialog(),
            EffectMenuId::PixelSort => self.open_pixel_sort_dialog(),
            EffectMenuId::TrackingTear => self.open_tracking_tear_dialog(),
            EffectMenuId::RgbSplit => self.open_rgb_split_dialog(),
            EffectMenuId::ChromaBleed => self.open_chroma_bleed_dialog(),
            EffectMenuId::EchoTrail => self.open_echo_trail_dialog(),
            EffectMenuId::EdgeDisplace => self.open_edge_displace_dialog(),
            EffectMenuId::MacroblockCopy => self.open_macroblock_dialog(),
            EffectMenuId::BitCrush => self.open_bit_crush_dialog(),
            EffectMenuId::SignalDropout => self.open_signal_dropout_dialog(),
            EffectMenuId::Atkinson => self.open_atkinson_dialog(),
            EffectMenuId::FloydSteinberg => self.open_floyd_steinberg_dialog(),
            EffectMenuId::PaletteDither => self.open_palette_dither_dialog(),
            EffectMenuId::BlueNoise => self.open_blue_noise_dialog(),
            EffectMenuId::UnsharpMask => self.open_unsharp_mask_dialog(),
            EffectMenuId::HighPass => self.open_high_pass_dialog(),
            EffectMenuId::Clarity => self.open_clarity_dialog(),
            EffectMenuId::Dehaze => self.open_dehaze_dialog(),
            EffectMenuId::InnerShadow => self.open_inner_shadow_dialog(),
            EffectMenuId::InnerGlow => self.open_inner_glow_dialog(),
            EffectMenuId::TiltShift => self.open_tilt_shift_dialog(),
            EffectMenuId::LensBlur => self.open_lens_blur_dialog(),
            EffectMenuId::ChannelMixer => self.open_channel_mixer_dialog(),
            EffectMenuId::FilmGrain => self.open_film_grain_dialog(),
            EffectMenuId::Halation => self.open_halation_dialog(),
            EffectMenuId::PolarCoordinates => self.open_polar_coordinates_dialog(),
            EffectMenuId::DisplacementMap => self.open_displacement_map_dialog(),
            EffectMenuId::AiUpscale => self.open_ai_upscale_dialog(),
            EffectMenuId::AiDenoise => self.show_ai_denoise_dialog = true,
            EffectMenuId::AiSharpen => self.show_ai_sharpen_dialog = true,
            EffectMenuId::AiColorize => self.open_ai_colorize_dialog(),
            EffectMenuId::ObjectEraser => self.show_ai_eraser_dialog = true,
            EffectMenuId::RemoveBackground => self.show_ai_matte_dialog = true,
            EffectMenuId::AiSuperResolution => self.open_ai_superres_dialog(),
            EffectMenuId::AiSmartSelect => self.open_ai_sam_dialog(),
            EffectMenuId::AiLineArt => self.show_ai_lineart_dialog = true,
            EffectMenuId::AiDepth => self.show_ai_depth_dialog = true,
            EffectMenuId::AiDeblur => self.show_ai_deblur_dialog = true,
            EffectMenuId::AiFaceRestore => self.show_ai_face_dialog = true,
            EffectMenuId::AiInterpolate => self.show_ai_interpolate_dialog = true,
            EffectMenuId::AiModels => self.open_ai_models_dialog(),
        }
    }

    fn show_effect_menu_rows(
        &mut self,
        ui: &mut egui::Ui,
        ids: &[EffectMenuId],
        has_active: bool,
        always_show_icons: bool,
    ) {
        let button_width = effect_row_button_width(ui, ids);
        let accent = self.accent_color();
        for &id in ids {
            ui.push_id(id.as_str(), |ui| {
                let row_id = ui.id();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let can_invoke = has_active || !id.is_favoritable();
                    let effect_resp = ui.add_enabled(
                        can_invoke,
                        crate::theme::CornerButton::new(id.label())
                            .no_wrap()
                            .min_width(button_width),
                    );
                    if effect_resp.clicked() {
                        self.invoke_effect_menu(id);
                        ui.close_menu();
                    }
                    if id.is_favoritable() {
                        let is_fav = self.is_favorite_effect(id);
                        let icon = CategoryIcon::for_category(id.category());
                        // Keep the menu open when toggling favorites so users can
                        // star or unstar multiple effects in one pass, and allow
                        // organizing favorites even while a layer group is selected.
                        if favorite_icon_toggle_button(
                            ui,
                            row_id,
                            icon,
                            is_fav,
                            always_show_icons,
                            effect_resp.rect,
                            effect_resp.hovered() || effect_resp.has_focus(),
                            accent,
                            id.label(),
                        )
                        .clicked()
                        {
                            self.toggle_favorite_effect(id);
                        }
                    }
                });
            });
        }
    }

    pub(crate) fn show_effects_menu(&mut self, ui: &mut egui::Ui) {
        let has_active = !self.active_is_group();
        let mut preview = self.show_effect_preview;
        if ui
            .checkbox(&mut preview, "Preview before applying")
            .on_hover_text(
                "CPU thumbnail (max. 256 px) in effect dialogs; direct effects ask first",
            )
            .changed()
        {
            self.show_effect_preview = preview;
        }
        ui.separator();
        ui.label("Recently Used");
        if self.recent_effects.is_empty() {
            ui.add_enabled(false, crate::theme::CornerButton::new("None yet"));
        } else {
            let recent = self.recent_effects.clone();
            self.show_effect_menu_rows(ui, &recent, has_active, false);
        }
        ui.separator();
        let favorites_label = if self.favorite_effects.is_empty() {
            "Favorites".to_owned()
        } else {
            format!("Favorites ({})", self.favorite_effects.len())
        };
        ui.menu_button(favorites_label, |ui| {
            let favorites = self.favorite_effects.clone();
            if favorites.is_empty() {
                ui.add_enabled(
                    false,
                    crate::theme::CornerButton::new(
                        "None yet — hover any effect and click its icon",
                    )
                    .no_wrap(),
                );
            } else if favorites.len() > 16 {
                egui::ScrollArea::vertical()
                    .max_height(520.0)
                    .auto_shrink([true, true])
                    .show(ui, |ui| {
                        self.show_effect_menu_rows(ui, &favorites, has_active, true);
                    });
            } else {
                self.show_effect_menu_rows(ui, &favorites, has_active, true);
            }
        });
        ui.separator();
        for category in EffectCategory::ALL {
            ui.menu_button(category.label(), |ui| {
                let ids: Vec<EffectMenuId> = EffectMenuId::in_category(category).collect();
                self.show_effect_menu_rows(ui, &ids, has_active, false);
            });
        }
        ui.separator();
        if ui
            .add_enabled(
                has_active && self.last_effect.is_some(),
                crate::theme::CornerButton::new("Repeat Last Effect    Ctrl+F"),
            )
            .clicked()
        {
            self.repeat_last_effect();
            ui.close_menu();
        }
        ui.label("Applies to the active layer; a selection masks it.");
    }
}

/// Computes a uniform effect-button width for a menu section so every favorite
/// icon aligns in a straight vertical column without frame-1 popup jitter.
fn effect_row_button_width(ui: &egui::Ui, ids: &[EffectMenuId]) -> f32 {
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let text_color = ui.visuals().text_color();
    let max_text_width = ui.fonts(|fonts| {
        ids.iter()
            .map(|id| {
                fonts
                    .layout_no_wrap(id.label().to_owned(), font_id.clone(), text_color)
                    .size()
                    .x
            })
            .fold(0.0_f32, f32::max)
    });
    // CornerButton uses 11 px horizontal padding on each side; add 4 px breathing room.
    (max_text_width + 26.0).ceil().max(140.0)
}

/// Distinct Japanese line-art motif assigned 1-to-1 to each [`EffectCategory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CategoryIcon {
    Sakura,
    Lantern,
    Fan,
    Fuji,
    Daruma,
    Shuriken,
    Ramen,
    OrigamiCrane,
    Wave,
    Pagoda,
    Torii,
}

impl CategoryIcon {
    const fn for_category(category: EffectCategory) -> Self {
        match category {
            EffectCategory::Color => Self::Sakura,
            EffectCategory::Tone => Self::Lantern,
            EffectCategory::Blur => Self::Fan,
            EffectCategory::Photo => Self::Fuji,
            EffectCategory::Stylize => Self::Daruma,
            EffectCategory::Glitch => Self::Shuriken,
            EffectCategory::Dither => Self::Ramen,
            EffectCategory::LineArt => Self::OrigamiCrane,
            EffectCategory::Distort => Self::Wave,
            EffectCategory::Render => Self::Pagoda,
            EffectCategory::Ai => Self::Torii,
        }
    }
}

/// Helper to fill a simple convex or star-convex polygon around `pivot` using a
/// single `Mesh` triangle fan (avoids seam lines on concave motifs like Sakura,
/// Shuriken, and Origami Crane).
fn paint_star_mesh(
    painter: &egui::Painter,
    pivot: egui::Pos2,
    points: &[egui::Pos2],
    fill_color: egui::Color32,
) {
    if points.len() < 3 {
        return;
    }
    let mut mesh = egui::epaint::Mesh::default();
    mesh.colored_vertex(pivot, fill_color);
    for &pt in points {
        mesh.colored_vertex(pt, fill_color);
    }
    let n = points.len() as u32;
    for i in 0..n {
        let next = (i + 1) % n;
        mesh.add_triangle(0, 1 + i, 1 + next);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Paints a crisp Japanese motif for `icon` centered at `center` with outer
/// half-extent `r`. Unfilled draws clean line-art; filled fills the silhouette
/// with `fill_color` and draws interior accents in `detail_color`.
fn paint_category_icon(
    painter: &egui::Painter,
    icon: CategoryIcon,
    center: egui::Pos2,
    r: f32,
    filled: bool,
    stroke_color: egui::Color32,
    fill_color: egui::Color32,
    detail_color: egui::Color32,
) {
    let pt = |nx: f32, ny: f32| egui::pos2(center.x + nx * r, center.y + ny * r);
    let outline = egui::Stroke::new(1.25_f32, if filled { fill_color } else { stroke_color });
    let detail = egui::Stroke::new(1.05_f32, if filled { detail_color } else { stroke_color });

    match icon {
        CategoryIcon::Sakura => {
            // 5 notched cherry-blossom petals around a tiny center ring.
            let mut contour = Vec::with_capacity(25);
            for i in 0..5 {
                let base = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::TAU / 5.0;
                let offsets = [
                    (-0.44_f32, 0.34_f32),
                    (-0.22_f32, 0.96_f32),
                    (0.0_f32, 0.78_f32),
                    (0.22_f32, 0.96_f32),
                    (0.44_f32, 0.34_f32),
                ];
                for (da, rad) in offsets {
                    let a = base + da;
                    contour.push(pt(a.cos() * rad, a.sin() * rad));
                }
            }
            if filled {
                paint_star_mesh(painter, center, &contour, fill_color);
            }
            painter.add(egui::epaint::PathShape::closed_line(contour, outline));
            if filled {
                painter.circle_filled(center, r * 0.22, detail_color);
            } else {
                painter.circle_stroke(center, r * 0.20, detail);
            }
        }
        CategoryIcon::Lantern => {
            // Chōchin paper lantern: top/bottom caps + rounded barrel + vertical ribs.
            let body = egui::Rect::from_min_max(pt(-0.62, -0.64), pt(0.62, 0.64));
            let top_cap = egui::Rect::from_min_max(pt(-0.30, -0.92), pt(0.30, -0.64));
            let bot_cap = egui::Rect::from_min_max(pt(-0.30, 0.64), pt(0.30, 0.88));
            let body_r = egui::CornerRadius::same((r * 0.42).round() as u8);
            let cap_r = egui::CornerRadius::same(2);
            if filled {
                painter.rect_filled(body, body_r, fill_color);
                painter.rect_filled(top_cap, cap_r, fill_color);
                painter.rect_filled(bot_cap, cap_r, fill_color);
            }
            painter.rect_stroke(body, body_r, outline, egui::StrokeKind::Middle);
            painter.rect_stroke(top_cap, cap_r, outline, egui::StrokeKind::Middle);
            painter.rect_stroke(bot_cap, cap_r, outline, egui::StrokeKind::Middle);
            // Curved interior ribs
            for side in [-1.0_f32, 1.0_f32] {
                let rib = vec![
                    pt(side * 0.16, -0.60),
                    pt(side * 0.32, 0.0),
                    pt(side * 0.16, 0.60),
                ];
                painter.add(egui::epaint::PathShape::line(rib, detail));
            }
            painter.line_segment([pt(0.0, -0.60), pt(0.0, 0.60)], detail);
        }
        CategoryIcon::Fan => {
            // Folding fan (Sensu): 130° upper arc + pivot handle + radial ribs.
            let pivot = pt(0.0, 0.68);
            let start_a = -std::f32::consts::FRAC_PI_2 - 1.12;
            let end_a = -std::f32::consts::FRAC_PI_2 + 1.12;
            const STEPS: usize = 12;
            let mut fan = Vec::with_capacity(STEPS + 2);
            fan.push(pivot);
            for i in 0..=STEPS {
                let a = start_a + (end_a - start_a) * (i as f32 / STEPS as f32);
                fan.push(egui::pos2(
                    pivot.x + a.cos() * r * 1.15,
                    pivot.y + a.sin() * r * 1.15,
                ));
            }
            if filled {
                paint_star_mesh(painter, pivot, &fan, fill_color);
            }
            painter.add(egui::epaint::PathShape::closed_line(fan, outline));
            for i in 1..4 {
                let a = start_a + (end_a - start_a) * (i as f32 / 4.0);
                painter.line_segment(
                    [
                        pivot,
                        egui::pos2(pivot.x + a.cos() * r * 1.10, pivot.y + a.sin() * r * 1.10),
                    ],
                    detail,
                );
            }
            painter.circle_filled(
                pivot,
                r * 0.14,
                if filled { fill_color } else { stroke_color },
            );
        }
        CategoryIcon::Fuji => {
            // Mt. Fuji with rising sun behind the right shoulder + snow-cap zigzag.
            let sun_center = pt(0.36, -0.34);
            let sun_r = r * 0.34;
            if filled {
                painter.circle_filled(sun_center, sun_r, fill_color.gamma_multiply(0.75));
            } else {
                painter.circle_stroke(sun_center, sun_r, outline);
            }
            let mountain = vec![
                pt(-0.96, 0.72),
                pt(-0.24, -0.34),
                pt(0.24, -0.34),
                pt(0.96, 0.72),
            ];
            if filled {
                painter.add(egui::Shape::convex_polygon(
                    mountain.clone(),
                    fill_color,
                    egui::Stroke::NONE,
                ));
            }
            painter.add(egui::epaint::PathShape::closed_line(mountain, outline));
            let snow = vec![
                pt(-0.40, -0.08),
                pt(-0.18, 0.06),
                pt(0.0, -0.08),
                pt(0.18, 0.06),
                pt(0.40, -0.08),
            ];
            painter.add(egui::epaint::PathShape::line(snow, detail));
        }
        CategoryIcon::Daruma => {
            // Daruma tumbler doll: round body + face oval + bold eyes.
            let body = egui::Rect::from_min_max(pt(-0.82, -0.82), pt(0.82, 0.84));
            let body_r = egui::CornerRadius::same((r * 0.72).round() as u8);
            if filled {
                painter.rect_filled(body, body_r, fill_color);
            }
            painter.rect_stroke(body, body_r, outline, egui::StrokeKind::Middle);
            let face = egui::Rect::from_min_max(pt(-0.52, -0.52), pt(0.52, 0.14));
            let face_r = egui::CornerRadius::same((r * 0.30).round() as u8);
            if filled {
                painter.rect_filled(face, face_r, detail_color);
            } else {
                painter.rect_stroke(face, face_r, detail, egui::StrokeKind::Middle);
            }
            let eye_col = if filled { fill_color } else { stroke_color };
            painter.circle_filled(pt(-0.22, -0.22), r * 0.13, eye_col);
            painter.circle_filled(pt(0.22, -0.22), r * 0.13, eye_col);
            painter.line_segment([pt(-0.36, 0.56), pt(0.36, 0.56)], detail);
        }
        CategoryIcon::Shuriken => {
            // 4-pointed Japanese shuriken with center hole.
            let mut star = Vec::with_capacity(8);
            for i in 0..8 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::FRAC_PI_4;
                let rad = if i % 2 == 0 { 0.96 } else { 0.34 };
                star.push(pt(a.cos() * rad, a.sin() * rad));
            }
            if filled {
                paint_star_mesh(painter, center, &star, fill_color);
            }
            painter.add(egui::epaint::PathShape::closed_line(star, outline));
            if filled {
                painter.circle_filled(center, r * 0.18, detail_color);
            } else {
                painter.circle_stroke(center, r * 0.16, detail);
            }
        }
        CategoryIcon::Ramen => {
            // Ramen bowl + chopsticks + 2 tiny steam wisps.
            let mut bowl = Vec::with_capacity(11);
            bowl.push(pt(-0.88, 0.04));
            bowl.push(pt(0.88, 0.04));
            for i in 0..=8 {
                let a = i as f32 * std::f32::consts::PI / 8.0;
                bowl.push(pt(a.cos() * 0.84, 0.04 + a.sin() * 0.72));
            }
            if filled {
                paint_star_mesh(painter, pt(0.0, 0.24), &bowl, fill_color);
            }
            painter.add(egui::epaint::PathShape::closed_line(bowl, outline));
            // Foot
            painter.line_segment([pt(-0.36, 0.84), pt(0.36, 0.84)], outline);
            // Chopsticks
            painter.line_segment([pt(-0.30, -0.24), pt(0.88, -0.58)], outline);
            painter.line_segment([pt(-0.22, -0.06), pt(0.90, -0.32)], outline);
            // Steam lines
            painter.line_segment([pt(-0.46, -0.38), pt(-0.46, -0.78)], outline);
            painter.line_segment([pt(-0.16, -0.48), pt(-0.16, -0.84)], outline);
        }
        CategoryIcon::OrigamiCrane => {
            // Geometric folded paper crane (Orizuru).
            let wing = vec![pt(-0.28, 0.18), pt(0.04, -0.92), pt(0.36, 0.12)];
            let body = vec![
                pt(-0.88, 0.52),
                pt(-0.28, 0.18),
                pt(0.36, 0.12),
                pt(0.08, 0.54),
            ];
            let neck = vec![
                pt(0.28, 0.16),
                pt(0.68, -0.46),
                pt(0.94, -0.24),
                pt(0.46, 0.22),
            ];
            if filled {
                painter.add(egui::Shape::convex_polygon(
                    wing.clone(),
                    fill_color,
                    egui::Stroke::NONE,
                ));
                painter.add(egui::Shape::convex_polygon(
                    body.clone(),
                    fill_color,
                    egui::Stroke::NONE,
                ));
                painter.add(egui::Shape::convex_polygon(
                    neck.clone(),
                    fill_color,
                    egui::Stroke::NONE,
                ));
            }
            painter.add(egui::epaint::PathShape::closed_line(wing, outline));
            painter.add(egui::epaint::PathShape::closed_line(body, outline));
            painter.add(egui::epaint::PathShape::closed_line(neck, outline));
            // Tail line & fold crease
            painter.line_segment([pt(-0.28, 0.18), pt(-0.88, -0.42)], outline);
            painter.line_segment([pt(-0.28, 0.18), pt(0.36, 0.12)], detail);
        }
        CategoryIcon::Wave => {
            // Stylized Japanese Seigaiha concentric wave arcs.
            let origin = pt(0.0, 0.54);
            let outer_r = r * 1.05;
            let mut fan = Vec::with_capacity(14);
            fan.push(origin);
            for i in 0..=12 {
                let a = std::f32::consts::PI + i as f32 * std::f32::consts::PI / 12.0;
                fan.push(egui::pos2(
                    origin.x + a.cos() * outer_r,
                    origin.y + a.sin() * outer_r,
                ));
            }
            if filled {
                paint_star_mesh(painter, origin, &fan, fill_color);
            }
            painter.add(egui::epaint::PathShape::closed_line(fan, outline));
            for frac in [0.68_f32, 0.36_f32] {
                let mut arc = Vec::with_capacity(11);
                for i in 0..=10 {
                    let a = std::f32::consts::PI + i as f32 * std::f32::consts::PI / 10.0;
                    arc.push(egui::pos2(
                        origin.x + a.cos() * outer_r * frac,
                        origin.y + a.sin() * outer_r * frac,
                    ));
                }
                painter.add(egui::epaint::PathShape::line(arc, detail));
            }
        }
        CategoryIcon::Pagoda => {
            // 3-tier Japanese pagoda with spire finial.
            painter.line_segment([pt(0.0, -0.96), pt(0.0, -0.58)], outline);
            let tiers = [
                (-0.58_f32, -0.26_f32, 0.44_f32, 0.28_f32),
                (-0.20_f32, 0.18_f32, 0.66_f32, 0.42_f32),
                (0.24_f32, 0.72_f32, 0.88_f32, 0.56_f32),
            ];
            for (y_top, y_bot, eave_w, wall_w) in tiers {
                let roof = vec![
                    pt(-eave_w, y_top + 0.10),
                    pt(-wall_w * 0.7, y_top - 0.04),
                    pt(wall_w * 0.7, y_top - 0.04),
                    pt(eave_w, y_top + 0.10),
                ];
                let wall = egui::Rect::from_min_max(pt(-wall_w, y_top + 0.10), pt(wall_w, y_bot));
                if filled {
                    painter.add(egui::Shape::convex_polygon(
                        roof.clone(),
                        fill_color,
                        egui::Stroke::NONE,
                    ));
                    painter.rect_filled(wall, 0.0, fill_color);
                }
                painter.add(egui::epaint::PathShape::closed_line(roof, outline));
                painter.rect_stroke(wall, 0.0, outline, egui::StrokeKind::Middle);
            }
            painter.line_segment([pt(-0.82, 0.76), pt(0.82, 0.76)], outline);
            if filled {
                painter.line_segment([pt(-0.52, -0.10), pt(0.52, -0.10)], detail);
                painter.line_segment([pt(-0.68, 0.34), pt(0.68, 0.34)], detail);
            }
        }
        CategoryIcon::Torii => {
            // Iconic Japanese Torii gate: curved kasagi lintel, nuki beam, 2 pillars.
            let lintel = vec![
                pt(-0.96, -0.80),
                pt(0.0, -0.68),
                pt(0.96, -0.80),
                pt(0.86, -0.54),
                pt(0.0, -0.50),
                pt(-0.86, -0.54),
            ];
            let nuki = egui::Rect::from_min_max(pt(-0.74, -0.28), pt(0.74, -0.10));
            let left_pillar = egui::Rect::from_min_max(pt(-0.58, -0.52), pt(-0.34, 0.84));
            let right_pillar = egui::Rect::from_min_max(pt(0.34, -0.52), pt(0.58, 0.84));
            if filled {
                paint_star_mesh(painter, pt(0.0, -0.62), &lintel, fill_color);
                painter.rect_filled(nuki, 0.0, fill_color);
                painter.rect_filled(left_pillar, 0.0, fill_color);
                painter.rect_filled(right_pillar, 0.0, fill_color);
                painter.rect_filled(
                    egui::Rect::from_min_max(pt(-0.10, -0.50), pt(0.10, -0.10)),
                    0.0,
                    fill_color,
                );
            }
            painter.add(egui::epaint::PathShape::closed_line(lintel, outline));
            painter.rect_stroke(nuki, 0.0, outline, egui::StrokeKind::Middle);
            painter.rect_stroke(left_pillar, 0.0, outline, egui::StrokeKind::Middle);
            painter.rect_stroke(right_pillar, 0.0, outline, egui::StrokeKind::Middle);
        }
    }
}

/// Strips menu hotkey suffixes (`"    Ctrl+..."`) and trailing ellipsis (`"…"`)
/// so favorite tooltips and status messages read cleanly.
fn clean_effect_name(label: &str) -> &str {
    label
        .split("    ")
        .next()
        .unwrap_or(label)
        .trim_end_matches('…')
        .trim()
}

/// Interactive category-themed favorite icon placed beside each effect in the menu.
/// - In `Favorites` (`always_visible == true`), always shown filled in the theme accent color.
/// - In normal effect categories, revealed smoothly when hovering the effect row (including
///   the gap between the effect button and icon so moving across never flickers).
/// - On hover, fills with the theme accent color and paints a soft glowing background.
#[allow(clippy::too_many_arguments)]
fn favorite_icon_toggle_button(
    ui: &mut egui::Ui,
    row_id: egui::Id,
    icon: CategoryIcon,
    is_favorite: bool,
    always_visible: bool,
    effect_rect: egui::Rect,
    effect_hovered: bool,
    accent: egui::Color32,
    label: &str,
) -> egui::Response {
    let size = egui::vec2(27.0, 27.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let icon_hovered = response.hovered() || response.highlighted();
    let row_rect = effect_rect.union(rect);
    let pointer_in_row = ui
        .ctx()
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|pos| row_rect.contains(pos));
    let show_icon =
        always_visible || effect_hovered || icon_hovered || response.has_focus() || pointer_in_row;
    let visibility = if always_visible {
        1.0
    } else {
        ui.ctx()
            .animate_bool_with_time(row_id.with("fav_icon_reveal"), show_icon, 0.12)
    };

    if ui.is_rect_visible(rect) && visibility > 0.01 {
        let pressed = response.is_pointer_button_down_on();
        let dark = ui.visuals().dark_mode;
        let chip_radius = egui::CornerRadius::same(7);
        let painter = ui.painter();

        // Soft theme-colored glow behind the icon on hover (and subtle glow when favorited).
        if icon_hovered || pressed {
            let outer_alpha = ((if pressed {
                44.0
            } else if dark {
                34.0
            } else {
                26.0
            }) * visibility) as u8;
            let inner_alpha = ((if pressed {
                82.0
            } else if dark {
                58.0
            } else {
                44.0
            }) * visibility) as u8;
            painter.rect_filled(
                rect.expand(2.5),
                egui::CornerRadius::same(9),
                egui::Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    outer_alpha,
                ),
            );
            painter.rect_filled(
                rect,
                chip_radius,
                egui::Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    inner_alpha,
                ),
            );
        } else if is_favorite {
            let subtle_alpha = ((if dark { 20.0 } else { 14.0 }) * visibility) as u8;
            painter.rect_filled(
                rect,
                chip_radius,
                egui::Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    subtle_alpha,
                ),
            );
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                chip_radius,
                egui::Stroke::new(1.5_f32, accent),
                egui::StrokeKind::Inside,
            );
        }

        let scale = if pressed {
            0.92
        } else if icon_hovered {
            1.08
        } else {
            1.0
        };
        let filled = is_favorite || icon_hovered || pressed;
        let fill_color = accent.gamma_multiply(visibility);
        let stroke_color = if icon_hovered || pressed {
            fill_color
        } else {
            ui.visuals().text_color().gamma_multiply(0.68 * visibility)
        };
        let detail_color = ui.visuals().panel_fill.gamma_multiply(visibility);
        paint_category_icon(
            painter,
            icon,
            rect.center(),
            8.2 * scale,
            filled,
            stroke_color,
            fill_color,
            detail_color,
        );
    }
    let clean_name = clean_effect_name(label);
    let tooltip = if is_favorite {
        format!("Remove {clean_name} from Favorites")
    } else {
        format!("Add {clean_name} to Favorites")
    };
    response.on_hover_text(tooltip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_covers_every_menu_spec_once() {
        let mut seen = std::collections::BTreeSet::new();
        for spec in EffectSpec::ALL {
            match EffectMenuId::from_spec(&spec) {
                Some(id) => {
                    assert!(
                        seen.insert(id.as_str()),
                        "spec maps to a duplicate menu id {}",
                        id.as_str()
                    );
                }
                None => {
                    assert!(
                        matches!(
                            spec,
                            EffectSpec::SharpenLaplacian { .. }
                                | EffectSpec::DirectionalEmboss { .. }
                        ),
                        "unmapped spec has no menu exemption"
                    );
                }
            }
        }
        let ai_only = EffectMenuId::ALL
            .iter()
            .filter(|id| id.category() == EffectCategory::Ai)
            .count();
        assert_eq!(seen.len() + ai_only, EffectMenuId::ALL.len());
        for id in EffectMenuId::ALL {
            if id.category() != EffectCategory::Ai {
                assert!(seen.contains(id.as_str()));
            }
            assert!(!id.label().is_empty());
            assert_eq!(EffectMenuId::parse(id.as_str()), Some(id));
        }
        let mut labels = std::collections::BTreeSet::new();
        for id in EffectMenuId::ALL {
            assert!(labels.insert(id.label()), "duplicate label {}", id.label());
        }
        for category in EffectCategory::ALL {
            assert!(
                EffectMenuId::in_category(category).next().is_some(),
                "empty category {}",
                category.label()
            );
        }
    }

    #[test]
    fn push_recent_moves_duplicates_and_caps() {
        let mut recent = Vec::new();
        for id in [
            EffectMenuId::Invert,
            EffectMenuId::Blur,
            EffectMenuId::Sepia,
            EffectMenuId::Clouds,
            EffectMenuId::Emboss,
            EffectMenuId::Invert,
        ] {
            push_recent(&mut recent, id);
        }
        assert_eq!(recent.len(), MAX_RECENT_EFFECTS);
        assert_eq!(recent[0], EffectMenuId::Invert);
        assert_eq!(
            recent,
            vec![
                EffectMenuId::Invert,
                EffectMenuId::Emboss,
                EffectMenuId::Clouds,
                EffectMenuId::Sepia,
                EffectMenuId::Blur,
            ]
        );
    }

    #[test]
    fn invoke_records_recent_and_opens_the_same_dialog() {
        let mut app = EditorApp::test_new(vpaint_core::Document::new(4, 4));
        app.invoke_effect_menu(EffectMenuId::Blur);
        assert_eq!(app.recent_effects, vec![EffectMenuId::Blur]);
        assert!(app.show_blur_dialog);
        app.invoke_effect_menu(EffectMenuId::Invert);
        assert_eq!(
            app.recent_effects,
            vec![EffectMenuId::Invert, EffectMenuId::Blur]
        );
        assert_eq!(
            app.current_settings().recent_effects,
            vec!["invert".to_owned(), "blur".to_owned()]
        );
        assert!(app.pending_direct_effect.is_some() || app.last_effect == Some(EffectSpec::Invert));
    }

    #[test]
    fn dither_category_contains_all_dithers_but_not_halftone() {
        assert!(EffectCategory::ALL.contains(&EffectCategory::Dither));
        for id in [
            EffectMenuId::Bayer,
            EffectMenuId::Atkinson,
            EffectMenuId::FloydSteinberg,
            EffectMenuId::PaletteDither,
            EffectMenuId::BlueNoise,
        ] {
            assert_eq!(id.category(), EffectCategory::Dither);
        }
        assert_eq!(EffectMenuId::Halftone.category(), EffectCategory::Stylize);
        assert_eq!(EffectCategory::Ai.label(), "AI Effects");
        for id in [
            EffectMenuId::AiUpscale,
            EffectMenuId::AiDenoise,
            EffectMenuId::AiSharpen,
            EffectMenuId::AiColorize,
            EffectMenuId::ObjectEraser,
            EffectMenuId::RemoveBackground,
            EffectMenuId::AiSuperResolution,
            EffectMenuId::AiSmartSelect,
            EffectMenuId::AiLineArt,
            EffectMenuId::AiDepth,
            EffectMenuId::AiDeblur,
            EffectMenuId::AiFaceRestore,
            EffectMenuId::AiInterpolate,
            EffectMenuId::AiModels,
        ] {
            assert_eq!(id.category(), EffectCategory::Ai);
        }
    }

    #[test]
    fn sanitize_drops_unknown_and_duplicates() {
        let cleaned = sanitize_recent_ids(vec![
            "nope".to_owned(),
            "invert".to_owned(),
            "invert".to_owned(),
            "blur".to_owned(),
            "sepia".to_owned(),
            "clouds".to_owned(),
            "emboss".to_owned(),
            "noise".to_owned(),
        ]);
        assert_eq!(cleaned, vec!["invert", "blur", "sepia", "clouds", "emboss"]);
    }

    #[test]
    fn photo_effects_map_to_expected_categories() {
        for id in [
            EffectMenuId::UnsharpMask,
            EffectMenuId::HighPass,
            EffectMenuId::Clarity,
            EffectMenuId::Dehaze,
            EffectMenuId::FilmGrain,
            EffectMenuId::Halation,
        ] {
            assert_eq!(id.category(), EffectCategory::Photo);
        }
        for id in [EffectMenuId::TiltShift, EffectMenuId::LensBlur] {
            assert_eq!(id.category(), EffectCategory::Blur);
        }
        assert_eq!(EffectMenuId::ChannelMixer.category(), EffectCategory::Color);
        for id in [EffectMenuId::InnerShadow, EffectMenuId::InnerGlow] {
            assert_eq!(id.category(), EffectCategory::Stylize);
        }
        for id in [
            EffectMenuId::PolarCoordinates,
            EffectMenuId::DisplacementMap,
        ] {
            assert_eq!(id.category(), EffectCategory::Distort);
        }
    }

    #[test]
    fn toggle_favorite_adds_removes_preserves_order_and_marks_dirty() {
        let mut app = EditorApp::test_new(vpaint_core::Document::new(4, 4));
        app.settings_dirty = false;

        assert!(app.toggle_favorite_effect(EffectMenuId::Blur));
        assert!(app.toggle_favorite_effect(EffectMenuId::FilmGrain));
        assert!(app.toggle_favorite_effect(EffectMenuId::Invert));
        assert!(app.settings_dirty);
        assert_eq!(
            app.favorite_effects,
            vec![
                EffectMenuId::Blur,
                EffectMenuId::FilmGrain,
                EffectMenuId::Invert,
            ]
        );
        assert_eq!(
            app.current_settings().favorite_effects,
            vec![
                "blur".to_owned(),
                "film_grain".to_owned(),
                "invert".to_owned(),
            ]
        );
        assert!(app.is_favorite_effect(EffectMenuId::FilmGrain));
        assert_eq!(app.status, "Added Invert to Favorites.");

        // Non-favoritable utility entry is ignored cleanly.
        app.settings_dirty = false;
        assert!(!app.toggle_favorite_effect(EffectMenuId::AiModels));
        assert!(!app.settings_dirty);
        assert!(!app.is_favorite_effect(EffectMenuId::AiModels));

        // Removing a middle favorite preserves the order of remaining favorites.
        assert!(!app.toggle_favorite_effect(EffectMenuId::FilmGrain));
        assert!(app.settings_dirty);
        assert_eq!(
            app.favorite_effects,
            vec![EffectMenuId::Blur, EffectMenuId::Invert]
        );
        assert_eq!(app.status, "Removed Film Grain from Favorites.");
    }

    #[test]
    fn sanitize_favorite_ids_drops_unknown_duplicates_and_non_favoritable() {
        let cleaned = sanitize_favorite_ids(vec![
            "nope".to_owned(),
            "ai_models".to_owned(),
            "blur".to_owned(),
            "blur".to_owned(),
            "halation".to_owned(),
            "invert".to_owned(),
            "sepia".to_owned(),
            "clouds".to_owned(),
            "emboss".to_owned(),
            "noise".to_owned(),
        ]);
        // Unlike recent_effects (capped at 5), favorites are not capped at 5.
        assert_eq!(
            cleaned,
            vec![
                "blur", "halation", "invert", "sepia", "clouds", "emboss", "noise",
            ]
        );
        assert_eq!(
            favorite_ids_from_settings(&[
                "ai_models".to_owned(),
                "blur".to_owned(),
                "blur".to_owned(),
                "unknown".to_owned(),
                "halation".to_owned(),
            ]),
            vec![EffectMenuId::Blur, EffectMenuId::Halation]
        );
    }

    #[test]
    fn every_effect_category_has_a_unique_icon_and_renders_cleanly() {
        let mut seen = std::collections::HashSet::new();
        for category in EffectCategory::ALL {
            let icon = CategoryIcon::for_category(category);
            assert!(
                seen.insert(icon),
                "category {:?} shares duplicate icon {:?}",
                category,
                icon
            );
        }
        assert_eq!(seen.len(), EffectCategory::ALL.len());

        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let painter = ui.painter();
                for (index, category) in EffectCategory::ALL.iter().enumerate() {
                    let icon = CategoryIcon::for_category(*category);
                    let y = 24.0 + index as f32 * 28.0;
                    paint_category_icon(
                        painter,
                        icon,
                        egui::pos2(24.0, y),
                        8.2,
                        false,
                        egui::Color32::WHITE,
                        egui::Color32::from_rgb(0xe7, 0xa3, 0xb4),
                        egui::Color32::from_rgb(24, 24, 28),
                    );
                    paint_category_icon(
                        painter,
                        icon,
                        egui::pos2(60.0, y),
                        8.2,
                        true,
                        egui::Color32::WHITE,
                        egui::Color32::from_rgb(0xe7, 0xa3, 0xb4),
                        egui::Color32::from_rgb(24, 24, 28),
                    );
                }
            });
        });
    }

    #[test]
    fn show_effects_menu_renders_cleanly_empty_and_populated() {
        let mut app = EditorApp::test_new(vpaint_core::Document::new(8, 8));
        let ctx = egui::Context::default();
        // Empty favorites & recent pass.
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.show_effects_menu(ui);
            });
        });

        // Populated recent + favorites (including >16 scrollable favorites).
        app.note_recent_effect(EffectMenuId::Blur);
        app.note_recent_effect(EffectMenuId::FilmGrain);
        for id in EffectMenuId::ALL.iter().copied().take(20) {
            app.toggle_favorite_effect(id);
        }
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.show_effects_menu(ui);
            });
        });
    }
}
