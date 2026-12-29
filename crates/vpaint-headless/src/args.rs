//! Command-line parsing for `vpaint --headless`.
//!
//! The parser is pure (no filesystem access) so it can be unit-tested without
//! images or a GPU. Effect JSON and recipe files are validated later by
//! [`crate::recipe`], which keeps syntax errors (exit code 2) separate from IO
//! failures (exit code 1).

use std::path::PathBuf;

use crate::HeadlessError;

/// Compute device requested with `--device`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Device {
    /// Use a headless GPU engine if one can be created, else the CPU.
    #[default]
    Auto,
    /// Require a headless GPU engine (exit code 3 if unavailable).
    Gpu,
    /// Never create a GPU engine.
    Cpu,
}

impl Device {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }
}

/// Report format requested with `--report`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportFormat {
    /// Human-readable report on stderr.
    Text,
    /// Machine-readable JSON report on stdout.
    Json,
}

/// Where the effect chain comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectSource {
    /// `--recipe <file.json>`.
    Recipe(PathBuf),
    /// `--workflow <id-or-name>` (saved Workchain from the workflows directory).
    Workflow(String),
    /// One or more `--effect <json>` values, in argument order.
    Inline(Vec<String>),
}

/// Default timeout for each AI sidecar step, in seconds.
pub const DEFAULT_AI_TIMEOUT_SECS: u64 = 300;

/// Fully parsed headless invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadlessArgs {
    pub input: PathBuf,
    pub output: PathBuf,
    pub effects: EffectSource,
    pub mask: Option<PathBuf>,
    pub device: Device,
    pub overwrite: bool,
    pub report: Option<ReportFormat>,
    pub ai_timeout_secs: u64,
}

/// Result of parsing: either a run request or a help request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeadlessCommand {
    Run(HeadlessArgs),
    Help,
}

/// Usage text for `vpaint --headless --help`.
pub const USAGE: &str = "\
Usage: vpaint --headless --input <image> --output <image>
              (--recipe <file.json> | --workflow <id-or-name> | --effect <json> [--effect <json> ...])
              [--mask <mask.png>] [--device auto|gpu|cpu] [--ai-timeout <secs>]
              [--overwrite] [--report text|json]

