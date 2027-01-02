//! Editor UI for managing user-editable MCP Workchains (`MCP → Workchains…`).
//!
//! Reads and writes the shared [`vpaint_headless::workflow`] directory so any
//! Workchain saved here is immediately visible to `vpaint --mcp` (`prompts/list`,
//! `list_workflows`, and `batch_apply`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eframe::egui;
use serde_json::{Value, json};
use vpaint_core::EffectSpec;
use vpaint_headless::{
    ALL_AI_EFFECT_NAMES, ChainStep, WORKFLOW_VERSION, Workflow, default_workflows_dir,
    delete_workflow, effect_name, list_workflows, parse_step_value, save_workflow,
    slugify_workflow_id, validate_workflow,
};

use crate::app::EditorApp;
use crate::effect_menu::EffectCategory;
use crate::mcp_effect_params::{
    ai_effect_display_name, ai_models_with_labels, ai_step_summary, edit_ai_step_ui,
    edit_effect_spec_ui, effect_category, effect_display_name, effect_spec_summary,
    initial_workchain_spec,
};

/// Ready-to-paste MCP client configuration JSON for Claude Desktop / Cursor / Codex / Antigravity.
#[cfg(target_os = "windows")]
pub(crate) const MCP_CLIENT_CONFIG_JSON: &str =
    r#"{"mcpServers":{"vpaint":{"command":"vpaint-mcp.exe","args":[]}}}"#;

/// Ready-to-paste MCP client configuration JSON for Claude Desktop / Cursor / Codex / Antigravity.
#[cfg(not(target_os = "windows"))]
pub(crate) const MCP_CLIENT_CONFIG_JSON: &str =
    r#"{"mcpServers":{"vpaint":{"command":"vpaint","args":["--mcp"]}}}"#;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum WorkchainFolderFilter {
    #[default]
    All,
    Unfiled,
    Folder(String),
}

/// Persistent UI state for the `MCP Workchains` dialog.
#[derive(Clone, Debug)]
pub(crate) struct McpWorkchainState {
    pub(crate) workflows: Vec<Workflow>,
    pub(crate) folders: Vec<String>,
    pub(crate) selected_id: Option<String>,
    pub(crate) name: String,
    pub(crate) folder: Option<String>,
    pub(crate) description: String,
    pub(crate) steps: Vec<String>,
    pub(crate) step_expanded: Vec<bool>,
    pub(crate) dragging_step: Option<usize>,
    pub(crate) filter_category: Option<EffectCategory>,
    pub(crate) filter_search: String,
    pub(crate) selected_ai_models: BTreeMap<String, String>,
    pub(crate) folder_filter: WorkchainFolderFilter,
    pub(crate) new_folder_open: bool,
    pub(crate) new_folder_name: String,
    pub(crate) rename_folder_target: Option<String>,
    pub(crate) rename_folder_input: String,
    pub(crate) notice: Option<(bool, String)>,
    pub(crate) dirty: bool,
    pub(crate) parsed_cache: Option<(Vec<String>, Result<Vec<ChainStep>, String>)>,
}

impl Default for McpWorkchainState {
    fn default() -> Self {
        Self {
            workflows: Vec::new(),
            folders: Vec::new(),
            selected_id: None,
            name: "My Workchain".to_owned(),
            folder: None,
            description: String::new(),
            steps: Vec::new(),
            step_expanded: Vec::new(),
            dragging_step: None,
            filter_category: None,
            filter_search: String::new(),
            selected_ai_models: BTreeMap::new(),
            folder_filter: WorkchainFolderFilter::All,
            new_folder_open: false,
            new_folder_name: String::new(),
            rename_folder_target: None,
            rename_folder_input: String::new(),
            notice: None,
            dirty: false,
            parsed_cache: None,
        }
    }
}

impl McpWorkchainState {
    fn sync_step_expanded(&mut self) {
        if self.step_expanded.len() < self.steps.len() {
            self.step_expanded.resize(self.steps.len(), true);
        } else if self.step_expanded.len() > self.steps.len() {
            self.step_expanded.truncate(self.steps.len());
        }
    }

    fn unique_default_name(&self, base: &str) -> String {
        let base_slug = slugify_workflow_id(base);
        if !self.workflows.iter().any(|w| w.id == base_slug) {
            return base.to_owned();
        }
        for n in 2..10_000 {
            let candidate = format!("{base} {n}");
            let slug = slugify_workflow_id(&candidate);
            if !self.workflows.iter().any(|w| w.id == slug) {
                return candidate;
            }
        }
        format!("{base} Copy")
    }

    /// Returns all known Workchain folder names (explicit user folders + folders
    /// referenced by saved Workchains), sorted case-insensitively and deduplicated.
    pub(crate) fn all_folders(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push_unique = |raw: &str| {
            let t = raw.trim();
            if t.is_empty() {
                return;
            }
            if !out.iter().any(|f| f.eq_ignore_ascii_case(t)) {
                out.push(t.to_owned());
            }
        };
        for f in &self.folders {
            push_unique(f);
        }
        for wf in &self.workflows {
            if let Some(f) = wf.folder.as_deref() {
                push_unique(f);
            }
        }
        out.sort_by_key(|a| a.to_ascii_lowercase());
        out
    }

