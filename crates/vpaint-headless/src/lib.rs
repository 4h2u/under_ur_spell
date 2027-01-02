//! Headless (window-less) effect chains for 4nd3r_4r_sp3ll.
//!
//! `vpaint --headless --input in.png --output out.png --recipe chain.json`
//! loads one image with `vpaint_io::load_image`, applies an ordered chain of
//! classical [`vpaint_core::EffectSpec`] effects — through exactly the same
//! `vpaint_core::apply_effect` / `vpaint_gpu::GpuEngine::apply_effect` /
//! `vpaint_core::apply_masked` code the editor uses — and writes the result
//! atomically with `vpaint_io::save_image`.
//!
//! This crate has no egui/eframe/vpaint-app dependency: it never opens a
//! window, needs no display server and does not touch the editor's
//! single-instance socket. See `docs/HEADLESS.md` for the user documentation.

pub mod ai;
pub mod args;
pub mod chain;
pub mod mask;
pub mod recipe;
pub mod report;
pub mod workflow;

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use thiserror::Error;
use vpaint_core::{Document, Surface};

pub use ai::{
    ALL_AI_EFFECT_NAMES, AiEffectKind, AiParams, AiRunContext, AiStep, ENV_AI_DIR, ENV_AI_SIDECAR,
    ENV_DACON_SIDECAR,
};
pub use args::{
    DEFAULT_AI_TIMEOUT_SECS, Device, EffectSource, HeadlessArgs, HeadlessCommand, ReportFormat,
    USAGE, parse_args,
};
pub use chain::{Executor, StepBackend, StepRecord, run_chain, run_steps};
pub use mask::{MaskSource, load_mask, mask_coverage, selection_from_mask_surface};
pub use recipe::{
    ChainStep, RECIPE_VERSION, effect_name, parse_inline_effects, parse_recipe, parse_step_value,
};
pub use report::{Report, StepReport, format_duration};
pub use workflow::{
    ENV_WORKFLOWS_DIR, WORKFLOW_VERSION, Workflow, default_workflows_dir, delete_workflow,
    is_valid_workflow_id, list_workflows, load_workflow, save_workflow, slugify_workflow_id,
    validate_workflow,
};

/// Exit code: success.
pub const EXIT_OK: u8 = 0;
/// Exit code: input/output/effect/runtime failure.
pub const EXIT_FAILURE: u8 = 1;
/// Exit code: command-line syntax, recipe schema or invalid effect argument.
pub const EXIT_USAGE: u8 = 2;
/// Exit code: `--device gpu` but no headless GPU engine could be created.
pub const EXIT_GPU_UNAVAILABLE: u8 = 3;

/// Structured headless failure; [`HeadlessError::exit_code`] maps it to the
/// documented process exit code.
#[derive(Debug, Error)]
pub enum HeadlessError {
    /// Command-line syntax or argument conflict (exit 2).
    #[error("{0}")]
    Usage(String),
    /// Recipe file schema/JSON error (exit 2).
    #[error("recipe: {0}")]
    Recipe(String),
    /// An effect value is not a valid `EffectSpec` or AI step (exit 2).
    #[error("effect #{index}: {message}")]
    InvalidEffect { index: usize, message: String },
    /// Input image or recipe file could not be read/used (exit 1).
    #[error("input: {0}")]
    Input(String),
    /// Mask image could not be read or does not fit (exit 1).
    #[error("mask: {0}")]
    Mask(String),
    /// Output could not be written (exit 1).
    #[error("output: {0}")]
    Output(String),
    /// Effect or AI sidecar execution failed (exit 1).
    #[error("effect failed: {0}")]
    Effect(String),
    /// `--device gpu` and no GPU engine is available (exit 3).
    #[error(
        "GPU required (--device gpu) but unavailable: {0}. Try `--device auto` (CPU fallback) or `--device cpu`."
    )]
    GpuUnavailable(String),
}

impl HeadlessError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_) | Self::Recipe(_) | Self::InvalidEffect { .. } => EXIT_USAGE,
            Self::Input(_) | Self::Mask(_) | Self::Output(_) | Self::Effect(_) => EXIT_FAILURE,
            Self::GpuUnavailable(_) => EXIT_GPU_UNAVAILABLE,
        }
    }
}

