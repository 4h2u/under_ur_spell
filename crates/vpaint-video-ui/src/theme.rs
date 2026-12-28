//! Complete `vpaint` dark charcoal + sakura-pink design system.
//!
//! Embeds the exact `Lato` / `Shippori Mincho` / `DejaVu Sans` fonts from `assets/`
//! and ports `CornerButton`, `UnderlineSelect`, `flat_widget`, `jp_heading`, and
//! `tool_group_heading` from `vpaint-app/src/theme.rs`.

use egui::epaint::Shadow;
use egui::{
    Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Rect, Sense,
    Stroke, StrokeKind, TextStyle, Visuals, WidgetText,
};

// ------------------------------------------------------------------ Palette

/// Darkest toolbar/chrome surface (`#0e0e0e`), matching `vpaint`.
pub const BG_TOOLBAR: Color32 = Color32::from_gray(14);
/// Field / canvas backdrop surface (`#121212`), matching `vpaint`.
pub const BG_FIELD: Color32 = Color32::from_gray(18);
/// Deepest application background (`#121212`), matching `vpaint`.
pub const BG_ROOT: Color32 = Color32::from_gray(18);
/// Primary panel surface (`#1a1a1a`), matching `vpaint`.
pub const BG_PANEL: Color32 = Color32::from_gray(26);
/// Panel header surface (`#1a1a1a`), flat with `BG_PANEL` like `vpaint`.
pub const BG_HEADER: Color32 = Color32::from_gray(26);
/// Elevated track / control chip surface (`#282828`), matching `vpaint`.
pub const BG_TRACK: Color32 = Color32::from_gray(40);
/// Timeline track canvas background (`#121212`).
pub const BG_TIMELINE: Color32 = Color32::from_gray(18);
/// Soft sakura highlight (`#f6c1cf`), matching `vpaint`.
pub const SAKURA: Color32 = Color32::from_rgb(0xf6, 0xc1, 0xcf);
/// Hairline border stroke (`#2d2d34`) kept for subtle canvas dividers.
pub const BORDER: Color32 = Color32::from_rgb(0x2d, 0x2d, 0x34);
/// Primary foreground text (pure white, matching `vpaint` dark theme).
pub const TEXT_PRIMARY: Color32 = Color32::WHITE;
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

// ----------------------------------------------------------- Embedded Fonts

const LATO_REGULAR: &[u8] = include_bytes!("../../../assets/Lato-Regular.ttf");
const LATO_LIGHT: &[u8] = include_bytes!("../../../assets/Lato-Light.ttf");
const SHIPPORI_MINCHO: &[u8] = include_bytes!("../../../assets/ShipporiMincho-Regular.ttf");
const DEJAVU_SANS: &[u8] = include_bytes!("../../../assets/DejaVuSans.ttf");
const DEJAVU_SANS_BOLD: &[u8] = include_bytes!("../../../assets/DejaVuSans-Bold.ttf");

/// Returns the active accent color from the current `Ui`'s visuals.
#[inline]
pub fn ui_accent(ui: &egui::Ui) -> Color32 {
    ui.visuals().selection.stroke.color
}

/// Builds a borderless flat widget visual matching `vpaint-app/src/theme.rs`.
pub fn flat_widget(fill: Color32, fg: Color32) -> egui::style::WidgetVisuals {
    egui::style::WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: Color32::TRANSPARENT,
        bg_stroke: Stroke::NONE,
        corner_radius: CornerRadius::same(5),
        fg_stroke: Stroke::new(1.0_f32, fg),
        expansion: 0.0,
    }
}

/// Borderless frame for dark toolbar chrome (`#0e0e0e`).
pub fn toolbar_frame(style: &egui::Style) -> egui::Frame {
    egui::Frame::side_top_panel(style)
        .fill(BG_TOOLBAR)
        .stroke(Stroke::NONE)
}

/// Borderless frame for primary panel surfaces (`#1a1a1a`).
pub fn surface_frame(style: &egui::Style) -> egui::Frame {
    egui::Frame::side_top_panel(style)
        .fill(BG_PANEL)
        .stroke(Stroke::NONE)
}

