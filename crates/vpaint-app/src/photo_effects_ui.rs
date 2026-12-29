//! Dialogs for the 13 classic photo, stylize, grading, and distortion effects.
//!
//! Pixel math lives in `vpaint_core::photo_effects`. Identity parameters close
//! without pushing an undo step, matching `glitch_ui` and `effects`.

use eframe::egui;

use vpaint_core::photo_effects::{
    CHANNEL_MIXER_IDENTITY_BLUE, CHANNEL_MIXER_IDENTITY_GREEN, CHANNEL_MIXER_IDENTITY_RED,
    CHANNEL_MIXER_MAX_WEIGHT, CHANNEL_MIXER_MIN_WEIGHT, CLARITY_DEFAULT_AMOUNT,
    CLARITY_DEFAULT_RADIUS, CLARITY_MAX_RADIUS, CLARITY_MIN_RADIUS, DEHAZE_DEFAULT_AMOUNT,
    DEHAZE_DEFAULT_RADIUS, DEHAZE_MAX_RADIUS, DEHAZE_MIN_RADIUS, DISPLACE_DEFAULT_FREQ,
    DISPLACE_DEFAULT_SCALE_X, DISPLACE_DEFAULT_SCALE_Y, DISPLACE_DEFAULT_SEED, DISPLACE_MAX_FREQ,
    DISPLACE_MAX_SCALE, DISPLACE_MIN_FREQ, FILM_GRAIN_DEFAULT_AMOUNT, FILM_GRAIN_DEFAULT_SEED,
    FILM_GRAIN_DEFAULT_SIZE, FILM_GRAIN_MAX_SIZE, FILM_GRAIN_MIN_SIZE, HALATION_DEFAULT_INTENSITY,
    HALATION_DEFAULT_RADIUS, HALATION_DEFAULT_THRESHOLD, HALATION_MAX_INTENSITY,
    HALATION_MAX_RADIUS, HALATION_MIN_RADIUS, HIGH_PASS_DEFAULT_RADIUS, HIGH_PASS_DEFAULT_STRENGTH,
    HIGH_PASS_MAX_RADIUS, HIGH_PASS_MAX_STRENGTH, INNER_GLOW_DEFAULT_COLOR,
    INNER_GLOW_DEFAULT_OPACITY, INNER_GLOW_DEFAULT_RADIUS, INNER_GLOW_MAX_RADIUS,
    INNER_SHADOW_DEFAULT_COLOR, INNER_SHADOW_DEFAULT_OFFSET_X, INNER_SHADOW_DEFAULT_OFFSET_Y,
    INNER_SHADOW_DEFAULT_OPACITY, INNER_SHADOW_DEFAULT_RADIUS, INNER_SHADOW_MAX_OFFSET,
    INNER_SHADOW_MAX_RADIUS, LENS_BLUR_DEFAULT_BLADES, LENS_BLUR_DEFAULT_HIGHLIGHT_BOOST,
    LENS_BLUR_DEFAULT_RADIUS, LENS_BLUR_MAX_BLADES, LENS_BLUR_MAX_HIGHLIGHT_BOOST,
    LENS_BLUR_MAX_RADIUS, LENS_BLUR_MIN_BLADES, POLAR_COORDS_DEFAULT_AMOUNT,
    POLAR_COORDS_DEFAULT_MODE, POLAR_COORDS_POLAR_TO_RECT, POLAR_COORDS_RECT_TO_POLAR,
    TILT_SHIFT_DEFAULT_ANGLE, TILT_SHIFT_DEFAULT_BAND_WIDTH, TILT_SHIFT_DEFAULT_FOCUS_Y,
    TILT_SHIFT_DEFAULT_RADIUS, TILT_SHIFT_MAX_RADIUS, UNSHARP_MASK_DEFAULT_AMOUNT,
    UNSHARP_MASK_DEFAULT_RADIUS, UNSHARP_MASK_DEFAULT_THRESHOLD, UNSHARP_MASK_MAX_AMOUNT,
    UNSHARP_MASK_MAX_RADIUS, channel_mixer_is_identity,
};
use vpaint_core::{EffectSpec, Rgba8, blend_amount_byte};

use crate::app::EditorApp;
use crate::effects::{EffectDialogClick, effect_dialog_buttons, effect_dialog_frame};

// ----------------------------------------------------------------- Param structs

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct UnsharpMaskParams {
    pub(crate) radius: f32,
    pub(crate) amount: f32,
    pub(crate) threshold: u8,
}

impl Default for UnsharpMaskParams {
    fn default() -> Self {
        Self {
            radius: UNSHARP_MASK_DEFAULT_RADIUS,
            amount: UNSHARP_MASK_DEFAULT_AMOUNT,
            threshold: UNSHARP_MASK_DEFAULT_THRESHOLD,
        }
    }
}

