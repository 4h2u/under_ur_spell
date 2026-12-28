//! Multi-track NLE timeline panel with filmstrips, real waveform peaks, razor split, drag move, snapping, and red playhead.

use std::collections::HashMap;

use egui::{
    Align2, Color32, ColorImage, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, vec2,
};
use vpaint_video_engine::PlaybackEngine;
use vpaint_video_model::{
    ClipId, TIMEBASE_HZ, Ticks, TimelineCommand, TimelineSnapshot, TrackId, TrackKind,
};

use crate::theme::{
    ACCENT_PINK, AUDIO_BG, AUDIO_TINT, AUDIO_WAVE, BG_HEADER, BG_PANEL, BG_TIMELINE, BORDER,
    CLIP_VIDEO_BG, CLIP_VIDEO_BORDER, PLAYHEAD_RED, TEXT_MUTED, TEXT_PRIMARY,
};
use crate::tools::VideoTool;

const HEADER_WIDTH: f32 = 170.0;
const RULER_HEIGHT: f32 = 24.0;
const VIDEO_TRACK_HEIGHT: f32 = 54.0;
const AUDIO_TRACK_HEIGHT: f32 = 46.0;
const SNAP_THRESHOLD_PX: f32 = 10.0;

/// Interactive timeline UI state.
#[derive(Clone, Debug)]
pub struct TimelineUiState {
    pub selected_clip: Option<ClipId>,
    pub snap_enabled: bool,
    pub pixels_per_sec: f32,
    pub scroll_x: f32,
    pub drag_clip: Option<(ClipId, f32, Ticks)>,
}

impl Default for TimelineUiState {
    fn default() -> Self {
        Self {
            selected_clip: None,
            snap_enabled: true,
            pixels_per_sec: 10.0,
            scroll_x: 0.0,
            drag_clip: None,
        }
    }
}

