//! Effect chain execution on CPU or a headless GPU engine.
//!
//! Each step mirrors the editor's `apply_effect_to_active_layer` flow:
//! `sanitized()` -> GPU (unless `runs_on_cpu_only`) or CPU reference ->
//! `apply_masked(current, effected, selection)`. The input surface is never
//! mutated; every step produces a new surface.

use std::time::Instant;

use vpaint_core::{EffectSpec, Selection, Surface, apply_effect, apply_masked};
use vpaint_gpu::GpuEngine;

use crate::HeadlessError;
use crate::ai::{AiRunContext, run_ai_step};
use crate::recipe::{ChainStep, effect_name};

/// Backend that actually executed a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepBackend {
    /// The step ran on the GPU engine.
    Gpu,
    /// The step ran on the CPU reference (no engine, or `runs_on_cpu_only`).
    Cpu,
    /// The GPU attempt failed in `--device auto`; the CPU reference was used.
    CpuFallback,
    /// The step ran through an external AI sidecar process.
    AiSidecar,
}

impl StepBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
            Self::CpuFallback => "cpu-fallback",
            Self::AiSidecar => "ai-sidecar",
        }
    }
}

/// Per-step execution record.
#[derive(Clone, Debug)]
pub struct StepRecord {
    pub name: String,
    pub backend: StepBackend,
    pub model: Option<String>,
    pub millis: f64,
    /// GPU error that triggered a CPU fallback, if any.
    pub gpu_error: Option<String>,
}

/// GPU usage policy for a chain.
pub enum Executor<'a> {
    /// CPU reference only.
    Cpu,
    /// GPU engine; `strict` turns GPU effect errors into hard failures
    /// (`--device gpu`) instead of falling back to the CPU (`--device auto`).
    Gpu {
        engine: &'a mut GpuEngine,
        strict: bool,
    },
}

/// Runs a classical `EffectSpec` chain on a copy of `input`, applying `mask` to every step.
pub fn run_chain(
    input: &Surface,
    chain: &[EffectSpec],
    mask: Option<&Selection>,
    executor: &mut Executor<'_>,
) -> Result<(Surface, Vec<StepRecord>), HeadlessError> {
    let steps: Vec<ChainStep> = chain.iter().copied().map(ChainStep::Classical).collect();
    let ai_ctx = AiRunContext::from_cli(
        crate::args::Device::Auto,
        crate::args::DEFAULT_AI_TIMEOUT_SECS,
    );
    run_steps(input, &steps, mask, executor, &ai_ctx)
}

