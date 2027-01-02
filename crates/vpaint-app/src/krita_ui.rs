//! Krita-parity dockers & dialogs: Reference Images Docker, Advanced Transform
//! (Perspective / Warp Mesh / Cage), Drawing Assistants, Manga Pack, Layer
//! Styles, Vector Layers, Gamut Masking, and Macro Recorder.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui;
use vpaint_core::{Point, Rect, Rgba8, Surface};

use crate::app::{EditorApp, FileDialog};

const LIVE_PREVIEW_THROTTLE: Duration = Duration::from_millis(33);

#[derive(Clone)]
pub(crate) struct ReferenceImageEntry {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) surface: Surface,
    pub(crate) texture: Option<egui::TextureHandle>,
    pub(crate) grayscale_texture: Option<egui::TextureHandle>,
    pub(crate) opacity: f32,
    /// Zoom multiplier relative to fit-to-window (`1.0` = fills the viewport).
    pub(crate) zoom: f32,
    /// Normalized pan offset in screen pixels when zoomed in.
    pub(crate) pan: egui::Vec2,
    pub(crate) grayscale: bool,
    pub(crate) flip_h: bool,
    pub(crate) flip_v: bool,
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
    pub(crate) last_preview_at: Option<Instant>,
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
        let mut hasher = DefaultHasher::new();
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MangaStudioTab {
    #[default]
    Panels,
    Screentone,
    Bubble,
}

#[derive(Clone, Debug)]
pub(crate) struct MangaStudioState {
    pub(crate) open: bool,
    pub(crate) tab: MangaStudioTab,
    pub(crate) live_preview: bool,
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
            tab: MangaStudioTab::Panels,
            live_preview: true,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ColorStudioMode {
    #[default]
    GamutMask,
    LinearHdr,
}

pub(crate) struct KritaSuiteState {
    pub(crate) show_reference_docker: bool,
    pub(crate) ref_fullscreen: bool,
    pub(crate) ref_show_controls: bool,
    pub(crate) next_reference_id: u64,
    pub(crate) references: Vec<ReferenceImageEntry>,
    pub(crate) active_reference: usize,
    pub(crate) transform: AdvancedTransformState,
    pub(crate) show_assistants_docker: bool,
    pub(crate) assistants: Vec<vpaint_core::DrawingAssistant>,
    pub(crate) assistants_snap: bool,
    pub(crate) stroke_origin_doc: Option<(f32, f32)>,
    pub(crate) manga: MangaStudioState,
    pub(crate) manga_preview_sig: Option<u64>,
    pub(crate) manga_preview_tex: Option<egui::TextureHandle>,
    pub(crate) show_layer_styles: bool,
    pub(crate) layer_styles_live_preview: bool,
    pub(crate) layer_style_cfg: vpaint_core::LayerStyleConfig,
    pub(crate) layer_styles_preview_base: Option<(Vec<usize>, Surface)>,
    pub(crate) layer_styles_preview_sig: Option<u64>,
    pub(crate) layer_styles_preview_at: Option<Instant>,
    pub(crate) show_vector_docker: bool,
    pub(crate) vector_live_preview: bool,
    pub(crate) vector_select_after_rasterize: bool,
    pub(crate) vector_layer: vpaint_core::VectorLayer,
    pub(crate) selected_vector_idx: usize,
    pub(crate) show_color_studio: bool,
    pub(crate) color_studio_mode: ColorStudioMode,
    pub(crate) color_studio_live_preview: bool,
    pub(crate) color_studio_preview_base: Option<(Vec<usize>, Surface)>,
    pub(crate) color_studio_preview_sig: Option<u64>,
    pub(crate) color_studio_preview_at: Option<Instant>,
    pub(crate) gamut_mask: vpaint_core::GamutMaskKind,
    pub(crate) gamut_anchor_hue: f32,
    pub(crate) hdr_exposure_ev: f32,
    pub(crate) show_macro_recorder: bool,
    pub(crate) macro_recording: bool,
    pub(crate) macro_replaying: bool,
    pub(crate) macro_draft_name: String,
    pub(crate) macro_steps: Vec<vpaint_core::MacroStep>,
    pub(crate) macro_active_stroke: Option<(Vec<(i32, i32)>, Rgba8, f32, f32, f32, bool)>,
    pub(crate) macro_record_snapshot: Option<(u64, usize, Vec<usize>, Surface)>,
    pub(crate) macro_record_view_state: Option<(vpaint_core::SymmetryMode, bool, bool, bool)>,
    pub(crate) macro_recorded_depths: Vec<(usize, usize)>,
    pub(crate) macro_undone_steps: Vec<(usize, vpaint_core::MacroStep)>,
    pub(crate) macro_hotkey_capture: Option<usize>,
    pub(crate) macro_hotkey_error: Option<String>,
    pub(crate) macro_feedback: Option<(bool, String)>,
    pub(crate) macro_editing_idx: Option<usize>,
    pub(crate) macro_draft_folder: Option<String>,
    pub(crate) macro_folder_filter: MacroFolderFilter,
    pub(crate) macro_search_query: String,
    pub(crate) macro_new_folder_open: bool,
    pub(crate) macro_new_folder_name: String,
    pub(crate) macro_rename_folder_target: Option<String>,
    pub(crate) macro_rename_folder_input: String,
    pub(crate) macro_effect_search: String,
    pub(crate) macro_effect_category: Option<crate::effect_menu::EffectCategory>,
    pub(crate) macro_expanded_step: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum MacroFolderFilter {
    #[default]
    All,
    Unfiled,
    Folder(String),
}

impl Default for KritaSuiteState {
    fn default() -> Self {
        Self {
            show_reference_docker: false,
            ref_fullscreen: false,
            ref_show_controls: true,
            next_reference_id: 1,
            references: Vec::new(),
            active_reference: 0,
            transform: AdvancedTransformState::default(),
            show_assistants_docker: false,
            assistants: Vec::new(),
            assistants_snap: false,
            stroke_origin_doc: None,
            manga: MangaStudioState::default(),
            manga_preview_sig: None,
            manga_preview_tex: None,
            show_layer_styles: false,
            layer_styles_live_preview: true,
            layer_style_cfg: vpaint_core::LayerStyleConfig::default(),
            layer_styles_preview_base: None,
            layer_styles_preview_sig: None,
            layer_styles_preview_at: None,
            show_vector_docker: false,
            vector_live_preview: true,
            vector_select_after_rasterize: true,
            vector_layer: vpaint_core::VectorLayer::default(),
            selected_vector_idx: 0,
            show_color_studio: false,
            color_studio_mode: ColorStudioMode::GamutMask,
            color_studio_live_preview: true,
            color_studio_preview_base: None,
            color_studio_preview_sig: None,
            color_studio_preview_at: None,
            gamut_mask: vpaint_core::GamutMaskKind::default(),
            gamut_anchor_hue: 0.0,
            hdr_exposure_ev: 0.0,
            show_macro_recorder: false,
            macro_recording: false,
            macro_replaying: false,
            macro_draft_name: "Macro 1".to_owned(),
            macro_steps: Vec::new(),
            macro_active_stroke: None,
            macro_record_snapshot: None,
            macro_record_view_state: None,
            macro_recorded_depths: Vec::new(),
            macro_undone_steps: Vec::new(),
            macro_hotkey_capture: None,
            macro_hotkey_error: None,
            macro_feedback: None,
            macro_editing_idx: None,
            macro_draft_folder: None,
            macro_folder_filter: MacroFolderFilter::All,
            macro_search_query: String::new(),
            macro_new_folder_open: false,
            macro_new_folder_name: String::new(),
            macro_rename_folder_target: None,
            macro_rename_folder_input: String::new(),
            macro_effect_search: String::new(),
            macro_effect_category: None,
            macro_expanded_step: None,
        }
    }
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

fn layer_style_signature(path: &[usize], cfg: &vpaint_core::LayerStyleConfig) -> u64 {
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    cfg.drop_shadow.enabled.hash(&mut h);
    cfg.drop_shadow.offset_x.hash(&mut h);
    cfg.drop_shadow.offset_y.hash(&mut h);
    cfg.drop_shadow.radius.hash(&mut h);
    cfg.drop_shadow.opacity.to_bits().hash(&mut h);
    cfg.drop_shadow.color.hash(&mut h);
    cfg.stroke.enabled.hash(&mut h);
    cfg.stroke.width.hash(&mut h);
    cfg.stroke.color.hash(&mut h);
    cfg.outer_glow.enabled.hash(&mut h);
    cfg.outer_glow.radius.hash(&mut h);
    cfg.outer_glow.opacity.to_bits().hash(&mut h);
    cfg.outer_glow.color.hash(&mut h);
    cfg.color_overlay.enabled.hash(&mut h);
    cfg.color_overlay.opacity.to_bits().hash(&mut h);
    cfg.color_overlay.color.hash(&mut h);
    h.finish()
}

fn color_studio_signature(
    path: &[usize],
    mode: ColorStudioMode,
    gamut_mask: vpaint_core::GamutMaskKind,
    anchor_hue: f32,
    exposure_ev: f32,
) -> u64 {
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    (mode as u8).hash(&mut h);
    (gamut_mask as u8).hash(&mut h);
    anchor_hue.to_bits().hash(&mut h);
    exposure_ev.to_bits().hash(&mut h);
    h.finish()
}

fn rgba_to_rgb_array(c: Rgba8) -> [u8; 3] {
    [c.r, c.g, c.b]
}

fn edit_rgba_swatch(ui: &mut egui::Ui, color: &mut Rgba8, tooltip: &str) -> bool {
    let mut rgb = rgba_to_rgb_array(*color);
    let resp = ui.color_edit_button_srgb(&mut rgb).on_hover_text(tooltip);
    if resp.changed() {
        *color = Rgba8::new(rgb[0], rgb[1], rgb[2], color.a);
        return true;
    }
    false
}

/// Pure helper computing fit-to-viewport image dimensions (never hard-clamped to 512×420).
pub(crate) fn compute_reference_display_size(
    img_w: f32,
    img_h: f32,
    viewport_size: egui::Vec2,
    zoom: f32,
) -> egui::Vec2 {
    let iw = img_w.max(1.0);
    let ih = img_h.max(1.0);
    let vw = viewport_size.x.max(1.0);
    let vh = viewport_size.y.max(1.0);
    let fit = (vw / iw).min(vh / ih);
    let z = zoom.clamp(0.2, 8.0);
    egui::vec2(iw * fit * z, ih * fit * z)
}

/// Pure helper computing the image UV rect for reference flip toggles.
fn reference_uv(flip_h: bool, flip_v: bool) -> egui::Rect {
    let (u0, u1) = if flip_h { (1.0, 0.0) } else { (0.0, 1.0) };
    let (v0, v1) = if flip_v { (1.0, 0.0) } else { (0.0, 1.0) };
    egui::Rect::from_min_max(egui::pos2(u0, v0), egui::pos2(u1, v1))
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
        let id = self.krita_suite.next_reference_id;
        self.krita_suite.next_reference_id = self.krita_suite.next_reference_id.wrapping_add(1);
        self.krita_suite.references.push(ReferenceImageEntry {
            id,
            name: name.into(),
            surface,
            texture: None,
            grayscale_texture: None,
            opacity: 1.0,
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            grayscale: false,
            flip_h: false,
            flip_v: false,
        });
        self.krita_suite.active_reference = self.krita_suite.references.len().saturating_sub(1);
        self.krita_suite.show_reference_docker = true;
        // Collapse controls automatically so the reference image is immediately unobstructed.
        self.krita_suite.ref_show_controls = false;
    }

    pub(crate) fn load_reference_from_path(&mut self, path: &Path) {
        match vpaint_io::load_image(path) {
            Ok(loaded) => {
                let label = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Reference")
                    .to_owned();
                self.add_reference_surface(label, loaded.composite());
                self.error = None;
                self.status = format!("Reference loaded: {}", path.display());
            }
            Err(err) => {
                self.error = Some(format!("Failed to load reference image: {err}"));
                self.status = "Reference: failed to load image.".to_owned();
            }
        }
    }

    pub(crate) fn paste_reference_from_clipboard(&mut self) {
        match self.read_clipboard_image() {
            Ok(img) => match crate::clipboard::image_to_surface(&img) {
                Some(surface) => {
                    let n = self.krita_suite.references.len() + 1;
                    self.add_reference_surface(format!("Clipboard Ref {n}"), surface);
                    self.error = None;
                    self.status = format!("Reference pasted ({}×{})", img.width, img.height);
                }
                None => {
                    self.status = "Reference: invalid clipboard image.".to_owned();
                }
            },
            Err(err) => {
                self.status = format!("Reference paste: {err}");
            }
        }
    }

