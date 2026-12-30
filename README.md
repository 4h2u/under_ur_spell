<p align="center">
  <img src="assets/vpaint.png" width="120" alt="Vulkan Paint logo">
</p>

<h1 align="center">Vulkan Paint</h1>

<p align="center">
  <strong>Native, GPU-accelerated image editor for Linux and Windows — Rust + Vulkan.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: GPL-2.0-or-later" src="https://img.shields.io/badge/license-GPL--2.0--or--later-2f7d6d"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.98.1-orange">
  <img alt="Backend" src="https://img.shields.io/badge/backend-wgpu%20%2F%20Vulkan%20%7C%20DX12-6d4aff">
  <img alt="Platform" src="https://img.shields.io/badge/platform-Linux%20%7C%20Windows-2b3440">
</p>

Vulkan Paint (`vpaint`) is a Paint.NET-inspired raster editor with an egui interface and a wgpu/Vulkan compositor. It is written from scratch in Rust; no Paint.NET code is included. Paint.NET is a behavioral/architectural reference only.

![Vulkan Paint editor](assets/vpaint-screenshot.jpg)

**Current Linux release:** [v0.4.0](https://github.com/4h2u/vulkan-paint/releases/tag/v0.4.0) — Linux x86_64 tarball and unified AI sidecar. Windows portable builds are published by the release workflow when available.

## Install & run

### Windows

**Prebuilt portable build (Windows 10/11 x86_64):** download `vpaint-<version>-x86_64-windows.zip` from [GitHub Releases](https://github.com/4h2u/vulkan-paint/releases), extract it anywhere and start `vpaint.exe`. No installer, no admin rights and no extra tools are needed.

The zip contains:

- `vpaint.exe` — the editor (CLI modes like `--headless`, `--help`, `--version` attach to the parent console on Windows)
- `vpaint-mcp.exe` & `vpaint-mcp-live.exe` — dedicated console-subsystem stdio MCP servers (Headless & Live GUI)
- `vpaint-ai-sidecar.exe` — bundled unified AI runtime (`0.7.0`) for Object Eraser, Remove Background (`U²-Net`, `ISNet-anime`, `BiRefNet Lite`), Real-ESRGAN (`x4-anime`, `x4v3`, `x2plus`), MobileSAM, Depth, Deblur, Face Restore & RIFE (models are downloaded on demand via **Model Installer…**)
- `plugins\` — example plugins (`.dll`)
- `README.md`, `THIRD-PARTY.md`

Settings live in `%APPDATA%\vpaint` (saved Workchains in `%APPDATA%\vpaint\workflows`), AI models and runtime caches in `%LOCALAPPDATA%\vpaint`. To update, download the new zip and replace the folder; settings and models are kept.

**From source on Windows** (Rust 1.98.1 via `rustup`, MSVC Build Tools, and `nasm` for the pure-Rust AVIF decoder via `winget install NASM.NASM`):

```powershell
git clone https://github.com/4h2u/vulkan-paint.git
cd vulkan-paint
.\install.ps1          # builds release, MCP servers & plugins and installs to %LOCALAPPDATA%\Programs\vpaint
.\install.ps1 -Run     # install, then start
```

`.\install.ps1` installs user-local without admin rights, adds the folder to your user `PATH`, creates a Start Menu shortcut and registers `.vpaint` under `HKCU`. Variants: `-NoBuild`, `-Prefix C:\Tools\vpaint`, `-Uninstall`.

```powershell
# direct build without installing
cargo build --release -p vpaint-app
.\target\release\vpaint.exe

# optional: build the AI sidecars (CPU, DirectML, or ncnn-vulkan GPU)
.\packaging\ai\build-windows-sidecar.ps1
.\packaging\ai\build-windows-sidecar.ps1 -DirectML
.\packaging\ai\build-windows-sidecar.ps1 -Ncnn
```

### Linux

**Prebuilt release (Linux x86_64):** download the latest tarball from [GitHub Releases](https://github.com/4h2u/vulkan-paint/releases), extract it, and run `bin/vpaint`:

```bash
tar -xzf vpaint-<version>-x86_64-linux.tar.gz
./vpaint-<version>-x86_64-linux/bin/vpaint image.png
```

**From source (user-local install, no root):**

```bash
git clone https://github.com/4h2u/vulkan-paint.git
cd vulkan-paint
./install.sh          # builds release and installs to ~/.local
./install.sh --run    # install, then start
vpaint
```

`./install.sh` keeps everything under `~/.local` (binary in `~/.local/lib/vpaint`, launcher in `~/.local/bin`, icon/desktop/MIME files under `~/.local/share`). It checks system prerequisites and reports missing packages; it never uses `sudo`. Useful variants:

```bash
./install.sh --no-build          # install an already-built release binary
PREFIX=/path/to/prefix ./install.sh
./install.sh --uninstall
```

For a direct build without installing:

```bash
cargo build --release -p vpaint-app
./target/release/vpaint
```

## Linux-Installation

`./install.sh` (or the lower-level `scripts/install-local.sh`) installs into `$PREFIX` (default `~/.local`):

- Binary: `$PREFIX/lib/vpaint/vpaint`, symlink `$PREFIX/bin/vpaint`
- Desktop entry: `$PREFIX/share/applications/vpaint.desktop` (`Exec=vpaint %F`)
- MIME package: `$PREFIX/share/mime/packages/vpaint.xml` (`application/x-vpaint`)
- Icon and updater helper under `$PREFIX/share` and `$PREFIX/lib/vpaint`

Remove the installation with `./install.sh --uninstall`.

### Requirements

**Windows**

- Windows 10 or 11, x86_64
- GPU with a **Vulkan** or **DirectX 12** driver (vpaint prefers the high-performance GPU on hybrid laptops and falls back to DX12 automatically)
- To build: Rust **1.98.1**, MSVC Build Tools, and `nasm` (required by the pure-Rust AVIF decoder `rav1d`; e.g. `winget install NASM.NASM`). Optional for the GPU AI sidecar (`-Ncnn`): Vulkan SDK.

**Linux**

- Linux x86_64, X11 or Wayland
- Working **Vulkan** loader + ICD/driver (the app explicitly uses Vulkan; no silent fallback)
- To build: Rust **1.98.1** (pinned in `rust-toolchain.toml`; `./install.sh` fetches it user-local if needed), C linker, `pkg-config`, Fontconfig, libdav1d and Vulkan development/runtime packages
- Optional: `img2webp`, `avifenc`, `cjxl`/`djxl`, G'MIC, CUPS/`lp`, `scanimage`, screenshot tools

On Debian/Ubuntu-like systems the build dependencies are typically:

```bash
sudo apt install build-essential pkg-config libfontconfig1-dev libdav1d-dev libvulkan1 mesa-vulkan-drivers
```

Started from a terminal, `vpaint` detaches so the shell returns and closing the terminal does not stop the editor. Use `--no-detach` or `VPAINT_NO_DETACH=1` to keep logs attached.

## Update

**Windows portable zip:** download the new zip from [GitHub Releases](https://github.com/4h2u/vulkan-paint/releases) and replace the old folder.

**Windows git checkout** (installed via `.\install.ps1`):

```powershell
.\update.ps1               # fetch, fast-forward, rebuild, reinstall
.\update.ps1 -Check        # compare installed/source/upstream; no build
.\update.ps1 -NoPull       # reinstall the current checkout
.\update.ps1 -Rollback     # restore the previous binary
.\update.ps1 -Run          # start after a successful update
```

`.\update.ps1` refuses dirty trees, never resets/stashes/force-pulls, swaps `vpaint.exe` safely even while running, and leaves `%APPDATA%\vpaint\settings.json` alone. The in-app startup **Update** banner runs it in the background on Windows too.

**Linux git checkout:** prebuilt release tarballs are published on GitHub Releases, but the updater builds from the checkout instead of downloading assets:

```bash
./update.sh                # fetch, fast-forward, rebuild, reinstall
./update.sh --check        # compare installed/source/upstream; no build
./update.sh --no-pull      # reinstall the current checkout
./update.sh --rollback     # restore the previous binary
./update.sh --run          # start after a successful update
```

The updater refuses dirty trees and root, never resets/stashes/force-pulls, and leaves `~/.config/vpaint/settings.json` alone. A startup banner may offer **Update**; it runs the installed updater in the background, then asks you to restart after success. It never installs automatically. A copied tarball/AppImage/Flatpak is not updated by `./update.sh`.

## Quick controls

| Input | Action |
|---|---|
| **B/E/M/F/I** | Brush / Eraser / Move / Fill / Eyedropper |
| **S/T/G/W** | Clone Stamp / Text / Gradient / Magic Wand |
| **U/O/L** | Shape tools |
| **Ctrl+Z / Ctrl+Shift+Z** | Undo / Redo |
| **Ctrl+S / Ctrl+Shift+S / Ctrl+O / Ctrl+N** | Save / Save As / Open / New |
| **Ctrl+C / Ctrl+X / Ctrl+V** | Copy / Cut / Paste |
| **Ctrl+Shift+V / Ctrl+Alt+V** | Paste into new layer / new image |
| **Ctrl+Tab / Ctrl+1…9** | Next tab / select tab |
| **F5–F9** | Toggle Tools / History / Layers / Colors / Settings |
| **Ctrl+wheel**, middle-drag / **Space+drag** | Zoom at cursor, pan |
| **Esc** | Cancel paths, selections, measurements, dialogs or strokes |

Full reference: [`docs/HOTKEYS.md`](docs/HOTKEYS.md).

## Command line

```bash
vpaint [PATH …]                          # open images/projects in the editor
vpaint --thumbnail in.png out.png 256    # desktop thumbnailer, no GUI
# apply editor & installed AI effects without a window/display (scripts, CI, servers):
vpaint --headless --input in.png --output out.png \
  --effect '{"gaussian_blur":{"radius":2.0}}' --effect '"invert"' [--mask mask.png] [--device auto|gpu|cpu] [--ai-timeout 300]
vpaint --headless --input in.png --output out.png --recipe chain.json --report json
vpaint --headless --input in.png --output out.png --workflow my-workchain --report json
vpaint --mcp                             # headless MCP server over stdio (18 tools + prompts; Windows: vpaint-mcp.exe)
vpaint --mcp-live                        # live GUI MCP server over stdio (10 tools; Windows: vpaint-mcp-live.exe)
```

`--headless` runs the same classical `EffectSpec` effects (GPU via a window-less Vulkan engine, or CPU) and installed AI sidecar effects as the editor, in order, optionally inside a soft mask, logs a concise summary with total elapsed time to stderr, and writes the result atomically. Saved Workchains from **MCP → Workchains…** can be passed directly via `--workflow <id|name>` or `--recipe <file.json>`. Recipe schema, classical & AI effects, mask semantics, devices and exit codes: [`docs/HEADLESS.md`](docs/HEADLESS.md).

Two separate MCP JSON-RPC 2.0 servers let you load only what you need ([`docs/MCP.md`](docs/MCP.md)):

- **Headless MCP (`vpaint --mcp` / `vpaint-mcp` / Windows `vpaint-mcp.exe`):** 18 tools — labeled contact-sheet sweeps (`sweep_effect`), on-demand effect galleries (`preview_gallery` covering all 112 classical presets across 12 categories on the session image or a built-in synthetic reference), blank canvas creation (`session_create`), batch drawing (`draw`), soft masks (`set_mask` incl. `polygon`, `magic_wand`, `from_alpha`), cutouts & selection editing (`selection_edit`), geometry/compositing (`transform`, `composite`), color/histogram inspection (`sample_colors`), coordinate grids (`grid_overlay`), saved Workchains (`list_workflows`), folder batch processing (`batch_apply`), plus MCP `prompts/list` & `prompts/get`.
- **Live GUI MCP (`vpaint --mcp-live` / `vpaint-mcp-live` / Windows `vpaint-mcp-live.exe`):** 10 focused tools (`live_status`, `live_screenshot` incl. `crop: "ai_zone"`, `live_layers`, `live_draw`, `live_apply_effect`, `live_sweep_preview`, `live_selection`, `live_selection_edit`, `live_undo_redo`, `live_export`) that connect to an open editor window when **MCP → Start Live MCP Bridge** is enabled — over an owner-only `0600` Unix socket on Linux, or authenticated `127.0.0.1` loopback TCP (with a per-session random token in `%LOCALAPPDATA%\vpaint\mcp-live.json`) on Windows.

`vpaint --help` lists all options (use `--` before filenames starting with `-`).

## Features

- **Paint/retouch:** 36 tools including Brush (with **Symmetry painting**: Vertical, Horizontal, Both, Radial), Eraser (**Brush** & **Magic Eraser** flood erase), Pencil, Fill (`Contiguous` & `Sample all layers`), Gradient (live drag preview, transparency mode, 15° Shift snap), Clone Stamp (`Aligned` & `Sample all layers`), Recolor, Healing (Manual & **Spot Healing**), Liquify, Smudge, Blur/Sharpen, Dodge/Burn (tonal range & exposure), **Sponge** (Saturate / Desaturate), Eyedropper (1×1/3×3/5×5, right-click secondary), shapes (Line with **Arrowheads**, Curve, Rectangle, Rounded Rect, Ellipse, **Polygon / Star**, Freeform, `Filled + Outline`, Shift constraints), interactive Crop frame (aspect ratios & handles), marquee Zoom, Spacebar-hold Pan, Move, Text, Paths and **AI Zone**, with persistent tool settings.
- **Selections/masks & AI Work Zone:** rectangle, ellipse, Freehand & **Polygonal Lasso**, Magic Wand, transform, feather, combine modes, selection masks, layer masks, mask editing, and a dedicated **AI Work Zone** selector (Rect / Ellipse / Lasso with Replace / Add / Subtract, theme-colored outline + dashed interior hatching and a clickable `×` close button) that stays independent of your normal selection and hard-sandboxes Live MCP edits (plus optional **Lock AI to Active Layer**).
- **Layers/compositing:** groups, visibility/opacity, 21 blend modes, adjustment layers, free transform, resize/rotate/flip/crop/canvas operations.
- **Effects:** 112 classical effects across Color, Tone, Blur, Photo, Stylize, Glitch, Dither, Line Art, Distort and Render categories (including Unsharp Mask, High-Pass, Clarity, Dehaze, Inner Shadow, Inner Glow, Tilt-Shift, Lens Blur, Channel Mixer, Film Grain, Halation, Polar Coordinates and Displacement Map), with a persistent **Favorites** category (click the heart next to any effect to favorite/unfavorite without closing the menu), live previews, parameters, presets and selection masking.
- **AI Effects (Effects → AI Effects):**
  - GPU shader **AI Upscale**, **AI Denoise** and **AI Sharpen** (local wgpu effects).
  - **Object Eraser** (MI-GAN GPU/CPU or LaMa), **Remove Background** (U²-Net GPU/CPU, ISNet-anime, BiRefNet Lite), **AI Colorize** (DDColor, Zhang 2016, DeOldify; GPU/CPU) and **Reference Colorize** (DACoN v1.1, reference-based anime paint-bucket colorization).
  - Eight additional one-click sidecar effects using the unified `ai-sidecar`: **Real-ESRGAN** (4× v3-dn50 / 2× x2plus / 4× Anime 6B), **MobileSAM Smart Select**, **LaMa Inpainting**, **AI Line-Art Extraction**, **Depth-Anything V2 Depth & Bokeh**, **NAFNet Neural Deblur**, **GFPGAN v1.4 Face Restore** and **RIFE v4.9 Frame Interpolation**.
  - Install everything through **Effects → AI Effects → Model Installer…** (or directly from an effect dialog). Every model displays its disk size and RAM/VRAM requirements, runtime updates are surfaced cleanly, and downloads/updates show a thin theme-colored progress bar next to **Help** in the top menu bar. Packs show license, size, SHA-256 and source.
  - Models, unified sidecars and ncnn GPU runtimes are published as GitHub release assets; nothing is stored in git. Downloads are SHA-256-verified. On Windows the CPU sidecar ships in the portable zip and optional DirectML/ncnn builds are produced by the release workflow. A missing runtime/model is a clear error, never a fake result.

- **MCP & Workchains (MCP menu):** build, edit, reorder (drag & drop + ↑/↓), and save reusable multi-step classical/AI **Workchains** (`MCP → Workchains…`) with a categorized, searchable filter picker and inline parameter controls for all 112 classical and 11 AI effects. Saved Workchains can be tested live on the active layer and appear immediately in `vpaint --mcp` (`prompts/list`, `list_workflows`, `batch_apply`). Toggle **MCP → Start Live MCP Bridge** to let `vpaint --mcp-live` collaborate directly in your open window.
- **Animation timeline:** multi-frame editing with **+ Add**, **Duplicate**, delete, FPS/delay, loop and onion skin; show it via **View → Show timeline** or **Window → Timeline**. **AI Frame Interpolation (RIFE)** needs at least two frames and can insert intermediate frames or double the frame rate. Animated GIF/WebP editing uses the existing timeline/export path.
- **Audio visualizer:** reacts to system audio — PulseAudio/PipeWire (`parec`) on Linux, native **WASAPI loopback** on Windows (no extra software needed).
- **Workflow:** multi-document tabs with separate histories, labels/undo history, clipboard semantics, batch folder processing, animation timeline/GIF export, ORA/PSD import, PNG/JPEG/WebP/AVIF/JXL/DDS/TIFF/TGA/QOI/PDN3 images (AVIF uses `libdav1d`/`avifenc` on Linux and pure-Rust `avif-decode` + `ravif` on Windows), PDF print/export, `.vpaint` projects, color management and print/scan/thumbnailer integration (Linux: CUPS/`lp`, `scanimage`; Windows: system print dialog, WIA scanner dialog, built-in screenshots).
- **Interface:** Sakura/Dark/Light themes, custom UI/font settings, optional vector zoom for images, docked/floating/radial window designs, plugin ABI (`.so` / `.dll`), portable mode and single-instance support.

## Build, test and docs

```bash
cargo test -p vpaint-app
cargo test --workspace
cargo test --manifest-path tests/qa/Cargo.toml
scripts/headless-gpu-check.sh   # optional, needs a Vulkan driver

# Windows cross-check from Linux (requires nasm for rav1d)
rustup target add x86_64-pc-windows-gnu
cargo check -p vpaint-app --target x86_64-pc-windows-gnu
```

Project layout: `vpaint-core` (document/tools/effects), `vpaint-gpu` (wgpu/Vulkan compositor and shaders), `vpaint-io` (formats/projects), `vpaint-color` (ICC/color), `vpaint-plugin` (plugin ABI), `vpaint-headless` (window-less `--headless` effect chains & shared Workchains), `vpaint-mcp` (headless `--mcp` & live `--mcp-live` stdio servers), `vpaint-app` (egui editor). See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

Docs: [Formats](docs/FORMATS.md) · [Effects](docs/EFFECTS.md) · [Blend modes](docs/BLEND-MODES.md) · [Hotkeys](docs/HOTKEYS.md) · [Packaging](docs/PACKAGING.md) · [Plugins](docs/PLUGINS.md) · [Color management](docs/COLOR-MANAGEMENT.md) · [Audio visualizer](docs/AUDIO-VISUALIZER.md) · [Headless CLI](docs/HEADLESS.md) · [MCP Server](docs/MCP.md). Packaging helpers: AppImage, Flatpak, Arch and release tarball in [`scripts/`](scripts/); Windows installer/updater in [`install.ps1`](install.ps1) / [`update.ps1`](update.ps1); Windows sidecar build in [`packaging/ai/`](packaging/ai/).

## Notes and limitations

- **Linux: Vulkan is required**; without a usable adapter vpaint reports the problem instead of switching display backends. **Windows** uses Vulkan or DirectX 12, whichever is available.
- **AI neural tools are sidecar-based:** Object Eraser/Remove Background run in a separate local process (downloaded via **Model Installer…**, bundled on Windows); External AI Colorize is an external command. AI Upscale/Denoise/Sharpen are local shader tools. Models are only downloaded when you click install, and every download is SHA-256-verified; no `ort`/Burn runtime is linked into the editor.
- **Reference Colorize (DACoN)** has a Linux x86_64 runtime pack and requires `python3` on the host; there is no Windows runtime pack yet. The runtime uses a persistent CPU daemon (model/DINO warm between applies) and can take tens of seconds to minutes depending on image size. DACoN is region/reference based: hair hatching/shading and solid-black eyes are not recognized as color regions, and the reference should match pose/style; these limits are shown in the dialog.
- **Windows release binaries:** the Windows portable zip and `vpaint-ai-gpu-runtime-windows-x86_64.exe` are built and published by the GitHub Actions release workflow on tagged releases when their platform build succeeds. Check the release assets for the available platform; a failed Windows CI job does not affect the Linux release.
- ORA import is read-only; PSD import is a basic composite reader; PDN export bakes masks/adjustments/blend modes to a Normal composite.
- Batch processing is synchronous with one effect per run; animation frames are session-only (animated WebP needs external `img2webp`).
- Vector zoom is a display approximation (cached bicubic or edge-directed upscale); it never changes document pixels or UI scale.
- G'MIC is an optional external program, not linked or bundled.

## License

Vulkan Paint is free software under the **GNU General Public License v2.0 or later**; see [`LICENSE`](LICENSE). Sakura illustration assets originate from the author's ASCII Wake project under the same terms; see [`assets/LICENSES.txt`](assets/LICENSES.txt). Third-party dependencies and fonts are listed in [`THIRD-PARTY.md`](THIRD-PARTY.md).

Built with [Rust](https://www.rust-lang.org/), [egui/eframe](https://github.com/emilk/egui) and [wgpu](https://wgpu.rs/). Bundled fonts: Lato, DejaVu Sans and Shippori Mincho.
