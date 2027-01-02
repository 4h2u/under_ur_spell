//! Dedicated **Live GUI MCP** server (`vpaint --mcp-live` / `vpaint-mcp-live`)
//! and local IPC client protocol.
//!
//! Unlike the headless `vpaint --mcp` server, this server exposes 10 focused
//! `live_*` tools that forward `tools/call` requests over a local Unix domain
//! socket (Linux/macOS) or an authenticated `127.0.0.1` loopback TCP endpoint
//! (Windows) to a running 4nd3r_4r_sp3ll desktop window (when
//! `MCP → Live MCP Bridge` is enabled). All protocol traffic stays on `stdout`
//! and diagnostics on `stderr`, with zero GUI dependencies in `vpaint-mcp`.

use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::protocol::PROTOCOL_VERSION;
use crate::tools::ToolResult;

/// Environment variable overriding the Live MCP socket / endpoint file path.
pub const LIVE_SOCKET_ENV: &str = "VPAINT_LIVE_SOCKET";

/// Server name advertised in `initialize.result.serverInfo.name`.
pub const LIVE_SERVER_NAME: &str = "vpaint-mcp-live";

const SUPPORTED_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

const LIVE_IO_TIMEOUT_SECS: u64 = 60;

/// Ordered names of all 11 Live GUI MCP tools.
pub const LIVE_TOOL_NAMES: &[&str] = &[
    "live_status",
    "live_screenshot",
    "live_layers",
    "live_draw",
    "live_paste_image",
    "live_apply_effect",
    "live_sweep_preview",
    "live_selection",
    "live_selection_edit",
    "live_undo_redo",
    "live_export",
];

const LIVE_SERVER_INSTRUCTIONS: &str = "4nd3r_4r_sp3ll Live GUI MCP server. \
Connects to an open 4nd3r_4r_sp3ll window when `MCP -> Live MCP Bridge` is enabled. \
Recommended workflow: \
1) live_status to inspect document size, layers, active layer, selection, active AI Work Zone (`ai_zone`), and undo/redo counts; \
2) live_screenshot (optionally with `crop: \"ai_zone\"` or `grid_overlay: true`) to see the current canvas and pixel coordinates; \
3) live_layers to add/select/rename/reorder layers or adjust visibility, opacity, and blend mode (if `ai_zone.lock_layer` is true, stay on the active layer); \
4) live_selection to set or modify marching-ants selections live; \
5) live_draw / live_paste_image / live_selection_edit / live_apply_effect to edit the active layer with real GUI undo steps (automatically clipped to `ai_zone` when active; `live_paste_image` lets image-generation models paste PNG/JPG/WebP files or base64 images directly into `ai_zone`); \
6) live_sweep_preview to compare classical effect variants non-destructively in a contact sheet before applying; \
7) live_undo_redo to step through the editor's undo/redo history; \
8) live_export to write the current composite atomically to disk without modifying the open document.";

/// Returns the default IPC endpoint path for the Live MCP Bridge.
///
/// Precedence on Unix (domain socket):
/// 1. `VPAINT_LIVE_SOCKET` env var (if set and non-empty).
/// 2. `$XDG_RUNTIME_DIR/vpaint-mcp-live.sock` (if set and non-empty).
/// 3. `/tmp/vpaint-mcp-live-<uid>.sock`.
///
/// Precedence on Windows / non-Unix (JSON loopback endpoint descriptor):
/// 1. `VPAINT_LIVE_SOCKET` env var (if set and non-empty).
/// 2. `%LOCALAPPDATA%/vpaint/mcp-live.json` (if set and non-empty).
/// 3. `<temp_dir>/vpaint-mcp-live.json`.
#[cfg(unix)]
pub fn default_live_socket_path() -> PathBuf {
    let override_env = std::env::var_os(LIVE_SOCKET_ENV);
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    let uid = current_uid();
    default_live_socket_path_from(override_env.as_deref(), runtime_dir.as_deref(), uid)
}

#[cfg(unix)]
fn default_live_socket_path_from(
    override_env: Option<&OsStr>,
    runtime_dir: Option<&OsStr>,
    uid: Option<u32>,
) -> PathBuf {
    if let Some(custom) = override_env
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    if let Some(dir) = runtime_dir
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("vpaint-mcp-live.sock");
    }
    let suffix = uid
        .map(|u| u.to_string())
        .unwrap_or_else(|| std::process::id().to_string());
    PathBuf::from("/tmp").join(format!("vpaint-mcp-live-{suffix}.sock"))
}

