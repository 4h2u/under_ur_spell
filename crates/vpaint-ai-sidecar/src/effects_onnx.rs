//! ONNX inference runners for additional sidecar AI effects.

use image::imageops::FilterType;
use image::{GrayImage, Rgba, RgbaImage};

use crate::ort_backend::{self, OwnedTensor, Session, TensorInfo};
use crate::{
    Job, SidecarError, bytemuck_f32, coverage_from_mask, image_ops, read_png, reject_remote,
};

pub(crate) fn parse_points(raw: &str) -> Result<Vec<(f32, f32, f32)>, SidecarError> {
    let mut points = Vec::new();
    for entry in raw.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let parts: Vec<&str> = entry.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return Err(SidecarError::Usage(format!(
                "invalid point '{entry}'; expected x,y,label"
            )));
        }
        let x: f32 = parts[0]
            .parse()
            .map_err(|_| SidecarError::Usage(format!("invalid point x '{}'", parts[0])))?;
        let y: f32 = parts[1]
            .parse()
            .map_err(|_| SidecarError::Usage(format!("invalid point y '{}'", parts[1])))?;
        let label: f32 = parts[2]
            .parse()
            .map_err(|_| SidecarError::Usage(format!("invalid point label '{}'", parts[2])))?;
        if !x.is_finite() || !y.is_finite() || !label.is_finite() {
            return Err(SidecarError::Usage(format!(
                "point '{entry}' contains a non-finite number"
            )));
        }
        points.push((x, y, label));
    }
    if points.is_empty() {
        return Err(SidecarError::Usage(
            "points must contain at least one x,y,label entry".into(),
        ));
    }
    Ok(points)
}

