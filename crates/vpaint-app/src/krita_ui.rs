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
            return;
        }
        let mut open = true;
        let mut apply_now = false;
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
                ui.separator();
                match self.krita_suite.transform.mode {
                    AdvancedTransformMode::Perspective => {
                        let names = ["Top-Left", "Top-Right", "Bottom-Right", "Bottom-Left"];
                        for (i, label) in names.iter().enumerate() {
                            ui.label(*label);
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Slider::new(
                                        &mut self.krita_suite.transform.corners[i].0,
                                        -0.45..=0.45,
                                    )
                                    .text("dX")
                                    .fixed_decimals(2),
                                );
                                ui.add(
                                    egui::Slider::new(
                                        &mut self.krita_suite.transform.corners[i].1,
                                        -0.45..=0.45,
                                    )
                                    .text("dY")
                                    .fixed_decimals(2),
                                );
                            });
                        }
                    }
                    AdvancedTransformMode::WarpMesh => {
                        ui.add(
                            egui::Slider::new(
                                &mut self.krita_suite.transform.warp_center.0,
                                -0.45..=0.45,
                            )
                            .text("Center Shift X")
                            .fixed_decimals(2),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.krita_suite.transform.warp_center.1,
                                -0.45..=0.45,
                            )
                            .text("Center Shift Y")
                            .fixed_decimals(2),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.krita_suite.transform.warp_bulge,
                                -0.35..=0.35,
                            )
                            .text("Edge Bulge")
                            .fixed_decimals(2),
                        );
                    }
                    AdvancedTransformMode::Cage => {
                        let names = ["North", "East", "South", "West"];
                        for (i, label) in names.iter().enumerate() {
                            ui.label(*label);
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Slider::new(
                                        &mut self.krita_suite.transform.cage_pull[i].0,
                                        -0.4..=0.4,
                                    )
                                    .text("dX")
                                    .fixed_decimals(2),
                                );
                                ui.add(
                                    egui::Slider::new(
                                        &mut self.krita_suite.transform.cage_pull[i].1,
                                        -0.4..=0.4,
                                    )
                                    .text("dY")
                                    .fixed_decimals(2),
                                );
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
                        self.krita_suite.transform = AdvancedTransformState {
                            open: true,
                            mode,
                            ..Default::default()
                        };
                    }
                });
            });
        if apply_now {
            self.apply_advanced_transform();
            open = false;
        }
        if !open {
            self.krita_suite.transform.open = false;
        }
    }

    pub(crate) fn apply_advanced_transform(&mut self) {
        if self.doc.active_layer().is_group() {
            self.status = "Advanced Transform: select a bitmap layer.".to_owned();
            return;
        }
        let src = self.doc.active_layer().surface.clone();
        let w = src.width().max(1) as f32;
        let h = src.height().max(1) as f32;
        let wm1 = (src.width().saturating_sub(1)).max(1) as f32;
        let hm1 = (src.height().saturating_sub(1)).max(1) as f32;
        let state = self.krita_suite.transform.clone();
        let (label, result) = match state.mode {
            AdvancedTransformMode::Perspective => {
                let base = [(0.0, 0.0), (wm1, 0.0), (wm1, hm1), (0.0, hm1)];
                let quad = [
                    (base[0].0 + state.corners[0].0 * w, base[0].1 + state.corners[0].1 * h),
                    (base[1].0 + state.corners[1].0 * w, base[1].1 + state.corners[1].1 * h),
                    (base[2].0 + state.corners[2].0 * w, base[2].1 + state.corners[2].1 * h),
                    (base[3].0 + state.corners[3].0 * w, base[3].1 + state.corners[3].1 * h),
                ];
                (
                    "Transform: Perspective",
                    vpaint_core::perspective_transform(&src, quad),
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
                    vpaint_core::warp_mesh_transform(&src, 2, 2, &grid),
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
                    vpaint_core::cage_transform(&src, &src_cage, &dst_cage),
                )
            }
        };
        let _ = Rgba8::TRANSPARENT;
        self.record_before_labeled(label);
        self.doc.active_layer_mut().surface = result;
        self.dirty = true;
        self.gpu_dirty = true;
        self.status = format!("{label} applied");
    }
}
