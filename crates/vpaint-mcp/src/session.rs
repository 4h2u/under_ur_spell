//! In-memory editing sessions, shared headless GPU engine, and recipe export.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};
use vpaint_core::{Selection, Surface};
use vpaint_gpu::HeadlessEngine;
use vpaint_headless::{
    AiParams, AiRunContext, AiStep, ChainStep, DEFAULT_AI_TIMEOUT_SECS, Device, Executor,
    HeadlessError, RECIPE_VERSION, StepRecord, effect_name, run_steps,
};

/// One cached variant from the session's most recent `sweep_effect` call.
#[derive(Clone, Debug)]
pub struct SweepVariant {
    pub variant_id: String,
    pub step: ChainStep,
    pub surface: Surface,
    pub mask_used: bool,
}

/// One committed entry on a session's undo stack.
///
/// Effect steps carry `step: Some(ChainStep)` for `vpaint --headless` recipe export;
/// geometry (`transform`) and layer (`composite`) ops carry `step: None` with a
/// human-readable `description`.
#[derive(Clone, Debug)]
pub struct Checkpoint {
    pub surface: Surface,
    pub step: Option<ChainStep>,
    pub description: String,
    pub active_mask: Option<Selection>,
}

/// Active headless editing session for one image.
#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub source_path: Option<PathBuf>,
    pub device: Device,
    pub original: Surface,
    pub checkpoints: Vec<Checkpoint>,
    pub last_sweep: Vec<SweepVariant>,
    pub active_mask: Option<Selection>,
}

impl Session {
    /// Returns the currently active soft selection mask, if any.
    pub fn active_mask(&self) -> Option<&Selection> {
        self.active_mask.as_ref()
    }

    /// Clears any active selection mask.
    pub fn clear_mask(&mut self) {
        self.active_mask = None;
    }

    /// Current working surface (latest applied checkpoint, or `original`).
    pub fn current_surface(&self) -> &Surface {
        self.checkpoints
            .last()
            .map(|cp| &cp.surface)
            .unwrap_or(&self.original)
    }

    /// Surface immediately before the latest applied checkpoint (or `original`).
    pub fn previous_surface(&self) -> &Surface {
        if self.checkpoints.len() >= 2 {
            &self.checkpoints[self.checkpoints.len() - 2].surface
        } else {
            &self.original
        }
    }

    /// All applied recipe-exportable steps in order.
    pub fn applied_steps(&self) -> Vec<&ChainStep> {
        self.checkpoints
            .iter()
            .filter_map(|cp| cp.step.as_ref())
            .collect()
    }

    /// Returns `true` if any geometry (`transform`) or `composite` op was applied.
    pub fn has_non_recipe_ops(&self) -> bool {
        self.checkpoints.iter().any(|cp| cp.step.is_none())
    }

    /// Descriptions of any non-recipe ops (`transform`, `composite`) in order.
    pub fn non_recipe_ops(&self) -> Vec<&str> {
        self.checkpoints
            .iter()
            .filter(|cp| cp.step.is_none())
            .map(|cp| cp.description.as_str())
            .collect()
    }

    /// Clears `active_mask` if its dimensions no longer match `current_surface()`.
    fn clear_mask_if_dims_mismatch(&mut self) {
        let (w, h) = {
            let s = self.current_surface();
            (s.width(), s.height())
        };
        if let Some(mask) = &self.active_mask
            && (mask.width() != w || mask.height() != h)
        {
            self.active_mask = None;
        }
    }

    /// Pushes a new committed effect step onto the checkpoint stack and clears stale sweep cache.
    pub fn push_step(&mut self, surface: Surface, step: ChainStep) {
        let description = compact_step_label(&step);
        let prev_mask = self.active_mask.clone();
        self.checkpoints.push(Checkpoint {
            surface,
            step: Some(step),
            description,
            active_mask: prev_mask,
        });
        self.last_sweep.clear();
        self.clear_mask_if_dims_mismatch();
    }

    /// Pushes a non-recipe operation (`transform` or `composite`) onto the checkpoint stack.
    pub fn push_op(&mut self, surface: Surface, description: String) {
        let prev_mask = self.active_mask.clone();
        self.checkpoints.push(Checkpoint {
            surface,
            step: None,
            description,
            active_mask: prev_mask,
        });
        self.last_sweep.clear();
        self.clear_mask_if_dims_mismatch();
    }

