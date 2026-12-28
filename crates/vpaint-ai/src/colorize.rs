//! External colorization (installed AI Colorize packs and DACoN reference
//! colorize), shared by the editor and `vpaint --headless`.
//!
//! The installed colorize runtime is run one-shot with
//! [`INSTALLED_COLORIZE_ARGS`]; DACoN prefers a persistent `--serve` daemon
//! and falls back to a one-shot command for older packs. No shell is used and
//! nothing is downloaded.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Argument template the editor uses for an installed AI Colorize pack.
pub const INSTALLED_COLORIZE_ARGS: &str =
    "--effect colorize --input {input} --output {output} --model {model}";
/// Timeout the editor uses for AI Colorize.
pub const COLORIZE_TIMEOUT: Duration = Duration::from_secs(120);
/// Timeout the editor uses for Reference Colorize (DACoN).
pub const REFERENCE_COLORIZE_TIMEOUT: Duration = Duration::from_secs(600);

/// Splits a command template into arguments (quotes and backslash escapes;
/// never a shell).
pub fn split_external_command(input: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escape = false;
    for ch in input.chars() {
        if escape {
            current.push(ch);
            escape = false;
        } else if ch == '\\' {
            escape = true;
        } else if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                result.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if escape {
        current.push('\\');
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

pub fn build_arguments(
    template: &str,
    input: &Path,
    output: &Path,
    model: &str,
) -> Result<Vec<String>, String> {
    if !template.contains("{input}") || !template.contains("{output}") {
        return Err("The command must contain {input} and {output}.".to_owned());
    }
    if template.contains("{model}") && model.trim().is_empty() {
        return Err("This preset needs a local model path. Nothing is downloaded.".to_owned());
    }
    let tokens = split_external_command(template);
    let mut args = Vec::new();
    for token in tokens {
        let replaced = token
            .replace("{input}", &input.display().to_string())
            .replace("{output}", &output.display().to_string())
            .replace("{model}", model.trim());
        if !replaced.is_empty() {
            args.push(replaced);
        }
    }
    if args.is_empty() {
        return Err("The command has no arguments.".to_owned());
    }
    Ok(args)
}

pub fn validate_program(program: &str) -> Result<(), String> {
    let program = program.trim();
    if program.is_empty() {
        return Err("Set the external program path before running.".to_owned());
    }
    if program.contains('\0') {
        return Err("The program path is invalid.".to_owned());
    }
    Ok(())
}

/// Run a command until it exits, the timeout elapses, or `cancel` is set.
pub fn run_command(
    program: &str,
    args: &[String],
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<(), String> {
    validate_program(program)?;
    let mut cmd = Command::new(program.trim());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|error| format!("Could not start {program}: {error}"))?;
    let stderr_log = drain_stderr(child.stderr.take());
    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Colorization cancelled.".to_owned());
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "Colorization timed out after {} seconds.",
                timeout.as_secs()
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(format_command_error(status, &stderr_log.lock_text()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(error) => return Err(format!("Could not wait for the colorizer: {error}")),
        }
    }
}

struct StderrLog {
    text: Arc<Mutex<String>>,
}

impl StderrLog {
    fn lock_text(&self) -> String {
        self.text
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }
}

fn drain_stderr(pipe: Option<std::process::ChildStderr>) -> StderrLog {
    let text = Arc::new(Mutex::new(String::new()));
    let slot = Arc::clone(&text);
    if let Some(mut pipe) = pipe {
        let _ = std::thread::Builder::new()
            .name("vpaint-ai-stderr".to_owned())
            .spawn(move || {
                let mut buf = [0_u8; 512];
                loop {
                    match std::io::Read::read(&mut pipe, &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            let mut stored =
                                slot.lock().unwrap_or_else(|poison| poison.into_inner());
                            if stored.len() < 2048 {
                                stored.push_str(&String::from_utf8_lossy(&buf[..read]));
                            }
                        }
                    }
                }
            });
    }
    StderrLog { text }
}

fn format_command_error(status: std::process::ExitStatus, stderr: &str) -> String {
    let stderr = stderr.trim();
    if stderr.is_empty() {
        format!("External colorizer exited with {status}.")
    } else {
        format!("External colorizer exited with {status}: {stderr}")
    }
}

pub struct DaconDaemon {
    program: String,
    model: String,
    device_label: String,
    gpu_used: bool,
    child: std::process::Child,
    stdin: Option<std::io::BufWriter<std::process::ChildStdin>>,
    line_rx: std::sync::mpsc::Receiver<Option<String>>,
}

pub type DaconDaemonSlot = Arc<Mutex<Option<DaconDaemon>>>;

pub fn new_dacon_daemon_slot() -> DaconDaemonSlot {
    Arc::new(Mutex::new(None))
}

impl DaconDaemon {
    /// Device reported by the daemon's ready line (`cpu` until known).
    pub fn device_label(&self) -> &str {
        &self.device_label
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn spawn(
        program: &str,
        model: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        validate_program(program)?;
        let mut cmd = Command::new(program.trim());
        cmd.args(["--serve", "--model", model.trim(), "--device", "auto"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|error| format!("Could not start {program}: {error}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "DACoN daemon stdin unavailable.".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "DACoN daemon stdout unavailable.".to_owned())?;
        let stderr_log = drain_stderr(child.stderr.take());

        let (tx, rx) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("vpaint-dacon-stdout".to_owned())
            .spawn(move || {
                use std::io::BufRead;
                let mut reader = std::io::BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => {
                            let _ = tx.send(None);
                            break;
                        }
                        Ok(_) => {
                            if tx.send(Some(line.trim_end().to_owned())).is_err() {
                                break;
                            }
                        }
                    }
                }
            });

        let mut daemon = Self {
            program: program.trim().to_owned(),
            model: model.trim().to_owned(),
            device_label: "cpu".to_owned(),
            gpu_used: false,
            child,
            stdin: Some(std::io::BufWriter::new(stdin)),
            line_rx: rx,
        };

        let started = Instant::now();
        let ready_line = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Colorization cancelled.".to_owned());
            }
            if started.elapsed() > timeout {
                return Err(format!(
                    "DACoN daemon startup timed out after {} seconds.",
                    timeout.as_secs()
                ));
            }
            match daemon.line_rx.recv_timeout(Duration::from_millis(40)) {
                Ok(Some(line)) => {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&line)
                        && val.get("ready").and_then(|v| v.as_bool()) == Some(true)
                    {
                        break val;
                    }
                }
                Ok(None) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let err = stderr_log.lock_text();
                    let err = err.trim();
                    return Err(if err.is_empty() {
                        "DACoN daemon exited before ready.".to_owned()
                    } else {
                        format!("DACoN daemon exited before ready: {err}")
                    });
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        };

        if let Some(dev) = ready_line.get("device").and_then(|v| v.as_str()) {
            daemon.device_label = dev.to_owned();
        }
        if let Some(gpu) = ready_line.get("gpu_used").and_then(|v| v.as_bool()) {
            daemon.gpu_used = gpu;
        }
        Ok(daemon)
    }

    fn run_request(
        &mut self,
        input: &Path,
        reference: &Path,
        output: &Path,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        use std::io::Write;
        let payload = serde_json::json!({
            "input": input.display().to_string(),
            "reference": reference.display().to_string(),
            "output": output.display().to_string(),
        });
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("DACoN daemon stdin closed.".to_owned());
        };
        writeln!(stdin, "{payload}")
            .and_then(|()| stdin.flush())
            .map_err(|error| format!("DACoN daemon write failed: {error}"))?;

        let started = Instant::now();
        let response = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Colorization cancelled.".to_owned());
            }
            if started.elapsed() > timeout {
                return Err(format!(
                    "Colorization timed out after {} seconds.",
                    timeout.as_secs()
                ));
            }
            match self.line_rx.recv_timeout(Duration::from_millis(40)) {
                Ok(Some(line)) => {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&line)
                        && val.get("ok").is_some()
                    {
                        break val;
                    }
                }
                Ok(None) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("DACoN daemon disconnected mid-inference.".to_owned());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        };

        parse_dacon_response(&response, &self.device_label, self.gpu_used)
    }
}

