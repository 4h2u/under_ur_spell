# Headless effect chains (`vpaint --headless`)

`vpaint --headless` applies a chain of 4nd3r_4r_sp3ll effects to one image from
the command line — no window, no display server (`DISPLAY`/`WAYLAND_DISPLAY`
may be unset), no running editor, no single-instance socket. It uses the
**same effect implementations as the editor** (`vpaint_core::EffectSpec`,
`vpaint_core::apply_effect`, `vpaint_gpu::GpuEngine::apply_effect`,
`vpaint_core::apply_masked`); there is no separate CLI copy of any effect.

```text
vpaint --headless --input <image> --output <image>
       (--recipe <file.json> | --workflow <id-or-name> | --effect <json> [--effect <json> ...])
       [--mask <mask.png>]
       [--device auto|gpu|cpu]
       [--ai-timeout <secs>]
       [--overwrite]
       [--report text|json]
```

`vpaint --headless --help` prints the same summary.

## Examples

```bash
# One effect. Unit effects are JSON *strings*, so the quotes must reach vpaint:
vpaint --headless --input in.png --output out.png --effect '"invert"'

# Re-run a saved Workchain by id or name:
vpaint --headless --input in.png --output out.png --workflow my-workchain

# Several effects, applied left to right:
vpaint --headless --input photo.jpg --output photo-soft.webp \
  --effect '{"brightness_contrast":{"brightness":0.05,"contrast":0.1}}' \
  --effect '{"gaussian_blur":{"radius":2.0}}' \
  --effect '"sepia"'

# Mix classical effects and installed AI sidecar effects:
vpaint --headless --input photo.png --output restored.png \
  --effect '{"ai":{"effect":"deblur"}}' \
  --effect '{"ai":{"effect":"upscale","model":"realesrgan-x4v3","params":{"scale":4}}}' \
  --effect '{"brightness_contrast":{"brightness":0.02,"contrast":0.05}}' \
  --ai-timeout 600

# A recipe file, only inside a soft mask, forced onto the GPU, JSON report:
vpaint --headless --input in.png --output out.png --recipe chain.json \
  --mask mask.png --device gpu --report json > report.json

# Replace the input file in place (explicit opt-in):
vpaint --headless --input in.png --output in.png --effect '"grayscale"' --overwrite
```

`--flag=value` works too: `--effect='"invert"'`.

### Shell quoting

- **bash/zsh/sh:** wrap the JSON in single quotes: `--effect '{"gaussian_blur":{"radius":2.0}}'`,
  `--effect '"invert"'`. Without the inner double quotes `invert` is not valid
  JSON and vpaint exits with code 2 and a hint.
- **fish:** same as bash.
- **PowerShell:** `--effect '"invert"'` and `--effect '{"gaussian_blur":{"radius":2.0}}'`
  work in current PowerShell 7 releases; Windows PowerShell 5.1 strips embedded
  double quotes from native-command arguments — use `--recipe` there.
- **cmd.exe:** escape inner quotes: `--effect "{\"gaussian_blur\":{\"radius\":2.0}}"`.
- For anything non-trivial a `--recipe` file avoids quoting entirely.

## Options

| Option | Meaning |
|---|---|
| `--input <image>` | Required. Loaded with `vpaint_io::load_image` (the import formats of `vpaint-io`: PNG, JPEG, WebP, BMP, TGA, TIFF, QOI, DDS, AVIF, JXL via `djxl`). Must be a single-layer image; `.vpaint` projects and multi-layer files (e.g. Paint.NET `.pdn`, which `load_image` loads with all layers) are rejected. |
| `--output <image>` | Required. Format from the extension, written with `vpaint_io::save_image` (PNG, JPEG, WebP, BMP, TGA, TIFF, QOI, DDS, AVIF via `avifenc`, JXL via `cjxl`). An existing file other than the input is replaced. |
| `--recipe <file>` | JSON recipe (below). Mutually exclusive with `--workflow` and `--effect`. |
| `--workflow <id-or-name>` | Run a saved Workchain from the shared workflows directory (below). |
| `--effect <json>` | One `EffectSpec` or AI step (`{"ai": {...}}`) in JSON. Repeatable; order is argument order. |
| `--mask <image>` | Optional soft selection mask (below). |
| `--device auto\|gpu\|cpu` | Compute device, default `auto` (below). Passed through to AI sidecars as `--device`. |
| `--ai-timeout <secs>` | Per-step timeout in seconds for AI sidecar processes (default `300`). On timeout, the child process is killed, all temp files are cleaned up, and no partial output is written. |
| `--overwrite` | Allow `--output` to be the same file as `--input`. |
| `--report text\|json` | `text`: detailed report with per-step timings and total elapsed time on **stderr**. `json`: strictly valid JSON report on **stdout**, plus the concise success summary with total elapsed time on **stderr**. Without `--report`, a concise success summary with total elapsed time is printed to **stderr**. |
| `-h`, `--help` | Headless help. |

