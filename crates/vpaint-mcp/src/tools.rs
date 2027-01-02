//! MCP tool definitions (JSON Schemas) and handlers for all 18 `vpaint-mcp` tools.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use vpaint_ai::invoke::{SidecarJob, format_sam_prompt_points, run_sidecar_job};
use vpaint_core::ai_models::{
    AiTask, PackKind, builtin_registry, list_installed, resolve_installed_models_for_task,
    resolve_sam_triple,
};
use vpaint_core::{BlendMode, Document, EffectSpec, Rgba8, Surface};
use vpaint_headless::ai::{ai_store_root, validate_ai_step_with_cli};
use vpaint_headless::{
    ALL_AI_EFFECT_NAMES, AiEffectKind, ChainStep, Device, default_workflows_dir, effect_name,
    list_workflows, load_mask, load_workflow, parse_recipe, parse_step_value, same_file,
    validate_workflow, write_atomic_image,
};

use crate::contact_sheet::{
    CheckerboardMode, CompareMode, ContactTile, CropRect, DEFAULT_TILE_SIZE, apply_crop,
    compose_before_after_with_grid_origin, compose_contact_sheet, encode_surface_png_base64,
    fit_within, prepare_preview_surface_with_grid,
};
use crate::draw_ops::{MAX_DRAW_OPS, execute_draw_batch, parse_points_array};
use crate::image_ops::{
    CompositePlacement, composite_surfaces, crop_surface, flip_surface, pad_surface,
    parse_blend_mode, resize_lanczos3, rotate_surface,
};
use crate::mask_ops::{
    HoleFillMode, clear_masked, combine_optional_mask, compute_mask_stats, extract_cutout,
    fill_masked_color, fill_masked_content_aware, finalize_ai_mask, mask_color_range, mask_ellipse,
    mask_from_alpha, mask_from_file, mask_linear_gradient, mask_luma_range, mask_magic_wand,
    mask_polygon, mask_radial_gradient, mask_rect, move_selection, parse_optional_mask_index,
    parse_sam_prompt_points_and_box, parse_selection_combine_mode, render_mask_preview,
};
use crate::metrics::{SamplePointRequest, compute_metrics, sample_surface_colors};
use crate::session::{
    SessionStore, SweepVariant, compact_step_label, load_flat_image, step_to_json,
    write_atomic_json,
};

const MAX_SWEEP_VARIANTS: usize = 16;
const MAX_CANVAS_DIM: u32 = 8192;
const MAX_COMPOSITE_DIMENSION: u32 = 16_384;
const MAX_COMPOSITE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_GALLERY_CACHED_VARIANTS: usize = 24;

