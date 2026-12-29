//! MCP tool definitions (JSON Schemas) and handlers for all 8 `vpaint-mcp` tools.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use serde::Serialize;
use serde_json::{Value, json};
use vpaint_core::ai_models::{PackKind, builtin_registry, list_installed};
use vpaint_core::{Document, EffectSpec, Surface};
use vpaint_headless::ai::{ai_store_root, validate_ai_step_with_cli};
use vpaint_headless::{
    ALL_AI_EFFECT_NAMES, AiEffectKind, ChainStep, Device, effect_name, load_mask, parse_step_value,
    same_file, write_atomic_image,
};

use crate::contact_sheet::{
    CheckerboardMode, CompareMode, ContactTile, CropRect, DEFAULT_TILE_SIZE, apply_crop,
    compose_before_after, compose_contact_sheet, encode_surface_png_base64,
    prepare_preview_surface,
};
use crate::metrics::compute_metrics;
use crate::session::{
    SessionStore, SweepVariant, compact_step_label, load_flat_image, step_to_json,
    write_atomic_json,
};

const MAX_SWEEP_VARIANTS: usize = 16;

/// One MCP `content` block inside a `tools/call` result.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
}

/// MCP `tools/call` response payload.
#[derive(Clone, Debug, Serialize)]
pub struct ToolResult {
    pub content: Vec<ContentBlock>,
    #[serde(rename = "isError", skip_serializing_if = "is_false")]
    pub is_error: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl ToolResult {
    pub fn ok_json(value: &Value) -> Self {
        let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
        Self {
            content: vec![ContentBlock::Text { text }],
            is_error: false,
        }
    }

    pub fn ok_image_and_json(png_base64: String, value: &Value) -> Self {
        let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
        Self {
            content: vec![
                ContentBlock::Image {
                    data: png_base64,
                    mime_type: "image/png".to_owned(),
                },
                ContentBlock::Text { text },
            ],
            is_error: false,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::Text {
                text: message.into(),
            }],
            is_error: true,
        }
    }
}

/// Dispatches an MCP `tools/call` by tool name. Returns `Err` only for unknown
/// tool names (which maps to JSON-RPC `-32602`). Tool execution/validation
/// errors return `Ok(ToolResult { is_error: true, .. })`.
pub fn dispatch_tool(
    store: &mut SessionStore,
    name: &str,
    args: &Value,
) -> Result<ToolResult, String> {
    let result = match name {
        "list_effects" => handle_list_effects(args),
        "session_open" => handle_session_open(store, args),
        "session_close" => handle_session_close(store, args),
        "sweep_effect" => handle_sweep_effect(store, args),
        "apply_step" => handle_apply_step(store, args),
        "undo" => handle_undo(store, args),
        "inspect_compare" => handle_inspect_compare(store, args),
        "export_image" => handle_export_image(store, args),
        other => return Err(format!("unknown tool `{other}`")),
    };
    Ok(result.unwrap_or_else(ToolResult::error))
}

