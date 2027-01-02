use std::path::PathBuf;

use crate::Job;
use crate::image_ops::{MaskChannel, MaskPolarity};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MaskGranularity {
    #[default]
    Auto,
    Small,
    Medium,
    Large,
}

impl MaskGranularity {
    pub fn parse(text: &str) -> Result<Self, CliError> {
        match text.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "small" | "detail" | "part" => Ok(Self::Small),
            "medium" => Ok(Self::Medium),
            "large" | "whole" | "object" => Ok(Self::Large),
            other => Err(CliError(format!(
                "unknown granularity {other}; expected auto, small, medium, or large"
            ))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevicePreference {
    Auto,
    Gpu,
    Cpu,
}

impl DevicePreference {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }

    fn parse(text: &str) -> Result<Self, CliError> {
        match text {
            "auto" => Ok(Self::Auto),
            "gpu" => Ok(Self::Gpu),
            "cpu" => Ok(Self::Cpu),
            other => Err(CliError(format!(
                "unknown device {other}; expected auto, gpu, or cpu"
            ))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectName {
    Inpaint,
    Matte,
    Colorize,
    Upscale,
    Segment,
    LineArt,
    Depth,
    Deblur,
    FaceRestore,
    Interpolate,
}

impl EffectName {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inpaint => "inpaint",
            Self::Matte => "matte",
            Self::Colorize => "colorize",
            Self::Upscale => "upscale",
            Self::Segment => "segment",
            Self::LineArt => "lineart",
            Self::Depth => "depth",
            Self::Deblur => "deblur",
            Self::FaceRestore => "face-restore",
            Self::Interpolate => "interpolate",
        }
    }

    fn parse(text: &str) -> Result<Self, CliError> {
        match text {
            "inpaint" => Ok(Self::Inpaint),
            "matte" => Ok(Self::Matte),
            "colorize" => Ok(Self::Colorize),
            "upscale" => Ok(Self::Upscale),
            "segment" => Ok(Self::Segment),
            "lineart" => Ok(Self::LineArt),
            "depth" => Ok(Self::Depth),
            "deblur" => Ok(Self::Deblur),
            "face-restore" => Ok(Self::FaceRestore),
            "interpolate" => Ok(Self::Interpolate),
            other => Err(CliError(format!(
                "unknown effect {other}; expected inpaint, matte, colorize, upscale, segment, lineart, depth, deblur, face-restore, or interpolate"
            ))),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct CliError(pub String);

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub job: Option<Job>,
    pub inspect: bool,
    pub version: bool,
    pub licenses: bool,
    pub help: bool,
    pub timeout: u64,
    pub model_only: Option<PathBuf>,
    pub interactive_segment: bool,
    pub decoder_only: Option<PathBuf>,
    pub device_only: DevicePreference,
    pub threads_only: i32,
}

fn parse_clamped_f32(flag: &str, raw: &str, min: f32, max: f32) -> Result<f32, CliError> {
    let val: f32 = raw
        .parse()
        .map_err(|_| CliError(format!("{flag} must be a number")))?;
    if !val.is_finite() {
        return Err(CliError(format!("{flag} must be a finite number")));
    }
    Ok(val.clamp(min, max))
}

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, CliError> {
    let mut effect = None;
    let mut input = None;
    let mut input2 = None;
    let mut output = None;
    let mut model = None;
    let mut decoder = None;
    let mut mask = None;
    let mut points = None;
    let mut mask_index: Option<usize> = None;
    let mut granularity = MaskGranularity::Auto;
    let mut interactive_segment = false;
    let mut timestep = 0.5f32;
    let mut depth_blur = 0.0f32;
    let mut focus = 0.5f32;
    let mut scale = None;
    let mut polarity = MaskPolarity::Erase;
    let mut channel = MaskChannel::Auto;
    let mut device = DevicePreference::Auto;
    let mut threads = 8i32;
    let mut timeout = 110u64;
    let mut metrics = None;
    let mut inspect = false;
    let mut version = false;
    let mut licenses = false;
    let mut help = false;
    let mut iter = args.into_iter().collect::<Vec<_>>().into_iter();
    while let Some(arg) = iter.next() {
        let value = |name: &str, iter: &mut std::vec::IntoIter<String>| {
            iter.next()
                .ok_or_else(|| CliError(format!("{name} is missing its value")))
        };
        match arg.as_str() {
            "--help" | "-h" => help = true,
            "--version" => version = true,
            "--licenses" => licenses = true,
            "--inspect" => inspect = true,
            "--interactive-segment" => interactive_segment = true,
            "--mask-index" => {
                let parsed: usize = value("--mask-index", &mut iter)?
                    .parse()
                    .map_err(|_| CliError("--mask-index must be a non-negative integer".into()))?;
                mask_index = Some(parsed);
            }
            "--granularity" => {
                granularity = MaskGranularity::parse(&value("--granularity", &mut iter)?)?;
            }
            "--effect" => effect = Some(EffectName::parse(&value("--effect", &mut iter)?)?),
            "--input" => input = Some(PathBuf::from(value("--input", &mut iter)?)),
            "--input2" => input2 = Some(PathBuf::from(value("--input2", &mut iter)?)),
            "--output" => output = Some(PathBuf::from(value("--output", &mut iter)?)),
            "--model" => model = Some(PathBuf::from(value("--model", &mut iter)?)),
            "--decoder" => decoder = Some(PathBuf::from(value("--decoder", &mut iter)?)),
            "--mask" => mask = Some(PathBuf::from(value("--mask", &mut iter)?)),
            "--points" => points = Some(value("--points", &mut iter)?),
            "--timestep" => {
                timestep =
                    parse_clamped_f32("--timestep", &value("--timestep", &mut iter)?, 0.0, 1.0)?;
            }
            "--depth-blur" => {
                depth_blur = parse_clamped_f32(
                    "--depth-blur",
                    &value("--depth-blur", &mut iter)?,
                    0.0,
                    64.0,
                )?;
            }
            "--focus" => {
                focus = parse_clamped_f32("--focus", &value("--focus", &mut iter)?, 0.0, 1.0)?;
            }
            "--scale" => {
                let parsed: u32 = value("--scale", &mut iter)?
                    .parse()
                    .map_err(|_| CliError("--scale must be 2 or 4".into()))?;
                if parsed != 2 && parsed != 4 {
                    return Err(CliError("--scale must be 2 or 4".into()));
                }
                scale = Some(parsed);
            }
            "--device" => device = DevicePreference::parse(&value("--device", &mut iter)?)?,
            "--mask-polarity" => {
                polarity = match value("--mask-polarity", &mut iter)?.as_str() {
                    "erase" => MaskPolarity::Erase,
                    "known" => MaskPolarity::Known,
                    other => {
                        return Err(CliError(format!(
                            "unknown mask polarity {other}; expected erase or known"
                        )));
                    }
                }
            }
            "--mask-channel" => {
                channel = match value("--mask-channel", &mut iter)?.as_str() {
                    "luma" => MaskChannel::Luma,
                    "alpha" => MaskChannel::Alpha,
                    "auto" => MaskChannel::Auto,
                    other => {
                        return Err(CliError(format!(
                            "unknown mask channel {other}; expected luma, alpha or auto"
                        )));
                    }
                }
            }
            "--threads" => {
                threads = value("--threads", &mut iter)?
                    .parse()
                    .map_err(|_| CliError("threads must be a number".into()))?;
                if !(1..=64).contains(&threads) {
                    return Err(CliError("threads must be 1..=64".into()));
                }
            }
            "--timeout" => {
                timeout = value("--timeout", &mut iter)?
                    .parse()
                    .map_err(|_| CliError("timeout must be seconds".into()))?;
                if timeout == 0 {
                    return Err(CliError("timeout must be non-zero".into()));
                }
            }
            "--metrics" => metrics = Some(PathBuf::from(value("--metrics", &mut iter)?)),
            other => {
                return Err(CliError(format!(
                    "unknown argument {other}. This program does not run a shell."
                )));
            }
        }
    }
    if help || version || licenses {
        return Ok(Args {
            job: None,
            inspect,
            version,
            licenses,
            help,
            timeout,
            model_only: model,
            interactive_segment: false,
            decoder_only: decoder,
            device_only: device,
            threads_only: threads,
        });
    }
    let model = model.ok_or_else(|| CliError("missing --model".into()))?;
    if interactive_segment {
        let decoder = decoder
            .ok_or_else(|| CliError("--interactive-segment requires --decoder".into()))?;
        return Ok(Args {
            job: None,
            inspect: false,
            version: false,
            licenses: false,
            help: false,
            timeout,
            model_only: Some(model),
            interactive_segment: true,
            decoder_only: Some(decoder),
            device_only: device,
            threads_only: threads,
        });
    }
    if inspect {
        return Ok(Args {
            job: None,
            inspect: true,
            version: false,
            licenses: false,
            help: false,
            timeout,
            model_only: Some(model),
            interactive_segment: false,
            decoder_only: decoder,
            device_only: device,
            threads_only: threads,
        });
    }
    let effect = effect.ok_or_else(|| CliError("missing --effect".into()))?;
    let input = input.ok_or_else(|| CliError("missing --input".into()))?;
    let output = output.ok_or_else(|| CliError("missing --output".into()))?;
    Ok(Args {
        job: Some(Job {
            effect,
            input,
            input2,
            output,
            model,
            decoder,
            mask,
            points,
            mask_index,
            granularity,
            timestep,
            depth_blur,
            focus,
            scale,
            polarity,
            channel,
            device,
            threads,
            metrics,
        }),
        inspect: false,
        version: false,
        licenses: false,
        help: false,
        timeout,
        model_only: None,
        interactive_segment: false,
        decoder_only: None,
        device_only: device,
        threads_only: threads,
    })
}

pub fn help_text() -> &'static str {
    "vpaint-ai-sidecar — external CPU ONNX process for vpaint AI effects.\n\
     Not linked into the editor. Does not download weights. Does not use the GPU.\n\
     \n\
     vpaint-ai-sidecar --effect inpaint|matte|colorize|upscale|segment|lineart|depth|deblur|face-restore|interpolate \\\n\
         --input <png> --output <png> --model <local model> \\\n\
         [--input2 <png>] [--decoder <local model>] [--mask <png>] [--points <x,y,label;...>] \\\n\
         [--mask-index N] [--timestep 0..1] [--depth-blur 0..64] [--focus 0..1] [--scale 2|4] \\\n\
         [--mask-polarity erase|known] [--mask-channel luma|alpha|auto] \\\n\
         [--device auto|gpu|cpu] [--threads N] [--timeout SEC] [--metrics <json>]\n\
     \n\
     vpaint-ai-sidecar --interactive-segment --model <encoder> --decoder <decoder> \\\n\
         [--device auto|gpu|cpu] [--threads N]\n\
     \n\
     inpaint requires --mask. Non-zero coverage is the region to erase unless\n\
     --mask-polarity known (official MI-GAN: 255 = keep). matte ignores --mask\n\
     and writes a same-size RGBA PNG: original RGB, alpha = subject matte.\n\
     segment requires --decoder and --points. interpolate requires --input2.\n\
     upscale writes (width*scale)x(height*scale). A missing program or model is\n\
     an error. Nothing is fetched at runtime.\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_editor_argv_contract() {
        let args = parse_args([
            "--effect".into(),
            "matte".into(),
            "--input".into(),
            "in.png".into(),
            "--output".into(),
            "out.png".into(),
            "--model".into(),
            "model.bin".into(),
        ])
        .unwrap();
        let job = args.job.unwrap();
        assert_eq!(job.effect, EffectName::Matte);
        assert!(job.mask.is_none());
        assert_eq!(args.timeout, 110);
    }

    #[test]
    fn parses_interactive_segment_and_mask_index() {
        let args = parse_args([
            "--interactive-segment".into(),
            "--model".into(),
            "enc.onnx".into(),
            "--decoder".into(),
            "dec.onnx".into(),
            "--threads".into(),
            "4".into(),
        ])
        .unwrap();
        assert!(args.interactive_segment);
        assert_eq!(args.model_only.unwrap(), PathBuf::from("enc.onnx"));
        assert_eq!(args.decoder_only.unwrap(), PathBuf::from("dec.onnx"));
        assert_eq!(args.threads_only, 4);

        let err = parse_args([
            "--interactive-segment".into(),
            "--model".into(),
            "enc.onnx".into(),
        ])
        .unwrap_err();
        assert!(err.to_string().contains("--decoder"));

        let seg = parse_args([
            "--effect".into(),
            "segment".into(),
            "--input".into(),
            "in.png".into(),
            "--output".into(),
            "out.png".into(),
            "--model".into(),
            "enc.onnx".into(),
            "--decoder".into(),
            "dec.onnx".into(),
            "--points".into(),
            "10,12,1".into(),
            "--mask-index".into(),
            "2".into(),
        ])
        .unwrap();
        assert_eq!(seg.job.unwrap().mask_index, Some(2));
    }

    #[test]
    fn rejects_shell_fragments() {
        let err = parse_args(["--effect".into(), "inpaint;rm".into()]).unwrap_err();
        assert!(err.to_string().contains("unknown effect"));
        let err = parse_args(["sh".into(), "-c".into()]).unwrap_err();
        assert!(err.to_string().contains("shell"));
    }
}
