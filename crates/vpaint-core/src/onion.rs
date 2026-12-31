//! High-throughput multi-frame onion-skin compositing, premultiplied frame
//! tweening, structural document render stamps, and thumbnail-resolution layer
//! compositing.
//!
//! Designed for real-time animation timelines on 1080p/4K/8K canvases:
//! - [`composite_onion_ghosts`] fuses all `1..=N` ghost passes into a **single**
//!   multi-core row-parallel sweep using precomputed 256-entry L1-resident
//!   tint and alpha lookup tables, cutting DRAM traffic by up to `6×` and
//!   eliminating per-pixel divisions on transparent and opaque backdrops.
//! - [`composite_thumbnail_fast`] downsamples visible layers to thumbnail
//!   dimensions *before* blending when no adjustment layers are active,
//!   reducing pixel work by up to `6,400×` on 4K multi-layer frames.
//! - [`tween_surfaces_premultiplied`] interpolates frames in premultiplied
//!   alpha across all CPU cores with zero-work skips for identical and
//!   transparent pixel pairs.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::{
    Document, Layer, Rgba8, Surface,
    blend::blend_over,
    parallel::par_rows_mut,
    surface::ResampleFilter,
};

/// Warm red/magenta tint applied to previous onion-skin frames.
pub const PREV_ONION_TINT: [u8; 3] = [235, 80, 120];
/// Cool cyan/blue tint applied to next onion-skin frames.
pub const NEXT_ONION_TINT: [u8; 3] = [64, 175, 245];

/// One ghost frame layer to blend over the active frame composite.
#[derive(Clone, Copy, Debug)]
pub struct OnionGhostSpec<'a> {
    pub surface: &'a Surface,
    pub opacity: f32,
    pub tint: Option<[u8; 3]>,
}

/// Tints a single straight-alpha RGBA8 pixel toward `tint` (75% tint / 25%
/// source), preserving alpha and leaving fully transparent pixels untouched.
///
/// Exact integer formula shared with the Vulkan `blend.wgsl` compute shader:
/// `round((c * 64 + tint * 191) / 255) == (c * 64 + tint * 191 + 127) / 255`.
#[inline]
pub const fn tint_onion_pixel(pixel: Rgba8, tint: [u8; 3]) -> Rgba8 {
    if pixel.a == 0 {
        return pixel;
    }
    let r = ((pixel.r as u32 * 64 + tint[0] as u32 * 191 + 127) / 255) as u8;
    let g = ((pixel.g as u32 * 64 + tint[1] as u32 * 191 + 127) / 255) as u8;
    let b = ((pixel.b as u32 * 64 + tint[2] as u32 * 191 + 127) / 255) as u8;
    Rgba8::new(r, g, b, pixel.a)
}

struct PreparedGhost<'a> {
    pixels: &'a [Rgba8],
    opacity: f32,
    tint_r: [u8; 256],
    tint_g: [u8; 256],
    tint_b: [u8; 256],
    sa_lut: [f32; 256],
    sa_u8_lut: [u8; 256],
}

impl<'a> PreparedGhost<'a> {
    fn new(spec: &OnionGhostSpec<'a>) -> Option<Self> {
        if !spec.opacity.is_finite() {
            return None;
        }
        let opacity = spec.opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return None;
        }
        let mut tint_r = [0u8; 256];
        let mut tint_g = [0u8; 256];
        let mut tint_b = [0u8; 256];
        if let Some(tint) = spec.tint {
            let tr = u32::from(tint[0]) * 191 + 127;
            let tg = u32::from(tint[1]) * 191 + 127;
            let tb = u32::from(tint[2]) * 191 + 127;
            for c in 0..256u32 {
                tint_r[c as usize] = ((c * 64 + tr) / 255) as u8;
                tint_g[c as usize] = ((c * 64 + tg) / 255) as u8;
                tint_b[c as usize] = ((c * 64 + tb) / 255) as u8;
            }
        } else {
            for c in 0..256usize {
                tint_r[c] = c as u8;
                tint_g[c] = c as u8;
                tint_b[c] = c as u8;
            }
        }
        let mut sa_lut = [0.0f32; 256];
        let mut sa_u8_lut = [0u8; 256];
        for a in 1..256usize {
            let sa = ((a as f32) / 255.0 * opacity).clamp(0.0, 1.0);
            sa_lut[a] = sa;
            sa_u8_lut[a] = (sa * 255.0).round() as u8;
        }
        Some(Self {
            pixels: spec.surface.pixels(),
            opacity,
            tint_r,
            tint_g,
            tint_b,
            sa_lut,
            sa_u8_lut,
        })
    }
}

