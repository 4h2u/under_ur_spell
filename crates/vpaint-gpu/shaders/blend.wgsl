// GPU compositor for 4nd3r_4r_sp3ll.
//
// One dispatch composites exactly one layer onto the ping-pong accumulator:
//
//   dst = blend_over(base, layer, mode, opacity)
//
// `base_tex` and `src_tex` are `Rgba8Unorm` textures. `textureLoad` therefore
// returns the stored 8-bit sRGB-encoded channel values as unorm floats
// (value / 255). The blend math below intentionally operates on those encoded
// values and mirrors `vpaint_core::blend::blend_over` exactly (the CPU reference
// does the same). No linear <-> sRGB conversion happens in this pass, which
// keeps GPU and CPU results bit-comparable within unorm rounding.
//
// `params.first != 0` means "treat the accumulator as transparent". It is set
// for the first visible layer (the CPU reference starts from a transparent
// surface as well) and for the empty-document clear pass.
//
// `params.has_layer == 0` is the clear pass used when a document has no visible
// layers: every output pixel is fully transparent.

struct LayerParams {
    mode: u32,
    first: u32,
    has_layer: u32,
    opacity: f32,
    tint_r: u32,
    tint_g: u32,
    tint_b: u32,
    tint_enabled: u32,
    origin_x: u32,
    origin_y: u32,
    region_w: u32,
    region_h: u32,
};

@group(0) @binding(0) var<uniform> params: LayerParams;
@group(0) @binding(1) var base_tex: texture_2d<f32>;
@group(0) @binding(2) var dst_tex: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(3) var src_tex: texture_2d<f32>;

