//! Standalone `vpaint-mcp` stdio MCP server binary.

use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(vpaint_mcp::run_stdio())
}
