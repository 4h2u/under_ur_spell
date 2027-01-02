//! 4nd3r_4r_sp3ll — a native Paint.NET alternative on Rust, egui/eframe and
//! Vulkan/wgpu.
//!
//! Start: `vspell [PATH]` or `vpaint [PATH]` opens an image or a `.vpaint` project. Without a path
//! an empty document starts; files can be opened by drag and drop or the
//! File menu. “Open” is an image picker with tiles,
//! preview and completion (no native `rfd`).

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

// Use Microsoft's mimalloc on Windows: significantly faster than the default
// Win32 HeapAlloc for multi-threaded brush/selection/UI allocations.
#[cfg(target_os = "windows")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

// Hint NVIDIA Optimus and AMD Switchable Graphics drivers on Windows laptops
// to pick the dedicated high-performance GPU instead of the integrated GPU.
#[cfg(target_os = "windows")]
#[unsafe(no_mangle)]
pub static NvOptimusEnablement: u32 = 1;

#[cfg(target_os = "windows")]
#[unsafe(no_mangle)]
pub static AmdPowerXpressRequestHighPerformance: i32 = 1;

mod acquire;
mod actions;
mod ai_colorize;
mod ai_download;
mod ai_effects_ui;
mod ai_extra_ui;
mod ai_sidecar_job;
mod ai_upscale_ui;
mod app;
mod canvas;
mod clipboard;
mod color_popup;
mod krita_ui;
mod color_ui;
mod crash;
mod edit_lock;
mod effect_menu;
mod effects;
mod generative_glitch_ui;
mod glitch_art_ui;
mod glitch_sweep_ui;
mod glitch_ui;
mod gpu;
mod image_zoom;
mod instance;
mod lineart_ui;
mod mcp_effect_params;
mod mcp_live;
mod mcp_ui;
mod ops;
mod panels;
mod smart_select;
mod photo_effects_ui;
mod picker;
mod plugins;
mod portable;
mod preview;
mod radial;
mod scribble_ui;
mod selection_fill;
mod selection_ui;
mod settings;
mod text;
mod theme;
mod thumbnail;
mod thumbs;
mod tool_icon;
mod visualizer;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use eframe::Renderer;
use eframe::egui;
use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
use wgpu::Backends;

const APP_NAME: &str = "4nd3r_4r_sp3ll";
const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/vpaint.png");

fn window_icon() -> Option<Arc<egui::IconData>> {
    let image = image::load_from_memory(APP_ICON_PNG).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    }))
}

#[derive(Debug, PartialEq, Eq)]
struct Cli {
    action: Option<CliAction>,
    portable: bool,
    no_detach: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Help,
    Version,
    Open(Vec<PathBuf>),
    Thumbnail {
        input: PathBuf,
        output: PathBuf,
        size: u32,
    },
    /// `--headless`: window-less effect chain (see `docs/HEADLESS.md`).
    Headless(vpaint_headless::HeadlessCommand),
    /// `--mcp`: headless MCP (Model Context Protocol) JSON-RPC 2.0 server on stdio (see `docs/MCP.md`).
    Mcp,
    /// `--mcp-live`: live GUI MCP JSON-RPC 2.0 server on stdio connecting to a running editor (see `docs/MCP.md`).
    McpLive,
}

