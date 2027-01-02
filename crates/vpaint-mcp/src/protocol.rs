//! Synchronous newline-delimited JSON-RPC 2.0 MCP server over stdio.
//!
//! Strictly separates protocol traffic (`stdout`) from diagnostics (`stderr`).

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, BufWriter, Write};

use serde_json::{Value, json};

use crate::prompts::{get_prompt, list_prompts};
use crate::session::SessionStore;
use crate::tools::{dispatch_tool, tool_definitions};

pub const PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

const SERVER_INSTRUCTIONS: &str = "4nd3r_4r_sp3ll headless MCP server. Recommended workflow: \
1) list_effects / list_workflows (or prompts/list) to discover classical & installed AI effects and saved Workchains; \
2) session_open (existing image) or session_create (blank canvas, optionally with grid_overlay=true to read exact pixel coordinates); \
3) draw to paint brush/eraser strokes, shapes, curves, gradients, or flood fills in one undoable batch; \
4) sample_colors for dominant palette, point RGBA, and 16-bin luma histogram; \
5) set_mask (rect/ellipse/polygon/magic_wand/gradient/luma/color/from_alpha/invert/feather) for selective edits; \
6) selection_edit (extract_cutout, clear_masked, fill_masked, move_selection) to cut out, heal, or move masked regions; \
7) sweep_effect with 2..8 variants to visually compare labeled tiles (ORIG, V1..Vn) in one contact sheet; \
8) apply_step using variant_id (e.g. \"V2\") for zero-recompute commit; \
9) transform (resize/crop/rotate/flip/pad) & composite (over/under); \
10) inspect_compare to verify before/after; \
11) export_image (optionally with recipe_path) or batch_apply to run a chain across a whole folder.";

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
                            "tools": {},
                            "prompts": {}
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
            "prompts/list" => Some(ok_value(
                req_id,
                json!({
                    "prompts": list_prompts()
                }),
            )),
            "prompts/get" => {
                let Some(prompt_name) = params.get("name").and_then(Value::as_str) else {
                    return Some(error_value(
                        req_id,
                        ERR_INVALID_PARAMS,
                        "prompts/get requires string `params.name`",
                    ));
                };
                let mut arguments = HashMap::new();
                if let Some(arg_val) = params.get("arguments") {
                    let Some(arg_obj) = arg_val.as_object() else {
                        return Some(error_value(
                            req_id,
                            ERR_INVALID_PARAMS,
                            "prompts/get `params.arguments` must be a JSON object",
                        ));
                    };
                    for (k, v) in arg_obj {
                        if let Some(s) = v.as_str() {
                            arguments.insert(k.clone(), s.to_owned());
                        } else if !v.is_null() {
                            arguments.insert(k.clone(), v.to_string());
                        }
                    }
                }
                match get_prompt(prompt_name, &arguments) {
                    Ok(result) => Some(ok_value(req_id, result)),
                    Err(msg) => Some(error_value(req_id, ERR_INVALID_PARAMS, &msg)),
                }
            }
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
    /// until EOF. Lines exceeding [`MAX_STDIN_LINE_BYTES`] are rejected with a
    /// JSON-RPC invalid-request error without unbounded memory growth.
    pub fn serve_io<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> io::Result<()> {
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

const MAX_STDIN_LINE_BYTES: u64 = 4 * 1024 * 1024;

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

        // 4. tools/list -> all 18 tools
        let list = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        );
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 18);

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
        assert_eq!(sj["variants"].as_array().unwrap().len(), 13);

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
        assert_eq!(gj["variants"].as_array().unwrap().len(), 22);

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

    static WORKFLOWS_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct WorkflowsDirGuard {
        prev: Option<std::ffi::OsString>,
    }

    impl WorkflowsDirGuard {
        fn set(dir: &std::path::Path) -> Self {
            let prev = std::env::var_os(vpaint_headless::ENV_WORKFLOWS_DIR);
            // SAFETY: serialized via WORKFLOWS_ENV_LOCK in tests.
            unsafe {
                std::env::set_var(vpaint_headless::ENV_WORKFLOWS_DIR, dir);
            }
            Self { prev }
        }
    }

    impl Drop for WorkflowsDirGuard {
        fn drop(&mut self) {
            // SAFETY: serialized via WORKFLOWS_ENV_LOCK in tests.
            unsafe {
                match &self.prev {
                    Some(v) => std::env::set_var(vpaint_headless::ENV_WORKFLOWS_DIR, v),
                    None => std::env::remove_var(vpaint_headless::ENV_WORKFLOWS_DIR),
                }
            }
        }
    }

    #[test]
    fn prompts_list_and_get_include_builtins_and_dynamic_workchains() {
        let _lock = WORKFLOWS_ENV_LOCK.lock().unwrap();
        let wf_dir = temp_dir("prompts_workflows");
        let _guard = WorkflowsDirGuard::set(&wf_dir);

        let wf = vpaint_headless::Workflow {
            version: vpaint_headless::WORKFLOW_VERSION,
            id: "warm_invert".to_owned(),
            name: "Warm Invert".to_owned(),
            description: "Invert then slight blur".to_owned(),
            folder: None,
            effects: vec![json!("invert"), json!({"gaussian_blur": {"radius": 1.0}})],
        };
        vpaint_headless::save_workflow(&wf_dir, &wf).unwrap();

        let mut server = McpServer::new();

        // initialize advertises both tools and prompts
        let init = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        );
        assert!(init["result"]["capabilities"]["prompts"].is_object());
        assert!(init["result"]["capabilities"]["tools"].is_object());

        // prompts/list includes 4 built-ins + workflow:warm_invert
        let plist = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "prompts/list" }),
        );
        let prompts = plist["result"]["prompts"].as_array().unwrap();
        let names: Vec<&str> = prompts.iter().filter_map(|p| p["name"].as_str()).collect();
        assert!(names.contains(&"anime_upscale_and_cutout"));
        assert!(names.contains(&"portrait_background_blur"));
        assert!(names.contains(&"stylize_explore"));
        assert!(names.contains(&"product_clean_background"));
        assert!(names.contains(&"workflow:warm_invert"));

        // prompts/get on built-in prompt with optional args
        let pget_builtin = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "prompts/get",
                "params": {
                    "name": "stylize_explore",
                    "arguments": { "input_path": "photo.png", "output_path": "out.png" }
                }
            }),
        );
        let text = pget_builtin["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("photo.png"));
        assert!(text.contains("out.png"));
        assert!(text.contains("preview_gallery"));

        // prompts/get on dynamic user Workchain
        let pget_wf = call(
            &mut server,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "prompts/get",
                "params": {
                    "name": "workflow:warm_invert",
                    "arguments": { "input_path": "/tmp/in" }
                }
            }),
        );
        let wf_text = pget_wf["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(wf_text.contains("Warm Invert"));
        assert!(wf_text.contains("batch_apply"));
        assert!(wf_text.contains("gaussian_blur"));

        // list_workflows tool returns the saved Workchain
        let lwf = call_tool(&mut server, 5, "list_workflows", json!({}));
        assert!(lwf["result"].get("isError").is_none());
        let lwf_json = tool_json(&lwf);
        assert_eq!(lwf_json["count"], 1);
        assert_eq!(lwf_json["workflows"][0]["id"], "warm_invert");
        assert_eq!(lwf_json["workflows"][0]["step_count"], 2);

        let _ = fs::remove_dir_all(&wf_dir);
    }

    #[test]
    fn batch_apply_supports_workflow_session_and_resilience_on_corrupt_file() {
        let _lock = WORKFLOWS_ENV_LOCK.lock().unwrap();
        let root = temp_dir("batch_apply");
        let wf_dir = root.join("workflows");
        let in_dir = root.join("in");
        let out_wf = root.join("out_wf");
        let out_sess = root.join("out_sess");
        fs::create_dir_all(&in_dir).unwrap();
        let _guard = WorkflowsDirGuard::set(&wf_dir);

        let wf = vpaint_headless::Workflow {
            version: vpaint_headless::WORKFLOW_VERSION,
            id: "invert_it".to_owned(),
            name: "Invert It".to_owned(),
            description: "Simple invert".to_owned(),
            folder: None,
            effects: vec![json!("invert")],
        };
        vpaint_headless::save_workflow(&wf_dir, &wf).unwrap();

        // Create two valid PNGs + one corrupt PNG in input_dir.
        let p1 = in_dir.join("a.png");
        let p2 = in_dir.join("b.png");
        let p3 = in_dir.join("corrupt.png");
        let s1 = Surface::new(16, 12, Rgba8::new(10, 20, 30, 255));
        let s2 = Surface::new(20, 14, Rgba8::new(200, 150, 100, 255));
        vpaint_io::save_image(&Document::from_surface(s1, "a"), &p1).unwrap();
        vpaint_io::save_image(&Document::from_surface(s2, "b"), &p2).unwrap();
        fs::write(&p3, b"not a valid png file").unwrap();

        let mut server = McpServer::new();

        // 1. Folder batch using saved workflow — 2 succeed, 1 corrupt fails without aborting.
        let batch_wf = call_tool(
            &mut server,
            1,
            "batch_apply",
            json!({
                "input_dir": in_dir.to_string_lossy(),
                "output_dir": out_wf.to_string_lossy(),
                "workflow": "invert_it",
                "suffix": "_inv",
                "device": "cpu"
            }),
        );
        assert!(batch_wf["result"].get("isError").is_none());
        let bj = tool_json(&batch_wf);
        assert_eq!(bj["total"], 3);
        assert_eq!(bj["succeeded"], 2);
        assert_eq!(bj["failed"], 1);
        assert!(out_wf.join("a_inv.png").is_file());
        assert!(out_wf.join("b_inv.png").is_file());
        // Verify pixel actually inverted (10 -> 245)
        let out_a = vpaint_io::load_image(&out_wf.join("a_inv.png")).unwrap();
        let px = out_a.layers()[0].surface.pixels()[0];
        assert_eq!(px.r, 245);
        assert_eq!(px.g, 235);
        assert_eq!(px.b, 225);

        // 2. Batch using an open session's committed steps.
        let opened = call_tool(
            &mut server,
            2,
            "session_open",
            json!({ "path": p1.to_string_lossy(), "device": "cpu" }),
        );
        let sid = tool_json(&opened)["session_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let applied = call_tool(
            &mut server,
            3,
            "apply_step",
            json!({ "session_id": sid, "step": "invert" }),
        );
        assert!(applied["result"].get("isError").is_none());

        let batch_sess = call_tool(
            &mut server,
            4,
            "batch_apply",
            json!({
                "inputs": [p1.to_string_lossy(), p2.to_string_lossy()],
                "output_dir": out_sess.to_string_lossy(),
                "output_format": "webp",
                "session_id": sid,
                "device": "cpu"
            }),
        );
        assert!(batch_sess["result"].get("isError").is_none());
        let sj = tool_json(&batch_sess);
        assert_eq!(sj["total"], 2);
        assert_eq!(sj["succeeded"], 2);
        assert_eq!(sj["failed"], 0);
        assert!(out_sess.join("a.webp").is_file());
        assert!(out_sess.join("b.webp").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn session_create_draw_undo_and_export() {
        let dir = temp_dir("create-draw");
        let out_png = dir.join("drawn.png");
        let mut server = McpServer::new();

        // 1. session_create with transparent canvas + grid overlay.
        let created = call_tool(
            &mut server,
            1,
            "session_create",
            json!({
                "width": 64,
                "height": 64,
                "device": "cpu",
                "grid_overlay": true
            }),
        );
        assert!(created["result"].get("isError").is_none(), "{created}");
        assert_eq!(created["result"]["content"][0]["type"], "image");
        let cj = tool_json(&created);
        let sid = cj["session_id"].as_str().unwrap().to_owned();
        assert_eq!(cj["width"], 64);
        assert_eq!(cj["height"], 64);
        assert_eq!(cj["background"], json!([0, 0, 0, 0]));
        assert_eq!(cj["grid_overlay"], true);

        // 2. draw batch exercising all 10 primitives.
        let drawn = call_tool(
            &mut server,
            2,
            "draw",
            json!({
                "session_id": sid,
                "ops": [
                    {
                        "op": "gradient",
                        "kind": "linear",
                        "x0": 0, "y0": 0, "x1": 63, "y1": 0,
                        "start_color": [20, 30, 60, 255],
                        "end_color": [80, 120, 200, 255]
                    },
                    {
                        "op": "rect",
                        "x": 4, "y": 4, "width": 20, "height": 16,
                        "fill": [220, 40, 40, 255],
                        "stroke": [255, 255, 255, 255],
                        "stroke_width": 2.0
                    },
                    {
                        "op": "rounded_rect",
                        "x": 30, "y": 4, "width": 26, "height": 18,
                        "radius": 5.0,
                        "fill": [40, 200, 90, 255]
                    },
                    {
                        "op": "ellipse",
                        "cx": 16, "cy": 44, "rx": 10, "ry": 8,
                        "fill": [40, 110, 250, 255]
                    },
                    {
                        "op": "polygon",
                        "points": [[36, 30], [58, 34], [48, 56]],
                        "fill": [240, 140, 200, 255],
                        "stroke": [255, 255, 255, 255],
                        "stroke_width": 1.5
                    },
                    {
                        "op": "line",
                        "x0": 2, "y0": 60, "x1": 61, "y1": 60,
                        "color": [255, 255, 0, 255],
                        "width": 2.0
                    },
                    {
                        "op": "curve",
                        "x0": 4, "y0": 28, "cx": 32, "cy": 14, "x1": 60, "y1": 28,
                        "color": [255, 180, 0, 255],
                        "width": 2.0
                    },
                    {
                        "op": "brush_stroke",
                        "points": [[8, 32], [18, 34], [24, 32]],
                        "color": [255, 255, 255, 255],
                        "radius": 2.5,
                        "hardness": 1.0
                    },
                    {
                        "op": "flood_fill",
                        "x": 12, "y": 10,
                        "color": [255, 128, 0, 255],
                        "tolerance": 8,
                        "contiguous": true
                    },
                    {
                        "op": "eraser_stroke",
                        "points": [[42, 12], [46, 12]],
                        "radius": 2.0,
                        "hardness": 1.0,
                        "opacity": 1.0
                    }
                ]
            }),
        );
        assert!(drawn["result"].get("isError").is_none(), "{drawn}");
        assert_eq!(drawn["result"]["content"][0]["type"], "image");
        let dj = tool_json(&drawn);
        assert_eq!(dj["ops_applied"], 10);
        assert_eq!(dj["applied_steps"], 1);
        assert_eq!(dj["mask_used"], false);

        let cur = server.sessions.get(&sid).unwrap().current_surface();
        // Flood fill turned rect interior orange.
        assert_eq!(
            cur.get(vpaint_core::geom::Point::new(12, 10)).unwrap(),
            Rgba8::new(255, 128, 0, 255)
        );
        // Eraser cleared alpha at (42, 12).
        assert_eq!(cur.get(vpaint_core::geom::Point::new(42, 12)).unwrap().a, 0);

        // 3. Export blank-origin session without overwrite issues.
        let exp = call_tool(
            &mut server,
            3,
            "export_image",
            json!({ "session_id": sid, "output_path": out_png.to_string_lossy() }),
        );
        assert!(exp["result"].get("isError").is_none(), "{exp}");
        assert!(out_png.is_file());

        // 4. Undo reverts the entire batch back to transparent canvas.
        let undone = call_tool(&mut server, 4, "undo", json!({ "session_id": sid }));
        assert_eq!(tool_json(&undone)["undone"], true);
        assert_eq!(tool_json(&undone)["applied_steps"], 0);
        let reverted = server.sessions.get(&sid).unwrap().current_surface();
        assert_eq!(
            reverted.get(vpaint_core::geom::Point::new(12, 10)).unwrap(),
            Rgba8::TRANSPARENT
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn polygon_magic_wand_and_selection_edit_workflow() {
        let mut server = McpServer::new();

        // Create 64x64 solid dark canvas and paint two red squares.
        let created = call_tool(
            &mut server,
            1,
            "session_create",
            json!({
                "width": 64,
                "height": 64,
                "background": [20, 30, 50, 255],
                "device": "cpu"
            }),
        );
        let sid = tool_json(&created)["session_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let _ = call_tool(
            &mut server,
            2,
            "draw",
            json!({
                "session_id": sid,
                "ops": [
                    { "op": "rect", "x": 8, "y": 8, "width": 16, "height": 16, "fill": [240, 20, 20, 255] },
                    { "op": "rect", "x": 40, "y": 8, "width": 16, "height": 16, "fill": [240, 20, 20, 255] }
                ]
            }),
        );

        // selection_edit without active mask returns actionable error.
        let no_mask = call_tool(
            &mut server,
            3,
            "selection_edit",
            json!({ "session_id": sid, "op": "clear_masked" }),
        );
        assert_eq!(no_mask["result"]["isError"], true);

        // set_mask polygon.
        let poly = call_tool(
            &mut server,
            4,
            "set_mask",
            json!({
                "session_id": sid,
                "mode": "polygon",
                "points": [[6, 6], [26, 6], [26, 26], [6, 26]]
            }),
        );
        assert!(poly["result"].get("isError").is_none(), "{poly}");
        assert_eq!(tool_json(&poly)["has_mask"], true);
        assert!(tool_json(&poly)["masked_pct"].as_f64().unwrap() > 0.0);

        // set_mask magic_wand on first red square (contiguous=true).
        let wand = call_tool(
            &mut server,
            5,
            "set_mask",
            json!({
                "session_id": sid,
                "mode": "magic_wand",
                "x": 12,
                "y": 12,
                "tolerance": 16,
                "contiguous": true
            }),
        );
        assert!(wand["result"].get("isError").is_none(), "{wand}");
        // 16*16 / (64*64) = 6.25%
        assert_eq!(tool_json(&wand)["masked_pct"], 6.25);

        // 1. fill_masked with solid color.
        let fill_col = call_tool(
            &mut server,
            6,
            "selection_edit",
            json!({
                "session_id": sid,
                "op": "fill_masked",
                "color": [0, 220, 100, 255]
            }),
        );
        assert!(fill_col["result"].get("isError").is_none(), "{fill_col}");
        assert_eq!(
            server
                .sessions
                .get(&sid)
                .unwrap()
                .current_surface()
                .get(vpaint_core::geom::Point::new(12, 12))
                .unwrap(),
            Rgba8::new(0, 220, 100, 255)
        );

        // 2. fill_masked with content_aware.
        let fill_ca = call_tool(
            &mut server,
            7,
            "selection_edit",
            json!({
                "session_id": sid,
                "op": "fill_masked",
                "content_aware": true
            }),
        );
        assert!(fill_ca["result"].get("isError").is_none(), "{fill_ca}");
        assert_ne!(
            server
                .sessions
                .get(&sid)
                .unwrap()
                .current_surface()
                .get(vpaint_core::geom::Point::new(12, 12))
                .unwrap(),
            Rgba8::new(0, 220, 100, 255)
        );

        // Undo both fills to restore red square.
        let _ = call_tool(&mut server, 8, "undo", json!({ "session_id": sid }));
        let _ = call_tool(&mut server, 9, "undo", json!({ "session_id": sid }));

        // 3. clear_masked erases inside mask to transparent.
        let cleared = call_tool(
            &mut server,
            10,
            "selection_edit",
            json!({ "session_id": sid, "op": "clear_masked" }),
        );
        assert!(cleared["result"].get("isError").is_none(), "{cleared}");
        assert_eq!(
            server
                .sessions
                .get(&sid)
                .unwrap()
                .current_surface()
                .get(vpaint_core::geom::Point::new(12, 12))
                .unwrap()
                .a,
            0
        );
        let _ = call_tool(&mut server, 11, "undo", json!({ "session_id": sid }));

        // 4. move_selection moves red square down by 24px and shifts active_mask.
        let moved = call_tool(
            &mut server,
            12,
            "selection_edit",
            json!({
                "session_id": sid,
                "op": "move_selection",
                "dx": 0,
                "dy": 24,
                "fill_hole": "transparent"
            }),
        );
        assert!(moved["result"].get("isError").is_none(), "{moved}");
        {
            let sess = server.sessions.get(&sid).unwrap();
            assert_eq!(
                sess.current_surface()
                    .get(vpaint_core::geom::Point::new(12, 12))
                    .unwrap()
                    .a,
                0
            );
            assert_eq!(
                sess.current_surface()
                    .get(vpaint_core::geom::Point::new(12, 36))
                    .unwrap(),
                Rgba8::new(240, 20, 20, 255)
            );
            assert_eq!(
                sess.active_mask
                    .as_ref()
                    .unwrap()
                    .coverage(vpaint_core::geom::Point::new(12, 36)),
                255
            );
        }

        // 5. extract_cutout without trim keeps 64x64 canvas.
        let cut_full = call_tool(
            &mut server,
            13,
            "selection_edit",
            json!({
                "session_id": sid,
                "op": "extract_cutout",
                "trim_transparent": false
            }),
        );
        assert!(cut_full["result"].get("isError").is_none(), "{cut_full}");
        assert_eq!(tool_json(&cut_full)["width"], 64);
        assert_eq!(tool_json(&cut_full)["height"], 64);
        assert_eq!(tool_json(&cut_full)["mask_cleared"], false);
        assert_eq!(
            server
                .sessions
                .get(&sid)
                .unwrap()
                .current_surface()
                .get(vpaint_core::geom::Point::new(0, 0))
                .unwrap()
                .a,
            0
        );

        // 6. extract_cutout with trim_transparent=true and padding=2 -> 20x20 sprite & clears mask!
        let cut_trim = call_tool(
            &mut server,
            14,
            "selection_edit",
            json!({
                "session_id": sid,
                "op": "extract_cutout",
                "trim_transparent": true,
                "padding": 2
            }),
        );
        assert!(cut_trim["result"].get("isError").is_none(), "{cut_trim}");
        let tj = tool_json(&cut_trim);
        assert_eq!(tj["width"], 20);
        assert_eq!(tj["height"], 20);
        assert_eq!(tj["trimmed"], true);
        assert_eq!(tj["mask_cleared"], true);
        assert_eq!(tj["has_mask"], false);
    }

    #[test]
    fn mcp_safety_mask_undo_and_consistency_regressions() {
        let mut server = McpServer::new();

        // 1. list_effects filters out internal mobilesam-decoder from segment models.
        let list_resp = call_tool(
            &mut server,
            1,
            "list_effects",
            json!({ "query": "segment", "include_ai": true }),
        );
        let list_val = tool_json(&list_resp);
        let seg_entry = list_val["ai"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["effect"] == "segment")
            .expect("segment entry");
        let seg_ids: Vec<&str> = seg_entry["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert!(
            !seg_ids.contains(&"mobilesam-decoder"),
            "mobilesam-decoder should be filtered out: {seg_ids:?}"
        );

        // 2. Built-in prompts use valid model/effect IDs.
        let anime_prompt =
            crate::prompts::get_prompt_in_dir("anime_upscale_and_cutout", &HashMap::new(), None)
                .unwrap();
        let anime_text = anime_prompt["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(anime_text.contains("realesrgan-x4-anime"));
        assert!(!anime_text.contains("realesrgan-x4plus-anime"));
        assert!(!anime_text.contains("unsharp_mask"));

        let stylize_prompt =
            crate::prompts::get_prompt_in_dir("stylize_explore", &HashMap::new(), None).unwrap();
        let stylize_text = stylize_prompt["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(stylize_text.contains("`noise`"));
        assert!(!stylize_text.contains("`grain`"));

        // 3. Create session, test composite OOM guard, mask clear on flip/rotate + restore on undo, and apply_step has_mask.
        let create_resp = call_tool(
            &mut server,
            2,
            "session_create",
            json!({
                "width": 32,
                "height": 32,
                "background": [80, 100, 120, 255],
                "device": "cpu"
            }),
        );
        let sid = tool_json(&create_resp)["session_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let oom_dim = call_tool(
            &mut server,
            3,
            "composite",
            json!({
                "session_id": sid,
                "color": [255, 0, 0, 255],
                "width": 16385,
                "height": 16
            }),
        );
        assert_eq!(oom_dim["result"]["isError"], true);

        let oom_bytes = call_tool(
            &mut server,
            4,
            "composite",
            json!({
                "session_id": sid,
                "color": [255, 0, 0, 255],
                "width": 16384,
                "height": 16384
            }),
        );
        assert_eq!(oom_bytes["result"]["isError"], true);

        // Set mask, apply step (check has_mask), flip (clears mask), undo (restores mask!).
        let mask_resp = call_tool(
            &mut server,
            5,
            "set_mask",
            json!({
                "session_id": sid,
                "mode": "rect",
                "x": 0, "y": 0, "width": 16, "height": 32
            }),
        );
        assert!(mask_resp["result"].get("isError").is_none());

        let step_resp = call_tool(
            &mut server,
            6,
            "apply_step",
            json!({
                "session_id": sid,
                "step": "invert"
            }),
        );
        assert_eq!(tool_json(&step_resp)["has_mask"], true);

        let flip_resp = call_tool(
            &mut server,
            7,
            "transform",
            json!({
                "session_id": sid,
                "op": "flip",
                "axis": "horizontal"
            }),
        );
        assert_eq!(tool_json(&flip_resp)["mask_cleared"], true);
        assert!(server.sessions.get(&sid).unwrap().active_mask().is_none());

        let undo_flip = call_tool(&mut server, 8, "undo", json!({ "session_id": sid }));
        assert_eq!(tool_json(&undo_flip)["has_mask"], true);
        assert!(server.sessions.get(&sid).unwrap().active_mask().is_some());

        // Rotate 180 (same dimensions!) must also clear mask, and undo restores it.
        let rot_resp = call_tool(
            &mut server,
            9,
            "transform",
            json!({
                "session_id": sid,
                "op": "rotate",
                "degrees": 180
            }),
        );
        assert_eq!(tool_json(&rot_resp)["mask_cleared"], true);
        assert!(server.sessions.get(&sid).unwrap().active_mask().is_none());

        let undo_rot = call_tool(&mut server, 10, "undo", json!({ "session_id": sid }));
        assert_eq!(tool_json(&undo_rot)["has_mask"], true);

        // 4. preview_gallery(category: "all") does not cache >24 full-res surfaces in last_sweep.
        let gal_all = call_tool(
            &mut server,
            11,
            "preview_gallery",
            json!({
                "category": "all",
                "session_id": sid,
                "tile_size": 128
            }),
        );
        assert!(gal_all["result"].get("isError").is_none(), "{gal_all}");
        assert_eq!(tool_json(&gal_all)["cached_for_apply_step"], false);
        assert!(server.sessions.get(&sid).unwrap().last_sweep.is_empty());

        // 5. batch_apply suffix traversal, pre-existing file protection, and intra-batch collision.
        let root = temp_dir("batch_safety");
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        let out_dir = dir_a.join("out");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&out_dir).unwrap();

        let img_a = dir_a.join("pic.png");
        let img_b = dir_b.join("pic.png");
        write_test_png(&img_a);
        write_test_png(&img_b);

        // Invalid suffix rejected.
        let bad_suffix = call_tool(
            &mut server,
            12,
            "batch_apply",
            json!({
                "inputs": [img_a.display().to_string()],
                "output_dir": out_dir.display().to_string(),
                "suffix": "../escape",
                "steps": ["invert"],
                "device": "cpu"
            }),
        );
        assert_eq!(bad_suffix["result"]["isError"], true);

        // Intra-batch collision: dir_a/pic.png and dir_b/pic.png both write out_dir/pic.png.
        let collide = call_tool(
            &mut server,
            13,
            "batch_apply",
            json!({
                "inputs": [img_a.display().to_string(), img_b.display().to_string()],
                "output_dir": out_dir.display().to_string(),
                "steps": ["invert"],
                "device": "cpu"
            }),
        );
        let cj = tool_json(&collide);
        assert_eq!(cj["succeeded"], 1);
        assert_eq!(cj["failed"], 1);
        assert!(
            cj["results"][1]["error"]
                .as_str()
                .unwrap()
                .contains("collision")
        );

        // Pre-existing out_dir/pic.png refused when overwrite=false.
        let preexisting = call_tool(
            &mut server,
            14,
            "batch_apply",
            json!({
                "inputs": [img_a.display().to_string()],
                "output_dir": out_dir.display().to_string(),
                "steps": ["invert"],
                "overwrite": false,
                "device": "cpu"
            }),
        );
        let pj = tool_json(&preexisting);
        assert_eq!(pj["succeeded"], 0);
        assert_eq!(pj["failed"], 1);
        assert!(
            pj["results"][0]["error"]
                .as_str()
                .unwrap()
                .contains("refusing to overwrite")
        );

        // Recursive scan of dir_a skips out_dir inside dir_a (so only 1 file processed, not out/pic.png).
        let rec = call_tool(
            &mut server,
            15,
            "batch_apply",
            json!({
                "input_dir": dir_a.display().to_string(),
                "output_dir": out_dir.display().to_string(),
                "recursive": true,
                "overwrite": true,
                "steps": ["invert"],
                "device": "cpu"
            }),
        );
        let rj = tool_json(&rec);
        assert_eq!(rj["total"], 1);
        assert_eq!(rj["succeeded"], 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn set_mask_morphology_combine_and_smart_select_validation() {
        let mut server = McpServer::new();
        let created = call_tool(
            &mut server,
            1,
            "session_create",
            json!({ "width": 40, "height": 40, "background": [0, 0, 0, 255], "device": "cpu" }),
        );
        let sid = tool_json(&created)["session_id"]
            .as_str()
            .unwrap()
            .to_owned();

        // Morphology without an active mask returns an error.
        for mode in ["grow", "shrink", "border", "smooth"] {
            let err = call_tool(
                &mut server,
                2,
                "set_mask",
                json!({ "session_id": sid, "mode": mode }),
            );
            assert_eq!(err["result"]["isError"], true, "expected error for {mode}");
        }

        // Base rect 10x10 at (10,10) -> 100/1600 = 6.25%.
        let base = call_tool(
            &mut server,
            3,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 10, "y": 10, "width": 10, "height": 10 }),
        );
        assert!(base["result"].get("isError").is_none(), "{base}");
        assert_eq!(tool_json(&base)["masked_pct"], 6.25);

        // Add disjoint 10x10 at (24,10) -> 200/1600 = 12.5%.
        let added = call_tool(
            &mut server,
            4,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 24, "y": 10, "width": 10, "height": 10, "combine": "add" }),
        );
        assert!(added["result"].get("isError").is_none(), "{added}");
        assert_eq!(tool_json(&added)["masked_pct"], 12.5);

        // Subtract second rect -> back to 6.25%.
        let sub = call_tool(
            &mut server,
            5,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 24, "y": 10, "width": 10, "height": 10, "combine": "subtract" }),
        );
        assert!(sub["result"].get("isError").is_none(), "{sub}");
        assert_eq!(tool_json(&sub)["masked_pct"], 6.25);

        // Intersect with half-overlapping rect (15,10,10,10) -> 5x10 = 50/1600 = 3.13%.
        let inter = call_tool(
            &mut server,
            6,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 15, "y": 10, "width": 10, "height": 10, "combine": "intersect" }),
        );
        assert!(inter["result"].get("isError").is_none(), "{inter}");
        let inter_pct = tool_json(&inter)["masked_pct"].as_f64().unwrap();
        assert!((inter_pct - 3.13).abs() < 0.05, "got {inter_pct}");

        // XOR with same rect -> 0%.
        let xored = call_tool(
            &mut server,
            7,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 15, "y": 10, "width": 5, "height": 10, "combine": "xor" }),
        );
        assert!(xored["result"].get("isError").is_none(), "{xored}");
        assert_eq!(tool_json(&xored)["masked_pct"], 0.0);

        // Reset to 10x10 rect and test grow, shrink, border, smooth.
        let _ = call_tool(
            &mut server,
            8,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 15, "y": 15, "width": 10, "height": 10 }),
        );
        let grown = call_tool(
            &mut server,
            9,
            "set_mask",
            json!({ "session_id": sid, "mode": "grow", "radius": 2 }),
        );
        assert!(grown["result"].get("isError").is_none(), "{grown}");
        let grown_pct = tool_json(&grown)["masked_pct"].as_f64().unwrap();
        assert!(grown_pct > 6.25, "grow should increase area, got {grown_pct}");

        let shrunk = call_tool(
            &mut server,
            10,
            "set_mask",
            json!({ "session_id": sid, "mode": "shrink", "radius": 2 }),
        );
        assert!(shrunk["result"].get("isError").is_none(), "{shrunk}");
        let shrunk_pct = tool_json(&shrunk)["masked_pct"].as_f64().unwrap();
        assert!(shrunk_pct < grown_pct, "shrink should decrease area, got {shrunk_pct}");

        let bordered = call_tool(
            &mut server,
            11,
            "set_mask",
            json!({ "session_id": sid, "mode": "border", "width": 2 }),
        );
        assert!(bordered["result"].get("isError").is_none(), "{bordered}");
        let border_pct = tool_json(&bordered)["masked_pct"].as_f64().unwrap();
        assert!(border_pct > 0.0 && border_pct < 20.0, "border got {border_pct}");

        let smoothed = call_tool(
            &mut server,
            12,
            "set_mask",
            json!({ "session_id": sid, "mode": "smooth", "radius": 1 }),
        );
        assert!(smoothed["result"].get("isError").is_none(), "{smoothed}");

        // segment / smart_select prompt & combine validation.
        let missing_prompt = call_tool(
            &mut server,
            13,
            "set_mask",
            json!({ "session_id": sid, "mode": "smart_select" }),
        );
        assert_eq!(missing_prompt["result"]["isError"], true);

        let bad_label = call_tool(
            &mut server,
            14,
            "set_mask",
            json!({ "session_id": sid, "mode": "segment", "points": [[10, 10, 5]] }),
        );
        assert_eq!(bad_label["result"]["isError"], true);

        let bad_box = call_tool(
            &mut server,
            15,
            "set_mask",
            json!({ "session_id": sid, "mode": "smart_select", "box": [10, 10, 10, 20] }),
        );
        assert_eq!(bad_box["result"]["isError"], true);

        let bad_combine = call_tool(
            &mut server,
            16,
            "set_mask",
            json!({ "session_id": sid, "mode": "rect", "x": 0, "y": 0, "width": 5, "height": 5, "combine": "multiply" }),
        );
        assert_eq!(bad_combine["result"]["isError"], true);
    }
}
