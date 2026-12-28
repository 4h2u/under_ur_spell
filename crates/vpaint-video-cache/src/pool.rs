//! Fixed-budget tiled frame buffer pool with generation-checked handles.

use serde::{Deserialize, Serialize};

/// Width and height in pixels of a single square cache tile.
pub const TILE_SIZE: u32 = 256;

/// Pixel format stored in a pooled tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TileFormat {
    /// 8-bit unsigned normalized RGBA (4 bytes per pixel).
    Rgba8,
    /// 16-bit floating-point RGBA (8 bytes per pixel).
    Rgba16f,
}

impl TileFormat {
    /// Number of bytes per pixel for this format.
    #[inline]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba8 => 4,
            Self::Rgba16f => 8,
        }
    }

    /// Total byte size of one `TILE_SIZE x TILE_SIZE` tile in this format.
    #[inline]
    pub const fn tile_bytes(self) -> usize {
        (TILE_SIZE as usize) * (TILE_SIZE as usize) * self.bytes_per_pixel()
    }
}

/// Lightweight copyable handle referencing a slot inside a [`TilePool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileHandle {
    pub slot: u32,
    pub generation: u32,
    pub format: TileFormat,
}

/// Tiled description of a frame whose pixel backing lives in a [`TilePool`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameView {
    pub width: u32,
    pub height: u32,
    pub format: TileFormat,
    pub tiles_x: u32,
    pub tiles_y: u32,
    pub handles: Vec<TileHandle>,
}

impl FrameView {
    /// Computes the `(tiles_x, tiles_y)` grid dimensions for a frame size.
    #[inline]
    pub const fn grid_dims(width: u32, height: u32) -> (u32, u32) {
        (width.div_ceil(TILE_SIZE), height.div_ceil(TILE_SIZE))
    }
}

struct TileSlot {
    data: Vec<u8>,
    generation: u32,
    format: TileFormat,
    occupied: bool,
}

/// Fixed-budget allocator of fixed-size pixel tiles with generation checks.
pub struct TilePool {
    max_bytes: usize,
    used_bytes: usize,
    live_tiles: usize,
    slots: Vec<TileSlot>,
    free_rgba8: Vec<u32>,
    free_rgba16f: Vec<u32>,
}