/// Applies variable-radius depth-of-field blur weighted by `(|depth - focus| * max_radius)`.
/// Uses an O(W*H) alpha-weighted summed-area table so large radii stay fast and avoid
/// dark bleeding from transparent pixels while preserving the original alpha channel.
pub(crate) fn apply_depth_bokeh(
    input: &RgbaImage,
    depth: &[f32],
    focus: f32,
    max_radius: f32,
) -> RgbaImage {
    let (w, h) = input.dimensions();
    if w == 0 || h == 0 || max_radius <= 0.01 {
        return input.clone();
    }
    let uw = w as usize;
    let uh = h as usize;
    let stride = uw + 1;
    let mut sat = vec![[0.0f64; 4]; stride * (uh + 1)];

    for y in 0..uh {
        let mut row_r = 0.0f64;
        let mut row_g = 0.0f64;
        let mut row_b = 0.0f64;
        let mut row_a = 0.0f64;
        let dst_row = (y + 1) * stride;
        let prev_row = y * stride;
        for x in 0..uw {
            let px = input.get_pixel(x as u32, y as u32).0;
            let a = f64::from(px[3]) / 255.0;
            row_r += f64::from(px[0]) * a;
            row_g += f64::from(px[1]) * a;
            row_b += f64::from(px[2]) * a;
            row_a += a;
            let p = sat[prev_row + x + 1];
            sat[dst_row + x + 1] = [p[0] + row_r, p[1] + row_g, p[2] + row_b, p[3] + row_a];
        }
    }

    let mut out = input.clone();
    for y in 0..uh {
        for x in 0..uw {
            let d = depth[y * uw + x].clamp(0.0, 1.0);
            let r = ((d - focus).abs() * max_radius).round().clamp(0.0, 64.0) as isize;
            if r <= 0 {
                continue;
            }
            let x0 = (x as isize - r).max(0) as usize;
            let y0 = (y as isize - r).max(0) as usize;
            let x1 = (x as isize + r).min(uw as isize - 1) as usize;
            let y1 = (y as isize + r).min(uh as isize - 1) as usize;

            let a_idx = y0 * stride + x0;
            let b_idx = y0 * stride + (x1 + 1);
            let c_idx = (y1 + 1) * stride + x0;
            let d_idx = (y1 + 1) * stride + (x1 + 1);

            let sa = sat[a_idx];
            let sb = sat[b_idx];
            let sc = sat[c_idx];
            let sd = sat[d_idx];

            let sum_a = sd[3] - sb[3] - sc[3] + sa[3];
            if sum_a > 1e-6 {
                let sum_r = sd[0] - sb[0] - sc[0] + sa[0];
                let sum_g = sd[1] - sb[1] - sc[1] + sa[1];
                let sum_b = sd[2] - sb[2] - sc[2] + sa[2];
                let dst = out.get_pixel_mut(x as u32, y as u32);
                dst.0[0] = (sum_r / sum_a).round().clamp(0.0, 255.0) as u8;
                dst.0[1] = (sum_g / sum_a).round().clamp(0.0, 255.0) as u8;
                dst.0[2] = (sum_b / sum_a).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn bytes_to_f32(bytes: &[u8]) -> Result<Vec<f32>, SidecarError> {
    if bytes.len() % 4 != 0 {
        return Err(SidecarError::Runtime(
            "float tensor byte length is not a multiple of 4".into(),
        ));
    }
    let mut out = vec![0f32; bytes.len() / 4];
    for (slot, chunk) in out.iter_mut().zip(bytes.chunks_exact(4)) {
        *slot = f32::from_le_bytes(chunk.try_into().expect("4 bytes"));
    }
    Ok(out)
}

fn image_to_nchw_f32(img: &RgbaImage, scale: f32, offset: f32) -> Vec<f32> {
    let (w, h) = img.dimensions();
    let plane = (w * h) as usize;
    let raw = img.as_raw();
    let mut out = vec![0f32; 3 * plane];
    for i in 0..plane {
        out[i] = f32::from(raw[i * 4]) * scale + offset;
        out[plane + i] = f32::from(raw[i * 4 + 1]) * scale + offset;
        out[2 * plane + i] = f32::from(raw[i * 4 + 2]) * scale + offset;
    }
    out
}

fn image_to_nchw_norm(img: &RgbaImage, mean: [f32; 3], std: [f32; 3], scale_255: bool) -> Vec<f32> {
    let (w, h) = img.dimensions();
    let plane = (w * h) as usize;
    let raw = img.as_raw();
    let div = if scale_255 { 1.0 } else { 255.0 };
    let mut out = vec![0f32; 3 * plane];
    for i in 0..plane {
        out[i] = (f32::from(raw[i * 4]) / div - mean[0]) / std[0];
        out[plane + i] = (f32::from(raw[i * 4 + 1]) / div - mean[1]) / std[1];
        out[2 * plane + i] = (f32::from(raw[i * 4 + 2]) / div - mean[2]) / std[2];
    }
    out
}

fn image_to_hwc_norm(img: &RgbaImage, mean: [f32; 3], std: [f32; 3]) -> Vec<f32> {
    let (w, h) = img.dimensions();
    let plane = (w * h) as usize;
    let raw = img.as_raw();
    let mut out = vec![0f32; 3 * plane];
    for i in 0..plane {
        out[i * 3] = (f32::from(raw[i * 4]) - mean[0]) / std[0];
        out[i * 3 + 1] = (f32::from(raw[i * 4 + 1]) - mean[1]) / std[1];
        out[i * 3 + 2] = (f32::from(raw[i * 4 + 2]) - mean[2]) / std[2];
    }
    out
}

fn image_to_nhwc_u8(img: &RgbaImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let plane = (w * h) as usize;
    let raw = img.as_raw();
    let mut out = vec![0u8; 3 * plane];
    for i in 0..plane {
        out[i * 3] = raw[i * 4];
        out[i * 3 + 1] = raw[i * 4 + 1];
        out[i * 3 + 2] = raw[i * 4 + 2];
    }
    out
}

fn edge_pad_image(img: &RgbaImage, target_w: u32, target_h: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut out = RgbaImage::new(target_w, target_h);
    for y in 0..target_h {
        let sy = y.min(h.saturating_sub(1));
        for x in 0..target_w {
            let sx = x.min(w.saturating_sub(1));
            out.put_pixel(x, y, *img.get_pixel(sx, sy));
        }
    }
    out
}

fn crop_and_pad(
    img: &RgbaImage,
    x0: u32,
    y0: u32,
    tile_w: u32,
    tile_h: u32,
    fill: Option<Rgba<u8>>,
) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut tile = RgbaImage::new(tile_w, tile_h);
    for ty in 0..tile_h {
        let sy = y0 + ty;
        for tx in 0..tile_w {
            let sx = x0 + tx;
            let px = if sx < w && sy < h {
                *img.get_pixel(sx, sy)
            } else if let Some(c) = fill {
                c
            } else {
                *img.get_pixel(sx.min(w - 1), sy.min(h - 1))
            };
            tile.put_pixel(tx, ty, px);
        }
    }
    tile
}

fn tile_starts(full: u32, tile: u32, overlap: u32) -> Vec<u32> {
    if full <= tile {
        return vec![0];
    }
    let step = tile.saturating_sub(overlap).max(1);
    let mut starts = Vec::new();
    let mut pos = 0u32;
    while pos + tile < full {
        starts.push(pos);
        pos += step;
    }
    let last = full - tile;
    if starts.last().copied() != Some(last) {
        starts.push(last);
    }
    starts
}

fn feather_weight(
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    overlap: u32,
    blend_left: bool,
    blend_top: bool,
    blend_right: bool,
    blend_bottom: bool,
) -> f32 {
    if overlap == 0 {
        return 1.0;
    }
    let ov = overlap as f32;
    let mut wx = 1.0f32;
    let mut wy = 1.0f32;
    if blend_left && x < overlap {
        wx = wx.min((x as f32 + 0.5) / ov);
    }
    if blend_right && x + overlap >= w {
        wx = wx.min(((w - 1 - x) as f32 + 0.5) / ov);
    }
    if blend_top && y < overlap {
        wy = wy.min((y as f32 + 0.5) / ov);
    }
    if blend_bottom && y + overlap >= h {
        wy = wy.min(((h - 1 - y) as f32 + 0.5) / ov);
    }
    (wx * wy).max(1e-4)
}

fn first_input_output<'a>(
    info: &'a [TensorInfo],
    effect_label: &str,
) -> Result<(&'a TensorInfo, &'a TensorInfo), SidecarError> {
    let input = info
        .iter()
        .find(|t| t.role == "input")
        .ok_or_else(|| SidecarError::Model(format!("{effect_label} model has no input tensor")))?;
    let output = info
        .iter()
        .find(|t| t.role == "output")
        .ok_or_else(|| SidecarError::Model(format!("{effect_label} model has no output tensor")))?;
    Ok((input, output))
}

fn tensor_output_scale(tensor: &OwnedTensor) -> f32 {
    // Auto-detect whether float values live in [0, 1] or [0, 255].
    let max_val = tensor
        .bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes(c.try_into().expect("4 bytes")))
        .fold(0.0f32, f32::max);
    if max_val > 2.0 { 1.0 } else { 255.0 }
}

fn bilinear_resize_f32(src: &[f32], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<f32> {
    if src_w == dst_w && src_h == dst_h {
        return src[..(dst_w * dst_h) as usize].to_vec();
    }
    let mut out = vec![0.0f32; (dst_w * dst_h) as usize];
    let sw = src_w as f32;
    let sh = src_h as f32;
    let dw = dst_w as f32;
    let dh = dst_h as f32;
    for y in 0..dst_h {
        let fy = ((y as f32 + 0.5) * sh / dh - 0.5).clamp(0.0, (sh - 1.0).max(0.0));
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let ty = fy - y0 as f32;
        for x in 0..dst_w {
            let fx = ((x as f32 + 0.5) * sw / dw - 0.5).clamp(0.0, (sw - 1.0).max(0.0));
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let tx = fx - x0 as f32;
            let v00 = src[(y0 * src_w + x0) as usize];
            let v10 = src[(y0 * src_w + x1) as usize];
            let v01 = src[(y1 * src_w + x0) as usize];
            let v11 = src[(y1 * src_w + x1) as usize];
            let top = v00 * (1.0 - tx) + v10 * tx;
            let bot = v01 * (1.0 - tx) + v11 * tx;
            out[(y * dst_w + x) as usize] = top * (1.0 - ty) + bot * ty;
        }
    }
    out
}

/// LaMa ONNX inpainting (float32 NCHW `[0, 1]` image, float32 NCHW mask where 1.0 = hole).
pub(crate) fn run_lama(
    session: &Session,
    described: &str,
    input: &RgbaImage,
    mask: &RgbaImage,
    job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let image_in = info
        .iter()
        .find(|t| t.role == "input" && t.name == "image")
        .ok_or_else(|| SidecarError::Model("LaMa model has no input named image".into()))?;
    let mask_in = info
        .iter()
        .find(|t| t.role == "input" && t.name == "mask")
        .ok_or_else(|| SidecarError::Model("LaMa model has no input named mask".into()))?;
    if image_in.dtype != 1 || mask_in.dtype != 1 {
        return Err(SidecarError::Model(
            "LaMa model expects float32 image and mask inputs".into(),
        ));
    }
    let output_name = info
        .iter()
        .find(|t| t.role == "output" && t.name == "output")
        .or_else(|| info.iter().find(|t| t.role == "output"))
        .map(|t| t.name.clone())
        .ok_or_else(|| SidecarError::Model("LaMa model has no output tensor".into()))?;

    let (width, height) = input.dimensions();
    let coverage = coverage_from_mask(mask, job.polarity, job.channel);
    if coverage.iter().all(|&v| v == 0) {
        return Ok(input.clone());
    }

    const EDGE: u32 = 512;
    let plane = (EDGE * EDGE) as usize;
    let img_512 = if (width, height) == (EDGE, EDGE) {
        input.clone()
    } else {
        image::imageops::resize(input, EDGE, EDGE, FilterType::Triangle)
    };
    let image_tensor = image_to_nchw_f32(&img_512, 1.0 / 255.0, 0.0);

    let mask_512: Vec<f32> = if (width, height) == (EDGE, EDGE) {
        coverage
            .iter()
            .map(|&v| if v > 0 { 1.0 } else { 0.0 })
            .collect()
    } else {
        let mut gray = GrayImage::new(width, height);
        for (p, &v) in gray.pixels_mut().zip(coverage.iter()) {
            p.0[0] = v;
        }
        let resized = image::imageops::resize(&gray, EDGE, EDGE, FilterType::Nearest);
        resized
            .as_raw()
            .iter()
            .map(|&v| if v > 0 { 1.0 } else { 0.0 })
            .collect()
    };

    let shape_img = [1i64, 3, i64::from(EDGE), i64::from(EDGE)];
    let shape_mask = [1i64, 1, i64::from(EDGE), i64::from(EDGE)];
    let outputs = session.run(
        &[
            ort_backend::Input {
                name: &image_in.name,
                dtype: 1,
                shape: &shape_img,
                bytes: bytemuck_f32(&image_tensor),
            },
            ort_backend::Input {
                name: &mask_in.name,
                dtype: 1,
                shape: &shape_mask,
                bytes: bytemuck_f32(&mask_512),
            },
        ],
        &[&output_name],
    )?;
    let result = outputs
        .first()
        .ok_or_else(|| SidecarError::Runtime("LaMa returned no output tensor".into()))?;
    if result.dtype != 1 {
        return Err(SidecarError::Runtime(
            "LaMa output tensor must be float32".into(),
        ));
    }
    let scale = tensor_output_scale(result);
    let pred = bytes_to_f32(&result.bytes)?;
    if pred.len() < 3 * plane {
        return Err(SidecarError::Runtime(
            "LaMa output tensor is smaller than 3x512x512".into(),
        ));
    }

    let mut pred_512 = RgbaImage::new(EDGE, EDGE);
    for (i, px) in pred_512.pixels_mut().enumerate() {
        px.0 = [
            (pred[i] * scale).round().clamp(0.0, 255.0) as u8,
            (pred[plane + i] * scale).round().clamp(0.0, 255.0) as u8,
            (pred[2 * plane + i] * scale).round().clamp(0.0, 255.0) as u8,
            255,
        ];
    }
    let pred_full = if (width, height) == (EDGE, EDGE) {
        pred_512
    } else {
        image::imageops::resize(&pred_512, width, height, FilterType::Triangle)
    };

    let mut out = input.clone();
    for (i, (dst, src)) in out.pixels_mut().zip(pred_full.pixels()).enumerate() {
        if coverage[i] > 0 {
            let t = f32::from(coverage[i]) / 255.0;
            let inv = 1.0 - t;
            dst.0[0] = (f32::from(dst.0[0]) * inv + f32::from(src.0[0]) * t)
                .round()
                .clamp(0.0, 255.0) as u8;
            dst.0[1] = (f32::from(dst.0[1]) * inv + f32::from(src.0[1]) * t)
                .round()
                .clamp(0.0, 255.0) as u8;
            dst.0[2] = (f32::from(dst.0[2]) * inv + f32::from(src.0[2]) * t)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    Ok(out)
}

/// Real-ESRGAN tiled super-resolution (tile=256, overlap=16, feathered linear blend).
pub(crate) fn run_upscale(
    session: &Session,
    described: &str,
    input: &RgbaImage,
    job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let (in_info, out_info) = first_input_output(&info, "upscale")?;
    if in_info.dtype != 1 {
        return Err(SidecarError::Model(
            "upscale model input must be float32".into(),
        ));
    }

    let (width, height) = input.dimensions();
    let tile_h = in_info
        .dims
        .get(2)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(256) as u32;
    let tile_w = in_info
        .dims
        .get(3)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(256) as u32;
    let overlap = 16u32.min(tile_w / 4).min(tile_h / 4);
    let xs = tile_starts(width, tile_w, overlap);
    let ys = tile_starts(height, tile_h, overlap);

    let mut scale: Option<u32> = None;
    let mut out_w_full = 0u32;
    let mut out_h_full = 0u32;
    let mut acc: Vec<f32> = Vec::new();
    let mut weights: Vec<f32> = Vec::new();

    for (yi, &y0) in ys.iter().enumerate() {
        for (xi, &x0) in xs.iter().enumerate() {
            let tile = crop_and_pad(input, x0, y0, tile_w, tile_h, None);
            let tensor = image_to_nchw_f32(&tile, 1.0 / 255.0, 0.0);
            let shape = [1i64, 3, i64::from(tile_h), i64::from(tile_w)];
            let outputs = session.run(
                &[ort_backend::Input {
                    name: &in_info.name,
                    dtype: 1,
                    shape: &shape,
                    bytes: bytemuck_f32(&tensor),
                }],
                &[&out_info.name],
            )?;
            let result = outputs
                .first()
                .ok_or_else(|| SidecarError::Runtime("upscale returned no output tensor".into()))?;
            if result.dtype != 1 {
                return Err(SidecarError::Runtime(
                    "upscale output tensor must be float32".into(),
                ));
            }
            let out_h = result.shape.get(2).copied().unwrap_or(0);
            let out_w = result.shape.get(3).copied().unwrap_or(0);

            let s = match scale {
                Some(s) => s,
                None => {
                    let detected = if out_h > 0
                        && out_w > 0
                        && (out_h as u32) % tile_h == 0
                        && (out_w as u32) % tile_w == 0
                        && (out_h as u32) / tile_h == (out_w as u32) / tile_w
                    {
                        (out_h as u32) / tile_h
                    } else {
                        job.scale.ok_or_else(|| {
                            SidecarError::Runtime(format!(
                                "could not determine upscale factor from output {out_w}x{out_h} for tile {tile_w}x{tile_h}"
                            ))
                        })?
                    };
                    if detected != 2 && detected != 4 {
                        return Err(SidecarError::Model(format!(
                            "upscale model scale factor {detected}x is unsupported (expected 2x or 4x)"
                        )));
                    }
                    let ow = width
                        .checked_mul(detected)
                        .ok_or_else(|| SidecarError::Usage("upscaled width overflows".into()))?;
                    let oh = height
                        .checked_mul(detected)
                        .ok_or_else(|| SidecarError::Usage("upscaled height overflows".into()))?;
                    image_ops::check_dimensions(ow, oh)?;
                    out_w_full = ow;
                    out_h_full = oh;
                    acc = vec![0.0f32; (ow as usize) * (oh as usize) * 3];
                    weights = vec![0.0f32; (ow as usize) * (oh as usize)];
                    scale = Some(detected);
                    detected
                }
            };

            let tile_out_w = tile_w * s;
            let tile_out_h = tile_h * s;
            let out_plane = (tile_out_w * tile_out_h) as usize;
            let pred = bytes_to_f32(&result.bytes)?;
            if pred.len() < 3 * out_plane {
                return Err(SidecarError::Runtime(
                    "upscale tile output is smaller than expected".into(),
                ));
            }
            let valid_w = (width - x0).min(tile_w) * s;
            let valid_h = (height - y0).min(tile_h) * s;
            let ov_out = overlap * s;
            let blend_left = xi > 0;
            let blend_right = xi + 1 < xs.len();
            let blend_top = yi > 0;
            let blend_bottom = yi + 1 < ys.len();
            let ox0 = x0 * s;
            let oy0 = y0 * s;
            let rgb_scale = if tensor_output_scale(result) > 10.0 {
                1.0
            } else {
                1.0 / 255.0
            };

            for ty in 0..valid_h {
                for tx in 0..valid_w {
                    let wt = feather_weight(
                        tx,
                        ty,
                        valid_w,
                        valid_h,
                        ov_out,
                        blend_left,
                        blend_top,
                        blend_right,
                        blend_bottom,
                    );
                    let src_idx = (ty * tile_out_w + tx) as usize;
                    let dst_idx = ((oy0 + ty) * out_w_full + (ox0 + tx)) as usize;
                    acc[dst_idx * 3] += pred[src_idx] * rgb_scale * wt;
                    acc[dst_idx * 3 + 1] += pred[out_plane + src_idx] * rgb_scale * wt;
                    acc[dst_idx * 3 + 2] += pred[2 * out_plane + src_idx] * rgb_scale * wt;
                    weights[dst_idx] += wt;
                }
            }
        }
    }

    let mut alpha_src = GrayImage::new(width, height);
    for (p, src) in alpha_src.pixels_mut().zip(input.pixels()) {
        p.0[0] = src.0[3];
    }
    let alpha_up =
        image::imageops::resize(&alpha_src, out_w_full, out_h_full, FilterType::Triangle);

    let mut out = RgbaImage::new(out_w_full, out_h_full);
    for (i, (px, a)) in out.pixels_mut().zip(alpha_up.pixels()).enumerate() {
        let wt = weights[i].max(1e-6);
        px.0 = [
            ((acc[i * 3] / wt).clamp(0.0, 1.0) * 255.0).round() as u8,
            ((acc[i * 3 + 1] / wt).clamp(0.0, 1.0) * 255.0).round() as u8,
            ((acc[i * 3 + 2] / wt).clamp(0.0, 1.0) * 255.0).round() as u8,
            a.0[0],
        ];
    }
    Ok(out)
}

/// Captured float32 output tensor from a SAM / SAM 2.1 image encoder.
pub(crate) struct EncodedTensor {
    pub name: String,
    pub shape: Vec<i64>,
    pub bytes: Vec<u8>,
}

/// MobileSAM / SAM 2.1 two-stage ONNX segmentation (encoder + decoder with point/box prompts).
pub(crate) struct EncodedSegmentImage {
    pub width: u32,
    pub height: u32,
    pub scaled_w: u32,
    pub scaled_h: u32,
    pub tensors: Vec<EncodedTensor>,
}

pub(crate) struct DecodedSegmentResult {
    pub mask: RgbaImage,
    pub mask_count: usize,
    pub selected_index: usize,
    pub ious: Vec<f32>,
    pub low_res_mask: Option<Vec<f32>>,
}

pub(crate) fn encode_segment_image(
    session: &Session,
    described: &str,
    input: &RgbaImage,
) -> Result<EncodedSegmentImage, SidecarError> {
    let enc_info = ort_backend::parse_describe(described)?;
    let (enc_in, _) = first_input_output(&enc_info, "segment encoder")?;
    if enc_in.dtype != 1 {
        return Err(SidecarError::Model(
            "segment encoder input must be float32".into(),
        ));
    }
    let out_names: Vec<&str> = enc_info
        .iter()
        .filter(|t| t.role == "output")
        .map(|t| t.name.as_str())
        .collect();
    if out_names.is_empty() {
        return Err(SidecarError::Model(
            "segment encoder has no output tensors".into(),
        ));
    }

    let (width, height) = input.dimensions();
    let is_sam2_pyramid = out_names.len() >= 3
        || out_names
            .iter()
            .any(|n| n.to_ascii_lowercase().contains("high_res_feats"));
    let (scaled_w, scaled_h, padded) = if is_sam2_pyramid {
        let resized = image::imageops::resize(input, 1024, 1024, FilterType::Triangle);
        (1024u32, 1024u32, resized)
    } else {
        let max_side = width.max(height).max(1) as f32;
        let scale = 1024.0 / max_side;
        let sw = ((width as f32 * scale).round() as u32).clamp(1, 1024);
        let sh = ((height as f32 * scale).round() as u32).clamp(1, 1024);
        let resized = image::imageops::resize(input, sw, sh, FilterType::Triangle);
        let padded = crop_and_pad(&resized, 0, 0, 1024, 1024, Some(Rgba([0, 0, 0, 255])));
        (sw, sh, padded)
    };

    let mean = [123.675f32, 116.28, 103.53];
    let std = [58.395f32, 57.12, 57.375];
    let is_hwc = enc_in.dims.len() == 3 && enc_in.dims.last().copied() == Some(3);
    let (enc_tensor, enc_shape): (Vec<f32>, Vec<i64>) = if is_hwc {
        (image_to_hwc_norm(&padded, mean, std), vec![1024, 1024, 3])
    } else {
        (
            image_to_nchw_norm(&padded, mean, std, true),
            vec![1, 3, 1024, 1024],
        )
    };

    let enc_outputs = session.run(
        &[ort_backend::Input {
            name: &enc_in.name,
            dtype: 1,
            shape: &enc_shape,
            bytes: bytemuck_f32(&enc_tensor),
        }],
        &out_names,
    )?;
    if enc_outputs.is_empty() {
        return Err(SidecarError::Runtime(
            "segment encoder returned no embeddings".into(),
        ));
    }
    let mut tensors = Vec::with_capacity(enc_outputs.len());
    for (name, out) in out_names.iter().zip(enc_outputs.into_iter()) {
        if out.dtype != 1 {
            return Err(SidecarError::Runtime(format!(
                "segment encoder output '{name}' must be float32"
            )));
        }
        tensors.push(EncodedTensor {
            name: (*name).to_owned(),
            shape: out.shape,
            bytes: out.bytes,
        });
    }

    Ok(EncodedSegmentImage {
        width,
        height,
        scaled_w,
        scaled_h,
        tensors,
    })
}

fn find_encoded_tensor<'a>(
    encoded: &'a EncodedSegmentImage,
    input_name_lower: &str,
) -> Option<&'a EncodedTensor> {
    if let Some(t) = encoded
        .tensors
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(input_name_lower))
    {
        return Some(t);
    }
    if input_name_lower == "image_embeddings" || input_name_lower == "image_embed" {
        return encoded
            .tensors
            .iter()
            .find(|t| {
                let n = t.name.to_ascii_lowercase();
                n.contains("embed") || t.shape.as_slice() == [1, 256, 64, 64]
            })
            .or_else(|| encoded.tensors.first());
    }
    if input_name_lower.contains("high_res_feats_0") {
        return encoded
            .tensors
            .iter()
            .find(|t| t.shape.as_slice() == [1, 32, 256, 256])
            .or_else(|| encoded.tensors.get(1));
    }
    if input_name_lower.contains("high_res_feats_1") {
        return encoded
            .tensors
            .iter()
            .find(|t| t.shape.as_slice() == [1, 64, 128, 128])
            .or_else(|| encoded.tensors.get(2));
    }
    None
}

fn select_mask_candidate_index(
    logits: &[f32],
    plane: usize,
    n_masks: usize,
    ious: &[f32],
    mask_index: Option<usize>,
    granularity: crate::MaskGranularity,
) -> usize {
    if n_masks <= 1 {
        return 0;
    }
    if let Some(idx) = mask_index {
        return idx % n_masks;
    }
    if granularity == crate::MaskGranularity::Auto {
        return ious
            .iter()
            .take(n_masks)
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(idx, _)| idx)
            .unwrap_or(0);
    }
    let mut ranked: Vec<(usize, usize, f32)> = (0..n_masks)
        .map(|idx| {
            let off = (idx * plane).min(logits.len() - plane);
            let fg_count = logits[off..off + plane]
                .iter()
                .filter(|&&v| v > 0.0)
                .count();
            let iou = ious.get(idx).copied().unwrap_or(1.0);
            (idx, fg_count, iou)
        })
        .collect();
    let valid: Vec<(usize, usize, f32)> = ranked
        .iter()
        .copied()
        .filter(|&(_, fg, iou)| fg > 0 && iou >= 0.45)
        .collect();
    if !valid.is_empty() {
        ranked = valid;
    }
    ranked.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| b.2.total_cmp(&a.2)));
    match granularity {
        crate::MaskGranularity::Small => ranked.first().map(|e| e.0).unwrap_or(0),
        crate::MaskGranularity::Medium => ranked[ranked.len() / 2].0,
        crate::MaskGranularity::Large => ranked.last().map(|e| e.0).unwrap_or(0),
        crate::MaskGranularity::Auto => 0,
    }
}

