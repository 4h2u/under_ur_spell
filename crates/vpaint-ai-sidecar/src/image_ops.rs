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
    Ok(decoded.to_rgba8())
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
        }
    }
    match kind.as_deref() {
        Some("inpaint-solid") => Ok(FixtureKind::InpaintSolid { color }),
        Some("matte-luma") => Ok(FixtureKind::MatteLuma),
        Some("colorize-tint") => Ok(FixtureKind::ColorizeTint),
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
}
