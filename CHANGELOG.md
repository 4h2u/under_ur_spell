# Changelog

## 0.9.0 — 2027-01-02

### Added

- **Smart Select (`Alt+S`)**: prompt-based object selection with SAM 2.1 Small
  (HQ) or MobileSAM, Magic Wand fallback, box prompts, include/exclude points,
  candidate cycling, live mask preview, one-undo commit and cancel/restore.
- **Object Scope**: `Auto` / `Detail` / `Whole` mask selection for SAM models.
- **Refine Mask Brush** shared across selection tools, plus Select Subject,
  Cutout → Layer, Layer Mask, Copy Subject and Remove BG actions.
- **Guided-Filter Edge Snap** and **Alpha Clipping** for Smart Select masks.
- **8 new effects** (total **138**): Rutt-Etra Scanlines, Sonification (Audio
  DSP), Delaunay Low-Poly, Flow-Field Line Art, Primitive Shape Reconstruct,
  Keyed Pixel Encrypt, C64 Attribute-Cell Dither and Raw Stride / Format Bend.
- **Glitch Parameter Sweep** animation and built-in **Glitch Chains**.
- **Workchains UI**: Favorites-style **Effects → Workchains** list with
  folders/subcategories, quick-run, and a builder with stacked, reorderable,
  duplicable steps, per-effect settings, live preview, save/delete and
  one-undo apply.
- **Macro Studio**: folders, `+ New`/Deselect, duplicate, move, grouped Macros
  menu, top-level **Macros** menu with **REC** indicator, effect
  picker/parameter editor, `+ Add Current History` for Macros and Workchains,
  and hardened hotkey conflict handling.
- **Eternal Black** theme, synced Floating/Radial window styles and borderless
  panel handling.
- **SAM 2.1 Small model packs** and sidecar runtime updates in the central
  `models` release, including int32 prompt-label support.
- **Live MCP `live_paste_image`** with fit modes, blend/opacity, AI-work-zone
  clipping and optional human-selection intersection.

### Changed / Performance

- Performance waves for previews, CPU effect processing, GPU bind-group
  caching, shader tiling, batching and VRAM effect chains.
- Selection combine-mode causal chains now stay correct across all selection
  tools.
- AI model download progress is deduplicated into one top-bar indicator.
- Floating/Radial window styling is synced with Eternal Black, Smart Select,
  live color previews and hotkeys.
- `.vpaint` format fixes, per-tab animation isolation, Save All/Quit/CloseTab
  behavior, and Save/Load transient handling.
- Layer logic fixes across Free Transform, Move, Alpha Lock, hidden layers,
  masks and lifecycle transitions.

### Fixed / Security

- Hardened file-open/parser/plugin/IPC paths and Linux/Windows updaters.
- Security fixes across parallel UB, pickle RCE, AppImage `LD_LIBRARY_PATH`,
  tar-slip, ONNX/LCMS2/WASAPI FFI, G'MIC, MCP overwrite, GPU limits and CI.
- Fixed release workflow publishing by verifying the tag against Cargo.toml in
  both Linux and Windows jobs.
- Workchain Delete button styling and Glitch preset/macro playback repaint lag.
- Chroma Bleed 4:2:2 pair subsampling now quantizes into horizontal chroma
  blocks of width `max(radius, 2)`.
- Smart Select installs accept the license and respect bundled sidecars;
  warning banners avoid overlap, and tool hover badges show `Alt+S`.
- Windows pure-Rust AVIF build now validates dimensions through `avif-parse`
  (the Windows release job also fails immediately on Cargo errors).

## 0.8.0 — 2027-01-01

### Added

- 17 new Glitch, Distort and Dither effects:
  - Glitch Art: Databend, Jpeg Crush, Datamosh, Slit Scan, CRT Phosphor, Interlace Tear, NTSC Phase
  - Distort: Domain Warp, Shatter Glass, Pixel Melt, Droste, Rolling Shutter
  - Dither: Riemersma, Clustered Dot, Line Mod, Glitch Dither, Error Diffuse
- Symmetric side audio visualizers mirrored from the vertical screen centre
- Chroma Bleed controls for 4:2:2 pair subsampling and larger GPU radii

### Fixed

- Effects Favorites popout click/menu handling
- Effect dialog mini-preview now matches the live canvas
- Correctness, memory-safety and performance fixes across Glitch Art, Distort, Dither and Cyberpsychosis
- Chroma Bleed GPU radius cap and UI checkbox

### Notes

- Effect count is now 130.
- All effects are available through the editor, headless recipes, Workchains and MCP where applicable.

## 0.7.0 — 2027-01-01

- Added Cyberpsychosis glitch effect with selectable origins, spread modes and hue controls
- Added diagonal symmetry modes
- Fixed live-preview causal chains across effects, layers, timeline and undo/redo
- Brush-engine performance and stroke-quality fixes

## 0.6.1 — 2026-12-31

- New heart application icon for Linux and Windows
- Split Wet/Burnt edges, watercolour meniscus, 16-bit airbrush accumulation and brush texture/dynamics fixes
- Batched multi-core brush rendering and new tool/effect hotkeys

## 0.6.0 — 2026-12-31

- Rebranded to 4nd3r_4r_sp3ll with new icon
- Windows portable executable named `totally not a virus just a spell.exe`
- Linux launcher adds `4nd3r_4r_sp3ll` alongside `vspell` and `vpaint` aliases

Older changes are listed on the [GitHub releases](https://github.com/4h2u/under_ur_spell/releases).