/// Renders the timeline toolbar, time ruler, track headers, clips, waveforms, and red playhead.
/// Returns a status message when a user action mutates the timeline.
pub fn render_timeline(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    engine: &mut PlaybackEngine,
    state: &mut TimelineUiState,
    filmstrip_cache: &mut HashMap<ClipId, TextureHandle>,
    active_tool: VideoTool,
) -> Option<String> {
    let mut status = None;

    // 1. Toolbar row.
    if let Some(msg) = render_timeline_toolbar(ui, engine, state) {
        status = Some(msg);
    }

    let snap = engine.snapshot().clone();
    let total_secs = (snap.total_duration().as_seconds_f64() as f32).max(30.0) + 20.0;
    let content_width =
        (total_secs * state.pixels_per_sec).max(ui.available_width() - HEADER_WIDTH);

    // Order tracks: video tracks descending (V2, V1), then audio tracks ascending (A1, A2, A3).
    let display_tracks = compute_display_tracks(&snap);
    let total_tracks_height: f32 = display_tracks
        .iter()
        .map(|entry| {
            if entry.kind == TrackKind::Video {
                VIDEO_TRACK_HEIGHT
            } else {
                AUDIO_TRACK_HEIGHT
            }
        })
        .sum();

    let mut pending_cmds: Vec<TimelineCommand> = Vec::new();
    let mut snap_guide_x: Option<f32> = None;

    egui::ScrollArea::vertical()
        .id_salt("timeline_vertical_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let area_width = ui.available_width().max(HEADER_WIDTH + 200.0);
            let lane_viewport_w = (area_width - HEADER_WIDTH).max(100.0);
            let total_h = RULER_HEIGHT + total_tracks_height;

            let (full_rect, _) = ui.allocate_exact_size(vec2(area_width, total_h), Sense::hover());

            // Left column: track headers.
            let header_col_rect = Rect::from_min_size(full_rect.min, vec2(HEADER_WIDTH, total_h));
            ui.painter().rect_filled(header_col_rect, 0.0, BG_PANEL);

            // Corner above track headers.
            let corner_rect = Rect::from_min_size(full_rect.min, vec2(HEADER_WIDTH, RULER_HEIGHT));
            ui.painter().rect_filled(corner_rect, 0.0, BG_HEADER);
            ui.painter().line_segment(
                [corner_rect.left_bottom(), corner_rect.right_bottom()],
                Stroke::new(1.0_f32, BORDER),
            );
            ui.painter().text(
                corner_rect.left_center() + vec2(10.0, 0.0),
                Align2::LEFT_CENTER,
                "TRACKS",
                FontId::monospace(10.0),
                TEXT_MUTED,
            );

            // Right column: horizontal scroll region for ruler + track lanes.
            let lanes_rect = Rect::from_min_size(
                Pos2::new(full_rect.left() + HEADER_WIDTH, full_rect.top()),
                vec2(lane_viewport_w, total_h),
            );
            let mut lanes_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(lanes_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );

            let scroll_output = egui::ScrollArea::horizontal()
                .id_salt("timeline_horizontal_scroll")
                .horizontal_scroll_offset(state.scroll_x)
                .auto_shrink([false, false])
                .show(&mut lanes_ui, |ui| {
                    let (inner_rect, _) =
                        ui.allocate_exact_size(vec2(content_width, total_h), Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(inner_rect, 0.0, BG_TIMELINE);

                    // Ruler.
                    let ruler_rect =
                        Rect::from_min_size(inner_rect.min, vec2(content_width, RULER_HEIGHT));
                    let ruler_resp = ui.interact(
                        ruler_rect,
                        ui.id().with("timeline_ruler"),
                        Sense::click_and_drag(),
                    );
                    if (ruler_resp.clicked() || ruler_resp.dragged())
                        && let Some(pos) = ruler_resp.interact_pointer_pos()
                    {
                        let secs = ((pos.x - ruler_rect.left()) / state.pixels_per_sec).max(0.0);
                        engine.seek_ticks(Ticks(
                            (f64::from(secs) * TIMEBASE_HZ as f64).round() as i64
                        ));
                    }
                    paint_ruler(painter, ruler_rect, state.pixels_per_sec);

                    // Collect snap edges if snap enabled.
                    let snap_edges: Vec<Ticks> = if state.snap_enabled {
                        let mut edges = vec![Ticks::ZERO, engine.current_ticks()];
                        for i in 0..snap.clips.len() {
                            edges.push(snap.clips.clip_start[i]);
                            edges.push(snap.clips.clip_range(i).end());
                        }
                        edges
                    } else {
                        Vec::new()
                    };

                    // Track lanes & clips.
                    let mut y = inner_rect.top() + RULER_HEIGHT;
                    for entry in &display_tracks {
                        let h = if entry.kind == TrackKind::Video {
                            VIDEO_TRACK_HEIGHT
                        } else {
                            AUDIO_TRACK_HEIGHT
                        };
                        let lane_rect = Rect::from_min_size(
                            Pos2::new(inner_rect.left(), y),
                            vec2(content_width, h),
                        );
                        let lane_bg = if entry.kind == TrackKind::Audio {
                            Color32::from_rgb(0x13, 0x1a, 0x19)
                        } else {
                            BG_TIMELINE
                        };
                        painter.rect_filled(lane_rect, 0.0, lane_bg);
                        painter.line_segment(
                            [lane_rect.left_bottom(), lane_rect.right_bottom()],
                            Stroke::new(1.0_f32, BORDER),
                        );

                        // Clips on this track.
                        for clip_idx in 0..snap.clips.len() {
                            if snap.clips.clip_track[clip_idx] != entry.id {
                                continue;
                            }
                            let clip_id = snap.clips.clip_id[clip_idx];
                            let orig_start = snap.clips.clip_start[clip_idx];
                            let duration = snap.clips.clip_duration[clip_idx];
                            let gain = snap.clips.clip_gain[clip_idx];
                            let flags = snap.clips.clip_flags[clip_idx];
                            let meta = &snap.clips.clip_meta[clip_idx];

                            let is_dragging =
                                matches!(state.drag_clip, Some((id, _, _)) if id == clip_id);
                            let effective_start = if let Some((id, start_px, start_ticks)) =
                                state.drag_clip
                                && id == clip_id
                                && let Some(pointer_pos) = ctx.pointer_interact_pos()
                            {
                                let delta_secs = (pointer_pos.x - start_px) / state.pixels_per_sec;
                                let raw_ticks = (start_ticks.0 as f64
                                    + f64::from(delta_secs) * TIMEBASE_HZ as f64)
                                    .round()
                                    .max(0.0)
                                    as i64;
                                let (snapped, guide) = maybe_snap_ticks(
                                    Ticks(raw_ticks),
                                    duration,
                                    &snap_edges,
                                    state.pixels_per_sec,
                                );
                                if let Some(g) = guide {
                                    snap_guide_x = Some(
                                        inner_rect.left()
                                            + g.as_seconds_f64() as f32 * state.pixels_per_sec,
                                    );
                                }
                                snapped
                            } else {
                                orig_start
                            };

                            let x0 = inner_rect.left()
                                + (effective_start.as_seconds_f64() as f32) * state.pixels_per_sec;
                            let w = ((duration.as_seconds_f64() as f32) * state.pixels_per_sec)
                                .max(8.0);
                            let clip_rect =
                                Rect::from_min_size(Pos2::new(x0, y + 3.0), vec2(w, h - 6.0));

                            let selected = state.selected_clip == Some(clip_id);
                            let resp = ui.interact(
                                clip_rect,
                                ui.id()
                                    .with(("clip", clip_id.index(), clip_id.generation())),
                                Sense::click_and_drag(),
                            );

                            if entry.kind == TrackKind::Video {
                                let tex = filmstrip_cache.entry(clip_id).or_insert_with(|| {
                                    build_procedural_filmstrip(
                                        ctx,
                                        clip_id,
                                        &meta.name,
                                        meta.color_rgba,
                                    )
                                });
                                paint_video_clip(
                                    painter,
                                    clip_rect,
                                    tex,
                                    &meta.name,
                                    flags.has_vpaint_edit(),
                                    selected,
                                    is_dragging,
                                );
                            } else {
                                let peaks = engine.waveform_peaks(clip_id);
                                paint_audio_clip(
                                    painter,
                                    clip_rect,
                                    peaks,
                                    &meta.name,
                                    gain,
                                    selected,
                                    is_dragging,
                                );
                            }

                            if resp.clicked() {
                                state.selected_clip = Some(clip_id);
                                if active_tool == VideoTool::Razor
                                    && let Some(pos) = resp.interact_pointer_pos()
                                {
                                    let click_secs = ((pos.x - inner_rect.left())
                                        / state.pixels_per_sec)
                                        .max(0.0);
                                    let at =
                                        Ticks((f64::from(click_secs) * TIMEBASE_HZ as f64).round()
                                            as i64);
                                    if at > orig_start && at < orig_start.saturating_add(duration) {
                                        pending_cmds
                                            .push(TimelineCommand::SplitClip { clip: clip_id, at });
                                        status = Some(format!(
                                            "Split '{}' at {}",
                                            meta.name,
                                            snap.fps.format_timecode(at)
                                        ));
                                    }
                                }
                            }

                            if active_tool == VideoTool::Select {
                                if resp.drag_started()
                                    && let Some(pos) = resp.interact_pointer_pos()
                                {
                                    state.selected_clip = Some(clip_id);
                                    state.drag_clip = Some((clip_id, pos.x, orig_start));
                                }
                                if resp.drag_stopped() && is_dragging {
                                    if effective_start != orig_start {
                                        pending_cmds.push(TimelineCommand::MoveClip {
                                            clip: clip_id,
                                            target_track: entry.id,
                                            new_start: effective_start,
                                        });
                                        status = Some(format!(
                                            "Moved '{}' to {}",
                                            meta.name,
                                            snap.fps.format_timecode(effective_start)
                                        ));
                                    }
                                    state.drag_clip = None;
                                }
                            }
                        }

                        // Transition markers on this track.
                        for tr in &snap.transitions {
                            if tr.track != entry.id {
                                continue;
                            }
                            if let Some(from_idx) = snap.clips.find_index(tr.from_clip) {
                                let cut_x = inner_rect.left()
                                    + (snap.clips.clip_range(from_idx).end().as_seconds_f64()
                                        as f32)
                                        * state.pixels_per_sec;
                                let mid_y = y + h * 0.5;
                                let d = 6.0;
                                painter.add(egui::Shape::convex_polygon(
                                    vec![
                                        Pos2::new(cut_x, mid_y - d),
                                        Pos2::new(cut_x + d, mid_y),
                                        Pos2::new(cut_x, mid_y + d),
                                        Pos2::new(cut_x - d, mid_y),
                                    ],
                                    ACCENT_PINK,
                                    Stroke::new(1.0_f32, Color32::from_rgb(0x14, 0x14, 0x16)),
                                ));
                            }
                        }

                        y += h;
                    }

                    // Snap guide line while dragging.
                    if let Some(gx) = snap_guide_x {
                        painter.line_segment(
                            [
                                Pos2::new(gx, inner_rect.top() + RULER_HEIGHT),
                                Pos2::new(gx, inner_rect.bottom()),
                            ],
                            Stroke::new(1.0_f32, ACCENT_PINK),
                        );
                    }

                    // Red vertical playhead line + diamond/pentagon handle.
                    let playhead_secs = engine.current_ticks().as_seconds_f64() as f32;
                    let ph_x = inner_rect.left() + playhead_secs * state.pixels_per_sec;
                    painter.line_segment(
                        [
                            Pos2::new(ph_x, inner_rect.top() + 8.0),
                            Pos2::new(ph_x, inner_rect.bottom()),
                        ],
                        Stroke::new(1.5_f32, PLAYHEAD_RED),
                    );
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            Pos2::new(ph_x - 6.0, inner_rect.top() + 2.0),
                            Pos2::new(ph_x + 6.0, inner_rect.top() + 2.0),
                            Pos2::new(ph_x + 6.0, inner_rect.top() + 9.0),
                            Pos2::new(ph_x, inner_rect.top() + 16.0),
                            Pos2::new(ph_x - 6.0, inner_rect.top() + 9.0),
                        ],
                        PLAYHEAD_RED,
                        Stroke::new(1.0_f32, Color32::from_rgb(0x28, 0x10, 0x10)),
                    ));
                });

            state.scroll_x = scroll_output.state.offset.x;

            // Render left track headers over exact vertical coordinates.
            let mut hy = full_rect.top() + RULER_HEIGHT;
            for entry in &display_tracks {
                let h = if entry.kind == TrackKind::Video {
                    VIDEO_TRACK_HEIGHT
                } else {
                    AUDIO_TRACK_HEIGHT
                };
                let row_rect =
                    Rect::from_min_size(Pos2::new(full_rect.left(), hy), vec2(HEADER_WIDTH, h));
                if let Some(cmd) = render_track_header(ui, row_rect, entry) {
                    pending_cmds.push(cmd);
                }
                hy += h;
            }

            // Separator between headers and lanes.
            ui.painter().line_segment(
                [header_col_rect.right_top(), header_col_rect.right_bottom()],
                Stroke::new(1.0_f32, BORDER),
            );
        });

    // Clear stale drag state if mouse was released outside clip bounds.
    if state.drag_clip.is_some() && !ctx.input(|i| i.pointer.any_down()) {
        state.drag_clip = None;
    }

    for cmd in pending_cmds {
        if let Err(err) = engine.execute(cmd) {
            status = Some(format!("Edit rejected: {err}"));
        }
    }

    status
}

