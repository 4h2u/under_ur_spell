//! Live-preview dialogs for the 8 generative, audio-DSP, retro-hardware,
//! and keyed-encryption glitch effects.

use eframe::egui;

use vpaint_core::EffectSpec;
use vpaint_core::generative_glitch_effects::*;

use crate::app::EditorApp;
use crate::effects::{EffectDialogClick, effect_dialog_buttons, effect_dialog_frame};

#[inline]
fn next_seed(seed: u32) -> u32 {
    seed.wrapping_mul(1_664_525)
        .wrapping_add(1_013_904_223)
        .max(1)
}

fn seed_row(ui: &mut egui::Ui, seed: &mut u32) {
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(seed).prefix("Seed "));
        if crate::theme::button(ui, "Randomize").clicked() {
            *seed = next_seed(*seed);
        }
    });
}

fn combo_row_u8(ui: &mut egui::Ui, label: &str, id: &str, value: &mut u8, items: &[&str]) {
    ui.horizontal(|ui| {
        ui.label(label);
        let cur = (*value as usize).min(items.len().saturating_sub(1));
        egui::ComboBox::from_id_salt(id)
            .selected_text(items[cur])
            .show_ui(ui, |ui| {
                for (idx, lbl) in items.iter().enumerate() {
                    ui.selectable_value(value, idx as u8, *lbl);
                }
            });
    });
}

// ============================================================================
// Parameter structs
// ============================================================================

#[derive(Clone, Copy, Debug)]
pub(crate) struct RuttEtraParams {
    pub(crate) line_spacing: u32,
    pub(crate) depth: f32,
    pub(crate) tilt_deg: f32,
    pub(crate) yaw_deg: f32,
    pub(crate) line_thickness: u32,
    pub(crate) style: u8,
    pub(crate) bg_fade: f32,
}

impl Default for RuttEtraParams {
    fn default() -> Self {
        Self {
            line_spacing: RUTT_ETRA_DEFAULT_SPACING,
            depth: RUTT_ETRA_DEFAULT_DEPTH,
            tilt_deg: RUTT_ETRA_DEFAULT_TILT,
            yaw_deg: RUTT_ETRA_DEFAULT_YAW,
            line_thickness: RUTT_ETRA_DEFAULT_THICKNESS,
            style: RUTT_ETRA_DEFAULT_STYLE,
            bg_fade: RUTT_ETRA_DEFAULT_BG_FADE,
        }
    }
}

