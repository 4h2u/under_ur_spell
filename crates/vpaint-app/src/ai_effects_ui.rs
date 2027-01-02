//! AI Denoise, AI Sharpen, Object Eraser and Remove Background.
//!
//! Denoise and Sharpen are shader filters on the existing wgpu device, with a
//! CPU reference. They are not neural models. Erase and background removal
//! call an external sidecar runtime installed by the Model Installer dialog. Pack
//! downloads are explicit HTTPS installs with checksums. The sidecar argv,
//! temporary files and process handling live in `vpaint_ai::invoke`, shared
//! with `vpaint --headless`.

use std::path::Path;
use std::time::Duration;

use vpaint_core::{AiRestoreKind, AiUpscaleScope, Layer, Surface};

use crate::app::EditorApp;

#[derive(Clone, Debug, Default)]
pub(crate) struct AiInstallProgress {
    pub(crate) downloaded_bytes: u64,
    pub(crate) total_bytes: u64,
    pub(crate) pack_index: usize,
    pub(crate) pack_count: usize,
    pub(crate) current_pack: String,
    pub(crate) verifying: bool,
}

impl AiInstallProgress {
    pub(crate) fn fraction(&self) -> f32 {
        if self.total_bytes > 0 {
            (self.downloaded_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else if self.verifying {
            0.98
        } else {
            0.0
        }
    }

    pub(crate) fn percent(&self) -> u8 {
        (self.fraction() * 100.0).round().clamp(0.0, 100.0) as u8
    }

    pub(crate) fn format_bytes_progress(&self) -> String {
        if self.total_bytes > 0 {
            format!(
                "{} / {} ({}%)",
                format_size_mb(self.downloaded_bytes),
                format_size_mb(self.total_bytes),
                self.percent()
            )
        } else if self.downloaded_bytes > 0 {
            format_size_mb(self.downloaded_bytes)
        } else {
            "Starting…".to_owned()
        }
    }
}

pub(crate) fn format_size_mb(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub(crate) struct AiInstallJob {
    pub(crate) label: String,
    pub(crate) rx: std::sync::mpsc::Receiver<Result<String, String>>,
    pub(crate) cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(crate) progress: std::sync::Arc<std::sync::Mutex<AiInstallProgress>>,
    pub(crate) pending_select_model_id: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AiInstallCache {
    pub(crate) root: std::path::PathBuf,
    pub(crate) loaded: bool,
    pub(crate) installed: Vec<vpaint_core::ai_models::InstalledPack>,
    pub(crate) by_task: std::collections::HashMap<
        vpaint_core::ai_models::AiTask,
        Vec<(String, std::path::PathBuf, std::path::PathBuf)>,
    >,
    pub(crate) sam_triple: Option<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)>,
    pub(crate) sam2_small_triple:
        Option<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)>,
}

pub(crate) struct ModelPickerOutcome {
    pub(crate) selected_id: String,
    pub(crate) ready_model: Option<(String, std::path::PathBuf, std::path::PathBuf)>,
}

#[derive(Clone, Debug)]
pub(crate) struct AiToolState {
    pub(crate) strength: f32,
    pub(crate) scope: AiUpscaleScope,
    pub(crate) program: String,
    pub(crate) eraser_model: String,
    pub(crate) matte_model: String,
    pub(crate) colorize_model: String,
    pub(crate) reference_colorize_model: String,
    pub(crate) import_path: String,
    pub(crate) device: String,
}

impl Default for AiToolState {
    fn default() -> Self {
        Self {
            strength: 0.55,
            scope: AiUpscaleScope::ActiveLayer,
            program: String::new(),
            eraser_model: String::new(),
            matte_model: String::new(),
            colorize_model: String::new(),
            reference_colorize_model: String::new(),
            import_path: String::new(),
            device: "auto".to_owned(),
        }
    }
}

impl EditorApp {
    pub(crate) fn apply_ai_restore(&mut self, kind: AiRestoreKind) {
        if let Err(msg) = self.ensure_can_start_ai_job() {
            self.error = Some(msg.clone());
            self.status = msg;
            return;
        }
        let strength = crate::ai_effects_ui::sanitize(kind, self.ai_tool_state.strength);
        let scope = self.ai_tool_state.scope;
        if scope == AiUpscaleScope::ActiveLayer && self.active_is_group() {
            self.error = Some("AI restore needs a bitmap layer, not a group.".into());
            return;
        }
        let before = self.doc.snapshot();
        let mut working = self.doc.clone();
        let mut gpu_note = None;
        let selection = working.selection().cloned();
        let active = working.active_layer().id;
        let gpu = &mut self.gpu;
        let result = apply_to_layers(
            working.layers_mut(),
            scope,
            active,
            selection.as_ref(),
            &mut |surface| match gpu.apply_ai_restore(surface, kind, strength) {
                Some(Ok(out)) => Ok(out),
                Some(Err(message)) => {
                    gpu_note = Some(message);
                    Ok(vpaint_core::ai_restore(surface, kind, strength))
                }
                None => Ok(vpaint_core::ai_restore(surface, kind, strength)),
            },
        );
        match result {
            Ok(()) => {
                self.history.begin_transition_labeled(before, kind.label());
                self.doc = working;
                self.dirty = true;
                self.gpu_dirty = true;
                self.error = gpu_note
                    .as_ref()
                    .map(|message| format!("{message} (used CPU fallback)"));
                self.status = format!(
                    "{} applied.{}{}",
                    kind.label(),
                    if gpu_note.is_some() {
                        " CPU fallback."
                    } else {
                        ""
                    },
                    if self.gpu.is_gpu() && gpu_note.is_none() {
                        " GPU shader."
                    } else {
                        " CPU reference."
                    }
                );
                let _ = self.ai_jobs.record_inline(
                    kind.label(),
                    vpaint_core::JobPhase::Final,
                    Vec::new(),
                    Ok(()),
                );
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.status = err;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn apply_ai_sidecar(&mut self, effect: &str, model: &str) {
        let program = self.ai_tool_state.program.trim().to_owned();
        self.start_ai_sidecar_with_runtime(&program, effect, model);
        self.wait_for_ai_sidecar();
    }

    pub(crate) fn start_ai_sidecar_with_runtime(
        &mut self,
        program: &str,
        effect: &str,
        model: &str,
    ) {
        if effect == "inpaint" && self.doc.selection().is_none() {
            self.error = Some(
                "Object Eraser needs a selection. Select the object or area to erase first.".into(),
            );
            self.status = "Object Eraser: no selection.".to_owned();
            return;
        }
        if self.active_is_group() {
            self.error = Some(format!("{effect} needs a bitmap layer."));
            return;
        }
        let program = program.trim().to_owned();
        let model = model.to_owned();
        if let Err(err) = validate_sidecar(&program, &model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let label = match effect {
            "inpaint" => "Object Eraser",
            "matte" => "Remove Background",
            other => other,
        };
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_active_layer(self);
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        let effect_owned = effect.to_owned();

        self.spawn_ai_sidecar_job(label, target, 1, move |cancel, _progress| {
            let mut job = vpaint_ai::invoke::SidecarJob::new(
                &program,
                &effect_owned,
                &model,
                &device,
                &source,
                Duration::from_secs(120),
            );
            if effect_owned == "inpaint" {
                job.erase = selection.as_ref();
            }
            job.cancel = Some(cancel);
            let output = vpaint_ai::invoke::run_sidecar_job_detailed(&job)
                .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
            if output.width() != source.width() || output.height() != source.height() {
                return Err(crate::ai_sidecar_job::AiSidecarError::Failed(format!(
                    "{effect_owned} output size did not match the layer."
                )));
            }
            let Some(masked) =
                crate::effects::compose_masked_effect(&source, &output, selection.as_ref())
            else {
                return Err(crate::ai_sidecar_job::AiSidecarError::Failed(format!(
                    "{effect_owned} output size did not match the layer."
                )));
            };
            Ok(crate::ai_sidecar_job::AiSidecarResult::LayerEffect {
                history_label: effect_owned.clone(),
                surface: masked,
                new_layer_name: None,
                status_msg: format!("{effect_owned} applied via local sidecar. No download."),
            })
        });
    }

    pub(crate) fn ai_denoise_dialog(&mut self, ctx: &egui::Context) {
        self.restore_dialog(ctx, AiRestoreKind::Denoise, "AI Denoise");
    }

    pub(crate) fn ai_sharpen_dialog(&mut self, ctx: &egui::Context) {
        self.restore_dialog(ctx, AiRestoreKind::Sharpen, "AI Sharpen");
    }

    fn restore_dialog(&mut self, ctx: &egui::Context, kind: AiRestoreKind, title: &str) {
        let id = match kind {
            AiRestoreKind::Denoise => "vpaint_ai_denoise_dialog",
            AiRestoreKind::Sharpen => "vpaint_ai_sharpen_dialog",
        };
        let mut reset = false;
        let (apply, close) = crate::effects::effect_dialog_frame(ctx, title, id, |ui| {
            self.effect_layer_caption(ui);
            ui.separator();
            ui.label(vpaint_core::AI_RESTORE_ATTRIBUTION);
            crate::theme::note_slider(ui.ctx());
            ui.add(
                egui::Slider::new(
                    &mut self.ai_tool_state.strength,
                    0.0..=match kind {
                        AiRestoreKind::Denoise => 1.0,
                        AiRestoreKind::Sharpen => 1.5,
                    },
                )
                .text("Strength"),
            );
            ui.horizontal(|ui| {
                ui.label("Apply to:");
                crate::theme::selectable_value(
                    ui,
                    &mut self.ai_tool_state.scope,
                    AiUpscaleScope::ActiveLayer,
                    "Active layer",
                );
                crate::theme::selectable_value(
                    ui,
                    &mut self.ai_tool_state.scope,
                    AiUpscaleScope::Document,
                    "Document",
                );
            });
            ui.label("Shader on the existing GPU. Not a neural model. Alpha is kept.");
            match crate::effects::effect_dialog_buttons(ui) {
                crate::effects::EffectDialogClick::Reset => {
                    reset = true;
                    (false, false)
                }
                crate::effects::EffectDialogClick::Apply => (true, false),
                crate::effects::EffectDialogClick::Cancel => (false, true),
                crate::effects::EffectDialogClick::None => (false, false),
            }
        });
        if reset {
            let defaults = AiToolState::default();
            self.ai_tool_state.strength = defaults.strength;
            self.ai_tool_state.scope = defaults.scope;
        }
        if apply {
            self.show_ai_denoise_dialog = false;
            self.show_ai_sharpen_dialog = false;
            self.apply_ai_restore(kind);
        } else if close {
            self.show_ai_denoise_dialog = false;
            self.show_ai_sharpen_dialog = false;
        }
    }

    fn ensure_ai_install_cache(&mut self) {
        if self.ai_install_cache.loaded && self.ai_install_cache.root == self.ai_store_root {
            return;
        }
        let installed =
            vpaint_core::ai_models::list_installed(&self.ai_store_root).unwrap_or_default();
        let sam_triple = vpaint_core::ai_models::resolve_sam_triple_in_installed(
            &self.ai_store_root,
            &installed,
        );
        let sam2_small_triple = vpaint_core::ai_models::resolve_sam2_small_triple_in_installed(
            &self.ai_store_root,
            &installed,
        );
        self.ai_install_cache.root = self.ai_store_root.clone();
        self.ai_install_cache.installed = installed;
        self.ai_install_cache.by_task.clear();
        self.ai_install_cache.sam_triple = sam_triple;
        self.ai_install_cache.sam2_small_triple = sam2_small_triple;
        self.ai_install_cache.loaded = true;
    }

    pub(crate) fn invalidate_ai_install_cache(&mut self) {
        self.ai_install_cache.loaded = false;
        self.ai_install_cache.by_task.clear();
    }

    pub(crate) fn cached_installed_models_for_task(
        &mut self,
        task: vpaint_core::ai_models::AiTask,
    ) -> Vec<(String, std::path::PathBuf, std::path::PathBuf)> {
        self.ensure_ai_install_cache();
        if let Some(cached) = self.ai_install_cache.by_task.get(&task) {
            return cached.clone();
        }
        let resolved = vpaint_core::ai_models::resolve_installed_models_for_task_in_installed(
            &self.ai_store_root,
            &self.ai_install_cache.installed,
            task,
        );
        self.ai_install_cache.by_task.insert(task, resolved.clone());
        resolved
    }

    pub(crate) fn cached_sam_triple(
        &mut self,
    ) -> Option<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)> {
        self.ensure_ai_install_cache();
        self.ai_install_cache.sam_triple.clone()
    }

    pub(crate) fn cached_sam2_small_triple(
        &mut self,
    ) -> Option<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)> {
        self.ensure_ai_install_cache();
        self.ai_install_cache.sam2_small_triple.clone()
    }

    pub(crate) fn cached_outdated_runtime(&mut self, runtime_id: &str) -> Option<(String, String)> {
        self.ensure_ai_install_cache();
        vpaint_core::ai_models::outdated_runtime_in_installed(
            &self.ai_install_cache.installed,
            runtime_id,
        )
    }

    pub(crate) fn sync_sidecar_model_selection(
        &mut self,
        task: vpaint_core::ai_models::AiTask,
    ) -> Vec<(String, std::path::PathBuf, std::path::PathBuf)> {
        let installed_models = self.cached_installed_models_for_task(task);
        let slot = match task {
            vpaint_core::ai_models::AiTask::Inpaint => &mut self.ai_tool_state.eraser_model,
            vpaint_core::ai_models::AiTask::Matte => &mut self.ai_tool_state.matte_model,
            _ => return installed_models,
        };
        if installed_models.is_empty() {
            slot.clear();
        } else {
            let selected = slot.trim().to_owned();
            if let Some((_, runtime, model)) = installed_models
                .iter()
                .find(|(id, _, model)| model.display().to_string() == selected || id == &selected)
            {
                self.ai_tool_state.program = runtime.display().to_string();
                *slot = model.display().to_string();
            } else {
                let (_, runtime, model) = &installed_models[0];
                self.ai_tool_state.program = runtime.display().to_string();
                *slot = model.display().to_string();
            }
        }
        installed_models
    }

    pub(crate) fn ai_install_progress_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(job) = &self.ai_install_job {
            let snap = job.progress.lock().map(|g| g.clone()).unwrap_or_default();
            let fraction = snap.fraction();
            let status_text = if snap.verifying {
                format!("Verifying {}…", job.label)
            } else {
                format!(
                    "Downloading {} · {}",
                    job.label,
                    snap.format_bytes_progress()
                )
            };
            ui.group(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(status_text);
                        if crate::theme::button(ui, "Cancel").clicked() {
                            job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    });
                    crate::theme::thin_progress_bar(ui, fraction, 220.0, 4.0);
                });
            });
        } else if let Some(notice) = &self.ai_install_notice {
            ui.label(egui::RichText::new(notice).small());
        }
    }

    /// Shows a yellow warning + 1-click update button if `runtime_id` is installed
    /// with an older version than the registry. Returns `true` when outdated.
    pub(crate) fn ai_runtime_outdated_ui(&mut self, ui: &mut egui::Ui, runtime_id: &str) -> bool {
        let Some((installed_ver, required_ver)) = self.cached_outdated_runtime(runtime_id) else {
            return false;
        };
        let registry = load_ai_registry();
        let runtime_pack = registry.into_iter().find(|pack| {
            pack.id == runtime_id && pack.kind == vpaint_core::ai_models::PackKind::Runtime
        });
        ui.group(|ui| {
            ui.colored_label(
                egui::Color32::from_rgb(220, 165, 45),
                format!("Runtime update required: {runtime_id} {installed_ver} → {required_ver}"),
            );
            let busy = self.ai_install_job.is_some();
            if let Some(pack) = runtime_pack {
                let can_update = !busy && pack.https_url.is_some();
                if ui
                    .add_enabled(
                        can_update,
                        crate::theme::CornerButton::new("Update runtime & accept license"),
                    )
                    .clicked()
                {
                    self.ai_license_accepted = true;
                    self.start_ai_install(format!("{runtime_id} {required_ver}"), vec![pack]);
                }
            }
        });
        true
    }

    /// Reusable human-friendly AI Model Picker used across all sidecar effect dialogs.
    pub(crate) fn ai_model_picker_ui(
        &mut self,
        ui: &mut egui::Ui,
        task: vpaint_core::ai_models::AiTask,
        effect_title: &str,
        current_selected: &str,
    ) -> ModelPickerOutcome {
        let installed = self.cached_installed_models_for_task(task);
        let registry = load_ai_registry();
        let task_models: Vec<&vpaint_core::ai_models::PackManifest> = registry
            .iter()
            .filter(|pack| {
                pack.kind == vpaint_core::ai_models::PackKind::Model && pack.task == Some(task)
            })
            .collect();

        let auto_select = self
            .last_installed_model_id
            .as_deref()
            .filter(|pending| installed.iter().any(|(id, _, _)| id == pending))
            .map(str::to_owned);
        if auto_select.is_some() {
            self.last_installed_model_id = None;
        }
        let mut selected_id = if installed.is_empty() {
            String::new()
        } else if let Some(id) = auto_select {
            id
        } else if let Some((id, _, _)) = installed.iter().find(|(id, _, path)| {
            id == current_selected || path.display().to_string() == current_selected
        }) {
            id.clone()
        } else {
            installed[0].0.clone()
        };

        let mut ready_model = None;

        if !installed.is_empty() {
            if installed.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Model:");
                    for (model_id, _, _) in &installed {
                        let manifest = registry.iter().find(|pack| pack.id == model_id.as_str());
                        let label = manifest
                            .map(|pack| pack.display_name())
                            .unwrap_or(model_id.as_str());
                        let response = crate::theme::selectable_value(
                            ui,
                            &mut selected_id,
                            model_id.clone(),
                            label,
                        );
                        if let Some(pack) = manifest {
                            let specs = pack.storage_and_memory_label();
                            if !specs.is_empty() {
                                response.on_hover_text(specs);
                            }
                        }
                    }
                });
            }
            if let Some((sel_id, sel_runtime, sel_path)) = installed
                .iter()
                .find(|(id, _, _)| id == &selected_id)
                .cloned()
            {
                let manifest = registry.iter().find(|pack| pack.id == sel_id.as_str());
                let display_name = manifest
                    .map(|pack| pack.display_name())
                    .unwrap_or(sel_id.as_str());
                let summary = manifest.map(|pack| pack.short_summary()).unwrap_or("");
                let specs = manifest
                    .map(|pack| pack.storage_and_memory_label())
                    .unwrap_or_default();
                if specs.is_empty() {
                    ui.label(egui::RichText::new(format!("Active model: {display_name}")).strong());
                } else {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!("Active model: {display_name}")).strong(),
                        );
                        ui.weak(format!("({specs})"));
                    });
                }
                if !summary.is_empty() {
                    ui.label(egui::RichText::new(summary).small());
                }
                let runtime_outdated = manifest
                    .and_then(|pack| pack.runtime_id)
                    .is_some_and(|rt_id| self.ai_runtime_outdated_ui(ui, rt_id));
                egui::CollapsingHeader::new("Details")
                    .id_salt(("vpaint_ai_model_details", task.as_str()))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label(format!("Model ID: {sel_id}"));
                        if !specs.is_empty() {
                            ui.label(format!("Storage & memory: {specs}"));
                        }
                        ui.label(format!("Runtime: {}", sel_runtime.display()));
                        ui.label(format!("Model: {}", sel_path.display()));
                    });
                if !runtime_outdated {
                    ready_model = Some((sel_id, sel_runtime, sel_path));
                }
            }
        } else {
            ui.colored_label(
                egui::Color32::from_rgb(200, 140, 40),
                format!("No {effect_title} model installed yet."),
            );
            self.ai_recommended_install_ui(ui, task, effect_title);
        }

        // List not-yet-installed alternative models for this same effect.
        let uninstalled: Vec<&vpaint_core::ai_models::PackManifest> = task_models
            .iter()
            .copied()
            .filter(|pack| !installed.iter().any(|(id, _, _)| id == pack.id))
            .collect();
        if !uninstalled.is_empty() {
            let busy = self.ai_install_job.is_some();
            let mut to_install: Option<(String, Vec<vpaint_core::ai_models::PackManifest>)> = None;
            ui.group(|ui| {
                ui.label(
                    egui::RichText::new(if installed.is_empty() {
                        "Available models:"
                    } else {
                        "More models for this effect:"
                    })
                    .strong()
                    .small(),
                );
                for pack in &uninstalled {
                    let runtime_id = pack.runtime_id;
                    let runtime_needed = runtime_id.is_some_and(|rt_id| {
                        let installed_rt = self
                            .ai_install_cache
                            .installed
                            .iter()
                            .any(|item| item.id == rt_id);
                        let outdated_rt = vpaint_core::ai_models::outdated_runtime_in_installed(
                            &self.ai_install_cache.installed,
                            rt_id,
                        )
                        .is_some();
                        let bundled = vpaint_core::ai_models::bundled_sidecar_satisfies(rt_id);
                        (!installed_rt && !bundled) || outdated_rt
                    });
                    let runtime_pack = runtime_id.and_then(|rt_id| {
                        registry.iter().find(|p| {
                            p.id == rt_id && p.kind == vpaint_core::ai_models::PackKind::Runtime
                        })
                    });
                    let can_install = !busy
                        && pack.https_url.is_some()
                        && (!runtime_needed
                            || runtime_pack.is_some_and(|rt| rt.https_url.is_some()));
                    let specs = pack.storage_and_memory_label();
                    let download_bytes = pack.size
                        + if runtime_needed {
                            runtime_pack.map_or(0, |rt| rt.size)
                        } else {
                            0
                        };
                    let install_btn = if download_bytes > 0 {
                        let dl = vpaint_core::ai_models::format_size_bytes(download_bytes);
                        if runtime_needed && runtime_pack.is_some_and(|rt| rt.size > 0) {
                            format!("Install ({dl} incl. runtime)")
                        } else {
                            format!("Install ({dl})")
                        }
                    } else {
                        "Install".to_owned()
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(pack.display_name()).strong());
                        if !specs.is_empty() {
                            ui.weak(format!("({specs})"));
                        }
                        if ui
                            .add_enabled(can_install, crate::theme::CornerButton::new(install_btn))
                            .on_hover_text(format!(
                                "Install {} (accepts {} license)",
                                pack.display_name(),
                                pack.license.label()
                            ))
                            .clicked()
                        {
                            let mut files = Vec::new();
                            if runtime_needed && let Some(rt) = runtime_pack {
                                files.push(rt.clone());
                            }
                            files.push((*pack).clone());
                            to_install = Some((pack.display_name().to_owned(), files));
                        }
                    });
                    ui.label(egui::RichText::new(pack.short_summary()).small());
                }
                ui.label(egui::RichText::new("Clicking Install accepts the pack license.").small());
            });
            if let Some((label, files)) = to_install {
                self.ai_license_accepted = true;
                self.start_ai_install(label, files);
            }
        }

        self.ai_install_progress_ui(ui);

        ModelPickerOutcome {
            selected_id,
            ready_model,
        }
    }

    pub(crate) fn ai_eraser_dialog(&mut self, ctx: &egui::Context) {
        self.sync_sidecar_model_selection(vpaint_core::ai_models::AiTask::Inpaint);
        self.sidecar_dialog(
            ctx,
            "Object Eraser",
            "inpaint",
            "Object Eraser uses the Model Installer sidecar runtime + MI-GAN or LaMa model. Auto picks GPU/Vulkan when available; CPU is the fallback. Nothing is entered manually.",
            true,
        );
    }

    pub(crate) fn ai_matte_dialog(&mut self, ctx: &egui::Context) {
        self.sync_sidecar_model_selection(vpaint_core::ai_models::AiTask::Matte);
        self.sidecar_dialog(
            ctx,
            "Remove Background",
            "matte",
            "Remove Background uses the Model Installer sidecar runtime + U²-Net, ISNet-anime, or BiRefNet Lite model. Auto picks GPU/Vulkan when available; CPU is the fallback. Nothing is entered manually.",
            false,
        );
    }

    fn sidecar_dialog(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        effect: &'static str,
        note: &str,
        eraser: bool,
    ) {
        let id = if eraser {
            "vpaint_ai_eraser_dialog"
        } else {
            "vpaint_ai_matte_dialog"
        };
        let task = if eraser {
            vpaint_core::ai_models::AiTask::Inpaint
        } else {
            vpaint_core::ai_models::AiTask::Matte
        };
        let mut open_models = false;
        let mut resolved_ready: Option<(std::path::PathBuf, std::path::PathBuf)> = None;
        let (apply, close) = crate::effects::effect_dialog_frame(ctx, title, id, |ui| {
            if eraser {
                ui.label(format!(
                    "Target: active layer {} of {}",
                    self.doc.active_index() + 1,
                    self.doc.layers().len()
                ));
                if self.doc.selection().is_some() {
                    ui.label("Selection active: the selected area is erased.");
                } else {
                    ui.colored_label(
                        egui::Color32::from_rgb(220, 150, 50),
                        "No selection: select the object/area you want to erase first.",
                    );
                }
            } else {
                self.effect_layer_caption(ui);
            }
            ui.separator();
            ui.label(note);
            let current_selected = if eraser {
                self.ai_tool_state.eraser_model.trim().to_owned()
            } else {
                self.ai_tool_state.matte_model.trim().to_owned()
            };
            let picker = self.ai_model_picker_ui(ui, task, title, &current_selected);
            if let Some((_, runtime, model)) = &picker.ready_model {
                let runtime_str = runtime.display().to_string();
                let model_str = model.display().to_string();
                self.ai_tool_state.program = runtime_str;
                if eraser {
                    self.ai_tool_state.eraser_model = model_str;
                } else {
                    self.ai_tool_state.matte_model = model_str;
                }
                resolved_ready = Some((runtime.clone(), model.clone()));
            } else if picker.selected_id.is_empty() {
                if eraser {
                    self.ai_tool_state.eraser_model.clear();
                } else {
                    self.ai_tool_state.matte_model.clear();
                }
            }
            let busy = self.is_ai_job_running();
            let ready =
                resolved_ready.is_some() && (!eraser || self.doc.selection().is_some()) && !busy;
            ui.horizontal(|ui| {
                ui.label("Device:");
                crate::theme::selectable_value(
                    ui,
                    &mut self.ai_tool_state.device,
                    "auto".to_owned(),
                    "Auto",
                );
                crate::theme::selectable_value(
                    ui,
                    &mut self.ai_tool_state.device,
                    "gpu".to_owned(),
                    "GPU (Vulkan)",
                );
                crate::theme::selectable_value(
                    ui,
                    &mut self.ai_tool_state.device,
                    "cpu".to_owned(),
                    "CPU",
                );
            });
            ui.label(
                "Runs in the background via the local sidecar process (non-blocking). Device Auto prefers GPU when available.",
            );
            let mut cancel_running = false;
            if let Some(lock) = self.active_ai_job_lock() {
                ui.horizontal(|ui| {
                    ui.colored_label(
                        egui::Color32::from_rgb(220, 170, 70),
                        match &lock {
                            crate::edit_lock::EditLock::AiSidecarJob { label, .. }
                            | crate::edit_lock::EditLock::AiColorizeJob { label, .. } => {
                                format!("Running: {label}…")
                            }
                            _ => "An AI job is currently running…".to_owned(),
                        },
                    );
                    if crate::theme::button(ui, "Cancel job").clicked() {
                        cancel_running = true;
                    }
                });
            }
            if cancel_running {
                self.cancel_active_ai_job();
            }
            if ui
                .add_enabled(ready, crate::theme::CornerButton::new("Apply"))
                .clicked()
            {
                return (true, false);
            }
            ui.horizontal(|ui| {
                if crate::theme::button(ui, "Model Installer…").clicked() {
                    open_models = true;
                }
                if crate::theme::button(ui, "Cancel").clicked() {
                    return (false, true);
                }
                (false, false)
            })
            .inner
        });
        if open_models {
            self.show_ai_eraser_dialog = false;
            self.show_ai_matte_dialog = false;
            self.open_ai_models_dialog_for(Some(task));
        } else if apply {
            self.show_ai_eraser_dialog = false;
            self.show_ai_matte_dialog = false;
            if let Some((runtime, model)) = resolved_ready {
                self.start_ai_sidecar_with_runtime(
                    &runtime.display().to_string(),
                    effect,
                    &model.display().to_string(),
                );
            }
        } else if close {
            self.show_ai_eraser_dialog = false;
            self.show_ai_matte_dialog = false;
        }
    }

    /// One-click install of the recommended runtime + model(s) for an AI effect.
    /// The click is the explicit license acceptance for the listed packs.
    pub(crate) fn ai_recommended_install_ui(
        &mut self,
        ui: &mut egui::Ui,
        task: vpaint_core::ai_models::AiTask,
        title: &str,
    ) {
        let packs = vpaint_core::ai_models::recommended_packs(task);
        if packs.is_empty() {
            return;
        }
        let mut licenses: Vec<&str> = packs.iter().map(|pack| pack.license.label()).collect();
        licenses.sort_unstable();
        licenses.dedup();
        let runtimes = packs
            .iter()
            .filter(|p| p.kind == vpaint_core::ai_models::PackKind::Runtime)
            .count();
        let models = packs
            .iter()
            .filter(|p| p.kind == vpaint_core::ai_models::PackKind::Model)
            .count();
        let pack_refs: Vec<&vpaint_core::ai_models::PackManifest> = packs.iter().collect();
        let specs = vpaint_core::ai_models::combined_storage_and_memory_label(&pack_refs);
        let total_bytes: u64 = packs.iter().map(|p| p.size).sum();
        let button_label = if total_bytes > 0 {
            format!(
                "Install recommended model ({}) & accept license",
                vpaint_core::ai_models::format_size_bytes(total_bytes)
            )
        } else {
            "Install recommended model & accept license".to_owned()
        };
        ui.group(|ui| {
            ui.label(format!(
                "Recommended: {title} ({runtimes} runtime, {models} model pack{}).",
                if models == 1 { "" } else { "s" }
            ));
            if !specs.is_empty() {
                ui.weak(format!("Storage & memory: {specs}"));
            }
            ui.label(format!(
                "By clicking Install, you accept the pack licenses: {}.",
                licenses.join(", ")
            ));
            let busy = self.ai_install_job.is_some();
            if ui
                .add_enabled(!busy, crate::theme::CornerButton::new(button_label))
                .clicked()
            {
                self.ai_license_accepted = true;
                self.start_ai_install(format!("Recommended {title} runtime + model"), packs);
            }
        });
    }

    pub(crate) fn start_ai_install(
        &mut self,
        label: String,
        packs: Vec<vpaint_core::ai_models::PackManifest>,
    ) {
        let license_accepted = self.ai_license_accepted;
        self.start_ai_install_inner(label, packs, license_accepted);
    }

    fn start_ai_install_inner(
        &mut self,
        label: String,
        packs: Vec<vpaint_core::ai_models::PackManifest>,
        license_accepted: bool,
    ) {
        if self.ai_install_job.is_some() {
            self.status =
                "A Model Installer install is already running in the background.".to_owned();
            return;
        }
        let root = self.ai_store_root.clone();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let total_bytes: u64 = packs.iter().map(|p| p.size).sum();
        let pack_count = packs.len();
        let initial_pack = packs.first().map(|p| p.id.to_owned()).unwrap_or_default();
        let pending_select_model_id = packs
            .iter()
            .rev()
            .find(|p| {
                p.kind == vpaint_core::ai_models::PackKind::Model && p.id != "mobilesam-decoder"
            })
            .map(|p| p.id.to_owned());
        let progress = std::sync::Arc::new(std::sync::Mutex::new(AiInstallProgress {
            downloaded_bytes: 0,
            total_bytes,
            pack_index: usize::from(pack_count > 0),
            pack_count,
            current_pack: initial_pack,
            verifying: false,
        }));
        let worker_progress = progress.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut last = String::new();
            let mut result = Ok(());
            let mut completed_bytes = 0u64;
            for (idx, pack) in packs.into_iter().enumerate() {
                if worker_cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    result = Err("Install cancelled. No files were committed.".to_owned());
                    break;
                }
                if let Ok(mut guard) = worker_progress.lock() {
                    guard.pack_index = idx + 1;
                    guard.current_pack = pack.id.to_owned();
                    guard.verifying = false;
                }
                match install_remote_pack(
                    &root,
                    &pack,
                    license_accepted,
                    &worker_cancel,
                    completed_bytes,
                    &worker_progress,
                ) {
                    Ok((item, bytes_downloaded)) => {
                        completed_bytes =
                            completed_bytes.saturating_add(pack.size.max(bytes_downloaded));
                        if let Ok(mut guard) = worker_progress.lock() {
                            guard.downloaded_bytes = completed_bytes;
                            if guard.total_bytes > 0 && guard.total_bytes < completed_bytes {
                                guard.total_bytes = completed_bytes;
                            }
                            guard.verifying = false;
                        }
                        last = format!("{} at {}", pack.id, item.path.display());
                    }
                    Err(err) => {
                        result = Err(err);
                        break;
                    }
                }
            }
            let _ = tx.send(result.map(|()| last));
        });
        self.ai_install_job = Some(AiInstallJob {
            label,
            rx,
            cancel,
            progress,
            pending_select_model_id,
        });
        self.ai_install_notice = None;
        self.status = "Model Installer download started in the background.".to_owned();
    }

    pub(crate) fn poll_ai_install(&mut self, ctx: &egui::Context) {
        let Some(job) = self.ai_install_job.as_ref() else {
            return;
        };
        match job.rx.try_recv() {
            Ok(result) => {
                let label = job.label.clone();
                let pending_model_id = job.pending_select_model_id.clone();
                self.ai_install_job = None;
                match result {
                    Ok(last) => {
                        if pending_model_id.is_some() {
                            self.last_installed_model_id = pending_model_id;
                        }
                        self.refresh_ai_installs();
                        self.ai_install_notice =
                            Some(format!("Model Installer installed: {label} ({last})."));
                        self.error = None;
                        self.status = "Model Installer installed in the background.".to_owned();
                    }
                    Err(err) if err.to_ascii_lowercase().contains("cancelled") => {
                        self.refresh_ai_installs();
                        self.ai_install_notice = Some(
                            "Model Installer download cancelled — no files were installed. Click Install again to retry."
                                .to_owned(),
                        );
                        self.error = None;
                        self.status = "Model Installer download cancelled.".to_owned();
                    }
                    Err(err) => {
                        self.refresh_ai_installs();
                        self.ai_install_notice =
                            Some(format!("Model Installer install failed: {err}"));
                        self.error = Some(err);
                    }
                }
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(150));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                let label = job.label.clone();
                self.ai_install_job = None;
                self.refresh_ai_installs();
                self.ai_install_notice = Some(format!(
                    "Model Installer install worker ended unexpectedly: {label}"
                ));
                ctx.request_repaint();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ai_models_card(
        &mut self,
        ui: &mut egui::Ui,
        root: &Path,
        installed: &[vpaint_core::ai_models::PackReport],
        packs: &[vpaint_core::ai_models::PackManifest],
        title: &str,
        runtime_id: &str,
        model_id: &str,
        note: &str,
        message: &mut String,
        changed: &mut bool,
    ) {
        let Some(runtime_pack) = packs.iter().find(|pack| pack.id == runtime_id) else {
            return;
        };
        let Some(model_pack) = packs.iter().find(|pack| pack.id == model_id) else {
            return;
        };
        let runtime_item = installed.iter().find(|item| item.id == runtime_id);
        let model_item = installed.iter().find(|item| item.id == model_id);
        let verified = |item: Option<&vpaint_core::ai_models::PackReport>| {
            item.is_some_and(|item| item.state == vpaint_core::ai_models::InstallState::Verified)
        };
        let bundled_runtime = if vpaint_core::ai_models::bundled_sidecar_satisfies(runtime_id) {
            vpaint_core::ai_models::bundled_sidecar_path()
        } else {
            None
        };
        let runtime_ready = verified(runtime_item) || bundled_runtime.is_some();
        let ready = runtime_ready && verified(model_item);
        let busy = self.ai_install_job.is_some();
        let model_specs = model_pack.storage_and_memory_label();
        let runtime_size_note = if !runtime_ready && runtime_pack.size > 0 {
            format!(
                " (+ {} runtime)",
                vpaint_core::ai_models::format_size_bytes(runtime_pack.size)
            )
        } else {
            String::new()
        };
        ui.group(|ui| {
            ui.set_min_width(400.0);
            ui.label(egui::RichText::new(title).strong());
            ui.label(note);
            if !model_specs.is_empty() {
                ui.weak(format!("Storage & memory: {model_specs}{runtime_size_note}"));
            }
            if ready {
                ui.colored_label(egui::Color32::from_rgb(110, 190, 130), "Installed");
                if let Some(item) = model_item {
                    ui.label(format!("Model: {}", item.path.display()));
                    ui.label(format!(
                        "Source: {}",
                        if item.source.is_empty() {
                            "unknown source"
                        } else {
                            &item.source
                        }
                    ));
                }
                if let Some(item) = runtime_item {
                    ui.label(format!("Runtime: {}", item.path.display()));
                } else if let Some(path) = bundled_runtime.as_ref() {
                    ui.label(format!("Runtime: {} (bundled)", path.display()));
                }
                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "Verify").clicked() {
                        *message = match vpaint_core::ai_models::verify(root, model_id) {
                            Ok(_) => format!("{model_id}: checksum matches."),
                            Err(err) => err.to_string(),
                        };
                    }
                    if crate::theme::button(ui, "Remove").clicked() {
                        *message = match vpaint_core::ai_models::uninstall(root, model_id) {
                            Ok(()) => {
                                *changed = true;
                                format!("{model_id} removed.")
                            }
                            Err(err) => err.to_string(),
                        };
                    }
                });
            } else {
                let is_outdated = |item: Option<&vpaint_core::ai_models::PackReport>| {
                    item.is_some_and(|item| {
                        item.state == vpaint_core::ai_models::InstallState::Outdated
                    })
                };
                let is_broken = |item: Option<&vpaint_core::ai_models::PackReport>| {
                    item.is_some_and(|item| {
                        matches!(
                            item.state,
                            vpaint_core::ai_models::InstallState::Corrupt
                                | vpaint_core::ai_models::InstallState::Missing
                        )
                    })
                };
                let only_outdated = !is_broken(runtime_item)
                    && !is_broken(model_item)
                    && ((is_outdated(runtime_item)
                        && (verified(model_item) || is_outdated(model_item)))
                        || (runtime_ready && is_outdated(model_item)));
                let (status_text, button_label) = if runtime_item.is_none() && model_item.is_none()
                {
                    ("Not installed".to_owned(), format!("Install {title}"))
                } else if only_outdated {
                    let msg = match (
                        is_outdated(runtime_item).then(|| runtime_item.unwrap()),
                        is_outdated(model_item).then(|| model_item.unwrap()),
                    ) {
                        (Some(rt), Some(md)) => format!(
                            "Update available (runtime {} → {}, model {} → {})",
                            rt.version, runtime_pack.version, md.version, model_pack.version
                        ),
                        (Some(rt), None) => {
                            format!("Update available ({} → {})", rt.version, runtime_pack.version)
                        }
                        (None, Some(md)) => {
                            format!("Update available ({} → {})", md.version, model_pack.version)
                        }
                        (None, None) => "Update available".to_owned(),
                    };
                    (msg, format!("Update {title}"))
                } else {
                    (
                        "Incomplete or corrupt — install to repair".to_owned(),
                        format!("Install {title}"),
                    )
                };
                ui.colored_label(egui::Color32::from_rgb(200, 140, 40), status_text);
                let need_runtime = !runtime_ready;
                let runtime_available = !need_runtime || runtime_pack.https_url.is_some();
                let mut files = Vec::new();
                if need_runtime {
                    files.push(runtime_pack.clone());
                }
                if !verified(model_item) {
                    files.push(model_pack.clone());
                }
                let can_install =
                    !busy && self.ai_license_accepted && runtime_available && !files.is_empty();
                if ui
                    .add_enabled(can_install, crate::theme::CornerButton::new(button_label))
                    .clicked()
                {
                    self.start_ai_install(title.to_owned(), files);
                    *message = "Download started in the background. You can close this dialog; you will be notified when it is finished.".to_owned();
                }
                if !runtime_available {
                    ui.label(runtime_pack.note);
                } else if !self.ai_license_accepted {
                    ui.label("Accept the license above, then install.");
                }
                if busy {
                    ui.label("Another download is running in the background.");
                }
                if need_runtime {
                    if let Some(url) = runtime_pack.https_url.as_deref() {
                        ui.label(format!("Runtime source: {url}"));
                    }
                } else if let Some(path) = bundled_runtime.as_ref() {
                    ui.label(format!("Runtime: {} (bundled)", path.display()));
                }
                if let Some(url) = model_pack.https_url.as_deref() {
                    ui.label(format!("Model source: {url}"));
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn ai_models_pair_card(
        &mut self,
        ui: &mut egui::Ui,
        root: &Path,
        installed: &[vpaint_core::ai_models::PackReport],
        packs: &[vpaint_core::ai_models::PackManifest],
        title: &str,
        runtime_id: &str,
        model_a_id: &str,
        model_b_id: &str,
        note: &str,
        message: &mut String,
        changed: &mut bool,
    ) {
        let Some(runtime_pack) = packs.iter().find(|pack| pack.id == runtime_id) else {
            return;
        };
        let Some(model_a_pack) = packs.iter().find(|pack| pack.id == model_a_id) else {
            return;
        };
        let Some(model_b_pack) = packs.iter().find(|pack| pack.id == model_b_id) else {
            return;
        };
        let runtime_item = installed.iter().find(|item| item.id == runtime_id);
        let model_a_item = installed.iter().find(|item| item.id == model_a_id);
        let model_b_item = installed.iter().find(|item| item.id == model_b_id);
        let verified = |item: Option<&vpaint_core::ai_models::PackReport>| {
            item.is_some_and(|item| item.state == vpaint_core::ai_models::InstallState::Verified)
        };
        let bundled_runtime = if vpaint_core::ai_models::bundled_sidecar_satisfies(runtime_id) {
            vpaint_core::ai_models::bundled_sidecar_path()
        } else {
            None
        };
        let runtime_ready = verified(runtime_item) || bundled_runtime.is_some();
        let ready = runtime_ready && verified(model_a_item) && verified(model_b_item);
        let busy = self.ai_install_job.is_some();
        let pair_specs = vpaint_core::ai_models::combined_storage_and_memory_label(&[
            model_a_pack,
            model_b_pack,
        ]);
        let runtime_size_note = if !runtime_ready && runtime_pack.size > 0 {
            format!(
                " (+ {} runtime)",
                vpaint_core::ai_models::format_size_bytes(runtime_pack.size)
            )
        } else {
            String::new()
        };
        ui.group(|ui| {
            ui.set_min_width(400.0);
            ui.label(egui::RichText::new(title).strong());
            ui.label(note);
            if !pair_specs.is_empty() {
                ui.weak(format!("Storage & memory: {pair_specs}{runtime_size_note}"));
            }
            if ready {
                ui.colored_label(egui::Color32::from_rgb(110, 190, 130), "Installed");
                if let Some(item) = model_a_item {
                    ui.label(format!("Encoder: {}", item.path.display()));
                }
                if let Some(item) = model_b_item {
                    ui.label(format!("Decoder: {}", item.path.display()));
                }
                if let Some(item) = runtime_item {
                    ui.label(format!("Runtime: {}", item.path.display()));
                } else if let Some(path) = bundled_runtime.as_ref() {
                    ui.label(format!("Runtime: {} (bundled)", path.display()));
                }
                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "Verify").clicked() {
                        let a = vpaint_core::ai_models::verify(root, model_a_id);
                        let b = vpaint_core::ai_models::verify(root, model_b_id);
                        *message = match (a, b) {
                            (Ok(_), Ok(_)) => {
                                format!("{model_a_id} + {model_b_id}: checksums match.")
                            }
                            (Err(err), _) | (_, Err(err)) => err.to_string(),
                        };
                    }
                    if crate::theme::button(ui, "Remove").clicked() {
                        let a = vpaint_core::ai_models::uninstall(root, model_a_id);
                        let b = vpaint_core::ai_models::uninstall(root, model_b_id);
                        *message = match (a, b) {
                            (Ok(()), Ok(())) => {
                                *changed = true;
                                format!("{model_a_id} + {model_b_id} removed.")
                            }
                            (Err(err), _) | (_, Err(err)) => {
                                *changed = true;
                                err.to_string()
                            }
                        };
                    }
                });
            } else {
                let is_outdated = |item: Option<&vpaint_core::ai_models::PackReport>| {
                    item.is_some_and(|item| {
                        item.state == vpaint_core::ai_models::InstallState::Outdated
                    })
                };
                let is_broken = |item: Option<&vpaint_core::ai_models::PackReport>| {
                    item.is_some_and(|item| {
                        matches!(
                            item.state,
                            vpaint_core::ai_models::InstallState::Corrupt
                                | vpaint_core::ai_models::InstallState::Missing
                        )
                    })
                };
                let all_present_or_bundled = (runtime_ready || is_outdated(runtime_item))
                    && (verified(model_a_item) || is_outdated(model_a_item))
                    && (verified(model_b_item) || is_outdated(model_b_item));
                let any_outdated = is_outdated(runtime_item)
                    || is_outdated(model_a_item)
                    || is_outdated(model_b_item);
                let only_outdated = !is_broken(runtime_item)
                    && !is_broken(model_a_item)
                    && !is_broken(model_b_item)
                    && all_present_or_bundled
                    && any_outdated;
                let (status_text, button_label) = if runtime_item.is_none()
                    && model_a_item.is_none()
                    && model_b_item.is_none()
                {
                    ("Not installed".to_owned(), format!("Install {title}"))
                } else if only_outdated {
                    let detail = if is_outdated(runtime_item) {
                        format!(
                            "{} → {}",
                            runtime_item.unwrap().version,
                            runtime_pack.version
                        )
                    } else if is_outdated(model_a_item) {
                        format!(
                            "{} → {}",
                            model_a_item.unwrap().version,
                            model_a_pack.version
                        )
                    } else {
                        format!(
                            "{} → {}",
                            model_b_item.unwrap().version,
                            model_b_pack.version
                        )
                    };
                    (
                        format!("Update available ({detail})"),
                        format!("Update {title}"),
                    )
                } else {
                    (
                        "Incomplete or corrupt — install to repair".to_owned(),
                        format!("Install {title}"),
                    )
                };
                ui.colored_label(egui::Color32::from_rgb(200, 140, 40), status_text);
                let need_runtime = !runtime_ready;
                let runtime_available = !need_runtime || runtime_pack.https_url.is_some();
                let mut files = Vec::new();
                if need_runtime {
                    files.push(runtime_pack.clone());
                }
                if !verified(model_a_item) {
                    files.push(model_a_pack.clone());
                }
                if !verified(model_b_item) {
                    files.push(model_b_pack.clone());
                }
                let can_install =
                    !busy && self.ai_license_accepted && runtime_available && !files.is_empty();
                if ui
                    .add_enabled(can_install, crate::theme::CornerButton::new(button_label))
                    .clicked()
                {
                    self.start_ai_install(title.to_owned(), files);
                    *message = "Download started in the background. You can close this dialog; you will be notified when it is finished.".to_owned();
                }
                if !runtime_available {
                    ui.label(runtime_pack.note);
                } else if !self.ai_license_accepted {
                    ui.label("Accept the license above, then install.");
                }
                if busy {
                    ui.label("Another download is running in the background.");
                }
                if need_runtime {
                    if let Some(url) = runtime_pack.https_url.as_deref() {
                        ui.label(format!("Runtime source: {url}"));
                    }
                } else if let Some(path) = bundled_runtime.as_ref() {
                    ui.label(format!("Runtime: {} (bundled)", path.display()));
                }
                if let Some(url) = model_a_pack.https_url.as_deref() {
                    ui.label(format!("Encoder source: {url}"));
                }
                if let Some(url) = model_b_pack.https_url.as_deref() {
                    ui.label(format!("Decoder source: {url}"));
                }
            }
        });
    }

    pub(crate) fn ai_models_dialog(&mut self, ctx: &egui::Context) {
        let root = self.ai_store_root.clone();
        let mut message = String::new();
        let mut changed = false;
        let (_, close) = crate::effects::effect_dialog_frame(
            ctx,
            "Model Installer",
            "vpaint_ai_models_dialog",
            |ui| {
                ui.set_min_width(460.0);
                ui.label(
                    "Install the sidecar runtime and a model pack for the AI sidecar effects.",
                );
                ui.label(format!("Store: {}", root.display()));
                self.ai_install_progress_ui(ui);
                ui.add_space(2.0);
                egui::Frame::group(ui.style())
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(egui::Stroke::new(
                        1.5_f32,
                        if self.ai_license_accepted {
                            egui::Color32::from_rgb(90, 160, 110)
                        } else {
                            egui::Color32::from_rgb(210, 150, 50)
                        },
                    ))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("License acceptance required")
                                .strong()
                                .size(16.0),
                        );
                        ui.scope(|ui| {
                            ui.style_mut().spacing.interact_size.y = 28.0;
                            ui.add(egui::Checkbox::new(
                                &mut self.ai_license_accepted,
                                egui::RichText::new(
                                    "I accept the pack licenses (MIT / Apache-2.0 / BSD-2-Clause / BSD-3-Clause / GPL-2.0-or-later).",
                                )
                                .strong(),
                            ));
                        });
                        if !self.ai_license_accepted {
                            ui.colored_label(
                                egui::Color32::from_rgb(220, 150, 50),
                                "Check this box first — Install buttons stay disabled until you accept.",
                            );
                        }
                    });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label("Show:");
                    crate::theme::selectable_value(ui, &mut self.ai_models_filter, None, "All");
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::Matte),
                        "Remove Background",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::Inpaint),
                        "Object Eraser",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::Colorize),
                        "AI Colorize",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::Upscale),
                        "Super-Res",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::Segment),
                        "Smart Select",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::LineArt),
                        "Line Art",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::Depth),
                        "Depth",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::Deblur),
                        "Deblur",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::FaceRestore),
                        "Face Restore",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_models_filter,
                        Some(vpaint_core::ai_models::AiTask::Interpolate),
                        "Frame Interp",
                    );
                });
                if self.ai_scan_dirty && self.ai_scan_rx.is_none() {
                    self.trigger_ai_scan();
                }
                if self.ai_scan_rx.is_some() {
                    ui.label("Checking installed packs…");
                }
                let installed = self.ai_scan_cache.clone();
                let packs = load_ai_registry();
                let filter = self.ai_models_filter;
                const TASK_ORDER: &[vpaint_core::ai_models::AiTask] = &[
                    vpaint_core::ai_models::AiTask::Matte,
                    vpaint_core::ai_models::AiTask::Inpaint,
                    vpaint_core::ai_models::AiTask::Colorize,
                    vpaint_core::ai_models::AiTask::ReferenceColorize,
                    vpaint_core::ai_models::AiTask::Upscale,
                    vpaint_core::ai_models::AiTask::Segment,
                    vpaint_core::ai_models::AiTask::LineArt,
                    vpaint_core::ai_models::AiTask::Depth,
                    vpaint_core::ai_models::AiTask::Deblur,
                    vpaint_core::ai_models::AiTask::FaceRestore,
                    vpaint_core::ai_models::AiTask::Interpolate,
                ];
                egui::ScrollArea::vertical()
                    .max_height(460.0)
                    .show(ui, |ui| {
                        for &task in TASK_ORDER {
                            let matches_filter = match filter {
                                None => true,
                                Some(vpaint_core::ai_models::AiTask::Colorize) => {
                                    task == vpaint_core::ai_models::AiTask::Colorize
                                        || task == vpaint_core::ai_models::AiTask::ReferenceColorize
                                }
                                Some(f) => f == task,
                            };
                            if !matches_filter {
                                continue;
                            }
                            if task == vpaint_core::ai_models::AiTask::Segment {
                                if let (Some(enc), Some(_dec)) = (
                                    packs.iter().find(|p| p.id == "sam2-hiera-small-encoder"),
                                    packs.iter().find(|p| p.id == "sam2-hiera-small-decoder"),
                                ) {
                                    let rt_id = enc.runtime_id.unwrap_or("ai-sidecar");
                                    let title =
                                        format!("{} ({})", task.display_name(), enc.display_name());
                                    self.ai_models_pair_card(
                                        ui,
                                        &root,
                                        &installed,
                                        &packs,
                                        &title,
                                        rt_id,
                                        "sam2-hiera-small-encoder",
                                        "sam2-hiera-small-decoder",
                                        enc.short_summary(),
                                        &mut message,
                                        &mut changed,
                                    );
                                }
                                if let (Some(enc), Some(_dec)) = (
                                    packs.iter().find(|p| p.id == "mobilesam-encoder"),
                                    packs.iter().find(|p| p.id == "mobilesam-decoder"),
                                ) {
                                    let rt_id = enc.runtime_id.unwrap_or("ai-sidecar");
                                    let title =
                                        format!("{} ({})", task.display_name(), enc.display_name());
                                    self.ai_models_pair_card(
                                        ui,
                                        &root,
                                        &installed,
                                        &packs,
                                        &title,
                                        rt_id,
                                        "mobilesam-encoder",
                                        "mobilesam-decoder",
                                        enc.short_summary(),
                                        &mut message,
                                        &mut changed,
                                    );
                                }
                            }
                            let recommended = vpaint_core::ai_models::recommended_pack_ids(task);
                            let mut task_models: Vec<vpaint_core::ai_models::PackManifest> = packs
                                .iter()
                                .filter(|pack| {
                                    pack.kind == vpaint_core::ai_models::PackKind::Model
                                        && pack.task == Some(task)
                                        && pack.id != "mobilesam-encoder"
                                        && pack.id != "mobilesam-decoder"
                                        && pack.id != "sam2-hiera-small-encoder"
                                        && pack.id != "sam2-hiera-small-decoder"
                                })
                                .cloned()
                                .collect();
                            task_models.sort_by_key(|pack| !recommended.contains(&pack.id));
                            for model in task_models {
                                let Some(runtime_id) = model.runtime_id else {
                                    continue;
                                };
                                let title = if recommended.contains(&model.id) {
                                    format!(
                                        "{} — {} (Recommended)",
                                        task.display_name(),
                                        model.display_name()
                                    )
                                } else {
                                    format!("{} — {}", task.display_name(), model.display_name())
                                };
                                self.ai_models_card(
                                    ui,
                                    &root,
                                    &installed,
                                    &packs,
                                    &title,
                                    runtime_id,
                                    model.id,
                                    model.short_summary(),
                                    &mut message,
                                    &mut changed,
                                );
                            }
                        }
                    });
                if !message.is_empty() {
                    ui.separator();
                    ui.label(&message);
                }
                ui.separator();
                ui.label(egui::RichText::new(&self.ai_install_note).small());
                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "Refresh").clicked() {
                        self.refresh_ai_installs();
                    }
                    if crate::theme::button(ui, "Close").clicked() {
                        return (false, true);
                    }
                    (false, false)
                })
                .inner
            },
        );
        if changed {
            self.refresh_ai_installs();
        }
        if close {
            self.show_ai_models_dialog = false;
        }
    }

    fn maybe_auto_update_ai_packs(&mut self) {
        if !self.ai_auto_update || self.ai_auto_update_attempted || self.ai_install_job.is_some() {
            return;
        }
        let mut registry = vpaint_core::ai_models::builtin_registry();
        if let Ok(path) = std::env::var("VPAINT_AI_REGISTRY")
            && let Ok(text) = std::fs::read_to_string(path)
        {
            vpaint_core::ai_models::apply_registry_lines(&mut registry, &text);
        }
        let mut updates: Vec<vpaint_core::ai_models::PackManifest> = self
            .ai_scan_cache
            .iter()
            .filter(|report| report.state == vpaint_core::ai_models::InstallState::Outdated)
            .filter_map(|report| {
                registry
                    .iter()
                    .find(|pack| {
                        pack.id == report.id && pack.https_url.is_some() && !pack.test_only
                    })
                    .cloned()
            })
            .collect();
        if updates.is_empty() {
            return;
        }
        self.ai_auto_update_attempted = true;
        updates.sort_by_key(|pack| {
            if pack.kind == vpaint_core::ai_models::PackKind::Runtime {
                0
            } else {
                1
            }
        });
        self.start_ai_install_inner(
            format!("AI pack auto-update ({} pack(s))", updates.len()),
            updates,
            true,
        );
        self.ai_install_notice =
            Some("Installed AI packs are updating automatically in the background.".to_owned());
    }

    pub(crate) fn open_ai_models_dialog(&mut self) {
        self.ai_models_filter = None;
        self.open_ai_models_dialog_for(None);
    }

    pub(crate) fn open_ai_models_dialog_for(
        &mut self,
        task: Option<vpaint_core::ai_models::AiTask>,
    ) {
        self.ai_models_filter = task;
        self.show_ai_models_dialog = true;
        self.ai_scan_dirty = true;
        self.trigger_ai_scan();
    }

    pub(crate) fn trigger_ai_scan(&mut self) {
        if self.ai_scan_rx.is_some() {
            return;
        }
        self.ai_scan_dirty = false;
        let root = self.ai_store_root.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.ai_scan_rx = Some(rx);
        std::thread::spawn(move || {
            let reports = vpaint_core::ai_models::scan_installed(&root).unwrap_or_default();
            let _ = tx.send((root, reports));
        });
    }

    pub(crate) fn poll_ai_scan(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.ai_scan_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok((scanned_root, reports)) => {
                self.ai_scan_rx = None;
                if scanned_root != self.ai_store_root {
                    self.ai_scan_dirty = true;
                    self.trigger_ai_scan();
                } else {
                    self.ai_scan_cache = reports;
                    self.invalidate_ai_install_cache();
                    self.update_ai_install_note();
                    if self.ai_scan_dirty {
                        self.trigger_ai_scan();
                    }
                    self.maybe_auto_update_ai_packs();
                }
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.ai_scan_rx = None;
                self.ai_scan_dirty = false;
                ctx.request_repaint();
            }
        }
    }

    fn update_ai_install_note(&mut self) {
        let registry_note = std::env::var("VPAINT_AI_REGISTRY")
            .map(|path| format!("Registry file: {path}"))
            .unwrap_or_else(|_| {
                "Registry: built-in HTTPS sources for the sidecar runtimes and MI-GAN/U²-Net models (CPU + GPU). VPAINT_AI_REGISTRY can add more.".into()
            });
        let bad = self
            .ai_scan_cache
            .iter()
            .filter(|item| item.state != vpaint_core::ai_models::InstallState::Verified)
            .count();
        self.ai_install_note = if bad == 0 {
            format!(
                "{registry_note} Installed packs: {}.",
                self.ai_scan_cache.len()
            )
        } else {
            format!(
                "{registry_note} {bad} pack(s) missing, corrupt, or outdated. AI will not run from those paths."
            )
        };
        if bad > 0 && self.ai_tool_state.program.trim().is_empty() {
            self.error = Some(self.ai_install_note.clone());
        }
    }

    pub(crate) fn refresh_ai_installs(&mut self) {
        self.invalidate_ai_install_cache();
        self.ai_scan_dirty = true;
        self.trigger_ai_scan();
    }

    pub(crate) fn fill_installed_sidecar(&mut self, task: vpaint_core::ai_models::AiTask) {
        let task_model_path = match task {
            vpaint_core::ai_models::AiTask::Inpaint => self.ai_tool_state.eraser_model.as_str(),
            vpaint_core::ai_models::AiTask::Matte => self.ai_tool_state.matte_model.as_str(),
            vpaint_core::ai_models::AiTask::Colorize => self.ai_tool_state.colorize_model.as_str(),
            vpaint_core::ai_models::AiTask::ReferenceColorize => {
                self.ai_tool_state.reference_colorize_model.as_str()
            }
            vpaint_core::ai_models::AiTask::Upscale => self.ai_extra_state.superres_model.as_str(),
            vpaint_core::ai_models::AiTask::Segment => self.ai_extra_state.sam_encoder.as_str(),
            vpaint_core::ai_models::AiTask::LineArt => self.ai_extra_state.lineart_model.as_str(),
            vpaint_core::ai_models::AiTask::Depth => self.ai_extra_state.depth_model.as_str(),
            vpaint_core::ai_models::AiTask::Deblur => self.ai_extra_state.deblur_model.as_str(),
            vpaint_core::ai_models::AiTask::FaceRestore => self.ai_extra_state.face_model.as_str(),
            vpaint_core::ai_models::AiTask::Interpolate => {
                self.ai_extra_state.interp_model.as_str()
            }
        };
        let task_model_missing =
            task_model_path.trim().is_empty() || !Path::new(task_model_path.trim()).exists();
        if !self.ai_tool_state.program.trim().is_empty() && !task_model_missing {
            return;
        }
        let (runtime, model) = match vpaint_core::ai_models::resolve_pair(&self.ai_store_root, task)
        {
            Ok(Some(pair)) => pair,
            Ok(None) => {
                match task {
                    vpaint_core::ai_models::AiTask::Inpaint => {
                        self.ai_tool_state.eraser_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::Matte => {
                        self.ai_tool_state.matte_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::Colorize => {
                        self.ai_tool_state.colorize_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::ReferenceColorize => {
                        self.ai_tool_state.reference_colorize_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::Upscale => {
                        self.ai_extra_state.superres_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::Segment => {
                        self.ai_extra_state.sam_encoder.clear();
                    }
                    vpaint_core::ai_models::AiTask::LineArt => {
                        self.ai_extra_state.lineart_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::Depth => {
                        self.ai_extra_state.depth_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::Deblur => {
                        self.ai_extra_state.deblur_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::FaceRestore => {
                        self.ai_extra_state.face_model.clear();
                    }
                    vpaint_core::ai_models::AiTask::Interpolate => {
                        self.ai_extra_state.interp_model.clear();
                    }
                }
                return;
            }
            Err(_) => return,
        };
        if self.ai_scan_cache.iter().any(|item| {
            (item.path == runtime || item.path == model)
                && item.state != vpaint_core::ai_models::InstallState::Verified
        }) {
            self.error = Some(
                "Installed AI runtime or model is missing or corrupt. Nothing was applied.".into(),
            );
            return;
        }
        let runtime_text = runtime.display().to_string();
        if !runtime_text.ends_with(".tgz") && !runtime_text.ends_with(".onnx") {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(metadata) = std::fs::metadata(&runtime) {
                    let mut permissions = metadata.permissions();
                    let mode = permissions.mode();
                    if mode & 0o111 == 0 {
                        permissions.set_mode(mode | 0o755);
                        let _ = std::fs::set_permissions(&runtime, permissions);
                    }
                }
            }
            self.ai_tool_state.program = runtime_text;
        } else {
            self.ai_install_note = format!(
                "Runtime library is at {runtime_text}. It is not the effect wrapper. Set the sidecar executable; GPU is not used."
            );
        }
        match task {
            vpaint_core::ai_models::AiTask::Inpaint => {
                self.ai_tool_state.eraser_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::Matte => {
                self.ai_tool_state.matte_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::Colorize => {
                self.ai_tool_state.colorize_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::ReferenceColorize => {
                self.ai_tool_state.reference_colorize_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::Upscale => {
                self.ai_extra_state.superres_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::Segment => {
                self.ai_extra_state.sam_encoder = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::LineArt => {
                self.ai_extra_state.lineart_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::Depth => {
                self.ai_extra_state.depth_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::Deblur => {
                self.ai_extra_state.deblur_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::FaceRestore => {
                self.ai_extra_state.face_model = model.display().to_string();
            }
            vpaint_core::ai_models::AiTask::Interpolate => {
                self.ai_extra_state.interp_model = model.display().to_string();
            }
        }
    }
}

pub(crate) fn load_ai_registry() -> Vec<vpaint_core::ai_models::PackManifest> {
    let mut packs = vpaint_core::ai_models::builtin_registry();
    if let Ok(path) = std::env::var("VPAINT_AI_REGISTRY")
        && let Ok(text) = std::fs::read_to_string(path)
    {
        vpaint_core::ai_models::apply_registry_lines(&mut packs, &text);
    }
    packs.retain(|pack| !pack.test_only);
    packs
}

fn install_remote_pack(
    root: &Path,
    pack: &vpaint_core::ai_models::PackManifest,
    license_accepted: bool,
    cancel: &std::sync::atomic::AtomicBool,
    completed_bytes: u64,
    progress: &std::sync::Mutex<AiInstallProgress>,
) -> Result<(vpaint_core::ai_models::InstalledPack, u64), String> {
    let url = pack
        .https_url
        .as_deref()
        .ok_or_else(|| format!("{} has no verified HTTPS source.", pack.id))?;
    let temp = root.join(format!(".download-{}", pack.id));
    let mut added_unsized_len = false;
    let result = (|| {
        let downloaded = crate::ai_download::download_https_with_progress(
            url,
            &temp,
            cancel,
            std::time::Duration::from_secs(600),
            vpaint_core::ai_models::MAX_PACK_BYTES,
            |bytes, content_len| {
                if let Ok(mut guard) = progress.lock() {
                    guard.downloaded_bytes = completed_bytes.saturating_add(bytes);
                    if pack.size == 0
                        && !added_unsized_len
                        && let Some(len) = content_len
                        && len > 0
                    {
                        guard.total_bytes = guard.total_bytes.saturating_add(len);
                        added_unsized_len = true;
                    }
                }
            },
        )?;
        if let Ok(mut guard) = progress.lock() {
            guard.downloaded_bytes = completed_bytes.saturating_add(downloaded);
            guard.verifying = true;
        }
        let bytes = std::fs::read(&temp).map_err(|err| err.to_string())?;
        let installed =
            vpaint_core::ai_models::install_bytes(root, pack, &bytes, license_accepted, cancel)
                .map_err(|err| err.to_string())?;
        Ok((installed, downloaded))
    })();
    let _ = std::fs::remove_file(&temp);
    result
}

fn sanitize(kind: AiRestoreKind, strength: f32) -> f32 {
    vpaint_core::ai_restore::sanitize_strength(kind, strength)
}

fn apply_to_layers(
    layers: &mut [Layer],
    scope: AiUpscaleScope,
    active: vpaint_core::LayerId,
    selection: Option<&vpaint_core::Selection>,
    run: &mut dyn FnMut(&Surface) -> Result<Surface, String>,
) -> Result<(), String> {
    for layer in layers {
        if layer.is_group() {
            apply_to_layers(&mut layer.children, scope, active, selection, run)?;
            continue;
        }
        if scope == AiUpscaleScope::ActiveLayer && layer.id != active {
            continue;
        }
        let effected = run(&layer.surface)?;
        layer.surface = crate::effects::compose_masked_effect(&layer.surface, &effected, selection)
            .ok_or_else(|| "AI effect size did not match the layer.".to_owned())?;
    }
    Ok(())
}

pub(crate) use vpaint_ai::invoke::{sidecar_args_with_device, validate_sidecar};

pub(crate) fn sidecar_args(
    effect: &str,
    input: &Path,
    output: &Path,
    model: &Path,
    mask: Option<&Path>,
) -> Vec<String> {
    sidecar_args_with_device(effect, input, output, model, mask, "auto")
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::{Document, History, Rgba8};

    #[test]
    fn sidecar_validation_refuses_downloads() {
        assert!(
            validate_sidecar("", "model.bin")
                .unwrap_err()
                .contains("Nothing is downloaded")
        );
        assert!(validate_sidecar("curl", "model.bin").is_err());
        assert!(validate_sidecar("/usr/bin/sidecar", "https://example.invalid/w").is_err());
        assert!(validate_sidecar("/usr/bin/sidecar", "/tmp/migan.onnx").is_ok());
    }

    #[test]
    fn installed_runtime_and_model_fill_the_eraser_paths() {
        let root = std::env::temp_dir().join(format!("vpaint-wire-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let registry = vpaint_core::ai_models::builtin_registry();
        let runtime = registry
            .iter()
            .find(|pack| pack.id == "test-runtime")
            .unwrap();
        let model = registry
            .iter()
            .find(|pack| pack.id == "test-migan")
            .unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        vpaint_core::ai_models::install_bytes(
            &root,
            runtime,
            vpaint_core::ai_models::test_runtime_bytes(),
            true,
            &cancel,
        )
        .unwrap();
        vpaint_core::ai_models::install_bytes(
            &root,
            model,
            vpaint_core::ai_models::test_model_bytes(vpaint_core::ai_models::AiTask::Inpaint),
            true,
            &cancel,
        )
        .unwrap();
        let mut app = EditorApp::test_new(Document::new(2, 2));
        app.ai_store_root = root.clone();
        app.fill_installed_sidecar(vpaint_core::ai_models::AiTask::Inpaint);
        assert!(app.ai_tool_state.program.contains("runtime.bin"));
        assert!(app.ai_tool_state.eraser_model.contains("model.bin"));
        app.ai_tool_state.program = "/keep/manual".into();
        app.fill_installed_sidecar(vpaint_core::ai_models::AiTask::Inpaint);
        assert_eq!(app.ai_tool_state.program, "/keep/manual");
        let mask = std::path::Path::new("/tmp/mask.png");
        let args = sidecar_args(
            "inpaint",
            std::path::Path::new("in.png"),
            std::path::Path::new("out.png"),
            std::path::Path::new("model.bin"),
            Some(mask),
        );
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--mask" && pair[1] == "/tmp/mask.png")
        );
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--mask-polarity" && pair[1] == "erase")
        );
        let matte = sidecar_args(
            "matte",
            std::path::Path::new("in.png"),
            std::path::Path::new("out.png"),
            std::path::Path::new("model.bin"),
            Some(mask),
        );
        assert!(!matte.iter().any(|arg| arg == "--mask"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn installed_colorize_binds_even_when_sidecar_program_is_already_set() {
        let root = std::env::temp_dir().join(format!(
            "vpaint-colorize-wire-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let registry = vpaint_core::ai_models::builtin_registry();
        let runtime = registry
            .iter()
            .find(|pack| pack.id == "test-runtime")
            .unwrap();
        let model = registry
            .iter()
            .find(|pack| pack.id == "test-ddcolor")
            .unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        vpaint_core::ai_models::install_bytes(
            &root,
            runtime,
            vpaint_core::ai_models::test_runtime_bytes(),
            true,
            &cancel,
        )
        .unwrap();
        vpaint_core::ai_models::install_bytes(
            &root,
            model,
            vpaint_core::ai_models::test_model_bytes(vpaint_core::ai_models::AiTask::Colorize),
            true,
            &cancel,
        )
        .unwrap();
        let mut app = EditorApp::test_new(Document::new(2, 2));
        app.ai_store_root = root.clone();
        app.ai_tool_state.program = "/old/program".into();
        app.fill_installed_sidecar(vpaint_core::ai_models::AiTask::Colorize);
        assert!(app.ai_tool_state.colorize_model.contains("model.bin"));
        assert!(app.ai_tool_state.program.contains("runtime.bin"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ai_models_open_scans_asynchronously_and_caches_reports() {
        let root = std::env::temp_dir().join(format!(
            "vpaint-ai-scan-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let registry = vpaint_core::ai_models::builtin_registry();
        let runtime = registry
            .iter()
            .find(|pack| pack.id == "test-runtime")
            .unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        vpaint_core::ai_models::install_bytes(
            &root,
            runtime,
            vpaint_core::ai_models::test_runtime_bytes(),
            true,
            &cancel,
        )
        .unwrap();

        let mut app = EditorApp::test_new(Document::new(2, 2));
        app.ai_store_root = root.clone();
        app.ai_scan_cache.clear();
        app.ai_scan_dirty = true;
        app.ai_scan_rx = None;
        app.open_ai_models_dialog();
        assert!(app.show_ai_models_dialog);
        assert!(
            app.ai_scan_rx.is_some(),
            "opening the dialog starts one background scan"
        );
        let ctx = egui::Context::default();
        for _ in 0..400 {
            app.poll_ai_scan(&ctx);
            if app.ai_scan_rx.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.ai_scan_rx.is_none(), "background scan completes");
        assert!(
            app.ai_scan_cache
                .iter()
                .any(|item| item.id == "test-runtime")
        );
        assert!(!app.ai_scan_dirty);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn denoise_apply_is_one_undo_and_keeps_size() {
        let mut app = EditorApp::test_new(Document::new(3, 3));
        app.doc.active_layer_mut().surface = Surface::new(3, 3, Rgba8::new(10, 20, 30, 255));
        app.ai_tool_state.strength = 0.4;
        app.apply_ai_restore(AiRestoreKind::Denoise);
        assert_eq!((app.doc.width(), app.doc.height()), (3, 3));
        assert!(app.history.can_undo());
        app.doc.restore(app.history.undo(&app.doc).unwrap());
        assert_eq!(
            app.doc.active_layer().surface.pixels(),
            Surface::new(3, 3, Rgba8::new(10, 20, 30, 255)).pixels()
        );
        assert!(!app.history.can_undo());
    }

    #[test]
    fn denoise_selection_leaves_the_outside_untouched() {
        let mut app = EditorApp::test_new(Document::new(6, 2));
        let mut surface = Surface::new(6, 2, Rgba8::new(128, 128, 128, 255));
        surface.set(vpaint_core::Point::new(1, 0), Rgba8::new(255, 0, 0, 255));
        surface.set(vpaint_core::Point::new(5, 0), Rgba8::new(0, 255, 0, 255));
        app.doc.active_layer_mut().surface = surface.clone();
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                6,
                2,
                vpaint_core::Rect::new(0, 0, 2, 2),
            )));
        app.ai_tool_state.strength = 1.0;
        app.apply_ai_restore(AiRestoreKind::Denoise);
        let out = &app.doc.active_layer().surface;
        assert_eq!(
            out.get(vpaint_core::Point::new(5, 0)).unwrap(),
            surface.get(vpaint_core::Point::new(5, 0)).unwrap()
        );
        assert_ne!(
            out.get(vpaint_core::Point::new(1, 0)).unwrap(),
            surface.get(vpaint_core::Point::new(1, 0)).unwrap()
        );
    }

    #[test]
    fn fake_sidecar_copies_pixels_without_a_network() {
        let dir = std::env::temp_dir().join(format!("vpaint-ai-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-sidecar");
        std::fs::write(
            &script,
            "#!/bin/sh\ninput=\noutput=\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    --input) input=$2; shift 2;;\n    --output) output=$2; shift 2;;\n    *) shift;;\n  esac\ndone\ncp \"$input\" \"$output\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
        }
        let mut app = EditorApp::test_new(Document::new(2, 2));
        app.doc.active_layer_mut().surface = Surface::new(2, 2, Rgba8::new(9, 8, 7, 255));
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                2,
                2,
                vpaint_core::Rect::new(0, 0, 2, 2),
            )));
        app.ai_tool_state.program = script.display().to_string();
        app.apply_ai_sidecar(
            "inpaint",
            &dir.join("local-migan.onnx").display().to_string(),
        );
        assert!(app.error.is_none(), "{:?}", app.error);
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(vpaint_core::Point::new(0, 0)),
            Some(Rgba8::new(9, 8, 7, 255))
        );
        assert!(app.history.can_undo());
        let _ = History::new(1);
        let _ = std::path::PathBuf::from(&app.ai_tool_state.program);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn matte_sidecar_updates_layer_alpha_and_supports_undo() {
        let dir = std::env::temp_dir().join(format!("vpaint-matte-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("matte-sidecar");
        // Minimal POSIX sh script that delegates to python3/or copies input? No, we can't rely on python3/PIL;
        // use the real built sidecar if present, or skip if not built, and test with matte-luma fixture!
        let workspace_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let sidecar_bin = [
            workspace_root.join("target/release/vpaint-ai-sidecar"),
            workspace_root.join("target/release-fast/vpaint-ai-sidecar"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        let Some(sidecar_bin) = sidecar_bin else {
            let _ = std::fs::remove_dir_all(dir);
            return;
        };
        let model = dir.join("matte-luma.txt");
        std::fs::write(&model, "vpaint-ai-fixture\nkind=matte-luma\n").unwrap();
        let mut app = EditorApp::test_new(Document::new(4, 2));
        let mut surface = Surface::new(4, 2, Rgba8::new(0, 0, 0, 255));
        surface.set(
            vpaint_core::Point::new(3, 1),
            Rgba8::new(255, 255, 255, 255),
        );
        app.doc.active_layer_mut().surface = surface;
        app.ai_tool_state.program = sidecar_bin.display().to_string();
        app.ai_tool_state.device = "cpu".to_owned();
        app.apply_ai_sidecar("matte", &model.display().to_string());
        assert!(app.error.is_none(), "{:?}", app.error);
        assert!(app.dirty);
        assert!(app.gpu_dirty);
        assert!(app.history.can_undo());
        let out = &app.doc.active_layer().surface;
        assert_eq!(out.get(vpaint_core::Point::new(0, 0)).unwrap().a, 0);
        assert_eq!(out.get(vpaint_core::Point::new(3, 1)).unwrap().a, 255);
        let _ = std::fs::remove_dir_all(dir);
        let _ = script;
    }

    #[test]
    fn stale_matte_and_eraser_models_clear_after_uninstall_and_cache_refreshes() {
        let root = std::env::temp_dir().join(format!(
            "vpaint-stale-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let registry = vpaint_core::ai_models::builtin_registry();
        let runtime = registry
            .iter()
            .find(|pack| pack.id == "test-runtime")
            .unwrap();
        let migan = registry
            .iter()
            .find(|pack| pack.id == "test-migan")
            .unwrap();
        let u2net = registry
            .iter()
            .find(|pack| pack.id == "test-u2net")
            .unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        vpaint_core::ai_models::install_bytes(
            &root,
            runtime,
            vpaint_core::ai_models::test_runtime_bytes(),
            true,
            &cancel,
        )
        .unwrap();
        vpaint_core::ai_models::install_bytes(
            &root,
            migan,
            vpaint_core::ai_models::test_model_bytes(vpaint_core::ai_models::AiTask::Inpaint),
            true,
            &cancel,
        )
        .unwrap();
        vpaint_core::ai_models::install_bytes(
            &root,
            u2net,
            vpaint_core::ai_models::test_model_bytes(vpaint_core::ai_models::AiTask::Matte),
            true,
            &cancel,
        )
        .unwrap();

        let mut app = EditorApp::test_new(Document::new(2, 2));
        app.ai_store_root = root.clone();

        // Populate cache and sync selections.
        let matte_before = app.sync_sidecar_model_selection(vpaint_core::ai_models::AiTask::Matte);
        let eraser_before =
            app.sync_sidecar_model_selection(vpaint_core::ai_models::AiTask::Inpaint);
        assert_eq!(matte_before.len(), 1);
        assert_eq!(eraser_before.len(), 1);
        assert!(!app.ai_tool_state.matte_model.is_empty());
        assert!(!app.ai_tool_state.eraser_model.is_empty());
        assert!(app.ai_install_cache.loaded);

        // Uninstall both models on disk; cached results stay populated until refresh_ai_installs().
        vpaint_core::ai_models::uninstall(&root, "test-u2net").unwrap();
        vpaint_core::ai_models::uninstall(&root, "test-migan").unwrap();
        assert_eq!(
            app.cached_installed_models_for_task(vpaint_core::ai_models::AiTask::Matte)
                .len(),
            1,
            "cache should avoid re-reading disk before invalidation"
        );

        // refresh_ai_installs() invalidates the cache; subsequent sync clears stale paths.
        app.refresh_ai_installs();
        let matte_after = app.sync_sidecar_model_selection(vpaint_core::ai_models::AiTask::Matte);
        let eraser_after =
            app.sync_sidecar_model_selection(vpaint_core::ai_models::AiTask::Inpaint);
        assert!(matte_after.is_empty());
        assert!(eraser_after.is_empty());
        assert!(
            app.ai_tool_state.matte_model.is_empty(),
            "stale matte_model must clear after uninstall"
        );
        assert!(
            app.ai_tool_state.eraser_model.is_empty(),
            "stale eraser_model must clear after uninstall"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ai_install_progress_handles_zero_total_bytes_and_verifying() {
        let mut p = AiInstallProgress::default();
        assert_eq!(p.fraction(), 0.0);
        assert_eq!(p.percent(), 0);
        assert_eq!(p.format_bytes_progress(), "Starting…");

        p.downloaded_bytes = 5 * 1024 * 1024;
        assert_eq!(p.fraction(), 0.0);
        assert_eq!(p.format_bytes_progress(), "5.0 MB");

        p.verifying = true;
        assert!((p.fraction() - 0.98).abs() < 1e-6);
        assert_eq!(p.percent(), 98);
    }

    #[test]
    fn ai_install_progress_formats_multi_pack_totals_and_clamps() {
        let mib = 1024 * 1024u64;
        let mut p = AiInstallProgress {
            downloaded_bytes: 90 * mib,
            total_bytes: 200 * mib,
            pack_index: 1,
            pack_count: 2,
            current_pack: "runtime".to_owned(),
            verifying: false,
        };
        assert!((p.fraction() - 0.45).abs() < 1e-6);
        assert_eq!(p.percent(), 45);
        assert_eq!(p.format_bytes_progress(), "90.0 MB / 200.0 MB (45%)");

        // Second pack downloaded past initial estimate clamps cleanly to 1.0 / 100%.
        p.pack_index = 2;
        p.downloaded_bytes = 250 * mib;
        assert_eq!(p.fraction(), 1.0);
        assert_eq!(p.percent(), 100);
        assert_eq!(p.format_bytes_progress(), "250.0 MB / 200.0 MB (100%)");

        assert_eq!(format_size_mb(512), "512 B");
        assert_eq!(format_size_mb(2048), "2 KB");
        assert_eq!(format_size_mb(1536 * 1024), "1.5 MB");
    }
}
