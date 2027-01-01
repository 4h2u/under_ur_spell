//! Live-preview dialogs for the 17 Glitch Art, Distort, and Dither effects.
//!
//! Every dialog follows the `Cyberpsychosis` pattern: live canvas + mini
//! preview, English labels, mode `ComboBox`es, `Randomize` seed helper where
//! applicable, curated presets, and Reset / Apply / Cancel buttons.

use eframe::egui;

use vpaint_core::EffectSpec;
use vpaint_core::glitch_art_effects::*;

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

fn combo_row(ui: &mut egui::Ui, label: &str, id: &str, value: &mut u32, items: &[&str]) {
    ui.horizontal(|ui| {
        ui.label(label);
        let cur = (*value as usize).min(items.len().saturating_sub(1));
        egui::ComboBox::from_id_salt(id)
            .selected_text(items[cur])
            .show_ui(ui, |ui| {
                for (idx, lbl) in items.iter().enumerate() {
                    ui.selectable_value(value, idx as u32, *lbl);
                }
            });
    });
}

// ============================================================================
// Parameter structs
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DatabendParams {
    pub(crate) mode: u32,
    pub(crate) amount: f32,
    pub(crate) chunk_size: u32,
    pub(crate) corrupt_rate: f32,
    pub(crate) seed: u32,
}

impl Default for DatabendParams {
    fn default() -> Self {
        Self {
            mode: DATABEND_DEFAULT_MODE,
            amount: DATABEND_DEFAULT_AMOUNT,
            chunk_size: DATABEND_DEFAULT_CHUNK,
            corrupt_rate: DATABEND_DEFAULT_CORRUPT_RATE,
            seed: DATABEND_DEFAULT_SEED,
        }
    }
}