    /// Pops the last applied checkpoint and restores the active mask from before it.
    /// Returns `true` if a checkpoint was undone.
    pub fn undo(&mut self) -> bool {
        if let Some(popped) = self.checkpoints.pop() {
            self.last_sweep.clear();
            self.active_mask = popped.active_mask;
            self.clear_mask_if_dims_mismatch();
            true
        } else {
            false
        }
    }

    /// Resets the session back to `original` and clears any active mask.
    pub fn reset(&mut self) {
        self.checkpoints.clear();
        self.last_sweep.clear();
        self.active_mask = None;
    }

    /// Looks up a variant by ID (e.g. `"V2"`, case-insensitive) from `last_sweep`.
    pub fn find_sweep_variant(&self, variant_id: &str) -> Option<&SweepVariant> {
        let target = variant_id.trim();
        self.last_sweep
            .iter()
            .find(|v| v.variant_id.eq_ignore_ascii_case(target))
    }

    /// Exports applied effect steps as a valid `vpaint --headless` recipe JSON object:
    /// `{"version": 1, "effects": [...]}`.
    pub fn to_recipe_json(&self) -> Value {
        let effects: Vec<Value> = self
            .checkpoints
            .iter()
            .filter_map(|cp| cp.step.as_ref().map(step_to_json))
            .collect();
        json!({
            "version": RECIPE_VERSION,
            "effects": effects,
        })
    }
}

/// Manages active [`Session`]s and lazily reuses one headless Vulkan GPU engine.
pub struct SessionStore {
    sessions: HashMap<String, Session>,
    next_id: u64,
    gpu_engine: Option<HeadlessEngine>,
    gpu_init_attempted: bool,
    gpu_init_error: Option<String>,
    ai_ctx_override: Option<AiRunContext>,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionStore {
    pub fn new() -> Self {
        Self {
            sessions: HashMap::new(),
            next_id: 1,
            gpu_engine: None,
            gpu_init_attempted: false,
            gpu_init_error: None,
            ai_ctx_override: None,
        }
    }

    /// Overrides the AI run context (used by tests to point at isolated AI dirs/sidecars).
    pub fn set_ai_context_override(&mut self, ctx: AiRunContext) {
        self.ai_ctx_override = Some(ctx);
    }

    /// Opens a new session from an already-loaded or newly-created surface and returns its ID.
    pub fn insert_session(
        &mut self,
        source_path: Option<PathBuf>,
        device: Device,
        surface: Surface,
    ) -> &Session {
        let id = format!("s{}", self.next_id);
        self.next_id += 1;
        let session = Session {
            id: id.clone(),
            source_path,
            device,
            original: surface,
            checkpoints: Vec::new(),
            last_sweep: Vec::new(),
            active_mask: None,
        };
        self.sessions.insert(id.clone(), session);
        self.sessions.get(&id).expect("just inserted")
    }

    pub fn get(&self, session_id: &str) -> Result<&Session, String> {
        self.sessions.get(session_id).ok_or_else(|| {
            format!("unknown session_id `{session_id}` (call session_open or session_create first)")
        })
    }

    pub fn get_mut(&mut self, session_id: &str) -> Result<&mut Session, String> {
        self.sessions.get_mut(session_id).ok_or_else(|| {
            format!("unknown session_id `{session_id}` (call session_open or session_create first)")
        })
    }

    pub fn close(&mut self, session_id: &str) -> Result<bool, String> {
        if self.sessions.remove(session_id).is_some() {
            Ok(true)
        } else {
            Err(format!("unknown session_id `{session_id}`"))
        }
    }

    /// Lazily initializes the shared headless GPU engine once per server lifetime.
    fn ensure_gpu(&mut self) {
        if self.gpu_init_attempted {
            return;
        }
        self.gpu_init_attempted = true;
        match vpaint_gpu::new_headless_engine() {
            Ok(engine) => {
                eprintln!(
                    "vpaint-mcp: headless GPU ready: {} ({})",
                    engine.adapter.name, engine.adapter.backend
                );
                self.gpu_engine = Some(engine);
            }
            Err(err) => {
                eprintln!("vpaint-mcp: headless GPU unavailable ({err}); using CPU fallback");
                self.gpu_init_error = Some(err.to_string());
            }
        }
    }

    /// Runs one classical or AI [`ChainStep`] on `input` reusing the shared GPU engine.
    pub fn run_step(
        &mut self,
        device: Device,
        input: &Surface,
        step: &ChainStep,
        mask: Option<&Selection>,
        ai_timeout_secs: Option<u64>,
    ) -> Result<(Surface, StepRecord), HeadlessError> {
        let needs_wgpu = match step {
            ChainStep::Classical(spec) => !spec.sanitized().runs_on_cpu_only(),
            ChainStep::Ai(_) => false,
        };

        if needs_wgpu && device != Device::Cpu {
            self.ensure_gpu();
            if device == Device::Gpu && self.gpu_engine.is_none() {
                let reason = self
                    .gpu_init_error
                    .clone()
                    .unwrap_or_else(|| "no Vulkan/wgpu adapter available".to_owned());
                return Err(HeadlessError::GpuUnavailable(reason));
            }
        }

        let ai_ctx = if let Some(override_ctx) = &self.ai_ctx_override {
            let mut ctx = override_ctx.clone();
            ctx.device = device;
            if let Some(secs) = ai_timeout_secs {
                ctx.timeout = std::time::Duration::from_secs(secs.clamp(5, 3600));
            }
            ctx
        } else {
            AiRunContext::from_cli(
                device,
                ai_timeout_secs
                    .unwrap_or(DEFAULT_AI_TIMEOUT_SECS)
                    .clamp(5, 3600),
            )
        };

        let mut executor = match (device, self.gpu_engine.as_mut()) {
            (Device::Cpu, _) => Executor::Cpu,
            (Device::Gpu, Some(gpu)) if needs_wgpu => Executor::Gpu {
                engine: &mut gpu.engine,
                strict: true,
            },
            (Device::Auto, Some(gpu)) if needs_wgpu => Executor::Gpu {
                engine: &mut gpu.engine,
                strict: false,
            },
            _ => Executor::Cpu,
        };

        let (surface, mut records) = run_steps(
            input,
            std::slice::from_ref(step),
            mask,
            &mut executor,
            &ai_ctx,
        )?;
        let record = records
            .pop()
            .ok_or_else(|| HeadlessError::Effect("step produced no execution record".to_owned()))?;
        Ok((surface, record))
    }
}

/// Loads a flat single-layer image via `vpaint_io::load_image`, rejecting `.vpaint`
/// projects and multi-layer documents clearly.
pub fn load_flat_image(path: &Path) -> Result<Surface, String> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vpaint"))
    {
        return Err(format!(
            "{}: .vpaint project files are not supported by vpaint-mcp; export a flat image (PNG, JPEG, WebP, etc.) first",
            path.display()
        ));
    }
    let doc = vpaint_io::load_image(path)
        .map_err(|err| format!("failed to load `{}`: {err:#}", path.display()))?;
    if doc.layers().len() != 1 {
        return Err(format!(
            "`{}` has {} layers; vpaint-mcp expects a flat single-layer image",
            path.display(),
            doc.layers().len()
        ));
    }
    let surface = doc.layers()[0].surface.clone();
    if surface.width() == 0 || surface.height() == 0 {
        return Err(format!(
            "`{}` has zero dimensions ({}x{})",
            path.display(),
            surface.width(),
            surface.height()
        ));
    }
    Ok(surface)
}

