//! Top-level `eframe::App` shell assembling tab strip, menu bar, tool rail, viewport, timeline, inspector, and status bar.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::time::Instant;

use egui::{Align2, Color32, FontFamily, FontId, Pos2, Shape, Stroke, TextureHandle, Vec2, vec2};
use vpaint_video_audio::{
    AudioBackendKind, AudioOutputBackend, DEFAULT_SAMPLE_RATE, open_best_audio_backend,
    spsc_channel,
};
use vpaint_video_engine::{IpcSessionServer, PlaybackEngine, SessionUpdateStatus};
use vpaint_video_media::{ExportCodec, ExportConfig, FfmpegSequenceExporter};
use vpaint_video_model::{
    ClipFlags, ClipId, MediaId, Ticks, TimelineCommand, TrackKind, ticks_to_samples,
};

use crate::inspector::{InspectorAction, render_inspector, request_and_apply_vpaint_link};
use crate::media_bin::{MediaBinAction, MediaBinState, render_media_bin};
use crate::picker::{MediaFilePicker, is_media_extension};
use crate::theme::{
    SAKURA, Theme, UiFont, WindowDesign, accent_color, apply_theme, apply_theme_with, button,
    field_fill, fold_amount, jp_heading, muted_text_color, paint_sakura_band, selectable,
    selectable_value, small_button, style_menu_submenu_button, surface_fill, surface_frame_for,
    text_color, toolbar_fill, toolbar_frame_for,
};
use crate::timeline::{TimelineUiState, render_timeline};
use crate::tools::{VideoTool, render_tool_rail};
use crate::viewport::{ViewportState, render_viewport};

/// Main `vulkan-paint` video editor application.
pub struct VideoEditorApp {
    pub engine: PlaybackEngine,
    pub active_tool: VideoTool,
    pub viewport: ViewportState,
    pub timeline: TimelineUiState,
    pub theme: Theme,
    pub ui_font: UiFont,
    pub window_design: WindowDesign,
    pub show_tools: bool,
    pub show_inspector: bool,
    pub show_radial_menu: bool,
    pub radial_origin: egui::Pos2,
    pub show_export_dialog: bool,
    export_output_path: String,
    export_width: u32,
    export_height: u32,
    export_codec: ExportCodec,
    export_crf: u8,
    export_hw_vaapi: bool,
    export_include_audio: bool,
    export_status: String,
    pub(crate) show_media_bin: bool,
    pub(crate) media_bin: MediaBinState,
    pub(crate) file_picker: MediaFilePicker,
    pub interop_label: String,
    pub status_message: String,
    pub(crate) ipc_server: Option<IpcSessionServer>,
    audio_backend: Option<Box<dyn AudioOutputBackend>>,
    audio_backend_label: String,
    audio_scratch: Vec<f32>,
    filmstrips: HashMap<ClipId, TextureHandle>,
    last_frame_time: Option<Instant>,
    last_prefetch_ticks: Option<Ticks>,
}

