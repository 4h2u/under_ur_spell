// Separable Gaussian blur pass for 4nd3r_4r_sp3ll (`EffectSpec::GaussianBlur`).
//
// The blur runs as two dispatches of this shader (ping-pong textures):
//   1. horizontal pass: direction = (1, 0)
//   2. vertical pass:   direction = (0, 1)
//
// It mirrors `vpaint_core::effects::gaussian_blur` exactly:
//   * RGB is convolved on the stored sRGB-encoded values (normalized to [0, 1],
//     no linearization) and clamped to [0, 1] before the unorm store,
//   * the taps are the *same* normalized 1-D kernel computed by the CPU reference
//     (`vpaint_core::effects::gaussian_kernel`) and uploaded as a read-only
//     storage buffer, so there is no `exp()` mismatch between CPU and GPU,
//   * sampling is edge-repeat: out-of-range coordinates are clamped to the
//     surface border,
//   * alpha is copied byte-identically from the source pixel (the CPU reference
//     never filters alpha).

struct BlurParams {
    // (1, 0) for the horizontal pass, (0, 1) for the vertical pass.
    direction: vec2<i32>,
    // Integer kernel radius; the taps array has radius + 1 entries.
    radius: i32,
    _padding: i32,
};

@group(0) @binding(0) var<uniform> params: BlurParams;
// Normalized symmetric taps: taps[k] is the weight for distance k.
@group(0) @binding(1) var<storage, read> taps: array<f32>;
@group(0) @binding(2) var src_tex: texture_2d<f32>;
@group(0) @binding(3) var dst_tex: texture_storage_2d<rgba8unorm, write>;

var<workgroup> tile: array<vec3<f32>, 192>;

@compute @workgroup_size(64, 1)
fn main_h(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(workgroup_id) wgid: vec3<u32>,
) {
    let dst_dims = textureDimensions(dst_tex);
    let src_dims = vec2<i32>(textureDimensions(src_tex));
    let max_coord = src_dims - vec2<i32>(1);
    let y = clamp(i32(gid.y), 0, max_coord.y);
    let radius = u32(params.radius);

    if (params.radius <= 64) {
        let base_x = i32(wgid.x) * 64;
        let lx = i32(lid.x);
        let left_x = clamp(base_x - 64 + lx, 0, max_coord.x);
        let mid_x = clamp(base_x + lx, 0, max_coord.x);
        let right_x = clamp(base_x + 64 + lx, 0, max_coord.x);
        let center_raw = textureLoad(src_tex, vec2<i32>(mid_x, y), 0);
        tile[lid.x] = textureLoad(src_tex, vec2<i32>(left_x, y), 0).rgb;
        tile[lid.x + 64u] = center_raw.rgb;
        tile[lid.x + 128u] = textureLoad(src_tex, vec2<i32>(right_x, y), 0).rgb;
        workgroupBarrier();

        if (gid.x < dst_dims.x && gid.y < dst_dims.y) {
            let c = lx + 64;
            var acc = tile[u32(c)] * taps[0u];
            for (var k: u32 = 1u; k <= radius; k = k + 1u) {
                let weight = taps[k];
                let ki = i32(k);
                acc = acc + tile[u32(c - ki)] * weight;
                acc = acc + tile[u32(c + ki)] * weight;
            }
            let rgb = clamp(acc, vec3<f32>(0.0), vec3<f32>(1.0));
            textureStore(dst_tex, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(rgb, center_raw.a));
        }
        return;
    }

    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let center = vec2<i32>(i32(gid.x), i32(gid.y));
    let center_raw = textureLoad(src_tex, center, 0);
    var acc = center_raw.rgb * taps[0u];
    for (var k: u32 = 1u; k <= radius; k = k + 1u) {
        let weight = taps[k];
        let offset = vec2<i32>(i32(k), 0);
        let left = clamp(center - offset, vec2<i32>(0), max_coord);
        let right = clamp(center + offset, vec2<i32>(0), max_coord);
        acc = acc + textureLoad(src_tex, left, 0).rgb * weight;
        acc = acc + textureLoad(src_tex, right, 0).rgb * weight;
    }
    let rgb = clamp(acc, vec3<f32>(0.0), vec3<f32>(1.0));
    textureStore(dst_tex, center, vec4<f32>(rgb, center_raw.a));
}