    fn render_reference_viewport(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, fullscreen: bool) {
        let count = self.krita_suite.references.len();
        if count == 0 {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.weak("No reference image loaded.");
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if crate::theme::button(ui, "Open Image…").clicked() {
                            self.open_dialog(FileDialog::ReferenceDockerImage);
                        }
                        if crate::theme::button(ui, "Paste Clipboard").clicked() {
                            self.paste_reference_from_clipboard();
                        }
                        if crate::theme::button(ui, "Capture Canvas").clicked() {
                            let comp = self.doc.composite();
                            let n = self.krita_suite.references.len() + 1;
                            self.add_reference_surface(format!("Canvas Ref {n}"), comp);
                        }
                    });
                });
            });
            return;
        }
        if self.krita_suite.active_reference >= count {
            self.krita_suite.active_reference = 0;
        }
        let idx = self.krita_suite.active_reference;
        let accent = self.accent_color();
        let avail = ui.available_size();
        let viewport_size = egui::vec2(avail.x.max(64.0), avail.y.max(64.0));
        let (viewport_rect, resp) =
            ui.allocate_exact_size(viewport_size, egui::Sense::click_and_drag());

        // Ensure textures exist and read metadata.
        let (tex_id, img_w, img_h, opacity, flip_h, flip_v, zoom, pan, name, grayscale) = {
            let entry = &mut self.krita_suite.references[idx];
            // Mouse-wheel zoom right on the reference image.
            if resp.hovered() {
                let scroll = ui.input(|i| i.raw_scroll_delta.y);
                if scroll.abs() > 0.01 {
                    let factor = if scroll > 0.0 { 1.12 } else { 1.0 / 1.12 };
                    entry.zoom = (entry.zoom * factor).clamp(0.2, 8.0);
                }
            }
            // Pan with left or middle drag.
            if resp.dragged_by(egui::PointerButton::Primary)
                || resp.dragged_by(egui::PointerButton::Middle)
            {
                entry.pan += resp.drag_delta();
            }
            // Double-click toggles Fit (1.0x) <-> 2.0x and centers.
            if resp.double_clicked() {
                if (entry.zoom - 1.0).abs() < 0.05 && entry.pan.length_sq() < 4.0 {
                    entry.zoom = 2.0;
                } else {
                    entry.zoom = 1.0;
                    entry.pan = egui::Vec2::ZERO;
                }
            }
            let tex_id = if entry.grayscale {
                entry
                    .grayscale_texture
                    .get_or_insert_with(|| {
                        ctx.load_texture(
                            format!("vpaint_ref_gray_{}", entry.id),
                            surface_to_color_image(&entry.surface, true),
                            egui::TextureOptions::LINEAR,
                        )
                    })
                    .id()
            } else {
                entry
                    .texture
                    .get_or_insert_with(|| {
                        ctx.load_texture(
                            format!("vpaint_ref_color_{}", entry.id),
                            surface_to_color_image(&entry.surface, false),
                            egui::TextureOptions::LINEAR,
                        )
                    })
                    .id()
            };
            (
                tex_id,
                entry.surface.width().max(1) as f32,
                entry.surface.height().max(1) as f32,
                entry.opacity,
                entry.flip_h,
                entry.flip_v,
                entry.zoom,
                entry.pan,
                entry.name.clone(),
                entry.grayscale,
            )
        };

        let draw_size = compute_reference_display_size(img_w, img_h, viewport_rect.size(), zoom);
        let img_rect = egui::Rect::from_center_size(viewport_rect.center() + pan, draw_size);
        let tint = egui::Color32::from_rgba_unmultiplied(
            255,
            255,
            255,
            (opacity.clamp(0.05, 1.0) * 255.0).round() as u8,
        );

        let painter = ui.painter_at(viewport_rect);
        painter.rect_filled(viewport_rect, 2.0, egui::Color32::from_gray(20));
        painter.image(tex_id, img_rect, reference_uv(flip_h, flip_v), tint);

        // Right-click (or Alt+Left-click) samples the pixel color straight into primary color!
        let alt_pick = resp.clicked_by(egui::PointerButton::Primary)
            && ui.input(|i| i.modifiers.alt);
        if resp.clicked_by(egui::PointerButton::Secondary) || alt_pick {
            if let Some(pos) = resp.interact_pointer_pos()
                && img_rect.contains(pos)
            {
                let mut u = ((pos.x - img_rect.left()) / img_rect.width().max(1.0)).clamp(0.0, 1.0);
                let mut v = ((pos.y - img_rect.top()) / img_rect.height().max(1.0)).clamp(0.0, 1.0);
                if flip_h {
                    u = 1.0 - u;
                }
                if flip_v {
                    v = 1.0 - v;
                }
                let entry = &self.krita_suite.references[idx];
                let px = (u * (entry.surface.width().saturating_sub(1)) as f32).round() as i32;
                let py = (v * (entry.surface.height().saturating_sub(1)) as f32).round() as i32;
                if let Some(c) = entry.surface.get(Point::new(px, py)) {
                    let picked = if grayscale {
                        let l = ((0.299 * f32::from(c.r)
                            + 0.587 * f32::from(c.g)
                            + 0.114 * f32::from(c.b))
                        .round()
                        .clamp(0.0, 255.0)) as u8;
                        Rgba8::new(l, l, l, 255)
                    } else {
                        Rgba8::new(c.r, c.g, c.b, 255)
                    };
                    self.color = picked;
                    self.status = format!(
                        "Reference eyedropper: #{:02X}{:02X}{:02X}",
                        picked.r, picked.g, picked.b
                    );
                }
            }
        }

        // Floating ultra-compact corner pill so the image stays unobstructed inside the panel.
        let mut remove_current = false;
        let pill_area_id = if fullscreen {
            egui::Id::new("vpaint_ref_pill_fs")
        } else {
            egui::Id::new("vpaint_ref_pill_win")
        };
        let pill_pos = viewport_rect.right_top() + egui::vec2(-8.0, 8.0);
        egui::Area::new(pill_area_id)
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(pill_pos)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(if self.theme == crate::settings::Theme::EternalBlack {
                        egui::Color32::BLACK
                    } else {
                        egui::Color32::from_rgba_unmultiplied(18, 18, 22, 185)
                    })
                    .stroke(egui::Stroke::new(1.0_f32, accent.gamma_multiply(0.65)))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(5, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            if count > 1 {
                                if ui.small_button("‹").on_hover_text("Previous reference").clicked() {
                                    self.krita_suite.active_reference = (idx + count - 1) % count;
                                }
                                ui.weak(format!("{}/{}", idx + 1, count));
                                if ui.small_button("›").on_hover_text("Next reference").clicked() {
                                    self.krita_suite.active_reference = (idx + 1) % count;
                                }
                            }
                            let entry = &mut self.krita_suite.references[idx];
                            if ui
                                .selectable_label(entry.flip_h, "⇄")
                                .on_hover_text("Flip horizontally")
                                .clicked()
                            {
                                entry.flip_h = !entry.flip_h;
                            }
                            if ui
                                .selectable_label(entry.flip_v, "⇅")
                                .on_hover_text("Flip vertically")
                                .clicked()
                            {
                                entry.flip_v = !entry.flip_v;
                            }
                            if ui
                                .selectable_label(entry.grayscale, "G")
                                .on_hover_text("Toggle grayscale value check")
                                .clicked()
                            {
                                entry.grayscale = !entry.grayscale;
                            }
                            if ui
                                .small_button("✕")
                                .on_hover_text("Remove this reference image")
                                .clicked()
                            {
                                remove_current = true;
                            }
                            if !fullscreen {
                                if ui
                                    .selectable_label(self.krita_suite.ref_show_controls, "⚙")
                                    .on_hover_text("Show/hide controls & settings")
                                    .clicked()
                                {
                                    self.krita_suite.ref_show_controls =
                                        !self.krita_suite.ref_show_controls;
                                }
                            }
                            if ui
                                .selectable_label(fullscreen, "⛶")
                                .on_hover_text(if fullscreen {
                                    "Show controls inside window (Esc)"
                                } else {
                                    "Fill Reference window (hide controls)"
                                })
                                .clicked()
                            {
                                self.krita_suite.ref_fullscreen = !self.krita_suite.ref_fullscreen;
                            }
                        });
                    });
            });
        if remove_current {
            self.krita_suite.references.remove(idx);
            if self.krita_suite.references.is_empty() {
                self.krita_suite.active_reference = 0;
                self.krita_suite.ref_fullscreen = false;
            } else {
                self.krita_suite.active_reference =
                    self.krita_suite.active_reference.min(self.krita_suite.references.len() - 1);
            }
            return;
        }

        // Subtle hover hint in bottom-left when controls are collapsed.
        if !self.krita_suite.ref_show_controls || fullscreen {
            let badge_pos = viewport_rect.left_bottom() + egui::vec2(8.0, -6.0);
            painter.text(
                badge_pos,
                egui::Align2::LEFT_BOTTOM,
                format!(
                    "{name} · {:.0}% · Wheel zoom · Drag pan · Right-click pick",
                    zoom * 100.0
                ),
                egui::FontId::proportional(10.5),
                egui::Color32::from_rgba_unmultiplied(235, 235, 240, 150),
            );
        }
    }

    fn show_reference_images_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_reference_docker {
            self.krita_suite.ref_fullscreen = false;
            return;
        }
        let fill_window =
            self.krita_suite.ref_fullscreen && !self.krita_suite.references.is_empty();
        if self.krita_suite.references.is_empty() {
            self.krita_suite.ref_fullscreen = false;
        }

        let mut open = true;
        let accent = self.accent_color();
        let inner_margin = if fill_window { 0 } else { 6 };
        egui::Window::new("Reference Images")
            .id(egui::Id::new("vpaint_reference_images_docker"))
            .open(&mut open)
            .default_size(egui::vec2(380.0, 440.0))
            .min_size(egui::vec2(200.0, 160.0))
            .resizable(true)
            .frame(
                egui::Frame::window(&ctx.style())
                    .inner_margin(egui::Margin::same(inner_margin))
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                if fill_window {
                    self.render_reference_viewport(ctx, ui, true);
                    return;
                }
                let show_controls =
                    self.krita_suite.ref_show_controls || self.krita_suite.references.is_empty();
                if show_controls {
                    ui.horizontal_wrapped(|ui| {
                        if crate::theme::small_button(ui, "Open Image…").clicked() {
                            self.open_dialog(FileDialog::ReferenceDockerImage);
                        }
                        if crate::theme::small_button(ui, "Paste").clicked() {
                            self.paste_reference_from_clipboard();
                        }
                        if crate::theme::small_button(ui, "Canvas").clicked() {
                            let comp = self.doc.composite();
                            let n = self.krita_suite.references.len() + 1;
                            self.add_reference_surface(format!("Canvas Ref {n}"), comp);
                        }
                        if !self.doc.active_layer().is_group()
                            && crate::theme::small_button(ui, "Layer").clicked()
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
                    if !self.krita_suite.references.is_empty() {
                        let mut remove_idx = None;
                        ui.horizontal_wrapped(|ui| {
                            for i in 0..self.krita_suite.references.len() {
                                let name = self.krita_suite.references[i].name.clone();
                                let selected = i == self.krita_suite.active_reference;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 1.0;
                                    if ui.selectable_label(selected, &name).clicked() {
                                        self.krita_suite.active_reference = i;
                                    }
                                    if ui
                                        .small_button("✕")
                                        .on_hover_text(format!("Remove {name}"))
                                        .clicked()
                                    {
                                        remove_idx = Some(i);
                                    }
                                });
                            }
                        });
                        if let Some(rm) = remove_idx {
                            self.krita_suite.references.remove(rm);
                            if self.krita_suite.references.is_empty() {
                                self.krita_suite.active_reference = 0;
                                self.krita_suite.ref_fullscreen = false;
                            } else if rm < self.krita_suite.active_reference {
                                self.krita_suite.active_reference -= 1;
                            } else {
                                self.krita_suite.active_reference = self
                                    .krita_suite
                                    .active_reference
                                    .min(self.krita_suite.references.len() - 1);
                            }
                        }
                    }
                    if !self.krita_suite.references.is_empty() {
                        let idx = self.krita_suite.active_reference.min(
                            self.krita_suite.references.len().saturating_sub(1),
                        );
                        let mut remove_active = false;
                        {
                            let entry = &mut self.krita_suite.references[idx];
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(&mut entry.grayscale, "Gray");
                                ui.checkbox(&mut entry.flip_h, "Flip H");
                                ui.checkbox(&mut entry.flip_v, "Flip V");
                                crate::theme::note_slider(ui.ctx());
                                ui.add(
                                    egui::Slider::new(&mut entry.opacity, 0.1..=1.0)
                                        .text("Alpha")
                                        .fixed_decimals(2),
                                );
                                if crate::theme::small_button(ui, "Fit").clicked() {
                                    entry.zoom = 1.0;
                                    entry.pan = egui::Vec2::ZERO;
                                }
                                if crate::theme::small_button(ui, "Remove").clicked() {
                                    remove_active = true;
                                }
                            });
                        }
                        if remove_active {
                            self.krita_suite.references.remove(idx);
                            if self.krita_suite.references.is_empty() {
                                self.krita_suite.active_reference = 0;
                                self.krita_suite.ref_fullscreen = false;
                            } else {
                                self.krita_suite.active_reference = self
                                    .krita_suite
                                    .active_reference
                                    .min(self.krita_suite.references.len() - 1);
                            }
                        }
                    }
                    ui.separator();
                }
                self.render_reference_viewport(ctx, ui, false);
            });
        if !open {
            self.krita_suite.show_reference_docker = false;
            self.krita_suite.ref_fullscreen = false;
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
                        self.krita_suite.transform = AdvancedTransformState {
                            open: true,
                            mode,
                            live_preview,
                            preview_base,
                            last_preview_sig: None,
                            last_preview_at: None,
                            ..Default::default()
                        };
                    }
                    if crate::theme::small_button(ui, "Cancel").clicked() {
                        cancel_now = true;
                    }
                });
            });
        if apply_now {
            self.discard_advanced_transform_preview();
            self.apply_advanced_transform();
            open = false;
        } else if cancel_now || !open {
            self.discard_advanced_transform_preview();
            open = false;
        } else if self.update_advanced_transform_preview(!is_dragging) {
            ctx.request_repaint_after(LIVE_PREVIEW_THROTTLE);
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
        if let Some((prev_path, _)) = &self.krita_suite.transform.preview_base
            && prev_path != &path
        {
            self.discard_advanced_transform_preview();
        }
        if self.krita_suite.transform.preview_base.is_none() {
            let base = self.doc.active_layer().surface.clone();
            self.krita_suite.transform.preview_base = Some((path.clone(), base));
        }
        let sig = self.krita_suite.transform.params_signature(&path);
        if self.krita_suite.transform.last_preview_sig == Some(sig) {
            return false;
        }
        let now = Instant::now();
        if !force
            && let Some(last) = self.krita_suite.transform.last_preview_at
            && now.duration_since(last) < LIVE_PREVIEW_THROTTLE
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
            .default_width(330.0)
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
                        ui.strong(format!("{} ({})", a.name, a.label()));
                        if crate::theme::small_button(ui, "✕").clicked() {
                            remove_idx = Some(i);
                        }
                    });
                    // Live-editable coordinates so assistants can be positioned on the canvas.
                    ui.indent(egui::Id::new(("vpaint_assistant_pos", i)), |ui| {
                        match &mut a.kind {
                            vpaint_core::AssistantKind::Ruler { a: pa, b: pb }
                            | vpaint_core::AssistantKind::ParallelRuler { a: pa, b: pb } => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::DragValue::new(&mut pa.0).prefix("Ax ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut pa.1).prefix("Ay ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut pb.0).prefix("Bx ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut pb.1).prefix("By ").speed(2.0));
                                });
                            }
                            vpaint_core::AssistantKind::VanishingPoint { vp } => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::DragValue::new(&mut vp.0).prefix("X ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut vp.1).prefix("Y ").speed(2.0));
                                });
                            }
                            vpaint_core::AssistantKind::TwoPointPerspective {
                                vp_left,
                                vp_right,
                            } => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::DragValue::new(&mut vp_left.0).prefix("Lx ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut vp_left.1).prefix("Ly ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut vp_right.0).prefix("Rx ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut vp_right.1).prefix("Ry ").speed(2.0));
                                });
                            }
                            vpaint_core::AssistantKind::Ellipse {
                                center,
                                rx,
                                ry,
                                angle_deg,
                            } => {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(egui::DragValue::new(&mut center.0).prefix("X ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut center.1).prefix("Y ").speed(2.0));
                                    ui.add(egui::DragValue::new(rx).range(4.0..=w * 2.0).prefix("Rx ").speed(2.0));
                                    ui.add(egui::DragValue::new(ry).range(4.0..=h * 2.0).prefix("Ry ").speed(2.0));
                                    ui.add(egui::DragValue::new(angle_deg).range(-180.0..=180.0).suffix("°").speed(1.0));
                                });
                            }
                            vpaint_core::AssistantKind::ConcentricCircles { center } => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::DragValue::new(&mut center.0).prefix("X ").speed(2.0));
                                    ui.add(egui::DragValue::new(&mut center.1).prefix("Y ").speed(2.0));
                                });
                            }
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

    fn manga_bubble_rect_and_tail(&self) -> (Rect, Option<Point>) {
        let w = self.doc.width();
        let h = self.doc.height();
        let rect = self.doc.selection().and_then(|s| s.bounds()).unwrap_or_else(|| {
            Rect::new(
                (w / 4) as i32,
                (h / 5) as i32,
                (w / 2).max(32),
                (h / 3).max(24),
            )
        });
        let tail = (self.krita_suite.manga.bubble_style
            != vpaint_core::SpeechBubbleStyle::NarrationBox)
            .then_some(Point::new(
                rect.x + (rect.width as i32 / 3),
                rect.bottom() + (rect.height as i32 / 3),
            ));
        (rect, tail)
    }

    fn manga_preview_signature(&self) -> u64 {
        let m = &self.krita_suite.manga;
        let mut h = DefaultHasher::new();
        self.doc.width().hash(&mut h);
        self.doc.height().hash(&mut h);
        (m.tab as u8).hash(&mut h);
        self.color.hash(&mut h);
        match m.tab {
            MangaStudioTab::Panels => {
                (m.panel_template as u8).hash(&mut h);
                m.panel_margin.hash(&mut h);
                m.panel_border.hash(&mut h);
            }
            MangaStudioTab::Screentone => {
                (m.screentone_kind as u8).hash(&mut h);
                m.screentone_spacing.to_bits().hash(&mut h);
                m.screentone_density.to_bits().hash(&mut h);
                m.screentone_angle.to_bits().hash(&mut h);
            }
            MangaStudioTab::Bubble => {
                (m.bubble_style as u8).hash(&mut h);
                m.bubble_border.hash(&mut h);
                let (rect, _) = self.manga_bubble_rect_and_tail();
                (rect.x, rect.y, rect.width, rect.height).hash(&mut h);
            }
        }
        h.finish()
    }

    fn refresh_manga_preview_texture(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.manga.open || !self.krita_suite.manga.live_preview {
            self.krita_suite.manga_preview_sig = None;
            self.krita_suite.manga_preview_tex = None;
            return;
        }
        let sig = self.manga_preview_signature();
        if self.krita_suite.manga_preview_sig == Some(sig) {
            return;
        }
        let w = self.doc.width().max(1);
        let h = self.doc.height().max(1);
        let surf = match self.krita_suite.manga.tab {
            MangaStudioTab::Panels => vpaint_core::render_manga_panels(
                w,
                h,
                self.krita_suite.manga.panel_template,
                self.krita_suite.manga.panel_margin,
                self.krita_suite.manga.panel_border,
                self.color,
                Rgba8::TRANSPARENT,
            ),
            MangaStudioTab::Screentone => vpaint_core::render_screentone(
                w,
                h,
                self.krita_suite.manga.screentone_kind,
                self.krita_suite.manga.screentone_spacing,
                self.krita_suite.manga.screentone_density,
                self.krita_suite.manga.screentone_angle,
                self.color,
            ),
            MangaStudioTab::Bubble => {
                let mut tmp = Surface::transparent(w, h);
                let (rect, tail) = self.manga_bubble_rect_and_tail();
                vpaint_core::render_speech_bubble(
                    &mut tmp,
                    rect,
                    self.krita_suite.manga.bubble_style,
                    tail,
                    Rgba8::WHITE,
                    self.color,
                    self.krita_suite.manga.bubble_border,
                );
                tmp
            }
        };
        let img = surface_to_color_image(&surf, false);
        match &mut self.krita_suite.manga_preview_tex {
            Some(tex) if tex.size() == img.size => tex.set(img, egui::TextureOptions::LINEAR),
            _ => {
                self.krita_suite.manga_preview_tex = Some(ctx.load_texture(
                    "vpaint_manga_live_preview",
                    img,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        self.krita_suite.manga_preview_sig = Some(sig);
    }

    pub(crate) fn paint_manga_preview_overlay(
        &self,
        painter: &egui::Painter,
        canvas_rect: egui::Rect,
        image_rect: egui::Rect,
    ) {
        if !self.krita_suite.manga.open || !self.krita_suite.manga.live_preview {
            return;
        }
        let Some(tex) = &self.krita_suite.manga_preview_tex else {
            return;
        };
        let p = painter.with_clip_rect(canvas_rect);
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        p.image(
            tex.id(),
            image_rect,
            uv,
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 220),
        );
    }

    fn show_manga_studio_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.manga.open {
            if self.krita_suite.manga_preview_tex.is_some() {
                self.krita_suite.manga_preview_sig = None;
                self.krita_suite.manga_preview_tex = None;
            }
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
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.krita_suite.manga.tab,
                        MangaStudioTab::Panels,
                        "Panels",
                    );
                    ui.selectable_value(
                        &mut self.krita_suite.manga.tab,
                        MangaStudioTab::Screentone,
                        "Screentone",
                    );
                    ui.selectable_value(
                        &mut self.krita_suite.manga.tab,
                        MangaStudioTab::Bubble,
                        "Speech Bubble",
                    );
                });
                ui.checkbox(&mut self.krita_suite.manga.live_preview, "Live Preview on Canvas");
                ui.separator();
                match self.krita_suite.manga.tab {
                    MangaStudioTab::Panels => {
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
                    }
                    MangaStudioTab::Screentone => {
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
                            egui::Slider::new(
                                &mut self.krita_suite.manga.screentone_spacing,
                                3.0..=32.0,
                            )
                            .text("Spacing")
                            .fixed_decimals(1),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.krita_suite.manga.screentone_density,
                                0.1..=0.9,
                            )
                            .text("Density")
                            .fixed_decimals(2),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.krita_suite.manga.screentone_angle,
                                -90.0..=90.0,
                            )
                            .text("Angle")
                            .suffix("°")
                            .fixed_decimals(0),
                        );
                        if crate::theme::button(ui, "Add Screentone Layer").clicked() {
                            create_screentone = true;
                        }
                    }
                    MangaStudioTab::Bubble => {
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
                        if crate::theme::button(ui, "Stamp Speech Bubble on Active Layer").clicked()
                        {
                            create_bubble = true;
                        }
                    }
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
            let (rect, tail) = self.manga_bubble_rect_and_tail();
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
            self.krita_suite.manga_preview_sig = None;
            self.krita_suite.manga_preview_tex = None;
        } else {
            self.refresh_manga_preview_texture(ctx);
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

    pub(crate) fn discard_layer_styles_preview(&mut self) {
        self.krita_suite.layer_styles_preview_sig = None;
        self.krita_suite.layer_styles_preview_at = None;
        if let Some((path, base)) = self.krita_suite.layer_styles_preview_base.take() {
            if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
                layer.surface = base;
            }
            self.gpu_dirty = true;
            self.clear_partial_upload();
        }
    }

    pub(crate) fn update_layer_styles_preview(&mut self, force: bool) -> bool {
        if !self.krita_suite.show_layer_styles
            || !self.krita_suite.layer_styles_live_preview
            || self.doc.active_layer().is_group()
        {
            self.discard_layer_styles_preview();
            return false;
        }
        let path = self.active_path();
        if let Some((prev_path, _)) = &self.krita_suite.layer_styles_preview_base
            && prev_path != &path
        {
            self.discard_layer_styles_preview();
        }
        if self.krita_suite.layer_styles_preview_base.is_none() {
            let base = self.doc.active_layer().surface.clone();
            self.krita_suite.layer_styles_preview_base = Some((path.clone(), base));
        }
        let sig = layer_style_signature(&path, &self.krita_suite.layer_style_cfg);
        if self.krita_suite.layer_styles_preview_sig == Some(sig) {
            return false;
        }
        let now = Instant::now();
        if !force
            && let Some(last) = self.krita_suite.layer_styles_preview_at
            && now.duration_since(last) < LIVE_PREVIEW_THROTTLE
        {
            return true;
        }
        let result = {
            let Some((_, base)) = self.krita_suite.layer_styles_preview_base.as_ref() else {
                return false;
            };
            let cfg = &self.krita_suite.layer_style_cfg;
            if !cfg.drop_shadow.enabled
                && !cfg.stroke.enabled
                && !cfg.outer_glow.enabled
                && !cfg.color_overlay.enabled
            {
                base.clone()
            } else {
                vpaint_core::apply_layer_styles(base, cfg)
            }
        };
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
            layer.surface = result;
        }
        self.krita_suite.layer_styles_preview_sig = Some(sig);
        self.krita_suite.layer_styles_preview_at = Some(now);
        self.gpu_dirty = true;
        self.clear_partial_upload();
        false
    }

    fn show_layer_styles_dialog(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_layer_styles {
            if self.krita_suite.layer_styles_preview_base.is_some() {
                self.discard_layer_styles_preview();
            }
            return;
        }
        let mut open = true;
        let mut apply_now = false;
        let mut cancel_now = false;
        let mut is_dragging = false;
        let accent = self.accent_color();
        let primary = self.color;
        egui::Window::new("Layer Styles (Shadow / Stroke / Glow / Overlay)")
            .id(egui::Id::new("vpaint_layer_styles_dialog"))
            .open(&mut open)
            .default_width(330.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.checkbox(
                    &mut self.krita_suite.layer_styles_live_preview,
                    "Live Preview",
                );
                ui.separator();
                let cfg = &mut self.krita_suite.layer_style_cfg;
                ui.horizontal(|ui| {
                    ui.checkbox(&mut cfg.drop_shadow.enabled, "Drop Shadow");
                    edit_rgba_swatch(ui, &mut cfg.drop_shadow.color, "Shadow color");
                    if crate::theme::small_button(ui, "Primary").clicked() {
                        cfg.drop_shadow.color = primary;
                    }
                });
                if cfg.drop_shadow.enabled {
                    is_dragging |= ui
                        .add(
                            egui::Slider::new(&mut cfg.drop_shadow.offset_x, -40..=40)
                                .text("Offset X"),
                        )
                        .dragged();
                    is_dragging |= ui
                        .add(
                            egui::Slider::new(&mut cfg.drop_shadow.offset_y, -40..=40)
                                .text("Offset Y"),
                        )
                        .dragged();
                    is_dragging |= ui
                        .add(
                            egui::Slider::new(&mut cfg.drop_shadow.radius, 0..=24)
                                .text("Blur Radius"),
                        )
                        .dragged();
                    is_dragging |= ui
                        .add(
                            egui::Slider::new(&mut cfg.drop_shadow.opacity, 0.05..=1.0)
                                .text("Opacity")
                                .fixed_decimals(2),
                        )
                        .dragged();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.checkbox(&mut cfg.stroke.enabled, "Outer Stroke");
                    edit_rgba_swatch(ui, &mut cfg.stroke.color, "Stroke color");
                    if crate::theme::small_button(ui, "Primary").clicked() {
                        cfg.stroke.color = primary;
                    }
                });
                if cfg.stroke.enabled {
                    is_dragging |= ui
                        .add(egui::Slider::new(&mut cfg.stroke.width, 1..=20).text("Width (px)"))
                        .dragged();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.checkbox(&mut cfg.outer_glow.enabled, "Outer Glow");
                    edit_rgba_swatch(ui, &mut cfg.outer_glow.color, "Glow color");
                    if crate::theme::small_button(ui, "Primary").clicked() {
                        cfg.outer_glow.color = primary;
                    }
                });
                if cfg.outer_glow.enabled {
                    is_dragging |= ui
                        .add(
                            egui::Slider::new(&mut cfg.outer_glow.radius, 1..=24)
                                .text("Glow Radius"),
                        )
                        .dragged();
                    is_dragging |= ui
                        .add(
                            egui::Slider::new(&mut cfg.outer_glow.opacity, 0.05..=1.0)
                                .text("Opacity")
                                .fixed_decimals(2),
                        )
                        .dragged();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.checkbox(&mut cfg.color_overlay.enabled, "Color Overlay");
                    edit_rgba_swatch(ui, &mut cfg.color_overlay.color, "Overlay color");
                    if crate::theme::small_button(ui, "Primary").clicked() {
                        cfg.color_overlay.color = primary;
                    }
                });
                if cfg.color_overlay.enabled {
                    is_dragging |= ui
                        .add(
                            egui::Slider::new(&mut cfg.color_overlay.opacity, 0.05..=1.0)
                                .text("Opacity")
                                .fixed_decimals(2),
                        )
                        .dragged();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "Apply").clicked() {
                        apply_now = true;
                    }
                    if crate::theme::small_button(ui, "Reset").clicked() {
                        *cfg = vpaint_core::LayerStyleConfig::default();
                    }
                    if crate::theme::small_button(ui, "Cancel").clicked() {
                        cancel_now = true;
                    }
                });
            });
        if apply_now && !self.doc.active_layer().is_group() {
            self.discard_layer_styles_preview();
            let src = self.doc.active_layer().surface.clone();
            let cfg_copy = self.krita_suite.layer_style_cfg;
            let styled = vpaint_core::apply_layer_styles(&src, &cfg_copy);
            self.record_before_labeled("Layer: Apply Layer Styles");
            self.doc.active_layer_mut().surface = styled;
            self.record_macro_step(vpaint_core::MacroStep::ApplyLayerStyles(cfg_copy));
            self.dirty = true;
            self.gpu_dirty = true;
            self.clear_partial_upload();
            self.status = "Layer Styles applied".to_owned();
            open = false;
        } else if cancel_now || !open {
            self.discard_layer_styles_preview();
            open = false;
        } else if self.update_layer_styles_preview(!is_dragging) {
            ctx.request_repaint_after(LIVE_PREVIEW_THROTTLE);
        }
        if !open {
            self.krita_suite.show_layer_styles = false;
            self.discard_layer_styles_preview();
        }
    }

    pub(crate) fn paint_vector_preview_overlay(
        &self,
        painter: &egui::Painter,
        canvas_rect: egui::Rect,
    ) {
        if !self.krita_suite.show_vector_docker
            || !self.krita_suite.vector_live_preview
            || self.krita_suite.vector_layer.objects.is_empty()
        {
            return;
        }
        let p = painter.with_clip_rect(canvas_rect);
        let to_c32 = |c: Rgba8| egui::Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a);
        for (i, obj) in self.krita_suite.vector_layer.objects.iter().enumerate() {
            if !obj.visible {
                continue;
            }
            let fill = obj.fill.map(to_c32).unwrap_or(egui::Color32::TRANSPARENT);
            let stroke = obj
                .stroke
                .map(|c| egui::Stroke::new((obj.stroke_width * self.zoom).max(0.75), to_c32(c)))
                .unwrap_or(egui::Stroke::NONE);
            match &obj.kind {
                vpaint_core::VectorObjectKind::Rect {
                    x,
                    y,
                    width,
                    height,
                    corner_radius,
                } => {
                    let tl = self.doc_pos_to_screen(*x, *y);
                    let br = self.doc_pos_to_screen(*x + *width, *y + *height);
                    let rect = egui::Rect::from_two_pos(tl, br);
                    let r = (*corner_radius * self.zoom).clamp(0.0, rect.width().min(rect.height()) * 0.5);
                    p.rect(rect, r, fill, stroke, egui::StrokeKind::Middle);
                }
                vpaint_core::VectorObjectKind::Ellipse { cx, cy, rx, ry } => {
                    let mut pts = Vec::with_capacity(48);
                    for s in 0..48 {
                        let a = (s as f32 / 48.0) * std::f32::consts::TAU;
                        pts.push(self.doc_pos_to_screen(cx + rx * a.cos(), cy + ry * a.sin()));
                    }
                    p.add(egui::Shape::convex_polygon(pts, fill, stroke));
                }
                vpaint_core::VectorObjectKind::Line { x0, y0, x1, y1 } => {
                    p.line_segment(
                        [
                            self.doc_pos_to_screen(*x0, *y0),
                            self.doc_pos_to_screen(*x1, *y1),
                        ],
                        stroke,
                    );
                }
                vpaint_core::VectorObjectKind::Polygon { points } => {
                    if points.len() >= 2 {
                        let pts: Vec<_> = points
                            .iter()
                            .map(|&(px, py)| self.doc_pos_to_screen(px, py))
                            .collect();
                        p.add(egui::Shape::convex_polygon(pts, fill, stroke));
                    }
                }
            }
            if i == self.krita_suite.selected_vector_idx {
                let accent = self.accent_color();
                let sel_stroke = egui::Stroke::new(
                    1.0_f32,
                    egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 180),
                );
                let bbox = match &obj.kind {
                    vpaint_core::VectorObjectKind::Rect {
                        x,
                        y,
                        width,
                        height,
                        ..
                    } => Some(egui::Rect::from_two_pos(
                        self.doc_pos_to_screen(*x, *y),
                        self.doc_pos_to_screen(*x + *width, *y + *height),
                    )),
                    vpaint_core::VectorObjectKind::Ellipse { cx, cy, rx, ry } => {
                        Some(egui::Rect::from_two_pos(
                            self.doc_pos_to_screen(*cx - *rx, *cy - *ry),
                            self.doc_pos_to_screen(*cx + *rx, *cy + *ry),
                        ))
                    }
                    vpaint_core::VectorObjectKind::Line { x0, y0, x1, y1 } => {
                        Some(egui::Rect::from_two_pos(
                            self.doc_pos_to_screen(*x0, *y0),
                            self.doc_pos_to_screen(*x1, *y1),
                        ))
                    }
                    vpaint_core::VectorObjectKind::Polygon { .. } => None,
                };
                if let Some(b) = bbox {
                    p.rect_stroke(b.expand(2.0), 0.0, sel_stroke, egui::StrokeKind::Outside);
                }
            }
        }
    }

    fn show_vector_layer_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_vector_docker {
            return;
        }
        let mut open = true;
        let mut rasterize_to_layer = false;
        let mut open_svg_export = false;
        let accent = self.accent_color();
        let w = self.doc.width().max(1) as f32;
        let h = self.doc.height().max(1) as f32;
        let primary = self.color;
        let secondary = self.color2;

        egui::Window::new("Vector Layer Studio")
            .id(egui::Id::new("vpaint_vector_layer_docker"))
            .open(&mut open)
            .default_width(340.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                ui.checkbox(
                    &mut self.krita_suite.vector_live_preview,
                    "Live Preview on Canvas",
                );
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
                    ui.horizontal(|ui| {
                        let mut has_fill = obj.fill.is_some();
                        if ui.checkbox(&mut has_fill, "Fill").changed() {
                            obj.fill = has_fill.then_some(primary);
                        }
                        if let Some(fill) = &mut obj.fill {
                            edit_rgba_swatch(ui, fill, "Fill color");
                        }
                        let mut has_stroke = obj.stroke.is_some();
                        if ui.checkbox(&mut has_stroke, "Stroke").changed() {
                            obj.stroke = has_stroke.then_some(secondary);
                        }
                        if let Some(stroke) = &mut obj.stroke {
                            edit_rgba_swatch(ui, stroke, "Stroke color");
                        }
                    });
                    ui.add(
                        egui::Slider::new(&mut obj.stroke_width, 1.0..=32.0)
                            .text("Stroke width")
                            .fixed_decimals(1),
                    );
                    match &mut obj.kind {
                        vpaint_core::VectorObjectKind::Rect {
                            x,
                            y,
                            width,
                            height,
                            corner_radius,
                        } => {
                            ui.horizontal_wrapped(|ui| {
                                ui.add(egui::DragValue::new(x).prefix("X ").speed(2.0));
                                ui.add(egui::DragValue::new(y).prefix("Y ").speed(2.0));
                                ui.add(egui::DragValue::new(width).range(1.0..=w * 2.0).prefix("W ").speed(2.0));
                                ui.add(egui::DragValue::new(height).range(1.0..=h * 2.0).prefix("H ").speed(2.0));
                                ui.add(egui::DragValue::new(corner_radius).range(0.0..=120.0).prefix("R ").speed(1.0));
                            });
                        }
                        vpaint_core::VectorObjectKind::Ellipse { cx, cy, rx, ry } => {
                            ui.horizontal_wrapped(|ui| {
                                ui.add(egui::DragValue::new(cx).prefix("Cx ").speed(2.0));
                                ui.add(egui::DragValue::new(cy).prefix("Cy ").speed(2.0));
                                ui.add(egui::DragValue::new(rx).range(1.0..=w * 2.0).prefix("Rx ").speed(2.0));
                                ui.add(egui::DragValue::new(ry).range(1.0..=h * 2.0).prefix("Ry ").speed(2.0));
                            });
                        }
                        vpaint_core::VectorObjectKind::Line { x0, y0, x1, y1 } => {
                            ui.horizontal_wrapped(|ui| {
                                ui.add(egui::DragValue::new(x0).prefix("X0 ").speed(2.0));
                                ui.add(egui::DragValue::new(y0).prefix("Y0 ").speed(2.0));
                                ui.add(egui::DragValue::new(x1).prefix("X1 ").speed(2.0));
                                ui.add(egui::DragValue::new(y1).prefix("Y1 ").speed(2.0));
                            });
                        }
                        vpaint_core::VectorObjectKind::Polygon { .. } => {}
                    }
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
                    });
                }
                ui.separator();
                ui.checkbox(
                    &mut self.krita_suite.vector_select_after_rasterize,
                    "Put in selector",
                )
                .on_hover_text(
                    "Select the rasterized vector content and switch to the Move tool so you can immediately move, scale, or rotate it.",
                );
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.krita_suite.vector_layer.objects.is_empty(),
                            crate::theme::CornerButton::new("Rasterize to New Layer"),
                        )
                        .clicked()
                    {
                        rasterize_to_layer = true;
                    }
                    if ui
                        .add_enabled(
                            !self.krita_suite.vector_layer.objects.is_empty(),
                            crate::theme::CornerButton::new("Export SVG…"),
                        )
                        .clicked()
                    {
                        open_svg_export = true;
                    }
                });
            });

        if rasterize_to_layer && !self.krita_suite.vector_layer.objects.is_empty() {
            let doc_w = self.doc.width();
            let doc_h = self.doc.height();
            let surf = self.krita_suite.vector_layer.rasterize(doc_w, doc_h);
            let select_after = self.krita_suite.vector_select_after_rasterize;
            let bounds = if select_after {
                let mut min_x = doc_w;
                let mut min_y = doc_h;
                let mut max_x = 0u32;
                let mut max_y = 0u32;
                let mut found = false;
                let pixels = surf.pixels();
                let w_usize = doc_w as usize;
                for y in 0..doc_h {
                    let row = &pixels[y as usize * w_usize..(y as usize + 1) * w_usize];
                    for (x, px) in row.iter().enumerate() {
                        if px.a > 0 {
                            let xu = x as u32;
                            found = true;
                            min_x = min_x.min(xu);
                            min_y = min_y.min(y);
                            max_x = max_x.max(xu);
                            max_y = max_y.max(y);
                        }
                    }
                }
                found.then(|| {
                    Rect::new(
                        min_x as i32,
                        min_y as i32,
                        max_x - min_x + 1,
                        max_y - min_y + 1,
                    )
                })
            } else {
                None
            };
            self.record_before_labeled("Vector: Rasterize Layer");
            let idx = self.doc.add_layer("Vector Layer".to_owned());
            self.doc.layers_mut()[idx].surface = surf;
            if let Some(rect) = bounds {
                let sel = vpaint_core::Selection::rectangle(doc_w, doc_h, rect);
                self.doc.set_selection(Some(sel));
                self.krita_suite.vector_live_preview = false;
                self.tool = vpaint_core::Tool::Move;
                let _ = self.start_selection_transform();
                self.status = "Vector layer rasterized and selected (Move ready)".to_owned();
            } else {
                self.status = "Vector layer rasterized".to_owned();
            }
            self.dirty = true;
            self.gpu_dirty = true;
        }
        if open_svg_export {
            self.open_dialog(FileDialog::ExportSvg);
        }
        if !open {
            self.krita_suite.show_vector_docker = false;
        }
    }

    pub(crate) fn discard_color_studio_preview(&mut self) {
        self.krita_suite.color_studio_preview_sig = None;
        self.krita_suite.color_studio_preview_at = None;
        if let Some((path, base)) = self.krita_suite.color_studio_preview_base.take() {
            if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
                layer.surface = base;
            }
            self.gpu_dirty = true;
            self.clear_partial_upload();
        }
    }

    pub(crate) fn update_color_studio_preview(&mut self, force: bool) -> bool {
        if !self.krita_suite.show_color_studio
            || !self.krita_suite.color_studio_live_preview
            || self.doc.active_layer().is_group()
        {
            self.discard_color_studio_preview();
            return false;
        }
        let path = self.active_path();
        if let Some((prev_path, _)) = &self.krita_suite.color_studio_preview_base
            && prev_path != &path
        {
            self.discard_color_studio_preview();
        }
        if self.krita_suite.color_studio_preview_base.is_none() {
            let base = self.doc.active_layer().surface.clone();
            self.krita_suite.color_studio_preview_base = Some((path.clone(), base));
        }
        let sig = color_studio_signature(
            &path,
            self.krita_suite.color_studio_mode,
            self.krita_suite.gamut_mask,
            self.krita_suite.gamut_anchor_hue,
            self.krita_suite.hdr_exposure_ev,
        );
        if self.krita_suite.color_studio_preview_sig == Some(sig) {
            return false;
        }
        let now = Instant::now();
        if !force
            && let Some(last) = self.krita_suite.color_studio_preview_at
            && now.duration_since(last) < LIVE_PREVIEW_THROTTLE
        {
            return true;
        }
        let mode = self.krita_suite.color_studio_mode;
        let gamut_mask = self.krita_suite.gamut_mask;
        let gamut_anchor = self.krita_suite.gamut_anchor_hue;
        let exposure_ev = self.krita_suite.hdr_exposure_ev;
        let (Some((_, base)), Some(layer)) = (
            self.krita_suite.color_studio_preview_base.as_ref(),
            crate::app::layer_at_path_mut(&mut self.doc, &path),
        ) else {
            return false;
        };
        match mode {
            ColorStudioMode::GamutMask => vpaint_core::apply_gamut_mask_into(
                base,
                &mut layer.surface,
                gamut_mask,
                gamut_anchor,
            ),
            ColorStudioMode::LinearHdr => {
                vpaint_core::apply_hdr_tonemap_into(base, &mut layer.surface, exposure_ev);
            }
        }
        self.krita_suite.color_studio_preview_sig = Some(sig);
        self.krita_suite.color_studio_preview_at = Some(now);
        self.gpu_dirty = true;
        self.clear_partial_upload();
        false
    }

    fn show_color_gamut_hdr_studio(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_color_studio {
            if self.krita_suite.color_studio_preview_base.is_some() {
                self.discard_color_studio_preview();
            }
            return;
        }
        let mut open = true;
        let mut apply_now = false;
        let mut cancel_now = false;
        let mut is_dragging = false;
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
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.krita_suite.color_studio_mode,
                        ColorStudioMode::GamutMask,
                        "Gamut Mask",
                    );
                    ui.selectable_value(
                        &mut self.krita_suite.color_studio_mode,
                        ColorStudioMode::LinearHdr,
                        "Linear HDR",
                    );
                });
                ui.checkbox(
                    &mut self.krita_suite.color_studio_live_preview,
                    "Live Preview",
                );
                ui.separator();
                match self.krita_suite.color_studio_mode {
                    ColorStudioMode::GamutMask => {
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
                        is_dragging |= ui
                            .add(
                                egui::Slider::new(&mut self.krita_suite.gamut_anchor_hue, 0.0..=360.0)
                                    .text("Anchor Hue")
                                    .suffix("°")
                                    .fixed_decimals(0),
                            )
                            .dragged();
                    }
                    ColorStudioMode::LinearHdr => {
                        is_dragging |= ui
                            .add(
                                egui::Slider::new(&mut self.krita_suite.hdr_exposure_ev, -4.0..=4.0)
                                    .text("Exposure")
                                    .suffix(" EV")
                                    .fixed_decimals(2),
                            )
                            .dragged();
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "Apply").clicked() {
                        apply_now = true;
                    }
                    if crate::theme::small_button(ui, "Reset").clicked() {
                        self.krita_suite.gamut_anchor_hue = 0.0;
                        self.krita_suite.hdr_exposure_ev = 0.0;
                    }
                    if crate::theme::small_button(ui, "Cancel").clicked() {
                        cancel_now = true;
                    }
                });
            });

        if apply_now && !self.doc.active_layer().is_group() {
            let path = self.active_path();
            let sig = color_studio_signature(
                &path,
                self.krita_suite.color_studio_mode,
                self.krita_suite.gamut_mask,
                self.krita_suite.gamut_anchor_hue,
                self.krita_suite.hdr_exposure_ev,
            );
            let label = match self.krita_suite.color_studio_mode {
                ColorStudioMode::GamutMask => "Color: Gamut Mask",
                ColorStudioMode::LinearHdr => "Color: Linear HDR ACES Tonemap",
            };
            let reused_preview = if self.krita_suite.color_studio_preview_sig == Some(sig)
                && self
                    .krita_suite
                    .color_studio_preview_base
                    .as_ref()
                    .is_some_and(|(p, _)| p == &path)
            {
                let Some((_, base)) = self.krita_suite.color_studio_preview_base.take() else {
                    unreachable!()
                };
                self.krita_suite.color_studio_preview_sig = None;
                self.krita_suite.color_studio_preview_at = None;
                let preview = std::mem::replace(&mut self.doc.active_layer_mut().surface, base);
                self.record_before_labeled(label);
                self.doc.active_layer_mut().surface = preview;
                true
            } else {
                false
            };
            if !reused_preview {
                self.discard_color_studio_preview();
                let mut out = Surface::transparent(self.doc.width(), self.doc.height());
                let src = &self.doc.active_layer().surface;
                match self.krita_suite.color_studio_mode {
                    ColorStudioMode::GamutMask => vpaint_core::apply_gamut_mask_into(
                        src,
                        &mut out,
                        self.krita_suite.gamut_mask,
                        self.krita_suite.gamut_anchor_hue,
                    ),
                    ColorStudioMode::LinearHdr => vpaint_core::apply_hdr_tonemap_into(
                        src,
                        &mut out,
                        self.krita_suite.hdr_exposure_ev,
                    ),
                }
                self.record_before_labeled(label);
                self.doc.active_layer_mut().surface = out;
            }
            match self.krita_suite.color_studio_mode {
                ColorStudioMode::GamutMask => {
                    self.record_macro_step(vpaint_core::MacroStep::ApplyGamutMask {
                        mask: self.krita_suite.gamut_mask,
                        anchor_hue_deg: self.krita_suite.gamut_anchor_hue,
                    });
                }
                ColorStudioMode::LinearHdr => {
                    self.record_macro_step(vpaint_core::MacroStep::HdrTonemap {
                        exposure_ev: self.krita_suite.hdr_exposure_ev,
                    });
                }
            }
            self.dirty = true;
            self.gpu_dirty = true;
            self.clear_partial_upload();
            self.status = format!("{label} applied");
            open = false;
        } else if cancel_now || !open {
            self.discard_color_studio_preview();
            open = false;
        } else if self.update_color_studio_preview(!is_dragging) {
            ctx.request_repaint_after(LIVE_PREVIEW_THROTTLE);
        }
        if !open {
            self.krita_suite.show_color_studio = false;
            self.discard_color_studio_preview();
        }
    }

    /// Record a semantic macro step into the tab's session history log (always, when not
    /// replaying) AND into the active macro recording if live recording is on.
    /// Syncs the active-layer snapshot so the universal diff tracker never double-records.
    pub(crate) fn record_macro_step(&mut self, step: vpaint_core::MacroStep) {
        if self.krita_suite.macro_replaying {
            return;
        }
        let depth = self.history.undo_len();
        // Keep session_action_history aligned with the undo branch (drop abandoned redo branch).
        self.session_action_history.retain(|(d, _)| *d <= depth);
        self.session_action_redo.clear();
        self.session_action_history.push((depth, step.clone()));
        // Cap session history log to avoid unbounded growth in very long sessions.
        if self.session_action_history.len() > 256 {
            let excess = self.session_action_history.len() - 256;
            self.session_action_history.drain(0..excess);
        }

        if !self.krita_suite.macro_recording {
            return;
        }
        let step_idx = self.krita_suite.macro_steps.len();
        self.krita_suite.macro_steps.push(step);
        self.krita_suite.macro_recorded_depths.push((depth, step_idx));
        self.krita_suite.macro_undone_steps.clear();
        self.refresh_macro_record_snapshot();
    }

    /// Keeps `session_action_history` and active macro recording synchronized when `undo()`
    /// steps back from `prev_depth` to `new_depth`.
    pub(crate) fn on_history_undo_macro_sync(&mut self, prev_depth: usize, new_depth: usize) {
        while let Some(&(d, _)) = self.session_action_history.last() {
            if d > new_depth && d <= prev_depth {
                if let Some(entry) = self.session_action_history.pop() {
                    self.session_action_redo.push(entry);
                }
            } else {
                break;
            }
        }
        if self.krita_suite.macro_recording {
            while let Some(&(d, idx)) = self.krita_suite.macro_recorded_depths.last() {
                if d > new_depth
                    && d <= prev_depth
                    && idx + 1 == self.krita_suite.macro_steps.len()
                {
                    self.krita_suite.macro_recorded_depths.pop();
                    if let Some(step) = self.krita_suite.macro_steps.pop() {
                        self.krita_suite.macro_undone_steps.push((d, step));
                    }
                } else {
                    break;
                }
            }
            self.refresh_macro_record_snapshot();
        }
    }

    /// Keeps `session_action_history` and active macro recording synchronized when `redo()`
    /// advances to `new_depth`.
    pub(crate) fn on_history_redo_macro_sync(&mut self, new_depth: usize) {
        while let Some(&(d, _)) = self.session_action_redo.last() {
            if d <= new_depth {
                if let Some(entry) = self.session_action_redo.pop() {
                    self.session_action_history.push(entry);
                }
            } else {
                break;
            }
        }
        if self.krita_suite.macro_recording {
            while let Some(&(d, _)) = self.krita_suite.macro_undone_steps.last() {
                if d <= new_depth {
                    if let Some((depth, step)) = self.krita_suite.macro_undone_steps.pop() {
                        let idx = self.krita_suite.macro_steps.len();
                        self.krita_suite.macro_steps.push(step);
                        self.krita_suite.macro_recorded_depths.push((depth, idx));
                    }
                } else {
                    break;
                }
            }
            self.refresh_macro_record_snapshot();
        }
    }

    /// Appends all actions recorded in the current tab's active undo history to the Macro draft.
    pub(crate) fn add_current_history_to_macro(&mut self) -> usize {
        let cur_depth = self.history.undo_len();
        let steps: Vec<vpaint_core::MacroStep> = self
            .session_action_history
            .iter()
            .filter(|(d, _)| *d <= cur_depth)
            .map(|(_, s)| s.clone())
            .collect();
        let count = steps.len();
        if count == 0 {
            let msg = "No recorded history actions in this tab yet.".to_owned();
            self.status = msg.clone();
            self.krita_suite.macro_feedback = Some((true, msg));
            return 0;
        }
        self.krita_suite.macro_steps.extend(steps);
        let msg = format!(
            "Added {count} step{} from current history to macro draft.",
            if count == 1 { "" } else { "s" }
        );
        self.status = msg.clone();
        self.krita_suite.macro_feedback = Some((false, msg));
        count
    }

    /// Appends all effect steps from the current tab's active undo history to the Workchain editor.
    pub(crate) fn add_current_history_to_workchain(&mut self) -> (usize, usize) {
        let cur_depth = self.history.undo_len();
        let mut added = 0usize;
        let mut skipped = 0usize;
        let entries: Vec<vpaint_core::MacroStep> = self
            .session_action_history
            .iter()
            .filter(|(d, _)| *d <= cur_depth)
            .map(|(_, s)| s.clone())
            .collect();
        for step in entries {
            if let vpaint_core::MacroStep::ApplyEffect(spec) = step {
                self.mcp_workchains.add_classical_step(spec);
                added += 1;
            } else {
                skipped += 1;
            }
        }
        if added == 0 {
            let msg = if skipped > 0 {
                format!(
                    "No filter/effect steps in current history ({skipped} non-effect edit(s) skipped)."
                )
            } else {
                "No recorded history actions in this tab yet.".to_owned()
            };
            self.mcp_workchains.notice = Some((true, msg));
        } else {
            let msg = if skipped > 0 {
                format!(
                    "Added {added} effect step{} from current history ({skipped} non-effect edit(s) skipped).",
                    if added == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "Added {added} effect step{} from current history.",
                    if added == 1 { "" } else { "s" }
                )
            };
            self.mcp_workchains.notice = Some((false, msg));
        }
        (added, skipped)
    }

    pub(crate) fn refresh_macro_record_snapshot(&mut self) {
        if !self.krita_suite.macro_recording {
            self.krita_suite.macro_record_snapshot = None;
            self.krita_suite.macro_record_view_state = None;
            return;
        }
        if !self.doc.active_layer().is_group() {
            let path = self.active_path();
            self.krita_suite.macro_record_snapshot = Some((
                self.active_session_id,
                self.animation_index,
                path,
                self.doc.active_layer().surface.clone(),
            ));
        } else {
            self.krita_suite.macro_record_snapshot = None;
        }
        self.krita_suite.macro_record_view_state = Some((
            self.symmetry_mode,
            self.wrap_around_mode,
            self.view_mirror_x,
            self.view_mirror_y,
        ));
    }

    /// Called once per frame in `EditorApp::update`: captures any pixel mutation
    /// (shapes, text, gradients, transforms, manga, vector rasterize, plugins, AI, etc.)
    /// or view toggle that didn't emit a dedicated semantic step.
    pub(crate) fn poll_macro_recording_diff(&mut self) {
        if !self.krita_suite.macro_recording || self.krita_suite.macro_replaying {
            return;
        }
        // Detect view state toggles (Symmetry, Wrap-Around, Mirror X/Y).
        let cur_view = (
            self.symmetry_mode,
            self.wrap_around_mode,
            self.view_mirror_x,
            self.view_mirror_y,
        );
        if let Some(prev) = self.krita_suite.macro_record_view_state {
            if prev.0 != cur_view.0 {
                self.krita_suite
                    .macro_steps
                    .push(vpaint_core::MacroStep::ViewAction(
                        vpaint_core::MacroViewAction::SetSymmetry(cur_view.0),
                    ));
            }
            if prev.1 != cur_view.1 {
                self.krita_suite
                    .macro_steps
                    .push(vpaint_core::MacroStep::ViewAction(
                        vpaint_core::MacroViewAction::ToggleWrapAround,
                    ));
            }
            if prev.2 != cur_view.2 {
                self.krita_suite
                    .macro_steps
                    .push(vpaint_core::MacroStep::ViewAction(
                        vpaint_core::MacroViewAction::ToggleMirrorX,
                    ));
            }
            if prev.3 != cur_view.3 {
                self.krita_suite
                    .macro_steps
                    .push(vpaint_core::MacroStep::ViewAction(
                        vpaint_core::MacroViewAction::ToggleMirrorY,
                    ));
            }
        }
        self.krita_suite.macro_record_view_state = Some(cur_view);

        // Wait until any interactive stroke, drag, floating transform, animation playback,
        // or live preview finishes before diffing pixels so intermediate frames are never recorded.
        if self.stroke.is_some()
            || self.drag.is_some()
            || self.pencil_last.is_some()
            || self.clone_stroke.is_some()
            || self.recolor_stroke.is_some()
            || self.animation_playing
            || self.floating_shape.is_some()
            || self.paste_transform.is_some()
            || self.live_effect_preview.is_some()
            || self.workchain_live_preview.is_some()
            || self.gradient_preview.is_some()
            || self.selection_preview.is_some()
            || self.recolor_live.is_some()
            || self.fill_live.is_some()
            || self.smart_select_session.is_some()
            || self.krita_suite.transform.preview_base.is_some()
            || self.krita_suite.layer_styles_preview_base.is_some()
            || self.krita_suite.color_studio_preview_base.is_some()
            || self.doc.active_layer().is_group()
        {
            return;
        }
        let path = self.active_path();
        let cur_surface = &self.doc.active_layer().surface;
        let same_context = self.krita_suite.macro_record_snapshot.as_ref().is_some_and(
            |(snap_sid, snap_frame, snap_path, before)| {
                *snap_sid == self.active_session_id
                    && *snap_frame == self.animation_index
                    && snap_path == &path
                    && before.width() == cur_surface.width()
                    && before.height() == cur_surface.height()
            },
        );
        if same_context {
            let label = self
                .history
                .undo_labels()
                .next()
                .map(|s| s.to_owned())
                .unwrap_or_else(|| "Canvas Edit".to_owned());
            let patch = self
                .krita_suite
                .macro_record_snapshot
                .as_ref()
                .and_then(|(_, _, _, before)| {
                    vpaint_core::encode_surface_diff_patch(before, cur_surface, label)
                });
            if let Some(step) = patch {
                let depth = self.history.undo_len();
                let step_idx = self.krita_suite.macro_steps.len();
                self.krita_suite.macro_steps.push(step);
                self.krita_suite.macro_recorded_depths.push((depth, step_idx));
                self.krita_suite.macro_undone_steps.clear();
                self.krita_suite.macro_record_snapshot = Some((
                    self.active_session_id,
                    self.animation_index,
                    path,
                    self.doc.active_layer().surface.clone(),
                ));
            }
        } else {
            // Context or canvas dimensions changed: refresh snapshot so diff tracking never freezes
            // and cross-tab / cross-frame switches never emit bogus PaintPatches.
            self.krita_suite.macro_record_snapshot = Some((
                self.active_session_id,
                self.animation_index,
                path,
                self.doc.active_layer().surface.clone(),
            ));
        }
    }

    /// Starts macro recording cleanly by settling any open live previews or floating transforms
    /// first so the initial diff snapshot is never polluted by preview pixels.
    pub(crate) fn start_macro_recording(&mut self) {
        self.discard_live_effect_preview();
        self.commit_smart_select_session();
        self.commit_paste_transform();
        self.commit_shape();
        self.krita_suite.macro_recording = true;
        self.krita_suite.macro_active_stroke = None;
        self.krita_suite.macro_recorded_depths.clear();
        self.krita_suite.macro_undone_steps.clear();
        self.refresh_macro_record_snapshot();
        self.status =
            "Macro recording started — effects, drawings, layers, selections & view changes are captured."
                .to_owned();
    }

    /// Stops macro recording and clears temporary recording snapshots.
    pub(crate) fn stop_macro_recording(&mut self) {
        self.krita_suite.macro_recording = false;
        self.krita_suite.macro_active_stroke = None;
        self.krita_suite.macro_record_snapshot = None;
        self.krita_suite.macro_record_view_state = None;
        self.krita_suite.macro_recorded_depths.clear();
        self.krita_suite.macro_undone_steps.clear();
        self.status = format!(
            "Macro recording stopped ({} step{})",
            self.krita_suite.macro_steps.len(),
            if self.krita_suite.macro_steps.len() == 1 {
                ""
            } else {
                "s"
            }
        );
    }

    /// Execute a sequence of `MacroStep`s atomically (single Undo step) with full app
    /// capabilities, pre-flight guards (AI lock, modal dialogs, active drags), and
    /// hidden-layer / Alpha Lock enforcement.
    pub(crate) fn execute_macro_steps(&mut self, name: &str, steps: &[vpaint_core::MacroStep]) {
        if steps.is_empty() {
            let msg = format!("Macro '{name}' has no steps.");
            self.status = msg.clone();
            self.krita_suite.macro_feedback = Some((true, msg));
            return;
        }
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            let msg = format!("Macro '{name}' blocked: AI job running ({lock_label}).");
            self.status = msg.clone();
            self.krita_suite.macro_feedback = Some((true, msg));
            return;
        }
        if self.any_non_text_dialog_open() || self.show_text_dialog {
            let msg = format!("Macro '{name}' blocked: close open dialogs first.");
            self.status = msg.clone();
            self.krita_suite.macro_feedback = Some((true, msg));
            return;
        }
        if self.stroke.is_some() || self.drag.is_some() {
            let msg = format!("Macro '{name}' blocked: finish the active stroke/drag first.");
            self.status = msg.clone();
            self.krita_suite.macro_feedback = Some((true, msg));
            return;
        }
        self.discard_live_effect_preview();
        self.commit_smart_select_session();
        self.commit_paste_transform();
        self.commit_shape();

        let before_doc = self.doc.snapshot();
        let prev_replaying = self.krita_suite.macro_replaying;
        self.krita_suite.macro_replaying = true;
        let mut skipped_bitmap = 0usize;

        for step in steps {
            let can_edit_bitmap =
                !self.doc.active_layer().is_group() && self.active_is_effectively_visible();
            match step {
                vpaint_core::MacroStep::ApplyEffect(spec) => {
                    if can_edit_bitmap {
                        self.apply_effect_to_active_layer(*spec);
                    } else {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::ApplyGamutMask {
                    mask,
                    anchor_hue_deg,
                } => {
                    if can_edit_bitmap {
                        let base = self.doc.active_layer().surface.clone();
                        let mut out = Surface::transparent(self.doc.width(), self.doc.height());
                        vpaint_core::apply_gamut_mask_into(
                            &base,
                            &mut out,
                            *mask,
                            *anchor_hue_deg,
                        );
                        if self.doc.active_layer().alpha_lock {
                            vpaint_core::preserve_alpha_from_snapshot(&mut out, &base, None);
                        }
                        self.doc.active_layer_mut().surface = out;
                        self.dirty = true;
                        self.gpu_dirty = true;
                        self.clear_partial_upload();
                    } else {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::ApplyLayerStyles(cfg) => {
                    if can_edit_bitmap {
                        let base = self.doc.active_layer().surface.clone();
                        let mut styled = vpaint_core::apply_layer_styles(&base, cfg);
                        if self.doc.active_layer().alpha_lock {
                            vpaint_core::preserve_alpha_from_snapshot(&mut styled, &base, None);
                        }
                        self.doc.active_layer_mut().surface = styled;
                        self.dirty = true;
                        self.gpu_dirty = true;
                        self.clear_partial_upload();
                    } else {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::HdrTonemap { exposure_ev } => {
                    if can_edit_bitmap {
                        let base = self.doc.active_layer().surface.clone();
                        let mut out = Surface::transparent(self.doc.width(), self.doc.height());
                        vpaint_core::apply_hdr_tonemap_into(&base, &mut out, *exposure_ev);
                        if self.doc.active_layer().alpha_lock {
                            vpaint_core::preserve_alpha_from_snapshot(&mut out, &base, None);
                        }
                        self.doc.active_layer_mut().surface = out;
                        self.dirty = true;
                        self.gpu_dirty = true;
                        self.clear_partial_upload();
                    } else {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::FlipHorizontal => {
                    if can_edit_bitmap {
                        self.flip_active_layer(true);
                    } else {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::FlipVertical => {
                    if can_edit_bitmap {
                        self.flip_active_layer(false);
                    } else {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::RotateLayer { degrees } => {
                    if can_edit_bitmap {
                        self.rotate_active_layer(*degrees);
                    } else {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::RotateImage { clockwise } => {
                    self.rotate_quarter(*clockwise);
                }
                vpaint_core::MacroStep::PaintStroke {
                    points,
                    color,
                    radius,
                    hardness,
                    opacity,
                    erase,
                } => {
                    if can_edit_bitmap && !points.is_empty() {
                        let alpha_snap = self
                            .doc
                            .active_layer()
                            .alpha_lock
                            .then(|| self.doc.active_layer().surface.clone());
                        let settings = vpaint_core::BrushSettings {
                            radius: *radius,
                            hardness: *hardness,
                            opacity: *opacity,
                            ..vpaint_core::BrushSettings::default()
                        };
                        let kind = if *erase {
                            vpaint_core::BrushKind::Erase
                        } else {
                            vpaint_core::BrushKind::Paint
                        };
                        let (surface, selection) =
                            self.doc.active_layer_surface_and_selection_mut();
                        if points.len() == 1 {
                            let p = Point::new(points[0].0, points[0].1);
                            let _ = vpaint_core::paint_line_dirty(
                                surface, selection, *color, &settings, kind, p, p,
                            );
                        } else {
                            for (i, w) in points.windows(2).enumerate() {
                                let from = Point::new(w[0].0, w[0].1);
                                let to = Point::new(w[1].0, w[1].1);
                                if i == 0 {
                                    let _ = vpaint_core::paint_line_dirty(
                                        surface, selection, *color, &settings, kind, from, to,
                                    );
                                } else {
                                    let _ = vpaint_core::paint_line_dirty_continue(
                                        surface, selection, *color, &settings, kind, from, to,
                                    );
                                }
                            }
                        }
                        if let Some(snap) = alpha_snap.as_ref() {
                            vpaint_core::preserve_alpha_from_snapshot(
                                &mut self.doc.active_layer_mut().surface,
                                snap,
                                None,
                            );
                        }
                        self.dirty = true;
                        self.gpu_dirty = true;
                        self.clear_partial_upload();
                    } else if !can_edit_bitmap {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::FloodFill {
                    x,
                    y,
                    color,
                    tolerance,
                    contiguous,
                } => {
                    if can_edit_bitmap {
                        let alpha_snap = self
                            .doc
                            .active_layer()
                            .alpha_lock
                            .then(|| self.doc.active_layer().surface.clone());
                        let (surface, selection) =
                            self.doc.active_layer_surface_and_selection_mut();
                        let _ = crate::ops::flood_fill_ex(
                            surface,
                            None,
                            selection,
                            Point::new(*x, *y),
                            *color,
                            *tolerance,
                            *contiguous,
                        );
                        if let Some(snap) = alpha_snap.as_ref() {
                            vpaint_core::preserve_alpha_from_snapshot(
                                &mut self.doc.active_layer_mut().surface,
                                snap,
                                None,
                            );
                        }
                        self.dirty = true;
                        self.gpu_dirty = true;
                        self.clear_partial_upload();
                    } else {
                        skipped_bitmap += 1;
                    }
                }
                vpaint_core::MacroStep::SelectTool(tool) => self.select_tool(*tool),
                vpaint_core::MacroStep::SetColor { primary, secondary } => {
                    if let Some(c) = primary {
                        self.color = *c;
                    }
                    if let Some(c) = secondary {
                        self.color2 = *c;
                    }
                }
                vpaint_core::MacroStep::LayerAction(act) => match act {
                    vpaint_core::MacroLayerAction::AddLayer => self.add_layer(),
                    vpaint_core::MacroLayerAction::DuplicateLayer => self.duplicate_active_layer(),
                    vpaint_core::MacroLayerAction::DeleteLayer => self.delete_active_layer(),
                    vpaint_core::MacroLayerAction::MergeDown => self.merge_down_active(),
                    vpaint_core::MacroLayerAction::Flatten => self.flatten_document(),
                    vpaint_core::MacroLayerAction::ToggleVisibility => {
                        self.toggle_active_layer_visibility();
                    }
                    vpaint_core::MacroLayerAction::SetOpacity(v) => {
                        self.set_active_layer_opacity(*v);
                    }
                    vpaint_core::MacroLayerAction::ToggleGreyout => {
                        let path = self.active_path();
                        let next = !self.doc.active_layer().greyout;
                        self.set_layer_greyout_at(&path, next);
                    }
                },
                vpaint_core::MacroStep::ViewAction(act) => match act {
                    vpaint_core::MacroViewAction::SetSymmetry(mode) => {
                        self.symmetry_mode = *mode;
                    }
                    vpaint_core::MacroViewAction::ToggleWrapAround => {
                        self.wrap_around_mode = !self.wrap_around_mode;
                    }
                    vpaint_core::MacroViewAction::ToggleMirrorX => {
                        self.view_mirror_x = !self.view_mirror_x;
                    }
                    vpaint_core::MacroViewAction::ToggleMirrorY => {
                        self.view_mirror_y = !self.view_mirror_y;
                    }
                    vpaint_core::MacroViewAction::ZoomReset => self.set_zoom(1.0),
                    vpaint_core::MacroViewAction::FitToWindow => self.fit_pending = true,
                },
                vpaint_core::MacroStep::SelectionAction(act) => match act {
                    vpaint_core::MacroSelectionAction::SelectAll => self.select_all_selection(),
                    vpaint_core::MacroSelectionAction::Deselect => self.deselect(),
                    vpaint_core::MacroSelectionAction::InvertSelection => self.invert_selection(),
                    vpaint_core::MacroSelectionAction::DeleteSelection => self.delete_selection(),
                    vpaint_core::MacroSelectionAction::FillSelectionPrimary => {
                        self.fill_selection_with_primary();
                    }
                },
                vpaint_core::MacroStep::PaintPatch {
                    label: _,
                    x,
                    y,
                    width,
                    height,
                    rgba_rle,
                } => {
                    if can_edit_bitmap {
                        let alpha_snap = self
                            .doc
                            .active_layer()
                            .alpha_lock
                            .then(|| self.doc.active_layer().surface.clone());
                        vpaint_core::apply_paint_patch(
                            &mut self.doc.active_layer_mut().surface,
                            *x,
                            *y,
                            *width,
                            *height,
                            rgba_rle,
                        );
                        if let Some(snap) = alpha_snap.as_ref() {
                            vpaint_core::preserve_alpha_from_snapshot(
                                &mut self.doc.active_layer_mut().surface,
                                snap,
                                None,
                            );
                        }
                        self.dirty = true;
                        self.gpu_dirty = true;
                        self.clear_partial_upload();
                    } else {
                        skipped_bitmap += 1;
                    }
                }
            }
        }
        self.krita_suite.macro_replaying = prev_replaying;
        let after_doc = self.doc.snapshot();
        let changed = after_doc != before_doc;
        if !prev_replaying && changed {
            self.history
                .record_transition_labeled(before_doc, after_doc, format!("Macro: {name}"));
            self.dirty = true;
            self.gpu_dirty = true;
            self.thumbnails_dirty = true;
            self.clear_partial_upload();
        }
        self.sync_edit_layer_mask();
        self.refresh_macro_record_snapshot();
        let has_doc_mutating_step = steps.iter().any(|s| {
            !matches!(
                s,
                vpaint_core::MacroStep::ViewAction(_)
                    | vpaint_core::MacroStep::SelectTool(_)
                    | vpaint_core::MacroStep::SetColor { .. }
            )
        });
        let (is_warn, msg) = if skipped_bitmap > 0 {
            (
                true,
                format!(
                    "Macro '{name}': {skipped_bitmap}/{} step(s) skipped (active layer is hidden or a group).",
                    steps.len()
                ),
            )
        } else if !changed && has_doc_mutating_step {
            (
                true,
                format!(
                    "Macro '{name}' ran ({} steps) — no visible change on active layer (layer may be empty/uniform).",
                    steps.len()
                ),
            )
        } else {
            (
                false,
                format!("Macro '{name}' executed ({} steps)", steps.len()),
            )
        };
        self.status = msg.clone();
        self.krita_suite.macro_feedback = Some((is_warn, msg));
    }

    /// Check if a pressed key combination matches any saved macro's assigned hotkey.
    pub(crate) fn try_trigger_macro_hotkey(&mut self, ctx: &egui::Context) -> bool {
        if self.saved_macros.is_empty() {
            return false;
        }
        let Some(pressed) = capture_pressed_macro_hotkey(ctx) else {
            return false;
        };
        if check_builtin_macro_hotkey_conflict(&pressed).is_some() {
            return false;
        }
        let found = self
            .saved_macros
            .iter()
            .position(|m| m.hotkey.as_ref() == Some(&pressed));
        if let Some(idx) = found {
            let name = self.saved_macros[idx].name.clone();
            let steps = self.saved_macros[idx].steps.clone();
            self.execute_macro_steps(&name, &steps);
            return true;
        }
        false
    }

    /// Generates a unique macro name that does not collide with any existing saved macro.
    pub(crate) fn next_unique_macro_name(&self, base: &str) -> String {
        let trimmed = base.trim();
        let stem = if trimmed.is_empty() { "Macro" } else { trimmed };
        if !self.saved_macros.iter().any(|m| m.name == stem) {
            return stem.to_owned();
        }
        let mut n = 2usize;
        loop {
            let candidate = format!("{stem} {n}");
            if !self.saved_macros.iter().any(|m| m.name == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Starts a fresh, unsaved macro draft (deselecting any currently edited macro)
    /// and inherits the currently active folder filter as its default folder.
    pub(crate) fn start_new_macro_draft(&mut self) {
        self.krita_suite.macro_editing_idx = None;
        self.krita_suite.macro_steps.clear();
        self.krita_suite.macro_draft_name = self.next_unique_macro_name("Macro");
        self.krita_suite.macro_draft_folder = match &self.krita_suite.macro_folder_filter {
            MacroFolderFilter::Folder(f) => Some(f.clone()),
            MacroFolderFilter::All | MacroFolderFilter::Unfiled => None,
        };
        self.krita_suite.macro_hotkey_capture = None;
        self.krita_suite.macro_hotkey_error = None;
        self.krita_suite.macro_feedback =
            Some((false, "Started new empty macro draft.".to_owned()));
    }

    /// Returns all known macro folder names (explicit user folders + folders referenced
    /// by saved macros), sorted case-insensitively and deduplicated.
    pub(crate) fn all_macro_folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = Vec::new();
        let mut push_unique = |raw: &str| {
            let t = raw.trim();
            if t.is_empty() {
                return;
            }
            if !folders.iter().any(|f| f.eq_ignore_ascii_case(t)) {
                folders.push(t.to_owned());
            }
        };
        for f in &self.macro_folders {
            push_unique(f);
        }
        for m in &self.saved_macros {
            if let Some(f) = m.folder.as_deref() {
                push_unique(f);
            }
        }
        folders.sort_by_key(|a| a.to_ascii_lowercase());
        folders
    }

    /// Ensures a macro folder exists in `self.macro_folders`, returning its canonical name.
    pub(crate) fn ensure_macro_folder(&mut self, name: &str) -> Option<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(existing) = self
            .macro_folders
            .iter()
            .find(|f| f.eq_ignore_ascii_case(trimmed))
        {
            return Some(existing.clone());
        }
        let owned = trimmed.to_owned();
        self.macro_folders.push(owned.clone());
        self.macro_folders.sort_by_key(|a| a.to_ascii_lowercase());
        self.settings_dirty = true;
        Some(owned)
    }

    /// Renames a macro folder and updates every saved macro, filter, and draft referencing it.
    pub(crate) fn rename_macro_folder(&mut self, old: &str, new_raw: &str) -> bool {
        let new_name = new_raw.trim();
        if new_name.is_empty() || new_name == old {
            return false;
        }
        if self
            .all_macro_folders()
            .iter()
            .any(|f| !f.eq_ignore_ascii_case(old) && f.eq_ignore_ascii_case(new_name))
        {
            self.krita_suite.macro_feedback = Some((
                true,
                format!("Folder '{new_name}' already exists."),
            ));
            return false;
        }
        for f in &mut self.macro_folders {
            if f.eq_ignore_ascii_case(old) {
                *f = new_name.to_owned();
            }
        }
        if !self
            .macro_folders
            .iter()
            .any(|f| f.eq_ignore_ascii_case(new_name))
        {
            self.macro_folders.push(new_name.to_owned());
        }
        self.macro_folders.sort_by_key(|a| a.to_ascii_lowercase());
        for m in &mut self.saved_macros {
            if m.folder
                .as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case(old))
            {
                m.folder = Some(new_name.to_owned());
            }
        }
        if self
            .krita_suite
            .macro_draft_folder
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(old))
        {
            self.krita_suite.macro_draft_folder = Some(new_name.to_owned());
        }
        if let MacroFolderFilter::Folder(f) = &self.krita_suite.macro_folder_filter
            && f.eq_ignore_ascii_case(old)
        {
            self.krita_suite.macro_folder_filter = MacroFolderFilter::Folder(new_name.to_owned());
        }
        self.settings_dirty = true;
        let msg = format!("Renamed folder '{old}' → '{new_name}'");
        self.status = msg.clone();
        self.krita_suite.macro_feedback = Some((false, msg));
        true
    }

    /// Deletes a macro folder and safely moves all its macros to Unfiled (never deletes macros).
    pub(crate) fn delete_macro_folder(&mut self, folder: &str) {
        self.macro_folders.retain(|f| !f.eq_ignore_ascii_case(folder));
        let mut moved = 0usize;
        for m in &mut self.saved_macros {
            if m.folder
                .as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case(folder))
            {
                m.folder = None;
                moved += 1;
            }
        }
        if self
            .krita_suite
            .macro_draft_folder
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(folder))
        {
            self.krita_suite.macro_draft_folder = None;
        }
        if let MacroFolderFilter::Folder(f) = &self.krita_suite.macro_folder_filter
            && f.eq_ignore_ascii_case(folder)
        {
            self.krita_suite.macro_folder_filter = MacroFolderFilter::All;
        }
        self.settings_dirty = true;
        let msg = if moved > 0 {
            format!("Deleted folder '{folder}' ({moved} macro(s) moved to Unfiled)")
        } else {
            format!("Deleted empty folder '{folder}'")
        };
        self.status = msg.clone();
        self.krita_suite.macro_feedback = Some((false, msg));
    }

    /// Duplicates saved macro `idx` right after itself with a unique name and cleared hotkey.
    pub(crate) fn duplicate_saved_macro(&mut self, idx: usize) -> Option<usize> {
        let src = self.saved_macros.get(idx)?.clone();
        let copy_name = self.next_unique_macro_name(&format!("{} Copy", src.name));
        let insert_at = idx + 1;
        self.saved_macros.insert(
            insert_at,
            vpaint_core::ActionMacro {
                name: copy_name.clone(),
                folder: src.folder.clone(),
                hotkey: None,
                steps: src.steps,
            },
        );
        if let Some(ed) = self.krita_suite.macro_editing_idx
            && ed >= insert_at
        {
            self.krita_suite.macro_editing_idx = Some(ed + 1);
        }
        if let Some(cap) = self.krita_suite.macro_hotkey_capture
            && cap >= insert_at
        {
            self.krita_suite.macro_hotkey_capture = Some(cap + 1);
        }
        self.settings_dirty = true;
        let msg = format!("Duplicated macro as '{copy_name}'");
        self.status = msg.clone();
        self.krita_suite.macro_feedback = Some((false, msg));
        Some(insert_at)
    }

    /// Deletes saved macro `idx` and keeps `macro_editing_idx` & `macro_hotkey_capture` valid.
    pub(crate) fn delete_saved_macro(&mut self, idx: usize) {
        if idx >= self.saved_macros.len() {
            return;
        }
        let removed = self.saved_macros.remove(idx);
        match self.krita_suite.macro_editing_idx {
            Some(ed) if ed == idx => {
                self.krita_suite.macro_editing_idx = None;
            }
            Some(ed) if ed > idx => {
                self.krita_suite.macro_editing_idx = Some(ed - 1);
            }
            _ => {}
        }
        match self.krita_suite.macro_hotkey_capture {
            Some(cap) if cap == idx => {
                self.krita_suite.macro_hotkey_capture = None;
            }
            Some(cap) if cap > idx => {
                self.krita_suite.macro_hotkey_capture = Some(cap - 1);
            }
            _ => {}
        }
        self.settings_dirty = true;
        let msg = format!("Deleted macro '{}'", removed.name);
        self.status = msg.clone();
        self.krita_suite.macro_feedback = Some((false, msg));
    }


    fn show_macro_recorder_docker(&mut self, ctx: &egui::Context) {
        if !self.krita_suite.show_macro_recorder {
            self.krita_suite.macro_hotkey_capture = None;
            return;
        }
        // Handle live hotkey capture for a saved macro before rendering UI.
        if let Some(capture_idx) = self.krita_suite.macro_hotkey_capture {
            if capture_idx >= self.saved_macros.len() {
                self.krita_suite.macro_hotkey_capture = None;
            } else {
                let (esc, clear_key) = ctx.input(|i| {
                    let plain = !i.modifiers.ctrl
                        && !i.modifiers.command
                        && !i.modifiers.alt
                        && !i.modifiers.shift;
                    (
                        i.key_pressed(egui::Key::Escape),
                        plain
                            && (i.key_pressed(egui::Key::Backspace)
                                || i.key_pressed(egui::Key::Delete)),
                    )
                });
                if esc {
                    self.krita_suite.macro_hotkey_capture = None;
                    self.krita_suite.macro_hotkey_error = None;
                } else if clear_key {
                    self.saved_macros[capture_idx].hotkey = None;
                    self.krita_suite.macro_hotkey_capture = None;
                    self.krita_suite.macro_hotkey_error = None;
                    self.settings_dirty = true;
                    self.status = format!(
                        "Cleared hotkey for macro '{}'",
                        self.saved_macros[capture_idx].name
                    );
                } else if let Some(candidate) = capture_pressed_macro_hotkey(ctx) {
                    if let Some(conflict) =
                        check_macro_hotkey_conflict(&candidate, capture_idx, &self.saved_macros)
                    {
                        let msg = format!(
                            "Hotkey {} is already used by: {conflict}",
                            candidate.format_label()
                        );
                        self.krita_suite.macro_hotkey_error = Some(msg.clone());
                        self.krita_suite.macro_feedback = Some((true, msg.clone()));
                        self.status = msg;
                    } else {
                        let label = candidate.format_label();
                        let name = self.saved_macros[capture_idx].name.clone();
                        self.saved_macros[capture_idx].hotkey = Some(candidate);
                        self.krita_suite.macro_hotkey_capture = None;
                        self.krita_suite.macro_hotkey_error = None;
                        self.settings_dirty = true;
                        let msg = format!("Assigned hotkey {label} to macro '{name}'");
                        self.status = msg.clone();
                        self.krita_suite.macro_feedback = Some((false, msg));
                    }
                }
            }
        }

        let mut open = true;
        let mut start_new_draft = false;
        let mut add_current_history = false;
        let mut deselect_editing = false;
        let mut run_draft = false;
        let mut save_to_library = false;
        let mut save_as_copy = false;
        let mut open_save = false;
        let mut open_load = false;
        let mut run_saved: Option<usize> = None;
        let mut toggle_select_saved: Option<usize> = None;
        let mut duplicate_saved: Option<usize> = None;
        let mut delete_saved: Option<usize> = None;
        let mut move_saved_folder: Option<(usize, Option<String>)> = None;
        let mut create_folder_name: Option<String> = None;
        let mut commit_rename_folder: Option<(String, String)> = None;
        let mut delete_folder_name: Option<String> = None;
        let mut run_glitch_preset: Option<vpaint_core::ActionMacro> = None;
        let mut load_glitch_preset: Option<vpaint_core::ActionMacro> = None;
        let mut save_glitch_preset: Option<vpaint_core::ActionMacro> = None;

        if self
            .krita_suite
            .macro_editing_idx
            .is_some_and(|i| i >= self.saved_macros.len())
        {
            self.krita_suite.macro_editing_idx = None;
        }
        let folders = self.all_macro_folders();
        let accent = self.accent_color();
        egui::Window::new("Action Macro Recorder & Hotkeys")
            .id(egui::Id::new("vpaint_macro_recorder_docker"))
            .open(&mut open)
            .default_width(440.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .stroke(egui::Stroke::new(1.5_f32, accent)),
            )
            .show(ctx, |ui| {
                // Top bar: Live Recording + New Macro + Add Current History
                ui.horizontal_wrapped(|ui| {
                    if self.krita_suite.macro_recording {
                        let stop_btn = egui::Button::new(
                            egui::RichText::new("■ Stop Recording")
                                .strong()
                                .color(egui::Color32::from_rgb(255, 96, 96)),
                        );
                        if ui.add(stop_btn).clicked() {
                            self.stop_macro_recording();
                        }
                        ui.colored_label(
                            egui::Color32::from_rgb(255, 110, 110),
                            format!("● REC ({} steps)", self.krita_suite.macro_steps.len()),
                        );
                    } else {
                        if crate::theme::button(ui, "● Record Actions").clicked() {
                            self.start_macro_recording();
                        }
                    }
                    if crate::theme::button(ui, "+ New")
                        .on_hover_text(
                            "Deselect current macro and start a fresh empty draft",
                        )
                        .clicked()
                    {
                        start_new_draft = true;
                    }
                    if crate::theme::small_button(ui, "+ Add Current History")
                        .on_hover_text(
                            "Append all recorded actions from the active tab's current undo history",
                        )
                        .clicked()
                    {
                        add_current_history = true;
                    }
                });
                ui.separator();

                // Editor context indicator: Editing saved macro vs New Draft
                ui.horizontal(|ui| {
                    if let Some(ed_idx) = self.krita_suite.macro_editing_idx
                        && let Some(m) = self.saved_macros.get(ed_idx)
                    {
                        ui.colored_label(accent, format!("Editing: {}", m.name));
                        if crate::theme::small_button(ui, "Deselect")
                            .on_hover_text(
                                "Detach from saved macro (keeps steps as an unsaved draft)",
                            )
                            .clicked()
                        {
                            deselect_editing = true;
                        }
                    } else {
                        ui.weak("New Draft (unsaved)");
                    }
                });

                // Name + Folder row
                ui.horizontal(|ui| {
                    ui.label("Name:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.krita_suite.macro_draft_name)
                            .desired_width(155.0)
                            .hint_text("Macro name…"),
                    );
                    ui.label("Folder:");
                    let current_folder_label = self
                        .krita_suite
                        .macro_draft_folder
                        .as_deref()
                        .unwrap_or("Unfiled");
                    egui::ComboBox::from_id_salt("vpaint_macro_draft_folder_combo")
                        .selected_text(current_folder_label)
                        .width(105.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.krita_suite.macro_draft_folder,
                                None,
                                "Unfiled",
                            );
                            for folder in &folders {
                                ui.selectable_value(
                                    &mut self.krita_suite.macro_draft_folder,
                                    Some(folder.clone()),
                                    format!("📁 {folder}"),
                                );
                            }
                        });
                });

                // Workchain-style Effect Picker (searchable + categorized)
                egui::CollapsingHeader::new("+ Add Effect (All Filters)")
                    .id_salt("vpaint_macro_add_effect_picker")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(
                                    &mut self.krita_suite.macro_effect_search,
                                )
                                .desired_width(220.0)
                                .hint_text("Search effects…"),
                            );
                            if !self.krita_suite.macro_effect_search.is_empty()
                                && ui
                                    .add(egui::Button::new("×").frame(false))
                                    .on_hover_text("Clear search")
                                    .clicked()
                            {
                                self.krita_suite.macro_effect_search.clear();
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            crate::theme::selectable_value(
                                ui,
                                &mut self.krita_suite.macro_effect_category,
                                None,
                                "All",
                            );
                            for cat in crate::effect_menu::EffectCategory::ALL {
                                if cat == crate::effect_menu::EffectCategory::Ai {
                                    continue;
                                }
                                crate::theme::selectable_value(
                                    ui,
                                    &mut self.krita_suite.macro_effect_category,
                                    Some(cat),
                                    cat.label(),
                                );
                            }
                        });
                        let entries = crate::mcp_ui::filtered_picker_entries(
                            self.krita_suite.macro_effect_category,
                            &self.krita_suite.macro_effect_search,
                        );
                        let show_headers = self.krita_suite.macro_effect_category.is_none();
                        egui::ScrollArea::vertical()
                            .id_salt("vpaint_macro_effect_picker_scroll")
                            .max_height(155.0)
                            .show(ui, |ui| {
                                let mut last_cat: Option<crate::effect_menu::EffectCategory> = None;
                                let mut any = false;
                                for entry in &entries {
                                    if let crate::mcp_ui::PickerEntry::Classical {
                                        title,
                                        spec,
                                        ..
                                    } = entry
                                    {
                                        any = true;
                                        let cat = entry.category();
                                        if show_headers && last_cat != Some(cat) {
                                            ui.label(
                                                egui::RichText::new(cat.label())
                                                    .strong()
                                                    .small()
                                                    .color(accent),
                                            );
                                            last_cat = Some(cat);
                                        }
                                        ui.push_id(("macro_eff_pick", *title), |ui| {
                                            ui.horizontal(|ui| {
                                                if crate::theme::small_button(ui, "+ Add")
                                                    .clicked()
                                                {
                                                    let initial =
                                                        crate::mcp_effect_params::initial_workchain_spec(
                                                            *spec,
                                                        );
                                                    let new_idx =
                                                        self.krita_suite.macro_steps.len();
                                                    self.krita_suite.macro_steps.push(
                                                        vpaint_core::MacroStep::ApplyEffect(
                                                            initial,
                                                        ),
                                                    );
                                                    self.krita_suite.macro_expanded_step =
                                                        Some(new_idx);
                                                }
                                                ui.label(*title);
                                            });
                                        });
                                    }
                                }
                                if !any {
                                    ui.weak("No matching effects.");
                                }
                            });
                    });

                ui.collapsing("Quick-Add Actions", |ui| {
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
                            self.krita_suite
                                .macro_steps
                                .push(vpaint_core::MacroStep::HdrTonemap {
                                    exposure_ev: self.krita_suite.hdr_exposure_ev,
                                });
                        }
                        if crate::theme::small_button(ui, "+ Gamut Mask").clicked() {
                            self.krita_suite
                                .macro_steps
                                .push(vpaint_core::MacroStep::ApplyGamutMask {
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
                        if let Some(last_eff) = self.last_effect
                            && crate::theme::small_button(
                                ui,
                                format!("+ Last Effect ({})", last_eff.label()),
                            )
                            .clicked()
                        {
                            self.krita_suite
                                .macro_steps
                                .push(vpaint_core::MacroStep::ApplyEffect(last_eff));
                        }
                    });
                });

                let mut remove_idx = None;
                let mut swap_pair = None;
                let len = self.krita_suite.macro_steps.len();
                if self
                    .krita_suite
                    .macro_expanded_step
                    .is_some_and(|idx| idx >= len)
                {
                    self.krita_suite.macro_expanded_step = None;
                }
                egui::ScrollArea::vertical()
                    .id_salt("vpaint_macro_steps_scroll")
                    .max_height(175.0)
                    .show(ui, |ui| {
                        if len == 0 {
                            ui.weak(
                                "No steps yet. Press ● Record Actions, + Add Effect, or + Add Current History.",
                            );
                        }
                        for i in 0..len {
                            let is_effect = matches!(
                                self.krita_suite.macro_steps[i],
                                vpaint_core::MacroStep::ApplyEffect(_)
                            );
                            let expanded = self.krita_suite.macro_expanded_step == Some(i);
                            ui.push_id(("macro_draft_step", i), |ui| {
                                ui.horizontal(|ui| {
                                    if let vpaint_core::MacroStep::ApplyEffect(spec) =
                                        &self.krita_suite.macro_steps[i]
                                    {
                                        let title =
                                            crate::mcp_effect_params::effect_display_name(spec);
                                        let summary =
                                            crate::mcp_effect_params::effect_spec_summary(spec);
                                        if summary.is_empty() {
                                            ui.label(format!("{}. {title}", i + 1));
                                        } else {
                                            ui.label(format!("{}. {title}", i + 1));
                                            ui.weak(format!("({summary})"));
                                        }
                                    } else {
                                        ui.label(format!(
                                            "{}. {}",
                                            i + 1,
                                            self.krita_suite.macro_steps[i].label()
                                        ));
                                    }
                                    if is_effect
                                        && crate::theme::small_button(
                                            ui,
                                            if expanded { "▾" } else { "⚙" },
                                        )
                                        .on_hover_text("Edit effect parameters")
                                        .clicked()
                                    {
                                        self.krita_suite.macro_expanded_step =
                                            if expanded { None } else { Some(i) };
                                    }
                                    if i > 0 && crate::theme::small_button(ui, "↑").clicked() {
                                        swap_pair = Some((i, i - 1));
                                    }
                                    if i + 1 < len && crate::theme::small_button(ui, "↓").clicked() {
                                        swap_pair = Some((i, i + 1));
                                    }
                                    if crate::theme::small_button(ui, "✕").clicked() {
                                        remove_idx = Some(i);
                                    }
                                });
                                if expanded
                                    && let vpaint_core::MacroStep::ApplyEffect(spec) =
                                        &mut self.krita_suite.macro_steps[i]
                                {
                                    ui.indent(("macro_eff_params", i), |ui| {
                                        crate::mcp_effect_params::edit_effect_spec_ui(ui, spec);
                                    });
                                }
                            });
                        }
                    });
                if let Some((a, b)) = swap_pair {
                    self.krita_suite.macro_steps.swap(a, b);
                    if self.krita_suite.macro_expanded_step == Some(a) {
                        self.krita_suite.macro_expanded_step = Some(b);
                    } else if self.krita_suite.macro_expanded_step == Some(b) {
                        self.krita_suite.macro_expanded_step = Some(a);
                    }
                }
                if let Some(i) = remove_idx {
                    self.krita_suite.macro_steps.remove(i);
                    match self.krita_suite.macro_expanded_step {
                        Some(exp) if exp == i => self.krita_suite.macro_expanded_step = None,
                        Some(exp) if exp > i => self.krita_suite.macro_expanded_step = Some(exp - 1),
                        _ => {}
                    }
                }

                // Draft action bar: Run, Save/Update, Save as Copy, Clear, Export, Import
                let has_steps = !self.krita_suite.macro_steps.is_empty();
                let is_editing = self.krita_suite.macro_editing_idx.is_some();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(has_steps, crate::theme::CornerButton::new("▶ Run Draft"))
                        .clicked()
                    {
                        run_draft = true;
                    }
                    let primary_save_label = if is_editing {
                        "Update Macro"
                    } else {
                        "Save to Library"
                    };
                    if ui
                        .add_enabled(
                            has_steps,
                            crate::theme::CornerButton::new(primary_save_label),
                        )
                        .clicked()
                    {
                        save_to_library = true;
                    }
                    if is_editing
                        && ui
                            .add_enabled(
                                has_steps,
                                crate::theme::CornerButton::new("Save as Copy").small(),
                            )
                            .on_hover_text("Save as a new macro without overwriting the selected one")
                            .clicked()
                    {
                        save_as_copy = true;
                    }
                    if has_steps && crate::theme::small_button(ui, "Clear").clicked() {
                        self.krita_suite.macro_steps.clear();
                    }
                    if ui
                        .add_enabled(has_steps, crate::theme::CornerButton::new("Export…").small())
                        .clicked()
                    {
                        open_save = true;
                    }
                    if crate::theme::small_button(ui, "Import…").clicked() {
                        open_load = true;
                    }
                });

                ui.separator();

                // Library header: Title + Search + "+ Folder"
                ui.horizontal(|ui| {
                    ui.strong("Macro Library & Hotkeys");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::theme::small_button(ui, "+ Folder")
                            .on_hover_text("Create a new folder to organize macro chains")
                            .clicked()
                        {
                            self.krita_suite.macro_new_folder_open =
                                !self.krita_suite.macro_new_folder_open;
                            self.krita_suite.macro_new_folder_name.clear();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.krita_suite.macro_search_query)
                                .desired_width(110.0)
                                .hint_text("Filter…"),
                        );
                    });
                });

                // Inline Create Folder bar
                if self.krita_suite.macro_new_folder_open {
                    ui.horizontal(|ui| {
                        ui.label("New folder:");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.krita_suite.macro_new_folder_name)
                                .desired_width(150.0)
                                .hint_text("e.g. Glitch, Export…"),
                        );
                        let enter =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (crate::theme::small_button(ui, "Create").clicked() || enter)
                            && !self.krita_suite.macro_new_folder_name.trim().is_empty()
                        {
                            create_folder_name =
                                Some(self.krita_suite.macro_new_folder_name.trim().to_owned());
                            self.krita_suite.macro_new_folder_open = false;
                            self.krita_suite.macro_new_folder_name.clear();
                        }
                        if crate::theme::small_button(ui, "Cancel").clicked() {
                            self.krita_suite.macro_new_folder_open = false;
                            self.krita_suite.macro_new_folder_name.clear();
                        }
                    });
                }

                // Folder filter chips
                let total_count = self.saved_macros.len();
                let unfiled_count = self
                    .saved_macros
                    .iter()
                    .filter(|m| m.folder.is_none())
                    .count();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(
                            self.krita_suite.macro_folder_filter == MacroFolderFilter::All,
                            format!("All ({total_count})"),
                        )
                        .clicked()
                    {
                        self.krita_suite.macro_folder_filter = MacroFolderFilter::All;
                        self.krita_suite.macro_rename_folder_target = None;
                    }
                    if !folders.is_empty()
                        && ui
                            .selectable_label(
                                self.krita_suite.macro_folder_filter == MacroFolderFilter::Unfiled,
                                format!("Unfiled ({unfiled_count})"),
                            )
                            .clicked()
                        {
                            self.krita_suite.macro_folder_filter = MacroFolderFilter::Unfiled;
                            self.krita_suite.macro_rename_folder_target = None;
                        }
                    for folder in &folders {
                        let count = self
                            .saved_macros
                            .iter()
                            .filter(|m| {
                                m.folder
                                    .as_deref()
                                    .is_some_and(|f| f.eq_ignore_ascii_case(folder))
                            })
                            .count();
                        let selected = matches!(
                            &self.krita_suite.macro_folder_filter,
                            MacroFolderFilter::Folder(f) if f.eq_ignore_ascii_case(folder)
                        );
                        if ui
                            .selectable_label(selected, format!("📁 {folder} ({count})"))
                            .clicked()
                        {
                            self.krita_suite.macro_folder_filter =
                                MacroFolderFilter::Folder(folder.clone());
                            self.krita_suite.macro_rename_folder_target = None;
                        }
                    }
                });

                // Active folder management bar (Rename / Delete Folder)
                if let MacroFolderFilter::Folder(active_folder) =
                    self.krita_suite.macro_folder_filter.clone()
                {
                    ui.horizontal(|ui| {
                        let renaming = self
                            .krita_suite
                            .macro_rename_folder_target
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case(&active_folder));
                        if renaming {
                            let resp = ui.add(
                                egui::TextEdit::singleline(
                                    &mut self.krita_suite.macro_rename_folder_input,
                                )
                                .desired_width(140.0),
                            );
                            let enter =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if crate::theme::small_button(ui, "Apply").clicked() || enter {
                                commit_rename_folder = Some((
                                    active_folder.clone(),
                                    self.krita_suite.macro_rename_folder_input.clone(),
                                ));
                                self.krita_suite.macro_rename_folder_target = None;
                            }
                            if crate::theme::small_button(ui, "Cancel").clicked() {
                                self.krita_suite.macro_rename_folder_target = None;
                            }
                        } else {
                            ui.weak(format!("Folder '{active_folder}':"));
                            if crate::theme::small_button(ui, "Rename").clicked() {
                                self.krita_suite.macro_rename_folder_target =
                                    Some(active_folder.clone());
                                self.krita_suite.macro_rename_folder_input = active_folder.clone();
                            }
                            if crate::theme::small_button(ui, "Delete Folder")
                                .on_hover_text(
                                    "Deletes this folder and moves its macros safely to Unfiled",
                                )
                                .clicked()
                            {
                                delete_folder_name = Some(active_folder);
                            }
                        }
                    });
                }

                if let Some(err) = &self.krita_suite.macro_hotkey_error {
                    ui.colored_label(egui::Color32::from_rgb(255, 100, 100), err);
                }
                if self.krita_suite.macro_hotkey_capture.is_some() {
                    ui.colored_label(
                        accent,
                        "Press desired key combo… (Esc = cancel, Backspace = clear)",
                    );
                }

                let query = self.krita_suite.macro_search_query.trim().to_ascii_lowercase();
                let visible_indices: Vec<usize> = (0..self.saved_macros.len())
                    .filter(|&i| {
                        let m = &self.saved_macros[i];
                        let folder_ok = match &self.krita_suite.macro_folder_filter {
                            MacroFolderFilter::All => true,
                            MacroFolderFilter::Unfiled => m.folder.is_none(),
                            MacroFolderFilter::Folder(f) => m
                                .folder
                                .as_deref()
                                .is_some_and(|mf| mf.eq_ignore_ascii_case(f)),
                        };
                        if !folder_ok {
                            return false;
                        }
                        if query.is_empty() {
                            return true;
                        }
                        m.name.to_ascii_lowercase().contains(&query)
                            || m.folder
                                .as_deref()
                                .is_some_and(|f| f.to_ascii_lowercase().contains(&query))
                    })
                    .collect();

                egui::ScrollArea::vertical()
                    .id_salt("vpaint_saved_macros_scroll")
                    .max_height(185.0)
                    .show(ui, |ui| {
                        if visible_indices.is_empty() {
                            if self.saved_macros.is_empty() {
                                ui.weak("Save a macro above to organize it or assign a custom hotkey.");
                            } else {
                                ui.weak("No macros match this folder / filter.");
                            }
                        }
                        for i in visible_indices {
                            let name = self.saved_macros[i].name.clone();
                            let folder = self.saved_macros[i].folder.clone();
                            let step_count = self.saved_macros[i].steps.len();
                            let hk_label = self.saved_macros[i]
                                .hotkey
                                .as_ref()
                                .map(|h| h.format_label())
                                .unwrap_or_else(|| "Set Hotkey…".to_owned());
                            let capturing = self.krita_suite.macro_hotkey_capture == Some(i);
                            let is_selected = self.krita_suite.macro_editing_idx == Some(i);
                            ui.push_id(("vpaint_saved_macro_row", i), |ui| {
                                ui.horizontal(|ui| {
                                    if crate::theme::small_button(ui, "▶")
                                        .on_hover_text("Run macro")
                                        .clicked()
                                    {
                                        run_saved = Some(i);
                                    }
                                    let display_name = if self.krita_suite.macro_folder_filter
                                        == MacroFolderFilter::All
                                        && let Some(f) = folder.as_deref()
                                    {
                                        format!("{name} ({step_count}) [{f}]")
                                    } else {
                                        format!("{name} ({step_count})")
                                    };
                                    let name_text = if is_selected {
                                        egui::RichText::new(display_name).strong().color(accent)
                                    } else {
                                        egui::RichText::new(display_name)
                                    };
                                    if ui
                                        .selectable_label(is_selected, name_text)
                                        .on_hover_text(if is_selected {
                                            "Currently editing — click again to deselect"
                                        } else {
                                            "Click to load into editor"
                                        })
                                        .clicked()
                                    {
                                        toggle_select_saved = Some(i);
                                    }
                                    let btn_text = if capturing {
                                        egui::RichText::new("Press key…").strong().color(accent)
                                    } else {
                                        egui::RichText::new(hk_label).monospace()
                                    };
                                    if ui
                                        .small_button(btn_text)
                                        .on_hover_text("Click to assign or clear a custom hotkey")
                                        .clicked()
                                    {
                                        if capturing {
                                            self.krita_suite.macro_hotkey_capture = None;
                                        } else {
                                            self.krita_suite.macro_hotkey_capture = Some(i);
                                            self.krita_suite.macro_hotkey_error = None;
                                        }
                                    }
                                    if self.saved_macros[i].hotkey.is_some()
                                        && ui
                                            .small_button("⌫")
                                            .on_hover_text("Clear assigned hotkey")
                                            .clicked()
                                    {
                                        self.saved_macros[i].hotkey = None;
                                        if self.krita_suite.macro_hotkey_capture == Some(i) {
                                            self.krita_suite.macro_hotkey_capture = None;
                                        }
                                        self.krita_suite.macro_hotkey_error = None;
                                        self.settings_dirty = true;
                                    }
                                    if crate::theme::small_button(ui, "⧉")
                                        .on_hover_text("Duplicate macro")
                                        .clicked()
                                    {
                                        duplicate_saved = Some(i);
                                    }
                                    ui.menu_button("📁", |ui| {
                                        ui.weak("Move to folder:");
                                        if ui
                                            .selectable_label(folder.is_none(), "Unfiled")
                                            .clicked()
                                        {
                                            move_saved_folder = Some((i, None));
                                            ui.close_menu();
                                        }
                                        for f in &folders {
                                            let in_folder = folder
                                                .as_deref()
                                                .is_some_and(|cur| cur.eq_ignore_ascii_case(f));
                                            if ui
                                                .selectable_label(in_folder, format!("📁 {f}"))
                                                .clicked()
                                            {
                                                move_saved_folder = Some((i, Some(f.clone())));
                                                ui.close_menu();
                                            }
                                        }
                                    })
                                    .response
                                    .on_hover_text("Move macro to folder");
                                    if crate::theme::small_button(ui, "✕")
                                        .on_hover_text("Delete saved macro")
                                        .clicked()
                                    {
                                        delete_saved = Some(i);
                                    }
                                });
                            });
                        }
                    });

                ui.separator();
                egui::CollapsingHeader::new("Glitch Chains (Presets)")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.weak("Run in one click, edit in draft, or save to library.");
                        egui::ScrollArea::vertical()
                            .id_salt("vpaint_glitch_chain_presets_scroll")
                            .max_height(150.0)
                            .show(ui, |ui| {
                                for (idx, preset) in
                                    vpaint_core::builtin_glitch_macros().into_iter().enumerate()
                                {
                                    ui.push_id(("vpaint_glitch_preset", idx), |ui| {
                                        ui.horizontal(|ui| {
                                            if crate::theme::small_button(ui, "▶")
                                                .on_hover_text("Run glitch chain on active layer")
                                                .clicked()
                                            {
                                                run_glitch_preset = Some(preset.clone());
                                            }
                                            if crate::theme::small_button(ui, "✎")
                                                .on_hover_text("Load steps into a new draft")
                                                .clicked()
                                            {
                                                load_glitch_preset = Some(preset.clone());
                                            }
                                            if crate::theme::small_button(ui, "+")
                                                .on_hover_text("Save to 'Glitch Chains' folder in library")
                                                .clicked()
                                            {
                                                save_glitch_preset = Some(preset.clone());
                                            }
                                            ui.label(format!(
                                                "{} ({})",
                                                preset.name,
                                                preset.steps.len()
                                            ));
                                        });
                                    });
                                }
                            });
                    });

                if let Some((is_warn, msg)) = &self.krita_suite.macro_feedback {
                    ui.separator();
                    let color = if *is_warn {
                        egui::Color32::from_rgb(245, 196, 86)
                    } else {
                        egui::Color32::from_rgb(120, 220, 150)
                    };
                    ui.colored_label(color, msg);
                }
            });

        if start_new_draft {
            self.start_new_macro_draft();
            ctx.request_repaint();
        }
        if add_current_history {
            self.add_current_history_to_macro();
            ctx.request_repaint();
        }
        if deselect_editing {
            self.krita_suite.macro_editing_idx = None;
            self.krita_suite.macro_draft_name =
                self.next_unique_macro_name(&self.krita_suite.macro_draft_name);
            self.krita_suite.macro_feedback = Some((
                false,
                "Detached from saved macro — working on an unsaved draft.".to_owned(),
            ));
            ctx.request_repaint();
        }
        if let Some(folder_name) = create_folder_name
            && let Some(created) = self.ensure_macro_folder(&folder_name)
        {
            self.krita_suite.macro_folder_filter = MacroFolderFilter::Folder(created.clone());
            let msg = format!("Created folder '{created}'");
            self.status = msg.clone();
            self.krita_suite.macro_feedback = Some((false, msg));
            ctx.request_repaint();
        }
        if let Some((old, new_name)) = commit_rename_folder {
            self.rename_macro_folder(&old, &new_name);
            ctx.request_repaint();
        }
        if let Some(folder_name) = delete_folder_name {
            self.delete_macro_folder(&folder_name);
            ctx.request_repaint();
        }
        if let Some((idx, target_folder)) = move_saved_folder
            && idx < self.saved_macros.len()
        {
            let resolved = target_folder
                .as_deref()
                .and_then(|f| self.ensure_macro_folder(f));
            self.saved_macros[idx].folder = resolved.clone();
            if self.krita_suite.macro_editing_idx == Some(idx) {
                self.krita_suite.macro_draft_folder = resolved.clone();
            }
            self.settings_dirty = true;
            let dest = resolved.as_deref().unwrap_or("Unfiled");
            let msg = format!("Moved '{}' to {dest}", self.saved_macros[idx].name);
            self.status = msg.clone();
            self.krita_suite.macro_feedback = Some((false, msg));
            ctx.request_repaint();
        }
        if let Some(preset) = run_glitch_preset {
            self.execute_macro_steps(&preset.name, &preset.steps);
            ctx.request_repaint();
        }
        if let Some(preset) = load_glitch_preset {
            self.krita_suite.macro_editing_idx = None;
            self.krita_suite.macro_draft_name = preset.name;
            self.krita_suite.macro_draft_folder = preset.folder.clone();
            if let Some(f) = preset.folder.as_deref() {
                self.ensure_macro_folder(f);
            }
            self.krita_suite.macro_steps = preset.steps;
            self.krita_suite.macro_feedback = Some((
                false,
                "Loaded preset into a new draft — edit and save or click + New.".to_owned(),
            ));
            ctx.request_repaint();
        }
        if let Some(mut preset) = save_glitch_preset {
            let name = preset.name.clone();
            let folder = preset
                .folder
                .as_deref()
                .and_then(|f| self.ensure_macro_folder(f));
            preset.folder = folder;
            if let Some(existing) = self.saved_macros.iter_mut().find(|m| m.name == name) {
                existing.steps = preset.steps;
                if existing.folder.is_none() {
                    existing.folder = preset.folder;
                }
            } else {
                self.saved_macros.push(preset);
            }
            self.settings_dirty = true;
            let msg = format!("Saved glitch chain '{name}' to library");
            self.status = msg.clone();
            self.krita_suite.macro_feedback = Some((false, msg));
            ctx.request_repaint();
        }
        if (save_to_library || save_as_copy) && !self.krita_suite.macro_steps.is_empty() {
            let draft_folder = self
                .krita_suite
                .macro_draft_folder
                .clone()
                .and_then(|f| self.ensure_macro_folder(&f));
            if save_to_library
                && let Some(ed_idx) = self.krita_suite.macro_editing_idx
                && ed_idx < self.saved_macros.len()
            {
                let name = if self.krita_suite.macro_draft_name.trim().is_empty() {
                    self.saved_macros[ed_idx].name.clone()
                } else {
                    self.krita_suite.macro_draft_name.trim().to_owned()
                };
                self.saved_macros[ed_idx].name = name.clone();
                self.saved_macros[ed_idx].folder = draft_folder;
                self.saved_macros[ed_idx].steps = self.krita_suite.macro_steps.clone();
                self.settings_dirty = true;
                let msg = format!("Updated macro '{name}'");
                self.status = msg.clone();
                self.krita_suite.macro_feedback = Some((false, msg));
            } else {
                let raw_name = self.krita_suite.macro_draft_name.trim();
                let name = if save_as_copy {
                    let base = if raw_name.is_empty() {
                        "Macro Copy".to_owned()
                    } else {
                        format!("{raw_name} Copy")
                    };
                    self.next_unique_macro_name(&base)
                } else if raw_name.is_empty() {
                    self.next_unique_macro_name("Macro")
                } else {
                    self.next_unique_macro_name(raw_name)
                };
                self.saved_macros.push(vpaint_core::ActionMacro {
                    name: name.clone(),
                    folder: draft_folder,
                    hotkey: None,
                    steps: self.krita_suite.macro_steps.clone(),
                });
                let new_idx = self.saved_macros.len() - 1;
                self.krita_suite.macro_editing_idx = Some(new_idx);
                self.krita_suite.macro_draft_name = name.clone();
                self.settings_dirty = true;
                let msg = format!("Saved new macro '{name}' to library");
                self.status = msg.clone();
                self.krita_suite.macro_feedback = Some((false, msg));
            }
            ctx.request_repaint();
        }
        if run_draft && !self.krita_suite.macro_steps.is_empty() {
            let name = self.krita_suite.macro_draft_name.clone();
            let steps = self.krita_suite.macro_steps.clone();
            self.execute_macro_steps(&name, &steps);
            ctx.request_repaint();
        }
        if let Some(i) = run_saved
            && i < self.saved_macros.len()
        {
            let name = self.saved_macros[i].name.clone();
            let steps = self.saved_macros[i].steps.clone();
            self.execute_macro_steps(&name, &steps);
            ctx.request_repaint();
        }
        if let Some(i) = toggle_select_saved
            && i < self.saved_macros.len()
        {
            if self.krita_suite.macro_editing_idx == Some(i) {
                self.start_new_macro_draft();
            } else {
                self.krita_suite.macro_editing_idx = Some(i);
                self.krita_suite.macro_draft_name = self.saved_macros[i].name.clone();
                self.krita_suite.macro_draft_folder = self.saved_macros[i].folder.clone();
                self.krita_suite.macro_steps = self.saved_macros[i].steps.clone();
                self.krita_suite.macro_feedback = Some((
                    false,
                    format!("Editing '{}' — click + New or click again to deselect.", self.saved_macros[i].name),
                ));
            }
            ctx.request_repaint();
        }
        if let Some(i) = duplicate_saved {
            self.duplicate_saved_macro(i);
            ctx.request_repaint();
        }
        if let Some(i) = delete_saved {
            self.delete_saved_macro(i);
            ctx.request_repaint();
        }
        if open_save {
            self.open_dialog(FileDialog::SaveMacro);
        }
        if open_load {
            self.open_dialog(FileDialog::LoadMacro);
        }
        if !open {
            self.krita_suite.show_macro_recorder = false;
            self.krita_suite.macro_hotkey_capture = None;
        }
    }
}

