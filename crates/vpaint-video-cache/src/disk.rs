//! Persistent directory-backed proxy cache with checksummed binary headers.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::CacheError;
use crate::key::{CACHE_VERSION, CacheKey, fnv1a_64};

const MAGIC: [u8; 4] = *b"VPX1";
const HEADER_SIZE: usize = 4 + 4 + 8 + 8;
const ENTRY_EXT: &str = "vpx";
const TMP_EXT: &str = "tmp";

struct DiskEntryMeta {
    path: PathBuf,
    size: u64,
    last_access: u64,
}

/// Persistent L3 proxy cache storing checksummed `.vpx` entries under a directory.
pub struct DiskProxyCache {
    dir: PathBuf,
    max_bytes: u64,
    bytes_used: u64,
    access_seq: u64,
    entries: HashMap<String, DiskEntryMeta>,
}

impl DiskProxyCache {
    /// Opens (or creates) a disk proxy cache directory capped at `max_bytes`.
    pub fn open(dir: PathBuf, max_bytes: u64) -> Result<Self, CacheError> {
        fs::create_dir_all(&dir)?;

        let mut cache = Self {
            dir,
            max_bytes,
            bytes_used: 0,
            access_seq: 1,
            entries: HashMap::new(),
        };
        cache.reindex_dir()?;
        Ok(cache)
    }

    /// Writes a checksummed proxy entry for `key`, atomically replacing any prior copy.
    pub fn put(&mut self, key: &CacheKey, bytes: &[u8]) -> Result<PathBuf, CacheError> {
        let payload_len = bytes.len() as u64;
        let total_size = (HEADER_SIZE as u64).saturating_add(payload_len);
        if total_size > self.max_bytes {
            return Err(CacheError::EntryTooLarge {
                size: total_size,
                max_bytes: self.max_bytes,
            });
        }

        let id = key.hex_id();
        let final_path = self.dir.join(format!("{id}.{ENTRY_EXT}"));
        let tmp_path = self
            .dir
            .join(format!("{id}.{}.{TMP_EXT}", std::process::id()));

        let checksum = fnv1a_64(bytes);
        let mut buf = Vec::with_capacity(HEADER_SIZE + bytes.len());
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&CACHE_VERSION.to_le_bytes());
        buf.extend_from_slice(&payload_len.to_le_bytes());
        buf.extend_from_slice(&checksum.to_le_bytes());
        buf.extend_from_slice(bytes);

        if let Err(err) = fs::write(&tmp_path, &buf) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        if let Err(err) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        if let Some(prev) = self.entries.remove(&id) {
            self.bytes_used = self.bytes_used.saturating_sub(prev.size);
        }
        let seq = self.next_seq();
        self.bytes_used = self.bytes_used.saturating_add(total_size);
        self.entries.insert(
            id,
            DiskEntryMeta {
                path: final_path.clone(),
                size: total_size,
                last_access: seq,
            },
        );