fn render_timeline_toolbar(
    ui: &mut egui::Ui,
    engine: &mut PlaybackEngine,
    state: &mut TimelineUiState,
) -> Option<String> {
    let mut status = None;

    let toolbar_rect = ui
        .allocate_exact_size(vec2(ui.available_width().max(120.0), 28.0), Sense::hover())
        .0;
    ui.painter().rect_filled(toolbar_rect, 0.0, BG_HEADER);
    ui.painter().line_segment(
        [toolbar_rect.left_bottom(), toolbar_rect.right_bottom()],
        Stroke::new(1.0_f32, BORDER),
    );

    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(toolbar_rect.shrink2(vec2(8.0, 2.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    bar.spacing_mut().item_spacing = vec2(6.0, 0.0);

    bar.menu_button("+", |ui| {
        if ui.button("Add Video Track").clicked() {
            let n = engine.snapshot().video_track_count() + 1;
            let _ = engine.execute(TimelineCommand::AddTrack {
                kind: TrackKind::Video,
                name: format!("Video {n}"),
            });
            status = Some(format!("Added Video track V{n}"));
            ui.close_menu();
        }
        if ui.button("Add Audio Track").clicked() {
            let n = engine.snapshot().audio_track_count() + 1;
            let _ = engine.execute(TimelineCommand::AddTrack {
                kind: TrackKind::Audio,
                name: format!("Audio {n}"),
            });
            status = Some(format!("Added Audio track A{n}"));
            ui.close_menu();
        }
    })
    .response
    .on_hover_text("Add track");

    bar.separator();

    // Track controls badge.
    bar.label(
        egui::RichText::new("M / S / L")
            .size(10.0)
            .monospace()
            .color(TEXT_MUTED),
    );

    bar.separator();

    // Snap toggle.
    let snap_btn = bar.add(
        egui::Button::new(
            egui::RichText::new(if state.snap_enabled {
                "Snap ON"
            } else {
                "Snap OFF"
            })
            .size(11.0)
            .color(if state.snap_enabled {
                ACCENT_PINK
            } else {
                TEXT_MUTED
            }),
        )
        .stroke(Stroke::new(
            1.0_f32,
            if state.snap_enabled {
                ACCENT_PINK
            } else {
                BORDER
            },
        ))
        .fill(if state.snap_enabled {
            Color32::from_rgba_unmultiplied(0xe8, 0x8c, 0xa5, 28)
        } else {
            BG_PANEL
        }),
    );
    if snap_btn.on_hover_text("Toggle magnetic snapping").clicked() {
        state.snap_enabled = !state.snap_enabled;
        status = Some(if state.snap_enabled {
            "Snap enabled".to_owned()
        } else {
            "Snap disabled".to_owned()
        });
    }

    bar.separator();

    // Timeline Zoom slider.
    bar.label(egui::RichText::new("Zoom").size(11.0).color(TEXT_MUTED));
    if bar.small_button("-").clicked() {
        state.pixels_per_sec = (state.pixels_per_sec - 4.0).clamp(4.0, 80.0);
    }
    bar.spacing_mut().slider_width = 100.0;
    bar.add(egui::Slider::new(&mut state.pixels_per_sec, 4.0..=80.0).show_value(false));
    if bar.small_button("+").clicked() {
        state.pixels_per_sec = (state.pixels_per_sec + 4.0).clamp(4.0, 80.0);
    }
    bar.label(
        egui::RichText::new(format!("{:.0} px/s", state.pixels_per_sec))
            .size(10.0)
            .monospace()
            .color(TEXT_MUTED),
    );

    bar.separator();

    // Undo / Redo.
    if bar
        .add_enabled(
            engine.can_undo(),
            egui::Button::new(egui::RichText::new("Undo").size(11.0)),
        )
        .on_hover_text("Undo (Ctrl+Z)")
        .clicked()
        && engine.undo()
    {
        status = Some("Undid last action".to_owned());
    }
    if bar
        .add_enabled(
            engine.can_redo(),
            egui::Button::new(egui::RichText::new("Redo").size(11.0)),
        )
        .on_hover_text("Redo (Ctrl+Y)")
        .clicked()
        && engine.redo()
    {
        status = Some("Redid action".to_owned());
    }

    status
}

struct DisplayTrack {
    id: TrackId,
    kind: TrackKind,
    badge: String,
    name: String,
    muted: bool,
    solo: bool,
    locked: bool,
}

fn compute_display_tracks(snap: &TimelineSnapshot) -> Vec<DisplayTrack> {
    let mut video = Vec::new();
    let mut audio = Vec::new();
    for trk in &snap.tracks {
        if trk.kind == TrackKind::Video {
            video.push(trk);
        } else {
            audio.push(trk);
        }
    }

    let mut out = Vec::with_capacity(snap.tracks.len());
    let vcount = video.len();
    for (idx, trk) in video.into_iter().enumerate() {
        out.push(DisplayTrack {
            id: trk.id,
            kind: trk.kind,
            badge: format!("V{}", vcount - idx),
            name: trk.name.clone(),
            muted: trk.muted,
            solo: trk.solo,
            locked: trk.locked,
        });
    }
    for (idx, trk) in audio.into_iter().enumerate() {
        out.push(DisplayTrack {
            id: trk.id,
            kind: trk.kind,
            badge: format!("A{}", idx + 1),
            name: trk.name.clone(),
            muted: trk.muted,
            solo: trk.solo,
            locked: trk.locked,
        });
    }
    out
}

fn render_track_header(
    ui: &mut egui::Ui,
    rect: Rect,
    track: &DisplayTrack,
) -> Option<TimelineCommand> {
    let painter = ui.painter();
    let bg = if track.kind == TrackKind::Audio {
        Color32::from_rgb(0x16, 0x20, 0x1f)
    } else {
        BG_PANEL
    };
    painter.rect_filled(rect, 0.0, bg);
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0_f32, BORDER),
    );

    let badge_color = if track.kind == TrackKind::Audio {
        AUDIO_WAVE
    } else {
        ACCENT_PINK
    };
    let badge_rect = Rect::from_min_size(rect.left_top() + vec2(8.0, 6.0), vec2(26.0, 18.0));
    painter.rect_filled(badge_rect, 2.0, Color32::from_rgb(0x23, 0x23, 0x2a));
    painter.rect_stroke(
        badge_rect,
        2.0,
        Stroke::new(1.0_f32, badge_color),
        StrokeKind::Inside,
    );
    painter.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        &track.badge,
        FontId::monospace(10.0),
        badge_color,
    );

    painter.text(
        Pos2::new(badge_rect.right() + 6.0, badge_rect.center().y),
        Align2::LEFT_CENTER,
        &track.name,
        FontId::proportional(11.0),
        TEXT_PRIMARY,
    );

    let mut header_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(rect.left() + 8.0, rect.bottom() - 22.0),
                Pos2::new(rect.right() - 8.0, rect.bottom() - 4.0),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    header_ui.spacing_mut().item_spacing = vec2(4.0, 0.0);

    let mut cmd = None;
    if flag_chip(
        &mut header_ui,
        "M",
        track.muted,
        Color32::from_rgb(0xd9, 0x77, 0x57),
    )
    .clicked()
    {
        cmd = Some(TimelineCommand::SetTrackFlags {
            track: track.id,
            muted: Some(!track.muted),
            solo: None,
            locked: None,
        });
    }
    if flag_chip(&mut header_ui, "S", track.solo, AUDIO_WAVE).clicked() {
        cmd = Some(TimelineCommand::SetTrackFlags {
            track: track.id,
            muted: None,
            solo: Some(!track.solo),
            locked: None,
        });
    }
    if flag_chip(&mut header_ui, "L", track.locked, ACCENT_PINK).clicked() {
        cmd = Some(TimelineCommand::SetTrackFlags {
            track: track.id,
            muted: None,
            solo: None,
            locked: Some(!track.locked),
        });
    }
    cmd
}

