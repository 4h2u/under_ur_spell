//! Synchronous newline-delimited JSON-RPC 2.0 MCP server over stdio.
//!
//! Strictly separates protocol traffic (`stdout`) from diagnostics (`stderr`).

use std::io::{self, BufRead, BufReader, BufWriter, Write};

use serde_json::{Value, json};

use crate::session::SessionStore;
use crate::tools::{dispatch_tool, tool_definitions};

pub const PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

const SERVER_INSTRUCTIONS: &str = "Vulkan Paint headless MCP server. Recommended workflow: \
1) list_effects to discover classical & installed AI effects; \
2) session_open (optionally with grid_overlay=true to read exact pixel coordinates); \
3) sample_colors for dominant palette, point RGBA, and 16-bin luma histogram; \
4) set_mask (rect/ellipse/gradient/luma/color/from_alpha/invert/feather) for selective edits; \
5) sweep_effect with 2..8 variants to visually compare labeled tiles (ORIG, V1..Vn) in one contact sheet; \
6) apply_step using variant_id (e.g. \"V2\") for zero-recompute commit; \
7) transform (resize/crop/rotate/flip/pad) & composite (over/under); \
8) inspect_compare to verify before/after; \
9) export_image (optionally with recipe_path for reproducible `vpaint --headless`).";

/// Stateful MCP JSON-RPC 2.0 server holding active image editing sessions.
pub struct McpServer {
    pub sessions: SessionStore,
}

impl Default for McpServer {
    fn default() -> Self {
        Self::new()
    }
}

impl McpServer {
    pub fn new() -> Self {
        Self {
            sessions: SessionStore::new(),
        }
    }

