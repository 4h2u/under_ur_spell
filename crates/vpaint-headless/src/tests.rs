//! End-to-end tests of [`crate::run`] on real files (CPU, and GPU when a
//! headless adapter exists).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use vpaint_core::{Document, EffectSpec, Rgba8, Selection, Surface, apply_effect, apply_masked};

use super::*;

static DIR_COUNTER: AtomicU32 = AtomicU32::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "vpaint-headless-{name}-{}-{}",
            std::process::id(),
            DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Sorted file names currently in the directory.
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

/// 9x6 RGBA image with opaque, semi-transparent and fully transparent pixels.
fn rgba_image() -> Surface {
    let (width, height) = (9u32, 6u32);
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            pixels.push(Rgba8::new(
                (x * 29 + y * 7) as u8,
                (y * 41 + 15) as u8,
                (250 - x * 25) as u8,
                [255u8, 128, 0, 200, 64, 255, 17, 255, 90][((x + 2 * y) % 9) as usize],
            ));
        }
    }
    Surface::from_pixels(width, height, pixels).unwrap()
}

fn save(surface: &Surface, path: &Path) {
    vpaint_io::save_image(&Document::from_surface(surface.clone(), "t"), path).unwrap();
}

fn load(path: &Path) -> Surface {
    load_single_image(path).unwrap()
}

/// What `save_image` + `load_image` make of a surface as PNG (PNG export
/// writes the composite, which normalises fully transparent pixels to
/// RGB 0). Comparisons against files must go through this.
fn png_roundtrip(surface: &Surface, dir: &TestDir) -> Surface {
    let path = dir.file("roundtrip-scratch.png");
    save(surface, &path);
    let loaded = load(&path);
    fs::remove_file(&path).unwrap();
    loaded
}

fn args_for(input: &Path, output: &Path, effects: &[&str]) -> HeadlessArgs {
    HeadlessArgs {
        input: input.to_path_buf(),
        output: output.to_path_buf(),
        effects: EffectSource::Inline(effects.iter().map(|s| (*s).to_owned()).collect()),
        mask: None,
        device: Device::Cpu,
        overwrite: false,
        report: None,
        ai_timeout_secs: DEFAULT_AI_TIMEOUT_SECS,
    }
}

const CHAIN: [&str; 3] = [
    r#"{"brightness_contrast":{"brightness":0.1,"contrast":0.25}}"#,
    r#"{"gaussian_blur":{"radius":1.5}}"#,
    r#""invert""#,
];

fn chain_specs() -> Vec<EffectSpec> {
    vec![
        EffectSpec::BrightnessContrast {
            brightness: 0.1,
            contrast: 0.25,
        },
        EffectSpec::GaussianBlur { radius: 1.5 },
        EffectSpec::Invert,
    ]
}

fn cpu_reference(input: &Surface, chain: &[EffectSpec], mask: Option<&Selection>) -> Surface {
    let mut current = input.clone();
    for spec in chain {
        let effected = apply_effect(&current, spec);
        current = match mask {
            Some(mask) => apply_masked(&current, &effected, Some(mask)),
            None => effected,
        };
    }
    current
}

#[test]
fn png_output_matches_cpu_reference_and_preserves_alpha() {
    let dir = TestDir::new("png");
    let input_path = dir.file("in.png");
    let input = rgba_image();
    save(&input, &input_path);
    let loaded_input = load(&input_path);
    let output = dir.file("out.png");

    let report = run(&args_for(&input_path, &output, &CHAIN)).unwrap();
    assert_eq!(report.device_used, "cpu");
    assert_eq!(report.effect_count, 3);
    assert_eq!((report.output_width, report.output_height), (9, 6));

    let expected = cpu_reference(&loaded_input, &chain_specs(), None);
    let result = load(&output);
    assert_eq!(
        result,
        png_roundtrip(&expected, &dir),
        "pixels equal the manual CPU chain"
    );
    for (out, inp) in result.pixels().iter().zip(loaded_input.pixels()) {
        assert_eq!(out.a, inp.a, "PNG keeps the input alpha");
    }
    assert!(result.pixels().iter().any(|p| p.a == 0));
    assert!(result.pixels().iter().any(|p| p.a == 128));

    // Byte-identical to saving the reference through save_image directly.
    let reference_path = dir.file("reference.png");
    save(&expected, &reference_path);
    assert_eq!(
        fs::read(&output).unwrap(),
        fs::read(&reference_path).unwrap()
    );
    assert_eq!(dir.entries(), ["in.png", "out.png", "reference.png"]);
}