    /// Ensures a folder exists in `self.folders`, returning its canonical name.
    pub(crate) fn ensure_folder(&mut self, name: &str) -> Option<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(existing) = self
            .folders
            .iter()
            .find(|f| f.eq_ignore_ascii_case(trimmed))
        {
            return Some(existing.clone());
        }
        let owned = trimmed.to_owned();
        self.folders.push(owned.clone());
        self.folders.sort_by_key(|a| a.to_ascii_lowercase());
        Some(owned)
    }

    /// Refreshes the cached list of saved Workchains from `dir`.
    pub(crate) fn refresh_from_dir(&mut self, dir: &Path) {
        self.workflows = list_workflows(dir);
        if let Some(sel) = &self.selected_id
            && !self.workflows.iter().any(|w| &w.id == sel)
        {
            self.selected_id = None;
        }
    }

    /// Starts a fresh, unsaved Workchain in the editor, inheriting the active folder filter.
    pub(crate) fn new_workchain(&mut self) {
        self.selected_id = None;
        self.name = self.unique_default_name("My Workchain");
        self.folder = match &self.folder_filter {
            WorkchainFolderFilter::Folder(f) => Some(f.clone()),
            WorkchainFolderFilter::All | WorkchainFolderFilter::Unfiled => None,
        };
        self.description.clear();
        self.steps.clear();
        self.step_expanded.clear();
        self.dragging_step = None;
        self.notice = None;
        self.dirty = false;
    }

    /// Loads an existing Workchain into the editor fields.
    pub(crate) fn load_into_editor(&mut self, wf: &Workflow) {
        self.selected_id = Some(wf.id.clone());
        self.name = wf.name.clone();
        self.folder = wf.folder.clone();
        self.description = wf.description.clone();
        self.steps = wf.effects.iter().map(Value::to_string).collect();
        let default_open = self.steps.len() <= 2;
        self.step_expanded = vec![default_open; self.steps.len()];
        self.dragging_step = None;
        self.notice = None;
        self.dirty = false;
    }

    /// Duplicates the currently edited Workchain as a new unsaved copy in the same folder.
    pub(crate) fn duplicate_current(&mut self) {
        self.selected_id = None;
        let base = self.name.trim();
        let candidate = if base.is_empty() {
            "Workchain Copy".to_owned()
        } else {
            format!("{base} Copy")
        };
        self.name = self.unique_default_name(&candidate);
        self.dirty = true;
        self.notice = Some((
            false,
            "Duplicated — click Save Workchain to store.".to_owned(),
        ));
    }

    /// Slug ID that will be written on save.
    pub(crate) fn effective_id(&self) -> String {
        let slug = slugify_workflow_id(&self.name);
        if !slug.is_empty() {
            slug
        } else {
            self.selected_id.clone().unwrap_or_default()
        }
    }

    /// Appends a classical `EffectSpec` step serialized as compact JSON.
    pub(crate) fn add_classical_step(&mut self, spec: EffectSpec) {
        self.sync_step_expanded();
        let json_str =
            serde_json::to_string(&spec).unwrap_or_else(|_| format!("\"{}\"", effect_name(&spec)));
        self.steps.push(json_str);
        self.step_expanded.push(true);
        self.dirty = true;
        self.notice = None;
    }

    /// Appends an AI step (`{"ai": {"effect": ..., "model": ...}}`).
    pub(crate) fn add_ai_step(&mut self, effect: &str, model: Option<&str>) {
        self.sync_step_expanded();
        let step = match model.map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) => json!({ "ai": { "effect": effect, "model": m } }),
            None => json!({ "ai": { "effect": effect } }),
        };
        self.steps.push(step.to_string());
        self.step_expanded.push(true);
        self.dirty = true;
        self.notice = None;
    }

    /// Moves a step from index `from` to index `to`, preserving its expanded state.
    pub(crate) fn move_step(&mut self, from: usize, to: usize) {
        let len = self.steps.len();
        if from >= len || to >= len || from == to {
            return;
        }
        self.sync_step_expanded();
        let step = self.steps.remove(from);
        self.steps.insert(to, step);
        let expanded = self.step_expanded.remove(from);
        self.step_expanded.insert(to, expanded);
        self.dirty = true;
    }

    pub(crate) fn move_step_up(&mut self, idx: usize) {
        if idx > 0 && idx < self.steps.len() {
            self.move_step(idx, idx - 1);
        }
    }

    pub(crate) fn move_step_down(&mut self, idx: usize) {
        if idx + 1 < self.steps.len() {
            self.move_step(idx, idx + 1);
        }
    }

    pub(crate) fn remove_step(&mut self, idx: usize) {
        if idx < self.steps.len() {
            self.sync_step_expanded();
            self.steps.remove(idx);
            self.step_expanded.remove(idx);
            self.dragging_step = None;
            self.dirty = true;
        }
    }

    /// Duplicates the step at `idx` immediately after it and marks the workchain dirty.
    pub(crate) fn duplicate_step(&mut self, idx: usize) {
        if idx < self.steps.len() {
            self.sync_step_expanded();
            let cloned = self.steps[idx].clone();
            self.steps.insert(idx + 1, cloned);
            self.step_expanded.insert(idx + 1, true);
            self.dragging_step = None;
            self.dirty = true;
            self.notice = None;
        }
    }

    /// Returns `true` if any step in the editor is an AI step.
    pub(crate) fn has_ai_step(&self) -> bool {
        self.steps.iter().any(|raw| {
            serde_json::from_str::<Value>(raw.trim())
                .ok()
                .and_then(|v| v.get("ai").and_then(Value::as_object).map(|_| ()))
                .is_some()
        })
    }

    /// Parses the editor's steps for immediate execution on the active layer,
    /// without requiring a non-empty workflow name.
    pub(crate) fn parse_steps_for_run(&self) -> Result<Vec<ChainStep>, String> {
        if self.steps.is_empty() {
            return Err("Add at least one step before running.".to_owned());
        }
        let mut parsed = Vec::with_capacity(self.steps.len());
        for (idx, raw) in self.steps.iter().enumerate() {
            let val: Value = serde_json::from_str(raw.trim())
                .map_err(|err| format!("step #{}: invalid JSON: {err}", idx + 1))?;
            let step = parse_step_value(idx, val).map_err(|err| err.to_string())?;
            parsed.push(step);
        }
        Ok(parsed)
    }

    /// Cached version of [`Self::parse_steps_for_run`] that skips JSON parsing
    /// when `self.steps` has not changed since the last call.
    pub(crate) fn parse_steps_for_run_cached(&mut self) -> Result<&[ChainStep], String> {
        let hit = self
            .parsed_cache
            .as_ref()
            .is_some_and(|(cached_steps, _)| cached_steps == &self.steps);
        if !hit {
            let parsed = self.parse_steps_for_run();
            self.parsed_cache = Some((self.steps.clone(), parsed));
        }
        match self.parsed_cache.as_ref().expect("cache populated").1 {
            Ok(ref steps) => Ok(steps.as_slice()),
            Err(ref err) => Err(err.clone()),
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
        let folder = self
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let wf = Workflow {
            version: WORKFLOW_VERSION,
            id: self.effective_id(),
            name: self.name.trim().to_owned(),
            description: self.description.trim().to_owned(),
            folder,
            effects,
        };
        let parsed = validate_workflow(&wf)?;
        Ok((wf, parsed))
    }

    /// Validates and atomically saves the current Workchain into `dir`.
    pub(crate) fn save_to_dir(&mut self, dir: &Path) -> Result<PathBuf, String> {
        let (wf, _) = self.build_workflow()?;
        if let Some(f) = wf.folder.as_deref() {
            self.ensure_folder(f);
        }
        let target_id = wf.id.clone();
        let existing = list_workflows(dir);

        match self.selected_id.clone() {
            None => {
                if existing.iter().any(|w| w.id == target_id) {
                    return Err(format!(
                        "A Workchain with ID `workflow:{target_id}` already exists. \
                         Choose a different name or select it first to overwrite."
                    ));
                }
                let path = save_workflow(dir, &wf)?;
                self.refresh_from_dir(dir);
                self.selected_id = Some(target_id.clone());
                self.dirty = false;
                self.notice = Some((
                    false,
                    format!("Saved `workflow:{target_id}` — ready for `vpaint --mcp`."),
                ));
                Ok(path)
            }
            Some(old_id) if old_id != target_id => {
                if existing.iter().any(|w| w.id == target_id) {
                    return Err(format!(
                        "Cannot rename: a Workchain with ID `workflow:{target_id}` already exists."
                    ));
                }
                let path = save_workflow(dir, &wf)?;
                let _ = delete_workflow(dir, &old_id);
                self.refresh_from_dir(dir);
                self.selected_id = Some(target_id.clone());
                self.dirty = false;
                self.notice = Some((
                    false,
                    format!(
                        "Renamed `workflow:{old_id}` → `workflow:{target_id}` — ready for `vpaint --mcp`."
                    ),
                ));
                Ok(path)
            }
            Some(_) => {
                let path = save_workflow(dir, &wf)?;
                self.refresh_from_dir(dir);
                self.selected_id = Some(target_id.clone());
                self.dirty = false;
                self.notice = Some((
                    false,
                    format!("Saved `workflow:{target_id}` — ready for `vpaint --mcp`."),
                ));
                Ok(path)
            }
        }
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

    /// Renames a Workchain folder and re-saves every Workchain in `dir` belonging to it.
    pub(crate) fn rename_folder_in_dir(
        &mut self,
        dir: Option<&Path>,
        old: &str,
        new_raw: &str,
    ) -> bool {
        let new_name = new_raw.trim();
        if new_name.is_empty() || new_name == old {
            return false;
        }
        if self
            .all_folders()
            .iter()
            .any(|f| !f.eq_ignore_ascii_case(old) && f.eq_ignore_ascii_case(new_name))
        {
            self.notice = Some((true, format!("Folder '{new_name}' already exists.")));
            return false;
        }
        for f in &mut self.folders {
            if f.eq_ignore_ascii_case(old) {
                *f = new_name.to_owned();
            }
        }
        if !self
            .folders
            .iter()
            .any(|f| f.eq_ignore_ascii_case(new_name))
        {
            self.folders.push(new_name.to_owned());
        }
        self.folders.sort_by_key(|a| a.to_ascii_lowercase());
        for wf in &mut self.workflows {
            if wf
                .folder
                .as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case(old))
            {
                wf.folder = Some(new_name.to_owned());
                if let Some(d) = dir {
                    let _ = save_workflow(d, wf);
                }
            }
        }
        if self
            .folder
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(old))
        {
            self.folder = Some(new_name.to_owned());
        }
        if let WorkchainFolderFilter::Folder(f) = &self.folder_filter
            && f.eq_ignore_ascii_case(old)
        {
            self.folder_filter = WorkchainFolderFilter::Folder(new_name.to_owned());
        }
        if let Some(d) = dir {
            self.refresh_from_dir(d);
        }
        self.notice = Some((false, format!("Renamed folder '{old}' → '{new_name}'.")));
        true
    }

    /// Deletes a Workchain folder and safely moves all its Workchains to Unfiled (never deletes Workchains).
    pub(crate) fn delete_folder_in_dir(&mut self, dir: Option<&Path>, folder: &str) {
        self.folders.retain(|f| !f.eq_ignore_ascii_case(folder));
        let mut moved = 0usize;
        for wf in &mut self.workflows {
            if wf
                .folder
                .as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case(folder))
            {
                wf.folder = None;
                if let Some(d) = dir {
                    let _ = save_workflow(d, wf);
                }
                moved += 1;
            }
        }
        if self
            .folder
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(folder))
        {
            self.folder = None;
        }
        if let WorkchainFolderFilter::Folder(f) = &self.folder_filter
            && f.eq_ignore_ascii_case(folder)
        {
            self.folder_filter = WorkchainFolderFilter::All;
        }
        if let Some(d) = dir {
            self.refresh_from_dir(d);
        }
        self.notice = Some((
            false,
            if moved > 0 {
                format!("Deleted folder '{folder}' ({moved} Workchain(s) moved to Unfiled).")
            } else {
                format!("Deleted empty folder '{folder}'.")
            },
        ));
    }
}

#[derive(Clone, Debug)]
pub(crate) enum PickerEntry {
    Classical {
        category: EffectCategory,
        title: &'static str,
        id: String,
        spec: EffectSpec,
    },
    Ai {
        title: &'static str,
        id: &'static str,
    },
}

impl PickerEntry {
    pub(crate) fn category(&self) -> EffectCategory {
        match self {
            Self::Classical { category, .. } => *category,
            Self::Ai { .. } => EffectCategory::Ai,
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Classical { title, .. } => title,
            Self::Ai { title, .. } => title,
        }
    }

