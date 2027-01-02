use std::fs;
use std::path::Path;

use image::imageops::FilterType;
use image::{ImageBuffer, Rgba, RgbaImage};

use crate::cli::EffectName;
use crate::{Job, SidecarError};

pub const MAX_EDGE: u32 = 8192;
pub const MAX_PIXELS: u64 = 48 * 1024 * 1024;
const U2NET_EDGE: u32 = 320;
const FIXTURE_MAGIC: &str = "vpaint-ai-fixture";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskPolarity {
    /// Non-zero coverage is the hole. This is the paint-app convention.
    Erase,
    /// 255 is known. This is the official MI-GAN pipeline convention.
    Known,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskChannel {
    Luma,
    Alpha,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixtureKind {
    InpaintSolid { color: [u8; 3] },
    MatteLuma,
    ColorizeTint,
    Upscale { factor: u32 },
    SegmentCircle,
    LineArtEdges,
    DepthGradient,
    DeblurPass,
    FaceRestorePass,
    InterpolateBlend,
    Sleep { seconds: u64 },
}

pub enum ModelKind {
    Fixture(FixtureKind),
    Onnx,
    Ncnn {
        param: std::path::PathBuf,
        bin: std::path::PathBuf,
    },
}

pub fn check_dimensions(width: u32, height: u32) -> Result<(), SidecarError> {
    if width == 0 || height == 0 {
        return Err(SidecarError::Usage("image has a zero dimension".into()));
    }
    if width > MAX_EDGE || height > MAX_EDGE {
        return Err(SidecarError::Usage(format!(
            "image edge {width}x{height} exceeds the {MAX_EDGE}px cap"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        return Err(SidecarError::Usage(format!(
            "image has {pixels} pixels, above the {MAX_PIXELS} cap"
        )));
    }
    Ok(())
}

pub fn read_png(path: &Path) -> Result<RgbaImage, SidecarError> {
    let file = fs::File::open(path)
        .map_err(|err| SidecarError::Usage(format!("could not open {}: {err}", path.display())))?;
    let reader = image::ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .map_err(|err| SidecarError::Usage(format!("{}: {err}", path.display())))?;
    if reader.format() != Some(image::ImageFormat::Png) {
        return Err(SidecarError::Usage(format!(
            "{} is not a PNG",
            path.display()
        )));
    }
    let decoded = reader
        .decode()
        .map_err(|err| SidecarError::Usage(format!("{}: {err}", path.display())))?;
    Ok(decoded.into_rgba8())
}

pub fn write_png(path: &Path, image: &RgbaImage) -> Result<(), SidecarError> {
    image
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|err| SidecarError::Runtime(format!("could not write PNG: {err}")))
}

pub fn read_model_kind(path: &Path) -> Result<ModelKind, SidecarError> {
    let file = fs::File::open(path).map_err(|err| {
        SidecarError::Model(format!("could not open model {}: {err}", path.display()))
    })?;
    let meta = file
        .metadata()
        .map_err(|err| SidecarError::Model(err.to_string()))?;
    if !meta.is_file() {
        return Err(SidecarError::Model("model is not a regular file".into()));
    }
    if meta.len() == 0 {
        return Err(SidecarError::Model("model file is empty".into()));
    }
    let mut header = [0u8; 64];
    use std::io::Read;
    let n = file
        .take(64)
        .read(&mut header)
        .map_err(|err| SidecarError::Model(err.to_string()))?;
    let text = String::from_utf8_lossy(&header[..n]);
    if text.starts_with(FIXTURE_MAGIC) {
        let body = fs::read_to_string(path).map_err(|err| SidecarError::Model(err.to_string()))?;
        return Ok(ModelKind::Fixture(parse_fixture(&body)?));
    }
    let is_ncnn_param = text.starts_with("7767517")
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".param"));
    if is_ncnn_param {
        let bin = resolve_ncnn_bin(path)?;
        return Ok(ModelKind::Ncnn {
            param: path.to_path_buf(),
            bin,
        });
    }
    Ok(ModelKind::Onnx)
}

fn resolve_ncnn_bin(param: &Path) -> Result<std::path::PathBuf, SidecarError> {
    let mut candidates = Vec::new();
    let text = param.to_string_lossy();
    if let Some(stem) = text.strip_suffix(".ncnn.param") {
        candidates.push(std::path::PathBuf::from(format!("{stem}.ncnn.bin")));
    }
    if let Some(stem) = text.strip_suffix(".param") {
        candidates.push(std::path::PathBuf::from(format!("{stem}.bin")));
    }
    candidates.push(param.with_extension("bin"));
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(SidecarError::Model(format!(
        "ncnn param {} has no matching .bin weights file",
        param.display()
    )))
}

fn parse_fixture(body: &str) -> Result<FixtureKind, SidecarError> {
    let mut kind = None;
    let mut color = [255u8, 0, 0];
    let mut seconds = 30u64;
    let mut factor = 2u32;
    for line in body.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(value) = line.strip_prefix("kind=") {
            kind = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("color=") {
            let parts: Vec<_> = value.split(',').collect();
            if parts.len() != 3 {
                return Err(SidecarError::Model("fixture color needs r,g,b".into()));
            }
            for (slot, part) in color.iter_mut().zip(parts) {
                *slot = part
                    .trim()
                    .parse()
                    .map_err(|_| SidecarError::Model("fixture color is not a byte".into()))?;
            }
        } else if let Some(value) = line.strip_prefix("seconds=") {
            seconds = value
                .trim()
                .parse()
                .map_err(|_| SidecarError::Model("fixture seconds is not a number".into()))?;
        } else if let Some(value) = line.strip_prefix("factor=") {
            factor = value
                .trim()
                .parse()
                .map_err(|_| SidecarError::Model("fixture factor must be 2 or 4".into()))?;
            if factor != 2 && factor != 4 {
                return Err(SidecarError::Model("fixture factor must be 2 or 4".into()));
            }
        }
    }
    match kind.as_deref() {
        Some("inpaint-solid") => Ok(FixtureKind::InpaintSolid { color }),
        Some("matte-luma") => Ok(FixtureKind::MatteLuma),
        Some("colorize-tint") => Ok(FixtureKind::ColorizeTint),
        Some("upscale-nearest") => Ok(FixtureKind::Upscale { factor }),
        Some("segment-circle") => Ok(FixtureKind::SegmentCircle),
        Some("lineart-edges") => Ok(FixtureKind::LineArtEdges),
        Some("depth-gradient") => Ok(FixtureKind::DepthGradient),
        Some("deblur-pass") => Ok(FixtureKind::DeblurPass),
        Some("face-restore-pass") => Ok(FixtureKind::FaceRestorePass),
        Some("interpolate-blend") => Ok(FixtureKind::InterpolateBlend),
        Some("sleep") => Ok(FixtureKind::Sleep { seconds }),
        Some(other) => Err(SidecarError::Model(format!("unknown fixture kind {other}"))),
        None => Err(SidecarError::Model("fixture has no kind".into())),
    }
}

pub fn run_fixture(
    kind: FixtureKind,
    effect: EffectName,
    input: &RgbaImage,
    mask: Option<&RgbaImage>,
    job: &Job,
) -> Result<RgbaImage, SidecarError> {
    match kind {
        FixtureKind::Sleep { seconds } => {
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            Err(SidecarError::Runtime(
                "sleep fixture finished; this is not an effect".into(),
            ))
        }
        FixtureKind::InpaintSolid { color } => {
            if effect != EffectName::Inpaint {
                return Err(SidecarError::Usage(
                    "inpaint-solid fixture requires --effect inpaint".into(),
                ));
            }
            let mask = mask.ok_or_else(|| {
                SidecarError::Usage("inpaint requires --mask. Refusing to invent a hole.".into())
            })?;
            let coverage = coverage_from_mask(mask, job.polarity, job.channel);
            let mut out = input.clone();
            for (pixel, hole) in out.pixels_mut().zip(coverage) {
                if hole == 0 {
                    continue;
                }
                let keep = 255 - hole;
                for channel in 0..3 {
                    let mixed = (u16::from(pixel.0[channel]) * u16::from(keep)
                        + u16::from(color[channel]) * u16::from(hole))
                        / 255;
                    pixel.0[channel] = mixed as u8;
                }
            }
            Ok(out)
        }
        FixtureKind::MatteLuma => {
            if effect != EffectName::Matte {
                return Err(SidecarError::Usage(
                    "matte-luma fixture requires --effect matte".into(),
                ));
            }
            let mut out = input.clone();
            for pixel in out.pixels_mut() {
                pixel.0[3] = pixel.0[0].max(pixel.0[1]).max(pixel.0[2]);
            }
            Ok(out)
        }
        FixtureKind::ColorizeTint => {
            if effect != EffectName::Colorize {
                return Err(SidecarError::Usage(
                    "colorize-tint fixture requires --effect colorize".into(),
                ));
            }
            let mut out = input.clone();
            for pixel in out.pixels_mut() {
                let luma = (u16::from(pixel.0[0]) * 77
                    + u16::from(pixel.0[1]) * 150
                    + u16::from(pixel.0[2]) * 29)
                    >> 8;
                pixel.0[0] = luma.saturating_add(28).min(255) as u8;
                pixel.0[1] = luma.saturating_add(8).min(255) as u8;
                pixel.0[2] = luma.saturating_sub(24) as u8;
            }
            Ok(out)
        }
        FixtureKind::Upscale { factor } => {
            if effect != EffectName::Upscale {
                return Err(SidecarError::Usage(
                    "upscale-nearest fixture requires --effect upscale".into(),
                ));
            }
            let scale = job.scale.unwrap_or(factor);
            if scale != 2 && scale != 4 {
                return Err(SidecarError::Usage("upscale scale must be 2 or 4".into()));
            }
            let (w, h) = input.dimensions();
            let out_w = w
                .checked_mul(scale)
                .ok_or_else(|| SidecarError::Usage("upscaled width overflows".into()))?;
            let out_h = h
                .checked_mul(scale)
                .ok_or_else(|| SidecarError::Usage("upscaled height overflows".into()))?;
            check_dimensions(out_w, out_h)?;
            Ok(image::imageops::resize(
                input,
                out_w,
                out_h,
                FilterType::Nearest,
            ))
        }
        FixtureKind::SegmentCircle => {
            if effect != EffectName::Segment {
                return Err(SidecarError::Usage(
                    "segment-circle fixture requires --effect segment".into(),
                ));
            }
            let points = match job.points.as_deref() {
                Some(raw) => crate::effects_onnx::parse_points(raw)?,
                None => Vec::new(),
            };
            let (out, _, _, _) =
                fixture_segment_mask(input, &points, job.mask_index, job.granularity);
            Ok(out)
        }
        FixtureKind::LineArtEdges => {
            if effect != EffectName::LineArt {
                return Err(SidecarError::Usage(
                    "lineart-edges fixture requires --effect lineart".into(),
                ));
            }
            let (w, h) = input.dimensions();
            let luma_at = |x: i32, y: i32| -> f32 {
                let cx = x.clamp(0, w as i32 - 1) as u32;
                let cy = y.clamp(0, h as i32 - 1) as u32;
                let p = input.get_pixel(cx, cy).0;
                0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])
            };
            let mut out = RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let xi = x as i32;
                    let yi = y as i32;
                    let tl = luma_at(xi - 1, yi - 1);
                    let tc = luma_at(xi, yi - 1);
                    let tr = luma_at(xi + 1, yi - 1);
                    let ml = luma_at(xi - 1, yi);
                    let mr = luma_at(xi + 1, yi);
                    let bl = luma_at(xi - 1, yi + 1);
                    let bc = luma_at(xi, yi + 1);
                    let br = luma_at(xi + 1, yi + 1);
                    let gx = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
                    let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
                    let mag = (gx * gx + gy * gy).sqrt().clamp(0.0, 255.0);
                    let v = (255.0 - mag).round().clamp(0.0, 255.0) as u8;
                    let a = input.get_pixel(x, y).0[3];
                    out.put_pixel(x, y, Rgba([v, v, v, a]));
                }
            }
            Ok(out)
        }
        FixtureKind::DepthGradient => {
            if effect != EffectName::Depth {
                return Err(SidecarError::Usage(
                    "depth-gradient fixture requires --effect depth".into(),
                ));
            }
            let (w, h) = input.dimensions();
            let mut depth = Vec::with_capacity((w * h) as usize);
            for _y in 0..h {
                for x in 0..w {
                    let d = if w > 1 {
                        x as f32 / (w - 1) as f32
                    } else {
                        0.5
                    };
                    depth.push(d);
                }
            }
            if job.depth_blur <= 0.01 {
                let mut out = input.clone();
                for (px, &d) in out.pixels_mut().zip(depth.iter()) {
                    let v = (d * 255.0).round().clamp(0.0, 255.0) as u8;
                    px.0[0] = v;
                    px.0[1] = v;
                    px.0[2] = v;
                }
                Ok(out)
            } else {
                Ok(crate::effects_onnx::apply_depth_bokeh(
                    input,
                    &depth,
                    job.focus,
                    job.depth_blur,
                ))
            }
        }
        FixtureKind::DeblurPass => {
            if effect != EffectName::Deblur {
                return Err(SidecarError::Usage(
                    "deblur-pass fixture requires --effect deblur".into(),
                ));
            }
            let (w, h) = input.dimensions();
            let mut out = input.clone();
            for y in 0..h {
                for x in 0..w {
                    let mut sum = [0.0f32; 3];
                    let mut count = 0.0f32;
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as u32;
                            let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as u32;
                            let p = input.get_pixel(sx, sy).0;
                            sum[0] += f32::from(p[0]);
                            sum[1] += f32::from(p[1]);
                            sum[2] += f32::from(p[2]);
                            count += 1.0;
                        }
                    }
                    let orig = input.get_pixel(x, y).0;
                    let dst = out.get_pixel_mut(x, y);
                    for c in 0..3 {
                        let o = f32::from(orig[c]);
                        let blur = sum[c] / count;
                        dst.0[c] = (o + 0.5 * (o - blur)).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
            Ok(out)
        }
        FixtureKind::FaceRestorePass => {
            if effect != EffectName::FaceRestore {
                return Err(SidecarError::Usage(
                    "face-restore-pass fixture requires --effect face-restore".into(),
                ));
            }
            Ok(input.clone())
        }
        FixtureKind::InterpolateBlend => {
            if effect != EffectName::Interpolate {
                return Err(SidecarError::Usage(
                    "interpolate-blend fixture requires --effect interpolate".into(),
                ));
            }
            let input2_path = job
                .input2
                .as_deref()
                .ok_or_else(|| SidecarError::Usage("interpolate requires --input2".into()))?;
            let input2 = read_png(input2_path)?;
            if input2.dimensions() != input.dimensions() {
                return Err(SidecarError::Usage(format!(
                    "input2 is {}x{}, input is {}x{}",
                    input2.width(),
                    input2.height(),
                    input.width(),
                    input.height()
                )));
            }
            let t = job.timestep.clamp(0.0, 1.0);
            let inv_t = 1.0 - t;
            let mut out = input.clone();
            for (dst, src2) in out.pixels_mut().zip(input2.pixels()) {
                for c in 0..4 {
                    let mixed = f32::from(dst.0[c]) * inv_t + f32::from(src2.0[c]) * t;
                    dst.0[c] = mixed.round().clamp(0.0, 255.0) as u8;
                }
            }
            Ok(out)
        }
    }
}

