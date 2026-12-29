//! Standalone `vpaint-mcp-live` stdio MCP server binary.

use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(vpaint_mcp::live::run_live_stdio())
}
