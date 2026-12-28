//! Runtime-loaded FFmpeg/VA-API DMA-BUF decoder and `DRM_PRIME_2` mapping helpers.
//!
//! Uses `libloading` at runtime so builds have zero compile-time C library link
//! dependencies on `libav*` or `libva`.

use std::path::Path;

use crate::decoder::{MediaDecoder, MediaError, MediaProbeInfo};
use crate::format::{
    ColorRange, ColorSpace, CpuPlane, DecodedFrame, FramePayload, PixelFormat, VideoFrameMeta,
};
use crate::vulkan_surface::{DmaBufDescriptor, HwFrameHandle, HwInteropKind};

/// Availability snapshot for runtime-loaded FFmpeg and VA-API dependencies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FfmpegVaapiSupport {
    pub libavformat: bool,
    pub libavcodec: bool,
    pub libavutil: bool,
    pub libva: bool,
    pub render_node: Option<String>,
}

impl FfmpegVaapiSupport {
    /// Returns `true` when the core FFmpeg libraries (`avformat`, `avcodec`, `avutil`)
    /// can be dynamically loaded at runtime.
    #[must_use]
    pub const fn is_decode_ready(&self) -> bool {
        self.libavformat && self.libavcodec && self.libavutil
    }

    /// Returns `true` when FFmpeg, `libva`, and a DRM render node are all available
    /// for zero-copy VA-API DMA-BUF decode.
    #[must_use]
    pub const fn is_vaapi_zero_copy_ready(&self) -> bool {
        self.is_decode_ready() && self.libva && self.render_node.is_some()
    }
}

/// Probes host availability of FFmpeg shared libraries, `libva`, and DRM render nodes.
///
/// Never panics and never requires compile-time C development headers or libraries.
#[must_use]
pub fn probe_ffmpeg_vaapi_support() -> FfmpegVaapiSupport {
    #[cfg(target_os = "linux")]
    {
        linux_ffi::probe()
    }
    #[cfg(not(target_os = "linux"))]
    {
        FfmpegVaapiSupport::default()
    }
}

/// Returns `true` when this crate was compiled against host FFmpeg C headers via `build.rs`.
#[must_use]
pub const fn is_native_ffmpeg_compiled() -> bool {
    cfg!(vpaint_ffmpeg_native)
}

/// Backing DRM PRIME object entry matching libva `VADRMPRIMESurfaceDescriptor::objects[i]`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaDrmPrimeObject {
    pub fd: i32,
    pub size: u32,
    pub drm_format_modifier: u64,
}

/// Layer entry matching libva `VADRMPRIMESurfaceDescriptor::layers[i]`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaDrmPrimeLayer {
    pub drm_format: u32,
    pub num_planes: u32,
    pub object_index: [u32; 4],
    pub offset: [u32; 4],
    pub pitch: [u32; 4],
}

/// ABI-matched Rust layout for libva's `VADRMPRIMESurfaceDescriptor` (`DRM_PRIME_2` export).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaDrmPrimeSurfaceDescriptor {
    pub fourcc: u32,
    pub width: u32,
    pub height: u32,
    pub num_objects: u32,
    pub objects: [VaDrmPrimeObject; 4],
    pub num_layers: u32,
    pub layers: [VaDrmPrimeLayer; 4],
}

/// Maps a libva `DRM_PRIME_2` surface descriptor into a validated [`DmaBufDescriptor`]
/// without owning or closing any file descriptor.
///
/// Supports both composed single-layer multi-plane descriptors (e.g. 1-layer NV12 with
/// 2 planes) and separate multi-layer descriptors (e.g. 2-layer NV12 with 1 plane per
/// layer) backed by a single DMA-BUF object fd.
pub fn drm_prime_to_dmabuf_descriptor(
    desc: &VaDrmPrimeSurfaceDescriptor,
) -> Result<DmaBufDescriptor, MediaError> {
    if desc.width == 0 || desc.height == 0 {
        return Err(MediaError::InvalidDmaBuf(format!(
            "DRM_PRIME_2 dimensions must be non-zero, got {}x{}",
            desc.width, desc.height
        )));
    }
    if desc.num_objects == 0 || desc.num_objects > 4 {
        return Err(MediaError::InvalidDmaBuf(format!(
            "DRM_PRIME_2 num_objects must be in 1..=4, got {}",
            desc.num_objects
        )));
    }
    if desc.num_layers == 0 || desc.num_layers > 4 {
        return Err(MediaError::InvalidDmaBuf(format!(
            "DRM_PRIME_2 num_layers must be in 1..=4, got {}",
            desc.num_layers
        )));
    }

    let mut primary_fd: Option<i32> = None;
    let mut primary_modifier: u64 = 0;
    let mut plane_offsets = [0u32; 4];
    let mut plane_strides = [0u32; 4];
    let mut plane_count: usize = 0;

    for layer_idx in 0..desc.num_layers as usize {
        let layer = &desc.layers[layer_idx];
        if layer.num_planes == 0 || layer.num_planes > 4 {
            return Err(MediaError::InvalidDmaBuf(format!(
                "DRM_PRIME_2 layer {layer_idx} num_planes must be in 1..=4, got {}",
                layer.num_planes
            )));
        }

        for plane_idx in 0..layer.num_planes as usize {
            if plane_count >= 4 {
                return Err(MediaError::InvalidDmaBuf(
                    "DRM_PRIME_2 total planes across layers exceeds 4".to_string(),
                ));
            }
            let obj_idx = layer.object_index[plane_idx];
            if obj_idx >= desc.num_objects {
                return Err(MediaError::InvalidDmaBuf(format!(
                    "DRM_PRIME_2 layer {layer_idx} plane {plane_idx} references object {obj_idx} out of range ({})",
                    desc.num_objects
                )));
            }

            let obj = &desc.objects[obj_idx as usize];
            if obj.fd < 0 {
                return Err(MediaError::InvalidDmaBuf(format!(
                    "DRM_PRIME_2 object {obj_idx} has negative fd {}",
                    obj.fd
                )));
            }
            if obj.size > 0 && layer.offset[plane_idx] >= obj.size {
                return Err(MediaError::InvalidDmaBuf(format!(
                    "DRM_PRIME_2 layer {layer_idx} plane {plane_idx} offset {} exceeds object size {}",
                    layer.offset[plane_idx], obj.size
                )));
            }

            match primary_fd {
                None => {
                    primary_fd = Some(obj.fd);
                    primary_modifier = obj.drm_format_modifier;
                }
                Some(fd) if fd != obj.fd => {
                    return Err(MediaError::InvalidDmaBuf(format!(
                        "DRM_PRIME_2 multi-fd surfaces are not supported by single-fd DmaBufDescriptor (expected fd {fd}, got {})",
                        obj.fd
                    )));
                }
                Some(_) if obj.drm_format_modifier != primary_modifier => {
                    return Err(MediaError::InvalidDmaBuf(format!(
                        "DRM_PRIME_2 inconsistent format modifiers across planes (0x{primary_modifier:016x} vs 0x{:016x})",
                        obj.drm_format_modifier
                    )));
                }
                Some(_) => {}
            }

            plane_offsets[plane_count] = layer.offset[plane_idx];
            plane_strides[plane_count] = layer.pitch[plane_idx];
            plane_count += 1;
        }
    }

    let fd = primary_fd.ok_or_else(|| {
        MediaError::InvalidDmaBuf("DRM_PRIME_2 descriptor contains no planes".to_string())
    })?;

    let drm_fourcc = if desc.fourcc != 0 {
        desc.fourcc
    } else if desc.num_layers == 1 {
        desc.layers[0].drm_format
    } else {
        0
    };

    let out = DmaBufDescriptor {
        fd,
        width: desc.width,
        height: desc.height,
        drm_fourcc,
        modifier: primary_modifier,
        plane_offsets,
        plane_strides,
        plane_count: plane_count as u8,
    };
    out.validate()?;
    Ok(out)
}

/// Copies software-decoded `NV12` (2 planes: Y, interleaved UV) or `YUV420P`
/// (3 planes: Y, U, V) plane rows into tightly packed [`CpuPlane`] buffers.
///
/// Validates format, even non-zero dimensions, plane counts, row strides, and source
/// slice lengths before copying. The final row of each plane does not require trailing
/// stride padding.
pub fn decode_sw_planes_from_nv12_yuv420p(
    format: PixelFormat,
    width: u32,
    height: u32,
    plane_bytes: &[&[u8]],
    plane_strides: &[usize],
) -> Result<Vec<CpuPlane>, MediaError> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(MediaError::InvalidDimensions { width, height });
    }

    let w = width as usize;
    let h = height as usize;
    let half_w = w / 2;
    let half_h = h / 2;

    // Each entry: (logical plane width, logical plane height, active bytes per row).
    let specs: &[(usize, usize, usize)] = match format {
        PixelFormat::Nv12 => &[(w, h, w), (half_w, half_h, w)],
        PixelFormat::Yuv420p => &[
            (w, h, w),
            (half_w, half_h, half_w),
            (half_w, half_h, half_w),
        ],
        other => return Err(MediaError::UnsupportedFormat(other)),
    };

    if plane_bytes.len() < specs.len() || plane_strides.len() < specs.len() {
        return Err(MediaError::BufferSizeMismatch {
            expected: specs.len(),
            actual: plane_bytes.len().min(plane_strides.len()),
        });
    }

    let mut out = Vec::with_capacity(specs.len());
    for (i, &(plane_w, plane_h, row_bytes)) in specs.iter().enumerate() {
        let stride = plane_strides[i];
        let src = plane_bytes[i];
        if stride < row_bytes {
            return Err(MediaError::BufferSizeMismatch {
                expected: row_bytes,
                actual: stride,
            });
        }
        let min_src = (plane_h - 1)
            .checked_mul(stride)
            .and_then(|off| off.checked_add(row_bytes))
            .ok_or(MediaError::InvalidDimensions { width, height })?;
        if src.len() < min_src {
            return Err(MediaError::BufferSizeMismatch {
                expected: min_src,
                actual: src.len(),
            });
        }

        let dst_len = row_bytes
            .checked_mul(plane_h)
            .ok_or(MediaError::InvalidDimensions { width, height })?;
        let mut dst = Vec::with_capacity(dst_len);
        for row in 0..plane_h {
            let start = row * stride;
            dst.extend_from_slice(&src[start..start + row_bytes]);
        }

        out.push(CpuPlane {
            data: dst,
            stride: row_bytes as u32,
            width: plane_w as u32,
            height: plane_h as u32,
        });
    }

    Ok(out)
}

/// Converts tightly packed or strided `NV12` / `YUV420P` CPU planes into packed `RGBA8`
/// using ITU-R BT.709 limited-range coefficients (`Y in [16, 235]`, `Cb/Cr in [16, 240]`).
///
/// Returns `None` for unsupported formats, zero dimensions, insufficient plane counts,
/// invalid strides, or truncated plane buffers.
#[must_use]
pub fn nv12_or_yuv420p_to_rgba8(
    planes: &[CpuPlane],
    format: PixelFormat,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }

    let w = width as usize;
    let h = height as usize;
    let uv_w = width.div_ceil(2) as usize;
    let uv_h = height.div_ceil(2) as usize;

    let min_bytes = |rows: usize, row_bytes: usize, stride: usize| -> Option<usize> {
        if rows == 0 || stride < row_bytes {
            return None;
        }
        (rows - 1).checked_mul(stride)?.checked_add(row_bytes)
    };

    let y_plane = planes.first()?;
    let y_stride = y_plane.stride as usize;
    if y_plane.data.len() < min_bytes(h, w, y_stride)? {
        return None;
    }

    match format {
        PixelFormat::Nv12 => {
            if planes.len() < 2 {
                return None;
            }
            let uv_plane = &planes[1];
            let uv_stride = uv_plane.stride as usize;
            let uv_row_bytes = uv_w.checked_mul(2)?;
            if uv_plane.data.len() < min_bytes(uv_h, uv_row_bytes, uv_stride)? {
                return None;
            }
        }
        PixelFormat::Yuv420p => {
            if planes.len() < 3 {
                return None;
            }
            let u_plane = &planes[1];
            let v_plane = &planes[2];
            let u_stride = u_plane.stride as usize;
            let v_stride = v_plane.stride as usize;
            if u_plane.data.len() < min_bytes(uv_h, uv_w, u_stride)? {
                return None;
            }
            if v_plane.data.len() < min_bytes(uv_h, uv_w, v_stride)? {
                return None;
            }
        }
        _ => return None,
    }

    let out_len = w.checked_mul(h)?.checked_mul(4)?;
    let mut out = vec![0u8; out_len];

    const KR: f64 = 0.2126;
    const KG: f64 = 0.7152;
    const KB: f64 = 0.0722;
    const CR_TO_R: f64 = 2.0 * (1.0 - KR);
    const CB_TO_B: f64 = 2.0 * (1.0 - KB);
    const CB_TO_G: f64 = -(KB * CB_TO_B) / KG;
    const CR_TO_G: f64 = -(KR * CR_TO_R) / KG;

    let y_data = &y_plane.data;

    for py in 0..h {
        let cy = (py / 2).min(uv_h - 1);
        let y_row = py * y_stride;
        for px in 0..w {
            let cx = (px / 2).min(uv_w - 1);
            let y_val = y_data[y_row + px];
            let (cb_val, cr_val) = match format {
                PixelFormat::Nv12 => {
                    let uv_plane = &planes[1];
                    let uv_idx = cy * (uv_plane.stride as usize) + cx * 2;
                    (uv_plane.data[uv_idx], uv_plane.data[uv_idx + 1])
                }
                PixelFormat::Yuv420p => {
                    let u_plane = &planes[1];
                    let v_plane = &planes[2];
                    (
                        u_plane.data[cy * (u_plane.stride as usize) + cx],
                        v_plane.data[cy * (v_plane.stride as usize) + cx],
                    )
                }
                _ => unreachable!("validated above"),
            };

            let y_norm = (f64::from(y_val) - 16.0) / 219.0;
            let cb_norm = (f64::from(cb_val) - 128.0) / 224.0;
            let cr_norm = (f64::from(cr_val) - 128.0) / 224.0;

            let r = y_norm + CR_TO_R * cr_norm;
            let g = y_norm + CB_TO_G * cb_norm + CR_TO_G * cr_norm;
            let b = y_norm + CB_TO_B * cb_norm;

            let dst = (py * w + px) * 4;
            out[dst] = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 1] = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 2] = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 3] = 255;
        }
    }

    Some(out)
}

