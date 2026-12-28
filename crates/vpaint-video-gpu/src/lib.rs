//! Shared-device `wgpu` video compositing, NV12-to-linear `Rgba16Float` conversion,
//! epoch-based texture pooling, staging rings, and Vulkan DMA-BUF interop abstractions.

pub mod compositor;
pub mod pool;
pub mod staging;
pub mod vulkan_interop;

pub use compositor::{GpuError, LayerCompositeParams, VideoGpuCompositor};
pub use pool::{PooledTexture, PooledTextureHandle, TexturePool, TexturePoolKey};
pub use staging::{
    COPY_BYTES_PER_ROW_ALIGNMENT, StagingRing, aligned_staging_capacity, padded_bytes_per_row,
};
#[cfg(target_os = "linux")]
pub use vulkan_interop::LinuxVulkanInteropBridge;
pub use vulkan_interop::{
    CpuFallbackInterop, DmaBufDeviceSupport, ImportedPlaneTextures, InteropCapabilities,
    VulkanDmabufContext, ZeroCopyImport, default_interop_bridge, import_dmabuf_planes,
    open_vulkan_device_with_dmabuf, query_device_dmabuf_support, query_interop_capabilities,
};

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread;

    use vpaint_video_media::{
        ColorRange, ColorSpace, DmaBufDescriptor, DrmFormat, FutureD3d11Descriptor, HwFrameHandle,
        HwInteropKind, SyntheticMediaDecoder, SyntheticScene, rgba_to_nv12_bt709,
    };

    use super::*;

    struct ThreadWaker(thread::Thread);

    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut fut = pin!(future);
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(val) => return val,
                Poll::Pending => thread::park(),
            }
        }
    }

    fn headless_vulkan() -> Option<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))?;
        let (device, queue) = block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("vpaint-video-gpu test device"),
                required_features: wgpu::Features::empty(),
                required_limits:
                    wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .ok()?;
        Some((adapter, device, queue))
    }

    #[test]
    fn staging_alignment_math() {
        assert_eq!(COPY_BYTES_PER_ROW_ALIGNMENT, 256);
        assert_eq!(padded_bytes_per_row(0, 4), 0);
        assert_eq!(padded_bytes_per_row(1, 4), 256);
        assert_eq!(padded_bytes_per_row(64, 4), 256);
        assert_eq!(padded_bytes_per_row(65, 4), 512);
        assert_eq!(padded_bytes_per_row(1920, 4), 7680);
        assert_eq!(aligned_staging_capacity(1), 256);
        assert_eq!(aligned_staging_capacity(300), 512);
        assert_eq!(aligned_staging_capacity(1024), 1024);
    }

    #[test]
    fn f16_decode_edge_cases() {
        assert_eq!(compositor::f16_to_f32(0x0000), 0.0);
        assert_eq!(compositor::f16_to_f32(0x3c00), 1.0);
        assert_eq!(compositor::f16_to_f32(0x3800), 0.5);
        assert_eq!(compositor::f16_to_f32(0xbc00), -1.0);
        assert!(compositor::f16_to_f32(0x7e00).is_nan());
    }

    #[test]
    fn texture_pool_reuses_and_evicts_by_epoch() {
        let Some((_adapter, device, _queue)) = headless_vulkan() else {
            eprintln!("[vpaint-video-gpu] SKIP: no Vulkan adapter available");
            return;
        };

        let mut pool = TexturePool::new();
        let key = TexturePoolKey {
            width: 32,
            height: 32,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        };

        pool.begin_frame(1);
        let t1 = pool.acquire(&device, key);
        let id1 = t1.handle.id;
        assert_eq!(pool.alloc_count(), 1);
        assert_eq!(pool.reuse_count(), 0);
        pool.release(t1, 2);
        assert_eq!(pool.idle_count(), 1);

        // Same epoch: not ready yet (ready_epoch == 2).
        let t2 = pool.acquire(&device, key);
        assert_ne!(t2.handle.id, id1);
        assert_eq!(pool.alloc_count(), 2);
        // Release t2 during epoch 1 so its last_used_epoch is 1.
        pool.release(t2, 3);

        // Advance to epoch 2: t1 becomes reusable.
        pool.begin_frame(2);
        let t3 = pool.acquire(&device, key);
        assert_eq!(t3.handle.id, id1);
        assert_eq!(pool.reuse_count(), 1);
        assert_eq!(pool.alloc_count(), 2);

        // Release t3 during epoch 2 so its last_used_epoch is 2.
        pool.release(t3, 3);
        assert_eq!(pool.idle_count(), 2);

        // Evict everything last used before epoch 2 (t2 was released at epoch 1).
        let evicted = pool.evict_unused_before(2);
        assert_eq!(evicted, 1);
        assert_eq!(pool.idle_count(), 1);
    }

    #[test]
    fn staging_ring_rotates_and_reuses_slots() {
        let Some((_adapter, device, _queue)) = headless_vulkan() else {
            eprintln!("[vpaint-video-gpu] SKIP: no Vulkan adapter available");
            return;
        };

        let mut ring = StagingRing::new(2);
        assert_eq!(ring.slot_count(), 2);
        assert_eq!(ring.current_slot_index(), 0);

        let _ = ring.acquire(&device, 300);
        assert_eq!(ring.current_capacity(), 512);
        assert_eq!(ring.alloc_count(), 1);

        ring.advance_slot();
        assert_eq!(ring.current_slot_index(), 1);
        let _ = ring.acquire(&device, 1000);
        assert_eq!(ring.current_capacity(), 1024);
        assert_eq!(ring.alloc_count(), 2);

        ring.advance_slot();
        assert_eq!(ring.current_slot_index(), 0);
        // Fits in existing 512-byte slot => reused!
        let _ = ring.acquire(&device, 400);
        assert_eq!(ring.reuse_count(), 1);
        assert_eq!(ring.alloc_count(), 2);

        // Exceeds 512-byte slot => grows to 2048!
        let _ = ring.acquire(&device, 1500);
        assert_eq!(ring.current_capacity(), 2048);
        assert_eq!(ring.alloc_count(), 3);
    }

    #[test]
    fn interop_capabilities_and_bridge_validation() {
        let Some((adapter, device, _queue)) = headless_vulkan() else {
            eprintln!("[vpaint-video-gpu] SKIP: no Vulkan adapter available");
            return;
        };

        let caps = query_interop_capabilities(&adapter);
        eprintln!("[vpaint-video-gpu] interop caps: {caps:?}");
        assert_eq!(caps.backend, wgpu::Backend::Vulkan);
        assert!(caps.supports_rgba16f_storage);
        if caps.is_software_adapter {
            assert_eq!(caps.interop_kind, HwInteropKind::CpuFallback);
        }

        let bridge = default_interop_bridge(&adapter);
        let valid_dmabuf = HwFrameHandle::LinuxDmaBuf(DmaBufDescriptor {
            fd: 9,
            width: 640,
            height: 360,
            drm_fourcc: DrmFormat::NV12,
            modifier: 0,
            plane_offsets: [0, 640 * 360, 0, 0],
            plane_strides: [640, 640, 0, 0],
            plane_count: 2,
        });
        assert!(!bridge.can_import(&valid_dmabuf));
        assert!(matches!(
            bridge.import_handle(&device, &valid_dmabuf),
            Err(GpuError::InteropUnsupported { .. })
        ));

        let invalid_dmabuf = HwFrameHandle::LinuxDmaBuf(DmaBufDescriptor {
            fd: -1,
            width: 640,
            height: 360,
            drm_fourcc: DrmFormat::NV12,
            modifier: 0,
            plane_offsets: [0, 640 * 360, 0, 0],
            plane_strides: [640, 640, 0, 0],
            plane_count: 2,
        });
        assert!(matches!(
            bridge.import_handle(&device, &invalid_dmabuf),
            Err(GpuError::Media(_))
        ));

        let d3d = HwFrameHandle::WindowsD3d11(FutureD3d11Descriptor {
            shared_handle: 42,
            width: 640,
            height: 360,
            dxgi_format: 103,
        });
        assert!(matches!(
            bridge.import_handle(&device, &d3d),
            Err(GpuError::InteropUnsupported { .. })
        ));
    }

    #[test]
    fn headless_nv12_to_rgba16f_matches_exact_input() {
        let Some((_adapter, device, queue)) = headless_vulkan() else {
            eprintln!("[vpaint-video-gpu] SKIP: no Vulkan adapter available");
            return;
        };

        let mut comp = VideoGpuCompositor::new(&device);
        let (w, h) = (64u32, 32u32);
        // Solid 2x2-friendly color blocks from ColorBars + synthetic scene round-trip.
        let decoder = SyntheticMediaDecoder::new(SyntheticScene::ColorBars, w, h, 100_000, 30, 1);
        let src_rgba = decoder.render_rgba8(0);
        let planes = rgba_to_nv12_bt709(&src_rgba, w, h);

        let tex = comp
            .convert_nv12_to_rgba16f(
                &device,
                &queue,
                &planes[0].data,
                planes[0].stride,
                &planes[1].data,
                planes[1].stride,
                w,
                h,
                ColorSpace::Rec709,
                ColorRange::Limited,
            )
            .expect("nv12->rgba16f");

        let gpu_rgba = comp
            .readback_rgba8(&device, &queue, &tex, w, h)
            .expect("readback");
        assert_eq!(gpu_rgba.len(), src_rgba.len());

        // Check interior pixels of each vertical bar (avoiding 4:2:0 chroma boundary transition).
        let bar_centers = [4u32, 12, 20, 28, 36, 44, 52, 60];
        for &x in &bar_centers {
            let y = 12u32;
            let idx = ((y * w + x) * 4) as usize;
            for c in 0..4 {
                let diff = (i16::from(gpu_rgba[idx + c]) - i16::from(src_rgba[idx + c])).abs();
                assert!(
                    diff <= 5,
                    "bar pixel ({x},{y}) ch {c}: gpu={} cpu={} (diff={diff})",
                    gpu_rgba[idx + c],
                    src_rgba[idx + c]
                );
            }
        }

        // Running a second conversion reuses pooled Y and UV textures.
        let tex2 = comp
            .convert_nv12_to_rgba16f(
                &device,
                &queue,
                &planes[0].data,
                planes[0].stride,
                &planes[1].data,
                planes[1].stride,
                w,
                h,
                ColorSpace::Rec709,
                ColorRange::Limited,
            )
            .expect("second nv12->rgba16f");
        assert_eq!(comp.texture_pool().alloc_count(), 2);
        assert_eq!(comp.texture_pool().reuse_count(), 2);
        drop(tex2);
    }

    #[test]
    fn headless_compositor_blends_multiple_layers_on_one_encoder() {
        let Some((_adapter, device, queue)) = headless_vulkan() else {
            eprintln!("[vpaint-video-gpu] SKIP: no Vulkan adapter available");
            return;
        };

        let mut comp = VideoGpuCompositor::new(&device);
        let (w, h) = (16u32, 16u32);

        let make_solid_nv12_tex = |comp: &mut VideoGpuCompositor, r: u8, g: u8, b: u8| {
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for _ in 0..(w * h) {
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
            let planes = rgba_to_nv12_bt709(&rgba, w, h);
            comp.convert_nv12_to_rgba16f(
                &device,
                &queue,
                &planes[0].data,
                planes[0].stride,
                &planes[1].data,
                planes[1].stride,
                w,
                h,
                ColorSpace::Rec709,
                ColorRange::Limited,
            )
            .expect("solid nv12")
        };

        // Red base + pure green top at 50% opacity in linear light.
        let base_tex = make_solid_nv12_tex(&mut comp, 255, 0, 0);
        let top_tex = make_solid_nv12_tex(&mut comp, 0, 255, 0);
        let dst_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("composite dst"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        let base_view = base_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let top_view = top_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let dst_view = dst_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("multi-layer composite test"),
        });
        comp.composite_layer(
            &device,
            &queue,
            &mut encoder,
            &dst_view,
            &base_view,
            LayerCompositeParams::default(),
        );
        comp.composite_layer(
            &device,
            &queue,
            &mut encoder,
            &dst_view,
            &top_view,
            LayerCompositeParams {
                opacity: 0.5,
                scale: [1.0, 1.0],
                offset: [0.0, 0.0],
                crop: [0.0, 0.0, 1.0, 1.0],
            },
        );
        queue.submit(std::iter::once(encoder.finish()));

        let out = comp
            .readback_rgba8(&device, &queue, &dst_tex, w, h)
            .expect("readback");
        // In linear light, 0.5 * (1, 0, 0) + 0.5 * (0, 1, 0) = (0.5, 0.5, 0)
        // Converted back to sRGB: ~188, ~188, ~0.
        let px = &out[..4];
        assert!((i16::from(px[0]) - 188).abs() <= 6, "red ch = {}", px[0]);
        assert!((i16::from(px[1]) - 188).abs() <= 6, "green ch = {}", px[1]);
        assert!(px[2] <= 6, "blue ch = {}", px[2]);
        assert_eq!(px[3], 255);
    }

    #[test]
    fn dmabuf_device_support_and_import_validation() {
        let Some((_adapter, device, _queue)) = headless_vulkan() else {
            eprintln!("[vpaint-video-gpu] SKIP: no Vulkan adapter available");
            return;
        };

        let support = query_device_dmabuf_support(&device);
        eprintln!("[vpaint-video-gpu] dmabuf device support: {support:?}");

        // Invalid descriptor must fail validation before probing extensions.
        let invalid = DmaBufDescriptor {
            fd: -1,
            width: 64,
            height: 64,
            drm_fourcc: DrmFormat::NV12,
            modifier: 0,
            plane_offsets: [0, 64 * 64, 0, 0],
            plane_strides: [64, 64, 0, 0],
            plane_count: 2,
        };
        assert!(matches!(
            import_dmabuf_planes(&device, &invalid),
            Err(GpuError::Media(_))
        ));

        // Valid descriptor on a device without the required DMA-BUF extensions
        // must cleanly report InteropUnsupported naming missing extension(s).
        let valid = DmaBufDescriptor {
            fd: 9,
            width: 64,
            height: 64,
            drm_fourcc: DrmFormat::NV12,
            modifier: 0,
            plane_offsets: [0, 64 * 64, 0, 0],
            plane_strides: [64, 64, 0, 0],
            plane_count: 2,
        };
        if !support.is_zero_copy_ready() {
            let err = import_dmabuf_planes(&device, &valid)
                .err()
                .expect("expected InteropUnsupported when DMA-BUF extensions are missing");
            assert!(
                matches!(err, GpuError::InteropUnsupported { ref reason } if reason.contains("VK_")),
                "unexpected error: {err:?}"
            );
        }
    }

    #[test]
    fn headless_convert_imported_nv12_matches_reference() {
        let Some((_adapter, device, queue)) = headless_vulkan() else {
            eprintln!("[vpaint-video-gpu] SKIP: no Vulkan adapter available");
            return;
        };

        let mut comp = VideoGpuCompositor::new(&device);
        let (w, h) = (64u32, 32u32);
        let decoder = SyntheticMediaDecoder::new(SyntheticScene::ColorBars, w, h, 100_000, 30, 1);
        let src_rgba = decoder.render_rgba8(0);
        let planes = rgba_to_nv12_bt709(&src_rgba, w, h);

        let ref_tex = comp
            .convert_nv12_to_rgba16f(
                &device,
                &queue,
                &planes[0].data,
                planes[0].stride,
                &planes[1].data,
                planes[1].stride,
                w,
                h,
                ColorSpace::Rec709,
                ColorRange::Limited,
            )
            .expect("reference nv12->rgba16f");
        let ref_rgba = comp
            .readback_rgba8(&device, &queue, &ref_tex, w, h)
            .expect("reference readback");

        let y_plane = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test imported Y plane"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let uv_w = w / 2;
        let uv_h = h / 2;
        let uv_plane = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test imported UV plane"),
            size: wgpu::Extent3d {
                width: uv_w,
                height: uv_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &y_plane,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &planes[0].data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(planes[0].stride),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &uv_plane,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &planes[1].data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(planes[1].stride),
                rows_per_image: Some(uv_h),
            },
            wgpu::Extent3d {
                width: uv_w,
                height: uv_h,
                depth_or_array_layers: 1,
            },
        );

        let missing_uv = ImportedPlaneTextures {
            y_plane,
            uv_plane: None,
            width: w,
            height: h,
            is_zero_copy: true,
        };
        assert!(matches!(
            comp.convert_imported_nv12_to_rgba16f(
                &device,
                &queue,
                &missing_uv,
                ColorSpace::Rec709,
                ColorRange::Limited,
            ),
            Err(GpuError::InteropUnsupported { .. })
        ));

        let imported = ImportedPlaneTextures {
            y_plane: missing_uv.y_plane,
            uv_plane: Some(uv_plane),
            width: w,
            height: h,
            is_zero_copy: true,
        };
        let imported_tex = comp
            .convert_imported_nv12_to_rgba16f(
                &device,
                &queue,
                &imported,
                ColorSpace::Rec709,
                ColorRange::Limited,
            )
            .expect("imported nv12->rgba16f");
        let imported_rgba = comp
            .readback_rgba8(&device, &queue, &imported_tex, w, h)
            .expect("imported readback");

        assert_eq!(imported_rgba, ref_rgba);
    }

    #[test]
    fn open_vulkan_device_with_dmabuf_succeeds_and_reports_flags() {
        let ctx = open_vulkan_device_with_dmabuf()
            .expect("open_vulkan_device_with_dmabuf should succeed with Vulkan/llvmpipe");
        let queried = query_device_dmabuf_support(&ctx.device);

        println!(
            "[vpaint-video-gpu] open_vulkan_device_with_dmabuf adapter={:?} software={} dmabuf_support={:?} capabilities={:?}",
            ctx.capabilities.adapter_name,
            ctx.capabilities.is_software_adapter,
            ctx.dmabuf_support,
            ctx.capabilities,
        );

        assert_eq!(ctx.capabilities.backend, wgpu::Backend::Vulkan);
        assert_eq!(ctx.dmabuf_support, queried);
        if ctx.capabilities.is_software_adapter {
            assert!(!ctx.capabilities.supports_dmabuf_ext);
        } else {
            assert_eq!(
                ctx.capabilities.supports_dmabuf_ext,
                ctx.dmabuf_support.is_zero_copy_ready()
            );
        }

        // Verify the opened device and queue execute work and drop cleanly.
        let encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("dmabuf device smoke encoder"),
            });
        ctx.queue.submit(std::iter::once(encoder.finish()));
        ctx.device.poll(wgpu::Maintain::Wait);
    }
}