`--headless` cannot be combined with `--thumbnail`, with GUI paths
(`vpaint --headless picture.png` is an error — use `--input`) or with the GUI
options `--portable`, `--no-detach`, `--session-socket`, `--session-id`, or
`--clip-id`. Every option may be given once, except `--effect`.

## Workchains

**Workchains** are reusable ordered effect chains shared by the editor, live
MCP and headless runs. In the editor they are available from
**Effects → Workchains** (a Favorites-style list with folders/subcategories, a quick-run button and a bottom
**Make new Workchain…** entry, quick-run button, and a builder with stacked,
reorderable, duplicable steps, per-effect settings and live preview) as well as
**MCP → Workchains…**. The same saved files are used by
`vpaint --headless --workflow <id-or-name>` and the MCP
`list_workflows` / `batch_apply` tools.

The workflow directory is, in order:

1. `$VPAINT_WORKFLOWS_DIR`
2. `$XDG_CONFIG_HOME/vpaint/workflows`
3. On Windows, `%APPDATA%\vpaint\workflows`
4. `$HOME/.config/vpaint/workflows`
5. `%USERPROFILE%\.config\vpaint\workflows` on Windows

Each Workchain is an atomically saved JSON file named `<id>.json`:

```json
{
  "version": 1,
  "id": "my-workchain",
  "name": "My Workchain",
  "description": "Optional short description",
  "effects": [
    "invert",
    {"gaussian_blur": {"radius": 2.0}}
  ]
}
```

IDs contain only `[a-z0-9_-]`; the `effects` array is the same ordered
`EffectSpec` / AI-step JSON used by `--effect` and recipes. A Workchain must
contain at least one step. The editor's **Live Preview** is non-destructive
(no history entries while editing); **Run on Active Layer** commits one undo
step. Workchains containing AI steps can be previewed/run through the
headless/MCP path; the synchronous editor dialog disables AI steps with an
explanation.

## Recipe schema

```json
{
  "version": 1,
  "effects": [
    "invert",
    {"gaussian_blur": {"radius": 2.0}},
    {"brightness_contrast": {"brightness": 0.05, "contrast": 0.1}}
  ]
}
```

- `version` must be the number `1`; anything else is rejected
  ("unsupported recipe version").
- `effects` is a non-empty array. Each entry is **exactly** the serde
  representation of `vpaint_core::EffectSpec` — the same JSON that
  `--effect` takes.
- Unknown top-level keys are rejected (`deny_unknown_fields`).
- Unknown *parameter* keys inside an effect (e.g. a typo `"radios"`) are
  rejected too, with the list of expected keys. Missing parameters and wrong
  types are rejected by serde. All of these exit with code 2 and name the
  effect's index.

### Effect names and parameters

`EffectSpec` is serialized with `#[serde(rename_all = "snake_case")]`:

- unit variants are strings: `EffectSpec::Invert` → `"invert"`;
- struct variants are a one-key object: `EffectSpec::GaussianBlur { radius }`
  → `{"gaussian_blur": {"radius": 2.0}}`;
- colour fields (`Rgba8`) are `{"r":0,"g":0,"b":0,"a":255}`; enums inside
  parameters use their own serde names.

The source of truth is `enum EffectSpec` in
[`crates/vpaint-core/src/effects.rs`](../crates/vpaint-core/src/effects.rs)
(variant doc comments describe each parameter and its range). The table at the
end of this document lists every effect with its JSON shape; a unit test keeps
it in sync with `EffectSpec::ALL`.

