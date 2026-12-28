//! Hardware zero-copy interop capability discovery and platform bridges.
//!
//! This crate uses safe `wgpu` 24 directly without linking `vulkan-sys` or raw
//! `libav*` C libraries. Hardware DMA-BUF descriptors are validated strictly and
//! reported through honest capability probes so software/fallback adapters (e.g.
//! llvmpipe, SwiftShader, or builds without a `wgpu-hal` `VK_EXT_external_memory_dma_buf`
//! hook) cleanly degrade to CPU staging upload.

use vpaint_video_media::{HwFrameHandle, HwInteropKind};

use crate::compositor::GpuError;

/// Discovered GPU backend and zero-copy video interoperability capabilities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InteropCapabilities {
    pub backend: wgpu::Backend,
    pub interop_kind: HwInteropKind,
    pub is_software_adapter: bool,
    pub adapter_name: String,
    pub supports_dmabuf_ext: bool,
    pub supports_rgba16f_storage: bool,
}

/// Inspects a [`wgpu::Adapter`] and reports honest zero-copy interop capabilities.
#[must_use]
pub fn query_interop_capabilities(adapter: &wgpu::Adapter) -> InteropCapabilities {
    let info = adapter.get_info();
    let lower_name = info.name.to_ascii_lowercase();
    let is_software_adapter = info.device_type == wgpu::DeviceType::Cpu
        || lower_name.contains("llvmpipe")
        || lower_name.contains("swiftshader")
        || lower_name.contains("lavapipe")
        || lower_name.contains("software");

    let supports_rgba16f_storage = adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba16Float)
        .allowed_usages
        .contains(wgpu::TextureUsages::STORAGE_BINDING);

    #[cfg(target_os = "linux")]
    let interop_kind = if info.backend == wgpu::Backend::Vulkan && !is_software_adapter {
        HwInteropKind::LinuxVulkanDmaBuf
    } else {
        HwInteropKind::CpuFallback
    };

    #[cfg(not(target_os = "linux"))]
    let interop_kind = HwInteropKind::CpuFallback;

    // Safe `wgpu` 24 does not expose raw `VkExternalMemoryHandleType` /
    // `VK_EXT_external_memory_dma_buf` import directly without `wgpu-hal` hooks.
    // Report `false` honestly until a raw Vulkan importer is wired up.
    let supports_dmabuf_ext = false;

    InteropCapabilities {
        backend: info.backend,
        interop_kind,
        is_software_adapter,
        adapter_name: info.name,
        supports_dmabuf_ext,
        supports_rgba16f_storage,
    }
}

/// Trait abstracting platform-specific zero-copy hardware frame imports into `wgpu::Texture`.
pub trait ZeroCopyImport: Send + Sync {
    /// Returns the discovered interop capabilities for this bridge.
    fn capabilities(&self) -> &InteropCapabilities;

    /// Returns `true` if `handle` can be imported directly without a CPU copy.
    fn can_import(&self, handle: &HwFrameHandle) -> bool;

    /// Attempts to import a validated hardware frame handle into a `wgpu::Texture`.
    fn import_handle(
        &self,
        device: &wgpu::Device,
        handle: &HwFrameHandle,
    ) -> Result<wgpu::Texture, GpuError>;
}

/// Linux Vulkan DMA-BUF import bridge.
///
/// Validates [`vpaint_video_media::DmaBufDescriptor`] fields and honestly reports
/// [`GpuError::InteropUnsupported`] when raw `VK_EXT_external_memory_dma_buf` /
/// `wgpu-hal` import is unavailable (such as on llvmpipe or safe-wgpu-only builds).
#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
pub struct LinuxVulkanInteropBridge {
    capabilities: InteropCapabilities,
}

#[cfg(target_os = "linux")]
impl LinuxVulkanInteropBridge {
    /// Constructs a bridge by querying capabilities from `adapter`.
    #[must_use]
    pub fn new(adapter: &wgpu::Adapter) -> Self {
        Self {
            capabilities: query_interop_capabilities(adapter),
        }
    }

    /// Constructs a bridge from pre-queried [`InteropCapabilities`].
    #[must_use]
    pub fn from_capabilities(capabilities: InteropCapabilities) -> Self {
        Self { capabilities }
    }
}

