//! Live GUI MCP Bridge (`MCP → Live MCP Bridge`).
//!
//! Listens on a local Unix domain socket (`vpaint_mcp::live::default_live_socket_path()`)
//! with mode `0600` on Linux/macOS, or an authenticated `127.0.0.1` loopback TCP
//! listener on Windows, and forwards incoming `live_*` MCP tool calls to
//! `EditorApp::update` on the UI thread, pushing real GUI undo steps and
//! updating the GPU canvas immediately.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(not(unix))]
use std::net::{SocketAddr, TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};

use eframe::egui;
use serde_json::{Value, json};
use vpaint_core::geom::{Point, Rect};
use vpaint_core::{
    BlendMode, EffectSpec, Rgba8, Selection, SelectionCombineMode, Surface, apply_effect,
    apply_masked, blend_over,
};
use vpaint_headless::{
    ChainStep, default_workflows_dir, effect_name, list_workflows, load_workflow, parse_step_value,
    write_atomic_image,
};
use vpaint_mcp::contact_sheet::{
    CheckerboardMode, ContactTile, CropRect, DEFAULT_TILE_SIZE, apply_crop, compose_contact_sheet,
    decode_image_base64, encode_surface_png_base64, prepare_preview_surface_with_grid,
};
use vpaint_mcp::draw_ops::{execute_draw_batch, parse_points_array};
use vpaint_ai::invoke::{SidecarJob, format_sam_prompt_points, run_sidecar_job};
use vpaint_mcp::mask_ops::{
    HoleFillMode, clear_masked, combine_optional_mask, compute_mask_stats, extract_cutout,
    fill_masked_color, fill_masked_content_aware, finalize_ai_mask, mask_ellipse, mask_from_alpha,
    mask_magic_wand, mask_polygon, mask_rect, move_selection, parse_optional_mask_index,
    parse_sam_prompt_points_and_box, parse_selection_combine_mode, render_mask_preview,
};
use vpaint_mcp::metrics::compute_metrics;
use vpaint_mcp::tools::ToolResult;

use crate::app::{DragState, EditorApp};

/// Ready-to-paste Live GUI MCP client config JSON for Claude Desktop / Cursor / Codex / Antigravity.
#[cfg(target_os = "windows")]
pub(crate) const MCP_LIVE_CLIENT_CONFIG_JSON: &str =
    r#"{"mcpServers":{"vpaint-live":{"command":"vpaint-mcp-live.exe","args":[]}}}"#;

/// Ready-to-paste Live GUI MCP client config JSON for Claude Desktop / Cursor / Codex / Antigravity.
#[cfg(not(target_os = "windows"))]
pub(crate) const MCP_LIVE_CLIENT_CONFIG_JSON: &str =
    r#"{"mcpServers":{"vpaint-live":{"command":"vpaint","args":["--mcp-live"]}}}"#;

const MAX_SWEEP_VARIANTS: usize = 16;

pub(crate) struct LiveRequest {
    pub(crate) tool: String,
    pub(crate) arguments: Value,
    pub(crate) reply: mpsc::SyncSender<Value>,
}

/// Active Live MCP Bridge listener state owned by [`EditorApp`].
pub(crate) struct McpLiveBridge {
    stop: Arc<AtomicBool>,
    socket_path: PathBuf,
    #[cfg(not(unix))]
    tcp_port: u16,
    receiver: mpsc::Receiver<LiveRequest>,
    pub(crate) requests_handled: u64,
    pub(crate) last_tool: Option<String>,
}

impl McpLiveBridge {
    pub(crate) fn socket_path(&self) -> &Path {
        &self.socket_path
    }
}

impl Drop for McpLiveBridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(unix)]
        {
            // Wake the blocking `accept()` call on the listener thread.
            let _ = UnixStream::connect(&self.socket_path);
        }
        #[cfg(not(unix))]
        {
            // Wake the blocking `accept()` call on the TCP listener thread.
            let addr = SocketAddr::from(([127, 0, 0, 1], self.tcp_port));
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(150));
        }
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

impl EditorApp {
    /// Returns `true` when the Live MCP Bridge is actively listening.
    pub(crate) fn is_mcp_live_active(&self) -> bool {
        self.mcp_live.is_some()
    }

    /// Copies the ready-to-paste `vpaint --mcp-live` client JSON snippet to the clipboard.
    pub(crate) fn copy_mcp_live_client_config(&mut self, ctx: &egui::Context) {
        ctx.copy_text(MCP_LIVE_CLIENT_CONFIG_JSON.to_owned());
        self.status = "Copied Live MCP client config JSON to clipboard.".to_owned();
        self.error = None;
    }

    /// Toggles the Live MCP Bridge on or off.
    pub(crate) fn toggle_mcp_live_bridge(&mut self, ctx: &egui::Context) {
        if self.mcp_live.is_some() {
            self.stop_mcp_live_bridge();
        } else {
            self.start_mcp_live_bridge(ctx);
        }
    }

    /// Starts the Live MCP Bridge Unix socket listener.
    #[cfg(unix)]
    pub(crate) fn start_mcp_live_bridge(&mut self, ctx: &egui::Context) {
        if self.mcp_live.is_some() {
            return;
        }
        let socket_path = vpaint_mcp::live::default_live_socket_path();
        if let Some(parent) = socket_path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            self.error = Some(format!(
                "Live MCP Bridge: failed to create socket directory `{}`: {err}",
                parent.display()
            ));
            return;
        }

        if let Ok(meta) = std::fs::symlink_metadata(&socket_path) {
            if !meta.file_type().is_socket() {
                self.error = Some(format!(
                    "Live MCP Bridge: refusing to remove non-socket path `{}`",
                    socket_path.display()
                ));
                return;
            }
            if UnixStream::connect(&socket_path).is_ok() {
                self.error = Some(format!(
                    "Live MCP Bridge: another instance is already listening at {}",
                    socket_path.display()
                ));
                return;
            }
            if let Err(err) = std::fs::remove_file(&socket_path) {
                self.error = Some(format!(
                    "Live MCP Bridge: failed to remove stale socket `{}`: {err}",
                    socket_path.display()
                ));
                return;
            }
        }

        let listener = match UnixListener::bind(&socket_path) {
            Ok(l) => l,
            Err(err) => {
                self.error = Some(format!(
                    "Live MCP Bridge: failed to bind `{}`: {err}",
                    socket_path.display()
                ));
                return;
            }
        };

        if let Err(err) =
            std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
        {
            drop(listener);
            let _ = std::fs::remove_file(&socket_path);
            self.error = Some(format!(
                "Live MCP Bridge: failed to set 0600 permissions on `{}`: {err}",
                socket_path.display()
            ));
            return;
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel::<LiveRequest>();
        let ctx_clone = ctx.clone();
        let sock_display = socket_path.display().to_string();

        if let Err(err) = std::thread::Builder::new()
            .name("vpaint-mcp-live".to_owned())
            .spawn(move || {
                run_live_listener_loop(listener, stop_thread, tx, ctx_clone);
            })
        {
            let _ = std::fs::remove_file(&socket_path);
            self.error = Some(format!(
                "Live MCP Bridge: failed to spawn listener thread: {err}"
            ));
            return;
        }

        self.mcp_live = Some(McpLiveBridge {
            stop,
            socket_path,
            receiver: rx,
            requests_handled: 0,
            last_tool: None,
        });
        self.error = None;
        self.status = format!("Live MCP Bridge active at {sock_display}");
    }

    /// Starts the Live MCP Bridge authenticated `127.0.0.1` loopback TCP listener.
    #[cfg(not(unix))]
    pub(crate) fn start_mcp_live_bridge(&mut self, ctx: &egui::Context) {
        if self.mcp_live.is_some() {
            return;
        }
        let socket_path = vpaint_mcp::live::default_live_socket_path();
        if let Some(parent) = socket_path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            self.error = Some(format!(
                "Live MCP Bridge: failed to create endpoint directory `{}`: {err}",
                parent.display()
            ));
            return;
        }

