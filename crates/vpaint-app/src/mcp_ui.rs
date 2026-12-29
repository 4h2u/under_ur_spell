//! Editor UI for managing user-editable MCP Workchains (`MCP → Workchains…`).
//!
//! Reads and writes the shared [`vpaint_headless::workflow`] directory so any
//! Workchain saved here is immediately visible to `vpaint --mcp` (`prompts/list`,
//! `list_workflows`, and `batch_apply`).

use std::path::{Path, PathBuf};

use eframe::egui;
use serde_json::{Value, json};
use vpaint_core::EffectSpec;
use vpaint_core::ai_models::{PackKind, builtin_registry};
use vpaint_headless::{
    ALL_AI_EFFECT_NAMES, AiEffectKind, ChainStep, WORKFLOW_VERSION, Workflow,
    default_workflows_dir, delete_workflow, effect_name, list_workflows, parse_step_value,
    save_workflow, slugify_workflow_id, validate_workflow,
};

use crate::app::EditorApp;

/// Ready-to-paste MCP client configuration JSON for Claude Desktop / Cursor / Codex / Antigravity.
pub(crate) const MCP_CLIENT_CONFIG_JSON: &str =
    r#"{"mcpServers":{"vpaint":{"command":"vpaint","args":["--mcp"]}}}"#;

/// Persistent UI state for the `MCP Workchains` dialog.
#[derive(Clone, Debug)]
pub(crate) struct McpWorkchainState {
    pub(crate) workflows: Vec<Workflow>,
    pub(crate) selected_id: Option<String>,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) steps: Vec<String>,
    pub(crate) classical_filter: String,
    pub(crate) selected_classical_idx: usize,
    pub(crate) selected_ai_idx: usize,
    pub(crate) selected_ai_model: String,
    pub(crate) notice: Option<(bool, String)>,
}

impl Default for McpWorkchainState {
    fn default() -> Self {
        Self {
            workflows: Vec::new(),
            selected_id: None,
            name: "My Workchain".to_owned(),
            description: String::new(),
            steps: Vec::new(),
            classical_filter: String::new(),
            selected_classical_idx: 0,
            selected_ai_idx: 0,
            selected_ai_model: String::new(),
            notice: None,
        }
    }
}

impl McpWorkchainState {
    /// Refreshes the cached list of saved Workchains from `dir`.
    pub(crate) fn refresh_from_dir(&mut self, dir: &Path) {
        self.workflows = list_workflows(dir);
        if let Some(sel) = &self.selected_id
            && !self.workflows.iter().any(|w| &w.id == sel)
        {
            self.selected_id = None;
        }
    }

    /// Starts a fresh, unsaved Workchain in the editor.
    pub(crate) fn new_workchain(&mut self) {
        self.selected_id = None;
        self.name = "My Workchain".to_owned();
        self.description.clear();
        self.steps.clear();
        self.notice = None;
    }

    /// Loads an existing Workchain into the editor fields.
    pub(crate) fn load_into_editor(&mut self, wf: &Workflow) {
        self.selected_id = Some(wf.id.clone());
        self.name = wf.name.clone();
        self.description = wf.description.clone();
        self.steps = wf.effects.iter().map(Value::to_string).collect();
        self.notice = None;
    }

    /// Duplicates the currently edited Workchain as a new unsaved copy.
    pub(crate) fn duplicate_current(&mut self) {
        self.selected_id = None;
        let base = self.name.trim();
        self.name = if base.is_empty() {
            "Workchain Copy".to_owned()
        } else {
            format!("{base} Copy")
        };
        self.notice = Some((
            false,
            "Duplicated — click Save Workchain to store.".to_owned(),
        ));
    }

    /// Slug ID that will be written on save.
    pub(crate) fn effective_id(&self) -> String {
        match &self.selected_id {
            Some(id) if !id.is_empty() => id.clone(),
            _ => slugify_workflow_id(&self.name),
        }
    }