/// Returns the default IPC endpoint path for the Live MCP Bridge.
///
/// Precedence on Windows / non-Unix (JSON loopback endpoint descriptor):
/// 1. `VPAINT_LIVE_SOCKET` env var (if set and non-empty).
/// 2. `%LOCALAPPDATA%/vpaint/mcp-live.json` (if set and non-empty).
/// 3. `<temp_dir>/vpaint-mcp-live.json`.
#[cfg(not(unix))]
pub fn default_live_socket_path() -> PathBuf {
    let override_env = std::env::var_os(LIVE_SOCKET_ENV);
    let local_app_data = std::env::var_os("LOCALAPPDATA");
    default_live_socket_path_from_non_unix(override_env.as_deref(), local_app_data.as_deref())
}

#[cfg(not(unix))]
fn default_live_socket_path_from_non_unix(
    override_env: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> PathBuf {
    if let Some(custom) = override_env
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    if let Some(dir) = local_app_data
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("vpaint").join("mcp-live.json");
    }
    std::env::temp_dir().join("vpaint-mcp-live.json")
}

#[cfg(unix)]
fn current_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        let rest = line.strip_prefix("Uid:")?;
        rest.split_whitespace().next()?.parse::<u32>().ok()
    })
}

/// JSON Schema definitions for all 10 Live GUI MCP tools (`tools/list`).
pub fn live_tool_definitions() -> Vec<Value> {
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
            "name": "live_status",
            "description": "Inspect the active document in the running 4nd3r_4r_sp3ll window: document name, dimensions, full layer list (index, id, name, visible, opacity, blend_mode, active), selection coverage, AI Work Zone (`ai_zone` bounds/coverage/lock_layer), and undo/redo counts.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "live_screenshot",
            "description": "Capture a PNG preview and numerical ImageMetrics of the open canvas (either the full composite or just the active layer), with optional 1:1 crop (object or \"ai_zone\" shortcut), AI Work Zone outline overlay, checkerboard mode, and original-pixel coordinate grid overlay.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "enum": ["composite", "active_layer"],
                        "default": "composite",
                        "description": "Render either the full composited canvas or only the active layer."
                    },
                    "crop": {
                        "description": "Optional 1:1 crop region as {x, y, width, height} or the string \"ai_zone\" to zoom directly into the active AI Work Zone."
                    },
                    "show_ai_zone": {
                        "type": "boolean",
                        "default": true,
                        "description": "Draw the AI Work Zone sakura border on full (non-cropped) screenshots when an AI Work Zone is active (default: true)."
                    },
                    "max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "default": 768,
                        "description": "Maximum preview side length in pixels."
                    },
                    "checkerboard": {
                        "type": "string",
                        "enum": ["auto", "always", "never"],
                        "default": "auto"
                    },
                    "grid_overlay": grid_overlay_schema
                }
            }
        }),
        json!({
            "name": "live_layers",
            "description": "Inspect or mutate layers in the active 4nd3r_4r_sp3ll document (list, select, add, duplicate, delete, rename, set_visibility, set_opacity, set_blend_mode, move). Mutating actions push a real GUI undo step.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "list",
                            "select",
                            "add",
                            "duplicate",
                            "delete",
                            "rename",
                            "set_visibility",
                            "set_opacity",
                            "set_blend_mode",
                            "move"
                        ]
                    },
                    "index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "0-based layer index (bottom to top). Defaults to the active layer where applicable."
                    },
                    "name": {
                        "type": "string",
                        "description": "Layer name for `add` or `rename`."
                    },
                    "visible": {
                        "type": "boolean",
                        "description": "Target visibility for `set_visibility`."
                    },
                    "opacity": {
                        "type": "number",
                        "minimum": 0.0,
                        "maximum": 1.0,
                        "description": "Target opacity in 0.0..=1.0 for `set_opacity`."
                    },
                    "blend_mode": {
                        "type": "string",
                        "description": "Snake-case BlendMode for `set_blend_mode` (e.g. normal, multiply, screen, overlay, darken, lighten, difference, add, soft_light, hard_light, color_burn, color_dodge, exclusion, hue, saturation, color, luminosity)."
                    },
                    "target_index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Destination 0-based layer index for `move`."
                    },
                    "fill": rgba_array_schema
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "live_draw",
            "description": "Execute an ordered batch of 1..=128 drawing operations (`brush_stroke`, `eraser_stroke`, `line`, `curve`, `rect`, `rounded_rect`, `ellipse`, `polygon`, `gradient`, `flood_fill`) directly onto the active layer in the open GUI window, pushing one real GUI undo step.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ops": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 128,
                        "description": "Ordered drawing operations (same schema as headless `draw`).",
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
                        "default": false,
                        "description": "Ignore the active GUI selection mask when no AI Work Zone is active. Never bypasses an active AI Work Zone."
                    },
                    "respect_selection": {
                        "type": "boolean",
                        "default": false,
                        "description": "When an AI Work Zone is active, intersect it with the human's active GUI selection instead of operating independently inside the full AI Work Zone."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "default": 512
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["ops"]
            }
        }),
        json!({
            "name": "live_paste_image",
            "description": "Paste a raster image (from a local `path` or `image_base64` PNG/JPG/WebP/GIF/BMP) directly onto the active layer in the open GUI window as one real GUI undo step. When an AI Work Zone is active, defaults to fitting (`fit: \"cover\"`) into the AI Work Zone's bounding box and strictly clips all pixels to the AI Work Zone mask (including Ellipse and Lasso shapes).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Local file path to an image (PNG, JPG, WebP, AVIF, GIF, BMP, TIFF). Provide either `path` or `image_base64`."
                    },
                    "image_base64": {
                        "type": "string",
                        "description": "Base64-encoded image bytes (raw base64 or `data:image/...;base64,...` data URI). Provide either `path` or `image_base64`."
                    },
                    "fit": {
                        "type": "string",
                        "enum": ["cover", "contain", "stretch", "none"],
                        "description": "How to scale the image into the target box. Defaults to \"cover\" when an AI Work Zone is active or `width`/`height` are given, otherwise \"none\" (1:1 pixels)."
                    },
                    "x": {
                        "type": "integer",
                        "description": "Destination left coordinate in document pixels (defaults to AI Work Zone left when active, else 0)."
                    },
                    "y": {
                        "type": "integer",
                        "description": "Destination top coordinate in document pixels (defaults to AI Work Zone top when active, else 0)."
                    },
                    "width": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Destination target box width in document pixels (defaults to AI Work Zone width when active, else source width)."
                    },
                    "height": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Destination target box height in document pixels (defaults to AI Work Zone height when active, else source height)."
                    },
                    "opacity": {
                        "type": "number",
                        "minimum": 0.0,
                        "maximum": 1.0,
                        "default": 1.0,
                        "description": "Compositing opacity in 0.0..=1.0."
                    },
                    "blend_mode": {
                        "type": "string",
                        "default": "normal",
                        "description": "snake_case BlendMode (e.g. \"normal\", \"multiply\", \"screen\", \"overlay\", \"soft_light\")."
                    },
                    "interpolation": {
                        "type": "string",
                        "enum": ["bilinear", "nearest"],
                        "default": "bilinear",
                        "description": "Resampling filter when scaling the pasted image."
                    },
                    "ignore_mask": {
                        "type": "boolean",
                        "default": false,
                        "description": "Ignore the active GUI selection mask when no AI Work Zone is active. Never bypasses an active AI Work Zone."
                    },
                    "respect_selection": {
                        "type": "boolean",
                        "default": false,
                        "description": "When an AI Work Zone is active, intersect it with the human's active GUI selection instead of operating independently inside the full AI Work Zone."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "default": 512
                    },
                    "grid_overlay": grid_overlay_schema
                }
            }
        }),
        json!({
            "name": "live_apply_effect",
            "description": "Apply a classical `EffectSpec` JSON step or a saved Workchain's classical steps onto the active layer in the open GUI window with a real GUI undo step. When an AI Work Zone is active it clips to the AI Work Zone independently of the human's selection unless `respect_selection: true`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "step": {
                        "description": "Single classical EffectSpec JSON value (e.g. \"invert\" or {\"gaussian_blur\": {\"radius\": 4.0}})."
                    },
                    "workflow": {
                        "type": "string",
                        "description": "Saved Workchain id or name from the shared workflows directory (classical steps)."
                    },
                    "ignore_mask": {
                        "type": "boolean",
                        "default": false,
                        "description": "Ignore the active GUI selection mask when no AI Work Zone is active. Never bypasses an active AI Work Zone."
                    },
                    "respect_selection": {
                        "type": "boolean",
                        "default": false,
                        "description": "When an AI Work Zone is active, intersect it with the human's active GUI selection instead of operating independently inside the full AI Work Zone."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "default": 512
                    },
                    "grid_overlay": grid_overlay_schema
                }
            }
        }),
        json!({
            "name": "live_sweep_preview",
            "description": "Non-destructively preview 1..=16 classical EffectSpec variants against the active live layer in one labeled contact sheet (ORIG, V1..Vn) with per-variant metrics. Does NOT mutate the open canvas or push an undo step.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "variants": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 16,
                        "description": "List of classical EffectSpec JSON values to compare (e.g. \"invert\" or {\"gaussian_blur\": {\"radius\": 4.0}})."
                    },
                    "labels": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional human-readable labels for each variant."
                    },
                    "include_original": {
                        "type": "boolean",
                        "default": true
                    },
                    "crop": crop_schema,
                    "tile_size": {
                        "type": "integer",
                        "minimum": 128,
                        "maximum": 768,
                        "default": 384
                    },
                    "columns": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 8
                    },
                    "checkerboard": {
                        "type": "string",
                        "enum": ["auto", "always", "never"],
                        "default": "auto"
                    },
                    "ignore_mask": {
                        "type": "boolean",
                        "default": false,
                        "description": "Ignore the active GUI selection mask when no AI Work Zone is active. Never bypasses an active AI Work Zone."
                    },
                    "respect_selection": {
                        "type": "boolean",
                        "default": false,
                        "description": "When an AI Work Zone is active, intersect it with the human's active GUI selection instead of operating independently inside the full AI Work Zone."
                    }
                },
                "required": ["variants"]
            }
        }),
        json!({
            "name": "live_selection",
            "description": "Create, modify, or clear the live GUI selection mask (`rect`, `ellipse`, `polygon`, `magic_wand`, `segment`/`smart_select`, `select_subject`, `from_alpha`, `invert`, `feather`, `grow`, `shrink`, `border`, `smooth`, `clear`). Updates marching ants immediately in the open editor and returns a sakura-tinted mask preview.",
            "inputSchema": {
                "type": "object",
                "properties": {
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
                            "from_alpha",
                            "invert",
                            "feather",
                            "grow",
                            "shrink",
                            "border",
                            "smooth",
                            "clear"
                        ]
                    },
                    "x": { "type": "integer", "description": "X coordinate for `rect` or `magic_wand`." },
                    "y": { "type": "integer", "description": "Y coordinate for `rect` or `magic_wand`." },
                    "width": { "type": "integer", "minimum": 1, "description": "Width for `rect` or `border` (default 4)." },
                    "height": { "type": "integer", "minimum": 1, "description": "Height for `rect`." },
                    "cx": { "type": "number", "description": "Center X for `ellipse`." },
                    "cy": { "type": "number", "description": "Center Y for `ellipse`." },
                    "rx": { "type": "number", "minimum": 0.1, "description": "X radius for `ellipse`." },
                    "ry": { "type": "number", "minimum": 0.1, "description": "Y radius for `ellipse`." },
                    "points": {
                        "type": "array",
                        "items": {
                            "type": "array",
                            "items": { "type": "number" },
                            "minItems": 2,
                            "maxItems": 3
                        },
                        "description": "Polygon vertices [[x, y], ...] for `polygon` (min 3), or prompt points [[x, y], [x, y, label], ...] for `segment`/`smart_select` (0=bg, 1=fg, 2=box_tl, 3=box_br)."
                    },
                    "box": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 4,
                        "maxItems": 4,
                        "description": "Optional bounding box [x0, y0, x1, y1] for `segment`/`smart_select`."
                    },
                    "mask_index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional MobileSAM candidate mask index for `segment`/`smart_select`."
                    },
                    "combine": {
                        "type": "string",
                        "enum": ["replace", "add", "subtract", "intersect", "xor"],
                        "default": "replace",
                        "description": "How to combine a newly created selection with the existing one."
                    },
                    "tolerance": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 255,
                        "default": 24,
                        "description": "Color tolerance for `magic_wand`."
                    },
                    "contiguous": {
                        "type": "boolean",
                        "default": true,
                        "description": "Contiguous flood selection for `magic_wand`."
                    },
                    "radius": {
                        "type": "number",
                        "minimum": 0.0,
                        "description": "Radius in pixels for `feather`, `grow`, `shrink`, `border`, or `smooth`."
                    },
                    "feather": {
                        "type": "number",
                        "minimum": 0.0,
                        "default": 0.0,
                        "description": "Optional post-feather radius in pixels."
                    },
                    "invert": {
                        "type": "boolean",
                        "default": false,
                        "description": "Invert the newly created mask."
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "default": 512
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["mode"]
            }
        }),
        json!({
            "name": "live_selection_edit",
            "description": "Edit pixels inside the active GUI selection on the active layer (`extract_cutout`, `clear_masked`, `fill_masked`, `move_selection`) with a real GUI undo step.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": [
                            "extract_cutout",
                            "clear_masked",
                            "fill_masked",
                            "move_selection"
                        ]
                    },
                    "trim_transparent": {
                        "type": "boolean",
                        "default": false,
                        "description": "For `extract_cutout`: crop document tightly around opaque cutout bounds."
                    },
                    "padding": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 1024,
                        "default": 0,
                        "description": "Transparent border padding when `trim_transparent: true`."
                    },
                    "color": rgba_array_schema,
                    "content_aware": {
                        "type": "boolean",
                        "default": false,
                        "description": "For `fill_masked`: use patch-based content-aware fill."
                    },
                    "sample_radius": { "type": "integer", "minimum": 1, "maximum": 256, "default": 32 },
                    "patch_size": { "type": "integer", "minimum": 1, "maximum": 32, "default": 2 },
                    "seed": { "type": "integer", "minimum": 0, "default": 0 },
                    "dx": { "type": "integer", "description": "Horizontal pixel offset for `move_selection`." },
                    "dy": { "type": "integer", "description": "Vertical pixel offset for `move_selection`." },
                    "fill_hole": {
                        "type": "string",
                        "enum": ["transparent", "content_aware", "color"],
                        "default": "transparent"
                    },
                    "hole_color": rgba_array_schema,
                    "keep_original": {
                        "type": "boolean",
                        "default": false
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "default": 512
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["op"]
            }
        }),
        json!({
            "name": "live_undo_redo",
            "description": "Perform one or more real GUI `undo` or `redo` steps in the open 4nd3r_4r_sp3ll window and return the updated canvas preview.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["undo", "redo"]
                    },
                    "steps": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 64,
                        "default": 1
                    },
                    "preview_max_dim": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 1536,
                        "default": 512
                    },
                    "grid_overlay": grid_overlay_schema
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "live_export",
            "description": "Atomically export the current live composited image to `output_path` without modifying the open document or its dirty state.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output_path": {
                        "type": "string",
                        "description": "Destination image path (e.g. .png, .jpg, .webp)."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "default": false,
                        "description": "Set true to allow overwriting an existing file."
                    }
                },
                "required": ["output_path"]
            }
        }),
    ]
}

