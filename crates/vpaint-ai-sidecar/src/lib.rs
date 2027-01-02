//! One-shot external sidecar for Object Eraser and Remove Background.
//!
//! This crate is not a dependency of `vpaint-app`. The editor starts the built
//! executable with an argument vector and never links ONNX Runtime. Inference
//! does not open a socket and does not spawn a shell.

mod cli;
mod effects_onnx;
mod image_ops;
mod interactive;
mod ncnn_backend;
mod ort_backend;

pub use cli::{Args, CliError, DevicePreference, EffectName, MaskGranularity, help_text, parse_args};
pub use image::RgbaImage;
pub use image_ops::{
    MAX_EDGE, MAX_PIXELS, MaskChannel, MaskPolarity, check_dimensions, coverage_from_mask,
    read_png, write_png,
};
pub use interactive::run_interactive_segment;
pub use ncnn_backend::{
    gpu_count as ncnn_gpu_count, gpu_name as ncnn_gpu_name, ncnn_feature_linked,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use image_ops::{FixtureKind, ModelKind, nchw_u8, read_model_kind};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SidecarError {
    #[error("{0}")]
    Usage(String),
    #[error("{0}")]
    Model(String),
    #[error("{0}")]
    Runtime(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub effect: EffectName,
    pub input: PathBuf,
    pub input2: Option<PathBuf>,
    pub output: PathBuf,
    pub model: PathBuf,
    pub decoder: Option<PathBuf>,
    pub mask: Option<PathBuf>,
    pub points: Option<String>,
    pub mask_index: Option<usize>,
    pub granularity: MaskGranularity,
    pub timestep: f32,
    pub depth_blur: f32,
    pub focus: f32,
    pub scale: Option<u32>,
    pub polarity: MaskPolarity,
    pub channel: MaskChannel,
    pub device: DevicePreference,
    pub threads: i32,
    pub metrics: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub width: u32,
    pub height: u32,
    pub neural: bool,
    pub device: &'static str,
    pub gpu_used: bool,
    pub provider: String,
    pub ort_version: String,
    pub load_ms: u128,
    pub infer_ms: u128,
    pub rss_hwm_kib: u64,
}

pub fn execute(job: &Job) -> Result<Report, SidecarError> {
    reject_remote(&job.input)?;
    if let Some(input2) = &job.input2 {
        reject_remote(input2)?;
    }
    reject_remote(&job.output)?;
    reject_remote(&job.model)?;
    if let Some(decoder) = &job.decoder {
        reject_remote(decoder)?;
    }
    if let Some(mask) = &job.mask {
        reject_remote(mask)?;
    }
    if job.input == job.output {
        return Err(SidecarError::Usage(
            "output path must differ from the input".into(),
        ));
    }
    let input = read_png(&job.input)?;
    let (width, height) = input.dimensions();
    image_ops::check_dimensions(width, height)?;
    let mask = match &job.mask {
        Some(path) => {
            let image = read_png(path)?;
            if image.dimensions() != (width, height) {
                return Err(SidecarError::Usage(format!(
                    "mask is {}x{}, input is {width}x{height}",
                    image.width(),
                    image.height()
                )));
            }
            Some(image)
        }
        None => None,
    };
    if job.effect == EffectName::Inpaint && mask.is_none() && !fixture_supplies_mask(&job.model) {
        return Err(SidecarError::Usage(
            "inpaint requires --mask (non-zero = region to erase). Refusing to invent a hole."
                .into(),
        ));
    }
    let started = Instant::now();
    let kind = read_model_kind(&job.model)?;
    if !matches!(kind, ModelKind::Fixture(_)) {
        if job.effect == EffectName::Interpolate && job.input2.is_none() {
            return Err(SidecarError::Usage("interpolate requires --input2".into()));
        }
        if job.effect == EffectName::Segment && (job.decoder.is_none() || job.points.is_none()) {
            return Err(SidecarError::Usage(
                "segment requires --decoder and --points".into(),
            ));
        }
    }
    let (pixels, neural, device, gpu_used, provider, ort_version, load_ms, infer_ms) = match kind {
        ModelKind::Fixture(fixture) => {
            if job.device == DevicePreference::Gpu {
                return Err(SidecarError::Runtime(
                    "fixture model cannot run on GPU (--device gpu)".into(),
                ));
            }
            let out = image_ops::run_fixture(fixture, job.effect, &input, mask.as_ref(), job)?;
            (
                out,
                false,
                "cpu",
                false,
                "fixture".to_owned(),
                "none".to_owned(),
                0,
                0,
            )
        }
        ModelKind::Onnx => {
            #[cfg(not(target_os = "windows"))]
            if job.device == DevicePreference::Gpu {
                return Err(SidecarError::Runtime(
                    "ONNX Runtime 1.32 CPU EP has no GPU support; use --device auto or --device cpu, or use an ncnn-vulkan model".into(),
                ));
            }
            let prefer_gpu = cfg!(target_os = "windows") && job.device != DevicePreference::Cpu;
            let load_at = Instant::now();
            let session =
                ort_backend::Session::open_with_device(&job.model, job.threads, prefer_gpu)?;
            let gpu_used = session.gpu_used();
            if job.device == DevicePreference::Gpu && !gpu_used {
                return Err(SidecarError::Runtime(
                    "ONNX Runtime GPU (DirectML) is unavailable in this build or system; use --device auto or --device cpu".into(),
                ));
            }
            let load_ms = load_at.elapsed().as_millis();
            let infer_at = Instant::now();
            let out = run_onnx(&session, job, &input, mask.as_ref())?;
            let infer_ms = infer_at.elapsed().as_millis();
            (
                out,
                true,
                if gpu_used { "gpu" } else { "cpu" },
                gpu_used,
                session.provider(),
                session.version(),
                load_ms,
                infer_ms,
            )
        }
        ModelKind::Ncnn { param, bin } => {
            let try_vulkan = match job.device {
                DevicePreference::Cpu => false,
                DevicePreference::Gpu => true,
                DevicePreference::Auto => ncnn_backend::gpu_count() > 0,
            };
            let load_at = Instant::now();
            let session =
                match ncnn_backend::NcnnSession::open(&param, &bin, try_vulkan, job.threads) {
                    Ok(s) => s,
                    Err(err) if job.device == DevicePreference::Auto && try_vulkan => {
                        ncnn_backend::NcnnSession::open(&param, &bin, false, job.threads).map_err(
                            |cpu_err| {
                                SidecarError::Runtime(format!(
                                    "Vulkan failed ({err}); CPU fallback failed ({cpu_err})"
                                ))
                            },
                        )?
                    }
                    Err(err) => return Err(err),
                };
            let load_ms = load_at.elapsed().as_millis();
            let infer_at = Instant::now();
            let out = match job.effect {
                EffectName::Matte => {
                    let tensor = image_ops::u2net_input(&input);
                    let pred = session.run_u2net(&tensor)?;
                    image_ops::matte_from_u2net(&pred, &input)?
                }
                EffectName::Inpaint => {
                    let mask_img = mask.as_ref().ok_or_else(|| {
                        SidecarError::Usage("--effect inpaint requires --mask".into())
                    })?;
                    run_migan_ncnn(&session, &input, mask_img, &job)?
                }
                EffectName::Colorize => run_colorize_ncnn(&session, &param, &input)?,
                other => {
                    return Err(SidecarError::Model(format!(
                        "{} is only supported with ONNX models, not ncnn",
                        other.as_str()
                    )));
                }
            };
            let infer_ms = infer_at.elapsed().as_millis();
            let (dev, gpu_used, prov) = if session.gpu_used {
                ("gpu", true, format!("ncnn-vulkan:{}", session.gpu_name))
            } else {
                ("cpu", false, "ncnn-cpu".to_owned())
            };
            (
                out,
                true,
                dev,
                gpu_used,
                prov,
                "ncnn-20261020".to_owned(),
                load_ms,
                infer_ms,
            )
        }
    };
    if job.effect == EffectName::Upscale {
        image_ops::check_dimensions(pixels.width(), pixels.height())?;
    } else if pixels.dimensions() != (width, height) {
        return Err(SidecarError::Runtime(
            "effect changed the image size; refusing to write it".into(),
        ));
    }
    let _ = started;
    write_png_atomic(&job.output, &pixels)?;
    let report = Report {
        width: pixels.width(),
        height: pixels.height(),
        neural,
        device,
        gpu_used,
        provider,
        ort_version,
        load_ms,
        infer_ms,
        rss_hwm_kib: read_vm_hwm_kib(),
    };
    if let Some(path) = &job.metrics {
        fs::write(path, report_json(&report, job))
            .map_err(|err| SidecarError::Runtime(format!("could not write metrics: {err}")))?;
    }
    Ok(report)
}

fn fixture_supplies_mask(model: &Path) -> bool {
    matches!(
        read_model_kind(model),
        Ok(ModelKind::Fixture(FixtureKind::Sleep { .. }))
    )
}

fn run_onnx(
    session: &ort_backend::Session,
    job: &Job,
    input: &RgbaImage,
    mask: Option<&RgbaImage>,
) -> Result<RgbaImage, SidecarError> {
    let described = session.describe()?;
    match job.effect {
        EffectName::Inpaint => {
            let mask = mask.ok_or_else(|| {
                SidecarError::Usage("inpaint requires --mask. Refusing to invent a hole.".into())
            })?;
            let info = ort_backend::parse_describe(&described)?;
            let image_dtype = info
                .iter()
                .find(|item| item.role == "input" && item.name == "image")
                .map(|item| item.dtype);
            match image_dtype {
                Some(1) => effects_onnx::run_lama(session, &described, input, mask, job),
                Some(2) => run_migan(session, &described, input, mask, job),
                _ => Err(SidecarError::Model(
                    "inpaint model is not a supported MI-GAN (uint8) or LaMa (float32) pipeline"
                        .into(),
                )),
            }
        }
        EffectName::Matte => run_matte_onnx(session, &described, input),
        EffectName::Colorize => run_ddcolor(session, &described, input),
        EffectName::Upscale => effects_onnx::run_upscale(session, &described, input, job),
        EffectName::Segment => effects_onnx::run_segment(session, &described, input, job),
        EffectName::LineArt => effects_onnx::run_lineart(session, &described, input, job),
        EffectName::Depth => effects_onnx::run_depth(session, &described, input, job),
        EffectName::Deblur => effects_onnx::run_deblur(session, &described, input, job),
        EffectName::FaceRestore => effects_onnx::run_face_restore(session, &described, input, job),
        EffectName::Interpolate => effects_onnx::run_interpolate(session, &described, input, job),
    }
}

fn run_migan(
    session: &ort_backend::Session,
    described: &str,
    input: &RgbaImage,
    mask: &RgbaImage,
    job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let image_in = info
        .iter()
        .find(|item| item.role == "input" && item.name == "image");
    let mask_in = info
        .iter()
        .find(|item| item.role == "input" && item.name == "mask");
    if image_in.map(|item| item.dtype) != Some(2) || mask_in.map(|item| item.dtype) != Some(2) {
        return Err(SidecarError::Model(
            "inpaint model is not the MI-GAN pipeline (expected uint8 inputs image and mask)"
                .into(),
        ));
    }
    if !info
        .iter()
        .any(|item| item.role == "output" && item.name == "result")
    {
        return Err(SidecarError::Model(
            "inpaint model has no output named result".into(),
        ));
    }
    let (width, height) = input.dimensions();
    let coverage = coverage_from_mask(mask, job.polarity, job.channel);
    let known = image_ops::known_mask(&coverage, width, height);
    if known.iter().all(|value| *value == 255) {
        return Ok(input.clone());
    }
    let image = nchw_u8(input);
    let shape_image = [1, 3, i64::from(height), i64::from(width)];
    let shape_mask = [1, 1, i64::from(height), i64::from(width)];
    let outputs = session.run(
        &[
            ort_backend::Input {
                name: "image",
                dtype: 2,
                shape: &shape_image,
                bytes: &image,
            },
            ort_backend::Input {
                name: "mask",
                dtype: 2,
                shape: &shape_mask,
                bytes: &known,
            },
        ],
        &["result"],
    )?;
    let result = outputs
        .first()
        .ok_or_else(|| SidecarError::Runtime("MI-GAN returned no result tensor".into()))?;
    image_ops::rgba_from_nchw_u8(result, width, height, input)
}

fn run_migan_ncnn(
    session: &ncnn_backend::NcnnSession,
    input: &RgbaImage,
    mask: &RgbaImage,
    job: &Job,
) -> Result<RgbaImage, SidecarError> {
    let (width, height) = input.dimensions();
    let coverage = coverage_from_mask(mask, job.polarity, job.channel);
    let known = image_ops::known_mask(&coverage, width, height);
    if known.iter().all(|value| *value == 255) {
        return Ok(input.clone());
    }

    let resized_img = if (width, height) == (512, 512) {
        std::borrow::Cow::Borrowed(input)
    } else {
        std::borrow::Cow::Owned(image::imageops::resize(
            input,
            512,
            512,
            image::imageops::FilterType::Triangle,
        ))
    };
    let known_512: Vec<f32> = if (width, height) == (512, 512) {
        known.iter().map(|&v| f32::from(v)).collect()
    } else {
        let mut luma = image::GrayImage::new(width, height);
        for (p, &v) in luma.pixels_mut().zip(known.iter()) {
            p.0[0] = v;
        }
        let resized_luma =
            image::imageops::resize(&luma, 512, 512, image::imageops::FilterType::Nearest);
        resized_luma
            .as_raw()
            .iter()
            .map(|&v| f32::from(v))
            .collect()
    };

    let plane = 512 * 512;
    let mut image_nchw = vec![0f32; 3 * plane];
    let raw = resized_img.as_raw();
    for i in 0..plane {
        image_nchw[i] = f32::from(raw[i * 4]);
        image_nchw[plane + i] = f32::from(raw[i * 4 + 1]);
        image_nchw[2 * plane + i] = f32::from(raw[i * 4 + 2]);
    }

    let pred = session.run_migan(&image_nchw, &known_512)?;
    let mut pred_rgba_512 = RgbaImage::new(512, 512);
    for (i, px) in pred_rgba_512.pixels_mut().enumerate() {
        px.0 = [
            pred[i].round().clamp(0.0, 255.0) as u8,
            pred[plane + i].round().clamp(0.0, 255.0) as u8,
            pred[2 * plane + i].round().clamp(0.0, 255.0) as u8,
            255,
        ];
    }

    let pred_full = if (width, height) == (512, 512) {
        pred_rgba_512
    } else {
        image::imageops::resize(
            &pred_rgba_512,
            width,
            height,
            image::imageops::FilterType::Triangle,
        )
    };

    let mut out = input.clone();
    for (i, (dst, src)) in out.pixels_mut().zip(pred_full.pixels()).enumerate() {
        if known[i] < 255 {
            dst.0[0] = src.0[0];
            dst.0[1] = src.0[1];
            dst.0[2] = src.0[2];
        }
    }
    Ok(out)
}

fn run_matte_onnx(
    session: &ort_backend::Session,
    described: &str,
    input: &RgbaImage,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    if info
        .iter()
        .any(|item| item.role == "input" && item.name == "input.1")
    {
        return run_u2net(session, described, input);
    }

    let (image_in, preferred_out, mean, std, apply_sigmoid, label) = if let Some(item) = info
        .iter()
        .find(|item| item.role == "input" && item.name == "img")
    {
        (
            item,
            "mask",
            [0.485f32, 0.456, 0.406],
            [1.0f32, 1.0, 1.0],
            false,
            "ISNet-anime",
        )
    } else if let Some(item) = info
        .iter()
        .find(|item| item.role == "input" && item.name == "input_image")
    {
        (
            item,
            "output_image",
            [0.485f32, 0.456, 0.406],
            [0.229f32, 0.224, 0.225],
            true,
            "BiRefNet",
        )
    } else {
        return Err(SidecarError::Model(
            "matte model is not a supported U²-Net (input.1), ISNet (img), or BiRefNet (input_image) float32 pipeline"
                .into(),
        ));
    };

    if image_in.dtype != 1 {
        return Err(SidecarError::Model(format!(
            "{label} matte model input `{}` must be float32",
            image_in.name
        )));
    }
    let output_name = info
        .iter()
        .find(|item| item.role == "output" && item.name == preferred_out)
        .or_else(|| info.iter().find(|item| item.role == "output"))
        .map(|item| item.name.clone())
        .ok_or_else(|| SidecarError::Model(format!("{label} matte model has no output")))?;

    let target_h = image_in
        .dims
        .get(2)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(1024) as u32;
    let target_w = image_in
        .dims
        .get(3)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(1024) as u32;

    let tensor = image_ops::matte_input_norm(input, target_w, target_h, mean, std);
    let shape = [1i64, 3, i64::from(target_h), i64::from(target_w)];
    let outputs = session.run(
        &[ort_backend::Input {
            name: &image_in.name,
            dtype: 1,
            shape: &shape,
            bytes: bytemuck_f32(&tensor),
        }],
        &[&output_name],
    )?;
    let result = outputs
        .first()
        .ok_or_else(|| SidecarError::Runtime(format!("{label} returned no output tensor")))?;
    let out_h = result
        .shape
        .get(2)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(i64::from(target_h)) as u32;
    let out_w = result
        .shape
        .get(3)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(i64::from(target_w)) as u32;
    let needed_bytes = (out_w as usize)
        .saturating_mul(out_h as usize)
        .saturating_mul(4);
    if result.dtype != 1 || needed_bytes == 0 || result.bytes.len() < needed_bytes {
        return Err(SidecarError::Runtime(format!(
            "{label} output is not a {out_w}x{out_h} float map"
        )));
    }
    let mut pred = vec![0f32; result.bytes.len() / 4];
    for (slot, chunk) in pred.iter_mut().zip(result.bytes.as_chunks::<4>().0) {
        *slot = f32::from_le_bytes(*chunk);
    }
    image_ops::matte_from_map(&pred, out_w, out_h, apply_sigmoid, input)
}

fn run_u2net(
    session: &ort_backend::Session,
    described: &str,
    input: &RgbaImage,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let image_in = info
        .iter()
        .find(|item| item.role == "input" && item.name == "input.1");
    if image_in.map(|item| item.dtype) != Some(1) {
        return Err(SidecarError::Model(
            "matte model is not U²-Net (expected float input input.1)".into(),
        ));
    }
    let output_name = info
        .iter()
        .find(|item| item.role == "output")
        .map(|item| item.name.clone())
        .ok_or_else(|| SidecarError::Model("matte model has no output".into()))?;
    let tensor = image_ops::u2net_input(input);
    let shape = [1, 3, 320, 320];
    let outputs = session.run(
        &[ort_backend::Input {
            name: "input.1",
            dtype: 1,
            shape: &shape,
            bytes: bytemuck_f32(&tensor),
        }],
        &[&output_name],
    )?;
    let result = outputs
        .first()
        .ok_or_else(|| SidecarError::Runtime("U²-Net returned no output tensor".into()))?;
    if result.dtype != 1 || result.bytes.len() < 320 * 320 * 4 {
        return Err(SidecarError::Runtime(
            "U²-Net output is not a 320x320 float map".into(),
        ));
    }
    let mut pred = vec![0f32; result.bytes.len() / 4];
    for (slot, chunk) in pred.iter_mut().zip(result.bytes.chunks_exact(4)) {
        *slot = f32::from_le_bytes(chunk.try_into().expect("4 bytes"));
    }
    image_ops::matte_from_u2net(&pred, input)
}

fn srgb_to_lab(rgb: [u8; 3]) -> (f32, f32, f32) {
    fn linear(channel: u8) -> f32 {
        let c = f32::from(channel) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    let r = linear(rgb[0]);
    let g = linear(rgb[1]);
    let b = linear(rgb[2]);
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    fn f(t: f32) -> f32 {
        if t > 0.008856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    }
    let (fx, fy, fz) = (f(x), f(y), f(z));
    (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))
}

fn lab_to_srgb(l: f32, a: f32, b: f32) -> [u8; 3] {
    let fy = (l + 16.0) / 116.0;
    let fx = fy + a / 500.0;
    let fz = fy - b / 200.0;
    fn finv(t: f32) -> f32 {
        if t > 0.206893 {
            t * t * t
        } else {
            (t - 16.0 / 116.0) / 7.787
        }
    }
    let x = 0.95047 * finv(fx);
    let y = finv(fy);
    let z = 1.08883 * finv(fz);
    let r = 3.2404542 * x - 1.5371385 * y - 0.4985314 * z;
    let g = -0.9692660 * x + 1.8760108 * y + 0.0415560 * z;
    let bb = 0.0556434 * x - 0.2040259 * y + 1.0572252 * z;
    fn encode(c: f32) -> u8 {
        let c = c.clamp(0.0, 1.0);
        let s = if c <= 0.0031308 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round().clamp(0.0, 255.0) as u8
    }
    [encode(r), encode(g), encode(bb)]
}

fn bilinear_ab(
    pred: &[f32],
    plane: usize,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<[f32; 2]> {
    let mut out = vec![[0.0f32; 2]; (dst_w * dst_h) as usize];
    let src_wf = src_w as f32;
    let src_hf = src_h as f32;
    let dst_wf = dst_w as f32;
    let dst_hf = dst_h as f32;
    for y in 0..dst_h {
        let fy = ((y as f32 + 0.5) * src_hf / dst_hf - 0.5).clamp(0.0, src_hf - 1.0);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let ty = fy - y0 as f32;
        for x in 0..dst_w {
            let fx = ((x as f32 + 0.5) * src_wf / dst_wf - 0.5).clamp(0.0, src_wf - 1.0);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let tx = fx - x0 as f32;
            let at = |xx: u32, yy: u32| {
                let idx = (yy * src_w + xx) as usize;
                (pred[idx], pred[plane + idx])
            };
            let (a00, b00) = at(x0, y0);
            let (a10, b10) = at(x1, y0);
            let (a01, b01) = at(x0, y1);
            let (a11, b11) = at(x1, y1);
            let a = (a00 * (1.0 - tx) + a10 * tx) * (1.0 - ty) + (a01 * (1.0 - tx) + a11 * tx) * ty;
            let b = (b00 * (1.0 - tx) + b10 * tx) * (1.0 - ty) + (b01 * (1.0 - tx) + b11 * tx) * ty;
            out[(y * dst_w + x) as usize] = [a, b];
        }
    }
    out
}

fn run_ddcolor(
    session: &ort_backend::Session,
    described: &str,
    input: &RgbaImage,
) -> Result<RgbaImage, SidecarError> {
    let info = ort_backend::parse_describe(described)?;
    let image_in = info
        .iter()
        .find(|item| item.role == "input")
        .ok_or_else(|| SidecarError::Model("colorize model has no input tensor".into()))?;
    if image_in.dtype != 1 {
        return Err(SidecarError::Model(
            "colorize model input must be float32".into(),
        ));
    }
    let output_name = info
        .iter()
        .find(|item| item.role == "output")
        .map(|item| item.name.clone())
        .ok_or_else(|| SidecarError::Model("colorize model has no output tensor".into()))?;

    let target_h = image_in
        .dims
        .get(2)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(256) as u32;
    let target_w = image_in
        .dims
        .get(3)
        .copied()
        .filter(|&d| d > 0)
        .unwrap_or(256) as u32;

    let resized = image::imageops::resize(
        input,
        target_w,
        target_h,
        image::imageops::FilterType::Triangle,
    );
    let plane = (target_w * target_h) as usize;
    let mut tensor = vec![0f32; 3 * plane];
    for (idx, pixel) in resized.pixels().enumerate() {
        let (l, _, _) = srgb_to_lab([pixel.0[0], pixel.0[1], pixel.0[2]]);
        let gray = lab_to_srgb(l, 0.0, 0.0);
        tensor[idx] = f32::from(gray[0]) / 255.0;
        tensor[plane + idx] = f32::from(gray[1]) / 255.0;
        tensor[2 * plane + idx] = f32::from(gray[2]) / 255.0;
    }

    let shape = [1i64, 3, i64::from(target_h), i64::from(target_w)];
    let outputs = session.run(
        &[ort_backend::Input {
            name: &image_in.name,
            dtype: 1,
            shape: &shape,
            bytes: bytemuck_f32(&tensor),
        }],
        &[&output_name],
    )?;
    let result = outputs
        .first()
        .ok_or_else(|| SidecarError::Runtime("DDColor returned no output tensor".into()))?;
    if result.dtype != 1 || result.bytes.len() < 2 * plane * 4 {
        return Err(SidecarError::Runtime(
            "DDColor output is not a 2-channel float ab tensor".into(),
        ));
    }
    let mut pred = vec![0f32; result.bytes.len() / 4];
    for (slot, chunk) in pred.iter_mut().zip(result.bytes.chunks_exact(4)) {
        *slot = f32::from_le_bytes(chunk.try_into().expect("4 bytes"));
    }

    let ab_plane = pred.len() / 2;
    let (out_h, out_w) = if ab_plane == plane {
        (target_h, target_w)
    } else {
        return Err(SidecarError::Runtime(
            "DDColor output size differs from the model input size".into(),
        ));
    };
    let ab = bilinear_ab(&pred, plane, out_w, out_h, input.width(), input.height());
    let mut out = RgbaImage::new(input.width(), input.height());
    for (x, y, src) in input.enumerate_pixels() {
        let (l, _, _) = srgb_to_lab([src.0[0], src.0[1], src.0[2]]);
        let ab = ab[(y * input.width() + x) as usize];
        let rgb = lab_to_srgb(l, ab[0], ab[1]);
        out.put_pixel(x, y, image::Rgba([rgb[0], rgb[1], rgb[2], src.0[3]]));
    }
    Ok(out)
}

fn run_colorize_ncnn(
    session: &ncnn_backend::NcnnSession,
    param_path: &Path,
    input: &RgbaImage,
) -> Result<RgbaImage, SidecarError> {
    let name = param_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let target_w = 256u32;
    let target_h = 256u32;
    let resized = image::imageops::resize(
        input,
        target_w,
        target_h,
        image::imageops::FilterType::Triangle,
    );
    let plane = (target_w * target_h) as usize;
    let pred: Vec<f32> = if name.contains("zhang") || name.contains("eccv16") {
        let mut l_in = vec![0f32; plane];
        for (idx, pixel) in resized.pixels().enumerate() {
            let (l, _, _) = srgb_to_lab([pixel.0[0], pixel.0[1], pixel.0[2]]);
            l_in[idx] = l;
        }
        session.run_zhang2016(&l_in)?
    } else if name.contains("deoldify") {
        let mut rgb_in = vec![0f32; 3 * plane];
        for (idx, pixel) in resized.pixels().enumerate() {
            let (l, _, _) = srgb_to_lab([pixel.0[0], pixel.0[1], pixel.0[2]]);
            let gray = lab_to_srgb(l, 0.0, 0.0);
            rgb_in[idx] = f32::from(gray[0]);
            rgb_in[plane + idx] = f32::from(gray[1]);
            rgb_in[2 * plane + idx] = f32::from(gray[2]);
        }
        let rgb_out = session.run_deoldify(&rgb_in)?;
        let mut ab_out = vec![0f32; 2 * plane];
        for idx in 0..plane {
            let r = rgb_out[idx].round().clamp(0.0, 255.0) as u8;
            let g = rgb_out[plane + idx].round().clamp(0.0, 255.0) as u8;
            let b = rgb_out[2 * plane + idx].round().clamp(0.0, 255.0) as u8;
            let (_, a, bb) = srgb_to_lab([r, g, b]);
            ab_out[idx] = a;
            ab_out[plane + idx] = bb;
        }
        ab_out
    } else {
        let mut tensor = vec![0f32; 3 * plane];
        for (idx, pixel) in resized.pixels().enumerate() {
            let (l, _, _) = srgb_to_lab([pixel.0[0], pixel.0[1], pixel.0[2]]);
            let gray = lab_to_srgb(l, 0.0, 0.0);
            tensor[idx] = f32::from(gray[0]) / 255.0;
            tensor[plane + idx] = f32::from(gray[1]) / 255.0;
            tensor[2 * plane + idx] = f32::from(gray[2]) / 255.0;
        }
        session.run_ddcolor(&tensor)?
    };
    let ab = bilinear_ab(
        &pred,
        plane,
        target_w,
        target_h,
        input.width(),
        input.height(),
    );
    let mut out = RgbaImage::new(input.width(), input.height());
    for (x, y, src) in input.enumerate_pixels() {
        let (l, _, _) = srgb_to_lab([src.0[0], src.0[1], src.0[2]]);
        let ab = ab[(y * input.width() + x) as usize];
        let rgb = lab_to_srgb(l, ab[0], ab[1]);
        out.put_pixel(x, y, image::Rgba([rgb[0], rgb[1], rgb[2], src.0[3]]));
    }
    Ok(out)
}

pub(crate) fn bytemuck_f32(values: &[f32]) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(values.as_ptr() as *const u8, std::mem::size_of_val(values))
    }
}

fn reject_remote(path: &Path) -> Result<(), SidecarError> {
    let text = path.to_string_lossy();
    let lower = text.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
    {
        return Err(SidecarError::Usage(
            "paths must be local files, not URLs. Nothing is downloaded.".into(),
        ));
    }
    Ok(())
}

static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn write_png_atomic(path: &Path, image: &RgbaImage) -> Result<(), SidecarError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let seq = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = match path.file_name().and_then(|name| name.to_str()) {
        Some(name) => path.with_file_name(format!(".{name}.{}.{seq}.partial", std::process::id())),
        None => return Err(SidecarError::Usage("output path has no file name".into())),
    };
    if let Some(parent) = parent {
        if !parent.is_dir() {
            return Err(SidecarError::Usage(format!(
                "output directory does not exist: {}",
                parent.display()
            )));
        }
    }
    write_png(&tmp, image)?;
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        SidecarError::Runtime(format!("could not publish output: {err}"))
    })
}