/// Runs a mixed chain of classical and AI steps on a copy of `input`.
pub fn run_steps(
    input: &Surface,
    chain: &[ChainStep],
    mask: Option<&Selection>,
    executor: &mut Executor<'_>,
    ai_ctx: &AiRunContext,
) -> Result<(Surface, Vec<StepRecord>), HeadlessError> {
    let mut current = input.clone();
    let mut records = Vec::with_capacity(chain.len());
    let mut index = 0usize;
    while index < chain.len() {
        if mask.is_none()
            && matches!(executor, Executor::Gpu { .. })
            && let ChainStep::Classical(first) = &chain[index]
            && !first.sanitized().runs_on_cpu_only()
        {
            let mut end = index + 1;
            while end < chain.len() {
                match &chain[end] {
                    ChainStep::Classical(next) if !next.sanitized().runs_on_cpu_only() => {
                        end += 1;
                    }
                    _ => break,
                }
            }
            if end - index >= 2 {
                let specs: Vec<EffectSpec> = chain[index..end]
                    .iter()
                    .map(|step| match step {
                        ChainStep::Classical(spec) => spec.sanitized(),
                        ChainStep::Ai(_) => unreachable!(),
                    })
                    .collect();
                let started = Instant::now();
                let outcome = match executor {
                    Executor::Gpu { engine, strict } => {
                        engine.apply_effect_chain(&current, &specs).map_err(|e| (e, *strict))
                    }
                    Executor::Cpu => unreachable!(),
                };
                match outcome {
                    Ok(effected) => {
                        if effected.width() != current.width()
                            || effected.height() != current.height()
                        {
                            return Err(HeadlessError::Effect(format!(
                                "GPU chain steps {index}..{end} changed the image size from {}x{} to {}x{}",
                                current.width(),
                                current.height(),
                                effected.width(),
                                effected.height()
                            )));
                        }
                        let per_step_ms =
                            started.elapsed().as_secs_f64() * 1000.0 / specs.len() as f64;
                        current = effected;
                        for spec in &specs {
                            records.push(StepRecord {
                                name: effect_name(spec),
                                backend: StepBackend::Gpu,
                                model: None,
                                millis: per_step_ms,
                                gpu_error: None,
                            });
                        }
                        index = end;
                        continue;
                    }
                    Err((error, true)) => {
                        return Err(HeadlessError::Effect(format!(
                            "GPU chain steps {index}..{end} failed on the GPU: {error}"
                        )));
                    }
                    Err((_, false)) => {
                        // Fall through to the step-by-step path so per-step fallback
                        // warnings and CpuFallback records stay exact.
                    }
                }
            }
        }

        let started = Instant::now();
        match &chain[index] {
            ChainStep::Classical(spec) => {
                let spec = spec.sanitized();
                let name = effect_name(&spec);
                let mut gpu_error = None;
                let (effected, backend) = match executor {
                    Executor::Gpu { engine, strict } if !spec.runs_on_cpu_only() => {
                        match engine.apply_effect(&current, &spec) {
                            Ok(surface) => (surface, StepBackend::Gpu),
                            Err(error) if *strict => {
                                return Err(HeadlessError::Effect(format!(
                                    "step {index} ({name}) failed on the GPU: {error}"
                                )));
                            }
                            Err(error) => {
                                let message = error.to_string();
                                eprintln!(
                                    "vpaint: warning: step {index} ({name}) failed on the GPU \
                                     ({message}); using the CPU reference"
                                );
                                gpu_error = Some(message);
                                (apply_effect(&current, &spec), StepBackend::CpuFallback)
                            }
                        }
                    }
                    _ => (apply_effect(&current, &spec), StepBackend::Cpu),
                };
                if effected.width() != current.width() || effected.height() != current.height() {
                    return Err(HeadlessError::Effect(format!(
                        "step {index} ({name}) changed the image size from {}x{} to {}x{}",
                        current.width(),
                        current.height(),
                        effected.width(),
                        effected.height()
                    )));
                }
                current = match mask {
                    Some(selection)
                        if selection.width() == current.width()
                            && selection.height() == current.height() =>
                    {
                        apply_masked(&current, &effected, Some(selection))
                    }
                    Some(selection) => {
                        return Err(HeadlessError::Mask(format!(
                            "step {index} ({name}): mask is {}x{} but the image is now {}x{} \
                             (an earlier step resized the image)",
                            selection.width(),
                            selection.height(),
                            current.width(),
                            current.height(),
                        )));
                    }
                    None => effected,
                };
                records.push(StepRecord {
                    name,
                    backend,
                    model: None,
                    millis: started.elapsed().as_secs_f64() * 1000.0,
                    gpu_error,
                });
            }
            ChainStep::Ai(ai_step) => {
                let (next_surface, model_id) = run_ai_step(index, ai_step, &current, mask, ai_ctx)?;
                current = next_surface;
                records.push(StepRecord {
                    name: ai_step.report_name(),
                    backend: StepBackend::AiSidecar,
                    model: Some(model_id),
                    millis: started.elapsed().as_secs_f64() * 1000.0,
                    gpu_error: None,
                });
            }
        }
        index += 1;
    }
    Ok((current, records))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::Rgba8;
    use vpaint_core::geom::Point;

    /// 7x5 RGBA test image with varied colours and alpha (incl. 0 and 255).
    pub(crate) fn test_surface() -> Surface {
        let (width, height) = (7u32, 5u32);
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.push(Rgba8::new(
                    (x * 37 + y * 11) as u8,
                    (y * 53 + 20) as u8,
                    (255 - x * 30) as u8,
                    [255u8, 0, 128, 200, 64, 255, 1][((x + y) % 7) as usize],
                ));
            }
        }
        Surface::from_pixels(width, height, pixels).unwrap()
    }

    fn reference_chain() -> Vec<EffectSpec> {
        vec![
            EffectSpec::BrightnessContrast {
                brightness: 0.2,
                contrast: 0.3,
            },
            EffectSpec::GaussianBlur { radius: 1.5 },
            EffectSpec::Invert,
        ]
    }

    #[test]
    fn cpu_chain_matches_manual_apply_effect_exactly() {
        let input = test_surface();
        let snapshot = input.clone();
        let chain = reference_chain();
        let (out, records) = run_chain(&input, &chain, None, &mut Executor::Cpu).unwrap();

        let mut expected = input.clone();
        for spec in &chain {
            expected = apply_effect(&expected, spec);
        }
        assert_eq!(out, expected, "headless CPU chain == manual apply_effect");
        assert_eq!(input, snapshot, "input surface is not mutated");
        assert_ne!(out, input, "chain changes pixels");
        for (o, i) in out.pixels().iter().zip(input.pixels()) {
            assert_eq!(o.a, i.a, "these effects preserve alpha");
        }
        let names: Vec<&str> = records.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["brightness_contrast", "gaussian_blur", "invert"]);
        assert!(records.iter().all(|r| r.backend == StepBackend::Cpu));
    }

    #[test]
    fn order_matters_and_is_preserved() {
        let input = test_surface();
        let a = [
            EffectSpec::Posterize { levels: 3 },
            EffectSpec::GaussianBlur { radius: 2.0 },
        ];
        let b = [a[1], a[0]];
        let (out_a, _) = run_chain(&input, &a, None, &mut Executor::Cpu).unwrap();
        let (out_b, _) = run_chain(&input, &b, None, &mut Executor::Cpu).unwrap();
        assert_ne!(out_a, out_b);
        assert_eq!(
            out_a,
            apply_effect(&apply_effect(&input, &a[0]), &a[1]),
            "first argument runs first"
        );
    }

    #[test]
    fn specs_are_sanitized_like_the_editor() {
        let input = test_surface();
        let wild = EffectSpec::BrightnessContrast {
            brightness: f32::INFINITY,
            contrast: f32::NAN,
        };
        let (out, _) = run_chain(&input, &[wild], None, &mut Executor::Cpu).unwrap();
        assert_eq!(out, apply_effect(&input, &wild.sanitized()));
    }

    #[test]
    fn masked_chain_matches_apply_masked_per_step() {
        let input = test_surface();
        let (width, height) = (input.width(), input.height());
        // Soft mask: left columns 0, a ramp in the middle, right columns 255.
        let coverage: Vec<u8> = (0..height)
            .flat_map(|_| (0..width).map(|x| [0u8, 0, 40, 128, 220, 255, 255][x as usize]))
            .collect();
        let selection = Selection::from_mask(width, height, coverage.clone()).unwrap();
        let chain = reference_chain();
        let (out, _) = run_chain(&input, &chain, Some(&selection), &mut Executor::Cpu).unwrap();

        let mut expected = input.clone();
        for spec in &chain {
            let effected = apply_effect(&expected, spec);
            expected = apply_masked(&expected, &effected, Some(&selection));
        }
        assert_eq!(out, expected, "per-step apply_masked semantics");

        // Coverage 0 pixels are untouched.
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                let p = Point::new(x, y);
                if coverage[(y as u32 * width + x as u32) as usize] == 0 {
                    assert_eq!(out.get(p), input.get(p), "unmasked pixel {p:?}");
                }
            }
        }

        // For a pointwise chain, coverage 255 pixels equal the unmasked chain.
        let pointwise = [EffectSpec::Invert, EffectSpec::Sepia];
        let (masked, _) =
            run_chain(&input, &pointwise, Some(&selection), &mut Executor::Cpu).unwrap();
        let (unmasked, _) = run_chain(&input, &pointwise, None, &mut Executor::Cpu).unwrap();
        for y in 0..height as i32 {
            for x in 5..width as i32 {
                let p = Point::new(x, y);
                assert_eq!(masked.get(p), unmasked.get(p), "fully masked pixel {p:?}");
            }
        }
    }
}
