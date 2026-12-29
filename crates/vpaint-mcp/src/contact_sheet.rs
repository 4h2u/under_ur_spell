//! Labeled contact sheets, before/after comparisons, 1:1 cropping, automatic
//! checkerboard compositing, and PNG base64 encoding.
//!
//! Uses a built-in 5x7 ASCII bitmap font so tile labels (`ORIG`, `V1`, `V2`,
//! parameter values) render crisply in headless environments with zero system
//! font dependencies.

use base64::Engine as _;
use image::ImageEncoder as _;
use image::codecs::png::PngEncoder;
use serde::{Deserialize, Serialize};
use vpaint_core::geom::{Point, Rect};
use vpaint_core::{BlendMode, ResampleFilter, Rgba8, Surface};

pub const DEFAULT_TILE_SIZE: u32 = 384;
pub const MIN_TILE_SIZE: u32 = 128;
pub const MAX_TILE_SIZE: u32 = 768;

const CANVAS_BG: Rgba8 = Rgba8::new(16, 16, 22, 255);
const HEADER_BG: Rgba8 = Rgba8::new(24, 24, 34, 255);
const TILE_BG: Rgba8 = Rgba8::new(28, 28, 38, 255);
const BORDER_COLOR: Rgba8 = Rgba8::new(54, 54, 68, 255);
const SAKURA_ACCENT: Rgba8 = Rgba8::new(232, 155, 174, 255); // #E89BAE
const LABEL_TEXT: Rgba8 = Rgba8::new(232, 232, 240, 255);
const ERROR_BG: Rgba8 = Rgba8::new(56, 20, 26, 255);
const ERROR_TEXT: Rgba8 = Rgba8::new(255, 176, 184, 255);

const CHECKER_LIGHT: Rgba8 = Rgba8::new(208, 208, 214, 255);
const CHECKER_DARK: Rgba8 = Rgba8::new(152, 152, 160, 255);
const CHECKER_SQUARE: u32 = 8;

const HEADER_HEIGHT: u32 = 26;
const GUTTER: u32 = 8;
const BORDER: u32 = 1;

/// Region of interest for 1:1 detail inspection in `sweep_effect` and `inspect_compare`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Controls checkerboard compositing behind transparent pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckerboardMode {
    /// Composite checkerboard only when the surface has any `a < 255` pixel.
    #[default]
    Auto,
    /// Always composite over checkerboard.
    Always,
    /// Never composite over checkerboard (keep alpha as-is).
    Never,
}

impl CheckerboardMode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "always" | "true" => Ok(Self::Always),
            "never" | "false" => Ok(Self::Never),
            other => Err(format!(
                "invalid checkerboard mode `{other}` (expected \"auto\", \"always\", or \"never\")"
            )),
        }
    }
}

/// Visual layout for `inspect_compare`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareMode {
    #[default]
    SideBySide,
    Split,
}

impl CompareMode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "side_by_side" | "side-by-side" => Ok(Self::SideBySide),
            "split" => Ok(Self::Split),
            other => Err(format!(
                "invalid compare mode `{other}` (expected \"side_by_side\" or \"split\")"
            )),
        }
    }
}

/// One tile in a labeled contact sheet.
pub struct ContactTile<'a> {
    pub id: String,
    pub label: String,
    pub surface: Option<&'a Surface>,
    pub error: Option<String>,
}

/// Crops `surface` to `crop`, validating bounds and clamping `width`/`height`
/// to the remaining image extent.
pub fn apply_crop(surface: &Surface, crop: CropRect) -> Result<Surface, String> {
    if crop.width == 0 || crop.height == 0 {
        return Err("crop width and height must be > 0".to_owned());
    }
    if crop.x >= surface.width() || crop.y >= surface.height() {
        return Err(format!(
            "crop origin ({}, {}) is outside image bounds ({}x{})",
            crop.x,
            crop.y,
            surface.width(),
            surface.height()
        ));
    }
    let clamped_w = crop.width.min(surface.width() - crop.x);
    let clamped_h = crop.height.min(surface.height() - crop.y);
    let rect = Rect::new(crop.x as i32, crop.y as i32, clamped_w, clamped_h);
    surface
        .cropped(rect)
        .ok_or_else(|| "crop rectangle did not intersect image".to_owned())
}