    fn id_str(&self) -> &str {
        match self {
            Self::Classical { id, .. } => id.as_str(),
            Self::Ai { id, .. } => id,
        }
    }
}

fn category_sort_order(cat: EffectCategory) -> usize {
    EffectCategory::ALL
        .iter()
        .position(|&c| c == cat)
        .unwrap_or(EffectCategory::ALL.len())
}

/// Returns all classical and AI filter picker entries matching `selected_category`
/// and `search_query`, sorted cleanly by category order and then display title.
pub(crate) fn filtered_picker_entries(
    selected_category: Option<EffectCategory>,
    search_query: &str,
) -> Vec<PickerEntry> {
    let q = search_query.trim().to_ascii_lowercase();
    let mut entries = Vec::with_capacity(EffectSpec::ALL.len() + ALL_AI_EFFECT_NAMES.len());

    if selected_category != Some(EffectCategory::Ai) {
        for &spec in &EffectSpec::ALL {
            let category = effect_category(&spec);
            if let Some(filter_cat) = selected_category
                && category != filter_cat
            {
                continue;
            }
            let title = effect_display_name(&spec);
            let id = effect_name(&spec);
            if q.is_empty()
                || title.to_ascii_lowercase().contains(&q)
                || id.contains(&q)
                || category.label().to_ascii_lowercase().contains(&q)
            {
                entries.push(PickerEntry::Classical {
                    category,
                    title,
                    id,
                    spec,
                });
            }
        }
    }

    if selected_category.is_none() || selected_category == Some(EffectCategory::Ai) {
        let ai_cat_lower = EffectCategory::Ai.label().to_ascii_lowercase();
        for &id in ALL_AI_EFFECT_NAMES {
            let title = ai_effect_display_name(id);
            if q.is_empty()
                || title.to_ascii_lowercase().contains(&q)
                || id.contains(&q)
                || ai_cat_lower.contains(&q)
            {
                entries.push(PickerEntry::Ai { title, id });
            }
        }
    }

    entries.sort_by(|a, b| {
        category_sort_order(a.category())
            .cmp(&category_sort_order(b.category()))
            .then_with(|| {
                a.title()
                    .to_ascii_lowercase()
                    .cmp(&b.title().to_ascii_lowercase())
            })
            .then_with(|| a.id_str().cmp(b.id_str()))
    });

    entries
}

/// Parsed representation of one editable step line for the step card UI.
struct StepCardInfo {
    title: String,
    summary: String,
    parsed_classical: Option<EffectSpec>,
    parsed_ai_json: Option<Value>,
    validation_error: Option<String>,
}