pub fn coverage_from_mask(
    mask: &RgbaImage,
    polarity: crate::MaskPolarity,
    channel: crate::MaskChannel,
) -> Vec<u8> {
    let raw = mask.as_raw();
    let mut rgb_nonzero = false;
    let mut alpha_varies = false;
    let first_alpha = raw[3];
    for px in raw.chunks_exact(4) {
        if px[0] != 0 || px[1] != 0 || px[2] != 0 {
            rgb_nonzero = true;
        }
        if px[3] != first_alpha {
            alpha_varies = true;
        }
    }
    let use_alpha = match channel {
        MaskChannel::Alpha => true,
        MaskChannel::Luma => false,
        MaskChannel::Auto => !rgb_nonzero && alpha_varies,
    };
    raw.chunks_exact(4)
        .map(|px| {
            let value = if use_alpha {
                px[3]
            } else {
                px[0].max(px[1]).max(px[2])
            };
            match polarity {
                MaskPolarity::Erase => value,
                MaskPolarity::Known => 255 - value,
            }
        })
        .collect()
}

pub fn known_mask(coverage: &[u8], _width: u32, _height: u32) -> Vec<u8> {
    coverage.iter().map(|hole| 255 - hole).collect()
}

pub fn nchw_u8(image: &RgbaImage) -> Vec<u8> {
    let (width, height) = image.dimensions();
    let n = (width * height) as usize;
    let raw = image.as_raw();
    let mut out = vec![0u8; 3 * n];
    for i in 0..n {
        out[i] = raw[i * 4];
        out[n + i] = raw[i * 4 + 1];
        out[2 * n + i] = raw[i * 4 + 2];
    }
    out
}

