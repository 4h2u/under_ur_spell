//! First-class Smart Select canvas tool (MobileSAM prompt/box session with
//! persistent worker + Magic Wand fallback), Select Subject (one-click Matte),
//! Refine Mask Brush (+/-), and quick result actions.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use vpaint_ai::interactive_segment::{InteractiveSegmentClient, SegmentResponse};
use vpaint_ai::invoke::{
    InvokeError, SamPromptPoint, SegmentGranularity, SidecarJob, mask_surface_to_selection,
    run_sidecar_job_detailed, validate_sidecar,
};
use vpaint_core::{
    DocumentSnapshot, Point, Selection, SelectionCombineMode, SurfaceRevision,
    ai_models::{AiTask, list_installed},
};

use crate::app::EditorApp;
use crate::selection_ui::combine_selection;

const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SmartSelectSubMode {
    #[default]
    Prompt,
    RefineBrush,
}

#[derive(Clone, Debug)]
pub(crate) struct SmartSelectSession {
    pub(crate) points: Vec<SamPromptPoint>,
    pub(crate) base_selection: Option<Selection>,
    pub(crate) base_snapshot: DocumentSnapshot,
    pub(crate) raw_mask: Option<Selection>,
    pub(crate) combine_mode: SelectionCombineMode,
    pub(crate) mask_index: usize,
    pub(crate) mask_count: usize,
    pub(crate) ious: Vec<f32>,
    pub(crate) session_gen: u64,
    pub(crate) target_session_id: u64,
    pub(crate) target_layer_id: u64,
    pub(crate) target_layer_rev: SurfaceRevision,
    pub(crate) doc_size: (u32, u32),
    pub(crate) box_drag: Option<(Point, Point)>,
    pub(crate) in_flight: bool,
    pub(crate) last_used_worker: bool,
    pub(crate) last_ms: Option<u64>,
    pub(crate) last_error: Option<String>,
}

pub(crate) struct SmartSelectWorkerReply {
    pub(crate) session_gen: u64,
    pub(crate) target_session_id: u64,
    pub(crate) target_layer_id: u64,
    pub(crate) target_layer_rev: SurfaceRevision,
    pub(crate) doc_size: (u32, u32),
    pub(crate) outcome: Result<SegmentResponse, InvokeError>,
}

#[derive(Default)]
pub(crate) struct SmartSelectWorkerState {
    client: Arc<Mutex<Option<InteractiveSegmentClient>>>,
    active_cancel: Option<Arc<AtomicBool>>,
    pending_rx: Option<Receiver<SmartSelectWorkerReply>>,
    next_gen: u64,
    last_activity: Option<Instant>,
}

impl SmartSelectWorkerState {
    pub(crate) fn cancel_in_flight(&mut self) {
        if let Some(flag) = self.active_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.pending_rx = None;
    }