#[cfg(target_os = "linux")]
impl ZeroCopyImport for LinuxVulkanInteropBridge {
    fn capabilities(&self) -> &InteropCapabilities {
        &self.capabilities
    }

    fn can_import(&self, handle: &HwFrameHandle) -> bool {
        matches!(handle, HwFrameHandle::LinuxDmaBuf(_))
            && handle.validate().is_ok()
            && self.capabilities.interop_kind == HwInteropKind::LinuxVulkanDmaBuf
            && self.capabilities.supports_dmabuf_ext
            && !self.capabilities.is_software_adapter
    }

    fn import_handle(
        &self,
        _device: &wgpu::Device,
        handle: &HwFrameHandle,
    ) -> Result<wgpu::Texture, GpuError> {
        let desc = match handle {
            HwFrameHandle::LinuxDmaBuf(desc) => desc,
            HwFrameHandle::WindowsD3d11(_) => {
                return Err(GpuError::InteropUnsupported {
                    reason: "Windows D3D11 shared handles cannot be imported on Linux Vulkan"
                        .to_string(),
                });
            }
        };

        desc.validate()?;

        if self.capabilities.backend != wgpu::Backend::Vulkan {
            return Err(GpuError::InteropUnsupported {
                reason: format!(
                    "adapter '{}' uses backend {:?}, expected Vulkan for DMA-BUF import",
                    self.capabilities.adapter_name, self.capabilities.backend
                ),
            });
        }
        if self.capabilities.is_software_adapter {
            return Err(GpuError::InteropUnsupported {
                reason: format!(
                    "adapter '{}' is a software Vulkan rasterizer; DMA-BUF zero-copy import is unavailable, use CPU upload fallback",
                    self.capabilities.adapter_name
                ),
            });
        }
        if !self.capabilities.supports_dmabuf_ext {
            return Err(GpuError::InteropUnsupported {
                reason: format!(
                    "VK_EXT_external_memory_dma_buf / wgpu-hal fd importer is not bound on adapter '{}'; use CPU staging upload fallback",
                    self.capabilities.adapter_name
                ),
            });
        }

        Err(GpuError::InteropUnsupported {
            reason: "DMA-BUF external memory import is not yet wired to wgpu-hal".to_string(),
        })
    }
}

/// Portable CPU fallback bridge used on non-Linux targets, software adapters,
/// or when external memory import is unavailable.
#[derive(Clone, Debug)]
pub struct CpuFallbackInterop {
    capabilities: InteropCapabilities,
}

impl CpuFallbackInterop {
    /// Creates a fallback bridge from pre-queried [`InteropCapabilities`].
    #[must_use]
    pub fn new(capabilities: InteropCapabilities) -> Self {
        Self { capabilities }
    }

    /// Creates a fallback bridge by inspecting `adapter`.
    #[must_use]
    pub fn from_adapter(adapter: &wgpu::Adapter) -> Self {
        let mut capabilities = query_interop_capabilities(adapter);
        capabilities.interop_kind = HwInteropKind::CpuFallback;
        capabilities.supports_dmabuf_ext = false;
        Self { capabilities }
    }
}

impl ZeroCopyImport for CpuFallbackInterop {
    fn capabilities(&self) -> &InteropCapabilities {
        &self.capabilities
    }

    fn can_import(&self, _handle: &HwFrameHandle) -> bool {
        false
    }

    fn import_handle(
        &self,
        _device: &wgpu::Device,
        handle: &HwFrameHandle,
    ) -> Result<wgpu::Texture, GpuError> {
        handle.validate()?;
        Err(GpuError::InteropUnsupported {
            reason: format!(
                "zero-copy import is disabled on adapter '{}' (CpuFallback); upload planes via CPU staging",
                self.capabilities.adapter_name
            ),
        })
    }
}

/// Constructs the platform-appropriate default [`ZeroCopyImport`] bridge for `adapter`.
#[must_use]
pub fn default_interop_bridge(adapter: &wgpu::Adapter) -> Box<dyn ZeroCopyImport> {
    #[cfg(target_os = "linux")]
    {
        Box::new(LinuxVulkanInteropBridge::new(adapter))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Box::new(CpuFallbackInterop::from_adapter(adapter))
    }
}