impl TilePool {
    /// Creates a new pool whose live allocations may not exceed `max_bytes`.
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            used_bytes: 0,
            live_tiles: 0,
            slots: Vec::new(),
            free_rgba8: Vec::new(),
            free_rgba16f: Vec::new(),
        }
    }

    /// Allocates a zero-initialized tile of `format`, or returns `None` if over budget.
    pub fn alloc(&mut self, format: TileFormat) -> Option<TileHandle> {
        let need = format.tile_bytes();
        if self.used_bytes.checked_add(need)? > self.max_bytes {
            return None;
        }

        let slot_idx = if let Some(idx) = self.free_list_mut(format).pop() {
            let slot = &mut self.slots[idx as usize];
            debug_assert_eq!(slot.format, format);
            debug_assert_eq!(slot.data.len(), need);
            slot.data.fill(0);
            slot.occupied = true;
            idx
        } else if let Some(idx) = self.other_free_list_mut(format).pop() {
            let slot = &mut self.slots[idx as usize];
            slot.format = format;
            slot.data.resize(need, 0);
            slot.data.shrink_to(need);
            slot.data.fill(0);
            slot.occupied = true;
            idx
        } else {
            let idx = u32::try_from(self.slots.len()).ok()?;
            self.slots.push(TileSlot {
                data: vec![0u8; need],
                generation: 1,
                format,
                occupied: true,
            });
            idx
        };

        let generation = self.slots[slot_idx as usize].generation;
        self.used_bytes += need;
        self.live_tiles += 1;

        Some(TileHandle {
            slot: slot_idx,
            generation,
            format,
        })
    }

    /// Releases a previously allocated tile handle.
    ///
    /// Returns `false` if the handle is stale, double-freed, or mismatched.
    pub fn release(&mut self, handle: TileHandle) -> bool {
        let Some(slot) = self.slots.get_mut(handle.slot as usize) else {
            return false;
        };
        if !slot.occupied || slot.generation != handle.generation || slot.format != handle.format {
            return false;
        }

        slot.occupied = false;
        slot.generation = slot.generation.wrapping_add(1);
        if slot.generation == 0 {
            slot.generation = 1;
        }

        let freed_bytes = slot.format.tile_bytes();
        let format = slot.format;
        self.used_bytes -= freed_bytes;
        self.live_tiles -= 1;
        self.free_list_mut(format).push(handle.slot);
        true
    }

    /// Returns an immutable view of the tile bytes if `handle` is still live.
    pub fn get(&self, handle: TileHandle) -> Option<&[u8]> {
        let slot = self.slots.get(handle.slot as usize)?;
        if !slot.occupied || slot.generation != handle.generation || slot.format != handle.format {
            return None;
        }
        Some(&slot.data)
    }

    /// Returns a mutable view of the tile bytes if `handle` is still live.
    pub fn get_mut(&mut self, handle: TileHandle) -> Option<&mut [u8]> {
        let slot = self.slots.get_mut(handle.slot as usize)?;
        if !slot.occupied || slot.generation != handle.generation || slot.format != handle.format {
            return None;
        }
        Some(&mut slot.data)
    }

    /// Bytes currently occupied by live tile allocations.
    #[inline]
    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    /// Configured maximum byte budget for live tiles.
    #[inline]
    pub fn capacity_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Number of currently allocated (live) tiles.
    #[inline]
    pub fn live_tiles(&self) -> usize {
        self.live_tiles
    }

    fn free_list_mut(&mut self, format: TileFormat) -> &mut Vec<u32> {
        match format {
            TileFormat::Rgba8 => &mut self.free_rgba8,
            TileFormat::Rgba16f => &mut self.free_rgba16f,
        }
    }

    fn other_free_list_mut(&mut self, format: TileFormat) -> &mut Vec<u32> {
        match format {
            TileFormat::Rgba8 => &mut self.free_rgba16f,
            TileFormat::Rgba16f => &mut self.free_rgba8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_sizes_are_exact() {
        assert_eq!(TileFormat::Rgba8.bytes_per_pixel(), 4);
        assert_eq!(TileFormat::Rgba16f.bytes_per_pixel(), 8);
        assert_eq!(TileFormat::Rgba8.tile_bytes(), 256 * 256 * 4);
        assert_eq!(TileFormat::Rgba16f.tile_bytes(), 256 * 256 * 8);
        assert_eq!(FrameView::grid_dims(1920, 1080), (8, 5));
    }

    #[test]
    fn alloc_budget_and_generation_checks() {
        let one_rgba8 = TileFormat::Rgba8.tile_bytes();
        let mut pool = TilePool::new(one_rgba8 * 2);
        assert_eq!(pool.capacity_bytes(), one_rgba8 * 2);
        assert_eq!(pool.used_bytes(), 0);
        assert_eq!(pool.live_tiles(), 0);

        let a = pool.alloc(TileFormat::Rgba8).expect("first tile");
        let b = pool.alloc(TileFormat::Rgba8).expect("second tile");
        assert!(pool.alloc(TileFormat::Rgba8).is_none());
        assert_eq!(pool.live_tiles(), 2);
        assert_eq!(pool.used_bytes(), one_rgba8 * 2);

        pool.get_mut(a).unwrap()[0] = 0x5a;
        assert_eq!(pool.get(a).unwrap()[0], 0x5a);

        // Wrong format handle fails lookup and release.
        let bad_fmt = TileHandle {
            format: TileFormat::Rgba16f,
            ..a
        };
        assert!(pool.get(bad_fmt).is_none());
        assert!(!pool.release(bad_fmt));

        // Release invalidates stale handle and prevents double-free.
        assert!(pool.release(a));
        assert!(!pool.release(a));
        assert!(pool.get(a).is_none());
        assert_eq!(pool.live_tiles(), 1);
        assert_eq!(pool.used_bytes(), one_rgba8);

        // Reallocated slot gets a newer generation and clean zeroed bytes.
        let c = pool.alloc(TileFormat::Rgba8).expect("reused slot");
        assert_eq!(c.slot, a.slot);
        assert_ne!(c.generation, a.generation);
        assert_eq!(pool.get(c).unwrap()[0], 0);
        assert!(pool.get(a).is_none());

        assert!(pool.release(b));
        assert!(pool.release(c));
        assert_eq!(pool.live_tiles(), 0);
        assert_eq!(pool.used_bytes(), 0);
    }

    #[test]
    fn free_slots_can_be_reclaimed_across_formats() {
        let rgba16 = TileFormat::Rgba16f.tile_bytes();
        let mut pool = TilePool::new(rgba16);
        let a = pool.alloc(TileFormat::Rgba8).expect("rgba8");
        assert!(pool.release(a));
        let b = pool
            .alloc(TileFormat::Rgba16f)
            .expect("reclaimed as rgba16f");
        assert_eq!(b.slot, a.slot);
        assert_eq!(pool.get(b).unwrap().len(), rgba16);
        assert_eq!(pool.used_bytes(), rgba16);
        assert!(pool.release(b));
        assert_eq!(pool.used_bytes(), 0);
    }
}