/// Convert an `egui::Key` to a canonical, human-readable string for `MacroHotkey`.
pub(crate) fn egui_key_to_macro_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key;
    Some(match key {
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::Home => "Home",
        Key::End => "End",
        Key::Insert => "Insert",
        Key::PageUp => "PgUp",
        Key::PageDown => "PgDn",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Semicolon => ";",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Minus => "-",
        Key::Plus | Key::Equals => "+",
        Key::Tab => "Tab",
        Key::Space => "Space",
        Key::Enter => "Enter",
        Key::Escape => "Escape",
        Key::Delete => "Delete",
        Key::Backspace => "Backspace",
        _ => return None,
    })
}

fn capture_pressed_macro_hotkey(ctx: &egui::Context) -> Option<vpaint_core::MacroHotkey> {
    ctx.input(|i| {
        let ctrl = i.modifiers.ctrl || i.modifiers.command;
        let alt = i.modifiers.alt;
        let shift = i.modifiers.shift;
        for ev in &i.events {
            match ev {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    ..
                } => {
                    if let Some(name) = egui_key_to_macro_name(*key) {
                        return Some(vpaint_core::MacroHotkey::new(ctrl, alt, shift, name));
                    }
                }
                // egui-winit translates Ctrl+C / Ctrl+X / Ctrl+V into clipboard events;
                // capture them too so conflict protection rejects them with a clear error.
                egui::Event::Copy => {
                    return Some(vpaint_core::MacroHotkey::new(true, alt, shift, "C"));
                }
                egui::Event::Cut => {
                    return Some(vpaint_core::MacroHotkey::new(true, alt, shift, "X"));
                }
                egui::Event::Paste(_) => {
                    return Some(vpaint_core::MacroHotkey::new(true, alt, shift, "V"));
                }
                _ => {}
            }
        }
        None
    })
}

