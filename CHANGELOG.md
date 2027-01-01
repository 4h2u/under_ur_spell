# Changelog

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
