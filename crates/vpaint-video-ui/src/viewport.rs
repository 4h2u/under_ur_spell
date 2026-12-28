//! Centered 16:9 preview viewport and transport bar with cached RGBA8 frame textures.

use egui::{
    Align2, Color32, ColorImage, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2, vec2,
};
use vpaint_video_engine::PlaybackEngine;
use vpaint_video_model::Ticks;

use crate::theme::{ACCENT_PINK, BG_PANEL, BG_ROOT, BORDER, TEXT_MUTED, TEXT_PRIMARY};

/// Cached texture and transport UI state for the preview viewport.
#[derive(Clone)]
pub struct ViewportState {
    pub texture: Option<TextureHandle>,
    pub cached_key: (u64, i64, u32, u32),
    /// Display scale percentage (`0` represents `Fit`).
    pub zoom_percent: u32,
    pub volume: f32,
    pub muted: bool,
    pub fullscreen: bool,
    pub quality_half: bool,
}

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            texture: None,
            cached_key: (u64::MAX, -1, 0, 0),
            zoom_percent: 100,
            volume: 0.85,
            muted: false,
            fullscreen: false,
            quality_half: false,
        }
    }
}

impl ViewportState {
    /// Human-readable scale label shown in the dropdown and status bar.
    #[inline]
    pub fn scale_label(&self) -> String {
        if self.zoom_percent == 0 {
            "Fit".to_owned()
        } else {
            format!("{}%", self.zoom_percent)
        }
    }
}

