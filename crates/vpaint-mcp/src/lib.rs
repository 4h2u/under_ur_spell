//! Headless MCP (Model Context Protocol) server for 4nd3r_4r_sp3ll.
//!
//! Exposes 4nd3r_4r_sp3ll's classical (`vpaint-core` / `vpaint-gpu`) and AI
//! sidecar (`vpaint-ai` / `vpaint-headless`) pipelines to Vision-LLMs over
//! newline-delimited JSON-RPC 2.0 on `stdio`.
//!
//! Zero GUI dependencies (`egui` / `eframe` / `vpaint-app`): runs without a
//! window or display server. All diagnostics go strictly to `stderr`.

#![recursion_limit = "256"]

pub mod contact_sheet;
pub mod draw_ops;
pub mod gallery;
pub mod image_ops;
pub mod live;
pub mod mask_ops;
pub mod metrics;
pub mod prompts;
pub mod protocol;
pub mod session;
pub mod tools;

pub use gallery::{GALLERY_CATEGORIES, category_presets, synthetic_reference_surface};

pub use contact_sheet::{
    CheckerboardMode, CompareMode, ContactTile, CropRect, compose_before_after,
    compose_before_after_with_grid, compose_contact_sheet, draw_coordinate_grid,
    encode_surface_png_base64,
};
pub use metrics::{
    ColorPaletteEntry, ColorSampleReport, ImageMetrics, SamplePointRequest, SampledPoint,
    compute_metrics, sample_surface_colors,
};
pub use protocol::{McpServer, PROTOCOL_VERSION, run_stdio};
pub use session::{Checkpoint, Session, SessionStore};