    pub(crate) fn shutdown(&mut self) {
        self.cancel_in_flight();
        if let Ok(mut guard) = self.client.lock()
            && let Some(mut client) = guard.take()
        {
            client.shutdown();
        }
        self.last_activity = None;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SmartSelectPromptEngine {
    /// SAM 2.1 Hiera-Small (HQ, crisp edges, Apache-2.0) when installed.
    Sam2Small,
    /// MobileSAM AI (fast, compact ~45 MB) when installed.
    #[default]
    MobileSam,
    /// Color-based Magic Wand explicitly chosen by the user (no fallback warning).
    MagicWand,
}

impl SmartSelectPromptEngine {
    pub(crate) const fn is_ai(self) -> bool {
        matches!(self, Self::Sam2Small | Self::MobileSam)
    }

    pub(crate) const fn display_name(self) -> &'static str {
        match self {
            Self::Sam2Small => "SAM 2.1 Small",
            Self::MobileSam => "MobileSAM",
            Self::MagicWand => "Magic Wand",
        }
    }

    pub(crate) const fn size_hint(self) -> &'static str {
        match self {
            Self::Sam2Small => "~154 MB",
            Self::MobileSam => "~45 MB",
            Self::MagicWand => "Built-in",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SmartSelectFallbackNotice {
    /// Selected AI prompt model is not installed; clicks use Magic Wand fallback.
    MissingModel,
    /// AI sidecar failed at runtime; fell back to Magic Wand.
    SidecarError(String),
}

pub(crate) struct SmartSelectSettings {
    pub(crate) sub_mode: SmartSelectSubMode,
    pub(crate) prompt_engine: SmartSelectPromptEngine,
    /// Preferred object scale for SAM / SAM 2.1 multi-mask output (Auto, Detail/Part, Whole Object).
    pub(crate) granularity: SegmentGranularity,
    /// Preferred `AiTask::Matte` model ID for Select Subject (`None` = auto/best installed).
    pub(crate) subject_model_id: Option<String>,
    pub(crate) prompt_negative: bool,
    pub(crate) refine_add: bool,
    pub(crate) refine_radius: f32,
    pub(crate) refine_hardness: f32,
    pub(crate) refine_drag_before: Option<DocumentSnapshot>,
    pub(crate) refine_last_point: Option<Point>,
    pub(crate) refine_changed: bool,
    pub(crate) pending_box_drag: Option<(Point, Point)>,
    /// Set whenever a Smart Select click/drag actually fell back to Magic Wand.
    pub(crate) fallback_notice: Option<SmartSelectFallbackNotice>,
    /// User dismissed the pre-click missing-model banner for this session.
    pub(crate) missing_model_banner_dismissed: bool,
    /// Snap coarse SAM masks onto image edges via fast Guided Filter.
    pub(crate) edge_snap: bool,
    /// Clip Smart Select masks by the active layer's alpha channel (`a == 0` -> 0).
    pub(crate) clip_transparent: bool,
}

impl Default for SmartSelectSettings {
    fn default() -> Self {
        Self {
            sub_mode: SmartSelectSubMode::Prompt,
            prompt_engine: SmartSelectPromptEngine::MobileSam,
            granularity: SegmentGranularity::Auto,
            subject_model_id: None,
            prompt_negative: false,
            refine_add: true,
            refine_radius: 18.0,
            refine_hardness: 0.75,
            refine_drag_before: None,
            refine_last_point: None,
            refine_changed: false,
            pending_box_drag: None,
            fallback_notice: None,
            missing_model_banner_dismissed: false,
            edge_snap: true,
            clip_transparent: true,
        }
    }
}

impl EditorApp {
    /// Returns `true` when the Refine Mask Brush sub-mode is active on any selection tool.
    pub(crate) fn refine_brush_is_active(&self) -> bool {
        self.tool.is_selection()
            && self.smart_select_settings.sub_mode == SmartSelectSubMode::RefineBrush
    }

    /// Resolves whether a Refine Mask Brush stroke adds (`true`) or subtracts (`false`),
    /// honoring right-drag (`secondary` -> subtract), live modifiers (`Shift`/`Alt`),
    /// and the active `SelectionCombineMode` (`Add`/`Subtract`), falling back to `refine_add`.
    pub(crate) fn resolve_refine_brush_add(
        &self,
        selection_mode: SelectionCombineMode,
        secondary: bool,
    ) -> bool {
        if secondary {
            return false;
        }
        match selection_mode {
            SelectionCombineMode::Add => true,
            SelectionCombineMode::Subtract => false,
            _ => self.smart_select_settings.refine_add,
        }
    }

    /// Returns `(sidecar_program, encoder_path, decoder_path)` for MobileSAM if installed.
    pub(crate) fn resolve_smart_select_models(&mut self) -> Option<(PathBuf, PathBuf, PathBuf)> {
        self.cached_sam_triple()
    }

    /// Returns `(sidecar_program, encoder_path, decoder_path)` for SAM 2.1 Small (HQ) if installed.
    pub(crate) fn resolve_sam2_small_models(&mut self) -> Option<(PathBuf, PathBuf, PathBuf)> {
        self.cached_sam2_small_triple()
    }

    /// Returns the installed `(sidecar_program, encoder_path, decoder_path)` for the
    /// currently selected `prompt_engine`, or `None` for Magic Wand / uninstalled AI model.
    pub(crate) fn resolve_active_prompt_models(&mut self) -> Option<(PathBuf, PathBuf, PathBuf)> {
        match self.smart_select_settings.prompt_engine {
            SmartSelectPromptEngine::Sam2Small => self.resolve_sam2_small_models(),
            SmartSelectPromptEngine::MobileSam => self.resolve_smart_select_models(),
            SmartSelectPromptEngine::MagicWand => None,
        }
    }

    /// Returns `(model_id, sidecar_program, model_path)` for automatic Select Subject,
    /// honoring the user's selected `subject_model_id` first, then preferring `u2net-ncnn` (GPU).
    pub(crate) fn resolve_select_subject_model(&mut self) -> Option<(String, PathBuf, PathBuf)> {
        let installed = self.cached_installed_models_for_task(AiTask::Matte);
        if let Some(preferred) = self.smart_select_settings.subject_model_id.as_deref()
            && let Some(found) = installed.iter().find(|(id, _, _)| id == preferred)
        {
            return Some(found.clone());
        }
        installed.into_iter().next()
    }

    fn install_sam_pair(&mut self, label: &str, encoder_id: &str, decoder_id: &str) {
        let registry = crate::ai_effects_ui::load_ai_registry();
        let installed = list_installed(&self.ai_store_root).unwrap_or_default();
        let bundled_ok = vpaint_core::ai_models::bundled_sidecar_satisfies("ai-sidecar")
            && vpaint_core::ai_models::bundled_sidecar_path().is_some();
        let ids = ["ai-sidecar", encoder_id, decoder_id];
        let missing: Vec<_> = ids
            .iter()
            .filter(|id| {
                if **id == "ai-sidecar" && bundled_ok {
                    return false;
                }
                !installed.iter().any(|p| p.id == **id)
            })
            .filter_map(|id| {
                registry
                    .iter()
                    .find(|pack| pack.id == *id && pack.https_url.is_some())
                    .cloned()
            })
            .collect();
        if missing.is_empty() {
            self.open_ai_models_dialog_for(Some(AiTask::Segment));
            return;
        }
        self.ai_license_accepted = true;
        self.start_ai_install(label.to_owned(), missing);
    }

    /// Starts a one-click install of the missing MobileSAM packs (sidecar + encoder + decoder).
    pub(crate) fn install_smart_select_models(&mut self) {
        self.install_sam_pair(
            "MobileSAM (Smart Select)",
            "mobilesam-encoder",
            "mobilesam-decoder",
        );
    }

    /// Starts a one-click install of the missing SAM 2.1 Small (HQ) packs.
    pub(crate) fn install_sam2_small_models(&mut self) {
        self.install_sam_pair(
            "SAM 2.1 Small (Smart Select HQ)",
            "sam2-hiera-small-encoder",
            "sam2-hiera-small-decoder",
        );
    }

    /// Installs whichever AI prompt model is currently selected in Smart Select.
    pub(crate) fn install_active_prompt_models(&mut self) {
        match self.smart_select_settings.prompt_engine {
            SmartSelectPromptEngine::Sam2Small => self.install_sam2_small_models(),
            SmartSelectPromptEngine::MobileSam => self.install_smart_select_models(),
            SmartSelectPromptEngine::MagicWand => {
                self.open_ai_models_dialog_for(Some(AiTask::Segment));
            }
        }
    }

    /// Starts a one-click install of a specific `AiTask::Matte` model + its required runtime.
    pub(crate) fn install_matte_model(&mut self, model_id: &str) {
        let registry = crate::ai_effects_ui::load_ai_registry();
        let installed = list_installed(&self.ai_store_root).unwrap_or_default();
        let Some(model_pack) = registry
            .iter()
            .find(|pack| pack.id == model_id && pack.https_url.is_some())
            .cloned()
        else {
            self.open_ai_models_dialog_for(Some(AiTask::Matte));
            return;
        };
        let runtime_id = model_pack.runtime_id.unwrap_or("ai-sidecar");
        let bundled_ok = vpaint_core::ai_models::bundled_sidecar_satisfies(runtime_id)
            && vpaint_core::ai_models::bundled_sidecar_path().is_some();
        let mut missing = Vec::new();
        if !bundled_ok
            && !installed.iter().any(|p| p.id == runtime_id)
            && let Some(rt_pack) = registry
                .iter()
                .find(|pack| pack.id == runtime_id && pack.https_url.is_some())
                .cloned()
        {
            missing.push(rt_pack);
        }
        if !installed.iter().any(|p| p.id == model_id) {
            missing.push(model_pack.clone());
        }
        if missing.is_empty() {
            self.open_ai_models_dialog_for(Some(AiTask::Matte));
            return;
        }
        self.ai_license_accepted = true;
        self.start_ai_install(
            format!("Select Subject ({})", model_pack.display_name()),
            missing,
        );
    }

    /// Starts a one-click install of the recommended Select Subject model (`u2net-ncnn` GPU).
    pub(crate) fn install_select_subject_model(&mut self) {
        let target = self
            .smart_select_settings
            .subject_model_id
            .clone()
            .unwrap_or_else(|| "u2net-ncnn".to_owned());
        self.install_matte_model(&target);
    }

    fn ensure_smart_select_session(
        &mut self,
        mode: SelectionCombineMode,
    ) -> Option<&mut SmartSelectSession> {
        let layer = self.doc.active_layer();
        let layer_id = layer.id;
        let layer_rev = layer.surface.revision();
        let doc_size = (self.doc.width(), self.doc.height());
        let session_id = self.active_session_id;
        let needs_new = match self.smart_select_session.as_ref() {
            Some(s) => {
                s.target_session_id != session_id
                    || s.target_layer_id != layer_id
                    || s.target_layer_rev != layer_rev
                    || s.doc_size != doc_size
            }
            None => true,
        };
        if needs_new {
            self.smart_select_worker.cancel_in_flight();
            let base_selection = self.doc.selection().cloned();
            let base_snapshot = self.doc.snapshot();
            self.smart_select_session = Some(SmartSelectSession {
                points: Vec::new(),
                base_selection,
                base_snapshot,
                raw_mask: None,
                combine_mode: mode,
                mask_index: 0,
                mask_count: 1,
                ious: Vec::new(),
                session_gen: 0,
                target_session_id: session_id,
                target_layer_id: layer_id,
                target_layer_rev: layer_rev,
                doc_size,
                box_drag: None,
                in_flight: false,
                last_used_worker: false,
                last_ms: None,
                last_error: None,
            });
        }
        // Keep `s.combine_mode` intact across refinement points (+/-) in the same
        // session so releasing Shift/Alt before adding a refinement click never
        // clobbers the base selection back to Replace.
        self.smart_select_session.as_mut()
    }

    /// Updates the global `SelectionCombineMode` and live-refreshes any active
    /// Smart Select or Magic Wand preview so the new combine mode is visible immediately.
    pub(crate) fn set_selection_mode(&mut self, mode: SelectionCombineMode) {
        if self.selection_mode == mode {
            return;
        }
        self.selection_mode = mode;
        if let Some(s) = self.smart_select_session.as_mut() {
            s.combine_mode = mode;
            self.refresh_smart_select_preview();
        }
        if let Some(mw) = self.magic_wand_live.as_mut() {
            mw.mode = mode;
            self.refresh_magic_wand_preview();
        }
        self.status = format!(
            "Selection mode: {}",
            crate::selection_ui::combine_label(mode)
        );
    }

    pub(crate) fn set_smart_select_sub_mode(&mut self, next: SmartSelectSubMode) {
        if self.smart_select_settings.sub_mode == next {
            return;
        }
        if next == SmartSelectSubMode::RefineBrush && self.smart_select_session.is_some() {
            self.commit_smart_select_session();
        }
        self.smart_select_settings.sub_mode = next;
    }

    /// Updates the preferred mask scale (`Auto` | `Detail` | `Whole`) and, if a
    /// Smart Select session already has prompt points, immediately re-decodes
    /// using the cached image embedding so the user sees the new scope live.
    pub(crate) fn set_smart_select_granularity(&mut self, next: SegmentGranularity) {
        if self.smart_select_settings.granularity == next {
            return;
        }
        self.smart_select_settings.granularity = next;
        let has_points = self
            .smart_select_session
            .as_ref()
            .is_some_and(|s| !s.points.is_empty());
        if has_points
            && !self.active_is_group()
            && self.active_is_effectively_visible()
            && let Some((program, encoder, decoder)) = self.resolve_active_prompt_models()
        {
            self.dispatch_smart_select_request(program, encoder, decoder, None, false);
        }
    }

    pub(crate) fn smart_select_add_point(
        &mut self,
        point: Point,
        fg: bool,
        mode: SelectionCombineMode,
    ) {
        if self.active_is_group() {
            self.status = "Smart Select requires an active bitmap layer, not a group.".to_owned();
            return;
        }
        if !self.active_is_effectively_visible() {
            self.status = "Smart Select: active layer is hidden — make it visible first.".to_owned();
            return;
        }
        if self.smart_select_settings.prompt_engine == SmartSelectPromptEngine::MagicWand {
            let wand_mode = if !fg {
                SelectionCombineMode::Subtract
            } else {
                mode
            };
            self.smart_select_settings.fallback_notice = None;
            self.apply_magic_wand(point, wand_mode);
            return;
        }
        let Some((program, encoder, decoder)) = self.resolve_active_prompt_models() else {
            let engine_name = self.smart_select_settings.prompt_engine.display_name();
            let fallback_mode = if !fg {
                SelectionCombineMode::Subtract
            } else {
                mode
            };
            self.smart_select_settings.fallback_notice =
                Some(SmartSelectFallbackNotice::MissingModel);
            self.apply_magic_wand(point, fallback_mode);
            self.status = format!(
                "{engine_name} not installed — used Magic Wand fallback. Click 'Install {engine_name}' to enable AI Smart Select."
            );
            return;
        };
        if matches!(
            self.smart_select_settings.fallback_notice,
            Some(SmartSelectFallbackNotice::MissingModel)
        ) {
            self.smart_select_settings.fallback_notice = None;
        }
        let prompt = if fg {
            SamPromptPoint::fg(point.x, point.y)
        } else {
            SamPromptPoint::bg(point.x, point.y)
        };
        let use_prev_mask = self
            .smart_select_session
            .as_ref()
            .is_some_and(|s| s.raw_mask.is_some() && !s.points.is_empty());
        let Some(session) = self.ensure_smart_select_session(mode) else {
            return;
        };
        session.points.push(prompt);
        session.last_error = None;
        self.dispatch_smart_select_request(program, encoder, decoder, None, use_prev_mask);
    }

    pub(crate) fn smart_select_set_box(
        &mut self,
        a: Point,
        b: Point,
        mode: SelectionCombineMode,
    ) {
        if self.active_is_group() {
            self.status = "Smart Select requires an active bitmap layer, not a group.".to_owned();
            return;
        }
        if !self.active_is_effectively_visible() {
            self.status = "Smart Select: active layer is hidden — make it visible first.".to_owned();
            return;
        }
        let x0 = a.x.min(b.x);
        let y0 = a.y.min(b.y);
        let x1 = a.x.max(b.x);
        let y1 = a.y.max(b.y);
        if (x1 - x0).abs() < 2 && (y1 - y0).abs() < 2 {
            self.smart_select_add_point(a, !self.smart_select_settings.prompt_negative, mode);
            return;
        }
        if self.smart_select_settings.prompt_engine == SmartSelectPromptEngine::MagicWand {
            let center = Point::new((x0 + x1) / 2, (y0 + y1) / 2);
            self.smart_select_settings.fallback_notice = None;
            self.apply_magic_wand(center, mode);
            return;
        }
        let Some((program, encoder, decoder)) = self.resolve_active_prompt_models() else {
            let engine_name = self.smart_select_settings.prompt_engine.display_name();
            let center = Point::new((x0 + x1) / 2, (y0 + y1) / 2);
            self.smart_select_settings.fallback_notice =
                Some(SmartSelectFallbackNotice::MissingModel);
            self.apply_magic_wand(center, mode);
            self.status =
                format!("{engine_name} not installed — used Magic Wand fallback at box center.");
            return;
        };
        if matches!(
            self.smart_select_settings.fallback_notice,
            Some(SmartSelectFallbackNotice::MissingModel)
        ) {
            self.smart_select_settings.fallback_notice = None;
        }
        let Some(session) = self.ensure_smart_select_session(mode) else {
            return;
        };
        session
            .points
            .retain(|p| p.label != SamPromptPoint::LABEL_BOX_TL && p.label != SamPromptPoint::LABEL_BOX_BR);
        session.points.push(SamPromptPoint::box_tl(x0, y0));
        session.points.push(SamPromptPoint::box_br(x1, y1));
        session.box_drag = None;
        session.last_error = None;
        self.dispatch_smart_select_request(program, encoder, decoder, None, false);
    }

    pub(crate) fn smart_select_cycle_mask(&mut self) {
        let Some(mask_count) = self.smart_select_session.as_ref().map(|s| s.mask_count) else {
            return;
        };
        if mask_count <= 1 {
            return;
        }
        let Some((program, encoder, decoder)) = self.resolve_active_prompt_models() else {
            return;
        };
        let next_idx = if let Some(s) = self.smart_select_session.as_mut() {
            s.mask_index = (s.mask_index + 1) % s.mask_count;
            s.mask_index
        } else {
            return;
        };
        self.dispatch_smart_select_request(program, encoder, decoder, Some(next_idx), false);
    }

    pub(crate) fn smart_select_undo_point(&mut self) {
        let Some((is_empty, base_sel)) = self.smart_select_session.as_mut().map(|s| {
            if let Some(popped) = s.points.pop()
                && popped.label == SamPromptPoint::LABEL_BOX_BR
                && s.points
                    .last()
                    .is_some_and(|p| p.label == SamPromptPoint::LABEL_BOX_TL)
            {
                s.points.pop();
            }
            (s.points.is_empty(), s.base_selection.clone())
        }) else {
            return;
        };
        if is_empty {
            self.smart_select_worker.cancel_in_flight();
            self.doc.set_selection(base_sel);
            self.gpu_dirty = true;
            if let Some(s) = self.smart_select_session.as_mut() {
                s.raw_mask = None;
                s.in_flight = false;
                s.mask_count = 1;
                s.mask_index = 0;
                s.ious.clear();
            }
            self.status = "Smart Select: points cleared.".to_owned();
            return;
        }
        if let Some((program, encoder, decoder)) = self.resolve_active_prompt_models() {
            self.dispatch_smart_select_request(program, encoder, decoder, None, false);
        }
    }

    pub(crate) fn smart_select_clear_points(&mut self) {
        self.cancel_smart_select_session();
    }

    fn dispatch_smart_select_request(
        &mut self,
        program: PathBuf,
        encoder: PathBuf,
        decoder: PathBuf,
        mask_index: Option<usize>,
        use_prev_mask: bool,
    ) {
        self.smart_select_worker.cancel_in_flight();
        self.smart_select_worker.next_gen = self.smart_select_worker.next_gen.wrapping_add(1);
        let session_gen = self.smart_select_worker.next_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.smart_select_worker.active_cancel = Some(Arc::clone(&cancel));
        self.smart_select_worker.last_activity = Some(Instant::now());

        let (points, target_session_id, target_layer_id, target_layer_rev, doc_size) = {
            let Some(s) = self.smart_select_session.as_mut() else {
                return;
            };
            s.session_gen = session_gen;
            s.in_flight = true;
            (
                s.points.clone(),
                s.target_session_id,
                s.target_layer_id,
                s.target_layer_rev,
                s.doc_size,
            )
        };
        let surface = self.doc.active_layer().surface.clone();
        let device = self.ai_tool_state.device.clone();
        let granularity = self.smart_select_settings.granularity;
        let client_arc = Arc::clone(&self.smart_select_worker.client);
        let (tx, rx) = mpsc::channel();
        self.smart_select_worker.pending_rx = Some(rx);
        self.status = "Smart Select: analyzing…".to_owned();

        let program_str = program.display().to_string();
        std::thread::Builder::new()
            .name("vpaint-smart-select".to_owned())
            .spawn(move || {
                let outcome = {
                    let mut guard = client_arc
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner());
                    let needs_new = !guard.as_ref().is_some_and(|c| {
                        c.matches_config(&program_str, &encoder, &decoder, &device)
                    });
                    if needs_new {
                        if let Some(mut old) = guard.take() {
                            old.shutdown();
                        }
                        *guard = Some(InteractiveSegmentClient::new(
                            program_str,
                            encoder,
                            decoder,
                            device,
                        ));
                    }
                    guard.as_mut().expect("client initialized").segment(
                        (target_layer_id, target_layer_rev),
                        &surface,
                        &points,
                        mask_index,
                        granularity,
                        use_prev_mask,
                        &cancel,
                    )
                };
                let _ = tx.send(SmartSelectWorkerReply {
                    session_gen,
                    target_session_id,
                    target_layer_id,
                    target_layer_rev,
                    doc_size,
                    outcome,
                });
            })
            .ok();
    }

    pub(crate) fn poll_smart_select_worker(&mut self, ctx: &egui::Context) {
        let reply = if let Some(rx) = self.smart_select_worker.pending_rx.as_ref() {
            match rx.try_recv() {
                Ok(r) => {
                    self.smart_select_worker.pending_rx = None;
                    self.smart_select_worker.active_cancel = None;
                    Some(r)
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(16));
                    None
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.smart_select_worker.pending_rx = None;
                    self.smart_select_worker.active_cancel = None;
                    if let Some(s) = self.smart_select_session.as_mut() {
                        s.in_flight = false;
                        s.last_error = Some("Smart Select worker stopped unexpectedly.".to_owned());
                    }
                    None
                }
            }
        } else {
            None
        };

        if let Some(reply) = reply {
            self.apply_smart_select_reply(reply);
        }

        // Release worker RAM after idle timeout when no request is running.
        if self.smart_select_worker.pending_rx.is_none()
            && self
                .smart_select_worker
                .last_activity
                .is_some_and(|t| t.elapsed() >= WORKER_IDLE_TIMEOUT)
        {
            self.smart_select_worker.shutdown();
        }
    }

    /// Applies optional Guided-Filter edge snapping and transparent-alpha clipping
    /// to a raw Smart Select mask against the active layer's surface.
    pub(crate) fn refine_smart_select_mask(&self, raw: &Selection) -> Selection {
        let mut out = raw.clone();
        if self.active_is_group() {
            return out;
        }
        let surface = &self.doc.active_layer().surface;
        if self.smart_select_settings.edge_snap {
            let radius = (surface.width().max(surface.height()) / 180).clamp(4, 16);
            out = out.refine_edges_guided(surface, radius, 0.002);
        }
        if self.smart_select_settings.clip_transparent {
            out = out.clip_to_surface_alpha(surface);
        }
        out
    }

    /// Recomputes the live Smart Select preview immediately when `edge_snap` or
    /// `clip_transparent` is toggled, without re-running MobileSAM.
    pub(crate) fn refresh_smart_select_preview(&mut self) {
        let Some((raw, base_sel, combine_mode)) = self.smart_select_session.as_ref().and_then(|s| {
            s.raw_mask
                .as_ref()
                .map(|r| (r.clone(), s.base_selection.clone(), s.combine_mode))
        }) else {
            return;
        };
        let refined = self.refine_smart_select_mask(&raw);
        let preview = combine_selection(base_sel.as_ref(), &refined, combine_mode);
        self.doc.set_selection(preview);
        self.gpu_dirty = true;
    }

    /// One-click Guided-Filter edge snap + optional alpha clip on the current
    /// selection for any selection tool, recorded as a single Undo step.
    pub(crate) fn snap_selection_edges_to_layer(&mut self) -> bool {
        if self.active_is_group() {
            self.status = "Edge Snap requires an active bitmap layer.".to_owned();
            return false;
        }
        self.commit_smart_select_session();
        let Some(current) = self.doc.selection().cloned() else {
            return false;
        };
        let surface = &self.doc.active_layer().surface;
        let radius = (surface.width().max(surface.height()) / 180).clamp(4, 16);
        let mut refined = current.refine_edges_guided(surface, radius, 0.002);
        if self.smart_select_settings.clip_transparent {
            refined = refined.clip_to_surface_alpha(surface);
        }
        let next = if refined.is_empty() { None } else { Some(refined) };
        if self.doc.selection() == next.as_ref() {
            return false;
        }
        let before = self.doc.snapshot();
        self.doc.set_selection(next);
        self.history
            .record_transition_labeled(before, self.doc.snapshot(), "Edge Snap Selection");
        self.gpu_dirty = true;
        self.status = "Selection edges snapped to image.".to_owned();
        true
    }

    pub(crate) fn apply_smart_select_reply(&mut self, reply: SmartSelectWorkerReply) {
        let current_layer = self.doc.active_layer();
        let matches_target = self.smart_select_session.as_ref().is_some_and(|s| {
            s.session_gen == reply.session_gen
                && s.target_session_id == reply.target_session_id
                && self.active_session_id == reply.target_session_id
                && s.target_layer_id == reply.target_layer_id
                && current_layer.id == reply.target_layer_id
                && s.target_layer_rev == reply.target_layer_rev
                && current_layer.surface.revision() == reply.target_layer_rev
                && s.doc_size == reply.doc_size
                && (self.doc.width(), self.doc.height()) == reply.doc_size
        });
        if !matches_target {
            return;
        }
        match reply.outcome {
            Ok(resp) => {
                let (base_sel, combine_mode, pt_count) = {
                    let s = self.smart_select_session.as_mut().expect("session checked");
                    s.in_flight = false;
                    s.last_error = None;
                    s.last_used_worker = resp.used_worker;
                    s.last_ms = Some(resp.encode_ms.unwrap_or(0) + resp.decode_ms);
                    s.mask_count = resp.mask_count;
                    s.mask_index = resp.selected_index;
                    s.ious = resp.ious;
                    s.raw_mask = Some(resp.selection.clone());
                    (s.base_selection.clone(), s.combine_mode, s.points.len())
                };
                let refined = self.refine_smart_select_mask(&resp.selection);
                let preview = combine_selection(base_sel.as_ref(), &refined, combine_mode);
                self.doc.set_selection(preview);
                self.gpu_dirty = true;
                self.smart_select_settings.fallback_notice = None;
                self.smart_select_worker.last_activity = Some(Instant::now());
                let mode_tag = if resp.used_worker { "cached" } else { "one-shot" };
                let cand = if resp.mask_count > 1 {
                    format!(" · mask {}/{} (Tab)", resp.selected_index + 1, resp.mask_count)
                } else {
                    String::new()
                };
                self.status = format!(
                    "Smart Select preview ({pt_count} prompt(s), {mode_tag}, {} ms{cand}) — Enter to apply, Esc to cancel",
                    resp.encode_ms.unwrap_or(0) + resp.decode_ms
                );
            }
            Err(InvokeError::Cancelled { .. }) => {
                if let Some(s) = self.smart_select_session.as_mut() {
                    s.in_flight = false;
                }
            }
            Err(err) => {
                let session = self.smart_select_session.take().expect("session checked");
                let msg = err.to_string();
                let fallback_pt = session
                    .points
                    .iter()
                    .rev()
                    .find(|p| p.label == SamPromptPoint::LABEL_FG)
                    .map(|p| Point::new(p.x, p.y))
                    .or_else(|| {
                        let tl = session
                            .points
                            .iter()
                            .find(|p| p.label == SamPromptPoint::LABEL_BOX_TL)?;
                        let br = session
                            .points
                            .iter()
                            .find(|p| p.label == SamPromptPoint::LABEL_BOX_BR)?;
                        Some(Point::new((tl.x + br.x) / 2, (tl.y + br.y) / 2))
                    });
                // Restore base_selection before Magic Wand records its own single Undo step,
                // so no open preview session collides with Magic Wand history.
                self.doc.set_selection(session.base_selection);
                self.smart_select_settings.fallback_notice =
                    Some(SmartSelectFallbackNotice::SidecarError(msg));
                if let Some(pt) = fallback_pt {
                    self.apply_magic_wand(pt, session.combine_mode);
                    self.status =
                        format!("Smart Select failed ({err}) — Magic Wand fallback used.");
                } else {
                    self.gpu_dirty = true;
                    self.status = format!("Smart Select failed ({err}).");
                }
            }
        }
    }

    /// Commits an active Smart Select preview session as a single Undo entry.
    pub(crate) fn commit_smart_select_session(&mut self) -> bool {
        self.smart_select_worker.cancel_in_flight();
        let Some(session) = self.smart_select_session.take() else {
            return false;
        };
        if session.raw_mask.is_none() {
            self.doc.set_selection(session.base_selection);
            self.gpu_dirty = true;
            return false;
        }
        let after = self.doc.snapshot();
        if self.doc.selection() != session.base_selection.as_ref() {
            self.history
                .record_transition_labeled(session.base_snapshot, after, "Smart Select");
            self.status = "Smart Select applied.".to_owned();
        }
        self.gpu_dirty = true;
        true
    }

    /// Cancels an active Smart Select preview session, restoring the prior selection
    /// with zero Undo entries recorded.
    pub(crate) fn cancel_smart_select_session(&mut self) -> bool {
        self.smart_select_worker.cancel_in_flight();
        let Some(session) = self.smart_select_session.take() else {
            return false;
        };
        self.doc.set_selection(session.base_selection);
        self.gpu_dirty = true;
        self.status = "Smart Select cancelled.".to_owned();
        true
    }

    pub(crate) fn shutdown_smart_select_worker(&mut self) {
        self.smart_select_worker.shutdown();
    }

    // --------------------------------------------------- Refine Mask Brush

    pub(crate) fn begin_refine_selection_brush(&mut self, point: Point, add: bool) {
        if self.smart_select_session.is_some() {
            self.commit_smart_select_session();
        }
        self.smart_select_settings.refine_drag_before = Some(self.doc.snapshot());
        self.smart_select_settings.refine_last_point = Some(point);
        self.smart_select_settings.refine_changed = false;
        let radius = self.smart_select_settings.refine_radius;
        let hardness = self.smart_select_settings.refine_hardness;
        let mut sel = self
            .doc
            .selection()
            .cloned()
            .unwrap_or_else(|| Selection::empty(self.doc.width(), self.doc.height()));
        if sel.paint_brush_dab(point, radius, hardness, add) {
            self.smart_select_settings.refine_changed = true;
            self.doc.set_selection(if sel.is_empty() { None } else { Some(sel) });
            self.gpu_dirty = true;
        }
    }

    pub(crate) fn drag_refine_selection_brush(&mut self, point: Point, add: bool) {
        if self.smart_select_settings.refine_drag_before.is_none() {
            self.begin_refine_selection_brush(point, add);
            return;
        }
        let from = self
            .smart_select_settings
            .refine_last_point
            .unwrap_or(point);
        self.smart_select_settings.refine_last_point = Some(point);
        let radius = self.smart_select_settings.refine_radius;
        let hardness = self.smart_select_settings.refine_hardness;
        let mut sel = self
            .doc
            .selection()
            .cloned()
            .unwrap_or_else(|| Selection::empty(self.doc.width(), self.doc.height()));
        if sel.paint_brush_stroke(from, point, radius, hardness, add) {
            self.smart_select_settings.refine_changed = true;
            self.doc.set_selection(if sel.is_empty() { None } else { Some(sel) });
            self.gpu_dirty = true;
        }
    }

    pub(crate) fn end_refine_selection_brush(&mut self) {
        let Some(before) = self.smart_select_settings.refine_drag_before.take() else {
            return;
        };
        self.smart_select_settings.refine_last_point = None;
        let changed = std::mem::take(&mut self.smart_select_settings.refine_changed);
        if changed {
            let after = self.doc.snapshot();
            self.history
                .record_transition_labeled(before, after, "Refine Selection Brush");
            self.status = "Selection refined.".to_owned();
        }
    }

    // --------------------------------------------------- Select Subject (Auto)

    pub(crate) fn start_select_subject(&mut self) {
        if self.active_is_group() {
            self.error = Some("Select Subject needs a bitmap layer, not a group.".into());
            return;
        }
        if self.smart_select_session.is_some() {
            // Preserve any existing Smart Select mask so Add/Subtract/Intersect/Xor
            // with Select Subject combines cleanly against it instead of discarding it.
            self.commit_smart_select_session();
        }
        let Some((model_id, runtime_path, model_path)) = self.resolve_select_subject_model() else {
            self.install_select_subject_model();
            self.status = "Installing Select Subject model (U²-Net GPU)…".to_owned();
            return;
        };
        let program = runtime_path.display().to_string();
        let model = model_path.display().to_string();
        if let Err(err) = validate_sidecar(&program, &model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_active_layer(self);
        let source = self.doc.active_layer().surface.clone();
        let device = self.ai_tool_state.device.clone();
        let combine_mode = self.selection_mode;

        self.spawn_ai_sidecar_job(
            format!("Select Subject ({model_id})"),
            target,
            1,
            move |cancel, _progress| {
                let mut job = SidecarJob::new(
                    &program,
                    "matte",
                    &model,
                    &device,
                    &source,
                    Duration::from_secs(120),
                );
                job.cancel = Some(cancel);
                let matte_surface = run_sidecar_job_detailed(&job)
                    .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
                let Some(selection) = mask_surface_to_selection(&matte_surface) else {
                    return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                        "Select Subject returned an invalid matte.".to_owned(),
                    ));
                };
                Ok(crate::ai_sidecar_job::AiSidecarResult::SmartSelect {
                    selection,
                    point_count: 0,
                    combine_mode,
                })
            },
        );
    }

