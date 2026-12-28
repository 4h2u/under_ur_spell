//! Cross-platform hardware video surface descriptors and DRM fourcc helpers.
//!
//! Linux uses non-owning DMA-BUF file descriptor metadata intended for future
//! `VK_EXT_external_memory_dma_buf` import via `wgpu-hal`. A modular Windows
//! D3D11 shared-handle placeholder is included so downstream crates stay
//! platform-agnostic.

use crate::decoder::MediaError;

/// Hardware zero-copy interoperability mechanism.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HwInteropKind {
    /// Linux Vulkan external memory import backed by a DMA-BUF file descriptor.
    LinuxVulkanDmaBuf,
    /// Reserved placeholder for future Windows D3D11/DX12 shared handle interop.
    FutureWindowsD3d11,
    /// Software staging upload fallback (no external GPU handle import).
    CpuFallback,
}

impl HwInteropKind {
    /// Returns `true` if this interop kind represents a hardware zero-copy path.
    #[must_use]
    pub const fn is_hardware_zero_copy(self) -> bool {
        matches!(self, Self::LinuxVulkanDmaBuf | Self::FutureWindowsD3d11)
    }
}

/// Linux DRM fourcc format constants (`<drm/drm_fourcc.h>`).
pub struct DrmFormat;

impl DrmFormat {
    /// Packs four ASCII characters into a little-endian DRM fourcc code.
    #[must_use]
    pub const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
        (a as u32) | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24)
    }

    /// 8-bit 4:2:0 semi-planar Y/CbCr (`'N','V','1','2'`).
    pub const NV12: u32 = Self::fourcc(b'N', b'V', b'1', b'2');
    /// 10-bit 4:2:0 semi-planar Y/CbCr in 16-bit words (`'P','0','1','0'`).
    pub const P010: u32 = Self::fourcc(b'P', b'0', b'1', b'0');
    /// 8-bit 4:2:0 tri-planar Y/U/V (`'Y','U','1','2'`).
    pub const YUV420: u32 = Self::fourcc(b'Y', b'U', b'1', b'2');
    /// 32-bit packed RGBA in memory byte order R, G, B, A (`'A','B','2','4'`).
    pub const ABGR8888: u32 = Self::fourcc(b'A', b'B', b'2', b'4');

    /// Expected plane count for known DRM formats.
    #[must_use]
    pub const fn expected_planes(fourcc: u32) -> Option<u8> {
        match fourcc {
            Self::NV12 | Self::P010 => Some(2),
            Self::YUV420 => Some(3),
            Self::ABGR8888 => Some(1),
            _ => None,
        }
    }

    /// Human-readable name for known DRM formats.
    #[must_use]
    pub const fn name(fourcc: u32) -> &'static str {
        match fourcc {
            Self::NV12 => "NV12",
            Self::P010 => "P010",
            Self::YUV420 => "YUV420",
            Self::ABGR8888 => "ABGR8888",
            _ => "UNKNOWN",
        }
    }

    /// Minimum row byte width for plane `plane_idx` given surface `width`.
    #[must_use]
    pub const fn min_plane_stride(fourcc: u32, width: u32, plane_idx: usize) -> Option<u32> {
        match (fourcc, plane_idx) {
            (Self::NV12, 0 | 1) => Some(width),
            (Self::P010, 0 | 1) => width.checked_mul(2),
            (Self::YUV420, 0) => Some(width),
            (Self::YUV420, 1 | 2) => Some(width.div_ceil(2)),
            (Self::ABGR8888, 0) => width.checked_mul(4),
            _ => None,
        }
    }

    /// Height in rows for plane `plane_idx` given surface `height`.
    #[must_use]
    pub const fn plane_height(fourcc: u32, height: u32, plane_idx: usize) -> Option<u32> {
        match (fourcc, plane_idx) {
            (Self::NV12 | Self::P010 | Self::YUV420, 0) => Some(height),
            (Self::NV12 | Self::P010, 1) => Some(height.div_ceil(2)),
            (Self::YUV420, 1 | 2) => Some(height.div_ceil(2)),
            (Self::ABGR8888, 0) => Some(height),
            _ => None,
        }
    }
}

/// Non-owning descriptor for a Linux DMA-BUF video frame surface.
///
/// # File-descriptor lifetime
///
/// `DmaBufDescriptor` intentionally does **not** take ownership of or close `fd`.
/// The caller (hardware decoder or surface pool) is responsible for keeping `fd`
/// open until all GPU imports finish referencing the backing memory and closing
/// it explicitly afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmaBufDescriptor {
    pub fd: i32,
    pub width: u32,
    pub height: u32,
    pub drm_fourcc: u32,
    pub modifier: u64,
    pub plane_offsets: [u32; 4],
    pub plane_strides: [u32; 4],
    pub plane_count: u8,
}