        if let Ok(raw) = std::fs::read_to_string(&socket_path)
            && let Ok(parsed) = serde_json::from_str::<Value>(raw.trim())
            && let Some(existing_port) = parsed
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .filter(|&p| p > 0)
        {
            let existing_addr = SocketAddr::from(([127, 0, 0, 1], existing_port));
            if TcpStream::connect_timeout(&existing_addr, Duration::from_millis(150)).is_ok() {
                self.error = Some(format!(
                    "Live MCP Bridge: another instance is already listening at {}",
                    socket_path.display()
                ));
                return;
            }
        }

        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(err) => {
                self.error = Some(format!(
                    "Live MCP Bridge: failed to bind 127.0.0.1 loopback TCP listener: {err}"
                ));
                return;
            }
        };

        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(err) => {
                self.error = Some(format!(
                    "Live MCP Bridge: failed to read local listener address: {err}"
                ));
                return;
            }
        };

        let auth_token = generate_live_auth_token();
        let pid = std::process::id();
        let descriptor = json!({
            "host": "127.0.0.1",
            "port": port,
            "token": auth_token,
            "pid": pid,
        })
        .to_string();

        let tmp_name = format!(
            "{}.{pid}.tmp",
            socket_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("mcp-live.json")
        );
        let tmp_path = socket_path.with_file_name(tmp_name);
        if let Err(err) = std::fs::write(&tmp_path, descriptor.as_bytes()) {
            self.error = Some(format!(
                "Live MCP Bridge: failed to write endpoint file `{}`: {err}",
                tmp_path.display()
            ));
            return;
        }
        // On Windows, `std::fs::rename` fails with ERROR_ALREADY_EXISTS if a stale
        // endpoint file from a previous crash still exists; remove it after verifying
        // above that no live instance is listening on the old port.
        let _ = std::fs::remove_file(&socket_path);
        if let Err(err) = std::fs::rename(&tmp_path, &socket_path) {
            let _ = std::fs::remove_file(&tmp_path);
            self.error = Some(format!(
                "Live MCP Bridge: failed to publish endpoint file `{}`: {err}",
                socket_path.display()
            ));
            return;
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel::<LiveRequest>();
        let ctx_clone = ctx.clone();
        let sock_display = socket_path.display().to_string();

        if let Err(err) = std::thread::Builder::new()
            .name("vpaint-mcp-live".to_owned())
            .spawn(move || {
                run_live_tcp_listener_loop(listener, auth_token, stop_thread, tx, ctx_clone);
            })
        {
            let _ = std::fs::remove_file(&socket_path);
            self.error = Some(format!(
                "Live MCP Bridge: failed to spawn listener thread: {err}"
            ));
            return;
        }

        self.mcp_live = Some(McpLiveBridge {
            stop,
            socket_path,
            tcp_port: port,
            receiver: rx,
            requests_handled: 0,
            last_tool: None,
        });
        self.error = None;
        self.status = format!("Live MCP Bridge active at 127.0.0.1:{port} ({sock_display})");
    }

    /// Stops the Live MCP Bridge and removes its socket / endpoint file.
    pub(crate) fn stop_mcp_live_bridge(&mut self) {
        if let Some(bridge) = self.mcp_live.take() {
            let path = bridge.socket_path.display().to_string();
            drop(bridge);
            self.status = format!("Live MCP Bridge stopped ({path}).");
            self.error = None;
        }
    }

    /// Drains pending Live MCP requests from the listener thread and executes them
    /// directly against the active document on the UI thread.
    pub(crate) fn poll_mcp_live(&mut self, ctx: &egui::Context) {
        let mut pending = Vec::new();
        if let Some(bridge) = &self.mcp_live {
            while let Ok(req) = bridge.receiver.try_recv() {
                pending.push(req);
            }
        }
        if pending.is_empty() {
            return;
        }
        for req in pending {
            let tool_name = req.tool.clone();
            let result = self.execute_live_tool(&req.tool, &req.arguments);
            let value = serde_json::to_value(&result).unwrap_or_else(|_| {
                json!({
                    "content": [{ "type": "text", "text": "internal serialization error" }],
                    "isError": true
                })
            });
            if let Some(bridge) = &mut self.mcp_live {
                bridge.requests_handled = bridge.requests_handled.saturating_add(1);
                bridge.last_tool = Some(tool_name);
            }
            let _ = req.reply.send(value);
        }
        ctx.request_repaint();
    }

    /// Executes one of the 10 Live GUI MCP tools directly against `self.doc` / `self.history`.
    pub(crate) fn execute_live_tool(&mut self, tool: &str, args: &Value) -> ToolResult {
        let res = match tool {
            "live_status" => self.live_tool_status(),
            "live_screenshot" => self.live_tool_screenshot(args),
            "live_layers" => self.live_tool_layers(args),
            "live_draw" => self.live_tool_draw(args),
            "live_paste_image" => self.live_tool_paste_image(args),
            "live_apply_effect" => self.live_tool_apply_effect(args),
            "live_sweep_preview" => self.live_tool_sweep_preview(args),
            "live_selection" => self.live_tool_selection(args),
            "live_selection_edit" => self.live_tool_selection_edit(args),
            "live_undo_redo" => self.live_tool_undo_redo(args),
            "live_export" => self.live_tool_export(args),
            other => Err(format!("unknown live tool `{other}`")),
        };
        res.unwrap_or_else(ToolResult::error)
    }

    fn active_document_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_owned())
    }

    fn live_layers_json(&self) -> Vec<Value> {
        let active_idx = self.doc.active_index();
        self.doc
            .layers()
            .iter()
            .enumerate()
            .map(|(index, layer)| {
                json!({
                    "index": index,
                    "id": layer.id,
                    "name": layer.name,
                    "visible": layer.visible,
                    "opacity": layer.opacity,
                    "blend_mode": serde_json::to_value(layer.blend_mode).unwrap_or_else(|_| json!("normal")),
                    "active": index == active_idx,
                    "is_group": layer.is_group(),
                })
            })
            .collect()
    }

    // -----------------------------------------------------------------------
    // AI Work Zone (Co-Creation Sandbox) helpers
    // -----------------------------------------------------------------------

    /// Copies the human's current `doc.selection()` into `self.ai_zone`.
    pub(crate) fn set_ai_zone_from_selection(&mut self) {
        if let Some(sel) = self.doc.selection().cloned() {
            self.ai_zone = Some(sel);
            self.status = "AI Work Zone set from current selection.".to_owned();
            self.error = None;
        } else {
            self.status = "No active selection to copy into AI Work Zone.".to_owned();
        }
    }

    /// Inverts the active AI Work Zone mask.
    pub(crate) fn invert_ai_zone(&mut self) {
        if let Some(zone) = self.active_ai_zone().cloned() {
            let inverted = zone.inverted();
            self.ai_zone = if inverted.bounds().is_some() {
                Some(inverted)
            } else {
                None
            };
            self.status = "Inverted AI Work Zone.".to_owned();
            self.error = None;
        } else {
            self.status = "No active AI Work Zone to invert.".to_owned();
        }
    }

    /// Clears the active AI Work Zone.
    pub(crate) fn clear_ai_zone(&mut self) {
        if self.ai_zone.take().is_some() {
            self.status = "Cleared AI Work Zone.".to_owned();
            self.error = None;
        }
    }

    /// Clears `self.ai_zone` when a document geometry operation invalidates its
    /// coordinates or dimensions, preventing stale zombie masks from lingering.
    pub(crate) fn on_document_geometry_changed(&mut self, op_label: &str) {
        if self.ai_zone.take().is_some() {
            if self.status.is_empty() {
                self.status = format!("AI Work Zone cleared after {op_label}.");
            } else {
                self.status
                    .push_str(&format!(" (AI Work Zone cleared after {op_label})"));
            }
        }
    }

    /// Rescales `self.ai_zone` to `(new_w, new_h)` using nearest-neighbor sampling
    /// so image resampling preserves the AI Work Zone accurately.
    pub(crate) fn rescale_ai_zone_to(&mut self, new_w: u32, new_h: u32) {
        let Some(zone) = self.ai_zone.take() else {
            return;
        };
        if new_w == 0 || new_h == 0 || zone.width() == 0 || zone.height() == 0 {
            return;
        }
        if zone.width() == new_w && zone.height() == new_h {
            self.ai_zone = Some(zone);
            return;
        }
        let old_w = zone.width();
        let old_h = zone.height();
        let old_mask = zone.mask();
        let mut new_mask = vec![0u8; (new_w as usize).saturating_mul(new_h as usize)];
        for y in 0..new_h {
            let src_y = ((u64::from(y) * u64::from(old_h)) / u64::from(new_h))
                .min(u64::from(old_h - 1)) as usize;
            for x in 0..new_w {
                let src_x = ((u64::from(x) * u64::from(old_w)) / u64::from(new_w))
                    .min(u64::from(old_w - 1)) as usize;
                new_mask[(y as usize) * (new_w as usize) + (x as usize)] =
                    old_mask[src_y * (old_w as usize) + src_x];
            }
        }
        self.ai_zone =
            Selection::from_mask(new_w, new_h, new_mask).filter(|s| s.bounds().is_some());
    }

    /// Combines `candidate` into `self.ai_zone` using `mode`.
    pub(crate) fn apply_ai_zone_shape(
        &mut self,
        candidate: Selection,
        shape: &str,
        mode: SelectionCombineMode,
    ) {
        if candidate.width() != self.doc.width() || candidate.height() != self.doc.height() {
            return;
        }
        let current = self
            .ai_zone
            .as_ref()
            .filter(|z| z.width() == self.doc.width() && z.height() == self.doc.height());
        self.ai_zone = crate::selection_ui::combine_selection(current, &candidate, mode);
        let label = crate::selection_ui::combine_label(mode);
        self.status = if self.ai_zone.is_some() {
            format!("AI Work Zone: {label} ({shape})")
        } else {
            format!("AI Work Zone: {label} ({shape}) — cleared")
        };
        self.error = None;
    }

    /// Commits a dragged Rect or Ellipse AI Work Zone.
    pub(crate) fn commit_ai_zone_selection(&mut self, ellipse: bool, mode: SelectionCombineMode) {
        let Some(DragState::AiZoneSelect { start, current }) = self.drag.take() else {
            return;
        };
        let rect = Rect::from_points(start, current);
        if rect.is_empty() {
            return;
        }
        let (w, h) = (self.doc.width(), self.doc.height());
        let candidate = if ellipse {
            Selection::ellipse(w, h, rect)
        } else {
            Selection::rectangle(w, h, rect)
        };
        let shape = if ellipse { "Ellipse" } else { "Rectangle" };
        self.apply_ai_zone_shape(candidate, shape, mode);
    }

    /// Commits a dragged Lasso AI Work Zone.
    pub(crate) fn commit_ai_zone_lasso(&mut self, mode: SelectionCombineMode) {
        let Some(DragState::AiZoneLasso { points, current }) = self.drag.take() else {
            return;
        };
        let mut polygon = points;
        if polygon.last().is_none_or(|p| *p != current) {
            polygon.push(current);
        }
        if polygon.len() < 3 {
            return;
        }
        let candidate = Selection::from_polygon(self.doc.width(), self.doc.height(), &polygon);
        self.apply_ai_zone_shape(candidate, "Lasso", mode);
    }

    /// Returns the active AI Work Zone if it matches the current document size and is non-empty.
    pub(crate) fn active_ai_zone(&self) -> Option<&Selection> {
        self.ai_zone.as_ref().filter(|z| {
            z.width() == self.doc.width() && z.height() == self.doc.height() && z.bounds().is_some()
        })
    }

    /// Defense-in-depth fail-closed check for `self.ai_zone`: returns an error if an
    /// `ai_zone` is present with mismatched dimensions instead of silently treating it as `None`.
    fn checked_active_ai_zone(&self) -> Result<Option<&Selection>, String> {
        let (w, h) = (self.doc.width(), self.doc.height());
        if let Some(z) = &self.ai_zone
            && (z.width() != w || z.height() != h)
        {
            return Err(
                "AI Work Zone dimensions do not match the current document. Clear or redraw the AI Work Zone before editing."
                    .to_owned(),
            );
        }
        Ok(self.active_ai_zone())
    }

    /// Rejects mutating Live MCP requests while an interactive GUI edit or
    /// background AI job holds the unified edit lock on the active tab.
    fn ensure_no_active_gui_interaction(&self) -> Result<(), String> {
        self.ensure_can_mutate_via_mcp()
    }

    /// Computes the hard-enforced effective mask for Live MCP mutations.
    ///
    /// When an `ai_zone` is active, it is the AI's dedicated workspace and stays
    /// independent of the human's normal `doc.selection()` so both can work
    /// simultaneously on different regions without colliding.
    ///
    /// - With `ai_zone` active: uses `ai_zone` directly by default; only
    ///   intersects with `doc.selection()` when `respect_selection: true` is
    ///   explicitly passed (returning an error if the intersection is empty
    ///   instead of silently discarding the edit). `ignore_mask: true` never
    ///   bypasses `ai_zone`.
    /// - Without `ai_zone`: respects `doc.selection()` unless `ignore_mask: true`.
    pub(crate) fn effective_ai_mask(
        &self,
        ignore_selection: bool,
        respect_selection: bool,
    ) -> Result<Option<Selection>, String> {
        let (w, h) = (self.doc.width(), self.doc.height());
        let zone = self.checked_active_ai_zone()?;
        let sel = if ignore_selection {
            None
        } else {
            self.doc
                .selection()
                .filter(|s| s.width() == w && s.height() == h && s.bounds().is_some())
        };
        match (zone, sel) {
            (Some(z), Some(s)) if respect_selection => {
                let intersected = intersect_masks_min(z, s).filter(|m| m.bounds().is_some());
                match intersected {
                    Some(mask) => Ok(Some(mask)),
                    None => Err(
                        "Active selection does not overlap the AI Work Zone (0 pixels in common). Omit `respect_selection` to work inside the full AI Work Zone."
                            .to_owned(),
                    ),
                }
            }
            (Some(z), _) => Ok(Some(z.clone())),
            (None, Some(s)) => Ok(Some(s.clone())),
            (None, None) => Ok(None),
        }
    }

    fn ai_zone_status_json(&self) -> Value {
        if let Some(zone) = self.active_ai_zone()
            && let Some(bounds) = zone.bounds()
        {
            let stats = compute_mask_stats(Some(zone), self.doc.width(), self.doc.height());
            json!({
                "active": true,
                "bounds": {
                    "x": bounds.x.max(0) as u32,
                    "y": bounds.y.max(0) as u32,
                    "width": bounds.width,
                    "height": bounds.height,
                },
                "coverage_pct": stats.masked_pct,
                "lock_layer": self.ai_zone_lock_layer,
            })
        } else {
            json!({
                "active": false,
                "lock_layer": self.ai_zone_lock_layer,
            })
        }
    }

    fn live_tool_status(&self) -> Result<ToolResult, String> {
        let sel_stats =
            compute_mask_stats(self.doc.selection(), self.doc.width(), self.doc.height());
        let undo_count = self.history.undo_labels().count();
        let redo_count = self.history.redo_labels().count();
        let edit_lock = self.ensure_can_mutate_via_mcp().err();
        let payload = json!({
            "document_name": self.active_document_name(),
            "path": self.path.as_ref().map(|p| p.display().to_string()),
            "width": self.doc.width(),
            "height": self.doc.height(),
            "dirty": self.dirty,
            "active_layer_index": self.doc.active_index(),
            "layer_count": self.doc.layer_count(),
            "layers": self.live_layers_json(),
            "selection": sel_stats,
            "ai_zone": self.ai_zone_status_json(),
            "ai_job_running": self.active_ai_lock_on_current_session(),
            "edit_lock": edit_lock,
            "undo_count": undo_count,
            "redo_count": redo_count,
            "can_undo": self.history.can_undo(),
            "can_redo": self.history.can_redo(),
        });
        Ok(ToolResult::ok_json(&payload))
    }

    fn live_tool_screenshot(&self, args: &Value) -> Result<ToolResult, String> {
        let target = args
            .get("target")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "composite".to_owned());
        let max_dim = args
            .get("max_dim")
            .and_then(Value::as_u64)
            .unwrap_or(768)
            .clamp(64, 1536) as u32;
        let checkerboard = parse_checkerboard(args)?;
        let grid_overlay = parse_grid_overlay(args);
        let show_ai_zone = args
            .get("show_ai_zone")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let crop: Option<CropRect> = match args.get("crop").filter(|v| !v.is_null()) {
            Some(Value::String(s)) if s.trim().eq_ignore_ascii_case("ai_zone") => {
                let zone = self.active_ai_zone().ok_or_else(|| {
                    "cannot crop to \"ai_zone\": no AI Work Zone is active".to_owned()
                })?;
                let b = zone.bounds().ok_or_else(|| {
                    "cannot crop to \"ai_zone\": AI Work Zone is empty".to_owned()
                })?;
                Some(CropRect {
                    x: b.x.max(0) as u32,
                    y: b.y.max(0) as u32,
                    width: b.width,
                    height: b.height,
                })
            }
            Some(Value::String(other)) => {
                return Err(format!(
                    "invalid string `crop` `{other}` (expected \"ai_zone\" or {{x, y, width, height}} object)"
                ));
            }
            _ => parse_optional_crop(args)?,
        };

        let source_doc = self
            .live_effect_preview
            .as_ref()
            .map(|p| &p.base)
            .unwrap_or(&self.doc);
        let mut source = match target.as_str() {
            "composite" => source_doc.composite(),
            "active_layer" => source_doc.active_layer().surface.clone(),
            other => {
                return Err(format!(
                    "invalid `target` `{other}` (expected \"composite\" or \"active_layer\")"
                ));
            }
        };

        let effective = match crop {
            Some(rect) => apply_crop(&source, rect)?,
            None => {
                if show_ai_zone && let Some(zone) = self.active_ai_zone() {
                    draw_ai_zone_border(&mut source, zone);
                }
                source
            }
        };
        let metrics = compute_metrics(&effective, None);
        let preview =
            prepare_preview_surface_with_grid(&effective, max_dim, checkerboard, grid_overlay);
        let png_b64 = encode_surface_png_base64(&preview)?;

        let payload = json!({
            "target": target,
            "document_name": self.active_document_name(),
            "width": effective.width(),
            "height": effective.height(),
            "cropped": crop.is_some(),
            "ai_zone": self.ai_zone_status_json(),
            "grid_overlay": grid_overlay,
            "metrics": metrics,
        });
        Ok(ToolResult::ok_image_and_json(png_b64, &payload))
    }

    fn live_tool_layers(&mut self, args: &Value) -> Result<ToolResult, String> {
        let action = require_string(args, "action")?.trim().to_ascii_lowercase();
        if action != "list" {
            self.ensure_no_active_gui_interaction()?;
        }
        let layer_count = self.doc.layer_count();
        let active_idx = self.doc.active_index();

        let index_omitted = args.get("index").filter(|v| !v.is_null()).is_none();
        if index_omitted
            && self.doc.active_path().len() > 1
            && matches!(
                action.as_str(),
                "rename"
                    | "set_visibility"
                    | "set_opacity"
                    | "set_blend_mode"
                    | "delete"
                    | "duplicate"
                    | "move"
            )
        {
            return Err(
                "Active layer is nested inside a Layer Group; pass an explicit top-level `index` or select a top-level layer first."
                    .to_owned(),
            );
        }

        let resolve_index = |required: bool| -> Result<usize, String> {
            match args.get("index").filter(|v| !v.is_null()) {
                Some(v) => {
                    let idx = v
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or_else(|| "`index` must be a non-negative integer".to_owned())?;
                    if idx >= layer_count {
                        return Err(format!(
                            "layer `index` {idx} out of range (layer_count = {layer_count})"
                        ));
                    }
                    Ok(idx)
                }
                None if required => Err("missing required integer parameter `index`".to_owned()),
                None => Ok(active_idx),
            }
        };

        if self.ai_zone_lock_layer && action != "list" {
            let locked_err = || {
                Err("AI is locked to the active layer by the user (MCP -> Lock AI to Active Layer)."
                    .to_owned())
            };
            match action.as_str() {
                "select" | "delete" | "move" | "add" | "duplicate" => return locked_err(),
                "rename" | "set_visibility" | "set_opacity" | "set_blend_mode" => {
                    let idx = resolve_index(false)?;
                    if idx != active_idx {
                        return locked_err();
                    }
                }
                _ => {}
            }
        }

        match action.as_str() {
            "list" => {}
            "select" => {
                let idx = resolve_index(true)?;
                self.doc.set_active_index(idx);
                self.gpu_dirty = true;
            }
            "add" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Layer {}", layer_count + 1));
                let fill = parse_optional_rgba(args, "fill")?;
                let active_zone = self.checked_active_ai_zone()?.cloned();
                self.record_before_labeled(format!("Live MCP: Add Layer \"{name}\""));
                let new_idx = self.doc.add_layer(name);
                if let Some(color) = fill
                    && let Some(layer) = self.doc.layer_mut(new_idx)
                {
                    if let Some(zone) = &active_zone {
                        let mut filled = layer.surface.clone();
                        filled.pixels_mut().fill(color);
                        layer.surface = apply_masked(&layer.surface, &filled, Some(zone));
                    } else {
                        layer.surface.pixels_mut().fill(color);
                    }
                }
                self.thumbnails_dirty = true;
            }
            "duplicate" => {
                let idx = resolve_index(false)?;
                self.record_before_labeled("Live MCP: Duplicate Layer");
                self.doc
                    .duplicate_layer(idx)
                    .ok_or_else(|| format!("failed to duplicate layer {idx}"))?;
                self.thumbnails_dirty = true;
            }
            "delete" => {
                if layer_count <= 1 {
                    return Err("cannot delete the only remaining layer".to_owned());
                }
                let idx = resolve_index(false)?;
                self.record_before_labeled("Live MCP: Delete Layer");
                if !self.doc.remove_layer(idx) {
                    return Err(format!("failed to delete layer {idx}"));
                }
                self.thumbnails_dirty = true;
            }
            "rename" => {
                let idx = resolve_index(false)?;
                let name = require_string(args, "name")?.trim().to_owned();
                if name.is_empty() {
                    return Err("rename `name` must not be empty".to_owned());
                }
                self.record_before_labeled(format!("Live MCP: Rename Layer \"{name}\""));
                if let Some(layer) = self.doc.layer_mut(idx) {
                    layer.name = name;
                }
            }
            "set_visibility" => {
                let idx = resolve_index(false)?;
                let visible = args
                    .get("visible")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "missing required boolean parameter `visible`".to_owned())?;
                self.record_before_labeled("Live MCP: Layer Visibility");
                self.doc.set_layer_visible(idx, visible);
                self.thumbnails_dirty = true;
            }
            "set_opacity" => {
                let idx = resolve_index(false)?;
                let opacity = require_f32(args, "opacity")?;
                if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                    return Err(format!("`opacity` must be in 0.0..=1.0 (got {opacity})"));
                }
                self.record_before_labeled("Live MCP: Layer Opacity");
                self.doc.set_layer_opacity(idx, opacity);
                self.thumbnails_dirty = true;
            }
            "set_blend_mode" => {
                let idx = resolve_index(false)?;
                let raw_mode = require_string(args, "blend_mode")?
                    .trim()
                    .to_ascii_lowercase();
                let mode: BlendMode =
                    serde_json::from_value(Value::String(raw_mode.clone())).map_err(|_| {
                        format!(
                            "invalid `blend_mode` `{raw_mode}` (expected snake_case BlendMode such as normal, multiply, screen, overlay, soft_light, etc.)"
                        )
                    })?;
                self.record_before_labeled(format!("Live MCP: Blend Mode {}", mode.label()));
                self.doc.set_blend_mode(idx, mode);
                self.thumbnails_dirty = true;
            }
            "move" => {
                let idx = resolve_index(false)?;
                let target_idx = args
                    .get("target_index")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| {
                        "missing required non-negative integer parameter `target_index`".to_owned()
                    })?;
                if target_idx >= layer_count {
                    return Err(format!(
                        "`target_index` {target_idx} out of range (layer_count = {layer_count})"
                    ));
                }
                if idx != target_idx {
                    self.record_before_labeled("Live MCP: Move Layer");
                    if !self.doc.move_layer(idx, target_idx) {
                        return Err(format!("failed to move layer {idx} -> {target_idx}"));
                    }
                    self.thumbnails_dirty = true;
                }
            }
            other => {
                return Err(format!(
                    "invalid live_layers `action` `{other}` (expected list, select, add, duplicate, delete, rename, set_visibility, set_opacity, set_blend_mode, or move)"
                ));
            }
        }

        let payload = json!({
            "action": action,
            "active_layer_index": self.doc.active_index(),
            "layer_count": self.doc.layer_count(),
            "layers": self.live_layers_json(),
            "undo_count": self.history.undo_labels().count(),
            "redo_count": self.history.redo_labels().count(),
        });
        Ok(ToolResult::ok_json(&payload))
    }

    fn live_tool_draw(&mut self, args: &Value) -> Result<ToolResult, String> {
        self.ensure_no_active_gui_interaction()?;
        if self.doc.active_layer().is_group() {
            return Err("active layer is a group; select a bitmap layer first".to_owned());
        }
        let raw_ops = args
            .get("ops")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing required array parameter `ops`".to_owned())?;
        let ignore_mask = args
            .get("ignore_mask")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let respect_selection = args
            .get("respect_selection")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let preview_max_dim = parse_preview_max_dim(args, 512);
        let grid_overlay = parse_grid_overlay(args);

        let base = self.doc.active_layer().surface.clone();
        let clipped_to_ai_zone = self.active_ai_zone().is_some();
        let effective_mask = self.effective_ai_mask(ignore_mask, respect_selection)?;
        let mask_used = effective_mask.is_some();

        let (drawn, op_names) = execute_draw_batch(&base, raw_ops, effective_mask.as_ref())?;
        let label = if op_names.len() == 1 {
            format!("Live MCP: draw {}", op_names[0])
        } else {
            format!("Live MCP: draw {} ops", op_names.len())
        };

        self.record_before_labeled(label.clone());
        self.doc.active_layer_mut().surface = drawn;
        self.thumbnails_dirty = true;
        self.status = label;
        self.error = None;

        let composite = self.doc.composite();
        let metrics = compute_metrics(&composite, None);
        let preview = prepare_preview_surface_with_grid(
            &composite,
            preview_max_dim,
            CheckerboardMode::Auto,
            grid_overlay,
        );
        let png_b64 = encode_surface_png_base64(&preview)?;

        let payload = json!({
            "ops_applied": op_names.len(),
            "ops": op_names,
            "mask_used": mask_used,
            "clipped_to_ai_zone": clipped_to_ai_zone,
            "active_layer_index": self.doc.active_index(),
            "width": composite.width(),
            "height": composite.height(),
            "undo_count": self.history.undo_labels().count(),
            "metrics": metrics,
            "grid_overlay": grid_overlay,
        });
        Ok(ToolResult::ok_image_and_json(png_b64, &payload))
    }

    fn live_tool_paste_image(&mut self, args: &Value) -> Result<ToolResult, String> {
        self.ensure_no_active_gui_interaction()?;
        if self.doc.active_layer().is_group() {
            return Err("active layer is a group; select a bitmap layer first".to_owned());
        }

        let path_arg = args.get("path").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let b64_arg = args
            .get("image_base64")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let source: Surface = match (path_arg, b64_arg) {
            (Some(_), Some(_)) => {
                return Err("provide either `path` or `image_base64`, not both".to_owned());
            }
            (None, None) => {
                return Err("missing required parameter `path` or `image_base64`".to_owned());
            }
            (Some(raw_path), None) => vpaint_io::load_image(Path::new(raw_path))
                .map_err(|err| format!("failed to load image `{raw_path}`: {err}"))?
                .composite(),
            (None, Some(b64)) => decode_image_base64(b64)?,
        };
        if source.width() == 0 || source.height() == 0 {
            return Err("source image is empty".to_owned());
        }

        let ignore_mask = args
            .get("ignore_mask")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let respect_selection = args
            .get("respect_selection")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let opacity = args
            .get("opacity")
            .and_then(Value::as_f64)
            .map(|v| (v as f32).clamp(0.0, 1.0))
            .unwrap_or(1.0);
        let blend_mode = if let Some(raw_mode) = args.get("blend_mode").and_then(Value::as_str) {
            let norm = raw_mode.trim().to_ascii_lowercase();
            serde_json::from_value::<BlendMode>(Value::String(norm.clone())).map_err(|_| {
                format!(
                    "invalid `blend_mode` `{norm}` (expected snake_case BlendMode such as normal, multiply, screen, overlay, soft_light, etc.)"
                )
            })?
        } else {
            BlendMode::Normal
        };
        let nearest = match args
            .get("interpolation")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("bilinear") => false,
            Some("nearest") => true,
            Some(other) => {
                return Err(format!(
                    "invalid `interpolation` `{other}` (expected \"bilinear\" or \"nearest\")"
                ));
            }
        };
        let preview_max_dim = parse_preview_max_dim(args, 512);
        let grid_overlay = parse_grid_overlay(args);

        let ai_zone_bounds = self.active_ai_zone().and_then(Selection::bounds);
        let clipped_to_ai_zone = self.active_ai_zone().is_some();
        let effective_mask = self.effective_ai_mask(ignore_mask, respect_selection)?;
        let mask_used = effective_mask.is_some();

        let explicit_x = args
            .get("x")
            .and_then(Value::as_i64)
            .map(|v| i32::try_from(v).map_err(|_| "`x` out of i32 range".to_owned()))
            .transpose()?;
        let explicit_y = args
            .get("y")
            .and_then(Value::as_i64)
            .map(|v| i32::try_from(v).map_err(|_| "`y` out of i32 range".to_owned()))
            .transpose()?;
        let explicit_w = args
            .get("width")
            .and_then(Value::as_u64)
            .map(|v| {
                let w = u32::try_from(v).map_err(|_| "`width` out of u32 range".to_owned())?;
                if w == 0 {
                    return Err("`width` must be >= 1".to_owned());
                }
                Ok(w)
            })
            .transpose()?;
        let explicit_h = args
            .get("height")
            .and_then(Value::as_u64)
            .map(|v| {
                let h = u32::try_from(v).map_err(|_| "`height` out of u32 range".to_owned())?;
                if h == 0 {
                    return Err("`height` must be >= 1".to_owned());
                }
                Ok(h)
            })
            .transpose()?;

        let default_fit = if ai_zone_bounds.is_some() || explicit_w.is_some() || explicit_h.is_some()
        {
            "cover"
        } else {
            "none"
        };
        let fit_mode = args
            .get("fit")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| default_fit.to_owned());
        if !matches!(fit_mode.as_str(), "cover" | "contain" | "stretch" | "none") {
            return Err(format!(
                "invalid `fit` `{fit_mode}` (expected \"cover\", \"contain\", \"stretch\", or \"none\")"
            ));
        }

        let target_x = explicit_x.unwrap_or_else(|| ai_zone_bounds.map_or(0, |b| b.x));
        let target_y = explicit_y.unwrap_or_else(|| ai_zone_bounds.map_or(0, |b| b.y));
        let target_w = explicit_w.unwrap_or_else(|| {
            if let Some(b) = ai_zone_bounds {
                b.width
            } else if fit_mode == "none" {
                source.width()
            } else {
                self.doc.width()
            }
        });
        let target_h = explicit_h.unwrap_or_else(|| {
            if let Some(b) = ai_zone_bounds {
                b.height
            } else if fit_mode == "none" {
                source.height()
            } else {
                self.doc.height()
            }
        });

        let mut dst = self.doc.active_layer().surface.clone();
        let (placed_rect, pixels_written) = paste_surface_into_target(
            &mut dst,
            &source,
            Rect::new(target_x, target_y, target_w, target_h),
            &fit_mode,
            effective_mask.as_ref(),
            blend_mode,
            opacity,
            nearest,
        );

        let label = "Live MCP: paste image".to_owned();
        self.record_before_labeled(label.clone());
        self.doc.active_layer_mut().surface = dst;
        self.thumbnails_dirty = true;
        self.status = label;
        self.error = None;

        let composite = self.doc.composite();
        let metrics = compute_metrics(&composite, None);
        let preview = prepare_preview_surface_with_grid(
            &composite,
            preview_max_dim,
            CheckerboardMode::Auto,
            grid_overlay,
        );
        let png_b64 = encode_surface_png_base64(&preview)?;

        let payload = json!({
            "source_width": source.width(),
            "source_height": source.height(),
            "fit": fit_mode,
            "placed_rect": {
                "x": placed_rect.x,
                "y": placed_rect.y,
                "width": placed_rect.width,
                "height": placed_rect.height,
            },
            "pixels_written": pixels_written,
            "opacity": opacity,
            "blend_mode": blend_mode,
            "mask_used": mask_used,
            "clipped_to_ai_zone": clipped_to_ai_zone,
            "active_layer_index": self.doc.active_index(),
            "width": composite.width(),
            "height": composite.height(),
            "undo_count": self.history.undo_labels().count(),
            "metrics": metrics,
            "grid_overlay": grid_overlay,
        });
        Ok(ToolResult::ok_image_and_json(png_b64, &payload))
    }

    fn apply_classical_spec(&mut self, input: &Surface, spec: &EffectSpec) -> Surface {
        let sanitized = spec.sanitized();
        if !sanitized.runs_on_cpu_only()
            && let Some(Ok(gpu_surf)) = self.gpu.apply_effect(input, &sanitized)
        {
            return gpu_surf;
        }
        apply_effect(input, &sanitized)
    }

    fn live_tool_apply_effect(&mut self, args: &Value) -> Result<ToolResult, String> {
        self.ensure_no_active_gui_interaction()?;
        if self.doc.active_layer().is_group() {
            return Err("active layer is a group; select a bitmap layer first".to_owned());
        }
        let step_val = args.get("step").filter(|v| !v.is_null());
        let workflow_name = args
            .get("workflow")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if step_val.is_some() && workflow_name.is_some() {
            return Err("provide either `step` or `workflow`, not both".to_owned());
        }

        let (specs, label): (Vec<EffectSpec>, String) = if let Some(sv) = step_val {
            match parse_step_value(0, sv.clone()).map_err(|e| e.to_string())? {
                ChainStep::Classical(spec) => {
                    let name = effect_name(&spec);
                    (vec![spec], format!("Live MCP: {name}"))
                }
                ChainStep::Ai(_) => {
                    return Err(
                        "live_apply_effect only supports classical EffectSpec steps synchronously; use headless `vpaint --mcp` for AI sidecar models"
                            .to_owned(),
                    );
                }
            }
        } else if let Some(wf_query) = workflow_name {
            let dir = default_workflows_dir()
                .ok_or_else(|| "could not determine workflows directory".to_owned())?;
            let wf = load_workflow(&dir, wf_query).or_else(|_| {
                let needle = wf_query.to_ascii_lowercase();
                list_workflows(&dir)
                    .into_iter()
                    .find(|w| {
                        w.id.to_ascii_lowercase() == needle || w.name.to_ascii_lowercase() == needle
                    })
                    .ok_or_else(|| format!("workflow `{wf_query}` not found in {}", dir.display()))
            })?;
            let mut classical = Vec::new();
            for (i, raw_step) in wf.effects.iter().enumerate() {
                match parse_step_value(i, raw_step.clone()).map_err(|e| e.to_string())? {
                    ChainStep::Classical(spec) => classical.push(spec),
                    ChainStep::Ai(_) => {
                        return Err(format!(
                            "workflow `{}` step #{} is an AI step; live_apply_effect supports classical steps only",
                            wf.id,
                            i + 1
                        ));
                    }
                }
            }
            if classical.is_empty() {
                return Err(format!("workflow `{}` has no steps", wf.id));
            }
            (classical, format!("Live MCP: Workchain {}", wf.name))
        } else {
            return Err("live_apply_effect requires either `step` or `workflow`".to_owned());
        };

        let ignore_mask = args
            .get("ignore_mask")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let respect_selection = args
            .get("respect_selection")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let preview_max_dim = parse_preview_max_dim(args, 512);
        let grid_overlay = parse_grid_overlay(args);

        let base = self.doc.active_layer().surface.clone();
        let clipped_to_ai_zone = self.active_ai_zone().is_some();
        let effective_mask = self.effective_ai_mask(ignore_mask, respect_selection)?;
        let mask_used = effective_mask.is_some();

        let mut working = base.clone();
        let mut applied_names = Vec::with_capacity(specs.len());
        for spec in &specs {
            applied_names.push(effect_name(spec));
            working = self.apply_classical_spec(&working, spec);
        }
        let final_layer = apply_masked(&base, &working, effective_mask.as_ref());

        self.record_before_labeled(label.clone());
        self.doc.active_layer_mut().surface = final_layer;
        self.thumbnails_dirty = true;
        self.status = label;
        self.error = None;

        let composite = self.doc.composite();
        let metrics = compute_metrics(&composite, None);
        let preview = prepare_preview_surface_with_grid(
            &composite,
            preview_max_dim,
            CheckerboardMode::Auto,
            grid_overlay,
        );
        let png_b64 = encode_surface_png_base64(&preview)?;

        let payload = json!({
            "effects_applied": applied_names,
            "mask_used": mask_used,
            "clipped_to_ai_zone": clipped_to_ai_zone,
            "active_layer_index": self.doc.active_index(),
            "width": composite.width(),
            "height": composite.height(),
            "undo_count": self.history.undo_labels().count(),
            "metrics": metrics,
            "grid_overlay": grid_overlay,
        });
        Ok(ToolResult::ok_image_and_json(png_b64, &payload))
    }

    fn live_tool_sweep_preview(&mut self, args: &Value) -> Result<ToolResult, String> {
        if self.doc.active_layer().is_group() {
            return Err("active layer is a group; select a bitmap layer first".to_owned());
        }
        let variants_arr = args
            .get("variants")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing required array parameter `variants`".to_owned())?;
        if variants_arr.is_empty() || variants_arr.len() > MAX_SWEEP_VARIANTS {
            return Err(format!(
                "`variants` must contain between 1 and {MAX_SWEEP_VARIANTS} entries (got {})",
                variants_arr.len()
            ));
        }

        let custom_labels: Vec<Option<String>> = args
            .get("labels")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|v| v.as_str().map(|s| s.trim().to_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let include_original = args
            .get("include_original")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let crop = parse_optional_crop(args)?;
        let tile_size = args
            .get("tile_size")
            .and_then(Value::as_u64)
            .unwrap_or(u64::from(DEFAULT_TILE_SIZE)) as u32;
        let columns = args
            .get("columns")
            .and_then(Value::as_u64)
            .map(|c| c.clamp(1, 8) as u32);
        let checkerboard = parse_checkerboard(args)?;
        let ignore_mask = args
            .get("ignore_mask")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let respect_selection = args
            .get("respect_selection")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let base = self.doc.active_layer().surface.clone();
        let clipped_to_ai_zone = self.active_ai_zone().is_some();
        let effective_mask = self.effective_ai_mask(ignore_mask, respect_selection)?;
        let mask_used = effective_mask.is_some();

        let mut specs = Vec::with_capacity(variants_arr.len());
        for (i, val) in variants_arr.iter().enumerate() {
            match parse_step_value(i, val.clone()).map_err(|e| format!("variants[{i}]: {e}"))? {
                ChainStep::Classical(spec) => specs.push(spec),
                ChainStep::Ai(_) => {
                    return Err(format!(
                        "variants[{i}]: live_sweep_preview supports classical EffectSpec variants only"
                    ));
                }
            }
        }

        let orig_for_tile = match crop {
            Some(rect) => apply_crop(&base, rect)?,
            None => base.clone(),
        };

        let mut variant_surfaces: Vec<Surface> = Vec::with_capacity(specs.len());
        let mut variant_reports = Vec::with_capacity(specs.len());

        for (i, spec) in specs.iter().enumerate() {
            let vid = format!("V{}", i + 1);
            let label = custom_labels
                .get(i)
                .and_then(|o| o.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| effect_name(spec));

            let started = Instant::now();
            let effected = self.apply_classical_spec(&base, spec);
            let masked = apply_masked(&base, &effected, effective_mask.as_ref());
            let elapsed_ms = started.elapsed().as_millis() as u64;

            let tile_surf = match crop {
                Some(rect) => apply_crop(&masked, rect)?,
                None => masked,
            };
            let metrics = compute_metrics(&tile_surf, Some(&orig_for_tile));
            variant_reports.push(json!({
                "variant_id": vid,
                "label": label,
                "effect": effect_name(spec),
                "elapsed_ms": elapsed_ms,
                "metrics": metrics,
            }));
            variant_surfaces.push(tile_surf);
        }

        let mut tiles: Vec<ContactTile<'_>> = Vec::with_capacity(specs.len() + 1);
        if include_original {
            tiles.push(ContactTile {
                id: "ORIG".to_owned(),
                label: "Original".to_owned(),
                surface: Some(&orig_for_tile),
                error: None,
            });
        }
        for (i, surf) in variant_surfaces.iter().enumerate() {
            let vid = variant_reports[i]["variant_id"]
                .as_str()
                .unwrap_or("V?")
                .to_owned();
            let label = variant_reports[i]["label"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            tiles.push(ContactTile {
                id: vid,
                label,
                surface: Some(surf),
                error: None,
            });
        }

        let sheet = compose_contact_sheet(&tiles, tile_size, columns, checkerboard);
        let png_b64 = encode_surface_png_base64(&sheet)?;

        let payload = json!({
            "non_destructive": true,
            "mask_used": mask_used,
            "clipped_to_ai_zone": clipped_to_ai_zone,
            "include_original": include_original,
            "cropped": crop.is_some(),
            "variant_count": variant_reports.len(),
            "variants": variant_reports,
        });
        Ok(ToolResult::ok_image_and_json(png_b64, &payload))
    }

    fn live_tool_selection(&mut self, args: &Value) -> Result<ToolResult, String> {
        self.ensure_no_active_gui_interaction()?;
        if self.checked_active_ai_zone()?.is_some() {
            return Err(
                "Cannot modify the human's GUI selection while an AI Work Zone is active (live_draw and live_apply_effect already operate directly inside the AI Work Zone)."
                    .to_owned(),
            );
        }
        let mode = require_string(args, "mode")?.trim().to_ascii_lowercase();
        let preview_max_dim = parse_preview_max_dim(args, 512);
        let grid_overlay = parse_grid_overlay(args);
        let invert = args.get("invert").and_then(Value::as_bool).unwrap_or(false);
        let feather = args.get("feather").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let combine = parse_selection_combine_mode(args)?;

        let surf = self.doc.active_layer().surface.clone();
        let (w, h) = (self.doc.width(), self.doc.height());

        let (new_mask, apply_combine): (Option<Selection>, bool) = match mode.as_str() {
            "rect" => {
                let x = require_i32(args, "x")?;
                let y = require_i32(args, "y")?;
                let width = require_u32(args, "width")?;
                let height = require_u32(args, "height")?;
                (
                    Some(mask_rect(w, h, x, y, width, height, feather, invert)?),
                    true,
                )
            }
            "ellipse" => {
                let cx = require_f32(args, "cx")?;
                let cy = require_f32(args, "cy")?;
                let rx = require_f32(args, "rx")?;
                let ry = require_f32(args, "ry")?;
                (
                    Some(mask_ellipse(w, h, cx, cy, rx, ry, feather, invert)?),
                    true,
                )
            }
            "polygon" => {
                let points = parse_points_array(args, "points", 3)?;
                (Some(mask_polygon(w, h, &points, feather, invert)?), true)
            }
            "magic_wand" => {
                let x = require_u32(args, "x")?;
                let y = require_u32(args, "y")?;
                let tolerance = match args.get("tolerance").filter(|v| !v.is_null()) {
                    None => 24u8,
                    Some(v) => v
                        .as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or_else(|| {
                            "magic_wand `tolerance` must be an integer in 0..=255".to_owned()
                        })?,
                };
                let contiguous = args
                    .get("contiguous")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                (
                    Some(mask_magic_wand(
                        &surf, x, y, tolerance, contiguous, feather, invert,
                    )?),
                    true,
                )
            }
            "segment" | "smart_select" => {
                let prompts = parse_sam_prompt_points_and_box(args)?;
                let mask_index = parse_optional_mask_index(args)?;
                let (program, encoder, decoder) = self
                    .resolve_active_prompt_models()
                    .or_else(|| self.resolve_sam2_small_models())
                    .or_else(|| self.resolve_smart_select_models())
                    .ok_or_else(|| {
                        "No Smart Select AI model is installed (install SAM 2.1 Small or MobileSAM in AI Models, or use `magic_wand`)."
                            .to_owned()
                    })?;
                let program_str = program.display().to_string();
                let encoder_str = encoder.display().to_string();
                let points_str = format_sam_prompt_points(&prompts);
                let device = self.ai_tool_state.device.as_str();
                let mut job = SidecarJob::new(
                    &program_str,
                    "segment",
                    &encoder_str,
                    device,
                    &surf,
                    Duration::from_secs(120),
                );
                job.decoder = Some(&decoder);
                job.points = Some(&points_str);
                job.mask_index = mask_index;
                let mask_surface = run_sidecar_job(&job)?;
                (Some(finalize_ai_mask(&mask_surface, feather, invert)?), true)
            }
            "select_subject" => {
                let (_model_id, program, model_path) =
                    self.resolve_select_subject_model().ok_or_else(|| {
                        "No Matte model is installed for select_subject (install u2net-ncnn, birefnet-lite, isnet-anime, or u2net in AI Models)."
                            .to_owned()
                    })?;
                let program_str = program.display().to_string();
                let model_str = model_path.display().to_string();
                let device = self.ai_tool_state.device.as_str();
                let job = SidecarJob::new(
                    &program_str,
                    "matte",
                    &model_str,
                    device,
                    &surf,
                    Duration::from_secs(120),
                );
                let mask_surface = run_sidecar_job(&job)?;
                (Some(finalize_ai_mask(&mask_surface, feather, invert)?), true)
            }
            "from_alpha" => (Some(mask_from_alpha(&surf, feather, invert)?), true),
            "invert" => {
                let current = self
                    .doc
                    .selection()
                    .ok_or_else(|| "cannot invert selection: no active selection".to_owned())?;
                (Some(current.inverted()), false)
            }
            "feather" => {
                let radius = require_f32(args, "radius")?;
                if !radius.is_finite() || radius < 0.0 {
                    return Err(format!("feather `radius` must be >= 0.0 (got {radius})"));
                }
                let current = self
                    .doc
                    .selection()
                    .ok_or_else(|| "cannot feather selection: no active selection".to_owned())?;
                (Some(current.feather(radius)), false)
            }
            "grow" => {
                let radius = args
                    .get("radius")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        v.as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or_else(|| "grow `radius` must be a non-negative integer".to_owned())
                    })
                    .transpose()?
                    .unwrap_or(2);
                let current = self
                    .doc
                    .selection()
                    .ok_or_else(|| "cannot grow selection: no active selection".to_owned())?;
                (Some(current.grow(radius)), false)
            }
            "shrink" => {
                let radius = args
                    .get("radius")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        v.as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or_else(|| {
                                "shrink `radius` must be a non-negative integer".to_owned()
                            })
                    })
                    .transpose()?
                    .unwrap_or(2);
                let current = self
                    .doc
                    .selection()
                    .ok_or_else(|| "cannot shrink selection: no active selection".to_owned())?;
                (Some(current.shrink(radius)), false)
            }
            "border" => {
                let width = args
                    .get("width")
                    .or_else(|| args.get("radius"))
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        v.as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or_else(|| {
                                "border `width` (or `radius`) must be a non-negative integer"
                                    .to_owned()
                            })
                    })
                    .transpose()?
                    .unwrap_or(4);
                let current = self
                    .doc
                    .selection()
                    .ok_or_else(|| "cannot border selection: no active selection".to_owned())?;
                (Some(current.border(width)), false)
            }
            "smooth" => {
                let radius = args
                    .get("radius")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        v.as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or_else(|| {
                                "smooth `radius` must be a non-negative integer".to_owned()
                            })
                    })
                    .transpose()?
                    .unwrap_or(2);
                let current = self
                    .doc
                    .selection()
                    .ok_or_else(|| "cannot smooth selection: no active selection".to_owned())?;
                (Some(current.smooth(radius)), false)
            }
            "clear" => (None, false),
            other => {
                return Err(format!(
                    "invalid live_selection `mode` `{other}` (expected rect, ellipse, polygon, magic_wand, segment, smart_select, select_subject, from_alpha, invert, feather, grow, shrink, border, smooth, or clear)"
                ));
            }
        };

        let resolved_mask = match new_mask {
            Some(mask) if apply_combine => combine_optional_mask(self.doc.selection(), mask, combine),
            other => other,
        };
        self.doc.set_selection(resolved_mask);
        self.gpu_dirty = true;
        self.status = format!("Live MCP: selection ({mode})");
        self.error = None;

        let stats = compute_mask_stats(self.doc.selection(), w, h);
        let composite = self.doc.composite();
        let preview = render_mask_preview(
            &composite,
            self.doc.selection(),
            preview_max_dim,
            grid_overlay,
        );
        let png_b64 = encode_surface_png_base64(&preview)?;

        let payload = json!({
            "mode": mode,
            "has_mask": stats.has_mask,
            "masked_pct": stats.masked_pct,
            "unmasked_pct": stats.unmasked_pct,
            "width": stats.width,
            "height": stats.height,
            "grid_overlay": grid_overlay,
        });
        Ok(ToolResult::ok_image_and_json(png_b64, &payload))
    }

    fn live_tool_selection_edit(&mut self, args: &Value) -> Result<ToolResult, String> {
        self.ensure_no_active_gui_interaction()?;
        if self.doc.active_layer().is_group() {
            return Err("active layer is a group; select a bitmap layer first".to_owned());
        }
        let op = require_string(args, "op")?.trim().to_ascii_lowercase();
        let preview_max_dim = parse_preview_max_dim(args, 512);
        let grid_overlay = parse_grid_overlay(args);

        let base = self.doc.active_layer().surface.clone();
        let active_zone = self.checked_active_ai_zone()?.cloned();
        let clipped_to_ai_zone = active_zone.is_some();
        let raw_selection = self
            .doc
            .selection()
            .filter(|m| m.width() == base.width() && m.height() == base.height())
            .cloned()
            .ok_or_else(|| {
                "live_selection_edit requires an active selection; call live_selection first"
                    .to_owned()
            })?;
        let mask = match &active_zone {
            Some(zone) => intersect_masks_min(&raw_selection, zone)
                .filter(|m| m.bounds().is_some())
                .ok_or_else(|| {
                    "Active selection does not overlap the AI Work Zone (0 pixels in common)."
                        .to_owned()
                })?,
            None => raw_selection,
        };

        let mut next_selection_override: Option<Option<Selection>> = None;
        let mut extra_fields = serde_json::Map::new();
        let mut trim_crop: Option<(CropRect, u32)> = None;

        let (edited, label) = match op.as_str() {
            "extract_cutout" => {
                let trim_transparent = args
                    .get("trim_transparent")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if trim_transparent && clipped_to_ai_zone {
                    return Err(
                        "Cannot resize document (trim_transparent) while an AI Work Zone is active."
                            .to_owned(),
                    );
                }
                let padding = args
                    .get("padding")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .min(1024) as u32;
                let (full_cutout, _, _) = extract_cutout(&base, &mask, false, 0)?;
                if trim_transparent {
                    let (_, crop_box, _) = extract_cutout(&base, &mask, true, padding)?;
                    if let Some(crop) = crop_box {
                        extra_fields.insert("crop_box".to_owned(), json!(crop));
                        trim_crop = Some((crop, padding));
                    }
                    next_selection_override = Some(None);
                }
                extra_fields.insert("trimmed".to_owned(), json!(trim_transparent));
                extra_fields.insert("padding".to_owned(), json!(padding));
                (full_cutout, "Live MCP: Extract Cutout".to_owned())
            }
            "clear_masked" => (
                clear_masked(&base, &mask),
                "Live MCP: Clear Selection".to_owned(),
            ),
            "fill_masked" => {
                let color = parse_optional_rgba(args, "color")?;
                let content_aware = args
                    .get("content_aware")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if color.is_some() && content_aware {
                    return Err(
                        "fill_masked accepts either `color` or `content_aware: true`, not both"
                            .to_owned(),
                    );
                }
                if content_aware {
                    let sample_radius = args
                        .get("sample_radius")
                        .and_then(Value::as_u64)
                        .unwrap_or(32)
                        .clamp(1, 256) as u32;
                    let patch_size = args
                        .get("patch_size")
                        .and_then(Value::as_u64)
                        .unwrap_or(2)
                        .clamp(1, 32) as u32;
                    let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(0);
                    extra_fields.insert("content_aware".to_owned(), json!(true));
                    (
                        fill_masked_content_aware(&base, &mask, sample_radius, patch_size, seed),
                        "Live MCP: Content-Aware Fill".to_owned(),
                    )
                } else if let Some(c) = color {
                    extra_fields.insert("color".to_owned(), json!([c.r, c.g, c.b, c.a]));
                    (
                        fill_masked_color(&base, &mask, c),
                        "Live MCP: Fill Selection".to_owned(),
                    )
                } else {
                    return Err(
                        "fill_masked requires either `color: [r, g, b, a]` or `content_aware: true`"
                            .to_owned(),
                    );
                }
            }
            "move_selection" => {
                let dx = require_i32(args, "dx")?;
                let dy = require_i32(args, "dy")?;
                let keep_original = args
                    .get("keep_original")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let fill_hole_str = args
                    .get("fill_hole")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_else(|| "transparent".to_owned());
                let fill_hole = match fill_hole_str.as_str() {
                    "transparent" => HoleFillMode::Transparent,
                    "content_aware" => HoleFillMode::ContentAware,
                    "color" => {
                        let hc = parse_optional_rgba(args, "hole_color")?.ok_or_else(|| {
                            "move_selection with `fill_hole: \"color\"` requires `hole_color: [r, g, b, a]`"
                                .to_owned()
                        })?;
                        HoleFillMode::Color(hc)
                    }
                    other => {
                        return Err(format!(
                            "invalid move_selection `fill_hole` `{other}` (expected \"transparent\", \"content_aware\", or \"color\")"
                        ));
                    }
                };
                let (out, shifted_mask) =
                    move_selection(&base, &mask, dx, dy, fill_hole, keep_original);
                let next_mask = match &active_zone {
                    Some(zone) => {
                        intersect_masks_min(&shifted_mask, zone).filter(|m| m.bounds().is_some())
                    }
                    None => Some(shifted_mask),
                };
                next_selection_override = Some(next_mask);
                extra_fields.insert("dx".to_owned(), json!(dx));
                extra_fields.insert("dy".to_owned(), json!(dy));
                extra_fields.insert("fill_hole".to_owned(), json!(fill_hole_str));
                extra_fields.insert("keep_original".to_owned(), json!(keep_original));
                (out, format!("Live MCP: Move Selection ({dx}, {dy})"))
            }
            other => {
                return Err(format!(
                    "invalid live_selection_edit `op` `{other}` (expected extract_cutout, clear_masked, fill_masked, or move_selection)"
                ));
            }
        };

        let final_edited = apply_masked(&base, &edited, active_zone.as_ref());
        self.record_before_labeled(label.clone());
        self.doc.active_layer_mut().surface = final_edited;
        if let Some((crop, padding)) = trim_crop {
            let rect = Rect::new(crop.x as i32, crop.y as i32, crop.width, crop.height);
            self.doc.crop(rect);
            if padding > 0 {
                let new_w = self.doc.width().saturating_add(padding.saturating_mul(2));
                let new_h = self.doc.height().saturating_add(padding.saturating_mul(2));
                self.doc
                    .resize_canvas(new_w, new_h, Point::new(padding as i32, padding as i32));
            }
            self.fit_pending = true;
        }
        if let Some(next_sel) = next_selection_override {
            self.doc.set_selection(next_sel);
        }
        self.thumbnails_dirty = true;
        self.status = label;
        self.error = None;

        let composite = self.doc.composite();
        let metrics = compute_metrics(&composite, None);
        let preview = prepare_preview_surface_with_grid(
            &composite,
            preview_max_dim,
            CheckerboardMode::Auto,
            grid_overlay,
        );
        let png_b64 = encode_surface_png_base64(&preview)?;

        let mut payload = json!({
            "op": op,
            "width": composite.width(),
            "height": composite.height(),
            "has_selection": self.doc.has_selection(),
            "clipped_to_ai_zone": clipped_to_ai_zone,
            "undo_count": self.history.undo_labels().count(),
            "metrics": metrics,
            "grid_overlay": grid_overlay,
        });
        if let Some(obj) = payload.as_object_mut() {
            for (k, v) in extra_fields {
                obj.insert(k, v);
            }
        }
        Ok(ToolResult::ok_image_and_json(png_b64, &payload))
    }

    fn live_tool_undo_redo(&mut self, args: &Value) -> Result<ToolResult, String> {
        self.ensure_no_active_gui_interaction()?;
        let action = require_string(args, "action")?.trim().to_ascii_lowercase();
        let steps = args
            .get("steps")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, 64) as usize;
        let preview_max_dim = parse_preview_max_dim(args, 512);
        let grid_overlay = parse_grid_overlay(args);
        let restrict_to_mcp = self.checked_active_ai_zone()?.is_some() || self.ai_zone_lock_layer;

        let mut performed = 0usize;
        let mut stopped_at_human_step = false;
        match action.as_str() {
            "undo" => {
                for _ in 0..steps {
                    if !self.history.can_undo() {
                        break;
                    }
                    if restrict_to_mcp
                        && !self
                            .history
                            .undo_label()
                            .is_some_and(|label| label.starts_with("Live MCP:"))
                    {
                        if performed == 0 {
                            return Err(
                                "Cannot undo/redo past a human edit while AI Work Zone or Lock AI to Active Layer is active."
                                    .to_owned(),
                            );
                        }
                        stopped_at_human_step = true;
                        break;
                    }
                    self.undo();
                    performed += 1;
                }
            }
            "redo" => {
                for _ in 0..steps {
                    if !self.history.can_redo() {
                        break;
                    }
                    if restrict_to_mcp
                        && !self
                            .history
                            .redo_label()
                            .is_some_and(|label| label.starts_with("Live MCP:"))
                    {
                        if performed == 0 {
                            return Err(
                                "Cannot undo/redo past a human edit while AI Work Zone or Lock AI to Active Layer is active."
                                    .to_owned(),
                            );
                        }
                        stopped_at_human_step = true;
                        break;
                    }
                    self.redo();
                    performed += 1;
                }
            }
            other => {
                return Err(format!(
                    "invalid live_undo_redo `action` `{other}` (expected \"undo\" or \"redo\")"
                ));
            }
        }

        if performed > 0 {
            self.thumbnails_dirty = true;
        }

        let composite = self.doc.composite();
        let metrics = compute_metrics(&composite, None);
        let preview = prepare_preview_surface_with_grid(
            &composite,
            preview_max_dim,
            CheckerboardMode::Auto,
            grid_overlay,
        );
        let png_b64 = encode_surface_png_base64(&preview)?;

        let payload = json!({
            "action": action,
            "requested_steps": steps,
            "performed_steps": performed,
            "stopped_at_human_step": stopped_at_human_step,
            "undo_count": self.history.undo_labels().count(),
            "redo_count": self.history.redo_labels().count(),
            "can_undo": self.history.can_undo(),
            "can_redo": self.history.can_redo(),
            "width": composite.width(),
            "height": composite.height(),
            "metrics": metrics,
            "grid_overlay": grid_overlay,
        });
        Ok(ToolResult::ok_image_and_json(png_b64, &payload))
    }

    fn live_tool_export(&self, args: &Value) -> Result<ToolResult, String> {
        let output_str = require_string(args, "output_path")?.trim();
        if output_str.is_empty() {
            return Err("`output_path` must not be empty".to_owned());
        }
        let overwrite = args
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let output_path = Path::new(output_str);
        if !overwrite && output_path.symlink_metadata().is_ok() {
            return Err(format!(
                "refusing to overwrite existing file `{}` (pass `overwrite: true` to replace it)",
                output_path.display()
            ));
        }

        let export_doc = self
            .live_effect_preview
            .as_ref()
            .map(|p| &p.base)
            .unwrap_or(&self.doc);
        let is_vpaint = output_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("vpaint"));
        if is_vpaint {
            vpaint_io::save_project(export_doc, output_path).map_err(|err| format!("{err:#}"))?;
        } else {
            write_atomic_image(export_doc, output_path).map_err(|err| err.to_string())?;
        }
        let bytes_written = std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);

        let payload = json!({
            "output_path": output_path.display().to_string(),
            "width": export_doc.width(),
            "height": export_doc.height(),
            "bytes_written": bytes_written,
            "document_modified": false,
        });
        Ok(ToolResult::ok_json(&payload))
    }
}