/// JSON Schema definitions for `tools/list`.
pub fn tool_definitions() -> Vec<Value> {
    let crop_schema = json!({
        "type": "object",
        "description": "Optional 1:1 pixel region of interest (clamped to image bounds).",
        "properties": {
            "x": { "type": "integer", "minimum": 0 },
            "y": { "type": "integer", "minimum": 0 },
            "width": { "type": "integer", "minimum": 1 },
            "height": { "type": "integer", "minimum": 1 }
        },
        "required": ["x", "y", "width", "height"]
    });

    vec![
        json!({
            "name": "list_effects",
            "description": "List available classical Vulkan Paint effects (with exact snake_case JSON examples) and all 11 AI sidecar effects with installed vs. available models.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter applied to effect names, labels, and AI model IDs."
                    },
                    "include_ai": {
                        "type": "boolean",
                        "description": "Include AI sidecar effects and installed model status (default: true)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 120,
                        "description": "Maximum number of classical effects to return (default: 30, max: 120)."
                    }
                }
            }
        }),
        json!({
            "name": "session_open",
            "description": "Load a flat image (PNG, JPEG, WebP, BMP, TGA, TIFF, QOI, DDS, AVIF, JXL) into an in-memory editing session and return its session_id, dimensions, numerical metrics, and a preview PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Path to a flat single-layer image file (.vpaint project files are rejected)."
                    },
                    "device": {
                        "type": "string",
                        "enum": ["auto", "gpu", "cpu"],
                        "description": "Compute device for this session (default: auto)."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "description": "Max side length in pixels for the returned preview PNG (default: 512)."
                    }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "session_close",
            "description": "Close an editing session and free its in-memory surfaces.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" }
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "sweep_effect",
            "description": "Run 1..16 classical or AI effect variants against the current session surface, cache them as V1..Vn, and return ONE labeled PNG contact sheet (with ORIG + V1..Vn tiles, optional 1:1 crop, automatic checkerboard for alpha) plus per-variant metrics and timings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "variants": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 16,
                        "description": "List of ChainStep JSON values (classical EffectSpec JSON or {\"ai\": {...}})."
                    },
                    "labels": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional custom tile labels (aligned by index with variants)."
                    },
                    "include_original": {
                        "type": "boolean",
                        "description": "Include an ORIG tile showing the current session surface (default: true)."
                    },
                    "crop": crop_schema,
                    "tile_size": {
                        "type": "integer",
                        "minimum": 128,
                        "maximum": 768,
                        "description": "Max tile side length in pixels (default: 384)."
                    },
                    "columns": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 16,
                        "description": "Optional grid column count (auto-chosen when omitted)."
                    },
                    "mask_path": {
                        "type": "string",
                        "description": "Optional soft selection mask image path matching the current surface dimensions."
                    },
                    "checkerboard": {
                        "type": "string",
                        "enum": ["auto", "always", "never"],
                        "description": "Checkerboard backdrop behind transparent pixels (default: auto)."
                    },
                    "ai_timeout_secs": {
                        "type": "integer",
                        "minimum": 5,
                        "maximum": 3600,
                        "description": "Optional per-variant AI sidecar timeout in seconds."
                    }
                },
                "required": ["session_id", "variants"]
            }
        }),
        json!({
            "name": "apply_step",
            "description": "Commit a step onto the session checkpoint stack. Pass EITHER variant_id (e.g. \"V2\" from the last sweep_effect — instant, zero recompute) OR step (a ChainStep JSON value).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "variant_id": {
                        "type": "string",
                        "description": "Variant ID (e.g. \"V1\", \"V2\") from the session's most recent sweep_effect."
                    },
                    "step": {
                        "description": "Classical EffectSpec JSON or {\"ai\": {...}} step to execute and commit."
                    },
                    "mask_path": {
                        "type": "string",
                        "description": "Optional soft selection mask path (used when executing `step`)."
                    },
                    "ai_timeout_secs": {
                        "type": "integer",
                        "minimum": 5,
                        "maximum": 3600
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "description": "Max side length for the returned preview PNG (default: 512)."
                    }
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "undo",
            "description": "Undo the most recent applied step (or reset the entire session back to original when reset=true) and return updated metrics + preview PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "reset": {
                        "type": "boolean",
                        "description": "If true, discard all applied steps and revert to the original image (default: false)."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536
                    }
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "inspect_compare",
            "description": "Generate a labeled BEFORE / AFTER comparison PNG (side_by_side or split) against either original or previous checkpoint, with optional 1:1 crop and diff metrics.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "mode": {
                        "type": "string",
                        "enum": ["side_by_side", "split"],
                        "description": "Comparison layout (default: side_by_side)."
                    },
                    "against": {
                        "type": "string",
                        "enum": ["original", "previous"],
                        "description": "Baseline image to compare against (default: original)."
                    },
                    "crop": crop_schema,
                    "max_dim": {
                        "type": "integer",
                        "minimum": 128,
                        "maximum": 1536,
                        "description": "Max side length in pixels (default: 768)."
                    },
                    "checkerboard": {
                        "type": "string",
                        "enum": ["auto", "always", "never"]
                    }
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "export_image",
            "description": "Atomically write the session's current image to output_path (format chosen by extension) and optionally write a reproducible `vpaint --headless` recipe JSON.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "output_path": {
                        "type": "string",
                        "description": "Destination image path (e.g. out.png, out.webp, out.jpg)."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "description": "Allow overwriting the original input file (default: false)."
                    },
                    "recipe_path": {
                        "type": "string",
                        "description": "Optional path to atomically write {\"version\": 1, \"effects\": [...]}."
                    }
                },
                "required": ["session_id", "output_path"]
            }
        }),
    ]
}