pub(crate) fn decode_segment_masks(
    decoder: &Session,
    dec_desc: &str,
    encoded: &EncodedSegmentImage,
    points: &[(f32, f32, f32)],
    mask_index: Option<usize>,
    granularity: crate::MaskGranularity,
    prev_low_res: Option<&[f32]>,
) -> Result<DecodedSegmentResult, SidecarError> {
    if points.is_empty() {
        return Err(SidecarError::Usage(
            "segment requires at least one prompt point".into(),
        ));
    }
    let dec_info = ort_backend::parse_describe(dec_desc)?;
    let (width, height) = (encoded.width, encoded.height);
    let (scaled_w, scaled_h) = (encoded.scaled_w, encoded.scaled_h);
    let sx = scaled_w as f32 / width as f32;
    let sy = scaled_h as f32 / height as f32;
    let n_pts = points.len();
    let mut point_coords = Vec::with_capacity(n_pts * 2);
    let mut point_labels = Vec::with_capacity(n_pts);
    for &(x, y, label) in points {
        point_coords.push((x * sx).clamp(0.0, 1024.0));
        point_coords.push((y * sy).clamp(0.0, 1024.0));
        point_labels.push(label);
    }
    let point_labels_i32: Vec<i32> = point_labels
        .iter()
        .map(|&value| value.round() as i32)
        .collect();
    let zero_mask: Vec<f32>;
    let (mask_input, has_mask_val): (&[f32], f32) = match prev_low_res {
        Some(m) if m.len() == 256 * 256 => (m, 1.0),
        _ => {
            zero_mask = vec![0.0f32; 256 * 256];
            (&zero_mask, 0.0)
        }
    };
    let has_mask_input = [has_mask_val];
    let orig_im_size = [height as f32, width as f32];
    let orig_im_size_i32 = [height as i32, width as i32];

    let coords_shape = [1i64, n_pts as i64, 2];
    let labels_shape = [1i64, n_pts as i64];
    let mask_in_shape = [1i64, 1, 256, 256];
    let has_mask_shape = [1i64];
    let orig_size_shape = [2i64];

    let mut dec_inputs: Vec<ort_backend::Input<'_>> = Vec::new();
    for item in dec_info.iter().filter(|t| t.role == "input") {
        let lower = item.name.to_ascii_lowercase();
        if let Some(enc_tensor) = find_encoded_tensor(encoded, &lower) {
            dec_inputs.push(ort_backend::Input {
                name: &item.name,
                dtype: 1,
                shape: &enc_tensor.shape,
                bytes: &enc_tensor.bytes,
            });
        } else if lower == "point_coords" {
            dec_inputs.push(ort_backend::Input {
                name: &item.name,
                dtype: 1,
                shape: &coords_shape,
                bytes: bytemuck_f32(&point_coords),
            });
        } else if lower == "point_labels" {
            if item.dtype == 6 {
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        point_labels_i32.as_ptr() as *const u8,
                        std::mem::size_of_val(point_labels_i32.as_slice()),
                    )
                };
                dec_inputs.push(ort_backend::Input {
                    name: &item.name,
                    dtype: 6,
                    shape: &labels_shape,
                    bytes,
                });
            } else {
                dec_inputs.push(ort_backend::Input {
                    name: &item.name,
                    dtype: 1,
                    shape: &labels_shape,
                    bytes: bytemuck_f32(&point_labels),
                });
            }
        } else if lower == "mask_input" {
            dec_inputs.push(ort_backend::Input {
                name: &item.name,
                dtype: 1,
                shape: &mask_in_shape,
                bytes: bytemuck_f32(mask_input),
            });
        } else if lower == "has_mask_input" {
            dec_inputs.push(ort_backend::Input {
                name: &item.name,
                dtype: 1,
                shape: &has_mask_shape,
                bytes: bytemuck_f32(&has_mask_input),
            });
        } else if lower == "orig_im_size" {
            if item.dtype == 6 {
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        orig_im_size_i32.as_ptr() as *const u8,
                        std::mem::size_of_val(&orig_im_size_i32),
                    )
                };
                dec_inputs.push(ort_backend::Input {
                    name: &item.name,
                    dtype: 6,
                    shape: &orig_size_shape,
                    bytes,
                });
            } else {
                dec_inputs.push(ort_backend::Input {
                    name: &item.name,
                    dtype: 1,
                    shape: &orig_size_shape,
                    bytes: bytemuck_f32(&orig_im_size),
                });
            }
        }
    }
    if dec_inputs.is_empty() {
        return Err(SidecarError::Model(
            "segment decoder has no recognized SAM / SAM 2.1 inputs".into(),
        ));
    }

    let masks_out_name = dec_info
        .iter()
        .find(|t| t.role == "output" && t.name.eq_ignore_ascii_case("masks"))
        .or_else(|| dec_info.iter().find(|t| t.role == "output"))
        .map(|t| t.name.as_str())
        .ok_or_else(|| SidecarError::Model("segment decoder has no output tensor".into()))?;
    let iou_out_name = dec_info
        .iter()
        .find(|t| t.role == "output" && t.name.to_ascii_lowercase().contains("iou"))
        .map(|t| t.name.as_str());
    let low_res_out_name = dec_info
        .iter()
        .find(|t| t.role == "output" && t.name.to_ascii_lowercase().contains("low_res"))
        .map(|t| t.name.as_str());

    let mut out_names = vec![masks_out_name];
    let iou_slot = iou_out_name.map(|name| {
        let idx = out_names.len();
        out_names.push(name);
        idx
    });
    let low_res_slot = low_res_out_name.map(|name| {
        let idx = out_names.len();
        out_names.push(name);
        idx
    });

    let dec_outputs = decoder.run(&dec_inputs, &out_names)?;
    let masks_tensor = dec_outputs
        .first()
        .ok_or_else(|| SidecarError::Runtime("segment decoder returned no masks tensor".into()))?;
    if masks_tensor.dtype != 1 {
        return Err(SidecarError::Runtime(
            "segment decoder mask output must be float32".into(),
        ));
    }
    let logits = bytes_to_f32(&masks_tensor.bytes)?;
    let rank = masks_tensor.shape.len();
    if rank < 2 {
        return Err(SidecarError::Runtime(
            "segment decoder mask output rank is less than 2".into(),
        ));
    }
    let mh = masks_tensor.shape[rank - 2] as u32;
    let mw = masks_tensor.shape[rank - 1] as u32;
    let n_masks = if rank >= 3 {
        masks_tensor.shape[rank - 3].max(1) as usize
    } else {
        1
    };
    let plane = (mw as usize) * (mh as usize);
    if plane == 0 || logits.len() < plane {
        return Err(SidecarError::Runtime(
            "segment decoder returned an empty mask".into(),
        ));
    }

    let ious: Vec<f32> = iou_slot
        .and_then(|slot| dec_outputs.get(slot))
        .and_then(|t| bytes_to_f32(&t.bytes).ok())
        .map(|vals| vals.into_iter().take(n_masks).collect())
        .unwrap_or_else(|| vec![1.0; n_masks]);

    let selected_index =
        select_mask_candidate_index(&logits, plane, n_masks, &ious, mask_index, granularity);
    let offset = (selected_index * plane).min(logits.len() - plane);
    let selected = &logits[offset..offset + plane];

    let low_res_mask = low_res_slot
        .and_then(|slot| dec_outputs.get(slot))
        .and_then(|t| bytes_to_f32(&t.bytes).ok())
        .and_then(|vals| {
            let lr_plane = 256usize * 256usize;
            if vals.len() >= lr_plane {
                let lr_offset = (selected_index * lr_plane).min(vals.len() - lr_plane);
                Some(vals[lr_offset..lr_offset + lr_plane].to_vec())
            } else {
                None
            }
        })
        .or_else(|| {
            if mw == 256 && mh == 256 && selected.len() == 256 * 256 {
                Some(selected.to_vec())
            } else {
                None
            }
        });

    let mask_full = if mw == width && mh == height {
        selected.to_vec()
    } else if ((mw == 256 && mh == 256) || (mw == 1024 && mh == 1024))
        && (scaled_w != 1024 || scaled_h != 1024)
    {
        let valid_w = ((scaled_w as f32 / 1024.0) * mw as f32)
            .round()
            .clamp(1.0, mw as f32) as u32;
        let valid_h = ((scaled_h as f32 / 1024.0) * mh as f32)
            .round()
            .clamp(1.0, mh as f32) as u32;
        let mut cropped = Vec::with_capacity((valid_w * valid_h) as usize);
        for y in 0..valid_h {
            let start = (y * mw) as usize;
            cropped.extend_from_slice(&selected[start..start + valid_w as usize]);
        }
        bilinear_resize_f32(&cropped, valid_w, valid_h, width, height)
    } else {
        bilinear_resize_f32(selected, mw, mh, width, height)
    };

    let mut out = RgbaImage::new(width, height);
    for (px, &logit) in out.pixels_mut().zip(mask_full.iter()) {
        let prob = 1.0 / (1.0 + (-logit).exp());
        let m = (prob * 255.0).round().clamp(0.0, 255.0) as u8;
        px.0 = [m, m, m, m];
    }
    Ok(DecodedSegmentResult {
        mask: out,
        mask_count: n_masks,
        selected_index,
        ious,
        low_res_mask,
    })
}