    /// Appends a classical `EffectSpec` step serialized as compact JSON.
    pub(crate) fn add_classical_step(&mut self, spec: EffectSpec) {
        let json_str =
            serde_json::to_string(&spec).unwrap_or_else(|_| format!("\"{}\"", effect_name(&spec)));
        self.steps.push(json_str);
        self.notice = None;
    }

    /// Appends an AI step (`{"ai": {"effect": ..., "model": ...}}`).
    pub(crate) fn add_ai_step(&mut self, effect: &str, model: Option<&str>) {
        let step = match model.map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) => json!({ "ai": { "effect": effect, "model": m } }),
            None => json!({ "ai": { "effect": effect } }),
        };
        self.steps.push(step.to_string());
        self.notice = None;
    }

    pub(crate) fn move_step_up(&mut self, idx: usize) {
        if idx > 0 && idx < self.steps.len() {
            self.steps.swap(idx - 1, idx);
        }
    }

    pub(crate) fn move_step_down(&mut self, idx: usize) {
        if idx + 1 < self.steps.len() {
            self.steps.swap(idx, idx + 1);
        }
    }

    pub(crate) fn remove_step(&mut self, idx: usize) {
        if idx < self.steps.len() {
            self.steps.remove(idx);
        }
    }

    /// Parses and validates the editor's current Workchain fields.
    pub(crate) fn build_workflow(&self) -> Result<(Workflow, Vec<ChainStep>), String> {
        let mut effects = Vec::with_capacity(self.steps.len());
        for (idx, raw) in self.steps.iter().enumerate() {
            let val: Value = serde_json::from_str(raw.trim())
                .map_err(|err| format!("step #{}: invalid JSON: {err}", idx + 1))?;
            effects.push(val);
        }
        let wf = Workflow {
            version: WORKFLOW_VERSION,
            id: self.effective_id(),
            name: self.name.trim().to_owned(),
            description: self.description.trim().to_owned(),
            effects,
        };
        let parsed = validate_workflow(&wf)?;
        Ok((wf, parsed))
    }

    /// Validates and atomically saves the current Workchain into `dir`.
    pub(crate) fn save_to_dir(&mut self, dir: &Path) -> Result<PathBuf, String> {
        let (wf, _) = self.build_workflow()?;
        let saved_id = wf.id.clone();
        let path = save_workflow(dir, &wf)?;
        self.refresh_from_dir(dir);
        self.selected_id = Some(saved_id.clone());
        self.notice = Some((
            false,
            format!("Saved `workflow:{saved_id}` — ready for `vpaint --mcp`."),
        ));
        Ok(path)
    }

    /// Deletes the currently selected saved Workchain from `dir`.
    pub(crate) fn delete_selected_in_dir(&mut self, dir: &Path) -> Result<(), String> {
        let id = self
            .selected_id
            .clone()
            .ok_or_else(|| "select a saved Workchain to delete".to_owned())?;
        delete_workflow(dir, &id)?;
        self.refresh_from_dir(dir);
        if let Some(first) = self.workflows.first().cloned() {
            self.load_into_editor(&first);
        } else {
            self.new_workchain();
        }
        self.notice = Some((false, format!("Deleted Workchain `{id}`.")));
        Ok(())
    }
}