fn handle_list_effects(args: &Value) -> Result<ToolResult, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let include_ai = args
        .get("include_ai")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(30)
        .clamp(1, 120) as usize;

    let mut classical_all: Vec<Value> = Vec::new();
    for spec in EffectSpec::ALL.iter() {
        let name = effect_name(spec);
        let label = spec.label();
        let example = serde_json::to_value(spec).unwrap_or_else(|_| json!(name));
        if let Some(q) = &query {
            let hay = format!("{name} {} {example}", label.to_ascii_lowercase());
            if !hay.contains(q.as_str()) {
                continue;
            }
        }
        classical_all.push(json!({
            "name": name,
            "label": label,
            "cpu_only": spec.runs_on_cpu_only(),
            "example": example,
        }));
    }
    let total_classical_matched = classical_all.len();
    classical_all.truncate(limit);

    let ai_effects = if include_ai {
        let registry = builtin_registry();
        let ai_dir = ai_store_root();
        let installed_packs = list_installed(&ai_dir).unwrap_or_default();
        let installed_ids: HashSet<String> = installed_packs.into_iter().map(|p| p.id).collect();

        let mut list = Vec::new();
        for &ai_name in ALL_AI_EFFECT_NAMES {
            let Some(kind) = AiEffectKind::from_name(ai_name) else {
                continue;
            };
            let task = kind.task();
            let mut models = Vec::new();
            let mut installed_for_effect = Vec::new();
            for pack in registry
                .iter()
                .filter(|p| !p.test_only && p.kind == PackKind::Model && p.task == Some(task))
            {
                let is_installed = installed_ids.contains(pack.id);
                if is_installed {
                    installed_for_effect.push(pack.id);
                }
                models.push(json!({
                    "id": pack.id,
                    "display_name": pack.display_name(),
                    "summary": pack.short_summary(),
                    "installed": is_installed,
                    "size": pack.size_label(),
                }));
            }
            if let Some(q) = &query {
                let model_text: String = models
                    .iter()
                    .filter_map(|m| m.get("id").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" ");
                let hay = format!(
                    "{ai_name} {} {}",
                    task.display_name().to_ascii_lowercase(),
                    model_text.to_ascii_lowercase()
                );
                if !hay.contains(q.as_str()) {
                    continue;
                }
            }
            list.push(json!({
                "effect": ai_name,
                "display_name": task.display_name(),
                "example": ai_example_json(kind),
                "installed_models": installed_for_effect,
                "models": models,
            }));
        }
        Some(list)
    } else {
        None
    };

    let mut response = json!({
        "classical_count": classical_all.len(),
        "classical_total_matched": total_classical_matched,
        "classical_total_available": EffectSpec::ALL.len(),
        "classical": classical_all,
    });
    if let Some(ai) = ai_effects {
        response["ai_count"] = json!(ai.len());
        response["ai"] = Value::Array(ai);
    }
    Ok(ToolResult::ok_json(&response))
}

fn ai_example_json(kind: AiEffectKind) -> Value {
    match kind {
        AiEffectKind::Inpaint => {
            json!({"ai": {"effect": "inpaint", "model": "migan-ncnn", "params": {"mask": "mask.png"}}})
        }
        AiEffectKind::Matte => json!({"ai": {"effect": "matte", "model": "u2net-ncnn"}}),
        AiEffectKind::Colorize => json!({"ai": {"effect": "colorize", "model": "ddcolor-ncnn"}}),
        AiEffectKind::ReferenceColorize => {
            json!({"ai": {"effect": "reference_colorize", "params": {"reference": "ref.png"}}})
        }
        AiEffectKind::Upscale => {
            json!({"ai": {"effect": "upscale", "model": "realesrgan-x4v3", "params": {"scale": 4}}})
        }
        AiEffectKind::Segment => {
            json!({"ai": {"effect": "segment", "params": {"points": [{"x": 100, "y": 100, "foreground": true}]}}})
        }
        AiEffectKind::LineArt => json!({"ai": {"effect": "lineart"}}),
        AiEffectKind::Depth => {
            json!({"ai": {"effect": "depth", "params": {"bokeh": true, "depth_blur": 12.0, "focus": 0.5}}})
        }
        AiEffectKind::Deblur => json!({"ai": {"effect": "deblur"}}),
        AiEffectKind::FaceRestore => {
            json!({"ai": {"effect": "face_restore", "params": {"blend": 0.85}}})
        }
        AiEffectKind::Interpolate => {
            json!({"ai": {"effect": "interpolate", "params": {"input2": "frame2.png", "timestep": 0.5}}})
        }
    }
}

