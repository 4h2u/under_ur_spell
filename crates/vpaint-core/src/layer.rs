use serde::{Deserialize, Serialize};

use crate::effects::EffectSpec;
use crate::{blend::BlendMode, surface::Surface};

#[derive(Clone, Debug, PartialEq)]
pub struct LayerMask {
    pub surface: Surface,
    pub density: f32,
    pub feather: f32,
    pub invert: bool,
    pub enabled: bool,
}

impl LayerMask {
    pub fn from_selection(selection: &crate::selection::Selection) -> Self {
        let mut surface = Surface::transparent(selection.width(), selection.height());
        for (pixel, coverage) in surface.pixels_mut().iter_mut().zip(selection.mask()) {
            *pixel = crate::color::Rgba8::new(255, 255, 255, *coverage);
        }
        Self {
            surface,
            density: 1.0,
            feather: 0.0,
            invert: false,
            enabled: true,
        }
    }

    pub fn apply(&self, source: &Surface) -> Surface {
        let mut result = source.clone();
        if !self.enabled {
            return result;
        }
        let feathered;
        let mask_surf = if self.feather > 0.0 {
            feathered = crate::effects::gaussian_blur(&self.surface, self.feather);
            &feathered
        } else {
            &self.surface
        };
        let density = if self.density.is_finite() {
            self.density.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let invert = self.invert;
        let mut lut = [0u16; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            let cov = i as f32 * (1.0 / 255.0);
            let cov = if invert { 1.0 - cov } else { cov };
            *slot = (cov * density * 256.0).round().clamp(0.0, 256.0) as u16;
        }
        let w = result.width() as usize;
        let h = result.height() as usize;
        let mask_px = mask_surf.pixels();
        if w * h == mask_px.len() {
            crate::parallel::par_rows_mut(result.pixels_mut(), w, h, |y, row_out| {
                let m_row = &mask_px[y * w..(y + 1) * w];
                for (pixel, &m) in row_out.iter_mut().zip(m_row) {
                    if pixel.a == 0 {
                        continue;
                    }
                    let factor = u32::from(lut[m.a as usize]);
                    pixel.a = ((u32::from(pixel.a) * factor + 128) >> 8).min(255) as u8;
                }
            });
        } else {
            for (pixel, mask) in result.pixels_mut().iter_mut().zip(mask_px) {
                let factor = u32::from(lut[mask.a as usize]);
                pixel.a = ((u32::from(pixel.a) * factor + 128) >> 8).min(255) as u8;
            }
        }
        result
    }
}

pub type LayerId = u64;

/// Structural, allocation-free cache revision for ordinary bitmap layers.
/// Groups allocate only the small child-revision vector, never pixel data.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LayerRevision {
    Bitmap {
        surface: crate::surface::SurfaceRevision,
        mask: Option<LayerMaskRevision>,
        adjustment: Option<AdjustmentRevision>,
    },
    Group(Vec<LayerRevision>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerMaskRevision {
    pub surface: crate::surface::SurfaceRevision,
    pub density: u32,
    pub feather: u32,
    pub invert: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AdjustmentRevision {
    pub fingerprint: [u64; 2],
    pub enabled: bool,
}

/// Zero-allocation streaming dual-FNV-1a hasher for deterministic `EffectSpec`
/// revision fingerprints without allocating a JSON `Vec<u8>`.
struct SpecFingerprintWriter {
    h1: u64,
    h2: u64,
    len: u64,
}

impl SpecFingerprintWriter {
    fn new(mode_id: u32) -> Self {
        Self {
            h1: 0xcbf2_9ce4_8422_2325u64 ^ u64::from(mode_id),
            h2: 0xaf63_dc4c_8601_ec8cu64 ^ (u64::from(mode_id).rotate_left(32)),
            len: 0,
        }
    }

    fn finish(self) -> [u64; 2] {
        [self.h1 ^ self.len, self.h2 ^ self.len.rotate_left(17)]
    }
}

impl std::io::Write for SpecFingerprintWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        for &byte in buf {
            let b = u64::from(byte);
            self.h1 ^= b;
            self.h1 = self.h1.wrapping_mul(0x0000_0100_0000_01b3);
            self.h2 ^= b.wrapping_add(0x9e);
            self.h2 = self.h2.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.len = self.len.wrapping_add(buf.len() as u64);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Default neutral gray tint for non-destructive per-layer greyout.
pub const DEFAULT_LAYER_GREYOUT_COLOR: [u8; 3] = [140, 140, 140];

/// One layer: either a bitmap (pixels with `opacity`/`blend_mode` applied by the
/// compositor) or a group of bitmap children (one nesting level in v0.4).
///
/// Groups have their own transparent placeholder surface with the document
/// dimensions; their visible/opacity/blend_mode metadata applies to the
/// composited result of `children`. Children are always bitmaps — constructing
/// a group with nested groups flattens them one level down.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend_mode: BlendMode,
    /// When true, painting tools preserve each pixel's existing alpha channel
    /// (Krita / Photoshop "Alpha Lock" / "Preserve Alpha").
    pub alpha_lock: bool,
    /// When true, the compositor non-destructively greys out this layer toward
    /// [`Self::greyout_color`] while keeping alpha and contrast readable.
    pub greyout: bool,
    /// RGB tint color used when [`Self::greyout`] is enabled.
    pub greyout_color: [u8; 3],
    pub surface: Surface,
    pub mask: Option<LayerMask>,
    pub adjustment: Option<EffectSpec>,
    pub adjustment_enabled: bool,
    /// Bitmap children of a group; empty for a bitmap layer.
    pub children: Vec<Layer>,
    /// `true` for groups, including empty ones. Kept private so a group can only
    /// be created through [`Layer::group`].
    group: bool,
}

impl Layer {
    /// Clone this layer's metadata, surface handle, mask, and adjustment
    /// without cloning its `children` subtree.
    pub(crate) fn shallow_clone(&self) -> Self {
        Self {
            id: self.id,
            name: self.name.clone(),
            visible: self.visible,
            opacity: self.opacity,
            blend_mode: self.blend_mode,
            alpha_lock: self.alpha_lock,
            greyout: self.greyout,
            greyout_color: self.greyout_color,
            surface: self.surface.clone(),
            mask: self.mask.clone(),
            adjustment: self.adjustment,
            adjustment_enabled: self.adjustment_enabled,
            children: Vec::new(),
            group: self.group,
        }
    }

    pub fn render_revision(&self) -> LayerRevision {
        if self.is_group() {
            return LayerRevision::Group(
                self.children.iter().map(Layer::render_revision).collect(),
            );
        }
        LayerRevision::Bitmap {
            surface: self.surface.revision(),
            mask: self.mask.as_ref().map(|mask| LayerMaskRevision {
                surface: mask.surface.revision(),
                density: mask.density.to_bits(),
                feather: mask.feather.to_bits(),
                invert: mask.invert,
                enabled: mask.enabled,
            }),
            adjustment: self.adjustment.as_ref().map(|spec| {
                let mut writer = SpecFingerprintWriter::new(spec.mode_id());
                let _ = serde_json::to_writer(&mut writer, spec);
                AdjustmentRevision {
                    fingerprint: writer.finish(),
                    enabled: self.adjustment_enabled,
                }
            }),
        }
    }

    /// Create a bitmap layer.
    pub fn new(id: LayerId, name: impl Into<String>, surface: Surface) -> Self {
        Self {
            id,
            name: name.into(),
            visible: true,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            alpha_lock: false,
            greyout: false,
            greyout_color: DEFAULT_LAYER_GREYOUT_COLOR,
            surface,
            mask: None,
            adjustment: None,
            adjustment_enabled: true,
            children: Vec::new(),
            group: false,
        }
    }

    pub fn from_surface(id: LayerId, name: impl Into<String>, surface: Surface) -> Self {
        Self::new(id, name, surface)
    }

    /// Create a group with a transparent placeholder surface and bitmap
    /// children. Nested groups in `children` are flattened one level (their
    /// children are appended in order), enforcing the one-level rule.
    pub fn group(
        id: LayerId,
        name: impl Into<String>,
        width: u32,
        height: u32,
        children: Vec<Layer>,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            visible: true,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            alpha_lock: false,
            greyout: false,
            greyout_color: DEFAULT_LAYER_GREYOUT_COLOR,
            surface: Surface::transparent(width, height),
            mask: None,
            adjustment: None,
            adjustment_enabled: true,
            children: flatten_children(children),
            group: true,
        }
    }

    pub fn is_group(&self) -> bool {
        self.group
    }

    pub fn children(&self) -> &[Layer] {
        &self.children
    }

    pub fn children_mut(&mut self) -> &mut Vec<Layer> {
        &mut self.children
    }

    /// Reduce a group to its (already composited) bitmap: clear children and
    /// drop the group flag. Used by merge/flatten paths.
    pub fn reduce_to_bitmap(&mut self) {
        self.children.clear();
        self.group = false;
    }

    /// Replace all children; nested groups are flattened to bitmaps.
    pub fn set_children(&mut self, children: Vec<Layer>) {
        self.children = flatten_children(children);
        self.group = true;
    }

    /// Clamp the opacity to `[0, 1]`; NaN is ignored so a bad slider value cannot
    /// poison the compositor.
    pub fn set_opacity(&mut self, opacity: f32) {
        if opacity.is_finite() {
            self.opacity = opacity.clamp(0.0, 1.0);
        }
    }

    pub fn set_blend_mode(&mut self, mode: BlendMode) {
        self.blend_mode = mode;
    }

    pub fn set_alpha_lock(&mut self, locked: bool) {
        self.alpha_lock = locked;
    }

    pub fn set_greyout(&mut self, greyout: bool) {
        self.greyout = greyout;
    }

    pub fn set_greyout_color(&mut self, color: [u8; 3]) {
        self.greyout_color = color;
    }

    /// A layer contributes to the composite only if it is visible and has
    /// non-zero opacity.
    pub fn contributes(&self) -> bool {
        self.visible && self.opacity > 0.0
    }

    pub fn masked_surface(&self) -> Surface {
        self.mask
            .as_ref()
            .map_or_else(|| self.surface.clone(), |mask| mask.apply(&self.surface))
    }
}

/// Flatten nested groups one level down (group children become bitmap entries).
fn flatten_children(children: Vec<Layer>) -> Vec<Layer> {
    let mut flat = Vec::with_capacity(children.len());
    for child in children {
        if child.is_group() {
            flat.extend(flatten_children(child.children));
        } else {
            flat.push(child);
        }
    }
    flat
}

/// Serializable layer metadata without the pixel payload; used by the project
/// format and the UI layer panel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerMeta {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend_mode: BlendMode,
    /// `true` for a group (even when it currently has no children).
    #[serde(default)]
    pub is_group: bool,
    /// Bitmap children of a group (empty for bitmaps).
    #[serde(default)]
    pub children: Vec<LayerMeta>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rgba8;

    #[test]
    fn new_layer_defaults() {
        let layer = Layer::new(7, "Paint", Surface::transparent(2, 2));
        assert_eq!(layer.id, 7);
        assert_eq!(layer.name, "Paint");
        assert!(layer.visible);
        assert_eq!(layer.opacity, 1.0);
        assert_eq!(layer.blend_mode, BlendMode::Normal);
        assert!(layer.contributes());
        assert!(!layer.is_group());
        assert!(layer.children().is_empty());
    }

    #[test]
    fn group_has_transparent_placeholder_and_bitmap_children() {
        let child = Layer::new(2, "Child", Surface::new(2, 2, crate::Rgba8::RED));
        let group = Layer::group(1, "Group", 2, 2, vec![child]);
        assert!(group.is_group());
        assert_eq!(group.children().len(), 1);
        assert_eq!(group.children()[0].name, "Child");
        assert_eq!(
            group.surface.get(crate::Point::new(0, 0)),
            Some(crate::Rgba8::TRANSPARENT)
        );
        assert!(group.contributes());

        let empty = Layer::group(3, "Empty", 2, 2, Vec::new());
        assert!(empty.is_group(), "empty groups are still groups");
        assert!(empty.children().is_empty());
    }

    #[test]
    fn nested_groups_are_flattened_to_one_level() {
        let inner_child = Layer::new(3, "Inner", Surface::transparent(1, 1));
        let inner_group = Layer::group(2, "InnerGroup", 1, 1, vec![inner_child]);
        let group = Layer::group(1, "Outer", 1, 1, vec![inner_group]);
        assert!(group.is_group());
        assert_eq!(group.children().len(), 1);
        assert!(!group.children()[0].is_group());
        assert_eq!(group.children()[0].name, "Inner");
    }

    #[test]
    fn set_opacity_clamps_and_ignores_nan() {
        let mut layer = Layer::from_surface(1, "L", Surface::transparent(1, 1));
        layer.set_opacity(0.5);
        assert_eq!(layer.opacity, 0.5);
        layer.set_opacity(2.0);
        assert_eq!(layer.opacity, 1.0);
        layer.set_opacity(f32::NAN);
        assert_eq!(layer.opacity, 1.0);
        layer.set_opacity(-1.0);
        assert_eq!(layer.opacity, 0.0);
        assert!(!layer.contributes());
        layer.visible = false;
        assert!(!layer.contributes());
    }

    #[test]
    fn layer_meta_serializes_blend_mode_and_children() {
        let child = Layer::new(2, "Child", Surface::transparent(1, 1));
        let group = Layer::group(1, "Group", 1, 1, vec![child]);
        let meta = LayerMeta {
            id: group.id,
            name: group.name.clone(),
            visible: group.visible,
            opacity: group.opacity,
            blend_mode: BlendMode::Screen,
            is_group: group.is_group(),
            children: vec![LayerMeta {
                id: 2,
                name: "Child".to_owned(),
                visible: true,
                opacity: 1.0,
                blend_mode: BlendMode::Normal,
                is_group: false,
                children: Vec::new(),
            }],
        };
        let json = serde_json::to_string(&meta).unwrap();
        assert!(json.contains("\"screen\""), "json: {json}");
        assert!(json.contains("\"is_group\":true"), "json: {json}");
        let back: LayerMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(back, meta);
        // v1 metadata without the new fields still deserializes.
        let v1: LayerMeta = serde_json::from_str(
            r#"{"id":1,"name":"Old","visible":true,"opacity":1.0,"blend_mode":"normal"}"#,
        )
        .unwrap();
        assert!(!v1.is_group);
        assert!(v1.children.is_empty());
    }

    #[test]
    fn layer_mask_applies_coverage_density_invert_and_enable() {
        let source = Surface::new(2, 1, Rgba8::new(10, 20, 30, 255));
        let mut selection = crate::selection::Selection::empty(2, 1);
        selection.set_coverage(crate::geom::Point::new(0, 0), 255);
        let mut mask = LayerMask::from_selection(&selection);
        let masked = mask.apply(&source);
        assert_eq!(masked.pixels()[0].a, 255);
        assert_eq!(masked.pixels()[1].a, 0);
        mask.density = 0.5;
        assert_eq!(mask.apply(&source).pixels()[0].a, 128);
        mask.invert = true;
        assert_eq!(mask.apply(&source).pixels()[0].a, 0);
        assert!(mask.apply(&source).pixels()[1].a > 0);
        mask.enabled = false;
        assert_eq!(mask.apply(&source), source);
    }
}
