//! Collapsible right clip Inspector panel with opacity, gain, effects list, and live vpaint edit linking.

use std::path::Path;

use egui::{Color32, Pos2, Stroke};
use vpaint_video_engine::PlaybackEngine;
use vpaint_video_model::{ClipId, TimelineCommand};

use crate::theme::{ACCENT_PINK, BG_PANEL, BORDER, TEXT_MUTED, TEXT_PRIMARY};

/// Action emitted by [`render_inspector`] after a user interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectorAction {
    /// Informational or error message for the status bar.
    Status(String),
    /// User clicked "Edit in vpaint" and linked the clip; caller may launch `vpaint`.
    SpawnVpaint {
        clip_id: ClipId,
        document_path: String,
        status: String,
    },
}

/// Renders the right clip Inspector panel and returns an optional action on user edits.
pub fn render_inspector(
    ui: &mut egui::Ui,
    engine: &mut PlaybackEngine,
    selected_clip: Option<ClipId>,
    ipc_socket_path: Option<&Path>,
) -> Option<InspectorAction> {
    let mut action = None;

    ui.set_min_width(240.0);
    ui.painter().rect_filled(ui.max_rect(), 0.0, BG_PANEL);

    ui.add_space(6.0);
    ui.label(
        egui::RichText::new("INSPECTOR インスペクタ")
            .size(12.0)
            .strong()
            .color(TEXT_PRIMARY),
    );
    let line_y = ui.cursor().top() + 2.0;
    let rect = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), line_y),
            Pos2::new(rect.right(), line_y),
        ],
        Stroke::new(1.5_f32, ACCENT_PINK),
    );
    ui.add_space(8.0);

    let Some(clip_id) = selected_clip else {
        ui.label(
            egui::RichText::new("Select a clip on the timeline to inspect properties.")
                .size(11.0)
                .color(TEXT_MUTED),
        );
        return None;
    };

    let (
        name,
        track_label,
        media_label,
        start_tc,
        dur_tc,
        mut opacity,
        mut gain,
        effects,
        vpaint_link,
    ) = {
        let snap = engine.snapshot();
        let Some(idx) = snap.clips.find_index(clip_id) else {
            ui.label(egui::RichText::new("Selected clip is no longer present.").color(TEXT_MUTED));
            return None;
        };
        let track_id = snap.clips.clip_track[idx];
        let media_id = snap.clips.clip_media[idx];
        let track_label = snap
            .track(track_id)
            .map_or_else(|| format!("{track_id}"), |t| t.name.clone());
        let media_label = snap.media(media_id).map_or_else(
            || format!("{media_id}"),
            |m| {
                if m.width > 0 && m.height > 0 {
                    format!("{} ({}×{})", m.name, m.width, m.height)
                } else {
                    m.name.clone()
                }
            },
        );
        let start_tc = snap.fps.format_timecode(snap.clips.clip_start[idx]);
        let dur_tc = snap.fps.format_timecode(snap.clips.clip_duration[idx]);
        let meta = &snap.clips.clip_meta[idx];
        (
            meta.name.clone(),
            track_label,
            media_label,
            start_tc,
            dur_tc,
            snap.clips.clip_opacity[idx],
            snap.clips.clip_gain[idx],
            meta.effects.clone(),
            meta.vpaint_link.clone(),
        )
    };

    egui::Grid::new("inspector_meta_grid")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new("Clip").size(11.0).color(TEXT_MUTED));
            ui.label(
                egui::RichText::new(&name)
                    .size(11.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.end_row();

            ui.label(egui::RichText::new("Track").size(11.0).color(TEXT_MUTED));
            ui.label(
                egui::RichText::new(&track_label)
                    .size(11.0)
                    .color(TEXT_PRIMARY),
            );
            ui.end_row();

            ui.label(egui::RichText::new("Media").size(11.0).color(TEXT_MUTED));
            ui.label(
                egui::RichText::new(&media_label)
                    .size(11.0)
                    .color(TEXT_PRIMARY),
            );
            ui.end_row();

            ui.label(egui::RichText::new("Start").size(11.0).color(TEXT_MUTED));
            ui.label(
                egui::RichText::new(&start_tc)
                    .size(11.0)
                    .monospace()
                    .color(TEXT_PRIMARY),
            );
            ui.end_row();

            ui.label(egui::RichText::new("Duration").size(11.0).color(TEXT_MUTED));
            ui.label(
                egui::RichText::new(&dur_tc)
                    .size(11.0)
                    .monospace()
                    .color(TEXT_PRIMARY),
            );
            ui.end_row();
        });

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(4.0);

    ui.label(egui::RichText::new("Opacity").size(11.0).color(TEXT_MUTED));
    let op_resp = ui.add(
        egui::Slider::new(&mut opacity, 0.0..=1.0)
            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
    );
    if op_resp.changed()
        && let Err(err) = engine.execute(TimelineCommand::SetClipOpacity {
            clip: clip_id,
            opacity,
        })
    {
        action = Some(InspectorAction::Status(format!(
            "Opacity update failed: {err}"
        )));
    }

    ui.add_space(6.0);
    ui.label(egui::RichText::new("Gain").size(11.0).color(TEXT_MUTED));
    let gain_resp = ui.add(
        egui::Slider::new(&mut gain, 0.0..=2.0)
            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
    );
    if gain_resp.changed()
        && let Err(err) = engine.execute(TimelineCommand::SetClipGain {
            clip: clip_id,
            gain,
        })
    {
        action = Some(InspectorAction::Status(format!(
            "Gain update failed: {err}"
        )));
    }

    ui.add_space(10.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new("EFFECTS エフェクト")
            .size(10.5)
            .strong()
            .color(TEXT_MUTED),
    );
    if effects.is_empty() {
        ui.label(
            egui::RichText::new("No effects applied.")
                .size(11.0)
                .color(TEXT_MUTED),
        );
    } else {
        for fx in &effects {
            ui.label(
                egui::RichText::new(format!(
                    "• {} ({})",
                    fx.id,
                    if fx.enabled { "on" } else { "off" }
                ))
                .size(11.0)
                .color(TEXT_PRIMARY),
            );
        }
    }

    ui.add_space(12.0);
    ui.separator();
    ui.add_space(6.0);
    ui.label(
        egui::RichText::new("VPAINT ROUND-TRIP")
            .size(10.5)
            .strong()
            .color(TEXT_MUTED),
    );
    if let Some(link) = &vpaint_link {
        ui.label(
            egui::RichText::new(format!(
                "Linked v{} · {}",
                link.document_version, link.document_path
            ))
            .size(10.5)
            .monospace()
            .color(ACCENT_PINK),
        );
    } else {
        ui.label(
            egui::RichText::new("Not linked to a vpaint document.")
                .size(10.5)
                .color(TEXT_MUTED),
        );
    }
    ui.add_space(6.0);

    let edit_btn = egui::Button::new(
        egui::RichText::new("Edit in vpaint")
            .size(11.5)
            .strong()
            .color(Color32::from_rgb(0x14, 0x14, 0x16)),
    )
    .fill(ACCENT_PINK)
    .stroke(Stroke::new(1.0_f32, BORDER))
    .min_size(egui::vec2(ui.available_width(), 26.0));
    if ui.add(edit_btn).clicked() {
        let doc_path = format!("vpaint://{name}.vpaint");
        match request_and_apply_vpaint_link(engine, clip_id, &doc_path) {
            Ok(version) => {
                action = Some(InspectorAction::SpawnVpaint {
                    clip_id,
                    document_path: doc_path,
                    status: format!("Linked '{name}' to vpaint document v{version}"),
                });
            }
            Err(err) => {
                action = Some(InspectorAction::Status(format!(
                    "Edit in vpaint failed: {err}"
                )));
            }
        }
    }

    ui.add_space(6.0);
    let ipc_label = if let Some(path) = ipc_socket_path {
        format!("IPC: {}", path.display())
    } else {
        "IPC: offline".to_owned()
    };
    ui.label(egui::RichText::new(ipc_label).size(10.0).monospace().color(
        if ipc_socket_path.is_some() {
            ACCENT_PINK
        } else {
            TEXT_MUTED
        },
    ));

    action
}

/// Requests a live `vpaint` edit link for `clip_id` and executes `TimelineCommand::LinkVpaintEdit`.
pub fn request_and_apply_vpaint_link(
    engine: &mut PlaybackEngine,
    clip_id: ClipId,
    document_path: &str,
) -> Result<u64, String> {
    let cmd = engine
        .session()
        .request_edit_link(engine.snapshot(), clip_id, document_path)
        .map_err(|e| e.to_string())?;
    let version = match &cmd {
        TimelineCommand::LinkVpaintEdit { link, .. } => link.document_version,
        _ => 1,
    };
    engine.execute(cmd).map_err(|e| e.to_string())?;
    Ok(version)
}
