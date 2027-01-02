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
    Cyberpsychosis,
    Databend,
    JpegCrush,
    Datamosh,
    SlitScan,
    CrtPhosphor,
    InterlaceTear,
    NtscPhase,
    DomainWarp,
    ShatterGlass,
    PixelMelt,
    Droste,
    RollingShutter,
    RiemersmaDither,
    ClusteredDot,
    LineModDither,
    GlitchDither,
    ErrorDiffuseDither,
    RuttEtra,
    Sonification,
    LowPoly,
    FlowFieldArt,
    PrimitiveShapes,
    PixelEncrypt,
    C64Dither,
    RawFormatBend,
    GlitchSweep,
    GlitchChains,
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
    pub(crate) const ALL: [Self; 152] = [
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
        Self::Cyberpsychosis,
        Self::Databend,
        Self::JpegCrush,
        Self::Datamosh,
        Self::SlitScan,
        Self::CrtPhosphor,
        Self::InterlaceTear,
        Self::NtscPhase,
        Self::DomainWarp,
        Self::ShatterGlass,
        Self::PixelMelt,
        Self::Droste,
        Self::RollingShutter,
        Self::RiemersmaDither,
        Self::ClusteredDot,
        Self::LineModDither,
        Self::GlitchDither,
        Self::ErrorDiffuseDither,
        Self::RuttEtra,
        Self::Sonification,
        Self::LowPoly,
        Self::FlowFieldArt,
        Self::PrimitiveShapes,
        Self::PixelEncrypt,
        Self::C64Dither,
        Self::RawFormatBend,
        Self::GlitchSweep,
        Self::GlitchChains,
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
            | Self::SignalDropout
            | Self::Cyberpsychosis
            | Self::Databend
            | Self::JpegCrush
            | Self::Datamosh
            | Self::SlitScan
            | Self::CrtPhosphor
            | Self::InterlaceTear
            | Self::NtscPhase
            | Self::RuttEtra
            | Self::Sonification
            | Self::PixelEncrypt
            | Self::RawFormatBend
            | Self::GlitchSweep
            | Self::GlitchChains => EffectCategory::Glitch,
            Self::Bayer
            | Self::Atkinson
            | Self::FloydSteinberg
            | Self::PaletteDither
            | Self::BlueNoise
            | Self::RiemersmaDither
            | Self::ClusteredDot
            | Self::LineModDither
            | Self::GlitchDither
            | Self::ErrorDiffuseDither
            | Self::C64Dither => EffectCategory::Dither,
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
            | Self::DisplacementMap
            | Self::DomainWarp
            | Self::ShatterGlass
            | Self::PixelMelt
            | Self::Droste
            | Self::RollingShutter
            | Self::LowPoly
            | Self::FlowFieldArt
            | Self::PrimitiveShapes => EffectCategory::Distort,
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
            Self::Exposure => "Exposure…    Alt+Shift+E",
            Self::TemperatureTint => "Temperature/Tint…",
            Self::Desaturate => "Desaturate…",
            Self::InvertAlpha => "Invert Alpha    Ctrl+Alt+I",
            Self::AutoLevel => "Auto Contrast    Ctrl+Shift+L",
            Self::BlackAndWhite => "Black and White…    Ctrl+Shift+G",
            Self::ColorBalance => "Color Balance…    Alt+Shift+C",
            Self::HighlightsShadows => "Highlights & Shadows…",
            Self::Threshold => "Threshold…    Alt+Shift+T",
            Self::Blur => "Gaussian Blur…    Alt+Shift+B",
            Self::MotionBlur => "Motion Blur…",
            Self::RadialBlur => "Radial Blur…",
            Self::ZoomBlur => "Zoom Blur…",
            Self::Median => "Median…",
            Self::SurfaceBlur => "Surface Blur…",
            Self::Fragment => "Fragment…",
            Self::Soften => "Blur…",
            Self::RedEye => "Red Eye Removal…",
            Self::ReduceNoise => "Reduce Noise…",
            Self::Sharpen => "Sharpen…    Alt+Shift+S",
            Self::Glow => "Glow…    Alt+Shift+G",
            Self::OilPaint => "Oil Paint…",
            Self::PencilSketch => "Pencil Sketch…",
            Self::InkSketch => "Ink Sketch…",
            Self::Vignette => "Vignette…    Alt+Shift+V",
            Self::DropShadow => "Drop Shadow…    Alt+Shift+D",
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
            Self::GradientMap => "Gradient Map…    Alt+Shift+M",
            Self::OklchTint => "OkLCh Tint…",
            Self::PaletteMap => "Palette Map…",
            Self::ColorTransfer => "Color Transfer…",
            Self::HistogramMatch => "Histogram Match…",
            Self::CubeLut => "3D LUT (.cube)…",
            Self::SelectiveChroma => "Selective Hue/Chroma…",
            Self::Scanlines => "Scanlines…",
            Self::ChromaticAberration => "Chromatic Aberration…    Alt+Shift+A",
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
            Self::Cyberpsychosis => "Cyberpsychosis…",
            Self::Databend => "Databend…",
            Self::JpegCrush => "JPEG Crush…",
            Self::Datamosh => "Datamosh…",
            Self::SlitScan => "Slit-Scan Stretch…",
            Self::CrtPhosphor => "CRT Phosphor…",
            Self::InterlaceTear => "Interlace Tear…",
            Self::NtscPhase => "NTSC Phase Glitch…",
            Self::DomainWarp => "Liquid Domain Warp…",
            Self::ShatterGlass => "Shatter Glass…",
            Self::PixelMelt => "Pixel Melt…",
            Self::Droste => "Droste Spiral…",
            Self::RollingShutter => "Rolling Shutter…",
            Self::RiemersmaDither => "Riemersma Dither…",
            Self::ClusteredDot => "Clustered-Dot Screen…",
            Self::LineModDither => "Line Modulation Dither…",
            Self::GlitchDither => "Glitch Dither…",
            Self::ErrorDiffuseDither => "Error Diffusion (JJN/Stucki)…",
            Self::RuttEtra => "Rutt-Etra Scanlines…",
            Self::Sonification => "Sonification (Audio DSP)…",
            Self::LowPoly => "Delaunay Low-Poly…",
            Self::FlowFieldArt => "Flow-Field Line Art…",
            Self::PrimitiveShapes => "Primitive Shape Reconstruct…",
            Self::PixelEncrypt => "Keyed Pixel Encrypt…",
            Self::C64Dither => "C64 Attribute-Cell Dither…",
            Self::RawFormatBend => "Raw Stride / Format Bend…",
            Self::GlitchSweep => "Animate Parameter Sweep…",
            Self::GlitchChains => "Glitch Chains (Macros)…",
            Self::Atkinson => "Atkinson Dither…",
            Self::FloydSteinberg => "Floyd–Steinberg Dither…",
            Self::PaletteDither => "Palette Dither…",
            Self::BlueNoise => "Blue-Noise Dither…",
            Self::UnsharpMask => "Unsharp Mask…    Alt+Shift+U",
            Self::HighPass => "High-Pass…",
            Self::Clarity => "Clarity…",
            Self::Dehaze => "Dehaze…",
            Self::InnerShadow => "Inner Shadow…",
            Self::InnerGlow => "Inner Glow…",
            Self::TiltShift => "Tilt-Shift…",
            Self::LensBlur => "Lens Blur…",
            Self::ChannelMixer => "Channel Mixer…",
            Self::FilmGrain => "Film Grain…    Alt+Shift+F",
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
            Self::Cyberpsychosis => "cyberpsychosis",
            Self::Databend => "databend",
            Self::JpegCrush => "jpeg_crush",
            Self::Datamosh => "datamosh",
            Self::SlitScan => "slit_scan",
            Self::CrtPhosphor => "crt_phosphor",
            Self::InterlaceTear => "interlace_tear",
            Self::NtscPhase => "ntsc_phase",
            Self::DomainWarp => "domain_warp",
            Self::ShatterGlass => "shatter_glass",
            Self::PixelMelt => "pixel_melt",
            Self::Droste => "droste",
            Self::RollingShutter => "rolling_shutter",
            Self::RiemersmaDither => "riemersma_dither",
            Self::ClusteredDot => "clustered_dot",
            Self::LineModDither => "line_mod_dither",
            Self::GlitchDither => "glitch_dither",
            Self::ErrorDiffuseDither => "error_diffuse_dither",
            Self::RuttEtra => "rutt_etra",
            Self::Sonification => "sonification",
            Self::LowPoly => "low_poly",
            Self::FlowFieldArt => "flow_field_art",
            Self::PrimitiveShapes => "primitive_shapes",
            Self::PixelEncrypt => "pixel_encrypt",
            Self::C64Dither => "c64_dither",
            Self::RawFormatBend => "raw_format_bend",
            Self::GlitchSweep => "glitch_sweep",
            Self::GlitchChains => "glitch_chains",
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
            EffectSpec::Cyberpsychosis { .. } => Self::Cyberpsychosis,
            EffectSpec::Databend { .. } => Self::Databend,
            EffectSpec::JpegCrush { .. } => Self::JpegCrush,
            EffectSpec::Datamosh { .. } => Self::Datamosh,
            EffectSpec::SlitScan { .. } => Self::SlitScan,
            EffectSpec::CrtPhosphor { .. } => Self::CrtPhosphor,
            EffectSpec::InterlaceTear { .. } => Self::InterlaceTear,
            EffectSpec::NtscPhase { .. } => Self::NtscPhase,
            EffectSpec::DomainWarp { .. } => Self::DomainWarp,
            EffectSpec::ShatterGlass { .. } => Self::ShatterGlass,
            EffectSpec::PixelMelt { .. } => Self::PixelMelt,
            EffectSpec::Droste { .. } => Self::Droste,
            EffectSpec::RollingShutter { .. } => Self::RollingShutter,
            EffectSpec::RiemersmaDither { .. } => Self::RiemersmaDither,
            EffectSpec::ClusteredDot { .. } => Self::ClusteredDot,
            EffectSpec::LineModDither { .. } => Self::LineModDither,
            EffectSpec::GlitchDither { .. } => Self::GlitchDither,
            EffectSpec::ErrorDiffuseDither { .. } => Self::ErrorDiffuseDither,
            EffectSpec::RuttEtra { .. } => Self::RuttEtra,
            EffectSpec::Sonification { .. } => Self::Sonification,
            EffectSpec::LowPoly { .. } => Self::LowPoly,
            EffectSpec::FlowFieldArt { .. } => Self::FlowFieldArt,
            EffectSpec::PrimitiveShapes { .. } => Self::PrimitiveShapes,
            EffectSpec::PixelEncrypt { .. } => Self::PixelEncrypt,
            EffectSpec::C64Dither { .. } => Self::C64Dither,
            EffectSpec::RawFormatBend { .. } => Self::RawFormatBend,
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
        if self.any_effect_or_ai_dialog_open() {
            self.status = "Bitte zuerst den offenen Effekt-Dialog schließen.".to_owned();
            return;
        }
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
            EffectMenuId::Cyberpsychosis => self.open_cyberpsychosis_dialog(),
            EffectMenuId::Databend => self.open_databend_dialog(),
            EffectMenuId::JpegCrush => self.open_jpeg_crush_dialog(),
            EffectMenuId::Datamosh => self.open_datamosh_dialog(),
            EffectMenuId::SlitScan => self.open_slit_scan_dialog(),
            EffectMenuId::CrtPhosphor => self.open_crt_phosphor_dialog(),
            EffectMenuId::InterlaceTear => self.open_interlace_tear_dialog(),
            EffectMenuId::NtscPhase => self.open_ntsc_phase_dialog(),
            EffectMenuId::DomainWarp => self.open_domain_warp_dialog(),
            EffectMenuId::ShatterGlass => self.open_shatter_glass_dialog(),
            EffectMenuId::PixelMelt => self.open_pixel_melt_dialog(),
            EffectMenuId::Droste => self.open_droste_dialog(),
            EffectMenuId::RollingShutter => self.open_rolling_shutter_dialog(),
            EffectMenuId::RiemersmaDither => self.open_riemersma_dither_dialog(),
            EffectMenuId::ClusteredDot => self.open_clustered_dot_dialog(),
            EffectMenuId::LineModDither => self.open_line_mod_dither_dialog(),
            EffectMenuId::GlitchDither => self.open_glitch_dither_dialog(),
            EffectMenuId::ErrorDiffuseDither => self.open_error_diffuse_dither_dialog(),
            EffectMenuId::RuttEtra => self.open_rutt_etra_dialog(),
            EffectMenuId::Sonification => self.open_sonification_dialog(),
            EffectMenuId::LowPoly => self.open_low_poly_dialog(),
            EffectMenuId::FlowFieldArt => self.open_flow_field_art_dialog(),
            EffectMenuId::PrimitiveShapes => self.open_primitive_shapes_dialog(),
            EffectMenuId::PixelEncrypt => self.open_pixel_encrypt_dialog(),
            EffectMenuId::C64Dither => self.open_c64_dither_dialog(),
            EffectMenuId::RawFormatBend => self.open_raw_format_bend_dialog(),
            EffectMenuId::GlitchSweep => self.open_glitch_sweep_dialog(),
            EffectMenuId::GlitchChains => {
                self.krita_suite.show_macro_recorder = true;
            }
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
        let dialog_open = self.any_effect_or_ai_dialog_open();
        let menu_right_x = ui.max_rect().right();
        for &id in ids {
            ui.push_id(id.as_str(), |ui| {
                let row_id = ui.id();
                let can_invoke = !dialog_open && (has_active || !id.is_favoritable());
                if always_show_icons {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let effect_resp = ui
                            .add_enabled(
                                can_invoke,
                                crate::theme::CornerButton::new(id.label())
                                    .no_wrap()
                                    .min_width(button_width),
                            )
                            .on_disabled_hover_text(if dialog_open {
                                "Close the active effect dialog first."
                            } else {
                                "Requires an active bitmap layer."
                            });
                        if effect_resp.clicked() {
                            self.invoke_effect_menu(id);
                            ui.close_menu();
                        }
                        if id.is_favoritable() {
                            let is_fav = self.is_favorite_effect(id);
                            let icon = CategoryIcon::for_category(id.category());
                            if favorite_icon_toggle_button(
                                ui,
                                row_id,
                                icon,
                                is_fav,
                                true,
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
                } else {
                    let effect_resp = ui
                        .add_enabled(
                            can_invoke,
                            crate::theme::CornerButton::new(id.label())
                                .no_wrap()
                                .min_width(button_width),
                        )
                        .on_disabled_hover_text(if dialog_open {
                            "Close the active effect dialog first."
                        } else {
                            "Requires an active bitmap layer."
                        });
                    if effect_resp.clicked() {
                        self.invoke_effect_menu(id);
                        ui.close_menu();
                    }
                    if id.is_favoritable() {
                        let is_fav = self.is_favorite_effect(id);
                        let icon = CategoryIcon::for_category(id.category());
                        let anchor_x = effect_resp.rect.max.x.max(menu_right_x);
                        if favorite_icon_hover_popout(
                            ui,
                            row_id,
                            icon,
                            is_fav,
                            effect_resp.rect,
                            anchor_x,
                            effect_resp.hovered() || effect_resp.has_focus(),
                            accent,
                            id.label(),
                            &mut self.fav_popout_rect,
                        ) {
                            self.toggle_favorite_effect(id);
                        }
                    }
                }
            });
        }
    }

    pub(crate) fn show_effects_menu(&mut self, ui: &mut egui::Ui) {
        let has_active = !self.active_is_group();
        let dialog_open = self.any_effect_or_ai_dialog_open();
        if dialog_open {
            ui.colored_label(
                self.accent_color(),
                "Aktiver Effekt-Dialog offen — zuerst schließen.",
            );
            ui.separator();
        }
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
        let workchains_label = if self.mcp_workchains.workflows.is_empty() {
            "Workchains".to_owned()
        } else {
            format!("Workchains ({})", self.mcp_workchains.workflows.len())
        };
        ui.menu_button(workchains_label, |ui| {
            self.show_workchains_menu_contents(ui, has_active, dialog_open);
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
                !dialog_open && has_active && self.last_effect.is_some(),
                crate::theme::CornerButton::new("Repeat Last Effect    Ctrl+F"),
            )
            .on_disabled_hover_text(if dialog_open {
                "Close the active effect dialog first."
            } else {
                "No recent effect available."
            })
            .clicked()
        {
            self.repeat_last_effect();
            ui.close_menu();
        }
        ui.label("Applies to the active layer; a selection masks it.");
    }

    /// Renders the `Effects → Workchains` submenu: non-empty folders as native subcategories
    /// (submenus), unfiled Workchains directly below (scrollable when >16), plus the bottom
    /// `"Make new Workchain…"` entry.
    fn show_workchains_menu_contents(
        &mut self,
        ui: &mut egui::Ui,
        has_active: bool,
        dialog_open: bool,
    ) {
        let total = self.mcp_workchains.workflows.len();
        let can_open_builder = !dialog_open || self.show_mcp_workchains_dialog;
        if total == 0 {
            ui.add_enabled(
                false,
                crate::theme::CornerButton::new("None yet — click \"Make new Workchain…\" below")
                    .no_wrap(),
            );
        } else {
            let folders = self.mcp_workchains.all_folders();
            let mut rendered_any_folder = false;
            for folder in &folders {
                let in_folder: Vec<usize> = self
                    .mcp_workchains
                    .workflows
                    .iter()
                    .enumerate()
                    .filter(|(_, wf)| {
                        wf.folder
                            .as_deref()
                            .map(str::trim)
                            .is_some_and(|f| f == folder.as_str())
                    })
                    .map(|(i, _)| i)
                    .collect();
                if in_folder.is_empty() {
                    continue;
                }
                rendered_any_folder = true;
                ui.menu_button(format!("📁 {folder} ({})", in_folder.len()), |ui| {
                    if in_folder.len() > 16 {
                        egui::ScrollArea::vertical()
                            .max_height(520.0)
                            .auto_shrink([true, true])
                            .show(ui, |ui| {
                                self.show_workchain_menu_rows(
                                    ui,
                                    &in_folder,
                                    has_active,
                                    dialog_open,
                                    can_open_builder,
                                );
                            });
                    } else {
                        self.show_workchain_menu_rows(
                            ui,
                            &in_folder,
                            has_active,
                            dialog_open,
                            can_open_builder,
                        );
                    }
                    ui.separator();
                    let new_in_folder_resp = ui
                        .add_enabled(
                            can_open_builder,
                            crate::theme::CornerButton::new(format!(
                                "Make new in \"{folder}\"…"
                            ))
                            .no_wrap(),
                        )
                        .on_hover_text(format!(
                            "Create a new Workchain inside folder \"{folder}\""
                        ))
                        .on_disabled_hover_text("Close the active effect dialog first.");
                    if new_in_folder_resp.clicked() {
                        self.open_new_workchain_builder_in_folder(Some(folder.clone()));
                        ui.close_menu();
                    }
                });
            }

            let unfiled: Vec<usize> = self
                .mcp_workchains
                .workflows
                .iter()
                .enumerate()
                .filter(|(_, wf)| {
                    wf.folder
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .is_none()
                })
                .map(|(i, _)| i)
                .collect();

            if !unfiled.is_empty() {
                if rendered_any_folder {
                    ui.separator();
                }
                if unfiled.len() > 16 {
                    egui::ScrollArea::vertical()
                        .max_height(520.0)
                        .auto_shrink([true, true])
                        .show(ui, |ui| {
                            self.show_workchain_menu_rows(
                                ui,
                                &unfiled,
                                has_active,
                                dialog_open,
                                can_open_builder,
                            );
                        });
                } else {
                    self.show_workchain_menu_rows(
                        ui,
                        &unfiled,
                        has_active,
                        dialog_open,
                        can_open_builder,
                    );
                }
            }
        }
        ui.separator();
        let make_new_resp = ui
            .add_enabled(
                can_open_builder,
                crate::theme::CornerButton::new("Make new Workchain…").no_wrap(),
            )
            .on_hover_text("Create a new stacked effect chain with live preview")
            .on_disabled_hover_text("Close the active effect dialog first.");
        if make_new_resp.clicked() {
            self.open_new_workchain_builder();
            ui.close_menu();
        }
    }

    /// Renders rows for saved Workchains inside `Effects → Workchains`.
    fn show_workchain_menu_rows(
        &mut self,
        ui: &mut egui::Ui,
        workflow_indices: &[usize],
        has_active: bool,
        dialog_open: bool,
        can_open_builder: bool,
    ) {
        let font_id = egui::TextStyle::Button.resolve(ui.style());
        let text_color = ui.visuals().text_color();
        let max_text_width = ui.fonts(|fonts| {
            workflow_indices
                .iter()
                .filter_map(|&idx| self.mcp_workchains.workflows.get(idx))
                .map(|wf| {
                    let label = format!("{} ({})", wf.name, wf.effects.len());
                    fonts
                        .layout_no_wrap(label, font_id.clone(), text_color)
                        .size()
                        .x
                })
                .fold(0.0_f32, f32::max)
        });
        let button_width = (max_text_width + 26.0).ceil().max(160.0);

        let mut open_idx: Option<usize> = None;
        let mut run_idx: Option<usize> = None;
        for &idx in workflow_indices {
            let Some(wf) = self.mcp_workchains.workflows.get(idx) else {
                continue;
            };
            let label = format!("{} ({})", wf.name, wf.effects.len());
            let has_ai = wf.effects.iter().any(|v| v.get("ai").is_some());
            let hover_text = if wf.description.trim().is_empty() {
                format!(
                    "Open \"{}\" ({} step{}) in Workchain builder with live preview",
                    wf.name,
                    wf.effects.len(),
                    if wf.effects.len() == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "{} — Open in Workchain builder with live preview",
                    wf.description.trim()
                )
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let open_resp = ui
                    .add_enabled(
                        can_open_builder,
                        crate::theme::CornerButton::new(&label)
                            .no_wrap()
                            .min_width(button_width),
                    )
                    .on_hover_text(&hover_text)
                    .on_disabled_hover_text("Close the active effect dialog first.");
                if open_resp.clicked() {
                    open_idx = Some(idx);
                    ui.close_menu();
                }

                let can_quick_run = !dialog_open && has_active && !has_ai && !wf.effects.is_empty();
                let run_resp = ui
                    .add_enabled(
                        can_quick_run,
                        crate::theme::CornerButton::new("▶").no_wrap(),
                    )
                    .on_hover_text(format!("Apply \"{}\" directly to active layer", wf.name))
                    .on_disabled_hover_text(if dialog_open {
                        "Close the active effect dialog first."
                    } else if !has_active {
                        "Select a bitmap layer first."
                    } else if has_ai {
                        "Chains with AI steps cannot run synchronously from the menu."
                    } else {
                        "Workchain has no steps."
                    });
                if run_resp.clicked() {
                    run_idx = Some(idx);
                    ui.close_menu();
                }
            });
        }
        if let Some(idx) = open_idx
            && let Some(wf) = self.mcp_workchains.workflows.get(idx).cloned()
        {
            self.open_workchain_in_builder(&wf);
        }
        if let Some(idx) = run_idx
            && let Some(wf) = self.mcp_workchains.workflows.get(idx).cloned()
        {
            match vpaint_headless::validate_workflow(&wf) {
                Ok(steps) => self.run_workchain_on_active_layer(&steps, &wf.name),
                Err(err) => {
                    self.error = Some(format!("Workchain \"{}\": {err}", wf.name));
                }
            }
        }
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
    Sensu,
    Seigaiha,
    Fuji,
    Chochin,
    Katana,
    Onigiri,
    OrigamiTsuru,
    Tomoe,
    Daruma,
    Torii,
}

impl CategoryIcon {
    const fn for_category(category: EffectCategory) -> Self {
        match category {
            EffectCategory::Color => Self::Sakura,
            EffectCategory::Tone => Self::Sensu,
            EffectCategory::Blur => Self::Seigaiha,
            EffectCategory::Photo => Self::Fuji,
            EffectCategory::Stylize => Self::Chochin,
            EffectCategory::Glitch => Self::Katana,
            EffectCategory::Dither => Self::Onigiri,
            EffectCategory::LineArt => Self::OrigamiTsuru,
            EffectCategory::Distort => Self::Tomoe,
            EffectCategory::Render => Self::Daruma,
            EffectCategory::Ai => Self::Torii,
        }
    }
}

/// Draws a clean open polyline with smooth circular end-caps (no miter spikes).
fn paint_rounded_polyline(painter: &egui::Painter, points: &[egui::Pos2], stroke: egui::Stroke) {
    if points.len() < 2 || stroke.width <= 0.0 {
        return;
    }
    let cap_r = stroke.width * 0.5;
    for pair in points.windows(2) {
        if pair[0].distance_sq(pair[1]) >= 1e-4 {
            painter.line_segment([pair[0], pair[1]], stroke);
        }
    }
    painter.circle_filled(points[0], cap_r, stroke.color);
    painter.circle_filled(*points.last().unwrap(), cap_r, stroke.color);
}

/// Draws a clean closed polyline using individual segments (zero miter spikes).
fn paint_closed_outline(painter: &egui::Painter, points: &[egui::Pos2], stroke: egui::Stroke) {
    if points.len() < 2 || stroke.width <= 0.0 {
        return;
    }
    for pair in points.windows(2) {
        if pair[0].distance_sq(pair[1]) >= 1e-4 {
            painter.line_segment([pair[0], pair[1]], stroke);
        }
    }
    if points.len() >= 3 {
        let first = points[0];
        let last = points[points.len() - 1];
        if last.distance_sq(first) >= 1e-4 {
            painter.line_segment([last, first], stroke);
        }
    }
}

/// Draws a single line segment with smooth rounded end-caps.
fn paint_rounded_segment(
    painter: &egui::Painter,
    a: egui::Pos2,
    b: egui::Pos2,
    stroke: egui::Stroke,
) {
    if stroke.width <= 0.0 {
        return;
    }
    let cap_r = stroke.width * 0.5;
    painter.line_segment([a, b], stroke);
    painter.circle_filled(a, cap_r, stroke.color);
    painter.circle_filled(b, cap_r, stroke.color);
}

/// Evaluates a quadratic Bézier curve `p0 -> ctrl -> p1` at `t`.
fn quad_bezier(p0: egui::Pos2, ctrl: egui::Pos2, p1: egui::Pos2, t: f32) -> egui::Pos2 {
    let inv = 1.0 - t;
    egui::pos2(
        inv * inv * p0.x + 2.0 * inv * t * ctrl.x + t * t * p1.x,
        inv * inv * p0.y + 2.0 * inv * t * ctrl.y + t * t * p1.y,
    )
}

/// Paints a crisp, outline-only traditional Japanese motif for `icon` centered
/// at `center` with outer half-extent `r` in a single `color` (no fill, no glow).
fn paint_category_icon(
    painter: &egui::Painter,
    icon: CategoryIcon,
    center: egui::Pos2,
    r: f32,
    color: egui::Color32,
) {
    let pt = |nx: f32, ny: f32| egui::pos2(center.x + nx * r, center.y + ny * r);
    let stroke = egui::Stroke::new(1.55_f32, color);
    let fine = egui::Stroke::new(1.20_f32, color);

    match icon {
        CategoryIcon::Sakura => {
            // Traditional 5-petal Sakura blossom with the iconic V-notch on every petal tip.
            let mut contour = Vec::with_capacity(50);
            for i in 0..5 {
                let base_a =
                    -std::f32::consts::FRAC_PI_2 + i as f32 * (std::f32::consts::TAU / 5.0);
                let step = std::f32::consts::TAU / 5.0;
                let p = |da: f32, rad: f32| {
                    let a = base_a + da;
                    pt(a.cos() * rad, a.sin() * rad)
                };
                // Petal base -> left lobe -> V-notch -> right lobe -> next valley
                let valley_l = p(-step * 0.5, 0.34);
                let left_shoulder = p(-step * 0.34, 0.88);
                let left_tip = p(-step * 0.14, 0.96);
                let notch = p(0.0, 0.72);
                let right_tip = p(step * 0.14, 0.96);
                let right_shoulder = p(step * 0.34, 0.88);
                let valley_r = p(step * 0.5, 0.34);

                for s in 0..3 {
                    contour.push(quad_bezier(
                        valley_l,
                        left_shoulder,
                        left_tip,
                        s as f32 / 3.0,
                    ));
                }
                contour.push(left_tip);
                contour.push(notch);
                contour.push(right_tip);
                for s in 1..=3 {
                    contour.push(quad_bezier(
                        right_tip,
                        right_shoulder,
                        valley_r,
                        s as f32 / 3.0,
                    ));
                }
            }
            paint_closed_outline(painter, &contour, stroke);
            painter.circle_stroke(center, r * 0.17, fine);
        }
        CategoryIcon::Sensu => {
            // Traditional Japanese folding fan (Sensu): 120° fan arc + pivot + pleated ribs.
            let pivot = pt(0.0, 0.74);
            let outer_r = 1.48;
            let inner_r = 0.42;
            let start_a = -std::f32::consts::FRAC_PI_2 - 0.96;
            let end_a = -std::f32::consts::FRAC_PI_2 + 0.96;
            let mut outer_arc = Vec::with_capacity(17);
            let mut inner_arc = Vec::with_capacity(13);
            for i in 0..=16 {
                let a = start_a + (end_a - start_a) * (i as f32 / 16.0);
                outer_arc.push(egui::pos2(
                    pivot.x + a.cos() * outer_r * r,
                    pivot.y + a.sin() * outer_r * r,
                ));
            }
            for i in 0..=12 {
                let a = start_a + (end_a - start_a) * (i as f32 / 12.0);
                inner_arc.push(egui::pos2(
                    pivot.x + a.cos() * inner_r * r,
                    pivot.y + a.sin() * inner_r * r,
                ));
            }
            paint_rounded_polyline(painter, &outer_arc, stroke);
            paint_rounded_polyline(painter, &inner_arc, fine);
            // Outer bamboo ribs from pivot to fan tips.
            paint_rounded_segment(painter, pivot, outer_arc[0], stroke);
            paint_rounded_segment(painter, pivot, *outer_arc.last().unwrap(), stroke);
            // Three interior folding pleats.
            for k in [1_u32, 2, 3] {
                let t = k as f32 / 4.0;
                let a = start_a + (end_a - start_a) * t;
                let p0 = egui::pos2(
                    pivot.x + a.cos() * inner_r * r,
                    pivot.y + a.sin() * inner_r * r,
                );
                let p1 = egui::pos2(
                    pivot.x + a.cos() * outer_r * r,
                    pivot.y + a.sin() * outer_r * r,
                );
                paint_rounded_segment(painter, p0, p1, fine);
            }
        }
        CategoryIcon::Seigaiha => {
            // Traditional Japanese Seigaiha (concentric ocean wave pattern).
            let draw_wave_fan = |cx: f32, cy: f32, radii: &[f32]| {
                for &rad in radii {
                    let mut arc = Vec::with_capacity(13);
                    for i in 0..=12 {
                        let a = std::f32::consts::PI + i as f32 * std::f32::consts::PI / 12.0;
                        arc.push(pt(cx + a.cos() * rad, cy + a.sin() * rad));
                    }
                    paint_rounded_polyline(painter, &arc, fine);
                }
            };
            // Back centered wave crest.
            draw_wave_fan(0.0, 0.08, &[0.62, 0.36]);
            // Front left & right wave crests.
            draw_wave_fan(-0.46, 0.66, &[0.46, 0.24]);
            draw_wave_fan(0.46, 0.66, &[0.46, 0.24]);
            // Clean base horizon line.
            paint_rounded_segment(painter, pt(-0.92, 0.66), pt(0.92, 0.66), stroke);
        }
        CategoryIcon::Fuji => {
            // Ukiyo-e Mount Fuji silhouette + 3-peak snow cap + rising sun behind peak.
            let mut pts = Vec::with_capacity(22);
            let bl = pt(-0.92, 0.70);
            let tl = pt(-0.24, -0.44);
            let tr = pt(0.24, -0.44);
            let br = pt(0.92, 0.70);
            for i in 0..=8 {
                pts.push(quad_bezier(bl, pt(-0.44, 0.34), tl, i as f32 / 8.0));
            }
            pts.push(tr);
            for i in 1..=8 {
                pts.push(quad_bezier(tr, pt(0.44, 0.34), br, i as f32 / 8.0));
            }
            paint_closed_outline(painter, &pts, stroke);
            // Iconic 3-peak snow cap line across the summit.
            let snow = [
                pt(-0.36, -0.08),
                pt(-0.16, 0.08),
                pt(0.0, -0.08),
                pt(0.16, 0.08),
                pt(0.36, -0.08),
            ];
            paint_rounded_polyline(painter, &snow, fine);
            // Rising sun circle above the shoulder.
            painter.circle_stroke(pt(0.46, -0.66), r * 0.22, fine);
        }
        CategoryIcon::Chochin => {
            // Traditional Japanese paper lantern (Chōchin): hanging loop + caps + ribbed body + tassel.
            let top_cap = egui::Rect::from_min_max(pt(-0.30, -0.72), pt(0.30, -0.54));
            let bot_cap = egui::Rect::from_min_max(pt(-0.28, 0.48), pt(0.28, 0.64));
            painter.rect_stroke(top_cap, 1.5, stroke, egui::StrokeKind::Middle);
            painter.rect_stroke(bot_cap, 1.5, stroke, egui::StrokeKind::Middle);
            // Top hanging handle & bottom tassel.
            paint_rounded_segment(painter, pt(0.0, -0.92), pt(0.0, -0.72), fine);
            paint_rounded_segment(painter, pt(0.0, 0.64), pt(0.0, 0.90), fine);
            // Curved lantern sides.
            let mut left_side = Vec::with_capacity(9);
            let mut right_side = Vec::with_capacity(9);
            for i in 0..=8 {
                let t = i as f32 / 8.0;
                left_side.push(quad_bezier(
                    pt(-0.30, -0.54),
                    pt(-0.84, -0.03),
                    pt(-0.28, 0.48),
                    t,
                ));
                right_side.push(quad_bezier(
                    pt(0.30, -0.54),
                    pt(0.84, -0.03),
                    pt(0.28, 0.48),
                    t,
                ));
            }
            paint_rounded_polyline(painter, &left_side, stroke);
            paint_rounded_polyline(painter, &right_side, stroke);
            // Two horizontal bamboo ribs across the lantern belly.
            for &ry in &[-0.22_f32, 0.16_f32] {
                let mut rib = Vec::with_capacity(7);
                for i in 0..=6 {
                    let t = i as f32 / 6.0;
                    rib.push(quad_bezier(
                        pt(-0.56, ry),
                        pt(0.0, ry + 0.10),
                        pt(0.56, ry),
                        t,
                    ));
                }
                paint_rounded_polyline(painter, &rib, fine);
            }
        }
        CategoryIcon::Katana => {
            // Sleek curved Japanese Katana sword with oval tsuba (handguard) and wrapped hilt.
            let mut blade = Vec::with_capacity(11);
            for i in 0..=10 {
                let t = i as f32 / 10.0;
                blade.push(quad_bezier(
                    pt(-0.24, 0.24),
                    pt(0.36, -0.14),
                    pt(0.86, -0.84),
                    t,
                ));
            }
            paint_rounded_polyline(painter, &blade, stroke);
            // Subtle back-edge (mune) near the tip for unmistakable sword silhouette.
            let mut edge = Vec::with_capacity(7);
            for i in 0..=6 {
                let t = i as f32 / 6.0;
                edge.push(quad_bezier(
                    pt(-0.10, 0.36),
                    pt(0.46, -0.02),
                    pt(0.86, -0.84),
                    t,
                ));
            }
            paint_rounded_polyline(painter, &edge, fine);
            // Tsuba (handguard) perpendicular to the hilt.
            paint_rounded_segment(painter, pt(-0.46, 0.04), pt(0.06, 0.54), stroke);
            // Tsuka (wrapped hilt) + pommel (kashira).
            paint_rounded_segment(painter, pt(-0.24, 0.32), pt(-0.78, 0.84), stroke);
            paint_rounded_segment(painter, pt(-0.86, 0.76), pt(-0.70, 0.92), fine);
        }
        CategoryIcon::Onigiri => {
            // Traditional rounded Onigiri (rice ball) + crisp nori wrap + sesame dots.
            let mut pts = Vec::with_capacity(21);
            let v_top_l = pt(-0.22, -0.66);
            let v_top_r = pt(0.22, -0.66);
            let v_br_u = pt(0.78, 0.34);
            let v_br_l = pt(0.54, 0.74);
            let v_bl_r = pt(-0.54, 0.74);
            let v_bl_u = pt(-0.78, 0.34);
            for i in 0..=6 {
                pts.push(quad_bezier(
                    v_top_l,
                    pt(0.0, -0.94),
                    v_top_r,
                    i as f32 / 6.0,
                ));
            }
            for i in 1..=6 {
                pts.push(quad_bezier(v_br_u, pt(0.92, 0.74), v_br_l, i as f32 / 6.0));
            }
            for i in 1..=6 {
                pts.push(quad_bezier(v_bl_r, pt(-0.92, 0.74), v_bl_u, i as f32 / 6.0));
            }
            paint_closed_outline(painter, &pts, stroke);
            // Nori seaweed wrapper at bottom center.
            let nori = [
                pt(-0.30, 0.74),
                pt(-0.30, 0.26),
                pt(0.30, 0.26),
                pt(0.30, 0.74),
            ];
            paint_rounded_polyline(painter, &nori, fine);
            // Tiny sesame accents on the rice.
            painter.circle_filled(pt(-0.14, -0.18), r * 0.06, color);
            painter.circle_filled(pt(0.16, -0.06), r * 0.06, color);
        }
        CategoryIcon::OrigamiTsuru => {
            // Iconic Japanese Origami Paper Crane (Orizuru) in crisp geometric folds.
            // Central folded body triangle.
            let body = [pt(-0.34, 0.22), pt(0.34, 0.22), pt(0.0, 0.62)];
            paint_closed_outline(painter, &body, stroke);
            // Left soaring wing.
            let left_wing = [pt(-0.34, 0.22), pt(-0.88, -0.44), pt(0.0, 0.02)];
            paint_rounded_polyline(painter, &left_wing, stroke);
            // Right soaring wing.
            let right_wing = [pt(0.0, 0.02), pt(0.88, -0.52), pt(0.34, 0.22)];
            paint_rounded_polyline(painter, &right_wing, stroke);
            // Neck + folded head & beak (left side).
            let neck_head = [pt(-0.34, 0.22), pt(-0.58, -0.56), pt(-0.84, -0.38)];
            paint_rounded_polyline(painter, &neck_head, fine);
            // Upturned tail (right side).
            paint_rounded_segment(painter, pt(0.34, 0.22), pt(0.76, -0.84), fine);
        }
        CategoryIcon::Tomoe => {
            // Traditional Japanese Mitsudomoe / Kamon swirl crest (outer ring + 3 comma spirals).
            painter.circle_stroke(center, r * 0.88, stroke);
            for k in 0..3 {
                let a0 = -std::f32::consts::FRAC_PI_2 + k as f32 * (std::f32::consts::TAU / 3.0);
                // Comma head circle.
                let head = pt(a0.cos() * 0.42, a0.sin() * 0.42);
                painter.circle_stroke(head, r * 0.17, fine);
                // Sweeping tail curving clockwise along the inner ring.
                let a1 = a0 + 0.65;
                let a2 = a0 + 1.45;
                let mut tail = Vec::with_capacity(8);
                for i in 0..=7 {
                    let t = i as f32 / 7.0;
                    tail.push(quad_bezier(
                        pt((a0 + 0.24).cos() * 0.56, (a0 + 0.24).sin() * 0.56),
                        pt(a1.cos() * 0.72, a1.sin() * 0.72),
                        pt(a2.cos() * 0.54, a2.sin() * 0.54),
                        t,
                    ));
                }
                paint_rounded_polyline(painter, &tail, fine);
            }
        }
        CategoryIcon::Daruma => {
            // Iconic Japanese Daruma doll: round tumbler body + face window + fierce brows/eyes.
            let mut body = Vec::with_capacity(28);
            for i in 0..28 {
                let a = i as f32 * std::f32::consts::TAU / 28.0;
                // Slightly wider bottom tumbler silhouette.
                let rx = 0.82 + 0.06 * a.sin().max(0.0);
                let ry = 0.88;
                body.push(pt(a.cos() * rx, a.sin() * ry));
            }
            paint_closed_outline(painter, &body, stroke);
            // Recessed face window arch.
            let mut face = Vec::with_capacity(13);
            for i in 0..=12 {
                let a = std::f32::consts::PI + i as f32 * std::f32::consts::PI / 12.0;
                face.push(pt(a.cos() * 0.50, -0.02 + a.sin() * 0.44));
            }
            face.push(pt(-0.50, -0.02));
            paint_closed_outline(painter, &face, fine);
            // Fierce angled eyebrows + round eyes.
            paint_rounded_segment(painter, pt(-0.34, -0.30), pt(-0.08, -0.22), fine);
            paint_rounded_segment(painter, pt(0.34, -0.30), pt(0.08, -0.22), fine);
            painter.circle_stroke(pt(-0.20, -0.10), r * 0.09, fine);
            painter.circle_stroke(pt(0.20, -0.10), r * 0.09, fine);
            // Traditional belly stripe.
            paint_rounded_segment(painter, pt(-0.44, 0.44), pt(0.44, 0.44), fine);
        }
        CategoryIcon::Torii => {
            // Traditional Shinto Torii gate: upturned kasagi top beam + nuki crossbar + pillars + center tablet.
            // Curved kasagi top beam (upper + lower edge with upturned tips).
            let mut kasagi_top = Vec::with_capacity(13);
            let mut kasagi_bot = Vec::with_capacity(13);
            for i in 0..=12 {
                let t = i as f32 / 12.0;
                kasagi_top.push(quad_bezier(
                    pt(-0.92, -0.84),
                    pt(0.0, -0.58),
                    pt(0.92, -0.84),
                    t,
                ));
                kasagi_bot.push(quad_bezier(
                    pt(-0.82, -0.60),
                    pt(0.0, -0.40),
                    pt(0.82, -0.60),
                    t,
                ));
            }
            let mut kasagi = Vec::with_capacity(26);
            kasagi.extend_from_slice(&kasagi_top);
            for i in (0..=12).rev() {
                kasagi.push(kasagi_bot[i]);
            }
            paint_closed_outline(painter, &kasagi, stroke);
            // Lower nuki tie-beam.
            paint_rounded_segment(painter, pt(-0.74, -0.18), pt(0.74, -0.18), stroke);
            // Two slight-batter vertical pillars.
            paint_rounded_segment(painter, pt(-0.42, -0.46), pt(-0.48, 0.86), stroke);
            paint_rounded_segment(painter, pt(0.42, -0.46), pt(0.48, 0.86), stroke);
            // Center tablet (gakuzuka) between kasagi and nuki.
            paint_rounded_segment(painter, pt(0.0, -0.48), pt(0.0, -0.18), fine);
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
/// - Pure crisp outline-only Japanese motif (no fill, no background glow).
/// - In normal categories, revealed smoothly on row hover in white (or dark text on light themes),
///   switching cleanly to the theme accent color when hovered or favorited.
/// - In `Favorites` (`always_visible == true`), always shown in the theme accent color.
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
        let painter = ui.painter();

        if response.has_focus() {
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(7),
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
        let base_color = if is_favorite || icon_hovered || pressed {
            accent
        } else if ui.visuals().dark_mode {
            egui::Color32::WHITE
        } else {
            ui.visuals().text_color()
        };
        paint_category_icon(
            painter,
            icon,
            rect.center(),
            8.4 * scale,
            base_color.gamma_multiply(visibility),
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

/// Floating per-row favorite icon tab rendered directly beside the hovered
/// effect row so normal categories never reserve an empty black side column.
#[allow(clippy::too_many_arguments)]
fn favorite_icon_hover_popout(
    ui: &mut egui::Ui,
    row_id: egui::Id,
    icon: CategoryIcon,
    is_favorite: bool,
    effect_rect: egui::Rect,
    anchor_right_x: f32,
    effect_hovered: bool,
    accent: egui::Color32,
    label: &str,
    out_popout_rect: &mut Option<egui::Rect>,
) -> bool {
    let tab_w = 32.0;
    let tab_h = effect_rect.height().max(26.0);
    let screen = ui.ctx().screen_rect();
    let tab_x = if anchor_right_x + 2.0 + tab_w <= screen.max.x {
        anchor_right_x + 2.0
    } else {
        (effect_rect.min.x - 2.0 - tab_w).max(screen.min.x)
    };
    let tab_rect = egui::Rect::from_min_size(
        egui::pos2(tab_x, effect_rect.min.y),
        egui::vec2(tab_w, tab_h),
    );
    // Bridge between the effect button and the popout tab so moving the pointer
    // horizontally onto the like icon never drops hover.
    let hover_bridge = effect_rect.union(tab_rect).expand2(egui::vec2(2.0, 0.0));
    let pointer_in_row = ui
        .ctx()
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|pos| hover_bridge.contains(pos));
    let show_icon = effect_hovered || pointer_in_row;
    let visibility =
        ui.ctx()
            .animate_bool_with_time(row_id.with("fav_icon_reveal"), show_icon, 0.10);

    if visibility <= 0.01 {
        return false;
    }

    let bg = ui.visuals().window_fill().gamma_multiply(visibility);
    let mut clicked = false;
    let area_resp = egui::Area::new(row_id.with("fav_popout"))
        .order(egui::Order::Foreground)
        .movable(false)
        .interactable(true)
        .sense(egui::Sense::hover())
        .fixed_pos(tab_rect.min)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(bg)
                .corner_radius(egui::CornerRadius::same(7))
                .shadow(egui::epaint::Shadow {
                    offset: [2, 2],
                    blur: 6,
                    spread: 0,
                    color: egui::Color32::from_black_alpha((70.0 * visibility).round() as u8),
                })
                .show(ui, |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(tab_w, tab_h), egui::Sense::click());
                    let icon_hovered = response.hovered() || response.highlighted();
                    let pressed = response.is_pointer_button_down_on();
                    let scale = if pressed {
                        0.92
                    } else if icon_hovered {
                        1.08
                    } else {
                        1.0
                    };
                    let base_color = if is_favorite || icon_hovered || pressed {
                        accent
                    } else if ui.visuals().dark_mode {
                        egui::Color32::WHITE
                    } else {
                        ui.visuals().text_color()
                    };
                    paint_category_icon(
                        ui.painter(),
                        icon,
                        rect.center(),
                        8.4 * scale,
                        base_color.gamma_multiply(visibility),
                    );
                    let clean_name = clean_effect_name(label);
                    let tooltip = if is_favorite {
                        format!("Remove {clean_name} from Favorites")
                    } else {
                        format!("Add {clean_name} to Favorites")
                    };
                    if response.on_hover_text(tooltip).clicked() {
                        clicked = true;
                    }
                });
        });
    let combined = area_resp.response.rect.union(tab_rect);
    *out_popout_rect = Some(match *out_popout_rect {
        Some(existing) => existing.union(combined),
        None => combined,
    });
    clicked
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
        let non_spec_tools = EffectMenuId::ALL
            .iter()
            .filter(|id| {
                id.category() == EffectCategory::Ai
                    || matches!(id, EffectMenuId::GlitchSweep | EffectMenuId::GlitchChains)
            })
            .count();
        assert_eq!(seen.len() + non_spec_tools, EffectMenuId::ALL.len());
        for id in EffectMenuId::ALL {
            if id.category() != EffectCategory::Ai
                && !matches!(id, EffectMenuId::GlitchSweep | EffectMenuId::GlitchChains)
            {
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
        // Close the open dialog before invoking the next effect.
        app.show_blur_dialog = false;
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
    fn invoke_effect_menu_blocks_second_dialog_while_one_is_open() {
        let mut app = EditorApp::test_new(vpaint_core::Document::new(4, 4));
        app.invoke_effect_menu(EffectMenuId::Blur);
        assert!(app.show_blur_dialog);
        assert!(app.any_effect_or_ai_dialog_open());

        // Attempting to open another effect while Blur is open must be blocked.
        app.invoke_effect_menu(EffectMenuId::Sharpen);
        assert!(app.show_blur_dialog);
        assert!(!app.show_sharpen_dialog);
        assert_eq!(app.recent_effects, vec![EffectMenuId::Blur]);

        // Also blocked while an AI effect dialog is open.
        app.show_blur_dialog = false;
        app.invoke_effect_menu(EffectMenuId::AiDenoise);
        assert!(app.show_ai_denoise_dialog);
        app.invoke_effect_menu(EffectMenuId::Blur);
        assert!(!app.show_blur_dialog);
    }

    #[test]
    fn save_dialog_prompts_overwrite_for_existing_file_and_handles_confirm_cancel() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_overwrite_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("existing.png");
        let sentinel = b"original-sentinel-bytes";
        std::fs::write(&path, sentinel).unwrap();

        let mut app = EditorApp::test_new(vpaint_core::Document::new(4, 4));
        app.path_input = path.display().to_string();
        app.perform_dialog(crate::app::FileDialog::SaveAs);

        // Existing file must NOT be overwritten yet; confirmation dialog must be pending.
        assert_eq!(
            app.pending_overwrite,
            Some((crate::app::FileDialog::SaveAs, path.clone()))
        );
        assert_eq!(std::fs::read(&path).unwrap(), sentinel);

        // Cancelling re-opens SaveAs with path_input preserved and leaves file untouched.
        app.cancel_overwrite();
        assert!(app.pending_overwrite.is_none());
        assert_eq!(app.dialog, Some(crate::app::FileDialog::SaveAs));
        assert_eq!(app.path_input, path.display().to_string());
        assert_eq!(std::fs::read(&path).unwrap(), sentinel);

        // Re-submitting and confirming actually overwrites the file with valid PNG data.
        app.perform_dialog(crate::app::FileDialog::SaveAs);
        assert!(app.pending_overwrite.is_some());
        app.confirm_overwrite();
        assert!(app.pending_overwrite.is_none());
        assert!(app.error.is_none(), "unexpected error: {:?}", app.error);
        let written = std::fs::read(&path).unwrap();
        assert_ne!(written, sentinel);
        assert!(written.starts_with(b"\x89PNG\r\n\x1a\n"));

        let _ = std::fs::remove_dir_all(&dir);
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
            EffectMenuId::RiemersmaDither,
            EffectMenuId::ClusteredDot,
            EffectMenuId::LineModDither,
            EffectMenuId::GlitchDither,
            EffectMenuId::ErrorDiffuseDither,
        ] {
            assert_eq!(id.category(), EffectCategory::Dither);
        }
        for id in [
            EffectMenuId::Cyberpsychosis,
            EffectMenuId::Databend,
            EffectMenuId::JpegCrush,
            EffectMenuId::Datamosh,
            EffectMenuId::SlitScan,
            EffectMenuId::CrtPhosphor,
            EffectMenuId::InterlaceTear,
            EffectMenuId::NtscPhase,
        ] {
            assert_eq!(id.category(), EffectCategory::Glitch);
        }
        for id in [
            EffectMenuId::DomainWarp,
            EffectMenuId::ShatterGlass,
            EffectMenuId::PixelMelt,
            EffectMenuId::Droste,
            EffectMenuId::RollingShutter,
        ] {
            assert_eq!(id.category(), EffectCategory::Distort);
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
                        8.4,
                        egui::Color32::WHITE,
                    );
                    paint_category_icon(
                        painter,
                        icon,
                        egui::pos2(60.0, y),
                        8.4,
                        egui::Color32::from_rgb(0xe7, 0xa3, 0xb4),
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

    fn find_text_center_in_shape(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == needle => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(shapes) => shapes
                .iter()
                .find_map(|s| find_text_center_in_shape(s, needle)),
            _ => None,
        }
    }

    fn find_text_center(shapes: &[egui::epaint::ClippedShape], needle: &str) -> Option<egui::Pos2> {
        shapes
            .iter()
            .find_map(|clipped| find_text_center_in_shape(&clipped.shape, needle))
    }

    #[test]
    fn clicking_hover_favorite_popout_toggles_favorite_and_keeps_menu_open() {
        let mut doc = vpaint_core::Document::new(64, 64);
        doc.active_layer_mut()
            .surface
            .fill(vpaint_core::Rgba8::WHITE);
        let original_pixels = doc.active_layer().surface.pixels().to_vec();

        let mut app = EditorApp::test_new(doc);
        app.tool = vpaint_core::Tool::Brush;
        app.color = vpaint_core::Rgba8::RED;
        app.brush.radius = 6.0;
        app.fit_pending = false;
        app.fit_retry_frames = 0;

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let mut time = 0.0_f64;

        let run_frame =
            |app: &mut EditorApp, ctx: &egui::Context, time: &mut f64, events: Vec<egui::Event>| {
                *time += 0.2;
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(*time),
                    events,
                    ..Default::default()
                };
                ctx.run(raw, |ctx| {
                    app.menu_bar(ctx);
                    app.canvas(ctx);
                })
            };

        // 1. Initial frame to locate the "Effects" menu button.
        let out = run_frame(&mut app, &ctx, &mut time, vec![]);
        let effects_btn =
            find_text_center(&out.shapes, "Effects").expect("Effects menu button present");

        // 2. Open the "Effects" menu (press + release + layout frame).
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![
                egui::Event::PointerMoved(effects_btn),
                egui::Event::PointerButton {
                    pos: effects_btn,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![egui::Event::PointerButton {
                pos: effects_btn,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let out = run_frame(&mut app, &ctx, &mut time, vec![]);

        // 3. Hover the Dither category button to open its submenu.
        let dither_cat = find_text_center(&out.shapes, EffectCategory::Dither.label())
            .expect("Dither category present");
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![egui::Event::PointerMoved(dither_cat)],
        );
        let _ = run_frame(&mut app, &ctx, &mut time, vec![]);
        let out = run_frame(&mut app, &ctx, &mut time, vec![]);

        // 4. Hover the Bayer effect row to reveal its floating favorite popout.
        let target = EffectMenuId::Bayer;
        let effect_pos =
            find_text_center(&out.shapes, target.label()).expect("Bayer effect row present");
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![egui::Event::PointerMoved(effect_pos)],
        );
        let _ = run_frame(&mut app, &ctx, &mut time, vec![]);
        let _ = run_frame(&mut app, &ctx, &mut time, vec![]);
        let pop_rect = app
            .fav_popout_rect
            .expect("floating favorite popout rect recorded on hover");
        let pop_center = pop_rect.center();

        // 5. Move onto the popout and click once to add Favorite.
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![egui::Event::PointerMoved(pop_center)],
        );
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![egui::Event::PointerButton {
                pos: pop_center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![egui::Event::PointerButton {
                pos: pop_center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        assert!(
            app.favorite_effects.contains(&target),
            "clicking hover favorite popout must add {target:?} to favorites"
        );
        assert!(
            app.fav_popout_rect.is_some(),
            "Effects menu and favorite popout must remain open after toggling favorite"
        );
        assert_eq!(
            app.doc.active_layer().surface.pixels(),
            original_pixels.as_slice(),
            "clicking favorite popout must not leak brush paint onto canvas"
        );

        // 6. Click a second time to remove Favorite.
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![egui::Event::PointerButton {
                pos: pop_center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let _ = run_frame(
            &mut app,
            &ctx,
            &mut time,
            vec![egui::Event::PointerButton {
                pos: pop_center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            !app.favorite_effects.contains(&target),
            "clicking hover favorite popout again must remove {target:?} from favorites"
        );
    }

    #[test]
    fn effects_menu_workchains_list_make_new_and_open_existing() {
        let mut app = EditorApp::test_new(vpaint_core::Document::new(8, 8));
        let ctx = egui::Context::default();

        // 1. Empty workchains menu renders cleanly with "Make new Workchain…" entry.
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.show_workchains_menu_contents(ui, true, false);
            });
        });

        // 2. Populated workchains (both folder subcategories and >16 unfiled) render cleanly.
        app.mcp_workchains.workflows = (0..22)
            .map(|i| vpaint_headless::Workflow {
                version: vpaint_headless::WORKFLOW_VERSION,
                id: format!("chain-{i}"),
                name: format!("Chain {i}"),
                description: format!("Desc {i}"),
                folder: match i {
                    0..=2 => Some("Glitch".to_owned()),
                    3..=4 => Some("Color".to_owned()),
                    _ => None,
                },
                effects: vec![serde_json::json!("invert")],
            })
            .collect();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.show_effects_menu(ui);
                app.show_workchains_menu_contents(ui, true, false);
            });
        });

        // 3. Opening an existing Workchain loads it (and its folder) into the builder.
        let wf = app.mcp_workchains.workflows[3].clone();
        app.open_workchain_in_builder(&wf);
        assert!(app.show_mcp_workchains_dialog);
        assert_eq!(app.mcp_workchains.selected_id.as_deref(), Some("chain-3"));
        assert_eq!(app.mcp_workchains.name, "Chain 3");
        assert_eq!(app.mcp_workchains.folder.as_deref(), Some("Color"));
        assert_eq!(app.mcp_workchains.steps.len(), 1);

        // 4. "Make new Workchain…" opens a fresh unsaved Workchain in the builder.
        app.open_new_workchain_builder();
        assert!(app.show_mcp_workchains_dialog);
        assert!(app.mcp_workchains.selected_id.is_none());
        assert!(app.mcp_workchains.folder.is_none());
        assert!(app.mcp_workchains.steps.is_empty());

        // 5. "Make new in <Folder>…" pre-assigns the target folder and filter.
        app.open_new_workchain_builder_in_folder(Some("Glitch".to_owned()));
        assert!(app.show_mcp_workchains_dialog);
        assert!(app.mcp_workchains.selected_id.is_none());
        assert_eq!(app.mcp_workchains.folder.as_deref(), Some("Glitch"));
    }
}
