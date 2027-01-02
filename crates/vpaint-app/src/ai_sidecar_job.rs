//! Asynchronous runner for local AI sidecar effects.
//!
//! Runs all external `ai-sidecar` processes (Object Eraser, Remove Background,
//! Real-ESRGAN Super-Resolution, MobileSAM Smart Select, Line-Art Extraction,
//! Depth / Bokeh, Neural Deblur, Face Restore, and RIFE Frame Interpolation) on
//! a background worker thread so the UI remains responsive at 60 FPS, reports
//! live progress/elapsed time in the top menu bar, supports prompt OS-level
//! cancellation, validates target document/layer identity before committing,
//! and records atomic Undo/Redo entries (including for Frame Interpolation).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vpaint_core::{
    AiUpscaleReport, AiUpscaleScope, Document, History, Layer, Selection, Surface, SurfaceRevision,
};

use crate::app::{AnimationFrame, EditorApp};

/// Snapshot of an animation timeline before and after an atomic transition
/// (such as AI Frame Interpolation), paired 1:1 with a tagged `History` entry.
#[derive(Clone)]
pub(crate) struct AnimationHistoryTransition {
    pub(crate) before_frames: Vec<AnimationFrame>,
    pub(crate) before_index: usize,
    pub(crate) after_frames: Vec<AnimationFrame>,
    pub(crate) after_index: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AiSidecarProgress {
    pub(crate) stage: String,
    pub(crate) step_done: usize,
    pub(crate) step_total: usize,
}

impl AiSidecarProgress {
    pub(crate) fn new(stage: impl Into<String>, step_total: usize) -> Self {
        Self {
            stage: stage.into(),
            step_done: 0,
            step_total,
        }
    }

    /// Determinate fraction for multi-step jobs (`step_total > 1`), or `None`
    /// for single-step indeterminate jobs.
    pub(crate) fn fraction(&self) -> Option<f32> {
        if self.step_total > 1 {
            Some((self.step_done as f32 / self.step_total as f32).clamp(0.0, 1.0))
        } else {
            None
        }
    }
}

/// Captures the exact document/layer/timeline state at job launch so stale
/// completions are safely rejected instead of corrupting a changed document.
#[derive(Clone, Debug)]
pub(crate) struct AiSidecarTarget {
    pub(crate) session_id: u64,
    pub(crate) doc_size: (u32, u32),
    pub(crate) layer_id: Option<u64>,
    pub(crate) layer_revision: Option<SurfaceRevision>,
    pub(crate) doc_fingerprint: Option<u64>,
    pub(crate) animation_frame_count: Option<usize>,
    pub(crate) animation_index: Option<usize>,
}

impl AiSidecarTarget {
    pub(crate) fn for_active_layer(app: &EditorApp) -> Self {
        let layer = app.doc.active_layer();
        Self {
            session_id: app.active_session_id,
            doc_size: (app.doc.width(), app.doc.height()),
            layer_id: Some(layer.id),
            layer_revision: Some(layer.surface.revision()),
            doc_fingerprint: None,
            animation_frame_count: None,
            animation_index: None,
        }
    }

    pub(crate) fn for_document(app: &EditorApp) -> Self {
        Self {
            session_id: app.active_session_id,
            doc_size: (app.doc.width(), app.doc.height()),
            layer_id: None,
            layer_revision: None,
            doc_fingerprint: Some(document_bitmap_fingerprint(&app.doc)),
            animation_frame_count: None,
            animation_index: None,
        }
    }

