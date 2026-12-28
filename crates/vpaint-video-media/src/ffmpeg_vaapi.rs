//! Runtime-loaded FFmpeg/VA-API DMA-BUF decoder and `DRM_PRIME_2` mapping helpers.
//!
//! Uses `libloading` at runtime so builds have zero compile-time C library link
//! dependencies on `libav*` or `libva`.

use std::path::Path;

use crate::decoder::{MediaDecoder, MediaError, MediaProbeInfo};
use crate::format::DecodedFrame;
use crate::vulkan_surface::{DmaBufDescriptor, HwInteropKind};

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

/// Runtime-loaded FFmpeg/VA-API decoder handle.
///
/// Opens container inputs via dynamically loaded `libavformat`, `libavcodec`, and
/// `libavutil`, optionally initializing a VA-API hardware device context when `libva`
/// and a DRM render node are present. Frame decoding and seek operations are explicitly
/// reported as errors until full packet/frame decode loops are wired on a host with
/// FFmpeg runtime libraries installed.
pub struct FfmpegVaapiDecoder {
    support: FfmpegVaapiSupport,
    #[cfg(target_os = "linux")]
    inner: linux_ffi::DecoderState,
}

// SAFETY: On Linux, `DecoderState` uniquely owns its `AVFormatContext` and optional
// `AVBufferRef` pointers and only mutates them through `&mut self` or `Drop`.
unsafe impl Send for FfmpegVaapiDecoder {}

impl FfmpegVaapiDecoder {
    /// Probes runtime libraries and opens `path` through FFmpeg if available.
    pub fn open(path: &Path) -> Result<Self, MediaError> {
        #[cfg(target_os = "linux")]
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
        Err(MediaError::BackendUnavailable(
            "FFmpeg stream probing metadata extraction is not yet implemented".to_string(),
        ))
    }

    fn seek(&mut self, _pts_ticks: i64) -> Result<(), MediaError> {
        Err(MediaError::BackendUnavailable(
            "FFmpeg seek is not yet implemented".to_string(),
        ))
    }