/// Executes a parsed command: prints help or runs the chain, prints the
/// report/diagnostics (including total elapsed time on stderr) and returns the
/// process exit code.
pub fn execute(command: HeadlessCommand) -> u8 {
    let args = match command {
        HeadlessCommand::Help => {
            println!("{USAGE}");
            return EXIT_OK;
        }
        HeadlessCommand::Run(args) => args,
    };
    match run(&args) {
        Ok(report) => {
            match args.report {
                Some(ReportFormat::Json) => {
                    println!("{}", report.to_json());
                    eprintln!("{}", report.to_summary_line());
                }
                Some(ReportFormat::Text) => eprint!("{}", report.to_text()),
                None => eprintln!("{}", report.to_summary_line()),
            }
            EXIT_OK
        }
        Err(error) => {
            eprintln!("vpaint: error: {error}");
            if error.exit_code() == EXIT_USAGE {
                eprintln!("Use `vpaint --headless --help` for usage.");
            }
            error.exit_code()
        }
    }
}

/// Parses raw headless arguments (without `--headless`) and executes them.
pub fn run_cli<I, S>(raw: I) -> u8
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    match parse_args(raw) {
        Ok(command) => execute(command),
        Err(error) => {
            eprintln!("vpaint: error: {error}");
            eprintln!("Use `vpaint --headless --help` for help.");
            error.exit_code()
        }
    }
}

/// Runs a headless chain end to end. Nothing is written unless every step
/// succeeded; the output is replaced atomically.
pub fn run(args: &HeadlessArgs) -> Result<Report, HeadlessError> {
    let ai_ctx = AiRunContext::from_cli(args.device, args.ai_timeout_secs);
    run_with_ai_context(args, &ai_ctx)
}