/// Stateless MCP JSON-RPC 2.0 server forwarding `live_*` tool calls to the
/// running 4nd3r_4r_sp3ll GUI window over a local IPC channel (Unix domain
/// socket on Linux/macOS, authenticated `127.0.0.1` loopback TCP on Windows).
pub struct LiveMcpServer {
    socket_path: PathBuf,
}

impl Default for LiveMcpServer {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveMcpServer {
    pub fn new() -> Self {
        Self {
            socket_path: default_live_socket_path(),
        }
    }

    /// Creates a `LiveMcpServer` bound to an explicit socket path (useful for tests).
    pub fn with_socket_path(socket_path: PathBuf) -> Self {
        Self { socket_path }
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Processes one newline-delimited JSON-RPC 2.0 message.
    /// Returns `None` for notifications or blank lines, or `Some(json_line)`.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                return Some(error_response(
                    Value::Null,
                    ERR_PARSE,
                    &format!("parse error: {err}"),
                ));
            }
        };
        self.handle_value(value).map(|resp| resp.to_string())
    }

    /// Processes a parsed JSON-RPC 2.0 request/notification value.
    pub fn handle_value(&self, value: Value) -> Option<Value> {
        let Some(obj) = value.as_object() else {
            return Some(error_value(
                Value::Null,
                ERR_INVALID_REQUEST,
                "JSON-RPC message must be an object",
            ));
        };

        let id = obj.get("id").cloned();
        let is_notification = id.is_none();

        let jsonrpc = obj.get("jsonrpc").and_then(Value::as_str);
        if jsonrpc != Some("2.0") {
            return if is_notification {
                None
            } else {
                Some(error_value(
                    id.unwrap_or(Value::Null),
                    ERR_INVALID_REQUEST,
                    "invalid or missing `jsonrpc` (expected \"2.0\")",
                ))
            };
        }

        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return if is_notification {
                None
            } else {
                Some(error_value(
                    id.unwrap_or(Value::Null),
                    ERR_INVALID_REQUEST,
                    "missing string `method`",
                ))
            };
        };

        let params = obj
            .get("params")
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));

        if is_notification || method.starts_with("notifications/") {
            return None;
        }

        let req_id = id.unwrap_or(Value::Null);
        match method {
            "initialize" => {
                let negotiated = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .filter(|v| SUPPORTED_VERSIONS.contains(v))
                    .unwrap_or(PROTOCOL_VERSION);
                Some(ok_value(
                    req_id,
                    json!({
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": {}
                        },
                        "serverInfo": {
                            "name": LIVE_SERVER_NAME,
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "instructions": LIVE_SERVER_INSTRUCTIONS
                    }),
                ))
            }
            "ping" => Some(ok_value(req_id, json!({}))),
            "tools/list" => Some(ok_value(
                req_id,
                json!({
                    "tools": live_tool_definitions()
                }),
            )),
            "tools/call" => {
                let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                    return Some(error_value(
                        req_id,
                        ERR_INVALID_PARAMS,
                        "tools/call requires string `params.name`",
                    ));
                };
                if !LIVE_TOOL_NAMES.contains(&tool_name) {
                    return Some(error_value(
                        req_id,
                        ERR_INVALID_PARAMS,
                        &format!("unknown live tool `{tool_name}`"),
                    ));
                }
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
                if !arguments.is_object() {
                    return Some(error_value(
                        req_id,
                        ERR_INVALID_PARAMS,
                        "tools/call `params.arguments` must be a JSON object",
                    ));
                }
                let result_val = send_live_ipc_request(&self.socket_path, tool_name, &arguments);
                Some(ok_value(req_id, result_val))
            }
            other => Some(error_value(
                req_id,
                ERR_METHOD_NOT_FOUND,
                &format!("method not found: `{other}`"),
            )),
        }
    }

    /// Serves newline-delimited JSON-RPC 2.0 requests from `reader` to `writer`
    /// until EOF. Lines exceeding [`MAX_STDIN_LINE_BYTES`] are rejected with a
    /// JSON-RPC invalid-request error without unbounded memory growth.
    pub fn serve_io<R: BufRead, W: Write>(&self, mut reader: R, mut writer: W) -> io::Result<()> {
        loop {
            match read_bounded_line(&mut reader, MAX_STDIN_LINE_BYTES, true)? {
                BoundedRead::Eof => break,
                BoundedRead::TooLong => {
                    let resp = error_response(
                        Value::Null,
                        ERR_INVALID_REQUEST,
                        &format!(
                            "request line exceeds maximum size of {MAX_STDIN_LINE_BYTES} bytes"
                        ),
                    );
                    writer.write_all(resp.as_bytes())?;
                    writer.write_all(b"\n")?;
                    writer.flush()?;
                }
                BoundedRead::Line(line) => {
                    if let Some(response) = self.handle_line(&line) {
                        writer.write_all(response.as_bytes())?;
                        writer.write_all(b"\n")?;
                        writer.flush()?;
                    }
                }
            }
        }
        Ok(())
    }
}

