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
}