#[cfg(unix)]
fn run_live_listener_loop(
    listener: UnixListener,
    stop: Arc<AtomicBool>,
    tx: mpsc::Sender<LiveRequest>,
    ctx: egui::Context,
) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let Ok(mut stream) = stream else {
            continue;
        };
        let timeout = Some(Duration::from_secs(60));
        let _ = stream.set_read_timeout(timeout);
        let _ = stream.set_write_timeout(timeout);

        let Ok(read_stream) = stream.try_clone() else {
            continue;
        };
        const MAX_LIVE_IPC_LINE_BYTES: u64 = 32 * 1024 * 1024;
        let mut reader = BufReader::new(read_stream);
        let mut line = String::new();
        match reader
            .by_ref()
            .take(MAX_LIVE_IPC_LINE_BYTES)
            .read_line(&mut line)
        {
            Ok(0) | Err(_) => continue,
            Ok(n) if n as u64 >= MAX_LIVE_IPC_LINE_BYTES && !line.ends_with('\n') => {
                let err_val = serde_json::to_value(ToolResult::error(format!(
                    "Live IPC request exceeded maximum allowed size ({} MiB).",
                    MAX_LIVE_IPC_LINE_BYTES / (1024 * 1024)
                )))
                .unwrap_or_else(|_| json!({"content": [], "isError": true}));
                let _ = write_json_line(&mut stream, &err_val);
                continue;
            }
            Ok(_) => {}
        }

        let parsed: Value = match serde_json::from_str(line.trim()) {
            Ok(v) => v,
            Err(err) => {
                let err_val = serde_json::to_value(ToolResult::error(format!(
                    "Invalid live IPC request JSON: {err}"
                )))
                .unwrap_or_else(|_| json!({"content": [], "isError": true}));
                let _ = write_json_line(&mut stream, &err_val);
                continue;
            }
        };

        let Some(tool) = parsed
            .get("tool")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            let err_val = serde_json::to_value(ToolResult::error(
                "Live IPC request missing string `tool` field",
            ))
            .unwrap_or_else(|_| json!({"content": [], "isError": true}));
            let _ = write_json_line(&mut stream, &err_val);
            continue;
        };
        let arguments = parsed
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));

        let (reply_tx, reply_rx) = mpsc::sync_channel::<Value>(1);
        if tx
            .send(LiveRequest {
                tool,
                arguments,
                reply: reply_tx,
            })
            .is_err()
        {
            break;
        }
        ctx.request_repaint();

        match reply_rx.recv_timeout(Duration::from_secs(55)) {
            Ok(reply_val) => {
                let _ = write_json_line(&mut stream, &reply_val);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let err_val = serde_json::to_value(ToolResult::error(
                    "Timed out waiting for 4nd3r_4r_sp3ll UI thread to process live MCP request.",
                ))
                .unwrap_or_else(|_| json!({"content": [], "isError": true}));
                let _ = write_json_line(&mut stream, &err_val);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let err_val = serde_json::to_value(ToolResult::error(
                    "4nd3r_4r_sp3ll UI thread disconnected while processing live MCP request.",
                ))
                .unwrap_or_else(|_| json!({"content": [], "isError": true}));
                let _ = write_json_line(&mut stream, &err_val);
                break;
            }
        }
    }
}