#[test]
fn jpeg_and_webp_outputs_follow_save_image() {
    let dir = TestDir::new("formats");
    let input_path = dir.file("in.png");
    save(&rgba_image(), &input_path);
    let expected = cpu_reference(&load(&input_path), &chain_specs(), None);

    for name in ["out.jpg", "out.webp"] {
        let output = dir.file(name);
        run(&args_for(&input_path, &output, &CHAIN)).unwrap();
        let reference_path = dir.file(&format!("reference-{name}"));
        save(&expected, &reference_path);
        assert_eq!(
            fs::read(&output).unwrap(),
            fs::read(&reference_path).unwrap(),
            "{name}: same bytes as save_image"
        );
    }
    // JPEG has no alpha: save_image composites over white, output is opaque.
    let jpeg = load(&dir.file("out.jpg"));
    assert!(jpeg.pixels().iter().all(|p| p.a == 255));
    // WebP (lossless) keeps alpha.
    let webp = load(&dir.file("out.webp"));
    for (out, exp) in webp.pixels().iter().zip(expected.pixels()) {
        assert_eq!(out.a, exp.a);
    }
}

#[test]
fn mask_files_use_alpha_or_luma_and_match_apply_masked() {
    let dir = TestDir::new("mask");
    let input_path = dir.file("in.png");
    save(&rgba_image(), &input_path);
    let input = load(&input_path);
    let (width, height) = (input.width(), input.height());

    // Opaque grayscale mask -> luma coverage.
    let gray: Vec<Rgba8> = (0..height)
        .flat_map(|_| (0..width).map(|x| (x * 31) as u8))
        .map(|v| Rgba8::opaque(v, v, v))
        .collect();
    let gray_mask = Surface::from_pixels(width, height, gray).unwrap();
    // Alpha mask: white RGB everywhere, coverage only in alpha.
    let alpha: Vec<Rgba8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| if x < 4 { 0 } else { (y * 50) as u8 }))
        .map(|a| Rgba8::new(255, 255, 255, a))
        .collect();
    let alpha_mask = Surface::from_pixels(width, height, alpha).unwrap();

    for (name, mask_surface, source) in [
        ("gray.png", gray_mask, "luma"),
        ("alpha.png", alpha_mask, "alpha"),
    ] {
        let mask_path = dir.file(name);
        save(&mask_surface, &mask_path);
        let output = dir.file(&format!("out-{name}"));
        let mut args = args_for(&input_path, &output, &CHAIN);
        args.mask = Some(mask_path.clone());
        let report = run(&args).unwrap();
        assert_eq!(report.mask_source.as_deref(), Some(source), "{name}");

        let (coverage, _) = mask_coverage(&load(&mask_path));
        let selection = Selection::from_mask(width, height, coverage.clone()).unwrap();
        let expected = cpu_reference(&input, &chain_specs(), Some(&selection));
        let result = load(&output);
        assert_eq!(
            result,
            png_roundtrip(&expected, &dir),
            "{name}: per-step apply_masked"
        );
        for (index, cov) in coverage.iter().enumerate() {
            if *cov == 0 && input.pixels()[index].a > 0 {
                assert_eq!(
                    result.pixels()[index],
                    input.pixels()[index],
                    "{name}: {index}"
                );
            }
        }
        assert_ne!(result, input, "{name}: some pixels changed");
    }
}

