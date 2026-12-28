//! Integration tests for `vpaint --headless`: run the real `vpaint` binary as
//! a subprocess with `DISPLAY` and `WAYLAND_DISPLAY` removed.
//!
//! The GPU variant runs when a headless Vulkan adapter exists (checked with
//! `vpaint_gpu::new_headless_engine`, the same constructor the CLI uses) and
//! otherwise prints an explicit SKIP reason.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use vpaint_core::{Document, EffectSpec, Rgba8, Surface, apply_effect};

const VPAINT: &str = env!("CARGO_BIN_EXE_vpaint");

/// Same per-channel tolerance as the `vpaint-gpu` effect parity tests.
const GPU_TOLERANCE: i16 = 2;

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("vpaint-headless-cli-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn test_image() -> Surface {
    let (width, height) = (16u32, 11u32);
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            pixels.push(Rgba8::new(
                (x * 15 + y * 3) as u8,
                (y * 23) as u8,
                (240 - x * 11) as u8,
                [255u8, 128, 200, 64, 255, 17][((x + y) % 6) as usize],
            ));
        }
    }
    Surface::from_pixels(width, height, pixels).unwrap()
}

fn save(surface: &Surface, path: &Path) {
    vpaint_io::save_image(&Document::from_surface(surface.clone(), "t"), path).unwrap();
}

fn load(path: &Path) -> Surface {
    let doc = vpaint_io::load_image(path).unwrap();
    assert_eq!(doc.layers().len(), 1);
    doc.layers()[0].surface.clone()
}

/// What PNG export + import makes of a surface.
fn png_roundtrip(surface: &Surface, dir: &TestDir) -> Surface {
    let path = dir.file("roundtrip-scratch.png");
    save(surface, &path);
    let loaded = load(&path);
    fs::remove_file(&path).unwrap();
    loaded
}

/// Runs `vpaint` without any display and with a private runtime dir so a
/// single-instance socket, if one were created, would be detected.
fn vpaint(args: &[&str], runtime_dir: &Path) -> Output {
    Command::new(VPAINT)
        .args(args)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("VPAINT_NO_DETACH")
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .output()
        .expect("spawn vpaint")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const CHAIN: [&str; 4] = [
    r#"{"brightness_contrast":{"brightness":0.1,"contrast":0.2}}"#,
    r#"{"gaussian_blur":{"radius":1.5}}"#,
    r#""invert""#,
    r#""grayscale""#,
];

fn chain_specs() -> [EffectSpec; 4] {
    [
        EffectSpec::BrightnessContrast {
            brightness: 0.1,
            contrast: 0.2,
        },
        EffectSpec::GaussianBlur { radius: 1.5 },
        EffectSpec::Invert,
        EffectSpec::Grayscale,
    ]
}

fn write_recipe(dir: &TestDir) -> PathBuf {
    let path = dir.file("chain.json");
    let effects: Vec<serde_json::Value> = CHAIN
        .iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .collect();
    fs::write(
        &path,
        serde_json::to_string_pretty(&serde_json::json!({"version": 1, "effects": effects}))
            .unwrap(),
    )
    .unwrap();
    path
}

fn run_device(device: &str, dir: &TestDir) -> (Output, PathBuf) {
    let input = dir.file("in.png");
    let output = dir.file(&format!("out-{device}.png"));
    let recipe = write_recipe(dir);
    let runtime = dir.file(&format!("runtime-{device}"));
    fs::create_dir_all(&runtime).unwrap();
    let result = vpaint(
        &[
            "--headless",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--recipe",
            recipe.to_str().unwrap(),
            "--device",
            device,
            "--report",
            "json",
        ],
        &runtime,
    );
    assert!(
        fs::read_dir(&runtime).unwrap().next().is_none(),
        "--headless must not create a single-instance socket or other runtime files"
    );
    (result, output)
}

#[test]
fn headless_cpu_chain_without_display_matches_core() {
    let dir = TestDir::new("cpu");
    save(&test_image(), &dir.file("in.png"));
    let input = load(&dir.file("in.png"));

    let (result, output) = run_device("cpu", &dir);
    assert_eq!(result.status.code(), Some(0), "stderr: {}", stderr(&result));

    let report: serde_json::Value =
        serde_json::from_slice(&result.stdout).expect("--report json prints JSON on stdout");
    assert_eq!(report["device_requested"], "cpu");
    assert_eq!(report["device_used"], "cpu");
    assert_eq!(report["effect_count"], 4);
    let names: Vec<&str> = report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["effect"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "brightness_contrast",
            "gaussian_blur",
            "invert",
            "grayscale"
        ]
    );

    let mut expected = input.clone();
    for spec in chain_specs() {
        expected = apply_effect(&expected, &spec);
    }
    let produced = load(&output);
    assert_eq!(produced, png_roundtrip(&expected, &dir), "exact CPU result");
    for (out, inp) in produced.pixels().iter().zip(input.pixels()) {
        assert_eq!(out.a, inp.a, "alpha preserved");
    }
}

