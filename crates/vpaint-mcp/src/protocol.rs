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
2) session_open to load an image; \
3) sweep_effect with 2..8 variants to visually compare labeled tiles (ORIG, V1..Vn) in one contact sheet (optionally with 1:1 crop); \
4) apply_step using variant_id (e.g. \"V2\") for zero-recompute commit; \
5) inspect_compare to verify before/after; \
6) export_image (optionally with recipe_path for reproducible `vpaint --headless`).";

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

        // 4. tools/list -> all 8 tools
        let list = call(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        );
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);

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
}