/// Sorted list of all classical `EffectSpec` variants by their canonical snake_case name.
fn sorted_classical_effects() -> Vec<(String, &'static str, EffectSpec)> {
    let mut items: Vec<(String, &'static str, EffectSpec)> = EffectSpec::ALL
        .iter()
        .map(|&spec| (effect_name(&spec), spec.label(), spec))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items
}

/// Models registered in `builtin_registry()` for a given AI effect name.
fn models_for_ai_effect(effect_name: &str) -> Vec<(String, String)> {
    let Some(kind) = AiEffectKind::from_name(effect_name) else {
        return Vec::new();
    };
    let task = kind.task();
    builtin_registry()
        .into_iter()
        .filter(|p| !p.test_only && p.kind == PackKind::Model && p.task == Some(task))
        .map(|p| (p.id.to_owned(), p.display_name().to_owned()))
        .collect()
}

/// Validates a single editable JSON step line and returns either a human-readable
/// label or a validation error message.
fn describe_step_line(index: usize, raw: &str) -> Result<String, String> {
    let val: Value =
        serde_json::from_str(raw.trim()).map_err(|err| format!("JSON error: {err}"))?;
    let step = parse_step_value(index, val).map_err(|err| err.to_string())?;
    Ok(match step {
        ChainStep::Classical(spec) => spec.label().to_owned(),
        ChainStep::Ai(ai) => match &ai.model {
            Some(m) => format!("AI: {} ({m})", ai.effect.as_str()),
            None => format!("AI: {}", ai.effect.as_str()),
        },
    })
}

impl EditorApp {
    /// Opens the MCP Workchains editor dialog and refreshes saved Workchains from disk.
    pub(crate) fn open_mcp_workchains_dialog(&mut self) {
        if let Some(dir) = default_workflows_dir() {
            self.mcp_workchains.refresh_from_dir(&dir);
            if self.mcp_workchains.selected_id.is_none()
                && self.mcp_workchains.steps.is_empty()
                && let Some(first) = self.mcp_workchains.workflows.first().cloned()
            {
                self.mcp_workchains.load_into_editor(&first);
            }
        }
        self.mcp_workchains.notice = None;
        self.show_mcp_workchains_dialog = true;
    }

    /// Copies the ready-to-paste `vpaint --mcp` client JSON snippet to the clipboard.
    pub(crate) fn copy_mcp_client_config(&mut self, ctx: &egui::Context) {
        ctx.copy_text(MCP_CLIENT_CONFIG_JSON.to_owned());
        self.status = "Copied MCP client config JSON to clipboard.".to_owned();
        self.error = None;
    }

    /// Creates the shared workflows folder if needed and opens it in the OS file manager.
    pub(crate) fn open_mcp_workflows_folder(&mut self) {
        let Some(dir) = default_workflows_dir() else {
            self.error = Some(
                "Could not determine workflows folder (HOME / XDG_CONFIG_HOME / APPDATA unset)."
                    .to_owned(),
            );
            return;
        };
        if let Err(err) = std::fs::create_dir_all(&dir) {
            self.error = Some(format!(
                "Could not create workflows folder `{}`: {err}",
                dir.display()
            ));
            return;
        }
        let open_result = open_directory_in_file_manager(&dir);
        match open_result {
            Ok(()) => {
                self.error = None;
                self.status = format!("Opened workflows folder: {}", dir.display());
            }
            Err(err) => {
                self.error = None;
                self.status = format!("Workflows folder: {} ({err})", dir.display());
            }
        }
    }

    /// Renders the `MCP Workchains` dialog window.
    pub(crate) fn show_mcp_workchains_dialog(&mut self, ctx: &egui::Context) {
        let mut run_requested: Option<(String, Vec<ChainStep>)> = None;

        let (_apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "MCP Workchains",
            "vpaint_mcp_workchains_dialog",
            |ui| {
                ui.set_min_width(560.0);
                let mut clicked_close = false;

                ui.label(
                    egui::RichText::new(
                        "Create and edit reusable effect chains shared with `vpaint --mcp` \
                         (`prompts/list`, `list_workflows`, and `batch_apply`).",
                    )
                    .weak()
                    .small(),
                );
                ui.add_space(6.0);

                // --- Saved Workchains bar ---
                ui.horizontal_wrapped(|ui| {
                    ui.strong("Saved:");
                    if self.mcp_workchains.workflows.is_empty() {
                        ui.label(egui::RichText::new("(none yet)").weak());
                    } else {
                        let list = self.mcp_workchains.workflows.clone();
                        for wf in &list {
                            let label = format!("{} ({})", wf.name, wf.effects.len());
                            let mut current = self.mcp_workchains.selected_id.clone();
                            let target = Some(wf.id.clone());
                            if crate::theme::selectable_value(ui, &mut current, target, label)
                                .clicked()
                            {
                                self.mcp_workchains.load_into_editor(wf);
                            }
                        }
                    }
                });

                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "+ New").clicked() {
                        self.mcp_workchains.new_workchain();
                    }
                    if crate::theme::button(ui, "Duplicate").clicked() {
                        self.mcp_workchains.duplicate_current();
                    }
                    let can_delete = self.mcp_workchains.selected_id.is_some();
                    if ui
                        .add_enabled(can_delete, egui::Button::new("Delete"))
                        .clicked()
                    {
                        match default_workflows_dir() {
                            Some(dir) => {
                                if let Err(err) = self.mcp_workchains.delete_selected_in_dir(&dir) {
                                    self.mcp_workchains.notice = Some((true, err));
                                }
                            }
                            None => {
                                self.mcp_workchains.notice = Some((
                                    true,
                                    "Could not resolve workflows directory.".to_owned(),
                                ));
                            }
                        }
                    }
                });

                ui.separator();

                // --- Metadata fields ---
                egui::Grid::new("mcp_workchain_meta_grid")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Name:");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.mcp_workchains.name)
                                    .desired_width(260.0)
                                    .hint_text("e.g. Anime Upscale & Cutout"),
                            );
                            let slug = self.mcp_workchains.effective_id();
                            ui.label(
                                egui::RichText::new(format!("workflow:{slug}"))
                                    .monospace()
                                    .weak()
                                    .small(),
                            );
                        });
                        ui.end_row();

                        ui.label("Description:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.mcp_workchains.description)
                                .desired_width(400.0)
                                .hint_text("Optional short description for MCP clients"),
                        );
                        ui.end_row();
                    });

                ui.add_space(6.0);
                ui.strong(format!(
                    "Ordered Steps ({})",
                    self.mcp_workchains.steps.len()
                ));

                // --- Steps list ---
                let mut move_up: Option<usize> = None;
                let mut move_down: Option<usize> = None;
                let mut remove_idx: Option<usize> = None;
                let step_count = self.mcp_workchains.steps.len();

                if step_count == 0 {
                    ui.label(
                        egui::RichText::new("No steps yet — add a Classical or AI effect below.")
                            .weak()
                            .italics(),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("mcp_workchain_steps_scroll")
                        .max_height(210.0)
                        .show(ui, |ui| {
                            for idx in 0..step_count {
                                ui.group(|ui| {
                                    let validation =
                                        describe_step_line(idx, &self.mcp_workchains.steps[idx]);
                                    ui.horizontal(|ui| {
                                        ui.strong(format!("{}.", idx + 1));
                                        match &validation {
                                            Ok(label) => {
                                                ui.label(label);
                                            }
                                            Err(_) => {
                                                ui.colored_label(
                                                    egui::Color32::from_rgb(235, 95, 95),
                                                    "Invalid step",
                                                );
                                            }
                                        }
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if crate::theme::button(ui, "×").clicked() {
                                                    remove_idx = Some(idx);
                                                }
                                                if ui
                                                    .add_enabled(
                                                        idx + 1 < step_count,
                                                        egui::Button::new("↓"),
                                                    )
                                                    .clicked()
                                                {
                                                    move_down = Some(idx);
                                                }
                                                if ui
                                                    .add_enabled(idx > 0, egui::Button::new("↑"))
                                                    .clicked()
                                                {
                                                    move_up = Some(idx);
                                                }
                                            },
                                        );
                                    });
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut self.mcp_workchains.steps[idx],
                                        )
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(f32::INFINITY),
                                    );
                                    if let Err(err) = validation {
                                        ui.colored_label(
                                            egui::Color32::from_rgb(235, 95, 95),
                                            egui::RichText::new(err).small(),
                                        );
                                    }
                                });
                            }
                        });
                }

                if let Some(i) = move_up {
                    self.mcp_workchains.move_step_up(i);
                } else if let Some(i) = move_down {
                    self.mcp_workchains.move_step_down(i);
                } else if let Some(i) = remove_idx {
                    self.mcp_workchains.remove_step(i);
                }

                ui.add_space(6.0);
                ui.separator();

                // --- Add Classical Effect ---
                let all_classical = sorted_classical_effects();
                let filter_q = self
                    .mcp_workchains
                    .classical_filter
                    .trim()
                    .to_ascii_lowercase();
                let filtered_indices: Vec<usize> = all_classical
                    .iter()
                    .enumerate()
                    .filter(|(_, (name, label, _))| {
                        filter_q.is_empty()
                            || name.contains(&filter_q)
                            || label.to_ascii_lowercase().contains(&filter_q)
                    })
                    .map(|(i, _)| i)
                    .collect();

                if !filtered_indices.is_empty()
                    && !filtered_indices.contains(&self.mcp_workchains.selected_classical_idx)
                {
                    self.mcp_workchains.selected_classical_idx = filtered_indices[0];
                }

                ui.horizontal(|ui| {
                    ui.label("Classical:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.mcp_workchains.classical_filter)
                            .desired_width(110.0)
                            .hint_text("Filter…"),
                    );
                    let current_text = all_classical
                        .get(self.mcp_workchains.selected_classical_idx)
                        .map(|(n, l, _)| format!("{n} ({l})"))
                        .unwrap_or_else(|| "(none)".to_owned());
                    egui::ComboBox::from_id_salt("mcp_wf_classical_combo")
                        .width(230.0)
                        .selected_text(current_text)
                        .show_ui(ui, |ui| {
                            for &i in &filtered_indices {
                                let (ref name, label, _) = all_classical[i];
                                ui.selectable_value(
                                    &mut self.mcp_workchains.selected_classical_idx,
                                    i,
                                    format!("{name} ({label})"),
                                );
                            }
                        });
                    if ui
                        .add_enabled(!filtered_indices.is_empty(), egui::Button::new("Add"))
                        .clicked()
                        && let Some((_, _, spec)) =
                            all_classical.get(self.mcp_workchains.selected_classical_idx)
                    {
                        self.mcp_workchains.add_classical_step(*spec);
                    }
                });

                // --- Add AI Effect ---
                let ai_idx = self
                    .mcp_workchains
                    .selected_ai_idx
                    .min(ALL_AI_EFFECT_NAMES.len().saturating_sub(1));
                let ai_effect = ALL_AI_EFFECT_NAMES[ai_idx];
                let ai_models = models_for_ai_effect(ai_effect);
                if !self.mcp_workchains.selected_ai_model.is_empty()
                    && !ai_models
                        .iter()
                        .any(|(id, _)| id == &self.mcp_workchains.selected_ai_model)
                {
                    self.mcp_workchains.selected_ai_model.clear();
                }

                ui.horizontal(|ui| {
                    ui.label("AI Effect:");
                    let prev_ai_idx = self.mcp_workchains.selected_ai_idx;
                    egui::ComboBox::from_id_salt("mcp_wf_ai_effect_combo")
                        .width(145.0)
                        .selected_text(ai_effect)
                        .show_ui(ui, |ui| {
                            for (i, &name) in ALL_AI_EFFECT_NAMES.iter().enumerate() {
                                ui.selectable_value(
                                    &mut self.mcp_workchains.selected_ai_idx,
                                    i,
                                    name,
                                );
                            }
                        });
                    if self.mcp_workchains.selected_ai_idx != prev_ai_idx {
                        self.mcp_workchains.selected_ai_model.clear();
                    }

                    let model_label = if self.mcp_workchains.selected_ai_model.is_empty() {
                        "(auto model)".to_owned()
                    } else {
                        self.mcp_workchains.selected_ai_model.clone()
                    };
                    egui::ComboBox::from_id_salt("mcp_wf_ai_model_combo")
                        .width(195.0)
                        .selected_text(model_label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.mcp_workchains.selected_ai_model,
                                String::new(),
                                "(auto model)",
                            );
                            for (id, display) in &ai_models {
                                ui.selectable_value(
                                    &mut self.mcp_workchains.selected_ai_model,
                                    id.clone(),
                                    format!("{id} — {display}"),
                                );
                            }
                        });

                    if crate::theme::button(ui, "Add AI").clicked() {
                        let effect = ALL_AI_EFFECT_NAMES[self
                            .mcp_workchains
                            .selected_ai_idx
                            .min(ALL_AI_EFFECT_NAMES.len().saturating_sub(1))];
                        let model = self.mcp_workchains.selected_ai_model.clone();
                        self.mcp_workchains.add_ai_step(
                            effect,
                            if model.is_empty() {
                                None
                            } else {
                                Some(model.as_str())
                            },
                        );
                    }
                });

                // --- Status / Notice ---
                if let Some((is_err, msg)) = &self.mcp_workchains.notice {
                    ui.add_space(4.0);
                    let color = if *is_err {
                        egui::Color32::from_rgb(235, 95, 95)
                    } else {
                        egui::Color32::from_rgb(105, 205, 130)
                    };
                    ui.colored_label(color, msg);
                }

                ui.add_space(8.0);
                ui.separator();

                // --- Bottom Action Buttons ---
                ui.horizontal(|ui| {
                    if ui
                        .add(crate::theme::CornerButton::new("Save Workchain"))
                        .clicked()
                    {
                        match default_workflows_dir() {
                            Some(dir) => {
                                if let Err(err) = self.mcp_workchains.save_to_dir(&dir) {
                                    self.mcp_workchains.notice = Some((true, err));
                                }
                            }
                            None => {
                                self.mcp_workchains.notice = Some((
                                    true,
                                    "Could not resolve workflows directory.".to_owned(),
                                ));
                            }
                        }
                    }
                    if crate::theme::button(ui, "Run on Active Layer").clicked() {
                        match self.mcp_workchains.build_workflow() {
                            Ok((wf, steps)) => {
                                run_requested = Some((wf.name, steps));
                            }
                            Err(err) => {
                                self.mcp_workchains.notice = Some((true, err));
                            }
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::theme::button(ui, "Close").clicked() {
                            clicked_close = true;
                        }
                    });
                });

                (false, clicked_close)
            },
        );

        if let Some((wf_name, steps)) = run_requested {
            self.run_workchain_on_active_layer(&steps, &wf_name);
        }
        if close {
            self.show_mcp_workchains_dialog = false;
        }
    }

    /// Runs a Workchain's classical effect steps on the active bitmap layer as one undo step.
    fn run_workchain_on_active_layer(&mut self, steps: &[ChainStep], wf_name: &str) {
        self.discard_live_effect_preview();
        if self.doc.active_layer().is_group() {
            self.mcp_workchains.notice = Some((
                true,
                "Active selection is a group — select a bitmap layer first.".to_owned(),
            ));
            return;
        }
        if let Some(ai) = steps.iter().find_map(ChainStep::as_ai) {
            self.mcp_workchains.notice = Some((
                true,
                format!(
                    "Step `ai:{}` cannot run synchronously inside the Workchain dialog; \
                     run it via `vpaint --mcp` (`batch_apply`) or the Effects → AI menu.",
                    ai.effect.as_str()
                ),
            ));
            return;
        }

        let base = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let mut current = base.clone();
        let mut gpu_warnings = Vec::new();

        for step in steps {
            let Some(spec) = step.as_classical() else {
                continue;
            };
            let spec = spec.sanitized();
            let effected = if spec.runs_on_cpu_only() {
                vpaint_core::apply_effect(&current, &spec)
            } else {
                match self.gpu.apply_effect(&current, &spec) {
                    Some(Ok(surface)) => surface,
                    Some(Err(err)) => {
                        gpu_warnings.push(err);
                        vpaint_core::apply_effect(&current, &spec)
                    }
                    None => vpaint_core::apply_effect(&current, &spec),
                }
            };
            if effected.width() != current.width() || effected.height() != current.height() {
                self.mcp_workchains.notice = Some((
                    true,
                    format!(
                        "Effect `{}` changed layer dimensions; aborted.",
                        spec.label()
                    ),
                ));
                return;
            }
            current = vpaint_core::apply_masked(&current, &effected, selection.as_ref());
        }

        if current == base {
            self.mcp_workchains.notice =
                Some((false, format!("Workchain \"{wf_name}\": no pixel change.")));
            return;
        }

        self.record_before_labeled(format!("Workchain: {wf_name}"));
        self.doc.active_layer_mut().surface = current;
        self.dirty = true;
        self.gpu_dirty = true;
        self.error = if gpu_warnings.is_empty() {
            None
        } else {
            Some(format!("{} (used CPU fallback)", gpu_warnings.join("; ")))
        };
        let msg = format!(
            "Ran Workchain \"{wf_name}\" ({} step{}) on layer {}.",
            steps.len(),
            if steps.len() == 1 { "" } else { "s" },
            self.doc.active_index() + 1
        );
        self.status = msg.clone();
        self.mcp_workchains.notice = Some((false, msg));
    }
}

