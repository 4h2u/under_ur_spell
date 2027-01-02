# Selection Tools

4nd3r_4r_sp3ll selections are 8-bit coverage masks. Soft edges, feathering,
mask editing and AI selection all feed the same `doc.selection()` mask, so
effects, fills, Cutout, Layer Mask and MCP operations respect the same result.

## Tools

| Tool | Shortcut | Purpose |
|---|---|---|
| Rectangle Select | `S` | Marquee selection with combined modes and optional corner blur. |
| Ellipse Select | `S` | Anti-aliased ellipse selection. |
| Lasso Select | `S` | Freehand or polygonal lasso, with 45°/90° snapping and smooth-curve mode. |
| Magic Wand | `S` | Colour/tolerance based selection, contiguous or global, optional all-layer sampling. |
| Smart Select | `Alt+S` | AI object selection from prompt points or a box, with optional mask refinement. |
| Move Selection | `M` | Translate the selection mask without changing pixels. |
| AI Work Zone | — | Independent sandbox mask for live MCP co-editing (not the human selection). |

## Combine modes

Every selection tool uses the same `SelectionCombineMode`:

| Mode | Formula |
|---|---|
| Replace | `b` |
| Add | `max(a, b)` |
| Subtract | `a · (255 − b) / 255` |
| Intersect | `a · b / 255` |
| Xor | `a + b − 2 · (a · b / 255)` |

Use the **Selection mode** buttons or modifiers: **Shift = Add**,
**Alt = Subtract**, **Shift+Alt = Intersect**, **Ctrl/Cmd = Xor**. Real changes
are undoable. Smart Select, rectangle, ellipse, lasso, Magic Wand and Refine
Mask Brush share the same causal combine chain, so a stroke cannot reorder or
skip an earlier mode.

## Magic Wand

- The seed colour is the clicked pixel; a pixel matches when its maximum
  per-channel distance, including alpha, is within `Tolerance` (0–255).
- **Contiguous** flood-fills 4-neighbours; turning it off selects all matching
  pixels in the layer.
- **Sample all layers** uses the composite instead of the active layer.
- The tolerance, contiguous and sample-all-layers controls update the
  post-click preview live.
- The Smart Select **Magic Wand** prompt engine is the built-in colour
  fallback; right-click in Smart Select excludes instead of clearing.

## Smart Select (`Alt+S`)

Smart Select turns a click, a box or a paint stroke into an editable selection
mask. It is available as a normal tool and in the live MCP selection tools.

### AI Prompt mode

1. Choose **Prompt → AI Prompt**.
2. Pick a **Prompt** engine:
   - **SAM 2.1 Small (HQ · ~154 MB)** — Apache-2.0 Hiera-Small model for crisp
     edges and detail.
   - **MobileSAM (Fast · ~45 MB)** — compact encoder/decoder alternative.
   - **Magic Wand (Color · Built-in)** — no model download; colour-based.
3. Click = **+ Include**, right-click = **− Exclude**, drag = **box** prompt.
   The **+ Include / − Exclude** toggles are also available in the panel.
4. **Tab** cycles candidate masks when the model returns multiple masks.
   `Undo Pt` removes the last prompt; `Clear (Esc)` cancels the session.
5. **Enter** / `Apply` commits one undo step. Closing or switching tools
   cancels without changing the selection.

The engine dropdown also has **Models…** for the AI Models Manager. If the
chosen AI engine or runtime is not installed, the first click falls back to
Magic Wand at the seed and shows a warning/install banner. **Use Magic Wand**
makes that choice explicit.

### Object Scope

For SAM / MobileSAM engines, **Scope** selects the preferred candidate from
the model's multi-mask output:

- **Auto** — highest predicted-IoU mask.
- **Detail** — smallest mask (parts, accessories, hair strands, eyes).
- **Whole** — largest mask (the complete object or character).

Changing Scope re-decodes the current session using the cached image
embedding, so the result updates live.

### Refinement and safe edges

- **Refine Brush** is shared by the selection tools: paint soft mask additions
  with left-drag and removals with right-drag/Alt; adjust radius and hardness,
  with `[` / `]` for brush size. Refinement is one undoable selection edit.
- **Edge snap** runs a fast Guided Filter to snap coarse model masks onto
  real image edges. The Selection panel also exposes a standalone **Edge Snap**
  action.
- **Clip transparent** multiplies the mask by the active layer alpha so
  transparent pixels can never be selected.
- **Select Subject** runs the chosen Matte model (for example
  `u2net-ncnn`, `u2net`, `isnet-anime` or `birefnet-lite`) for a one-click
  full-subject selection. Install the model from the same panel if missing.

### Quick actions

With a mask or a live Smart Select result:

- **Cutout → Layer** — copy the selected subject to a new layer.
- **Layer Mask** — turn the selection into an active layer mask.
- **Copy Subject** — copy selected subject pixels to the clipboard.
- **Remove BG** — erase the unselected background.
- **Invert** (`Ctrl+I`) — invert coverage, preserving soft edges.

## Feather, grow and transform

- **Feather** applies a separable Gaussian to mask coverage without changing
  pixels; radius 0 is an exact copy.
- **Grow / Shrink / Border / Smooth** refine mask coverage in the Selection
  panel and through `selection_edit`/`set_mask` MCP operations.
- **Edit → Transform Selection…** scales, rotates and transforms the mask
  around the document centre one undo step at a time.
- **Select All / Invert / Deselect** (`Ctrl+A` / `Ctrl+I` / `Esc`) follow the
  normal history rules: no undo entry when nothing actually changes.

## MCP parity

Headless and live MCP selection operations use the same mask implementation:

- `set_mask` / `live_selection` support `segment` and `smart_select` modes
  with `points` (`[x, y]` or `[x, y, label]`, labels 0 = background,
  1 = foreground, 2/3 = box corners), an optional `box [x0, y0, x1, y1]`, and
  an optional candidate `mask_index`. They also support `select_subject`,
  `magic_wand`, geometric selection and mask morphology
  (`grow`, `shrink`, `border`, `smooth`).
- Smart Select uses the installed SAM 2.1 Small or MobileSAM model; Magic
  Wand is the built-in fallback.
- `selection_edit` exposes `extract_cutout`, `clear_masked`, `fill_masked` and
  `move_selection` on the active mask. See [`MCP.md`](MCP.md) for the exact
  argument tables.
