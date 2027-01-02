//! Optional AVIF export (and pure-Rust import/export under `avif-pure`).
//!
//! By default (`avif` feature), AVIF import is handled by the `image` crate
//! (`avif-native`/dav1d) and `.avif` export is encoded with the external
//! `avifenc` program:
//!
//! * composite -> temporary PNG next to the target -> `avifenc -q 90 --qalpha 100
//!   <png> <temp>.avif` -> output check -> atomic rename onto the target path.
//! * Temporary files live in the target directory (same filesystem) and are
//!   removed on success and on every error.
//! * A missing tool, a non-zero exit status or a missing/empty output becomes a
//!   structured [`IoError`] — the same variants as the JXL path — instead of a
//!   panic. Commands are spawned with argument vectors (no shell).
//!
//! RGB quality 90 is lossy (small tolerances apply); `--qalpha 100` keeps the
//! alpha channel lossless. If `avifenc` is not installed, only `.avif` export
//! fails; every other format keeps working unchanged.
//!
//! When the `avif-pure` feature is enabled (used on Windows), import uses
//! `avif-decode` (pure-Rust wrapper around `rav1d`) and export uses
//! `image::codecs::avif::AvifEncoder` (`ravif`) so neither `libdav1d` nor an
//! external `avifenc` binary is required.

#[cfg(any(not(feature = "avif-pure"), test))]
use std::ffi::OsStr;
#[cfg(any(not(feature = "avif-pure"), not(feature = "avif"), test))]
use std::fs;
use std::path::Path;

#[cfg(feature = "avif-pure")]
use image::ImageEncoder;
use vpaint_core::Document;

use crate::error::IoError;
#[cfg(any(not(feature = "avif-pure"), test))]
use crate::external::{TempPath, require_tool_output, run_tool, target_directory};
use crate::limits::validate_dimensions;

/// Program used to encode `.avif` files.
#[cfg(any(not(feature = "avif-pure"), test))]
const AVIFENC: &str = "avifenc";
/// RGB quality passed to `avifenc -q` (and `AvifEncoder` under `avif-pure`).
const AVIF_QUALITY: u8 = 90;
/// Alpha quality passed to `avifenc --qalpha` (100 = lossless alpha).
#[cfg(any(not(feature = "avif-pure"), test))]
const AVIF_ALPHA_QUALITY: u8 = 100;

/// Converter program (injectable for tests; production looks it up on PATH).
#[cfg(any(not(feature = "avif-pure"), test))]
#[derive(Clone, Debug)]
struct AvifTools {
    encoder: String,
}

#[cfg(any(not(feature = "avif-pure"), test))]
impl Default for AvifTools {
    fn default() -> Self {
        Self {
            encoder: AVIFENC.to_owned(),
        }
    }
}

/// Whether `path` is an `.avif` file (extension match, case-insensitive).
pub(crate) fn is_avif_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("avif"))
}

/// Whether `bytes` start with an ISO-BMFF `ftyp` box declaring an AVIF brand.
#[cfg(any(all(feature = "avif-pure", not(feature = "avif")), test))]
pub(crate) fn is_avif_magic(bytes: &[u8]) -> bool {
    // ISO-BMFF: box size + "ftyp" + brand "avif" (still image) / "avis".
    bytes.len() >= 12
        && bytes[4..8] == *b"ftyp"
        && (bytes[8..12] == *b"avif" || bytes[8..12] == *b"avis")
}

