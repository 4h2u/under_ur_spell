# Changelog

## Unreleased — post-v0.8.0

### Added

- **Smart Select (`Alt+S`)**: prompt-based object selection with SAM 2.1 Small
  (HQ) or MobileSAM, Magic Wand fallback, box prompts, include/exclude points,
  candidate cycling, live mask preview, one-undo commit and cancel/restore.
- **Object Scope**: `Auto` / `Detail` / `Whole` mask selection for SAM models.
- **Refine Mask Brush** shared across selection tools, plus Select Subject,
  Cutout → Layer, Layer Mask, Copy Subject and Remove BG actions.
- **Guided-Filter Edge Snap** and **Alpha Clipping** for Smart Select masks.
- **8 new effects** (total 138): Rutt-Etra Scanlines, Sonification (Audio DSP),
  Delaunay Low-Poly, Flow-Field Line Art, Primitive Shape Reconstruct, Keyed
  Pixel Encrypt, C64 Attribute-Cell Dither and Raw Stride / Format Bend.
- **Glitch Parameter Sweep** animation and built-in **Glitch Chains**.
- **Workchains UI**: Favorites-style **Effects → Workchains** list, quick-run,
  and a builder with stacked/reorderable/duplicable steps, per-effect settings,
  live preview, save/delete and one-undo apply.
- **SAM 2.1 Small model packs** and sidecar runtime **0.8.0** in the central
  `models` release, including int32 prompt-label support.

### Fixed / Changed

- Selection combine-mode causal chains across all selection tools.
- AI model download progress is deduplicated into one top-bar indicator.
- Performance waves for previews, CPU effect processing, GPU bind groups,
  shader tiling, batching and VRAM effect chains.
- Session/headless Workchain usage and tool/effect counters updated throughout
  the documentation.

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
