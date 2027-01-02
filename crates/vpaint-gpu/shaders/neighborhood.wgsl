// Neighborhood effects for 4nd3r_4r_sp3ll: Pixelate (mode 7), EdgeDetect (mode 8),
// Sharpen (11), Emboss (12), OilPaint (15), MotionBlur (16),
// PencilSketch (17), InkSketch (25), Outline mask dilation (28),
// SharpenLaplacian (29), DirectionalEmboss (30), RadialBlur (31),
// ZoomBlur (32), Bulge (33), Twist (34), SurfaceBlur (37),
// FragmentBlur (39), Tile (40), Bevel (47) and ReduceNoise (50).
//
// Unlike the pointwise effects (effect.wgsl) these need to read neighbouring
// pixels, so they run as their own compute pass with an input texture. Both
// mirror `vpaint_core::effects` exactly:
//
// * Pixelate: replace the RGB of every pixel with the mean RGB of its clipped
//   `block_size` x `block_size` block (blocks are aligned to the canvas origin
//   and right/bottom blocks are clipped at the border). The mean is the
//   unweighted f32 average of the stored sRGB-encoded RGB channels, accumulated
//   row-major; alpha is copied byte-identically from the source pixel.
// * EdgeDetect: 3x3 Sobel on the Rec. 601 luma of the sRGB-encoded channels,
//   sampled with edge-repeat clamping at the borders. The RGB result is
//   `clamp(clamp(sqrt(gx^2 + gy^2) / 4, 0, 1) * strength, 0, 1)` and alpha is
//   copied byte-identically. The accumulation order matches the CPU reference.

struct NeighborhoodParams {
    // 7 Pixelate, 8 EdgeDetect, 11 Sharpen, 12 Emboss, 15 OilPaint,
    // 16 MotionBlur, 17 PencilSketch.
    mode: u32,
    // Pixelate block size (1 = identity, otherwise 2..=64), OilPaint brush size
    // (1..=8) or MotionBlur tap radius d (0..=64); sanitized by the CPU side.
    block_size: u32,
    // EdgeDetect/PencilSketch strength (0..=4), Sharpen/Emboss amount (0..=2).
    strength: f32,
    _padding: u32,
    // MotionBlur direction (cos(angle), sin(angle)); computed on the CPU so the
    // tap offsets match the reference bit for bit.
    direction: vec2<f32>,
    _padding2: vec2<f32>,
};

@group(0) @binding(0) var<uniform> params: NeighborhoodParams;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var dst_tex: texture_storage_2d<rgba8unorm, write>;
// RadialBlur: per-step (sin, cos) pairs; ZoomBlur: per-step factors.
@group(0) @binding(3) var<storage, read> rotation: array<f32>;

fn luma(c: vec3<f32>) -> f32 {
    return 0.299 * c.r + 0.587 * c.g + 0.114 * c.b;
}

// Rec.601 luma on the 0..=255 scale (the CPU emboss compares these values).
fn luma255(c: vec3<f32>) -> f32 {
    return luma(c) * 255.0;
}

// Deterministic .5 tie-break shared with the CPU blur sampling
// (`vpaint_core::NEAREST_SAMPLE_BIAS`): adding it before rounding keeps
// CPU/GPU ulp differences from selecting different neighbour pixels.
const NEAREST_SAMPLE_BIAS: f32 = 1e-4;

// Rust's `f32::round()` rounds half away from zero; WGSL's `round()` rounds
// half to even. The motion-blur tap offsets must match the CPU exactly.
// Note: implementing this as `floor(x + 0.5)` is wrong near the boundary,
// because `x + 0.5` itself is rounded to f32 (0.49999997 + 0.5 == 1.0).
fn round_half_away(value: f32) -> f32 {
    if (value >= 0.0) {
        let base = floor(value);
        if (value - base >= 0.5) {
            return base + 1.0;
        }
        return base;
    }
    let base = ceil(value);
    if (base - value >= 0.5) {
        return base - 1.0;
    }
    return base;
}