pub(crate) fn run_segment(
    session: &Session,
    described: &str,
    input: &RgbaImage,
    job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let decoder_path = job
        .decoder
        .as_deref()
        .ok_or_else(|| SidecarError::Usage("segment requires --decoder".into()))?;
    reject_remote(decoder_path)?;
    let points_raw = job
        .points
        .as_deref()
        .ok_or_else(|| SidecarError::Usage("segment requires --points".into()))?;
    let points = parse_points(points_raw)?;
    let encoded = encode_segment_image(session, described, input)?;
    let prefer_gpu = cfg!(target_os = "windows") && job.device != crate::DevicePreference::Cpu;
    let decoder = Session::open_with_device(decoder_path, job.threads, prefer_gpu)?;
    let dec_desc = decoder.describe()?;
    let decoded = decode_segment_masks(
        &decoder,
        &dec_desc,
        &encoded,
        &points,
        job.mask_index,
        job.granularity,
        None,
    )?;
    Ok(decoded.mask)
}

/// Tiled 512x512 line art extraction with 128px feathered overlap (white padding).
/// Supports uint8 NHWC (`dtype == 2`) and float32 NCHW (`dtype == 1`) input tensors.
pub(crate) fn run_lineart(
    session: &Session,
    described: &str,
    input: &RgbaImage,
    _job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let (in_info, out_info) = first_input_output(&info, "lineart")?;
    if in_info.dtype != 1 && in_info.dtype != 2 {
        return Err(SidecarError::Model(
            "lineart model input must be float32 or uint8".into(),
        ));
    }

    const TILE: u32 = 512;
    const OVERLAP: u32 = 128;
    let (width, height) = input.dimensions();
    let xs = tile_starts(width, TILE, OVERLAP);
    let ys = tile_starts(height, TILE, OVERLAP);
    let mut acc = vec![0.0f32; (width as usize) * (height as usize)];
    let mut weights = vec![0.0f32; (width as usize) * (height as usize)];
    let white = Rgba([255, 255, 255, 255]);

    for (yi, &y0) in ys.iter().enumerate() {
        for (xi, &x0) in xs.iter().enumerate() {
            let tile = crop_and_pad(input, x0, y0, TILE, TILE, Some(white));
            let outputs = if in_info.dtype == 2 {
                let tensor = image_to_nhwc_u8(&tile);
                let shape: Vec<i64> = if in_info.rank == 3 {
                    vec![i64::from(TILE), i64::from(TILE), 3]
                } else {
                    vec![1, i64::from(TILE), i64::from(TILE), 3]
                };
                session.run(
                    &[ort_backend::Input {
                        name: &in_info.name,
                        dtype: 2,
                        shape: &shape,
                        bytes: &tensor,
                    }],
                    &[&out_info.name],
                )?
            } else {
                let tensor = image_to_nchw_f32(&tile, 1.0 / 255.0, 0.0);
                let shape = [1i64, 3, i64::from(TILE), i64::from(TILE)];
                session.run(
                    &[ort_backend::Input {
                        name: &in_info.name,
                        dtype: 1,
                        shape: &shape,
                        bytes: bytemuck_f32(&tensor),
                    }],
                    &[&out_info.name],
                )?
            };
            let result = outputs
                .first()
                .ok_or_else(|| SidecarError::Runtime("lineart returned no output tensor".into()))?;
            let line_tile = lineart_tile_to_inverted_luma(result, TILE, TILE)?;

            let valid_w = (width - x0).min(TILE);
            let valid_h = (height - y0).min(TILE);
            let blend_left = xi > 0;
            let blend_right = xi + 1 < xs.len();
            let blend_top = yi > 0;
            let blend_bottom = yi + 1 < ys.len();
            for ty in 0..valid_h {
                for tx in 0..valid_w {
                    let wt = feather_weight(
                        tx,
                        ty,
                        valid_w,
                        valid_h,
                        OVERLAP,
                        blend_left,
                        blend_top,
                        blend_right,
                        blend_bottom,
                    );
                    let src_idx = (ty * TILE + tx) as usize;
                    let dst_idx = ((y0 + ty) * width + (x0 + tx)) as usize;
                    acc[dst_idx] += line_tile[src_idx] * wt;
                    weights[dst_idx] += wt;
                }
            }
        }
    }

    let mut out = input.clone();
    for (i, px) in out.pixels_mut().enumerate() {
        let v = (acc[i] / weights[i].max(1e-6)).round().clamp(0.0, 255.0) as u8;
        px.0[0] = v;
        px.0[1] = v;
        px.0[2] = v;
    }
    Ok(out)
}

