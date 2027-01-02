# MCP Server (`vpaint --mcp` / `vpaint-mcp`)

4nd3r_4r_sp3ll includes a headless **Model Context Protocol (MCP)** server over `stdio` (newline-delimited JSON-RPC 2.0, `protocolVersion: "2024-11-05"`). It runs directly on `vpaint-headless`, `vpaint-core`, `vpaint-gpu`, `vpaint-io`, and `vpaint-ai` with **zero GUI dependencies** — no window, no display server (`DISPLAY`/`WAYLAND_DISPLAY` may be unset), and all diagnostics go strictly to `stderr`.

Built for Vision-LLMs, it provides:
- **Labeled Contact-Sheet sweeps (`sweep_effect`)**: run 1–16 classical parameter variants or installed AI models in one tool call, fused into a single PNG grid with `ORIG` and `V1`..`Vn` headers, optional 1:1 `crop`, automatic transparency checkerboard, and per-tile numerical metrics (`mean_luma`, `contrast_std`, `sharpness`, `clipped_*_pct`, `mean_abs_diff_vs_base`).
- **Coordinate Grid Overlay (`grid_overlay: true`)**: subtle translucent grid lines + crisp bitmap-font pixel labels in **original image coordinates** along the top and left edges (supported on `session_open`, `session_create`, `draw`, `apply_step`, `undo`, `inspect_compare`, `set_mask`, `selection_edit`, `transform`, and `composite`) so Vision-LLMs can read exact `(x, y)` coordinates for crops, drawing, masks, Smart Select / MobileSAM points, and LaMa inpainting.
- **Blank Canvas & Batch Drawing (`session_create`, `draw`)**: create blank RGBA canvases from scratch (`1..=8192`) and apply 1–128 ordered drawing primitives (`brush_stroke`, `eraser_stroke`, `line`, `curve`, `rect`, `rounded_rect`, `ellipse`, `polygon`, `gradient`, `flood_fill`) in a single undoable call using `vpaint-core` rasterizers.
- **Session Soft Masks & Selection Editing (`set_mask`, `selection_edit`)**: create/modify soft 8-bit selection masks (`rect`, `ellipse`, `polygon`, `magic_wand`, `segment`/`smart_select`, `select_subject`, `linear_gradient`, `radial_gradient`, `luma_range`, `color_range`, `from_alpha`, `from_file`, `invert`, `feather`, `grow`, `shrink`, `border`, `smooth`, `clear`) with sakura-tinted overlay previews; `sweep_effect`, `apply_step`, and `draw` automatically respect the active mask unless `ignore_mask: true`, and `selection_edit` supports `extract_cutout` (with tight `trim_transparent` + `padding`), `clear_masked`, `fill_masked` (solid RGBA or `content_aware`), and `move_selection`.
- **Undoable Geometry & Compositing (`transform`, `composite`)**: Lanczos3 `resize`, `crop`, `rotate`, `flip`, `pad`, and `over`/`under` compositing (with image overlays or solid RGBA fills, blend modes, and opacity) on the same undo stack.
- **Zero-Image-Token Color & Histogram Inspection (`sample_colors`)**: fast deterministic dominant palette extraction, exact/neighborhood RGBA point sampling, and a 16-bin normalized luminance histogram as pure JSON.

## Two Separate MCP Servers: Headless vs. Live GUI

4nd3r_4r_sp3ll ships **two independent MCP servers** so you can load only what you need in your MCP client without cluttering the tool list:

| Mode | Command / Standalone Binary | Tools | Use case |
|---|---|---|---|
| **Headless MCP** | `vpaint --mcp` / `vpaint-mcp` | 18 tools (`session_*`, `draw`, `sweep_effect`, `batch_apply`, AI sidecars, …) | Zero-window batch automation, headless pipelines, AI upscaling/matting/inpainting, contact-sheet sweeps on files. |
| **Live GUI MCP** | `vpaint --mcp-live` / `vpaint-mcp-live` | 11 `live_*` tools | Interactive co-editing directly inside an open 4nd3r_4r_sp3ll desktop window (real GUI undo/redo, live layers, marching-ants selections, instant canvas updates). |

