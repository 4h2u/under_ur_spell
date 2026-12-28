//! Desktop launcher for `Vulkan Paint Video`.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::Renderer;
use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
use vpaint_video_audio::{AudioMasterClock, DEFAULT_SAMPLE_RATE, open_best_audio_backend};
use vpaint_video_engine::default_session_socket_path;
use vpaint_video_gpu::open_vulkan_device_with_dmabuf;
use vpaint_video_math::avx2_fma_available;
use vpaint_video_media::{FfmpegVaapiDecoder, MediaDecoder, probe_ffmpeg_vaapi_support};

const APP_TITLE: &str = "Vulkan Paint Video";

fn print_usage() {
    println!("Usage: vpaint-video [OPTIONS] [MEDIA_FILES...]");
    println!();
    println!("Options:");
    println!("  -h, --help   Print this help message and exit");
    println!("      --diag   Run GPU/VA-API/FFmpeg/audio/SIMD/IPC diagnostics and exit");
}

fn run_diagnostics(files: &[PathBuf]) {
    println!("=== {APP_TITLE} Diagnostics ===");
    println!();

    println!("[1/5] GPU / Vulkan DMA-BUF Zero-Copy");
    match open_vulkan_device_with_dmabuf() {
        Ok(ctx) => {
            let caps = &ctx.capabilities;
            let dmabuf = &ctx.dmabuf_support;
            println!("  adapter:                    {}", caps.adapter_name);
            println!("  backend:                    {:?}", caps.backend);
            println!("  is_software_adapter:        {}", caps.is_software_adapter);
            println!(
                "  has_external_memory_fd:     {}",
                dmabuf.has_external_memory_fd
            );
            println!(
                "  has_external_memory_dmabuf: {}",
                dmabuf.has_external_memory_dmabuf
            );
            println!(
                "  has_drm_format_modifier:    {}",
                dmabuf.has_drm_format_modifier
            );
            println!(
                "  is_zero_copy_ready:         {}",
                dmabuf.is_zero_copy_ready()
            );
            println!(
                "  supports_rgba16f_storage:   {}",
                caps.supports_rgba16f_storage
            );
        }
        Err(err) => {
            println!("  error:                      {err}");
        }
    }
    println!();

    println!("[2/5] FFmpeg / VA-API");
    let media = probe_ffmpeg_vaapi_support();
    println!("  libavformat:                {}", media.libavformat);
    println!("  libavcodec:                 {}", media.libavcodec);
    println!("  libavutil:                  {}", media.libavutil);
    println!("  libva:                      {}", media.libva);
    println!(
        "  render_node:                {}",
        media.render_node.as_deref().unwrap_or("<none>")
    );
    println!("  is_decode_ready:            {}", media.is_decode_ready());
    println!(
        "  is_vaapi_zero_copy_ready:   {}",
        media.is_vaapi_zero_copy_ready()
    );
    println!(
        "  native_ffmpeg_compiled:     {}",
        vpaint_video_media::is_native_ffmpeg_compiled()
    );
    println!();

    println!("[3/5] Audio");
    let audio = open_best_audio_backend(
        DEFAULT_SAMPLE_RATE,
        AudioMasterClock::new(DEFAULT_SAMPLE_RATE),
    );
    println!("  name:                       {}", audio.name());
    println!("  kind:                       {:?}", audio.kind());
    println!();

    println!("[4/5] SIMD Math");
    println!("  avx2_fma_available:         {}", avx2_fma_available());
    println!();

    println!("[5/5] IPC Socket");
    println!(
        "  default_session_socket:     {}",
        default_session_socket_path().display()
    );

    if !files.is_empty() {
        println!();
        println!("[Media Probe]");
        for path in files {
            println!("  file: {}", path.display());
            match FfmpegVaapiDecoder::open(path) {
                Ok(mut decoder) => {
                    match decoder.probe() {
                        Ok(info) => {
                            println!(
                                "    probe: {}x{} {}/{} fps, codec={}, format={:?}, color={:?}, sr={} Hz ({} ch), hw_accel={:?}, duration_ticks={}",
                                info.width,
                                info.height,
                                info.fps_num,
                                info.fps_den,
                                info.codec_name,
                                info.pixel_format,
                                info.color_space,
                                info.sample_rate,
                                info.channels,
                                info.hw_accel,
                                info.duration_ticks
                            );
                        }
                        Err(err) => {
                            println!("    probe error: {err}");
                        }
                    }
                    match decoder.decode_next_video() {
                        Ok(Some(frame)) => {
                            let mode = if frame.is_zero_copy() {
                                "ZERO-COPY DMA-BUF"
                            } else {
                                "CPU planes"
                            };
                            println!(
                                "    frame 0: {mode} ({}x{}, {:?}, pts={})",
                                frame.meta.width,
                                frame.meta.height,
                                frame.meta.format,
                                frame.meta.pts_ticks
                            );
                        }
                        Ok(None) => println!("    frame 0: <end of stream>"),
                        Err(err) => println!("    frame 0 error: {err}"),
                    }
                }
                Err(err) => {
                    println!("    open error: {err}");
                }
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let mut diag = false;
    let mut files = Vec::new();
    for arg in std::env::args_os().skip(1) {
        if arg == "-h" || arg == "--help" {
            print_usage();
            return Ok(());
        } else if arg == "--diag" {
            diag = true;
        } else {
            files.push(PathBuf::from(arg));
        }
    }

    if diag {
        run_diagnostics(&files);
        return Ok(());
    }

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    log::info!("Starting {APP_TITLE}");

    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([960.0, 600.0]);

    let options = eframe::NativeOptions {
        viewport,
        renderer: Renderer::Wgpu,
        wgpu_options: vulkan_wgpu_config(),
        ..Default::default()
    };

    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            Ok(Box::new(vpaint_video_ui::VideoEditorApp::new_with_files(
                cc, files,
            )))
        }),
    )
}

fn vulkan_wgpu_config() -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::default();
    #[cfg(target_os = "linux")]
    {
        setup.instance_descriptor.backends = wgpu::Backends::VULKAN;
    }
    #[cfg(target_os = "windows")]
    {
        setup.instance_descriptor.backends = wgpu::Backends::VULKAN | wgpu::Backends::DX12;
    }
    setup.power_preference = wgpu::PowerPreference::HighPerformance;
    setup.device_descriptor = Arc::new(|adapter: &wgpu::Adapter| {
        let limits = adapter.limits();
        wgpu::DeviceDescriptor {
            label: Some("vpaint-video device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(limits),
            memory_hints: wgpu::MemoryHints::Performance,
        }
    });
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}