const MAX_STDIN_LINE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IPC_RESPONSE_BYTES: u64 = 32 * 1024 * 1024;

enum BoundedRead {
    Eof,
    Line(String),
    TooLong,
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: u64,
    drain_on_too_long: bool,
) -> io::Result<BoundedRead> {
    use std::io::Read as _;

    let mut buf = Vec::new();
    let limit = max_bytes.saturating_add(1);
    let n = reader.by_ref().take(limit).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(BoundedRead::Eof);
    }
    if (buf.len() as u64) > max_bytes {
        if drain_on_too_long && !buf.ends_with(b"\n") {
            let mut discard = Vec::new();
            loop {
                discard.clear();
                let drained = reader
                    .by_ref()
                    .take(64 * 1024)
                    .read_until(b'\n', &mut discard)?;
                if drained == 0 || discard.ends_with(b"\n") {
                    break;
                }
            }
        }
        return Ok(BoundedRead::TooLong);
    }
    match String::from_utf8(buf) {
        Ok(s) => Ok(BoundedRead::Line(s)),
        Err(err) => Err(io::Error::new(io::ErrorKind::InvalidData, err)),
    }
}

/// Runs the Live GUI MCP server on process `stdin` / `stdout`.
/// Returns `0` on clean EOF or `1` on an unrecoverable I/O error.
pub fn run_live_stdio() -> u8 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let server = LiveMcpServer::new();
    match server.serve_io(BufReader::new(stdin.lock()), BufWriter::new(stdout.lock())) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("vpaint-mcp-live: I/O error: {err}");
            1
        }
    }
}

