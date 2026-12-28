//! Hierarchical video cache primitives for the `vpaint-video` NLE workspace.

pub mod disk;
pub mod key;
pub mod lru;
pub mod pool;

use std::path::PathBuf;

use thiserror::Error;

pub use disk::DiskProxyCache;
pub use key::{CACHE_VERSION, CacheKey, CacheLevel, fnv1a_64};
pub use lru::BudgetLru;
pub use pool::{FrameView, TILE_SIZE, TileFormat, TileHandle, TilePool};

/// Errors returned by cache storage operations.
#[derive(Debug, Error)]
pub enum CacheError {
    /// Underlying filesystem error.
    #[error("cache I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Entry exceeds the configured cache quota.
    #[error("cache entry of {size} bytes exceeds maximum quota of {max_bytes} bytes")]
    EntryTooLarge { size: u64, max_bytes: u64 },
    /// Entry payload or header failed structural validation.
    #[error("corrupt cache entry at {path}: {reason}")]
    CorruptEntry { path: PathBuf, reason: String },
}
