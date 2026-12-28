//! AI Denoise, AI Sharpen, Object Eraser and Remove Background.
//!
//! Denoise and Sharpen are shader filters on the existing wgpu device, with a
//! CPU reference. They are not neural models. Erase and background removal
//! call an external sidecar runtime installed by the Model Installer dialog. Pack
//! downloads are explicit HTTPS installs with checksums; `vpaint-ai` is not
//! linked into the editor.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vpaint_core::{AiRestoreKind, AiUpscaleScope, Layer, Surface};

use crate::app::EditorApp;

pub(crate) struct AiInstallJob {
    pub(crate) label: String,
    pub(crate) rx: std::sync::mpsc::Receiver<Result<String, String>>,
    pub(crate) cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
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

    pub(crate) fn apply_ai_sidecar(&mut self, effect: &str, model: &str) {
        let program = self.ai_tool_state.program.trim().to_owned();
        self.apply_ai_sidecar_with_runtime(&program, effect, model);
    }

    pub(crate) fn apply_ai_sidecar_with_runtime(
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
        let program = program.trim();
        if let Err(err) = validate_sidecar(program, model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let before = self.doc.snapshot();
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        match run_sidecar(
            program,
            effect,
            model,
            &source,
            selection.as_ref(),
            &device,
            Duration::from_secs(120),
        ) {
            Ok(output) => {
                let Some(masked) =
                    crate::effects::compose_masked_effect(&source, &output, selection.as_ref())
                else {
                    self.error = Some(format!("{effect} output size did not match the layer."));
                    return;
                };
                let layer = self.doc.active_layer_mut();
                layer.surface = masked;
                self.history.begin_transition_labeled(before, effect);
                self.dirty = true;
                self.gpu_dirty = true;
                self.status = format!("{effect} applied via local sidecar. No download.");
                self.error = None;
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.status = err;
            }
        }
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

    pub(crate) fn ai_eraser_dialog(&mut self, ctx: &egui::Context) {
        let installed_models = vpaint_core::ai_models::resolve_installed_models_for_task(
            &self.ai_store_root,
            vpaint_core::ai_models::AiTask::Inpaint,
        )
        .unwrap_or_default();
        if !installed_models.is_empty() {
            let selected = self.ai_tool_state.eraser_model.trim().to_owned();
            if let Some((_, runtime, model)) = installed_models
                .iter()
                .find(|(_, _, model)| model.display().to_string() == selected)
            {
                self.ai_tool_state.program = runtime.display().to_string();
                self.ai_tool_state.eraser_model = model.display().to_string();
            } else {
                let (_, runtime, model) = &installed_models[0];
                self.ai_tool_state.program = runtime.display().to_string();
                self.ai_tool_state.eraser_model = model.display().to_string();
            }
        } else {
            self.fill_installed_sidecar(vpaint_core::ai_models::AiTask::Inpaint);
        }
        self.sidecar_dialog(
            ctx,
            "Object Eraser",
            "inpaint",
            "Object Eraser uses the Model Installer sidecar runtime + MI-GAN or LaMa model. Auto picks GPU/Vulkan when available; CPU is the fallback. Nothing is entered manually.",
            true,
            &installed_models,
        );
    }

    pub(crate) fn ai_matte_dialog(&mut self, ctx: &egui::Context) {
        self.fill_installed_sidecar(vpaint_core::ai_models::AiTask::Matte);
        self.sidecar_dialog(
            ctx,
            "Remove Background",
            "matte",
            "Remove Background uses the Model Installer sidecar runtime + U²-Net model. Auto picks GPU/Vulkan when available; CPU is the fallback. Nothing is entered manually.",
            false,
            &[],
        );
    }

    fn sidecar_dialog(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        effect: &'static str,
        note: &str,
        eraser: bool,
        inpaint_models: &[(String, std::path::PathBuf, std::path::PathBuf)],
    ) {
        let id = if eraser {
            "vpaint_ai_eraser_dialog"
        } else {
            "vpaint_ai_matte_dialog"
        };
        let mut open_models = false;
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
            if eraser && inpaint_models.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Model:");
                    for (model_id, runtime_path, model_path) in inpaint_models {
                        let model_str = model_path.display().to_string();
                        if crate::theme::selectable_value(
                            ui,
                            &mut self.ai_tool_state.eraser_model,
                            model_str,
                            model_id,
                        )
                        .clicked()
                        {
                            self.ai_tool_state.program = runtime_path.display().to_string();
                        }
                    }
                });
            }
            let program = self.ai_tool_state.program.trim().to_owned();
            let model = if eraser {
                self.ai_tool_state.eraser_model.clone()
            } else {
                self.ai_tool_state.matte_model.clone()
            };
            let has_model = if eraser {
                !inpaint_models.is_empty()
            } else {
                !self.ai_tool_state.matte_model.trim().is_empty()
            };
            if !has_model {
                self.ai_recommended_install_ui(
                    ui,
                    if eraser {
                        vpaint_core::ai_models::AiTask::Inpaint
                    } else {
                        vpaint_core::ai_models::AiTask::Matte
                    },
                    if eraser {
                        "Object Eraser"
                    } else {
                        "Remove Background"
                    },
                );
            }
            let ready = !program.is_empty()
                && !model.trim().is_empty()
                && (!eraser || self.doc.selection().is_some());
            if ready {
                // continue with normal installed-path display below
            } else if !eraser || self.doc.selection().is_some() {
                ui.colored_label(
                    egui::Color32::from_rgb(200, 140, 40),
                    "No sidecar runtime + model installed yet.",
                );
                ui.label(
                    "Open Model Installer and install the runtime + model pack; then come back here.",
                );
            }
            if ready {
                ui.label(format!("Runtime: {program}"));
                ui.label(format!("Model: {}", model.trim()));
                ui.label("Installed from Model Installer. Apply runs the local command once.");
            }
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
                "The sidecar is a separate process; the editor does not link ONNX Runtime. Device Auto prefers GPU when available.",
            );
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
            self.open_ai_models_dialog_for(Some(if eraser {
                vpaint_core::ai_models::AiTask::Inpaint
            } else {
                vpaint_core::ai_models::AiTask::Matte
            }));
        } else if apply {
            let (program, model) = if eraser {
                if let Some((_, runtime, m)) = inpaint_models
                    .iter()
                    .find(|(_, _, m)| m.display().to_string() == self.ai_tool_state.eraser_model)
                {
                    (runtime.display().to_string(), m.display().to_string())
                } else {
                    (
                        self.ai_tool_state.program.clone(),
                        self.ai_tool_state.eraser_model.clone(),
                    )
                }
            } else {
                (
                    self.ai_tool_state.program.clone(),
                    self.ai_tool_state.matte_model.clone(),
                )
            };
            self.show_ai_eraser_dialog = false;
            self.show_ai_matte_dialog = false;
            self.apply_ai_sidecar_with_runtime(&program, effect, &model);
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
        ui.group(|ui| {
            ui.label(format!(
                "Recommended: {title} ({runtimes} runtime, {models} model pack{}).",
                if models == 1 { "" } else { "s" }
            ));
            ui.label(format!(
                "By clicking Install, you accept the pack licenses: {}.",
                licenses.join(", ")
            ));
            let busy = self.ai_install_job.is_some();
            if ui
                .add_enabled(
                    !busy,
                    crate::theme::CornerButton::new("Install recommended model & accept license"),
                )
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
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut last = String::new();
            let mut result = Ok(());
            for pack in packs {
                if worker_cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    result = Err("Install cancelled. No files were committed.".to_owned());
                    break;
                }
                match install_remote_pack(&root, &pack, license_accepted, &worker_cancel) {
                    Ok(item) => last = format!("{} at {}", pack.id, item.path.display()),
                    Err(err) => {
                        result = Err(err);
                        break;
                    }
                }
            }
            let _ = tx.send(result.map(|()| last));
        });
        self.ai_install_job = Some(AiInstallJob { label, rx, cancel });
        self.ai_install_notice = None;
        self.status = "Model Installer download started in the background.".to_owned();
    }

    pub(crate) fn poll_ai_install(&mut self, ctx: &egui::Context) {
        let Some(job) = self.ai_install_job.as_ref() else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        match job.rx.try_recv() {
            Ok(result) => {
                let label = job.label.clone();
                self.ai_install_job = None;
                match result {
                    Ok(last) => {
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
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                let label = job.label.clone();
                self.ai_install_job = None;
                self.refresh_ai_installs();
                self.ai_install_notice = Some(format!(
                    "Model Installer install worker ended unexpectedly: {label}"
                ));
            }
        }
        ctx.request_repaint();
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
        ui.group(|ui| {
            ui.set_min_width(400.0);
            ui.label(egui::RichText::new(title).strong());
            ui.label(note);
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
                ui.colored_label(
                    egui::Color32::from_rgb(200, 140, 40),
                    if runtime_item.is_none() && model_item.is_none() {
                        "Not installed"
                    } else {
                        "Incomplete or corrupt — install to repair"
                    },
                );
                let need_runtime = !runtime_ready;
                let runtime_available = !need_runtime || runtime_pack.https_url.is_some();
                let files = if need_runtime {
                    vec![runtime_pack.clone(), model_pack.clone()]
                } else {
                    vec![model_pack.clone()]
                };
                let can_install = !busy && self.ai_license_accepted && runtime_available;
                if ui
                    .add_enabled(
                        can_install,
                        crate::theme::CornerButton::new(format!("Install {title}")),
                    )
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
        ui.group(|ui| {
            ui.set_min_width(400.0);
            ui.label(egui::RichText::new(title).strong());
            ui.label(note);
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
                ui.colored_label(
                    egui::Color32::from_rgb(200, 140, 40),
                    if runtime_item.is_none() && model_a_item.is_none() && model_b_item.is_none() {
                        "Not installed"
                    } else {
                        "Incomplete or corrupt — install to repair"
                    },
                );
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
                let can_install = !busy && self.ai_license_accepted && runtime_available;
                if ui
                    .add_enabled(
                        can_install,
                        crate::theme::CornerButton::new(format!("Install {title}")),
                    )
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
                if let Some(job) = &self.ai_install_job {
                    ui.label(format!(
                        "Downloading {} in the background — you can close this window; you will be notified when it finishes.",
                        job.label
                    ));
                }
                ui.add_space(2.0);
                egui::Frame::group(ui.style())
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(egui::Stroke::new(
                        1.5,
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
                let mut packs = vpaint_core::ai_models::builtin_registry();
                if let Ok(path) = std::env::var("VPAINT_AI_REGISTRY")
                    && let Ok(text) = std::fs::read_to_string(path)
                {
                    vpaint_core::ai_models::apply_registry_lines(&mut packs, &text);
                }
                packs.retain(|pack| !pack.test_only);
                let filter = self.ai_models_filter;
                egui::ScrollArea::vertical()
                    .max_height(460.0)
                    .show(ui, |ui| {
                        if filter.is_none() || filter == Some(vpaint_core::ai_models::AiTask::Matte)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "Remove Background (GPU) — Recommended",
                                "gpu-sidecar",
                                "u2net-ncnn",
                                "U²-Net on Vulkan (ncnn) — fastest; falls back to CPU if needed.",
                                &mut message,
                                &mut changed,
                            );
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "Remove Background (CPU)",
                                "cpu-sidecar",
                                "u2net",
                                "U²-Net on CPU (ONNX Runtime) — works without a Vulkan GPU.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none()
                            || filter == Some(vpaint_core::ai_models::AiTask::Inpaint)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "Object Eraser (GPU) — Recommended",
                                "gpu-sidecar",
                                "migan-ncnn",
                                "MI-GAN 512x512 on Vulkan (ncnn) — fastest; falls back to CPU if needed.",
                                &mut message,
                                &mut changed,
                            );
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "Object Eraser (CPU)",
                                "cpu-sidecar",
                                "migan",
                                "MI-GAN inpainting on CPU (ONNX Runtime) — works without a Vulkan GPU.",
                                &mut message,
                                &mut changed,
                            );
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "Object Eraser — LaMa (Large Areas)",
                                "ai-sidecar",
                                "lama",
                                "LaMa FP32 ONNX (Apache-2.0) — uses Fourier convolutions for large holes and repeating structures.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none()
                            || filter == Some(vpaint_core::ai_models::AiTask::Colorize)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Colorize (GPU) — Recommended",
                                "gpu-sidecar",
                                "ddcolor-ncnn",
                                "DDColor on Vulkan (ncnn, Apache-2.0) — GPU accelerated; falls back to CPU if needed.",
                                &mut message,
                                &mut changed,
                            );
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Colorize (CPU)",
                                "colorize-sidecar",
                                "ddcolor",
                                "DDColor FP16 ONNX (Apache-2.0) on CPU via ONNX Runtime.",
                                &mut message,
                                &mut changed,
                            );
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Colorize (GPU) — Zhang 2016",
                                "gpu-sidecar",
                                "zhang2016-ncnn",
                                "Zhang 2016 ECCV16 on Vulkan (ncnn, BSD-2-Clause) — fast GPU colorization.",
                                &mut message,
                                &mut changed,
                            );
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Colorize (GPU) — DeOldify",
                                "gpu-sidecar",
                                "deoldify-ncnn",
                                "DeOldify Artistic on Vulkan (ncnn, MIT) — strong colorization.",
                                &mut message,
                                &mut changed,
                            );
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "Reference Colorize (DACoN) — CPU",
                                "dacon-sidecar",
                                "dacon-v1.1",
                                "DACoN ICCV 2025 (MIT) — copies colors from a reference image into closed anime line-art regions. Requires host python3.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none()
                            || filter == Some(vpaint_core::ai_models::AiTask::Upscale)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Super-Resolution 4× (Real-ESRGAN v3 — Fast)",
                                "ai-sidecar",
                                "realesrgan-x4v3",
                                "Real-ESRGAN general x4v3-dn50 ONNX (BSD-3-Clause) for fast 4× upscaling.",
                                &mut message,
                                &mut changed,
                            );
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Super-Resolution 2× (Real-ESRGAN x2plus)",
                                "ai-sidecar",
                                "realesrgan-x2plus",
                                "Real-ESRGAN x2plus ONNX (BSD-3-Clause) for crisp 2× upscaling.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none()
                            || filter == Some(vpaint_core::ai_models::AiTask::Segment)
                        {
                            self.ai_models_pair_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "Smart Select (MobileSAM)",
                                "ai-sidecar",
                                "mobilesam-encoder",
                                "mobilesam-decoder",
                                "MobileSAM encoder + decoder ONNX (Apache-2.0) — click foreground/background points to create a selection.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none()
                            || filter == Some(vpaint_core::ai_models::AiTask::LineArt)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Line-Art Extraction (Anime/Manga)",
                                "ai-sidecar",
                                "lineart-anime",
                                "Anime LineArt extractor ONNX (Apache-2.0) — extracts clean ink outlines for coloring workflows.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none() || filter == Some(vpaint_core::ai_models::AiTask::Depth)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Depth & Bokeh (Depth-Anything V2)",
                                "ai-sidecar",
                                "depth-anything-v2",
                                "Depth-Anything V2 Small ONNX (Apache-2.0) — generates depth maps or depth-of-field bokeh blur.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none()
                            || filter == Some(vpaint_core::ai_models::AiTask::Deblur)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Neural Deblur (NAFNet)",
                                "ai-sidecar",
                                "nafnet-deblur",
                                "NAFNet GoPro width64 ONNX (MIT) — removes motion blur and camera shake.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none()
                            || filter == Some(vpaint_core::ai_models::AiTask::FaceRestore)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Face Restore (GFPGAN v1.4)",
                                "ai-sidecar",
                                "gfpgan-v1.4",
                                "GFPGAN v1.4 ONNX (Apache-2.0) — restores degraded or low-resolution portraits.",
                                &mut message,
                                &mut changed,
                            );
                        }
                        if filter.is_none()
                            || filter == Some(vpaint_core::ai_models::AiTask::Interpolate)
                        {
                            self.ai_models_card(
                                ui,
                                &root,
                                &installed,
                                &packs,
                                "AI Frame Interpolation (RIFE v4.9)",
                                "ai-sidecar",
                                "rife-v4.9",
                                "RIFE v4.9 ONNX (MIT) — synthesizes intermediate animation frames between keyframes.",
                                &mut message,
                                &mut changed,
                            );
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
        self.ai_scan_dirty = true;
        self.trigger_ai_scan();
    }

    pub(crate) fn fill_installed_sidecar(&mut self, task: vpaint_core::ai_models::AiTask) {
        let task_model_empty = match task {
            vpaint_core::ai_models::AiTask::Inpaint => {
                self.ai_tool_state.eraser_model.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::Matte => {
                self.ai_tool_state.matte_model.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::Colorize => {
                self.ai_tool_state.colorize_model.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::ReferenceColorize => self
                .ai_tool_state
                .reference_colorize_model
                .trim()
                .is_empty(),
            vpaint_core::ai_models::AiTask::Upscale => {
                self.ai_extra_state.superres_model.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::Segment => {
                self.ai_extra_state.sam_encoder.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::LineArt => {
                self.ai_extra_state.lineart_model.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::Depth => {
                self.ai_extra_state.depth_model.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::Deblur => {
                self.ai_extra_state.deblur_model.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::FaceRestore => {
                self.ai_extra_state.face_model.trim().is_empty()
            }
            vpaint_core::ai_models::AiTask::Interpolate => {
                self.ai_extra_state.interp_model.trim().is_empty()
            }
        };
        if !self.ai_tool_state.program.trim().is_empty() && !task_model_empty {
            return;
        }
        let Ok(Some((runtime, model))) =
            vpaint_core::ai_models::resolve_pair(&self.ai_store_root, task)
        else {
            return;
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

fn install_remote_pack(
    root: &Path,
    pack: &vpaint_core::ai_models::PackManifest,
    license_accepted: bool,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<vpaint_core::ai_models::InstalledPack, String> {
    let url = pack
        .https_url
        .as_deref()
        .ok_or_else(|| format!("{} has no verified HTTPS source.", pack.id))?;
    let temp = root.join(format!(".download-{}", pack.id));
    let result = (|| {
        crate::ai_download::download_https(
            url,
            &temp,
            cancel,
            std::time::Duration::from_secs(600),
            vpaint_core::ai_models::MAX_PACK_BYTES,
        )?;
        let bytes = std::fs::read(&temp).map_err(|err| err.to_string())?;
        vpaint_core::ai_models::install_bytes(root, pack, &bytes, license_accepted, cancel)
            .map_err(|err| err.to_string())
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

pub(crate) fn validate_sidecar(program: &str, model: &str) -> Result<(), String> {
    if program.is_empty() {
        return Err("Set a local sidecar program. Nothing is downloaded.".into());
    }
    let has_shell_meta = program.contains([';', '|', '&', '\n', '\r', '\0']);
    let has_path_sep = program.contains('/') || program.contains('\\');
    let has_invalid_space =
        program.chars().any(char::is_whitespace) && (!has_path_sep || program.contains('\t'));
    if has_shell_meta || has_invalid_space {
        return Err("Sidecar program must be a path, not a shell command.".into());
    }
    let name = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program);
    let lower_name = name.to_ascii_lowercase();
    let stem = lower_name.strip_suffix(".exe").unwrap_or(&lower_name);
    if matches!(stem, "curl" | "wget" | "cargo" | "pip" | "pip3") {
        return Err(format!(
            "{name} is not a sidecar. Weights are never downloaded."
        ));
    }
    if model.trim().is_empty() {
        return Err("Set a local model path. Nothing is downloaded.".into());
    }
    let lower = model.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Err("Model path must be a local file, not a URL.".into());
    }
    Ok(())
}

fn run_sidecar(
    program: &str,
    effect: &str,
    model: &str,
    source: &Surface,
    selection: Option<&vpaint_core::Selection>,
    device: &str,
    timeout: Duration,
) -> Result<Surface, String> {
    validate_sidecar(program, model)?;
    let dir = std::env::temp_dir().join(format!("vpaint-ai-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let input = dir.join(format!("{effect}-in.png"));
    let output = dir.join(format!("{effect}-out.png"));
    if effect == "inpaint" && selection.is_none() {
        return Err("Object Eraser needs a selection. Nothing was erased.".into());
    }
    let mask_file = dir.join(format!("{effect}-mask.png"));
    let _ = std::fs::remove_file(&output);
    write_png(&input, source)?;
    let mask_path = if effect == "inpaint" {
        write_mask(&mask_file, source.width(), source.height(), selection)?;
        Some(mask_file.as_path())
    } else {
        None
    };
    let args = sidecar_args_with_device(
        effect,
        &input,
        &output,
        Path::new(model.trim()),
        mask_path,
        device,
    );
    let mut cmd = Command::new(program);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Could not start sidecar: {err}"))?;
    let started = Instant::now();
    loop {
        if started.elapsed() > timeout {
            let _ = child.kill();
            return Err("Sidecar timed out.".into());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => {
                return Err(format!(
                    "Sidecar failed ({status}). No AI result was invented."
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(err) => return Err(err.to_string()),
        }
    }
    let loaded = vpaint_io::load_image(&output).map_err(|err| format!("Sidecar output: {err}"))?;
    if loaded.width() != source.width() || loaded.height() != source.height() {
        return Err("Sidecar output size does not match the layer.".into());
    }
    Ok(loaded.active_layer().surface.clone())
}

fn write_mask(
    path: &Path,
    width: u32,
    height: u32,
    selection: Option<&vpaint_core::Selection>,
) -> Result<(), String> {
    let mut mask = Surface::transparent(width, height);
    for y in 0..height {
        for x in 0..width {
            let coverage = selection
                .map(|selection| selection.coverage(vpaint_core::Point::new(x as i32, y as i32)))
                .unwrap_or(0);
            mask.set(
                vpaint_core::Point::new(x as i32, y as i32),
                vpaint_core::Rgba8::new(coverage, coverage, coverage, 255),
            );
        }
    }
    write_png(path, &mask)
}

pub(crate) fn write_png(path: &Path, source: &Surface) -> Result<(), String> {
    let mut doc = vpaint_core::Document::new(source.width(), source.height());
    doc.active_layer_mut().surface = source.clone();
    vpaint_io::save_image(&doc, path).map_err(|err| err.to_string())
}

pub(crate) fn sidecar_args(
    effect: &str,
    input: &Path,
    output: &Path,
    model: &Path,
    mask: Option<&Path>,
) -> Vec<String> {
    sidecar_args_with_device(effect, input, output, model, mask, "auto")
}

pub(crate) fn sidecar_args_with_device(
    effect: &str,
    input: &Path,
    output: &Path,
    model: &Path,
    mask: Option<&Path>,
    device: &str,
) -> Vec<String> {
    let mut args = vec![
        "--effect".into(),
        effect.into(),
        "--input".into(),
        input.display().to_string(),
        "--output".into(),
        output.display().to_string(),
        "--model".into(),
        model.display().to_string(),
        "--device".into(),
        match device {
            "gpu" | "cpu" => device,
            _ => "auto",
        }
        .into(),
    ];
    if effect == "inpaint" {
        let Some(mask) = mask else {
            return Vec::new();
        };
        args.push("--mask".into());
        args.push(mask.display().to_string());
        args.push("--mask-polarity".into());
        args.push("erase".into());
        args.push("--mask-channel".into());
        args.push("luma".into());
    }
    args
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
        let sidecar_bin = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("target/release/vpaint-ai-sidecar");
        if !sidecar_bin.is_file() {
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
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
}