impl Drop for DaconDaemon {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn parse_dacon_response(
    response: &serde_json::Value,
    default_device: &str,
    default_gpu: bool,
) -> Result<String, String> {
    if response.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let msg = response
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("DACoN inference failed");
        return Err(msg.to_owned());
    }
    let device = response
        .get("device")
        .and_then(|v| v.as_str())
        .unwrap_or(default_device);
    let gpu_used = response
        .get("gpu_used")
        .and_then(|v| v.as_bool())
        .unwrap_or(default_gpu);
    let elapsed_ms = response
        .get("elapsed_ms")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let ref_cached = response
        .get("ref_cached")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let amp = response.get("amp").and_then(|v| v.as_str()).unwrap_or("");
    let hw = if gpu_used {
        format!("GPU ({device})")
    } else if !amp.is_empty() && amp != "fp32" {
        format!("CPU ({amp})")
    } else {
        "CPU".to_owned()
    };
    let time_str = if elapsed_ms >= 1000 {
        format!("{:.1}s", elapsed_ms as f64 / 1000.0)
    } else {
        format!("{elapsed_ms} ms")
    };
    if ref_cached {
        Ok(format!("{hw}, {time_str}, ref cached"))
    } else {
        Ok(format!("{hw}, {time_str}"))
    }
}