// The CPU reference normalizes 8-bit channels as `byte as f32 / 255.0`.
// Recovering the byte first makes the GPU use the *same* f32 values regardless
// of the backend's unorm -> float conversion (which may differ by one ulp and
// would otherwise shift a block mean across a rounding boundary).
fn exact_channel(channel: f32) -> f32 {
    let byte = clamp(round(clamp(channel, 0.0, 1.0) * 255.0), 0.0, 255.0);
    return byte / 255.0;
}

// Exact RGBA bytes of one texel (alpha included, needed by the blur averages).
fn load_rgba_exact(coord: vec2<i32>) -> vec4<f32> {
    let raw = textureLoad(src_tex, coord, 0);
    return vec4<f32>(
        exact_channel(raw.r),
        exact_channel(raw.g),
        exact_channel(raw.b),
        exact_channel(raw.a),
    );
}

// Nearest-neighbour sample with edge clamping; the CPU rounds half away from
// zero (`f32::round`), mirrored by `round_half_away`.
fn nearest_sample(coords: vec2<f32>) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(src_tex));
    let p = clamp(
        vec2<i32>(
            i32(round_half_away(coords.x + NEAREST_SAMPLE_BIAS)),
            i32(round_half_away(coords.y + NEAREST_SAMPLE_BIAS)),
        ),
        vec2<i32>(0),
        dims - vec2<i32>(1),
    );
    return load_rgba_exact(p);
}

fn load_rgb(coord: vec2<i32>) -> vec3<f32> {
    let raw = textureLoad(src_tex, coord, 0).rgb;
    return vec3<f32>(exact_channel(raw.r), exact_channel(raw.g), exact_channel(raw.b));
}

// Exact normalized alpha byte (`a/255`) at a neighbour coordinate.
fn load_alpha(coord: vec2<i32>) -> f32 {
    return exact_channel(textureLoad(src_tex, coord, 0).a);
}

// Variance comparison epsilon shared with the CPU reference
// (`vpaint_core::OIL_PAINT_VARIANCE_EPSILON`). A quadrant only replaces the
// current best when it is clearly better; near-equal variances therefore
// deterministically pick the earlier quadrant (TL, TR, BL, BR) on both sides.
const OIL_PAINT_VARIANCE_EPSILON: f32 = 1e-5;

// The CPU stores through `Rgba8::from_f32` = `round(clamp(v, 0, 1) * 255)`
// (round half away from zero). Doing the same explicit rounding here avoids the
// backend's unorm-store tie handling at exact `.5` values.
fn cpu_round(value: f32) -> f32 {
    let scaled = clamp(value, 0.0, 1.0) * 255.0;
    return floor(scaled + 0.5) / 255.0;
}

// Rec. 601 luma at an edge-repeat clamped offset (kx, ky) from `center`.
fn sample_luma(center: vec2<i32>, kx: i32, ky: i32, max_coord: vec2<i32>) -> f32 {
    let p = clamp(center + vec2<i32>(kx, ky), vec2<i32>(0), max_coord);
    return luma(load_rgb(p));
}

// Sobel edge magnitude on the luma plane with edge-repeat, `/4` normalisation
// and the `strength` multiplier; shared by EdgeDetect, PencilSketch, and InkSketch.
// Loads each of the 8 unique neighbors exactly once.
fn sobel_edge(center: vec2<i32>, max_coord: vec2<i32>, strength: f32) -> f32 {
    let tl = sample_luma(center, -1, -1, max_coord);
    let tc = sample_luma(center, 0, -1, max_coord);
    let tr = sample_luma(center, 1, -1, max_coord);
    let ml = sample_luma(center, -1, 0, max_coord);
    let mr = sample_luma(center, 1, 0, max_coord);
    let bl = sample_luma(center, -1, 1, max_coord);
    let bc = sample_luma(center, 0, 1, max_coord);
    let br = sample_luma(center, 1, 1, max_coord);
    let gx = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
    let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
    let magnitude = clamp(sqrt(gx * gx + gy * gy) / 4.0, 0.0, 1.0);
    return clamp(magnitude * strength, 0.0, 1.0);
}

struct QuadrantStats {
    mean_rgb: vec3<f32>,
    variance: f32,
};

