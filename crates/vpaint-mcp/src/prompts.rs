//! MCP `prompts/list` and `prompts/get` support.
//!
//! Exposes 4 built-in Vision-LLM starter prompts plus every user-saved
//! Workchain from [`vpaint_headless::default_workflows_dir()`] as
//! `workflow:<id>`.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};
use vpaint_headless::{Workflow, default_workflows_dir, list_workflows, load_workflow};

const WORKFLOW_PREFIX: &str = "workflow:";

fn standard_io_args() -> Value {
    json!([
        {
            "name": "input_path",
            "description": "Optional path to the source image or folder.",
            "required": false
        },
        {
            "name": "output_path",
            "description": "Optional destination image path or output folder.",
            "required": false
        }
    ])
}

/// Returns all available prompts: 4 built-in starters + dynamic `workflow:<id>` entries.
pub fn list_prompts() -> Vec<Value> {
    let dir = default_workflows_dir();
    list_prompts_in_dir(dir.as_deref())
}

/// Testable variant of [`list_prompts`] using an explicit workflows directory.
pub fn list_prompts_in_dir(workflows_dir: Option<&Path>) -> Vec<Value> {
    let mut prompts = vec![
        json!({
            "name": "anime_upscale_and_cutout",
            "description": "Upscale an anime or illustration image with AI super-resolution, cut out the subject with clean alpha edges, and inspect on a checkerboard before exporting.",
            "arguments": standard_io_args()
        }),
        json!({
            "name": "portrait_background_blur",
            "description": "Isolate a portrait subject via AI matting or soft mask, apply natural selective background blur via contact-sheet sweep, and verify with a split comparison.",
            "arguments": standard_io_args()
        }),
        json!({
            "name": "stylize_explore",
            "description": "Visually explore artistic stylize, retro, dither, or glitch looks using preview_gallery and sweep_effect contact sheets before committing a winner.",
            "arguments": standard_io_args()
        }),
        json!({
            "name": "product_clean_background",
            "description": "Cut out a product photo, inspect cutout fringes at 1:1 on a checkerboard, composite over a clean studio backdrop, and balance contrast/sharpness.",
            "arguments": standard_io_args()
        }),
    ];

    if let Some(dir) = workflows_dir {
        for wf in list_workflows(dir) {
            let desc = if wf.description.trim().is_empty() {
                format!(
                    "User Workchain \"{}\" ({} step{})",
                    wf.name,
                    wf.effects.len(),
                    if wf.effects.len() == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "{} — {} ({} step{})",
                    wf.name,
                    wf.description.trim(),
                    wf.effects.len(),
                    if wf.effects.len() == 1 { "" } else { "s" }
                )
            };
            prompts.push(json!({
                "name": format!("{WORKFLOW_PREFIX}{}", wf.id),
                "description": desc,
                "arguments": standard_io_args()
            }));
        }
    }

    prompts
}

/// Resolves a prompt by name (`prompts/get`) and renders its instruction messages.
pub fn get_prompt(name: &str, arguments: &HashMap<String, String>) -> Result<Value, String> {
    let dir = default_workflows_dir();
    get_prompt_in_dir(name, arguments, dir.as_deref())
}