    /// Processes one newline-delimited JSON-RPC 2.0 message.
    /// Returns `None` for notifications (requests without an `id`), or `Some(json_line)`.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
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
    pub fn handle_value(&mut self, value: Value) -> Option<Value> {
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

        // Notifications never receive a JSON-RPC response.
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
                            "name": "vpaint-mcp",
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "instructions": SERVER_INSTRUCTIONS
                    }),
                ))
            }
            "ping" => Some(ok_value(req_id, json!({}))),
            "tools/list" => Some(ok_value(
                req_id,
                json!({
                    "tools": tool_definitions()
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
                match dispatch_tool(&mut self.sessions, tool_name, &arguments) {
                    Ok(result) => {
                        let val = serde_json::to_value(result).unwrap_or_else(|_| json!({}));
                        Some(ok_value(req_id, val))
                    }
                    Err(msg) => Some(error_value(req_id, ERR_INVALID_PARAMS, &msg)),
                }
            }
            other => Some(error_value(
                req_id,
                ERR_METHOD_NOT_FOUND,
                &format!("method not found: `{other}`"),
            )),
        }
    }

    /// Serves newline-delimited JSON-RPC 2.0 requests from `reader` to `writer`
    /// until EOF.
    pub fn serve_io<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> io::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            if let Some(response) = self.handle_line(&line) {
                writer.write_all(response.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

/// Runs the MCP server on process `stdin` / `stdout`. Returns `0` on clean EOF
/// or `1` on an unrecoverable I/O error.
pub fn run_stdio() -> u8 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    let mut server = McpServer::new();
    match server.serve_io(reader, writer) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("vpaint-mcp: stdio error: {err}");
            1
        }
    }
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
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use vpaint_core::{Document, Rgba8, Surface};
    use vpaint_headless::{AiRunContext, Device, parse_recipe};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "vpaint-mcp-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_test_png(path: &std::path::Path) {
        let mut pixels = Vec::with_capacity(64 * 48);
        for y in 0..48u32 {
            for x in 0..64u32 {
                pixels.push(Rgba8::new(
                    (x * 4) as u8,
                    (y * 5) as u8,
                    ((x + y) * 2) as u8,
                    255,
                ));
            }
        }
        let surf = Surface::from_pixels(64, 48, pixels).unwrap();
        let doc = Document::from_surface(surf, "sample".to_owned());
        vpaint_io::save_image(&doc, path).unwrap();
    }

    fn call(server: &mut McpServer, req: Value) -> Value {
        server.handle_value(req).expect("expected response")
    }

    fn tool_json(resp: &Value) -> Value {
        let content = resp["result"]["content"].as_array().expect("content array");
        let text = content
            .iter()
            .find(|c| c["type"] == "text")
            .and_then(|c| c["text"].as_str())
            .expect("text block");
        serde_json::from_str(text).expect("valid JSON text block")
    }

    #[test]
    fn full_protocol_workflow_and_recipe_roundtrip() {
        let dir = temp_dir("workflow");
        let input_png = dir.join("input.png");
        let output_png = dir.join("output.png");
        let recipe_json = dir.join("recipe.json");
        write_test_png(&input_png);

        let mut server = McpServer::new();

        // 1. initialize
        let init = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" }
            }),
        );
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init["result"]["serverInfo"]["name"], "vpaint-mcp");

        // 2. notifications/initialized -> no response
        assert!(
            server
                .handle_value(json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/initialized"
                }))
                .is_none()
        );

        // 3. ping
        let ping = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
        );
        assert_eq!(ping["result"], json!({}));

        // 4. tools/list -> all 13 tools
        let list = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        );
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 13);

        // 5. list_effects
        let effects = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "list_effects",
                    "arguments": { "query": "blur", "include_ai": true, "limit": 20 }
                }
            }),
        );
        assert!(effects["result"].get("isError").is_none());
        let ef_data = tool_json(&effects);
        assert!(ef_data["classical_count"].as_u64().unwrap() >= 1);
        assert!(ef_data["ai_count"].as_u64().unwrap() >= 1);

        // 6. session_open
        let opened = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "session_open",
                    "arguments": {
                        "path": input_png.to_string_lossy(),
                        "device": "cpu"
                    }
                }
            }),
        );
        assert_eq!(opened["result"]["content"][0]["type"], "image");
        assert_eq!(opened["result"]["content"][0]["mimeType"], "image/png");
        let open_data = tool_json(&opened);
        let sid = open_data["session_id"].as_str().unwrap().to_owned();
        assert_eq!(open_data["width"], 64);
        assert_eq!(open_data["height"], 48);

        // 7. sweep_effect with 3 classical variants
        let sweep = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "sweep_effect",
                    "arguments": {
                        "session_id": sid,
                        "variants": [
                            {"gaussian_blur": {"radius": 1.0}},
                            {"gaussian_blur": {"radius": 3.0}},
                            "invert"
                        ],
                        "tile_size": 160
                    }
                }
            }),
        );
        assert_eq!(sweep["result"]["content"][0]["type"], "image");
        let sweep_data = tool_json(&sweep);
        let variants = sweep_data["variants"].as_array().unwrap();
        assert_eq!(variants.len(), 3);
        assert_eq!(variants[0]["variant_id"], "V1");
        assert_eq!(variants[1]["variant_id"], "V2");
        assert_eq!(variants[2]["variant_id"], "V3");
        assert!(
            variants[1]["metrics"]["sharpness"].as_f64().unwrap()
                <= variants[0]["metrics"]["sharpness"].as_f64().unwrap()
        );

        // 8. apply_step by variant_id (instant cached commit)
        let applied = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "apply_step",
                    "arguments": {
                        "session_id": sid,
                        "variant_id": "V2"
                    }
                }
            }),
        );
        let app_data = tool_json(&applied);
        assert_eq!(app_data["applied_steps"], 1);
        assert_eq!(app_data["cached"], true);

        // Apply a second direct step, then undo it, then re-apply sepia.
        let applied2 = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "apply_step",
                    "arguments": {
                        "session_id": sid,
                        "step": "invert"
                    }
                }
            }),
        );
        assert_eq!(tool_json(&applied2)["applied_steps"], 2);

        let undone = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "undo",
                    "arguments": { "session_id": sid }
                }
            }),
        );
        let undo_data = tool_json(&undone);
        assert_eq!(undo_data["undone"], true);
        assert_eq!(undo_data["applied_steps"], 1);

        // 9. inspect_compare (split + side_by_side)
        let cmp = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "inspect_compare",
                    "arguments": {
                        "session_id": sid,
                        "mode": "split",
                        "against": "original"
                    }
                }
            }),
        );
        assert_eq!(cmp["result"]["content"][0]["type"], "image");
        let cmp_data = tool_json(&cmp);
        assert!(
            cmp_data["after_metrics"]["mean_abs_diff_vs_base"]
                .as_f64()
                .unwrap()
                > 0.0
        );

        // 10. export_image refuses overwriting input without overwrite=true
        let refuse = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "export_image",
                    "arguments": {
                        "session_id": sid,
                        "output_path": input_png.to_string_lossy()
                    }
                }
            }),
        );
        assert_eq!(refuse["result"]["isError"], true);

        // 11. export_image with recipe_path + round-trip via vpaint_headless::parse_recipe
        let exported = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "export_image",
                    "arguments": {
                        "session_id": sid,
                        "output_path": output_png.to_string_lossy(),
                        "recipe_path": recipe_json.to_string_lossy()
                    }
                }
            }),
        );
        assert!(exported["result"].get("isError").is_none());
        assert!(output_png.is_file());
        assert!(recipe_json.is_file());

        let recipe_text = fs::read_to_string(&recipe_json).unwrap();
        let parsed = parse_recipe(&recipe_text).expect("exported recipe must round-trip");
        assert_eq!(parsed.len(), 1);

        // 12. session_close
        let closed = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "tools/call",
                "params": {
                    "name": "session_close",
                    "arguments": { "session_id": sid }
                }
            }),
        );
        assert_eq!(tool_json(&closed)["closed"], true);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn error_handling_unknown_tool_bad_session_and_missing_ai_model() {
        let dir = temp_dir("errors");
        let input_png = dir.join("input.png");
        let empty_ai_dir = dir.join("empty-ai");
        fs::create_dir_all(&empty_ai_dir).unwrap();
        write_test_png(&input_png);

        let mut server = McpServer::new();
        server.sessions.set_ai_context_override(AiRunContext {
            device: Device::Cpu,
            timeout: Duration::from_secs(10),
            ai_dir: empty_ai_dir,
            sidecar_override: None,
        });

        // Parse error (-32700)
        let bad_json = server.handle_line("{not json").unwrap();
        let parsed: Value = serde_json::from_str(&bad_json).unwrap();
        assert_eq!(parsed["error"]["code"], ERR_PARSE);

        // Unknown method (-32601)
        let bad_method = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "nope/method" }),
        );
        assert_eq!(bad_method["error"]["code"], ERR_METHOD_NOT_FOUND);

        // Unknown tool (-32602)
        let bad_tool = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "nonexistent_tool", "arguments": {} }
            }),
        );
        assert_eq!(bad_tool["error"]["code"], ERR_INVALID_PARAMS);

        // Bad session_id -> isError: true
        let bad_session = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "undo", "arguments": { "session_id": "s999" } }
            }),
        );
        assert_eq!(bad_session["result"]["isError"], true);

        // Open session and sweep 1 classical + 1 missing AI model -> partial success with ERROR tile!
        let opened = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "session_open",
                    "arguments": { "path": input_png.to_string_lossy(), "device": "cpu" }
                }
            }),
        );
        let sid = tool_json(&opened)["session_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let sweep = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "sweep_effect",
                    "arguments": {
                        "session_id": sid,
                        "variants": [
                            "invert",
                            {"ai": {"effect": "matte", "model": "u2net-ncnn"}}
                        ],
                        "tile_size": 128
                    }
                }
            }),
        );
        assert!(sweep["result"].get("isError").is_none());
        let data = tool_json(&sweep);
        assert!(data["variants"][0].get("error").is_none());
        assert!(data["variants"][1]["error"].as_str().is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    fn call_tool(server: &mut McpServer, id: u64, name: &str, arguments: Value) -> Value {
        call(
            server,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": arguments
                }
            }),
        )
    }

    #[test]
    fn set_mask_modes_and_auto_mask_in_sweep_and_apply() {
        let dir = temp_dir("mask");
        let input_png = dir.join("input.png");
        // 64x48: left half bright red opaque, top-right dark blue opaque, bottom-right transparent.
        let mut pixels = Vec::with_capacity(64 * 48);
        for y in 0..48 {
            for x in 0..64 {
                if x < 32 {
                    pixels.push(Rgba8::new(240, 20, 20, 255));
                } else if y < 24 {
                    pixels.push(Rgba8::new(20, 30, 60, 255));
                } else {
                    pixels.push(Rgba8::TRANSPARENT);
                }
            }
        }
        let surf = Surface::from_pixels(64, 48, pixels).unwrap();
        let doc = Document::from_surface(surf, "mask-src".to_owned());
        vpaint_io::save_image(&doc, &input_png).unwrap();

        let mut server = McpServer::new();
        let open = call_tool(
            &mut server,
            1,
            "session_open",
            json!({ "path": input_png.to_string_lossy(), "device": "cpu", "grid_overlay": true }),
        );
        assert_eq!(tool_json(&open)["grid_overlay"], true);
        let sid = tool_json(&open)["session_id"].as_str().unwrap().to_owned();

        // Test all procedural/image mask modes.
        for (idx, args) in [
            json!({ "session_id": sid, "mode": "rect", "x": 0, "y": 0, "width": 32, "height": 48, "grid_overlay": true }),
            json!({ "session_id": sid, "mode": "ellipse", "cx": 32.0, "cy": 24.0, "rx": 16.0, "ry": 12.0 }),
            json!({ "session_id": sid, "mode": "linear_gradient", "x0": 0.0, "y0": 0.0, "x1": 64.0, "y1": 0.0 }),
            json!({ "session_id": sid, "mode": "radial_gradient", "cx": 32.0, "cy": 24.0, "inner_radius": 6.0, "outer_radius": 20.0 }),
            json!({ "session_id": sid, "mode": "luma_range", "min": 0.2, "max": 1.0, "softness": 0.05 }),
            json!({ "session_id": sid, "mode": "color_range", "r": 240, "g": 20, "b": 20, "tolerance": 0.1 }),
            json!({ "session_id": sid, "mode": "from_alpha" }),
            json!({ "session_id": sid, "mode": "invert" }),
            json!({ "session_id": sid, "mode": "feather", "radius": 2.0 }),
        ]
        .into_iter()
        .enumerate()
        {
            let r = call_tool(&mut server, 10 + idx as u64, "set_mask", args);
            assert!(r["result"].get("isError").is_none(), "mask failed: {r}");
            assert_eq!(r["result"]["content"][0]["type"], "image");
            let j = tool_json(&r);
            assert_eq!(j["has_mask"], true);
            assert!(j["masked_pct"].as_f64().unwrap() > 0.0);
        }

        // Set exact left-half rect mask and verify sweep_effect + apply_step automatically respect it.
        let rect_r = call_tool(
            &mut server,
            30,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 0, "y": 0, "width": 32, "height": 48 }),
        );
        assert_eq!(tool_json(&rect_r)["masked_pct"], 50.0);

        let sweep = call_tool(
            &mut server,
            31,
            "sweep_effect",
            json!({ "session_id": sid, "variants": ["invert"], "tile_size": 128 }),
        );
        let sweep_j = tool_json(&sweep);
        assert_eq!(sweep_j["mask_used"], true);

        // Apply cached V1 -> left half inverted, right half untouched!
        let app = call_tool(
            &mut server,
            32,
            "apply_step",
            json!({ "session_id": sid, "variant_id": "V1" }),
        );
        assert_eq!(tool_json(&app)["mask_used"], true);
        let cur = server.sessions.get(&sid).unwrap().current_surface();
        // Left half (10, 10) inverted from (240, 20, 20) -> (15, 235, 235).
        assert_eq!(
            cur.get(vpaint_core::geom::Point::new(10, 10)).unwrap(),
            Rgba8::new(15, 235, 235, 255)
        );
        // Top-right (50, 10) untouched: (20, 30, 60, 255).
        assert_eq!(
            cur.get(vpaint_core::geom::Point::new(50, 10)).unwrap(),
            Rgba8::new(20, 30, 60, 255)
        );

        // ignore_mask=true bypasses active_mask.
        let app_ign = call_tool(
            &mut server,
            33,
            "apply_step",
            json!({ "session_id": sid, "step": "invert", "ignore_mask": true }),
        );
        assert_eq!(tool_json(&app_ign)["mask_used"], false);

        // Clear mask.
        let cleared = call_tool(
            &mut server,
            34,
            "set_mask",
            json!({ "session_id": sid, "mode": "clear" }),
        );
        assert_eq!(tool_json(&cleared)["has_mask"], false);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn transform_composite_undo_and_sample_colors_workflow() {
        let dir = temp_dir("geom-comp");
        let cutout_png = dir.join("cutout.png");
        let badge_png = dir.join("badge.png");
        let out_png = dir.join("final.png");
        let recipe_json = dir.join("recipe.json");

        // 40x20 cutout: left 20px solid crimson, right 20px transparent.
        let mut pixels = Vec::with_capacity(40 * 20);
        for _y in 0..20 {
            for x in 0..40 {
                if x < 20 {
                    pixels.push(Rgba8::new(200, 30, 50, 255));
                } else {
                    pixels.push(Rgba8::TRANSPARENT);
                }
            }
        }
        vpaint_io::save_image(
            &Document::from_surface(
                Surface::from_pixels(40, 20, pixels).unwrap(),
                "c".to_owned(),
            ),
            &cutout_png,
        )
        .unwrap();
        vpaint_io::save_image(
            &Document::from_surface(
                Surface::new(10, 10, Rgba8::new(30, 200, 60, 255)),
                "b".to_owned(),
            ),
            &badge_png,
        )
        .unwrap();

        let mut server = McpServer::new();
        let open = call_tool(
            &mut server,
            1,
            "session_open",
            json!({ "path": cutout_png.to_string_lossy(), "device": "cpu" }),
        );
        let sid = tool_json(&open)["session_id"].as_str().unwrap().to_owned();

        // sample_colors returns pure JSON (no image block) with palette, points, and 16-bin histogram.
        let sampled = call_tool(
            &mut server,
            2,
            "sample_colors",
            json!({
                "session_id": sid,
                "palette_size": 4,
                "points": [{ "x": 5, "y": 5 }, { "x": 30, "y": 5 }],
                "include_histogram": true
            }),
        );
        assert_eq!(sampled["result"]["content"].as_array().unwrap().len(), 1);
        assert_eq!(sampled["result"]["content"][0]["type"], "text");
        let sj = tool_json(&sampled);
        assert_eq!(sj["palette"][0]["hex"], "#C81E32");
        assert_eq!(sj["points"][0]["rgba"], json!([200, 30, 50, 255]));
        assert_eq!(sj["points"][1]["rgba"], json!([0, 0, 0, 0]));
        assert_eq!(sj["luma_histogram_16"].as_array().unwrap().len(), 16);

        // Set a mask, then resize -> mask must be cleared automatically.
        call_tool(
            &mut server,
            3,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 0, "y": 0, "width": 20, "height": 20 }),
        );
        let resized = call_tool(
            &mut server,
            4,
            "transform",
            json!({ "session_id": sid, "op": "resize", "width": 20, "grid_overlay": true }),
        );
        let rj = tool_json(&resized);
        assert_eq!(rj["width"], 20);
        assert_eq!(rj["height"], 10);
        assert_eq!(rj["mask_cleared"], true);

        // Undo resize -> restores original 40x20.
        let undone = call_tool(&mut server, 5, "undo", json!({ "session_id": sid }));
        assert_eq!(tool_json(&undone)["undone"], true);
        assert_eq!(
            server.sessions.get(&sid).unwrap().current_surface().width(),
            40
        );
        assert_eq!(
            server
                .sessions
                .get(&sid)
                .unwrap()
                .current_surface()
                .height(),
            20
        );

        // Test crop, rotate, flip, pad + undo back.
        let cropped = call_tool(
            &mut server,
            6,
            "transform",
            json!({ "session_id": sid, "op": "crop", "x": 0, "y": 0, "width": 30, "height": 20 }),
        );
        assert_eq!(tool_json(&cropped)["width"], 30);
        let rotated = call_tool(
            &mut server,
            7,
            "transform",
            json!({ "session_id": sid, "op": "rotate", "degrees": 90 }),
        );
        assert_eq!(tool_json(&rotated)["width"], 20);
        assert_eq!(tool_json(&rotated)["height"], 30);
        let flipped = call_tool(
            &mut server,
            8,
            "transform",
            json!({ "session_id": sid, "op": "flip", "axis": "horizontal" }),
        );
        assert_eq!(tool_json(&flipped)["width"], 20);
        let padded = call_tool(
            &mut server,
            9,
            "transform",
            json!({ "session_id": sid, "op": "pad", "top": 2, "right": 3, "bottom": 4, "left": 5, "color": [10, 20, 30, 255] }),
        );
        assert_eq!(tool_json(&padded)["width"], 28);
        assert_eq!(tool_json(&padded)["height"], 36);

        // Reset back to original 40x20 cutout.
        call_tool(
            &mut server,
            10,
            "undo",
            json!({ "session_id": sid, "reset": true }),
        );

        // Composite solid white background UNDER the transparent cutout.
        let under = call_tool(
            &mut server,
            11,
            "composite",
            json!({
                "session_id": sid,
                "placement": "under",
                "color": [255, 255, 255, 255]
            }),
        );
        assert!(under["result"].get("isError").is_none());
        let cur = server.sessions.get(&sid).unwrap().current_surface();
        assert_eq!(
            cur.get(vpaint_core::geom::Point::new(5, 5)).unwrap(),
            Rgba8::new(200, 30, 50, 255)
        );
        assert_eq!(
            cur.get(vpaint_core::geom::Point::new(30, 5)).unwrap(),
            Rgba8::WHITE
        );

        // Composite image badge OVER at (25, 5) with opacity 0.5.
        let over = call_tool(
            &mut server,
            12,
            "composite",
            json!({
                "session_id": sid,
                "placement": "over",
                "overlay_path": badge_png.to_string_lossy(),
                "x": 25,
                "y": 5,
                "opacity": 0.5,
                "blend_mode": "normal"
            }),
        );
        assert!(over["result"].get("isError").is_none());
        let px = server
            .sessions
            .get(&sid)
            .unwrap()
            .current_surface()
            .get(vpaint_core::geom::Point::new(26, 6))
            .unwrap();
        assert!(px.g > px.r && px.g > px.b);

        // Undo composite over -> (26, 6) goes back to pure white.
        call_tool(&mut server, 13, "undo", json!({ "session_id": sid }));
        assert_eq!(
            server
                .sessions
                .get(&sid)
                .unwrap()
                .current_surface()
                .get(vpaint_core::geom::Point::new(26, 6))
                .unwrap(),
            Rgba8::WHITE
        );

        // Apply one recipe effect step, then export with recipe_path -> notes non_recipe_ops!
        call_tool(
            &mut server,
            14,
            "apply_step",
            json!({ "session_id": sid, "step": "invert" }),
        );
        let exp = call_tool(
            &mut server,
            15,
            "export_image",
            json!({
                "session_id": sid,
                "output_path": out_png.to_string_lossy(),
                "recipe_path": recipe_json.to_string_lossy()
            }),
        );
        let ej = tool_json(&exp);
        assert_eq!(ej["recipe_steps"], 1);
        assert!(ej["non_recipe_ops"].as_array().unwrap().len() == 1);
        assert!(ej["recipe_note"].as_str().is_some());
        let parsed = parse_recipe(&fs::read_to_string(&recipe_json).unwrap()).unwrap();
        assert_eq!(parsed.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_gallery_works_with_synthetic_and_session() {
        let mut server = McpServer::new();

        // 1. Standalone synthetic reference gallery (no session required).
        let synth = call_tool(
            &mut server,
            1,
            "preview_gallery",
            json!({ "category": "dither", "device": "cpu", "tile_size": 128 }),
        );
        assert!(synth["result"].get("isError").is_none());
        let content = synth["result"]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "image");
        let sj = tool_json(&synth);
        assert_eq!(sj["source"], "synthetic_reference");
        assert_eq!(sj["category"], "dither");
        assert_eq!(sj["variants"].as_array().unwrap().len(), 7);

        // 2. Unknown category returns isError listing valid categories.
        let bad = call_tool(
            &mut server,
            2,
            "preview_gallery",
            json!({ "category": "unknown_cat" }),
        );
        assert_eq!(bad["result"]["isError"], true);

        // 3. Session gallery populates last_sweep so apply_step(variant_id) works immediately.
        let dir = temp_dir("gallery_session");
        let in_png = dir.join("in.png");
        let s = Surface::new(32, 24, Rgba8::new(160, 100, 70, 255));
        vpaint_io::save_image(&Document::from_surface(s, "g"), &in_png).unwrap();

        let opened = call_tool(
            &mut server,
            3,
            "session_open",
            json!({ "path": in_png.to_string_lossy(), "device": "cpu" }),
        );
        let sid = tool_json(&opened)["session_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let sess_gal = call_tool(
            &mut server,
            4,
            "preview_gallery",
            json!({ "category": "color", "session_id": sid, "tile_size": 128 }),
        );
        assert!(sess_gal["result"].get("isError").is_none());
        let gj = tool_json(&sess_gal);
        assert_eq!(gj["source"], "session");
        assert_eq!(gj["variants"].as_array().unwrap().len(), 21);

        let applied = call_tool(
            &mut server,
            5,
            "apply_step",
            json!({ "session_id": sid, "variant_id": "V1" }),
        );
        assert!(applied["result"].get("isError").is_none());
        assert_eq!(tool_json(&applied)["applied_steps"], 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