#[cfg(not(unix))]
fn generate_live_auth_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::fmt::Write as _;
    use std::hash::BuildHasher;
    use std::time::{SystemTime, UNIX_EPOCH};

    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut token = String::with_capacity(64);
    for counter in 0u64..4 {
        let state = RandomState::new();
        let word = state.hash_one((counter, nanos, pid));
        let _ = write!(&mut token, "{word:016x}");
    }
    token
}

#[cfg(not(unix))]
fn run_live_tcp_listener_loop(
    listener: TcpListener,
    expected_token: String,
    stop: Arc<AtomicBool>,
    tx: mpsc::Sender<LiveRequest>,
    ctx: egui::Context,
) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let Ok(mut stream) = stream else {
            continue;
        };
        let timeout = Some(Duration::from_secs(60));
        let _ = stream.set_read_timeout(timeout);
        let _ = stream.set_write_timeout(timeout);

        let Ok(read_stream) = stream.try_clone() else {
            continue;
        };
        const MAX_LIVE_IPC_LINE_BYTES: u64 = 32 * 1024 * 1024;
        let mut reader = BufReader::new(read_stream);
        let mut line = String::new();
        match reader
            .by_ref()
            .take(MAX_LIVE_IPC_LINE_BYTES)
            .read_line(&mut line)
        {
            Ok(0) | Err(_) => continue,
            Ok(n) if n as u64 >= MAX_LIVE_IPC_LINE_BYTES && !line.ends_with('\n') => {
                let err_val = serde_json::to_value(ToolResult::error(format!(
                    "Live IPC request exceeded maximum allowed size ({} MiB).",
                    MAX_LIVE_IPC_LINE_BYTES / (1024 * 1024)
                )))
                .unwrap_or_else(|_| json!({"content": [], "isError": true}));
                let _ = write_json_line(&mut stream, &err_val);
                continue;
            }
            Ok(_) => {}
        }

        let parsed: Value = match serde_json::from_str(line.trim()) {
            Ok(v) => v,
            Err(err) => {
                let err_val = serde_json::to_value(ToolResult::error(format!(
                    "Invalid live IPC request JSON: {err}"
                )))
                .unwrap_or_else(|_| json!({"content": [], "isError": true}));
                let _ = write_json_line(&mut stream, &err_val);
                continue;
            }
        };

        if parsed.get("auth_token").and_then(Value::as_str) != Some(expected_token.as_str()) {
            let err_val = serde_json::to_value(ToolResult::error(
                "Unauthorized live MCP request: invalid or missing auth token.",
            ))
            .unwrap_or_else(|_| json!({"content": [], "isError": true}));
            let _ = write_json_line(&mut stream, &err_val);
            continue;
        }

        let Some(tool) = parsed
            .get("tool")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            let err_val = serde_json::to_value(ToolResult::error(
                "Live IPC request missing string `tool` field",
            ))
            .unwrap_or_else(|_| json!({"content": [], "isError": true}));
            let _ = write_json_line(&mut stream, &err_val);
            continue;
        };
        let arguments = parsed
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));

        let (reply_tx, reply_rx) = mpsc::sync_channel::<Value>(1);
        if tx
            .send(LiveRequest {
                tool,
                arguments,
                reply: reply_tx,
            })
            .is_err()
        {
            break;
        }
        ctx.request_repaint();

        match reply_rx.recv_timeout(Duration::from_secs(55)) {
            Ok(reply_val) => {
                let _ = write_json_line(&mut stream, &reply_val);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let err_val = serde_json::to_value(ToolResult::error(
                    "Timed out waiting for 4nd3r_4r_sp3ll UI thread to process live MCP request.",
                ))
                .unwrap_or_else(|_| json!({"content": [], "isError": true}));
                let _ = write_json_line(&mut stream, &err_val);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let err_val = serde_json::to_value(ToolResult::error(
                    "4nd3r_4r_sp3ll UI thread disconnected while processing live MCP request.",
                ))
                .unwrap_or_else(|_| json!({"content": [], "isError": true}));
                let _ = write_json_line(&mut stream, &err_val);
                break;
            }
        }
    }
}

