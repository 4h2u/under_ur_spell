//! AI sidecar effect parsing, model/sidecar resolution, and execution for
//! `vpaint --headless`.
//!
//! All sidecar argument vectors, temp-file handling, timeout enforcement, and
//! colorize/blend post-processing are delegated to [`vpaint_ai::invoke`] and
//! [`vpaint_ai::colorize`], matching the editor without duplicating logic.
//! Models and runtimes are resolved from the exact same `vpaint_core::ai_models`
//! store as the editor; nothing is ever auto-downloaded.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use vpaint_ai::colorize::{apply_colorize_settings, run_dacon_oneshot_surface};
use vpaint_ai::invoke::{
    InvokeError, SidecarJob, blend_surfaces, format_sam_points, infer_upscale_factor,
    run_sidecar_job_detailed,
};
use vpaint_core::ai_models::{
    AiTask, InstalledPack, PackKind, builtin_registry, bundled_sidecar_path, default_ai_dir,
    list_installed, recommended_pack_ids,
};
use vpaint_core::{Selection, Surface, apply_masked};

use crate::args::Device;
use crate::mask::load_mask;
use crate::{HeadlessError, load_single_image};

/// Environment variable overriding the AI sidecar executable path.
pub const ENV_AI_SIDECAR: &str = "VPAINT_AI_SIDECAR";
/// Environment variable overriding the DACoN reference-colorize sidecar path.
pub const ENV_DACON_SIDECAR: &str = "VPAINT_DACON_SIDECAR";
/// Environment variable overriding the installed AI model/runtime directory.
pub const ENV_AI_DIR: &str = "VPAINT_AI_DIR";

/// Canonical names of every AI effect supported in headless mode.
pub const ALL_AI_EFFECT_NAMES: &[&str] = &[
    "inpaint",
    "matte",
    "colorize",
    "reference_colorize",
    "upscale",
    "segment",
    "lineart",
    "depth",
    "deblur",
    "face_restore",
    "interpolate",
];

/// Every neural sidecar effect offered by the editor and `vpaint-ai`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiEffectKind {
    Inpaint,
    Matte,
    Colorize,
    ReferenceColorize,
    Upscale,
    Segment,
    LineArt,
    Depth,
    Deblur,
    FaceRestore,
    Interpolate,
}

impl AiEffectKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "inpaint" => Some(Self::Inpaint),
            "matte" => Some(Self::Matte),
            "colorize" => Some(Self::Colorize),
            "reference_colorize" | "reference-colorize" | "dacon" => Some(Self::ReferenceColorize),
            "upscale" => Some(Self::Upscale),
            "segment" => Some(Self::Segment),
            "lineart" | "line-art" => Some(Self::LineArt),
            "depth" => Some(Self::Depth),
            "deblur" => Some(Self::Deblur),
            "face_restore" | "face-restore" => Some(Self::FaceRestore),
            "interpolate" => Some(Self::Interpolate),
            _ => None,
        }
    }

    /// Canonical headless recipe name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inpaint => "inpaint",
            Self::Matte => "matte",
            Self::Colorize => "colorize",
            Self::ReferenceColorize => "reference_colorize",
            Self::Upscale => "upscale",
            Self::Segment => "segment",
            Self::LineArt => "lineart",
            Self::Depth => "depth",
            Self::Deblur => "deblur",
            Self::FaceRestore => "face_restore",
            Self::Interpolate => "interpolate",
        }
    }

    /// The `--effect` flag passed to `vpaint-ai-sidecar`.
    pub const fn sidecar_effect_name(self) -> &'static str {
        match self {
            Self::Inpaint => "inpaint",
            Self::Matte => "matte",
            Self::Colorize => "colorize",
            Self::ReferenceColorize => "reference-colorize",
            Self::Upscale => "upscale",
            Self::Segment => "segment",
            Self::LineArt => "lineart",
            Self::Depth => "depth",
            Self::Deblur => "deblur",
            Self::FaceRestore => "face-restore",
            Self::Interpolate => "interpolate",
        }
    }

    pub const fn task(self) -> AiTask {
        match self {
            Self::Inpaint => AiTask::Inpaint,
            Self::Matte => AiTask::Matte,
            Self::Colorize => AiTask::Colorize,
            Self::ReferenceColorize => AiTask::ReferenceColorize,
            Self::Upscale => AiTask::Upscale,
            Self::Segment => AiTask::Segment,
            Self::LineArt => AiTask::LineArt,
            Self::Depth => AiTask::Depth,
            Self::Deblur => AiTask::Deblur,
            Self::FaceRestore => AiTask::FaceRestore,
            Self::Interpolate => AiTask::Interpolate,
        }
    }
}

/// Validated parameters for an AI effect step.
#[derive(Clone, Debug, PartialEq)]
pub enum AiParams {
    Inpaint {
        mask: Option<PathBuf>,
    },
    Matte,
    Colorize {
        color_strength: f32,
        original_blend: f32,
        neutralize_cast: bool,
    },
    ReferenceColorize {
        reference: PathBuf,
        color_strength: f32,
        original_blend: f32,
        neutralize_cast: bool,
    },
    Upscale {
        scale: Option<u32>,
    },
    Segment {
        points: Vec<(i32, i32, bool)>,
        decoder: Option<String>,
    },
    LineArt,
    Depth {
        depth_blur: Option<f32>,
        focus: Option<f32>,
    },
    Deblur,
    FaceRestore {
        blend: f32,
    },
    Interpolate {
        input2: PathBuf,
        timestep: f32,
    },
}

/// A validated AI step parsed from `{"ai": {"effect": ..., "model": ..., "params": ...}}`.
#[derive(Clone, Debug, PartialEq)]
pub struct AiStep {
    pub effect: AiEffectKind,
    pub model: Option<String>,
    pub params: AiParams,
}