    fn decode_next_video(&mut self) -> Result<Option<DecodedFrame>, MediaError> {
        Err(MediaError::BackendUnavailable(
            "FFmpeg video packet decode loop is not yet implemented".to_string(),
        ))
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

#[cfg(target_os = "linux")]
mod linux_ffi {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use libloading::Library;

    use super::FfmpegVaapiSupport;
    use crate::decoder::MediaError;

    const AVFORMAT_SONAMES: &[&str] = &[
        "libavformat.so.61",
        "libavformat.so.60",
        "libavformat.so.59",
        "libavformat.so.58",
        "libavformat.so",
    ];
    const AVCODEC_SONAMES: &[&str] = &[
        "libavcodec.so.61",
        "libavcodec.so.60",
        "libavcodec.so.59",
        "libavcodec.so.58",
        "libavcodec.so",
    ];
    const AVUTIL_SONAMES: &[&str] = &[
        "libavutil.so.59",
        "libavutil.so.58",
        "libavutil.so.57",
        "libavutil.so.56",
        "libavutil.so",
    ];
    const LIBVA_SONAMES: &[&str] = &["libva.so.2", "libva.so"];
    const RENDER_NODES: &[&str] = &["/dev/dri/renderD128", "/dev/dri/renderD129"];

    /// `enum AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI` from `<libavutil/hwcontext.h>`.
    const AV_HWDEVICE_TYPE_VAAPI: c_int = 3;

    type AvFormatOpenInputFn = unsafe extern "C" fn(
        *mut *mut c_void,
        *const c_char,
        *const c_void,
        *mut *mut c_void,
    ) -> c_int;
    type AvFormatFindStreamInfoFn = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int;
    type AvFormatCloseInputFn = unsafe extern "C" fn(*mut *mut c_void);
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

    pub fn probe() -> FfmpegVaapiSupport {
        FfmpegVaapiSupport {
            libavformat: try_load_any(AVFORMAT_SONAMES).is_some(),
            libavcodec: try_load_any(AVCODEC_SONAMES).is_some(),
            libavutil: try_load_any(AVUTIL_SONAMES).is_some(),
            libva: try_load_any(LIBVA_SONAMES).is_some(),
            render_node: find_render_node(),
        }
    }

    struct FfmpegSymbols {
        avformat_open_input: AvFormatOpenInputFn,
        avformat_find_stream_info: AvFormatFindStreamInfoFn,
        avformat_close_input: AvFormatCloseInputFn,
        av_hwdevice_ctx_create: AvHwDeviceCtxCreateFn,
        av_buffer_unref: Option<AvBufferUnrefFn>,
        _va_export_surface_handle: Option<VaExportSurfaceHandleFn>,
        // Keep backing libraries alive for as long as the decoder holds contexts/symbols.
        _libavformat: Library,
        _libavcodec: Library,
        _libavutil: Library,
        _libva: Option<Library>,
    }

    impl FfmpegSymbols {
        fn load(
            libavformat: Library,
            libavcodec: Library,
            libavutil: Library,
            libva: Option<Library>,
        ) -> Result<Self, MediaError> {
            // SAFETY: Symbol signatures match FFmpeg's public C ABI (`libavformat/avformat.h`,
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
            let av_buffer_unref = unsafe {
                libavutil
                    .get::<AvBufferUnrefFn>(b"av_buffer_unref\0")
                    .ok()
                    .map(|sym| *sym)
            };
            let va_export_surface_handle = libva.as_ref().and_then(|va| {
                // SAFETY: Matches `vaExportSurfaceHandle` in `<va/va.h>`.
                unsafe {
                    va.get::<VaExportSurfaceHandleFn>(b"vaExportSurfaceHandle\0")
                        .ok()
                        .map(|sym| *sym)
                }
            });

            Ok(Self {
                avformat_open_input,
                avformat_find_stream_info,
                avformat_close_input,
                av_hwdevice_ctx_create,
                av_buffer_unref,
                _va_export_surface_handle: va_export_surface_handle,
                _libavformat: libavformat,
                _libavcodec: libavcodec,
                _libavutil: libavutil,
                _libva: libva,
            })
        }
    }

    pub struct DecoderState {
        format_ctx: *mut c_void,
        hw_device_ctx: *mut c_void,
        symbols: FfmpegSymbols,
    }

    impl DecoderState {
        pub fn open(path: &Path) -> Result<(FfmpegVaapiSupport, Self), MediaError> {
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
                render_node: render_node.clone(),
            };

            let (Some(avformat), Some(avcodec), Some(avutil)) =
                (libavformat, libavcodec, libavutil)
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

            // SAFETY: `format_ctx` was initialized by a successful `avformat_open_input`.
            let info_rc =
                unsafe { (symbols.avformat_find_stream_info)(format_ctx, ptr::null_mut()) };
            if info_rc < 0 {
                unsafe {
                    (symbols.avformat_close_input)(&mut format_ctx);
                }
                return Err(MediaError::Backend(format!(
                    "avformat_find_stream_info failed for {:?} (code {info_rc})",
                    path
                )));
            }

            let mut hw_device_ctx: *mut c_void = ptr::null_mut();
            if support.is_vaapi_zero_copy_ready()
                && let Some(node) = render_node.as_deref()
                && let Ok(c_node) = CString::new(node)
            {
                // Best-effort VA-API device context initialization; failures leave
                // `hw_device_ctx` null so CPU fallback remains available.
                // SAFETY: `hw_device_ctx` is a valid out-pointer and `c_node` is NUL-terminated.
                let hw_rc = unsafe {
                    (symbols.av_hwdevice_ctx_create)(
                        &mut hw_device_ctx,
                        AV_HWDEVICE_TYPE_VAAPI,
                        c_node.as_ptr(),
                        ptr::null_mut(),
                        0,
                    )
                };
                if hw_rc < 0 {
                    hw_device_ctx = ptr::null_mut();
                }
            }

            Ok((
                support,
                Self {
                    format_ctx,
                    hw_device_ctx,
                    symbols,
                },
            ))
        }

        pub fn is_hw_device_active(&self) -> bool {
            !self.hw_device_ctx.is_null()
        }
    }

    impl Drop for DecoderState {
        fn drop(&mut self) {
            if !self.hw_device_ctx.is_null()
                && let Some(unref) = self.symbols.av_buffer_unref
            {
                // SAFETY: `hw_device_ctx` was returned by `av_hwdevice_ctx_create`.
                unsafe {
                    unref(&mut self.hw_device_ctx);
                }
            }
            if !self.format_ctx.is_null() {
                // SAFETY: `format_ctx` was initialized by `avformat_open_input`.
                unsafe {
                    (self.symbols.avformat_close_input)(&mut self.format_ctx);
                }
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
}