/// Returns `true` if any pixel in `surface` has alpha `< 255`.
pub fn has_transparency(surface: &Surface) -> bool {
    surface.pixels().iter().any(|p| p.a < 255)
}

/// Composites `surface` onto a crisp 8x8 checkerboard when requested by `mode`.
pub fn composite_checkerboard(surface: &Surface, mode: CheckerboardMode) -> Surface {
    let apply = match mode {
        CheckerboardMode::Never => false,
        CheckerboardMode::Always => true,
        CheckerboardMode::Auto => has_transparency(surface),
    };
    if !apply {
        return surface.clone();
    }
    let w = surface.width();
    let h = surface.height();
    let mut out = Surface::new(w, h, CHECKER_LIGHT);
    let dst = out.pixels_mut();
    let src = surface.pixels();
    for y in 0..h {
        let cy = (y / CHECKER_SQUARE) & 1;
        let row = (y * w) as usize;
        for x in 0..w {
            let cx = (x / CHECKER_SQUARE) & 1;
            let bg = if (cx ^ cy) == 0 {
                CHECKER_LIGHT
            } else {
                CHECKER_DARK
            };
            let idx = row + x as usize;
            let fg = src[idx];
            if fg.a == 255 {
                dst[idx] = fg;
            } else if fg.a == 0 {
                dst[idx] = bg;
            } else {
                let a = u32::from(fg.a);
                let inv = 255 - a;
                let r = ((u32::from(fg.r) * a + u32::from(bg.r) * inv + 127) / 255) as u8;
                let g = ((u32::from(fg.g) * a + u32::from(bg.g) * inv + 127) / 255) as u8;
                let b = ((u32::from(fg.b) * a + u32::from(bg.b) * inv + 127) / 255) as u8;
                dst[idx] = Rgba8::new(r, g, b, 255);
            }
        }
    }
    out
}

/// Scales `surface` down (preserving aspect ratio) if its longest side exceeds
/// `max_dim`. Never upscales smaller images.
pub fn fit_within(surface: &Surface, max_w: u32, max_h: u32) -> Surface {
    let sw = surface.width();
    let sh = surface.height();
    if sw == 0 || sh == 0 || (sw <= max_w && sh <= max_h) {
        return surface.clone();
    }
    let scale_x = f64::from(max_w) / f64::from(sw);
    let scale_y = f64::from(max_h) / f64::from(sh);
    let scale = scale_x.min(scale_y);
    let dw = ((f64::from(sw) * scale).round() as u32).clamp(1, max_w);
    let dh = ((f64::from(sh) * scale).round() as u32).clamp(1, max_h);
    surface.resampled(dw, dh, ResampleFilter::Bilinear)
}

/// Prepares a standalone preview surface (optional checkerboard + downscale to `max_dim`).
pub fn prepare_preview_surface(
    surface: &Surface,
    max_dim: u32,
    checkerboard: CheckerboardMode,
) -> Surface {
    let max_dim = max_dim.clamp(64, 1536);
    let composited = composite_checkerboard(surface, checkerboard);
    fit_within(&composited, max_dim, max_dim)
}

