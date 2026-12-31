//! Krita-parity dockers & dialogs: Reference Images Docker, Advanced Transform
//! (Perspective / Warp Mesh / Cage), Drawing Assistants, Manga Pack, Layer
//! Styles, Vector Layers, Gamut Masking, and Macro Recorder.

use eframe::egui;
use vpaint_core::{Rgba8, Surface};

use crate::app::EditorApp;

#[derive(Clone)]
pub(crate) struct ReferenceImageEntry {
    pub(crate) name: String,
    pub(crate) surface: Surface,
    pub(crate) texture: Option<egui::TextureHandle>,
    pub(crate) grayscale_texture: Option<egui::TextureHandle>,
    pub(crate) opacity: f32,
    pub(crate) scale: f32,
    pub(crate) grayscale: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AdvancedTransformMode {
    #[default]
    Perspective,
    WarpMesh,
    Cage,
}

impl AdvancedTransformMode {
    pub(crate) const ALL: [Self; 3] = [Self::Perspective, Self::WarpMesh, Self::Cage];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Perspective => "Perspective (4-Corner)",
            Self::WarpMesh => "Warp Mesh (2×2 Grid)",
            Self::Cage => "Cage Deform",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AdvancedTransformState {
    pub(crate) open: bool,
    pub(crate) mode: AdvancedTransformMode,
    /// Normalized corner offsets `[-0.5, 0.5]` for TL, TR, BR, BL.
    pub(crate) corners: [(f32, f32); 4],
    /// Normalized center warp offset `[-0.5, 0.5]` for 2x2 mesh center & edges.
    pub(crate) warp_center: (f32, f32),
    pub(crate) warp_bulge: f32,
    /// Cage pull offsets for 4 cardinal cage handles.
    pub(crate) cage_pull: [(f32, f32); 4],
    /// Live-preview the transform on the active canvas layer while the dialog is open.
    pub(crate) live_preview: bool,
    /// Untransformed base snapshot `(layer_path, surface)` used for live preview and cancel/undo.
    pub(crate) preview_base: Option<(Vec<usize>, Surface)>,
    pub(crate) last_preview_sig: Option<u64>,
    pub(crate) last_preview_at: Option<std::time::Instant>,
}

impl Default for AdvancedTransformState {
    fn default() -> Self {
        Self {
            open: false,
            mode: AdvancedTransformMode::Perspective,
            corners: [(0.0, 0.0); 4],
            warp_center: (0.0, 0.0),
            warp_bulge: 0.0,
            cage_pull: [(0.0, 0.0); 4],
            live_preview: true,
            preview_base: None,
            last_preview_sig: None,
            last_preview_at: None,
        }
    }
}

impl AdvancedTransformState {
    pub(crate) fn params_signature(&self, path: &[usize]) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut hasher);
        (self.mode as u8).hash(&mut hasher);
        for (x, y) in self.corners {
            x.to_bits().hash(&mut hasher);
            y.to_bits().hash(&mut hasher);
        }
        self.warp_center.0.to_bits().hash(&mut hasher);
        self.warp_center.1.to_bits().hash(&mut hasher);
        self.warp_bulge.to_bits().hash(&mut hasher);
        for (x, y) in self.cage_pull {
            x.to_bits().hash(&mut hasher);
            y.to_bits().hash(&mut hasher);
        }
        hasher.finish()
    }

