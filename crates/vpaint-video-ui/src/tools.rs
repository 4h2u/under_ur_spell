//! Left vertical tool rail with uniform Japanese + English NLE categories and non-duplicated tools.

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, vec2};

use crate::theme::{
    accent_color, active_theme, jp_heading, muted_text_color, text_color, tool_group_heading,
    toolbar_fill,
};

/// Top-level tool section header in the left tool rail.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ToolSection {
    Edit,
    Tracks,
    Effects,
    Navigate,
    Audio,
    View,
}

impl ToolSection {
    /// Ordered list of all tool sections.
    pub const ALL: [Self; 6] = [
        Self::Edit,
        Self::Tracks,
        Self::Effects,
        Self::Navigate,
        Self::Audio,
        Self::View,
    ];

    /// English section header label.
    #[inline]
    pub const fn en(self) -> &'static str {
        match self {
            Self::Edit => "EDIT",
            Self::Tracks => "TRACKS",
            Self::Effects => "EFFECTS",
            Self::Navigate => "NAVIGATE",
            Self::Audio => "AUDIO",
            Self::View => "VIEW",
        }
    }

    /// Japanese section header label.
    #[inline]
    pub const fn jp(self) -> &'static str {
        match self {
            Self::Edit => "編集",
            Self::Tracks => "トラック",
            Self::Effects => "エフェクト",
            Self::Navigate => "移動",
            Self::Audio => "オーディオ",
            Self::View => "表示",
        }
    }

    /// Uniform English + Japanese section header label.
    #[inline]
    pub const fn header(self) -> &'static str {
        match self {
            Self::Edit => "EDIT 編集",
            Self::Tracks => "TRACKS トラック",
            Self::Effects => "EFFECTS エフェクト",
            Self::Navigate => "NAVIGATE 移動",
            Self::Audio => "AUDIO オーディオ",
            Self::View => "VIEW 表示",
        }
    }
}

/// Non-duplicated editing, navigation, audio, and view tools.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum VideoTool {
    // EDIT 編集
    #[default]
    Select,
    Razor,
    Ripple,
    Slip,
    Rolling,
    Pen,
    // TRACKS トラック
    TrackSelect,
    MultiCut,
    TimeStretch,
    // EFFECTS エフェクト
    Transition,
    TextTitle,
    Keyframe,
    Transform,
    Crop,
    Mask,
    // NAVIGATE 移動
    Zoom,
    Hand,
    InOutPoints,
    // AUDIO オーディオ
    AudioGain,
    Fade,
    Voiceover,
    AudioLevel,
    // VIEW 表示
    ZoomLevel,
    PlaybackQuality,
}

impl VideoTool {
    /// Complete ordered list of every unique tool variant.
    pub const ALL: [Self; 24] = [
        Self::Select,
        Self::Razor,
        Self::Ripple,
        Self::Slip,
        Self::Rolling,
        Self::Pen,
        Self::TrackSelect,
        Self::MultiCut,
        Self::TimeStretch,
        Self::Transition,
        Self::TextTitle,
        Self::Keyframe,
        Self::Transform,
        Self::Crop,
        Self::Mask,
        Self::Zoom,
        Self::Hand,
        Self::InOutPoints,
        Self::AudioGain,
        Self::Fade,
        Self::Voiceover,
        Self::AudioLevel,
        Self::ZoomLevel,
        Self::PlaybackQuality,
    ];

    /// Section containing this tool.
    #[inline]
    pub const fn section(self) -> ToolSection {
        match self {
            Self::Select | Self::Razor | Self::Ripple | Self::Slip | Self::Rolling | Self::Pen => {
                ToolSection::Edit
            }
            Self::TrackSelect | Self::MultiCut | Self::TimeStretch => ToolSection::Tracks,
            Self::Transition
            | Self::TextTitle
            | Self::Keyframe
            | Self::Transform
            | Self::Crop
            | Self::Mask => ToolSection::Effects,
            Self::Zoom | Self::Hand | Self::InOutPoints => ToolSection::Navigate,
            Self::AudioGain | Self::Fade | Self::Voiceover | Self::AudioLevel => ToolSection::Audio,
            Self::ZoomLevel | Self::PlaybackQuality => ToolSection::View,
        }
    }

