//! Shared user-editable MCP/Editor Workchain store.
//!
//! Workchains are saved as JSON files (`<id>.json`) inside the user's workflows
//! directory (`$VPAINT_WORKFLOWS_DIR`, `$XDG_CONFIG_HOME/vpaint/workflows`,
//! `$HOME/.config/vpaint/workflows`, or `%APPDATA%\vpaint\workflows` on Windows).
//! Both the Editor (`MCP → Workchains…`) and the headless MCP server
//! (`vpaint --mcp` / `vpaint-mcp`) read and write this exact directory.

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::recipe::{ChainStep, parse_step_value};

/// Schema version for saved Workchain JSON files.
pub const WORKFLOW_VERSION: u32 = 1;

/// Environment variable overriding the default Workchains directory.
pub const ENV_WORKFLOWS_DIR: &str = "VPAINT_WORKFLOWS_DIR";

static WORKFLOW_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A saved, reusable effect chain (classical `EffectSpec` and/or `{"ai": ...}` steps).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub effects: Vec<Value>,
}

/// Returns the default directory where user Workchains are stored.
///
/// Precedence:
/// 1. `VPAINT_WORKFLOWS_DIR` (if set and non-empty)
/// 2. `XDG_CONFIG_HOME/vpaint/workflows` (if set and non-empty)
/// 3. On Windows: `%APPDATA%\vpaint\workflows` (if set and non-empty)
/// 4. `$HOME/.config/vpaint/workflows` (or `%USERPROFILE%\.config\vpaint\workflows` on Windows)
pub fn default_workflows_dir() -> Option<PathBuf> {
    if let Some(dir) = non_empty_env_path(ENV_WORKFLOWS_DIR) {
        return Some(dir);
    }
    if let Some(xdg) = non_empty_env_path("XDG_CONFIG_HOME") {
        return Some(xdg.join("vpaint").join("workflows"));
    }
    #[cfg(target_os = "windows")]
    if let Some(appdata) = non_empty_env_path("APPDATA") {
        return Some(appdata.join("vpaint").join("workflows"));
    }
    if let Some(home) = non_empty_env_path("HOME") {
        return Some(home.join(".config").join("vpaint").join("workflows"));
    }
    #[cfg(target_os = "windows")]
    if let Some(profile) = non_empty_env_path("USERPROFILE") {
        return Some(profile.join(".config").join("vpaint").join("workflows"));
    }
    None
}

fn non_empty_env_path(var: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(var)?;
    if let Some(s) = raw.to_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        return Some(PathBuf::from(trimmed));
    }
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

/// Converts a human-readable Workchain name into a safe slug (`[a-z0-9_-]`).
/// Falls back to `"workflow"` if no valid characters remain.
pub fn slugify_workflow_id(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_sep = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if ch == '_' || ch == '-' {
            if !out.is_empty() && !prev_sep {
                out.push(ch);
                prev_sep = true;
            }
        } else if !out.is_empty() && !prev_sep {
            out.push('-');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        "workflow".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Returns `true` if `id` is a valid non-empty Workchain slug (`[a-z0-9_-]`)
/// with no path separators or traversal components.
pub fn is_valid_workflow_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Validates a [`Workflow`] and parses all of its `effects` into [`ChainStep`]s.
pub fn validate_workflow(wf: &Workflow) -> Result<Vec<ChainStep>, String> {
    if wf.version != WORKFLOW_VERSION {
        return Err(format!(
            "unsupported workflow version {} (expected {WORKFLOW_VERSION})",
            wf.version
        ));
    }
    if wf.name.trim().is_empty() {
        return Err("workflow `name` must not be empty".to_owned());
    }
    if !is_valid_workflow_id(&wf.id) {
        return Err(format!(
            "invalid workflow `id` `{}` (must be non-empty and contain only [a-z0-9_-])",
            wf.id
        ));
    }
    if wf.effects.is_empty() {
        return Err("workflow `effects` must contain at least one step".to_owned());
    }
    let mut steps = Vec::with_capacity(wf.effects.len());
    for (index, val) in wf.effects.iter().enumerate() {
        let step = parse_step_value(index, val.clone()).map_err(|err| err.to_string())?;
        steps.push(step);
    }
    Ok(steps)
}

/// Lists all valid `*.json` Workchains in `dir`, sorted case-insensitively by `name`.
/// Corrupt or invalid JSON files are skipped with a warning on `stderr`.
pub fn list_workflows(dir: &Path) -> Vec<Workflow> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut workflows = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with('.') {
            continue;
        }
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        const MAX_WORKFLOW_FILE_BYTES: u64 = 4 * 1024 * 1024;
        let bytes = match vpaint_io::read_regular_file_capped(&path, MAX_WORKFLOW_FILE_BYTES) {
            Ok(b) => b,
            Err(err) => {
                eprintln!(
                    "vpaint: warning: skipping unreadable workflow `{}`: {err}",
                    path.display()
                );
                continue;
            }
        };
        let wf: Workflow = match serde_json::from_slice(&bytes) {
            Ok(w) => w,
            Err(err) => {
                eprintln!(
                    "vpaint: warning: skipping corrupt workflow `{}`: {err}",
                    path.display()
                );
                continue;
            }
        };
        if let Err(err) = validate_workflow(&wf) {
            eprintln!(
                "vpaint: warning: skipping invalid workflow `{}`: {err}",
                path.display()
            );
            continue;
        }
        workflows.push(wf);
    }
    workflows.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    workflows
}