/// Every failure mode must leave neither the output nor a temp file behind.
#[test]
fn failures_leave_no_output_and_no_temp_file() {
    let dir = TestDir::new("atomic");
    let input_path = dir.file("in.png");
    save(&rgba_image(), &input_path);
    let small_mask = dir.file("small-mask.png");
    save(&Surface::new(2, 2, Rgba8::TRANSPARENT), &small_mask);
    let output = dir.file("out.png");
    let before = dir.entries();

    // Invalid effect (exit 2).
    let error = run(&args_for(&input_path, &output, &["\"nope\""])).unwrap_err();
    assert_eq!(error.exit_code(), EXIT_USAGE, "{error}");
    // Wrong-size mask (exit 1).
    let mut args = args_for(&input_path, &output, &CHAIN);
    args.mask = Some(small_mask.clone());
    let error = run(&args).unwrap_err();
    assert_eq!(error.exit_code(), EXIT_FAILURE, "{error}");
    assert!(error.to_string().contains("sizes must match"), "{error}");
    // Missing mask file (exit 1).
    args.mask = Some(dir.file("missing-mask.png"));
    assert_eq!(run(&args).unwrap_err().exit_code(), EXIT_FAILURE);
    // Unsupported output extension: fails in save_image after the chain ran.
    let bad_ext = dir.file("out.xyz");
    let error = run(&args_for(&input_path, &bad_ext, &CHAIN)).unwrap_err();
    assert_eq!(error.exit_code(), EXIT_FAILURE, "{error}");
    // Missing output directory.
    let error = run(&args_for(
        &input_path,
        &dir.file("missing-dir/out.png"),
        &CHAIN,
    ))
    .unwrap_err();
    assert_eq!(error.exit_code(), EXIT_FAILURE, "{error}");
    // Missing input.
    let error = run(&args_for(&dir.file("nope.png"), &output, &CHAIN)).unwrap_err();
    assert_eq!(error.exit_code(), EXIT_FAILURE, "{error}");

    assert_eq!(dir.entries(), before, "no output and no temp files left");
}

#[test]
fn failed_write_keeps_an_existing_output_untouched() {
    let dir = TestDir::new("keep");
    let input_path = dir.file("in.png");
    save(&rgba_image(), &input_path);
    let output = dir.file("out.png");
    fs::write(&output, b"previous").unwrap();
    let mut args = args_for(&input_path, &output, &CHAIN);
    args.mask = Some(dir.file("missing-mask.png"));
    assert!(run(&args).is_err());
    assert_eq!(fs::read(&output).unwrap(), b"previous");
    assert_eq!(dir.entries(), ["in.png", "out.png"]);
}

#[test]
fn output_equal_to_input_requires_overwrite() {
    let dir = TestDir::new("same");
    let input_path = dir.file("in.png");
    let input = rgba_image();
    save(&input, &input_path);
    let original = fs::read(&input_path).unwrap();

    // Same file through a different spelling of the path.
    let alias = dir.0.join(".").join("in.png");
    let error = run(&args_for(&input_path, &alias, &["\"invert\""])).unwrap_err();
    assert_eq!(error.exit_code(), EXIT_USAGE);
    assert!(error.to_string().contains("--overwrite"), "{error}");
    assert_eq!(fs::read(&input_path).unwrap(), original);

    let mut args = args_for(&input_path, &input_path, &["\"invert\""]);
    args.overwrite = true;
    run(&args).unwrap();
    let expected = apply_effect(
        &load_single_image_from_bytes(&original, &dir),
        &EffectSpec::Invert,
    );
    assert_eq!(load(&input_path), png_roundtrip(&expected, &dir));
    assert_eq!(dir.entries(), ["in.png"]);
}

fn load_single_image_from_bytes(bytes: &[u8], dir: &TestDir) -> Surface {
    let path = dir.file("copy-of-original.png");
    fs::write(&path, bytes).unwrap();
    let surface = load(&path);
    fs::remove_file(&path).unwrap();
    surface
}