/// Serializes any [`ChainStep`] back to its canonical `vpaint --headless` JSON form.
pub fn step_to_json(step: &ChainStep) -> Value {
    match step {
        ChainStep::Classical(spec) => {
            serde_json::to_value(spec.sanitized()).unwrap_or_else(|_| json!(effect_name(spec)))
        }
        ChainStep::Ai(ai) => ai_step_to_json(ai),
    }
}

fn ai_step_to_json(step: &AiStep) -> Value {
    let mut ai_obj = Map::new();
    ai_obj.insert("effect".to_owned(), json!(step.effect.as_str()));
    if let Some(model) = &step.model {
        ai_obj.insert("model".to_owned(), json!(model));
    }
    let mut params = Map::new();
    match &step.params {
        AiParams::Inpaint { mask } => {
            if let Some(path) = mask {
                params.insert("mask".to_owned(), json!(path.display().to_string()));
            }
        }
        AiParams::Matte | AiParams::LineArt | AiParams::Deblur => {}
        AiParams::Colorize {
            color_strength,
            original_blend,
            neutralize_cast,
        } => {
            params.insert("color_strength".to_owned(), json!(color_strength));
            params.insert("original_blend".to_owned(), json!(original_blend));
            params.insert("neutralize_cast".to_owned(), json!(neutralize_cast));
        }
        AiParams::ReferenceColorize {
            reference,
            color_strength,
            original_blend,
            neutralize_cast,
        } => {
            params.insert(
                "reference".to_owned(),
                json!(reference.display().to_string()),
            );
            params.insert("color_strength".to_owned(), json!(color_strength));
            params.insert("original_blend".to_owned(), json!(original_blend));
            params.insert("neutralize_cast".to_owned(), json!(neutralize_cast));
        }
        AiParams::Upscale { scale } => {
            if let Some(s) = scale {
                params.insert("scale".to_owned(), json!(s));
            }
        }
        AiParams::Segment { points, decoder } => {
            let pts: Vec<Value> = points
                .iter()
                .map(|&(x, y, foreground)| json!({"x": x, "y": y, "foreground": foreground}))
                .collect();
            params.insert("points".to_owned(), Value::Array(pts));
            if let Some(dec) = decoder {
                params.insert("decoder".to_owned(), json!(dec));
            }
        }
        AiParams::Depth { depth_blur, focus } => {
            if let Some(blur) = depth_blur {
                params.insert("bokeh".to_owned(), json!(true));
                params.insert("depth_blur".to_owned(), json!(blur));
            }
            if let Some(f) = focus {
                params.insert("focus".to_owned(), json!(f));
            }
        }
        AiParams::FaceRestore { blend } => {
            params.insert("blend".to_owned(), json!(blend));
        }
        AiParams::Interpolate { input2, timestep } => {
            params.insert("input2".to_owned(), json!(input2.display().to_string()));
            params.insert("timestep".to_owned(), json!(timestep));
        }
    }
    if !params.is_empty() {
        ai_obj.insert("params".to_owned(), Value::Object(params));
    }
    json!({ "ai": ai_obj })
}