pub fn rgba_from_nchw_u8(
    output: &crate::ort_backend::OwnedTensor,
    width: u32,
    height: u32,
    original: &RgbaImage,
) -> Result<RgbaImage, SidecarError> {
    if output.dtype != 2 || output.shape != [1, 3, i64::from(height), i64::from(width)] {
        return Err(SidecarError::Runtime(format!(
            "MI-GAN result shape {:?} dtype {} does not match {width}x{height}",
            output.shape, output.dtype
        )));
    }
    let n = (width * height) as usize;
    if output.bytes.len() != 3 * n {
        return Err(SidecarError::Runtime(
            "MI-GAN result byte count does not match the image".into(),
        ));
    }
    let mut out = original.clone();
    let raw = out.as_mut();
    for i in 0..n {
        raw[i * 4] = output.bytes[i];
        raw[i * 4 + 1] = output.bytes[n + i];
        raw[i * 4 + 2] = output.bytes[2 * n + i];
    }
    Ok(out)
}

pub fn u2net_input(image: &RgbaImage) -> Vec<f32> {
    let rgb = image::DynamicImage::ImageRgba8(image.clone()).to_rgb8();
    let resized = image::imageops::resize(&rgb, U2NET_EDGE, U2NET_EDGE, FilterType::Lanczos3);
    let pixels = resized.as_raw();
    let max_px = pixels.iter().copied().max().unwrap_or(0);
    let denom = (max_px as f64).max(1e-6);
    let mean = [0.485f64, 0.456, 0.406];
    let std = [0.229f64, 0.224, 0.225];
    let mut lookup = [[0f32; 256]; 3];
    for channel in 0..3 {
        for value in 0..256 {
            let level = value as f64 / denom;
            lookup[channel][value] = ((level - mean[channel]) / std[channel]) as f32;
        }
    }
    let n = (U2NET_EDGE * U2NET_EDGE) as usize;
    let mut tensor = vec![0f32; 3 * n];
    for i in 0..n {
        tensor[i] = lookup[0][pixels[i * 3] as usize];
        tensor[n + i] = lookup[1][pixels[i * 3 + 1] as usize];
        tensor[2 * n + i] = lookup[2][pixels[i * 3 + 2] as usize];
    }
    tensor
}