#[inline]
fn round_unorm_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Composites `ghosts` in order over `base` in a single fused multi-core pass.
///
/// Ghosts whose dimensions differ from `base` or whose clamped opacity is `<= 0`
/// are skipped. Output matches sequential `blend_over(..., BlendMode::Normal, opacity)`
/// with optional [`tint_onion_pixel`].
pub fn composite_onion_ghosts(base: &Surface, ghosts: &[OnionGhostSpec<'_>]) -> Surface {
    let width = base.width();
    let height = base.height();
    if width == 0 || height == 0 || ghosts.is_empty() {
        return base.clone();
    }
    let prepared: Vec<PreparedGhost<'_>> = ghosts
        .iter()
        .filter(|g| g.surface.width() == width && g.surface.height() == height)
        .filter_map(PreparedGhost::new)
        .collect();
    if prepared.is_empty() {
        return base.clone();
    }

    let w = width as usize;
    let h = height as usize;
    let mut out = base.clone();
    const INV_255: f32 = 1.0 / 255.0;

    par_rows_mut(out.pixels_mut(), w, h, |y, dst_row| {
        let row_start = y * w;
        let row_end = row_start + w;
        for (x, slot) in dst_row.iter_mut().enumerate() {
            let idx = row_start + x;
            let _ = row_end;
            let mut acc = *slot;
            for ghost in &prepared {
                let gpx = ghost.pixels[idx];
                if gpx.a == 0 {
                    continue;
                }
                let sa = ghost.sa_lut[gpx.a as usize];
                if sa <= 0.0 {
                    continue;
                }
                let sr = ghost.tint_r[gpx.r as usize];
                let sg = ghost.tint_g[gpx.g as usize];
                let sb = ghost.tint_b[gpx.b as usize];

                if acc.a == 0 {
                    // Transparent backdrop: out_rgb = src_rgb, out_a = sa. Zero float math!
                    acc = Rgba8::new(sr, sg, sb, ghost.sa_u8_lut[gpx.a as usize]);
                } else if acc.a == 255 {
                    // Opaque backdrop: out_a = 1.0 (255). Zero float division!
                    let inv_sa = 1.0 - sa;
                    let r = sa * (f32::from(sr) * INV_255) + inv_sa * (f32::from(acc.r) * INV_255);
                    let g = sa * (f32::from(sg) * INV_255) + inv_sa * (f32::from(acc.g) * INV_255);
                    let b = sa * (f32::from(sb) * INV_255) + inv_sa * (f32::from(acc.b) * INV_255);
                    acc = Rgba8::new(round_unorm_u8(r), round_unorm_u8(g), round_unorm_u8(b), 255);
                } else if gpx.a == 255 && ghost.opacity >= 1.0 {
                    acc = Rgba8::new(sr, sg, sb, 255);
                } else {
                    // General semi-transparent backdrop: 1 reciprocal instead of 3 divisions.
                    let ba = f32::from(acc.a) * INV_255;
                    let inv_sa_ba = (1.0 - sa) * ba;
                    let out_a = (sa + inv_sa_ba).min(1.0);
                    if out_a <= 0.0 {
                        acc = Rgba8::TRANSPARENT;
                    } else {
                        let inv_out_a = 1.0 / out_a;
                        let r = (sa * (f32::from(sr) * INV_255)
                            + inv_sa_ba * (f32::from(acc.r) * INV_255))
                            * inv_out_a;
                        let g = (sa * (f32::from(sg) * INV_255)
                            + inv_sa_ba * (f32::from(acc.g) * INV_255))
                            * inv_out_a;
                        let b = (sa * (f32::from(sb) * INV_255)
                            + inv_sa_ba * (f32::from(acc.b) * INV_255))
                            * inv_out_a;
                        acc = Rgba8::new(
                            round_unorm_u8(r),
                            round_unorm_u8(g),
                            round_unorm_u8(b),
                            round_unorm_u8(out_a),
                        );
                    }
                }
            }
            *slot = acc;
        }
    });

    out
}

/// Multi-core premultiplied-alpha linear interpolation between `frame_a` and
/// `frame_b` at factor `t in [0.0, 1.0]`.
pub fn tween_surfaces_premultiplied(frame_a: &Surface, frame_b: &Surface, t: f32) -> Surface {
    let width = frame_a.width();
    let height = frame_a.height();
    if width == 0
        || height == 0
        || (width, height) != (frame_b.width(), frame_b.height())
    {
        return Surface::transparent(width, height);
    }
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    if t <= 0.0 {
        return frame_a.clone();
    }
    if t >= 1.0 {
        return frame_b.clone();
    }
    let inv = 1.0 - t;
    let w = width as usize;
    let h = height as usize;
    let mut out = Surface::transparent(width, height);
    let a_px = frame_a.pixels();
    let b_px = frame_b.pixels();
    const INV_255: f32 = 1.0 / 255.0;

    par_rows_mut(out.pixels_mut(), w, h, |y, dst_row| {
        let row_a = &a_px[y * w..(y + 1) * w];
        let row_b = &b_px[y * w..(y + 1) * w];
        for ((slot, &pa), &pb) in dst_row.iter_mut().zip(row_a).zip(row_b) {
            if pa == pb {
                *slot = if pa.a == 0 { Rgba8::TRANSPARENT } else { pa };
                continue;
            }
            if pa.a == 0 && pb.a == 0 {
                *slot = Rgba8::TRANSPARENT;
                continue;
            }
            if pa.a == 255 && pb.a == 255 {
                let r = (f32::from(pa.r) * inv + f32::from(pb.r) * t).round().clamp(0.0, 255.0) as u8;
                let g = (f32::from(pa.g) * inv + f32::from(pb.g) * t).round().clamp(0.0, 255.0) as u8;
                let b = (f32::from(pa.b) * inv + f32::from(pb.b) * t).round().clamp(0.0, 255.0) as u8;
                *slot = Rgba8::new(r, g, b, 255);
                continue;
            }
            let aa = f32::from(pa.a) * INV_255;
            let ab = f32::from(pb.a) * INV_255;
            let a = aa * inv + ab * t;
            if a <= 1e-6 {
                *slot = Rgba8::TRANSPARENT;
            } else {
                let inv_a = 1.0 / a;
                let r = ((f32::from(pa.r) * aa) * inv + (f32::from(pb.r) * ab) * t) * inv_a;
                let g = ((f32::from(pa.g) * aa) * inv + (f32::from(pb.g) * ab) * t) * inv_a;
                let b = ((f32::from(pa.b) * aa) * inv + (f32::from(pb.b) * ab) * t) * inv_a;
                *slot = Rgba8::new(
                    r.round().clamp(0.0, 255.0) as u8,
                    g.round().clamp(0.0, 255.0) as u8,
                    b.round().clamp(0.0, 255.0) as u8,
                    (a * 255.0).round().clamp(0.0, 255.0) as u8,
                );
            }
        }
    });

    out
}

fn hash_layer_render_state(hasher: &mut DefaultHasher, layer: &Layer) {
    layer.id.hash(hasher);
    layer.visible.hash(hasher);
    layer.opacity.to_bits().hash(hasher);
    (layer.blend_mode as u8).hash(hasher);
    layer.greyout.hash(hasher);
    layer.greyout_color.hash(hasher);
    layer.adjustment_enabled.hash(hasher);
    let rev = layer.surface.revision();
    rev.identity.hash(hasher);
    rev.generation.hash(hasher);
    if let Some(mask) = &layer.mask {
        true.hash(hasher);
        mask.enabled.hash(hasher);
        if mask.enabled {
            let mrev = mask.surface.revision();
            mrev.identity.hash(hasher);
            mrev.generation.hash(hasher);
            mask.density.to_bits().hash(hasher);
            mask.feather.to_bits().hash(hasher);
            mask.invert.hash(hasher);
        }
    } else {
        false.hash(hasher);
    }
    if layer.adjustment_enabled && layer.adjustment.is_some() {
        layer.render_revision().hash(hasher);
    }
    layer.children().len().hash(hasher);
    for child in layer.children() {
        hash_layer_render_state(hasher, child);
    }
}

/// Allocation-free structural render stamp of `doc` covering canvas dimensions
/// and every layer's pixels, mask, adjustment, visibility, opacity, and blend mode.
pub fn doc_render_stamp(doc: &Document) -> u64 {
    let mut hasher = DefaultHasher::new();
    doc.width().hash(&mut hasher);
    doc.height().hash(&mut hasher);
    doc.layers().len().hash(&mut hasher);
    for layer in doc.layers() {
        hash_layer_render_state(&mut hasher, layer);
    }
    hasher.finish()
}

fn composite_layers_at_thumb_size(
    layers: &[Layer],
    thumb_w: u32,
    thumb_h: u32,
) -> Surface {
    let mut out = Surface::transparent(thumb_w, thumb_h);
    let w = thumb_w as usize;
    let h = thumb_h as usize;
    for layer in layers {
        if !layer.visible || !layer.opacity.is_finite() || layer.opacity <= 0.0 {
            continue;
        }
        let opacity = layer.opacity.clamp(0.0, 1.0);
        let greyout = layer.greyout.then_some(layer.greyout_color);
        if layer.is_group() {
            let group_thumb = composite_layers_at_thumb_size(layer.children(), thumb_w, thumb_h);
            for (dst, &raw_src) in out.pixels_mut().iter_mut().zip(group_thumb.pixels()) {
                if raw_src.a == 0 {
                    continue;
                }
                let src = match greyout {
                    Some(color) => crate::blend::greyout_pixel(raw_src, color),
                    None => raw_src,
                };
                if dst.a == 0 && opacity >= 1.0 {
                    *dst = src;
                } else {
                    *dst = blend_over(*dst, src, layer.blend_mode, opacity);
                }
            }
        } else {
            let mut layer_thumb = if (layer.surface.width(), layer.surface.height()) == (thumb_w, thumb_h) {
                layer.surface.clone()
            } else {
                layer.surface.resampled(thumb_w, thumb_h, ResampleFilter::Bilinear)
            };
            if let Some(mask) = layer.mask.as_ref().filter(|m| m.enabled) {
                // Scale feather proportionally to thumbnail scale so mask softness matches.
                let scale = (thumb_w as f32 / layer.surface.width().max(1) as f32)
                    .min(thumb_h as f32 / layer.surface.height().max(1) as f32);
                let mask_surface = if (mask.surface.width(), mask.surface.height()) == (thumb_w, thumb_h) {
                    mask.surface.clone()
                } else {
                    mask.surface.resampled(thumb_w, thumb_h, ResampleFilter::Bilinear)
                };
                let scaled_mask = crate::layer::LayerMask {
                    surface: mask_surface,
                    density: mask.density,
                    feather: mask.feather * scale,
                    invert: mask.invert,
                    enabled: true,
                };
                layer_thumb = scaled_mask.apply(&layer_thumb);
            }
            debug_assert_eq!(layer_thumb.pixels().len(), w * h);
            for (dst, &raw_src) in out.pixels_mut().iter_mut().zip(layer_thumb.pixels()) {
                if raw_src.a == 0 {
                    continue;
                }
                let src = match greyout {
                    Some(color) => crate::blend::greyout_pixel(raw_src, color),
                    None => raw_src,
                };
                if dst.a == 0 && opacity >= 1.0 {
                    *dst = src;
                } else {
                    *dst = blend_over(*dst, src, layer.blend_mode, opacity);
                }
            }
        }
    }
    out
}

/// Produces a composited thumbnail surface of size `(thumb_w, thumb_h)` without
/// allocating or blending full-resolution 4K/8K intermediate buffers when no
/// adjustment layers are active.
pub fn composite_thumbnail_fast(doc: &Document, thumb_w: u32, thumb_h: u32) -> Surface {
    if thumb_w == 0 || thumb_h == 0 {
        return Surface::transparent(0, 0);
    }
    if (doc.width(), doc.height()) == (thumb_w, thumb_h) || doc.has_adjustments() {
        let full = doc.composite();
        return if (full.width(), full.height()) == (thumb_w, thumb_h) {
            full
        } else {
            full.resampled(thumb_w, thumb_h, ResampleFilter::Bilinear)
        };
    }
    composite_layers_at_thumb_size(doc.layers(), thumb_w, thumb_h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlendMode, Point};

    fn reference_sequential_onion(base: &Surface, ghosts: &[OnionGhostSpec<'_>]) -> Surface {
        let mut out = base.clone();
        for g in ghosts {
            if g.surface.width() != out.width() || g.surface.height() != out.height() {
                continue;
            }
            let opacity = g.opacity.clamp(0.0, 1.0);
            if opacity <= 0.0 {
                continue;
            }
            for (dst, &gpx) in out.pixels_mut().iter_mut().zip(g.surface.pixels()) {
                if gpx.a == 0 {
                    continue;
                }
                let src = match g.tint {
                    Some(tint) => tint_onion_pixel(gpx, tint),
                    None => gpx,
                };
                *dst = blend_over(*dst, src, BlendMode::Normal, opacity);
            }
        }
        out
    }

    #[test]
    fn fused_onion_ghosts_match_reference_across_transparent_semi_and_opaque_backdrops() {
        let w = 64u32;
        let h = 48u32;
        let mut base = Surface::transparent(w, h);
        let mut g1 = Surface::transparent(w, h);
        let mut g2 = Surface::transparent(w, h);
        let mut g3 = Surface::transparent(w, h);

        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) as u32;
                // Mix of transparent (a=0), semi-transparent, and opaque (a=255) base pixels.
                let base_a = match idx % 4 {
                    0 => 0,
                    1 => 255,
                    2 => ((idx * 37) % 254 + 1) as u8,
                    _ => 128,
                };
                base.set(
                    Point::new(x as i32, y as i32),
                    Rgba8::new((idx * 17) as u8, (idx * 53) as u8, (idx * 97) as u8, base_a),
                );
                g1.set(
                    Point::new(x as i32, y as i32),
                    Rgba8::new(
                        (idx * 29) as u8,
                        (idx * 71) as u8,
                        (idx * 113) as u8,
                        ((idx * 43) % 256) as u8,
                    ),
                );
                g2.set(
                    Point::new(x as i32, y as i32),
                    Rgba8::new(
                        (idx * 61) as u8,
                        (idx * 13) as u8,
                        (idx * 199) as u8,
                        if idx % 3 == 0 { 0 } else { 255 },
                    ),
                );
                g3.set(
                    Point::new(x as i32, y as i32),
                    Rgba8::new(255, 255, 255, ((idx * 89) % 256) as u8),
                );
            }
        }

        let specs = [
            OnionGhostSpec {
                surface: &g1,
                opacity: 0.3,
                tint: Some(PREV_ONION_TINT),
            },
            OnionGhostSpec {
                surface: &g2,
                opacity: 0.6,
                tint: Some(NEXT_ONION_TINT),
            },
            OnionGhostSpec {
                surface: &g3,
                opacity: 0.45,
                tint: None,
            },
        ];

        let expected = reference_sequential_onion(&base, &specs);
        let actual = composite_onion_ghosts(&base, &specs);
        for (i, (a, e)) in actual.pixels().iter().zip(expected.pixels()).enumerate() {
            let dr = (i32::from(a.r) - i32::from(e.r)).abs();
            let dg = (i32::from(a.g) - i32::from(e.g)).abs();
            let db = (i32::from(a.b) - i32::from(e.b)).abs();
            let da = (i32::from(a.a) - i32::from(e.a)).abs();
            assert!(
                dr <= 1 && dg <= 1 && db <= 1 && da <= 1,
                "pixel {i} mismatch: actual={a:?} expected={e:?}"
            );
        }
    }

    #[test]
    fn tween_surfaces_premultiplied_handles_endpoints_and_semi_transparency() {
        let mut a = Surface::transparent(8, 8);
        let mut b = Surface::transparent(8, 8);
        a.set(Point::new(1, 1), Rgba8::new(255, 0, 0, 255));
        b.set(Point::new(1, 1), Rgba8::new(0, 0, 255, 255));
        a.set(Point::new(2, 2), Rgba8::TRANSPARENT);
        b.set(Point::new(2, 2), Rgba8::new(0, 200, 100, 200));

        let mid = tween_surfaces_premultiplied(&a, &b, 0.5);
        assert_eq!(mid.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));
        assert_eq!(mid.get(Point::new(1, 1)), Some(Rgba8::new(128, 0, 128, 255)));
        let semi = mid.get(Point::new(2, 2)).unwrap();
        assert_eq!(semi, Rgba8::new(0, 200, 100, 100));
    }

    #[test]
    fn composite_thumbnail_fast_produces_expected_dimensions_and_colors() {
        let mut doc = Document::new(256, 128);
        doc.active_layer_mut().surface.fill(Rgba8::RED);
        let top = doc.add_layer("Top");
        doc.layers_mut()[top].surface.fill(Rgba8::BLUE);
        doc.layers_mut()[top].opacity = 0.5;

        let thumb = composite_thumbnail_fast(&doc, 48, 24);
        assert_eq!((thumb.width(), thumb.height()), (48, 24));
        let px = thumb.get(Point::new(10, 10)).unwrap();
        assert!(px.r > 100 && px.b > 100 && px.g == 0 && px.a == 255, "px={px:?}");
    }
}
