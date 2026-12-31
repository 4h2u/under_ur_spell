//! Layer thumbnails for the layers panel.
//!
//! The cache holds one egui texture per `LayerId`. It is refreshed only when
//! the document changed (GPU dirty / load / new), never per frame.

use std::collections::{HashMap, HashSet};

use eframe::egui;
use vpaint_core::{
    BlendMode, Document, Layer, LayerId, Surface, SurfaceRevision, surface::ResampleFilter,
};

/// Maximum edge length of a thumbnail in pixels.
pub(crate) const MAX_THUMBNAIL_SIZE: u32 = 48;

#[derive(Clone, Debug, PartialEq, Eq)]
enum ThumbnailRevision {
    Bitmap {
        surface: SurfaceRevision,
        greyout: bool,
        greyout_color: [u8; 3],
    },
    Group {
        greyout: bool,
        greyout_color: [u8; 3],
        children: Vec<(LayerId, SurfaceRevision, bool, u32, BlendMode, bool, [u8; 3])>,
    },
}

struct CachedThumbnail {
    revision: ThumbnailRevision,
    texture: egui::TextureHandle,
}

/// Cache: Layer-ID → Thumbnail-Textur + Revision.
#[derive(Default)]
pub(crate) struct ThumbnailCache {
    textures: HashMap<LayerId, CachedThumbnail>,
    #[cfg(test)]
    rebuilds: u64,
}

impl ThumbnailCache {
    pub(crate) fn get(&self, id: LayerId) -> Option<&egui::TextureHandle> {
        self.textures.get(&id).map(|entry| &entry.texture)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.textures.len()
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.textures.clear();
        self.rebuilds = 0;
    }

    #[cfg(test)]
    pub(crate) fn rebuilds(&self) -> u64 {
        self.rebuilds
    }
}

/// Aspect-preserving thumbnail size (longer edge ≤ 48, both ≥ 1).
/// An empty surface (0 size) returns `(0, 0)`.
pub(crate) fn thumbnail_dimensions(width: u32, height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let longest = width.max(height);
    if longest <= MAX_THUMBNAIL_SIZE {
        return (width, height);
    }
    let scale = f64::from(MAX_THUMBNAIL_SIZE) / f64::from(longest);
    let scaled_width = (f64::from(width) * scale).round().max(1.0) as u32;
    let scaled_height = (f64::from(height) * scale).round().max(1.0) as u32;
    (scaled_width.max(1), scaled_height.max(1))
}

/// Builds the thumbnail as unpremultiplied RGBA (bilinearly downscaled).
#[cfg(test)]
pub(crate) fn thumbnail_image(surface: &Surface) -> Option<egui::ColorImage> {
    thumbnail_image_with_greyout(surface, None)
}

pub(crate) fn thumbnail_image_with_greyout(
    surface: &Surface,
    greyout: Option<[u8; 3]>,
) -> Option<egui::ColorImage> {
    let (width, height) = thumbnail_dimensions(surface.width(), surface.height());
    if width == 0 || height == 0 {
        return None;
    }
    let mut thumb = if (width, height) == (surface.width(), surface.height()) {
        surface.clone()
    } else {
        surface.resampled(width, height, ResampleFilter::Bilinear)
    };
    if let Some(color) = greyout {
        for pixel in thumb.pixels_mut() {
            *pixel = vpaint_core::greyout_pixel(*pixel, color);
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        thumb.as_bytes(),
    ))
}

fn group_thumbnail_revision(layer: &Layer) -> ThumbnailRevision {
    ThumbnailRevision::Group {
        greyout: layer.greyout,
        greyout_color: layer.greyout_color,
        children: layer
            .children()
            .iter()
            .map(|child| {
                (
                    child.id,
                    child.surface.revision(),
                    child.visible,
                    child.opacity.to_bits(),
                    child.blend_mode,
                    child.greyout,
                    child.greyout_color,
                )
            })
            .collect(),
    }
}