Applies classical vpaint effects (EffectSpec) and installed AI sidecar effects
to one image without a window, display server or running editor instance.

  --input <image>       source image (PNG/JPEG/WebP/BMP/TGA/TIFF/QOI/DDS/...)
  --output <image>      destination; format from the extension; written atomically
  --recipe <file>       JSON recipe: {\"version\": 1, \"effects\": [ ... ]}
  --workflow <id|name>  saved Workchain ID or name from the workflows directory
  --effect <json>       one EffectSpec or AI step as JSON, repeatable, in order:
                        e.g. --effect '\"invert\"'
                             --effect '{\"gaussian_blur\":{\"radius\":2.0}}'
                             --effect '{\"ai\":{\"effect\":\"upscale\",\"model\":\"realesrgan-x4v3\"}}'
  --mask <image>        soft selection mask (alpha, or luma if fully opaque)
  --device <dev>        auto (default), gpu (fail if unavailable), cpu
  --ai-timeout <secs>   per-step timeout for AI sidecar effects (default: 300)
  --overwrite           allow --output to be the same file as --input
  --report <fmt>        text (detailed report on stderr) or json (JSON on stdout)
  -h, --help            show this help

A concise success summary with total elapsed time is always printed to stderr.
Exit codes: 0 success, 1 input/output/effect/AI failure,
            2 usage/recipe/effect argument error, 3 GPU required but unavailable.
See docs/HEADLESS.md for the recipe schema, classical effects, and AI effects.";

fn usage(message: impl Into<String>) -> HeadlessError {
    HeadlessError::Usage(message.into())
}

/// Parses the arguments that follow (or surround) `--headless`.
///
/// `args` must not contain the `--headless` token itself. Both `--flag value`
/// and `--flag=value` forms are accepted.
pub fn parse_args<I, S>(args: I) -> Result<HeadlessCommand, HeadlessError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args: Vec<String> = args.into_iter().map(Into::into).collect();
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut recipe: Option<PathBuf> = None;
    let mut workflow: Option<String> = None;
    let mut effects: Vec<String> = Vec::new();
    let mut mask: Option<PathBuf> = None;
    let mut device: Option<Device> = None;
    let mut overwrite = false;
    let mut report: Option<ReportFormat> = None;
    let mut ai_timeout_secs: Option<u64> = None;

    let mut index = 0usize;
    while index < args.len() {
        let raw = args[index].as_str();
        let (flag, inline_value) = match raw.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (raw, None),
        };
        // Fetches the flag's value: `--flag=value` or the next argument. A
        // following `--option` is not taken as a value so `--effect --mask x`
        // reports the missing effect instead of parsing `--mask` as JSON.
        let mut take_value = |name: &str| -> Result<String, HeadlessError> {
            if let Some(value) = inline_value.clone() {
                if value.is_empty() {
                    return Err(usage(format!("{name} expects a value")));
                }
                return Ok(value);
            }
            match args.get(index + 1) {
                Some(next) if !next.starts_with("--") && !next.is_empty() => {
                    index += 1;
                    Ok(next.clone())
                }
                _ => Err(usage(format!("{name} expects a value"))),
            }
        };
        match flag {
            "-h" | "--help" if inline_value.is_none() => return Ok(HeadlessCommand::Help),
            "--input" => set_once(&mut input, "--input", PathBuf::from(take_value("--input")?))?,
            "--output" => set_once(
                &mut output,
                "--output",
                PathBuf::from(take_value("--output")?),
            )?,
            "--recipe" => set_once(
                &mut recipe,
                "--recipe",
                PathBuf::from(take_value("--recipe")?),
            )?,
            "--workflow" => set_once(&mut workflow, "--workflow", take_value("--workflow")?)?,
            "--effect" => effects.push(take_value("--effect")?),
            "--mask" => set_once(&mut mask, "--mask", PathBuf::from(take_value("--mask")?))?,
            "--device" => {
                let value = take_value("--device")?;
                let parsed = match value.as_str() {
                    "auto" => Device::Auto,
                    "gpu" => Device::Gpu,
                    "cpu" => Device::Cpu,
                    other => {
                        return Err(usage(format!(
                            "--device must be auto, gpu or cpu (got `{other}`)"
                        )));
                    }
                };
                set_once(&mut device, "--device", parsed)?;
            }
            "--ai-timeout" => {
                let value = take_value("--ai-timeout")?;
                let parsed: u64 = value.parse().map_err(|_| {
                    usage(format!(
                        "--ai-timeout must be a positive integer number of seconds (got `{value}`)"
                    ))
                })?;
                if parsed == 0 {
                    return Err(usage("--ai-timeout must be at least 1 second (got `0`)"));
                }
                set_once(&mut ai_timeout_secs, "--ai-timeout", parsed)?;
            }
            "--report" => {
                let value = take_value("--report")?;
                let parsed = match value.as_str() {
                    "text" => ReportFormat::Text,
                    "json" => ReportFormat::Json,
                    other => {
                        return Err(usage(format!(
                            "--report must be text or json (got `{other}`)"
                        )));
                    }
                };
                set_once(&mut report, "--report", parsed)?;
            }
            "--overwrite" if inline_value.is_none() => {
                if overwrite {
                    return Err(usage("--overwrite given more than once"));
                }
                overwrite = true;
            }
            "--headless" => return Err(usage("--headless given more than once")),
            "--thumbnail" => {
                return Err(usage("--headless cannot be combined with --thumbnail"));
            }
            "--portable" | "--no-detach" | "--session-socket" | "--session-id" | "--clip-id" => {
                return Err(usage(format!(
                    "{flag} is a GUI option and cannot be combined with --headless"
                )));
            }
            other if other.starts_with('-') && other != "-" => {
                return Err(usage(format!(
                    "unknown headless option `{other}`; run `vpaint --headless --help` for valid options"
                )));
            }
            path => {
                return Err(usage(format!(
                    "unexpected argument `{path}`: --headless does not open GUI paths; \
                     use --input <image>"
                )));
            }
        }
        index += 1;
    }

    let input = input.ok_or_else(|| usage("--input <image> is required"))?;
    let output = output.ok_or_else(|| usage("--output <image> is required"))?;
    let source_count = usize::from(recipe.is_some())
        + usize::from(workflow.is_some())
        + usize::from(!effects.is_empty());
    let effects = match source_count {
        0 => {
            return Err(usage(
                "at least one effect is required: use --recipe <file.json>, --workflow <id-or-name>, or --effect <json>",
            ));
        }
        1 => {
            if let Some(path) = recipe {
                EffectSource::Recipe(path)
            } else if let Some(wf) = workflow {
                EffectSource::Workflow(wf)
            } else {
                EffectSource::Inline(effects)
            }
        }
        _ => {
            return Err(usage(
                "--recipe, --workflow, and --effect are mutually exclusive; pass only one",
            ));
        }
    };
    Ok(HeadlessCommand::Run(HeadlessArgs {
        input,
        output,
        effects,
        mask,
        device: device.unwrap_or_default(),
        overwrite,
        report,
        ai_timeout_secs: ai_timeout_secs.unwrap_or(DEFAULT_AI_TIMEOUT_SECS),
    }))
}