#[test]
fn headless_gpu_chain_without_display_matches_cpu_reference() {
    match vpaint_gpu::new_headless_engine() {
        Ok(gpu) => eprintln!("[headless-cli] GPU adapter: {}", gpu.adapter),
        Err(error) => {
            eprintln!("[headless-cli] SKIP --device gpu: no headless Vulkan adapter: {error}");
            return;
        }
    }
    let dir = TestDir::new("gpu");
    save(&test_image(), &dir.file("in.png"));
    let input = load(&dir.file("in.png"));

    let (result, output) = run_device("gpu", &dir);
    assert_eq!(result.status.code(), Some(0), "stderr: {}", stderr(&result));
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["device_used"], "gpu");
    assert!(report["gpu_adapter"].is_string());
    for step in report["steps"].as_array().unwrap() {
        assert_eq!(step["backend"], "gpu", "{step}");
    }

    let mut expected = input.clone();
    for spec in chain_specs() {
        expected = apply_effect(&expected, &spec);
    }
    let expected = png_roundtrip(&expected, &dir);
    let produced = load(&output);
    for (index, (g, c)) in produced.pixels().iter().zip(expected.pixels()).enumerate() {
        let (g, c) = (g.to_array(), c.to_array());
        for channel in 0..3 {
            let difference = (i16::from(g[channel]) - i16::from(c[channel])).abs();
            assert!(
                difference <= GPU_TOLERANCE,
                "pixel {index} channel {channel}: GPU={g:?} CPU={c:?} > tolerance {GPU_TOLERANCE}"
            );
        }
        assert_eq!(g[3], c[3], "pixel {index}: alpha byte-identical");
    }

    // --device auto picks the same engine.
    let (auto, _) = run_device("auto", &dir);
    assert_eq!(auto.status.code(), Some(0), "stderr: {}", stderr(&auto));
    let report: serde_json::Value = serde_json::from_slice(&auto.stdout).unwrap();
    assert_eq!(report["device_used"], "gpu");
}