/// Argument vector for a one-shot DACoN reference colorize invocation.
pub fn dacon_oneshot_args(
    input: &Path,
    reference: &Path,
    output: &Path,
    model: &str,
    device: &str,
) -> Vec<String> {
    vec![
        "--input".to_owned(),
        input.display().to_string(),
        "--reference".to_owned(),
        reference.display().to_string(),
        "--output".to_owned(),
        output.display().to_string(),
        "--model".to_owned(),
        model.trim().to_owned(),
        "--device".to_owned(),
        crate::invoke::normalize_device(device).to_owned(),
    ]
}

/// Runs a single one-shot DACoN reference colorize job on an in-memory surface,
/// enforcing `timeout` (killing the child on expiry) and cleaning up all
/// temporary files on every exit path.
pub fn run_dacon_oneshot_surface(
    program: &str,
    model: &str,
    source: &vpaint_core::Surface,
    reference: &Path,
    device: &str,
    timeout: Duration,
) -> Result<vpaint_core::Surface, crate::invoke::InvokeError> {
    let program = program.trim();
    crate::invoke::validate_sidecar(program, model)
        .map_err(crate::invoke::InvokeError::InvalidConfig)?;
    crate::invoke::ensure_executable(Path::new(program));

    static DACON_TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = DACON_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vpaint-dacon-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|err| crate::invoke::InvokeError::Io(err.to_string()))?;

    struct TempCleanup(std::path::PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = TempCleanup(dir.clone());

    let input = dir.join("dacon-in.png");
    let output = dir.join("dacon-out.png");
    crate::invoke::write_png(&input, source).map_err(crate::invoke::InvokeError::Io)?;
    let args = dacon_oneshot_args(&input, reference, &output, model, device);
    crate::invoke::run_program_detailed(program, "reference_colorize", &args, timeout)?;
    vpaint_io::load_image(&output)
        .map_err(|err| crate::invoke::InvokeError::OutputLoad(format!("{err}")))
        .map(|doc| doc.active_layer().surface.clone())
}

