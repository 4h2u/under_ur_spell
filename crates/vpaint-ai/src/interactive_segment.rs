//! Persistent client for `vpaint-ai-sidecar --interactive-segment`, with
//! automatic fallback to one-shot `--effect segment` when an older sidecar
//! binary does not support the worker protocol.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vpaint_core::{Selection, Surface, SurfaceRevision};

use crate::invoke::{
    EXTRA_EFFECT_TIMEOUT, InvokeError, SamPromptPoint, SegmentGranularity, SidecarJob,
    ensure_executable, format_sam_prompt_points, mask_surface_to_selection, normalize_device,
    run_sidecar_job_detailed, validate_sidecar, write_png,
};

static WORKER_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Result of a single interactive or fallback MobileSAM segmentation request.
#[derive(Clone, Debug)]
pub struct SegmentResponse {
    pub selection: Selection,
    pub mask_count: usize,
    pub selected_index: usize,
    pub ious: Vec<f32>,
    pub used_worker: bool,
    pub encode_ms: Option<u64>,
    pub decode_ms: u64,
}

struct WorkerProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// Reusable handle to an interactive MobileSAM sidecar worker.
pub struct InteractiveSegmentClient {
    program: String,
    encoder: PathBuf,
    decoder: PathBuf,
    device: String,
    child: Option<WorkerProcess>,
    cached_key: Option<(u64, SurfaceRevision, u32, u32)>,
    last_used: Instant,
    worker_unsupported: bool,
}

impl InteractiveSegmentClient {
    pub fn new(
        program: impl Into<String>,
        encoder: impl Into<PathBuf>,
        decoder: impl Into<PathBuf>,
        device: impl Into<String>,
    ) -> Self {
        Self {
            program: program.into(),
            encoder: encoder.into(),
            decoder: decoder.into(),
            device: device.into(),
            child: None,
            cached_key: None,
            last_used: Instant::now(),
            worker_unsupported: false,
        }
    }

    pub fn matches_config(
        &self,
        program: &str,
        encoder: &Path,
        decoder: &Path,
        device: &str,
    ) -> bool {
        self.program == program
            && self.encoder == encoder
            && self.decoder == decoder
            && normalize_device(&self.device) == normalize_device(device)
    }

    pub fn is_alive(&mut self) -> bool {
        if let Some(worker) = self.child.as_mut() {
            matches!(worker.child.try_wait(), Ok(None))
        } else {
            false
        }
    }

    pub fn has_cached_embedding(&self, key: (u64, SurfaceRevision, u32, u32)) -> bool {
        self.cached_key == Some(key)
    }

    pub fn worker_unsupported(&self) -> bool {
        self.worker_unsupported
    }

