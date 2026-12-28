//! Shared-device `wgpu` video GPU compositor: NV12-to-linear `Rgba16Float` compute
//! conversion, linear-light layer compositing with transforms/crop/crossfade, and
//! RGBA8 readback for tests and export.

use bytemuck::{Pod, Zeroable};
use thiserror::Error;
use vpaint_video_media::{ColorRange, ColorSpace, MediaError};

use crate::pool::{TexturePool, TexturePoolKey};
use crate::staging::{StagingRing, padded_bytes_per_row};
use crate::vulkan_interop::ImportedPlaneTextures;

/// Errors returned by GPU video conversion, compositing, readback, or interop operations.
#[derive(Debug, Error)]
pub enum GpuError {
    #[error("invalid texture dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },

    #[error("invalid plane stride {stride}; minimum required is {min_stride}")]
    InvalidStride { stride: u32, min_stride: u32 },

    #[error("buffer too small: expected at least {expected} bytes, got {actual}")]
    BufferSizeMismatch { expected: usize, actual: usize },

    #[error("hardware interop unsupported: {reason}")]
    InteropUnsupported { reason: String },

    #[error("unsupported texture format for RGBA8 readback: {0:?}")]
    UnsupportedTextureFormat(wgpu::TextureFormat),

    #[error("failed to map GPU readback buffer: {0}")]
    BufferMap(String),

    #[error("media error: {0}")]
    Media(#[from] MediaError),
}

/// Transform and blending parameters for compositing a single video layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerCompositeParams {
    pub opacity: f32,
    pub scale: [f32; 2],
    pub offset: [f32; 2],
    /// Normalized source UV crop rectangle `[u_min, v_min, u_max, v_max]`.
    pub crop: [f32; 4],
}