/// Produces a compact, readable label for contact sheet tile headers.
pub fn compact_step_label(step: &ChainStep) -> String {
    match step {
        ChainStep::Classical(spec) => {
            let val = serde_json::to_value(spec.sanitized()).unwrap_or(Value::Null);
            match val {
                Value::String(name) => name,
                Value::Object(map) => {
                    if let Some((name, params)) = map.into_iter().next() {
                        if let Value::Object(fields) = params {
                            let mut parts: Vec<String> = Vec::new();
                            for (k, v) in fields.into_iter().take(3) {
                                let short_k: String = k.chars().take(4).collect();
                                let formatted_v = match v {
                                    Value::Number(n) => {
                                        if let Some(f) = n.as_f64() {
                                            if (f.fract()).abs() < 1e-4 {
                                                format!("{}", f as i64)
                                            } else {
                                                format!("{f:.2}")
                                            }
                                        } else {
                                            n.to_string()
                                        }
                                    }
                                    Value::Bool(b) => if b { "T" } else { "F" }.to_owned(),
                                    Value::String(s) => s,
                                    other => other.to_string(),
                                };
                                parts.push(format!("{short_k}={formatted_v}"));
                            }
                            if parts.is_empty() {
                                name
                            } else {
                                format!("{name} {}", parts.join(" "))
                            }
                        } else {
                            name
                        }
                    } else {
                        effect_name(spec)
                    }
                }
                _ => effect_name(spec),
            }
        }
        ChainStep::Ai(ai) => match &ai.model {
            Some(model) => format!("ai:{} {}", ai.effect.as_str(), model),
            None => format!("ai:{}", ai.effect.as_str()),
        },
    }
}

static RECIPE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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

/// Atomically writes a pretty-printed JSON file via temp file + rename.
pub fn write_atomic_json(path: &Path, value: &Value) -> Result<(), String> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    if !parent.is_dir() {
        return Err(format!(
            "recipe output directory `{}` does not exist",
            parent.display()
        ));
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("recipe path `{}` has no file name", path.display()))?
        .to_string_lossy();
    let payload = serde_json::to_string_pretty(value)
        .map_err(|err| format!("failed to serialize recipe JSON: {err}"))?;

    let mut tmp_path = None;
    for _ in 0..16 {
        let unique = RECIPE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut name = OsString::from(".");
        name.push(format!(
            "{file_name}.vpaint-mcp.{}.{unique}.tmp",
            std::process::id()
        ));
        let candidate = parent.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(err) = file
                    .write_all(payload.as_bytes())
                    .and_then(|()| file.write_all(b"\n"))
                    .and_then(|()| file.flush())
                {
                    let _ = fs::remove_file(&candidate);
                    return Err(format!("failed writing recipe `{}`: {err}", path.display()));
                }
                tmp_path = Some(candidate);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!(
                    "cannot create temp recipe file in `{}`: {err}",
                    parent.display()
                ));
            }
        }
    }
    let tmp = tmp_path.ok_or_else(|| {
        format!(
            "could not reserve unique temp recipe file in `{}`",
            parent.display()
        )
    })?;
    if let Err(err) = rename_with_retry(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to move recipe into `{}`: {err}",
            path.display()
        ));
    }
    Ok(())
}
