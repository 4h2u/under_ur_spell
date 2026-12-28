// Linear-light Rgba16Float layer compositor shader.
// Composites a source layer onto the active render target with opacity, scale, offset,
// UV crop rectangle, and crossfade mix_factor.

struct CompositeUniforms {
    // x: opacity, y: mix_factor, z/w: reserved
    opacity_mix: vec4<f32>,
    // xy: scale_xy, zw: offset_xy (in normalized target UV space)
    transform: vec4<f32>,
    // xy: crop min UV (u0, v0), zw: crop max UV (u1, v1)
    crop_uv_rect: vec4<f32>,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;
@group(0) @binding(2) var<uniform> uniforms: CompositeUniforms;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let p = positions[vertex_index];
    var out: VertexOut;
    out.position = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let opacity = clamp(uniforms.opacity_mix.x, 0.0, 1.0);
    let mix_factor = clamp(uniforms.opacity_mix.y, 0.0, 1.0);
    let scale_xy = max(abs(uniforms.transform.xy), vec2<f32>(1e-5, 1e-5));
    let offset_xy = uniforms.transform.zw;

    let centered = in.uv - vec2<f32>(0.5, 0.5) - offset_xy;
    let local_uv = centered / scale_xy + vec2<f32>(0.5, 0.5);

    if (any(local_uv < vec2<f32>(0.0)) || any(local_uv > vec2<f32>(1.0))) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }

    let crop_min = uniforms.crop_uv_rect.xy;
    let crop_max = uniforms.crop_uv_rect.zw;
    let sample_uv = mix(crop_min, crop_max, local_uv);

    let sampled = textureSample(src_tex, src_sampler, sample_uv);
    let out_alpha = clamp(sampled.a * opacity * mix_factor, 0.0, 1.0);
    return vec4<f32>(sampled.rgb, out_alpha);
}
