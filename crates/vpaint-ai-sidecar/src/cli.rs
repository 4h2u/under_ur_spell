use std::path::PathBuf;

use crate::Job;
use crate::image_ops::{MaskChannel, MaskPolarity};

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
}

impl EffectName {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inpaint => "inpaint",
            Self::Matte => "matte",
            Self::Colorize => "colorize",
        }
    }

    fn parse(text: &str) -> Result<Self, CliError> {
        match text {
            "inpaint" => Ok(Self::Inpaint),
            "matte" => Ok(Self::Matte),
            "colorize" => Ok(Self::Colorize),
            other => Err(CliError(format!(
                "unknown effect {other}; expected inpaint, matte, or colorize"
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub job: Option<Job>,
    pub inspect: bool,
    pub version: bool,
    pub licenses: bool,
    pub help: bool,
    pub timeout: u64,
    pub model_only: Option<PathBuf>,
}

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, CliError> {
    let mut effect = None;
    let mut input = None;
    let mut output = None;
    let mut model = None;
    let mut mask = None;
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
            "--effect" => effect = Some(EffectName::parse(&value("--effect", &mut iter)?)?),
            "--input" => input = Some(PathBuf::from(value("--input", &mut iter)?)),
            "--output" => output = Some(PathBuf::from(value("--output", &mut iter)?)),
            "--model" => model = Some(PathBuf::from(value("--model", &mut iter)?)),
            "--mask" => mask = Some(PathBuf::from(value("--mask", &mut iter)?)),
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
        });
    }
    let model = model.ok_or_else(|| CliError("missing --model".into()))?;
    if inspect {
        return Ok(Args {
            job: None,
            inspect: true,
            version: false,
            licenses: false,
            help: false,
            timeout,
            model_only: Some(model),
        });
    }
    let effect = effect.ok_or_else(|| CliError("missing --effect".into()))?;
    let input = input.ok_or_else(|| CliError("missing --input".into()))?;
    let output = output.ok_or_else(|| CliError("missing --output".into()))?;
    Ok(Args {
        job: Some(Job {
            effect,
            input,
            output,
            model,
            mask,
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
    })
}

pub fn help_text() -> &'static str {
    "vpaint-ai-sidecar — external CPU ONNX process for vpaint AI effects.\n\
     Not linked into the editor. Does not download weights. Does not use the GPU.\n\
     \n\
     vpaint-ai-sidecar --effect inpaint|matte|colorize --input <png> --output <png> \\\n\
         --model <local model> [--mask <png>] [--mask-polarity erase|known] \\\n\
         [--mask-channel luma|alpha|auto] [--threads N] [--timeout SEC]\n\
     \n\
     inpaint requires --mask. Non-zero coverage is the region to erase unless\n\
     --mask-polarity known (official MI-GAN: 255 = keep). matte ignores --mask\n\
     and writes a same-size RGBA PNG: original RGB, alpha = subject matte.\n\
     A missing program or model is an error. Nothing is fetched at runtime.\n"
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
    fn rejects_shell_fragments() {
        let err = parse_args(["--effect".into(), "inpaint;rm".into()]).unwrap_err();
        assert!(err.to_string().contains("unknown effect"));
        let err = parse_args(["sh".into(), "-c".into()]).unwrap_err();
        assert!(err.to_string().contains("shell"));
    }
}