pub fn matte_from_u2net(pred: &[f32], original: &RgbaImage) -> Result<RgbaImage, SidecarError> {
    let n = (U2NET_EDGE * U2NET_EDGE) as usize;
    if pred.len() < n {
        return Err(SidecarError::Runtime(
            "U²-Net output is smaller than 320x320".into(),
        ));
    }
    let mut map = pred[..n].to_vec();
    stretch(&mut map);
    let mut gray = ImageBuffer::<image::Luma<u8>, Vec<u8>>::new(U2NET_EDGE, U2NET_EDGE);
    for (pixel, value) in gray.pixels_mut().zip(map) {
        let clipped = value.clamp(0.0, 1.0);
        pixel.0[0] = (clipped * 255.0).round() as u8;
    }
    let (width, height) = original.dimensions();
    let resized = image::imageops::resize(&gray, width, height, FilterType::Lanczos3);
    let mut out = original.clone();
    for (pixel, alpha) in out.pixels_mut().zip(resized.pixels()) {
        pixel.0[3] = alpha.0[0];
    }
    Ok(out)
}

pub fn matte_input_norm(
    image: &RgbaImage,
    width: u32,
    height: u32,
    mean: [f32; 3],
    std: [f32; 3],
) -> Vec<f32> {
    let rgb = image::DynamicImage::ImageRgba8(image.clone()).to_rgb8();
    let resized = image::imageops::resize(&rgb, width, height, FilterType::Lanczos3);
    let pixels = resized.as_raw();
    let mut lookup = [[0f32; 256]; 3];
    for channel in 0..3 {
        for (value, slot) in lookup[channel].iter_mut().enumerate() {
            let level = value as f32 / 255.0;
            *slot = (level - mean[channel]) / std[channel];
        }
    }
    let n = (width as usize) * (height as usize);
    let mut tensor = vec![0f32; 3 * n];
    for i in 0..n {
        tensor[i] = lookup[0][pixels[i * 3] as usize];
        tensor[n + i] = lookup[1][pixels[i * 3 + 1] as usize];
        tensor[2 * n + i] = lookup[2][pixels[i * 3 + 2] as usize];
    }
    tensor
}

