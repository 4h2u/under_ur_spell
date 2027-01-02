use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

#[test]
fn vpaint_mcp_cli_flag_serves_jsonrpc_without_display() {
    let bin = env!("CARGO_BIN_EXE_vpaint");
    let mut child = Command::new(bin)
        .arg("--mcp")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn vpaint --mcp");

    {
        let stdin = child.stdin.as_mut().expect("stdin");
        let messages = [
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
                "method": "tools/list"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "list_effects",
                    "arguments": { "query": "invert", "limit": 5 }
                }
            }),
        ];
        for msg in messages {
            writeln!(stdin, "{msg}").unwrap();
        }
    }

    let output = child.wait_with_output().expect("wait vpaint --mcp");
    assert!(
        output.status.success(),
        "vpaint --mcp exited with {:?}; stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let lines: Vec<&str> = stdout.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        3,
        "expected 3 JSON-RPC responses, got: {stdout}"
    );

    let r1: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(r1["id"], 1);
    assert_eq!(r1["result"]["serverInfo"]["name"], "vpaint-mcp");

    let r2: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(r2["id"], 2);
    assert_eq!(r2["result"]["tools"].as_array().unwrap().len(), 18);

    let r3: Value = serde_json::from_str(lines[2]).unwrap();
    assert_eq!(r3["id"], 3);
    assert!(r3["result"].get("isError").is_none());
    let text = r3["result"]["content"][0]["text"].as_str().unwrap();
    let data: Value = serde_json::from_str(text).unwrap();
    assert!(data["classical_count"].as_u64().unwrap() >= 1);
}

#[test]
fn vpaint_mcp_live_cli_flag_serves_jsonrpc_without_display() {
    let bin = env!("CARGO_BIN_EXE_vpaint");
    let missing_sock = std::env::temp_dir().join(format!(
        "vpaint-cli-live-missing-{}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&missing_sock);

    let mut child = Command::new(bin)
        .arg("--mcp-live")
        .env("VPAINT_LIVE_SOCKET", &missing_sock)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn vpaint --mcp-live");

    {
        let stdin = child.stdin.as_mut().expect("stdin");
        let messages = [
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
                "method": "tools/list"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "live_status",
                    "arguments": {}
                }
            }),
        ];
        for msg in messages {
            writeln!(stdin, "{msg}").unwrap();
        }
    }

    let output = child.wait_with_output().expect("wait vpaint --mcp-live");
    assert!(
        output.status.success(),
        "vpaint --mcp-live exited with {:?}; stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let lines: Vec<&str> = stdout.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        3,
        "expected 3 JSON-RPC responses, got: {stdout}"
    );

    let r1: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(r1["id"], 1);
    assert_eq!(r1["result"]["serverInfo"]["name"], "vpaint-mcp-live");

    let r2: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(r2["id"], 2);
    assert_eq!(r2["result"]["tools"].as_array().unwrap().len(), 11);

    let r3: Value = serde_json::from_str(lines[2]).unwrap();
    assert_eq!(r3["id"], 3);
    assert_eq!(r3["result"]["isError"], true);
    let err_text = r3["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        err_text.contains("Live MCP Bridge"),
        "expected actionable error message, got: {err_text}"
    );
}