/// FFmpeg/VA-API decoder handle.
///
/// When host FFmpeg C development headers are present at build time, `build.rs`
/// compiles an ABI-safe C shim (`vpaint_ffmpeg_native`) with zero hardcoded struct
/// offsets across FFmpeg 6/7/8+. Otherwise, falls back to dynamically loaded
/// `libavformat`, `libavcodec`, and `libavutil` via `libloading` on Linux.
pub struct FfmpegVaapiDecoder {
    support: FfmpegVaapiSupport,
    #[cfg(all(target_os = "linux", vpaint_ffmpeg_native))]
    inner: native_ffi::NativeDecoderState,
    #[cfg(all(target_os = "linux", not(vpaint_ffmpeg_native)))]
    inner: linux_ffi::DecoderState,
}

// SAFETY: On Linux, `DecoderState` / `NativeDecoderState` uniquely own their FFmpeg
// context pointers and only mutate them through `&mut self` or `Drop`.
unsafe impl Send for FfmpegVaapiDecoder {}

impl FfmpegVaapiDecoder {
    /// Probes runtime libraries and opens `path` through FFmpeg if available.
    pub fn open(path: &Path) -> Result<Self, MediaError> {
        #[cfg(all(target_os = "linux", vpaint_ffmpeg_native))]
        {
            let (support, inner) = native_ffi::NativeDecoderState::open(path)?;
            Ok(Self { support, inner })
        }
        #[cfg(all(target_os = "linux", not(vpaint_ffmpeg_native)))]
        {
            let (support, inner) = linux_ffi::DecoderState::open(path)?;
            Ok(Self { support, inner })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = path;
            Err(MediaError::BackendUnavailable(
                "FFmpeg/VA-API runtime decoder is only supported on Linux".to_string(),
            ))
        }
    }

    /// Returns the runtime dependency probe snapshot captured when this decoder opened.
    #[must_use]
    pub fn support(&self) -> &FfmpegVaapiSupport {
        &self.support
    }

    /// Returns `true` if a VA-API hardware device context was initialized successfully.
    #[must_use]
    pub fn is_hw_device_active(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.inner.is_hw_device_active()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }
}

impl MediaDecoder for FfmpegVaapiDecoder {
    fn probe(&self) -> Result<MediaProbeInfo, MediaError> {
        #[cfg(target_os = "linux")]
        {
            self.inner.probe()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(MediaError::BackendUnavailable(
                "FFmpeg/VA-API runtime decoder is only supported on Linux".to_string(),
            ))
        }
    }

    fn seek(&mut self, pts_ticks: i64) -> Result<(), MediaError> {
        #[cfg(target_os = "linux")]
        {
            self.inner.seek(pts_ticks)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pts_ticks;
            Err(MediaError::BackendUnavailable(
                "FFmpeg/VA-API runtime decoder is only supported on Linux".to_string(),
            ))
        }
    }

    fn decode_next_video(&mut self) -> Result<Option<DecodedFrame>, MediaError> {
        #[cfg(target_os = "linux")]
        {
            self.inner.decode_next_video()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(MediaError::BackendUnavailable(
                "FFmpeg/VA-API runtime decoder is only supported on Linux".to_string(),
            ))
        }
    }

    fn decode_audio_samples(
        &mut self,
        _start_ticks: i64,
        _frame_count: usize,
    ) -> Result<Vec<f32>, MediaError> {
        Err(MediaError::BackendUnavailable(
            "FFmpeg audio decode loop is not yet implemented".to_string(),
        ))
    }

    fn preferred_interop(&self) -> HwInteropKind {
        if self.support.is_vaapi_zero_copy_ready() {
            HwInteropKind::LinuxVulkanDmaBuf
        } else {
            HwInteropKind::CpuFallback
        }
    }
}

#[cfg(all(target_os = "linux", vpaint_ffmpeg_native))]
mod native_ffi {
    use std::ffi::{CStr, CString, c_char, c_int};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use super::{
        ColorRange, ColorSpace, CpuPlane, DecodedFrame, DmaBufDescriptor, FfmpegVaapiSupport,
        FramePayload, HwFrameHandle, HwInteropKind, PixelFormat, VideoFrameMeta, linux_ffi,
    };
    use crate::decoder::{MediaError, MediaProbeInfo};

    const VP_PIX_FMT_NV12: i32 = 0;
    const VP_PIX_FMT_YUV420P: i32 = 1;
    const VP_PIX_FMT_RGBA8: i32 = 2;
    const VP_PIX_FMT_RGBA16F: i32 = 3;

    const VP_COLOR_SPACE_REC601: i32 = 1;
    const VP_COLOR_SPACE_REC2020: i32 = 2;
    const VP_COLOR_SPACE_LINEAR_SRGB: i32 = 3;

    const VP_COLOR_RANGE_FULL: i32 = 1;

    const VP_FRAME_KIND_EMPTY: i32 = 0;
    const VP_FRAME_KIND_SW_NV12: i32 = 1;
    const VP_FRAME_KIND_SW_YUV420P: i32 = 2;
    const VP_FRAME_KIND_HW_DMABUF: i32 = 3;

    #[repr(C)]
    struct VpFfmpegCtx {
        _private: [u8; 0],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VpProbeInfo {
        width: u32,
        height: u32,
        duration_us: i64,
        fps_num: u32,
        fps_den: u32,
        sample_rate: u32,
        channels: u16,
        pixel_format: i32,
        color_space: i32,
        codec_name: [c_char; 64],
        has_vaapi: i32,
    }