fn upsert_thumbnail(
    ctx: &egui::Context,
    cache: &mut ThumbnailCache,
    id: LayerId,
    revision: ThumbnailRevision,
    surface: &Surface,
    greyout: Option<[u8; 3]>,
) -> bool {
    let Some(image) = thumbnail_image_with_greyout(surface, greyout) else {
        return false;
    };
    let size = [image.size[0], image.size[1]];
    match cache.textures.get_mut(&id) {
        Some(entry) if entry.texture.size() == size => {
            entry.texture.set(image, egui::TextureOptions::LINEAR);
            entry.revision = revision;
        }
        Some(entry) => {
            entry.texture = ctx.load_texture(
                format!("vpaint-layer-thumb-{id}"),
                image,
                egui::TextureOptions::LINEAR,
            );
            entry.revision = revision;
        }
        None => {
            cache.textures.insert(
                id,
                CachedThumbnail {
                    revision,
                    texture: ctx.load_texture(
                        format!("vpaint-layer-thumb-{id}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    ),
                },
            );
        }
    }
    #[cfg(test)]
    {
        cache.rebuilds += 1;
    }
    true
}

/// Updates the cache from the document and drops stale ids.
///
/// Unchanged layers and groups are skipped in O(1) via revision checks without
/// resampling or CPU group compositing.
pub(crate) fn refresh_thumbnail_cache(
    ctx: &egui::Context,
    doc: &Document,
    cache: &mut ThumbnailCache,
) {
    let mut keep: HashSet<LayerId> = HashSet::with_capacity(doc.layers().len());
    for (top, layer) in doc.layers().iter().enumerate() {
        if layer.is_group() {
            let group_rev = group_thumbnail_revision(layer);
            let group_cached = cache
                .textures
                .get(&layer.id)
                .is_some_and(|entry| entry.revision == group_rev);
            if group_cached {
                keep.insert(layer.id);
            } else if let Some(composite) = doc.composite_group(top)
                && upsert_thumbnail(
                    ctx,
                    cache,
                    layer.id,
                    group_rev,
                    &composite,
                    layer.greyout.then_some(layer.greyout_color),
                )
            {
                keep.insert(layer.id);
            }
            for child in layer.children() {
                let child_greyout = child.greyout.then_some(child.greyout_color);
                let child_rev = ThumbnailRevision::Bitmap {
                    surface: child.surface.revision(),
                    greyout: child.greyout,
                    greyout_color: child.greyout_color,
                };
                let child_cached = cache
                    .textures
                    .get(&child.id)
                    .is_some_and(|entry| entry.revision == child_rev);
                if child_cached
                    || upsert_thumbnail(ctx, cache, child.id, child_rev, &child.surface, child_greyout)
                {
                    keep.insert(child.id);
                }
            }
        } else {
            let greyout = layer.greyout.then_some(layer.greyout_color);
            let rev = ThumbnailRevision::Bitmap {
                surface: layer.surface.revision(),
                greyout: layer.greyout,
                greyout_color: layer.greyout_color,
            };
            let cached = cache
                .textures
                .get(&layer.id)
                .is_some_and(|entry| entry.revision == rev);
            if cached || upsert_thumbnail(ctx, cache, layer.id, rev, &layer.surface, greyout) {
                keep.insert(layer.id);
            }
        }
    }
    cache.textures.retain(|id, _| keep.contains(id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::{Rgba8, geom::Point};

    #[test]
    fn thumbnail_dimensions_keep_aspect_and_clamp() {
        assert_eq!(thumbnail_dimensions(100, 50), (48, 24));
        assert_eq!(thumbnail_dimensions(50, 100), (24, 48));
        assert_eq!(thumbnail_dimensions(48, 48), (48, 48));
        assert_eq!(thumbnail_dimensions(40, 20), (40, 20));
        assert_eq!(thumbnail_dimensions(1, 1), (1, 1));
        assert_eq!(thumbnail_dimensions(1000, 1), (48, 1));
        assert_eq!(thumbnail_dimensions(16384, 8192), (48, 24));
        // 0 size is rejected (placeholder in the UI).
        assert_eq!(thumbnail_dimensions(0, 10), (0, 0));
        assert_eq!(thumbnail_dimensions(10, 0), (0, 0));
        assert_eq!(thumbnail_dimensions(0, 0), (0, 0));
    }

    #[test]
    fn thumbnail_image_downscales_bilinearly() {
        let mut surface = Surface::transparent(100, 50);
        surface.fill(Rgba8::opaque(10, 20, 30));
        let image = thumbnail_image(&surface).expect("thumbnail");
        assert_eq!(image.size, [48, 24]);
        assert_eq!(image.pixels.len(), 48 * 24);
        assert_eq!(
            image.pixels[0],
            egui::Color32::from_rgba_unmultiplied(10, 20, 30, 255)
        );

        // Small images are not upscaled.
        let small = Surface::new(40, 20, Rgba8::opaque(1, 2, 3));
        let image = thumbnail_image(&small).expect("thumbnail");
        assert_eq!(image.size, [40, 20]);

        // 0 size -> None (no panic).
        let empty = Surface::new(0, 0, Rgba8::BLACK);
        assert!(thumbnail_image(&empty).is_none());
    }

    #[test]
    fn cache_refreshes_and_removes_stale_ids() {
        let ctx = egui::Context::default();
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(10, 20, 30));
        let extra = doc.add_layer("Extra");
        doc.layers_mut()[extra]
            .surface
            .fill(Rgba8::opaque(200, 100, 50));
        let mut cache = ThumbnailCache::default();

        refresh_thumbnail_cache(&ctx, &doc, &mut cache);
        assert_eq!(cache.len(), doc.layers().len());
        let id = doc.layers()[0].id;
        let texture = cache.get(id).expect("thumbnail for first layer");
        assert_eq!(texture.size(), [8, 8]);
        // Group/child surfaces can be larger: the thumbnail stays ≤ 48.
        assert!(cache.get(doc.layers()[1].id).is_some());

        // Fewer layers -> the stale id is removed.
        let mut reduced = Document::new(8, 8);
        reduced.active_layer_mut().surface.fill(Rgba8::BLACK);
        refresh_thumbnail_cache(&ctx, &reduced, &mut cache);
        assert_eq!(cache.len(), 1);
        assert!(cache.get(doc.layers()[1].id).is_none());
        assert!(cache.get(reduced.layers()[0].id).is_some());

        // Clear empties the cache.
        cache.clear();
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn cache_includes_group_composite_and_children() {
        let ctx = egui::Context::default();
        let mut doc = Document::new(6, 6);
        let group = doc.add_group("Group");
        let child = doc.add_layer_to_group(group, "Kind").expect("child");
        doc.layers_mut()[group].children_mut()[child]
            .surface
            .fill(Rgba8::opaque(1, 2, 3));
        let mut cache = ThumbnailCache::default();
        refresh_thumbnail_cache(&ctx, &doc, &mut cache);
        assert!(cache.get(doc.layers()[group].id).is_some());
        assert!(cache.get(doc.layers()[group].children()[0].id).is_some());
    }

    #[test]
    fn thumbnail_texture_updates_in_place_for_same_size() {
        let ctx = egui::Context::default();
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut().surface.fill(Rgba8::opaque(1, 2, 3));
        let mut cache = ThumbnailCache::default();
        refresh_thumbnail_cache(&ctx, &doc, &mut cache);
        let id = doc.layers()[0].id;
        let first = cache.get(id).map(|t| t.id());

        doc.active_layer_mut()
            .surface
            .set(Point::new(0, 0), Rgba8::opaque(9, 9, 9));
        refresh_thumbnail_cache(&ctx, &doc, &mut cache);
        let second = cache.get(id).map(|t| t.id());
        assert_eq!(first, second, "same id/texture is reused");
    }

    #[test]
    fn unchanged_layers_and_groups_are_not_rebuilt() {
        let ctx = egui::Context::default();
        let mut doc = Document::new(16, 16);
        let extra = doc.add_layer("Extra");
        let group = doc.add_group("Group");
        let child = doc.add_layer_to_group(group, "Child").expect("child");
        let mut cache = ThumbnailCache::default();

        refresh_thumbnail_cache(&ctx, &doc, &mut cache);
        assert_eq!(cache.rebuilds(), 4, "initial fill builds all 4 entries");

        // Unchanged document -> 0 rebuilds.
        refresh_thumbnail_cache(&ctx, &doc, &mut cache);
        assert_eq!(cache.rebuilds(), 4, "unchanged document does 0 rebuilds");

        // Mutating one top-level layer -> exactly 1 rebuild.
        doc.layers_mut()[extra]
            .surface
            .set(Point::new(1, 1), Rgba8::RED);
        refresh_thumbnail_cache(&ctx, &doc, &mut cache);
        assert_eq!(cache.rebuilds(), 5, "only mutated layer is rebuilt");

        // Toggling child visibility -> rebuilds group composite only, not child bitmap.
        doc.layers_mut()[group].children_mut()[child].visible = false;
        refresh_thumbnail_cache(&ctx, &doc, &mut cache);
        assert_eq!(cache.rebuilds(), 6, "only group composite is rebuilt");
    }
}