#[cfg(unix)]
fn send_live_ipc_request(socket_path: &Path, tool: &str, arguments: &Value) -> Value {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let mut stream = match UnixStream::connect(socket_path) {
        Ok(s) => s,
        Err(_) => {
            return tool_error_value(format!(
                "Could not connect to a running 4nd3r_4r_sp3ll window at {}. Open 4nd3r_4r_sp3ll and enable MCP -> Live MCP Bridge, then retry.",
                socket_path.display()
            ));
        }
    };

    let timeout = Some(Duration::from_secs(LIVE_IO_TIMEOUT_SECS));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let req_line = json!({
        "tool": tool,
        "arguments": arguments,
    })
    .to_string();

    if let Err(err) = stream
        .write_all(req_line.as_bytes())
        .and_then(|()| stream.write_all(b"\n"))
        .and_then(|()| stream.flush())
    {
        return tool_error_value(format!(
            "Failed to send live MCP request to {}: {err}",
            socket_path.display()
        ));
    }

    let mut reader = BufReader::new(stream);
    match read_bounded_line(&mut reader, MAX_IPC_RESPONSE_BYTES, false) {
        Ok(BoundedRead::Eof) => tool_error_value(format!(
            "4nd3r_4r_sp3ll Live MCP Bridge at {} closed the connection without replying.",
            socket_path.display()
        )),
        Ok(BoundedRead::TooLong) => tool_error_value(format!(
            "4nd3r_4r_sp3ll Live MCP Bridge response exceeded maximum size of {MAX_IPC_RESPONSE_BYTES} bytes."
        )),
        Ok(BoundedRead::Line(resp_line)) => match serde_json::from_str::<Value>(resp_line.trim()) {
            Ok(val) if val.is_object() => val,
            Ok(_) => tool_error_value("Live MCP Bridge returned a non-object JSON payload."),
            Err(err) => {
                tool_error_value(format!("Failed to parse Live MCP Bridge response: {err}"))
            }
        },
        Err(err) => tool_error_value(format!(
            "Timed out or failed reading Live MCP Bridge response from {}: {err}",
            socket_path.display()
        )),
    }
}

