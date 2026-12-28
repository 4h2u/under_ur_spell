//! Top-level `eframe::App` shell assembling tab strip, menu bar, tool rail, viewport, timeline, inspector, and status bar.

use std::collections::HashMap;
use std::time::Instant;

use egui::{Color32, Pos2, Stroke, TextureHandle, vec2};
use vpaint_video_engine::{IpcSessionServer, PlaybackEngine, SessionUpdateStatus};
use vpaint_video_model::{ClipId, Ticks, TimelineCommand, TrackKind};

use crate::inspector::{InspectorAction, render_inspector, request_and_apply_vpaint_link};
use crate::theme::{
    ACCENT_PINK, BG_HEADER, BG_PANEL, BG_ROOT, BORDER, TEXT_MUTED, TEXT_PRIMARY, apply_theme,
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
    pub show_inspector: bool,
    pub interop_label: String,
    pub status_message: String,
    pub(crate) ipc_server: Option<IpcSessionServer>,
    filmstrips: HashMap<ClipId, TextureHandle>,
    last_frame_time: Option<Instant>,
    last_prefetch_ticks: Option<Ticks>,
}

impl VideoEditorApp {
    /// Creates the app from an `eframe::CreationContext`, applying the dark sakura-pink theme
    /// and probing GPU interop capabilities when a `wgpu` render state is present.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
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
        Self::build(interop_label, ipc_server)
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
            show_inspector: false,
            interop_label,
            status_message,
            ipc_server,
            filmstrips: HashMap::new(),
            last_frame_time: None,
            last_prefetch_ticks: Some(initial_ticks),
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
        self.handle_shortcuts(ctx);

