//! One-shot invocation of the installed AI sidecar for an image surface.
//!
//! This is the single implementation shared by the editor (`vpaint-app`'s
//! Object Eraser, Remove Background, Super-Resolution, Smart Select, Line-Art,
//! Depth, Deblur, Face Restore and Frame Interpolation dialogs) and by
//! `vpaint --headless`. It builds the argument vector, writes the temporary
//! PNG inputs, spawns the program (never a shell), enforces the timeout
//! (killing the child), loads the output and removes every temporary file.
//!
//! Nothing here downloads anything or opens a GPU device; the sidecar process
//! picks its own device from `--device gpu|cpu|auto`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use vpaint_core::{Point, Rgba8, Selection, Surface};

/// Timeout the editor uses for Object Eraser and Remove Background.
pub const INPAINT_MATTE_TIMEOUT: Duration = Duration::from_secs(120);
/// Timeout the editor uses for the "extra" sidecar effects (upscale, segment,
/// line-art, depth, deblur, face restore, interpolate).
pub const EXTRA_EFFECT_TIMEOUT: Duration = Duration::from_secs(180);

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Maps a user device string to the sidecar's `--device` value.
pub fn normalize_device(device: &str) -> &'static str {
    match device {
        "gpu" => "gpu",
        "cpu" => "cpu",
        _ => "auto",
    }
}

/// Rejects empty/shell-like programs, downloaders and remote model paths.
pub fn validate_sidecar(program: &str, model: &str) -> Result<(), String> {
    if program.is_empty() {
        return Err("Set a local sidecar program. Nothing is downloaded.".into());
    }
    let has_shell_meta = program.contains([';', '|', '&', '\n', '\r', '\0']);
    let has_path_sep = program.contains('/') || program.contains('\\');
    let has_invalid_space =
        program.chars().any(char::is_whitespace) && (!has_path_sep || program.contains('\t'));
    if has_shell_meta || has_invalid_space {
        return Err("Sidecar program must be a path, not a shell command.".into());
    }
    let name = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program);
    let lower_name = name.to_ascii_lowercase();
    let stem = lower_name.strip_suffix(".exe").unwrap_or(&lower_name);
    if matches!(stem, "curl" | "wget" | "cargo" | "pip" | "pip3") {
        return Err(format!(
            "{name} is not a sidecar. Weights are never downloaded."
        ));
    }
    if model.trim().is_empty() {
        return Err("Set a local model path. Nothing is downloaded.".into());
    }
    let lower = model.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Err("Model path must be a local file, not a URL.".into());
    }
    Ok(())
}

/// Preferred mask scale for SAM / SAM 2.1 multi-mask decoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SegmentGranularity {
    /// Highest predicted IoU candidate.
    #[default]
    Auto,
    /// Smallest foreground mask (fine details like helmets, ties, eyes).
    Small,
    /// Middle-sized foreground mask (sub-object / part).
    Medium,
    /// Largest foreground mask (whole object / full character).
    Large,
}

impl SegmentGranularity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }
}

/// Every flag the sidecar effect contract understands.
#[derive(Clone, Debug)]
pub struct ExtraSidecarArgs<'a> {
    pub effect: &'a str,
    pub input: &'a Path,
    pub output: &'a Path,
    pub model: &'a Path,
    pub device: &'a str,
    pub scale: Option<u32>,
    pub decoder: Option<&'a Path>,
    pub points: Option<&'a str>,
    pub mask_index: Option<usize>,
    pub granularity: Option<SegmentGranularity>,
    pub depth_blur: Option<f32>,
    pub focus: Option<f32>,
    pub input2: Option<&'a Path>,
    pub timestep: Option<f32>,
    /// Erase mask (white = erase), only used by `inpaint`.
    pub mask: Option<&'a Path>,
}

