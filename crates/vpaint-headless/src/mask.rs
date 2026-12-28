//! Mask image -> soft [`Selection`].
//!
//! Coverage per pixel (0 = untouched, 255 = fully effected):
//! - if any mask pixel has alpha < 255, the alpha channel is the coverage;
//! - otherwise (fully opaque mask) the Rec.601 luma of RGB is the coverage
//!   (`vpaint_core::effects::luma_byte`), so white = selected, black = not.

use std::path::Path;

use vpaint_core::{Selection, Surface, effects::luma_byte};

use crate::{HeadlessError, load_single_image};

/// Which channel a mask's coverage was taken from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskSource {
    Alpha,
    Luma,
}

impl MaskSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alpha => "alpha",
            Self::Luma => "luma",
        }
    }
}

/// Converts a mask surface into per-pixel coverage bytes.
pub fn mask_coverage(mask: &Surface) -> (Vec<u8>, MaskSource) {
    let pixels = mask.pixels();
    if pixels.iter().any(|pixel| pixel.a < 255) {
        (
            pixels.iter().map(|pixel| pixel.a).collect(),
            MaskSource::Alpha,
        )
    } else {
        (
            pixels
                .iter()
                .map(|pixel| luma_byte(pixel.r, pixel.g, pixel.b))
                .collect(),
            MaskSource::Luma,
        )
    }
}

/// Builds a selection from a mask surface that must match `width` x `height`.
pub fn selection_from_mask_surface(
    mask: &Surface,
    width: u32,
    height: u32,
) -> Result<(Selection, MaskSource), HeadlessError> {
    if mask.width() != width || mask.height() != height {
        return Err(HeadlessError::Mask(format!(
            "mask is {}x{} but the input image is {width}x{height}; sizes must match",
            mask.width(),
            mask.height()
        )));
    }
    let (coverage, source) = mask_coverage(mask);
    let selection = Selection::from_mask(width, height, coverage).ok_or_else(|| {
        HeadlessError::Mask(format!(
            "mask coverage does not match {width}x{height} pixels"
        ))
    })?;
    Ok((selection, source))
}

/// Loads a mask image from disk and converts it into a selection.
pub fn load_mask(
    path: &Path,
    width: u32,
    height: u32,
) -> Result<(Selection, MaskSource), HeadlessError> {
    let surface = load_single_image(path)
        .map_err(|message| HeadlessError::Mask(format!("{}: {message}", path.display())))?;
    selection_from_mask_surface(&surface, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::Rgba8;
    use vpaint_core::geom::Point;

    fn surface(pixels: Vec<Rgba8>, width: u32) -> Surface {
        let height = pixels.len() as u32 / width;
        Surface::from_pixels(width, height, pixels).unwrap()
    }

    #[test]
    fn opaque_mask_uses_rec601_luma() {
        let mask = surface(
            vec![
                Rgba8::opaque(0, 0, 0),
                Rgba8::opaque(255, 255, 255),
                Rgba8::opaque(255, 0, 0),
                Rgba8::opaque(128, 128, 128),
            ],
            2,
        );
        let (coverage, source) = mask_coverage(&mask);
        assert_eq!(source, MaskSource::Luma);
        assert_eq!(coverage, vec![0, 255, 76, 128]);
    }

    #[test]
    fn transparent_mask_uses_alpha_and_ignores_rgb() {
        let mask = surface(
            vec![
                Rgba8::new(255, 255, 255, 0),
                Rgba8::new(0, 0, 0, 255),
                Rgba8::new(10, 20, 30, 64),
                Rgba8::new(0, 0, 0, 200),
            ],
            2,
        );
        let (coverage, source) = mask_coverage(&mask);
        assert_eq!(source, MaskSource::Alpha);
        assert_eq!(coverage, vec![0, 255, 64, 200]);
    }

    #[test]
    fn selection_matches_coverage_and_rejects_wrong_size() {
        let mask = surface(
            vec![Rgba8::opaque(255, 255, 255), Rgba8::opaque(0, 0, 0)],
            2,
        );
        let (selection, _) = selection_from_mask_surface(&mask, 2, 1).unwrap();
        assert_eq!(selection.coverage(Point::new(0, 0)), 255);
        assert_eq!(selection.coverage(Point::new(1, 0)), 0);
        match selection_from_mask_surface(&mask, 1, 2) {
            Err(HeadlessError::Mask(message)) => assert!(message.contains("sizes must match")),
            other => panic!("expected mask size error, got {other:?}"),
        }
    }
}