    /// Display name for the tool button.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Razor => "Razor",
            Self::Ripple => "Ripple",
            Self::Slip => "Slip",
            Self::Rolling => "Rolling",
            Self::Pen => "Pen",
            Self::TrackSelect => "Track Select",
            Self::MultiCut => "Multi-Cut",
            Self::TimeStretch => "Time Stretch",
            Self::Transition => "Transition",
            Self::TextTitle => "Text / Title",
            Self::Keyframe => "Keyframe",
            Self::Transform => "Transform",
            Self::Crop => "Crop",
            Self::Mask => "Mask",
            Self::Zoom => "Zoom",
            Self::Hand => "Hand",
            Self::InOutPoints => "In / Out",
            Self::AudioGain => "Audio Gain",
            Self::Fade => "Fade",
            Self::Voiceover => "Voiceover",
            Self::AudioLevel => "Audio Level",
            Self::ZoomLevel => "Zoom Level",
            Self::PlaybackQuality => "Quality",
        }
    }

    /// Japanese display label for the tool button.
    #[inline]
    pub const fn jp_label(self) -> &'static str {
        match self {
            Self::Select => "選択",
            Self::Razor => "カット",
            Self::Ripple => "リップル",
            Self::Slip => "スリップ",
            Self::Rolling => "ロール",
            Self::Pen => "ペン",
            Self::TrackSelect => "トラック選択",
            Self::MultiCut => "連続カット",
            Self::TimeStretch => "伸縮",
            Self::Transition => "切替",
            Self::TextTitle => "文字",
            Self::Keyframe => "キー",
            Self::Transform => "変形",
            Self::Crop => "切抜",
            Self::Mask => "マスク",
            Self::Zoom => "拡大",
            Self::Hand => "移動",
            Self::InOutPoints => "範囲",
            Self::AudioGain => "音量",
            Self::Fade => "フェード",
            Self::Voiceover => "録音",
            Self::AudioLevel => "レベル",
            Self::ZoomLevel => "倍率",
            Self::PlaybackQuality => "画質",
        }
    }

    /// Optional keyboard shortcut hint shown right-aligned.
    #[inline]
    pub const fn shortcut(self) -> Option<&'static str> {
        match self {
            Self::Select => Some("V"),
            Self::Razor => Some("C"),
            Self::Ripple => Some("B"),
            Self::Slip => Some("Y"),
            Self::Rolling => Some("N"),
            Self::Pen => Some("P"),
            Self::Zoom => Some("Z"),
            Self::Hand => Some("H"),
            _ => None,
        }
    }

    /// Returns the tools belonging to `section` in display order.
    pub fn tools_in_section(section: ToolSection) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(move |t| t.section() == section)
    }
}

/// Renders the left vertical tool rail (`~205px` wide) and returns the newly selected tool if clicked.
pub fn render_tool_rail(ui: &mut egui::Ui, active_tool: VideoTool) -> Option<VideoTool> {
    let mut picked = None;
    let theme = active_theme(ui.ctx());

    ui.set_min_width(185.0);
    ui.painter()
        .rect_filled(ui.max_rect(), 0.0, toolbar_fill(theme));

    // Header: TOOLS 道具 with accent rule and lead-in underneath.
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            jp_heading(ui, "TOOLS", "道具");
        });

    egui::ScrollArea::vertical()
        .id_salt("tool_rail_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for section in ToolSection::ALL {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    tool_group_heading(ui, section.en(), section.jp());
                });
                ui.add_space(2.0);

                for tool in VideoTool::tools_in_section(section) {
                    let is_active = tool == active_tool;
                    if draw_tool_row(ui, tool, is_active).clicked() {
                        picked = Some(tool);
                    }
                }
            }
            ui.add_space(10.0);
        });

    picked
}