/// Testable variant of [`get_prompt`] using an explicit workflows directory.
pub fn get_prompt_in_dir(
    name: &str,
    arguments: &HashMap<String, String>,
    workflows_dir: Option<&Path>,
) -> Result<Value, String> {
    let input_path = arguments
        .get("input_path")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());
    let output_path = arguments
        .get("output_path")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty());

    let io_header = format_io_header(input_path, output_path);

    if let Some(id) = name.strip_prefix(WORKFLOW_PREFIX) {
        let dir = workflows_dir.ok_or_else(|| {
            "cannot locate user workflows directory (set VPAINT_WORKFLOWS_DIR or HOME)".to_owned()
        })?;
        let wf = load_workflow(dir, id)?;
        return Ok(render_workflow_prompt(&wf, &io_header));
    }

    let (description, body) = match name {
        "anime_upscale_and_cutout" => (
            "Upscale an anime/illustration image and cut out the subject with clean alpha edges.",
            format!(
                "{io_header}Goal: Upscale the anime/illustration image and produce a clean transparent cutout.\n\n\
                 Step-by-step plan using Vulkan Paint MCP tools:\n\
                 1. Call `list_effects` with `query: \"upscale\"` and `query: \"matte\"` to verify which AI models are installed (e.g. `realesrgan-x4plus-anime`, `isnet-anime`, `birefnet-lite`).\n\
                 2. Call `session_open` on the input image (`grid_overlay: true` if you need coordinates) to inspect resolution and metrics.\n\
                 3. Upscale: call `sweep_effect` with installed anime upscale model(s) (e.g. `{{\"ai\": {{\"effect\": \"upscale\", \"model\": \"realesrgan-x4plus-anime\"}}}}`) and optionally a 1:1 `crop` around fine linework, then commit the cleanest result with `apply_step(variant_id)`.\n\
                 4. Cutout: call `sweep_effect` with installed matting models (`isnet-anime`, `birefnet-lite`, `u2net-ncnn`) and `checkerboard: \"always\"` so edge fringes are immediately visible. Commit the cleanest cutout via `apply_step(variant_id)`.\n\
                 5. Optional polish: if edges look soft, sweep mild `sharpen` or `unsharp_mask` variants.\n\
                 6. Verify with `inspect_compare(mode: \"side_by_side\", against: \"original\", checkerboard: \"always\")`.\n\
                 7. Export as PNG (preserving alpha) with `export_image` (and optional `recipe_path`)."
            ),
        ),
        "portrait_background_blur" => (
            "Isolate a portrait subject and apply natural selective background blur.",
            format!(
                "{io_header}Goal: Keep the portrait subject crisp while applying a natural, smooth background blur.\n\n\
                 Step-by-step plan using Vulkan Paint MCP tools:\n\
                 1. Call `session_open` with `grid_overlay: true` to inspect framing and subject bounds.\n\
                 2. Call `list_effects` with `query: \"depth\"` and `query: \"matte\"` to check installed AI models.\n\
                 3. Fast path (if a depth model is installed): call `sweep_effect` with `{{\"ai\": {{\"effect\": \"depth\", \"params\": {{\"bokeh\": true, \"depth_blur\": 8.0}}}}}}` across 2–3 blur strengths.\n\
                 4. Mask path (works with classical blur too): create a soft subject-protection mask via `set_mask` (`ellipse` / `radial_gradient` with `invert: true` and `feather: 24.0`, or after matting use `from_alpha` with `invert: true`).\n\
                 5. Call `sweep_effect` with 3–4 `gaussian_blur` radii (e.g. `4.0`, `8.0`, `14.0`, `20.0`) — the active mask protects the subject automatically.\n\
                 6. Commit the best tile with `apply_step(variant_id)`, verify with `inspect_compare(mode: \"split\", against: \"original\")`, and save with `export_image`."
            ),
        ),
        "stylize_explore" => (
            "Visually explore artistic stylize, retro, dither, or glitch looks.",
            format!(
                "{io_header}Goal: Explore distinct artistic looks on the image and refine the best direction.\n\n\
                 Step-by-step plan using Vulkan Paint MCP tools:\n\
                 1. Call `session_open` on the input image and optionally `sample_colors` to inspect the existing palette and luminance histogram.\n\
                 2. Call `preview_gallery` with `session_id` and a category (`\"stylize\"`, `\"retro\"`, `\"dither\"`, `\"color\"`, `\"distort\"`, `\"glitch\"`, or `\"blur\"`) to preview curated presets in one labeled contact sheet.\n\
                 3. Commit a favorite preset immediately via `apply_step(variant_id)` (zero recompute), OR call `sweep_effect` with 3–6 fine-tuned parameter variants around your chosen effect.\n\
                 4. Optionally stack a finishing pass (e.g. `vignette`, `brightness_contrast`, `grain`, or `split_tone`) via another `sweep_effect` + `apply_step`.\n\
                 5. Verify with `inspect_compare(mode: \"side_by_side\", against: \"original\")` and export with `export_image` (including `recipe_path` to save the reusable effect chain)."
            ),
        ),
        "product_clean_background" => (
            "Cut out a product photo and place it on a clean studio backdrop.",
            format!(
                "{io_header}Goal: Produce a crisp e-commerce / studio product shot on a clean background.\n\n\
                 Step-by-step plan using Vulkan Paint MCP tools:\n\
                 1. Call `session_open` with `grid_overlay: true` and `sample_colors` to inspect lighting and background colors.\n\
                 2. Cut out the product: call `sweep_effect` with installed AI matting models (`birefnet-lite`, `u2net-ncnn`, `isnet-anime`) and `checkerboard: \"always\"`. Commit the cleanest cutout via `apply_step(variant_id)`.\n\
                 3. Inspect edge quality with `inspect_compare(checkerboard: \"always\")` (use a 1:1 `crop` around product edges if needed).\n\
                 4. Place a clean backdrop UNDER the cutout using `composite` with `placement: \"under\"` and either a solid studio `color` (e.g. `[248, 248, 250, 255]`) or `overlay_path`.\n\
                 5. Optionally balance exposure/punch with `sweep_effect` (`brightness_contrast`, `vibrance`, or `sharpen`) and commit the best variant.\n\
                 6. Optionally pad or resize to target marketplace dimensions using `transform` (`pad` / `resize`), verify with `inspect_compare`, and save with `export_image`."
            ),
        ),
        other => return Err(format!("unknown prompt `{other}`")),
    };

    Ok(json!({
        "description": description,
        "messages": [
            {
                "role": "user",
                "content": {
                    "type": "text",
                    "text": body
                }
            }
        ]
    }))
}