#[cfg(not(unix))]
fn send_live_ipc_request(socket_path: &Path, tool: &str, arguments: &Value) -> Value {
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    let raw = match std::fs::read_to_string(socket_path) {
        Ok(content) => content,
        Err(_) => {
            return tool_error_value(format!(
                "Could not connect to a running 4nd3r_4r_sp3ll window (endpoint file {} not found). Open 4nd3r_4r_sp3ll and enable MCP -> Start Live MCP Bridge, then retry.",
                socket_path.display()
            ));
        }
    };

    let endpoint: Value = match serde_json::from_str(raw.trim()) {
        Ok(val) => val,
        Err(err) => {
            return tool_error_value(format!(
                "Invalid Live MCP Bridge endpoint file {}: {err}. Restart MCP -> Start Live MCP Bridge in 4nd3r_4r_sp3ll.",
                socket_path.display()
            ));
        }
    };

    let host = endpoint
        .get("host")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let port = endpoint
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(0);
    let token = endpoint
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if host != "127.0.0.1" || port == 0 || token.is_empty() {
        return tool_error_value(format!(
            "Invalid Live MCP Bridge endpoint metadata in {} (expected host 127.0.0.1, non-zero port, and non-empty token).",
            socket_path.display()
        ));
    }

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
        Ok(s) => s,
        Err(_) => {
            return tool_error_value(format!(
                "Could not connect to a running 4nd3r_4r_sp3ll window at {addr} (from {}). Open 4nd3r_4r_sp3ll and enable MCP -> Start Live MCP Bridge, then retry.",
                socket_path.display()
            ));
        }
    };

    let timeout = Some(Duration::from_secs(LIVE_IO_TIMEOUT_SECS));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let req_line = json!({
        "tool": tool,
        "arguments": arguments,
        "auth_token": token,
    })
    .to_string();

    if let Err(err) = stream
        .write_all(req_line.as_bytes())
        .and_then(|()| stream.write_all(b"\n"))
        .and_then(|()| stream.flush())
    {
        return tool_error_value(format!("Failed to send live MCP request to {addr}: {err}"));
    }

    let mut reader = BufReader::new(stream);
    match read_bounded_line(&mut reader, MAX_IPC_RESPONSE_BYTES, false) {
        Ok(BoundedRead::Eof) => tool_error_value(format!(
            "4nd3r_4r_sp3ll Live MCP Bridge at {addr} closed the connection without replying."
        )),
        Ok(BoundedRead::TooLong) => tool_error_value(format!(
            "4nd3r_4r_sp3ll Live MCP Bridge response exceeded maximum size of {MAX_IPC_RESPONSE_BYTES} bytes."
        )),
        Ok(BoundedRead::Line(resp_line)) => match serde_json::from_str::<Value>(resp_line.trim()) {
            Ok(val) if val.is_object() => val,
            Ok(_) => tool_error_value("Live MCP Bridge returned a non-object JSON payload."),
            Err(err) => {
                tool_error_value(format!("Failed to parse Live MCP Bridge response: {err}"))
            }
        },
        Err(err) => tool_error_value(format!(
            "Timed out or failed reading Live MCP Bridge response from {addr}: {err}"
        )),
    }
}

