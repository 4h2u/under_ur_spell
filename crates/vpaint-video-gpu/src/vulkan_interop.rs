//! Hardware zero-copy interop capability discovery and platform bridges.
//!
//! On Linux, this module probes live `wgpu::Device` Vulkan extensions via
//! `wgpu-hal` and implements real zero-copy DMA-BUF external memory import
//! (`VK_KHR_external_memory_fd` + `VK_EXT_external_memory_dma_buf` +
//! `VK_EXT_image_drm_format_modifier`) via `ash`. Software/fallback adapters or
//! devices missing those extensions cleanly report
//! [`GpuError::InteropUnsupported`] so callers fall back to CPU staging upload.

#[cfg(target_os = "linux")]
use ash::vk;
#[cfg(target_os = "linux")]
use vpaint_video_media::DrmFormat;
use vpaint_video_media::{DmaBufDescriptor, HwFrameHandle, HwInteropKind};

use crate::compositor::GpuError;

/// DRM `DRM_FORMAT_MOD_INVALID` sentinel (`(1 << 56) - 1`).
#[cfg(target_os = "linux")]
const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// Device-level Vulkan external memory extension flags required for zero-copy
/// Linux DMA-BUF import.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmaBufDeviceSupport {
    pub has_external_memory_fd: bool,
    pub has_external_memory_dmabuf: bool,
    pub has_drm_format_modifier: bool,
}

impl DmaBufDeviceSupport {
    /// Returns `true` when all required Vulkan DMA-BUF extensions are enabled
    /// on the live device.
    #[must_use]
    pub const fn is_zero_copy_ready(&self) -> bool {
        self.has_external_memory_fd
            && self.has_external_memory_dmabuf
            && self.has_drm_format_modifier
    }

    #[cfg(target_os = "linux")]
    fn missing_extensions(self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if !self.has_external_memory_fd {
            missing.push("VK_KHR_external_memory_fd");
        }
        if !self.has_external_memory_dmabuf {
            missing.push("VK_EXT_external_memory_dma_buf");
        }
        if !self.has_drm_format_modifier {
            missing.push("VK_EXT_image_drm_format_modifier");
        }
        missing
    }
}

/// Imported GPU plane textures produced by zero-copy hardware surface import
/// (or constructed directly from existing `wgpu::Texture` planes in tests).
pub struct ImportedPlaneTextures {
    pub y_plane: wgpu::Texture,
    pub uv_plane: Option<wgpu::Texture>,
    pub width: u32,
    pub height: u32,
    pub is_zero_copy: bool,
}

