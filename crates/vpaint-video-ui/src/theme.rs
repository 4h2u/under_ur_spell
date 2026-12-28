//! Dark charcoal + sakura-pink theme matching the `vulkan-paint` aesthetic.

use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

/// Deepest application background (`#141416`).
pub const BG_ROOT: Color32 = Color32::from_rgb(0x14, 0x14, 0x16);
/// Primary panel surface (`#19191c`).
pub const BG_PANEL: Color32 = Color32::from_rgb(0x19, 0x19, 0x1c);
/// Elevated header / control surface (`#1e1e22`).
pub const BG_HEADER: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x22);
/// Timeline track canvas background (`#141416`).
pub const BG_TIMELINE: Color32 = Color32::from_rgb(0x14, 0x14, 0x16);
/// Hairline border stroke (`#2d2d34`).
pub const BORDER: Color32 = Color32::from_rgb(0x2d, 0x2d, 0x34);
/// Primary foreground text (`#e6e6eb`).
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xe6, 0xe6, 0xeb);
/// Secondary / muted label text (`#8e8e98`).
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x8e, 0x8e, 0x98);
/// Sakura-pink primary accent (`#e88ca5`).
pub const ACCENT_PINK: Color32 = Color32::from_rgb(0xe8, 0x8c, 0xa5);
/// Translucent sakura-pink tint used for active row fills.
pub const ACCENT_PINK_SOFT: Color32 = Color32::from_rgba_premultiplied(31, 19, 22, 34);
/// Dark teal audio clip background (`#19332f`).
pub const AUDIO_BG: Color32 = Color32::from_rgb(0x19, 0x33, 0x2f);
/// Dark teal audio track border/tint (`#386b64`).
pub const AUDIO_TINT: Color32 = Color32::from_rgb(0x38, 0x6b, 0x64);
/// Audio waveform peak bar color (`#69c2b2`).
pub const AUDIO_WAVE: Color32 = Color32::from_rgb(0x69, 0xc2, 0xb2);
/// Playhead vertical line and handle color (`#eb5e5e`).
pub const PLAYHEAD_RED: Color32 = Color32::from_rgb(0xeb, 0x5e, 0x5e);
/// Default border around unselected video clips.
pub const CLIP_VIDEO_BORDER: Color32 = Color32::from_rgb(0x4b, 0x55, 0x68);
/// Default backing color for video clip strips.
pub const CLIP_VIDEO_BG: Color32 = Color32::from_rgb(0x1f, 0x26, 0x33);

const CJK_FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansJP-Regular.otf",
    "/usr/share/fonts/truetype/fonts-japanese-gothic.ttf",
];

/// Applies the dark charcoal + sakura-pink NLE theme and attempts to load a CJK fallback font.
pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_HEADER;
    visuals.extreme_bg_color = BG_ROOT;
    visuals.faint_bg_color = Color32::from_rgb(0x1d, 0x1d, 0x21);
    visuals.code_bg_color = BG_ROOT;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.slider_trailing_fill = true;

    visuals.selection.bg_fill = ACCENT_PINK;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x14, 0x14, 0x16));

    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(4);
    visuals.window_shadow = Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    visuals.menu_corner_radius = CornerRadius::same(3);

    let cr = CornerRadius::same(3);
    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = cr;

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x23, 0x23, 0x29);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x1e, 0x1e, 0x23);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = cr;

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x2b, 0x2b, 0x33);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x27, 0x27, 0x2f);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT_PINK);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = cr;

    visuals.widgets.active.bg_fill = Color32::from_rgb(0x34, 0x24, 0x2c);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0x34, 0x24, 0x2c);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_PINK);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = cr;

    visuals.widgets.open.bg_fill = Color32::from_rgb(0x28, 0x28, 0x30);
    visuals.widgets.open.weak_bg_fill = Color32::from_rgb(0x28, 0x28, 0x30);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = cr;

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(6.0, 3.0);
    style.spacing.window_margin = egui::Margin::same(6);
    style.spacing.slider_width = 110.0;
    ctx.set_style(style);

    install_cjk_fallback_font(ctx);
}

/// Best-effort loader for a system CJK sans-serif font so Japanese section headers render crisply.
/// Silently skips when absent (e.g., minimal CI or headless environments).
fn install_cjk_fallback_font(ctx: &egui::Context) {
    let Some(bytes) = CJK_FONT_CANDIDATES
        .iter()
        .find_map(|path| std::fs::read(path).ok())
    else {
        return;
    };

    let mut fonts = FontDefinitions::default();
    let font_key = "noto_cjk_fallback".to_owned();
    fonts.font_data.insert(
        font_key.clone(),
        std::sync::Arc::new(FontData::from_owned(bytes)),
    );

    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
        list.push(font_key.clone());
    }
    if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
        list.push(font_key);
    }
    ctx.set_fonts(fonts);
}