/// Decode an `.avif` file using `avif-decode` (pure-Rust/rav1d, no libdav1d).
#[cfg(all(feature = "avif-pure", not(feature = "avif")))]
pub(crate) fn load_avif_pure(path: &Path) -> anyhow::Result<Document> {
    use avif_decode::{Decoder, Image};

    let bytes = crate::limits::read_regular_file_capped(path, crate::limits::MAX_PROJECT_FILE_BYTES)?;
    let decode_err = |error: avif_decode::Error| IoError::DecodeImage {
        path: path.to_path_buf(),
        source: image::ImageError::Decoding(image::error::DecodingError::new(
            image::error::ImageFormatHint::Exact(image::ImageFormat::Avif),
            error,
        )),
    };
    let decoder = Decoder::from_avif(&bytes).map_err(decode_err)?;
    let parse_err = |error: avif_parse::Error| IoError::DecodeImage {
        path: path.to_path_buf(),
        source: image::ImageError::Decoding(image::error::DecodingError::new(
            image::error::ImageFormatHint::Exact(image::ImageFormat::Avif),
            error,
        )),
    };
    let data = avif_parse::read_avif(&mut &bytes[..]).map_err(parse_err)?;
    let info = data.primary_item_metadata().map_err(parse_err)?;
    validate_dimensions(info.max_frame_width.get(), info.max_frame_height.get())?;
    let image = decoder.to_image().map_err(decode_err)?;

    let (width, height) = match &image {
        Image::Rgb8(img) => (img.width(), img.height()),
        Image::Rgba8(img) => (img.width(), img.height()),
        Image::Rgb16(img) => (img.width(), img.height()),
        Image::Rgba16(img) => (img.width(), img.height()),
        Image::Gray8(img) => (img.width(), img.height()),
        Image::Gray16(img) => (img.width(), img.height()),
    };
    let width = u32::try_from(width).map_err(|_| IoError::InvalidDocument {
        reason: "AVIF width exceeds u32 range",
    })?;
    let height = u32::try_from(height).map_err(|_| IoError::InvalidDocument {
        reason: "AVIF height exceeds u32 range",
    })?;
    validate_dimensions(width, height)?;

    let pixel_count = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))
        .ok_or(IoError::InvalidDocument {
            reason: "AVIF pixel buffer size overflows usize",
        })?;
    let mut rgba = Vec::with_capacity(pixel_count);
    match image {
        Image::Rgb8(img) => {
            for p in img.pixels() {
                rgba.extend_from_slice(&[p.r, p.g, p.b, 255]);
            }
        }
        Image::Rgba8(img) => {
            for p in img.pixels() {
                rgba.extend_from_slice(&[p.r, p.g, p.b, p.a]);
            }
        }
        Image::Rgb16(img) => {
            for p in img.pixels() {
                rgba.extend_from_slice(&[
                    (p.r >> 8) as u8,
                    (p.g >> 8) as u8,
                    (p.b >> 8) as u8,
                    255,
                ]);
            }
        }
        Image::Rgba16(img) => {
            for p in img.pixels() {
                rgba.extend_from_slice(&[
                    (p.r >> 8) as u8,
                    (p.g >> 8) as u8,
                    (p.b >> 8) as u8,
                    (p.a >> 8) as u8,
                ]);
            }
        }
        Image::Gray8(img) => {
            for p in img.pixels() {
                let v = p.value();
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Image::Gray16(img) => {
            for p in img.pixels() {
                let v = (p.value() >> 8) as u8;
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
    }

    let surface = crate::image_io::surface_from_rgba(width, height, rgba)?;
    Ok(Document::from_surface(
        surface,
        crate::image_io::document_name(path),
    ))
}

/// Save the document composite as `.avif` using the built-in `ravif` encoder.
#[cfg(feature = "avif-pure")]
pub(crate) fn save_avif(doc: &Document, path: &Path) -> anyhow::Result<()> {
    validate_dimensions(doc.width(), doc.height())?;

    let composite = doc.composite();
    let mut buf = Vec::new();
    image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut buf, 6, AVIF_QUALITY)
        .write_image(
            composite.as_bytes(),
            composite.width(),
            composite.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|source| IoError::EncodeImage {
            path: path.to_path_buf(),
            source,
        })?;
    crate::atomic::write_atomic(path, &buf).map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Save the document composite as `.avif` via a temporary PNG and `avifenc`.
#[cfg(not(feature = "avif-pure"))]
pub(crate) fn save_avif(doc: &Document, path: &Path) -> anyhow::Result<()> {
    save_avif_with(doc, path, &AvifTools::default())
}

#[cfg(any(not(feature = "avif-pure"), test))]
fn save_avif_with(doc: &Document, path: &Path, tools: &AvifTools) -> anyhow::Result<()> {
    validate_dimensions(doc.width(), doc.height())?;

    let composite = doc.composite();
    let png = crate::image_io::encode_png(&composite).map_err(|source| IoError::EncodeImage {
        path: path.to_path_buf(),
        source,
    })?;

    // Keep both temporary files next to the target so the final rename stays on
    // one filesystem.
    let parent = target_directory(path);
    let temp_png =
        TempPath::reserve(parent, "avif-save", "png").map_err(|source| IoError::WriteFile {
            path: path.to_path_buf(),
            source,
        })?;
    fs::write(temp_png.path(), &png).map_err(|source| IoError::WriteFile {
        path: temp_png.path().to_path_buf(),
        source,
    })?;

    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("output");
    let temp_avif =
        TempPath::reserve(parent, stem, "avif").map_err(|source| IoError::WriteFile {
            path: path.to_path_buf(),
            source,
        })?;

    let quality = AVIF_QUALITY.to_string();
    let alpha_quality = AVIF_ALPHA_QUALITY.to_string();
    run_tool(
        &tools.encoder,
        &[
            OsStr::new("-q"),
            OsStr::new(&quality),
            OsStr::new("--qalpha"),
            OsStr::new(&alpha_quality),
            temp_png.path().as_os_str(),
            temp_avif.path().as_os_str(),
        ],
        path,
    )?;

    require_tool_output(&tools.encoder, temp_avif.path())?;

    fs::rename(temp_avif.path(), path).map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    #[cfg(all(feature = "avif", not(feature = "avif-pure")))]
    use std::process::Command;

    #[cfg(any(feature = "avif", feature = "avif-pure"))]
    use vpaint_core::{Point, Rgba8, Surface};

    use super::*;
    use crate::testutil::TestDir;
    #[cfg(unix)]
    use crate::testutil::{retry_executable_busy, tool_script};

    #[cfg(all(feature = "avif", not(feature = "avif-pure")))]
    fn avifenc_available() -> bool {
        Command::new(AVIFENC)
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    fn injected_tools(encoder: &str) -> AvifTools {
        AvifTools {
            encoder: encoder.to_owned(),
        }
    }

    fn assert_dir_entries(dir: &TestDir, expected: &[&str]) {
        let mut entries: Vec<String> = fs::read_dir(dir.path())
            .expect("read dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        entries.sort();
        let mut expected: Vec<String> = expected.iter().map(|name| (*name).to_owned()).collect();
        expected.sort();
        assert_eq!(entries, expected, "unexpected directory contents");
    }

    fn io_error(error: anyhow::Error) -> IoError {
        match error.downcast::<IoError>() {
            Ok(io) => io,
            Err(other) => panic!("expected IoError, got: {other:?}"),
        }
    }

    #[test]
    fn avif_extension_detection() {
        assert!(is_avif_path(Path::new("image.avif")));
        assert!(is_avif_path(Path::new("IMAGE.AVIF")));
        assert!(is_avif_path(Path::new("/tmp/a.b.avif")));
        assert!(!is_avif_path(Path::new("image.png")));
        assert!(!is_avif_path(Path::new("image.avifs")));
        assert!(!is_avif_path(Path::new("avif")));
    }

    #[test]
    fn missing_avifenc_is_reported_and_temp_is_cleaned() {
        let work = TestDir::new("avif-missing-tool");
        let target = work.file("out.avif");
        let tools = injected_tools("vpaint-avifenc-does-not-exist-xyz");

        let error = save_avif_with(&crate::testutil::pixel_document("x"), &target, &tools)
            .expect_err("must fail");
        match io_error(error) {
            IoError::ExternalToolNotFound { tool, .. } => {
                assert_eq!(tool, "vpaint-avifenc-does-not-exist-xyz");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(!target.exists(), "no target file on error");
        assert_dir_entries(&work, &[]);
    }

    #[cfg(unix)]
    #[test]
    fn failed_avifenc_reports_status_and_stderr() {
        let work = TestDir::new("avif-failed-tool");
        let scripts = TestDir::new("avif-failed-tool-scripts");
        let encoder = tool_script(&scripts, "fail.sh", "echo boom >&2\nexit 3");
        let target = work.file("out.avif");
        let tools = injected_tools(&encoder);

        let error = retry_executable_busy(|| {
            save_avif_with(&crate::testutil::pixel_document("x"), &target, &tools)
        })
        .expect_err("must fail");
        match io_error(error) {
            IoError::ExternalToolFailed {
                tool,
                status,
                stderr,
                ..
            } => {
                assert!(tool.ends_with("fail.sh"), "tool: {tool}");
                assert!(status.contains('3'), "status: {status}");
                assert!(stderr.contains("boom"), "stderr: {stderr}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(!target.exists());
        assert_dir_entries(&work, &[]);
    }

    #[cfg(unix)]
    #[test]
    fn avifenc_without_output_is_reported() {
        let work = TestDir::new("avif-no-output");
        let scripts = TestDir::new("avif-no-output-scripts");
        let encoder = tool_script(&scripts, "noop.sh", "exit 0");
        let target = work.file("out.avif");
        let tools = injected_tools(&encoder);

        let error = retry_executable_busy(|| {
            save_avif_with(&crate::testutil::pixel_document("x"), &target, &tools)
        })
        .expect_err("must fail");
        assert!(
            matches!(io_error(error), IoError::ExternalToolOutputMissing { .. }),
            "expected missing output error"
        );
        assert!(!target.exists());
        assert_dir_entries(&work, &[]);
    }

    #[cfg(unix)]
    #[test]
    fn successful_export_uses_temp_files_and_atomic_rename() {
        let work = TestDir::new("avif-export-ok");
        let scripts = TestDir::new("avif-export-ok-scripts");
        // argv: -q 90 --qalpha 100 <png> <avif>, so $5 is the input and $6 the
        // output payload.
        let encoder = tool_script(&scripts, "copy.sh", "cp \"$5\" \"$6\"");
        let target = work.file("out.avif");
        let tools = injected_tools(&encoder);
        let doc = crate::testutil::pixel_document("export");

        retry_executable_busy(|| save_avif_with(&doc, &target, &tools)).expect("export");
        let encoded = fs::read(&target).expect("read target");
        // The fake encoder copies the temporary PNG, so the payload must be the
        // exact PNG the crate encoded for the composite.
        let expected = crate::image_io::encode_png(&doc.composite()).expect("encode png");
        assert_eq!(encoded, expected);
        assert_dir_entries(&work, &["out.avif"]);

        // Overwrite works and leaves a single target file behind.
        retry_executable_busy(|| save_avif_with(&doc, &target, &tools)).expect("overwrite");
        assert_dir_entries(&work, &["out.avif"]);
    }

    #[cfg(all(feature = "avif", not(feature = "avif-pure")))]
    #[test]
    fn avif_roundtrip_with_installed_tools() {
        if !avifenc_available() {
            eprintln!("skipping AVIF roundtrip: avifenc not installed (libavif-tools)");
            return;
        }

        let dir = TestDir::new("avif-roundtrip");
        let path = dir.file("roundtrip.avif");

        // Smooth RGB gradient with a smooth alpha ramp: q90 keeps this close,
        // qalpha 100 must preserve alpha exactly.
        let width = 32usize;
        let height = 32usize;
        let pixels = (0..width * height)
            .map(|index| {
                let x = (index % width) as u8;
                let y = (index / width) as u8;
                let alpha = 64 + (u16::from(x) * 191 / 31) as u8;
                Rgba8::new(x.saturating_mul(8), y.saturating_mul(8), 128, alpha)
            })
            .collect::<Vec<_>>();
        let surface = Surface::from_pixels(width as u32, height as u32, pixels).expect("surface");
        let doc = Document::from_surface(surface.clone(), "roundtrip");

        crate::save_image(&doc, &path).expect("save avif");
        let bytes = fs::read(&path).expect("read avif");
        assert!(
            is_avif_magic(&bytes),
            "unexpected AVIF magic: {:02x?}",
            &bytes[..12]
        );

        let loaded = crate::load_image(&path).expect("load avif");
        assert_eq!((loaded.width(), loaded.height()), (32, 32));
        assert_eq!(loaded.name, "roundtrip");

        let decoded = &loaded.layers()[0].surface;
        let mut total_delta = 0u64;
        let mut max_delta = 0u8;
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                let point = Point::new(x, y);
                let actual = decoded.get(point).expect("pixel");
                let expected = surface.get(point).expect("pixel");
                assert_eq!(
                    actual.a, expected.a,
                    "AVIF alpha is lossless with --qalpha 100 at {point:?}"
                );
                for (actual, expected) in [
                    (actual.r, expected.r),
                    (actual.g, expected.g),
                    (actual.b, expected.b),
                ] {
                    let delta = actual.abs_diff(expected);
                    max_delta = max_delta.max(delta);
                    total_delta += u64::from(delta);
                }
            }
        }
        // q90 is lossy: allow small colour deviations, require overall fidelity.
        assert!(max_delta <= 24, "q90 max channel delta {max_delta}");
        let mean_delta = total_delta as f64 / (width * height * 3) as f64;
        assert!(mean_delta <= 6.0, "q90 mean channel delta {mean_delta:.3}");

        // Temporary files lived next to the target; none may remain.
        assert_dir_entries(&dir, &["roundtrip.avif"]);
    }

    #[cfg(feature = "avif-pure")]
    #[test]
    fn avif_pure_roundtrip() {
        let dir = TestDir::new("avif-pure-roundtrip");
        let path = dir.file("roundtrip.avif");

        let width = 32usize;
        let height = 32usize;
        let pixels = (0..width * height)
            .map(|index| {
                let x = (index % width) as u8;
                let y = (index / width) as u8;
                let alpha = 64 + (u16::from(x) * 191 / 31) as u8;
                Rgba8::new(x.saturating_mul(8), y.saturating_mul(8), 128, alpha)
            })
            .collect::<Vec<_>>();
        let surface = Surface::from_pixels(width as u32, height as u32, pixels).expect("surface");
        let doc = Document::from_surface(surface.clone(), "roundtrip");

        crate::save_image(&doc, &path).expect("save avif");
        let bytes = fs::read(&path).expect("read avif");
        assert!(
            is_avif_magic(&bytes),
            "unexpected AVIF magic: {:02x?}",
            &bytes[..12.min(bytes.len())]
        );

        let loaded = crate::load_image(&path).expect("load avif");
        assert_eq!((loaded.width(), loaded.height()), (32, 32));
        assert_eq!(loaded.name, "roundtrip");

        let decoded = &loaded.layers()[0].surface;
        let mut total_delta = 0u64;
        let mut max_delta = 0u8;
        let mut max_alpha_delta = 0u8;
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                let point = Point::new(x, y);
                let actual = decoded.get(point).expect("pixel");
                let expected = surface.get(point).expect("pixel");
                max_alpha_delta = max_alpha_delta.max(actual.a.abs_diff(expected.a));
                for (actual, expected) in [
                    (actual.r, expected.r),
                    (actual.g, expected.g),
                    (actual.b, expected.b),
                ] {
                    let delta = actual.abs_diff(expected);
                    max_delta = max_delta.max(delta);
                    total_delta += u64::from(delta);
                }
            }
        }
        // `AvifEncoder::new_with_speed_quality` encodes both RGB and alpha at q90.
        assert!(
            max_alpha_delta <= 16,
            "q90 max alpha delta {max_alpha_delta}"
        );
        assert!(max_delta <= 24, "q90 max channel delta {max_delta}");
        let mean_delta = total_delta as f64 / (width * height * 3) as f64;
        assert!(mean_delta <= 6.0, "q90 mean channel delta {mean_delta:.3}");

        assert_dir_entries(&dir, &["roundtrip.avif"]);
    }

    #[cfg(not(any(feature = "avif", feature = "avif-pure")))]
    #[test]
    fn avif_roundtrip_is_skipped_without_decoder_feature() {
        // Export itself only needs `avifenc`, but verifying the roundtrip needs
        // an AVIF decoder feature (`avif` or `avif-pure`).
        eprintln!("skipping AVIF roundtrip: neither avif nor avif-pure decoder feature enabled");
    }
}
