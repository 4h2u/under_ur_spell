//! Animated GIF import/export and optional animated WebP via `img2webp`.

use image::{
    AnimationDecoder, Delay, Frame, RgbaImage,
    codecs::gif::{GifDecoder, GifEncoder, Repeat},
};
use std::{
    fs::File,
    io::BufReader,
    path::Path,
    time::Duration,
};
use vpaint_core::Surface;

use crate::limits::{MAX_DECODED_BYTES, validate_dimensions};

/// Maximum number of frames decoded from a single animated GIF.
const MAX_GIF_FRAMES: usize = 2048;

/// Repeat mode for exported GIF animations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GifRepeatMode {
    Infinite,
    Once,
    Count(u16),
}

impl Default for GifRepeatMode {
    fn default() -> Self {
        Self::Infinite
    }
}

/// Export options for animated GIFs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GifExportOptions {
    /// Loop behavior (`Infinite`, `Once`, or `Count(n)`).
    pub repeat: GifRepeatMode,
    /// NeuQuant speed (`1` = best color quality, `10` = balanced, `30` = fastest).
    pub speed: i32,
    /// Merge identical consecutive frames by summing their delays (reduces file size).
    pub dedupe_consecutive: bool,
}

impl Default for GifExportOptions {
    fn default() -> Self {
        Self {
            repeat: GifRepeatMode::Infinite,
            speed: 10,
            dedupe_consecutive: true,
        }
    }
}

fn validate_frames(frames: &[Surface], delays_ms: &[u32]) -> anyhow::Result<(u32, u32)> {
    if frames.is_empty() || frames.len() != delays_ms.len() {
        return Err(anyhow::anyhow!(
            "Animation: frames and delays must have equal nonzero lengths"
        ));
    }
    let dimensions = (frames[0].width(), frames[0].height());
    if dimensions.0 == 0 || dimensions.1 == 0 {
        return Err(anyhow::anyhow!(
            "Animation: frames must have nonzero dimensions"
        ));
    }
    if frames
        .iter()
        .any(|frame| (frame.width(), frame.height()) != dimensions)
    {
        return Err(anyhow::anyhow!(
            "Animation: all frames must have identical dimensions"
        ));
    }
    Ok(dimensions)
}