fn write_json_line<W: Write>(stream: &mut W, value: &Value) -> std::io::Result<()> {
    let encoded = value.to_string();
    stream.write_all(encoded.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

// ---------------------------------------------------------------------------
// Small JSON argument parsing helpers
// ---------------------------------------------------------------------------

fn require_string<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing required string parameter `{key}`"))
}

fn require_i32(args: &Value, key: &str) -> Result<i32, String> {
    args.get(key)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| format!("missing or invalid integer parameter `{key}`"))
}

fn require_u32(args: &Value, key: &str) -> Result<u32, String> {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| format!("missing or invalid non-negative integer parameter `{key}`"))
}

fn require_f32(args: &Value, key: &str) -> Result<f32, String> {
    args.get(key)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("missing or invalid numeric parameter `{key}`"))
}

fn parse_grid_overlay(args: &Value) -> bool {
    args.get("grid_overlay")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn parse_preview_max_dim(args: &Value, default_dim: u32) -> u32 {
    args.get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(default_dim))
        .clamp(64, 1536) as u32
}

fn parse_checkerboard(args: &Value) -> Result<CheckerboardMode, String> {
    match args.get("checkerboard").and_then(Value::as_str) {
        Some(s) => CheckerboardMode::parse(s),
        None => Ok(CheckerboardMode::Auto),
    }
}