fn step_ignores_mask(step: &ChainStep) -> bool {
    matches!(
        step,
        ChainStep::Ai(ai) if ai.effect == AiEffectKind::Upscale
    )
}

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
        "session_create" => handle_session_create(store, args),
        "session_close" => handle_session_close(store, args),
        "sweep_effect" => handle_sweep_effect(store, args),
        "apply_step" => handle_apply_step(store, args),
        "undo" => handle_undo(store, args),
        "inspect_compare" => handle_inspect_compare(store, args),
        "set_mask" => handle_set_mask(store, args),
        "selection_edit" => handle_selection_edit(store, args),
        "draw" => handle_draw(store, args),
        "transform" => handle_transform(store, args),
        "composite" => handle_composite(store, args),
        "sample_colors" => handle_sample_colors(store, args),
        "preview_gallery" => handle_preview_gallery(store, args),
        "export_image" => handle_export_image(store, args),
        "list_workflows" => handle_list_workflows(args),
        "batch_apply" => handle_batch_apply(store, args),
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

    let grid_overlay_schema = json!({
        "type": "boolean",
        "description": "Overlay subtle coordinate grid lines and original pixel coordinate labels along top & left edges (default: false)."
    });

    let rgba_array_schema = json!({
        "type": "array",
        "items": { "type": "integer", "minimum": 0, "maximum": 255 },
        "minItems": 4,
        "maxItems": 4,
        "description": "RGBA color as [r, g, b, a] with 0..=255 channels."
    });

    vec![
        json!({
            "name": "list_effects",
            "description": "List available classical 4nd3r_4r_sp3ll effects (with exact snake_case JSON examples) and all 11 AI sidecar effects with installed vs. available models.",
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
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "session_create",
            "description": "Create a brand-new blank canvas editing session (no input file required) with optional RGBA background fill. Returns session_id, dimensions, metrics, and a preview PNG (with checkerboard for transparent canvases and optional coordinate grid).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "width": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_CANVAS_DIM,
                        "description": "Canvas width in pixels (1..=8192)."
                    },
                    "height": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_CANVAS_DIM,
                        "description": "Canvas height in pixels (1..=8192)."
                    },
                    "background": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 0, "maximum": 255 },
                        "minItems": 4,
                        "maxItems": 4,
                        "description": "Initial RGBA canvas background color [r, g, b, a] (default: [0, 0, 0, 0] transparent)."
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
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["width", "height"]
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
            "description": "Run 1..16 classical or AI effect variants against the current session surface, cache them as V1..Vn, and return ONE labeled PNG contact sheet (with ORIG + V1..Vn tiles, optional 1:1 crop, automatic checkerboard for alpha) plus per-variant metrics and timings. Automatically uses the session's active_mask unless mask_path is given or ignore_mask=true.",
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
                        "description": "Optional soft selection mask image path matching the current surface dimensions (overrides session active_mask)."
                    },
                    "ignore_mask": {
                        "type": "boolean",
                        "description": "If true, ignore the session's active_mask for this sweep (default: false)."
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
            "description": "Commit a step onto the session checkpoint stack. Pass EITHER variant_id (e.g. \"V2\" from the last sweep_effect — instant, zero recompute) OR step (a ChainStep JSON value). Automatically uses session active_mask unless mask_path is given or ignore_mask=true.",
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
                        "description": "Optional soft selection mask path (used when executing `step`; overrides session active_mask)."
                    },
                    "ignore_mask": {
                        "type": "boolean",
                        "description": "If true, ignore the session's active_mask when executing `step` (default: false)."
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
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "undo",
            "description": "Undo the most recent applied step, transform, or composite (or reset the entire session back to original and clear active_mask when reset=true) and return updated metrics + preview PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "reset": {
                        "type": "boolean",
                        "description": "If true, discard all applied checkpoints, clear active_mask, and revert to the original image (default: false)."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "inspect_compare",
            "description": "Generate a labeled BEFORE / AFTER comparison PNG (side_by_side or split) against either original or previous checkpoint, with optional 1:1 crop, coordinate grid, and diff metrics.",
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
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "set_mask",
            "description": "Create, modify, or clear the session's active soft selection mask. Subsequent sweep_effect, apply_step, draw, and selection_edit calls automatically respect this mask unless ignore_mask=true. Returns mask coverage stats + a sakura-tinted mask overlay preview PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "mode": {
                        "type": "string",
                        "enum": [
                            "rect",
                            "ellipse",
                            "polygon",
                            "magic_wand",
                            "segment",
                            "smart_select",
                            "select_subject",
                            "linear_gradient",
                            "radial_gradient",
                            "luma_range",
                            "color_range",
                            "from_alpha",
                            "from_file",
                            "invert",
                            "feather",
                            "grow",
                            "shrink",
                            "border",
                            "smooth",
                            "clear"
                        ],
                        "description": "Mask operation mode."
                    },
                    "x": { "type": "integer", "description": "rect: left X coordinate; magic_wand: seed X coordinate." },
                    "y": { "type": "integer", "description": "rect: top Y coordinate; magic_wand: seed Y coordinate." },
                    "width": { "type": "integer", "minimum": 1, "description": "rect: width in pixels; border: border width in pixels (default 4)." },
                    "height": { "type": "integer", "minimum": 1, "description": "rect: height in pixels." },
                    "cx": { "type": "number", "description": "ellipse / radial_gradient: center X." },
                    "cy": { "type": "number", "description": "ellipse / radial_gradient: center Y." },
                    "rx": { "type": "number", "description": "ellipse: horizontal radius > 0." },
                    "ry": { "type": "number", "description": "ellipse: vertical radius > 0." },
                    "points": {
                        "type": "array",
                        "items": {
                            "type": "array",
                            "items": { "type": "number" },
                            "minItems": 2,
                            "maxItems": 3
                        },
                        "description": "polygon: ordered [x, y] vertices (min 3). segment/smart_select: prompt points [x, y] or [x, y, label] (0=bg, 1=fg, 2=box_tl, 3=box_br)."
                    },
                    "box": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 4,
                        "maxItems": 4,
                        "description": "segment/smart_select: optional bounding box [x0, y0, x1, y1]."
                    },
                    "mask_index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "segment/smart_select: optional MobileSAM candidate mask index."
                    },
                    "combine": {
                        "type": "string",
                        "enum": ["replace", "add", "subtract", "intersect", "xor"],
                        "default": "replace",
                        "description": "How to combine a newly created mask with the existing active_mask."
                    },
                    "contiguous": {
                        "type": "boolean",
                        "description": "magic_wand: if true (default), 4-neighbor flood fill from (x, y); if false, select all matching pixels globally."
                    },
                    "x0": { "type": "number", "description": "linear_gradient: start X (255 selected)." },
                    "y0": { "type": "number", "description": "linear_gradient: start Y (255 selected)." },
                    "x1": { "type": "number", "description": "linear_gradient: end X (0 unselected)." },
                    "y1": { "type": "number", "description": "linear_gradient: end Y (0 unselected)." },
                    "inner_radius": { "type": "number", "minimum": 0, "description": "radial_gradient: full-coverage inner radius." },
                    "outer_radius": { "type": "number", "description": "radial_gradient: zero-coverage outer radius." },
                    "min": { "type": "number", "minimum": 0, "maximum": 1, "description": "luma_range: minimum BT.709 luminance (0.0..=1.0)." },
                    "max": { "type": "number", "minimum": 0, "maximum": 1, "description": "luma_range: maximum BT.709 luminance (0.0..=1.0)." },
                    "r": { "type": "integer", "minimum": 0, "maximum": 255, "description": "color_range: target red channel." },
                    "g": { "type": "integer", "minimum": 0, "maximum": 255, "description": "color_range: target green channel." },
                    "b": { "type": "integer", "minimum": 0, "maximum": 255, "description": "color_range: target blue channel." },
                    "tolerance": { "type": "number", "minimum": 0, "maximum": 255, "description": "color_range: normalized RGB distance tolerance (0.0..=1.0); magic_wand: per-channel byte tolerance (0..=255, default: 24)." },
                    "softness": { "type": "number", "minimum": 0, "maximum": 1, "description": "luma_range / color_range: falloff softness (default: 0.0)." },
                    "path": { "type": "string", "description": "from_file: path to mask image matching surface dimensions." },
                    "feather": { "type": "number", "minimum": 0, "description": "Optional Gaussian feather radius in pixels (for newly created masks)." },
                    "radius": { "type": "number", "minimum": 0, "description": "feather/grow/shrink/border/smooth mode: radius in pixels." },
                    "invert": { "type": "boolean", "description": "Invert resulting mask coverage (default: false)." },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "description": "Max side length for the returned preview PNG (default: 512)."
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["session_id", "mode"]
            }
        }),
        json!({
            "name": "selection_edit",
            "description": "Edit pixels inside the session's active_mask (requires set_mask first): extract_cutout (with optional tight trim_transparent + padding), clear_masked (erase to transparent), fill_masked (solid RGBA or content_aware patch fill), or move_selection (lift, fill/clear hole, composite at dx/dy, and shift mask). Pushes one undoable checkpoint and returns metrics + preview PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "op": {
                        "type": "string",
                        "enum": ["extract_cutout", "clear_masked", "fill_masked", "move_selection"],
                        "description": "Selection editing operation."
                    },
                    "trim_transparent": {
                        "type": "boolean",
                        "description": "extract_cutout: crop tightly to the non-transparent bounding box (default: false)."
                    },
                    "padding": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 1024,
                        "description": "extract_cutout: optional transparent padding around trimmed cutout in pixels (default: 0)."
                    },
                    "color": rgba_array_schema,
                    "content_aware": {
                        "type": "boolean",
                        "description": "fill_masked: if true, fill/heal the masked region using vpaint-core patch-based content-aware fill."
                    },
                    "sample_radius": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 256,
                        "description": "fill_masked (content_aware): neighborhood sampling radius in pixels (default: 32)."
                    },
                    "patch_size": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 32,
                        "description": "fill_masked (content_aware): patch size in pixels (default: 2)."
                    },
                    "seed": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "fill_masked (content_aware): deterministic RNG seed (default: 0)."
                    },
                    "dx": {
                        "type": "integer",
                        "description": "move_selection: horizontal offset in pixels."
                    },
                    "dy": {
                        "type": "integer",
                        "description": "move_selection: vertical offset in pixels."
                    },
                    "fill_hole": {
                        "type": "string",
                        "enum": ["transparent", "content_aware", "color"],
                        "description": "move_selection: how to fill the original hole when keep_original=false (default: \"transparent\")."
                    },
                    "hole_color": rgba_array_schema,
                    "keep_original": {
                        "type": "boolean",
                        "description": "move_selection: if true, keep the original pixels in place (duplicate instead of cut-and-move; default: false)."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "description": "Max side length for the returned preview PNG (default: 512)."
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["session_id", "op"]
            }
        }),
        json!({
            "name": "draw",
            "description": "Apply an ordered batch of 1..=128 vector/raster drawing operations (brush_stroke, eraser_stroke, line, curve, rect, rounded_rect, ellipse, polygon, gradient, flood_fill) onto the current session surface in one undoable checkpoint. Respects session active_mask unless ignore_mask=true. Returns updated metrics + preview PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "ops": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MAX_DRAW_OPS,
                        "description": "Ordered array of drawing operations. Each object must have `op` in: brush_stroke ({points, color, radius?, hardness?, opacity?}), eraser_stroke ({points, radius?, hardness?, opacity?}), line ({x0, y0, x1, y1, color, width?}), curve ({x0, y0, cx, cy, x1, y1, cx2?, cy2?, color, width?}), rect ({x, y, width, height, fill?, stroke?, stroke_width?}), rounded_rect ({x, y, width, height, radius?, fill?, stroke?, stroke_width?}), ellipse ({cx, cy, rx, ry, fill?, stroke?, stroke_width?}), polygon ({points, fill?, stroke?, stroke_width?}), gradient ({kind?, x0, y0, x1, y1, start_color, end_color, opacity?}), flood_fill ({x, y, color, tolerance?, contiguous?}).",
                        "items": {
                            "type": "object",
                            "properties": {
                                "op": {
                                    "type": "string",
                                    "enum": [
                                        "brush_stroke",
                                        "eraser_stroke",
                                        "line",
                                        "curve",
                                        "rect",
                                        "rounded_rect",
                                        "ellipse",
                                        "polygon",
                                        "gradient",
                                        "flood_fill"
                                    ]
                                }
                            },
                            "required": ["op"]
                        }
                    },
                    "ignore_mask": {
                        "type": "boolean",
                        "description": "If true, ignore the session's active_mask for this draw batch (default: false)."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "description": "Max side length for the returned preview PNG (default: 512)."
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["session_id", "ops"]
            }
        }),
        json!({
            "name": "transform",
            "description": "Apply a geometry transform (resize with Lanczos3, crop, rotate 90/180/270 CW, flip horizontal/vertical, or pad) onto the session undo stack. Clears active_mask if dimensions change. Returns updated metrics + preview PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "op": {
                        "type": "string",
                        "enum": ["resize", "crop", "rotate", "flip", "pad"],
                        "description": "Geometry operation."
                    },
                    "width": { "type": "integer", "minimum": 1, "description": "resize / crop: width in pixels (for resize, omitting height preserves aspect ratio)." },
                    "height": { "type": "integer", "minimum": 1, "description": "resize / crop: height in pixels (for resize, omitting width preserves aspect ratio)." },
                    "x": { "type": "integer", "minimum": 0, "description": "crop: left X coordinate." },
                    "y": { "type": "integer", "minimum": 0, "description": "crop: top Y coordinate." },
                    "degrees": { "type": "integer", "enum": [90, 180, 270], "description": "rotate: clockwise rotation degrees." },
                    "axis": { "type": "string", "enum": ["horizontal", "vertical"], "description": "flip: flip axis." },
                    "top": { "type": "integer", "minimum": 0, "description": "pad: top padding in pixels (default: 0)." },
                    "right": { "type": "integer", "minimum": 0, "description": "pad: right padding in pixels (default: 0)." },
                    "bottom": { "type": "integer", "minimum": 0, "description": "pad: bottom padding in pixels (default: 0)." },
                    "left": { "type": "integer", "minimum": 0, "description": "pad: left padding in pixels (default: 0)." },
                    "color": rgba_array_schema,
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "description": "Max side length for the returned preview PNG (default: 512)."
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["session_id", "op"]
            }
        }),
        json!({
            "name": "composite",
            "description": "Composite an image file (overlay_path) or solid RGBA color (color) OVER or UNDER the current session surface with optional offset, resize, opacity, and blend mode. Undoable via undo. Returns updated metrics + preview PNG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "placement": {
                        "type": "string",
                        "enum": ["over", "under"],
                        "description": "Composite overlay above (\"over\", default) or behind (\"under\", e.g. background behind a transparent cutout) the current surface."
                    },
                    "overlay_path": {
                        "type": "string",
                        "description": "Path to a flat image file to composite (mutually exclusive with `color`)."
                    },
                    "color": rgba_array_schema,
                    "x": { "type": "integer", "description": "Horizontal offset in pixels (default: 0)." },
                    "y": { "type": "integer", "description": "Vertical offset in pixels (default: 0)." },
                    "width": { "type": "integer", "minimum": 1, "description": "Optional target width for the overlay (resizes overlay_path with Lanczos3, or sets solid fill width)." },
                    "height": { "type": "integer", "minimum": 1, "description": "Optional target height for the overlay (resizes overlay_path with Lanczos3, or sets solid fill height)." },
                    "opacity": { "type": "number", "minimum": 0, "maximum": 1, "description": "Overlay opacity in 0.0..=1.0 (default: 1.0)." },
                    "blend_mode": {
                        "type": "string",
                        "enum": ["normal", "multiply", "screen", "overlay", "darken", "lighten", "add"],
                        "description": "Blend mode (default: \"normal\")."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "description": "Max side length for the returned preview PNG (default: 512)."
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "sample_colors",
            "description": "Extract dominant color palette (hex/RGB/pct, ignoring transparent pixels), sample exact pixel or neighborhood RGBA values at requested coordinates, and compute a 16-bin normalized luminance histogram. Returns pure JSON (zero image tokens).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "palette_size": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 16,
                        "description": "Number of dominant palette colors to return (default: 6, max: 16)."
                    },
                    "points": {
                        "type": "array",
                        "description": "Optional list of pixel coordinates to sample.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "x": { "type": "integer", "minimum": 0 },
                                "y": { "type": "integer", "minimum": 0 },
                                "radius": { "type": "integer", "minimum": 0, "maximum": 64, "description": "Optional square neighborhood half-width (default: 0 = exact pixel)." }
                            },
                            "required": ["x", "y"]
                        }
                    },
                    "include_histogram": {
                        "type": "boolean",
                        "description": "Include 16-bin normalized BT.709 luminance histogram (default: true)."
                    }
                },
                "required": ["session_id"]
            }
        }),
        json!({
            "name": "preview_gallery",
            "description": "Render an on-demand visual effect gallery contact sheet for a curated category (`stylize`, `dither`, `color`, `distort`, `retro`, `glitch`, `blur`, `tone`, `photo`, `lineart`, `render`, `all`). When `session_id` is given, renders directly on the active session image (and caches `V1..Vn` in `last_sweep` so `apply_step(variant_id)` works immediately); when omitted, renders on a built-in procedural reference image (zero repo bloat).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "enum": crate::gallery::GALLERY_CATEGORIES,
                        "description": "Effect category to preview."
                    },
                    "session_id": {
                        "type": "string",
                        "description": "Optional open session ID. If omitted, uses the built-in synthetic 256x256 reference image."
                    },
                    "device": {
                        "type": "string",
                        "enum": ["auto", "gpu", "cpu"],
                        "description": "Execution backend when no session_id is given (default: auto)."
                    },
                    "include_original": {
                        "type": "boolean",
                        "description": "Include an ORIG reference tile first (default: true)."
                    },
                    "crop": crop_schema,
                    "tile_size": {
                        "type": "integer",
                        "minimum": 128,
                        "maximum": 512,
                        "description": "Max tile width/height in pixels (default: 256)."
                    },
                    "columns": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 6,
                        "description": "Optional explicit grid column count."
                    },
                    "checkerboard": {
                        "type": "string",
                        "enum": ["auto", "always", "never"],
                        "description": "Checkerboard compositing for alpha tiles (default: auto)."
                    },
                    "ignore_mask": {
                        "type": "boolean",
                        "description": "Ignore session.active_mask for this gallery (default: false)."
                    }
                },
                "required": ["category"]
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
        json!({
            "name": "list_workflows",
            "description": "List all saved user Workchains (classical and/or AI effect chains) from the shared 4nd3r_4r_sp3ll workflows directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter applied to workflow id, name, and description."
                    }
                }
            }
        }),
        json!({
            "name": "batch_apply",
            "description": "Apply an ordered classical/AI effect chain (from a session, saved Workchain, recipe file, or inline steps) to a folder or list of images. Writes each output atomically and continues past per-file errors.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_dir": {
                        "type": "string",
                        "description": "Directory of input images (provide exactly one of `input_dir` or `inputs`)."
                    },
                    "extensions": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "File extensions to include when scanning `input_dir` (default: [\"png\", \"jpg\", \"jpeg\", \"webp\"])."
                    },
                    "recursive": {
                        "type": "boolean",
                        "description": "Scan subdirectories recursively when using `input_dir` (default: false)."
                    },
                    "inputs": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "description": "Explicit list of input image paths (provide exactly one of `input_dir` or `inputs`)."
                    },
                    "output_dir": {
                        "type": "string",
                        "description": "Destination directory (created automatically if it does not exist)."
                    },
                    "suffix": {
                        "type": "string",
                        "description": "Optional filename suffix inserted before the extension (e.g. \"_edited\")."
                    },
                    "output_format": {
                        "type": "string",
                        "enum": ["png", "jpg", "jpeg", "webp"],
                        "description": "Optional output image format override (defaults to each input file's extension)."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "description": "Allow overwriting an input file in place (default: false)."
                    },
                    "session_id": {
                        "type": "string",
                        "description": "Use committed effect steps from an open session (provide exactly one of `session_id`, `workflow`, `recipe_path`, or `steps`)."
                    },
                    "workflow": {
                        "type": "string",
                        "description": "Saved user Workchain ID or name from the workflows directory."
                    },
                    "recipe_path": {
                        "type": "string",
                        "description": "Path to a `vpaint --headless` recipe JSON file."
                    },
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Inline array of ChainStep JSON values (classical EffectSpec or {\"ai\": {...}})."
                    },
                    "device": {
                        "type": "string",
                        "enum": ["auto", "gpu", "cpu"],
                        "description": "Compute device (default: auto)."
                    },
                    "ai_timeout_secs": {
                        "type": "integer",
                        "minimum": 5,
                        "maximum": 3600,
                        "description": "Per-step AI sidecar timeout in seconds."
                    }
                },
                "required": ["output_dir"]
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
            for pack in registry.iter().filter(|p| {
                !p.test_only
                    && p.kind == PackKind::Model
                    && p.task == Some(task)
                    && (kind != AiEffectKind::Segment || p.id != "mobilesam-decoder")
            }) {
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

fn parse_grid_overlay(args: &Value) -> bool {
    args.get("grid_overlay")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn require_f32(args: &Value, key: &str) -> Result<f32, String> {
    args.get(key)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .ok_or_else(|| format!("missing required numeric parameter `{key}`"))
}

fn require_i32(args: &Value, key: &str) -> Result<i32, String> {
    args.get(key)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| format!("missing required integer parameter `{key}`"))
}

fn require_u32(args: &Value, key: &str) -> Result<u32, String> {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| format!("missing required non-negative integer parameter `{key}`"))
}