Every parameter is passed through `EffectSpec::sanitized()` before execution,
the same clamping the editor applies (e.g. brightness/contrast to `[-1, 1]`,
blur radius to `[0, 64]`). JSON has no `NaN`/`Infinity` literals, so those are
syntax errors; a finite number beyond the `f32` range (e.g. `1e39`) becomes
±infinity in the `f32` field (serde's conversion) and is then clamped by
`sanitized()` exactly as in the editor.

## Chain semantics

For each effect, in order:

1. `spec.sanitized()`;
2. compute the effect on the current image — GPU engine
   (`GpuEngine::apply_effect`) unless the spec `runs_on_cpu_only()` or no
   engine is in use, otherwise the CPU reference `vpaint_core::apply_effect`;
3. with `--mask`: `apply_masked(&current, &effected, Some(&mask))`, without:
   the effected image replaces the current one;
4. continue with the result. No intermediate files are written.

This is the editor's "apply effect to active layer with the current selection"
flow, repeated once per step. The input file is never modified (unless it is
also the output and `--overwrite` is given, and then only by the final atomic
rename). Alpha is preserved by every effect that preserves it in the editor.

## Masks

`--mask <image>` loads a single-layer image of **exactly the input's size**
(otherwise exit 1 before anything is written) and turns it into a soft
selection with `Selection::from_mask`:

- if **any** mask pixel has alpha < 255, the **alpha channel** is the coverage
  (RGB is ignored);
- otherwise (fully opaque mask) the coverage is the **Rec.601 luma** of RGB
  (`(299 R + 587 G + 114 B) / 1000`) — white = fully affected, black =
  untouched, grey = partial.

Coverage 0 keeps the original pixel, 255 takes the effected pixel, values in
between blend linearly per channel (straight alpha) — `apply_masked`, as in
the editor. The mask applies to **every step**, so neighbourhood effects
(blur, …) in later steps see the already-masked result of earlier steps,
exactly as applying the effects one after another inside a selection in the
editor.

## Devices

| `--device` | Behaviour |
|---|---|
| `auto` (default) | Creates a window-less wgpu engine (`vpaint_gpu::new_headless_engine`; Vulkan on Linux, Vulkan or DX12 on Windows). If that fails, prints a warning to stderr and uses the CPU. If every effect is CPU-only, no engine is created. A GPU error in an individual step falls back to the CPU reference for that step (like the editor) and is reported (`backend: "cpu-fallback"`, `gpu_error`). |
| `gpu` | Engine creation must succeed, otherwise **exit 3**. CPU-only effects still run on the CPU reference (as in the editor). A GPU error in a step is a hard failure (exit 1); there is no silent CPU fallback. |
| `cpu` | Never creates a GPU engine. Bit-exact with `vpaint_core::apply_effect`. |

A software Vulkan driver (Mesa llvmpipe/lavapipe) is a normal adapter and is
used if it is the only one; the report shows the adapter name.

### GPU vs CPU results

The GPU shaders are tested against the CPU reference with a per-channel
tolerance of **±2** (out of 255) and byte-identical alpha
(`crates/vpaint-gpu/src/headless.rs`). Use `--device cpu` when you need
bit-exact, platform-independent output. Phase 1 reads every step back from
the GPU (one upload/readback per effect); keeping a whole chain resident on
the GPU is a possible later optimisation.

## Output and atomicity

The result is encoded by `vpaint_io::save_image` into a hidden temporary file
in the **output's directory** (same extension, so the same format) and then
atomically renamed over `--output`. On any failure — invalid effect, missing
or mis-sized mask, GPU failure, encode or write error — no output and no
temporary file are left behind and an existing output file is untouched.
Nothing is written until the whole chain has succeeded.

- `--output` equal to `--input` (compared after canonicalising paths) is
  refused with exit 2 unless `--overwrite` is given.
- The output directory must exist.
- JPEG has no alpha: `save_image` composites transparent pixels over white
  and the JPEG is opaque. PNG/WebP/TIFF/QOI/TGA/DDS keep alpha. PNG export
  writes fully transparent pixels with RGB 0 (as the editor's export does).

## AI effects (sidecar)

AI effects can be mixed freely with classical `EffectSpec` steps in `--recipe`
or `--effect` using the dedicated `{"ai": { ... }}` wrapper (distinct from
`EffectSpec`, with strict `deny_unknown_fields` validation):

```json
{
  "version": 1,
  "effects": [
    {"ai": {"effect": "deblur", "model": "nafnet-deblur"}},
    {"ai": {"effect": "upscale", "model": "realesrgan-x4v3", "params": {"scale": 4}}},
    {"brightness_contrast": {"brightness": 0.05, "contrast": 0.1}}
  ]
}
```

- `effect` (required): one of the 11 AI effects below. Unknown names fail with
  exit code 2 and list every valid AI effect name.
- `model` (optional): an installed model pack ID (e.g. `"realesrgan-x4v3"`) or
  a local file path. When omitted, headless resolves the default installed model
  for that task from the editor's model store (`$XDG_DATA_HOME/vpaint/ai` or
  `~/.local/share/vpaint/ai`, overridable via `VPAINT_AI_DIR`), preferring
  `-ncnn` GPU packs when installed — the exact same lookup as the GUI.
  URLs are rejected; weights are **never** auto-downloaded.
- `params` (optional unless required by the effect): effect-specific object.
  Missing required fields or unknown parameter names fail with exit code 2.

### Supported AI effects

| AI `effect` | Aliases | Default / known model IDs | Parameters (`params`) |
|---|---|---|---|
| `inpaint` | — | `migan-ncnn`, `migan`, `lama` | `mask` (optional path if CLI `--mask` is given; **one of `params.mask` or `--mask` is required**) |
| `matte` | — | `u2net-ncnn`, `u2net`, `isnet-anime`, `birefnet-lite` | *(none)* |
| `colorize` | — | `ddcolor-ncnn`, `ddcolor`, `zhang2016-ncnn`, `deoldify-ncnn` | `color_strength` (0..2, default 1.0), `original_blend` (0..1, default 0.0), `neutralize_cast` (bool, default false) |
| `reference_colorize` | `reference-colorize`, `dacon` | `dacon-v1.1` | **`reference`** (required path to colored reference image), `color_strength`, `original_blend`, `neutralize_cast` |
| `upscale` | — | `realesrgan-x4v3`, `realesrgan-x2plus`, `realesrgan-x4-anime` | `scale` (optional `2` or `4`; inferred from model ID/path when omitted) |
| `segment` | — | `mobilesam-encoder` + `mobilesam-decoder` | **`points`** (required non-empty array of `{"x": 10, "y": 20, "foreground": true}` / `[10, 20, true]` or string `"10,20,1;30,40,0"`), `decoder` (optional model ID or path) |

`segment` in the headless CLI currently resolves the MobileSAM encoder/decoder pair. The editor's Smart Select additionally offers **SAM 2.1 Small (HQ)** and Magic Wand fallback; see [`SELECTION-TOOLS.md`](SELECTION-TOOLS.md).
| `lineart` | `line-art` | `lineart-anime` | *(none)* |
| `depth` | — | `depth-anything-v2` | `bokeh` (bool, default false), `depth_blur` (0..64, default 8.0 when bokeh), `focus` (0..1, default 0.5 when bokeh) |
| `deblur` | — | `nafnet-deblur` | *(none)* |
| `face_restore` | `face-restore` | `gfpgan-v1.4` | `blend` (0..1, default 1.0) |
| `interpolate` | — | `rife-v4.9` | **`input2`** (required path to second frame image), `timestep` (0..1, default 0.5) |

### Sidecar & model resolution

Headless uses the same installed runtime/model paths as the editor:

1. **Models:** resolved from `VPAINT_AI_DIR` (if set) or
   `vpaint_core::ai_models::default_ai_dir()` (`~/.local/share/vpaint/ai` on
   Linux, `%LOCALAPPDATA%\vpaint\ai` on Windows). If a model is missing,
   `vpaint` exits with code 1 and prints the model ID, searched path(s), and
   instructions to install it via 4nd3r_4r_sp3ll's **Model Installer** dialog.
2. **Sidecar binary:** resolved in order:
   1. `VPAINT_AI_SIDECAR` (or `VPAINT_DACON_SIDECAR` for `reference_colorize`)
   2. Installed runtime pack (`ai-sidecar`, `gpu-sidecar`, `cpu-sidecar`,
      `colorize-sidecar`, or `dacon-sidecar`) in the AI store
   3. Bundled `vpaint-ai-sidecar` next to the `vpaint` executable
   4. `vpaint-ai-sidecar` (or `dacon-sidecar`) on `PATH`
3. **Device mapping:** `--device auto|gpu|cpu` is passed verbatim to the sidecar
   as `--device <value>` (GPU uses ncnn-vulkan / GPU provider when supported by
   the installed runtime; CPU forces CPU inference; auto uses the GUI default).
4. **Timeout:** `--ai-timeout <secs>` (default `300`) caps each AI step. If a
   sidecar exceeds the limit, the child process is killed, all temporary files
   are removed, no partial output is left behind, and `vpaint` exits with code 1
   suggesting `--ai-timeout`.
5. **Mask interaction:**
   - `--mask` is applied to AI steps via `apply_masked` (just like classical
     steps), with two documented exceptions:
   - `inpaint` consumes a mask as its erase region: if `params.mask` is omitted
     and `--mask` is passed, `--mask` is used as the erase mask (and pixels
     outside the erase mask are kept untouched). If both `params.mask` and
     `--mask` are passed, `params.mask` is the erase region and `--mask`
     further masks the composited result.
   - `upscale` changes the image dimensions, so `--mask` is not applied to the
     upscale step.

## Report and logging

- **Default (no `--report`):** prints a concise one-line success summary with
  dimensions, device, effect count, and **total elapsed time** to **stderr**:
  ```text
  vpaint: ok: in.png -> out.png (1920x1080) | device: gpu | 2 effects | total: 140 ms
  ```
- **`--report text`:** prints the multi-line breakdown with per-step timings
  (and model IDs for AI steps) plus the total elapsed time to **stderr**.
- **`--report json`:** prints strictly valid JSON on **stdout** AND the concise
  success summary with total elapsed time on **stderr**. Example stdout:

```json
{
  "input": "in.png",
  "output": "out.png",
  "input_width": 1920,
  "input_height": 1080,
  "output_width": 1920,
  "output_height": 1080,
  "device_requested": "auto",
  "device_used": "gpu",
  "gpu_adapter": "AMD Radeon RX 7800 XT (RADV NAVI32) (vulkan)",
  "effect_count": 2,
  "steps": [
    {"index": 0, "effect": "gaussian_blur", "backend": "gpu", "millis": 12.4},
    {"index": 1, "effect": "ai:deblur", "backend": "ai-sidecar", "model": "nafnet-deblur", "millis": 810.0}
  ],
  "mask": "mask.png",
  "mask_source": "luma",
  "total_millis": 840.2
}
```

Optional keys (`gpu_adapter`, `gpu_fallback_reason`, `gpu_error`, `model`,
`mask`, `mask_source`) are omitted when they do not apply. All errors and
diagnostics go to **stderr** with actionable details (exact file path,
JSON line/column, missing flag/parameter, mask vs input dimensions, missing
model/sidecar paths, sidecar exit code + stderr excerpt, or timeout hint).

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Success. |
| 1 | Input/output/effect/AI runtime failure: unreadable or unsupported input, `.vpaint` or multi-layer input, unreadable recipe file, missing/mis-sized mask, GPU step failure with `--device gpu`, missing AI model or sidecar binary, AI sidecar non-zero exit or timeout, encode/write/rename failure. |
| 2 | Command-line syntax, recipe schema or invalid effect argument: missing/duplicate/unknown options, invalid `--ai-timeout`, `--recipe` with `--effect`, no effect, conflicting `--thumbnail`/GUI/session flags, malformed JSON, wrong recipe version, unknown classical/AI effect or parameter, missing required AI parameter, output equals input without `--overwrite`. |
| 3 | `--device gpu` with classical GPU effects, but no headless GPU engine could be created. |

## Limitations

- One flat image in, one image out. No `.vpaint` projects, layers,
  multi-layer formats or animation timelines.
- Only selections from a mask image; no rectangle/ellipse/magic-wand
  selections on the command line.
- No `--list-effects`; use the tables in this document or `EffectSpec` in the source.
- Plugin effects are not available headless.
- The editor skips "no-op" parameter sets (e.g. blur radius < 0.5) without
  touching the layer; headless simply runs them (the result is the same
  image).
- Classical GPU chains read back after every step (correct, not maximally fast).

## Effect reference

Generated from `EffectSpec::ALL`. Parameter values in the JSON column are the
placeholder values stored in `EffectSpec::ALL`, not recommendations — see the
variant docs in `effects.rs` for ranges. "CPU-only" effects always run on the
CPU reference, also with `--device gpu`.

| Label (GUI) | JSON form (`EffectSpec` serde; values shown are the `EffectSpec::ALL` placeholders, not recommendations) | CPU-only |
|---|---|---|
| Invert | `"invert"` |  |
| Grayscale | `"grayscale"` |  |
| Brightness/Contrast | `{"brightness_contrast":{"brightness":0.0,"contrast":0.0}}` |  |
| Sepia | `"sepia"` |  |
| Gaussian Blur | `{"gaussian_blur":{"radius":0.0}}` |  |
| Levels | `{"levels":{"black":0.0,"white":1.0,"gamma":1.0}}` |  |
| Posterize | `{"posterize":{"levels":8}}` |  |
| Pixelate | `{"pixelate":{"size":8}}` |  |
| Edge Detect | `{"edge_detect":{"strength":1.0}}` |  |
| Threshold | `{"threshold":{"level":0.5}}` |  |
| Noise | `{"noise":{"amount":0.25,"monochrome":false}}` |  |
| Sharpen | `{"sharpen":{"amount":1.0}}` |  |
| Emboss | `{"emboss":{"amount":1.0}}` |  |
| Curves | `{"curves":{"points":[0,64,128,192,255]}}` |  |
| Glow | `{"glow":{"radius":8.0,"intensity":1.0}}` |  |
| Oil Paint | `{"oil_paint":{"brush_size":3}}` |  |
| Motion Blur | `{"motion_blur":{"distance":8.0,"angle":0.0}}` |  |
| Pencil Sketch | `{"pencil_sketch":{"strength":1.0}}` |  |
| Hue/Saturation | `{"hue_saturation":{"hue":0.0,"saturation":0.0,"lightness":0.0}}` |  |
| Exposure | `{"exposure":{"amount":0.0}}` |  |
| Temperature/Tint | `{"temperature_tint":{"temperature":0.0,"tint":0.0}}` |  |
| Desaturate | `{"desaturate":{"amount":0.0}}` |  |
| Invert Alpha | `"invert_alpha"` |  |
| Auto Level | `"auto_level"` |  |
| Vignette | `{"vignette":{"amount":0.5,"radius":0.5}}` |  |
| Ink Sketch | `{"ink_sketch":{"strength":1.0}}` |  |
| Clouds | `{"clouds":{"scale":64.0,"seed":0}}` |  |
| Drop Shadow | `{"drop_shadow":{"offset_x":4,"offset_y":4,"radius":6.0,"opacity":0.5,"color":{"r":0,"g":0,"b":0,"a":255}}}` |  |
| Outline | `{"outline":{"width":3,"color":{"r":0,"g":0,"b":0,"a":255}}}` |  |
| Sharpen (Laplacian) | `{"sharpen_laplacian":{"amount":1.0}}` |  |
| Emboss (Directional) | `{"directional_emboss":{"angle":45.0,"strength":1.0}}` |  |
| Radial Blur | `{"radial_blur":{"angle_degrees":15.0}}` |  |
| Zoom Blur | `{"zoom_blur":{"amount":0.1}}` |  |
| Bulge | `{"bulge":{"amount":0.5}}` |  |
| Twist | `{"twist":{"angle_degrees":30.0}}` |  |
| Black & White | `{"black_and_white":{"red":0.299,"green":0.587,"blue":0.114}}` |  |
| Median Blur | `{"median_blur":{"radius":2}}` |  |
| Surface Blur | `{"surface_blur":{"radius":2,"threshold":32}}` |  |
| Red Eye Removal | `{"red_eye_removal":{"amount":1.0}}` |  |
| Fragment Blur | `{"fragment_blur":{"fragments":8,"distance":8.0,"rotation_degrees":0.0}}` |  |
| Tile | `{"tile":{"tile_size":40,"intensity":8.0,"rotation_degrees":30.0}}` |  |
| Color Balance | `{"color_balance":{"cyan_red":0.0,"magenta_green":0.0,"yellow_blue":0.0}}` |  |
| Highlights & Shadows | `{"highlights_shadows":{"highlights":0.0,"shadows":0.0}}` |  |
| Julia Fractal | `{"julia_fractal":{"zoom":1.0,"angle_degrees":45.0,"iterations":64}}` |  |
| Mandelbrot | `{"mandelbrot":{"zoom":1.0,"center_x":-0.5,"center_y":0.0}}` |  |
| Lens | `{"lens":{"amount":0.0}}` |  |
| Dents | `{"dents":{"scale":32.0,"depth":4.0}}` |  |
| Bevel | `{"bevel":{"angle_degrees":45.0,"strength":0.5}}` |  |
| Polar Inversion | `{"polar_inversion":{"amount":0.0}}` |  |
| Soften | `{"soften":{"amount":0.0}}` |  |
| Reduce Noise | `{"reduce_noise":{"radius":2,"strength":0.5}}` |  |
| Solarize | `{"solarize":{"threshold":0.5}}` |  |
| Vibrance | `{"vibrance":{"amount":0.5}}` |  |
| Colorize | `{"colorize":{"hue":30.0,"saturation":0.6,"amount":0.8}}` |  |
| Scanlines | `{"scanlines":{"spacing":2,"strength":0.45}}` |  |
| Chromatic Aberration | `{"chromatic_aberration":{"offset":4.0}}` |  |
| Frosted Glass | `{"frosted_glass":{"radius":4,"seed":1}}` |  |
| Wave | `{"wave":{"wavelength":16,"amplitude":8}}` |  |
| Kaleidoscope | `{"kaleidoscope":{"tile":32,"amount":1.0}}` |  |
| Halftone | `{"halftone":{"cell":6,"strength":1.0}}` |  |
| Duotone | `{"duotone":{"shadow_r":0,"shadow_g":0,"shadow_b":0,"highlight_r":255,"highlight_g":96,"highlight_b":0,"amount":1.0}}` |  |
| Slice | `{"slice":{"band":8,"amount":12,"seed":1}}` |  |
| Thermal | `{"thermal":{"amount":1.0}}` |  |
| Mirror | `{"mirror":{"axis":0,"amount":1.0}}` |  |
| Offset | `{"offset":{"dx":8,"dy":0}}` |  |
| Shear | `{"shear":{"amount":8}}` |  |
| Ripple | `{"ripple":{"wavelength":16,"amplitude":4}}` |  |
| Bayer | `{"bayer":{"levels":4,"amount":1.0}}` |  |
| Block Shift | `{"block_shift":{"cell":8,"amount":4,"seed":1}}` |  |
| Split Tone | `{"split_tone":{"shadow_r":20,"shadow_g":40,"shadow_b":90,"highlight_r":255,"highlight_g":210,"highlight_b":140,"amount":1.0}}` |  |
| Bleach Bypass | `{"bleach_bypass":{"amount":0.7}}` |  |
| Cyanotype | `{"cyanotype":{"amount":1.0}}` |  |
| Night Vision | `{"night_vision":{"amount":1.0}}` |  |
| XDoG Ink | `{"xdog_ink":{"sigma":1.2,"tau":0.98,"epsilon":0.0,"phi":8.0,"paper":0}}` | yes |
| Sobel Lines | `{"sobel_lines":{"strength":1.2,"threshold":0.12,"paper":0}}` | yes |
| Hatching | `{"hatching":{"angle":45.0,"spacing":5.0,"thickness":1.2,"density":0.85,"cross":0}}` | yes |
| Contour | `{"contour":{"levels":5,"thickness":1}}` | yes |
| Gradient Map | `{"gradient_map":{"positions":[0,85,170,255],"colors":[{"r":0,"g":0,"b":0,"a":255},{"r":50,"g":40,"b":110,"a":255},{"r":230,"g":120,"b":80,"a":255},{"r":255,"g":255,"b":255,"a":255}],"amount":1.0}}` |  |
| OkLCh Tint | `{"oklch_tint":{"hue":25.0,"chroma":0.15,"neutral_threshold":0.02,"strength":1.0,"neutrals_only":false}}` | yes |
| Palette Map | `{"palette_map":{"colors":[{"r":0,"g":0,"b":0,"a":255},{"r":55,"g":45,"b":100,"a":255},{"r":40,"g":130,"b":160,"a":255},{"r":210,"g":110,"b":70,"a":255},{"r":240,"g":200,"b":130,"a":255},{"r":255,"g":255,"b":255,"a":255}],"softness":0.25,"strength":0.0,"preserve_luminance":true}}` |  |
| Color Transfer | `{"color_transfer":{"moments":[0.5,0.0,0.0,1.0,1.0,1.0],"preserve_luminance":true,"strength":0.0}}` | yes |
| Histogram Match | `{"histogram_match":{"target_quantiles":[[0,15,31,47,63,79,95,111,127,143,159,175,191,207,223,239,255],[0,15,31,47,63,79,95,111,127,143,159,175,191,207,223,239,255],[0,15,31,47,63,79,95,111,127,143,159,175,191,207,223,239,255]],"preserve_luminance":false,"strength":0.0}}` | yes |
| 3D LUT (.cube) | `{"cube_lut": {"size": …, "table": …, "domain_min": …, "domain_max": …, "strength": …}}` |  |
| Selective Hue/Chroma | `{"selective_chroma":{"source_hue":0.0,"hue_width":30.0,"target_hue":180.0,"chroma_scale":1.0,"neutral_threshold":0.02,"strength":0.0}}` | yes |
| Neonfy | `{"neonfy":{"strength":1.0,"whiteness":0.8,"neonization":0.85,"cool_tint":0.65,"glow":0.35}}` | yes |
| Highlight Streak | `{"highlight_streak":{"length":24,"threshold":220,"decay":220,"axis":2}}` |  |
| Pixel Sort | `{"pixel_sort":{"lo":0,"hi":200,"direction":1,"mode":1,"amount":1.0}}` | yes |
| Tracking Tear | `{"tracking_tear":{"band":8,"chance":40,"amount":24,"bar":1,"skew":2,"wrap":0,"seed":1}}` |  |
| RGB Split | `{"rgb_split":{"rx":-4,"ry":2,"gx":0,"gy":0,"bx":4,"by":-2}}` |  |
| Chroma Bleed | `{"chroma_bleed":{"radius":8,"subsample":0}}` |  |
| Echo Trail | `{"echo_trail":{"dx":0,"dy":3,"count":4,"decay":180}}` |  |
| Edge Displace | `{"edge_displace":{"amount":6,"threshold":24,"max_shift":8,"axis":2}}` |  |
| Macroblock Copy | `{"macroblock_copy":{"cell":8,"chance":24,"amount":2,"seed":1}}` |  |
| Bit Crush | `{"bit_crush":{"shift_r":2,"shift_g":1,"shift_b":0,"mask":15,"xor_x":1,"xor_y":0,"amount":0.65}}` |  |
| Signal Dropout | `{"signal_dropout":{"chance":18,"max_bars":1,"max_width":48,"mode":3,"seed":1,"axis":0}}` |  |
| Atkinson Dither | `{"atkinson":{"threshold":0.5,"amount":1.0,"color":false}}` | yes |
| Floyd–Steinberg | `{"floyd_steinberg":{"threshold":0.5,"amount":1.0,"color":false}}` | yes |
| Palette Dither | `{"palette_dither":{"kernel":0,"amount":1.0,"palette":0}}` | yes |
| Blue-Noise Dither | `{"blue_noise":{"levels":2,"amount":1.0,"color":false}}` |  |
| Unsharp Mask | `{"unsharp_mask":{"radius":2.0,"amount":1.2,"threshold":4}}` | yes |
| High-Pass | `{"high_pass":{"radius":4.0,"strength":1.0}}` | yes |
| Clarity | `{"clarity":{"amount":0.45,"radius":18.0}}` | yes |
| Dehaze | `{"dehaze":{"amount":0.55,"radius":12}}` | yes |
| Inner Shadow | `{"inner_shadow":{"offset_x":4,"offset_y":4,"radius":8.0,"opacity":0.65,"color":{"r":0,"g":0,"b":0,"a":255}}}` | yes |
| Inner Glow | `{"inner_glow":{"radius":12.0,"opacity":0.75,"color":{"r":255,"g":220,"b":120,"a":255}}}` | yes |
| Tilt-Shift | `{"tilt_shift":{"focus_y":0.5,"band_width":0.22,"angle_degrees":0.0,"radius":12.0}}` | yes |
| Lens Blur | `{"lens_blur":{"radius":6.0,"blades":6,"highlight_boost":0.5}}` | yes |
| Channel Mixer | `{"channel_mixer":{"red":[1.0,0.0,0.0],"green":[0.0,1.0,0.0],"blue":[0.0,0.0,1.0],"monochrome":false}}` | yes |
| Film Grain | `{"film_grain":{"amount":0.25,"size":1.8,"seed":1,"monochrome":true}}` | yes |
| Halation | `{"halation":{"threshold":0.78,"radius":14.0,"intensity":0.85}}` | yes |
| Polar Coordinates | `{"polar_coordinates":{"mode":0,"amount":1.0}}` | yes |
| Displacement Map | `{"displacement_map":{"scale_x":18.0,"scale_y":18.0,"frequency":6.0,"seed":1}}` | yes |
| Cyberpsychosis | `{"cyberpsychosis":{"origin":0,"spread_mode":0,"origin_x":0.5,"origin_y":0.5,"radius":0.30,"spread":0.34,"block_size":14,"density":0.88,"hue_shift":0.0,"hue_jitter":0.0,"seed":1}}` | yes |
| Databend | `{"databend":{"mode":0,"amount":0.45,"chunk_size":32,"corrupt_rate":0.35,"seed":1}}` | yes |
| JPEG Crush | `{"jpeg_crush":{"quality":12,"chroma_sub":2,"table_corrupt":0.30,"passes":2,"seed":1}}` | yes |
| Datamosh | `{"datamosh":{"block_size":16,"strength":0.65,"mode":0,"angle_deg":25.0,"iterations":5,"seed":1}}` | yes |
| Slit-Scan Stretch | `{"slit_scan":{"axis":0,"position":0.50,"stretch_side":0,"wobble":0.15,"frequency":4.0,"amount":1.0}}` | yes |
| CRT Phosphor | `{"crt_phosphor":{"mask_type":0,"curvature":0.28,"scanline":0.45,"phosphor_scale":2,"bloom":0.35,"v_hold":0.0,"amount":1.0}}` | yes |
| Interlace Tear | `{"interlace_tear":{"shift":10,"field_height":1,"chroma_offset":0.35,"jitter":0.25,"vertical":false,"seed":1}}` | yes |
| NTSC Phase Glitch | `{"ntsc_phase":{"phase_shift":48.0,"crosstalk":0.55,"chroma_blur":4,"line_jitter":0.35,"amount":0.85,"seed":1}}` | yes |
| Liquid Domain Warp | `{"domain_warp":{"strength":32.0,"scale":4.0,"octaves":3,"warp_depth":2,"curl":true,"seed":1}}` | yes |
| Shatter Glass | `{"shatter_glass":{"cell_size":42,"scatter":0.45,"rotation":0.25,"refraction":0.40,"edge_highlight":0.35,"seed":1}}` | yes |
| Pixel Melt | `{"pixel_melt":{"amount":0.55,"threshold":0.35,"column_width":3,"angle_deg":90.0,"melt_dark":false,"seed":1}}` | yes |
| Droste Spiral | `{"droste":{"inner_radius":0.25,"outer_radius":0.90,"strands":1,"zoom":0.0,"twist":1.0,"amount":1.0}}` | yes |
| Rolling Shutter | `{"rolling_shutter":{"skew":0.25,"wobble":0.35,"frequency":3.5,"phase":0.0,"vertical":false,"wrap":false}}` | yes |
| Riemersma Dither | `{"riemersma_dither":{"levels":2,"queue_size":16,"decay":0.125,"color":false,"amount":1.0}}` | yes |
| Clustered-Dot Screen | `{"clustered_dot":{"mode":2,"scale":2,"angle_deg":15.0,"misregister":0.20,"amount":1.0}}` | yes |
| Line Modulation Dither | `{"line_mod_dither":{"style":1,"spacing":6,"angle_deg":0.0,"contrast":1.25,"color":false,"amount":1.0}}` | yes |
| Glitch Dither | `{"glitch_dither":{"levels":3,"block_jitter":0.55,"channel_offset":4,"bitplane_drop":1,"amount":1.0,"seed":1}}` | yes |
| Error Diffusion (JJN/Stucki) | `{"error_diffuse_dither":{"kernel":0,"levels":2,"serpentine":true,"color":false,"amount":1.0}}` | yes |
| Rutt-Etra Scanlines | `{"rutt_etra":{"line_spacing":6,"depth":36.0,"tilt_deg":22.0,"yaw_deg":0.0,"line_thickness":1,"style":0,"bg_fade":0.15}}` | yes |
| Sonification (Audio DSP) | `{"sonification":{"dsp_mode":0,"intensity":0.65,"delay_ms":24,"channel_mode":0,"mix":1.0}}` | yes |
| Delaunay Low-Poly | `{"low_poly":{"point_count":400,"edge_bias":0.75,"wireframe":0.0,"seed":42}}` | yes |
| Flow-Field Line Art | `{"flow_field_art":{"agent_count":800,"steps":60,"line_width":1.2,"flow_mode":0,"backdrop":0,"seed":7}}` | yes |
| Primitive Shape Reconstruct | `{"primitive_shapes":{"shape_count":120,"shape_kind":0,"opacity":0.65,"seed":1}}` | yes |
| Keyed Pixel Encrypt | `{"pixel_encrypt":{"key":1337,"block_size":16,"mode":0,"decrypt":false}}` | yes |
| C64 Attribute-Cell Dither | `{"c64_dither":{"mode":0,"dither":0,"dither_strength":0.75}}` | yes |
| Raw Stride / Format Bend | `{"raw_format_bend":{"format_mode":0,"byte_offset":0,"stride_skew":0,"mix":1.0}}` | yes |