impl<'a> ExtraSidecarArgs<'a> {
    pub fn new(
        effect: &'a str,
        input: &'a Path,
        output: &'a Path,
        model: &'a Path,
        device: &'a str,
    ) -> Self {
        Self {
            effect,
            input,
            output,
            model,
            device,
            scale: None,
            decoder: None,
            points: None,
            mask_index: None,
            granularity: None,
            depth_blur: None,
            focus: None,
            input2: None,
            timestep: None,
            mask: None,
        }
    }
}

/// Prompt entry for MobileSAM (`label`: 0 = background, 1 = foreground, 2 = box top-left, 3 = box bottom-right).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SamPromptPoint {
    pub x: i32,
    pub y: i32,
    pub label: u8,
}

impl SamPromptPoint {
    pub const LABEL_BG: u8 = 0;
    pub const LABEL_FG: u8 = 1;
    pub const LABEL_BOX_TL: u8 = 2;
    pub const LABEL_BOX_BR: u8 = 3;

    pub const fn fg(x: i32, y: i32) -> Self {
        Self {
            x,
            y,
            label: Self::LABEL_FG,
        }
    }

    pub const fn bg(x: i32, y: i32) -> Self {
        Self {
            x,
            y,
            label: Self::LABEL_BG,
        }
    }

    pub const fn box_tl(x: i32, y: i32) -> Self {
        Self {
            x,
            y,
            label: Self::LABEL_BOX_TL,
        }
    }

    pub const fn box_br(x: i32, y: i32) -> Self {
        Self {
            x,
            y,
            label: Self::LABEL_BOX_BR,
        }
    }
}

/// `x,y,1;x,y,0` (1 = foreground, 0 = background) as MobileSAM expects.
pub fn format_sam_points(points: &[(i32, i32, bool)]) -> String {
    points
        .iter()
        .map(|(x, y, fg)| format!("{x},{y},{}", if *fg { 1 } else { 0 }))
        .collect::<Vec<_>>()
        .join(";")
}

/// `x,y,label;...` supporting foreground (1), background (0), and box corners (2, 3).
pub fn format_sam_prompt_points(points: &[SamPromptPoint]) -> String {
    points
        .iter()
        .map(|p| format!("{},{},{}", p.x, p.y, p.label))
        .collect::<Vec<_>>()
        .join(";")
}

/// The sidecar argument vector. `inpaint` without a mask yields an empty
/// vector (there is nothing to erase).
pub fn sidecar_args_extra(params: &ExtraSidecarArgs<'_>) -> Vec<String> {
    let mut args = vec![
        "--effect".into(),
        params.effect.into(),
        "--input".into(),
        params.input.display().to_string(),
        "--output".into(),
        params.output.display().to_string(),
        "--model".into(),
        params.model.display().to_string(),
        "--device".into(),
        normalize_device(params.device).into(),
    ];
    match params.effect {
        "inpaint" => {
            let Some(mask) = params.mask else {
                return Vec::new();
            };
            args.push("--mask".into());
            args.push(mask.display().to_string());
            args.push("--mask-polarity".into());
            args.push("erase".into());
            args.push("--mask-channel".into());
            args.push("luma".into());
        }
        "upscale" => {
            if let Some(scale @ (2 | 4)) = params.scale {
                args.push("--scale".into());
                args.push(scale.to_string());
            }
        }
        "segment" => {
            if let Some(decoder) = params.decoder {
                args.push("--decoder".into());
                args.push(decoder.display().to_string());
            }
            if let Some(points) = params.points
                && !points.is_empty()
            {
                args.push("--points".into());
                args.push(points.to_owned());
            }
            if let Some(mask_index) = params.mask_index {
                args.push("--mask-index".into());
                args.push(mask_index.to_string());
            }
            if let Some(granularity) = params.granularity
                && granularity != SegmentGranularity::Auto
            {
                args.push("--granularity".into());
                args.push(granularity.as_str().to_owned());
            }
        }
        "depth" => {
            if let Some(blur) = params.depth_blur {
                args.push("--depth-blur".into());
                args.push(format!("{:.2}", blur.clamp(0.0, 64.0)));
            }
            if let Some(focus) = params.focus {
                args.push("--focus".into());
                args.push(format!("{:.3}", focus.clamp(0.0, 1.0)));
            }
        }
        "interpolate" => {
            if let Some(input2) = params.input2 {
                args.push("--input2".into());
                args.push(input2.display().to_string());
            }
            if let Some(timestep) = params.timestep {
                args.push("--timestep".into());
                args.push(format!("{:.3}", timestep.clamp(0.0, 1.0)));
            }
        }
        _ => {}
    }
    args
}