pub fn matte_from_map(
    pred: &[f32],
    map_w: u32,
    map_h: u32,
    apply_sigmoid: bool,
    original: &RgbaImage,
) -> Result<RgbaImage, SidecarError> {
    let n = (map_w as usize).saturating_mul(map_h as usize);
    if n == 0 || pred.len() < n {
        return Err(SidecarError::Runtime(format!(
            "matte output is smaller than {map_w}x{map_h}"
        )));
    }
    let mut map: Vec<f32> = if apply_sigmoid {
        pred[..n]
            .iter()
            .map(|&x| {
                if x.is_finite() {
                    1.0 / (1.0 + (-x).exp())
                } else if x.is_sign_positive() {
                    1.0
                } else {
                    0.0
                }
            })
            .collect()
    } else {
        pred[..n]
            .iter()
            .map(|&x| if x.is_finite() { x } else { 0.0 })
            .collect()
    };
    stretch(&mut map);
    let mut gray = ImageBuffer::<image::Luma<u8>, Vec<u8>>::new(map_w, map_h);
    for (pixel, value) in gray.pixels_mut().zip(map) {
        let clipped = value.clamp(0.0, 1.0);
        pixel.0[0] = (clipped * 255.0).round() as u8;
    }
    let (width, height) = original.dimensions();
    let resized = image::imageops::resize(&gray, width, height, FilterType::Lanczos3);
    let mut out = original.clone();
    for (pixel, alpha) in out.pixels_mut().zip(resized.pixels()) {
        pixel.0[3] = ((u16::from(pixel.0[3]) * u16::from(alpha.0[0]) + 127) / 255) as u8;
    }
    Ok(out)
}