/// Loads a Workchain from `dir` matching exact `id` or case-insensitive `name`.
pub fn load_workflow(dir: &Path, id_or_name: &str) -> Result<Workflow, String> {
    let needle = id_or_name.trim();
    if needle.is_empty() {
        return Err("workflow id or name must not be empty".to_owned());
    }
    let all = list_workflows(dir);
    if let Some(wf) = all.iter().find(|w| w.id == needle) {
        return Ok(wf.clone());
    }
    if let Some(wf) = all.iter().find(|w| w.name.eq_ignore_ascii_case(needle)) {
        return Ok(wf.clone());
    }
    if let Some(wf) = all.iter().find(|w| w.id.eq_ignore_ascii_case(needle)) {
        return Ok(wf.clone());
    }
    if all.is_empty() {
        Err(format!(
            "workflow `{needle}` not found (no saved workflows in `{}`)",
            dir.display()
        ))
    } else {
        let available: Vec<&str> = all.iter().map(|w| w.id.as_str()).collect();
        Err(format!(
            "workflow `{needle}` not found (available: {})",
            available.join(", ")
        ))
    }
}

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        for attempt in 0..5 {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied && attempt < 4 => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!()
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(from, to)
    }
}

/// Validates and atomically saves `wf` to `<dir>/<id>.json` via temp file + rename.
pub fn save_workflow(dir: &Path, wf: &Workflow) -> Result<PathBuf, String> {
    validate_workflow(wf)?;
    fs::create_dir_all(dir).map_err(|err| {
        format!(
            "failed to create workflows directory `{}`: {err}",
            dir.display()
        )
    })?;

    let target = dir.join(format!("{}.json", wf.id));
    let payload = serde_json::to_string_pretty(wf)
        .map_err(|err| format!("failed to serialize workflow `{}`: {err}", wf.id))?;

    let mut tmp_path = None;
    for _ in 0..16 {
        let unique = WORKFLOW_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut name = OsString::from(".");
        name.push(format!(
            "{}.json.vpaint-wf.{}.{unique}.tmp",
            wf.id,
            std::process::id()
        ));
        let candidate = dir.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(err) = file
                    .write_all(payload.as_bytes())
                    .and_then(|()| file.write_all(b"\n"))
                    .and_then(|()| file.flush())
                {
                    let _ = fs::remove_file(&candidate);
                    return Err(format!(
                        "failed to write workflow `{}`: {err}",
                        target.display()
                    ));
                }
                tmp_path = Some(candidate);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!(
                    "failed to create temp workflow file in `{}`: {err}",
                    dir.display()
                ));
            }
        }
    }
    let tmp = tmp_path.ok_or_else(|| {
        format!(
            "could not reserve unique temp workflow file in `{}`",
            dir.display()
        )
    })?;
    if let Err(err) = rename_with_retry(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to move workflow into `{}`: {err}",
            target.display()
        ));
    }
    Ok(target)
}