fn draw_tool_row(ui: &mut egui::Ui, tool: VideoTool, active: bool) -> egui::Response {
    let width = ui.available_width().max(150.0);
    let desired = vec2(width, 25.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = ui.is_enabled() && (response.hovered() || response.highlighted());
        let pressed = ui.is_enabled() && response.is_pointer_button_down_on();
        let theme = active_theme(ui.ctx());
        let is_dark = ui.visuals().dark_mode;
        let bg_toolbar = toolbar_fill(theme);
        let accent = accent_color(theme);
        let fg_primary = text_color(theme);
        let fg_muted = muted_text_color(theme);
        let painter = ui.painter();
        let inner = rect.shrink2(vec2(6.0, 1.5));
        let radius = egui::CornerRadius::same(5);

        let base_fill = if is_dark {
            if active {
                Color32::from_white_alpha(22)
            } else {
                Color32::from_white_alpha(6)
            }
        } else if active {
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 28)
        } else {
            Color32::from_black_alpha(8)
        };
        let stroke = if response.has_focus() {
            Stroke::new(1.5_f32, accent)
        } else {
            Stroke::NONE
        };

        if pressed {
            painter.rect(inner, radius, accent, stroke, StrokeKind::Inside);
        } else {
            painter.rect(inner, radius, base_fill, stroke, StrokeKind::Inside);
            let progress = ui.ctx().animate_bool_with_time_and_easing(
                response.id.with("vpaint_video_tool_hover"),
                hovered && !active,
                0.16,
                egui::emath::easing::cubic_out,
            );
            if progress > 0.0 {
                let filled = Rect::from_min_max(
                    inner.min,
                    Pos2::new(inner.min.x + inner.width() * progress, inner.max.y),
                );
                let clip = painter.with_clip_rect(filled);
                clip.rect(
                    inner,
                    radius,
                    Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 46),
                    Stroke::NONE,
                    StrokeKind::Inside,
                );
            }
        }

        if active {
            // Left vertical accent indicator bar matching vpaint's flat active chip.
            painter.rect_filled(
                Rect::from_min_max(
                    inner.left_top() + vec2(0.0, 2.0),
                    Pos2::new(inner.left() + 2.5, inner.bottom() - 2.0),
                ),
                1.5,
                accent,
            );
        }

        let icon_color = if pressed {
            bg_toolbar
        } else if active || hovered {
            accent
        } else {
            fg_muted
        };
        let icon_rect = Rect::from_center_size(
            Pos2::new(inner.left() + 13.0, inner.center().y),
            Vec2::splat(11.0),
        );
        paint_tool_icon(painter, icon_rect, tool, icon_color);

        let label_color = if pressed {
            bg_toolbar
        } else if active || hovered || !is_dark {
            fg_primary
        } else {
            Color32::from_rgb(0xdc, 0xdc, 0xe4)
        };
        painter.text(
            Pos2::new(inner.left() + 26.0, inner.center().y),
            Align2::LEFT_CENTER,
            tool.label(),
            FontId::proportional(11.0),
            label_color,
        );

        let jp_right = if let Some(key) = tool.shortcut() {
            painter.text(
                Pos2::new(inner.right() - 7.0, inner.center().y),
                Align2::RIGHT_CENTER,
                key,
                FontId::monospace(9.0),
                if pressed {
                    bg_toolbar
                } else if active {
                    accent
                } else {
                    fg_muted
                },
            );
            inner.right() - 21.0
        } else {
            inner.right() - 7.0
        };

        painter.text(
            Pos2::new(jp_right, inner.center().y),
            Align2::RIGHT_CENTER,
            tool.jp_label(),
            FontId::proportional(9.0),
            if pressed { bg_toolbar } else { accent },
        );
    }

    let tooltip = match tool.shortcut() {
        Some(key) => format!("{}  {} ({key})", tool.label(), tool.jp_label()),
        None => format!("{}  {}", tool.label(), tool.jp_label()),
    };
    response.on_hover_text(tooltip)
}