@compute @workgroup_size(1, 64)
fn main_v(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(workgroup_id) wgid: vec3<u32>,
) {
    let dst_dims = textureDimensions(dst_tex);
    let src_dims = vec2<i32>(textureDimensions(src_tex));
    let max_coord = src_dims - vec2<i32>(1);
    let x = clamp(i32(gid.x), 0, max_coord.x);
    let radius = u32(params.radius);

    if (params.radius <= 64) {
        let base_y = i32(wgid.y) * 64;
        let ly = i32(lid.y);
        let top_y = clamp(base_y - 64 + ly, 0, max_coord.y);
        let mid_y = clamp(base_y + ly, 0, max_coord.y);
        let bot_y = clamp(base_y + 64 + ly, 0, max_coord.y);
        let center_raw = textureLoad(src_tex, vec2<i32>(x, mid_y), 0);
        tile[lid.y] = textureLoad(src_tex, vec2<i32>(x, top_y), 0).rgb;
        tile[lid.y + 64u] = center_raw.rgb;
        tile[lid.y + 128u] = textureLoad(src_tex, vec2<i32>(x, bot_y), 0).rgb;
        workgroupBarrier();

        if (gid.x < dst_dims.x && gid.y < dst_dims.y) {
            let c = ly + 64;
            var acc = tile[u32(c)] * taps[0u];
            for (var k: u32 = 1u; k <= radius; k = k + 1u) {
                let weight = taps[k];
                let ki = i32(k);
                acc = acc + tile[u32(c - ki)] * weight;
                acc = acc + tile[u32(c + ki)] * weight;
            }
            let rgb = clamp(acc, vec3<f32>(0.0), vec3<f32>(1.0));
            textureStore(dst_tex, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(rgb, center_raw.a));
        }
        return;
    }

    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let center = vec2<i32>(i32(gid.x), i32(gid.y));
    let center_raw = textureLoad(src_tex, center, 0);
    var acc = center_raw.rgb * taps[0u];
    for (var k: u32 = 1u; k <= radius; k = k + 1u) {
        let weight = taps[k];
        let offset = vec2<i32>(0, i32(k));
        let top = clamp(center - offset, vec2<i32>(0), max_coord);
        let bot = clamp(center + offset, vec2<i32>(0), max_coord);
        acc = acc + textureLoad(src_tex, top, 0).rgb * weight;
        acc = acc + textureLoad(src_tex, bot, 0).rgb * weight;
    }
    let rgb = clamp(acc, vec3<f32>(0.0), vec3<f32>(1.0));
    textureStore(dst_tex, center, vec4<f32>(rgb, center_raw.a));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(dst_tex);
    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }

    let src_dims = vec2<i32>(textureDimensions(src_tex));
    let max_coord = src_dims - vec2<i32>(1);
    let center = vec2<i32>(i32(gid.x), i32(gid.y));
    let center_raw = textureLoad(src_tex, center, 0);

    var acc = center_raw.rgb * taps[0u];
    let radius = u32(params.radius);
    for (var k: u32 = 1u; k <= radius; k = k + 1u) {
        let weight = taps[k];
        let offset = params.direction * i32(k);
        let left = clamp(center - offset, vec2<i32>(0), max_coord);
        let right = clamp(center + offset, vec2<i32>(0), max_coord);
        acc = acc + textureLoad(src_tex, left, 0).rgb * weight;
        acc = acc + textureLoad(src_tex, right, 0).rgb * weight;
    }

    let rgb = clamp(acc, vec3<f32>(0.0), vec3<f32>(1.0));
    textureStore(dst_tex, center, vec4<f32>(rgb, center_raw.a));
}