/// Renders the preview frame canvas and the transport/scrubber bar underneath.
pub fn render_viewport(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    engine: &mut PlaybackEngine,
    state: &mut ViewportState,
) {
    let transport_height = 64.0;
    let total_rect = ui.available_rect_before_wrap();
    let preview_height = (total_rect.height() - transport_height).max(80.0);

    // 1. Preview frame area.
    let preview_area_rect =
        Rect::from_min_size(total_rect.min, vec2(total_rect.width(), preview_height));
    ui.allocate_rect(preview_area_rect, Sense::hover());
    ui.painter().rect_filled(preview_area_rect, 0.0, BG_ROOT);

    let (render_w, render_h) = if state.quality_half {
        (240u32, 135u32)
    } else {
        (480u32, 270u32)
    };
    let version = engine.snapshot().version;
    let current_ticks = engine.current_ticks();
    let cache_key = (version, current_ticks.0, render_w, render_h);

    if state.texture.is_none() || state.cached_key != cache_key {
        let rgba = engine.render_preview_rgba8(current_ticks, render_w, render_h);
        if rgba.len() == (render_w as usize) * (render_h as usize) * 4 {
            let image =
                ColorImage::from_rgba_unmultiplied([render_w as usize, render_h as usize], &rgba);
            if let Some(tex) = &mut state.texture {
                tex.set(image, TextureOptions::LINEAR);
            } else {
                state.texture =
                    Some(ctx.load_texture("preview_frame", image, TextureOptions::LINEAR));
            }
            state.cached_key = cache_key;
        }
    }

    let padded = preview_area_rect.shrink2(vec2(18.0, 12.0));
    let aspect = 16.0_f32 / 9.0;
    let fit_w = padded.width().min(padded.height() * aspect).max(16.0);
    let scale_factor = if state.zoom_percent == 0 {
        1.0
    } else {
        (state.zoom_percent as f32 / 100.0).clamp(0.25, 2.0)
    };
    let draw_w = (fit_w * scale_factor).min(padded.width().max(16.0));
    let draw_h = (draw_w / aspect).min(padded.height().max(9.0));
    let final_w = draw_h * aspect;
    let frame_rect = Rect::from_center_size(padded.center(), vec2(final_w, draw_h));

    let painter = ui.painter();
    painter.rect_filled(frame_rect, 2.0, Color32::BLACK);
    if let Some(tex) = &state.texture {
        painter.image(
            tex.id(),
            frame_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    painter.rect_stroke(
        frame_rect,
        2.0,
        Stroke::new(1.0_f32, BORDER),
        StrokeKind::Outside,
    );

    if state.quality_half {
        let badge_rect =
            Rect::from_min_size(frame_rect.right_top() + vec2(-58.0, 8.0), vec2(50.0, 18.0));
        painter.rect_filled(badge_rect, 3.0, Color32::from_black_alpha(180));
        painter.rect_stroke(
            badge_rect,
            3.0,
            Stroke::new(1.0_f32, ACCENT_PINK),
            StrokeKind::Inside,
        );
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            "1/2 RES",
            egui::FontId::monospace(9.5),
            ACCENT_PINK,
        );
    }

    // 2. Transport bar directly underneath preview.
    let transport_rect = Rect::from_min_size(
        Pos2::new(total_rect.left(), preview_area_rect.bottom()),
        vec2(total_rect.width(), transport_height),
    );
    ui.painter().rect_filled(transport_rect, 0.0, BG_PANEL);
    ui.painter().line_segment(
        [transport_rect.left_top(), transport_rect.right_top()],
        Stroke::new(1.0_f32, BORDER),
    );

    let mut transport_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(transport_rect.shrink2(vec2(12.0, 4.0)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );

    // Scrubber row.
    let total_ticks = engine.total_duration().0.max(1);
    let mut frac = (current_ticks.0 as f64 / total_ticks as f64).clamp(0.0, 1.0) as f32;
    let scrub_rect = transport_ui.allocate_exact_size(
        vec2(transport_ui.available_width().max(60.0), 16.0),
        Sense::click_and_drag(),
    );
    if (scrub_rect.1.clicked() || scrub_rect.1.dragged())
        && let Some(pos) = scrub_rect.1.interact_pointer_pos()
    {
        let t = ((pos.x - scrub_rect.0.left()) / scrub_rect.0.width().max(1.0)).clamp(0.0, 1.0);
        frac = t;
        let seek_target = Ticks((f64::from(t) * total_ticks as f64).round() as i64);
        engine.seek_ticks(seek_target);
    }
    paint_sakura_scrubber(
        transport_ui.painter(),
        scrub_rect.0,
        frac,
        scrub_rect.1.hovered() || scrub_rect.1.dragged(),
    );

    transport_ui.add_space(4.0);

    // Controls row: Timecode | Transport Buttons | Volume + Fullscreen + Scale.
    let fps = engine.snapshot().fps;
    let tc_now = fps.format_timecode(engine.current_ticks());
    let tc_total = fps.format_timecode(engine.total_duration());

    let row_rect = transport_ui.available_rect_before_wrap();
    let row_y = row_rect.center().y.min(row_rect.top() + 14.0);

    // Left: timecode.
    transport_ui.painter().text(
        Pos2::new(row_rect.left(), row_y),
        Align2::LEFT_CENTER,
        format!("{tc_now} / {tc_total}"),
        egui::FontId::monospace(12.0),
        TEXT_PRIMARY,
    );

    // Center: transport buttons.
    let btn_size = vec2(28.0, 24.0);
    let total_btn_w = btn_size.x * 5.0 + 4.0 * 4.0;
    let center_rect = Rect::from_center_size(
        Pos2::new(row_rect.center().x, row_y),
        vec2(total_btn_w, 26.0),
    );
    let mut center_ui = transport_ui.new_child(
        egui::UiBuilder::new()
            .max_rect(center_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    center_ui.spacing_mut().item_spacing = vec2(4.0, 0.0);

    if transport_icon_button(
        &mut center_ui,
        btn_size,
        TransportIcon::StepBack,
        false,
        "Step Back",
    )
    .clicked()
    {
        engine.step_frames(-1);
    }
    if transport_icon_button(
        &mut center_ui,
        btn_size,
        TransportIcon::Rewind,
        false,
        "Rewind 1s",
    )
    .clicked()
    {
        let step =
            engine.snapshot().fps.num.max(1) as i64 / engine.snapshot().fps.den.max(1) as i64;
        engine.step_frames(-step.max(1));
    }
    let playing = engine.is_playing();
    if transport_icon_button(
        &mut center_ui,
        btn_size,
        if playing {
            TransportIcon::Pause
        } else {
            TransportIcon::Play
        },
        true,
        if playing {
            "Pause (Space)"
        } else {
            "Play (Space)"
        },
    )
    .clicked()
    {
        engine.toggle_play();
    }
    if transport_icon_button(
        &mut center_ui,
        btn_size,
        TransportIcon::StepForward,
        false,
        "Step Forward",
    )
    .clicked()
    {
        engine.step_frames(1);
    }
    let looped = engine.is_looped();
    if transport_icon_button(
        &mut center_ui,
        btn_size,
        TransportIcon::Loop,
        looped,
        "Toggle Loop",
    )
    .clicked()
    {
        engine.set_looped(!looped);
    }

    // Right: Mute + Volume slider + Fullscreen + Scale dropdown.
    let right_rect = Rect::from_min_max(
        Pos2::new(
            (row_rect.right() - 250.0).max(center_rect.right() + 8.0),
            row_y - 13.0,
        ),
        Pos2::new(row_rect.right(), row_y + 13.0),
    );
    let mut right_ui = transport_ui.new_child(
        egui::UiBuilder::new()
            .max_rect(right_rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    right_ui.spacing_mut().item_spacing = vec2(6.0, 0.0);

    let scale_label = state.scale_label();
    egui::ComboBox::from_id_salt("viewport_scale_combo")
        .width(56.0)
        .selected_text(scale_label)
        .show_ui(&mut right_ui, |ui| {
            for (pct, label) in [
                (50u32, "50%"),
                (75, "75%"),
                (100, "100%"),
                (150, "150%"),
                (0, "Fit"),
            ] {
                ui.selectable_value(&mut state.zoom_percent, pct, label);
            }
        });

    if transport_icon_button(
        &mut right_ui,
        vec2(24.0, 22.0),
        TransportIcon::Fullscreen,
        state.fullscreen,
        "Toggle Fullscreen",
    )
    .clicked()
    {
        state.fullscreen = !state.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(state.fullscreen));
    }

    right_ui.add_enabled_ui(!state.muted, |ui| {
        ui.spacing_mut().slider_width = 72.0;
        ui.add(egui::Slider::new(&mut state.volume, 0.0..=1.0).show_value(false));
    });

    if transport_icon_button(
        &mut right_ui,
        vec2(24.0, 22.0),
        if state.muted {
            TransportIcon::Muted
        } else {
            TransportIcon::Volume
        },
        state.muted,
        if state.muted { "Unmute" } else { "Mute" },
    )
    .clicked()
    {
        state.muted = !state.muted;
    }
}

fn paint_sakura_scrubber(painter: &egui::Painter, rect: Rect, frac: f32, active: bool) {
    let track_h = 4.0;
    let track_rect = Rect::from_center_size(rect.center(), vec2(rect.width(), track_h));
    painter.rect_filled(track_rect, 2.0, Color32::from_rgb(0x2a, 0x2a, 0x32));

    let fill_x = track_rect.left() + track_rect.width() * frac.clamp(0.0, 1.0);
    let fill_rect = Rect::from_min_max(track_rect.min, Pos2::new(fill_x, track_rect.max.y));
    painter.rect_filled(fill_rect, 2.0, ACCENT_PINK);

    let radius = if active { 6.0 } else { 4.8 };
    painter.circle_filled(
        Pos2::new(fill_x, track_rect.center().y),
        radius,
        ACCENT_PINK,
    );
    painter.circle_stroke(
        Pos2::new(fill_x, track_rect.center().y),
        radius,
        Stroke::new(1.0_f32, Color32::from_rgb(0x14, 0x14, 0x16)),
    );
}

#[derive(Copy, Clone)]
enum TransportIcon {
    StepBack,
    Rewind,
    Play,
    Pause,
    StepForward,
    Loop,
    Volume,
    Muted,
    Fullscreen,
}

fn transport_icon_button(
    ui: &mut egui::Ui,
    size: Vec2,
    icon: TransportIcon,
    accent: bool,
    tooltip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let bg = if accent {
            Color32::from_rgba_unmultiplied(0xe8, 0x8c, 0xa5, 42)
        } else if resp.hovered() {
            Color32::from_rgb(0x28, 0x28, 0x30)
        } else {
            Color32::from_rgb(0x1f, 0x1f, 0x25)
        };
        let border = if accent || resp.hovered() {
            ACCENT_PINK
        } else {
            BORDER
        };
        let fg = if accent { ACCENT_PINK } else { TEXT_PRIMARY };
        p.rect_filled(rect, 3.0, bg);
        p.rect_stroke(rect, 3.0, Stroke::new(1.0_f32, border), StrokeKind::Inside);

        let c = rect.center();
        let s = Stroke::new(1.4_f32, fg);
        match icon {
            TransportIcon::StepBack => {
                p.line_segment(
                    [
                        Pos2::new(c.x - 4.0, c.y - 4.5),
                        Pos2::new(c.x - 4.0, c.y + 4.5),
                    ],
                    s,
                );
                p.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(c.x + 4.0, c.y - 4.5),
                        Pos2::new(c.x - 2.0, c.y),
                        Pos2::new(c.x + 4.0, c.y + 4.5),
                    ],
                    fg,
                    Stroke::NONE,
                ));
            }
            TransportIcon::Rewind => {
                for ox in [-3.5_f32, 2.0] {
                    p.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(c.x + ox + 3.0, c.y - 4.0),
                            Pos2::new(c.x + ox - 2.5, c.y),
                            Pos2::new(c.x + ox + 3.0, c.y + 4.0),
                        ],
                        fg,
                        Stroke::NONE,
                    ));
                }
            }
            TransportIcon::Play => {
                p.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(c.x - 3.5, c.y - 5.0),
                        Pos2::new(c.x + 5.0, c.y),
                        Pos2::new(c.x - 3.5, c.y + 5.0),
                    ],
                    fg,
                    Stroke::NONE,
                ));
            }
            TransportIcon::Pause => {
                p.rect_filled(
                    Rect::from_center_size(Pos2::new(c.x - 2.8, c.y), vec2(2.6, 9.5)),
                    0.5,
                    fg,
                );
                p.rect_filled(
                    Rect::from_center_size(Pos2::new(c.x + 2.8, c.y), vec2(2.6, 9.5)),
                    0.5,
                    fg,
                );
            }
            TransportIcon::StepForward => {
                p.line_segment(
                    [
                        Pos2::new(c.x + 4.0, c.y - 4.5),
                        Pos2::new(c.x + 4.0, c.y + 4.5),
                    ],
                    s,
                );
                p.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(c.x - 4.0, c.y - 4.5),
                        Pos2::new(c.x + 2.0, c.y),
                        Pos2::new(c.x - 4.0, c.y + 4.5),
                    ],
                    fg,
                    Stroke::NONE,
                ));
            }
            TransportIcon::Loop => {
                let r = Rect::from_center_size(c, vec2(11.0, 7.0));
                p.rect_stroke(r, 2.5, s, StrokeKind::Inside);
                p.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(r.right() - 3.5, r.top() - 2.5),
                        Pos2::new(r.right() + 0.5, r.top()),
                        Pos2::new(r.right() - 3.5, r.top() + 2.5),
                    ],
                    fg,
                    Stroke::NONE,
                ));
            }
            TransportIcon::Volume | TransportIcon::Muted => {
                p.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(c.x - 5.0, c.y - 2.0),
                        Pos2::new(c.x - 2.5, c.y - 2.0),
                        Pos2::new(c.x + 0.5, c.y - 5.0),
                        Pos2::new(c.x + 0.5, c.y + 5.0),
                        Pos2::new(c.x - 2.5, c.y + 2.0),
                        Pos2::new(c.x - 5.0, c.y + 2.0),
                    ],
                    if matches!(icon, TransportIcon::Muted) {
                        TEXT_MUTED
                    } else {
                        fg
                    },
                    Stroke::NONE,
                ));
                if matches!(icon, TransportIcon::Muted) {
                    let xs = Stroke::new(1.4_f32, ACCENT_PINK);
                    p.line_segment(
                        [
                            Pos2::new(c.x + 2.0, c.y - 3.0),
                            Pos2::new(c.x + 6.0, c.y + 3.0),
                        ],
                        xs,
                    );
                    p.line_segment(
                        [
                            Pos2::new(c.x + 6.0, c.y - 3.0),
                            Pos2::new(c.x + 2.0, c.y + 3.0),
                        ],
                        xs,
                    );
                } else {
                    p.line_segment(
                        [
                            Pos2::new(c.x + 2.5, c.y - 3.0),
                            Pos2::new(c.x + 2.5, c.y + 3.0),
                        ],
                        s,
                    );
                    p.line_segment(
                        [
                            Pos2::new(c.x + 5.0, c.y - 4.5),
                            Pos2::new(c.x + 5.0, c.y + 4.5),
                        ],
                        s,
                    );
                }
            }
            TransportIcon::Fullscreen => {
                let r = Rect::from_center_size(c, vec2(10.0, 8.0));
                let l = 3.0;
                p.line_segment([r.left_top(), Pos2::new(r.left() + l, r.top())], s);
                p.line_segment([r.left_top(), Pos2::new(r.left(), r.top() + l)], s);
                p.line_segment([r.right_top(), Pos2::new(r.right() - l, r.top())], s);
                p.line_segment([r.right_top(), Pos2::new(r.right(), r.top() + l)], s);
                p.line_segment([r.left_bottom(), Pos2::new(r.left() + l, r.bottom())], s);
                p.line_segment([r.left_bottom(), Pos2::new(r.left(), r.bottom() - l)], s);
                p.line_segment([r.right_bottom(), Pos2::new(r.right() - l, r.bottom())], s);
                p.line_segment([r.right_bottom(), Pos2::new(r.right(), r.bottom() - l)], s);
            }
        }
    }
    resp.on_hover_text(tooltip)
}