    impl Default for VpProbeInfo {
        fn default() -> Self {
            Self {
                width: 0,
                height: 0,
                duration_us: 0,
                fps_num: 0,
                fps_den: 0,
                sample_rate: 0,
                channels: 0,
                pixel_format: 0,
                color_space: 0,
                codec_name: [0; 64],
                has_vaapi: 0,
            }
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct VpDmaBufInfo {
        fd: i32,
        width: u32,
        height: u32,
        drm_fourcc: u32,
        modifier: u64,
        plane_offsets: [u32; 4],
        plane_strides: [u32; 4],
        plane_count: u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct VpDecodedFrame {
        kind: i32,
        width: u32,
        height: u32,
        pts_us: i64,
        duration_us: i64,
        color_space: i32,
        color_range: i32,
        keyframe: i32,
        dmabuf: VpDmaBufInfo,
        planes: [*mut u8; 3],
        plane_strides: [u32; 3],
        plane_heights: [u32; 3],
    }

    impl Default for VpDecodedFrame {
        fn default() -> Self {
            Self {
                kind: 0,
                width: 0,
                height: 0,
                pts_us: 0,
                duration_us: 0,
                color_space: 0,
                color_range: 0,
                keyframe: 0,
                dmabuf: VpDmaBufInfo::default(),
                planes: [ptr::null_mut(); 3],
                plane_strides: [0; 3],
                plane_heights: [0; 3],
            }
        }
    }

    unsafe extern "C" {
        fn vp_ff_open(
            path: *const c_char,
            try_vaapi: c_int,
            out: *mut *mut VpFfmpegCtx,
            err: *mut c_char,
            err_len: usize,
        ) -> c_int;
        fn vp_ff_probe(ctx: *const VpFfmpegCtx, out: *mut VpProbeInfo) -> c_int;
        fn vp_ff_seek(ctx: *mut VpFfmpegCtx, target_us: i64) -> c_int;
        fn vp_ff_decode_next(
            ctx: *mut VpFfmpegCtx,
            out: *mut VpDecodedFrame,
            err: *mut c_char,
            err_len: usize,
        ) -> c_int;
        fn vp_ff_free_frame(frame: *mut VpDecodedFrame);
        fn vp_ff_close(ctx: *mut VpFfmpegCtx);
    }

    struct RawFrameGuard(VpDecodedFrame);

    impl Drop for RawFrameGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` was populated by `vp_ff_decode_next` and is owned by this guard.
            unsafe { vp_ff_free_frame(&mut self.0) };
        }
    }

    fn err_buf_to_string(buf: &[c_char]) -> String {
        // SAFETY: The C shim always NUL-terminates `err` when non-empty.
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }

    fn map_pixel_format(raw: i32) -> PixelFormat {
        match raw {
            VP_PIX_FMT_NV12 => PixelFormat::Nv12,
            VP_PIX_FMT_YUV420P => PixelFormat::Yuv420p,
            VP_PIX_FMT_RGBA8 => PixelFormat::Rgba8,
            VP_PIX_FMT_RGBA16F => PixelFormat::Rgba16f,
            _ => PixelFormat::Yuv420p,
        }
    }

    fn map_color_space(raw: i32) -> ColorSpace {
        match raw {
            VP_COLOR_SPACE_REC601 => ColorSpace::Rec601,
            VP_COLOR_SPACE_REC2020 => ColorSpace::Rec2020,
            VP_COLOR_SPACE_LINEAR_SRGB => ColorSpace::LinearSrgb,
            _ => ColorSpace::Rec709,
        }
    }

    fn map_color_range(raw: i32) -> ColorRange {
        if raw == VP_COLOR_RANGE_FULL {
            ColorRange::Full
        } else {
            ColorRange::Limited
        }
    }

    pub struct NativeDecoderState {
        ctx: *mut VpFfmpegCtx,
        has_vaapi: bool,
    }

    impl NativeDecoderState {
        pub fn open(path: &Path) -> Result<(FfmpegVaapiSupport, Self), MediaError> {
            let mut support = linux_ffi::probe();
            support.libavformat = true;
            support.libavcodec = true;
            support.libavutil = true;
            if cfg!(vpaint_libva_native) {
                support.libva = true;
            }

            let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
                MediaError::Io(format!("media path contains interior NUL byte: {path:?}"))
            })?;
            let try_vaapi = c_int::from(cfg!(vpaint_libva_native) && support.render_node.is_some());

            let mut ctx: *mut VpFfmpegCtx = ptr::null_mut();
            let mut err_buf = [0 as c_char; 512];
            // SAFETY: `c_path` is NUL-terminated and out/err buffers are valid.
            let rc = unsafe {
                vp_ff_open(
                    c_path.as_ptr(),
                    try_vaapi,
                    &mut ctx,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if rc != 0 || ctx.is_null() {
                let msg = err_buf_to_string(&err_buf);
                return Err(MediaError::Io(format!(
                    "failed to open {path:?} via native FFmpeg shim: {msg}"
                )));
            }

            let mut probe = VpProbeInfo::default();
            // SAFETY: `ctx` was just initialized by `vp_ff_open`.
            let probe_rc = unsafe { vp_ff_probe(ctx, &mut probe) };
            let has_vaapi = probe_rc == 0 && probe.has_vaapi != 0;

            Ok((support, Self { ctx, has_vaapi }))
        }

        pub fn is_hw_device_active(&self) -> bool {
            self.has_vaapi
        }

        pub fn probe(&self) -> Result<MediaProbeInfo, MediaError> {
            let mut raw = VpProbeInfo::default();
            // SAFETY: `self.ctx` is valid for the lifetime of `self`.
            let rc = unsafe { vp_ff_probe(self.ctx, &mut raw) };
            if rc != 0 {
                return Err(MediaError::Backend("vp_ff_probe failed".to_string()));
            }
            // SAFETY: `vp_ff_probe` zero-initializes `codec_name` and writes a NUL-terminated string.
            let codec_name = unsafe { CStr::from_ptr(raw.codec_name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            let hw_accel = if raw.has_vaapi != 0 {
                HwInteropKind::LinuxVulkanDmaBuf
            } else {
                HwInteropKind::CpuFallback
            };
            Ok(MediaProbeInfo {
                width: raw.width,
                height: raw.height,
                duration_ticks: raw.duration_us,
                fps_num: raw.fps_num,
                fps_den: raw.fps_den,
                sample_rate: raw.sample_rate,
                channels: raw.channels,
                pixel_format: map_pixel_format(raw.pixel_format),
                color_space: map_color_space(raw.color_space),
                codec_name,
                hw_accel,
            })
        }

        pub fn seek(&mut self, pts_ticks: i64) -> Result<(), MediaError> {
            if pts_ticks < 0 {
                return Err(MediaError::SeekOutOfRange {
                    pts_ticks,
                    duration_ticks: -1,
                });
            }
            // SAFETY: `self.ctx` is valid and uniquely borrowed.
            let rc = unsafe { vp_ff_seek(self.ctx, pts_ticks) };
            if rc != 0 {
                return Err(MediaError::Backend(format!(
                    "vp_ff_seek failed for pts={pts_ticks}"
                )));
            }
            Ok(())
        }

        pub fn decode_next_video(&mut self) -> Result<Option<DecodedFrame>, MediaError> {
            let mut guard = RawFrameGuard(VpDecodedFrame::default());
            let mut err_buf = [0 as c_char; 512];
            // SAFETY: `self.ctx`, `guard.0`, and `err_buf` are valid.
            let rc = unsafe {
                vp_ff_decode_next(self.ctx, &mut guard.0, err_buf.as_mut_ptr(), err_buf.len())
            };
            if rc != 0 {
                return Err(MediaError::Backend(err_buf_to_string(&err_buf)));
            }

            let raw = &guard.0;
            if raw.kind == VP_FRAME_KIND_EMPTY {
                return Ok(None);
            }

            let color_space = map_color_space(raw.color_space);
            let color_range = map_color_range(raw.color_range);
            let keyframe = raw.keyframe != 0;

            match raw.kind {
                VP_FRAME_KIND_HW_DMABUF => {
                    let dmabuf = DmaBufDescriptor {
                        fd: raw.dmabuf.fd,
                        width: raw.dmabuf.width,
                        height: raw.dmabuf.height,
                        drm_fourcc: raw.dmabuf.drm_fourcc,
                        modifier: raw.dmabuf.modifier,
                        plane_offsets: raw.dmabuf.plane_offsets,
                        plane_strides: raw.dmabuf.plane_strides,
                        plane_count: raw.dmabuf.plane_count,
                    };
                    dmabuf.validate()?;
                    Ok(Some(DecodedFrame {
                        meta: VideoFrameMeta {
                            width: raw.width,
                            height: raw.height,
                            pts_ticks: raw.pts_us,
                            duration_ticks: raw.duration_us,
                            format: PixelFormat::Nv12,
                            color_space,
                            color_range,
                            keyframe,
                        },
                        payload: FramePayload::HwSurface(HwFrameHandle::LinuxDmaBuf(dmabuf)),
                    }))
                }
                VP_FRAME_KIND_SW_NV12 | VP_FRAME_KIND_SW_YUV420P => {
                    let format = if raw.kind == VP_FRAME_KIND_SW_NV12 {
                        PixelFormat::Nv12
                    } else {
                        PixelFormat::Yuv420p
                    };
                    let plane_count = format.plane_count();
                    let mut planes = Vec::with_capacity(plane_count);
                    for i in 0..plane_count {
                        let ptr = raw.planes[i];
                        let stride = raw.plane_strides[i];
                        let height = raw.plane_heights[i];
                        let byte_len = (stride as usize).checked_mul(height as usize).ok_or(
                            MediaError::InvalidDimensions {
                                width: raw.width,
                                height: raw.height,
                            },
                        )?;
                        if ptr.is_null() || byte_len == 0 {
                            return Err(MediaError::Backend(format!(
                                "native FFmpeg shim returned empty plane {i}"
                            )));
                        }
                        // SAFETY: `vp_ff_decode_next` allocated `byte_len` bytes and `guard` keeps
                        // the buffer alive until after `to_vec()` returns.
                        let data = unsafe { std::slice::from_raw_parts(ptr, byte_len) }.to_vec();
                        let width = if i == 0 { raw.width } else { raw.width / 2 };
                        planes.push(CpuPlane {
                            data,
                            stride,
                            width,
                            height,
                        });
                    }
                    Ok(Some(DecodedFrame {
                        meta: VideoFrameMeta {
                            width: raw.width,
                            height: raw.height,
                            pts_ticks: raw.pts_us,
                            duration_ticks: raw.duration_us,
                            format,
                            color_space,
                            color_range,
                            keyframe,
                        },
                        payload: FramePayload::CpuPlanes(planes),
                    }))
                }
                other => Err(MediaError::Backend(format!(
                    "native FFmpeg shim returned unknown frame kind {other}"
                ))),
            }
        }
    }

    impl Drop for NativeDecoderState {
        fn drop(&mut self) {
            if !self.ctx.is_null() {
                // SAFETY: `self.ctx` was returned by `vp_ff_open` and is uniquely owned.
                unsafe { vp_ff_close(self.ctx) };
                self.ctx = ptr::null_mut();
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[cfg_attr(vpaint_ffmpeg_native, allow(dead_code))]
mod linux_ffi {
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use libloading::Library;

    use super::{
        ColorRange, ColorSpace, DecodedFrame, FfmpegVaapiSupport, FramePayload, HwFrameHandle,
        HwInteropKind, PixelFormat, VaDrmPrimeSurfaceDescriptor, VideoFrameMeta,
        decode_sw_planes_from_nv12_yuv420p, drm_prime_to_dmabuf_descriptor,
    };
    use crate::decoder::{MediaError, MediaProbeInfo};
    use crate::synthetic::DEFAULT_TIMEBASE_TICKS_PER_SEC;

    const AVFORMAT_SONAMES: &[&str] = &[
        "libavformat.so.63",
        "libavformat.so.62",
        "libavformat.so.61",
        "libavformat.so.60",
        "libavformat.so.59",
        "libavformat.so.58",
        "libavformat.so",
    ];
    const AVCODEC_SONAMES: &[&str] = &[
        "libavcodec.so.63",
        "libavcodec.so.62",
        "libavcodec.so.61",
        "libavcodec.so.60",
        "libavcodec.so.59",
        "libavcodec.so.58",
        "libavcodec.so",
    ];
    const AVUTIL_SONAMES: &[&str] = &[
        "libavutil.so.61",
        "libavutil.so.60",
        "libavutil.so.59",
        "libavutil.so.58",
        "libavutil.so.57",
        "libavutil.so.56",
        "libavutil.so",
    ];
    const LIBVA_SONAMES: &[&str] = &["libva.so.2", "libva.so"];
    const RENDER_NODES: &[&str] = &["/dev/dri/renderD128", "/dev/dri/renderD129"];

    /// `enum AVMediaType::AVMEDIA_TYPE_VIDEO` from `<libavutil/avutil.h>`.
    const AVMEDIA_TYPE_VIDEO: c_int = 0;
    /// `enum AVMediaType::AVMEDIA_TYPE_AUDIO` from `<libavutil/avutil.h>`.
    const AVMEDIA_TYPE_AUDIO: c_int = 1;
    /// `enum AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI` from `<libavutil/hwcontext.h>`.
    const AV_HWDEVICE_TYPE_VAAPI: c_int = 3;
    /// `enum AVPixelFormat` values from `<libavutil/pixfmt.h>`.
    const AV_PIX_FMT_YUV420P: c_int = 0;
    const AV_PIX_FMT_NV12: c_int = 23;
    const AV_PIX_FMT_VAAPI: c_int = 44;

    /// `AV_NOPTS_VALUE` (`INT64_C(0x8000000000000000)`).
    const AV_NOPTS_VALUE: i64 = i64::MIN;
    /// `AV_FRAME_FLAG_KEY` from `<libavutil/frame.h>`.
    const AV_FRAME_FLAG_KEY: c_int = 1 << 1;
    /// `AVSEEK_FLAG_BACKWARD` from `<libavformat/avformat.h>`.
    const AVSEEK_FLAG_BACKWARD: c_int = 1;
    /// `AVERROR(EAGAIN)` on Linux.
    const AVERROR_EAGAIN: c_int = -libc::EAGAIN;
    /// `AVERROR_EOF = FFERRTAG('E', 'O', 'F', ' ')`.
    const AVERROR_EOF: c_int =
        -(('E' as c_int) | (('O' as c_int) << 8) | (('F' as c_int) << 16) | ((' ' as c_int) << 24));

    /// `VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2` from `<va/va.h>`.
    const VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2: u32 = 0x4000_0000;
    /// `VA_EXPORT_SURFACE_READ_ONLY | VA_EXPORT_SURFACE_SEPARATE_LAYERS`.
    const VA_EXPORT_SURFACE_FLAGS: u32 = 0x0001 | 0x0004;
    /// `VA_STATUS_SUCCESS`.
    const VA_STATUS_SUCCESS: c_int = 0;

    /// Verified minimal x86_64 ABI field offsets for FFmpeg 6.x
    /// (`libavformat.so.60`, `libavcodec.so.60`, `libavutil.so.58`).
    ///
    /// Note: FFmpeg does not guarantee cross-major-version struct layout stability.
    /// All dereferences against these offsets are gated on
    /// `cfg!(target_arch = "x86_64")` and runtime major version checks
    /// `(avformat, avcodec, avutil) == (60, 60, 58)` so unsupported host ABI
    /// versions cleanly return [`MediaError::BackendUnavailable`] instead of
    /// reading invalid memory.
    mod abi_ffmpeg6 {
        pub const EXPECTED_MAJOR_VERSIONS: (u32, u32, u32) = (60, 60, 58);

        // AVFormatContext
        pub const AVFMT_NB_STREAMS: usize = 0x2c; // u32
        pub const AVFMT_STREAMS: usize = 0x30; // *mut *mut AVStream
        pub const AVFMT_DURATION: usize = 0x48; // i64 (in AV_TIME_BASE = 1_000_000)

        // AVStream
        pub const AVSTREAM_CODECPAR: usize = 0x10; // *mut AVCodecParameters
        pub const AVSTREAM_TIME_BASE: usize = 0x20; // AVRational { num: i32, den: i32 }
        pub const AVSTREAM_DURATION: usize = 0x30; // i64 (in stream time_base)
        pub const AVSTREAM_AVG_FRAME_RATE: usize = 0x58; // AVRational { num: i32, den: i32 }
        pub const AVSTREAM_R_FRAME_RATE: usize = 0xd8; // AVRational { num: i32, den: i32 }

        // AVCodecParameters
        pub const AVCPAR_CODEC_TYPE: usize = 0x00; // i32 (enum AVMediaType)
        pub const AVCPAR_CODEC_ID: usize = 0x04; // i32 (enum AVCodecID)
        pub const AVCPAR_FORMAT: usize = 0x1c; // i32 (AVPixelFormat / AVSampleFormat)
        pub const AVCPAR_WIDTH: usize = 0x38; // i32
        pub const AVCPAR_HEIGHT: usize = 0x3c; // i32
        pub const AVCPAR_COLOR_SPACE: usize = 0x58; // i32 (enum AVColorSpace)
        pub const AVCPAR_SAMPLE_RATE: usize = 0x74; // i32
        pub const AVCPAR_CH_LAYOUT_NB_CHANNELS: usize = 0x94; // i32

        // AVPacket
        pub const AVPKT_STREAM_INDEX: usize = 0x24; // i32

        // AVFrame
        pub const AVFRAME_DATA: usize = 0x00; // [*mut u8; 8]
        pub const AVFRAME_LINESIZE: usize = 0x40; // [i32; 8]
        pub const AVFRAME_WIDTH: usize = 0x68; // i32
        pub const AVFRAME_HEIGHT: usize = 0x6c; // i32
        pub const AVFRAME_FORMAT: usize = 0x74; // i32
        pub const AVFRAME_KEY_FRAME: usize = 0x78; // i32
        pub const AVFRAME_PTS: usize = 0x88; // i64
        pub const AVFRAME_FLAGS: usize = 0x13c; // i32
        pub const AVFRAME_COLOR_RANGE: usize = 0x140; // i32
        pub const AVFRAME_COLORSPACE: usize = 0x14c; // i32
        pub const AVFRAME_BEST_EFFORT_TS: usize = 0x158; // i64
        pub const AVFRAME_PKT_DURATION: usize = 0x168; // i64

        // AVBufferRef -> AVHWDeviceContext -> AVVAAPIDeviceContext
        pub const AVBUFFERREF_DATA: usize = 0x08; // *mut u8
        pub const AVHWDEVCTX_HWCTX: usize = 0x18; // *mut c_void
        pub const AVVAAPIDEVCTX_DISPLAY: usize = 0x00; // VADisplay (*mut c_void)
    }

    type AvVersionFn = unsafe extern "C" fn() -> c_uint;
    type AvFormatOpenInputFn = unsafe extern "C" fn(
        *mut *mut c_void,
        *const c_char,
        *const c_void,
        *mut *mut c_void,
    ) -> c_int;
    type AvFormatFindStreamInfoFn = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int;
    type AvFormatCloseInputFn = unsafe extern "C" fn(*mut *mut c_void);
    type AvFindBestStreamFn =
        unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, *mut *const c_void, c_int) -> c_int;
    type AvReadFrameFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
    type AvSeekFrameFn = unsafe extern "C" fn(*mut c_void, c_int, i64, c_int) -> c_int;

    type AvCodecGetNameFn = unsafe extern "C" fn(c_int) -> *const c_char;
    type AvCodecFindDecoderFn = unsafe extern "C" fn(c_int) -> *const c_void;
    type AvCodecAllocContext3Fn = unsafe extern "C" fn(*const c_void) -> *mut c_void;
    type AvCodecParametersToContextFn = unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int;
    type AvCodecOpen2Fn =
        unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int;
    type AvCodecFreeContextFn = unsafe extern "C" fn(*mut *mut c_void);
    type AvCodecSendPacketFn = unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int;
    type AvCodecReceiveFrameFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
    type AvCodecFlushBuffersFn = unsafe extern "C" fn(*mut c_void);

    type AvPacketAllocFn = unsafe extern "C" fn() -> *mut c_void;
    type AvPacketFreeFn = unsafe extern "C" fn(*mut *mut c_void);
    type AvPacketUnrefFn = unsafe extern "C" fn(*mut c_void);

    type AvFrameAllocFn = unsafe extern "C" fn() -> *mut c_void;
    type AvFrameFreeFn = unsafe extern "C" fn(*mut *mut c_void);
    type AvFrameUnrefFn = unsafe extern "C" fn(*mut c_void);

    type AvHwDeviceCtxCreateFn =
        unsafe extern "C" fn(*mut *mut c_void, c_int, *const c_char, *mut c_void, c_int) -> c_int;
    type AvBufferUnrefFn = unsafe extern "C" fn(*mut *mut c_void);
    type VaExportSurfaceHandleFn =
        unsafe extern "C" fn(*mut c_void, u32, u32, u32, *mut c_void) -> c_int;

    fn try_load_any(candidates: &[&str]) -> Option<Library> {
        for name in candidates {
            // SAFETY: Loading standard system shared libraries by soname; callers only
            // invoke explicitly resolved C ABI symbols with matching signatures.
            if let Ok(lib) = unsafe { Library::new(name) } {
                return Some(lib);
            }
        }
        None
    }

    fn find_render_node() -> Option<String> {
        RENDER_NODES
            .iter()
            .find(|node| Path::new(node).exists())
            .map(|node| (*node).to_owned())
    }

    unsafe fn get_opt_sym<T: Copy>(lib: &Library, name: &[u8]) -> Option<T> {
        // SAFETY: Caller supplies a NUL-terminated symbol name and matching C ABI type `T`.
        unsafe { lib.get::<T>(name).ok().map(|sym| *sym) }
    }

    pub fn probe() -> FfmpegVaapiSupport {
        FfmpegVaapiSupport {
            libavformat: try_load_any(AVFORMAT_SONAMES).is_some(),
            libavcodec: try_load_any(AVCODEC_SONAMES).is_some(),
            libavutil: try_load_any(AVUTIL_SONAMES).is_some(),
            libva: try_load_any(LIBVA_SONAMES).is_some(),
            render_node: find_render_node(),
        }
    }

    pub(crate) struct FfmpegSymbols {
        avformat_version: Option<AvVersionFn>,
        avcodec_version: Option<AvVersionFn>,
        avutil_version: Option<AvVersionFn>,

        avformat_open_input: AvFormatOpenInputFn,
        avformat_find_stream_info: AvFormatFindStreamInfoFn,
        avformat_close_input: AvFormatCloseInputFn,
        av_find_best_stream: Option<AvFindBestStreamFn>,
        av_read_frame: Option<AvReadFrameFn>,
        av_seek_frame: Option<AvSeekFrameFn>,

        avcodec_get_name: Option<AvCodecGetNameFn>,
        avcodec_find_decoder: Option<AvCodecFindDecoderFn>,
        avcodec_alloc_context3: Option<AvCodecAllocContext3Fn>,
        avcodec_parameters_to_context: Option<AvCodecParametersToContextFn>,
        avcodec_open2: Option<AvCodecOpen2Fn>,
        avcodec_free_context: Option<AvCodecFreeContextFn>,
        avcodec_send_packet: Option<AvCodecSendPacketFn>,
        avcodec_receive_frame: Option<AvCodecReceiveFrameFn>,
        avcodec_flush_buffers: Option<AvCodecFlushBuffersFn>,

        av_packet_alloc: Option<AvPacketAllocFn>,
        av_packet_free: Option<AvPacketFreeFn>,
        av_packet_unref: Option<AvPacketUnrefFn>,

        av_frame_alloc: Option<AvFrameAllocFn>,
        av_frame_free: Option<AvFrameFreeFn>,
        av_frame_unref: Option<AvFrameUnrefFn>,

        av_hwdevice_ctx_create: AvHwDeviceCtxCreateFn,
        av_buffer_unref: Option<AvBufferUnrefFn>,
        va_export_surface_handle: Option<VaExportSurfaceHandleFn>,

        // Keep backing libraries alive for as long as the decoder holds contexts/symbols.
        _libavformat: Library,
        _libavcodec: Library,
        _libavutil: Library,
        _libva: Option<Library>,
    }

    impl FfmpegSymbols {
        pub(crate) fn load(
            libavformat: Library,
            libavcodec: Library,
            libavutil: Library,
            libva: Option<Library>,
        ) -> Result<Self, MediaError> {
            // SAFETY: Symbol signatures match FFmpeg's public C ABI (`libavformat/avformat.h`,
            // `libavcodec/avcodec.h`, `libavcodec/packet.h`, `libavutil/frame.h`,
            // `libavutil/hwcontext.h`, `libavutil/buffer.h`) and libva's `va/va.h`.
            let avformat_open_input = unsafe {
                *libavformat
                    .get::<AvFormatOpenInputFn>(b"avformat_open_input\0")
                    .map_err(|e| {
                        MediaError::BackendUnavailable(format!(
                            "missing symbol avformat_open_input: {e}"
                        ))
                    })?
            };
            let avformat_find_stream_info = unsafe {
                *libavformat
                    .get::<AvFormatFindStreamInfoFn>(b"avformat_find_stream_info\0")
                    .map_err(|e| {
                        MediaError::BackendUnavailable(format!(
                            "missing symbol avformat_find_stream_info: {e}"
                        ))
                    })?
            };
            let avformat_close_input = unsafe {
                *libavformat
                    .get::<AvFormatCloseInputFn>(b"avformat_close_input\0")
                    .map_err(|e| {
                        MediaError::BackendUnavailable(format!(
                            "missing symbol avformat_close_input: {e}"
                        ))
                    })?
            };
            let av_hwdevice_ctx_create = unsafe {
                *libavutil
                    .get::<AvHwDeviceCtxCreateFn>(b"av_hwdevice_ctx_create\0")
                    .map_err(|e| {
                        MediaError::BackendUnavailable(format!(
                            "missing symbol av_hwdevice_ctx_create: {e}"
                        ))
                    })?
            };

            let avformat_version = unsafe { get_opt_sym(&libavformat, b"avformat_version\0") };
            let avcodec_version = unsafe { get_opt_sym(&libavcodec, b"avcodec_version\0") };
            let avutil_version = unsafe { get_opt_sym(&libavutil, b"avutil_version\0") };

            let av_find_best_stream =
                unsafe { get_opt_sym(&libavformat, b"av_find_best_stream\0") };
            let av_read_frame = unsafe { get_opt_sym(&libavformat, b"av_read_frame\0") };
            let av_seek_frame = unsafe { get_opt_sym(&libavformat, b"av_seek_frame\0") };

            let avcodec_get_name = unsafe { get_opt_sym(&libavcodec, b"avcodec_get_name\0") };
            let avcodec_find_decoder =
                unsafe { get_opt_sym(&libavcodec, b"avcodec_find_decoder\0") };
            let avcodec_alloc_context3 =
                unsafe { get_opt_sym(&libavcodec, b"avcodec_alloc_context3\0") };
            let avcodec_parameters_to_context =
                unsafe { get_opt_sym(&libavcodec, b"avcodec_parameters_to_context\0") };
            let avcodec_open2 = unsafe { get_opt_sym(&libavcodec, b"avcodec_open2\0") };
            let avcodec_free_context =
                unsafe { get_opt_sym(&libavcodec, b"avcodec_free_context\0") };
            let avcodec_send_packet = unsafe { get_opt_sym(&libavcodec, b"avcodec_send_packet\0") };
            let avcodec_receive_frame =
                unsafe { get_opt_sym(&libavcodec, b"avcodec_receive_frame\0") };
            let avcodec_flush_buffers =
                unsafe { get_opt_sym(&libavcodec, b"avcodec_flush_buffers\0") };

            let av_packet_alloc = unsafe { get_opt_sym(&libavcodec, b"av_packet_alloc\0") };
            let av_packet_free = unsafe { get_opt_sym(&libavcodec, b"av_packet_free\0") };
            let av_packet_unref = unsafe { get_opt_sym(&libavcodec, b"av_packet_unref\0") };

            let av_frame_alloc = unsafe { get_opt_sym(&libavutil, b"av_frame_alloc\0") };
            let av_frame_free = unsafe { get_opt_sym(&libavutil, b"av_frame_free\0") };
            let av_frame_unref = unsafe { get_opt_sym(&libavutil, b"av_frame_unref\0") };
            let av_buffer_unref = unsafe { get_opt_sym(&libavutil, b"av_buffer_unref\0") };

            let va_export_surface_handle = libva
                .as_ref()
                .and_then(|va| unsafe { get_opt_sym(va, b"vaExportSurfaceHandle\0") });

            Ok(Self {
                avformat_version,
                avcodec_version,
                avutil_version,
                avformat_open_input,
                avformat_find_stream_info,
                avformat_close_input,
                av_find_best_stream,
                av_read_frame,
                av_seek_frame,
                avcodec_get_name,
                avcodec_find_decoder,
                avcodec_alloc_context3,
                avcodec_parameters_to_context,
                avcodec_open2,
                avcodec_free_context,
                avcodec_send_packet,
                avcodec_receive_frame,
                avcodec_flush_buffers,
                av_packet_alloc,
                av_packet_free,
                av_packet_unref,
                av_frame_alloc,
                av_frame_free,
                av_frame_unref,
                av_hwdevice_ctx_create,
                av_buffer_unref,
                va_export_surface_handle,
                _libavformat: libavformat,
                _libavcodec: libavcodec,
                _libavutil: libavutil,
                _libva: libva,
            })
        }

        pub(crate) fn abi_major_versions(&self) -> Option<(u32, u32, u32)> {
            let (Some(fv), Some(cv), Some(uv)) = (
                self.avformat_version,
                self.avcodec_version,
                self.avutil_version,
            ) else {
                return None;
            };
            // SAFETY: FFmpeg version getters take no arguments and return packed `(maj<<16)|(min<<8)|mic`.
            unsafe { Some((fv() >> 16, cv() >> 16, uv() >> 16)) }
        }

        pub(crate) fn missing_decode_symbols(&self) -> Vec<&'static str> {
            let mut missing = Vec::new();
            let checks: &[(&str, bool)] = &[
                ("av_find_best_stream", self.av_find_best_stream.is_some()),
                ("av_read_frame", self.av_read_frame.is_some()),
                ("av_seek_frame", self.av_seek_frame.is_some()),
                ("avcodec_find_decoder", self.avcodec_find_decoder.is_some()),
                (
                    "avcodec_alloc_context3",
                    self.avcodec_alloc_context3.is_some(),
                ),
                (
                    "avcodec_parameters_to_context",
                    self.avcodec_parameters_to_context.is_some(),
                ),
                ("avcodec_open2", self.avcodec_open2.is_some()),
                ("avcodec_free_context", self.avcodec_free_context.is_some()),
                ("avcodec_send_packet", self.avcodec_send_packet.is_some()),
                (
                    "avcodec_receive_frame",
                    self.avcodec_receive_frame.is_some(),
                ),
                (
                    "avcodec_flush_buffers",
                    self.avcodec_flush_buffers.is_some(),
                ),
                ("av_packet_alloc", self.av_packet_alloc.is_some()),
                ("av_packet_free", self.av_packet_free.is_some()),
                ("av_packet_unref", self.av_packet_unref.is_some()),
                ("av_frame_alloc", self.av_frame_alloc.is_some()),
                ("av_frame_free", self.av_frame_free.is_some()),
                ("av_frame_unref", self.av_frame_unref.is_some()),
                ("av_buffer_unref", self.av_buffer_unref.is_some()),
            ];
            for &(name, present) in checks {
                if !present {
                    missing.push(name);
                }
            }
            missing
        }

        #[cfg(test)]
        pub(crate) fn has_va_export_surface_handle(&self) -> bool {
            self.va_export_surface_handle.is_some()
        }
    }

    pub(crate) fn try_load_system_symbols()
    -> Result<(FfmpegVaapiSupport, FfmpegSymbols), MediaError> {
        let libavformat = try_load_any(AVFORMAT_SONAMES);
        let libavcodec = try_load_any(AVCODEC_SONAMES);
        let libavutil = try_load_any(AVUTIL_SONAMES);
        let libva = try_load_any(LIBVA_SONAMES);
        let render_node = find_render_node();

        let support = FfmpegVaapiSupport {
            libavformat: libavformat.is_some(),
            libavcodec: libavcodec.is_some(),
            libavutil: libavutil.is_some(),
            libva: libva.is_some(),
            render_node,
        };

        let (Some(avformat), Some(avcodec), Some(avutil)) = (libavformat, libavcodec, libavutil)
        else {
            let mut missing = Vec::new();
            if !support.libavformat {
                missing.push("libavformat");
            }
            if !support.libavcodec {
                missing.push("libavcodec");
            }
            if !support.libavutil {
                missing.push("libavutil");
            }
            return Err(MediaError::BackendUnavailable(format!(
                "missing required FFmpeg runtime libraries: {}",
                missing.join(", ")
            )));
        };

        let symbols = FfmpegSymbols::load(avformat, avcodec, avutil, libva)?;
        Ok((support, symbols))
    }

    /// Reads a `Copy` value at byte `offset` from a non-null FFmpeg struct pointer.
    ///
    /// # Safety
    ///
    /// `base` must be valid for reading `size_of::<T>()` bytes at `offset`.
    unsafe fn read_field<T: Copy>(base: *const c_void, offset: usize) -> T {
        debug_assert!(!base.is_null());
        unsafe { ptr::read_unaligned(base.cast::<u8>().add(offset).cast::<T>()) }
    }

    fn rescale_to_ticks(val: i64, tb_num: i32, tb_den: i32) -> i64 {
        if val == AV_NOPTS_VALUE || tb_num <= 0 || tb_den <= 0 {
            return 0;
        }
        let num = i128::from(val) * i128::from(tb_num) * i128::from(DEFAULT_TIMEBASE_TICKS_PER_SEC);
        let den = i128::from(tb_den);
        (num / den).clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }

    fn rescale_from_ticks(ticks: i64, tb_num: i32, tb_den: i32) -> i64 {
        if tb_num <= 0 || tb_den <= 0 {
            return ticks;
        }
        let num = i128::from(ticks) * i128::from(tb_den);
        let den = i128::from(DEFAULT_TIMEBASE_TICKS_PER_SEC) * i128::from(tb_num);
        (num / den).clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }

    fn map_color_space(av_colorspace: c_int) -> ColorSpace {
        match av_colorspace {
            5 | 6 => ColorSpace::Rec601,
            9 | 10 => ColorSpace::Rec2020,
            _ => ColorSpace::Rec709,
        }
    }

    fn map_color_range(av_range: c_int) -> ColorRange {
        match av_range {
            2 => ColorRange::Full,
            _ => ColorRange::Limited,
        }
    }

    pub struct DecoderState {
        format_ctx: *mut c_void,
        codec_ctx: *mut c_void,
        packet: *mut c_void,
        frame: *mut c_void,
        hw_device_ctx: *mut c_void,
        video_stream_index: c_int,
        video_time_base: (i32, i32),
        eof_reached: bool,
        abi_major_versions: Option<(u32, u32, u32)>,
        symbols: FfmpegSymbols,
    }

    impl DecoderState {
        pub fn open(path: &Path) -> Result<(FfmpegVaapiSupport, Self), MediaError> {
            let (support, symbols) = try_load_system_symbols()?;
            let abi_major_versions = symbols.abi_major_versions();

            let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
                MediaError::Io(format!("media path contains interior NUL byte: {path:?}"))
            })?;

            let mut format_ctx: *mut c_void = ptr::null_mut();
            // SAFETY: `format_ctx` is a valid out-pointer and `c_path` is NUL-terminated.
            let open_rc = unsafe {
                (symbols.avformat_open_input)(
                    &mut format_ctx,
                    c_path.as_ptr(),
                    ptr::null(),
                    ptr::null_mut(),
                )
            };
            if open_rc < 0 || format_ctx.is_null() {
                return Err(MediaError::Io(format!(
                    "avformat_open_input failed for {:?} (code {open_rc})",
                    path
                )));
            }

            // Construct `DecoderState` immediately so `Drop` owns and frees every
            // allocated FFmpeg handle on all early error paths.
            let mut state = Self {
                format_ctx,
                codec_ctx: ptr::null_mut(),
                packet: ptr::null_mut(),
                frame: ptr::null_mut(),
                hw_device_ctx: ptr::null_mut(),
                video_stream_index: -1,
                video_time_base: (1, 1000),
                eof_reached: false,
                abi_major_versions,
                symbols,
            };

            // SAFETY: `state.format_ctx` was initialized by a successful `avformat_open_input`.
            let info_rc = unsafe {
                (state.symbols.avformat_find_stream_info)(state.format_ctx, ptr::null_mut())
            };
            if info_rc < 0 {
                return Err(MediaError::Backend(format!(
                    "avformat_find_stream_info failed for {:?} (code {info_rc})",
                    path
                )));
            }

            if support.is_vaapi_zero_copy_ready()
                && let Some(node) = support.render_node.as_deref()
                && let Ok(c_node) = CString::new(node)
            {
                // Best-effort VA-API device context initialization; failures leave
                // `hw_device_ctx` null so CPU fallback remains available.
                // SAFETY: `hw_device_ctx` is a valid out-pointer and `c_node` is NUL-terminated.
                let hw_rc = unsafe {
                    (state.symbols.av_hwdevice_ctx_create)(
                        &mut state.hw_device_ctx,
                        AV_HWDEVICE_TYPE_VAAPI,
                        c_node.as_ptr(),
                        ptr::null_mut(),
                        0,
                    )
                };
                if hw_rc < 0 {
                    state.hw_device_ctx = ptr::null_mut();
                }
            }

            // Best-effort video stream decoder setup when host ABI matches FFmpeg 6.x x86_64.
            if state.check_abi_compatible().is_ok()
                && state.symbols.missing_decode_symbols().is_empty()
            {
                let _ = state.init_video_decoder();
            }

            Ok((support, state))
        }

        fn check_abi_compatible(&self) -> Result<(), MediaError> {
            if !cfg!(target_arch = "x86_64") {
                return Err(MediaError::BackendUnavailable(
                    "FFmpeg runtime ABI offsets are only verified for x86_64 Linux; install \
                     FFmpeg development headers (libavformat, libavcodec, libavutil, libva) and \
                     rebuild so build.rs compiles the ABI-safe native C shim"
                        .to_string(),
                ));
            }
            match self.abi_major_versions {
                Some(v) if v == abi_ffmpeg6::EXPECTED_MAJOR_VERSIONS => Ok(()),
                Some((f, c, u)) => Err(MediaError::BackendUnavailable(format!(
                    "dynamic FFmpeg fallback only supports ABI {:?}, found \
                     (avformat={f}, avcodec={c}, avutil={u}); install FFmpeg development headers \
                     (libavformat, libavcodec, libavutil, libva) and rebuild so build.rs compiles \
                     the ABI-safe native C shim",
                    abi_ffmpeg6::EXPECTED_MAJOR_VERSIONS
                ))),
                None => Err(MediaError::BackendUnavailable(
                    "could not query FFmpeg runtime library major versions; install FFmpeg \
                     development headers (libavformat, libavcodec, libavutil, libva) and rebuild \
                     so build.rs compiles the ABI-safe native C shim"
                        .to_string(),
                )),
            }
        }

        fn init_video_decoder(&mut self) -> Result<(), MediaError> {
            let find_best = self.symbols.av_find_best_stream.ok_or_else(|| {
                MediaError::BackendUnavailable("missing av_find_best_stream".into())
            })?;
            let find_decoder = self.symbols.avcodec_find_decoder.ok_or_else(|| {
                MediaError::BackendUnavailable("missing avcodec_find_decoder".into())
            })?;
            let alloc_ctx = self.symbols.avcodec_alloc_context3.ok_or_else(|| {
                MediaError::BackendUnavailable("missing avcodec_alloc_context3".into())
            })?;
            let params_to_ctx = self.symbols.avcodec_parameters_to_context.ok_or_else(|| {
                MediaError::BackendUnavailable("missing avcodec_parameters_to_context".into())
            })?;
            let open2 = self
                .symbols
                .avcodec_open2
                .ok_or_else(|| MediaError::BackendUnavailable("missing avcodec_open2".into()))?;
            let pkt_alloc = self
                .symbols
                .av_packet_alloc
                .ok_or_else(|| MediaError::BackendUnavailable("missing av_packet_alloc".into()))?;
            let frame_alloc = self
                .symbols
                .av_frame_alloc
                .ok_or_else(|| MediaError::BackendUnavailable("missing av_frame_alloc".into()))?;

            // SAFETY: `self.format_ctx` is initialized and non-null.
            let stream_idx = unsafe {
                find_best(
                    self.format_ctx,
                    AVMEDIA_TYPE_VIDEO,
                    -1,
                    -1,
                    ptr::null_mut(),
                    0,
                )
            };
            if stream_idx < 0 {
                return Err(MediaError::Backend(format!(
                    "no video stream found (av_find_best_stream={stream_idx})"
                )));
            }

            // SAFETY: ABI version verified in `check_abi_compatible`; every pointer is
            // null-checked and `stream_idx` is bounds-checked against `nb_streams`.
            let (codecpar, time_base) = unsafe {
                let nb_streams: u32 = read_field(self.format_ctx, abi_ffmpeg6::AVFMT_NB_STREAMS);
                if (stream_idx as u32) >= nb_streams {
                    return Err(MediaError::Backend(format!(
                        "video stream index {stream_idx} out of range ({nb_streams})"
                    )));
                }
                let streams: *const *mut c_void =
                    read_field(self.format_ctx, abi_ffmpeg6::AVFMT_STREAMS);
                if streams.is_null() {
                    return Err(MediaError::Backend(
                        "AVFormatContext.streams is null".to_string(),
                    ));
                }
                let stream_ptr = *streams.add(stream_idx as usize);
                if stream_ptr.is_null() {
                    return Err(MediaError::Backend("AVStream pointer is null".to_string()));
                }
                let codecpar: *const c_void =
                    read_field(stream_ptr, abi_ffmpeg6::AVSTREAM_CODECPAR);
                if codecpar.is_null() {
                    return Err(MediaError::Backend(
                        "AVStream.codecpar pointer is null".to_string(),
                    ));
                }
                let tb: [i32; 2] = read_field(stream_ptr, abi_ffmpeg6::AVSTREAM_TIME_BASE);
                (codecpar, (tb[0], tb[1]))
            };

            // SAFETY: `codecpar` is non-null and ABI-verified.
            let codec_id: c_int = unsafe { read_field(codecpar, abi_ffmpeg6::AVCPAR_CODEC_ID) };
            let decoder = unsafe { find_decoder(codec_id) };
            if decoder.is_null() {
                return Err(MediaError::BackendUnavailable(format!(
                    "no FFmpeg decoder available for codec_id {codec_id}"
                )));
            }

            let codec_ctx = unsafe { alloc_ctx(decoder) };
            if codec_ctx.is_null() {
                return Err(MediaError::Backend(
                    "avcodec_alloc_context3 returned null".to_string(),
                ));
            }
            self.codec_ctx = codec_ctx;

            let p_rc = unsafe { params_to_ctx(self.codec_ctx, codecpar) };
            if p_rc < 0 {
                return Err(MediaError::Backend(format!(
                    "avcodec_parameters_to_context failed (code {p_rc})"
                )));
            }

            let o_rc = unsafe { open2(self.codec_ctx, decoder, ptr::null_mut()) };
            if o_rc < 0 {
                return Err(MediaError::Backend(format!(
                    "avcodec_open2 failed (code {o_rc})"
                )));
            }

            let packet = unsafe { pkt_alloc() };
            let frame = unsafe { frame_alloc() };
            if packet.is_null() || frame.is_null() {
                if !packet.is_null()
                    && let Some(free_pkt) = self.symbols.av_packet_free
                {
                    let mut p = packet;
                    unsafe { free_pkt(&mut p) };
                }
                if !frame.is_null()
                    && let Some(free_frame) = self.symbols.av_frame_free
                {
                    let mut f = frame;
                    unsafe { free_frame(&mut f) };
                }
                return Err(MediaError::Backend(
                    "failed to allocate AVPacket/AVFrame".to_string(),
                ));
            }

            self.packet = packet;
            self.frame = frame;
            self.video_stream_index = stream_idx;
            self.video_time_base = time_base;
            self.eof_reached = false;
            Ok(())
        }

        pub fn is_hw_device_active(&self) -> bool {
            !self.hw_device_ctx.is_null()
        }

        pub fn probe(&self) -> Result<MediaProbeInfo, MediaError> {
            self.check_abi_compatible()?;
            if self.format_ctx.is_null() {
                return Err(MediaError::BackendUnavailable(
                    "FFmpeg format context is null".to_string(),
                ));
            }

            // SAFETY: ABI version verified in `check_abi_compatible`; every pointer is
            // null-checked and every stream index is bounds-checked against `nb_streams`.
            let (nb_streams, streams, fmt_duration) = unsafe {
                let nb_streams: u32 = read_field(self.format_ctx, abi_ffmpeg6::AVFMT_NB_STREAMS);
                let streams: *const *mut c_void =
                    read_field(self.format_ctx, abi_ffmpeg6::AVFMT_STREAMS);
                let fmt_duration: i64 = read_field(self.format_ctx, abi_ffmpeg6::AVFMT_DURATION);
                (nb_streams, streams, fmt_duration)
            };

            if streams.is_null() || nb_streams == 0 {
                return Err(MediaError::Backend(
                    "AVFormatContext contains no streams".to_string(),
                ));
            }

            let mut video_stream: Option<(usize, *const c_void, *const c_void)> = None;
            let mut audio_stream: Option<(usize, *const c_void, *const c_void)> = None;
            let preferred_video = usize::try_from(self.video_stream_index).ok();

            for idx in 0..nb_streams as usize {
                // SAFETY: `idx < nb_streams` and `streams` is non-null.
                let stream_ptr = unsafe { *streams.add(idx) };
                if stream_ptr.is_null() {
                    continue;
                }
                let codecpar: *const c_void =
                    unsafe { read_field(stream_ptr, abi_ffmpeg6::AVSTREAM_CODECPAR) };
                if codecpar.is_null() {
                    continue;
                }
                let codec_type: c_int =
                    unsafe { read_field(codecpar, abi_ffmpeg6::AVCPAR_CODEC_TYPE) };
                if codec_type == AVMEDIA_TYPE_VIDEO {
                    if preferred_video == Some(idx) || video_stream.is_none() {
                        video_stream = Some((idx, stream_ptr, codecpar));
                    }
                } else if codec_type == AVMEDIA_TYPE_AUDIO && audio_stream.is_none() {
                    audio_stream = Some((idx, stream_ptr, codecpar));
                }
            }

            if video_stream.is_none() && audio_stream.is_none() {
                return Err(MediaError::Backend(
                    "no video or audio streams found in container".to_string(),
                ));
            }

            let mut duration_ticks = if fmt_duration != AV_NOPTS_VALUE && fmt_duration > 0 {
                // `AVFormatContext.duration` is in `AV_TIME_BASE` (1_000_000 ticks/sec).
                fmt_duration
            } else {
                0
            };

            let mut width = 0u32;
            let mut height = 0u32;
            let mut fps_num = 30u32;
            let mut fps_den = 1u32;
            let mut pixel_format = PixelFormat::Yuv420p;
            let mut color_space = ColorSpace::Rec709;
            let mut codec_name = String::from("unknown");

            if let Some((_, stream_ptr, codecpar)) = video_stream {
                // SAFETY: `stream_ptr` and `codecpar` are non-null and ABI-verified.
                let (w_i, h_i, av_fmt, av_csp, codec_id, avg_fps, r_fps, tb, st_dur) = unsafe {
                    (
                        read_field::<c_int>(codecpar, abi_ffmpeg6::AVCPAR_WIDTH),
                        read_field::<c_int>(codecpar, abi_ffmpeg6::AVCPAR_HEIGHT),
                        read_field::<c_int>(codecpar, abi_ffmpeg6::AVCPAR_FORMAT),
                        read_field::<c_int>(codecpar, abi_ffmpeg6::AVCPAR_COLOR_SPACE),
                        read_field::<c_int>(codecpar, abi_ffmpeg6::AVCPAR_CODEC_ID),
                        read_field::<[i32; 2]>(stream_ptr, abi_ffmpeg6::AVSTREAM_AVG_FRAME_RATE),
                        read_field::<[i32; 2]>(stream_ptr, abi_ffmpeg6::AVSTREAM_R_FRAME_RATE),
                        read_field::<[i32; 2]>(stream_ptr, abi_ffmpeg6::AVSTREAM_TIME_BASE),
                        read_field::<i64>(stream_ptr, abi_ffmpeg6::AVSTREAM_DURATION),
                    )
                };

                width = w_i.max(0) as u32;
                height = h_i.max(0) as u32;

                let chosen_fps = if avg_fps[0] > 0 && avg_fps[1] > 0 {
                    avg_fps
                } else if r_fps[0] > 0 && r_fps[1] > 0 {
                    r_fps
                } else {
                    [30, 1]
                };
                fps_num = chosen_fps[0] as u32;
                fps_den = chosen_fps[1] as u32;

                pixel_format = match av_fmt {
                    AV_PIX_FMT_NV12 | AV_PIX_FMT_VAAPI => PixelFormat::Nv12,
                    AV_PIX_FMT_YUV420P => PixelFormat::Yuv420p,
                    _ => PixelFormat::Yuv420p,
                };
                color_space = map_color_space(av_csp);

                if duration_ticks <= 0 && st_dur != AV_NOPTS_VALUE && st_dur > 0 {
                    duration_ticks = rescale_to_ticks(st_dur, tb[0], tb[1]).max(0);
                }

                codec_name = self.lookup_codec_name(codec_id);
            }

            let mut sample_rate = 0u32;
            let mut channels = 0u16;
            if let Some((_, stream_ptr, codecpar)) = audio_stream {
                // SAFETY: `stream_ptr` and `codecpar` are non-null and ABI-verified.
                let (sr_i, nb_ch_i, codec_id, tb, st_dur) = unsafe {
                    (
                        read_field::<c_int>(codecpar, abi_ffmpeg6::AVCPAR_SAMPLE_RATE),
                        read_field::<c_int>(codecpar, abi_ffmpeg6::AVCPAR_CH_LAYOUT_NB_CHANNELS),
                        read_field::<c_int>(codecpar, abi_ffmpeg6::AVCPAR_CODEC_ID),
                        read_field::<[i32; 2]>(stream_ptr, abi_ffmpeg6::AVSTREAM_TIME_BASE),
                        read_field::<i64>(stream_ptr, abi_ffmpeg6::AVSTREAM_DURATION),
                    )
                };
                sample_rate = sr_i.max(0) as u32;
                channels = u16::try_from(nb_ch_i.max(0)).unwrap_or(0);
                if duration_ticks <= 0 && st_dur != AV_NOPTS_VALUE && st_dur > 0 {
                    duration_ticks = rescale_to_ticks(st_dur, tb[0], tb[1]).max(0);
                }
                if video_stream.is_none() {
                    codec_name = self.lookup_codec_name(codec_id);
                }
            }

            let hw_accel = if self.is_hw_device_active() {
                HwInteropKind::LinuxVulkanDmaBuf
            } else {
                HwInteropKind::CpuFallback
            };

            Ok(MediaProbeInfo {
                width,
                height,
                duration_ticks,
                fps_num,
                fps_den,
                sample_rate,
                channels,
                pixel_format,
                color_space,
                codec_name,
                hw_accel,
            })
        }

        fn lookup_codec_name(&self, codec_id: c_int) -> String {
            if let Some(get_name) = self.symbols.avcodec_get_name {
                // SAFETY: `avcodec_get_name` returns a static NUL-terminated string.
                let ptr = unsafe { get_name(codec_id) };
                if !ptr.is_null() {
                    return unsafe { CStr::from_ptr(ptr) }
                        .to_string_lossy()
                        .into_owned();
                }
            }
            format!("codec-{codec_id}")
        }

        fn ensure_decode_ready(&self) -> Result<(), MediaError> {
            self.check_abi_compatible()?;
            let missing = self.symbols.missing_decode_symbols();
            if !missing.is_empty() {
                return Err(MediaError::BackendUnavailable(format!(
                    "missing required FFmpeg decode symbols: {}",
                    missing.join(", ")
                )));
            }
            if self.format_ctx.is_null()
                || self.codec_ctx.is_null()
                || self.packet.is_null()
                || self.frame.is_null()
                || self.video_stream_index < 0
            {
                return Err(MediaError::BackendUnavailable(
                    "FFmpeg video decoder context is not initialized".to_string(),
                ));
            }
            Ok(())
        }

        pub fn seek(&mut self, pts_ticks: i64) -> Result<(), MediaError> {
            if pts_ticks < 0 {
                return Err(MediaError::SeekOutOfRange {
                    pts_ticks,
                    duration_ticks: -1,
                });
            }
            self.ensure_decode_ready()?;
            let seek_fn = self.symbols.av_seek_frame.expect("checked ready");
            let flush_fn = self.symbols.avcodec_flush_buffers.expect("checked ready");

            let stream_ts =
                rescale_from_ticks(pts_ticks, self.video_time_base.0, self.video_time_base.1);
            // SAFETY: `format_ctx` and `codec_ctx` were verified non-null and initialized.
            let rc = unsafe {
                seek_fn(
                    self.format_ctx,
                    self.video_stream_index,
                    stream_ts,
                    AVSEEK_FLAG_BACKWARD,
                )
            };
            if rc < 0 {
                return Err(MediaError::Backend(format!(
                    "av_seek_frame failed for pts={pts_ticks} (code {rc})"
                )));
            }
            unsafe { flush_fn(self.codec_ctx) };
            self.eof_reached = false;
            Ok(())
        }

        pub fn decode_next_video(&mut self) -> Result<Option<DecodedFrame>, MediaError> {
            self.ensure_decode_ready()?;
            let receive_frame = self.symbols.avcodec_receive_frame.expect("checked ready");
            let read_frame = self.symbols.av_read_frame.expect("checked ready");
            let send_packet = self.symbols.avcodec_send_packet.expect("checked ready");
            let pkt_unref = self.symbols.av_packet_unref.expect("checked ready");
            let frame_unref = self.symbols.av_frame_unref.expect("checked ready");

            loop {
                // SAFETY: `codec_ctx` and `frame` are verified non-null and uniquely owned.
                let recv_rc = unsafe { receive_frame(self.codec_ctx, self.frame) };
                if recv_rc == 0 {
                    let converted = self.extract_current_frame();
                    unsafe { frame_unref(self.frame) };
                    return converted.map(Some);
                }
                if recv_rc == AVERROR_EOF {
                    return Ok(None);
                }
                if recv_rc != AVERROR_EAGAIN {
                    return Err(MediaError::Backend(format!(
                        "avcodec_receive_frame failed (code {recv_rc})"
                    )));
                }

                if self.eof_reached {
                    return Ok(None);
                }

                let read_rc = unsafe { read_frame(self.format_ctx, self.packet) };
                if read_rc == AVERROR_EOF {
                    self.eof_reached = true;
                    let drain_rc = unsafe { send_packet(self.codec_ctx, ptr::null()) };
                    if drain_rc < 0 && drain_rc != AVERROR_EOF && drain_rc != AVERROR_EAGAIN {
                        return Err(MediaError::Backend(format!(
                            "avcodec_send_packet drain failed (code {drain_rc})"
                        )));
                    }
                    continue;
                }
                if read_rc < 0 {
                    return Err(MediaError::Backend(format!(
                        "av_read_frame failed (code {read_rc})"
                    )));
                }

                // SAFETY: `self.packet` was populated by a successful `av_read_frame`.
                let pkt_stream_idx: c_int =
                    unsafe { read_field(self.packet, abi_ffmpeg6::AVPKT_STREAM_INDEX) };
                if pkt_stream_idx != self.video_stream_index {
                    unsafe { pkt_unref(self.packet) };
                    continue;
                }

                let send_rc = unsafe { send_packet(self.codec_ctx, self.packet) };
                unsafe { pkt_unref(self.packet) };
                if send_rc < 0 && send_rc != AVERROR_EAGAIN {
                    return Err(MediaError::Backend(format!(
                        "avcodec_send_packet failed (code {send_rc})"
                    )));
                }
            }
        }

        fn extract_current_frame(&self) -> Result<DecodedFrame, MediaError> {
            // SAFETY: Called immediately after `avcodec_receive_frame == 0` with ABI verified.
            let (
                width_i,
                height_i,
                pix_fmt,
                pts_raw,
                best_ts,
                dur_raw,
                key_frame,
                flags,
                range,
                spc,
            ) = unsafe {
                (
                    read_field::<c_int>(self.frame, abi_ffmpeg6::AVFRAME_WIDTH),
                    read_field::<c_int>(self.frame, abi_ffmpeg6::AVFRAME_HEIGHT),
                    read_field::<c_int>(self.frame, abi_ffmpeg6::AVFRAME_FORMAT),
                    read_field::<i64>(self.frame, abi_ffmpeg6::AVFRAME_PTS),
                    read_field::<i64>(self.frame, abi_ffmpeg6::AVFRAME_BEST_EFFORT_TS),
                    read_field::<i64>(self.frame, abi_ffmpeg6::AVFRAME_PKT_DURATION),
                    read_field::<c_int>(self.frame, abi_ffmpeg6::AVFRAME_KEY_FRAME),
                    read_field::<c_int>(self.frame, abi_ffmpeg6::AVFRAME_FLAGS),
                    read_field::<c_int>(self.frame, abi_ffmpeg6::AVFRAME_COLOR_RANGE),
                    read_field::<c_int>(self.frame, abi_ffmpeg6::AVFRAME_COLORSPACE),
                )
            };

            if width_i <= 0 || height_i <= 0 {
                return Err(MediaError::InvalidDimensions {
                    width: width_i.max(0) as u32,
                    height: height_i.max(0) as u32,
                });
            }
            let width = width_i as u32;
            let height = height_i as u32;
            let pts_val = if pts_raw != AV_NOPTS_VALUE {
                pts_raw
            } else {
                best_ts
            };
            let pts_ticks =
                rescale_to_ticks(pts_val, self.video_time_base.0, self.video_time_base.1);
            let duration_ticks =
                rescale_to_ticks(dur_raw, self.video_time_base.0, self.video_time_base.1);
            let keyframe = key_frame != 0 || (flags & AV_FRAME_FLAG_KEY) != 0;
            let color_space = map_color_space(spc);
            let color_range = map_color_range(range);

            let data_ptrs: [*const u8; 8] =
                unsafe { read_field(self.frame, abi_ffmpeg6::AVFRAME_DATA) };
            let linesizes: [c_int; 8] =
                unsafe { read_field(self.frame, abi_ffmpeg6::AVFRAME_LINESIZE) };

            match pix_fmt {
                AV_PIX_FMT_VAAPI => {
                    let va_export = self.symbols.va_export_surface_handle.ok_or_else(|| {
                        MediaError::BackendUnavailable(
                            "vaExportSurfaceHandle symbol not available for VA-API export"
                                .to_string(),
                        )
                    })?;
                    if self.hw_device_ctx.is_null() {
                        return Err(MediaError::BackendUnavailable(
                            "VA-API hw_device_ctx is null; cannot export DRM_PRIME_2 surface"
                                .to_string(),
                        ));
                    }
                    // SAFETY: Walk `AVBufferRef -> AVHWDeviceContext -> AVVAAPIDeviceContext`
                    // with explicit null checks at every level.
                    let va_display: *mut c_void = unsafe {
                        let hw_dev_ctx: *const c_void =
                            read_field(self.hw_device_ctx, abi_ffmpeg6::AVBUFFERREF_DATA);
                        if hw_dev_ctx.is_null() {
                            return Err(MediaError::Backend(
                                "AVBufferRef.data for hw_device_ctx is null".to_string(),
                            ));
                        }
                        let hwctx: *const c_void =
                            read_field(hw_dev_ctx, abi_ffmpeg6::AVHWDEVCTX_HWCTX);
                        if hwctx.is_null() {
                            return Err(MediaError::Backend(
                                "AVHWDeviceContext.hwctx is null".to_string(),
                            ));
                        }
                        read_field(hwctx, abi_ffmpeg6::AVVAAPIDEVCTX_DISPLAY)
                    };
                    if va_display.is_null() {
                        return Err(MediaError::Backend(
                            "AVVAAPIDeviceContext.display (VADisplay) is null".to_string(),
                        ));
                    }

                    // For `AV_PIX_FMT_VAAPI`, `AVFrame.data[3]` encodes `VASurfaceID`.
                    let surface_id = data_ptrs[3] as usize as u32;
                    let mut prime = VaDrmPrimeSurfaceDescriptor::default();
                    let va_rc = unsafe {
                        va_export(
                            va_display,
                            surface_id,
                            VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2,
                            VA_EXPORT_SURFACE_FLAGS,
                            (&mut prime as *mut VaDrmPrimeSurfaceDescriptor).cast::<c_void>(),
                        )
                    };
                    if va_rc != VA_STATUS_SUCCESS {
                        return Err(MediaError::Backend(format!(
                            "vaExportSurfaceHandle failed for surface {surface_id} (status {va_rc})"
                        )));
                    }
                    let dmabuf = drm_prime_to_dmabuf_descriptor(&prime)?;
                    Ok(DecodedFrame {
                        meta: VideoFrameMeta {
                            width,
                            height,
                            pts_ticks,
                            duration_ticks,
                            format: PixelFormat::Nv12,
                            color_space,
                            color_range,
                            keyframe,
                        },
                        payload: FramePayload::HwSurface(HwFrameHandle::LinuxDmaBuf(dmabuf)),
                    })
                }
                AV_PIX_FMT_NV12 | AV_PIX_FMT_YUV420P => {
                    let format = if pix_fmt == AV_PIX_FMT_NV12 {
                        PixelFormat::Nv12
                    } else {
                        PixelFormat::Yuv420p
                    };
                    let plane_count = format.plane_count();
                    let half_h = (height / 2) as usize;
                    let half_w = (width / 2) as usize;
                    let mut slices: Vec<&[u8]> = Vec::with_capacity(plane_count);
                    let mut strides: Vec<usize> = Vec::with_capacity(plane_count);
                    for i in 0..plane_count {
                        let ptr = data_ptrs[i];
                        let ls = linesizes[i];
                        if ptr.is_null() || ls <= 0 {
                            return Err(MediaError::Backend(format!(
                                "invalid software plane {i} (null={}, linesize={ls})",
                                ptr.is_null()
                            )));
                        }
                        let stride = ls as usize;
                        let (rows, row_bytes) = if i == 0 {
                            (height as usize, width as usize)
                        } else if format == PixelFormat::Nv12 {
                            (half_h, width as usize)
                        } else {
                            (half_h, half_w)
                        };
                        if rows == 0 || stride < row_bytes {
                            return Err(MediaError::BufferSizeMismatch {
                                expected: row_bytes,
                                actual: stride,
                            });
                        }
                        let byte_len = (rows - 1)
                            .checked_mul(stride)
                            .and_then(|v| v.checked_add(row_bytes))
                            .ok_or(MediaError::InvalidDimensions { width, height })?;
                        // SAFETY: `AVFrame` is live until `av_frame_unref` runs after this
                        // function returns, and `ptr`/`ls` were validated non-null/positive.
                        let slice = unsafe { std::slice::from_raw_parts(ptr, byte_len) };
                        slices.push(slice);
                        strides.push(stride);
                    }
                    let planes = decode_sw_planes_from_nv12_yuv420p(
                        format, width, height, &slices, &strides,
                    )?;
                    Ok(DecodedFrame {
                        meta: VideoFrameMeta {
                            width,
                            height,
                            pts_ticks,
                            duration_ticks,
                            format,
                            color_space,
                            color_range,
                            keyframe,
                        },
                        payload: FramePayload::CpuPlanes(planes),
                    })
                }
                other => Err(MediaError::Backend(format!(
                    "unsupported FFmpeg AVFrame pixel format {other}"
                ))),
            }
        }
    }

    impl Drop for DecoderState {
        fn drop(&mut self) {
            if !self.frame.is_null()
                && let Some(free_frame) = self.symbols.av_frame_free
            {
                // SAFETY: `frame` was allocated by `av_frame_alloc`.
                unsafe { free_frame(&mut self.frame) };
            }
            if !self.packet.is_null()
                && let Some(free_pkt) = self.symbols.av_packet_free
            {
                // SAFETY: `packet` was allocated by `av_packet_alloc`.
                unsafe { free_pkt(&mut self.packet) };
            }
            if !self.codec_ctx.is_null()
                && let Some(free_ctx) = self.symbols.avcodec_free_context
            {
                // SAFETY: `codec_ctx` was allocated by `avcodec_alloc_context3`.
                unsafe { free_ctx(&mut self.codec_ctx) };
            }
            if !self.hw_device_ctx.is_null()
                && let Some(unref) = self.symbols.av_buffer_unref
            {
                // SAFETY: `hw_device_ctx` was returned by `av_hwdevice_ctx_create`.
                unsafe { unref(&mut self.hw_device_ctx) };
            }
            if !self.format_ctx.is_null() {
                // SAFETY: `format_ctx` was initialized by `avformat_open_input`.
                unsafe { (self.symbols.avformat_close_input)(&mut self.format_ctx) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vulkan_surface::DrmFormat;

    #[test]
    fn probe_runs_without_panicking() {
        let support = probe_ffmpeg_vaapi_support();
        assert_eq!(
            support.is_decode_ready(),
            support.libavformat && support.libavcodec && support.libavutil
        );
        assert_eq!(
            support.is_vaapi_zero_copy_ready(),
            support.is_decode_ready() && support.libva && support.render_node.is_some()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dynamic_symbol_table_coverage() {
        match linux_ffi::try_load_system_symbols() {
            Ok((support, symbols)) => {
                let missing = symbols.missing_decode_symbols();
                println!(
                    "[vpaint-video-media] ffmpeg symbols loaded: support={support:?} abi={:?} missing={missing:?} vaExportSurfaceHandle={}",
                    symbols.abi_major_versions(),
                    symbols.has_va_export_surface_handle(),
                );
                assert!(
                    missing.is_empty(),
                    "expected all FFmpeg decode symbols to resolve, missing: {missing:?}"
                );
                if support.libva {
                    assert!(
                        symbols.has_va_export_surface_handle(),
                        "expected vaExportSurfaceHandle in libva"
                    );
                }
            }
            Err(err) => {
                assert!(matches!(err, MediaError::BackendUnavailable(_)));
            }
        }
    }

    #[test]
    fn open_nonexistent_fails_cleanly() {
        let err = match FfmpegVaapiDecoder::open(Path::new("/nonexistent.mp4")) {
            Ok(_) => panic!("expected error opening nonexistent file without decoder support"),
            Err(err) => err,
        };
        if probe_ffmpeg_vaapi_support().is_decode_ready() {
            assert!(matches!(err, MediaError::Io(_) | MediaError::Backend(_)));
        } else {
            assert!(matches!(err, MediaError::BackendUnavailable(_)));
        }
    }

    #[test]
    fn sw_plane_helper_copies_padded_nv12() {
        // 4x2 frame with stride 8 (4 bytes padding per row) and tight last row.
        let y_src = [
            10u8, 11, 12, 13, 0xaa, 0xaa, 0xaa, 0xaa, // row 0
            20, 21, 22, 23, // row 1 (no trailing pad required)
        ];
        let uv_src = [128u8, 140, 130, 142];
        let planes = decode_sw_planes_from_nv12_yuv420p(
            PixelFormat::Nv12,
            4,
            2,
            &[&y_src, &uv_src],
            &[8, 4],
        )
        .expect("padded NV12");
        assert_eq!(planes.len(), 2);
        assert_eq!(planes[0].width, 4);
        assert_eq!(planes[0].height, 2);
        assert_eq!(planes[0].stride, 4);
        assert_eq!(planes[0].data, vec![10, 11, 12, 13, 20, 21, 22, 23]);
        assert_eq!(planes[1].width, 2);
        assert_eq!(planes[1].height, 1);
        assert_eq!(planes[1].stride, 4);
        assert_eq!(planes[1].data, vec![128, 140, 130, 142]);
    }

    #[test]
    fn sw_plane_helper_copies_padded_yuv420p() {
        // 4x4 frame with padded strides: Y stride 6, U stride 4, V stride 5.
        let mut y_src = Vec::new();
        for r in 0u8..4 {
            y_src.extend_from_slice(&[r * 10, r * 10 + 1, r * 10 + 2, r * 10 + 3, 0xff, 0xff]);
        }
        let u_src = [1u8, 2, 0xee, 0xee, 3, 4];
        let v_src = [5u8, 6, 0xdd, 0xdd, 0xdd, 7, 8];
        let planes = decode_sw_planes_from_nv12_yuv420p(
            PixelFormat::Yuv420p,
            4,
            4,
            &[&y_src, &u_src, &v_src],
            &[6, 4, 5],
        )
        .expect("padded YUV420P");
        assert_eq!(planes.len(), 3);
        assert_eq!(planes[0].stride, 4);
        assert_eq!(planes[0].data.len(), 16);
        assert_eq!(&planes[0].data[0..4], &[0, 1, 2, 3]);
        assert_eq!(&planes[0].data[12..16], &[30, 31, 32, 33]);
        assert_eq!(planes[1].width, 2);
        assert_eq!(planes[1].height, 2);
        assert_eq!(planes[1].stride, 2);
        assert_eq!(planes[1].data, vec![1, 2, 3, 4]);
        assert_eq!(planes[2].data, vec![5, 6, 7, 8]);
    }

    #[test]
    fn sw_plane_helper_rejects_invalid_inputs() {
        let buf = [0u8; 64];
        assert!(matches!(
            decode_sw_planes_from_nv12_yuv420p(PixelFormat::Rgba8, 4, 4, &[&buf], &[16]),
            Err(MediaError::UnsupportedFormat(PixelFormat::Rgba8))
        ));
        assert!(matches!(
            decode_sw_planes_from_nv12_yuv420p(PixelFormat::Nv12, 3, 4, &[&buf, &buf], &[4, 4]),
            Err(MediaError::InvalidDimensions {
                width: 3,
                height: 4
            })
        ));
        assert!(matches!(
            decode_sw_planes_from_nv12_yuv420p(PixelFormat::Yuv420p, 4, 4, &[&buf, &buf], &[4, 2]),
            Err(MediaError::BufferSizeMismatch {
                expected: 3,
                actual: 2
            })
        ));
        assert!(matches!(
            decode_sw_planes_from_nv12_yuv420p(PixelFormat::Nv12, 4, 2, &[&buf, &buf], &[2, 4]),
            Err(MediaError::BufferSizeMismatch {
                expected: 4,
                actual: 2
            })
        ));
        assert!(matches!(
            decode_sw_planes_from_nv12_yuv420p(
                PixelFormat::Nv12,
                4,
                2,
                &[&buf[..6], &buf],
                &[4, 4]
            ),
            Err(MediaError::BufferSizeMismatch {
                expected: 8,
                actual: 6
            })
        ));
    }

    #[test]
    fn drm_prime_maps_single_layer_nv12() {
        let mut desc = VaDrmPrimeSurfaceDescriptor {
            fourcc: DrmFormat::NV12,
            width: 1920,
            height: 1080,
            num_objects: 1,
            num_layers: 1,
            ..Default::default()
        };
        desc.objects[0] = VaDrmPrimeObject {
            fd: 11,
            size: 1920 * 1080 * 3 / 2,
            drm_format_modifier: 0,
        };
        desc.layers[0] = VaDrmPrimeLayer {
            drm_format: DrmFormat::NV12,
            num_planes: 2,
            object_index: [0, 0, 0, 0],
            offset: [0, 1920 * 1080, 0, 0],
            pitch: [1920, 1920, 0, 0],
        };

        let mapped = drm_prime_to_dmabuf_descriptor(&desc).expect("valid 1-layer NV12");
        assert_eq!(mapped.fd, 11);
        assert_eq!(mapped.width, 1920);
        assert_eq!(mapped.height, 1080);
        assert_eq!(mapped.drm_fourcc, DrmFormat::NV12);
        assert_eq!(mapped.modifier, 0);
        assert_eq!(mapped.plane_count, 2);
        assert_eq!(mapped.plane_offsets, [0, 1920 * 1080, 0, 0]);
        assert_eq!(mapped.plane_strides, [1920, 1920, 0, 0]);
    }

    #[test]
    fn drm_prime_maps_two_layer_nv12() {
        let mut desc = VaDrmPrimeSurfaceDescriptor {
            fourcc: DrmFormat::NV12,
            width: 1280,
            height: 720,
            num_objects: 1,
            num_layers: 2,
            ..Default::default()
        };
        desc.objects[0] = VaDrmPrimeObject {
            fd: 17,
            size: 1280 * 720 * 3 / 2,
            drm_format_modifier: 0x0100_0000_0000_0001,
        };
        desc.layers[0] = VaDrmPrimeLayer {
            drm_format: DrmFormat::fourcc(b'R', b'8', b' ', b' '),
            num_planes: 1,
            object_index: [0, 0, 0, 0],
            offset: [0, 0, 0, 0],
            pitch: [1280, 0, 0, 0],
        };
        desc.layers[1] = VaDrmPrimeLayer {
            drm_format: DrmFormat::fourcc(b'G', b'R', b'8', b'8'),
            num_planes: 1,
            object_index: [0, 0, 0, 0],
            offset: [1280 * 720, 0, 0, 0],
            pitch: [1280, 0, 0, 0],
        };

        let mapped = drm_prime_to_dmabuf_descriptor(&desc).expect("valid 2-layer NV12");
        assert_eq!(mapped.fd, 17);
        assert_eq!(mapped.width, 1280);
        assert_eq!(mapped.height, 720);
        assert_eq!(mapped.drm_fourcc, DrmFormat::NV12);
        assert_eq!(mapped.modifier, 0x0100_0000_0000_0001);
        assert_eq!(mapped.plane_count, 2);
        assert_eq!(mapped.plane_offsets, [0, 1280 * 720, 0, 0]);
        assert_eq!(mapped.plane_strides, [1280, 1280, 0, 0]);
    }

    #[test]
    fn drm_prime_rejects_invalid_and_empty_descriptors() {
        let empty = VaDrmPrimeSurfaceDescriptor::default();
        assert!(matches!(
            drm_prime_to_dmabuf_descriptor(&empty),
            Err(MediaError::InvalidDmaBuf(_))
        ));

        let mut bad_obj = VaDrmPrimeSurfaceDescriptor {
            fourcc: DrmFormat::NV12,
            width: 640,
            height: 360,
            num_objects: 1,
            num_layers: 1,
            ..Default::default()
        };
        bad_obj.objects[0] = VaDrmPrimeObject {
            fd: 9,
            size: 0,
            drm_format_modifier: 0,
        };
        bad_obj.layers[0] = VaDrmPrimeLayer {
            drm_format: DrmFormat::NV12,
            num_planes: 2,
            object_index: [0, 2, 0, 0],
            offset: [0, 640 * 360, 0, 0],
            pitch: [640, 640, 0, 0],
        };
        assert!(matches!(
            drm_prime_to_dmabuf_descriptor(&bad_obj),
            Err(MediaError::InvalidDmaBuf(_))
        ));

        let mut multi_fd = VaDrmPrimeSurfaceDescriptor {
            fourcc: DrmFormat::NV12,
            width: 640,
            height: 360,
            num_objects: 2,
            num_layers: 2,
            ..Default::default()
        };
        multi_fd.objects[0] = VaDrmPrimeObject {
            fd: 4,
            size: 0,
            drm_format_modifier: 0,
        };
        multi_fd.objects[1] = VaDrmPrimeObject {
            fd: 5,
            size: 0,
            drm_format_modifier: 0,
        };
        multi_fd.layers[0] = VaDrmPrimeLayer {
            drm_format: DrmFormat::fourcc(b'R', b'8', b' ', b' '),
            num_planes: 1,
            object_index: [0, 0, 0, 0],
            offset: [0, 0, 0, 0],
            pitch: [640, 0, 0, 0],
        };
        multi_fd.layers[1] = VaDrmPrimeLayer {
            drm_format: DrmFormat::fourcc(b'G', b'R', b'8', b'8'),
            num_planes: 1,
            object_index: [1, 0, 0, 0],
            offset: [0, 0, 0, 0],
            pitch: [640, 0, 0, 0],
        };
        assert!(matches!(
            drm_prime_to_dmabuf_descriptor(&multi_fd),
            Err(MediaError::InvalidDmaBuf(_))
        ));
    }

    #[test]
    fn yuv_to_rgba8_roundtrip_nv12_and_yuv420p() {
        use crate::synthetic::rgba_to_nv12_bt709;

        // 4x4 grid of uniform 2x2 color blocks so 4:2:0 subsampling is lossless apart from rounding.
        let blocks: [[u8; 4]; 4] = [
            [255, 0, 0, 255],     // red
            [0, 255, 0, 255],     // green
            [0, 0, 255, 255],     // blue
            [235, 235, 235, 255], // light gray
        ];
        let mut rgba = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4 {
            for x in 0..4 {
                let b = (y / 2) * 2 + (x / 2);
                rgba.extend_from_slice(&blocks[b]);
            }
        }

        let nv12_planes = rgba_to_nv12_bt709(&rgba, 4, 4);
        let from_nv12 =
            nv12_or_yuv420p_to_rgba8(&nv12_planes, PixelFormat::Nv12, 4, 4).expect("nv12 decode");
        assert_eq!(from_nv12.len(), rgba.len());
        for (i, (&got, &want)) in from_nv12.iter().zip(rgba.iter()).enumerate() {
            assert!(
                (i32::from(got) - i32::from(want)).abs() <= 2,
                "NV12 roundtrip mismatch at byte {i}: got {got}, want {want}"
            );
        }

        // De-interleave UV into separate U and V planes to test YUV420P.
        let uv = &nv12_planes[1].data;
        let mut u_data = Vec::with_capacity(uv.len() / 2);
        let mut v_data = Vec::with_capacity(uv.len() / 2);
        for pair in uv.as_chunks::<2>().0 {
            u_data.push(pair[0]);
            v_data.push(pair[1]);
        }
        let yuv420p_planes = vec![
            nv12_planes[0].clone(),
            CpuPlane {
                data: u_data,
                stride: 2,
                width: 2,
                height: 2,
            },
            CpuPlane {
                data: v_data,
                stride: 2,
                width: 2,
                height: 2,
            },
        ];
        let from_yuv420p = nv12_or_yuv420p_to_rgba8(&yuv420p_planes, PixelFormat::Yuv420p, 4, 4)
            .expect("yuv420p decode");
        assert_eq!(from_yuv420p, from_nv12);
    }

    #[test]
    fn yuv_to_rgba8_rejects_invalid_inputs() {
        let y = CpuPlane {
            data: vec![16u8; 4 * 4],
            stride: 4,
            width: 4,
            height: 4,
        };
        let uv = CpuPlane {
            data: vec![128u8; 4 * 2],
            stride: 4,
            width: 2,
            height: 2,
        };
        let u = CpuPlane {
            data: vec![128u8; 2 * 2],
            stride: 2,
            width: 2,
            height: 2,
        };

        assert!(
            nv12_or_yuv420p_to_rgba8(&[y.clone(), uv.clone()], PixelFormat::Nv12, 0, 4).is_none()
        );
        assert!(
            nv12_or_yuv420p_to_rgba8(&[y.clone(), uv.clone()], PixelFormat::Rgba8, 4, 4).is_none()
        );
        assert!(
            nv12_or_yuv420p_to_rgba8(std::slice::from_ref(&y), PixelFormat::Nv12, 4, 4).is_none()
        );
        assert!(
            nv12_or_yuv420p_to_rgba8(&[y.clone(), u.clone()], PixelFormat::Yuv420p, 4, 4).is_none()
        );

        let short_y = CpuPlane {
            data: vec![16u8; 8],
            stride: 4,
            width: 4,
            height: 4,
        };
        assert!(nv12_or_yuv420p_to_rgba8(&[short_y, uv], PixelFormat::Nv12, 4, 4).is_none());

        let bad_stride = CpuPlane {
            data: vec![128u8; 16],
            stride: 1,
            width: 2,
            height: 2,
        };
        assert!(
            nv12_or_yuv420p_to_rgba8(&[y, u.clone(), bad_stride], PixelFormat::Yuv420p, 4, 4)
                .is_none()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ffmpeg_probe_reads_synthetic_avi_metadata() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let Ok((_, symbols)) = linux_ffi::try_load_system_symbols() else {
            return;
        };
        if symbols.abi_major_versions() != Some((60, 60, 58)) {
            return;
        }

        fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(8 + data.len() + 1);
            out.extend_from_slice(tag);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
            if !data.len().is_multiple_of(2) {
                out.push(0);
            }
            out
        }
        fn list(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(12 + body.len());
            out.extend_from_slice(b"LIST");
            out.extend_from_slice(&((4 + body.len()) as u32).to_le_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out
        }

        let (w, h, fps_num, fps_den, nframes): (u32, u32, u32, u32, u32) = (32, 24, 25, 1, 5);
        let frame_size = w * h * 3 / 2;

        let mut avih = Vec::with_capacity(56);
        for v in [
            1_000_000 * fps_den / fps_num,
            frame_size * fps_num / fps_den,
            0,
            0x10,
            nframes,
            0,
            1,
            frame_size,
            w,
            h,
            0,
            0,
            0,
            0,
        ] {
            avih.extend_from_slice(&v.to_le_bytes());
        }

        let mut strh = Vec::with_capacity(56);
        strh.extend_from_slice(b"vids");
        strh.extend_from_slice(b"I420");
        strh.extend_from_slice(&0u32.to_le_bytes());
        strh.extend_from_slice(&0u16.to_le_bytes());
        strh.extend_from_slice(&0u16.to_le_bytes());
        for v in [0u32, fps_den, fps_num, 0, nframes, frame_size, 0, 0] {
            strh.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0i16, 0, w as i16, h as i16] {
            strh.extend_from_slice(&v.to_le_bytes());
        }

        let mut strf = Vec::with_capacity(40);
        strf.extend_from_slice(&40u32.to_le_bytes());
        strf.extend_from_slice(&(w as i32).to_le_bytes());
        strf.extend_from_slice(&(h as i32).to_le_bytes());
        strf.extend_from_slice(&1u16.to_le_bytes());
        strf.extend_from_slice(&12u16.to_le_bytes());
        strf.extend_from_slice(b"I420");
        strf.extend_from_slice(&frame_size.to_le_bytes());
        for _ in 0..4 {
            strf.extend_from_slice(&0i32.to_le_bytes());
        }

        let mut strl_body = chunk(b"strh", &strh);
        strl_body.extend_from_slice(&chunk(b"strf", &strf));
        let mut hdrl_body = chunk(b"avih", &avih);
        hdrl_body.extend_from_slice(&list(b"strl", &strl_body));
        let hdrl = list(b"hdrl", &hdrl_body);

        let mut movi_body = Vec::new();
        let frame_bytes = vec![16u8; frame_size as usize];
        for _ in 0..nframes {
            movi_body.extend_from_slice(&chunk(b"00dc", &frame_bytes));
        }
        let movi = list(b"movi", &movi_body);

        let mut avi = Vec::with_capacity(12 + hdrl.len() + movi.len());
        avi.extend_from_slice(b"RIFF");
        avi.extend_from_slice(&((4 + hdrl.len() + movi.len()) as u32).to_le_bytes());
        avi.extend_from_slice(b"AVI ");
        avi.extend_from_slice(&hdrl);
        avi.extend_from_slice(&movi);

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "vpaint-media-probe-{}-{unique}.avi",
            std::process::id()
        ));
        std::fs::write(&path, &avi).expect("write temp avi");

        let decoder = FfmpegVaapiDecoder::open(&path).expect("open temp avi");
        let info = decoder.probe().expect("probe temp avi");
        let _ = std::fs::remove_file(&path);

        assert_eq!(info.width, 32);
        assert_eq!(info.height, 24);
        assert_eq!(info.fps_num, 25);
        assert_eq!(info.fps_den, 1);
        assert_eq!(info.duration_ticks, 200_000);
        assert_eq!(info.pixel_format, PixelFormat::Yuv420p);
        assert_eq!(info.codec_name, "rawvideo");
    }
}
