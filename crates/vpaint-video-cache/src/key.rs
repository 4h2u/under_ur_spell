//! Deterministic cache keys and 64-bit FNV-1a content hashing.

use serde::{Deserialize, Serialize};

/// Schema version baked into every cache key and disk proxy header.
pub const CACHE_VERSION: u32 = 1;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Tier of the hierarchical video cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum CacheLevel {
    /// Final composited timeline frame.
    L0Composite = 0,
    /// Raw decoded source media frame.
    L1DecodedFrame = 1,
    /// Rendered spatial tile for a frame.
    L2RenderTile = 2,
    /// Persistent on-disk proxy frame/chunk.
    L3DiskProxy = 3,
}

/// Content-addressed identifier for any cached video artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CacheKey {
    pub level: CacheLevel,
    pub cache_version: u32,
    pub media_id: u64,
    pub source_hash: u64,
    pub edit_hash: u64,
    pub timeline_version: u64,
    pub frame_or_tick: i64,
    pub width: u32,
    pub height: u32,
    pub color_space: u8,
    pub tile_x: u16,
    pub tile_y: u16,
}

impl CacheKey {
    /// Constructs a key for an L0 composited timeline frame.
    pub fn l0_composite(
        timeline_version: u64,
        edit_hash: u64,
        tick: i64,
        width: u32,
        height: u32,
        color_space: u8,
    ) -> Self {
        Self {
            level: CacheLevel::L0Composite,
            cache_version: CACHE_VERSION,
            media_id: 0,
            source_hash: 0,
            edit_hash,
            timeline_version,
            frame_or_tick: tick,
            width,
            height,
            color_space,
            tile_x: 0,
            tile_y: 0,
        }
    }

    /// Constructs a key for an L1 decoded source frame.
    pub fn l1_decoded(
        media_id: u64,
        source_hash: u64,
        frame: i64,
        width: u32,
        height: u32,
        color_space: u8,
    ) -> Self {
        Self {
            level: CacheLevel::L1DecodedFrame,
            cache_version: CACHE_VERSION,
            media_id,
            source_hash,
            edit_hash: 0,
            timeline_version: 0,
            frame_or_tick: frame,
            width,
            height,
            color_space,
            tile_x: 0,
            tile_y: 0,
        }
    }

    /// Constructs a key for an L2 rendered tile.
    #[allow(clippy::too_many_arguments)]
    pub fn l2_tile(
        media_id: u64,
        source_hash: u64,
        edit_hash: u64,
        frame: i64,
        width: u32,
        height: u32,
        color_space: u8,
        tile_x: u16,
        tile_y: u16,
    ) -> Self {
        Self {
            level: CacheLevel::L2RenderTile,
            cache_version: CACHE_VERSION,
            media_id,
            source_hash,
            edit_hash,
            timeline_version: 0,
            frame_or_tick: frame,
            width,
            height,
            color_space,
            tile_x,
            tile_y,
        }
    }

    /// Constructs a key for an L3 persistent disk proxy entry.
    pub fn l3_proxy(
        media_id: u64,
        source_hash: u64,
        frame: i64,
        width: u32,
        height: u32,
        color_space: u8,
    ) -> Self {
        Self {
            level: CacheLevel::L3DiskProxy,
            cache_version: CACHE_VERSION,
            media_id,
            source_hash,
            edit_hash: 0,
            timeline_version: 0,
            frame_or_tick: frame,
            width,
            height,
            color_space,
            tile_x: 0,
            tile_y: 0,
        }
    }

    /// Computes a stable 64-bit FNV-1a hash across all key fields.
    pub fn content_hash(&self) -> u64 {
        let mut h = FNV_OFFSET_BASIS;
        h = fnv1a_update(h, &[self.level as u8]);
        h = fnv1a_update(h, &self.cache_version.to_le_bytes());
        h = fnv1a_update(h, &self.media_id.to_le_bytes());
        h = fnv1a_update(h, &self.source_hash.to_le_bytes());
        h = fnv1a_update(h, &self.edit_hash.to_le_bytes());
        h = fnv1a_update(h, &self.timeline_version.to_le_bytes());
        h = fnv1a_update(h, &self.frame_or_tick.to_le_bytes());
        h = fnv1a_update(h, &self.width.to_le_bytes());
        h = fnv1a_update(h, &self.height.to_le_bytes());
        h = fnv1a_update(h, &[self.color_space]);
        h = fnv1a_update(h, &self.tile_x.to_le_bytes());
        h = fnv1a_update(h, &self.tile_y.to_le_bytes());
        h
    }

    /// Returns the 16-character lowercase hexadecimal content hash.
    pub fn hex_id(&self) -> String {
        format!("{:016x}", self.content_hash())
    }
}

/// Computes a stable 64-bit FNV-1a digest over raw bytes.
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    fnv1a_update(FNV_OFFSET_BASIS, bytes)
}

#[inline]
fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_populate_expected_levels_and_version() {
        let l0 = CacheKey::l0_composite(7, 0xaa, 120, 1920, 1080, 1);
        assert_eq!(l0.level, CacheLevel::L0Composite);
        assert_eq!(l0.cache_version, CACHE_VERSION);
        assert_eq!(l0.timeline_version, 7);
        assert_eq!(l0.frame_or_tick, 120);

        let l1 = CacheKey::l1_decoded(42, 0xbb, 15, 1920, 1080, 2);
        assert_eq!(l1.level, CacheLevel::L1DecodedFrame);
        assert_eq!(l1.media_id, 42);
        assert_eq!(l1.source_hash, 0xbb);

        let l2 = CacheKey::l2_tile(42, 0xbb, 0xcc, 15, 1920, 1080, 2, 3, 4);
        assert_eq!(l2.level, CacheLevel::L2RenderTile);
        assert_eq!((l2.tile_x, l2.tile_y), (3, 4));

        let l3 = CacheKey::l3_proxy(42, 0xbb, 15, 640, 360, 0);
        assert_eq!(l3.level, CacheLevel::L3DiskProxy);
        assert_eq!((l3.width, l3.height), (640, 360));
    }

    #[test]
    fn content_hash_is_stable_and_sensitive_to_every_field() {
        let base = CacheKey::l2_tile(1, 2, 3, 4, 1920, 1080, 5, 6, 7);
        assert_eq!(base.content_hash(), base.content_hash());
        assert_eq!(base.hex_id().len(), 16);
        assert!(base.hex_id().chars().all(|c| c.is_ascii_hexdigit()));

        let mut changed = base;
        changed.level = CacheLevel::L1DecodedFrame;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.cache_version += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.media_id += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.source_hash += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.edit_hash += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.timeline_version += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.frame_or_tick += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.width += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.height += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.color_space += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.tile_x += 1;
        assert_ne!(base.content_hash(), changed.content_hash());

        let mut changed = base;
        changed.tile_y += 1;
        assert_ne!(base.content_hash(), changed.content_hash());
    }

    #[test]
    fn fnv1a_matches_known_test_vectors() {
        assert_eq!(fnv1a_64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a_64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a_64(b"foobar"), 0x8594_4171_f739_67e8);
    }
}