fn flag_chip(ui: &mut egui::Ui, label: &str, active: bool, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(19.0, 16.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let bg = if active {
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 60)
        } else if resp.hovered() {
            Color32::from_rgb(0x2b, 0x2b, 0x33)
        } else {
            Color32::from_rgb(0x20, 0x20, 0x26)
        };
        let border = if active { color } else { BORDER };
        p.rect_filled(rect, 2.0, bg);
        p.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, border), StrokeKind::Inside);
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(9.5),
            if active { color } else { TEXT_MUTED },
        );
    }
    resp
}

fn paint_ruler(painter: &egui::Painter, rect: Rect, px_per_sec: f32) {
    painter.rect_filled(rect, 0.0, BG_HEADER);
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0_f32, BORDER),
    );

    let major_step_secs = if px_per_sec >= 40.0 {
        2
    } else if px_per_sec >= 18.0 {
        5
    } else if px_per_sec >= 9.0 {
        15
    } else {
        30
    };
    let minor_subdivisions = 5;
    let total_secs = (rect.width() / px_per_sec).ceil() as i64;

    let mut sec = 0i64;
    while sec <= total_secs {
        let x = rect.left() + (sec as f32) * px_per_sec;
        painter.line_segment(
            [
                Pos2::new(x, rect.bottom() - 8.0),
                Pos2::new(x, rect.bottom()),
            ],
            Stroke::new(1.0_f32, TEXT_MUTED),
        );
        let hh = sec / 3600;
        let mm = (sec % 3600) / 60;
        let ss = sec % 60;
        painter.text(
            Pos2::new(x + 3.0, rect.top() + 3.0),
            Align2::LEFT_TOP,
            format!("{hh:02}:{mm:02}:{ss:02}"),
            FontId::monospace(9.5),
            TEXT_MUTED,
        );

        for sub in 1..minor_subdivisions {
            let sub_x =
                x + (major_step_secs as f32 * sub as f32 / minor_subdivisions as f32) * px_per_sec;
            if sub_x > rect.right() {
                break;
            }
            painter.line_segment(
                [
                    Pos2::new(sub_x, rect.bottom() - 4.0),
                    Pos2::new(sub_x, rect.bottom()),
                ],
                Stroke::new(1.0_f32, BORDER),
            );
        }
        sec += major_step_secs;
    }
}

