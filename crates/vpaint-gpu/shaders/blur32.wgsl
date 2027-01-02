// Gaussian blur pass with an `Rgba32Float` accumulator target, used by the
// Glow effect.
//
// The regular `blur.wgsl` writes `Rgba8Unorm` ping-pong textures, which is
// perfect for the GaussianBlur effect but loses precision between the
// horizontal and vertical pass. Glow multiplies the blurred result by an
// intensity of up to 4, so it needs the CPU reference's f32 intermediate:
// this shader mirrors `vpaint_core::effects::gaussian_blur` and stores the raw
// f32 accumulator (both passes), while the combine pass quantizes it exactly
// like `Rgba8::from_f32`.
//
// The taps are the normalized CPU kernel taps, uploaded unchanged. Sampling is
// edge-repeat and alpha is copied (never filtered).

struct BlurParams {
    // (1, 0) for the horizontal pass, (0, 1) for the vertical pass.
    direction: vec2<i32>,
    // Integer kernel radius; the taps array has radius + 1 entries.
    radius: i32,
    // When non-zero, read source alpha as RGB (used by DropShadow to blur the
    // alpha mask directly on the GPU without a CPU Rgba32Float upload).
    source_alpha_as_rgb: i32,
};

@group(0) @binding(0) var<uniform> params: BlurParams;
@group(0) @binding(1) var<storage, read> taps: array<f32>;
@group(0) @binding(2) var src_tex: texture_2d<f32>;
@group(0) @binding(3) var dst_tex: texture_storage_2d<rgba32float, write>;

fn load_tap(coord: vec2<i32>) -> vec3<f32> {
    let raw = textureLoad(src_tex, coord, 0);
    if (params.source_alpha_as_rgb != 0) {
        let a = clamp(round(clamp(raw.a, 0.0, 1.0) * 255.0), 0.0, 255.0) / 255.0;
        return vec3<f32>(a, a, a);
    }
    return raw.rgb;
}

var<workgroup> tile: array<vec3<f32>, 192>;

fn rgb_from_raw(raw: vec4<f32>) -> vec3<f32> {
    if (params.source_alpha_as_rgb != 0) {
        let a = clamp(round(clamp(raw.a, 0.0, 1.0) * 255.0), 0.0, 255.0) / 255.0;
        return vec3<f32>(a, a, a);
    }
    return raw.rgb;
}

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
        tile[lid.x] = load_tap(vec2<i32>(left_x, y));
        tile[lid.x + 64u] = rgb_from_raw(center_raw);
        tile[lid.x + 128u] = load_tap(vec2<i32>(right_x, y));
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
            let alpha = select(center_raw.a, 1.0, params.source_alpha_as_rgb != 0);
            textureStore(dst_tex, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(acc, alpha));
        }
        return;
    }

    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let center = vec2<i32>(i32(gid.x), i32(gid.y));
    let center_raw = textureLoad(src_tex, center, 0);
    var acc = rgb_from_raw(center_raw) * taps[0u];
    for (var k: u32 = 1u; k <= radius; k = k + 1u) {
        let weight = taps[k];
        let offset = vec2<i32>(i32(k), 0);
        let left = clamp(center - offset, vec2<i32>(0), max_coord);
        let right = clamp(center + offset, vec2<i32>(0), max_coord);
        acc = acc + load_tap(left) * weight;
        acc = acc + load_tap(right) * weight;
    }
    let alpha = select(center_raw.a, 1.0, params.source_alpha_as_rgb != 0);
    textureStore(dst_tex, center, vec4<f32>(acc, alpha));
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
        tile[lid.y] = load_tap(vec2<i32>(x, top_y));
        tile[lid.y + 64u] = rgb_from_raw(center_raw);
        tile[lid.y + 128u] = load_tap(vec2<i32>(x, bot_y));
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
            let alpha = select(center_raw.a, 1.0, params.source_alpha_as_rgb != 0);
            textureStore(dst_tex, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(acc, alpha));
        }
        return;
    }

    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let center = vec2<i32>(i32(gid.x), i32(gid.y));
    let center_raw = textureLoad(src_tex, center, 0);
    var acc = rgb_from_raw(center_raw) * taps[0u];
    for (var k: u32 = 1u; k <= radius; k = k + 1u) {
        let weight = taps[k];
        let offset = vec2<i32>(0, i32(k));
        let top = clamp(center - offset, vec2<i32>(0), max_coord);
        let bot = clamp(center + offset, vec2<i32>(0), max_coord);
        acc = acc + load_tap(top) * weight;
        acc = acc + load_tap(bot) * weight;
    }
    let alpha = select(center_raw.a, 1.0, params.source_alpha_as_rgb != 0);
    textureStore(dst_tex, center, vec4<f32>(acc, alpha));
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

    var acc = rgb_from_raw(center_raw) * taps[0u];
    let radius = u32(params.radius);
    for (var k: u32 = 1u; k <= radius; k = k + 1u) {
        let weight = taps[k];
        let offset = params.direction * i32(k);
        let left = clamp(center - offset, vec2<i32>(0), max_coord);
        let right = clamp(center + offset, vec2<i32>(0), max_coord);
        acc = acc + load_tap(left) * weight;
        acc = acc + load_tap(right) * weight;
    }

    // No clamp/rounding: the combine pass quantizes exactly like the CPU.
    let alpha = select(center_raw.a, 1.0, params.source_alpha_as_rgb != 0);
    textureStore(dst_tex, center, vec4<f32>(acc, alpha));
}