/// Applies the exact `vpaint` flat dark theme and registers the bundled fonts.
pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_PANEL;
    visuals.faint_bg_color = BG_PANEL;
    visuals.extreme_bg_color = BG_FIELD;
    visuals.code_bg_color = BG_FIELD;
    visuals.hyperlink_color = ACCENT_PINK;
    visuals.warn_fg_color = Color32::from_rgb(255, 196, 64);
    visuals.error_fg_color = Color32::from_rgb(255, 96, 96);
    visuals.slider_trailing_fill = true;

    visuals.window_stroke = Stroke::NONE;
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };

    visuals.selection.bg_fill = Color32::TRANSPARENT;
    visuals.selection.stroke = Stroke::new(2.0_f32, ACCENT_PINK);

    visuals.widgets.noninteractive = flat_widget(BG_PANEL, TEXT_PRIMARY);
    // `gray_out` mixes onto `weak_bg_fill`; matching text keeps weak text crisp white.
    visuals.widgets.noninteractive.weak_bg_fill = TEXT_PRIMARY;
    visuals.widgets.inactive = flat_widget(BG_TRACK, TEXT_PRIMARY);
    visuals.widgets.hovered = flat_widget(BG_TRACK, ACCENT_PINK);
    visuals.widgets.active = flat_widget(BG_TRACK, ACCENT_PINK);
    visuals.widgets.open = flat_widget(BG_TRACK, ACCENT_PINK);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style.spacing.window_margin = egui::Margin::same(10);
    style.spacing.slider_width = 110.0;
    ctx.set_style(style);

    install_ui_fonts(ctx);
}

/// Registers the bundled `vpaint` fonts once per context so Japanese kanji render crisply
/// with zero tofu on every platform.
pub fn install_ui_fonts(ctx: &egui::Context) {
    let id = egui::Id::new("vpaint_video_ui_font_installed");
    if ctx.data(|data| data.get_temp::<bool>(id)) == Some(true) {
        return;
    }

    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        ("lato-regular", LATO_REGULAR),
        ("lato-light", LATO_LIGHT),
        ("shippori-mincho", SHIPPORI_MINCHO),
        ("dejavu-sans", DEJAVU_SANS),
        ("dejavu-sans-bold", DEJAVU_SANS_BOLD),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), FontData::from_static(bytes).into());
    }

    let defaults = fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .clone();
    let mut proportional = vec![
        "lato-regular".to_owned(),
        "shippori-mincho".to_owned(),
        "dejavu-sans".to_owned(),
    ];
    for name in defaults {
        if !proportional.contains(&name) {
            proportional.push(name);
        }
    }
    fonts
        .families
        .insert(FontFamily::Proportional, proportional);

    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace)
        && !mono.iter().any(|name| name == "shippori-mincho")
    {
        mono.push("shippori-mincho".to_owned());
    }

    fonts.families.insert(
        FontFamily::Name("vpaint-bold".into()),
        vec![
            "dejavu-sans-bold".to_owned(),
            "dejavu-sans".to_owned(),
            "shippori-mincho".to_owned(),
        ],
    );

    ctx.set_fonts(fonts);
    ctx.data_mut(|data| data.insert_temp(id, true));
}

// ----------------------------------------------------------------- Headings

/// Editorial heading matching `vpaint`'s `jp_heading`: English title + Japanese
/// subtitle in sakura (`ACCENT_PINK`), underlined by a 1px sakura rule with a 2px 42px lead-in.
pub fn jp_heading(ui: &mut egui::Ui, en: &str, jp: &str) {
    let accent = ui_accent(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.label(egui::RichText::new(en).size(13.0).strong().color(accent));
        ui.label(egui::RichText::new(jp).size(11.5).color(accent));
    });
    let rect = ui.available_rect_before_wrap();
    let y = rect.top() + 1.0;
    let right = rect.right().max(rect.left());
    let painter = ui.painter();
    painter.hline(rect.left()..=right, y, Stroke::new(1.0_f32, accent));
    painter.hline(
        rect.left()..=(rect.left() + 42.0).min(right),
        y,
        Stroke::new(2.0_f32, accent),
    );
    ui.add_space(5.0);
}

/// Group subheading matching `vpaint`'s `tool_group_heading`.
/// English stays muted for calm hierarchy while Japanese is always sakura (`ACCENT_PINK`).
pub fn tool_group_heading(ui: &mut egui::Ui, en: &str, jp: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            egui::RichText::new(en)
                .size(10.5)
                .strong()
                .color(TEXT_MUTED),
        );
        ui.label(egui::RichText::new(jp).size(10.0).color(ACCENT_PINK));
    });
}

