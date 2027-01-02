//! Best-effort PSD composite import: 8-bit RGB/RGBA, raw or PackBits RLE.
//! Layered PSD internals are intentionally not claimed as supported.

use crate::limits::{MAX_PROJECT_FILE_BYTES, validate_dimensions};
use std::io::Read;
use std::path::Path;
use vpaint_core::{Document, Rgba8, Surface};

pub fn is_psd_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("psd"))
}

fn u16_be(data: &[u8], offset: usize) -> anyhow::Result<u16> {
    Ok(u16::from_be_bytes(
        data.get(offset..offset + 2)
            .ok_or_else(|| anyhow::anyhow!("PSD: truncated"))?
            .try_into()?,
    ))
}
fn u32_be(data: &[u8], offset: usize) -> anyhow::Result<u32> {
    Ok(u32::from_be_bytes(
        data.get(offset..offset + 4)
            .ok_or_else(|| anyhow::anyhow!("PSD: truncated"))?
            .try_into()?,
    ))
}

fn packbits_into(data: &[u8], expected: usize, out: &mut Vec<u8>) -> anyhow::Result<()> {
    out.clear();
    let mut cursor = 0;
    while cursor < data.len() && out.len() < expected {
        let header = data[cursor] as i8;
        cursor += 1;
        match header {
            0..=127 => {
                let count = header as usize + 1;
                let end = cursor
                    .checked_add(count)
                    .ok_or_else(|| anyhow::anyhow!("PSD RLE overflow"))?;
                if out.len() + count > expected {
                    return Err(anyhow::anyhow!("PSD: RLE size mismatch"));
                }
                out.extend_from_slice(
                    data.get(cursor..end)
                        .ok_or_else(|| anyhow::anyhow!("PSD: truncated RLE literal"))?,
                );
                cursor = end;
            }
            -127..=-1 => {
                let count = (1i16 - header as i16) as usize;
                let value = *data
                    .get(cursor)
                    .ok_or_else(|| anyhow::anyhow!("PSD: truncated RLE repeat"))?;
                cursor += 1;
                if out.len() + count > expected {
                    return Err(anyhow::anyhow!("PSD: RLE size mismatch"));
                }
                out.resize(out.len() + count, value);
            }
            -128 => {}
        }
    }
    if out.len() != expected {
        return Err(anyhow::anyhow!("PSD: RLE size mismatch"));
    }
    Ok(())
}

fn load_psd_bytes(data: &[u8]) -> anyhow::Result<Document> {
    if !data.starts_with(b"8BPS") || u16_be(data, 4)? != 1 {
        return Err(anyhow::anyhow!("PSD: unsupported signature/version"));
    }
    let channels = u16_be(data, 12)? as usize;
    let height = u32_be(data, 14)?;
    let width = u32_be(data, 18)?;
    validate_dimensions(width, height)?;
    if u16_be(data, 22)? != 8 || u16_be(data, 24)? != 3 {
        return Err(anyhow::anyhow!(
            "PSD: only 8-bit RGB composites are supported"
        ));
    }
    if channels != 3 && channels != 4 {
        return Err(anyhow::anyhow!(
            "PSD: only RGB/RGBA composites are supported"
        ));
    }
    let mut offset = 26;
    for _ in 0..3 {
        let length = u32_be(data, offset)? as usize;
        offset = offset
            .checked_add(4 + length)
            .ok_or_else(|| anyhow::anyhow!("PSD: section overflow"))?;
        if offset > data.len() {
            return Err(anyhow::anyhow!("PSD: truncated section"));
        }
    }
    let compression = u16_be(data, offset)?;
    offset += 2;
    let plane = width as usize * height as usize;
    let total = plane
        .checked_mul(channels)
        .ok_or_else(|| anyhow::anyhow!("PSD: size overflow"))?;
    let planar: std::borrow::Cow<'_, [u8]> = match compression {
        0 => std::borrow::Cow::Borrowed(
            data.get(offset..offset + total)
                .ok_or_else(|| anyhow::anyhow!("PSD: truncated raw composite"))?,
        ),
        1 => {
            let counts = channels
                .checked_mul(height as usize)
                .ok_or_else(|| anyhow::anyhow!("PSD: row overflow"))?;
            let table_bytes = counts
                .checked_mul(2)
                .ok_or_else(|| anyhow::anyhow!("PSD: table overflow"))?;
            let table = data
                .get(offset..offset.checked_add(table_bytes).ok_or_else(|| anyhow::anyhow!("PSD: table overflow"))?)
                .ok_or_else(|| anyhow::anyhow!("PSD: missing RLE row table"))?;
            offset += table_bytes;
            // PackBits expands at most 128x (2 bytes -> 128 bytes); reject impossible totals before allocating.
            let remaining = data.len().saturating_sub(offset);
            if remaining.saturating_mul(128) < total {
                return Err(anyhow::anyhow!("PSD: truncated RLE payload"));
            }
            let mut output = Vec::with_capacity(total.min(256 * 1024));
            let mut row_buf = Vec::with_capacity(width as usize);
            for row in 0..counts {
                let length = u16::from_be_bytes([table[row * 2], table[row * 2 + 1]]) as usize;
                let end = offset
                    .checked_add(length)
                    .ok_or_else(|| anyhow::anyhow!("PSD: RLE overflow"))?;
                let encoded = data
                    .get(offset..end)
                    .ok_or_else(|| anyhow::anyhow!("PSD: truncated RLE row"))?;
                packbits_into(encoded, width as usize, &mut row_buf)?;
                output.extend_from_slice(&row_buf);
                offset = end;
            }
            std::borrow::Cow::Owned(output)
        }
        _ => {
            return Err(anyhow::anyhow!(
                "PSD: unsupported compression {compression}"
            ));
        }
    };
    let mut pixels = Vec::with_capacity(plane);
    let r_plane = &planar[..plane];
    let g_plane = &planar[plane..plane * 2];
    let b_plane = &planar[plane * 2..plane * 3];
    if channels == 4 {
        let a_plane = &planar[plane * 3..plane * 4];
        for index in 0..plane {
            pixels.push(Rgba8::new(
                r_plane[index],
                g_plane[index],
                b_plane[index],
                a_plane[index],
            ));
        }
    } else {
        for index in 0..plane {
            pixels.push(Rgba8::new(
                r_plane[index],
                g_plane[index],
                b_plane[index],
                255,
            ));
        }
    }
    let surface = Surface::from_pixels(width, height, pixels)
        .ok_or_else(|| anyhow::anyhow!("PSD: invalid pixels"))?;
    Ok(Document::from_surface(surface, "PSD composite"))
}