### Client configuration

Works with Claude Desktop, Cursor, Antigravity, Codex, or any stdio MCP client. Enable either server independently, or both side-by-side:

**Headless MCP (`vpaint --mcp` or `vpaint-mcp`):**

```json
{
  "mcpServers": {
    "vpaint": {
      "command": "vpaint",
      "args": ["--mcp"]
    }
  }
}
```

**Live GUI MCP (`vpaint --mcp-live` or `vpaint-mcp-live`):**

```json
{
  "mcpServers": {
    "vpaint-live": {
      "command": "vpaint",
      "args": ["--mcp-live"]
    }
  }
}
```

### Enabling the Live MCP Bridge in the Editor

1. Open 4nd3r_4r_sp3ll and load or create a document.
2. In the top menu bar, click **MCP → Start Live MCP Bridge** (a green `LIVE MCP` indicator appears in the menu bar while active).
3. The editor listens on a private (`0600`) local Unix domain socket (`$VPAINT_LIVE_SOCKET`, or `$XDG_RUNTIME_DIR/vpaint-mcp-live.sock`, fallback `/tmp/vpaint-mcp-live-<uid>.sock`).
4. Click **MCP → Live MCP Bridge: On (click to stop)** at any time to disconnect and remove the socket cleanly.

### Live GUI MCP Tools (11)

| Tool | Key parameters | What it does |
|---|---|---|
| `live_status` | *(none)* | Returns active document name, dimensions, full layer list (`index`, `id`, `name`, `visible`, `opacity`, `blend_mode`, `active`), selection coverage, and undo/redo counts. |
| `live_screenshot` | `target?` (`composite\|active_layer`), `crop?`, `max_dim?` (`768`), `checkerboard?` (`auto\|always\|never`), `grid_overlay?` (`false`) | Captures a PNG preview + `ImageMetrics` of the live canvas or active layer without mutating the document. |
| `live_layers` | `action` (`list\|select\|add\|duplicate\|delete\|rename\|set_visibility\|set_opacity\|set_blend_mode\|move`), `index?`, `name?`, `visible?`, `opacity?`, `blend_mode?`, `target_index?`, `fill?` | Inspects or mutates layers in the open document (pushing real GUI undo steps on mutations). |
| `live_draw` | `ops` (`1..=128` drawing primitives), `ignore_mask?` (`false`), `preview_max_dim?` (`512`), `grid_overlay?` (`false`) | Draws directly onto the active layer using `vpaint-core` rasterizers with a real GUI undo step; returns updated preview + metrics. |
| `live_paste_image` | `path?` or `image_base64?`, `fit?` (`cover\|contain\|stretch\|none`), `x?`, `y?`, `width?`, `height?`, `opacity?` (`1.0`), `blend_mode?` (`normal`), `interpolation?`, `ignore_mask?`, `respect_selection?`, `preview_max_dim?`, `grid_overlay?` | Pastes a local/base64 raster image onto the active layer with a real GUI undo step. With an AI Work Zone active it fits into the zone and clips strictly to the zone mask (including Ellipse/Lasso); optional selection intersection. |
| `live_apply_effect` | `step` (classical `EffectSpec` JSON) **or** `workflow` (saved Workchain id/name), `ignore_mask?`, `preview_max_dim?`, `grid_overlay?` | Applies classical effects or a saved Workchain's classical steps onto the active layer with a real GUI undo step. |
| `live_sweep_preview` | `variants` (`1..=16` classical `EffectSpec`s), `labels?`, `include_original?` (`true`), `crop?`, `tile_size?` (`384`), `columns?`, `checkerboard?`, `ignore_mask?` | Non-destructive labeled contact sheet (`ORIG`, `V1`..`Vn`) against the active live layer — does **not** mutate the open canvas or push an undo step. |
| `live_selection` | `mode` (`rect\|ellipse\|polygon\|magic_wand\|segment\|smart_select\|select_subject\|from_alpha\|invert\|feather\|grow\|shrink\|border\|smooth\|clear`), mode params (`points`, `box`, `mask_index`, tolerance, etc.), `feather?`, `invert?`, `preview_max_dim?`, `grid_overlay?` | Updates the live GUI selection immediately (marching ants update in real time) and returns a sakura mask overlay preview. `segment`/`smart_select` use the installed SAM 2.1 Small or MobileSAM model; prompt points are `[x, y]` or `[x, y, label]` (0=background, 1=foreground, 2/3=box corners), with optional `box`/`mask_index`. |
| `live_selection_edit` | `op` (`extract_cutout\|clear_masked\|fill_masked\|move_selection`), op params, `preview_max_dim?`, `grid_overlay?` | Edits pixels inside the active GUI selection on the active layer with a real GUI undo step. |
| `live_undo_redo` | `action` (`undo\|redo`), `steps?` (`1`, max `64`), `preview_max_dim?`, `grid_overlay?` | Steps through the editor's real undo/redo history and returns the updated canvas preview. |
| `live_export` | `output_path`, `overwrite?` (`false`) | Atomically writes the current live composite to disk without modifying the open document or its dirty state. |

