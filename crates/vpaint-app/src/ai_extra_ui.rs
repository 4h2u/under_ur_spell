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

impl EditorApp {
    fn ai_extra_dialog_footer(
        &mut self,
        ui: &mut egui::Ui,
        ready: bool,
        apply_label: &str,
        open_models: &mut bool,
    ) -> (bool, bool) {
        let mut cancel_running = false;
        let busy = if let Some(lock) = self.active_ai_job_lock() {
            ui.horizontal(|ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(220, 170, 70),
                    match &lock {
                        crate::edit_lock::EditLock::AiSidecarJob { label, .. }
                        | crate::edit_lock::EditLock::AiColorizeJob { label, .. } => {
                            format!("Running: {label}…")
                        }
                        _ => "An AI job is currently running…".to_owned(),
                    },
                );
                if crate::theme::button(ui, "Cancel job").clicked() {
                    cancel_running = true;
                }
            });
            true
        } else {
            false
        };
        if cancel_running {
            self.cancel_active_ai_job();
        }
        if ui
            .add_enabled(ready && !busy, crate::theme::CornerButton::new(apply_label))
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
                self.ai_extra_dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_superres_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Upscale));
        } else if apply {
            self.show_ai_superres_dialog = false;
            if let Some((id, runtime, model)) = resolved {
                let factor = infer_upscale_factor(&id, &model);
                self.start_ai_superres_with(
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
                self.ai_extra_dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_sam_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Segment));
        } else if apply {
            self.show_ai_sam_dialog = false;
            if let Some((runtime, enc, dec)) = resolved {
                self.start_ai_sam_with(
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
                self.ai_extra_dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_lineart_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::LineArt));
        } else if apply {
            self.show_ai_lineart_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.start_ai_lineart_with(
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
                self.ai_extra_dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_depth_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Depth));
        } else if apply {
            self.show_ai_depth_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.start_ai_depth_with(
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
                self.ai_extra_dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_deblur_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Deblur));
        } else if apply {
            self.show_ai_deblur_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.start_ai_deblur_with(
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
                self.ai_extra_dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_face_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::FaceRestore));
        } else if apply {
            self.show_ai_face_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.start_ai_face_with(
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
                self.ai_extra_dialog_footer(ui, ready, "Apply", &mut open_models)
            },
        );
        if open_models {
            self.show_ai_interpolate_dialog = false;
            self.open_ai_models_dialog_for(Some(AiTask::Interpolate));
        } else if apply {
            self.show_ai_interpolate_dialog = false;
            if let Some((_, runtime, model)) = resolved {
                self.start_ai_interpolate_with(
                    &runtime.display().to_string(),
                    &model.display().to_string(),
                );
            }
        } else if close {
            self.show_ai_interpolate_dialog = false;
        }
    }

    // --------------------------------------------------------- Async launchers

    pub(crate) fn start_ai_superres_with(&mut self, program: &str, model: &str, scale: u32) {
        let factor = if scale == 2 { 2 } else { 4 };
        let scope = self.ai_extra_state.superres_scope;
        if scope == AiUpscaleScope::ActiveLayer && self.active_is_group() {
            self.error = Some("AI Super-Resolution needs a bitmap layer, not a group.".into());
            return;
        }
        let program = program.trim().to_owned();
        let model = model.to_owned();
        if let Err(err) = vpaint_ai::invoke::validate_sidecar(&program, &model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let spec = AiUpscaleSpec { factor, scope }.sanitized();
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_document(self);
        let mut working = self.doc.clone();
        let total_layers = crate::ai_sidecar_job::count_target_bitmap_layers(&working, spec.scope);
        let device = self.ai_tool_state.device.clone();

        self.spawn_ai_sidecar_job(
            format!("AI Super-Resolution {factor}×"),
            target,
            total_layers,
            move |cancel, progress| {
                let mut sidecar_err: Option<crate::ai_sidecar_job::AiSidecarError> = None;
                let mut done_layers = 0usize;
                let result = working.ai_upscale_with(spec, |surface, f| {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        sidecar_err = Some(crate::ai_sidecar_job::AiSidecarError::Cancelled);
                        return Err(AiUpscaleError::Empty);
                    }
                    if total_layers > 1
                        && let Ok(mut guard) = progress.lock()
                    {
                        guard.stage = format!(
                            "AI Super-Resolution {factor}× — layer {}/{total_layers}",
                            done_layers + 1
                        );
                        guard.step_done = done_layers;
                    }
                    let mut job = vpaint_ai::invoke::SidecarJob::new(
                        &program,
                        "upscale",
                        &model,
                        &device,
                        surface,
                        Duration::from_secs(180),
                    );
                    job.scale = Some(f);
                    job.cancel = Some(cancel);
                    match vpaint_ai::invoke::run_sidecar_job_detailed(&job) {
                        Ok(out) => {
                            done_layers += 1;
                            if let Ok(mut guard) = progress.lock() {
                                guard.step_done = done_layers;
                            }
                            Ok(out)
                        }
                        Err(err) => {
                            sidecar_err =
                                Some(crate::ai_sidecar_job::map_sidecar_invoke_error(err));
                            Err(AiUpscaleError::Empty)
                        }
                    }
                });
                if let Some(err) = sidecar_err {
                    return Err(err);
                }
                match result {
                    Ok(report) => Ok(crate::ai_sidecar_job::AiSidecarResult::SuperRes {
                        factor,
                        working_doc: working,
                        report,
                    }),
                    Err(err) => Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                        err.to_string(),
                    )),
                }
            },
        );
    }

    pub(crate) fn start_ai_sam_with(&mut self, program: &str, encoder: &str, decoder: &Path) {
        if self.active_is_group() {
            self.error = Some("Smart Select needs a bitmap layer, not a group.".into());
            return;
        }
        if self.ai_extra_state.sam_points.is_empty() {
            self.error = Some("Smart Select needs at least one point.".into());
            return;
        }
        let program = program.trim().to_owned();
        let encoder = encoder.to_owned();
        if let Err(err) = vpaint_ai::invoke::validate_sidecar(&program, &encoder) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let decoder = decoder.to_path_buf();
        let point_count = self.ai_extra_state.sam_points.len();
        let points_str = format_sam_points(&self.ai_extra_state.sam_points);
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_active_layer(self);
        let source = self.doc.active_layer().surface.clone();
        let device = self.ai_tool_state.device.clone();

        self.spawn_ai_sidecar_job("AI Smart Select", target, 1, move |cancel, _progress| {
            let mut job = vpaint_ai::invoke::SidecarJob::new(
                &program,
                "segment",
                &encoder,
                &device,
                &source,
                Duration::from_secs(180),
            );
            job.decoder = Some(&decoder);
            job.points = Some(&points_str);
            job.cancel = Some(cancel);
            let mask_surface = vpaint_ai::invoke::run_sidecar_job_detailed(&job)
                .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
            let Some(selection) = sam_mask_to_selection(&mask_surface) else {
                return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                    "Smart Select returned an invalid mask.".to_owned(),
                ));
            };
            Ok(crate::ai_sidecar_job::AiSidecarResult::SmartSelect {
                selection,
                point_count,
            })
        });
    }

    pub(crate) fn start_ai_lineart_with(&mut self, program: &str, model: &str) {
        if self.active_is_group() {
            self.error = Some("AI Line-Art Extraction needs a bitmap layer.".into());
            return;
        }
        let program = program.trim().to_owned();
        let model = model.to_owned();
        if let Err(err) = vpaint_ai::invoke::validate_sidecar(&program, &model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_active_layer(self);
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        let as_new_layer = self.ai_extra_state.lineart_as_new_layer;

        self.spawn_ai_sidecar_job(
            "AI Line-Art Extraction",
            target,
            1,
            move |cancel, _progress| {
                let mut job = vpaint_ai::invoke::SidecarJob::new(
                    &program,
                    "lineart",
                    &model,
                    &device,
                    &source,
                    Duration::from_secs(180),
                );
                job.cancel = Some(cancel);
                let output = vpaint_ai::invoke::run_sidecar_job_detailed(&job)
                    .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
                if output.width() != source.width() || output.height() != source.height() {
                    return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                        "Line-Art output size did not match the layer.".to_owned(),
                    ));
                }
                let (surface, new_layer_name) = if as_new_layer {
                    (output, Some("Line Art".to_owned()))
                } else {
                    let Some(masked) =
                        crate::effects::compose_masked_effect(&source, &output, selection.as_ref())
                    else {
                        return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                            "Line-Art output size did not match the layer.".to_owned(),
                        ));
                    };
                    (masked, None)
                };
                Ok(crate::ai_sidecar_job::AiSidecarResult::LayerEffect {
                    history_label: "AI Line-Art Extraction".to_owned(),
                    surface,
                    new_layer_name,
                    status_msg: "AI Line-Art Extraction applied.".to_owned(),
                })
            },
        );
    }

    pub(crate) fn start_ai_depth_with(&mut self, program: &str, model: &str) {
        if self.active_is_group() {
            self.error = Some("AI Depth / Bokeh needs a bitmap layer.".into());
            return;
        }
        let program = program.trim().to_owned();
        let model = model.to_owned();
        if let Err(err) = vpaint_ai::invoke::validate_sidecar(&program, &model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_active_layer(self);
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        let bokeh_mode = self.ai_extra_state.depth_bokeh_mode;
        let as_new_layer = self.ai_extra_state.depth_as_new_layer;
        let (depth_blur, focus) = if bokeh_mode {
            (
                Some(self.ai_extra_state.depth_blur.clamp(0.0, 64.0)),
                Some(self.ai_extra_state.depth_focus.clamp(0.0, 1.0)),
            )
        } else {
            (None, None)
        };
        let label = if bokeh_mode {
            "AI Depth Bokeh"
        } else {
            "AI Depth Map"
        };

        self.spawn_ai_sidecar_job(label, target, 1, move |cancel, _progress| {
            let mut job = vpaint_ai::invoke::SidecarJob::new(
                &program,
                "depth",
                &model,
                &device,
                &source,
                Duration::from_secs(180),
            );
            job.depth_blur = depth_blur;
            job.focus = focus;
            job.cancel = Some(cancel);
            let output = vpaint_ai::invoke::run_sidecar_job_detailed(&job)
                .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
            if output.width() != source.width() || output.height() != source.height() {
                return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                    "Depth output size did not match the layer.".to_owned(),
                ));
            }
            let (surface, new_layer_name) = if !bokeh_mode && as_new_layer {
                (output, Some("Depth Map".to_owned()))
            } else {
                let Some(masked) =
                    crate::effects::compose_masked_effect(&source, &output, selection.as_ref())
                else {
                    return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                        "Depth output size did not match the layer.".to_owned(),
                    ));
                };
                (masked, None)
            };
            Ok(crate::ai_sidecar_job::AiSidecarResult::LayerEffect {
                history_label: label.to_owned(),
                surface,
                new_layer_name,
                status_msg: format!("{label} applied."),
            })
        });
    }

    pub(crate) fn start_ai_deblur_with(&mut self, program: &str, model: &str) {
        if self.active_is_group() {
            self.error = Some("AI Neural Deblur needs a bitmap layer.".into());
            return;
        }
        let program = program.trim().to_owned();
        let model = model.to_owned();
        if let Err(err) = vpaint_ai::invoke::validate_sidecar(&program, &model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_active_layer(self);
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();

        self.spawn_ai_sidecar_job("AI Neural Deblur", target, 1, move |cancel, _progress| {
            let mut job = vpaint_ai::invoke::SidecarJob::new(
                &program,
                "deblur",
                &model,
                &device,
                &source,
                Duration::from_secs(180),
            );
            job.cancel = Some(cancel);
            let output = vpaint_ai::invoke::run_sidecar_job_detailed(&job)
                .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
            let Some(masked) =
                crate::effects::compose_masked_effect(&source, &output, selection.as_ref())
            else {
                return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                    "Deblur output size did not match the layer.".to_owned(),
                ));
            };
            Ok(crate::ai_sidecar_job::AiSidecarResult::LayerEffect {
                history_label: "AI Neural Deblur".to_owned(),
                surface: masked,
                new_layer_name: None,
                status_msg: "AI Neural Deblur applied.".to_owned(),
            })
        });
    }

    pub(crate) fn start_ai_face_with(&mut self, program: &str, model: &str) {
        if self.active_is_group() {
            self.error = Some("AI Face Restore needs a bitmap layer.".into());
            return;
        }
        let program = program.trim().to_owned();
        let model = model.to_owned();
        if let Err(err) = vpaint_ai::invoke::validate_sidecar(&program, &model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_active_layer(self);
        let source = self.doc.active_layer().surface.clone();
        let selection = self.doc.selection().cloned();
        let device = self.ai_tool_state.device.clone();
        let blend = self.ai_extra_state.face_blend.clamp(0.0, 1.0);

        self.spawn_ai_sidecar_job("AI Face Restore", target, 1, move |cancel, _progress| {
            let mut job = vpaint_ai::invoke::SidecarJob::new(
                &program,
                "face-restore",
                &model,
                &device,
                &source,
                Duration::from_secs(180),
            );
            job.cancel = Some(cancel);
            let output = vpaint_ai::invoke::run_sidecar_job_detailed(&job)
                .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
            let Some(blended) = blend_surfaces(&source, &output, blend) else {
                return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                    "Face Restore output size did not match the layer.".to_owned(),
                ));
            };
            let Some(masked) =
                crate::effects::compose_masked_effect(&source, &blended, selection.as_ref())
            else {
                return Err(crate::ai_sidecar_job::AiSidecarError::Failed(
                    "Face Restore output size did not match the layer.".to_owned(),
                ));
            };
            Ok(crate::ai_sidecar_job::AiSidecarResult::LayerEffect {
                history_label: "AI Face Restore".to_owned(),
                surface: masked,
                new_layer_name: None,
                status_msg: "AI Face Restore applied.".to_owned(),
            })
        });
    }

    pub(crate) fn start_ai_interpolate_with(&mut self, program: &str, model: &str) {
        if self.animation_frames.len() < 2 {
            let msg = "AI Frame Interpolation needs at least 2 animation frames.".to_owned();
            self.error = Some(msg.clone());
            self.status = msg;
            return;
        }
        let program = program.trim().to_owned();
        let model = model.to_owned();
        if let Err(err) = vpaint_ai::invoke::validate_sidecar(&program, &model) {
            self.error = Some(err.clone());
            self.status = err;
            return;
        }
        if let Some(frame) = self.animation_frames.get_mut(self.animation_index) {
            frame.document = self.doc.clone();
        }
        let target = crate::ai_sidecar_job::AiSidecarTarget::for_animation(self);
        let frames = self.animation_frames.clone();
        let current_index = self.animation_index;
        let device = self.ai_tool_state.device.clone();
        let timestep = self.ai_extra_state.interp_timestep.clamp(0.05, 0.95);
        let default_delay = (1000 / self.animation_fps.max(1)).max(10);
        let interp_all = self.ai_extra_state.interp_all_frames;
        let step_total = if interp_all {
            frames.len().saturating_sub(1)
        } else {
            1
        };

        self.spawn_ai_sidecar_job(
            "AI Frame Interpolation",
            target,
            step_total,
            move |cancel, progress| {
                if interp_all {
                    let mut next_frames = Vec::with_capacity(frames.len() * 2 - 1);
                    let mut inserted = 0usize;
                    let total_pairs = frames.len().saturating_sub(1);
                    for i in 0..frames.len() {
                        let mut frame_a = frames[i].clone();
                        if i + 1 < frames.len() {
                            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                                return Err(crate::ai_sidecar_job::AiSidecarError::Cancelled);
                            }
                            if let Ok(mut guard) = progress.lock() {
                                guard.stage =
                                    format!("RIFE interpolating pair {}/{total_pairs}", i + 1);
                                guard.step_done = i;
                            }
                            let frame_b = &frames[i + 1];
                            let surf_a = frame_a.document.composite();
                            let surf_b = frame_b.document.composite();
                            let mut job = vpaint_ai::invoke::SidecarJob::new(
                                &program,
                                "interpolate",
                                &model,
                                &device,
                                &surf_a,
                                Duration::from_secs(180),
                            );
                            job.source2 = Some(&surf_b);
                            job.timestep = Some(0.5);
                            job.cancel = Some(cancel);
                            let mid = vpaint_ai::invoke::run_sidecar_job_detailed(&job)
                                .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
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
                            if let Ok(mut guard) = progress.lock() {
                                guard.step_done = inserted;
                            }
                        } else {
                            next_frames.push(frame_a);
                        }
                    }
                    let next_index = (current_index * 2).min(next_frames.len().saturating_sub(1));
                    let total_len = next_frames.len();
                    Ok(crate::ai_sidecar_job::AiSidecarResult::Interpolate {
                        next_frames,
                        next_index,
                        status_msg: format!(
                            "RIFE interpolated {inserted} frame(s) ({total_len} total)."
                        ),
                    })
                } else {
                    let pair_start = if current_index + 1 < frames.len() {
                        current_index
                    } else {
                        current_index - 1
                    };
                    let surf_a = frames[pair_start].document.composite();
                    let surf_b = frames[pair_start + 1].document.composite();
                    let mut job = vpaint_ai::invoke::SidecarJob::new(
                        &program,
                        "interpolate",
                        &model,
                        &device,
                        &surf_a,
                        Duration::from_secs(180),
                    );
                    job.source2 = Some(&surf_b);
                    job.timestep = Some(timestep);
                    job.cancel = Some(cancel);
                    let mid = vpaint_ai::invoke::run_sidecar_job_detailed(&job)
                        .map_err(crate::ai_sidecar_job::map_sidecar_invoke_error)?;
                    let mut next_frames = frames;
                    let half_delay = (next_frames[pair_start].delay_ms / 2).max(10);
                    next_frames[pair_start].delay_ms = half_delay;
                    let mut mid_doc = Document::new(mid.width(), mid.height());
                    mid_doc.active_layer_mut().surface = mid;
                    next_frames.insert(
                        pair_start + 1,
                        AnimationFrame {
                            document: mid_doc,
                            delay_ms: half_delay,
                        },
                    );
                    let next_index = pair_start + 1;
                    let total_len = next_frames.len();
                    Ok(crate::ai_sidecar_job::AiSidecarResult::Interpolate {
                        next_frames,
                        next_index,
                        status_msg: format!(
                            "RIFE inserted interpolated frame at {} ({total_len} total).",
                            pair_start + 2
                        ),
                    })
                }
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn apply_ai_sam_with(&mut self, program: &str, encoder: &str, decoder: &Path) {
        self.start_ai_sam_with(program, encoder, decoder);
        self.wait_for_ai_sidecar();
    }

    #[cfg(test)]
    pub(crate) fn apply_ai_lineart_with(&mut self, program: &str, model: &str) {
        self.start_ai_lineart_with(program, model);
        self.wait_for_ai_sidecar();
    }

    #[cfg(test)]
    pub(crate) fn apply_ai_interpolate_with(&mut self, program: &str, model: &str) {
        self.start_ai_interpolate_with(program, model);
        self.wait_for_ai_sidecar();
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
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .to_path_buf();
        [
            root.join("target/release/vpaint-ai-sidecar"),
            root.join("target/release-fast/vpaint-ai-sidecar"),
        ]
        .into_iter()
        .find(|p| p.is_file())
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
