//! Project Files viewer panel sitting beside the tool rail, styled after `vpaint`.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, vec2};
use vpaint_video_model::{ClipId, MediaId, MediaRef, TimelineSnapshot};

use crate::theme::{
    AUDIO_WAVE, accent_color, active_theme, jp_heading, muted_text_color, small_button,
    surface_fill, text_color,
};

/// Persistent UI state for the Project Files viewer.
#[derive(Clone, Debug, Default)]
pub struct MediaBinState {
    pub filter: String,
    pub selected_media: Option<MediaId>,
}

/// Action emitted by [`render_media_bin`] when the user interacts with a media item.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MediaBinAction {
    /// Open the built-in media file browser.
    OpenImportPicker,
    /// Select an existing timeline clip referencing the clicked media.
    SelectClip(ClipId),
    /// Append the media item to the first unlocked matching track on the timeline.
    AddMediaToTimeline(MediaId),
}

/// Renders the Project Files panel and returns an action when the user clicks import,
/// selects a media item linked to a clip, or adds media to the timeline.
pub fn render_media_bin(
    ui: &mut egui::Ui,
    snapshot: &TimelineSnapshot,
    state: &mut MediaBinState,
) -> Option<MediaBinAction> {
    let mut action = None;
    let theme = active_theme(ui.ctx());

    ui.painter()
        .rect_filled(ui.max_rect(), 0.0, surface_fill(theme));

    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            jp_heading(ui, "FILES", "ファイル");

            ui.horizontal(|ui| {
                if small_button(ui, "+ Import…").clicked() {
                    action = Some(MediaBinAction::OpenImportPicker);
                }

                let filter_w = ui.available_width().max(40.0);
                ui.add(
                    egui::TextEdit::singleline(&mut state.filter)
                        .hint_text("Filter files…")
                        .desired_width(filter_w),
                );
            });
        });

    let query = state.filter.trim().to_ascii_lowercase();
    let matching: Vec<&MediaRef> = snapshot
        .media
        .iter()
        .filter(|m| {
            if query.is_empty() {
                true
            } else {
                m.name.to_ascii_lowercase().contains(&query)
                    || m.path.to_ascii_lowercase().contains(&query)
            }
        })
        .collect();

    egui::ScrollArea::vertical()
        .id_salt("media_bin_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if matching.is_empty() {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    let msg = if snapshot.media.is_empty() {
                        "No project files yet."
                    } else {
                        "No files match filter."
                    };
                    ui.label(
                        egui::RichText::new(msg)
                            .size(11.0)
                            .color(muted_text_color(theme)),
                    );
                });
                return;
            }

            for media in matching {
                let mut clip_count = 0usize;
                let mut first_clip = None;
                for i in 0..snapshot.clips.len() {
                    if snapshot.clips.clip_media[i] == media.id {
                        clip_count += 1;
                        if first_clip.is_none() {
                            first_clip = Some(snapshot.clips.clip_id[i]);
                        }
                    }
                }
                let is_selected = state.selected_media == Some(media.id);
                match draw_media_row(ui, snapshot, media, clip_count, is_selected) {
                    RowClick::None => {}
                    RowClick::Select => {
                        state.selected_media = Some(media.id);
                        if let Some(clip_id) = first_clip {
                            action = Some(MediaBinAction::SelectClip(clip_id));
                        }
                    }
                    RowClick::Add => {
                        state.selected_media = Some(media.id);
                        action = Some(MediaBinAction::AddMediaToTimeline(media.id));
                    }
                }
            }
            ui.add_space(8.0);
        });

    action
}

enum RowClick {
    None,
    Select,
    Add,
}