fn stretch(pred: &mut [f32]) {
    if pred.is_empty() {
        return;
    }
    let mut min = pred[0];
    let mut max = pred[0];
    for value in pred.iter().copied() {
        min = min.min(value);
        max = max.max(value);
    }
    if min >= 0.0 && max < 0.1 {
        return;
    }
    let span = max - min;
    if span == 0.0 {
        pred.fill(0.0);
        return;
    }
    for value in pred {
        *value = (*value - min) / span;
    }
}

#[allow(dead_code)]
pub fn paint(width: u32, height: u32, pixel: [u8; 4]) -> RgbaImage {
    RgbaImage::from_pixel(width, height, Rgba(pixel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_mask_uses_alpha_only_when_rgb_is_empty() {
        let mut mask = RgbaImage::from_pixel(1, 2, Rgba([0, 0, 0, 0]));
        mask.put_pixel(0, 1, Rgba([0, 0, 0, 200]));
        let coverage = coverage_from_mask(&mask, MaskPolarity::Erase, MaskChannel::Auto);
        assert_eq!(coverage, vec![0, 200]);
        let white = RgbaImage::from_pixel(1, 1, Rgba([255, 255, 255, 10]));
        let luma = coverage_from_mask(&white, MaskPolarity::Erase, MaskChannel::Auto);
        assert_eq!(luma, vec![255]);
        let known = coverage_from_mask(&white, MaskPolarity::Known, MaskChannel::Luma);
        assert_eq!(known, vec![0]);
    }

    #[test]
    fn u2net_tensor_is_nchw_320() {
        let image = RgbaImage::from_pixel(8, 4, Rgba([255, 0, 0, 255]));
        let tensor = u2net_input(&image);
        assert_eq!(tensor.len(), 3 * 320 * 320);
        assert!(tensor[0].is_finite());
    }

    #[test]
    fn matte_input_norm_matches_isnet_and_birefnet_conventions() {
        let image = RgbaImage::from_pixel(4, 4, Rgba([255, 0, 128, 200]));
        let isnet = matte_input_norm(&image, 8, 6, [0.485, 0.456, 0.406], [1.0, 1.0, 1.0]);
        let n = 8 * 6;
        assert_eq!(isnet.len(), 3 * n);
        assert!((isnet[0] - (1.0 - 0.485)).abs() < 1e-4, "r={}", isnet[0]);
        assert!((isnet[n] - (0.0 - 0.456)).abs() < 1e-4, "g={}", isnet[n]);
        assert!(
            (isnet[2 * n] - (128.0 / 255.0 - 0.406)).abs() < 1e-4,
            "b={}",
            isnet[2 * n]
        );

        let biref = matte_input_norm(&image, 8, 6, [0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
        assert_eq!(biref.len(), 3 * n);
        assert!(
            (biref[0] - (1.0 - 0.485) / 0.229).abs() < 1e-4,
            "r={}",
            biref[0]
        );
        assert!(
            (biref[n] - (0.0 - 0.456) / 0.224).abs() < 1e-4,
            "g={}",
            biref[n]
        );
    }

    #[test]
    fn matte_from_map_stretches_applies_sigmoid_and_multiplies_alpha() {
        let mut orig = RgbaImage::from_pixel(2, 1, Rgba([10, 20, 30, 255]));
        orig.put_pixel(1, 0, Rgba([40, 50, 60, 128]));

        // Without sigmoid (ISNet-anime): min-max stretch maps [0.2, 0.8] -> [0.0, 1.0]
        // and multiplies original alpha (255 -> 0, 128 -> 128).
        let out_isnet = matte_from_map(&[0.2, 0.8], 2, 1, false, &orig).unwrap();
        assert_eq!(out_isnet.get_pixel(0, 0).0, [10, 20, 30, 0]);
        assert_eq!(out_isnet.get_pixel(1, 0).0, [40, 50, 60, 128]);

        // With sigmoid (BiRefNet): logits [-6.0, 6.0] -> sigmoid -> stretch [0.0, 1.0],
        // multiplying original alpha.
        let out_biref = matte_from_map(&[-6.0, 6.0], 2, 1, true, &orig).unwrap();
        assert_eq!(out_biref.get_pixel(0, 0).0, [10, 20, 30, 0]);
        assert_eq!(out_biref.get_pixel(1, 0).0, [40, 50, 60, 128]);

        // Intermediate sigmoid value check: logits [-2.0, 0.0, 2.0] -> sigmoid is symmetric,
        // so middle pixel stretches to 0.5 -> alpha ~ 128 on opaque pixel, ~ 64 on half-alpha.
        let mut orig3 = RgbaImage::from_pixel(3, 1, Rgba([1, 2, 3, 255]));
        orig3.put_pixel(1, 0, Rgba([4, 5, 6, 128]));
        let out3 = matte_from_map(&[-2.0, 0.0, 2.0], 3, 1, true, &orig3).unwrap();
        assert_eq!(out3.get_pixel(0, 0).0[3], 0);
        assert!((i16::from(out3.get_pixel(1, 0).0[3]) - 64).abs() <= 1);
        assert_eq!(out3.get_pixel(2, 0).0[3], 255);
    }

    #[test]
    fn fixture_segment_supports_box_negative_and_multi_mask() {
        let input = RgbaImage::from_pixel(40, 40, Rgba([100, 100, 100, 255]));
        let (m0, count, idx0, ious) = fixture_segment_mask(
            &input,
            &[(20.0, 20.0, 1.0)],
            Some(0),
            crate::MaskGranularity::Auto,
        );
        let (m1, _, idx1, _) = fixture_segment_mask(
            &input,
            &[(20.0, 20.0, 1.0)],
            Some(1),
            crate::MaskGranularity::Auto,
        );
        assert_eq!(count, 3);
        assert_eq!(idx0, 0);
        assert_eq!(idx1, 1);
        assert_eq!(ious.len(), 3);
        let a0: usize = m0.pixels().filter(|p| p.0[3] > 128).count();
        let a1: usize = m1.pixels().filter(|p| p.0[3] > 128).count();
        assert!(a1 < a0);

        // Granularity picks smallest (Detail) vs largest (Whole Object) candidate automatically.
        let (m_small, _, idx_small, _) = fixture_segment_mask(
            &input,
            &[(20.0, 20.0, 1.0)],
            None,
            crate::MaskGranularity::Small,
        );
        let (m_large, _, idx_large, _) = fixture_segment_mask(
            &input,
            &[(20.0, 20.0, 1.0)],
            None,
            crate::MaskGranularity::Large,
        );
        assert_eq!(idx_small, 1);
        assert_eq!(idx_large, 2);
        let area_small: usize = m_small.pixels().filter(|p| p.0[3] > 128).count();
        let area_large: usize = m_large.pixels().filter(|p| p.0[3] > 128).count();
        assert!(area_small < area_large);

        // Negative prompt carves a hole at the center.
        let (carved, _, _, _) = fixture_segment_mask(
            &input,
            &[(20.0, 20.0, 1.0), (20.0, 20.0, 0.0)],
            Some(0),
            crate::MaskGranularity::Auto,
        );
        assert!(carved.get_pixel(20, 20).0[3] < 64);

        // Box prompt selects inside the box and excludes outside corners.
        let (boxed, _, _, _) = fixture_segment_mask(
            &input,
            &[(10.0, 10.0, 2.0), (30.0, 30.0, 3.0)],
            Some(0),
            crate::MaskGranularity::Auto,
        );
        assert_eq!(boxed.get_pixel(20, 20).0[3], 255);
        assert_eq!(boxed.get_pixel(1, 1).0[3], 0);
    }
}

pub(crate) fn fixture_segment_mask(
    input: &RgbaImage,
    points: &[(f32, f32, f32)],
    mask_index: Option<usize>,
    granularity: crate::MaskGranularity,
) -> (RgbaImage, usize, usize, Vec<f32>) {
    let (w, h) = input.dimensions();
    let ious = vec![0.92f32, 0.81, 0.68];
    // Candidate 1 = 0.65x (smallest/detail), 0 = 1.0x (medium/best IoU), 2 = 1.35x (largest/whole).
    let selected_index = match mask_index {
        Some(idx) => idx % ious.len(),
        None => match granularity {
            crate::MaskGranularity::Auto => 0,
            crate::MaskGranularity::Small => 1,
            crate::MaskGranularity::Medium => 0,
            crate::MaskGranularity::Large => 2,
        },
    };
    let scale = match selected_index {
        1 => 0.65f32,
        2 => 1.35f32,
        _ => 1.0f32,
    };

    let tl = points.iter().find(|p| (p.2 - 2.0).abs() < 0.25);
    let br = points.iter().find(|p| (p.2 - 3.0).abs() < 0.25);
    let mut out = RgbaImage::new(w, h);
    if let (Some(a), Some(b)) = (tl, br) {
        let x0 = a.0.min(b.0);
        let x1 = a.0.max(b.0);
        let y0 = a.1.min(b.1);
        let y1 = a.1.max(b.1);
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let rx = ((x1 - x0) * 0.5 * scale).max(1.0);
        let ry = ((y1 - y0) * 0.5 * scale).max(1.0);
        for (x, y, px) in out.enumerate_pixels_mut() {
            let nx = (x as f32 + 0.5 - cx) / rx;
            let ny = (y as f32 + 0.5 - cy) / ry;
            let d = (nx * nx + ny * ny).sqrt();
            let t = ((1.0 - d) * 6.0 + 0.5).clamp(0.0, 1.0);
            let m = (t * 255.0).round() as u8;
            *px = Rgba([m, m, m, m]);
        }
    } else {
        let fg: Vec<(f32, f32)> = points
            .iter()
            .filter(|p| (p.2 - 1.0).abs() < 0.25)
            .map(|p| (p.0, p.1))
            .collect();
        let (cx, cy) = if !fg.is_empty() {
            let sx: f32 = fg.iter().map(|p| p.0).sum();
            let sy: f32 = fg.iter().map(|p| p.1).sum();
            (sx / fg.len() as f32, sy / fg.len() as f32)
        } else if let Some(first) = points.first() {
            (first.0, first.1)
        } else {
            (w as f32 * 0.5, h as f32 * 0.5)
        };
        let radius = ((w.min(h) as f32 / 4.0) * scale).max(1.0);
        for (x, y, px) in out.enumerate_pixels_mut() {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let t = ((radius - dist) / 1.5 + 0.5).clamp(0.0, 1.0);
            let m = (t * 255.0).round() as u8;
            *px = Rgba([m, m, m, m]);
        }
    }

    let neg_radius = (w.min(h) as f32 / 10.0).max(2.0);
    for neg in points.iter().filter(|p| p.2.abs() < 0.25) {
        for (x, y, px) in out.enumerate_pixels_mut() {
            let dx = x as f32 + 0.5 - neg.0;
            let dy = y as f32 + 0.5 - neg.1;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= neg_radius {
                let carve = ((dist - (neg_radius - 1.5)) / 1.5).clamp(0.0, 1.0);
                let m = (f32::from(px.0[3]) * carve).round() as u8;
                *px = Rgba([m, m, m, m]);
            }
        }
    }
    (out, ious.len(), selected_index, ious)
}