    // --------------------------------------------------- Quick Actions

    pub(crate) fn smart_select_cutout_to_new_layer(&mut self) -> bool {
        self.commit_smart_select_session();
        if self.active_is_group() {
            self.status = "Cutout requires an active bitmap layer.".to_owned();
            return false;
        }
        let Some(selection) = self.doc.selection().cloned() else {
            self.status = "Cutout: create a selection first.".to_owned();
            return false;
        };
        let src = &self.doc.active_layer().surface;
        let (w, h) = (src.width(), src.height());
        let mut cutout = vpaint_core::Surface::transparent(w, h);
        for (dst, (&px, &cov)) in cutout
            .pixels_mut()
            .iter_mut()
            .zip(src.pixels().iter().zip(selection.mask().iter()))
        {
            if cov > 0 && px.a > 0 {
                let a = ((u32::from(px.a) * u32::from(cov) + 127) / 255) as u8;
                *dst = vpaint_core::Rgba8::new(px.r, px.g, px.b, a);
            }
        }
        let before = self.doc.snapshot();
        let idx = self.doc.add_layer("Subject Cutout");
        self.doc.layers_mut()[idx].surface = cutout;
        self.doc.set_selection(None);
        self.history
            .record_transition_labeled(before, self.doc.snapshot(), "Cutout to New Layer");
        self.dirty = true;
        self.gpu_dirty = true;
        self.thumbnails_dirty = true;
        self.status = "Subject extracted to new layer.".to_owned();
        true
    }

