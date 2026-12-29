//! Additional local AI sidecar effects:
//! - AI Super-Resolution (Real-ESRGAN 2×/4×)
//! - AI Smart Select (MobileSAM encoder + decoder)
//! - AI Line-Art Extraction (Anime/Manga)
//! - AI Depth & Bokeh (Depth-Anything V2)
//! - AI Neural Deblur (NAFNet)
//! - AI Face Restore (GFPGAN v1.4)
//! - AI Frame Interpolation (RIFE v4.9)
//!
//! All effects execute the external `ai-sidecar` binary installed via the Model
//! Installer dialog; `vpaint-ai-sidecar` is never linked into the editor. The
//! argv building and process handling live in `vpaint_ai::invoke`, shared with
//! `vpaint --headless`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use vpaint_core::ai_models::AiTask;
use vpaint_core::surface::ResampleFilter;
use vpaint_core::{AiUpscaleError, AiUpscaleScope, AiUpscaleSpec, Document, Point, Rgba8, Surface};

use crate::app::{AnimationFrame, EditorApp};

#[derive(Clone)]
pub(crate) struct AiExtraState {
    pub(crate) superres_model_id: String,
    pub(crate) lineart_model_id: String,
    pub(crate) depth_model_id: String,
    pub(crate) deblur_model_id: String,
    pub(crate) face_model_id: String,
    pub(crate) interp_model_id: String,
    pub(crate) superres_scope: AiUpscaleScope,
    pub(crate) sam_points: Vec<(i32, i32, bool)>,
    pub(crate) sam_preview: Option<egui::TextureHandle>,
    pub(crate) sam_preview_layer_key: u64,
    pub(crate) lineart_as_new_layer: bool,
    pub(crate) depth_bokeh_mode: bool,
    pub(crate) depth_focus: f32,
    pub(crate) depth_blur: f32,
    pub(crate) depth_as_new_layer: bool,
    pub(crate) face_blend: f32,
    pub(crate) interp_timestep: f32,
    pub(crate) interp_all_frames: bool,
    pub(crate) superres_model: String,
    pub(crate) sam_encoder: String,
    pub(crate) sam_decoder: String,
    pub(crate) lineart_model: String,
    pub(crate) depth_model: String,
    pub(crate) deblur_model: String,
    pub(crate) face_model: String,
    pub(crate) interp_model: String,
}

impl Default for AiExtraState {
    fn default() -> Self {
        Self {
            superres_model_id: String::new(),
            lineart_model_id: String::new(),
            depth_model_id: String::new(),
            deblur_model_id: String::new(),
            face_model_id: String::new(),
            interp_model_id: String::new(),
            superres_scope: AiUpscaleScope::Document,
            sam_points: Vec::new(),
            sam_preview: None,
            sam_preview_layer_key: 0,
            lineart_as_new_layer: true,
            depth_bokeh_mode: false,
            depth_focus: 0.5,
            depth_blur: 8.0,
            depth_as_new_layer: true,
            face_blend: 1.0,
            interp_timestep: 0.5,
            interp_all_frames: false,
            superres_model: String::new(),
            sam_encoder: String::new(),
            sam_decoder: String::new(),
            lineart_model: String::new(),
            depth_model: String::new(),
            deblur_model: String::new(),
            face_model: String::new(),
            interp_model: String::new(),
        }
    }
}

#[cfg(test)]
pub(crate) use vpaint_ai::invoke::{ExtraSidecarArgs, sidecar_args_extra};
pub(crate) use vpaint_ai::invoke::{
    blend_surfaces, format_sam_points, infer_upscale_factor,
    mask_surface_to_selection as sam_mask_to_selection,
};

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_extra_sidecar(
    program: &str,
    effect: &str,
    model: &str,
    device: &str,
    source: &Surface,
    source2: Option<&Surface>,
    scale: Option<u32>,
    decoder: Option<&Path>,
    points: Option<&str>,
    depth_blur: Option<f32>,
    focus: Option<f32>,
    timestep: Option<f32>,
    timeout: Duration,
) -> Result<Surface, String> {
    let mut job =
        vpaint_ai::invoke::SidecarJob::new(program, effect, model, device, source, timeout);
    job.source2 = source2;
    job.scale = scale;
    job.decoder = decoder;
    job.points = points;
    job.depth_blur = depth_blur;
    job.focus = focus;
    job.timestep = timestep;
    vpaint_ai::invoke::run_sidecar_job(&job)
}

fn layer_preview_key(surface: &Surface) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, byte: u8| {
        *h ^= byte as u64;
        *h = h.wrapping_mul(0x0100_0000_01b3);
    };
    for b in surface.width().to_le_bytes() {
        mix(&mut hash, b);
    }
    for b in surface.height().to_le_bytes() {
        mix(&mut hash, b);
    }
    let pixels = surface.pixels();
    let step = (pixels.len() / 256).max(1);
    for px in pixels.iter().step_by(step) {
        mix(&mut hash, px.r);
        mix(&mut hash, px.g);
        mix(&mut hash, px.b);
        mix(&mut hash, px.a);
    }
    hash
}