fn open_directory_in_file_manager(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("explorer failed: {err}"))
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("open failed: {err}"))
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("xdg-open failed: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_workflows_dir(tag: &str) -> PathBuf {
        let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "vpaint-mcp-ui-test-{}-{}-{tag}",
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn create_add_reorder_save_load_and_delete_workchain() {
        let dir = temp_workflows_dir("crud");
        let mut state = McpWorkchainState::default();
        state.new_workchain();
        state.name = "Anime Finish".to_owned();
        state.description = "Upscale then sharpen".to_owned();

        // Add classical + AI steps, then reorder so AI runs first.
        state.add_classical_step(EffectSpec::Invert);
        state.add_ai_step("upscale", Some("realesrgan-x4plus-anime"));
        assert_eq!(state.steps.len(), 2);
        state.move_step_up(1);
        assert!(state.steps[0].contains("realesrgan-x4plus-anime"));
        assert!(state.steps[1].contains("invert"));

        // Save to disk.
        let saved_path = state.save_to_dir(&dir).unwrap();
        assert!(saved_path.is_file());
        assert_eq!(state.selected_id.as_deref(), Some("anime-finish"));
        assert_eq!(state.workflows.len(), 1);

        // Reload into a fresh state from the same directory.
        let mut reloaded = McpWorkchainState::default();
        reloaded.refresh_from_dir(&dir);
        assert_eq!(reloaded.workflows.len(), 1);
        let wf = reloaded.workflows[0].clone();
        reloaded.load_into_editor(&wf);
        assert_eq!(reloaded.name, "Anime Finish");
        assert_eq!(reloaded.steps.len(), 2);

        // Remove second step and re-save.
        reloaded.remove_step(1);
        assert_eq!(reloaded.steps.len(), 1);
        reloaded.save_to_dir(&dir).unwrap();
        assert_eq!(reloaded.workflows[0].effects.len(), 1);

        // Delete saved workchain.
        reloaded.delete_selected_in_dir(&dir).unwrap();
        assert!(reloaded.workflows.is_empty());
        assert!(!saved_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_and_invalid_step_validation() {
        let mut state = McpWorkchainState::default();
        state.selected_id = Some("orig".to_owned());
        state.name = "Orig".to_owned();
        state.steps.push("{not_valid".to_owned());
        assert!(state.build_workflow().is_err());

        state.steps[0] = "\"invert\"".to_owned();
        assert!(state.build_workflow().is_ok());

        state.duplicate_current();
        assert!(state.selected_id.is_none());
        assert_eq!(state.name, "Orig Copy");
        assert_eq!(state.effective_id(), "orig-copy");
    }
}