#[test]
fn headless_exit_codes_and_no_partial_output() {
    let dir = TestDir::new("exit");
    save(&test_image(), &dir.file("in.png"));
    let runtime = dir.file("runtime");
    fs::create_dir_all(&runtime).unwrap();
    let input = dir.file("in.png");
    let output = dir.file("out.png");
    let (input, output) = (input.to_str().unwrap(), output.to_str().unwrap());

    // Help mentions the docs.
    let help = vpaint(&["--headless", "--help"], &runtime);
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("docs/HEADLESS.md"));
    let main_help = vpaint(&["--help"], &runtime);
    assert!(String::from_utf8_lossy(&main_help.stdout).contains("--headless"));
    assert!(String::from_utf8_lossy(&main_help.stdout).contains("docs/HEADLESS.md"));

    let cases: [(&[&str], i32); 6] = [
        // Syntax: missing --output.
        (
            &["--headless", "--input", input, "--effect", "\"invert\""],
            2,
        ),
        // Conflict with --thumbnail.
        (
            &[
                "--headless",
                "--input",
                input,
                "--output",
                output,
                "--effect",
                "\"invert\"",
                "--thumbnail",
                input,
                output,
                "64",
            ],
            2,
        ),
        // GUI path.
        (
            &[
                "--headless",
                "--input",
                input,
                "--output",
                output,
                "--effect",
                "\"invert\"",
                "extra.png",
            ],
            2,
        ),
        // Invalid effect JSON / unknown effect.
        (
            &[
                "--headless",
                "--input",
                input,
                "--output",
                output,
                "--effect",
                "invert",
            ],
            2,
        ),
        // Same file without --overwrite.
        (
            &[
                "--headless",
                "--input",
                input,
                "--output",
                input,
                "--effect",
                "\"invert\"",
            ],
            2,
        ),
        // Missing input file.
        (
            &[
                "--headless",
                "--input",
                "/nonexistent/in.png",
                "--output",
                output,
                "--effect",
                "\"invert\"",
                "--device",
                "cpu",
            ],
            1,
        ),
    ];
    for (args, code) in cases {
        let result = vpaint(args, &runtime);
        assert_eq!(
            result.status.code(),
            Some(code),
            "{args:?}: {}",
            stderr(&result)
        );
        assert!(
            !stderr(&result).is_empty(),
            "{args:?}: diagnostics on stderr"
        );
    }
    assert_eq!(dir.entries(), ["in.png", "runtime"], "no output/temp files");
    assert!(fs::read_dir(&runtime).unwrap().next().is_none());
}

#[test]
fn headless_success_log_prints_total_elapsed_time_in_all_modes() {
    let dir = TestDir::new("success-log");
    save(&test_image(), &dir.file("in.png"));
    let runtime = dir.file("runtime");
    fs::create_dir_all(&runtime).unwrap();
    let input = dir.file("in.png");

    // 1. Default mode (no --report): concise success log on stderr with total time, stdout empty.
    let out_default = dir.file("out-default.png");
    let res = vpaint(
        &[
            "--headless",
            "--input",
            input.to_str().unwrap(),
            "--output",
            out_default.to_str().unwrap(),
            "--effect",
            "\"invert\"",
            "--device",
            "cpu",
        ],
        &runtime,
    );
    assert_eq!(res.status.code(), Some(0), "stderr: {}", stderr(&res));
    assert!(res.stdout.is_empty(), "default mode stdout should be empty");
    let err_text = stderr(&res);
    assert!(err_text.contains("vpaint: ok:"), "{err_text}");
    assert!(err_text.contains("total:"), "{err_text}");
    assert!(
        err_text.contains(" ms") || err_text.contains(" s"),
        "{err_text}"
    );

    // 2. --report text: per-step timings and total elapsed time on stderr, stdout empty.
    let out_text = dir.file("out-text.png");
    let res = vpaint(
        &[
            "--headless",
            "--input",
            input.to_str().unwrap(),
            "--output",
            out_text.to_str().unwrap(),
            "--effect",
            "\"invert\"",
            "--device",
            "cpu",
            "--report",
            "text",
        ],
        &runtime,
    );
    assert_eq!(res.status.code(), Some(0), "stderr: {}", stderr(&res));
    assert!(
        res.stdout.is_empty(),
        "--report text stdout should be empty"
    );
    let err_text = stderr(&res);
    assert!(err_text.contains("invert"), "{err_text}");
    assert!(err_text.contains("total :"), "{err_text}");

    // 3. --report json: stdout is strictly valid JSON with total_millis; stderr has summary + total.
    let out_json = dir.file("out-json.png");
    let res = vpaint(
        &[
            "--headless",
            "--input",
            input.to_str().unwrap(),
            "--output",
            out_json.to_str().unwrap(),
            "--effect",
            "\"invert\"",
            "--device",
            "cpu",
            "--report",
            "json",
        ],
        &runtime,
    );
    assert_eq!(res.status.code(), Some(0), "stderr: {}", stderr(&res));
    let parsed: serde_json::Value =
        serde_json::from_slice(&res.stdout).expect("--report json stdout must be valid JSON");
    assert!(parsed["total_millis"].as_f64().is_some());
    assert_eq!(parsed["effect_count"], 1);
    let err_text = stderr(&res);
    assert!(err_text.contains("vpaint: ok:"), "{err_text}");
    assert!(err_text.contains("total:"), "{err_text}");
}