    pub(crate) fn smart_select_remove_background(&mut self) -> bool {
        self.commit_smart_select_session();
        if self.active_is_group() {
            self.status = "Remove BG requires an active bitmap layer.".to_owned();
            return false;
        }
        if !self.active_is_effectively_visible() {
            self.status = "Remove BG: active layer is hidden — make it visible first.".to_owned();
            return false;
        }
        if self.doc.active_layer().alpha_lock {
            self.status =
                "Remove BG: Alpha Lock is enabled on this layer — unlock alpha first.".to_owned();
            return false;
        }
        let Some(selection) = self.doc.selection().cloned() else {
            self.status = "Remove BG: create a selection first.".to_owned();
            return false;
        };
        let inverted = selection.inverted();
        let before = self.doc.snapshot();
        crate::ops::clear_surface(&mut self.doc.active_layer_mut().surface, Some(&inverted));
        self.doc.set_selection(None);
        self.history
            .record_transition_labeled(before, self.doc.snapshot(), "Remove Background");
        self.dirty = true;
        self.gpu_dirty = true;
        self.thumbnails_dirty = true;
        self.clear_partial_upload();
        self.status = "Background removed.".to_owned();
        true
    }

    pub(crate) fn smart_select_copy_subject(&mut self) {
        self.commit_smart_select_session();
        self.copy_selection_to_clipboard();
    }