    pub(crate) fn for_animation(app: &EditorApp) -> Self {
        Self {
            session_id: app.active_session_id,
            doc_size: (app.doc.width(), app.doc.height()),
            layer_id: None,
            layer_revision: None,
            doc_fingerprint: Some(document_bitmap_fingerprint(&app.doc)),
            animation_frame_count: Some(app.animation_frames.len()),
            animation_index: Some(app.animation_index),
        }
    }
}

pub(crate) enum AiSidecarResult {
    /// Layer-scoped effect (`inpaint`, `matte`, `lineart`, `depth`, `deblur`,
    /// `face-restore`). `surface` is already composed/blended against the
    /// captured source and selection on the worker thread.
    LayerEffect {
        history_label: String,
        surface: Surface,
        new_layer_name: Option<String>,
        status_msg: String,
    },
    /// Document- or layer-scoped Real-ESRGAN upscale (`upscale`).
    SuperRes {
        factor: u32,
        working_doc: Document,
        report: AiUpscaleReport,
    },
    /// MobileSAM / Select Subject smart selection (`segment` / `matte`).
    SmartSelect {
        selection: Selection,
        point_count: usize,
        combine_mode: vpaint_core::SelectionCombineMode,
    },
    /// RIFE frame interpolation (`interpolate`).
    Interpolate {
        next_frames: Vec<AnimationFrame>,
        next_index: usize,
        status_msg: String,
    },
}

#[derive(Debug)]
pub(crate) enum AiSidecarError {
    Cancelled,
    Failed(String),
}

pub(crate) struct AiSidecarJob {
    pub(crate) label: String,
    pub(crate) target: AiSidecarTarget,
    pub(crate) started: Instant,
    cancel: Arc<AtomicBool>,
    pub(crate) progress: Arc<Mutex<AiSidecarProgress>>,
    result: Arc<Mutex<Option<Result<AiSidecarResult, AiSidecarError>>>>,
    join: Option<std::thread::JoinHandle<()>>,
    /// If the worker completes while an interactive GUI edit is somehow active,
    /// hold the outcome briefly instead of dropping completed work.
    deferred_outcome: Option<Result<AiSidecarResult, AiSidecarError>>,
}

impl AiSidecarJob {
    pub(crate) fn spawn<F>(
        label: impl Into<String>,
        target: AiSidecarTarget,
        step_total: usize,
        work: F,
    ) -> Result<Self, String>
    where
        F: FnOnce(
                &AtomicBool,
                &Mutex<AiSidecarProgress>,
            ) -> Result<AiSidecarResult, AiSidecarError>
            + Send
            + 'static,
    {
        let label = label.into();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let progress = Arc::new(Mutex::new(AiSidecarProgress::new(
            format!("Running {label}…"),
            step_total,
        )));
        let progress_worker = Arc::clone(&progress);
        let result = Arc::new(Mutex::new(None));
        let result_worker = Arc::clone(&result);

        let join = std::thread::Builder::new()
            .name("vpaint-ai-sidecar-job".to_owned())
            .spawn(move || {
                let outcome = work(&cancel_worker, &progress_worker);
                *result_worker
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = Some(outcome);
            })
            .map_err(|err| format!("Could not start AI worker thread: {err}"))?;

        Ok(Self {
            label,
            target,
            started: Instant::now(),
            cancel,
            progress,
            result,
            join: Some(join),
            deferred_outcome: None,
        })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub(crate) fn poll_outcome(&mut self) -> Option<Result<AiSidecarResult, AiSidecarError>> {
        if let Some(deferred) = self.deferred_outcome.take() {
            return Some(deferred);
        }
        self.result
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }

    pub(crate) fn shutdown(mut self) {
        self.cancel();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for AiSidecarJob {
    fn drop(&mut self) {
        self.cancel();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Counts bitmap layers that will be processed by `scope`.
pub(crate) fn count_target_bitmap_layers(doc: &Document, scope: AiUpscaleScope) -> usize {
    if scope == AiUpscaleScope::ActiveLayer {
        return usize::from(!doc.active_layer().is_group());
    }
    fn count(layers: &[Layer]) -> usize {
        layers
            .iter()
            .map(|layer| {
                if layer.is_group() {
                    count(&layer.children)
                } else {
                    1
                }
            })
            .sum()
    }
    count(doc.layers())
}

/// Computes an order-sensitive fingerprint over all bitmap layer IDs and
/// surface revisions in `doc`.
pub(crate) fn document_bitmap_fingerprint(doc: &Document) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |value: u64| {
        hash ^= value;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(u64::from(doc.width()));
    mix(u64::from(doc.height()));
    fn visit(layers: &[Layer], mix: &mut impl FnMut(u64)) {
        for layer in layers {
            mix(layer.id);
            if layer.is_group() {
                mix(1);
                visit(&layer.children, mix);
            } else {
                mix(2);
                let rev = layer.surface.revision();
                mix(rev.identity);
                mix(rev.generation);
            }
        }
    }
    visit(doc.layers(), &mut mix);
    hash
}

fn find_bitmap_layer<'a>(layers: &'a [Layer], id: u64) -> Option<&'a Layer> {
    for layer in layers {
        if layer.is_group() {
            if let Some(found) = find_bitmap_layer(&layer.children, id) {
                return Some(found);
            }
        } else if layer.id == id {
            return Some(layer);
        }
    }
    None
}

fn find_bitmap_layer_mut<'a>(layers: &'a mut [Layer], id: u64) -> Option<&'a mut Layer> {
    for layer in layers {
        if layer.is_group() {
            if let Some(found) = find_bitmap_layer_mut(&mut layer.children, id) {
                return Some(found);
            }
        } else if layer.id == id {
            return Some(layer);
        }
    }
    None
}

/// Maps `vpaint_ai::invoke::InvokeError` into our typed `AiSidecarError` so
/// user cancellation stays distinct from real failures.
pub(crate) fn map_sidecar_invoke_error(err: vpaint_ai::invoke::InvokeError) -> AiSidecarError {
    match err {
        vpaint_ai::invoke::InvokeError::Cancelled { .. } => AiSidecarError::Cancelled,
        other => AiSidecarError::Failed(other.to_string()),
    }
}

impl EditorApp {
    pub(crate) fn spawn_ai_sidecar_job<F>(
        &mut self,
        label: impl Into<String>,
        target: AiSidecarTarget,
        step_total: usize,
        work: F,
    ) where
        F: FnOnce(
                &AtomicBool,
                &Mutex<AiSidecarProgress>,
            ) -> Result<AiSidecarResult, AiSidecarError>
            + Send
            + 'static,
    {
        if let Err(msg) = self.ensure_can_start_ai_job() {
            self.error = Some(msg.clone());
            self.status = msg;
            return;
        }
        let label = label.into();
        match AiSidecarJob::spawn(label.clone(), target, step_total, work) {
            Ok(job) => {
                self.ai_sidecar_job = Some(job);
                self.error = None;
                self.status = format!("Running {label}…");
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.status = err;
            }
        }
    }