impl DatabendParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001 || self.corrupt_rate <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::Databend {
            mode: self.mode,
            amount: self.amount,
            chunk_size: self.chunk_size,
            corrupt_rate: self.corrupt_rate,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct JpegCrushParams {
    pub(crate) quality: u32,
    pub(crate) chroma_sub: u32,
    pub(crate) table_corrupt: f32,
    pub(crate) passes: u32,
    pub(crate) seed: u32,
}

impl Default for JpegCrushParams {
    fn default() -> Self {
        Self {
            quality: JPEG_CRUSH_DEFAULT_QUALITY,
            chroma_sub: JPEG_CRUSH_DEFAULT_CHROMA_SUB,
            table_corrupt: JPEG_CRUSH_DEFAULT_TABLE_CORRUPT,
            passes: JPEG_CRUSH_DEFAULT_PASSES,
            seed: JPEG_CRUSH_DEFAULT_SEED,
        }
    }
}

impl JpegCrushParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.quality >= 100 && self.chroma_sub == 0 && self.table_corrupt <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::JpegCrush {
            quality: self.quality,
            chroma_sub: self.chroma_sub,
            table_corrupt: self.table_corrupt,
            passes: self.passes,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DatamoshParams {
    pub(crate) block_size: u32,
    pub(crate) strength: f32,
    pub(crate) mode: u32,
    pub(crate) angle_deg: f32,
    pub(crate) iterations: u32,
    pub(crate) seed: u32,
}

impl Default for DatamoshParams {
    fn default() -> Self {
        Self {
            block_size: DATAMOSH_DEFAULT_BLOCK,
            strength: DATAMOSH_DEFAULT_STRENGTH,
            mode: DATAMOSH_DEFAULT_MODE,
            angle_deg: DATAMOSH_DEFAULT_ANGLE,
            iterations: DATAMOSH_DEFAULT_ITERATIONS,
            seed: DATAMOSH_DEFAULT_SEED,
        }
    }
}

impl DatamoshParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.strength <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::Datamosh {
            block_size: self.block_size,
            strength: self.strength,
            mode: self.mode,
            angle_deg: self.angle_deg,
            iterations: self.iterations,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SlitScanParams {
    pub(crate) axis: u32,
    pub(crate) position: f32,
    pub(crate) stretch_side: u32,
    pub(crate) wobble: f32,
    pub(crate) frequency: f32,
    pub(crate) amount: f32,
}

impl Default for SlitScanParams {
    fn default() -> Self {
        Self {
            axis: SLIT_SCAN_DEFAULT_AXIS,
            position: SLIT_SCAN_DEFAULT_POSITION,
            stretch_side: SLIT_SCAN_DEFAULT_SIDE,
            wobble: SLIT_SCAN_DEFAULT_WOBBLE,
            frequency: SLIT_SCAN_DEFAULT_FREQ,
            amount: SLIT_SCAN_DEFAULT_AMOUNT,
        }
    }
}

impl SlitScanParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::SlitScan {
            axis: self.axis,
            position: self.position,
            stretch_side: self.stretch_side,
            wobble: self.wobble,
            frequency: self.frequency,
            amount: self.amount,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CrtPhosphorParams {
    pub(crate) mask_type: u32,
    pub(crate) curvature: f32,
    pub(crate) scanline: f32,
    pub(crate) phosphor_scale: u32,
    pub(crate) bloom: f32,
    pub(crate) v_hold: f32,
    pub(crate) amount: f32,
}

impl Default for CrtPhosphorParams {
    fn default() -> Self {
        Self {
            mask_type: CRT_DEFAULT_MASK_TYPE,
            curvature: CRT_DEFAULT_CURVATURE,
            scanline: CRT_DEFAULT_SCANLINE,
            phosphor_scale: CRT_DEFAULT_PHOSPHOR_SCALE,
            bloom: CRT_DEFAULT_BLOOM,
            v_hold: CRT_DEFAULT_V_HOLD,
            amount: CRT_DEFAULT_AMOUNT,
        }
    }
}

impl CrtPhosphorParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::CrtPhosphor {
            mask_type: self.mask_type,
            curvature: self.curvature,
            scanline: self.scanline,
            phosphor_scale: self.phosphor_scale,
            bloom: self.bloom,
            v_hold: self.v_hold,
            amount: self.amount,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InterlaceTearParams {
    pub(crate) shift: i32,
    pub(crate) field_height: u32,
    pub(crate) chroma_offset: f32,
    pub(crate) jitter: f32,
    pub(crate) vertical: bool,
    pub(crate) seed: u32,
}

impl Default for InterlaceTearParams {
    fn default() -> Self {
        Self {
            shift: INTERLACE_DEFAULT_SHIFT,
            field_height: INTERLACE_DEFAULT_FIELD_H,
            chroma_offset: INTERLACE_DEFAULT_CHROMA_OFFSET,
            jitter: INTERLACE_DEFAULT_JITTER,
            vertical: INTERLACE_DEFAULT_VERTICAL,
            seed: INTERLACE_DEFAULT_SEED,
        }
    }
}

impl InterlaceTearParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.shift == 0 && self.jitter <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::InterlaceTear {
            shift: self.shift,
            field_height: self.field_height,
            chroma_offset: self.chroma_offset,
            jitter: self.jitter,
            vertical: self.vertical,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NtscPhaseParams {
    pub(crate) phase_shift: f32,
    pub(crate) crosstalk: f32,
    pub(crate) chroma_blur: u32,
    pub(crate) line_jitter: f32,
    pub(crate) amount: f32,
    pub(crate) seed: u32,
}

impl Default for NtscPhaseParams {
    fn default() -> Self {
        Self {
            phase_shift: NTSC_DEFAULT_PHASE_SHIFT,
            crosstalk: NTSC_DEFAULT_CROSSTALK,
            chroma_blur: NTSC_DEFAULT_CHROMA_BLUR,
            line_jitter: NTSC_DEFAULT_LINE_JITTER,
            amount: NTSC_DEFAULT_AMOUNT,
            seed: NTSC_DEFAULT_SEED,
        }
    }
}

impl NtscPhaseParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::NtscPhase {
            phase_shift: self.phase_shift,
            crosstalk: self.crosstalk,
            chroma_blur: self.chroma_blur,
            line_jitter: self.line_jitter,
            amount: self.amount,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DomainWarpParams {
    pub(crate) strength: f32,
    pub(crate) scale: f32,
    pub(crate) octaves: u32,
    pub(crate) warp_depth: u32,
    pub(crate) curl: bool,
    pub(crate) seed: u32,
}

impl Default for DomainWarpParams {
    fn default() -> Self {
        Self {
            strength: DOMAIN_WARP_DEFAULT_STRENGTH,
            scale: DOMAIN_WARP_DEFAULT_SCALE,
            octaves: DOMAIN_WARP_DEFAULT_OCTAVES,
            warp_depth: DOMAIN_WARP_DEFAULT_DEPTH,
            curl: DOMAIN_WARP_DEFAULT_CURL,
            seed: DOMAIN_WARP_DEFAULT_SEED,
        }
    }
}

impl DomainWarpParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.strength <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::DomainWarp {
            strength: self.strength,
            scale: self.scale,
            octaves: self.octaves,
            warp_depth: self.warp_depth,
            curl: self.curl,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShatterGlassParams {
    pub(crate) cell_size: u32,
    pub(crate) scatter: f32,
    pub(crate) rotation: f32,
    pub(crate) refraction: f32,
    pub(crate) edge_highlight: f32,
    pub(crate) seed: u32,
}

impl Default for ShatterGlassParams {
    fn default() -> Self {
        Self {
            cell_size: SHATTER_DEFAULT_CELL,
            scatter: SHATTER_DEFAULT_SCATTER,
            rotation: SHATTER_DEFAULT_ROTATION,
            refraction: SHATTER_DEFAULT_REFRACTION,
            edge_highlight: SHATTER_DEFAULT_EDGE_HIGHLIGHT,
            seed: SHATTER_DEFAULT_SEED,
        }
    }
}

impl ShatterGlassParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.scatter <= 0.001
            && self.rotation <= 0.001
            && self.refraction <= 0.001
            && self.edge_highlight <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::ShatterGlass {
            cell_size: self.cell_size,
            scatter: self.scatter,
            rotation: self.rotation,
            refraction: self.refraction,
            edge_highlight: self.edge_highlight,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PixelMeltParams {
    pub(crate) amount: f32,
    pub(crate) threshold: f32,
    pub(crate) column_width: u32,
    pub(crate) angle_deg: f32,
    pub(crate) melt_dark: bool,
    pub(crate) seed: u32,
}

impl Default for PixelMeltParams {
    fn default() -> Self {
        Self {
            amount: PIXEL_MELT_DEFAULT_AMOUNT,
            threshold: PIXEL_MELT_DEFAULT_THRESHOLD,
            column_width: PIXEL_MELT_DEFAULT_COL_WIDTH,
            angle_deg: PIXEL_MELT_DEFAULT_ANGLE,
            melt_dark: PIXEL_MELT_DEFAULT_MELT_DARK,
            seed: PIXEL_MELT_DEFAULT_SEED,
        }
    }
}

impl PixelMeltParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::PixelMelt {
            amount: self.amount,
            threshold: self.threshold,
            column_width: self.column_width,
            angle_deg: self.angle_deg,
            melt_dark: self.melt_dark,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DrosteParams {
    pub(crate) inner_radius: f32,
    pub(crate) outer_radius: f32,
    pub(crate) strands: i32,
    pub(crate) zoom: f32,
    pub(crate) twist: f32,
    pub(crate) amount: f32,
}

impl Default for DrosteParams {
    fn default() -> Self {
        Self {
            inner_radius: DROSTE_DEFAULT_INNER,
            outer_radius: DROSTE_DEFAULT_OUTER,
            strands: DROSTE_DEFAULT_STRANDS,
            zoom: DROSTE_DEFAULT_ZOOM,
            twist: DROSTE_DEFAULT_TWIST,
            amount: DROSTE_DEFAULT_AMOUNT,
        }
    }
}

impl DrosteParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::Droste {
            inner_radius: self.inner_radius,
            outer_radius: self.outer_radius,
            strands: self.strands,
            zoom: self.zoom,
            twist: self.twist,
            amount: self.amount,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RollingShutterParams {
    pub(crate) skew: f32,
    pub(crate) wobble: f32,
    pub(crate) frequency: f32,
    pub(crate) phase: f32,
    pub(crate) vertical: bool,
    pub(crate) wrap: bool,
}

impl Default for RollingShutterParams {
    fn default() -> Self {
        Self {
            skew: ROLLING_SHUTTER_DEFAULT_SKEW,
            wobble: ROLLING_SHUTTER_DEFAULT_WOBBLE,
            frequency: ROLLING_SHUTTER_DEFAULT_FREQ,
            phase: ROLLING_SHUTTER_DEFAULT_PHASE,
            vertical: ROLLING_SHUTTER_DEFAULT_VERTICAL,
            wrap: ROLLING_SHUTTER_DEFAULT_WRAP,
        }
    }
}

impl RollingShutterParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.skew.abs() <= 0.001 && self.wobble <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::RollingShutter {
            skew: self.skew,
            wobble: self.wobble,
            frequency: self.frequency,
            phase: self.phase,
            vertical: self.vertical,
            wrap: self.wrap,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RiemersmaDitherParams {
    pub(crate) levels: u32,
    pub(crate) queue_size: u32,
    pub(crate) decay: f32,
    pub(crate) color: bool,
    pub(crate) amount: f32,
}

impl Default for RiemersmaDitherParams {
    fn default() -> Self {
        Self {
            levels: RIEMERSMA_DEFAULT_LEVELS,
            queue_size: RIEMERSMA_DEFAULT_QUEUE,
            decay: RIEMERSMA_DEFAULT_DECAY,
            color: RIEMERSMA_DEFAULT_COLOR,
            amount: RIEMERSMA_DEFAULT_AMOUNT,
        }
    }
}

impl RiemersmaDitherParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::RiemersmaDither {
            levels: self.levels,
            queue_size: self.queue_size,
            decay: self.decay,
            color: self.color,
            amount: self.amount,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClusteredDotParams {
    pub(crate) mode: u32,
    pub(crate) scale: u32,
    pub(crate) angle_deg: f32,
    pub(crate) misregister: f32,
    pub(crate) amount: f32,
}

impl Default for ClusteredDotParams {
    fn default() -> Self {
        Self {
            mode: CLUSTERED_DEFAULT_MODE,
            scale: CLUSTERED_DEFAULT_SCALE,
            angle_deg: CLUSTERED_DEFAULT_ANGLE,
            misregister: CLUSTERED_DEFAULT_MISREGISTER,
            amount: CLUSTERED_DEFAULT_AMOUNT,
        }
    }
}

impl ClusteredDotParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::ClusteredDot {
            mode: self.mode,
            scale: self.scale,
            angle_deg: self.angle_deg,
            misregister: self.misregister,
            amount: self.amount,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineModDitherParams {
    pub(crate) style: u32,
    pub(crate) spacing: u32,
    pub(crate) angle_deg: f32,
    pub(crate) contrast: f32,
    pub(crate) color: bool,
    pub(crate) amount: f32,
}

impl Default for LineModDitherParams {
    fn default() -> Self {
        Self {
            style: LINE_MOD_DEFAULT_STYLE,
            spacing: LINE_MOD_DEFAULT_SPACING,
            angle_deg: LINE_MOD_DEFAULT_ANGLE,
            contrast: LINE_MOD_DEFAULT_CONTRAST,
            color: LINE_MOD_DEFAULT_COLOR,
            amount: LINE_MOD_DEFAULT_AMOUNT,
        }
    }
}

impl LineModDitherParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::LineModDither {
            style: self.style,
            spacing: self.spacing,
            angle_deg: self.angle_deg,
            contrast: self.contrast,
            color: self.color,
            amount: self.amount,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlitchDitherParams {
    pub(crate) levels: u32,
    pub(crate) block_jitter: f32,
    pub(crate) channel_offset: i32,
    pub(crate) bitplane_drop: u32,
    pub(crate) amount: f32,
    pub(crate) seed: u32,
}

impl Default for GlitchDitherParams {
    fn default() -> Self {
        Self {
            levels: GLITCH_DITHER_DEFAULT_LEVELS,
            block_jitter: GLITCH_DITHER_DEFAULT_BLOCK_JITTER,
            channel_offset: GLITCH_DITHER_DEFAULT_CHANNEL_OFFSET,
            bitplane_drop: GLITCH_DITHER_DEFAULT_BITPLANE_DROP,
            amount: GLITCH_DITHER_DEFAULT_AMOUNT,
            seed: GLITCH_DITHER_DEFAULT_SEED,
        }
    }
}

impl GlitchDitherParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::GlitchDither {
            levels: self.levels,
            block_jitter: self.block_jitter,
            channel_offset: self.channel_offset,
            bitplane_drop: self.bitplane_drop,
            amount: self.amount,
            seed: self.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ErrorDiffuseDitherParams {
    pub(crate) kernel: u32,
    pub(crate) levels: u32,
    pub(crate) serpentine: bool,
    pub(crate) color: bool,
    pub(crate) amount: f32,
}

impl Default for ErrorDiffuseDitherParams {
    fn default() -> Self {
        Self {
            kernel: ERROR_DIFFUSE_DEFAULT_KERNEL,
            levels: ERROR_DIFFUSE_DEFAULT_LEVELS,
            serpentine: ERROR_DIFFUSE_DEFAULT_SERPENTINE,
            color: ERROR_DIFFUSE_DEFAULT_COLOR,
            amount: ERROR_DIFFUSE_DEFAULT_AMOUNT,
        }
    }
}

impl ErrorDiffuseDitherParams {
    pub(crate) fn is_noop(&self) -> bool {
        self.amount <= 0.001
    }
    pub(crate) fn into_spec(self) -> EffectSpec {
        EffectSpec::ErrorDiffuseDither {
            kernel: self.kernel,
            levels: self.levels,
            serpentine: self.serpentine,
            color: self.color,
            amount: self.amount,
        }
    }
}

// ============================================================================
// Dialog state container
// ============================================================================

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GlitchArtDialogs {
    pub(crate) show_databend: bool,
    pub(crate) databend: DatabendParams,
    pub(crate) show_jpeg_crush: bool,
    pub(crate) jpeg_crush: JpegCrushParams,
    pub(crate) show_datamosh: bool,
    pub(crate) datamosh: DatamoshParams,
    pub(crate) show_slit_scan: bool,
    pub(crate) slit_scan: SlitScanParams,
    pub(crate) show_crt_phosphor: bool,
    pub(crate) crt_phosphor: CrtPhosphorParams,
    pub(crate) show_interlace_tear: bool,
    pub(crate) interlace_tear: InterlaceTearParams,
    pub(crate) show_ntsc_phase: bool,
    pub(crate) ntsc_phase: NtscPhaseParams,
    pub(crate) show_domain_warp: bool,
    pub(crate) domain_warp: DomainWarpParams,
    pub(crate) show_shatter_glass: bool,
    pub(crate) shatter_glass: ShatterGlassParams,
    pub(crate) show_pixel_melt: bool,
    pub(crate) pixel_melt: PixelMeltParams,
    pub(crate) show_droste: bool,
    pub(crate) droste: DrosteParams,
    pub(crate) show_rolling_shutter: bool,
    pub(crate) rolling_shutter: RollingShutterParams,
    pub(crate) show_riemersma_dither: bool,
    pub(crate) riemersma_dither: RiemersmaDitherParams,
    pub(crate) show_clustered_dot: bool,
    pub(crate) clustered_dot: ClusteredDotParams,
    pub(crate) show_line_mod_dither: bool,
    pub(crate) line_mod_dither: LineModDitherParams,
    pub(crate) show_glitch_dither: bool,
    pub(crate) glitch_dither: GlitchDitherParams,
    pub(crate) show_error_diffuse_dither: bool,
    pub(crate) error_diffuse_dither: ErrorDiffuseDitherParams,
}

impl GlitchArtDialogs {
    pub(crate) fn any_open(&self) -> bool {
        self.show_databend
            || self.show_jpeg_crush
            || self.show_datamosh
            || self.show_slit_scan
            || self.show_crt_phosphor
            || self.show_interlace_tear
            || self.show_ntsc_phase
            || self.show_domain_warp
            || self.show_shatter_glass
            || self.show_pixel_melt
            || self.show_droste
            || self.show_rolling_shutter
            || self.show_riemersma_dither
            || self.show_clustered_dot
            || self.show_line_mod_dither
            || self.show_glitch_dither
            || self.show_error_diffuse_dither
    }

    pub(crate) fn close_all(&mut self) {
        self.show_databend = false;
        self.show_jpeg_crush = false;
        self.show_datamosh = false;
        self.show_slit_scan = false;
        self.show_crt_phosphor = false;
        self.show_interlace_tear = false;
        self.show_ntsc_phase = false;
        self.show_domain_warp = false;
        self.show_shatter_glass = false;
        self.show_pixel_melt = false;
        self.show_droste = false;
        self.show_rolling_shutter = false;
        self.show_riemersma_dither = false;
        self.show_clustered_dot = false;
        self.show_line_mod_dither = false;
        self.show_glitch_dither = false;
        self.show_error_diffuse_dither = false;
    }
}

// ============================================================================
// EditorApp openers & windows
// ============================================================================

impl EditorApp {
    pub(crate) fn open_databend_dialog(&mut self) {
        self.glitch_art_dialogs.databend = DatabendParams::default();
        self.glitch_art_dialogs.show_databend = true;
    }
    pub(crate) fn open_jpeg_crush_dialog(&mut self) {
        self.glitch_art_dialogs.jpeg_crush = JpegCrushParams::default();
        self.glitch_art_dialogs.show_jpeg_crush = true;
    }
    pub(crate) fn open_datamosh_dialog(&mut self) {
        self.glitch_art_dialogs.datamosh = DatamoshParams::default();
        self.glitch_art_dialogs.show_datamosh = true;
    }
    pub(crate) fn open_slit_scan_dialog(&mut self) {
        self.glitch_art_dialogs.slit_scan = SlitScanParams::default();
        self.glitch_art_dialogs.show_slit_scan = true;
    }
    pub(crate) fn open_crt_phosphor_dialog(&mut self) {
        self.glitch_art_dialogs.crt_phosphor = CrtPhosphorParams::default();
        self.glitch_art_dialogs.show_crt_phosphor = true;
    }
    pub(crate) fn open_interlace_tear_dialog(&mut self) {
        self.glitch_art_dialogs.interlace_tear = InterlaceTearParams::default();
        self.glitch_art_dialogs.show_interlace_tear = true;
    }
    pub(crate) fn open_ntsc_phase_dialog(&mut self) {
        self.glitch_art_dialogs.ntsc_phase = NtscPhaseParams::default();
        self.glitch_art_dialogs.show_ntsc_phase = true;
    }
    pub(crate) fn open_domain_warp_dialog(&mut self) {
        self.glitch_art_dialogs.domain_warp = DomainWarpParams::default();
        self.glitch_art_dialogs.show_domain_warp = true;
    }
    pub(crate) fn open_shatter_glass_dialog(&mut self) {
        self.glitch_art_dialogs.shatter_glass = ShatterGlassParams::default();
        self.glitch_art_dialogs.show_shatter_glass = true;
    }
    pub(crate) fn open_pixel_melt_dialog(&mut self) {
        self.glitch_art_dialogs.pixel_melt = PixelMeltParams::default();
        self.glitch_art_dialogs.show_pixel_melt = true;
    }
    pub(crate) fn open_droste_dialog(&mut self) {
        self.glitch_art_dialogs.droste = DrosteParams::default();
        self.glitch_art_dialogs.show_droste = true;
    }
    pub(crate) fn open_rolling_shutter_dialog(&mut self) {
        self.glitch_art_dialogs.rolling_shutter = RollingShutterParams::default();
        self.glitch_art_dialogs.show_rolling_shutter = true;
    }
    pub(crate) fn open_riemersma_dither_dialog(&mut self) {
        self.glitch_art_dialogs.riemersma_dither = RiemersmaDitherParams::default();
        self.glitch_art_dialogs.show_riemersma_dither = true;
    }
    pub(crate) fn open_clustered_dot_dialog(&mut self) {
        self.glitch_art_dialogs.clustered_dot = ClusteredDotParams::default();
        self.glitch_art_dialogs.show_clustered_dot = true;
    }
    pub(crate) fn open_line_mod_dither_dialog(&mut self) {
        self.glitch_art_dialogs.line_mod_dither = LineModDitherParams::default();
        self.glitch_art_dialogs.show_line_mod_dither = true;
    }
    pub(crate) fn open_glitch_dither_dialog(&mut self) {
        self.glitch_art_dialogs.glitch_dither = GlitchDitherParams::default();
        self.glitch_art_dialogs.show_glitch_dither = true;
    }
    pub(crate) fn open_error_diffuse_dither_dialog(&mut self) {
        self.glitch_art_dialogs.error_diffuse_dither = ErrorDiffuseDitherParams::default();
        self.glitch_art_dialogs.show_error_diffuse_dither = true;
    }

    pub(crate) fn show_glitch_art_dialogs(&mut self, ctx: &egui::Context) {
        self.show_databend_window(ctx);
        self.show_jpeg_crush_window(ctx);
        self.show_datamosh_window(ctx);
        self.show_slit_scan_window(ctx);
        self.show_crt_phosphor_window(ctx);
        self.show_interlace_tear_window(ctx);
        self.show_ntsc_phase_window(ctx);
        self.show_domain_warp_window(ctx);
        self.show_shatter_glass_window(ctx);
        self.show_pixel_melt_window(ctx);
        self.show_droste_window(ctx);
        self.show_rolling_shutter_window(ctx);
        self.show_riemersma_dither_window(ctx);
        self.show_clustered_dot_window(ctx);
        self.show_line_mod_dither_window(ctx);
        self.show_glitch_dither_window(ctx);
        self.show_error_diffuse_dither_window(ctx);
    }

    fn show_databend_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_databend {
            return;
        }
        let (apply, close) = effect_dialog_frame(ctx, "Databend", "vpaint_effect_databend", |ui| {
            self.effect_layer_caption(ui);
            self.effect_preview_section(ui, self.glitch_art_dialogs.databend.into_spec());
            ui.separator();
            crate::theme::note_slider(ui.ctx());
            combo_row(
                ui,
                "Mode",
                "databend_mode",
                &mut self.glitch_art_dialogs.databend.mode,
                &[
                    "Byte Shift",
                    "Bit Flip",
                    "Echo Reverb",
                    "Phaser Crush",
                    "Row Sync Tear",
                ],
            );
            ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.databend.amount, 0.0..=1.0).text("Amount"));
            ui.add(
                egui::Slider::new(
                    &mut self.glitch_art_dialogs.databend.chunk_size,
                    DATABEND_MIN_CHUNK..=DATABEND_MAX_CHUNK,
                )
                .text("Chunk size"),
            );
            ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.databend.corrupt_rate, 0.0..=1.0).text("Corrupt rate"));
            seed_row(ui, &mut self.glitch_art_dialogs.databend.seed);
            ui.horizontal_wrapped(|ui| {
                if crate::theme::button(ui, "Subtle").clicked() {
                    self.glitch_art_dialogs.databend = DatabendParams {
                        amount: 0.28,
                        corrupt_rate: 0.22,
                        chunk_size: 48,
                        ..self.glitch_art_dialogs.databend
                    };
                }
                if crate::theme::button(ui, "Echo Melt").clicked() {
                    self.glitch_art_dialogs.databend = DatabendParams {
                        mode: 2,
                        amount: 0.72,
                        chunk_size: 24,
                        corrupt_rate: 0.58,
                        seed: self.glitch_art_dialogs.databend.seed,
                    };
                }
                if crate::theme::button(ui, "Destroy").clicked() {
                    self.glitch_art_dialogs.databend = DatabendParams {
                        amount: 0.95,
                        corrupt_rate: 0.85,
                        chunk_size: 16,
                        ..self.glitch_art_dialogs.databend
                    };
                }
            });
            match effect_dialog_buttons(ui) {
                EffectDialogClick::Reset => {
                    self.glitch_art_dialogs.databend = DatabendParams::default();
                    (false, false)
                }
                EffectDialogClick::Apply => (true, false),
                EffectDialogClick::Cancel => (false, true),
                EffectDialogClick::None => (false, false),
            }
        });
        if apply && !self.glitch_art_dialogs.databend.is_noop() {
            let spec = self.glitch_art_dialogs.databend.into_spec();
            self.glitch_art_dialogs.show_databend = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_databend = false;
        }
    }

    fn show_jpeg_crush_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_jpeg_crush {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "JPEG Crush", "vpaint_effect_jpeg_crush", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.jpeg_crush.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.jpeg_crush.quality,
                        JPEG_CRUSH_MIN_QUALITY..=JPEG_CRUSH_MAX_QUALITY,
                    )
                    .text("Quality"),
                );
                combo_row(
                    ui,
                    "Chroma sub",
                    "jpeg_crush_chroma",
                    &mut self.glitch_art_dialogs.jpeg_crush.chroma_sub,
                    &["4:4:4", "4:2:2", "4:2:0", "4:1:0 Extreme"],
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.jpeg_crush.table_corrupt, 0.0..=1.0).text("Table corrupt"));
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.jpeg_crush.passes,
                        JPEG_CRUSH_MIN_PASSES..=JPEG_CRUSH_MAX_PASSES,
                    )
                    .text("Passes"),
                );
                seed_row(ui, &mut self.glitch_art_dialogs.jpeg_crush.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "2008 Meme").clicked() {
                        self.glitch_art_dialogs.jpeg_crush = JpegCrushParams {
                            quality: 18,
                            chroma_sub: 2,
                            table_corrupt: 0.0,
                            passes: 3,
                            seed: self.glitch_art_dialogs.jpeg_crush.seed,
                        };
                    }
                    if crate::theme::button(ui, "Deep Fried").clicked() {
                        self.glitch_art_dialogs.jpeg_crush = JpegCrushParams {
                            quality: 3,
                            chroma_sub: 3,
                            table_corrupt: 0.72,
                            passes: 5,
                            seed: self.glitch_art_dialogs.jpeg_crush.seed,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.jpeg_crush = JpegCrushParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.glitch_art_dialogs.jpeg_crush.is_noop() {
            let spec = self.glitch_art_dialogs.jpeg_crush.into_spec();
            self.glitch_art_dialogs.show_jpeg_crush = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_jpeg_crush = false;
        }
    }

    fn show_datamosh_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_datamosh {
            return;
        }
        let (apply, close) = effect_dialog_frame(ctx, "Datamosh", "vpaint_effect_datamosh", |ui| {
            self.effect_layer_caption(ui);
            self.effect_preview_section(ui, self.glitch_art_dialogs.datamosh.into_spec());
            ui.separator();
            crate::theme::note_slider(ui.ctx());
            combo_row(
                ui,
                "Mode",
                "datamosh_mode",
                &mut self.glitch_art_dialogs.datamosh.mode,
                &["Edge Flow", "Directional Drift", "Radial Melt", "Chaos Vectors"],
            );
            ui.add(
                egui::Slider::new(
                    &mut self.glitch_art_dialogs.datamosh.block_size,
                    DATAMOSH_MIN_BLOCK..=DATAMOSH_MAX_BLOCK,
                )
                .text("Block size")
                .suffix(" px"),
            );
            ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.datamosh.strength, 0.0..=1.0).text("Strength"));
            ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.datamosh.angle_deg, -180.0..=180.0).text("Angle").suffix("°"));
            ui.add(
                egui::Slider::new(
                    &mut self.glitch_art_dialogs.datamosh.iterations,
                    DATAMOSH_MIN_ITERATIONS..=DATAMOSH_MAX_ITERATIONS,
                )
                .text("Iterations"),
            );
            seed_row(ui, &mut self.glitch_art_dialogs.datamosh.seed);
            ui.horizontal_wrapped(|ui| {
                if crate::theme::button(ui, "Subtle").clicked() {
                    self.glitch_art_dialogs.datamosh = DatamoshParams {
                        strength: 0.35,
                        iterations: 3,
                        ..self.glitch_art_dialogs.datamosh
                    };
                }
                if crate::theme::button(ui, "Heavy Melt").clicked() {
                    self.glitch_art_dialogs.datamosh = DatamoshParams {
                        strength: 0.92,
                        iterations: 10,
                        block_size: 20,
                        ..self.glitch_art_dialogs.datamosh
                    };
                }
            });
            match effect_dialog_buttons(ui) {
                EffectDialogClick::Reset => {
                    self.glitch_art_dialogs.datamosh = DatamoshParams::default();
                    (false, false)
                }
                EffectDialogClick::Apply => (true, false),
                EffectDialogClick::Cancel => (false, true),
                EffectDialogClick::None => (false, false),
            }
        });
        if apply && !self.glitch_art_dialogs.datamosh.is_noop() {
            let spec = self.glitch_art_dialogs.datamosh.into_spec();
            self.glitch_art_dialogs.show_datamosh = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_datamosh = false;
        }
    }