pub fn load_psd(path: &Path) -> anyhow::Result<Document> {
    let bytes = match crate::limits::read_regular_file_capped(path, MAX_PROJECT_FILE_BYTES) {
        Ok(b) => b,
        Err(crate::error::IoError::ProjectTooLarge { .. }) => {
            return Err(anyhow::anyhow!("PSD file exceeds the on-disk size limit"));
        }
        Err(err) => return Err(err.into()),
    };
    let mut doc = load_psd_bytes(&bytes)?;
    doc.name = crate::image_io::document_name(path);
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_document() -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"8BPS");
        data.extend_from_slice(&1u16.to_be_bytes());
        data.extend_from_slice(&[0; 6]);
        data.extend_from_slice(&3u16.to_be_bytes());
        data.extend_from_slice(&1u32.to_be_bytes());
        data.extend_from_slice(&2u32.to_be_bytes());
        data.extend_from_slice(&8u16.to_be_bytes());
        data.extend_from_slice(&3u16.to_be_bytes());
        data.extend_from_slice(&[0; 12]);
        data.extend_from_slice(&0u16.to_be_bytes());
        data.extend_from_slice(&[255, 0, 0, 255, 0, 0]);
        data
    }

    #[test]
    fn psd_reads_raw_rgb_composite() {
        let bytes = raw_document();
        assert!(bytes.starts_with(b"8BPS"), "{:?}", &bytes[..8]);
        assert_eq!(u16_be(&bytes, 4).expect("version"), 1);
        let doc = load_psd_bytes(&bytes).expect("PSD");
        assert_eq!((doc.width(), doc.height()), (2, 1));
        assert_eq!(
            doc.active_layer().surface.get(vpaint_core::Point::ZERO),
            Some(Rgba8::RED)
        );
        assert_eq!(
            doc.active_layer()
                .surface
                .get(vpaint_core::Point::new(1, 0)),
            Some(Rgba8::GREEN)
        );
    }

    #[test]
    fn psd_rejects_unsupported_depth() {
        let mut data = raw_document();
        data[22] = 16;
        assert!(load_psd_bytes(&data).is_err());
    }

    #[test]
    fn psd_rejects_oversized_file_from_metadata_before_reading() {
        let path =
            std::env::temp_dir().join(format!("vpaint-oversized-{}.psd", std::process::id()));
        let file = std::fs::File::create(&path).expect("sparse");
        file.set_len(MAX_PROJECT_FILE_BYTES + 1)
            .expect("sparse length");
        assert!(
            load_psd(&path)
                .expect_err("size")
                .to_string()
                .contains("size limit")
        );
        let _ = std::fs::remove_file(path);
    }
}
