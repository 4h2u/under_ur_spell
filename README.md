<p align="center">
  <img src="assets/vpaint-hero-v2.png" width="640" alt="4nd3r_4r_sp3ll hero artwork">
</p>

<h1 align="center">4nd3r_4r_sp3ll</h1>

<p align="center">
  <strong>Native, GPU-accelerated image editor for Linux and Windows — written from scratch in Rust + Vulkan.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: AGPL-3.0-or-later" src="https://img.shields.io/badge/license-AGPL--3.0--or--later-2f7d6d"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.98.1-orange">
  <img alt="Backend" src="https://img.shields.io/badge/backend-wgpu%20%2F%20Vulkan%20%7C%20DX12-6d4aff">
  <img alt="Platform" src="https://img.shields.io/badge/platform-Linux%20%7C%20Windows-2b3440">
</p>

4nd3r_4r_sp3ll (`vspell` / `vpaint`) is a fast, Paint.NET-inspired raster editor with an egui interface and a wgpu/Vulkan compositor. No Paint.NET code is included — it is built from scratch in Rust for snappy everyday editing, layered compositing, local AI tools, and scriptable automation.

![4nd3r_4r_sp3ll editor](assets/vpaint-screenshot.jpg)

> **Latest release:** [v0.9.0](https://github.com/4h2u/under_ur_spell/releases/tag/v0.9.0) — prebuilt Linux tarballs and Windows portable zips (when available) live on [GitHub Releases](https://github.com/4h2u/under_ur_spell/releases); AI models and runtimes are centralized in the [`models` release](https://github.com/4h2u/under_ur_spell/releases/tag/models). Changelog: [`CHANGELOG.md`](CHANGELOG.md).

---

## What's inside

- **37 Paint, Select, Shape & Retouch tools** — Brush Engine v2 (tip shapes, textures, scatter, wet edges, dynamics), stroke stabilizer, Symmetry, drawing assistants, Magic Eraser, Spot Healing, Liquify, Sponge, Polygonal Lasso, interactive Crop, Path / Text on path, shapes with arrowheads, **Smart Select** (`Alt+S`), and **AI Work Zone**. → [`docs/TOOLS.md`](docs/TOOLS.md) · [`docs/SELECTION-TOOLS.md`](docs/SELECTION-TOOLS.md)
- **138 Classical Effects + Favorites & Glitch Chains** — Color, Tone, Blur, Photo, Stylize, Glitch, Dither, Line Art, Distort & Render with live previews, selection masking, GPU-accelerated photo effects, a persistent **Favorites** category, and built-in **Glitch Chains**. → [`docs/EFFECTS.md`](docs/EFFECTS.md)
- **Local AI Effects (on demand)** — GPU shader tools (AI Upscale, Denoise, Sharpen) plus one-click sidecars for Object Eraser, Background Removal, Colorize, Real-ESRGAN, **SAM 2.1 Small (HQ) / MobileSAM Smart Select**, Select Subject matting, Depth/Bokeh, Deblur, Face Restore & RIFE frame interpolation via **Effects → AI Effects → Model Installer…**. → [`docs/SELECTION-TOOLS.md`](docs/SELECTION-TOOLS.md) · [`docs/SCRIBBLE-AND-AI-COLORIZE.md`](docs/SCRIBBLE-AND-AI-COLORIZE.md)
- **Layers, Vector & Transform** — Layer groups, **32 blend modes**, layer styles (stroke, shadow, glow, overlay), alpha-lock, editable vector layers with SVG export, adjustment layers, perspective/warp/cage transforms, live transform preview, masks, and reference-image dockers. → [`docs/BLEND-MODES.md`](docs/BLEND-MODES.md) · [`docs/LAYER-GROUPS.md`](docs/LAYER-GROUPS.md)
- **Animation Timeline** — Multi-frame timeline with tinted GPU onion skin (wrap), frame tweening, multi-select batch edits, tags, easing, cel support, per-frame undo/redo, sprite-sheet import/export, APNG, GIF and PNG-sequence export. → [`docs/TABS.md`](docs/TABS.md)
- **Headless CLI, Workchains & MCP** — Apply effect chains from the terminal (`--headless`), build reusable **Workchains** with live preview in **Effects → Workchains** (Favorites-style list, `Make new Workchain…`, stack/reorder/edit effects) or **MCP → Workchains…**, or connect AI agents over stdio via `vspell --mcp` / `vpaint --mcp` (headless) and `vspell --mcp-live` / `vpaint --mcp-live` (live editor). → [`docs/HEADLESS.md`](docs/HEADLESS.md) · [`docs/MCP.md`](docs/MCP.md)
- **Flexible UI & Extras** — Sakura / Dark / Light / **Eternal Black** themes, Docked / Floating / Radial window layouts, fullscreen Reference viewer, clean View dockers and real file pickers, **Macro Studio** with folders, grouped Macros menu, effect picker/parameter editor and custom hotkeys, pop-up color palette, view rotation/mirror/wrap-around, gamut/HDR tools, audio-reactive visualizer, ICC color management, and `.so`/`.dll` plugins. → [`docs/PLUGINS.md`](docs/PLUGINS.md) · [`docs/COLOR-MANAGEMENT.md`](docs/COLOR-MANAGEMENT.md)

---

## Install & run

### Windows

Download `4nd3r_4r_sp3ll-<version>-x86_64-windows.zip` from [GitHub Releases](https://github.com/4h2u/under_ur_spell/releases), extract it anywhere, and launch `totally not a virus just a spell.exe`. No installer or admin rights needed (`vpaint-mcp.exe`, `vpaint-mcp-live.exe`, `vpaint-ai-sidecar.exe`, and sample plugins are included).

To build and install user-local from source (requires Rust `1.98.1`, MSVC Build Tools, and `winget install NASM.NASM`):

```powershell
git clone https://github.com/4h2u/under_ur_spell.git
cd under_ur_spell
.\install.ps1 -Run
```

Settings live in `%APPDATA%\vpaint`, AI models in `%LOCALAPPDATA%\vpaint`. Update anytime with `.\update.ps1` (or the in-app **Update** banner).

### Linux

Download the release tarball from [GitHub Releases](https://github.com/4h2u/under_ur_spell/releases) and run `bin/4nd3r_4r_sp3ll` (aliases: `vspell`, `vpaint`), or install user-local into `~/.local` from source (no `sudo` required):

```bash
git clone https://github.com/4h2u/under_ur_spell.git
cd under_ur_spell
./install.sh --run
```

On Debian/Ubuntu, install the build prerequisites first:

```bash
sudo apt install build-essential pkg-config libfontconfig1-dev libdav1d-dev libvulkan1 mesa-vulkan-drivers
```

Update anytime with `./update.sh` (settings stay untouched in `~/.config/vpaint`). Full packaging options (AppImage, Flatpak, Arch, sidecars): [`docs/PACKAGING.md`](docs/PACKAGING.md).

---

## Quick controls

| Input | Action |
|---|---|
| **B / E / P / F / G / K** | Brush / Eraser / Pencil / Fill / Gradient / Eyedropper |
| **L / R / S / O / T / M / C** | Clone Stamp / Recolor / Select group / Shape group / Text / Move group / Crop |
| **Ctrl+Z / Ctrl+Shift+Z** | Undo / Redo |
| **Ctrl+S / Ctrl+O / Ctrl+N** | Save / Open / New |
| **Ctrl+C / Ctrl+X / Ctrl+V** | Copy / Cut / Paste |
| **Alt+S** | Smart Select (AI Prompt or Refine Brush) |
| **Ctrl+wheel**, middle-drag / **Space+drag** | Zoom at cursor, pan |
| **F5–F9** | Toggle Tools / History / Layers / Colors / Settings |
| **Esc** | Cancel active paths, selections, crops, dialogs, or strokes |

Full shortcut list: [`docs/HOTKEYS.md`](docs/HOTKEYS.md).

---

## Command line & MCP

`4nd3r_4r_sp3ll` (aliases: `vspell`, `vpaint`) starts the editor:

```bash
4nd3r_4r_sp3ll [PATH …]                  # open files in the editor
4nd3r_4r_sp3ll --headless --input in.png --output out.png --workflow my-workchain
4nd3r_4r_sp3ll --mcp                     # headless MCP server (stdio)
4nd3r_4r_sp3ll --mcp-live                # live GUI MCP server (stdio)
```

Run `4nd3r_4r_sp3ll --help` (or `vspell --help` / `vpaint --help`) for all flags, or see [`docs/HEADLESS.md`](docs/HEADLESS.md) and [`docs/MCP.md`](docs/MCP.md).

---

## Build & test

```bash
cargo test --workspace
cargo test --manifest-path tests/qa/Cargo.toml

# Optional Windows cross-check from Linux (requires nasm)
cargo check -p vpaint-app --target x86_64-pc-windows-gnu
```

Architecture overview: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md). All docs: [Tools](docs/TOOLS.md) · [Selection tools](docs/SELECTION-TOOLS.md) · [Effects](docs/EFFECTS.md) · [Formats](docs/FORMATS.md) · [Blend modes](docs/BLEND-MODES.md) · [Hotkeys](docs/HOTKEYS.md) · [Headless CLI](docs/HEADLESS.md) · [MCP Server](docs/MCP.md) · [Packaging](docs/PACKAGING.md) · [Plugins](docs/PLUGINS.md) · [Color management](docs/COLOR-MANAGEMENT.md) · [Audio visualizer](docs/AUDIO-VISUALIZER.md).

---

## Notes

- **GPU backend:** Linux requires a working Vulkan driver; Windows uses Vulkan or DirectX 12 automatically.
- **AI models:** Nothing is stored in git or downloaded behind your back — models are fetched only when you install them via **Model Installer…** and verified with SHA-256. Reference Colorize (DACoN) currently ships a Linux x86_64 runtime pack (`python3`).
- **Formats & external tools:** ORA/PSD import is read-only; animated WebP export uses `img2webp` if installed; G'MIC is an optional external integration. See [`docs/FORMATS.md`](docs/FORMATS.md).

## License

Free software under the **GNU Affero General Public License v3.0 or later** ([`LICENSE`](LICENSE)). Built with [Rust](https://www.rust-lang.org/), [egui/eframe](https://github.com/emilk/egui), and [wgpu](https://wgpu.rs/). See [`THIRD-PARTY.md`](THIRD-PARTY.md) and [`assets/LICENSES.txt`](assets/LICENSES.txt).
