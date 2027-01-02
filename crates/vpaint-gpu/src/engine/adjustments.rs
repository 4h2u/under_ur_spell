//! GPU adjustment-layer and group compositing.
//!
//! Active whenever a document contains an adjustment layer or a layer group;
//! plain bitmap stacks stay on the flat fast path in `engine.rs`.
//!
//! All dirty uploads happen first (reusing existing GPU textures in-place and
//! supporting dirty-rect `PartialUpload` for unmasked top-level bitmaps), all
//! per-pass `LayerParams` are packed into one dynamic-offset uniform upload,
//! and every compute/copy pass is recorded into a single `CommandEncoder` and
//! submitted once (splitting only when a document has multiple active
//! adjustment layers that share `effect_uniform_buffer`/`effect_lut_buffer`).

use std::collections::HashSet;

use vpaint_core::{BlendMode, Document, EffectSpec, Layer, Surface};

use super::effect_lut;
use super::{
    ACCUMULATOR_USAGE, LAYER_USAGE, PARAMS_SIZE, PartialUpload, WORKGROUP_SIZE,
    clip_rect_to_surface,
};
use super::{CachedLayerTexture, EffectParams, GpuEngine, GpuError, GpuTexture, LayerParams};

enum RenderOp {
    Clear {
        uniform_slot: u32,
    },
    BlendTop {
        layer_id: u64,
        uniform_slot: u32,
        src: usize,
        dst: usize,
    },
    BlendChild {
        layer_id: u64,
        uniform_slot: u32,
        src: usize,
        dst: usize,
    },
    Adjustment {
        spec: Box<EffectSpec>,
        src: usize,
        dst: usize,
        uniform_slot: u32,
    },
    CopyPingToGroup {
        src: usize,
        group_id: u64,
    },
    CopyPingToDisplay {
        src: usize,
    },
}