impl AiStep {
    /// Human-readable step name for reports (e.g. `ai:upscale`).
    pub fn report_name(&self) -> String {
        format!("ai:{}", self.effect.as_str())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AiWrapper {
    ai: RawAiStep,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAiStep {
    effect: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    params: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInpaintParams {
    #[serde(default)]
    mask: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEmptyParams {}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawColorizeParams {
    #[serde(default)]
    color_strength: Option<f32>,
    #[serde(default)]
    original_blend: Option<f32>,
    #[serde(default)]
    neutralize_cast: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReferenceColorizeParams {
    reference: PathBuf,
    #[serde(default)]
    color_strength: Option<f32>,
    #[serde(default)]
    original_blend: Option<f32>,
    #[serde(default)]
    neutralize_cast: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUpscaleParams {
    #[serde(default)]
    scale: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawSamPoint {
    Obj(RawSamPointObj),
    Tuple(i32, i32, bool),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSamPointObj {
    x: i32,
    y: i32,
    #[serde(default = "default_true")]
    foreground: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawSamPoints {
    List(Vec<RawSamPoint>),
    Encoded(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSegmentParams {
    points: RawSamPoints,
    #[serde(default)]
    decoder: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDepthParams {
    #[serde(default)]
    bokeh: Option<bool>,
    #[serde(default)]
    depth_blur: Option<f32>,
    #[serde(default)]
    focus: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFaceRestoreParams {
    #[serde(default)]
    blend: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInterpolateParams {
    input2: PathBuf,
    #[serde(default)]
    timestep: Option<f32>,
}

fn reject_url_field(index: usize, field: &str, value: &str) -> Result<(), HeadlessError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(HeadlessError::InvalidEffect {
            index,
            message: format!("AI `{field}` cannot be empty; omit it to use the installed default"),
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Err(HeadlessError::InvalidEffect {
            index,
            message: format!(
                "AI `{field}` must be a local model ID or file path, not a URL (`{trimmed}`); \
                 weights are never downloaded"
            ),
        });
    }
    Ok(())
}

fn parse_sam_points_str(index: usize, text: &str) -> Result<Vec<(i32, i32, bool)>, HeadlessError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(HeadlessError::InvalidEffect {
            index,
            message: "AI effect `segment` requires non-empty `params.points` \
                      (e.g. `[{\"x\": 10, \"y\": 20, \"foreground\": true}]` or `\"10,20,1\"`)"
                .to_owned(),
        });
    }
    let mut out = Vec::new();
    for entry in trimmed.split(';') {
        let parts: Vec<&str> = entry.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return Err(HeadlessError::InvalidEffect {
                index,
                message: format!(
                    "AI effect `segment` has invalid point `{entry}` in `params.points`; \
                     expected `x,y,1` (foreground) or `x,y,0` (background)"
                ),
            });
        }
        let x: i32 = parts[0].parse().map_err(|_| HeadlessError::InvalidEffect {
            index,
            message: format!(
                "AI effect `segment`: invalid x coordinate `{}` in `params.points`",
                parts[0]
            ),
        })?;
        let y: i32 = parts[1].parse().map_err(|_| HeadlessError::InvalidEffect {
            index,
            message: format!(
                "AI effect `segment`: invalid y coordinate `{}` in `params.points`",
                parts[1]
            ),
        })?;
        let fg = match parts[2] {
            "1" | "true" => true,
            "0" | "false" => false,
            other => {
                return Err(HeadlessError::InvalidEffect {
                    index,
                    message: format!(
                        "AI effect `segment`: invalid foreground flag `{other}` in `params.points` \
                         (expected 1 or 0)"
                    ),
                });
            }
        };
        out.push((x, y, fg));
    }
    Ok(out)
}

/// Parses one `{"ai": { ... }}` step and validates its effect name, fields, and
/// required parameters. All schema/param errors return [`HeadlessError::InvalidEffect`]
/// (exit code 2).
pub fn parse_ai_step(index: usize, value: Value) -> Result<AiStep, HeadlessError> {
    let wrapper: AiWrapper =
        serde_json::from_value(value).map_err(|error| HeadlessError::InvalidEffect {
            index,
            message: format!(
                "invalid AI step: {error} (expected {{\"ai\": {{\"effect\": \"<name>\", \
                 \"model\": \"<optional-id>\", \"params\": {{...}}}}}})"
            ),
        })?;
    let raw = wrapper.ai;
    let effect =
        AiEffectKind::from_name(&raw.effect).ok_or_else(|| HeadlessError::InvalidEffect {
            index,
            message: format!(
                "unknown AI effect `{}`; valid AI effects are: {}",
                raw.effect,
                ALL_AI_EFFECT_NAMES.join(", ")
            ),
        })?;
    if let Some(model) = raw.model.as_deref() {
        reject_url_field(index, "model", model)?;
    }

    let params_val = match raw.params {
        Some(Value::Object(map)) => Value::Object(map),
        Some(Value::Null) | None => Value::Object(serde_json::Map::new()),
        Some(other) => {
            return Err(HeadlessError::InvalidEffect {
                index,
                message: format!(
                    "AI effect `{}`: `params` must be a JSON object, got {other}",
                    effect.as_str()
                ),
            });
        }
    };

    let params = match effect {
        AiEffectKind::Inpaint => {
            let p: RawInpaintParams = serde_json::from_value(params_val)
                .map_err(|err| invalid_params(index, effect, err))?;
            if let Some(mask) = &p.mask
                && mask.as_os_str().is_empty()
            {
                return Err(HeadlessError::InvalidEffect {
                    index,
                    message: "AI effect `inpaint`: `params.mask` cannot be empty".to_owned(),
                });
            }
            AiParams::Inpaint { mask: p.mask }
        }
        AiEffectKind::Matte => {
            let _: RawEmptyParams = serde_json::from_value(params_val)
                .map_err(|err| invalid_params(index, effect, err))?;
            AiParams::Matte
        }
        AiEffectKind::Colorize => {
            let p: RawColorizeParams = serde_json::from_value(params_val)
                .map_err(|err| invalid_params(index, effect, err))?;
            AiParams::Colorize {
                color_strength: p.color_strength.unwrap_or(1.0).clamp(0.0, 2.0),
                original_blend: p.original_blend.unwrap_or(0.0).clamp(0.0, 1.0),
                neutralize_cast: p.neutralize_cast.unwrap_or(false),
            }
        }
        AiEffectKind::ReferenceColorize => {
            let p: RawReferenceColorizeParams =
                serde_json::from_value(params_val).map_err(|err| {
                    if err.to_string().contains("missing field `reference`") {
                        HeadlessError::InvalidEffect {
                            index,
                            message: "AI effect `reference_colorize` requires `params.reference` \
                                  (path to a colored reference image)"
                                .to_owned(),
                        }
                    } else {
                        invalid_params(index, effect, err)
                    }
                })?;
            if p.reference.as_os_str().is_empty() {
                return Err(HeadlessError::InvalidEffect {
                    index,
                    message: "AI effect `reference_colorize`: `params.reference` cannot be empty"
                        .to_owned(),
                });
            }
            AiParams::ReferenceColorize {
                reference: p.reference,
                color_strength: p.color_strength.unwrap_or(1.0).clamp(0.0, 2.0),
                original_blend: p.original_blend.unwrap_or(0.0).clamp(0.0, 1.0),
                neutralize_cast: p.neutralize_cast.unwrap_or(false),
            }
        }
        AiEffectKind::Upscale => {
            let p: RawUpscaleParams = serde_json::from_value(params_val)
                .map_err(|err| invalid_params(index, effect, err))?;
            if let Some(scale) = p.scale
                && !matches!(scale, 2 | 4)
            {
                return Err(HeadlessError::InvalidEffect {
                    index,
                    message: format!(
                        "AI effect `upscale`: `params.scale` must be 2 or 4 (got {scale})"
                    ),
                });
            }
            AiParams::Upscale { scale: p.scale }
        }
        AiEffectKind::Segment => {
            let p: RawSegmentParams = serde_json::from_value(params_val).map_err(|err| {
                if err.to_string().contains("missing field `points`") {
                    HeadlessError::InvalidEffect {
                        index,
                        message: "AI effect `segment` requires `params.points` \
                                  (e.g. `[{\"x\": 10, \"y\": 20, \"foreground\": true}]`)"
                            .to_owned(),
                    }
                } else {
                    invalid_params(index, effect, err)
                }
            })?;
            if let Some(decoder) = p.decoder.as_deref() {
                reject_url_field(index, "params.decoder", decoder)?;
            }
            let points = match p.points {
                RawSamPoints::Encoded(text) => parse_sam_points_str(index, &text)?,
                RawSamPoints::List(list) => {
                    if list.is_empty() {
                        return Err(HeadlessError::InvalidEffect {
                            index,
                            message: "AI effect `segment` requires at least one point in \
                                      `params.points`"
                                .to_owned(),
                        });
                    }
                    list.into_iter()
                        .map(|pt| match pt {
                            RawSamPoint::Obj(o) => (o.x, o.y, o.foreground),
                            RawSamPoint::Tuple(x, y, fg) => (x, y, fg),
                        })
                        .collect()
                }
            };
            AiParams::Segment {
                points,
                decoder: p.decoder,
            }
        }
        AiEffectKind::LineArt => {
            let _: RawEmptyParams = serde_json::from_value(params_val)
                .map_err(|err| invalid_params(index, effect, err))?;
            AiParams::LineArt
        }
        AiEffectKind::Depth => {
            let p: RawDepthParams = serde_json::from_value(params_val)
                .map_err(|err| invalid_params(index, effect, err))?;
            let bokeh_mode = p
                .bokeh
                .unwrap_or(p.depth_blur.is_some() || p.focus.is_some());
            let (depth_blur, focus) = if bokeh_mode {
                (
                    Some(p.depth_blur.unwrap_or(8.0).clamp(0.0, 64.0)),
                    Some(p.focus.unwrap_or(0.5).clamp(0.0, 1.0)),
                )
            } else {
                (None, None)
            };
            AiParams::Depth { depth_blur, focus }
        }
        AiEffectKind::Deblur => {
            let _: RawEmptyParams = serde_json::from_value(params_val)
                .map_err(|err| invalid_params(index, effect, err))?;
            AiParams::Deblur
        }
        AiEffectKind::FaceRestore => {
            let p: RawFaceRestoreParams = serde_json::from_value(params_val)
                .map_err(|err| invalid_params(index, effect, err))?;
            AiParams::FaceRestore {
                blend: p.blend.unwrap_or(1.0).clamp(0.0, 1.0),
            }
        }
        AiEffectKind::Interpolate => {
            let p: RawInterpolateParams = serde_json::from_value(params_val).map_err(|err| {
                if err.to_string().contains("missing field `input2`") {
                    HeadlessError::InvalidEffect {
                        index,
                        message: "AI effect `interpolate` requires `params.input2` \
                                  (path to the second frame image)"
                            .to_owned(),
                    }
                } else {
                    invalid_params(index, effect, err)
                }
            })?;
            if p.input2.as_os_str().is_empty() {
                return Err(HeadlessError::InvalidEffect {
                    index,
                    message: "AI effect `interpolate`: `params.input2` cannot be empty".to_owned(),
                });
            }
            AiParams::Interpolate {
                input2: p.input2,
                timestep: p.timestep.unwrap_or(0.5).clamp(0.0, 1.0),
            }
        }
    };

    Ok(AiStep {
        effect,
        model: raw.model.map(|m| m.trim().to_owned()),
        params,
    })
}

fn invalid_params(index: usize, effect: AiEffectKind, err: serde_json::Error) -> HeadlessError {
    HeadlessError::InvalidEffect {
        index,
        message: format!("AI effect `{}` invalid `params`: {err}", effect.as_str()),
    }
}

/// Validates AI step requirements that depend on CLI flags (such as `inpaint`
/// requiring either `params.mask` or CLI `--mask`). Returns exit code 2 on error.
pub fn validate_ai_step_with_cli(
    index: usize,
    step: &AiStep,
    cli_mask_present: bool,
) -> Result<(), HeadlessError> {
    if let AiParams::Inpaint { mask } = &step.params
        && mask.is_none()
        && !cli_mask_present
    {
        return Err(HeadlessError::InvalidEffect {
            index,
            message: "AI effect `inpaint` requires `params.mask` (path to an erase mask image) \
                      or CLI `--mask <image>`"
                .to_owned(),
        });
    }
    Ok(())
}

/// Returns the AI model/runtime store root (`VPAINT_AI_DIR` if set, else
/// `vpaint_core::ai_models::default_ai_dir()`).
pub fn ai_store_root() -> PathBuf {
    if let Some(dir) = std::env::var_os(ENV_AI_DIR)
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    default_ai_dir()
}

/// Runtime settings for executing AI steps in a headless chain.
#[derive(Clone, Debug)]
pub struct AiRunContext {
    pub device: Device,
    pub timeout: Duration,
    pub ai_dir: PathBuf,
    /// Optional explicit sidecar override (primarily for tests; defaults to env).
    pub sidecar_override: Option<PathBuf>,
}

impl AiRunContext {
    pub fn from_cli(device: Device, timeout_secs: u64) -> Self {
        Self {
            device,
            timeout: Duration::from_secs(timeout_secs),
            ai_dir: ai_store_root(),
            sidecar_override: None,
        }
    }
}

#[derive(Clone, Debug)]
struct ResolvedModel {
    id: String,
    path: PathBuf,
    runtime_id: &'static str,
}

fn default_runtime_id(effect: AiEffectKind) -> &'static str {
    match effect {
        AiEffectKind::ReferenceColorize => "dacon-sidecar",
        AiEffectKind::Inpaint | AiEffectKind::Matte | AiEffectKind::Colorize => "gpu-sidecar",
        _ => "ai-sidecar",
    }
}

fn looks_like_file_path(spec: &str) -> bool {
    spec.contains('/')
        || spec.contains('\\')
        || spec.ends_with(".onnx")
        || spec.ends_with(".param")
        || spec.ends_with(".bin")
        || spec.ends_with(".pth")
        || spec.ends_with(".txt")
}

fn find_on_path(binary_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(target_os = "windows")]
    let exe_name =
        (!binary_name.to_ascii_lowercase().ends_with(".exe")).then(|| format!("{binary_name}.exe"));
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary_name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(target_os = "windows")]
        if let Some(ref with_exe) = exe_name {
            let candidate = dir.join(with_exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn resolve_model(
    ai_dir: &Path,
    installed: &[InstalledPack],
    effect: AiEffectKind,
    requested: Option<&str>,
) -> Result<ResolvedModel, HeadlessError> {
    let registry = builtin_registry();
    let task = effect.task();
    let installed_txt = ai_dir.join("installed.txt");

    if let Some(spec) = requested {
        if spec == "mobilesam-decoder" {
            return Err(HeadlessError::Effect(
                "AI model `mobilesam-decoder` is an internal MobileSAM decoder and cannot be selected directly; \
                 select the encoder model (e.g. `mobilesam-encoder`) or omit `model` to use the installed default"
                    .to_owned(),
            ));
        }

        // 1. Exact match in installed model packs.
        if let Some(pack) = installed
            .iter()
            .find(|p| p.kind == PackKind::Model && p.id == spec)
        {
            if pack.task != Some(task) {
                return Err(HeadlessError::Effect(format!(
                    "AI model `{spec}` is for task `{}`, not `{}`",
                    pack.task.map(|t| t.display_name()).unwrap_or("unknown"),
                    effect.as_str(),
                )));
            }
            if !pack.path.is_file() {
                return Err(HeadlessError::Effect(format!(
                    "AI model `{spec}` is recorded in {} but its file is missing at {}. \
                     Re-install `{spec}` in 4nd3r_4r_sp3ll -> Model Installer (weights are never auto-downloaded).",
                    installed_txt.display(),
                    pack.path.display()
                )));
            }
            let runtime_id = registry
                .iter()
                .find(|m| m.id == pack.id)
                .and_then(|m| m.runtime_id)
                .unwrap_or_else(|| default_runtime_id(effect));
            return Ok(ResolvedModel {
                id: pack.id.clone(),
                path: pack.path.clone(),
                runtime_id,
            });
        }

        // 2. Direct local file path (when user explicitly supplied a path).
        let as_path = Path::new(spec);
        if as_path.is_file() {
            return Ok(ResolvedModel {
                id: spec.to_owned(),
                path: as_path.to_path_buf(),
                runtime_id: default_runtime_id(effect),
            });
        }

        // 3. Known registry ID that is not installed (or belongs to another task).
        if let Some(manifest) = registry
            .iter()
            .find(|m| m.kind == PackKind::Model && m.id == spec)
        {
            if manifest.task != Some(task) {
                return Err(HeadlessError::Effect(format!(
                    "AI model `{spec}` is for task `{}`, not `{}`",
                    manifest.task.map(|t| t.display_name()).unwrap_or("unknown"),
                    effect.as_str(),
                )));
            }
            let expected_dir = ai_dir
                .join("models")
                .join(manifest.id)
                .join(manifest.version);
            return Err(HeadlessError::Effect(format!(
                "AI model `{spec}` for effect `{}` is not installed (searched {} and {}). \
                 Open 4nd3r_4r_sp3ll -> Model Installer to install `{spec}` \
                 (weights are never auto-downloaded).",
                effect.as_str(),
                installed_txt.display(),
                expected_dir.display(),
            )));
        }

        // 4. Missing local file path or unknown model ID.
        if looks_like_file_path(spec) {
            return Err(HeadlessError::Effect(format!(
                "AI model file `{spec}` for effect `{}` does not exist \
                 (also checked installed models in {}). \
                 Provide a valid local model file or install a pack via 4nd3r_4r_sp3ll -> Model Installer.",
                effect.as_str(),
                installed_txt.display(),
            )));
        }

        let valid_ids: Vec<&str> = registry
            .iter()
            .filter(|m| m.kind == PackKind::Model && m.task == Some(task) && !m.test_only)
            .map(|m| m.id)
            .collect();
        return Err(HeadlessError::Effect(format!(
            "AI model `{spec}` for effect `{}` is not installed and is not a known model ID \
             (searched {}). Known models for `{}`: {}. \
             Open 4nd3r_4r_sp3ll -> Model Installer to install a model pack \
             (weights are never auto-downloaded).",
            effect.as_str(),
            installed_txt.display(),
            effect.as_str(),
            valid_ids.join(", "),
        )));
    }

    // No explicit model: pick the best installed model for this task (prefer -ncnn,
    // matching `vpaint_core::ai_models::resolve_installed_models_for_task`).
    let mut candidates: Vec<&InstalledPack> = installed
        .iter()
        .filter(|p| {
            p.kind == PackKind::Model
                && p.task == Some(task)
                && (effect != AiEffectKind::Segment || p.id != "mobilesam-decoder")
        })
        .collect();
    candidates.sort_by_key(|p| (!p.id.ends_with("-ncnn"), p.id.as_str()));

    if let Some(pack) = candidates.first() {
        if !pack.path.is_file() {
            return Err(HeadlessError::Effect(format!(
                "AI model `{}` for effect `{}` is recorded in {} but its file is missing at {}. \
                 Re-install it via 4nd3r_4r_sp3ll -> Model Installer.",
                pack.id,
                effect.as_str(),
                installed_txt.display(),
                pack.path.display(),
            )));
        }
        let runtime_id = registry
            .iter()
            .find(|m| m.id == pack.id)
            .and_then(|m| m.runtime_id)
            .unwrap_or_else(|| default_runtime_id(effect));
        return Ok(ResolvedModel {
            id: pack.id.clone(),
            path: pack.path.clone(),
            runtime_id,
        });
    }

    let recommended = recommended_pack_ids(task);
    Err(HeadlessError::Effect(format!(
        "no AI model is installed for effect `{}` (searched {}). \
         Recommended pack(s): {}. Open 4nd3r_4r_sp3ll -> Model Installer to install them \
         (weights are never auto-downloaded).",
        effect.as_str(),
        installed_txt.display(),
        recommended.join(", "),
    )))
}

fn resolve_sam_decoder(
    ai_dir: &Path,
    installed: &[InstalledPack],
    requested: Option<&str>,
) -> Result<PathBuf, HeadlessError> {
    let installed_txt = ai_dir.join("installed.txt");
    if let Some(spec) = requested {
        if let Some(pack) = installed
            .iter()
            .find(|p| p.kind == PackKind::Model && p.id == spec)
            && pack.path.is_file()
        {
            return Ok(pack.path.clone());
        }
        let as_path = Path::new(spec);
        if as_path.is_file() {
            return Ok(as_path.to_path_buf());
        }
        return Err(HeadlessError::Effect(format!(
            "MobileSAM decoder `{spec}` for effect `segment` was not found \
             (searched `{spec}` and {}). Install `mobilesam-decoder` via 4nd3r_4r_sp3ll -> Model Installer.",
            installed_txt.display()
        )));
    }
    if let Some(pack) = installed
        .iter()
        .find(|p| p.kind == PackKind::Model && p.id == "mobilesam-decoder")
    {
        if pack.path.is_file() {
            return Ok(pack.path.clone());
        }
        return Err(HeadlessError::Effect(format!(
            "AI model `mobilesam-decoder` is recorded in {} but its file is missing at {}. \
             Re-install `mobilesam-decoder` via 4nd3r_4r_sp3ll -> Model Installer.",
            installed_txt.display(),
            pack.path.display(),
        )));
    }
    Err(HeadlessError::Effect(format!(
        "AI model `mobilesam-decoder` for effect `segment` is not installed (searched {}). \
         Open 4nd3r_4r_sp3ll -> Model Installer to install `mobilesam-decoder` \
         (weights are never auto-downloaded).",
        installed_txt.display(),
    )))
}

fn resolve_sidecar_program(
    ctx: &AiRunContext,
    installed: &[InstalledPack],
    effect: AiEffectKind,
    runtime_id: &str,
) -> Result<PathBuf, HeadlessError> {
    let mut searched = Vec::new();

    // 1. Explicit context override (tests) or environment variable override.
    if let Some(override_path) = &ctx.sidecar_override {
        if override_path.is_file() {
            return Ok(override_path.clone());
        }
        return Err(HeadlessError::Effect(format!(
            "AI sidecar binary `{}` does not exist",
            override_path.display()
        )));
    }

    let env_name = if effect == AiEffectKind::ReferenceColorize {
        ENV_DACON_SIDECAR
    } else {
        ENV_AI_SIDECAR
    };
    let env_override = std::env::var_os(env_name)
        .filter(|v| !v.is_empty())
        .or_else(|| {
            if effect == AiEffectKind::ReferenceColorize {
                std::env::var_os(ENV_AI_SIDECAR).filter(|v| !v.is_empty())
            } else {
                None
            }
        });
    if let Some(raw) = env_override {
        let candidate = PathBuf::from(&raw);
        if candidate.is_file() {
            return Ok(candidate);
        }
        if let Some(name) = candidate.to_str()
            && !name.contains('/')
            && !name.contains('\\')
            && let Some(found) = find_on_path(name)
        {
            return Ok(found);
        }
        return Err(HeadlessError::Effect(format!(
            "AI sidecar binary from `{env_name}` (`{}`) was not found. \
             Set `{env_name}` to a valid local executable path or unset it to use the installed runtime.",
            candidate.display()
        )));
    }

    // 2. Installed runtime pack (same fallback order as `vpaint_core::ai_models::resolve_runtime_for_id`).
    let runtime_candidates: &[&str] = match runtime_id {
        "ai-sidecar" => &["ai-sidecar"],
        "cpu-sidecar" => &["cpu-sidecar", "ai-sidecar", "gpu-sidecar"],
        "colorize-sidecar" => &["colorize-sidecar", "ai-sidecar", "gpu-sidecar"],
        "gpu-sidecar" => &["gpu-sidecar", "ai-sidecar", "cpu-sidecar"],
        other => &[other],
    };
    for id in runtime_candidates {
        if let Some(pack) = installed
            .iter()
            .find(|p| p.kind == PackKind::Runtime && p.id == *id)
        {
            if pack.path.is_file() {
                return Ok(pack.path.clone());
            }
            searched.push(format!("installed `{id}` ({})", pack.path.display()));
        }
    }
    searched.push(format!(
        "installed runtime `{runtime_id}` in {}",
        ctx.ai_dir.join("installed.txt").display()
    ));

    // 3. Bundled sidecar next to the running `vpaint` binary (not for DACoN).
    if effect != AiEffectKind::ReferenceColorize {
        if let Some(bundled) = bundled_sidecar_path() {
            return Ok(bundled);
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let name = if cfg!(target_os = "windows") {
                "vpaint-ai-sidecar.exe"
            } else {
                "vpaint-ai-sidecar"
            };
            searched.push(format!("bundled {}", dir.join(name).display()));
        }
    }

    // 4. PATH lookup.
    let bin_name = if effect == AiEffectKind::ReferenceColorize {
        #[cfg(target_os = "windows")]
        {
            "dacon-sidecar.exe"
        }
        #[cfg(not(target_os = "windows"))]
        {
            "dacon-sidecar"
        }
    } else if cfg!(target_os = "windows") {
        "vpaint-ai-sidecar.exe"
    } else {
        "vpaint-ai-sidecar"
    };
    if let Some(found) = find_on_path(bin_name) {
        return Ok(found);
    }
    searched.push(format!("`{bin_name}` on PATH"));

    Err(HeadlessError::Effect(format!(
        "AI sidecar binary for effect `{}` was not found (searched: {}). \
         Install `{runtime_id}` via 4nd3r_4r_sp3ll -> Model Installer, or set `{env_name}=/path/to/{bin_name}`.",
        effect.as_str(),
        searched.join("; "),
    )))
}

fn map_invoke_error(
    index: usize,
    effect: AiEffectKind,
    timeout: Duration,
    err: InvokeError,
) -> HeadlessError {
    match err {
        InvokeError::Timeout { timeout_secs, .. } => HeadlessError::Effect(format!(
            "step {index} (ai:{}) timed out after {timeout_secs:.1}s and the sidecar process was killed. \
             Increase the limit with `--ai-timeout <secs>` (currently {}s).",
            effect.as_str(),
            timeout.as_secs(),
        )),
        InvokeError::ExitFailed {
            exit_code,
            status,
            stderr,
            ..
        } => {
            let code_desc = match exit_code {
                Some(code) => format!("exit code {code}"),
                None => status,
            };
            let excerpt = stderr.trim();
            if excerpt.is_empty() {
                HeadlessError::Effect(format!(
                    "step {index} (ai:{}) sidecar failed with {code_desc} (no stderr output)",
                    effect.as_str(),
                ))
            } else {
                HeadlessError::Effect(format!(
                    "step {index} (ai:{}) sidecar failed with {code_desc}: {excerpt}",
                    effect.as_str(),
                ))
            }
        }
        InvokeError::SpawnFailed { program, detail } => HeadlessError::Effect(format!(
            "step {index} (ai:{}) could not start sidecar `{program}`: {detail}",
            effect.as_str(),
        )),
        InvokeError::OutputLoad(detail) => HeadlessError::Effect(format!(
            "step {index} (ai:{}) sidecar finished but its output image could not be loaded: {detail}",
            effect.as_str(),
        )),
        InvokeError::Cancelled { .. } => HeadlessError::Effect(format!(
            "step {index} (ai:{}) was cancelled and the sidecar process was stopped.",
            effect.as_str(),
        )),
        InvokeError::InvalidConfig(detail) | InvokeError::Io(detail) => {
            HeadlessError::Effect(format!("step {index} (ai:{}): {detail}", effect.as_str()))
        }
    }
}

/// Executes one AI step on `current`, returning `(output_surface, resolved_model_id)`.
pub fn run_ai_step(
    index: usize,
    step: &AiStep,
    current: &Surface,
    cli_mask: Option<&Selection>,
    ctx: &AiRunContext,
) -> Result<(Surface, String), HeadlessError> {
    let installed = list_installed(&ctx.ai_dir).map_err(|err| {
        HeadlessError::Effect(format!(
            "could not read installed AI models in {}: {err}",
            ctx.ai_dir.display()
        ))
    })?;
    let resolved_model =
        resolve_model(&ctx.ai_dir, &installed, step.effect, step.model.as_deref())?;
    let program = resolve_sidecar_program(ctx, &installed, step.effect, resolved_model.runtime_id)?;
    let program_str = program.display().to_string();
    let model_str = resolved_model.path.display().to_string();
    let device_str = ctx.device.as_str();

    let raw_output = match &step.params {
        AiParams::Inpaint { mask } => {
            let loaded_erase = match mask {
                Some(path) => Some(
                    load_mask(path, current.width(), current.height())
                        .map_err(|err| match err {
                            HeadlessError::Mask(msg) => HeadlessError::Mask(format!(
                                "step {index} (ai:inpaint) `params.mask`: {msg}"
                            )),
                            other => other,
                        })?
                        .0,
                ),
                None => None,
            };
            let erase_selection =
                loaded_erase
                    .as_ref()
                    .or(cli_mask)
                    .ok_or_else(|| HeadlessError::InvalidEffect {
                        index,
                        message:
                            "AI effect `inpaint` requires `params.mask` or CLI `--mask <image>`"
                                .to_owned(),
                    })?;
            let mut job = SidecarJob::new(
                &program_str,
                step.effect.sidecar_effect_name(),
                &model_str,
                device_str,
                current,
                ctx.timeout,
            );
            job.erase = Some(erase_selection);
            let out = run_sidecar_job_detailed(&job)
                .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            check_same_size(index, step.effect, current, &out)?;
            // Preserve pixels outside the erase mask (matching the editor's
            // `compose_masked_effect`). If both `params.mask` and CLI `--mask`
            // were supplied, also apply CLI `--mask` below.
            let erased = apply_masked(current, &out, Some(erase_selection));
            let final_surface = if loaded_erase.is_some()
                && let Some(sel) = cli_mask
                && sel.width() == current.width()
                && sel.height() == current.height()
            {
                apply_masked(current, &erased, Some(sel))
            } else {
                erased
            };
            return Ok((final_surface, resolved_model.id));
        }
        AiParams::ReferenceColorize {
            reference,
            color_strength,
            original_blend,
            neutralize_cast,
        } => {
            if !reference.is_file() {
                return Err(HeadlessError::Input(format!(
                    "step {index} (ai:reference_colorize) `params.reference` `{}` does not exist",
                    reference.display()
                )));
            }
            let mut out = run_dacon_oneshot_surface(
                &program_str,
                &model_str,
                current,
                reference,
                device_str,
                ctx.timeout,
            )
            .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            check_same_size(index, step.effect, current, &out)?;
            apply_colorize_settings(
                &mut out,
                current,
                *color_strength,
                *original_blend,
                *neutralize_cast,
            );
            for (dst, src) in out.pixels_mut().iter_mut().zip(current.pixels().iter()) {
                dst.a = src.a;
            }
            out
        }
        AiParams::Colorize {
            color_strength,
            original_blend,
            neutralize_cast,
        } => {
            let job = SidecarJob::new(
                &program_str,
                step.effect.sidecar_effect_name(),
                &model_str,
                device_str,
                current,
                ctx.timeout,
            );
            let mut out = run_sidecar_job_detailed(&job)
                .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            check_same_size(index, step.effect, current, &out)?;
            apply_colorize_settings(
                &mut out,
                current,
                *color_strength,
                *original_blend,
                *neutralize_cast,
            );
            for (dst, src) in out.pixels_mut().iter_mut().zip(current.pixels().iter()) {
                dst.a = src.a;
            }
            out
        }
        AiParams::Upscale { scale } => {
            let factor = scale
                .unwrap_or_else(|| infer_upscale_factor(&resolved_model.id, &resolved_model.path));
            let mut job = SidecarJob::new(
                &program_str,
                step.effect.sidecar_effect_name(),
                &model_str,
                device_str,
                current,
                ctx.timeout,
            );
            job.scale = Some(factor);
            let out = run_sidecar_job_detailed(&job)
                .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            // Upscale intentionally changes dimensions; `--mask` is not applied.
            return Ok((out, resolved_model.id));
        }
        AiParams::Segment { points, decoder } => {
            let decoder_path = resolve_sam_decoder(&ctx.ai_dir, &installed, decoder.as_deref())?;
            let pts_str = format_sam_points(points);
            let mut job = SidecarJob::new(
                &program_str,
                step.effect.sidecar_effect_name(),
                &model_str,
                device_str,
                current,
                ctx.timeout,
            );
            job.decoder = Some(&decoder_path);
            job.points = Some(&pts_str);
            let out = run_sidecar_job_detailed(&job)
                .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            check_same_size(index, step.effect, current, &out)?;
            out
        }
        AiParams::Depth { depth_blur, focus } => {
            let mut job = SidecarJob::new(
                &program_str,
                step.effect.sidecar_effect_name(),
                &model_str,
                device_str,
                current,
                ctx.timeout,
            );
            job.depth_blur = *depth_blur;
            job.focus = *focus;
            let out = run_sidecar_job_detailed(&job)
                .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            check_same_size(index, step.effect, current, &out)?;
            out
        }
        AiParams::FaceRestore { blend } => {
            let job = SidecarJob::new(
                &program_str,
                step.effect.sidecar_effect_name(),
                &model_str,
                device_str,
                current,
                ctx.timeout,
            );
            let out = run_sidecar_job_detailed(&job)
                .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            check_same_size(index, step.effect, current, &out)?;
            blend_surfaces(current, &out, *blend).ok_or_else(|| {
                HeadlessError::Effect(format!(
                    "step {index} (ai:face_restore) output size {}x{} did not match input {}x{}",
                    out.width(),
                    out.height(),
                    current.width(),
                    current.height(),
                ))
            })?
        }
        AiParams::Interpolate { input2, timestep } => {
            let second = load_single_image(input2).map_err(|msg| {
                HeadlessError::Input(format!(
                    "step {index} (ai:interpolate) `params.input2` `{}`: {msg}",
                    input2.display()
                ))
            })?;
            if second.width() != current.width() || second.height() != current.height() {
                return Err(HeadlessError::Input(format!(
                    "step {index} (ai:interpolate) `params.input2` `{}` is {}x{}, \
                     but the current image is {}x{}; dimensions must match",
                    input2.display(),
                    second.width(),
                    second.height(),
                    current.width(),
                    current.height(),
                )));
            }
            let mut job = SidecarJob::new(
                &program_str,
                step.effect.sidecar_effect_name(),
                &model_str,
                device_str,
                current,
                ctx.timeout,
            );
            job.source2 = Some(&second);
            job.timestep = Some(*timestep);
            let out = run_sidecar_job_detailed(&job)
                .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            check_same_size(index, step.effect, current, &out)?;
            out
        }
        AiParams::Matte | AiParams::LineArt | AiParams::Deblur => {
            let job = SidecarJob::new(
                &program_str,
                step.effect.sidecar_effect_name(),
                &model_str,
                device_str,
                current,
                ctx.timeout,
            );
            let out = run_sidecar_job_detailed(&job)
                .map_err(|err| map_invoke_error(index, step.effect, ctx.timeout, err))?;
            check_same_size(index, step.effect, current, &out)?;
            out
        }
    };

    let final_surface = match cli_mask {
        Some(selection)
            if selection.width() == current.width() && selection.height() == current.height() =>
        {
            apply_masked(current, &raw_output, Some(selection))
        }
        Some(selection) => {
            return Err(HeadlessError::Mask(format!(
                "step {index} (ai:{}): CLI mask is {}x{} but the image is now {}x{} \
                 (an earlier step resized the image)",
                step.effect.as_str(),
                selection.width(),
                selection.height(),
                current.width(),
                current.height(),
            )));
        }
        None => raw_output,
    };

    Ok((final_surface, resolved_model.id))
}

fn check_same_size(
    index: usize,
    effect: AiEffectKind,
    current: &Surface,
    output: &Surface,
) -> Result<(), HeadlessError> {
    if output.width() != current.width() || output.height() != current.height() {
        return Err(HeadlessError::Effect(format!(
            "step {index} (ai:{}) changed the image size from {}x{} to {}x{}",
            effect.as_str(),
            current.width(),
            current.height(),
            output.width(),
            output.height(),
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use vpaint_core::ai_models::{PackManifest, install_bytes};

    #[test]
    fn parse_and_resolve_new_upscale_and_matte_models() {
        // 1. Parse AI steps for all three new models.
        let sr_step = parse_ai_step(
            0,
            serde_json::json!({
                "ai": {"effect": "upscale", "model": "realesrgan-x4-anime"}
            }),
        )
        .unwrap();
        assert_eq!(sr_step.effect, AiEffectKind::Upscale);
        assert_eq!(sr_step.model.as_deref(), Some("realesrgan-x4-anime"));
        assert_eq!(sr_step.params, AiParams::Upscale { scale: None });

        let isnet_step = parse_ai_step(
            1,
            serde_json::json!({
                "ai": {"effect": "matte", "model": "isnet-anime"}
            }),
        )
        .unwrap();
        assert_eq!(isnet_step.effect, AiEffectKind::Matte);
        assert_eq!(isnet_step.model.as_deref(), Some("isnet-anime"));
        assert_eq!(isnet_step.params, AiParams::Matte);

        let biref_step = parse_ai_step(
            2,
            serde_json::json!({
                "ai": {"effect": "matte", "model": "birefnet-lite"}
            }),
        )
        .unwrap();
        assert_eq!(biref_step.effect, AiEffectKind::Matte);
        assert_eq!(biref_step.model.as_deref(), Some("birefnet-lite"));
        assert_eq!(biref_step.params, AiParams::Matte);

        // 2. When not installed, known registry IDs produce actionable "not installed" errors
        // (and unknown IDs list the new models in the valid IDs hint).
        let empty_dir = std::env::temp_dir().join(format!(
            "vpaint-headless-new-models-empty-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&empty_dir);
        std::fs::create_dir_all(&empty_dir).unwrap();
        for (effect, id) in [
            (AiEffectKind::Upscale, "realesrgan-x4-anime"),
            (AiEffectKind::Matte, "isnet-anime"),
            (AiEffectKind::Matte, "birefnet-lite"),
        ] {
            let err = resolve_model(&empty_dir, &[], effect, Some(id))
                .unwrap_err()
                .to_string();
            assert!(err.contains(id) && err.contains("not installed"), "{err}");
        }
        let unknown_matte = resolve_model(&empty_dir, &[], AiEffectKind::Matte, Some("nope"))
            .unwrap_err()
            .to_string();
        assert!(unknown_matte.contains("isnet-anime"), "{unknown_matte}");
        assert!(unknown_matte.contains("birefnet-lite"), "{unknown_matte}");
        let unknown_up = resolve_model(&empty_dir, &[], AiEffectKind::Upscale, Some("nope"))
            .unwrap_err()
            .to_string();
        assert!(unknown_up.contains("realesrgan-x4-anime"), "{unknown_up}");

        // 3. When installed, all three resolve to their files with runtime_id == "ai-sidecar".
        let registry = builtin_registry();
        let fixture_pack = |id: &str| {
            let m = registry.iter().find(|p| p.id == id).unwrap().clone();
            PackManifest {
                size: 0,
                sha256: None,
                ..m
            }
        };
        let cancel = AtomicBool::new(false);
        let ai_rt = install_bytes(
            &empty_dir,
            &fixture_pack("ai-sidecar"),
            b"ai-sidecar",
            true,
            &cancel,
        )
        .unwrap();
        let _gpu_rt = install_bytes(
            &empty_dir,
            &fixture_pack("gpu-sidecar"),
            b"gpu-sidecar",
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(
            &empty_dir,
            &fixture_pack("realesrgan-x4-anime"),
            b"model-bytes",
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(
            &empty_dir,
            &fixture_pack("isnet-anime"),
            b"model-bytes",
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(
            &empty_dir,
            &fixture_pack("birefnet-lite"),
            b"model-bytes",
            true,
            &cancel,
        )
        .unwrap();

        let installed = list_installed(&empty_dir).unwrap();
        let ctx = AiRunContext {
            device: Device::Auto,
            timeout: Duration::from_secs(30),
            ai_dir: empty_dir.clone(),
            sidecar_override: None,
        };

        for (effect, id) in [
            (AiEffectKind::Upscale, "realesrgan-x4-anime"),
            (AiEffectKind::Matte, "isnet-anime"),
            (AiEffectKind::Matte, "birefnet-lite"),
        ] {
            let resolved = resolve_model(&empty_dir, &installed, effect, Some(id)).unwrap();
            assert_eq!(resolved.id, id);
            assert_eq!(resolved.runtime_id, "ai-sidecar");
            assert!(resolved.path.is_file());
            let sidecar =
                resolve_sidecar_program(&ctx, &installed, effect, resolved.runtime_id).unwrap();
            assert_eq!(sidecar, ai_rt.path);
            if effect == AiEffectKind::Upscale {
                assert_eq!(infer_upscale_factor(&resolved.id, &resolved.path), 4);
            }
        }

        let _ = std::fs::remove_dir_all(empty_dir);
    }

    #[test]
    fn depth_bokeh_false_honored_even_with_blur_and_focus() {
        let step = parse_ai_step(
            0,
            serde_json::json!({
                "ai": {
                    "effect": "depth",
                    "params": { "bokeh": false, "depth_blur": 12.0, "focus": 0.4 }
                }
            }),
        )
        .unwrap();
        assert_eq!(
            step.params,
            AiParams::Depth {
                depth_blur: None,
                focus: None
            }
        );

        let implicit = parse_ai_step(
            0,
            serde_json::json!({
                "ai": {
                    "effect": "depth",
                    "params": { "depth_blur": 12.0 }
                }
            }),
        )
        .unwrap();
        assert_eq!(
            implicit.params,
            AiParams::Depth {
                depth_blur: Some(12.0),
                focus: Some(0.5)
            }
        );
    }

    #[test]
    fn resolve_model_rejects_mobilesam_decoder_and_cross_task_models() {
        let empty_dir =
            std::env::temp_dir().join(format!("vpaint-ai-crosstask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&empty_dir);
        std::fs::create_dir_all(&empty_dir).unwrap();

        let err_dec = resolve_model(
            &empty_dir,
            &[],
            AiEffectKind::Segment,
            Some("mobilesam-decoder"),
        )
        .unwrap_err()
        .to_string();
        assert!(err_dec.contains("mobilesam-decoder"), "{err_dec}");

        // Cross-task registry model (uninstalled): matte model requested for upscale.
        let err_cross = resolve_model(&empty_dir, &[], AiEffectKind::Upscale, Some("isnet-anime"))
            .unwrap_err()
            .to_string();
        assert!(
            err_cross.contains("isnet-anime") && err_cross.contains("not `upscale`"),
            "{err_cross}"
        );

        // Cross-task installed model: matte model installed, requested for upscale.
        let registry = builtin_registry();
        let fixture_pack = |id: &str| {
            let m = registry.iter().find(|p| p.id == id).unwrap().clone();
            PackManifest {
                size: 0,
                sha256: None,
                ..m
            }
        };
        let cancel = AtomicBool::new(false);
        install_bytes(
            &empty_dir,
            &fixture_pack("ai-sidecar"),
            b"ai-sidecar",
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(
            &empty_dir,
            &fixture_pack("isnet-anime"),
            b"bytes",
            true,
            &cancel,
        )
        .unwrap();
        let installed = list_installed(&empty_dir).unwrap();
        let err_installed_cross = resolve_model(
            &empty_dir,
            &installed,
            AiEffectKind::Upscale,
            Some("isnet-anime"),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err_installed_cross.contains("isnet-anime")
                && err_installed_cross.contains("not `upscale`"),
            "{err_installed_cross}"
        );

        let _ = std::fs::remove_dir_all(empty_dir);
    }
}