/// Safely removes `<dir>/<id>.json`, refusing invalid IDs / path traversal.
pub fn delete_workflow(dir: &Path, id: &str) -> Result<(), String> {
    if !is_valid_workflow_id(id) {
        return Err(format!(
            "invalid workflow id `{id}` (must contain only [a-z0-9_-]; path traversal refused)"
        ));
    }
    let target = dir.join(format!("{id}.json"));
    if !target.exists() {
        return Err(format!(
            "workflow `{id}` not found at `{}`",
            target.display()
        ));
    }
    fs::remove_file(&target)
        .map_err(|err| format!("failed to delete workflow `{}`: {err}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(tag: &str) -> PathBuf {
        let n = WORKFLOW_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("vpaint-wf-test-{}-{}-{tag}", std::process::id(), n));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn slugify_handles_punctuation_unicode_and_empty() {
        assert_eq!(
            slugify_workflow_id("Anime Upscale & Cutout"),
            "anime-upscale-cutout"
        );
        assert_eq!(
            slugify_workflow_id("portrait_blur 2.0"),
            "portrait_blur-2-0"
        );
        assert_eq!(slugify_workflow_id("  ---  "), "workflow");
        assert_eq!(slugify_workflow_id(""), "workflow");
        assert_eq!(slugify_workflow_id("../etc/passwd"), "etc-passwd");
    }

    #[test]
    fn save_load_list_and_delete_roundtrip() {
        let dir = temp_dir("roundtrip");
        let wf_b = Workflow {
            version: WORKFLOW_VERSION,
            id: "zebra_look".to_owned(),
            name: "Zebra Look".to_owned(),
            description: "High contrast grayscale".to_owned(),
            folder: Some("Glitch".to_owned()),
            effects: vec![json!("invert"), json!({"gaussian_blur": {"radius": 1.5}})],
        };
        let wf_a = Workflow {
            version: WORKFLOW_VERSION,
            id: "anime_cutout".to_owned(),
            name: "anime cutout".to_owned(),
            description: "AI matte + unsharp".to_owned(),
            folder: None,
            effects: vec![
                json!({"ai": {"effect": "matte", "model": "isnet-anime"}}),
                json!({"sharpen": {"amount": 0.4}}),
            ],
        };

        let p_b = save_workflow(&dir, &wf_b).unwrap();
        let p_a = save_workflow(&dir, &wf_a).unwrap();
        assert!(p_b.is_file());
        assert!(p_a.is_file());

        // Write a corrupt JSON file — list_workflows should skip it cleanly.
        fs::write(dir.join("broken.json"), "{ not valid json").unwrap();

        let listed = list_workflows(&dir);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "anime_cutout");
        assert_eq!(listed[1].id, "zebra_look");
        assert_eq!(listed[1].folder.as_deref(), Some("Glitch"));

        // Load by exact id and by case-insensitive name.
        assert_eq!(load_workflow(&dir, "zebra_look").unwrap(), wf_b);
        assert_eq!(load_workflow(&dir, "ANIME CUTOUT").unwrap(), wf_a);
        assert!(load_workflow(&dir, "does_not_exist").is_err());

        // Delete works and removes the file.
        delete_workflow(&dir, "zebra_look").unwrap();
        assert!(!p_b.exists());
        assert_eq!(list_workflows(&dir).len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_invalid_steps_and_schema() {
        let dir = temp_dir("invalid");
        let bad_step = Workflow {
            version: WORKFLOW_VERSION,
            id: "bad_step".to_owned(),
            name: "Bad Step".to_owned(),
            description: String::new(),
            folder: None,
            effects: vec![json!({"not_a_real_effect": {"foo": 1}})],
        };
        assert!(validate_workflow(&bad_step).is_err());
        assert!(save_workflow(&dir, &bad_step).is_err());

        let empty_effects = Workflow {
            version: WORKFLOW_VERSION,
            id: "empty".to_owned(),
            name: "Empty".to_owned(),
            description: String::new(),
            folder: None,
            effects: vec![],
        };
        assert!(validate_workflow(&empty_effects).is_err());

        let bad_version = Workflow {
            version: 99,
            id: "v99".to_owned(),
            name: "V99".to_owned(),
            description: String::new(),
            folder: None,
            effects: vec![json!("invert")],
        };
        assert!(validate_workflow(&bad_version).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_path_traversal_on_save_and_delete() {
        let dir = temp_dir("traversal");
        for bad_id in [
            "../escape",
            "a/b",
            "a\\b",
            ".",
            "..",
            "UPPER",
            "has space",
            "",
        ] {
            assert!(!is_valid_workflow_id(bad_id), "expected invalid: {bad_id}");
            let wf = Workflow {
                version: WORKFLOW_VERSION,
                id: bad_id.to_owned(),
                name: "Bad".to_owned(),
                description: String::new(),
                folder: None,
                effects: vec![json!("invert")],
            };
            assert!(save_workflow(&dir, &wf).is_err());
            assert!(delete_workflow(&dir, bad_id).is_err());
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
