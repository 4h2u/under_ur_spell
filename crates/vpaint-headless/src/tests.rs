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
