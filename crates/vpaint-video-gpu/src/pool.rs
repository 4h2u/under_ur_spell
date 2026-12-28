//! Epoch-based GPU texture pool to avoid per-frame `create_texture` churn.

use std::collections::HashMap;

/// Cache key describing an interchangeable GPU texture allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TexturePoolKey {
    pub width: u32,
    pub height: u32,
    pub format: wgpu::TextureFormat,
    pub usage: wgpu::TextureUsages,
}

/// Lightweight identifier referencing a texture acquired from [`TexturePool`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PooledTextureHandle {
    pub id: u64,
    pub key: TexturePoolKey,
}

/// Owned texture lease returned by [`TexturePool::acquire`].
///
/// Call [`TexturePool::release`] after encoding/submitting GPU work that uses this texture
/// so its backing allocation can be reused once `ready_epoch` is reached.
#[derive(Debug)]
pub struct PooledTexture {
    pub handle: PooledTextureHandle,
    pub texture: wgpu::Texture,
}

impl PooledTexture {
    /// Creates a default full-resource texture view.
    #[must_use]
    pub fn default_view(&self) -> wgpu::TextureView {
        self.texture
            .create_view(&wgpu::TextureViewDescriptor::default())
    }
}

#[derive(Debug)]
struct IdleEntry {
    handle: PooledTextureHandle,
    texture: wgpu::Texture,
    ready_epoch: u64,
    last_used_epoch: u64,
}

/// Reuses idle [`wgpu::Texture`] allocations keyed by [`TexturePoolKey`] with epoch-based retirement.
#[derive(Debug, Default)]
pub struct TexturePool {
    current_epoch: u64,
    next_id: u64,
    alloc_count: u64,
    reuse_count: u64,
    idle: HashMap<TexturePoolKey, Vec<IdleEntry>>,
}

impl TexturePool {
    /// Creates an empty texture pool.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Advances the pool's current frame epoch.
    ///
    /// Any idle texture released with `ready_epoch <= epoch` becomes eligible for reuse.
    pub fn begin_frame(&mut self, epoch: u64) {
        self.current_epoch = epoch;
    }

    /// Returns the pool's current frame epoch.
    #[must_use]
    pub fn current_epoch(&self) -> u64 {
        self.current_epoch
    }

    /// Acquires a texture matching `key`, reusing an idle ready allocation when available.
    pub fn acquire(&mut self, device: &wgpu::Device, key: TexturePoolKey) -> PooledTexture {
        if let Some(bucket) = self.idle.get_mut(&key)
            && let Some(pos) = bucket
                .iter()
                .position(|entry| entry.ready_epoch <= self.current_epoch)
        {
            let entry = bucket.swap_remove(pos);
            self.reuse_count += 1;
            return PooledTexture {
                handle: entry.handle,
                texture: entry.texture,
            };
        }

        let id = self.next_id;
        self.next_id += 1;
        self.alloc_count += 1;

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vpaint-video pooled texture"),
            size: wgpu::Extent3d {
                width: key.width.max(1),
                height: key.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: key.format,
            usage: key.usage,
            view_formats: &[],
        });

        PooledTexture {
            handle: PooledTextureHandle { id, key },
            texture,
        }
    }

    /// Returns a texture to the pool, making it eligible for reuse at `ready_epoch`.
    pub fn release(&mut self, tex: PooledTexture, ready_epoch: u64) {
        let entry = IdleEntry {
            handle: tex.handle,
            texture: tex.texture,
            ready_epoch,
            last_used_epoch: self.current_epoch,
        };
        self.idle.entry(tex.handle.key).or_default().push(entry);
    }

    /// Drops all idle textures whose `last_used_epoch < epoch`, returning the evicted count.
    pub fn evict_unused_before(&mut self, epoch: u64) -> usize {
        let mut evicted = 0usize;
        self.idle.retain(|_, bucket| {
            let before = bucket.len();
            bucket.retain(|entry| entry.last_used_epoch >= epoch);
            evicted += before - bucket.len();
            !bucket.is_empty()
        });
        evicted
    }

    /// Total number of `wgpu::Texture` allocations performed by this pool.
    #[must_use]
    pub fn alloc_count(&self) -> u64 {
        self.alloc_count
    }

    /// Total number of acquisitions satisfied by reusing an idle texture.
    #[must_use]
    pub fn reuse_count(&self) -> u64 {
        self.reuse_count
    }

    /// Total number of idle textures currently cached.
    #[must_use]
    pub fn idle_count(&self) -> usize {
        self.idle.values().map(Vec::len).sum()
    }

    /// Releases all idle textures immediately.
    pub fn clear(&mut self) {
        self.idle.clear();
    }
}