impl VideoEditorApp {
    /// Creates the app from an `eframe::CreationContext`, applying the dark sakura-pink theme
    /// and probing GPU interop capabilities when a `wgpu` render state is present.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::new_with_files(cc, Vec::new())
    }

    /// Creates the app from an `eframe::CreationContext`, wires the best available audio backend,
    /// binds the live IPC session socket, and imports any initial media files passed on the CLI.
    pub fn new_with_files(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        apply_theme(&cc.egui_ctx);
        let interop_label = if let Some(rs) = &cc.wgpu_render_state {
            let caps = vpaint_video_gpu::query_interop_capabilities(&rs.adapter);
            format!("{:?} · {:?}", caps.backend, caps.interop_kind)
        } else {
            "CPU Fallback".to_owned()
        };
        #[cfg(unix)]
        let ipc_server = match IpcSessionServer::bind_default() {
            Ok(server) => Some(server),
            Err(err) => {
                log::warn!("Failed to bind live IPC session socket: {err}");
                None
            }
        };
        #[cfg(not(unix))]
        let ipc_server = None;

        let mut app = Self::build(interop_label, ipc_server);
        let (producer, _consumer) = spsc_channel::<f32>(DEFAULT_SAMPLE_RATE as usize * 2);
        app.engine.attach_audio_producer(producer);
        let backend = open_best_audio_backend(DEFAULT_SAMPLE_RATE, app.engine.clock());
        app.audio_backend_label = format!("{} ({:?})", backend.name(), backend.kind());
        app.audio_backend = Some(backend);

        for file in files {
            app.import_media_path(&file);
        }
        app
    }

    /// Creates a headless instance seeded with `demo_timeline()` for automated tests.
    pub fn new_headless() -> Self {
        Self::build("Headless CPU".to_owned(), None)
    }

    fn build(interop_label: String, ipc_server: Option<IpcSessionServer>) -> Self {
        let engine = PlaybackEngine::new_demo();
        let initial_clip = if engine.snapshot().clips.is_empty() {
            None
        } else {
            Some(engine.snapshot().clips.clip_id[0])
        };
        let initial_ticks = engine.current_ticks();
        let status_message = if let Some(server) = &ipc_server {
            format!("Ready · IPC: {}", server.socket_path().display())
        } else {
            "Ready".to_owned()
        };
        Self {
            engine,
            active_tool: VideoTool::Select,
            viewport: ViewportState::default(),
            timeline: TimelineUiState {
                selected_clip: initial_clip,
                ..TimelineUiState::default()
            },
            theme: Theme::Dark,
            ui_font: UiFont::LatoRegular,
            window_design: WindowDesign::Docked,
            show_tools: true,
            show_inspector: false,
            show_radial_menu: false,
            radial_origin: Pos2::new(640.0, 360.0),
            show_export_dialog: false,
            export_output_path: "export.mp4".to_owned(),
            export_width: 1920,
            export_height: 1080,
            export_codec: ExportCodec::H264,
            export_crf: 20,
            export_hw_vaapi: false,
            export_include_audio: true,
            export_status: String::new(),
            show_media_bin: true,
            media_bin: MediaBinState::default(),
            file_picker: MediaFilePicker::default(),
            interop_label,
            status_message,
            ipc_server,
            audio_backend: None,
            audio_backend_label: "headless".to_owned(),
            audio_scratch: Vec::new(),
            filmstrips: HashMap::new(),
            last_frame_time: None,
            last_prefetch_ticks: Some(initial_ticks),
        }
    }

    /// Opens `path` via the playback engine, appends a clip on `V1`, and updates selection/status.
    ///
    /// Never panics on missing, unsupported, or unreadable media files.
    pub fn import_media_path(&mut self, path: &Path) {
        let display_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        match self.engine.import_media_file(path) {
            Ok(clip_id) => {
                self.timeline.selected_clip = Some(clip_id);
                self.viewport.cached_key = (0, -1, 0, 0);
                self.status_message = format!("Imported {display_name}");
            }
            Err(err) => {
                self.status_message = format!("Import failed: {err}");
            }
        }
    }

    /// Opens the built-in Import Media file browser.
    pub fn open_import_dialog(&mut self) {
        self.file_picker.open();
    }

    /// Returns whether the built-in Import Media file browser is currently open.
    pub fn is_import_dialog_open(&self) -> bool {
        self.file_picker.open
    }

    /// Appends an existing project media item to the first unlocked matching track without overlap.
    pub fn add_media_to_timeline(&mut self, media_id: MediaId) -> Result<ClipId, String> {
        let (track_id, start, duration, name, color_rgba) = {
            let snap = self.engine.snapshot();
            let media = snap
                .media(media_id)
                .ok_or_else(|| format!("Media not found: {media_id}"))?;
            let wanted_kind = if media.has_video {
                TrackKind::Video
            } else if media.has_audio {
                TrackKind::Audio
            } else {
                TrackKind::Video
            };
            let track_id = snap
                .tracks
                .iter()
                .find(|t| t.kind == wanted_kind && !t.locked)
                .map(|t| t.id)
                .ok_or_else(|| match wanted_kind {
                    TrackKind::Video => "No unlocked video track available".to_owned(),
                    TrackKind::Audio => "No unlocked audio track available".to_owned(),
                })?;

            let mut max_end = Ticks::ZERO;
            for i in 0..snap.clips.len() {
                if snap.clips.clip_track[i] == track_id {
                    max_end = max_end.max(snap.clips.clip_range(i).end());
                }
            }
            let color_rgba = if wanted_kind == TrackKind::Video {
                [66, 133, 214, 255]
            } else {
                [74, 179, 128, 255]
            };
            (
                track_id,
                max_end,
                media.duration.max(Ticks(1)),
                media.name.clone(),
                color_rgba,
            )
        };

        let next = self
            .engine
            .execute(TimelineCommand::AddClip {
                track: track_id,
                media: media_id,
                start,
                duration,
                source_in: Ticks::ZERO,
                name: name.clone(),
                color_rgba,
                flags: ClipFlags::NONE,
            })
            .map_err(|e| e.to_string())?;
        let clip_id = *next
            .clips
            .clip_id
            .last()
            .ok_or_else(|| "AddClip did not append a clip".to_owned())?;
        self.timeline.selected_clip = Some(clip_id);
        self.viewport.cached_key = (0, -1, 0, 0);
        self.status_message = format!("Added {name} to timeline");
        Ok(clip_id)
    }

    /// Toggles visibility of the left Project Files panel.
    pub fn toggle_media_bin(&mut self) {
        self.show_media_bin = !self.show_media_bin;
        self.status_message = if self.show_media_bin {
            "Project Files shown".to_owned()
        } else {
            "Project Files hidden".to_owned()
        };
    }

    /// Toggles visibility of the Tools rail / floating Tools window.
    pub fn toggle_tools(&mut self) {
        self.show_tools = !self.show_tools;
        self.status_message = if self.show_tools {
            "Tools shown".to_owned()
        } else {
            "Tools hidden".to_owned()
        };
    }

    /// Opens or closes the Radial circle menu, anchoring it at the cursor or screen center.
    pub fn toggle_radial_menu(&mut self, ctx: &egui::Context) {
        if self.show_radial_menu {
            self.show_radial_menu = false;
        } else {
            let center = ctx.screen_rect().center();
            self.radial_origin = ctx.input(|i| i.pointer.hover_pos()).unwrap_or(center);
            self.show_radial_menu = true;
        }
    }

    fn enforce_playback_bounds(&mut self) {
        let total = self.engine.total_duration();
        if total.0 <= 0 {
            self.engine.clock().seek_samples(0);
            if !self.engine.is_looped() {
                self.engine.pause();
            }
            return;
        }
        let sr = self.engine.clock().sample_rate();
        let total_samples = ticks_to_samples(total, sr).max(1);
        let pos = self.engine.clock().current_samples();
        if pos >= total_samples {
            if self.engine.is_looped() {
                self.engine
                    .clock()
                    .seek_samples(pos.rem_euclid(total_samples));
            } else {
                self.engine.clock().seek_samples(total_samples);
                self.engine.pause();
            }
        }
    }

    /// Toggles magnetic snapping on the timeline.
    pub fn toggle_snap(&mut self) {
        self.timeline.snap_enabled = !self.timeline.snap_enabled;
        self.status_message = if self.timeline.snap_enabled {
            "Snap enabled".to_owned()
        } else {
            "Snap disabled".to_owned()
        };
    }

    /// Toggles visibility of the right clip Inspector panel.
    pub fn toggle_inspector(&mut self) {
        self.show_inspector = !self.show_inspector;
        self.status_message = if self.show_inspector {
            "Inspector shown".to_owned()
        } else {
            "Inspector hidden".to_owned()
        };
    }

    /// Splits the selected clip (or the clip under the playhead) at the current playhead timestamp.
    pub fn split_at_playhead(&mut self) -> Result<ClipId, String> {
        let at = self.engine.current_ticks();
        let snap = self.engine.snapshot();
        let target = self
            .timeline
            .selected_clip
            .and_then(|id| {
                let idx = snap.clips.find_index(id)?;
                let range = snap.clips.clip_range(idx);
                (at > range.start && at < range.end()).then_some(id)
            })
            .or_else(|| {
                (0..snap.clips.len()).find_map(|i| {
                    let range = snap.clips.clip_range(i);
                    (at > range.start && at < range.end()).then_some(snap.clips.clip_id[i])
                })
            })
            .ok_or_else(|| "Playhead is not inside any clip".to_owned())?;

        self.engine
            .execute(TimelineCommand::SplitClip { clip: target, at })
            .map_err(|e| e.to_string())?;
        self.status_message = format!(
            "Split clip at {}",
            self.engine.snapshot().fps.format_timecode(at)
        );
        Ok(target)
    }

    /// Ripple-deletes the currently selected clip, closing the gap on its track.
    pub fn ripple_delete_selected(&mut self) -> Result<(), String> {
        let clip = self
            .timeline
            .selected_clip
            .ok_or_else(|| "No clip selected".to_owned())?;
        self.engine
            .execute(TimelineCommand::RippleDelete { clip })
            .map_err(|e| e.to_string())?;
        self.filmstrips.remove(&clip);
        self.timeline.selected_clip = None;
        self.status_message = "Ripple deleted clip".to_owned();
        Ok(())
    }

    /// Links the currently selected clip to a live `vpaint` edit document.
    pub fn link_selected_in_vpaint(&mut self) -> Result<u64, String> {
        let clip = self
            .timeline
            .selected_clip
            .ok_or_else(|| "No clip selected".to_owned())?;
        let name = self
            .engine
            .snapshot()
            .clips
            .find_index(clip)
            .map(|i| self.engine.snapshot().clips.clip_meta[i].name.clone())
            .unwrap_or_else(|| format!("{clip}"));
        let version = request_and_apply_vpaint_link(
            &mut self.engine,
            clip,
            &format!("vpaint://{name}.vpaint"),
        )?;
        self.status_message = format!("Linked '{name}' to vpaint document v{version}");
        Ok(version)
    }

    /// Best-effort helper launching `vpaint` attached to the live IPC session socket.
    ///
    /// Never panics when running headless or when the `vpaint` binary is absent.
    pub fn spawn_vpaint_for_clip(
        &self,
        clip_id: ClipId,
        document_path: &str,
    ) -> Result<String, String> {
        let Some(server) = &self.ipc_server else {
            return Err("IPC offline — linked without launching vpaint".to_owned());
        };
        let exe_name = if std::env::consts::EXE_EXTENSION.is_empty() {
            "vpaint".to_owned()
        } else {
            format!("vpaint.{}", std::env::consts::EXE_EXTENSION)
        };
        let candidate = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join(&exe_name)))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| std::path::PathBuf::from("vpaint"));

        let clip_arg = format!("{}:{}", clip_id.index(), clip_id.generation());
        let mut cmd = std::process::Command::new(&candidate);
        cmd.arg("--session-socket")
            .arg(server.socket_path())
            .arg("--session-id")
            .arg(self.engine.session().session_id())
            .arg("--clip-id")
            .arg(&clip_arg)
            .arg(document_path);

        cmd.spawn()
            .map(|_| format!("Launched vpaint for clip {clip_arg}"))
            .map_err(|err| format!("vpaint unavailable ({err}) — link saved"))
    }

    /// Renders a single frame of the editor UI. Safe to call inside headless `egui::Context::run`.
    pub fn render_ui(&mut self, ctx: &egui::Context) {
        apply_theme_with(ctx, self.theme, self.ui_font);
        self.handle_shortcuts(ctx);
        self.handle_dropped_files(ctx);

        let theme = self.theme;
        let accent = accent_color(theme);
        let muted = muted_text_color(theme);

        // 1. Project tab strip (`toolbar_frame_for`).
        egui::TopBottomPanel::top("project_tabs")
            .exact_height(32.0)
            .frame(
                toolbar_frame_for(ctx.style().as_ref(), theme)
                    .inner_margin(egui::Margin::symmetric(8, 0)),
            )
            .show(ctx, |ui| {
                paint_sakura_band(ui.painter(), ui.max_rect(), theme);
                ui.horizontal_centered(|ui| {
                    let project_name = self.engine.snapshot().name.clone();
                    let tab_resp = selectable(ui, true, format!("{project_name} •"));
                    let r = tab_resp.rect;
                    ui.painter().line_segment(
                        [
                            Pos2::new(r.left() + 6.0, r.bottom() - 1.0),
                            Pos2::new(r.right() - 6.0, r.bottom() - 1.0),
                        ],
                        Stroke::new(2.0_f32, accent),
                    );
                    if small_button(ui, "+")
                        .on_hover_text("New project tab")
                        .clicked()
                    {
                        self.status_message = "Single-project workspace active".to_owned();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if selectable(ui, self.show_inspector, "Inspector").clicked() {
                            self.toggle_inspector();
                        }
                        if selectable(ui, self.show_media_bin, "Project Files").clicked() {
                            self.toggle_media_bin();
                        }
                        if selectable(ui, self.show_tools, "Tools").clicked() {
                            self.toggle_tools();
                        }
                    });
                });
            });

        // 2. NLE Menu bar (`toolbar_frame_for` + `vpaint` chip menu style).
        egui::TopBottomPanel::top("menu_bar")
            .exact_height(30.0)
            .frame(
                toolbar_frame_for(ctx.style().as_ref(), theme)
                    .inner_margin(egui::Margin::symmetric(8, 0)),
            )
            .show(ctx, |ui| {
                paint_sakura_band(ui.painter(), ui.max_rect(), theme);
                style_menu_submenu_button(ui);
                egui::menu::bar(ui, |ui| {
                    ui.menu_button("File", |ui| {
                        if ui.button("Import Media…").clicked() {
                            self.file_picker.open();
                            ui.close_menu();
                        }
                        if ui.button("Reset Demo Project").clicked() {
                            self.engine = PlaybackEngine::new_demo();
                            self.filmstrips.clear();
                            self.timeline.selected_clip =
                                self.engine.snapshot().clips.clip_id.first().copied();
                            self.status_message = "Reloaded Project_01 demo".to_owned();
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Quit").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                    ui.menu_button("Edit", |ui| {
                        if ui
                            .add_enabled(
                                self.engine.can_undo(),
                                egui::Button::new("Undo\tCtrl+Z"),
                            )
                            .clicked()
                        {
                            self.engine.undo();
                            self.status_message = "Undid last action".to_owned();
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(
                                self.engine.can_redo(),
                                egui::Button::new("Redo\tCtrl+Y"),
                            )
                            .clicked()
                        {
                            self.engine.redo();
                            self.status_message = "Redid action".to_owned();
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Split at Playhead").clicked() {
                            if let Err(err) = self.split_at_playhead() {
                                self.status_message = err;
                            }
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(
                                self.timeline.selected_clip.is_some(),
                                egui::Button::new("Ripple Delete\tDel"),
                            )
                            .clicked()
                        {
                            if let Err(err) = self.ripple_delete_selected() {
                                self.status_message = err;
                            }
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Sequence", |ui| {
                        if ui
                            .button(if self.engine.is_playing() {
                                "Pause\tSpace"
                            } else {
                                "Play\tSpace"
                            })
                            .clicked()
                        {
                            self.engine.toggle_play();
                            ui.close_menu();
                        }
                        if ui.button("Go to Start").clicked() {
                            self.engine.seek_ticks(Ticks::ZERO);
                            ui.close_menu();
                        }
                        let mut looped = self.engine.is_looped();
                        if ui.checkbox(&mut looped, "Loop Playback").changed() {
                            self.engine.set_looped(looped);
                        }
                    });
                    ui.menu_button("Clip", |ui| {
                        if ui
                            .add_enabled(
                                self.timeline.selected_clip.is_some(),
                                egui::Button::new("Edit in vpaint"),
                            )
                            .clicked()
                        {
                            if let Err(err) = self.link_selected_in_vpaint() {
                                self.status_message = err;
                            }
                            ui.close_menu();
                        }
                        if ui.button("Deselect").clicked() {
                            self.timeline.selected_clip = None;
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Track", |ui| {
                        if ui.button("Add Video Track").clicked() {
                            let n = self.engine.snapshot().video_track_count() + 1;
                            let _ = self.engine.execute(TimelineCommand::AddTrack {
                                kind: TrackKind::Video,
                                name: format!("Video {n}"),
                            });
                            self.status_message = format!("Added Video track V{n}");
                            ui.close_menu();
                        }
                        if ui.button("Add Audio Track").clicked() {
                            let n = self.engine.snapshot().audio_track_count() + 1;
                            let _ = self.engine.execute(TimelineCommand::AddTrack {
                                kind: TrackKind::Audio,
                                name: format!("Audio {n}"),
                            });
                            self.status_message = format!("Added Audio track A{n}");
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Effects", |ui| {
                        ui.label(
                            egui::RichText::new("Cross Dissolve (active on V1)").color(muted),
                        );
                        if ui.button("Open Effects Rack (Inspector)").clicked() {
                            self.show_inspector = true;
                            self.status_message = "Inspector effects rack opened".to_owned();
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Export", |ui| {
                        if ui.button("Export Sequence…").clicked() {
                            self.show_export_dialog = true;
                            self.export_status.clear();
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("View", |ui| {
                        ui.menu_button("Theme", |ui| {
                            for candidate in Theme::ALL {
                                if ui
                                    .selectable_label(self.theme == candidate, candidate.label())
                                    .clicked()
                                {
                                    self.theme = candidate;
                                    self.status_message =
                                        format!("Theme: {}", candidate.label());
                                    ui.close_menu();
                                }
                            }
                        });
                        ui.menu_button("UI Font", |ui| {
                            for candidate in UiFont::ALL {
                                if ui
                                    .selectable_label(self.ui_font == candidate, candidate.label())
                                    .clicked()
                                {
                                    self.ui_font = candidate;
                                    self.status_message =
                                        format!("UI Font: {}", candidate.label());
                                    ui.close_menu();
                                }
                            }
                        });
                        ui.separator();
                        let mut snap_on = self.timeline.snap_enabled;
                        if ui.checkbox(&mut snap_on, "Snap").changed() {
                            self.toggle_snap();
                        }
                        let mut files_on = self.show_media_bin;
                        if ui.checkbox(&mut files_on, "Project Files").changed() {
                            self.toggle_media_bin();
                        }
                        let mut insp = self.show_inspector;
                        if ui.checkbox(&mut insp, "Inspector").changed() {
                            self.toggle_inspector();
                        }
                        ui.checkbox(&mut self.viewport.quality_half, "Half-Resolution Preview");
                    });
                    ui.menu_button("Window", |ui| {
                        ui.menu_button("Layout Style", |ui| {
                            for candidate in WindowDesign::ALL {
                                if ui
                                    .selectable_label(
                                        self.window_design == candidate,
                                        candidate.label(),
                                    )
                                    .clicked()
                                {
                                    self.window_design = candidate;
                                    if candidate != WindowDesign::Radial {
                                        self.show_radial_menu = false;
                                    }
                                    self.status_message =
                                        format!("Layout: {}", candidate.label());
                                    ui.close_menu();
                                }
                            }
                        });
                        if self.window_design == WindowDesign::Radial
                            && ui.button("Radial Menu (Tab)").clicked()
                        {
                            self.toggle_radial_menu(ctx);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Tools").clicked() {
                            self.toggle_tools();
                            ui.close_menu();
                        }
                        if ui.button("Project Files").clicked() {
                            self.toggle_media_bin();
                            ui.close_menu();
                        }
                        if ui.button("Inspector").clicked() {
                            self.toggle_inspector();
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Reset Timeline Zoom").clicked() {
                            self.timeline.pixels_per_sec = 10.0;
                            self.status_message = "Timeline zoom reset".to_owned();
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Help", |ui| {
                        if ui.button("Keyboard Shortcuts").clicked() {
                            self.status_message =
                                "Space: Play | J/K/L: Transport | V: Select | C: Razor | Tab: Radial Menu | Ctrl+Z/Y: Undo/Redo | Del: Ripple Delete"
                                    .to_owned();
                            ui.close_menu();
                        }
                    });
                });
            });

        // 3. Bottom status bar (`toolbar_frame_for`).
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(24.0)
            .frame(
                toolbar_frame_for(ctx.style().as_ref(), theme)
                    .inner_margin(egui::Margin::symmetric(10, 0)),
            )
            .show(ctx, |ui| {
                let snap = self.engine.snapshot();
                let tc = snap.fps.format_timecode(self.engine.current_ticks());
                let fps_label = if snap.fps.den == 1 {
                    format!("{} FPS", snap.fps.num)
                } else {
                    format!("{:.2} FPS", snap.fps.as_f64())
                };
                let cache_pct = (self.engine.cache_hit_rate() * 100.0).round();
                let p95_ms = self.engine.frame_metrics().p95_us() as f64 / 1000.0;
                let summary = format!(
                    "{}×{}  |  {}  |  Zoom {}  |  ({})  |  {} Video / {} Audio Tracks  |  {}  |  {}  |  Audio: {}  |  Cache {:.0}%  |  p95 {:.1} ms",
                    snap.width,
                    snap.height,
                    fps_label,
                    self.viewport.scale_label(),
                    tc,
                    snap.video_track_count(),
                    snap.audio_track_count(),
                    snap.name,
                    self.interop_label,
                    self.audio_backend_label,
                    cache_pct,
                    p95_ms,
                );
                ui.horizontal_centered(|ui| {
                    ui.label(egui::RichText::new(summary).size(10.5).monospace().color(muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(&self.status_message)
                                .size(10.5)
                                .color(accent),
                        );
                    });
                });
            });

        // 4. Bottom timeline dock (`surface_frame_for`).
        egui::TopBottomPanel::bottom("timeline_panel")
            .resizable(true)
            .default_height(286.0)
            .min_height(180.0)
            .frame(surface_frame_for(ctx.style().as_ref(), theme).inner_margin(egui::Margin::ZERO))
            .show(ctx, |ui| {
                if let Some(msg) = render_timeline(
                    ui,
                    ctx,
                    &mut self.engine,
                    &mut self.timeline,
                    &mut self.filmstrips,
                    self.active_tool,
                ) {
                    self.status_message = msg;
                }
            });

        // 5. Tools, Project Files, and Inspector panels:
        //    - Docked mode: smooth cubic-out fold animation side panels.
        //    - Floating / Radial mode: independent movable collapsible windows.
        if self.window_design.uses_floating_panels() {
            self.render_floating_panels(ctx);
        } else {
            self.render_docked_panels(ctx);
        }

        // 6. Central preview viewport.
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(field_fill(theme)))
            .show(ctx, |ui| {
                render_viewport(ui, ctx, &mut self.engine, &mut self.viewport);
            });

        // 7. Radial wheel menu overlay (in Radial layout mode).
        if self.window_design == WindowDesign::Radial && self.show_radial_menu {
            self.render_radial_menu(ctx);
        }

        if let Some(path) = self.file_picker.show(ctx) {
            self.import_media_path(&path);
        }

        if self.show_export_dialog {
            self.render_export_dialog(ctx);
        }

        let cur_ticks = self.engine.current_ticks();
        if self.last_prefetch_ticks != Some(cur_ticks) {
            self.engine.prefetch_around_playhead(4);
            self.last_prefetch_ticks = Some(cur_ticks);
        }
    }

    fn render_docked_panels(&mut self, ctx: &egui::Context) {
        let theme = self.theme;

        // Tools rail (`toolbar_frame_for`, animated fold).
        let tools_amt = fold_amount(ctx, "vpaint_video_fold_tools", self.show_tools);
        if tools_amt > 0.01 {
            let w = egui::lerp(0.0..=205.0, tools_amt);
            egui::SidePanel::left("vpaint_video_tools")
                .resizable(false)
                .exact_width(w)
                .frame(
                    toolbar_frame_for(ctx.style().as_ref(), theme).inner_margin(egui::Margin::ZERO),
                )
                .show(ctx, |ui| {
                    ui.set_clip_rect(ui.max_rect());
                    self.render_tools_contents(ui);
                });
        }

        // Project Files panel (`surface_frame_for`, animated fold).
        let files_amt = fold_amount(ctx, "vpaint_video_fold_media_bin", self.show_media_bin);
        if files_amt > 0.01 {
            let w = egui::lerp(0.0..=230.0, files_amt);
            egui::SidePanel::left("vpaint_video_media_bin")
                .resizable(false)
                .exact_width(w)
                .frame(
                    surface_frame_for(ctx.style().as_ref(), theme).inner_margin(egui::Margin::ZERO),
                )
                .show(ctx, |ui| {
                    ui.set_clip_rect(ui.max_rect());
                    self.render_media_bin_contents(ui);
                });
        }

        // Inspector panel (`surface_frame_for`, animated fold).
        let insp_amt = fold_amount(ctx, "vpaint_video_fold_inspector", self.show_inspector);
        if insp_amt > 0.01 {
            let w = egui::lerp(0.0..=250.0, insp_amt);
            egui::SidePanel::right("inspector_panel")
                .resizable(false)
                .exact_width(w)
                .frame(
                    surface_frame_for(ctx.style().as_ref(), theme)
                        .inner_margin(egui::Margin::same(10)),
                )
                .show(ctx, |ui| {
                    ui.set_clip_rect(ui.max_rect());
                    self.render_inspector_contents(ui);
                });
        }
    }

    fn render_floating_panels(&mut self, ctx: &egui::Context) {
        let theme = self.theme;
        let win_toolbar_frame = egui::Frame::window(ctx.style().as_ref())
            .fill(toolbar_fill(theme))
            .inner_margin(egui::Margin::ZERO);
        let win_surface_frame = egui::Frame::window(ctx.style().as_ref())
            .fill(surface_fill(theme))
            .inner_margin(egui::Margin::ZERO);
        let win_inspector_frame = egui::Frame::window(ctx.style().as_ref())
            .fill(surface_fill(theme))
            .inner_margin(egui::Margin::same(10));

        if self.show_tools {
            let mut open = self.show_tools;
            egui::Window::new("Tools 道具")
                .id(egui::Id::new("floating_tools_window"))
                .open(&mut open)
                .collapsible(true)
                .resizable(true)
                .default_pos(Pos2::new(14.0, 74.0))
                .default_size(vec2(205.0, 460.0))
                .frame(win_toolbar_frame)
                .show(ctx, |ui| {
                    self.render_tools_contents(ui);
                });
            self.show_tools = open;
        }

        if self.show_media_bin {
            let mut open = self.show_media_bin;
            egui::Window::new("Project Files ファイル")
                .id(egui::Id::new("floating_media_bin_window"))
                .open(&mut open)
                .collapsible(true)
                .resizable(true)
                .default_pos(Pos2::new(230.0, 74.0))
                .default_size(vec2(235.0, 420.0))
                .frame(win_surface_frame)
                .show(ctx, |ui| {
                    self.render_media_bin_contents(ui);
                });
            self.show_media_bin = open;
        }

        if self.show_inspector {
            let mut open = self.show_inspector;
            egui::Window::new("Inspector インスペクタ")
                .id(egui::Id::new("floating_inspector_window"))
                .open(&mut open)
                .collapsible(true)
                .resizable(true)
                .default_pos(Pos2::new(1160.0, 74.0))
                .default_size(vec2(260.0, 440.0))
                .frame(win_inspector_frame)
                .show(ctx, |ui| {
                    self.render_inspector_contents(ui);
                });
            self.show_inspector = open;
        }
    }

    fn render_tools_contents(&mut self, ui: &mut egui::Ui) {
        if let Some(picked) = render_tool_rail(ui, self.active_tool) {
            self.active_tool = picked;
            self.status_message = format!("Tool: {} ({})", picked.label(), picked.jp_label());
        }
    }

    fn render_media_bin_contents(&mut self, ui: &mut egui::Ui) {
        let snap = self.engine.snapshot().clone();
        if let Some(action) = render_media_bin(ui, &snap, &mut self.media_bin) {
            match action {
                MediaBinAction::OpenImportPicker => {
                    self.file_picker.open();
                }
                MediaBinAction::SelectClip(clip_id) => {
                    self.timeline.selected_clip = Some(clip_id);
                }
                MediaBinAction::AddMediaToTimeline(media_id) => {
                    if let Err(err) = self.add_media_to_timeline(media_id) {
                        self.status_message = err;
                    }
                }
            }
        }
    }

    fn render_inspector_contents(&mut self, ui: &mut egui::Ui) {
        if let Some(action) = render_inspector(
            ui,
            &mut self.engine,
            self.timeline.selected_clip,
            self.ipc_server.as_ref().map(IpcSessionServer::socket_path),
        ) {
            match action {
                InspectorAction::Status(msg) => {
                    self.status_message = msg;
                }
                InspectorAction::EffectsChanged { status } => {
                    self.viewport.cached_key = (0, -1, 0, 0);
                    self.status_message = status;
                }
                InspectorAction::SpawnVpaint {
                    clip_id,
                    document_path,
                    status,
                } => {
                    let launch_msg = self
                        .spawn_vpaint_for_clip(clip_id, &document_path)
                        .unwrap_or_else(|e| e);
                    self.status_message = format!("{status} · {launch_msg}");
                }
            }
        }
    }

    fn render_export_dialog(&mut self, ctx: &egui::Context) {
        let theme = self.theme;
        let fg = text_color(theme);
        let muted = muted_text_color(theme);
        let accent = accent_color(theme);
        let mut open = self.show_export_dialog;
        let mut do_export = false;
        let mut do_close = false;

        let frame = egui::Frame::window(ctx.style().as_ref())
            .fill(surface_fill(theme))
            .stroke(Stroke::NONE)
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::same(14));

        egui::Window::new("Export Sequence  書き出し")
            .id(egui::Id::new("export_sequence_dialog"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .default_pos(ctx.screen_rect().center() - vec2(210.0, 175.0))
            .fixed_size(vec2(420.0, 0.0))
            .frame(frame)
            .show(ctx, |ui| {
                jp_heading(ui, "EXPORT SEQUENCE", "書き出し");
                ui.add_space(4.0);

                egui::Grid::new("export_dialog_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Output").size(11.5).color(muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.export_output_path)
                                .desired_width(290.0),
                        );
                        ui.end_row();

                        ui.label(egui::RichText::new("Resolution").size(11.5).color(muted));
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                for (w, h, label) in [
                                    (1920, 1080, "1920×1080"),
                                    (1280, 720, "1280×720"),
                                    (3840, 2160, "3840×2160"),
                                ] {
                                    let selected =
                                        self.export_width == w && self.export_height == h;
                                    if selectable(ui, selected, label).clicked() {
                                        self.export_width = w;
                                        self.export_height = h;
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::DragValue::new(&mut self.export_width)
                                        .range(16..=7680)
                                        .prefix("W "),
                                );
                                ui.label(egui::RichText::new("×").color(muted));
                                ui.add(
                                    egui::DragValue::new(&mut self.export_height)
                                        .range(16..=4320)
                                        .prefix("H "),
                                );
                            });
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Codec").size(11.5).color(muted));
                        ui.horizontal(|ui| {
                            selectable_value(
                                ui,
                                &mut self.export_codec,
                                ExportCodec::H264,
                                "H.264",
                            );
                            selectable_value(ui, &mut self.export_codec, ExportCodec::Hevc, "HEVC");
                            selectable_value(ui, &mut self.export_codec, ExportCodec::Vp9, "VP9");
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("CRF").size(11.5).color(muted));
                        ui.add(egui::Slider::new(&mut self.export_crf, 0..=51));
                        ui.end_row();

                        ui.label(egui::RichText::new("Hardware").size(11.5).color(muted));
                        ui.checkbox(&mut self.export_hw_vaapi, "VA-API hardware encode");
                        ui.end_row();

                        ui.label(egui::RichText::new("Audio").size(11.5).color(muted));
                        ui.checkbox(&mut self.export_include_audio, "Include audio (AAC / Opus)");
                        ui.end_row();
                    });

                ui.add_space(8.0);
                if !self.export_status.is_empty() {
                    let is_err = self.export_status.starts_with("Export failed:");
                    ui.label(
                        egui::RichText::new(&self.export_status)
                            .size(11.0)
                            .color(if is_err { accent } else { fg }),
                    );
                    ui.add_space(6.0);
                }

                ui.horizontal(|ui| {
                    if button(ui, "Export").clicked() {
                        do_export = true;
                    }
                    if button(ui, "Close").clicked() {
                        do_close = true;
                    }
                });
            });

        if do_export {
            self.run_export_sequence();
        }
        if do_close {
            open = false;
        }
        self.show_export_dialog = open;
    }

    /// Runs `FfmpegSequenceExporter` over the current timeline using the dialog's settings.
    ///
    /// Never panics when `ffmpeg` is missing or fails to encode; surfaces errors in status strings.
    pub fn run_export_sequence(&mut self) {
        let fps = self.engine.snapshot().fps;
        let width = self.export_width.max(16);
        let height = self.export_height.max(16);
        let output_path = PathBuf::from(self.export_output_path.trim());
        if output_path.as_os_str().is_empty() {
            let msg = "Export failed: output path is empty".to_owned();
            self.export_status = msg.clone();
            self.status_message = msg;
            return;
        }

        let config = ExportConfig {
            output_path: output_path.clone(),
            width,
            height,
            fps_num: fps.num,
            fps_den: fps.den,
            codec: self.export_codec,
            crf: self.export_crf,
            hw_vaapi: self.export_hw_vaapi,
            include_audio: self.export_include_audio,
            sample_rate: self.engine.snapshot().sample_rate,
            audio_channels: 2,
        };
        let mut exporter = FfmpegSequenceExporter::new(config);
        let mut last_progress = (0_u64, 0_u64);
        match self
            .engine
            .export_sequence_with(&mut exporter, width, height, |done, total| {
                last_progress = (done, total);
            }) {
            Ok(frames) => {
                let msg = format!(
                    "Exported {frames} frame(s) ({}×{}, {}) to {}",
                    width,
                    height,
                    self.export_codec.label(),
                    output_path.display()
                );
                self.export_status = msg.clone();
                self.status_message = msg;
            }
            Err(err) => {
                let msg = if last_progress.1 > 0 {
                    format!(
                        "Export failed ({}/{} frames): {err}",
                        last_progress.0, last_progress.1
                    )
                } else {
                    format!("Export failed: {err}")
                };
                self.export_status = msg.clone();
                self.status_message = msg;
            }
        }
    }

    fn render_radial_menu(&mut self, ctx: &egui::Context) {
        #[derive(Copy, Clone)]
        enum RadialSlice {
            Tools,
            Files,
            Inspector,
            Import,
            PlayPause,
            Undo,
        }

        let slices = [
            (RadialSlice::Tools, "Tools", "道具", self.show_tools, true),
            (
                RadialSlice::Files,
                "Files",
                "ファイル",
                self.show_media_bin,
                true,
            ),
            (
                RadialSlice::Inspector,
                "Inspector",
                "設定",
                self.show_inspector,
                true,
            ),
            (RadialSlice::Import, "Import", "読込", false, true),
            (
                RadialSlice::PlayPause,
                if self.engine.is_playing() {
                    "Pause"
                } else {
                    "Play"
                },
                if self.engine.is_playing() {
                    "停止"
                } else {
                    "再生"
                },
                self.engine.is_playing(),
                true,
            ),
            (
                RadialSlice::Undo,
                "Undo",
                "戻す",
                false,
                self.engine.can_undo(),
            ),
        ];

        let outer_r = 148.0_f32;
        let inner_r = 46.0_f32;
        let screen = ctx.screen_rect();
        let center = Pos2::new(
            self.radial_origin.x.clamp(
                screen.left() + outer_r + 12.0,
                screen.right() - outer_r - 12.0,
            ),
            self.radial_origin.y.clamp(
                screen.top() + outer_r + 12.0,
                screen.bottom() - outer_r - 12.0,
            ),
        );

        let theme = self.theme;
        let accent = accent_color(theme);
        let fg = text_color(theme);
        let muted = muted_text_color(theme);
        let surface = surface_fill(theme);

        let mut picked: Option<RadialSlice> = None;
        let mut close_menu = false;

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close_menu = true;
        }

        let area_rect = egui::Rect::from_center_size(center, Vec2::splat(outer_r * 2.0 + 16.0));
        egui::Area::new(egui::Id::new("vpaint_video_radial_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(area_rect.min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(area_rect.size(), egui::Sense::click());
                let painter = ui.painter();
                let c = rect.center();
                let pointer_pos = ui.input(|i| i.pointer.hover_pos());
                let hovered_idx = pointer_pos.and_then(|pos| {
                    let delta = pos - c;
                    let dist = delta.length();
                    if dist >= inner_r && dist <= outer_r {
                        // Start angle at -PI/2 (top slice centered upward).
                        let mut ang = delta.y.atan2(delta.x) + std::f32::consts::FRAC_PI_2;
                        let half_step = TAU / (slices.len() as f32 * 2.0);
                        ang = (ang + half_step).rem_euclid(TAU);
                        let idx = (ang / (TAU / slices.len() as f32)).floor() as usize;
                        Some(idx.min(slices.len() - 1))
                    } else {
                        None
                    }
                });

                // Soft sakura drop glow ring behind wheel.
                painter.circle_filled(
                    c,
                    outer_r + 4.0,
                    Color32::from_rgba_unmultiplied(
                        SAKURA.r(),
                        SAKURA.g(),
                        SAKURA.b(),
                        if theme == Theme::Dark { 34 } else { 85 },
                    ),
                );

                let step = TAU / slices.len() as f32;
                let gap = 0.03_f32;
                let segments = 14usize;
                for (i, &(_kind, label, jp, active, enabled)) in slices.iter().enumerate() {
                    let is_hovered = hovered_idx == Some(i) && enabled;
                    let a0 = -std::f32::consts::FRAC_PI_2 + i as f32 * step - step * 0.5 + gap;
                    let a1 = a0 + step - gap * 2.0;

                    let mut points = Vec::with_capacity((segments + 1) * 2);
                    for s in 0..=segments {
                        let t = s as f32 / segments as f32;
                        let a = egui::lerp(a0..=a1, t);
                        points.push(c + vec2(a.cos() * outer_r, a.sin() * outer_r));
                    }
                    for s in (0..=segments).rev() {
                        let t = s as f32 / segments as f32;
                        let a = egui::lerp(a0..=a1, t);
                        points.push(c + vec2(a.cos() * inner_r, a.sin() * inner_r));
                    }

                    let fill = if is_hovered {
                        accent
                    } else if active {
                        Color32::from_rgba_unmultiplied(
                            SAKURA.r(),
                            SAKURA.g(),
                            SAKURA.b(),
                            if theme == Theme::Dark { 70 } else { 185 },
                        )
                    } else {
                        Color32::from_rgba_unmultiplied(surface.r(), surface.g(), surface.b(), 238)
                    };
                    let stroke = Stroke::new(
                        if is_hovered { 2.0_f32 } else { 1.0_f32 },
                        if is_hovered { Color32::WHITE } else { SAKURA },
                    );
                    painter.add(Shape::convex_polygon(points, fill, stroke));

                    let mid_a = (a0 + a1) * 0.5;
                    let mid_r = (inner_r + outer_r) * 0.52;
                    let label_pos = c + vec2(mid_a.cos() * mid_r, mid_a.sin() * mid_r);
                    let label_color = if is_hovered {
                        toolbar_fill(theme)
                    } else if !enabled {
                        muted.gamma_multiply(0.55)
                    } else {
                        fg
                    };
                    let jp_color = if is_hovered {
                        toolbar_fill(theme)
                    } else if !enabled {
                        muted.gamma_multiply(0.45)
                    } else {
                        accent
                    };
                    painter.text(
                        label_pos - vec2(0.0, 6.0),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::new(12.5, FontFamily::Name("vpaint-radial".into())),
                        label_color,
                    );
                    painter.text(
                        label_pos + vec2(0.0, 9.0),
                        Align2::CENTER_CENTER,
                        jp,
                        FontId::proportional(9.5),
                        jp_color,
                    );
                }

                // Inner hub circle.
                painter.circle_filled(c, inner_r - 4.0, surface);
                painter.circle_stroke(c, inner_r - 4.0, Stroke::new(1.5_f32, accent));
                painter.text(
                    c - vec2(0.0, 5.0),
                    Align2::CENTER_CENTER,
                    "桜",
                    FontId::proportional(15.0),
                    accent,
                );
                painter.text(
                    c + vec2(0.0, 12.0),
                    Align2::CENTER_CENTER,
                    "CLOSE",
                    FontId::monospace(7.5),
                    muted,
                );

                if response.clicked() {
                    if let Some(idx) = hovered_idx {
                        let (kind, _, _, _, enabled) = slices[idx];
                        if enabled {
                            picked = Some(kind);
                        }
                    } else {
                        close_menu = true;
                    }
                }
            });

        // Clicking outside the radial wheel area closes it.
        if !close_menu
            && picked.is_none()
            && ctx.input(|i| {
                i.pointer.any_click()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| p.distance(center) > outer_r + 6.0)
            })
        {
            close_menu = true;
        }

        if let Some(choice) = picked {
            match choice {
                RadialSlice::Tools => self.toggle_tools(),
                RadialSlice::Files => self.toggle_media_bin(),
                RadialSlice::Inspector => self.toggle_inspector(),
                RadialSlice::Import => self.file_picker.open(),
                RadialSlice::PlayPause => {
                    self.engine.toggle_play();
                    self.status_message = if self.engine.is_playing() {
                        "Playing".to_owned()
                    } else {
                        "Paused".to_owned()
                    };
                }
                RadialSlice::Undo => {
                    if self.engine.undo() {
                        self.status_message = "Undid last action".to_owned();
                    }
                }
            }
            self.show_radial_menu = false;
        } else if close_menu {
            self.show_radial_menu = false;
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let mut play_toggle = false;
        let mut step_back = false;
        let mut pause = false;
        let mut play = false;
        let mut tool_select = false;
        let mut tool_razor = false;
        let mut do_undo = false;
        let mut do_redo = false;
        let mut do_ripple_del = false;
        let mut toggle_radial = false;

        ctx.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            let shift = i.modifiers.shift;
            if i.key_pressed(egui::Key::Space) {
                play_toggle = true;
            }
            if !cmd && i.key_pressed(egui::Key::J) {
                step_back = true;
            }
            if !cmd && i.key_pressed(egui::Key::K) {
                pause = true;
            }
            if !cmd && i.key_pressed(egui::Key::L) {
                play = true;
            }
            if !cmd && i.key_pressed(egui::Key::V) {
                tool_select = true;
            }
            if !cmd && i.key_pressed(egui::Key::C) {
                tool_razor = true;
            }
            if !cmd && i.key_pressed(egui::Key::Tab) {
                toggle_radial = true;
            }
            if cmd && i.key_pressed(egui::Key::Z) {
                if shift {
                    do_redo = true;
                } else {
                    do_undo = true;
                }
            }
            if cmd && i.key_pressed(egui::Key::Y) {
                do_redo = true;
            }
            if i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace) {
                do_ripple_del = true;
            }
        });

        if toggle_radial && self.window_design == WindowDesign::Radial {
            self.toggle_radial_menu(ctx);
        }
        if play_toggle {
            self.engine.toggle_play();
        }
        if step_back {
            self.engine.pause();
            self.engine.step_frames(-5);
        }
        if pause {
            self.engine.pause();
        }
        if play {
            self.engine.play();
        }
        if tool_select {
            self.active_tool = VideoTool::Select;
            self.status_message = "Tool: Select".to_owned();
        }
        if tool_razor {
            self.active_tool = VideoTool::Razor;
            self.status_message = "Tool: Razor".to_owned();
        }
        if do_undo && self.engine.undo() {
            self.status_message = "Undid last action".to_owned();
        }
        if do_redo && self.engine.redo() {
            self.status_message = "Redid action".to_owned();
        }
        if do_ripple_del {
            let _ = self.ripple_delete_selected();
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            if let Some(path) = file.path {
                if is_media_extension(&path) {
                    self.import_media_path(&path);
                } else {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    self.status_message = format!("Unsupported media extension: {name}");
                }
            }
        }
    }
}

impl eframe::App for VideoEditorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(server) = &self.ipc_server {
            let statuses = self.engine.poll_ipc_updates(server);
            let mut accepted_count = 0usize;
            let mut invalidated_total = 0usize;
            for status in statuses {
                if let SessionUpdateStatus::Accepted {
                    invalidated_entries,
                } = status
                {
                    accepted_count += 1;
                    invalidated_total += invalidated_entries;
                }
            }
            if accepted_count > 0 {
                self.viewport.cached_key = (0, -1, 0, 0);
                self.status_message = format!(
                    "Applied {accepted_count} live vpaint update(s) ({invalidated_total} cache entries invalidated)"
                );
                ctx.request_repaint();
            }
        }

        let now = Instant::now();
        if let Some(prev) = self.last_frame_time {
            let dt = now.duration_since(prev).as_secs_f64().clamp(0.0, 0.1);
            if self.engine.is_playing() {
                if let Some(backend) = self.audio_backend.as_mut() {
                    if !backend.is_running() {
                        let _ = backend.start();
                    }
                    let frames = ((dt * f64::from(DEFAULT_SAMPLE_RATE)).round() as usize).max(1);
                    self.audio_scratch.resize(frames * 2, 0.0);
                    let start_samples = self.engine.clock().current_samples();
                    let written = self.engine.fill_audio_buffer(&mut self.audio_scratch);
                    let gain = if self.viewport.muted {
                        0.0
                    } else {
                        self.viewport.volume
                    };
                    if (gain - 1.0).abs() > f32::EPSILON {
                        for sample in &mut self.audio_scratch {
                            *sample *= gain;
                        }
                    }
                    let push_result = backend.push_samples(&self.audio_scratch);
                    if backend.kind() != AudioBackendKind::Null
                        && let Ok(wrote) = push_result
                    {
                        // Both fill_audio_buffer and LinuxAlsaPipewireBackend::push_samples
                        // advance the shared AudioMasterClock; reconcile to 1.0x real-time.
                        let advance = if wrote > 0 { wrote } else { written };
                        self.engine
                            .clock()
                            .seek_samples(start_samples + advance as i64);
                    }
                    self.enforce_playback_bounds();
                } else {
                    self.engine.advance_by_seconds(dt);
                }
                ctx.request_repaint();
            } else if let Some(backend) = self.audio_backend.as_mut()
                && backend.is_running()
            {
                let _ = backend.stop();
            }
        }
        self.last_frame_time = Some(now);
        self.render_ui(ctx);
    }
}