#[test]
fn project_inputs_and_recipe_errors_are_reported() {
    let dir = TestDir::new("errors");
    let input_path = dir.file("in.png");
    save(&rgba_image(), &input_path);
    let output = dir.file("out.png");

    let project = dir.file("doc.vpaint");
    fs::write(&project, b"{}").unwrap();
    let error = run(&args_for(&project, &output, &CHAIN)).unwrap_err();
    assert_eq!(error.exit_code(), EXIT_FAILURE);
    assert!(error.to_string().contains(".vpaint"), "{error}");

    let mut args = args_for(&input_path, &output, &CHAIN);
    args.effects = EffectSource::Recipe(dir.file("missing.json"));
    assert_eq!(run(&args).unwrap_err().exit_code(), EXIT_FAILURE);

    let recipe = dir.file("bad.json");
    fs::write(&recipe, r#"{"version": 9, "effects": ["invert"]}"#).unwrap();
    args.effects = EffectSource::Recipe(recipe.clone());
    assert_eq!(run(&args).unwrap_err().exit_code(), EXIT_USAGE);

    fs::write(
        &recipe,
        r#"{"version": 1, "effects": ["invert", {"gaussian_blur": {"radius": 1.5}}]}"#,
    )
    .unwrap();
    let report = run(&args).unwrap();
    assert_eq!(report.steps.len(), 2);
    assert_eq!(report.steps[1].effect, "gaussian_blur");
    let _ = fs::remove_file(&output);
    let _ = fs::remove_file(&recipe);
    let _ = fs::remove_file(&project);
    assert_eq!(dir.entries(), ["in.png"]);
}

#[test]
fn exit_codes_are_stable() {
    assert_eq!(HeadlessError::Usage(String::new()).exit_code(), 2);
    assert_eq!(HeadlessError::Recipe(String::new()).exit_code(), 2);
    assert_eq!(
        HeadlessError::InvalidEffect {
            index: 0,
            message: String::new()
        }
        .exit_code(),
        2
    );
    assert_eq!(HeadlessError::Input(String::new()).exit_code(), 1);
    assert_eq!(HeadlessError::Mask(String::new()).exit_code(), 1);
    assert_eq!(HeadlessError::Output(String::new()).exit_code(), 1);
    assert_eq!(HeadlessError::Effect(String::new()).exit_code(), 1);
    assert_eq!(HeadlessError::GpuUnavailable(String::new()).exit_code(), 3);
    assert_eq!(run_cli(["--input", "a.png"]), EXIT_USAGE);
    assert_eq!(run_cli(["--help"]), EXIT_OK);
}

/// Same per-channel tolerance as the `vpaint-gpu` effect parity tests.
const GPU_TOLERANCE: i16 = 2;

fn assert_gpu_matches_cpu(gpu: &Surface, cpu: &Surface, context: &str) {
    assert_eq!((gpu.width(), gpu.height()), (cpu.width(), cpu.height()));
    for (index, (g, c)) in gpu.pixels().iter().zip(cpu.pixels()).enumerate() {
        let (g, c) = (g.to_array(), c.to_array());
        for channel in 0..4 {
            let difference = (i16::from(g[channel]) - i16::from(c[channel])).abs();
            assert!(
                difference <= GPU_TOLERANCE,
                "{context}: pixel {index} channel {channel} GPU={g:?} CPU={c:?} \
                 difference={difference} > tolerance {GPU_TOLERANCE}"
            );
        }
        assert_eq!(g[3], c[3], "{context}: alpha must stay byte-identical");
    }
}

fn headless_gpu_or_skip(test: &str) -> Option<vpaint_gpu::HeadlessEngine> {
    match vpaint_gpu::new_headless_engine() {
        Ok(gpu) => {
            eprintln!("[{test}] adapter: {}", gpu.adapter);
            Some(gpu)
        }
        Err(error) => {
            eprintln!("[{test}] SKIP: no headless GPU adapter available: {error}");
            None
        }
    }
}

/// Representative GPU effects: each single-step chain through the GPU
/// executor matches the CPU reference within the vpaint-gpu tolerance.
#[test]
fn gpu_chain_steps_match_cpu_reference() {
    let Some(mut gpu) = headless_gpu_or_skip("gpu_chain_steps_match_cpu_reference") else {
        return;
    };
    let input = rgba_image();
    let specs = [
        EffectSpec::Invert,
        EffectSpec::Grayscale,
        EffectSpec::Sepia,
        EffectSpec::BrightnessContrast {
            brightness: 0.1,
            contrast: 0.25,
        },
        EffectSpec::GaussianBlur { radius: 1.5 },
        EffectSpec::Posterize { levels: 4 },
    ];
    for spec in specs {
        assert!(!spec.runs_on_cpu_only());
        let mut executor = Executor::Gpu {
            engine: &mut gpu.engine,
            strict: true,
        };
        let (out, records) = run_chain(&input, &[spec], None, &mut executor).unwrap();
        assert_eq!(records[0].backend, StepBackend::Gpu, "{spec:?}");
        assert_gpu_matches_cpu(&out, &apply_effect(&input, &spec), &format!("{spec:?}"));
    }

    // CPU-only specs still run (through the CPU reference) in a GPU chain.
    let cpu_only = *EffectSpec::ALL
        .iter()
        .find(|spec| spec.runs_on_cpu_only())
        .expect("at least one CPU-only effect");
    let mut executor = Executor::Gpu {
        engine: &mut gpu.engine,
        strict: true,
    };
    let (out, records) = run_chain(&input, &[cpu_only], None, &mut executor).unwrap();
    assert_eq!(records[0].backend, StepBackend::Cpu);
    assert_eq!(out, apply_effect(&input, &cpu_only));
}

#[test]
fn device_gpu_run_uses_the_gpu_engine() {
    if headless_gpu_or_skip("device_gpu_run_uses_the_gpu_engine").is_none() {
        return;
    }
    let dir = TestDir::new("gpu");
    let input_path = dir.file("in.png");
    save(&rgba_image(), &input_path);
    let input = load(&input_path);
    let output = dir.file("out.png");
    let mut args = args_for(&input_path, &output, &[r#""invert""#, r#""grayscale""#]);
    args.device = Device::Gpu;
    let report = run(&args).unwrap();
    assert_eq!(report.device_used, "gpu");
    assert!(report.gpu_adapter.is_some());
    assert!(report.steps.iter().all(|step| step.backend == "gpu"));
    let cpu = cpu_reference(&input, &[EffectSpec::Invert, EffectSpec::Grayscale], None);
    assert_gpu_matches_cpu(
        &load(&output),
        &png_roundtrip(&cpu, &dir),
        "invert+grayscale via --device gpu",
    );

    args.device = Device::Auto;
    let report = run(&args).unwrap();
    assert_eq!(report.device_used, "gpu");
}

#[cfg(unix)]
fn write_executable_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, body).unwrap();
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

#[test]
fn ai_missing_model_gives_actionable_error() {
    let dir = TestDir::new("ai-missing-model");
    let input = dir.file("in.png");
    let output = dir.file("out.png");
    let ai_dir = dir.file("ai-store");
    fs::create_dir_all(&ai_dir).unwrap();
    save(&rgba_image(), &input);

    let args = args_for(
        &input,
        &output,
        &[r#"{"ai":{"effect":"upscale","model":"realesrgan-x4v3"}}"#],
    );
    let ctx = AiRunContext {
        device: Device::Cpu,
        timeout: std::time::Duration::from_secs(30),
        ai_dir: ai_dir.clone(),
        sidecar_override: None,
    };
    let err = run_with_ai_context(&args, &ctx).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_FAILURE);
    let msg = err.to_string();
    assert!(msg.contains("realesrgan-x4v3"), "{msg}");
    assert!(msg.contains(&ai_dir.display().to_string()), "{msg}");
    assert!(msg.contains("Model Installer"), "{msg}");
    assert!(!output.exists(), "no output left on missing model");
}

#[test]
fn ai_missing_sidecar_gives_actionable_error() {
    let dir = TestDir::new("ai-missing-sidecar");
    let input = dir.file("in.png");
    let output = dir.file("out.png");
    let ai_dir = dir.file("ai-store");
    fs::create_dir_all(&ai_dir).unwrap();
    save(&rgba_image(), &input);
    let fake_model = dir.file("local-model.onnx");
    fs::write(&fake_model, b"dummy").unwrap();

    let effect_json = serde_json::json!({
        "ai": {
            "effect": "deblur",
            "model": fake_model.display().to_string()
        }
    })
    .to_string();
    let args = args_for(&input, &output, &[&effect_json]);
    let ctx = AiRunContext {
        device: Device::Cpu,
        timeout: std::time::Duration::from_secs(30),
        ai_dir,
        sidecar_override: None,
    };
    // Only assert missing-sidecar when no bundled/PATH sidecar exists on this host.
    if vpaint_core::ai_models::bundled_sidecar_path().is_none() {
        let err = run_with_ai_context(&args, &ctx).unwrap_err();
        assert_eq!(err.exit_code(), EXIT_FAILURE);
        let msg = err.to_string();
        assert!(msg.contains("VPAINT_AI_SIDECAR"), "{msg}");
        assert!(msg.contains("Model Installer"), "{msg}");
        assert!(!output.exists());
    }
}

#[test]
fn ai_inpaint_without_mask_fails_with_exit_code_2() {
    let dir = TestDir::new("ai-inpaint-no-mask");
    let input = dir.file("in.png");
    let output = dir.file("out.png");
    save(&rgba_image(), &input);

    let args = args_for(&input, &output, &[r#"{"ai":{"effect":"inpaint"}}"#]);
    let err = run(&args).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_USAGE);
    let msg = err.to_string();
    assert!(msg.contains("inpaint") && msg.contains("mask"), "{msg}");
    assert!(!output.exists());
}

#[cfg(unix)]
#[test]
fn ai_arg_building_matches_gui_sidecar_contract() {
    let dir = TestDir::new("ai-arg-parity");
    let input = dir.file("in.png");
    let input2 = dir.file("in2.png");
    let mask_path = dir.file("mask.png");
    let ref_path = dir.file("ref.png");
    let model = dir.file("model.onnx");
    let decoder = dir.file("decoder.onnx");
    let arg_log = dir.file("captured-args.txt");
    let script = dir.file("fake-sidecar");

    save(&rgba_image(), &input);
    save(&rgba_image(), &input2);
    save(
        &Surface::new(9, 6, Rgba8::opaque(255, 255, 255)),
        &mask_path,
    );
    save(&rgba_image(), &ref_path);
    fs::write(&model, b"dummy-model").unwrap();
    fs::write(&decoder, b"dummy-decoder").unwrap();

    write_executable_script(
        &script,
        &format!(
            "#!/bin/sh\n\
             printf '%s\\n' \"$@\" > '{}'\n\
             input=\noutput=\n\
             while [ $# -gt 0 ]; do\n\
               case \"$1\" in\n\
                 --input) input=$2; shift 2;;\n\
                 --output) output=$2; shift 2;;\n\
                 *) shift;;\n\
               esac\n\
             done\n\
             cp \"$input\" \"$output\"\n",
            arg_log.display()
        ),
    );

    let ctx = AiRunContext {
        device: Device::Gpu,
        timeout: std::time::Duration::from_secs(30),
        ai_dir: dir.file("ai-store"),
        sidecar_override: Some(script.clone()),
    };

    let has_pair = |lines: &[String], flag: &str, value: &str| {
        lines.windows(2).any(|w| w[0] == flag && w[1] == value)
    };

    // 1. upscale
    let out1 = dir.file("out-upscale.png");
    let eff = serde_json::json!({
        "ai": {"effect": "upscale", "model": model.display().to_string(), "params": {"scale": 4}}
    })
    .to_string();
    let mut args = args_for(&input, &out1, &[&eff]);
    args.device = Device::Gpu;
    let report = run_with_ai_context(&args, &ctx).unwrap();
    assert_eq!(report.steps[0].backend, "ai-sidecar");
    assert_eq!(report.steps[0].effect, "ai:upscale");
    let logged: Vec<String> = fs::read_to_string(&arg_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(has_pair(&logged, "--effect", "upscale"), "{logged:?}");
    assert!(has_pair(&logged, "--device", "gpu"), "{logged:?}");
    assert!(has_pair(&logged, "--scale", "4"), "{logged:?}");

    // 2. segment
    let out2 = dir.file("out-segment.png");
    let eff = serde_json::json!({
        "ai": {
            "effect": "segment",
            "model": model.display().to_string(),
            "params": {
                "decoder": decoder.display().to_string(),
                "points": [{"x": 2, "y": 3, "foreground": true}, [4, 5, false]]
            }
        }
    })
    .to_string();
    let args = args_for(&input, &out2, &[&eff]);
    run_with_ai_context(&args, &ctx).unwrap();
    let logged: Vec<String> = fs::read_to_string(&arg_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(has_pair(&logged, "--effect", "segment"), "{logged:?}");
    assert!(
        has_pair(&logged, "--decoder", &decoder.display().to_string()),
        "{logged:?}"
    );
    assert!(has_pair(&logged, "--points", "2,3,1;4,5,0"), "{logged:?}");

    // 3. inpaint (using CLI --mask)
    let out3 = dir.file("out-inpaint.png");
    let eff = serde_json::json!({
        "ai": {"effect": "inpaint", "model": model.display().to_string()}
    })
    .to_string();
    let mut args = args_for(&input, &out3, &[&eff]);
    args.mask = Some(mask_path.clone());
    run_with_ai_context(&args, &ctx).unwrap();
    let logged: Vec<String> = fs::read_to_string(&arg_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(has_pair(&logged, "--effect", "inpaint"), "{logged:?}");
    assert!(has_pair(&logged, "--mask-polarity", "erase"), "{logged:?}");
    assert!(has_pair(&logged, "--mask-channel", "luma"), "{logged:?}");

    // 4. depth bokeh
    let out4 = dir.file("out-depth.png");
    let eff = serde_json::json!({
        "ai": {
            "effect": "depth",
            "model": model.display().to_string(),
            "params": {"bokeh": true, "depth_blur": 12.5, "focus": 0.35}
        }
    })
    .to_string();
    run_with_ai_context(&args_for(&input, &out4, &[&eff]), &ctx).unwrap();
    let logged: Vec<String> = fs::read_to_string(&arg_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(has_pair(&logged, "--effect", "depth"), "{logged:?}");
    assert!(has_pair(&logged, "--depth-blur", "12.50"), "{logged:?}");
    assert!(has_pair(&logged, "--focus", "0.350"), "{logged:?}");

    // 5. interpolate
    let out5 = dir.file("out-interp.png");
    let eff = serde_json::json!({
        "ai": {
            "effect": "interpolate",
            "model": model.display().to_string(),
            "params": {"input2": input2.display().to_string(), "timestep": 0.25}
        }
    })
    .to_string();
    run_with_ai_context(&args_for(&input, &out5, &[&eff]), &ctx).unwrap();
    let logged: Vec<String> = fs::read_to_string(&arg_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(has_pair(&logged, "--effect", "interpolate"), "{logged:?}");
    assert!(logged.iter().any(|a| a == "--input2"), "{logged:?}");
    assert!(has_pair(&logged, "--timestep", "0.250"), "{logged:?}");

    // 6. reference_colorize (DACoN)
    let out6 = dir.file("out-dacon.png");
    let eff = serde_json::json!({
        "ai": {
            "effect": "reference_colorize",
            "model": model.display().to_string(),
            "params": {"reference": ref_path.display().to_string()}
        }
    })
    .to_string();
    run_with_ai_context(&args_for(&input, &out6, &[&eff]), &ctx).unwrap();
    let logged: Vec<String> = fs::read_to_string(&arg_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(
        has_pair(&logged, "--reference", &ref_path.display().to_string()),
        "{logged:?}"
    );
    assert!(has_pair(&logged, "--device", "gpu"), "{logged:?}");
}

#[cfg(unix)]
#[test]
fn ai_timeout_kills_child_and_leaves_no_partial_output() {
    let dir = TestDir::new("ai-timeout");
    let input = dir.file("in.png");
    let output = dir.file("out.png");
    let model = dir.file("model.onnx");
    let pid_file = dir.file("child.pid");
    let script = dir.file("sleepy-sidecar");

    save(&rgba_image(), &input);
    fs::write(&model, b"dummy").unwrap();
    write_executable_script(
        &script,
        &format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
            pid_file.display()
        ),
    );

    let eff = serde_json::json!({
        "ai": {"effect": "deblur", "model": model.display().to_string()}
    })
    .to_string();
    let mut args = args_for(&input, &output, &[&eff]);
    args.ai_timeout_secs = 1;
    let ctx = AiRunContext {
        device: Device::Cpu,
        timeout: std::time::Duration::from_millis(350),
        ai_dir: dir.file("ai-store"),
        sidecar_override: Some(script),
    };

    let started = std::time::Instant::now();
    let err = run_with_ai_context(&args, &ctx).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_FAILURE);
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let msg = err.to_string();
    assert!(msg.contains("timed out"), "{msg}");
    assert!(msg.contains("--ai-timeout"), "{msg}");
    assert!(msg.contains("deblur"), "{msg}");
    assert!(!output.exists(), "no partial output file may remain");

    let pid = fs::read_to_string(&pid_file).unwrap();
    let pid = pid.trim();
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists()
            || fs::read_to_string(format!("/proc/{pid}/stat"))
                .map(|stat| stat.contains(") Z"))
                .unwrap_or(true),
        "timed-out child {pid} is still running"
    );
}

#[cfg(unix)]
#[test]
fn ai_nonzero_exit_reports_exit_code_effect_and_stderr() {
    let dir = TestDir::new("ai-exit-fail");
    let input = dir.file("in.png");
    let output = dir.file("out.png");
    let model = dir.file("model.onnx");
    let script = dir.file("failing-sidecar");

    save(&rgba_image(), &input);
    fs::write(&model, b"dummy").unwrap();
    write_executable_script(
        &script,
        "#!/bin/sh\necho 'CUDA out of memory in test sidecar' >&2\nexit 42\n",
    );

    let eff = serde_json::json!({
        "ai": {"effect": "lineart", "model": model.display().to_string()}
    })
    .to_string();
    let args = args_for(&input, &output, &[&eff]);
    let ctx = AiRunContext {
        device: Device::Cpu,
        timeout: std::time::Duration::from_secs(10),
        ai_dir: dir.file("ai-store"),
        sidecar_override: Some(script),
    };
    let err = run_with_ai_context(&args, &ctx).unwrap_err();
    assert_eq!(err.exit_code(), EXIT_FAILURE);
    let msg = err.to_string();
    assert!(msg.contains("42"), "should include exit code: {msg}");
    assert!(msg.contains("lineart"), "should include effect name: {msg}");
    assert!(
        msg.contains("CUDA out of memory"),
        "should include sidecar stderr excerpt: {msg}"
    );
    assert!(!output.exists(), "no partial output file may remain");
}

#[test]
fn report_summary_and_text_include_total_elapsed_time() {
    let report = Report {
        input: "in.png".to_owned(),
        output: "out.png".to_owned(),
        input_width: 100,
        input_height: 80,
        output_width: 400,
        output_height: 320,
        device_requested: "auto".to_owned(),
        device_used: "ai-sidecar".to_owned(),
        gpu_adapter: None,
        gpu_fallback_reason: None,
        effect_count: 1,
        steps: vec![StepReport {
            index: 0,
            effect: "ai:upscale".to_owned(),
            backend: "ai-sidecar".to_owned(),
            model: Some("realesrgan-x4v3".to_owned()),
            millis: 1234.5,
            gpu_error: None,
        }],
        mask: None,
        mask_source: None,
        total_millis: 1234.5,
    };
    let summary = report.to_summary_line();
    assert!(summary.contains("in.png -> out.png"), "{summary}");
    assert!(summary.contains("100x80 -> 400x320"), "{summary}");
    assert!(summary.contains("total: 1.23 s"), "{summary}");

    let text = report.to_text();
    assert!(text.contains("realesrgan-x4v3"), "{text}");
    assert!(text.contains("total : 1.23 s"), "{text}");

    let parsed: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(parsed["total_millis"], 1234.5);
    assert_eq!(parsed["steps"][0]["model"], "realesrgan-x4v3");
}