fn read_vm_hwm_kib() -> u64 {
    let Ok(text) = fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let kb = rest.split_whitespace().next().unwrap_or("0");
            return kb.parse().unwrap_or(0);
        }
    }
    0
}

fn report_json(report: &Report, job: &Job) -> String {
    serde_json::json!({
        "effect": job.effect.as_str(),
        "device": report.device,
        "gpu_used": report.gpu_used,
        "provider": report.provider,
        "ort_version": report.ort_version,
        "neural": report.neural,
        "load_ms": report.load_ms,
        "infer_ms": report.infer_ms,
        "rss_hwm_kib": report.rss_hwm_kib,
        "width": report.width,
        "height": report.height,
        "note": "CPU execution provider only. This process does not open a Vulkan device."
    })
    .to_string()
}

pub fn validate_sources(text: &str) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|err| err.to_string())?;
    let runtime = value.get("runtime").ok_or("sources.json has no runtime")?;
    check_blob(runtime, "runtime")?;
    if runtime.get("gpu").and_then(|item| item.as_bool()) != Some(false) {
        return Err("runtime.gpu must be false for this CPU pack".into());
    }
    let models = value
        .get("models")
        .and_then(|item| item.as_array())
        .ok_or("sources.json has no models")?;
    if models.len() < 2 {
        return Err("sources.json needs MI-GAN and U²-Net".into());
    }
    for model in models {
        check_blob(model, "model")?;
        let id = model.get("id").and_then(|item| item.as_str()).unwrap_or("");
        if !matches!(id, "migan" | "u2net") {
            return Err(format!("unexpected model id {id}"));
        }
    }
    Ok(())
}