/// Runs a headless chain with an explicit [`AiRunContext`] (used by tests to
/// point at isolated AI directories / mock sidecars without mutating env vars).
pub fn run_with_ai_context(
    args: &HeadlessArgs,
    ai_ctx: &AiRunContext,
) -> Result<Report, HeadlessError> {
    let started = Instant::now();

    // 1. Everything that is a usage/schema error (exit 2) first.
    let chain = load_chain(&args.effects)?;
    for (index, step) in chain.iter().enumerate() {
        if let ChainStep::Ai(ai_step) = step {
            ai::validate_ai_step_with_cli(index, ai_step, args.mask.is_some())?;
        }
    }
    reject_project_path(&args.input).map_err(HeadlessError::Input)?;
    if !args.overwrite && same_file(&args.input, &args.output) {
        return Err(HeadlessError::Usage(format!(
            "--output `{}` is the same file as --input; pass `--overwrite` to replace it in place \
             or choose a different --output path",
            args.output.display()
        )));
    }
    check_output_target(&args.output)?;

    // 2. Input and mask.
    let input = load_single_image(&args.input)
        .map_err(|message| HeadlessError::Input(format!("{}: {message}", args.input.display())))?;
    let (width, height) = (input.width(), input.height());
    let mask = match &args.mask {
        Some(path) => Some(load_mask(path, width, height)?),
        None => None,
    };

    // 3. Device selection (only classical non-CPU-only steps need a wgpu engine;
    //    AI sidecar steps manage their own device via `--device`).
    let has_classical = chain.iter().any(|s| matches!(s, ChainStep::Classical(_)));
    let needs_wgpu = chain
        .iter()
        .filter_map(ChainStep::as_classical)
        .any(|spec| !spec.sanitized().runs_on_cpu_only());
    let mut gpu_fallback_reason = None;
    let mut headless_gpu = match args.device {
        Device::Cpu => None,
        Device::Gpu if has_classical => Some(
            vpaint_gpu::new_headless_engine()
                .map_err(|error| HeadlessError::GpuUnavailable(error.to_string()))?,
        ),
        Device::Gpu => None,
        Device::Auto if !needs_wgpu => {
            if has_classical {
                gpu_fallback_reason =
                    Some("every classical effect in the chain is CPU-only".to_owned());
            }
            None
        }
        Device::Auto => match vpaint_gpu::new_headless_engine() {
            Ok(engine) => Some(engine),
            Err(error) => {
                eprintln!("vpaint: warning: no headless GPU engine ({error}); using the CPU");
                gpu_fallback_reason = Some(error.to_string());
                None
            }
        },
    };
    let gpu_adapter = headless_gpu
        .as_ref()
        .map(|gpu| format!("{} ({})", gpu.adapter.name, gpu.adapter.backend));

    // 4. Chain.
    let (result, records) = {
        let mut executor = match headless_gpu.as_mut() {
            Some(gpu) => Executor::Gpu {
                engine: &mut gpu.engine,
                strict: args.device == Device::Gpu,
            },
            None => Executor::Cpu,
        };
        run_steps(
            &input,
            &chain,
            mask.as_ref().map(|(selection, _)| selection),
            &mut executor,
            ai_ctx,
        )?
    };

    // 5. Atomic output.
    let doc = Document::from_surface(result, document_name(&args.output));
    write_atomic_image(&doc, &args.output)?;

    let device_used = if headless_gpu.is_some() {
        "gpu"
    } else if !has_classical {
        "ai-sidecar"
    } else {
        "cpu"
    };

    Ok(Report {
        input: args.input.display().to_string(),
        output: args.output.display().to_string(),
        input_width: width,
        input_height: height,
        output_width: doc.width(),
        output_height: doc.height(),
        device_requested: args.device.as_str().to_owned(),
        device_used: device_used.to_owned(),
        gpu_adapter,
        gpu_fallback_reason,
        effect_count: chain.len(),
        steps: records
            .into_iter()
            .enumerate()
            .map(|(index, record)| StepReport {
                index,
                effect: record.name,
                backend: record.backend.as_str().to_owned(),
                model: record.model,
                millis: record.millis,
                gpu_error: record.gpu_error,
            })
            .collect(),
        mask: args.mask.as_ref().map(|path| path.display().to_string()),
        mask_source: mask.map(|(_, source)| source.as_str().to_owned()),
        total_millis: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Reads and validates the effect chain from `--recipe`, `--workflow`, or `--effect`.
pub fn load_chain(source: &EffectSource) -> Result<Vec<ChainStep>, HeadlessError> {
    match source {
        EffectSource::Inline(values) => parse_inline_effects(values),
        EffectSource::Workflow(id_or_name) => {
            let dir = default_workflows_dir().ok_or_else(|| {
                HeadlessError::Input(
                    "cannot locate workflows directory (set VPAINT_WORKFLOWS_DIR or HOME)"
                        .to_owned(),
                )
            })?;
            let wf = load_workflow(&dir, id_or_name).map_err(HeadlessError::Input)?;
            validate_workflow(&wf).map_err(HeadlessError::Recipe)
        }
        EffectSource::Recipe(path) => {
            const MAX_RECIPE_FILE_BYTES: u64 = 4 * 1024 * 1024;
            let bytes =
                vpaint_io::read_regular_file_capped(path, MAX_RECIPE_FILE_BYTES).map_err(|error| {
                    HeadlessError::Input(format!(
                        "cannot read recipe `{}`: {error} (check that the file exists and is readable)",
                        path.display()
                    ))
                })?;
            let text = String::from_utf8(bytes).map_err(|error| {
                HeadlessError::Input(format!(
                    "recipe `{}` is not valid UTF-8: {error}",
                    path.display()
                ))
            })?;
            parse_recipe(&text).map_err(|error| match error {
                HeadlessError::Recipe(msg) => {
                    HeadlessError::Recipe(format!("{}: {msg}", path.display()))
                }
                other => other,
            })
        }
    }
}

fn is_project_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vpaint"))
}

fn reject_project_path(path: &Path) -> Result<(), String> {
    if is_project_path(path) {
        return Err(format!(
            "{}: .vpaint project files are not supported by --headless; \
             export a flat image (e.g. PNG, JPEG, WebP) first",
            path.display()
        ));
    }
    Ok(())
}

/// Loads a flat single-layer image as a surface (`vpaint_io::load_image`).
pub(crate) fn load_single_image(path: &Path) -> Result<Surface, String> {
    reject_project_path(path)?;
    let doc = vpaint_io::load_image(path).map_err(|error| format!("{error:#}"))?;
    if doc.layers().len() != 1 {
        return Err(format!(
            "multi-layer image ({} layers) is not supported by --headless yet; flatten it first",
            doc.layers().len()
        ));
    }
    let surface = doc.layers()[0].surface.clone();
    if surface.width() == 0 || surface.height() == 0 {
        return Err(format!(
            "image has zero size ({}x{})",
            surface.width(),
            surface.height()
        ));
    }
    Ok(surface)
}

fn document_name(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "headless".to_owned())
}

fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Best-effort canonical form: the file itself if it exists, else the
/// canonical parent directory joined with the file name.
fn canonical_target(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = fs::canonicalize(path) {
        return Some(canonical);
    }
    let parent = fs::canonicalize(parent_dir(path)).ok()?;
    Some(parent.join(path.file_name()?))
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        a == b
    }
}