    fn show_slit_scan_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_slit_scan {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Slit-Scan Stretch", "vpaint_effect_slit_scan", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.slit_scan.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                combo_row(
                    ui,
                    "Axis",
                    "slit_scan_axis",
                    &mut self.glitch_art_dialogs.slit_scan.axis,
                    &["Horizontal", "Vertical", "Radial"],
                );
                combo_row(
                    ui,
                    "Stretch side",
                    "slit_scan_side",
                    &mut self.glitch_art_dialogs.slit_scan.stretch_side,
                    &["After", "Before", "Mirror Both"],
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.slit_scan.position, 0.0..=1.0).text("Position"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.slit_scan.wobble, 0.0..=1.0).text("Wobble"));
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.slit_scan.frequency,
                        SLIT_SCAN_MIN_FREQ..=SLIT_SCAN_MAX_FREQ,
                    )
                    .text("Frequency"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.slit_scan.amount, 0.0..=1.0).text("Amount"));
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.slit_scan = SlitScanParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.glitch_art_dialogs.slit_scan.is_noop() {
            let spec = self.glitch_art_dialogs.slit_scan.into_spec();
            self.glitch_art_dialogs.show_slit_scan = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_slit_scan = false;
        }
    }

    fn show_crt_phosphor_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_crt_phosphor {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "CRT Phosphor", "vpaint_effect_crt_phosphor", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.crt_phosphor.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                combo_row(
                    ui,
                    "Mask",
                    "crt_mask_type",
                    &mut self.glitch_art_dialogs.crt_phosphor.mask_type,
                    &["Aperture Grille", "Shadow Mask", "Slot Mask"],
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.crt_phosphor.curvature, 0.0..=1.0).text("Curvature"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.crt_phosphor.scanline, 0.0..=1.0).text("Scanline"));
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.crt_phosphor.phosphor_scale,
                        CRT_MIN_PHOSPHOR_SCALE..=CRT_MAX_PHOSPHOR_SCALE,
                    )
                    .text("Phosphor scale"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.crt_phosphor.bloom, 0.0..=1.0).text("Bloom"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.crt_phosphor.v_hold, -1.0..=1.0).text("V-Hold drift"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.crt_phosphor.amount, 0.0..=1.0).text("Amount"));
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Trinitron").clicked() {
                        self.glitch_art_dialogs.crt_phosphor = CrtPhosphorParams {
                            mask_type: 0,
                            curvature: 0.18,
                            scanline: 0.55,
                            phosphor_scale: 2,
                            bloom: 0.40,
                            v_hold: 0.0,
                            amount: 1.0,
                        };
                    }
                    if crate::theme::button(ui, "Arcade Tube").clicked() {
                        self.glitch_art_dialogs.crt_phosphor = CrtPhosphorParams {
                            mask_type: 2,
                            curvature: 0.52,
                            scanline: 0.72,
                            phosphor_scale: 3,
                            bloom: 0.60,
                            v_hold: 0.0,
                            amount: 1.0,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.crt_phosphor = CrtPhosphorParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.glitch_art_dialogs.crt_phosphor.is_noop() {
            let spec = self.glitch_art_dialogs.crt_phosphor.into_spec();
            self.glitch_art_dialogs.show_crt_phosphor = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_crt_phosphor = false;
        }
    }

    fn show_interlace_tear_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_interlace_tear {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Interlace Tear",
            "vpaint_effect_interlace_tear",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.interlace_tear.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.interlace_tear.shift,
                        -INTERLACE_MAX_SHIFT..=INTERLACE_MAX_SHIFT,
                    )
                    .text("Field shift")
                    .suffix(" px"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.interlace_tear.field_height,
                        INTERLACE_MIN_FIELD_H..=INTERLACE_MAX_FIELD_H,
                    )
                    .text("Field height")
                    .suffix(" px"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.interlace_tear.chroma_offset, 0.0..=1.0).text("Chroma phase"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.interlace_tear.jitter, 0.0..=1.0).text("Jitter"));
                ui.checkbox(&mut self.glitch_art_dialogs.interlace_tear.vertical, "Vertical fields");
                seed_row(ui, &mut self.glitch_art_dialogs.interlace_tear.seed);
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.interlace_tear = InterlaceTearParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.glitch_art_dialogs.interlace_tear.is_noop() {
            let spec = self.glitch_art_dialogs.interlace_tear.into_spec();
            self.glitch_art_dialogs.show_interlace_tear = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_interlace_tear = false;
        }
    }

    fn show_ntsc_phase_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_ntsc_phase {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "NTSC Phase Glitch", "vpaint_effect_ntsc_phase", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.ntsc_phase.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.ntsc_phase.phase_shift, -180.0..=180.0).text("Phase shift").suffix("°"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.ntsc_phase.crosstalk, 0.0..=1.0).text("Rainbow crosstalk"));
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.ntsc_phase.chroma_blur,
                        0..=NTSC_MAX_CHROMA_BLUR,
                    )
                    .text("Chroma blur")
                    .suffix(" px"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.ntsc_phase.line_jitter, 0.0..=1.0).text("Line jitter"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.ntsc_phase.amount, 0.0..=1.0).text("Amount"));
                seed_row(ui, &mut self.glitch_art_dialogs.ntsc_phase.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "VHS Rainbow").clicked() {
                        self.glitch_art_dialogs.ntsc_phase = NtscPhaseParams {
                            phase_shift: 22.0,
                            crosstalk: 0.90,
                            chroma_blur: 6,
                            line_jitter: 0.25,
                            amount: 0.95,
                            seed: self.glitch_art_dialogs.ntsc_phase.seed,
                        };
                    }
                    if crate::theme::button(ui, "Bad Cable").clicked() {
                        self.glitch_art_dialogs.ntsc_phase = NtscPhaseParams {
                            phase_shift: 120.0,
                            crosstalk: 0.75,
                            chroma_blur: 10,
                            line_jitter: 0.85,
                            amount: 1.0,
                            seed: self.glitch_art_dialogs.ntsc_phase.seed,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.ntsc_phase = NtscPhaseParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.glitch_art_dialogs.ntsc_phase.is_noop() {
            let spec = self.glitch_art_dialogs.ntsc_phase.into_spec();
            self.glitch_art_dialogs.show_ntsc_phase = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_ntsc_phase = false;
        }
    }

    fn show_domain_warp_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_domain_warp {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Liquid Domain Warp",
            "vpaint_effect_domain_warp",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.domain_warp.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.domain_warp.strength,
                        0.0..=DOMAIN_WARP_MAX_STRENGTH,
                    )
                    .text("Strength")
                    .suffix(" px"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.domain_warp.scale,
                        DOMAIN_WARP_MIN_SCALE..=DOMAIN_WARP_MAX_SCALE,
                    )
                    .text("Scale"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.domain_warp.octaves,
                        DOMAIN_WARP_MIN_OCTAVES..=DOMAIN_WARP_MAX_OCTAVES,
                    )
                    .text("Octaves"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.domain_warp.warp_depth,
                        DOMAIN_WARP_MIN_DEPTH..=DOMAIN_WARP_MAX_DEPTH,
                    )
                    .text("Warp depth"),
                );
                ui.checkbox(&mut self.glitch_art_dialogs.domain_warp.curl, "Curl liquid swirl");
                seed_row(ui, &mut self.glitch_art_dialogs.domain_warp.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Acid Chrome").clicked() {
                        self.glitch_art_dialogs.domain_warp = DomainWarpParams {
                            strength: 72.0,
                            scale: 5.5,
                            octaves: 4,
                            warp_depth: 3,
                            curl: true,
                            seed: self.glitch_art_dialogs.domain_warp.seed,
                        };
                    }
                    if crate::theme::button(ui, "Soft Ripple").clicked() {
                        self.glitch_art_dialogs.domain_warp = DomainWarpParams {
                            strength: 16.0,
                            scale: 3.0,
                            octaves: 2,
                            warp_depth: 1,
                            curl: false,
                            seed: self.glitch_art_dialogs.domain_warp.seed,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.domain_warp = DomainWarpParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.glitch_art_dialogs.domain_warp.is_noop() {
            let spec = self.glitch_art_dialogs.domain_warp.into_spec();
            self.glitch_art_dialogs.show_domain_warp = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_domain_warp = false;
        }
    }

    fn show_shatter_glass_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_shatter_glass {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Shatter Glass", "vpaint_effect_shatter_glass", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.shatter_glass.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.shatter_glass.cell_size,
                        SHATTER_MIN_CELL..=SHATTER_MAX_CELL,
                    )
                    .text("Shard size")
                    .suffix(" px"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.shatter_glass.scatter, 0.0..=1.0).text("Scatter"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.shatter_glass.rotation, 0.0..=1.0).text("Rotation"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.shatter_glass.refraction, 0.0..=1.0).text("Refraction"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.shatter_glass.edge_highlight, 0.0..=1.0).text("Edge highlight"));
                seed_row(ui, &mut self.glitch_art_dialogs.shatter_glass.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Fine Shards").clicked() {
                        self.glitch_art_dialogs.shatter_glass = ShatterGlassParams {
                            cell_size: 20,
                            scatter: 0.55,
                            rotation: 0.35,
                            refraction: 0.50,
                            edge_highlight: 0.50,
                            seed: self.glitch_art_dialogs.shatter_glass.seed,
                        };
                    }
                    if crate::theme::button(ui, "Broken Mirror").clicked() {
                        self.glitch_art_dialogs.shatter_glass = ShatterGlassParams {
                            cell_size: 64,
                            scatter: 0.72,
                            rotation: 0.65,
                            refraction: 0.65,
                            edge_highlight: 0.60,
                            seed: self.glitch_art_dialogs.shatter_glass.seed,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.shatter_glass = ShatterGlassParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.glitch_art_dialogs.shatter_glass.is_noop() {
            let spec = self.glitch_art_dialogs.shatter_glass.into_spec();
            self.glitch_art_dialogs.show_shatter_glass = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_shatter_glass = false;
        }
    }

    fn show_pixel_melt_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_pixel_melt {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Pixel Melt", "vpaint_effect_pixel_melt", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.pixel_melt.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.pixel_melt.amount, 0.0..=1.0).text("Melt length"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.pixel_melt.threshold, 0.0..=1.0).text("Threshold"));
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.pixel_melt.column_width,
                        PIXEL_MELT_MIN_COL_WIDTH..=PIXEL_MELT_MAX_COL_WIDTH,
                    )
                    .text("Drip width")
                    .suffix(" px"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.pixel_melt.angle_deg, -180.0..=180.0).text("Angle").suffix("°"));
                ui.checkbox(&mut self.glitch_art_dialogs.pixel_melt.melt_dark, "Melt dark pixels");
                seed_row(ui, &mut self.glitch_art_dialogs.pixel_melt.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "Wax Drip").clicked() {
                        self.glitch_art_dialogs.pixel_melt = PixelMeltParams {
                            amount: 0.72,
                            threshold: 0.25,
                            column_width: 4,
                            angle_deg: 90.0,
                            melt_dark: false,
                            seed: self.glitch_art_dialogs.pixel_melt.seed,
                        };
                    }
                    if crate::theme::button(ui, "Dark Bleed").clicked() {
                        self.glitch_art_dialogs.pixel_melt = PixelMeltParams {
                            amount: 0.68,
                            threshold: 0.40,
                            column_width: 2,
                            angle_deg: 90.0,
                            melt_dark: true,
                            seed: self.glitch_art_dialogs.pixel_melt.seed,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.pixel_melt = PixelMeltParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.glitch_art_dialogs.pixel_melt.is_noop() {
            let spec = self.glitch_art_dialogs.pixel_melt.into_spec();
            self.glitch_art_dialogs.show_pixel_melt = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_pixel_melt = false;
        }
    }

    fn show_droste_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_droste {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Droste Spiral", "vpaint_effect_droste", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.droste.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                if ui
                    .add(
                        egui::Slider::new(
                            &mut self.glitch_art_dialogs.droste.inner_radius,
                            DROSTE_MIN_INNER..=DROSTE_MAX_INNER,
                        )
                        .text("Inner radius"),
                    )
                    .changed()
                {
                    let min_outer =
                        (self.glitch_art_dialogs.droste.inner_radius + 0.05).min(DROSTE_MAX_OUTER);
                    if self.glitch_art_dialogs.droste.outer_radius < min_outer {
                        self.glitch_art_dialogs.droste.outer_radius = min_outer;
                    }
                }
                if ui
                    .add(
                        egui::Slider::new(
                            &mut self.glitch_art_dialogs.droste.outer_radius,
                            DROSTE_MIN_OUTER..=DROSTE_MAX_OUTER,
                        )
                        .text("Outer radius"),
                    )
                    .changed()
                {
                    let max_inner =
                        (self.glitch_art_dialogs.droste.outer_radius - 0.05).max(DROSTE_MIN_INNER);
                    if self.glitch_art_dialogs.droste.inner_radius > max_inner {
                        self.glitch_art_dialogs.droste.inner_radius = max_inner;
                    }
                }
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.droste.strands,
                        DROSTE_MIN_STRANDS..=DROSTE_MAX_STRANDS,
                    )
                    .text("Strands"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.droste.zoom,
                        DROSTE_MIN_ZOOM..=DROSTE_MAX_ZOOM,
                    )
                    .text("Zoom"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.droste.twist,
                        DROSTE_MIN_TWIST..=DROSTE_MAX_TWIST,
                    )
                    .text("Twist"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.droste.amount, 0.0..=1.0).text("Amount"));
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.droste = DrosteParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.glitch_art_dialogs.droste.is_noop() {
            let spec = self.glitch_art_dialogs.droste.into_spec();
            self.glitch_art_dialogs.show_droste = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_droste = false;
        }
    }

    fn show_rolling_shutter_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_rolling_shutter {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Rolling Shutter",
            "vpaint_effect_rolling_shutter",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.rolling_shutter.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.rolling_shutter.skew, -1.0..=1.0).text("Skew"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.rolling_shutter.wobble, 0.0..=1.0).text("Wobble"));
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.rolling_shutter.frequency,
                        ROLLING_SHUTTER_MIN_FREQ..=ROLLING_SHUTTER_MAX_FREQ,
                    )
                    .text("Frequency"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.rolling_shutter.phase, 0.0..=std::f32::consts::TAU).text("Phase"));
                ui.checkbox(&mut self.glitch_art_dialogs.rolling_shutter.vertical, "Vertical readout");
                ui.checkbox(&mut self.glitch_art_dialogs.rolling_shutter.wrap, "Wrap edges");
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.rolling_shutter = RollingShutterParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.glitch_art_dialogs.rolling_shutter.is_noop() {
            let spec = self.glitch_art_dialogs.rolling_shutter.into_spec();
            self.glitch_art_dialogs.show_rolling_shutter = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_rolling_shutter = false;
        }
    }

    fn show_riemersma_dither_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_riemersma_dither {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Riemersma Dither",
            "vpaint_effect_riemersma_dither",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.riemersma_dither.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.riemersma_dither.levels,
                        RIEMERSMA_MIN_LEVELS..=RIEMERSMA_MAX_LEVELS,
                    )
                    .text("Levels"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.riemersma_dither.queue_size,
                        RIEMERSMA_MIN_QUEUE..=RIEMERSMA_MAX_QUEUE,
                    )
                    .text("Queue size"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.riemersma_dither.decay,
                        RIEMERSMA_MIN_DECAY..=RIEMERSMA_MAX_DECAY,
                    )
                    .text("Decay"),
                );
                ui.checkbox(&mut self.glitch_art_dialogs.riemersma_dither.color, "Color (RGB)");
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.riemersma_dither.amount, 0.0..=1.0).text("Amount"));
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.riemersma_dither = RiemersmaDitherParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.glitch_art_dialogs.riemersma_dither.is_noop() {
            let spec = self.glitch_art_dialogs.riemersma_dither.into_spec();
            self.glitch_art_dialogs.show_riemersma_dither = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_riemersma_dither = false;
        }
    }

    fn show_clustered_dot_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_clustered_dot {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Clustered-Dot Screen",
            "vpaint_effect_clustered_dot",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.clustered_dot.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                combo_row(
                    ui,
                    "Mode",
                    "clustered_dot_mode",
                    &mut self.glitch_art_dialogs.clustered_dot.mode,
                    &[
                        "Mono Cluster 4×4",
                        "Mono Cluster 8×8",
                        "CMYK Screen",
                        "RGB Glitch Screen",
                    ],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.clustered_dot.scale,
                        CLUSTERED_MIN_SCALE..=CLUSTERED_MAX_SCALE,
                    )
                    .text("Dot scale"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.clustered_dot.angle_deg, -90.0..=90.0).text("Angle").suffix("°"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.clustered_dot.misregister, 0.0..=1.0).text("Misregistration"));
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.clustered_dot.amount, 0.0..=1.0).text("Amount"));
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.clustered_dot = ClusteredDotParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.glitch_art_dialogs.clustered_dot.is_noop() {
            let spec = self.glitch_art_dialogs.clustered_dot.into_spec();
            self.glitch_art_dialogs.show_clustered_dot = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_clustered_dot = false;
        }
    }

    fn show_line_mod_dither_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_line_mod_dither {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Line Modulation Dither",
            "vpaint_effect_line_mod_dither",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.line_mod_dither.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                combo_row(
                    ui,
                    "Style",
                    "line_mod_style",
                    &mut self.glitch_art_dialogs.line_mod_dither.style,
                    &[
                        "Width Lines",
                        "Wave Frequency",
                        "Crosshatch",
                        "Concentric Rings",
                    ],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.line_mod_dither.spacing,
                        LINE_MOD_MIN_SPACING..=LINE_MOD_MAX_SPACING,
                    )
                    .text("Spacing")
                    .suffix(" px"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.line_mod_dither.angle_deg, -90.0..=90.0).text("Angle").suffix("°"));
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.line_mod_dither.contrast,
                        LINE_MOD_MIN_CONTRAST..=LINE_MOD_MAX_CONTRAST,
                    )
                    .text("Contrast"),
                );
                ui.checkbox(&mut self.glitch_art_dialogs.line_mod_dither.color, "Color (RGB)");
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.line_mod_dither.amount, 0.0..=1.0).text("Amount"));
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.line_mod_dither = LineModDitherParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.glitch_art_dialogs.line_mod_dither.is_noop() {
            let spec = self.glitch_art_dialogs.line_mod_dither.into_spec();
            self.glitch_art_dialogs.show_line_mod_dither = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_line_mod_dither = false;
        }
    }

    fn show_glitch_dither_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_glitch_dither {
            return;
        }
        let (apply, close) =
            effect_dialog_frame(ctx, "Glitch Dither", "vpaint_effect_glitch_dither", |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(ui, self.glitch_art_dialogs.glitch_dither.into_spec());
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.glitch_dither.levels,
                        GLITCH_DITHER_MIN_LEVELS..=GLITCH_DITHER_MAX_LEVELS,
                    )
                    .text("Levels"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.glitch_dither.block_jitter, 0.0..=1.0).text("Block jitter"));
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.glitch_dither.channel_offset,
                        0..=GLITCH_DITHER_MAX_CHANNEL_OFFSET,
                    )
                    .text("Channel offset")
                    .suffix(" px"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.glitch_dither.bitplane_drop,
                        0..=GLITCH_DITHER_MAX_BITPLANE_DROP,
                    )
                    .text("Bitplane drop"),
                );
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.glitch_dither.amount, 0.0..=1.0).text("Amount"));
                seed_row(ui, &mut self.glitch_art_dialogs.glitch_dither.seed);
                ui.horizontal_wrapped(|ui| {
                    if crate::theme::button(ui, "PC-98").clicked() {
                        self.glitch_art_dialogs.glitch_dither = GlitchDitherParams {
                            levels: 4,
                            block_jitter: 0.25,
                            channel_offset: 1,
                            bitplane_drop: 0,
                            amount: 1.0,
                            seed: self.glitch_art_dialogs.glitch_dither.seed,
                        };
                    }
                    if crate::theme::button(ui, "PS1 Corrupt").clicked() {
                        self.glitch_art_dialogs.glitch_dither = GlitchDitherParams {
                            levels: 2,
                            block_jitter: 0.90,
                            channel_offset: 10,
                            bitplane_drop: 2,
                            amount: 1.0,
                            seed: self.glitch_art_dialogs.glitch_dither.seed,
                        };
                    }
                });
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.glitch_dither = GlitchDitherParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            });
        if apply && !self.glitch_art_dialogs.glitch_dither.is_noop() {
            let spec = self.glitch_art_dialogs.glitch_dither.into_spec();
            self.glitch_art_dialogs.show_glitch_dither = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_glitch_dither = false;
        }
    }

    fn show_error_diffuse_dither_window(&mut self, ctx: &egui::Context) {
        if !self.glitch_art_dialogs.show_error_diffuse_dither {
            return;
        }
        let (apply, close) = effect_dialog_frame(
            ctx,
            "Error Diffusion (JJN/Stucki)",
            "vpaint_effect_error_diffuse_dither",
            |ui| {
                self.effect_layer_caption(ui);
                self.effect_preview_section(
                    ui,
                    self.glitch_art_dialogs.error_diffuse_dither.into_spec(),
                );
                ui.separator();
            crate::theme::note_slider(ui.ctx());
                combo_row(
                    ui,
                    "Kernel",
                    "error_diffuse_kernel",
                    &mut self.glitch_art_dialogs.error_diffuse_dither.kernel,
                    &["Jarvis-Judice-Ninke", "Stucki", "Sierra Lite", "Burkes"],
                );
                ui.add(
                    egui::Slider::new(
                        &mut self.glitch_art_dialogs.error_diffuse_dither.levels,
                        ERROR_DIFFUSE_MIN_LEVELS..=ERROR_DIFFUSE_MAX_LEVELS,
                    )
                    .text("Levels"),
                );
                ui.checkbox(&mut self.glitch_art_dialogs.error_diffuse_dither.serpentine, "Serpentine scan");
                ui.checkbox(&mut self.glitch_art_dialogs.error_diffuse_dither.color, "Color (RGB)");
                ui.add(egui::Slider::new(&mut self.glitch_art_dialogs.error_diffuse_dither.amount, 0.0..=1.0).text("Amount"));
                match effect_dialog_buttons(ui) {
                    EffectDialogClick::Reset => {
                        self.glitch_art_dialogs.error_diffuse_dither =
                            ErrorDiffuseDitherParams::default();
                        (false, false)
                    }
                    EffectDialogClick::Apply => (true, false),
                    EffectDialogClick::Cancel => (false, true),
                    EffectDialogClick::None => (false, false),
                }
            },
        );
        if apply && !self.glitch_art_dialogs.error_diffuse_dither.is_noop() {
            let spec = self.glitch_art_dialogs.error_diffuse_dither.into_spec();
            self.glitch_art_dialogs.show_error_diffuse_dither = false;
            self.apply_effect_to_active_layer(spec);
        } else if apply || close {
            self.glitch_art_dialogs.show_error_diffuse_dither = false;
        }
    }
}