fn draw_media_row(
    ui: &mut egui::Ui,
    snapshot: &TimelineSnapshot,
    media: &MediaRef,
    clip_count: usize,
    selected: bool,
) -> RowClick {
    let row_w = ui.available_width().max(120.0);
    let row_h = 46.0;
    let (outer_rect, _) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::hover());
    let inner = outer_rect.shrink2(vec2(8.0, 2.0));

    let add_rect = Rect::from_center_size(
        Pos2::new(inner.right() - 16.0, inner.center().y),
        vec2(22.0, 22.0),
    );
    let card_rect = Rect::from_min_max(inner.min, Pos2::new(add_rect.left() - 6.0, inner.bottom()));

    let card_resp = ui
        .interact(
            card_rect,
            ui.id()
                .with(("media_bin_card", media.id.index(), media.id.generation())),
            Sense::click(),
        )
        .on_hover_text(format!("{}\nDouble-click to add to timeline", media.path));

    let mut add_clicked = false;

    if ui.is_rect_visible(outer_rect) {
        let hovered = card_resp.hovered();
        let theme = active_theme(ui.ctx());
        let is_dark = ui.visuals().dark_mode;
        let accent = accent_color(theme);
        let fg_primary = text_color(theme);
        let fg_muted = muted_text_color(theme);
        let painter = ui.painter();
        let radius = CornerRadius::same(6);
        let bg = if is_dark {
            if selected {
                Color32::from_white_alpha(22)
            } else {
                Color32::from_white_alpha(8)
            }
        } else if selected {
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 28)
        } else {
            Color32::from_black_alpha(8)
        };
        painter.rect_filled(inner, radius, bg);

        let hover_p = ui.ctx().animate_bool_with_time_and_easing(
            card_resp.id.with("vpaint_video_media_hover"),
            hovered && !selected,
            0.14,
            egui::emath::easing::cubic_out,
        );
        if hover_p > 0.0 {
            painter.rect_filled(
                inner,
                radius,
                Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    (26.0 * hover_p) as u8,
                ),
            );
        }

        if selected {
            painter.rect_filled(
                Rect::from_min_max(
                    inner.left_top() + vec2(0.0, 4.0),
                    Pos2::new(inner.left() + 2.5, inner.bottom() - 4.0),
                ),
                1.5,
                accent,
            );
        }

        // Borderless type badge (VID in accent / AUD in teal).
        let (badge_text, badge_color) = if media.has_video {
            ("VID", accent)
        } else {
            ("AUD", AUDIO_WAVE)
        };
        let badge_rect = Rect::from_min_size(
            Pos2::new(inner.left() + 9.0, inner.top() + 7.0),
            vec2(28.0, 14.0),
        );
        painter.rect_filled(badge_rect, 3.0, badge_color.linear_multiply(0.22));
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            badge_text,
            FontId::monospace(8.5),
            badge_color,
        );

        // Filename.
        let name_left = badge_rect.right() + 6.0;
        let max_name_chars = ((card_rect.right() - name_left) / 6.4).floor().max(6.0) as usize;
        painter.text(
            Pos2::new(name_left, badge_rect.center().y),
            Align2::LEFT_CENTER,
            truncate_chars(&media.name, max_name_chars),
            FontId::proportional(11.0),
            if selected { accent } else { fg_primary },
        );

        // Metadata line: resolution/type • timecode • usage.
        let tc = snapshot.fps.format_timecode(media.duration);
        let meta_prefix = if media.has_video && media.width > 0 && media.height > 0 {
            format!("{}×{} • {}", media.width, media.height, tc)
        } else if media.has_video {
            format!("Video • {tc}")
        } else {
            format!("Audio • {tc}")
        };
        let usage = match clip_count {
            0 => "unused".to_owned(),
            1 => "1 clip".to_owned(),
            n => format!("{n} clips"),
        };
        let meta_line = format!("{meta_prefix} • {usage}");
        let max_meta_chars = ((card_rect.right() - (inner.left() + 9.0)) / 5.4)
            .floor()
            .max(10.0) as usize;
        painter.text(
            Pos2::new(inner.left() + 9.0, inner.bottom() - 10.0),
            Align2::LEFT_CENTER,
            truncate_chars(&meta_line, max_meta_chars),
            FontId::monospace(8.8),
            fg_muted,
        );

        // Borderless "+" CornerButton chip.
        let mut add_ui = ui.new_child(egui::UiBuilder::new().max_rect(add_rect).layout(
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
        ));
        if small_button(&mut add_ui, "+")
            .on_hover_text("Add to timeline")
            .clicked()
        {
            add_clicked = true;
        }
    }

    if add_clicked || card_resp.double_clicked() {
        RowClick::Add
    } else if card_resp.clicked() {
        RowClick::Select
    } else {
        RowClick::None
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}