/// Paints a crisp 11×11 vector glyph for each tool so the rail never depends on icon fonts.
fn paint_tool_icon(painter: &egui::Painter, r: Rect, tool: VideoTool, color: Color32) {
    let s = Stroke::new(1.25_f32, color);
    let c = r.center();
    match tool {
        VideoTool::Select => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(r.left() + 2.0, r.top() + 1.0),
                    Pos2::new(r.right() - 1.5, c.y + 0.5),
                    Pos2::new(c.x, c.y + 1.0),
                    Pos2::new(r.left() + 2.0, r.bottom() - 1.0),
                ],
                Color32::TRANSPARENT,
                s,
            ));
        }
        VideoTool::Razor => {
            painter.line_segment([r.left_top(), r.right_bottom()], s);
            painter.line_segment([r.right_top(), r.left_bottom()], s);
        }
        VideoTool::Ripple => {
            painter.line_segment([Pos2::new(c.x, r.top()), Pos2::new(c.x, r.bottom())], s);
            painter.line_segment(
                [Pos2::new(r.left() + 1.0, c.y), Pos2::new(c.x - 1.5, c.y)],
                s,
            );
            painter.line_segment(
                [Pos2::new(c.x + 1.5, c.y), Pos2::new(r.right() - 1.0, c.y)],
                s,
            );
        }
        VideoTool::Slip => {
            painter.rect_stroke(r.shrink2(vec2(0.5, 2.0)), 1.0, s, StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(r.left() + 3.0, c.y),
                    Pos2::new(r.right() - 3.0, c.y),
                ],
                s,
            );
        }
        VideoTool::Rolling => {
            painter.line_segment(
                [
                    Pos2::new(c.x - 1.5, r.top()),
                    Pos2::new(c.x - 1.5, r.bottom()),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + 1.5, r.top()),
                    Pos2::new(c.x + 1.5, r.bottom()),
                ],
                s,
            );
        }
        VideoTool::Pen => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x, r.top() + 1.0),
                    Pos2::new(r.right() - 1.5, c.y + 1.0),
                    Pos2::new(c.x, r.bottom() - 1.0),
                    Pos2::new(r.left() + 1.5, c.y + 1.0),
                ],
                Color32::TRANSPARENT,
                s,
            ));
        }
        VideoTool::TrackSelect => {
            for dy in [-3.5, 0.0, 3.5] {
                painter.line_segment(
                    [
                        Pos2::new(r.left() + 1.0, c.y + dy),
                        Pos2::new(r.right() - 1.0, c.y + dy),
                    ],
                    s,
                );
            }
        }
        VideoTool::MultiCut => {
            painter.line_segment(
                [
                    Pos2::new(c.x - 2.5, r.top()),
                    Pos2::new(c.x - 2.5, r.bottom()),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + 2.5, r.top()),
                    Pos2::new(c.x + 2.5, r.bottom()),
                ],
                s,
            );
            painter.line_segment(
                [Pos2::new(r.left(), c.y), Pos2::new(r.right(), c.y)],
                Stroke::new(1.0_f32, color),
            );
        }
        VideoTool::TimeStretch => {
            painter.circle_stroke(c, 4.2, s);
            painter.line_segment([c, Pos2::new(c.x, r.top() + 3.0)], s);
            painter.line_segment([c, Pos2::new(c.x + 2.5, c.y + 1.0)], s);
        }
        VideoTool::Transition => {
            painter.line_segment([r.left_top(), r.right_bottom()], s);
            painter.rect_stroke(r.shrink(0.5), 1.0, s, StrokeKind::Inside);
        }
        VideoTool::TextTitle => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + 1.5, r.top() + 2.0),
                    Pos2::new(r.right() - 1.5, r.top() + 2.0),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, r.top() + 2.0),
                    Pos2::new(c.x, r.bottom() - 1.0),
                ],
                s,
            );
        }
        VideoTool::Keyframe => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x, r.top() + 1.0),
                    Pos2::new(r.right() - 1.0, c.y),
                    Pos2::new(c.x, r.bottom() - 1.0),
                    Pos2::new(r.left() + 1.0, c.y),
                ],
                color,
                Stroke::NONE,
            ));
        }
        VideoTool::Transform => {
            painter.rect_stroke(r.shrink(1.5), 0.5, s, StrokeKind::Inside);
            painter.circle_filled(r.left_top() + vec2(1.5, 1.5), 1.3, color);
            painter.circle_filled(r.right_bottom() - vec2(1.5, 1.5), 1.3, color);
        }
        VideoTool::Crop => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + 2.5, r.top()),
                    Pos2::new(r.left() + 2.5, r.bottom() - 2.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + 2.5, r.bottom() - 2.5),
                    Pos2::new(r.right(), r.bottom() - 2.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left(), r.top() + 2.5),
                    Pos2::new(r.right() - 2.5, r.top() + 2.5),
                ],
                s,
            );
        }
        VideoTool::Mask => {
            painter.rect_stroke(r.shrink(1.0), 1.0, s, StrokeKind::Inside);
            painter.circle_stroke(c, 2.5, s);
        }
        VideoTool::Zoom => {
            painter.circle_stroke(Pos2::new(c.x - 1.0, c.y - 1.0), 3.2, s);
            painter.line_segment([Pos2::new(c.x + 1.3, c.y + 1.3), r.right_bottom()], s);
        }
        VideoTool::Hand => {
            painter.rect_stroke(
                Rect::from_center_size(Pos2::new(c.x, c.y + 1.0), vec2(6.5, 6.0)),
                2.0,
                s,
                StrokeKind::Inside,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - 2.0, r.top() + 1.0),
                    Pos2::new(c.x - 2.0, c.y - 1.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + 0.5, r.top() + 0.5),
                    Pos2::new(c.x + 0.5, c.y - 1.5),
                ],
                s,
            );
        }
        VideoTool::InOutPoints => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + 2.0, r.top() + 1.5),
                    Pos2::new(r.left() + 2.0, r.bottom() - 1.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + 2.0, r.top() + 1.5),
                    Pos2::new(r.left() + 4.5, r.top() + 1.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + 2.0, r.bottom() - 1.5),
                    Pos2::new(r.left() + 4.5, r.bottom() - 1.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.right() - 2.0, r.top() + 1.5),
                    Pos2::new(r.right() - 2.0, r.bottom() - 1.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.right() - 2.0, r.top() + 1.5),
                    Pos2::new(r.right() - 4.5, r.top() + 1.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.right() - 2.0, r.bottom() - 1.5),
                    Pos2::new(r.right() - 4.5, r.bottom() - 1.5),
                ],
                s,
            );
        }
        VideoTool::AudioGain | VideoTool::AudioLevel => {
            for (i, h) in [3.0, 7.0, 5.0, 9.0].into_iter().enumerate() {
                let x = r.left() + 1.5 + i as f32 * 2.6;
                painter.line_segment(
                    [
                        Pos2::new(x, r.bottom() - 1.0),
                        Pos2::new(x, r.bottom() - 1.0 - h),
                    ],
                    s,
                );
            }
        }
        VideoTool::Fade => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + 1.0, r.bottom() - 1.5),
                    Pos2::new(r.right() - 1.0, r.top() + 2.0),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + 1.0, r.bottom() - 1.5),
                    Pos2::new(r.right() - 1.0, r.bottom() - 1.5),
                ],
                s,
            );
        }
        VideoTool::Voiceover => {
            painter.rect_stroke(
                Rect::from_center_size(Pos2::new(c.x, c.y - 1.5), vec2(4.0, 6.0)),
                2.0,
                s,
                StrokeKind::Inside,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y + 1.5), Pos2::new(c.x, r.bottom() - 1.0)],
                s,
            );
        }
        VideoTool::ZoomLevel => {
            painter.rect_stroke(r.shrink(1.0), 1.0, s, StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(r.left() + 3.0, c.y),
                    Pos2::new(r.right() - 3.0, c.y),
                ],
                s,
            );
        }
        VideoTool::PlaybackQuality => {
            painter.line_segment(
                [
                    Pos2::new(r.left() + 1.0, c.y - 2.5),
                    Pos2::new(r.right() - 1.0, c.y - 2.5),
                ],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(r.left() + 1.0, c.y + 2.5),
                    Pos2::new(r.right() - 1.0, c.y + 2.5),
                ],
                s,
            );
            painter.circle_filled(Pos2::new(c.x - 2.0, c.y - 2.5), 1.6, color);
            painter.circle_filled(Pos2::new(c.x + 2.0, c.y + 2.5), 1.6, color);
        }
    }
}