/// Queries the live [`wgpu::Device`] for enabled Vulkan DMA-BUF external memory
/// extensions.
///
/// On non-Linux targets (or non-Vulkan backends), returns
/// [`DmaBufDeviceSupport::default()`].
#[must_use]
pub fn query_device_dmabuf_support(device: &wgpu::Device) -> DmaBufDeviceSupport {
    #[cfg(target_os = "linux")]
    {
        // Safety: we only inspect the immutable slice of enabled device
        // extension names inside the callback without destroying or mutating
        // any raw Vulkan handle.
        unsafe {
            device.as_hal::<wgpu::hal::api::Vulkan, _, _>(|hal_dev| {
                let Some(hal_dev) = hal_dev else {
                    return DmaBufDeviceSupport::default();
                };
                let mut support = DmaBufDeviceSupport::default();
                for &ext in hal_dev.enabled_device_extensions() {
                    if ext == ash::khr::external_memory_fd::NAME {
                        support.has_external_memory_fd = true;
                    } else if ext == ash::ext::external_memory_dma_buf::NAME {
                        support.has_external_memory_dmabuf = true;
                    } else if ext == ash::ext::image_drm_format_modifier::NAME {
                        support.has_drm_format_modifier = true;
                    }
                }
                support
            })
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = device;
        DmaBufDeviceSupport::default()
    }
}

/// Descriptor for a single Vulkan plane extracted from a [`DmaBufDescriptor`].
#[cfg(target_os = "linux")]
struct PlaneImportSpec {
    vk_format: vk::Format,
    wgpu_format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    offset: u64,
    row_pitch: u64,
    label: &'static str,
}

/// Imports a single plane of a Linux DMA-BUF fd as a `wgpu_hal::vulkan::Texture`.
///
/// # Safety
///
/// - `desc.fd` must be a valid open DMA-BUF file descriptor owned by the caller.
///   This function duplicates it via `libc::dup` so the caller retains ownership
///   and responsibility for closing `desc.fd`.
/// - `raw_device` and `raw_instance` must belong to the live Vulkan `wgpu::Device`
///   with `VK_KHR_external_memory_fd`, `VK_EXT_external_memory_dma_buf`, and
///   `VK_EXT_image_drm_format_modifier` enabled.
/// - On failure prior to a successful `vkAllocateMemory`, the duplicated fd is
///   closed explicitly. Once `vkAllocateMemory` succeeds, Vulkan takes ownership
///   of the duplicated fd and it must **not** be closed manually.
/// - The returned `wgpu_hal::vulkan::Texture` registers a `DropCallback` that
///   calls `vkDestroyImage` and `vkFreeMemory` when the wrapping `wgpu::Texture`
///   is dropped.
#[cfg(target_os = "linux")]
unsafe fn import_single_dmabuf_plane(
    raw_device: &ash::Device,
    ext_mem_fd: &ash::khr::external_memory_fd::Device,
    fd: i32,
    modifier: u64,
    spec: &PlaneImportSpec,
) -> Result<(wgpu_hal::vulkan::Texture, wgpu::TextureDescriptor<'static>), GpuError> {
    let dup_fd = unsafe { libc::dup(fd) };
    if dup_fd < 0 {
        let err = std::io::Error::last_os_error();
        return Err(GpuError::InteropUnsupported {
            reason: format!(
                "libc::dup failed for DMA-BUF fd {fd} ({}): {err}",
                spec.label
            ),
        });
    }

    let mut ext_mem_info = vk::ExternalMemoryImageCreateInfo::default()
        .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);

    let use_explicit_modifier = modifier != 0 && modifier != DRM_FORMAT_MOD_INVALID;
    let layouts = [vk::SubresourceLayout {
        offset: spec.offset,
        size: 0,
        row_pitch: spec.row_pitch,
        array_pitch: 0,
        depth_pitch: 0,
    }];
    let mut modifier_info = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
        .drm_format_modifier(modifier)
        .plane_layouts(&layouts);

    let tiling = if use_explicit_modifier {
        vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT
    } else {
        vk::ImageTiling::LINEAR
    };

    let mut create_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(spec.vk_format)
        .extent(vk::Extent3D {
            width: spec.width,
            height: spec.height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(tiling)
        .usage(vk::ImageUsageFlags::SAMPLED)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
        .push_next(&mut ext_mem_info);

    if use_explicit_modifier {
        create_info = create_info.push_next(&mut modifier_info);
    }

    let vk_image = match unsafe { raw_device.create_image(&create_info, None) } {
        Ok(img) => img,
        Err(err) => {
            unsafe { libc::close(dup_fd) };
            return Err(GpuError::InteropUnsupported {
                reason: format!("vkCreateImage failed for {}: {err:?}", spec.label),
            });
        }
    };

    let mem_reqs = unsafe { raw_device.get_image_memory_requirements(vk_image) };
    let mut fd_props = vk::MemoryFdPropertiesKHR::default();
    if let Err(err) = unsafe {
        ext_mem_fd.get_memory_fd_properties(
            vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
            dup_fd,
            &mut fd_props,
        )
    } {
        unsafe {
            raw_device.destroy_image(vk_image, None);
            libc::close(dup_fd);
        }
        return Err(GpuError::InteropUnsupported {
            reason: format!(
                "vkGetMemoryFdPropertiesKHR failed for {}: {err:?}",
                spec.label
            ),
        });
    }

    let common_type_bits = mem_reqs.memory_type_bits & fd_props.memory_type_bits;
    if common_type_bits == 0 {
        unsafe {
            raw_device.destroy_image(vk_image, None);
            libc::close(dup_fd);
        }
        return Err(GpuError::InteropUnsupported {
            reason: format!(
                "no compatible Vulkan memory type for {} (image=0x{:x}, fd=0x{:x})",
                spec.label, mem_reqs.memory_type_bits, fd_props.memory_type_bits
            ),
        });
    }
    let memory_type_index = common_type_bits.trailing_zeros();

    let mut import_fd_info = vk::ImportMemoryFdInfoKHR::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
        .fd(dup_fd);
    let mut dedicated_info = vk::MemoryDedicatedAllocateInfo::default().image(vk_image);
    let alloc_info = vk::MemoryAllocateInfo::default()
        .allocation_size(mem_reqs.size)
        .memory_type_index(memory_type_index)
        .push_next(&mut import_fd_info)
        .push_next(&mut dedicated_info);

    let memory = match unsafe { raw_device.allocate_memory(&alloc_info, None) } {
        Ok(mem) => mem,
        Err(err) => {
            unsafe {
                raw_device.destroy_image(vk_image, None);
                libc::close(dup_fd);
            }
            return Err(GpuError::InteropUnsupported {
                reason: format!(
                    "vkAllocateMemory (DMA-BUF import) failed for {}: {err:?}",
                    spec.label
                ),
            });
        }
    };
    // Ownership of `dup_fd` has transferred to Vulkan; do not close it manually.

    if let Err(err) = unsafe { raw_device.bind_image_memory(vk_image, memory, 0) } {
        unsafe {
            raw_device.destroy_image(vk_image, None);
            raw_device.free_memory(memory, None);
        }
        return Err(GpuError::InteropUnsupported {
            reason: format!("vkBindImageMemory failed for {}: {err:?}", spec.label),
        });
    }

    let size = wgpu::Extent3d {
        width: spec.width,
        height: spec.height,
        depth_or_array_layers: 1,
    };

    let hal_desc = wgpu_hal::TextureDescriptor {
        label: Some(spec.label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: spec.wgpu_format,
        usage: wgpu_hal::TextureUses::RESOURCE,
        memory_flags: wgpu_hal::MemoryFlags::empty(),
        view_formats: Vec::new(),
    };

    let drop_dev = raw_device.clone();
    let drop_cb: wgpu_hal::DropCallback = Box::new(move || unsafe {
        drop_dev.destroy_image(vk_image, None);
        drop_dev.free_memory(memory, None);
    });

    // Safety: `vk_image` was created matching `hal_desc`, bound to imported
    // `memory`, has no mutable view formats, and remains valid until `drop_cb`
    // runs on texture destruction.
    let hal_tex =
        unsafe { wgpu_hal::vulkan::Device::texture_from_raw(vk_image, &hal_desc, Some(drop_cb)) };

    let wgpu_desc = wgpu::TextureDescriptor {
        label: Some(spec.label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: spec.wgpu_format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };

    Ok((hal_tex, wgpu_desc))
}

/// Imports a validated Linux DMA-BUF descriptor into zero-copy `wgpu::Texture`
/// plane(s) bound directly to the underlying DMA-BUF memory without any CPU copy.
///
/// # Ownership & Safety
///
/// - Does **not** take ownership of or close `desc.fd`; each plane duplicates the
///   descriptor via `libc::dup` and transfers ownership of the duplicate to Vulkan
///   upon successful `vkAllocateMemory`.
/// - On non-Linux targets or devices missing any required external memory extension,
///   returns [`GpuError::InteropUnsupported`] cleanly.
/// - Supports [`DrmFormat::NV12`] (two planes: `R8Unorm` Y + `Rg8Unorm` UV) and
///   [`DrmFormat::ABGR8888`] (single `Rgba8Unorm` plane).
pub fn import_dmabuf_planes(
    device: &wgpu::Device,
    desc: &DmaBufDescriptor,
) -> Result<ImportedPlaneTextures, GpuError> {
    desc.validate()?;

    #[cfg(not(target_os = "linux"))]
    {
        let _ = device;
        Err(GpuError::InteropUnsupported {
            reason: "DMA-BUF import is Linux-only".to_string(),
        })
    }

    #[cfg(target_os = "linux")]
    {
        let support = query_device_dmabuf_support(device);
        if !support.is_zero_copy_ready() {
            let missing = support.missing_extensions().join(", ");
            return Err(GpuError::InteropUnsupported {
                reason: format!(
                    "Vulkan device is missing required DMA-BUF extension(s): {missing}"
                ),
            });
        }

        let specs: Vec<PlaneImportSpec> = match desc.drm_fourcc {
            DrmFormat::NV12 => vec![
                PlaneImportSpec {
                    vk_format: vk::Format::R8_UNORM,
                    wgpu_format: wgpu::TextureFormat::R8Unorm,
                    width: desc.width,
                    height: desc.height,
                    offset: u64::from(desc.plane_offsets[0]),
                    row_pitch: u64::from(desc.plane_strides[0]),
                    label: "vpaint-video dmabuf NV12 Y plane",
                },
                PlaneImportSpec {
                    vk_format: vk::Format::R8G8_UNORM,
                    wgpu_format: wgpu::TextureFormat::Rg8Unorm,
                    width: desc.width / 2,
                    height: desc.height / 2,
                    offset: u64::from(desc.plane_offsets[1]),
                    row_pitch: u64::from(desc.plane_strides[1]),
                    label: "vpaint-video dmabuf NV12 UV plane",
                },
            ],
            DrmFormat::ABGR8888 => vec![PlaneImportSpec {
                vk_format: vk::Format::R8G8B8A8_UNORM,
                wgpu_format: wgpu::TextureFormat::Rgba8Unorm,
                width: desc.width,
                height: desc.height,
                offset: u64::from(desc.plane_offsets[0]),
                row_pitch: u64::from(desc.plane_strides[0]),
                label: "vpaint-video dmabuf ABGR8888 plane",
            }],
            other => {
                return Err(GpuError::InteropUnsupported {
                    reason: format!(
                        "unsupported DRM fourcc for DMA-BUF import: {} (0x{other:08x})",
                        DrmFormat::name(other)
                    ),
                });
            }
        };

        // Import raw Vulkan images inside `as_hal`, then wrap them into
        // `wgpu::Texture` outside the callback to avoid nested device hub lookups.
        let imported_raw = unsafe {
            device.as_hal::<wgpu::hal::api::Vulkan, _, _>(|opt| {
                let Some(hal_dev) = opt else {
                    return Err(GpuError::InteropUnsupported {
                        reason: "wgpu::Device is not backed by Vulkan".to_string(),
                    });
                };

                let raw_device = hal_dev.raw_device();
                let raw_instance = hal_dev.shared_instance().raw_instance();
                let ext_mem_fd =
                    ash::khr::external_memory_fd::Device::new(raw_instance, raw_device);

                let mut planes = Vec::with_capacity(specs.len());
                for spec in &specs {
                    match import_single_dmabuf_plane(
                        raw_device,
                        &ext_mem_fd,
                        desc.fd,
                        desc.modifier,
                        spec,
                    ) {
                        Ok(pair) => planes.push(pair),
                        Err(err) => {
                            // Ensure any previously created plane destroys its image and memory.
                            for (hal_tex, _) in planes {
                                drop(hal_tex);
                            }
                            return Err(err);
                        }
                    }
                }
                Ok(planes)
            })
        }?;

        let mut iter = imported_raw.into_iter();
        let (y_hal, y_desc) = iter.next().expect("validated non-empty plane spec list");
        // Safety: `y_hal` was created from `device`'s Vulkan context matching `y_desc`.
        let y_plane =
            unsafe { device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(y_hal, &y_desc) };

        let uv_plane = iter.next().map(|(uv_hal, uv_desc)| {
            // Safety: `uv_hal` was created from `device`'s Vulkan context matching `uv_desc`.
            unsafe { device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(uv_hal, &uv_desc) }
        });

        Ok(ImportedPlaneTextures {
            y_plane,
            uv_plane,
            width: desc.width,
            height: desc.height,
            is_zero_copy: true,
        })
    }
}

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
///
/// Note: `wgpu::Adapter` does not expose enabled device extensions prior to
/// device creation, so `supports_dmabuf_ext` defaults to `false` here. Use
/// [`query_device_dmabuf_support`] on the created [`wgpu::Device`] for the
/// authoritative extension check.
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

    // Adapter-level query cannot inspect live enabled Vulkan device extensions;
    // callers must check `query_device_dmabuf_support(&device)` for truth.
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
/// Validates [`DmaBufDescriptor`] fields and delegates to [`import_dmabuf_planes`],
/// which probes live Vulkan device extensions via `wgpu-hal` and returns
/// [`GpuError::InteropUnsupported`] when required extensions are unavailable.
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

    /// Imports all planes described by `desc` directly into zero-copy
    /// `wgpu::Texture` objects on `device`.
    pub fn import_planes(
        &self,
        device: &wgpu::Device,
        desc: &DmaBufDescriptor,
    ) -> Result<ImportedPlaneTextures, GpuError> {
        desc.validate()?;
        if self.capabilities.backend != wgpu::Backend::Vulkan {
            return Err(GpuError::InteropUnsupported {
                reason: format!(
                    "adapter '{}' uses backend {:?}, expected Vulkan for DMA-BUF import",
                    self.capabilities.adapter_name, self.capabilities.backend
                ),
            });
        }
        import_dmabuf_planes(device, desc)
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
        device: &wgpu::Device,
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

        self.import_planes(device, desc)
            .map(|imported| imported.y_plane)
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