fn parse_device(args: &Value) -> Result<Device, String> {
    match args.get("device").and_then(Value::as_str) {
        None => Ok(Device::Auto),
        Some(s) => match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Device::Auto),
            "gpu" => Ok(Device::Gpu),
            "cpu" => Ok(Device::Cpu),
            other => Err(format!(
                "invalid device `{other}` (expected \"auto\", \"gpu\", or \"cpu\")"
            )),
        },
    }
}

fn parse_crop(args: &Value) -> Result<Option<CropRect>, String> {
    match args.get("crop") {
        None | Some(Value::Null) => Ok(None),
        Some(val) => serde_json::from_value::<CropRect>(val.clone())
            .map(Some)
            .map_err(|err| format!("invalid crop: {err}")),
    }
}

fn parse_checkerboard(args: &Value) -> Result<CheckerboardMode, String> {
    match args.get("checkerboard") {
        None | Some(Value::Null) => Ok(CheckerboardMode::Auto),
        Some(Value::Bool(true)) => Ok(CheckerboardMode::Always),
        Some(Value::Bool(false)) => Ok(CheckerboardMode::Never),
        Some(Value::String(s)) => CheckerboardMode::parse(s),
        Some(other) => Err(format!(
            "invalid checkerboard value `{other}` (expected \"auto\", \"always\", or \"never\")"
        )),
    }
}

fn require_string<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing required string parameter `{key}`"))
}

