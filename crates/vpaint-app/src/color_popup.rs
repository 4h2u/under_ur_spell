//! Krita-style pop-up color palette triggered by a short middle-click on the canvas.

use std::f32::consts::TAU;

use eframe::egui;
use vpaint_core::{Rgba8, Tool};

use crate::{
    app::EditorApp,
    color_ui::{ColorTarget, Hsv, PALETTE, format_hex, hsv_to_rgb, rgb_to_hsv},
    settings::EraserMode,
};

const POPUP_WIDTH: f32 = 236.0;
const POPUP_APPROX_HEIGHT: f32 = 340.0;
const WHEEL_SIZE: f32 = 176.0;
const HUE_OUTER_RADIUS: f32 = 84.0;
const HUE_INNER_RADIUS: f32 = 66.0;
const SV_BOX_SIZE: f32 = 88.0;
const HUE_SEGMENTS: usize = 72;
const SV_GRID_STEPS: usize = 12;

const DRAG_NONE: u8 = 0;
const DRAG_HUE_RING: u8 = 1;
const DRAG_SV_BOX: u8 = 2;

/// Curated Japanese starter swatches from `color_ui::PALETTE` used when fewer
/// than 6 recent colors have been recorded yet.
const STARTER_INDICES: [usize; 10] = [1, 4, 6, 8, 9, 11, 12, 15, 22, 23];

fn rgba8_to_color32(c: Rgba8) -> egui::Color32 {
    egui::Color32::from_rgb(c.r, c.g, c.b)
}

fn paint_hue_ring_mesh(painter: &egui::Painter, center: egui::Pos2) {
    let mut mesh = egui::epaint::Mesh::default();
    mesh.vertices.reserve((HUE_SEGMENTS + 1) * 2);
    mesh.indices.reserve(HUE_SEGMENTS * 6);

    for i in 0..=HUE_SEGMENTS {
        let t = i as f32 / HUE_SEGMENTS as f32;
        let angle = t * TAU;
        let (sin, cos) = angle.sin_cos();
        let dir = egui::vec2(cos, sin);
        let color = rgba8_to_color32(hsv_to_rgb(
            Hsv {
                h: t * 360.0,
                s: 1.0,
                v: 1.0,
            },
            255,
        ));
        mesh.vertices.push(egui::epaint::Vertex {
            pos: center + dir * HUE_INNER_RADIUS,
            uv: egui::epaint::WHITE_UV,
            color,
        });
        mesh.vertices.push(egui::epaint::Vertex {
            pos: center + dir * HUE_OUTER_RADIUS,
            uv: egui::epaint::WHITE_UV,
            color,
        });
    }

    for i in 0..HUE_SEGMENTS {
        let base = (i * 2) as u32;
        mesh.indices.extend_from_slice(&[
            base,
            base + 1,
            base + 3,
            base,
            base + 3,
            base + 2,
        ]);
    }

    painter.add(egui::Shape::mesh(mesh));
    let border = egui::Stroke::new(1.0_f32, egui::Color32::from_black_alpha(90));
    painter.circle_stroke(center, HUE_OUTER_RADIUS, border);
    painter.circle_stroke(center, HUE_INNER_RADIUS, border);
}

fn paint_sv_square_mesh(painter: &egui::Painter, sv_rect: egui::Rect, hue: f32) {
    let mut mesh = egui::epaint::Mesh::default();
    let stride = SV_GRID_STEPS + 1;
    mesh.vertices.reserve(stride * stride);
    mesh.indices.reserve(SV_GRID_STEPS * SV_GRID_STEPS * 6);

    for gy in 0..=SV_GRID_STEPS {
        let v = 1.0 - (gy as f32 / SV_GRID_STEPS as f32);
        let y = sv_rect.min.y + (gy as f32 / SV_GRID_STEPS as f32) * sv_rect.height();
        for gx in 0..=SV_GRID_STEPS {
            let s = gx as f32 / SV_GRID_STEPS as f32;
            let x = sv_rect.min.x + s * sv_rect.width();
            let color = rgba8_to_color32(hsv_to_rgb(Hsv { h: hue, s, v }, 255));
            mesh.vertices.push(egui::epaint::Vertex {
                pos: egui::pos2(x, y),
                uv: egui::epaint::WHITE_UV,
                color,
            });
        }
    }

    for gy in 0..SV_GRID_STEPS {
        for gx in 0..SV_GRID_STEPS {
            let tl = (gy * stride + gx) as u32;
            let tr = tl + 1;
            let bl = ((gy + 1) * stride + gx) as u32;
            let br = bl + 1;
            mesh.indices.extend_from_slice(&[tl, tr, br, tl, br, bl]);
        }
    }

    painter.add(egui::Shape::mesh(mesh));
    painter.rect_stroke(
        sv_rect,
        egui::CornerRadius::same(1),
        egui::Stroke::new(1.0_f32, egui::Color32::from_black_alpha(120)),
        egui::StrokeKind::Outside,
    );
}

