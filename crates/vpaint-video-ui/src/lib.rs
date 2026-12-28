//! egui/eframe frontend shell for the modular `vpaint-video` NLE.

pub mod app;
pub mod inspector;
pub mod media_bin;
pub mod picker;
pub mod theme;
pub mod timeline;
pub mod tools;
pub mod viewport;

pub use app::VideoEditorApp;
pub use media_bin::{MediaBinAction, MediaBinState};
pub use picker::{BrowserView, MediaFilePicker};
pub use theme::{FOLD_SECS, Theme, UiFont, WindowDesign, apply_theme, fold_amount, fold_width};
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

    #[test]
    fn toolbar_background_is_strictly_darker_than_panel() {
        let sum = |c: egui::Color32| u16::from(c.r()) + u16::from(c.g()) + u16::from(c.b());
        assert!(
            sum(theme::BG_TOOLBAR) < sum(theme::BG_PANEL),
            "expected BG_TOOLBAR ({:?}) darker than BG_PANEL ({:?})",
            theme::BG_TOOLBAR,
            theme::BG_PANEL
        );
    }

    #[test]
    fn every_video_tool_has_non_ascii_japanese_label() {
        for tool in VideoTool::ALL {
            let jp = tool.jp_label();
            assert!(!jp.is_empty(), "empty jp_label for {tool:?}");
            assert!(
                !jp.is_ascii(),
                "expected non-ASCII Japanese characters in jp_label for {tool:?}: {jp}"
            );
        }
        for section in ToolSection::ALL {
            assert_eq!(
                format!("{} {}", section.en(), section.jp()),
                section.header()
            );
        }
    }

    #[test]
    fn media_file_picker_sorts_dirs_first_filters_media_and_renders() {
        let unique = format!(
            "vpaint_video_picker_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(dir.join("zebra_dir")).expect("create subdir");
        std::fs::write(dir.join("alpha.mp4"), b"fake video").expect("write mp4");
        std::fs::write(dir.join("beta.wav"), b"fake audio").expect("write wav");
        std::fs::write(dir.join("notes.txt"), b"not media").expect("write txt");
        std::fs::write(dir.join(".hidden.mp4"), b"hidden").expect("write hidden");

        let mut picker = MediaFilePicker::default();
        picker.open_at(dir.clone());
        assert!(picker.open);

        // media_only = true, show_hidden = false: directory first, then mp4 & wav; no txt or hidden.
        let names: Vec<&str> = picker.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["zebra_dir", "alpha.mp4", "beta.wav"]);

        // Disable media_only to include notes.txt while keeping directories first.
        picker.media_only = false;
        picker.refresh();
        let all_names: Vec<&str> = picker.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            all_names,
            vec!["zebra_dir", "alpha.mp4", "beta.wav", "notes.txt"]
        );

        // Render both List and Grid views cleanly in headless egui.
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            ..Default::default()
        };
        picker.media_only = true;
        picker.refresh();
        picker.view = BrowserView::List;
        let _ = ctx.run(raw.clone(), |ctx| {
            let _ = picker.show(ctx);
        });
        picker.view = BrowserView::Grid;
        let _ = ctx.run(raw, |ctx| {
            let _ = picker.show(ctx);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn media_bin_renders_demo_files_and_adds_media_to_timeline() {
        let mut app = VideoEditorApp::new_headless();
        assert!(app.show_media_bin);
        let snap = app.engine.snapshot().clone();
        assert!(!snap.media.is_empty());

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

        let initial_clips = app.engine.snapshot().clip_count();
        let video_media = snap
            .media
            .iter()
            .find(|m| m.has_video)
            .expect("demo video media")
            .id;
        let audio_media = snap
            .media
            .iter()
            .find(|m| !m.has_video && m.has_audio)
            .expect("demo audio media")
            .id;

        let c1 = app
            .add_media_to_timeline(video_media)
            .expect("add video media");
        assert_eq!(app.timeline.selected_clip, Some(c1));
        assert_eq!(app.engine.snapshot().clip_count(), initial_clips + 1);

        let c2 = app
            .add_media_to_timeline(audio_media)
            .expect("add audio media");
        assert_eq!(app.timeline.selected_clip, Some(c2));
        assert_eq!(app.engine.snapshot().clip_count(), initial_clips + 2);
        assert_eq!(app.engine.snapshot().validate_invariants(), Ok(()));
    }

    #[test]
    fn themes_fonts_and_window_designs_render_cleanly() {
        let ctx = egui::Context::default();
        let mut app = VideoEditorApp::new_headless();
        app.show_tools = true;
        app.show_media_bin = true;
        app.show_inspector = true;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            ..Default::default()
        };

        for theme in Theme::ALL {
            app.theme = theme;
            let _ = ctx.run(raw.clone(), |ctx| app.render_ui(ctx));
            assert_eq!(theme::active_theme(&ctx), theme);
            assert_eq!(ctx.style().visuals.dark_mode, theme == Theme::Dark);
        }

        for font in UiFont::ALL {
            app.ui_font = font;
            let _ = ctx.run(raw.clone(), |ctx| app.render_ui(ctx));
        }

        for design in WindowDesign::ALL {
            app.window_design = design;
            app.show_radial_menu = design == WindowDesign::Radial;
            app.radial_origin = egui::pos2(720.0, 420.0);
            let _ = ctx.run(raw.clone(), |ctx| app.render_ui(ctx));
        }
    }

    #[test]
    fn fold_helpers_interpolate_smoothly() {
        let open_w = 230.0_f32;
        let closed = fold_width(0.0, open_w);
        let mid = fold_width(0.5, open_w);
        let open = fold_width(1.0, open_w);

        assert!((closed - theme::RAIL_WIDTH).abs() < 1e-4);
        assert!((open - open_w).abs() < 1e-4);
        assert!(closed < mid && mid < open);
        assert!((fold_width(-0.5, open_w) - closed).abs() < 1e-4);
        assert!((fold_width(1.5, open_w) - open).abs() < 1e-4);

        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut a_open = 0.0;
        let mut a_closed = 1.0;
        let _ = ctx.run(raw, |ctx| {
            a_open = fold_amount(ctx, "test_fold_open", true);
            a_closed = fold_amount(ctx, "test_fold_closed", false);
        });
        assert!((0.0..=1.0).contains(&a_open));
        assert!((0.0..=1.0).contains(&a_closed));
    }

    #[test]
    fn effects_rack_add_update_remove_and_renders_cleanly() {
        use vpaint_video_model::{EffectInstance, TimelineCommand};

        let mut app = VideoEditorApp::new_headless();
        app.show_inspector = true;
        let clip = app.timeline.selected_clip.expect("selected demo clip");

        let count_effects = |app: &VideoEditorApp| {
            let snap = app.engine.snapshot();
            let idx = snap.clips.find_index(clip).expect("clip index");
            snap.clips.clip_meta[idx].effects.len()
        };
        let initial = count_effects(&app);

        // Add all three preset effects.
        for fx in [
            EffectInstance {
                id: "color_grade".to_owned(),
                enabled: true,
                params: vec![
                    ("lift".to_owned(), 0.0),
                    ("gamma".to_owned(), 1.0),
                    ("gain".to_owned(), 1.0),
                ],
            },
            EffectInstance {
                id: "gaussian_blur".to_owned(),
                enabled: true,
                params: vec![("sigma".to_owned(), 1.5)],
            },
            EffectInstance {
                id: "film_grain".to_owned(),
                enabled: true,
                params: vec![("strength".to_owned(), 0.05)],
            },
        ] {
            app.engine
                .execute(TimelineCommand::AddClipEffect { clip, effect: fx })
                .expect("add clip effect");
        }
        assert_eq!(count_effects(&app), initial + 3);

        // Update the added color_grade effect.
        app.engine
            .execute(TimelineCommand::UpdateClipEffect {
                clip,
                index: initial,
                enabled: false,
                params: vec![
                    ("lift".to_owned(), 0.1),
                    ("gamma".to_owned(), 1.25),
                    ("gain".to_owned(), 0.9),
                ],
            })
            .expect("update clip effect");
        {
            let snap = app.engine.snapshot();
            let idx = snap.clips.find_index(clip).expect("clip index");
            let fx = &snap.clips.clip_meta[idx].effects[initial];
            assert!(!fx.enabled);
            assert_eq!(fx.params[1], ("gamma".to_owned(), 1.25));
        }

        // Render inspector across themes with effects rack populated.
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            ..Default::default()
        };
        for theme in Theme::ALL {
            app.theme = theme;
            let _ = ctx.run(raw.clone(), |ctx| app.render_ui(ctx));
        }

        // Remove the film_grain effect.
        app.engine
            .execute(TimelineCommand::RemoveClipEffect {
                clip,
                index: initial + 2,
            })
            .expect("remove clip effect");
        assert_eq!(count_effects(&app), initial + 2);
    }

    #[test]
    fn export_dialog_opens_and_renders_cleanly() {
        let mut app = VideoEditorApp::new_headless();
        assert!(!app.show_export_dialog);
        app.show_export_dialog = true;

        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            ..Default::default()
        };
        for theme in Theme::ALL {
            app.theme = theme;
            let _ = ctx.run(raw.clone(), |ctx| app.render_ui(ctx));
            assert!(app.show_export_dialog);
        }
    }
}