    #[allow(clippy::too_many_arguments)]
    pub fn segment(
        &mut self,
        cache_key: (u64, SurfaceRevision),
        surface: &Surface,
        points: &[SamPromptPoint],
        mask_index: Option<usize>,
        granularity: SegmentGranularity,
        use_prev_mask: bool,
        cancel: &AtomicBool,
    ) -> Result<SegmentResponse, InvokeError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(InvokeError::Cancelled {
                effect: "segment".to_owned(),
            });
        }
        if points.is_empty() {
            return Err(InvokeError::InvalidConfig(
                "Smart Select requires at least one prompt point.".to_owned(),
            ));
        }
        let encoder_str = self.encoder.display().to_string();
        validate_sidecar(self.program.trim(), &encoder_str).map_err(InvokeError::InvalidConfig)?;

        if !self.worker_unsupported {
            match self.segment_via_worker(
                cache_key,
                surface,
                points,
                mask_index,
                granularity,
                use_prev_mask,
                cancel,
            ) {
                Ok(resp) => {
                    self.last_used = Instant::now();
                    return Ok(resp);
                }
                Err(InvokeError::Cancelled { effect }) => {
                    return Err(InvokeError::Cancelled { effect });
                }
                Err(_) if self.worker_unsupported => {
                    // Older sidecar rejected --interactive-segment; fall through to one-shot.
                }
                Err(err) => return Err(err),
            }
        }

        let resp = self.segment_oneshot(surface, points, mask_index, granularity, cancel)?;
        self.last_used = Instant::now();
        Ok(resp)
    }

    fn ensure_worker(&mut self, cancel: &AtomicBool) -> Result<(), InvokeError> {
        if self.is_alive() {
            return Ok(());
        }
        self.child = None;
        self.cached_key = None;

        let program_path = Path::new(self.program.trim());
        ensure_executable(program_path);
        let mut cmd = Command::new(program_path);
        cmd.args([
            "--interactive-segment",
            "--model",
            &self.encoder.display().to_string(),
            "--decoder",
            &self.decoder.display().to_string(),
            "--device",
            normalize_device(&self.device),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|err| InvokeError::SpawnFailed {
            program: self.program.trim().to_owned(),
            detail: err.to_string(),
        })?;
        let stdin = child.stdin.take().ok_or_else(|| InvokeError::SpawnFailed {
            program: self.program.trim().to_owned(),
            detail: "missing stdin pipe".to_owned(),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| InvokeError::SpawnFailed {
            program: self.program.trim().to_owned(),
            detail: "missing stdout pipe".to_owned(),
        })?;
        let mut stdout = BufReader::new(stdout);
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(InvokeError::Cancelled {
                effect: "segment".to_owned(),
            });
        }

        let mut line = String::new();
        let n = stdout.read_line(&mut line).map_err(|err| {
            let _ = child.kill();
            let _ = child.wait();
            InvokeError::Io(format!("worker handshake read failed: {err}"))
        })?;
        if n == 0 {
            let status = child.wait().ok();
            self.worker_unsupported = true;
            return Err(InvokeError::ExitFailed {
                effect: "segment".to_owned(),
                exit_code: status.and_then(|s| s.code()),
                status: status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "exited".to_owned()),
                stderr: "interactive worker unsupported".to_owned(),
            });
        }
        let parsed: Result<Value, _> = serde_json::from_str(line.trim());
        match parsed {
            Ok(v)
                if v.get("ok").and_then(Value::as_bool) == Some(true)
                    && v.get("ready").and_then(Value::as_bool) == Some(true) =>
            {
                self.child = Some(WorkerProcess {
                    child,
                    stdin,
                    stdout,
                });
                Ok(())
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                self.worker_unsupported = true;
                Err(InvokeError::Io("worker did not emit ready handshake".into()))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn segment_via_worker(
        &mut self,
        cache_key: (u64, SurfaceRevision),
        surface: &Surface,
        points: &[SamPromptPoint],
        mask_index: Option<usize>,
        granularity: SegmentGranularity,
        use_prev_mask: bool,
        cancel: &AtomicBool,
    ) -> Result<SegmentResponse, InvokeError> {
        self.ensure_worker(cancel)?;
        let full_key = (cache_key.0, cache_key.1, surface.width(), surface.height());
        let temp_dir = WorkerTempDir::create()?;
        let mut encode_ms = None;

        if self.cached_key != Some(full_key) {
            let in_path = temp_dir.0.join("input.png");
            write_png(&in_path, surface).map_err(InvokeError::Io)?;
            let req = json!({
                "cmd": "encode",
                "input": in_path.display().to_string(),
            });
            let resp = self.send_command(&req, cancel)?;
            if resp.get("ok").and_then(Value::as_bool) != Some(true) {
                let msg = resp
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("encode failed");
                return Err(InvokeError::Io(msg.to_owned()));
            }
            encode_ms = resp.get("encode_ms").and_then(Value::as_u64);
            self.cached_key = Some(full_key);
        }

        if cancel.load(Ordering::Relaxed) {
            return Err(InvokeError::Cancelled {
                effect: "segment".to_owned(),
            });
        }

        let out_path = temp_dir.0.join("mask.png");
        let pts_json: Vec<Value> = points
            .iter()
            .map(|p| json!([p.x, p.y, p.label]))
            .collect();
        let req = json!({
            "cmd": "decode",
            "points": pts_json,
            "output": out_path.display().to_string(),
            "mask_index": mask_index,
            "granularity": granularity.as_str(),
            "use_prev_mask": use_prev_mask,
        });
        let resp = self.send_command(&req, cancel)?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            let msg = resp
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("decode failed");
            return Err(InvokeError::Io(msg.to_owned()));
        }

        let doc = vpaint_io::load_image(&out_path)
            .map_err(|err| InvokeError::OutputLoad(err.to_string()))?;
        let mask_surface = doc.active_layer().surface.clone();
        let selection = mask_surface_to_selection(&mask_surface).ok_or_else(|| {
            InvokeError::OutputLoad("Smart Select returned an invalid mask.".to_owned())
        })?;
        let mask_count = resp
            .get("mask_count")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as usize;
        let selected_index = resp
            .get("selected_index")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let ious: Vec<f32> = resp
            .get("ious")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_f64().map(|f| f as f32))
                    .collect()
            })
            .unwrap_or_default();
        let decode_ms = resp.get("decode_ms").and_then(Value::as_u64).unwrap_or(0);

        Ok(SegmentResponse {
            selection,
            mask_count,
            selected_index,
            ious,
            used_worker: true,
            encode_ms,
            decode_ms,
        })
    }

    fn send_command(&mut self, req: &Value, cancel: &AtomicBool) -> Result<Value, InvokeError> {
        let line = serde_json::to_string(req)
            .map_err(|err| InvokeError::Io(format!("json encode failed: {err}")))?;
        let worker = self
            .child
            .as_mut()
            .ok_or_else(|| InvokeError::Io("interactive worker is not running".to_owned()))?;
        if let Err(err) = writeln!(worker.stdin, "{line}").and_then(|()| worker.stdin.flush()) {
            self.kill_worker();
            return Err(InvokeError::Io(format!("worker write failed: {err}")));
        }
        let mut resp_line = String::new();
        if let Err(err) = worker.stdout.read_line(&mut resp_line) {
            self.kill_worker();
            return Err(InvokeError::Io(format!("worker read failed: {err}")));
        }
        if cancel.load(Ordering::Relaxed) {
            self.kill_worker();
            return Err(InvokeError::Cancelled {
                effect: "segment".to_owned(),
            });
        }
        if resp_line.is_empty() {
            self.kill_worker();
            return Err(InvokeError::Io("worker closed stdout unexpectedly".to_owned()));
        }
        serde_json::from_str(resp_line.trim()).map_err(|err| {
            self.kill_worker();
            InvokeError::Io(format!("worker returned invalid JSON: {err}"))
        })
    }

    fn segment_oneshot(
        &self,
        surface: &Surface,
        points: &[SamPromptPoint],
        mask_index: Option<usize>,
        granularity: SegmentGranularity,
        cancel: &AtomicBool,
    ) -> Result<SegmentResponse, InvokeError> {
        let started = Instant::now();
        let encoder_str = self.encoder.display().to_string();
        let points_str = format_sam_prompt_points(points);
        let mut job = SidecarJob::new(
            self.program.trim(),
            "segment",
            &encoder_str,
            &self.device,
            surface,
            EXTRA_EFFECT_TIMEOUT,
        );
        job.decoder = Some(&self.decoder);
        job.points = Some(&points_str);
        job.mask_index = mask_index;
        job.granularity = Some(granularity);
        job.cancel = Some(cancel);
        let mask_surface = run_sidecar_job_detailed(&job)?;
        let selection = mask_surface_to_selection(&mask_surface).ok_or_else(|| {
            InvokeError::OutputLoad("Smart Select returned an invalid mask.".to_owned())
        })?;
        Ok(SegmentResponse {
            selection,
            mask_count: 1,
            selected_index: 0,
            ious: Vec::new(),
            used_worker: false,
            encode_ms: None,
            decode_ms: started.elapsed().as_millis() as u64,
        })
    }

    fn kill_worker(&mut self) {
        if let Some(mut worker) = self.child.take() {
            let _ = worker.child.kill();
            let _ = worker.child.wait();
        }
        self.cached_key = None;
    }

    pub fn shutdown(&mut self) {
        if let Some(mut worker) = self.child.take() {
            let _ = writeln!(worker.stdin, "{{\"cmd\":\"quit\"}}");
            let _ = worker.stdin.flush();
            let deadline = Instant::now() + Duration::from_millis(250);
            loop {
                if matches!(worker.child.try_wait(), Ok(Some(_)) | Err(_)) {
                    break;
                }
                if Instant::now() >= deadline {
                    let _ = worker.child.kill();
                    let _ = worker.child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.cached_key = None;
    }

    pub fn shutdown_if_idle(&mut self, max_idle: Duration) -> bool {
        if self.child.is_some() && self.last_used.elapsed() >= max_idle {
            self.shutdown();
            return true;
        }
        false
    }
}

impl Drop for InteractiveSegmentClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct WorkerTempDir(PathBuf);

impl WorkerTempDir {
    fn create() -> Result<Self, InvokeError> {
        let seq = WORKER_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "vpaint-seg-worker-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).map_err(|err| InvokeError::Io(err.to_string()))?;
        Ok(Self(dir))
    }
}

impl Drop for WorkerTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use vpaint_core::{Point, Rgba8};

    fn test_surface(color: Rgba8) -> Surface {
        let mut s = Surface::transparent(12, 12);
        for y in 0..12 {
            for x in 0..12 {
                s.set(Point::new(x, y), color);
            }
        }
        s
    }

    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[test]
    fn worker_encodes_once_per_revision_and_reencodes_on_change() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint-int-client-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("encode_count.txt");
        let enc = dir.join("enc.onnx");
        let dec = dir.join("dec.onnx");
        let sample = dir.join("sample.png");
        std::fs::write(&enc, b"dummy").unwrap();
        std::fs::write(&dec, b"dummy").unwrap();
        write_png(&sample, &test_surface(Rgba8::WHITE)).unwrap();

        let script = write_script(
            &dir,
            "mock_worker.py",
            &format!(
                r#"#!/usr/bin/env python3
import json, shutil, sys
log = {log:?}
sample = {sample:?}
print(json.dumps({{"ok": True, "ready": True, "protocol": 1, "neural": False}}), flush=True)
for line in sys.stdin:
    req = json.loads(line)
    cmd = req.get("cmd")
    if cmd == "encode":
        with open(log, "a") as f:
            f.write("enc\n")
        print(json.dumps({{"ok": True, "cmd": "encode", "width": 12, "height": 12, "encode_ms": 5}}), flush=True)
    elif cmd == "decode":
        shutil.copy(sample, req["output"])
        idx = req.get("mask_index")
        if idx is None:
            gran = req.get("granularity", "auto")
            idx = 1 if gran == "small" else (2 if gran == "large" else 0)
        print(json.dumps({{"ok": True, "cmd": "decode", "mask_count": 3, "selected_index": idx, "ious": [0.9, 0.7, 0.5], "decode_ms": 2}}), flush=True)
    elif cmd == "quit":
        print(json.dumps({{"ok": True, "cmd": "quit"}}), flush=True)
        break
"#,
                log = log.display().to_string(),
                sample = sample.display().to_string()
            ),
        );

        let mut client = InteractiveSegmentClient::new(script.display().to_string(), &enc, &dec, "cpu");
        let s1 = test_surface(Rgba8::opaque(20, 40, 60));
        let rev1 = s1.revision();
        let cancel = AtomicBool::new(false);

        let r1 = client
            .segment(
                (1, rev1),
                &s1,
                &[SamPromptPoint::fg(6, 6)],
                None,
                SegmentGranularity::Auto,
                false,
                &cancel,
            )
            .unwrap();
        assert!(r1.used_worker);
        assert_eq!(r1.mask_count, 3);
        assert_eq!(r1.selected_index, 0);
        assert_eq!(r1.encode_ms, Some(5));

        let r2 = client
            .segment(
                (1, rev1),
                &s1,
                &[SamPromptPoint::fg(6, 6)],
                None,
                SegmentGranularity::Large,
                true,
                &cancel,
            )
            .unwrap();
        assert!(r2.used_worker);
        assert_eq!(r2.selected_index, 2);
        assert_eq!(r2.encode_ms, None, "second decode must reuse cached embedding");

        let s2 = test_surface(Rgba8::opaque(80, 90, 100));
        let rev2 = s2.revision();
        let r3 = client
            .segment(
                (1, rev2),
                &s2,
                &[SamPromptPoint::fg(4, 4)],
                None,
                SegmentGranularity::Small,
                false,
                &cancel,
            )
            .unwrap();
        assert_eq!(r3.selected_index, 1);
        assert_eq!(r3.encode_ms, Some(5), "new revision must trigger re-encode");

        let count = std::fs::read_to_string(&log).unwrap().lines().count();
        assert_eq!(count, 2);
        client.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_to_oneshot_when_worker_flag_unsupported() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint-int-fallback-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let enc = dir.join("enc.onnx");
        let dec = dir.join("dec.onnx");
        let sample = dir.join("sample.png");
        std::fs::write(&enc, b"dummy").unwrap();
        std::fs::write(&dec, b"dummy").unwrap();
        write_png(&sample, &test_surface(Rgba8::WHITE)).unwrap();

        let script = write_script(
            &dir,
            "old_sidecar.py",
            &format!(
                r#"#!/usr/bin/env python3
import shutil, sys
if "--interactive-segment" in sys.argv:
    sys.stderr.write("unknown argument --interactive-segment\n")
    sys.exit(2)
out_idx = sys.argv.index("--output") + 1
shutil.copy({sample:?}, sys.argv[out_idx])
"#,
                sample = sample.display().to_string()
            ),
        );

        let mut client = InteractiveSegmentClient::new(script.display().to_string(), &enc, &dec, "cpu");
        let s = test_surface(Rgba8::opaque(10, 20, 30));
        let cancel = AtomicBool::new(false);
        let resp = client
            .segment(
                (1, s.revision()),
                &s,
                &[SamPromptPoint::fg(5, 5)],
                None,
                SegmentGranularity::Auto,
                false,
                &cancel,
            )
            .unwrap();
        assert!(!resp.used_worker);
        assert!(client.worker_unsupported());
        assert!(!resp.selection.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