/// Reattaches the parent terminal console on Windows (`windows_subsystem = "windows"`)
/// when invoked with CLI-only flags so stdout/stderr appear in PowerShell / `cmd.exe`.
/// Skips `--mcp` / `--mcp-live` so redirected JSON-RPC stdio pipes remain untouched.
#[cfg(target_os = "windows")]
fn attach_parent_console_for_cli(args: &[String]) {
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(dwProcessId: u32) -> i32;
    }

    let is_mcp = args.iter().any(|arg| arg == "--mcp" || arg == "--mcp-live");
    if is_mcp {
        return;
    }
    let is_cli = args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--headless" | "--help" | "-h" | "--version" | "-V" | "--thumbnail"
        )
    });
    if is_cli {
        // SAFETY: Win32 `AttachConsole(ATTACH_PARENT_PROCESS)` is safe to invoke at
        // startup; failure merely means no parent console exists.
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "windows")]
    attach_parent_console_for_cli(&raw_args);

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,vpaint=info"))
        .init();

    let is_headless = raw_args.iter().any(|arg| arg == "--headless");
    let cli = match parse_args(raw_args) {
        Ok(cli) => cli,
        Err(message) => {
            eprintln!("vpaint: error: {message}");
            if is_headless {
                eprintln!("Use `vpaint --headless --help` for help.");
            } else {
                eprintln!("Use `vpaint --help` for help.");
            }
            return ExitCode::from(2);
        }
    };
    // Headless and MCP modes: no window, no display, no single-instance socket,
    // no detach, no portable/crash setup. Runs before anything GUI-related.
    let cli = match cli {
        Cli {
            action: Some(CliAction::Headless(command)),
            ..
        } => return ExitCode::from(vpaint_headless::execute(command)),
        Cli {
            action: Some(CliAction::Mcp),
            ..
        } => return ExitCode::from(vpaint_mcp::run_stdio()),
        Cli {
            action: Some(CliAction::McpLive),
            ..
        } => return ExitCode::from(vpaint_mcp::live::run_live_stdio()),
        other => other,
    };
    let portable = portable::current(cli.portable);
    crash::install_hook_in(portable.as_ref().map(|paths| paths.crashes.clone()));

    #[cfg(unix)]
    let no_detach = cli.no_detach;
    let initial: Vec<PathBuf> = match cli.action {
        Some(CliAction::Help) => {
            print_help();
            return ExitCode::SUCCESS;
        }
        Some(CliAction::Version) => {
            println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(CliAction::Open(paths)) => paths,
        Some(CliAction::Thumbnail {
            input,
            output,
            size,
        }) => {
            // Thumbnailer mode: no GUI, no single-instance socket.
            return match thumbnail::render_thumbnail(&input, &output, size) {
                Ok(()) => ExitCode::SUCCESS,
                Err(message) => {
                    eprintln!("vpaint: {message}");
                    ExitCode::FAILURE
                }
            };
        }
        Some(CliAction::Headless(_)) => unreachable!("--headless is dispatched before GUI setup"),
        Some(CliAction::Mcp) => unreachable!("--mcp is dispatched before GUI setup"),
        Some(CliAction::McpLive) => unreachable!("--mcp-live is dispatched before GUI setup"),
        None => Vec::new(),
    };

    // A GUI launch from a terminal must not keep the shell blocked. Detach by
    // re-executing ourselves in a new session with no inherited stdio. Desktop
    // launchers (no TTY) and --no-detach/VPAINT_NO_DETACH stay foreground.
    #[cfg(unix)]
    if let Some(code) = detach_if_terminal(no_detach) {
        return code;
    }

    let instance_rx = match instance::acquire(&initial) {
        instance::InstanceAcquire::Secondary => {
            // Arguments were handed to the running instance.
            return ExitCode::SUCCESS;
        }
        instance::InstanceAcquire::Primary(listener) => {
            log::info!(
                "Single-instance socket: {}",
                listener.socket_path().display()
            );
            let (receiver, _socket) = listener.into_parts();
            Some(receiver)
        }
        instance::InstanceAcquire::Unavailable => None,
    };

    if let Err(err) = run(initial, instance_rx, portable) {
        eprintln!("vpaint: {err}");
        eprintln!(
            "Note: 4nd3r_4r_sp3ll explicitly requests wgpu's Vulkan backend. \
             Check `vulkaninfo --summary` and install a Vulkan driver if needed \
             (AMD: RADV/Mesa, NVIDIA: proprietary driver)."
        );
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Returns Some(success) when this process spawned a detached GUI child and
/// should exit. Errors fall back to running in the foreground so a broken
/// detach cannot prevent the editor from starting.
#[cfg(unix)]
fn detach_if_terminal(no_detach: bool) -> Option<ExitCode> {
    use std::io::IsTerminal;
    if no_detach
        || std::env::var_os("VPAINT_NO_DETACH").is_some()
        || std::env::var_os("VPAINT_DETACHED").is_some()
    {
        return None;
    }
    if !(std::io::stdin().is_terminal()
        || std::io::stdout().is_terminal()
        || std::io::stderr().is_terminal())
    {
        return None;
    }
    match spawn_detached() {
        Ok(()) => Some(ExitCode::SUCCESS),
        Err(err) => {
            eprintln!("vpaint: could not detach from the terminal: {err}");
            eprintln!("vpaint: continuing in the foreground; use --no-detach to silence this.");
            None
        }
    }
}

#[cfg(unix)]
fn spawn_detached() -> std::io::Result<()> {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command
        .args(std::env::args_os().skip(1))
        .env("VPAINT_DETACHED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and this closure runs in the child
    // after fork and before exec; it only calls libc::setsid and reads errno.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn()?;
    drop(child);
    Ok(())
}

#[cfg(target_os = "linux")]
fn x11_authority_file_available() -> bool {
    x11_authority_path_exists(
        std::env::var_os("XAUTHORITY").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

#[cfg(target_os = "linux")]
fn x11_authority_path_exists(
    xauthority: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> bool {
    if let Some(path) = xauthority {
        let path = std::path::Path::new(path);
        if !path.as_os_str().is_empty() && path.is_file() {
            return true;
        }
    }
    home.is_some_and(|home| {
        let path = std::path::Path::new(home);
        !path.as_os_str().is_empty() && path.join(".Xauthority").is_file()
    })
}

/// KDE service menus can inherit an old XAUTHORITY path after XWayland
/// recreated its auth file. Recover the current path from the systemd user
/// session so we can keep using X11 consistently (matching the normal launch
/// scale and retaining XDND drag & drop). If recovery fails, Wayland remains
/// available and is selected by the backend check below.
#[cfg(target_os = "linux")]
fn recover_session_x11_authority() {
    if std::env::var_os("DISPLAY").is_none_or(|value| value.is_empty())
        || x11_authority_file_available()
    {
        return;
    }
    let Ok(output) = std::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    if let Some(path) = text.lines().find_map(|line| {
        let value = line.strip_prefix("XAUTHORITY=")?;
        let path = std::path::PathBuf::from(value);
        path.is_file().then_some(path)
    }) {
        // SAFETY: called once on the main thread before any worker threads and
        // before winit starts reading the environment.
        unsafe { std::env::set_var("XAUTHORITY", path) };
    }
}

fn run(
    initial: Vec<PathBuf>,
    instance_rx: Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
    portable: Option<portable::PortablePaths>,
) -> eframe::Result {
    #[cfg(target_os = "linux")]
    recover_session_x11_authority();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_decorations(false)
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([960.0, 600.0]);
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let mut native_options = eframe::NativeOptions {
        viewport,
        renderer: Renderer::Wgpu,
        wgpu_options: vulkan_wgpu_config(),
        ..Default::default()
    };
    // winit 0.30 has no file drag & drop on Wayland. Under KDE we run through
    // XWayland instead, where XDND delivers dropped files to the app. Only
    // force X11 when an actual authority file exists: KDE launchers can inherit
    // a stale XAUTHORITY path after the X socket was recreated; forcing a dead
    // X11 connection would hide a perfectly usable Wayland session.
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty())
        && x11_authority_file_available()
    {
        use winit::platform::x11::EventLoopBuilderExtX11 as _;
        native_options.event_loop_builder = Some(Box::new(|builder| {
            builder.with_x11();
        }));
    }

    let creator: eframe::AppCreator<'_> = Box::new(move |cc| {
        Ok(
            Box::new(app::EditorApp::new(cc, initial, instance_rx, portable))
                as Box<dyn eframe::App>,
        )
    });

    eframe::run_native(APP_NAME, native_options, creator)
}

/// wgpu configuration for 4nd3r_4r_sp3ll.
///
/// On Linux, `Backends::VULKAN` is set explicitly so startup fails cleanly
/// instead of silently falling back to OpenGL. On Windows, `Backends::VULKAN |
/// Backends::DX12` is enabled so devices and VMs without a Vulkan ICD still run
/// hardware-accelerated via DX12, with `HighPerformance` GPU selection and
/// 1-frame swapchain latency for responsive brush input.
fn vulkan_wgpu_config() -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::default();
    #[cfg(target_os = "windows")]
    {
        setup.instance_descriptor.backends = Backends::VULKAN | Backends::DX12;
    }
    #[cfg(not(target_os = "windows"))]
    {
        setup.instance_descriptor.backends = Backends::VULKAN;
    }
    setup.power_preference = wgpu::PowerPreference::HighPerformance;
    setup.device_descriptor = std::sync::Arc::new(|adapter: &wgpu::Adapter| {
        let limits = adapter.limits();
        wgpu::DeviceDescriptor {
            label: Some("4nd3r_4r_sp3ll device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits {
                // Documents may be up to 16384 px wide/tall; otherwise eframe
                // only requests 8192 and leaves buffer limits below 8K effect needs.
                max_texture_dimension_2d: limits.max_texture_dimension_2d.min(16384),
                max_buffer_size: limits.max_buffer_size.min(1024 * 1024 * 1024),
                max_storage_buffer_binding_size: limits
                    .max_storage_buffer_binding_size
                    .min(512 * 1024 * 1024),
                ..wgpu::Limits::default()
            },
            memory_hints: wgpu::MemoryHints::Performance,
        }
    });
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        #[cfg(target_os = "windows")]
        desired_maximum_frame_latency: Some(1),
        ..Default::default()
    }
}

/// Convert a local path or a file:// URI (KDE `%U`, desktop metadata) into a
/// filesystem path. Other arguments stay untouched.
fn argument_path(argument: &str) -> PathBuf {
    if argument.starts_with("file://") {
        if let Some(path) = clipboard::local_path_from_text(argument) {
            return path;
        }
    }
    PathBuf::from(argument)
}

fn parse_args<I>(args: I) -> Result<Cli, String>
where
    I: IntoIterator<Item = String>,
{
    let args: Vec<String> = args.into_iter().collect();
    let opts_prefix = match args.iter().position(|arg| arg == "--") {
        Some(pos) => &args[..pos],
        None => &args[..],
    };
    // `--mcp-live` starts the live GUI MCP server on stdio; it cannot be
    // combined with `--mcp`, `--headless`, `--thumbnail`, GUI flags, or paths.
    if opts_prefix.iter().any(|arg| arg == "--mcp-live") {
        if args.len() == 2 && args.iter().any(|arg| arg == "--help" || arg == "-h") {
            return Ok(Cli {
                action: Some(CliAction::Help),
                portable: false,
                no_detach: false,
            });
        }
        if args.len() != 1 {
            return Err(
                "--mcp-live cannot be combined with other arguments (such as --mcp, --headless, --thumbnail, or paths)"
                    .to_owned(),
            );
        }
        return Ok(Cli {
            action: Some(CliAction::McpLive),
            portable: false,
            no_detach: false,
        });
    }
    // `--mcp` starts the headless JSON-RPC 2.0 MCP server on stdio; it cannot
    // be combined with `--headless`, `--thumbnail`, GUI flags, or paths.
    if opts_prefix.iter().any(|arg| arg == "--mcp") {
        if args.len() == 2 && args.iter().any(|arg| arg == "--help" || arg == "-h") {
            return Ok(Cli {
                action: Some(CliAction::Help),
                portable: false,
                no_detach: false,
            });
        }
        if args.len() != 1 {
            return Err(
                "--mcp cannot be combined with other arguments (such as --headless, --thumbnail, or paths)"
                    .to_owned(),
            );
        }
        return Ok(Cli {
            action: Some(CliAction::Mcp),
            portable: false,
            no_detach: false,
        });
    }
    // `--headless` anywhere before `--` switches to the headless parser for the whole
    // command line; it rejects GUI paths, --thumbnail and GUI-only options.
    if let Some(position) = opts_prefix.iter().position(|arg| arg == "--headless") {
        let rest = args
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != position)
            .map(|(_, arg)| arg.clone());
        let command = vpaint_headless::parse_args(rest).map_err(|error| error.to_string())?;
        return Ok(Cli {
            action: Some(CliAction::Headless(command)),
            portable: false,
            no_detach: false,
        });
    }
    let mut open: Vec<PathBuf> = Vec::new();
    let mut portable = false;
    let mut no_detach = false;
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--" => {
                for path in &args[index + 1..] {
                    open.push(argument_path(path));
                }
                break;
            }
            "-h" | "--help" => {
                return Ok(Cli {
                    action: Some(CliAction::Help),
                    portable,
                    no_detach,
                });
            }
            "-V" | "--version" => {
                return Ok(Cli {
                    action: Some(CliAction::Version),
                    portable,
                    no_detach,
                });
            }
            "--portable" => portable = true,
            "--no-detach" => no_detach = true,
            "--thumbnail" => {
                if index != 0 || !open.is_empty() || portable || no_detach {
                    return Err("--thumbnail cannot be combined with other arguments.".to_owned());
                }
                if index + 3 >= args.len() {
                    return Err(
                        "--thumbnail expects: <input> <output.png> <size 16..=1024>".to_owned()
                    );
                }
                let input = argument_path(&args[index + 1]);
                let output = argument_path(&args[index + 2]);
                let size = args[index + 3].parse::<u32>().map_err(|_| {
                    "--thumbnail: size must be an integer between 16 and 1024.".to_owned()
                })?;
                if !(thumbnail::MIN_THUMBNAIL_SIZE..=thumbnail::MAX_THUMBNAIL_SIZE).contains(&size)
                {
                    return Err(format!(
                        "--thumbnail: size must be between {} and {}.",
                        thumbnail::MIN_THUMBNAIL_SIZE,
                        thumbnail::MAX_THUMBNAIL_SIZE
                    ));
                }
                if index + 4 != args.len() {
                    return Err("--thumbnail cannot be combined with other arguments.".to_owned());
                }
                return Ok(Cli {
                    action: Some(CliAction::Thumbnail {
                        input,
                        output,
                        size,
                    }),
                    portable,
                    no_detach,
                });
            }
            flag if flag.starts_with('-') && flag != "-" => {
                return Err(format!("Unknown option `{flag}`"));
            }
            path => open.push(argument_path(path)),
        }
        index += 1;
    }
    Ok(Cli {
        action: (!open.is_empty()).then_some(CliAction::Open(open)),
        portable,
        no_detach,
    })
}