### AI Work Zone (Co-Creation Sandbox)

To let an AI co-edit part of a canvas without risking accidental edits elsewhere, 4nd3r_4r_sp3ll includes a dedicated **AI Work Zone** — completely separate from the human's normal selection (`doc.selection()`):

- **AI Work Zone Tool (`Tool::AiZone`)**: select it from the toolbar or **MCP → AI Work Zone → Select AI Zone Tool**. Draw, add to, or subtract from the AI Work Zone on the canvas using **Rect**, **Ellipse**, or **Lasso** shapes (`Replace` / `Add` / `Subtract` modes).
- **Distinct Canvas Visuals**: protected areas outside the AI Work Zone are subtly shaded with a dark translucent veil, while the active zone is framed by a crisp Sakura dashed contour and an **`AI ZONE`** pill badge (never interfering with normal marching ants).
- **`MCP → AI Work Zone` Menu**:
  - **Select AI Zone Tool** — activates the AI Work Zone selector.
  - **Set AI Zone from Current Selection** — copies the current normal selection into the AI Work Zone.
  - **Invert AI Zone** / **Clear AI Zone** — inverts or removes the sandbox.
  - **Lock AI to Active Layer** — prevents `live_layers` from switching, deleting, adding, duplicating, or reordering layers (only `list` and metadata edits on the active layer remain allowed).
- **Hard Server-Side Enforcement**:
  - `live_draw`, `live_apply_effect`, `live_sweep_preview`, and `live_selection_edit` automatically clip every pixel mutation to the AI Work Zone (and intersect with `doc.selection()` when both are active). Passing `ignore_mask: true` may only ignore the normal selection — **the AI can never bypass, clear, or disable the AI Work Zone**.
  - `live_selection_edit` blocks document-resizing `extract_cutout` (`trim_transparent: true`) while an AI Work Zone is active.
- **2nd-Order AI Awareness**:
  - `live_status` reports `ai_zone: { active, bounds?, coverage_pct?, lock_layer }`.
  - `live_screenshot` accepts `crop: "ai_zone"` to zoom 1:1 directly into the AI Work Zone's bounding box, and draws the AI Work Zone sakura border on full screenshots when `show_ai_zone` is `true` (default).

## Headless Tools (18)

