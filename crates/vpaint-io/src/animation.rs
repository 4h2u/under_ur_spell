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
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let decoder = GifDecoder::new(reader)?;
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
            && prev_surface.as_bytes() == surface.as_bytes()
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
        for (index, (surface, delay)) in frames.iter().zip(delays_ms).enumerate() {
            let png = dir.join(format!("frame-{index:04}.png"));
            let doc = vpaint_core::Document::from_surface(surface.clone(), "frame");
            crate::save_image(&doc, &png)?;
            command.arg("-d").arg((*delay).max(10).to_string()).arg(png);
        }
        let status = command.arg("-o").arg(output_temp.path()).status()?;
        if !status.success() {
            return Err(anyhow::anyhow!("img2webp exited with {status}"));
        }
        crate::external::require_tool_output("img2webp", output_temp.path())?;
        let bytes = std::fs::read(output_temp.path())?;
        crate::atomic::write_atomic(path, &bytes)?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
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
}