    pub(crate) fn smart_select_layer_mask(&mut self) {
        self.commit_smart_select_session();
        self.mask_from_selection();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::Rgba8;
    use vpaint_core::Tool;

    fn app_with_colored_rect() -> EditorApp {
        let mut app = EditorApp::test_new(vpaint_core::Document::new(32, 32));
        let surface = &mut app.doc.active_layer_mut().surface;
        for y in 4..12 {
            for x in 4..12 {
                surface.set(Point::new(x, y), Rgba8::opaque(220, 40, 80));
            }
        }
        app.doc.set_selection(None);
        app.select_tool(Tool::SmartSelect);
        app
    }

    #[test]
    fn smart_select_commit_cancel_and_stale_guard() {
        let mut app = app_with_colored_rect();
        app.smart_select_settings.edge_snap = false;
        app.smart_select_settings.clip_transparent = false;
        let initial_sel = Selection::rectangle(
            app.doc.width(),
            app.doc.height(),
            vpaint_core::Rect::new(0, 0, 4, 4),
        );
        app.doc.set_selection(Some(initial_sel.clone()));
        let history_before = app.history.undo_len();

        // Start a session manually with a fake in-flight generation.
        let s = app
            .ensure_smart_select_session(SelectionCombineMode::Replace)
            .unwrap();
        s.points.push(SamPromptPoint::fg(8, 8));
        s.session_gen = 42;
        s.in_flight = true;
        let layer_id = s.target_layer_id;
        let layer_rev = s.target_layer_rev;
        let doc_size = s.doc_size;
        let session_id = s.target_session_id;

        // Stale reply (wrong generation) must be ignored.
        let fake_mask = Selection::rectangle(
            app.doc.width(),
            app.doc.height(),
            vpaint_core::Rect::new(6, 6, 8, 8),
        );
        app.apply_smart_select_reply(SmartSelectWorkerReply {
            session_gen: 41,
            target_session_id: session_id,
            target_layer_id: layer_id,
            target_layer_rev: layer_rev,
            doc_size,
            outcome: Ok(SegmentResponse {
                selection: fake_mask.clone(),
                mask_count: 2,
                selected_index: 0,
                ious: vec![0.9, 0.7],
                used_worker: true,
                encode_ms: Some(10),
                decode_ms: 2,
            }),
        });
        assert_eq!(app.doc.selection(), Some(&initial_sel));

        // Matching reply updates live preview WITHOUT pushing an undo step.
        app.apply_smart_select_reply(SmartSelectWorkerReply {
            session_gen: 42,
            target_session_id: session_id,
            target_layer_id: layer_id,
            target_layer_rev: layer_rev,
            doc_size,
            outcome: Ok(SegmentResponse {
                selection: fake_mask.clone(),
                mask_count: 2,
                selected_index: 0,
                ious: vec![0.9, 0.7],
                used_worker: true,
                encode_ms: Some(10),
                decode_ms: 2,
            }),
        });
        assert_eq!(app.doc.selection(), Some(&fake_mask));
        assert_eq!(app.history.undo_len(), history_before);

        // Esc cancels and restores initial selection with zero history entries.
        assert!(app.cancel_smart_select_session());
        assert_eq!(app.doc.selection(), Some(&initial_sel));
        assert_eq!(app.history.undo_len(), history_before);

        // New session + commit records exactly one undo entry.
        let s2 = app
            .ensure_smart_select_session(SelectionCombineMode::Replace)
            .unwrap();
        s2.points.push(SamPromptPoint::fg(8, 8));
        s2.session_gen = 99;
        app.apply_smart_select_reply(SmartSelectWorkerReply {
            session_gen: 99,
            target_session_id: session_id,
            target_layer_id: layer_id,
            target_layer_rev: layer_rev,
            doc_size,
            outcome: Ok(SegmentResponse {
                selection: fake_mask.clone(),
                mask_count: 1,
                selected_index: 0,
                ious: vec![0.95],
                used_worker: false,
                encode_ms: None,
                decode_ms: 15,
            }),
        });
        assert!(app.commit_smart_select_session());
        assert_eq!(app.history.undo_len(), history_before + 1);
        assert_eq!(app.doc.selection(), Some(&fake_mask));
    }

    #[test]
    fn missing_mobilesam_falls_back_to_magic_wand() {
        let mut app = app_with_colored_rect();
        app.ai_install_cache.root = app.ai_store_root.clone();
        app.ai_install_cache.loaded = true;
        app.ai_install_cache.sam_triple = None;
        app.ai_install_cache.sam2_small_triple = None;
        app.smart_select_add_point(Point::new(8, 8), true, SelectionCombineMode::Replace);
        assert!(app.doc.selection().is_some(), "Magic Wand fallback should select rect");
        assert_eq!(
            app.smart_select_settings.fallback_notice,
            Some(SmartSelectFallbackNotice::MissingModel)
        );
        assert!(app.status.contains("Magic Wand fallback"));

        // Right-click (fg=false) in fallback mode subtracts instead of replacing.
        let full = Selection::rectangle(
            app.doc.width(),
            app.doc.height(),
            vpaint_core::Rect::new(0, 0, 16, 16),
        );
        app.doc.set_selection(Some(full));
        app.smart_select_add_point(Point::new(8, 8), false, SelectionCombineMode::Replace);
        let after = app.doc.selection().expect("remaining selection after subtract");
        assert_eq!(after.coverage(Point::new(8, 8)), 0, "colored rect should be subtracted");
        assert_eq!(after.coverage(Point::new(1, 1)), 255, "outer area should remain selected");
    }

    #[test]
    fn box_prompt_undo_pops_pair_and_sidecar_error_falls_back_cleanly() {
        let mut app = app_with_colored_rect();
        let s = app
            .ensure_smart_select_session(SelectionCombineMode::Replace)
            .unwrap();
        s.points.push(SamPromptPoint::box_tl(4, 4));
        s.points.push(SamPromptPoint::box_br(12, 12));
        app.smart_select_undo_point();
        assert!(
            app.smart_select_session
                .as_ref()
                .unwrap()
                .points
                .is_empty(),
            "undoing a box prompt must pop both box_br and box_tl"
        );

        // Box-only session encountering sidecar error falls back to Magic Wand at box center
        // and closes the preview session cleanly (no dangling markers or duplicate undo).
        let h0 = app.history.undo_len();
        let s2 = app
            .ensure_smart_select_session(SelectionCombineMode::Replace)
            .unwrap();
        s2.points.push(SamPromptPoint::box_tl(4, 4));
        s2.points.push(SamPromptPoint::box_br(12, 12));
        s2.session_gen = 7;
        let (sid, lid, rev, sz) = (
            s2.target_session_id,
            s2.target_layer_id,
            s2.target_layer_rev,
            s2.doc_size,
        );
        app.apply_smart_select_reply(SmartSelectWorkerReply {
            session_gen: 7,
            target_session_id: sid,
            target_layer_id: lid,
            target_layer_rev: rev,
            doc_size: sz,
            outcome: Err(InvokeError::ExitFailed {
                effect: "segment".to_owned(),
                exit_code: Some(1),
                status: "exit status: 1".to_owned(),
                stderr: "onnx runtime error".to_owned(),
            }),
        });
        assert!(app.smart_select_session.is_none(), "session must close on error fallback");
        assert!(app.doc.selection().is_some(), "box-center Magic Wand fallback must select rect");
        assert_eq!(app.history.undo_len(), h0 + 1);
        assert!(matches!(
            app.smart_select_settings.fallback_notice,
            Some(SmartSelectFallbackNotice::SidecarError(_))
        ));
    }

    #[test]
    fn causal_chain_cleanup_on_sub_mode_deselect_undo_and_layer_switch() {
        let mut app = app_with_colored_rect();
        // 1. Switching to RefineBrush commits/closes open session.
        let _ = app.ensure_smart_select_session(SelectionCombineMode::Replace);
        app.set_smart_select_sub_mode(SmartSelectSubMode::RefineBrush);
        assert!(app.smart_select_session.is_none());
        app.set_smart_select_sub_mode(SmartSelectSubMode::Prompt);

        // 2. Deselect cancels open session.
        let _ = app.ensure_smart_select_session(SelectionCombineMode::Replace);
        app.deselect();
        assert!(app.smart_select_session.is_none());

        // 3. Undo cancels open session.
        let _ = app.ensure_smart_select_session(SelectionCombineMode::Replace);
        app.undo();
        assert!(app.smart_select_session.is_none());

        // 4. Layer switch closes open session.
        app.add_layer();
        let _ = app.ensure_smart_select_session(SelectionCombineMode::Replace);
        app.set_active_path(&[0]);
        assert!(app.smart_select_session.is_none());
    }

    #[test]
    fn refine_brush_and_quick_actions_record_single_undo_steps() {
        let mut app = app_with_colored_rect();
        let h0 = app.history.undo_len();
        app.begin_refine_selection_brush(Point::new(8, 8), true);
        app.drag_refine_selection_brush(Point::new(10, 8), true);
        app.end_refine_selection_brush();
        assert!(app.doc.selection().is_some());
        assert_eq!(app.history.undo_len(), h0 + 1);

        // Cutout to new layer.
        let layers_before = app.doc.layers().len();
        let sel = Selection::rectangle(
            app.doc.width(),
            app.doc.height(),
            vpaint_core::Rect::new(4, 4, 8, 8),
        );
        app.doc.set_selection(Some(sel.clone()));
        assert!(app.smart_select_cutout_to_new_layer());
        assert_eq!(app.doc.layers().len(), layers_before + 1);
        assert_eq!(app.history.undo_len(), h0 + 2);

        // Remove background clears outside pixels.
        app.doc.active_layer_mut().surface.set(Point::new(0, 0), Rgba8::opaque(10, 20, 30));
        app.doc.set_selection(Some(sel));
        assert!(app.smart_select_remove_background());
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)).unwrap().a,
            0
        );
        assert_eq!(app.history.undo_len(), h0 + 3);
    }

    #[test]
    fn refine_brush_shared_across_selection_tools_and_respects_combine_modes() {
        let mut app = app_with_colored_rect();
        app.set_smart_select_sub_mode(SmartSelectSubMode::RefineBrush);

        // Active on all 5 selection tools.
        for tool in [
            Tool::RectSelect,
            Tool::EllipseSelect,
            Tool::LassoSelect,
            Tool::MagicWand,
            Tool::SmartSelect,
        ] {
            app.select_tool(tool);
            assert!(app.refine_brush_is_active(), "expected Refine Brush active on {tool:?}");
        }

        // Bracket keys resize refine_radius on MagicWand in RefineBrush mode.
        app.select_tool(Tool::MagicWand);
        let r0 = app.smart_select_settings.refine_radius;
        app.adjust_brush_radius(1.25);
        assert!(app.smart_select_settings.refine_radius > r0);

        // SelectionCombineMode & right-click resolution.
        app.smart_select_settings.refine_add = true;
        assert!(app.resolve_refine_brush_add(SelectionCombineMode::Replace, false));
        assert!(app.resolve_refine_brush_add(SelectionCombineMode::Add, false));
        assert!(!app.resolve_refine_brush_add(SelectionCombineMode::Subtract, false));
        assert!(!app.resolve_refine_brush_add(SelectionCombineMode::Add, true));
        app.smart_select_settings.refine_add = false;
        assert!(!app.resolve_refine_brush_add(SelectionCombineMode::Replace, false));
        assert!(app.resolve_refine_brush_add(SelectionCombineMode::Add, false));

        // Switching to a non-selection tool resets RefineBrush mode.
        app.select_tool(Tool::Brush);
        assert!(!app.refine_brush_is_active());
        app.select_tool(Tool::MagicWand);
        assert!(!app.refine_brush_is_active());

        // Explicit MagicWand prompt engine skips fallback warning banner.
        app.select_tool(Tool::SmartSelect);
        app.ai_install_cache.loaded = true;
        app.ai_install_cache.sam_triple = None;
        app.smart_select_settings.prompt_engine = SmartSelectPromptEngine::MagicWand;
        app.smart_select_add_point(Point::new(8, 8), true, SelectionCombineMode::Replace);
        assert!(app.doc.selection().is_some());
        assert_eq!(app.smart_select_settings.fallback_notice, None);
    }

    #[test]
    fn edge_snap_and_clip_transparent_live_preview_and_snap_action() {
        let mut app = app_with_colored_rect();
        // Make outside of (4..12, 4..12) transparent (Document::new starts opaque white).
        let surface = &mut app.doc.active_layer_mut().surface;
        surface.fill(Rgba8::TRANSPARENT);
        for y in 4..12 {
            for x in 4..12 {
                surface.set(Point::new(x, y), Rgba8::opaque(220, 40, 80));
            }
        }
        // Create a spilled raw mask covering x=2..14, y=2..14.
        let spilled = Selection::rectangle(
            app.doc.width(),
            app.doc.height(),
            vpaint_core::Rect::new(2, 2, 12, 12),
        );
        let s = app
            .ensure_smart_select_session(SelectionCombineMode::Replace)
            .unwrap();
        s.raw_mask = Some(spilled);
        app.refresh_smart_select_preview();
        let clipped = app.doc.selection().expect("refined preview");
        // Transparent pixel at (2, 2) must be clipped to 0 when clip_transparent=true.
        assert_eq!(clipped.coverage(Point::new(2, 2)), 0);
        assert!(clipped.coverage(Point::new(8, 8)) > 200);

        // Disabling both flags restores the raw spilled pixel live.
        app.smart_select_settings.edge_snap = false;
        app.smart_select_settings.clip_transparent = false;
        app.refresh_smart_select_preview();
        assert_eq!(app.doc.selection().unwrap().coverage(Point::new(2, 2)), 255);

        // One-click Edge Snap action clips & records a single Undo step.
        app.smart_select_settings.clip_transparent = true;
        app.commit_smart_select_session();
        let h0 = app.history.undo_len();
        assert!(app.snap_selection_edges_to_layer());
        assert_eq!(app.doc.selection().unwrap().coverage(Point::new(2, 2)), 0);
        assert_eq!(app.history.undo_len(), h0 + 1);
    }

    #[test]
    fn sam2_small_prompt_engine_and_granularity_settings() {
        let mut app = app_with_colored_rect();
        app.ai_install_cache.root = app.ai_store_root.clone();
        app.ai_install_cache.loaded = true;
        app.ai_install_cache.sam_triple = Some((
            PathBuf::from("/tmp/sidecar"),
            PathBuf::from("/tmp/mobilesam-enc.onnx"),
            PathBuf::from("/tmp/mobilesam-dec.onnx"),
        ));
        app.ai_install_cache.sam2_small_triple = Some((
            PathBuf::from("/tmp/sidecar"),
            PathBuf::from("/tmp/sam2-enc.onnx"),
            PathBuf::from("/tmp/sam2-dec.onnx"),
        ));

        app.smart_select_settings.prompt_engine = SmartSelectPromptEngine::Sam2Small;
        let (_, enc, _) = app.resolve_active_prompt_models().unwrap();
        assert_eq!(enc, PathBuf::from("/tmp/sam2-enc.onnx"));

        app.smart_select_settings.prompt_engine = SmartSelectPromptEngine::MobileSam;
        let (_, enc, _) = app.resolve_active_prompt_models().unwrap();
        assert_eq!(enc, PathBuf::from("/tmp/mobilesam-enc.onnx"));

        app.smart_select_settings.prompt_engine = SmartSelectPromptEngine::MagicWand;
        assert!(app.resolve_active_prompt_models().is_none());

        assert_eq!(app.smart_select_settings.granularity, SegmentGranularity::Auto);
        app.set_smart_select_granularity(SegmentGranularity::Small);
        assert_eq!(app.smart_select_settings.granularity, SegmentGranularity::Small);
        app.set_smart_select_granularity(SegmentGranularity::Large);
        assert_eq!(app.smart_select_settings.granularity, SegmentGranularity::Large);
    }

    #[test]
    fn selection_mode_causal_chains_preserve_and_live_refresh() {
        let mut app = app_with_colored_rect();
        app.smart_select_settings.edge_snap = false;
        app.smart_select_settings.clip_transparent = false;

        // Existing base selection A = left half (0..8, 0..16).
        let base_a = Selection::rectangle(
            app.doc.width(),
            app.doc.height(),
            vpaint_core::Rect::new(0, 0, 8, 16),
        );
        app.doc.set_selection(Some(base_a));

        // 1. Start Smart Select session in Add mode, then call ensure_smart_select_session
        //    again with Replace (simulating Shift released before a refinement click):
        //    combine_mode MUST remain Add so base_a is never clobbered.
        let raw_b = Selection::rectangle(
            app.doc.width(),
            app.doc.height(),
            vpaint_core::Rect::new(4, 0, 8, 16),
        );
        let s = app
            .ensure_smart_select_session(SelectionCombineMode::Add)
            .unwrap();
        s.raw_mask = Some(raw_b);
        let s2 = app
            .ensure_smart_select_session(SelectionCombineMode::Replace)
            .unwrap();
        assert_eq!(s2.combine_mode, SelectionCombineMode::Add);

        app.refresh_smart_select_preview();
        let sel_add = app.doc.selection().expect("add preview");
        assert_eq!(sel_add.coverage(Point::new(1, 8)), 255); // from base_a
        assert_eq!(sel_add.coverage(Point::new(10, 8)), 255); // from raw_b

        // 2. Explicitly switching Selection mode live-updates the open Smart Select preview.
        app.set_selection_mode(SelectionCombineMode::Subtract);
        let sel_sub = app.doc.selection().expect("subtract preview");
        assert_eq!(sel_sub.coverage(Point::new(1, 8)), 255); // in A only
        assert_eq!(sel_sub.coverage(Point::new(6, 8)), 0); // overlap carved out
        assert_eq!(sel_sub.coverage(Point::new(10, 8)), 0); // in B only

        app.set_selection_mode(SelectionCombineMode::Intersect);
        let sel_int = app.doc.selection().expect("intersect preview");
        assert_eq!(sel_int.coverage(Point::new(1, 8)), 0);
        assert_eq!(sel_int.coverage(Point::new(6, 8)), 255); // overlap only
        assert_eq!(sel_int.coverage(Point::new(10, 8)), 0);

        app.set_selection_mode(SelectionCombineMode::Xor);
        let sel_xor = app.doc.selection().expect("xor preview");
        assert_eq!(sel_xor.coverage(Point::new(1, 8)), 255);
        assert_eq!(sel_xor.coverage(Point::new(6, 8)), 0);
        assert_eq!(sel_xor.coverage(Point::new(10, 8)), 255);

        // 3. Explicit set_selection_mode also live-refreshes an active Magic Wand preview.
        app.cancel_smart_select_session();
        app.apply_magic_wand(Point::new(8, 8), SelectionCombineMode::Add);
        assert!(app.magic_wand_live.is_some());
        app.set_selection_mode(SelectionCombineMode::Subtract);
        assert_eq!(
            app.magic_wand_live.as_ref().unwrap().mode,
            SelectionCombineMode::Subtract
        );
        assert_eq!(app.doc.selection().unwrap().coverage(Point::new(6, 8)), 0);
    }
}