fn parse_optional_crop(args: &Value) -> Result<Option<CropRect>, String> {
    let Some(val) = args.get("crop").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let crop: CropRect =
        serde_json::from_value(val.clone()).map_err(|err| format!("invalid `crop`: {err}"))?;
    Ok(Some(crop))
}

fn parse_optional_rgba(args: &Value, key: &str) -> Result<Option<Rgba8>, String> {
    let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let arr = val
        .as_array()
        .filter(|a| a.len() == 4)
        .ok_or_else(|| format!("`{key}` must be an [r, g, b, a] array of 4 integers 0..=255"))?;
    let mut ch = [0u8; 4];
    for (i, v) in arr.iter().enumerate() {
        ch[i] = v
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| format!("`{key}[{i}]` must be an integer in 0..=255"))?;
    }
    Ok(Some(Rgba8::new(ch[0], ch[1], ch[2], ch[3])))
}

/// Pixel-wise intersection `min(a[i], b[i])` of two same-sized selection masks.
fn intersect_masks_min(a: &Selection, b: &Selection) -> Option<Selection> {
    if a.width() != b.width() || a.height() != b.height() {
        return None;
    }
    let combined: Vec<u8> = a
        .mask()
        .iter()
        .zip(b.mask().iter())
        .map(|(&x, &y)| x.min(y))
        .collect();
    Selection::from_mask(a.width(), a.height(), combined)
}

/// Draws a crisp dashed Sakura-accent (`#E89BAE`) border along the contour of `zone`
/// on a full-canvas screenshot preview surface.
fn draw_ai_zone_border(surface: &mut Surface, zone: &Selection) {
    let w = surface.width();
    let h = surface.height();
    if w != zone.width() || h != zone.height() || w == 0 || h == 0 {
        return;
    }
    let mask = zone.mask();
    let sakura = Rgba8::new(232, 155, 174, 255);
    let inside = |x: u32, y: u32| -> bool { mask[(y * w + x) as usize] > 0 };
    for y in 0..h {
        for x in 0..w {
            if !inside(x, y) {
                continue;
            }
            let is_edge = x == 0
                || y == 0
                || x + 1 == w
                || y + 1 == h
                || !inside(x - 1, y)
                || !inside(x + 1, y)
                || !inside(x, y - 1)
                || !inside(x, y + 1);
            if is_edge && ((x + y) / 4) % 2 == 0 {
                let _ = surface.set(Point::new(x as i32, y as i32), sakura);
            }
        }
    }
}

/// Composites `source` into `dst` inside `target` using `fit_mode`
/// (`"cover"`, `"contain"`, `"stretch"`, `"none"`), strictly clipped to `mask`
/// (preserving anti-aliased/feathered mask coverage).
#[allow(clippy::too_many_arguments)]
fn paste_surface_into_target(
    dst: &mut Surface,
    source: &Surface,
    target: Rect,
    fit_mode: &str,
    mask: Option<&Selection>,
    blend_mode: BlendMode,
    opacity: f32,
    nearest: bool,
) -> (Rect, u64) {
    let sw = source.width();
    let sh = source.height();
    let dw = dst.width();
    let dh = dst.height();
    if sw == 0
        || sh == 0
        || dw == 0
        || dh == 0
        || target.width == 0
        || target.height == 0
        || opacity <= 0.0
    {
        return (Rect::new(target.x, target.y, 0, 0), 0);
    }

    let (placed, scale_x, scale_y, src_off_x, src_off_y) = match fit_mode {
        "none" => (Rect::new(target.x, target.y, sw, sh), 1.0_f32, 1.0_f32, 0.0_f32, 0.0_f32),
        "stretch" => (
            target,
            sw as f32 / target.width as f32,
            sh as f32 / target.height as f32,
            0.0_f32,
            0.0_f32,
        ),
        "contain" => {
            let scale = (target.width as f32 / sw as f32).min(target.height as f32 / sh as f32);
            let pw = (sw as f32 * scale).round().max(1.0) as u32;
            let ph = (sh as f32 * scale).round().max(1.0) as u32;
            let px = target.x + (target.width as i32 - pw as i32) / 2;
            let py = target.y + (target.height as i32 - ph as i32) / 2;
            (
                Rect::new(px, py, pw, ph),
                sw as f32 / pw as f32,
                sh as f32 / ph as f32,
                0.0_f32,
                0.0_f32,
            )
        }
        _ => {
            // "cover": uniform scale filling `target`, centered.
            let scale = (target.width as f32 / sw as f32).max(target.height as f32 / sh as f32);
            let inv = 1.0 / scale;
            let off_x = (sw as f32 - target.width as f32 * inv) * 0.5;
            let off_y = (sh as f32 - target.height as f32 * inv) * 0.5;
            (target, inv, inv, off_x, off_y)
        }
    };

    let x0 = placed.x.max(0);
    let y0 = placed.y.max(0);
    let x1 = (placed.x.saturating_add(placed.width as i32)).min(dw as i32);
    let y1 = (placed.y.saturating_add(placed.height as i32)).min(dh as i32);
    if x0 >= x1 || y0 >= y1 {
        return (placed, 0);
    }

    let mut written = 0_u64;
    for dy in y0..y1 {
        let v = ((dy - placed.y) as f32 + 0.5) * scale_y + src_off_y;
        for dx in x0..x1 {
            let cov = match mask {
                Some(sel) => sel.coverage(Point::new(dx, dy)),
                None => 255,
            };
            if cov == 0 {
                continue;
            }
            let u = ((dx - placed.x) as f32 + 0.5) * scale_x + src_off_x;
            let src_px = if nearest {
                sample_surface_nearest(source, u, v)
            } else {
                sample_surface_bilinear(source, u, v)
            };
            if src_px.a == 0 {
                continue;
            }
            let eff_opacity = opacity * (f32::from(cov) / 255.0);
            let p = Point::new(dx, dy);
            if let Some(base_px) = dst.get(p) {
                let blended = blend_over(base_px, src_px, blend_mode, eff_opacity);
                let _ = dst.set(p, blended);
                written += 1;
            }
        }
    }

    (placed, written)
}

fn sample_surface_nearest(surface: &Surface, u: f32, v: f32) -> Rgba8 {
    let sx = (u.floor() as i32).clamp(0, surface.width() as i32 - 1);
    let sy = (v.floor() as i32).clamp(0, surface.height() as i32 - 1);
    surface
        .get(Point::new(sx, sy))
        .unwrap_or(Rgba8::TRANSPARENT)
}