    pub(crate) fn is_identity(&self) -> bool {
        match self.mode {
            AdvancedTransformMode::Perspective => self
                .corners
                .iter()
                .all(|&(x, y)| x.abs() <= 1e-6 && y.abs() <= 1e-6),
            AdvancedTransformMode::WarpMesh => {
                self.warp_center.0.abs() <= 1e-6
                    && self.warp_center.1.abs() <= 1e-6
                    && self.warp_bulge.abs() <= 1e-6
            }
            AdvancedTransformMode::Cage => self
                .cage_pull
                .iter()
                .all(|&(x, y)| x.abs() <= 1e-6 && y.abs() <= 1e-6),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct MangaStudioState {
    pub(crate) open: bool,
    pub(crate) panel_template: vpaint_core::MangaPanelTemplate,
    pub(crate) panel_margin: u32,
    pub(crate) panel_border: u32,
    pub(crate) screentone_kind: vpaint_core::ScreentoneKind,
    pub(crate) screentone_spacing: f32,
    pub(crate) screentone_density: f32,
    pub(crate) screentone_angle: f32,
    pub(crate) bubble_style: vpaint_core::SpeechBubbleStyle,
    pub(crate) bubble_border: u32,
}

impl Default for MangaStudioState {
    fn default() -> Self {
        Self {
            open: false,
            panel_template: vpaint_core::MangaPanelTemplate::ShonenPage,
            panel_margin: 24,
            panel_border: 4,
            screentone_kind: vpaint_core::ScreentoneKind::Dots,
            screentone_spacing: 8.0,
            screentone_density: 0.45,
            screentone_angle: 45.0,
            bubble_style: vpaint_core::SpeechBubbleStyle::Oval,
            bubble_border: 3,
        }
    }
}

#[derive(Default)]
pub(crate) struct KritaSuiteState {
    pub(crate) show_reference_docker: bool,
    pub(crate) references: Vec<ReferenceImageEntry>,
    pub(crate) active_reference: usize,
    pub(crate) ref_path_input: String,
    pub(crate) transform: AdvancedTransformState,
    pub(crate) show_assistants_docker: bool,
    pub(crate) assistants: Vec<vpaint_core::DrawingAssistant>,
    pub(crate) assistants_snap: bool,
    pub(crate) stroke_origin_doc: Option<(f32, f32)>,
    pub(crate) manga: MangaStudioState,
    pub(crate) show_layer_styles: bool,
    pub(crate) layer_style_cfg: vpaint_core::LayerStyleConfig,
    pub(crate) show_vector_docker: bool,
    pub(crate) vector_layer: vpaint_core::VectorLayer,
    pub(crate) selected_vector_idx: usize,
    pub(crate) vector_svg_export_path: String,
    pub(crate) show_color_studio: bool,
    pub(crate) gamut_mask: vpaint_core::GamutMaskKind,
    pub(crate) gamut_anchor_hue: f32,
    pub(crate) hdr_exposure_ev: f32,
    pub(crate) show_macro_recorder: bool,
    pub(crate) macro_steps: Vec<vpaint_core::MacroStep>,
    pub(crate) macro_json_path: String,
}

fn surface_to_color_image(surface: &Surface, grayscale: bool) -> egui::ColorImage {
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    let mut pixels = Vec::with_capacity(w * h);
    for &p in surface.pixels() {
        if grayscale {
            let l = ((0.299 * f32::from(p.r) + 0.587 * f32::from(p.g) + 0.114 * f32::from(p.b))
                .round()
                .clamp(0.0, 255.0)) as u8;
            pixels.push(egui::Color32::from_rgba_unmultiplied(l, l, l, p.a));
        } else {
            pixels.push(egui::Color32::from_rgba_unmultiplied(p.r, p.g, p.b, p.a));
        }
    }
    egui::ColorImage {
        size: [w, h],
        pixels,
    }
}

impl EditorApp {
    pub(crate) fn show_krita_suite_windows(&mut self, ctx: &egui::Context) {
        self.show_reference_images_docker(ctx);
        self.show_advanced_transform_dialog(ctx);
        self.show_drawing_assistants_docker(ctx);
        self.show_manga_studio_docker(ctx);
        self.show_layer_styles_dialog(ctx);
        self.show_vector_layer_docker(ctx);
        self.show_color_gamut_hdr_studio(ctx);
        self.show_macro_recorder_docker(ctx);
    }

    pub(crate) fn add_reference_surface(&mut self, name: impl Into<String>, surface: Surface) {
        self.krita_suite.references.push(ReferenceImageEntry {
            name: name.into(),
            surface,
            texture: None,
            grayscale_texture: None,
            opacity: 1.0,
            scale: 1.0,
            grayscale: false,
        });
        self.krita_suite.active_reference = self.krita_suite.references.len().saturating_sub(1);
        self.krita_suite.show_reference_docker = true;
    }

    fn show_reference_images_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_reference_docker {
            return;
        }
        let mut open = true;
        let accent = self.accent_color();
        egui::Window::new("Reference Images")
            .id(egui::Id::new("vpaint_reference_images_docker"))
            .open(&mut open)
            .default_width(300.0)
            .resizable(true)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::small_button(ui, "Capture Canvas").clicked() {
                        let comp = self.doc.composite();
                        let n = self.krita_suite.references.len() + 1;
                        self.add_reference_surface(format!("Canvas Ref {n}"), comp);
                    }
                    if !self.doc.active_layer().is_group()
                        && crate::theme::small_button(ui, "Capture Layer").clicked()
                    {
                        let surf = self.doc.active_layer().surface.clone();
                        let label = format!("Ref: {}", self.doc.active_layer().name);
                        self.add_reference_surface(label, surf);
                    }
                    if !self.krita_suite.references.is_empty()
                        && crate::theme::small_button(ui, "Clear All").clicked()
                    {
                        self.krita_suite.references.clear();
                        self.krita_suite.active_reference = 0;
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.krita_suite.ref_path_input)
                            .hint_text("Path to reference image…")
                            .desired_width(180.0),
                    );
                    if crate::theme::small_button(ui, "Load").clicked() {
                        let path = std::path::PathBuf::from(self.krita_suite.ref_path_input.trim());
                        if let Ok(loaded) = vpaint_io::load_image(&path) {
                            let label = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("Reference")
                                .to_owned();
                            self.add_reference_surface(label, loaded.composite());
                        } else {
                            self.status = "Reference: failed to load image.".to_owned();
                        }
                    }
                });
                ui.separator();
                if self.krita_suite.references.is_empty() {
                    ui.label("No reference images loaded. Click 'Capture Canvas' or 'Load File…'.");
                    return;
                }
                if self.krita_suite.active_reference >= self.krita_suite.references.len() {
                    self.krita_suite.active_reference = 0;
                }
                ui.horizontal_wrapped(|ui| {
                    for i in 0..self.krita_suite.references.len() {
                        let name = self.krita_suite.references[i].name.clone();
                        let selected = i == self.krita_suite.active_reference;
                        if ui.selectable_label(selected, name).clicked() {
                            self.krita_suite.active_reference = i;
                        }
                    }
                });
                let idx = self.krita_suite.active_reference;
                let entry = &mut self.krita_suite.references[idx];
                ui.horizontal(|ui| {
                    ui.checkbox(&mut entry.grayscale, "Grayscale");
                    ui.add(
                        egui::Slider::new(&mut entry.opacity, 0.1..=1.0)
                            .text("Opacity")
                            .fixed_decimals(2),
                    );
                });
                ui.add(
                    egui::Slider::new(&mut entry.scale, 0.25..=2.0)
                        .text("Zoom")
                        .fixed_decimals(2),
                );
                let tex_id = if entry.grayscale {
                    let handle = entry.grayscale_texture.get_or_insert_with(|| {
                        ctx.load_texture(
                            format!("vpaint_ref_gray_{idx}"),
                            surface_to_color_image(&entry.surface, true),
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    handle.id()
                } else {
                    let handle = entry.texture.get_or_insert_with(|| {
                        ctx.load_texture(
                            format!("vpaint_ref_color_{idx}"),
                            surface_to_color_image(&entry.surface, false),
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    handle.id()
                };
                let w = entry.surface.width().max(1) as f32;
                let h = entry.surface.height().max(1) as f32;
                let avail_w = (ui.available_width() * entry.scale).clamp(64.0, 512.0);
                let display_h = (avail_w * (h / w)).clamp(48.0, 420.0);
                let tint = egui::Color32::from_rgba_unmultiplied(
                    255,
                    255,
                    255,
                    (entry.opacity * 255.0).round() as u8,
                );
                ui.add(
                    egui::Image::new((tex_id, egui::vec2(avail_w, display_h))).tint(tint),
                );
                if crate::theme::small_button(ui, "Remove Reference").clicked() {
                    self.krita_suite.references.remove(idx);
                    self.krita_suite.active_reference =
                        self.krita_suite.active_reference.saturating_sub(1);
                }
            });
        if !open {
            self.krita_suite.show_reference_docker = false;
        }
    }

    fn show_advanced_transform_dialog(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.transform.open {
            if self.krita_suite.transform.preview_base.is_some() {
                self.discard_advanced_transform_preview();
            }
            return;
        }
        let mut open = true;
        let mut apply_now = false;
        let mut cancel_now = false;
        let mut is_dragging = false;
        let accent = self.accent_color();
        egui::Window::new("Advanced Transform (Perspective / Warp / Cage)")
            .id(egui::Id::new("vpaint_advanced_transform_dialog"))
            .open(&mut open)
            .default_width(340.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Mode");
                    egui::ComboBox::from_id_salt("vpaint_adv_transform_mode")
                        .selected_text(self.krita_suite.transform.mode.label())
                        .show_ui(ui, |ui| {
                            for m in AdvancedTransformMode::ALL {
                                crate::theme::selectable_value(
                                    ui,
                                    &mut self.krita_suite.transform.mode,
                                    m,
                                    m.label(),
                                );
                            }
                        });
                });
                ui.checkbox(
                    &mut self.krita_suite.transform.live_preview,
                    "Live Preview",
                )
                .on_hover_text(
                    "Preview perspective, warp, or cage changes directly on the canvas before applying.",
                );
                ui.separator();
                match self.krita_suite.transform.mode {
                    AdvancedTransformMode::Perspective => {
                        let names = ["Top-Left", "Top-Right", "Bottom-Right", "Bottom-Left"];
                        for (i, label) in names.iter().enumerate() {
                            ui.label(*label);
                            ui.horizontal(|ui| {
                                is_dragging |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut self.krita_suite.transform.corners[i].0,
                                            -0.45..=0.45,
                                        )
                                        .text("dX")
                                        .fixed_decimals(2),
                                    )
                                    .dragged();
                                is_dragging |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut self.krita_suite.transform.corners[i].1,
                                            -0.45..=0.45,
                                        )
                                        .text("dY")
                                        .fixed_decimals(2),
                                    )
                                    .dragged();
                            });
                        }
                    }
                    AdvancedTransformMode::WarpMesh => {
                        is_dragging |= ui
                            .add(
                                egui::Slider::new(
                                    &mut self.krita_suite.transform.warp_center.0,
                                    -0.45..=0.45,
                                )
                                .text("Center Shift X")
                                .fixed_decimals(2),
                            )
                            .dragged();
                        is_dragging |= ui
                            .add(
                                egui::Slider::new(
                                    &mut self.krita_suite.transform.warp_center.1,
                                    -0.45..=0.45,
                                )
                                .text("Center Shift Y")
                                .fixed_decimals(2),
                            )
                            .dragged();
                        is_dragging |= ui
                            .add(
                                egui::Slider::new(
                                    &mut self.krita_suite.transform.warp_bulge,
                                    -0.35..=0.35,
                                )
                                .text("Edge Bulge")
                                .fixed_decimals(2),
                            )
                            .dragged();
                    }
                    AdvancedTransformMode::Cage => {
                        let names = ["North", "East", "South", "West"];
                        for (i, label) in names.iter().enumerate() {
                            ui.label(*label);
                            ui.horizontal(|ui| {
                                is_dragging |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut self.krita_suite.transform.cage_pull[i].0,
                                            -0.4..=0.4,
                                        )
                                        .text("dX")
                                        .fixed_decimals(2),
                                    )
                                    .dragged();
                                is_dragging |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut self.krita_suite.transform.cage_pull[i].1,
                                            -0.4..=0.4,
                                        )
                                        .text("dY")
                                        .fixed_decimals(2),
                                    )
                                    .dragged();
                            });
                        }
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "Apply to Active Layer").clicked() {
                        apply_now = true;
                    }
                    if crate::theme::small_button(ui, "Reset").clicked() {
                        let mode = self.krita_suite.transform.mode;
                        let live_preview = self.krita_suite.transform.live_preview;
                        let preview_base = self.krita_suite.transform.preview_base.take();
                        let last_preview_sig = None;
                        let last_preview_at = None;
                        self.krita_suite.transform = AdvancedTransformState {
                            open: true,
                            mode,
                            live_preview,
                            preview_base,
                            last_preview_sig,
                            last_preview_at,
                            ..Default::default()
                        };
                    }
                    if crate::theme::small_button(ui, "Cancel").clicked() {
                        cancel_now = true;
                    }
                });
            });
        if apply_now {
            // Restore original pixels before recording Undo so Undo reverts the whole transform.
            self.discard_advanced_transform_preview();
            self.apply_advanced_transform();
            open = false;
        } else if cancel_now || !open {
            self.discard_advanced_transform_preview();
            open = false;
        } else {
            let needs_followup = self.update_advanced_transform_preview(!is_dragging);
            if needs_followup {
                ctx.request_repaint_after(std::time::Duration::from_millis(33));
            }
        }
        if !open {
            self.krita_suite.transform.open = false;
            self.discard_advanced_transform_preview();
        }
    }

    pub(crate) fn discard_advanced_transform_preview(&mut self) {
        self.krita_suite.transform.last_preview_sig = None;
        self.krita_suite.transform.last_preview_at = None;
        if let Some((path, base)) = self.krita_suite.transform.preview_base.take() {
            if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
                layer.surface = base;
            }
            self.gpu_dirty = true;
            self.clear_partial_upload();
        }
    }

    fn compute_advanced_transform_surface(&self, src: &Surface) -> (&'static str, Surface) {
        let w = src.width().max(1) as f32;
        let h = src.height().max(1) as f32;
        let wm1 = (src.width().saturating_sub(1)).max(1) as f32;
        let hm1 = (src.height().saturating_sub(1)).max(1) as f32;
        let state = &self.krita_suite.transform;
        match state.mode {
            AdvancedTransformMode::Perspective => {
                let base = [(0.0, 0.0), (wm1, 0.0), (wm1, hm1), (0.0, hm1)];
                let quad = [
                    (
                        base[0].0 + state.corners[0].0 * w,
                        base[0].1 + state.corners[0].1 * h,
                    ),
                    (
                        base[1].0 + state.corners[1].0 * w,
                        base[1].1 + state.corners[1].1 * h,
                    ),
                    (
                        base[2].0 + state.corners[2].0 * w,
                        base[2].1 + state.corners[2].1 * h,
                    ),
                    (
                        base[3].0 + state.corners[3].0 * w,
                        base[3].1 + state.corners[3].1 * h,
                    ),
                ];
                (
                    "Transform: Perspective",
                    vpaint_core::perspective_transform(src, quad),
                )
            }
            AdvancedTransformMode::WarpMesh => {
                let mut grid = Vec::with_capacity(9);
                let b = state.warp_bulge;
                for gy in 0..=2 {
                    for gx in 0..=2 {
                        let mut x = gx as f32 * 0.5 * wm1;
                        let mut y = gy as f32 * 0.5 * hm1;
                        if gx == 1 && gy == 1 {
                            x += state.warp_center.0 * w;
                            y += state.warp_center.1 * h;
                        } else if gx == 1 && gy == 0 {
                            y -= b * h;
                        } else if gx == 1 && gy == 2 {
                            y += b * h;
                        } else if gx == 0 && gy == 1 {
                            x -= b * w;
                        } else if gx == 2 && gy == 1 {
                            x += b * w;
                        }
                        grid.push((x, y));
                    }
                }
                (
                    "Transform: Warp Mesh",
                    vpaint_core::warp_mesh_transform(src, 2, 2, &grid),
                )
            }
            AdvancedTransformMode::Cage => {
                let src_cage = [
                    (0.5 * wm1, 0.0),
                    (wm1, 0.5 * hm1),
                    (0.5 * wm1, hm1),
                    (0.0, 0.5 * hm1),
                ];
                let dst_cage: Vec<(f32, f32)> = src_cage
                    .iter()
                    .enumerate()
                    .map(|(i, &(x, y))| (x + state.cage_pull[i].0 * w, y + state.cage_pull[i].1 * h))
                    .collect();
                (
                    "Transform: Cage",
                    vpaint_core::cage_transform(src, &src_cage, &dst_cage),
                )
            }
        }
    }

    /// Updates the live canvas preview for the open Advanced Transform dialog.
    /// Returns `true` when throttled and a follow-up repaint should be scheduled.
    pub(crate) fn update_advanced_transform_preview(&mut self, force: bool) -> bool {
        if !self.krita_suite.transform.open
            || !self.krita_suite.transform.live_preview
            || self.doc.active_layer().is_group()
        {
            self.discard_advanced_transform_preview();
            return false;
        }
        let path = self.active_path();
        if let Some((prev_path, _)) = &self.krita_suite.transform.preview_base {
            if prev_path != &path {
                self.discard_advanced_transform_preview();
            }
        }
        if self.krita_suite.transform.preview_base.is_none() {
            let base = self.doc.active_layer().surface.clone();
            self.krita_suite.transform.preview_base = Some((path.clone(), base));
        }
        let sig = self.krita_suite.transform.params_signature(&path);
        if self.krita_suite.transform.last_preview_sig == Some(sig) {
            return false;
        }
        let now = std::time::Instant::now();
        if !force
            && let Some(last) = self.krita_suite.transform.last_preview_at
            && now.duration_since(last) < std::time::Duration::from_millis(33)
        {
            return true;
        }
        let result = {
            let Some((_, base)) = self.krita_suite.transform.preview_base.as_ref() else {
                return false;
            };
            if self.krita_suite.transform.is_identity() {
                base.clone()
            } else {
                self.compute_advanced_transform_surface(base).1
            }
        };
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
            layer.surface = result;
        }
        self.krita_suite.transform.last_preview_sig = Some(sig);
        self.krita_suite.transform.last_preview_at = Some(now);
        self.gpu_dirty = true;
        self.clear_partial_upload();
        false
    }

    pub(crate) fn apply_advanced_transform(&mut self) {
        if self.doc.active_layer().is_group() {
            self.status = "Advanced Transform: select a bitmap layer.".to_owned();
            return;
        }
        let src = self.doc.active_layer().surface.clone();
        let (label, result) = self.compute_advanced_transform_surface(&src);
        let _ = Rgba8::TRANSPARENT;
        self.record_before_labeled(label);
        self.doc.active_layer_mut().surface = result;
        self.dirty = true;
        self.gpu_dirty = true;
        self.clear_partial_upload();
        self.status = format!("{label} applied");
    }

    fn show_drawing_assistants_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_assistants_docker {
            return;
        }
        let mut open = true;
        let accent = self.accent_color();
        let w = self.doc.width().max(1) as f32;
        let h = self.doc.height().max(1) as f32;
        egui::Window::new("Drawing Assistants")
            .id(egui::Id::new("vpaint_drawing_assistants_docker"))
            .open(&mut open)
            .default_width(300.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.checkbox(
                    &mut self.krita_suite.assistants_snap,
                    "Snap brush strokes to assistants",
                );
                ui.separator();
                ui.label("Add Assistant:");
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::small_button(ui, "+ Ruler").clicked() {
                        self.krita_suite.assistants.push(vpaint_core::DrawingAssistant {
                            name: format!("Ruler {}", self.krita_suite.assistants.len() + 1),
                            kind: vpaint_core::AssistantKind::Ruler {
                                a: (w * 0.15, h * 0.5),
                                b: (w * 0.85, h * 0.5),
                            },
                            visible: true,
                            snap_enabled: true,
                        });
                    }
                    if crate::theme::small_button(ui, "+ Parallel").clicked() {
                        self.krita_suite.assistants.push(vpaint_core::DrawingAssistant {
                            name: format!("Parallel {}", self.krita_suite.assistants.len() + 1),
                            kind: vpaint_core::AssistantKind::ParallelRuler {
                                a: (w * 0.2, h * 0.2),
                                b: (w * 0.8, h * 0.4),
                            },
                            visible: true,
                            snap_enabled: true,
                        });
                    }
                    if crate::theme::small_button(ui, "+ Vanishing Pt").clicked() {
                        self.krita_suite.assistants.push(vpaint_core::DrawingAssistant {
                            name: format!("VP {}", self.krita_suite.assistants.len() + 1),
                            kind: vpaint_core::AssistantKind::VanishingPoint {
                                vp: (w * 0.5, h * 0.42),
                            },
                            visible: true,
                            snap_enabled: true,
                        });
                    }
                    if crate::theme::small_button(ui, "+ 2-Pt Persp").clicked() {
                        self.krita_suite.assistants.push(vpaint_core::DrawingAssistant {
                            name: format!("2-Pt {}", self.krita_suite.assistants.len() + 1),
                            kind: vpaint_core::AssistantKind::TwoPointPerspective {
                                vp_left: (w * 0.08, h * 0.45),
                                vp_right: (w * 0.92, h * 0.45),
                            },
                            visible: true,
                            snap_enabled: true,
                        });
                    }
                    if crate::theme::small_button(ui, "+ Ellipse").clicked() {
                        self.krita_suite.assistants.push(vpaint_core::DrawingAssistant {
                            name: format!("Ellipse {}", self.krita_suite.assistants.len() + 1),
                            kind: vpaint_core::AssistantKind::Ellipse {
                                center: (w * 0.5, h * 0.5),
                                rx: w * 0.28,
                                ry: h * 0.2,
                                angle_deg: 0.0,
                            },
                            visible: true,
                            snap_enabled: true,
                        });
                    }
                    if crate::theme::small_button(ui, "+ Concentric").clicked() {
                        self.krita_suite.assistants.push(vpaint_core::DrawingAssistant {
                            name: format!("Concentric {}", self.krita_suite.assistants.len() + 1),
                            kind: vpaint_core::AssistantKind::ConcentricCircles {
                                center: (w * 0.5, h * 0.5),
                            },
                            visible: true,
                            snap_enabled: true,
                        });
                    }
                });
                ui.separator();
                let mut remove_idx = None;
                for (i, a) in self.krita_suite.assistants.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut a.visible, "");
                        ui.checkbox(&mut a.snap_enabled, "Snap");
                        ui.label(format!("{} ({})", a.name, a.label()));
                        if crate::theme::small_button(ui, "✕").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if let Some(i) = remove_idx {
                    self.krita_suite.assistants.remove(i);
                }
                if !self.krita_suite.assistants.is_empty()
                    && crate::theme::small_button(ui, "Clear All Assistants").clicked()
                {
                    self.krita_suite.assistants.clear();
                }
            });
        if !open {
            self.krita_suite.show_assistants_docker = false;
        }
    }

    fn show_manga_studio_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.manga.open {
            return;
        }
        let mut open = true;
        let accent = self.accent_color();
        let mut create_panels = false;
        let mut create_screentone = false;
        let mut create_bubble = false;
        egui::Window::new("Manga & Comic Studio (漫画)")
            .id(egui::Id::new("vpaint_manga_studio_docker"))
            .open(&mut open)
            .default_width(320.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.strong("Panel Templates");
                egui::ComboBox::from_id_salt("vpaint_manga_panel_tpl")
                    .selected_text(self.krita_suite.manga.panel_template.label())
                    .show_ui(ui, |ui| {
                        for tpl in vpaint_core::MangaPanelTemplate::ALL {
                            crate::theme::selectable_value(
                                ui,
                                &mut self.krita_suite.manga.panel_template,
                                tpl,
                                tpl.label(),
                            );
                        }
                    });
                ui.add(
                    egui::Slider::new(&mut self.krita_suite.manga.panel_margin, 0..=120)
                        .text("Page margin (px)"),
                );
                ui.add(
                    egui::Slider::new(&mut self.krita_suite.manga.panel_border, 1..=16)
                        .text("Frame border (px)"),
                );
                if crate::theme::button(ui, "Add Manga Panels Layer").clicked() {
                    create_panels = true;
                }

                ui.separator();
                ui.strong("Screentones & Speed Lines");
                egui::ComboBox::from_id_salt("vpaint_manga_screentone_kind")
                    .selected_text(self.krita_suite.manga.screentone_kind.label())
                    .show_ui(ui, |ui| {
                        for k in vpaint_core::ScreentoneKind::ALL {
                            crate::theme::selectable_value(
                                ui,
                                &mut self.krita_suite.manga.screentone_kind,
                                k,
                                k.label(),
                            );
                        }
                    });
                ui.add(
                    egui::Slider::new(&mut self.krita_suite.manga.screentone_spacing, 3.0..=32.0)
                        .text("Spacing")
                        .fixed_decimals(1),
                );
                ui.add(
                    egui::Slider::new(&mut self.krita_suite.manga.screentone_density, 0.1..=0.9)
                        .text("Density")
                        .fixed_decimals(2),
                );
                ui.add(
                    egui::Slider::new(&mut self.krita_suite.manga.screentone_angle, -90.0..=90.0)
                        .text("Angle")
                        .suffix("°")
                        .fixed_decimals(0),
                );
                if crate::theme::button(ui, "Add Screentone Layer").clicked() {
                    create_screentone = true;
                }

                ui.separator();
                ui.strong("Speech Bubbles");
                egui::ComboBox::from_id_salt("vpaint_manga_bubble_style")
                    .selected_text(self.krita_suite.manga.bubble_style.label())
                    .show_ui(ui, |ui| {
                        for s in vpaint_core::SpeechBubbleStyle::ALL {
                            crate::theme::selectable_value(
                                ui,
                                &mut self.krita_suite.manga.bubble_style,
                                s,
                                s.label(),
                            );
                        }
                    });
                ui.add(
                    egui::Slider::new(&mut self.krita_suite.manga.bubble_border, 1..=12)
                        .text("Outline (px)"),
                );
                if crate::theme::button(ui, "Stamp Speech Bubble on Active Layer").clicked() {
                    create_bubble = true;
                }
            });

        if create_panels {
            let w = self.doc.width();
            let h = self.doc.height();
            let surf = vpaint_core::render_manga_panels(
                w,
                h,
                self.krita_suite.manga.panel_template,
                self.krita_suite.manga.panel_margin,
                self.krita_suite.manga.panel_border,
                self.color,
                Rgba8::TRANSPARENT,
            );
            self.record_before_labeled("Manga: add panels");
            let idx = self.doc.add_layer(format!(
                "Panels ({})",
                self.krita_suite.manga.panel_template.label()
            ));
            self.doc.layers_mut()[idx].surface = surf;
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Manga panels layer added".to_owned();
        }
        if create_screentone {
            let w = self.doc.width();
            let h = self.doc.height();
            let surf = vpaint_core::render_screentone(
                w,
                h,
                self.krita_suite.manga.screentone_kind,
                self.krita_suite.manga.screentone_spacing,
                self.krita_suite.manga.screentone_density,
                self.krita_suite.manga.screentone_angle,
                self.color,
            );
            self.record_before_labeled("Manga: add screentone");
            let idx = self.doc.add_layer(format!(
                "Tone ({})",
                self.krita_suite.manga.screentone_kind.label()
            ));
            self.doc.layers_mut()[idx].surface = surf;
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Manga screentone layer added".to_owned();
        }
        if create_bubble && !self.doc.active_layer().is_group() {
            let w = self.doc.width();
            let h = self.doc.height();
            let rect = self.doc.selection().and_then(|s| s.bounds()).unwrap_or_else(|| {
                vpaint_core::Rect::new(
                    (w / 4) as i32,
                    (h / 5) as i32,
                    (w / 2).max(32),
                    (h / 3).max(24),
                )
            });
            let tail = (self.krita_suite.manga.bubble_style
                != vpaint_core::SpeechBubbleStyle::NarrationBox)
                .then_some(vpaint_core::Point::new(
                    rect.x + (rect.width as i32 / 3),
                    rect.bottom() + (rect.height as i32 / 3),
                ));
            self.record_before_labeled("Manga: speech bubble");
            vpaint_core::render_speech_bubble(
                &mut self.doc.active_layer_mut().surface,
                rect,
                self.krita_suite.manga.bubble_style,
                tail,
                Rgba8::WHITE,
                self.color,
                self.krita_suite.manga.bubble_border,
            );
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Speech bubble stamped".to_owned();
        }
        if !open {
            self.krita_suite.manga.open = false;
        }
    }

    pub(crate) fn paint_assistants_overlay(
        &self,
        painter: &egui::Painter,
        canvas_rect: egui::Rect,
    ) {
        if self.krita_suite.assistants.is_empty() {
            return;
        }
        let p = painter.with_clip_rect(canvas_rect);
        let accent = self.accent_color();
        let guide = egui::Stroke::new(
            1.2_f32,
            egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 190),
        );
        let faint = egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 95),
        );
        let doc_w = self.doc.width().max(1) as f32;
        let doc_h = self.doc.height().max(1) as f32;

        for a in &self.krita_suite.assistants {
            if !a.visible {
                continue;
            }
            match a.kind {
                vpaint_core::AssistantKind::Ruler { a: pa, b: pb }
                | vpaint_core::AssistantKind::ParallelRuler { a: pa, b: pb } => {
                    let sa = self.doc_pos_to_screen(pa.0, pa.1);
                    let sb = self.doc_pos_to_screen(pb.0, pb.1);
                    let dir = (sb - sa).normalized();
                    let span = canvas_rect.width().hypot(canvas_rect.height());
                    p.line_segment([sa - dir * span, sb + dir * span], guide);
                    p.circle_stroke(sa, 4.0_f32, guide);
                    p.circle_stroke(sb, 4.0_f32, guide);
                }
                vpaint_core::AssistantKind::VanishingPoint { vp } => {
                    let svp = self.doc_pos_to_screen(vp.0, vp.1);
                    p.circle_stroke(svp, 5.0_f32, guide);
                    for i in 0..12 {
                        let ang = (i as f32 / 12.0) * std::f32::consts::TAU;
                        let (s, c) = ang.sin_cos();
                        let end = self.doc_pos_to_screen(
                            vp.0 + c * doc_w.max(doc_h),
                            vp.1 + s * doc_w.max(doc_h),
                        );
                        p.line_segment([svp, end], faint);
                    }
                }
                vpaint_core::AssistantKind::TwoPointPerspective { vp_left, vp_right } => {
                    let sl = self.doc_pos_to_screen(vp_left.0, vp_left.1);
                    let sr = self.doc_pos_to_screen(vp_right.0, vp_right.1);
                    p.line_segment([sl, sr], guide);
                    for vp in [vp_left, vp_right] {
                        let svp = self.doc_pos_to_screen(vp.0, vp.1);
                        p.circle_stroke(svp, 5.0_f32, guide);
                        for i in 0..8 {
                            let ang = (i as f32 / 8.0) * std::f32::consts::TAU;
                            let (s, c) = ang.sin_cos();
                            let end = self.doc_pos_to_screen(
                                vp.0 + c * doc_w.max(doc_h),
                                vp.1 + s * doc_w.max(doc_h),
                            );
                            p.line_segment([svp, end], faint);
                        }
                    }
                }
                vpaint_core::AssistantKind::Ellipse {
                    center,
                    rx,
                    ry,
                    angle_deg,
                } => {
                    let (sin_a, cos_a) = angle_deg.to_radians().sin_cos();
                    let steps = 48;
                    let mut prev = None;
                    for i in 0..=steps {
                        let th = (i as f32 / steps as f32) * std::f32::consts::TAU;
                        let ex = rx * th.cos();
                        let ey = ry * th.sin();
                        let pt = self.doc_pos_to_screen(
                            center.0 + ex * cos_a - ey * sin_a,
                            center.1 + ex * sin_a + ey * cos_a,
                        );
                        if let Some(pr) = prev {
                            p.line_segment([pr, pt], guide);
                        }
                        prev = Some(pt);
                    }
                }
                vpaint_core::AssistantKind::ConcentricCircles { center } => {
                    let sc = self.doc_pos_to_screen(center.0, center.1);
                    p.circle_stroke(sc, 4.0_f32, guide);
                    for r_frac in [0.15_f32, 0.3, 0.45] {
                        let r_screen = r_frac * doc_w.min(doc_h) * self.zoom;
                        p.circle_stroke(sc, r_screen, faint);
                    }
                }
            }
        }
    }

    fn show_layer_styles_dialog(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_layer_styles {
            return;
        }
        let mut open = true;
        let mut apply_now = false;
        let accent = self.accent_color();
        egui::Window::new("Layer Styles (Drop Shadow / Stroke / Glow / Overlay)")
            .id(egui::Id::new("vpaint_layer_styles_dialog"))
            .open(&mut open)
            .default_width(320.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                let cfg = &mut self.krita_suite.layer_style_cfg;
                ui.checkbox(&mut cfg.drop_shadow.enabled, "Drop Shadow");
                if cfg.drop_shadow.enabled {
                    ui.add(egui::Slider::new(&mut cfg.drop_shadow.offset_x, -40..=40).text("Offset X"));
                    ui.add(egui::Slider::new(&mut cfg.drop_shadow.offset_y, -40..=40).text("Offset Y"));
                    ui.add(egui::Slider::new(&mut cfg.drop_shadow.radius, 0..=24).text("Blur Radius"));
                    ui.add(
                        egui::Slider::new(&mut cfg.drop_shadow.opacity, 0.05..=1.0)
                            .text("Opacity")
                            .fixed_decimals(2),
                    );
                }
                ui.separator();
                ui.checkbox(&mut cfg.stroke.enabled, "Outer Stroke");
                if cfg.stroke.enabled {
                    ui.add(egui::Slider::new(&mut cfg.stroke.width, 1..=20).text("Width (px)"));
                    if crate::theme::small_button(ui, "Use Primary Color for Stroke").clicked() {
                        cfg.stroke.color = self.color;
                    }
                }
                ui.separator();
                ui.checkbox(&mut cfg.outer_glow.enabled, "Outer Glow");
                if cfg.outer_glow.enabled {
                    ui.add(egui::Slider::new(&mut cfg.outer_glow.radius, 1..=24).text("Glow Radius"));
                    ui.add(
                        egui::Slider::new(&mut cfg.outer_glow.opacity, 0.05..=1.0)
                            .text("Opacity")
                            .fixed_decimals(2),
                    );
                    if crate::theme::small_button(ui, "Use Primary Color for Glow").clicked() {
                        cfg.outer_glow.color = self.color;
                    }
                }
                ui.separator();
                ui.checkbox(&mut cfg.color_overlay.enabled, "Color Overlay");
                if cfg.color_overlay.enabled {
                    ui.add(
                        egui::Slider::new(&mut cfg.color_overlay.opacity, 0.05..=1.0)
                            .text("Opacity")
                            .fixed_decimals(2),
                    );
                    if crate::theme::small_button(ui, "Use Primary Color for Overlay").clicked() {
                        cfg.color_overlay.color = self.color;
                    }
                }
                ui.separator();
                if crate::theme::button(ui, "Apply Layer Styles to Active Layer").clicked() {
                    apply_now = true;
                }
            });
        if apply_now && !self.doc.active_layer().is_group() {
            let src = self.doc.active_layer().surface.clone();
            let styled = vpaint_core::apply_layer_styles(&src, &self.krita_suite.layer_style_cfg);
            self.record_before_labeled("Layer: Apply Layer Styles");
            self.doc.active_layer_mut().surface = styled;
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Layer Styles applied".to_owned();
            open = false;
        }
        if !open {
            self.krita_suite.show_layer_styles = false;
        }
    }

    fn show_vector_layer_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_vector_docker {
            return;
        }
        let mut open = true;
        let mut rasterize_to_layer = false;
        let accent = self.accent_color();
        let w = self.doc.width().max(1) as f32;
        let h = self.doc.height().max(1) as f32;
        let primary = self.color;
        let secondary = self.color2;

        egui::Window::new("Vector Layer Studio")
            .id(egui::Id::new("vpaint_vector_layer_docker"))
            .open(&mut open)
            .default_width(330.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::small_button(ui, "+ Rect").clicked() {
                        let n = self.krita_suite.vector_layer.objects.len() + 1;
                        self.krita_suite.vector_layer.objects.push(vpaint_core::VectorObject {
                            name: format!("Rect {n}"),
                            kind: vpaint_core::VectorObjectKind::Rect {
                                x: w * 0.25,
                                y: h * 0.25,
                                width: w * 0.5,
                                height: h * 0.35,
                                corner_radius: 8.0,
                            },
                            fill: Some(primary),
                            stroke: Some(secondary),
                            stroke_width: 3.0,
                            visible: true,
                        });
                        self.krita_suite.selected_vector_idx =
                            self.krita_suite.vector_layer.objects.len().saturating_sub(1);
                    }
                    if crate::theme::small_button(ui, "+ Ellipse").clicked() {
                        let n = self.krita_suite.vector_layer.objects.len() + 1;
                        self.krita_suite.vector_layer.objects.push(vpaint_core::VectorObject {
                            name: format!("Ellipse {n}"),
                            kind: vpaint_core::VectorObjectKind::Ellipse {
                                cx: w * 0.5,
                                cy: h * 0.5,
                                rx: w * 0.22,
                                ry: h * 0.18,
                            },
                            fill: Some(primary),
                            stroke: Some(secondary),
                            stroke_width: 3.0,
                            visible: true,
                        });
                        self.krita_suite.selected_vector_idx =
                            self.krita_suite.vector_layer.objects.len().saturating_sub(1);
                    }
                    if crate::theme::small_button(ui, "+ Line").clicked() {
                        let n = self.krita_suite.vector_layer.objects.len() + 1;
                        self.krita_suite.vector_layer.objects.push(vpaint_core::VectorObject {
                            name: format!("Line {n}"),
                            kind: vpaint_core::VectorObjectKind::Line {
                                x0: w * 0.15,
                                y0: h * 0.5,
                                x1: w * 0.85,
                                y1: h * 0.5,
                            },
                            fill: None,
                            stroke: Some(primary),
                            stroke_width: 4.0,
                            visible: true,
                        });
                        self.krita_suite.selected_vector_idx =
                            self.krita_suite.vector_layer.objects.len().saturating_sub(1);
                    }
                });
                ui.separator();
                let mut remove_idx = None;
                for i in 0..self.krita_suite.vector_layer.objects.len() {
                    let obj = &mut self.krita_suite.vector_layer.objects[i];
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut obj.visible, "");
                        let sel = i == self.krita_suite.selected_vector_idx;
                        if ui
                            .selectable_label(sel, format!("{} ({})", obj.name, obj.label()))
                            .clicked()
                        {
                            self.krita_suite.selected_vector_idx = i;
                        }
                        if crate::theme::small_button(ui, "✕").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if let Some(i) = remove_idx {
                    self.krita_suite.vector_layer.objects.remove(i);
                    self.krita_suite.selected_vector_idx =
                        self.krita_suite.selected_vector_idx.saturating_sub(1);
                }
                if let Some(obj) = self
                    .krita_suite
                    .vector_layer
                    .objects
                    .get_mut(self.krita_suite.selected_vector_idx)
                {
                    ui.separator();
                    ui.strong(format!("Edit: {}", obj.name));
                    ui.add(
                        egui::Slider::new(&mut obj.stroke_width, 1.0..=32.0)
                            .text("Stroke width")
                            .fixed_decimals(1),
                    );
                    ui.horizontal(|ui| {
                        if crate::theme::small_button(ui, "←").clicked() {
                            obj.translate(-10.0, 0.0);
                        }
                        if crate::theme::small_button(ui, "→").clicked() {
                            obj.translate(10.0, 0.0);
                        }
                        if crate::theme::small_button(ui, "↑").clicked() {
                            obj.translate(0.0, -10.0);
                        }
                        if crate::theme::small_button(ui, "↓").clicked() {
                            obj.translate(0.0, 10.0);
                        }
                        if crate::theme::small_button(ui, "Fill=Primary").clicked() {
                            obj.fill = Some(primary);
                        }
                    });
                }
                ui.separator();
                if crate::theme::button(ui, "Rasterize Vector Objects to New Layer").clicked() {
                    rasterize_to_layer = true;
                }
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.krita_suite.vector_svg_export_path)
                            .hint_text("export.svg path…")
                            .desired_width(180.0),
                    );
                    if crate::theme::small_button(ui, "Export SVG").clicked() {
                        let path = self.krita_suite.vector_svg_export_path.trim();
                        if !path.is_empty() {
                            let svg = self
                                .krita_suite
                                .vector_layer
                                .to_svg(self.doc.width(), self.doc.height());
                            match std::fs::write(path, svg) {
                                Ok(()) => self.status = format!("Exported SVG to {path}"),
                                Err(e) => self.status = format!("SVG export failed: {e}"),
                            }
                        }
                    }
                });
            });

        if rasterize_to_layer && !self.krita_suite.vector_layer.objects.is_empty() {
            let surf = self
                .krita_suite
                .vector_layer
                .rasterize(self.doc.width(), self.doc.height());
            self.record_before_labeled("Vector: Rasterize Layer");
            let idx = self.doc.add_layer("Vector Layer".to_owned());
            self.doc.layers_mut()[idx].surface = surf;
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Vector layer rasterized".to_owned();
        }
        if !open {
            self.krita_suite.show_vector_docker = false;
        }
    }

    fn show_color_gamut_hdr_studio(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_color_studio {
            return;
        }
        let mut open = true;
        let mut apply_gamut = false;
        let mut apply_hdr = false;
        let accent = self.accent_color();
        let cmyk = vpaint_core::rgba_to_cmyk(self.color);

        egui::Window::new("Gamut Masking, Linear HDR & CMYK")
            .id(egui::Id::new("vpaint_color_gamut_hdr_studio"))
            .open(&mut open)
            .default_width(320.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.strong("CMYK Readout (Primary Color)");
                ui.label(format!(
                    "C {:.0}%  M {:.0}%  Y {:.0}%  K {:.0}%",
                    cmyk[0] * 100.0,
                    cmyk[1] * 100.0,
                    cmyk[2] * 100.0,
                    cmyk[3] * 100.0
                ));
                ui.separator();
                ui.strong("Gamut Masking (Color Harmony)");
                egui::ComboBox::from_id_salt("vpaint_gamut_mask_kind")
                    .selected_text(self.krita_suite.gamut_mask.label())
                    .show_ui(ui, |ui| {
                        for m in vpaint_core::GamutMaskKind::ALL {
                            crate::theme::selectable_value(
                                ui,
                                &mut self.krita_suite.gamut_mask,
                                m,
                                m.label(),
                            );
                        }
                    });
                ui.add(
                    egui::Slider::new(&mut self.krita_suite.gamut_anchor_hue, 0.0..=360.0)
                        .text("Anchor Hue")
                        .suffix("°")
                        .fixed_decimals(0),
                );
                if crate::theme::button(ui, "Apply Gamut Mask to Active Layer").clicked() {
                    apply_gamut = true;
                }
                ui.separator();
                ui.strong("32-bit Linear Float ACES HDR Tonemap");
                ui.add(
                    egui::Slider::new(&mut self.krita_suite.hdr_exposure_ev, -4.0..=4.0)
                        .text("Exposure")
                        .suffix(" EV")
                        .fixed_decimals(2),
                );
                if crate::theme::button(ui, "Apply Linear ACES Tonemap").clicked() {
                    apply_hdr = true;
                }
            });

        if apply_gamut && !self.doc.active_layer().is_group() {
            let out = vpaint_core::apply_gamut_mask_to_surface(
                &self.doc.active_layer().surface,
                self.krita_suite.gamut_mask,
                self.krita_suite.gamut_anchor_hue,
            );
            self.record_before_labeled("Color: Gamut Mask");
            self.doc.active_layer_mut().surface = out;
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Gamut Mask applied".to_owned();
        }
        if apply_hdr && !self.doc.active_layer().is_group() {
            let hdr = vpaint_core::SurfaceF32::from_srgb_surface(&self.doc.active_layer().surface);
            let out = hdr.to_srgb_surface_tonemapped(self.krita_suite.hdr_exposure_ev);
            self.record_before_labeled("Color: Linear HDR ACES Tonemap");
            self.doc.active_layer_mut().surface = out;
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Linear HDR ACES Tonemap applied".to_owned();
        }
        if !open {
            self.krita_suite.show_color_studio = false;
        }
    }

    fn show_macro_recorder_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_macro_recorder {
            return;
        }
        let mut open = true;
        let mut run_now = false;
        let accent = self.accent_color();
        egui::Window::new("Action Macro Recorder & Batch Runner")
            .id(egui::Id::new("vpaint_macro_recorder_docker"))
            .open(&mut open)
            .default_width(330.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.label("Add Action Step:");
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::small_button(ui, "+ Flip H").clicked() {
                        self.krita_suite
                            .macro_steps
                            .push(vpaint_core::MacroStep::FlipHorizontal);
                    }
                    if crate::theme::small_button(ui, "+ Flip V").clicked() {
                        self.krita_suite
                            .macro_steps
                            .push(vpaint_core::MacroStep::FlipVertical);
                    }
                    if crate::theme::small_button(ui, "+ HDR Tonemap").clicked() {
                        self.krita_suite.macro_steps.push(vpaint_core::MacroStep::HdrTonemap {
                            exposure_ev: self.krita_suite.hdr_exposure_ev,
                        });
                    }
                    if crate::theme::small_button(ui, "+ Gamut Mask").clicked() {
                        self.krita_suite.macro_steps.push(vpaint_core::MacroStep::ApplyGamutMask {
                            mask: self.krita_suite.gamut_mask,
                            anchor_hue_deg: self.krita_suite.gamut_anchor_hue,
                        });
                    }
                    if crate::theme::small_button(ui, "+ Layer Styles").clicked() {
                        self.krita_suite.macro_steps.push(
                            vpaint_core::MacroStep::ApplyLayerStyles(
                                self.krita_suite.layer_style_cfg,
                            ),
                        );
                    }
                });
                ui.separator();
                let mut remove_idx = None;
                for (i, step) in self.krita_suite.macro_steps.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}. {}", i + 1, step.label()));
                        if crate::theme::small_button(ui, "✕").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if let Some(i) = remove_idx {
                    self.krita_suite.macro_steps.remove(i);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.krita_suite.macro_steps.is_empty(),
                            crate::theme::CornerButton::new("Run Macro on Active Layer"),
                        )
                        .clicked()
                    {
                        run_now = true;
                    }
                    if !self.krita_suite.macro_steps.is_empty()
                        && crate::theme::small_button(ui, "Clear").clicked()
                    {
                        self.krita_suite.macro_steps.clear();
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.krita_suite.macro_json_path)
                            .hint_text("macro.json path…")
                            .desired_width(160.0),
                    );
                    if crate::theme::small_button(ui, "Save").clicked() {
                        let path = self.krita_suite.macro_json_path.trim();
                        if !path.is_empty() {
                            let m = vpaint_core::ActionMacro {
                                name: "Custom Macro".to_owned(),
                                steps: self.krita_suite.macro_steps.clone(),
                            };
                            if let Ok(json) = serde_json::to_string_pretty(&m) {
                                let _ = std::fs::write(path, json);
                                self.status = format!("Saved macro to {path}");
                            }
                        }
                    }
                    if crate::theme::small_button(ui, "Load").clicked() {
                        let path = self.krita_suite.macro_json_path.trim();
                        if let Ok(raw) = std::fs::read_to_string(path)
                            && let Ok(m) = serde_json::from_str::<vpaint_core::ActionMacro>(&raw)
                        {
                            self.krita_suite.macro_steps = m.steps;
                            self.status = format!("Loaded macro from {path}");
                        }
                    }
                });
            });

        if run_now && !self.doc.active_layer().is_group() {
            let out = vpaint_core::run_macro_on_surface(
                &self.doc.active_layer().surface,
                &self.krita_suite.macro_steps,
            );
            self.record_before_labeled("Macro: Run Actions");
            self.doc.active_layer_mut().surface = out;
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!(
                "Macro executed ({} steps)",
                self.krita_suite.macro_steps.len()
            );
        }
        if !open {
            self.krita_suite.show_macro_recorder = false;
        }
    }
}
