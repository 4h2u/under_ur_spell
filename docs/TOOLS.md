# Tools Reference (37 Tools)

4nd3r_4r_sp3ll includes 37 tools organized into five groups in the Tools panel (`PAINT`, `SELECT`, `SHAPES`, `RETOUCH`, `NAVIGATE`). Most tool modes and sliders are saved automatically in `settings.json`.

All tools respect active selection masks (and, when enabled, layer mask editing for `Brush` and `Eraser`). Hold **Space** at any time to pan the canvas temporarily.

---

## Paint (`PAINT`)

| Tool | Shortcut | Modes & Key Settings |
|---|---|---|
| **Brush** | `B` | Shared brush settings (Radius `1–512 px`, Hardness, Opacity, Spacing, Flow, Airbrush, speed dynamics, Presets), **Symmetry** (`Off`, `Vertical`, `Horizontal`, `Both`, `Radial 2–16`, `Alt+drag` axis handle). Left-click/drag paints primary color; right-click/drag paints secondary color. |
| **Eraser** | `E` | **Brush** mode (brush sliders + Symmetry) or **Magic Eraser** mode (`Tolerance 0–255`, `Contiguous`, `Sample all layers` — erases matching colors to transparent, including proportional alpha reduction on feathered selections). |
| **Pencil** | `P` | Pixel-sharp un-antialiased strokes with `Size 1–32 px` and **Symmetry**. Left-click/drag paints primary color; right-click/drag paints secondary color. |
| **Fill** | `F` | Flood fill with `Tolerance 0–255`, `Contiguous`, `Sample all layers`, and `Aggressive fill`. |
| **Gradient** | `G` | 7 shapes (`Linear`, `Linear Reflected`, `Diamond`, `Radial`, `Conical`, `Spiral Clockwise`, `Spiral Anticlockwise`), `Second color` + Alpha, `Transparency mode`, `Reverse` button, live canvas preview, and `Shift` 15° angle snap. See [`GRADIENT.md`](GRADIENT.md). |
| **Clone Stamp** | `L` | `Alt+click`/`Alt+drag` sets source; `Aligned` (keeps offset across strokes), `Sample all layers`, and brush radius/hardness/opacity/spacing/flow. See [`CLONE-STAMP.md`](CLONE-STAMP.md). |
| **Recolor** | `R` | Replaces pixels matching `Target color` (RGB + Alpha sliders) within `Tolerance 0–255` with the primary color while preserving destination alpha; live post-stroke slider replay. |
| **Eyedropper** | `K` | `Sample size` (`1×1`, `3×3`, `5×5`), `Sample all layers`. Left-click/drag sets primary color; right-click/drag sets secondary color. |

---

## Select (`SELECT`)

| Tool | Shortcut | Modes & Key Settings |
|---|---|---|
| **Rectangle Select** | `S` (group) | 5 combine modes (`Replace`, `Add`/`Shift`, `Subtract`/`Alt`, `Intersect`/`Shift+Alt`, `XOR`/`Ctrl`), selection `Blur…`, Content-Aware Fill (`Sample radius`, `Patch size`, `Seed`, `Blend`). |
| **Ellipse Select** | `S` (group) | Same as Rectangle Select with anti-aliased ellipse preview and mask. |
| **Lasso Select** | `S` (group) | **Freehand** or **Polygonal** (`Line: Straight / Smooth curve` + `Smoothness`, `Angle: Free / 45° / 90° (Ortho)`). Click vertex 0, double-click, or press `Enter` to close; `Backspace`/right-click undoes last point. |
| **Magic Wand** | `S` (group) | `Tolerance 0–255`, `Contiguous`, `Sample all layers`, live post-click preview adjustment. |
| **Smart Select** | `Alt+S` | **AI Prompt** (click = include, right-click = exclude, drag = box) or **Refine Brush** (paint soft mask additions/removals). Prompt engines: **SAM 2.1 Small (HQ, ~154 MB)**, **MobileSAM (Fast, ~45 MB)**, or built-in **Magic Wand**. Includes object **Scope** (`Auto` / `Detail` / `Whole`), **Edge snap**, **Clip transparent**, **Undo Pt**, **Tab** mask-candidate cycling, **Enter** apply, **Esc** cancel, **Select Subject** via installed matte models, and **Cutout → Layer / Layer Mask / Copy Subject / Remove BG** quick actions. Falls back to Magic Wand with a notice when the chosen AI model/runtime is missing. |
| **Move Selection** | `M` (group) | Translates the active selection mask without modifying pixels. See [`MOVE-SELECTION.md`](MOVE-SELECTION.md). |
| **AI Work Zone** | — | Independent Live-MCP sandbox mask (`Rect`, `Ellipse`, `Lasso` with **Freehand** or **Polygonal** mode), 5 combine modes, `From Selection`, `Invert`, `Clear`, clickable canvas `×` badge, and `Lock AI to Active Layer`. |

See [`SELECTION-TOOLS.md`](SELECTION-TOOLS.md) for selection workflows and modifiers.

---

## Shapes & Text (`SHAPES`)