| Tool | Key parameters | What it returns |
|---|---|---|
| `list_effects` | `query?`, `include_ai?` (`true`), `limit?` (`30`, max `120`) | Classical `EffectSpec` entries with exact `snake_case` JSON examples + all 11 AI effects with installed vs. available models. |
| `session_open` | `path`, `device?` (`auto\|gpu\|cpu`), `preview_max_dim?` (`512`), `grid_overlay?` (`false`) | `session_id`, image dimensions, `ImageMetrics`, and a preview PNG (optionally with original-pixel coordinate grid). Rejects `.vpaint` project files clearly. |
| `session_create` | `width` (`1..=8192`), `height` (`1..=8192`), `background?` (`[0,0,0,0]`), `device?` (`auto\|gpu\|cpu`), `preview_max_dim?` (`512`), `grid_overlay?` (`false`) | Creates a blank canvas session from scratch (no input file required) and returns `session_id`, dimensions, `ImageMetrics`, and preview PNG (with checkerboard for transparency). |
| `session_close` | `session_id` | Frees the session's in-memory surfaces. |
| `draw` | `session_id`, `ops` (`1..=128`: `brush_stroke`, `eraser_stroke`, `line`, `curve`, `rect`, `rounded_rect`, `ellipse`, `polygon`, `gradient`, `flood_fill`), `ignore_mask?` (`false`), `preview_max_dim?` (`512`), `grid_overlay?` (`false`) | Applies an ordered batch of drawing operations in one undoable checkpoint (respecting `active_mask` unless `ignore_mask: true`); returns `ops_applied`, `mask_used`, updated metrics, and preview PNG. |
| `sweep_effect` | `session_id`, `variants` (`1..=16`), `labels?`, `include_original?` (`true`), `crop?`, `tile_size?` (`384`), `columns?`, `mask_path?`, `ignore_mask?` (`false`), `checkerboard?` (`auto\|always\|never`), `ai_timeout_secs?` | One labeled contact-sheet PNG (`ORIG`, `V1`..`Vn`) + JSON array of per-variant metrics, `mask_used`, backends, timings, and any per-variant runtime errors (rendered as an `ERROR` tile so other variants still succeed). Automatically uses the session's `active_mask` unless `mask_path` is given or `ignore_mask: true`. Caches `V1`..`Vn` on the session. |
| `preview_gallery` | `category` (`stylize\|dither\|color\|distort\|retro\|glitch\|blur\|tone\|photo\|lineart\|render\|all`), `session_id?`, `device?`, `include_original?` (`true`), `crop?`, `tile_size?` (`256`), `columns?`, `checkerboard?`, `ignore_mask?` | On-demand visual effect gallery contact sheet (`ORIG`, `V1`..`Vn`). Runs directly on the active session image (caching `V1`..`Vn` for instant `apply_step(variant_id)`) or on a built-in 256×256 procedural reference image when `session_id` is omitted (zero repo bloat). |
| `apply_step` | `session_id`, `variant_id` **or** `step`, `mask_path?`, `ignore_mask?` (`false`), `ai_timeout_secs?`, `preview_max_dim?`, `grid_overlay?` (`false`) | Commits either a cached `variant_id` (instant, zero recompute) or a direct `ChainStep` onto the checkpoint stack (auto-using `active_mask` unless `ignore_mask: true`); returns `mask_used`, updated metrics, and preview PNG. |
| `undo` | `session_id`, `reset?` (`false`), `preview_max_dim?`, `grid_overlay?` (`false`) | Pops the last checkpoint (`apply_step`, `draw`, `selection_edit`, `transform`, or `composite`), or resets to `original` and clears `active_mask` when `reset: true`; returns updated metrics + preview PNG. |
| `inspect_compare` | `session_id`, `mode?` (`side_by_side\|split`), `against?` (`original\|previous`), `crop?`, `max_dim?` (`768`), `checkerboard?`, `grid_overlay?` (`false`) | Labeled `BEFORE` / `AFTER` comparison PNG + before/after metrics and pixel diff. |
| `set_mask` | `session_id`, `mode` (`rect\|ellipse\|polygon\|magic_wand\|segment\|smart_select\|select_subject\|linear_gradient\|radial_gradient\|luma_range\|color_range\|from_alpha\|from_file\|invert\|feather\|grow\|shrink\|border\|smooth\|clear`), mode params (`points`, `box`, `mask_index`, tolerance, etc.), `feather?`, `invert?`, `preview_max_dim?`, `grid_overlay?` (`false`) | Sets, modifies, or clears the session's `active_mask`; `segment`/`smart_select` use installed SAM 2.1 Small or MobileSAM; returns coverage stats (`has_mask`, `masked_pct`, `unmasked_pct`, `width`, `height`) + a sakura-tinted mask overlay preview PNG. |
| `selection_edit` | `session_id`, `op` (`extract_cutout\|clear_masked\|fill_masked\|move_selection`), `trim_transparent?`, `padding?`, `color?`, `content_aware?`, `dx?`, `dy?`, `fill_hole?`, `hole_color?`, `keep_original?`, `preview_max_dim?`, `grid_overlay?` | Edits pixels inside `active_mask` in one undoable checkpoint: extracts clean cutouts (with optional tight trim + transparent padding), erases masked regions, fills with solid RGBA or deterministic patch-based `content_aware` fill, or moves/duplicates masked objects while shifting `active_mask`. |
| `transform` | `session_id`, `op` (`resize\|crop\|rotate\|flip\|pad`), `width?`, `height?`, `x?`, `y?`, `degrees?` (`90\|180\|270`), `axis?` (`horizontal\|vertical`), `top/right/bottom/left?`, `color?`, `preview_max_dim?`, `grid_overlay?` (`false`) | Applies a geometry transform (`resize` uses Lanczos3 and preserves aspect ratio when only one side is given) onto the undo stack. Clears `active_mask` if dimensions change. Returns updated metrics + preview PNG. |
| `composite` | `session_id`, `placement?` (`over\|under`, default `over`), `overlay_path` **or** `color` (`[r,g,b,a]`), `x?`, `y?`, `width?`, `height?`, `opacity?` (`1.0`), `blend_mode?` (`normal\|multiply\|screen\|overlay\|darken\|lighten\|add`), `preview_max_dim?`, `grid_overlay?` (`false`) | Composites an image file or solid fill over or under the current surface onto the undo stack; returns updated metrics + preview PNG. |
| `sample_colors` | `session_id`, `palette_size?` (`6`, max `16`), `points?` (`[{x, y, radius?}]`), `include_histogram?` (`true`) | Pure JSON (zero image tokens): dominant RGB palette (`hex`, `rgb`, `pct`, skipping transparent pixels), exact/neighborhood RGBA point samples, and a 16-bin normalized BT.709 luminance histogram. |
| `export_image` | `session_id`, `output_path`, `overwrite?` (`false`), `recipe_path?` | Atomically writes the final image (refusing to overwrite the original input unless `overwrite: true`) and optionally writes a valid `{"version": 1, "effects": [...]}` recipe for `vpaint --headless` (noting any non-recipe `draw`/`selection_edit`/`transform`/`composite` ops in the JSON response). |
| `list_workflows` | `query?` | Lists all saved user Workchains from the shared workflows directory (`workflows_dir`, `count`, and `workflows: [{ id, name, description, step_count, effects }]`). |
| `batch_apply` | (`input_dir` (+ `extensions?`, `recursive?`) **or** `inputs`), `output_dir`, `suffix?`, `output_format?` (`png\|jpg\|jpeg\|webp`), `overwrite?` (`false`), (`session_id` **or** `workflow` **or** `recipe_path` **or** `steps`), `device?`, `ai_timeout_secs?` | Applies an ordered classical/AI effect chain across a whole folder or explicit file list. Writes each output atomically, refuses overwriting inputs unless `overwrite: true`, and continues past per-file errors (`total`, `succeeded`, `failed`, `results`). |