impl RuttEtraParams {
    fn into_spec(self) -> EffectSpec {
        EffectSpec::RuttEtra {
            line_spacing: self.line_spacing,
            depth: self.depth,
            tilt_deg: self.tilt_deg,
            yaw_deg: self.yaw_deg,
            line_thickness: self.line_thickness,
            style: self.style,
            bg_fade: self.bg_fade,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SonificationParams {
    pub(crate) dsp_mode: u8,
    pub(crate) intensity: f32,
    pub(crate) delay_ms: u32,
    pub(crate) channel_mode: u8,
    pub(crate) mix: f32,
}

impl Default for SonificationParams {
    fn default() -> Self {
        Self {
            dsp_mode: SONIFICATION_DEFAULT_DSP_MODE,
            intensity: SONIFICATION_DEFAULT_INTENSITY,
            delay_ms: SONIFICATION_DEFAULT_DELAY_MS,
            channel_mode: SONIFICATION_DEFAULT_CHANNEL_MODE,
            mix: SONIFICATION_DEFAULT_MIX,
        }
    }
}

impl SonificationParams {
    fn is_noop(self) -> bool {
        self.intensity <= 0.001 || self.mix <= 0.001
    }

    fn into_spec(self) -> EffectSpec {
        EffectSpec::Sonification {
            dsp_mode: self.dsp_mode,
            intensity: self.intensity,
            delay_ms: self.delay_ms,
            channel_mode: self.channel_mode,
            mix: self.mix,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LowPolyParams {
    pub(crate) point_count: u32,
    pub(crate) edge_bias: f32,
    pub(crate) wireframe: f32,
    pub(crate) seed: u32,
}

impl Default for LowPolyParams {
    fn default() -> Self {
        Self {
            point_count: LOW_POLY_DEFAULT_POINTS,
            edge_bias: LOW_POLY_DEFAULT_EDGE_BIAS,
            wireframe: LOW_POLY_DEFAULT_WIREFRAME,
            seed: LOW_POLY_DEFAULT_SEED,
        }
    }
}

impl LowPolyParams {
    fn into_spec(self) -> EffectSpec {
        EffectSpec::LowPoly {
            point_count: self.point_count,
            edge_bias: self.edge_bias,
            wireframe: self.wireframe,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FlowFieldArtParams {
    pub(crate) agent_count: u32,
    pub(crate) steps: u32,
    pub(crate) line_width: f32,
    pub(crate) flow_mode: u8,
    pub(crate) backdrop: u8,
    pub(crate) seed: u32,
}

impl Default for FlowFieldArtParams {
    fn default() -> Self {
        Self {
            agent_count: FLOW_FIELD_DEFAULT_AGENTS,
            steps: FLOW_FIELD_DEFAULT_STEPS,
            line_width: FLOW_FIELD_DEFAULT_WIDTH,
            flow_mode: FLOW_FIELD_DEFAULT_MODE,
            backdrop: FLOW_FIELD_DEFAULT_BACKDROP,
            seed: FLOW_FIELD_DEFAULT_SEED,
        }
    }
}

impl FlowFieldArtParams {
    fn into_spec(self) -> EffectSpec {
        EffectSpec::FlowFieldArt {
            agent_count: self.agent_count,
            steps: self.steps,
            line_width: self.line_width,
            flow_mode: self.flow_mode,
            backdrop: self.backdrop,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PrimitiveShapesParams {
    pub(crate) shape_count: u32,
    pub(crate) shape_kind: u8,
    pub(crate) opacity: f32,
    pub(crate) seed: u32,
}

impl Default for PrimitiveShapesParams {
    fn default() -> Self {
        Self {
            shape_count: PRIMITIVE_DEFAULT_SHAPES,
            shape_kind: PRIMITIVE_DEFAULT_KIND,
            opacity: PRIMITIVE_DEFAULT_OPACITY,
            seed: PRIMITIVE_DEFAULT_SEED,
        }
    }
}

impl PrimitiveShapesParams {
    fn into_spec(self) -> EffectSpec {
        EffectSpec::PrimitiveShapes {
            shape_count: self.shape_count,
            shape_kind: self.shape_kind,
            opacity: self.opacity,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PixelEncryptParams {
    pub(crate) key: u32,
    pub(crate) block_size: u32,
    pub(crate) mode: u8,
    pub(crate) decrypt: bool,
}

impl Default for PixelEncryptParams {
    fn default() -> Self {
        Self {
            key: PIXEL_ENCRYPT_DEFAULT_KEY,
            block_size: PIXEL_ENCRYPT_DEFAULT_BLOCK,
            mode: PIXEL_ENCRYPT_DEFAULT_MODE,
            decrypt: PIXEL_ENCRYPT_DEFAULT_DECRYPT,
        }
    }
}

impl PixelEncryptParams {
    fn into_spec(self) -> EffectSpec {
        EffectSpec::PixelEncrypt {
            key: self.key,
            block_size: self.block_size,
            mode: self.mode,
            decrypt: self.decrypt,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct C64DitherParams {
    pub(crate) mode: u8,
    pub(crate) dither: u8,
    pub(crate) dither_strength: f32,
}

impl Default for C64DitherParams {
    fn default() -> Self {
        Self {
            mode: C64_DEFAULT_MODE,
            dither: C64_DEFAULT_DITHER,
            dither_strength: C64_DEFAULT_STRENGTH,
        }
    }
}

impl C64DitherParams {
    fn into_spec(self) -> EffectSpec {
        EffectSpec::C64Dither {
            mode: self.mode,
            dither: self.dither,
            dither_strength: self.dither_strength,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RawFormatBendParams {
    pub(crate) format_mode: u8,
    pub(crate) byte_offset: i32,
    pub(crate) stride_skew: i32,
    pub(crate) mix: f32,
}

impl Default for RawFormatBendParams {
    fn default() -> Self {
        Self {
            format_mode: RAW_FORMAT_DEFAULT_MODE,
            byte_offset: RAW_FORMAT_DEFAULT_OFFSET,
            stride_skew: RAW_FORMAT_DEFAULT_SKEW,
            mix: RAW_FORMAT_DEFAULT_MIX,
        }
    }
}

impl RawFormatBendParams {
    fn is_noop(self) -> bool {
        self.mix <= 0.001
    }

    fn into_spec(self) -> EffectSpec {
        EffectSpec::RawFormatBend {
            format_mode: self.format_mode,
            byte_offset: self.byte_offset,
            stride_skew: self.stride_skew,
            mix: self.mix,
        }
    }
}

// ============================================================================
// Dialog state bundle
// ============================================================================

#[derive(Clone, Debug, Default)]
pub(crate) struct GenerativeGlitchDialogs {
    pub(crate) show_rutt_etra: bool,
    pub(crate) rutt_etra: RuttEtraParams,
    pub(crate) show_sonification: bool,
    pub(crate) sonification: SonificationParams,
    pub(crate) show_low_poly: bool,
    pub(crate) low_poly: LowPolyParams,
    pub(crate) show_flow_field_art: bool,
    pub(crate) flow_field_art: FlowFieldArtParams,
    pub(crate) show_primitive_shapes: bool,
    pub(crate) primitive_shapes: PrimitiveShapesParams,
    pub(crate) show_pixel_encrypt: bool,
    pub(crate) pixel_encrypt: PixelEncryptParams,
    pub(crate) show_c64_dither: bool,
    pub(crate) c64_dither: C64DitherParams,
    pub(crate) show_raw_format_bend: bool,
    pub(crate) raw_format_bend: RawFormatBendParams,
}

impl GenerativeGlitchDialogs {
    pub(crate) fn any_open(&self) -> bool {
        self.show_rutt_etra
            || self.show_sonification
            || self.show_low_poly
            || self.show_flow_field_art
            || self.show_primitive_shapes
            || self.show_pixel_encrypt
            || self.show_c64_dither
            || self.show_raw_format_bend
    }

    pub(crate) fn close_all(&mut self) {
        self.show_rutt_etra = false;
        self.show_sonification = false;
        self.show_low_poly = false;
        self.show_flow_field_art = false;
        self.show_primitive_shapes = false;
        self.show_pixel_encrypt = false;
        self.show_c64_dither = false;
        self.show_raw_format_bend = false;
    }
}

// ============================================================================
// Open & render methods on EditorApp
// ============================================================================

impl EditorApp {
    pub(crate) fn open_rutt_etra_dialog(&mut self) {
        self.close_transient_dialogs();
        self.generative_glitch_dialogs.rutt_etra = RuttEtraParams::default();
        self.generative_glitch_dialogs.show_rutt_etra = true;
    }

    pub(crate) fn open_sonification_dialog(&mut self) {
        self.close_transient_dialogs();
        self.generative_glitch_dialogs.sonification = SonificationParams::default();
        self.generative_glitch_dialogs.show_sonification = true;
    }

    pub(crate) fn open_low_poly_dialog(&mut self) {
        self.close_transient_dialogs();
        self.generative_glitch_dialogs.low_poly = LowPolyParams::default();
        self.generative_glitch_dialogs.show_low_poly = true;
    }

    pub(crate) fn open_flow_field_art_dialog(&mut self) {
        self.close_transient_dialogs();
        self.generative_glitch_dialogs.flow_field_art = FlowFieldArtParams::default();
        self.generative_glitch_dialogs.show_flow_field_art = true;
    }

    pub(crate) fn open_primitive_shapes_dialog(&mut self) {
        self.close_transient_dialogs();
        self.generative_glitch_dialogs.primitive_shapes = PrimitiveShapesParams::default();
        self.generative_glitch_dialogs.show_primitive_shapes = true;
    }

    pub(crate) fn open_pixel_encrypt_dialog(&mut self) {
        self.close_transient_dialogs();
        self.generative_glitch_dialogs.pixel_encrypt = PixelEncryptParams::default();
        self.generative_glitch_dialogs.show_pixel_encrypt = true;
    }

    pub(crate) fn open_c64_dither_dialog(&mut self) {
        self.close_transient_dialogs();
        self.generative_glitch_dialogs.c64_dither = C64DitherParams::default();
        self.generative_glitch_dialogs.show_c64_dither = true;
    }

    pub(crate) fn open_raw_format_bend_dialog(&mut self) {
        self.close_transient_dialogs();
        self.generative_glitch_dialogs.raw_format_bend = RawFormatBendParams::default();
        self.generative_glitch_dialogs.show_raw_format_bend = true;
    }

    pub(crate) fn show_generative_glitch_dialogs(&mut self, ctx: &egui::Context) {
        self.show_rutt_etra_window(ctx);
        self.show_sonification_window(ctx);
        self.show_low_poly_window(ctx);
        self.show_flow_field_art_window(ctx);
        self.show_primitive_shapes_window(ctx);
        self.show_pixel_encrypt_window(ctx);
        self.show_c64_dither_window(ctx);
        self.show_raw_format_bend_window(ctx);
    }

    fn show_rutt_etra_window(&mut self, ctx: &egui::Context) {
        if !self.generative_glitch_dialogs.show_rutt_etra {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Rutt-Etra Scanlines",
            "vpaint_effect_rutt_etra",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.generative_glitch_dialogs.rutt_etra.into_spec());
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                combo_row_u8(
                    ui,
                    "Style",
                    "rutt_etra_style",
                    &mut self.generative_glitch_dialogs.rutt_etra.style,
                    &["Occluded CRT", "Wireframe Additive", "Neon Phosphor"],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.rutt_etra.line_spacing,
                        RUTT_ETRA_MIN_SPACING..=RUTT_ETRA_MAX_SPACING,
                    )
                    .text("Line spacing")
                    .suffix(" px"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.rutt_etra.depth,
                        RUTT_ETRA_MIN_DEPTH..=RUTT_ETRA_MAX_DEPTH,
                    )
                    .text("Depth"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.rutt_etra.tilt_deg,
                        RUTT_ETRA_MIN_TILT..=RUTT_ETRA_MAX_TILT,
                    )
                    .text("Tilt")
                    .suffix("°"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.rutt_etra.yaw_deg,
                        RUTT_ETRA_MIN_YAW..=RUTT_ETRA_MAX_YAW,
                    )
                    .text("Yaw")
                    .suffix("°"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.rutt_etra.line_thickness,
                        RUTT_ETRA_MIN_THICKNESS..=RUTT_ETRA_MAX_THICKNESS,
                    )
                    .text("Thickness")
                    .suffix(" px"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.rutt_etra.bg_fade,
                        0.0..=1.0,
                    )
                    .text("Backdrop fade"),
                );
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Classic CRT").clicked() {
                        self.generative_glitch_dialogs.rutt_etra = RuttEtraParams::default();
                    }
                    if crate::theme::button(ui, "Neon Synth").clicked() {
                        self.generative_glitch_dialogs.rutt_etra = RuttEtraParams {
                            line_spacing: 5,
                            depth: 64.0,
                            tilt_deg: 28.0,
                            yaw_deg: -10.0,
                            line_thickness: 1,
                            style: 2,
                            bg_fade: 0.12,
                        };
                    }
                    if crate::theme::button(ui, "Topo Map").clicked() {
                        self.generative_glitch_dialogs.rutt_etra = RuttEtraParams {
                            line_spacing: 4,
                            depth: 85.0,
                            tilt_deg: 42.0,
                            yaw_deg: 0.0,
                            line_thickness: 1,
                            style: 0,
                            bg_fade: 0.0,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.generative_glitch_dialogs.rutt_etra = RuttEtraParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply {
            let spec = self.generative_glitch_dialogs.rutt_etra.into_spec();
            self.generative_glitch_dialogs.show_rutt_etra = false;
            self.apply_effect_to_active_layer(spec);
        } else if close {
            self.generative_glitch_dialogs.show_rutt_etra = false;
        }
    }

    fn show_sonification_window(&mut self, ctx: &egui::Context) {
        if !self.generative_glitch_dialogs.show_sonification {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Sonification (Audio DSP)",
            "vpaint_effect_sonification",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(
                    ui,
                    self.generative_glitch_dialogs.sonification.into_spec(),
                );
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                combo_row_u8(
                    ui,
                    "DSP Mode",
                    "sonification_dsp_mode",
                    &mut self.generative_glitch_dialogs.sonification.dsp_mode,
                    &["Echo", "Phaser", "Reverb", "Filter (LP/HP)", "BitCrush + RingMod"],
                );
                combo_row_u8(
                    ui,
                    "Channels",
                    "sonification_channel_mode",
                    &mut self.generative_glitch_dialogs.sonification.channel_mode,
                    &["Planar RGB", "Interleaved RGB", "Luma Only"],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.sonification.intensity,
                        0.0..=1.0,
                    )
                    .text("Intensity"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.sonification.delay_ms,
                        SONIFICATION_MIN_DELAY_MS..=SONIFICATION_MAX_DELAY_MS,
                    )
                    .text("Delay / Freq")
                    .suffix(" ms"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.sonification.mix,
                        0.0..=1.0,
                    )
                    .text("Mix"),
                );
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Tape Echo").clicked() {
                        self.generative_glitch_dialogs.sonification = SonificationParams {
                            dsp_mode: 0,
                            intensity: 0.72,
                            delay_ms: 42,
                            channel_mode: 0,
                            mix: 0.9,
                        };
                    }
                    if crate::theme::button(ui, "Audacity Phaser").clicked() {
                        self.generative_glitch_dialogs.sonification = SonificationParams {
                            dsp_mode: 1,
                            intensity: 0.8,
                            delay_ms: 18,
                            channel_mode: 1,
                            mix: 0.9,
                        };
                    }
                    if crate::theme::button(ui, "Hall Reverb").clicked() {
                        self.generative_glitch_dialogs.sonification = SonificationParams {
                            dsp_mode: 2,
                            intensity: 0.75,
                            delay_ms: 55,
                            channel_mode: 0,
                            mix: 0.85,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.generative_glitch_dialogs.sonification = SonificationParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.generative_glitch_dialogs.sonification.is_noop() {
            let spec = self.generative_glitch_dialogs.sonification.into_spec();
            self.generative_glitch_dialogs.show_sonification = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.generative_glitch_dialogs.show_sonification = false;
        }
    }

    fn show_low_poly_window(&mut self, ctx: &egui::Context) {
        if !self.generative_glitch_dialogs.show_low_poly {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Delaunay Low-Poly",
            "vpaint_effect_low_poly",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.generative_glitch_dialogs.low_poly.into_spec());
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.low_poly.point_count,
                        LOW_POLY_MIN_POINTS..=LOW_POLY_MAX_POINTS,
                    )
                    .text("Points"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.low_poly.edge_bias,
                        0.0..=1.0,
                    )
                    .text("Edge bias"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.low_poly.wireframe,
                        0.0..=1.0,
                    )
                    .text("Wireframe"),
                );
                seed_row(ui, &mut self.generative_glitch_dialogs.low_poly.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Faceted").clicked() {
                        self.generative_glitch_dialogs.low_poly = LowPolyParams {
                            point_count: 280,
                            edge_bias: 0.78,
                            wireframe: 0.0,
                            seed: 42,
                        };
                    }
                    if crate::theme::button(ui, "Cyber Mesh").clicked() {
                        self.generative_glitch_dialogs.low_poly = LowPolyParams {
                            point_count: 420,
                            edge_bias: 0.85,
                            wireframe: 0.45,
                            seed: 99,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.generative_glitch_dialogs.low_poly = LowPolyParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply {
            let spec = self.generative_glitch_dialogs.low_poly.into_spec();
            self.generative_glitch_dialogs.show_low_poly = false;
            self.apply_effect_to_active_layer(spec);
        } else if close {
            self.generative_glitch_dialogs.show_low_poly = false;
        }
    }

    fn show_flow_field_art_window(&mut self, ctx: &egui::Context) {
        if !self.generative_glitch_dialogs.show_flow_field_art {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Flow-Field Line Art",
            "vpaint_effect_flow_field_art",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(
                    ui,
                    self.generative_glitch_dialogs.flow_field_art.into_spec(),
                );
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                combo_row_u8(
                    ui,
                    "Flow Mode",
                    "flow_field_mode",
                    &mut self.generative_glitch_dialogs.flow_field_art.flow_mode,
                    &["Edge Tangent", "Gradient Flow", "Curl + Edge Hybrid"],
                );
                combo_row_u8(
                    ui,
                    "Backdrop",
                    "flow_field_backdrop",
                    &mut self.generative_glitch_dialogs.flow_field_art.backdrop,
                    &["Dark", "Light", "Faded Original"],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.flow_field_art.agent_count,
                        FLOW_FIELD_MIN_AGENTS..=FLOW_FIELD_MAX_AGENTS,
                    )
                    .text("Agents"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.flow_field_art.steps,
                        FLOW_FIELD_MIN_STEPS..=FLOW_FIELD_MAX_STEPS,
                    )
                    .text("Steps"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.flow_field_art.line_width,
                        FLOW_FIELD_MIN_WIDTH..=FLOW_FIELD_MAX_WIDTH,
                    )
                    .text("Line width")
                    .suffix(" px"),
                );
                seed_row(ui, &mut self.generative_glitch_dialogs.flow_field_art.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Chromata").clicked() {
                        self.generative_glitch_dialogs.flow_field_art = FlowFieldArtParams {
                            agent_count: 1100,
                            steps: 70,
                            line_width: 1.1,
                            flow_mode: 0,
                            backdrop: 0,
                            seed: 7,
                        };
                    }
                    if crate::theme::button(ui, "Ink Sketch").clicked() {
                        self.generative_glitch_dialogs.flow_field_art = FlowFieldArtParams {
                            agent_count: 1400,
                            steps: 55,
                            line_width: 0.9,
                            flow_mode: 2,
                            backdrop: 1,
                            seed: 19,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.generative_glitch_dialogs.flow_field_art =
                            FlowFieldArtParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply {
            let spec = self.generative_glitch_dialogs.flow_field_art.into_spec();
            self.generative_glitch_dialogs.show_flow_field_art = false;
            self.apply_effect_to_active_layer(spec);
        } else if close {
            self.generative_glitch_dialogs.show_flow_field_art = false;
        }
    }

    fn show_primitive_shapes_window(&mut self, ctx: &egui::Context) {
        if !self.generative_glitch_dialogs.show_primitive_shapes {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Primitive Shape Reconstruct",
            "vpaint_effect_primitive_shapes",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(
                    ui,
                    self.generative_glitch_dialogs.primitive_shapes.into_spec(),
                );
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                combo_row_u8(
                    ui,
                    "Shapes",
                    "primitive_shape_kind",
                    &mut self.generative_glitch_dialogs.primitive_shapes.shape_kind,
                    &["Triangles", "Ellipses", "Rectangles", "Mixed"],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.primitive_shapes.shape_count,
                        PRIMITIVE_MIN_SHAPES..=PRIMITIVE_MAX_SHAPES,
                    )
                    .text("Shape count"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.primitive_shapes.opacity,
                        PRIMITIVE_MIN_OPACITY..=PRIMITIVE_MAX_OPACITY,
                    )
                    .text("Opacity"),
                );
                seed_row(ui, &mut self.generative_glitch_dialogs.primitive_shapes.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Abstract").clicked() {
                        self.generative_glitch_dialogs.primitive_shapes = PrimitiveShapesParams {
                            shape_count: 60,
                            shape_kind: 0,
                            opacity: 0.72,
                            seed: 1,
                        };
                    }
                    if crate::theme::button(ui, "Painterly").clicked() {
                        self.generative_glitch_dialogs.primitive_shapes = PrimitiveShapesParams {
                            shape_count: 200,
                            shape_kind: 1,
                            opacity: 0.58,
                            seed: 12,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.generative_glitch_dialogs.primitive_shapes =
                            PrimitiveShapesParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply {
            let spec = self.generative_glitch_dialogs.primitive_shapes.into_spec();
            self.generative_glitch_dialogs.show_primitive_shapes = false;
            self.apply_effect_to_active_layer(spec);
        } else if close {
            self.generative_glitch_dialogs.show_primitive_shapes = false;
        }
    }

    fn show_pixel_encrypt_window(&mut self, ctx: &egui::Context) {
        if !self.generative_glitch_dialogs.show_pixel_encrypt {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Keyed Pixel Encrypt",
            "vpaint_effect_pixel_encrypt",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(
                    ui,
                    self.generative_glitch_dialogs.pixel_encrypt.into_spec(),
                );
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                combo_row_u8(
                    ui,
                    "Mode",
                    "pixel_encrypt_mode",
                    &mut self.generative_glitch_dialogs.pixel_encrypt.mode,
                    &["Block Permutation", "Row + Column Scramble", "Pixel + XOR Stream"],
                );
                ui.horizontal(|ui| {
                    ui.label("Key:");
                    ui.add(
                        egui::DragValue::new(&mut self.generative_glitch_dialogs.pixel_encrypt.key)
                            .range(0..=PIXEL_ENCRYPT_MAX_KEY),
                    );
                    if crate::theme::button(ui, "Random Key").clicked() {
                        self.generative_glitch_dialogs.pixel_encrypt.key =
                            next_seed(self.generative_glitch_dialogs.pixel_encrypt.key)
                                % (PIXEL_ENCRYPT_MAX_KEY + 1);
                    }
                });
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.pixel_encrypt.block_size,
                        PIXEL_ENCRYPT_MIN_BLOCK..=PIXEL_ENCRYPT_MAX_BLOCK,
                    )
                    .text("Block size")
                    .suffix(" px"),
                );
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.generative_glitch_dialogs.pixel_encrypt.decrypt,
                        false,
                        "Encrypt",
                    );
                    ui.radio_value(
                        &mut self.generative_glitch_dialogs.pixel_encrypt.decrypt,
                        true,
                        "Decrypt",
                    );
                });
                ui.weak("100% lossless & bit-exact reversible with the same Key, Mode, and Block size.");
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.generative_glitch_dialogs.pixel_encrypt =
                            PixelEncryptParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply {
            let spec = self.generative_glitch_dialogs.pixel_encrypt.into_spec();
            self.generative_glitch_dialogs.show_pixel_encrypt = false;
            self.apply_effect_to_active_layer(spec);
        } else if close {
            self.generative_glitch_dialogs.show_pixel_encrypt = false;
        }
    }

    fn show_c64_dither_window(&mut self, ctx: &egui::Context) {
        if !self.generative_glitch_dialogs.show_c64_dither {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "C64 Attribute-Cell Dither",
            "vpaint_effect_c64_dither",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(
                    ui,
                    self.generative_glitch_dialogs.c64_dither.into_spec(),
                );
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                combo_row_u8(
                    ui,
                    "Hardware",
                    "c64_dither_mode",
                    &mut self.generative_glitch_dialogs.c64_dither.mode,
                    &[
                        "C64 Hi-Res (8×8, 2 col)",
                        "C64 Multicolor (4×8, 4 col)",
                        "ZX Spectrum (8×8, 2 col)",
                    ],
                );
                combo_row_u8(
                    ui,
                    "Dither",
                    "c64_dither_algo",
                    &mut self.generative_glitch_dialogs.c64_dither.dither,
                    &["Bayer 4×4", "Floyd-Steinberg", "Nearest"],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.c64_dither.dither_strength,
                        0.0..=1.0,
                    )
                    .text("Dither strength"),
                );
                ui.weak("Strictly enforces authentic 8×8 hardware attribute-cell color limits.");
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.generative_glitch_dialogs.c64_dither = C64DitherParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply {
            let spec = self.generative_glitch_dialogs.c64_dither.into_spec();
            self.generative_glitch_dialogs.show_c64_dither = false;
            self.apply_effect_to_active_layer(spec);
        } else if close {
            self.generative_glitch_dialogs.show_c64_dither = false;
        }
    }

    fn show_raw_format_bend_window(&mut self, ctx: &egui::Context) {
        if !self.generative_glitch_dialogs.show_raw_format_bend {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Raw Stride / Format Bend",
            "vpaint_effect_raw_format_bend",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(
                    ui,
                    self.generative_glitch_dialogs.raw_format_bend.into_spec(),
                );
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                combo_row_u8(
                    ui,
                    "Interpret as",
                    "raw_format_bend_mode",
                    &mut self.generative_glitch_dialogs.raw_format_bend.format_mode,
                    &[
                        "RGB24 → YUV444",
                        "RGB24 → RGB565",
                        "RGB24 → YUYV 4:2:2",
                        "Planar / Channel Shift",
                    ],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.raw_format_bend.byte_offset,
                        RAW_FORMAT_MIN_OFFSET..=RAW_FORMAT_MAX_OFFSET,
                    )
                    .text("Byte offset"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.raw_format_bend.stride_skew,
                        RAW_FORMAT_MIN_SKEW..=RAW_FORMAT_MAX_SKEW,
                    )
                    .text("Stride skew"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.generative_glitch_dialogs.raw_format_bend.mix,
                        0.0..=1.0,
                    )
                    .text("Mix"),
                );
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "YUV Misread").clicked() {
                        self.generative_glitch_dialogs.raw_format_bend = RawFormatBendParams {
                            format_mode: 0,
                            byte_offset: 1,
                            stride_skew: 0,
                            mix: 1.0,
                        };
                    }
                    if crate::theme::button(ui, "RGB565 Shear").clicked() {
                        self.generative_glitch_dialogs.raw_format_bend = RawFormatBendParams {
                            format_mode: 1,
                            byte_offset: 2,
                            stride_skew: 3,
                            mix: 0.9,
                        };
                    }
                    if crate::theme::button(ui, "YUYV Tear").clicked() {
                        self.generative_glitch_dialogs.raw_format_bend = RawFormatBendParams {
                            format_mode: 2,
                            byte_offset: 3,
                            stride_skew: -2,
                            mix: 0.95,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.generative_glitch_dialogs.raw_format_bend =
                            RawFormatBendParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.generative_glitch_dialogs.raw_format_bend.is_noop() {
            let spec = self.generative_glitch_dialogs.raw_format_bend.into_spec();
            self.generative_glitch_dialogs.show_raw_format_bend = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.generative_glitch_dialogs.show_raw_format_bend = false;
        }
    }
}