impl DmaBufDescriptor {
    /// Validates descriptor geometry, format, plane count, strides, and arithmetic bounds.
    ///
    /// Does not perform any syscall or touch/close `self.fd`.
    pub fn validate(&self) -> Result<(), MediaError> {
        if self.fd < 0 {
            return Err(MediaError::InvalidDmaBuf(format!(
                "negative file descriptor: {}",
                self.fd
            )));
        }
        if self.width == 0 || self.height == 0 {
            return Err(MediaError::InvalidDmaBuf(format!(
                "dimensions must be non-zero, got {}x{}",
                self.width, self.height
            )));
        }
        if self.plane_count == 0 || self.plane_count > 4 {
            return Err(MediaError::InvalidDmaBuf(format!(
                "plane_count must be in 1..=4, got {}",
                self.plane_count
            )));
        }
        let Some(expected_planes) = DrmFormat::expected_planes(self.drm_fourcc) else {
            return Err(MediaError::InvalidDmaBuf(format!(
                "unsupported DRM fourcc: 0x{:08x}",
                self.drm_fourcc
            )));
        };
        if self.plane_count != expected_planes {
            return Err(MediaError::InvalidDmaBuf(format!(
                "format {} requires {expected_planes} plane(s), got {}",
                DrmFormat::name(self.drm_fourcc),
                self.plane_count
            )));
        }
        if matches!(
            self.drm_fourcc,
            DrmFormat::NV12 | DrmFormat::P010 | DrmFormat::YUV420
        ) && (!self.width.is_multiple_of(2) || !self.height.is_multiple_of(2))
        {
            return Err(MediaError::InvalidDmaBuf(format!(
                "format {} requires even dimensions, got {}x{}",
                DrmFormat::name(self.drm_fourcc),
                self.width,
                self.height
            )));
        }

        for plane in 0..usize::from(self.plane_count) {
            let stride = self.plane_strides[plane];
            let min_stride = DrmFormat::min_plane_stride(self.drm_fourcc, self.width, plane)
                .ok_or_else(|| {
                    MediaError::InvalidDmaBuf(format!("stride overflow on plane {plane}"))
                })?;
            if stride < min_stride {
                return Err(MediaError::InvalidDmaBuf(format!(
                    "plane {plane} stride {stride} is smaller than minimum {min_stride}"
                )));
            }
            let plane_height = DrmFormat::plane_height(self.drm_fourcc, self.height, plane)
                .ok_or_else(|| {
                    MediaError::InvalidDmaBuf(format!("invalid plane height on plane {plane}"))
                })?;
            let plane_bytes = (stride as u64)
                .checked_mul(plane_height as u64)
                .ok_or_else(|| {
                    MediaError::InvalidDmaBuf(format!("plane {plane} byte size overflow"))
                })?;
            let _end = (self.plane_offsets[plane] as u64)
                .checked_add(plane_bytes)
                .ok_or_else(|| {
                    MediaError::InvalidDmaBuf(format!("plane {plane} offset + size overflow"))
                })?;
        }

        Ok(())
    }
}

/// Modular placeholder descriptor for a future Windows D3D11/DX12 shared surface port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FutureD3d11Descriptor {
    pub shared_handle: u64,
    pub width: u32,
    pub height: u32,
    pub dxgi_format: u32,
}

impl FutureD3d11Descriptor {
    /// Validates basic handle and dimension invariants.
    pub fn validate(&self) -> Result<(), MediaError> {
        if self.shared_handle == 0 {
            return Err(MediaError::InvalidHwHandle(
                "D3D11 shared_handle must be non-zero".to_string(),
            ));
        }
        if self.width == 0 || self.height == 0 {
            return Err(MediaError::InvalidHwHandle(format!(
                "D3D11 dimensions must be non-zero, got {}x{}",
                self.width, self.height
            )));
        }
        Ok(())
    }
}

/// Platform-neutral handle for a hardware-decoded video surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HwFrameHandle {
    LinuxDmaBuf(DmaBufDescriptor),
    WindowsD3d11(FutureD3d11Descriptor),
}

impl HwFrameHandle {
    /// Returns the hardware interoperability mechanism corresponding to this handle.
    #[must_use]
    pub const fn interop_kind(&self) -> HwInteropKind {
        match self {
            Self::LinuxDmaBuf(_) => HwInteropKind::LinuxVulkanDmaBuf,
            Self::WindowsD3d11(_) => HwInteropKind::FutureWindowsD3d11,
        }
    }

    /// Returns `(width, height)` of the referenced surface.
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::LinuxDmaBuf(desc) => (desc.width, desc.height),
            Self::WindowsD3d11(desc) => (desc.width, desc.height),
        }
    }

    /// Validates the underlying platform handle descriptor.
    pub fn validate(&self) -> Result<(), MediaError> {
        match self {
            Self::LinuxDmaBuf(desc) => desc.validate(),
            Self::WindowsD3d11(desc) => desc.validate(),
        }
    }
}
