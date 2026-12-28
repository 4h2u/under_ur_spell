//! egui/eframe frontend shell for the modular `vpaint-video` NLE.

pub mod app;
pub mod inspector;
pub mod theme;
pub mod timeline;
pub mod tools;
pub mod viewport;

pub use app::VideoEditorApp;
pub use theme::apply_theme;
pub use timeline::TimelineUiState;
pub use tools::{ToolSection, VideoTool};
pub use viewport::ViewportState;

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use vpaint_video_model::Ticks;

    use super::*;

    #[test]
    fn tool_definitions_are_unique_and_bilingual() {
        let mut seen_variants = HashSet::new();
        let mut seen_labels = HashSet::new();
        for tool in VideoTool::ALL {
            assert!(
                seen_variants.insert(tool),
                "duplicate tool variant: {tool:?}"
            );
            assert!(
                seen_labels.insert(tool.label()),
                "duplicate tool label: {}",
                tool.label()
            );
        }
        // Verify Hand, Slip, Ripple each appear strictly once.
        assert_eq!(
            VideoTool::ALL
                .iter()
                .filter(|t| t.label() == "Hand")
                .count(),
            1
        );
        assert_eq!(
            VideoTool::ALL
                .iter()
                .filter(|t| t.label() == "Slip")
                .count(),
            1
        );
        assert_eq!(
            VideoTool::ALL
                .iter()
                .filter(|t| t.label() == "Ripple")
                .count(),
            1
        );

        let expected_headers = [
            "EDIT 編集",
            "TRACKS トラック",
            "EFFECTS エフェクト",
            "NAVIGATE 移動",
            "AUDIO オーディオ",
            "VIEW 表示",
        ];
        let actual_headers: Vec<&str> = ToolSection::ALL.iter().map(|s| s.header()).collect();
        assert_eq!(actual_headers, expected_headers);
        for header in actual_headers {
            assert!(!header.is_ascii(), "expected Japanese text in {header}");
            assert!(
                !header.contains('辑'),
                "unexpected Simplified Chinese in {header}"
            );
            assert!(
                !header.contains('轨'),
                "unexpected Simplified Chinese in {header}"
            );
            assert!(
                !header.contains('效'),
                "unexpected Simplified Chinese in {header}"
            );
        }
    }

    #[test]
    fn headless_app_initializes_with_demo_timeline_and_waveforms() {
        let app = VideoEditorApp::new_headless();
        let snap = app.engine.snapshot();
        assert_eq!(snap.video_track_count(), 2);
        assert_eq!(snap.audio_track_count(), 3);
        assert!(!app.show_inspector);
        assert!(app.ipc_server.is_none());

        let mut waveform_clips = 0usize;
        for i in 0..snap.clips.len() {
            let cid = snap.clips.clip_id[i];
            if !app.engine.waveform_peaks(cid).is_empty() {
                waveform_clips += 1;
            }
        }
        assert!(
            waveform_clips >= 3,
            "expected precomputed waveforms for audio clips"
        );
    }

    #[test]
    fn headless_egui_frame_renders_all_panels_without_panic() {
        let mut app = VideoEditorApp::new_headless();
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);

        // Render once with inspector hidden, then open inspector and render again.
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(raw.clone(), |ctx| app.render_ui(ctx));
        assert!(app.viewport.texture.is_some());

        app.show_inspector = true;
        let _ = ctx.run(raw, |ctx| app.render_ui(ctx));
    }

    #[test]
    fn editor_actions_split_snap_inspector_undo_redo_and_vpaint_link() {
        let mut app = VideoEditorApp::new_headless();
        let initial_clips = app.engine.snapshot().clip_count();

        // Toggle snap & inspector.
        assert!(app.timeline.snap_enabled);
        app.toggle_snap();
        assert!(!app.timeline.snap_enabled);
        app.toggle_inspector();
        assert!(app.show_inspector);

        // Split at playhead inside first clip (0..45s).
        app.engine.seek_ticks(Ticks::from_seconds(12));
        app.split_at_playhead().expect("split at 12s");
        assert_eq!(app.engine.snapshot().clip_count(), initial_clips + 1);

        // Undo / Redo.
        assert!(app.engine.undo());
        assert_eq!(app.engine.snapshot().clip_count(), initial_clips);
        assert!(app.engine.redo());
        assert_eq!(app.engine.snapshot().clip_count(), initial_clips + 1);

        // "Edit in vpaint" link creation.
        let clip = app.timeline.selected_clip.expect("selected clip");
        let version = app.link_selected_in_vpaint().expect("link clip");
        assert_eq!(version, 1);
        assert!(app.engine.session().link(clip).is_some());
        let idx = app
            .engine
            .snapshot()
            .clips
            .find_index(clip)
            .expect("clip index");
        assert!(app.engine.snapshot().clips.clip_flags[idx].has_vpaint_edit());
    }

    #[test]
    fn import_dialog_and_missing_media_error_path() {
        let mut app = VideoEditorApp::new_headless();
        let initial_clips = app.engine.snapshot().clip_count();
        assert!(!app.is_import_dialog_open());

        app.open_import_dialog();
        assert!(app.is_import_dialog_open());

        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| app.render_ui(ctx));
        assert!(app.is_import_dialog_open());

        app.import_media_path(std::path::Path::new("/nonexistent.mp4"));
        assert!(
            app.status_message.starts_with("Import failed:"),
            "unexpected status message: {}",
            app.status_message
        );
        assert_eq!(app.engine.snapshot().clip_count(), initial_clips);
    }
}