        self.enforce_quota();
        Ok(final_path)
    }

    /// Reads and validates the entry for `key`.
    ///
    /// Corrupt, truncated, version-mismatched, or checksum-invalid entries are
    /// removed from disk and treated as cache misses (`Ok(None)`).
    pub fn get(&mut self, key: &CacheKey) -> Result<Option<Vec<u8>>, CacheError> {
        let id = key.hex_id();
        let path = self.dir.join(format!("{id}.{ENTRY_EXT}"));

        let raw = match fs::read(&path) {
            Ok(data) => data,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                if let Some(prev) = self.entries.remove(&id) {
                    self.bytes_used = self.bytes_used.saturating_sub(prev.size);
                }
                return Ok(None);
            }
            Err(err) => return Err(err.into()),
        };

        if let Some(payload) = verify_and_extract_payload(&raw) {
            let seq = self.next_seq();
            let size = raw.len() as u64;
            match self.entries.get_mut(&id) {
                Some(meta) => {
                    meta.last_access = seq;
                    meta.size = size;
                }
                None => {
                    self.bytes_used = self.bytes_used.saturating_add(size);
                    self.entries.insert(
                        id,
                        DiskEntryMeta {
                            path,
                            size,
                            last_access: seq,
                        },
                    );
                }
            }
            Ok(Some(payload.to_vec()))
        } else {
            let _ = fs::remove_file(&path);
            if let Some(prev) = self.entries.remove(&id) {
                self.bytes_used = self.bytes_used.saturating_sub(prev.size);
            }
            Ok(None)
        }
    }

    /// Evicts least-recently-used entries until `bytes_used() <= max_bytes`.
    ///
    /// Returns the number of evicted entries.
    pub fn enforce_quota(&mut self) -> usize {
        let mut removed = 0usize;
        while self.bytes_used > self.max_bytes {
            let oldest_id = self
                .entries
                .iter()
                .min_by_key(|(_, meta)| meta.last_access)
                .map(|(id, _)| id.clone());
            let Some(id) = oldest_id else {
                self.bytes_used = 0;
                break;
            };
            if let Some(meta) = self.entries.remove(&id) {
                let _ = fs::remove_file(&meta.path);
                self.bytes_used = self.bytes_used.saturating_sub(meta.size);
                removed += 1;
            }
        }
        removed
    }

    /// Removes leftover temp files as well as corrupt, truncated, or stale-version entries.
    ///
    /// Returns the number of deleted files.
    pub fn cleanup_stale(&mut self) -> usize {
        let Ok(read_dir) = fs::read_dir(&self.dir) else {
            return 0;
        };

        let mut removed = 0usize;
        let mut kept: HashMap<String, DiskEntryMeta> = HashMap::new();
        let mut total_bytes = 0u64;

        for item in read_dir.flatten() {
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
            if ext == TMP_EXT {
                if fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
                continue;
            }
            if ext != ENTRY_EXT {
                continue;
            }

            let valid = fs::read(&path)
                .ok()
                .is_some_and(|raw| verify_and_extract_payload(&raw).is_some());
            if !valid {
                if fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
                continue;
            }

            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                let size = item.metadata().map(|m| m.len()).unwrap_or(0);
                let last_access = self
                    .entries
                    .get(stem)
                    .map(|m| m.last_access)
                    .unwrap_or_else(|| self.next_seq());
                total_bytes = total_bytes.saturating_add(size);
                kept.insert(
                    stem.to_owned(),
                    DiskEntryMeta {
                        path,
                        size,
                        last_access,
                    },
                );
            }
        }

        self.entries = kept;
        self.bytes_used = total_bytes;
        removed
    }

    /// Total on-disk bytes tracked by this cache (including binary headers).
    #[inline]
    pub fn bytes_used(&self) -> u64 {
        self.bytes_used
    }

    /// Configured maximum byte quota.
    #[inline]
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Root directory where proxy entries are stored.
    #[inline]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn next_seq(&mut self) -> u64 {
        let seq = self.access_seq;
        self.access_seq = self.access_seq.wrapping_add(1);
        seq
    }

    fn reindex_dir(&mut self) -> Result<(), CacheError> {
        let mut found: Vec<(String, PathBuf, u64, u64)> = Vec::new();
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|s| s.to_str()) != Some(ENTRY_EXT) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let meta = item.metadata()?;
            let mtime_nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            found.push((stem.to_owned(), path, meta.len(), mtime_nanos));
        }

        found.sort_by_key(|(_, _, _, mtime)| *mtime);
        let mut total = 0u64;
        for (id, path, size, _) in found {
            let seq = self.next_seq();
            total = total.saturating_add(size);
            self.entries.insert(
                id,
                DiskEntryMeta {
                    path,
                    size,
                    last_access: seq,
                },
            );
        }
        self.bytes_used = total;
        Ok(())
    }
}