impl UnsharpMaskParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.radius <= 0.0 || self.amount <= 0.0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::UnsharpMask {
            radius: self.radius,
            amount: self.amount,
            threshold: self.threshold,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HighPassParams {
    pub(crate) radius: f32,
    pub(crate) strength: f32,
}

impl Default for HighPassParams {
    fn default() -> Self {
        Self {
            radius: HIGH_PASS_DEFAULT_RADIUS,
            strength: HIGH_PASS_DEFAULT_STRENGTH,
        }
    }
}

impl HighPassParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.radius <= 0.0 || self.strength <= 0.0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::HighPass {
            radius: self.radius,
            strength: self.strength,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClarityParams {
    pub(crate) amount: f32,
    pub(crate) radius: f32,
}

impl Default for ClarityParams {
    fn default() -> Self {
        Self {
            amount: CLARITY_DEFAULT_AMOUNT,
            radius: CLARITY_DEFAULT_RADIUS,
        }
    }
}

impl ClarityParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount == 0.0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::Clarity {
            amount: self.amount,
            radius: self.radius,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DehazeParams {
    pub(crate) amount: f32,
    pub(crate) radius: u32,
}

impl Default for DehazeParams {
    fn default() -> Self {
        Self {
            amount: DEHAZE_DEFAULT_AMOUNT,
            radius: DEHAZE_DEFAULT_RADIUS,
        }
    }
}

impl DehazeParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::Dehaze {
            amount: self.amount,
            radius: self.radius,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InnerShadowParams {
    pub(crate) offset_x: i32,
    pub(crate) offset_y: i32,
    pub(crate) radius: f32,
    pub(crate) opacity: f32,
    pub(crate) color: Rgba8,
}

impl Default for InnerShadowParams {
    fn default() -> Self {
        Self {
            offset_x: INNER_SHADOW_DEFAULT_OFFSET_X,
            offset_y: INNER_SHADOW_DEFAULT_OFFSET_Y,
            radius: INNER_SHADOW_DEFAULT_RADIUS,
            opacity: INNER_SHADOW_DEFAULT_OPACITY,
            color: INNER_SHADOW_DEFAULT_COLOR,
        }
    }
}

impl InnerShadowParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.opacity <= 0.0 || self.color.a == 0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::InnerShadow {
            offset_x: self.offset_x,
            offset_y: self.offset_y,
            radius: self.radius,
            opacity: self.opacity,
            color: self.color,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InnerGlowParams {
    pub(crate) radius: f32,
    pub(crate) opacity: f32,
    pub(crate) color: Rgba8,
}

impl Default for InnerGlowParams {
    fn default() -> Self {
        Self {
            radius: INNER_GLOW_DEFAULT_RADIUS,
            opacity: INNER_GLOW_DEFAULT_OPACITY,
            color: INNER_GLOW_DEFAULT_COLOR,
        }
    }
}

impl InnerGlowParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.radius <= 0.0 || self.opacity <= 0.0 || self.color.a == 0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::InnerGlow {
            radius: self.radius,
            opacity: self.opacity,
            color: self.color,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TiltShiftParams {
    pub(crate) focus_y: f32,
    pub(crate) band_width: f32,
    pub(crate) angle_degrees: f32,
    pub(crate) radius: f32,
}

impl Default for TiltShiftParams {
    fn default() -> Self {
        Self {
            focus_y: TILT_SHIFT_DEFAULT_FOCUS_Y,
            band_width: TILT_SHIFT_DEFAULT_BAND_WIDTH,
            angle_degrees: TILT_SHIFT_DEFAULT_ANGLE,
            radius: TILT_SHIFT_DEFAULT_RADIUS,
        }
    }
}

impl TiltShiftParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.radius <= 0.0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::TiltShift {
            focus_y: self.focus_y,
            band_width: self.band_width,
            angle_degrees: self.angle_degrees,
            radius: self.radius,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LensBlurParams {
    pub(crate) radius: f32,
    pub(crate) blades: u32,
    pub(crate) highlight_boost: f32,
}

impl Default for LensBlurParams {
    fn default() -> Self {
        Self {
            radius: LENS_BLUR_DEFAULT_RADIUS,
            blades: LENS_BLUR_DEFAULT_BLADES,
            highlight_boost: LENS_BLUR_DEFAULT_HIGHLIGHT_BOOST,
        }
    }
}

impl LensBlurParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.radius < 0.5
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::LensBlur {
            radius: self.radius,
            blades: self.blades,
            highlight_boost: self.highlight_boost,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ChannelMixerParams {
    pub(crate) red: [f32; 3],
    pub(crate) green: [f32; 3],
    pub(crate) blue: [f32; 3],
    pub(crate) monochrome: bool,
}

impl Default for ChannelMixerParams {
    fn default() -> Self {
        Self {
            red: CHANNEL_MIXER_IDENTITY_RED,
            green: CHANNEL_MIXER_IDENTITY_GREEN,
            blue: CHANNEL_MIXER_IDENTITY_BLUE,
            monochrome: false,
        }
    }
}

impl ChannelMixerParams {
    pub(crate) fn is_noop(&self) -> bool {
        channel_mixer_is_identity(self.red, self.green, self.blue, self.monochrome)
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::ChannelMixer {
            red: self.red,
            green: self.green,
            blue: self.blue,
            monochrome: self.monochrome,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FilmGrainParams {
    pub(crate) amount: f32,
    pub(crate) size: f32,
    pub(crate) seed: u32,
    pub(crate) monochrome: bool,
}

impl Default for FilmGrainParams {
    fn default() -> Self {
        Self {
            amount: FILM_GRAIN_DEFAULT_AMOUNT,
            size: FILM_GRAIN_DEFAULT_SIZE,
            seed: FILM_GRAIN_DEFAULT_SEED,
            monochrome: true,
        }
    }
}

impl FilmGrainParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::FilmGrain {
            amount: self.amount,
            size: self.size,
            seed: self.seed,
            monochrome: self.monochrome,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HalationParams {
    pub(crate) threshold: f32,
    pub(crate) radius: f32,
    pub(crate) intensity: f32,
}

impl Default for HalationParams {
    fn default() -> Self {
        Self {
            threshold: HALATION_DEFAULT_THRESHOLD,
            radius: HALATION_DEFAULT_RADIUS,
            intensity: HALATION_DEFAULT_INTENSITY,
        }
    }
}

impl HalationParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.intensity <= 0.0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::Halation {
            threshold: self.threshold,
            radius: self.radius,
            intensity: self.intensity,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PolarCoordinatesParams {
    pub(crate) mode: u32,
    pub(crate) amount: f32,
}

impl Default for PolarCoordinatesParams {
    fn default() -> Self {
        Self {
            mode: POLAR_COORDS_DEFAULT_MODE,
            amount: POLAR_COORDS_DEFAULT_AMOUNT,
        }
    }
}

impl PolarCoordinatesParams {
    pub(crate) fn is_noop(&self) -> bool {
        blend_amount_byte(self.amount) == 0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::PolarCoordinates {
            mode: self.mode,
            amount: self.amount,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DisplacementMapParams {
    pub(crate) scale_x: f32,
    pub(crate) scale_y: f32,
    pub(crate) frequency: f32,
    pub(crate) seed: u32,
}

impl Default for DisplacementMapParams {
    fn default() -> Self {
        Self {
            scale_x: DISPLACE_DEFAULT_SCALE_X,
            scale_y: DISPLACE_DEFAULT_SCALE_Y,
            frequency: DISPLACE_DEFAULT_FREQ,
            seed: DISPLACE_DEFAULT_SEED,
        }
    }
}

impl DisplacementMapParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.scale_x == 0.0 && self.scale_y == 0.0
    }

    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::DisplacementMap {
            scale_x: self.scale_x,
            scale_y: self.scale_y,
            frequency: self.frequency,
            seed: self.seed,
        }
    }
}

// ----------------------------------------------------------------- UI helpers

fn rgba_color_picker_row(ui: &mut egui::Ui, label: &str, color: &mut Rgba8) {
    ui.horizontal(|ui| {
        ui.label(label);
        let mut rgb = [color.r, color.g, color.b];
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            *color = Rgba8::new(rgb[0], rgb[1], rgb[2], color.a);
        }
        let mut alpha = u32::from(color.a);
        crate::theme::note_slider(ui.ctx());
        if ui
            .add(egui::Slider::new(&mut alpha, 0..=255).text("Alpha"))
            .changed()
        {
            *color = color.with_alpha(alpha as u8);
        }
    });
}

fn channel_mixer_row(ui: &mut egui::Ui, heading: &str, row: &mut [f32; 3]) {
    ui.label(heading);
    let range = CHANNEL_MIXER_MIN_WEIGHT..=CHANNEL_MIXER_MAX_WEIGHT;
    crate::theme::note_slider(ui.ctx());
    ui.add(
        egui::Slider::new(&mut row[0], range.clone())
            .text("Red")
            .fixed_decimals(2),
    );
    crate::theme::note_slider(ui.ctx());
    ui.add(
        egui::Slider::new(&mut row[1], range.clone())
            .text("Green")
            .fixed_decimals(2),
    );
    crate::theme::note_slider(ui.ctx());
    ui.add(
        egui::Slider::new(&mut row[2], range)
            .text("Blue")
            .fixed_decimals(2),
    );
}

// ----------------------------------------------------------------- EditorApp integration

impl EditorApp {
    pub(crate) fn open_unsharp_mask_dialog(&mut self) {
        self.close_transient_dialogs();
        self.unsharp_mask_params = UnsharpMaskParams::default();
        self.show_unsharp_mask_dialog = true;
    }

    pub(crate) fn open_high_pass_dialog(&mut self) {
        self.close_transient_dialogs();
        self.high_pass_params = HighPassParams::default();
        self.show_high_pass_dialog = true;
    }

    pub(crate) fn open_clarity_dialog(&mut self) {
        self.close_transient_dialogs();
        self.clarity_params = ClarityParams::default();
        self.show_clarity_dialog = true;
    }

    pub(crate) fn open_dehaze_dialog(&mut self) {
        self.close_transient_dialogs();
        self.dehaze_params = DehazeParams::default();
        self.show_dehaze_dialog = true;
    }

    pub(crate) fn open_inner_shadow_dialog(&mut self) {
        self.close_transient_dialogs();
        self.inner_shadow_params = InnerShadowParams::default();
        self.show_inner_shadow_dialog = true;
    }

    pub(crate) fn open_inner_glow_dialog(&mut self) {
        self.close_transient_dialogs();
        self.inner_glow_params = InnerGlowParams::default();
        self.show_inner_glow_dialog = true;
    }

    pub(crate) fn open_tilt_shift_dialog(&mut self) {
        self.close_transient_dialogs();
        self.tilt_shift_params = TiltShiftParams::default();
        self.show_tilt_shift_dialog = true;
    }

    pub(crate) fn open_lens_blur_dialog(&mut self) {
        self.close_transient_dialogs();
        self.lens_blur_params = LensBlurParams::default();
        self.show_lens_blur_dialog = true;
    }

    pub(crate) fn open_channel_mixer_dialog(&mut self) {
        self.close_transient_dialogs();
        self.channel_mixer_params = ChannelMixerParams::default();
        self.show_channel_mixer_dialog = true;
    }

    pub(crate) fn open_film_grain_dialog(&mut self) {
        self.close_transient_dialogs();
        self.film_grain_params = FilmGrainParams::default();
        self.show_film_grain_dialog = true;
    }

    pub(crate) fn open_halation_dialog(&mut self) {
        self.close_transient_dialogs();
        self.halation_params = HalationParams::default();
        self.show_halation_dialog = true;
    }

    pub(crate) fn open_polar_coordinates_dialog(&mut self) {
        self.close_transient_dialogs();
        self.polar_coordinates_params = PolarCoordinatesParams::default();
        self.show_polar_coordinates_dialog = true;
    }

    pub(crate) fn open_displacement_map_dialog(&mut self) {
        self.close_transient_dialogs();
        self.displacement_map_params = DisplacementMapParams::default();
        self.show_displacement_map_dialog = true;
    }

    pub(crate) fn show_photo_effect_windows(&mut self, ctx: &egui::Context) {
        self.show_unsharp_mask_window(ctx);
        self.show_high_pass_window(ctx);
        self.show_clarity_window(ctx);
        self.show_dehaze_window(ctx);
        self.show_inner_shadow_window(ctx);
        self.show_inner_glow_window(ctx);
        self.show_tilt_shift_window(ctx);
        self.show_lens_blur_window(ctx);
        self.show_channel_mixer_window(ctx);
        self.show_film_grain_window(ctx);
        self.show_halation_window(ctx);
        self.show_polar_coordinates_window(ctx);
        self.show_displacement_map_window(ctx);
    }

    fn show_unsharp_mask_window(&mut self, ctx: &egui::Context) {
        if !self.show_unsharp_mask_dialog {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Unsharp Mask",
            "vpaint_effect_unsharp_mask",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.unsharp_mask_params.into_spec());
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.unsharp_mask_params.radius,
                        0.0..=UNSHARP_MASK_MAX_RADIUS,
                    )
                    .text("Radius")
                    .fixed_decimals(1),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.unsharp_mask_params.amount,
                        0.0..=UNSHARP_MASK_MAX_AMOUNT,
                    )
                    .text("Amount")
                    .fixed_decimals(2),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.unsharp_mask_params.threshold, 0..=255)
                        .text("Threshold"),
                );
                ui.label(if self.unsharp_mask_params.is_noop() {
                    "Radius 0 or Amount 0 = no change (no undo step)."
                } else {
                    "Amplifies detail differences above Threshold using a Gaussian mask. Preserves alpha."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.unsharp_mask_params = UnsharpMaskParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.unsharp_mask_params.is_noop() {
            let spec = self.unsharp_mask_params.into_spec();
            self.show_unsharp_mask_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_unsharp_mask_dialog = false;
        }
    }

    fn show_high_pass_window(&mut self, ctx: &egui::Context) {
        if !self.show_high_pass_dialog {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "High-Pass",
            "vpaint_effect_high_pass",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.high_pass_params.into_spec());
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.high_pass_params.radius,
                        0.0..=HIGH_PASS_MAX_RADIUS,
                    )
                    .text("Radius")
                    .fixed_decimals(1),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.high_pass_params.strength,
                        0.0..=HIGH_PASS_MAX_STRENGTH,
                    )
                    .text("Strength")
                    .fixed_decimals(2),
                );
                ui.label(if self.high_pass_params.is_noop() {
                    "Radius 0 or Strength 0 = no change (no undo step)."
                } else {
                    "Extracts high-frequency detail centered on 50% gray (ideal for Overlay / Soft Light layers)."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.high_pass_params = HighPassParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.high_pass_params.is_noop() {
            let spec = self.high_pass_params.into_spec();
            self.show_high_pass_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_high_pass_dialog = false;
        }
    }

    fn show_clarity_window(&mut self, ctx: &egui::Context) {
        if !self.show_clarity_dialog {
            return;
        }
        let (apply, close) = effect_dialog_frame(ctx, "Clarity", "vpaint_effect_clarity", |ui| {
            self.effect_layer_caption(ui);
            self.effect_preview_section(ui, self.clarity_params.into_spec());
            ui.separator();
            crate::theme::note_slider(ui.ctx());
            ui.add(
                egui::Slider::new(&mut self.clarity_params.amount, -1.0..=1.0)
                    .text("Amount")
                    .fixed_decimals(2),
            );
            crate::theme::note_slider(ui.ctx());
            ui.add(
                egui::Slider::new(
                    &mut self.clarity_params.radius,
                    CLARITY_MIN_RADIUS..=CLARITY_MAX_RADIUS,
                )
                .text("Radius")
                .fixed_decimals(1),
            );
            ui.label(if self.clarity_params.is_noop() {
                "Amount 0 = no change (no undo step)."
            } else {
                "Midtone-weighted local contrast boost (positive) or dreamy softening (negative)."
            });
            match effect_dialog_buttons(ui) {
                EffectDialogClick::Reset => {
                    self.clarity_params = ClarityParams::default();
                    (false, false)
                }
                EffectDialogClick::Apply => (true, false),
                EffectDialogClick::Cancel => (false, true),
                EffectDialogClick::None => (false, false),
            }
        });
        if apply && !self.clarity_params.is_noop() {
            let spec = self.clarity_params.into_spec();
            self.show_clarity_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_clarity_dialog = false;
        }
    }

    fn show_dehaze_window(&mut self, ctx: &egui::Context) {
        if !self.show_dehaze_dialog {
            return;
        }
        let (apply, close) = effect_dialog_frame(ctx, "Dehaze", "vpaint_effect_dehaze", |ui| {
            self.effect_layer_caption(ui);
            self.effect_preview_section(ui, self.dehaze_params.into_spec());
            ui.separator();
            crate::theme::note_slider(ui.ctx());
            ui.add(
                egui::Slider::new(&mut self.dehaze_params.amount, 0.0..=1.0)
                    .text("Amount")
                    .fixed_decimals(2),
            );
            crate::theme::note_slider(ui.ctx());
            ui.add(
                egui::Slider::new(
                    &mut self.dehaze_params.radius,
                    DEHAZE_MIN_RADIUS..=DEHAZE_MAX_RADIUS,
                )
                .text("Patch radius"),
            );
            ui.label(if self.dehaze_params.is_noop() {
                "Amount 0 = no change (no undo step)."
            } else {
                "Removes atmospheric haze via Dark Channel Prior transmission recovery."
            });
            match effect_dialog_buttons(ui) {
                EffectDialogClick::Reset => {
                    self.dehaze_params = DehazeParams::default();
                    (false, false)
                }
                EffectDialogClick::Apply => (true, false),
                EffectDialogClick::Cancel => (false, true),
                EffectDialogClick::None => (false, false),
            }
        });
        if apply && !self.dehaze_params.is_noop() {
            let spec = self.dehaze_params.into_spec();
            self.show_dehaze_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_dehaze_dialog = false;
        }
    }

    fn show_inner_shadow_window(&mut self, ctx: &egui::Context) {
        if !self.show_inner_shadow_dialog {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Inner Shadow",
            "vpaint_effect_inner_shadow",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.inner_shadow_params.into_spec());
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Offset X:");
                    ui.add(
                        egui::DragValue::new(&mut self.inner_shadow_params.offset_x)
                            .range(-INNER_SHADOW_MAX_OFFSET..=INNER_SHADOW_MAX_OFFSET)
                            .speed(1.0),
                    );
                    ui.label("Y:");
                    ui.add(
                        egui::DragValue::new(&mut self.inner_shadow_params.offset_y)
                            .range(-INNER_SHADOW_MAX_OFFSET..=INNER_SHADOW_MAX_OFFSET)
                            .speed(1.0),
                    );
                });
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.inner_shadow_params.radius,
                        0.0..=INNER_SHADOW_MAX_RADIUS,
                    )
                    .text("Radius")
                    .fixed_decimals(1),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.inner_shadow_params.opacity, 0.0..=1.0)
                        .text("Opacity")
                        .fixed_decimals(2),
                );
                rgba_color_picker_row(ui, "Color:", &mut self.inner_shadow_params.color);
                ui.label(if self.inner_shadow_params.is_noop() {
                    "Opacity/alpha 0 = no shadow (no undo step)."
                } else {
                    "Casts a shadow inward from transparent edges while preserving the alpha silhouette."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.inner_shadow_params = InnerShadowParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.inner_shadow_params.is_noop() {
            let spec = self.inner_shadow_params.into_spec();
            self.show_inner_shadow_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_inner_shadow_dialog = false;
        }
    }

    fn show_inner_glow_window(&mut self, ctx: &egui::Context) {
        if !self.show_inner_glow_dialog {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Inner Glow", "vpaint_effect_inner_glow", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.inner_glow_params.into_spec());
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.inner_glow_params.radius,
                        0.0..=INNER_GLOW_MAX_RADIUS,
                    )
                    .text("Radius")
                    .fixed_decimals(1),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.inner_glow_params.opacity, 0.0..=1.0)
                        .text("Opacity")
                        .fixed_decimals(2),
                );
                rgba_color_picker_row(ui, "Color:", &mut self.inner_glow_params.color);
                ui.label(if self.inner_glow_params.is_noop() {
                    "Radius, opacity, or alpha 0 = no glow (no undo step)."
                } else {
                    "Glows inward from transparent edges (or canvas borders on opaque layers)."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.inner_glow_params = InnerGlowParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.inner_glow_params.is_noop() {
            let spec = self.inner_glow_params.into_spec();
            self.show_inner_glow_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_inner_glow_dialog = false;
        }
    }

    fn show_tilt_shift_window(&mut self, ctx: &egui::Context) {
        if !self.show_tilt_shift_dialog {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Tilt-Shift", "vpaint_effect_tilt_shift", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.tilt_shift_params.into_spec());
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.tilt_shift_params.focus_y, 0.0..=1.0)
                        .text("Focus Y")
                        .fixed_decimals(2),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.tilt_shift_params.band_width, 0.0..=1.0)
                        .text("Band width")
                        .fixed_decimals(2),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.tilt_shift_params.angle_degrees, -90.0..=90.0)
                        .text("Angle (°)")
                        .fixed_decimals(1),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.tilt_shift_params.radius,
                        0.0..=TILT_SHIFT_MAX_RADIUS,
                    )
                    .text("Blur radius")
                    .fixed_decimals(1),
                );
                ui.label(if self.tilt_shift_params.is_noop() {
                    "Blur radius 0 = no change (no undo step)."
                } else {
                    "Miniature depth-of-field blur keeping a tilted focus band sharp."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.tilt_shift_params = TiltShiftParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.tilt_shift_params.is_noop() {
            let spec = self.tilt_shift_params.into_spec();
            self.show_tilt_shift_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_tilt_shift_dialog = false;
        }
    }

    fn show_lens_blur_window(&mut self, ctx: &egui::Context) {
        if !self.show_lens_blur_dialog {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Lens Blur", "vpaint_effect_lens_blur", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.lens_blur_params.into_spec());
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.lens_blur_params.radius,
                        0.0..=LENS_BLUR_MAX_RADIUS,
                    )
                    .text("Radius")
                    .fixed_decimals(1),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.lens_blur_params.blades,
                        LENS_BLUR_MIN_BLADES..=LENS_BLUR_MAX_BLADES,
                    )
                    .text("Aperture blades"),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.lens_blur_params.highlight_boost,
                        0.0..=LENS_BLUR_MAX_HIGHLIGHT_BOOST,
                    )
                    .text("Highlight boost")
                    .fixed_decimals(2),
                );
                ui.label(if self.lens_blur_params.is_noop() {
                    "Radius < 0.5 = no change (no undo step)."
                } else {
                    "Polygonal-aperture optical bokeh blur with specular highlight bloom."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.lens_blur_params = LensBlurParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.lens_blur_params.is_noop() {
            let spec = self.lens_blur_params.into_spec();
            self.show_lens_blur_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_lens_blur_dialog = false;
        }
    }

    fn show_channel_mixer_window(&mut self, ctx: &egui::Context) {
        if !self.show_channel_mixer_dialog {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Channel Mixer", "vpaint_effect_channel_mixer", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.channel_mixer_params.into_spec());
                ui.separator();
                ui.checkbox(
                    &mut self.channel_mixer_params.monochrome,
                    "Monochrome (uses Red row for luminance)",
                );
                ui.horizontal(|ui| {
                    if crate::theme::button(ui, "Swap R/B").clicked() {
                        self.channel_mixer_params = ChannelMixerParams {
                            red: [0.0, 0.0, 1.0],
                            green: [0.0, 1.0, 0.0],
                            blue: [1.0, 0.0, 0.0],
                            monochrome: false,
                        };
                    }
                    if crate::theme::button(ui, "Warm B&W").clicked() {
                        self.channel_mixer_params = ChannelMixerParams {
                            red: [0.6, 0.3, 0.1],
                            green: CHANNEL_MIXER_IDENTITY_GREEN,
                            blue: CHANNEL_MIXER_IDENTITY_BLUE,
                            monochrome: true,
                        };
                    }
                    if crate::theme::button(ui, "Infrared").clicked() {
                        self.channel_mixer_params = ChannelMixerParams {
                            red: [-0.4, 1.8, -0.4],
                            green: CHANNEL_MIXER_IDENTITY_GREEN,
                            blue: CHANNEL_MIXER_IDENTITY_BLUE,
                            monochrome: true,
                        };
                    }
                });
                ui.separator();
                let red_label = if self.channel_mixer_params.monochrome {
                    "Monochrome Mix"
                } else {
                    "Output Red"
                };
                channel_mixer_row(ui, red_label, &mut self.channel_mixer_params.red);
                if !self.channel_mixer_params.monochrome {
                    ui.separator();
                    channel_mixer_row(ui, "Output Green", &mut self.channel_mixer_params.green);
                    ui.separator();
                    channel_mixer_row(ui, "Output Blue", &mut self.channel_mixer_params.blue);
                }
                ui.label(if self.channel_mixer_params.is_noop() {
                    "Identity matrix with Monochrome off = no change (no undo step)."
                } else {
                    "Remixes RGB channels with a 3×3 matrix. Preserves alpha."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.channel_mixer_params = ChannelMixerParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.channel_mixer_params.is_noop() {
            let spec = self.channel_mixer_params.into_spec();
            self.show_channel_mixer_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_channel_mixer_dialog = false;
        }
    }

    fn show_film_grain_window(&mut self, ctx: &egui::Context) {
        if !self.show_film_grain_dialog {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Film Grain", "vpaint_effect_film_grain", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.film_grain_params.into_spec());
                ui.separator();
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.film_grain_params.amount, 0.0..=1.0)
                        .text("Amount")
                        .fixed_decimals(2),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.film_grain_params.size,
                        FILM_GRAIN_MIN_SIZE..=FILM_GRAIN_MAX_SIZE,
                    )
                    .text("Grain size")
                    .fixed_decimals(2),
                );
                ui.add(egui::DragValue::new(&mut self.film_grain_params.seed).prefix("Seed "));
                ui.checkbox(&mut self.film_grain_params.monochrome, "Monochrome grain");
                ui.label(if self.film_grain_params.is_noop() {
                    "Amount 0 = no change (no undo step)."
                } else {
                    "Organic midtone-weighted film grain. Preserves alpha."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.film_grain_params = FilmGrainParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.film_grain_params.is_noop() {
            let spec = self.film_grain_params.into_spec();
            self.show_film_grain_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_film_grain_dialog = false;
        }
    }

    fn show_halation_window(&mut self, ctx: &egui::Context) {
        if !self.show_halation_dialog {
            return;
        }
        let (apply, close) = effect_dialog_frame(ctx, "Halation", "vpaint_effect_halation", |ui| {
            self.effect_layer_caption(ui);
            self.effect_preview_section(ui, self.halation_params.into_spec());
            ui.separator();
            crate::theme::note_slider(ui.ctx());
            ui.add(
                egui::Slider::new(&mut self.halation_params.threshold, 0.0..=1.0)
                    .text("Threshold")
                    .fixed_decimals(2),
            );
            crate::theme::note_slider(ui.ctx());
            ui.add(
                egui::Slider::new(
                    &mut self.halation_params.radius,
                    HALATION_MIN_RADIUS..=HALATION_MAX_RADIUS,
                )
                .text("Radius")
                .fixed_decimals(1),
            );
            crate::theme::note_slider(ui.ctx());
            ui.add(
                egui::Slider::new(
                    &mut self.halation_params.intensity,
                    0.0..=HALATION_MAX_INTENSITY,
                )
                .text("Intensity")
                .fixed_decimals(2),
            );
            ui.label(if self.halation_params.is_noop() {
                "Intensity 0 = no change (no undo step)."
            } else {
                "Red/orange film-base light scatter around bright highlights. Preserves alpha."
            });
            match effect_dialog_buttons(ui) {
                EffectDialogClick::Reset => {
                    self.halation_params = HalationParams::default();
                    (false, false)
                }
                EffectDialogClick::Apply => (true, false),
                EffectDialogClick::Cancel => (false, true),
                EffectDialogClick::None => (false, false),
            }
        });
        if apply && !self.halation_params.is_noop() {
            let spec = self.halation_params.into_spec();
            self.show_halation_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_halation_dialog = false;
        }
    }

    fn show_polar_coordinates_window(&mut self, ctx: &egui::Context) {
        if !self.show_polar_coordinates_dialog {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Polar Coordinates",
            "vpaint_effect_polar_coordinates",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.polar_coordinates_params.into_spec());
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Mode:");
                    ui.radio_value(
                        &mut self.polar_coordinates_params.mode,
                        POLAR_COORDS_RECT_TO_POLAR,
                        "Rectangular → Polar",
                    );
                    ui.radio_value(
                        &mut self.polar_coordinates_params.mode,
                        POLAR_COORDS_POLAR_TO_RECT,
                        "Polar → Rectangular",
                    );
                });
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.polar_coordinates_params.amount, 0.0..=1.0)
                        .text("Amount")
                        .fixed_decimals(2),
                );
                ui.label(if self.polar_coordinates_params.is_noop() {
                    "Amount 0 = no change (no undo step)."
                } else {
                    "Maps between Cartesian and polar coordinates (tiny planet / unwrap)."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.polar_coordinates_params = PolarCoordinatesParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.polar_coordinates_params.is_noop() {
            let spec = self.polar_coordinates_params.into_spec();
            self.show_polar_coordinates_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_polar_coordinates_dialog = false;
        }
    }

    fn show_displacement_map_window(&mut self, ctx: &egui::Context) {
        if !self.show_displacement_map_dialog {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Displacement Map",
            "vpaint_effect_displacement_map",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.displacement_map_params.into_spec());
                ui.separator();
                let scale_range = -DISPLACE_MAX_SCALE..=DISPLACE_MAX_SCALE;
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.displacement_map_params.scale_x,
                        scale_range.clone(),
                    )
                    .text("Scale X")
                    .fixed_decimals(1),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(&mut self.displacement_map_params.scale_y, scale_range)
                        .text("Scale Y")
                        .fixed_decimals(1),
                );
                crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.displacement_map_params.frequency,
                        DISPLACE_MIN_FREQ..=DISPLACE_MAX_FREQ,
                    )
                    .text("Frequency")
                    .fixed_decimals(1),
                );
                ui.add(
                    egui::DragValue::new(&mut self.displacement_map_params.seed).prefix("Seed "),
                );
                ui.label(if self.displacement_map_params.is_noop() {
                    "Scale X = 0 and Scale Y = 0 = no change (no undo step)."
                } else {
                    "Displaces pixels using a procedural multi-octave heightfield. Preserves alpha."
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.displacement_map_params = DisplacementMapParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.displacement_map_params.is_noop() {
            let spec = self.displacement_map_params.into_spec();
            self.show_displacement_map_dialog = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.show_displacement_map_dialog = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::Document;

    #[test]
    fn default_params_convert_to_expected_specs() {
        assert_eq!(
            UnsharpMaskParams::default().into_spec(),
            EffectSpec::UnsharpMask {
                radius: UNSHARP_MASK_DEFAULT_RADIUS,
                amount: UNSHARP_MASK_DEFAULT_AMOUNT,
                threshold: UNSHARP_MASK_DEFAULT_THRESHOLD,
            }
        );
        assert_eq!(
            HighPassParams::default().into_spec(),
            EffectSpec::HighPass {
                radius: HIGH_PASS_DEFAULT_RADIUS,
                strength: HIGH_PASS_DEFAULT_STRENGTH,
            }
        );
        assert_eq!(
            ClarityParams::default().into_spec(),
            EffectSpec::Clarity {
                amount: CLARITY_DEFAULT_AMOUNT,
                radius: CLARITY_DEFAULT_RADIUS,
            }
        );
        assert_eq!(
            DehazeParams::default().into_spec(),
            EffectSpec::Dehaze {
                amount: DEHAZE_DEFAULT_AMOUNT,
                radius: DEHAZE_DEFAULT_RADIUS,
            }
        );
        assert_eq!(
            InnerShadowParams::default().into_spec(),
            EffectSpec::InnerShadow {
                offset_x: INNER_SHADOW_DEFAULT_OFFSET_X,
                offset_y: INNER_SHADOW_DEFAULT_OFFSET_Y,
                radius: INNER_SHADOW_DEFAULT_RADIUS,
                opacity: INNER_SHADOW_DEFAULT_OPACITY,
                color: INNER_SHADOW_DEFAULT_COLOR,
            }
        );
        assert_eq!(
            InnerGlowParams::default().into_spec(),
            EffectSpec::InnerGlow {
                radius: INNER_GLOW_DEFAULT_RADIUS,
                opacity: INNER_GLOW_DEFAULT_OPACITY,
                color: INNER_GLOW_DEFAULT_COLOR,
            }
        );
        assert_eq!(
            TiltShiftParams::default().into_spec(),
            EffectSpec::TiltShift {
                focus_y: TILT_SHIFT_DEFAULT_FOCUS_Y,
                band_width: TILT_SHIFT_DEFAULT_BAND_WIDTH,
                angle_degrees: TILT_SHIFT_DEFAULT_ANGLE,
                radius: TILT_SHIFT_DEFAULT_RADIUS,
            }
        );
        assert_eq!(
            LensBlurParams::default().into_spec(),
            EffectSpec::LensBlur {
                radius: LENS_BLUR_DEFAULT_RADIUS,
                blades: LENS_BLUR_DEFAULT_BLADES,
                highlight_boost: LENS_BLUR_DEFAULT_HIGHLIGHT_BOOST,
            }
        );
        assert_eq!(
            ChannelMixerParams::default().into_spec(),
            EffectSpec::ChannelMixer {
                red: CHANNEL_MIXER_IDENTITY_RED,
                green: CHANNEL_MIXER_IDENTITY_GREEN,
                blue: CHANNEL_MIXER_IDENTITY_BLUE,
                monochrome: false,
            }
        );
        assert_eq!(
            FilmGrainParams::default().into_spec(),
            EffectSpec::FilmGrain {
                amount: FILM_GRAIN_DEFAULT_AMOUNT,
                size: FILM_GRAIN_DEFAULT_SIZE,
                seed: FILM_GRAIN_DEFAULT_SEED,
                monochrome: true,
            }
        );
        assert_eq!(
            HalationParams::default().into_spec(),
            EffectSpec::Halation {
                threshold: HALATION_DEFAULT_THRESHOLD,
                radius: HALATION_DEFAULT_RADIUS,
                intensity: HALATION_DEFAULT_INTENSITY,
            }
        );
        assert_eq!(
            PolarCoordinatesParams::default().into_spec(),
            EffectSpec::PolarCoordinates {
                mode: POLAR_COORDS_DEFAULT_MODE,
                amount: POLAR_COORDS_DEFAULT_AMOUNT,
            }
        );
        assert_eq!(
            DisplacementMapParams::default().into_spec(),
            EffectSpec::DisplacementMap {
                scale_x: DISPLACE_DEFAULT_SCALE_X,
                scale_y: DISPLACE_DEFAULT_SCALE_Y,
                frequency: DISPLACE_DEFAULT_FREQ,
                seed: DISPLACE_DEFAULT_SEED,
            }
        );
    }

    #[test]
    fn open_dialogs_reset_params_and_integrate_with_transient_state() {
        let mut app = EditorApp::test_new(Document::new(8, 8));

        app.unsharp_mask_params.amount = 0.0;
        app.open_unsharp_mask_dialog();
        assert!(app.show_unsharp_mask_dialog && app.any_effect_dialog_open());
        assert_eq!(app.unsharp_mask_params, UnsharpMaskParams::default());

        app.high_pass_params.strength = 0.0;
        app.open_high_pass_dialog();
        assert!(!app.show_unsharp_mask_dialog);
        assert!(app.show_high_pass_dialog && app.any_effect_dialog_open());
        assert_eq!(app.high_pass_params, HighPassParams::default());

        app.clarity_params.amount = 0.0;
        app.open_clarity_dialog();
        assert!(app.show_clarity_dialog && app.any_effect_dialog_open());
        assert_eq!(app.clarity_params, ClarityParams::default());

        app.dehaze_params.amount = 0.0;
        app.open_dehaze_dialog();
        assert!(app.show_dehaze_dialog && app.any_effect_dialog_open());
        assert_eq!(app.dehaze_params, DehazeParams::default());

        app.inner_shadow_params.opacity = 0.0;
        app.open_inner_shadow_dialog();
        assert!(app.show_inner_shadow_dialog && app.any_effect_dialog_open());
        assert_eq!(app.inner_shadow_params, InnerShadowParams::default());

        app.inner_glow_params.opacity = 0.0;
        app.open_inner_glow_dialog();
        assert!(app.show_inner_glow_dialog && app.any_effect_dialog_open());
        assert_eq!(app.inner_glow_params, InnerGlowParams::default());

        app.tilt_shift_params.radius = 0.0;
        app.open_tilt_shift_dialog();
        assert!(app.show_tilt_shift_dialog && app.any_effect_dialog_open());
        assert_eq!(app.tilt_shift_params, TiltShiftParams::default());

        app.lens_blur_params.radius = 0.0;
        app.open_lens_blur_dialog();
        assert!(app.show_lens_blur_dialog && app.any_effect_dialog_open());
        assert_eq!(app.lens_blur_params, LensBlurParams::default());

        app.channel_mixer_params.monochrome = true;
        app.open_channel_mixer_dialog();
        assert!(app.show_channel_mixer_dialog && app.any_effect_dialog_open());
        assert_eq!(app.channel_mixer_params, ChannelMixerParams::default());

        app.film_grain_params.amount = 0.0;
        app.open_film_grain_dialog();
        assert!(app.show_film_grain_dialog && app.any_effect_dialog_open());
        assert_eq!(app.film_grain_params, FilmGrainParams::default());

        app.halation_params.intensity = 0.0;
        app.open_halation_dialog();
        assert!(app.show_halation_dialog && app.any_effect_dialog_open());
        assert_eq!(app.halation_params, HalationParams::default());

        app.polar_coordinates_params.amount = 0.0;
        app.open_polar_coordinates_dialog();
        assert!(app.show_polar_coordinates_dialog && app.any_effect_dialog_open());
        assert_eq!(
            app.polar_coordinates_params,
            PolarCoordinatesParams::default()
        );

        app.displacement_map_params.scale_x = 0.0;
        app.open_displacement_map_dialog();
        assert!(app.show_displacement_map_dialog && app.any_effect_dialog_open());
        assert_eq!(
            app.displacement_map_params,
            DisplacementMapParams::default()
        );

        assert!(app.close_transient_dialogs());
        assert!(!app.any_effect_dialog_open());
    }
}
