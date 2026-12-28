//! Collapsible right clip Inspector panel styled with the complete `vpaint` design system.

use std::path::Path;

use vpaint_video_engine::PlaybackEngine;
use vpaint_video_model::{ClipId, EffectInstance, TimelineCommand};

use crate::theme::{
    CornerButton, accent_color, active_theme, jp_heading, muted_text_color, small_button,
    surface_fill, text_color, tool_group_heading,
};

/// Action emitted by [`render_inspector`] after a user interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectorAction {
    /// Informational or error message for the status bar.
    Status(String),
    /// Clip effects changed; caller should invalidate preview cache and show `status`.
    EffectsChanged { status: String },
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
    let theme = active_theme(ui.ctx());
    let fg = text_color(theme);
    let muted = muted_text_color(theme);
    let accent = accent_color(theme);

    ui.set_min_width(240.0);
    ui.painter()
        .rect_filled(ui.max_rect(), 0.0, surface_fill(theme));

    ui.add_space(2.0);
    jp_heading(ui, "INSPECTOR", "インスペクタ");
    ui.add_space(3.0);

    let Some(clip_id) = selected_clip else {
        ui.label(
            egui::RichText::new("Select a clip on the timeline to inspect properties.")
                .size(11.0)
                .color(muted),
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
            ui.label(egui::RichText::new("Selected clip is no longer present.").color(muted));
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
        .spacing([8.0, 5.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new("Clip").size(11.0).color(muted));
            ui.label(egui::RichText::new(&name).size(11.0).strong().color(fg));
            ui.end_row();

            ui.label(egui::RichText::new("Track").size(11.0).color(muted));
            ui.label(egui::RichText::new(&track_label).size(11.0).color(fg));
            ui.end_row();

            ui.label(egui::RichText::new("Media").size(11.0).color(muted));
            ui.label(egui::RichText::new(&media_label).size(11.0).color(fg));
            ui.end_row();

            ui.label(egui::RichText::new("Start").size(11.0).color(muted));
            ui.label(
                egui::RichText::new(&start_tc)
                    .size(11.0)
                    .monospace()
                    .color(fg),
            );
            ui.end_row();

            ui.label(egui::RichText::new("Duration").size(11.0).color(muted));
            ui.label(
                egui::RichText::new(&dur_tc)
                    .size(11.0)
                    .monospace()
                    .color(fg),
            );
            ui.end_row();
        });

    ui.add_space(12.0);
    tool_group_heading(ui, "TRANSFORM", "調整");
    ui.add_space(2.0);

    ui.label(egui::RichText::new("Opacity").size(11.0).color(muted));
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
    ui.label(egui::RichText::new("Gain").size(11.0).color(muted));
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

    ui.add_space(12.0);
    tool_group_heading(ui, "EFFECTS", "エフェクト");
    ui.add_space(3.0);

    enum PendingEffectOp {
        Add(EffectInstance),
        Update {
            index: usize,
            enabled: bool,
            params: Vec<(String, f32)>,
            label: String,
        },
        Remove {
            index: usize,
            label: String,
        },
    }
    let mut pending_op: Option<PendingEffectOp> = None;

    ui.horizontal_wrapped(|ui| {
        if small_button(ui, "+ Color Grade").clicked() {
            pending_op = Some(PendingEffectOp::Add(EffectInstance {
                id: "color_grade".to_owned(),
                enabled: true,
                params: vec![
                    ("lift".to_owned(), 0.0),
                    ("gamma".to_owned(), 1.0),
                    ("gain".to_owned(), 1.0),
                ],
            }));
        }
        if small_button(ui, "+ Gaussian Blur").clicked() {
            pending_op = Some(PendingEffectOp::Add(EffectInstance {
                id: "gaussian_blur".to_owned(),
                enabled: true,
                params: vec![("sigma".to_owned(), 1.5)],
            }));
        }
        if small_button(ui, "+ Film Grain").clicked() {
            pending_op = Some(PendingEffectOp::Add(EffectInstance {
                id: "film_grain".to_owned(),
                enabled: true,
                params: vec![("strength".to_owned(), 0.05)],
            }));
        }
    });

    ui.add_space(4.0);
    if effects.is_empty() {
        ui.label(
            egui::RichText::new("No effects applied.")
                .size(11.0)
                .color(muted),
        );
    } else {
        for (idx, fx) in effects.iter().enumerate() {
            let (label, jp_tag) = effect_display_meta(&fx.id);
            let mut enabled = fx.enabled;
            let mut params = fx.params.clone();
            let mut changed = false;
            let mut remove_clicked = false;

            let card_fill = if ui.visuals().dark_mode {
                egui::Color32::from_white_alpha(10)
            } else {
                egui::Color32::from_black_alpha(10)
            };
            egui::Frame::new()
                .fill(card_fill)
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut enabled, "").changed() {
                            changed = true;
                        }
                        ui.label(egui::RichText::new(label).size(11.0).strong().color(fg));
                        ui.label(egui::RichText::new(jp_tag).size(10.0).color(accent));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if small_button(ui, "×")
                                .on_hover_text("Remove effect")
                                .clicked()
                            {
                                remove_clicked = true;
                            }
                        });
                    });

                    if enabled && !params.is_empty() {
                        ui.add_space(3.0);
                        ui.push_id(("fx_params", clip_id.index(), idx), |ui| {
                            for (param_name, value) in &mut params {
                                let (p_label, range) =
                                    effect_param_spec(&fx.id, param_name, *value);
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(p_label).size(10.5).color(muted));
                                    let resp = ui.add(egui::Slider::new(value, range));
                                    if resp.changed() {
                                        changed = true;
                                    }
                                });
                            }
                        });
                    }
                });
            ui.add_space(4.0);

            if remove_clicked {
                pending_op = Some(PendingEffectOp::Remove {
                    index: idx,
                    label: label.to_owned(),
                });
            } else if changed {
                pending_op = Some(PendingEffectOp::Update {
                    index: idx,
                    enabled,
                    params,
                    label: label.to_owned(),
                });
            }
        }
    }

    if let Some(op) = pending_op {
        match op {
            PendingEffectOp::Add(effect) => {
                let (label, _) = effect_display_meta(&effect.id);
                let label_owned = label.to_owned();
                match engine.execute(TimelineCommand::AddClipEffect {
                    clip: clip_id,
                    effect,
                }) {
                    Ok(_) => {
                        action = Some(InspectorAction::EffectsChanged {
                            status: format!("Added effect: {label_owned}"),
                        });
                    }
                    Err(err) => {
                        action = Some(InspectorAction::Status(format!("Add effect failed: {err}")));
                    }
                }
            }
            PendingEffectOp::Update {
                index,
                enabled,
                params,
                label,
            } => match engine.execute(TimelineCommand::UpdateClipEffect {
                clip: clip_id,
                index,
                enabled,
                params,
            }) {
                Ok(_) => {
                    let state = if enabled { "updated" } else { "disabled" };
                    action = Some(InspectorAction::EffectsChanged {
                        status: format!("Effect {label} {state}"),
                    });
                }
                Err(err) => {
                    action = Some(InspectorAction::Status(format!(
                        "Update effect failed: {err}"
                    )));
                }
            },
            PendingEffectOp::Remove { index, label } => {
                match engine.execute(TimelineCommand::RemoveClipEffect {
                    clip: clip_id,
                    index,
                }) {
                    Ok(_) => {
                        action = Some(InspectorAction::EffectsChanged {
                            status: format!("Removed effect: {label}"),
                        });
                    }
                    Err(err) => {
                        action = Some(InspectorAction::Status(format!(
                            "Remove effect failed: {err}"
                        )));
                    }
                }
            }
        }
    }

    ui.add_space(14.0);
    tool_group_heading(ui, "VPAINT ROUND-TRIP", "ライブ連携");
    ui.add_space(2.0);
    if let Some(link) = &vpaint_link {
        ui.label(
            egui::RichText::new(format!(
                "Linked v{} · {}",
                link.document_version, link.document_path
            ))
            .size(10.5)
            .monospace()
            .color(accent),
        );
    } else {
        ui.label(
            egui::RichText::new("Not linked to a vpaint document.")
                .size(10.5)
                .color(muted),
        );
    }
    ui.add_space(6.0);

    if ui
        .add(CornerButton::new("Edit in vpaint").min_width(ui.available_width()))
        .clicked()
    {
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

    ui.add_space(8.0);
    let ipc_label = if let Some(path) = ipc_socket_path {
        format!("IPC: {}", path.display())
    } else {
        "IPC: offline".to_owned()
    };
    ui.label(egui::RichText::new(ipc_label).size(10.0).monospace().color(
        if ipc_socket_path.is_some() {
            accent
        } else {
            muted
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

/// Returns `(display_label, japanese_tag)` for known effect IDs.
fn effect_display_meta(id: &str) -> (&str, &'static str) {
    match id {
        "color_grade" => ("Color Grade", "色調"),
        "gaussian_blur" => ("Gaussian Blur", "ぼかし"),
        "film_grain" => ("Film Grain", "粒子"),
        other => (other, "効果"),
    }
}

/// Returns `(label, slider_range)` for an effect parameter, with a generic fallback.
fn effect_param_spec<'a>(
    effect_id: &str,
    param_name: &'a str,
    current: f32,
) -> (&'a str, std::ops::RangeInclusive<f32>) {
    match (effect_id, param_name) {
        ("color_grade", "lift") => ("Lift", -0.5..=0.5),
        ("color_grade", "gamma") => ("Gamma", 0.2..=3.0),
        ("color_grade", "gain") => ("Gain", 0.0..=3.0),
        ("gaussian_blur", "sigma") => ("Sigma", 0.0..=16.0),
        ("film_grain", "strength") => ("Strength", 0.0..=0.5),
        _ => {
            let min = current.min(-2.0);
            let max = current.max(4.0);
            (param_name, min..=max)
        }
    }
}