fn set_once<T>(slot: &mut Option<T>, name: &str, value: T) -> Result<(), HeadlessError> {
    if slot.is_some() {
        return Err(usage(format!("{name} given more than once")));
    }
    *slot = Some(value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(list: &[&str]) -> Result<HeadlessArgs, HeadlessError> {
        match parse_args(list.iter().copied())? {
            HeadlessCommand::Run(args) => Ok(args),
            HeadlessCommand::Help => panic!("unexpected help"),
        }
    }

    fn usage_message(list: &[&str]) -> String {
        match run(list) {
            Err(HeadlessError::Usage(message)) => message,
            other => panic!("expected usage error for {list:?}, got {other:?}"),
        }
    }

    #[test]
    fn parses_minimal_recipe_invocation_with_defaults() {
        let args = run(&[
            "--input", "in.png", "--output", "out.png", "--recipe", "r.json",
        ])
        .unwrap();
        assert_eq!(args.input, PathBuf::from("in.png"));
        assert_eq!(args.output, PathBuf::from("out.png"));
        assert_eq!(args.effects, EffectSource::Recipe(PathBuf::from("r.json")));
        assert_eq!(args.device, Device::Auto);
        assert_eq!(args.mask, None);
        assert!(!args.overwrite);
        assert_eq!(args.report, None);
    }

    #[test]
    fn repeated_effects_preserve_argument_order() {
        let args = run(&[
            "--effect",
            "\"invert\"",
            "--input",
            "a.png",
            "--effect={\"gaussian_blur\":{\"radius\":2.0}}",
            "--output",
            "b.png",
            "--effect",
            "\"sepia\"",
        ])
        .unwrap();
        assert_eq!(
            args.effects,
            EffectSource::Inline(vec![
                "\"invert\"".to_owned(),
                "{\"gaussian_blur\":{\"radius\":2.0}}".to_owned(),
                "\"sepia\"".to_owned(),
            ])
        );
    }

    #[test]
    fn parses_all_options() {
        let args = run(&[
            "--input=in.png",
            "--output",
            "out.webp",
            "--effect",
            "\"invert\"",
            "--mask",
            "m.png",
            "--device",
            "gpu",
            "--overwrite",
            "--report",
            "json",
        ])
        .unwrap();
        assert_eq!(args.mask, Some(PathBuf::from("m.png")));
        assert_eq!(args.device, Device::Gpu);
        assert!(args.overwrite);
        assert_eq!(args.report, Some(ReportFormat::Json));
        assert_eq!(
            run(&[
                "--input", "a", "--output", "b", "--effect", "1", "--device", "cpu"
            ])
            .unwrap()
            .device,
            Device::Cpu
        );
    }

    #[test]
    fn help_is_recognised() {
        assert_eq!(parse_args(["--help"]).unwrap(), HeadlessCommand::Help);
        assert_eq!(
            parse_args(["--input", "a.png", "-h"]).unwrap(),
            HeadlessCommand::Help
        );
    }

    #[test]
    fn missing_input_or_output_is_a_usage_error() {
        assert!(
            usage_message(&["--output", "o.png", "--effect", "\"invert\""]).contains("--input")
        );
        assert!(
            usage_message(&["--input", "i.png", "--effect", "\"invert\""]).contains("--output")
        );
    }

    #[test]
    fn effect_and_recipe_conflict_and_at_least_one_effect_is_required() {
        let message = usage_message(&[
            "--input",
            "i.png",
            "--output",
            "o.png",
            "--recipe",
            "r.json",
            "--effect",
            "\"invert\"",
        ]);
        assert!(message.contains("mutually exclusive"), "{message}");
        let message = usage_message(&["--input", "i.png", "--output", "o.png"]);
        assert!(message.contains("at least one effect"), "{message}");
    }

    #[test]
    fn flags_without_values_are_rejected() {
        for list in [
            &["--input", "i.png", "--output", "o.png", "--effect"][..],
            &[
                "--input", "i.png", "--output", "o.png", "--effect", "--mask", "m.png",
            ][..],
            &["--input", "i.png", "--output", "o.png", "--effect="][..],
            &["--input"][..],
            &["--input", "i.png", "--output", "o.png", "--recipe"][..],
            &[
                "--input",
                "i.png",
                "--output",
                "o.png",
                "--effect",
                "\"invert\"",
                "--mask",
            ][..],
        ] {
            let message = usage_message(list);
            assert!(message.contains("expects a value"), "{list:?}: {message}");
        }
    }

    #[test]
    fn cross_mode_and_gui_arguments_conflict() {
        let base = [
            "--input",
            "i.png",
            "--output",
            "o.png",
            "--effect",
            "\"invert\"",
        ];
        let with = |extra: &[&str]| {
            let mut list = base.to_vec();
            list.extend_from_slice(extra);
            usage_message(&list)
        };
        assert!(with(&["--thumbnail", "a", "b", "64"]).contains("--thumbnail"));
        assert!(with(&["picture.png"]).contains("GUI paths"));
        assert!(with(&["--portable"]).contains("GUI option"));
        assert!(with(&["--no-detach"]).contains("GUI option"));
        assert!(with(&["--session-socket", "/tmp/s"]).contains("GUI option"));
        assert!(with(&["--session-id", "1"]).contains("GUI option"));
        assert!(with(&["--clip-id", "2"]).contains("GUI option"));
        assert!(with(&["--headless"]).contains("more than once"));
        assert!(with(&["--wat"]).contains("unknown"));
    }

    #[test]
    fn duplicate_and_invalid_values_are_rejected() {
        let base = [
            "--input",
            "i.png",
            "--output",
            "o.png",
            "--effect",
            "\"invert\"",
        ];
        let with = |extra: &[&str]| {
            let mut list = base.to_vec();
            list.extend_from_slice(extra);
            usage_message(&list)
        };
        assert!(with(&["--input", "x.png"]).contains("more than once"));
        assert!(with(&["--output", "x.png"]).contains("more than once"));
        assert!(with(&["--mask", "a.png", "--mask", "b.png"]).contains("more than once"));
        assert!(with(&["--device", "tpu"]).contains("auto, gpu or cpu"));
        assert!(with(&["--report", "xml"]).contains("text or json"));
        assert!(with(&["--overwrite", "--overwrite"]).contains("more than once"));
        assert!(with(&["--ai-timeout", "0"]).contains("at least 1"));
        assert!(with(&["--ai-timeout", "abc"]).contains("--ai-timeout"));
        assert!(with(&["--ai-timeout", "10", "--ai-timeout", "20"]).contains("more than once"));
        let parsed = run(&[
            "--input",
            "i.png",
            "--output",
            "o.png",
            "--effect",
            "\"invert\"",
            "--ai-timeout",
            "45",
        ])
        .unwrap();
        assert_eq!(parsed.ai_timeout_secs, 45);
    }

    #[test]
    fn parses_workflow_flag_and_enforces_mutual_exclusion() {
        let args = run(&[
            "--input",
            "i.png",
            "--output",
            "o.png",
            "--workflow",
            "anime_cutout",
        ])
        .unwrap();
        assert_eq!(
            args.effects,
            EffectSource::Workflow("anime_cutout".to_owned())
        );

        let args_eq = run(&[
            "--input",
            "i.png",
            "--output",
            "o.png",
            "--workflow=My Chain",
        ])
        .unwrap();
        assert_eq!(
            args_eq.effects,
            EffectSource::Workflow("My Chain".to_owned())
        );

        assert!(
            usage_message(&[
                "--input",
                "i.png",
                "--output",
                "o.png",
                "--workflow",
                "w",
                "--recipe",
                "r.json",
            ])
            .contains("mutually exclusive")
        );
        assert!(
            usage_message(&[
                "--input",
                "i.png",
                "--output",
                "o.png",
                "--workflow",
                "w",
                "--effect",
                "\"invert\"",
            ])
            .contains("mutually exclusive")
        );
        assert!(
            usage_message(&[
                "--input",
                "i.png",
                "--output",
                "o.png",
                "--workflow",
                "a",
                "--workflow",
                "b",
            ])
            .contains("more than once")
        );
        assert!(
            usage_message(&["--input", "i.png", "--output", "o.png", "--workflow"])
                .contains("expects a value")
        );
        assert!(USAGE.contains("--workflow"));
    }
}