All drag shapes support `Filled`, `Outline`, and `Filled + Outline` (primary fill + secondary outline), `Outline width (1–64 px)`, `Shift` constraints (square, circle, 45° line), live floating transform handles, and `Enter` / click-outside commit. See [`SHAPES-TEXT.md`](SHAPES-TEXT.md).

| Tool | Shortcut | Modes & Key Settings |
|---|---|---|
| **Line** | `O` (group) | `Style`, `Outline width`, `Arrowhead` (`None`, `End`, `Both`), `Arrow size (0.5–3.0)`. |
| **Curve** | `O` (group) | `Style`, `Outline width`, `Curvature (-2.0..2.0)`, `Arrowhead` (`None`, `End`, `Both`), `Arrow size (0.5–3.0)`. |
| **Rectangle** | `O` (group) | `Style`, `Outline width`, `Shift` for 1:1 square. |
| **Rounded Rect** | `O` (group) | `Style`, `Outline width`, `Corner radius (0–256 px)`, `Shift` for 1:1 square. |
| **Ellipse** | `O` (group) | `Style`, `Outline width`, `Shift` for 1:1 circle. |
| **Polygon / Star** | `O` (group) | `Style`, `Outline width`, `Sides (3–16)`, `Inner radius (0.15–1.0)` with `Polygon` & `Star` presets, `Shift` for 1:1 aspect. |
| **Freeform Shape** | `O` (group) | Click-to-place polygon with `Line: Straight / Smooth curve` + `Smoothness`, `Angle: Free / 45° / 90°` (+ `Shift`), `Undo last point` (`Backspace`/right-click), click vertex 0 or `Enter` to close. |
| **Text** | `T` | Font family, Size, Color + Alpha, Bold, Italic, Left/Center/Right alignment in both sidebar and floating text dialog, with live transform handles. |
| **Path / Text on path** | — | Multi-point path with `Style`, `Line: Straight / Smooth curve` + `Smoothness`, `Angle: Free / 45° / 90°`, `Close path`, `Stroke width`, `Draw path stroke`, `Arrowhead` + `Arrow size`, plus text along path (`Font`, `Bold`, `Italic`, `Text size`, `Text offset`). |

---

## Retouch (`RETOUCH`)

| Tool | Shortcut | Modes & Key Settings |
|---|---|---|
| **Smudge** | `N` | Brush sliders + dedicated `Strength (0.05–1.0)` + **Symmetry**. |
| **Blur** | `J` | Brush sliders + dedicated `Strength (0.05–1.0)` + **Symmetry**. |
| **Sharpen** | `A` | Brush sliders + dedicated `Strength (0.05–1.0)` + **Symmetry**. |
| **Dodge** | `D` | Brush sliders + `Range` (`Shadows`, `Midtones`, `Highlights`) + `Exposure (0.05–1.0)` + **Symmetry**. |
| **Burn** | `Q` | Brush sliders + `Range` (`Shadows`, `Midtones`, `Highlights`) + `Exposure (0.05–1.0)` + **Symmetry**. |
| **Sponge** | — | Brush sliders + `Mode` (`Saturate`, `Desaturate`) + `Strength (0.05–1.0)` + **Symmetry**. |
| **Healing** | — | **Manual (`Alt+Click`)** with `Aligned` & `Sample all layers`, or **Spot (Auto)** 1-click ring repair; `Healing strength (0.0–1.0)` + brush sliders. |
| **Liquify** | — | `Mode` (`Push`, `Twirl`, `Pinch`), `Brush size (1–512 px)`, `Strength`, `Hardness` (respects active selection masks). |

---

## Navigate (`NAVIGATE`)

| Tool | Shortcut | Modes & Key Settings |
|---|---|---|
| **Move** | `M` (group) | Moves active bitmap layer, or enters Free Transform (`Shear X/Y`, `Perspective`, `Nearest-neighbor`, `Snap to pixels`, `Center`, `Reset`) when a selection is active. |
| **Crop** | `C` | Interactive crop frame with 8 resize handles, Rule-of-Thirds overlay, `Aspect ratio` (`Free`, `1:1`, `4:3`, `16:9`, `3:2`, `Original`), `Enter`/double-click to apply, `Esc` to cancel. |
| **Zoom** | `Z` | Left-click zooms in (`1.25×`), drag draws a marquee zoom rectangle, right-click zooms out (`0.8×`). |
| **Pan** | `H` | Drag pans the canvas (also available in any tool via middle-drag or holding **Space**). |
| **Measure** | — | Distance & angle measurement (`px` / `cm`), `Angle snap (0–90°)`, `Show guides`, `Snap to guides`, `Guide color`, `Clear guides`. See [`GRID-RULERS.md`](GRID-RULERS.md). |

---

Looking for filters and AI tools? See [`EFFECTS.md`](EFFECTS.md) (138 classical effects + **Favorites**, **Glitch Chains** & AI effects), [`SELECTION-TOOLS.md`](SELECTION-TOOLS.md) (Smart Select, masks, refinement and MCP parity), and [`HEADLESS.md`](HEADLESS.md) (CLI/Workchain effect schemas).