// ---------------------------------------------------------- Signature Chips

/// `(rest_fill, hover_fill, text_color)` for flat dark `vpaint` chips.
pub fn chip_colors(ui: &egui::Ui, selected: bool) -> (Color32, Color32, Color32) {
    let accent = ui_accent(ui);
    let base = if selected {
        Color32::from_white_alpha(22)
    } else {
        Color32::from_white_alpha(8)
    };
    let hover = ui.visuals().widgets.hovered.bg_fill;
    let normal_text = if selected {
        accent
    } else {
        ui.visuals().text_color()
    };
    (base, hover, normal_text)
}

/// Gives an egui menu or submenu button the same rounded borderless chip look as [`CornerButton`].
pub fn style_menu_submenu_button(ui: &mut egui::Ui) {
    let (base, hover, normal_text) = chip_colors(ui, false);
    let accent = ui_accent(ui);
    let style = ui.style_mut();
    style.spacing.button_padding = egui::vec2(9.0, 4.0);
    style.spacing.interact_size.y = 24.0;
    style.visuals.button_frame = true;
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(7);
        widget.bg_stroke = Stroke::NONE;
        widget.expansion = 0.0;
    }
    style.visuals.widgets.inactive.weak_bg_fill = base;
    style.visuals.widgets.inactive.fg_stroke.color = normal_text;
    style.visuals.widgets.hovered.weak_bg_fill = hover;
    style.visuals.widgets.hovered.fg_stroke.color = accent;
    style.visuals.widgets.open.weak_bg_fill = base;
    style.visuals.widgets.open.fg_stroke.color = accent;
    style.visuals.widgets.active.weak_bg_fill = accent;
    style.visuals.widgets.active.fg_stroke.color = BG_TOOLBAR;
}

/// Standard `vpaint` rounded borderless chip button with animated sakura hover sweep.
pub fn button(ui: &mut egui::Ui, text: impl Into<WidgetText>) -> egui::Response {
    ui.add(CornerButton::new(text))
}

/// Compact `vpaint` chip button (`CornerRadius::same(5)`).
pub fn small_button(ui: &mut egui::Ui, text: impl Into<WidgetText>) -> egui::Response {
    ui.add(CornerButton::new(text).small())
}

/// Compact `vpaint` chip button whose label never wraps.
pub fn small_button_no_wrap(ui: &mut egui::Ui, text: impl Into<WidgetText>) -> egui::Response {
    ui.add(CornerButton::new(text).small().no_wrap())
}

/// Selection pill/chip matching `vpaint`'s `UnderlineSelect`.
pub fn selectable(
    ui: &mut egui::Ui,
    selected: bool,
    text: impl Into<WidgetText>,
) -> egui::Response {
    ui.add(UnderlineSelect::new(selected, text))
}

/// Selection pill/chip bound to a mutable value.
pub fn selectable_value<Value: PartialEq>(
    ui: &mut egui::Ui,
    current: &mut Value,
    value: Value,
    text: impl Into<WidgetText>,
) -> egui::Response {
    let selected = *current == value;
    let response = selectable(ui, selected, text);
    if response.clicked() && ui.is_enabled() {
        *current = value;
    }
    response
}

/// Modern borderless chip button matching `vpaint-app/src/theme.rs`:
/// soft white-alpha resting fill, animated left-to-right sakura hover sweep,
/// solid sakura fill when pressed, and a focus ring.
pub struct CornerButton {
    text: WidgetText,
    small: bool,
    icon: bool,
    no_wrap: bool,
    min_width: f32,
}

impl CornerButton {
    pub fn new(text: impl Into<WidgetText>) -> Self {
        Self {
            text: text.into(),
            small: false,
            icon: false,
            no_wrap: false,
            min_width: 0.0,
        }
    }

    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub fn icon(mut self) -> Self {
        self.icon = true;
        self.small = true;
        self
    }

    pub fn no_wrap(mut self) -> Self {
        self.no_wrap = true;
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }
}