/// Runs one DACoN request, reusing (or spawning) the daemon in `daemon_slot`.
/// Older single-shot packs without `--serve` fall back to a one-shot command.
#[allow(clippy::too_many_arguments)]
pub fn run_dacon_with_daemon(
    daemon_slot: &DaconDaemonSlot,
    program: &str,
    model: &str,
    input: &Path,
    reference: &Path,
    output: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Option<String>, String> {
    let mut existing = daemon_slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take();
    if let Some(ref mut daemon) = existing
        && (daemon.program != program.trim() || daemon.model != model.trim() || !daemon.is_alive())
    {
        existing = None;
    }

    let mut daemon = match existing {
        Some(d) => d,
        None => match DaconDaemon::spawn(program, model, timeout, cancel) {
            Ok(d) => d,
            Err(err) if err.contains("cancelled") => return Err(err),
            Err(_) => {
                // Graceful fallback for older single-shot dacon-sidecar packs
                // that do not support --serve.
                let oneshot_args = dacon_oneshot_args(input, reference, output, model, "auto");
                run_command(program, &oneshot_args, timeout, cancel)?;
                return Ok(None);
            }
        },
    };

    match daemon.run_request(input, reference, output, timeout, cancel) {
        Ok(summary) => {
            *daemon_slot
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(daemon);
            Ok(Some(summary))
        }
        Err(err) => {
            // Drop daemon (kills child if stuck/cancelled) so next run respawns cleanly.
            drop(daemon);
            Err(err)
        }
    }
}

#[doc(hidden)]
pub fn srgb_to_lab(rgb: [u8; 3]) -> (f32, f32, f32) {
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
    let z = (0.0193339 * r + 0.119_192 * g + 0.9503041 * b) / 1.08883;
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
    let g = -0.969_266 * x + 1.8760108 * y + 0.0415560 * z;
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

/// AI Colorize "Color strength", "Blend with original" and "Neutralize color
/// cast" post-processing (alpha is taken from `source`).
pub fn apply_colorize_settings(
    surface: &mut vpaint_core::Surface,
    source: &vpaint_core::Surface,
    color_strength: f32,
    original_blend: f32,
    neutralize_cast: bool,
) {
    let strength = color_strength.clamp(0.0, 2.0);
    let blend = original_blend.clamp(0.0, 1.0);
    if (strength - 1.0).abs() < f32::EPSILON && !neutralize_cast && blend <= f32::EPSILON {
        return;
    }
    let mut lab = Vec::with_capacity(surface.pixels().len());
    let mut sum_a = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut count = 0usize;
    for pixel in surface.pixels() {
        let (l, a, b) = srgb_to_lab([pixel.r, pixel.g, pixel.b]);
        lab.push((l, a, b));
        if pixel.a > 0 {
            sum_a += f64::from(a);
            sum_b += f64::from(b);
            count += 1;
        }
    }
    let (mean_a, mean_b) = if neutralize_cast && count > 0 {
        ((sum_a / count as f64) as f32, (sum_b / count as f64) as f32)
    } else {
        (0.0, 0.0)
    };
    let source_pixels = source.pixels();
    for (index, pixel) in surface.pixels_mut().iter_mut().enumerate() {
        let (l, a, b) = lab[index];
        let rgb = lab_to_srgb(l, (a - mean_a) * strength, (b - mean_b) * strength);
        let original = source_pixels[index];
        pixel.r = lerp_u8(rgb[0], original.r, blend);
        pixel.g = lerp_u8(rgb[1], original.g, blend);
        pixel.b = lerp_u8(rgb[2], original.b, blend);
        pixel.a = original.a;
    }
}

pub fn lerp_u8(from: u8, to: u8, coverage: f32) -> u8 {
    let mixed = f32::from(from) + (f32::from(to) - f32::from(from)) * coverage.clamp(0.0, 1.0);
    mixed.round().clamp(0.0, 255.0) as u8
}