fn print_help() {
    println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("Usage: vspell [OPTIONS] [PATH …]");
    println!("       vpaint [OPTIONS] [PATH …]");
    println!();
    println!("  PATH …                image (.png/.jpg/.jpeg/.webp/.bmp/.gif)");
    println!("                        or project (.vpaint) to open");
    println!("  -h, --help            show this help");
    println!("  -V, --version         show version");
    println!("  --portable            settings/plugins/crashes next to the binary");
    println!("  --no-detach           stay attached to the terminal (default: detach from a TTY)");
    println!("  --thumbnail <in> <out.png> <size>");
    println!("                        render preview (max. side length 16..=1024, PNG)");
    println!("  --headless --input <in> --output <out> (--recipe <file.json> | --effect <json> …)");
    println!("             [--mask <mask.png>] [--device auto|gpu|cpu] [--ai-timeout <secs>]");
    println!("             [--overwrite] [--report text|json]");
    println!(
        "                        apply classical or AI effect chains without a window or display;"
    );
    println!("                        `vspell --headless --help` / `vpaint --headless --help` and docs/HEADLESS.md");
    println!("  --mcp                 start headless MCP (Model Context Protocol) JSON-RPC 2.0");
    println!(
        "                        server over stdio (labeled contact-sheet sweeps; docs/MCP.md)"
    );
    println!("  --mcp-live            start live GUI MCP JSON-RPC 2.0 server over stdio");
    println!("                        (connects to a running editor via MCP -> Live MCP Bridge)");
    println!();
    println!("In the editor: File menu, drag & drop, B/E/M/F/I, Ctrl+Z/Ctrl+Shift+Z,");
    println!("Ctrl+S, Del; mouse wheel = pan, Ctrl+mouse wheel = zoom.");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_single_path() {
        assert_eq!(
            parse_args(args(&["image.png"])).unwrap().action,
            Some(CliAction::Open(vec![PathBuf::from("image.png")]))
        );
        // Multiple paths are opened as tabs.
        assert_eq!(
            parse_args(args(&["a.png", "b.png"])).unwrap().action,
            Some(CliAction::Open(vec![
                PathBuf::from("a.png"),
                PathBuf::from("b.png")
            ]))
        );
        assert_eq!(parse_args(args(&[])).unwrap().action, None);
        assert!(!parse_args(args(&[])).unwrap().portable);
    }

    #[test]
    fn help_and_version_win() {
        assert_eq!(
            parse_args(args(&["--help"])).unwrap().action,
            Some(CliAction::Help)
        );
        assert_eq!(
            parse_args(args(&["image.png", "-V"])).unwrap().action,
            Some(CliAction::Version)
        );
    }

    #[test]
    fn no_detach_flag_is_parsed_and_combines_with_paths() {
        let cli = parse_args(args(&["--no-detach", "image.png"])).unwrap();
        assert!(cli.no_detach);
        assert_eq!(
            cli.action,
            Some(CliAction::Open(vec![PathBuf::from("image.png")]))
        );
        assert!(!parse_args(args(&["image.png"])).unwrap().no_detach);
    }

    #[test]
    fn portable_flag_combines_with_paths_and_help() {
        let cli = parse_args(args(&["--portable", "image.png"])).unwrap();
        assert!(cli.portable);
        assert_eq!(
            cli.action,
            Some(CliAction::Open(vec![PathBuf::from("image.png")]))
        );
        assert!(parse_args(args(&["--portable"])).unwrap().portable);
        assert!(
            parse_args(args(&["--portable", "--help"]))
                .unwrap()
                .portable
        );
        assert!(!parse_args(args(&["image.png"])).unwrap().portable);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_is_only_forced_when_authority_file_exists() {
        use std::ffi::OsStr;
        assert!(!x11_authority_path_exists(None, None));
        let dir = std::env::temp_dir().join(format!("vpaint-xauth-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("xauth");
        std::fs::write(&file, b"test").expect("temp xauth");
        assert!(x11_authority_path_exists(Some(file.as_os_str()), None));
        assert!(
            x11_authority_path_exists(
                Some(OsStr::new("/nonexistent/vpaint-xauth")),
                Some(dir.as_os_str())
            ) == false
        );
        std::fs::write(dir.join(".Xauthority"), b"test").expect("home xauth");
        assert!(x11_authority_path_exists(
            Some(OsStr::new("/nonexistent/vpaint-xauth")),
            Some(dir.as_os_str())
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_url_arguments_are_converted_to_local_paths() {
        let cli = parse_args(args(&["file:///tmp/a%20picture.png"])).unwrap();
        assert_eq!(
            cli.action,
            Some(CliAction::Open(vec![PathBuf::from("/tmp/a picture.png")]))
        );
    }

    #[test]
    fn parses_thumbnail_mode_and_errors() {
        let parsed = parse_args(args(&["--thumbnail", "in.png", "out.png", "256"]))
            .expect("parse")
            .action;
        match parsed {
            Some(CliAction::Thumbnail {
                input,
                output,
                size,
            }) => {
                assert_eq!(input, PathBuf::from("in.png"));
                assert_eq!(output, PathBuf::from("out.png"));
                assert_eq!(size, 256);
            }
            other => panic!("expected Thumbnail, got {other:?}"),
        }
        assert!(parse_args(args(&["--thumbnail", "in.png", "out.png"])).is_err());
        assert!(parse_args(args(&["--thumbnail", "in.png", "out.png", "abc"])).is_err());
        assert!(parse_args(args(&["--thumbnail", "in.png", "out.png", "4096"])).is_err());
        assert!(parse_args(args(&["--thumbnail", "in.png", "out.png", "64", "extra"])).is_err());
    }

    #[test]
    fn rejects_unknown_option_only() {
        assert!(parse_args(args(&["--wat"])).is_err());
        assert!(parse_args(args(&["a.png", "b.png"])).is_ok());
    }

    #[test]
    fn parses_headless_mode_anywhere_on_the_command_line() {
        let expected = vpaint_headless::HeadlessCommand::Run(vpaint_headless::HeadlessArgs {
            input: PathBuf::from("in.png"),
            output: PathBuf::from("out.png"),
            effects: vpaint_headless::EffectSource::Inline(vec![
                "\"invert\"".to_owned(),
                "\"sepia\"".to_owned(),
            ]),
            mask: None,
            device: vpaint_headless::Device::Cpu,
            overwrite: false,
            report: None,
            ai_timeout_secs: vpaint_headless::DEFAULT_AI_TIMEOUT_SECS,
        });
        for list in [
            &[
                "--headless",
                "--input",
                "in.png",
                "--output",
                "out.png",
                "--effect",
                "\"invert\"",
                "--effect",
                "\"sepia\"",
                "--device",
                "cpu",
            ][..],
            &[
                "--input",
                "in.png",
                "--headless",
                "--output",
                "out.png",
                "--effect",
                "\"invert\"",
                "--effect",
                "\"sepia\"",
                "--device",
                "cpu",
            ][..],
        ] {
            assert_eq!(
                parse_args(args(list)).unwrap().action,
                Some(CliAction::Headless(expected.clone())),
                "{list:?}"
            );
        }
        assert_eq!(
            parse_args(args(&["--headless", "--help"])).unwrap().action,
            Some(CliAction::Headless(vpaint_headless::HeadlessCommand::Help))
        );
    }

    #[test]
    fn headless_conflicts_with_thumbnail_and_gui_paths() {
        let base = [
            "--headless",
            "--input",
            "in.png",
            "--output",
            "out.png",
            "--effect",
            "\"invert\"",
        ];
        let with = |extra: &[&str]| {
            let mut list = base.to_vec();
            list.extend_from_slice(extra);
            parse_args(args(&list))
        };
        assert!(with(&[]).is_ok());
        assert!(with(&["--thumbnail", "a.png", "b.png", "64"]).is_err());
        assert!(with(&["picture.png"]).is_err());
        assert!(with(&["--portable"]).is_err());
        assert!(
            parse_args(args(&[
                "--thumbnail",
                "in.png",
                "out.png",
                "64",
                "--headless"
            ]))
            .is_err()
        );
        assert!(parse_args(args(&["--headless"])).is_err());
    }

    #[test]
    fn mcp_mode_parses_and_rejects_conflicts() {
        assert_eq!(
            parse_args(args(&["--mcp"])).unwrap().action,
            Some(CliAction::Mcp)
        );
        assert!(parse_args(args(&["--mcp", "--headless"])).is_err());
        assert!(parse_args(args(&["--mcp", "picture.png"])).is_err());
        assert!(parse_args(args(&["--mcp", "--thumbnail", "a.png", "b.png", "64"])).is_err());
        assert!(parse_args(args(&["--portable", "--mcp"])).is_err());
    }

    #[test]
    fn mcp_live_mode_parses_and_rejects_conflicts() {
        assert_eq!(
            parse_args(args(&["--mcp-live"])).unwrap().action,
            Some(CliAction::McpLive)
        );
        assert!(parse_args(args(&["--mcp-live", "--mcp"])).is_err());
        assert!(parse_args(args(&["--mcp-live", "--headless"])).is_err());
        assert!(parse_args(args(&["--mcp-live", "picture.png"])).is_err());
        assert!(parse_args(args(&["--mcp-live", "--thumbnail", "a.png", "b.png", "64"])).is_err());
        assert!(parse_args(args(&["--portable", "--mcp-live"])).is_err());
        assert_eq!(
            parse_args(args(&["--mcp", "--help"])).unwrap().action,
            Some(CliAction::Help)
        );
        assert_eq!(
            parse_args(args(&["--mcp-live", "--help"])).unwrap().action,
            Some(CliAction::Help)
        );
    }

    #[test]
    fn thumbnail_rejects_preceding_args_and_double_dash_opens_dash_files() {
        assert!(
            parse_args(args(&[
                "--portable",
                "--thumbnail",
                "in.png",
                "out.png",
                "64"
            ]))
            .is_err()
        );
        assert!(parse_args(args(&["a.png", "--thumbnail", "in.png", "out.png", "64"])).is_err());
        assert_eq!(
            parse_args(args(&["--", "-weird.png", "--mcp"]))
                .unwrap()
                .action,
            Some(CliAction::Open(vec![
                PathBuf::from("-weird.png"),
                PathBuf::from("--mcp"),
            ]))
        );
    }
}
