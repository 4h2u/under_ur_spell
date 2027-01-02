//! One-pass AI Denoise / AI Sharpen on the existing wgpu 24 device.
//! Integer recipe matches `vpaint_core::ai_restore`. A shader failure is an
//! error so the caller can fall back to the CPU reference.

use vpaint_core::{
    AiRestoreKind, Rgba8, Surface, ai_restore::denoise_amount_q, ai_restore::sharpen_amount_q,
};

use super::{GpuEngine, GpuError};

const SHADER: &str = include_str!("../../shaders/ai_restore.wgsl");

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    width: u32,
    height: u32,
    mode: u32,
    gate: u32,
    amount_q: i32,
    radius: u32,
}

pub(super) struct RestorePipeline {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    src_buf: Option<wgpu::Buffer>,
    dst_buf: Option<wgpu::Buffer>,
    readback_buf: Option<wgpu::Buffer>,
    bind_group: Option<wgpu::BindGroup>,
    capacity_bytes: u64,
}

impl GpuEngine {
    pub fn apply_ai_restore(
        &mut self,
        input: &Surface,
        kind: AiRestoreKind,
        strength: f32,
    ) -> Result<Surface, GpuError> {
        if input.is_empty() {
            return Ok(input.clone());
        }
        self.ensure_ai_restore()?;
        let width = input.width();
        let height = input.height();
        let pixel_count = input.pixels().len();
        let bytes = ((pixel_count as u64).saturating_mul(4)).max(4);
        let limits = self.device.limits();
        let max_binding = u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
        let max_wg = limits.max_compute_workgroups_per_dimension;
        if bytes > max_binding || width.div_ceil(8) > max_wg || height.div_ceil(8) > max_wg {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: "image exceeds GPU storage buffer or compute workgroup limits".into(),
            });
        }
        let device = std::sync::Arc::clone(&self.device);
        let queue = std::sync::Arc::clone(&self.queue);
        let pipeline = self
            .ai_restore
            .as_mut()
            .ok_or_else(|| GpuError::Resource("AI restore pipeline was not created".into()))?;
        if pipeline.capacity_bytes < bytes
            || pipeline.src_buf.is_none()
            || pipeline.dst_buf.is_none()
            || pipeline.readback_buf.is_none()
            || pipeline.bind_group.is_none()
        {
            let alloc = bytes.next_power_of_two().max(4096).min(max_binding);
            let src = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vpaint ai restore src"),
                size: alloc,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let dst = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vpaint ai restore dst"),
                size: alloc,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vpaint ai restore readback"),
                size: alloc,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("vpaint ai restore bind"),
                layout: &pipeline.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: pipeline.uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: src.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: dst.as_entire_binding(),
                    },
                ],
            });
            pipeline.src_buf = Some(src);
            pipeline.dst_buf = Some(dst);
            pipeline.readback_buf = Some(readback);
            pipeline.bind_group = Some(bind);
            pipeline.capacity_bytes = alloc;
        }
        let src = pipeline.src_buf.as_ref().unwrap();
        let dst = pipeline.dst_buf.as_ref().unwrap();
        let readback = pipeline.readback_buf.as_ref().unwrap();
        let bind = pipeline.bind_group.as_ref().unwrap();

        queue.write_buffer(src, 0, input.as_bytes());
        let params = Params {
            width,
            height,
            mode: if kind == AiRestoreKind::Sharpen { 1 } else { 0 },
            gate: 0,
            amount_q: if kind == AiRestoreKind::Sharpen {
                sharpen_amount_q(strength)
            } else {
                denoise_amount_q(strength)
            },
            radius: 1,
        };
        queue.write_buffer(&pipeline.uniform_buf, 0, bytemuck::bytes_of(&params));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vpaint ai restore"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vpaint ai restore pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline.pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        encoder.copy_buffer_to_buffer(dst, 0, readback, 0, bytes);
        queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..bytes);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let _ = device.poll(wgpu::Maintain::Wait);
        receiver
            .recv()
            .map_err(|err| GpuError::Readback(err.to_string()))?
            .map_err(|err| GpuError::Readback(err.to_string()))?;
        let data = slice.get_mapped_range();
        let out = unpack_bytes(width, height, &data[..pixel_count * 4]);
        drop(data);
        readback.unmap();
        Ok(out)
    }

    fn ensure_ai_restore(&mut self) -> Result<(), GpuError> {
        if self.ai_restore.is_some() {
            return Ok(());
        }
        self.ai_restore = Some(RestorePipeline::new(&self.device)?);
        Ok(())
    }
}

impl RestorePipeline {
    fn new(device: &wgpu::Device) -> Result<Self, GpuError> {
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vpaint ai restore"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        super::pop_error_scope(device, GpuError::Shader)?;
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vpaint ai restore layout"),
            entries: &[uniform(0), storage(1, true), storage(2, false)],
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("vpaint ai restore pipeline"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("vpaint ai restore pipeline layout"),
                    bind_group_layouts: &[&layout],
                    push_constant_ranges: &[],
                }),
            ),
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vpaint ai restore params"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        super::pop_error_scope(device, GpuError::Pipeline)?;
        Ok(Self {
            pipeline,
            layout,
            uniform_buf,
            src_buf: None,
            dst_buf: None,
            readback_buf: None,
            bind_group: None,
            capacity_bytes: 0,
        })
    }
}

fn uniform(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn storage(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn unpack_bytes(width: u32, height: u32, bytes: &[u8]) -> Surface {
    let mut out = Surface::transparent(width, height);
    for (dst, chunk) in out.pixels_mut().iter_mut().zip(bytes.chunks_exact(4)) {
        *dst = Rgba8::new(chunk[0], chunk[1], chunk[2], chunk[3]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_shader_parses_without_a_device() {
        wgpu::naga::front::wgsl::parse_str(SHADER).expect("ai restore shader");
        assert!(SHADER.contains("bloc97"));
    }
}
