// Integer AI Denoise / AI Sharpen. Must match vpaint-core `ai_restore`.
// Anime4K-inspired, MIT idea, no weights. Copyright remains with the shader
// author of the idea (bloc97); this integer recipe is original to vpaint.

struct Params {
    width: u32,
    height: u32,
    mode: u32,
    gate: u32,
    amount_q: i32,
    radius: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;

fn luma(px: u32) -> i32 {
    let r = i32(px & 0xFFu);
    let g = i32((px >> 8u) & 0xFFu);
    let b = i32((px >> 16u) & 0xFFu);
    return (r * 77 + g * 150 + b * 29) >> 8;
}

fn sample_at(x: i32, y: i32) -> u32 {
    let cx = clamp(x, 0, i32(params.width) - 1);
    let cy = clamp(y, 0, i32(params.height) - 1);
    return src[u32(cy) * params.width + u32(cx)];
}

fn channel(px: u32, shift: u32) -> i32 {
    return i32((px >> shift) & 0xFFu);
}

fn median9(v: array<i32, 9>) -> i32 {
    var p0 = v[0]; var p1 = v[1]; var p2 = v[2];
    var p3 = v[3]; var p4 = v[4]; var p5 = v[5];
    var p6 = v[6]; var p7 = v[7]; var p8 = v[8];
    var t: i32;
    // Sort triples (0,1,2), (3,4,5), (6,7,8)
    t = p0; p0 = min(t, p1); p1 = max(t, p1);
    t = p3; p3 = min(t, p4); p4 = max(t, p4);
    t = p6; p6 = min(t, p7); p7 = max(t, p7);
    t = p1; p1 = min(t, p2); p2 = max(t, p2);
    t = p4; p4 = min(t, p5); p5 = max(t, p5);
    t = p7; p7 = min(t, p8); p8 = max(t, p8);
    t = p0; p0 = min(t, p1); p1 = max(t, p1);
    t = p3; p3 = min(t, p4); p4 = max(t, p4);
    t = p6; p6 = min(t, p7); p7 = max(t, p7);
    // p6 = max of triple minimums
    t = p0; p0 = min(t, p3); p3 = max(t, p3);
    t = p3; p3 = min(t, p6); p6 = max(t, p6);
    // p4 = median of triple medians
    t = p1; p1 = min(t, p4); p4 = max(t, p4);
    t = p4; p4 = min(t, p7); p7 = max(t, p7);
    t = p1; p1 = min(t, p4); p4 = max(t, p4);
    // p2 = min of triple maximums
    t = p5; p5 = min(t, p8); p8 = max(t, p8);
    t = p2; p2 = min(t, p5); p5 = max(t, p5);
    // p4 = median of (p2, p4, p6)
    t = p2; p2 = min(t, p4); p4 = max(t, p4);
    t = p4; p4 = min(t, p6); p6 = max(t, p6);
    t = p2; p2 = min(t, p4); p4 = max(t, p4);
    return p4;
}

fn pack(r: i32, g: i32, b: i32, a: u32) -> u32 {
    return (u32(clamp(r, 0, 255)) & 0xFFu)
        | ((u32(clamp(g, 0, 255)) & 0xFFu) << 8u)
        | ((u32(clamp(b, 0, 255)) & 0xFFu) << 16u)
        | (a << 24u);
}

var<workgroup> tile: array<u32, 324>; // 18 × 18 (16 × 16 + 1px halo)

@compute @workgroup_size(16, 16, 1)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(local_invocation_index) lidx: u32,
    @builtin(workgroup_id) wgid: vec3<u32>,
) {
    let base_x = i32(wgid.x) * 16 - 1;
    let base_y = i32(wgid.y) * 16 - 1;
    // Cooperatively load all 324 (18 × 18) pixels using 256 threads.
    var i = lidx;
    loop {
        if (i >= 324u) {
            break;
        }
        let tx = i32(i % 18u);
        let ty = i32(i / 18u);
        tile[i] = sample_at(base_x + tx, base_y + ty);
        i = i + 256u;
    }
    workgroupBarrier();

    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let lx = i32(lid.x) + 1;
    let ly = i32(lid.y) + 1;
    let center = tile[u32(ly * 18 + lx)];
    let alpha = center >> 24u;
    let src_r = channel(center, 0u);
    let src_g = channel(center, 8u);
    let src_b = channel(center, 16u);
    let amount = params.amount_q;
    if (params.mode == 0u) {
        var red: array<i32, 9>;
        var green: array<i32, 9>;
        var blue: array<i32, 9>;
        var index = 0;
        for (var dy = -1; dy <= 1; dy = dy + 1) {
            for (var dx = -1; dx <= 1; dx = dx + 1) {
                let px = tile[u32((ly + dy) * 18 + (lx + dx))];
                red[index] = channel(px, 0u);
                green[index] = channel(px, 8u);
                blue[index] = channel(px, 16u);
                index = index + 1;
            }
        }
        let med_r = median9(red);
        let med_g = median9(green);
        let med_b = median9(blue);
        dst[gid.y * params.width + gid.x] = pack(
            src_r + (med_r - src_r) * amount / 256,
            src_g + (med_g - src_g) * amount / 256,
            src_b + (med_b - src_b) * amount / 256,
            alpha,
        );
    } else {
        var acc_r = 0;
        var acc_g = 0;
        var acc_b = 0;
        for (var dy = -1; dy <= 1; dy = dy + 1) {
            for (var dx = -1; dx <= 1; dx = dx + 1) {
                let px = tile[u32((ly + dy) * 18 + (lx + dx))];
                acc_r = acc_r + channel(px, 0u);
                acc_g = acc_g + channel(px, 8u);
                acc_b = acc_b + channel(px, 16u);
            }
        }
        dst[gid.y * params.width + gid.x] = pack(
            src_r + amount * (src_r - acc_r / 9) / 256,
            src_g + amount * (src_g - acc_g / 9) / 256,
            src_b + amount * (src_b - acc_b / 9) / 256,
            alpha,
        );
    }
}