/// Object Eraser / Remove Background argument vector.
pub fn sidecar_args_with_device(
    effect: &str,
    input: &Path,
    output: &Path,
    model: &Path,
    mask: Option<&Path>,
    device: &str,
) -> Vec<String> {
    let mut params = ExtraSidecarArgs::new(effect, input, output, model, device);
    params.mask = mask;
    sidecar_args_extra(&params)
}

/// Adds the execute bit to an installed runtime that lost it (zip extract).
pub fn ensure_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            let mut perms = metadata.permissions();
            let mode = perms.mode();
            if mode & 0o111 == 0 {
                perms.set_mode(mode | 0o755);
                let _ = std::fs::set_permissions(path, perms);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Writes `source` as a PNG through `vpaint_io::save_image`.
pub fn write_png(path: &Path, source: &Surface) -> Result<(), String> {
    let mut doc = vpaint_core::Document::new(source.width(), source.height());
    doc.active_layer_mut().surface = source.clone();
    vpaint_io::save_image(&doc, path).map_err(|err| err.to_string())
}

/// Writes the selection coverage as an opaque grayscale (luma) mask PNG.
pub fn write_mask(
    path: &Path,
    width: u32,
    height: u32,
    selection: Option<&Selection>,
) -> Result<(), String> {
    let mut mask = Surface::transparent(width, height);
    for y in 0..height {
        for x in 0..width {
            let coverage = selection
                .map(|selection| selection.coverage(Point::new(x as i32, y as i32)))
                .unwrap_or(0);
            mask.set(
                Point::new(x as i32, y as i32),
                Rgba8::new(coverage, coverage, coverage, 255),
            );
        }
    }
    write_png(path, &mask)
}

/// Real-ESRGAN factor from the model id or path (`x2` → 2, otherwise 4).
pub fn infer_upscale_factor(model_id: &str, model_path: &Path) -> u32 {
    let id_lower = model_id.to_ascii_lowercase();
    let path_lower = model_path.display().to_string().to_ascii_lowercase();
    if id_lower.contains("x2") || path_lower.contains("x2") {
        2
    } else {
        4
    }
}

/// Converts a sidecar mask image (alpha if any pixel is translucent,
/// otherwise luma) into a selection.
pub fn mask_surface_to_selection(surface: &Surface) -> Option<Selection> {
    let w = surface.width();
    let h = surface.height();
    let has_varying_alpha = surface.pixels().iter().any(|p| p.a < 255);
    let mask: Vec<u8> = surface
        .pixels()
        .iter()
        .map(|p| {
            if has_varying_alpha {
                p.a
            } else {
                ((p.r as u32 * 299 + p.g as u32 * 587 + p.b as u32 * 114) / 1000) as u8
            }
        })
        .collect();
    Selection::from_mask(w, h, mask)
}

/// Face Restore blend: RGB lerp from `original` to `restored`, alpha kept.
pub fn blend_surfaces(original: &Surface, restored: &Surface, strength: f32) -> Option<Surface> {
    if original.width() != restored.width() || original.height() != restored.height() {
        return None;
    }
    let t = strength.clamp(0.0, 1.0);
    let mut out = original.clone();
    for (dst, src) in out.pixels_mut().iter_mut().zip(restored.pixels().iter()) {
        dst.r = (dst.r as f32 * (1.0 - t) + src.r as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8;
        dst.g = (dst.g as f32 * (1.0 - t) + src.g as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8;
        dst.b = (dst.b as f32 * (1.0 - t) + src.b as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    Some(out)
}

/// One sidecar run on in-memory surfaces.
#[derive(Clone, Debug)]
pub struct SidecarJob<'a> {
    pub program: &'a str,
    pub effect: &'a str,
    pub model: &'a str,
    pub device: &'a str,
    pub source: &'a Surface,
    /// Second frame (`interpolate`).
    pub source2: Option<&'a Surface>,
    /// Erase region (`inpaint`), written as a luma mask PNG.
    pub erase: Option<&'a Selection>,
    pub scale: Option<u32>,
    pub decoder: Option<&'a Path>,
    pub points: Option<&'a str>,
    pub mask_index: Option<usize>,
    pub granularity: Option<SegmentGranularity>,
    pub depth_blur: Option<f32>,
    pub focus: Option<f32>,
    pub timestep: Option<f32>,
    pub timeout: Duration,
    /// Optional cooperative cancellation flag checked before and during
    /// execution. When set to `true`, the child process is killed immediately.
    pub cancel: Option<&'a AtomicBool>,
}

impl<'a> SidecarJob<'a> {
    pub fn new(
        program: &'a str,
        effect: &'a str,
        model: &'a str,
        device: &'a str,
        source: &'a Surface,
        timeout: Duration,
    ) -> Self {
        Self {
            program,
            effect,
            model,
            device,
            source,
            source2: None,
            erase: None,
            scale: None,
            decoder: None,
            points: None,
            mask_index: None,
            granularity: None,
            depth_blur: None,
            focus: None,
            timestep: None,
            timeout,
            cancel: None,
        }
    }
}

/// Removes the per-job temporary directory on every exit path.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Structured error from invoking an external AI sidecar.
#[derive(Debug, thiserror::Error)]
pub enum InvokeError {
    #[error("{0}")]
    InvalidConfig(String),
    #[error("{0}")]
    Io(String),
    #[error("Could not start sidecar `{program}`: {detail}")]
    SpawnFailed { program: String, detail: String },
    #[error("Sidecar for `{effect}` was cancelled.")]
    Cancelled { effect: String },
    #[error("Sidecar for `{effect}` timed out after {timeout_secs}s; the process was stopped.")]
    Timeout { effect: String, timeout_secs: f64 },
    #[error("Sidecar for `{effect}` failed ({status}){}", format_stderr_suffix(.stderr))]
    ExitFailed {
        effect: String,
        exit_code: Option<i32>,
        status: String,
        stderr: String,
    },
    #[error("Sidecar output could not be loaded: {0}")]
    OutputLoad(String),
}

fn format_stderr_suffix(stderr: &str) -> String {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        ". No AI result was invented.".to_owned()
    } else {
        format!(": {trimmed}")
    }
}

/// Runs the sidecar for `job` and returns the output image's first layer.
///
/// The child is killed when `job.timeout` elapses or `job.cancel` becomes
/// `true`; all temporary files are removed whether the run succeeds, fails,
/// cancels or times out. The output size is not checked here (upscale changes
/// it); callers compare as they need.
pub fn run_sidecar_job(job: &SidecarJob<'_>) -> Result<Surface, String> {
    run_sidecar_job_detailed(job).map_err(|err| err.to_string())
}

/// Same as [`run_sidecar_job`], returning a structured [`InvokeError`].
pub fn run_sidecar_job_detailed(job: &SidecarJob<'_>) -> Result<Surface, InvokeError> {
    if job.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(InvokeError::Cancelled {
            effect: job.effect.to_owned(),
        });
    }
    let program = job.program.trim();
    validate_sidecar(program, job.model).map_err(InvokeError::InvalidConfig)?;
    if let Some(dec) = job.decoder {
        let dec_str = dec.display().to_string();
        if dec_str.trim().is_empty() {
            return Err(InvokeError::InvalidConfig(
                "Smart Select requires a local MobileSAM decoder path.".into(),
            ));
        }
    }
    if job.effect == "inpaint" && job.erase.is_none() {
        return Err(InvokeError::InvalidConfig(
            "Object Eraser needs a selection. Nothing was erased.".into(),
        ));
    }
    ensure_executable(Path::new(program));

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vpaint-ai-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|err| InvokeError::Io(err.to_string()))?;
    let dir = TempDir(dir);
    let effect = job.effect;
    let input = dir.0.join(format!("{effect}-in.png"));
    let input2 = dir.0.join(format!("{effect}-in2.png"));
    let output = dir.0.join(format!("{effect}-out.png"));
    let mask = dir.0.join(format!("{effect}-mask.png"));

    write_png(&input, job.source).map_err(InvokeError::Io)?;
    let input2_path = match job.source2 {
        Some(second) => {
            write_png(&input2, second).map_err(InvokeError::Io)?;
            Some(input2.as_path())
        }
        None => None,
    };
    let mask_path = match job.erase {
        Some(selection) if effect == "inpaint" => {
            write_mask(
                &mask,
                job.source.width(),
                job.source.height(),
                Some(selection),
            )
            .map_err(InvokeError::Io)?;
            Some(mask.as_path())
        }
        _ => None,
    };

    let params = ExtraSidecarArgs {
        effect,
        input: &input,
        output: &output,
        model: Path::new(job.model.trim()),
        device: job.device,
        scale: job.scale,
        decoder: job.decoder,
        points: job.points,
        mask_index: job.mask_index,
        granularity: job.granularity,
        depth_blur: job.depth_blur,
        focus: job.focus,
        input2: input2_path,
        timestep: job.timestep,
        mask: mask_path,
    };
    let args = sidecar_args_extra(&params);
    if args.is_empty() {
        return Err(InvokeError::InvalidConfig(format!(
            "{effect}: the sidecar arguments are incomplete."
        )));
    }
    run_program_detailed_cancellable(program, effect, &args, job.timeout, job.cancel)?;
    if job.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(InvokeError::Cancelled {
            effect: effect.to_owned(),
        });
    }
    vpaint_io::load_image(&output)
        .map_err(|err| InvokeError::OutputLoad(format!("{err}")))
        .map(|doc| doc.active_layer().surface.clone())
}