// One Kuwahara quadrant: `(r+1) x (r+1)` pixels from (dx0..=dx1, dy0..=dy1)
// including the centre pixel, sampled with edge-repeat. Mean of the RGB
// channels and population variance of the Rec. 601 luma.
fn quadrant_stats(
    center: vec2<i32>,
    dx0: i32,
    dx1: i32,
    dy0: i32,
    dy1: i32,
    max_coord: vec2<i32>,
) -> QuadrantStats {
    var sum_rgb = vec3<f32>(0.0);
    var sum_luma = 0.0;
    var sum_luma_sq = 0.0;
    var count = 0.0;
    for (var dy: i32 = dy0; dy <= dy1; dy = dy + 1) {
        for (var dx: i32 = dx0; dx <= dx1; dx = dx + 1) {
            let p = clamp(center + vec2<i32>(dx, dy), vec2<i32>(0), max_coord);
            let rgb = load_rgb(p);
            let l = luma(rgb);
            sum_rgb = sum_rgb + rgb;
            sum_luma = sum_luma + l;
            sum_luma_sq = sum_luma_sq + l * l;
            count = count + 1.0;
        }
    }
    let mean_luma = sum_luma / count;
    // Population variance; the CPU clamps the f32 result to >= 0.
    let variance = max(sum_luma_sq / count - mean_luma * mean_luma, 0.0);
    return QuadrantStats(sum_rgb / count, variance);
}

