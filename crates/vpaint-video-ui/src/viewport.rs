//! Centered 16:9 preview viewport and transport bar with cached RGBA8 frame textures.

use egui::{
    Align2, Color32, ColorImage, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, vec2,
};
use vpaint_video_engine::PlaybackEngine;
use vpaint_video_model::Ticks;

use crate::theme::{
    ACCENT_PINK, BG_ROOT, BG_TOOLBAR, BG_TRACK, BORDER, TEXT_PRIMARY, selectable, small_button,
};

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

    // 2. Borderless flat transport bar directly underneath preview (`BG_TOOLBAR`).
    let transport_rect = Rect::from_min_size(
        Pos2::new(total_rect.left(), preview_area_rect.bottom()),
        vec2(total_rect.width(), transport_height),
    );
    ui.painter().rect_filled(transport_rect, 0.0, BG_TOOLBAR);

    let mut transport_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(transport_rect.shrink2(vec2(12.0, 5.0)))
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

    // Center: transport buttons using `vpaint` CornerButton / UnderlineSelect chips.
    let center_rect =
        Rect::from_center_size(Pos2::new(row_rect.center().x, row_y), vec2(250.0, 26.0));
    let mut center_ui = transport_ui.new_child(
        egui::UiBuilder::new()
            .max_rect(center_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    center_ui.spacing_mut().item_spacing = vec2(4.0, 0.0);

    if small_button(&mut center_ui, "|<")
        .on_hover_text("Step Back")
        .clicked()
    {
        engine.step_frames(-1);
    }
    if small_button(&mut center_ui, "<<")
        .on_hover_text("Rewind 1s")
        .clicked()
    {
        let step =
            engine.snapshot().fps.num.max(1) as i64 / engine.snapshot().fps.den.max(1) as i64;
        engine.step_frames(-step.max(1));
    }
    let playing = engine.is_playing();
    if selectable(&mut center_ui, true, if playing { "Pause" } else { "Play" })
        .on_hover_text(if playing {
            "Pause (Space)"
        } else {
            "Play (Space)"
        })
        .clicked()
    {
        engine.toggle_play();
    }
    if small_button(&mut center_ui, ">>")
        .on_hover_text("Step Forward")
        .clicked()
    {
        engine.step_frames(1);
    }
    let looped = engine.is_looped();
    if selectable(&mut center_ui, looped, "Loop")
        .on_hover_text("Toggle Loop")
        .clicked()
    {
        engine.set_looped(!looped);
    }

    // Right: Mute + Volume slider + Fullscreen + Scale dropdown.
    let right_rect = Rect::from_min_max(
        Pos2::new(
            (row_rect.right() - 290.0).max(center_rect.right() + 8.0),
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

    if selectable(&mut right_ui, state.fullscreen, "Full")
        .on_hover_text("Toggle Fullscreen")
        .clicked()
    {
        state.fullscreen = !state.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(state.fullscreen));
    }

    right_ui.add_enabled_ui(!state.muted, |ui| {
        ui.spacing_mut().slider_width = 72.0;
        ui.add(egui::Slider::new(&mut state.volume, 0.0..=1.0).show_value(false));
    });

    if selectable(
        &mut right_ui,
        state.muted,
        if state.muted { "Muted" } else { "Mute" },
    )
    .on_hover_text(if state.muted { "Unmute" } else { "Mute" })
    .clicked()
    {
        state.muted = !state.muted;
    }
}

fn paint_sakura_scrubber(painter: &egui::Painter, rect: Rect, frac: f32, active: bool) {
    let track_h = 4.0;
    let track_rect = Rect::from_center_size(rect.center(), vec2(rect.width(), track_h));
    painter.rect_filled(track_rect, 2.0, BG_TRACK);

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
        Stroke::new(1.0_f32, BG_TOOLBAR),
    );
}
