//! Window-less ("headless") GPU engine construction.
//!
//! [`new_headless_engine`] creates a `wgpu` instance, adapter and device without
//! any surface, so it works with `DISPLAY` and `WAYLAND_DISPLAY` unset (CLI
//! batch processing, CI, containers). It is used by the `vpaint --headless`
//! command and by this crate's own GPU tests.
//!
//! Backend selection mirrors the editor: Vulkan only on Linux/other Unix
//! (no silent OpenGL fallback), Vulkan or DX12 on Windows.

use std::fmt;
use std::sync::Arc;

use thiserror::Error;

use crate::{GpuEngine, GpuError};

/// Why a headless GPU engine could not be created.
#[derive(Debug, Error)]
pub enum HeadlessGpuError {
    /// `wgpu` enumerated no usable adapter for the requested backends.
    #[error(
        "no GPU adapter found for wgpu backends {backends} (headless, no surface); \
         check `vulkaninfo --summary` and that a Vulkan driver/ICD is installed"
    )]
    NoAdapter { backends: String },

    /// The adapter was found but `request_device` failed.
    #[error("GPU device creation failed on adapter `{adapter}`: {message}")]
    RequestDevice { adapter: String, message: String },

    /// The device exists but the compositor/effect pipelines could not be built.
    #[error("GPU engine initialisation failed on adapter `{adapter}`: {source}")]
    Engine {
        adapter: String,
        #[source]
        source: GpuError,
    },
}

/// Adapter description of a headless engine (for reports and logs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessAdapterInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub driver: String,
    pub driver_info: String,
}

impl fmt::Display for HeadlessAdapterInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} | backend {} | device_type {} | driver {} {}",
            self.name, self.backend, self.device_type, self.driver, self.driver_info
        )
    }
}

impl From<&wgpu::AdapterInfo> for HeadlessAdapterInfo {
    fn from(info: &wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            backend: info.backend.to_str().to_owned(),
            device_type: format!("{:?}", info.device_type),
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
        }
    }
}

/// A headless [`GpuEngine`] together with the adapter it runs on.
pub struct HeadlessEngine {
    pub engine: GpuEngine,
    pub adapter: HeadlessAdapterInfo,
}

impl fmt::Debug for HeadlessEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeadlessEngine")
            .field("adapter", &self.adapter)
            .finish_non_exhaustive()
    }
}

/// The `wgpu` backends used for headless engines (same policy as the editor).
pub fn headless_backends() -> wgpu::Backends {
    if cfg!(target_os = "windows") {
        wgpu::Backends::VULKAN | wgpu::Backends::DX12
    } else {
        wgpu::Backends::VULKAN
    }
}

/// Creates a [`GpuEngine`] without any window or display server.
///
/// Blocks on the adapter/device futures with `pollster`. Returns a descriptive
/// [`HeadlessGpuError`] when no adapter is available, device creation fails or
/// the engine's pipelines cannot be built; it never falls back to a CPU or
/// software path on its own (a software Vulkan driver such as lavapipe is a
/// regular adapter and is used if it is the only one).
pub fn new_headless_engine() -> Result<HeadlessEngine, HeadlessGpuError> {
    let backends = headless_backends();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends,
        ..Default::default()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
    }))
    .ok_or_else(|| HeadlessGpuError::NoAdapter {
        backends: format!("{backends:?}"),
    })?;

    let info = adapter.get_info();
    let adapter_info = HeadlessAdapterInfo::from(&info);

    let adapter_limits = adapter.limits();
    let mut required_limits =
        wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits.clone());
    required_limits.max_buffer_size = adapter_limits.max_buffer_size.min(1024 * 1024 * 1024);

    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("vpaint-gpu headless"),
            required_features: wgpu::Features::empty(),
            required_limits,
            memory_hints: wgpu::MemoryHints::Performance,
        },
        None,
    ))
    .map_err(|error| HeadlessGpuError::RequestDevice {
        adapter: adapter_info.name.clone(),
        message: error.to_string(),
    })?;

    let engine = GpuEngine::new(Arc::new(device), Arc::new(queue)).map_err(|source| {
        HeadlessGpuError::Engine {
            adapter: adapter_info.name.clone(),
            source,
        }
    })?;
    Ok(HeadlessEngine {
        engine,
        adapter: adapter_info,
    })
}