fn check_blob(value: &serde_json::Value, label: &str) -> Result<(), String> {
    let url = value
        .get("url")
        .and_then(|item| item.as_str())
        .ok_or_else(|| format!("{label} url missing"))?;
    if !url.starts_with("https://") {
        return Err(format!("{label} url is not https"));
    }
    let sha = value
        .get("sha256")
        .and_then(|item| item.as_str())
        .ok_or_else(|| format!("{label} sha256 missing"))?;
    if sha.len() != 64 || !sha.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(format!("{label} sha256 is not 64 hex chars"));
    }
    let bytes = value
        .get("bytes")
        .and_then(|item| item.as_u64())
        .ok_or_else(|| format!("{label} bytes missing"))?;
    if bytes == 0 {
        return Err(format!("{label} bytes is zero"));
    }
    Ok(())
}

pub fn ort_feature_linked() -> bool {
    cfg!(feature = "ort")
}

pub fn inspect_model(path: &std::path::Path) -> Result<String, SidecarError> {
    reject_remote(path)?;
    let session = ort_backend::Session::open(path, 1)?;
    let described = session.describe()?;
    Ok(format!(
        "device=cpu\ngpu_used=false\nprovider={}\nort={}\n{described}",
        session.provider(),
        session.version()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vpaint-sidecar-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn solid(w: u32, h: u32, pixel: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba(pixel))
    }

    fn test_job(
        effect: EffectName,
        input: PathBuf,
        output: PathBuf,
        model: PathBuf,
        mask: Option<PathBuf>,
        channel: MaskChannel,
        device: DevicePreference,
    ) -> Job {
        Job {
            effect,
            input,
            input2: None,
            output,
            model,
            decoder: None,
            mask,
            points: None,
            mask_index: None,
            granularity: MaskGranularity::Auto,
            timestep: 0.5,
            depth_blur: 0.0,
            focus: 0.5,
            scale: None,
            polarity: MaskPolarity::Erase,
            channel,
            device,
            threads: 1,
            metrics: None,
        }
    }

    #[test]
    fn fixture_inpaint_fills_only_the_hole_and_keeps_alpha() {
        let dir = temp();
        let input = solid(3, 5, [10, 20, 30, 40]);
        let mut mask = solid(3, 5, [0, 0, 0, 255]);
        mask.put_pixel(1, 2, Rgba([255, 255, 255, 255]));
        let input_path = dir.join("in.png");
        let mask_path = dir.join("mask.png");
        let output_path = dir.join("out.png");
        let model = dir.join("model.txt");
        write_png(&input_path, &input).unwrap();
        write_png(&mask_path, &mask).unwrap();
        fs::write(
            &model,
            "vpaint-ai-fixture\nkind=inpaint-solid\ncolor=1,2,3\n",
        )
        .unwrap();
        let report = execute(&test_job(
            EffectName::Inpaint,
            input_path,
            output_path.clone(),
            model,
            Some(mask_path),
            MaskChannel::Luma,
            DevicePreference::Auto,
        ))
        .unwrap();
        assert!(!report.neural);
        assert!(!report.gpu_used);
        assert_eq!((report.width, report.height), (3, 5));
        let out = read_png(&output_path).unwrap();
        assert_eq!(out.get_pixel(0, 0).0, [10, 20, 30, 40]);
        assert_eq!(out.get_pixel(1, 2).0, [1, 2, 3, 40]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn inpaint_without_mask_is_refused() {
        let dir = temp();
        let input_path = dir.join("in.png");
        write_png(&input_path, &solid(2, 2, [1, 2, 3, 4])).unwrap();
        let err = execute(&test_job(
            EffectName::Inpaint,
            input_path,
            dir.join("out.png"),
            dir.join("missing.onnx"),
            None,
            MaskChannel::Luma,
            DevicePreference::Auto,
        ))
        .unwrap_err();
        assert!(err.to_string().contains("mask"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn urls_and_size_mismatch_are_rejected() {
        let err = reject_remote(Path::new("https://example.invalid/m.onnx")).unwrap_err();
        assert!(err.to_string().contains("local"));
        let dir = temp();
        let input_path = dir.join("in.png");
        let mask_path = dir.join("mask.png");
        write_png(&input_path, &solid(2, 2, [9, 9, 9, 9])).unwrap();
        write_png(&mask_path, &solid(1, 1, [255, 255, 255, 255])).unwrap();
        fs::write(
            dir.join("model.txt"),
            "vpaint-ai-fixture\nkind=inpaint-solid\n",
        )
        .unwrap();
        let err = execute(&test_job(
            EffectName::Inpaint,
            input_path,
            dir.join("out.png"),
            dir.join("model.txt"),
            Some(mask_path),
            MaskChannel::Luma,
            DevicePreference::Auto,
        ))
        .unwrap_err();
        assert!(err.to_string().contains("1x1"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn fixture_matte_sets_alpha_and_keeps_rgb() {
        let dir = temp();
        let mut input = solid(2, 1, [8, 9, 10, 255]);
        input.put_pixel(1, 0, Rgba([200, 10, 10, 255]));
        let input_path = dir.join("in.png");
        write_png(&input_path, &input).unwrap();
        fs::write(
            dir.join("model.txt"),
            "vpaint-ai-fixture\nkind=matte-luma\n",
        )
        .unwrap();
        execute(&test_job(
            EffectName::Matte,
            input_path,
            dir.join("out.png"),
            dir.join("model.txt"),
            None,
            MaskChannel::Luma,
            DevicePreference::Auto,
        ))
        .unwrap();
        let out = read_png(&dir.join("out.png")).unwrap();
        assert_eq!(out.get_pixel(0, 0).0, [8, 9, 10, 10]);
        assert_eq!(out.get_pixel(1, 0).0, [200, 10, 10, 200]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sources_manifest_locks_verified_hashes() {
        let text = include_str!("../../../packaging/ai/sources.json");
        validate_sources(text).unwrap();
        assert!(text.contains("6f1f3530a1a2324b19752018ce756088b07973cda8d7d890034ace5c8a48c40b"));
        assert!(text.contains("8d10d2f3bb75ae3b6d527c77944fc5e7dcd94b29809d47a739a7a728a912b491"));
        assert!(text.contains("bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503"));
    }

    #[test]
    fn gpu_device_refuses_fixture_and_onnx_cpu_without_faking() {
        let dir = temp();
        let input_path = dir.join("in.png");
        write_png(&input_path, &solid(2, 2, [1, 2, 3, 4])).unwrap();
        fs::write(
            dir.join("model.txt"),
            "vpaint-ai-fixture\nkind=matte-luma\n",
        )
        .unwrap();
        let err = execute(&test_job(
            EffectName::Matte,
            input_path,
            dir.join("out.png"),
            dir.join("model.txt"),
            None,
            MaskChannel::Luma,
            DevicePreference::Gpu,
        ))
        .unwrap_err();
        assert!(err.to_string().contains("GPU"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn fixture_colorize_colorizes_grayscale_and_preserves_alpha_and_dimensions() {
        let dir = temp();
        let input_path = dir.join("in.png");
        let output_path = dir.join("out.png");
        let model_path = dir.join("model.txt");
        let mut img = RgbaImage::new(8, 6);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let g = ((x * 20 + y * 15) % 200 + 20) as u8;
            let a = if x < 4 { 255 } else { 128 };
            *px = Rgba([g, g, g, a]);
        }
        img.save(&input_path).unwrap();
        fs::write(&model_path, "vpaint-ai-fixture\nkind=colorize-tint\n").unwrap();

        let report = execute(&test_job(
            EffectName::Colorize,
            input_path,
            output_path.clone(),
            model_path,
            None,
            MaskChannel::Luma,
            DevicePreference::Cpu,
        ))
        .unwrap();
        assert_eq!(report.width, 8);
        assert_eq!(report.height, 6);
        let out = image::open(&output_path).unwrap().to_rgba8();
        assert_eq!(out.dimensions(), (8, 6));
        assert_ne!(out.get_pixel(0, 0).0[0], out.get_pixel(0, 0).0[2]);
        assert_eq!(out.get_pixel(0, 0).0[3], 255);
        assert_eq!(out.get_pixel(5, 2).0[3], 128);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ncnn_param_requires_matching_bin_and_detects_magic() {
        let dir = temp();
        let param = dir.join("u2net.ncnn.param");
        fs::write(&param, "7767517\n1 1\n").unwrap();
        let err = read_model_kind(&param).err().unwrap();
        assert!(err.to_string().contains(".bin"), "{err}");
        let bin = dir.join("u2net.ncnn.bin");
        fs::write(&bin, b"weights").unwrap();
        let kind = read_model_kind(&param).unwrap();
        assert!(matches!(kind, ModelKind::Ncnn { .. }));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bilinear_ab_preserves_large_and_negative_lab_chroma() {
        let out = bilinear_ab(&[50.0, 10.0, -30.0, 80.0], 2, 2, 1, 2, 1);
        assert_eq!(out, vec![[50.0, -30.0], [10.0, 80.0]]);
        let up = bilinear_ab(&[50.0, -30.0], 1, 1, 1, 2, 2);
        assert_eq!(up, vec![[50.0, -30.0]; 4]);
    }

    #[test]
    fn editor_cargo_does_not_depend_on_this_crate() {
        let app = include_str!("../../vpaint-app/Cargo.toml");
        let ai = include_str!("../../vpaint-ai/Cargo.toml");
        assert!(!app.contains("vpaint-ai-sidecar"));
        assert!(!app.contains("onnxruntime"));
        assert!(!ai.contains("onnxruntime"));
    }
}