fn lineart_tile_to_inverted_luma(
    tensor: &OwnedTensor,
    w: u32,
    h: u32,
) -> Result<Vec<f32>, SidecarError> {
    let plane = (w * h) as usize;
    let is_nhwc = tensor.shape.last().copied() == Some(3)
        || (tensor.shape.len() == 3 && tensor.shape[2] == 3);
    let mut out = vec![255.0f32; plane];

    if tensor.dtype == 2 {
        if tensor.bytes.len() == 3 * plane {
            for i in 0..plane {
                let (r, g, b) = if is_nhwc {
                    (
                        f32::from(tensor.bytes[i * 3]),
                        f32::from(tensor.bytes[i * 3 + 1]),
                        f32::from(tensor.bytes[i * 3 + 2]),
                    )
                } else {
                    (
                        f32::from(tensor.bytes[i]),
                        f32::from(tensor.bytes[plane + i]),
                        f32::from(tensor.bytes[2 * plane + i]),
                    )
                };
                let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                out[i] = (255.0 - luma).clamp(0.0, 255.0);
            }
        } else if tensor.bytes.len() >= plane {
            for i in 0..plane {
                out[i] = (255.0 - f32::from(tensor.bytes[i])).clamp(0.0, 255.0);
            }
        } else {
            return Err(SidecarError::Runtime(
                "lineart uint8 output is smaller than tile".into(),
            ));
        }
    } else if tensor.dtype == 1 {
        let scale = tensor_output_scale(tensor);
        let vals = bytes_to_f32(&tensor.bytes)?;
        if vals.len() == 3 * plane {
            for i in 0..plane {
                let (r, g, b) = if is_nhwc {
                    (
                        vals[i * 3] * scale,
                        vals[i * 3 + 1] * scale,
                        vals[i * 3 + 2] * scale,
                    )
                } else {
                    (
                        vals[i] * scale,
                        vals[plane + i] * scale,
                        vals[2 * plane + i] * scale,
                    )
                };
                let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                out[i] = (255.0 - luma).clamp(0.0, 255.0);
            }
        } else if vals.len() >= plane {
            for i in 0..plane {
                out[i] = (255.0 - vals[i] * scale).clamp(0.0, 255.0);
            }
        } else {
            return Err(SidecarError::Runtime(
                "lineart float32 output is smaller than tile".into(),
            ));
        }
    } else {
        return Err(SidecarError::Runtime(
            "lineart output tensor must be float32 or uint8".into(),
        ));
    }
    Ok(out)
}