    pub(crate) fn poll_ai_sidecar(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.ai_sidecar_job.take() else {
            return;
        };
        let outcome = job.poll_outcome();
        let Some(outcome) = outcome else {
            self.ai_sidecar_job = Some(job);
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        };
        if self.active_gui_lock().is_some() && job.target.session_id == self.active_session_id {
            // Defer committing until the active GUI interaction settles.
            job.deferred_outcome = Some(outcome);
            self.ai_sidecar_job = Some(job);
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let label = job.label.clone();
        let target = job.target.clone();
        // Join the finished worker thread cleanly before dropping.
        if let Some(join) = job.join.take() {
            let _ = join.join();
        }
        self.finish_ai_sidecar(&label, &target, outcome);
        ctx.request_repaint();
    }

    pub(crate) fn shutdown_ai_sidecar(&mut self) {
        if let Some(job) = self.ai_sidecar_job.take() {
            job.shutdown();
        }
    }

    #[cfg(test)]
    pub(crate) fn wait_for_ai_sidecar(&mut self) {
        let Some(mut job) = self.ai_sidecar_job.take() else {
            return;
        };
        if let Some(join) = job.join.take() {
            let _ = join.join();
        }
        let outcome = job.poll_outcome().unwrap_or(Err(AiSidecarError::Failed(
            "AI job produced no result".into(),
        )));
        let label = job.label.clone();
        let target = job.target.clone();
        self.finish_ai_sidecar(&label, &target, outcome);
    }

    fn finish_ai_sidecar(
        &mut self,
        label: &str,
        target: &AiSidecarTarget,
        outcome: Result<AiSidecarResult, AiSidecarError>,
    ) {
        match outcome {
            Err(AiSidecarError::Cancelled) => {
                self.status = format!("{label} cancelled.");
                self.error = None;
            }
            Err(AiSidecarError::Failed(err)) => {
                self.error = Some(err.clone());
                self.status = err;
            }
            Ok(result) => {
                self.commit_ai_sidecar_result(label, target, result);
            }
        }
    }

    fn commit_ai_sidecar_result(
        &mut self,
        label: &str,
        target: &AiSidecarTarget,
        result: AiSidecarResult,
    ) {
        // Animation interpolation operates on the active timeline.
        if let AiSidecarResult::Interpolate {
            next_frames,
            next_index,
            status_msg,
        } = result
        {
            if self.active_session_id != target.session_id
                || Some(self.animation_frames.len()) != target.animation_frame_count
                || Some(self.animation_index) != target.animation_index
                || Some(document_bitmap_fingerprint(&self.doc)) != target.doc_fingerprint
            {
                self.status = format!(
                    "{label} discarded: the animation timeline or tab changed while running."
                );
                return;
            }
            let before_doc = self.doc.snapshot();
            let mut before_frames = self.animation_frames.clone();
            let before_index = self.animation_index;
            if let Some(frame) = before_frames.get_mut(before_index) {
                frame.document = self.doc.clone();
            }

            self.animation_frames = next_frames;
            self.animation_index = next_index.min(self.animation_frames.len().saturating_sub(1));
            self.doc = self.animation_frames[self.animation_index].document.clone();

            let after_doc = self.doc.snapshot();
            self.history
                .record_transition_labeled(before_doc, after_doc, "AI Frame Interpolation");
            let tag = self.alloc_animation_history_tag();
            self.history.set_last_undo_tag(tag);
            self.animation_history.insert(
                tag,
                AnimationHistoryTransition {
                    before_frames,
                    before_index,
                    after_frames: self.animation_frames.clone(),
                    after_index: self.animation_index,
                },
            );
            self.prune_animation_history();

            self.dirty = true;
            self.gpu_dirty = true;
            self.clear_partial_upload();
            self.error = None;
            self.status = status_msg;
            return;
        }

        // Non-animation results can land either on the active tab or on a
        // stashed background tab if the user switched tabs while waiting.
        if self.active_session_id == target.session_id {
            let applied = apply_result_to_doc(
                label,
                target,
                result,
                &mut self.doc,
                &mut self.history,
                &mut self.ai_zone,
            );
            match applied {
                Ok((status_msg, resized)) => {
                    self.dirty = true;
                    self.gpu_dirty = true;
                    if resized {
                        self.fit_pending = true;
                        self.clear_partial_upload();
                    }
                    self.error = None;
                    self.status = status_msg;
                }
                Err(msg) => {
                    self.status = msg;
                }
            }
            return;
        }

        let stashed_idx = self
            .sessions
            .iter()
            .enumerate()
            .find(|(idx, s)| *idx != self.active_session && s.id == target.session_id)
            .map(|(idx, _)| idx);

        let Some(idx) = stashed_idx else {
            self.status = format!("{label} discarded: the target tab was closed.");
            return;
        };
        let session = &mut self.sessions[idx];
        let tab_name = session.name.clone();
        match apply_result_to_doc(
            label,
            target,
            result,
            &mut session.doc,
            &mut session.history,
            &mut session.ai_zone,
        ) {
            Ok((status_msg, resized)) => {
                session.dirty = true;
                if resized {
                    session.fit_pending = true;
                }
                self.error = None;
                self.status = format!("{status_msg} (tab '{tab_name}')");
            }
            Err(msg) => {
                self.status = msg;
            }
        }
    }

    pub(crate) fn alloc_animation_history_tag(&mut self) -> u64 {
        let tag = self.next_animation_history_tag;
        self.next_animation_history_tag = self.next_animation_history_tag.wrapping_add(1).max(1);
        tag
    }

    pub(crate) fn prune_animation_history(&mut self) {
        let current = &self.history;
        let per_frame = &self.animation_frame_histories;
        self.animation_history.retain(|tag, _| {
            current.has_tag(*tag) || per_frame.iter().any(|h| h.has_tag(*tag))
        });
    }
}

/// Validates `target` against `doc` and commits `result` with one labeled
/// `History` entry. Returns `Ok((status_message, canvas_resized))`.
fn apply_result_to_doc(
    label: &str,
    target: &AiSidecarTarget,
    result: AiSidecarResult,
    doc: &mut Document,
    history: &mut History,
    ai_zone: &mut Option<Selection>,
) -> Result<(String, bool), String> {
    if (doc.width(), doc.height()) != target.doc_size {
        return Err(format!(
            "{label} discarded: document dimensions changed while running."
        ));
    }
    match result {
        AiSidecarResult::LayerEffect {
            history_label,
            surface,
            new_layer_name,
            status_msg,
        } => {
            let Some(layer_id) = target.layer_id else {
                return Err(format!("{label} discarded: missing target layer."));
            };
            let Some(layer) = find_bitmap_layer(doc.layers(), layer_id) else {
                return Err(format!(
                    "{label} discarded: target layer was deleted while running."
                ));
            };
            if Some(layer.surface.revision()) != target.layer_revision {
                return Err(format!(
                    "{label} discarded: target layer changed while running."
                ));
            }
            if surface.width() != doc.width() || surface.height() != doc.height() {
                return Err(format!("{label} output size did not match the layer."));
            }
            let before = doc.snapshot();
            if let Some(name) = new_layer_name {
                doc.add_layer(name);
                doc.active_layer_mut().surface = surface;
            } else {
                let Some(layer_mut) = find_bitmap_layer_mut(doc.layers_mut(), layer_id) else {
                    return Err(format!(
                        "{label} discarded: target layer was deleted while running."
                    ));
                };
                layer_mut.surface = surface;
            }
            history.record_transition_labeled(before, doc.snapshot(), history_label);
            Ok((status_msg, false))
        }
        AiSidecarResult::SuperRes {
            factor,
            working_doc,
            report,
        } => {
            if Some(document_bitmap_fingerprint(doc)) != target.doc_fingerprint {
                return Err(format!(
                    "{label} discarded: document changed while running."
                ));
            }
            let before = doc.snapshot();
            *doc = working_doc;
            history.record_transition_labeled(before, doc.snapshot(), "AI Super-Resolution");
            *ai_zone = ai_zone.as_ref().and_then(|z| {
                if z.width() == report.input_width && z.height() == report.input_height {
                    Some(vpaint_core::ai_upscale::scale_selection(z, factor))
                } else {
                    None
                }
            });
            Ok((
                format!(
                    "AI Super-Resolution {factor}× applied: {}×{} → {}×{}.",
                    report.input_width,
                    report.input_height,
                    report.output_width,
                    report.output_height
                ),
                true,
            ))
        }
        AiSidecarResult::SmartSelect {
            selection,
            point_count,
            combine_mode,
        } => {
            if let Some(layer_id) = target.layer_id {
                let Some(layer) = find_bitmap_layer(doc.layers(), layer_id) else {
                    return Err(format!(
                        "{label} discarded: target layer was deleted while running."
                    ));
                };
                if Some(layer.surface.revision()) != target.layer_revision {
                    return Err(format!(
                        "{label} discarded: target layer changed while running."
                    ));
                }
            }
            if selection.width() != doc.width() || selection.height() != doc.height() {
                return Err("Smart Select mask size did not match the document.".to_owned());
            }
            let combined =
                crate::selection_ui::combine_selection(doc.selection(), &selection, combine_mode);
            let before = doc.snapshot();
            doc.set_selection(combined);
            let mode_label = crate::selection_ui::combine_label(combine_mode);
            let (hist_label, status_msg) = if point_count == 0 {
                (
                    "Select Subject",
                    format!("Select Subject applied ({mode_label})."),
                )
            } else {
                (
                    "AI Smart Select",
                    format!("Smart Select applied ({point_count} point(s), {mode_label})."),
                )
            };
            history.record_transition_labeled(before, doc.snapshot(), hist_label);
            Ok((status_msg, false))
        }
        AiSidecarResult::Interpolate { .. } => {
            Err(format!("{label}: unexpected interpolation result."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use vpaint_core::{Point, Rgba8};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_test_dir(prefix: &str) -> PathBuf {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn write_exec_script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[cfg(unix)]
    fn make_copy_script(dir: &std::path::Path, name: &str, delay_secs: Option<&str>) -> PathBuf {
        let sleep_line = delay_secs
            .map(|s| format!("sleep {s}\n"))
            .unwrap_or_default();
        write_exec_script(
            dir,
            name,
            &format!(
                "#!/bin/sh\n{sleep_line}input=\noutput=\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    --input) input=$2; shift 2;;\n    --output) output=$2; shift 2;;\n    *) shift;;\n  esac\ndone\ncp \"$input\" \"$output\"\n"
            ),
        )
    }

    #[cfg(unix)]
    #[test]
    fn async_ai_job_is_non_blocking_locks_mcp_and_cancels_promptly() {
        let dir = temp_test_dir("vpaint-async-cancel");
        let sleepy = write_exec_script(&dir, "sleepy-sidecar", "#!/bin/sh\nexec sleep 30\n");
        let model = dir.join("model.onnx");
        std::fs::write(&model, "dummy").unwrap();

        let mut app = EditorApp::test_new(Document::new(8, 8));
        app.ai_tool_state.device = "cpu".to_owned();

        // Launching must return immediately without blocking the UI thread.
        let started = Instant::now();
        app.start_ai_deblur_with(&sleepy.display().to_string(), &model.display().to_string());
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "start_ai_deblur_with blocked for {:?}",
            started.elapsed()
        );
        assert!(app.is_ai_job_running());
        assert_eq!(
            app.active_ai_lock_on_current_session().as_deref(),
            Some("AI Neural Deblur")
        );

        // Live MCP mutating calls must be rejected while the AI job runs.
        let mcp_draw = app.execute_live_tool(
            "live_draw",
            &serde_json::json!({
                "ops": [{ "op": "rect", "x": 0, "y": 0, "width": 4, "height": 4, "fill": [255, 0, 0, 255] }]
            }),
        );
        assert!(
            mcp_draw.is_error,
            "live_draw must be blocked by AI job lock"
        );
        let mcp_err_text = format!("{mcp_draw:?}");
        assert!(
            mcp_err_text.contains("AI Neural Deblur"),
            "unexpected MCP lock error: {mcp_err_text}"
        );

        // live_status must report the running AI job and edit lock.
        let status_res = app.execute_live_tool("live_status", &serde_json::json!({}));
        assert!(!status_res.is_error);
        let status_text = format!("{status_res:?}");
        assert!(status_text.contains("AI Neural Deblur"), "{status_text}");

        // Starting a second AI job must be rejected by the unified edit lock.
        app.start_ai_lineart_with(&sleepy.display().to_string(), &model.display().to_string());
        assert!(
            app.error
                .as_deref()
                .is_some_and(|e| e.contains("already running")),
            "expected already-running error, got {:?}",
            app.error
        );

        // Undo on the locked tab must be blocked while the job runs.
        app.undo();
        assert!(app.status.contains("AI job running"), "{}", app.status);

        // Cancelling kills the sleeping child promptly and releases all locks.
        let cancel_start = Instant::now();
        app.cancel_active_ai_job();
        app.wait_for_ai_sidecar();
        assert!(
            cancel_start.elapsed() < Duration::from_secs(5),
            "cancellation took too long: {:?}",
            cancel_start.elapsed()
        );
        assert!(!app.is_ai_job_running());
        assert!(
            app.error.is_none(),
            "cancel must not raise an error: {:?}",
            app.error
        );
        assert!(
            app.status.to_ascii_lowercase().contains("cancelled"),
            "{}",
            app.status
        );

        // After cancellation, Live MCP mutations work again.
        let mcp_after = app.execute_live_tool(
            "live_draw",
            &serde_json::json!({
                "ops": [{ "op": "rect", "x": 0, "y": 0, "width": 4, "height": 4, "fill": [0, 255, 0, 255] }]
            }),
        );
        assert!(
            !mcp_after.is_error,
            "live_draw should succeed after cancel: {mcp_after:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn background_ai_job_lands_on_stashed_tab_while_second_tab_stays_editable() {
        let dir = temp_test_dir("vpaint-async-stashed-tab");
        let script = make_copy_script(&dir, "copy-sidecar", Some("0.15"));
        let model = dir.join("model.onnx");
        std::fs::write(&model, "dummy").unwrap();

        let mut app = EditorApp::test_new(Document::new(4, 4));
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::new(10, 20, 30, 255));
        app.dirty = true;
        app.ai_tool_state.device = "cpu".to_owned();
        app.ai_extra_state.lineart_as_new_layer = true;

        // Open a second tab, then switch back to tab 0.
        app.open_document_in_tab(Document::new(4, 4), None, "Tab 2".to_owned());
        assert_eq!(app.sessions.len(), 2);
        app.switch_session(0);
        assert_eq!(app.doc.layers().len(), 1);

        // Start AI Line-Art on tab 0, then immediately switch to tab 1.
        app.start_ai_lineart_with(&script.display().to_string(), &model.display().to_string());
        app.switch_session(1);

        // Tab 1 is NOT locked by tab 0's AI job, so Live MCP can edit tab 1 freely.
        let mcp_tab2 = app.execute_live_tool(
            "live_draw",
            &serde_json::json!({
                "ops": [{ "op": "rect", "x": 0, "y": 0, "width": 4, "height": 4, "fill": [100, 150, 200, 255] }]
            }),
        );
        assert!(
            !mcp_tab2.is_error,
            "tab 2 should remain editable: {mcp_tab2:?}"
        );

        // Wait for tab 0's job to finish while tab 1 is still active.
        app.wait_for_ai_sidecar();
        assert!(app.error.is_none(), "{:?}", app.error);
        assert_eq!(
            app.doc.layers().len(),
            1,
            "tab 2 must not receive tab 0's layer"
        );

        // Switching back to tab 0 reveals the added Line Art layer + Undo step!
        app.switch_session(0);
        assert_eq!(
            app.doc.layers().len(),
            2,
            "tab 0 should have received Line Art layer"
        );
        assert!(app.history.can_undo());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn closing_tab_auto_cancels_running_ai_job() {
        let dir = temp_test_dir("vpaint-async-close-tab");
        let sleepy = write_exec_script(&dir, "sleepy-close", "#!/bin/sh\nexec sleep 30\n");
        let model = dir.join("model.onnx");
        std::fs::write(&model, "dummy").unwrap();

        let mut app = EditorApp::test_new(Document::new(4, 4));
        app.ai_tool_state.device = "cpu".to_owned();
        app.start_ai_deblur_with(&sleepy.display().to_string(), &model.display().to_string());
        assert!(app.is_ai_job_running());

        // Closing the active tab must automatically signal cancellation.
        app.remove_session(0);
        let start = Instant::now();
        app.wait_for_ai_sidecar();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(!app.is_ai_job_running());
        assert!(app.error.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn stale_ai_result_is_discarded_if_target_layer_mutated() {
        let dir = temp_test_dir("vpaint-async-stale");
        let script = make_copy_script(&dir, "copy-stale", Some("0.15"));
        let model = dir.join("model.onnx");
        std::fs::write(&model, "dummy").unwrap();

        let mut app = EditorApp::test_new(Document::new(4, 4));
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::new(1, 2, 3, 255));
        app.ai_tool_state.device = "cpu".to_owned();
        app.start_ai_deblur_with(&script.display().to_string(), &model.display().to_string());

        // Mutate the layer directly while the worker is in flight.
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(0, 0), Rgba8::new(250, 240, 230, 255));

        app.wait_for_ai_sidecar();
        assert!(
            app.status.contains("discarded"),
            "expected stale discard notice, got: {}",
            app.status
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::new(250, 240, 230, 255)),
            "newer pixel must not be overwritten by stale AI result"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn interpolate_supports_atomic_undo_and_redo_for_single_and_all_frames() {
        let dir = temp_test_dir("vpaint-rife-undo-redo");
        let script = make_copy_script(&dir, "rife-copy", None);
        let model = dir.join("rife.onnx");
        std::fs::write(&model, "dummy").unwrap();

        let mut doc_a = Document::new(4, 4);
        doc_a.active_layer_mut().surface = Surface::new(4, 4, Rgba8::new(10, 20, 30, 255));
        let mut doc_b = Document::new(4, 4);
        doc_b.active_layer_mut().surface = Surface::new(4, 4, Rgba8::new(200, 100, 50, 255));
        let mut doc_c = Document::new(4, 4);
        doc_c.active_layer_mut().surface = Surface::new(4, 4, Rgba8::new(50, 200, 150, 255));

        let mut app = EditorApp::test_new(doc_a.clone());
        app.animation_frames = vec![
            AnimationFrame::new(doc_a.clone(), 100),
            AnimationFrame::new(doc_b.clone(), 100),
            AnimationFrame::new(doc_c.clone(), 100),
        ];
        app.animation_index = 0;
        app.ai_tool_state.device = "cpu".to_owned();
        app.ai_extra_state.interp_all_frames = true;

        app.apply_ai_interpolate_with(&script.display().to_string(), &model.display().to_string());
        assert!(app.error.is_none(), "{:?}", app.error);
        assert_eq!(app.animation_frames.len(), 5);
        assert_eq!(app.animation_frames[0].delay_ms, 50);
        assert_eq!(app.history.undo_label(), Some("AI Frame Interpolation"));

        // Make an edit on the active frame after interpolation.
        let before_paint = app.doc.snapshot();
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(0, 0), Rgba8::new(99, 88, 77, 255));
        app.history
            .record_transition_labeled(before_paint, app.doc.snapshot(), "Brush");

        // 1st Undo: undoes only the brush edit, keeping all 5 interpolated frames.
        app.undo();
        assert_eq!(app.animation_frames.len(), 5);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::new(10, 20, 30, 255))
        );

        // 2nd Undo: atomically restores original 3 frames, 100ms delays, and index 0.
        app.undo();
        assert_eq!(app.animation_frames.len(), 3);
        assert_eq!(app.animation_index, 0);
        assert_eq!(app.animation_frames[0].delay_ms, 100);
        assert_eq!(
            app.animation_frames[2]
                .document
                .active_layer()
                .surface
                .get(Point::new(0, 0)),
            Some(Rgba8::new(50, 200, 150, 255))
        );

        // Redo: restores all 5 interpolated frames and 50ms delays!
        app.redo();
        assert_eq!(app.animation_frames.len(), 5);
        assert_eq!(app.animation_frames[0].delay_ms, 50);
        assert_eq!(app.animation_index, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
