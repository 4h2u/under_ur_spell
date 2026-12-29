//! Optional external colorization. No weights are bundled or downloaded.
//!
//! The editor writes a temporary PNG, runs a user-configured command, and
//! imports the output. DDColor, DeOldify, Zhang 2016 and ColTran are command
//! presets only. Their licenses and weights stay with the user.

#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AiPreset {
    Custom,
    DdColor,
    DeOldify,
    Zhang2016,
    ColTran,
}

impl Default for AiPreset {
    fn default() -> Self {
        Self::Custom
    }
}

impl AiPreset {
    pub(crate) const ALL: [Self; 5] = [
        Self::Custom,
        Self::DdColor,
        Self::DeOldify,
        Self::Zhang2016,
        Self::ColTran,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Custom => "Custom command",
            Self::DdColor => "DDColor",
            Self::DeOldify => "DeOldify",
            Self::Zhang2016 => "Zhang 2016",
            Self::ColTran => "ColTran",
        }
    }

    pub(crate) const fn note(self) -> &'static str {
        match self {
            Self::Custom => "Your program. Weights are never downloaded.",
            Self::DdColor => "Apache-2.0 upstream. Supply your own weights and command.",
            Self::DeOldify => "MIT upstream. Supply your own weights. Not linked.",
            Self::Zhang2016 => "Research colorization. Supply a local script and checkpoint.",
            Self::ColTran => "Apache-2.0 research code. Supply a local checkpoint.",
        }
    }

    pub(crate) const fn default_args(self) -> &'static str {
        match self {
            Self::Custom => "{input} {output}",
            Self::DdColor => "--input {input} --output {output} --model {model}",
            Self::DeOldify => "--input {input} --output {output} --weights {model}",
            Self::Zhang2016 => "--input {input} --output {output} --model {model}",
            Self::ColTran => "--input {input} --output {output} --model {model}",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExternalColorizeSpec {
    pub(crate) program: String,
    pub(crate) args: String,
    pub(crate) model: String,
    pub(crate) timeout: Duration,
}

pub(crate) use vpaint_ai::colorize::{
    DaconDaemonSlot, apply_colorize_settings, build_arguments, lerp_u8, new_dacon_daemon_slot,
    run_command, run_dacon_with_daemon, validate_program,
};
#[cfg(test)]
pub(crate) use vpaint_ai::colorize::{parse_dacon_response, srgb_to_lab};

#[derive(Clone, Debug)]
pub(crate) struct AiJobOutcome {
    pub(crate) output: PathBuf,
    pub(crate) note: Option<String>,
}

pub(crate) struct AiJob {
    cancel: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<AiJobOutcome, String>>>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl AiJob {
    pub(crate) fn spawn(
        program: String,
        args: Vec<String>,
        output: PathBuf,
        timeout: Duration,
    ) -> Result<Self, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let result = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&result);
        let join = std::thread::Builder::new()
            .name("vpaint-ai-colorize".to_owned())
            .spawn(move || {
                let outcome = run_command(&program, &args, timeout, &flag)
                    .map(|()| AiJobOutcome { output, note: None });
                *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(outcome);
            })
            .map_err(|error| format!("Could not start the colorizer thread: {error}"))?;
        Ok(Self {
            cancel,
            result,
            join: Some(join),
        })
    }

    pub(crate) fn spawn_dacon(
        daemon_slot: DaconDaemonSlot,
        program: String,
        model: String,
        input: PathBuf,
        reference: PathBuf,
        output: PathBuf,
        timeout: Duration,
    ) -> Result<Self, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let result = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&result);
        let join = std::thread::Builder::new()
            .name("vpaint-dacon-colorize".to_owned())
            .spawn(move || {
                let outcome = run_dacon_with_daemon(
                    &daemon_slot,
                    &program,
                    &model,
                    &input,
                    &reference,
                    &output,
                    timeout,
                    &flag,
                )
                .map(|note| AiJobOutcome { output, note });
                *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(outcome);
            })
            .map_err(|error| format!("Could not start the DACoN colorizer thread: {error}"))?;
        Ok(Self {
            cancel,
            result,
            join: Some(join),
        })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn poll(&self) -> Option<Result<AiJobOutcome, String>> {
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

impl Drop for AiJob {
    fn drop(&mut self) {
        self.cancel();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub(crate) fn colorize_target_current(
    captured_session_id: u64,
    captured_layer: u64,
    current_session_id: u64,
    current_layer: u64,
) -> bool {
    captured_session_id == current_session_id && captured_layer == current_layer
}

impl crate::app::EditorApp {
    pub(crate) fn open_ai_colorize_dialog(&mut self) {
        if self.active_is_group() {
            self.status = "External colorization needs a bitmap layer.".to_owned();
            return;
        }
        self.show_ai_colorize_dialog = true;
    }

    fn reference_colorize_installed(&self) -> bool {
        let installed =
            vpaint_core::ai_models::list_installed(&self.ai_store_root).unwrap_or_default();
        installed.iter().any(|pack| pack.id == "dacon-sidecar")
            && installed.iter().any(|pack| pack.id == "dacon-v1.1")
    }

    fn colorize_model_choices(&self) -> Vec<(String, String, String)> {
        let installed =
            vpaint_core::ai_models::list_installed(&self.ai_store_root).unwrap_or_default();
        let registry = vpaint_core::ai_models::builtin_registry();
        let mut choices = Vec::new();
        for model in installed.iter().filter(|pack| {
            pack.kind == vpaint_core::ai_models::PackKind::Model
                && pack.task == Some(vpaint_core::ai_models::AiTask::Colorize)
        }) {
            let Some(manifest) = registry.iter().find(|pack| pack.id == model.id) else {
                continue;
            };
            let Some(runtime_id) = manifest.runtime_id else {
                continue;
            };
            let runtime_path = installed
                .iter()
                .find(|pack| pack.id == runtime_id)
                .or_else(|| installed.iter().find(|pack| pack.id == "ai-sidecar"))
                .map(|pack| pack.path.clone())
                .or_else(|| {
                    if vpaint_core::ai_models::bundled_sidecar_satisfies(runtime_id)
                        || vpaint_core::ai_models::bundled_sidecar_satisfies("ai-sidecar")
                    {
                        vpaint_core::ai_models::bundled_sidecar_path()
                    } else {
                        None
                    }
                });
            let Some(runtime_path) = runtime_path else {
                continue;
            };
            let specs = manifest.storage_and_memory_label();
            let label = if specs.is_empty() {
                colorize_model_label(&model.id).to_owned()
            } else {
                format!("{} ({specs})", colorize_model_label(&model.id))
            };
            choices.push((
                label,
                runtime_path.display().to_string(),
                model.path.display().to_string(),
            ));
        }
        choices
    }

    fn sync_colorize_runtime_to_model(&mut self) {
        let model = self.ai_tool_state.colorize_model.trim().to_owned();
        if model.is_empty() {
            return;
        }
        let choices = self.colorize_model_choices();
        if let Some((_, runtime, _)) = choices.iter().find(|(_, _, m)| m == &model) {
            if self.ai_tool_state.program.trim() != runtime {
                self.ai_tool_state.program = runtime.clone();
            }
        }
    }

    pub(crate) fn show_ai_colorize_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_ai_colorize_dialog {
            return;
        }
        self.fill_installed_sidecar(vpaint_core::ai_models::AiTask::Colorize);
        self.sync_colorize_runtime_to_model();
        let mut cancel_job = false;
        let mut reset = false;
        let mut open_models = false;
        let mut open_reference = false;
        let has_installed_pack = !self.ai_tool_state.program.trim().is_empty()
            && !self.ai_tool_state.colorize_model.trim().is_empty();
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "AI Colorize",
            "vpaint_ai_colorize_dialog",
            |ui| {
                ui.set_min_width(460.0);
                if has_installed_pack {
                    ui.label("Ready: AI Colorize.");
                } else {
                    ui.label(
                        "AI Colorize pack is not installed. Install it in Model Installer (one-click).",
                    );
                    self.ai_recommended_install_ui(
                        ui,
                        vpaint_core::ai_models::AiTask::Colorize,
                        "AI Colorize",
                    );
                }
                let choices = self.colorize_model_choices();
                let dacon_installed = self.reference_colorize_installed();
                let selected = choices
                    .iter()
                    .find(|(_, _, model)| model == self.ai_tool_state.colorize_model.trim())
                    .map(|(label, _, _)| label.clone())
                    .unwrap_or_else(|| "No model installed".to_owned());
                ui.horizontal(|ui| {
                    ui.label("Model:");
                    egui::ComboBox::from_id_salt("vpaint_ai_colorize_model_choice")
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for (label, runtime, model) in &choices {
                                if crate::theme::selectable_value(
                                    ui,
                                    &mut self.ai_tool_state.colorize_model,
                                    model.clone(),
                                    label,
                                )
                                .changed()
                                {
                                    self.ai_tool_state.program = runtime.clone();
                                    self.ai_colorize_status =
                                        format!("Using {label} for AI Colorize.");
                                }
                            }
                            if dacon_installed {
                                ui.separator();
                                if ui
                                    .selectable_label(false, "Reference Colorize (DACoN)…")
                                    .clicked()
                                {
                                    open_reference = true;
                                }
                            }
                        });
                    if crate::theme::button(ui, "Model Installer…").clicked() {
                        open_models = true;
                    }
                });
                if dacon_installed {
                    ui.colored_label(
                        egui::Color32::from_rgb(110, 190, 130),
                        "Reference Colorize (DACoN) installed — separate reference-image workflow.",
                    );
                } else if choices.len() <= 1 {
                    ui.label("Only one colorizer is installed. Use Model Installer… to add Zhang 2016 or DeOldify.");
                }
                ui.separator();
                ui.label("Color settings");
                let mut strength_percent = self.ai_colorize_color_strength * 100.0;
                if ui
                    .add(
                        egui::Slider::new(&mut strength_percent, 0.0..=200.0)
                            .text("Color strength")
                            .suffix("%")
                            .fixed_decimals(0),
                    )
                    .on_hover_text("0 % = grayscale, 100 % = model output, 200 % = twice the color")
                    .changed()
                {
                    self.ai_colorize_color_strength = strength_percent / 100.0;
                    self.settings_dirty = true;
                }
                let mut blend_percent = self.ai_colorize_original_blend * 100.0;
                if ui
                    .add(
                        egui::Slider::new(&mut blend_percent, 0.0..=100.0)
                            .text("Blend with original")
                            .suffix("%")
                            .fixed_decimals(0),
                    )
                    .on_hover_text("0 % = full colorization, 100 % = keep the original image")
                    .changed()
                {
                    self.ai_colorize_original_blend = blend_percent / 100.0;
                    self.settings_dirty = true;
                }
                if ui
                    .checkbox(
                        &mut self.ai_colorize_neutralize_cast,
                        "Neutralize color cast",
                    )
                    .on_hover_text("Subtract the average Lab a/b cast from the colorized result")
                    .changed()
                {
                    self.settings_dirty = true;
                }
                if crate::theme::button(ui, "Reference Colorize (DACoN)…").clicked() {
                    open_reference = true;
                }
                ui.add_space(4.0);
                egui::CollapsingHeader::new("Advanced: Custom External Command")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label("Optional external program. Only used when the AI Colorize pack is not installed.");
                        ui.horizontal(|ui| {
                            ui.label("Preset:");
                            for preset in AiPreset::ALL {
                                if crate::theme::selectable(
                                    ui,
                                    self.ai_colorize_preset == preset,
                                    preset.label(),
                                )
                                .clicked()
                                {
                                    self.ai_colorize_preset = preset;
                                    if preset != AiPreset::Custom {
                                        self.ai_colorize_args = preset.default_args().to_owned();
                                    }
                                    self.settings_dirty = true;
                                }
                            }
                        });
                        ui.label(self.ai_colorize_preset.note());
                        ui.horizontal(|ui| {
                            ui.label("Program:");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.ai_colorize_program)
                                        .hint_text("python"),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Arguments:");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.ai_colorize_args)
                                        .hint_text("{input} {output}"),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Model path:");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.ai_colorize_model)
                                        .hint_text("/path/to/weights"),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                        });
                    });
                ui.label(&self.ai_colorize_status);
                let busy = self.is_ai_job_running();
                if busy && crate::theme::button(ui, "Cancel job").clicked() {
                    cancel_job = true;
                }
                match crate::effects::effect_dialog_buttons_with_apply(ui, !busy) {
                    crate::effects::EffectDialogClick::Reset => {
                        reset = true;
                        (false, false)
                    }
                    crate::effects::EffectDialogClick::Apply => (true, false),
                    crate::effects::EffectDialogClick::Cancel => (false, true),
                    crate::effects::EffectDialogClick::None => (false, false),
                }
            },
        );
        if open_models {
            self.show_ai_colorize_dialog = false;
            self.open_ai_models_dialog_for(Some(vpaint_core::ai_models::AiTask::Colorize));
        }
        if open_reference {
            self.show_ai_colorize_dialog = false;
            self.show_reference_colorize_dialog = true;
        }
        if reset {
            self.ai_colorize_preset = AiPreset::Custom;
            self.ai_colorize_program.clear();
            self.ai_colorize_args = AiPreset::Custom.default_args().to_owned();
            self.ai_colorize_model.clear();
            self.ai_colorize_color_strength = 1.0;
            self.ai_colorize_original_blend = 0.0;
            self.ai_colorize_neutralize_cast = false;
            self.settings_dirty = true;
        }
        if apply {
            self.start_ai_colorize();
        }
        if cancel_job {
            self.cancel_active_ai_job();
        }
        if close {
            self.show_ai_colorize_dialog = false;
        }
    }

    pub(crate) fn poll_ai_colorize(&mut self, ctx: &egui::Context) {
        let Some(job) = self.ai_job.take() else {
            return;
        };
        match job.poll() {
            None => {
                self.ai_job = Some(job);
                ctx.request_repaint_after(Duration::from_millis(120));
            }
            Some(Ok(outcome)) => {
                self.ai_colorize_started = None;
                self.finish_ai_colorize(&outcome.output, outcome.note.as_deref());
                ctx.request_repaint();
            }
            Some(Err(error)) => {
                self.ai_colorize_started = None;
                self.cleanup_ai_dir();
                if error.to_ascii_lowercase().contains("cancel") {
                    self.error = None;
                    self.ai_colorize_status = format!("{} cancelled.", self.ai_colorize_job_label);
                    self.status = self.ai_colorize_status.clone();
                } else {
                    self.error = Some(error);
                    self.ai_colorize_status = "External colorizer failed.".to_owned();
                }
                ctx.request_repaint();
            }
        }
    }

    pub(crate) fn shutdown_ai_colorize(&mut self) {
        if let Some(job) = self.ai_job.take() {
            job.shutdown();
        }
        self.ai_colorize_started = None;
        if let Ok(mut guard) = self.dacon_daemon.lock() {
            guard.take();
        }
        self.cleanup_ai_dir();
    }

    fn cleanup_ai_dir(&mut self) {
        if let Some(dir) = self.ai_colorize_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn ai_target_current(&self) -> bool {
        colorize_target_current(
            self.ai_target_session_id,
            self.ai_target_layer,
            self.active_session_id,
            self.doc.active_layer().id,
        )
    }

    fn sync_reference_colorize_runtime(&mut self) {
        match vpaint_core::ai_models::resolve_pair(
            &self.ai_store_root,
            vpaint_core::ai_models::AiTask::ReferenceColorize,
        ) {
            Ok(Some((runtime, model))) => {
                self.ai_tool_state.program = runtime.display().to_string();
                self.ai_tool_state.reference_colorize_model = model.display().to_string();
            }
            Ok(None) => {
                self.ai_tool_state.reference_colorize_model.clear();
            }
            Err(_) => {}
        }
    }

    pub(crate) fn show_reference_colorize_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_reference_colorize_dialog {
            return;
        }
        self.fill_installed_sidecar(vpaint_core::ai_models::AiTask::ReferenceColorize);
        self.sync_reference_colorize_runtime();
        let mut open_models = false;
        let mut cancel_job = false;
        let mut reset = false;
        let ready_pack = !self.ai_tool_state.program.trim().is_empty()
            && !self
                .ai_tool_state
                .reference_colorize_model
                .trim()
                .is_empty();
        let has_reference = self.reference_image.is_some();
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "Reference Colorize (DACoN)",
            "vpaint_ai_reference_colorize_dialog",
            |ui| {
                ui.set_min_width(460.0);
                self.effect_layer_caption(ui);
                ui.separator();
                ui.label(
                    "DACoN copies colors from a colored reference image into closed line-art regions. Close line gaps for reliable regions; output is a machine-colored approximation.",
                );
                ui.colored_label(
                    egui::Color32::from_rgb(210, 160, 70),
                    "This is CPU processing and can take a while (tens of seconds for small images; large images or high detail can take minutes). Keep vpaint open while it runs.",
                );
                ui.label(
                    "Accuracy limits: hair strands, hatching/shading, and solid-black eyes are not recognized as color regions. Use clean, closed, mostly unshaded line art and a reference with a matching pose/style; manually paint such details afterward.",
                );
                if ready_pack {
                    ui.label("Ready: DACoN reference colorizer (persistent daemon; auto GPU/CPU).");
                } else {
                    ui.colored_label(
                        egui::Color32::from_rgb(200, 140, 40),
                        "Reference Colorize pack is not installed.",
                    );
                    self.ai_recommended_install_ui(
                        ui,
                        vpaint_core::ai_models::AiTask::ReferenceColorize,
                        "Reference Colorize (DACoN)",
                    );
                    if crate::theme::button(ui, "Model Installer…").clicked() {
                        open_models = true;
                    }
                }
                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "Choose reference image…").clicked() {
                        self.open_dialog(crate::app::FileDialog::ReferenceImage);
                    }
                });
                match &self.reference_image {
                    Some(path) => ui.label(format!("Reference: {}", path.display())),
                    None => ui.colored_label(
                        egui::Color32::from_rgb(220, 150, 50),
                        "No reference image selected — choose one above.",
                    ),
                };
                ui.label("Target: active line-art layer.");
                if self.is_ai_job_running() {
                    ui.label(format!("Running: {}", self.ai_colorize_status));
                    if crate::theme::button(ui, "Cancel job").clicked() {
                        cancel_job = true;
                    }
                } else {
                    ui.label(&self.ai_colorize_status);
                }
                let busy = self.is_ai_job_running();
                match crate::effects::effect_dialog_buttons_with_apply(
                    ui,
                    ready_pack && has_reference && !busy,
                ) {
                    crate::effects::EffectDialogClick::Reset => {
                        reset = true;
                        (false, false)
                    }
                    crate::effects::EffectDialogClick::Apply => (true, false),
                    crate::effects::EffectDialogClick::Cancel => (false, true),
                    crate::effects::EffectDialogClick::None => (false, false),
                }
            },
        );
        if cancel_job {
            self.cancel_active_ai_job();
        }
        if open_models {
            self.show_reference_colorize_dialog = false;
            self.open_ai_models_dialog_for(Some(vpaint_core::ai_models::AiTask::Colorize));
        } else if apply {
            self.start_reference_colorize();
        } else if reset {
            self.reference_image = None;
            self.ai_colorize_status = "Reference cleared.".to_owned();
        } else if close {
            self.show_reference_colorize_dialog = false;
        }
    }

    fn start_reference_colorize(&mut self) {
        if let Err(msg) = self.ensure_can_start_ai_job() {
            self.error = Some(msg.clone());
            self.status = msg;
            return;
        }
        if self.active_is_group() {
            self.error = Some("Reference colorize needs a bitmap layer.".into());
            return;
        }
        let Some(reference) = self.reference_image.clone() else {
            self.error = Some("Choose a reference image first.".into());
            return;
        };
        if !reference.is_file() {
            self.error = Some(format!(
                "Reference image not found: {}",
                reference.display()
            ));
            return;
        }
        self.sync_reference_colorize_runtime();
        let program = self.ai_tool_state.program.trim().to_owned();
        let model = self
            .ai_tool_state
            .reference_colorize_model
            .trim()
            .to_owned();
        if program.is_empty() || model.is_empty() {
            self.error =
                Some("Install Reference Colorize (DACoN) in Model Installer first.".into());
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "vpaint-dacon-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.error = Some(format!("Reference colorize temp folder: {error}"));
            return;
        }
        let input = dir.join("input.png");
        let output = dir.join("output.png");
        let source = vpaint_core::Document::from_surface(
            self.doc.active_layer().surface.clone(),
            "DACoN input",
        );
        if let Err(error) = vpaint_io::save_image(&source, &input) {
            self.error = Some(format!("Reference colorize input: {error:#}"));
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        self.ai_colorize_dir = Some(dir);
        self.ai_target_session_id = self.active_session_id;
        self.ai_target_layer = self.doc.active_layer().id;
        self.ai_colorize_job_label = "Reference Colorize (DACoN)".to_owned();
        let warm = self
            .dacon_daemon
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|d| d.device_label().to_owned()));
        self.ai_colorize_status = match warm {
            Some(dev) => format!("Running DACoN reference colorizer ({dev}, warm)…"),
            None => "Starting DACoN reference colorizer (auto GPU/CPU)…".to_owned(),
        };
        self.error = None;
        match AiJob::spawn_dacon(
            Arc::clone(&self.dacon_daemon),
            program,
            model,
            input,
            reference,
            output,
            std::time::Duration::from_secs(600),
        ) {
            Ok(job) => {
                self.ai_job = Some(job);
                self.ai_colorize_started = Some(std::time::Instant::now());
            }
            Err(error) => {
                self.cleanup_ai_dir();
                self.error = Some(error);
                self.ai_colorize_status = "Reference colorizer failed to start.".to_owned();
            }
        }
    }

    fn start_ai_colorize(&mut self) {
        if let Err(msg) = self.ensure_can_start_ai_job() {
            self.error = Some(msg.clone());
            self.status = msg;
            return;
        }
        if self.active_is_group() {
            self.status = "External colorization needs a bitmap layer.".to_owned();
            return;
        }
        self.sync_colorize_runtime_to_model();
        let spec = if !self.ai_tool_state.program.trim().is_empty()
            && !self.ai_tool_state.colorize_model.trim().is_empty()
        {
            ExternalColorizeSpec {
                program: self.ai_tool_state.program.clone(),
                args: vpaint_ai::colorize::INSTALLED_COLORIZE_ARGS.to_owned(),
                model: self.ai_tool_state.colorize_model.clone(),
                timeout: std::time::Duration::from_secs(120),
            }
        } else {
            ExternalColorizeSpec {
                program: self.ai_colorize_program.clone(),
                args: self.ai_colorize_args.clone(),
                model: self.ai_colorize_model.clone(),
                timeout: std::time::Duration::from_secs(120),
            }
        };
        if spec.program.trim().is_empty() {
            self.error = Some(
                "Install AI Colorize in Model Installer…, or expand Advanced to set a custom external command."
                    .to_owned(),
            );
            return;
        }
        if let Err(error) = validate_program(&spec.program) {
            self.error = Some(error);
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "vpaint-ai-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.error = Some(format!("Colorize temp folder: {error}"));
            return;
        }
        let input = dir.join("input.png");
        let output = dir.join("output.png");
        let source = vpaint_core::Document::from_surface(
            self.doc.active_layer().surface.clone(),
            "AI input",
        );
        if let Err(error) = vpaint_io::save_image(&source, &input) {
            self.error = Some(format!("Colorize input: {error:#}"));
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let args = match build_arguments(&spec.args, &input, &output, &spec.model) {
            Ok(args) => args,
            Err(error) => {
                self.error = Some(error);
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
        };
        self.ai_colorize_dir = Some(dir);
        self.ai_target_session_id = self.active_session_id;
        self.ai_target_layer = self.doc.active_layer().id;
        self.ai_colorize_job_label = "AI Colorize".to_owned();
        self.ai_colorize_status = "Running external colorizer…".to_owned();
        self.error = None;
        match AiJob::spawn(spec.program, args, output, spec.timeout) {
            Ok(job) => {
                self.ai_job = Some(job);
                self.ai_colorize_started = Some(std::time::Instant::now());
            }
            Err(error) => {
                self.cleanup_ai_dir();
                self.error = Some(error);
                self.ai_colorize_status = "External colorizer failed to start.".to_owned();
            }
        }
    }

    fn finish_ai_colorize(&mut self, path: &std::path::Path, note: Option<&str>) {
        if !self.ai_target_current() || self.active_is_group() {
            self.cleanup_ai_dir();
            self.ai_colorize_status =
                "External colorize discarded: the document or layer changed.".to_owned();
            self.status = self.ai_colorize_status.clone();
            return;
        }
        let loaded = vpaint_io::load_image(path);
        self.cleanup_ai_dir();
        let document = match loaded {
            Ok(document) => document,
            Err(error) => {
                self.error = Some(format!("Colorize output: {error:#}"));
                self.ai_colorize_status = "External colorizer failed.".to_owned();
                return;
            }
        };
        let mut surface = document.active_layer().surface.clone();
        let source = self.doc.active_layer().surface.clone();
        if surface.width() != source.width() || surface.height() != source.height() {
            self.error = Some("Colorize output size does not match the layer.".to_owned());
            return;
        }
        apply_colorize_settings(
            &mut surface,
            &source,
            self.ai_colorize_color_strength,
            self.ai_colorize_original_blend,
            self.ai_colorize_neutralize_cast,
        );
        let selection = self
            .doc
            .selection()
            .map(|selection| selection.mask().to_vec());
        for (index, pixel) in surface.pixels_mut().iter_mut().enumerate() {
            let original = source.pixels()[index];
            pixel.a = original.a;
            if let Some(mask) = selection.as_ref() {
                let coverage = f32::from(mask.get(index).copied().unwrap_or(255)) / 255.0;
                pixel.r = lerp_u8(original.r, pixel.r, coverage);
                pixel.g = lerp_u8(original.g, pixel.g, coverage);
                pixel.b = lerp_u8(original.b, pixel.b, coverage);
            }
        }
        if surface.pixels() == source.pixels() {
            self.status = "External colorize: no change.".to_owned();
            self.ai_colorize_status = "Finished with no pixel change.".to_owned();
            return;
        }
        self.record_before_labeled("External colorize");
        self.doc.active_layer_mut().surface = surface;
        self.dirty = true;
        self.gpu_dirty = true;
        self.error = None;
        if let Some(note) = note {
            self.ai_colorize_status = format!("Colorize applied ({note}).");
            self.status = format!("Colorize applied ({note})");
        } else {
            self.ai_colorize_status = "External colorize applied.".to_owned();
            self.status = "External colorize applied".to_owned();
        }
    }
}

fn colorize_model_label(id: &str) -> &str {
    match id {
        "ddcolor" | "ddcolor-ncnn" | "ddcolor-fp32" => "DDColor",
        "zhang2016" | "zhang2016-ncnn" => "Zhang 2016",
        "deoldify" | "deoldify-ncnn" => "DeOldify",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_do_not_download_and_name_the_four_models() {
        let labels: Vec<_> = AiPreset::ALL.iter().map(|preset| preset.label()).collect();
        assert!(labels.contains(&"DDColor"));
        assert!(labels.contains(&"DeOldify"));
        assert!(labels.contains(&"Zhang 2016"));
        assert!(labels.contains(&"ColTran"));
        for preset in AiPreset::ALL {
            assert!(!preset.note().to_ascii_lowercase().contains("will download"));
            assert!(preset.default_args().contains("{input}"));
            assert!(preset.default_args().contains("{output}"));
        }
    }

    #[test]
    fn arguments_substitute_paths_and_reject_a_missing_model() {
        let input = Path::new("/tmp/in.png");
        let output = Path::new("/tmp/out.png");
        let args = build_arguments(
            "--input {input} --output {output} --model {model}",
            input,
            output,
            "/weights/ddcolor.pt",
        )
        .expect("args");
        assert_eq!(
            args,
            vec![
                "--input",
                "/tmp/in.png",
                "--output",
                "/tmp/out.png",
                "--model",
                "/weights/ddcolor.pt"
            ]
        );
        let spaced = build_arguments(
            "--model {model} --input {input} --output {output}",
            Path::new("/tmp/in file.png"),
            Path::new("/tmp/out file.png"),
            "/weights/My Model.pt",
        )
        .expect("spaced");
        assert_eq!(
            spaced,
            vec![
                "--model",
                "/weights/My Model.pt",
                "--input",
                "/tmp/in file.png",
                "--output",
                "/tmp/out file.png"
            ]
        );
        assert!(colorize_target_current(0, 4, 0, 4));
        assert!(!colorize_target_current(0, 4, 1, 4));
        assert!(build_arguments("{input}", input, output, "").is_err());
        assert!(build_arguments("{input} {output} {model}", input, output, "  ").is_err());
        assert!(validate_program("").is_err());
        assert!(validate_program("python").is_ok());
    }

    #[test]
    fn sync_colorize_runtime_switches_from_cpu_to_gpu_model_runtime() {
        let root = std::env::temp_dir().join(format!(
            "vpaint-colorize-sync-{}-{}",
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
        let mut app = crate::app::EditorApp::test_new(vpaint_core::Document::new(2, 2));
        app.ai_store_root = root.clone();
        app.ai_tool_state.program = "/old/cpu-sidecar".into();
        app.ai_tool_state.colorize_model = root
            .join("models/test-ddcolor/0.0.0-test/model.bin")
            .display()
            .to_string();
        app.sync_colorize_runtime_to_model();
        assert!(app.ai_tool_state.program.contains("runtime.bin"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn colorize_settings_apply_strength_blend_and_neutralize() {
        use vpaint_core::{Rgba8, Surface};
        let source = Surface::new(2, 1, Rgba8::new(10, 20, 30, 200));
        let mut colorized = Surface::new(2, 1, Rgba8::new(220, 80, 50, 255));
        apply_colorize_settings(&mut colorized, &source, 0.0, 0.0, false);
        let gray = colorized.pixels()[0];
        assert_eq!((gray.r, gray.g, gray.b), (gray.r, gray.r, gray.r));
        assert_eq!(gray.a, 200, "original alpha is preserved");
        let mut blended = Surface::new(2, 1, Rgba8::new(220, 80, 50, 255));
        apply_colorize_settings(&mut blended, &source, 1.0, 1.0, false);
        assert_eq!(blended.pixels()[0], source.pixels()[0]);
        let mut neutral = Surface::new(2, 1, Rgba8::new(220, 80, 50, 255));
        apply_colorize_settings(&mut neutral, &source, 1.0, 0.0, true);
        let (_, a, b) = srgb_to_lab([
            neutral.pixels()[0].r,
            neutral.pixels()[0].g,
            neutral.pixels()[0].b,
        ]);
        assert!(a.abs() < 1.0 && b.abs() < 1.0, "a={a} b={b}");
    }

    #[test]
    fn missing_program_fails_without_panicking() {
        let error = run_command(
            "/no/such/vpaint-colorizer",
            &[],
            Duration::from_secs(1),
            &AtomicBool::new(false),
        )
        .expect_err("missing");
        assert!(error.contains("Could not start"));
    }

    #[test]
    fn parse_dacon_response_formats_gpu_cpu_and_errors() {
        let gpu = serde_json::json!({
            "ok": true,
            "device": "cuda",
            "gpu_used": true,
            "elapsed_ms": 420,
            "ref_cached": false
        });
        assert_eq!(
            parse_dacon_response(&gpu, "cpu", false).unwrap(),
            "GPU (cuda), 420 ms"
        );

        let cpu_cached = serde_json::json!({
            "ok": true,
            "device": "cpu",
            "gpu_used": false,
            "amp": "bf16",
            "elapsed_ms": 2350,
            "ref_cached": true
        });
        assert_eq!(
            parse_dacon_response(&cpu_cached, "cpu", false).unwrap(),
            "CPU (bf16), 2.4s, ref cached"
        );

        let failed = serde_json::json!({
            "ok": false,
            "error": "no closed regions"
        });
        assert_eq!(
            parse_dacon_response(&failed, "cpu", false).unwrap_err(),
            "no closed regions"
        );
    }
}
