//! Modular video media interfaces, frame formats, hardware surface descriptors,
//! GOP caching, and a deterministic zero-dependency synthetic decoder.

pub mod decoder;
pub mod export;
pub mod ffmpeg_vaapi;
pub mod format;
pub mod gop;
pub mod synthetic;
pub mod vulkan_surface;

pub use decoder::{MediaDecoder, MediaEncoder, MediaError, MediaProbeInfo};
pub use export::{
    ExportCodec, ExportConfig, FfmpegSequenceExporter, build_audio_mux_args, build_ffmpeg_args,
};
pub use ffmpeg_vaapi::{
    FfmpegVaapiDecoder, FfmpegVaapiSupport, VaDrmPrimeLayer, VaDrmPrimeObject,
    VaDrmPrimeSurfaceDescriptor, decode_sw_planes_from_nv12_yuv420p,
    drm_prime_to_dmabuf_descriptor, is_native_ffmpeg_compiled, nv12_or_yuv420p_to_rgba8,
    probe_ffmpeg_vaapi_support,
};
pub use format::{
    ColorRange, ColorSpace, CpuPlane, DecodedFrame, FramePayload, PixelFormat, VideoFrameMeta,
};
pub use gop::{EncodedPacket, GopRingBuffer, PacketCache};
pub use synthetic::{
    DEFAULT_TIMEBASE_TICKS_PER_SEC, SyntheticMediaDecoder, SyntheticScene, rgba_to_nv12_bt709,
};
pub use vulkan_surface::{
    DmaBufDescriptor, DrmFormat, FutureD3d11Descriptor, HwFrameHandle, HwInteropKind,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_meta(pts_ticks: i64, keyframe: bool) -> VideoFrameMeta {
        VideoFrameMeta {
            width: 8,
            height: 8,
            pts_ticks,
            duration_ticks: 33_333,
            format: PixelFormat::Rgba8,
            color_space: ColorSpace::Rec709,
            color_range: ColorRange::Full,
            keyframe,
        }
    }

    #[test]
    fn decoded_frame_helpers_cpu_and_hw() {
        let cpu = DecodedFrame {
            meta: sample_meta(0, true),
            payload: FramePayload::CpuPlanes(vec![CpuPlane {
                data: vec![0u8; 8 * 8 * 4],
                stride: 32,
                width: 8,
                height: 8,
            }]),
        };
        assert!(!cpu.is_zero_copy());
        assert_eq!(cpu.approx_bytes(), 256);

        let hw = DecodedFrame {
            meta: sample_meta(33_333, false),
            payload: FramePayload::HwSurface(HwFrameHandle::LinuxDmaBuf(DmaBufDescriptor {
                fd: 7,
                width: 1920,
                height: 1080,
                drm_fourcc: DrmFormat::NV12,
                modifier: 0,
                plane_offsets: [0, 1920 * 1080, 0, 0],
                plane_strides: [1920, 1920, 0, 0],
                plane_count: 2,
            })),
        };
        assert!(hw.is_zero_copy());
        assert_eq!(hw.approx_bytes(), 0);
    }

    #[test]
    fn dmabuf_descriptor_validation() {
        let valid_nv12 = DmaBufDescriptor {
            fd: 5,
            width: 1280,
            height: 720,
            drm_fourcc: DrmFormat::NV12,
            modifier: 0,
            plane_offsets: [0, 1280 * 720, 0, 0],
            plane_strides: [1280, 1280, 0, 0],
            plane_count: 2,
        };
        assert!(valid_nv12.validate().is_ok());

        let handle = HwFrameHandle::LinuxDmaBuf(valid_nv12);
        assert_eq!(handle.interop_kind(), HwInteropKind::LinuxVulkanDmaBuf);
        assert_eq!(handle.dimensions(), (1280, 720));
        assert!(handle.validate().is_ok());

        // Negative fd rejected
        let mut bad = valid_nv12;
        bad.fd = -1;
        assert!(matches!(bad.validate(), Err(MediaError::InvalidDmaBuf(_))));

        // Wrong plane count rejected
        let mut bad = valid_nv12;
        bad.plane_count = 1;
        assert!(matches!(bad.validate(), Err(MediaError::InvalidDmaBuf(_))));

        // Odd NV12 dimensions rejected
        let mut bad = valid_nv12;
        bad.width = 1279;
        assert!(matches!(bad.validate(), Err(MediaError::InvalidDmaBuf(_))));

        // Too-small stride rejected
        let mut bad = valid_nv12;
        bad.plane_strides[0] = 640;
        assert!(matches!(bad.validate(), Err(MediaError::InvalidDmaBuf(_))));

        // Unknown fourcc rejected
        let mut bad = valid_nv12;
        bad.drm_fourcc = DrmFormat::fourcc(b'X', b'X', b'X', b'X');
        assert!(matches!(bad.validate(), Err(MediaError::InvalidDmaBuf(_))));

        // Windows placeholder handle validation
        let d3d_ok = HwFrameHandle::WindowsD3d11(FutureD3d11Descriptor {
            shared_handle: 0x1234,
            width: 640,
            height: 360,
            dxgi_format: 103, // DXGI_FORMAT_NV12
        });
        assert_eq!(d3d_ok.interop_kind(), HwInteropKind::FutureWindowsD3d11);
        assert!(d3d_ok.validate().is_ok());

        let d3d_zero = HwFrameHandle::WindowsD3d11(FutureD3d11Descriptor {
            shared_handle: 0,
            width: 640,
            height: 360,
            dxgi_format: 103,
        });
        assert!(matches!(
            d3d_zero.validate(),
            Err(MediaError::InvalidHwHandle(_))
        ));
    }

    #[test]
    fn packet_cache_budget_and_keyframe_lookup() {
        let mut cache = PacketCache::new(100);
        for i in 0..5 {
            cache.push(EncodedPacket {
                pts_ticks: i * 1000,
                dts_ticks: i * 1000,
                duration_ticks: 1000,
                keyframe: i % 2 == 0,
                data: vec![i as u8; 30],
            });
        }
        // Budget 100 holds at most 3 packets of 30 bytes (pts 2000, 3000, 4000).
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.current_bytes(), 90);
        assert!(cache.nearest_keyframe_before(1500).is_none());
        assert_eq!(
            cache.nearest_keyframe_before(3500).map(|p| p.pts_ticks),
            Some(2000)
        );
        assert_eq!(
            cache.nearest_keyframe_before(4500).map(|p| p.pts_ticks),
            Some(4000)
        );

        // Oversized packet is ignored without breaking existing entries.
        cache.push(EncodedPacket {
            pts_ticks: 99_000,
            dts_ticks: 99_000,
            duration_ticks: 1000,
            keyframe: true,
            data: vec![0u8; 200],
        });
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.current_bytes(), 90);
    }

    #[test]
    fn gop_ring_buffer_push_lookup_evict_and_hit_rate() {
        let mut ring = GopRingBuffer::new(3);
        assert_eq!(ring.capacity(), 3);
        assert_eq!(ring.hit_rate(), 0.0);

        for i in 0..4 {
            ring.push(DecodedFrame {
                meta: sample_meta(i * 100, i == 0),
                payload: FramePayload::CpuPlanes(vec![CpuPlane {
                    data: vec![i as u8; 16],
                    stride: 16,
                    width: 4,
                    height: 1,
                }]),
            });
        }
        // Oldest frame (pts 0) evicted to keep capacity 3.
        assert_eq!(ring.len(), 3);
        assert!(ring.get_by_pts(0).is_none());
        assert_eq!(ring.get_by_pts(200).map(|f| f.meta.pts_ticks), Some(200));
        assert_eq!(
            ring.nearest_at_or_before(250).map(|f| f.meta.pts_ticks),
            Some(200)
        );
        assert_eq!(
            ring.nearest_at_or_before(999).map(|f| f.meta.pts_ticks),
            Some(300)
        );
        // 3 hits, 1 miss => 0.75
        assert!((ring.hit_rate() - 0.75).abs() < 1e-6);

        let removed = ring.evict_before(250);
        assert_eq!(removed, 2);
        assert_eq!(ring.len(), 1);
    }

    #[test]
    fn synthetic_decoder_rgba_nv12_and_audio() {
        let mut dec =
            SyntheticMediaDecoder::new(SyntheticScene::ScenicMountain, 64, 36, 200_000, 30, 1)
                .with_gop_size(3);

        let probe = dec.probe().expect("probe");
        assert_eq!(probe.width, 64);
        assert_eq!(probe.height, 36);
        assert_eq!(probe.channels, 2);
        assert_eq!(dec.preferred_interop(), HwInteropKind::CpuFallback);

        let f0 = dec.decode_next_video().expect("decode f0").expect("some");
        assert!(f0.meta.keyframe);
        assert_eq!(f0.approx_bytes(), 64 * 36 * 4);

        let f1 = dec.decode_next_video().expect("decode f1").expect("some");
        assert!(!f1.meta.keyframe);
        assert!(f1.meta.pts_ticks > f0.meta.pts_ticks);
        // Animation changes pixels over time.
        assert_ne!(f0.payload, f1.payload);

        // Deterministic seek
        dec.seek(0).expect("seek 0");
        let f0_again = dec
            .decode_next_video()
            .expect("decode f0 again")
            .expect("some");
        assert_eq!(f0, f0_again);

        assert!(matches!(
            dec.seek(-1),
            Err(MediaError::SeekOutOfRange { .. })
        ));

        // NV12 output
        let nv12 = dec.decode_nv12_frame(50_000).expect("nv12");
        assert_eq!(nv12.meta.format, PixelFormat::Nv12);
        assert_eq!(nv12.meta.color_space, ColorSpace::Rec709);
        assert_eq!(nv12.meta.color_range, ColorRange::Limited);
        let FramePayload::CpuPlanes(planes) = nv12.payload else {
            panic!("expected CPU planes");
        };
        assert_eq!(planes.len(), 2);
        assert_eq!(planes[0].data.len(), 64 * 36);
        assert_eq!(planes[1].data.len(), 64 * 18);

        // Deterministic stereo audio
        let a1 = dec.decode_audio_samples(0, 256).expect("audio 1");
        let a2 = dec.decode_audio_samples(0, 256).expect("audio 2");
        assert_eq!(a1.len(), 512);
        assert_eq!(a1, a2);
        assert!(a1.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
    }

    #[test]
    fn rgba_to_nv12_bt709_known_colors() {
        // Pure black, pure white, pure red, pure blue (2x2 blocks -> 4x2 image).
        let mut rgba = Vec::new();
        for _y in 0..2 {
            // Left 2 px: red; Right 2 px: white
            rgba.extend_from_slice(&[255, 0, 0, 255, 255, 0, 0, 255]);
            rgba.extend_from_slice(&[255, 255, 255, 255, 255, 255, 255, 255]);
        }
        let planes = rgba_to_nv12_bt709(&rgba, 4, 2);
        let y = &planes[0].data;
        let uv = &planes[1].data;

        // Red Y = 16 + 219 * 0.2126 ≈ 63
        assert!((y[0] as i32 - 63).abs() <= 1, "red Y = {}", y[0]);
        // White Y = 235
        assert_eq!(y[2], 235);
        // Red Cb ≈ 102, Cr ≈ 240
        assert!((uv[0] as i32 - 102).abs() <= 1, "red Cb = {}", uv[0]);
        assert!((uv[1] as i32 - 240).abs() <= 1, "red Cr = {}", uv[1]);
        // White Cb = 128, Cr = 128
        assert_eq!((uv[2], uv[3]), (128, 128));
    }
}
