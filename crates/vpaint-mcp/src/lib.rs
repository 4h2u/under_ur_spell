//! Headless MCP (Model Context Protocol) server for Vulkan Paint.
//!
//! Exposes Vulkan Paint's classical (`vpaint-core` / `vpaint-gpu`) and AI
//! sidecar (`vpaint-ai` / `vpaint-headless`) pipelines to Vision-LLMs over
//! newline-delimited JSON-RPC 2.0 on `stdio`.
//!
//! Zero GUI dependencies (`egui` / `eframe` / `vpaint-app`): runs without a
//! window or display server. All diagnostics go strictly to `stderr`.

pub mod contact_sheet;
pub mod metrics;
pub mod protocol;
pub mod session;
pub mod tools;

pub use contact_sheet::{
    CheckerboardMode, CompareMode, ContactTile, CropRect, compose_before_after,
    compose_contact_sheet, encode_surface_png_base64,
};
pub use metrics::{ImageMetrics, compute_metrics};
pub use protocol::{McpServer, PROTOCOL_VERSION, run_stdio};
pub use session::{Session, SessionStore};