        // 1. Project tab strip.
        egui::TopBottomPanel::top("project_tabs")
            .exact_height(28.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_ROOT)
                    .inner_margin(egui::Margin::symmetric(8, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let project_name = self.engine.snapshot().name.clone();
                    let tab_resp = ui.add(
                        egui::Button::new(
                            egui::RichText::new(format!("{project_name} •"))
                                .size(11.5)
                                .strong()
                                .color(TEXT_PRIMARY),
                        )
                        .fill(BG_PANEL)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .min_size(vec2(106.0, 22.0)),
                    );
                    let r = tab_resp.rect;
                    ui.painter().line_segment(
                        [
                            Pos2::new(r.left() + 2.0, r.bottom()),
                            Pos2::new(r.right() - 2.0, r.bottom()),
                        ],
                        Stroke::new(2.0_f32, ACCENT_PINK),
                    );
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("+").size(12.0).color(TEXT_MUTED),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE),
                        )
                        .on_hover_text("New project tab")
                        .clicked()
                    {
                        self.status_message = "Single-project workspace active".to_owned();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let inspector_btn =
                            egui::Button::new(egui::RichText::new("Inspector").size(11.0).color(
                                if self.show_inspector {
                                    ACCENT_PINK
                                } else {
                                    TEXT_PRIMARY
                                },
                            ))
                            .fill(if self.show_inspector {
                                Color32::from_rgba_unmultiplied(0xe8, 0x8c, 0xa5, 32)
                            } else {
                                BG_PANEL
                            })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if self.show_inspector {
                                    ACCENT_PINK
                                } else {
                                    BORDER
                                },
                            ));
                        if ui.add(inspector_btn).clicked() {
                            self.toggle_inspector();
                        }
                    });
                });
            });

        // 2. NLE Menu bar.
        egui::TopBottomPanel::top("menu_bar")
            .exact_height(24.0)
            .frame(egui::Frame::new().fill(BG_HEADER).inner_margin(egui::Margin::symmetric(8, 0)))
            .show(ctx, |ui| {
                egui::menu::bar(ui, |ui| {
                    ui.menu_button("File", |ui| {
                        if ui.button("Reset Demo Project").clicked() {
                            self.engine = PlaybackEngine::new_demo();
                            self.filmstrips.clear();
                            self.timeline.selected_clip = self.engine.snapshot().clips.clip_id.first().copied();
                            self.status_message = "Reloaded Project_01 demo".to_owned();
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Quit").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                    ui.menu_button("Edit", |ui| {
                        if ui.add_enabled(self.engine.can_undo(), egui::Button::new("Undo\tCtrl+Z")).clicked() {
                            self.engine.undo();
                            self.status_message = "Undid last action".to_owned();
                            ui.close_menu();
                        }
                        if ui.add_enabled(self.engine.can_redo(), egui::Button::new("Redo\tCtrl+Y")).clicked() {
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
                            .add_enabled(self.timeline.selected_clip.is_some(), egui::Button::new("Ripple Delete\tDel"))
                            .clicked()
                        {
                            if let Err(err) = self.ripple_delete_selected() {
                                self.status_message = err;
                            }
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Sequence", |ui| {
                        if ui.button(if self.engine.is_playing() { "Pause\tSpace" } else { "Play\tSpace" }).clicked() {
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
                            .add_enabled(self.timeline.selected_clip.is_some(), egui::Button::new("Edit in vpaint"))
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
                        ui.label(egui::RichText::new("Cross Dissolve (active on V1)").color(TEXT_MUTED));
                        ui.label(egui::RichText::new("Effects rack coming soon").color(TEXT_MUTED));
                    });
                    ui.menu_button("Export", |ui| {
                        if ui.button("Export Sequence...").clicked() {
                            self.status_message = "Export queue ready (preview stub)".to_owned();
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("View", |ui| {
                        let mut snap_on = self.timeline.snap_enabled;
                        if ui.checkbox(&mut snap_on, "Snap").changed() {
                            self.toggle_snap();
                        }
                        let mut insp = self.show_inspector;
                        if ui.checkbox(&mut insp, "Inspector").changed() {
                            self.toggle_inspector();
                        }
                        ui.checkbox(&mut self.viewport.quality_half, "Half-Resolution Preview");
                    });
                    ui.menu_button("Window", |ui| {
                        if ui.button("Toggle Inspector").clicked() {
                            self.toggle_inspector();
                            ui.close_menu();
                        }
                        if ui.button("Reset Timeline Zoom").clicked() {
                            self.timeline.pixels_per_sec = 10.0;
                            self.status_message = "Timeline zoom reset".to_owned();
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Help", |ui| {
                        if ui.button("Keyboard Shortcuts").clicked() {
                            self.status_message =
                                "Space: Play | J/K/L: Transport | V: Select | C: Razor | Ctrl+Z/Y: Undo/Redo | Del: Ripple Delete"
                                    .to_owned();
                            ui.close_menu();
                        }
                    });
                });
            });

        // 3. Bottom status bar.
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(22.0)
            .frame(egui::Frame::new().fill(BG_HEADER).inner_margin(egui::Margin::symmetric(10, 0)))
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
                    "{}×{}  |  {}  |  Zoom {}  |  ({})  |  {} Video / {} Audio Tracks  |  {}  |  {}  |  Cache {:.0}%  |  p95 {:.1} ms",
                    snap.width,
                    snap.height,
                    fps_label,
                    self.viewport.scale_label(),
                    tc,
                    snap.video_track_count(),
                    snap.audio_track_count(),
                    snap.name,
                    self.interop_label,
                    cache_pct,
                    p95_ms,
                );
                ui.horizontal_centered(|ui| {
                    ui.label(egui::RichText::new(summary).size(10.5).monospace().color(TEXT_MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(&self.status_message)
                                .size(10.5)
                                .color(ACCENT_PINK),
                        );
                    });
                });
            });

        // 4. Bottom timeline dock.
        egui::TopBottomPanel::bottom("timeline_panel")
            .resizable(true)
            .default_height(286.0)
            .min_height(180.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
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

        // 5. Left vertical tool rail.
        egui::SidePanel::left("tool_rail")
            .resizable(false)
            .exact_width(185.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                if let Some(picked) = render_tool_rail(ui, self.active_tool) {
                    self.active_tool = picked;
                    self.status_message = format!("Tool: {}", picked.label());
                }
            });

        // 6. Optional collapsible right Inspector panel.
        if self.show_inspector {
            egui::SidePanel::right("inspector_panel")
                .resizable(true)
                .default_width(250.0)
                .min_width(210.0)
                .frame(
                    egui::Frame::new()
                        .fill(BG_PANEL)
                        .inner_margin(egui::Margin::same(10))
                        .stroke(Stroke::new(1.0_f32, BORDER)),
                )
                .show(ctx, |ui| {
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
                });
        }

        // 7. Central preview viewport.
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_ROOT))
            .show(ctx, |ui| {
                render_viewport(ui, ctx, &mut self.engine, &mut self.viewport);
            });

        let cur_ticks = self.engine.current_ticks();
        if self.last_prefetch_ticks != Some(cur_ticks) {
            self.engine.prefetch_around_playhead(4);
            self.last_prefetch_ticks = Some(cur_ticks);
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
                self.engine.advance_by_seconds(dt);
                ctx.request_repaint();
            }
        }
        self.last_frame_time = Some(now);
        self.render_ui(ctx);
    }
}