fn tool_error_value(message: impl Into<String>) -> Value {
    serde_json::to_value(ToolResult::error(message)).unwrap_or_else(|_| {
        json!({
            "content": [{ "type": "text", "text": "internal error" }],
            "isError": true
        })
    })
}

fn ok_value(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn error_value(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn error_response(id: Value, code: i64, message: &str) -> String {
    error_value(id, code, message).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_tool_definitions_lists_all_11_tools() {
        let defs = live_tool_definitions();
        assert_eq!(defs.len(), 11);
        let names: Vec<&str> = defs
            .iter()
            .map(|d| d["name"].as_str().expect("tool name"))
            .collect();
        assert_eq!(names, LIVE_TOOL_NAMES);
        for def in &defs {
            assert!(def["description"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(def["inputSchema"]["type"], "object");
        }
    }

    #[cfg(unix)]
    #[test]
    fn default_live_socket_path_respects_override_and_xdg() {
        let custom = default_live_socket_path_from(
            Some(OsStr::new("/tmp/custom-live.sock")),
            Some(OsStr::new("/run/user/1000")),
            Some(1000),
        );
        assert_eq!(custom, PathBuf::from("/tmp/custom-live.sock"));

        let xdg = default_live_socket_path_from(
            Some(OsStr::new("")),
            Some(OsStr::new("/run/user/1000")),
            Some(1000),
        );
        assert_eq!(xdg, PathBuf::from("/run/user/1000/vpaint-mcp-live.sock"));

        let fallback = default_live_socket_path_from(None, None, Some(4242));
        assert_eq!(fallback, PathBuf::from("/tmp/vpaint-mcp-live-4242.sock"));
    }

    #[cfg(not(unix))]
    #[test]
    fn default_live_socket_path_respects_override_and_localappdata() {
        let custom = default_live_socket_path_from_non_unix(
            Some(OsStr::new("C:\\temp\\custom-live.json")),
            Some(OsStr::new("C:\\Users\\test\\AppData\\Local")),
        );
        assert_eq!(custom, PathBuf::from("C:\\temp\\custom-live.json"));

        let local = default_live_socket_path_from_non_unix(
            Some(OsStr::new("")),
            Some(OsStr::new("C:\\Users\\test\\AppData\\Local")),
        );
        assert_eq!(
            local,
            PathBuf::from("C:\\Users\\test\\AppData\\Local")
                .join("vpaint")
                .join("mcp-live.json")
        );

        let fallback = default_live_socket_path_from_non_unix(None, None);
        assert_eq!(fallback, std::env::temp_dir().join("vpaint-mcp-live.json"));
    }

    #[test]
    fn live_server_handshake_and_missing_socket_error() {
        let missing = PathBuf::from("/tmp/vpaint-live-nonexistent-test-socket.sock");
        let _ = std::fs::remove_file(&missing);
        let server = LiveMcpServer::with_socket_path(missing.clone());

        let input = format!(
            "{}\n{}\n{}\n{}\n{}\n",
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "ping"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/list"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "live_status",
                    "arguments": {}
                }
            })
        );

        let mut out = Vec::new();
        server
            .serve_io(io::Cursor::new(input.as_bytes()), &mut out)
            .expect("serve_io");

        let text = String::from_utf8(out).expect("utf8");
        let lines: Vec<Value> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("valid json"))
            .collect();
        assert_eq!(lines.len(), 4);

        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "vpaint-mcp-live");
        assert!(lines[0]["result"]["capabilities"]["tools"].is_object());

        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));

        assert_eq!(lines[2]["id"], 3);
        assert_eq!(lines[2]["result"]["tools"].as_array().unwrap().len(), 11);

        assert_eq!(lines[3]["id"], 4);
        assert_eq!(lines[3]["result"]["isError"], true);
        let msg = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            msg.contains("Live MCP Bridge") && msg.contains(&missing.display().to_string()),
            "unexpected error message: {msg}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn live_server_unix_socket_loopback_roundtrip() {
        use std::os::unix::net::UnixListener;

        let sock_path = std::env::temp_dir().join(format!(
            "vpaint-live-loopback-test-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&sock_path);

        let listener = UnixListener::bind(&sock_path).expect("bind test unix socket");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut req_line = String::new();
            reader.read_line(&mut req_line).expect("read req");
            let req: Value = serde_json::from_str(req_line.trim()).expect("parse req");
            assert_eq!(req["tool"], "live_status");
            assert_eq!(req["arguments"], json!({}));

            let reply = ToolResult::ok_json(&json!({
                "document_name": "canvas.png",
                "width": 640,
                "height": 480
            }));
            let line = serde_json::to_string(&reply).expect("serialize reply");
            stream.write_all(line.as_bytes()).expect("write reply");
            stream.write_all(b"\n").expect("write newline");
            stream.flush().expect("flush");
        });

        let server = LiveMcpServer::with_socket_path(sock_path.clone());
        let resp = server
            .handle_value(json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "live_status",
                    "arguments": {}
                }
            }))
            .expect("response");

        handle.join().expect("mock server thread");
        let _ = std::fs::remove_file(&sock_path);

        assert_eq!(resp["id"], 9);
        assert!(resp["result"].get("isError").is_none());
        let payload_text = resp["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(payload_text).unwrap();
        assert_eq!(payload["document_name"], "canvas.png");
        assert_eq!(payload["width"], 640);
        assert_eq!(payload["height"], 480);
    }

    #[test]
    fn bounded_line_reader_rejects_oversized_and_recovers() {
        let oversized = format!("{}\n{{\"ok\":true}}\n", "x".repeat(64));
        let mut cursor = io::Cursor::new(oversized.as_bytes());
        assert!(matches!(
            read_bounded_line(&mut cursor, 32, true).unwrap(),
            BoundedRead::TooLong
        ));
        match read_bounded_line(&mut cursor, 32, true).unwrap() {
            BoundedRead::Line(line) => assert_eq!(line.trim(), "{\"ok\":true}"),
            other => panic!(
                "expected next line after drain, got {}",
                match other {
                    BoundedRead::Eof => "Eof",
                    BoundedRead::TooLong => "TooLong",
                    BoundedRead::Line(_) => "Line",
                }
            ),
        }
        assert!(matches!(
            read_bounded_line(&mut cursor, 32, true).unwrap(),
            BoundedRead::Eof
        ));
    }
}