@compute @workgroup_size(8, 8)
fn main_median(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(dst_tex);
    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let src_dims = vec2<i32>(textureDimensions(src_tex));
    let max_coord = src_dims - vec2<i32>(1);
    let center = vec2<i32>(i32(gid.x), i32(gid.y));
    let out_alpha = textureLoad(src_tex, center, 0).a;

    // MedianBlur: per-channel u8 median over a (2r+1)^2 square window with
    // edge-repeat sampling. Isolated in its own entry point so the 1 KiB
    // private histogram does not reduce occupancy for other neighborhood modes.
    let radius = i32(params.block_size);
    let side = 2u * u32(max(radius, 1)) + 1u;
    let middle = (side * side) / 2u;
    var medians: array<u32, 3>;
    for (var channel = 0u; channel < 3u; channel = channel + 1u) {
        var histogram: array<u32, 256>;
        for (var slot = 0u; slot < 256u; slot = slot + 1u) {
            histogram[slot] = 0u;
        }
        for (var dy = -radius; dy <= radius; dy = dy + 1) {
            for (var dx = -radius; dx <= radius; dx = dx + 1) {
                let p = clamp(center + vec2<i32>(dx, dy), vec2<i32>(0), max_coord);
                let raw = textureLoad(src_tex, p, 0);
                var channel_value = raw.r;
                if (channel == 1u) {
                    channel_value = raw.g;
                } else if (channel == 2u) {
                    channel_value = raw.b;
                }
                let byte = u32(round(clamp(channel_value, 0.0, 1.0) * 255.0));
                histogram[byte] = histogram[byte] + 1u;
            }
        }
        var cumulative = 0u;
        var median = 0u;
        for (var value = 0u; value < 256u; value = value + 1u) {
            cumulative = cumulative + histogram[value];
            if (cumulative > middle) {
                median = value;
                break;
            }
        }
        medians[channel] = median;
    }
    let out = vec3<f32>(f32(medians[0]), f32(medians[1]), f32(medians[2])) / 255.0;
    let rgb = vec3<f32>(cpu_round(out.r), cpu_round(out.g), cpu_round(out.b));
    textureStore(dst_tex, center, vec4<f32>(rgb, cpu_round(out_alpha)));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(dst_tex);
    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let src_dims_u = textureDimensions(src_tex);
    let src_dims = vec2<i32>(src_dims_u);
    let max_coord = src_dims - vec2<i32>(1);
    let center = vec2<i32>(i32(gid.x), i32(gid.y));
    let source = textureLoad(src_tex, center, 0);
    var out_alpha = source.a;

    var out: vec3<f32>;
    switch (params.mode) {
        case 7u: {
            // Pixelate: unweighted mean RGB of the clipped block containing the
            // pixel, accumulated row-major exactly like `vpaint_core::pixelate`.
            let block = max(i32(params.block_size), 1);
            let origin = vec2<i32>((center.x / block) * block, (center.y / block) * block);
            var sum = vec3<f32>(0.0);
            var count = 0.0;
            for (var y: i32 = 0; y < block; y = y + 1) {
                let py = origin.y + y;
                if (py >= src_dims.y) {
                    break;
                }
                for (var x: i32 = 0; x < block; x = x + 1) {
                    let px = origin.x + x;
                    if (px >= src_dims.x) {
                        break;
                    }
                    sum = sum + load_rgb(vec2<i32>(px, py));
                    count = count + 1.0;
                }
            }
            out = sum / max(count, 1.0);
        }
        case 8u: {
            // EdgeDetect: Sobel magnitude using shared 8-neighbor loader.
            let edge = sobel_edge(center, max_coord, params.strength);
            out = vec3<f32>(edge, edge, edge);
        }
        case 11u: {
            // Sharpen: 3x3 kernel [0,-1,0; -1,5,-1; 0,-1,0] per RGB channel with
            // edge-repeat; `sharp` is clamped before blending with the original.
            let centre = source.rgb;
            let up = load_rgb(clamp(center + vec2<i32>(0, -1), vec2<i32>(0), max_coord));
            let down = load_rgb(clamp(center + vec2<i32>(0, 1), vec2<i32>(0), max_coord));
            let left = load_rgb(clamp(center + vec2<i32>(-1, 0), vec2<i32>(0), max_coord));
            let right = load_rgb(clamp(center + vec2<i32>(1, 0), vec2<i32>(0), max_coord));
            let amount = clamp(params.strength, 0.0, 2.0);
            let sharp = clamp(
                5.0 * centre - left - right - up - down,
                vec3<f32>(0.0),
                vec3<f32>(1.0),
            );
            out = clamp(centre + (sharp - centre) * amount, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        case 12u: {
            // Emboss: kernel [-2,-1,0; -1,1,1; 0,1,2] on the Rec.601 luma plane,
            // centred at 0.5, mixed towards grey by `amount`.
            let centre = source.rgb;
            let l00 = luma(load_rgb(clamp(center + vec2<i32>(-1, -1), vec2<i32>(0), max_coord)));
            let l01 = luma(load_rgb(clamp(center + vec2<i32>(0, -1), vec2<i32>(0), max_coord)));
            let l10 = luma(load_rgb(clamp(center + vec2<i32>(-1, 0), vec2<i32>(0), max_coord)));
            let l11 = luma(centre);
            let l12 = luma(load_rgb(clamp(center + vec2<i32>(1, 0), vec2<i32>(0), max_coord)));
            let l21 = luma(load_rgb(clamp(center + vec2<i32>(0, 1), vec2<i32>(0), max_coord)));
            let l22 = luma(load_rgb(clamp(center + vec2<i32>(1, 1), vec2<i32>(0), max_coord)));
            let convolution = -2.0 * l00 - l01 - l10 + l11 + l12 + l21 + 2.0 * l22;
            let grey = clamp(convolution + 0.5, 0.0, 1.0);
            let amount = clamp(params.strength, 0.0, 2.0);
            out = clamp(
                centre + (vec3<f32>(grey) - centre) * amount,
                vec3<f32>(0.0),
                vec3<f32>(1.0),
            );
        }
        case 15u: {
            // Oil paint (Kuwahara): four overlapping quadrants around the pixel.
            let r = max(i32(params.block_size), 1);
            let tl = quadrant_stats(center, -r, 0, -r, 0, max_coord);
            let tr = quadrant_stats(center, 0, r, -r, 0, max_coord);
            let bl = quadrant_stats(center, -r, 0, 0, r, max_coord);
            let br = quadrant_stats(center, 0, r, 0, r, max_coord);
            var best = tl;
            if (tr.variance < best.variance - OIL_PAINT_VARIANCE_EPSILON) {
                best = tr;
            }
            if (bl.variance < best.variance - OIL_PAINT_VARIANCE_EPSILON) {
                best = bl;
            }
            if (br.variance < best.variance - OIL_PAINT_VARIANCE_EPSILON) {
                best = br;
            }
            out = best.mean_rgb;
        }
        case 16u: {
            // Motion blur: mean RGB of the 2d+1 integer taps along the CPU-computed direction.
            let d = i32(params.block_size);
            let dir = params.direction;
            var sum = vec3<f32>(0.0);
            var count = 0.0;
            for (var t: i32 = -d; t <= d; t = t + 1) {
                let offset = vec2<i32>(
                    i32(round_half_away(f32(t) * dir.x)),
                    i32(round_half_away(f32(t) * dir.y)),
                );
                let p = clamp(center + offset, vec2<i32>(0), max_coord);
                sum = sum + load_rgb(p);
                count = count + 1.0;
            }
            out = sum / max(count, 1.0);
        }
        case 17u: {
            // Pencil sketch: Sobel edge magnitude inverted to white paper with dark edges.
            let edge = sobel_edge(center, max_coord, params.strength);
            let value = 1.0 - edge;
            out = vec3<f32>(value, value, value);
        }
        case 25u: {
            // Ink sketch: darken the source RGB channels by the Sobel edge amount.
            let edge = sobel_edge(center, max_coord, params.strength);
            let factor = 1.0 - edge;
            out = source.rgb * factor;
        }
        case 28u: {
            // Outline mask: maximum source alpha over the circle.
            let radius = i32(params.block_size);
            var dilated = 0.0;
            for (var dy = -radius; dy <= radius; dy = dy + 1) {
                let remaining = radius * radius - dy * dy;
                let limit = i32(sqrt(f32(remaining)));
                for (var dx = -limit; dx <= limit; dx = dx + 1) {
                    let p = clamp(center + vec2<i32>(dx, dy), vec2<i32>(0), max_coord);
                    dilated = max(dilated, textureLoad(src_tex, p, 0).a);
                }
            }
            out = vec3<f32>(dilated, dilated, dilated);
        }
        case 29u: {
            // 4-neighbour Laplacian sharpen: c' = clamp(c + amount*(4c-l-r-u-d)).
            let centre = source.rgb;
            let left = load_rgb(clamp(center - vec2<i32>(1, 0), vec2<i32>(0), max_coord));
            let right = load_rgb(clamp(center + vec2<i32>(1, 0), vec2<i32>(0), max_coord));
            let up = load_rgb(clamp(center - vec2<i32>(0, 1), vec2<i32>(0), max_coord));
            let down = load_rgb(clamp(center + vec2<i32>(0, 1), vec2<i32>(0), max_coord));
            let laplacian = 4.0 * centre - left - right - up - down;
            out = clamp(
                centre + params.strength * laplacian,
                vec3<f32>(0.0),
                vec3<f32>(1.0),
            );
        }
        case 30u: {
            // Directional emboss: luma difference along +-integer offset.
            let offset = vec2<i32>(i32(params.direction.x), i32(params.direction.y));
            let minus = luma255(load_rgb(clamp(center - offset, vec2<i32>(0), max_coord)));
            let plus = luma255(load_rgb(clamp(center + offset, vec2<i32>(0), max_coord)));
            let value = clamp(128.0 + (minus - plus) * params.strength, 0.0, 255.0);
            out = vec3<f32>(value / 255.0);
        }
        case 31u: {
            // Radial blur: 16 samples of the radius vector rotated by t*angle.
            let size = vec2<f32>(src_dims_u);
            let centre = (size - vec2<f32>(1.0)) / 2.0;
            let vector_x = f32(center.x) - centre.x;
            let vector_y = f32(center.y) - centre.y;
            var sum = vec4<f32>(0.0);
            for (var step: u32 = 0u; step < 16u; step = step + 1u) {
                let sine = rotation[step * 2u];
                let cosine = rotation[step * 2u + 1u];
                let sample = vec2<f32>(
                    centre.x + vector_x * cosine - vector_y * sine,
                    centre.y + vector_x * sine + vector_y * cosine,
                );
                sum = sum + nearest_sample(sample);
            }
            let mean = sum / 16.0;
            out = mean.rgb;
            out_alpha = mean.a;
        }
        case 32u: {
            // Zoom blur: 16 samples along centre + vector*factor.
            let size = vec2<f32>(src_dims_u);
            let centre = (size - vec2<f32>(1.0)) / 2.0;
            let vector_x = f32(center.x) - centre.x;
            let vector_y = f32(center.y) - centre.y;
            var sum = vec4<f32>(0.0);
            for (var step: u32 = 0u; step < 16u; step = step + 1u) {
                let factor = rotation[step];
                let sample = vec2<f32>(
                    centre.x + vector_x * factor,
                    centre.y + vector_y * factor,
                );
                sum = sum + nearest_sample(sample);
            }
            let mean = sum / 16.0;
            out = mean.rgb;
            out_alpha = mean.a;
        }
        case 33u: {
            // Bulge/pinch: inverse radial mapping with r_src = r^(1/(1+amount)).
            let size = vec2<f32>(src_dims_u);
            let centre = (size - vec2<f32>(1.0)) / 2.0;
            let half_diag = sqrt(centre.x * centre.x + centre.y * centre.y);
            if (half_diag <= 0.0) {
                out = source.rgb;
            } else {
                let vector_x = f32(center.x) - centre.x;
                let vector_y = f32(center.y) - centre.y;
                let distance = sqrt(vector_x * vector_x + vector_y * vector_y);
                let radius = distance / half_diag;
                var factor = 1.0;
                if (distance > 0.0) {
                    var source_radius = 0.0;
                    if (params.direction.x <= -1.0) {
                        source_radius = select(1.0, 0.0, distance < half_diag);
                    } else {
                        source_radius = pow(radius, params.strength);
                    }
                    factor = source_radius / radius;
                }
                let sampled = nearest_sample(vec2<f32>(
                    centre.x + vector_x * factor,
                    centre.y + vector_y * factor,
                ));
                out = sampled.rgb;
                out_alpha = sampled.a;
            }
        }
        case 34u: {
            // Twist: rotate each pixel by angle*(1 - r) at the same radius.
            let size = vec2<f32>(src_dims_u);
            let centre = (size - vec2<f32>(1.0)) / 2.0;
            let half_diag = sqrt(centre.x * centre.x + centre.y * centre.y);
            if (half_diag <= 0.0) {
                out = source.rgb;
            } else {
                let vector_x = f32(center.x) - centre.x;
                let vector_y = f32(center.y) - centre.y;
                let distance = sqrt(vector_x * vector_x + vector_y * vector_y);
                let radius = clamp(distance / half_diag, 0.0, 1.0);
                let delta = params.strength * (1.0 - radius);
                let sine = sin(delta);
                let cosine = cos(delta);
                let sampled = nearest_sample(vec2<f32>(
                    centre.x + vector_x * cosine - vector_y * sine,
                    centre.y + vector_x * sine + vector_y * cosine,
                ));
                out = sampled.rgb;
                out_alpha = sampled.a;
            }
        }
        case 37u: {
            // Surface blur: average the square (2r+1)^2 window over luma-similar neighbours.
            let radius = i32(params.block_size);
            let threshold = params.strength;
            let centre_luma = rotation[u32(center.y) * src_dims_u.x + u32(center.x)];
            var sum = vec3<f32>(0.0);
            var count = 0.0;
            for (var dy = -radius; dy <= radius; dy = dy + 1) {
                for (var dx = -radius; dx <= radius; dx = dx + 1) {
                    let p = clamp(center + vec2<i32>(dx, dy), vec2<i32>(0), max_coord);
                    let luma_index = u32(p.y) * src_dims_u.x + u32(p.x);
                    if (abs(rotation[luma_index] - centre_luma) > threshold) {
                        continue;
                    }
                    sum = sum + load_rgb(p);
                    count = count + 1.0;
                }
            }
            out = sum / max(count, 1.0);
        }
        case 50u: {
            // Reduce noise: luma-similarity weighted mean of the (2r+1)^2 window.
            let radius = i32(params.block_size);
            let strength = params.strength;
            let centre_luma = rotation[u32(center.y) * src_dims_u.x + u32(center.x)];
            var sum = vec3<f32>(0.0);
            var weight_sum = 0.0;
            for (var dy = -radius; dy <= radius; dy = dy + 1) {
                for (var dx = -radius; dx <= radius; dx = dx + 1) {
                    let p = clamp(center + vec2<i32>(dx, dy), vec2<i32>(0), max_coord);
                    let luma_index = u32(p.y) * src_dims_u.x + u32(p.x);
                    let difference = abs(rotation[luma_index] - centre_luma) / 255.0;
                    let weight = clamp(1.0 - strength * difference, 0.0, 1.0);
                    if (weight <= 0.0) {
                        continue;
                    }
                    sum = sum + load_rgb(p) * weight;
                    weight_sum = weight_sum + weight;
                }
            }
            out = sum / weight_sum;
        }
        case 39u: {
            // Fragment blur: original pixel plus `block_size` offset copies.
            let fragments = u32(params.block_size);
            let sample_count = f32(fragments) + 1.0;
            var sum = source;
            for (var fragment = 0u; fragment < fragments; fragment = fragment + 1u) {
                let offset = vec2<f32>(
                    rotation[fragment * 2u],
                    rotation[fragment * 2u + 1u],
                );
                sum = sum + nearest_sample(vec2<f32>(f32(center.x), f32(center.y)) + offset);
            }
            let mean = sum / sample_count;
            out = mean.rgb;
            out_alpha = mean.a;
        }
        case 40u: {
            // Tile: Pinta displacement.
            let scale = params._padding2.x;
            let sine_theta = params.direction.x;
            let cosine_theta = params.direction.y;
            let strength = params.strength;
            let xf = f32(center.x);
            let yf = f32(center.y);
            let offset_x = strength * sin((xf * cosine_theta + yf * sine_theta) * scale);
            let offset_y = strength * sin((-xf * sine_theta + yf * cosine_theta) * scale);
            let sampled = nearest_sample(vec2<f32>(xf + offset_x, yf + offset_y));
            out = sampled.rgb;
            out_alpha = sampled.a;
        }
        case 47u: {
            // Bevel: Sobel of the alpha silhouette (edge-repeat).
            let a_mm = load_alpha(clamp(center - vec2<i32>(1, 1), vec2<i32>(0), max_coord));
            let a_0m = load_alpha(clamp(center - vec2<i32>(0, 1), vec2<i32>(0), max_coord));
            let a_pm = load_alpha(clamp(center + vec2<i32>(1, -1), vec2<i32>(0), max_coord));
            let a_m0 = load_alpha(clamp(center - vec2<i32>(1, 0), vec2<i32>(0), max_coord));
            let a_p0 = load_alpha(clamp(center + vec2<i32>(1, 0), vec2<i32>(0), max_coord));
            let a_mp = load_alpha(clamp(center + vec2<i32>(-1, 1), vec2<i32>(0), max_coord));
            let a_0p = load_alpha(clamp(center + vec2<i32>(0, 1), vec2<i32>(0), max_coord));
            let a_pp = load_alpha(clamp(center + vec2<i32>(1, 1), vec2<i32>(0), max_coord));
            let gx = -a_mm + a_pm - 2.0 * a_m0 + 2.0 * a_p0 - a_mp + a_pp;
            let gy = -a_mm - 2.0 * a_0m - a_pm + a_mp + 2.0 * a_0p + a_pp;
            let lit = -(gx * params.direction.x + gy * params.direction.y) / 4.0;
            let delta = params.strength * lit * 255.0;
            out = source.rgb + vec3<f32>(delta / 255.0);
        }
        default: {
            out = source.rgb;
        }
    }

    let rgb = vec3<f32>(cpu_round(out.r), cpu_round(out.g), cpu_round(out.b));
    textureStore(dst_tex, center, vec4<f32>(rgb, cpu_round(out_alpha)));
}