fn handle_session_open(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let path_str = require_string(args, "path")?;
    let device = parse_device(args)?;
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;

    let path = PathBuf::from(path_str);
    let surface = load_flat_image(&path)?;
    let metrics = compute_metrics(&surface, None);
    let preview = prepare_preview_surface(&surface, preview_max_dim, CheckerboardMode::Auto);
    let png_b64 = encode_surface_png_base64(&preview)?;

    let session = store.insert_session(path, device, surface);
    let payload = json!({
        "session_id": session.id,
        "path": session.source_path.display().to_string(),
        "device": session.device.as_str(),
        "width": metrics.width,
        "height": metrics.height,
        "metrics": metrics,
        "applied_steps": 0,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_session_close(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    store.close(session_id)?;
    Ok(ToolResult::ok_json(&json!({
        "session_id": session_id,
        "closed": true,
    })))
}

fn handle_sweep_effect(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let started = Instant::now();
    let session_id = require_string(args, "session_id")?;
    let raw_variants = args
        .get("variants")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing required array parameter `variants`".to_owned())?;
    if raw_variants.is_empty() || raw_variants.len() > MAX_SWEEP_VARIANTS {
        return Err(format!(
            "`variants` must contain between 1 and {MAX_SWEEP_VARIANTS} entries (got {})",
            raw_variants.len()
        ));
    }

    let custom_labels: Vec<Option<String>> = match args.get("labels") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|v| v.as_str().map(ToOwned::to_owned))
            .collect(),
        Some(_) => return Err("`labels` must be an array of strings".to_owned()),
    };

    let include_original = args
        .get("include_original")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let crop = parse_crop(args)?;
    let tile_size = args
        .get("tile_size")
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(DEFAULT_TILE_SIZE)) as u32;
    let columns = args
        .get("columns")
        .and_then(Value::as_u64)
        .map(|c| c as u32);
    let checkerboard = parse_checkerboard(args)?;
    let mask_path = args
        .get("mask_path")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let ai_timeout_secs = args.get("ai_timeout_secs").and_then(Value::as_u64);

    // 1. Validate every ChainStep upfront before running anything.
    let mut parsed_steps: Vec<ChainStep> = Vec::with_capacity(raw_variants.len());
    for (idx, val) in raw_variants.iter().enumerate() {
        let step = parse_step_value(idx, val.clone())
            .map_err(|err| format!("variant V{}: {err}", idx + 1))?;
        if let ChainStep::Ai(ai_step) = &step {
            validate_ai_step_with_cli(idx, ai_step, mask_path.is_some())
                .map_err(|err| format!("variant V{}: {err}", idx + 1))?;
        }
        parsed_steps.push(step);
    }

    // 2. Snapshot current surface & device from session.
    let (base_surface, device) = {
        let session = store.get(session_id)?;
        (session.current_surface().clone(), session.device)
    };

    // Validate crop upfront against base surface.
    let base_crop_surface = match crop {
        Some(rect) => Some(apply_crop(&base_surface, rect)?),
        None => None,
    };

    // Load optional mask once.
    let mask_selection = match &mask_path {
        Some(path) => {
            let (sel, _) = load_mask(path, base_surface.width(), base_surface.height())
                .map_err(|err| err.to_string())?;
            Some(sel)
        }
        None => None,
    };

    // 3. Execute each variant, capturing per-variant runtime errors gracefully.
    struct RenderedVariant {
        variant_id: String,
        label: String,
        step: ChainStep,
        full_surface: Option<Surface>,
        tile_surface: Option<Surface>,
        backend: Option<String>,
        model: Option<String>,
        millis: f64,
        error: Option<String>,
    }

    let mut rendered: Vec<RenderedVariant> = Vec::with_capacity(parsed_steps.len());
    let mut cached_sweep: Vec<SweepVariant> = Vec::with_capacity(parsed_steps.len());

    for (idx, step) in parsed_steps.into_iter().enumerate() {
        let variant_id = format!("V{}", idx + 1);
        let label = custom_labels
            .get(idx)
            .and_then(|l| l.clone())
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| compact_step_label(&step));

        let step_started = Instant::now();
        match store.run_step(
            device,
            &base_surface,
            &step,
            mask_selection.as_ref(),
            ai_timeout_secs,
        ) {
            Ok((out_surface, record)) => {
                let tile_surface = match crop {
                    Some(rect) => {
                        // If a variant changed dimensions (e.g. AI upscale), scale crop proportionally.
                        let scaled_rect = scale_crop_for_surface(
                            rect,
                            base_surface.width(),
                            base_surface.height(),
                            out_surface.width(),
                            out_surface.height(),
                        );
                        match apply_crop(&out_surface, scaled_rect) {
                            Ok(cropped) => Some(cropped),
                            Err(_) => Some(out_surface.clone()),
                        }
                    }
                    None => Some(out_surface.clone()),
                };
                cached_sweep.push(SweepVariant {
                    variant_id: variant_id.clone(),
                    step: step.clone(),
                    surface: out_surface.clone(),
                });
                rendered.push(RenderedVariant {
                    variant_id,
                    label,
                    step,
                    full_surface: Some(out_surface),
                    tile_surface,
                    backend: Some(record.backend.as_str().to_owned()),
                    model: record.model,
                    millis: record.millis,
                    error: None,
                });
            }
            Err(err) => {
                rendered.push(RenderedVariant {
                    variant_id,
                    label,
                    step,
                    full_surface: None,
                    tile_surface: None,
                    backend: None,
                    model: None,
                    millis: step_started.elapsed().as_secs_f64() * 1000.0,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    // Store successful variants in session.last_sweep so apply_step(variant_id) is instant.
    if let Ok(session) = store.get_mut(session_id) {
        session.last_sweep = cached_sweep;
    }

    // 4. Compose labeled contact sheet.
    let mut tiles: Vec<ContactTile<'_>> =
        Vec::with_capacity(rendered.len() + usize::from(include_original));
    if include_original {
        let orig_surf = base_crop_surface.as_ref().unwrap_or(&base_surface);
        tiles.push(ContactTile {
            id: "ORIG".to_owned(),
            label: format!("{}x{}", base_surface.width(), base_surface.height()),
            surface: Some(orig_surf),
            error: None,
        });
    }
    for rv in &rendered {
        tiles.push(ContactTile {
            id: rv.variant_id.clone(),
            label: rv.label.clone(),
            surface: rv.tile_surface.as_ref(),
            error: rv.error.clone(),
        });
    }

    let sheet = compose_contact_sheet(&tiles, tile_size, columns, checkerboard);
    let png_b64 = encode_surface_png_base64(&sheet)?;

    // 5. Build per-variant JSON report.
    let variant_reports: Vec<Value> = rendered
        .iter()
        .map(|rv| {
            let metrics = rv
                .full_surface
                .as_ref()
                .map(|s| compute_metrics(s, Some(&base_surface)));
            let mut obj = json!({
                "variant_id": rv.variant_id,
                "label": rv.label,
                "step": step_to_json(&rv.step),
                "millis": (rv.millis * 100.0).round() / 100.0,
            });
            if let Some(backend) = &rv.backend {
                obj["backend"] = json!(backend);
            }
            if let Some(model) = &rv.model {
                obj["model"] = json!(model);
            }
            if let Some(m) = metrics {
                obj["metrics"] = json!(m);
            }
            if let Some(err) = &rv.error {
                obj["error"] = json!(err);
            }
            obj
        })
        .collect();

    let total_millis = (started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let payload = json!({
        "session_id": session_id,
        "sheet_width": sheet.width(),
        "sheet_height": sheet.height(),
        "crop": crop,
        "include_original": include_original,
        "variants": variant_reports,
        "total_millis": total_millis,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn scale_crop_for_surface(
    rect: CropRect,
    base_w: u32,
    base_h: u32,
    out_w: u32,
    out_h: u32,
) -> CropRect {
    if base_w == out_w && base_h == out_h || base_w == 0 || base_h == 0 {
        return rect;
    }
    let sx = f64::from(out_w) / f64::from(base_w);
    let sy = f64::from(out_h) / f64::from(base_h);
    CropRect {
        x: ((f64::from(rect.x) * sx).round() as u32).min(out_w.saturating_sub(1)),
        y: ((f64::from(rect.y) * sy).round() as u32).min(out_h.saturating_sub(1)),
        width: ((f64::from(rect.width) * sx).round() as u32).max(1),
        height: ((f64::from(rect.height) * sy).round() as u32).max(1),
    }
}

fn handle_apply_step(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let variant_id = args
        .get("variant_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_step = args.get("step").filter(|v| !v.is_null());
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;

    if variant_id.is_some() && raw_step.is_some() {
        return Err("provide either `variant_id` or `step`, not both".to_owned());
    }
    if variant_id.is_none() && raw_step.is_none() {
        return Err(
            "must provide either `variant_id` (from last sweep_effect) or `step`".to_owned(),
        );
    }

    let (committed_surface, committed_step, backend, millis, cached) = if let Some(vid) = variant_id
    {
        let session = store.get(session_id)?;
        let found = session.find_sweep_variant(vid).ok_or_else(|| {
                let avail: Vec<&str> = session
                    .last_sweep
                    .iter()
                    .map(|v| v.variant_id.as_str())
                    .collect();
                if avail.is_empty() {
                    format!(
                        "variant `{vid}` not found: no cached sweep_effect results in session `{session_id}`"
                    )
                } else {
                    format!(
                        "variant `{vid}` not found in last sweep (available: {})",
                        avail.join(", ")
                    )
                }
            })?;
        (
            found.surface.clone(),
            found.step.clone(),
            "cached-sweep".to_owned(),
            0.0,
            true,
        )
    } else {
        let mask_path = args
            .get("mask_path")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let ai_timeout_secs = args.get("ai_timeout_secs").and_then(Value::as_u64);
        let step = parse_step_value(0, raw_step.unwrap().clone()).map_err(|err| err.to_string())?;
        if let ChainStep::Ai(ai_step) = &step {
            validate_ai_step_with_cli(0, ai_step, mask_path.is_some())
                .map_err(|err| err.to_string())?;
        }
        let (base, device) = {
            let session = store.get(session_id)?;
            (session.current_surface().clone(), session.device)
        };
        let mask_selection = match &mask_path {
            Some(path) => {
                let (sel, _) =
                    load_mask(path, base.width(), base.height()).map_err(|err| err.to_string())?;
                Some(sel)
            }
            None => None,
        };
        let (out, record) = store
            .run_step(
                device,
                &base,
                &step,
                mask_selection.as_ref(),
                ai_timeout_secs,
            )
            .map_err(|err| err.to_string())?;
        (
            out,
            step,
            record.backend.as_str().to_owned(),
            record.millis,
            false,
        )
    };

    let (metrics, applied_steps, preview_b64) = {
        let session = store.get_mut(session_id)?;
        let prev = session.current_surface().clone();
        session.push_step(committed_surface, committed_step.clone());
        let curr = session.current_surface();
        let metrics = compute_metrics(curr, Some(&prev));
        let preview = prepare_preview_surface(curr, preview_max_dim, CheckerboardMode::Auto);
        let b64 = encode_surface_png_base64(&preview)?;
        (metrics, session.checkpoints.len(), b64)
    };

    let payload = json!({
        "session_id": session_id,
        "applied_step": step_to_json(&committed_step),
        "applied_steps": applied_steps,
        "backend": backend,
        "cached": cached,
        "millis": (millis * 100.0).round() / 100.0,
        "metrics": metrics,
    });
    Ok(ToolResult::ok_image_and_json(preview_b64, &payload))
}

fn handle_undo(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let reset = args.get("reset").and_then(Value::as_bool).unwrap_or(false);
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;

    let session = store.get_mut(session_id)?;
    let undone = if reset {
        let had = !session.checkpoints.is_empty();
        session.reset();
        had
    } else {
        session.undo()
    };

    let curr = session.current_surface();
    let metrics = compute_metrics(curr, Some(&session.original));
    let preview = prepare_preview_surface(curr, preview_max_dim, CheckerboardMode::Auto);
    let b64 = encode_surface_png_base64(&preview)?;

    let payload = json!({
        "session_id": session_id,
        "reset": reset,
        "undone": undone,
        "applied_steps": session.checkpoints.len(),
        "metrics": metrics,
    });
    Ok(ToolResult::ok_image_and_json(b64, &payload))
}

fn handle_inspect_compare(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let mode = match args.get("mode").and_then(Value::as_str) {
        None => CompareMode::SideBySide,
        Some(s) => CompareMode::parse(s)?,
    };
    let against = match args.get("against").and_then(Value::as_str) {
        None | Some("original") => "original",
        Some("previous") => "previous",
        Some(other) => {
            return Err(format!(
                "invalid `against` value `{other}` (expected \"original\" or \"previous\")"
            ));
        }
    };
    let crop = parse_crop(args)?;
    let max_dim = args.get("max_dim").and_then(Value::as_u64).unwrap_or(768) as u32;
    let checkerboard = parse_checkerboard(args)?;

    let session = store.get(session_id)?;
    let before_full = if against == "previous" {
        session.previous_surface()
    } else {
        &session.original
    };
    let after_full = session.current_surface();

    let (before_view, after_view) = match crop {
        Some(rect) => {
            let b = apply_crop(before_full, rect)?;
            let scaled = scale_crop_for_surface(
                rect,
                before_full.width(),
                before_full.height(),
                after_full.width(),
                after_full.height(),
            );
            let a = apply_crop(after_full, scaled)?;
            (b, a)
        }
        None => (before_full.clone(), after_full.clone()),
    };

    let compared = compose_before_after(&before_view, &after_view, mode, max_dim, checkerboard);
    let png_b64 = encode_surface_png_base64(&compared)?;

    let before_metrics = compute_metrics(&before_view, None);
    let after_metrics = compute_metrics(&after_view, Some(&before_view));

    let payload = json!({
        "session_id": session_id,
        "mode": match mode {
            CompareMode::SideBySide => "side_by_side",
            CompareMode::Split => "split",
        },
        "against": against,
        "crop": crop,
        "applied_steps": session.checkpoints.len(),
        "before_metrics": before_metrics,
        "after_metrics": after_metrics,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_export_image(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let started = Instant::now();
    let session_id = require_string(args, "session_id")?;
    let output_str = require_string(args, "output_path")?;
    let overwrite = args
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let recipe_path = args
        .get("recipe_path")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let output_path = PathBuf::from(output_str);
    let session = store.get(session_id)?;

    if !overwrite && same_file(&session.source_path, &output_path) {
        return Err(format!(
            "refusing to overwrite original input `{}` without `overwrite: true`",
            output_path.display()
        ));
    }

    let current = session.current_surface().clone();
    let doc_name = output_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "vpaint-mcp".to_owned());
    let doc = Document::from_surface(current, doc_name);
    write_atomic_image(&doc, &output_path).map_err(|err| err.to_string())?;

    let mut written_recipe: Option<String> = None;
    if let Some(rpath) = recipe_path {
        if session.checkpoints.is_empty() {
            return Err(
                "cannot write recipe_path when 0 steps have been applied (vpaint --headless requires at least 1 effect)"
                    .to_owned(),
            );
        }
        let recipe = session.to_recipe_json();
        write_atomic_json(&rpath, &recipe)?;
        written_recipe = Some(rpath.display().to_string());
    }

    let elapsed_ms = (started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let payload = json!({
        "session_id": session_id,
        "output_path": output_path.display().to_string(),
        "recipe_path": written_recipe,
        "width": doc.width(),
        "height": doc.height(),
        "applied_steps": session.checkpoints.len(),
        "millis": elapsed_ms,
    });
    Ok(ToolResult::ok_json(&payload))
}