/// Premultiplied-alpha bilinear sampler so transparent edges never bleed dark halos.
fn sample_surface_bilinear(surface: &Surface, u: f32, v: f32) -> Rgba8 {
    let w = surface.width() as i32;
    let h = surface.height() as i32;
    let fx = (u - 0.5).clamp(0.0, (w - 1).max(0) as f32);
    let fy = (v - 0.5).clamp(0.0, (h - 1).max(0) as f32);
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let p00 = surface.get(Point::new(x0, y0)).unwrap_or(Rgba8::TRANSPARENT);
    let p10 = surface.get(Point::new(x1, y0)).unwrap_or(Rgba8::TRANSPARENT);
    let p01 = surface.get(Point::new(x0, y1)).unwrap_or(Rgba8::TRANSPARENT);
    let p11 = surface.get(Point::new(x1, y1)).unwrap_or(Rgba8::TRANSPARENT);

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    let premul = |c: Rgba8| -> [f32; 4] {
        let a = f32::from(c.a) / 255.0;
        [
            (f32::from(c.r) / 255.0) * a,
            (f32::from(c.g) / 255.0) * a,
            (f32::from(c.b) / 255.0) * a,
            a,
        ]
    };
    let c00 = premul(p00);
    let c10 = premul(p10);
    let c01 = premul(p01);
    let c11 = premul(p11);

    let a = c00[3] * w00 + c10[3] * w10 + c01[3] * w01 + c11[3] * w11;
    if a <= 1e-6 {
        return Rgba8::TRANSPARENT;
    }
    let r = (c00[0] * w00 + c10[0] * w10 + c01[0] * w01 + c11[0] * w11) / a;
    let g = (c00[1] * w00 + c10[1] * w10 + c01[1] * w01 + c11[1] * w11) / a;
    let b = (c00[2] * w00 + c10[2] * w10 + c01[2] * w01 + c11[2] * w11) / a;
    Rgba8::new(
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (a.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::Document;
    use vpaint_mcp::tools::ContentBlock;

    fn extract_json(result: &ToolResult) -> Value {
        assert!(!result.is_error, "expected ok ToolResult, got: {result:?}");
        for block in &result.content {
            if let ContentBlock::Text { text } = block {
                return serde_json::from_str(text).expect("valid tool json");
            }
        }
        panic!("missing text block in ToolResult");
    }

    fn extract_text(result: &ToolResult) -> String {
        for block in &result.content {
            if let ContentBlock::Text { text } = block {
                return text.clone();
            }
        }
        panic!("missing text block in ToolResult: {result:?}");
    }

    fn has_image(result: &ToolResult) -> bool {
        result
            .content
            .iter()
            .any(|b| matches!(b, ContentBlock::Image { .. }))
    }

    #[test]
    fn mcp_live_end_to_end_tools_on_editor_app() {
        let mut app = EditorApp::test_new(Document::new(64, 64));

        // 1. live_status
        let status = extract_json(&app.execute_live_tool("live_status", &json!({})));
        assert_eq!(status["width"], 64);
        assert_eq!(status["height"], 64);
        assert_eq!(status["layer_count"], 1);
        assert_eq!(status["undo_count"], 0);
        assert_eq!(status["selection"]["has_mask"], false);

        // 2. live_layers (add, rename, select)
        let added = extract_json(&app.execute_live_tool(
            "live_layers",
            &json!({ "action": "add", "name": "Paint", "fill": [255, 255, 255, 255] }),
        ));
        assert_eq!(added["layer_count"], 2);
        assert_eq!(added["active_layer_index"], 1);
        assert_eq!(added["layers"][1]["name"], "Paint");

        let renamed = extract_json(&app.execute_live_tool(
            "live_layers",
            &json!({ "action": "rename", "index": 1, "name": "Foreground" }),
        ));
        assert_eq!(renamed["layers"][1]["name"], "Foreground");

        let selected = extract_json(
            &app.execute_live_tool("live_layers", &json!({ "action": "select", "index": 1 })),
        );
        assert_eq!(selected["active_layer_index"], 1);

        // 3. live_draw
        let draw_res = app.execute_live_tool(
            "live_draw",
            &json!({
                "ops": [
                    {
                        "op": "rect",
                        "x": 8,
                        "y": 8,
                        "width": 24,
                        "height": 24,
                        "fill": [220, 40, 60, 255]
                    }
                ],
                "grid_overlay": true
            }),
        );
        assert!(has_image(&draw_res));
        let draw_json = extract_json(&draw_res);
        assert_eq!(draw_json["ops_applied"], 1);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(16, 16)),
            Some(Rgba8::new(220, 40, 60, 255))
        );

        // 4. live_screenshot
        let shot_res = app.execute_live_tool(
            "live_screenshot",
            &json!({
                "target": "composite",
                "crop": { "x": 8, "y": 8, "width": 24, "height": 24 },
                "max_dim": 128
            }),
        );
        assert!(has_image(&shot_res));
        let shot_json = extract_json(&shot_res);
        assert_eq!(shot_json["width"], 24);
        assert_eq!(shot_json["height"], 24);
        assert_eq!(shot_json["cropped"], true);

        // 5. live_selection
        let sel_res = app.execute_live_tool(
            "live_selection",
            &json!({
                "mode": "rect",
                "x": 8,
                "y": 8,
                "width": 16,
                "height": 16
            }),
        );
        assert!(has_image(&sel_res));
        let sel_json = extract_json(&sel_res);
        assert_eq!(sel_json["has_mask"], true);
        assert!(app.doc.has_selection());

        // 6. live_selection_edit (fill_masked)
        let edit_res = app.execute_live_tool(
            "live_selection_edit",
            &json!({
                "op": "fill_masked",
                "color": [20, 180, 90, 255]
            }),
        );
        assert!(has_image(&edit_res));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(12, 12)),
            Some(Rgba8::new(20, 180, 90, 255))
        );
        // Outside selection stays red.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(28, 28)),
            Some(Rgba8::new(220, 40, 60, 255))
        );

        // 7. live_sweep_preview (non-destructive!)
        let undo_before_sweep = app.history.undo_labels().count();
        let pixel_before_sweep = app.doc.active_layer().surface.get(Point::new(12, 12));
        let sweep_res = app.execute_live_tool(
            "live_sweep_preview",
            &json!({
                "variants": [
                    "invert",
                    "grayscale"
                ],
                "labels": ["Invert", "Gray"],
                "tile_size": 128
            }),
        );
        assert!(has_image(&sweep_res));
        let sweep_json = extract_json(&sweep_res);
        assert_eq!(sweep_json["non_destructive"], true);
        assert_eq!(sweep_json["variant_count"], 2);
        assert_eq!(app.history.undo_labels().count(), undo_before_sweep);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(12, 12)),
            pixel_before_sweep
        );

        // 8. live_apply_effect (invert inside selection)
        let eff_res = app.execute_live_tool(
            "live_apply_effect",
            &json!({
                "step": "invert"
            }),
        );
        assert!(has_image(&eff_res));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(12, 12)),
            Some(Rgba8::new(235, 75, 165, 255))
        );

        // 9. live_undo_redo (undo then redo)
        let undo_res =
            app.execute_live_tool("live_undo_redo", &json!({ "action": "undo", "steps": 1 }));
        assert!(has_image(&undo_res));
        let undo_json = extract_json(&undo_res);
        assert_eq!(undo_json["performed_steps"], 1);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(12, 12)),
            Some(Rgba8::new(20, 180, 90, 255))
        );

        let redo_res =
            app.execute_live_tool("live_undo_redo", &json!({ "action": "redo", "steps": 1 }));
        assert!(has_image(&redo_res));
        let redo_json = extract_json(&redo_res);
        assert_eq!(redo_json["performed_steps"], 1);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(12, 12)),
            Some(Rgba8::new(235, 75, 165, 255))
        );

        // 10. live_export (atomic write + overwrite guard)
        let out_path = std::env::temp_dir().join(format!(
            "vpaint-mcp-live-export-test-{}.png",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&out_path);
        let export_res = app.execute_live_tool(
            "live_export",
            &json!({ "output_path": out_path.display().to_string() }),
        );
        let export_json = extract_json(&export_res);
        assert_eq!(export_json["width"], 64);
        assert_eq!(export_json["height"], 64);
        assert!(export_json["bytes_written"].as_u64().unwrap() > 0);
        assert!(out_path.is_file());

        // Refuses overwrite by default.
        let overwrite_blocked = app.execute_live_tool(
            "live_export",
            &json!({ "output_path": out_path.display().to_string() }),
        );
        assert!(overwrite_blocked.is_error);

        // Allows overwrite when requested.
        let overwrite_ok = app.execute_live_tool(
            "live_export",
            &json!({ "output_path": out_path.display().to_string(), "overwrite": true }),
        );
        assert!(!overwrite_ok.is_error);

        let _ = std::fs::remove_file(&out_path);
    }

    #[test]
    fn mcp_ai_zone_is_independent_and_hard_enforces_sandbox() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        // Fill base layer with a known solid blue color.
        let blue = Rgba8::new(40, 80, 200, 255);
        app.doc.active_layer_mut().surface.pixels_mut().fill(blue);

        // Set an AI Work Zone covering [16..40, 16..40] (24x24).
        let zone = Selection::rectangle(64, 64, Rect::new(16, 16, 24, 24));
        app.apply_ai_zone_shape(zone, "Rectangle", SelectionCombineMode::Replace);

        // AI Zone is completely independent of `doc.selection()`.
        assert!(app.active_ai_zone().is_some());
        assert!(!app.doc.has_selection());

        // Setting a human selection does not overwrite or clear `ai_zone`.
        app.doc
            .set_selection(Some(Selection::rectangle(64, 64, Rect::new(0, 0, 64, 64))));
        assert!(app.active_ai_zone().is_some());
        assert!(app.doc.has_selection());

        // `live_status` reports exact `ai_zone` bounds and `lock_layer`.
        let status = extract_json(&app.execute_live_tool("live_status", &json!({})));
        assert_eq!(status["ai_zone"]["active"], true);
        assert_eq!(status["ai_zone"]["bounds"]["x"], 16);
        assert_eq!(status["ai_zone"]["bounds"]["y"], 16);
        assert_eq!(status["ai_zone"]["bounds"]["width"], 24);
        assert_eq!(status["ai_zone"]["bounds"]["height"], 24);
        assert_eq!(status["ai_zone"]["lock_layer"], false);

        // `live_screenshot` with `crop: "ai_zone"` zooms 1:1 to the AI Zone bounds.
        let shot = extract_json(&app.execute_live_tool(
            "live_screenshot",
            &json!({ "crop": "ai_zone", "max_dim": 256 }),
        ));
        assert_eq!(shot["cropped"], true);
        assert_eq!(shot["width"], 24);
        assert_eq!(shot["height"], 24);

        // `live_draw` over the ENTIRE canvas with `ignore_mask: true` MUST STILL
        // be clipped to `ai_zone` — pixels outside [16..40, 16..40] MUST remain untouched!
        let draw_json = extract_json(&app.execute_live_tool(
            "live_draw",
            &json!({
                "ops": [{
                    "op": "rect",
                    "x": 0,
                    "y": 0,
                    "width": 64,
                    "height": 64,
                    "fill": [250, 30, 30, 255]
                }],
                "ignore_mask": true
            }),
        ));
        assert_eq!(draw_json["clipped_to_ai_zone"], true);
        // Inside AI zone -> painted red.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(24, 24)),
            Some(Rgba8::new(250, 30, 30, 255))
        );
        // Outside AI zone -> untouched blue!
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(4, 4)),
            Some(blue)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(56, 56)),
            Some(blue)
        );

        // `live_apply_effect` with `ignore_mask: true` MUST STILL be clipped to `ai_zone`!
        let eff_json = extract_json(&app.execute_live_tool(
            "live_apply_effect",
            &json!({
                "step": "invert",
                "ignore_mask": true
            }),
        ));
        assert_eq!(eff_json["clipped_to_ai_zone"], true);
        // Inside AI zone -> inverted red -> cyan (5, 225, 225, 255).
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(24, 24)),
            Some(Rgba8::new(5, 225, 225, 255))
        );
        // Outside AI zone -> STILL untouched blue!
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(4, 4)),
            Some(blue)
        );

        // `live_selection_edit(extract_cutout, trim_transparent: true)` is BLOCKED while AI Zone is active.
        let blocked_trim = app.execute_live_tool(
            "live_selection_edit",
            &json!({
                "op": "extract_cutout",
                "trim_transparent": true
            }),
        );
        assert!(blocked_trim.is_error);
        let ContentBlock::Text { text } = &blocked_trim.content[0] else {
            panic!("expected error text");
        };
        assert!(
            text.contains("trim_transparent"),
            "unexpected error text: {text}"
        );
        assert_eq!(app.doc.width(), 64);
        assert_eq!(app.doc.height(), 64);
    }

    #[test]
    fn mcp_ai_zone_lock_layer_blocks_layer_switching_and_deletion() {
        let mut app = EditorApp::test_new(Document::new(32, 32));
        app.doc.add_layer("Layer 2");
        assert_eq!(app.doc.layer_count(), 2);
        assert_eq!(app.doc.active_index(), 1);

        app.ai_zone_lock_layer = true;

        // `live_status` reflects `lock_layer: true`.
        let status = extract_json(&app.execute_live_tool("live_status", &json!({})));
        assert_eq!(status["ai_zone"]["lock_layer"], true);

        // `select`, `delete`, `move` are all blocked!
        for req in [
            json!({ "action": "select", "index": 0 }),
            json!({ "action": "delete", "index": 1 }),
            json!({ "action": "move", "index": 1, "target_index": 0 }),
            json!({ "action": "rename", "index": 0, "name": "Other" }),
        ] {
            let res = app.execute_live_tool("live_layers", &req);
            assert!(res.is_error, "expected {req} to be blocked by lock_layer");
            let ContentBlock::Text { text } = &res.content[0] else {
                panic!("expected error text");
            };
            assert!(
                text.contains("Lock AI to Active Layer"),
                "unexpected error text: {text}"
            );
        }

        // `list` and renaming the active layer remain allowed.
        let list =
            extract_json(&app.execute_live_tool("live_layers", &json!({ "action": "list" })));
        assert_eq!(list["layer_count"], 2);
        let rename_active = extract_json(&app.execute_live_tool(
            "live_layers",
            &json!({ "action": "rename", "index": 1, "name": "Active Renamed" }),
        ));
        assert_eq!(rename_active["layers"][1]["name"], "Active Renamed");
    }

    #[test]
    fn mcp_ai_zone_works_while_human_has_disjoint_selection() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        let bg = Rgba8::new(20, 40, 80, 255);
        app.doc.active_layer_mut().surface.fill(bg);

        // Human has a normal selection on (0..16, 0..16).
        let human_sel = Selection::rectangle(64, 64, Rect::new(0, 0, 16, 16));
        app.doc.set_selection(Some(human_sel));

        // AI Work Zone is on a completely disjoint region (32..64, 32..64).
        app.ai_zone = Some(Selection::rectangle(64, 64, Rect::new(32, 32, 32, 32)));

        // 1. Default `live_draw` (NO `ignore_mask: true`) MUST succeed inside AI Zone
        //    without silently discarding pixels, and leave human's selection untouched.
        let draw_json = extract_json(&app.execute_live_tool(
            "live_draw",
            &json!({
                "ops": [{
                    "op": "rect",
                    "x": 0, "y": 0, "width": 64, "height": 64,
                    "fill": [255, 220, 40, 255]
                }]
            }),
        ));
        assert_eq!(draw_json["clipped_to_ai_zone"], true);
        assert_eq!(draw_json["ops_applied"], 1);
        assert_eq!(draw_json["undo_count"], 1);
        // Inside AI Zone -> yellow.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(40, 40)),
            Some(Rgba8::new(255, 220, 40, 255))
        );
        // Inside human's selection (outside AI Zone) -> untouched bg!
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(8, 8)),
            Some(bg)
        );

        // 2. Explicit `respect_selection: true` with disjoint selection MUST return an error
        //    and MUST NOT push a bogus undo step.
        let empty_intersect = app.execute_live_tool(
            "live_draw",
            &json!({
                "respect_selection": true,
                "ops": [{
                    "op": "rect",
                    "x": 0, "y": 0, "width": 64, "height": 64,
                    "fill": [10, 200, 10, 255]
                }]
            }),
        );
        assert!(empty_intersect.is_error);
        let ContentBlock::Text { text } = &empty_intersect.content[0] else {
            panic!("expected error text");
        };
        assert!(
            text.contains("does not overlap"),
            "unexpected error text: {text}"
        );
        assert_eq!(app.history.undo_labels().count(), 1);

        // 3. `live_selection_edit` with disjoint selection MUST return an error instead of
        //    escaping the AI Zone or silently doing nothing.
        let empty_sel_edit = app.execute_live_tool(
            "live_selection_edit",
            &json!({
                "op": "clear_masked"
            }),
        );
        assert!(empty_sel_edit.is_error);
        let ContentBlock::Text { text } = &empty_sel_edit.content[0] else {
            panic!("expected error text");
        };
        assert!(
            text.contains("does not overlap"),
            "unexpected error text: {text}"
        );
        // Human's region is still intact, no bogus undo step pushed.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(8, 8)),
            Some(bg)
        );
        assert_eq!(app.history.undo_labels().count(), 1);
    }

    #[test]
    fn mcp_ai_zone_fails_closed_on_dimension_mismatch() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        let bg = Rgba8::new(30, 60, 90, 255);
        app.doc.active_layer_mut().surface.fill(bg);

        // Simulate a stale wrong-dimension AI Work Zone (e.g., 32x32 on a 64x64 doc).
        app.ai_zone = Some(Selection::rectangle(32, 32, Rect::new(4, 4, 16, 16)));

        let draw_res = app.execute_live_tool(
            "live_draw",
            &json!({
                "ops": [{
                    "op": "rect",
                    "x": 0, "y": 0, "width": 64, "height": 64,
                    "fill": [255, 0, 0, 255]
                }],
                "ignore_mask": true
            }),
        );
        assert!(
            draw_res.is_error,
            "expected fail-closed error on mismatched ai_zone"
        );
        let ContentBlock::Text { text } = &draw_res.content[0] else {
            panic!("expected error text");
        };
        assert!(
            text.contains("dimensions do not match"),
            "unexpected error text: {text}"
        );
        // Canvas must remain completely untouched.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(8, 8)),
            Some(bg)
        );
        assert_eq!(app.history.undo_labels().count(), 0);
    }

    #[test]
    fn mcp_live_undo_redo_refuses_to_undo_human_edit_when_ai_zone_active() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        let human_color = Rgba8::new(10, 120, 220, 255);

        // Human performs an edit (non-"Live MCP:" undo label).
        app.record_before_labeled("Brush stroke");
        app.doc.active_layer_mut().surface.fill(human_color);

        // Activate AI Work Zone.
        app.ai_zone = Some(Selection::rectangle(64, 64, Rect::new(16, 16, 24, 24)));

        // Trying to undo immediately hits the human edit and must return an error.
        let blocked =
            app.execute_live_tool("live_undo_redo", &json!({ "action": "undo", "steps": 1 }));
        assert!(
            blocked.is_error,
            "expected undo past human edit to be blocked"
        );
        let ContentBlock::Text { text } = &blocked.content[0] else {
            panic!("expected error text");
        };
        assert!(text.contains("human edit"), "unexpected error text: {text}");
        assert_eq!(app.history.undo_labels().count(), 1);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(4, 4)),
            Some(human_color)
        );

        // Now perform a Live MCP edit, then request 5 undo steps:
        // it should undo the 1 Live MCP step and stop at the human step.
        let _ = extract_json(&app.execute_live_tool(
            "live_draw",
            &json!({
                "ops": [{
                    "op": "rect",
                    "x": 16, "y": 16, "width": 24, "height": 24,
                    "fill": [240, 50, 50, 255]
                }]
            }),
        ));
        assert_eq!(app.history.undo_labels().count(), 2);

        let partial = extract_json(
            &app.execute_live_tool("live_undo_redo", &json!({ "action": "undo", "steps": 5 })),
        );
        assert_eq!(partial["performed_steps"], 1);
        assert_eq!(partial["stopped_at_human_step"], true);
        assert_eq!(app.history.undo_labels().count(), 1);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(20, 20)),
            Some(human_color)
        );
    }

    #[test]
    fn mcp_live_draw_returns_error_while_live_effect_preview_is_active() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        let bg = Rgba8::new(50, 100, 150, 255);
        app.doc.active_layer_mut().surface.fill(bg);

        // Simulate an open Effect Preview dialog.
        app.live_effect_preview = Some(crate::app::LiveEffectPreview {
            base: app.doc.clone(),
            last_spec: EffectSpec::Invert,
            last_update: Instant::now(),
        });

        let res = app.execute_live_tool(
            "live_draw",
            &json!({
                "ops": [{
                    "op": "rect",
                    "x": 0, "y": 0, "width": 32, "height": 32,
                    "fill": [255, 255, 0, 255]
                }]
            }),
        );
        assert!(
            res.is_error,
            "expected live_draw to fail during live_effect_preview"
        );
        let ContentBlock::Text { text } = &res.content[0] else {
            panic!("expected error text");
        };
        assert!(
            text.contains("Effect Preview"),
            "unexpected error text: {text}"
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(8, 8)),
            Some(bg)
        );
        assert_eq!(app.history.undo_labels().count(), 0);
    }

    #[test]
    fn live_paste_image_base64_auto_fits_and_clips_to_ellipse_ai_zone() {
        let mut doc = Document::new(64, 64);
        let bg = Rgba8::opaque(20, 30, 40);
        doc.active_layer_mut().surface.fill(bg);
        let mut app = EditorApp::test_new(doc);

        // Set an Ellipse AI Zone covering (16..48, 16..48).
        let ellipse = Selection::ellipse(64, 64, Rect::new(16, 16, 32, 32));
        app.ai_zone = Some(ellipse);

        // Build a 12x8 solid magenta source image and encode as a data URI.
        let magenta = Rgba8::opaque(240, 40, 180);
        let src = Surface::new(12, 8, magenta);
        let b64 = encode_surface_png_base64(&src).expect("encode png");
        let data_uri = format!("data:image/png;base64,{b64}");

        let res = app.execute_live_tool(
            "live_paste_image",
            &json!({
                "image_base64": data_uri,
                "ignore_mask": true
            }),
        );
        assert!(has_image(&res));
        let json = extract_json(&res);
        assert_eq!(json["clipped_to_ai_zone"], true);
        assert_eq!(json["mask_used"], true);
        assert_eq!(json["fit"], "cover");
        assert_eq!(json["undo_count"], 1);
        assert!(json["pixels_written"].as_u64().unwrap() > 0);

        // Center of the ellipse MUST be painted magenta.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(32, 32)),
            Some(magenta)
        );
        // Bounding-box corner (16, 16) is OUTSIDE the ellipse and MUST remain untouched.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(16, 16)),
            Some(bg)
        );
        // Pixel completely outside AI Zone MUST remain untouched.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(4, 4)),
            Some(bg)
        );

        // One undo step restores the entire layer.
        app.undo();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(32, 32)),
            Some(bg)
        );
    }

    #[test]
    fn live_paste_image_from_path_supports_contain_opacity_and_validation() {
        let mut doc = Document::new(40, 40);
        let bg = Rgba8::opaque(0, 0, 0);
        doc.active_layer_mut().surface.fill(bg);
        let mut app = EditorApp::test_new(doc);

        // Save a 20x10 pure white PNG to a temp file.
        let src = Surface::new(20, 10, Rgba8::opaque(255, 255, 255));
        let tmp_dir = std::env::temp_dir().join(format!(
            "vpaint_live_paste_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let img_path = tmp_dir.join("gen.png");
        vpaint_io::save_image(&Document::from_surface(src, "gen"), &img_path).expect("save png");

        let res = app.execute_live_tool(
            "live_paste_image",
            &json!({
                "path": img_path.to_string_lossy(),
                "x": 10,
                "y": 10,
                "width": 20,
                "height": 20,
                "fit": "contain",
                "opacity": 0.5,
                "interpolation": "nearest"
            }),
        );
        let json = extract_json(&res);
        assert_eq!(json["fit"], "contain");
        assert_eq!(json["placed_rect"]["x"], 10);
        assert_eq!(json["placed_rect"]["y"], 15);
        assert_eq!(json["placed_rect"]["width"], 20);
        assert_eq!(json["placed_rect"]["height"], 10);
        assert_eq!(json["undo_count"], 1);

        // Center pixel blended at 50% white over black -> ~128 gray.
        let mid = app
            .doc
            .active_layer()
            .surface
            .get(Point::new(20, 20))
            .unwrap();
        assert!((mid.r as i32 - 128).abs() <= 2, "expected ~128, got {mid:?}");
        // Letterboxed top bar inside target rect (y=11) stays black.
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(20, 11)),
            Some(bg)
        );

        // Missing both `path` and `image_base64` returns an error.
        let err_res = app.execute_live_tool("live_paste_image", &json!({}));
        assert!(err_res.is_error);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn live_selection_morphology_combine_and_smart_select_validation() {
        let mut doc = Document::new(40, 40);
        doc.active_layer_mut().surface.fill(Rgba8::opaque(0, 0, 0));
        let mut app = EditorApp::test_new(doc);
        let empty_ai_dir = std::env::temp_dir().join(format!(
            "vpaint_live_smart_select_empty_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&empty_ai_dir);
        std::fs::create_dir_all(&empty_ai_dir).unwrap();
        app.ai_store_root = empty_ai_dir.clone();

        // Morphology fails cleanly when no selection exists.
        for mode in ["grow", "shrink", "border", "smooth"] {
            let res = app.execute_live_tool("live_selection", &json!({ "mode": mode }));
            assert!(res.is_error, "expected error for {mode}");
        }

        // Base 10x10 rect -> 6.25%.
        let base = app.execute_live_tool(
            "live_selection",
            &json!({ "mode": "rect", "x": 10, "y": 10, "width": 10, "height": 10 }),
        );
        assert!(!base.is_error);
        assert_eq!(extract_json(&base)["masked_pct"], 6.25);

        // Combine: add -> 12.5%, subtract -> 6.25%.
        let add = app.execute_live_tool(
            "live_selection",
            &json!({ "mode": "rect", "x": 24, "y": 10, "width": 10, "height": 10, "combine": "add" }),
        );
        assert!(!add.is_error);
        assert_eq!(extract_json(&add)["masked_pct"], 12.5);

        let sub = app.execute_live_tool(
            "live_selection",
            &json!({ "mode": "rect", "x": 24, "y": 10, "width": 10, "height": 10, "combine": "subtract" }),
        );
        assert!(!sub.is_error);
        assert_eq!(extract_json(&sub)["masked_pct"], 6.25);

        // Morphology: grow, shrink, border, smooth.
        let grown = app.execute_live_tool("live_selection", &json!({ "mode": "grow", "radius": 2 }));
        assert!(!grown.is_error);
        let grown_pct = extract_json(&grown)["masked_pct"].as_f64().unwrap();
        assert!(grown_pct > 6.25);

        let shrunk = app.execute_live_tool("live_selection", &json!({ "mode": "shrink", "radius": 2 }));
        assert!(!shrunk.is_error);
        let shrunk_pct = extract_json(&shrunk)["masked_pct"].as_f64().unwrap();
        assert!(shrunk_pct < grown_pct);

        let border = app.execute_live_tool("live_selection", &json!({ "mode": "border", "width": 2 }));
        assert!(!border.is_error);
        assert!(extract_json(&border)["masked_pct"].as_f64().unwrap() > 0.0);

        let smooth = app.execute_live_tool("live_selection", &json!({ "mode": "smooth", "radius": 1 }));
        assert!(!smooth.is_error);

        // Input validation errors for smart_select / segment / combine.
        assert!(
            app.execute_live_tool("live_selection", &json!({ "mode": "smart_select" }))
                .is_error
        );
        assert!(
            app.execute_live_tool(
                "live_selection",
                &json!({ "mode": "segment", "points": [[10, 10, 9]] })
            )
            .is_error
        );
        assert!(
            app.execute_live_tool(
                "live_selection",
                &json!({ "mode": "smart_select", "box": [5, 5, 5, 15] })
            )
            .is_error
        );

        // Missing models produce actionable error messages.
        let sam_missing = app.execute_live_tool(
            "live_selection",
            &json!({ "mode": "smart_select", "points": [[15, 15, 1]] }),
        );
        assert!(sam_missing.is_error);
        assert!(extract_text(&sam_missing).contains("MobileSAM"));

        let matte_missing =
            app.execute_live_tool("live_selection", &json!({ "mode": "select_subject" }));
        assert!(matte_missing.is_error);
        assert!(extract_text(&matte_missing).contains("Matte"));

        // AI Work Zone guard blocks live_selection mutations.
        app.set_ai_zone_from_selection();
        let guarded = app.execute_live_tool("live_selection", &json!({ "mode": "grow", "radius": 1 }));
        assert!(guarded.is_error);
        assert!(extract_text(&guarded).contains("AI Work Zone"));

        let _ = std::fs::remove_dir_all(&empty_ai_dir);
    }
}