fn paint_video_clip(
    painter: &egui::Painter,
    rect: Rect,
    filmstrip: &TextureHandle,
    name: &str,
    has_vpaint_edit: bool,
    selected: bool,
    dragging: bool,
) {
    let rounding = 3.0;
    painter.rect_filled(rect, rounding, CLIP_VIDEO_BG);

    // Tile filmstrip thumbnail horizontally across the clip interior.
    let inner = rect.shrink(1.0);
    let tile_aspect = 160.0_f32 / 32.0;
    let tile_w = (inner.height() * tile_aspect).max(80.0);
    let u_max = (inner.width() / tile_w).min(1.0);
    painter.image(
        filmstrip.id(),
        inner,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(u_max, 1.0)),
        if dragging {
            Color32::from_white_alpha(190)
        } else {
            Color32::WHITE
        },
    );

    // Translucent bottom bar for clip filename legibility.
    let label_h = 16.0_f32.min(rect.height());
    let label_rect = Rect::from_min_max(
        Pos2::new(inner.left(), inner.bottom() - label_h),
        inner.right_bottom(),
    );
    painter.rect_filled(label_rect, 0.0, Color32::from_black_alpha(170));
    painter.with_clip_rect(label_rect).text(
        Pos2::new(label_rect.left() + 5.0, label_rect.center().y),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(10.5),
        TEXT_PRIMARY,
    );

    if has_vpaint_edit && rect.width() > 36.0 {
        let vp_rect = Rect::from_min_size(rect.right_top() + vec2(-24.0, 3.0), vec2(21.0, 13.0));
        painter.rect_filled(vp_rect, 2.0, ACCENT_PINK);
        painter.text(
            vp_rect.center(),
            Align2::CENTER_CENTER,
            "VP",
            FontId::monospace(8.5),
            Color32::from_rgb(0x14, 0x14, 0x16),
        );
    }

    let stroke = if selected {
        Stroke::new(2.0_f32, ACCENT_PINK)
    } else {
        Stroke::new(1.0_f32, CLIP_VIDEO_BORDER)
    };
    painter.rect_stroke(rect, rounding, stroke, StrokeKind::Inside);
}