/// Depth-Anything V2 ONNX monocular depth estimation with optional variable-radius bokeh.
pub(crate) fn run_depth(
    session: &Session,
    described: &str,
    input: &RgbaImage,
    job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let (in_info, out_info) = first_input_output(&info, "depth")?;
    if in_info.dtype != 1 {
        return Err(SidecarError::Model(
            "depth model input must be float32".into(),
        ));
    }

    let (width, height) = input.dimensions();
    let (tw, th) = match (
        in_info.dims.get(3).copied().filter(|&d| d > 0),
        in_info.dims.get(2).copied().filter(|&d| d > 0),
    ) {
        (Some(fw), Some(fh)) => (fw as u32, fh as u32),
        _ => {
            let max_side = width.max(height).max(1) as f32;
            let scale = (518.0 / max_side).min(1.0);
            let rw = ((width as f32 * scale / 14.0).round() as u32).max(1) * 14;
            let rh = ((height as f32 * scale / 14.0).round() as u32).max(1) * 14;
            (rw.min(518), rh.min(518))
        }
    };

    let resized = image::imageops::resize(input, tw, th, FilterType::Triangle);
    let tensor = image_to_nchw_norm(
        &resized,
        [0.485, 0.456, 0.406],
        [0.229, 0.224, 0.225],
        false,
    );
    let shape = [1i64, 3, i64::from(th), i64::from(tw)];
    let outputs = session.run(
        &[ort_backend::Input {
            name: &in_info.name,
            dtype: 1,
            shape: &shape,
            bytes: bytemuck_f32(&tensor),
        }],
        &[&out_info.name],
    )?;
    let result = outputs
        .first()
        .ok_or_else(|| SidecarError::Runtime("depth model returned no output tensor".into()))?;
    if result.dtype != 1 {
        return Err(SidecarError::Runtime(
            "depth output tensor must be float32".into(),
        ));
    }
    let vals = bytes_to_f32(&result.bytes)?;
    let rank = result.shape.len();
    let (ow, oh) = if rank >= 2 {
        (
            result.shape[rank - 1].max(1) as u32,
            result.shape[rank - 2].max(1) as u32,
        )
    } else {
        (tw, th)
    };
    let plane = (ow as usize) * (oh as usize);
    if vals.len() < plane {
        return Err(SidecarError::Runtime(
            "depth output tensor is smaller than expected".into(),
        ));
    }
    let mut map = vals[..plane].to_vec();
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    for &v in &map {
        if v.is_finite() {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
    }
    let span = max_v - min_v;
    if span > 1e-6 && span.is_finite() {
        for v in &mut map {
            *v = ((*v - min_v) / span).clamp(0.0, 1.0);
        }
    } else {
        map.fill(0.5);
    }

    let depth_full = bilinear_resize_f32(&map, ow, oh, width, height);
    if job.depth_blur <= 0.01 {
        let mut out = input.clone();
        for (px, &d) in out.pixels_mut().zip(depth_full.iter()) {
            let v = (d * 255.0).round().clamp(0.0, 255.0) as u8;
            px.0[0] = v;
            px.0[1] = v;
            px.0[2] = v;
        }
        Ok(out)
    } else {
        Ok(apply_depth_bokeh(
            input,
            &depth_full,
            job.focus,
            job.depth_blur,
        ))
    }
}

/// NAFNet tiled deblurring (tile=256, overlap=32, feathered linear blend, float32 NCHW `[0, 1]`).
pub(crate) fn run_deblur(
    session: &Session,
    described: &str,
    input: &RgbaImage,
    _job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let (in_info, out_info) = first_input_output(&info, "deblur")?;
    if in_info.dtype != 1 {
        return Err(SidecarError::Model(
            "deblur model input must be float32".into(),
        ));
    }

    const TILE: u32 = 256;
    const OVERLAP: u32 = 32;
    let (width, height) = input.dimensions();
    let tile_h = in_info
        .dims
        .get(2)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(i64::from(TILE)) as u32;
    let tile_w = in_info
        .dims
        .get(3)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(i64::from(TILE)) as u32;
    let overlap = OVERLAP.min(tile_w / 4).min(tile_h / 4);
    let xs = tile_starts(width, tile_w, overlap);
    let ys = tile_starts(height, tile_h, overlap);
    let tile_plane = (tile_w * tile_h) as usize;
    let mut acc = vec![0.0f32; (width as usize) * (height as usize) * 3];
    let mut weights = vec![0.0f32; (width as usize) * (height as usize)];

    for (yi, &y0) in ys.iter().enumerate() {
        for (xi, &x0) in xs.iter().enumerate() {
            let tile = crop_and_pad(input, x0, y0, tile_w, tile_h, None);
            let tensor = image_to_nchw_f32(&tile, 1.0 / 255.0, 0.0);
            let shape = [1i64, 3, i64::from(tile_h), i64::from(tile_w)];
            let outputs = session.run(
                &[ort_backend::Input {
                    name: &in_info.name,
                    dtype: 1,
                    shape: &shape,
                    bytes: bytemuck_f32(&tensor),
                }],
                &[&out_info.name],
            )?;
            let result = outputs
                .first()
                .ok_or_else(|| SidecarError::Runtime("deblur returned no output tensor".into()))?;
            if result.dtype != 1 {
                return Err(SidecarError::Runtime(
                    "deblur output tensor must be float32".into(),
                ));
            }
            let pred = bytes_to_f32(&result.bytes)?;
            if pred.len() < 3 * tile_plane {
                return Err(SidecarError::Runtime(
                    "deblur output tile is smaller than expected".into(),
                ));
            }
            let valid_w = (width - x0).min(tile_w);
            let valid_h = (height - y0).min(tile_h);
            let blend_left = xi > 0;
            let blend_right = xi + 1 < xs.len();
            let blend_top = yi > 0;
            let blend_bottom = yi + 1 < ys.len();
            for ty in 0..valid_h {
                for tx in 0..valid_w {
                    let wt = feather_weight(
                        tx,
                        ty,
                        valid_w,
                        valid_h,
                        overlap,
                        blend_left,
                        blend_top,
                        blend_right,
                        blend_bottom,
                    );
                    let src_idx = (ty * tile_w + tx) as usize;
                    let dst_idx = ((y0 + ty) * width + (x0 + tx)) as usize;
                    acc[dst_idx * 3] += pred[src_idx] * wt;
                    acc[dst_idx * 3 + 1] += pred[tile_plane + src_idx] * wt;
                    acc[dst_idx * 3 + 2] += pred[2 * tile_plane + src_idx] * wt;
                    weights[dst_idx] += wt;
                }
            }
        }
    }

    let mut out = input.clone();
    for (i, px) in out.pixels_mut().enumerate() {
        let wt = weights[i].max(1e-6);
        px.0[0] = ((acc[i * 3] / wt).clamp(0.0, 1.0) * 255.0).round() as u8;
        px.0[1] = ((acc[i * 3 + 1] / wt).clamp(0.0, 1.0) * 255.0).round() as u8;
        px.0[2] = ((acc[i * 3 + 2] / wt).clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    Ok(out)
}

/// GFPGAN v1.4 face restoration (512x512 float32 NCHW `[-1, 1]`).
pub(crate) fn run_face_restore(
    session: &Session,
    described: &str,
    input: &RgbaImage,
    _job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let (in_info, out_info) = first_input_output(&info, "face-restore")?;
    if in_info.dtype != 1 {
        return Err(SidecarError::Model(
            "face-restore model input must be float32".into(),
        ));
    }

    const EDGE: u32 = 512;
    let plane = (EDGE * EDGE) as usize;
    let (width, height) = input.dimensions();
    let resized = if (width, height) == (EDGE, EDGE) {
        input.clone()
    } else {
        image::imageops::resize(input, EDGE, EDGE, FilterType::Triangle)
    };
    let tensor = image_to_nchw_f32(&resized, 2.0 / 255.0, -1.0);
    let shape = [1i64, 3, i64::from(EDGE), i64::from(EDGE)];
    let outputs = session.run(
        &[ort_backend::Input {
            name: &in_info.name,
            dtype: 1,
            shape: &shape,
            bytes: bytemuck_f32(&tensor),
        }],
        &[&out_info.name],
    )?;
    let result = outputs.first().ok_or_else(|| {
        SidecarError::Runtime("face-restore model returned no output tensor".into())
    })?;
    if result.dtype != 1 {
        return Err(SidecarError::Runtime(
            "face-restore output tensor must be float32".into(),
        ));
    }
    let pred = bytes_to_f32(&result.bytes)?;
    if pred.len() < 3 * plane {
        return Err(SidecarError::Runtime(
            "face-restore output tensor is smaller than 3x512x512".into(),
        ));
    }

    let mut out_512 = RgbaImage::new(EDGE, EDGE);
    for (i, px) in out_512.pixels_mut().enumerate() {
        px.0 = [
            ((pred[i].clamp(-1.0, 1.0) + 1.0) * 0.5 * 255.0).round() as u8,
            ((pred[plane + i].clamp(-1.0, 1.0) + 1.0) * 0.5 * 255.0).round() as u8,
            ((pred[2 * plane + i].clamp(-1.0, 1.0) + 1.0) * 0.5 * 255.0).round() as u8,
            255,
        ];
    }
    let out_full = if (width, height) == (EDGE, EDGE) {
        out_512
    } else {
        image::imageops::resize(&out_512, width, height, FilterType::Triangle)
    };
    let mut out = input.clone();
    for (dst, src) in out.pixels_mut().zip(out_full.pixels()) {
        dst.0[0] = src.0[0];
        dst.0[1] = src.0[1];
        dst.0[2] = src.0[2];
    }
    Ok(out)
}

/// RIFE v4.9 frame interpolation (pads to multiples of 32, supports separate or 6ch input).
pub(crate) fn run_interpolate(
    session: &Session,
    described: &str,
    input: &RgbaImage,
    job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let input2_path = job
        .input2
        .as_deref()
        .ok_or_else(|| SidecarError::Usage("interpolate requires --input2".into()))?;
    let input2 = read_png(input2_path)?;
    let (width, height) = input.dimensions();
    if input2.dimensions() != (width, height) {
        return Err(SidecarError::Usage(format!(
            "input2 is {}x{}, input is {width}x{height}",
            input2.width(),
            input2.height()
        )));
    }

    let info = ort_backend::parse_describe(described)?;
    let inputs_meta: Vec<&TensorInfo> = info.iter().filter(|t| t.role == "input").collect();
    let out_info = info
        .iter()
        .find(|t| t.role == "output")
        .ok_or_else(|| SidecarError::Model("interpolate model has no output tensor".into()))?;
    if inputs_meta.is_empty() {
        return Err(SidecarError::Model(
            "interpolate model has no input tensors".into(),
        ));
    }

    let pad_w = width.div_ceil(32) * 32;
    let pad_h = height.div_ceil(32) * 32;
    let plane = (pad_w * pad_h) as usize;
    let padded0 = edge_pad_image(input, pad_w, pad_h);
    let padded1 = edge_pad_image(&input2, pad_w, pad_h);
    let t0 = image_to_nchw_f32(&padded0, 1.0 / 255.0, 0.0);
    let t1 = image_to_nchw_f32(&padded1, 1.0 / 255.0, 0.0);
    let mut t_concat = Vec::with_capacity(6 * plane);
    t_concat.extend_from_slice(&t0);
    t_concat.extend_from_slice(&t1);

    let timestep = job.timestep.clamp(0.0, 1.0);
    let t_val = [timestep];
    let shape_3ch = [1i64, 3, i64::from(pad_h), i64::from(pad_w)];
    let shape_6ch = [1i64, 6, i64::from(pad_h), i64::from(pad_w)];

    let mut run_inputs: Vec<ort_backend::Input<'_>> = Vec::new();
    let mut img_idx = 0usize;
    let mut ts_shapes: Vec<Vec<i64>> = Vec::new();
    // Pre-allocate timestep shapes so references live through session.run.
    for item in &inputs_meta {
        let lower = item.name.to_ascii_lowercase();
        if lower.contains("time") || lower == "t" {
            let shape = if item.dims.is_empty() {
                vec![1i64]
            } else {
                item.dims
                    .iter()
                    .map(|&d| if d > 0 { d } else { 1 })
                    .collect()
            };
            ts_shapes.push(shape);
        }
    }
    let mut ts_idx = 0usize;
    for item in &inputs_meta {
        let lower = item.name.to_ascii_lowercase();
        if lower.contains("time") || lower == "t" {
            run_inputs.push(ort_backend::Input {
                name: &item.name,
                dtype: 1,
                shape: &ts_shapes[ts_idx],
                bytes: bytemuck_f32(&t_val),
            });
            ts_idx += 1;
        } else if item.dims.get(1).copied() == Some(6) {
            run_inputs.push(ort_backend::Input {
                name: &item.name,
                dtype: 1,
                shape: &shape_6ch,
                bytes: bytemuck_f32(&t_concat),
            });
        } else if img_idx == 0 {
            run_inputs.push(ort_backend::Input {
                name: &item.name,
                dtype: 1,
                shape: &shape_3ch,
                bytes: bytemuck_f32(&t0),
            });
            img_idx += 1;
        } else if img_idx == 1 {
            run_inputs.push(ort_backend::Input {
                name: &item.name,
                dtype: 1,
                shape: &shape_3ch,
                bytes: bytemuck_f32(&t1),
            });
            img_idx += 1;
        }
    }
    // If only one image input was provided with dynamic channel dim, bind 6-channel concat.
    if img_idx == 1
        && !run_inputs
            .iter()
            .any(|inp| inp.shape.len() == 4 && inp.shape[1] == 6)
    {
        if let Some(first_img) = run_inputs.iter_mut().find(|inp| inp.shape.len() == 4) {
            first_img.shape = &shape_6ch;
            first_img.bytes = bytemuck_f32(&t_concat);
        }
    }

    let outputs = session.run(&run_inputs, &[&out_info.name])?;
    let result = outputs.first().ok_or_else(|| {
        SidecarError::Runtime("interpolate model returned no output tensor".into())
    })?;
    if result.dtype != 1 {
        return Err(SidecarError::Runtime(
            "interpolate output tensor must be float32".into(),
        ));
    }
    let pred = bytes_to_f32(&result.bytes)?;
    if pred.len() < 3 * plane {
        return Err(SidecarError::Runtime(
            "interpolate output tensor is smaller than padded image".into(),
        ));
    }

    let inv_t = 1.0 - timestep;
    let mut out = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let src_idx = (y * pad_w + x) as usize;
            let a0 = f32::from(input.get_pixel(x, y).0[3]);
            let a1 = f32::from(input2.get_pixel(x, y).0[3]);
            let a = (a0 * inv_t + a1 * timestep).round().clamp(0.0, 255.0) as u8;
            out.put_pixel(
                x,
                y,
                Rgba([
                    (pred[src_idx].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (pred[plane + src_idx].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (pred[2 * plane + src_idx].clamp(0.0, 1.0) * 255.0).round() as u8,
                    a,
                ]),
            );
        }
    }
    Ok(out)
}