impl Default for LayerCompositeParams {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            scale: [1.0, 1.0],
            offset: [0.0, 0.0],
            crop: [0.0, 0.0, 1.0, 1.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct YuvUniforms {
    width: u32,
    height: u32,
    color_space: u32,
    color_range: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct CompositeUniforms {
    opacity_mix: [f32; 4],
    transform: [f32; 4],
    crop_uv_rect: [f32; 4],
}

/// GPU video conversion and compositing pipelines attached to an existing [`wgpu::Device`].
///
/// Does **not** create a second Vulkan instance or device — callers pass the application's
/// shared device and queue.
pub struct VideoGpuCompositor {
    yuv_pipeline: wgpu::ComputePipeline,
    yuv_bind_group_layout: wgpu::BindGroupLayout,
    compositor_pipeline: wgpu::RenderPipeline,
    compositor_bind_group_layout: wgpu::BindGroupLayout,
    linear_sampler: wgpu::Sampler,
    target_format: wgpu::TextureFormat,
    texture_pool: TexturePool,
    staging_ring: StagingRing,
    epoch: u64,
}

impl VideoGpuCompositor {
    /// Compiles both `yuv_to_rgb.wgsl` and `compositor.wgsl` pipelines on `device`.
    #[must_use]
    pub fn new(device: &wgpu::Device) -> Self {
        let target_format = wgpu::TextureFormat::Rgba16Float;

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("vpaint-video linear sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        // ---- YUV -> linear Rgba16Float compute pipeline ----
        let yuv_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint-video yuv_to_rgb.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/yuv_to_rgb.wgsl").into()),
        });

        let yuv_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vpaint-video yuv bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: target_format,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });

        let yuv_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vpaint-video yuv pipeline layout"),
            bind_group_layouts: &[&yuv_bind_group_layout],
            push_constant_ranges: &[],
        });

        let yuv_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint-video yuv_to_rgb pipeline"),
            layout: Some(&yuv_pipeline_layout),
            module: &yuv_shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });

        // ---- Layer compositor render pipeline ----
        let comp_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint-video compositor.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/compositor.wgsl").into()),
        });

        let compositor_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("vpaint-video compositor bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });

        let comp_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vpaint-video compositor pipeline layout"),
            bind_group_layouts: &[&compositor_bind_group_layout],
            push_constant_ranges: &[],
        });

        let compositor_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("vpaint-video compositor pipeline"),
            layout: Some(&comp_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &comp_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &comp_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        Self {
            yuv_pipeline,
            yuv_bind_group_layout,
            compositor_pipeline,
            compositor_bind_group_layout,
            linear_sampler,
            target_format,
            texture_pool: TexturePool::new(),
            staging_ring: StagingRing::new(3),
            epoch: 0,
        }
    }

    /// Output working texture format (`wgpu::TextureFormat::Rgba16Float`).
    #[must_use]
    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    /// Immutable reference to the internal texture pool (for stats/inspection).
    #[must_use]
    pub fn texture_pool(&self) -> &TexturePool {
        &self.texture_pool
    }

    /// Mutable reference to the internal texture pool.
    pub fn texture_pool_mut(&mut self) -> &mut TexturePool {
        &mut self.texture_pool
    }

    /// Immutable reference to the internal staging ring (for stats/inspection).
    #[must_use]
    pub fn staging_ring(&self) -> &StagingRing {
        &self.staging_ring
    }

    /// Mutable reference to the internal staging ring.
    pub fn staging_ring_mut(&mut self) -> &mut StagingRing {
        &mut self.staging_ring
    }

    /// Converts CPU NV12 planes (`y_data`, interleaved `uv_data`) into a linear-light
    /// `Rgba16Float` [`wgpu::Texture`] on the shared GPU device.
    ///
    /// Plane staging textures are acquired from and returned to the internal [`TexturePool`]
    /// to avoid per-frame `create_texture` churn.
    #[allow(clippy::too_many_arguments)]
    pub fn convert_nv12_to_rgba16f(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        y_data: &[u8],
        y_stride: u32,
        uv_data: &[u8],
        uv_stride: u32,
        width: u32,
        height: u32,
        color_space: ColorSpace,
        color_range: ColorRange,
    ) -> Result<wgpu::Texture, GpuError> {
        if width == 0 || height == 0 {
            return Err(GpuError::InvalidDimensions { width, height });
        }
        if y_stride < width {
            return Err(GpuError::InvalidStride {
                stride: y_stride,
                min_stride: width,
            });
        }
        let y_required = (y_stride as usize)
            .saturating_mul((height - 1) as usize)
            .saturating_add(width as usize);
        if y_data.len() < y_required {
            return Err(GpuError::BufferSizeMismatch {
                expected: y_required,
                actual: y_data.len(),
            });
        }

        let uv_w = width.div_ceil(2);
        let uv_h = height.div_ceil(2);
        let min_uv_stride = uv_w.saturating_mul(2);
        if uv_stride < min_uv_stride {
            return Err(GpuError::InvalidStride {
                stride: uv_stride,
                min_stride: min_uv_stride,
            });
        }
        let uv_required = (uv_stride as usize)
            .saturating_mul((uv_h - 1) as usize)
            .saturating_add(min_uv_stride as usize);
        if uv_data.len() < uv_required {
            return Err(GpuError::BufferSizeMismatch {
                expected: uv_required,
                actual: uv_data.len(),
            });
        }

        self.epoch = self.epoch.saturating_add(1);
        self.texture_pool.begin_frame(self.epoch);

        let y_key = TexturePoolKey {
            width,
            height,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        };
        let uv_key = TexturePoolKey {
            width: uv_w,
            height: uv_h,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        };

        let y_tex = self.texture_pool.acquire(device, y_key);
        let uv_tex = self.texture_pool.acquire(device, uv_key);

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &y_tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            y_data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(y_stride),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &uv_tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            uv_data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(uv_stride),
                rows_per_image: Some(uv_h),
            },
            wgpu::Extent3d {
                width: uv_w,
                height: uv_h,
                depth_or_array_layers: 1,
            },
        );

        let out_tex = self.dispatch_nv12_to_rgba16f(
            device,
            queue,
            &y_tex.texture,
            &uv_tex.texture,
            width,
            height,
            color_space,
            color_range,
        );

        // Return plane textures for reuse starting next epoch.
        self.texture_pool.release(y_tex, self.epoch + 1);
        self.texture_pool.release(uv_tex, self.epoch + 1);

        Ok(out_tex)
    }

    /// Converts already-imported zero-copy NV12 plane textures directly into a
    /// linear-light `Rgba16Float` [`wgpu::Texture`] with no staging buffer, CPU
    /// copy, or `queue.write_texture`.
    pub fn convert_imported_nv12_to_rgba16f(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        imported: &ImportedPlaneTextures,
        color_space: ColorSpace,
        color_range: ColorRange,
    ) -> Result<wgpu::Texture, GpuError> {
        if imported.width == 0 || imported.height == 0 {
            return Err(GpuError::InvalidDimensions {
                width: imported.width,
                height: imported.height,
            });
        }
        let Some(uv_plane) = imported.uv_plane.as_ref() else {
            return Err(GpuError::InteropUnsupported {
                reason: "imported plane textures are missing UV plane for NV12 conversion"
                    .to_string(),
            });
        };

        Ok(self.dispatch_nv12_to_rgba16f(
            device,
            queue,
            &imported.y_plane,
            uv_plane,
            imported.width,
            imported.height,
            color_space,
            color_range,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_nv12_to_rgba16f(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        y_tex: &wgpu::Texture,
        uv_tex: &wgpu::Texture,
        width: u32,
        height: u32,
        color_space: ColorSpace,
        color_range: ColorRange,
    ) -> wgpu::Texture {
        let out_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vpaint-video nv12->rgba16f output"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let uniforms = YuvUniforms {
            width,
            height,
            color_space: color_space_id(color_space),
            color_range: color_range_id(color_range),
        };
        let uniform_buf = create_uniform_buffer(
            device,
            "vpaint-video yuv uniforms",
            bytemuck::bytes_of(&uniforms),
        );

        let y_view = y_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let uv_view = uv_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint-video yuv bind group"),
            layout: &self.yuv_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&y_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&uv_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&out_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: uniform_buf.as_entire_binding(),
                },
            ],
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vpaint-video yuv_to_rgb encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint-video yuv_to_rgb pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.yuv_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        queue.submit(std::iter::once(encoder.finish()));

        out_tex
    }

    /// Encodes a draw call compositing `src_view` onto `dst_view` using `params`.
    ///
    /// Multiple calls can safely be recorded into the same `encoder` because each call
    /// writes its own mapped-at-creation uniform buffer (avoiding `queue.write_buffer` aliasing).
    pub fn composite_layer(
        &mut self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        dst_view: &wgpu::TextureView,
        src_view: &wgpu::TextureView,
        params: LayerCompositeParams,
    ) {
        self.composite_layer_with_mix(device, encoder, dst_view, src_view, params, 1.0);
    }

    /// Encodes a draw call compositing `src_view` onto `dst_view` with an explicit
    /// crossfade `mix_factor` in `[0.0, 1.0]`.
    pub fn composite_layer_with_mix(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        dst_view: &wgpu::TextureView,
        src_view: &wgpu::TextureView,
        params: LayerCompositeParams,
        mix_factor: f32,
    ) {
        let uniforms = CompositeUniforms {
            opacity_mix: [params.opacity, mix_factor, 0.0, 0.0],
            transform: [
                params.scale[0],
                params.scale[1],
                params.offset[0],
                params.offset[1],
            ],
            crop_uv_rect: params.crop,
        };
        let uniform_buf = create_uniform_buffer(
            device,
            "vpaint-video compositor uniforms",
            bytemuck::bytes_of(&uniforms),
        );

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint-video compositor bind group"),
            layout: &self.compositor_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform_buf.as_entire_binding(),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("vpaint-video composite_layer pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.compositor_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Reads back a texture (`Rgba16Float` linear-light or `Rgba8Unorm`/`Rgba8UnormSrgb`)
    /// into packed sRGB RGBA8 bytes for tests or export.
    pub fn readback_rgba8(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tex: &wgpu::Texture,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, GpuError> {
        if width == 0 || height == 0 {
            return Err(GpuError::InvalidDimensions { width, height });
        }

        let format = tex.format();
        let bpp = match format {
            wgpu::TextureFormat::Rgba16Float => 8u32,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => 4u32,
            other => return Err(GpuError::UnsupportedTextureFormat(other)),
        };

        let padded_row = padded_bytes_per_row(width, bpp);
        let buffer_size = (padded_row as u64) * (height as u64);

        let readback_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint-video readback buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vpaint-video readback encoder"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(std::iter::once(encoder.finish()));

        let slice = readback_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device.poll(wgpu::Maintain::Wait);
        match rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(GpuError::BufferMap(err.to_string())),
            Err(err) => return Err(GpuError::BufferMap(err.to_string())),
        }

        let mapped = slice.get_mapped_range();
        let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
        let stride = padded_row as usize;

        match format {
            wgpu::TextureFormat::Rgba16Float => {
                for y in 0..height as usize {
                    let row = &mapped[y * stride..];
                    for x in 0..width as usize {
                        let off = x * 8;
                        let r = f16_to_f32(u16::from_le_bytes([row[off], row[off + 1]]));
                        let g = f16_to_f32(u16::from_le_bytes([row[off + 2], row[off + 3]]));
                        let b = f16_to_f32(u16::from_le_bytes([row[off + 4], row[off + 5]]));
                        let a = f16_to_f32(u16::from_le_bytes([row[off + 6], row[off + 7]]));

                        let dst = (y * (width as usize) + x) * 4;
                        out[dst] = linear_to_srgb_u8(r);
                        out[dst + 1] = linear_to_srgb_u8(g);
                        out[dst + 2] = linear_to_srgb_u8(b);
                        out[dst + 3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                }
            }
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => {
                let row_bytes = (width as usize) * 4;
                for y in 0..height as usize {
                    let src = &mapped[y * stride..y * stride + row_bytes];
                    let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
                    dst.copy_from_slice(src);
                }
            }
            _ => unreachable!("checked above"),
        }

        drop(mapped);
        readback_buf.unmap();
        Ok(out)
    }
}

fn create_uniform_buffer(device: &wgpu::Device, label: &str, bytes: &[u8]) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: true,
    });
    buffer
        .slice(..)
        .get_mapped_range_mut()
        .copy_from_slice(bytes);
    buffer.unmap();
    buffer
}

#[inline]
const fn color_space_id(cs: ColorSpace) -> u32 {
    match cs {
        ColorSpace::Rec709 => 0,
        ColorSpace::Rec601 => 1,
        ColorSpace::Rec2020 => 2,
        ColorSpace::LinearSrgb => 3,
    }
}

#[inline]
const fn color_range_id(range: ColorRange) -> u32 {
    match range {
        ColorRange::Limited => 0,
        ColorRange::Full => 1,
    }
}

/// Converts an IEEE-754 half-precision (`binary16`) value to `f32` without external crates.
#[inline]
pub(crate) fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = (bits >> 10) & 0x1f;
    let mant = u32::from(bits & 0x03ff);

    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e: i32 = -14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 0x1f {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((u32::from(exp) + 112) << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

#[inline]
fn linear_to_srgb_u8(c: f32) -> u8 {
    let v = c.clamp(0.0, 1.0);
    let srgb = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}
