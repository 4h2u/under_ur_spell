use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use vpaint_ai_sidecar::{
    SidecarError, execute, help_text, ncnn_feature_linked, ncnn_gpu_count, ncnn_gpu_name,
    ort_feature_linked, parse_args,
};

static FINISHED: AtomicBool = AtomicBool::new(false);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match parse_args(args) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("vpaint-ai-sidecar: {err}");
            return ExitCode::from(2);
        }
    };
    if parsed.help {
        println!("{}", help_text());
        return ExitCode::SUCCESS;
    }
    if parsed.version {
        let gpu_count = ncnn_gpu_count();
        let gpu_name = if gpu_count > 0 {
            ncnn_gpu_name(0)
        } else {
            "none".to_owned()
        };
        println!(
            "vpaint-ai-sidecar 0.1.0\nruntime=onnxruntime-cpu+ncnn-vulkan\nort_linked={}\nncnn_linked={}\nncnn_gpu_count={}\nncnn_gpu_0={}",
            ort_feature_linked(),
            ncnn_feature_linked(),
            gpu_count,
            gpu_name
        );
        return ExitCode::SUCCESS;
    }
    if parsed.licenses {
        print_licenses();
        return ExitCode::SUCCESS;
    }
    if parsed.inspect {
        let Some(model) = parsed.model_only else {
            eprintln!("vpaint-ai-sidecar: --inspect requires --model");
            return ExitCode::from(2);
        };
        return match vpaint_ai_sidecar::inspect_model(&model) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(err) => fail(err),
        };
    }
    if parsed.interactive_segment {
        let (Some(model), Some(decoder)) = (parsed.model_only, parsed.decoder_only) else {
            eprintln!("vpaint-ai-sidecar: --interactive-segment requires --model and --decoder");
            return ExitCode::from(2);
        };
        return match vpaint_ai_sidecar::run_interactive_segment(
            &model,
            &decoder,
            parsed.device_only,
            parsed.threads_only,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => fail(err),
        };
    }
    let Some(job) = parsed.job else {
        eprintln!(
            "vpaint-ai-sidecar: missing effect arguments\n{}",
            help_text()
        );
        return ExitCode::from(2);
    };
    arm_timeout(parsed.timeout);
    match execute(&job) {
        Ok(report) => {
            FINISHED.store(true, Ordering::Relaxed);
            let _ = writeln!(
                io::stderr(),
                "vpaint-ai-sidecar: device={} gpu_used={} provider={} load_ms={} infer_ms={} rss_hwm_kib={}",
                report.device,
                report.gpu_used,
                report.provider,
                report.load_ms,
                report.infer_ms,
                report.rss_hwm_kib
            );
            ExitCode::SUCCESS
        }
        Err(err) => fail(err),
    }
}

fn fail(err: SidecarError) -> ExitCode {
    eprintln!("vpaint-ai-sidecar: {err}");
    let code = match err {
        SidecarError::Usage(_) => 2,
        SidecarError::Model(_) => 3,
        SidecarError::Runtime(_) => 4,
    };
    ExitCode::from(code)
}

fn arm_timeout(seconds: u64) {
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < deadline {
            if FINISHED.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !FINISHED.load(Ordering::Relaxed) {
            eprintln!("vpaint-ai-sidecar: timed out after {seconds}s");
            std::process::exit(124);
        }
    });
}

fn print_licenses() {
    println!(
        "vpaint-ai-sidecar links no editor code. The ONNX Runtime CPU library extracted \
         beside this binary is MIT, Copyright (c) Microsoft Corporation.\n\
         MI-GAN weights, when supplied by the user, are MIT, Copyright (c) 2024 Picsart AI Research (PAIR).\n\
         U²-Net weights, when supplied by the user, are Apache-2.0, Xuebin Qin et al.\n\
         This process does not download those files.\n\
         Full texts: packaging/ai/licenses/ and the runtime pack licenses/ directory."
    );
}