impl egui::Widget for CornerButton {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let padding = if self.icon {
            egui::vec2(4.0, 1.0)
        } else if self.small {
            egui::vec2(8.0, 2.0)
        } else {
            egui::vec2(11.0, 5.0)
        };
        let wrap = if self.no_wrap {
            f32::INFINITY
        } else {
            (ui.available_width() - padding.x * 2.0).max(0.0)
        };
        let style = if self.small {
            TextStyle::Small
        } else {
            TextStyle::Button
        };
        let galley = self.text.into_galley(ui, None, wrap, style);
        let mut size = galley.size() + padding * 2.0;
        size.x = size.x.max(self.min_width);
        size.y = size.y.max(if self.small { 22.0 } else { 27.0 });
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        if ui.is_rect_visible(rect) {
            let hovered = ui.is_enabled() && (response.hovered() || response.highlighted());
            let pressed = ui.is_enabled() && response.is_pointer_button_down_on();
            let (base, _hover, _text_color) = chip_colors(ui, false);
            let accent = ui_accent(ui);
            let radius = CornerRadius::same(if self.small { 5 } else { 7 });
            let stroke = if response.has_focus() {
                Stroke::new(1.5_f32, accent)
            } else {
                Stroke::NONE
            };
            let painter = ui.painter();
            if pressed {
                painter.rect(rect, radius, accent, stroke, StrokeKind::Inside);
            } else {
                painter.rect(rect, radius, base, stroke, StrokeKind::Inside);
                let progress = ui.ctx().animate_bool_with_time_and_easing(
                    response.id.with("vpaint_video_hover_fill"),
                    hovered,
                    0.16,
                    egui::emath::easing::cubic_out,
                );
                if progress > 0.0 {
                    let filled = Rect::from_min_max(
                        rect.min,
                        egui::pos2(rect.min.x + rect.width() * progress, rect.max.y),
                    );
                    let clip = painter.with_clip_rect(filled);
                    clip.rect(rect, radius, accent, Stroke::NONE, StrokeKind::Inside);
                }
            }
            let color = if ui.is_enabled() {
                ui.visuals().text_color()
            } else {
                ui.visuals().text_color().gamma_multiply(0.45)
            };
            let align = if self.min_width > 0.0 {
                Align2::CENTER_CENTER
            } else {
                Align2::LEFT_CENTER
            };
            let pos = align
                .align_size_within_rect(galley.size(), rect.shrink2(padding))
                .min;
            painter.galley(pos, galley, color);
        }
        response
    }
}

/// Selection pill/chip matching `vpaint-app/src/theme.rs`'s `UnderlineSelect`.
pub struct UnderlineSelect {
    selected: bool,
    text: WidgetText,
    min_width: f32,
}

impl UnderlineSelect {
    pub fn new(selected: bool, text: impl Into<WidgetText>) -> Self {
        Self {
            selected,
            text: text.into(),
            min_width: 0.0,
        }
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }
}

impl egui::Widget for UnderlineSelect {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let padding = egui::vec2(10.0, 4.0);
        let wrap = (ui.available_width() - padding.x * 2.0).max(0.0);
        let galley = self.text.into_galley(ui, None, wrap, TextStyle::Button);
        let mut size = galley.size() + padding * 2.0;
        size.x = size.x.max(self.min_width);
        size.y = size.y.max(24.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        if ui.is_rect_visible(rect) {
            let hovered = ui.is_enabled() && (response.hovered() || response.highlighted());
            let (fill, _hover, text_color) = chip_colors(ui, self.selected);
            let accent = ui_accent(ui);
            let radius = CornerRadius::same(7);
            let stroke = if response.has_focus() {
                Stroke::new(1.5_f32, accent)
            } else {
                Stroke::NONE
            };
            let painter = ui.painter();
            painter.rect(rect, radius, fill, stroke, StrokeKind::Inside);
            let progress = ui.ctx().animate_bool_with_time_and_easing(
                response.id.with("vpaint_video_select_hover"),
                hovered && !self.selected,
                0.14,
                egui::emath::easing::cubic_out,
            );
            if progress > 0.0 {
                let hover_tint = Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    (28.0 * progress) as u8,
                );
                painter.rect_filled(rect, radius, hover_tint);
            }
            let color = if ui.is_enabled() {
                text_color
            } else {
                ui.visuals().text_color().gamma_multiply(0.45)
            };
            let pos = Align2::LEFT_CENTER
                .align_size_within_rect(galley.size(), rect.shrink2(padding))
                .min;
            painter.galley(pos, galley, color);
        }
        response
    }
}

/// Convenience bold font id backed by the embedded `DejaVuSans-Bold` face.
#[inline]
pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("vpaint-bold".into()))
}