#[cfg(unix)]
#[test]
fn headless_cli_ai_missing_model_timeout_and_nonzero_exit() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestDir::new("ai-cli");
    save(&test_image(), &dir.file("in.png"));
    let runtime = dir.file("runtime");
    let ai_dir = dir.file("ai-store");
    fs::create_dir_all(&runtime).unwrap();
    fs::create_dir_all(&ai_dir).unwrap();
    let input = dir.file("in.png");
    let output = dir.file("out.png");
    let fake_model = dir.file("model.onnx");
    fs::write(&fake_model, b"dummy").unwrap();

    // 1. Missing model -> exit 1 with model ID, searched path, and Model Installer hint.
    let res = Command::new(VPAINT)
        .args([
            "--headless",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--effect",
            r#"{"ai":{"effect":"upscale","model":"realesrgan-x4v3"}}"#,
            "--device",
            "cpu",
        ])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("VPAINT_AI_DIR", &ai_dir)
        .output()
        .expect("spawn vpaint");
    assert_eq!(res.status.code(), Some(1), "stderr: {}", stderr(&res));
    let err_text = stderr(&res);
    assert!(err_text.contains("realesrgan-x4v3"), "{err_text}");
    assert!(err_text.contains("Model Installer"), "{err_text}");
    assert!(!output.exists());

    // 2. Non-zero sidecar exit -> exit 1 with exit code and sidecar stderr excerpt.
    let fail_script = dir.file("fail-sidecar");
    fs::write(
        &fail_script,
        "#!/bin/sh\necho 'mock sidecar boom' >&2\nexit 17\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&fail_script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fail_script, perms).unwrap();

    let eff = serde_json::json!({
        "ai": {"effect": "deblur", "model": fake_model.display().to_string()}
    })
    .to_string();
    let res = Command::new(VPAINT)
        .args([
            "--headless",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--effect",
            &eff,
            "--device",
            "cpu",
        ])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("VPAINT_AI_DIR", &ai_dir)
        .env("VPAINT_AI_SIDECAR", &fail_script)
        .output()
        .expect("spawn vpaint");
    assert_eq!(res.status.code(), Some(1), "stderr: {}", stderr(&res));
    let err_text = stderr(&res);
    assert!(err_text.contains("17"), "{err_text}");
    assert!(err_text.contains("mock sidecar boom"), "{err_text}");
    assert!(!output.exists());

    // 3. Timeout via --ai-timeout 1 -> kills child, exits 1, mentions --ai-timeout.
    let sleep_script = dir.file("sleep-sidecar");
    let pid_file = dir.file("sleep.pid");
    fs::write(
        &sleep_script,
        format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
            pid_file.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&sleep_script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&sleep_script, perms).unwrap();

    let res = Command::new(VPAINT)
        .args([
            "--headless",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--effect",
            &eff,
            "--device",
            "cpu",
            "--ai-timeout",
            "1",
        ])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("VPAINT_AI_DIR", &ai_dir)
        .env("VPAINT_AI_SIDECAR", &sleep_script)
        .output()
        .expect("spawn vpaint");
    assert_eq!(res.status.code(), Some(1), "stderr: {}", stderr(&res));
    let err_text = stderr(&res);
    assert!(err_text.contains("timed out"), "{err_text}");
    assert!(err_text.contains("--ai-timeout"), "{err_text}");
    assert!(!output.exists());
    let pid = fs::read_to_string(&pid_file).unwrap();
    let pid = pid.trim();
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists()
            || fs::read_to_string(format!("/proc/{pid}/stat"))
                .map(|stat| stat.contains(") Z"))
                .unwrap_or(true),
        "timed-out sidecar child {pid} is still alive"
    );
}