/// `true` when `input` and `output` name the same file (canonicalized where
/// possible, otherwise compared literally).
pub fn same_file(input: &Path, output: &Path) -> bool {
    match (canonical_target(input), canonical_target(output)) {
        (Some(a), Some(b)) => paths_equal(&a, &b),
        _ => paths_equal(input, output),
    }
}

/// Validates the output path before any work is done.
fn check_output_target(output: &Path) -> Result<(), HeadlessError> {
    if output.file_name().is_none() {
        return Err(HeadlessError::Output(format!(
            "{} has no file name",
            output.display()
        )));
    }
    if output.extension().is_none() {
        return Err(HeadlessError::Output(format!(
            "{} has no file extension; the output format is chosen by extension \
             (e.g. .png, .jpg, .webp)",
            output.display()
        )));
    }
    if is_project_path(output) {
        return Err(HeadlessError::Output(format!(
            "{}: writing .vpaint projects is not supported by --headless",
            output.display()
        )));
    }
    let parent = parent_dir(output);
    if !parent.is_dir() {
        return Err(HeadlessError::Output(format!(
            "output directory {} does not exist",
            parent.display()
        )));
    }
    if output.is_dir() {
        return Err(HeadlessError::Output(format!(
            "{} is a directory",
            output.display()
        )));
    }
    Ok(())
}

/// Removes the temporary file unless the write completed.
struct TempGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        for attempt in 0..5 {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied && attempt < 4 => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!()
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(from, to)
    }
}

/// Writes `doc` to `output` via a temporary file in the destination directory
/// (same extension, so `save_image` picks the same format) and an atomic
/// rename. On any failure neither the output nor the temp file is left.
pub fn write_atomic_image(doc: &Document, output: &Path) -> Result<(), HeadlessError> {
    check_output_target(output)?;
    let parent = parent_dir(output);
    let file_name = output.file_name().unwrap_or_default().to_string_lossy();
    let extension = output.extension().unwrap_or_default().to_string_lossy();
    let existing_permissions = fs::metadata(output).ok().map(|meta| meta.permissions());

    let mut guard = None;
    for _ in 0..16 {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut name = OsString::from(".");
        name.push(format!(
            "{file_name}.vpaint-headless.{}.{unique}.{extension}",
            std::process::id()
        ));
        let candidate = parent.join(name);
        // Reserve the name so concurrent runs never share a temp file.
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                let _ = file.flush();
                guard = Some(TempGuard {
                    path: candidate,
                    armed: true,
                });
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(HeadlessError::Output(format!(
                    "cannot create a temporary file in {}: {error}",
                    parent.display()
                )));
            }
        }
    }
    let mut guard = guard.ok_or_else(|| {
        HeadlessError::Output(format!(
            "could not reserve a unique temporary file in {}",
            parent.display()
        ))
    })?;

    vpaint_io::save_image(doc, &guard.path)
        .map_err(|error| HeadlessError::Output(format!("{}: {error:#}", output.display())))?;
    if let Some(permissions) = existing_permissions {
        #[cfg(target_os = "windows")]
        if !permissions.readonly() {
            let _ = fs::set_permissions(&guard.path, permissions);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = fs::set_permissions(&guard.path, permissions);
        }
    }
    rename_with_retry(&guard.path, output).map_err(|error| {
        HeadlessError::Output(format!(
            "cannot move the result into place at {}: {error}",
            output.display()
        ))
    })?;
    guard.armed = false;
    Ok(())
}

#[cfg(test)]
mod tests;