fn normalize_builtin_combo(combo: &str) -> Option<vpaint_core::MacroHotkey> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut key: Option<String> = None;
    for raw in combo.split('+') {
        let part = raw.trim();
        if part.is_empty() {
            // Handles "Ctrl++" where the trailing '+' splits into empty pieces.
            key = Some("+".to_owned());
            continue;
        }
        match part {
            "Ctrl" => ctrl = true,
            "Alt" => alt = true,
            "Shift" => shift = true,
            other => key = Some(other.to_owned()),
        }
    }
    Some(vpaint_core::MacroHotkey::new(ctrl, alt, shift, key?))
}

/// Returns `Some(conflict_description)` if `candidate` is already occupied by any
/// built-in shortcut, tool key, timeline key, or reserved key.
pub(crate) fn check_builtin_macro_hotkey_conflict(
    candidate: &vpaint_core::MacroHotkey,
) -> Option<String> {
    let key = candidate.key.as_str();

    // Always-reserved keys regardless of modifiers (Escape cancels dialogs/tools, F4 opens Layer Properties).
    if key == "Escape" {
        return Some("Reserved key (Escape)".to_owned());
    }
    if key == "F4" {
        return Some("Layer Properties (F4)".to_owned());
    }

    // Reserved bare keys & timeline navigation keys.
    if !candidate.ctrl && !candidate.alt && !candidate.shift {
        match key {
            "Enter" | "Space" | "Tab" => {
                return Some(format!("Reserved key ({key})"));
            }
            "," => return Some("Timeline: Previous Frame (,)".to_owned()),
            "." => return Some("Timeline: Next Frame (.)".to_owned()),
            "Up" | "Down" | "Left" | "Right" => {
                return Some(format!("Canvas nudge ({key})"));
            }
            _ => {}
        }
    }

    // Shift+Arrow nudges & Shift+Space (Timeline Play/Pause).
    if !candidate.ctrl && !candidate.alt && candidate.shift {
        match key {
            "Space" => return Some("Timeline: Play / Pause (Shift+Space)".to_owned()),
            "Up" | "Down" | "Left" | "Right" => {
                return Some(format!("Canvas nudge (Shift+{key})"));
            }
            _ => {}
        }
    }

    // Bare or Shift+ shortcuts handled without checking `!shift` in `handle_shortcuts`.
    if !candidate.ctrl && !candidate.alt {
        match key {
            "X" => return Some("Swap primary/secondary color (X)".to_owned()),
            "[" => return Some("Brush smaller ([)".to_owned()),
            "]" => return Some("Brush bigger (])".to_owned()),
            "Backspace" => return Some("Fill selection with primary color (Backspace)".to_owned()),
            "F5" => return Some("Toggle toolbar (F5)".to_owned()),
            "F6" => return Some("Toggle history panel (F6)".to_owned()),
            "F7" => return Some("Toggle layers panel (F7)".to_owned()),
            "F8" => return Some("Toggle colors panel (F8)".to_owned()),
            "F9" => return Some("Toggle settings panel (F9)".to_owned()),
            _ => {}
        }
    }

    // Alt-only shortcuts: Smart Select (Alt+S), Timeline Add/Duplicate Frame (Alt+N / Alt+D).
    if !candidate.ctrl && candidate.alt && !candidate.shift {
        match key {
            "S" => return Some("Tool: Smart Select (Alt+S)".to_owned()),
            "N" => return Some("Timeline: Add Frame (Alt+N)".to_owned()),
            "D" => return Some("Timeline: Duplicate Frame (Alt+D)".to_owned()),
            _ => {}
        }
    }

    // Alt+<any>+X opens Settings (`alt && key(Key::X)` in `handle_shortcuts`).
    if candidate.alt && key == "X" {
        return Some("Settings (Alt+X)".to_owned());
    }

    // Ctrl shortcuts matched regardless of Shift/Alt in `handle_shortcuts`.
    if candidate.ctrl {
        match key {
            "0" => return Some("Zoom 100% (Ctrl+0)".to_owned()),
            "+" => return Some("Zoom in (Ctrl++)".to_owned()),
            "-" => return Some("Zoom out (Ctrl+-)".to_owned()),
            "," => return Some("Toggle active layer visibility (Ctrl+,)".to_owned()),
            "F" if !candidate.shift => return Some("Repeat last effect (Ctrl+F)".to_owned()),
            "Y" => return Some("Redo (Ctrl+Y)".to_owned()),
            _ => {}
        }
    }

    // Check Ctrl+1..9 tab switching.
    if candidate.ctrl
        && !candidate.alt
        && !candidate.shift
        && matches!(key, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
    {
        return Some(format!("Switch to Tab {key}"));
    }

    // Check Ctrl+Shift+Z (Redo alias).
    if candidate.ctrl && !candidate.alt && candidate.shift && key == "Z" {
        return Some("Redo (Ctrl+Shift+Z)".to_owned());
    }

    // Check all PAINTNET_MENU_SHORTCUTS (including '/' alternatives).
    for &(combos, action) in crate::app::PAINTNET_MENU_SHORTCUTS {
        for part in combos.split('/') {
            if let Some(parsed) = normalize_builtin_combo(part.trim())
                && &parsed == candidate
            {
                return Some(action.to_owned());
            }
        }
    }

    // Check all Tool shortcuts (bare and Shift+ group cycling).
    if !candidate.ctrl && !candidate.alt {
        for tool in vpaint_core::Tool::ALL {
            if let Some(ch) = tool.shortcut() {
                let upper = ch.to_ascii_uppercase().to_string();
                if key == upper {
                    return Some(format!("Tool: {}", tool.label()));
                }
            }
        }
    }

    None
}

/// Returns `Some(conflict_description)` if `candidate` is already occupied by a
/// built-in shortcut, tool key, reserved key, or another saved macro.
pub(crate) fn check_macro_hotkey_conflict(
    candidate: &vpaint_core::MacroHotkey,
    target_idx: usize,
    saved_macros: &[vpaint_core::ActionMacro],
) -> Option<String> {
    if let Some(builtin) = check_builtin_macro_hotkey_conflict(candidate) {
        return Some(builtin);
    }
    // Check other saved macros.
    for (i, m) in saved_macros.iter().enumerate() {
        if i != target_idx && m.hotkey.as_ref() == Some(candidate) {
            return Some(format!("Macro \"{}\"", m.name));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::Document;

    #[test]
    fn reference_display_size_fills_viewport_without_512_cap() {
        let size = compute_reference_display_size(2000.0, 1000.0, egui::vec2(1600.0, 1000.0), 1.0);
        assert!((size.x - 1600.0).abs() < 1e-3);
        assert!((size.y - 800.0).abs() < 1e-3);

        let zoomed = compute_reference_display_size(2000.0, 1000.0, egui::vec2(1600.0, 1000.0), 2.0);
        assert!((zoomed.x - 3200.0).abs() < 1e-3);
        assert!((zoomed.y - 1600.0).abs() < 1e-3);
    }

    #[test]
    fn layer_styles_and_color_studio_live_preview_restore_and_undo_cleanly() {
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut().surface.fill(Rgba8::opaque(220, 60, 40));
        let original = doc.active_layer().surface.clone();
        let mut app = EditorApp::test_new(doc);

        app.krita_suite.show_layer_styles = true;
        app.krita_suite.layer_styles_live_preview = true;
        app.krita_suite.layer_style_cfg.color_overlay.enabled = true;
        app.krita_suite.layer_style_cfg.color_overlay.opacity = 0.8;
        app.krita_suite.layer_style_cfg.color_overlay.color = Rgba8::opaque(40, 120, 240);
        let _ = app.update_layer_styles_preview(true);
        assert_ne!(app.doc.active_layer().surface, original);
        app.discard_layer_styles_preview();
        assert_eq!(app.doc.active_layer().surface, original);

        app.krita_suite.show_layer_styles = false;
        app.krita_suite.show_color_studio = true;
        app.krita_suite.color_studio_mode = ColorStudioMode::LinearHdr;
        app.krita_suite.hdr_exposure_ev = 1.5;
        let _ = app.update_color_studio_preview(true);
        assert_ne!(app.doc.active_layer().surface, original);
        app.discard_color_studio_preview();
        assert_eq!(app.doc.active_layer().surface, original);
    }

    #[test]
    fn add_reference_surface_collapses_controls_and_assigns_unique_ids() {
        let mut app = EditorApp::test_new(Document::new(8, 8));
        assert!(app.krita_suite.ref_show_controls);
        app.add_reference_surface("First", Surface::new(4, 4, Rgba8::RED));
        assert!(!app.krita_suite.ref_show_controls);
        app.add_reference_surface("Second", Surface::new(4, 4, Rgba8::BLUE));
        assert_ne!(
            app.krita_suite.references[0].id,
            app.krita_suite.references[1].id
        );
    }

    #[test]
    fn macro_hotkey_conflict_detection_and_live_recording_replay() {
        use vpaint_core::{ActionMacro, EffectSpec, MacroHotkey, MacroStep, SymmetryMode};

        let saved = vec![
            ActionMacro {
                name: "First".into(),
                folder: None,
                hotkey: Some(MacroHotkey::new(false, true, false, "1")),
                steps: vec![MacroStep::FlipHorizontal],
            },
            ActionMacro {
                name: "Second".into(),
                folder: None,
                hotkey: None,
                steps: vec![MacroStep::FlipVertical],
            },
        ];
        // Built-in menu, tool, tab, and reserved shortcuts must be rejected.
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(true, false, false, "S"), 1, &saved).is_some());
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(false, false, false, "B"), 1, &saved).is_some());
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(true, false, false, "1"), 1, &saved).is_some());
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(false, false, false, "F5"), 1, &saved).is_some());
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(false, false, false, "Escape"), 1, &saved).is_some());
        // Conflict with another macro must be rejected; same index is allowed.
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(false, true, false, "1"), 1, &saved).is_some());
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(false, true, false, "1"), 0, &saved).is_none());
        // Free hotkeys (e.g. Alt+2, F2, Ctrl+Alt+K) are allowed.
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(false, true, false, "2"), 1, &saved).is_none());
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(false, false, false, "F2"), 1, &saved).is_none());
        assert!(check_macro_hotkey_conflict(&MacroHotkey::new(true, true, false, "K"), 1, &saved).is_none());

        // Live recording captures effects with settings, view toggles, and universal pixel edits.
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut().surface.fill(Rgba8::opaque(40, 80, 120));
        let mut app = EditorApp::test_new(doc);
        app.krita_suite.macro_recording = true;
        app.refresh_macro_record_snapshot();

        app.apply_effect_to_active_layer(EffectSpec::Invert);
        app.symmetry_mode = SymmetryMode::Horizontal;
        app.poll_macro_recording_diff();
        // Direct arbitrary pixel mutation (simulating shape/text/plugin) -> PaintPatch
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(3, 4), Rgba8::opaque(1, 2, 3));
        app.poll_macro_recording_diff();
        app.krita_suite.macro_recording = false;

        assert!(app
            .krita_suite
            .macro_steps
            .iter()
            .any(|s| matches!(s, MacroStep::ApplyEffect(EffectSpec::Invert))));
        assert!(app.krita_suite.macro_steps.iter().any(|s| matches!(
            s,
            MacroStep::ViewAction(vpaint_core::MacroViewAction::SetSymmetry(
                SymmetryMode::Horizontal
            ))
        )));
        assert!(app
            .krita_suite
            .macro_steps
            .iter()
            .any(|s| matches!(s, MacroStep::PaintPatch { .. })));

        // Replay onto a fresh document reproduces all recorded changes.
        let recorded = app.krita_suite.macro_steps.clone();
        let mut doc2 = Document::new(8, 8);
        doc2.active_layer_mut().surface.fill(Rgba8::opaque(40, 80, 120));
        let mut app2 = EditorApp::test_new(doc2);
        app2.execute_macro_steps("Test", &recorded);
        assert_eq!(app2.symmetry_mode, SymmetryMode::Horizontal);
        assert_eq!(
            app2.doc.active_layer().surface.get(Point::new(3, 4)),
            Some(Rgba8::opaque(1, 2, 3))
        );
        assert_eq!(
            app2.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(215, 175, 135))
        );
    }

    #[test]
    fn macro_causal_chains_atomic_undo_recording_undo_guards_and_conflicts() {
        use vpaint_core::{EffectSpec, MacroHotkey, MacroStep};

        // 1. Atomic Undo: multi-step macro creates exactly 1 Undo step and reverts cleanly.
        let mut doc = Document::new(6, 6);
        doc.active_layer_mut().surface.fill(Rgba8::opaque(20, 40, 60));
        let orig = doc.active_layer().surface.clone();
        let mut app = EditorApp::test_new(doc);
        let steps = vec![
            MacroStep::ApplyEffect(EffectSpec::Invert),
            MacroStep::FlipHorizontal,
            MacroStep::FloodFill {
                x: 0,
                y: 0,
                color: Rgba8::RED,
                tolerance: 0,
                contiguous: true,
            },
        ];
        app.execute_macro_steps("Chain", &steps);
        assert_eq!(
            app.history.undo_len(),
            1,
            "multi-step macro must produce a single atomic Undo entry"
        );
        assert_eq!(app.doc.active_layer().surface.get(Point::ZERO), Some(Rgba8::RED));
        app.undo();
        assert_eq!(app.doc.active_layer().surface, orig);

        // 2. Undo while recording pops the last recorded step instead of recording a PaintPatch.
        app.start_macro_recording();
        app.apply_effect_to_active_layer(EffectSpec::Invert);
        assert_eq!(app.krita_suite.macro_steps.len(), 1);
        app.undo();
        app.poll_macro_recording_diff();
        assert!(
            app.krita_suite.macro_steps.is_empty(),
            "Undo during recording must pop last step and not emit a PaintPatch"
        );
        app.stop_macro_recording();

        // 3. Playback blocked when modal dialog is open.
        app.show_settings_dialog = true;
        app.execute_macro_steps("Blocked", &steps);
        assert_eq!(app.doc.active_layer().surface, orig);
        app.show_settings_dialog = false;

        // 4. Hidden layer skips bitmap macro steps; Alpha Lock preserves transparent pixels.
        app.set_layer_visible_at(&[0], false);
        app.execute_macro_steps("Hidden", &steps);
        assert_eq!(app.doc.active_layer().surface, orig);
        app.set_layer_visible_at(&[0], true);

        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.doc.active_layer_mut().alpha_lock = true;
        app.execute_macro_steps(
            "AlphaLock",
            &[MacroStep::FloodFill {
                x: 0,
                y: 0,
                color: Rgba8::GREEN,
                tolerance: 0,
                contiguous: true,
            }],
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::ZERO),
            Some(Rgba8::TRANSPARENT)
        );

        // 5. Built-in Smart Select (Alt+S) and Timeline shortcuts conflict properly.
        let alt_s = MacroHotkey {
            ctrl: false,
            alt: true,
            shift: false,
            key: "S".to_owned(),
        };
        let shift_space = MacroHotkey {
            ctrl: false,
            alt: false,
            shift: true,
            key: "Space".to_owned(),
        };
        assert!(check_macro_hotkey_conflict(&alt_s, 0, &[]).is_some());
        assert!(check_macro_hotkey_conflict(&shift_space, 0, &[]).is_some());
    }

    #[test]
    fn glitch_chain_presets_execute_and_report_feedback() {
        let presets = vpaint_core::builtin_glitch_macros();
        assert!(!presets.is_empty());

        for preset in &presets {
            let mut app = EditorApp::test_new(vpaint_core::Document::new(32, 32));
            // Draw a high-contrast patterned image so every glitch chain has signal to distort.
            for y in 0..32i32 {
                for x in 0..32i32 {
                    let c = if (x + y) % 4 == 0 {
                        Rgba8::new(240, 40, 180, 255)
                    } else if x < 16 {
                        Rgba8::new(20, 200, 255, 255)
                    } else {
                        Rgba8::new(30, 30, 60, 255)
                    };
                    let _ = app
                        .doc
                        .active_layer_mut()
                        .surface
                        .set(Point::new(x, y), c);
                }
            }
            let before = app.doc.active_layer().surface.clone();
            app.gpu_dirty = false;
            app.execute_macro_steps(&preset.name, &preset.steps);
            assert_ne!(
                app.doc.active_layer().surface,
                before,
                "glitch preset '{}' must visibly mutate a patterned layer",
                preset.name
            );
            assert!(
                app.gpu_dirty,
                "glitch preset '{}' must set gpu_dirty so the canvas uploads & repaints",
                preset.name
            );
            assert!(
                matches!(app.krita_suite.macro_feedback, Some((false, _))),
                "glitch preset '{}' should record positive inline feedback",
                preset.name
            );
        }

        // On an empty transparent layer, VHS Tape Rot reports a warning instead of silent no-op.
        let mut blank = EditorApp::test_new(vpaint_core::Document::new(16, 16));
        blank.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        blank.execute_macro_steps(&presets[0].name, &presets[0].steps);
        assert!(
            matches!(blank.krita_suite.macro_feedback, Some((true, _))),
            "running a no-change glitch preset on an empty layer must surface inline warning feedback"
        );
    }

    #[test]
    fn macro_folders_new_draft_duplicate_rename_and_safe_delete() {
        use vpaint_core::{ActionMacro, MacroHotkey, MacroStep};

        let mut app = EditorApp::test_new(Document::new(8, 8));

        // 1. Create folder and verify deduplication & filter inheritance on + New.
        assert_eq!(app.ensure_macro_folder("  Glitch  ").as_deref(), Some("Glitch"));
        assert_eq!(app.ensure_macro_folder("glitch").as_deref(), Some("Glitch"));
        assert_eq!(app.all_macro_folders(), vec!["Glitch".to_owned()]);

        app.krita_suite.macro_folder_filter = MacroFolderFilter::Folder("Glitch".to_owned());
        app.saved_macros.push(ActionMacro {
            name: "Tape".to_owned(),
            folder: Some("Glitch".to_owned()),
            hotkey: Some(MacroHotkey::new(false, true, false, "1")),
            steps: vec![MacroStep::FlipHorizontal],
        });
        app.krita_suite.macro_editing_idx = Some(0);
        app.krita_suite.macro_draft_name = "Tape".to_owned();
        app.krita_suite.macro_steps = vec![MacroStep::FlipHorizontal];

        // + New deselects editing macro, clears steps, picks unique name & active folder.
        app.start_new_macro_draft();
        assert_eq!(app.krita_suite.macro_editing_idx, None);
        assert!(app.krita_suite.macro_steps.is_empty());
        assert_eq!(app.krita_suite.macro_draft_folder.as_deref(), Some("Glitch"));

        // 2. Duplicate clears hotkey, preserves folder, and shifts editing index safely.
        app.krita_suite.macro_editing_idx = Some(0);
        let copy_idx = app.duplicate_saved_macro(0).expect("duplicate must succeed");
        assert_eq!(copy_idx, 1);
        assert_eq!(app.saved_macros.len(), 2);
        assert_eq!(app.saved_macros[1].name, "Tape Copy");
        assert_eq!(app.saved_macros[1].folder.as_deref(), Some("Glitch"));
        assert_eq!(app.saved_macros[1].hotkey, None);
        assert_eq!(app.krita_suite.macro_editing_idx, Some(0));

        // 3. Rename folder updates all macros, draft folder, and active filter.
        assert!(app.rename_macro_folder("Glitch", "VHS"));
        assert_eq!(app.all_macro_folders(), vec!["VHS".to_owned()]);
        assert!(app.saved_macros.iter().all(|m| m.folder.as_deref() == Some("VHS")));
        assert_eq!(
            app.krita_suite.macro_folder_filter,
            MacroFolderFilter::Folder("VHS".to_owned())
        );

        // 4. Deleting a folder moves macros safely to Unfiled (never deletes macros).
        app.delete_macro_folder("VHS");
        assert!(app.all_macro_folders().is_empty());
        assert_eq!(app.saved_macros.len(), 2);
        assert!(app.saved_macros.iter().all(|m| m.folder.is_none()));
        assert_eq!(app.krita_suite.macro_folder_filter, MacroFolderFilter::All);

        // 5. Deleting macro 0 while editing macro 1 decrements editing_idx to 0.
        app.krita_suite.macro_editing_idx = Some(1);
        app.delete_saved_macro(0);
        assert_eq!(app.saved_macros.len(), 1);
        assert_eq!(app.krita_suite.macro_editing_idx, Some(0));
        app.delete_saved_macro(0);
        assert_eq!(app.krita_suite.macro_editing_idx, None);
    }

    #[test]
    fn macro_recording_audit_fixes_and_add_current_history() {
        use vpaint_core::{EffectSpec, MacroStep};

        let mut doc = Document::new(8, 8);
        doc.active_layer_mut().surface.fill(Rgba8::opaque(40, 80, 120));
        let mut app = EditorApp::test_new(doc);

        // 1. Session history captures actions even when macro_recording is OFF,
        //    and respects Undo/Redo for both Macros and Workchains.
        app.apply_effect_to_active_layer(EffectSpec::Invert);
        app.add_layer();
        app.apply_effect_to_active_layer(EffectSpec::Grayscale); // no-op on empty layer -> not recorded
        app.doc.set_active_index(0);
        app.apply_effect_to_active_layer(EffectSpec::Sepia);
        // Undo Sepia -> only Invert + AddLayer should remain in active history!
        app.undo();

        let macro_added = app.add_current_history_to_macro();
        assert_eq!(macro_added, 2);
        assert!(matches!(
            app.krita_suite.macro_steps[0],
            MacroStep::ApplyEffect(EffectSpec::Invert)
        ));
        assert!(matches!(
            app.krita_suite.macro_steps[1],
            MacroStep::LayerAction(vpaint_core::MacroLayerAction::AddLayer)
        ));

        let (wc_added, wc_skipped) = app.add_current_history_to_workchain();
        assert_eq!(wc_added, 1, "Workchain must import Invert from history");
        assert_eq!(wc_skipped, 1, "Workchain must skip non-effect AddLayer step");

        // 2. Undo while recording does NOT pop pre-recording draft steps; Redo restores popped recorded steps.
        app.start_macro_recording();
        let pre_len = app.krita_suite.macro_steps.len();
        app.apply_effect_to_active_layer(EffectSpec::Sepia);
        assert_eq!(app.krita_suite.macro_steps.len(), pre_len + 1);
        app.undo();
        assert_eq!(
            app.krita_suite.macro_steps.len(),
            pre_len,
            "Undo of recorded step must pop it"
        );
        // Undoing a pre-recording step must NOT pop pre-existing draft steps.
        app.undo();
        assert_eq!(
            app.krita_suite.macro_steps.len(),
            pre_len,
            "Undo of pre-recording step must not delete pre-existing draft steps"
        );
        // Redo restores the undone recorded step when advancing back to its depth.
        app.redo();
        app.redo();
        assert_eq!(
            app.krita_suite.macro_steps.len(),
            pre_len + 1,
            "Redo must restore the popped recorded step"
        );

        // 3. Dimension change during recording must refresh snapshot instead of freezing diff tracking.
        let steps_before_resize = app.krita_suite.macro_steps.len();
        app.doc.resize_canvas(12, 12, Point::ZERO);
        app.poll_macro_recording_diff();
        assert_eq!(
            app.krita_suite.macro_steps.len(),
            steps_before_resize,
            "Dimension change itself must not emit a bogus PaintPatch"
        );
        let _ = app
            .doc
            .active_layer_mut()
            .surface
            .set(Point::new(10, 10), Rgba8::RED);
        app.poll_macro_recording_diff();
        assert_eq!(
            app.krita_suite.macro_steps.len(),
            steps_before_resize + 1,
            "Edits after canvas dimension change must still be captured"
        );

        // 4. Cross-tab / cross-frame switch must NOT emit a bogus PaintPatch.
        let steps_before_switch = app.krita_suite.macro_steps.len();
        app.animation_index = 1;
        app.doc.active_layer_mut().surface.fill(Rgba8::GREEN);
        app.poll_macro_recording_diff();
        assert_eq!(
            app.krita_suite.macro_steps.len(),
            steps_before_switch,
            "Animation frame switch must refresh snapshot without emitting a PaintPatch"
        );

        // 5. cancel_canvas_transients clears leaked macro_active_stroke.
        app.krita_suite.macro_active_stroke =
            Some((vec![(0, 0)], Rgba8::RED, 4.0, 1.0, 1.0, false));
        app.cancel_canvas_transients();
        assert!(app.krita_suite.macro_active_stroke.is_none());
    }

    #[test]
    fn macro_hotkey_conflict_blocks_all_builtins_and_duplicates() {
        use vpaint_core::{ActionMacro, MacroHotkey, MacroStep};

        let existing = vec![ActionMacro {
            name: "Existing".to_owned(),
            folder: None,
            hotkey: Some(MacroHotkey::new(false, true, false, "2")),
            steps: vec![MacroStep::FlipHorizontal],
        }];

        // Must block timeline ',', '.', Shift+Space, Alt+N, Alt+D, Alt+S
        for hk in [
            MacroHotkey::new(false, false, false, ","),
            MacroHotkey::new(false, false, false, "."),
            MacroHotkey::new(false, false, true, "Space"),
            MacroHotkey::new(false, true, false, "N"),
            MacroHotkey::new(false, true, false, "D"),
            MacroHotkey::new(false, true, false, "S"),
            // Modifier-overlapping built-ins from handle_shortcuts
            MacroHotkey::new(false, false, true, "X"),
            MacroHotkey::new(false, false, true, "["),
            MacroHotkey::new(false, false, true, "]"),
            MacroHotkey::new(false, false, true, "F5"),
            MacroHotkey::new(true, false, false, "F4"),
            MacroHotkey::new(false, true, true, "X"),
            MacroHotkey::new(true, false, true, "0"),
            MacroHotkey::new(false, false, false, "Up"),
            MacroHotkey::new(false, false, true, "Down"),
            // Clipboard & menu shortcuts
            MacroHotkey::new(true, false, false, "C"),
            MacroHotkey::new(true, false, false, "V"),
            MacroHotkey::new(true, false, false, "X"),
            // Duplicate of another saved macro
            MacroHotkey::new(false, true, false, "2"),
        ] {
            assert!(
                check_macro_hotkey_conflict(&hk, 1, &existing).is_some(),
                "hotkey {} must be rejected as conflicting",
                hk.format_label()
            );
        }

        // Free hotkeys remain allowed
        for hk in [
            MacroHotkey::new(false, true, false, "3"),
            MacroHotkey::new(true, true, false, "K"),
            MacroHotkey::new(false, false, false, "F2"),
        ] {
            assert!(
                check_macro_hotkey_conflict(&hk, 1, &existing).is_none(),
                "free hotkey {} should be allowed",
                hk.format_label()
            );
        }
    }
}
