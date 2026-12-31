//! GPU compositor for under_ur_spell (`wgpu` 24, Vulkan backend on Linux).
//!
//! [`GpuEngine`] uploads the visible layers of a [`vpaint_core::Document`] into
//! `Rgba8Unorm` textures, composites them with a WGSL compute shader into
//! ping-pong accumulator textures and copies the result into an
//! `Rgba8UnormSrgb` display texture that egui/eframe can sample directly.
//!
//! The compute pass deliberately blends on the sRGB-encoded values (not linear
//! ones) so the GPU result matches the CPU reference in `vpaint_core`.

mod engine;
mod error;
pub mod offscreen;

pub use engine::{GpuEngine, OnionGhost, PartialUpload};
pub use error::GpuError;
pub use offscreen::{HeadlessAdapterInfo, HeadlessEngine, HeadlessGpuError, new_headless_engine};

#[cfg(test)]
mod headless;