## MCP Prompts (`prompts/list` & `prompts/get`)

`vpaint-mcp` advertises `"prompts": {}` in `initialize` capabilities and exposes:

- **4 built-in Vision-LLM starter prompts** (all accept optional `input_path` and `output_path` arguments):
  - `anime_upscale_and_cutout` — AI super-resolution + anime matting cutout + checkerboard edge inspection.
  - `portrait_background_blur` — depth bokeh or soft-masked selective background blur + split comparison.
  - `stylize_explore` — visual look exploration via `preview_gallery` and `sweep_effect` contact sheets.
  - `product_clean_background` — product cutout + studio backdrop compositing + contrast/sharpness polish.
- **Dynamic user Workchains (`workflow:<id>`)**: on every `prompts/list` and `prompts/get`, the server loads saved Workchains from the shared workflows directory (`$VPAINT_WORKFLOWS_DIR`, `$XDG_CONFIG_HOME/vpaint/workflows`, `$HOME/.config/vpaint/workflows`, or `%APPDATA%\vpaint\workflows` on Windows). Calling `prompts/get` on `workflow:<id>` returns the exact ordered JSON steps and instructions to run them via `batch_apply` or step-by-step via `apply_step`.

## Editor Integration (`MCP` Menu)

Inside the 4nd3r_4r_sp3ll desktop editor, the top menu bar includes an **MCP** menu next to **Help**:

- **Start Live MCP Bridge / Live MCP Bridge: On (click to stop)** — toggles the local Unix socket bridge for `vpaint --mcp-live` (shows a green `LIVE MCP` indicator in the menu bar while listening).
- **Effects → Workchains** — Favorites-style list of saved Workchains with a **▶** quick-run button, a count/empty state, and a bottom **Make new Workchain…** entry. It opens the shared builder with stacked effect steps, drag/↑/↓ reorder, duplicate/remove, per-effect settings, live preview, save/delete and **Run on Active Layer** (one undo step). The same builder remains available from **MCP → Workchains…**; saved Workchains are written atomically to the shared workflows directory and are immediately available to `vpaint --mcp`, `live_apply_effect` and `--workflow`.
- **Copy MCP Client Config** — copies the ready-to-paste `{"mcpServers":{"vpaint":{"command":"vpaint","args":["--mcp"]}}}` snippet to your clipboard.
- **Copy Live MCP Client Config** — copies the ready-to-paste `{"mcpServers":{"vpaint-live":{"command":"vpaint","args":["--mcp-live"]}}}` snippet to your clipboard.
- **Open Workflows Folder** — creates (if needed) and opens the shared workflows directory in your OS file manager.

## Recommended Vision-LLM workflow

1. **Discover effects & installed AI models:** call `list_effects` (optionally with `query`).
2. **Open the image with coordinates:** call `session_open` with `grid_overlay: true` to inspect the image and read exact `(x, y)` coordinates.
3. **Inspect palette & exposure cheaply:** call `sample_colors` to get dominant hex colors, point RGBA values, and the 16-bin luminance histogram without spending image tokens.
4. **Target regions with `set_mask`:** build a soft selection (`rect`, `ellipse`, `linear_gradient`, `radial_gradient`, `luma_range`, `color_range`, `from_alpha`, etc.) and verify it via the sakura-tinted overlay preview.
5. **Coarse & 1:1 contact-sheet sweeps:** call `sweep_effect` with 3–6 variants (optionally with `crop: {"x": ..., "y": ..., "width": 320, "height": 320}` for 1:1 detail inspection). `active_mask` is applied automatically.
6. **Commit winner:** call `apply_step` with `{"session_id": "s1", "variant_id": "V2"}` (instant, zero recomputation).
7. **Geometry & compositing:** use `transform` (`crop`, `resize`, `pad`, `rotate`, `flip`) and `composite` (`over` / `under`) — all undoable with `undo`.
8. **Verify & export:** call `inspect_compare` (`mode: "split"` or `"side_by_side"`) and `export_image` (with optional `recipe_path`).

## Pro Workflow Example: Portrait Cutout + Selective Background Blur + Studio Backdrop