fn require_u8(args: &Value, key: &str) -> Result<u8, String> {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| format!("missing required byte parameter `{key}` (0..=255)"))
}

fn parse_optional_rgba(args: &Value, key: &str) -> Result<Option<Rgba8>, String> {
    let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let arr = val
        .as_array()
        .ok_or_else(|| format!("`{key}` must be an array of 4 integers [r, g, b, a]"))?;
    if arr.len() != 4 {
        return Err(format!(
            "`{key}` must have exactly 4 elements [r, g, b, a] (got {})",
            arr.len()
        ));
    }
    let mut channels = [0u8; 4];
    for (i, item) in arr.iter().enumerate() {
        channels[i] = item
            .as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .ok_or_else(|| format!("`{key}[{i}]` must be an integer in 0..=255"))?;
    }
    Ok(Some(Rgba8::new(
        channels[0],
        channels[1],
        channels[2],
        channels[3],
    )))
}

fn handle_session_open(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let path_str = require_string(args, "path")?;
    let device = parse_device(args)?;
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;
    let grid_overlay = parse_grid_overlay(args);

    let path = PathBuf::from(path_str);
    let surface = load_flat_image(&path)?;
    let metrics = compute_metrics(&surface, None);
    let preview = prepare_preview_surface_with_grid(
        &surface,
        preview_max_dim,
        CheckerboardMode::Auto,
        grid_overlay,
    );
    let png_b64 = encode_surface_png_base64(&preview)?;

    let session = store.insert_session(Some(path), device, surface);
    let payload = json!({
        "session_id": session.id,
        "path": session.source_path.as_ref().map(|p| p.display().to_string()),
        "device": session.device.as_str(),
        "width": metrics.width,
        "height": metrics.height,
        "metrics": metrics,
        "applied_steps": 0,
        "grid_overlay": grid_overlay,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_session_create(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let width = require_u32(args, "width")?;
    let height = require_u32(args, "height")?;
    if width == 0 || width > MAX_CANVAS_DIM || height == 0 || height > MAX_CANVAS_DIM {
        return Err(format!(
            "`width` and `height` must be in 1..={MAX_CANVAS_DIM} (got {width}x{height})"
        ));
    }
    let bg = parse_optional_rgba(args, "background")?.unwrap_or(Rgba8::TRANSPARENT);
    let device = parse_device(args)?;
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;
    let grid_overlay = parse_grid_overlay(args);

    let surface = Surface::new(width, height, bg);
    let metrics = compute_metrics(&surface, None);
    let preview = prepare_preview_surface_with_grid(
        &surface,
        preview_max_dim,
        CheckerboardMode::Auto,
        grid_overlay,
    );
    let png_b64 = encode_surface_png_base64(&preview)?;

    let session = store.insert_session(None, device, surface);
    let payload = json!({
        "session_id": session.id,
        "device": session.device.as_str(),
        "width": width,
        "height": height,
        "background": [bg.r, bg.g, bg.b, bg.a],
        "metrics": metrics,
        "applied_steps": 0,
        "grid_overlay": grid_overlay,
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
    let ignore_mask = args
        .get("ignore_mask")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let ai_timeout_secs = args.get("ai_timeout_secs").and_then(Value::as_u64);

    // 1. Snapshot current surface, device, and active mask from session.
    let (base_surface, device, session_mask) = {
        let session = store.get(session_id)?;
        (
            session.current_surface().clone(),
            session.device,
            session.active_mask.clone(),
        )
    };

    // Resolve effective mask: explicit mask_path > session active_mask (unless ignore_mask).
    let mask_selection = match &mask_path {
        Some(path) => {
            let (sel, _) = load_mask(path, base_surface.width(), base_surface.height())
                .map_err(|err| err.to_string())?;
            Some(sel)
        }
        None if !ignore_mask => session_mask
            .filter(|m| m.width() == base_surface.width() && m.height() == base_surface.height()),
        None => None,
    };
    let mask_available = mask_selection.is_some();

    // 2. Validate every ChainStep upfront before running anything.
    let mut parsed_steps: Vec<ChainStep> = Vec::with_capacity(raw_variants.len());
    for (idx, val) in raw_variants.iter().enumerate() {
        let step = parse_step_value(idx, val.clone())
            .map_err(|err| format!("variant V{}: {err}", idx + 1))?;
        if let ChainStep::Ai(ai_step) = &step {
            validate_ai_step_with_cli(idx, ai_step, mask_available)
                .map_err(|err| format!("variant V{}: {err}", idx + 1))?;
        }
        parsed_steps.push(step);
    }

    // Validate crop upfront against base surface.
    let base_crop_surface = match crop {
        Some(rect) => Some(apply_crop(&base_surface, rect)?),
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
        let variant_mask_used = mask_available && !step_ignores_mask(&step);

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
                    mask_used: variant_mask_used,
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

    let mask_used = mask_available && rendered.iter().any(|rv| !step_ignores_mask(&rv.step));
    let total_millis = (started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let payload = json!({
        "session_id": session_id,
        "sheet_width": sheet.width(),
        "sheet_height": sheet.height(),
        "crop": crop,
        "include_original": include_original,
        "mask_used": mask_used,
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
    let grid_overlay = parse_grid_overlay(args);

    if variant_id.is_some() && raw_step.is_some() {
        return Err("provide either `variant_id` or `step`, not both".to_owned());
    }
    if variant_id.is_none() && raw_step.is_none() {
        return Err(
            "must provide either `variant_id` (from last sweep_effect) or `step`".to_owned(),
        );
    }

    let (committed_surface, committed_step, backend, millis, cached, mask_used) = if let Some(vid) =
        variant_id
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
            found.mask_used && !step_ignores_mask(&found.step),
        )
    } else {
        let mask_path = args
            .get("mask_path")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let ignore_mask = args
            .get("ignore_mask")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let ai_timeout_secs = args.get("ai_timeout_secs").and_then(Value::as_u64);
        let step = parse_step_value(0, raw_step.unwrap().clone()).map_err(|err| err.to_string())?;
        let (base, device, session_mask) = {
            let session = store.get(session_id)?;
            (
                session.current_surface().clone(),
                session.device,
                session.active_mask.clone(),
            )
        };
        let mask_selection = match &mask_path {
            Some(path) => {
                let (sel, _) =
                    load_mask(path, base.width(), base.height()).map_err(|err| err.to_string())?;
                Some(sel)
            }
            None if !ignore_mask => {
                session_mask.filter(|m| m.width() == base.width() && m.height() == base.height())
            }
            None => None,
        };
        let mask_used = mask_selection.is_some() && !step_ignores_mask(&step);
        if let ChainStep::Ai(ai_step) = &step {
            validate_ai_step_with_cli(0, ai_step, mask_used).map_err(|err| err.to_string())?;
        }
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
            mask_used,
        )
    };

    let (metrics, applied_steps, has_mask, preview_b64) = {
        let session = store.get_mut(session_id)?;
        let prev = session.current_surface().clone();
        session.push_step(committed_surface, committed_step.clone());
        let curr = session.current_surface();
        let metrics = compute_metrics(curr, Some(&prev));
        let preview = prepare_preview_surface_with_grid(
            curr,
            preview_max_dim,
            CheckerboardMode::Auto,
            grid_overlay,
        );
        let b64 = encode_surface_png_base64(&preview)?;
        (
            metrics,
            session.checkpoints.len(),
            session.active_mask().is_some(),
            b64,
        )
    };

    let payload = json!({
        "session_id": session_id,
        "applied_step": step_to_json(&committed_step),
        "applied_steps": applied_steps,
        "backend": backend,
        "cached": cached,
        "mask_used": mask_used,
        "has_mask": has_mask,
        "millis": (millis * 100.0).round() / 100.0,
        "metrics": metrics,
        "grid_overlay": grid_overlay,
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
    let grid_overlay = parse_grid_overlay(args);

    let session = store.get_mut(session_id)?;
    let undone = if reset {
        let had = !session.checkpoints.is_empty() || session.active_mask.is_some();
        session.reset();
        had
    } else {
        session.undo()
    };

    let curr = session.current_surface();
    let metrics = compute_metrics(curr, Some(&session.original));
    let preview = prepare_preview_surface_with_grid(
        curr,
        preview_max_dim,
        CheckerboardMode::Auto,
        grid_overlay,
    );
    let b64 = encode_surface_png_base64(&preview)?;

    let payload = json!({
        "session_id": session_id,
        "reset": reset,
        "undone": undone,
        "applied_steps": session.checkpoints.len(),
        "has_mask": session.active_mask.is_some(),
        "metrics": metrics,
        "grid_overlay": grid_overlay,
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
    let grid_overlay = parse_grid_overlay(args);

    let session = store.get(session_id)?;
    let before_full = if against == "previous" {
        session.previous_surface()
    } else {
        &session.original
    };
    let after_full = session.current_surface();

    let (before_view, after_view, before_origin, after_origin) = match crop {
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
            (b, a, (rect.x, rect.y), (scaled.x, scaled.y))
        }
        None => (before_full.clone(), after_full.clone(), (0, 0), (0, 0)),
    };

    let compared = compose_before_after_with_grid_origin(
        &before_view,
        &after_view,
        mode,
        max_dim,
        checkerboard,
        grid_overlay,
        before_origin,
        after_origin,
    );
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
        "grid_overlay": grid_overlay,
        "applied_steps": session.checkpoints.len(),
        "before_metrics": before_metrics,
        "after_metrics": after_metrics,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_set_mask(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let mode = require_string(args, "mode")?.trim().to_ascii_lowercase();
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;
    let grid_overlay = parse_grid_overlay(args);
    let invert = args.get("invert").and_then(Value::as_bool).unwrap_or(false);
    let feather = args.get("feather").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let softness = args.get("softness").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let combine = parse_selection_combine_mode(args)?;

    let session = store.get_mut(session_id)?;
    let surf = session.current_surface().clone();
    let (w, h) = (surf.width(), surf.height());

    let (new_mask, apply_combine) = match mode.as_str() {
        "rect" => {
            let x = require_i32(args, "x")?;
            let y = require_i32(args, "y")?;
            let width = require_u32(args, "width")?;
            let height = require_u32(args, "height")?;
            (
                Some(mask_rect(w, h, x, y, width, height, feather, invert)?),
                true,
            )
        }
        "ellipse" => {
            let cx = require_f32(args, "cx")?;
            let cy = require_f32(args, "cy")?;
            let rx = require_f32(args, "rx")?;
            let ry = require_f32(args, "ry")?;
            (
                Some(mask_ellipse(w, h, cx, cy, rx, ry, feather, invert)?),
                true,
            )
        }
        "polygon" => {
            let points = parse_points_array(args, "points", 3)?;
            (Some(mask_polygon(w, h, &points, feather, invert)?), true)
        }
        "magic_wand" => {
            let x = require_u32(args, "x")?;
            let y = require_u32(args, "y")?;
            let tolerance = match args.get("tolerance").filter(|v| !v.is_null()) {
                None => 24u8,
                Some(v) => v
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| {
                        "magic_wand `tolerance` must be an integer in 0..=255".to_owned()
                    })?,
            };
            let contiguous = args
                .get("contiguous")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            (
                Some(mask_magic_wand(
                    &surf, x, y, tolerance, contiguous, feather, invert,
                )?),
                true,
            )
        }
        "segment" | "smart_select" => {
            let prompts = parse_sam_prompt_points_and_box(args)?;
            let mask_index = parse_optional_mask_index(args)?;
            let root = ai_store_root();
            let (program, encoder, decoder) = resolve_sam_triple(&root)
                .map_err(|e| format!("failed to inspect installed AI models: {e}"))?
                .ok_or_else(|| {
                    "MobileSAM is not installed (requires ai-sidecar, mobilesam-encoder, and mobilesam-decoder). Install them in AI Models or use `magic_wand`."
                        .to_owned()
                })?;
            let program_str = program.display().to_string();
            let encoder_str = encoder.display().to_string();
            let points_str = format_sam_prompt_points(&prompts);
            let mut job = SidecarJob::new(
                &program_str,
                "segment",
                &encoder_str,
                "auto",
                &surf,
                Duration::from_secs(120),
            );
            job.decoder = Some(&decoder);
            job.points = Some(&points_str);
            job.mask_index = mask_index;
            let mask_surface = run_sidecar_job(&job)?;
            (Some(finalize_ai_mask(&mask_surface, feather, invert)?), true)
        }
        "select_subject" => {
            let root = ai_store_root();
            let (_model_id, program, model_path) =
                resolve_installed_models_for_task(&root, AiTask::Matte)
                    .map_err(|e| format!("failed to inspect installed AI models: {e}"))?
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        "No Matte model is installed for select_subject (install u2net-ncnn, birefnet-lite, isnet-anime, or u2net in AI Models)."
                            .to_owned()
                    })?;
            let program_str = program.display().to_string();
            let model_str = model_path.display().to_string();
            let job = SidecarJob::new(
                &program_str,
                "matte",
                &model_str,
                "auto",
                &surf,
                Duration::from_secs(120),
            );
            let mask_surface = run_sidecar_job(&job)?;
            (Some(finalize_ai_mask(&mask_surface, feather, invert)?), true)
        }
        "linear_gradient" => {
            let x0 = require_f32(args, "x0")?;
            let y0 = require_f32(args, "y0")?;
            let x1 = require_f32(args, "x1")?;
            let y1 = require_f32(args, "y1")?;
            (
                Some(mask_linear_gradient(w, h, x0, y0, x1, y1, invert)?),
                true,
            )
        }
        "radial_gradient" => {
            let cx = require_f32(args, "cx")?;
            let cy = require_f32(args, "cy")?;
            let inner_radius = require_f32(args, "inner_radius")?;
            let outer_radius = require_f32(args, "outer_radius")?;
            (
                Some(mask_radial_gradient(
                    w,
                    h,
                    cx,
                    cy,
                    inner_radius,
                    outer_radius,
                    invert,
                )?),
                true,
            )
        }
        "luma_range" => {
            let min = require_f32(args, "min")?;
            let max = require_f32(args, "max")?;
            (
                Some(mask_luma_range(&surf, min, max, softness, invert)?),
                true,
            )
        }
        "color_range" => {
            let r = require_u8(args, "r")?;
            let g = require_u8(args, "g")?;
            let b = require_u8(args, "b")?;
            let tolerance = require_f32(args, "tolerance")?;
            (
                Some(mask_color_range(
                    &surf, r, g, b, tolerance, softness, invert,
                )?),
                true,
            )
        }
        "from_alpha" => (Some(mask_from_alpha(&surf, feather, invert)?), true),
        "from_file" => {
            let path = require_string(args, "path")?;
            (
                Some(mask_from_file(std::path::Path::new(path), w, h, invert)?),
                true,
            )
        }
        "invert" => {
            let current = session
                .active_mask
                .as_ref()
                .ok_or_else(|| "cannot invert mask: no active mask is set".to_owned())?;
            (Some(current.inverted()), false)
        }
        "feather" => {
            let radius = require_f32(args, "radius")?;
            if !radius.is_finite() || radius < 0.0 {
                return Err(format!("feather `radius` must be >= 0.0 (got {radius})"));
            }
            let current = session
                .active_mask
                .as_ref()
                .ok_or_else(|| "cannot feather mask: no active mask is set".to_owned())?;
            (Some(current.feather(radius)), false)
        }
        "grow" => {
            let radius = args
                .get("radius")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| "grow `radius` must be a non-negative integer".to_owned())
                })
                .transpose()?
                .unwrap_or(2);
            let current = session
                .active_mask
                .as_ref()
                .ok_or_else(|| "cannot grow mask: no active mask is set".to_owned())?;
            (Some(current.grow(radius)), false)
        }
        "shrink" => {
            let radius = args
                .get("radius")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| "shrink `radius` must be a non-negative integer".to_owned())
                })
                .transpose()?
                .unwrap_or(2);
            let current = session
                .active_mask
                .as_ref()
                .ok_or_else(|| "cannot shrink mask: no active mask is set".to_owned())?;
            (Some(current.shrink(radius)), false)
        }
        "border" => {
            let width = args
                .get("width")
                .or_else(|| args.get("radius"))
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            "border `width` (or `radius`) must be a non-negative integer".to_owned()
                        })
                })
                .transpose()?
                .unwrap_or(4);
            let current = session
                .active_mask
                .as_ref()
                .ok_or_else(|| "cannot border mask: no active mask is set".to_owned())?;
            (Some(current.border(width)), false)
        }
        "smooth" => {
            let radius = args
                .get("radius")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| "smooth `radius` must be a non-negative integer".to_owned())
                })
                .transpose()?
                .unwrap_or(2);
            let current = session
                .active_mask
                .as_ref()
                .ok_or_else(|| "cannot smooth mask: no active mask is set".to_owned())?;
            (Some(current.smooth(radius)), false)
        }
        "clear" => (None, false),
        other => {
            return Err(format!(
                "invalid set_mask `mode` `{other}` (expected rect, ellipse, polygon, magic_wand, segment, smart_select, select_subject, linear_gradient, radial_gradient, luma_range, color_range, from_alpha, from_file, invert, feather, grow, shrink, border, smooth, or clear)"
            ));
        }
    };

    session.active_mask = match new_mask {
        Some(mask) if apply_combine => combine_optional_mask(session.active_mask.as_ref(), mask, combine),
        other => other,
    };
    let stats = compute_mask_stats(session.active_mask.as_ref(), w, h);
    let preview = render_mask_preview(
        &surf,
        session.active_mask.as_ref(),
        preview_max_dim,
        grid_overlay,
    );
    let png_b64 = encode_surface_png_base64(&preview)?;

    let payload = json!({
        "session_id": session_id,
        "mode": mode,
        "has_mask": stats.has_mask,
        "masked_pct": stats.masked_pct,
        "unmasked_pct": stats.unmasked_pct,
        "width": stats.width,
        "height": stats.height,
        "grid_overlay": grid_overlay,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_selection_edit(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let op = require_string(args, "op")?.trim().to_ascii_lowercase();
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;
    let grid_overlay = parse_grid_overlay(args);

    let (base, mask) = {
        let session = store.get(session_id)?;
        let surf = session.current_surface().clone();
        let mask = session
            .active_mask
            .clone()
            .filter(|m| m.width() == surf.width() && m.height() == surf.height())
            .ok_or_else(|| {
                "selection_edit requires an active mask; call set_mask first (e.g. rect, ellipse, polygon, magic_wand, luma_range, color_range, or from_alpha)".to_owned()
            })?;
        (surf, mask)
    };

    let mut next_mask_override: Option<Option<vpaint_core::Selection>> = None;
    let mut extra_fields = serde_json::Map::new();

    let (edited, description) = match op.as_str() {
        "extract_cutout" => {
            let trim_transparent = args
                .get("trim_transparent")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let padding = args
                .get("padding")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(1024) as u32;
            let (out, crop_box, mask_invalidated) =
                extract_cutout(&base, &mask, trim_transparent, padding)?;
            if mask_invalidated {
                next_mask_override = Some(None);
            }
            extra_fields.insert("trimmed".to_owned(), json!(trim_transparent));
            extra_fields.insert("padding".to_owned(), json!(padding));
            if let Some(crop) = crop_box {
                extra_fields.insert("crop_box".to_owned(), json!(crop));
            }
            let desc = if trim_transparent {
                format!(
                    "selection_edit:extract_cutout trimmed {}x{}",
                    out.width(),
                    out.height()
                )
            } else {
                "selection_edit:extract_cutout".to_owned()
            };
            (out, desc)
        }
        "clear_masked" => (
            clear_masked(&base, &mask),
            "selection_edit:clear_masked".to_owned(),
        ),
        "fill_masked" => {
            let color = parse_optional_rgba(args, "color")?;
            let content_aware = args
                .get("content_aware")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if color.is_some() && content_aware {
                return Err(
                    "fill_masked accepts either `color` or `content_aware: true`, not both"
                        .to_owned(),
                );
            }
            if content_aware {
                let sample_radius = args
                    .get("sample_radius")
                    .and_then(Value::as_u64)
                    .unwrap_or(32)
                    .clamp(1, 256) as u32;
                let patch_size = args
                    .get("patch_size")
                    .and_then(Value::as_u64)
                    .unwrap_or(2)
                    .clamp(1, 32) as u32;
                let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(0);
                extra_fields.insert("content_aware".to_owned(), json!(true));
                (
                    fill_masked_content_aware(&base, &mask, sample_radius, patch_size, seed),
                    "selection_edit:fill_masked content_aware".to_owned(),
                )
            } else if let Some(c) = color {
                extra_fields.insert("color".to_owned(), json!([c.r, c.g, c.b, c.a]));
                (
                    fill_masked_color(&base, &mask, c),
                    format!(
                        "selection_edit:fill_masked rgba({},{},{},{})",
                        c.r, c.g, c.b, c.a
                    ),
                )
            } else {
                return Err(
                    "fill_masked requires either `color: [r, g, b, a]` or `content_aware: true`"
                        .to_owned(),
                );
            }
        }
        "move_selection" => {
            let dx = require_i32(args, "dx")?;
            let dy = require_i32(args, "dy")?;
            let keep_original = args
                .get("keep_original")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let fill_hole_str = args
                .get("fill_hole")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_else(|| "transparent".to_owned());
            let fill_hole = match fill_hole_str.as_str() {
                "transparent" => HoleFillMode::Transparent,
                "content_aware" => HoleFillMode::ContentAware,
                "color" => {
                    let hc = parse_optional_rgba(args, "hole_color")?.ok_or_else(|| {
                        "move_selection with `fill_hole: \"color\"` requires `hole_color: [r, g, b, a]`".to_owned()
                    })?;
                    HoleFillMode::Color(hc)
                }
                other => {
                    return Err(format!(
                        "invalid move_selection `fill_hole` `{other}` (expected \"transparent\", \"content_aware\", or \"color\")"
                    ));
                }
            };
            let (out, shifted_mask) =
                move_selection(&base, &mask, dx, dy, fill_hole, keep_original);
            next_mask_override = Some(Some(shifted_mask));
            extra_fields.insert("dx".to_owned(), json!(dx));
            extra_fields.insert("dy".to_owned(), json!(dy));
            extra_fields.insert("fill_hole".to_owned(), json!(fill_hole_str));
            extra_fields.insert("keep_original".to_owned(), json!(keep_original));
            let desc = format!("selection_edit:move_selection dx={dx} dy={dy}");
            (out, desc)
        }
        other => {
            return Err(format!(
                "invalid selection_edit `op` `{other}` (expected extract_cutout, clear_masked, fill_masked, or move_selection)"
            ));
        }
    };

    let session = store.get_mut(session_id)?;
    let had_mask = session.active_mask.is_some();
    session.push_op(edited, description.clone());
    if let Some(new_mask) = next_mask_override {
        session.active_mask = new_mask;
    }
    let mask_cleared = had_mask && session.active_mask.is_none();
    let curr = session.current_surface();
    let metrics = compute_metrics(curr, Some(&base));
    let preview = prepare_preview_surface_with_grid(
        curr,
        preview_max_dim,
        CheckerboardMode::Auto,
        grid_overlay,
    );
    let png_b64 = encode_surface_png_base64(&preview)?;

    let mut payload = json!({
        "session_id": session_id,
        "op": op,
        "description": description,
        "width": curr.width(),
        "height": curr.height(),
        "applied_steps": session.checkpoints.len(),
        "has_mask": session.active_mask.is_some(),
        "mask_cleared": mask_cleared,
        "metrics": metrics,
        "grid_overlay": grid_overlay,
    });
    if let Some(obj) = payload.as_object_mut() {
        for (k, v) in extra_fields {
            obj.insert(k, v);
        }
    }
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_draw(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let raw_ops = args
        .get("ops")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing required array parameter `ops`".to_owned())?;
    let ignore_mask = args
        .get("ignore_mask")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;
    let grid_overlay = parse_grid_overlay(args);

    let (base, effective_mask) = {
        let session = store.get(session_id)?;
        let surf = session.current_surface().clone();
        let mask = if ignore_mask {
            None
        } else {
            session
                .active_mask
                .clone()
                .filter(|m| m.width() == surf.width() && m.height() == surf.height())
        };
        (surf, mask)
    };
    let mask_used = effective_mask.is_some();

    let (drawn, op_names) = execute_draw_batch(&base, raw_ops, effective_mask.as_ref())?;
    let description = if op_names.len() == 1 {
        format!("draw:{}", op_names[0])
    } else {
        format!("draw:{} ops", op_names.len())
    };

    let session = store.get_mut(session_id)?;
    session.push_op(drawn, description.clone());
    let curr = session.current_surface();
    let metrics = compute_metrics(curr, Some(&base));
    let preview = prepare_preview_surface_with_grid(
        curr,
        preview_max_dim,
        CheckerboardMode::Auto,
        grid_overlay,
    );
    let png_b64 = encode_surface_png_base64(&preview)?;

    let payload = json!({
        "session_id": session_id,
        "ops_applied": op_names.len(),
        "ops": op_names,
        "description": description,
        "mask_used": mask_used,
        "width": curr.width(),
        "height": curr.height(),
        "applied_steps": session.checkpoints.len(),
        "metrics": metrics,
        "grid_overlay": grid_overlay,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_transform(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let op = require_string(args, "op")?.trim().to_ascii_lowercase();
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;
    let grid_overlay = parse_grid_overlay(args);

    let base = store.get(session_id)?.current_surface().clone();
    let (transformed, description) = match op.as_str() {
        "resize" => {
            let width = args
                .get("width")
                .and_then(Value::as_u64)
                .map(|v| u32::try_from(v).map_err(|_| "`width` out of u32 range".to_owned()))
                .transpose()?;
            let height = args
                .get("height")
                .and_then(Value::as_u64)
                .map(|v| u32::try_from(v).map_err(|_| "`height` out of u32 range".to_owned()))
                .transpose()?;
            let out = resize_lanczos3(&base, width, height)?;
            let desc = format!("transform:resize {}x{}", out.width(), out.height());
            (out, desc)
        }
        "crop" => {
            let x = require_u32(args, "x")?;
            let y = require_u32(args, "y")?;
            let width = require_u32(args, "width")?;
            let height = require_u32(args, "height")?;
            let out = crop_surface(&base, x, y, width, height)?;
            let desc = format!("transform:crop {x},{y} {width}x{height}");
            (out, desc)
        }
        "rotate" => {
            let degrees = require_i32(args, "degrees")?;
            let out = rotate_surface(&base, degrees)?;
            let desc = format!("transform:rotate {degrees}");
            (out, desc)
        }
        "flip" => {
            let axis = require_string(args, "axis")?;
            let out = flip_surface(&base, axis)?;
            let desc = format!("transform:flip {axis}");
            (out, desc)
        }
        "pad" => {
            let top = args.get("top").and_then(Value::as_u64).unwrap_or(0) as u32;
            let right = args.get("right").and_then(Value::as_u64).unwrap_or(0) as u32;
            let bottom = args.get("bottom").and_then(Value::as_u64).unwrap_or(0) as u32;
            let left = args.get("left").and_then(Value::as_u64).unwrap_or(0) as u32;
            let color = parse_optional_rgba(args, "color")?.unwrap_or(Rgba8::TRANSPARENT);
            let out = pad_surface(&base, top, right, bottom, left, color)?;
            let desc = format!("transform:pad {top},{right},{bottom},{left}");
            (out, desc)
        }
        other => {
            return Err(format!(
                "invalid transform `op` `{other}` (expected resize, crop, rotate, flip, or pad)"
            ));
        }
    };

    let session = store.get_mut(session_id)?;
    let had_mask = session.active_mask.is_some();
    session.push_op(transformed, description.clone());
    if matches!(op.as_str(), "flip" | "rotate") {
        session.clear_mask();
    }
    let mask_cleared = had_mask && session.active_mask.is_none();
    let curr = session.current_surface();
    let metrics = compute_metrics(curr, Some(&base));
    let preview = prepare_preview_surface_with_grid(
        curr,
        preview_max_dim,
        CheckerboardMode::Auto,
        grid_overlay,
    );
    let png_b64 = encode_surface_png_base64(&preview)?;

    let payload = json!({
        "session_id": session_id,
        "op": op,
        "description": description,
        "width": curr.width(),
        "height": curr.height(),
        "applied_steps": session.checkpoints.len(),
        "mask_cleared": mask_cleared,
        "metrics": metrics,
        "grid_overlay": grid_overlay,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_composite(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let placement = match args.get("placement").and_then(Value::as_str) {
        None => CompositePlacement::Over,
        Some(s) => CompositePlacement::parse(s)?,
    };
    let overlay_path = args
        .get("overlay_path")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let color = parse_optional_rgba(args, "color")?;

    if overlay_path.is_some() && color.is_some() {
        return Err("provide either `overlay_path` or `color`, not both".to_owned());
    }
    if overlay_path.is_none() && color.is_none() {
        return Err("composite requires either `overlay_path` or `color`".to_owned());
    }

    let x = args.get("x").and_then(Value::as_i64).unwrap_or(0) as i32;
    let y = args.get("y").and_then(Value::as_i64).unwrap_or(0) as i32;
    let target_w = args
        .get("width")
        .and_then(Value::as_u64)
        .map(|v| u32::try_from(v).map_err(|_| "`width` out of u32 range".to_owned()))
        .transpose()?;
    let target_h = args
        .get("height")
        .and_then(Value::as_u64)
        .map(|v| u32::try_from(v).map_err(|_| "`height` out of u32 range".to_owned()))
        .transpose()?;
    let opacity = args.get("opacity").and_then(Value::as_f64).unwrap_or(1.0) as f32;
    let blend_mode = match args.get("blend_mode").and_then(Value::as_str) {
        None => BlendMode::Normal,
        Some(s) => parse_blend_mode(s)?,
    };
    let preview_max_dim = args
        .get("preview_max_dim")
        .and_then(Value::as_u64)
        .unwrap_or(512) as u32;
    let grid_overlay = parse_grid_overlay(args);

    let base = store.get(session_id)?.current_surface().clone();
    let (overlay, source_desc) = if let Some(path) = overlay_path {
        let loaded = load_flat_image(&path)?;
        let sized = if target_w.is_some() || target_h.is_some() {
            resize_lanczos3(&loaded, target_w, target_h)?
        } else {
            loaded
        };
        (sized, format!("file:{}", path.display()))
    } else {
        let fill = color.unwrap();
        let w = target_w.unwrap_or(base.width());
        let h = target_h.unwrap_or(base.height());
        if w == 0 || h == 0 {
            return Err("composite solid fill `width` and `height` must be > 0".to_owned());
        }
        if w > MAX_COMPOSITE_DIMENSION || h > MAX_COMPOSITE_DIMENSION {
            return Err(format!(
                "composite solid fill dimensions ({w}x{h}) exceed maximum allowed dimension ({MAX_COMPOSITE_DIMENSION})"
            ));
        }
        let bytes = u64::from(w) * u64::from(h) * 4;
        if bytes > MAX_COMPOSITE_BYTES {
            return Err(format!(
                "composite solid fill ({w}x{h}, {bytes} bytes) exceeds maximum decoded image size ({MAX_COMPOSITE_BYTES} bytes)"
            ));
        }
        (
            Surface::new(w, h, fill),
            format!("rgba({},{},{},{})", fill.r, fill.g, fill.b, fill.a),
        )
    };

    let composited = composite_surfaces(&base, &overlay, placement, x, y, blend_mode, opacity)?;
    let description = format!("composite:{} {}", placement.as_str(), source_desc);

    let session = store.get_mut(session_id)?;
    session.push_op(composited, description.clone());
    let curr = session.current_surface();
    let metrics = compute_metrics(curr, Some(&base));
    let preview = prepare_preview_surface_with_grid(
        curr,
        preview_max_dim,
        CheckerboardMode::Auto,
        grid_overlay,
    );
    let png_b64 = encode_surface_png_base64(&preview)?;

    let payload = json!({
        "session_id": session_id,
        "placement": placement.as_str(),
        "description": description,
        "width": curr.width(),
        "height": curr.height(),
        "applied_steps": session.checkpoints.len(),
        "metrics": metrics,
        "grid_overlay": grid_overlay,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_sample_colors(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let session_id = require_string(args, "session_id")?;
    let palette_size = args
        .get("palette_size")
        .and_then(Value::as_u64)
        .unwrap_or(6)
        .clamp(1, 16) as usize;
    let include_histogram = args
        .get("include_histogram")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let mut points: Vec<SamplePointRequest> = Vec::new();
    if let Some(raw_points) = args.get("points").filter(|v| !v.is_null()) {
        let arr = raw_points
            .as_array()
            .ok_or_else(|| "`points` must be an array of {x, y, radius?} objects".to_owned())?;
        for (i, item) in arr.iter().enumerate() {
            let x = item
                .get("x")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| format!("points[{i}] missing non-negative integer `x`"))?;
            let y = item
                .get("y")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| format!("points[{i}] missing non-negative integer `y`"))?;
            let radius = item
                .get("radius")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(64) as u32;
            points.push(SamplePointRequest { x, y, radius });
        }
    }

    let session = store.get(session_id)?;
    let report = sample_surface_colors(
        session.current_surface(),
        palette_size,
        &points,
        include_histogram,
    )?;

    let mut payload = serde_json::to_value(&report)
        .map_err(|err| format!("failed to serialize color report: {err}"))?;
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("session_id".to_owned(), json!(session_id));
    }
    Ok(ToolResult::ok_json(&payload))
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

    if !overwrite {
        if let Some(src) = &session.source_path
            && same_file(src, &output_path)
        {
            return Err(format!(
                "refusing to overwrite original input `{}` without `overwrite: true`",
                output_path.display()
            ));
        }
        if output_path.symlink_metadata().is_ok() {
            return Err(format!(
                "refusing to overwrite existing file `{}` without `overwrite: true`",
                output_path.display()
            ));
        }
        if let Some(rpath) = &recipe_path
            && rpath.symlink_metadata().is_ok()
        {
            return Err(format!(
                "refusing to overwrite existing recipe `{}` without `overwrite: true`",
                rpath.display()
            ));
        }
    }

    let current = session.current_surface().clone();
    let doc_name = output_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "vpaint-mcp".to_owned());
    let doc = Document::from_surface(current, doc_name);
    write_atomic_image(&doc, &output_path).map_err(|err| err.to_string())?;

    let mut written_recipe: Option<String> = None;
    let non_recipe_ops: Vec<String> = session
        .non_recipe_ops()
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
    if let Some(rpath) = recipe_path {
        if session.applied_steps().is_empty() {
            return Err(
                "cannot write recipe_path when 0 effect steps have been applied (vpaint --headless requires at least 1 effect)"
                    .to_owned(),
            );
        }
        let recipe = session.to_recipe_json();
        write_atomic_json(&rpath, &recipe)?;
        written_recipe = Some(rpath.display().to_string());
    }

    let elapsed_ms = (started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let mut payload = json!({
        "session_id": session_id,
        "output_path": output_path.display().to_string(),
        "recipe_path": written_recipe,
        "width": doc.width(),
        "height": doc.height(),
        "applied_steps": session.checkpoints.len(),
        "recipe_steps": session.applied_steps().len(),
        "millis": elapsed_ms,
    });
    if !non_recipe_ops.is_empty() {
        payload["non_recipe_ops"] = json!(non_recipe_ops);
        if written_recipe.is_some() {
            payload["recipe_note"] = json!(
                "Session includes non-recipe geometry/composite ops (baked into output_path, not represented in vpaint --headless recipe JSON)."
            );
        }
    }
    Ok(ToolResult::ok_json(&payload))
}

fn handle_preview_gallery(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let started = Instant::now();
    let category = args
        .get("category")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            format!(
                "missing required string `category`; valid categories are: {}",
                crate::gallery::GALLERY_CATEGORIES.join(", ")
            )
        })?;
    let presets = crate::gallery::category_presets(category)?;
    let include_original = args
        .get("include_original")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let tile_size = args
        .get("tile_size")
        .and_then(Value::as_u64)
        .map(|v| (v as u32).clamp(128, 512))
        .unwrap_or(256);
    let columns = args
        .get("columns")
        .and_then(Value::as_u64)
        .map(|v| (v as u32).clamp(1, 6));
    let checkerboard = parse_checkerboard(args)?;
    let crop = parse_crop(args)?;
    let ignore_mask = args
        .get("ignore_mask")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let session_id = args
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (base_surface, device, mask_selection, source_kind) = if let Some(sid) = session_id {
        let session = store.get(sid)?;
        let mask = if ignore_mask {
            None
        } else {
            session.active_mask.clone()
        };
        (
            session.current_surface().clone(),
            session.device,
            mask,
            "session",
        )
    } else {
        let device = parse_device(args)?;
        (
            crate::gallery::synthetic_reference_surface(256, 256),
            device,
            None,
            "synthetic_reference",
        )
    };
    let mask_used = mask_selection.is_some();

    let base_crop_surface = match crop {
        Some(rect) => Some(apply_crop(&base_surface, rect)?),
        None => None,
    };

    struct RenderedGalleryItem {
        variant_id: String,
        label: String,
        step: ChainStep,
        tile_surface: Option<Surface>,
        metrics: Option<crate::metrics::ImageMetrics>,
        backend: Option<String>,
        millis: f64,
        error: Option<String>,
    }

    let cache_sweep = session_id.is_some() && presets.len() <= MAX_GALLERY_CACHED_VARIANTS;
    let mut rendered = Vec::with_capacity(presets.len());
    let mut cached_sweep = if cache_sweep {
        Vec::with_capacity(presets.len())
    } else {
        Vec::new()
    };

    for (idx, (label, spec)) in presets.into_iter().enumerate() {
        let variant_id = format!("V{}", idx + 1);
        let step = ChainStep::Classical(spec);
        let step_started = Instant::now();
        match store.run_step(
            device,
            &base_surface,
            &step,
            mask_selection.as_ref(),
            Some(vpaint_headless::DEFAULT_AI_TIMEOUT_SECS),
        ) {
            Ok((out_surface, record)) => {
                let metrics = Some(compute_metrics(&out_surface, Some(&base_surface)));
                let cropped = match crop {
                    Some(rect) => {
                        apply_crop(&out_surface, rect).unwrap_or_else(|_| out_surface.clone())
                    }
                    None => out_surface.clone(),
                };
                let tile_surface = Some(fit_within(&cropped, tile_size, tile_size));
                if cache_sweep {
                    cached_sweep.push(SweepVariant {
                        variant_id: variant_id.clone(),
                        step: step.clone(),
                        surface: out_surface,
                        mask_used,
                    });
                }
                rendered.push(RenderedGalleryItem {
                    variant_id,
                    label,
                    step,
                    tile_surface,
                    metrics,
                    backend: Some(record.backend.as_str().to_owned()),
                    millis: record.millis,
                    error: None,
                });
            }
            Err(err) => {
                rendered.push(RenderedGalleryItem {
                    variant_id,
                    label,
                    step,
                    tile_surface: None,
                    metrics: None,
                    backend: None,
                    millis: step_started.elapsed().as_secs_f64() * 1000.0,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    if cache_sweep
        && let Some(sid) = session_id
        && let Ok(session) = store.get_mut(sid)
    {
        session.last_sweep = cached_sweep;
    }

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

    let variant_reports: Vec<Value> = rendered
        .iter()
        .map(|rv| {
            let mut obj = json!({
                "variant_id": rv.variant_id,
                "label": rv.label,
                "step": step_to_json(&rv.step),
                "millis": (rv.millis * 100.0).round() / 100.0,
            });
            if let Some(backend) = &rv.backend {
                obj["backend"] = json!(backend);
            }
            if let Some(m) = &rv.metrics {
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
        "category": category,
        "categories": crate::gallery::GALLERY_CATEGORIES,
        "source": source_kind,
        "session_id": session_id,
        "mask_used": mask_used,
        "cached_for_apply_step": cache_sweep,
        "contact_sheet_width": sheet.width(),
        "contact_sheet_height": sheet.height(),
        "variants": variant_reports,
        "total_millis": total_millis,
    });
    Ok(ToolResult::ok_image_and_json(png_b64, &payload))
}

fn handle_list_workflows(args: &Value) -> Result<ToolResult, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let dir = default_workflows_dir();
    let mut workflows = match &dir {
        Some(d) => list_workflows(d),
        None => Vec::new(),
    };
    if let Some(q) = &query {
        workflows.retain(|wf| {
            wf.id.to_ascii_lowercase().contains(q.as_str())
                || wf.name.to_ascii_lowercase().contains(q.as_str())
                || wf.description.to_ascii_lowercase().contains(q.as_str())
                || wf
                    .folder
                    .as_deref()
                    .is_some_and(|f| f.to_ascii_lowercase().contains(q.as_str()))
        });
    }

    let items: Vec<Value> = workflows
        .into_iter()
        .map(|wf| {
            json!({
                "id": wf.id,
                "name": wf.name,
                "description": wf.description,
                "folder": wf.folder,
                "step_count": wf.effects.len(),
                "effects": wf.effects,
            })
        })
        .collect();

    Ok(ToolResult::ok_json(&json!({
        "workflows_dir": dir.as_ref().map(|d| d.display().to_string()),
        "count": items.len(),
        "workflows": items,
    })))
}

fn handle_batch_apply(store: &mut SessionStore, args: &Value) -> Result<ToolResult, String> {
    let started = Instant::now();
    let output_dir = PathBuf::from(require_string(args, "output_dir")?);
    let device = parse_device(args)?;
    let ai_timeout_secs = args.get("ai_timeout_secs").and_then(Value::as_u64);
    let overwrite = args
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let suffix = args
        .get("suffix")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if suffix.contains('/')
        || suffix.contains('\\')
        || suffix.contains("..")
        || suffix.contains('\0')
    {
        return Err(format!(
            "invalid `suffix` `{suffix}`: must not contain `/`, `\\`, `..`, or NUL bytes"
        ));
    }
    let output_format = match args.get("output_format").and_then(Value::as_str) {
        None => None,
        Some(raw) => {
            let norm = raw.trim().trim_start_matches('.').to_ascii_lowercase();
            match norm.as_str() {
                "png" | "jpg" | "jpeg" | "webp" => Some(norm),
                other => {
                    return Err(format!(
                        "invalid `output_format` `{other}` (expected png, jpg, jpeg, or webp)"
                    ));
                }
            }
        }
    };

    // 1. Validate & resolve input source (exactly one of input_dir or inputs).
    let input_dir_arg = args.get("input_dir").and_then(Value::as_str);
    let inputs_arg = args.get("inputs");
    if input_dir_arg.is_some() == inputs_arg.is_some() {
        return Err("provide exactly one of `input_dir` or `inputs`".to_owned());
    }

    let jobs: Vec<(PathBuf, PathBuf)> = if let Some(dir_str) = input_dir_arg {
        let in_dir = PathBuf::from(dir_str);
        if !in_dir.is_dir() {
            return Err(format!(
                "`input_dir` `{}` does not exist or is not a directory",
                in_dir.display()
            ));
        }
        let recursive = args
            .get("recursive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let extensions: Vec<String> = match args.get("extensions") {
            None => vec![
                "png".to_owned(),
                "jpg".to_owned(),
                "jpeg".to_owned(),
                "webp".to_owned(),
            ],
            Some(Value::Array(arr)) => {
                let mut exts = Vec::with_capacity(arr.len());
                for item in arr {
                    let s = item
                        .as_str()
                        .ok_or_else(|| "`extensions` entries must be strings".to_owned())?;
                    let norm = s.trim().trim_start_matches('.').to_ascii_lowercase();
                    if !norm.is_empty() {
                        exts.push(norm);
                    }
                }
                if exts.is_empty() {
                    return Err("`extensions` must contain at least one extension".to_owned());
                }
                exts
            }
            Some(_) => return Err("`extensions` must be an array of strings".to_owned()),
        };

        let skip_output_dir = fs::canonicalize(&output_dir).ok();
        let mut files = Vec::new();
        collect_dir_images(
            &in_dir,
            &in_dir,
            skip_output_dir.as_deref(),
            &extensions,
            recursive,
            &mut files,
        )?;
        files.sort();
        files
            .into_iter()
            .map(|(abs_in, rel_parent)| {
                let out_parent = if rel_parent.as_os_str().is_empty() {
                    output_dir.clone()
                } else {
                    output_dir.join(rel_parent)
                };
                let out_path =
                    build_batch_output_path(&abs_in, &out_parent, suffix, output_format.as_deref());
                (abs_in, out_path)
            })
            .collect()
    } else {
        let arr = inputs_arg
            .and_then(Value::as_array)
            .ok_or_else(|| "`inputs` must be a non-empty array of file paths".to_owned())?;
        if arr.is_empty() {
            return Err("`inputs` must contain at least one file path".to_owned());
        }
        let mut pairs = Vec::with_capacity(arr.len());
        for item in arr {
            let s = item
                .as_str()
                .ok_or_else(|| "`inputs` entries must be strings".to_owned())?;
            let in_path = PathBuf::from(s);
            let out_path =
                build_batch_output_path(&in_path, &output_dir, suffix, output_format.as_deref());
            pairs.push((in_path, out_path));
        }
        pairs
    };

    // 2. Validate & resolve effect chain (exactly one of session_id, workflow, recipe_path, steps).
    let chain = resolve_batch_chain(store, args)?;
    for (idx, step) in chain.iter().enumerate() {
        if let ChainStep::Ai(ai_step) = step {
            validate_ai_step_with_cli(idx, ai_step, false).map_err(|err| err.to_string())?;
        }
    }

    // 3. Create output_dir and run each file resiliently.
    fs::create_dir_all(&output_dir).map_err(|err| {
        format!(
            "failed to create `output_dir` `{}`: {err}",
            output_dir.display()
        )
    })?;

    let mut results = Vec::with_capacity(jobs.len());
    #[cfg(target_os = "windows")]
    let mut claimed_outputs: HashSet<String> = HashSet::with_capacity(jobs.len());
    #[cfg(not(target_os = "windows"))]
    let mut claimed_outputs: HashSet<PathBuf> = HashSet::with_capacity(jobs.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    for (in_path, out_path) in jobs {
        let file_started = Instant::now();
        let outcome: Result<(u32, u32), String> = (|| {
            if let Some(parent) = out_path.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).map_err(|err| {
                    format!(
                        "failed to create output subdirectory `{}`: {err}",
                        parent.display()
                    )
                })?;
            }
            let claim_path = out_path
                .parent()
                .and_then(|p| fs::canonicalize(p).ok())
                .and_then(|cp| out_path.file_name().map(|n| cp.join(n)))
                .unwrap_or_else(|| out_path.clone());
            #[cfg(target_os = "windows")]
            let claim_key = claim_path.to_string_lossy().to_lowercase();
            #[cfg(not(target_os = "windows"))]
            let claim_key = claim_path;
            if !claimed_outputs.insert(claim_key) {
                return Err(format!(
                    "output path collision: `{}` was already claimed by an earlier input in this batch",
                    out_path.display()
                ));
            }
            if !overwrite && (same_file(&in_path, &out_path) || out_path.exists()) {
                return Err(format!(
                    "refusing to overwrite existing file `{}` (pass overwrite: true or set suffix/output_dir)",
                    out_path.display()
                ));
            }
            let mut surface = load_flat_image(&in_path)?;
            for step in &chain {
                let (next_surface, _rec) = store
                    .run_step(device, &surface, step, None, ai_timeout_secs)
                    .map_err(|err| err.to_string())?;
                surface = next_surface;
            }
            let (w, h) = (surface.width(), surface.height());
            let doc_name = out_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "batch".to_owned());
            let doc = Document::from_surface(surface, doc_name);
            write_atomic_image(&doc, &out_path).map_err(|err| err.to_string())?;
            Ok((w, h))
        })();

        let millis = (file_started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
        match outcome {
            Ok((width, height)) => {
                succeeded += 1;
                results.push(json!({
                    "input": in_path.display().to_string(),
                    "output": out_path.display().to_string(),
                    "width": width,
                    "height": height,
                    "millis": millis,
                }));
            }
            Err(err) => {
                failed += 1;
                results.push(json!({
                    "input": in_path.display().to_string(),
                    "output": out_path.display().to_string(),
                    "millis": millis,
                    "error": err,
                }));
            }
        }
    }

    let total = succeeded + failed;
    let total_millis = (started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    Ok(ToolResult::ok_json(&json!({
        "total": total,
        "succeeded": succeeded,
        "failed": failed,
        "output_dir": output_dir.display().to_string(),
        "total_millis": total_millis,
        "results": results,
    })))
}

fn collect_dir_images(
    root: &Path,
    current: &Path,
    skip_dir: Option<&Path>,
    extensions: &[String],
    recursive: bool,
    out: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), String> {
    let entries = fs::read_dir(current)
        .map_err(|err| format!("failed to read directory `{}`: {err}", current.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("error reading `{}`: {err}", current.display()))?;
        let file_type = entry
            .file_type()
            .map_err(|err| format!("error inspecting `{}`: {err}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            if recursive {
                if let Some(skip) = skip_dir
                    && let Ok(canon) = fs::canonicalize(&path)
                    && canon == skip
                {
                    continue;
                }
                collect_dir_images(root, &path, skip_dir, extensions, true, out)?;
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_lower = ext.to_ascii_lowercase();
        if extensions.iter().any(|allowed| allowed == &ext_lower) {
            let rel_parent = current
                .strip_prefix(root)
                .unwrap_or(Path::new(""))
                .to_path_buf();
            out.push((path, rel_parent));
        }
    }
    Ok(())
}

fn build_batch_output_path(
    input: &Path,
    out_parent: &Path,
    suffix: &str,
    output_format: Option<&str>,
) -> PathBuf {
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "image".to_owned());
    let ext = match output_format {
        Some(fmt) => fmt.to_owned(),
        None => input
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .unwrap_or("png")
            .to_owned(),
    };
    out_parent.join(format!("{stem}{suffix}.{ext}"))
}

fn resolve_batch_chain(store: &SessionStore, args: &Value) -> Result<Vec<ChainStep>, String> {
    let session_id = args.get("session_id").and_then(Value::as_str);
    let workflow = args.get("workflow").and_then(Value::as_str);
    let recipe_path = args.get("recipe_path").and_then(Value::as_str);
    let steps = args.get("steps");

    let count = usize::from(session_id.is_some())
        + usize::from(workflow.is_some())
        + usize::from(recipe_path.is_some())
        + usize::from(steps.is_some());
    if count != 1 {
        return Err(
            "provide exactly one of `session_id`, `workflow`, `recipe_path`, or `steps`".to_owned(),
        );
    }

    if let Some(sid) = session_id {
        let session = store.get(sid)?;
        let chain: Vec<ChainStep> = session.applied_steps().into_iter().cloned().collect();
        if chain.is_empty() {
            return Err(format!(
                "session `{sid}` has no committed effect steps to apply in batch"
            ));
        }
        return Ok(chain);
    }

    if let Some(wf_name) = workflow {
        let dir = default_workflows_dir().ok_or_else(|| {
            "cannot locate workflows directory (set VPAINT_WORKFLOWS_DIR or HOME)".to_owned()
        })?;
        let wf = load_workflow(&dir, wf_name)?;
        return validate_workflow(&wf);
    }

    if let Some(rpath) = recipe_path {
        const MAX_RECIPE_FILE_BYTES: u64 = 4 * 1024 * 1024;
        let bytes = vpaint_io::read_regular_file_capped(Path::new(rpath), MAX_RECIPE_FILE_BYTES)
            .map_err(|err| format!("failed to read recipe `{rpath}`: {err}"))?;
        let text = String::from_utf8(bytes)
            .map_err(|err| format!("recipe `{rpath}` is not valid UTF-8: {err}"))?;
        return parse_recipe(&text).map_err(|err| err.to_string());
    }

    let arr = steps
        .and_then(Value::as_array)
        .ok_or_else(|| "`steps` must be a non-empty array of effect steps".to_owned())?;
    if arr.is_empty() {
        return Err("`steps` must contain at least one effect step".to_owned());
    }
    let mut chain = Vec::with_capacity(arr.len());
    for (idx, val) in arr.iter().enumerate() {
        let step = parse_step_value(idx, val.clone()).map_err(|err| err.to_string())?;
        chain.push(step);
    }
    Ok(chain)
}
