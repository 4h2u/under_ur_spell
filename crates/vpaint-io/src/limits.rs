//! Hard limits enforced by every entry point of this crate.
//!
//! The limits protect the editor from hostile or accidentally huge files: they
//! are checked from file headers *before* pixel buffers are allocated.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::error::IoError;

/// Maximum width and height of a single surface, in pixels.
pub const MAX_IMAGE_DIMENSION: u32 = 16_384;

/// Maximum decoded pixel data per document, in bytes (RGBA8, straight alpha).
///
/// This is both an image and a project limit. For projects every layer is
/// decoded at once, so the sum over all layers is checked.
pub const MAX_DECODED_BYTES: u64 = 512 * 1024 * 1024;

/// Maximum on-disk size of a `.vpaint` file, in bytes.
///
/// A document at the full [`MAX_DECODED_BYTES`] budget needs roughly 683 MiB of
/// Base64 encoded PNG data (4/3 overhead, before compression helps or hurts), so
/// 1 GiB leaves headroom while preventing an unbounded `fs::read`.
pub const MAX_PROJECT_FILE_BYTES: u64 = 1024 * 1024 * 1024;

/// Maximum number of layers (including groups and children) in a single document.
pub const MAX_PROJECT_LAYERS: usize = 4_096;

/// Maximum number of animation frames in a `.vpaint` project.
pub const MAX_PROJECT_ANIMATION_FRAMES: usize = 2_048;

/// Maximum number of animation tags in a `.vpaint` project.
pub const MAX_PROJECT_TAGS: usize = 1_024;

/// Maximum UTF-8 byte length of a document, layer, or tag name in a project file.
pub const MAX_NAME_BYTES: usize = 4_096;

/// Maximum uncompressed size of `stack.xml` inside an OpenRaster (`.ora`) archive.
pub const MAX_ORA_STACK_XML_BYTES: u64 = 16 * 1024 * 1024;

/// Opens `path` only if it is a regular file (never blocking on a FIFO/named
/// pipe or reading from a device file like `/dev/zero`) and its on-disk size
/// does not exceed `max_bytes`.
pub fn open_regular_file(path: &Path, max_bytes: u64) -> Result<File, IoError> {
    let path_meta = std::fs::metadata(path).map_err(|source| IoError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    if !path_meta.file_type().is_file() {
        return Err(IoError::ReadFile {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "path is not a regular file",
            ),
        });
    }
    if path_meta.len() > max_bytes {
        return Err(IoError::ProjectTooLarge {
            path: path.to_path_buf(),
            bytes: path_meta.len(),
            max: max_bytes,
        });
    }
    let file = File::open(path).map_err(|source| IoError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    let fd_meta = file.metadata().map_err(|source| IoError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    if !fd_meta.file_type().is_file() {
        return Err(IoError::ReadFile {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "opened descriptor is not a regular file",
            ),
        });
    }
    if fd_meta.len() > max_bytes {
        return Err(IoError::ProjectTooLarge {
            path: path.to_path_buf(),
            bytes: fd_meta.len(),
            max: max_bytes,
        });
    }
    Ok(file)
}

/// Reads a regular file into memory with a hard `max_bytes` cap, refusing
/// special files (FIFOs, sockets, device nodes) and avoiding huge upfront
/// pre-allocations.
pub fn read_regular_file_capped(path: &Path, max_bytes: u64) -> Result<Vec<u8>, IoError> {
    let file = open_regular_file(path, max_bytes)?;
    let hint = file
        .metadata()
        .map(|m| m.len().min(256 * 1024) as usize)
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(hint);
    let limit = max_bytes.saturating_add(1);
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|source| IoError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(IoError::ProjectTooLarge {
            path: path.to_path_buf(),
            bytes: bytes.len() as u64,
            max: max_bytes,
        });
    }
    Ok(bytes)
}

/// Bytes needed by an RGBA8 surface of the given size.
#[inline]
pub(crate) fn surface_bytes(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height) * 4
}

/// Validate a single surface against the dimension and byte budget limits.
pub(crate) fn validate_dimensions(width: u32, height: u32) -> Result<(), IoError> {
    if width == 0 || height == 0 {
        return Err(IoError::InvalidDimensions { width, height });
    }
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(IoError::DimensionTooLarge {
            width,
            height,
            max: MAX_IMAGE_DIMENSION,
        });
    }
    let bytes = surface_bytes(width, height);
    if bytes > MAX_DECODED_BYTES {
        return Err(IoError::ByteBudgetExceeded {
            bytes,
            max: MAX_DECODED_BYTES,
        });
    }
    Ok(())
}

/// Validate a whole document: per-surface limits plus the total decoded budget
/// over all surfaces in the layer tree.
///
/// Groups own a transparent placeholder surface, so a group counts as a surface
/// here just like a bitmap layer and its children do.
pub(crate) fn validate_document(width: u32, height: u32, surfaces: usize) -> Result<(), IoError> {
    validate_dimensions(width, height)?;
    let total = surface_bytes(width, height).saturating_mul(surfaces as u64);
    if total > MAX_DECODED_BYTES {
        return Err(IoError::ByteBudgetExceeded {
            bytes: total,
            max: MAX_DECODED_BYTES,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_regular_file_rejects_directories_and_oversized_files() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_sec_limits_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // Directory must be refused as non-regular file.
        assert!(open_regular_file(&dir, 1024).is_err());

        let file_path = dir.join("payload.bin");
        std::fs::write(&file_path, vec![0u8; 2048]).unwrap();
        assert!(read_regular_file_capped(&file_path, 1024).is_err());
        assert_eq!(read_regular_file_capped(&file_path, 2048).unwrap().len(), 2048);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_png_sequence_rejects_path_traversal_prefix() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_sec_seq_{}",
            std::process::id()
        ));
        let surface = vpaint_core::Surface::new(2, 2, vpaint_core::Rgba8::WHITE);
        assert!(crate::save_png_sequence(&[surface.clone()], &dir, "../escape").is_err());
        assert!(crate::save_png_sequence(&[surface.clone()], &dir, "sub/frame").is_err());
        assert!(crate::save_png_sequence(&[surface], &dir, "sub\\frame").is_err());
    }

    #[test]
    fn vpaint_project_rejects_oversized_name_bomb() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_sec_name_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("huge_name.vpaint");
        let huge_name = "A".repeat(MAX_NAME_BYTES + 1);
        let json = serde_json::json!({
            "version": 2,
            "width": 1,
            "height": 1,
            "name": huge_name,
            "layers": []
        });
        std::fs::write(&path, json.to_string()).unwrap();
        assert!(crate::load_project(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