fn verify_and_extract_payload(raw: &[u8]) -> Option<&[u8]> {
    if raw.len() < HEADER_SIZE {
        return None;
    }
    if raw[0..4] != MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(raw[4..8].try_into().ok()?);
    if version != CACHE_VERSION {
        return None;
    }
    let payload_len = u64::from_le_bytes(raw[8..16].try_into().ok()?);
    let expected_hash = u64::from_le_bytes(raw[16..24].try_into().ok()?);
    let payload = &raw[HEADER_SIZE..];
    if payload.len() as u64 != payload_len {
        return None;
    }
    if fnv1a_64(payload) != expected_hash {
        return None;
    }
    Some(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_cache_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "vpaint_video_cache_test_{label}_{}_{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn put_get_and_corrupt_entry_removal() {
        let dir = temp_cache_dir("corrupt");
        let mut cache = DiskProxyCache::open(dir.clone(), 4096).expect("open");
        let key = CacheKey::l3_proxy(1, 0x1234, 42, 640, 360, 0);
        let payload = b"hello proxy frame payload";

        let path = cache.put(&key, payload).expect("put");
        assert!(path.exists());
        assert_eq!(cache.bytes_used(), (HEADER_SIZE + payload.len()) as u64);
        assert_eq!(cache.get(&key).expect("get").as_deref(), Some(&payload[..]));

        // Corrupt a byte in the payload -> get must remove file and return None.
        let mut raw = fs::read(&path).expect("read raw");
        *raw.last_mut().unwrap() ^= 0xff;
        fs::write(&path, raw).expect("write corrupt");

        assert_eq!(cache.get(&key).expect("get corrupt"), None);
        assert!(!path.exists());
        assert_eq!(cache.bytes_used(), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_version_and_temp_cleanup() {
        let dir = temp_cache_dir("stale");
        let mut cache = DiskProxyCache::open(dir.clone(), 4096).expect("open");
        let good_key = CacheKey::l3_proxy(1, 1, 0, 320, 180, 0);
        let old_key = CacheKey::l3_proxy(1, 1, 1, 320, 180, 0);

        let good_path = cache.put(&good_key, b"good").expect("put good");
        let old_path = cache.put(&old_key, b"old").expect("put old");

        // Rewrite old_path header with a stale cache version.
        let mut raw = fs::read(&old_path).expect("read old");
        raw[4..8].copy_from_slice(&(CACHE_VERSION + 99).to_le_bytes());
        fs::write(&old_path, raw).expect("write stale");

        // Drop a stray temp file.
        let tmp_path = dir.join("stray.tmp");
        fs::write(&tmp_path, b"partial").expect("write tmp");

        let removed = cache.cleanup_stale();
        assert_eq!(removed, 2);
        assert!(good_path.exists());
        assert!(!old_path.exists());
        assert!(!tmp_path.exists());
        assert_eq!(cache.bytes_used(), (HEADER_SIZE + 4) as u64);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn quota_evicts_oldest_entries() {
        let dir = temp_cache_dir("quota");
        let entry_size = (HEADER_SIZE + 16) as u64;
        let mut cache = DiskProxyCache::open(dir.clone(), entry_size * 2).expect("open");

        let k1 = CacheKey::l3_proxy(1, 1, 1, 64, 64, 0);
        let k2 = CacheKey::l3_proxy(1, 1, 2, 64, 64, 0);
        let k3 = CacheKey::l3_proxy(1, 1, 3, 64, 64, 0);

        cache.put(&k1, &[1u8; 16]).expect("k1");
        cache.put(&k2, &[2u8; 16]).expect("k2");
        // Promote k1 by reading it so k2 is evicted on k3 insert.
        assert!(cache.get(&k1).expect("get k1").is_some());

        cache.put(&k3, &[3u8; 16]).expect("k3");
        assert!(cache.bytes_used() <= entry_size * 2);
        assert!(cache.get(&k2).expect("get k2").is_none());
        assert!(cache.get(&k1).expect("get k1").is_some());
        assert!(cache.get(&k3).expect("get k3").is_some());

        // Oversized item is rejected cleanly.
        let huge = CacheKey::l3_proxy(1, 1, 4, 64, 64, 0);
        assert!(matches!(
            cache.put(&huge, &[0u8; 256]),
            Err(CacheError::EntryTooLarge { .. })
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