impl GpuEngine {
    pub(super) fn composite_adjustment_layers(
        &mut self,
        doc: &Document,
        partial: Option<PartialUpload>,
    ) -> Result<(), GpuError> {
        let (width, height) = (doc.width(), doc.height());
        if width == 0 || height == 0 {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: "adjustment canvas dimensions must be nonzero".to_owned(),
            });
        }
        if width > self.max_dimension || height > self.max_dimension {
            return Err(GpuError::InvalidSize {
                width,
                height,
                reason: "adjustment canvas exceeds the GPU texture limit".to_owned(),
            });
        }

        let size_changed = self.size != (width, height) || self.display.size() != (width, height);
        if size_changed {
            self.layer_cache.clear();
            self.child_layer_cache.clear();
        }

        self.last_adjustment_passes = 0;
        self.last_layer_uploads = 0;
        self.last_upload_bytes = 0;

        // A partial upload is only valid for an existing unmasked top-level
        // bitmap layer.
        let partial = partial.filter(|upload| {
            doc.layers().iter().any(|layer| {
                layer.id == upload.layer_id
                    && !layer.is_group()
                    && layer.adjustment.is_none()
                    && !layer.mask.as_ref().is_some_and(|mask| mask.enabled)
            })
        });

        let mut ops: Vec<RenderOp> = Vec::new();
        let mut params_list: Vec<LayerParams> = Vec::new();

        let final_src = self.plan_layer_list(
            doc.layers(),
            width,
            height,
            true,
            partial,
            &mut ops,
            &mut params_list,
        );
        ops.push(RenderOp::CopyPingToDisplay { src: final_src });

        // Prune removed top-level and child layer textures; hidden layers stay
        // cached so visibility toggles do not force re-uploads.
        let top_layers = doc.layers();
        if top_layers.len() <= 32 {
            self.layer_cache
                .retain(|id, _| top_layers.iter().any(|layer| layer.id == *id));
        } else {
            let current_top: HashSet<u64> = top_layers.iter().map(|layer| layer.id).collect();
            self.layer_cache.retain(|id, _| current_top.contains(id));
        }
        let mut current_children = HashSet::new();
        collect_child_ids(top_layers, &mut current_children);
        self.child_layer_cache
            .retain(|id, _| current_children.contains(id));

        self.ensure_resources(width, height, params_list.len().max(1));
        self.ensure_adjustment_scratch(width, height);

        // Pack all LayerParams into the dynamic-offset uniform buffer once.
        let stride = self.uniform_stride as usize;
        let uniform_len = params_list.len().max(1) * stride;
        if self.uniform_scratch.len() < uniform_len {
            self.uniform_scratch.resize(uniform_len, 0);
        }
        let uniform_bytes = &mut self.uniform_scratch[..uniform_len];
        uniform_bytes.fill(0);
        for (slot, params) in params_list.iter().enumerate() {
            let start = slot * stride;
            uniform_bytes[start..start + PARAMS_SIZE as usize]
                .copy_from_slice(bytemuck::bytes_of(params));
        }
        self.queue
            .write_buffer(&self.uniform_buffer, 0, uniform_bytes);

        self.execute_adjustment_ops(&ops, width, height)?;
        self.size = (width, height);
        Ok(())
    }

    fn ensure_adjustment_scratch(&mut self, width: u32, height: u32) {
        if self
            .adjustment_scratch
            .as_ref()
            .is_some_and(|texture| texture.size() == (width, height))
        {
            return;
        }
        self.adjustment_scratch = Some(GpuTexture::new(
            &self.device,
            "vpaint adjustment scratch",
            width,
            height,
            wgpu::TextureFormat::Rgba8Unorm,
            ACCUMULATOR_USAGE,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_layer_list(
        &mut self,
        layers: &[Layer],
        width: u32,
        height: u32,
        top_level: bool,
        partial: Option<PartialUpload>,
        ops: &mut Vec<RenderOp>,
        params_list: &mut Vec<LayerParams>,
    ) -> usize {
        // Prepare any dirty visible groups before parent accumulation begins so
        // group renders can safely reuse the shared ping-pong accumulator.
        for layer in layers.iter().filter(|layer| {
            layer.is_group()
                && layer.contributes()
                && (layer.adjustment.is_none() || !layer.adjustment_enabled)
        }) {
            let revision = layer.render_revision();
            let group_cached = self.layer_cache.get(&layer.id).is_some_and(|cached| {
                cached.revision == revision && cached.width == width && cached.height == height
            });
            if group_cached {
                continue;
            }
            // Ensure the synthetic group texture exists (reusing in-place when
            // dimensions match).
            if let Some(cached) = self
                .layer_cache
                .get_mut(&layer.id)
                .filter(|cached| cached.width == width && cached.height == height)
            {
                cached.revision = revision;
            } else {
                let texture = GpuTexture::new(
                    &self.device,
                    "vpaint adjustment group",
                    width,
                    height,
                    wgpu::TextureFormat::Rgba8Unorm,
                    LAYER_USAGE,
                );
                self.layer_cache.insert(
                    layer.id,
                    CachedLayerTexture {
                        revision,
                        width,
                        height,
                        texture,
                        bind_groups: [None, None],
                        bind_gen: 0,
                    },
                );
            }

            let group_src = self.plan_layer_list(
                &layer.children,
                width,
                height,
                false,
                None,
                ops,
                params_list,
            );
            ops.push(RenderOp::CopyPingToGroup {
                src: group_src,
                group_id: layer.id,
            });
            if top_level {
                self.last_layer_uploads += 1;
                self.last_upload_bytes += width as usize * height as usize * 4;
            }
        }

        let mut src = 1usize;
        let mut dst = 0usize;
        let mut has_base = false;

        for layer in layers {
            if !layer.visible || !layer.opacity.is_finite() {
                continue;
            }
            if let Some(spec) = layer.adjustment {
                if !layer.adjustment_enabled || layer.opacity <= 0.0 {
                    continue;
                }
                if !has_base {
                    let clear_slot =
                        push_layer_param(params_list, LayerParams::untinted(0, 1, 0, 0.0));
                    ops.push(RenderOp::Clear {
                        uniform_slot: clear_slot,
                    });
                    src = 1;
                    dst = 0;
                    has_base = true;
                }
                let blend_slot = push_layer_param(
                    params_list,
                    LayerParams::untinted(
                        BlendMode::Normal.shader_id(),
                        0,
                        1,
                        layer.opacity.clamp(0.0, 1.0),
                    ),
                );
                ops.push(RenderOp::Adjustment {
                    spec: Box::new(spec),
                    src,
                    dst,
                    uniform_slot: blend_slot,
                });
                self.last_adjustment_passes += 1;
                std::mem::swap(&mut src, &mut dst);
                continue;
            }
            if !layer.contributes() || layer.opacity <= 0.0 {
                continue;
            }
            if layer.surface.width() != width || layer.surface.height() != height {
                continue;
            }

            if !layer.is_group() {
                self.upload_adjustment_bitmap(layer, width, height, top_level, partial);
            }

            let first = !has_base;
            if first {
                src = 0;
                dst = 1;
                has_base = true;
            }
            let blend_slot = push_layer_param(
                params_list,
                LayerParams::for_layer(
                    layer.blend_mode.shader_id(),
                    u32::from(first),
                    1,
                    layer.opacity.clamp(0.0, 1.0),
                    layer.greyout.then_some(layer.greyout_color),
                ),
            );
            if top_level || layer.is_group() {
                ops.push(RenderOp::BlendTop {
                    layer_id: layer.id,
                    uniform_slot: blend_slot,
                    src,
                    dst,
                });
            } else {
                ops.push(RenderOp::BlendChild {
                    layer_id: layer.id,
                    uniform_slot: blend_slot,
                    src,
                    dst,
                });
            }
            std::mem::swap(&mut src, &mut dst);
        }

        if !has_base {
            let clear_slot = push_layer_param(params_list, LayerParams::untinted(0, 1, 0, 0.0));
            ops.push(RenderOp::Clear {
                uniform_slot: clear_slot,
            });
            return 1;
        }
        src
    }

    fn upload_adjustment_bitmap(
        &mut self,
        layer: &Layer,
        width: u32,
        height: u32,
        top_level: bool,
        partial: Option<PartialUpload>,
    ) {
        let id = layer.id;
        let revision = layer.render_revision();
        let cache = if top_level {
            &mut self.layer_cache
        } else {
            &mut self.child_layer_cache
        };

        // Partial dirty-rect upload for an unmasked top-level bitmap layer.
        if top_level
            && let Some(upload) = partial
            && upload.layer_id == id
            && let Some(cached) = cache
                .get_mut(&id)
                .filter(|cached| cached.width == width && cached.height == height)
            && let Some(rect) = clip_rect_to_surface(upload.rect, width, height)
        {
            let row_bytes = width * 4;
            let offset = (rect.y as usize * width as usize + rect.x as usize) * 4;
            let data = &layer.surface.as_bytes()[offset..];
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &cached.texture.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: rect.x as u32,
                        y: rect.y as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(rect.height),
                },
                wgpu::Extent3d {
                    width: rect.width,
                    height: rect.height,
                    depth_or_array_layers: 1,
                },
            );
            cached.revision = revision;
            self.last_layer_uploads += 1;
            self.last_upload_bytes += (rect.width as usize) * (rect.height as usize) * 4;
            return;
        }

        let matches = cache.get(&id).is_some_and(|cached| {
            cached.revision == revision && cached.width == width && cached.height == height
        });
        if matches {
            return;
        }

        let masked_surface = layer
            .mask
            .as_ref()
            .is_some_and(|mask| mask.enabled)
            .then(|| layer.masked_surface());
        let bytes = masked_surface
            .as_ref()
            .map_or_else(|| layer.surface.as_bytes(), Surface::as_bytes);

        if let Some(cached) = cache
            .get_mut(&id)
            .filter(|cached| cached.width == width && cached.height == height)
        {
            // Reuse the existing GPU texture allocation in-place.
            self.queue.write_texture(
                cached.texture.texture.as_image_copy(),
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            cached.revision = revision;
        } else {
            let texture = GpuTexture::new(
                &self.device,
                if top_level {
                    "vpaint adjustment bitmap layer"
                } else {
                    "vpaint adjustment child bitmap"
                },
                width,
                height,
                wgpu::TextureFormat::Rgba8Unorm,
                LAYER_USAGE,
            );
            self.queue.write_texture(
                texture.texture.as_image_copy(),
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            cache.insert(
                id,
                CachedLayerTexture {
                    revision,
                    width,
                    height,
                    texture,
                    bind_groups: [None, None],
                    bind_gen: 0,
                },
            );
        }

        if top_level {
            self.last_layer_uploads += 1;
            self.last_upload_bytes += width as usize * height as usize * 4;
        }
    }

    fn execute_adjustment_ops(
        &self,
        ops: &[RenderOp],
        width: u32,
        height: u32,
    ) -> Result<(), GpuError> {
        let ping = self
            .ping
            .as_ref()
            .ok_or_else(|| GpuError::Resource("adjustment ping-pong missing".to_owned()))?;
        let scratch = self
            .adjustment_scratch
            .as_ref()
            .ok_or_else(|| GpuError::Resource("adjustment scratch texture missing".to_owned()))?;
        let wg_x = width.div_ceil(WORKGROUP_SIZE);
        let wg_y = height.div_ceil(WORKGROUP_SIZE);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vpaint adjustment composite"),
            });
        let mut adjustment_used_in_batch = false;

        for op in ops {
            match op {
                &RenderOp::Clear { uniform_slot } => {
                    self.encode_blend_pass(
                        &mut encoder,
                        &ping[0].view,
                        &ping[0].view,
                        &ping[1].view,
                        uniform_slot,
                        wg_x,
                        wg_y,
                    );
                }
                &RenderOp::BlendTop {
                    layer_id,
                    uniform_slot,
                    src,
                    dst,
                } => {
                    let cached = self.layer_cache.get(&layer_id).ok_or_else(|| {
                        GpuError::Resource(format!("adjustment layer texture {layer_id} missing"))
                    })?;
                    self.encode_blend_pass(
                        &mut encoder,
                        &ping[src].view,
                        &cached.texture.view,
                        &ping[dst].view,
                        uniform_slot,
                        wg_x,
                        wg_y,
                    );
                }
                &RenderOp::BlendChild {
                    layer_id,
                    uniform_slot,
                    src,
                    dst,
                } => {
                    let cached = self.child_layer_cache.get(&layer_id).ok_or_else(|| {
                        GpuError::Resource(format!("adjustment child texture {layer_id} missing"))
                    })?;
                    self.encode_blend_pass(
                        &mut encoder,
                        &ping[src].view,
                        &cached.texture.view,
                        &ping[dst].view,
                        uniform_slot,
                        wg_x,
                        wg_y,
                    );
                }
                RenderOp::Adjustment {
                    spec,
                    src,
                    dst,
                    uniform_slot,
                } => {
                    let (src, dst, uniform_slot) = (*src, *dst, *uniform_slot);
                    // `effect_uniform_buffer` / `effect_lut_buffer` hold one
                    // adjustment's parameters at a time, so flush only if an
                    // earlier adjustment already recorded into this batch.
                    if adjustment_used_in_batch {
                        self.queue.submit(Some(encoder.finish()));
                        encoder =
                            self.device
                                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                    label: Some("vpaint adjustment composite"),
                                });
                    }
                    self.encode_adjustment_effect(
                        &mut encoder,
                        &ping[src].view,
                        **spec,
                        &scratch.view,
                        wg_x,
                        wg_y,
                    );
                    adjustment_used_in_batch = true;
                    self.encode_blend_pass(
                        &mut encoder,
                        &ping[src].view,
                        &scratch.view,
                        &ping[dst].view,
                        uniform_slot,
                        wg_x,
                        wg_y,
                    );
                }
                &RenderOp::CopyPingToGroup { src, group_id } => {
                    let cached = self.layer_cache.get(&group_id).ok_or_else(|| {
                        GpuError::Resource(format!("group target texture {group_id} missing"))
                    })?;
                    encoder.copy_texture_to_texture(
                        ping[src].texture.as_image_copy(),
                        cached.texture.texture.as_image_copy(),
                        wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                &RenderOp::CopyPingToDisplay { src } => {
                    encoder.copy_texture_to_texture(
                        ping[src].texture.as_image_copy(),
                        self.display.texture.as_image_copy(),
                        wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
        }

        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    fn encode_adjustment_effect(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        spec: EffectSpec,
        output: &wgpu::TextureView,
        wg_x: u32,
        wg_y: u32,
    ) {
        let spec = spec.sanitized();
        let params = EffectParams::from_spec(&spec);
        self.queue
            .write_buffer(&self.effect_uniform_buffer, 0, bytemuck::bytes_of(&params));
        if let Some(lut) = effect_lut(&spec) {
            let words = lut.map(u32::from);
            self.queue
                .write_buffer(&self.effect_lut_buffer, 0, bytemuck::bytes_of(&words));
        }
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint adjustment pointwise"),
            layout: &self.effect_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.effect_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(output),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.effect_lut_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.effect_aux_buffer.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("vpaint adjustment effect pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.effect_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(wg_x, wg_y, 1);
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_blend_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        base: &wgpu::TextureView,
        layer: &wgpu::TextureView,
        output: &wgpu::TextureView,
        uniform_slot: u32,
        wg_x: u32,
        wg_y: u32,
    ) {
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vpaint adjustment blend"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniform_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(PARAMS_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(base),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(output),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(layer),
                },
            ],
        });
        let dynamic_offset = (u64::from(uniform_slot) * self.uniform_stride) as u32;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("vpaint adjustment blend compute"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[dynamic_offset]);
        pass.dispatch_workgroups(wg_x, wg_y, 1);
    }
}

fn push_layer_param(list: &mut Vec<LayerParams>, params: LayerParams) -> u32 {
    let slot = list.len() as u32;
    list.push(params);
    slot
}

fn collect_child_ids(layers: &[Layer], out: &mut HashSet<u64>) {
    for layer in layers {
        for child in &layer.children {
            out.insert(child.id);
            collect_child_ids(&child.children, out);
        }
    }
}