```json
// 1. Open with coordinate grid overlay so exact pixel coordinates are legible
{ "name": "session_open", "arguments": { "path": "portrait.jpg", "grid_overlay": true } }

// 2. Compare matting models on a checkerboard in one contact sheet
{
  "name": "sweep_effect",
  "arguments": {
    "session_id": "s1",
    "variants": [
      { "ai": { "effect": "matte", "model": "u2net-ncnn" } },
      { "ai": { "effect": "matte", "model": "isnet-anime" } },
      { "ai": { "effect": "matte", "model": "birefnet-lite" } }
    ],
    "labels": ["U2-Net GPU", "ISNet Anime", "BiRefNet Lite"],
    "checkerboard": "always",
    "tile_size": 384
  }
}

// 3. Commit the cleanest cutout (BiRefNet Lite) with zero recomputation
{ "name": "apply_step", "arguments": { "session_id": "s1", "variant_id": "V3" } }

// 4. Extract inverted alpha mask (selects background / edge fringe) with slight feather
{ "name": "set_mask", "arguments": { "session_id": "s1", "mode": "from_alpha", "feather": 2.0, "invert": true } }

// 5. Place a clean studio backdrop UNDER the transparent cutout
{
  "name": "composite",
  "arguments": {
    "session_id": "s1",
    "placement": "under",
    "overlay_path": "studio_bg.png",
    "width": 1920,
    "height": 1080
  }
}

// 6. Sweep background blur strengths — active_mask protects the foreground subject automatically!
{
  "name": "sweep_effect",
  "arguments": {
    "session_id": "s1",
    "variants": [
      { "gaussian_blur": { "radius": 4.0 } },
      { "gaussian_blur": { "radius": 10.0 } },
      { "gaussian_blur": { "radius": 18.0 } }
    ]
  }
}

// 7. Commit winner, verify split comparison, and export
{ "name": "apply_step", "arguments": { "session_id": "s1", "variant_id": "V2" } }
{ "name": "inspect_compare", "arguments": { "session_id": "s1", "mode": "split", "against": "original" } }
{ "name": "export_image", "arguments": { "session_id": "s1", "output_path": "portrait_studio.png" } }
```

## Drawing & Cutout Workflow Example: Sticker / Sprite From Scratch

```json
// 1. Create a blank transparent 512x512 canvas with coordinate grid
{ "name": "session_create", "arguments": { "width": 512, "height": 512, "grid_overlay": true } }

// 2. Paint badge background, emblem, curves, and brush highlights in one undoable batch
{
  "name": "draw",
  "arguments": {
    "session_id": "s1",
    "ops": [
      { "op": "rounded_rect", "x": 64, "y": 64, "width": 384, "height": 384, "radius": 64, "fill": [24, 34, 62, 255], "stroke": [232, 155, 174, 255], "stroke_width": 8 },
      { "op": "ellipse", "cx": 256, "cy": 256, "rx": 110, "ry": 110, "fill": [232, 155, 174, 255] },
      { "op": "curve", "x0": 170, "y0": 280, "cx": 256, "cy": 180, "x1": 342, "y1": 280, "color": [255, 255, 255, 255], "width": 10 },
      { "op": "brush_stroke", "points": [[210, 220], [235, 210]], "color": [255, 255, 255, 220], "radius": 10, "hardness": 0.4 }
    ]
  }
}

// 3. Select the opaque badge via alpha (or use polygon / magic_wand), extract tightly trimmed cutout with 8px transparent padding
{ "name": "set_mask", "arguments": { "session_id": "s1", "mode": "from_alpha" } }
{ "name": "selection_edit", "arguments": { "session_id": "s1", "op": "extract_cutout", "trim_transparent": true, "padding": 8 } }

// 4. Export clean transparent PNG sticker
{ "name": "export_image", "arguments": { "session_id": "s1", "output_path": "badge_sticker.png" } }
```

If an AI model in `sweep_effect` is not installed locally, its tile renders as `ERROR` with the actionable reason while the other variants still render normally in the same contact sheet.