fn paint_indicator_ring(painter: &egui::Painter, pos: egui::Pos2, radius: f32) {
    painter.circle_stroke(pos, radius, egui::Stroke::new(2.0_f32, egui::Color32::WHITE));
    painter.circle_stroke(
        pos,
        (radius - 1.5).max(1.0),
        egui::Stroke::new(1.2_f32, egui::Color32::from_gray(24)),
    );
}

fn paint_swatch_button(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    color: Rgba8,
    selected: bool,
    accent: egui::Color32,
    corner_radius: u8,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let painter = ui.painter();
    let radius = egui::CornerRadius::same(corner_radius);
    painter.rect_filled(rect, radius, rgba8_to_color32(color));
    let stroke = if selected {
        egui::Stroke::new(2.0_f32, accent)
    } else if response.hovered() {
        egui::Stroke::new(1.5_f32, egui::Color32::WHITE)
    } else {
        egui::Stroke::new(1.0_f32, egui::Color32::from_black_alpha(100))
    };
    painter.rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);
    response
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupSizeTarget {
    BrushRadius,
    PencilSize,
    ShapeStrokeWidth,
    PathStrokeWidth,
    LiquifyRadius,
    TextSize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupOpacityTarget {
    BrushOpacity,
    ActiveColorAlpha,
    TextColorAlpha,
}

impl EditorApp {
    fn popup_size_target(&self) -> Option<PopupSizeTarget> {
        match self.tool {
            Tool::Brush
            | Tool::Smudge
            | Tool::BlurBrush
            | Tool::SharpenBrush
            | Tool::Dodge
            | Tool::Burn
            | Tool::CloneStamp
            | Tool::Recolor
            | Tool::Healing
            | Tool::Sponge => Some(PopupSizeTarget::BrushRadius),
            Tool::Eraser => match self.eraser_mode {
                EraserMode::Brush => Some(PopupSizeTarget::BrushRadius),
                EraserMode::MagicFlood => None,
            },
            Tool::Pencil => Some(PopupSizeTarget::PencilSize),
            Tool::LineShape
            | Tool::CurveShape
            | Tool::RectangleShape
            | Tool::RoundedRect
            | Tool::EllipseShape
            | Tool::PolygonShape
            | Tool::FreeformShape => Some(PopupSizeTarget::ShapeStrokeWidth),
            Tool::Path => Some(PopupSizeTarget::PathStrokeWidth),
            Tool::Liquify => Some(PopupSizeTarget::LiquifyRadius),
            Tool::Text => Some(PopupSizeTarget::TextSize),
            Tool::Fill
            | Tool::Gradient
            | Tool::Eyedropper
            | Tool::RectSelect
            | Tool::EllipseSelect
            | Tool::LassoSelect
            | Tool::MagicWand
            | Tool::SmartSelect
            | Tool::MoveSelection
            | Tool::AiZone
            | Tool::Move
            | Tool::Crop
            | Tool::Zoom
            | Tool::Pan
            | Tool::Measure => None,
        }
    }

    fn popup_opacity_target(&self) -> Option<PopupOpacityTarget> {
        match self.tool {
            Tool::Brush
            | Tool::Smudge
            | Tool::BlurBrush
            | Tool::SharpenBrush
            | Tool::Dodge
            | Tool::Burn
            | Tool::CloneStamp
            | Tool::Recolor
            | Tool::Healing
            | Tool::Sponge => Some(PopupOpacityTarget::BrushOpacity),
            Tool::Eraser => match self.eraser_mode {
                EraserMode::Brush => Some(PopupOpacityTarget::BrushOpacity),
                EraserMode::MagicFlood => None,
            },
            Tool::Text => Some(PopupOpacityTarget::TextColorAlpha),
            Tool::Pencil
            | Tool::Fill
            | Tool::Gradient
            | Tool::LineShape
            | Tool::CurveShape
            | Tool::RectangleShape
            | Tool::RoundedRect
            | Tool::EllipseShape
            | Tool::PolygonShape
            | Tool::FreeformShape
            | Tool::Path => Some(PopupOpacityTarget::ActiveColorAlpha),
            Tool::Liquify
            | Tool::Eyedropper
            | Tool::RectSelect
            | Tool::EllipseSelect
            | Tool::LassoSelect
            | Tool::MagicWand
            | Tool::SmartSelect
            | Tool::MoveSelection
            | Tool::AiZone
            | Tool::Move
            | Tool::Crop
            | Tool::Zoom
            | Tool::Pan
            | Tool::Measure => None,
        }
    }

    /// Renders the Krita-style pop-up color palette on the Foreground layer when open.
    pub(crate) fn show_color_popup(&mut self, ctx: &egui::Context) {
        let Some(anchor) = self.color_popup_pos else {
            return;
        };

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.color_popup_pos = None;
            self.color_popup_drag_mode = DRAG_NONE;
            return;
        }

        let screen = ctx.screen_rect().shrink(10.0);
        let max_x = (screen.max.x - POPUP_WIDTH).max(screen.min.x);
        let max_y = (screen.max.y - POPUP_APPROX_HEIGHT).max(screen.min.y);
        let top_left = egui::pos2(
            (anchor.x - POPUP_WIDTH * 0.5).clamp(screen.min.x, max_x),
            (anchor.y - POPUP_APPROX_HEIGHT * 0.5).clamp(screen.min.y, max_y),
        );

        let bg = crate::theme::surface_fill(self.theme);
        let accent = self.accent_color();
        let frame = egui::Frame::NONE
            .fill(bg)
            .corner_radius(egui::CornerRadius::same(14))
            .inner_margin(egui::Margin::same(12))
            .stroke(egui::Stroke::new(1.5_f32, accent))
            .shadow(egui::epaint::Shadow {
                offset: [0, 6],
                blur: 18,
                spread: 0,
                color: egui::Color32::from_black_alpha(90),
            });

        let area_resp = egui::Area::new(egui::Id::new("vpaint_color_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(top_left)
            .interactable(true)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(POPUP_WIDTH - 24.0);
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 8.0);

                    // 1. Circular HSV Hue Ring + Inner SV Square (176x176).
                    ui.vertical_centered(|ui| {
                        let (wheel_rect, wheel_resp) = ui.allocate_exact_size(
                            egui::vec2(WHEEL_SIZE, WHEEL_SIZE),
                            egui::Sense::click_and_drag(),
                        );
                        let center = wheel_rect.center();
                        let sv_rect = egui::Rect::from_center_size(
                            center,
                            egui::vec2(SV_BOX_SIZE, SV_BOX_SIZE),
                        );

                        let (primary_pressed, primary_down, pointer_pos) = ctx.input(|i| {
                            (
                                i.pointer.primary_pressed(),
                                i.pointer.primary_down(),
                                i.pointer.interact_pos().or(i.pointer.hover_pos()),
                            )
                        });

                        if let Some(pos) = pointer_pos {
                            if primary_pressed && wheel_rect.contains(pos) {
                                let dist = pos.distance(center);
                                if sv_rect.expand(2.0).contains(pos) {
                                    self.color_popup_drag_mode = DRAG_SV_BOX;
                                } else if (HUE_INNER_RADIUS - 6.0..=HUE_OUTER_RADIUS + 6.0)
                                    .contains(&dist)
                                {
                                    self.color_popup_drag_mode = DRAG_HUE_RING;
                                } else {
                                    self.color_popup_drag_mode = DRAG_NONE;
                                }
                            }

                            if (primary_down || wheel_resp.clicked() || wheel_resp.dragged())
                                && self.color_popup_drag_mode != DRAG_NONE
                            {
                                let current = self.active_popup_color();
                                let cur_hsv = rgb_to_hsv(current);
                                match self.color_popup_drag_mode {
                                    DRAG_HUE_RING => {
                                        let hue = (pos.y - center.y)
                                            .atan2(pos.x - center.x)
                                            .to_degrees()
                                            .rem_euclid(360.0);
                                        self.color_popup_hue = hue;
                                        let updated = hsv_to_rgb(
                                            Hsv {
                                                h: self.color_popup_hue,
                                                s: cur_hsv.s,
                                                v: cur_hsv.v,
                                            },
                                            current.a,
                                        );
                                        self.set_active_popup_color(updated);
                                    }
                                    DRAG_SV_BOX => {
                                        let s = ((pos.x - sv_rect.min.x) / sv_rect.width())
                                            .clamp(0.0, 1.0);
                                        let v = (1.0 - (pos.y - sv_rect.min.y) / sv_rect.height())
                                            .clamp(0.0, 1.0);
                                        let updated = hsv_to_rgb(
                                            Hsv {
                                                h: self.color_popup_hue,
                                                s,
                                                v,
                                            },
                                            current.a,
                                        );
                                        self.set_active_popup_color(updated);
                                    }
                                    _ => {}
                                }
                            }
                        }

                        if !primary_down && self.color_popup_drag_mode != DRAG_NONE {
                            let updated = self.active_popup_color();
                            self.record_recent_color(updated);
                            self.color_popup_drag_mode = DRAG_NONE;
                        }

                        let painter = ui.painter();
                        paint_hue_ring_mesh(painter, center);
                        paint_sv_square_mesh(painter, sv_rect, self.color_popup_hue);

                        let hue_rad = self.color_popup_hue.to_radians();
                        let hue_mid_r = (HUE_INNER_RADIUS + HUE_OUTER_RADIUS) * 0.5;
                        let hue_pos =
                            center + egui::vec2(hue_rad.cos(), hue_rad.sin()) * hue_mid_r;
                        paint_indicator_ring(painter, hue_pos, 6.5);

                        let cur_hsv = rgb_to_hsv(self.active_popup_color());
                        let sv_pos = egui::pos2(
                            sv_rect.min.x + cur_hsv.s * sv_rect.width(),
                            sv_rect.min.y + (1.0 - cur_hsv.v) * sv_rect.height(),
                        );
                        paint_indicator_ring(painter, sv_pos, 6.0);
                    });

                    // 2. Primary / Secondary swatches + Swap + Hex label.
                    ui.horizontal(|ui| {
                        let primary_resp = paint_swatch_button(
                            ui,
                            egui::vec2(26.0, 22.0),
                            self.color,
                            self.color_target == ColorTarget::Primary,
                            accent,
                            5,
                        )
                        .on_hover_text("Primary color");
                        if primary_resp.clicked() {
                            self.color_target = ColorTarget::Primary;
                            self.color_popup_hue = rgb_to_hsv(self.color).h;
                            self.color_hex_input = format_hex(self.color);
                            self.color_hex_invalid = false;
                        }

                        if ui
                            .add_sized(egui::vec2(24.0, 22.0), egui::Button::new("⇄"))
                            .on_hover_text("Swap primary & secondary (X)")
                            .clicked()
                        {
                            self.swap_colors();
                            self.color_popup_hue = rgb_to_hsv(self.active_popup_color()).h;
                            self.sync_live_previews_after_color_change();
                        }

                        let secondary_resp = paint_swatch_button(
                            ui,
                            egui::vec2(26.0, 22.0),
                            self.color2,
                            self.color_target == ColorTarget::Secondary,
                            accent,
                            5,
                        )
                        .on_hover_text("Secondary color");
                        if secondary_resp.clicked() {
                            self.color_target = ColorTarget::Secondary;
                            self.color_popup_hue = rgb_to_hsv(self.color2).h;
                            self.color_hex_input = format_hex(self.color2);
                            self.color_hex_invalid = false;
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(format_hex(self.active_popup_color()))
                                    .monospace()
                                    .size(12.0),
                            );
                        });
                    });

                    // 3. Recent colors strip (up to 10 compact 18x18 swatches, padded with Japanese starters when < 6).
                    let mut strip: Vec<Rgba8> = self.recent_colors.iter().copied().take(10).collect();
                    if strip.len() < 6 {
                        for idx in STARTER_INDICES {
                            if strip.len() >= 10 {
                                break;
                            }
                            let starter = PALETTE[idx];
                            if !strip.contains(&starter) {
                                strip.push(starter);
                            }
                        }
                    }
                    let active = self.active_popup_color();
                    let mut clicked_swatch: Option<Rgba8> = None;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        for swatch in strip {
                            let resp = paint_swatch_button(
                                ui,
                                egui::vec2(18.0, 18.0),
                                swatch,
                                swatch == active,
                                accent,
                                4,
                            )
                            .on_hover_text(format_hex(swatch));
                            if resp.clicked() {
                                clicked_swatch = Some(swatch);
                            }
                        }
                    });
                    if let Some(swatch) = clicked_swatch {
                        self.set_active_popup_color(swatch);
                        self.color_popup_hue = rgb_to_hsv(swatch).h;
                        self.record_recent_color(swatch);
                    }

                    // 4. Compact quick sliders (tool-aware Size & Opacity).
                    let size_target = self.popup_size_target();
                    let opacity_target = self.popup_opacity_target();
                    if size_target.is_some() || opacity_target.is_some() {
                        egui::Grid::new("vpaint_color_popup_sliders")
                            .num_columns(2)
                            .spacing(egui::vec2(8.0, 6.0))
                            .show(ui, |ui| {
                                if let Some(target) = size_target {
                                    ui.label(egui::RichText::new("Size").size(11.5));
                                    match target {
                                        PopupSizeTarget::BrushRadius => {
                                            let max_r = self
                                                .brush
                                                .radius
                                                .max(200.0)
                                                .min(crate::settings::MAX_BRUSH_RADIUS);
                                            ui.add(
                                                egui::Slider::new(
                                                    &mut self.brush.radius,
                                                    1.0..=max_r,
                                                )
                                                .logarithmic(true)
                                                .suffix(" px"),
                                            );
                                        }
                                        PopupSizeTarget::PencilSize => {
                                            ui.add(
                                                egui::Slider::new(&mut self.pencil_size, 1..=32)
                                                    .integer()
                                                    .suffix(" px"),
                                            );
                                        }
                                        PopupSizeTarget::ShapeStrokeWidth => {
                                            if ui
                                                .add(
                                                    egui::Slider::new(
                                                        &mut self.shape_stroke_width,
                                                        1.0..=64.0,
                                                    )
                                                    .fixed_decimals(1)
                                                    .suffix(" px"),
                                                )
                                                .changed()
                                            {
                                                self.refresh_floating_shape();
                                            }
                                        }
                                        PopupSizeTarget::PathStrokeWidth => {
                                            ui.add(
                                                egui::Slider::new(
                                                    &mut self.path_stroke_width,
                                                    1.0..=64.0,
                                                )
                                                .fixed_decimals(1)
                                                .suffix(" px"),
                                            );
                                        }
                                        PopupSizeTarget::LiquifyRadius => {
                                            ui.add(
                                                egui::Slider::new(
                                                    &mut self.liquify_options.radius,
                                                    1.0..=512.0,
                                                )
                                                .logarithmic(true)
                                                .suffix(" px"),
                                            );
                                        }
                                        PopupSizeTarget::TextSize => {
                                            if ui
                                                .add(
                                                    egui::Slider::new(
                                                        &mut self.text_params.size,
                                                        crate::text::MIN_TEXT_SIZE
                                                            ..=crate::text::MAX_TEXT_SIZE,
                                                    )
                                                    .fixed_decimals(0)
                                                    .suffix(" px"),
                                                )
                                                .changed()
                                            {
                                                let _ = self.update_text_transform();
                                            }
                                        }
                                    }
                                    ui.end_row();
                                }

                                if let Some(target) = opacity_target {
                                    ui.label(egui::RichText::new("Opacity").size(11.5));
                                    match target {
                                        PopupOpacityTarget::BrushOpacity => {
                                            let mut opacity_pct = (self.brush.opacity * 100.0)
                                                .round()
                                                .clamp(1.0, 100.0);
                                            if ui
                                                .add(
                                                    egui::Slider::new(
                                                        &mut opacity_pct,
                                                        1.0..=100.0,
                                                    )
                                                    .fixed_decimals(0)
                                                    .suffix("%"),
                                                )
                                                .changed()
                                            {
                                                self.brush.opacity =
                                                    (opacity_pct / 100.0).clamp(0.01, 1.0);
                                            }
                                        }
                                        PopupOpacityTarget::ActiveColorAlpha => {
                                            let cur = self.active_popup_color();
                                            let mut opacity_pct = ((f32::from(cur.a) / 255.0)
                                                * 100.0)
                                                .round()
                                                .clamp(0.0, 100.0);
                                            if ui
                                                .add(
                                                    egui::Slider::new(
                                                        &mut opacity_pct,
                                                        0.0..=100.0,
                                                    )
                                                    .fixed_decimals(0)
                                                    .suffix("%"),
                                                )
                                                .changed()
                                            {
                                                let alpha = ((opacity_pct / 100.0) * 255.0)
                                                    .round()
                                                    .clamp(0.0, 255.0)
                                                    as u8;
                                                self.set_active_popup_color(Rgba8::new(
                                                    cur.r, cur.g, cur.b, alpha,
                                                ));
                                            }
                                        }
                                        PopupOpacityTarget::TextColorAlpha => {
                                            let cur = self.text_params.color;
                                            let mut opacity_pct = ((f32::from(cur.a) / 255.0)
                                                * 100.0)
                                                .round()
                                                .clamp(0.0, 100.0);
                                            if ui
                                                .add(
                                                    egui::Slider::new(
                                                        &mut opacity_pct,
                                                        0.0..=100.0,
                                                    )
                                                    .fixed_decimals(0)
                                                    .suffix("%"),
                                                )
                                                .changed()
                                            {
                                                let alpha = ((opacity_pct / 100.0) * 255.0)
                                                    .round()
                                                    .clamp(0.0, 255.0)
                                                    as u8;
                                                self.text_params.color =
                                                    Rgba8::new(cur.r, cur.g, cur.b, alpha);
                                                let _ = self.update_text_transform();
                                            }
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    }

                    // Krita-style quick Brush Presets strip for brush/drawing tools.
                    if matches!(
                        self.tool,
                        Tool::Brush
                            | Tool::Eraser
                            | Tool::Pencil
                            | Tool::Smudge
                            | Tool::BlurBrush
                            | Tool::SharpenBrush
                            | Tool::Dodge
                            | Tool::Burn
                            | Tool::Sponge
                            | Tool::CloneStamp
                            | Tool::Healing
                            | Tool::Recolor
                            | Tool::Liquify
                    ) && !self.brush_presets.is_empty()
                    {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                            let mut pick_preset: Option<usize> = None;
                            for (idx, preset) in self.brush_presets.iter().take(6).enumerate() {
                                let selected = self.brush_preset_name == preset.name;
                                let btn = egui::Button::new(
                                    egui::RichText::new(&preset.name).size(10.5),
                                )
                                .stroke(if selected {
                                    egui::Stroke::new(1.5_f32, accent)
                                } else {
                                    egui::Stroke::new(
                                        1.0_f32,
                                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                                    )
                                });
                                if ui.add(btn).clicked() {
                                    pick_preset = Some(idx);
                                }
                            }
                            if let Some(idx) = pick_preset {
                                self.apply_brush_preset(idx);
                            }
                        });
                    }
                });
            });

        let popup_rect = area_resp.response.rect;
        let dismiss_outside = ctx.input(|i| {
            if i.pointer.button_pressed(egui::PointerButton::Middle) {
                return false;
            }
            if i.pointer.any_pressed()
                && let Some(pos) = i.pointer.interact_pos().or(i.pointer.hover_pos())
            {
                return !popup_rect.contains(pos);
            }
            false
        });
        if dismiss_outside {
            self.color_popup_pos = None;
            self.color_popup_drag_mode = DRAG_NONE;
        }
        if self.gpu_dirty {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Theme;
    use vpaint_core::Document;

    fn run_frame(
        app: &mut EditorApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) {
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 600.0));
        let mut raw = egui::RawInput {
            screen_rect: Some(screen_rect),
            events,
            ..Default::default()
        };
        raw.time = Some(ctx.input(|i| i.time) + 0.05);
        let _ = ctx.run(raw, |ctx| {
            app.canvas(ctx);
            app.show_color_popup(ctx);
        });
    }

    fn setup_canvas_app() -> (EditorApp, egui::Context) {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        let ctx = egui::Context::default();
        run_frame(&mut app, &ctx, Vec::new());
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 2.0;
        app.offset = egui::vec2(50.0, 50.0);
        (app, ctx)
    }

    #[test]
    fn middle_mouse_drag_pans_offset_and_does_not_open_popup() {
        let (mut app, ctx) = setup_canvas_app();
        let start = egui::pos2(200.0, 200.0);
        let mid = egui::pos2(220.0, 212.0);
        let end = egui::pos2(245.0, 230.0);
        let before_offset = app.offset;

        run_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(mid)]);
        run_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        let delta = app.offset - before_offset;
        assert!(
            delta.x > 30.0 && delta.y > 20.0,
            "middle-mouse drag (>4px) must pan offset positively: before={before_offset:?}, after={:?}",
            app.offset
        );
        assert!(
            app.color_popup_pos.is_none(),
            "middle-mouse drag must NOT open color_popup_pos"
        );
        assert!(!app.middle_dragged);
    }

    #[test]
    fn short_middle_click_toggles_popup_and_escape_closes_it() {
        let (mut app, ctx) = setup_canvas_app();
        let click_pos = egui::pos2(120.0, 120.0);
        let tiny_jitter = egui::pos2(122.0, 121.0); // distance ~2.24px <= 4px

        // First short middle-click opens the popup.
        run_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(click_pos)]);
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(tiny_jitter)]);
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: tiny_jitter,
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(
            app.color_popup_pos,
            Some(click_pos),
            "short middle-click (<=4px) must open color_popup_pos"
        );

        // Second short middle-click on canvas (outside the popup) closes it.
        let second_pos = egui::pos2(520.0, 520.0);
        run_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(second_pos)]);
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: second_pos,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: second_pos,
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            app.color_popup_pos.is_none(),
            "second short middle-click must close color_popup_pos"
        );

        // Re-open with short middle-click, then verify Escape closes it.
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: second_pos,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: second_pos,
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(app.color_popup_pos.is_some());

        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            app.color_popup_pos.is_none(),
            "Escape must close color_popup_pos"
        );
    }

    #[test]
    fn show_color_popup_renders_in_dark_and_sakura_themes_and_recent_colors_cap() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        let ctx = egui::Context::default();

        // Deduplication and cap at 10.
        for i in 0..14_u8 {
            app.record_recent_color(Rgba8::opaque(i * 15, 40, 200));
        }
        assert_eq!(app.recent_colors.len(), 10);
        assert_eq!(app.recent_colors[0], Rgba8::opaque(13 * 15, 40, 200));

        // Recording an already-present color moves it to front without growing length.
        let existing = Rgba8::opaque(6 * 15, 40, 200);
        app.record_recent_color(existing);
        assert_eq!(app.recent_colors.len(), 10);
        assert_eq!(app.recent_colors[0], existing);
        assert_eq!(
            app.recent_colors.iter().filter(|&&c| c == existing).count(),
            1
        );

        // Renders cleanly without panicking in both Dark and Sakura themes.
        for theme in [Theme::Dark, Theme::Sakura] {
            app.theme = theme;
            app.color_popup_pos = Some(egui::pos2(300.0, 300.0));
            app.color_popup_hue = rgb_to_hsv(app.active_popup_color()).h;
            run_frame(&mut app, &ctx, Vec::new());
            assert!(app.color_popup_pos.is_some());
        }
    }

    #[test]
    fn middle_mouse_wheel_while_held_pans_and_does_not_open_popup() {
        let (mut app, ctx) = setup_canvas_app();
        let pos = egui::pos2(200.0, 200.0);
        let before_offset = app.offset;
        let before_zoom = app.zoom;

        run_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        // Simulate laptop touchpad / TrackPoint on-button scrolling while middle button is held.
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(18.0, -24.0),
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        assert_eq!(
            app.offset - before_offset,
            egui::vec2(18.0, -24.0),
            "MouseWheel while middle button is held must pan directly"
        );
        assert_eq!(
            app.zoom, before_zoom,
            "MouseWheel while middle button is held must NOT zoom"
        );
        assert!(
            app.color_popup_pos.is_none(),
            "middle-button wheel pan must NOT open color_popup_pos on release"
        );
    }

    #[test]
    fn popup_sliders_bind_to_active_tool_size_and_opacity() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        let ctx = egui::Context::default();

        app.tool = Tool::Brush;
        assert_eq!(app.popup_size_target(), Some(PopupSizeTarget::BrushRadius));
        assert_eq!(
            app.popup_opacity_target(),
            Some(PopupOpacityTarget::BrushOpacity)
        );

        app.tool = Tool::Pencil;
        assert_eq!(app.popup_size_target(), Some(PopupSizeTarget::PencilSize));
        assert_eq!(
            app.popup_opacity_target(),
            Some(PopupOpacityTarget::ActiveColorAlpha)
        );

        app.tool = Tool::RectangleShape;
        assert_eq!(
            app.popup_size_target(),
            Some(PopupSizeTarget::ShapeStrokeWidth)
        );
        assert_eq!(
            app.popup_opacity_target(),
            Some(PopupOpacityTarget::ActiveColorAlpha)
        );

        app.tool = Tool::Path;
        assert_eq!(
            app.popup_size_target(),
            Some(PopupSizeTarget::PathStrokeWidth)
        );
        assert_eq!(
            app.popup_opacity_target(),
            Some(PopupOpacityTarget::ActiveColorAlpha)
        );

        app.tool = Tool::Liquify;
        assert_eq!(
            app.popup_size_target(),
            Some(PopupSizeTarget::LiquifyRadius)
        );
        assert_eq!(app.popup_opacity_target(), None);

        app.tool = Tool::Text;
        assert_eq!(app.popup_size_target(), Some(PopupSizeTarget::TextSize));
        assert_eq!(
            app.popup_opacity_target(),
            Some(PopupOpacityTarget::TextColorAlpha)
        );

        app.tool = Tool::Fill;
        assert_eq!(app.popup_size_target(), None);
        assert_eq!(
            app.popup_opacity_target(),
            Some(PopupOpacityTarget::ActiveColorAlpha)
        );

        app.tool = Tool::Eraser;
        app.eraser_mode = EraserMode::Brush;
        assert_eq!(app.popup_size_target(), Some(PopupSizeTarget::BrushRadius));
        assert_eq!(
            app.popup_opacity_target(),
            Some(PopupOpacityTarget::BrushOpacity)
        );
        app.eraser_mode = EraserMode::MagicFlood;
        assert_eq!(app.popup_size_target(), None);
        assert_eq!(app.popup_opacity_target(), None);

        app.tool = Tool::Pan;
        assert_eq!(app.popup_size_target(), None);
        assert_eq!(app.popup_opacity_target(), None);

        // Render the popup cleanly across representative tool categories.
        for tool in [
            Tool::Pencil,
            Tool::Brush,
            Tool::RectangleShape,
            Tool::Path,
            Tool::Liquify,
            Tool::Text,
            Tool::Fill,
            Tool::Pan,
        ] {
            app.tool = tool;
            app.color_popup_pos = Some(egui::pos2(300.0, 300.0));
            run_frame(&mut app, &ctx, Vec::new());
            assert!(app.color_popup_pos.is_some());
        }
    }

    #[test]
    fn color_popup_updates_floating_shape_and_fill_live_without_committing() {
        let (mut app, ctx) = setup_canvas_app();
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.tool = Tool::RectangleShape;
        app.shape_style = vpaint_core::ShapeStyle::Filled;
        app.color = Rgba8::RED;
        app.drag = Some(crate::app::DragState::Shape {
            start: vpaint_core::Point::new(10, 10),
            current: vpaint_core::Point::new(26, 26),
        });
        app.commit_shape();
        assert!(app.floating_shape.is_some());
        assert_eq!(
            app.doc.active_layer().surface.get(vpaint_core::Point::new(18, 18)),
            Some(Rgba8::RED)
        );

        // Open color popup while shape is floating and change color via set_active_popup_color:
        app.color_popup_pos = Some(egui::pos2(300.0, 300.0));
        run_frame(&mut app, &ctx, Vec::new());
        app.set_active_popup_color(Rgba8::BLUE);
        assert!(
            app.floating_shape.is_some() && app.paste_transform.is_some(),
            "changing color in popup must keep floating shape active"
        );
        assert_eq!(
            app.doc.active_layer().surface.get(vpaint_core::Point::new(18, 18)),
            Some(Rgba8::BLUE),
            "floating shape must update immediately to the new popup color"
        );

        // Pressing Escape while popup is open closes ONLY the popup, NOT the floating shape!
        run_frame(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(app.color_popup_pos.is_none());
        assert!(
            app.floating_shape.is_some(),
            "Escape while color popup is open must close the popup without cancelling the floating shape"
        );

        // Commit shape, clear selection, then verify live Flood Fill also reacts to popup color changes!
        app.commit_paste_transform();
        app.doc.clear_selection();
        app.tool = Tool::Fill;
        app.color = Rgba8::GREEN;
        app.flood_fill_at(vpaint_core::Point::new(2, 2));
        assert_eq!(
            app.doc.active_layer().surface.get(vpaint_core::Point::new(2, 2)),
            Some(Rgba8::GREEN)
        );
        app.set_active_popup_color(Rgba8::opaque(255, 160, 0));
        assert_eq!(
            app.doc.active_layer().surface.get(vpaint_core::Point::new(2, 2)),
            Some(Rgba8::opaque(255, 160, 0)),
            "live flood-fill preview must update immediately on popup color change"
        );
    }
}