/// Decodes every frame (and its delay in milliseconds) of an animated GIF.
///
/// Uses `image::codecs::gif::GifDecoder`'s full animation compositor so
/// disposal methods, sub-frame offsets, and transparency are resolved into
/// full-canvas RGBA surfaces.
pub fn load_gif_animation(path: &Path) -> anyhow::Result<Vec<(Surface, u32)>> {
    use image::{ImageDecoder, Limits};
    let file = crate::limits::open_regular_file(path, crate::limits::MAX_PROJECT_FILE_BYTES)?;
    let reader = BufReader::new(file);
    let mut decoder = GifDecoder::new(reader)?;
    let (screen_w, screen_h) = decoder.dimensions();
    validate_dimensions(screen_w, screen_h)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(crate::limits::MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(crate::limits::MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    decoder.set_limits(limits)?;
    let mut frames_out = Vec::new();
    let mut total_bytes: u64 = 0;

    for frame_result in decoder.into_frames() {
        if frames_out.len() >= MAX_GIF_FRAMES {
            return Err(anyhow::anyhow!(
                "GIF animation exceeds maximum supported frame count ({MAX_GIF_FRAMES})"
            ));
        }
        let frame = frame_result?;
        let delay = frame.delay();
        let (numer, denom) = delay.numer_denom_ms();
        let delay_ms = if denom == 0 {
            100
        } else {
            let ms = numer / denom;
            if ms == 0 { 100 } else { ms.clamp(10, 10_000) }
        };
        let rgba = frame.into_buffer();
        let width = rgba.width();
        let height = rgba.height();
        validate_dimensions(width, height)?;
        let frame_bytes = (width as u64)
            .saturating_mul(height as u64)
            .saturating_mul(4);
        total_bytes = total_bytes.saturating_add(frame_bytes);
        if total_bytes > MAX_DECODED_BYTES {
            return Err(anyhow::anyhow!(
                "GIF animation exceeds maximum decoded memory budget"
            ));
        }
        let surface = crate::image_io::surface_from_rgba(width, height, rgba.into_raw())?;
        frames_out.push((surface, delay_ms));
    }

    if frames_out.is_empty() {
        return Err(anyhow::anyhow!("GIF animation contains no frames"));
    }
    Ok(frames_out)
}

/// Collapses identical consecutive frames by summing their delays (capped at 10s).
pub fn optimize_consecutive_frames<'a>(
    frames: &'a [Surface],
    delays_ms: &[u32],
) -> Vec<(&'a Surface, u32)> {
    let mut out: Vec<(&'a Surface, u32)> = Vec::with_capacity(frames.len());
    for (surface, &delay) in frames.iter().zip(delays_ms) {
        let clamped_delay = delay.max(10);
        if let Some((prev_surface, prev_delay)) = out.last_mut()
            && prev_surface.width() == surface.width()
            && prev_surface.height() == surface.height()
            && (prev_surface.revision() == surface.revision()
                || prev_surface.as_bytes() == surface.as_bytes())
        {
            *prev_delay = prev_delay.saturating_add(clamped_delay).min(10_000);
            continue;
        }
        out.push((surface, clamped_delay));
    }
    out
}

pub fn save_gif_animation(
    frames: &[Surface],
    delays_ms: &[u32],
    path: &Path,
    looped: bool,
) -> anyhow::Result<()> {
    let options = GifExportOptions {
        repeat: if looped {
            GifRepeatMode::Infinite
        } else {
            GifRepeatMode::Once
        },
        speed: 10,
        dedupe_consecutive: false,
    };
    save_gif_animation_with_options(frames, delays_ms, path, &options)?;
    Ok(())
}

/// Saves an animated GIF with configurable quality speed, repeat mode, and
/// optional consecutive-frame deduplication. Returns the written file size in bytes.
pub fn save_gif_animation_with_options(
    frames: &[Surface],
    delays_ms: &[u32],
    path: &Path,
    options: &GifExportOptions,
) -> anyhow::Result<usize> {
    validate_frames(frames, delays_ms)?;
    let prepared: Vec<(&Surface, u32)> = if options.dedupe_consecutive && frames.len() > 1 {
        optimize_consecutive_frames(frames, delays_ms)
    } else {
        frames
            .iter()
            .zip(delays_ms)
            .map(|(s, &d)| (s, d.max(10)))
            .collect()
    };

    let speed = options.speed.clamp(1, 30);
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new_with_speed(&mut bytes, speed);
        let repeat = match options.repeat {
            GifRepeatMode::Infinite => Repeat::Infinite,
            GifRepeatMode::Once => Repeat::Finite(0),
            GifRepeatMode::Count(n) => Repeat::Finite(n.saturating_sub(1)),
        };
        encoder.set_repeat(repeat)?;
        for (surface, delay) in prepared {
            let image = RgbaImage::from_raw(
                surface.width(),
                surface.height(),
                surface.as_bytes().to_vec(),
            )
            .ok_or_else(|| anyhow::anyhow!("Animation: invalid RGBA frame"))?;
            let frame = Frame::from_parts(
                image,
                0,
                0,
                Delay::from_saturating_duration(Duration::from_millis(delay.max(10) as u64)),
            );
            encoder.encode_frame(frame)?;
        }
    }
    let len = bytes.len();
    crate::atomic::write_atomic(path, &bytes)?;
    Ok(len)
}

pub fn save_webp_animation(
    frames: &[Surface],
    delays_ms: &[u32],
    path: &Path,
    looped: bool,
) -> anyhow::Result<()> {
    validate_frames(frames, delays_ms)?;
    let dir = std::env::temp_dir().join(format!(
        "vpaint-webp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir)?;
    let output_temp = crate::external::TempPath::reserve(
        crate::external::target_directory(path),
        "animation",
        "webp",
    )?;
    let result = (|| -> anyhow::Result<()> {
        let mut command = std::process::Command::new("img2webp");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command.arg("-loop").arg(if looped { "0" } else { "1" });
        let png_bytes: Vec<Result<Vec<u8>, image::ImageError>> = {
            let max_threads = std::thread::available_parallelism()
                .map_or(1, usize::from)
                .clamp(1, 8)
                .min(frames.len().max(1));
            if max_threads <= 1 || frames.len() <= 1 {
                frames.iter().map(crate::image_io::encode_png).collect()
            } else {
                let mut results: Vec<Option<Result<Vec<u8>, image::ImageError>>> =
                    (0..frames.len()).map(|_| None).collect();
                let chunk = frames.len().div_ceil(max_threads);
                std::thread::scope(|scope| {
                    for (ci, slot_slice) in results.chunks_mut(chunk).enumerate() {
                        let start = ci * chunk;
                        let end = (start + slot_slice.len()).min(frames.len());
                        let fslice = &frames[start..end];
                        scope.spawn(move || {
                            for (slot, surface) in slot_slice.iter_mut().zip(fslice) {
                                *slot = Some(crate::image_io::encode_png(surface));
                            }
                        });
                    }
                });
                results.into_iter().map(|r| r.expect("frame encoded")).collect()
            }
        };
        for (index, (encoded, delay)) in png_bytes.into_iter().zip(delays_ms).enumerate() {
            let png = dir.join(format!("frame-{index:04}.png"));
            std::fs::write(&png, encoded?)?;
            command.arg("-d").arg((*delay).max(10).to_string()).arg(png);
        }
        let status = command.arg("-o").arg(output_temp.path()).status()?;
        if !status.success() {
            return Err(anyhow::anyhow!("img2webp exited with {status}"));
        }
        crate::external::require_tool_output("img2webp", output_temp.path())?;
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && meta.file_type().is_file()
        {
            let _ = std::fs::set_permissions(output_temp.path(), meta.permissions());
        }
        std::fs::rename(output_temp.path(), path)?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) -> anyhow::Result<()> {
    let length = u32::try_from(data.len())
        .map_err(|_| anyhow::anyhow!("APNG chunk payload exceeds 4 GiB limit"))?;
    let mut crc = flate2::Crc::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
    Ok(())
}

/// Extracts the raw `IHDR` payload and all `IDAT` payloads from an encoded PNG stream.
fn extract_png_ihdr_and_idats(png: &[u8]) -> anyhow::Result<(Vec<u8>, Vec<Vec<u8>>)> {
    if png.get(..8) != Some(&PNG_SIGNATURE) {
        return Err(anyhow::anyhow!("APNG: encoded frame is missing PNG signature"));
    }
    let mut pos = 8usize;
    let mut ihdr: Option<Vec<u8>> = None;
    let mut idats: Vec<Vec<u8>> = Vec::new();
    while pos + 12 <= png.len() {
        let length = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]])
            as usize;
        let kind = &png[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(length)
            .ok_or_else(|| anyhow::anyhow!("APNG: PNG chunk length overflow"))?;
        if data_end + 4 > png.len() {
            return Err(anyhow::anyhow!("APNG: truncated PNG chunk"));
        }
        let data = &png[data_start..data_end];
        if kind == b"IHDR" {
            ihdr = Some(data.to_vec());
        } else if kind == b"IDAT" {
            idats.push(data.to_vec());
        } else if kind == b"IEND" {
            break;
        }
        pos = data_end + 4;
    }
    let ihdr = ihdr.ok_or_else(|| anyhow::anyhow!("APNG: encoded frame missing IHDR chunk"))?;
    if idats.is_empty() {
        return Err(anyhow::anyhow!("APNG: encoded frame missing IDAT chunk"));
    }
    Ok((ihdr, idats))
}

fn encode_fctl_payload(
    sequence_number: u32,
    width: u32,
    height: u32,
    delay_ms: u32,
) -> [u8; 26] {
    let delay_num = delay_ms.clamp(10, u16::MAX as u32) as u16;
    let delay_den: u16 = 1000;
    let mut buf = [0u8; 26];
    buf[0..4].copy_from_slice(&sequence_number.to_be_bytes());
    buf[4..8].copy_from_slice(&width.to_be_bytes());
    buf[8..12].copy_from_slice(&height.to_be_bytes());
    buf[12..16].copy_from_slice(&0u32.to_be_bytes()); // x_offset
    buf[16..20].copy_from_slice(&0u32.to_be_bytes()); // y_offset
    buf[20..22].copy_from_slice(&delay_num.to_be_bytes());
    buf[22..24].copy_from_slice(&delay_den.to_be_bytes());
    buf[24] = 1; // APNG_DISPOSE_OP_BACKGROUND
    buf[25] = 0; // APNG_BLEND_OP_SOURCE
    buf
}

/// Saves animation frames as a numbered PNG image sequence (`<prefix>_0001.png`,
/// `<prefix>_0002.png`, …) into `dir`, creating `dir` if needed.
///
/// Each file is written atomically via [`crate::save_image`]. Returns the number
/// of frames written.
pub fn save_png_sequence(frames: &[Surface], dir: &Path, prefix: &str) -> anyhow::Result<usize> {
    if frames.is_empty() {
        return Err(anyhow::anyhow!(
            "PNG sequence: at least one frame is required"
        ));
    }
    for frame in frames {
        if frame.width() == 0 || frame.height() == 0 {
            return Err(anyhow::anyhow!(
                "PNG sequence: frames must have nonzero dimensions"
            ));
        }
    }
    let prefix = prefix.trim();
    let prefix = if prefix.is_empty() { "frame" } else { prefix };
    if prefix.contains('/') || prefix.contains('\\') || prefix.contains("..") || prefix.contains('\0') {
        return Err(anyhow::anyhow!(
            "PNG sequence: prefix must be a plain filename without path separators"
        ));
    }
    std::fs::create_dir_all(dir)?;
    for (index, surface) in frames.iter().enumerate() {
        let filename = format!("{prefix}_{:04}.png", index + 1);
        let doc = vpaint_core::Document::from_surface(surface.clone(), "frame");
        crate::save_image(&doc, &dir.join(filename))?;
    }
    Ok(frames.len())
}

/// Saves a lossless RGBA APNG animation atomically without external tools.
///
/// Returns the written file size in bytes.
pub fn save_apng_animation(
    frames: &[Surface],
    delays_ms: &[u32],
    path: &Path,
    looped: bool,
) -> anyhow::Result<usize> {
    let (width, height) = validate_frames(frames, delays_ms)?;
    let num_frames = u32::try_from(frames.len())
        .map_err(|_| anyhow::anyhow!("APNG: too many frames"))?;
    let num_plays: u32 = if looped { 0 } else { 1 };

    let mut out = Vec::new();
    out.extend_from_slice(&PNG_SIGNATURE);

    let encoded_frames: Vec<Result<Vec<u8>, image::ImageError>> = {
        let max_threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .clamp(1, 8)
            .min(frames.len().max(1));
        if max_threads <= 1 || frames.len() <= 1 {
            frames.iter().map(crate::image_io::encode_png).collect()
        } else {
            let mut results: Vec<Option<Result<Vec<u8>, image::ImageError>>> =
                (0..frames.len()).map(|_| None).collect();
            let chunk = frames.len().div_ceil(max_threads);
            std::thread::scope(|scope| {
                for (ci, slot_slice) in results.chunks_mut(chunk).enumerate() {
                    let start = ci * chunk;
                    let end = (start + slot_slice.len()).min(frames.len());
                    let fslice = &frames[start..end];
                    scope.spawn(move || {
                        for (slot, surface) in slot_slice.iter_mut().zip(fslice) {
                            *slot = Some(crate::image_io::encode_png(surface));
                        }
                    });
                }
            });
            results.into_iter().map(|r| r.expect("frame encoded")).collect()
        }
    };
    let mut encoded_iter = encoded_frames.into_iter();
    let png0 = encoded_iter.next().expect("at least one frame")?;
    let (ihdr0, idats0) = extract_png_ihdr_and_idats(&png0)?;
    write_png_chunk(&mut out, b"IHDR", &ihdr0)?;

    let mut actl = [0u8; 8];
    actl[0..4].copy_from_slice(&num_frames.to_be_bytes());
    actl[4..8].copy_from_slice(&num_plays.to_be_bytes());
    write_png_chunk(&mut out, b"acTL", &actl)?;

    // Frame 0: fcTL (seq=0) + IDAT chunk(s)
    let fctl0 = encode_fctl_payload(0, width, height, delays_ms[0]);
    write_png_chunk(&mut out, b"fcTL", &fctl0)?;
    for idat in &idats0 {
        write_png_chunk(&mut out, b"IDAT", idat)?;
    }

    // Subsequent frames: fcTL (seq = 2*i - 1) + fdAT (seq = 2*i || IDAT bytes)
    for (i, (png_i, &delay_ms)) in encoded_iter.zip(delays_ms.iter().skip(1)).enumerate() {
        let i = i + 1;
        let fctl_seq = u32::try_from(2 * i - 1)
            .map_err(|_| anyhow::anyhow!("APNG: sequence number overflow"))?;
        let fdat_seq = u32::try_from(2 * i)
            .map_err(|_| anyhow::anyhow!("APNG: sequence number overflow"))?;

        let fctl = encode_fctl_payload(fctl_seq, width, height, delay_ms);
        write_png_chunk(&mut out, b"fcTL", &fctl)?;

        let png_i = png_i?;
        let (_ihdr_i, idats_i) = extract_png_ihdr_and_idats(&png_i)?;
        let idat_total: usize = idats_i.iter().map(Vec::len).sum();
        let mut fdat = Vec::with_capacity(4 + idat_total);
        fdat.extend_from_slice(&fdat_seq.to_be_bytes());
        for idat in &idats_i {
            fdat.extend_from_slice(idat);
        }
        write_png_chunk(&mut out, b"fdAT", &fdat)?;
    }

    write_png_chunk(&mut out, b"IEND", &[])?;
    let len = out.len();
    crate::atomic::write_atomic(path, &out)?;
    Ok(len)
}


/// Composes equal-sized animation frames into a single grid sprite sheet surface.
///
/// Frames are placed left-to-right, top-to-bottom with `columns` cells per row.
/// Unused trailing cells in the final row remain transparent.
pub fn compose_sprite_sheet(frames: &[Surface], columns: u32) -> anyhow::Result<Surface> {
    if frames.is_empty() {
        return Err(anyhow::anyhow!(
            "Sprite sheet: at least one frame is required"
        ));
    }
    if columns == 0 {
        return Err(anyhow::anyhow!(
            "Sprite sheet: columns must be at least 1"
        ));
    }
    let fw = frames[0].width();
    let fh = frames[0].height();
    if fw == 0 || fh == 0 {
        return Err(anyhow::anyhow!(
            "Sprite sheet: frames must have nonzero dimensions"
        ));
    }
    if frames
        .iter()
        .any(|frame| frame.width() != fw || frame.height() != fh)
    {
        return Err(anyhow::anyhow!(
            "Sprite sheet: all frames must have identical dimensions"
        ));
    }
    let count = u32::try_from(frames.len())
        .map_err(|_| anyhow::anyhow!("Sprite sheet: too many frames"))?;
    let rows = count.div_ceil(columns);
    let sheet_w = fw
        .checked_mul(columns)
        .ok_or_else(|| anyhow::anyhow!("Sprite sheet width overflow"))?;
    let sheet_h = fh
        .checked_mul(rows)
        .ok_or_else(|| anyhow::anyhow!("Sprite sheet height overflow"))?;
    validate_dimensions(sheet_w, sheet_h)?;
    let total_bytes = (sheet_w as u64)
        .saturating_mul(sheet_h as u64)
        .saturating_mul(4);
    if total_bytes > MAX_DECODED_BYTES {
        return Err(anyhow::anyhow!(
            "Sprite sheet exceeds maximum decoded memory budget"
        ));
    }

    let mut sheet = Surface::transparent(sheet_w, sheet_h);
    let dst_stride = (sheet_w as usize) * 4;
    let src_stride = (fw as usize) * 4;
    let dst_bytes = sheet.as_bytes_mut();
    for (index, frame) in frames.iter().enumerate() {
        let col = (index as u32) % columns;
        let row = (index as u32) / columns;
        let x0 = (col * fw) as usize;
        let y0 = (row * fh) as usize;
        let src_bytes = frame.as_bytes();
        for y in 0..(fh as usize) {
            let src_start = y * src_stride;
            let dst_start = (y0 + y) * dst_stride + x0 * 4;
            dst_bytes[dst_start..dst_start + src_stride]
                .copy_from_slice(&src_bytes[src_start..src_start + src_stride]);
        }
    }
    Ok(sheet)
}

/// Slices a grid sprite sheet into individual frame surfaces (left-to-right, top-to-bottom).
///
/// When `max_frames` is `Some(n)`, at most `n` frames are returned (clamped to `columns * rows`).
pub fn slice_sprite_sheet(
    sheet: &Surface,
    columns: u32,
    rows: u32,
    max_frames: Option<usize>,
) -> anyhow::Result<Vec<Surface>> {
    if columns == 0 || rows == 0 {
        return Err(anyhow::anyhow!(
            "Sprite sheet: columns and rows must be at least 1"
        ));
    }
    if sheet.width() == 0 || sheet.height() == 0 {
        return Err(anyhow::anyhow!(
            "Sprite sheet: source image must have nonzero dimensions"
        ));
    }
    let cell_w = sheet.width() / columns;
    let cell_h = sheet.height() / rows;
    if cell_w == 0 || cell_h == 0 {
        return Err(anyhow::anyhow!(
            "Sprite sheet dimensions ({}x{}) are smaller than {}x{} grid",
            sheet.width(),
            sheet.height(),
            columns,
            rows
        ));
    }
    let total_cells = (columns as usize)
        .checked_mul(rows as usize)
        .ok_or_else(|| anyhow::anyhow!("Sprite sheet cell count overflow"))?;
    let count = match max_frames {
        Some(limit) => limit.min(total_cells),
        None => total_cells,
    };
    if count == 0 {
        return Err(anyhow::anyhow!(
            "Sprite sheet: max_frames must be at least 1"
        ));
    }
    if count > MAX_GIF_FRAMES {
        return Err(anyhow::anyhow!(
            "Sprite sheet exceeds maximum supported frame count ({MAX_GIF_FRAMES})"
        ));
    }
    let total_bytes = (cell_w as u64)
        .saturating_mul(cell_h as u64)
        .saturating_mul(4)
        .saturating_mul(count as u64);
    if total_bytes > MAX_DECODED_BYTES {
        return Err(anyhow::anyhow!(
            "Sprite sheet exceeds maximum decoded memory budget"
        ));
    }

    let src_stride = (sheet.width() as usize) * 4;
    let dst_stride = (cell_w as usize) * 4;
    let src_bytes = sheet.as_bytes();
    let mut frames = Vec::with_capacity(count);
    for index in 0..count {
        let col = (index as u32) % columns;
        let row = (index as u32) / columns;
        let x0 = (col * cell_w) as usize;
        let y0 = (row * cell_h) as usize;
        let mut frame = Surface::transparent(cell_w, cell_h);
        let dst_bytes = frame.as_bytes_mut();
        for y in 0..(cell_h as usize) {
            let src_start = (y0 + y) * src_stride + x0 * 4;
            let dst_start = y * dst_stride;
            dst_bytes[dst_start..dst_start + dst_stride]
                .copy_from_slice(&src_bytes[src_start..src_start + dst_stride]);
        }
        frames.push(frame);
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gif_export_writes_animation_signature_and_roundtrips_frames() {
        let path =
            std::env::temp_dir().join(format!("vpaint-animation-{}.gif", std::process::id()));
        save_gif_animation(
            &[
                Surface::new(2, 2, vpaint_core::Rgba8::RED),
                Surface::new(2, 2, vpaint_core::Rgba8::BLUE),
            ],
            &[120, 250],
            &path,
            true,
        )
        .expect("GIF");
        let bytes = std::fs::read(&path).expect("read");
        assert!(bytes.starts_with(b"GIF89a"));

        let decoded = load_gif_animation(&path).expect("decode GIF");
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].0.width(), 2);
        assert_eq!(decoded[0].0.height(), 2);
        assert_eq!(decoded[0].1, 120);
        assert_eq!(decoded[1].1, 250);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn gif_dedupe_merges_identical_consecutive_frames() {
        let red = Surface::new(2, 2, vpaint_core::Rgba8::RED);
        let blue = Surface::new(2, 2, vpaint_core::Rgba8::BLUE);
        let frames = vec![red.clone(), red, blue];
        let delays = vec![100, 150, 80];
        let optimized = optimize_consecutive_frames(&frames, &delays);
        assert_eq!(optimized.len(), 2);
        assert_eq!(optimized[0].1, 250);
        assert_eq!(optimized[1].1, 80);

        let path = std::env::temp_dir().join(format!(
            "vpaint-animation-dedupe-{}.gif",
            std::process::id()
        ));
        let size = save_gif_animation_with_options(
            &frames,
            &delays,
            &path,
            &GifExportOptions {
                repeat: GifRepeatMode::Count(3),
                speed: 1,
                dedupe_consecutive: true,
            },
        )
        .expect("save optimized gif");
        assert!(size > 0);
        let decoded = load_gif_animation(&path).expect("decode optimized gif");
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].1, 250);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn invalid_frames_do_not_replace_existing_animation() {
        let path = std::env::temp_dir().join(format!(
            "vpaint-invalid-animation-{}.gif",
            std::process::id()
        ));
        std::fs::write(&path, b"previous-animation").expect("existing");
        let zero = save_gif_animation(&[Surface::transparent(0, 0)], &[10], &path, false);
        assert!(zero.is_err());
        assert_eq!(
            std::fs::read(&path).expect("untouched"),
            b"previous-animation"
        );
        let mismatched = save_gif_animation(
            &[
                Surface::new(1, 1, vpaint_core::Rgba8::RED),
                Surface::new(2, 1, vpaint_core::Rgba8::BLUE),
            ],
            &[10, 10],
            &path,
            false,
        );
        assert!(mismatched.is_err());
        assert_eq!(
            std::fs::read(&path).expect("untouched"),
            b"previous-animation"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn sprite_sheet_compose_and_slice_roundtrips_frames() {
        let f0 = Surface::new(3, 2, vpaint_core::Rgba8::RED);
        let f1 = Surface::new(3, 2, vpaint_core::Rgba8::GREEN);
        let f2 = Surface::new(3, 2, vpaint_core::Rgba8::BLUE);
        let f3 = Surface::new(3, 2, vpaint_core::Rgba8::new(240, 200, 40, 255));
        let f4 = Surface::new(3, 2, vpaint_core::Rgba8::new(120, 40, 200, 180));
        let input = vec![f0, f1, f2, f3, f4];

        let sheet = compose_sprite_sheet(&input, 3).expect("compose sheet");
        assert_eq!((sheet.width(), sheet.height()), (9, 4));
        // Unused trailing cell (col 2, row 1) is transparent.
        assert_eq!(
            sheet.get(vpaint_core::Point::new(6, 2)),
            Some(vpaint_core::Rgba8::TRANSPARENT)
        );

        let sliced = slice_sprite_sheet(&sheet, 3, 2, Some(5)).expect("slice sheet");
        assert_eq!(sliced.len(), 5);
        for (expected, actual) in input.iter().zip(sliced.iter()) {
            assert_eq!((actual.width(), actual.height()), (3, 2));
            assert_eq!(actual.as_bytes(), expected.as_bytes());
        }

        let all_cells = slice_sprite_sheet(&sheet, 3, 2, None).expect("slice all cells");
        assert_eq!(all_cells.len(), 6);
        assert_eq!(
            all_cells[5].get(vpaint_core::Point::new(0, 0)),
            Some(vpaint_core::Rgba8::TRANSPARENT)
        );
    }

    #[test]
    fn sprite_sheet_rejects_invalid_arguments() {
        let frame = Surface::new(2, 2, vpaint_core::Rgba8::RED);
        assert!(compose_sprite_sheet(&[], 2).is_err());
        assert!(compose_sprite_sheet(&[frame.clone()], 0).is_err());
        assert!(
            compose_sprite_sheet(&[frame.clone(), Surface::new(4, 2, vpaint_core::Rgba8::BLUE)], 2)
                .is_err()
        );
        assert!(slice_sprite_sheet(&frame, 0, 1, None).is_err());
        assert!(slice_sprite_sheet(&frame, 1, 0, None).is_err());
        assert!(slice_sprite_sheet(&frame, 3, 1, None).is_err());
        assert!(slice_sprite_sheet(&frame, 1, 1, Some(0)).is_err());
    }

    #[test]
    fn png_sequence_writes_numbered_files_and_validates_frames() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint-png-seq-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let f0 = Surface::new(3, 2, vpaint_core::Rgba8::RED);
        let f1 = Surface::new(3, 2, vpaint_core::Rgba8::GREEN);
        let f2 = Surface::new(3, 2, vpaint_core::Rgba8::BLUE);

        let count = save_png_sequence(&[f0, f1, f2], &dir, "walk").expect("save png sequence");
        assert_eq!(count, 3);
        for (idx, expected) in [
            vpaint_core::Rgba8::RED,
            vpaint_core::Rgba8::GREEN,
            vpaint_core::Rgba8::BLUE,
        ]
        .into_iter()
        .enumerate()
        {
            let file = dir.join(format!("walk_{:04}.png", idx + 1));
            assert!(file.is_file(), "missing {}", file.display());
            let doc = crate::load_image(&file).expect("load sequence frame");
            assert_eq!((doc.width(), doc.height()), (3, 2));
            assert_eq!(
                doc.composite().get(vpaint_core::Point::new(0, 0)),
                Some(expected)
            );
        }

        // Validation errors
        assert!(save_png_sequence(&[], &dir, "empty").is_err());
        assert!(save_png_sequence(&[Surface::transparent(0, 0)], &dir, "zero").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apng_export_writes_valid_chunks_crcs_and_decodes_frame_zero() {
        let path = std::env::temp_dir().join(format!(
            "vpaint-animation-apng-{}.apng",
            std::process::id()
        ));
        let f0 = Surface::new(4, 3, vpaint_core::Rgba8::new(220, 40, 60, 200));
        let f1 = Surface::new(4, 3, vpaint_core::Rgba8::new(30, 180, 90, 255));
        let f2 = Surface::new(4, 3, vpaint_core::Rgba8::new(40, 80, 240, 128));
        let written = save_apng_animation(&[f0, f1, f2], &[100, 150, 200], &path, true)
            .expect("save apng");
        let bytes = std::fs::read(&path).expect("read apng");
        assert_eq!(written, bytes.len());
        assert!(bytes.starts_with(&PNG_SIGNATURE));

        // Walk every chunk and verify CRC32 + sequence ordering.
        let mut pos = 8usize;
        let mut kinds = Vec::new();
        let mut fctl_seqs = Vec::new();
        let mut fdat_seqs = Vec::new();
        let mut actl_payload = None;
        while pos < bytes.len() {
            assert!(pos + 12 <= bytes.len(), "truncated chunk header");
            let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = bytes[pos + 4..pos + 8].try_into().unwrap();
            let data = &bytes[pos + 8..pos + 8 + len];
            let stored_crc =
                u32::from_be_bytes(bytes[pos + 8 + len..pos + 12 + len].try_into().unwrap());
            let mut crc = flate2::Crc::new();
            crc.update(&kind);
            crc.update(data);
            assert_eq!(stored_crc, crc.sum(), "CRC mismatch for chunk {:?}", kind);

            kinds.push(kind);
            if &kind == b"acTL" {
                actl_payload = Some(data.to_vec());
            } else if &kind == b"fcTL" {
                assert_eq!(data.len(), 26);
                let seq = u32::from_be_bytes(data[0..4].try_into().unwrap());
                fctl_seqs.push(seq);
            } else if &kind == b"fdAT" {
                assert!(data.len() > 4);
                let seq = u32::from_be_bytes(data[0..4].try_into().unwrap());
                fdat_seqs.push(seq);
            }
            pos += 12 + len;
        }
        assert_eq!(pos, bytes.len());
        assert_eq!(kinds.first(), Some(b"IHDR"));
        assert_eq!(kinds.get(1), Some(b"acTL"));
        assert_eq!(kinds.last(), Some(b"IEND"));
        let actl = actl_payload.expect("acTL chunk");
        assert_eq!(u32::from_be_bytes(actl[0..4].try_into().unwrap()), 3);
        assert_eq!(u32::from_be_bytes(actl[4..8].try_into().unwrap()), 0);
        assert_eq!(fctl_seqs, vec![0, 1, 3]);
        assert_eq!(fdat_seqs, vec![2, 4]);

        // Frame 0 decodes cleanly via standard `image::load_from_memory` (lossless RGBA!).
        let decoded = image::load_from_memory(&bytes)
            .expect("decode APNG frame 0")
            .into_rgba8();
        assert_eq!((decoded.width(), decoded.height()), (4, 3));
        assert_eq!(decoded.get_pixel(0, 0).0, [220, 40, 60, 200]);

        let _ = std::fs::remove_file(path);
    }
}