fn format_io_header(input_path: Option<&str>, output_path: Option<&str>) -> String {
    let mut lines = Vec::new();
    if let Some(inp) = input_path {
        lines.push(format!("Input: `{inp}`"));
    }
    if let Some(out) = output_path {
        lines.push(format!("Output: `{out}`"));
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n\n", lines.join("\n"))
    }
}

fn render_workflow_prompt(wf: &Workflow, io_header: &str) -> Value {
    let steps_text: String = wf
        .effects
        .iter()
        .enumerate()
        .map(|(i, step)| format!("{}. `{}`", i + 1, step))
        .collect::<Vec<_>>()
        .join("\n");

    let desc_line = if wf.description.trim().is_empty() {
        String::new()
    } else {
        format!("Description: {}\n", wf.description.trim())
    };

    let text = format!(
        "{io_header}Execute saved Vulkan Paint Workchain **{}** (`id: {}`).\n\
         {desc_line}\n\
         Ordered steps ({}):\n\
         {steps_text}\n\n\
         How to execute:\n\
         - **Batch folder or multiple files:** call `batch_apply` with `\"workflow\": \"{}\"` plus `input_dir` (or `inputs`) and `output_dir`.\n\
         - **Single image with visual inspection:** call `session_open`, apply each step in order via `apply_step` (or preview tweaks with `sweep_effect`), verify with `inspect_compare`, and save with `export_image`.",
        wf.name,
        wf.id,
        wf.effects.len(),
        wf.id,
    );

    let description = if wf.description.trim().is_empty() {
        format!("Run saved Workchain \"{}\" ({})", wf.name, wf.id)
    } else {
        wf.description.clone()
    };

    json!({
        "description": description,
        "messages": [
            {
                "role": "user",
                "content": {
                    "type": "text",
                    "text": text
                }
            }
        ]
    })
}