fn surface_to_color_image(surface: &Surface, max_edge: u32) -> (egui::ColorImage, [f32; 2]) {
    let src_w = surface.width().max(1);
    let src_h = surface.height().max(1);
    let longest = src_w.max(src_h) as f32;
    let scale = if longest > max_edge as f32 {
        max_edge as f32 / longest
    } else {
        1.0
    };
    let dst_w = ((src_w as f32 * scale).round() as u32).clamp(1, max_edge);
    let dst_h = ((src_h as f32 * scale).round() as u32).clamp(1, max_edge);
    let thumb = if dst_w == src_w && dst_h == src_h {
        surface.clone()
    } else {
        surface.resampled(dst_w, dst_h, ResampleFilter::Bilinear)
    };
    let mut rgba = Vec::with_capacity((dst_w * dst_h * 4) as usize);
    for px in thumb.pixels() {
        rgba.push(px.r);
        rgba.push(px.g);
        rgba.push(px.b);
        rgba.push(px.a);
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([dst_w as usize, dst_h as usize], &rgba);
    (image, [dst_w as f32, dst_h as f32])
}

fn device_selector(ui: &mut egui::Ui, device: &mut String) {
    ui.horizontal(|ui| {
        ui.label("Device:");
        crate::theme::selectable_value(ui, device, "auto".to_owned(), "Auto");
        crate::theme::selectable_value(ui, device, "gpu".to_owned(), "GPU (Vulkan)");
        crate::theme::selectable_value(ui, device, "cpu".to_owned(), "CPU");
    });
}

fn not_installed_warning(ui: &mut egui::Ui, label: &str) {
    ui.colored_label(
        egui::Color32::from_rgb(200, 140, 40),
        format!("{label} runtime + model pack is not installed yet."),
    );
    ui.label("Open Model Installer and install the pack; then come back here.");
}

fn dialog_footer(
    ui: &mut egui::Ui,
    ready: bool,
    apply_label: &str,
    open_models: &mut bool,
) -> (bool, bool) {
    if ui
        .add_enabled(ready, crate::theme::CornerButton::new(apply_label))
        .clicked()
    {
        return (true, false);
    }
    ui.horizontal(|ui| {
        if crate::theme::button(ui, "Model Installer…").clicked() {
            *open_models = true;
        }
        if crate::theme::button(ui, "Cancel").clicked() {
            return (false, true);
        }
        (false, false)
    })
    .inner
}

impl EditorApp {
    pub(crate) fn open_ai_superres_dialog(&mut self) {
        self.show_ai_superres_dialog = true;
    }

    pub(crate) fn open_ai_sam_dialog(&mut self) {
        self.ai_extra_state.sam_preview = None;
        self.ai_extra_state.sam_preview_layer_key = 0;
        self.show_ai_sam_dialog = true;
    }

    // --------------------------------------------------------- Dialogs

    pub(crate) fn ai_superres_dialog(&mut self, ctx: &egui::Context) {
        let mut open_models = false;
        let mut resolved: Option<(String, PathBuf, PathBuf)> = None;
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "AI Super-Resolution (Real-ESRGAN)",
            "vpaint_ai_superres_dialog",
            |ui| {
                ui.label(format!(
                    "Document: {}×{}",
                    self.doc.width(),
                    self.doc.height()
                ));
                ui.separator();
                ui.label("Upscales the image using Real-ESRGAN via the local AI sidecar.");
                let current = self.ai_extra_state.superres_model_id.clone();
                let picker = self.ai_model_picker_ui(ui, AiTask::Upscale, "Real-ESRGAN", &current);
                self.ai_extra_state.superres_model_id = picker.selected_id;
                let mut size_ok = true;
                if let Some((ref id, _, ref model)) = picker.ready_model {
                    let factor = infer_upscale_factor(id, model);
                    self.ai_extra_state.superres_model = model.display().to_string();
                    match vpaint_core::ai_upscale_output_size(
                        self.doc.width(),
                        self.doc.height(),
                        factor,
                    ) {
                        Ok((out_w, out_h)) => {
                            ui.label(format!("Scale: {factor}× → {out_w}×{out_h}"));
                        }
                        Err(err) => {
                            size_ok = false;
                            ui.colored_label(egui::Color32::from_rgb(200, 80, 60), err.to_string());
                        }
                    }
                } else if self.ai_extra_state.superres_model_id.is_empty() {
                    self.ai_extra_state.superres_model.clear();
                }
                resolved = picker.ready_model;
                ui.horizontal(|ui| {
                    ui.label("Apply to:");
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_extra_state.superres_scope,
                        AiUpscaleScope::Document,
                        "Document",
                    );
                    crate::theme::selectable_value(
                        ui,
                        &mut self.ai_extra_state.superres_scope,
                        AiUpscaleScope::ActiveLayer,
                        "Active layer",
                    );
                });
                let group_blocked = self.ai_extra_state.superres_scope
                    == AiUpscaleScope::ActiveLayer
                    && self.doc.active_layer().is_group();
                if group_blocked {
                    ui.colored_label(
                        egui::Color32::from_rgb(200, 80, 60),
                        "Active layer is a group. Pick a bitmap layer, or upscale the document.",
                    );
                }
                ui.label(
                    egui::RichText::new(
                        "Note: Super-Resolution resizes the document canvas. Undo restores the previous size.",
                    )
                    .weak()
                    .small(),
                );
                let ready = resolved.is_some() && size_ok && !group_blocked;
                device_selector(ui, &mut self.ai_tool_state.device);
                dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_superres_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Upscale));
        } else if apply {
            self.show_ai_superres_dialog = false;
            if let Some((id, runtime, model)) = resolved {
                let factor = infer_upscale_factor(&id, &model);
                self.apply_ai_superres_with(
                    &runtime.display().to_string(),
                    &model.display().to_string(),
                    factor,
                );
            }
        } else if close {
            self.show_ai_superres_dialog = false;
        }
    }

    pub(crate) fn ai_sam_dialog(&mut self, ctx: &egui::Context) {
        let resolved = self.cached_sam_triple();
        if let Some((_, ref enc, ref dec)) = resolved {
            self.ai_extra_state.sam_encoder = enc.display().to_string();
            self.ai_extra_state.sam_decoder = dec.display().to_string();
        } else {
            self.ai_extra_state.sam_encoder.clear();
            self.ai_extra_state.sam_decoder.clear();
        }
        let active_surface = self.doc.active_layer().surface.clone();
        let src_w = active_surface.width().max(1);
        let src_h = active_surface.height().max(1);
        let key = layer_preview_key(&active_surface);
        if self.ai_extra_state.sam_preview.is_none()
            || self.ai_extra_state.sam_preview_layer_key != key
        {
            let (image, _) = surface_to_color_image(&active_surface, 360);
            self.ai_extra_state.sam_preview =
                Some(ctx.load_texture("vpaint_sam_preview", image, egui::TextureOptions::LINEAR));
            self.ai_extra_state.sam_preview_layer_key = key;
        }

        let mut open_models = false;
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "AI Smart Select (SAM)",
            "vpaint_ai_sam_dialog",
            |ui| {
                self.effect_layer_caption(ui);
                ui.separator();
                ui.label(
                    "Left-click to add foreground (+) points; right-click to add background (−) points.",
                );
                if let Some(tex) = &self.ai_extra_state.sam_preview {
                    let [tw, th] = tex.size();
                    let display = egui::vec2(tw as f32, th as f32);
                    let (rect, response) = ui.allocate_exact_size(display, egui::Sense::click());
                    ui.painter().image(
                        tex.id(),
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    if let Some(pos) = response.interact_pointer_pos()
                        && rect.contains(pos)
                    {
                        let u = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                        let v = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
                        let px = (u * src_w as f32).floor().clamp(0.0, (src_w - 1) as f32) as i32;
                        let py = (v * src_h as f32).floor().clamp(0.0, (src_h - 1) as f32) as i32;
                        if response.clicked_by(egui::PointerButton::Primary) {
                            self.ai_extra_state.sam_points.push((px, py, true));
                        } else if response.clicked_by(egui::PointerButton::Secondary) {
                            self.ai_extra_state.sam_points.push((px, py, false));
                        }
                    }
                    for &(px, py, fg) in &self.ai_extra_state.sam_points {
                        let cx = rect.left() + (px as f32 + 0.5) / src_w as f32 * rect.width();
                        let cy = rect.top() + (py as f32 + 0.5) / src_h as f32 * rect.height();
                        let color = if fg {
                            egui::Color32::from_rgb(40, 210, 90)
                        } else {
                            egui::Color32::from_rgb(230, 60, 60)
                        };
                        ui.painter().circle_filled(egui::pos2(cx, cy), 6.0, color);
                        ui.painter().circle_stroke(
                            egui::pos2(cx, cy),
                            6.0,
                            egui::Stroke::new(1.5_f32, egui::Color32::WHITE),
                        );
                    }
                }
                ui.horizontal(|ui| {
                    ui.label(format!("Points: {}", self.ai_extra_state.sam_points.len()));
                    if crate::theme::button(ui, "Clear Points").clicked() {
                        self.ai_extra_state.sam_points.clear();
                    }
                });
                let runtime_outdated = if let Some((ref runtime, ref enc, ref dec)) = resolved {
                    ui.label(egui::RichText::new("Active model: MobileSAM").strong());
                    ui.label(
                        egui::RichText::new(
                            "Click foreground and background points to create a smart selection.",
                        )
                        .small(),
                    );
                    let outdated = self.ai_runtime_outdated_ui(ui, "ai-sidecar");
                    egui::CollapsingHeader::new("Details")
                        .id_salt("vpaint_ai_sam_details")
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.label(format!("Runtime: {}", runtime.display()));
                            ui.label(format!("Encoder: {}", enc.display()));
                            ui.label(format!("Decoder: {}", dec.display()));
                        });
                    outdated
                } else {
                    not_installed_warning(ui, "Smart Select (MobileSAM)");
                    self.ai_recommended_install_ui(ui, AiTask::Segment, "Smart Select (MobileSAM)");
                    false
                };
                self.ai_install_progress_ui(ui);
                let ready = resolved.is_some()
                    && !runtime_outdated
                    && !self.ai_extra_state.sam_points.is_empty();
                device_selector(ui, &mut self.ai_tool_state.device);
                dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_sam_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Segment));
        } else if apply {
            self.show_ai_sam_dialog = false;
            if let Some((runtime, enc, dec)) = resolved {
                self.apply_ai_sam_with(
                    &runtime.display().to_string(),
                    &enc.display().to_string(),
                    &dec,
                );
            }
        } else if close {
            self.show_ai_sam_dialog = false;
        }
    }

    pub(crate) fn ai_lineart_dialog(&mut self, ctx: &egui::Context) {
        let mut open_models = false;
        let mut resolved: Option<(String, PathBuf, PathBuf)> = None;
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "AI Line-Art Extraction",
            "vpaint_ai_lineart_dialog",
            |ui| {
                self.effect_layer_caption(ui);
                ui.separator();
                ui.label(
                    "Extracts clean anime/manga line art from the active layer — ideal as input for DACoN coloring.",
                );
                ui.checkbox(
                    &mut self.ai_extra_state.lineart_as_new_layer,
                    "Add as new layer",
                );
                let current = self.ai_extra_state.lineart_model_id.clone();
                let picker =
                    self.ai_model_picker_ui(ui, AiTask::LineArt, "Line-Art Extraction", &current);
                self.ai_extra_state.lineart_model_id = picker.selected_id;
                if let Some((_, _, ref model)) = picker.ready_model {
                    self.ai_extra_state.lineart_model = model.display().to_string();
                } else if self.ai_extra_state.lineart_model_id.is_empty() {
                    self.ai_extra_state.lineart_model.clear();
                }
                resolved = picker.ready_model;
                let ready = resolved.is_some();
                device_selector(ui, &mut self.ai_tool_state.device);
                dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_lineart_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::LineArt));
        } else if apply {
            self.show_ai_lineart_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.apply_ai_lineart_with(
                    &runtime.display().to_string(),
                    &model.display().to_string(),
                );
            }
        } else if close {
            self.show_ai_lineart_dialog = false;
        }
    }

    pub(crate) fn ai_depth_dialog(&mut self, ctx: &egui::Context) {
        let mut open_models = false;
        let mut resolved: Option<(String, PathBuf, PathBuf)> = None;
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "AI Depth / Bokeh",
            "vpaint_ai_depth_dialog",
            |ui| {
                self.effect_layer_caption(ui);
                ui.separator();
                ui.label(
                    "Estimates per-pixel depth using Depth-Anything V2, or applies depth-of-field bokeh blur.",
                );
                ui.checkbox(&mut self.ai_extra_state.depth_bokeh_mode, "Bokeh Blur mode");
                if self.ai_extra_state.depth_bokeh_mode {
                    crate::theme::note_slider(ui.ctx());
                    ui.add(
                        egui::Slider::new(&mut self.ai_extra_state.depth_focus, 0.0..=1.0)
                            .text("Focus depth"),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.ai_extra_state.depth_blur, 0.0..=64.0)
                            .text("Blur radius"),
                    );
                } else {
                    ui.checkbox(
                        &mut self.ai_extra_state.depth_as_new_layer,
                        "Add depth map as new layer",
                    );
                }
                let current = self.ai_extra_state.depth_model_id.clone();
                let picker = self.ai_model_picker_ui(ui, AiTask::Depth, "Depth / Bokeh", &current);
                self.ai_extra_state.depth_model_id = picker.selected_id;
                if let Some((_, _, ref model)) = picker.ready_model {
                    self.ai_extra_state.depth_model = model.display().to_string();
                } else if self.ai_extra_state.depth_model_id.is_empty() {
                    self.ai_extra_state.depth_model.clear();
                }
                resolved = picker.ready_model;
                let ready = resolved.is_some();
                device_selector(ui, &mut self.ai_tool_state.device);
                dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_depth_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Depth));
        } else if apply {
            self.show_ai_depth_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.apply_ai_depth_with(
                    &runtime.display().to_string(),
                    &model.display().to_string(),
                );
            }
        } else if close {
            self.show_ai_depth_dialog = false;
        }
    }

    pub(crate) fn ai_deblur_dialog(&mut self, ctx: &egui::Context) {
        let mut open_models = false;
        let mut resolved: Option<(String, PathBuf, PathBuf)> = None;
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "AI Neural Deblur",
            "vpaint_ai_deblur_dialog",
            |ui| {
                self.effect_layer_caption(ui);
                ui.separator();
                ui.label("Removes motion blur and camera shake using NAFNet.");
                let current = self.ai_extra_state.deblur_model_id.clone();
                let picker = self.ai_model_picker_ui(ui, AiTask::Deblur, "Neural Deblur", &current);
                self.ai_extra_state.deblur_model_id = picker.selected_id;
                if let Some((_, _, ref model)) = picker.ready_model {
                    self.ai_extra_state.deblur_model = model.display().to_string();
                } else if self.ai_extra_state.deblur_model_id.is_empty() {
                    self.ai_extra_state.deblur_model.clear();
                }
                resolved = picker.ready_model;
                let ready = resolved.is_some();
                device_selector(ui, &mut self.ai_tool_state.device);
                dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_deblur_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Deblur));
        } else if apply {
            self.show_ai_deblur_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.apply_ai_deblur_with(
                    &runtime.display().to_string(),
                    &model.display().to_string(),
                );
            }
        } else if close {
            self.show_ai_deblur_dialog = false;
        }
    }

    pub(crate) fn ai_face_dialog(&mut self, ctx: &egui::Context) {
        let mut open_models = false;
        let mut resolved: Option<(String, PathBuf, PathBuf)> = None;
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "AI Face Restore",
            "vpaint_ai_face_dialog",
            |ui| {
                self.effect_layer_caption(ui);
                ui.separator();
                ui.label("Restores degraded or low-resolution portraits using GFPGAN v1.4.");
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.ai_extra_state.face_blend, 0.0..=1.0)
                        .text("Restore strength"),
                );
                let current = self.ai_extra_state.face_model_id.clone();
                let picker =
                    self.ai_model_picker_ui(ui, AiTask::FaceRestore, "Face Restore", &current);
                self.ai_extra_state.face_model_id = picker.selected_id;
                if let Some((_, _, ref model)) = picker.ready_model {
                    self.ai_extra_state.face_model = model.display().to_string();
                } else if self.ai_extra_state.face_model_id.is_empty() {
                    self.ai_extra_state.face_model.clear();
                }
                resolved = picker.ready_model;
                let ready = resolved.is_some();
                device_selector(ui, &mut self.ai_tool_state.device);
                dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_face_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::FaceRestore));
        } else if apply {
            self.show_ai_face_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.apply_ai_face_with(
                    &runtime.display().to_string(),
                    &model.display().to_string(),
                );
            }
        } else if close {
            self.show_ai_face_dialog = false;
        }
    }

    pub(crate) fn ai_interpolate_dialog(&mut self, ctx: &egui::Context) {
        let mut open_models = false;
        let mut resolved: Option<(String, PathBuf, PathBuf)> = None;
        let (apply, close) = crate::effects::effect_dialog_frame(
            ctx,
            "AI Frame Interpolation (RIFE)",
            "vpaint_ai_interpolate_dialog",
            |ui| {
                ui.label(format!("Animation frames: {}", self.animation_frames.len()));
                ui.separator();
                ui.label(
                    "Synthesizes intermediate animation frames between keyframes using RIFE v4.9.",
                );
                if self.animation_frames.len() < 2 {
                    ui.colored_label(
                        egui::Color32::from_rgb(220, 150, 50),
                        "Add at least 2 frames in the Timeline panel first.",
                    );
                    ui.horizontal(|ui| {
                        if !self.show_timeline
                            && crate::theme::button(ui, "Show timeline").clicked()
                        {
                            self.show_timeline = true;
                        }
                        if crate::theme::button(ui, "+ Add animation frame").clicked() {
                            self.add_animation_frame();
                        }
                    });
                }
                ui.checkbox(
                    &mut self.ai_extra_state.interp_all_frames,
                    "Interpolate all frame pairs (2× frame rate)",
                );
                if !self.ai_extra_state.interp_all_frames {
                    crate::theme::note_slider(ui.ctx());
                    ui.add(
                        egui::Slider::new(&mut self.ai_extra_state.interp_timestep, 0.05..=0.95)
                            .text("Timestep"),
                    );
                }
                let current = self.ai_extra_state.interp_model_id.clone();
                let picker = self.ai_model_picker_ui(
                    ui,
                    AiTask::Interpolate,
                    "Frame Interpolation (RIFE)",
                    &current,
                );
                self.ai_extra_state.interp_model_id = picker.selected_id;
                if let Some((_, _, ref model)) = picker.ready_model {
                    self.ai_extra_state.interp_model = model.display().to_string();
                } else if self.ai_extra_state.interp_model_id.is_empty() {
                    self.ai_extra_state.interp_model.clear();
                }
                resolved = picker.ready_model;
                let ready = resolved.is_some() && self.animation_frames.len() >= 2;
                device_selector(ui, &mut self.ai_tool_state.device);
                dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_interpolate_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Interpolate));
        } else if apply {
            self.show_ai_interpolate_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.apply_ai_interpolate_with(
                    &runtime.display().to_string(),
                    &model.display().to_string(),
                );
            }
        } else if close {
            self.show_ai_interpolate_dialog = false;
        }
    }

    // --------------------------------------------------------- Apply methods

    pub(crate) fn apply_ai_superres_with(&mut self, program: &str, model: &str, scale: u32) {
        let factor = if scale == 2 { 2 } else { 4 };
        let scope = self.ai_extra_state.superres_scope;
        if scope == AiUpscaleScope::ActiveLayer && self.active_is_group() {
            self.error = Some("AI Super-Resolution needs a bitmap layer, not a group.".into());
            return;
        }
        let spec = AiUpscaleSpec { factor, scope }.sanitized();
        let before = self.doc.snapshot();
        let mut working = self.doc.clone();
        let device = self.ai_tool_state.device.clone();
        let mut sidecar_err: Option<String> = None;
        let result = working.ai_upscale_with(spec, |surface, f| {
            match run_extra_sidecar(
                program,
                "upscale",
                model,
                &device,
                surface,
                None,
                Some(f),
                None,
                None,
                None,
                None,
                None,
                Duration::from_secs(180),
            ) {
                Ok(out) => Ok(out),
                Err(err) => {
                    sidecar_err = Some(err);
                    Err(AiUpscaleError::Empty)
                }
            }
        });
        if let Some(err) = sidecar_err {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        match result {
            Ok(report) => {
                self.history
                    .begin_transition_labeled(before, "AI Super-Resolution");
                self.doc = working;
                self.ai_zone = self.ai_zone.as_ref().and_then(|z| {
                    if z.width() == report.input_width && z.height() == report.input_height {
                        Some(vpaint_core::ai_upscale::scale_selection(z, factor))
                    } else {
                        None
                    }
                });
                self.dirty = true;
                self.gpu_dirty = true;
                self.fit_pending = true;
                self.clear_partial_upload();
                self.error = None;
                self.status = format!(
                    "AI Super-Resolution {factor}× applied: {}×{} → {}×{}.",
                    report.input_width,
                    report.input_height,
                    report.output_width,
                    report.output_height
                );
            }
            Err(err) => {
                let message = err.to_string();
                self.error = Some(message.clone());
                self.status = message;
            }
        }
    }

    pub(crate) fn apply_ai_sam_with(&mut self, program: &str, encoder: &str, decoder: &Path) {
        if self.active_is_group() {
            self.error = Some("Smart Select needs a bitmap layer, not a group.".into());
            return;
        }
        if self.ai_extra_state.sam_points.is_empty() {
            self.error = Some("Smart Select needs at least one point.".into());
            return;
        }
        let points_str = format_sam_points(&self.ai_extra_state.sam_points);
        let source = self.doc.active_layer().surface.clone();
        let device = self.ai_tool_state.device.clone();
        match run_extra_sidecar(
            program,
            "segment",
            encoder,
            &device,
            &source,
            None,
            None,
            Some(decoder),
            Some(&points_str),
            None,
            None,
            None,
            Duration::from_secs(180),
        ) {
            Ok(mask_surface) => {
                let Some(sel) = sam_mask_to_selection(&mask_surface) else {
                    let msg = "Smart Select returned an invalid mask.".to_owned();
                    self.error = Some(msg.clone());
                    self.status = msg;
                    return;
                };
                if sel.width() != self.doc.width() || sel.height() != self.doc.height() {
                    let msg = "Smart Select mask size did not match the document.".to_owned();
                    self.error = Some(msg.clone());
                    self.status = msg;
                    return;
                }
                let before = self.doc.snapshot();
                self.doc.set_selection(Some(sel));
                self.history
                    .begin_transition_labeled(before, "AI Smart Select");
                self.dirty = true;
                self.gpu_dirty = true;
                self.error = None;
                self.status = format!(
                    "Smart Select applied ({} point(s)).",
                    self.ai_extra_state.sam_points.len()
                );
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.status = err;
            }
        }
    }

    pub(crate) fn apply_ai_lineart_with(&mut self, program: &str, model: &str) {
        if self.active_is_group() {
            self.error = Some("AI Line-Art Extraction needs a bitmap layer.".into());
            return;
        }
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        match run_extra_sidecar(
            program,
            "lineart",
            model,
            &device,
            &source,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Duration::from_secs(180),
        ) {
            Ok(output) => {
                if output.width() != source.width() || output.height() != source.height() {
                    self.error = Some("Line-Art output size did not match the layer.".into());
                    return;
                }
                let before = self.doc.snapshot();
                if self.ai_extra_state.lineart_as_new_layer {
                    self.doc.add_layer("Line Art");
                    self.doc.active_layer_mut().surface = output;
                } else {
                    let Some(masked) =
                        crate::effects::compose_masked_effect(&source, &output, selection.as_ref())
                    else {
                        self.error = Some("Line-Art output size did not match the layer.".into());
                        return;
                    };
                    self.doc.active_layer_mut().surface = masked;
                }
                self.history
                    .begin_transition_labeled(before, "AI Line-Art Extraction");
                self.dirty = true;
                self.gpu_dirty = true;
                self.error = None;
                self.status = "AI Line-Art Extraction applied.".to_owned();
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.status = err;
            }
        }
    }

    pub(crate) fn apply_ai_depth_with(&mut self, program: &str, model: &str) {
        if self.active_is_group() {
            self.error = Some("AI Depth / Bokeh needs a bitmap layer.".into());
            return;
        }
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        let (depth_blur, focus) = if self.ai_extra_state.depth_bokeh_mode {
            (
                Some(self.ai_extra_state.depth_blur.clamp(0.0, 64.0)),
                Some(self.ai_extra_state.depth_focus.clamp(0.0, 1.0)),
            )
        } else {
            (None, None)
        };
        match run_extra_sidecar(
            program,
            "depth",
            model,
            &device,
            &source,
            None,
            None,
            None,
            None,
            depth_blur,
            focus,
            None,
            Duration::from_secs(180),
        ) {
            Ok(output) => {
                if output.width() != source.width() || output.height() != source.height() {
                    self.error = Some("Depth output size did not match the layer.".into());
                    return;
                }
                let before = self.doc.snapshot();
                if !self.ai_extra_state.depth_bokeh_mode && self.ai_extra_state.depth_as_new_layer {
                    self.doc.add_layer("Depth Map");
                    self.doc.active_layer_mut().surface = output;
                } else {
                    let Some(masked) =
                        crate::effects::compose_masked_effect(&source, &output, selection.as_ref())
                    else {
                        self.error = Some("Depth output size did not match the layer.".into());
                        return;
                    };
                    self.doc.active_layer_mut().surface = masked;
                }
                let label = if self.ai_extra_state.depth_bokeh_mode {
                    "AI Depth Bokeh"
                } else {
                    "AI Depth Map"
                };
                self.history.begin_transition_labeled(before, label);
                self.dirty = true;
                self.gpu_dirty = true;
                self.error = None;
                self.status = format!("{label} applied.");
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.status = err;
            }
        }
    }

    pub(crate) fn apply_ai_deblur_with(&mut self, program: &str, model: &str) {
        if self.active_is_group() {
            self.error = Some("AI Neural Deblur needs a bitmap layer.".into());
            return;
        }
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        match run_extra_sidecar(
            program,
            "deblur",
            model,
            &device,
            &source,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Duration::from_secs(180),
        ) {
            Ok(output) => {
                let Some(masked) =
                    crate::effects::compose_masked_effect(&source, &output, selection.as_ref())
                else {
                    self.error = Some("Deblur output size did not match the layer.".into());
                    return;
                };
                let before = self.doc.snapshot();
                self.doc.active_layer_mut().surface = masked;
                self.history
                    .begin_transition_labeled(before, "AI Neural Deblur");
                self.dirty = true;
                self.gpu_dirty = true;
                self.error = None;
                self.status = "AI Neural Deblur applied.".to_owned();
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.status = err;
            }
        }
    }

    pub(crate) fn apply_ai_face_with(&mut self, program: &str, model: &str) {
        if self.active_is_group() {
            self.error = Some("AI Face Restore needs a bitmap layer.".into());
            return;
        }
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        let blend = self.ai_extra_state.face_blend.clamp(0.0, 1.0);
        match run_extra_sidecar(
            program,
            "face-restore",
            model,
            &device,
            &source,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Duration::from_secs(180),
        ) {
            Ok(output) => {
                let Some(blended) = blend_surfaces(&source, &output, blend) else {
                    self.error = Some("Face Restore output size did not match the layer.".into());
                    return;
                };
                let Some(masked) =
                    crate::effects::compose_masked_effect(&source, &blended, selection.as_ref())
                else {
                    self.error = Some("Face Restore output size did not match the layer.".into());
                    return;
                };
                let before = self.doc.snapshot();
                self.doc.active_layer_mut().surface = masked;
                self.history
                    .begin_transition_labeled(before, "AI Face Restore");
                self.dirty = true;
                self.gpu_dirty = true;
                self.error = None;
                self.status = "AI Face Restore applied.".to_owned();
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.status = err;
            }
        }
    }

    pub(crate) fn apply_ai_interpolate_with(&mut self, program: &str, model: &str) {
        if self.animation_frames.len() < 2 {
            let msg = "AI Frame Interpolation needs at least 2 animation frames.".to_owned();
            self.error = Some(msg.clone());
            self.status = msg;
            return;
        }
        if let Some(frame) = self.animation_frames.get_mut(self.animation_index) {
            frame.document = self.doc.clone();
        }
        let device = self.ai_tool_state.device.clone();
        let timestep = self.ai_extra_state.interp_timestep.clamp(0.05, 0.95);
        let default_delay = (1000 / self.animation_fps.max(1)).max(10);

        if self.ai_extra_state.interp_all_frames {
            let mut next_frames = Vec::with_capacity(self.animation_frames.len() * 2 - 1);
            let mut inserted = 0usize;
            for i in 0..self.animation_frames.len() {
                let mut frame_a = self.animation_frames[i].clone();
                if i + 1 < self.animation_frames.len() {
                    let frame_b = &self.animation_frames[i + 1];
                    let surf_a = frame_a.document.composite();
                    let surf_b = frame_b.document.composite();
                    let mid = match run_extra_sidecar(
                        program,
                        "interpolate",
                        model,
                        &device,
                        &surf_a,
                        Some(&surf_b),
                        None,
                        None,
                        None,
                        None,
                        None,
                        Some(0.5),
                        Duration::from_secs(180),
                    ) {
                        Ok(out) => out,
                        Err(err) => {
                            self.error = Some(err.clone());
                            self.status = err;
                            return;
                        }
                    };
                    let half_delay = (frame_a.delay_ms / 2).max(10);
                    frame_a.delay_ms = half_delay;
                    next_frames.push(frame_a);
                    let mut mid_doc = Document::new(mid.width(), mid.height());
                    mid_doc.active_layer_mut().surface = mid;
                    next_frames.push(AnimationFrame {
                        document: mid_doc,
                        delay_ms: half_delay.max(default_delay / 2).max(10),
                    });
                    inserted += 1;
                } else {
                    next_frames.push(frame_a);
                }
            }
            self.animation_frames = next_frames;
            self.animation_index = (self.animation_index * 2).min(self.animation_frames.len() - 1);
            self.doc = self.animation_frames[self.animation_index].document.clone();
            self.dirty = true;
            self.gpu_dirty = true;
            self.error = None;
            self.status = format!(
                "RIFE interpolated {inserted} frame(s) ({} total).",
                self.animation_frames.len()
            );
        } else {
            let pair_start = if self.animation_index + 1 < self.animation_frames.len() {
                self.animation_index
            } else {
                self.animation_index - 1
            };
            let surf_a = self.animation_frames[pair_start].document.composite();
            let surf_b = self.animation_frames[pair_start + 1].document.composite();
            match run_extra_sidecar(
                program,
                "interpolate",
                model,
                &device,
                &surf_a,
                Some(&surf_b),
                None,
                None,
                None,
                None,
                None,
                Some(timestep),
                Duration::from_secs(180),
            ) {
                Ok(mid) => {
                    let half_delay = (self.animation_frames[pair_start].delay_ms / 2).max(10);
                    self.animation_frames[pair_start].delay_ms = half_delay;
                    let mut mid_doc = Document::new(mid.width(), mid.height());
                    mid_doc.active_layer_mut().surface = mid;
                    self.animation_frames.insert(
                        pair_start + 1,
                        AnimationFrame {
                            document: mid_doc,
                            delay_ms: half_delay,
                        },
                    );
                    self.animation_index = pair_start + 1;
                    self.doc = self.animation_frames[self.animation_index].document.clone();
                    self.dirty = true;
                    self.gpu_dirty = true;
                    self.error = None;
                    self.status = format!(
                        "RIFE inserted interpolated frame at {} ({} total).",
                        pair_start + 2,
                        self.animation_frames.len()
                    );
                }
                Err(err) => {
                    self.error = Some(err.clone());
                    self.status = err;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_or_make_copy_script(dir: &Path, name: &str) -> PathBuf {
        let script = dir.join(name);
        std::fs::write(
            &script,
            "#!/bin/sh\ninput=\noutput=\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    --input) input=$2; shift 2;;\n    --output) output=$2; shift 2;;\n    *) shift;;\n  esac\ndone\ncp \"$input\" \"$output\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
        }
        script
    }

    fn release_sidecar_bin() -> Option<PathBuf> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .join("target/release/vpaint-ai-sidecar");
        path.is_file().then_some(path)
    }

    fn has_arg_pair(args: &[String], flag: &str, value: &str) -> bool {
        args.windows(2).any(|w| w[0] == flag && w[1] == value)
    }

    #[test]
    fn sidecar_args_extra_builds_expected_flags_for_all_seven_effects() {
        let input = Path::new("/tmp/in.png");
        let input2 = Path::new("/tmp/in2.png");
        let output = Path::new("/tmp/out.png");
        let model = Path::new("/tmp/model.onnx");
        let decoder = Path::new("/tmp/decoder.onnx");

        let mut upscale = ExtraSidecarArgs::new("upscale", input, output, model, "gpu");
        upscale.scale = Some(4);
        let args = sidecar_args_extra(&upscale);
        assert!(has_arg_pair(&args, "--effect", "upscale"));
        assert!(has_arg_pair(&args, "--device", "gpu"));
        assert!(has_arg_pair(&args, "--scale", "4"));

        let mut segment = ExtraSidecarArgs::new("segment", input, output, model, "auto");
        segment.decoder = Some(decoder);
        let pts = format_sam_points(&[(10, 20, true), (30, 40, false)]);
        assert_eq!(pts, "10,20,1;30,40,0");
        segment.points = Some(&pts);
        let args = sidecar_args_extra(&segment);
        assert!(has_arg_pair(&args, "--effect", "segment"));
        assert!(has_arg_pair(&args, "--decoder", "/tmp/decoder.onnx"));
        assert!(has_arg_pair(&args, "--points", "10,20,1;30,40,0"));

        let lineart = ExtraSidecarArgs::new("lineart", input, output, model, "cpu");
        let args = sidecar_args_extra(&lineart);
        assert!(has_arg_pair(&args, "--effect", "lineart"));
        assert!(has_arg_pair(&args, "--device", "cpu"));
        assert!(!args.iter().any(|a| a == "--scale" || a == "--mask"));

        let mut depth = ExtraSidecarArgs::new("depth", input, output, model, "auto");
        depth.depth_blur = Some(12.5);
        depth.focus = Some(0.35);
        let args = sidecar_args_extra(&depth);
        assert!(has_arg_pair(&args, "--effect", "depth"));
        assert!(has_arg_pair(&args, "--depth-blur", "12.50"));
        assert!(has_arg_pair(&args, "--focus", "0.350"));

        let deblur = ExtraSidecarArgs::new("deblur", input, output, model, "auto");
        let args = sidecar_args_extra(&deblur);
        assert!(has_arg_pair(&args, "--effect", "deblur"));

        let face = ExtraSidecarArgs::new("face-restore", input, output, model, "auto");
        let args = sidecar_args_extra(&face);
        assert!(has_arg_pair(&args, "--effect", "face-restore"));

        let mut interp = ExtraSidecarArgs::new("interpolate", input, output, model, "auto");
        interp.input2 = Some(input2);
        interp.timestep = Some(0.25);
        let args = sidecar_args_extra(&interp);
        assert!(has_arg_pair(&args, "--effect", "interpolate"));
        assert!(has_arg_pair(&args, "--input2", "/tmp/in2.png"));
        assert!(has_arg_pair(&args, "--timestep", "0.250"));
    }

    #[test]
    fn smart_select_converts_mask_png_to_selection() {
        let dir = std::env::temp_dir().join(format!("vpaint-sam-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let (program, encoder, decoder) = if let Some(bin) = release_sidecar_bin() {
            let model = dir.join("segment-circle.txt");
            std::fs::write(&model, "vpaint-ai-fixture\nkind=segment-circle\n").unwrap();
            (bin, model.clone(), model)
        } else {
            let script = find_or_make_copy_script(&dir, "sam-fixture");
            let model = dir.join("mobilesam.onnx");
            std::fs::write(&model, "dummy").unwrap();
            (script, model.clone(), model)
        };

        let mut app = EditorApp::test_new(Document::new(8, 8));
        // With the copy-script fallback, make half the image opaque white and half transparent so the mask is non-empty and partial.
        let mut src = Surface::transparent(8, 8);
        for y in 0..8 {
            for x in 0..4 {
                src.set(Point::new(x, y), Rgba8::new(255, 255, 255, 255));
            }
        }
        app.doc.active_layer_mut().surface = src;
        app.ai_tool_state.device = "cpu".to_owned();
        app.ai_extra_state.sam_points = vec![(4, 4, true)];
        app.apply_ai_sam_with(
            &program.display().to_string(),
            &encoder.display().to_string(),
            &decoder,
        );
        assert!(app.error.is_none(), "{:?}", app.error);
        let sel = app.doc.selection().expect("selection must be set");
        assert!(sel.coverage(Point::new(3, 4)) > 0);
        assert!(app.history.can_undo());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lineart_adds_new_layer_and_supports_single_undo() {
        let dir = std::env::temp_dir().join(format!("vpaint-lineart-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let (program, model) = if let Some(bin) = release_sidecar_bin() {
            let m = dir.join("lineart-edges.txt");
            std::fs::write(&m, "vpaint-ai-fixture\nkind=lineart-edges\n").unwrap();
            (bin, m)
        } else {
            let script = find_or_make_copy_script(&dir, "lineart-fixture");
            let m = dir.join("lineart.onnx");
            std::fs::write(&m, "dummy").unwrap();
            (script, m)
        };

        let mut app = EditorApp::test_new(Document::new(6, 6));
        app.doc.active_layer_mut().surface = Surface::new(6, 6, Rgba8::new(12, 34, 56, 255));
        app.ai_tool_state.device = "cpu".to_owned();
        app.ai_extra_state.lineart_as_new_layer = true;
        assert_eq!(app.doc.layers().len(), 1);
        app.apply_ai_lineart_with(&program.display().to_string(), &model.display().to_string());
        assert!(app.error.is_none(), "{:?}", app.error);
        assert_eq!(app.doc.layers().len(), 2);
        assert!(app.history.can_undo());
        app.doc.restore(app.history.undo(&app.doc).unwrap());
        assert_eq!(app.doc.layers().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn interpolate_inserts_frame_into_animation_frames() {
        let dir = std::env::temp_dir().join(format!("vpaint-rife-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let (program, model) = if let Some(bin) = release_sidecar_bin() {
            let m = dir.join("interpolate-blend.txt");
            std::fs::write(&m, "vpaint-ai-fixture\nkind=interpolate-blend\n").unwrap();
            (bin, m)
        } else {
            let script = find_or_make_copy_script(&dir, "rife-fixture");
            let m = dir.join("rife.onnx");
            std::fs::write(&m, "dummy").unwrap();
            (script, m)
        };

        let mut doc_a = Document::new(4, 4);
        doc_a.active_layer_mut().surface = Surface::new(4, 4, Rgba8::new(0, 0, 0, 255));
        let mut doc_b = Document::new(4, 4);
        doc_b.active_layer_mut().surface = Surface::new(4, 4, Rgba8::new(200, 100, 50, 255));

        let mut app = EditorApp::test_new(doc_a.clone());
        app.animation_frames = vec![
            AnimationFrame {
                document: doc_a,
                delay_ms: 100,
            },
            AnimationFrame {
                document: doc_b,
                delay_ms: 100,
            },
        ];
        app.animation_index = 0;
        app.ai_tool_state.device = "cpu".to_owned();
        app.ai_extra_state.interp_all_frames = false;
        app.ai_extra_state.interp_timestep = 0.5;
        app.apply_ai_interpolate_with(&program.display().to_string(), &model.display().to_string());
        assert!(app.error.is_none(), "{:?}", app.error);
        assert_eq!(app.animation_frames.len(), 3);
        assert_eq!(app.animation_index, 1);
        assert!(app.dirty);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