fn inspect_step_line(index: usize, raw: &str) -> StepCardInfo {
    let parsed_json: Result<Value, String> =
        serde_json::from_str(raw.trim()).map_err(|err| format!("JSON error: {err}"));
    let val = match parsed_json {
        Ok(v) => v,
        Err(err) => {
            return StepCardInfo {
                title: "Invalid step".to_owned(),
                summary: String::new(),
                parsed_classical: None,
                parsed_ai_json: None,
                validation_error: Some(err),
            };
        }
    };

    let is_ai_obj = val.get("ai").and_then(Value::as_object).is_some();
    let ai_effect_name = val
        .get("ai")
        .and_then(|ai| ai.get("effect"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    match parse_step_value(index, val.clone()) {
        Ok(ChainStep::Classical(spec)) => StepCardInfo {
            title: effect_display_name(&spec).to_owned(),
            summary: effect_spec_summary(&spec),
            parsed_classical: Some(spec),
            parsed_ai_json: None,
            validation_error: None,
        },
        Ok(ChainStep::Ai(ai)) => StepCardInfo {
            title: ai_effect_display_name(ai.effect.as_str()).to_owned(),
            summary: ai_step_summary(&val),
            parsed_classical: None,
            parsed_ai_json: Some(val),
            validation_error: None,
        },
        Err(err) => {
            // Even when an AI step is missing a required param (e.g. `input2` or
            // `reference`), keep rendering the typed AI parameter editor so the
            // user can fill it in without touching raw JSON.
            let title = if is_ai_obj {
                ai_effect_name
                    .as_deref()
                    .map(ai_effect_display_name)
                    .unwrap_or("AI Effect")
                    .to_owned()
            } else {
                "Invalid step".to_owned()
            };
            let summary = if is_ai_obj {
                ai_step_summary(&val)
            } else {
                String::new()
            };
            StepCardInfo {
                title,
                summary,
                parsed_classical: None,
                parsed_ai_json: if is_ai_obj { Some(val) } else { None },
                validation_error: Some(err.to_string()),
            }
        }
    }
}

impl EditorApp {
    /// Computes the initial Workchains dialog size from the current screen.
    /// Keeps categories, compact effect rows, step editor, and live preview cleanly visible
    /// without leaving excessive horizontal empty space.
    fn workchains_dialog_default_size(screen: egui::Rect) -> egui::Vec2 {
        egui::vec2(
            (screen.width() - 80.0).clamp(740.0, 900.0),
            (screen.height() - 100.0).clamp(580.0, 720.0),
        )
    }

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
        self.workchain_dialog_generation = self.workchain_dialog_generation.wrapping_add(1);
    }

    /// Opens the Workchain builder with a fresh unsaved Workchain ("Make new Workchain…").
    pub(crate) fn open_new_workchain_builder(&mut self) {
        self.open_new_workchain_builder_in_folder(None);
    }

    /// Opens the Workchain builder with a fresh unsaved Workchain optionally pre-assigned to `folder`.
    pub(crate) fn open_new_workchain_builder_in_folder(&mut self, folder: Option<String>) {
        self.discard_workchain_live_preview();
        if let Some(dir) = default_workflows_dir() {
            self.mcp_workchains.refresh_from_dir(&dir);
        }
        if let Some(ref f) = folder {
            self.mcp_workchains.ensure_folder(f);
            self.mcp_workchains.folder_filter = WorkchainFolderFilter::Folder(f.clone());
        } else {
            self.mcp_workchains.folder_filter = WorkchainFolderFilter::All;
        }
        self.mcp_workchains.new_workchain();
        self.mcp_workchains.folder = folder;
        self.show_mcp_workchains_dialog = true;
        self.workchain_dialog_generation = self.workchain_dialog_generation.wrapping_add(1);
    }

    /// Opens an existing saved Workchain in the builder (with live preview).
    pub(crate) fn open_workchain_in_builder(&mut self, wf: &Workflow) {
        self.discard_workchain_live_preview();
        if let Some(dir) = default_workflows_dir() {
            self.mcp_workchains.refresh_from_dir(&dir);
        }
        self.mcp_workchains.load_into_editor(wf);
        self.show_mcp_workchains_dialog = true;
        self.workchain_dialog_generation = self.workchain_dialog_generation.wrapping_add(1);
    }

    /// Drops the active Workchain live preview and restores the base document.
    pub(crate) fn discard_workchain_live_preview(&mut self) {
        if let Some(preview) = self.workchain_live_preview.take() {
            let old_size = (self.doc.width(), self.doc.height());
            self.doc = preview.base;
            self.fit_pending = old_size != (self.doc.width(), self.doc.height());
            self.gpu_dirty = true;
            self.clear_partial_upload();
            self.effect_preview.clear();
        }
    }

    /// Applies a classical Workchain `specs` sequence as a non-destructive live preview
    /// on the active layer of the base document.
    ///
    /// Returns `Some(wait)` when throttled so the caller can schedule an egui repaint.
    pub(crate) fn update_workchain_live_preview(
        &mut self,
        specs: &[EffectSpec],
    ) -> Option<std::time::Duration> {
        if !self.show_effect_preview || self.doc.active_layer().is_group() || specs.is_empty() {
            self.discard_workchain_live_preview();
            return None;
        }
        let sanitized: Vec<EffectSpec> = specs.iter().map(|s| s.sanitized()).collect();
        let now = std::time::Instant::now();
        let (base_surface, base_selection, mut step_cache) = match &mut self.workchain_live_preview {
            Some(preview) => {
                if preview.last_specs == sanitized {
                    return None;
                }
                if !crate::app::live_effect_preview_due(preview.last_update, now) {
                    let elapsed = now.duration_since(preview.last_update);
                    let remaining =
                        crate::app::LIVE_EFFECT_PREVIEW_INTERVAL.saturating_sub(elapsed);
                    return Some(remaining.max(std::time::Duration::from_millis(1)));
                }
                preview.last_specs = sanitized.clone();
                preview.last_update = now;
                (
                    preview.base.active_layer().surface.clone(),
                    preview.base.selection().cloned(),
                    std::mem::take(&mut preview.step_cache),
                )
            }
            None => {
                let base = self.doc.clone();
                let surface = base.active_layer().surface.clone();
                let selection = base.selection().cloned();
                self.workchain_live_preview = Some(crate::app::WorkchainLivePreview {
                    base,
                    last_specs: sanitized.clone(),
                    step_cache: Vec::new(),
                    last_update: now,
                });
                (surface, selection, Vec::new())
            }
        };

        // Find longest matching prefix from step_cache.
        let mut prefix_len = 0usize;
        for (i, spec) in sanitized.iter().enumerate() {
            if step_cache.get(i).is_some_and(|(cs, _)| cs == spec) {
                prefix_len = i + 1;
            } else {
                break;
            }
        }
        step_cache.truncate(prefix_len);
        let mut current = if prefix_len > 0 {
            step_cache[prefix_len - 1].1.clone()
        } else {
            base_surface
        };

        let mut idx = prefix_len;
        while idx < sanitized.len() {
            let spec = sanitized[idx];
            if spec.is_identity() {
                step_cache.push((spec, current.clone()));
                idx += 1;
                continue;
            }
            // When there is no selection mask and multiple contiguous GPU-eligible
            // steps remain, run them via apply_effect_chain to keep VRAM resident.
            if base_selection.is_none() && !spec.runs_on_cpu_only() {
                let mut end = idx + 1;
                while end < sanitized.len()
                    && !sanitized[end].is_identity()
                    && !sanitized[end].runs_on_cpu_only()
                {
                    end += 1;
                }
                if end - idx >= 2 && self.gpu.is_gpu() {
                    let run = &sanitized[idx..end];
                    if let Some(Ok(computed)) = self.gpu.apply_effect_chain(&current, run) {
                        if computed.width() != current.width()
                            || computed.height() != current.height()
                        {
                            self.discard_workchain_live_preview();
                            return None;
                        }
                        current = computed;
                        idx = end;
                        continue;
                    }
                }
            }
            let Some((computed, _gpu_error)) =
                self.compute_effect_surface_for(&current, &spec, base_selection.as_ref())
            else {
                self.discard_workchain_live_preview();
                return None;
            };
            if computed.width() != current.width() || computed.height() != current.height() {
                self.discard_workchain_live_preview();
                return None;
            }
            current = computed;
            if idx == step_cache.len() {
                step_cache.push((spec, current.clone()));
            }
            idx += 1;
        }
        if let Some(preview) = self.workchain_live_preview.as_mut() {
            preview.step_cache = step_cache;
        }
        self.doc.active_layer_mut().surface = current;
        self.gpu_dirty = true;
        self.clear_partial_upload();
        None
    }

    /// Renders the live preview toggle + mini thumbnail inside the Workchain builder.
    fn workchain_preview_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.show_effect_preview, "Live preview on canvas");
        });
        if !self.show_effect_preview {
            self.discard_workchain_live_preview();
            self.effect_preview.clear();
            return;
        }
        if self.doc.active_layer().is_group() {
            self.discard_workchain_live_preview();
            self.effect_preview.clear();
            ui.label(
                egui::RichText::new("Group selected: no preview (bitmap layers only).")
                    .weak()
                    .small(),
            );
            return;
        }
        if self.mcp_workchains.steps.is_empty() {
            self.discard_workchain_live_preview();
            self.effect_preview.clear();
            ui.label(
                egui::RichText::new("Add at least one classical step to see live preview.")
                    .weak()
                    .small(),
            );
            return;
        }
        if self.mcp_workchains.has_ai_step() {
            self.discard_workchain_live_preview();
            self.effect_preview.clear();
            ui.label(
                egui::RichText::new("Live preview unavailable while chain contains AI steps.")
                    .weak()
                    .small(),
            );
            return;
        }
        let specs: Vec<EffectSpec> = match self.mcp_workchains.parse_steps_for_run_cached() {
            Ok(parsed) => parsed
                .iter()
                .filter_map(|s| s.as_classical().copied())
                .collect(),
            Err(err) => {
                self.discard_workchain_live_preview();
                self.effect_preview.clear();
                ui.colored_label(
                    egui::Color32::from_rgb(235, 95, 95),
                    egui::RichText::new(format!("Live preview paused: {err}")).small(),
                );
                return;
            }
        };
        if let Some(wait) = self.update_workchain_live_preview(&specs) {
            ui.ctx().request_repaint_after(wait);
        }
        ui.horizontal(|ui| {
            let live_surface = &self.doc.active_layer().surface;
            let (pw, ph) =
                crate::preview::preview_dimensions(live_surface.width(), live_surface.height());
            if let Some(texture) = self
                .effect_preview
                .texture_from_surface(ui.ctx(), live_surface)
                && pw > 0
                && ph > 0
            {
                let texture_size = egui::vec2(pw as f32, ph as f32);
                let max_size = egui::vec2(160.0, 96.0);
                let scale = (max_size.x / texture_size.x)
                    .min(max_size.y / texture_size.y)
                    .min(1.0);
                ui.add(egui::Image::new((texture, texture_size * scale)));
            }
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new(
                        "Live preview active: canvas shows the full chain — no history entry until \"Run on Active Layer\".",
                    )
                    .weak()
                    .small(),
                );
                if pw > 0 && ph > 0 {
                    ui.label(
                        egui::RichText::new(format!("Mini preview: {pw}×{ph} (matches canvas)"))
                            .weak()
                            .small(),
                    );
                }
            });
        });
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

        let default_size = Self::workchains_dialog_default_size(ctx.screen_rect());
        let dialog_id = format!(
            "vpaint_mcp_workchains_dialog_{}",
            self.workchain_dialog_generation
        );
        let (_apply, close) = crate::effects::effect_dialog_frame_sized(
            ctx,
            "Workchains",
            &dialog_id,
            Some(default_size),
            Some(egui::vec2(720.0, 560.0)),
            |ui| {
                ui.set_min_width(700.0);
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

                // --- Folders bar (+ Folder, filter chips, Rename / Delete Folder) ---
                let folders = self.mcp_workchains.all_folders();
                let total_wf = self.mcp_workchains.workflows.len();
                let unfiled_wf = self
                    .mcp_workchains
                    .workflows
                    .iter()
                    .filter(|w| w.folder.is_none())
                    .count();
                ui.horizontal_wrapped(|ui| {
                    ui.strong("Folders:");
                    if ui
                        .selectable_label(
                            self.mcp_workchains.folder_filter == WorkchainFolderFilter::All,
                            format!("All ({total_wf})"),
                        )
                        .clicked()
                    {
                        self.mcp_workchains.folder_filter = WorkchainFolderFilter::All;
                        self.mcp_workchains.rename_folder_target = None;
                    }
                    if !folders.is_empty()
                        && ui
                            .selectable_label(
                                self.mcp_workchains.folder_filter == WorkchainFolderFilter::Unfiled,
                                format!("Unfiled ({unfiled_wf})"),
                            )
                            .clicked()
                    {
                        self.mcp_workchains.folder_filter = WorkchainFolderFilter::Unfiled;
                        self.mcp_workchains.rename_folder_target = None;
                    }
                    for folder in &folders {
                        let count = self
                            .mcp_workchains
                            .workflows
                            .iter()
                            .filter(|w| {
                                w.folder
                                    .as_deref()
                                    .is_some_and(|f| f.eq_ignore_ascii_case(folder))
                            })
                            .count();
                        let selected = matches!(
                            &self.mcp_workchains.folder_filter,
                            WorkchainFolderFilter::Folder(f) if f.eq_ignore_ascii_case(folder)
                        );
                        if ui
                            .selectable_label(selected, format!("📁 {folder} ({count})"))
                            .clicked()
                        {
                            self.mcp_workchains.folder_filter =
                                WorkchainFolderFilter::Folder(folder.clone());
                            self.mcp_workchains.rename_folder_target = None;
                        }
                    }
                    if crate::theme::small_button(ui, "+ Folder")
                        .on_hover_text("Create a new folder (shows as a subcategory in Effects → Workchains)")
                        .clicked()
                    {
                        self.mcp_workchains.new_folder_open = !self.mcp_workchains.new_folder_open;
                        self.mcp_workchains.new_folder_name.clear();
                    }
                });

                if self.mcp_workchains.new_folder_open {
                    ui.horizontal(|ui| {
                        ui.label("New folder:");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.mcp_workchains.new_folder_name)
                                .desired_width(180.0)
                                .hint_text("e.g. Glitch, Portrait, Anime…"),
                        );
                        let enter =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (crate::theme::small_button(ui, "Create").clicked() || enter)
                            && !self.mcp_workchains.new_folder_name.trim().is_empty()
                        {
                            let raw = self.mcp_workchains.new_folder_name.trim().to_owned();
                            if let Some(created) = self.mcp_workchains.ensure_folder(&raw) {
                                self.mcp_workchains.folder_filter =
                                    WorkchainFolderFilter::Folder(created.clone());
                                self.mcp_workchains.notice =
                                    Some((false, format!("Created folder '{created}'.")));
                                self.settings_dirty = true;
                            }
                            self.mcp_workchains.new_folder_open = false;
                            self.mcp_workchains.new_folder_name.clear();
                        }
                        if crate::theme::small_button(ui, "Cancel").clicked() {
                            self.mcp_workchains.new_folder_open = false;
                            self.mcp_workchains.new_folder_name.clear();
                        }
                    });
                }

                if let WorkchainFolderFilter::Folder(active_folder) =
                    self.mcp_workchains.folder_filter.clone()
                {
                    ui.horizontal(|ui| {
                        let renaming = self
                            .mcp_workchains
                            .rename_folder_target
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case(&active_folder));
                        if renaming {
                            let resp = ui.add(
                                egui::TextEdit::singleline(
                                    &mut self.mcp_workchains.rename_folder_input,
                                )
                                .desired_width(160.0),
                            );
                            let enter =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if crate::theme::small_button(ui, "Apply").clicked() || enter {
                                let new_name = self.mcp_workchains.rename_folder_input.clone();
                                let dir = default_workflows_dir();
                                if self.mcp_workchains.rename_folder_in_dir(
                                    dir.as_deref(),
                                    &active_folder,
                                    &new_name,
                                ) {
                                    self.settings_dirty = true;
                                }
                                self.mcp_workchains.rename_folder_target = None;
                            }
                            if crate::theme::small_button(ui, "Cancel").clicked() {
                                self.mcp_workchains.rename_folder_target = None;
                            }
                        } else {
                            ui.weak(format!("Folder '{active_folder}':"));
                            if crate::theme::small_button(ui, "Rename").clicked() {
                                self.mcp_workchains.rename_folder_target =
                                    Some(active_folder.clone());
                                self.mcp_workchains.rename_folder_input = active_folder.clone();
                            }
                            if crate::theme::small_button(ui, "Delete Folder")
                                .on_hover_text(
                                    "Deletes this folder and moves its Workchains safely to Unfiled",
                                )
                                .clicked()
                            {
                                let dir = default_workflows_dir();
                                self.mcp_workchains
                                    .delete_folder_in_dir(dir.as_deref(), &active_folder);
                                self.settings_dirty = true;
                            }
                        }
                    });
                }

                // --- Saved Workchains bar (filtered by folder) ---
                ui.horizontal_wrapped(|ui| {
                    ui.strong("Saved:");
                    let visible: Vec<Workflow> = self
                        .mcp_workchains
                        .workflows
                        .iter()
                        .filter(|wf| match &self.mcp_workchains.folder_filter {
                            WorkchainFolderFilter::All => true,
                            WorkchainFolderFilter::Unfiled => wf.folder.is_none(),
                            WorkchainFolderFilter::Folder(f) => wf
                                .folder
                                .as_deref()
                                .is_some_and(|wff| wff.eq_ignore_ascii_case(f)),
                        })
                        .cloned()
                        .collect();
                    if visible.is_empty() {
                        ui.label(egui::RichText::new("(none in this folder)").weak());
                    } else {
                        for wf in &visible {
                            let label = if self.mcp_workchains.folder_filter
                                == WorkchainFolderFilter::All
                                && let Some(f) = wf.folder.as_deref()
                            {
                                format!("{} ({}) [{f}]", wf.name, wf.effects.len())
                            } else {
                                format!("{} ({})", wf.name, wf.effects.len())
                            };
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
                        .add_enabled(can_delete, crate::theme::CornerButton::new("Delete"))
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
                let folders = self.mcp_workchains.all_folders();
                egui::Grid::new("mcp_workchain_meta_grid")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Name:");
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.mcp_workchains.name)
                                        .desired_width(240.0)
                                        .hint_text("e.g. Anime Upscale & Cutout"),
                                )
                                .changed()
                            {
                                self.mcp_workchains.dirty = true;
                            }
                            ui.label("Folder:");
                            let folder_label = self
                                .mcp_workchains
                                .folder
                                .as_deref()
                                .unwrap_or("Unfiled");
                            let prev_folder = self.mcp_workchains.folder.clone();
                            egui::ComboBox::from_id_salt("mcp_workchain_folder_combo")
                                .selected_text(folder_label)
                                .width(120.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.mcp_workchains.folder,
                                        None,
                                        "Unfiled",
                                    );
                                    for f in &folders {
                                        ui.selectable_value(
                                            &mut self.mcp_workchains.folder,
                                            Some(f.clone()),
                                            format!("📁 {f}"),
                                        );
                                    }
                                });
                            if self.mcp_workchains.folder != prev_folder {
                                self.mcp_workchains.dirty = true;
                            }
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
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.mcp_workchains.description)
                                    .desired_width(440.0)
                                    .hint_text("Optional short description for MCP clients"),
                            )
                            .changed()
                        {
                            self.mcp_workchains.dirty = true;
                        }
                        ui.end_row();
                    });

                ui.add_space(6.0);

                // --- Ordered Steps (with drag-and-drop + inline settings) ---
                self.mcp_workchains.sync_step_expanded();
                let step_count = self.mcp_workchains.steps.len();
                let mut add_current_history = false;
                ui.horizontal(|ui| {
                    ui.strong(format!("Ordered Steps ({step_count})"));
                    if step_count > 1 {
                        ui.label(
                            egui::RichText::new("Drag ⠿ or use ↑/↓ to reorder")
                                .weak()
                                .small(),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::theme::small_button(ui, "+ Add Current History")
                            .on_hover_text(
                                "Import all filter/effect steps from the active tab's current undo history",
                            )
                            .clicked()
                        {
                            add_current_history = true;
                        }
                    });
                });
                if add_current_history {
                    self.add_current_history_to_workchain();
                }

                let mut move_up: Option<usize> = None;
                let mut move_down: Option<usize> = None;
                let mut duplicate_idx: Option<usize> = None;
                let mut remove_idx: Option<usize> = None;
                let mut drag_move: Option<(usize, usize)> = None;
                let accent = ui.visuals().selection.stroke.color;

                if step_count == 0 {
                    ui.label(
                        egui::RichText::new("No steps yet — pick a filter below and click + Add.")
                            .weak()
                            .italics(),
                    );
                } else {
                    let mut card_rects: Vec<egui::Rect> = Vec::with_capacity(step_count);

                    egui::ScrollArea::vertical()
                        .id_salt("mcp_workchain_steps_scroll")
                        .max_height(250.0)
                        .show(ui, |ui| {
                            for idx in 0..step_count {
                                let is_dragged = self.mcp_workchains.dragging_step == Some(idx);
                                let mut frame = egui::Frame::group(ui.style())
                                    .inner_margin(egui::Margin::symmetric(8, 6));
                                if is_dragged {
                                    frame = frame
                                        .stroke(egui::Stroke::new(1.5_f32, accent))
                                        .fill(accent.gamma_multiply(0.10));
                                }

                                let card_resp = frame.show(ui, |ui| {
                                    let info =
                                        inspect_step_line(idx, &self.mcp_workchains.steps[idx]);

                                    // Card header row
                                    ui.horizontal(|ui| {
                                        // Drag handle
                                        let handle_resp = ui
                                            .add(
                                                egui::Label::new(
                                                    egui::RichText::new("⠿").strong().size(15.0),
                                                )
                                                .sense(egui::Sense::drag()),
                                            )
                                            .on_hover_text("Drag to reorder step");
                                        if handle_resp.hovered() || is_dragged {
                                            ctx.set_cursor_icon(if is_dragged {
                                                egui::CursorIcon::Grabbing
                                            } else {
                                                egui::CursorIcon::Grab
                                            });
                                        }
                                        if handle_resp.drag_started() {
                                            self.mcp_workchains.dragging_step = Some(idx);
                                        }

                                        // Collapse / expand toggle
                                        let expanded = self.mcp_workchains.step_expanded[idx];
                                        let chevron = if expanded { "▾" } else { "▸" };
                                        if ui
                                            .add(
                                                egui::Button::new(chevron)
                                                    .frame(false)
                                                    .min_size(egui::vec2(16.0, 18.0)),
                                            )
                                            .on_hover_text(if expanded {
                                                "Collapse settings"
                                            } else {
                                                "Expand settings"
                                            })
                                            .clicked()
                                        {
                                            self.mcp_workchains.step_expanded[idx] = !expanded;
                                        }

                                        ui.strong(format!("{}.", idx + 1));

                                        if info.validation_error.is_some()
                                            && info.parsed_classical.is_none()
                                            && info.parsed_ai_json.is_none()
                                        {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(235, 95, 95),
                                                &info.title,
                                            );
                                        } else {
                                            ui.strong(&info.title);
                                            if !info.summary.is_empty() {
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "— {}",
                                                        info.summary
                                                    ))
                                                    .weak()
                                                    .small(),
                                                );
                                            }
                                        }

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if crate::theme::button(ui, "×").clicked() {
                                                    remove_idx = Some(idx);
                                                }
                                                if crate::theme::button(ui, "Dup")
                                                    .on_hover_text("Duplicate step")
                                                    .clicked()
                                                {
                                                    duplicate_idx = Some(idx);
                                                }
                                                if ui
                                                    .add_enabled(
                                                        idx + 1 < step_count,
                                                        crate::theme::CornerButton::new("↓"),
                                                    )
                                                    .clicked()
                                                {
                                                    move_down = Some(idx);
                                                }
                                                if ui
                                                    .add_enabled(
                                                        idx > 0,
                                                        crate::theme::CornerButton::new("↑"),
                                                    )
                                                    .clicked()
                                                {
                                                    move_up = Some(idx);
                                                }
                                            },
                                        );
                                    });

                                    // Inline parameter editor (collapsible)
                                    if self.mcp_workchains.step_expanded[idx] {
                                        ui.add_space(4.0);
                                        ui.indent(egui::Id::new(("mcp_step_body", idx)), |ui| {
                                            if let Some(mut spec) = info.parsed_classical {
                                                if edit_effect_spec_ui(ui, &mut spec)
                                                    && let Ok(serialized) =
                                                        serde_json::to_string(&spec)
                                                {
                                                    self.mcp_workchains.steps[idx] = serialized;
                                                    self.mcp_workchains.dirty = true;
                                                }
                                            } else if let Some(mut ai_val) = info.parsed_ai_json {
                                                if edit_ai_step_ui(ui, &mut ai_val) {
                                                    self.mcp_workchains.steps[idx] =
                                                        ai_val.to_string();
                                                    self.mcp_workchains.dirty = true;
                                                }
                                            }

                                            if let Some(err) = &info.validation_error {
                                                ui.colored_label(
                                                    egui::Color32::from_rgb(235, 95, 95),
                                                    egui::RichText::new(err).small(),
                                                );
                                            }

                                            ui.add_space(2.0);
                                            egui::CollapsingHeader::new(
                                                egui::RichText::new("Advanced JSON").weak().small(),
                                            )
                                            .id_salt(("mcp_step_raw_json", idx))
                                            .default_open(false)
                                            .show(
                                                ui,
                                                |ui| {
                                                    if ui
                                                        .add(
                                                            egui::TextEdit::singleline(
                                                                &mut self.mcp_workchains.steps[idx],
                                                            )
                                                            .font(egui::TextStyle::Monospace)
                                                            .desired_width(f32::INFINITY),
                                                        )
                                                        .changed()
                                                    {
                                                        self.mcp_workchains.dirty = true;
                                                    }
                                                },
                                            );
                                        });
                                    } else if let Some(err) = &info.validation_error {
                                        ui.colored_label(
                                            egui::Color32::from_rgb(235, 95, 95),
                                            egui::RichText::new(err).small(),
                                        );
                                    }
                                });

                                card_rects.push(card_resp.response.rect);
                            }

                            // Render drop target line and finalize drag on pointer release
                            if let Some(from_idx) = self.mcp_workchains.dragging_step {
                                let pointer_down = ctx.input(|i| i.pointer.any_down());
                                if let Some(pos) = ctx.pointer_interact_pos()
                                    && !card_rects.is_empty()
                                {
                                    let insert_slot = card_rects
                                        .iter()
                                        .position(|r| pos.y < r.center().y)
                                        .unwrap_or(card_rects.len());

                                    let line_y = if insert_slot == 0 {
                                        card_rects[0].top() - 2.0
                                    } else if insert_slot < card_rects.len() {
                                        0.5 * (card_rects[insert_slot - 1].bottom()
                                            + card_rects[insert_slot].top())
                                    } else {
                                        card_rects[card_rects.len() - 1].bottom() + 2.0
                                    };
                                    let left = card_rects[0].left();
                                    let right = card_rects[0].right();
                                    let painter = ui.painter();
                                    painter.line_segment(
                                        [egui::pos2(left, line_y), egui::pos2(right, line_y)],
                                        egui::Stroke::new(2.5_f32, accent),
                                    );
                                    painter.circle_filled(egui::pos2(left, line_y), 3.5, accent);
                                    painter.circle_filled(egui::pos2(right, line_y), 3.5, accent);

                                    if !pointer_down {
                                        let target = if insert_slot > from_idx {
                                            insert_slot - 1
                                        } else {
                                            insert_slot
                                        };
                                        drag_move = Some((from_idx, target));
                                        self.mcp_workchains.dragging_step = None;
                                    }
                                } else if !pointer_down {
                                    self.mcp_workchains.dragging_step = None;
                                }
                            }
                        });
                }

                if let Some((from, to)) = drag_move {
                    self.mcp_workchains.move_step(from, to);
                } else if let Some(i) = move_up {
                    self.mcp_workchains.move_step_up(i);
                } else if let Some(i) = move_down {
                    self.mcp_workchains.move_step_down(i);
                } else if let Some(i) = duplicate_idx {
                    self.mcp_workchains.duplicate_step(i);
                } else if let Some(i) = remove_idx {
                    self.mcp_workchains.remove_step(i);
                }

                ui.add_space(6.0);
                ui.separator();

                // --- Categorized, Sorted Filter Picker ---
                ui.horizontal(|ui| {
                    ui.strong("Add Filter");
                    ui.add_space(6.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.mcp_workchains.filter_search)
                            .desired_width(240.0)
                            .hint_text("Search filters…"),
                    );
                    if !self.mcp_workchains.filter_search.is_empty()
                        && ui
                            .add(egui::Button::new("×").frame(false))
                            .on_hover_text("Clear search")
                            .clicked()
                    {
                        self.mcp_workchains.filter_search.clear();
                    }
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    crate::theme::selectable_value(
                        ui,
                        &mut self.mcp_workchains.filter_category,
                        None,
                        "All",
                    );
                    for cat in EffectCategory::ALL {
                        crate::theme::selectable_value(
                            ui,
                            &mut self.mcp_workchains.filter_category,
                            Some(cat),
                            cat.label(),
                        );
                    }
                });

                ui.add_space(4.0);
                let entries = filtered_picker_entries(
                    self.mcp_workchains.filter_category,
                    &self.mcp_workchains.filter_search,
                );
                let show_group_headers = self.mcp_workchains.filter_category.is_none();

                if entries.is_empty() {
                    ui.label(egui::RichText::new("No matching filters.").weak().italics());
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("mcp_filter_picker_scroll")
                        .max_height(190.0)
                        .show(ui, |ui| {
                            let mut last_category: Option<EffectCategory> = None;
                            for entry in &entries {
                                if show_group_headers && last_category != Some(entry.category()) {
                                    if last_category.is_some() {
                                        ui.add_space(4.0);
                                    }
                                    ui.label(
                                        egui::RichText::new(entry.category().label())
                                            .strong()
                                            .small()
                                            .color(accent),
                                    );
                                    last_category = Some(entry.category());
                                }

                                match entry {
                                    PickerEntry::Classical {
                                        title, id, spec, ..
                                    } => {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            ui.label(*title);
                                            ui.label(
                                                egui::RichText::new(id).monospace().weak().small(),
                                            );
                                            if crate::theme::button(ui, "+ Add").clicked() {
                                                let initial = initial_workchain_spec(*spec);
                                                self.mcp_workchains.add_classical_step(initial);
                                            }
                                        });
                                    }
                                    PickerEntry::Ai { title, id } => {
                                        let models = ai_models_with_labels(id);
                                        let selected_model = self
                                            .mcp_workchains
                                            .selected_ai_models
                                            .entry((*id).to_owned())
                                            .or_default();
                                        if !selected_model.is_empty()
                                            && !models.iter().any(|(mid, _)| mid == selected_model)
                                        {
                                            selected_model.clear();
                                        }
                                        let selected_label = if selected_model.is_empty() {
                                            "(auto model)".to_owned()
                                        } else {
                                            models
                                                .iter()
                                                .find(|(mid, _)| mid == selected_model)
                                                .map(|(_, label)| label.clone())
                                                .unwrap_or_else(|| selected_model.clone())
                                        };

                                        let mut add_clicked = false;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            ui.label(*title);
                                            egui::ComboBox::from_id_salt((
                                                "mcp_picker_ai_model",
                                                *id,
                                            ))
                                            .width(210.0)
                                            .selected_text(selected_label)
                                            .show_ui(
                                                ui,
                                                |ui| {
                                                    ui.selectable_value(
                                                        selected_model,
                                                        String::new(),
                                                        "(auto model)",
                                                    );
                                                    for (mid, label) in &models {
                                                        ui.selectable_value(
                                                            selected_model,
                                                            mid.clone(),
                                                            label,
                                                        );
                                                    }
                                                },
                                            );
                                            if crate::theme::button(ui, "+ Add").clicked() {
                                                add_clicked = true;
                                            }
                                        });

                                        if add_clicked {
                                            let chosen = self
                                                .mcp_workchains
                                                .selected_ai_models
                                                .get(*id)
                                                .cloned()
                                                .unwrap_or_default();
                                            self.mcp_workchains.add_ai_step(
                                                id,
                                                if chosen.is_empty() {
                                                    None
                                                } else {
                                                    Some(chosen.as_str())
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        });
                }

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

                ui.add_space(6.0);
                ui.separator();
                self.workchain_preview_section(ui);

                ui.add_space(8.0);
                ui.separator();

                // --- Bottom Action Buttons ---
                let has_ai_step = self.mcp_workchains.has_ai_step();
                if has_ai_step {
                    ui.label(
                        egui::RichText::new(
                            "Chains with AI steps run via `vpaint --mcp` (`batch_apply`) or Effects → AI.",
                        )
                        .weak()
                        .small(),
                    );
                }
                ui.horizontal(|ui| {
                    let save_label = if self.mcp_workchains.dirty {
                        "Save Workchain *"
                    } else {
                        "Save Workchain"
                    };
                    if ui
                        .add(crate::theme::CornerButton::new(save_label))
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
                    if self.mcp_workchains.dirty {
                        ui.colored_label(
                            egui::Color32::from_rgb(230, 175, 70),
                            egui::RichText::new("* Unsaved changes").small(),
                        );
                    }
                    let can_run = !has_ai_step && !self.mcp_workchains.steps.is_empty();
                    let run_resp = ui
                        .add_enabled(
                            can_run && !self.doc.active_layer().is_group(),
                            crate::theme::CornerButton::new("Run on Active Layer"),
                        )
                        .on_disabled_hover_text(if self.doc.active_layer().is_group() {
                            "Active selection is a group — select a bitmap layer first."
                        } else if has_ai_step {
                            "Workchains containing AI steps cannot run synchronously here — save and run via `vpaint --mcp` (`batch_apply`) or Effects → AI."
                        } else {
                            "Add at least one classical step to run on the active layer."
                        });
                    if run_resp.clicked() {
                        match self.mcp_workchains.parse_steps_for_run() {
                            Ok(steps) => {
                                let wf_name = if self.mcp_workchains.name.trim().is_empty() {
                                    "Untitled Workchain".to_owned()
                                } else {
                                    self.mcp_workchains.name.trim().to_owned()
                                };
                                run_requested = Some((wf_name, steps));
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
            self.discard_workchain_live_preview();
        }
    }

    /// Runs a Workchain's classical effect steps on the active bitmap layer as one undo step.
    pub(crate) fn run_workchain_on_active_layer(&mut self, steps: &[ChainStep], wf_name: &str) {
        if let Some(ai) = steps.iter().find_map(ChainStep::as_ai) {
            self.discard_live_effect_preview();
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
        let sanitized_specs: Vec<EffectSpec> = steps
            .iter()
            .filter_map(ChainStep::as_classical)
            .map(EffectSpec::sanitized)
            .collect();
        let preview_hit = self.workchain_live_preview.as_ref().and_then(|preview| {
            let cur_layer = self.doc.active_layer();
            let base_layer = preview.base.active_layer();
            let same_layer = cur_layer.id == base_layer.id
                && !cur_layer.is_group()
                && cur_layer.surface.width() == base_layer.surface.width()
                && cur_layer.surface.height() == base_layer.surface.height();
            let same_sel = self.doc.selection().map(vpaint_core::Selection::revision)
                == preview.base.selection().map(vpaint_core::Selection::revision);
            (same_layer && same_sel && preview.last_specs == sanitized_specs)
                .then(|| cur_layer.surface.clone())
        });

        self.discard_live_effect_preview();
        if self.doc.active_layer().is_group() {
            self.mcp_workchains.notice = Some((
                true,
                "Active selection is a group — select a bitmap layer first.".to_owned(),
            ));
            return;
        }

        let base = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let mut gpu_warnings = Vec::new();
        let current = if let Some(cached) = preview_hit {
            cached
        } else {
            let mut cur = base.clone();
            let mut idx = 0usize;
            while idx < sanitized_specs.len() {
                let spec = sanitized_specs[idx];
                if spec.is_identity() {
                    idx += 1;
                    continue;
                }
                if selection.is_none() && !spec.runs_on_cpu_only() && self.gpu.is_gpu() {
                    let mut end = idx + 1;
                    while end < sanitized_specs.len()
                        && !sanitized_specs[end].is_identity()
                        && !sanitized_specs[end].runs_on_cpu_only()
                    {
                        end += 1;
                    }
                    if end - idx >= 2 {
                        let run = &sanitized_specs[idx..end];
                        match self.gpu.apply_effect_chain(&cur, run) {
                            Some(Ok(surface)) => {
                                if surface.width() != cur.width()
                                    || surface.height() != cur.height()
                                {
                                    self.mcp_workchains.notice = Some((
                                        true,
                                        "Effect chain changed layer dimensions; aborted.".to_owned(),
                                    ));
                                    return;
                                }
                                cur = surface;
                                idx = end;
                                continue;
                            }
                            Some(Err(err)) => {
                                gpu_warnings.push(err);
                            }
                            None => {}
                        }
                    }
                }
                let effected = if spec.runs_on_cpu_only() {
                    vpaint_core::apply_effect_with_selection(&cur, &spec, selection.as_ref())
                } else {
                    match self.gpu.apply_effect(&cur, &spec) {
                        Some(Ok(surface)) => surface,
                        Some(Err(err)) => {
                            gpu_warnings.push(err);
                            vpaint_core::apply_effect_with_selection(
                                &cur,
                                &spec,
                                selection.as_ref(),
                            )
                        }
                        None => vpaint_core::apply_effect_with_selection(
                            &cur,
                            &spec,
                            selection.as_ref(),
                        ),
                    }
                };
                if effected.width() != cur.width() || effected.height() != cur.height() {
                    self.mcp_workchains.notice = Some((
                        true,
                        format!(
                            "Effect `{}` changed layer dimensions; aborted.",
                            spec.label()
                        ),
                    ));
                    return;
                }
                cur = vpaint_core::apply_masked(&cur, &effected, selection.as_ref());
                idx += 1;
            }
            cur
        };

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
    let target = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&target)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("explorer failed: {err}"))
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("--")
            .arg(&target)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("open failed: {err}"))
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&target)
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
    fn mcp_create_add_reorder_save_load_and_delete_workchain() {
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
    fn mcp_duplicate_and_invalid_step_validation() {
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

    #[test]
    fn mcp_move_step_reorders_and_preserves_expanded_state() {
        let mut state = McpWorkchainState::default();
        state.add_classical_step(EffectSpec::Invert);
        state.add_classical_step(EffectSpec::Grayscale);
        state.add_classical_step(EffectSpec::Sepia);
        state.add_classical_step(EffectSpec::AutoLevel);
        state.step_expanded = vec![true, false, true, false];

        // Move forward (0 -> 2)
        state.move_step(0, 2);
        assert_eq!(
            state.steps,
            vec!["\"grayscale\"", "\"sepia\"", "\"invert\"", "\"auto_level\""]
        );
        assert_eq!(state.step_expanded, vec![false, true, true, false]);

        // Move backward (3 -> 0, to front)
        state.move_step(3, 0);
        assert_eq!(
            state.steps,
            vec!["\"auto_level\"", "\"grayscale\"", "\"sepia\"", "\"invert\""]
        );
        assert_eq!(state.step_expanded, vec![false, false, true, true]);

        // Move to back (1 -> 3)
        state.move_step(1, 3);
        assert_eq!(
            state.steps,
            vec!["\"auto_level\"", "\"sepia\"", "\"invert\"", "\"grayscale\""]
        );
        assert_eq!(state.step_expanded, vec![false, true, true, false]);

        // No-op and out-of-bounds moves are ignored
        let snapshot = (state.steps.clone(), state.step_expanded.clone());
        state.move_step(2, 2);
        state.move_step(0, 99);
        state.move_step(99, 0);
        assert_eq!((state.steps, state.step_expanded), snapshot);
    }

    #[test]
    fn mcp_picker_lists_all_classical_and_ai_effects_sorted() {
        let all = filtered_picker_entries(None, "");
        assert_eq!(all.len(), EffectSpec::ALL.len() + ALL_AI_EFFECT_NAMES.len());

        let blur = filtered_picker_entries(Some(EffectCategory::Blur), "");
        assert!(!blur.is_empty());
        assert!(blur.iter().all(|e| e.category() == EffectCategory::Blur));

        let ai = filtered_picker_entries(Some(EffectCategory::Ai), "");
        assert_eq!(ai.len(), ALL_AI_EFFECT_NAMES.len());

        let search = filtered_picker_entries(None, "gaussian_blur");
        assert!(search.iter().any(|e| e.id_str() == "gaussian_blur"));
    }

    #[test]
    fn mcp_workchain_dirty_collision_rename_and_unnamed_run() {
        let dir = temp_workflows_dir("rename_collision");
        let mut state = McpWorkchainState::default();
        state.new_workchain();
        assert!(!state.dirty);
        state.name = "My Workchain".to_owned();
        state.add_classical_step(EffectSpec::Invert);
        assert!(state.dirty);
        state.save_to_dir(&dir).unwrap();
        assert!(!state.dirty);
        assert_eq!(state.selected_id.as_deref(), Some("my-workchain"));

        // + New generates a non-colliding default name.
        state.new_workchain();
        assert_ne!(state.name, "My Workchain");
        assert!(!state.dirty);

        // Unselected save with colliding name is rejected.
        state.name = "My Workchain".to_owned();
        state.add_classical_step(EffectSpec::Grayscale);
        assert!(state.save_to_dir(&dir).is_err());

        // Clean rename moves old file to new slug.
        let wf = state.workflows[0].clone();
        state.load_into_editor(&wf);
        assert!(!state.dirty);
        state.name = "Renamed Chain".to_owned();
        state.save_to_dir(&dir).unwrap();
        assert_eq!(state.selected_id.as_deref(), Some("renamed-chain"));
        assert_eq!(state.workflows.len(), 1);
        assert_eq!(state.workflows[0].id, "renamed-chain");

        // Unnamed classical chain can still parse steps for Run on Active Layer.
        state.name.clear();
        assert!(state.parse_steps_for_run().is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workchains_dialog_default_size_is_large_enough() {
        let full = EditorApp::workchains_dialog_default_size(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1920.0, 1200.0),
        ));
        assert!(
            (740.0..=900.0).contains(&full.x) && (580.0..=720.0).contains(&full.y),
            "default size was {full:?}"
        );
        let small = EditorApp::workchains_dialog_default_size(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        ));
        assert!(
            small.x >= 740.0 && small.y >= 580.0,
            "small-screen size was {small:?}"
        );
    }

    #[test]
    fn workchain_duplicate_step_and_stack_order() {
        let mut state = McpWorkchainState::default();
        state.new_workchain();
        state.add_classical_step(EffectSpec::Invert);
        state.add_classical_step(EffectSpec::Grayscale);
        state.dirty = false;

        state.duplicate_step(0);
        assert!(state.dirty);
        assert_eq!(state.steps.len(), 3);
        assert_eq!(state.steps[0], state.steps[1]);
        assert!(state.steps[2].contains("grayscale"));
        assert!(state.step_expanded[1]);

        state.move_step_down(0);
        state.remove_step(2);
        assert_eq!(state.steps.len(), 2);
    }

    #[test]
    fn workchain_live_preview_updates_restores_and_respects_selection_and_undo() {
        let mut doc = vpaint_core::Document::new(4, 4);
        let red = vpaint_core::Rgba8::new(200, 40, 20, 255);
        doc.active_layer_mut().surface.fill(red);
        let mut sel = vpaint_core::Selection::empty(4, 4);
        sel.add_rect(vpaint_core::geom::Rect::new(0, 0, 2, 2));
        doc.set_selection(Some(sel));

        let mut app = EditorApp::test_new(doc);
        app.show_mcp_workchains_dialog = true;
        app.show_effect_preview = true;

        let orig_surface = app.doc.active_layer().surface.clone();
        let initial_undo_len = app.history.undo_len();

        // 1. Live preview of a 2-step chain updates only selected pixels, with 0 history entries.
        let chain1 = vec![EffectSpec::Invert, EffectSpec::Grayscale];
        assert!(app.update_workchain_live_preview(&chain1).is_none());
        assert!(app.workchain_live_preview.is_some());
        assert_eq!(
            app.active_gui_lock(),
            Some(crate::edit_lock::EditLock::LiveEffectPreview)
        );
        assert_eq!(app.history.undo_len(), initial_undo_len);
        assert_ne!(
            app.doc.active_layer().surface.pixels()[0],
            red,
            "selected pixel should reflect live workchain preview"
        );
        assert_eq!(
            app.doc.active_layer().surface.pixels()[15],
            red,
            "unselected pixel must stay untouched"
        );

        // 2. Changing chain order/params after throttle updates the live preview.
        if let Some(p) = &mut app.workchain_live_preview {
            p.last_update -= std::time::Duration::from_secs(1);
        }
        let preview1_px = app.doc.active_layer().surface.pixels()[0];
        let chain2 = vec![EffectSpec::Invert];
        assert!(app.update_workchain_live_preview(&chain2).is_none());
        assert_ne!(
            app.doc.active_layer().surface.pixels()[0],
            preview1_px,
            "changing chain steps must update live preview"
        );

        // 3. Cancel / Close restores exact original document with no history entry.
        app.show_mcp_workchains_dialog = false;
        app.finish_live_effect_preview();
        assert!(app.workchain_live_preview.is_none());
        assert_eq!(app.doc.active_layer().surface, orig_surface);
        assert_eq!(app.history.undo_len(), initial_undo_len);

        // 4. Running while live preview is active commits exactly ONE undo step.
        app.show_mcp_workchains_dialog = true;
        assert!(app.update_workchain_live_preview(&chain1).is_none());
        let steps = vec![
            ChainStep::Classical(EffectSpec::Invert),
            ChainStep::Classical(EffectSpec::Grayscale),
        ];
        app.run_workchain_on_active_layer(&steps, "Test Chain");
        assert!(app.workchain_live_preview.is_none());
        assert_eq!(app.history.undo_len(), initial_undo_len + 1);
        let committed_surface = app.doc.active_layer().surface.clone();
        assert_ne!(committed_surface.pixels()[0], red);
        assert_eq!(committed_surface.pixels()[15], red);

        // Undo restores original; redo reapplies committed result.
        app.undo();
        assert_eq!(app.doc.active_layer().surface, orig_surface);
        app.redo();
        assert_eq!(app.doc.active_layer().surface, committed_surface);
    }

    #[test]
    fn workchain_live_preview_and_run_handle_group_ai_and_invalid_steps_safely() {
        let doc = vpaint_core::Document::new(4, 4);
        let orig_surface = doc.active_layer().surface.clone();
        let mut app = EditorApp::test_new(doc);
        let initial_undo_len = app.history.undo_len();

        // 1. AI step cannot run synchronously: no mutation, no history entry, clear error notice.
        app.mcp_workchains.new_workchain();
        app.mcp_workchains.add_classical_step(EffectSpec::Invert);
        app.mcp_workchains.add_ai_step("upscale", None);
        let parsed = app.mcp_workchains.parse_steps_for_run().unwrap();
        app.run_workchain_on_active_layer(&parsed, "With AI");
        assert_eq!(app.doc.active_layer().surface, orig_surface);
        assert_eq!(app.history.undo_len(), initial_undo_len);
        assert!(matches!(app.mcp_workchains.notice, Some((true, _))));

        // 2. Invalid JSON step is caught cleanly.
        app.mcp_workchains.new_workchain();
        app.mcp_workchains.steps.push("{not-json".to_owned());
        assert!(app.mcp_workchains.parse_steps_for_run().is_err());

        // 3. Group layer selected: live preview is discarded and run aborts cleanly.
        app.add_group();
        assert!(app.doc.active_layer().is_group());
        assert!(
            app.update_workchain_live_preview(&[EffectSpec::Invert])
                .is_none()
        );
        assert!(app.workchain_live_preview.is_none());
        app.run_workchain_on_active_layer(&[ChainStep::Classical(EffectSpec::Invert)], "On Group");
        assert!(matches!(app.mcp_workchains.notice, Some((true, _))));
        assert_eq!(app.history.undo_len(), initial_undo_len + 1); // only add_group_layer
    }

    #[test]
    fn workchain_folders_crud_rename_and_safe_delete() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_wc_folders_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut state = McpWorkchainState::default();
        state.ensure_folder("Glitch");
        state.ensure_folder("Color");
        assert_eq!(state.all_folders(), vec!["Color", "Glitch"]);

        // Save a Workchain inside "Glitch".
        state.new_workchain();
        state.name = "Datamosh Chain".to_owned();
        state.folder = Some("Glitch".to_owned());
        state.add_classical_step(EffectSpec::Invert);
        state.save_to_dir(&dir);
        assert_eq!(state.workflows.len(), 1);
        assert_eq!(state.workflows[0].folder.as_deref(), Some("Glitch"));

        // Save an unfiled Workchain.
        state.new_workchain();
        state.name = "Quick Sharpen".to_owned();
        state.folder = None;
        state.add_classical_step(EffectSpec::Grayscale);
        state.save_to_dir(&dir);
        assert_eq!(state.workflows.len(), 2);

        // Rename "Glitch" -> "Cyberpunk" updates both folder list and saved JSON on disk.
        state.rename_folder_in_dir(Some(&dir), "Glitch", "Cyberpunk");
        assert!(state.folders.contains(&"Cyberpunk".to_owned()));
        assert!(!state.folders.contains(&"Glitch".to_owned()));
        let reloaded = vpaint_headless::list_workflows(&dir);
        let cyber = reloaded
            .iter()
            .find(|wf| wf.name == "Datamosh Chain")
            .expect("renamed workflow persisted");
        assert_eq!(cyber.folder.as_deref(), Some("Cyberpunk"));
        let unfiled = reloaded
            .iter()
            .find(|wf| wf.name == "Quick Sharpen")
            .expect("unfiled workflow untouched");
        assert_eq!(unfiled.folder, None);

        // Deleting "Cyberpunk" moves its Workchains to Unfiled without deleting them.
        state.delete_folder_in_dir(Some(&dir), "Cyberpunk");
        assert!(!state.folders.contains(&"Cyberpunk".to_owned()));
        let after_delete = vpaint_headless::list_workflows(&dir);
        assert_eq!(after_delete.len(), 2);
        assert!(after_delete.iter().all(|wf| wf.folder.is_none()));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
