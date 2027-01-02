//! Glitch Parameter Sweep animation generator.
//!
//! Animates a chosen Glitch / Distort / Dither effect's key parameter across
//! `N` timeline frames with selectable easing curves, live preview scrubbing,
//! and one-click handoff to the Timeline for GIF / APNG / WebP export.

use eframe::egui;

use vpaint_core::{EffectSpec, apply_effect, apply_masked};

use crate::app::{AnimationFrame, EditorApp};
use crate::effects::{EffectDialogClick, effect_dialog_buttons, effect_dialog_frame};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SweepEffect {
    RuttEtra,
    Sonification,
    LowPoly,
    FlowFieldArt,
    PixelEncrypt,
    RawFormatBend,
    C64Dither,
    ChromaBleed,
    RgbSplit,
    Databend,
    Datamosh,
    Cyberpsychosis,
    TrackingTear,
    PixelSort,
    DomainWarp,
    Droste,
}

impl SweepEffect {
    pub(crate) const ALL: [Self; 16] = [
        Self::RuttEtra,
        Self::Sonification,
        Self::LowPoly,
        Self::FlowFieldArt,
        Self::PixelEncrypt,
        Self::RawFormatBend,
        Self::C64Dither,
        Self::ChromaBleed,
        Self::RgbSplit,
        Self::Databend,
        Self::Datamosh,
        Self::Cyberpsychosis,
        Self::TrackingTear,
        Self::PixelSort,
        Self::DomainWarp,
        Self::Droste,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::RuttEtra => "Rutt-Etra Scanlines (Depth + Tilt)",
            Self::Sonification => "Sonification (Intensity + Delay)",
            Self::LowPoly => "Delaunay Low-Poly (Point Density)",
            Self::FlowFieldArt => "Flow-Field Line Art (Growth)",
            Self::PixelEncrypt => "Keyed Pixel Encrypt (Block Size)",
            Self::RawFormatBend => "Raw Stride / Format Bend (Offset + Skew)",
            Self::C64Dither => "C64 Attribute-Cell Dither (Strength)",
            Self::ChromaBleed => "Chroma Bleed (Radius)",
            Self::RgbSplit => "RGB Split (Channel Offset)",
            Self::Databend => "Databend (Corruption Amount)",
            Self::Datamosh => "Datamosh (Strength)",
            Self::Cyberpsychosis => "Cyberpsychosis (Radius + Spread)",
            Self::TrackingTear => "Tracking Tear (VHS Drift)",
            Self::PixelSort => "Pixel Sort (Threshold + Amount)",
            Self::DomainWarp => "Liquid Domain Warp (Strength)",
            Self::Droste => "Droste Spiral (Twist + Zoom)",
        }
    }

    pub(crate) fn spec_at(self, t: f32, frame_idx: u32) -> EffectSpec {
        let t = t.clamp(0.0, 1.0);
        let seed = 100 + frame_idx.wrapping_mul(17);
        match self {
            Self::RuttEtra => EffectSpec::RuttEtra {
                line_spacing: 5,
                depth: 4.0 + t * 88.0,
                tilt_deg: -18.0 + t * 54.0,
                yaw_deg: -14.0 + t * 28.0,
                line_thickness: 1,
                style: 2,
                bg_fade: 0.16,
            },
            Self::Sonification => EffectSpec::Sonification {
                dsp_mode: 0,
                intensity: 0.1 + t * 0.85,
                delay_ms: (4.0 + t * 90.0).round() as u32,
                channel_mode: 1,
                mix: 0.3 + t * 0.7,
            },
            Self::LowPoly => EffectSpec::LowPoly {
                point_count: (60.0 + t * 1400.0).round() as u32,
                edge_bias: 0.4 + t * 0.55,
                wireframe: 0.4 * (1.0 - t),
                seed: 42,
            },
            Self::FlowFieldArt => EffectSpec::FlowFieldArt {
                agent_count: (120.0 + t * 1800.0).round() as u32,
                steps: (18.0 + t * 95.0).round() as u32,
                line_width: 1.2,
                flow_mode: 0,
                backdrop: 2,
                seed: 7,
            },
            Self::PixelEncrypt => EffectSpec::PixelEncrypt {
                key: 1337,
                block_size: (4.0 + t * 60.0).round() as u32,
                mode: 0,
                decrypt: false,
            },
            Self::RawFormatBend => EffectSpec::RawFormatBend {
                format_mode: 0,
                byte_offset: (-24.0 + t * 48.0).round() as i32,
                stride_skew: (-12.0 + t * 24.0).round() as i32,
                mix: 0.35 + t * 0.65,
            },
            Self::C64Dither => EffectSpec::C64Dither {
                mode: 1,
                dither: 0,
                dither_strength: t,
            },
            Self::ChromaBleed => EffectSpec::ChromaBleed {
                radius: (t * 64.0).round() as u32,
                subsample: u8::from(t > 0.25),
            },
            Self::RgbSplit => {
                let d = (t * 36.0).round() as i32;
                EffectSpec::RgbSplit {
                    rx: -d,
                    ry: (t * 6.0).round() as i32,
                    gx: 0,
                    gy: 0,
                    bx: d,
                    by: -(t * 6.0).round() as i32,
                }
            }
            Self::Databend => EffectSpec::Databend {
                mode: 0,
                amount: 0.05 + t * 0.9,
                chunk_size: (8.0 + (1.0 - t) * 56.0).round() as u32,
                corrupt_rate: 0.1 + t * 0.65,
                seed,
            },
            Self::Datamosh => EffectSpec::Datamosh {
                block_size: 16,
                strength: t,
                mode: 0,
                angle_deg: 10.0 + t * 70.0,
                iterations: (1.0 + t * 8.0).round() as u32,
                seed,
            },
            Self::Cyberpsychosis => EffectSpec::Cyberpsychosis {
                origin: 0,
                spread_mode: 0,
                origin_x: 0.5,
                origin_y: 0.5,
                radius: 0.05 + t * 0.45,
                spread: 0.1 + t * 0.75,
                block_size: (12.0 + t * 28.0).round() as u32,
                density: 0.2 + t * 0.75,
                hue_shift: t * 180.0,
                hue_jitter: t * 0.6,
                seed,
            },
            Self::TrackingTear => EffectSpec::TrackingTear {
                band: 10,
                chance: (t * 70.0).round() as u8,
                amount: (t * 60.0).round() as u32,
                bar: (t * 24.0).round() as u8,
                skew: (t * 14.0).round() as u8,
                wrap: 1,
                seed,
            },
            Self::PixelSort => EffectSpec::PixelSort {
                lo: (160.0 - t * 120.0).round() as u8,
                hi: (200.0 + t * 50.0).round() as u8,
                direction: 0,
                mode: 0,
                amount: 0.2 + t * 0.8,
            },
            Self::DomainWarp => EffectSpec::DomainWarp {
                strength: t * 110.0,
                scale: 48.0 - t * 24.0,
                octaves: 3,
                warp_depth: 2,
                curl: true,
                seed: 11,
            },
            Self::Droste => EffectSpec::Droste {
                inner_radius: 0.12 + t * 0.14,
                outer_radius: 0.78,
                strands: 2,
                zoom: t * 2.0,
                twist: t * 360.0,
                amount: 0.25 + t * 0.75,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SweepCurve {
    Linear,
    EaseInOut,
    PingPong,
    GlitchStutter,
}

impl SweepCurve {
    pub(crate) const ALL: [Self; 4] = [
        Self::Linear,
        Self::EaseInOut,
        Self::PingPong,
        Self::GlitchStutter,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::EaseInOut => "Ease In-Out",
            Self::PingPong => "Ping-Pong Loop",
            Self::GlitchStutter => "Glitch Stutter",
        }
    }

    pub(crate) fn eval(self, u: f32, frame_idx: u32) -> f32 {
        let u = u.clamp(0.0, 1.0);
        match self {
            Self::Linear => u,
            Self::EaseInOut => u * u * (3.0 - 2.0 * u),
            Self::PingPong => {
                if u < 0.5 {
                    let s = u * 2.0;
                    s * s * (3.0 - 2.0 * s)
                } else {
                    let s = (1.0 - u) * 2.0;
                    s * s * (3.0 - 2.0 * s)
                }
            }
            Self::GlitchStutter => {
                let h = frame_idx.wrapping_mul(2_654_435_761) >> 24;
                let jitter = ((h as f32 / 255.0) - 0.5) * 0.35;
                (u + jitter).clamp(0.0, 1.0)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GlitchSweepState {
    pub(crate) open: bool,
    pub(crate) effect: SweepEffect,
    pub(crate) start_value: f32,
    pub(crate) end_value: f32,
    pub(crate) frame_count: u32,
    pub(crate) fps: u32,
    pub(crate) curve: SweepCurve,
    pub(crate) replace_timeline: bool,
    pub(crate) preview_frame: u32,
}

impl Default for GlitchSweepState {
    fn default() -> Self {
        Self {
            open: false,
            effect: SweepEffect::RuttEtra,
            start_value: 0.05,
            end_value: 1.0,
            frame_count: 16,
            fps: 12,
            curve: SweepCurve::PingPong,
            replace_timeline: true,
            preview_frame: 8,
        }
    }
}

impl GlitchSweepState {
    pub(crate) fn param_for_frame(&self, frame_idx: u32) -> f32 {
        let count = self.frame_count.clamp(4, 60);
        let u = if count <= 1 {
            0.0
        } else {
            frame_idx.min(count - 1) as f32 / (count - 1) as f32
        };
        let eased = self.curve.eval(u, frame_idx);
        (self.start_value + (self.end_value - self.start_value) * eased).clamp(0.0, 1.0)
    }

    pub(crate) fn spec_for_frame(&self, frame_idx: u32) -> EffectSpec {
        let t = self.param_for_frame(frame_idx);
        self.effect.spec_at(t, frame_idx)
    }
}

impl EditorApp {
    pub(crate) fn open_glitch_sweep_dialog(&mut self) {
        self.close_transient_dialogs();
        self.glitch_sweep.open = true;
    }

    pub(crate) fn show_glitch_sweep_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_sweep.open {
            return;
        }
        let max_preview = self.glitch_sweep.frame_count.saturating_sub(1);
        self.glitch_sweep.preview_frame = self.glitch_sweep.preview_frame.min(max_preview);
        let preview_spec = self
            .glitch_sweep
            .spec_for_frame(self.glitch_sweep.preview_frame);

        let (apply, close) = effect_dialog_frame(
            ctx,
            "Glitch Parameter Sweep (Animate)",
            "vpaint_glitch_sweep_dialog",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, preview_spec);
                ui.separator();
                crate::theme::note_slider(ui.ctx());

                ui.horizontal(|ui| {
                    ui.label("Effect");
                    egui::ComboBox::from_id_salt("glitch_sweep_effect")
                        .selected_text(self.glitch_sweep.effect.label())
                        .show_ui(ui, |ui| {
                            for eff in SweepEffect::ALL {
                                ui.selectable_value(&mut self.glitch_sweep.effect, eff, eff.label());
                            }
                        });
                });

                ui.horizontal(|ui| {
                    ui.label("Curve");
                    egui::ComboBox::from_id_salt("glitch_sweep_curve")
                        .selected_text(self.glitch_sweep.curve.label())
                        .show_ui(ui, |ui| {
                            for c in SweepCurve::ALL {
                                ui.selectable_value(&mut self.glitch_sweep.curve, c, c.label());
                            }
                        });
                });

                ui.add(
                    egui::Slider::new(&mut self.glitch_sweep.start_value, 0.0..=1.0)
                        .text("Start value"),
                );
                ui.add(
                    egui::Slider::new(&mut self.glitch_sweep.end_value, 0.0..=1.0)
                        .text("End value"),
                );
                ui.add(
                    egui::Slider::new(&mut self.glitch_sweep.frame_count, 4..=60)
                        .text("Frames"),
                );
                ui.add(
                    egui::Slider::new(&mut self.glitch_sweep.fps, 1..=60)
                        .text("FPS"),
                );
                let max_p = self.glitch_sweep.frame_count.saturating_sub(1);
                self.glitch_sweep.preview_frame = self.glitch_sweep.preview_frame.min(max_p);
                ui.add(
                    egui::Slider::new(&mut self.glitch_sweep.preview_frame, 0..=max_p)
                        .text("Preview frame"),
                );
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.glitch_sweep.replace_timeline,
                        true,
                        "Replace timeline",
                    );
                    ui.radio_value(
                        &mut self.glitch_sweep.replace_timeline,
                        false,
                        "Append to timeline",
                    );
                });
                ui.weak("Generates keyframes ready for GIF / APNG / WebP export.");

                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        let open = self.glitch_sweep.open;
                        self.glitch_sweep = GlitchSweepState {
                            open,
                            ..GlitchSweepState::default()
                        };
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );

        if apply {
            self.generate_glitch_sweep_frames();
            self.glitch_sweep.open = false;
        } else if close {
            self.glitch_sweep.open = false;
        }
    }

    fn generate_glitch_sweep_frames(&mut self) {
        self.discard_live_effect_preview();
        self.sync_animation_frame();
        let before_doc = self.doc.snapshot();
        let before_frames = self.animation_frames.clone();
        let before_index = self.animation_index;

        let count = self.glitch_sweep.frame_count.clamp(4, 60);
        let fps = self.glitch_sweep.fps.clamp(1, 60);
        let delay_ms = (1000 / fps).max(16);
        let base_doc = self.doc.clone();
        let selection = base_doc.selection().cloned();
        let effect_name = self.glitch_sweep.effect.label();

        let mut generated = Vec::with_capacity(count as usize);
        let mut cached_frames: Vec<(EffectSpec, vpaint_core::Surface)> = Vec::new();
        for i in 0..count {
            let spec = self.glitch_sweep.spec_for_frame(i);
            let mut frame_doc = base_doc.clone();
            {
                let layer = frame_doc.active_layer_mut();
                if let Some((_, cached)) = cached_frames.iter().find(|(s, _)| *s == spec) {
                    layer.surface = cached.clone();
                } else {
                    let result = if let Some((result, _)) =
                        self.compute_effect_surface_for(&layer.surface, &spec, selection.as_ref())
                    {
                        result
                    } else {
                        let effected = apply_effect(&layer.surface, &spec);
                        apply_masked(&layer.surface, &effected, selection.as_ref())
                    };
                    cached_frames.push((spec, result.clone()));
                    layer.surface = result;
                }
            }
            generated.push(AnimationFrame::new(frame_doc, delay_ms));
        }

        if self.glitch_sweep.replace_timeline {
            self.animation_frames = generated;
            self.animation_index = 0;
            if let Some(first) = self.animation_frames.first() {
                self.doc = first.document.clone();
            }
        } else {
            self.animation_frames.extend(generated);
        }

        self.animation_fps = fps;
        self.animation_looped = true;
        self.animation_playing = false;
        self.ensure_animation_frame_histories();
        self.animation_thumbs.clear();
        self.animation_thumbnails_dirty = true;
        self.clamp_animation_tags();
        self.show_timeline = true;
        self.dirty = true;
        self.thumbnails_dirty = true;
        self.gpu_dirty = true;
        self.record_timeline_transition(
            format!("Parameter Sweep: {effect_name} ({count} frames)"),
            before_doc,
            before_frames,
            before_index,
        );
        self.status = format!(
            "Generated {count} sweep frames for {effect_name} at {fps} FPS — press Shift+Space to preview or Export…"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::{Document, Rgba8, geom::Point};

    #[test]
    fn glitch_parameter_sweep_replace_and_append_are_undoable_and_redoable() {
        for replace_timeline in [true, false] {
            let mut doc = Document::new(8, 8);
            doc.active_layer_mut().surface.fill(Rgba8::opaque(40, 120, 200));
            let original_pixel = doc.active_layer().surface.get(Point::new(2, 2));

            let mut app = EditorApp::test_new(doc);
            assert_eq!(app.animation_frames.len(), 1);
            assert!(!app.history.can_undo());

            app.glitch_sweep.frame_count = 6;
            app.glitch_sweep.fps = 12;
            app.glitch_sweep.replace_timeline = replace_timeline;
            app.generate_glitch_sweep_frames();

            let expected_after = if replace_timeline { 6 } else { 7 };
            assert_eq!(app.animation_frames.len(), expected_after);
            assert!(app.history.can_undo());

            app.undo();
            assert_eq!(app.animation_frames.len(), 1);
            assert_eq!(app.animation_index, 0);
            assert_eq!(
                app.doc.active_layer().surface.get(Point::new(2, 2)),
                original_pixel
            );
            assert!(app.history.can_redo());

            app.redo();
            assert_eq!(app.animation_frames.len(), expected_after);

            // Simulate user previewing another frame (or pressing Play), making & undoing
            // a local edit on that frame (triggering prune_animation_history), then pressing
            // Ctrl+Z while still on that other frame.
            app.animation_playing = true;
            app.switch_animation_frame(3);
            app.record_before_labeled("Local edit on frame 3");
            app.doc
                .active_layer_mut()
                .surface
                .fill(Rgba8::opaque(255, 0, 0));
            app.undo(); // undoes local edit on frame 3 (must NOT prune frame 0's sweep tag!)
            assert_eq!(app.animation_frames.len(), expected_after);
            assert!(!app.animation_playing);

            app.undo(); // must reach back to frame 0's timeline transition and remove all sweep frames!
            assert_eq!(app.animation_frames.len(), 1);
            assert_eq!(app.animation_index, 0);
            assert_eq!(
                app.doc.active_layer().surface.get(Point::new(2, 2)),
                original_pixel
            );
        }
    }
}