fn paint_audio_clip(
    painter: &egui::Painter,
    rect: Rect,
    peaks: &[vpaint_video_audio::Peak],
    name: &str,
    gain: f32,
    selected: bool,
    dragging: bool,
) {
    let rounding = 3.0;
    let fill = if dragging {
        Color32::from_rgba_unmultiplied(AUDIO_BG.r(), AUDIO_BG.g(), AUDIO_BG.b(), 190)
    } else {
        AUDIO_BG
    };
    painter.rect_filled(rect, rounding, fill);

    // Center baseline.
    let mid_y = rect.center().y + 3.0;
    painter.line_segment(
        [
            Pos2::new(rect.left() + 1.0, mid_y),
            Pos2::new(rect.right() - 1.0, mid_y),
        ],
        Stroke::new(1.0_f32, AUDIO_TINT),
    );

    // Real waveform min/max vertical bars from engine peaks.
    if !peaks.is_empty() && rect.width() >= 4.0 {
        let usable_w = (rect.width() - 4.0).max(1.0);
        let half_h = ((rect.height() - 18.0) * 0.5).max(4.0);
        let bar_step = 2.0_f32;
        let bar_count = (usable_w / bar_step).floor().max(1.0) as usize;
        let gain_scale = gain.clamp(0.0, 2.0);
        let wave_clip = painter.with_clip_rect(rect.shrink(1.0));

        for b in 0..bar_count {
            let i0 = (b * peaks.len()) / bar_count;
            let i1 = (((b + 1) * peaks.len()) / bar_count)
                .max(i0 + 1)
                .min(peaks.len());
            let mut min_v = 0.0_f32;
            let mut max_v = 0.0_f32;
            for p in &peaks[i0..i1] {
                min_v = min_v.min(p.min);
                max_v = max_v.max(p.max);
            }
            let x = rect.left() + 2.0 + (b as f32) * bar_step;
            let y_top =
                (mid_y - (max_v * gain_scale).clamp(-1.0, 1.0) * half_h).max(rect.top() + 13.0);
            let y_bot =
                (mid_y - (min_v * gain_scale).clamp(-1.0, 1.0) * half_h).min(rect.bottom() - 2.0);
            wave_clip.line_segment(
                [Pos2::new(x, y_top), Pos2::new(x, y_bot.max(y_top + 1.0))],
                Stroke::new(1.2_f32, AUDIO_WAVE),
            );
        }
    }

    // Clip name at top-left.
    painter.with_clip_rect(rect.shrink(2.0)).text(
        Pos2::new(rect.left() + 5.0, rect.top() + 2.0),
        Align2::LEFT_TOP,
        name,
        FontId::proportional(10.0),
        Color32::from_rgb(0xc8, 0xe8, 0xe2),
    );

    let stroke = if selected {
        Stroke::new(2.0_f32, ACCENT_PINK)
    } else {
        Stroke::new(1.0_f32, AUDIO_TINT)
    };
    painter.rect_stroke(rect, rounding, stroke, StrokeKind::Inside);
}

