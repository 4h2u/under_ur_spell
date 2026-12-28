//! Pixel format, color space, and decoded video frame descriptors.

use crate::vulkan_surface::HwFrameHandle;

/// Supported video pixel formats for CPU planes and GPU interop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// Semi-planar 4:2:0 YUV: full-res Y plane (`R8`) + interleaved half-res UV plane (`RG8`).
    Nv12,
    /// Planar 4:2:0 YUV: separate Y, U, and V planes.
    Yuv420p,
    /// Packed 8-bit-per-channel RGBA (sRGB / gamma-encoded).
    Rgba8,
    /// Packed 16-bit floating-point RGBA (linear-light HDR/compositing space).
    Rgba16f,
}

impl PixelFormat {
    /// Number of separate memory planes required for this pixel format.
    #[must_use]
    pub const fn plane_count(self) -> usize {
        match self {
            Self::Nv12 => 2,
            Self::Yuv420p => 3,
            Self::Rgba8 | Self::Rgba16f => 1,
        }
    }

    /// Returns `true` if this format stores luma and chroma in separate planes.
    #[must_use]
    pub const fn is_planar_yuv(self) -> bool {
        matches!(self, Self::Nv12 | Self::Yuv420p)
    }
}

/// Matrix / colorimetry describing how encoded pixel values map to linear RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    /// ITU-R BT.709 (standard HD video).
    Rec709,
    /// ITU-R BT.601 (standard-definition video).
    Rec601,
    /// ITU-R BT.2020 (wide color gamut / UHD).
    Rec2020,
    /// Linear-light sRGB / scRGB (no YUV matrix conversion needed).
    LinearSrgb,
}

/// Code-value range used by YUV pixel formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorRange {
    /// Studio / TV swing: Y in `[16, 235]`, Cb/Cr in `[16, 240]`.
    Limited,
    /// Full / PC swing: Y, Cb, Cr in `[0, 255]`.
    Full,
}

/// Metadata attached to a single decoded video frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoFrameMeta {
    pub width: u32,
    pub height: u32,
    pub pts_ticks: i64,
    pub duration_ticks: i64,
    pub format: PixelFormat,
    pub color_space: ColorSpace,
    pub color_range: ColorRange,
    pub keyframe: bool,
}

/// A single CPU-resident image plane (luma, chroma, or packed RGBA).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CpuPlane {
    pub data: Vec<u8>,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
}

impl CpuPlane {
    /// Approximate CPU memory occupied by this plane in bytes.
    #[must_use]
    pub fn approx_bytes(&self) -> usize {
        self.data.len()
    }
}

/// Backing storage for a decoded video frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FramePayload {
    /// System-RAM planes (software decode or CPU fallback path).
    CpuPlanes(Vec<CpuPlane>),
    /// Hardware surface handle for zero-copy GPU import.
    HwSurface(HwFrameHandle),
}

/// A decoded video frame paired with its timing and color metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedFrame {
    pub meta: VideoFrameMeta,
    pub payload: FramePayload,
}

impl DecodedFrame {
    /// Returns `true` when this frame is backed by a zero-copy hardware surface handle.
    #[must_use]
    pub fn is_zero_copy(&self) -> bool {
        matches!(self.payload, FramePayload::HwSurface(_))
    }

    /// Returns the approximate CPU-resident memory usage of this frame's payload in bytes.
    ///
    /// Hardware surfaces return `0` because their pixel buffers reside in GPU/DMA memory
    /// rather than system RAM owned by this descriptor.
    #[must_use]
    pub fn approx_bytes(&self) -> usize {
        match &self.payload {
            FramePayload::CpuPlanes(planes) => planes.iter().map(CpuPlane::approx_bytes).sum(),
            FramePayload::HwSurface(_) => 0,
        }
    }
}