// Blend modes, matching `vpaint_core::BlendMode::shader_id()`:
// 0 Normal, 1 Multiply, 2 Screen, 3 Overlay, 4 Darken, 5 Lighten,
// 6 Difference, 7 Add, 8 ColorBurn, 9 ColorDodge, 10 Reflect, 11 Glow,
// 12 Negation, 13 Xor, 14 SoftLight, 15 HardLight, 16 Exclusion,
// 17 Hue, 18 Saturation, 19 Color, 20 Luminosity.
//
// Mirrors `vpaint_core::blend::blend_channel`: inputs and the result are
// clamped into [0, 1] (`unit()` in the core reference).
fn blend_rgb(mode: u32, base: vec3<f32>, src: vec3<f32>) -> vec3<f32> {
    let b = clamp(base, vec3<f32>(0.0), vec3<f32>(1.0));
    let s = clamp(src, vec3<f32>(0.0), vec3<f32>(1.0));
    var out: vec3<f32>;
    switch (mode) {
        case 0u: { out = s; }
        case 1u: { out = b * s; }
        case 2u: { out = vec3<f32>(1.0) - (vec3<f32>(1.0) - b) * (vec3<f32>(1.0) - s); }
        case 3u: {
            let lo = 2.0 * b * s;
            let hi = vec3<f32>(1.0) - 2.0 * (vec3<f32>(1.0) - b) * (vec3<f32>(1.0) - s);
            out = select(hi, lo, b < vec3<f32>(0.5));
        }
        case 4u: { out = min(b, s); }
        case 5u: { out = max(b, s); }
        case 6u: { out = abs(b - s); }
        case 7u: { out = min(b + s, vec3<f32>(1.0)); }
        case 8u: {
            let safe_s = max(s, vec3<f32>(1e-6));
            let burned = vec3<f32>(1.0) - min((vec3<f32>(1.0) - b) / safe_s, vec3<f32>(1.0));
            out = select(burned, vec3<f32>(0.0), s <= vec3<f32>(0.0));
        }
        case 9u: {
            let safe_d = max(vec3<f32>(1.0) - s, vec3<f32>(1e-6));
            let dodged = min(b / safe_d, vec3<f32>(1.0));
            out = select(dodged, vec3<f32>(1.0), s >= vec3<f32>(1.0));
        }
        case 10u: {
            let safe_d = max(vec3<f32>(1.0) - s, vec3<f32>(1e-6));
            let refl = min((b * b) / safe_d, vec3<f32>(1.0));
            out = select(refl, vec3<f32>(1.0), s >= vec3<f32>(1.0));
        }
        case 11u: {
            let safe_d = max(vec3<f32>(1.0) - b, vec3<f32>(1e-6));
            let glow = min((s * s) / safe_d, vec3<f32>(1.0));
            out = select(glow, vec3<f32>(1.0), b >= vec3<f32>(1.0));
        }
        case 12u: { out = vec3<f32>(1.0) - abs(vec3<f32>(1.0) - b - s); }
        case 13u: { out = b + s - 2.0 * b * s; }
        case 14u: {
            let lo = b - (vec3<f32>(1.0) - 2.0 * s) * b * (vec3<f32>(1.0) - b);
            let d_lo = ((16.0 * b - vec3<f32>(12.0)) * b + vec3<f32>(4.0)) * b;
            let d_hi = sqrt(b);
            let d = select(d_hi, d_lo, b <= vec3<f32>(0.25));
            let hi = b + (2.0 * s - vec3<f32>(1.0)) * (d - b);
            out = select(hi, lo, s <= vec3<f32>(0.5));
        }
        case 15u: {
            let lo = 2.0 * b * s;
            let hi = vec3<f32>(1.0) - 2.0 * (vec3<f32>(1.0) - b) * (vec3<f32>(1.0) - s);
            out = select(hi, lo, s <= vec3<f32>(0.5));
        }
        case 16u: { out = b + s - 2.0 * b * s; }
        case 17u, 18u, 19u, 20u: { return blend_hsl(mode, base, src); }
        case 21u: { out = max(b + s - vec3<f32>(1.0), vec3<f32>(0.0)); }
        case 22u: { out = min(b + s, vec3<f32>(1.0)); }
        case 23u: { out = clamp(b + 2.0 * s - vec3<f32>(1.0), vec3<f32>(0.0), vec3<f32>(1.0)); }
        case 24u: {
            let s2_lo = 2.0 * s;
            let safe_lo = max(s2_lo, vec3<f32>(1e-6));
            let lo_v = vec3<f32>(1.0) - min((vec3<f32>(1.0) - b) / safe_lo, vec3<f32>(1.0));
            let lo = select(lo_v, vec3<f32>(0.0), s2_lo <= vec3<f32>(0.0));
            let s2_hi = 2.0 * s - vec3<f32>(1.0);
            let safe_hi = max(vec3<f32>(1.0) - s2_hi, vec3<f32>(1e-6));
            let hi_v = min(b / safe_hi, vec3<f32>(1.0));
            let hi = select(hi_v, vec3<f32>(1.0), s2_hi >= vec3<f32>(1.0));
            out = select(hi, lo, s <= vec3<f32>(0.5));
        }
        case 25u: {
            let lo = min(b, 2.0 * s);
            let hi = max(b, 2.0 * s - vec3<f32>(1.0));
            out = select(hi, lo, s <= vec3<f32>(0.5));
        }
        case 26u: { out = select(vec3<f32>(0.0), vec3<f32>(1.0), b + s >= vec3<f32>(1.0)); }
        case 27u: { out = max(b - s, vec3<f32>(0.0)); }
        case 28u: {
            let safe_s = max(s, vec3<f32>(1e-6));
            let div_v = min(b / safe_s, vec3<f32>(1.0));
            out = select(div_v, vec3<f32>(1.0), s <= vec3<f32>(0.0));
        }
        case 29u: { out = clamp(b - s + vec3<f32>(0.5), vec3<f32>(0.0), vec3<f32>(1.0)); }
        case 30u: { out = clamp(b + s - vec3<f32>(0.5), vec3<f32>(0.0), vec3<f32>(1.0)); }
        case 31u: { out = (b + s) * 0.5; }
        default: { out = s; }
    }
    return clamp(out, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn rgb_to_hsl(rgb: vec3<f32>) -> vec3<f32> {
    let maximum = max(rgb.r, max(rgb.g, rgb.b));
    let minimum = min(rgb.r, min(rgb.g, rgb.b));
    let light = (maximum + minimum) * 0.5;
    let delta = maximum - minimum;
    if (delta <= 0.000001) {
        return vec3<f32>(0.0, 0.0, light);
    }
    let saturation = delta / max(1.0 - abs(2.0 * light - 1.0), 0.000001);
    var hue: f32;
    if (maximum == rgb.r) {
        hue = ((rgb.g - rgb.b) / delta) % 6.0;
        if (hue < 0.0) { hue = hue + 6.0; }
    } else if (maximum == rgb.g) {
        hue = (rgb.b - rgb.r) / delta + 2.0;
    } else {
        hue = (rgb.r - rgb.g) / delta + 4.0;
    }
    return vec3<f32>(hue / 6.0, clamp(saturation, 0.0, 1.0), light);
}

fn hsl_to_rgb(hsl: vec3<f32>) -> vec3<f32> {
    let hue = fract(hsl.x);
    let saturation = clamp(hsl.y, 0.0, 1.0);
    let light = clamp(hsl.z, 0.0, 1.0);
    let c = (1.0 - abs(2.0 * light - 1.0)) * saturation;
    let hp = hue * 6.0;
    let x = c * (1.0 - abs((hp % 2.0) - 1.0));
    let m = light - c * 0.5;
    var rgb: vec3<f32>;
    if (hp < 1.0) {
        rgb = vec3<f32>(c, x, 0.0);
    } else if (hp < 2.0) {
        rgb = vec3<f32>(x, c, 0.0);
    } else if (hp < 3.0) {
        rgb = vec3<f32>(0.0, c, x);
    } else if (hp < 4.0) {
        rgb = vec3<f32>(0.0, x, c);
    } else if (hp < 5.0) {
        rgb = vec3<f32>(x, 0.0, c);
    } else {
        rgb = vec3<f32>(c, 0.0, x);
    }
    return clamp(rgb + vec3<f32>(m), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn blend_hsl(mode: u32, base: vec3<f32>, src: vec3<f32>) -> vec3<f32> {
    let b = rgb_to_hsl(base);
    let s = rgb_to_hsl(src);
    if (mode == 17u) {
        return hsl_to_rgb(vec3<f32>(s.x, b.y, b.z));
    } else if (mode == 18u) {
        return hsl_to_rgb(vec3<f32>(b.x, s.y, b.z));
    } else if (mode == 19u) {
        return hsl_to_rgb(vec3<f32>(s.x, s.y, b.z));
    }
    return hsl_to_rgb(vec3<f32>(b.x, b.y, s.z));
}

// The CPU stores every compositing step through `Rgba8::from_f32`, which is
// `round(clamp(v, 0, 1) * 255)` with half away from zero. Doing the same
// explicit rounding here (comparison-based, so `x + 0.5` cannot round up in
// f32) makes the per-layer unorm rounding match the CPU exactly.
fn cpu_round(value: f32) -> f32 {
    let scaled = clamp(value, 0.0, 1.0) * 255.0;
    let base = floor(scaled);
    if (scaled - base >= 0.5) {
        return (base + 1.0) / 255.0;
    }
    return base / 255.0;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = textureDimensions(dst_tex);
    let reg_w = select(dims.x, params.region_w, params.region_w > 0u);
    let reg_h = select(dims.y, params.region_h, params.region_h > 0u);
    if (gid.x >= reg_w || gid.y >= reg_h) {
        return;
    }
    let px = params.origin_x + gid.x;
    let py = params.origin_y + gid.y;
    if (px >= dims.x || py >= dims.y) {
        return;
    }
    let coord = vec2<i32>(i32(px), i32(py));

    if (params.has_layer == 0u) {
        // No visible layers: the document is fully transparent.
        textureStore(dst_tex, coord, vec4<f32>(0.0, 0.0, 0.0, 0.0));
        return;
    }

    let raw_src = textureLoad(src_tex, coord, 0);
    var base = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    if (params.first == 0u) {
        base = textureLoad(base_tex, coord, 0);
    }

    let sa = clamp(raw_src.a * params.opacity, 0.0, 1.0);
    if (sa <= 0.0) {
        // Transparent source: the CPU reference returns the base untouched.
        textureStore(dst_tex, coord, base);
        return;
    }

    var src_rgb = raw_src.rgb;
    if (params.tint_enabled == 1u) {
        let pr = u32(round(clamp(raw_src.r, 0.0, 1.0) * 255.0));
        let pg = u32(round(clamp(raw_src.g, 0.0, 1.0) * 255.0));
        let pb = u32(round(clamp(raw_src.b, 0.0, 1.0) * 255.0));
        src_rgb = vec3<f32>(
            f32((pr * 64u + params.tint_r * 191u + 127u) / 255u) / 255.0,
            f32((pg * 64u + params.tint_g * 191u + 127u) / 255u) / 255.0,
            f32((pb * 64u + params.tint_b * 191u + 127u) / 255u) / 255.0,
        );
    } else if (params.tint_enabled == 2u) {
        let pr = u32(round(clamp(raw_src.r, 0.0, 1.0) * 255.0));
        let pg = u32(round(clamp(raw_src.g, 0.0, 1.0) * 255.0));
        let pb = u32(round(clamp(raw_src.b, 0.0, 1.0) * 255.0));
        let luma = (pr * 77u + pg * 150u + pb * 29u + 128u) >> 8u;
        src_rgb = vec3<f32>(
            f32((luma * 89u + params.tint_r * 166u + 127u) / 255u) / 255.0,
            f32((luma * 89u + params.tint_g * 166u + 127u) / 255u) / 255.0,
            f32((luma * 89u + params.tint_b * 166u + 127u) / 255u) / 255.0,
        );
    }

    let ba = base.a;
    let out_a = min(sa + ba * (1.0 - sa), 1.0);
    if (out_a <= 0.0) {
        textureStore(dst_tex, coord, vec4<f32>(0.0, 0.0, 0.0, 0.0));
        return;
    }

    // Straight-alpha source-over with the backdrop-aware blend term, exactly
    // like `vpaint_core::blend::blend_over_f32`:
    //
    //   cs'   = (1 - ba) * src.rgb + ba * B(base.rgb, src.rgb)
    //   out   = (sa * cs' + (1 - sa) * ba * base.rgb) / out.a
    //
    // The `(1 - ba)` term keeps the plain source color wherever the backdrop is
    // transparent (nothing to blend the source against).
    let blended = blend_rgb(params.mode, base.rgb, src_rgb);
    let effective = (1.0 - ba) * src_rgb + ba * blended;
    let out_rgb = (sa * effective + (1.0 - sa) * ba * base.rgb) / out_a;
    textureStore(
        dst_tex,
        coord,
        vec4<f32>(
            cpu_round(out_rgb.r),
            cpu_round(out_rgb.g),
            cpu_round(out_rgb.b),
            cpu_round(out_a),
        ),
    );
}