/// Spawns `program args…` (no shell), drains stderr, and waits up to
/// `timeout`, killing the child on expiry.
pub fn run_program(program: &str, args: &[String], timeout: Duration) -> Result<(), String> {
    run_program_detailed(program, "ai", args, timeout).map_err(|err| err.to_string())
}

/// Same as [`run_program`], returning a structured [`InvokeError`].
pub fn run_program_detailed(
    program: &str,
    effect: &str,
    args: &[String],
    timeout: Duration,
) -> Result<(), InvokeError> {
    run_program_detailed_cancellable(program, effect, args, timeout, None)
}

/// Same as [`run_program_detailed`], killing the child promptly if `cancel`
/// transitions to `true`.
pub fn run_program_detailed_cancellable(
    program: &str,
    effect: &str,
    args: &[String],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<(), InvokeError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(InvokeError::Cancelled {
            effect: effect.to_owned(),
        });
    }
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|err| InvokeError::SpawnFailed {
        program: program.to_owned(),
        detail: err.to_string(),
    })?;
    let stderr = child.stderr.take();
    let stderr_log = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = stderr {
            let _ = std::io::Read::read_to_string(&mut pipe, &mut text);
        }
        text
    });
    let started = Instant::now();
    let status = loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(InvokeError::Cancelled {
                effect: effect.to_owned(),
            });
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(InvokeError::Timeout {
                effect: effect.to_owned(),
                timeout_secs: timeout.as_secs_f64(),
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(InvokeError::Io(err.to_string()));
            }
        }
    };
    if !status.success() {
        let stderr_text = stderr_log.join().unwrap_or_default();
        let detail: String = stderr_text.trim().chars().take(2000).collect();
        return Err(InvokeError::ExitFailed {
            effect: effect.to_owned(),
            exit_code: status.code(),
            status: status.to_string(),
            stderr: detail,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_arg_pair(args: &[String], flag: &str, value: &str) -> bool {
        args.windows(2).any(|w| w[0] == flag && w[1] == value)
    }

    #[test]
    fn inpaint_needs_a_mask_and_matte_ignores_it() {
        let mask = Path::new("/tmp/mask.png");
        let args = sidecar_args_with_device(
            "inpaint",
            Path::new("in.png"),
            Path::new("out.png"),
            Path::new("model.bin"),
            Some(mask),
            "gpu",
        );
        assert!(has_arg_pair(&args, "--mask", "/tmp/mask.png"));
        assert!(has_arg_pair(&args, "--mask-polarity", "erase"));
        assert!(has_arg_pair(&args, "--mask-channel", "luma"));
        assert!(has_arg_pair(&args, "--device", "gpu"));
        let none = sidecar_args_with_device(
            "inpaint",
            Path::new("in.png"),
            Path::new("out.png"),
            Path::new("model.bin"),
            None,
            "cpu",
        );
        assert!(none.is_empty());
        let matte = sidecar_args_with_device(
            "matte",
            Path::new("in.png"),
            Path::new("out.png"),
            Path::new("model.bin"),
            Some(mask),
            "weird",
        );
        assert!(!matte.iter().any(|arg| arg == "--mask"));
        assert!(has_arg_pair(&matte, "--device", "auto"));
    }

    #[test]
    fn upscale_factor_comes_from_the_model_name() {
        assert_eq!(
            infer_upscale_factor("realesrgan-x2plus", Path::new("/m/model.bin")),
            2
        );
        assert_eq!(
            infer_upscale_factor("realesrgan-x4v3", Path::new("/m/model.bin")),
            4
        );
        assert_eq!(
            infer_upscale_factor("realesrgan-x4-anime", Path::new("/m/model.bin")),
            4
        );
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_the_child_and_removes_temp_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "vpaint-ai-invoke-test-{}-{}",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let script = dir.join("sleepy");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
                pid_file.display()
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
        let source = Surface::new(2, 2, Rgba8::new(1, 2, 3, 255));
        let program = script.display().to_string();
        let job = SidecarJob::new(
            &program,
            "deblur",
            "/tmp/model.bin",
            "cpu",
            &source,
            Duration::from_millis(400),
        );
        let started = Instant::now();
        let error = run_sidecar_job(&job).unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let pid = pid.trim();
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists()
                || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    .map(|stat| stat.contains(") Z"))
                    .unwrap_or(true),
            "child {pid} is still running"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn cancel_kills_the_child_promptly() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;
        let dir = std::env::temp_dir().join(format!(
            "vpaint-ai-cancel-test-{}-{}",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let script = dir.join("sleepy-cancel");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
                pid_file.display()
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_trigger = Arc::clone(&cancel);
        let pid_check = pid_file.clone();
        let trigger = std::thread::spawn(move || {
            for _ in 0..100 {
                if pid_check.is_file() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            cancel_trigger.store(true, Ordering::Relaxed);
        });

        let source = Surface::new(2, 2, Rgba8::new(1, 2, 3, 255));
        let program = script.display().to_string();
        let mut job = SidecarJob::new(
            &program,
            "deblur",
            "/tmp/model.bin",
            "cpu",
            &source,
            Duration::from_secs(30),
        );
        job.cancel = Some(&cancel);
        let started = Instant::now();
        let err = run_sidecar_job_detailed(&job).unwrap_err();
        trigger.join().unwrap();
        assert!(
            matches!(err, InvokeError::Cancelled { .. }),
            "expected Cancelled, got {err:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        if let Ok(pid) = std::fs::read_to_string(&pid_file) {
            let pid = pid.trim();
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists()
                    || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                        .map(|stat| stat.contains(") Z"))
                        .unwrap_or(true),
                "cancelled child {pid} is still running"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
