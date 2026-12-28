// NV12 (Y R8Unorm + interleaved UV Rg8Unorm) -> linear-light Rgba16Float compute shader.
// Supports exact ITU-R BT.709, BT.601, BT.2020 matrices and Limited/Full ranges.

struct YuvParams {
    width: u32,
    height: u32,
    // 0 = Rec709, 1 = Rec601, 2 = Rec2020, 3 = LinearSrgb
    color_space: u32,
    // 0 = Limited (studio swing), 1 = Full (PC swing)
    color_range: u32,
};

@group(0) @binding(0) var y_tex: texture_2d<f32>;
@group(0) @binding(1) var uv_tex: texture_2d<f32>;
@group(0) @binding(2) var uv_sampler: sampler;
@group(0) @binding(3) var out_tex: texture_storage_2d<rgba16float, write>;
@group(0) @binding(4) var<uniform> params: YuvParams;

fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_channel(rgb.r),
        srgb_to_linear_channel(rgb.g),
        srgb_to_linear_channel(rgb.b),
    );
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }

    let y_raw = textureLoad(y_tex, vec2<i32>(i32(gid.x), i32(gid.y)), 0).r;
    let uv_coord = (vec2<f32>(f32(gid.x), f32(gid.y)) + vec2<f32>(0.5, 0.5))
        / vec2<f32>(f32(params.width), f32(params.height));
    let uv_raw = textureSampleLevel(uv_tex, uv_sampler, uv_coord, 0.0).rg;

    var y = y_raw;
    var cb = uv_raw.x - (128.0 / 255.0);
    var cr = uv_raw.y - (128.0 / 255.0);

    if (params.color_range == 0u) {
        // Limited / studio swing: Y in [16, 235], Cb/Cr in [16, 240]
        y = (y_raw - (16.0 / 255.0)) * (255.0 / 219.0);
        cb = (uv_raw.x - (128.0 / 255.0)) * (255.0 / 224.0);
        cr = (uv_raw.y - (128.0 / 255.0)) * (255.0 / 224.0);
    }

    var rgb: vec3<f32>;
    if (params.color_space == 1u) {
        // ITU-R BT.601 (Kr = 0.299, Kb = 0.114, Kg = 0.587)
        rgb = vec3<f32>(
            y + 1.402 * cr,
            y - 0.34413629 * cb - 0.71413629 * cr,
            y + 1.772 * cb,
        );
    } else if (params.color_space == 2u) {
        // ITU-R BT.2020 (Kr = 0.2627, Kb = 0.0593, Kg = 0.6780)
        rgb = vec3<f32>(
            y + 1.4746 * cr,
            y - 0.16455313 * cb - 0.57135313 * cr,
            y + 1.8814 * cb,
        );
    } else {
        // ITU-R BT.709 (Kr = 0.2126, Kb = 0.0722, Kg = 0.7152)
        rgb = vec3<f32>(
            y + 1.5748 * cr,
            y - 0.18732427 * cb - 0.46812427 * cr,
            y + 1.8556 * cb,
        );
    }

    let clamped = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    var linear_rgb = clamped;
    if (params.color_space != 3u) {
        linear_rgb = srgb_to_linear(clamped);
    }

    textureStore(out_tex, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(linear_rgb, 1.0));
}