/// Fuses labeled tiles into a single contact sheet [`Surface`].
pub fn compose_contact_sheet(
    tiles: &[ContactTile<'_>],
    tile_size: u32,
    columns: Option<u32>,
    checkerboard: CheckerboardMode,
) -> Surface {
    let tile_size = tile_size.clamp(MIN_TILE_SIZE, MAX_TILE_SIZE);
    if tiles.is_empty() {
        return Surface::new(tile_size, HEADER_HEIGHT + tile_size, CANVAS_BG);
    }

    let count = tiles.len() as u32;
    let cols = match columns {
        Some(c) => c.clamp(1, count),
        None => match count {
            1..=3 => count,
            4 => 2,
            5..=9 => 3,
            _ => 4,
        },
    };
    let rows = count.div_ceil(cols);

    // Choose tile body dimensions from the first valid tile's aspect ratio so
    // wide or tall images don't waste contact-sheet pixels on letterboxing.
    let (body_w, body_h) = tiles
        .iter()
        .find_map(|t| t.surface)
        .filter(|s| s.width() > 0 && s.height() > 0)
        .map(|s| {
            let sw = s.width();
            let sh = s.height();
            let scale = f64::from(tile_size) / f64::from(sw.max(sh));
            let w = ((f64::from(sw) * scale).round() as u32).clamp(MIN_TILE_SIZE, tile_size);
            let h = ((f64::from(sh) * scale).round() as u32).clamp(64, tile_size);
            (w, h)
        })
        .unwrap_or((tile_size, tile_size));

    let cell_w = body_w + BORDER * 2;
    let cell_h = HEADER_HEIGHT + body_h + BORDER * 2;
    let sheet_w = GUTTER + cols * (cell_w + GUTTER);
    let sheet_h = GUTTER + rows * (cell_h + GUTTER);

    let mut canvas = Surface::new(sheet_w, sheet_h, CANVAS_BG);

    for (idx, tile) in tiles.iter().enumerate() {
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        let cell_x = GUTTER + col * (cell_w + GUTTER);
        let cell_y = GUTTER + row * (cell_h + GUTTER);

        // Border frame
        fill_rect(&mut canvas, cell_x, cell_y, cell_w, cell_h, BORDER_COLOR);
        // Header bar
        let inner_x = cell_x + BORDER;
        let inner_y = cell_y + BORDER;
        fill_rect(
            &mut canvas,
            inner_x,
            inner_y,
            body_w,
            HEADER_HEIGHT,
            HEADER_BG,
        );

        // Draw ID in 2x sakura accent and compact label next to it.
        let id_x = inner_x + 6;
        let id_y = inner_y + (HEADER_HEIGHT.saturating_sub(14)) / 2;
        let id_end_x = draw_text(&mut canvas, id_x, id_y, &tile.id, SAKURA_ACCENT, 2);

        if !tile.label.is_empty() {
            let label_x = id_end_x + 8;
            let avail_w = (inner_x + body_w).saturating_sub(label_x + 4);
            let label_y = inner_y + (HEADER_HEIGHT.saturating_sub(7)) / 2;
            let fitted = truncate_for_width(&tile.label, avail_w, 1);
            if !fitted.is_empty() {
                draw_text(&mut canvas, label_x, label_y, &fitted, LABEL_TEXT, 1);
            }
        }

        let body_x = inner_x;
        let body_y = inner_y + HEADER_HEIGHT;

        if let Some(surf) = tile.surface {
            fill_rect(&mut canvas, body_x, body_y, body_w, body_h, TILE_BG);
            let prepared = composite_checkerboard(surf, checkerboard);
            let fitted = fit_within(&prepared, body_w, body_h);
            let ox = body_x + (body_w.saturating_sub(fitted.width())) / 2;
            let oy = body_y + (body_h.saturating_sub(fitted.height())) / 2;
            canvas.blit(
                &fitted,
                Point::new(ox as i32, oy as i32),
                BlendMode::Normal,
                1.0,
            );
        } else {
            fill_rect(&mut canvas, body_x, body_y, body_w, body_h, ERROR_BG);
            draw_text(
                &mut canvas,
                body_x + 10,
                body_y + 12,
                "ERROR",
                SAKURA_ACCENT,
                2,
            );
            let msg = tile.error.as_deref().unwrap_or("variant failed");
            draw_wrapped_text(
                &mut canvas,
                body_x + 10,
                body_y + 34,
                body_w.saturating_sub(20),
                body_h.saturating_sub(44),
                msg,
                ERROR_TEXT,
                1,
            );
        }
    }

    canvas
}

/// Builds a labeled `BEFORE` / `AFTER` visual comparison image.
pub fn compose_before_after(
    before: &Surface,
    after: &Surface,
    mode: CompareMode,
    max_dim: u32,
    checkerboard: CheckerboardMode,
) -> Surface {
    let max_dim = max_dim.clamp(128, 1536);
    match mode {
        CompareMode::SideBySide => {
            let panel_size = (max_dim / 2).clamp(MIN_TILE_SIZE, MAX_TILE_SIZE);
            let tiles = [
                ContactTile {
                    id: "BEFORE".to_owned(),
                    label: format!("{}x{}", before.width(), before.height()),
                    surface: Some(before),
                    error: None,
                },
                ContactTile {
                    id: "AFTER".to_owned(),
                    label: format!("{}x{}", after.width(), after.height()),
                    surface: Some(after),
                    error: None,
                },
            ];
            compose_contact_sheet(&tiles, panel_size, Some(2), checkerboard)
        }
        CompareMode::Split => {
            let before_c = composite_checkerboard(before, checkerboard);
            let after_c = composite_checkerboard(after, checkerboard);

            let after_fit = fit_within(&after_c, max_dim, max_dim);
            let body_w = after_fit.width().max(MIN_TILE_SIZE);
            let body_h = after_fit.height().max(64);

            // Resize before to match after_fit dimensions for direct split alignment.
            let before_aligned = if before_c.width() == after_fit.width()
                && before_c.height() == after_fit.height()
            {
                before_c
            } else {
                before_c.resampled(
                    after_fit.width(),
                    after_fit.height(),
                    ResampleFilter::Bilinear,
                )
            };

            let cell_w = body_w + BORDER * 2;
            let cell_h = HEADER_HEIGHT + body_h + BORDER * 2;
            let sheet_w = GUTTER * 2 + cell_w;
            let sheet_h = GUTTER * 2 + cell_h;

            let mut canvas = Surface::new(sheet_w, sheet_h, CANVAS_BG);
            fill_rect(&mut canvas, GUTTER, GUTTER, cell_w, cell_h, BORDER_COLOR);

            let inner_x = GUTTER + BORDER;
            let inner_y = GUTTER + BORDER;
            fill_rect(
                &mut canvas,
                inner_x,
                inner_y,
                body_w,
                HEADER_HEIGHT,
                HEADER_BG,
            );

            let label_y = inner_y + (HEADER_HEIGHT.saturating_sub(14)) / 2;
            draw_text(
                &mut canvas,
                inner_x + 6,
                label_y,
                "BEFORE",
                SAKURA_ACCENT,
                2,
            );
            let after_w = text_width("AFTER", 2);
            let after_x = (inner_x + body_w).saturating_sub(after_w + 6);
            draw_text(&mut canvas, after_x, label_y, "AFTER", SAKURA_ACCENT, 2);

            let body_x = inner_x;
            let body_y = inner_y + HEADER_HEIGHT;
            fill_rect(&mut canvas, body_x, body_y, body_w, body_h, TILE_BG);

            let ox = body_x + (body_w.saturating_sub(after_fit.width())) / 2;
            let oy = body_y + (body_h.saturating_sub(after_fit.height())) / 2;
            let split_x = after_fit.width() / 2;

            // Left half = BEFORE, right half = AFTER.
            if split_x > 0
                && let Some(left) =
                    before_aligned.cropped(Rect::new(0, 0, split_x, after_fit.height()))
            {
                canvas.blit(
                    &left,
                    Point::new(ox as i32, oy as i32),
                    BlendMode::Normal,
                    1.0,
                );
            }
            let right_w = after_fit.width().saturating_sub(split_x);
            if right_w > 0
                && let Some(right) =
                    after_fit.cropped(Rect::new(split_x as i32, 0, right_w, after_fit.height()))
            {
                canvas.blit(
                    &right,
                    Point::new((ox + split_x) as i32, oy as i32),
                    BlendMode::Normal,
                    1.0,
                );
            }

            // Crisp 2px sakura vertical divider.
            let div_x = (ox + split_x).saturating_sub(1);
            fill_rect(&mut canvas, div_x, body_y, 2, body_h, SAKURA_ACCENT);
            canvas
        }
    }
}

/// Encodes `surface` as PNG and returns standard base64 text.
pub fn encode_surface_png_base64(surface: &Surface) -> Result<String, String> {
    let w = surface.width();
    let h = surface.height();
    if w == 0 || h == 0 {
        return Err(format!("cannot encode empty surface ({w}x{h})"));
    }
    let mut png_bytes = Vec::new();
    let encoder = PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(surface.as_bytes(), w, h, image::ExtendedColorType::Rgba8)
        .map_err(|err| format!("PNG encoding failed: {err}"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(&png_bytes))
}

fn fill_rect(surface: &mut Surface, x: u32, y: u32, w: u32, h: u32, color: Rgba8) {
    let sw = surface.width();
    let sh = surface.height();
    let x1 = x.saturating_add(w).min(sw);
    let y1 = y.saturating_add(h).min(sh);
    if x >= x1 || y >= y1 {
        return;
    }
    let pixels = surface.pixels_mut();
    for py in y..y1 {
        let row = (py * sw) as usize;
        for px in x..x1 {
            pixels[row + px as usize] = color;
        }
    }
}

fn text_width(text: &str, scale: u32) -> u32 {
    let count = text.chars().count() as u32;
    if count == 0 {
        return 0;
    }
    (count * 6 - 1) * scale
}

fn truncate_for_width(text: &str, max_px: u32, scale: u32) -> String {
    let char_advance = 6 * scale;
    let max_chars = (max_px / char_advance) as usize;
    if max_chars == 0 {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_owned();
    }
    if max_chars <= 2 {
        return chars[..max_chars].iter().collect();
    }
    let mut out: String = chars[..max_chars - 2].iter().collect();
    out.push_str("..");
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_wrapped_text(
    surface: &mut Surface,
    x: u32,
    y: u32,
    max_w: u32,
    max_h: u32,
    text: &str,
    color: Rgba8,
    scale: u32,
) {
    let char_w = 6 * scale;
    let line_h = 9 * scale;
    let max_cols = (max_w / char_w).max(1) as usize;
    let max_lines = (max_h / line_h).max(1) as usize;

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word.chars().count() <= max_cols {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(current);
            current = word.to_owned();
            if lines.len() >= max_lines {
                break;
            }
        }
    }
    if !current.is_empty() && lines.len() < max_lines {
        lines.push(current);
    }
    for (idx, line) in lines.iter().take(max_lines).enumerate() {
        let clipped = truncate_for_width(line, max_w, scale);
        draw_text(
            surface,
            x,
            y + (idx as u32) * line_h,
            &clipped,
            color,
            scale,
        );
    }
}

/// Draws ASCII text using the built-in 5x7 bitmap font. Returns the ending X coordinate.
pub fn draw_text(
    surface: &mut Surface,
    x: u32,
    y: u32,
    text: &str,
    color: Rgba8,
    scale: u32,
) -> u32 {
    let scale = scale.max(1);
    let sw = surface.width();
    let sh = surface.height();
    let pixels = surface.pixels_mut();
    let mut cursor_x = x;

    for ch in text.chars() {
        let glyph = glyph_5x7(ch);
        for (row_idx, &bits) in glyph.iter().enumerate() {
            for col_idx in 0..5u32 {
                if (bits & (1 << (4 - col_idx))) != 0 {
                    let bx = cursor_x + col_idx * scale;
                    let by = y + (row_idx as u32) * scale;
                    for dy in 0..scale {
                        let py = by + dy;
                        if py >= sh {
                            continue;
                        }
                        let row_off = (py * sw) as usize;
                        for dx in 0..scale {
                            let px = bx + dx;
                            if px < sw {
                                pixels[row_off + px as usize] = color;
                            }
                        }
                    }
                }
            }
        }
        cursor_x = cursor_x.saturating_add(6 * scale);
    }
    cursor_x
}

/// Built-in crisp 5x7 bitmap font (uppercase + digits + punctuation; lowercase maps to uppercase).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '?' => [0x0E, 0x11, 0x02, 0x04, 0x04, 0x00, 0x04],
        '*' => [0x00, 0x15, 0x0E, 0x1F, 0x0E, 0x15, 0x00],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '"' => [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00],
        '\'' => [0x04, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
        _ => [0x0E, 0x11, 0x02, 0x04, 0x04, 0x00, 0x04],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contact_sheet_renders_labels_and_tiles() {
        let a = Surface::new(64, 64, Rgba8::new(200, 40, 40, 255));
        let b = Surface::new(64, 64, Rgba8::new(40, 200, 40, 255));
        let tiles = [
            ContactTile {
                id: "ORIG".to_owned(),
                label: "base".to_owned(),
                surface: Some(&a),
                error: None,
            },
            ContactTile {
                id: "V1".to_owned(),
                label: "blur r=2.0".to_owned(),
                surface: Some(&b),
                error: None,
            },
            ContactTile {
                id: "V2".to_owned(),
                label: "ai:matte".to_owned(),
                surface: None,
                error: Some("model u2net not installed".to_owned()),
            },
        ];
        let sheet = compose_contact_sheet(&tiles, 160, None, CheckerboardMode::Auto);
        assert!(sheet.width() > 3 * 160);
        assert!(sheet.height() > 160 + HEADER_HEIGHT);
        // Sakura accent pixels must be present from the tile IDs.
        assert!(sheet.pixels().contains(&SAKURA_ACCENT));
        // Label text pixels must be present.
        assert!(sheet.pixels().contains(&LABEL_TEXT));
        // Error tile background must be present.
        assert!(sheet.pixels().contains(&ERROR_BG));

        let b64 = encode_surface_png_base64(&sheet).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn checkerboard_triggers_on_transparent_pixels() {
        let mut s = Surface::new(16, 16, Rgba8::TRANSPARENT);
        s.pixels_mut()[0] = Rgba8::new(255, 0, 0, 255);
        assert!(has_transparency(&s));

        let auto = composite_checkerboard(&s, CheckerboardMode::Auto);
        assert!(auto.pixels().iter().all(|p| p.a == 255));
        assert!(auto.pixels().contains(&CHECKER_LIGHT));
        assert!(auto.pixels().contains(&CHECKER_DARK));

        let never = composite_checkerboard(&s, CheckerboardMode::Never);
        assert!(has_transparency(&never));
    }

    #[test]
    fn crop_validates_and_clamps() {
        let s = Surface::new(100, 80, Rgba8::WHITE);
        let c = apply_crop(
            &s,
            CropRect {
                x: 80,
                y: 60,
                width: 50,
                height: 50,
            },
        )
        .unwrap();
        assert_eq!((c.width(), c.height()), (20, 20));
        assert!(
            apply_crop(
                &s,
                CropRect {
                    x: 100,
                    y: 0,
                    width: 10,
                    height: 10,
                }
            )
            .is_err()
        );
        assert!(
            apply_crop(
                &s,
                CropRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 10,
                }
            )
            .is_err()
        );
    }

    #[test]
    fn before_after_modes_produce_valid_surfaces() {
        let before = Surface::new(120, 80, Rgba8::new(30, 60, 90, 255));
        let after = Surface::new(120, 80, Rgba8::new(200, 120, 60, 255));

        let sbs = compose_before_after(
            &before,
            &after,
            CompareMode::SideBySide,
            512,
            CheckerboardMode::Auto,
        );
        assert!(sbs.width() > 256);
        assert!(sbs.pixels().contains(&SAKURA_ACCENT));

        let split = compose_before_after(
            &before,
            &after,
            CompareMode::Split,
            256,
            CheckerboardMode::Auto,
        );
        assert!(split.width() >= 128);
        assert!(split.pixels().contains(&SAKURA_ACCENT));
    }
}
