# MCP Server (`vpaint --mcp` / `vpaint-mcp`)

Vulkan Paint includes a headless **Model Context Protocol (MCP)** server over `stdio` (newline-delimited JSON-RPC 2.0, `protocolVersion: "2024-11-05"`). It runs directly on `vpaint-headless`, `vpaint-core`, `vpaint-gpu`, `vpaint-io`, and `vpaint-ai` with **zero GUI dependencies** — no window, no display server (`DISPLAY`/`WAYLAND_DISPLAY` may be unset), and all diagnostics go strictly to `stderr`.

Its signature capability for Vision-LLMs is **labeled Contact-Sheet sweeps** (`sweep_effect`): run 2–16 classical parameter variants or installed AI models in a single tool call, fuse them into one PNG grid with `ORIG` and `V1`..`Vn` headers, optional 1:1 `crop` for fine details, automatic transparency checkerboard, and per-tile numerical metrics (`mean_luma`, `contrast_std`, `sharpness`, `clipped_*_pct`, `mean_abs_diff_vs_base`). The model visually picks a winner by `variant_id`, commits it with zero recomputation, and exports both the final image and a reproducible `vpaint --headless` recipe JSON.

## Client configuration

Works with Claude Desktop, Cursor, Antigravity, Codex, or any stdio MCP client.

Using the main `vpaint` binary:

```json
{
  "mcpServers": {
    "vulkan-paint": {
      "command": "vpaint",
      "args": ["--mcp"]
    }
  }
}
```

Or using the standalone `vpaint-mcp` binary (`cargo build --release -p vpaint-mcp`):

```json
{
  "mcpServers": {
    "vulkan-paint": {
      "command": "vpaint-mcp"
    }
  }
}
```

## Tools

| Tool | Key parameters | What it returns |
|---|---|---|
| `list_effects` | `query?`, `include_ai?` (`true`), `limit?` (`30`, max `120`) | Classical `EffectSpec` entries with exact `snake_case` JSON examples + all 11 AI effects with installed vs. available models. |
| `session_open` | `path`, `device?` (`auto\|gpu\|cpu`), `preview_max_dim?` (`512`) | `session_id`, image dimensions, `ImageMetrics`, and a preview PNG. Rejects `.vpaint` project files clearly. |
| `session_close` | `session_id` | Frees the session's in-memory surfaces. |
| `sweep_effect` | `session_id`, `variants` (`1..=16`), `labels?`, `include_original?` (`true`), `crop?`, `tile_size?` (`384`), `columns?`, `mask_path?`, `checkerboard?` (`auto\|always\|never`), `ai_timeout_secs?` | One labeled contact-sheet PNG (`ORIG`, `V1`..`Vn`) + JSON array of per-variant metrics, backends, timings, and any per-variant runtime errors (rendered as an `ERROR` tile so other variants still succeed). Caches `V1`..`Vn` on the session. |
| `apply_step` | `session_id`, `variant_id` **or** `step`, `mask_path?`, `ai_timeout_secs?`, `preview_max_dim?` | Commits either a cached `variant_id` (instant, zero recompute) or a direct `ChainStep` onto the checkpoint stack; returns updated metrics + preview PNG. |
| `undo` | `session_id`, `reset?` (`false`), `preview_max_dim?` | Pops the last step (or resets to `original` when `reset: true`); returns updated metrics + preview PNG. |
| `inspect_compare` | `session_id`, `mode?` (`side_by_side\|split`), `against?` (`original\|previous`), `crop?`, `max_dim?` (`768`), `checkerboard?` | Labeled `BEFORE` / `AFTER` comparison PNG + before/after metrics and pixel diff. |
| `export_image` | `session_id`, `output_path`, `overwrite?` (`false`), `recipe_path?` | Atomically writes the final image (refusing to overwrite the original input unless `overwrite: true`) and optionally writes a valid `{"version": 1, "effects": [...]}` recipe for `vpaint --headless`. |

## Recommended Vision-LLM workflow

1. **Discover effects & installed AI models:** call `list_effects` (optionally with `query`).
2. **Open the image:** call `session_open` to get `session_id`, dimensions, baseline metrics, and a preview PNG.
3. **Coarse parameter sweep:** call `sweep_effect` with 4–6 widely spaced variants to inspect the global look in one contact sheet.
4. **Fine 1:1 detail sweep:** call `sweep_effect` around the best candidate with `crop: {"x": ..., "y": ..., "width": 320, "height": 320}` to inspect edges, grain, hair, or halos at 1:1 pixels.
5. **Commit winner:** call `apply_step` with `{"session_id": "s1", "variant_id": "V2"}` (instant, zero recomputation). Repeat steps 3–5 for additional effects.
6. **Verify:** call `inspect_compare` (`mode: "split"` or `"side_by_side"`) against `"original"` or `"previous"`.
7. **Export + recipe:** call `export_image` with `output_path` and `recipe_path` so the exact edit chain can be replayed deterministically later with `vpaint --headless --recipe chain.json`.

## Example: AI background-removal model sweep

Compare installed matting models side by side on a transparency checkerboard in a single tool call:

```json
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
```

If one model is not installed locally, its tile renders as `ERROR` with the actionable reason while the installed models still render normally in the same contact sheet.