fn maybe_snap_ticks(
    candidate: Ticks,
    duration: Ticks,
    edges: &[Ticks],
    px_per_sec: f32,
) -> (Ticks, Option<Ticks>) {
    if edges.is_empty() {
        return (candidate, None);
    }
    let threshold_ticks = ((SNAP_THRESHOLD_PX / px_per_sec.max(1.0)) * TIMEBASE_HZ as f32) as i64;
    let mut best_dist = threshold_ticks + 1;
    let mut best_start = candidate;
    let mut guide = None;

    for &edge in edges {
        let d_start = (candidate.0 - edge.0).abs();
        if d_start < best_dist {
            best_dist = d_start;
            best_start = edge;
            guide = Some(edge);
        }
        let cand_end = candidate.saturating_add(duration);
        let d_end = (cand_end.0 - edge.0).abs();
        if d_end < best_dist && edge.0 >= duration.0 {
            best_dist = d_end;
            best_start = edge.saturating_sub(duration);
            guide = Some(edge);
        }
    }
    (best_start, guide)
}

/// Generates a crisp procedural filmstrip texture lazily cached per clip.
fn build_procedural_filmstrip(
    ctx: &egui::Context,
    clip_id: ClipId,
    name: &str,
    base_rgba: [u8; 4],
) -> TextureHandle {
    let w = 160usize;
    let h = 32usize;
    let frames = 4usize;
    let frame_w = w / frames;
    let lower = name.to_ascii_lowercase();
    let (r0, g0, b0) = if lower.contains("lake") {
        (36i32, 96i32, 132i32)
    } else if lower.contains("drone") {
        (46i32, 92i32, 98i32)
    } else if lower.contains("scenic") || lower.contains("intro") {
        (98i32, 74i32, 96i32)
    } else {
        (
            i32::from(base_rgba[0]) / 2,
            i32::from(base_rgba[1]) / 2,
            i32::from(base_rgba[2]) / 2,
        )
    };

    let mut pixels = vec![0u8; w * h * 4];
    for y in 0..h {
        let fy = y as f32 / (h - 1) as f32;
        for x in 0..w {
            let f_idx = x / frame_w;
            let lx = x % frame_w;
            let idx = (y * w + x) * 4;

            if lx == 0 || y == 0 || y == h - 1 {
                pixels[idx] = 20;
                pixels[idx + 1] = 22;
                pixels[idx + 2] = 26;
                pixels[idx + 3] = 255;
                continue;
            }

            let horizon =
                0.52 + 0.08 * ((lx as f32 / frame_w as f32) * 5.0 + f_idx as f32 * 0.9).sin();
            let shade = if fy < horizon {
                1.18 - fy * 0.55
            } else {
                0.72 - (fy - horizon) * 0.65
            };
            let accent = ((f_idx as f32) * 0.06) + 0.92;
            let r = (r0 as f32 * shade * accent + (1.0 - fy) * 28.0).clamp(0.0, 255.0) as u8;
            let g = (g0 as f32 * shade * accent + (1.0 - fy) * 22.0).clamp(0.0, 255.0) as u8;
            let b = (b0 as f32 * shade * accent + (1.0 - fy) * 34.0).clamp(0.0, 255.0) as u8;
            pixels[idx] = r;
            pixels[idx + 1] = g;
            pixels[idx + 2] = b;
            pixels[idx + 3] = 255;
        }
    }

    let img = ColorImage::from_rgba_unmultiplied([w, h], &pixels);
    ctx.load_texture(
        format!("filmstrip_{}_{}", clip_id.index(), clip_id.generation()),
        img,
        TextureOptions::LINEAR,
    )
}
