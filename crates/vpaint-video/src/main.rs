//! Desktop launcher for `Vulkan Paint Video`.

use std::sync::Arc;

use eframe::Renderer;
use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};

const APP_TITLE: &str = "Vulkan Paint Video";

fn main() -> eframe::Result<()> {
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
        Box::new(|cc| Ok(Box::new(vpaint_video_ui::VideoEditorApp::new(cc)))),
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
