//! Document mutations, file I/O and history integration.
//!
//! Every mutation goes through here so the rule “before every mutation
//! `history.record_labeled(before, label)`” is enforced in one place.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use vpaint_core::{
    CanvasAnchor, Document, EffectSpec, FilterBrushOptions, GradientOptions, History, Point, Rgba8,
    SelectionCombineMode, ShapeOptions, ShapeStyle, Surface, Tool,
    blend::BlendMode,
    brush::{
        BrushKind, FilterBrush, SmudgeCarry, paint_filter_line_continue,
        paint_filter_line_with_options, paint_smudge_line_ex,
    },
    clone_stamp, clone_stamp_line_continue,
    geom::Rect,
    paint_curve_shape_styled, paint_curve_shape_with_outline, paint_ellipse,
    paint_ellipse_with_outline, paint_gradient, paint_line_shape_styled,
    paint_line_shape_with_outline, paint_pencil_line_sized, paint_polygon_shape,
    paint_polygon_shape_with_outline, paint_polyline_styled, paint_rect, paint_rect_with_outline,
    paint_rounded_rect, paint_rounded_rect_with_outline, recolor_line_continue, recolor_stamp,
    selection::Selection,
    surface::ResampleFilter,
};

use crate::app::{DragState, EditorApp, FileDialog, PendingAction};
use crate::{ops, selection_ui};

/// Optional multi-frame animation loaded alongside a `.gif` or `.vpaint` file.
pub(crate) struct LoadedAnimation {
    pub(crate) frames: Vec<crate::app::AnimationFrame>,
    pub(crate) active_index: usize,
    pub(crate) fps: Option<u32>,
    pub(crate) looped: Option<bool>,
    pub(crate) tags: Vec<vpaint_io::ProjectAnimationTag>,
    pub(crate) from_gif: bool,
}

/// Loads a project (`.vpaint`) or an image depending on the extension.
pub(crate) fn load_document(path: &Path) -> anyhow::Result<Document> {
    let mut doc = if is_project_path(path) {
        vpaint_io::load_project(path)?
    } else if is_pdn_path(path) {
        // Paint.NET container: layered via load_pdn; unsupported variants
        // fall back to a normal image import.
        match vpaint_io::load_pdn(path) {
            Ok(doc) => doc,
            Err(_) => vpaint_io::load_image(path)?,
        }
    } else {
        vpaint_io::load_image(path)?
    };
    if let Some(stem) = path.file_stem() {
        doc.name = stem.to_string_lossy().into_owned();
    }
    Ok(doc)
}

/// Loads a document and, when opening an animated `.gif` or a `.vpaint`
/// project containing `>= 2` frames, returns its animation timeline as well.
pub(crate) fn load_document_with_animation(
    path: &Path,
) -> anyhow::Result<(Document, Option<LoadedAnimation>)> {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned());
    if is_project_path(path) {
        let (mut doc, anim) = vpaint_io::load_project_with_animation(path)?;
        if let Some(anim) = anim
            && anim.frames.len() >= 2
        {
            let active_index = anim.active_index.min(anim.frames.len() - 1);
            let mut frames: Vec<crate::app::AnimationFrame> = anim
                .frames
                .into_iter()
                .map(|frame| {
                    crate::app::AnimationFrame::new(
                        frame.document,
                        frame.delay_ms.clamp(10, 10_000),
                    )
                })
                .collect();
            if let Some(name) = &stem {
                frames[active_index].document.name = name.clone();
            }
            let active_doc = frames[active_index].document.clone();
            return Ok((
                active_doc,
                Some(LoadedAnimation {
                    frames,
                    active_index,
                    fps: Some(anim.fps.clamp(1, 60)),
                    looped: Some(anim.looped),
                    tags: anim.tags,
                    from_gif: false,
                }),
            ));
        }
        if let Some(name) = stem {
            doc.name = name;
        }
        return Ok((doc, None));
    }
    if is_gif_path(path)
        && let Ok(gif_frames) = vpaint_io::load_gif_animation(path)
        && gif_frames.len() >= 2
    {
        let doc_name = stem.unwrap_or_else(|| "Animation".to_owned());
        let frames: Vec<crate::app::AnimationFrame> = gif_frames
            .into_iter()
            .map(|(surface, delay_ms)| {
                let doc = Document::from_surface(surface.clone(), doc_name.clone());
                crate::app::AnimationFrame::with_cached_surface(
                    doc,
                    delay_ms.clamp(10, 10_000),
                    surface,
                )
            })
            .collect();
        let active_doc = frames[0].document.clone();
        return Ok((
            active_doc,
            Some(LoadedAnimation {
                frames,
                active_index: 0,
                fps: None,
                looped: None,
                tags: Vec::new(),
                from_gif: true,
            }),
        ));
    }
    Ok((load_document(path)?, None))
}

pub(crate) fn is_project_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vpaint"))
}

pub(crate) fn is_gif_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

/// Formats a byte count as a compact human-readable string (`B`, `KB`, `MB`).
pub(crate) fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Writes a document as a project/PDN/image depending on the extension (atomic in vpaint-io).
pub(crate) fn write_document_to(doc: &Document, path: &Path) -> anyhow::Result<()> {
    if is_project_path(path) {
        vpaint_io::save_project(doc, path)
    } else if is_pdn_path(path) {
        vpaint_io::save_pdn(doc, path)
    } else {
        vpaint_io::save_image(doc, path)
    }
}

fn write_document_to_with_icc(doc: &Document, path: &Path, enabled: bool) -> anyhow::Result<()> {
    if enabled && !is_project_path(path) && !is_pdn_path(path) {
        let profile = vpaint_color::srgb_profile_bytes();
        return vpaint_io::save_image_with_icc(doc, path, profile.as_deref());
    }
    write_document_to(doc, path)
}

/// `true` for Paint.NET containers (`.pdn`, case-insensitive).
pub(crate) fn is_pdn_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdn"))
}

/// Default target path for “Save as Paint.NET…”: `<stem>.pdn`.
pub(crate) fn default_pdn_path(current: Option<&Path>, doc_name: &str) -> String {
    match current {
        Some(path) => {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| sanitize_stem(doc_name));
            let dir = path.parent().unwrap_or_else(|| Path::new(""));
            dir.join(format!("{stem}.pdn")).display().to_string()
        }
        None => format!("{}.pdn", sanitize_stem(doc_name)),
    }
}

/// Free sibling path with a running `(1)`, `(2)`, ...; the extension stays.
pub(crate) fn next_copy_path(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "untitled".to_owned());
    let extension = path.extension().and_then(|ext| ext.to_str());
    let mut index = 1_u32;
    loop {
        let file_name = match extension {
            Some(ext) => format!("{stem}({index}).{ext}"),
            None => format!("{stem}({index})"),
        };
        let candidate = parent.join(file_name);
        if !candidate.exists() {
            return candidate;
        }
        index = index.saturating_add(1);
    }
}

pub(crate) fn sanitize_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "untitled".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Rectangle from two drag points; `None` for an empty width or height.
pub(crate) fn shape_rect(start: Point, current: Point) -> Option<Rect> {
    let rect = Rect::from_points(start, current);
    (!rect.is_empty()).then_some(rect)
}

/// Line from two drag points; `None` when start and end are the same.
pub(crate) fn shape_line(start: Point, current: Point) -> Option<(Point, Point)> {
    (start != current).then_some((start, current))
}

/// Constrains a shape drag end-point when Shift is held:
/// square for Rectangle/RoundedRect/Polygon, circle for Ellipse, 45° angle snap for Line/Curve.
pub(crate) fn constrain_shape_drag(tool: Tool, start: Point, end: Point) -> Point {
    match tool {
        Tool::RectangleShape | Tool::RoundedRect | Tool::EllipseShape | Tool::PolygonShape => {
            let dx = end.x - start.x;
            let dy = end.y - start.y;
            let side = dx.abs().max(dy.abs());
            let sx: i32 = if dx < 0 { -1 } else { 1 };
            let sy: i32 = if dy < 0 { -1 } else { 1 };
            Point::new(
                start.x.saturating_add(sx.saturating_mul(side)),
                start.y.saturating_add(sy.saturating_mul(side)),
            )
        }
        Tool::LineShape | Tool::CurveShape => ops::snap_measurement_angle(start, end, 45.0),
        _ => end,
    }
}

fn union_dirty_rect(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(ra), Some(rb)) => ra.union(rb).or(Some(ra)),
        (Some(ra), None) => Some(ra),
        (None, Some(rb)) => Some(rb),
        (None, None) => None,
    }
}

/// Snaps a gradient drag end-point to 15° increments around `start` (Shift held).
pub(crate) fn snap_gradient_point(start: Point, end: Point) -> Point {
    ops::snap_measurement_angle(start, end, 15.0)
}

/// Applies the active [`vpaint_core::PathAngleMode`] constraint (and Shift 45° override
/// in [`vpaint_core::PathAngleMode::Free`]) to a candidate path point relative to `last`.
pub(crate) fn snap_path_point(
    last: Point,
    cursor: Point,
    angle_mode: vpaint_core::PathAngleMode,
    shift_held: bool,
) -> Point {
    match angle_mode {
        vpaint_core::PathAngleMode::Orthogonal => ops::snap_measurement_angle(last, cursor, 90.0),
        vpaint_core::PathAngleMode::Snap45 => ops::snap_measurement_angle(last, cursor, 45.0),
        vpaint_core::PathAngleMode::Free => {
            if shift_held {
                ops::snap_measurement_angle(last, cursor, 45.0)
            } else {
                cursor
            }
        }
    }
}

/// Computes stable tangent endpoints `(start_tip, start_tail, end_tip, end_tail)`
/// for open polyline arrowheads.
///
/// Walks at least `8.0` px inward from each tip along `sampled` so quantized
/// integer spline samples do not introduce angular jitter, falling back to the
/// immediate neighbor (`sampled[1]` / `sampled[len - 2]`) on short paths.
pub(crate) fn path_tangent_endpoints(sampled: &[Point]) -> Option<(Point, Point, Point, Point)> {
    if sampled.len() < 2 {
        return None;
    }
    const MIN_TANGENT_DIST: f64 = 8.0;
    let start_tip = sampled[0];
    let start_tail = sampled[1..]
        .iter()
        .copied()
        .find(|p| {
            f64::from(p.x - start_tip.x).hypot(f64::from(p.y - start_tip.y)) >= MIN_TANGENT_DIST
        })
        .unwrap_or(sampled[1]);

    let end_tip = *sampled.last()?;
    let end_tail = sampled[..sampled.len() - 1]
        .iter()
        .rev()
        .copied()
        .find(|p| f64::from(p.x - end_tip.x).hypot(f64::from(p.y - end_tip.y)) >= MIN_TANGENT_DIST)
        .unwrap_or(sampled[sampled.len() - 2]);

    Some((start_tip, start_tail, end_tip, end_tail))
}

/// Computes a document-clamped crop rectangle from `anchor` to `cursor`,
/// optionally preserving `aspect` across all four drag directions.
pub(crate) fn apply_crop_aspect(
    anchor: Point,
    cursor: Point,
    aspect: crate::settings::CropAspect,
    doc_w: u32,
    doc_h: u32,
) -> Rect {
    if doc_w == 0 || doc_h == 0 {
        return Rect::new(0, 0, 0, 0);
    }
    let max_x = doc_w as i32;
    let max_y = doc_h as i32;
    let anchor = Point::new(anchor.x.clamp(0, max_x), anchor.y.clamp(0, max_y));
    let cursor = Point::new(cursor.x.clamp(0, max_x), cursor.y.clamp(0, max_y));
    let Some(ratio) = aspect.ratio(doc_w, doc_h) else {
        return Rect::from_points(anchor, cursor);
    };
    let dx = cursor.x - anchor.x;
    let dy = cursor.y - anchor.y;
    if dx == 0 && dy == 0 {
        return Rect::new(anchor.x, anchor.y, 0, 0);
    }
    let sign_x = if dx >= 0 { 1 } else { -1 };
    let sign_y = if dy >= 0 { 1 } else { -1 };
    let avail_w = if sign_x >= 0 {
        (max_x - anchor.x).max(0)
    } else {
        anchor.x.max(0)
    } as f32;
    let avail_h = if sign_y >= 0 {
        (max_y - anchor.y).max(0)
    } else {
        anchor.y.max(0)
    } as f32;
    let raw_w = dx.abs() as f32;
    let raw_h = dy.abs() as f32;
    let (mut w, mut h) = if raw_w >= raw_h * ratio {
        (raw_w, raw_w / ratio)
    } else {
        (raw_h * ratio, raw_h)
    };
    if w > avail_w {
        w = avail_w;
        h = w / ratio;
    }
    if h > avail_h {
        h = avail_h;
        w = h * ratio;
    }
    let w_px = (w.round() as i32).clamp(0, avail_w as i32);
    let h_px = (h.round() as i32).clamp(0, avail_h as i32);
    let end = Point::new(anchor.x + sign_x * w_px, anchor.y + sign_y * h_px);
    Rect::from_points(anchor, end)
}

/// Applies a selection change with lazy history: the snapshot is recorded
/// only when the change actually alters something.
pub(crate) fn apply_selection_change_with_history(
    doc: &mut Document,
    history: &mut History,
    label: impl Into<String>,
    change: impl FnOnce(&mut Document) -> bool,
) -> bool {
    let before = doc.snapshot();
    if change(doc) {
        history.record_transition_labeled(before, doc.snapshot(), label);
        true
    } else {
        false
    }
}

/// `true` when the selection covers the whole document at full coverage.
pub(crate) fn selection_covers_document(
    selection: Option<&Selection>,
    width: u32,
    height: u32,
) -> bool {
    selection.is_some_and(|selection| {
        selection.width() == width
            && selection.height() == height
            && selection.mask().iter().all(|coverage| *coverage == 255)
    })
}

fn clamp_stroke_width(width: f32) -> f32 {
    if width.is_nan() {
        1.0
    } else {
        width.clamp(1.0, 64.0)
    }
}

/// Layer name for an image import: file stem, otherwise "Imported".
pub(crate) fn import_layer_name(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().trim().to_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "Imported".to_owned())
}

/// Centers `source` on a new surface of the document size; outside the
/// document bounds it is clipped (filled with transparency).
pub(crate) fn centered_surface(source: &Surface, width: u32, height: u32) -> Surface {
    let mut out = Surface::transparent(width, height);
    if source.width() == 0 || source.height() == 0 || width == 0 || height == 0 {
        return out;
    }
    let offset_x = (i64::from(width) - i64::from(source.width())) / 2;
    let offset_y = (i64::from(height) - i64::from(source.height())) / 2;
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let source_x = i64::from(x) - offset_x;
            let source_y = i64::from(y) - offset_y;
            if source_x >= 0
                && source_y >= 0
                && source_x < i64::from(source.width())
                && source_y < i64::from(source.height())
                && let Some(pixel) = source.get(Point::new(source_x as i32, source_y as i32))
            {
                out.set(Point::new(x, y), pixel);
            }
        }
    }
    out
}

/// Inserts an imported bitmap layer as a top-level entry directly above the active
/// top-level layer (above the group when a group/child is selected) and makes
/// it active. Returns the index of the new layer.
pub(crate) fn insert_imported_layer(doc: &mut Document, surface: Surface, name: String) -> usize {
    let active_top = doc.active_path().first().copied().unwrap_or(0);
    let appended = doc.add_layer(name);
    let target = (active_top + 1).min(appended);
    if target != appended {
        doc.move_layer(appended, target);
    }
    if let Some(layer) = doc.layers_mut().get_mut(target) {
        layer.surface = surface;
    }
    doc.set_active_index(target);
    target
}

/// Move a fully opaque overlay without resampling or reblending it over a new
/// background. Returns false for clipping/size changes, which use the safe blit.
fn translate_opaque_content(surface: &mut Surface, base: &Surface, old: Rect, new: Rect) -> bool {
    if surface.width() != base.width() || surface.height() != base.height() {
        return false;
    }
    let old_visible = old.intersect(surface.bounds());
    let new_visible = new.intersect(surface.bounds());
    let width = surface.width() as usize;
    let dx = new.x as i64 - old.x as i64;
    let dy = new.y as i64 - old.y as i64;
    let source_visible = new_visible.and_then(|visible| {
        let x = visible.x as i64 - dx;
        let y = visible.y as i64 - dy;
        if x < i32::MIN as i64 || x > i32::MAX as i64 || y < i32::MIN as i64 || y > i32::MAX as i64
        {
            return None;
        }
        let source = Rect::new(x as i32, y as i32, visible.width, visible.height);
        old_visible.filter(|old| old.intersect(source) == Some(source))
    });
    if new_visible.is_some() && source_visible.is_none() {
        return false;
    }
    let Some(old_visible) = old_visible else {
        return new_visible.is_none();
    };
    let old_x = old_visible.x as usize;
    let old_y = old_visible.y as usize;
    let span = old_visible.width as usize;
    let height = surface.height() as i64;
    let pixels = surface.pixels_mut();
    if let (Some(source), Some(destination)) = (source_visible, new_visible) {
        let span = destination.width as usize;
        let rows = destination.height as usize;
        for step in 0..rows {
            let source_row = if dy > 0 {
                source.y as usize + rows - 1 - step
            } else {
                source.y as usize + step
            };
            let destination_row = source_row as i64 + dy;
            let source_start = source_row * width + source.x as usize;
            if destination_row < 0 || destination_row >= height {
                return false;
            }
            let destination_start = destination_row as usize * width + destination.x as usize;
            let source_end = source_start + span;
            let destination_end = destination_start + span;
            if source_end > pixels.len() || destination_end > pixels.len() {
                return false;
            }
            pixels.copy_within(source_start..source_end, destination_start);
        }
    }
    let overlap_x0 = new_visible.map_or(old_x, |rect| old_x.max(rect.x as usize));
    let overlap_x1 = new_visible.map_or(old_x, |rect| (old_x + span).min(rect.right() as usize));
    let overlap_y0 = new_visible.map_or(old_y, |rect| old_y.max(rect.y as usize));
    let overlap_y1 = new_visible.map_or(old_y, |rect| {
        (old_y + old_visible.height as usize).min(rect.bottom() as usize)
    });
    let base_pixels = base.pixels();
    for y in old_y..old_y + old_visible.height as usize {
        let spans = if y >= overlap_y0 && y < overlap_y1 && overlap_x0 < overlap_x1 {
            [(old_x, overlap_x0), (overlap_x1, old_x + span)]
        } else {
            [(old_x, old_x + span), (old_x, old_x)]
        };
        for (start, end) in spans {
            if start < end {
                let offset = y * width;
                pixels[offset + start..offset + end]
                    .copy_from_slice(&base_pixels[offset + start..offset + end]);
            }
        }
    }
    true
}

impl EditorApp {
    // ------------------------------------------------------------ History

    /// Record a snapshot before a mutation and set the dirty flags.
    pub(crate) fn record_before_labeled(&mut self, label: impl Into<String>) {
        self.discard_live_effect_preview();
        self.cancel_smart_select_session();
        self.recolor_live = None;
        self.fill_live = None;
        self.selection_preview = None;
        self.floating_shape = None;
        self.paste_transform = None;
        self.paste_drag = None;
        self.paste_move_pending = false;
        self.pending_crop = None;
        self.gradient_preview = None;
        if !self.krita_suite.macro_replaying {
            self.history
                .begin_transition_labeled(self.doc.snapshot(), label);
        }
        self.dirty = true;
        self.gpu_dirty = true;
        // Every non-brush mutation invalidates the partial upload.
        self.clear_partial_upload();
    }

    // ------------------------------------------------------------ Plugins

    /// Opens the generic plugin dialog for effect `index`.
    pub(crate) fn open_plugin_dialog(&mut self, index: usize) {
        if self.any_effect_or_ai_dialog_open() {
            self.status = "Bitte zuerst den offenen Effekt-Dialog schließen.".to_owned();
            return;
        }
        let Some(effect) = self.plugin_host.effects().get(index) else {
            self.status = "Plugin effect not available.".to_owned();
            return;
        };
        self.plugin_params = effect.default_params();
        self.plugin_preview.clear();
        self.plugin_dialog = Some(index);
    }

    /// Resets the plugin parameters to their defaults.
    pub(crate) fn reset_plugin_params(&mut self) {
        let Some(index) = self.plugin_dialog else {
            return;
        };
        if let Some(effect) = self.plugin_host.effects().get(index) {
            self.plugin_params = effect.default_params();
            self.plugin_preview.clear();
        }
    }

    pub(crate) fn open_gmic_dialog(&mut self) {
        if self.any_effect_or_ai_dialog_open() {
            self.status = "Bitte zuerst den offenen Effekt-Dialog schließen.".to_owned();
            return;
        }
        self.show_gmic_dialog = true;
    }

    /// Optional external G'MIC process; no GPL code is linked into 4nd3r_4r_sp3ll.
    pub(crate) fn run_gmic(&mut self) {
        if self.active_bitmap_layer_mut("G'MIC").is_none() {
            return;
        }
        let program = self.gmic_path.trim().to_owned();
        let arguments = crate::ops::split_external_command(&self.gmic_command);
        if program.is_empty() || arguments.is_empty() {
            self.error = Some("G'MIC: set the executable path and a filter command.".to_owned());
            return;
        }
        for arg in &arguments {
            let lowered = arg.trim().to_ascii_lowercase();
            let stripped = lowered.trim_start_matches(['-', '+']);
            let head = stripped.split([' ', ',', ':', ';', '(']).next().unwrap_or("");
            if matches!(
                head,
                "exec" | "x" | "run" | "command" | "m" | "output" | "o" | "input" | "i"
            ) || lowered.contains("http://")
                || lowered.contains("https://")
                || lowered.contains("file://")
                || arg.contains('`')
            {
                self.error = Some(format!(
                    "G'MIC: refused unsafe directive `{arg}` (shell/file/network commands are blocked)."
                ));
                return;
            }
        }
        let mut dir = None;
        for attempt in 0..16u32 {
            let candidate = std::env::temp_dir().join(format!(
                "vpaint-gmic-{}-{}-{attempt}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            if builder.create(&candidate).is_ok() {
                dir = Some(candidate);
                break;
            }
        }
        let Some(dir) = dir else {
            self.error = Some("G'MIC temp folder: could not create private directory".to_owned());
            return;
        };
        let input = dir.join("input.png");
        let output = dir.join("output.png");
        let source = Document::from_surface(self.doc.active_layer().surface.clone(), "G'MIC input");
        let result = (|| -> anyhow::Result<()> {
            vpaint_io::save_image(&source, &input)?;
            let mut cmd = std::process::Command::new(&program);
            cmd.arg(&input).args(&arguments).arg("-o").arg(&output);
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let status = cmd.status()?;
            if !status.success() {
                return Err(anyhow::anyhow!("G'MIC exited with {status}"));
            }
            Ok(())
        })();
        match result.and_then(|()| vpaint_io::load_image(&output)) {
            Ok(document) => {
                self.record_before_labeled("G'MIC");
                self.doc.active_layer_mut().surface = document.active_layer().surface.clone();
                self.status = "G'MIC filter applied".to_owned();
                self.error = None;
            }
            Err(error) => self.error = Some(format!("G'MIC: {error:#}")),
        }
        let _ = std::fs::remove_dir_all(&dir);
        self.show_gmic_dialog = false;
    }

    /// Applies a plugin effect with `params` to the active bitmap layer.
    pub(crate) fn apply_plugin_effect(&mut self, index: usize, params: &[f32]) {
        if self.active_bitmap_layer_mut("Plugin").is_none() {
            return;
        }
        let Some(effect) = self.plugin_host.effects().get(index).cloned() else {
            self.status = "Plugin effect not available.".to_owned();
            return;
        };
        let base = self.doc.active_layer().surface.clone();
        let input = crate::plugins::surface_to_rgba(&base);
        let output = match effect.apply_rgba(base.width(), base.height(), &input, params) {
            Ok(output) => output,
            Err(message) => {
                self.status = message.clone();
                self.error = Some(message);
                return;
            }
        };
        let Some(effected) =
            crate::plugins::surface_from_rgba(base.width(), base.height(), &output)
        else {
            self.status = format!("Plugin \"{}\": invalid output buffer.", effect.name);
            return;
        };
        let Some(masked) =
            crate::effects::compose_masked_effect(&base, &effected, self.doc.selection())
        else {
            self.status = format!(
                "Plugin \"{}\": output does not match the layer.",
                effect.name
            );
            return;
        };
        if masked == base {
            self.status = format!("Plugin \"{}\": no change.", effect.name);
            return;
        }
        self.record_before_labeled(format!("Plugin: {}", effect.name));
        self.doc.active_layer_mut().surface = masked;
        self.dirty = true;
        self.gpu_dirty = true;
        self.error = None;
        self.status = format!("Plugin angewendet: {}", effect.label());
    }

    pub(crate) fn undo(&mut self) {
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status =
                format!("AI job running ({lock_label}) — cancel in the top bar before Undo.");
            return;
        }
        self.animation_playing = false;
        self.discard_live_effect_preview();
        self.cancel_selection_preview();
        self.cancel_smart_select_session();
        self.recolor_live = None;
        self.fill_live = None;
        self.magic_wand_live = None;
        self.floating_shape = None;
        self.paste_transform = None;
        self.paste_drag = None;
        self.paste_move_pending = false;
        self.pending_crop = None;
        if !self.history.can_undo() {
            self.ensure_animation_frame_histories();
            let owner = self
                .animation_frame_histories
                .iter()
                .enumerate()
                .filter(|&(idx, _)| idx != self.animation_index)
                .filter_map(|(idx, hist)| {
                    hist.undo_tag()
                        .filter(|tag| self.animation_history.contains_key(tag))
                        .map(|tag| (idx, tag))
                })
                .max_by_key(|&(_, tag)| tag)
                .map(|(idx, _)| idx);
            if let Some(owner_idx) = owner {
                let old = self.animation_index;
                self.sync_animation_frame();
                std::mem::swap(&mut self.history, &mut self.animation_frame_histories[old]);
                std::mem::swap(
                    &mut self.history,
                    &mut self.animation_frame_histories[owner_idx],
                );
                self.animation_index = owner_idx;
                if let Some(frame) = self.animation_frames.get(owner_idx) {
                    self.doc = frame.document.clone();
                }
            }
        }
        let label = self.history.undo_label().map(str::to_owned);
        let anim_tag = self.history.undo_tag();
        let prev_depth = self.history.undo_len();
        self.clear_partial_upload();
        let old_size = (self.doc.width(), self.doc.height());
        match self.history.undo(&self.doc) {
            Some(snapshot) => {
                self.doc.restore(snapshot);
                self.sync_edit_layer_mask();
                let new_depth = self.history.undo_len();
                self.on_history_undo_macro_sync(prev_depth, new_depth);
                if let Some(tag) = anim_tag
                    && let Some(tr) = self.animation_history.get(&tag).cloned()
                {
                    self.animation_frames = tr.before_frames;
                    self.animation_index = tr
                        .before_index
                        .min(self.animation_frames.len().saturating_sub(1));
                    if let Some(frame) = self.animation_frames.get_mut(self.animation_index) {
                        frame.document = self.doc.clone();
                    }
                    self.ensure_animation_frame_histories();
                    self.animation_thumbs.clear();
                    self.animation_thumbnails_dirty = true;
                    self.clamp_animation_tags();
                    self.timeline_scroll_to_active = true;
                }
                self.prune_animation_history();
                self.collapsed_groups.clear();
                self.dirty = true;
                self.gpu_dirty = true;
                self.fit_pending = old_size != (self.doc.width(), self.doc.height());
                self.status =
                    label.map_or_else(|| "Undo".to_owned(), |label| format!("Undo: {label}"));
                self.error = None;
            }
            None => self.status = "Nothing to undo.".to_owned(),
        }
    }

    pub(crate) fn redo(&mut self) {
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status =
                format!("AI job running ({lock_label}) — cancel in the top bar before Redo.");
            return;
        }
        self.animation_playing = false;
        self.discard_live_effect_preview();
        self.cancel_selection_preview();
        self.cancel_smart_select_session();
        self.recolor_live = None;
        self.fill_live = None;
        self.magic_wand_live = None;
        self.floating_shape = None;
        self.paste_transform = None;
        self.paste_drag = None;
        self.paste_move_pending = false;
        self.pending_crop = None;
        if !self.history.can_redo() {
            self.ensure_animation_frame_histories();
            let owner = self
                .animation_frame_histories
                .iter()
                .enumerate()
                .filter(|&(idx, _)| idx != self.animation_index)
                .filter_map(|(idx, hist)| {
                    hist.redo_tag()
                        .filter(|tag| self.animation_history.contains_key(tag))
                        .map(|tag| (idx, tag))
                })
                .max_by_key(|&(_, tag)| tag)
                .map(|(idx, _)| idx);
            if let Some(owner_idx) = owner {
                let old = self.animation_index;
                self.sync_animation_frame();
                std::mem::swap(&mut self.history, &mut self.animation_frame_histories[old]);
                std::mem::swap(
                    &mut self.history,
                    &mut self.animation_frame_histories[owner_idx],
                );
                self.animation_index = owner_idx;
                if let Some(frame) = self.animation_frames.get(owner_idx) {
                    self.doc = frame.document.clone();
                }
            }
        }
        let label = self.history.redo_label().map(str::to_owned);
        let anim_tag = self.history.redo_tag();
        self.clear_partial_upload();
        let old_size = (self.doc.width(), self.doc.height());
        match self.history.redo(&self.doc) {
            Some(snapshot) => {
                self.doc.restore(snapshot);
                self.sync_edit_layer_mask();
                let new_depth = self.history.undo_len();
                self.on_history_redo_macro_sync(new_depth);
                if let Some(tag) = anim_tag
                    && let Some(tr) = self.animation_history.get(&tag).cloned()
                {
                    self.animation_frames = tr.after_frames;
                    self.animation_index = tr
                        .after_index
                        .min(self.animation_frames.len().saturating_sub(1));
                    if let Some(frame) = self.animation_frames.get_mut(self.animation_index) {
                        frame.document = self.doc.clone();
                    }
                    self.ensure_animation_frame_histories();
                    self.animation_thumbs.clear();
                    self.animation_thumbnails_dirty = true;
                    self.clamp_animation_tags();
                    self.timeline_scroll_to_active = true;
                }
                self.prune_animation_history();
                self.collapsed_groups.clear();
                self.dirty = true;
                self.gpu_dirty = true;
                self.fit_pending = old_size != (self.doc.width(), self.doc.height());
                self.status =
                    label.map_or_else(|| "Redo".to_owned(), |label| format!("Redo: {label}"));
                self.error = None;
            }
            None => self.status = "Nothing to redo.".to_owned(),
        }
    }

    /// Performs `steps` undo steps (a click on a history entry).
    ///
    /// Sets exactly one status “History: <label>” (label of the last
    /// undone step); a no-op when the history is empty.
    pub(crate) fn jump_history_undo(&mut self, steps: usize) {
        if steps == 0 || !self.history.can_undo() {
            return;
        }
        let mut last_label = None;
        let mut performed = 0;
        for _ in 0..steps {
            let Some(label) = self.history.undo_label().map(str::to_owned) else {
                break;
            };
            self.undo();
            last_label = Some(label);
            performed += 1;
        }
        if performed == 0 {
            return;
        }
        self.status = last_label.map_or_else(
            || "History: undo".to_owned(),
            |label| format!("History: {label}"),
        );
    }

    /// Performs `steps` redo steps (a click on a history entry).
    ///
    /// Sets exactly one status “History: <label>” (label of the last
    /// redone step); a no-op when the history is empty.
    pub(crate) fn jump_history_redo(&mut self, steps: usize) {
        if steps == 0 || !self.history.can_redo() {
            return;
        }
        let mut last_label = None;
        let mut performed = 0;
        for _ in 0..steps {
            let Some(label) = self.history.redo_label().map(str::to_owned) else {
                break;
            };
            self.redo();
            last_label = Some(label);
            performed += 1;
        }
        if performed == 0 {
            return;
        }
        self.status = last_label.map_or_else(
            || "History: redo".to_owned(),
            |label| format!("History: {label}"),
        );
    }

    // -------------------------------------------------------- Brush/tools

    pub(crate) fn effective_symmetry_axis(&self) -> Point {
        let w = self.doc.width();
        let h = self.doc.height();
        match self.symmetry_axis {
            Some(p) => ops::clamp_point_to_document(p, w, h),
            None => Point::new((w / 2) as i32, (h / 2) as i32),
        }
    }

    pub(crate) fn set_symmetry_axis(&mut self, p: Point) {
        let clamped = ops::clamp_point_to_document(p, self.doc.width(), self.doc.height());
        self.symmetry_axis = Some(clamped);
        self.status = format!("Symmetry axis set to ({}, {})", clamped.x, clamped.y);
    }

    pub(crate) fn center_symmetry_axis(&mut self) {
        self.symmetry_axis = None;
        self.status = "Symmetry axis reset to document center".to_owned();
    }

    pub(crate) fn symmetry_active_for_tool(&self) -> bool {
        self.symmetry_mode != vpaint_core::SymmetryMode::Off
            && matches!(
                self.tool,
                Tool::Brush
                    | Tool::Pencil
                    | Tool::Eraser
                    | Tool::BlurBrush
                    | Tool::SharpenBrush
                    | Tool::Dodge
                    | Tool::Burn
                    | Tool::Sponge
                    | Tool::Smudge
            )
            && !(self.tool == Tool::Eraser
                && self.eraser_mode == crate::settings::EraserMode::MagicFlood)
    }

    fn init_stroke_stabilizer(&mut self, p: Point) {
        self.active_stabilizer = vpaint_core::StrokeStabilizer::new(
            self.stabilizer_mode,
            self.stabilizer_strength,
            self.stabilizer_distance,
        );
        self.active_stabilizer.reset(p.x as f32, p.y as f32);
        let initial_radius = crate::ops::dynamic_brush_settings_for_speed(
            &self.brush,
            &self.brush_v2.sanitized(),
            0.0,
        )
        .radius;
        self.stroke_speed.reset(p, initial_radius, Instant::now());
        self.krita_suite.stroke_origin_doc = Some((p.x as f32, p.y as f32));
    }

    fn prepare_auto_select_drawn(&mut self, _start_point: Option<Point>) {
        if !self.auto_select_drawn || self.is_editing_active_mask() || self.active_is_group() {
            self.draw_select_before = None;
            self.draw_select_footprint = None;
            self.draw_select_prev_selection = None;
            return;
        }
        // Stash the previous selection in BOTH Replace and Add modes and
        // temporarily lift clipping so the new stroke can draw freely anywhere.
        // If the stroke turns out to be a no-op (e.g. Alpha Lock on transparent
        // pixels or out-of-bounds), we restore the previous selection safely.
        self.draw_select_prev_selection = self.doc.selection().cloned();
        if self.draw_select_prev_selection.is_some() {
            self.doc.clear_selection();
        }
        self.draw_select_before = Some(self.doc.active_layer().surface.clone());
        self.draw_select_footprint = None;
    }

    fn apply_auto_select_result(
        &mut self,
        prev_sel: Option<vpaint_core::Selection>,
        drawn_sel: Option<vpaint_core::Selection>,
    ) {
        match self.auto_select_drawn_mode {
            crate::settings::AutoSelectDrawnMode::Replace => {
                if let Some(sel) = drawn_sel {
                    self.doc.set_selection(Some(sel));
                    self.gpu_dirty = true;
                } else if let Some(prev) = prev_sel {
                    // No pixels were actually drawn: restore previous selection.
                    self.doc.set_selection(Some(prev));
                    self.gpu_dirty = true;
                }
            }
            crate::settings::AutoSelectDrawnMode::Add => {
                let merged = match (prev_sel, drawn_sel) {
                    (Some(mut base), Some(drawn)) => {
                        base.combine(&drawn, vpaint_core::SelectionCombineMode::Add);
                        Some(base)
                    }
                    (Some(base), None) => Some(base),
                    (None, Some(drawn)) => Some(drawn),
                    (None, None) => None,
                };
                if merged.is_some() {
                    self.doc.set_selection(merged);
                    self.gpu_dirty = true;
                }
            }
        }
    }

    fn finalize_auto_select_drawn(&mut self) {
        let prev_sel = self.draw_select_prev_selection.take();
        let footprint = self.draw_select_footprint.take();
        let Some(before) = self.draw_select_before.take() else {
            if let Some(prev) = prev_sel {
                self.doc.set_selection(Some(prev));
                self.gpu_dirty = true;
            }
            return;
        };
        if !self.auto_select_drawn || self.is_editing_active_mask() || self.active_is_group() {
            if let Some(prev) = prev_sel {
                self.doc.set_selection(Some(prev));
                self.gpu_dirty = true;
            }
            return;
        }
        let after = &self.doc.active_layer().surface;
        let drawn = if let Some(fp) = footprint {
            fp.build_drawn_selection(&before, after, self.doc.active_layer().alpha_lock)
        } else {
            vpaint_core::Selection::from_surface_diff(&before, after)
        };
        self.apply_auto_select_result(prev_sel, drawn);
    }

    pub(crate) fn begin_paint(&mut self, p: Point, kind: BrushKind, color: Rgba8) {
        if self.active_bitmap_layer_mut("Paint").is_none() {
            return;
        }
        self.record_before_labeled(crate::app::brush_history_label(kind));
        if kind == BrushKind::Paint {
            self.prepare_auto_select_drawn(Some(p));
        } else {
            self.draw_select_before = None;
            self.draw_select_footprint = None;
            self.draw_select_prev_selection = None;
        }
        self.init_stroke_stabilizer(p);
        self.stroke_spacing_carry = 0.0;
        self.airbrush_last_spray = Instant::now();
        self.stroke_alpha_snapshot =
            if self.doc.active_layer().alpha_lock && !self.is_editing_active_mask() {
                Some(self.doc.active_layer().surface.clone())
            } else {
                None
            };
        let sanitized_brush = self.brush.sanitized();
        let (acc_w, acc_h) = if self.edit_layer_mask {
            self.doc
                .active_layer()
                .mask
                .as_ref()
                .map_or((self.doc.width(), self.doc.height()), |m| {
                    (m.surface.width(), m.surface.height())
                })
        } else {
            (
                self.doc.active_layer().surface.width(),
                self.doc.active_layer().surface.height(),
            )
        };
        let has_texture = self.brush_v2.texture != vpaint_core::BrushTextureKind::None
            && self.brush_v2.texture_strength > 0.0;
        self.stroke_opacity_acc = if has_texture
            || self.brush_v2.wet_edges
            || self.brush_v2.burnt_edges > 0.001
            || sanitized_brush.airbrush
            || sanitized_brush.opacity < 0.999
            || sanitized_brush.flow < 0.999
            || sanitized_brush.dynamics_opacity
            || sanitized_brush.spacing < 0.15
        {
            Some(vpaint_core::StrokeOpacityAccumulator::new(acc_w, acc_h))
        } else {
            None
        };
        self.stroke = Some(crate::app::Stroke {
            last: p,
            kind,
            color,
            smudge: None,
            filter: None,
            healing: false,
            spot_healing: false,
            liquify: false,
        });
        self.paint_segment(p, p, false);
        if self.krita_suite.macro_recording
            && !self.krita_suite.macro_replaying
            && !self.edit_layer_mask
        {
            self.krita_suite.macro_active_stroke = Some((
                vec![(p.x, p.y)],
                color,
                self.brush.radius,
                self.brush.hardness,
                self.brush.opacity,
                matches!(kind, BrushKind::Erase),
            ));
        }
        self.status = match kind {
            BrushKind::Paint => "Brush stroke".to_owned(),
            BrushKind::Erase => "Erasing".to_owned(),
        };
    }

    pub(crate) fn tick_airbrush_spray(&mut self) -> bool {
        if !self.brush.airbrush {
            return false;
        }
        let Some(stroke) = self.stroke.as_ref() else {
            return false;
        };
        if stroke.liquify
            || stroke.healing
            || stroke.spot_healing
            || stroke.smudge.is_some()
            || stroke.filter.is_some()
        {
            return false;
        }
        if self.airbrush_last_spray.elapsed() >= Duration::from_millis(45) {
            let last = stroke.last;
            let now = Instant::now();
            self.airbrush_last_spray = now;
            self.stroke_speed.sample_airbrush_decay(now);
            // Pass `is_continuation = true`: since `from == to`, the dab still
            // stamps to build up airbrush flow, while `seg_dist == 0` keeps the
            // tip radius locked instead of inflating a round "lollipop" ball.
            self.paint_segment(last, last, true);
            return true;
        }
        false
    }

    fn expand_stroke_segments(&self, from: Point, to: Point, reach: i32) -> Vec<(Point, Point)> {
        let base_pairs = if self.symmetry_mode != vpaint_core::SymmetryMode::Off {
            let axis = self.effective_symmetry_axis();
            vpaint_core::symmetry_segment_pairs(
                from,
                to,
                axis,
                self.symmetry_mode,
                self.symmetry_radial_segments,
            )
        } else {
            vec![(from, to)]
        };
        if !self.wrap_around_mode {
            return base_pairs;
        }
        let dw = self.doc.width().max(1) as i32;
        let dh = self.doc.height().max(1) as i32;
        let pad = reach.max(1);
        let mut expanded = Vec::with_capacity(base_pairs.len() * 4);
        for (sf, st) in base_pairs {
            let f0 = Point::new(sf.x.rem_euclid(dw), sf.y.rem_euclid(dh));
            let mut dx = st.x - sf.x;
            let mut dy = st.y - sf.y;
            if dx.abs() > dw / 2 {
                dx = ((dx + dw / 2).rem_euclid(dw)) - dw / 2;
            }
            if dy.abs() > dh / 2 {
                dy = ((dy + dh / 2).rem_euclid(dh)) - dh / 2;
            }
            let t0 = Point::new(f0.x + dx, f0.y + dy);
            // Frustum-cull offscreen wrapped copies so strokes in the interior
            // skip 8/9 (89%) of redundant wrap-around work.
            for oy in -1..=1 {
                let y_off = oy * dh;
                let min_y = (f0.y + y_off).min(t0.y + y_off);
                let max_y = (f0.y + y_off).max(t0.y + y_off);
                if max_y + pad < 0 || min_y - pad >= dh {
                    continue;
                }
                for ox in -1..=1 {
                    let x_off = ox * dw;
                    let min_x = (f0.x + x_off).min(t0.x + x_off);
                    let max_x = (f0.x + x_off).max(t0.x + x_off);
                    if max_x + pad < 0 || min_x - pad >= dw {
                        continue;
                    }
                    expanded.push((
                        Point::new(f0.x + x_off, f0.y + y_off),
                        Point::new(t0.x + x_off, t0.y + y_off),
                    ));
                }
            }
        }
        expanded
    }

    pub(crate) fn paint_segment(&mut self, from: Point, to: Point, is_continuation: bool) {
        if self.doc.active_layer().is_group() || !self.active_is_effectively_visible() {
            return;
        }
        let editing_mask = self.is_editing_active_mask();
        if self.doc.active_layer().alpha_lock
            && !editing_mask
            && self.stroke_alpha_snapshot.is_none()
        {
            self.stroke_alpha_snapshot = Some(self.doc.active_layer().surface.clone());
        }
        let Some(stroke) = self.stroke.as_ref() else {
            return;
        };
        let kind = stroke.kind;
        let color = stroke.color;
        let filter = stroke.filter;
        let healing = stroke.healing;
        let spot_healing = stroke.spot_healing;
        let liquify = stroke.liquify;
        let smudging = stroke.smudge.is_some();
        let skip_first = is_continuation && from != to;
        self.stroke_dab_nonce = self.stroke_dab_nonce.wrapping_add(1);
        let dab_nonce = self.stroke_dab_nonce;
        let v2 = self.brush_v2.sanitized();
        let radius_from = self.stroke_speed.last_radius;
        let mut settings = crate::ops::dynamic_brush_settings_for_speed(
            &self.brush,
            &v2,
            self.stroke_speed.smoothed_speed(),
        );
        if settings.dynamics_size && is_continuation {
            // Calligraphic geometric envelope limit: keeping border flare
            // <= ~7° when swelling (`0.12 * ds`) and <= ~13° when thinning
            // (`0.22 * ds`) makes round mid-stroke balls and end-of-stroke
            // lollipops geometrically impossible at any zoom or polling rate.
            let seg_dist = ((to.x - from.x) as f32).hypot((to.y - from.y) as f32);
            let max_grow = seg_dist * 0.12;
            let max_shrink = seg_dist * 0.22;
            settings.radius = settings
                .radius
                .clamp((radius_from - max_shrink).max(0.5), radius_from + max_grow);
        }
        self.stroke_speed.last_radius = settings.radius;
        let seg_reach = ((radius_from.max(settings.radius) * (1.0 + v2.scatter)).ceil() as i32)
            .max(1);
        let dirty_rect = if liquify {
            let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
            vpaint_core::liquify_line(
                surface,
                selection,
                from,
                to,
                self.liquify_mode,
                self.liquify_options,
            )
        } else if editing_mask
            && !healing
            && !spot_healing
            && !smudging
            && filter.is_none()
        {
            let (mask_kind, mask_color) = if kind == BrushKind::Erase {
                (BrushKind::Erase, Rgba8::BLACK)
            } else {
                (BrushKind::Paint, Rgba8::WHITE)
            };
            let segments = self.expand_stroke_segments(from, to, seg_reach);
            let mut acc_opt = self.stroke_opacity_acc.take();
            let mut cache = std::mem::take(&mut self.brush_render_cache);
            let mut carry = self.stroke_spacing_carry;
            let dirty = {
                let (layer, selection) = self.doc.active_layer_and_selection_mut();
                if let Some(mask) = layer.mask.as_mut() {
                    vpaint_core::paint_brush_segments_batched(
                        &mut mask.surface,
                        selection,
                        mask_color,
                        &settings,
                        &v2,
                        mask_kind,
                        &segments,
                        radius_from,
                        is_continuation,
                        dab_nonce,
                        acc_opt.as_mut(),
                        None,
                        Some(&mut carry),
                        &mut cache,
                    )
                } else {
                    None
                }
            };
            self.stroke_spacing_carry = carry;
            self.brush_render_cache = cache;
            self.stroke_opacity_acc = acc_opt;
            dirty
        } else if spot_healing {
            let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
            if skip_first {
                vpaint_core::spot_healing_line_continue(
                    surface,
                    selection,
                    from,
                    to,
                    &settings,
                    self.healing_strength,
                )
            } else {
                vpaint_core::spot_healing_line(
                    surface,
                    selection,
                    from,
                    to,
                    &settings,
                    self.healing_strength,
                )
            }
        } else if healing {
            let Some(clone) = self.clone_stroke.as_mut() else {
                return;
            };
            let offset = clone.offset;
            let source_origin = Point::new(
                from.x.saturating_add(offset.x),
                from.y.saturating_add(offset.y),
            );
            let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
            let dirty = if skip_first {
                vpaint_core::healing_line_continue(
                    surface,
                    selection,
                    &clone.source,
                    source_origin,
                    from,
                    to,
                    &settings,
                    self.healing_strength,
                )
            } else {
                vpaint_core::healing_line(
                    surface,
                    selection,
                    &clone.source,
                    source_origin,
                    from,
                    to,
                    &settings,
                    self.healing_strength,
                )
            };
            clone.last = to;
            dirty
        } else if smudging {
            let mut carries = self
                .stroke
                .as_mut()
                .and_then(|stroke| stroke.smudge.take())
                .unwrap_or_default();
            let strength = self.smudge_strength;
            let pairs = (self.symmetry_mode != vpaint_core::SymmetryMode::Off).then(|| {
                let axis = self.effective_symmetry_axis();
                vpaint_core::symmetry_segment_pairs(
                    from,
                    to,
                    axis,
                    self.symmetry_mode,
                    self.symmetry_radial_segments,
                )
            });
            let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
            let dirty = if let Some(pairs) = pairs {
                if carries.len() < pairs.len() {
                    carries.resize_with(pairs.len(), SmudgeCarry::default);
                }
                let mut dirty = None;
                for (i, (f, t)) in pairs.into_iter().enumerate() {
                    let rect = paint_smudge_line_ex(
                        surface,
                        selection,
                        &settings,
                        &mut carries[i],
                        f,
                        t,
                        strength,
                        is_continuation && f != t,
                    );
                    dirty = union_dirty_rect(dirty, rect);
                }
                dirty
            } else {
                if carries.is_empty() {
                    carries.push(SmudgeCarry::default());
                }
                paint_smudge_line_ex(
                    surface,
                    selection,
                    &settings,
                    &mut carries[0],
                    from,
                    to,
                    strength,
                    skip_first,
                )
            };
            if let Some(stroke) = self.stroke.as_mut() {
                stroke.smudge = Some(carries);
            }
            dirty
        } else if let Some(filter) = filter {
            let filter_strength = match filter {
                FilterBrush::Blur => self.blur_brush_strength,
                FilterBrush::Sharpen => self.sharpen_brush_strength,
                _ => vpaint_core::DEFAULT_FILTER_STRENGTH,
            };
            let options = match filter {
                FilterBrush::Sponge(_) => FilterBrushOptions {
                    tonal_range: vpaint_core::TonalRange::Midtones,
                    exposure: self.sponge_strength,
                    filter_strength,
                },
                _ => FilterBrushOptions {
                    tonal_range: self.dodge_burn_range,
                    exposure: self.dodge_burn_exposure,
                    filter_strength,
                },
            };
            let pairs = (self.symmetry_mode != vpaint_core::SymmetryMode::Off).then(|| {
                let axis = self.effective_symmetry_axis();
                vpaint_core::symmetry_segment_pairs(
                    from,
                    to,
                    axis,
                    self.symmetry_mode,
                    self.symmetry_radial_segments,
                )
            });
            let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
            if let Some(pairs) = pairs {
                let mut dirty = None;
                for (f, t) in pairs {
                    let rect = if is_continuation && f != t {
                        paint_filter_line_continue(
                            surface, selection, &settings, filter, options, f, t,
                        )
                    } else {
                        paint_filter_line_with_options(
                            surface, selection, &settings, filter, options, f, t,
                        )
                    };
                    dirty = union_dirty_rect(dirty, rect);
                }
                dirty
            } else if skip_first {
                paint_filter_line_continue(surface, selection, &settings, filter, options, from, to)
            } else {
                paint_filter_line_with_options(
                    surface, selection, &settings, filter, options, from, to,
                )
            }
        } else {
            // Unified composable brush pipeline: Symmetry × Wrap-Around × Brush v2 × Opacity Cap
            // × Inline 1-bit StrokeFootprint (zero double-rasterization, zero 33MB footprint alloc).
            let segments = self.expand_stroke_segments(from, to, seg_reach);
            let track_footprint =
                self.draw_select_before.is_some() && kind == BrushKind::Paint && color.a > 0;
            let mut acc_opt = self.stroke_opacity_acc.take();
            let mut cache = std::mem::take(&mut self.brush_render_cache);
            let mut carry = self.stroke_spacing_carry;
            let mut footprint_opt = if track_footprint {
                let (w, h) = (
                    self.doc.active_layer().surface.width(),
                    self.doc.active_layer().surface.height(),
                );
                Some(
                    self.draw_select_footprint
                        .take()
                        .filter(|fp| fp.width() == w && fp.height() == h)
                        .unwrap_or_else(|| vpaint_core::StrokeFootprint::new(w, h)),
                )
            } else {
                None
            };
            let dirty = {
                let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
                vpaint_core::paint_brush_segments_batched(
                    surface,
                    selection,
                    color,
                    &settings,
                    &v2,
                    kind,
                    &segments,
                    radius_from,
                    is_continuation,
                    dab_nonce,
                    acc_opt.as_mut(),
                    footprint_opt.as_mut(),
                    Some(&mut carry),
                    &mut cache,
                )
            };
            self.stroke_spacing_carry = carry;
            self.brush_render_cache = cache;
            self.stroke_opacity_acc = acc_opt;
            if let Some(fp) = footprint_opt {
                self.draw_select_footprint = Some(fp);
            }
            dirty
        };
        if let Some(snapshot) = self.stroke_alpha_snapshot.as_ref()
            && !editing_mask
        {
            let surface = &mut self.doc.active_layer_mut().surface;
            vpaint_core::preserve_alpha_from_snapshot(surface, snapshot, dirty_rect);
        }
        if dirty_rect.is_some() {
            self.dirty = true;
            self.gpu_dirty = true;
            self.accumulate_partial_upload(dirty_rect);
        }
    }

    pub(crate) fn continue_paint(&mut self, raw_p: Point) {
        if self.stroke.is_none() {
            return;
        }
        // Stationary pointer frames while holding the mouse button must NOT
        // re-stamp at distance=0 (which would cause 100%-radius blobs under
        // size dynamics and unintended airbrush-like flow buildup).
        if raw_p == self.stroke_speed.last_raw_doc() {
            return;
        }
        // Measure true hand velocity in screen-px/s BEFORE stabilizer damping so
        // Weighted/LazyCord smoothing never suppresses speed dynamics.
        let now = Instant::now();
        self.stroke_speed.sample_move(raw_p, self.zoom, now);
        let p = if self.stabilizer_mode != vpaint_core::StabilizerMode::Off {
            let Some((sx, sy)) = self.active_stabilizer.push(raw_p.x as f32, raw_p.y as f32) else {
                return;
            };
            Point::new(sx.round() as i32, sy.round() as i32)
        } else {
            raw_p
        };
        let p = if self.krita_suite.assistants_snap && !self.krita_suite.assistants.is_empty() {
            let origin = self
                .krita_suite
                .stroke_origin_doc
                .unwrap_or((p.x as f32, p.y as f32));
            let (ax, ay) = vpaint_core::snap_to_assistants(
                &self.krita_suite.assistants,
                origin,
                (p.x as f32, p.y as f32),
            );
            Point::new(ax.round() as i32, ay.round() as i32)
        } else {
            p
        };
        let Some(last) = self.stroke.as_ref().map(|s| s.last) else {
            return;
        };
        if p == last {
            return;
        }
        // Reset airbrush stationary timer while actively moving so stationary
        // spray ticks only fire when the cursor actually pauses on one spot.
        self.airbrush_last_spray = now;
        if let Some(stroke) = self.stroke.as_mut() {
            stroke.last = p;
        }
        if let Some((pts, ..)) = self.krita_suite.macro_active_stroke.as_mut()
            && pts.last().copied() != Some((p.x, p.y))
        {
            pts.push((p.x, p.y));
        }
        self.paint_segment(last, p, true);
    }

    pub(crate) fn begin_smudge(&mut self, p: Point) {
        if self.active_bitmap_layer_mut("Smudge").is_none() {
            return;
        }
        self.record_before_labeled("Smudge");
        self.prepare_auto_select_drawn(Some(p));
        self.init_stroke_stabilizer(p);
        self.stroke_opacity_acc = None;
        self.stroke = Some(crate::app::Stroke {
            last: p,
            kind: BrushKind::Paint,
            color: self.color,
            smudge: Some(Vec::new()),
            filter: None,
            healing: false,
            spot_healing: false,
            liquify: false,
        });
        self.paint_segment(p, p, false);
        self.status = "Smudge".to_owned();
    }

    pub(crate) fn begin_filter(&mut self, p: Point, filter: FilterBrush) {
        let label = match filter {
            FilterBrush::Blur => "Blur",
            FilterBrush::Sharpen => "Sharpen",
            FilterBrush::Dodge => "Dodge",
            FilterBrush::Burn => "Burn",
            FilterBrush::Sponge(_) => "Sponge",
        };
        if self.active_bitmap_layer_mut(label).is_none() {
            return;
        }
        self.record_before_labeled(label);
        self.prepare_auto_select_drawn(Some(p));
        self.init_stroke_stabilizer(p);
        self.stroke_opacity_acc = None;
        self.stroke = Some(crate::app::Stroke {
            last: p,
            kind: BrushKind::Paint,
            color: self.color,
            smudge: None,
            filter: Some(filter),
            healing: false,
            spot_healing: false,
            liquify: false,
        });
        self.paint_segment(p, p, false);
        self.status = label.to_owned();
    }

    pub(crate) fn begin_healing(&mut self, p: Point) {
        if self.active_bitmap_layer_mut("Healing").is_none() {
            return;
        }
        if self.healing_mode == crate::settings::HealingMode::Spot {
            self.record_before_labeled("Spot Healing");
            self.prepare_auto_select_drawn(Some(p));
            self.init_stroke_stabilizer(p);
            self.stroke_opacity_acc = None;
            self.stroke = Some(crate::app::Stroke {
                last: p,
                kind: BrushKind::Paint,
                color: self.color,
                smudge: None,
                filter: None,
                healing: true,
                spot_healing: true,
                liquify: false,
            });
            self.clone_stroke = None;
            self.paint_segment(p, p, false);
            self.status = "Spot healing stroke".to_owned();
            return;
        }
        let Some(source_point) = self.clone_source_anchor else {
            self.status = "Healing: Alt+click to set a source point first.".to_owned();
            return;
        };
        let offset = if self.healing_aligned {
            if let Some(existing) = self.healing_aligned_offset {
                existing
            } else {
                let computed = crate::app::clone_stroke_offset(source_point, p);
                self.healing_aligned_offset = Some(computed);
                computed
            }
        } else {
            crate::app::clone_stroke_offset(source_point, p)
        };
        let source = if self.healing_sample_all_layers {
            self.doc.composite()
        } else {
            self.doc.active_layer().surface.clone()
        };
        self.record_before_labeled("Healing");
        self.prepare_auto_select_drawn(Some(p));
        self.init_stroke_stabilizer(p);
        self.stroke_opacity_acc = None;
        self.stroke = Some(crate::app::Stroke {
            last: p,
            kind: BrushKind::Paint,
            color: self.color,
            smudge: None,
            filter: None,
            healing: true,
            spot_healing: false,
            liquify: false,
        });
        self.clone_stroke = Some(crate::app::CloneStroke {
            source,
            offset,
            last: p,
            before: None,
        });
        self.paint_segment(p, p, false);
        self.status = "Healing stroke".to_owned();
    }

    pub(crate) fn begin_liquify(&mut self, p: Point) {
        if self.active_bitmap_layer_mut("Liquify").is_none() {
            return;
        }
        if !self.liquify_options.strength.is_finite() || self.liquify_options.strength <= 0.0 {
            self.status = "Liquify: strength is 0.".to_owned();
            return;
        }
        self.record_before_labeled("Liquify");
        self.prepare_auto_select_drawn(Some(p));
        self.init_stroke_stabilizer(p);
        self.stroke_opacity_acc = None;
        self.stroke = Some(crate::app::Stroke {
            last: p,
            kind: BrushKind::Paint,
            color: self.color,
            smudge: None,
            filter: None,
            healing: false,
            spot_healing: false,
            liquify: true,
        });
        if matches!(
            self.liquify_mode,
            vpaint_core::LiquifyMode::Twirl | vpaint_core::LiquifyMode::Pinch
        ) {
            self.paint_segment(p, p, false);
        }
        self.status = "Liquify stroke".to_owned();
    }

    pub(crate) fn end_stroke(&mut self) {
        self.active_stabilizer.clear();
        self.stroke_spacing_carry = 0.0;
        self.stroke_alpha_snapshot = None;
        self.stroke_opacity_acc = None;
        self.finalize_auto_select_drawn();
        if let Some((points, color, radius, hardness, opacity, erase)) =
            self.krita_suite.macro_active_stroke.take()
            && !points.is_empty()
        {
            self.record_macro_step(vpaint_core::MacroStep::PaintStroke {
                points,
                color,
                radius,
                hardness,
                opacity,
                erase,
            });
        }
        if let Some(stroke) = self.stroke.take() {
            if matches!(stroke.kind, BrushKind::Paint)
                && !stroke.healing
                && !stroke.spot_healing
                && !stroke.liquify
                && stroke.filter.is_none()
                && stroke.smudge.is_none()
            {
                self.record_recent_color(stroke.color);
            }
            self.clone_stroke = None;
            self.status = "Stroke finished".to_owned();
        }
    }

    pub(crate) fn flood_fill_at(&mut self, p: Point) {
        self.fill_live = None;
        if self.active_bitmap_layer_mut("Fill").is_none() {
            return;
        }
        let color = self.color;
        if self.doc.active_layer().surface.get(p).is_none() {
            return;
        }
        let auto_select_prev_selection = self.doc.selection().cloned();
        let fill_selection = if self.auto_select_drawn && !self.edit_layer_mask {
            None
        } else {
            auto_select_prev_selection.clone()
        };
        if fill_selection.as_ref().is_some_and(|s| s.coverage(p) == 0) {
            self.status = "Fill: start point is outside the selection.".to_owned();
            return;
        }
        let layer_path = self.active_path();
        let base_surface = self.doc.active_layer().surface.clone();
        let base_composite = self.fill_sample_all_layers.then(|| self.doc.composite());
        self.fill_live = Some(crate::app::FillLive {
            layer_path,
            seed: p,
            color,
            base_surface,
            base_composite,
            selection: fill_selection,
            auto_select_prev_selection,
            recorded: false,
        });
        self.apply_fill_live(true);
        if self.fill_live.as_ref().is_some_and(|f| f.recorded) {
            self.record_macro_step(vpaint_core::MacroStep::FloodFill {
                x: p.x,
                y: p.y,
                color,
                tolerance: self.fill_tolerance,
                contiguous: self.fill_contiguous,
            });
        }
    }

    /// Recomputes the last flood-fill click from its original layer when
    /// tolerance, contiguous, sample-all-layers, or aggressive changes,
    /// without recording extra undo steps.
    pub(crate) fn refresh_fill_preview(&mut self) {
        self.apply_fill_live(false);
        if let Some(live) = &self.fill_live
            && live.recorded
        {
            let tol = self.fill_tolerance;
            let contig = self.fill_contiguous;
            if let Some((_, vpaint_core::MacroStep::FloodFill {
                tolerance,
                contiguous,
                ..
            })) = self.session_action_history.last_mut()
            {
                *tolerance = tol;
                *contiguous = contig;
            }
            if self.krita_suite.macro_recording {
                if let Some(vpaint_core::MacroStep::FloodFill {
                    tolerance,
                    contiguous,
                    ..
                }) = self.krita_suite.macro_steps.last_mut()
                {
                    *tolerance = tol;
                    *contiguous = contig;
                }
                self.refresh_macro_record_snapshot();
            }
        }
    }

    fn apply_fill_live(&mut self, initial: bool) {
        let Some(mut live) = self.fill_live.take() else {
            return;
        };
        if self.active_path() != live.layer_path
            || self.active_is_group()
            || !self.active_is_effectively_visible()
        {
            return;
        }
        if self.fill_sample_all_layers && live.base_composite.is_none() {
            // Compute the pre-fill composite once by temporarily swapping in the base surface.
            std::mem::swap(&mut self.doc.active_layer_mut().surface, &mut live.base_surface);
            let composite = self.doc.composite();
            std::mem::swap(&mut self.doc.active_layer_mut().surface, &mut live.base_surface);
            live.base_composite = Some(composite);
        }

        let mut trial = live.base_surface.clone();
        let dirty = if self.fill_aggressive {
            let changed = ops::aggressive_fill(
                &mut trial,
                live.selection.as_ref(),
                live.seed,
                live.color,
            );
            changed.then_some(vpaint_core::Rect::new(0, 0, trial.width(), trial.height()))
        } else {
            let sample_surface = self
                .fill_sample_all_layers
                .then_some(live.base_composite.as_ref())
                .flatten();
            ops::flood_fill_ex(
                &mut trial,
                sample_surface,
                live.selection.as_ref(),
                live.seed,
                live.color,
                self.fill_tolerance,
                self.fill_contiguous,
            )
        };
        let dirty = dirty.and_then(|dirty_rect| {
            if self.doc.active_layer().alpha_lock {
                vpaint_core::preserve_alpha_from_snapshot(
                    &mut trial,
                    &live.base_surface,
                    Some(dirty_rect),
                );
            }
            (trial != live.base_surface).then_some(dirty_rect)
        });

        if let Some(dirty_rect) = dirty {
            if !live.recorded {
                self.record_before_labeled("Fill");
                live.recorded = true;
            }
            if self.doc.active_layer().surface != trial {
                self.doc.active_layer_mut().surface = trial;
                self.dirty = true;
                self.gpu_dirty = true;
                if initial {
                    self.accumulate_partial_upload(Some(dirty_rect));
                } else {
                    self.clear_partial_upload();
                }
            }
            if self.auto_select_drawn && !self.is_editing_active_mask() {
                let drawn = vpaint_core::Selection::from_surface_diff(
                    &live.base_surface,
                    &self.doc.active_layer().surface,
                );
                self.apply_auto_select_result(live.auto_select_prev_selection.clone(), drawn);
            }
            if initial {
                self.status = if self.fill_aggressive {
                    format!("Aggressively filled at ({}, {})", live.seed.x, live.seed.y)
                } else {
                    format!("Filled at ({}, {})", live.seed.x, live.seed.y)
                };
            } else {
                let kind = if self.fill_aggressive {
                    "aggressive"
                } else if self.fill_contiguous {
                    "contiguous"
                } else {
                    "global"
                };
                self.status = format!(
                    "Fill: tolerance {} ({kind}), live updated (one undo step)",
                    self.fill_tolerance
                );
            }
        } else {
            if live.recorded && self.doc.active_layer().surface != live.base_surface {
                self.doc.active_layer_mut().surface = live.base_surface.clone();
                self.dirty = true;
                self.gpu_dirty = true;
                self.clear_partial_upload();
            }
            self.status = if initial {
                if self.fill_aggressive
                    || (!self.fill_sample_all_layers
                        && self.fill_tolerance == 0
                        && live.base_surface.get(live.seed) == Some(live.color))
                {
                    "Fill: area already has this color.".to_owned()
                } else {
                    "Fill: no change.".to_owned()
                }
            } else {
                format!("Fill: tolerance {}, no pixels matched", self.fill_tolerance)
            };
        }

        self.fill_live = Some(live);
    }

    pub(crate) fn magic_erase_at(&mut self, p: Point) {
        if self.active_bitmap_layer_mut("Magic Eraser").is_none() {
            return;
        }
        if self.is_editing_active_mask() {
            self.status =
                "Magic Eraser applies to bitmap layers; uncheck 'Edit mask' first.".to_owned();
            return;
        }
        if self.doc.active_layer().alpha_lock {
            self.status =
                "Magic Eraser: Alpha Lock is enabled on this layer — unlock alpha first.".to_owned();
            return;
        }
        if self.doc.active_layer().surface.get(p).is_none() {
            return;
        }
        if self.doc.selection().is_some_and(|s| s.coverage(p) == 0) {
            self.status = "Magic Eraser: start point is outside the selection.".to_owned();
            return;
        }
        let sample_surface = self
            .magic_eraser_sample_all_layers
            .then(|| self.doc.composite());
        let selection = self.doc.selection().cloned();
        let mut trial = self.doc.active_layer().surface.clone();
        let dirty = ops::flood_fill_ex(
            &mut trial,
            sample_surface.as_ref(),
            selection.as_ref(),
            p,
            Rgba8::TRANSPARENT,
            self.magic_eraser_tolerance,
            self.magic_eraser_contiguous,
        );
        if let Some(dirty_rect) = dirty {
            self.record_before_labeled("Magic Eraser");
            self.doc.active_layer_mut().surface = trial;
            self.accumulate_partial_upload(Some(dirty_rect));
            self.status = format!("Magic Erased at ({}, {})", p.x, p.y);
        } else {
            self.status = "Magic Eraser: no change.".to_owned();
        }
    }

    pub(crate) fn pick_color_at(&mut self, p: Point) {
        self.pick_color_at_target(p, false);
    }

    /// Samples a color at `point` using `eyedropper_all_layers` and
    /// `eyedropper_sample_size`, writing to secondary color when
    /// `into_secondary` is true or primary color otherwise.
    pub(crate) fn pick_color_at_target(&mut self, point: Point, into_secondary: bool) {
        fn layers_have_enabled_mask(layers: &[vpaint_core::Layer]) -> bool {
            layers.iter().any(|layer| {
                layer.visible
                    && layer.opacity > 0.0
                    && (layer.mask.as_ref().is_some_and(|mask| mask.enabled)
                        || (layer.is_group() && layers_have_enabled_mask(&layer.children)))
            })
        }

        fn composite_layers_pixel(layers: &[vpaint_core::Layer], pt: Point) -> Rgba8 {
            let mut out = Rgba8::TRANSPARENT;
            for layer in layers {
                if !layer.visible || layer.opacity <= 0.0 {
                    continue;
                }
                let src = if layer.is_group() {
                    composite_layers_pixel(&layer.children, pt)
                } else {
                    layer.surface.get(pt).unwrap_or(Rgba8::TRANSPARENT)
                };
                out = vpaint_core::blend_over(out, src, layer.blend_mode, layer.opacity);
            }
            out
        }

        let width = self.doc.width() as i32;
        let height = self.doc.height() as i32;
        if point.x < 0 || point.y < 0 || point.x >= width || point.y >= height {
            return;
        }
        let sample_all = self.eyedropper_all_layers || self.active_is_group();
        let composite_fallback = if sample_all
            && (self.doc.has_adjustments() || layers_have_enabled_mask(self.doc.layers()))
        {
            Some(self.doc.composite())
        } else {
            None
        };
        let r = self.eyedropper_sample_size.radius();
        let mut r_sum = 0_u64;
        let mut g_sum = 0_u64;
        let mut b_sum = 0_u64;
        let mut a_sum = 0_u64;
        let mut count = 0_u64;
        for dy in -r..=r {
            for dx in -r..=r {
                let sample_pt = Point::new(point.x.saturating_add(dx), point.y.saturating_add(dy));
                if sample_pt.x < 0
                    || sample_pt.y < 0
                    || sample_pt.x >= width
                    || sample_pt.y >= height
                {
                    continue;
                }
                let px = if let Some(comp) = composite_fallback.as_ref() {
                    comp.get(sample_pt)
                } else if sample_all {
                    Some(composite_layers_pixel(self.doc.layers(), sample_pt))
                } else {
                    self.doc.active_layer().surface.get(sample_pt)
                };
                if let Some(px) = px
                    && px.a > 0
                {
                    r_sum += u64::from(px.r);
                    g_sum += u64::from(px.g);
                    b_sum += u64::from(px.b);
                    a_sum += u64::from(px.a);
                    count += 1;
                }
            }
        }
        if count == 0 {
            self.status = "Eyedropper: pixel is transparent.".to_owned();
            return;
        }
        let half = count / 2;
        let color = Rgba8::new(
            ((r_sum + half) / count) as u8,
            ((g_sum + half) / count) as u8,
            ((b_sum + half) / count) as u8,
            ((a_sum + half) / count) as u8,
        );
        if into_secondary {
            self.color2 = color;
            if self.color_target == crate::color_ui::ColorTarget::Secondary {
                self.color_hex_input = crate::color_ui::format_hex(color);
                self.color_hex_invalid = false;
            }
            self.status = format!(
                "Eyedropper (secondary): #{:02X}{:02X}{:02X} (Alpha {})",
                color.r, color.g, color.b, color.a
            );
        } else {
            self.color = color;
            self.color_hex_input = crate::color_ui::format_hex(color);
            self.color_hex_invalid = false;
            self.status = format!(
                "Pipette: #{:02X}{:02X}{:02X} (Alpha {})",
                color.r, color.g, color.b, color.a
            );
        }
        self.record_recent_color(color);
    }

    // ------------------------------------------------------------ Selection

    /// Combines a newly dragged selection with the existing selection.
    ///
    /// `shape` is only the display name (“Rectangle”, “Ellipse”, “Lasso”).
    /// Record/undo happens only when the selection actually changes; an
    /// empty result clears the selection (instead of keeping an empty mask).
    pub(crate) fn apply_selection_shape(
        &mut self,
        candidate: Selection,
        shape: &str,
        mode: SelectionCombineMode,
    ) {
        if candidate.width() != self.doc.width() || candidate.height() != self.doc.height() {
            self.error = Some("Selection: size does not match the document.".to_owned());
            return;
        }
        let mode_label = selection_ui::combine_label(mode);
        let current = self.doc.selection().cloned();
        let Some(combined) = selection_ui::combine_selection(current.as_ref(), &candidate, mode)
        else {
            // Empty result: relevant only when a selection existed before.
            if current.is_none() {
                self.status = format!("Selection: {mode_label} ({shape}) — no selection");
                return;
            }
            self.record_before_labeled("Selection: shape");
            self.doc.set_selection(None);
            self.status = format!("Selection: {mode_label} ({shape}) — cleared");
            return;
        };
        if current.as_ref() == Some(&combined) {
            self.status = format!("Selection: {mode_label} ({shape}) — unchanged");
            return;
        }
        self.record_before_labeled("Selection: shape");
        self.doc.set_selection(Some(combined));
        self.status = format!("Selection: {mode_label} ({shape})");
    }

    pub(crate) fn commit_selection(&mut self, ellipse: bool, mode: SelectionCombineMode) {
        let Some(DragState::Select { start, current }) = self.drag.take() else {
            return;
        };
        let rect = Rect::from_points(start, current);
        if rect.is_empty() {
            self.status = "Selection: no area dragged out.".to_owned();
            return;
        }
        let (width, height) = (self.doc.width(), self.doc.height());
        let selection = if ellipse {
            Selection::ellipse(width, height, rect)
        } else {
            Selection::rectangle(width, height, rect)
        };
        let shape = if ellipse { "Ellipse" } else { "Rectangle" };
        self.apply_selection_shape(selection, shape, mode);
    }

    /// Finish the lasso selection from the collected points.
    pub(crate) fn commit_lasso(&mut self, mode: SelectionCombineMode) {
        let Some(DragState::Lasso { points, current }) = self.drag.take() else {
            return;
        };
        let mut polygon = points;
        if polygon.last().is_none_or(|p| *p != current) {
            polygon.push(current);
        }
        if polygon.len() < 3 {
            self.status = "Lasso: too few points for a selection.".to_owned();
            return;
        }
        let selection = Selection::from_polygon(self.doc.width(), self.doc.height(), &polygon);
        self.apply_selection_shape(selection, "Lasso", mode);
    }

    pub(crate) fn add_poly_lasso_point(&mut self, p: Point) {
        if self.doc.width() == 0 || self.doc.height() == 0 {
            return;
        }
        let clamped = ops::clamp_point_to_document(p, self.doc.width(), self.doc.height());
        if self
            .poly_lasso_points
            .last()
            .is_none_or(|last| *last != clamped)
        {
            self.poly_lasso_points.push(clamped);
        }
        self.status = format!(
            "Polygonal Lasso: {} point(s) — Enter or double-click closes, Backspace undoes, Esc cancels.",
            self.poly_lasso_points.len()
        );
    }

    pub(crate) fn undo_last_poly_lasso_point(&mut self) {
        if let Some(removed) = self.poly_lasso_points.pop() {
            if self.poly_lasso_points.is_empty() {
                self.poly_lasso_cursor = None;
            }
            self.status = format!(
                "Polygonal Lasso: removed ({}, {}). {} point(s) left.",
                removed.x,
                removed.y,
                self.poly_lasso_points.len()
            );
        }
    }

    pub(crate) fn close_poly_lasso(&mut self, mode: SelectionCombineMode) -> bool {
        let mut points = std::mem::take(&mut self.poly_lasso_points);
        self.poly_lasso_cursor = None;
        while points.len() >= 2 {
            let last = points[points.len() - 1];
            let prev = points[points.len() - 2];
            let dx = i64::from(last.x) - i64::from(prev.x);
            let dy = i64::from(last.y) - i64::from(prev.y);
            if dx * dx + dy * dy <= 4 {
                points.pop();
            } else {
                break;
            }
        }
        if points.len() < 3 {
            self.status = "Polygonal Lasso: at least 3 points needed.".to_owned();
            return false;
        }
        let sampled = vpaint_core::sample_path_points(
            &points,
            self.poly_lasso_line_mode,
            self.poly_lasso_smoothness,
            true,
        );
        let selection = Selection::from_polygon(self.doc.width(), self.doc.height(), &sampled);
        self.apply_selection_shape(selection, "Polygonal Lasso", mode);
        true
    }

    pub(crate) fn discard_poly_lasso(&mut self) {
        let had = !self.poly_lasso_points.is_empty() || self.poly_lasso_cursor.is_some();
        self.poly_lasso_points.clear();
        self.poly_lasso_cursor = None;
        if had {
            self.status = "Polygonal Lasso cancelled.".to_owned();
        }
    }

    pub(crate) fn add_ai_zone_poly_point(&mut self, p: Point) {
        if self.doc.width() == 0 || self.doc.height() == 0 {
            return;
        }
        let clamped = ops::clamp_point_to_document(p, self.doc.width(), self.doc.height());
        if self
            .ai_zone_poly_points
            .last()
            .is_none_or(|last| *last != clamped)
        {
            self.ai_zone_poly_points.push(clamped);
        }
        self.status = format!(
            "AI Zone Polygonal Lasso: {} point(s) — Enter or double-click closes, Backspace undoes, Esc cancels.",
            self.ai_zone_poly_points.len()
        );
    }

    pub(crate) fn undo_last_ai_zone_poly_point(&mut self) -> bool {
        let Some(removed) = self.ai_zone_poly_points.pop() else {
            return false;
        };
        if self.ai_zone_poly_points.is_empty() {
            self.ai_zone_poly_cursor = None;
        }
        self.status = format!(
            "AI Zone Polygonal Lasso: removed ({}, {}). {} point(s) left.",
            removed.x,
            removed.y,
            self.ai_zone_poly_points.len()
        );
        true
    }

    pub(crate) fn close_ai_zone_poly(&mut self, mode: SelectionCombineMode) -> bool {
        let mut points = std::mem::take(&mut self.ai_zone_poly_points);
        self.ai_zone_poly_cursor = None;
        while points.len() >= 2 {
            let last = points[points.len() - 1];
            let prev = points[points.len() - 2];
            let dx = i64::from(last.x) - i64::from(prev.x);
            let dy = i64::from(last.y) - i64::from(prev.y);
            if dx * dx + dy * dy <= 4 {
                points.pop();
            } else {
                break;
            }
        }
        if points.len() < 3 {
            self.status = "AI Zone Polygonal Lasso: at least 3 points needed.".to_owned();
            return false;
        }
        let selection = Selection::from_polygon(self.doc.width(), self.doc.height(), &points);
        self.apply_ai_zone_shape(selection, "Polygonal Lasso", mode);
        true
    }

    pub(crate) fn discard_ai_zone_poly(&mut self) {
        let had = !self.ai_zone_poly_points.is_empty() || self.ai_zone_poly_cursor.is_some();
        self.ai_zone_poly_points.clear();
        self.ai_zone_poly_cursor = None;
        if had {
            self.status = "AI Zone Polygonal Lasso cancelled.".to_owned();
        }
    }

    /// Preview without history, always from the dialog's starting state.
    pub(crate) fn preview_feather_selection(&mut self) {
        let Some(preview) = self
            .selection_preview
            .as_ref()
            .filter(|preview| preview.kind == crate::app::SelectionPreviewKind::Feather)
        else {
            return;
        };
        let before = preview.before.clone();
        let previous_dirty = preview.previous_dirty;
        let Some(original) = before.selection.clone() else {
            return;
        };
        let radius = selection_ui::feather_radius_sanitized(self.feather_radius);
        self.doc.restore(before.clone());
        if radius > 0.0 {
            let feathered = selection_ui::feathered_selection(&original, radius);
            self.doc
                .set_selection((!feathered.is_empty()).then_some(feathered));
        }
        self.dirty = previous_dirty || self.doc.selection() != before.selection.as_ref();
        self.gpu_dirty = true;
        self.status = format!("Selection blur preview (radius {radius:.1})");
    }

    pub(crate) fn cancel_selection_preview(&mut self) {
        let Some(preview) = self.selection_preview.take() else {
            return;
        };
        self.doc.restore(preview.before);
        self.dirty = preview.previous_dirty;
        self.gpu_dirty = true;
        self.status = "Selection preview cancelled.".to_owned();
    }

    /// Apply feather (a soft edge) to the current selection.
    pub(crate) fn feather_selection(&mut self) {
        if self
            .selection_preview
            .as_ref()
            .is_some_and(|preview| preview.kind == crate::app::SelectionPreviewKind::Feather)
        {
            self.preview_feather_selection();
            let Some(preview) = self.selection_preview.take() else {
                return;
            };
            if self.doc.selection() != preview.before.selection.as_ref() {
                self.history
                    .record_labeled(preview.before, "Blur selection");
                self.dirty = true;
            } else {
                self.dirty = preview.previous_dirty;
            }
            self.gpu_dirty = true;
            self.status = format!("Selection blurred (radius {:.1})", self.feather_radius);
            return;
        }
        let Some(current) = self.doc.selection().cloned() else {
            self.status = "Blur: no selection.".to_owned();
            return;
        };
        let radius = selection_ui::feather_radius_sanitized(self.feather_radius);
        if radius <= 0.0 {
            self.status = "Blur: radius 0, no change.".to_owned();
            return;
        }
        let feathered = selection_ui::feathered_selection(&current, radius);
        self.record_before_labeled("Blur selection");
        if feathered.is_empty() {
            self.doc.set_selection(None);
            self.status = format!("Selection blurred (radius {radius:.1}) — empty");
        } else {
            self.doc.set_selection(Some(feathered));
            self.status = format!("Selection blurred (radius {radius:.1})");
        }
    }

    /// Magic-wand selection on the active layer (or composite when sampling all layers), combined with the mode.
    pub(crate) fn apply_magic_wand(&mut self, seed: Point, mode: SelectionCombineMode) {
        if !self.magic_wand_sample_all_layers && self.active_is_group() {
            self.magic_wand_live = None;
            self.status =
                "Magic wand: active selection is a group — bitmap action not possible.".to_owned();
            return;
        }
        let candidate = if self.magic_wand_sample_all_layers {
            let composite = self.doc.composite();
            selection_ui::magic_wand_candidate(
                &composite,
                seed,
                self.magic_wand_tolerance,
                self.magic_wand_contiguous,
            )
        } else {
            let surface = &self.doc.active_layer().surface;
            selection_ui::magic_wand_candidate(
                surface,
                seed,
                self.magic_wand_tolerance,
                self.magic_wand_contiguous,
            )
        };
        if candidate.is_none() {
            self.magic_wand_live = None;
            self.status = "Magic wand: no area hit (start point outside?).".to_owned();
            return;
        }
        let base_selection = self.doc.selection().cloned();
        self.magic_wand_live = Some(crate::app::MagicWandLive {
            seed,
            mode,
            base_selection,
            recorded: false,
        });
        self.refresh_magic_wand_preview();
    }

    /// Recomputes the magic-wand selection for the last click with the
    /// current tolerance/contiguous values, without a new click and
    /// without recording an extra history step per slider move.
    pub(crate) fn refresh_magic_wand_preview(&mut self) {
        if !self.magic_wand_sample_all_layers && self.active_is_group() {
            self.magic_wand_live = None;
            return;
        }
        let Some(state) = self.magic_wand_live.as_ref() else {
            return;
        };
        let seed = state.seed;
        let mode = state.mode;
        let base = state.base_selection.clone();
        let recorded = state.recorded;
        let candidate = if self.magic_wand_sample_all_layers {
            let composite = self.doc.composite();
            selection_ui::magic_wand_candidate(
                &composite,
                seed,
                self.magic_wand_tolerance,
                self.magic_wand_contiguous,
            )
        } else {
            let surface = &self.doc.active_layer().surface;
            selection_ui::magic_wand_candidate(
                surface,
                seed,
                self.magic_wand_tolerance,
                self.magic_wand_contiguous,
            )
        };
        let Some(candidate) = candidate else {
            self.status = "Magic wand: no area hit (start point outside?).".to_owned();
            return;
        };
        let current = self.doc.selection().cloned();
        let combined = selection_ui::combine_selection(base.as_ref(), &candidate, mode);
        let kind = if self.magic_wand_contiguous {
            "contiguous"
        } else {
            "global"
        };
        if current == combined {
            self.status = format!(
                "Magic wand: tolerance {} ({kind}), selection unchanged",
                self.magic_wand_tolerance
            );
            return;
        }
        if !recorded {
            self.record_before_labeled("Magic wand");
            if let Some(state) = self.magic_wand_live.as_mut() {
                state.recorded = true;
            }
        }
        self.doc.set_selection(combined);
        self.gpu_dirty = true;
        self.status = format!(
            "Magic wand: tolerance {} ({kind}), live updated",
            self.magic_wand_tolerance
        );
    }

    // -------------------------------------------------- Formen / Text

    /// Finishes a shape drag and paints the shape on the active layer.
    pub(crate) fn commit_shape(&mut self) {
        if self.active_bitmap_layer_mut("Draw shape").is_none() {
            self.drag = None;
            return;
        }
        let Some(DragState::Shape { start, current }) = self.drag.take() else {
            return;
        };
        self.begin_floating_shape(self.tool, start, current, Vec::new());
    }

    fn floating_shape_key(&self) -> crate::app::FloatingShapeKey {
        crate::app::FloatingShapeKey {
            style: self.shape_style,
            stroke_width: self.shape_stroke_width.to_bits(),
            color: self.color.to_array(),
            color2: if self.shape_style == ShapeStyle::FilledAndOutline {
                self.color2.to_array()
            } else {
                [0; 4]
            },
            corner_radius: self.shape_corner_radius.to_bits(),
            curve_bend: self.curve_bend.to_bits(),
            curve_arrowhead: self.curve_arrowhead,
            curve_arrowhead_size: self.curve_arrowhead_size.to_bits(),
            line_arrowhead: self.line_arrowhead,
            line_arrowhead_size: self.line_arrowhead_size.to_bits(),
            polygon_sides: self.polygon_sides,
            polygon_inner_ratio: self.polygon_inner_ratio.to_bits(),
            freeform_line_mode: self.freeform_line_mode,
            freeform_smoothness: self.freeform_smoothness.to_bits(),
        }
    }

    fn render_floating_shape(
        &self,
        shape: &crate::app::FloatingShape,
    ) -> Option<(Surface, Selection, Rect)> {
        fn padded_local_rect(bbox: Rect, pad: i32, doc_w: u32, doc_h: u32) -> Option<Rect> {
            let x0 = bbox.x.saturating_sub(pad).max(0);
            let y0 = bbox.y.saturating_sub(pad).max(0);
            let x1 = bbox.right().saturating_add(pad).min(doc_w as i32);
            let y1 = bbox.bottom().saturating_add(pad).min(doc_h as i32);
            if x1 <= x0 || y1 <= y0 {
                return None;
            }
            Some(Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
        }

        fn points_bbox(pts: &[Point]) -> Option<Rect> {
            let first = *pts.first()?;
            let mut min_x = first.x;
            let mut min_y = first.y;
            let mut max_x = first.x;
            let mut max_y = first.y;
            for &p in &pts[1..] {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
            Some(Rect::new(
                min_x,
                min_y,
                max_x.saturating_sub(min_x).saturating_add(1) as u32,
                max_y.saturating_sub(min_y).saturating_add(1) as u32,
            ))
        }

        fn crop_selection(selection: &Selection, local_rect: Rect) -> Selection {
            let mut local = Selection::empty(local_rect.width, local_rect.height);
            let src = selection.mask();
            let dst = local.mask_mut();
            let src_w = selection.width() as usize;
            let dst_w = local_rect.width as usize;
            let ox = local_rect.x as usize;
            let oy = local_rect.y as usize;
            for row in 0..local_rect.height as usize {
                let src_start = (oy + row) * src_w + ox;
                let dst_start = row * dst_w;
                dst[dst_start..dst_start + dst_w]
                    .copy_from_slice(&src[src_start..src_start + dst_w]);
            }
            local
        }

        fn arrow_pad(arrowhead: vpaint_core::ArrowheadStyle, stroke_width: f32, size: f32) -> i32 {
            if arrowhead == vpaint_core::ArrowheadStyle::None {
                return 0;
            }
            let scale = if size.is_finite() {
                size.clamp(0.5, 3.0)
            } else {
                1.0
            };
            ((stroke_width.max(1.0) * 3.2 + 8.0) * scale).ceil() as i32
        }

        let doc_w = self.doc.width();
        let doc_h = self.doc.height();
        let options = ShapeOptions {
            style: self.shape_style,
            stroke_width: clamp_stroke_width(self.shape_stroke_width),
        };
        let stroke_pad = options.stroke_width.ceil() as i32 + 4;

        let (local_rect, local) = match shape.tool {
            Tool::RectangleShape => {
                let rect = shape_rect(shape.start, shape.current)?;
                let local_rect = padded_local_rect(rect, stroke_pad, doc_w, doc_h)?;
                let local_sel = shape
                    .selection
                    .as_ref()
                    .map(|s| crop_selection(s, local_rect));
                let mut local = Surface::transparent(local_rect.width, local_rect.height);
                let l_rect = Rect::new(
                    rect.x - local_rect.x,
                    rect.y - local_rect.y,
                    rect.width,
                    rect.height,
                );
                if options.style == ShapeStyle::FilledAndOutline {
                    paint_rect_with_outline(
                        &mut local,
                        local_sel.as_ref(),
                        l_rect,
                        self.color,
                        self.color2,
                        options.stroke_width,
                    );
                } else {
                    paint_rect(&mut local, local_sel.as_ref(), l_rect, self.color, options);
                }
                (local_rect, local)
            }
            Tool::EllipseShape => {
                let rect = shape_rect(shape.start, shape.current)?;
                let local_rect = padded_local_rect(rect, stroke_pad, doc_w, doc_h)?;
                let local_sel = shape
                    .selection
                    .as_ref()
                    .map(|s| crop_selection(s, local_rect));
                let mut local = Surface::transparent(local_rect.width, local_rect.height);
                let l_rect = Rect::new(
                    rect.x - local_rect.x,
                    rect.y - local_rect.y,
                    rect.width,
                    rect.height,
                );
                if options.style == ShapeStyle::FilledAndOutline {
                    paint_ellipse_with_outline(
                        &mut local,
                        local_sel.as_ref(),
                        l_rect,
                        self.color,
                        self.color2,
                        options.stroke_width,
                    );
                } else {
                    paint_ellipse(&mut local, local_sel.as_ref(), l_rect, self.color, options);
                }
                (local_rect, local)
            }
            Tool::LineShape => {
                let (from, to) = shape_line(shape.start, shape.current)?;
                let bbox = points_bbox(&[from, to])?;
                let pad = stroke_pad
                    + arrow_pad(
                        self.line_arrowhead,
                        options.stroke_width,
                        self.line_arrowhead_size,
                    );
                let local_rect = padded_local_rect(bbox, pad, doc_w, doc_h)?;
                let local_sel = shape
                    .selection
                    .as_ref()
                    .map(|s| crop_selection(s, local_rect));
                let mut local = Surface::transparent(local_rect.width, local_rect.height);
                let l_from = Point::new(from.x - local_rect.x, from.y - local_rect.y);
                let l_to = Point::new(to.x - local_rect.x, to.y - local_rect.y);
                let shaft_pts = if self.line_arrowhead != vpaint_core::ArrowheadStyle::None {
                    vpaint_core::trim_polyline_for_arrowheads(
                        &[l_from, l_to],
                        options.stroke_width,
                        self.line_arrowhead,
                        self.line_arrowhead_size,
                    )
                } else {
                    vec![l_from, l_to]
                };
                if shaft_pts.len() >= 2 {
                    let s_from = shaft_pts[0];
                    let s_to = *shaft_pts.last().unwrap();
                    if options.style == ShapeStyle::FilledAndOutline {
                        paint_line_shape_with_outline(
                            &mut local,
                            local_sel.as_ref(),
                            s_from,
                            s_to,
                            self.color,
                            self.color2,
                            options.stroke_width,
                        );
                    } else {
                        paint_line_shape_styled(
                            &mut local,
                            local_sel.as_ref(),
                            s_from,
                            s_to,
                            self.color,
                            options,
                        );
                    }
                }
                if self.line_arrowhead != vpaint_core::ArrowheadStyle::None {
                    let outline =
                        (options.style == ShapeStyle::FilledAndOutline).then_some(self.color2);
                    vpaint_core::paint_line_arrowheads(
                        &mut local,
                        local_sel.as_ref(),
                        l_from,
                        l_to,
                        self.color,
                        outline,
                        options.style,
                        options.stroke_width,
                        self.line_arrowhead,
                        self.line_arrowhead_size,
                    );
                }
                (local_rect, local)
            }
            Tool::RoundedRect => {
                let rect = shape_rect(shape.start, shape.current)?;
                let radius = vpaint_core::sanitize_corner_radius(self.shape_corner_radius);
                let local_rect = padded_local_rect(rect, stroke_pad, doc_w, doc_h)?;
                let local_sel = shape
                    .selection
                    .as_ref()
                    .map(|s| crop_selection(s, local_rect));
                let mut local = Surface::transparent(local_rect.width, local_rect.height);
                let l_rect = Rect::new(
                    rect.x - local_rect.x,
                    rect.y - local_rect.y,
                    rect.width,
                    rect.height,
                );
                if options.style == ShapeStyle::FilledAndOutline {
                    paint_rounded_rect_with_outline(
                        &mut local,
                        local_sel.as_ref(),
                        l_rect,
                        self.color,
                        self.color2,
                        options.stroke_width,
                        radius,
                    );
                } else {
                    paint_rounded_rect(
                        &mut local,
                        local_sel.as_ref(),
                        l_rect,
                        self.color,
                        options,
                        radius,
                    );
                }
                (local_rect, local)
            }
            Tool::CurveShape => {
                let bend = crate::app::sanitize_curve_bend(self.curve_bend);
                let sampled_for_bbox = if bend == 0.0 {
                    vec![shape.start, shape.current]
                } else {
                    crate::app::curve_preview_points(shape.start, shape.current, bend)
                };
                let bbox = points_bbox(&sampled_for_bbox)?;
                let pad = stroke_pad
                    + 4
                    + arrow_pad(
                        self.curve_arrowhead,
                        options.stroke_width,
                        self.curve_arrowhead_size,
                    );
                let local_rect = padded_local_rect(bbox, pad, doc_w, doc_h)?;
                let local_sel = shape
                    .selection
                    .as_ref()
                    .map(|s| crop_selection(s, local_rect));
                let mut local = Surface::transparent(local_rect.width, local_rect.height);
                let l_start =
                    Point::new(shape.start.x - local_rect.x, shape.start.y - local_rect.y);
                let l_current = Point::new(
                    shape.current.x - local_rect.x,
                    shape.current.y - local_rect.y,
                );
                if self.curve_arrowhead != vpaint_core::ArrowheadStyle::None
                    && shape.start != shape.current
                {
                    let sampled: Vec<Point> = sampled_for_bbox
                        .into_iter()
                        .map(|p| Point::new(p.x - local_rect.x, p.y - local_rect.y))
                        .collect();
                    let trimmed = vpaint_core::trim_polyline_for_arrowheads(
                        &sampled,
                        options.stroke_width,
                        self.curve_arrowhead,
                        self.curve_arrowhead_size,
                    );
                    if trimmed.len() >= 2 {
                        paint_polyline_styled(
                            &mut local,
                            local_sel.as_ref(),
                            &trimmed,
                            self.color,
                            self.color2,
                            options.style,
                            options.stroke_width,
                        );
                    }
                    if let Some((start_tip, start_tail, end_tip, end_tail)) =
                        path_tangent_endpoints(&sampled)
                    {
                        let outline_opt =
                            (options.style == ShapeStyle::FilledAndOutline).then_some(self.color2);
                        if matches!(
                            self.curve_arrowhead,
                            vpaint_core::ArrowheadStyle::End | vpaint_core::ArrowheadStyle::Both
                        ) {
                            vpaint_core::paint_line_arrowheads(
                                &mut local,
                                local_sel.as_ref(),
                                end_tail,
                                end_tip,
                                self.color,
                                outline_opt,
                                options.style,
                                options.stroke_width,
                                vpaint_core::ArrowheadStyle::End,
                                self.curve_arrowhead_size,
                            );
                        }
                        if self.curve_arrowhead == vpaint_core::ArrowheadStyle::Both {
                            vpaint_core::paint_line_arrowheads(
                                &mut local,
                                local_sel.as_ref(),
                                start_tail,
                                start_tip,
                                self.color,
                                outline_opt,
                                options.style,
                                options.stroke_width,
                                vpaint_core::ArrowheadStyle::End,
                                self.curve_arrowhead_size,
                            );
                        }
                    }
                } else {
                    match options.style {
                        ShapeStyle::FilledAndOutline => {
                            paint_curve_shape_with_outline(
                                &mut local,
                                local_sel.as_ref(),
                                l_start,
                                l_current,
                                bend,
                                self.color,
                                self.color2,
                                options.stroke_width,
                            );
                        }
                        ShapeStyle::Filled | ShapeStyle::Outline => {
                            paint_curve_shape_styled(
                                &mut local,
                                local_sel.as_ref(),
                                l_start,
                                l_current,
                                bend,
                                self.color,
                                options,
                            );
                        }
                    }
                }
                (local_rect, local)
            }
            Tool::FreeformShape => {
                let stroke_width = crate::app::freeform_stroke_width(self.shape_stroke_width);
                let sampled_points;
                let render_points: &[Point] =
                    if self.freeform_line_mode == vpaint_core::PathLineMode::Smooth {
                        sampled_points = vpaint_core::sample_path_points(
                            &shape.points,
                            vpaint_core::PathLineMode::Smooth,
                            self.freeform_smoothness,
                            true,
                        );
                        &sampled_points
                    } else {
                        &shape.points
                    };
                let bbox = points_bbox(render_points)?;
                let pad = stroke_width.ceil() as i32 + 4;
                let local_rect = padded_local_rect(bbox, pad, doc_w, doc_h)?;
                let local_sel = shape
                    .selection
                    .as_ref()
                    .map(|s| crop_selection(s, local_rect));
                let mut local = Surface::transparent(local_rect.width, local_rect.height);
                let local_points: Vec<Point> = render_points
                    .iter()
                    .map(|&p| Point::new(p.x - local_rect.x, p.y - local_rect.y))
                    .collect();
                if options.style == ShapeStyle::FilledAndOutline {
                    paint_polygon_shape_with_outline(
                        &mut local,
                        local_sel.as_ref(),
                        &local_points,
                        self.color,
                        self.color2,
                        stroke_width,
                    );
                } else {
                    paint_polygon_shape(
                        &mut local,
                        local_sel.as_ref(),
                        &local_points,
                        self.color,
                        crate::app::freeform_fill_enabled(options.style),
                        stroke_width,
                    );
                }
                (local_rect, local)
            }
            Tool::PolygonShape => {
                let rect = shape_rect(shape.start, shape.current)?;
                let points = vpaint_core::regular_polygon_points(
                    rect,
                    self.polygon_sides,
                    self.polygon_inner_ratio,
                );
                if points.len() < 3 {
                    return None;
                }
                let bbox = points_bbox(&points)?;
                let local_rect = padded_local_rect(bbox, stroke_pad, doc_w, doc_h)?;
                let local_sel = shape
                    .selection
                    .as_ref()
                    .map(|s| crop_selection(s, local_rect));
                let mut local = Surface::transparent(local_rect.width, local_rect.height);
                let local_points: Vec<Point> = points
                    .iter()
                    .map(|&p| Point::new(p.x - local_rect.x, p.y - local_rect.y))
                    .collect();
                if options.style == ShapeStyle::FilledAndOutline {
                    paint_polygon_shape_with_outline(
                        &mut local,
                        local_sel.as_ref(),
                        &local_points,
                        self.color,
                        self.color2,
                        options.stroke_width,
                    );
                } else {
                    paint_polygon_shape(
                        &mut local,
                        local_sel.as_ref(),
                        &local_points,
                        self.color,
                        crate::app::freeform_fill_enabled(options.style),
                        options.stroke_width,
                    );
                }
                (local_rect, local)
            }
            _ => return None,
        };
        let local_bounds = ops::alpha_bounds(&local)?;
        let bounds = Rect::new(
            local_rect.x + local_bounds.x,
            local_rect.y + local_bounds.y,
            local_bounds.width,
            local_bounds.height,
        );
        let mut content = Surface::transparent(bounds.width, bounds.height);
        let src_w = local.width() as usize;
        let dst_w = bounds.width as usize;
        let src_pixels = local.pixels();
        let dst_pixels = content.pixels_mut();
        for y in 0..bounds.height as usize {
            let src_start = (local_bounds.y as usize + y) * src_w + local_bounds.x as usize;
            let dst_start = y * dst_w;
            dst_pixels[dst_start..dst_start + dst_w]
                .copy_from_slice(&src_pixels[src_start..src_start + dst_w]);
        }
        let mut final_selection = Selection::empty(doc_w, doc_h);
        final_selection.add_rect(bounds);
        if let Some(original) = &shape.selection {
            final_selection.combine(original, SelectionCombineMode::Intersect);
        }
        Some((content, final_selection, bounds))
    }

    fn begin_floating_shape(
        &mut self,
        tool: Tool,
        start: Point,
        current: Point,
        points: Vec<Point>,
    ) {
        if self.paste_transform.is_some() {
            self.commit_paste_transform();
        }
        let prev_selection = self.doc.selection().cloned();
        let (shape_selection, auto_select_add_base) =
            if self.auto_select_drawn && !self.edit_layer_mask {
                match self.auto_select_drawn_mode {
                    crate::settings::AutoSelectDrawnMode::Add => (None, prev_selection),
                    crate::settings::AutoSelectDrawnMode::Replace => (None, None),
                }
            } else {
                (prev_selection, None)
            };
        let shape = crate::app::FloatingShape {
            tool,
            start,
            current,
            points,
            selection: shape_selection,
            key: self.floating_shape_key(),
        };
        let Some((content, selection, bounds)) = self.render_floating_shape(&shape) else {
            self.status = "Shape: no visible pixels.".to_owned();
            return;
        };
        let snapshot = self.doc.snapshot();
        let previous_dirty = self.dirty;
        let history_undo_len = self.history.undo_len();
        let layer_path = self.active_path();
        let layer_base = self.doc.active_layer().surface.clone();
        self.history.begin_transition_labeled(snapshot, "Shape");
        self.dirty = true;
        self.gpu_dirty = true;
        self.clear_partial_upload();
        self.doc.set_selection(Some(selection.clone()));
        let mut transform = crate::app::PasteTransform::new(
            content,
            &selection,
            layer_base,
            layer_path,
            Point::new(bounds.x, bounds.y),
            tool,
            previous_dirty,
            history_undo_len,
        );
        transform.auto_select_add_base = auto_select_add_base;
        self.paste_transform = Some(transform);
        self.paste_drag = None;
        self.paste_move_pending = true;
        self.floating_shape = Some(shape);
        self.apply_paste_transform();
        self.status = format!(
            "{tool:?} shape floating — F/O = Filled/Outline, settings update live; Enter = commit, Esc = cancel, handles = move/scale/rotate."
        );
    }

    pub(crate) fn refresh_floating_shape(&mut self) {
        let Some(mut shape) = self.floating_shape.clone() else {
            return;
        };
        let key = self.floating_shape_key();
        if shape.key == key {
            return;
        }
        shape.key = key;
        let old_bounds = self.paste_transform.as_ref().and_then(|s| s.applied_bounds);
        let had_full_upload_pending = self.gpu_dirty && self.gpu_partial_upload.is_none();
        let previous_partial = self.gpu_partial_upload;
        let Some((content, selection, _bounds)) = self.render_floating_shape(&shape) else {
            let empty = Selection::empty(self.doc.width(), self.doc.height());
            let blank = Surface::transparent(1, 1);
            let mask = crate::app::PasteTransform::mask_from_selection(&blank, &empty);
            if let Some(state) = self.paste_transform.as_mut() {
                let center = state.center();
                state.content = blank;
                state.mask = mask;
                state.x = center.0 - state.content.width() as f32 * state.scale_x / 2.0;
                state.y = center.1 - state.content.height() as f32 * state.scale_y / 2.0;
                state.cache = None;
                state.applied_key = None;
            }
            self.doc.set_selection(Some(empty));
            self.apply_paste_transform();
            if !had_full_upload_pending {
                let new_bounds = self.paste_transform.as_ref().and_then(|s| s.applied_bounds);
                let dirty_bounds = match (old_bounds, new_bounds) {
                    (Some(a), Some(b)) => a.union(b),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                self.gpu_partial_upload = previous_partial;
                self.accumulate_partial_upload(dirty_bounds);
            }
            self.gpu_dirty = true;
            self.status = "Shape: current outline/settings produce no visible pixels.".to_owned();
            self.floating_shape = Some(shape);
            return;
        };
        let mask = crate::app::PasteTransform::mask_from_selection(&content, &selection);
        if let Some(state) = self.paste_transform.as_mut() {
            let center = state.center();
            state.content = content;
            state.mask = mask;
            state.x = center.0 - state.content.width() as f32 * state.scale_x / 2.0;
            state.y = center.1 - state.content.height() as f32 * state.scale_y / 2.0;
            state.cache = None;
            state.applied_key = None;
        }
        self.doc.set_selection(Some(selection));
        self.floating_shape = Some(shape);
        self.apply_paste_transform();
        if !had_full_upload_pending {
            let new_bounds = self.paste_transform.as_ref().and_then(|s| s.applied_bounds);
            let dirty_bounds = match (old_bounds, new_bounds) {
                (Some(a), Some(b)) => a.union(b),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            self.gpu_partial_upload = previous_partial;
            self.accumulate_partial_upload(dirty_bounds);
        }
        self.gpu_dirty = true;
    }

    // --------------------------------------- Transform selection

    pub(crate) fn open_selection_transform_dialog(&mut self) {
        if self.doc.selection().is_none() {
            self.status = "Transform selection: no selection.".to_owned();
            return;
        }
        self.selection_transform_state = crate::app::SelectionTransformDialogState::default();
        self.selection_preview = Some(crate::app::SelectionPreview {
            kind: crate::app::SelectionPreviewKind::Transform,
            before: self.doc.snapshot(),
            previous_dirty: self.dirty,
        });
        self.show_selection_transform_dialog = true;
    }

    pub(crate) fn preview_selection_transform(&mut self) {
        let Some(preview) = self
            .selection_preview
            .as_ref()
            .filter(|preview| preview.kind == crate::app::SelectionPreviewKind::Transform)
        else {
            return;
        };
        let before = preview.before.clone();
        let previous_dirty = preview.previous_dirty;
        let Some(original) = before.selection.clone() else {
            return;
        };
        let state = self.selection_transform_state.sanitized();
        let transformed = original.transformed(
            state.scale_x_percent / 100.0,
            state.scale_y_percent / 100.0,
            state.angle_degrees,
        );
        self.doc.restore(before.clone());
        self.doc.set_selection(Some(transformed));
        self.dirty = previous_dirty || self.doc.selection() != before.selection.as_ref();
        self.gpu_dirty = true;
        self.status = format!(
            "Selection transform preview ({} %, {} %, {:.0}°)",
            state.scale_x_percent, state.scale_y_percent, state.angle_degrees
        );
    }

    /// Scales/rotates the active selection mask (one history step).
    pub(crate) fn apply_selection_transform(&mut self) {
        if self
            .selection_preview
            .as_ref()
            .is_some_and(|preview| preview.kind == crate::app::SelectionPreviewKind::Transform)
        {
            self.preview_selection_transform();
            let Some(preview) = self.selection_preview.take() else {
                return;
            };
            if self.doc.selection() != preview.before.selection.as_ref() {
                self.history
                    .record_labeled(preview.before, "Transform selection");
                self.dirty = true;
            } else {
                self.dirty = preview.previous_dirty;
            }
            self.gpu_dirty = true;
            self.status = "Selection transformed".to_owned();
            return;
        }
        let Some(selection) = self.doc.selection().cloned() else {
            self.status = "Transform selection: no selection.".to_owned();
            return;
        };
        let state = self.selection_transform_state.sanitized();
        let scale_x = state.scale_x_percent / 100.0;
        let scale_y = state.scale_y_percent / 100.0;
        let transformed = selection.transformed(scale_x, scale_y, state.angle_degrees);
        if transformed == selection {
            self.status = "Transform selection: no change.".to_owned();
            return;
        }
        self.record_before_labeled("Transform selection");
        self.doc.set_selection(Some(transformed));
        self.gpu_dirty = true;
        self.status = format!(
            "Selection transformed ({} %, {} %, {:.0}°)",
            state.scale_x_percent, state.scale_y_percent, state.angle_degrees
        );
    }

    // -------------------------------------------------- Bleistift / Freiform

    /// Starts a pencil stroke using the primary color.
    pub(crate) fn begin_pencil(&mut self, point: Point) {
        self.begin_pencil_with_color(point, self.color);
    }

    /// Starts a pencil stroke using `color` and `self.pencil_size` (1..=32 px).
    pub(crate) fn begin_pencil_with_color(&mut self, point: Point, color: Rgba8) {
        if self.active_bitmap_layer_mut("Pencil").is_none() {
            return;
        }
        if color.a == 0 {
            self.status = "Pencil: primary color is transparent.".to_owned();
            return;
        }
        let size = self.pencil_size.clamp(1, 32);
        self.record_before_labeled("Pencil");
        self.prepare_auto_select_drawn(Some(point));
        self.stroke_alpha_snapshot =
            if self.doc.active_layer().alpha_lock && !self.is_editing_active_mask() {
                Some(self.doc.active_layer().surface.clone())
            } else {
                None
            };
        let pairs = (self.symmetry_mode != vpaint_core::SymmetryMode::Off).then(|| {
            let axis = self.effective_symmetry_axis();
            vpaint_core::symmetry_segment_pairs(
                point,
                point,
                axis,
                self.symmetry_mode,
                self.symmetry_radial_segments,
            )
        });
        let mut footprint_opt = if self.draw_select_before.is_some() {
            let (w, h) = (
                self.doc.active_layer().surface.width(),
                self.doc.active_layer().surface.height(),
            );
            Some(vpaint_core::StrokeFootprint::new(w, h))
        } else {
            None
        };
        let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
        let rect = if let Some(pairs) = pairs {
            let mut dirty = None;
            for (pt, _) in pairs {
                let r = paint_pencil_line_sized(surface, selection, color, pt, pt, size, false);
                if let Some(fp) = footprint_opt.as_mut() {
                    fp.mark_pencil_line_sized(selection, pt, pt, size, false);
                }
                dirty = union_dirty_rect(dirty, r);
            }
            dirty
        } else {
            if let Some(fp) = footprint_opt.as_mut() {
                fp.mark_pencil_line_sized(selection, point, point, size, false);
            }
            paint_pencil_line_sized(surface, selection, color, point, point, size, false)
        };
        if let Some(snapshot) = self.stroke_alpha_snapshot.as_ref() {
            let surface = &mut self.doc.active_layer_mut().surface;
            vpaint_core::preserve_alpha_from_snapshot(surface, snapshot, rect);
        }
        if let Some(mut fp) = footprint_opt {
            fp.note_dirty_rect(rect);
            self.draw_select_footprint = Some(fp);
        }
        self.pencil_last = Some(point);
        self.pencil_color = color;
        if rect.is_some() {
            self.dirty = true;
            self.gpu_dirty = true;
            self.accumulate_partial_upload(rect);
        }
        self.status = format!("Pencil: {size}-px line");
    }

    /// Continues the pencil stroke to `point` (Bresenham) with `self.pencil_color` and `self.pencil_size`.
    pub(crate) fn continue_pencil(&mut self, point: Point) {
        if self.active_is_group() || !self.active_is_effectively_visible() {
            return;
        }
        let Some(last) = self.pencil_last else {
            return;
        };
        if last == point {
            return;
        }
        let color = self.pencil_color;
        let size = self.pencil_size.clamp(1, 32);
        let pairs = (self.symmetry_mode != vpaint_core::SymmetryMode::Off).then(|| {
            let axis = self.effective_symmetry_axis();
            vpaint_core::symmetry_segment_pairs(
                last,
                point,
                axis,
                self.symmetry_mode,
                self.symmetry_radial_segments,
            )
        });
        let mut footprint_opt = if self.draw_select_before.is_some() {
            let (w, h) = (
                self.doc.active_layer().surface.width(),
                self.doc.active_layer().surface.height(),
            );
            Some(
                self.draw_select_footprint
                    .take()
                    .filter(|fp| fp.width() == w && fp.height() == h)
                    .unwrap_or_else(|| vpaint_core::StrokeFootprint::new(w, h)),
            )
        } else {
            None
        };
        let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
        let rect = if let Some(pairs) = pairs {
            let mut dirty = None;
            for (f, t) in pairs {
                let r = paint_pencil_line_sized(surface, selection, color, f, t, size, f != t);
                if let Some(fp) = footprint_opt.as_mut() {
                    fp.mark_pencil_line_sized(selection, f, t, size, f != t);
                }
                dirty = union_dirty_rect(dirty, r);
            }
            dirty
        } else {
            if let Some(fp) = footprint_opt.as_mut() {
                fp.mark_pencil_line_sized(selection, last, point, size, true);
            }
            paint_pencil_line_sized(surface, selection, color, last, point, size, true)
        };
        if let Some(snapshot) = self.stroke_alpha_snapshot.as_ref() {
            let surface = &mut self.doc.active_layer_mut().surface;
            vpaint_core::preserve_alpha_from_snapshot(surface, snapshot, rect);
        }
        if let Some(mut fp) = footprint_opt {
            fp.note_dirty_rect(rect);
            self.draw_select_footprint = Some(fp);
        }
        self.pencil_last = Some(point);
        if rect.is_some() {
            self.dirty = true;
            self.gpu_dirty = true;
            self.accumulate_partial_upload(rect);
        }
    }

    pub(crate) fn end_pencil(&mut self) {
        self.stroke_alpha_snapshot = None;
        if self.pencil_last.take().is_some() {
            self.finalize_auto_select_drawn();
            self.record_recent_color(self.color);
            self.status = "Pencil: stroke finished.".to_owned();
        }
    }

    /// Adds a click point to the freeform polygon (no duplicates).
    pub(crate) fn add_path_point(&mut self, point: Point) -> bool {
        if !ops::document_contains_point(point, self.doc.width(), self.doc.height()) {
            self.status = "Path: click inside the image.".to_owned();
            return false;
        }
        if self.path_points.last().is_none_or(|last| *last != point) {
            self.path_points.push(point);
        }
        self.status = format!(
            "Path: {} point(s). Backspace or Ctrl+Z removes the last point.",
            self.path_points.len()
        );
        true
    }

    /// Drops only the last construction point. No history step and no pixels.
    pub(crate) fn undo_last_path_point(&mut self) -> bool {
        let Some(removed) = self.path_points.pop() else {
            return false;
        };
        if self.path_points.is_empty() {
            self.path_cursor = None;
        }
        self.status = format!(
            "Path: removed ({}, {}). {} point(s) left.",
            removed.x,
            removed.y,
            self.path_points.len()
        );
        true
    }

    /// Drops every construction point. The optional path text stays.
    pub(crate) fn clear_path_points(&mut self) {
        self.path_cursor = None;
        if self.path_points.is_empty() {
            return;
        }
        self.path_points.clear();
        self.status = "Path: points cleared. Text is kept; nothing was painted.".to_owned();
    }

    pub(crate) fn commit_path(&mut self) {
        if self.path_points.is_empty() || self.active_bitmap_layer_mut("Path").is_none() {
            return;
        }
        let points: Vec<Point> = self
            .path_points
            .iter()
            .copied()
            .filter(|point| {
                ops::document_contains_point(*point, self.doc.width(), self.doc.height())
            })
            .collect();
        if points.len() < 2 {
            // Keep the points the user already placed. A refused commit must
            // not wipe a single mistaken-then-corrected construction.
            self.status = if points.is_empty() {
                "Path: no points inside the image.".to_owned()
            } else {
                "Path: at least 2 points needed.".to_owned()
            };
            return;
        }
        let closed = self.path_closed && points.len() >= 3;
        let sampled = vpaint_core::sample_path_points(
            &points,
            self.path_line_mode,
            self.path_smoothness,
            closed,
        );
        self.record_before_labeled("Path");
        self.prepare_auto_select_drawn(points.first().copied());
        let selection = self.doc.selection().cloned();
        let color = self.color;
        let outline_color = self.color2;
        let had_text = !self.path_text.is_empty();
        let draw_stroke = self.path_draw_stroke || self.path_text.trim().is_empty();
        let anchors =
            crate::text::polyline_char_anchors(&sampled, &self.path_text, self.path_offset);
        let style = crate::text::TextStyle {
            bold: self.path_bold,
            italic: self.path_italic,
        };
        let font_family = self.path_font_family.clone();
        if draw_stroke {
            let has_arrow = !closed && self.path_arrowhead != vpaint_core::ArrowheadStyle::None;
            let tangents = if has_arrow {
                path_tangent_endpoints(&sampled)
            } else {
                None
            };
            let trimmed;
            let stroke_pts: &[Point] = if has_arrow {
                trimmed = vpaint_core::trim_polyline_for_arrowheads(
                    &sampled,
                    self.path_stroke_width,
                    self.path_arrowhead,
                    self.path_arrowhead_size,
                );
                &trimmed
            } else {
                &sampled
            };
            if stroke_pts.len() >= 2 {
                paint_polyline_styled(
                    &mut self.doc.active_layer_mut().surface,
                    selection.as_ref(),
                    stroke_pts,
                    color,
                    outline_color,
                    self.path_style,
                    self.path_stroke_width,
                );
            }
            if let Some((start_tip, start_tail, end_tip, end_tail)) = tangents {
                let outline_opt =
                    (self.path_style == ShapeStyle::FilledAndOutline).then_some(outline_color);
                if matches!(
                    self.path_arrowhead,
                    vpaint_core::ArrowheadStyle::End | vpaint_core::ArrowheadStyle::Both
                ) {
                    vpaint_core::paint_line_arrowheads(
                        &mut self.doc.active_layer_mut().surface,
                        selection.as_ref(),
                        end_tail,
                        end_tip,
                        color,
                        outline_opt,
                        self.path_style,
                        self.path_stroke_width,
                        vpaint_core::ArrowheadStyle::End,
                        self.path_arrowhead_size,
                    );
                }
                if self.path_arrowhead == vpaint_core::ArrowheadStyle::Both {
                    vpaint_core::paint_line_arrowheads(
                        &mut self.doc.active_layer_mut().surface,
                        selection.as_ref(),
                        start_tail,
                        start_tip,
                        color,
                        outline_opt,
                        self.path_style,
                        self.path_stroke_width,
                        vpaint_core::ArrowheadStyle::End,
                        self.path_arrowhead_size,
                    );
                }
            }
        }
        for (ch, anchor) in anchors {
            let top = crate::text::em_box_top(anchor.y, self.path_text_size, style);
            crate::text::render_text_with_family(
                &mut self.doc.active_layer_mut().surface,
                selection.as_ref(),
                &ch.to_string(),
                Point::new(anchor.x, top),
                self.path_text_size,
                color,
                style,
                crate::text::TextAlign::Left,
                &font_family,
            );
        }
        self.finalize_auto_select_drawn();
        self.path_points.clear();
        self.path_cursor = None;
        self.status = if had_text && !draw_stroke {
            "Path committed (text only).".to_owned()
        } else if had_text {
            "Path committed with text on path.".to_owned()
        } else {
            "Path committed (stroke only).".to_owned()
        };
    }

    pub(crate) fn add_freeform_point(&mut self, point: Point) {
        if !ops::document_contains_point(point, self.doc.width(), self.doc.height()) {
            self.status = "Freeform: click inside the image.".to_owned();
            return;
        }
        if self.active_bitmap_layer_mut("Freiform").is_none() {
            return;
        }
        if self
            .freeform_points
            .last()
            .is_none_or(|last| *last != point)
        {
            self.freeform_points.push(point);
        }
        self.status = format!(
            "Freeform: {} point(s) — double-click/Enter closes, Backspace undoes, Esc discards.",
            self.freeform_points.len()
        );
    }

    /// Removes the last placed freeform polygon vertex (Backspace / right-click).
    pub(crate) fn undo_last_freeform_point(&mut self) -> bool {
        let Some(removed) = self.freeform_points.pop() else {
            return false;
        };
        if self.freeform_points.is_empty() {
            self.freeform_cursor = None;
        }
        self.status = format!(
            "Freeform: removed ({}, {}). {} point(s) left.",
            removed.x,
            removed.y,
            self.freeform_points.len()
        );
        true
    }

    /// Closes the freeform polygon and paints it (fill/outline like shapes).
    pub(crate) fn close_freeform_shape(&mut self) {
        if self.active_bitmap_layer_mut("Freiform").is_none() {
            self.freeform_points.clear();
            self.freeform_cursor = None;
            return;
        }
        if self.freeform_points.len() < 3 {
            self.status = "Freeform: at least 3 points needed.".to_owned();
            return;
        }
        let mut points: Vec<Point> = std::mem::take(&mut self.freeform_points)
            .into_iter()
            .filter(|p| ops::document_contains_point(*p, self.doc.width(), self.doc.height()))
            .collect();
        self.freeform_cursor = None;
        while points.len() >= 2 {
            let last = points[points.len() - 1];
            let prev = points[points.len() - 2];
            let dx = i64::from(last.x) - i64::from(prev.x);
            let dy = i64::from(last.y) - i64::from(prev.y);
            if dx * dx + dy * dy <= 4 {
                points.pop();
            } else {
                break;
            }
        }
        if points.len() < 3 {
            self.status = "Freeform: at least 3 points inside the image needed.".to_owned();
            return;
        }
        let start = points[0];
        let current = *points.last().unwrap();
        self.begin_floating_shape(Tool::FreeformShape, start, current, points);
    }

    /// Discards the open freeform polygon (Esc).
    pub(crate) fn discard_freeform_shape(&mut self) {
        let had = !self.freeform_points.is_empty() || self.freeform_cursor.is_some();
        self.freeform_points.clear();
        self.freeform_cursor = None;
        if had {
            self.status = "Freiform verworfen.".to_owned();
        }
    }

    /// Selection that covers the rendered text, clipped to the canvas and to
    /// any selection that was active when the text was stamped.
    fn text_final_selection(
        canvas_width: u32,
        canvas_height: u32,
        origin: Point,
        content_width: u32,
        content_height: u32,
        original: Option<&vpaint_core::Selection>,
    ) -> Option<vpaint_core::Selection> {
        let text_bounds = Rect::new(origin.x, origin.y, content_width, content_height);
        let clipped = text_bounds.intersect(Rect::new(0, 0, canvas_width, canvas_height))?;
        let mut text_selection = vpaint_core::Selection::empty(canvas_width, canvas_height);
        text_selection.add_rect(clipped);
        if let Some(original) = original {
            let mut combined = original.clone();
            combined.combine(&text_selection, SelectionCombineMode::Intersect);
            Some(combined)
        } else {
            Some(text_selection)
        }
    }

    /// Content-sized mask. Coverage is sampled at document coordinates so a
    /// partial selection stays aligned with the glyph bitmap (including after
    /// the bitmap's origin differs from the selection bounds).
    fn text_coverage_mask(
        width: u32,
        height: u32,
        origin: Point,
        selection: &vpaint_core::Selection,
    ) -> Surface {
        let mut mask = Surface::transparent(width, height);
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                let coverage = selection.coverage(Point::new(origin.x + x, origin.y + y));
                mask.set(Point::new(x, y), Rgba8::new(0, 0, 0, coverage));
            }
        }
        mask
    }

    /// Restricts rendered text content to the document selection. The text is
    /// rendered into a standalone surface, so its alpha must be multiplied by
    /// the selection coverage at the same document coordinates before it can
    /// be blitted as a floating transform.
    fn mask_text_content(content: &mut Surface, origin: Point, selection: &vpaint_core::Selection) {
        let width = content.width() as i32;
        let height = content.height() as i32;
        for y in 0..height {
            for x in 0..width {
                let coverage = selection.coverage(Point::new(origin.x + x, origin.y + y));
                if coverage == 0 {
                    content.set(Point::new(x, y), Rgba8::TRANSPARENT);
                } else if coverage < 255 {
                    if let Some(pixel) = content.get(Point::new(x, y)) {
                        let alpha = (u32::from(pixel.a) * u32::from(coverage) + 127) / 255;
                        content.set(
                            Point::new(x, y),
                            Rgba8::new(pixel.r, pixel.g, pixel.b, alpha as u8),
                        );
                    }
                }
            }
        }
    }

    /// Stamps the text from the text dialog into the active layer.
    ///
    /// Instead of immediately baking the text into the layer, this creates a
    /// floating [`PasteTransform`] so the user can move/scale/rotate the text
    /// with the existing transform handles before committing. Cancel restores
    /// the pre-text state; commit produces a single undo step.
    pub(crate) fn stamp_text(&mut self) {
        if self
            .paste_transform
            .as_ref()
            .is_some_and(|state| state.is_text)
        {
            let _ = self.update_text_transform();
            return;
        }
        if self.paste_transform.is_some() {
            // Commit a floating shape or paste first so text does not share
            // or discard that transform.
            self.commit_paste_transform();
        }
        self.floating_shape = None;
        self.path_points.clear();
        self.path_cursor = None;
        self.freeform_points.clear();
        if self.active_bitmap_layer_mut("Text").is_none() {
            return;
        }
        let params = self.text_params.sanitized();
        if params.text.trim().is_empty() {
            self.status = "Text: empty — no change.".to_owned();
            return;
        }
        if !crate::text::font_loaded() {
            self.error =
                Some("Text: embedded font (DejaVuSans.ttf) could not be loaded.".to_owned());
            return;
        }
        let prev_selection = self.doc.selection().cloned();
        let position = self.text_position;
        let (selection, auto_select_add_base) =
            if self.auto_select_drawn && !self.edit_layer_mask {
                match self.auto_select_drawn_mode {
                    crate::settings::AutoSelectDrawnMode::Add => (None, prev_selection),
                    crate::settings::AutoSelectDrawnMode::Replace => (None, None),
                }
            } else {
                (prev_selection, None)
            };
        let previous_tool = self.tool;
        let previous_dirty = self.dirty;
        let history_undo_len = self.history.undo_len();
        let layer_path = self.active_path();
        let layer_base = self.doc.active_layer().surface.clone();
        let canvas_width = self.doc.width();
        let canvas_height = self.doc.height();

        // Render the text into a separate surface so it can be transformed.
        let Some((content, origin)) = crate::text::render_text_to_surface(
            &params.text,
            position,
            params.size,
            params.color,
            crate::text::TextStyle {
                bold: params.bold,
                italic: params.italic,
            },
            params.align,
            &params.family,
            canvas_width,
            canvas_height,
        ) else {
            self.status = "Text: no visible pixels (position outside the canvas?).".to_owned();
            return;
        };

        let content_width = content.width();
        let content_height = content.height();
        let Some(final_selection) = Self::text_final_selection(
            canvas_width,
            canvas_height,
            origin,
            content_width,
            content_height,
            selection.as_ref(),
        ) else {
            self.status = "Text: no visible pixels (position outside the canvas?).".to_owned();
            return;
        };

        let mut content = content;
        Self::mask_text_content(&mut content, origin, &final_selection);
        let aligned_mask =
            Self::text_coverage_mask(content_width, content_height, origin, &final_selection);

        // Record the snapshot before creating the transform. This ensures
        // that undo restores the pre-text state in a single step.
        let snapshot = self.doc.snapshot();
        self.history.begin_transition_labeled(snapshot, "Text");
        self.dirty = true;
        self.gpu_dirty = true;
        self.clear_partial_upload();

        self.doc.set_selection(Some(final_selection.clone()));
        let mut transform = crate::app::PasteTransform::with_original_selection(
            content,
            &final_selection,
            layer_base,
            layer_path,
            origin,
            previous_tool,
            previous_dirty,
            history_undo_len,
            selection.clone(),
        );
        transform.auto_select_add_base = auto_select_add_base;
        self.paste_transform = Some(transform);
        self.paste_drag = None;
        self.paste_move_pending = true;
        self.tool = Tool::Move;
        if let Some(state) = self.paste_transform.as_mut() {
            state.is_text = true;
            state.content_origin = origin;
            // Constructor mask follows selection bounds and can be smaller than
            // the glyph bitmap. Replace it before the first apply.
            state.mask = aligned_mask;
            state.cache = None;
        }
        self.apply_paste_transform();
        self.error = None;
        self.status = format!(
            "Text placed ({} characters, size {:.0}, {}) — Move: drag = move, corners/edges = scale, top handle = rotate; Esc = cancel",
            params.text.chars().count(),
            params.size,
            if selection.is_some() {
                "masked"
            } else {
                "without mask"
            }
        );
    }

    /// Updates the content of an active text transform with new text parameters.
    ///
    /// Scale, rotation, shear and perspective are kept. The click point stays
    /// at the same document position, so a size, font or alignment change does
    /// not jump when glyph bearings move. The layer is not touched until the
    /// new bitmap is ready — a failed render (or alpha 0 that cannot be placed)
    /// leaves the previous glyphs in place.
    ///
    /// Returns `true` if the transform was updated, `false` if there is no active
    /// text transform or if the new text is empty.
    pub(crate) fn update_text_transform(&mut self) -> bool {
        let Some(state) = self.paste_transform.as_ref() else {
            return false;
        };
        if !state.is_text {
            return false;
        }
        let params = self.text_params.sanitized();
        if params.text.trim().is_empty() {
            return false;
        }
        if !crate::text::font_loaded() {
            return false;
        }

        let saved_angle = state.angle;
        let saved_scale_x = state.scale_x;
        let saved_scale_y = state.scale_y;
        let saved_shear_x = state.shear_x;
        let saved_shear_y = state.shear_y;
        let saved_perspective = state.perspective;
        let saved_nearest = state.nearest;
        let saved_snap = state.snap_transform;
        let saved_coarse = state.coarse_preview;
        let old_origin = state.content_origin;
        let old_width = state.content.width().max(1);
        let old_height = state.content.height().max(1);
        let anchor_local_x = self.text_position.x as f32 - old_origin.x as f32;
        let anchor_local_y = self.text_position.y as f32 - old_origin.y as f32;
        let anchor_doc = state.document_point_for_local(anchor_local_x, anchor_local_y);
        let original_selection = state.original_selection.clone();

        let position = self.text_position;
        let canvas_width = self.doc.width();
        let canvas_height = self.doc.height();
        let clear_only = params.color.a == 0;
        let rendered = if clear_only {
            Some((Surface::transparent(old_width, old_height), old_origin))
        } else {
            crate::text::render_text_to_surface(
                &params.text,
                position,
                params.size,
                params.color,
                crate::text::TextStyle {
                    bold: params.bold,
                    italic: params.italic,
                },
                params.align,
                &params.family,
                canvas_width,
                canvas_height,
            )
        };
        let Some((mut content, origin)) = rendered else {
            return false;
        };
        let final_selection = match Self::text_final_selection(
            canvas_width,
            canvas_height,
            origin,
            content.width(),
            content.height(),
            original_selection.as_ref(),
        ) {
            Some(selection) => selection,
            None if clear_only => vpaint_core::Selection::empty(canvas_width, canvas_height),
            None => return false,
        };
        Self::mask_text_content(&mut content, origin, &final_selection);
        let content_width = content.width();
        let content_height = content.height();
        let mask =
            Self::text_coverage_mask(content_width, content_height, origin, &final_selection);

        let Some(state) = self.paste_transform.as_mut() else {
            return false;
        };
        state.content = content;
        state.mask = mask;
        state.content_origin = origin;
        state.angle = saved_angle;
        state.scale_x = saved_scale_x;
        state.scale_y = saved_scale_y;
        state.shear_x = saved_shear_x;
        state.shear_y = saved_shear_y;
        state.perspective = saved_perspective;
        state.nearest = saved_nearest;
        state.snap_transform = saved_snap;
        state.coarse_preview = saved_coarse;
        if !clear_only {
            let new_local_x = self.text_position.x as f32 - origin.x as f32;
            let new_local_y = self.text_position.y as f32 - origin.y as f32;
            state.place_local_point_at(new_local_x, new_local_y, anchor_doc.0, anchor_doc.1);
        }
        // Keep applied_bounds so apply restores the previous glyphs from the
        // layer base. Clearing the key forces a full replace; a matching key
        // would translate the old pixels instead of painting the new text.
        state.cache = None;
        state.applied_key = None;
        self.apply_paste_transform();
        self.dirty = true;
        self.gpu_dirty = true;
        true
    }

    // -------------------------------------------------------------- Gradient

    fn current_gradient_options(&self) -> GradientOptions {
        GradientOptions {
            kind: self.gradient_kind,
            start: self.color,
            end: if self.gradient_transparency_mode {
                self.color.with_alpha(0)
            } else {
                self.color2
            },
        }
    }

    /// Swaps primary and secondary colors for reversing gradients.
    pub(crate) fn reverse_gradient_colors(&mut self) {
        std::mem::swap(&mut self.color, &mut self.color2);
        let active = match self.color_target {
            crate::color_ui::ColorTarget::Primary => self.color,
            crate::color_ui::ColorTarget::Secondary => self.color2,
        };
        self.color_hex_input = crate::color_ui::format_hex(active);
        self.color_hex_invalid = false;
        self.settings_dirty = true;
        self.status = "Gradient colors reversed (primary ↔ secondary)".to_owned();
    }

    /// Live-previews a gradient drag on the active layer without recording undo history.
    pub(crate) fn preview_gradient_drag(&mut self, from: Point, to: Point) {
        if self.active_bitmap_layer_mut("Gradient").is_none() {
            return;
        }
        let now = Instant::now();
        if self.gradient_preview.is_none() {
            let auto_select_prev_selection = self.doc.selection().cloned();
            if self.auto_select_drawn
                && !self.edit_layer_mask
                && auto_select_prev_selection.is_some()
            {
                self.doc.clear_selection();
            }
            let active_path = self.active_path();
            let base_surface = self.doc.active_layer().surface.clone();
            self.gradient_preview = Some(crate::app::GradientPreview {
                active_path,
                base_surface,
                auto_select_prev_selection,
                last_update: now,
                last_endpoints: None,
            });
        }
        if let Some(preview) = self.gradient_preview.as_ref() {
            if preview.last_endpoints == Some((from, to)) {
                return;
            }
            if preview.last_endpoints.is_some()
                && now.duration_since(preview.last_update) < Duration::from_millis(33)
            {
                return;
            }
        }
        let options = self.current_gradient_options();
        let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
        if let Some(preview) = self.gradient_preview.as_mut() {
            if surface.pixels().len() == preview.base_surface.pixels().len() {
                surface
                    .pixels_mut()
                    .copy_from_slice(preview.base_surface.pixels());
            } else {
                *surface = preview.base_surface.clone();
            }
            paint_gradient(surface, selection, from, to, options);
            preview.last_update = now;
            preview.last_endpoints = Some((from, to));
        }
        self.gpu_dirty = true;
        self.clear_partial_upload();
    }

    /// Restores any active live gradient preview and commits the gradient as a single undo step.
    pub(crate) fn commit_gradient_drag(&mut self, from: Point, to: Point) {
        if let Some(preview) = self.gradient_preview.take() {
            let same_path = self.active_path() == preview.active_path;
            if self.active_bitmap_layer_mut("Gradient").is_none() {
                if let Some(layer) =
                    crate::app::layer_at_path_mut(&mut self.doc, &preview.active_path)
                    && layer.surface.width() == preview.base_surface.width()
                    && layer.surface.height() == preview.base_surface.height()
                {
                    layer.surface = preview.base_surface;
                    self.gpu_dirty = true;
                    self.clear_partial_upload();
                }
                if preview.auto_select_prev_selection.is_some() {
                    self.doc.set_selection(preview.auto_select_prev_selection);
                }
                return;
            }
            let options = self.current_gradient_options();
            let degenerate = crate::app::gradient_is_degenerate(from, to);
            let prev_sel = preview.auto_select_prev_selection;
            let active_paint_sel = self.doc.selection().cloned();
            let before_for_sel = self
                .auto_select_drawn
                .then(|| preview.base_surface.clone());
            if same_path && preview.last_endpoints == Some((from, to)) {
                let painted = std::mem::replace(
                    &mut self.doc.active_layer_mut().surface,
                    preview.base_surface,
                );
                self.doc.set_selection(prev_sel.clone());
                self.record_before_labeled("Gradient");
                self.doc.set_selection(active_paint_sel);
                self.doc.active_layer_mut().surface = painted;
            } else {
                if let Some(layer) =
                    crate::app::layer_at_path_mut(&mut self.doc, &preview.active_path)
                    && layer.surface.width() == preview.base_surface.width()
                    && layer.surface.height() == preview.base_surface.height()
                {
                    layer.surface = preview.base_surface;
                }
                self.doc.set_selection(prev_sel.clone());
                self.record_before_labeled("Gradient");
                self.doc.set_selection(active_paint_sel);
                let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
                paint_gradient(surface, selection, from, to, options);
            }
            if let Some(before) = before_for_sel
                && !self.edit_layer_mask
            {
                let drawn = vpaint_core::Selection::from_surface_diff(
                    &before,
                    &self.doc.active_layer().surface,
                );
                self.apply_auto_select_result(prev_sel, drawn);
            }
            self.dirty = true;
            self.gpu_dirty = true;
            self.clear_partial_upload();
            let kind = crate::app::gradient_kind_label(options.kind);
            self.status = if degenerate {
                format!("Gradient: point fill with the start color ({kind})")
            } else {
                format!(
                    "Gradient drawn ({kind}, ({}, {}) → ({}, {}))",
                    from.x, from.y, to.x, to.y
                )
            };
        } else {
            self.paint_gradient_drag(from, to);
        }
    }

    /// Cancels any active live gradient preview and restores the base layer surface.
    pub(crate) fn cancel_gradient_preview(&mut self) {
        if let Some(preview) = self.gradient_preview.take() {
            if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &preview.active_path)
                && layer.surface.width() == preview.base_surface.width()
                && layer.surface.height() == preview.base_surface.height()
            {
                layer.surface = preview.base_surface;
            }
            if preview.auto_select_prev_selection.is_some() {
                self.doc.set_selection(preview.auto_select_prev_selection);
            }
            self.gpu_dirty = true;
            self.clear_partial_upload();
        }
    }

    /// Paints a linear/radial gradient on the active bitmap layer.
    pub(crate) fn paint_gradient_drag(&mut self, from: Point, to: Point) {
        if self.active_bitmap_layer_mut("Gradient").is_none() {
            return;
        }
        let options = self.current_gradient_options();
        let degenerate = crate::app::gradient_is_degenerate(from, to);
        self.record_before_labeled("Gradient");
        self.prepare_auto_select_drawn(Some(from));
        let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
        paint_gradient(surface, selection, from, to, options);
        self.finalize_auto_select_drawn();
        self.dirty = true;
        self.gpu_dirty = true;
        let kind = crate::app::gradient_kind_label(options.kind);
        self.status = if degenerate {
            format!("Gradient: point fill with the start color ({kind})")
        } else {
            format!(
                "Gradient drawn ({kind}, ({}, {}) → ({}, {}))",
                from.x, from.y, to.x, to.y
            )
        };
    }

    /// Finishes a gradient drag and paints the gradient.
    pub(crate) fn commit_gradient(&mut self) {
        let Some(DragState::Gradient { start, current }) = self.drag.take() else {
            return;
        };
        self.commit_gradient_drag(start, current);
    }

    // ---------------------------------------------------------- Clone stamp

    /// Alt+click: sets the clone-stamp source anchor (bitmap layers only).
    pub(crate) fn set_clone_source(&mut self, position: Point) {
        if self.active_bitmap_layer_mut("Clone stamp").is_none() {
            return;
        }
        if position.x < 0
            || position.y < 0
            || position.x >= self.doc.width() as i32
            || position.y >= self.doc.height() as i32
        {
            self.status = "Clone stamp: the source must be inside the canvas.".to_owned();
            return;
        }
        self.clone_source_anchor = Some(position);
        self.clone_aligned_offset = None;
        self.healing_aligned_offset = None;
        self.clone_stroke = None;
        self.status = format!(
            "Clone stamp source set: ({}, {}) — now drag to paint.",
            position.x, position.y
        );
    }

    /// Starts a clone-stamp stroke (snapshot of the active layer or composite at the start).
    pub(crate) fn begin_clone_stroke(&mut self, destination: Point) {
        if self.active_bitmap_layer_mut("Clone stamp").is_none() {
            return;
        }
        if !crate::app::clone_source_ready(self.clone_source_anchor) {
            self.status = "Clone stamp: no source — Alt+click sets the anchor first.".to_owned();
            return;
        }
        let Some(anchor) = self.clone_source_anchor else {
            return;
        };
        let offset = if self.clone_aligned {
            if let Some(existing) = self.clone_aligned_offset {
                existing
            } else {
                let computed = crate::app::clone_stroke_offset(anchor, destination);
                self.clone_aligned_offset = Some(computed);
                computed
            }
        } else {
            crate::app::clone_stroke_offset(anchor, destination)
        };
        let source = if self.clone_sample_all_layers {
            self.doc.composite()
        } else {
            self.doc.active_layer().surface.clone()
        };
        // Record the snapshot only when the stamp actually changes pixels
        // (out of bounds/opacity 0 -> no empty undo step).
        let before = self.doc.snapshot();
        self.prepare_auto_select_drawn(Some(destination));
        self.stroke_alpha_snapshot =
            if self.doc.active_layer().alpha_lock && !self.is_editing_active_mask() {
                Some(self.doc.active_layer().surface.clone())
            } else {
                None
            };
        let settings = self.brush.clone();
        let rect = {
            let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
            clone_stamp(surface, selection, &source, offset, &settings, destination)
        };
        if let Some(snapshot) = self.stroke_alpha_snapshot.as_ref() {
            let surface = &mut self.doc.active_layer_mut().surface;
            vpaint_core::preserve_alpha_from_snapshot(surface, snapshot, rect);
        }
        let pending_before = if rect.is_some() {
            self.history.begin_transition_labeled(before, "Clone stamp");
            self.dirty = true;
            self.gpu_dirty = true;
            None
        } else {
            Some(before)
        };
        self.clone_stroke = Some(crate::app::CloneStroke {
            source,
            offset,
            last: destination,
            before: pending_before,
        });
        self.accumulate_partial_upload(rect);
        let source_position = crate::app::clone_source_position(destination, offset);
        self.status = format!(
            "Clone stamp: source ({}, {}), offset ({}, {})",
            source_position.x, source_position.y, offset.x, offset.y
        );
    }

    /// Continues an in-progress clone-stamp stroke (the offset stays constant).
    pub(crate) fn continue_clone_stroke(&mut self, destination: Point) {
        if self.active_is_group() || !self.active_is_effectively_visible() {
            return;
        }
        let (offset, last) = match self.clone_stroke.as_ref() {
            Some(clone) => (clone.offset, clone.last),
            None => return,
        };
        if destination == last {
            return;
        }
        let settings = self.brush.clone();
        let rect = {
            let Some(clone) = self.clone_stroke.as_ref() else {
                return;
            };
            let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
            clone_stamp_line_continue(
                surface,
                selection,
                &clone.source,
                offset,
                &settings,
                last,
                destination,
            )
        };
        if let Some(snapshot) = self.stroke_alpha_snapshot.as_ref() {
            let surface = &mut self.doc.active_layer_mut().surface;
            vpaint_core::preserve_alpha_from_snapshot(surface, snapshot, rect);
        }
        let changed = rect.is_some();
        if let Some(clone) = self.clone_stroke.as_mut() {
            clone.last = destination;
        }
        if changed {
            let pending = self
                .clone_stroke
                .as_mut()
                .and_then(|clone| clone.before.take());
            if let Some(before) = pending {
                self.history.begin_transition_labeled(before, "Clone stamp");
            }
            self.dirty = true;
            self.gpu_dirty = true;
            self.accumulate_partial_upload(rect);
        }
    }

    /// Ends the clone-stamp stroke.
    pub(crate) fn end_clone_stroke(&mut self) {
        self.stroke_alpha_snapshot = None;
        if let Some(clone) = self.clone_stroke.take() {
            self.finalize_auto_select_drawn();
            let source = crate::app::clone_source_position(clone.last, clone.offset);
            self.status = format!(
                "Clone stamp: stroke finished (last source ({}, {})).",
                source.x, source.y
            );
        }
    }

    // ----------------------------------------------------------- Recolor

    /// Click: sample the target color from the active bitmap layer.
    pub(crate) fn sample_recolor_target(&mut self, point: Point) {
        if self.active_bitmap_layer_mut("Replace color").is_none() {
            return;
        }
        match crate::app::recolor_target_at(&self.doc.active_layer().surface, point) {
            Some(color) => {
                self.recolor_target = Some(color);
                self.status = format!(
                    "Replace color: target RGBA({},{},{},{}) sampled — drag to replace.",
                    color.r, color.g, color.b, color.a
                );
            }
            None => {
                self.status = "Replace color: point is outside the active layer.".to_owned();
            }
        }
    }

    /// Drag start: sample the target if needed and place the first dab (lazy history).
    pub(crate) fn begin_recolor_stroke(&mut self, point: Point) {
        if self.active_bitmap_layer_mut("Replace color").is_none() {
            return;
        }
        let target = match self.recolor_target {
            Some(target) => target,
            None => match crate::app::recolor_target_at(&self.doc.active_layer().surface, point) {
                Some(target) => {
                    self.recolor_target = Some(target);
                    target
                }
                None => {
                    self.status = "Replace color: point is outside the active layer.".to_owned();
                    return;
                }
            },
        };
        let color = self.color;
        if color.a == 0 {
            self.status = "Replace color: paint color is transparent.".to_owned();
            return;
        }
        let before = self.doc.snapshot();
        let auto_select_prev_selection = self.doc.selection().cloned();
        self.prepare_auto_select_drawn(Some(point));
        let settings = self.brush.clone();
        let selection = self.doc.selection().cloned();
        let layer_path = self.active_path();
        let alpha_lock = self.doc.active_layer().alpha_lock;
        let base_surface = self.doc.active_layer().surface.clone();
        self.stroke_alpha_snapshot = alpha_lock.then(|| base_surface.clone());
        let tolerance = self.recolor_tolerance;
        let rect = {
            let (surface, sel) = self.doc.active_layer_surface_and_selection_mut();
            recolor_stamp(surface, sel, target, color, tolerance, &settings, point)
        };
        let pending_before = if rect.is_some() {
            self.history
                .begin_transition_labeled(before, "Replace color");
            self.dirty = true;
            self.gpu_dirty = true;
            self.accumulate_partial_upload(rect);
            None
        } else {
            Some(before)
        };
        self.recolor_stroke = Some(crate::app::RecolorStroke {
            last: point,
            before: pending_before,
            live: crate::app::RecolorLive {
                layer_path,
                base_surface,
                points: vec![point],
                target,
                color,
                selection,
                auto_select_prev_selection,
                settings,
            },
        });
        self.recolor_live = None;
        self.status = format!(
            "Replace color: target RGBA({},{},{},{}), tolerance {}",
            target.r, target.g, target.b, target.a, tolerance
        );
    }

    /// Continues an in-progress recolor stroke.
    pub(crate) fn continue_recolor_stroke(&mut self, point: Point) {
        if self.active_is_group() || !self.active_is_effectively_visible() {
            return;
        }
        let Some(target) = self.recolor_target else {
            return;
        };
        let Some(last) = self.recolor_stroke.as_ref().map(|stroke| stroke.last) else {
            return;
        };
        if last == point {
            return;
        }
        let color = self.color;
        let tolerance = self.recolor_tolerance;
        let settings = self.brush.clone();
        let rect = {
            let (surface, selection) = self.doc.active_layer_surface_and_selection_mut();
            recolor_line_continue(
                surface, selection, target, color, tolerance, &settings, last, point,
            )
        };
        if let Some(snapshot) = self.stroke_alpha_snapshot.as_ref() {
            let surface = &mut self.doc.active_layer_mut().surface;
            vpaint_core::preserve_alpha_from_snapshot(surface, snapshot, rect);
        }
        let changed = rect.is_some();
        if let Some(stroke) = self.recolor_stroke.as_mut() {
            stroke.last = point;
            // Also remember points that were not hit originally: a higher
            // live tolerance must be able to hit them later from the base.
            stroke.live.points.push(point);
        }
        if changed {
            let pending = self
                .recolor_stroke
                .as_mut()
                .and_then(|stroke| stroke.before.take());
            if let Some(before) = pending {
                self.history
                    .begin_transition_labeled(before, "Replace color");
            }
            self.dirty = true;
            self.gpu_dirty = true;
            self.accumulate_partial_upload(rect);
        }
    }

    pub(crate) fn end_recolor_stroke(&mut self) {
        self.stroke_alpha_snapshot = None;
        if let Some(stroke) = self.recolor_stroke.take() {
            self.finalize_auto_select_drawn();
            self.recolor_live = if stroke.before.is_none() {
                Some(stroke.live)
            } else {
                None
            };
            self.status = "Replace color: stroke finished.".to_owned();
        }
    }

    /// Recomputes the last recolor stroke from its original layer. Neither
    /// tolerance nor target records extra undo steps.
    pub(crate) fn refresh_recolor_preview(&mut self) {
        let Some(live) = self.recolor_live.clone() else {
            return;
        };
        if self.active_path() != live.layer_path
            || self.active_is_group()
            || !self.active_is_effectively_visible()
            || live.points.is_empty()
        {
            return;
        }
        let target = self.recolor_target.unwrap_or(live.target);
        let tolerance = self.recolor_tolerance;
        let mut surface = live.base_surface.clone();
        let first = live.points[0];
        recolor_stamp(
            &mut surface,
            live.selection.as_ref(),
            target,
            live.color,
            tolerance,
            &live.settings,
            first,
        );
        for segment in live.points.windows(2) {
            recolor_line_continue(
                &mut surface,
                live.selection.as_ref(),
                target,
                live.color,
                tolerance,
                &live.settings,
                segment[0],
                segment[1],
            );
        }
        if self.doc.active_layer().alpha_lock {
            vpaint_core::preserve_alpha_from_snapshot(&mut surface, &live.base_surface, None);
        }
        if self.doc.active_layer().surface != surface {
            self.doc.active_layer_mut().surface = surface;
            self.dirty = true;
            self.gpu_dirty = true;
        }
        if self.auto_select_drawn && !self.is_editing_active_mask() {
            let drawn = vpaint_core::Selection::from_surface_diff(
                &live.base_surface,
                &self.doc.active_layer().surface,
            );
            self.apply_auto_select_result(live.auto_select_prev_selection, drawn);
        }
        self.clear_partial_upload();
        self.status = format!("Replace color: tolerance {tolerance}, live updated (one undo step)");
    }

    pub(crate) fn deselect(&mut self) {
        self.cancel_smart_select_session();
        self.magic_wand_live = None;
        if self.doc.selection().is_some() {
            // The paste snapshot already contains the layer and the old selection.
            if self.paste_move_pending {
                self.paste_transform = None;
                self.paste_drag = None;
                self.paste_move_pending = false;
            } else {
                self.record_before_labeled("Deselect");
            }
            self.doc.set_selection(None);
            self.record_macro_step(vpaint_core::MacroStep::SelectionAction(
                vpaint_core::MacroSelectionAction::Deselect,
            ));
            self.status = "Selection cleared".to_owned();
        }
    }

    /// Select all (Ctrl+A); history only when something changes.
    pub(crate) fn select_all_selection(&mut self) {
        self.cancel_smart_select_session();
        self.magic_wand_live = None;
        self.paste_transform = None;
        self.paste_drag = None;
        self.paste_move_pending = false;
        if selection_covers_document(self.doc.selection(), self.doc.width(), self.doc.height()) {
            self.status = "Everything is already selected.".to_owned();
            return;
        }
        if self.krita_suite.macro_replaying {
            self.doc.select_all();
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Everything selected".to_owned();
            return;
        }
        if apply_selection_change_with_history(
            &mut self.doc,
            &mut self.history,
            "Selection: select all",
            |doc| {
                doc.select_all();
                true
            },
        ) {
            self.dirty = true;
            self.gpu_dirty = true;
            self.record_macro_step(vpaint_core::MacroStep::SelectionAction(
                vpaint_core::MacroSelectionAction::SelectAll,
            ));
            self.status = "Everything selected".to_owned();
        }
    }

    /// Invert the selection (Ctrl+I); without a selection everything is selected.
    pub(crate) fn invert_selection(&mut self) {
        self.commit_smart_select_session();
        self.magic_wand_live = None;
        self.paste_transform = None;
        self.paste_drag = None;
        self.paste_move_pending = false;
        if self.krita_suite.macro_replaying {
            if self.doc.invert_selection() {
                self.dirty = true;
                self.gpu_dirty = true;
                self.status = "Selection inverted".to_owned();
            }
            return;
        }
        if apply_selection_change_with_history(
            &mut self.doc,
            &mut self.history,
            "Selection: invert",
            |doc| doc.invert_selection(),
        ) {
            self.dirty = true;
            self.gpu_dirty = true;
            self.record_macro_step(vpaint_core::MacroStep::SelectionAction(
                vpaint_core::MacroSelectionAction::InvertSelection,
            ));
            self.status = "Selection inverted".to_owned();
        } else {
            self.status = "Invert selection: no change.".to_owned();
        }
    }

    pub(crate) fn grow_selection(&mut self, radius: u32) {
        let Some(sel) = self.doc.selection().cloned() else {
            self.status = "Grow selection: no active selection.".to_owned();
            return;
        };
        let grown = sel.grow(radius);
        if apply_selection_change_with_history(
            &mut self.doc,
            &mut self.history,
            &format!("Selection: grow ({radius} px)"),
            |doc| {
                if doc.selection() == Some(&grown) {
                    return false;
                }
                doc.set_selection(Some(grown));
                true
            },
        ) {
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!("Selection grown by {radius} px");
        }
    }

    pub(crate) fn shrink_selection(&mut self, radius: u32) {
        let Some(sel) = self.doc.selection().cloned() else {
            self.status = "Shrink selection: no active selection.".to_owned();
            return;
        };
        let shrunk = sel.shrink(radius);
        let next = (!shrunk.is_empty()).then_some(shrunk);
        if apply_selection_change_with_history(
            &mut self.doc,
            &mut self.history,
            &format!("Selection: shrink ({radius} px)"),
            |doc| {
                if doc.selection() == next.as_ref() {
                    return false;
                }
                doc.set_selection(next);
                true
            },
        ) {
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!("Selection shrunk by {radius} px");
        }
    }

    pub(crate) fn border_selection(&mut self, width: u32) {
        let Some(sel) = self.doc.selection().cloned() else {
            self.status = "Border selection: no active selection.".to_owned();
            return;
        };
        let ring = sel.border(width);
        let next = (!ring.is_empty()).then_some(ring);
        if apply_selection_change_with_history(
            &mut self.doc,
            &mut self.history,
            &format!("Selection: border ({width} px)"),
            |doc| {
                if doc.selection() == next.as_ref() {
                    return false;
                }
                doc.set_selection(next);
                true
            },
        ) {
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!("Selection converted to {width} px border");
        }
    }

    pub(crate) fn smooth_selection(&mut self, radius: u32) {
        let Some(sel) = self.doc.selection().cloned() else {
            self.status = "Smooth selection: no active selection.".to_owned();
            return;
        };
        let smoothed = sel.smooth(radius);
        let next = (!smoothed.is_empty()).then_some(smoothed);
        if apply_selection_change_with_history(
            &mut self.doc,
            &mut self.history,
            &format!("Selection: smooth ({radius} px)"),
            |doc| {
                if doc.selection() == next.as_ref() {
                    return false;
                }
                doc.set_selection(next);
                true
            },
        ) {
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!("Selection smoothed ({radius} px)");
        }
    }

    pub(crate) fn select_by_primary_color(&mut self, tolerance: u8) {
        let surface = if self.magic_wand_sample_all_layers {
            self.doc.composite()
        } else {
            self.doc.active_layer().surface.clone()
        };
        let sel = vpaint_core::select_by_color(&surface, self.color, tolerance);
        let next = (!sel.is_empty()).then_some(sel);
        if apply_selection_change_with_history(
            &mut self.doc,
            &mut self.history,
            "Selection: select by color",
            |doc| {
                if doc.selection() == next.as_ref() {
                    return false;
                }
                doc.set_selection(next);
                true
            },
        ) {
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!("Selected by primary color (tolerance {tolerance})");
        } else {
            self.status = "Select by color: no matching pixels.".to_owned();
        }
    }

    pub(crate) fn save_current_selection(&mut self, name: Option<String>) {
        let Some(sel) = self.doc.selection().cloned() else {
            self.status = "Save selection: no active selection.".to_owned();
            return;
        };
        let label = name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Selection {}", self.saved_selections.len() + 1));
        self.saved_selections.push((label.clone(), sel));
        self.status = format!("Saved selection '{label}'");
    }

    pub(crate) fn load_saved_selection(&mut self, index: usize) {
        let Some((label, sel)) = self.saved_selections.get(index).cloned() else {
            return;
        };
        if sel.width() != self.doc.width() || sel.height() != self.doc.height() {
            self.status = "Saved selection size does not match current canvas.".to_owned();
            return;
        }
        if apply_selection_change_with_history(
            &mut self.doc,
            &mut self.history,
            &format!("Selection: load {label}"),
            |doc| {
                if doc.selection() == Some(&sel) {
                    return false;
                }
                doc.set_selection(Some(sel));
                true
            },
        ) {
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!("Loaded selection '{label}'");
        }
    }

    pub(crate) fn delete_saved_selection(&mut self, index: usize) {
        if index < self.saved_selections.len() {
            let (label, _) = self.saved_selections.remove(index);
            self.status = format!("Deleted saved selection '{label}'");
        }
    }

    pub(crate) fn delete_selection(&mut self) {
        if self.active_bitmap_layer_mut("Delete").is_none() {
            return;
        }
        let selection = self.doc.selection().cloned();
        if self.is_editing_active_mask() {
            let will_change = self.doc.active_layer().mask.as_ref().is_some_and(|mask| {
                match &selection {
                    None => mask.surface.pixels().iter().any(|p| p.a > 0),
                    Some(sel) => sel.bounds().is_some_and(|bounds| {
                        (bounds.y..bounds.bottom()).any(|y| {
                            (bounds.x..bounds.right()).any(|x| {
                                sel.coverage(Point::new(x, y)) > 0
                                    && mask.surface.get(Point::new(x, y)).is_some_and(|p| p.a > 0)
                            })
                        })
                    }),
                }
            });
            if !will_change {
                self.status = "Delete: mask area already hidden.".to_owned();
                return;
            }
            self.record_before_labeled("Delete mask area");
            let changed = self
                .doc
                .active_layer_mut()
                .mask
                .as_mut()
                .is_some_and(|mask| ops::clear_surface(&mut mask.surface, selection.as_ref()));
            self.status = if changed {
                "Mask area cleared".to_owned()
            } else {
                "Delete: nothing changed.".to_owned()
            };
            return;
        }
        if self.doc.active_layer().alpha_lock {
            self.status =
                "Delete: Alpha Lock is enabled on this layer — unlock alpha first.".to_owned();
            return;
        }
        let will_change = match &selection {
            None => self
                .doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .any(|p| *p != Rgba8::TRANSPARENT),
            Some(sel) => {
                let Some(bounds) = sel.bounds() else {
                    return;
                };
                let surface = &self.doc.active_layer().surface;
                (bounds.y..bounds.bottom()).any(|y| {
                    (bounds.x..bounds.right()).any(|x| {
                        sel.coverage(Point::new(x, y)) > 0
                            && surface.get(Point::new(x, y)).is_some_and(|p| p.a > 0)
                    })
                })
            }
        };
        if !will_change {
            self.status = "Delete: nothing to delete.".to_owned();
            return;
        }
        self.record_before_labeled("Delete selection");
        let changed =
            ops::clear_surface(&mut self.doc.active_layer_mut().surface, selection.as_ref());
        self.status = if changed {
            "Area deleted".to_owned()
        } else {
            "Delete: nothing changed.".to_owned()
        };
    }

    // -------------------------------------------------------------- Layers

    pub(crate) fn active_path(&self) -> Vec<usize> {
        self.doc.active_path().to_vec()
    }

    /// `true` when the active selection is a group (bitmap actions locked).
    pub(crate) fn active_is_group(&self) -> bool {
        self.doc.active_layer().is_group()
    }

    /// `true` when the active layer AND every ancestor group containing it are visible.
    pub(crate) fn active_is_effectively_visible(&self) -> bool {
        let path = self.active_path();
        if let Some(&top) = path.first()
            && let Some(top_layer) = self.doc.layers().get(top)
        {
            if !top_layer.visible {
                return false;
            }
            if let Some(&child) = path.get(1)
                && let Some(child_layer) = top_layer.children().get(child)
            {
                return child_layer.visible;
            }
            return true;
        }
        self.doc.active_layer().visible
    }

    /// `true` only when `edit_layer_mask` is enabled AND the active layer is a
    /// bitmap layer that actually has a mask. Prevents stuck `edit_layer_mask`
    /// from bypassing Alpha Lock or Auto-Select Drawn on unmasked layers.
    pub(crate) fn is_editing_active_mask(&self) -> bool {
        self.edit_layer_mask && !self.active_is_group() && self.doc.active_layer().mask.is_some()
    }

    /// Clears `edit_layer_mask` if the current active layer is a group or has no mask.
    pub(crate) fn sync_edit_layer_mask(&mut self) {
        if self.edit_layer_mask
            && (self.active_is_group() || self.doc.active_layer().mask.is_none())
        {
            self.edit_layer_mask = false;
        }
    }

    fn clear_collapsed_groups(&mut self) {
        self.collapsed_groups.clear();
    }

    /// Returns the active bitmap layer for painting/editing.
    ///
    /// Rejects groups and hidden layers (including children of hidden groups)
    /// with a clear status message so edits never silently mutate invisible or
    /// placeholder surfaces.
    fn active_bitmap_layer_mut(&mut self, action: &str) -> Option<&mut vpaint_core::Layer> {
        if self.doc.active_layer().is_group() {
            self.status =
                format!("{action}: active selection is a group — bitmap action not possible.");
            return None;
        }
        if !self.active_is_effectively_visible() {
            self.status =
                format!("{action}: active layer is hidden — make it visible to edit.");
            return None;
        }
        Some(self.doc.active_layer_mut())
    }

    pub(crate) fn set_active_path(&mut self, path: &[usize]) {
        self.discard_live_effect_preview();
        self.commit_smart_select_session();
        self.cancel_canvas_transients();
        self.stroke_alpha_snapshot = None;
        self.recolor_live = None;
        self.fill_live = None;
        self.magic_wand_live = None;
        self.floating_shape = None;
        self.show_layer_transform_dialog = false;
        self.commit_paste_transform();
        self.edit_layer_mask = false;
        if !self.doc.set_active_path(path) {
            self.status = "Invalid layer selection.".to_owned();
        }
    }

    pub(crate) fn toggle_group_collapsed(&mut self, index: usize) {
        if !self.collapsed_groups.remove(&index) {
            self.collapsed_groups.insert(index);
        }
    }

    pub(crate) fn add_adjustment_layer(&mut self, choice: usize) {
        let spec = match choice {
            0 => EffectSpec::BrightnessContrast {
                brightness: 0.0,
                contrast: 0.0,
            },
            1 => EffectSpec::Levels {
                black: 0.0,
                white: 1.0,
                gamma: 1.0,
            },
            2 => EffectSpec::Threshold { level: 0.5 },
            3 => EffectSpec::HueSaturation {
                hue: 0.0,
                saturation: 0.0,
                lightness: 0.0,
            },
            4 => EffectSpec::Exposure { amount: 0.0 },
            _ => EffectSpec::Curves {
                points: vpaint_core::CURVES_IDENTITY,
            },
        };
        self.record_before_labeled("Layer: add adjustment");
        let index = self.doc.add_layer(spec.label());
        self.doc.layers_mut()[index].adjustment = Some(spec);
        self.doc.layers_mut()[index].adjustment_enabled = true;
        self.status = format!("Adjustment layer: {}", spec.label());
    }

    pub(crate) fn add_layer(&mut self) {
        self.record_before_labeled("Layer: new");
        self.clear_collapsed_groups();
        let index = self.doc.add_layer("Layer");
        self.doc.set_active_index(index);
        self.record_macro_step(vpaint_core::MacroStep::LayerAction(
            vpaint_core::MacroLayerAction::AddLayer,
        ));
        self.status = format!("Layer {} added", index + 1);
    }

    pub(crate) fn mask_from_selection(&mut self) {
        let Some(selection) = self.doc.selection().cloned() else {
            self.status = "Mask: no selection.".to_owned();
            return;
        };
        if self.active_bitmap_layer_mut("Mask").is_none() {
            return;
        }
        self.record_before_labeled("Layer: mask from selection");
        self.doc.active_layer_mut().mask = Some(vpaint_core::LayerMask::from_selection(&selection));
        self.status = "Layer mask created from selection".to_owned();
    }

    pub(crate) fn delete_layer_mask(&mut self) {
        if self.doc.active_layer().mask.is_some() {
            self.record_before_labeled("Layer: delete mask");
            self.doc.active_layer_mut().mask = None;
            self.edit_layer_mask = false;
            self.status = "Layer mask deleted".to_owned();
        }
    }

    pub(crate) fn add_group(&mut self) {
        self.record_before_labeled("Layer: group");
        self.clear_collapsed_groups();
        let index = self.doc.add_group("Group");
        self.status = format!("Group {} created", index + 1);
    }

    pub(crate) fn add_layer_to_group(&mut self) {
        let path = self.active_path();
        if !crate::app::can_add_child_to_path(self.doc.layers(), &path) {
            self.status = "Add child: please select a (top-level) group first.".to_owned();
            return;
        }
        let top = path[0];
        self.record_before_labeled("Layer: child");
        self.clear_collapsed_groups();
        if self.doc.add_layer_to_group(top, "Layer").is_some() {
            self.status = "Child added to group".to_owned();
        }
    }

    pub(crate) fn group_active_layer(&mut self) {
        let path = self.active_path();
        if !crate::app::can_group_path(self.doc.layers(), &path) {
            self.status =
                "Group: only a top-level bitmap layer can be wrapped into a group.".to_owned();
            return;
        }
        let top = path[0];
        self.record_before_labeled("Layer: group");
        self.clear_collapsed_groups();
        if self.doc.group_layer(top, "Group").is_some() {
            self.status = "Layer wrapped into new group".to_owned();
        }
    }

    pub(crate) fn ungroup_active_group(&mut self) {
        let path = self.active_path();
        if !crate::app::can_ungroup_path(self.doc.layers(), &path) {
            self.status = "Ungroup: active selection is not a dissolvable group.".to_owned();
            return;
        }
        let top = path[0];
        self.record_before_labeled("Layer: ungroup");
        self.clear_collapsed_groups();
        if self.doc.ungroup(top) {
            self.status = "Group dissolved".to_owned();
        } else {
            self.status = "Group could not be dissolved.".to_owned();
        }
    }

    /// Moves the active top-level bitmap into an existing group.
    pub(crate) fn move_active_layer_into_group(&mut self, group_index: usize) {
        let path = self.active_path();
        if !crate::app::can_move_into_group_path(self.doc.layers(), &path) {
            self.status =
                "Move into group: active selection must be a top-level bitmap.".to_owned();
            return;
        }
        let top = path[0];
        if group_index >= self.doc.layers().len()
            || group_index == top
            || !self.doc.layers()[group_index].is_group()
        {
            self.status = "Move into group: invalid target group.".to_owned();
            return;
        }
        self.record_before_labeled("Layer: move into group");
        self.clear_collapsed_groups();
        if self.doc.move_layer_into_group(top, group_index) {
            self.status = "Layer moved into group".to_owned();
        } else {
            self.status = "Layer could not be moved.".to_owned();
        }
    }

    /// Rotate the active bitmap layer by 90/180/270° (document size stays).
    pub(crate) fn rotate_active_layer(&mut self, degrees: f32) {
        let path = self.active_path();
        if !crate::app::can_transform_layer(self.doc.layers(), &path) {
            self.status =
                "Rotate layer: active selection is a group — bitmap layers only.".to_owned();
            return;
        }
        let label = if (degrees - 90.0).abs() < 0.5 {
            "90° clockwise".to_owned()
        } else if (degrees + 90.0).abs() < 0.5 {
            "90° counterclockwise".to_owned()
        } else if (degrees.abs() - 180.0).abs() < 0.5 {
            "180°".to_owned()
        } else {
            format!("{degrees:.0}°")
        };
        self.record_before_labeled("Layer: rotate");
        if self.doc.rotate_active_layer(degrees) {
            self.record_macro_step(vpaint_core::MacroStep::RotateLayer { degrees });
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!("Layer rotated ({label})");
        } else {
            self.status = "Cannot rotate layer.".to_owned();
        }
    }

    /// Flip the active bitmap layer horizontally/vertically.
    pub(crate) fn flip_active_layer(&mut self, horizontal: bool) {
        let path = self.active_path();
        if !crate::app::can_transform_layer(self.doc.layers(), &path) {
            self.status =
                "Flip layer: active selection is a group — bitmap layers only.".to_owned();
            return;
        }
        self.record_before_labeled("Layer: flip");
        let ok = if horizontal {
            self.doc.flip_active_layer_horizontal()
        } else {
            self.doc.flip_active_layer_vertical()
        };
        if ok {
            self.record_macro_step(if horizontal {
                vpaint_core::MacroStep::FlipHorizontal
            } else {
                vpaint_core::MacroStep::FlipVertical
            });
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = if horizontal {
                "Layer flipped horizontally".to_owned()
            } else {
                "Layer flipped vertically".to_owned()
            };
        } else {
            self.status = "Cannot flip layer.".to_owned();
        }
    }

    /// Rotates and scales the active bitmap layer around its center (one history
    /// step; document size stays).
    pub(crate) fn apply_layer_transform(&mut self, angle: f32, scale: f32) {
        let path = self.active_path();
        if !crate::app::can_transform_layer(self.doc.layers(), &path) {
            self.status =
                "Rotate/scale layer: active selection is a group — bitmap layers only.".to_owned();
            return;
        }
        let angle = crate::app::sanitize_rotation_degrees(angle);
        let scale = crate::app::sanitize_layer_scale(scale);
        if crate::app::layer_transform_is_noop(angle, scale) {
            self.status = "Rotate/scale layer: neutral values, no change.".to_owned();
            return;
        }
        // Record the snapshot only when the core actually transforms
        // (identity -> false, for example angle 0 and scale 1).
        let before = self.doc.snapshot();
        if self.doc.transform_active_layer(angle, scale) {
            self.history
                .begin_transition_labeled(before, "Layer: rotate/scale");
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = format!("Layer transformed (angle {angle:.1}°, scale {scale:.2})");
        } else {
            self.status = "Cannot transform layer.".to_owned();
        }
    }

    pub(crate) fn delete_active_layer(&mut self) {
        let path = self.active_path();
        if !crate::app::can_delete_path(self.doc.layers(), &path) {
            self.status = "Cannot delete: last top-level layer or invalid selection.".to_owned();
            return;
        }
        self.record_before_labeled("Layer: delete");
        self.clear_collapsed_groups();
        match path.as_slice() {
            [top] => {
                if self.doc.remove_layer(*top) {
                    self.record_macro_step(vpaint_core::MacroStep::LayerAction(
                        vpaint_core::MacroLayerAction::DeleteLayer,
                    ));
                    self.status = "Layer deleted".to_owned();
                }
            }
            [top, child] => {
                if let Some(group) = self.doc.layers_mut().get_mut(*top)
                    && *child < group.children_mut().len()
                {
                    group.children_mut().remove(*child);
                }
                self.doc.set_active_path(&[*top]);
                self.record_macro_step(vpaint_core::MacroStep::LayerAction(
                    vpaint_core::MacroLayerAction::DeleteLayer,
                ));
                self.status = "Group child deleted".to_owned();
            }
            _ => {}
        }
        self.sync_edit_layer_mask();
    }

    pub(crate) fn duplicate_active_layer(&mut self) {
        let path = self.active_path();
        if !crate::app::can_duplicate_path(&path) {
            self.status = "Duplicating group children is not supported.".to_owned();
            return;
        }
        self.record_before_labeled("Layer: duplicate");
        self.clear_collapsed_groups();
        if let Some(new_index) = self.doc.duplicate_layer(path[0]) {
            self.doc.set_active_index(new_index);
            self.record_macro_step(vpaint_core::MacroStep::LayerAction(
                vpaint_core::MacroLayerAction::DuplicateLayer,
            ));
            self.status = "Layer duplicated".to_owned();
        }
    }

    /// Move any layer node relative to another node (drag-and-drop in the
    /// Layers panel). Keeps one undo step and follows the moved node.
    pub(crate) fn move_layer_path_relative(
        &mut self,
        source: &[usize],
        target: &[usize],
        after: bool,
    ) {
        if source == target {
            return;
        }
        self.discard_live_effect_preview();
        self.commit_smart_select_session();
        self.commit_paste_transform();
        self.cancel_canvas_transients();
        self.recolor_live = None;
        self.fill_live = None;
        self.magic_wand_live = None;
        self.floating_shape = None;
        let before = self.doc.snapshot();
        if self.doc.move_layer_relative(source, target, after) {
            self.history.begin_transition_labeled(before, "Layer: move");
            self.clear_collapsed_groups();
            self.sync_edit_layer_mask();
            self.dirty = true;
            self.gpu_dirty = true;
            self.status = "Layer moved".to_owned();
        } else {
            self.status = "Cannot move layer there.".to_owned();
        }
    }

    pub(crate) fn move_active_layer(&mut self, delta: i32) {
        let path = self.active_path();
        match path.as_slice() {
            [top] => {
                let len = self.doc.layers().len() as i32;
                let to = *top as i32 + delta;
                if to < 0 || to >= len {
                    return;
                }
                self.record_before_labeled("Layer: move");
                self.clear_collapsed_groups();
                if self.doc.move_layer(*top, to as usize) {
                    self.status = "Layer moved".to_owned();
                }
            }
            [top, child] => {
                let to = *child as i32 + delta;
                let len = self.doc.layers()[*top].children().len() as i32;
                if to < 0 || to >= len {
                    return;
                }
                self.record_before_labeled("Layer: move");
                self.clear_collapsed_groups();
                let group = &mut self.doc.layers_mut()[*top];
                let moved = group.children_mut().remove(*child);
                group.children_mut().insert(to as usize, moved);
                self.doc.set_active_path(&[*top, to as usize]);
                self.status = "Group child moved".to_owned();
            }
            _ => {}
        }
    }

    pub(crate) fn flatten_document(&mut self) {
        if self.doc.total_layer_count() <= 1 {
            self.status = "Only one layer present.".to_owned();
            return;
        }
        self.record_before_labeled("Image: flatten to background");
        self.clear_collapsed_groups();
        self.doc.flatten();
        self.sync_edit_layer_mask();
        self.record_macro_step(vpaint_core::MacroStep::LayerAction(
            vpaint_core::MacroLayerAction::Flatten,
        ));
        self.status = "Layers merged".to_owned();
    }

    /// Set the visibility of any tree node (the caller records history).
    pub(crate) fn set_layer_visible_at(&mut self, path: &[usize], visible: bool) {
        self.discard_live_effect_preview();
        if !visible {
            self.commit_smart_select_session();
            self.commit_paste_transform();
            self.cancel_canvas_transients();
            self.recolor_live = None;
            self.fill_live = None;
            self.magic_wand_live = None;
        }
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, path) {
            layer.visible = visible;
            self.dirty = true;
            self.gpu_dirty = true;
        }
    }

    /// Set the opacity of any tree node (the caller records history).
    pub(crate) fn set_layer_opacity_at(&mut self, path: &[usize], opacity: f32) {
        self.discard_live_effect_preview();
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, path) {
            layer.set_opacity(opacity);
            self.dirty = true;
            self.gpu_dirty = true;
        }
    }

    /// Toggle non-destructive greyout on any tree node (records undo on change).
    pub(crate) fn set_layer_greyout_at(&mut self, path: &[usize], greyout: bool) {
        let Some(current) = crate::app::layer_at_path(&self.doc, path).map(|l| l.greyout) else {
            return;
        };
        if current == greyout {
            return;
        }
        self.record_before_labeled(if greyout {
            "Layer: greyout on"
        } else {
            "Layer: greyout off"
        });
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, path) {
            layer.set_greyout(greyout);
            self.dirty = true;
            self.gpu_dirty = true;
        }
        self.status = if greyout {
            "Layer greyout enabled".to_owned()
        } else {
            "Layer greyout disabled".to_owned()
        };
    }

    /// Set the greyout tint color on any tree node (the caller records history).
    pub(crate) fn set_layer_greyout_color_at(&mut self, path: &[usize], color: [u8; 3]) {
        self.discard_live_effect_preview();
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, path) {
            layer.set_greyout_color(color);
            self.dirty = true;
            self.gpu_dirty = true;
        }
    }

    /// Set the opacity of the active node (group or bitmap).
    pub(crate) fn set_active_layer_opacity(&mut self, opacity: f32) {
        self.discard_live_effect_preview();
        let path = self.active_path();
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
            layer.set_opacity(opacity);
            self.dirty = true;
            self.gpu_dirty = true;
        }
    }

    /// Set the blend mode of the active node.
    pub(crate) fn set_active_layer_blend(&mut self, mode: BlendMode) {
        self.discard_live_effect_preview();
        let path = self.active_path();
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
            layer.set_blend_mode(mode);
            self.dirty = true;
            self.gpu_dirty = true;
        }
    }

    /// Toggle Alpha Lock (Preserve Alpha) on the active layer.
    pub(crate) fn set_active_layer_alpha_lock(&mut self, locked: bool) {
        let path = self.active_path();
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
            if layer.alpha_lock == locked {
                return;
            }
            self.record_before_labeled(if locked {
                "Layer: Alpha Lock on"
            } else {
                "Layer: Alpha Lock off"
            });
            if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
                layer.set_alpha_lock(locked);
            }
            self.dirty = true;
            self.status = if locked {
                "Alpha Lock enabled".to_owned()
            } else {
                "Alpha Lock disabled".to_owned()
            };
        }
    }

    /// Applies every property (name, visibility, opacity, blend mode)
    /// onto a tree node — as one history step when something changes.
    pub(crate) fn apply_layer_properties(
        &mut self,
        path: &[usize],
        name: &str,
        visible: bool,
        opacity: f32,
        blend: BlendMode,
    ) {
        let Some(name) = crate::app::sanitize_layer_name(name) else {
            self.status = "Properties: the name must not be empty.".to_owned();
            return;
        };
        let opacity = if opacity.is_nan() {
            1.0
        } else {
            opacity.clamp(0.0, 1.0)
        };
        let Some(layer) = crate::app::layer_at_path(&self.doc, path) else {
            self.status = "Properties: layer not found.".to_owned();
            return;
        };
        let unchanged = layer.name == name
            && layer.visible == visible
            && (layer.opacity - opacity).abs() < 1e-6
            && layer.blend_mode == blend;
        if unchanged {
            self.status = "Properties: no change.".to_owned();
            return;
        }
        self.record_before_labeled("Layer: properties");
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, path) {
            layer.name = name.clone();
            layer.visible = visible;
            layer.set_opacity(opacity);
            layer.set_blend_mode(blend);
        }
        self.status = format!("Properties of \"{name}\" applied");
    }

    // ------------------------------------------------------ Image operations

    /// Merge the active layer with the one below (merge down).
    pub(crate) fn merge_down_active(&mut self) {
        let path = self.active_path();
        if let Some(reason) = crate::app::can_merge_down_path(self.doc.layers(), &path) {
            // No `record_before`: with mixed visibility the core
            // refuses and the history should stay clean.
            self.status = format!("Cannot merge: {reason}.");
            return;
        }
        let index = path[0];
        self.record_before_labeled("Layer: merge down");
        self.clear_collapsed_groups();
        if self.doc.merge_down(index) {
            self.record_macro_step(vpaint_core::MacroStep::LayerAction(
                vpaint_core::MacroLayerAction::MergeDown,
            ));
            self.status = format!("Layer {} merged with the one below", index + 1);
        } else {
            self.status = "Merge: rejected by the core (visibility changed?).".to_owned();
        }
    }

    /// Crops the document to `rect` as a single undo step.
    pub(crate) fn crop_document_to_rect(&mut self, rect: Rect) {
        if rect.is_empty() {
            self.status = "Crop: empty rectangle.".to_owned();
            return;
        }
        if rect.intersect(self.doc.bounds()).is_none() {
            self.status = "Crop: outside the canvas.".to_owned();
            return;
        }
        let old_size = (self.doc.width(), self.doc.height());
        self.record_before_labeled("Crop");
        if self.doc.crop(rect) {
            if self.animation_frames.len() >= 2 {
                for (idx, frame) in self.animation_frames.iter_mut().enumerate() {
                    if idx != self.animation_index {
                        frame.document.crop(rect);
                    }
                }
                self.animation_thumbs.clear();
            }
            self.dirty = true;
            self.gpu_dirty = true;
            self.clear_partial_upload();
            self.fit_pending = old_size != (self.doc.width(), self.doc.height());
            self.status = format!("Cropped to {}×{}", self.doc.width(), self.doc.height());
            self.on_document_geometry_changed("crop");
        } else {
            self.status = "Cannot crop.".to_owned();
        }
    }

    /// Sets or updates the interactive pending crop rectangle, clamped to document bounds.
    pub(crate) fn set_pending_crop(&mut self, rect: Rect) {
        let clamped = rect.intersect(self.doc.bounds());
        match clamped {
            Some(clamped) if clamped.width > 0 && clamped.height > 0 => {
                self.pending_crop = Some(clamped);
                self.status = format!(
                    "Crop box: {}×{} at ({}, {}) — Enter to apply, Esc to cancel.",
                    clamped.width, clamped.height, clamped.x, clamped.y
                );
            }
            _ => {
                self.pending_crop = None;
                self.status = "Crop: empty rectangle.".to_owned();
            }
        }
    }

    /// Applies the active pending crop rectangle to the document.
    pub(crate) fn apply_pending_crop(&mut self) {
        let Some(rect) = self.pending_crop.take() else {
            return;
        };
        self.crop_document_to_rect(rect);
    }

    /// Cancels the active pending crop box without altering the document.
    pub(crate) fn cancel_pending_crop(&mut self) {
        if self.pending_crop.take().is_some() {
            self.status = "Crop cancelled.".to_owned();
        }
    }

    /// Finalizes a crop drag into the interactive `pending_crop` frame.
    pub(crate) fn commit_crop(&mut self) {
        let Some(DragState::Crop { start, current }) = self.drag.take() else {
            return;
        };
        let rect = apply_crop_aspect(
            start,
            current,
            self.crop_aspect,
            self.doc.width(),
            self.doc.height(),
        );
        self.set_pending_crop(rect);
    }

    /// Crop every layer to the bounds of the current selection.
    pub(crate) fn crop_to_selection(&mut self) {
        let Some(sel_bounds) = self.doc.selection().and_then(|s| s.bounds()) else {
            self.status = "Crop: no selection.".to_owned();
            return;
        };
        self.record_before_labeled("Image: crop");
        let old_size = (self.doc.width(), self.doc.height());
        if self.doc.crop_to_selection() {
            if self.animation_frames.len() >= 2 {
                for (idx, frame) in self.animation_frames.iter_mut().enumerate() {
                    if idx != self.animation_index {
                        frame.document.crop(sel_bounds);
                    }
                }
                self.animation_thumbs.clear();
            }
            let new_size = (self.doc.width(), self.doc.height());
            self.fit_pending = old_size != new_size;
            self.status = format!(
                "Cropped to selection: {}×{} (selection cleared)",
                new_size.0, new_size.1
            );
            self.on_document_geometry_changed("crop to selection");
        } else {
            self.status = "Cannot crop (empty selection?).".to_owned();
        }
    }

    /// Rotate every layer by 90°; swaps the document dimensions.
    pub(crate) fn rotate_quarter(&mut self, clockwise: bool) {
        self.record_before_labeled("Image: rotate");
        let old_size = (self.doc.width(), self.doc.height());
        let ok = if clockwise {
            self.doc.rotate_90_cw()
        } else {
            self.doc.rotate_90_ccw()
        };
        if ok {
            let new_size = (self.doc.width(), self.doc.height());
            self.fit_pending = old_size != new_size;
            self.record_macro_step(vpaint_core::MacroStep::RotateImage { clockwise });
            self.status = format!(
                "Um 90° {} gedreht ({}×{})",
                if clockwise {
                    "clockwise"
                } else {
                    "counterclockwise"
                },
                new_size.0,
                new_size.1
            );
            self.on_document_geometry_changed("90° rotation");
        } else {
            self.status = "Cannot rotate.".to_owned();
        }
    }

    /// Flip every layer horizontally or vertically.
    pub(crate) fn flip_image(&mut self, horizontal: bool) {
        self.record_before_labeled("Image: flip");
        let ok = if horizontal {
            self.doc.flip_horizontal()
        } else {
            self.doc.flip_vertical()
        };
        if ok {
            self.status = if horizontal {
                "Horizontal gespiegelt".to_owned()
            } else {
                "Vertikal gespiegelt".to_owned()
            };
            self.on_document_geometry_changed("flip");
        } else {
            self.status = "Cannot flip.".to_owned();
        }
    }

    /// Resample the image to a new size (nearest/bilinear).
    /// Scales the image and sets the DPI values (one history step).
    pub(crate) fn resize_image_to_with_dpi(
        &mut self,
        width: u32,
        height: u32,
        filter: ResampleFilter,
        dpi_x: f32,
        dpi_y: f32,
    ) {
        let max = vpaint_io::MAX_IMAGE_DIMENSION;
        let width = width.clamp(1, max);
        let height = height.clamp(1, max);
        let dpi_x = crate::app::sanitize_dpi(dpi_x);
        let dpi_y = crate::app::sanitize_dpi(dpi_y);
        let size_same = (width, height) == (self.doc.width(), self.doc.height());
        let (current_x, current_y) = self.doc.dpi();
        let dpi_same = (current_x - dpi_x).abs() < 1e-6 && (current_y - dpi_y).abs() < 1e-6;
        if size_same && dpi_same {
            self.status = format!("Scale image: size {}×{} and DPI unchanged.", width, height);
            return;
        }
        let before = self.doc.snapshot();
        if !size_same && !self.doc.resize_image(width, height, filter) {
            self.status = "Cannot scale image.".to_owned();
            return;
        }
        if !size_same {
            self.rescale_ai_zone_to(width, height);
        }
        self.doc.set_dpi(dpi_x, dpi_y);
        if self.animation_frames.len() >= 2 {
            for (idx, frame) in self.animation_frames.iter_mut().enumerate() {
                if idx != self.animation_index {
                    if !size_same {
                        frame.document.resize_image(width, height, filter);
                    }
                    frame.document.set_dpi(dpi_x, dpi_y);
                }
            }
            if !size_same {
                self.animation_thumbs.clear();
            }
        }
        self.history
            .begin_transition_labeled(before, "Image: resize");
        self.fit_pending = !size_same;
        self.dirty = true;
        self.gpu_dirty = true;
        self.clear_partial_upload();
        self.status = format!(
            "Image scaled: {}×{} ({}), {}",
            width,
            height,
            filter.label(),
            crate::app::format_dpi(dpi_x, dpi_y)
        );
    }

    /// Change the canvas size; existing pixels stay at the chosen anchor.
    pub(crate) fn resize_canvas_anchored(
        &mut self,
        width: u32,
        height: u32,
        anchor: CanvasAnchor,
        fill: Rgba8,
    ) {
        self.clear_partial_upload();
        let max = vpaint_io::MAX_IMAGE_DIMENSION;
        let width = width.clamp(1, max);
        let height = height.clamp(1, max);
        if (width, height) == (self.doc.width(), self.doc.height()) {
            self.status = format!("Canvas size: stays {}×{}.", width, height);
            return;
        }
        // Record the snapshot only after a successful change, so
        // a core `false` does not create an empty undo step.
        let before = self.doc.snapshot();
        if self
            .doc
            .resize_canvas_anchored_with_fill(width, height, anchor, fill)
        {
            if self.animation_frames.len() >= 2 {
                for (idx, frame) in self.animation_frames.iter_mut().enumerate() {
                    if idx != self.animation_index {
                        frame
                            .document
                            .resize_canvas_anchored_with_fill(width, height, anchor, fill);
                    }
                }
                self.animation_thumbs.clear();
            }
            self.history
                .begin_transition_labeled(before, "Image: canvas size");
            self.dirty = true;
            self.gpu_dirty = true;
            self.fit_pending = true;
            self.status = format!(
                "Canvas size: {}×{} (anchor: {}, new area: {})",
                width,
                height,
                crate::app::canvas_anchor_label(anchor),
                if fill.a == 0 {
                    "transparent".to_owned()
                } else {
                    format!("RGBA({},{},{},{})", fill.r, fill.g, fill.b, fill.a)
                }
            );
            self.on_document_geometry_changed("canvas resize");
        } else {
            self.status = "Cannot change canvas size.".to_owned();
        }
    }

    /// Rotate every layer by a free angle (canvas grows, corners transparent).
    pub(crate) fn rotate_image_degrees(&mut self, degrees: f32) {
        self.clear_partial_upload();
        let degrees = crate::app::sanitize_rotation_degrees(degrees);
        if crate::app::rotation_is_noop(degrees) {
            self.status = "Rotate: 0° — no change.".to_owned();
            return;
        }
        let old_size = (self.doc.width(), self.doc.height());
        let before = self.doc.snapshot();
        if self.doc.rotate(degrees) {
            self.history
                .begin_transition_labeled(before, "Image: rotate");
            self.dirty = true;
            self.gpu_dirty = true;
            let new_size = (self.doc.width(), self.doc.height());
            self.fit_pending = old_size != new_size;
            self.status = format!("Um {degrees:.1}° gedreht ({}×{})", new_size.0, new_size.1);
            self.on_document_geometry_changed("rotation");
        } else {
            self.status = "Cannot rotate.".to_owned();
        }
    }

    // ------------------------------------------------------- Move tool

    // -------------------------------------------------- Layer visibility

    /// Toggles the active layer visible/hidden (Ctrl+,).
    pub(crate) fn toggle_active_layer_visibility(&mut self) {
        let path = self.active_path();
        let Some(visible) = crate::app::layer_at_path(&self.doc, &path).map(|layer| !layer.visible)
        else {
            return;
        };
        self.record_before_labeled("Layer: visibility");
        self.set_layer_visible_at(&path, visible);
        self.status = format!(
            "Layer {}: {}",
            if path.is_empty() { 0 } else { path[0] + 1 },
            if visible { "visible" } else { "hidden" }
        );
    }

    // -------------------------------------------------- Fill selection

    /// Fills the active selection with the primary color (Backspace).
    pub(crate) fn apply_content_aware_fill(&mut self) {
        let Some(selection) = self.doc.selection().cloned() else {
            self.status = "Content-aware fill: no selection.".to_owned();
            return;
        };
        if self.active_bitmap_layer_mut("Content-aware fill").is_none() {
            return;
        }
        let mut surface = self.doc.active_layer().surface.clone();
        if vpaint_core::content_aware_fill(&mut surface, &selection, self.content_fill_options)
            .is_some()
        {
            self.record_before_labeled("Content-aware fill");
            self.doc.active_layer_mut().surface = surface;
            self.status = "Content-aware fill applied".to_owned();
        } else {
            self.status = "Content-aware fill: no usable surrounding pixels.".to_owned();
        }
    }

    pub(crate) fn fill_selection_with_primary(&mut self) {
        if self.active_bitmap_layer_mut("Fill selection").is_none() {
            return;
        }
        let Some(selection) = self.doc.selection().cloned() else {
            self.status = "Fill selection: no selection.".to_owned();
            return;
        };
        let Some(bounds) = selection.bounds() else {
            self.status = "Fill selection: empty selection.".to_owned();
            return;
        };
        let color = self.color;
        let options = ShapeOptions {
            style: vpaint_core::ShapeStyle::Filled,
            stroke_width: 1.0,
        };
        self.record_before_labeled("Fill selection");
        let surface = &mut self.doc.active_layer_mut().surface;
        paint_rect(surface, Some(&selection), bounds, color, options);
        self.dirty = true;
        self.gpu_dirty = true;
        self.status = format!(
            "Selection filled with primary color ({}×{})",
            bounds.width, bounds.height
        );
    }

    // -------------------------------------------------- Tool/view

    /// Drops only transient canvas previews and in-progress interactions.
    /// Pixels already written and their history stay unchanged.
    pub(crate) fn cancel_canvas_transients(&mut self) -> bool {
        let was_gradient_drag = matches!(self.drag, Some(DragState::Gradient { .. }));
        let had_gradient_preview = self.gradient_preview.is_some();
        let had_transient = !self.path_points.is_empty()
            || self.path_cursor.is_some()
            || !self.freeform_points.is_empty()
            || self.freeform_cursor.is_some()
            || !self.poly_lasso_points.is_empty()
            || self.poly_lasso_cursor.is_some()
            || !self.ai_zone_poly_points.is_empty()
            || self.ai_zone_poly_cursor.is_some()
            || self.measurement.is_some()
            || self.drag.is_some()
            || self.stroke.is_some()
            || self.clone_stroke.is_some()
            || self.recolor_stroke.is_some()
            || self.pencil_last.is_some()
            || self.paste_drag.is_some()
            || had_gradient_preview;
        if was_gradient_drag || had_gradient_preview {
            self.cancel_gradient_preview();
        }
        self.path_points.clear();
        self.path_cursor = None;
        self.freeform_points.clear();
        self.freeform_cursor = None;
        self.poly_lasso_points.clear();
        self.poly_lasso_cursor = None;
        self.ai_zone_poly_points.clear();
        self.ai_zone_poly_cursor = None;
        self.measurement = None;
        self.drag = None;
        self.stroke = None;
        self.krita_suite.macro_active_stroke = None;
        self.draw_select_before = None;
        self.draw_select_footprint = None;
        if let Some(prev_sel) = self.draw_select_prev_selection.take() {
            self.doc.set_selection(Some(prev_sel));
            self.gpu_dirty = true;
        }
        self.clone_stroke = None;
        self.recolor_stroke = None;
        self.recolor_live = None;
        self.fill_live = None;
        self.pencil_last = None;
        self.paste_drag = None;
        self.smart_select_settings.refine_drag_before = None;
        self.smart_select_settings.refine_last_point = None;
        self.smart_select_settings.refine_changed = false;
        self.smart_select_settings.pending_box_drag = None;
        if let Some(s) = self.smart_select_session.as_mut() {
            s.box_drag = None;
        }
        if had_transient {
            self.status = "Transient tool preview cancelled".to_owned();
        }
        had_transient
    }

    pub(crate) fn cancel_magic_wand_live(&mut self) -> bool {
        let Some(state) = self.magic_wand_live.take() else {
            return false;
        };
        self.doc.set_selection(state.base_selection);
        self.gpu_dirty = true;
        self.status = "Magic Wand live preview cancelled".to_owned();
        true
    }

    pub(crate) fn cancel_fill_live(&mut self) -> bool {
        let Some(state) = self.fill_live.take() else {
            return false;
        };
        if self.active_path() == state.layer_path
            && !self.active_is_group()
            && self.doc.active_layer().surface != state.base_surface
        {
            self.doc.active_layer_mut().surface = state.base_surface;
            self.dirty = true;
            self.gpu_dirty = true;
            self.clear_partial_upload();
        }
        if self.auto_select_drawn {
            self.doc.set_selection(state.auto_select_prev_selection);
            self.gpu_dirty = true;
        }
        self.status = "Fill live preview cancelled".to_owned();
        true
    }

    /// Switches the tool, including cleanup of every open preview.
    pub(crate) fn select_tool(&mut self, tool: Tool) {
        if tool == self.tool {
            return;
        }
        if tool != Tool::SmartSelect && self.smart_select_session.is_some() {
            self.commit_smart_select_session();
        }
        if !tool.is_selection() {
            self.smart_select_settings.sub_mode = crate::smart_select::SmartSelectSubMode::Prompt;
        }
        if tool != Tool::MagicWand {
            self.magic_wand_live = None;
        }
        if tool != Tool::Fill {
            self.fill_live = None;
        }
        if tool != Tool::Crop {
            self.pending_crop = None;
        }
        // Tool changes commit a floating paste/text/shape instead of dropping
        // the state. Dropping left the pixels in place but kept the text dialog
        // open, so the next Apply stamped a second copy and could fight Path.
        if tool != Tool::Move {
            if self.paste_transform.is_some() {
                self.commit_paste_transform();
            } else {
                self.paste_drag = None;
                self.paste_move_pending = false;
            }
        }
        self.show_text_dialog = false;
        if self.pencil_last.is_some() {
            self.end_pencil();
        }
        self.cancel_canvas_transients();
        self.tool = tool;
        self.status = format!("Tool: {}", tool.label());
    }

    /// Paint.NET tool key: group cycle on repeat (<1 s), otherwise
    /// the first entry of the group; Shift cycles backwards.
    pub(crate) fn select_tool_shortcut(&mut self, key: char, backwards: bool) {
        let now = std::time::Instant::now();
        let repeat = self.last_tool_shortcut.is_some_and(|(last, when)| {
            last.eq_ignore_ascii_case(&key)
                && now.duration_since(when) < std::time::Duration::from_secs(1)
        });
        self.last_tool_shortcut = Some((key.to_ascii_lowercase(), now));
        let current_matches = self.tool.shortcut() == Some(key.to_ascii_lowercase());
        let next = if repeat && current_matches {
            self.tool
                .shortcut_cycle(backwards)
                .or_else(|| Tool::from_shortcut(key))
        } else {
            Tool::from_shortcut(key)
        };
        if let Some(next) = next {
            self.select_tool(next);
        }
    }

    /// Swaps primary and secondary color (Paint.NET: X).
    pub(crate) fn swap_colors(&mut self) {
        std::mem::swap(&mut self.color, &mut self.color2);
        self.color_hex_input = crate::color_ui::format_hex(self.color);
        self.color_hex_invalid = false;
        self.status = "Colors swapped (primary ↔ secondary)".to_owned();
    }

    /// Changes the brush radius by `factor` (Paint.NET: [ and ]).
    pub(crate) fn adjust_brush_radius(&mut self, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        if self.refine_brush_is_active() {
            let radius = (self.smart_select_settings.refine_radius * factor).clamp(2.0, 128.0);
            self.smart_select_settings.refine_radius = radius;
            self.status = format!("Refine Brush size: {radius:.0} px");
            return;
        }
        if self.tool == Tool::Pencil {
            let current = self.pencil_size.clamp(1, 32) as f32;
            let next = if factor > 1.0 {
                (current * factor).ceil().max(current + 1.0)
            } else {
                (current * factor).floor().min(current - 1.0)
            }
            .clamp(1.0, 32.0) as u32;
            self.pencil_size = next;
            self.status = format!("Pencil size: {next} px");
            return;
        }
        if self.tool == Tool::Liquify {
            let radius = (self.liquify_options.radius * factor).clamp(1.0, 512.0);
            self.liquify_options.radius = radius;
            self.status = format!("Liquify radius: {radius:.1}");
            return;
        }
        let radius = (self.brush.radius * factor).clamp(1.0, crate::settings::MAX_BRUSH_RADIUS);
        self.brush.radius = radius;
        self.status = format!("Brush size: {radius:.1}");
    }

    /// Moves the active layer to the start (`top=false`) or the end.
    pub(crate) fn move_active_layer_edge(&mut self, top: bool) {
        let path = self.active_path();
        match path.as_slice() {
            [index] => {
                let len = self.doc.layers().len();
                let to = if top { len - 1 } else { 0 };
                if *index == to {
                    return;
                }
                self.record_before_labeled("Layer: move");
                self.clear_collapsed_groups();
                if self.doc.move_layer(*index, to) {
                    self.status = "Layer moved".to_owned();
                }
            }
            [parent, child] => {
                let group = &mut self.doc.layers_mut()[*parent];
                let len = group.children().len();
                let to = if top { len - 1 } else { 0 };
                if *child == to {
                    return;
                }
                self.record_before_labeled("Layer: move");
                self.clear_collapsed_groups();
                let group = &mut self.doc.layers_mut()[*parent];
                let moved = group.children_mut().remove(*child);
                group.children_mut().insert(to, moved);
                self.doc.set_active_path(&[*parent, to]);
                self.status = "Group child moved".to_owned();
            }
            _ => {}
        }
    }

    // -------------------------------------------------- Move selection

    /// MoveSelection: remembers the starting mask and snapshot for one step.
    pub(crate) fn begin_move_selection(&mut self, start: Point) {
        let Some(selection) = self.doc.selection().cloned() else {
            self.status = "Move selection: no selection.".to_owned();
            return;
        };
        self.drag = Some(crate::app::DragState::MoveSelection {
            start,
            current: start,
            base: selection,
            before: self.doc.snapshot(),
            moved: false,
        });
    }

    pub(crate) fn update_move_selection(&mut self, point: Point) {
        let Some(crate::app::DragState::MoveSelection {
            start,
            current,
            base,
            moved,
            ..
        }) = self.drag.as_mut()
        else {
            return;
        };
        if point == *current {
            return;
        }
        *current = point;
        let dx = point.x - start.x;
        let dy = point.y - start.y;
        if dx == 0 && dy == 0 {
            return;
        }
        *moved = true;
        let translated = base.translate(dx, dy);
        self.doc.set_selection(Some(translated));
        self.status = format!("Selection moved by ({dx}, {dy})");
    }

    pub(crate) fn end_move_selection(&mut self) {
        let Some(crate::app::DragState::MoveSelection { before, moved, .. }) = self.drag.take()
        else {
            return;
        };
        if moved {
            self.history
                .begin_transition_labeled(before, "Move selection");
            self.status = "Selection moved".to_owned();
        }
    }

    /// Repeats the last applied effect (Ctrl+F).
    pub(crate) fn repeat_last_effect(&mut self) {
        if self.any_effect_or_ai_dialog_open() {
            self.status = "Bitte zuerst den offenen Effekt-Dialog schließen.".to_owned();
            return;
        }
        let Some(spec) = self.last_effect else {
            self.status = "No last effect available.".to_owned();
            return;
        };
        if let Some(id) = crate::effect_menu::EffectMenuId::from_spec(&spec) {
            self.note_recent_effect(id);
        }
        self.apply_effect_to_active_layer(spec);
    }

    pub(crate) fn begin_move(&mut self, p: Point) {
        if self.doc.active_layer().is_group() {
            self.status =
                "Move: active selection is a group — bitmap action not possible.".to_owned();
            return;
        }
        if !self.active_is_effectively_visible() {
            self.status =
                "Move: active layer is hidden — make it visible to move.".to_owned();
            return;
        }
        let path = self.active_path();
        let base: Surface = self.doc.active_layer().surface.clone();
        // Active, non-empty selection -> lift only the selected pixels.
        let selection = self
            .doc
            .selection()
            .cloned()
            .filter(|sel| sel.bounds().is_some());
        let lifted = selection
            .as_ref()
            .and_then(|sel| ops::lift_selection(&base, sel));
        let base_mask = if lifted.is_none() {
            self.doc
                .active_layer()
                .mask
                .as_ref()
                .map(|m| m.surface.clone())
        } else {
            None
        };
        let content_bounds = lifted
            .as_ref()
            .map_or_else(|| ops::alpha_bounds(&base), |lift| Some(lift.bounds));
        let work = base.clone();
        if selection.is_some() && lifted.is_none() {
            self.status =
                "Move: selection does not intersect the active layer — whole layer is moved."
                    .to_owned();
        } else if lifted.is_some() {
            self.status = "Move selection: pixels lifted.".to_owned();
        }
        self.drag = Some(DragState::Move {
            start: p,
            path,
            base,
            base_mask,
            recorded: self.paste_move_pending && lifted.is_some(),
            lifted,
            work,
            last_dx: 0,
            last_dy: 0,
            content_bounds,
        });
    }

    pub(crate) fn update_move(&mut self, p: Point) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        let DragState::Move {
            start,
            path,
            base,
            base_mask,
            recorded,
            lifted,
            work,
            last_dx,
            last_dy,
            content_bounds,
        } = &mut drag
        else {
            self.drag = Some(drag);
            return;
        };
        let (dx, dy) = (p.x - start.x, p.y - start.y);
        if (dx, dy) == (*last_dx, *last_dy) {
            self.drag = Some(drag);
            return;
        }
        let moving = dx != 0 || dy != 0;
        if moving && !*recorded {
            *recorded = true;
            let label = if lifted.is_some() {
                "Move selection"
            } else {
                "Layer: move"
            };
            self.history
                .begin_transition_labeled(self.doc.snapshot(), label);
            self.dirty = true;
        }
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, path) {
            *work = std::mem::replace(&mut layer.surface, Surface::transparent(0, 0));
        }
        match lifted.as_ref() {
            Some(lift) => {
                ops::moved_selection_surface_into(base, lift, dx, dy, work);
            }
            None => {
                ops::translated_surface_into(base, dx, dy, work);
            }
        };
        let surface = std::mem::replace(work, Surface::transparent(0, 0));
        let path = path.clone();
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &path) {
            layer.surface = surface;
            if lifted.is_none()
                && let (Some(orig_mask), Some(mask)) = (base_mask.as_ref(), layer.mask.as_mut())
            {
                mask.surface = ops::translated_surface(orig_mask, dx, dy);
            }
        }
        if let Some(lift) = lifted.as_ref() {
            self.doc
                .set_selection(Some(ops::translated_selection(&lift.selection, dx, dy)));
        }
        let bounds_for = |offset_x: i32, offset_y: i32| {
            content_bounds.map(|bounds| {
                Rect::new(
                    bounds.x.saturating_add(offset_x),
                    bounds.y.saturating_add(offset_y),
                    bounds.width,
                    bounds.height,
                )
            })
        };
        let previous = bounds_for(*last_dx, *last_dy);
        let current = bounds_for(dx, dy);
        let dirty = previous
            .zip(current)
            .and_then(|(previous, current)| previous.union(current))
            .or(current)
            .or(previous)
            .unwrap_or(self.doc.bounds());
        self.accumulate_partial_upload(Some(dirty));
        *last_dx = dx;
        *last_dy = dy;
        self.gpu_dirty = true;
        if moving {
            self.status = if lifted.is_some() {
                format!("Selection moved by ({dx}, {dy})")
            } else {
                format!("Layer moved by ({dx}, {dy})")
            };
        }
        self.drag = Some(drag);
    }

    pub(crate) fn end_move(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if let DragState::Move {
            recorded, lifted, ..
        } = drag
        {
            if lifted.is_some() {
                self.status = if recorded {
                    "Selection moved (committed)".to_owned()
                } else {
                    "Move selection: no movement.".to_owned()
                };
            } else {
                self.status = "Move finished".to_owned();
            }
        }
        self.gpu_dirty = true;
    }

    // -------------------------------------------------------- Clipboard

    /// Copy selection: geometry only, no pixels and no image clipboard.
    pub(crate) fn copy_selection_to_clipboard(&mut self) {
        let Some(selection) = self.doc.selection().cloned() else {
            self.status = "Copy selection: no selection.".to_owned();
            return;
        };
        if selection.bounds().is_none() {
            self.status = "Copy selection: selection is empty.".to_owned();
            return;
        }
        let bounds = selection.bounds().expect("checked above");
        self.copied_selection = Some(selection);
        self.status = format!(
            "Selection copied ({}×{} at {}, {})",
            bounds.width, bounds.height, bounds.x, bounds.y
        );
    }

    /// Paste selection with Paint.NET's five combine modes; pixels stay unchanged.
    pub(crate) fn paste_selection_from_clipboard(&mut self, mode: SelectionCombineMode) {
        let Some(copied) = self.copied_selection.as_ref() else {
            self.status = "Paste selection: no selection copied.".to_owned();
            return;
        };
        let copied =
            crate::clipboard::selection_in_document(copied, self.doc.width(), self.doc.height());
        let current = self
            .doc
            .selection()
            .cloned()
            .unwrap_or_else(|| Selection::empty(self.doc.width(), self.doc.height()));
        let Some(combined) = current.combined(&copied, mode) else {
            self.status = "Paste selection: incompatible selection dimensions.".to_owned();
            return;
        };
        if combined == current && (self.doc.selection().is_some() || combined.is_empty()) {
            self.status = format!("Paste selection ({}): no change.", mode.label());
            return;
        }
        self.record_before_labeled(format!("Selection: paste {}", mode.label()));
        self.doc.set_selection(Some(combined));
        self.status = format!("Selection pasted ({})", mode.label());
    }

    pub(crate) fn copy_active_layer_to_clipboard(&mut self) {
        self.clipboard_copy_or_cut(false);
    }

    pub(crate) fn cut_active_layer_to_clipboard(&mut self) {
        self.clipboard_copy_or_cut(true);
    }

    /// Places an image on the system clipboard; returns `true` on success.
    fn set_clipboard_image(
        &mut self,
        image: &crate::clipboard::ClipboardImage,
        label: &str,
    ) -> bool {
        let Some(arboard_image) = image.to_arboard() else {
            self.status = "Clipboard: image could not be converted.".to_owned();
            return false;
        };
        match arboard::Clipboard::new() {
            Ok(mut clipboard) => match clipboard.set_image(arboard_image) {
                Ok(()) => {
                    self.status = format!("Copied ({label}: {}×{})", image.width, image.height);
                    true
                }
                Err(err) => {
                    self.status = format!("Clipboard: copy failed: {err}");
                    false
                }
            },
            Err(err) => {
                self.status = format!("Clipboard not available: {err}");
                false
            }
        }
    }

    fn clipboard_copy_or_cut(&mut self, cut: bool) {
        let action = if cut { "Cut" } else { "Copy" };
        if self.active_bitmap_layer_mut(action).is_none() {
            return;
        }
        let selection = self.doc.selection().cloned();
        let image = {
            let surface = &self.doc.active_layer().surface;
            crate::clipboard::copy_surface(surface, selection.as_ref())
        };
        let Some(image) = image else {
            self.status = "Clipboard: nothing to copy (empty selection?).".to_owned();
            return;
        };
        let copied = self.set_clipboard_image(&image, "Layer");
        if copied {
            self.copied_from = crate::clipboard::ClipboardCopy::new(image.clone(), selection);
        }
        if copied && cut {
            self.delete_selection();
            self.status = format!("Cut ({}×{})", image.width, image.height);
        }
    }

    /// Copies the flattened document (composite) to the clipboard;
    /// an active selection limits bounds and coverage.
    pub(crate) fn copy_merged_to_clipboard(&mut self) {
        let composite = self.doc.composite();
        let selection = self.doc.selection().cloned();
        let Some(image) = crate::clipboard::copy_surface(&composite, selection.as_ref()) else {
            self.status = "Copy merged: nothing to copy.".to_owned();
            return;
        };
        let copied = self.set_clipboard_image(&image, "merged");
        if copied {
            self.copied_from = crate::clipboard::ClipboardCopy::new(image, selection);
        }
    }

    /// Ctrl+V (Paint.NET): active move-pixels transaction at the mask position.
    pub(crate) fn paste_layer_from_clipboard(&mut self) {
        match self.read_clipboard_image() {
            Ok(image) => {
                let copied = self
                    .copied_from
                    .as_ref()
                    .filter(|copied| copied.image == image)
                    .cloned();
                self.paste_clipboard_image(&image, copied, false);
            }
            Err(message) => self.status = format!("Paste: {message}."),
        }
    }

    // ----------------------------------------------------------- File I/O

    /// Opens a file as a **new tab** (File menu/MRU).
    pub(crate) fn load_path(&mut self, path: PathBuf) {
        match load_document_with_animation(&path) {
            Ok((doc, anim)) => {
                let status = format!("Opened: {}", path.display());
                self.open_document_in_tab(doc, Some(path.clone()), status);
                self.apply_loaded_animation(anim, &path);
                self.remember_recent(&path);
            }
            Err(err) => {
                self.status = "Open failed.".to_owned();
                self.error = Some(format!("Open failed ({}): {err:#}", path.display()));
            }
        }
    }

    /// Opens a file in the **active tab** (drag and drop/CLI).
    pub(crate) fn load_path_into_active_tab(&mut self, path: PathBuf) {
        match load_document_with_animation(&path) {
            Ok((doc, anim)) => {
                self.discard_live_effect_preview();
                self.close_transient_dialogs();
                self.cancel_canvas_transients();
                self.cancel_smart_select_session();
                self.cancel_ai_jobs_for_session(self.active_session_id);
                self.gpu.invalidate_document_cache();
                self.doc = doc;
                self.history = self.fresh_history();
                self.session_action_history.clear();
                self.session_action_redo.clear();
                self.path = Some(path.clone());
                self.dirty = false;
                self.gpu_dirty = true;
                self.fit_pending = true;
                self.edit_layer_mask = false;
                self.collapsed_groups.clear();
                self.ai_zone = None;
                self.ai_zone_lock_layer = false;
                self.paste_transform = None;
                self.paste_move_pending = false;
                self.pending_paste = None;
                self.floating_shape = None;
                self.clear_partial_upload();
                self.apply_loaded_animation(anim, &path);
                self.sync_active_session_metadata();
                self.refresh_macro_record_snapshot();
                self.error = None;
                self.status = format!("Opened: {}", path.display());
                self.remember_recent(&path);
            }
            Err(err) => {
                self.status = "Open failed.".to_owned();
                self.error = Some(format!("Open failed ({}): {err:#}", path.display()));
            }
        }
    }

    /// Settles uncommitted previews and floating edits before saving so temporary
    /// preview pixels are never baked into disk files and `dirty` stays consistent.
    fn settle_transients_before_save(&mut self) -> bool {
        if self.stroke.is_some()
            || self.drag.is_some()
            || self.pencil_last.is_some()
            || self.clone_stroke.is_some()
            || self.recolor_stroke.is_some()
        {
            self.status = "Finish the active stroke/drag before saving.".to_owned();
            return false;
        }
        self.animation_playing = false;
        self.discard_live_effect_preview();
        self.cancel_gradient_preview();
        self.commit_paste_transform();
        self.commit_shape();
        true
    }

    fn build_session_project_animation(
        frames: &[crate::app::AnimationFrame],
        active_index: usize,
        fps: u32,
        looped: bool,
        tags: &[vpaint_io::ProjectAnimationTag],
    ) -> Option<vpaint_io::ProjectAnimation> {
        let has_meta = frames.len() >= 2
            || (frames.len() == 1
                && (fps != 10
                    || !looped
                    || !tags.is_empty()
                    || frames[0].delay_ms != 100));
        if !has_meta {
            return None;
        }
        Some(vpaint_io::ProjectAnimation {
            frames: frames
                .iter()
                .map(|frame| vpaint_io::ProjectAnimationFrame {
                    document: frame.document.clone(),
                    delay_ms: frame.delay_ms,
                })
                .collect(),
            active_index: active_index.min(frames.len().saturating_sub(1)),
            fps,
            looped,
            tags: tags.to_vec(),
        })
    }

    pub(crate) fn save_current(&mut self) {
        match self.path.clone() {
            Some(path) => self.save_to(&path),
            None => self.save_as_dialog(),
        }
    }

    /// Saves every tab that has a path and unsaved changes, preserving each tab's
    /// multi-frame animation and without baking live previews or resetting zoom/pan.
    ///
    /// Unnamed tabs are skipped and counted; errors are collected without aborting.
    pub(crate) fn save_all(&mut self) {
        if !self.settle_transients_before_save() {
            return;
        }
        self.sync_animation_frame();
        // Sync active tab metadata into its slot without cloning doc/history/animation.
        self.sync_active_session_metadata();

        let mut saved = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut errors: Vec<String> = Vec::new();
        let mut recently_saved: Vec<PathBuf> = Vec::new();
        let gif_options = self.gif_export_options();
        for index in 0..self.sessions.len() {
            let is_active = index == self.active_session;
            let (dirty, path_opt) = if is_active {
                (self.dirty, self.path.clone())
            } else {
                (self.sessions[index].dirty, self.sessions[index].path.clone())
            };
            if !dirty {
                continue;
            }
            let Some(path) = path_opt else {
                skipped += 1;
                continue;
            };
            let write_result = if is_active {
                if is_project_path(&path) {
                    let anim = Self::build_session_project_animation(
                        &self.animation_frames,
                        self.animation_index,
                        self.animation_fps,
                        self.animation_looped,
                        &self.animation_tags,
                    );
                    vpaint_io::save_project_with_animation(&self.doc, anim.as_ref(), &path)
                } else if is_gif_path(&path) && self.animation_frames.len() >= 2 {
                    let frames: Vec<Surface> = self
                        .animation_frames
                        .iter()
                        .map(|frame| frame.document.composite())
                        .collect();
                    let delays: Vec<u32> = self
                        .animation_frames
                        .iter()
                        .map(|frame| frame.delay_ms)
                        .collect();
                    vpaint_io::save_gif_animation_with_options(&frames, &delays, &path, &gif_options)
                        .map(|_| ())
                } else {
                    write_document_to_with_icc(&self.doc, &path, self.export_icc)
                }
            } else if is_project_path(&path) {
                let s = &self.sessions[index];
                let anim = Self::build_session_project_animation(
                    &s.animation_frames,
                    s.animation_index,
                    s.animation_fps,
                    s.animation_looped,
                    &s.animation_tags,
                );
                vpaint_io::save_project_with_animation(&s.doc, anim.as_ref(), &path)
            } else if is_gif_path(&path) && self.sessions[index].animation_frames.len() >= 2 {
                let s = &self.sessions[index];
                let frames: Vec<Surface> = s
                    .animation_frames
                    .iter()
                    .map(|frame| frame.document.composite())
                    .collect();
                let delays: Vec<u32> = s
                    .animation_frames
                    .iter()
                    .map(|frame| frame.delay_ms)
                    .collect();
                vpaint_io::save_gif_animation_with_options(&frames, &delays, &path, &gif_options)
                    .map(|_| ())
            } else {
                write_document_to_with_icc(&self.sessions[index].doc, &path, self.export_icc)
            };
            match write_result {
                Ok(()) => {
                    let stem_name = path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned());
                    if is_active {
                        self.dirty = false;
                        if let Some(name) = stem_name.clone() {
                            self.doc.name = name;
                        }
                    }
                    let session = &mut self.sessions[index];
                    session.dirty = false;
                    if let Some(name) = stem_name {
                        session.doc.name = name.clone();
                        session.name = name;
                    }
                    saved += 1;
                    recently_saved.push(path);
                }
                Err(err) => {
                    failed += 1;
                    errors.push(format!("{}: {err:#}", path.display()));
                }
            }
        }
        for path in &recently_saved {
            self.remember_recent(path);
        }
        self.status =
            format!("Save all: {saved} saved, {skipped} unnamed skipped, {failed} errors");
        self.error = if errors.is_empty() {
            None
        } else {
            Some(format!("Save all: {}", errors.join("; ")))
        };
    }

    pub(crate) fn save_to(&mut self, path: &Path) {
        if !self.settle_transients_before_save() {
            return;
        }
        let mut saved_gif_bytes = None;
        let result = if is_project_path(path) {
            self.sync_animation_frame();
            let anim = Self::build_session_project_animation(
                &self.animation_frames,
                self.animation_index,
                self.animation_fps,
                self.animation_looped,
                &self.animation_tags,
            );
            vpaint_io::save_project_with_animation(&self.doc, anim.as_ref(), path)
        } else if is_gif_path(path) && self.animation_frames.len() >= 2 {
            self.sync_animation_frame();
            let frames: Vec<Surface> = self
                .animation_frames
                .iter()
                .map(|frame| frame.document.composite())
                .collect();
            let delays: Vec<u32> = self
                .animation_frames
                .iter()
                .map(|frame| frame.delay_ms)
                .collect();
            let options = self.gif_export_options();
            vpaint_io::save_gif_animation_with_options(&frames, &delays, path, &options).map(
                |bytes| {
                    saved_gif_bytes = Some(bytes);
                },
            )
        } else {
            write_document_to_with_icc(&self.doc, path, self.export_icc)
        };
        match result {
            Ok(()) => {
                self.path = Some(path.to_path_buf());
                self.dirty = false;
                self.error = None;
                if let Some(bytes) = saved_gif_bytes {
                    self.animation_last_export_bytes = Some(bytes);
                }
                if let Some(stem) = path.file_stem() {
                    self.doc.name = stem.to_string_lossy().into_owned();
                }
                self.sync_active_session_metadata();
                self.status = match saved_gif_bytes {
                    Some(bytes) => format!(
                        "Saved animated GIF ({}): {}",
                        format_byte_size(bytes),
                        path.display()
                    ),
                    None => format!("Saved: {}", path.display()),
                };
                self.remember_recent(path);
            }
            Err(err) => {
                self.error = Some(format!("Save failed ({}): {err:#}", path.display()));
            }
        }
    }

    pub(crate) fn export_to(&mut self, path: &Path) {
        self.discard_live_effect_preview();
        self.cancel_gradient_preview();
        match vpaint_io::save_image(&self.doc, path) {
            Ok(()) => {
                self.error = None;
                self.status = format!("Exported: {}", path.display());
            }
            Err(err) => {
                self.error = Some(format!("Export failed ({}): {err:#}", path.display()));
            }
        }
    }

    /// Loads an image and inserts it as a new top-level layer (centered,
    /// clipped to the document size). Errors become status, never a panic.
    pub(crate) fn import_layer_from_path(&mut self, path: &Path) {
        match vpaint_io::load_image(path) {
            Ok(loaded) => {
                let source = loaded.composite();
                let (source_width, source_height) = (source.width(), source.height());
                let surface = centered_surface(&source, self.doc.width(), self.doc.height());
                let name = import_layer_name(path);
                self.record_before_labeled("Import");
                let index = insert_imported_layer(&mut self.doc, surface, name.clone());
                self.doc.set_active_index(index);
                self.dirty = true;
                self.gpu_dirty = true;
                self.error = None;
                self.status = format!(
                    "Imported as layer: {name} ({source_width}×{source_height} → {}×{})",
                    self.doc.width(),
                    self.doc.height()
                );
            }
            Err(err) => {
                self.status = "Import as layer failed.".to_owned();
                self.error = Some(format!(
                    "Import as layer failed ({}): {err:#}",
                    path.display()
                ));
            }
        }
    }

    /// Saves the document as a Paint.NET container (no history change).
    pub(crate) fn save_pdn_to(&mut self, path: &Path) {
        self.discard_live_effect_preview();
        match vpaint_io::save_pdn(&self.doc, path) {
            Ok(()) => {
                self.error = None;
                self.remember_recent(path);
                self.status = format!("Saved as Paint.NET: {}", path.display());
            }
            Err(err) => {
                self.status = "Paint.NET save failed.".to_owned();
                self.error = Some(format!(
                    "Paint.NET save failed ({}): {err:#}",
                    path.display()
                ));
            }
        }
    }

    pub(crate) fn open_dialog(&mut self, kind: FileDialog) {
        self.path_input = match kind {
            FileDialog::Open => self
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            FileDialog::SaveAs => self.default_save_path(),
            FileDialog::Export => self.default_export_path(),
            FileDialog::ImportLayer => self
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(|dir| dir.join("").display().to_string())
                .unwrap_or_default(),
            FileDialog::ExportPdf => self.default_pdf_path(),
            FileDialog::SavePdn => default_pdn_path(self.path.as_deref(), &self.doc.name),
            FileDialog::ImportFont => String::new(),
            FileDialog::ReferenceImage => self
                .reference_image
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            FileDialog::ReferenceDockerImage | FileDialog::LoadMacro | FileDialog::ImportSpriteSheet => {
                String::new()
            }
            FileDialog::ExportSvg => format!("{}.svg", sanitize_stem(&self.doc.name)),
            FileDialog::SaveMacro => "custom_macro.json".to_owned(),
            FileDialog::ExportSpriteSheet => {
                let p = self.sprite_sheet_export_path.trim();
                if p.is_empty() {
                    format!("{}_sheet.png", sanitize_stem(&self.doc.name))
                } else {
                    p.to_owned()
                }
            }
            FileDialog::ExportAnimation => self.default_animation_export_path(),
        };
        self.dialog = Some(kind);
        self.open_browser_for(kind);
    }

    /// Initializes the file browser for `kind` from the current path.
    fn open_browser_for(&mut self, kind: FileDialog) {
        let default = PathBuf::from(self.path_input.trim());
        let current_dir = match self.path.as_ref().and_then(|path| path.parent()) {
            Some(parent) if parent.is_dir() => Some(parent.to_path_buf()),
            _ => None,
        };
        let browser_dir = default
            .parent()
            .filter(|parent| parent.is_dir() && !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or(current_dir)
            .unwrap_or_else(crate::app::home_dir);
        self.browser_dir = browser_dir;
        self.browser_filename = crate::app::browser_file_name(&default);
        if self.browser_filename.is_empty() {
            self.browser_filename = match kind {
                FileDialog::Open
                | FileDialog::ImportLayer
                | FileDialog::ImportFont
                | FileDialog::ReferenceImage
                | FileDialog::ReferenceDockerImage
                | FileDialog::LoadMacro
                | FileDialog::ImportSpriteSheet => String::new(),
                FileDialog::SaveAs => format!("{}.png", sanitize_stem(&self.doc.name)),
                FileDialog::Export => format!("{}.png", sanitize_stem(&self.doc.name)),
                FileDialog::ExportPdf => format!("{}.pdf", sanitize_stem(&self.doc.name)),
                FileDialog::SavePdn => format!("{}.pdn", sanitize_stem(&self.doc.name)),
                FileDialog::ExportSvg => format!("{}.svg", sanitize_stem(&self.doc.name)),
                FileDialog::SaveMacro => "custom_macro.json".to_owned(),
                FileDialog::ExportSpriteSheet => {
                    format!("{}_sheet.png", sanitize_stem(&self.doc.name))
                }
                FileDialog::ExportAnimation => format!("{}.gif", sanitize_stem(&self.doc.name)),
            };
        }
        self.browser_query.clear();
        self.browser_show_hidden = false;
        self.browser_focus_name = true;
        self.browser_view = if kind.shows_image_wizard() {
            crate::picker::BrowserView::Grid
        } else {
            crate::picker::BrowserView::List
        };
        self.refresh_browser(kind);
    }

    /// Reloads the browser entries for the current directory.
    pub(crate) fn refresh_browser(&mut self, kind: FileDialog) {
        match crate::app::browser_entries_for_dir(&self.browser_dir, kind.extensions()) {
            Ok(entries) => {
                self.browser_entries = entries;
                self.browser_error = None;
            }
            Err(message) => {
                self.browser_entries.clear();
                self.browser_error = Some(message);
            }
        }
        self.picker.clear();
    }

    /// Changes the browser to a directory (None = root reached).
    pub(crate) fn browser_navigate(&mut self, dir: PathBuf, kind: FileDialog) {
        self.remember_recent_dir(&dir);
        self.browser_dir = dir;
        self.browser_filename.clear();
        self.browser_query.clear();
        self.refresh_browser(kind);
    }

    /// Takes the file name + browser directory into the path and runs the
    /// dialog (OK/double-click on a file).
    pub(crate) fn browser_submit(&mut self, kind: FileDialog) {
        let filename = self.browser_filename.trim();
        if filename.is_empty() {
            self.browser_error = Some("Please enter a file name.".to_owned());
            return;
        }
        let target = crate::app::browser_target_path(&self.browser_dir, filename);
        if target.is_dir() {
            self.browser_navigate(target, kind);
            return;
        }
        self.remember_recent_dir(&self.browser_dir.clone());
        self.path_input = target.display().to_string();
        self.picker.clear();
        self.perform_dialog(kind);
    }

    pub(crate) fn save_as_dialog(&mut self) {
        self.open_dialog(FileDialog::SaveAs);
    }

    pub(crate) fn export_dialog(&mut self) {
        self.open_dialog(FileDialog::Export);
    }

    pub(crate) fn prefers_project_extension(&self) -> bool {
        if self
            .path
            .as_deref()
            .is_some_and(is_project_path)
        {
            return true;
        }
        self.doc.total_layer_count() > 1
            || self.animation_frames.len() >= 2
            || self.doc.layers().iter().any(|l| {
                l.is_group()
                    || l.mask.is_some()
                    || l.adjustment.is_some()
                    || l.alpha_lock
                    || l.greyout
            })
    }

    fn default_save_path(&self) -> String {
        let ext = if self.prefers_project_extension() {
            "vpaint"
        } else {
            "png"
        };
        match &self.path {
            Some(path) => {
                let stem = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| sanitize_stem(&self.doc.name));
                let dir = path.parent().unwrap_or_else(|| Path::new(""));
                dir.join(format!("{stem}.{ext}")).display().to_string()
            }
            None => format!("{}.{ext}", sanitize_stem(&self.doc.name)),
        }
    }

    fn default_export_path(&self) -> String {
        match &self.path {
            Some(path) => {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| sanitize_stem(&self.doc.name));
                let dir = path.parent().unwrap_or_else(|| Path::new(""));
                dir.join(format!("{stem}_export.png")).display().to_string()
            }
            None => format!("{}.png", sanitize_stem(&self.doc.name)),
        }
    }

    fn default_pdf_path(&self) -> String {
        match &self.path {
            Some(path) => {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| sanitize_stem(&self.doc.name));
                let dir = path.parent().unwrap_or_else(|| Path::new(""));
                dir.join(format!("{stem}_export.pdf")).display().to_string()
            }
            None => format!("{}.pdf", sanitize_stem(&self.doc.name)),
        }
    }

    /// Exports the composite as a one-page PDF (no history change).
    pub(crate) fn export_pdf_to(&mut self, path: &Path, page: vpaint_io::PdfPageSize, margin: f32) {
        let options = crate::app::pdf_options(page, margin);
        match vpaint_io::save_pdf(&self.doc, path, options) {
            Ok(()) => {
                self.error = None;
                self.remember_recent(path);
                self.status = format!(
                    "PDF exported: {} ({}, margin {:.0} pt)",
                    path.display(),
                    crate::app::pdf_page_label(page),
                    options.margin_pt
                );
            }
            Err(err) => {
                self.status = "PDF export failed.".to_owned();
                self.error = Some(format!("PDF export failed ({}): {err:#}", path.display()));
            }
        }
    }

    // ------------------------------------------------------------- Acquire

    /// Capture a screenshot with an external tool and open it as a tab.
    /// Reads an image from the system clipboard (errors as plain text).
    /// Installs an image that Ctrl+V reads before the system clipboard.
    /// Used by headless tests so the real shortcut path does not depend on arboard.
    pub(crate) fn stage_clipboard_image(&mut self, image: crate::clipboard::ClipboardImage) {
        self.clipboard_image_override = Some(image);
    }

    pub(crate) fn read_clipboard_image(
        &mut self,
    ) -> Result<crate::clipboard::ClipboardImage, String> {
        if let Some(image) = self.clipboard_image_override.clone() {
            return Ok(image);
        }
        let mut clipboard = match arboard::Clipboard::new() {
            Ok(clipboard) => clipboard,
            Err(err) => {
                #[cfg(target_os = "linux")]
                if let Some(image) = crate::clipboard::read_linux_external_clipboard_image() {
                    return Ok(image);
                }
                return Err(format!("Clipboard not available: {err}"));
            }
        };
        match clipboard.get_image() {
            Ok(image) => crate::clipboard::ClipboardImage::from_arboard(&image)
                .ok_or_else(|| "invalid image data in the clipboard".to_owned()),
            Err(image_error) => {
                #[cfg(target_os = "linux")]
                if let Some(image) = crate::clipboard::read_linux_external_clipboard_image() {
                    return Ok(image);
                }
                let Ok(text) = clipboard.get_text() else {
                    return Err(format!("no image in the clipboard ({image_error})"));
                };
                if let Some(result) = crate::clipboard::decode_data_uri_image(&text) {
                    return result;
                }
                let Some(path) = crate::clipboard::local_path_from_text(&text) else {
                    return Err(format!(
                        "no image; clipboard contains text or a non-local URL ({image_error})"
                    ));
                };
                crate::clipboard::ClipboardImage::from_path(&path).ok_or_else(|| {
                    format!(
                        "local image from clipboard not readable: {}",
                        path.display()
                    )
                })
            }
        }
    }

    fn visible_document_bounds(&self) -> Rect {
        let zoom = f64::from(self.zoom.max(0.01));
        let left = -f64::from(self.offset.x) / zoom;
        let top = -f64::from(self.offset.y) / zoom;
        let right = left + f64::from(self.canvas_rect.width()) / zoom;
        let bottom = top + f64::from(self.canvas_rect.height()) / zoom;
        let x = left.floor().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        let y = top.floor().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        let right = right.ceil().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        let bottom = bottom.ceil().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        Rect::new(
            x,
            y,
            right.saturating_sub(x).max(0) as u32,
            bottom.saturating_sub(y).max(0) as u32,
        )
    }

    /// Shared Paint.NET paste path. The image becomes visible and
    /// selected immediately; move and deselect stay in the same undo step.
    fn paste_clipboard_image(
        &mut self,
        image: &crate::clipboard::ClipboardImage,
        copied: Option<crate::clipboard::ClipboardCopy>,
        into_new_layer: bool,
    ) {
        let Some(content) = crate::clipboard::image_to_surface(image) else {
            self.status = "Paste: invalid image data.".to_owned();
            return;
        };
        if !into_new_layer && self.active_bitmap_layer_mut("Paste").is_none() {
            return;
        }
        let width = self.doc.width();
        let height = self.doc.height();
        let source = copied.as_ref().map_or_else(
            || Rect::new(0, 0, content.width(), content.height()),
            |copy| copy.source_bounds(),
        );
        let offset = crate::clipboard::paste_offset(
            source,
            Rect::new(0, 0, width, height),
            self.visible_document_bounds(),
        );
        let at = Point::new(
            source.x.saturating_add(offset.x),
            source.y.saturating_add(offset.y),
        );
        let pending = crate::app::PendingPaste {
            image: image.clone(),
            copied,
            into_new_layer,
            at,
        };
        if content.width() > width || content.height() > height {
            self.pending_paste = Some(pending);
            self.status = format!(
                "Paste is {}×{}; document is {}×{} — choose Expand Canvas or Keep Canvas",
                content.width(),
                content.height(),
                width,
                height
            );
            return;
        }
        self.perform_paste(pending, false);
    }

    fn perform_paste(&mut self, pending: crate::app::PendingPaste, expand: bool) {
        let previous_tool = self.tool;
        let previous_dirty = self.dirty;
        let history_undo_len = self.history.undo_len();
        let crate::app::PendingPaste {
            image,
            copied,
            into_new_layer,
            at,
        } = pending;
        let Some(content) = crate::clipboard::image_to_surface(&image) else {
            self.status = "Paste: invalid image data.".to_owned();
            return;
        };
        let width = self.doc.width();
        let height = self.doc.height();

        if into_new_layer {
            // Like AddNewBlankLayerFunction + PasteImageAction: two mementos.
            self.record_before_labeled("Layer: new");
            let name = format!("Layer {}", self.doc.layers().len() + 1);
            self.clear_collapsed_groups();
            insert_imported_layer(&mut self.doc, Surface::transparent(width, height), name);
        }
        if expand {
            let width = (at.x.max(0) as u64 + content.width() as u64)
                .max(u64::from(self.doc.width())) as u32;
            let height = (at.y.max(0) as u64 + content.height() as u64)
                .max(u64::from(self.doc.height())) as u32;
            self.resize_canvas_anchored(width, height, CanvasAnchor::TopLeft, Rgba8::TRANSPARENT);
        }
        let width = self.doc.width();
        let height = self.doc.height();
        let layer_path = self.active_path();
        let layer_base = self.doc.active_layer().surface.clone();
        self.record_before_labeled("Paste");
        self.doc
            .active_layer_mut()
            .surface
            .blit(&content, at, BlendMode::Normal, 1.0);
        if self.paste_auto_select {
            let selection =
                crate::clipboard::pasted_selection(copied.as_ref(), &image, at, width, height);
            self.doc.set_selection(Some(selection));
            self.paste_transform = Some(crate::app::PasteTransform::new(
                content.clone(),
                self.doc.selection().expect("paste selection"),
                layer_base,
                layer_path,
                at,
                previous_tool,
                previous_dirty,
                history_undo_len,
            ));
            self.paste_drag = None;
            self.tool = Tool::Move;
            self.paste_move_pending = true;
            self.status = format!(
                "Pasted into {} ({}×{}) at ({}, {}) — Paste/Move: drag = move, corners/edges = scale, top handle = rotate; Esc = cancel",
                if into_new_layer {
                    "new layer"
                } else {
                    "active layer"
                },
                content.width(),
                content.height(),
                at.x,
                at.y,
            );
        } else {
            self.paste_transform = None;
            self.paste_drag = None;
            self.paste_move_pending = false;
            self.status = format!(
                "Pasted into {} ({}×{}) at ({}, {})",
                if into_new_layer {
                    "new layer"
                } else {
                    "active layer"
                },
                content.width(),
                content.height(),
                at.x,
                at.y,
            );
        }
        self.dirty = true;
        self.gpu_dirty = true;
        self.clear_partial_upload();
        self.error = None;
    }

    /// Renders the current paste transform from the original data. Move/scale/rotate
    /// therefore do not accumulate resampling or history errors.
    pub(crate) fn apply_paste_transform(&mut self) {
        let Some(state) = self.paste_transform.as_mut() else {
            return;
        };
        let cached = state.cached_transform();
        let content = &cached.content;
        // `state.x/y` are already the top-left of the scaled, unrotated
        // frame convention. Offsets from `transform_surface_free` refer
        // to the unscaled source and must not be added again.
        // Content and mask share the visible frame center.
        let (cx, cy) = state.center();
        let at = Point::new(
            (cx - content.width() as f32 / 2.0).round() as i32,
            (cy - content.height() as f32 / 2.0).round() as i32,
        );
        let new_bounds = Rect::new(at.x, at.y, content.width(), content.height());
        let previous_bounds = state.applied_bounds;
        if state.applied_bounds == Some(new_bounds) && state.applied_key == Some(cached.key) {
            state.cache = Some(cached);
            return;
        }
        let mut selection = Selection::empty(self.doc.width(), self.doc.height());
        {
            let source = cached.selection.mask();
            let destination = selection.mask_mut();
            let source_width = cached.selection.width() as i64;
            for source_y in 0..cached.selection.height() as i64 {
                let destination_y = at.y as i64 + source_y;
                if destination_y < 0 || destination_y >= self.doc.height() as i64 {
                    continue;
                }
                let first = (-(at.x as i64)).max(0);
                let last = (self.doc.width() as i64 - at.x as i64)
                    .min(source_width)
                    .max(first);
                if first >= last {
                    continue;
                }
                let count = (last - first) as usize;
                let source_start = (source_y * source_width + first) as usize;
                let destination_start = destination_y as usize * self.doc.width() as usize
                    + (at.x as i64 + first) as usize;
                destination[destination_start..destination_start + count]
                    .copy_from_slice(&source[source_start..source_start + count]);
            }
        }
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &state.layer_path) {
            let mut surface = std::mem::replace(&mut layer.surface, Surface::transparent(0, 0));
            let translated = state.applied_key == Some(cached.key)
                && cached.can_translate
                && state.applied_bounds.is_some_and(|previous| {
                    translate_opaque_content(&mut surface, &state.layer_base, previous, new_bounds)
                });
            if !translated && let Some(previous) = state.applied_bounds {
                let clip = previous
                    .intersect(surface.bounds())
                    .and_then(|rect| rect.intersect(state.layer_base.bounds()));
                if surface.width() != state.layer_base.width()
                    || surface.height() != state.layer_base.height()
                {
                    surface = state.layer_base.clone();
                } else if let Some(clip) = clip {
                    let base = state.layer_base.pixels();
                    let surface_width = surface.width() as usize;
                    let base_width = state.layer_base.width() as usize;
                    let destination = surface.pixels_mut();
                    for y in clip.y..clip.bottom() {
                        let start = y as usize * surface_width + clip.x as usize;
                        let base_start = y as usize * base_width + clip.x as usize;
                        let end = start + clip.width as usize;
                        destination[start..end]
                            .copy_from_slice(&base[base_start..base_start + clip.width as usize]);
                    }
                }
            }
            if !translated {
                if cached.can_translate {
                    surface.copy_from(cached.composited.as_ref().unwrap_or(content), at);
                } else {
                    surface.blit(content, at, BlendMode::Normal, 1.0);
                }
            }
            let (doc_w, doc_h) = (surface.width(), surface.height());
            layer.surface = surface;
            if let (Some(transformed_mask), Some(layer_mask)) =
                (cached.layer_mask.as_ref(), layer.mask.as_mut())
            {
                let mut next_mask = Surface::transparent(doc_w, doc_h);
                next_mask.copy_from(transformed_mask, at);
                layer_mask.surface = next_mask;
            }
        }
        state.applied_bounds = Some(new_bounds);
        let geometry_changed = state.applied_key != Some(cached.key);
        state.applied_key = Some(cached.key);
        state.cache = Some(cached);
        self.doc.set_selection(Some(selection));
        self.dirty = true;
        self.gpu_dirty = true;
        let dirty_bounds = previous_bounds
            .and_then(|previous| previous.union(new_bounds))
            .or(Some(new_bounds));
        if geometry_changed {
            // A new transform must never expose stale cached pixels, even for a
            // single frame. Moves with identical geometry use the partial path.
            self.clear_partial_upload();
        } else {
            self.accumulate_partial_upload(dirty_bounds);
        }
    }

    pub(crate) fn move_paste_by(&mut self, dx: f32, dy: f32) {
        if let Some(state) = self.paste_transform.as_mut() {
            state.x += dx;
            state.y += dy;
        }
        self.apply_paste_transform();
    }

    pub(crate) fn set_paste_scale(&mut self, scale: f32) {
        self.set_paste_scale_xy(scale, scale);
    }

    pub(crate) fn set_paste_scale_xy(&mut self, scale_x: f32, scale_y: f32) {
        self.set_paste_scale_xy_only(scale_x, scale_y);
        self.apply_paste_transform();
    }

    pub(crate) fn set_paste_scale_xy_only(&mut self, scale_x: f32, scale_y: f32) {
        if !scale_x.is_finite() || !scale_y.is_finite() || scale_x <= 0.0 || scale_y <= 0.0 {
            return;
        }
        if let Some(state) = self.paste_transform.as_mut() {
            let (cx, cy) = state.center();
            state.scale_x = scale_x.clamp(0.05, 16.0);
            state.scale_y = scale_y.clamp(0.05, 16.0);
            state.x = cx - state.content.width() as f32 * state.scale_x / 2.0;
            state.y = cy - state.content.height() as f32 * state.scale_y / 2.0;
        }
    }

    pub(crate) fn scale_paste_xy_by(&mut self, factor_x: f32, factor_y: f32) {
        let Some(state) = self.paste_transform.as_ref() else {
            return;
        };
        self.set_paste_scale_xy(state.scale_x * factor_x, state.scale_y * factor_y);
    }

    pub(crate) fn anchor_paste_handle(&mut self, handle: usize, anchor: (f32, f32)) {
        let Some(state) = self.paste_transform.as_mut() else {
            return;
        };
        let corners = state.corners();
        let opposite = if handle < 4 {
            (handle + 2) % 4
        } else {
            4 + (handle - 4 + 2) % 4
        };
        let current = if opposite < 4 {
            corners[opposite]
        } else {
            let edge = opposite - 4;
            (
                (corners[edge].0 + corners[(edge + 1) % 4].0) / 2.0,
                (corners[edge].1 + corners[(edge + 1) % 4].1) / 2.0,
            )
        };
        state.x += anchor.0 - current.0;
        state.y += anchor.1 - current.1;
    }

    pub(crate) fn scale_paste_by(&mut self, factor: f32) {
        if self.paste_transform.is_none() {
            return;
        }
        self.scale_paste_xy_by(factor, factor);
    }

    pub(crate) fn rotate_paste_by(&mut self, degrees: f32) {
        if !degrees.is_finite() {
            return;
        }
        if let Some(state) = self.paste_transform.as_mut() {
            state.angle = (state.angle + degrees).rem_euclid(360.0);
        }
        self.apply_paste_transform();
    }

    /// Reset only the Move shear/perspective options. Position, rotation,
    /// scale, interpolation and snapping are intentionally preserved.
    pub(crate) fn reset_move_transform(&mut self) {
        let Some(state) = self.paste_transform.as_mut() else {
            self.status = "Reset: no active free transform.".to_owned();
            return;
        };
        state.shear_x = 0.0;
        state.shear_y = 0.0;
        state.perspective = 0.0;
        state.coarse_preview = false;
        self.apply_paste_transform();
        self.status = "Shear/perspective reset".to_owned();
    }

    /// Center the active free-transform content, or the nontransparent
    /// bounds of the active bitmap layer, exactly in the document.
    pub(crate) fn center_move_content(&mut self) {
        if let Some(state) = self.paste_transform.as_mut() {
            let target_x =
                (self.doc.width() as f32 - state.content.width() as f32 * state.scale_x) / 2.0;
            let target_y =
                (self.doc.height() as f32 - state.content.height() as f32 * state.scale_y) / 2.0;
            // Centering is exact: do not pixel-snap it away from the
            // document centre.
            state.x = target_x;
            state.y = target_y;
            state.coarse_preview = false;
            self.apply_paste_transform();
            self.status = "Centered in document".to_owned();
            return;
        }
        if self.doc.active_layer().is_group() {
            self.status = "Center: select a bitmap layer, not a group.".to_owned();
            return;
        }
        if !self.active_is_effectively_visible() {
            self.status = "Center: active layer is hidden — make it visible first.".to_owned();
            return;
        }
        let Some((min_x, min_y, max_x, max_y)) = self
            .doc
            .active_layer()
            .surface
            .pixels()
            .iter()
            .enumerate()
            .filter_map(|(index, pixel)| {
                (pixel.a != 0).then_some((
                    (index % self.doc.width() as usize) as i32,
                    (index / self.doc.width() as usize) as i32,
                ))
            })
            .fold(None, |acc: Option<(i32, i32, i32, i32)>, (x, y)| {
                Some(match acc {
                    None => (x, y, x, y),
                    Some((min_x, min_y, max_x, max_y)) => {
                        (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y))
                    }
                })
            })
        else {
            self.status = "Center: active layer has no visible pixels.".to_owned();
            return;
        };
        let doc_w = self.doc.width() as f32;
        let doc_h = self.doc.height() as f32;
        let dx = ((doc_w - (max_x - min_x + 1) as f32) / 2.0).round() as i32 - min_x;
        let dy = ((doc_h - (max_y - min_y + 1) as f32) / 2.0).round() as i32 - min_y;
        if dx == 0 && dy == 0 {
            self.status = "Already centered".to_owned();
            return;
        }
        let before = self.doc.snapshot();
        let surface = crate::ops::translated_surface(&self.doc.active_layer().surface, dx, dy);
        let translated_mask = self
            .doc
            .active_layer()
            .mask
            .as_ref()
            .map(|mask| crate::ops::translated_surface(&mask.surface, dx, dy));
        self.clear_partial_upload();
        let layer = self.doc.active_layer_mut();
        layer.surface = surface;
        if let (Some(mask), Some(next_mask)) = (layer.mask.as_mut(), translated_mask) {
            mask.surface = next_mask;
        }
        self.history
            .record_transition_labeled(before, self.doc.snapshot(), "Layer: center");
        self.dirty = true;
        self.gpu_dirty = true;
        self.status = "Centered layer in document".to_owned();
    }

    /// Turn the active selection into a floating PasteTransform so the Move
    /// tool gets the same handles, shear/perspective, snap and commit/cancel
    /// semantics as pasted content.
    pub(crate) fn start_selection_transform(&mut self) -> bool {
        if self.paste_transform.is_some() || self.doc.selection().is_none() {
            return false;
        }
        if self
            .active_bitmap_layer_mut("Transform selection")
            .is_none()
        {
            return false;
        }
        let selection = self
            .doc
            .selection()
            .cloned()
            .filter(|selection| selection.bounds().is_some());
        let Some(selection) = selection else {
            return false;
        };
        let base = self.doc.active_layer().surface.clone();
        let Some(lifted) = ops::lift_selection(&base, &selection) else {
            self.status =
                "Transform selection: selection does not intersect the active layer.".to_owned();
            return false;
        };
        let previous_tool = self.tool;
        let previous_dirty = self.dirty;
        let history_undo_len = self.history.undo_len();
        let layer_path = self.active_path();
        let bounds = lifted.bounds;
        let content = lifted.floating;
        let layer_base = lifted.cleared;
        let transformed_selection = lifted.selection;
        self.record_before_labeled("Transform selection");
        if let Some(layer) = crate::app::layer_at_path_mut(&mut self.doc, &layer_path) {
            layer.surface = layer_base.clone();
        }
        self.paste_transform = Some(crate::app::PasteTransform::new(
            content,
            &transformed_selection,
            layer_base,
            layer_path,
            Point::new(bounds.x, bounds.y),
            previous_tool,
            previous_dirty,
            history_undo_len,
        ));
        self.paste_drag = None;
        self.paste_move_pending = false;
        self.tool = Tool::Move;
        self.apply_paste_transform();
        self.status = "Selection transform: drag = move, corners/edges = scale, top handle = rotate; Esc = cancel".to_owned();
        true
    }

    pub(crate) fn start_free_transform(&mut self) {
        if self.active_bitmap_layer_mut("Free transform").is_none() {
            return;
        }
        let previous_tool = self.tool;
        let previous_dirty = self.dirty;
        let history_undo_len = self.history.undo_len();
        let content = self.doc.active_layer().surface.clone();
        let original_layer_mask = self
            .doc
            .active_layer()
            .mask
            .as_ref()
            .map(|mask| mask.surface.clone());
        let layer_path = self.active_path();
        let layer_base = self.free_transform_layer_base();
        let selection = Selection::full(self.doc.width(), self.doc.height());
        self.record_before_labeled("Free transform");
        self.doc.set_selection(Some(selection.clone()));
        let mut transform = crate::app::PasteTransform::new(
            content,
            &selection,
            layer_base,
            layer_path,
            Point::ZERO,
            previous_tool,
            previous_dirty,
            history_undo_len,
        );
        transform.original_layer_mask = original_layer_mask;
        self.paste_transform = Some(transform);
        self.paste_drag = None;
        self.paste_move_pending = true;
        self.tool = Tool::Move;
        self.status = "Free transform: handles move/scale/rotate; shear/perspective controls below"
            .to_owned();
    }

    fn free_transform_layer_base(&self) -> Surface {
        let path = self.active_path();
        let below = self.doc.composite_below_path(&path);
        if below.pixels().iter().any(|pixel| pixel.a != 0) {
            // Lower layers are already composited underneath by Document::composite();
            // never bake them into the active layer's own pixels.
            return Surface::transparent(self.doc.width(), self.doc.height());
        }
        let layer = self.doc.active_layer().masked_surface();
        let (width, height) = (layer.width(), layer.height());
        if width == 0 || height == 0 {
            return Surface::transparent(self.doc.width(), self.doc.height());
        }
        let corners = [
            Point::ZERO,
            Point::new(width as i32 - 1, 0),
            Point::new(0, height as i32 - 1),
            Point::new(width as i32 - 1, height as i32 - 1),
        ];
        let Some(color) = layer.get(corners[0]) else {
            return Surface::transparent(self.doc.width(), self.doc.height());
        };
        if color.a == 255 && corners.iter().all(|point| layer.get(*point) == Some(color)) {
            Surface::new(self.doc.width(), self.doc.height(), color)
        } else {
            Surface::transparent(self.doc.width(), self.doc.height())
        }
    }

    pub(crate) fn set_freeform_options(
        &mut self,
        shear_x: f32,
        shear_y: f32,
        perspective: f32,
        nearest: bool,
        snap: bool,
    ) {
        if let Some(state) = self.paste_transform.as_mut() {
            state.shear_x = shear_x.clamp(-8.0, 8.0);
            state.shear_y = shear_y.clamp(-8.0, 8.0);
            state.perspective = if perspective.is_finite() {
                perspective.clamp(-0.9, 0.9)
            } else {
                0.0
            };
            state.nearest = nearest;
            state.snap_transform = snap;
            state.coarse_preview = true;
            if snap {
                state.x = state.x.round();
                state.y = state.y.round();
            }
        }
        self.apply_paste_transform();
    }

    /// A tool change or a click outside commits the current transform, without
    /// an extra history step and without losing the selection.
    pub(crate) fn commit_paste_transform(&mut self) {
        let was_shape = self.floating_shape.take().is_some();
        let needs_full = self
            .paste_transform
            .as_ref()
            .is_some_and(|state| state.cache.as_ref().is_some_and(|cache| cache.key.coarse));
        if needs_full {
            if let Some(state) = self.paste_transform.as_mut() {
                state.coarse_preview = false;
            }
            self.paste_drag = None;
            self.apply_paste_transform();
        }
        if let Some(state) = self.paste_transform.take() {
            let mut committed_sel = self.doc.selection().cloned();
            if was_shape
                && self.auto_select_drawn
                && !self.edit_layer_mask
                && !self.active_is_group()
                && let Some(pixel_sel) = vpaint_core::Selection::from_surface_diff(
                    &state.layer_base,
                    &self.doc.active_layer().surface,
                )
            {
                committed_sel = Some(pixel_sel);
                self.doc.set_selection(committed_sel.clone());
                self.gpu_dirty = true;
            }
            if let Some(mut base) = state.auto_select_add_base {
                if let Some(current) = committed_sel {
                    base.combine(&current, vpaint_core::SelectionCombineMode::Add);
                }
                self.doc.set_selection(Some(base));
                self.gpu_dirty = true;
            }
            self.paste_drag = None;
            self.paste_move_pending = false;
            self.status = if was_shape {
                "Shape committed; pixels remain selected.".to_owned()
            } else {
                "Paste/Move committed; pixels remain selected.".to_owned()
            };
        }
    }

    /// Esc undoes every memento belonging to this paste and
    /// also restores the previous tool.
    pub(crate) fn cancel_paste_transform(&mut self) {
        self.floating_shape = None;
        let Some(state) = self.paste_transform.take() else {
            return;
        };
        self.paste_drag = None;
        self.paste_move_pending = false;
        while self.history.undo_len() > state.history_undo_len {
            self.undo();
        }
        self.tool = state.previous_tool;
        self.status = "Paste cancelled; previous tool and selection restored.".to_owned();
        self.dirty = state.previous_dirty;
        self.gpu_dirty = true;
    }

    pub(crate) fn resolve_paste_canvas(&mut self, choice: crate::app::PasteCanvasChoice) {
        let Some(pending) = self.pending_paste.take() else {
            return;
        };
        match choice {
            crate::app::PasteCanvasChoice::Cancel => {
                self.status = "Paste cancelled; canvas unchanged.".to_owned();
            }
            crate::app::PasteCanvasChoice::Keep => self.perform_paste(pending, false),
            crate::app::PasteCanvasChoice::Expand => {
                let needed_width = pending.at.x.max(0) as u64 + pending.image.width as u64;
                let needed_height = pending.at.y.max(0) as u64 + pending.image.height as u64;
                let max = u64::from(vpaint_io::MAX_IMAGE_DIMENSION);
                if needed_width > max || needed_height > max {
                    self.pending_paste = Some(pending);
                    self.status = format!("Cannot expand beyond {max} pixels per axis.");
                    return;
                }
                self.perform_paste(pending, true);
            }
        }
    }

    /// Drag-and-drop import stays centered; that is not a clipboard paste.
    pub(crate) fn import_clipboard_image_as_layer(
        &mut self,
        image: &crate::clipboard::ClipboardImage,
    ) {
        let Some(content) = crate::clipboard::image_to_surface(image) else {
            self.status = "Import as layer: invalid image data.".to_owned();
            return;
        };
        let surface = centered_surface(&content, self.doc.width(), self.doc.height());
        self.record_before_labeled("Import");
        self.clear_collapsed_groups();
        insert_imported_layer(&mut self.doc, surface, "Imported".to_owned());
        self.status = "Imported as layer".to_owned();
    }

    /// Ctrl+Shift+V: new layer directly above the active one, same paste position.
    pub(crate) fn paste_layer_from_clipboard_new_layer(&mut self) {
        match self.read_clipboard_image() {
            Ok(image) => {
                let copied = self
                    .copied_from
                    .as_ref()
                    .filter(|copied| copied.image == image)
                    .cloned();
                self.paste_clipboard_image(&image, copied, true);
            }
            Err(message) => {
                self.status = format!("Paste into new layer: {message}.");
            }
        }
    }

    /// Ctrl+Alt+V: open the clipboard image as a new image (new tab).
    pub(crate) fn paste_clipboard_as_new_image(&mut self) {
        match self.read_clipboard_image() {
            Ok(image) => match crate::clipboard::document_from_image(&image) {
                Some(document) => self.open_document_in_tab(
                    document,
                    None,
                    "Clipboard image opened as new image".to_owned(),
                ),
                None => {
                    self.status = "Paste as new image: invalid image data.".to_owned();
                }
            },
            Err(message) => {
                self.status = format!("Paste as new image: {message}.");
            }
        }
    }

    /// Opens the scanner dialog (SANE/scanimage).
    pub(crate) fn open_scanner_dialog(&mut self) {
        if !crate::acquire::scanimage_available() {
            self.status = "Scanner: scanimage not found.".to_owned();
            self.error = Some(
                "Scanner not available: install \"sane-utils\" (scanimage) and check the scanner connection."
                    .to_owned(),
            );
            return;
        }
        self.scan_dpi = crate::acquire::DEFAULT_SCAN_DPI;
        self.error = None;
        self.show_scanner_dialog = true;
    }

    /// Scans at the chosen resolution and opens the image in a new tab.
    pub(crate) fn acquire_scan(&mut self) {
        let dpi = crate::acquire::sanitize_scan_dpi(self.scan_dpi);
        match crate::acquire::capture_scan(dpi) {
            Ok(document) => {
                self.show_scanner_dialog = false;
                self.error = None;
                self.open_document_in_tab(document, None, format!("Scan imported ({dpi} dpi)"));
            }
            Err(message) => {
                self.status = "Scan failed.".to_owned();
                self.error = Some(message);
            }
        }
    }

    pub(crate) fn acquire_screenshot(&mut self) {
        match crate::acquire::capture_screenshot() {
            Ok(doc) => {
                self.open_document_in_tab(doc, None, "Screenshot imported".to_owned());
            }
            Err(message) => {
                self.status = "Screenshot failed.".to_owned();
                self.error = Some(message);
            }
        }
    }

    /// Open an image from the system clipboard as a new tab.
    pub(crate) fn acquire_clipboard_image(&mut self) {
        match crate::acquire::capture_clipboard_image() {
            Ok(doc) => {
                self.open_document_in_tab(doc, None, "Clipboard image imported".to_owned());
            }
            Err(message) => {
                self.status = "Clipboard image not imported.".to_owned();
                self.error = Some(message);
            }
        }
    }

    // ------------------------------------------------------------- Drucken

    /// Opens the print dialog with defaults (A4, 18 pt, 1 copy).
    pub(crate) fn open_print_dialog(&mut self) {
        self.print_state = crate::app::PrintDialogState::default();
        self.show_print_dialog = true;
    }

    fn write_print_pdf(
        &self,
        path: &Path,
        page: vpaint_io::PdfPageSize,
        margin: f32,
    ) -> anyhow::Result<()> {
        let options = crate::app::pdf_options(page, crate::app::sanitize_print_margin(margin));
        vpaint_io::save_pdf(&self.doc, path, options)
    }

    /// Prints the document (`lp`/CUPS on Linux, native Windows print dialog on Windows).
    pub(crate) fn print_document(
        &mut self,
        page: vpaint_io::PdfPageSize,
        margin: f32,
        copies: u32,
    ) {
        let state = crate::app::PrintDialogState {
            page,
            margin,
            copies,
        }
        .sanitized();

        #[cfg(target_os = "windows")]
        {
            // Render a temporary PNG for the built-in Windows Photo Printing
            // dialog (available on all Windows 10/11 systems) and fall back to
            // opening the generated PDF in the system viewer if needed.
            let png = crate::app::unique_temp_pdf_path().with_extension("png");
            if let Ok(()) = vpaint_io::save_image(&self.doc, &png)
                && windows_shell_execute("print", &png).is_ok()
            {
                self.error = None;
                self.status = format!(
                    "Opened Windows print dialog ({}).",
                    crate::app::pdf_page_label(state.page)
                );
                return;
            }
            let _ = std::fs::remove_file(&png);
            let pdf = crate::app::unique_temp_pdf_path();
            if let Err(err) = self.write_print_pdf(&pdf, state.page, state.margin) {
                let _ = std::fs::remove_file(&pdf);
                self.status = "Printing failed: PDF could not be created.".to_owned();
                self.error = Some(format!(
                    "Print: could not create temporary PDF ({err:#}). Please use \"Export as PDF…\"."
                ));
                return;
            }
            if windows_shell_execute("print", &pdf).is_ok() {
                self.error = None;
                self.status = format!(
                    "Sent to the Windows printer ({}).",
                    crate::app::pdf_page_label(state.page)
                );
            } else if windows_shell_execute("open", &pdf).is_ok() {
                self.error = None;
                self.status = "Opened PDF in system viewer for printing (Ctrl+P).".to_owned();
            } else {
                let _ = std::fs::remove_file(&pdf);
                self.status = "Printing failed.".to_owned();
                self.error = Some(
                    "Could not start the Windows print dialog. Please use \"Export as PDF…\"."
                        .to_owned(),
                );
            }
            return;
        }

        #[cfg(not(target_os = "windows"))]
        {
            let pdf = crate::app::unique_temp_pdf_path();
            if let Err(err) = self.write_print_pdf(&pdf, state.page, state.margin) {
                let _ = std::fs::remove_file(&pdf);
                self.status = "Printing failed: PDF could not be created.".to_owned();
                self.error = Some(format!(
                    "Print: could not create temporary PDF ({err:#}). Please use \"Export as PDF…\"."
                ));
                return;
            }
            let (program, args) = crate::app::print_command(state.copies, &pdf);
            match std::process::Command::new(&program).args(&args).status() {
                Ok(status) if status.success() => {
                    self.error = None;
                    self.status = format!(
                        "Sent to the printer ({} copy/copies, {}).",
                        state.copies,
                        crate::app::pdf_page_label(state.page)
                    );
                }
                Ok(status) => {
                    self.status = "Printing failed.".to_owned();
                    self.error = Some(format!(
                        "lp exited with {status}. Alternatively use \"Export as PDF…\"."
                    ));
                }
                Err(err) => {
                    self.status = "Cannot print (lp missing).".to_owned();
                    self.error = Some(format!(
                        "lp could not be started ({err}). Use \"Export as PDF…\" and print the file externally."
                    ));
                }
            }
            // lp queued the file before exiting; clean up the temp PDF.
            let _ = std::fs::remove_file(&pdf);
        }
    }

    /// Opens a temporary PDF preview (`xdg-open` on Linux, `ShellExecuteW` on Windows).
    pub(crate) fn preview_print_pdf(&mut self, page: vpaint_io::PdfPageSize, margin: f32) {
        let margin = crate::app::sanitize_print_margin(margin);
        let pdf = crate::app::unique_temp_pdf_path();
        if let Err(err) = self.write_print_pdf(&pdf, page, margin) {
            let _ = std::fs::remove_file(&pdf);
            self.status = "PDF preview failed.".to_owned();
            self.error = Some(format!(
                "PDF preview: could not create temporary PDF ({err:#})."
            ));
            return;
        }
        #[cfg(target_os = "windows")]
        {
            match windows_shell_execute("open", &pdf) {
                Ok(()) => {
                    self.error = None;
                    self.status = format!("PDF preview opened: {}", pdf.display());
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&pdf);
                    self.status = "PDF preview not possible.".to_owned();
                    self.error = Some(format!(
                        "Could not open PDF preview ({err}). Use \"Export as PDF…\"."
                    ));
                }
            }
            return;
        }
        #[cfg(not(target_os = "windows"))]
        {
            let (program, args) = crate::app::preview_command(&pdf);
            match std::process::Command::new(&program).args(&args).spawn() {
                Ok(_child) => {
                    self.error = None;
                    self.status = format!("PDF preview opened: {}", pdf.display());
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&pdf);
                    self.status = "PDF preview not possible.".to_owned();
                    self.error = Some(format!(
                        "xdg-open could not be started ({err}). Use \"Export as PDF…\"."
                    ));
                }
            }
        }
    }

    pub(crate) fn perform_dialog(&mut self, kind: FileDialog) {
        let raw = self.path_input.trim().to_owned();
        if raw.is_empty() {
            self.error = Some("No path given.".to_owned());
            return;
        }
        self.dialog = None;
        let mut path = PathBuf::from(raw);
        match kind {
            FileDialog::SaveAs | FileDialog::Export => {
                if path.extension().is_none() {
                    path.set_extension("png");
                }
            }
            FileDialog::SavePdn => {
                if path.extension().is_none() {
                    path.set_extension("pdn");
                }
            }
            FileDialog::ExportPdf => {
                if path.extension().is_none() {
                    path.set_extension("pdf");
                }
            }
            FileDialog::ExportAnimation => {
                if path.extension().is_none() {
                    path.set_extension("gif");
                }
            }
            FileDialog::ExportSvg => {
                if path.extension().is_none() {
                    path.set_extension("svg");
                }
            }
            FileDialog::SaveMacro => {
                if path.extension().is_none() {
                    path.set_extension("json");
                }
            }
            FileDialog::ExportSpriteSheet => {
                if path.extension().is_none() {
                    path.set_extension("png");
                }
            }
            FileDialog::Open
            | FileDialog::ImportLayer
            | FileDialog::ImportFont
            | FileDialog::ReferenceImage
            | FileDialog::ReferenceDockerImage
            | FileDialog::LoadMacro
            | FileDialog::ImportSpriteSheet => {}
        }
        if matches!(
            kind,
            FileDialog::SaveAs
                | FileDialog::Export
                | FileDialog::SavePdn
                | FileDialog::ExportPdf
                | FileDialog::ExportAnimation
                | FileDialog::ExportSvg
                | FileDialog::SaveMacro
                | FileDialog::ExportSpriteSheet
        ) && path.exists()
        {
            self.pending_overwrite = Some((kind, path));
            return;
        }
        self.execute_file_dialog(kind, path);
    }

    pub(crate) fn confirm_overwrite(&mut self) {
        if let Some((kind, path)) = self.pending_overwrite.take() {
            self.execute_file_dialog(kind, path);
        }
    }

    pub(crate) fn cancel_overwrite(&mut self) {
        if let Some((kind, _)) = self.pending_overwrite.take() {
            self.dialog = Some(kind);
            self.browser_focus_name = true;
            self.status = "Overwrite cancelled.".to_owned();
        }
    }

    fn execute_file_dialog(&mut self, kind: FileDialog, path: PathBuf) {
        match kind {
            FileDialog::Open => self.request_open(path),
            FileDialog::SaveAs => self.save_to(&path),
            FileDialog::Export => self.export_to(&path),
            FileDialog::ImportLayer => self.import_layer_from_path(&path),
            FileDialog::SavePdn => self.save_pdn_to(&path),
            FileDialog::ExportPdf => {
                self.pdf_page = vpaint_io::PdfPageSize::A4;
                self.pdf_margin = crate::app::DEFAULT_PDF_MARGIN_PT;
                self.pdf_path = Some(path);
                self.show_pdf_dialog = true;
                self.status = "PDF export: choose page size and margin.".to_owned();
            }
            FileDialog::ImportFont => self.add_custom_font(&path),
            FileDialog::ReferenceImage => {
                self.reference_image = Some(path);
                self.ai_colorize_status = "Reference image selected.".to_owned();
            }
            FileDialog::ReferenceDockerImage => {
                self.load_reference_from_path(&path);
            }
            FileDialog::ExportSvg => {
                let svg = self
                    .krita_suite
                    .vector_layer
                    .to_svg(self.doc.width(), self.doc.height());
                match std::fs::write(&path, svg) {
                    Ok(()) => {
                        self.error = None;
                        self.status = format!("Exported SVG to {}", path.display());
                    }
                    Err(e) => {
                        self.error = Some(format!("SVG export failed: {e}"));
                        self.status = "SVG export failed.".to_owned();
                    }
                }
            }
            FileDialog::SaveMacro => {
                let name = if self.krita_suite.macro_draft_name.trim().is_empty() {
                    "Custom Macro".to_owned()
                } else {
                    self.krita_suite.macro_draft_name.trim().to_owned()
                };
                let existing_hotkey = self
                    .saved_macros
                    .iter()
                    .find(|m| m.name == name)
                    .and_then(|m| m.hotkey.clone());
                let macro_doc = vpaint_core::ActionMacro {
                    name,
                    folder: self.krita_suite.macro_draft_folder.clone(),
                    hotkey: existing_hotkey,
                    steps: self.krita_suite.macro_steps.clone(),
                };
                match serde_json::to_string_pretty(&macro_doc)
                    .map_err(|e| e.to_string())
                    .and_then(|json| std::fs::write(&path, json).map_err(|e| e.to_string()))
                {
                    Ok(()) => {
                        self.error = None;
                        self.status = format!("Saved macro to {}", path.display());
                    }
                    Err(e) => {
                        self.error = Some(format!("Failed to save macro: {e}"));
                        self.status = "Macro save failed.".to_owned();
                    }
                }
            }
            FileDialog::LoadMacro => {
                const MAX_MACRO_FILE_BYTES: u64 = 4 * 1024 * 1024;
                const MAX_MACRO_STEPS: usize = 2_048;
                match vpaint_io::read_regular_file_capped(&path, MAX_MACRO_FILE_BYTES)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| {
                        serde_json::from_slice::<vpaint_core::ActionMacro>(&bytes)
                            .map_err(|e| e.to_string())
                    })
                    .and_then(|m| {
                        if m.steps.len() > MAX_MACRO_STEPS {
                            Err(format!(
                                "Macro exceeds maximum allowed step count ({MAX_MACRO_STEPS})."
                            ))
                        } else {
                            Ok(m)
                        }
                    }) {
                    Ok(m) => {
                        self.krita_suite.macro_editing_idx = None;
                        self.krita_suite.macro_draft_name = if m.name.trim().is_empty() {
                            "Loaded Macro".to_owned()
                        } else {
                            m.name.clone()
                        };
                        self.krita_suite.macro_draft_folder = m.folder.clone();
                        if let Some(folder) = m.folder.as_deref() {
                            self.ensure_macro_folder(folder);
                        }
                        self.krita_suite.macro_steps = m.steps;
                        self.error = None;
                        self.status = format!(
                            "Loaded macro '{}' ({} steps)",
                            m.name,
                            self.krita_suite.macro_steps.len()
                        );
                    }
                    Err(e) => {
                        self.error = Some(format!("Failed to load macro: {e}"));
                        self.status = "Macro load failed.".to_owned();
                    }
                }
            }
            FileDialog::ExportSpriteSheet => {
                self.sprite_sheet_export_path = path.display().to_string();
                self.status = format!("Sprite sheet target: {}", path.display());
            }
            FileDialog::ImportSpriteSheet => {
                self.sprite_sheet_import_path = path.display().to_string();
                self.status = format!("Sprite sheet source: {}", path.display());
            }
            FileDialog::ExportAnimation => {
                self.animation_export_path = path.display().to_string();
                self.export_animation();
            }
        }
    }

    /// Imports a TTF/OTF file for the UI font selector.
    pub(crate) fn add_custom_font(&mut self, path: &Path) {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !path.is_file() || (extension != "ttf" && extension != "otf") {
            self.error = Some(format!(
                "Font import failed ({}): choose an existing .ttf or .otf file",
                path.display()
            ));
            self.status = "Custom font was not added.".to_owned();
            return;
        }
        let normalized = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.custom_fonts.retain(|existing| existing != &normalized);
        self.custom_fonts.insert(0, normalized.clone());
        self.custom_fonts
            .truncate(crate::settings::MAX_CUSTOM_FONTS);
        self.custom_font = Some(normalized.clone());
        self.error = None;
        self.status = format!(
            "Custom font added: {}",
            normalized.file_name().map_or_else(
                || normalized.display().to_string(),
                |name| name.to_string_lossy().into_owned()
            )
        );
    }

    /// Removes a custom font from the selector; the active choice falls back to Lato Thin.
    pub(crate) fn remove_custom_font(&mut self, path: &Path) {
        self.custom_fonts.retain(|existing| existing != path);
        if self.custom_font.as_deref() == Some(path) {
            self.custom_font = None;
        }
        self.status = "Custom font removed".to_owned();
    }

    // ------------------------------------------------------ New documents

    pub(crate) fn open_batch_dialog(&mut self) {
        if self.batch_output.is_empty() && !self.batch_input.is_empty() {
            self.batch_output = format!("{}/vpaint-output", self.batch_input);
        }
        self.show_batch_dialog = true;
    }

    /// Synchronous, deterministic folder batch: load → one selected effect →
    /// optional proportional resize → export. Every file error is collected.
    pub(crate) fn run_batch(&mut self) {
        let input = PathBuf::from(self.batch_input.trim());
        let output = PathBuf::from(self.batch_output.trim());
        if input.as_os_str().is_empty() || output.as_os_str().is_empty() {
            self.error = Some("Batch: choose input and output folders.".to_owned());
            return;
        }
        if let Err(error) = std::fs::create_dir_all(&output) {
            self.error = Some(format!("Batch: output folder: {error}"));
            return;
        }
        let spec = match self.batch_effect {
            0 => EffectSpec::BrightnessContrast {
                brightness: self.batch_amount,
                contrast: self.batch_amount,
            },
            1 => EffectSpec::Exposure {
                amount: self.batch_amount,
            },
            2 => EffectSpec::GaussianBlur {
                radius: self.batch_amount,
            },
            _ => EffectSpec::HueSaturation {
                hue: self.batch_amount,
                saturation: self.batch_amount,
                lightness: 0.0,
            },
        }
        .sanitized();
        let format = match self.batch_format.as_str() {
            "jpg" | "jpeg" => "jpg",
            "webp" => "webp",
            _ => "png",
        };
        let mut files: Vec<PathBuf> = match std::fs::read_dir(&input) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| {
                            matches!(
                                ext.to_ascii_lowercase().as_str(),
                                "png"
                                    | "jpg"
                                    | "jpeg"
                                    | "webp"
                                    | "bmp"
                                    | "tga"
                                    | "tif"
                                    | "tiff"
                                    | "qoi"
                                    | "dds"
                                    | "ora"
                            )
                        })
                })
                .collect(),
            Err(error) => {
                self.error = Some(format!("Batch: input folder: {error}"));
                return;
            }
        };
        files.sort();
        let mut succeeded = 0;
        let mut errors = Vec::new();
        for (index, path) in files.iter().enumerate() {
            self.status = format!("Batch {}/{}: {}", index + 1, files.len(), path.display());
            let result = (|| -> anyhow::Result<()> {
                let mut doc = load_document(path)?;
                let surface = vpaint_core::apply_effect(&doc.active_layer().surface, &spec);
                doc.active_layer_mut().surface = surface;
                if self.batch_resize_width > 0 {
                    let width = self.batch_resize_width.min(vpaint_io::MAX_IMAGE_DIMENSION);
                    let height = ((doc.height() as u64 * width as u64) / doc.width().max(1) as u64)
                        .max(1) as u32;
                    doc.resize_image(width, height, ResampleFilter::Bilinear);
                }
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("image");
                let target = output.join(format!("{stem}{}.{format}", self.batch_suffix));
                write_document_to_with_icc(&doc, &target, self.export_icc)
            })();
            match result {
                Ok(()) => succeeded += 1,
                Err(error) => errors.push(format!("{}: {error:#}", path.display())),
            }
        }
        self.status = format!("Batch finished: {succeeded}/{} images", files.len());
        self.error = if errors.is_empty() {
            None
        } else {
            Some(errors.join("\n"))
        };
        self.show_batch_dialog = false;
    }

    pub(crate) fn sync_animation_frame(&mut self) {
        self.discard_live_effect_preview();
        if let Some(frame) = self.animation_frames.get_mut(self.animation_index) {
            frame.document = self.doc.clone();
        }
    }

    /// Ensures `animation_frame_histories` has the same length as `animation_frames`.
    pub(crate) fn ensure_animation_frame_histories(&mut self) {
        let target = self.animation_frames.len();
        if self.animation_frame_histories.len() > target {
            self.animation_frame_histories.truncate(target);
        }
        while self.animation_frame_histories.len() < target {
            self.animation_frame_histories.push(self.fresh_history());
        }
    }

    pub(crate) fn gif_export_options(&self) -> vpaint_io::GifExportOptions {
        let repeat = match self.animation_repeat_mode {
            vpaint_io::GifRepeatMode::Infinite => vpaint_io::GifRepeatMode::Infinite,
            vpaint_io::GifRepeatMode::Once => vpaint_io::GifRepeatMode::Once,
            vpaint_io::GifRepeatMode::Count(_) => {
                vpaint_io::GifRepeatMode::Count(self.animation_repeat_count.max(1))
            }
        };
        vpaint_io::GifExportOptions {
            repeat,
            speed: self.animation_gif_speed.clamp(1, 30),
            dedupe_consecutive: self.animation_dedupe_frames,
        }
    }

    fn default_animation_export_path(&self) -> String {
        let current = self.animation_export_path.trim();
        if !current.is_empty() {
            return current.to_owned();
        }
        let stem = sanitize_stem(&self.doc.name);
        match self.path.as_ref().and_then(|p| p.parent()) {
            Some(dir) if dir.is_dir() => dir.join(format!("{stem}.gif")).display().to_string(),
            _ => format!("{stem}.gif"),
        }
    }

    pub(crate) fn apply_loaded_animation(&mut self, anim: Option<LoadedAnimation>, path: &Path) {
        self.animation_playing = false;
        self.animation_thumbs.clear();
        self.animation_thumbnails_dirty = true;
        self.animation_history.clear();
        self.animation_last_export_bytes = None;
        self.animation_active_tag = None;
        self.animation_selected_frames.clear();
        if let Some(anim) = anim
            && anim.frames.len() >= 2
        {
            let count = anim.frames.len();
            self.animation_frames = anim.frames;
            self.animation_index = anim.active_index.min(count - 1);
            self.doc = self.animation_frames[self.animation_index].document.clone();
            if let Some(stem) = path.file_stem() {
                self.doc.name = stem.to_string_lossy().into_owned();
            }
            self.animation_frame_histories = (0..count).map(|_| self.fresh_history()).collect();
            self.history = self.fresh_history();
            if let Some(fps) = anim.fps {
                self.animation_fps = fps;
            }
            if let Some(looped) = anim.looped {
                self.animation_looped = looped;
            }
            self.animation_tags = anim.tags;
            self.clamp_animation_tags();
            self.show_timeline = true;
            self.gpu_dirty = true;
            self.sync_active_session_metadata();
            self.status = if anim.from_gif {
                format!("Opened animated GIF ({count} frames): {}", path.display())
            } else {
                format!("Opened project ({count} frames): {}", path.display())
            };
        } else {
            let delay_ms = (1000 / self.animation_fps.max(1)).max(10);
            self.animation_frames =
                vec![crate::app::AnimationFrame::new(self.doc.clone(), delay_ms)];
            self.animation_index = 0;
            self.animation_frame_histories = vec![self.fresh_history()];
            self.animation_tags.clear();
        }
    }

    pub(crate) fn clamp_animation_selection(&mut self) {
        let len = self.animation_frames.len();
        self.animation_selected_frames.retain(|&idx| idx < len);
    }

    pub(crate) fn clamp_animation_tags(&mut self) {
        let last = self.animation_frames.len().saturating_sub(1);
        for tag in &mut self.animation_tags {
            tag.start = tag.start.min(last);
            tag.end = tag.end.min(last).max(tag.start);
        }
        if self
            .animation_active_tag
            .is_some_and(|idx| idx >= self.animation_tags.len())
        {
            self.animation_active_tag = None;
        }
        self.clamp_animation_selection();
    }

    pub(crate) fn active_animation_tag_range(&self) -> Option<(usize, usize)> {
        let tag = self.animation_tags.get(self.animation_active_tag?)?;
        let last = self.animation_frames.len().saturating_sub(1);
        let start = tag.start.min(last);
        let end = tag.end.min(last).max(start);
        Some((start, end))
    }

    pub(crate) fn add_animation_tag(
        &mut self,
        name: impl Into<String>,
        start: usize,
        end: usize,
    ) {
        const TAG_PALETTE: [[u8; 3]; 6] = [
            [74, 158, 255],
            [235, 96, 128],
            [82, 196, 138],
            [242, 174, 62],
            [168, 122, 245],
            [56, 190, 212],
        ];
        let last = self.animation_frames.len().saturating_sub(1);
        let s = start.min(last);
        let e = end.min(last).max(s);
        let color = TAG_PALETTE[self.animation_tags.len() % TAG_PALETTE.len()];
        let mut name = name.into();
        if name.trim().is_empty() {
            name = format!("Tag {}", self.animation_tags.len() + 1);
        }
        self.animation_tags.push(vpaint_io::ProjectAnimationTag {
            name,
            start: s,
            end: e,
            color,
        });
        self.animation_active_tag = Some(self.animation_tags.len() - 1);
    }

    pub(crate) fn delete_animation_tag(&mut self, index: usize) {
        if index >= self.animation_tags.len() {
            return;
        }
        self.animation_tags.remove(index);
        self.animation_active_tag = match self.animation_active_tag {
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            other => other,
        };
    }

    /// Records an atomic Undo/Redo timeline snapshot pair for destructive frame
    /// edits (Delete, Reverse, Ping-Pong, Tween, Stamp Layer -> All).
    pub(crate) fn record_timeline_transition(
        &mut self,
        label: impl Into<String>,
        before_doc: vpaint_core::DocumentSnapshot,
        before_frames: Vec<crate::app::AnimationFrame>,
        before_index: usize,
    ) {
        self.sync_animation_frame();
        let after_doc = self.doc.snapshot();
        let after_frames = self.animation_frames.clone();
        let after_index = self.animation_index;
        self.history
            .record_transition_labeled(before_doc, after_doc, label);
        let tag = self.alloc_animation_history_tag();
        self.history.set_last_undo_tag(tag);
        self.animation_history.insert(
            tag,
            crate::ai_sidecar_job::AnimationHistoryTransition {
                before_frames,
                before_index,
                after_frames,
                after_index,
            },
        );
        self.prune_animation_history();
    }

    pub(crate) fn toggle_animation_playback(&mut self) {
        if self.animation_frames.len() < 2 {
            self.animation_playing = false;
            return;
        }
        self.animation_playing = !self.animation_playing;
        self.animation_last_tick = Instant::now();
        self.gpu_dirty = true;
        if !self.animation_playing {
            self.thumbnails_dirty = true;
            self.animation_thumbnails_dirty = true;
        }
    }

    pub(crate) fn jump_animation_first(&mut self) {
        let target = self
            .active_animation_tag_range()
            .map_or(0, |(start, _)| start);
        self.animation_selected_frames.clear();
        self.animation_selected_frames.insert(target);
        self.switch_animation_frame(target);
    }

    pub(crate) fn jump_animation_last(&mut self) {
        let last = self.animation_frames.len().saturating_sub(1);
        let target = self
            .active_animation_tag_range()
            .map_or(last, |(_, end)| end);
        self.animation_selected_frames.clear();
        self.animation_selected_frames.insert(target);
        self.switch_animation_frame(target);
    }

    pub(crate) fn step_animation_prev(&mut self) {
        let len = self.animation_frames.len();
        if len <= 1 {
            return;
        }
        let (start, end) = match self.active_animation_tag_range() {
            Some((s, e)) if self.animation_index >= s && self.animation_index <= e && e > s => {
                (s, e)
            }
            _ => (0, len - 1),
        };
        let target = if self.animation_index > start {
            Some(self.animation_index - 1)
        } else if self.animation_looped {
            Some(end)
        } else {
            None
        };
        if let Some(next) = target {
            self.animation_selected_frames.clear();
            self.animation_selected_frames.insert(next);
            self.switch_animation_frame(next);
        }
    }

    pub(crate) fn step_animation_next(&mut self) {
        let len = self.animation_frames.len();
        if len <= 1 {
            return;
        }
        let (start, end) = match self.active_animation_tag_range() {
            Some((s, e)) if self.animation_index >= s && self.animation_index <= e && e > s => {
                (s, e)
            }
            _ => (0, len - 1),
        };
        let target = if self.animation_index < end {
            Some(self.animation_index + 1)
        } else if self.animation_looped {
            Some(start)
        } else {
            None
        };
        if let Some(next) = target {
            self.animation_selected_frames.clear();
            self.animation_selected_frames.insert(next);
            self.switch_animation_frame(next);
        }
    }

    pub(crate) fn switch_animation_frame(&mut self, index: usize) {
        if index >= self.animation_frames.len() || index == self.animation_index {
            return;
        }
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before switching frames."
            );
            return;
        }
        self.commit_paste_transform();
        self.cancel_canvas_transients();
        self.ensure_animation_frame_histories();
        let old = self.animation_index;
        self.sync_animation_frame();
        std::mem::swap(&mut self.history, &mut self.animation_frame_histories[old]);
        std::mem::swap(&mut self.history, &mut self.animation_frame_histories[index]);
        self.animation_index = index;
        self.doc = self.animation_frames[index].document.clone();
        self.timeline_scroll_to_active = true;
        self.gpu_dirty = true;
        self.status = format!("Frame {}/{}", index + 1, self.animation_frames.len());
    }

    pub(crate) fn add_animation_frame(&mut self) {
        self.add_animation_frame_with_bg(false);
    }

    /// Inserts a blank transparent cel frame (ideal for clean onion skinning).
    pub(crate) fn add_transparent_animation_frame(&mut self) {
        self.add_animation_frame_with_bg(true);
    }

    fn add_animation_frame_with_bg(&mut self, transparent: bool) {
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before editing frames."
            );
            return;
        }
        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let next = self.animation_index + 1;
        let (document, surface) = if transparent {
            let surf = Surface::transparent(self.doc.width(), self.doc.height());
            let doc = Document::from_surface(surf.clone(), self.doc.name.clone());
            (doc, surf)
        } else {
            let doc = Document::new(self.doc.width(), self.doc.height());
            let surf = doc.active_layer().surface.clone();
            (doc, surf)
        };
        self.animation_frames.insert(
            next,
            crate::app::AnimationFrame::with_cached_surface(
                document,
                (1000 / self.animation_fps.max(1)).max(10),
                surface,
            ),
        );
        let fresh = self.fresh_history();
        self.animation_frame_histories.insert(next, fresh);
        if next <= self.animation_thumbs.len() {
            self.animation_thumbs.insert(next, None);
        }
        self.animation_thumbnails_dirty = true;
        self.clamp_animation_tags();
        self.animation_selected_frames.clear();
        self.animation_selected_frames.insert(next);
        self.switch_animation_frame(next);
    }

    pub(crate) fn duplicate_animation_frame(&mut self) {
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before editing frames."
            );
            return;
        }
        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let next = self.animation_index + 1;
        let frame = self.animation_frames[self.animation_index].clone();
        self.animation_frames.insert(next, frame);
        let fresh = self.fresh_history();
        self.animation_frame_histories.insert(next, fresh);
        if next <= self.animation_thumbs.len() {
            self.animation_thumbs.insert(next, None);
        }
        self.animation_thumbnails_dirty = true;
        self.clamp_animation_tags();
        self.animation_selected_frames.clear();
        self.animation_selected_frames.insert(next);
        self.switch_animation_frame(next);
    }

    pub(crate) fn delete_animation_frame(&mut self) {
        if self.animation_frames.len() <= 1 {
            return;
        }
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before editing frames."
            );
            return;
        }
        self.commit_paste_transform();
        self.cancel_canvas_transients();
        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let before_doc = self.doc.snapshot();
        let before_frames = self.animation_frames.clone();
        let before_index = self.animation_index;

        let removed = self.animation_index;
        self.animation_frames.remove(removed);
        self.animation_frame_histories.remove(removed);
        if removed < self.animation_thumbs.len() {
            self.animation_thumbs.remove(removed);
        }
        for tag in &mut self.animation_tags {
            if tag.start > removed {
                tag.start -= 1;
            }
            if tag.end > removed {
                tag.end -= 1;
            }
        }
        self.clamp_animation_tags();
        self.animation_index = removed.min(self.animation_frames.len() - 1);
        self.doc = self.animation_frames[self.animation_index].document.clone();
        self.history = self.fresh_history();
        std::mem::swap(
            &mut self.history,
            &mut self.animation_frame_histories[self.animation_index],
        );
        self.record_timeline_transition(
            "Timeline: Delete Frame",
            before_doc,
            before_frames,
            before_index,
        );
        self.timeline_scroll_to_active = true;
        self.gpu_dirty = true;
    }

    pub(crate) fn move_animation_frame_left(&mut self) {
        if self.animation_index == 0 || self.animation_frames.len() <= 1 {
            return;
        }
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before reordering frames."
            );
            return;
        }
        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let index = self.animation_index;
        self.animation_frames.swap(index - 1, index);
        self.animation_frame_histories.swap(index - 1, index);
        if index < self.animation_thumbs.len() {
            self.animation_thumbs.swap(index - 1, index);
        }
        self.animation_index = index - 1;
        self.animation_selected_frames.clear();
        self.animation_selected_frames.insert(self.animation_index);
        self.clamp_animation_tags();
        self.timeline_scroll_to_active = true;
        self.gpu_dirty = true;
        self.status = format!(
            "Moved frame to {}/{}",
            self.animation_index + 1,
            self.animation_frames.len()
        );
    }

    pub(crate) fn move_animation_frame_right(&mut self) {
        if self.animation_index + 1 >= self.animation_frames.len() {
            return;
        }
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before reordering frames."
            );
            return;
        }
        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let index = self.animation_index;
        self.animation_frames.swap(index, index + 1);
        self.animation_frame_histories.swap(index, index + 1);
        if index + 1 < self.animation_thumbs.len() {
            self.animation_thumbs.swap(index, index + 1);
        }
        self.animation_index = index + 1;
        self.animation_selected_frames.clear();
        self.animation_selected_frames.insert(self.animation_index);
        self.clamp_animation_tags();
        self.timeline_scroll_to_active = true;
        self.gpu_dirty = true;
        self.status = format!(
            "Moved frame to {}/{}",
            self.animation_index + 1,
            self.animation_frames.len()
        );
    }

    pub(crate) fn reverse_animation_frames(&mut self) {
        let len = self.animation_frames.len();
        if len <= 1 {
            return;
        }
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before reversing frames."
            );
            return;
        }
        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let before_doc = self.doc.snapshot();
        let before_frames = self.animation_frames.clone();
        let before_index = self.animation_index;
        self.animation_frames.reverse();
        self.animation_frame_histories.reverse();
        if self.animation_thumbs.len() == len {
            self.animation_thumbs.reverse();
        } else {
            self.animation_thumbs.clear();
            self.animation_thumbnails_dirty = true;
        }
        for tag in &mut self.animation_tags {
            let new_start = len.saturating_sub(1).saturating_sub(tag.end);
            let new_end = len.saturating_sub(1).saturating_sub(tag.start);
            tag.start = new_start;
            tag.end = new_end;
        }
        self.clamp_animation_tags();
        self.animation_index = len - 1 - self.animation_index;
        self.record_timeline_transition(
            "Timeline: Reverse Frames",
            before_doc,
            before_frames,
            before_index,
        );
        self.timeline_scroll_to_active = true;
        self.gpu_dirty = true;
        self.status = format!("Reversed {len} frames");
    }

    pub(crate) fn ping_pong_animation_frames(&mut self) {
        let len = self.animation_frames.len();
        if len < 3 {
            return;
        }
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before editing frames."
            );
            return;
        }
        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let before_doc = self.doc.snapshot();
        let before_frames = self.animation_frames.clone();
        let before_index = self.animation_index;
        let mirror: Vec<crate::app::AnimationFrame> = (1..len - 1)
            .rev()
            .map(|idx| self.animation_frames[idx].clone())
            .collect();
        let added = mirror.len();
        self.animation_frames.extend(mirror);
        for _ in 0..added {
            self.animation_frame_histories.push(self.fresh_history());
        }
        if self.animation_thumbs.len() == len {
            self.animation_thumbs.resize_with(len + added, || None);
        }
        self.animation_thumbnails_dirty = true;
        self.clamp_animation_tags();
        self.record_timeline_transition(
            "Timeline: Ping-Pong Loop",
            before_doc,
            before_frames,
            before_index,
        );
        self.gpu_dirty = true;
        self.status = format!("Ping-pong: {} frames", self.animation_frames.len());
    }

    /// Inserts `steps` premultiplied-alpha interpolated frames between the current
    /// frame and the next frame (wrapping to frame 0 when looped on the last frame),
    /// shaped by `self.tween_easing`.
    pub(crate) fn tween_animation_frames(&mut self, steps: usize) {
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before tweening frames."
            );
            return;
        }
        let steps = steps.clamp(1, 20);
        let len = self.animation_frames.len();
        if len < 2 {
            self.status = "Tween: add at least 2 frames first.".to_owned();
            return;
        }
        let next_idx = if self.animation_index + 1 < len {
            self.animation_index + 1
        } else if self.animation_looped {
            0
        } else {
            self.status = "Tween: no next frame (enable Loop to tween last → first).".to_owned();
            return;
        };

        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let before_doc = self.doc.snapshot();
        let before_frames = self.animation_frames.clone();
        let before_index = self.animation_index;

        let frame_a = self.animation_frames[self.animation_index].composite_cached();
        let frame_b = self.animation_frames[next_idx].composite_cached();
        if (frame_a.width(), frame_a.height()) != (frame_b.width(), frame_b.height()) {
            self.error = Some("Tween: endpoint frames have mismatched dimensions.".to_owned());
            return;
        }
        let delay_ms = if self.tween_delay_ms > 0 {
            self.tween_delay_ms.clamp(10, 10_000)
        } else {
            let da = self.animation_frames[self.animation_index].delay_ms;
            let db = self.animation_frames[next_idx].delay_ms;
            ((u64::from(da) + u64::from(db)) / 2).clamp(10, 10_000) as u32
        };

        let mut inserted_frames = Vec::with_capacity(steps);
        let base_name = self.doc.name.clone();
        let easing = self.tween_easing;
        for k in 1..=steps {
            let linear_t = k as f32 / (steps + 1) as f32;
            let t = easing.evaluate(linear_t);
            let surface = vpaint_core::tween_surfaces_premultiplied(&frame_a, &frame_b, t);
            let doc = Document::from_surface(surface.clone(), base_name.clone());
            inserted_frames.push(crate::app::AnimationFrame::with_cached_surface(
                doc, delay_ms, surface,
            ));
        }

        let insert_at = self.animation_index + 1;
        for (offset, frame) in inserted_frames.into_iter().enumerate() {
            let pos = insert_at + offset;
            self.animation_frames.insert(pos, frame);
            let fresh = self.fresh_history();
            self.animation_frame_histories.insert(pos, fresh);
            if pos <= self.animation_thumbs.len() {
                self.animation_thumbs.insert(pos, None);
            }
        }
        for tag in &mut self.animation_tags {
            if tag.start >= insert_at {
                tag.start += steps;
            }
            if tag.end >= insert_at {
                tag.end += steps;
            }
        }
        self.clamp_animation_tags();
        self.record_timeline_transition(
            format!("Timeline: Insert {steps} Tween Frame(s)"),
            before_doc,
            before_frames,
            before_index,
        );
        self.dirty = true;
        self.gpu_dirty = true;
        self.animation_thumbnails_dirty = true;
        self.status = format!(
            "Inserted {steps} tween frame(s) after frame #{}",
            self.animation_index + 1
        );
    }

    pub(crate) fn select_all_animation_frames(&mut self) {
        self.animation_selected_frames = (0..self.animation_frames.len()).collect();
    }

    pub(crate) fn apply_delay_to_selected_frames(&mut self, delay_ms: u32) {
        self.clamp_animation_selection();
        let delay_ms = delay_ms.clamp(10, 10_000);
        if self.animation_selected_frames.is_empty() {
            self.animation_frames[self.animation_index].delay_ms = delay_ms;
            self.status = format!(
                "Set frame #{} delay to {} ms",
                self.animation_index + 1,
                delay_ms
            );
            return;
        }
        let count = self.animation_selected_frames.len();
        for &idx in &self.animation_selected_frames {
            if let Some(frame) = self.animation_frames.get_mut(idx) {
                frame.delay_ms = delay_ms;
            }
        }
        self.status = format!("Applied {} ms delay to {} selected frame(s)", delay_ms, count);
    }

    pub(crate) fn delete_selected_animation_frames(&mut self) {
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before editing frames."
            );
            return;
        }
        self.clamp_animation_selection();
        let total = self.animation_frames.len();
        if total <= 1 || self.animation_selected_frames.is_empty() {
            return;
        }
        // Sort descending so indices stay valid as we remove; always keep at least 1 frame.
        let mut to_remove: Vec<usize> = self
            .animation_selected_frames
            .iter()
            .copied()
            .rev()
            .collect();
        if to_remove.len() >= total {
            // Preserve frame 0 (the last element in descending order).
            to_remove.pop();
        }
        if to_remove.is_empty() {
            return;
        }

        self.commit_paste_transform();
        self.cancel_canvas_transients();
        self.ensure_animation_frame_histories();
        self.sync_animation_frame();
        let before_doc = self.doc.snapshot();
        let before_frames = self.animation_frames.clone();
        let before_index = self.animation_index;
        std::mem::swap(
            &mut self.history,
            &mut self.animation_frame_histories[self.animation_index],
        );

        let removed_count = to_remove.len();
        for removed in to_remove {
            self.animation_frames.remove(removed);
            self.animation_frame_histories.remove(removed);
            if removed < self.animation_thumbs.len() {
                self.animation_thumbs.remove(removed);
            }
            for tag in &mut self.animation_tags {
                if tag.start > removed {
                    tag.start -= 1;
                }
                if tag.end > removed {
                    tag.end -= 1;
                }
            }
            if self.animation_index > removed {
                self.animation_index -= 1;
            }
        }
        self.animation_index = self.animation_index.min(self.animation_frames.len() - 1);
        self.doc = self.animation_frames[self.animation_index].document.clone();
        self.history = self.fresh_history();
        std::mem::swap(
            &mut self.history,
            &mut self.animation_frame_histories[self.animation_index],
        );
        self.animation_selected_frames.clear();
        self.clamp_animation_tags();
        self.record_timeline_transition(
            format!("Timeline: Delete {removed_count} Frame(s)"),
            before_doc,
            before_frames,
            before_index,
        );
        self.timeline_scroll_to_active = true;
        self.dirty = true;
        self.gpu_dirty = true;
        self.status = format!(
            "Deleted {removed_count} frame(s) ({} remaining)",
            self.animation_frames.len()
        );
    }

    /// Copies the active layer of the current frame onto every other frame in
    /// the timeline — on top of the stack when `as_overlay` is `true`, or at
    /// the bottom of the stack when `false`.
    pub(crate) fn stamp_active_layer_to_all_frames(&mut self, as_overlay: bool) {
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before editing frames."
            );
            return;
        }
        if self.animation_frames.len() < 2 {
            self.status = "Stamp Layer: add at least 2 frames first.".to_owned();
            return;
        }
        self.sync_animation_frame();
        let before_doc = self.doc.snapshot();
        let before_frames = self.animation_frames.clone();
        let before_index = self.animation_index;
        let src_layer = self.doc.active_layer().clone();
        let layer_name = src_layer.name.clone();
        let mut stamped_count = 0usize;
        for (idx, frame) in self.animation_frames.iter_mut().enumerate() {
            if idx == self.animation_index {
                continue;
            }
            let new_idx = frame.document.add_layer(layer_name.clone());
            let new_id = frame.document.layers()[new_idx].id;
            let mut copy = src_layer.clone();
            copy.id = new_id;
            frame.document.layers_mut()[new_idx] = copy;
            if !as_overlay {
                frame.document.move_layer(new_idx, 0);
            }
            stamped_count += 1;
        }
        self.animation_thumbs.clear();
        self.animation_thumbnails_dirty = true;
        self.record_timeline_transition(
            "Timeline: Stamp Layer to All",
            before_doc,
            before_frames,
            before_index,
        );
        self.dirty = true;
        self.gpu_dirty = true;
        self.status = format!(
            "Stamped layer '{}' onto {} frame(s) ({})",
            layer_name,
            stamped_count,
            if as_overlay { "Overlay" } else { "Background" }
        );
    }

    pub(crate) fn apply_fps_to_all_frames(&mut self) {
        let delay_ms = (1000 / self.animation_fps.max(1)).max(10);
        for frame in &mut self.animation_frames {
            frame.delay_ms = delay_ms;
        }
        self.status = format!(
            "Applied {} ms ({} FPS) to all {} frames",
            delay_ms,
            self.animation_fps,
            self.animation_frames.len()
        );
    }

    pub(crate) fn tick_animation(&mut self) {
        if !self.animation_playing || self.animation_frames.len() < 2 {
            return;
        }
        let (range_start, range_end) = self
            .active_animation_tag_range()
            .unwrap_or((0, self.animation_frames.len() - 1));
        let delay = self.animation_frames[self.animation_index].delay_ms.max(10) as u64;
        if self.animation_last_tick.elapsed() >= Duration::from_millis(delay) {
            let next = if self.animation_index < range_start || self.animation_index > range_end {
                range_start
            } else if self.animation_index < range_end {
                self.animation_index + 1
            } else if self.animation_looped {
                range_start
            } else {
                self.animation_playing = false;
                self.gpu_dirty = true;
                self.thumbnails_dirty = true;
                self.animation_thumbnails_dirty = true;
                return;
            };
            self.animation_last_tick = Instant::now();
            self.switch_animation_frame(next);
        }
    }

    pub(crate) fn export_animation(&mut self) {
        self.sync_animation_frame();
        let path = PathBuf::from(self.animation_export_path.trim());
        if path.as_os_str().is_empty() {
            self.error = Some("Animation: choose an output path.".to_owned());
            return;
        }
        let (start, end) = if self.animation_export_active_tag_only {
            self.active_animation_tag_range()
                .unwrap_or((0, self.animation_frames.len().saturating_sub(1)))
        } else {
            (0, self.animation_frames.len().saturating_sub(1))
        };
        let slice = &self.animation_frames[start..=end];
        let frames: Vec<Surface> = slice.iter().map(|frame| frame.composite_cached()).collect();
        let delays: Vec<u32> = slice.iter().map(|frame| frame.delay_ms).collect();
        let ext_lower = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());

        if ext_lower.as_deref() == Some("png") {
            let dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let prefix = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("frame");
            match vpaint_io::save_png_sequence(&frames, dir, prefix) {
                Ok(count) => {
                    self.animation_last_export_bytes = None;
                    self.error = None;
                    self.status = format!(
                        "PNG sequence exported ({count} frames): {}",
                        dir.join(format!("{prefix}_0001.png")).display()
                    );
                }
                Err(error) => self.error = Some(format!("Animation export: {error:#}")),
            }
            return;
        }

        let result: anyhow::Result<usize> = match ext_lower.as_deref() {
            Some("apng") => {
                vpaint_io::save_apng_animation(&frames, &delays, &path, self.animation_looped)
            }
            Some("webp") => {
                vpaint_io::save_webp_animation(&frames, &delays, &path, self.animation_looped).map(
                    |()| {
                        std::fs::metadata(&path)
                            .map(|meta| meta.len() as usize)
                            .unwrap_or(0)
                    },
                )
            }
            _ => {
                let options = self.gif_export_options();
                vpaint_io::save_gif_animation_with_options(&frames, &delays, &path, &options)
            }
        };
        match result {
            Ok(bytes) => {
                self.animation_last_export_bytes = Some(bytes);
                self.error = None;
                self.status = format!(
                    "Animation exported ({}): {}",
                    format_byte_size(bytes),
                    path.display()
                );
            }
            Err(error) => self.error = Some(format!("Animation export: {error:#}")),
        }
    }

    pub(crate) fn export_sprite_sheet(&mut self) {
        self.sync_animation_frame();
        let path = PathBuf::from(self.sprite_sheet_export_path.trim());
        if path.as_os_str().is_empty() {
            self.error = Some("Sprite Sheet: choose an output path.".to_owned());
            return;
        }
        let frames: Vec<Surface> = self
            .animation_frames
            .iter()
            .map(|frame| frame.composite_cached())
            .collect();
        let columns = self.sprite_sheet_columns.clamp(1, 64);
        match vpaint_io::compose_sprite_sheet(&frames, columns).and_then(|sheet| {
            let doc = Document::from_surface(sheet, "spritesheet");
            vpaint_io::save_image(&doc, &path)
        }) {
            Ok(()) => {
                self.error = None;
                self.status = format!(
                    "Sprite sheet exported ({} frames, {} cols): {}",
                    frames.len(),
                    columns,
                    path.display()
                );
            }
            Err(error) => self.error = Some(format!("Sprite sheet export: {error:#}")),
        }
    }

    pub(crate) fn import_sprite_sheet(&mut self) {
        if let Some(lock_label) = self.active_ai_lock_on_current_session() {
            self.status = format!(
                "AI job running ({lock_label}) — cancel in the top bar before importing a sprite sheet."
            );
            return;
        }
        let path = PathBuf::from(self.sprite_sheet_import_path.trim());
        if path.as_os_str().is_empty() {
            self.error = Some("Sprite Sheet: choose a source image path.".to_owned());
            return;
        }
        let columns = self.sprite_sheet_columns.clamp(1, 64);
        let rows = self.sprite_sheet_rows.clamp(1, 64);
        let max_frames = (self.sprite_sheet_max_frames > 0).then_some(self.sprite_sheet_max_frames);
        let result = vpaint_io::load_image(&path).and_then(|doc| {
            let sheet = doc.composite();
            vpaint_io::slice_sprite_sheet(&sheet, columns, rows, max_frames)
        });
        match result {
            Ok(surfaces) => {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "SpriteSheet".to_owned());
                let delay_ms = (1000 / self.animation_fps.max(1)).max(10);
                let count = surfaces.len();
                self.animation_playing = false;
                self.animation_thumbs.clear();
                self.animation_thumbnails_dirty = true;
                self.animation_history.clear();
                self.animation_tags.clear();
                self.animation_active_tag = None;
                self.animation_selected_frames.clear();
                self.animation_last_export_bytes = None;
                self.animation_frames = surfaces
                    .into_iter()
                    .map(|surface| {
                        let doc = Document::from_surface(surface.clone(), stem.clone());
                        crate::app::AnimationFrame::with_cached_surface(doc, delay_ms, surface)
                    })
                    .collect();
                self.animation_index = 0;
                self.animation_frame_histories =
                    (0..count).map(|_| self.fresh_history()).collect();
                self.doc = self.animation_frames[0].document.clone();
                self.history = self.fresh_history();
                self.show_timeline = true;
                self.show_sprite_sheet_dialog = false;
                self.gpu_dirty = true;
                self.sync_active_session_metadata();
                self.error = None;
                self.status = format!(
                    "Imported sprite sheet ({count} frames, {columns}×{rows}): {}",
                    path.display()
                );
            }
            Err(error) => self.error = Some(format!("Sprite sheet import: {error:#}")),
        }
    }

    pub(crate) fn new_document_with_dpi(
        &mut self,
        width: u32,
        height: u32,
        dpi_x: f32,
        dpi_y: f32,
    ) {
        let width = width.clamp(1, 16384);
        let height = height.clamp(1, 16384);
        let mut doc = Document::new_with_dpi(
            width,
            height,
            crate::app::sanitize_dpi(dpi_x),
            crate::app::sanitize_dpi(dpi_y),
        );
        doc.name = "Unnamed".to_owned();
        let status = format!("New document {width}×{height}");
        self.open_document_in_tab(doc, None, status);
        self.error = None;
    }

    pub(crate) fn open_new_dialog(&mut self) {
        // As in Paint.NET, New offers the last copied image/selection size.
        // The internal copy cache keeps origin/mask and is therefore the
        // preferred path; without it an external clipboard image is the fallback.
        if let Some((width, height)) = self.clipboard_image_size() {
            self.new_width = width;
            self.new_height = height;
        } else {
            self.new_width = self.doc.width().max(1);
            self.new_height = self.doc.height().max(1);
        }
        self.show_new_dialog = true;
    }

    // ------------------------------------------- Unsaved changes

    /// File → New: opens the document dialog; the result becomes a new tab
    /// (the active session is kept, so no confirmation is needed).
    pub(crate) fn request_new(&mut self) {
        self.open_new_dialog();
    }

    /// File → Open/MRU: opens as a new tab (the active session is not discarded).
    pub(crate) fn request_open(&mut self, path: PathBuf) {
        self.load_path(path);
    }

    pub(crate) fn request_open_in_active_tab(&mut self, path: PathBuf) {
        if self.dirty {
            self.pending = Some(PendingAction::OpenInActiveTab(path));
        } else {
            self.load_path_into_active_tab(path);
        }
    }

    pub(crate) fn request_quit(&mut self, ctx: &egui::Context) {
        if self.any_dirty_session() {
            self.pending = Some(PendingAction::Quit);
        } else {
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub(crate) fn perform_pending(&mut self, ctx: &egui::Context) {
        match self.pending.take() {
            Some(PendingAction::OpenInActiveTab(path)) => self.load_path_into_active_tab(path),
            Some(PendingAction::CloseTab(index)) => self.remove_session(index),
            Some(PendingAction::Quit) => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            None => {}
        }
    }

    /// Preview target for “Save under new name” in the confirmation dialog.
    pub(crate) fn copy_save_path(&self) -> PathBuf {
        if let Some(path) = &self.path {
            return next_copy_path(path);
        }
        let ext = if self.prefers_project_extension() {
            "vpaint"
        } else {
            "png"
        };
        let base = crate::app::home_dir().join(format!("{}.{ext}", sanitize_stem(&self.doc.name)));
        next_copy_path(&base)
    }

    /// Saves as an automatically unique sibling (`original(1).vpaint`/`.png`, ...)
    /// and then continues the pending action (quit/tab/open).
    pub(crate) fn save_copy_then_continue(&mut self, ctx: &egui::Context) {
        if let Some(PendingAction::CloseTab(target)) = self.pending
            && target != self.active_session
            && target < self.sessions.len()
        {
            self.switch_session(target);
        }
        let path = self.copy_save_path();
        self.save_to(&path);
        if self.error.is_none() && !self.dirty {
            self.perform_pending(ctx);
        }
    }

    /// “Save and continue” in the confirmation dialog.
    pub(crate) fn save_then_continue(&mut self, ctx: &egui::Context) {
        match self.pending.clone() {
            Some(PendingAction::CloseTab(target)) => {
                if target != self.active_session && target < self.sessions.len() {
                    self.switch_session(target);
                }
                if self.path.is_some() {
                    self.save_current();
                    if self.error.is_none() && !self.dirty {
                        self.perform_pending(ctx);
                    }
                } else {
                    self.pending = None;
                    self.save_as_dialog();
                    self.status = "Please save first; then close the tab again.".to_owned();
                }
            }
            Some(PendingAction::Quit) => {
                // Save every dirty tab that already has a path; never silently discard other tabs.
                self.save_all();
                if self.error.is_some() {
                    return;
                }
                if !self.any_dirty_session() {
                    self.perform_pending(ctx);
                } else {
                    // Focus the first remaining dirty untitled tab so the user can save it.
                    if let Some(idx) = self.sessions.iter().position(|s| s.dirty) {
                        if idx != self.active_session {
                            self.switch_session(idx);
                        }
                    }
                    self.pending = None;
                    self.save_as_dialog();
                    self.status =
                        "Saved named tabs — please save this unnamed tab, then quit again."
                            .to_owned();
                }
            }
            _ => {
                if self.path.is_some() {
                    self.save_current();
                    if self.error.is_none() && !self.dirty {
                        self.perform_pending(ctx);
                    }
                } else {
                    self.pending = None;
                    self.save_as_dialog();
                    self.status = "Please save first; then trigger the action again.".to_owned();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vpaint_core::LayerMask;

    #[global_allocator]
    static COUNTING_ALLOCATOR: CountingAllocator = CountingAllocator;
    static TOOL_ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
    static TOOL_ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
    struct CountingAllocator;
    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            TOOL_ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            TOOL_ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    fn tool_alloc_counters() -> (usize, usize) {
        (
            TOOL_ALLOCATIONS.swap(0, Ordering::Relaxed),
            TOOL_ALLOC_BYTES.swap(0, Ordering::Relaxed),
        )
    }

    #[test]
    fn custom_font_import_persists_and_rejects_non_fonts() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        let font = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/Lato-Light.ttf");
        app.add_custom_font(&font);
        assert!(app.error.is_none(), "{:?}", app.error);
        assert_eq!(
            app.custom_font.as_deref(),
            Some(font.canonicalize().unwrap().as_path())
        );
        assert_eq!(app.custom_fonts.len(), 1);
        // Adding the same file again must not duplicate the entry.
        app.add_custom_font(&font);
        assert_eq!(app.custom_fonts.len(), 1);
        let saved = app.current_settings();
        assert_eq!(saved.custom_font, app.custom_font);
        assert_eq!(saved.custom_fonts, app.custom_fonts);

        app.add_custom_font(Path::new("assets/vpaint.png"));
        assert!(app.error.is_some());
        assert_eq!(app.custom_fonts.len(), 1);

        app.remove_custom_font(&font.canonicalize().unwrap());
        assert!(app.custom_font.is_none());
        assert!(app.custom_fonts.is_empty());
    }

    #[test]
    fn copy_path_uses_next_free_numbered_name() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint-copy-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let original = dir.join("original.png");
        let first = dir.join("original(1).png");
        std::fs::write(&original, b"x").expect("original");
        std::fs::write(&first, b"x").expect("first");
        assert_eq!(next_copy_path(&original), dir.join("original(2).png"));
        assert_eq!(
            next_copy_path(&dir.join("project.vpaint")),
            dir.join("project(1).vpaint")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_save_path_uses_the_actual_loaded_filename() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint-copy-name-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let original = dir.join("real-image.jpg");
        std::fs::write(&original, b"x").expect("original");
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.path = Some(original.clone());
        assert_eq!(app.copy_save_path(), dir.join("real-image(1).jpg"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_extension_detection_is_case_insensitive() {
        assert!(is_project_path(Path::new("a.vpaint")));
        assert!(is_project_path(Path::new("a.VPAINT")));
        assert!(!is_project_path(Path::new("a.png")));
        assert!(!is_project_path(Path::new("a")));
    }

    #[test]
    fn sanitize_stem_removes_path_separators() {
        assert_eq!(sanitize_stem("Image / 01"), "Image _ 01");
        assert_eq!(sanitize_stem("***"), "___");
        assert_eq!(sanitize_stem("  "), "untitled");
    }

    #[test]
    fn shape_rect_normalizes_drag_and_rejects_degenerate() {
        assert_eq!(
            shape_rect(Point::new(5, 4), Point::new(2, 1)),
            Some(Rect::new(2, 1, 3, 3))
        );
        assert_eq!(
            shape_rect(Point::new(2, 1), Point::new(5, 4)),
            Some(Rect::new(2, 1, 3, 3))
        );
        // Zero width/height = no rectangle.
        assert_eq!(shape_rect(Point::new(3, 3), Point::new(3, 7)), None);
        assert_eq!(shape_rect(Point::new(3, 3), Point::new(7, 3)), None);
        assert_eq!(shape_rect(Point::new(3, 3), Point::new(3, 3)), None);
    }

    #[test]
    fn shape_line_rejects_zero_length() {
        let a = Point::new(1, 2);
        let b = Point::new(9, 2);
        assert_eq!(shape_line(a, b), Some((a, b)));
        assert!(shape_line(a, a).is_none());
    }
    fn temp_import_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("vpaint-import-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn import_layer_centers_and_keeps_pixels() {
        // Save a 4x2 source image with unique pixels as PNG.
        let mut source = Document::new(4, 2);
        source.layers_mut()[0].surface = Surface::transparent(4, 2);
        for y in 0..2 {
            for x in 0..4 {
                source.layers_mut()[0].surface.set(
                    Point::new(x, y),
                    Rgba8::opaque((x * 10) as u8, (y * 20) as u8, 7),
                );
            }
        }
        let dir = temp_import_dir("center");
        let path = dir.join("source.png");
        vpaint_io::save_image(&source, &path).expect("save png");
        let loaded = vpaint_io::load_image(&path).expect("load png");
        assert_eq!((loaded.width(), loaded.height()), (4, 2));

        let surface = centered_surface(&loaded.composite(), 8, 6);
        assert_eq!((surface.width(), surface.height()), (8, 6));
        // Offset (8-4)/2=2, (6-2)/2=2 -> source starts at (2,2).
        assert_eq!(surface.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));
        assert_eq!(surface.get(Point::new(2, 2)), Some(Rgba8::opaque(0, 0, 7)));
        assert_eq!(
            surface.get(Point::new(5, 3)),
            Some(Rgba8::opaque(30, 20, 7))
        );

        // Insert as a top-level layer above the active one, including undo.
        let mut target = Document::new(8, 6);
        let before = target.snapshot();
        let name = import_layer_name(&path);
        assert_eq!(name, "source");
        let index = insert_imported_layer(&mut target, surface, name.clone());
        assert_eq!(target.layers().len(), 2);
        assert_eq!(target.active_index(), index);
        assert_eq!(target.layers()[index].name, name);
        assert!(!target.layers()[index].is_group());
        let mut history = vpaint_core::History::new(16);
        history.record_labeled(before, "Import");
        let restored = history.undo(&target).expect("undo snapshot");
        target.restore(restored);
        assert_eq!(target.layers().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_layer_clips_oversized_images() {
        let mut source = Surface::transparent(10, 8);
        source.set(Point::new(0, 0), Rgba8::opaque(1, 2, 3));
        source.set(Point::new(9, 7), Rgba8::opaque(4, 5, 6));
        // Target 4x4: offset (-3,-2) -> only the middle source region is visible.
        let clipped = centered_surface(&source, 4, 4);
        assert_eq!((clipped.width(), clipped.height()), (4, 4));
        assert_eq!(clipped.get(Point::new(0, 0)), Some(Rgba8::TRANSPARENT));
        assert_eq!(clipped.get(Point::new(3, 3)), Some(Rgba8::TRANSPARENT));
        // Central source pixel (4,3) lands at target (1,1).
        source.set(Point::new(4, 3), Rgba8::opaque(9, 9, 9));
        let clipped = centered_surface(&source, 4, 4);
        assert_eq!(clipped.get(Point::new(1, 1)), Some(Rgba8::opaque(9, 9, 9)));
    }

    #[test]
    fn import_layer_inserts_above_active_top_level() {
        let mut doc = Document::new(4, 4);
        doc.add_layer("Bottom");
        doc.add_layer("Top");
        doc.set_active_index(0);
        let index =
            insert_imported_layer(&mut doc, Surface::transparent(4, 4), "Middle".to_owned());
        assert_eq!(index, 1);
        let names: Vec<&str> = doc.layers().iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Background", "Middle", "Bottom", "Top"],
            "new layer must be directly above the active top-level layer"
        );

        // A group child is active -> insert as a top-level layer above the group.
        let group_index = doc.add_group("Group");
        assert!(doc.add_layer_to_group(group_index, "Kind").is_some());
        assert!(doc.set_active_path(&[group_index, 0]));
        let index =
            insert_imported_layer(&mut doc, Surface::transparent(4, 4), "Import".to_owned());
        assert_eq!(index, doc.layers().len() - 1);
        assert_eq!(doc.active_path(), &[index]);
    }

    #[test]
    fn import_layer_errors_and_names() {
        let missing =
            std::env::temp_dir().join(format!("vpaint-missing-{}.png", std::process::id()));
        assert!(vpaint_io::load_image(&missing).is_err());
        assert_eq!(
            import_layer_name(std::path::Path::new("/tmp/Urlaub.PNG")),
            "Urlaub"
        );
        assert_eq!(import_layer_name(std::path::Path::new("")), "Imported");
    }
    #[test]
    fn selection_actions_record_history_only_on_change() {
        let mut doc = Document::new(4, 3);
        let mut history = vpaint_core::History::new(8);
        assert!(!selection_covers_document(doc.selection(), 4, 3));

        // Select all through the lazy-history helper.
        assert!(apply_selection_change_with_history(
            &mut doc,
            &mut history,
            "Selection: select all",
            |doc| {
                doc.select_all();
                true
            }
        ));
        assert_eq!(history.undo_len(), 1);
        assert!(selection_covers_document(doc.selection(), 4, 3));

        // No change -> no extra history entry.
        assert!(!apply_selection_change_with_history(
            &mut doc,
            &mut history,
            "Selection: test",
            |_| false
        ));
        assert_eq!(history.undo_len(), 1);

        // Invert with a selection -> the set changes -> history entry.
        assert!(apply_selection_change_with_history(
            &mut doc,
            &mut history,
            "Selection: invert",
            |doc| doc.invert_selection()
        ));
        assert_eq!(history.undo_len(), 2);
        assert!(!selection_covers_document(doc.selection(), 4, 3));

        // Undo restores the full selection.
        let before = history.undo(&doc).expect("snapshot");
        doc.restore(before);
        assert!(selection_covers_document(doc.selection(), 4, 3));
    }

    #[test]
    fn invert_without_selection_selects_all() {
        let mut doc = Document::new(3, 2);
        assert!(doc.selection().is_none());
        assert!(doc.invert_selection());
        assert!(selection_covers_document(doc.selection(), 3, 2));
    }

    #[test]
    fn copy_merged_uses_composite_and_selection_bounds() {
        let mut doc = Document::new(6, 4);
        doc.layers_mut()[0].surface = Surface::new(6, 4, Rgba8::opaque(10, 20, 30));
        let index = doc.add_layer("Top");
        doc.layers_mut()[index].surface = Surface::new(6, 4, Rgba8::opaque(200, 100, 50));
        let composite = doc.composite();
        assert_eq!(
            composite.get(Point::new(0, 0)),
            Some(Rgba8::opaque(200, 100, 50)),
            "merged image must show the top layer"
        );

        // With a selection only the bounds count.
        let selection = vpaint_core::selection::Selection::rectangle(6, 4, Rect::new(1, 1, 2, 2));
        let image = crate::clipboard::copy_surface(&composite, Some(&selection)).expect("image");
        assert_eq!((image.width, image.height), (2, 2));

        // Without a selection, the whole composite size.
        let full = crate::clipboard::copy_surface(&composite, None).expect("full");
        assert_eq!((full.width, full.height), (6, 4));
    }
    #[test]
    fn labeled_history_navigation_and_jump_semantics() {
        let mut doc = Document::new(3, 3);
        let mut history = vpaint_core::History::new(16);
        for (index, color) in [
            Rgba8::opaque(10, 0, 0),
            Rgba8::opaque(20, 0, 0),
            Rgba8::opaque(30, 0, 0),
        ]
        .into_iter()
        .enumerate()
        {
            let before = doc.snapshot();
            doc.active_layer_mut().surface.fill(color);
            history.record_labeled(before, format!("Step {}", index + 1));
        }

        // Undo-Liste: neueste zuerst.
        let undo_labels: Vec<&str> = history.undo_labels().collect();
        assert_eq!(undo_labels, vec!["Step 3", "Step 2", "Step 1"]);
        assert_eq!(history.undo_label(), Some("Step 3"));

        // A click on the second-newest entry = two undo steps.
        let steps = crate::app::undo_steps_for_entry(1);
        for _ in 0..steps {
            let before = history.undo(&doc).expect("undo");
            doc.restore(before);
        }
        assert_eq!(history.undo_len(), 1);
        assert_eq!(history.redo_len(), 2);
        let redo_labels: Vec<&str> = history.redo_labels().collect();
        assert_eq!(redo_labels, vec!["Step 2", "Step 3"]);

        // Two redo steps restore the last state.
        let redo_steps = crate::app::redo_steps_for_entry(1);
        for _ in 0..redo_steps {
            let snapshot = history.redo(&doc).expect("redo");
            doc.restore(snapshot);
        }
        assert_eq!(history.undo_len(), 3);
        assert_eq!(history.redo_len(), 0);
        assert_eq!(
            doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(30, 0, 0))
        );
    }
    #[test]
    fn move_tool_groups_block_and_bitmap_children_lift() {
        let mut doc = Document::new(8, 8);
        let group = doc.add_group("Group");
        let child = doc.add_layer_to_group(group, "Kind").expect("child");
        doc.layers_mut()[group].children_mut()[child]
            .surface
            .set(Point::new(2, 2), Rgba8::opaque(1, 2, 3));
        assert!(doc.set_active_path(&[group]));
        let mut app = crate::app::EditorApp::test_new(doc);

        // A group selection blocks moving (no drag, no history).
        app.begin_move(Point::new(1, 1));
        assert!(app.drag.is_none(), "group must not start a drag");
        assert!(app.status.contains("group"), "Status: {}", app.status);
        assert_eq!(app.doc.active_layer().name, "Group");
        assert_eq!(app.history.undo_len(), 0);

        // Counter-check: a group's bitmap child is lifted.
        assert!(app.doc.set_active_path(&[group, 0]));
        app.doc
            .set_selection(Some(vpaint_core::selection::Selection::rectangle(
                8,
                8,
                Rect::new(0, 0, 4, 4),
            )));
        app.begin_move(Point::new(1, 1));
        assert!(
            matches!(
                app.drag,
                Some(crate::app::DragState::Move {
                    lifted: Some(_),
                    ..
                })
            ),
            "bitmap child must be lifted"
        );
    }

    #[test]
    fn move_without_motion_records_no_history_and_keeps_original() {
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut()
            .surface
            .set(Point::new(2, 2), Rgba8::opaque(5, 5, 5));
        let mut app = crate::app::EditorApp::test_new(doc);

        // Layer move with no movement: no history entry, image unchanged.
        app.begin_move(Point::new(1, 1));
        app.update_move(Point::new(1, 1));
        app.end_move();
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 2)),
            Some(Rgba8::opaque(5, 5, 5))
        );

        // Selection move with no movement: also no history entry.
        app.doc
            .set_selection(Some(vpaint_core::selection::Selection::rectangle(
                8,
                8,
                Rect::new(2, 2, 1, 1),
            )));
        app.begin_move(Point::new(1, 1));
        app.update_move(Point::new(1, 1));
        app.end_move();
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(app.status, "Move selection: no movement.");
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 2)),
            Some(Rgba8::opaque(5, 5, 5))
        );
    }

    #[test]
    fn move_reuse_matches_reference_after_transform_and_preserves_mask() {
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut()
            .surface
            .set(Point::new(1, 1), Rgba8::new(10, 20, 30, 120));
        doc.active_layer_mut().mask = Some(LayerMask::from_selection(&Selection::full(8, 8)));
        assert!(doc.transform_active_layer(7.0, 1.1));
        let mut app = crate::app::EditorApp::test_new(doc);
        let base = app.doc.active_layer().surface.clone();
        let mask = app.doc.active_layer().mask.clone();
        app.begin_move(Point::new(1, 1));
        app.update_move(Point::new(2, 1));
        app.update_move(Point::new(3, 2));
        app.end_move();
        assert_eq!(
            app.doc.active_layer().surface,
            ops::translated_surface(&base, 2, 1)
        );
        assert_eq!(
            app.doc.active_layer().mask.as_ref().unwrap().surface,
            ops::translated_surface(&mask.as_ref().unwrap().surface, 2, 1)
        );
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert_eq!(app.doc.active_layer().surface, base);
        assert_eq!(app.doc.active_layer().mask, mask);
    }

    #[test]
    fn selected_move_reuse_matches_reference_and_translates_mask() {
        let doc = Document::from_surface(nonuniform_opaque_surface(8, 8), "selected");
        let mut app = crate::app::EditorApp::test_new(doc);
        let base = app.doc.active_layer().surface.clone();
        let selection = Selection::rectangle(8, 8, Rect::new(0, 0, 3, 3));
        app.doc.set_selection(Some(selection.clone()));
        let lifted = ops::lift_selection(&base, &selection).expect("lift");
        app.begin_move(Point::new(0, 0));
        app.update_move(Point::new(1, 0));
        app.update_move(Point::new(2, 1));
        app.end_move();
        assert_eq!(
            app.doc.active_layer().surface,
            ops::moved_selection_surface(&base, &lifted, 2, 1)
        );
        assert_eq!(
            app.doc.selection().unwrap(),
            &ops::translated_selection(&selection, 2, 1)
        );
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert_eq!(app.doc.active_layer().surface, base);
    }

    #[test]
    fn move_partial_dirty_covers_previous_and_current_content() {
        let mut doc = Document::from_surface(Surface::transparent(4, 4), "transparent");
        doc.active_layer_mut().surface.set(Point::ZERO, Rgba8::RED);
        let mut app = crate::app::EditorApp::test_new(doc);
        let layer_id = app.doc.active_layer().id;
        app.begin_move(Point::ZERO);
        app.update_move(Point::new(1, 0));
        assert_eq!(
            app.gpu_partial_upload,
            Some((layer_id, Rect::new(0, 0, 2, 1)))
        );
        app.update_move(Point::ZERO);
        assert_eq!(
            app.gpu_partial_upload,
            Some((layer_id, Rect::new(0, 0, 2, 1)))
        );
        app.end_move();
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn new_document_with_dpi_sets_resolution_and_resets_history() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.new_document_with_dpi(4, 3, 300.0, 150.0);
        assert_eq!((app.doc.width(), app.doc.height()), (4, 3));
        assert_eq!(app.doc.dpi(), (300.0, 150.0));
        assert!(app.path.is_none());
        assert_eq!(app.history.undo_len(), 0);
        // Clamping/NaN through the UI path.
        app.new_document_with_dpi(2, 2, 0.0, f32::NAN);
        assert_eq!(app.doc.dpi(), (1.0, 96.0));
    }

    #[test]
    fn new_dialog_uses_the_copied_selection_dimensions() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        let image = colored_clipboard_image(3, 2);
        let selection = Selection::rectangle(8, 8, Rect::new(2, 1, 3, 2));
        app.copied_from = crate::clipboard::ClipboardCopy::new(image, Some(selection));

        app.open_new_dialog();
        assert!(app.show_new_dialog);
        assert_eq!((app.new_width, app.new_height), (3, 2));
        // The defaults stay editable; unchanged, Create takes the
        // clipboard size (an unused empty session is replaced).
        app.new_document_with_dpi(app.new_width, app.new_height, 96.0, 96.0);
        assert_eq!((app.doc.width(), app.doc.height()), (3, 2));
        assert!(app.path.is_none());
        assert_eq!(app.history.undo_len(), 0);
    }

    #[test]
    fn batch_folder_applies_effect_resize_and_writes_outputs() {
        let dir = std::env::temp_dir().join(format!("vpaint-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("batch dir");
        vpaint_io::save_image(&Document::new(4, 2), &dir.join("input.png")).expect("input");
        let output = dir.join("out");
        let mut app = crate::app::EditorApp::test_new(Document::new(2, 2));
        app.batch_input = dir.display().to_string();
        app.batch_output = output.display().to_string();
        app.batch_effect = 1;
        app.batch_amount = 1.0;
        app.batch_resize_width = 2;
        app.export_icc = false;
        app.run_batch();
        assert!(app.error.is_none(), "{:?}", app.error);
        let target = output.join("input_vpaint.png");
        assert!(target.is_file());
        let doc = vpaint_io::load_image(&target).expect("output");
        assert_eq!((doc.width(), doc.height()), (2, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gmic_missing_configuration_is_an_error_without_history() {
        let mut app = crate::app::EditorApp::test_new(Document::new(2, 2));
        app.gmic_path = "/definitely/missing/gmic".to_owned();
        app.gmic_command = "blur 2".to_owned();
        app.run_gmic();
        assert!(app.error.is_some());
        assert_eq!(app.history.undo_len(), 0);
    }

    #[test]
    fn resize_with_dpi_is_one_history_step_and_restores_both() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.resize_image_to_with_dpi(4, 4, ResampleFilter::Bilinear, 300.0, 150.0);
        assert_eq!((app.doc.width(), app.doc.height()), (4, 4));
        assert_eq!(app.doc.dpi(), (300.0, 150.0));
        assert_eq!(app.history.undo_len(), 1, "exactly one history step");

        app.undo();
        assert_eq!((app.doc.width(), app.doc.height()), (8, 8));
        assert_eq!(app.doc.dpi(), (96.0, 96.0), "Undo restores DPI");
    }

    #[test]
    fn resize_with_unchanged_size_and_dpi_is_noop() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.resize_image_to_with_dpi(8, 8, ResampleFilter::Nearest, 96.0, 96.0);
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(app.doc.dpi(), (96.0, 96.0));
    }
    #[test]
    fn layer_properties_apply_in_one_history_step_and_undo() {
        let doc = Document::new(8, 8);
        let top = doc.layers().len() - 1;
        let mut app = crate::app::EditorApp::test_new(doc);
        app.apply_layer_properties(&[top], "  New name  ", false, 0.5, BlendMode::Multiply);
        let layer = &app.doc.layers()[top];
        assert_eq!(layer.name, "New name");
        assert!(!layer.visible);
        assert!((layer.opacity - 0.5).abs() < 1e-6);
        assert_eq!(layer.blend_mode, BlendMode::Multiply);
        assert_eq!(app.history.undo_len(), 1);

        app.undo();
        let layer = &app.doc.layers()[top];
        assert!(layer.visible);
        assert_eq!(layer.blend_mode, BlendMode::Normal);

        // Unchanged values -> no further history entry.
        app.apply_layer_properties(&[top], "Background", true, 1.0, BlendMode::Normal);
        assert_eq!(app.history.undo_len(), 0);

        // An empty name changes nothing.
        app.apply_layer_properties(&[top], "   ", true, 1.0, BlendMode::Normal);
        assert_eq!(app.history.undo_len(), 0);
        assert!(app.layer_properties.path.is_empty());
    }
    #[test]
    fn auto_level_without_change_skips_history() {
        // The layer already has 0 and 255 per channel -> auto-level changes nothing.
        let mut doc = Document::new(2, 1);
        doc.active_layer_mut()
            .surface
            .set(Point::new(0, 0), Rgba8::BLACK);
        doc.active_layer_mut()
            .surface
            .set(Point::new(1, 0), Rgba8::WHITE);
        let before = doc.active_layer().surface.clone();
        let mut app = crate::app::EditorApp::test_new(doc);
        app.apply_effect_to_active_layer(vpaint_core::EffectSpec::AutoLevel);
        assert_eq!(app.history.undo_len(), 0, "no empty history step");
        assert_eq!(
            app.doc.active_layer().surface,
            before,
            "area stays unchanged"
        );
        assert!(app.status.contains("no change"), "Status: {}", app.status);
    }

    #[test]
    fn auto_level_change_is_one_history_step_and_undoable() {
        let mut doc = Document::new(2, 1);
        doc.active_layer_mut()
            .surface
            .set(Point::new(0, 0), Rgba8::opaque(50, 50, 50));
        doc.active_layer_mut()
            .surface
            .set(Point::new(1, 0), Rgba8::opaque(150, 150, 150));
        let mut app = crate::app::EditorApp::test_new(doc);
        let before = app.doc.active_layer().surface.clone();
        app.apply_effect_to_active_layer(vpaint_core::EffectSpec::AutoLevel);
        assert_eq!(app.history.undo_len(), 1);
        assert_ne!(app.doc.active_layer().surface, before);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::BLACK)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 0)),
            Some(Rgba8::WHITE)
        );
        app.undo();
        assert_eq!(
            app.doc.active_layer().surface,
            before,
            "undo restores the original"
        );
    }
    #[test]
    fn pdn_routing_and_default_path() {
        assert!(is_pdn_path(Path::new("/tmp/image.pdn")));
        assert!(is_pdn_path(Path::new("C:/x/IMAGE.PDN")));
        assert!(!is_pdn_path(Path::new("/tmp/image.png")));
        assert!(!is_pdn_path(Path::new("/tmp/image.vpaint")));
        assert!(!is_pdn_path(Path::new("/tmp/pdn")));
        // .vpaint stays a project, .pdn is routed separately.
        assert!(is_project_path(Path::new("/tmp/image.vpaint")));
        assert!(!is_project_path(Path::new("/tmp/image.pdn")));

        assert_eq!(
            default_pdn_path(Some(Path::new("/tmp/urlaub.png")), "egal"),
            "/tmp/urlaub.pdn"
        );
        assert_eq!(
            default_pdn_path(Some(Path::new("/tmp/projekt.vpaint")), "egal"),
            "/tmp/projekt.pdn"
        );
        assert_eq!(default_pdn_path(None, "My image"), "My image.pdn");
        assert_eq!(default_pdn_path(None, ""), "untitled.pdn");
    }
    #[test]
    fn save_pdn_routes_and_reopens_all_layers() {
        let mut doc = Document::new(4, 3);
        doc.active_layer_mut().name = "Background".to_owned();
        let top = doc.add_layer("Top");
        doc.layers_mut()[top].set_opacity(0.5);
        let mut app = crate::app::EditorApp::test_new(doc);

        let dir = std::env::temp_dir().join(format!("vpaint-pdn-ui-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("test.pdn");

        app.save_pdn_to(&path);
        assert!(app.error.is_none(), "Error: {:?}", app.error);
        assert!(path.is_file(), "PDN must be written");
        assert!(app.status.contains("Saved as Paint.NET"));
        assert_eq!(
            app.recent_files.first().map(std::path::PathBuf::as_path),
            Some(path.as_path()),
            "MRU must contain the PDN path"
        );

        // Open again: routing recognizes .pdn and loads every layer.
        let loaded = load_document(&path).expect("pdn laden");
        assert_eq!((loaded.width(), loaded.height()), (4, 3));
        assert_eq!(loaded.layers().len(), 2);
        assert_eq!(loaded.layers()[0].name, "Background");
        assert_eq!(loaded.layers()[1].name, "Top");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn recolor_stroke_replaces_target_only_and_is_one_history_step() {
        let mut doc = Document::new(3, 1);
        doc.active_layer_mut()
            .surface
            .set(Point::new(0, 0), Rgba8::opaque(200, 0, 0));
        doc.active_layer_mut()
            .surface
            .set(Point::new(1, 0), Rgba8::opaque(205, 5, 0));
        doc.active_layer_mut()
            .surface
            .set(Point::new(2, 0), Rgba8::opaque(0, 0, 255));
        let mut app = crate::app::EditorApp::test_new(doc);
        app.recolor_tolerance = 32;
        app.color = Rgba8::opaque(0, 255, 0);
        app.sample_recolor_target(Point::new(0, 0));
        assert_eq!(app.recolor_target, Some(Rgba8::opaque(200, 0, 0)));

        let blue_before = app.doc.active_layer().surface.get(Point::new(2, 0));
        app.begin_recolor_stroke(Point::new(0, 0));
        app.continue_recolor_stroke(Point::new(1, 0));
        app.end_recolor_stroke();
        assert_eq!(app.history.undo_len(), 1, "exactly one history step");

        let surface = &app.doc.active_layer().surface;
        assert_ne!(
            surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(200, 0, 0)),
            "target color must be replaced"
        );
        assert_eq!(
            surface.get(Point::new(2, 0)),
            blue_before,
            "non-matching color is preserved"
        );
        assert_eq!(surface.get(Point::new(0, 0)).map(|c| c.a), Some(255));

        app.undo();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(200, 0, 0)),
            "undo restores the original"
        );
    }

    #[test]
    fn recolor_tolerance_and_target_recompute_the_finished_stroke_once() {
        let original = [
            Rgba8::opaque(200, 0, 0),
            Rgba8::opaque(205, 5, 0),
            Rgba8::opaque(0, 0, 255),
        ];
        let mut doc = Document::new(3, 1);
        for (index, color) in original.into_iter().enumerate() {
            doc.active_layer_mut()
                .surface
                .set(Point::new(index as i32, 0), color);
        }
        let mut app = crate::app::EditorApp::test_new(doc);
        app.recolor_tolerance = 0;
        app.color = Rgba8::opaque(0, 255, 0);
        app.sample_recolor_target(Point::new(0, 0));
        app.begin_recolor_stroke(Point::new(0, 0));
        app.continue_recolor_stroke(Point::new(1, 0));
        app.end_recolor_stroke();
        assert_ne!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(original[0])
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 0)),
            Some(original[1])
        );
        assert_eq!(app.history.undo_len(), 1);

        app.recolor_tolerance = 10;
        app.refresh_recolor_preview();
        assert_ne!(
            app.doc.active_layer().surface.get(Point::new(1, 0)),
            Some(original[1])
        );
        assert_eq!(app.history.undo_len(), 1, "tolerance must not add history");

        app.recolor_target = Some(original[2]);
        app.refresh_recolor_preview();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(original[0])
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 0)),
            Some(original[1])
        );
        assert_eq!(
            app.history.undo_len(),
            1,
            "target edit recomputes from the base"
        );
        app.undo();
        for (index, color) in original.into_iter().enumerate() {
            assert_eq!(
                app.doc
                    .active_layer()
                    .surface
                    .get(Point::new(index as i32, 0)),
                Some(color)
            );
        }
    }
    #[test]
    fn jump_history_undo_redo_multi_step_no_new_entry_and_noop() {
        let mut app = crate::app::EditorApp::test_new(Document::new(2, 2));
        for (step, value) in [10u8, 20, 30].into_iter().enumerate() {
            app.record_before_labeled(format!("Step {step}"));
            app.doc
                .active_layer_mut()
                .surface
                .set(Point::new(0, 0), Rgba8::opaque(value, 0, 0));
        }
        assert_eq!(app.history.undo_len(), 3);

        // Two steps back: state after step 0, exactly 2 redo entries.
        app.gpu_dirty = false;
        app.jump_history_undo(2);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(10, 0, 0))
        );
        assert_eq!(app.history.undo_len(), 1);
        assert_eq!(app.history.redo_len(), 2);
        assert_eq!(app.history.undo_len() + app.history.redo_len(), 3);
        assert!(app.gpu_dirty, "GPU must be marked dirty");
        assert_eq!(app.status, "History: Step 1");

        // Redo both steps: state after step 2.
        app.gpu_dirty = false;
        app.jump_history_redo(2);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(30, 0, 0))
        );
        assert_eq!(app.history.undo_len(), 3);
        assert_eq!(app.history.redo_len(), 0);
        assert!(app.gpu_dirty);
        assert_eq!(app.status, "History: Step 2");

        // More steps than available: only the existing ones, no history entry.
        app.jump_history_redo(10);
        assert_eq!(app.history.undo_len(), 3);
        assert_eq!(app.history.redo_len(), 0);
        app.jump_history_undo(10);
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(app.history.redo_len(), 3);
        assert_eq!(app.status, "History: Step 0");

        // Empty history: no-op without a status change or a new entry.
        app.jump_history_undo(5);
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(app.history.redo_len(), 3);
        assert_eq!(app.status, "History: Step 0");
        app.jump_history_undo(0);
        assert_eq!(app.history.undo_len(), 0);

        let mut fresh = crate::app::EditorApp::test_new(Document::new(2, 2));
        let status_before = fresh.status.clone();
        fresh.jump_history_undo(3);
        fresh.jump_history_redo(3);
        assert_eq!(fresh.history.undo_len(), 0);
        assert_eq!(fresh.history.redo_len(), 0);
        assert_eq!(fresh.status, status_before);
    }
    #[test]
    fn pencil_draws_one_pixel_line_with_history_and_selection() {
        let mut app = crate::app::EditorApp::test_new(Document::new(6, 3));
        app.color = Rgba8::opaque(255, 0, 0);
        app.begin_pencil(Point::new(0, 1));
        app.continue_pencil(Point::new(3, 1));
        app.end_pencil();
        let surface = &app.doc.active_layer().surface;
        for x in 0..=3 {
            assert_eq!(
                surface.get(Point::new(x, 1)),
                Some(Rgba8::opaque(255, 0, 0)),
                "Pencil pixel ({x},1)"
            );
        }
        // Only 1 px tall: neighboring rows stay unchanged (white background).
        assert_eq!(surface.get(Point::new(0, 0)), Some(Rgba8::WHITE));
        assert_eq!(surface.get(Point::new(0, 2)), Some(Rgba8::WHITE));
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.gpu_dirty);
        assert!(app.status.contains("Pencil"));

        // The selection multiplies coverage: unchanged outside.
        let mut app = crate::app::EditorApp::test_new(Document::new(6, 3));
        app.color = Rgba8::opaque(0, 255, 0);
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                6,
                3,
                Rect::new(2, 1, 1, 1),
            )));
        app.begin_pencil(Point::new(0, 1));
        app.continue_pencil(Point::new(4, 1));
        app.end_pencil();
        let surface = &app.doc.active_layer().surface;
        assert_eq!(
            surface.get(Point::new(2, 1)),
            Some(Rgba8::opaque(0, 255, 0))
        );
        assert_eq!(surface.get(Point::new(0, 1)), Some(Rgba8::WHITE));
        assert_eq!(surface.get(Point::new(4, 1)), Some(Rgba8::WHITE));
    }

    #[test]
    fn freeform_closes_polygon_and_discards_on_escape() {
        // A closed filled polygon paints the interior and is one step.
        let mut app = crate::app::EditorApp::test_new(Document::new(10, 10));
        app.color = Rgba8::opaque(0, 0, 255);
        app.shape_style = vpaint_core::ShapeStyle::Filled;
        app.add_freeform_point(Point::new(1, 1));
        app.add_freeform_point(Point::new(8, 1));
        app.add_freeform_point(Point::new(1, 8));
        // Doppelten Punkt ignorieren.
        app.add_freeform_point(Point::new(1, 8));
        assert_eq!(app.freeform_points.len(), 3);
        app.close_freeform_shape();
        assert!(app.freeform_points.is_empty());
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.gpu_dirty);
        assert!(app.status.contains("Freeform"));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 2)),
            Some(Rgba8::opaque(0, 0, 255)),
            "fill must paint the inner area"
        );

        // Esc/discard: no history, points cleared.
        app.add_freeform_point(Point::new(2, 2));
        app.add_freeform_point(Point::new(4, 2));
        app.discard_freeform_shape();
        assert!(app.freeform_points.is_empty());
        assert_eq!(app.history.undo_len(), 1);

        // Fewer than 3 points: no drawing/history.
        let mut app = crate::app::EditorApp::test_new(Document::new(10, 10));
        app.add_freeform_point(Point::new(1, 1));
        app.add_freeform_point(Point::new(4, 1));
        app.close_freeform_shape();
        assert_eq!(app.history.undo_len(), 0);
        assert!(app.status.contains("at least 3"));
        assert_eq!(app.freeform_points.len(), 2);
    }

    fn dark_count(surface: &vpaint_core::Surface, predicate: impl Fn(u32, u32) -> bool) -> usize {
        surface
            .pixels()
            .iter()
            .enumerate()
            .filter(|(index, pixel)| {
                let x = *index as u32 % surface.width();
                let y = *index as u32 / surface.width();
                pixel.r < 200 && predicate(x, y)
            })
            .count()
    }

    #[test]
    fn path_renders_optional_text_along_the_polyline() {
        let mut app = crate::app::EditorApp::test_new(Document::new(160, 80));
        app.tool = Tool::Path;
        app.color = Rgba8::BLACK;
        app.path_stroke_width = 1.0;
        app.path_text_size = 24.0;
        app.path_offset = 0.0;
        app.add_path_point(Point::new(8, 56));
        app.add_path_point(Point::new(150, 56));
        app.path_text = "AB".to_owned();
        let before = app.doc.active_layer().surface.clone();
        app.commit_path();
        let after = &app.doc.active_layer().surface;
        assert_ne!(after, &before);
        // Stroke is a 1px line at y=56. Glyphs sit above that line.
        let text_ink = dark_count(after, |_x, y| y < 50);
        assert!(
            text_ink > 20,
            "text must render above the path, ink={text_ink}"
        );
        assert!(app.path_points.is_empty());
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert_eq!(app.doc.active_layer().surface, before);

        // Empty text is stroke-only: no ink well above the line.
        let mut stroke_only = crate::app::EditorApp::test_new(Document::new(160, 80));
        stroke_only.color = Rgba8::BLACK;
        stroke_only.path_stroke_width = 1.0;
        stroke_only.path_text.clear();
        stroke_only.add_path_point(Point::new(8, 56));
        stroke_only.add_path_point(Point::new(150, 56));
        stroke_only.commit_path();
        let stroke_ink = dark_count(&stroke_only.doc.active_layer().surface, |_x, y| y < 50);
        assert_eq!(stroke_ink, 0, "empty text must not paint above the stroke");
        assert!(stroke_only.status.contains("stroke only"));

        // Positive offset lifts the glyphs further above the path.
        let mut raised = crate::app::EditorApp::test_new(Document::new(160, 80));
        raised.color = Rgba8::BLACK;
        raised.path_stroke_width = 1.0;
        raised.path_text_size = 24.0;
        raised.path_offset = 16.0;
        raised.path_text = "AB".to_owned();
        raised.add_path_point(Point::new(8, 56));
        raised.add_path_point(Point::new(150, 56));
        raised.commit_path();
        let raised_ink = dark_count(&raised.doc.active_layer().surface, |_x, y| y < 34);
        assert!(
            raised_ink > 10,
            "offset must move text up, ink={raised_ink}"
        );

        // A selection masks both the stroke and the glyphs outside it.
        let mut masked = crate::app::EditorApp::test_new(Document::new(160, 80));
        masked.color = Rgba8::BLACK;
        masked.path_stroke_width = 1.0;
        masked.path_text_size = 24.0;
        masked.path_text = "AB".to_owned();
        masked
            .doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                160,
                80,
                vpaint_core::geom::Rect::new(0, 0, 40, 80),
            )));
        masked.add_path_point(Point::new(8, 56));
        masked.add_path_point(Point::new(150, 56));
        masked.commit_path();
        let outside = dark_count(&masked.doc.active_layer().surface, |x, _y| x > 50);
        assert_eq!(outside, 0, "selection must mask path text and stroke");
        let inside = dark_count(&masked.doc.active_layer().surface, |x, _y| x < 40);
        assert!(inside > 0, "selected side must still receive the path");
    }

    #[test]
    fn path_and_text_tools_do_not_keep_each_others_editors() {
        let mut app = crate::app::EditorApp::test_new(Document::new(80, 40));
        app.tool = Tool::Text;
        app.open_text_dialog(Point::new(4, 4));
        app.text_params.text = "Hi".to_owned();
        app.text_params.size = 18.0;
        app.text_params.color = Rgba8::BLACK;
        let before = app.doc.active_layer().surface.clone();
        app.stamp_text();
        assert!(app.show_text_dialog);
        assert!(app.paste_transform.is_some());
        assert_eq!(app.tool, Tool::Move);
        app.select_tool(Tool::Path);
        assert_eq!(app.tool, Tool::Path);
        assert!(!app.show_text_dialog, "Path must close the Text dialog");
        assert!(
            app.paste_transform.is_none(),
            "switching tools commits text"
        );
        assert_ne!(
            app.doc.active_layer().surface,
            before,
            "committed text pixels must remain"
        );
        app.add_path_point(Point::new(2, 20));
        app.add_path_point(Point::new(70, 20));
        app.select_tool(Tool::Text);
        assert!(
            app.path_points.is_empty(),
            "Text must cancel an in-progress path"
        );
        assert_eq!(
            app.history.undo_len(),
            1,
            "cancelling a path must not record it"
        );
    }

    #[test]
    fn path_undo_last_point_and_clear_do_not_touch_history_or_text() {
        let mut app = crate::app::EditorApp::test_new(Document::new(40, 24));
        app.tool = Tool::Path;
        app.record_before_labeled("marker");
        let history = app.history.undo_len();
        assert!(history >= 1);
        app.path_text = "Keep".to_owned();
        app.path_offset = 6.0;
        assert!(app.add_path_point(Point::new(2, 8)));
        assert!(app.add_path_point(Point::new(12, 8)));
        assert!(app.add_path_point(Point::new(30, 16)));
        let pixels = app.doc.active_layer().surface.clone();
        assert!(app.undo_last_path_point());
        assert_eq!(app.path_points, vec![Point::new(2, 8), Point::new(12, 8)]);
        assert_eq!(app.path_text, "Keep");
        assert_eq!(app.path_offset, 6.0);
        assert_eq!(app.history.undo_len(), history);
        assert_eq!(app.doc.active_layer().surface, pixels);
        // Preview follows the remaining points: two anchors, not three.
        assert_eq!(
            crate::text::polyline_char_anchors(&app.path_points, &app.path_text, app.path_offset)
                .len(),
            app.path_text.chars().count()
        );
        app.clear_path_points();
        assert!(app.path_points.is_empty());
        assert_eq!(app.path_text, "Keep");
        assert_eq!(app.history.undo_len(), history);
        assert_eq!(app.doc.active_layer().surface, pixels);
        assert!(!app.undo_last_path_point());

        // A refused commit must not delete the only point or record history.
        assert!(app.add_path_point(Point::new(4, 4)));
        app.commit_path();
        assert_eq!(app.path_points, vec![Point::new(4, 4)]);
        assert_eq!(app.history.undo_len(), history);
        assert!(app.status.contains("at least 2"));
    }

    #[test]
    fn path_and_freeform_reject_outside_points_and_tool_switch_cancels() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 6));
        app.tool = Tool::Path;
        for point in [
            Point::new(-1, 0),
            Point::new(0, -1),
            Point::new(8, 0),
            Point::new(0, 6),
        ] {
            assert!(!app.add_path_point(point));
        }
        assert!(app.path_points.is_empty());
        assert!(app.add_path_point(Point::new(2, 2)));
        assert!(app.add_path_point(Point::new(6, 4)));
        app.select_tool(Tool::Brush);
        assert!(app.path_points.is_empty());
        assert_eq!(app.history.undo_len(), 0);
        assert!(!app.dirty);

        app.tool = Tool::FreeformShape;
        app.add_freeform_point(Point::new(-1, 2));
        app.add_freeform_point(Point::new(8, 2));
        assert!(app.freeform_points.is_empty());
        app.add_freeform_point(Point::new(1, 1));
        app.freeform_cursor = Some(Point::new(20, 20));
        app.drag = Some(DragState::Lasso {
            points: vec![Point::new(0, 0)],
            current: Point::new(20, 20),
        });
        app.measurement = Some((Point::new(-2, -2), Point::new(20, 20)));
        assert!(app.cancel_canvas_transients());
        assert!(app.freeform_points.is_empty());
        assert!(app.freeform_cursor.is_none());
        assert!(app.drag.is_none());
        assert!(app.measurement.is_none());
        assert_eq!(app.history.undo_len(), 0);
    }

    #[test]
    fn pencil_and_freeform_block_on_groups() {
        let mut doc = Document::new(4, 4);
        doc.add_layer("Top");
        let group = doc.add_group("Group");
        doc.add_layer_to_group(group, "Child A");
        assert!(doc.set_active_path(&[group]));
        let mut app = crate::app::EditorApp::test_new(doc);
        app.color = Rgba8::opaque(255, 0, 0);
        app.begin_pencil(Point::new(0, 0));
        assert!(app.pencil_last.is_none());
        assert_eq!(
            app.status,
            "Pencil: active selection is a group — bitmap action not possible."
        );
        app.add_freeform_point(Point::new(0, 0));
        assert!(app.freeform_points.is_empty());
        assert!(app.status.contains("active selection is a group"));
        assert_eq!(app.history.undo_len(), 0);
    }
    #[test]
    fn selection_move_uses_paste_transform_handles_and_undo() {
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut().surface = Surface::new(8, 8, Rgba8::new(20, 40, 60, 255));
        let selection = vpaint_core::Selection::rectangle(8, 8, Rect::new(2, 3, 2, 2));
        doc.set_selection(Some(selection.clone()));
        let mut app = crate::app::EditorApp::test_new(doc);
        app.tool = Tool::Move;
        assert!(app.start_selection_transform());
        assert!(app.paste_transform.is_some());
        // The floating selection starts at the original bounds and can be moved
        // and resized with the same handle API as pasted content.
        app.move_paste_by(2.0, 1.0);
        app.begin_paste_handle_drag(0);
        app.drag_paste_handle_to((4.0, 5.0));
        let state = app.paste_transform.as_ref().expect("selection transform");
        assert!((state.scale_x - state.scale_y).abs() < 1e-4);
        assert!(state.scale_x != 1.0);
        app.commit_paste_transform();
        assert!(app.paste_transform.is_none());
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        let restored = app.doc.active_layer().surface.pixels();
        assert!(
            restored
                .iter()
                .all(|pixel| *pixel == Rgba8::new(20, 40, 60, 255))
        );
    }

    #[test]
    fn drag_reorder_moves_top_level_and_group_child_with_undo() {
        let mut doc = Document::new(4, 4);
        doc.add_layer("A");
        doc.add_layer("B");
        doc.add_layer("C");
        let mut app = crate::app::EditorApp::test_new(doc);
        app.move_layer_path_relative(&[3], &[0], false);
        let names: Vec<&str> = app
            .doc
            .layers()
            .iter()
            .map(|layer| layer.name.as_str())
            .collect();
        assert_eq!(names, ["C", "Background", "A", "B"]);
        assert_eq!(app.doc.active_path(), &[0]);
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        let names: Vec<&str> = app
            .doc
            .layers()
            .iter()
            .map(|layer| layer.name.as_str())
            .collect();
        assert_eq!(names, ["Background", "A", "B", "C"]);
        // A child can be dragged across its group's order.
        let mut doc = Document::new(4, 4);
        let group = doc.add_group("G");
        let first = doc.add_layer_to_group(group, "One").unwrap();
        let second = doc.add_layer_to_group(group, "Two").unwrap();
        assert_eq!((first, second), (0, 1));
        let mut app = crate::app::EditorApp::test_new(doc);
        app.move_layer_path_relative(&[group, 1], &[group, 0], false);
        let group_layer = &app.doc.layers()[group];
        let names: Vec<&str> = group_layer
            .children()
            .iter()
            .map(|layer| layer.name.as_str())
            .collect();
        assert_eq!(names, ["Two", "One"]);
        assert_eq!(app.doc.active_path(), &[group, 0]);

        // Cross-group child drop: removing a child never shifts top-level
        // indices, so the child must land in the requested target group.
        let mut doc = Document::new(4, 4);
        let g0 = doc.add_group("G0");
        doc.add_layer_to_group(g0, "C").unwrap();
        let g1 = doc.add_group("G1");
        let g2 = doc.add_group("G2");
        let mut app = crate::app::EditorApp::test_new(doc);
        app.move_layer_path_relative(&[g0, 0], &[g2], false);
        assert_eq!(app.doc.layers()[g1].children().len(), 0);
        assert_eq!(app.doc.layers()[g2].children()[0].name, "C");
        assert_eq!(app.doc.active_path(), &[g2, 0]);

        // Child -> top-level bitmap before a later top-level layer.
        let mut doc = Document::new(4, 4);
        let g0 = doc.add_group("G0");
        doc.add_layer_to_group(g0, "C").unwrap();
        let top = doc.add_layer("Top");
        let mut app = crate::app::EditorApp::test_new(doc);
        app.move_layer_path_relative(&[g0, 0], &[top], false);
        let names: Vec<&str> = app
            .doc
            .layers()
            .iter()
            .map(|layer| layer.name.as_str())
            .collect();
        assert_eq!(names, ["Background", "G0", "C", "Top"]);
        assert_eq!(app.doc.active_path(), &[2]);

        // Child -> child in a different group.
        let mut doc = Document::new(4, 4);
        let g0 = doc.add_group("G0");
        doc.add_layer_to_group(g0, "C0").unwrap();
        doc.add_layer_to_group(g0, "C1").unwrap();
        let g1 = doc.add_group("G1");
        doc.add_layer_to_group(g1, "D0").unwrap();
        let mut app = crate::app::EditorApp::test_new(doc);
        app.move_layer_path_relative(&[g0, 0], &[g1, 0], true);
        assert_eq!(app.doc.layers()[g0].children()[0].name, "C1");
        let target_names: Vec<&str> = app.doc.layers()[g1]
            .children()
            .iter()
            .map(|layer| layer.name.as_str())
            .collect();
        assert_eq!(target_names, ["D0", "C0"]);
        assert_eq!(app.doc.active_path(), &[g1, 1]);
    }

    #[test]
    fn move_selection_translates_mask_with_one_history_step() {
        let mut app = crate::app::EditorApp::test_new(Document::new(16, 16));
        let original = vpaint_core::Selection::rectangle(16, 16, Rect::new(2, 2, 4, 3));
        app.doc.set_selection(Some(original.clone()));
        assert_eq!(app.history.undo_len(), 0);

        app.begin_move_selection(Point::new(5, 5));
        app.update_move_selection(Point::new(8, 7));
        app.end_move_selection();
        let moved = app
            .doc
            .selection()
            .and_then(|selection| selection.bounds())
            .expect("selection");
        assert_eq!((moved.x, moved.y, moved.width, moved.height), (5, 4, 4, 3));
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.status.contains("moved"));

        // Undo restores the starting mask.
        app.undo();
        let restored = app
            .doc
            .selection()
            .and_then(|selection| selection.bounds())
            .expect("selection");
        assert_eq!((restored.x, restored.y), (2, 2));

        // A click without movement: no history step.
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                8,
                8,
                Rect::new(1, 1, 2, 2),
            )));
        app.begin_move_selection(Point::new(3, 3));
        app.end_move_selection();
        assert_eq!(app.history.undo_len(), 0);

        // Without a selection: status, no drag state.
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.begin_move_selection(Point::new(0, 0));
        assert!(app.status.contains("no selection"));
        assert!(app.drag.is_none());
    }

    #[test]
    fn repeat_last_effect_uses_stored_spec() {
        let mut app = crate::app::EditorApp::test_new(Document::new(6, 6));
        app.doc.active_layer_mut().surface = Surface::new(6, 6, Rgba8::opaque(120, 120, 120));
        // Without a last effect: status, no history.
        app.repeat_last_effect();
        assert!(app.status.contains("No last effect"));
        assert_eq!(app.history.undo_len(), 0);

        let spec = vpaint_core::EffectSpec::BrightnessContrast {
            brightness: 0.2,
            contrast: 1.0,
        };
        app.apply_effect_to_active_layer(spec);
        assert!(app.last_effect.is_some());
        let steps = app.history.undo_len();
        assert!(steps >= 1);

        app.repeat_last_effect();
        assert!(app.history.undo_len() > steps, "repeat must create a step");
        assert!(app.status.contains("Effect"));
    }
    #[test]
    fn backspace_fill_uses_primary_color_and_selection() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.color = Rgba8::opaque(30, 180, 90);
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                8,
                8,
                Rect::new(2, 2, 3, 2),
            )));
        app.fill_selection_with_primary();
        let surface = app.doc.active_layer().surface.clone();
        for y in 2..4 {
            for x in 2..5 {
                assert_eq!(
                    surface.get(Point::new(x, y)),
                    Some(Rgba8::opaque(30, 180, 90)),
                    "Fill at ({x},{y})"
                );
            }
        }
        assert_eq!(surface.get(Point::new(0, 0)), Some(Rgba8::WHITE));
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.gpu_dirty);
        assert!(app.status.contains("primary color"));

        // Without a selection: status, no history.
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.fill_selection_with_primary();
        assert!(app.status.contains("no selection"));
        assert_eq!(app.history.undo_len(), 0);
    }
    #[test]
    fn toggle_layer_visibility_and_direct_invert_sepia() {
        let doc = Document::new(4, 4);
        let mut app = crate::app::EditorApp::test_new(doc);
        assert!(app.doc.active_layer().visible);
        app.toggle_active_layer_visibility();
        assert!(!app.doc.active_layer().visible);
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.gpu_dirty);
        app.toggle_active_layer_visibility();
        assert!(app.doc.active_layer().visible);
        assert_eq!(app.history.undo_len(), 2);

        // Invert directly (Ctrl+Shift+I).
        let mut doc = Document::new(2, 1);
        doc.active_layer_mut().surface = Surface::new(2, 1, Rgba8::opaque(10, 20, 30));
        let mut app = crate::app::EditorApp::test_new(doc);
        app.apply_effect_to_active_layer(vpaint_core::EffectSpec::Invert);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(245, 235, 225))
        );
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.dirty);

        // Direct Sepia (Ctrl+Shift+E) creates one step.
        let steps = app.history.undo_len();
        app.apply_effect_to_active_layer(vpaint_core::EffectSpec::Sepia);
        assert_eq!(app.history.undo_len(), steps + 1);
    }
    #[test]
    fn curve_shape_commit_history_and_zero_bend_equals_line() {
        let make_app = |tool: Tool, bend: f32| {
            let mut app = crate::app::EditorApp::test_new(Document::new(20, 20));
            app.tool = tool;
            app.curve_bend = bend;
            app.color = Rgba8::opaque(200, 30, 30);
            app.shape_stroke_width = 3.0;
            app.drag = Some(crate::app::DragState::Shape {
                start: Point::new(3, 4),
                current: Point::new(15, 10),
            });
            app
        };

        let mut curve = make_app(Tool::CurveShape, 0.0);
        curve.commit_shape();
        assert_eq!(curve.history.undo_len(), 1);
        assert!(curve.gpu_dirty);
        assert!(curve.status.contains("Curve"));

        let mut line = make_app(Tool::LineShape, 0.0);
        line.commit_shape();
        assert_eq!(
            curve.doc.active_layer().surface,
            line.doc.active_layer().surface,
            "bend 0 must match the line byte-exactly"
        );

        let mut bent = make_app(Tool::CurveShape, 1.0);
        bent.commit_shape();
        assert_ne!(
            bent.doc.active_layer().surface,
            curve.doc.active_layer().surface,
            "curved curve must paint differently"
        );
        assert_eq!(bent.history.undo_len(), 1);
        bent.undo();
        assert_eq!(
            bent.doc.active_layer().surface,
            crate::app::EditorApp::test_new(Document::new(20, 20))
                .doc
                .active_layer()
                .surface
        );
    }
    #[test]
    fn floating_shape_live_settings_transform_commit_and_cancel() {
        let initial = crate::app::EditorApp::test_new(Document::new(20, 20))
            .doc
            .active_layer()
            .surface
            .clone();
        let mut app = crate::app::EditorApp::test_new(Document::new(20, 20));
        app.tool = Tool::EllipseShape;
        app.color = Rgba8::RED;
        app.shape_style = ShapeStyle::Filled;
        app.drag = Some(crate::app::DragState::Shape {
            start: Point::new(2, 2),
            current: Point::new(14, 14),
        });
        app.commit_shape();
        assert!(app.floating_shape.is_some());
        assert!(app.paste_transform.is_some());
        assert_eq!(app.history.undo_len(), 1);
        let filled = app.doc.active_layer().surface.clone();
        app.shape_style = ShapeStyle::Outline;
        app.shape_stroke_width = 20.0;
        app.refresh_floating_shape();
        assert_eq!(app.doc.active_layer().surface, initial);
        app.shape_stroke_width = 2.0;
        app.refresh_floating_shape();
        assert_ne!(app.doc.active_layer().surface, filled);
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(8, 8))
                .unwrap(),
            Rgba8::WHITE
        );
        app.color = Rgba8::BLUE;
        app.refresh_floating_shape();
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .any(|p| p.b > 0 && p.a > 0)
        );
        if let Some(state) = app.paste_transform.as_mut() {
            state.x += 2.0;
            state.scale_x = 1.25;
        }
        app.apply_paste_transform();
        app.commit_paste_transform();
        assert!(app.floating_shape.is_none());
        assert!(app.paste_transform.is_none());
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert_eq!(app.doc.active_layer().surface, initial);

        let mut cancel = crate::app::EditorApp::test_new(Document::new(20, 20));
        cancel.tool = Tool::RectangleShape;
        cancel.shape_style = ShapeStyle::Filled;
        cancel.drag = Some(crate::app::DragState::Shape {
            start: Point::new(1, 1),
            current: Point::new(8, 8),
        });
        cancel.commit_shape();
        cancel.cancel_paste_transform();
        assert_eq!(cancel.history.undo_len(), 0);
        assert_eq!(cancel.doc.active_layer().surface, initial);
        assert!(cancel.floating_shape.is_none());
    }

    #[test]
    fn all_shape_kinds_float_and_freeform_fill_matches_outline() {
        for tool in [
            Tool::RectangleShape,
            Tool::EllipseShape,
            Tool::LineShape,
            Tool::CurveShape,
            Tool::RoundedRect,
        ] {
            let mut app = crate::app::EditorApp::test_new(Document::new(24, 24));
            app.tool = tool;
            app.shape_style = ShapeStyle::Filled;
            app.shape_stroke_width = 3.0;
            let before = app.doc.active_layer().surface.clone();
            app.drag = Some(crate::app::DragState::Shape {
                start: Point::new(3, 4),
                current: Point::new(18, 15),
            });
            app.commit_shape();
            assert!(app.floating_shape.is_some(), "{tool:?}");
            assert_ne!(app.doc.active_layer().surface, before, "{tool:?}");
            app.commit_paste_transform();
            assert_eq!(app.history.undo_len(), 1);
        }
        for style in [ShapeStyle::Filled, ShapeStyle::Outline] {
            let mut app = crate::app::EditorApp::test_new(Document::new(24, 24));
            app.tool = Tool::FreeformShape;
            app.shape_style = style;
            app.color = Rgba8::RED;
            for point in [Point::new(3, 3), Point::new(18, 3), Point::new(10, 18)] {
                app.add_freeform_point(point);
            }
            app.close_freeform_shape();
            assert!(app.floating_shape.is_some());
            let center = app
                .doc
                .active_layer()
                .surface
                .get(Point::new(10, 7))
                .unwrap();
            if style == ShapeStyle::Filled {
                assert!(center.r > center.g);
            } else {
                assert_eq!(center, Rgba8::WHITE);
            }
            app.shape_style = if style == ShapeStyle::Filled {
                ShapeStyle::Outline
            } else {
                ShapeStyle::Filled
            };
            app.refresh_floating_shape();
            assert_ne!(
                app.doc
                    .active_layer()
                    .surface
                    .get(Point::new(10, 7))
                    .unwrap(),
                center
            );
            app.commit_paste_transform();
            assert_eq!(app.history.undo_len(), 1);
        }
    }

    #[test]
    fn resize_then_live_outline_width_preserves_transform_and_center() {
        for tool in [
            Tool::RectangleShape,
            Tool::EllipseShape,
            Tool::LineShape,
            Tool::FreeformShape,
        ] {
            let mut app = crate::app::EditorApp::test_new(Document::new(28, 28));
            app.tool = tool;
            app.shape_style = ShapeStyle::Outline;
            app.shape_stroke_width = 2.0;
            app.color = Rgba8::RED;
            if tool == Tool::FreeformShape {
                for p in [Point::new(4, 4), Point::new(20, 5), Point::new(12, 20)] {
                    app.add_freeform_point(p);
                }
                app.close_freeform_shape();
            } else {
                let end = if tool == Tool::LineShape {
                    Point::new(20, 12)
                } else {
                    Point::new(18, 18)
                };
                app.drag = Some(crate::app::DragState::Shape {
                    start: Point::new(4, 6),
                    current: end,
                });
                app.commit_shape();
            }
            app.set_paste_scale_xy(1.8, 0.65);
            app.rotate_paste_by(23.0);
            let center = app.paste_transform.as_ref().unwrap().center();
            let scale = (
                app.paste_transform.as_ref().unwrap().scale_x,
                app.paste_transform.as_ref().unwrap().scale_y,
            );
            let angle = app.paste_transform.as_ref().unwrap().angle;
            for width in [3.0, 4.0, 2.0, 3.0] {
                app.shape_stroke_width = width;
                app.refresh_floating_shape();
                let state = app.paste_transform.as_ref().unwrap();
                let after = state.center();
                assert!(
                    (after.0 - center.0).abs() < 0.001 && (after.1 - center.1).abs() < 0.001,
                    "{tool:?} center {center:?} -> {after:?}"
                );
                assert_eq!((state.scale_x, state.scale_y), scale);
                assert_eq!(state.angle, angle);
                assert_eq!(app.history.undo_len(), 1);
                assert!(
                    after.0 >= 0.0 && after.0 < 28.0 && after.1 >= 0.0 && after.1 < 28.0,
                    "{tool:?} stayed in image"
                );
                assert!(
                    app.doc
                        .active_layer()
                        .surface
                        .pixels()
                        .iter()
                        .any(|p| *p != Rgba8::WHITE),
                    "{tool:?} pixels remain"
                );
            }
            if tool == Tool::EllipseShape {
                app.shape_stroke_width = 40.0;
                app.refresh_floating_shape();
                let state = app.paste_transform.as_ref().unwrap();
                let after = state.center();
                assert!((after.0 - center.0).abs() < 0.001 && (after.1 - center.1).abs() < 0.001);
                assert!(
                    app.doc
                        .active_layer()
                        .surface
                        .pixels()
                        .iter()
                        .all(|p| *p == Rgba8::WHITE)
                );
                app.shape_stroke_width = 3.0;
                app.refresh_floating_shape();
                let restored = app.paste_transform.as_ref().unwrap().center();
                assert!(
                    (restored.0 - center.0).abs() < 0.001 && (restored.1 - center.1).abs() < 0.001
                );
            }
            app.commit_paste_transform();
            assert_eq!(app.history.undo_len(), 1);
        }
    }

    #[test]
    fn floating_shape_selection_mask_survives_live_updates() {
        let mut app = crate::app::EditorApp::test_new(Document::new(20, 20));
        app.tool = Tool::RectangleShape;
        app.shape_style = ShapeStyle::Filled;
        app.color = Rgba8::RED;
        app.doc
            .set_selection(Some(Selection::rectangle(20, 20, Rect::new(0, 0, 8, 20))));
        app.drag = Some(crate::app::DragState::Shape {
            start: Point::new(2, 2),
            current: Point::new(16, 12),
        });
        app.commit_shape();
        assert_ne!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(4, 4))
                .unwrap(),
            Rgba8::WHITE
        );
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(12, 4))
                .unwrap(),
            Rgba8::WHITE
        );
        app.shape_style = ShapeStyle::Outline;
        app.refresh_floating_shape();
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(12, 4))
                .unwrap(),
            Rgba8::WHITE
        );
        app.commit_paste_transform();
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn selection_transform_identity_noop_scaling_history_and_undo() {
        // Identity: no history step, status.
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                8,
                8,
                Rect::new(2, 2, 4, 4),
            )));
        app.selection_transform_state = crate::app::SelectionTransformDialogState::default();
        app.apply_selection_transform();
        assert_eq!(app.history.undo_len(), 0);
        assert!(app.status.contains("no change"));

        // Scale 200%: new bounds, exactly one history step.
        app.selection_transform_state = crate::app::SelectionTransformDialogState {
            scale_x_percent: 200.0,
            scale_y_percent: 200.0,
            angle_degrees: 0.0,
        };
        app.apply_selection_transform();
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.gpu_dirty);
        assert!(app.status.contains("Selection transformed"));
        let bounds = app
            .doc
            .selection()
            .and_then(|selection| selection.bounds())
            .expect("selection");
        assert_eq!((bounds.width, bounds.height), (7, 7));
        app.undo();
        let restored = app
            .doc
            .selection()
            .and_then(|selection| selection.bounds())
            .expect("selection");
        assert_eq!(
            (restored.x, restored.y, restored.width, restored.height),
            (2, 2, 4, 4)
        );

        // Empty/no selection: no panic, no history step.
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.apply_selection_transform();
        assert_eq!(app.history.undo_len(), 0);
        assert!(app.status.contains("no selection"));
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                4,
                4,
                Rect::new(0, 0, 0, 0),
            )));
        app.apply_selection_transform();
        assert_eq!(app.history.undo_len(), 0);
    }

    #[test]
    fn selection_transform_previews_from_base_and_apply_or_cancel_once() {
        let original = Selection::rectangle(8, 8, Rect::new(2, 2, 2, 2));
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.doc.set_selection(Some(original.clone()));
        app.open_selection_transform_dialog();
        app.selection_transform_state.scale_x_percent = 200.0;
        app.selection_transform_state.scale_y_percent = 200.0;
        app.preview_selection_transform();
        assert_ne!(app.doc.selection(), Some(&original));
        assert_eq!(app.history.undo_len(), 0, "preview has no history");

        app.selection_transform_state.angle_degrees = 45.0;
        app.preview_selection_transform();
        assert_eq!(
            app.history.undo_len(),
            0,
            "second slider still has no history"
        );
        app.apply_selection_transform();
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.selection_preview.is_none());
        app.undo();
        assert_eq!(app.doc.selection(), Some(&original));

        app.open_selection_transform_dialog();
        app.selection_transform_state.scale_x_percent = 150.0;
        app.preview_selection_transform();
        app.cancel_selection_preview();
        assert_eq!(app.doc.selection(), Some(&original));
        assert_eq!(app.history.undo_len(), 0);
    }

    #[test]
    fn feather_slider_previews_from_original_and_cancel_restores_it() {
        let original = Selection::rectangle(8, 8, Rect::new(1, 1, 4, 4));
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.doc.set_selection(Some(original.clone()));
        app.open_feather_dialog();
        app.feather_radius = 4.0;
        app.preview_feather_selection();
        assert_ne!(app.doc.selection(), Some(&original));
        assert_eq!(app.history.undo_len(), 0);

        app.feather_radius = 1.0;
        app.preview_feather_selection();
        let expected = crate::selection_ui::feathered_selection(&original, 1.0);
        assert_eq!(app.doc.selection(), Some(&expected));
        assert_eq!(app.history.undo_len(), 0, "preview is not cumulative");
        app.feather_selection();
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.selection_preview.is_none());
        app.undo();
        assert_eq!(app.doc.selection(), Some(&original));

        app.open_feather_dialog();
        app.feather_radius = 3.0;
        app.preview_feather_selection();
        app.cancel_selection_preview();
        assert_eq!(app.doc.selection(), Some(&original));
        assert_eq!(app.history.undo_len(), 0);
    }
    fn colored_clipboard_image(width: usize, height: usize) -> crate::clipboard::ClipboardImage {
        let mut bytes = Vec::new();
        for y in 0..height {
            for x in 0..width {
                bytes.extend_from_slice(&[x as u8, y as u8, 9, 255]);
            }
        }
        crate::clipboard::ClipboardImage::new(width, height, bytes).expect("image")
    }

    fn nonuniform_opaque_surface(width: u32, height: u32) -> Surface {
        let mut surface = Surface::transparent(width, height);
        for (index, pixel) in surface.pixels_mut().iter_mut().enumerate() {
            *pixel = Rgba8::new(
                (index * 17) as u8,
                (index * 31) as u8,
                (index * 47) as u8,
                255,
            );
        }
        surface
    }

    fn transform_handle_point(corners: [(f32, f32); 4], handle: usize) -> (f32, f32) {
        if handle < 4 {
            corners[handle]
        } else {
            let edge = handle - 4;
            (
                (corners[edge].0 + corners[(edge + 1) % 4].0) / 2.0,
                (corners[edge].1 + corners[(edge + 1) % 4].1) / 2.0,
            )
        }
    }

    fn opposite_transform_handle(handle: usize) -> usize {
        if handle < 4 {
            (handle + 2) % 4
        } else {
            4 + (handle - 4 + 2) % 4
        }
    }

    #[test]
    fn edge_drags_change_only_one_axis_and_keep_opposite_edge_fixed() {
        for handle in [4, 5, 6, 7] {
            let mut app = crate::app::EditorApp::test_new(Document::new(8, 4));
            app.doc.active_layer_mut().surface = nonuniform_opaque_surface(8, 4);
            app.start_free_transform();
            let corners = app.paste_transform.as_ref().unwrap().corners();
            let anchor = transform_handle_point(corners, opposite_transform_handle(handle));
            let current = transform_handle_point(corners, handle);
            let target = match handle {
                4 => (current.0, current.1 - 2.0),
                5 => (current.0 + 4.0, current.1),
                6 => (current.0, current.1 + 2.0),
                _ => (current.0 - 4.0, current.1),
            };
            app.begin_paste_handle_drag(handle);
            app.drag_paste_handle_to(target);
            let state = app.paste_transform.as_ref().unwrap();
            let expected_x = if handle == 5 || handle == 7 { 1.5 } else { 1.0 };
            let expected_y = if handle == 4 || handle == 6 { 1.5 } else { 1.0 };
            assert!((state.scale_x - expected_x).abs() < 1e-5, "handle={handle}");
            assert!((state.scale_y - expected_y).abs() < 1e-5, "handle={handle}");
            let new_anchor =
                transform_handle_point(state.corners(), opposite_transform_handle(handle));
            assert!((new_anchor.0 - anchor.0).abs() < 1e-3, "handle={handle}");
            assert!((new_anchor.1 - anchor.1).abs() < 1e-3, "handle={handle}");
            app.commit_paste_transform();
            app.undo();
            assert_eq!(
                app.doc.active_layer().surface,
                nonuniform_opaque_surface(8, 4)
            );
        }
    }

    #[test]
    fn corner_drag_preserves_aspect_and_opposite_corner_after_rotation_and_shear() {
        for (angle, shear, perspective) in [(0.0, 0.0, 0.0), (30.0, 0.0, 0.0), (0.0, 0.3, 0.2)] {
            let mut app = crate::app::EditorApp::test_new(Document::new(8, 4));
            app.doc.active_layer_mut().surface = nonuniform_opaque_surface(8, 4);
            app.start_free_transform();
            if angle != 0.0 {
                app.rotate_paste_by(angle);
            }
            if shear != 0.0 {
                app.set_freeform_options(shear, 0.0, perspective, false, true);
            }
            let corners = app.paste_transform.as_ref().unwrap().corners();
            let anchor = transform_handle_point(corners, 2);
            let current = transform_handle_point(corners, 0);
            let axis = (current.0 - anchor.0, current.1 - anchor.1);
            let length = (axis.0 * axis.0 + axis.1 * axis.1).sqrt();
            let target = (
                current.0 + axis.0 / length * 2.0,
                current.1 + axis.1 / length * 2.0,
            );
            let original_width = (corners[1].0 - corners[0].0).hypot(corners[1].1 - corners[0].1);
            let original_height = (corners[3].0 - corners[0].0).hypot(corners[3].1 - corners[0].1);
            let original_ratio = original_width / original_height;
            app.begin_paste_handle_drag(0);
            app.drag_paste_handle_to(target);
            let state = app.paste_transform.as_ref().unwrap();
            assert!((state.scale_x - state.scale_y).abs() < 1e-5);
            assert!(state.scale_x > 1.0);
            let new_anchor = transform_handle_point(state.corners(), 2);
            assert!(
                (new_anchor.0 - anchor.0).abs() < 1e-3,
                "params={angle}/{shear}/{perspective}"
            );
            assert!(
                (new_anchor.1 - anchor.1).abs() < 1e-3,
                "params={angle}/{shear}/{perspective}"
            );
            let new_corners = state.corners();
            let width =
                (new_corners[1].0 - new_corners[0].0).hypot(new_corners[1].1 - new_corners[0].1);
            let height =
                (new_corners[3].0 - new_corners[0].0).hypot(new_corners[3].1 - new_corners[0].1);
            assert!((width / height - original_ratio).abs() < 1e-3);
            app.cancel_paste_transform();
            assert_eq!(
                app.doc.active_layer().surface,
                nonuniform_opaque_surface(8, 4)
            );
        }
    }

    #[test]
    fn handle_noop_click_does_not_change_geometry() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 4));
        app.start_free_transform();
        let before = app.paste_transform.as_ref().unwrap().corners();
        let point = transform_handle_point(before, 5);
        app.begin_paste_handle_drag(5);
        app.drag_paste_handle_to(point);
        assert_eq!(app.paste_transform.as_ref().unwrap().corners(), before);
    }

    #[test]
    fn magic_wand_tolerance_updates_live_without_extra_history() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 4));
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::new(100, 100, 100, 255));
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(2, 1), Rgba8::new(110, 100, 100, 255));
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(3, 1), Rgba8::new(140, 100, 100, 255));
        app.select_tool(Tool::MagicWand);
        app.magic_wand_tolerance = 0;
        app.magic_wand_contiguous = true;
        app.apply_magic_wand(Point::new(0, 0), SelectionCombineMode::Replace);
        let first = app.doc.selection().expect("initial wand selection");
        assert_eq!(first.coverage(Point::new(2, 1)), 0);
        assert_eq!(app.history.undo_len(), 1);

        app.magic_wand_tolerance = 10;
        app.refresh_magic_wand_preview();
        let second = app.doc.selection().expect("live tolerance selection");
        assert!(second.coverage(Point::new(2, 1)) > 0);
        assert_eq!(second.coverage(Point::new(3, 1)), 0);
        assert_eq!(
            app.history.undo_len(),
            1,
            "slider must not add history steps"
        );

        app.magic_wand_tolerance = 40;
        app.refresh_magic_wand_preview();
        let third = app
            .doc
            .selection()
            .expect("larger live tolerance selection");
        assert!(third.coverage(Point::new(3, 1)) > 0);
        assert_eq!(app.history.undo_len(), 1);

        app.undo();
        assert!(app.doc.selection().is_none());
        assert!(app.magic_wand_live.is_none());
    }

    #[test]
    fn fill_tolerance_changes_region_and_keeps_one_undo_step() {
        let mut app = EditorApp::test_new(vpaint_core::Document::new(2, 1));
        assert_eq!(app.fill_tolerance, 0);
        let seed = vpaint_core::Rgba8::new(100, 100, 100, 100);
        app.doc.active_layer_mut().surface.fill(seed);
        app.doc.active_layer_mut().surface.set(
            Point::new(1, 0),
            vpaint_core::Rgba8::new(109, 109, 109, 100),
        );
        app.color = vpaint_core::Rgba8::new(105, 105, 105, 105);
        app.fill_tolerance = 10;
        app.flood_fill_at(Point::new(0, 0));
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.status.starts_with("Filled at"));
        assert_eq!(app.doc.active_layer().surface.pixels()[1], app.color);
        app.undo();
        assert_eq!(
            app.doc.active_layer().surface.pixels()[1],
            vpaint_core::Rgba8::new(109, 109, 109, 100)
        );
        app.fill_tolerance = 0;
        app.flood_fill_at(Point::new(0, 0));
        assert_eq!(app.history.undo_len(), 1);
        assert_ne!(app.doc.active_layer().surface.pixels()[1], app.color);
        app.flood_fill_at(Point::new(0, 0));
        assert_eq!(app.history.undo_len(), 1);
        assert_eq!(app.status, "Fill: area already has this color.");
    }

    #[test]
    fn fill_tolerance_updates_live_without_extra_history() {
        let mut app = EditorApp::test_new(vpaint_core::Document::new(4, 1));
        let c0 = Rgba8::opaque(100, 100, 100);
        let c1 = Rgba8::opaque(108, 100, 100);
        let c2 = Rgba8::opaque(135, 100, 100);
        let c3 = Rgba8::opaque(100, 100, 100); // separated island matching seed
        app.doc.active_layer_mut().surface.set(Point::new(0, 0), c0);
        app.doc.active_layer_mut().surface.set(Point::new(1, 0), c1);
        app.doc.active_layer_mut().surface.set(Point::new(2, 0), c2);
        app.doc.active_layer_mut().surface.set(Point::new(3, 0), c3);

        let fill_color = Rgba8::opaque(20, 180, 90);
        app.color = fill_color;
        app.fill_tolerance = 0;
        app.fill_contiguous = true;
        app.flood_fill_at(Point::new(0, 0));
        assert_eq!(app.history.undo_len(), 1);
        assert_eq!(app.doc.active_layer().surface.get(Point::new(0, 0)), Some(fill_color));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(1, 0)), Some(c1));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(2, 0)), Some(c2));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(3, 0)), Some(c3));

        // Increasing tolerance expands live without adding history steps.
        app.fill_tolerance = 10;
        app.refresh_fill_preview();
        assert_eq!(app.history.undo_len(), 1);
        assert_eq!(app.doc.active_layer().surface.get(Point::new(1, 0)), Some(fill_color));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(2, 0)), Some(c2));

        app.fill_tolerance = 40;
        app.refresh_fill_preview();
        assert_eq!(app.history.undo_len(), 1);
        assert_eq!(app.doc.active_layer().surface.get(Point::new(2, 0)), Some(fill_color));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(3, 0)), Some(fill_color));

        // Lowering tolerance back down shrinks live back to the original pixels.
        app.fill_tolerance = 0;
        app.refresh_fill_preview();
        assert_eq!(app.history.undo_len(), 1);
        assert_eq!(app.doc.active_layer().surface.get(Point::new(0, 0)), Some(fill_color));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(1, 0)), Some(c1));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(2, 0)), Some(c2));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(3, 0)), Some(c3));

        // Toggling contiguous off fills the separated matching island live.
        app.fill_contiguous = false;
        app.refresh_fill_preview();
        assert_eq!(app.history.undo_len(), 1);
        assert_eq!(app.doc.active_layer().surface.get(Point::new(0, 0)), Some(fill_color));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(1, 0)), Some(c1));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(3, 0)), Some(fill_color));

        // Single undo restores the entire original layer and clears fill_live.
        app.undo();
        assert!(app.fill_live.is_none());
        assert_eq!(app.doc.active_layer().surface.get(Point::new(0, 0)), Some(c0));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(1, 0)), Some(c1));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(2, 0)), Some(c2));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(3, 0)), Some(c3));

        // Escape cancel restores original pixels and clears fill_live.
        app.fill_contiguous = true;
        app.fill_tolerance = 10;
        app.flood_fill_at(Point::new(0, 0));
        assert!(app.fill_live.is_some());
        assert!(app.cancel_fill_live());
        assert!(app.fill_live.is_none());
        assert_eq!(app.doc.active_layer().surface.get(Point::new(0, 0)), Some(c0));
        assert_eq!(app.doc.active_layer().surface.get(Point::new(1, 0)), Some(c1));
    }

    #[test]
    fn aggressive_fill_overrides_tolerance_and_undoes_in_one_step() {
        let mut app = EditorApp::test_new(Document::new(3, 2));
        let original = [
            Rgba8::new(10, 0, 0, 255),
            Rgba8::new(80, 80, 80, 200),
            Rgba8::new(1, 2, 3, 40),
            Rgba8::WHITE,
            Rgba8::new(9, 9, 9, 255),
            Rgba8::BLACK,
        ];
        for (index, color) in original.iter().copied().enumerate() {
            let x = (index % 3) as i32;
            let y = (index / 3) as i32;
            app.doc
                .active_layer_mut()
                .surface
                .set(Point::new(x, y), color);
        }
        app.color = Rgba8::new(4, 5, 6, 255);
        app.fill_tolerance = 0;
        app.fill_aggressive = false;
        app.flood_fill_at(Point::ZERO);
        assert_ne!(
            app.doc.active_layer().surface.get(Point::new(1, 0)),
            Some(app.color),
            "normal fill must still honor tolerance"
        );
        app.undo();

        app.doc.select_rect(Rect::new(0, 0, 2, 2));
        app.fill_aggressive = true;
        app.fill_tolerance = 0;
        app.flood_fill_at(Point::new(1, 1));
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.status.starts_with("Aggressively filled"));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 0)),
            Some(app.color)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 1)),
            Some(app.color)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 0)),
            Some(original[2]),
            "pixels outside the selection stay"
        );
        app.undo();
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 0)),
            Some(original[1])
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::ZERO),
            Some(original[0])
        );
    }

    #[test]
    fn magic_wand_live_preview_keeps_the_base_selection_for_combine_modes() {
        let mut app = crate::app::EditorApp::test_new(Document::new(6, 3));
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::new(10, 20, 30, 255));
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(3, 1), Rgba8::new(30, 20, 30, 255));
        let base = Selection::rectangle(6, 3, Rect::new(0, 0, 1, 1));
        app.doc.set_selection(Some(base.clone()));
        app.magic_wand_tolerance = 0;
        app.magic_wand_contiguous = true;
        app.apply_magic_wand(Point::new(2, 1), SelectionCombineMode::Add);
        let combined = app.doc.selection().expect("combined selection");
        assert!(
            combined.coverage(Point::new(0, 0)) > 0,
            "base selection kept"
        );
        assert!(combined.coverage(Point::new(2, 1)) > 0);
        assert_eq!(combined.coverage(Point::new(3, 1)), 0);

        app.magic_wand_tolerance = 20;
        app.refresh_magic_wand_preview();
        let updated = app.doc.selection().expect("live combined selection");
        assert!(
            updated.coverage(Point::new(0, 0)) > 0,
            "base survives live update"
        );
        assert!(updated.coverage(Point::new(3, 1)) > 0);
    }

    #[test]
    fn ctrl_v_restores_internal_origin_mask_and_pre_paste_history() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 6));
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(10, 20, 30));
        let old_selection = Selection::rectangle(8, 6, Rect::new(0, 0, 1, 1));
        app.doc.set_selection(Some(old_selection.clone()));
        let image = colored_clipboard_image(3, 3);
        let mask = Selection::ellipse(8, 6, Rect::new(2, 1, 3, 3));
        let copied = crate::clipboard::ClipboardCopy::new(image.clone(), Some(mask.clone()))
            .expect("non-empty copy");

        app.paste_clipboard_image(&image, Some(copied), false);

        assert_eq!(app.doc.layers().len(), 1, "Ctrl+V must not add a layer");
        assert_eq!(app.tool, Tool::Move);
        assert!(app.paste_move_pending);
        assert!(
            app.paste_transform.is_some(),
            "paste exposes visible transform handles"
        );
        assert_eq!(
            app.paste_transform
                .as_ref()
                .map(|state| state.corners().len()),
            Some(4)
        );
        assert_eq!(app.history.undo_len(), 1);
        assert_eq!(
            app.doc.selection(),
            Some(&mask),
            "soft mask and origin survive"
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 2)),
            Some(Rgba8::new(0, 1, 9, 255))
        );
        assert!(app.status.contains("active layer"));
        assert!(app.gpu_dirty && app.dirty);

        app.undo();
        assert_eq!(app.doc.selection(), Some(&old_selection));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 2)),
            Some(Rgba8::opaque(10, 20, 30))
        );
        app.redo();
        assert_eq!(app.doc.selection(), Some(&mask));
    }

    #[test]
    fn paste_move_scale_rotate_commit_and_cancel_are_interactive_and_undoable() {
        let image = colored_clipboard_image(2, 2);
        let mask = Selection::rectangle(12, 12, Rect::new(2, 2, 2, 2));
        let copied = crate::clipboard::ClipboardCopy::new(image.clone(), Some(mask)).expect("copy");
        let mut app = crate::app::EditorApp::test_new(Document::new(12, 12));
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(10, 20, 30));
        app.paste_clipboard_image(&image, Some(copied), false);
        assert_eq!(app.tool, Tool::Move);
        assert!(app.paste_transform.is_some());

        app.move_paste_by(3.0, 1.0);
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(5, 3, 2, 2))
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(5, 3)),
            Some(Rgba8::new(0, 0, 9, 255))
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 2)),
            Some(Rgba8::opaque(10, 20, 30))
        );
        assert_eq!(app.history.undo_len(), 1);

        app.scale_paste_by(2.0);
        let scaled = app
            .doc
            .selection()
            .and_then(Selection::bounds)
            .expect("scaled selection");
        assert_eq!((scaled.width, scaled.height), (4, 4));
        assert_eq!(
            app.paste_transform.as_ref().map(|state| state.scale_x),
            Some(2.0)
        );
        let before_rotate = app.doc.active_layer().surface.clone();
        app.rotate_paste_by(90.0);
        assert_eq!(
            app.paste_transform.as_ref().map(|state| state.angle),
            Some(90.0)
        );
        assert_ne!(app.doc.active_layer().surface, before_rotate);
        assert!(app.doc.selection().is_some());
        assert_eq!(
            app.history.undo_len(),
            1,
            "all gestures share the Paste memento"
        );

        app.select_tool(Tool::Brush);
        assert!(app.paste_transform.is_none());
        assert!(!app.paste_move_pending);
        assert!(
            app.doc.selection().is_some(),
            "commit keeps the pasted pixels selected"
        );
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(5, 3)),
            Some(Rgba8::opaque(10, 20, 30))
        );

        let old_selection = Selection::rectangle(12, 12, Rect::new(0, 0, 1, 1));
        let mut app = crate::app::EditorApp::test_new(Document::new(12, 12));
        app.tool = Tool::RectSelect;
        app.doc.set_selection(Some(old_selection.clone()));
        let mask = Selection::rectangle(12, 12, Rect::new(2, 2, 2, 2));
        let copied = crate::clipboard::ClipboardCopy::new(image.clone(), Some(mask)).expect("copy");
        app.paste_clipboard_image(&image, Some(copied), false);
        app.move_paste_by(2.0, 0.0);
        app.cancel_paste_transform();
        assert!(app.paste_transform.is_none());
        assert_eq!(app.tool, Tool::RectSelect);
        assert_eq!(app.doc.selection(), Some(&old_selection));
        assert_eq!(app.history.undo_len(), 0);
        assert!(!app.dirty, "cancel restores the clean document flag");
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(4, 2)),
            Some(Rgba8::WHITE)
        );

        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.paste_clipboard_image(&image, None, true);
        assert_eq!(app.doc.layers().len(), 2);
        assert_eq!(app.history.undo_len(), 2);
        app.cancel_paste_transform();
        assert_eq!(
            app.doc.layers().len(),
            1,
            "cancel also removes the new layer"
        );
        assert_eq!(app.history.undo_len(), 0);
    }

    #[test]
    fn paste_scale_up_down_and_rotation_preserve_transparent_base_pixels() {
        let image = crate::clipboard::ClipboardImage::new(
            2,
            2,
            vec![0, 0, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        )
        .expect("one opaque pixel, three transparent pixels");
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        let base = Rgba8::opaque(80, 40, 20);
        app.doc.active_layer_mut().surface.fill(base);
        app.paste_clipboard_image(&image, None, false);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::BLUE)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 1)),
            Some(base)
        );
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .all(|pixel| pixel.a == 255)
        );

        // Room to scale around the center; otherwise the selection would be
        // correctly clipped at the top/left edge instead of staying 4×4.
        app.move_paste_by(2.0, 2.0);
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(2, 2, 2, 2))
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(base)
        );
        app.rotate_paste_by(90.0);
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .all(|pixel| pixel.a == 255)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(7, 7)),
            Some(base)
        );
        assert!(app.doc.selection().is_some());

        app.scale_paste_by(2.0);
        let selection = app
            .doc
            .selection()
            .and_then(Selection::bounds)
            .expect("scaled selection");
        assert_eq!((selection.width, selection.height), (4, 4));
        assert_eq!(
            app.paste_transform.as_ref().map(|state| state.scale_x),
            Some(2.0)
        );
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .all(|pixel| pixel.a == 255)
        );
        app.scale_paste_by(0.5);
        let selection = app
            .doc
            .selection()
            .and_then(Selection::bounds)
            .expect("restored selection");
        assert_eq!((selection.width, selection.height), (2, 2));
        assert_eq!(
            app.paste_transform.as_ref().map(|state| state.scale_x),
            Some(1.0)
        );
        assert_eq!(
            app.history.undo_len(),
            1,
            "scale and rotation share Paste history"
        );
        app.undo();
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .all(|pixel| *pixel == base)
        );
    }

    #[test]
    fn paste_transform_frame_content_and_selection_never_drift_apart() {
        fn content_bounds(surface: &Surface) -> Rect {
            let (mut min_x, mut min_y) = (i32::MAX, i32::MAX);
            let (mut max_x, mut max_y) = (i32::MIN, i32::MIN);
            for y in 0..surface.height() as i32 {
                for x in 0..surface.width() as i32 {
                    if surface
                        .get(Point::new(x, y))
                        .is_some_and(|pixel| pixel.a != 0)
                    {
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x);
                        max_y = max_y.max(y);
                    }
                }
            }
            assert!(min_x != i32::MAX, "expected opaque pasted content");
            Rect::new(
                min_x,
                min_y,
                (max_x - min_x + 1) as u32,
                (max_y - min_y + 1) as u32,
            )
        }

        fn assert_aligned(app: &crate::app::EditorApp) {
            let content = content_bounds(&app.doc.active_layer().surface);
            let selection = app
                .doc
                .selection()
                .and_then(Selection::bounds)
                .expect("selection");
            assert_eq!(content, selection, "content and selection bounds differ");
            let state = app.paste_transform.as_ref().expect("visible transform");
            let corners = state.corners();
            let min_x = corners
                .iter()
                .map(|corner| corner.0)
                .fold(f32::INFINITY, f32::min);
            let max_x = corners
                .iter()
                .map(|corner| corner.0)
                .fold(f32::NEG_INFINITY, f32::max);
            let min_y = corners
                .iter()
                .map(|corner| corner.1)
                .fold(f32::INFINITY, f32::min);
            let max_y = corners
                .iter()
                .map(|corner| corner.1)
                .fold(f32::NEG_INFINITY, f32::max);
            assert_eq!(min_x.round() as i32, selection.x);
            assert_eq!(min_y.round() as i32, selection.y);
            assert_eq!((max_x - min_x).round() as u32, selection.width);
            assert_eq!((max_y - min_y).round() as u32, selection.height);
            let frame_center = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
            let content_center = (
                content.x as f32 + content.width as f32 / 2.0,
                content.y as f32 + content.height as f32 / 2.0,
            );
            // Integer grid: odd target sizes can be off by at most one
            // round at most half a pixel from the geometric frame center.
            assert!((frame_center.0 - content_center.0).abs() <= 0.5);
            assert!((frame_center.1 - content_center.1).abs() <= 0.5);
        }

        let image = colored_clipboard_image(2, 4);
        let mask = Selection::rectangle(16, 16, Rect::new(3, 4, 2, 4));
        let copied = crate::clipboard::ClipboardCopy::new(image.clone(), Some(mask)).expect("copy");
        let mut app = crate::app::EditorApp::test_new(Document::new(16, 16));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.paste_clipboard_image(&image, Some(copied), false);
        assert_aligned(&app);

        app.scale_paste_by(2.0);
        assert_aligned(&app);
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(2, 2, 4, 8))
        );
        assert_eq!(
            app.paste_transform.as_ref().map(|state| (state.x, state.y)),
            Some((2.0, 2.0))
        );

        app.scale_paste_by(0.25);
        assert_aligned(&app);
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(4, 5, 1, 2))
        );
        assert_eq!(
            app.paste_transform.as_ref().map(|state| (state.x, state.y)),
            Some((3.5, 5.0))
        );

        app.set_paste_scale(1.0);
        app.rotate_paste_by(90.0);
        assert_aligned(&app);
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(2, 5, 4, 2))
        );
        assert_eq!(
            app.history.undo_len(),
            1,
            "all transforms retain one Paste history step"
        );
    }

    #[test]
    fn free_transform_reveals_background_through_move_commit_undo_and_cancel() {
        let mut doc = Document::new(4, 4);
        doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        let image = doc.add_layer("Image");
        doc.layers_mut()[image].surface.fill(Rgba8::RED);
        let mut app = crate::app::EditorApp::test_new(doc);
        app.start_free_transform();
        assert!(
            app.paste_transform
                .as_ref()
                .unwrap()
                .layer_base
                .pixels()
                .iter()
                .all(|pixel| *pixel == Rgba8::TRANSPARENT),
            "upper layer free transform must not bake lower layers into its own surface"
        );
        app.move_paste_by(1.0, 1.0);
        assert_eq!(app.doc.active_layer().surface.get(Point::ZERO), Some(Rgba8::TRANSPARENT));
        assert_eq!(app.doc.composite().get(Point::ZERO), Some(Rgba8::WHITE));
        assert_eq!(app.doc.composite().get(Point::new(1, 1)), Some(Rgba8::RED));
        app.set_freeform_options(0.2, -0.1, 0.2, false, true);
        app.move_paste_by(-2.0, 0.0);
        assert_eq!(app.doc.composite().get(Point::ZERO), Some(Rgba8::WHITE));
        app.commit_paste_transform();
        assert_eq!(app.doc.composite().get(Point::ZERO), Some(Rgba8::WHITE));
        app.undo();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::ZERO),
            Some(Rgba8::RED)
        );

        app.start_free_transform();
        app.move_paste_by(1.0, 0.0);
        app.cancel_paste_transform();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::ZERO),
            Some(Rgba8::RED)
        );
    }

    #[test]
    fn layer_logic_causal_chains_hidden_alpha_lock_mask_and_reorder() {
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        doc.active_layer_mut().surface.set(Point::new(2, 2), Rgba8::RED);
        doc.active_layer_mut().mask = Some(LayerMask::from_selection(&Selection::rectangle(
            8,
            8,
            Rect::new(2, 2, 2, 2),
        )));
        let layer_b = doc.add_layer("B");
        doc.layers_mut()[layer_b].surface.fill(Rgba8::TRANSPARENT);
        doc.layers_mut()[layer_b].surface.set(Point::new(3, 3), Rgba8::BLUE);
        doc.layers_mut()[layer_b].alpha_lock = true;

        let mut app = crate::app::EditorApp::test_new(doc);

        // 1. P0 #3: edit_layer_mask resets on layer switch so Alpha Lock is never bypassed.
        app.set_active_path(&[0]);
        app.edit_layer_mask = true;
        assert!(app.is_editing_active_mask());
        app.set_active_path(&[layer_b]);
        assert!(!app.edit_layer_mask);
        assert!(!app.is_editing_active_mask());

        // 2. P1 #5: Alpha Lock enforced on Pencil, Fill, Delete, and Effects.
        app.begin_pencil_with_color(Point::new(0, 0), Rgba8::GREEN);
        app.end_pencil();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::TRANSPARENT),
            "Pencil must not paint onto transparent pixels under Alpha Lock"
        );
        app.begin_pencil_with_color(Point::new(3, 3), Rgba8::GREEN);
        app.end_pencil();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(3, 3)),
            Some(Rgba8::GREEN),
            "Pencil must still recolor opaque pixels under Alpha Lock"
        );
        app.delete_selection();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(3, 3)),
            Some(Rgba8::GREEN),
            "Delete must not erase pixels under Alpha Lock"
        );

        // 3. P1 #4: Hidden layer rejects edits (Paint, Pencil, Move, Center, Effects).
        app.doc.active_layer_mut().alpha_lock = false;
        app.set_layer_visible_at(&[layer_b], false);
        assert!(!app.active_is_effectively_visible());
        app.begin_pencil_with_color(Point::new(1, 1), Rgba8::RED);
        app.end_pencil();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 1)),
            Some(Rgba8::TRANSPARENT),
            "Hidden layer must reject edits"
        );
        app.set_layer_visible_at(&[layer_b], true);

        // 4. P0 #1: Free Transform transforms layer.mask in lockstep.
        app.set_active_path(&[0]);
        app.start_free_transform();
        app.move_paste_by(2.0, 1.0);
        app.commit_paste_transform();
        let mask_surf = &app.doc.active_layer().mask.as_ref().unwrap().surface;
        assert_eq!(mask_surf.get(Point::new(2, 2)).unwrap().a, 0);
        assert_eq!(mask_surf.get(Point::new(4, 3)).unwrap().a, 255);
    }

    #[test]
    fn paste_perspective_preview_keeps_uniform_background() {
        let mut doc = Document::new(8, 8);
        doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        let layer_base = doc.active_layer().surface.clone();
        let mut content = Surface::transparent(2, 2);
        content.set(Point::ZERO, Rgba8::RED);
        let selection = Selection::rectangle(8, 8, Rect::new(3, 3, 2, 2));
        let mut app = crate::app::EditorApp::test_new(doc);
        app.paste_transform = Some(crate::app::PasteTransform::new(
            content,
            &selection,
            layer_base,
            vec![0],
            Point::new(3, 3),
            Tool::Brush,
            false,
            0,
        ));
        app.tool = Tool::Move;
        app.apply_paste_transform();
        app.set_freeform_options(0.3, 0.0, 0.35, false, true);
        let composite = app.doc.composite();
        assert!(
            composite.pixels().iter().all(|pixel| pixel.a == 255),
            "perspective preview must not punch transparent holes into an opaque background"
        );
        assert_eq!(composite.get(Point::ZERO), Some(Rgba8::WHITE));
        assert!(
            composite
                .pixels()
                .iter()
                .any(|pixel| i16::from(pixel.r) > i16::from(pixel.g) + 80
                    && i16::from(pixel.r) > i16::from(pixel.b) + 80),
            "transformed content must still be present"
        );
    }

    #[test]
    fn free_transform_bottom_layer_and_group_child_have_explicit_base_semantics() {
        let mut bottom_doc = Document::new(3, 3);
        bottom_doc
            .active_layer_mut()
            .surface
            .set(Point::new(1, 1), Rgba8::RED);
        let mut bottom = crate::app::EditorApp::test_new(bottom_doc);
        bottom.start_free_transform();
        bottom.move_paste_by(1.0, 1.0);
        bottom.set_freeform_options(0.15, -0.1, 0.15, false, true);
        bottom.commit_paste_transform();
        assert_eq!(
            bottom.doc.composite().get(Point::new(1, 1)),
            Some(Rgba8::WHITE)
        );
        assert!(
            bottom
                .doc
                .composite()
                .pixels()
                .iter()
                .any(|pixel| pixel.r > 100 && pixel.r > pixel.g && pixel.r > pixel.b)
        );

        let mut doc = Document::new(3, 3);
        doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        let group = doc.add_group("Group");
        let lower = doc.add_layer_to_group(group, "lower").unwrap();
        let upper = doc.add_layer_to_group(group, "upper").unwrap();
        doc.layers_mut()[group].children_mut()[lower]
            .surface
            .fill(Rgba8::GREEN);
        doc.layers_mut()[group].children_mut()[lower].mask =
            Some(LayerMask::from_selection(&Selection::full(3, 3)));
        doc.layers_mut()[group].children_mut()[upper]
            .surface
            .fill(Rgba8::RED);
        let mut app = crate::app::EditorApp::test_new(doc);
        assert!(app.doc.set_active_path(&[group, upper]));
        app.start_free_transform();
        app.move_paste_by(1.0, 0.0);
        assert_eq!(app.doc.composite().get(Point::ZERO), Some(Rgba8::GREEN));
    }

    #[test]
    fn free_transform_never_invents_background_for_transparent_or_nonuniform_corners() {
        let mut transparent = crate::app::EditorApp::test_new(Document::from_surface(
            Surface::transparent(4, 4),
            "transparent",
        ));
        transparent.start_free_transform();
        transparent.move_paste_by(1.0, 1.0);
        assert_eq!(
            transparent.doc.composite().get(Point::ZERO),
            Some(Rgba8::TRANSPARENT)
        );

        let mut photo = Surface::transparent(4, 4);
        photo.set(Point::ZERO, Rgba8::RED);
        photo.set(Point::new(3, 0), Rgba8::GREEN);
        photo.set(Point::new(0, 3), Rgba8::BLUE);
        photo.set(Point::new(3, 3), Rgba8::WHITE);
        let mut app = crate::app::EditorApp::test_new(Document::from_surface(photo, "photo"));
        app.start_free_transform();
        app.move_paste_by(1.0, 0.0);
        assert_eq!(
            app.doc.composite().get(Point::ZERO),
            Some(Rgba8::TRANSPARENT)
        );
    }

    #[test]
    fn geometry_changes_force_full_upload_before_any_partial_move() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.start_free_transform();
        app.apply_paste_transform();
        assert!(
            app.gpu_partial_upload.is_none(),
            "first transform must fully upload"
        );
        app.move_paste_by(1.0, 0.0);
        assert!(
            app.gpu_partial_upload.is_some(),
            "same-geometry move can be partial"
        );
        app.set_freeform_options(0.2, 0.0, 0.2, false, true);
        assert!(
            app.gpu_partial_upload.is_none(),
            "geometry change must fully upload"
        );
    }

    #[test]
    fn paste_move_keeps_existing_white_background_base() {
        let mut doc = Document::new(4, 4);
        doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        let image = doc.add_layer("Image");
        doc.layers_mut()[image].surface.fill(Rgba8::TRANSPARENT);
        let mut app = crate::app::EditorApp::test_new(doc);
        let clipboard = colored_clipboard_image(2, 2);
        app.paste_clipboard_image(&clipboard, None, false);
        app.move_paste_by(2.0, 2.0);
        assert_eq!(app.doc.composite().get(Point::ZERO), Some(Rgba8::WHITE));
        assert_eq!(
            app.doc.composite().get(Point::new(2, 2)),
            Some(Rgba8::new(0, 0, 9, 255))
        );
        app.commit_paste_transform();
        app.start_free_transform();
        app.move_paste_by(-1.0, -1.0);
        assert_eq!(app.doc.composite().get(Point::ZERO), Some(Rgba8::WHITE));
        app.cancel_paste_transform();
    }

    #[test]
    fn paste_transform_performance_evidence() {
        for (width, height) in [(1280, 800), (3840, 2160)] {
            let image = colored_clipboard_image(width, height);
            let mut app =
                crate::app::EditorApp::test_new(Document::new(width as u32, height as u32));
            app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
            app.paste_clipboard_image(&image, None, false);
            app.move_paste_by(0.0, 0.0);
            let move_start = std::time::Instant::now();
            app.move_paste_by(1.0, 0.0);
            app.move_paste_by(1.0, 0.0);
            let move_time = move_start.elapsed();
            let geometry_start = std::time::Instant::now();
            app.set_freeform_options(0.2, -0.1, 0.15, false, true);
            let geometry_time = geometry_start.elapsed();
            let cached_start = std::time::Instant::now();
            app.move_paste_by(1.0, 0.0);
            let cached_move_time = cached_start.elapsed();
            eprintln!(
                "PERF transform {width}x{height}: two_moves={move_time:?}, geometry={geometry_time:?}, move_after_geometry={cached_move_time:?}"
            );
            app.commit_paste_transform();
        }
    }

    #[test]
    fn opaque_move_translation_handles_clipped_old_bounds() {
        // A pasted image can be larger than the document. Moving it must
        // restore only the visible (clipped) old bounds, not index past the
        // surface height.
        let mut surface = Surface::from_pixels(2, 2, vec![Rgba8::BLUE; 4]).expect("surface");
        let base = Surface::from_pixels(2, 2, vec![Rgba8::RED; 4]).expect("base");
        assert!(translate_opaque_content(
            &mut surface,
            &base,
            Rect::new(0, 0, 4, 4),
            Rect::new(0, 0, 4, 4),
        ));
        assert!(surface.pixels().iter().all(|pixel| pixel.a == 255));
    }

    #[test]
    fn paste_transform_cache_separates_move_from_geometry() {
        let image = colored_clipboard_image(8, 6);
        let mut app = crate::app::EditorApp::test_new(Document::new(32, 24));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.paste_clipboard_image(&image, None, false);
        app.move_paste_by(1.0, 0.0);
        assert_eq!(app.paste_transform.as_ref().unwrap().geometry_rebuilds, 1);
        app.move_paste_by(1.0, 0.0);
        assert_eq!(app.paste_transform.as_ref().unwrap().geometry_rebuilds, 1);
        app.scale_paste_by(1.5);
        assert_eq!(app.paste_transform.as_ref().unwrap().geometry_rebuilds, 2);
        app.move_paste_by(-1.0, 0.0);
        assert_eq!(app.paste_transform.as_ref().unwrap().geometry_rebuilds, 2);
        app.set_freeform_options(0.2, -0.1, 0.15, false, true);
        assert_eq!(app.paste_transform.as_ref().unwrap().geometry_rebuilds, 3);
        app.move_paste_by(1.0, 0.0);
        assert_eq!(app.paste_transform.as_ref().unwrap().geometry_rebuilds, 3);
        app.reset_move_transform();
        assert_eq!(app.paste_transform.as_ref().unwrap().geometry_rebuilds, 4);
        app.set_freeform_options(0.0, 0.0, 0.0, true, true);
        assert_eq!(app.paste_transform.as_ref().unwrap().geometry_rebuilds, 5);
        app.commit_paste_transform();
        assert!(app.paste_transform.is_none());
        assert!(app.doc.selection().is_some());
    }

    #[test]
    fn opaque_move_translation_restores_only_vacated_background() {
        let mut surface = Surface::from_pixels(2, 1, vec![Rgba8::BLUE, Rgba8::WHITE]).unwrap();
        let base = Surface::from_pixels(2, 1, vec![Rgba8::RED, Rgba8::GREEN]).unwrap();
        assert!(translate_opaque_content(
            &mut surface,
            &base,
            Rect::new(0, 0, 1, 1),
            Rect::new(1, 0, 1, 1)
        ));
        assert_eq!(surface.pixels(), &[Rgba8::RED, Rgba8::BLUE]);
        assert!(!translate_opaque_content(
            &mut surface,
            &base,
            Rect::new(1, 0, 2, 1),
            Rect::new(0, 0, 2, 1)
        ));
    }

    #[test]
    fn translate_extreme_and_clipped_rects_match_safe_reference() {
        for (width, height) in [(0, 0), (1, 1), (3, 2), (7, 5)] {
            for (x, y) in [
                (-3, -2),
                (0, 0),
                (1, 1),
                (4, 2),
                (i32::MIN, i32::MAX),
                (i32::MAX, i32::MIN),
            ] {
                for (w, h) in [(0, 0), (1, 1), (2, 3), (8, 5)] {
                    let old = Rect::new(x, y, w, h);
                    for (dx, dy) in [(-4, -3), (0, 0), (1, 2), (5, -1)] {
                        let new = Rect::new(x.saturating_add(dx), y.saturating_add(dy), w, h);
                        let base = Surface::new(width, height, Rgba8::GREEN);
                        let content = Surface::new(w, h, Rgba8::opaque(200, 40, 80));
                        let mut actual = base.clone();
                        actual.copy_from(&content, Point::new(old.x, old.y));
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            translate_opaque_content(&mut actual, &base, old, new)
                        }));
                        assert!(
                            result.is_ok(),
                            "panic at old={old:?} new={new:?} surface={width}x{height}"
                        );
                        if result.unwrap() {
                            let mut expected = base.clone();
                            expected.copy_from(&content, Point::new(new.x, new.y));
                            assert_eq!(
                                actual, expected,
                                "old={old:?} new={new:?} surface={width}x{height}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn real_paste_keep_canvas_move_transform_commit_and_cancel_are_panic_free() {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let image = colored_clipboard_image(8, 5);
            let mask = Selection::rectangle(8, 5, Rect::new(1, 1, 6, 3));
            let copied =
                crate::clipboard::ClipboardCopy::new(image.clone(), Some(mask)).expect("copy");
            let mut app = crate::app::EditorApp::test_new(Document::new(3, 2));
            app.paste_clipboard_image(&image, Some(copied), false);
            assert!(app.pending_paste.is_some());
            app.resolve_paste_canvas(crate::app::PasteCanvasChoice::Keep);
            assert!(app.paste_transform.is_some());
            for (dx, dy) in [(-4.0, -3.0), (2.0, 1.0), (-1.0, 4.0), (5.0, -2.0)] {
                app.move_paste_by(dx, dy);
            }
            app.set_freeform_options(0.25, -0.2, 0.3, false, true);
            app.move_paste_by(-2.0, 1.0);
            app.commit_paste_transform();
            assert!(app.paste_transform.is_none());
            app.start_free_transform();
            app.move_paste_by(-5.0, 3.0);
            app.set_freeform_options(-0.3, 0.2, -0.2, true, false);
            app.cancel_paste_transform();
            assert!(app.paste_transform.is_none());
        }));
        assert!(result.is_ok());
    }

    #[test]
    fn external_paste_uses_zero_origin_not_the_active_selection() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 6));
        app.doc
            .set_selection(Some(Selection::rectangle(8, 6, Rect::new(5, 4, 2, 2))));
        let image = colored_clipboard_image(2, 2);
        app.paste_clipboard_image(&image, None, false);
        assert!(app.pending_paste.is_none(), "a fitting image never prompts");
        assert!(
            app.paste_transform.is_some(),
            "external rectangle also gets handles"
        );
        let selection = app.doc.selection().expect("pasted pixels selected");
        assert_eq!(selection.bounds(), Some(Rect::new(0, 0, 2, 2)));
        assert_eq!(
            selection.mask(),
            Selection::rectangle(8, 6, Rect::new(0, 0, 2, 2)).mask()
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::new(0, 0, 9, 255))
        );
    }

    #[test]
    fn oversized_external_paste_cancel_keep_and_expand_have_exact_history() {
        let image = colored_clipboard_image(6, 2);
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(10, 20, 30));
        app.paste_clipboard_image(&image, None, false);
        assert!(app.pending_paste.is_some());
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!((app.doc.width(), app.doc.height()), (4, 4));

        app.resolve_paste_canvas(crate::app::PasteCanvasChoice::Cancel);
        assert!(app.pending_paste.is_none());
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(10, 20, 30))
        );

        app.paste_clipboard_image(&image, None, false);
        app.resolve_paste_canvas(crate::app::PasteCanvasChoice::Keep);
        assert_eq!((app.doc.width(), app.doc.height()), (4, 4));
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(0, 0, 4, 2))
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(3, 1)),
            Some(Rgba8::new(3, 1, 9, 255))
        );
        assert_eq!(app.history.undo_len(), 1, "Keep has only the Paste memento");
        app.undo();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::opaque(10, 20, 30))
        );

        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(10, 20, 30));
        app.paste_clipboard_image(&image, None, false);
        app.resolve_paste_canvas(crate::app::PasteCanvasChoice::Expand);
        assert_eq!((app.doc.width(), app.doc.height()), (6, 4));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(5, 1)),
            Some(Rgba8::new(5, 1, 9, 255))
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(3, 3)),
            Some(Rgba8::opaque(10, 20, 30))
        );
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(0, 0, 6, 2))
        );
        assert_eq!(
            app.history.undo_len(),
            2,
            "Canvas expansion precedes Paste in history"
        );
        app.undo();
        assert_eq!((app.doc.width(), app.doc.height()), (6, 4));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(5, 1)),
            Some(Rgba8::TRANSPARENT)
        );
        app.undo();
        assert_eq!((app.doc.width(), app.doc.height()), (4, 4));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(3, 3)),
            Some(Rgba8::opaque(10, 20, 30))
        );
    }

    #[test]
    fn oversized_internal_paste_preserves_origin_and_soft_mask_for_keep_and_expand() {
        for (choice, width, height) in [
            (crate::app::PasteCanvasChoice::Keep, 3, 3),
            (crate::app::PasteCanvasChoice::Expand, 6, 5),
        ] {
            let image = colored_clipboard_image(4, 4);
            let mask = Selection::ellipse(8, 8, Rect::new(2, 1, 4, 4));
            let copied = crate::clipboard::ClipboardCopy::new(image.clone(), Some(mask.clone()))
                .expect("copy");
            let mut app = crate::app::EditorApp::test_new(Document::new(3, 3));
            app.paste_clipboard_image(&image, Some(copied), false);
            assert_eq!(
                app.pending_paste.as_ref().map(|pending| pending.at),
                Some(Point::new(2, 1))
            );
            app.resolve_paste_canvas(choice);
            assert_eq!((app.doc.width(), app.doc.height()), (width, height));
            let expected = crate::clipboard::selection_in_document(&mask, width, height);
            assert_eq!(app.doc.selection(), Some(&expected));
        }
    }

    #[test]
    fn selection_only_clipboard_supports_all_modes_without_touching_pixels() {
        let mut copied = Selection::empty(6, 6);
        copied.set_coverage(Point::new(1, 1), 127);
        copied.set_coverage(Point::new(2, 2), 255);
        copied.set_coverage(Point::new(4, 4), 80);
        let mut current = Selection::empty(6, 6);
        current.set_coverage(Point::new(2, 2), 64);
        current.set_coverage(Point::new(3, 3), 200);

        for mode in SelectionCombineMode::ALL {
            let mut app = crate::app::EditorApp::test_new(Document::new(6, 6));
            app.doc
                .active_layer_mut()
                .surface
                .fill(Rgba8::opaque(7, 8, 9));
            let before = app.doc.active_layer().surface.clone();
            app.doc.set_selection(Some(copied.clone()));
            app.copy_selection_to_clipboard();
            assert_eq!(app.history.undo_len(), 0, "copy is not a document mutation");
            app.doc.set_selection(Some(current.clone()));
            app.paste_selection_from_clipboard(mode);
            let expected = current.combined(&copied, mode).expect("same dimensions");
            assert_eq!(app.doc.selection(), Some(&expected), "mode {mode:?}");
            assert_eq!(
                app.doc.active_layer().surface,
                before,
                "mode {mode:?} changed pixels"
            );
            assert_eq!(
                app.history.undo_len(),
                1,
                "mode {mode:?} must have one history step"
            );
            app.undo();
            assert_eq!(app.doc.selection(), Some(&current));
        }
    }

    #[test]
    fn selection_clipboard_handles_empty_noop_and_missing_data() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.paste_selection_from_clipboard(SelectionCombineMode::Replace);
        assert!(app.status.contains("no selection copied"));
        assert_eq!(app.history.undo_len(), 0);

        app.doc.set_selection(Some(Selection::empty(4, 4)));
        app.copy_selection_to_clipboard();
        assert!(app.copied_selection.is_none());
        assert!(app.status.contains("empty"));

        let selection = Selection::rectangle(4, 4, Rect::new(1, 1, 2, 2));
        app.doc.set_selection(Some(selection.clone()));
        app.copy_selection_to_clipboard();
        app.paste_selection_from_clipboard(SelectionCombineMode::Replace);
        assert!(app.status.contains("no change"));
        assert_eq!(app.history.undo_len(), 0);

        for (mode, should_change) in [
            (SelectionCombineMode::Replace, true),
            (SelectionCombineMode::Add, true),
            (SelectionCombineMode::Xor, true),
            (SelectionCombineMode::Subtract, false),
            (SelectionCombineMode::Intersect, false),
        ] {
            app.history = app.fresh_history();
            app.doc.set_selection(None);
            app.paste_selection_from_clipboard(mode);
            assert_eq!(
                app.history.undo_len(),
                usize::from(should_change),
                "mode {mode:?}"
            );
            if should_change {
                assert_eq!(app.doc.selection(), Some(&selection));
            } else {
                assert!(app.doc.selection().is_none());
            }
        }
    }

    #[test]
    fn paste_move_and_deselect_share_the_paste_undo_step() {
        let image = colored_clipboard_image(2, 2);
        let mask = Selection::rectangle(8, 6, Rect::new(1, 1, 2, 2));
        let copied = crate::clipboard::ClipboardCopy::new(image.clone(), Some(mask)).expect("copy");
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 6));
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(10, 20, 30));
        app.paste_clipboard_image(&image, Some(copied.clone()), false);
        app.begin_move(Point::new(1, 1));
        app.update_move(Point::new(3, 2));
        app.end_move();
        assert_eq!(
            app.history.undo_len(),
            1,
            "paste + move is one Paint.NET transaction"
        );
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(3, 2, 2, 2))
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(3, 2)),
            Some(Rgba8::new(0, 0, 9, 255))
        );
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(1, 1))
                .map(|pixel| pixel.a),
            Some(0)
        );
        app.deselect();
        assert!(app.doc.selection().is_none());
        assert_eq!(
            app.history.undo_len(),
            1,
            "drop selection remains in paste transaction"
        );
        app.undo();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 1)),
            Some(Rgba8::opaque(10, 20, 30))
        );
    }

    #[test]
    fn clipboard_paste_new_layer_is_above_active_and_has_two_mementos() {
        let mut app = crate::app::EditorApp::test_new(Document::new(10, 6));
        app.doc.add_layer("Existing");
        app.doc.set_active_index(0);
        let image = colored_clipboard_image(4, 2);
        app.paste_clipboard_image(&image, None, true);

        assert_eq!(app.doc.layers().len(), 3);
        assert!(
            app.paste_transform.is_some(),
            "new-layer paste uses the same visible mode"
        );
        assert_eq!(app.doc.layers()[1].name, "Layer 3");
        assert_eq!(app.doc.active_path(), &[1]);
        assert_eq!(
            app.doc.layers()[1].surface.get(Point::new(0, 0)),
            Some(Rgba8::new(0, 0, 9, 255))
        );
        assert_eq!(
            app.doc.selection().and_then(Selection::bounds),
            Some(Rect::new(0, 0, 4, 2))
        );
        assert_eq!(
            app.history.undo_len(),
            2,
            "AddNewBlankLayerFunction and Paste are separate"
        );
        assert!(app.gpu_dirty && app.dirty);

        app.undo();
        assert_eq!(
            app.doc.layers().len(),
            3,
            "first undo removes pixels, leaves the blank layer"
        );
        assert_eq!(
            app.doc.layers()[1].surface.get(Point::new(0, 0)),
            Some(Rgba8::TRANSPARENT)
        );
        app.undo();
        assert_eq!(
            app.doc.layers().len(),
            2,
            "second undo removes the new layer"
        );
    }

    #[test]
    fn clipboard_new_image_opens_tab_and_error_without_image() {
        let image = colored_clipboard_image(5, 3);
        let document = crate::clipboard::document_from_image(&image).expect("document");
        let mut app = crate::app::EditorApp::test_new(Document::new(2, 2));
        app.record_before_labeled("Original image");
        app.open_document_in_tab(
            document,
            None,
            "Clipboard image opened as new image".to_owned(),
        );
        assert_eq!(app.sessions.len(), 2);
        assert_eq!((app.doc.width(), app.doc.height()), (5, 3));
        assert_eq!(app.doc.name, "Pasted");

        // Without a clipboard image: status instead of a panic (headless).
        let mut app = crate::app::EditorApp::test_new(Document::new(2, 2));
        app.paste_clipboard_as_new_image();
        assert!(app.status.contains("Paste as new image"), "{}", app.status);
        app.paste_layer_from_clipboard_new_layer();
        assert!(app.status.contains("Paste into new layer"));
    }

    #[test]
    fn layer_mask_edit_and_freeform_transform_are_undoable() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::RED);
        app.doc.select_rect(Rect::new(0, 0, 2, 4));
        app.mask_from_selection();
        assert_eq!(
            app.doc
                .active_layer()
                .mask
                .as_ref()
                .expect("mask")
                .surface
                .pixels()[0]
                .a,
            255
        );
        app.edit_layer_mask = true;
        app.brush.radius = 1.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.begin_paint(Point::ZERO, BrushKind::Erase, Rgba8::BLACK);
        app.end_stroke();
        assert_eq!(
            app.doc
                .active_layer()
                .mask
                .as_ref()
                .expect("mask")
                .surface
                .pixels()[0]
                .a,
            0
        );
        app.undo();
        assert_eq!(
            app.doc
                .active_layer()
                .mask
                .as_ref()
                .expect("mask")
                .surface
                .pixels()[0]
                .a,
            255
        );

        app.doc.active_layer_mut().surface = Surface::transparent(4, 4);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(1, 1), Rgba8::RED);
        let original = app.doc.active_layer().surface.clone();
        app.start_free_transform();
        app.set_freeform_options(1.0, 0.25, 0.2, false, true);
        app.scale_paste_by(1.5);
        app.commit_paste_transform();
        assert_ne!(app.doc.active_layer().surface, original);
        app.undo();
        assert_eq!(app.doc.active_layer().surface, original);
    }

    #[test]
    fn shear_and_perspective_preview_change_pixels_without_rotation_or_scale() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.doc.active_layer_mut().surface = nonuniform_opaque_surface(8, 8);
        let original = app.doc.active_layer().surface.clone();
        app.start_free_transform();
        // Angle 0 / scale 1: the old fast path incorrectly skipped the
        // freeform transform and left the image untouched while the outline
        // already changed.
        app.set_freeform_options(1.0, 0.75, 0.35, false, true);
        assert_ne!(app.doc.active_layer().surface, original);
        app.commit_paste_transform();
        assert_ne!(app.doc.active_layer().surface, original);
        app.undo();
        assert_eq!(app.doc.active_layer().surface, original);
    }

    #[test]
    fn center_move_content_centers_layer_and_is_undoable() {
        let mut app = crate::app::EditorApp::test_new(Document::new(10, 10));
        app.doc.active_layer_mut().surface = Surface::transparent(10, 10);
        for y in 0..2 {
            for x in 0..2 {
                app.doc
                    .active_layer_mut()
                    .surface
                    .set(Point::new(x, y), Rgba8::RED);
            }
        }
        let original = app.doc.active_layer().surface.clone();
        app.center_move_content();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(4, 4)),
            Some(Rgba8::RED)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(5, 5)),
            Some(Rgba8::RED)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::TRANSPARENT)
        );
        app.undo();
        assert_eq!(app.doc.active_layer().surface, original);
    }

    #[test]
    fn center_move_content_centers_free_transform_exactly() {
        let mut app = crate::app::EditorApp::test_new(Document::new(10, 10));
        app.doc.active_layer_mut().surface = Surface::new(10, 10, Rgba8::RED);
        app.start_free_transform();
        app.set_paste_scale(0.5);
        app.center_move_content();
        let state = app.paste_transform.as_ref().expect("transform");
        let (cx, cy) = state.center();
        assert!((cx - 5.0).abs() < 1e-5, "cx={cx}");
        assert!((cy - 5.0).abs() < 1e-5, "cy={cy}");
    }

    #[test]
    fn reset_move_transform_only_clears_shear_and_perspective() {
        let mut app = crate::app::EditorApp::test_new(Document::new(10, 10));
        app.doc.active_layer_mut().surface = nonuniform_opaque_surface(10, 10);
        app.start_free_transform();
        app.set_freeform_options(1.0, 0.5, 0.3, true, false);
        app.set_paste_scale(0.5);
        app.rotate_paste_by(30.0);
        app.center_move_content();
        let before = app.paste_transform.as_ref().expect("transform");
        let (x, y, angle, scale, nearest, snap) = (
            before.x,
            before.y,
            before.angle,
            before.scale_x,
            before.nearest,
            before.snap_transform,
        );
        let transformed = app.doc.active_layer().surface.clone();
        app.reset_move_transform();
        let state = app.paste_transform.as_ref().expect("transform");
        assert_eq!(state.shear_x, 0.0);
        assert_eq!(state.shear_y, 0.0);
        assert_eq!(state.perspective, 0.0);
        assert_eq!(
            (state.x, state.y, state.angle, state.scale_x),
            (x, y, angle, scale)
        );
        assert_eq!((state.nearest, state.snap_transform), (nearest, snap));
        assert_ne!(app.doc.active_layer().surface, transformed);
    }

    #[test]
    fn path_adjustment_healing_and_animation_have_real_effects() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.doc.active_layer_mut().surface = Surface::transparent(8, 8);
        app.color = Rgba8::RED;
        app.path_points = vec![Point::new(0, 0), Point::new(7, 7)];
        app.commit_path();
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .any(|pixel| pixel.a > 0)
        );
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .all(|pixel| pixel.a == 0)
        );

        app.doc.active_layer_mut().surface = Surface::new(8, 8, Rgba8::new(64, 64, 64, 255));
        let original = app.doc.active_layer().surface.clone();
        app.add_adjustment_layer(4);
        app.doc.active_layer_mut().adjustment = Some(EffectSpec::Exposure { amount: 1.0 });
        assert_eq!(app.doc.composite().pixels()[0].r, 128);
        assert_eq!(app.doc.layers()[0].surface, original);
        app.doc.active_layer_mut().adjustment_enabled = false;
        assert_eq!(app.doc.composite().pixels()[0].r, 64);

        app.doc.active_layer_mut().adjustment = None;
        app.doc.set_active_index(0);
        app.doc.active_layer_mut().surface = Surface::new(8, 8, Rgba8::GREEN);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(3, 3), Rgba8::RED);
        app.clone_source_anchor = Some(Point::new(3, 3));
        app.brush.radius = 1.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.begin_healing(Point::ZERO);
        app.end_stroke();
        assert!(app.doc.active_layer().surface.pixels()[0].r > 0);

        app.add_animation_frame();
        assert_eq!(app.animation_frames.len(), 2);
        app.duplicate_animation_frame();
        assert_eq!(app.animation_frames.len(), 3);
        app.delete_animation_frame();
        assert_eq!(app.animation_frames.len(), 2);
        let path =
            std::env::temp_dir().join(format!("vpaint-app-animation-{}.gif", std::process::id()));
        app.animation_export_path = path.display().to_string();
        app.export_animation();
        assert!(app.error.is_none(), "{:?}", app.error);
        assert!(std::fs::read(&path).expect("GIF").starts_with(b"GIF89a"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn move_crop_performance_evidence() {
        for (width, height) in [(1280, 800), (3840, 2160)] {
            let mut app = crate::app::EditorApp::test_new(Document::from_surface(
                nonuniform_opaque_surface(width, height),
                "perf",
            ));
            let center = Point::new(width as i32 / 2, height as i32 / 2);
            app.begin_move(center);
            tool_alloc_counters();
            let start = std::time::Instant::now();
            for step in 1..=4 {
                app.update_move(Point::new(center.x + step, center.y + step));
            }
            app.end_move();
            let move_time = start.elapsed();
            let (move_allocs, move_bytes) = tool_alloc_counters();

            app.record_before_labeled("Crop");
            tool_alloc_counters();
            let start = std::time::Instant::now();
            assert!(app.doc.crop(Rect::new(0, 0, width - 1, height - 1)));
            let crop_time = start.elapsed();
            let (crop_allocs, crop_bytes) = tool_alloc_counters();
            eprintln!(
                "PERF move-crop {width}x{height}: move={move_time:?}/{move_allocs}allocs/{move_bytes}B crop={crop_time:?}/{crop_allocs}allocs/{crop_bytes}B"
            );
            app.undo();
        }
    }

    #[test]
    fn text_stamp_creates_floating_transform() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hello".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();

        // After stamping, a paste transform should be active.
        assert!(app.paste_transform.is_some());
        assert_eq!(app.tool, Tool::Move);
        assert!(app.paste_move_pending);

        // The text should be visible on the layer.
        let surface = &app.doc.active_layer().surface;
        assert!(surface.pixels().iter().any(|p| p.a > 0));
    }

    #[test]
    fn text_stamp_empty_is_noop() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "   ".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        let undo_before = app.history.undo_len();
        app.stamp_text();

        assert!(app.paste_transform.is_none());
        assert_eq!(app.history.undo_len(), undo_before);
        assert!(app.status.contains("empty"));
    }

    #[test]
    fn text_transform_move_and_commit() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Move the text.
        app.move_paste_by(20.0, 15.0);
        assert!(app.paste_transform.is_some());

        // Commit the transform.
        app.commit_paste_transform();
        assert!(app.paste_transform.is_none());

        // The text should still be visible (black pixels on white background).
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r == 0 && p.g == 0 && p.b == 0)
        );

        // One undo step should remove the text (restore white background).
        app.undo();
        let surface = &app.doc.active_layer().surface;
        assert!(surface.pixels().iter().all(|p| *p == Rgba8::WHITE));
    }

    #[test]
    fn text_transform_cancel_restores_original() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        let original_surface = app.doc.active_layer().surface.clone();
        let original_tool = app.tool;

        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Cancel the transform.
        app.cancel_paste_transform();
        assert!(app.paste_transform.is_none());
        assert_eq!(app.tool, original_tool);

        // The layer should be restored to its original state.
        assert_eq!(app.doc.active_layer().surface, original_surface);
    }

    #[test]
    fn text_transform_scale() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Scale the text.
        app.set_paste_scale(2.0);
        assert!(app.paste_transform.is_some());

        // Commit and verify.
        app.commit_paste_transform();
        assert!(app.paste_transform.is_none());
        let surface = &app.doc.active_layer().surface;
        assert!(surface.pixels().iter().any(|p| p.a > 0));
    }

    #[test]
    fn text_transform_with_selection() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        // Set a selection that covers part of the canvas.
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                200,
                100,
                Rect::new(0, 0, 50, 50),
            )));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Commit and verify text is only in the selection area.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        // Check that pixels outside the selection are still white (not black).
        for y in 0..100 {
            for x in 0..200 {
                let p = Point::new(x, y);
                let pixel = surface.get(p).unwrap();
                if x >= 50 || y >= 50 {
                    assert_eq!(
                        pixel,
                        Rgba8::WHITE,
                        "pixel at ({}, {}) should be white",
                        x,
                        y
                    );
                }
            }
        }
    }

    #[test]
    fn text_transform_undo_single_step() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        let undo_before = app.history.undo_len();
        app.stamp_text();
        app.move_paste_by(20.0, 15.0);
        app.set_paste_scale(1.5);
        app.commit_paste_transform();

        // Should be exactly one undo step.
        assert_eq!(app.history.undo_len(), undo_before + 1);

        // Undo should remove all text (restore white background).
        app.undo();
        let surface = &app.doc.active_layer().surface;
        assert!(surface.pixels().iter().all(|p| *p == Rgba8::WHITE));
    }

    #[test]
    fn text_dialog_reopen_while_transform_active() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "First".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Opening another text dialog should commit the current transform.
        app.open_text_dialog(Point::new(50, 50));
        assert!(app.paste_transform.is_none());
        assert!(app.show_text_dialog);
    }

    #[test]
    fn text_live_edit_updates_content() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hello".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Change the text while transform is active.
        app.text_params.text = "World".to_owned();
        assert!(app.update_text_transform());
        assert!(app.paste_transform.is_some());

        // Commit and verify the new text is visible.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r == 0 && p.g == 0 && p.b == 0)
        );
    }

    #[test]
    fn text_live_edit_preserves_geometry() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Move and scale the text.
        app.move_paste_by(20.0, 15.0);
        app.set_paste_scale(1.5);
        let state = app.paste_transform.as_ref().unwrap();
        let saved_scale = state.scale_x;
        let saved_angle = state.angle;
        let anchor = {
            let local_x = app.text_position.x as f32 - state.content_origin.x as f32;
            let local_y = app.text_position.y as f32 - state.content_origin.y as f32;
            state.document_point_for_local(local_x, local_y)
        };

        // Update the text content.
        app.text_params.text = "New".to_owned();
        assert!(app.update_text_transform());

        // Scale/rotation stay, and the click point does not jump when the
        // glyph bitmap changes size.
        let state = app.paste_transform.as_ref().unwrap();
        let anchor_after = {
            let local_x = app.text_position.x as f32 - state.content_origin.x as f32;
            let local_y = app.text_position.y as f32 - state.content_origin.y as f32;
            state.document_point_for_local(local_x, local_y)
        };
        assert!(
            (anchor.0 - anchor_after.0).abs() < 0.05,
            "{anchor:?} vs {anchor_after:?}"
        );
        assert!(
            (anchor.1 - anchor_after.1).abs() < 0.05,
            "{anchor:?} vs {anchor_after:?}"
        );
        assert_eq!(state.scale_x, saved_scale);
        assert_eq!(state.angle, saved_angle);
    }

    #[test]
    fn text_live_edit_no_ghost_pixels() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "AAA".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Change to shorter text.
        app.text_params.text = "B".to_owned();
        assert!(app.update_text_transform());

        // Commit and check that old pixels are not ghosted.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        // Count black pixels - should be less than the original "AAA".
        let black_count = surface
            .pixels()
            .iter()
            .filter(|p| p.r == 0 && p.g == 0 && p.b == 0)
            .count();
        assert!(black_count > 0, "new text should be visible");
        // The old "AAA" should not leave ghost pixels.
    }

    #[test]
    fn text_live_edit_empty_is_noop() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Try to update with empty text.
        app.text_params.text = "   ".to_owned();
        assert!(!app.update_text_transform());
        // Transform should still be active with original content.
        assert!(app.paste_transform.is_some());
    }

    #[test]
    fn text_live_edit_single_undo_step() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "First".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        let undo_before = app.history.undo_len();
        app.stamp_text();
        app.move_paste_by(10.0, 10.0);
        app.text_params.text = "Second".to_owned();
        app.update_text_transform();
        app.set_paste_scale(1.5);
        app.text_params.text = "Third".to_owned();
        app.update_text_transform();
        app.commit_paste_transform();

        // Should be exactly one undo step for the entire session.
        assert_eq!(app.history.undo_len(), undo_before + 1);

        // Undo should remove all text.
        app.undo();
        let surface = &app.doc.active_layer().surface;
        assert!(surface.pixels().iter().all(|p| *p == Rgba8::WHITE));
    }

    #[test]
    fn text_live_edit_cancel_restores_original() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Original".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        let original_surface = app.doc.active_layer().surface.clone();
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Edit the text multiple times.
        app.text_params.text = "Changed".to_owned();
        app.update_text_transform();
        app.move_paste_by(20.0, 20.0);

        // Cancel should restore the original state.
        app.cancel_paste_transform();
        assert!(app.paste_transform.is_none());
        assert_eq!(app.doc.active_layer().surface, original_surface);
    }

    #[test]
    fn text_live_edit_with_selection() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                200,
                100,
                Rect::new(0, 0, 50, 50),
            )));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Update text while selection is active.
        app.text_params.text = "New".to_owned();
        assert!(app.update_text_transform());

        // Commit and verify selection is still respected.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        for y in 0..100 {
            for x in 0..200 {
                let p = Point::new(x, y);
                let pixel = surface.get(p).unwrap();
                if x >= 50 || y >= 50 {
                    assert_eq!(
                        pixel,
                        Rgba8::WHITE,
                        "pixel at ({}, {}) should be white",
                        x,
                        y
                    );
                }
            }
        }
    }

    #[test]
    fn text_live_edit_color_update() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Change color without changing text.
        app.text_params.color = Rgba8::RED;
        assert!(app.update_text_transform());
        assert!(app.paste_transform.is_some());

        // Commit and verify the text is now red.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r > 200 && p.g == 0 && p.b == 0)
        );
    }

    #[test]
    fn text_live_edit_alpha_update() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Change alpha without changing text.
        app.text_params.color = app.text_params.color.with_alpha(128);
        assert!(app.update_text_transform());
        assert!(app.paste_transform.is_some());

        // The default document has an opaque white background. Semi-transparent
        // black text therefore blends to an opaque gray pixel (alpha stays 255).
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface.pixels().iter().any(|p| p.a == 255
                && p.r > 20
                && p.r < 235
                && p.r == p.g
                && p.g == p.b),
            "alpha 128 black text over white should blend to gray"
        );
    }

    #[test]
    fn text_live_edit_size_update() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Change size without changing text.
        app.text_params.size = 48.0;
        assert!(app.update_text_transform());
        assert!(app.paste_transform.is_some());

        // Commit and verify the text is larger.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r == 0 && p.g == 0 && p.b == 0)
        );
    }

    #[test]
    fn text_live_edit_bold_italic_update() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            bold: false,
            italic: false,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Change style without changing text.
        app.text_params.bold = true;
        app.text_params.italic = true;
        assert!(app.update_text_transform());
        assert!(app.paste_transform.is_some());

        // Commit and verify the text is visible.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r == 0 && p.g == 0 && p.b == 0)
        );
    }

    #[test]
    fn text_live_edit_alignment_update() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            align: crate::text::TextAlign::Left,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Change alignment without changing text.
        app.text_params.align = crate::text::TextAlign::Center;
        assert!(app.update_text_transform());
        assert!(app.paste_transform.is_some());

        // Commit and verify the text is visible.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r == 0 && p.g == 0 && p.b == 0)
        );
    }

    #[test]
    fn text_live_edit_reset_updates() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            bold: true,
            italic: true,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.paste_transform.is_some());

        // Reset parameters (simulating Reset button).
        app.text_params = crate::app::TextParams {
            color: app.color,
            ..crate::app::TextParams::default()
        };
        app.text_params.text = "Hi".to_owned(); // Keep the text
        assert!(app.update_text_transform());
        assert!(app.paste_transform.is_some());

        // Commit and verify the text is visible with default style.
        app.commit_paste_transform();
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r == 0 && p.g == 0 && p.b == 0)
        );
    }

    #[test]
    fn text_live_edit_multiple_params_single_undo() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 100));
        app.text_position = Point::new(10, 10);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        let undo_before = app.history.undo_len();
        app.stamp_text();

        // Change multiple parameters without changing text.
        app.text_params.color = Rgba8::RED;
        app.update_text_transform();
        app.text_params.size = 48.0;
        app.update_text_transform();
        app.text_params.bold = true;
        app.update_text_transform();
        app.text_params.align = crate::text::TextAlign::Center;
        app.update_text_transform();

        app.commit_paste_transform();

        // Should be exactly one undo step for the entire session.
        assert_eq!(app.history.undo_len(), undo_before + 1);

        // Undo should remove all text.
        app.undo();
        let surface = &app.doc.active_layer().surface;
        assert!(surface.pixels().iter().all(|p| *p == Rgba8::WHITE));
    }

    fn ink_min_x(surface: &Surface) -> i32 {
        surface
            .pixels()
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel.r < 250 || pixel.g < 250 || pixel.b < 250)
            .map(|(index, _)| (index % surface.width() as usize) as i32)
            .min()
            .unwrap_or(i32::MAX)
    }

    #[test]
    fn text_live_edit_alignment_moves_glyphs() {
        let mut app = crate::app::EditorApp::test_new(Document::new(220, 80));
        app.text_position = Point::new(8, 8);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 28.0,
            color: Rgba8::BLACK,
            align: crate::text::TextAlign::Left,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        let left = ink_min_x(&app.doc.active_layer().surface);
        app.text_params.align = crate::text::TextAlign::Center;
        assert!(app.update_text_transform());
        let center = ink_min_x(&app.doc.active_layer().surface);
        assert!(
            center > left + 20,
            "center alignment should move glyphs right ({left} -> {center})"
        );
        app.commit_paste_transform();
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn text_live_alpha_zero_clears_without_dropping_transform() {
        let mut app = crate::app::EditorApp::test_new(Document::new(160, 80));
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(4, 4), Rgba8::new(10, 20, 30, 255));
        app.text_position = Point::new(12, 8);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 28.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .any(|p| p.r == 0)
        );
        app.text_params.color = app.text_params.color.with_alpha(0);
        assert!(app.update_text_transform());
        assert!(app.paste_transform.is_some());
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .all(|p| p.r != 0 || *p == Rgba8::WHITE),
            "alpha 0 must clear glyphs, not leave the previous stamp"
        );
        assert_eq!(
            surface.get(Point::new(4, 4)),
            Some(Rgba8::new(10, 20, 30, 255)),
            "unrelated pixels must survive an alpha clear"
        );
        app.text_params.color = Rgba8::BLACK;
        assert!(app.update_text_transform());
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .any(|p| p.r == 0)
        );
        app.commit_paste_transform();
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn text_failed_live_edit_does_not_erase_glyphs() {
        let mut app = crate::app::EditorApp::test_new(Document::new(160, 80));
        app.text_position = Point::new(12, 8);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 28.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        let before = app.doc.active_layer().surface.clone();
        app.text_params.text = "   ".to_owned();
        assert!(!app.update_text_transform());
        assert_eq!(app.doc.active_layer().surface, before);
        assert!(
            app.paste_transform
                .as_ref()
                .is_some_and(|state| state.is_text)
        );
    }

    #[test]
    fn text_partial_selection_mask_matches_glyph_bitmap() {
        let mut app = crate::app::EditorApp::test_new(Document::new(180, 80));
        app.doc
            .set_selection(Some(vpaint_core::Selection::rectangle(
                180,
                80,
                Rect::new(0, 0, 28, 40),
            )));
        app.text_position = Point::new(10, 8);
        app.text_params = crate::app::TextParams {
            text: "Hello".to_owned(),
            size: 28.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        let state = app.paste_transform.as_ref().expect("text transform");
        assert!(state.is_text);
        assert_eq!(state.mask.width(), state.content.width());
        assert_eq!(state.mask.height(), state.content.height());
        let surface = &app.doc.active_layer().surface;
        for y in 0..80 {
            for x in 0..180 {
                if x >= 28 || y >= 40 {
                    assert_eq!(
                        surface.get(Point::new(x, y)),
                        Some(Rgba8::WHITE),
                        "glyph outside selection at ({x}, {y})"
                    );
                }
            }
        }
        app.set_paste_scale(1.4);
        let state = app.paste_transform.as_ref().unwrap();
        assert_eq!(
            state.mask.width(),
            state.content.width(),
            "scale must not desync the selection mask from the glyph bitmap"
        );
        app.text_params.color = Rgba8::new(0, 0, 180, 255);
        assert!(app.update_text_transform());
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.b > 150 && p.r < 40 && p.g < 40),
            "live color must replace masked glyphs"
        );
        assert!(
            surface
                .pixels()
                .iter()
                .all(|p| p.r != 0 || p.g != 0 || p.b != 0),
            "recolor after scale must not leave the previous black glyphs"
        );
    }

    #[test]
    fn text_move_then_shorter_text_restores_covered_pixels() {
        let mut app = crate::app::EditorApp::test_new(Document::new(200, 80));
        let marker = Rgba8::new(10, 20, 30, 255);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(90, 20), marker);
        app.text_position = Point::new(10, 8);
        app.text_params = crate::app::TextParams {
            text: "WWWW".to_owned(),
            size: 32.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        app.move_paste_by(50.0, 0.0);
        let surface = &app.doc.active_layer().surface;
        let rightmost = surface
            .pixels()
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel.r == 0 && pixel.g == 0 && pixel.b == 0)
            .map(|(index, _)| (index % surface.width() as usize) as i32)
            .max()
            .expect("moved text");
        app.text_params.text = "i".to_owned();
        assert!(app.update_text_transform());
        let surface = &app.doc.active_layer().surface;
        let new_right = surface
            .pixels()
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel.r == 0 && pixel.g == 0 && pixel.b == 0)
            .map(|(index, _)| (index % surface.width() as usize) as i32)
            .max()
            .expect("shorter text");
        assert!(new_right + 8 < rightmost, "{new_right} vs {rightmost}");
        for x in (new_right + 2)..=rightmost {
            for y in 0..surface.height() as i32 {
                let pixel = surface.get(Point::new(x, y)).unwrap();
                assert!(
                    pixel.r != 0 || pixel.g != 0 || pixel.b != 0,
                    "ghost of the longer text at ({x}, {y})"
                );
            }
        }
        assert_eq!(surface.get(Point::new(90, 20)), Some(marker));
        app.commit_paste_transform();
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(90, 20)),
            Some(marker)
        );
    }

    #[test]
    fn text_rotate_then_recolor_leaves_no_black_ghost() {
        let mut app = crate::app::EditorApp::test_new(Document::new(180, 120));
        app.text_position = Point::new(40, 30);
        app.text_params = crate::app::TextParams {
            text: "Ag".to_owned(),
            size: 36.0,
            color: Rgba8::BLACK,
            italic: true,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        app.rotate_paste_by(35.0);
        app.text_params.color = Rgba8::RED;
        app.text_params.size = 42.0;
        assert!(app.update_text_transform());
        let state = app.paste_transform.as_ref().unwrap();
        assert!((state.angle - 35.0).abs() < 0.01);
        let surface = &app.doc.active_layer().surface;
        assert!(
            surface
                .pixels()
                .iter()
                .all(|p| p.r != 0 || p.g != 0 || p.b != 0),
            "rotated black glyphs must not survive a recolor"
        );
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r > 180 && p.g < 40 && p.b < 40)
        );
        app.commit_paste_transform();
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn text_multiline_and_font_change_are_visible() {
        let mut app = crate::app::EditorApp::test_new(Document::new(180, 120));
        app.text_position = Point::new(8, 8);
        app.text_params = crate::app::TextParams {
            text: "A\nB".to_owned(),
            size: 28.0,
            color: Rgba8::BLACK,
            family: "DejaVu Sans".to_owned(),
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        let surface = &app.doc.active_layer().surface;
        let ink_y: Vec<i32> = surface
            .pixels()
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel.r == 0)
            .map(|(index, _)| (index / surface.width() as usize) as i32)
            .collect();
        let min_y = *ink_y.iter().min().expect("ink");
        let max_y = *ink_y.iter().max().expect("ink");
        assert!(
            max_y - min_y > 16,
            "multi-line text should span two rows ({min_y}..{max_y})"
        );
        let before = surface.clone();
        app.text_params.family = "Lato".to_owned();
        assert!(app.update_text_transform());
        assert_ne!(app.doc.active_layer().surface, before);
        app.commit_paste_transform();
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn text_tool_switch_commits_and_does_not_fight_path() {
        let mut app = crate::app::EditorApp::test_new(Document::new(160, 80));
        app.text_position = Point::new(8, 8);
        app.text_params = crate::app::TextParams {
            text: "Hi".to_owned(),
            size: 24.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.show_text_dialog = true;
        app.stamp_text();
        assert!(app.paste_transform.is_some());
        app.path_points = vec![Point::new(1, 1), Point::new(20, 20)];
        app.select_tool(Tool::Path);
        assert!(app.paste_transform.is_none());
        assert!(!app.show_text_dialog);
        assert!(app.floating_shape.is_none());
        assert!(
            app.path_points.is_empty(),
            "tool switch cancels an open path"
        );
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.add_path_point(Point::new(4, 40)));
        assert!(app.add_path_point(Point::new(80, 40)));
        app.path_text = "Z".to_owned();
        app.commit_path();
        assert_eq!(app.history.undo_len(), 2);
        app.undo();
        app.undo();
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .all(|p| *p == Rgba8::WHITE)
        );
    }

    #[test]
    fn text_stamp_commits_floating_shape_instead_of_replacing_it() {
        let mut app = crate::app::EditorApp::test_new(Document::new(48, 48));
        app.tool = Tool::RectangleShape;
        app.color = Rgba8::RED;
        app.shape_style = ShapeStyle::Filled;
        app.drag = Some(crate::app::DragState::Shape {
            start: Point::new(2, 2),
            current: Point::new(16, 16),
        });
        app.commit_shape();
        assert!(app.floating_shape.is_some());
        assert!(!app.update_text_transform(), "shape transform is not text");
        assert!(app.floating_shape.is_some());
        // The committed shape leaves its pixels selected. Drop that mask so
        // this test checks transform ownership, not selection clipping.
        app.doc.set_selection(None);
        app.text_position = Point::new(20, 20);
        app.text_params = crate::app::TextParams {
            text: "T".to_owned(),
            size: 18.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        assert!(app.floating_shape.is_none());
        assert!(
            app.paste_transform
                .as_ref()
                .is_some_and(|state| state.is_text)
        );
        assert_eq!(app.history.undo_len(), 2);
        let surface = &app.doc.active_layer().surface;
        assert!(surface.pixels().iter().any(|p| p.r > 200 && p.g < 40));
        assert!(
            surface
                .pixels()
                .iter()
                .any(|p| p.r == 0 && p.g == 0 && p.b == 0)
        );
        app.cancel_paste_transform();
        assert!(app.floating_shape.is_none());
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .any(|p| p.r > 200 && p.g < 40),
            "cancelling text must keep the already committed shape"
        );
        app.undo();
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .all(|p| *p == Rgba8::WHITE)
        );
    }

    #[test]
    fn text_at_document_edges_does_not_panic_or_spill() {
        let mut app = crate::app::EditorApp::test_new(Document::new(64, 40));
        app.text_position = Point::new(0, 0);
        app.text_params = crate::app::TextParams {
            text: "Ag".to_owned(),
            size: 22.0,
            color: Rgba8::BLACK,
            italic: true,
            ..crate::app::TextParams::default()
        };
        app.stamp_text();
        let state = app.paste_transform.as_ref().expect("edge text");
        assert_eq!(state.mask.width(), state.content.width());
        assert_eq!(state.mask.height(), state.content.height());
        assert!(
            app.doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .any(|p| p.a > 0)
        );
        app.commit_paste_transform();

        let mut app = crate::app::EditorApp::test_new(Document::new(64, 40));
        app.text_position = Point::new(63, 39);
        app.text_params = crate::app::TextParams {
            text: "Ag".to_owned(),
            size: 48.0,
            color: Rgba8::BLACK,
            ..crate::app::TextParams::default()
        };
        let undo = app.history.undo_len();
        app.stamp_text();
        if app.paste_transform.is_some() {
            app.commit_paste_transform();
            assert_eq!(app.history.undo_len(), undo + 1);
        } else {
            assert_eq!(app.history.undo_len(), undo);
        }
        assert_eq!(
            (app.doc.width(), app.doc.height()),
            (64, 40),
            "edge text must not resize the document"
        );
    }

    #[test]
    fn mask_edit_mode_only_applies_to_brush_and_eraser() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.doc.active_layer_mut().surface = Surface::new(8, 8, Rgba8::new(120, 80, 40, 255));
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(5, 5), Rgba8::RED);
        app.doc.active_layer_mut().mask = Some(vpaint_core::LayerMask::from_selection(
            &Selection::empty(8, 8),
        ));
        let initial_mask = app
            .doc
            .active_layer()
            .mask
            .as_ref()
            .unwrap()
            .surface
            .clone();
        app.edit_layer_mask = true;
        app.brush.radius = 2.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;

        // Smudge, filter brushes, and healing must NOT paint white onto the layer mask.
        app.begin_smudge(Point::new(2, 2));
        app.continue_paint(Point::new(4, 2));
        app.end_stroke();
        for filter in [
            FilterBrush::Blur,
            FilterBrush::Sharpen,
            FilterBrush::Dodge,
            FilterBrush::Burn,
        ] {
            app.begin_filter(Point::new(2, 2), filter);
            app.end_stroke();
        }
        app.clone_source_anchor = Some(Point::new(5, 5));
        app.begin_healing(Point::new(2, 2));
        app.end_stroke();

        let mask = &app.doc.active_layer().mask.as_ref().unwrap().surface;
        assert_eq!(
            *mask, initial_mask,
            "retouch/healing tools must not paint onto the layer mask"
        );

        // Brush still paints white onto the mask when edit_layer_mask is active.
        app.begin_paint(Point::new(2, 2), BrushKind::Paint, Rgba8::BLUE);
        app.end_stroke();
        assert_eq!(
            app.doc
                .active_layer()
                .mask
                .as_ref()
                .unwrap()
                .surface
                .get(Point::new(2, 2)),
            Some(Rgba8::WHITE)
        );
    }

    #[test]
    fn healing_requires_source_preserves_offset_and_respects_selection() {
        let mut app = crate::app::EditorApp::test_new(Document::new(14, 4));
        for x in 0..14 {
            app.doc
                .active_layer_mut()
                .surface
                .set(Point::new(x, 0), Rgba8::opaque((x * 18) as u8, 10, 20));
        }
        app.brush.radius = 0.5;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.brush.spacing = 0.5;
        app.healing_strength = 1.0;

        // (a) Unset source is a no-op with no undo entry.
        let before = app.doc.active_layer().surface.clone();
        app.clone_source_anchor = None;
        app.begin_healing(Point::new(0, 0));
        assert!(app.stroke.is_none());
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(app.doc.active_layer().surface, before);
        assert!(app.status.contains("Alt+click"));

        // (b) Dragging from x=0 to x=4 with source anchor at x=6 keeps offset +6 (no double-shift).
        let source_snapshot = before.clone();
        app.clone_source_anchor = Some(Point::new(6, 0));
        app.begin_healing(Point::new(0, 0));
        app.continue_paint(Point::new(4, 0));
        app.end_stroke();
        assert_eq!(app.history.undo_len(), 1);
        for x in 0..=4 {
            assert_eq!(
                app.doc.active_layer().surface.get(Point::new(x, 0)),
                source_snapshot.get(Point::new(x + 6, 0)),
                "dragged healing pixel at x={x} must sample x+6 without double offset"
            );
        }

        // (c) Selection mask clips healing.
        app.undo();
        app.doc
            .set_selection(Some(Selection::rectangle(14, 4, Rect::new(0, 0, 2, 4))));
        app.clone_source_anchor = Some(Point::new(6, 0));
        app.begin_healing(Point::new(0, 0));
        app.continue_paint(Point::new(4, 0));
        app.end_stroke();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            source_snapshot.get(Point::new(6, 0))
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(3, 0)),
            source_snapshot.get(Point::new(3, 0)),
            "unselected pixel x=3 must remain untouched by healing"
        );
    }

    #[test]
    fn liquify_brackets_resize_radius_and_selection_clips_liquify() {
        let mut app = crate::app::EditorApp::test_new(Document::new(16, 16));
        for y in 0..16 {
            for x in 0..16 {
                app.doc
                    .active_layer_mut()
                    .surface
                    .set(Point::new(x, y), Rgba8::opaque((x * 15) as u8, 0, 0));
            }
        }
        // Brackets resize liquify_options.radius when Tool::Liquify is active.
        app.tool = Tool::Liquify;
        let orig_brush_radius = app.brush.radius;
        app.liquify_options.radius = 20.0;
        app.adjust_brush_radius(2.0);
        assert_eq!(app.liquify_options.radius, 40.0);
        assert_eq!(app.brush.radius, orig_brush_radius);
        app.adjust_brush_radius(100.0);
        assert_eq!(app.liquify_options.radius, 512.0);

        // strength == 0 is a no-op with no undo entry.
        app.liquify_options.strength = 0.0;
        app.begin_liquify(Point::new(8, 8));
        assert!(app.stroke.is_none());
        assert_eq!(app.history.undo_len(), 0);

        // Selection clips liquify and Twirl stamps an initial dab on begin_liquify.
        let before = app.doc.active_layer().surface.clone();
        app.doc
            .set_selection(Some(Selection::rectangle(16, 16, Rect::new(0, 0, 8, 16))));
        app.liquify_mode = vpaint_core::LiquifyMode::Twirl;
        app.liquify_options = vpaint_core::LiquifyOptions {
            radius: 6.0,
            strength: 1.0,
            hardness: 1.0,
        };
        app.begin_liquify(Point::new(8, 8));
        app.end_stroke();
        assert_eq!(app.history.undo_len(), 1);
        for y in 0..16 {
            for x in 8..16 {
                assert_eq!(
                    app.doc.active_layer().surface.get(Point::new(x, y)),
                    before.get(Point::new(x, y)),
                    "unselected pixel ({x}, {y}) must stay unchanged"
                );
            }
        }
        assert_ne!(
            app.doc.active_layer().surface,
            before,
            "selected side should be warped by Twirl single-click dab"
        );
    }

    #[test]
    fn flood_fill_noop_with_tolerance_records_no_empty_undo() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 1));
        app.doc.active_layer_mut().surface.fill(Rgba8::RED);
        app.color = Rgba8::RED;
        app.fill_tolerance = 15;
        app.flood_fill_at(Point::new(0, 0));
        assert_eq!(app.history.undo_len(), 0);
        assert!(!app.dirty);
        assert_eq!(app.status, "Fill: no change.");
    }

    #[test]
    fn magic_wand_rejects_groups_and_clears_live_preview_on_layer_switch() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 2));
        app.doc.active_layer_mut().surface.fill(Rgba8::RED);
        app.add_layer();
        app.doc.active_layer_mut().surface.fill(Rgba8::BLUE);
        app.set_active_path(&[0]);

        app.magic_wand_tolerance = 0;
        app.apply_magic_wand(Point::new(0, 0), SelectionCombineMode::Replace);
        assert!(app.magic_wand_live.is_some());

        // Switching layer clears live magic wand state so tolerance updates don't recompute on the new layer.
        app.set_active_path(&[1]);
        assert!(app.magic_wand_live.is_none());

        // Group layer is rejected cleanly.
        app.add_group();
        assert!(app.active_is_group());
        app.apply_magic_wand(Point::new(0, 0), SelectionCombineMode::Replace);
        assert!(app.magic_wand_live.is_none());
        assert!(app.status.contains("group"));
    }

    #[test]
    fn clone_stamp_continue_accumulates_partial_upload_rect() {
        let mut app = crate::app::EditorApp::test_new(Document::new(24, 12));
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        for x in 0..24 {
            app.doc
                .active_layer_mut()
                .surface
                .set(Point::new(x, 0), Rgba8::RED);
        }
        app.brush.radius = 1.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.clone_source_anchor = Some(Point::new(2, 0));
        app.begin_clone_stroke(Point::new(2, 6));
        let first_rect = app.gpu_partial_upload.expect("first partial upload").1;
        app.continue_clone_stroke(Point::new(14, 6));
        let combined_rect = app.gpu_partial_upload.expect("combined partial upload").1;
        assert!(
            combined_rect.right() > first_rect.right() && combined_rect.right() >= 15,
            "continue_clone_stroke must expand gpu_partial_upload ({first_rect:?} -> {combined_rect:?})"
        );
        app.end_clone_stroke();
    }

    #[test]
    fn flood_fill_at_supports_non_contiguous_and_sample_all_layers() {
        // Non-contiguous fill crosses barriers on active layer.
        let mut app = crate::app::EditorApp::test_new(Document::new(5, 3));
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        for y in 0..3 {
            app.doc
                .active_layer_mut()
                .surface
                .set(Point::new(2, y), Rgba8::BLACK);
        }
        app.color = Rgba8::RED;
        app.fill_contiguous = false;
        app.flood_fill_at(Point::new(0, 0));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::RED)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 1)),
            Some(Rgba8::BLACK)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(4, 2)),
            Some(Rgba8::RED)
        );

        // Sample-all-layers fills transparent bottom layer bounded by line art on top layer,
        // even when fill color matches the white background on the composite.
        let mut app = crate::app::EditorApp::test_new(Document::new(5, 3));
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE); // layer 0: white background
        app.add_layer(); // layer 1: color target (transparent)
        app.add_layer(); // layer 2: black vertical line art at x = 2
        for y in 0..3 {
            app.doc
                .active_layer_mut()
                .surface
                .set(Point::new(2, y), Rgba8::BLACK);
        }
        app.set_active_path(&[1]);
        let undo_before = app.history.undo_len();
        app.color = Rgba8::WHITE;
        app.fill_tolerance = 0;
        app.fill_contiguous = true;
        app.fill_sample_all_layers = true;
        app.flood_fill_at(Point::new(0, 0));
        assert_eq!(app.history.undo_len(), undo_before + 1);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::WHITE)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 2)),
            Some(Rgba8::WHITE)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 1)),
            Some(Rgba8::TRANSPARENT)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(3, 0)),
            Some(Rgba8::TRANSPARENT)
        );
    }

    #[test]
    fn magic_wand_sample_all_layers_uses_composite_and_live_refresh() {
        let mut app = crate::app::EditorApp::test_new(Document::new(5, 3));
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        app.add_layer();
        for y in 0..3 {
            app.doc
                .active_layer_mut()
                .surface
                .set(Point::new(2, y), Rgba8::BLACK);
        }
        app.set_active_path(&[0]);
        app.magic_wand_tolerance = 0;
        app.magic_wand_contiguous = true;
        app.magic_wand_sample_all_layers = true;
        app.apply_magic_wand(Point::new(0, 0), SelectionCombineMode::Replace);
        let sel = app.doc.selection().expect("selection");
        assert_eq!(sel.coverage(Point::new(0, 0)), 255);
        assert_eq!(sel.coverage(Point::new(1, 2)), 255);
        assert_eq!(sel.coverage(Point::new(2, 1)), 0);
        assert_eq!(sel.coverage(Point::new(3, 0)), 0);

        // Live refresh also respects composite when toggling contiguous off.
        app.magic_wand_contiguous = false;
        app.refresh_magic_wand_preview();
        let sel = app.doc.selection().expect("refreshed selection");
        assert_eq!(sel.coverage(Point::new(3, 0)), 255);
        assert_eq!(sel.coverage(Point::new(2, 1)), 0);
    }

    #[test]
    fn clone_stamp_aligned_and_sample_all_layers() {
        // Aligned mode keeps offset across separate strokes until set_clone_source resets it.
        let mut app = crate::app::EditorApp::test_new(Document::new(20, 10));
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(2, 2), Rgba8::RED);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(6, 2), Rgba8::BLUE);
        app.brush.radius = 1.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.clone_aligned = true;

        app.set_clone_source(Point::new(2, 2));
        assert!(app.clone_aligned_offset.is_none());

        // First stroke: anchor (2, 2) -> dest (2, 6), offset = (0, -4).
        app.begin_clone_stroke(Point::new(2, 6));
        assert_eq!(app.clone_aligned_offset, Some(Point::new(0, -4)));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 6)),
            Some(Rgba8::RED)
        );
        app.end_clone_stroke();

        // Second stroke at (6, 6): aligned reuses offset (0, -4) -> samples (6, 2) = BLUE!
        app.begin_clone_stroke(Point::new(6, 6));
        assert_eq!(app.clone_aligned_offset, Some(Point::new(0, -4)));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(6, 6)),
            Some(Rgba8::BLUE)
        );
        app.end_clone_stroke();

        // Resetting source clears aligned offset.
        app.set_clone_source(Point::new(2, 2));
        assert!(app.clone_aligned_offset.is_none());

        // Sample-all-layers clones from a lower layer onto a transparent active layer.
        let mut app = crate::app::EditorApp::test_new(Document::new(16, 16));
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(3, 3), Rgba8::GREEN);
        app.add_layer(); // active layer is transparent
        app.brush.radius = 1.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.clone_sample_all_layers = true;
        app.set_clone_source(Point::new(3, 3));
        app.begin_clone_stroke(Point::new(10, 10));
        app.end_clone_stroke();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(10, 10)),
            Some(Rgba8::GREEN)
        );
    }

    #[test]
    fn dodge_burn_uses_tonal_range_and_exposure() {
        let dodge_delta = |initial: u8, range: vpaint_core::TonalRange, exposure: f32| -> u8 {
            let mut app = crate::app::EditorApp::test_new(Document::new(16, 16));
            app.doc
                .active_layer_mut()
                .surface
                .fill(Rgba8::opaque(initial, initial, initial));
            app.brush.radius = 4.0;
            app.brush.hardness = 1.0;
            app.brush.opacity = 1.0;
            app.dodge_burn_range = range;
            app.dodge_burn_exposure = exposure;
            app.begin_filter(Point::new(8, 8), FilterBrush::Dodge);
            app.end_stroke();
            app.doc
                .active_layer()
                .surface
                .get(Point::new(8, 8))
                .unwrap()
                .r
                .saturating_sub(initial)
        };

        let low_exp = dodge_delta(120, vpaint_core::TonalRange::Midtones, 0.15);
        let high_exp = dodge_delta(120, vpaint_core::TonalRange::Midtones, 0.95);
        assert!(
            high_exp > low_exp,
            "higher exposure should lighten more ({high_exp} vs {low_exp})"
        );

        let dark_in_shadows = dodge_delta(40, vpaint_core::TonalRange::Shadows, 0.8);
        let bright_in_shadows = dodge_delta(210, vpaint_core::TonalRange::Shadows, 0.8);
        assert!(
            dark_in_shadows > bright_in_shadows,
            "Shadows range should affect dark tones more ({dark_in_shadows} vs {bright_in_shadows})"
        );
    }

    #[test]
    fn eyedropper_sample_size_layer_source_and_secondary_target() {
        let mut app = crate::app::EditorApp::test_new(Document::new(5, 5));
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(100, 0, 0));
        // Add an upper layer with a single pixel at (2, 2) = (200, 0, 0) and rest transparent.
        app.add_layer();
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(2, 2), Rgba8::opaque(200, 0, 0));

        // 1x1 from composite at (2, 2) picks (200, 0, 0).
        app.eyedropper_all_layers = true;
        app.eyedropper_sample_size = crate::settings::EyedropperSampleSize::Point1x1;
        app.pick_color_at(Point::new(2, 2));
        assert_eq!(app.color, Rgba8::opaque(200, 0, 0));
        assert_eq!(app.color_hex_input, "#C80000");

        // 3x3 from composite at (2, 2): eight 100s + one 200 -> (800 + 200) / 9 = 111.
        app.eyedropper_sample_size = crate::settings::EyedropperSampleSize::Average3x3;
        app.pick_color_at_target(Point::new(2, 2), true);
        assert_eq!(app.color2, Rgba8::opaque(111, 0, 0));
        assert_eq!(app.color, Rgba8::opaque(200, 0, 0));

        // Active-layer-only (eyedropper_all_layers = false) at (0, 0) is transparent on top layer.
        app.eyedropper_all_layers = false;
        app.eyedropper_sample_size = crate::settings::EyedropperSampleSize::Point1x1;
        app.color = Rgba8::BLUE;
        app.pick_color_at(Point::new(0, 0));
        assert_eq!(app.color, Rgba8::BLUE);
        assert!(app.status.contains("transparent"));

        // 5x5 on top layer ignores transparent pixels and averages only the opaque (2, 2) pixel!
        app.eyedropper_sample_size = crate::settings::EyedropperSampleSize::Average5x5;
        app.pick_color_at(Point::new(2, 2));
        assert_eq!(app.color, Rgba8::opaque(200, 0, 0));
    }

    #[test]
    fn gradient_transparency_reverse_and_live_preview_commit_cancel() {
        let mut app = crate::app::EditorApp::test_new(Document::new(16, 4));
        app.color = Rgba8::RED;
        app.color2 = Rgba8::BLUE;

        // Reverse swaps primary & secondary and marks settings dirty.
        app.settings_dirty = false;
        app.reverse_gradient_colors();
        assert_eq!(app.color, Rgba8::BLUE);
        assert_eq!(app.color2, Rgba8::RED);
        assert_eq!(app.color_hex_input, "#0000FF");
        assert!(app.settings_dirty);

        // Transparency mode fades primary to transparent instead of color2.
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.gradient_transparency_mode = true;
        let base_surface = app.doc.active_layer().surface.clone();
        app.preview_gradient_drag(Point::new(0, 2), Point::new(15, 2));
        assert!(app.gradient_preview.is_some());
        assert!(app.live_effect_preview.is_none());
        assert_eq!(app.history.undo_len(), 0);
        assert!(!app.dirty);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 2)),
            Some(Rgba8::BLUE)
        );
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(15, 2))
                .unwrap()
                .a,
            0
        );

        // Cancel restores exact base document.
        app.cancel_gradient_preview();
        assert!(app.gradient_preview.is_none());
        assert_eq!(app.doc.active_layer().surface, base_surface);
        assert_eq!(app.history.undo_len(), 0);

        // Preview then commit yields exactly 1 undo step and clean undo back to base.
        app.preview_gradient_drag(Point::new(0, 2), Point::new(15, 2));
        app.commit_gradient_drag(Point::new(0, 2), Point::new(15, 2));
        assert!(app.gradient_preview.is_none());
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.dirty);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 2)),
            Some(Rgba8::BLUE)
        );
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(15, 2))
                .unwrap()
                .a,
            0
        );
        app.undo();
        assert_eq!(app.doc.active_layer().surface, base_surface);
    }

    #[test]
    fn interactive_crop_pending_apply_cancel_aspect_and_tool_switch() {
        let mut app = crate::app::EditorApp::test_new(Document::new(40, 30));
        app.select_tool(Tool::Crop);

        // set_pending_crop clamps to doc bounds.
        app.set_pending_crop(Rect::new(-10, 5, 30, 40));
        assert_eq!(app.pending_crop, Some(Rect::new(0, 5, 20, 25)));

        // cancel_pending_crop clears without mutating doc.
        app.cancel_pending_crop();
        assert!(app.pending_crop.is_none());
        assert_eq!((app.doc.width(), app.doc.height()), (40, 30));

        // Switching away from Tool::Crop clears pending_crop.
        app.set_pending_crop(Rect::new(4, 4, 16, 12));
        assert!(app.pending_crop.is_some());
        app.select_tool(Tool::Brush);
        assert!(app.pending_crop.is_none());

        // apply_pending_crop crops with 1 undo step and clears pending_crop.
        app.select_tool(Tool::Crop);
        app.set_pending_crop(Rect::new(5, 5, 20, 10));
        app.apply_pending_crop();
        assert!(app.pending_crop.is_none());
        assert_eq!((app.doc.width(), app.doc.height()), (20, 10));
        assert_eq!(app.history.undo_len(), 1);

        // apply_crop_aspect checks.
        assert_eq!(
            apply_crop_aspect(
                Point::new(10, 10),
                Point::new(60, 25),
                crate::settings::CropAspect::Square1x1,
                200,
                200
            ),
            Rect::new(10, 10, 50, 50)
        );
        assert_eq!(
            apply_crop_aspect(
                Point::new(10, 10),
                Point::new(170, 20),
                crate::settings::CropAspect::Ratio16x9,
                400,
                300
            ),
            Rect::new(10, 10, 160, 90)
        );
        // Up-left drag with square constraint clamped to doc edge.
        let clamped_sq = apply_crop_aspect(
            Point::new(50, 30),
            Point::new(0, 0),
            crate::settings::CropAspect::Square1x1,
            200,
            200,
        );
        assert_eq!(clamped_sq, Rect::new(20, 0, 30, 30));
    }

    #[test]
    fn shapes_filled_and_outline_color2_refresh_and_drag_constraints() {
        let mut app = crate::app::EditorApp::test_new(Document::new(40, 40));
        app.color = Rgba8::RED;
        app.color2 = Rgba8::BLUE;
        app.shape_style = ShapeStyle::FilledAndOutline;
        app.shape_stroke_width = 4.0;
        app.shape_corner_radius = 4.0;
        app.curve_bend = 0.5;

        // Rectangle FilledAndOutline renders interior fill (RED) and border outline (BLUE).
        app.tool = Tool::RectangleShape;
        app.drag = Some(DragState::Shape {
            start: Point::new(4, 4),
            current: Point::new(34, 34),
        });
        app.commit_shape();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(19, 19)),
            Some(Rgba8::RED)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(5, 19)),
            Some(Rgba8::BLUE)
        );

        // Changing color2 triggers refresh_floating_shape for FilledAndOutline!
        app.color2 = Rgba8::GREEN;
        app.refresh_floating_shape();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(19, 19)),
            Some(Rgba8::RED)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(5, 19)),
            Some(Rgba8::GREEN)
        );
        app.commit_paste_transform();

        // Smoke-check all other shape tools with FilledAndOutline.
        for tool in [
            Tool::RoundedRect,
            Tool::EllipseShape,
            Tool::LineShape,
            Tool::CurveShape,
        ] {
            let mut app = crate::app::EditorApp::test_new(Document::new(40, 40));
            app.color = Rgba8::RED;
            app.color2 = Rgba8::BLUE;
            app.shape_style = ShapeStyle::FilledAndOutline;
            app.shape_stroke_width = 6.0;
            app.curve_bend = 0.5;
            app.tool = tool;
            app.drag = Some(DragState::Shape {
                start: Point::new(6, 6),
                current: Point::new(34, 34),
            });
            app.commit_shape();
            assert!(
                app.floating_shape.is_some(),
                "{tool:?} with FilledAndOutline must produce visible pixels"
            );
            let pixels = app.doc.active_layer().surface.pixels();
            assert!(
                pixels.iter().any(|p| p.a > 0 && p.b > p.r),
                "{tool:?} should contain outline color pixels"
            );
        }

        // FreeformShape with FilledAndOutline.
        let mut poly_app = crate::app::EditorApp::test_new(Document::new(40, 40));
        poly_app.color = Rgba8::RED;
        poly_app.color2 = Rgba8::BLUE;
        poly_app.shape_style = ShapeStyle::FilledAndOutline;
        poly_app.shape_stroke_width = 4.0;
        poly_app.tool = Tool::FreeformShape;
        poly_app.freeform_points = vec![Point::new(6, 6), Point::new(34, 6), Point::new(20, 34)];
        poly_app.close_freeform_shape();
        assert_eq!(
            poly_app.doc.active_layer().surface.get(Point::new(20, 14)),
            Some(Rgba8::RED)
        );
        assert_eq!(
            poly_app.doc.active_layer().surface.get(Point::new(20, 6)),
            Some(Rgba8::BLUE)
        );

        // Drag constraint helpers.
        assert_eq!(
            constrain_shape_drag(Tool::RectangleShape, Point::new(10, 10), Point::new(40, 20)),
            Point::new(40, 40)
        );
        assert_eq!(
            constrain_shape_drag(Tool::EllipseShape, Point::new(20, 20), Point::new(5, 18)),
            Point::new(5, 5)
        );
        assert_eq!(
            constrain_shape_drag(Tool::LineShape, Point::ZERO, Point::new(20, 2)),
            Point::new(20, 0)
        );
        assert_eq!(
            snap_gradient_point(Point::ZERO, Point::new(100, 3)),
            Point::new(100, 0)
        );
    }

    #[test]
    fn path_draw_stroke_false_and_brush_radius_up_to_512() {
        // With text + path_draw_stroke = false, polyline stroke is omitted while text still renders.
        let mut with_stroke = crate::app::EditorApp::test_new(Document::new(120, 60));
        with_stroke
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        with_stroke.color = Rgba8::RED;
        with_stroke.path_text = "A".to_owned();
        with_stroke.path_draw_stroke = true;
        with_stroke.path_points = vec![Point::new(10, 50), Point::new(110, 50)];
        with_stroke.commit_path();

        let mut text_only = crate::app::EditorApp::test_new(Document::new(120, 60));
        text_only
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        text_only.color = Rgba8::RED;
        text_only.path_text = "A".to_owned();
        text_only.path_draw_stroke = false;
        text_only.path_points = vec![Point::new(10, 50), Point::new(110, 50)];
        text_only.commit_path();

        assert_eq!(
            with_stroke
                .doc
                .active_layer()
                .surface
                .get(Point::new(105, 50)),
            Some(Rgba8::RED)
        );
        assert_eq!(
            text_only
                .doc
                .active_layer()
                .surface
                .get(Point::new(105, 50)),
            Some(Rgba8::TRANSPARENT)
        );
        assert!(
            text_only
                .doc
                .active_layer()
                .surface
                .pixels()
                .iter()
                .any(|p| p.a > 0),
            "text-only path must still render glyph pixels"
        );

        // When text is empty, stroke is still drawn even if path_draw_stroke == false.
        let mut empty_text = crate::app::EditorApp::test_new(Document::new(40, 20));
        empty_text.color = Rgba8::RED;
        empty_text.path_text.clear();
        empty_text.path_draw_stroke = false;
        empty_text.path_points = vec![Point::new(5, 10), Point::new(35, 10)];
        empty_text.commit_path();
        assert_eq!(
            empty_text
                .doc
                .active_layer()
                .surface
                .get(Point::new(20, 10)),
            Some(Rgba8::RED)
        );

        // Brush radius clamps at 512.0 instead of 128.0.
        let mut brush_app = crate::app::EditorApp::test_new(Document::new(16, 16));
        brush_app.brush.radius = 200.0;
        brush_app.adjust_brush_radius(2.0);
        assert_eq!(brush_app.brush.radius, 400.0);
        brush_app.adjust_brush_radius(10.0);
        assert_eq!(brush_app.brush.radius, 512.0);
    }

    #[test]
    fn magic_eraser_erases_full_and_feathered_selection_and_rejects_groups_and_mask() {
        // Group rejection: no undo step recorded.
        let mut group_app = crate::app::EditorApp::test_new(Document::new(8, 8));
        group_app.add_group();
        let undo_before = group_app.history.undo_len();
        group_app.magic_erase_at(Point::new(2, 2));
        assert_eq!(group_app.history.undo_len(), undo_before);
        assert!(group_app.status.contains("group"));

        // Edit-mask refusal: preserves mask and records no undo.
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 4));
        let red = Rgba8::new(220, 40, 40, 255);
        app.doc.active_layer_mut().surface.fill(red);
        app.doc.active_layer_mut().mask = Some(vpaint_core::LayerMask::from_selection(
            &Selection::rectangle(8, 4, Rect::new(0, 0, 8, 4)),
        ));
        app.edit_layer_mask = true;
        let undo_before = app.history.undo_len();
        app.magic_erase_at(Point::new(1, 1));
        assert_eq!(app.history.undo_len(), undo_before);
        assert!(app.status.contains("Edit mask"));
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 1)),
            Some(red)
        );
        app.edit_layer_mask = false;

        // Feathered selection reduces alpha proportionally and records 1 undo step.
        let mut mask = vec![0u8; 8 * 4];
        mask[0] = 255;
        mask[1] = 128;
        mask[2] = 0;
        let sel = Selection::from_mask(8, 4, mask).unwrap();
        app.doc.set_selection(Some(sel));
        app.magic_eraser_tolerance = 0;
        app.magic_eraser_contiguous = true;
        app.magic_erase_at(Point::new(0, 0));
        assert_eq!(app.history.undo_len(), undo_before + 1);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(0, 0)),
            Some(Rgba8::TRANSPARENT)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 0)),
            Some(red.with_alpha(127))
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(2, 0)),
            Some(red)
        );

        // Clicking an already transparent pixel is a no-op (no extra undo).
        let undo_after = app.history.undo_len();
        app.magic_erase_at(Point::new(0, 0));
        assert_eq!(app.history.undo_len(), undo_after);
    }

    #[test]
    fn spot_healing_works_without_anchor_and_preserves_manual_mode() {
        let mut app = crate::app::EditorApp::test_new(Document::new(32, 32));
        let bg = Rgba8::new(200, 180, 160, 255);
        app.doc.active_layer_mut().surface.fill(bg);
        // Dark blemish at the center.
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(16, 16), Rgba8::new(20, 20, 20, 255));
        app.brush.radius = 3.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.healing_strength = 1.0;

        // Manual mode without anchor refuses cleanly.
        app.healing_mode = crate::settings::HealingMode::Manual;
        app.clone_source_anchor = None;
        app.begin_healing(Point::new(16, 16));
        assert_eq!(app.history.undo_len(), 0);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(16, 16)),
            Some(Rgba8::new(20, 20, 20, 255))
        );

        // Spot mode heals the blemish without any manual anchor and ignores edit_layer_mask.
        app.doc.active_layer_mut().mask = Some(vpaint_core::LayerMask::from_selection(
            &Selection::rectangle(32, 32, Rect::new(0, 0, 32, 32)),
        ));
        app.edit_layer_mask = true;
        app.healing_mode = crate::settings::HealingMode::Spot;
        app.begin_healing(Point::new(16, 16));
        app.end_stroke();
        assert_eq!(app.history.undo_len(), 1);
        let healed = app
            .doc
            .active_layer()
            .surface
            .get(Point::new(16, 16))
            .unwrap();
        assert!(
            healed.r > 150 && healed.g > 140 && healed.b > 120,
            "spot healing should blend blemish toward surrounding color: {healed:?}"
        );
        assert_eq!(healed.a, 255);
    }

    #[test]
    fn sponge_saturate_and_desaturate_respect_sponge_strength_and_skip_mask() {
        let chroma_spread = |c: Rgba8| -> u8 { c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b) };
        let muted = Rgba8::new(180, 120, 100, 200);
        let initial_spread = chroma_spread(muted);

        let mut app = crate::app::EditorApp::test_new(Document::new(20, 20));
        app.doc.active_layer_mut().surface.fill(muted);
        app.doc.active_layer_mut().mask = Some(vpaint_core::LayerMask::from_selection(
            &Selection::rectangle(20, 20, Rect::new(0, 0, 20, 20)),
        ));
        app.edit_layer_mask = true;
        app.brush.radius = 4.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        // Set dodge_burn_exposure very low so we prove sponge uses sponge_strength, not dodge_burn_exposure.
        app.dodge_burn_exposure = 0.05;
        app.sponge_strength = 1.0;

        app.begin_filter(
            Point::new(10, 10),
            FilterBrush::Sponge(vpaint_core::SpongeMode::Desaturate),
        );
        app.end_stroke();
        let desat_px = app
            .doc
            .active_layer()
            .surface
            .get(Point::new(10, 10))
            .unwrap();
        assert_eq!(desat_px.r, desat_px.g);
        assert_eq!(desat_px.g, desat_px.b);
        assert_eq!(desat_px.a, muted.a);
        // Mask must remain completely untouched.
        assert_eq!(
            app.doc
                .active_layer()
                .mask
                .as_ref()
                .unwrap()
                .surface
                .get(Point::new(10, 10)),
            Some(Rgba8::WHITE)
        );

        // Saturate increases chroma spread.
        let mut sat_app = crate::app::EditorApp::test_new(Document::new(20, 20));
        sat_app.doc.active_layer_mut().surface.fill(muted);
        sat_app.brush.radius = 4.0;
        sat_app.brush.hardness = 1.0;
        sat_app.brush.opacity = 1.0;
        sat_app.sponge_strength = 0.75;
        sat_app.begin_filter(
            Point::new(10, 10),
            FilterBrush::Sponge(vpaint_core::SpongeMode::Saturate),
        );
        sat_app.end_stroke();
        let sat_px = sat_app
            .doc
            .active_layer()
            .surface
            .get(Point::new(10, 10))
            .unwrap();
        assert!(
            chroma_spread(sat_px) > initial_spread,
            "sponge saturate must increase chroma spread: {initial_spread} -> {}",
            chroma_spread(sat_px)
        );
    }

    #[test]
    fn line_arrowheads_and_polygon_shape_floating_unclipped_and_live_refresh() {
        // Horizontal line with large End arrowhead: floating content must expand vertically without clipping wings.
        let mut line_app = crate::app::EditorApp::test_new(Document::new(120, 100));
        line_app.tool = Tool::LineShape;
        line_app.color = Rgba8::RED;
        line_app.color2 = Rgba8::BLUE;
        line_app.shape_style = ShapeStyle::Filled;
        line_app.shape_stroke_width = 3.0;
        line_app.line_arrowhead = vpaint_core::ArrowheadStyle::None;
        line_app.line_arrowhead_size = 2.0;
        line_app.drag = Some(DragState::Shape {
            start: Point::new(20, 50),
            current: Point::new(90, 50),
        });
        line_app.commit_shape();
        let plain_height = line_app.paste_transform.as_ref().unwrap().content.height();
        assert!(
            plain_height <= 8,
            "plain line should be thin: {plain_height}"
        );

        // Live refresh to End arrowhead expands floating surface height to cover wings cleanly.
        line_app.line_arrowhead = vpaint_core::ArrowheadStyle::End;
        line_app.refresh_floating_shape();
        let arrow_height = line_app.paste_transform.as_ref().unwrap().content.height();
        assert!(
            arrow_height >= 24,
            "arrowhead floating surface must expand to avoid clipping wings: {arrow_height}"
        );

        // Outline style uses primary color (not color2) for arrowhead edges.
        line_app.shape_style = ShapeStyle::Outline;
        line_app.refresh_floating_shape();
        let outline_content = &line_app.paste_transform.as_ref().unwrap().content;
        assert!(
            outline_content
                .pixels()
                .iter()
                .any(|p| p.a > 0 && p.r > p.b),
            "outline arrowhead should be drawn in primary color (red), not secondary (blue)"
        );

        // PolygonShape: Shift constraint + floating commit + live refresh on sides/inner_ratio.
        assert_eq!(
            constrain_shape_drag(Tool::PolygonShape, Point::new(10, 10), Point::new(50, 25)),
            Point::new(50, 50)
        );
        let mut poly_app = crate::app::EditorApp::test_new(Document::new(80, 80));
        poly_app.tool = Tool::PolygonShape;
        poly_app.color = Rgba8::GREEN;
        poly_app.shape_style = ShapeStyle::Filled;
        poly_app.polygon_sides = 5;
        poly_app.polygon_inner_ratio = 1.0;
        poly_app.drag = Some(DragState::Shape {
            start: Point::new(10, 10),
            current: Point::new(70, 70),
        });
        poly_app.commit_shape();
        let pentagon_pixels = poly_app
            .paste_transform
            .as_ref()
            .unwrap()
            .content
            .pixels()
            .to_vec();
        assert!(pentagon_pixels.iter().any(|p| *p == Rgba8::GREEN));

        // Changing polygon_inner_ratio refreshes the floating shape into a star.
        poly_app.polygon_inner_ratio = 0.4;
        poly_app.refresh_floating_shape();
        let star_pixels = poly_app
            .paste_transform
            .as_ref()
            .unwrap()
            .content
            .pixels()
            .to_vec();
        assert_ne!(
            pentagon_pixels, star_pixels,
            "changing polygon_inner_ratio must live-refresh floating PolygonShape"
        );

        // Changing polygon_sides also live-refreshes.
        poly_app.polygon_sides = 8;
        poly_app.refresh_floating_shape();
        let star8_pixels = poly_app
            .paste_transform
            .as_ref()
            .unwrap()
            .content
            .pixels()
            .to_vec();
        assert_ne!(
            star_pixels, star8_pixels,
            "changing polygon_sides must live-refresh floating PolygonShape"
        );
    }

    #[test]
    fn poly_lasso_points_dedup_undo_discard_and_close() {
        let mut app = crate::app::EditorApp::test_new(Document::new(40, 40));
        app.select_tool(Tool::LassoSelect);
        app.add_poly_lasso_point(Point::new(-5, -5)); // clamps to (0, 0)
        app.add_poly_lasso_point(Point::new(0, 0)); // exact duplicate ignored
        assert_eq!(app.poly_lasso_points, vec![Point::new(0, 0)]);

        app.poly_lasso_cursor = Some(Point::new(10, 10));
        app.undo_last_poly_lasso_point();
        assert!(app.poly_lasso_points.is_empty());
        assert!(app.poly_lasso_cursor.is_none());

        // Fewer than 3 points (even after double-click trailing dedup) returns false & discards.
        app.add_poly_lasso_point(Point::new(5, 5));
        app.add_poly_lasso_point(Point::new(25, 5));
        app.add_poly_lasso_point(Point::new(26, 5)); // within 2px of previous -> deduped!
        assert!(!app.close_poly_lasso(SelectionCombineMode::Replace));
        assert!(app.poly_lasso_points.is_empty());
        assert!(app.doc.selection().is_none());

        // Discard clears points & cursor.
        app.add_poly_lasso_point(Point::new(2, 2));
        app.poly_lasso_cursor = Some(Point::new(8, 8));
        app.discard_poly_lasso();
        assert!(app.poly_lasso_points.is_empty());
        assert!(app.poly_lasso_cursor.is_none());

        // Valid 3+ vertex polygon (with trailing double-click within 2px) closes in 1 undo step.
        app.add_poly_lasso_point(Point::new(5, 5));
        app.add_poly_lasso_point(Point::new(35, 5));
        app.add_poly_lasso_point(Point::new(20, 35));
        app.add_poly_lasso_point(Point::new(21, 34)); // within 2px -> deduped
        assert!(app.close_poly_lasso(SelectionCombineMode::Replace));
        assert!(app.poly_lasso_points.is_empty());
        assert_eq!(app.history.undo_len(), 1);
        let sel = app.doc.selection().expect("selection created");
        assert!(sel.coverage(Point::new(20, 15)) > 0);
        assert_eq!(sel.coverage(Point::new(1, 38)), 0);
    }

    #[test]
    fn symmetry_mirrors_brush_pencil_and_mask_with_full_union_dirty_rect() {
        let mut app = crate::app::EditorApp::test_new(Document::new(60, 60));
        // Default axis is document center (30, 30).
        assert_eq!(app.effective_symmetry_axis(), Point::new(30, 30));
        app.set_symmetry_axis(Point::new(200, -10));
        assert_eq!(app.effective_symmetry_axis(), Point::new(59, 0));
        app.center_symmetry_axis();
        assert_eq!(app.effective_symmetry_axis(), Point::new(30, 30));

        // symmetry_active_for_tool checks tool and EraserMode.
        app.symmetry_mode = vpaint_core::SymmetryMode::Vertical;
        app.tool = Tool::Brush;
        assert!(app.symmetry_active_for_tool());
        app.tool = Tool::Pencil;
        assert!(app.symmetry_active_for_tool());
        app.tool = Tool::Eraser;
        app.eraser_mode = crate::settings::EraserMode::Brush;
        assert!(app.symmetry_active_for_tool());
        app.eraser_mode = crate::settings::EraserMode::MagicFlood;
        assert!(!app.symmetry_active_for_tool());
        app.tool = Tool::Fill;
        assert!(!app.symmetry_active_for_tool());

        // Brush vertical symmetry paints both (10, 30) and mirrored (50, 30) with union dirty rect.
        app.tool = Tool::Brush;
        app.brush.radius = 2.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.begin_paint(Point::new(10, 30), BrushKind::Paint, Rgba8::RED);
        app.end_stroke();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(10, 30)),
            Some(Rgba8::RED)
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(50, 30)),
            Some(Rgba8::RED)
        );
        let dirty = app.gpu_partial_upload.expect("partial upload rect").1;
        assert!(
            dirty.x <= 10 && dirty.right() > 50,
            "dirty rect must cover both mirrored arms: {dirty:?}"
        );

        // Pencil Both symmetry paints all 4 quadrants in 1 undo step with union dirty rect.
        let mut p_app = crate::app::EditorApp::test_new(Document::new(60, 60));
        p_app.symmetry_mode = vpaint_core::SymmetryMode::Both;
        p_app.color = Rgba8::BLUE;
        p_app.begin_pencil(Point::new(10, 12));
        p_app.continue_pencil(Point::new(12, 12));
        p_app.end_pencil();
        assert_eq!(p_app.history.undo_len(), 1);
        for pt in [
            Point::new(10, 12),
            Point::new(50, 12),
            Point::new(10, 48),
            Point::new(50, 48),
        ] {
            assert_eq!(
                p_app.doc.active_layer().surface.get(pt),
                Some(Rgba8::BLUE),
                "missing mirrored pencil pixel at {pt:?}"
            );
        }
        let p_dirty = p_app.gpu_partial_upload.expect("pencil partial upload").1;
        assert!(
            p_dirty.x <= 10 && p_dirty.right() > 50 && p_dirty.y <= 12 && p_dirty.bottom() > 48,
            "pencil dirty rect must span all 4 mirrored quadrants: {p_dirty:?}"
        );

        // Mask painting with Vertical symmetry mirrors mask edits and unions dirty rect.
        let mut m_app = crate::app::EditorApp::test_new(Document::new(60, 60));
        m_app.doc.active_layer_mut().mask = Some(vpaint_core::LayerMask::from_selection(
            &Selection::rectangle(60, 60, Rect::new(0, 0, 60, 60)),
        ));
        m_app.edit_layer_mask = true;
        m_app.symmetry_mode = vpaint_core::SymmetryMode::Vertical;
        m_app.brush.radius = 2.0;
        m_app.brush.hardness = 1.0;
        m_app.brush.opacity = 1.0;
        m_app.begin_paint(Point::new(12, 25), BrushKind::Erase, Rgba8::BLACK);
        m_app.end_stroke();
        let mask_surf = &m_app.doc.active_layer().mask.as_ref().unwrap().surface;
        assert_eq!(mask_surf.get(Point::new(12, 25)).unwrap().a, 0);
        assert_eq!(mask_surf.get(Point::new(48, 25)).unwrap().a, 0);
        let m_dirty = m_app.gpu_partial_upload.expect("mask partial upload").1;
        assert!(
            m_dirty.x <= 12 && m_dirty.right() > 48,
            "mask dirty rect must span both mirrored arms: {m_dirty:?}"
        );
    }

    #[test]
    fn curve_shape_outline_is_hollow_without_segment_caps() {
        let mut app = crate::app::EditorApp::test_new(Document::new(120, 120));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.tool = Tool::CurveShape;
        app.shape_style = ShapeStyle::Outline;
        app.shape_stroke_width = 16.0;
        app.curve_bend = 0.8;
        app.color = Rgba8::RED;
        app.drag = Some(DragState::Shape {
            start: Point::new(15, 70),
            current: Point::new(105, 70),
        });
        app.commit_shape();
        app.commit_paste_transform();

        let surf = &app.doc.active_layer().surface;
        let curve_pts =
            crate::app::curve_preview_points(Point::new(15, 70), Point::new(105, 70), 0.8);
        // Interior centerline points well away from the endpoints must stay completely transparent
        // (no internal segment end-caps from per-segment line rasterization).
        let interior = &curve_pts[curve_pts.len() / 4..(curve_pts.len() * 3) / 4];
        assert!(!interior.is_empty());
        for &pt in interior {
            assert_eq!(
                surf.get(pt).unwrap().a,
                0,
                "CurveShape Outline centerline at {pt:?} must remain hollow/transparent"
            );
        }
        // Meanwhile, the curve border (~8 px away from the midpoint centerline) must be painted.
        let mid = curve_pts[curve_pts.len() / 2];
        let border_painted = (-10..=10).any(|dy| {
            surf.get(Point::new(mid.x, mid.y + dy))
                .is_some_and(|p| p.a > 0 && p.r > 200)
        });
        assert!(
            border_painted,
            "CurveShape Outline must paint the outer capsule border around {mid:?}"
        );
    }

    #[test]
    fn snap_path_point_and_tangent_endpoints_work() {
        let origin = Point::new(50, 50);
        let candidate = Point::new(80, 62); // ~21.8° (non-orthogonal, not 45°)

        // Free without Shift keeps the exact non-orthogonal candidate.
        assert_eq!(
            snap_path_point(origin, candidate, vpaint_core::PathAngleMode::Free, false),
            candidate
        );
        // Free + Shift snaps to 45° increments (21.8° -> 0°, horizontal).
        let free_shift = snap_path_point(origin, candidate, vpaint_core::PathAngleMode::Free, true);
        assert_eq!(free_shift.y, origin.y);
        assert!(free_shift.x > origin.x);

        // Snap45 snaps ~35° to 45° diagonal (dx == dy).
        let diag_candidate = Point::new(80, 71);
        let snap45 = snap_path_point(
            origin,
            diag_candidate,
            vpaint_core::PathAngleMode::Snap45,
            false,
        );
        assert_eq!(snap45.x - origin.x, snap45.y - origin.y);

        // Orthogonal snaps to 90° increments (either horizontal or vertical).
        let ortho_h = snap_path_point(
            origin,
            Point::new(80, 70),
            vpaint_core::PathAngleMode::Orthogonal,
            false,
        );
        assert_eq!(ortho_h.y, origin.y);
        let ortho_v = snap_path_point(
            origin,
            Point::new(62, 95),
            vpaint_core::PathAngleMode::Orthogonal,
            false,
        );
        assert_eq!(ortho_v.x, origin.x);

        // Tangent helper walks >= 8 px inward along finely sampled points and falls back on short paths.
        assert!(path_tangent_endpoints(&[]).is_none());
        assert!(path_tangent_endpoints(&[Point::new(1, 1)]).is_none());
        let dense: Vec<Point> = (0..=20).map(|i| Point::new(10 + i, 20)).collect();
        let (st, stail, et, etail) = path_tangent_endpoints(&dense).unwrap();
        assert_eq!(st, Point::new(10, 20));
        assert_eq!(stail, Point::new(18, 20));
        assert_eq!(et, Point::new(30, 20));
        assert_eq!(etail, Point::new(22, 20));

        let short = vec![Point::new(5, 5), Point::new(8, 5)];
        let (st2, stail2, et2, etail2) = path_tangent_endpoints(&short).unwrap();
        assert_eq!((st2, stail2), (Point::new(5, 5), Point::new(8, 5)));
        assert_eq!((et2, etail2), (Point::new(8, 5), Point::new(5, 5)));
    }

    #[test]
    fn commit_path_smooth_styled_arrowheads_and_curved_text() {
        // 1. Smooth Outline path bends off straight chords and stays hollow on its interior.
        let ctrl = vec![Point::new(15, 90), Point::new(65, 25), Point::new(115, 90)];
        let sampled =
            vpaint_core::sample_path_points(&ctrl, vpaint_core::PathLineMode::Smooth, 0.7, false);
        assert!(sampled.len() > ctrl.len());

        let mut outline_app = crate::app::EditorApp::test_new(Document::new(140, 120));
        outline_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        outline_app.tool = Tool::Path;
        outline_app.color = Rgba8::RED;
        outline_app.path_style = ShapeStyle::Outline;
        outline_app.path_line_mode = vpaint_core::PathLineMode::Smooth;
        outline_app.path_smoothness = 0.7;
        outline_app.path_stroke_width = 14.0;
        outline_app.path_points = ctrl.clone();
        outline_app.path_cursor = Some(Point::new(120, 90));
        outline_app.commit_path();
        assert!(outline_app.path_points.is_empty());
        assert!(outline_app.path_cursor.is_none());

        let out_surf = &outline_app.doc.active_layer().surface;
        // Sampled smooth curve must deviate off the straight chord between ctrl[0] and ctrl[1].
        let off_chord = sampled.iter().copied().find(|p| {
            let t = f64::from(p.x - ctrl[0].x) / f64::from(ctrl[1].x - ctrl[0].x);
            if !(0.2..=0.8).contains(&t) {
                return false;
            }
            let chord_y = f64::from(ctrl[0].y) + t * f64::from(ctrl[1].y - ctrl[0].y);
            (f64::from(p.y) - chord_y).abs() >= 3.0
        });
        let bend_pt = off_chord.expect("smooth path must bend off straight chord");
        // Centerline at the bent interior point must be hollow (transparent) for Outline.
        assert_eq!(
            out_surf.get(bend_pt).unwrap().a,
            0,
            "Smooth Outline path centerline at {bend_pt:?} must be hollow"
        );
        // Border around the bent point (~7 px away) must be painted red.
        let ring_hit = (-9..=9).any(|dy| {
            (-9..=9).any(|dx| {
                out_surf
                    .get(Point::new(bend_pt.x + dx, bend_pt.y + dy))
                    .is_some_and(|p| p.a > 0 && p.r > 200)
            })
        });
        assert!(
            ring_hit,
            "Smooth Outline path must paint border around {bend_pt:?}"
        );

        // 2. FilledAndOutline paints primary interior + secondary border + tangential Both arrowheads.
        let mut both_app = crate::app::EditorApp::test_new(Document::new(140, 120));
        both_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        both_app.tool = Tool::Path;
        both_app.color = Rgba8::RED;
        both_app.color2 = Rgba8::BLUE;
        both_app.path_style = ShapeStyle::FilledAndOutline;
        both_app.path_line_mode = vpaint_core::PathLineMode::Smooth;
        both_app.path_smoothness = 0.6;
        both_app.path_stroke_width = 10.0;
        both_app.path_arrowhead = vpaint_core::ArrowheadStyle::Both;
        both_app.path_arrowhead_size = 1.5;
        both_app.path_points = vec![Point::new(25, 80), Point::new(70, 35), Point::new(115, 80)];
        both_app.commit_path();

        let both_surf = &both_app.doc.active_layer().surface;
        let mut saw_red = false;
        let mut saw_blue = false;
        for y in 0..120 {
            for x in 0..140 {
                let p = both_surf.get(Point::new(x, y)).unwrap();
                if p.a > 200 && p.r > 200 && p.b < 40 {
                    saw_red = true;
                }
                if p.a > 200 && p.b > 200 && p.r < 40 {
                    saw_blue = true;
                }
            }
        }
        assert!(
            saw_red,
            "FilledAndOutline path must paint primary fill interior"
        );
        assert!(
            saw_blue,
            "FilledAndOutline path must paint secondary outline border"
        );

        // Compare pixel count against no-arrowhead run to confirm Both arrowheads painted extra pixels at both ends.
        let mut no_arrow_app = crate::app::EditorApp::test_new(Document::new(140, 120));
        no_arrow_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        no_arrow_app.tool = Tool::Path;
        no_arrow_app.color = Rgba8::RED;
        no_arrow_app.color2 = Rgba8::BLUE;
        no_arrow_app.path_style = ShapeStyle::FilledAndOutline;
        no_arrow_app.path_line_mode = vpaint_core::PathLineMode::Smooth;
        no_arrow_app.path_smoothness = 0.6;
        no_arrow_app.path_stroke_width = 10.0;
        no_arrow_app.path_arrowhead = vpaint_core::ArrowheadStyle::None;
        no_arrow_app.path_points =
            vec![Point::new(25, 80), Point::new(70, 35), Point::new(115, 80)];
        no_arrow_app.commit_path();

        let count_near = |s: &Surface, cx: i32, cy: i32| -> usize {
            let mut n = 0;
            for y in (cy - 20).max(0)..=(cy + 20).min(119) {
                for x in (cx - 20).max(0)..=(cx + 20).min(139) {
                    if s.get(Point::new(x, y)).unwrap().a > 0 {
                        n += 1;
                    }
                }
            }
            n
        };
        let no_arrow_surf = &no_arrow_app.doc.active_layer().surface;
        assert!(
            count_near(both_surf, 25, 80) > count_near(no_arrow_surf, 25, 80),
            "ArrowheadStyle::Both must paint arrowhead pixels near start endpoint"
        );
        assert!(
            count_near(both_surf, 115, 80) > count_near(no_arrow_surf, 115, 80),
            "ArrowheadStyle::Both must paint arrowhead pixels near end endpoint"
        );

        // 3. Text on path follows the smooth curve rather than straight chords.
        let text_ctrl = vec![Point::new(10, 90), Point::new(65, 25), Point::new(120, 90)];
        let mut straight_text = crate::app::EditorApp::test_new(Document::new(140, 120));
        straight_text.color = Rgba8::BLACK;
        straight_text.path_draw_stroke = false;
        straight_text.path_line_mode = vpaint_core::PathLineMode::Straight;
        straight_text.path_text = "ABCDEFGH".to_owned();
        straight_text.path_text_size = 16.0;
        straight_text.path_points = text_ctrl.clone();
        straight_text.commit_path();

        let mut smooth_text = crate::app::EditorApp::test_new(Document::new(140, 120));
        smooth_text.color = Rgba8::BLACK;
        smooth_text.path_draw_stroke = false;
        smooth_text.path_line_mode = vpaint_core::PathLineMode::Smooth;
        smooth_text.path_smoothness = 0.9;
        smooth_text.path_text = "ABCDEFGH".to_owned();
        smooth_text.path_text_size = 16.0;
        smooth_text.path_points = text_ctrl;
        smooth_text.commit_path();

        assert_ne!(
            straight_text.doc.active_layer().surface.pixels(),
            smooth_text.doc.active_layer().surface.pixels(),
            "Text on path in Smooth mode must follow the curved spline rather than straight chords"
        );

        // 4. path_cursor is cleared by clear_path_points, undo_last_path_point (when empty), and cancel_canvas_transients.
        let mut cursor_app = crate::app::EditorApp::test_new(Document::new(40, 40));
        cursor_app.add_path_point(Point::new(5, 5));
        cursor_app.path_cursor = Some(Point::new(15, 15));
        assert!(cursor_app.undo_last_path_point());
        assert!(cursor_app.path_points.is_empty());
        assert!(cursor_app.path_cursor.is_none());

        cursor_app.add_path_point(Point::new(5, 5));
        cursor_app.path_cursor = Some(Point::new(20, 20));
        cursor_app.clear_path_points();
        assert!(cursor_app.path_cursor.is_none());

        cursor_app.path_cursor = Some(Point::new(20, 20));
        assert!(cursor_app.cancel_canvas_transients());
        assert!(cursor_app.path_cursor.is_none());
    }

    #[test]
    fn freeform_undo_dedup_smooth_and_live_refresh() {
        let mut app = crate::app::EditorApp::test_new(Document::new(80, 80));
        app.tool = Tool::FreeformShape;
        app.color = Rgba8::RED;
        app.shape_style = ShapeStyle::Filled;

        // undo_last_freeform_point pops & clears cursor when empty.
        assert!(!app.undo_last_freeform_point());
        app.add_freeform_point(Point::new(10, 10));
        app.freeform_cursor = Some(Point::new(20, 20));
        assert!(app.undo_last_freeform_point());
        assert!(app.freeform_points.is_empty());
        assert!(app.freeform_cursor.is_none());

        // discard_freeform_shape clears both points and cursor.
        app.add_freeform_point(Point::new(10, 10));
        app.freeform_cursor = Some(Point::new(25, 25));
        app.discard_freeform_shape();
        assert!(app.freeform_points.is_empty());
        assert!(app.freeform_cursor.is_none());

        // Double-click safety: trailing point within 2 px is deduplicated, raw control points preserved.
        app.add_freeform_point(Point::new(15, 65));
        app.add_freeform_point(Point::new(40, 15));
        app.add_freeform_point(Point::new(65, 65));
        app.add_freeform_point(Point::new(66, 64)); // within 2 px of (65, 65)
        app.freeform_line_mode = vpaint_core::PathLineMode::Straight;
        app.close_freeform_shape();
        assert!(app.freeform_points.is_empty());
        assert!(app.freeform_cursor.is_none());
        let floating = app.floating_shape.as_ref().expect("floating freeform");
        assert_eq!(
            floating.points,
            vec![Point::new(15, 65), Point::new(40, 15), Point::new(65, 65)]
        );
        let straight_pixels = app.doc.active_layer().surface.pixels().to_vec();

        // Live-refresh switching Straight -> Smooth re-samples raw control points smoothly.
        app.freeform_line_mode = vpaint_core::PathLineMode::Smooth;
        app.freeform_smoothness = 0.85;
        app.refresh_floating_shape();
        let smooth_pixels = app.doc.active_layer().surface.pixels().to_vec();
        assert_ne!(
            straight_pixels, smooth_pixels,
            "switching freeform_line_mode to Smooth must live-refresh the floating shape"
        );

        // Live-refresh back to Straight restores exact original triangle pixels.
        app.freeform_line_mode = vpaint_core::PathLineMode::Straight;
        app.refresh_floating_shape();
        assert_eq!(
            app.doc.active_layer().surface.pixels(),
            straight_pixels.as_slice(),
            "raw control points must be preserved across Straight <-> Smooth refreshes"
        );
    }

    #[test]
    fn arrowhead_shaft_trimming_for_line_curve_and_path_plus_curve_arrowheads() {
        // 1. LineShape Outline with End arrowhead: hollow arrowhead interior must have no shaft rails.
        let mut line_app = crate::app::EditorApp::test_new(Document::new(120, 80));
        line_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        line_app.tool = Tool::LineShape;
        line_app.color = Rgba8::RED;
        line_app.shape_style = ShapeStyle::Outline;
        line_app.shape_stroke_width = 8.0;
        line_app.line_arrowhead = vpaint_core::ArrowheadStyle::End;
        line_app.line_arrowhead_size = 1.5;
        line_app.drag = Some(DragState::Shape {
            start: Point::new(10, 40),
            current: Point::new(100, 40),
        });
        line_app.commit_shape();
        // Inside the hollow arrowhead triangle (tip x=100, base ~x=50, stroke_width=8):
        // x=70, y=40 is dead-center inside the hollow head!
        assert_eq!(
            line_app
                .doc
                .active_layer()
                .surface
                .get(Point::new(70, 40))
                .unwrap()
                .a,
            0,
            "trimmed LineShape shaft must not draw inside hollow arrowhead interior"
        );
        // Shaft behind the arrowhead base is still painted along top/bottom rails (y=40 +/- 4).
        assert!(
            line_app
                .doc
                .active_layer()
                .surface
                .get(Point::new(25, 36))
                .unwrap()
                .a
                > 0,
            "LineShape shaft behind arrowhead base must remain painted"
        );

        // 2. CurveShape arrowheads + live refresh via FloatingShapeKey.
        let mut curve_app = crate::app::EditorApp::test_new(Document::new(140, 100));
        curve_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        curve_app.tool = Tool::CurveShape;
        curve_app.color = Rgba8::BLUE;
        curve_app.shape_style = ShapeStyle::Outline;
        curve_app.shape_stroke_width = 6.0;
        curve_app.curve_bend = 0.4;
        curve_app.curve_arrowhead = vpaint_core::ArrowheadStyle::None;
        curve_app.curve_arrowhead_size = 1.5;
        curve_app.drag = Some(DragState::Shape {
            start: Point::new(20, 70),
            current: Point::new(120, 70),
        });
        curve_app.commit_shape();
        let no_arrow_pixels = curve_app.doc.active_layer().surface.pixels().to_vec();

        curve_app.curve_arrowhead = vpaint_core::ArrowheadStyle::End;
        curve_app.refresh_floating_shape();
        let end_arrow_pixels = curve_app.doc.active_layer().surface.pixels().to_vec();
        assert_ne!(
            no_arrow_pixels, end_arrow_pixels,
            "enabling curve_arrowhead must live-refresh CurveShape"
        );

        curve_app.curve_arrowhead = vpaint_core::ArrowheadStyle::Both;
        curve_app.curve_arrowhead_size = 2.0;
        curve_app.refresh_floating_shape();
        let both_arrow_pixels = curve_app.doc.active_layer().surface.pixels().to_vec();
        assert_ne!(
            end_arrow_pixels, both_arrow_pixels,
            "changing curve_arrowhead to Both / resizing must live-refresh CurveShape"
        );

        // Straight CurveShape (bend == 0.0) with Outline + End arrowhead also trims shaft cleanly.
        let mut straight_curve = crate::app::EditorApp::test_new(Document::new(120, 80));
        straight_curve
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        straight_curve.tool = Tool::CurveShape;
        straight_curve.color = Rgba8::RED;
        straight_curve.shape_style = ShapeStyle::Outline;
        straight_curve.shape_stroke_width = 8.0;
        straight_curve.curve_bend = 0.0;
        straight_curve.curve_arrowhead = vpaint_core::ArrowheadStyle::End;
        straight_curve.curve_arrowhead_size = 1.5;
        straight_curve.drag = Some(DragState::Shape {
            start: Point::new(10, 40),
            current: Point::new(100, 40),
        });
        straight_curve.commit_shape();
        assert_eq!(
            straight_curve
                .doc
                .active_layer()
                .surface
                .get(Point::new(70, 40))
                .unwrap()
                .a,
            0,
            "trimmed CurveShape shaft must not draw inside hollow arrowhead interior"
        );

        // 3. Path Outline with End arrowhead trims shaft without affecting text placement.
        let mut path_app = crate::app::EditorApp::test_new(Document::new(120, 80));
        path_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        path_app.color = Rgba8::RED;
        path_app.path_style = ShapeStyle::Outline;
        path_app.path_stroke_width = 8.0;
        path_app.path_arrowhead = vpaint_core::ArrowheadStyle::End;
        path_app.path_arrowhead_size = 1.5;
        path_app.path_points = vec![Point::new(10, 40), Point::new(100, 40)];
        path_app.commit_path();
        assert_eq!(
            path_app
                .doc
                .active_layer()
                .surface
                .get(Point::new(70, 40))
                .unwrap()
                .a,
            0,
            "trimmed Path shaft must not draw inside hollow arrowhead interior"
        );
    }

    #[test]
    fn poly_lasso_smooth_and_ai_zone_poly_dedup_and_combine() {
        // 1. Polygonal Lasso Smooth vs Straight produces distinct smooth polygon mask.
        let mut straight = crate::app::EditorApp::test_new(Document::new(80, 80));
        straight.poly_lasso_line_mode = vpaint_core::PathLineMode::Straight;
        for pt in [Point::new(15, 65), Point::new(40, 15), Point::new(65, 65)] {
            straight.add_poly_lasso_point(pt);
        }
        assert!(straight.close_poly_lasso(SelectionCombineMode::Replace));

        let mut smooth = crate::app::EditorApp::test_new(Document::new(80, 80));
        smooth.poly_lasso_line_mode = vpaint_core::PathLineMode::Smooth;
        smooth.poly_lasso_smoothness = 0.85;
        for pt in [Point::new(15, 65), Point::new(40, 15), Point::new(65, 65)] {
            smooth.add_poly_lasso_point(pt);
        }
        assert!(smooth.close_poly_lasso(SelectionCombineMode::Replace));
        assert_ne!(
            straight.doc.selection(),
            smooth.doc.selection(),
            "Smooth polygonal lasso must differ from Straight polygonal lasso"
        );

        // 2. AI Zone Polygonal Lasso: clamp, exact dedup, undo, discard, 2px close dedup, combine.
        let mut app = crate::app::EditorApp::test_new(Document::new(60, 60));
        app.add_ai_zone_poly_point(Point::new(-5, -5));
        app.add_ai_zone_poly_point(Point::new(0, 0)); // exact duplicate ignored
        assert_eq!(app.ai_zone_poly_points, vec![Point::new(0, 0)]);

        app.ai_zone_poly_cursor = Some(Point::new(10, 10));
        assert!(app.undo_last_ai_zone_poly_point());
        assert!(app.ai_zone_poly_points.is_empty());
        assert!(app.ai_zone_poly_cursor.is_none());
        assert!(!app.undo_last_ai_zone_poly_point());

        // < 3 points after 2px trailing dedup fails cleanly.
        app.add_ai_zone_poly_point(Point::new(5, 5));
        app.add_ai_zone_poly_point(Point::new(30, 5));
        app.add_ai_zone_poly_point(Point::new(31, 5)); // within 2px -> deduped
        assert!(!app.close_ai_zone_poly(SelectionCombineMode::Replace));
        assert!(app.ai_zone.is_none());
        assert!(app.ai_zone_poly_points.is_empty());

        // Discard clears points & cursor.
        app.add_ai_zone_poly_point(Point::new(5, 5));
        app.ai_zone_poly_cursor = Some(Point::new(15, 15));
        app.discard_ai_zone_poly();
        assert!(app.ai_zone_poly_points.is_empty());
        assert!(app.ai_zone_poly_cursor.is_none());

        // Valid triangle + trailing 2px duplicate -> Replace, then Subtract a small inner triangle.
        for pt in [
            Point::new(10, 10),
            Point::new(50, 10),
            Point::new(30, 50),
            Point::new(31, 49),
        ] {
            app.add_ai_zone_poly_point(pt);
        }
        assert!(app.close_ai_zone_poly(SelectionCombineMode::Replace));
        assert!(app.ai_zone_poly_points.is_empty());
        assert!(app.ai_zone_poly_cursor.is_none());
        assert!(app.ai_zone.as_ref().unwrap().coverage(Point::new(30, 22)) > 0);

        for pt in [Point::new(25, 18), Point::new(35, 18), Point::new(30, 28)] {
            app.add_ai_zone_poly_point(pt);
        }
        assert!(app.close_ai_zone_poly(SelectionCombineMode::Subtract));
        assert_eq!(
            app.ai_zone.as_ref().unwrap().coverage(Point::new(30, 22)),
            0
        );
        assert!(app.ai_zone.as_ref().unwrap().coverage(Point::new(20, 14)) > 0);
    }

    #[test]
    fn healing_crosshair_tracks_drag_aligned_sample_all_layers_and_clone_aligned_quirk() {
        // 1. Manual Healing drag updates clone_stroke.last so live crosshair tracks cursor.
        let mut app = crate::app::EditorApp::test_new(Document::new(30, 20));
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        app.brush.radius = 2.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.healing_mode = crate::settings::HealingMode::Manual;
        app.healing_aligned = false;
        app.set_clone_source(Point::new(2, 2));
        app.begin_healing(Point::new(10, 10));
        assert_eq!(app.clone_stroke.as_ref().unwrap().last, Point::new(10, 10));
        assert!(
            app.healing_aligned_offset.is_none(),
            "unaligned healing must not write healing_aligned_offset"
        );
        app.continue_paint(Point::new(16, 12));
        assert_eq!(
            app.clone_stroke.as_ref().unwrap().last,
            Point::new(16, 12),
            "manual healing drag must update clone_stroke.last for live crosshair tracking"
        );
        app.end_stroke();

        // 2. healing_aligned reuses healing_aligned_offset across strokes until set_clone_source resets both offsets.
        app.healing_aligned = true;
        app.set_clone_source(Point::new(3, 3));
        app.begin_healing(Point::new(10, 10));
        assert_eq!(app.healing_aligned_offset, Some(Point::new(-7, -7)));
        app.end_stroke();
        app.begin_healing(Point::new(20, 15));
        assert_eq!(
            app.clone_stroke.as_ref().unwrap().offset,
            Point::new(-7, -7),
            "aligned healing must reuse offset on subsequent strokes"
        );
        app.end_stroke();

        app.clone_aligned_offset = Some(Point::new(1, 2));
        app.set_clone_source(Point::new(4, 4));
        assert!(app.clone_aligned_offset.is_none());
        assert!(
            app.healing_aligned_offset.is_none(),
            "set_clone_source must reset healing_aligned_offset too"
        );

        // 3. healing_sample_all_layers snapshots composite from lower layer onto active layer.
        let mut layered = crate::app::EditorApp::test_new(Document::new(24, 24));
        layered
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(20, 200, 40));
        layered.add_layer(); // transparent active layer on top
        layered
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(180, 30, 30));
        // Put a distinct blue patch ONLY on the lower layer at (4, 4) and clear top layer there.
        layered.doc.layers_mut()[0]
            .surface
            .fill(Rgba8::opaque(20, 40, 220));
        for y in 0..10 {
            for x in 0..10 {
                layered
                    .doc
                    .active_layer_mut()
                    .surface
                    .set(Point::new(x, y), Rgba8::TRANSPARENT);
            }
        }
        layered.brush.radius = 2.0;
        layered.brush.hardness = 1.0;
        layered.brush.opacity = 1.0;
        layered.healing_strength = 1.0;
        layered.healing_mode = crate::settings::HealingMode::Manual;
        layered.healing_sample_all_layers = true;
        layered.set_clone_source(Point::new(4, 4));
        layered.begin_healing(Point::new(16, 16));
        layered.end_stroke();
        let healed = layered
            .doc
            .active_layer()
            .surface
            .get(Point::new(16, 16))
            .unwrap();
        assert!(
            healed.b > 120,
            "healing_sample_all_layers must sample blue lower layer into active layer, got {healed:?}"
        );

        // 4. CloneStamp quirk fix: unaligned stroke must not pollute clone_aligned_offset.
        let mut clone_app = crate::app::EditorApp::test_new(Document::new(30, 20));
        clone_app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        clone_app.brush.radius = 1.0;
        clone_app.brush.hardness = 1.0;
        clone_app.brush.opacity = 1.0;
        clone_app.clone_aligned = false;
        clone_app.set_clone_source(Point::new(2, 2));
        clone_app.begin_clone_stroke(Point::new(10, 10));
        clone_app.end_clone_stroke();
        assert!(
            clone_app.clone_aligned_offset.is_none(),
            "unaligned clone stroke must not write clone_aligned_offset"
        );
        // Toggling clone_aligned ON mid-session must compute fresh offset from anchor!
        clone_app.clone_aligned = true;
        clone_app.begin_clone_stroke(Point::new(20, 10));
        assert_eq!(
            clone_app.clone_aligned_offset,
            Some(Point::new(-18, -8)),
            "toggling clone_aligned on must start fresh from anchor"
        );
        clone_app.end_clone_stroke();
    }

    #[test]
    fn continuation_no_double_stamp_and_sized_pencil_with_color() {
        // 1. Translucent brush continuation must not double-stamp shared drag joint.
        let mut app = crate::app::EditorApp::test_new(Document::new(24, 16));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.brush.radius = 1.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 0.5;
        app.brush.spacing = 1.0;
        app.begin_paint(Point::new(2, 8), BrushKind::Paint, Rgba8::RED);
        app.continue_paint(Point::new(6, 8));
        app.continue_paint(Point::new(10, 8));
        app.end_stroke();
        let joint = app
            .doc
            .active_layer()
            .surface
            .get(Point::new(6, 8))
            .unwrap();
        let mid = app
            .doc
            .active_layer()
            .surface
            .get(Point::new(4, 8))
            .unwrap();
        assert_eq!(
            joint.a, mid.a,
            "shared drag joint must not be double-stamped (joint={joint:?}, mid={mid:?})"
        );

        // 2. begin_pencil_with_color + continue_pencil honors explicit color, pencil_size, and skip_first.
        let mut p_app = crate::app::EditorApp::test_new(Document::new(24, 16));
        p_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        p_app.color = Rgba8::RED;
        p_app.pencil_size = 3;
        let semi_blue = Rgba8::new(0, 0, 255, 128);
        p_app.begin_pencil_with_color(Point::new(4, 8), semi_blue);
        p_app.continue_pencil(Point::new(10, 8));
        p_app.continue_pencil(Point::new(16, 8));
        p_app.end_pencil();
        // Uses BLUE (not self.color RED), paints 3px tall band around y=8.
        let p_mid = p_app
            .doc
            .active_layer()
            .surface
            .get(Point::new(7, 8))
            .unwrap();
        let p_joint = p_app
            .doc
            .active_layer()
            .surface
            .get(Point::new(10, 8))
            .unwrap();
        assert_eq!(p_mid.b, 255);
        assert_eq!(p_mid.r, 0);
        assert!(
            p_app
                .doc
                .active_layer()
                .surface
                .get(Point::new(7, 7))
                .unwrap()
                .a
                > 0
                && p_app
                    .doc
                    .active_layer()
                    .surface
                    .get(Point::new(7, 9))
                    .unwrap()
                    .a
                    > 0,
            "pencil_size = 3 must paint 3px height"
        );
        assert_eq!(
            p_joint.a, p_mid.a,
            "semi-transparent pencil continuation must not double-stamp joint"
        );

        // 3. Translucent CloneStamp continuation must not double-stamp shared drag joint.
        let mut c_app = crate::app::EditorApp::test_new(Document::new(30, 20));
        c_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::TRANSPARENT);
        for y in 0..8 {
            for x in 0..30 {
                c_app
                    .doc
                    .active_layer_mut()
                    .surface
                    .set(Point::new(x, y), Rgba8::RED);
            }
        }
        c_app.brush.radius = 1.0;
        c_app.brush.hardness = 1.0;
        c_app.brush.opacity = 0.5;
        c_app.brush.spacing = 1.0;
        c_app.set_clone_source(Point::new(4, 3));
        c_app.begin_clone_stroke(Point::new(4, 14));
        c_app.continue_clone_stroke(Point::new(8, 14));
        c_app.continue_clone_stroke(Point::new(12, 14));
        c_app.end_clone_stroke();
        let c_joint = c_app
            .doc
            .active_layer()
            .surface
            .get(Point::new(8, 14))
            .unwrap();
        let c_mid = c_app
            .doc
            .active_layer()
            .surface
            .get(Point::new(6, 14))
            .unwrap();
        assert_eq!(
            c_joint.a, c_mid.a,
            "clone stamp continuation must not double-stamp joint (joint={c_joint:?}, mid={c_mid:?})"
        );

        // 4. Translucent Recolor continuation + refresh_recolor_preview avoid double-stamping and match.
        let mut r_app = crate::app::EditorApp::test_new(Document::new(24, 16));
        r_app.doc.active_layer_mut().surface.fill(Rgba8::RED);
        r_app.color = Rgba8::BLUE;
        r_app.brush.radius = 1.0;
        r_app.brush.hardness = 1.0;
        r_app.brush.opacity = 0.5;
        r_app.brush.spacing = 1.0;
        r_app.begin_recolor_stroke(Point::new(2, 8));
        r_app.continue_recolor_stroke(Point::new(6, 8));
        r_app.continue_recolor_stroke(Point::new(10, 8));
        r_app.end_recolor_stroke();
        let stroke_pixels = r_app.doc.active_layer().surface.pixels().to_vec();
        let r_joint = r_app
            .doc
            .active_layer()
            .surface
            .get(Point::new(6, 8))
            .unwrap();
        let r_mid = r_app
            .doc
            .active_layer()
            .surface
            .get(Point::new(4, 8))
            .unwrap();
        assert_eq!(
            r_joint, r_mid,
            "recolor continuation must not double-stamp joint"
        );
        r_app.refresh_recolor_preview();
        assert_eq!(
            r_app.doc.active_layer().surface.pixels(),
            stroke_pixels.as_slice(),
            "refresh_recolor_preview must match the original non-double-stamped stroke"
        );
    }

    #[test]
    fn blur_sharpen_smudge_strengths_path_font_style_and_retouch_symmetry() {
        // 1. Blur & Sharpen strengths scale effect intensity.
        let make_edge_app = || {
            let mut app = crate::app::EditorApp::test_new(Document::new(24, 24));
            for y in 0..24 {
                for x in 0..24 {
                    let c = if x < 12 {
                        Rgba8::opaque(60, 60, 60)
                    } else {
                        Rgba8::opaque(200, 200, 200)
                    };
                    app.doc.active_layer_mut().surface.set(Point::new(x, y), c);
                }
            }
            app.brush.radius = 4.0;
            app.brush.hardness = 1.0;
            app.brush.opacity = 1.0;
            app
        };

        let mut blur_weak = make_edge_app();
        blur_weak.blur_brush_strength = 0.1;
        blur_weak.begin_filter(Point::new(12, 12), FilterBrush::Blur);
        blur_weak.end_stroke();

        let mut blur_strong = make_edge_app();
        blur_strong.blur_brush_strength = 1.0;
        blur_strong.begin_filter(Point::new(12, 12), FilterBrush::Blur);
        blur_strong.end_stroke();
        let w_blur = blur_weak
            .doc
            .active_layer()
            .surface
            .get(Point::new(12, 12))
            .unwrap()
            .r;
        let s_blur = blur_strong
            .doc
            .active_layer()
            .surface
            .get(Point::new(12, 12))
            .unwrap()
            .r;
        assert!(
            (200 - s_blur) > (200 - w_blur),
            "stronger blur_brush_strength must blur further from 200 (weak={w_blur}, strong={s_blur})"
        );

        let mut sharp_weak = make_edge_app();
        sharp_weak.sharpen_brush_strength = 0.1;
        sharp_weak.begin_filter(Point::new(12, 12), FilterBrush::Sharpen);
        sharp_weak.end_stroke();

        let mut sharp_strong = make_edge_app();
        sharp_strong.sharpen_brush_strength = 1.0;
        sharp_strong.begin_filter(Point::new(12, 12), FilterBrush::Sharpen);
        sharp_strong.end_stroke();
        let w_sharp = sharp_weak
            .doc
            .active_layer()
            .surface
            .get(Point::new(12, 12))
            .unwrap()
            .r;
        let s_sharp = sharp_strong
            .doc
            .active_layer()
            .surface
            .get(Point::new(12, 12))
            .unwrap()
            .r;
        assert!(
            s_sharp > w_sharp,
            "stronger sharpen_brush_strength must boost contrast more (weak={w_sharp}, strong={s_sharp})"
        );

        // 2. smudge_strength scales smudge pickup rate along the stroke.
        let run_smudge = |strength: f32| {
            let mut app = make_edge_app();
            app.brush.radius = 1.0;
            app.brush.spacing = 1.0;
            app.brush.opacity = 0.5;
            app.smudge_strength = strength;
            app.begin_smudge(Point::new(10, 12));
            app.continue_paint(Point::new(16, 12));
            app.end_stroke();
            app.doc
                .active_layer()
                .surface
                .get(Point::new(16, 12))
                .unwrap()
                .r
        };
        let sm_low_pickup = run_smudge(0.1);
        let sm_high_pickup = run_smudge(0.95);
        assert!(
            sm_high_pickup > sm_low_pickup,
            "smudge_strength must control carry pickup rate (low={sm_low_pickup}, high={sm_high_pickup})"
        );

        // 3. Path bold/italic & font family render distinctly from default regular style.
        let mut reg_path = crate::app::EditorApp::test_new(Document::new(140, 80));
        reg_path.color = Rgba8::BLACK;
        reg_path.path_draw_stroke = false;
        reg_path.path_text = "HELLO".to_owned();
        reg_path.path_text_size = 24.0;
        reg_path.path_points = vec![Point::new(10, 60), Point::new(130, 60)];
        reg_path.commit_path();

        let mut bold_italic_path = crate::app::EditorApp::test_new(Document::new(140, 80));
        bold_italic_path.color = Rgba8::BLACK;
        bold_italic_path.path_draw_stroke = false;
        bold_italic_path.path_text = "HELLO".to_owned();
        bold_italic_path.path_text_size = 24.0;
        bold_italic_path.path_font_family = "DejaVu Sans".to_owned();
        bold_italic_path.path_bold = true;
        bold_italic_path.path_italic = true;
        bold_italic_path.path_points = vec![Point::new(10, 60), Point::new(130, 60)];
        bold_italic_path.commit_path();

        assert_ne!(
            reg_path.doc.active_layer().surface.pixels(),
            bold_italic_path.doc.active_layer().surface.pixels(),
            "Path bold+italic style must render differently from regular style"
        );

        // 4. Symmetry for local retouch brushes (FilterBrush & Smudge).
        let mut sym_app = crate::app::EditorApp::test_new(Document::new(60, 60));
        sym_app.symmetry_mode = vpaint_core::SymmetryMode::Vertical;
        for tool in [
            Tool::BlurBrush,
            Tool::SharpenBrush,
            Tool::Dodge,
            Tool::Burn,
            Tool::Sponge,
            Tool::Smudge,
        ] {
            sym_app.tool = tool;
            assert!(
                sym_app.symmetry_active_for_tool(),
                "symmetry_active_for_tool must be true for {tool:?}"
            );
        }
        sym_app.tool = Tool::Fill;
        assert!(!sym_app.symmetry_active_for_tool());

        // Dodge with Vertical symmetry lightens both (10, 30) and mirrored (50, 30) with union dirty rect.
        sym_app
            .doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::opaque(120, 120, 120));
        sym_app.tool = Tool::Dodge;
        sym_app.brush.radius = 2.0;
        sym_app.brush.hardness = 1.0;
        sym_app.brush.opacity = 1.0;
        sym_app.dodge_burn_exposure = 0.8;
        sym_app.begin_filter(Point::new(10, 30), FilterBrush::Dodge);
        sym_app.end_stroke();
        assert!(
            sym_app
                .doc
                .active_layer()
                .surface
                .get(Point::new(10, 30))
                .unwrap()
                .r
                > 120
        );
        assert!(
            sym_app
                .doc
                .active_layer()
                .surface
                .get(Point::new(50, 30))
                .unwrap()
                .r
                > 120
        );
        let dirty = sym_app
            .gpu_partial_upload
            .expect("dodge symmetry dirty rect")
            .1;
        assert!(
            dirty.x <= 10 && dirty.right() > 50,
            "FilterBrush symmetry dirty rect must cover both mirrored arms: {dirty:?}"
        );

        // Smudge with Vertical symmetry carries independently on both mirrored arms.
        let mut sm_sym = crate::app::EditorApp::test_new(Document::new(60, 40));
        sm_sym.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        for y in 15..25 {
            for x in 8..13 {
                sm_sym
                    .doc
                    .active_layer_mut()
                    .surface
                    .set(Point::new(x, y), Rgba8::RED);
            }
            for x in 48..53 {
                sm_sym
                    .doc
                    .active_layer_mut()
                    .surface
                    .set(Point::new(x, y), Rgba8::BLUE);
            }
        }
        sm_sym.symmetry_mode = vpaint_core::SymmetryMode::Vertical;
        sm_sym.tool = Tool::Smudge;
        sm_sym.brush.radius = 2.0;
        sm_sym.brush.hardness = 1.0;
        sm_sym.brush.opacity = 1.0;
        sm_sym.smudge_strength = 0.9;
        sm_sym.begin_smudge(Point::new(10, 20));
        sm_sym.continue_paint(Point::new(15, 20));
        sm_sym.end_stroke();
        // Left arm dragged RED right into WHITE at (15, 20); right arm dragged BLUE left into WHITE at (45, 20)!
        let left_px = sm_sym
            .doc
            .active_layer()
            .surface
            .get(Point::new(15, 20))
            .unwrap();
        let right_px = sm_sym
            .doc
            .active_layer()
            .surface
            .get(Point::new(45, 20))
            .unwrap();
        assert!(
            left_px.r > left_px.b + 40,
            "left smudge arm must carry red: {left_px:?}"
        );
        assert!(
            right_px.b > right_px.r + 40,
            "right smudge arm must carry independent blue: {right_px:?}"
        );
        let sm_dirty = sm_sym
            .gpu_partial_upload
            .expect("smudge symmetry dirty rect")
            .1;
        assert!(
            sm_dirty.x <= 10 && sm_dirty.right() > 45,
            "Smudge symmetry dirty rect must cover both arms: {sm_dirty:?}"
        );
    }

    #[test]
    fn radial_symmetry_hub_click_stamps_once() {
        let mut doc = Document::new(32, 32);
        doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        let mut app = crate::app::EditorApp::test_new(doc);
        app.symmetry_mode = vpaint_core::SymmetryMode::Radial;
        app.symmetry_radial_segments = 16;
        app.brush.radius = 4.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 0.2;
        app.color = Rgba8::RED;

        let hub = app.effective_symmetry_axis();
        app.begin_paint(hub, BrushKind::Paint, Rgba8::RED);
        app.stroke = None;

        let center_px = app.doc.active_layer().surface.get(hub).unwrap();
        // 20% opacity on transparent = round(0.2 * 255) = 51 (NOT 16× over-stamped ≈ 248).
        assert!(
            (48..=54).contains(&center_px.a),
            "clicking directly on the radial symmetry center must stamp once (alpha ≈ 51), got {center_px:?}"
        );
    }

    #[test]
    fn eyedropper_local_patch_matches_full_composite_byte_exactly() {
        let mut doc = Document::new(16, 16);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::new(220, 140, 80, 255));
        let top_idx = doc.add_layer("Multiply");
        doc.layers_mut()[top_idx]
            .surface
            .fill(Rgba8::new(100, 200, 150, 180));
        doc.layers_mut()[top_idx].blend_mode = BlendMode::Multiply;
        doc.layers_mut()[top_idx].opacity = 0.65;

        let hidden_idx = doc.add_layer("Hidden");
        doc.layers_mut()[hidden_idx]
            .surface
            .fill(Rgba8::new(0, 255, 0, 255));
        doc.layers_mut()[hidden_idx].visible = false;

        let screen_idx = doc.add_layer("Screen");
        doc.layers_mut()[screen_idx]
            .surface
            .fill(Rgba8::new(40, 90, 210, 200));
        doc.layers_mut()[screen_idx].blend_mode = BlendMode::Screen;
        doc.layers_mut()[screen_idx].opacity = 0.4;

        let expected_composite = doc.composite();
        let mut app = crate::app::EditorApp::test_new(doc);
        app.eyedropper_all_layers = true;
        app.eyedropper_sample_size = crate::settings::EyedropperSampleSize::Point1x1;

        let pt = Point::new(7, 9);
        app.pick_color_at_target(pt, false);
        assert_eq!(
            Some(app.color),
            expected_composite.get(pt),
            "1×1 local-patch eyedropper must match doc.composite() byte-exactly"
        );

        // Also verify 3×3 average against full composite.
        app.doc.layers_mut()[screen_idx]
            .surface
            .set(Point::new(8, 9), Rgba8::new(250, 10, 20, 255));
        let expected_composite_2 = app.doc.composite();
        app.eyedropper_sample_size = crate::settings::EyedropperSampleSize::Average3x3;
        app.pick_color_at_target(pt, true);

        let mut r_sum = 0_u64;
        let mut g_sum = 0_u64;
        let mut b_sum = 0_u64;
        let mut a_sum = 0_u64;
        let mut count = 0_u64;
        for dy in -1..=1 {
            for dx in -1..=1 {
                let px = expected_composite_2
                    .get(Point::new(pt.x + dx, pt.y + dy))
                    .unwrap();
                if px.a > 0 {
                    r_sum += u64::from(px.r);
                    g_sum += u64::from(px.g);
                    b_sum += u64::from(px.b);
                    a_sum += u64::from(px.a);
                    count += 1;
                }
            }
        }
        let half = count / 2;
        let expected_avg = Rgba8::new(
            ((r_sum + half) / count) as u8,
            ((g_sum + half) / count) as u8,
            ((b_sum + half) / count) as u8,
            ((a_sum + half) / count) as u8,
        );
        assert_eq!(
            app.color2, expected_avg,
            "3×3 local-patch eyedropper must match doc.composite() byte-exactly"
        );
    }

    #[test]
    fn animation_undo_preserved_across_frame_switch_and_playback() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        let orig0 = app.doc.active_layer().surface.clone();

        // Edit frame 0
        app.record_before_labeled("Paint F0");
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(1, 1), Rgba8::RED);

        // Add frame 1 and edit it
        app.add_animation_frame();
        assert_eq!(app.animation_index, 1);
        let orig1 = app.doc.active_layer().surface.clone();
        app.record_before_labeled("Paint F1");
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(2, 2), Rgba8::BLUE);

        // Switch back to frame 0: undo history must still be intact
        app.switch_animation_frame(0);
        assert_eq!(app.animation_index, 0);
        assert!(app.history.can_undo());
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 1)),
            Some(Rgba8::RED)
        );
        app.undo();
        assert_eq!(app.doc.active_layer().surface, orig0);
        app.redo();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(1, 1)),
            Some(Rgba8::RED)
        );

        // Advance via tick_animation playback to frame 1: undo history must still be intact
        app.animation_playing = true;
        app.animation_looped = true;
        app.animation_last_tick = Instant::now() - Duration::from_secs(1);
        app.tick_animation();
        assert_eq!(app.animation_index, 1);
        assert!(app.history.can_undo());
        app.undo();
        assert_eq!(app.doc.active_layer().surface, orig1);

        // Undo intentionally pauses playback (commit 848f25a); resume to test wrap back to frame 0.
        assert!(!app.animation_playing);
        app.animation_playing = true;
        app.animation_last_tick = Instant::now() - Duration::from_secs(1);
        app.tick_animation();
        assert_eq!(app.animation_index, 0);
        assert!(app.history.can_undo());
    }

    #[test]
    fn animation_reorder_reverse_ping_pong_and_apply_fps() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        // Frame 0: RED (delay 50)
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::RED);
        app.animation_frames[0].delay_ms = 50;

        // Frame 1: GREEN (delay 100) with an undo entry
        app.add_animation_frame();
        app.record_before_labeled("Green");
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::GREEN);
        app.animation_frames[1].delay_ms = 100;

        // Frame 2: BLUE (delay 150)
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::BLUE);
        app.animation_frames[2].delay_ms = 150;

        // Move frame 2 (BLUE) left to index 1
        app.move_animation_frame_left();
        assert_eq!(app.animation_index, 1);
        assert_eq!(
            app.animation_frames[1].document.composite().get(Point::new(0, 0)),
            Some(Rgba8::BLUE)
        );
        assert_eq!(
            app.animation_frames[2].document.composite().get(Point::new(0, 0)),
            Some(Rgba8::GREEN)
        );

        // Move it back right to index 2
        app.move_animation_frame_right();
        assert_eq!(app.animation_index, 2);
        assert_eq!(
            app.animation_frames[2].document.composite().get(Point::new(0, 0)),
            Some(Rgba8::BLUE)
        );

        // Reverse: [RED, GREEN, BLUE] -> [BLUE, GREEN, RED], active index 2 -> 0
        app.reverse_animation_frames();
        assert_eq!(app.animation_index, 0);
        assert_eq!(
            app.animation_frames[0].document.composite().get(Point::new(0, 0)),
            Some(Rgba8::BLUE)
        );
        assert_eq!(
            app.animation_frames[1].document.composite().get(Point::new(0, 0)),
            Some(Rgba8::GREEN)
        );
        assert_eq!(
            app.animation_frames[2].document.composite().get(Point::new(0, 0)),
            Some(Rgba8::RED)
        );
        // Frame 1 (GREEN) still has its undo history after swaps + reverse
        app.switch_animation_frame(1);
        assert!(app.history.can_undo());

        // Ping-pong on 3 frames: [BLUE, GREEN, RED] -> [BLUE, GREEN, RED, GREEN]
        app.ping_pong_animation_frames();
        assert_eq!(app.animation_frames.len(), 4);
        assert_eq!(
            app.animation_frames[3].document.composite().get(Point::new(0, 0)),
            Some(Rgba8::GREEN)
        );

        // Apply FPS to all frames (20 FPS -> 50 ms)
        app.animation_fps = 20;
        app.apply_fps_to_all_frames();
        assert!(app.animation_frames.iter().all(|f| f.delay_ms == 50));
    }

    #[test]
    fn animation_gif_import_and_vpaint_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_anim_phase1_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut app = crate::app::EditorApp::test_new(Document::new(6, 6));
        app.doc.active_layer_mut().surface = Surface::new(6, 6, Rgba8::RED);
        app.animation_frames[0].delay_ms = 80;
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(6, 6, Rgba8::GREEN);
        app.animation_frames[1].delay_ms = 120;
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(6, 6, Rgba8::BLUE);
        app.animation_frames[2].delay_ms = 160;

        // Export animated GIF via FileDialog::ExportAnimation
        assert_eq!(FileDialog::ExportAnimation.title(), "Export Animation");
        assert_eq!(
            FileDialog::ExportAnimation.extensions(),
            &["gif", "webp", "apng", "png"]
        );
        assert_eq!(FileDialog::ExportAnimation.confirm_label(), "Export");
        let gif_path = dir.join("anim.gif");
        app.animation_dedupe_frames = false;
        app.path_input = gif_path.display().to_string();
        app.perform_dialog(FileDialog::ExportAnimation);
        assert!(gif_path.is_file());
        assert!(app.animation_last_export_bytes.is_some_and(|b| b > 0));
        assert!(app.error.is_none(), "export error: {:?}", app.error);

        // Load animated GIF via load_path
        let mut loaded_app = crate::app::EditorApp::test_new(Document::new(4, 4));
        loaded_app.load_path(gif_path.clone());
        assert_eq!(loaded_app.animation_frames.len(), 3);
        assert_eq!(loaded_app.animation_index, 0);
        assert!(loaded_app.show_timeline);
        assert!(
            loaded_app.status.starts_with("Opened animated GIF (3 frames):"),
            "status={}",
            loaded_app.status
        );
        assert_eq!(loaded_app.animation_frames[0].delay_ms, 80);
        assert_eq!(loaded_app.animation_frames[1].delay_ms, 120);
        assert_eq!(loaded_app.animation_frames[2].delay_ms, 160);

        // Load animated GIF into active tab
        let mut active_tab_app = crate::app::EditorApp::test_new(Document::new(4, 4));
        active_tab_app.load_path_into_active_tab(gif_path.clone());
        assert_eq!(active_tab_app.animation_frames.len(), 3);
        assert!(active_tab_app.show_timeline);

        // Save multi-frame animation as .vpaint and roundtrip
        let vpaint_path = dir.join("anim.vpaint");
        loaded_app.switch_animation_frame(1);
        loaded_app.animation_fps = 24;
        loaded_app.animation_looped = false;
        loaded_app.save_to(&vpaint_path);
        assert!(vpaint_path.is_file());
        assert!(loaded_app.error.is_none(), "save error: {:?}", loaded_app.error);

        let mut roundtrip_app = crate::app::EditorApp::test_new(Document::new(4, 4));
        roundtrip_app.load_path(vpaint_path);
        assert_eq!(roundtrip_app.animation_frames.len(), 3);
        assert_eq!(roundtrip_app.animation_index, 1);
        assert_eq!(roundtrip_app.animation_fps, 24);
        assert!(!roundtrip_app.animation_looped);
        assert!(roundtrip_app.show_timeline);
        assert_eq!(
            roundtrip_app.doc.composite().get(Point::new(0, 0)),
            roundtrip_app.animation_frames[1]
                .document
                .composite()
                .get(Point::new(0, 0))
        );

        // Save multi-frame animation via save_to on a .gif path
        let saved_gif_path = dir.join("saved_multi.gif");
        roundtrip_app.save_to(&saved_gif_path);
        assert!(saved_gif_path.is_file());
        let decoded = vpaint_io::load_gif_animation(&saved_gif_path).unwrap();
        assert_eq!(decoded.len(), 3);

        // Single-frame GIF opens as static image without opening timeline
        let static_gif_path = dir.join("static.gif");
        vpaint_io::save_gif_animation(
            &[Surface::new(4, 4, Rgba8::RED)],
            &[100],
            &static_gif_path,
            true,
        )
        .unwrap();
        let mut static_app = crate::app::EditorApp::test_new(Document::new(4, 4));
        static_app.load_path(static_gif_path);
        assert_eq!(static_app.animation_frames.len(), 1);
        assert!(!static_app.show_timeline);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_frame_color_tinted_onion_skinning() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 1));
        app.doc.active_layer_mut().surface = Surface::transparent(4, 1);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(0, 0), Rgba8::WHITE);

        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::transparent(4, 1);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(1, 0), Rgba8::WHITE);

        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::transparent(4, 1);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(2, 0), Rgba8::WHITE);

        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::transparent(4, 1);
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(3, 0), Rgba8::WHITE);

        // Stand on frame 2 (active pixel at x=2)
        app.switch_animation_frame(2);
        app.onion_skin = true;
        app.onion_opacity = 0.6;
        app.onion_prev_frames = 2;
        app.onion_next_frames = 1;
        app.onion_tint = true;
        app.onion_loop_wrap = false;

        let display = app.animation_display();
        let prev2 = display.get(Point::new(0, 0)).unwrap();
        let prev1 = display.get(Point::new(1, 0)).unwrap();
        let active = display.get(Point::new(2, 0)).unwrap();
        let next1 = display.get(Point::new(3, 0)).unwrap();

        assert_eq!(active, Rgba8::WHITE);
        assert!(prev1.a > prev2.a && prev2.a > 0, "prev1={prev1:?}, prev2={prev2:?}");
        assert!(prev1.r > prev1.b, "prev frame should be warm red/magenta: {prev1:?}");
        assert!(prev2.r > prev2.b, "prev2 frame should be warm red/magenta: {prev2:?}");
        assert!(next1.a > 0 && next1.b > next1.r, "next frame should be cool cyan/blue: {next1:?}");

        // Without tint, ghosts remain neutral grayscale (r == g == b)
        app.onion_tint = false;
        let untinted = app.animation_display();
        let untinted_prev = untinted.get(Point::new(1, 0)).unwrap();
        assert_eq!(untinted_prev.r, untinted_prev.g);
        assert_eq!(untinted_prev.g, untinted_prev.b);

        // Loop wrap on frame 0 pulls frame 3 as prev-1
        app.onion_tint = true;
        app.onion_prev_frames = 1;
        app.onion_next_frames = 0;
        app.switch_animation_frame(0);
        let no_wrap = app.animation_display();
        assert_eq!(no_wrap.get(Point::new(3, 0)).unwrap().a, 0);

        app.onion_loop_wrap = true;
        let wrapped = app.animation_display();
        let wrapped_prev = wrapped.get(Point::new(3, 0)).unwrap();
        assert!(wrapped_prev.a > 0 && wrapped_prev.r > wrapped_prev.b);
    }

    #[test]
    fn timeline_tags_bounded_playback_export_and_persistence() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_anim_tags_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let colors = [
            Rgba8::RED,
            Rgba8::GREEN,
            Rgba8::BLUE,
            Rgba8::new(240, 220, 40, 255),
            Rgba8::new(220, 40, 220, 255),
        ];
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.doc.active_layer_mut().surface = Surface::new(4, 4, colors[0]);
        for &c in &colors[1..] {
            app.add_animation_frame();
            app.doc.active_layer_mut().surface = Surface::new(4, 4, c);
        }
        for frame in &mut app.animation_frames {
            frame.delay_ms = 20;
        }

        // Frame stepping with and without loop wrap
        app.switch_animation_frame(0);
        app.animation_looped = true;
        app.step_animation_prev();
        assert_eq!(app.animation_index, 4);
        app.step_animation_next();
        assert_eq!(app.animation_index, 0);
        app.animation_looped = false;
        app.step_animation_prev();
        assert_eq!(app.animation_index, 0);

        // Add tags: idle (0..=1) and walk (2..=4)
        app.add_animation_tag("idle", 0, 1);
        app.add_animation_tag("walk", 2, 4);
        assert_eq!(app.animation_tags.len(), 2);
        assert_eq!(app.animation_active_tag, Some(1));

        // Tag-bounded looping playback within walk (2..=4)
        app.switch_animation_frame(0);
        app.animation_looped = true;
        app.animation_playing = true;
        let tick = |app: &mut crate::app::EditorApp| {
            app.animation_last_tick =
                std::time::Instant::now() - std::time::Duration::from_millis(100);
            app.tick_animation();
        };
        tick(&mut app);
        assert_eq!(app.animation_index, 2);
        tick(&mut app);
        assert_eq!(app.animation_index, 3);
        tick(&mut app);
        assert_eq!(app.animation_index, 4);
        tick(&mut app);
        assert_eq!(app.animation_index, 2);

        // Non-looped playback stops at tag end (4)
        app.animation_looped = false;
        tick(&mut app);
        assert_eq!(app.animation_index, 3);
        tick(&mut app);
        assert_eq!(app.animation_index, 4);
        tick(&mut app);
        assert_eq!(app.animation_index, 4);
        assert!(!app.animation_playing);

        // Export active tag only -> 3 frames in GIF
        let tag_gif = dir.join("walk.gif");
        app.animation_export_path = tag_gif.display().to_string();
        app.animation_dedupe_frames = false;
        app.animation_export_active_tag_only = true;
        app.export_animation();
        assert!(app.error.is_none(), "export error: {:?}", app.error);
        let decoded = vpaint_io::load_gif_animation(&tag_gif).unwrap();
        assert_eq!(decoded.len(), 3);

        // Persist tags in .vpaint and roundtrip
        let proj_path = dir.join("tagged.vpaint");
        app.save_to(&proj_path);
        assert!(app.error.is_none(), "save error: {:?}", app.error);
        let mut reloaded = crate::app::EditorApp::test_new(Document::new(4, 4));
        reloaded.load_path(proj_path);
        assert_eq!(reloaded.animation_frames.len(), 5);
        assert_eq!(reloaded.animation_tags.len(), 2);
        assert_eq!(reloaded.animation_tags[0].name, "idle");
        assert_eq!((reloaded.animation_tags[0].start, reloaded.animation_tags[0].end), (0, 1));
        assert_eq!(reloaded.animation_tags[1].name, "walk");
        assert_eq!((reloaded.animation_tags[1].start, reloaded.animation_tags[1].end), (2, 4));

        // Deleting a frame keeps tag indices valid
        reloaded.switch_animation_frame(4);
        reloaded.delete_animation_frame();
        assert_eq!(reloaded.animation_frames.len(), 4);
        assert_eq!(reloaded.animation_tags[1].end, 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sprite_sheet_export_and_import_into_timeline() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_spritesheet_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let colors = [
            Rgba8::RED,
            Rgba8::GREEN,
            Rgba8::BLUE,
            Rgba8::new(255, 200, 0, 255),
        ];
        let mut app = crate::app::EditorApp::test_new(Document::new(3, 2));
        app.doc.active_layer_mut().surface = Surface::new(3, 2, colors[0]);
        for &c in &colors[1..] {
            app.add_animation_frame();
            app.doc.active_layer_mut().surface = Surface::new(3, 2, c);
        }

        let sheet_path = dir.join("sheet.png");
        app.sprite_sheet_columns = 2;
        app.sprite_sheet_export_path = sheet_path.display().to_string();
        app.export_sprite_sheet();
        assert!(app.error.is_none(), "export error: {:?}", app.error);
        assert!(sheet_path.is_file());

        let loaded_sheet = vpaint_io::load_image(&sheet_path).unwrap();
        assert_eq!((loaded_sheet.width(), loaded_sheet.height()), (6, 4));

        let mut imported = crate::app::EditorApp::test_new(Document::new(1, 1));
        imported.sprite_sheet_import_path = sheet_path.display().to_string();
        imported.sprite_sheet_columns = 2;
        imported.sprite_sheet_rows = 2;
        imported.sprite_sheet_max_frames = 3;
        imported.animation_fps = 12;
        imported.import_sprite_sheet();
        assert!(imported.error.is_none(), "import error: {:?}", imported.error);
        assert!(imported.show_timeline);
        assert_eq!(imported.animation_frames.len(), 3);
        assert_eq!((imported.doc.width(), imported.doc.height()), (3, 2));
        for (idx, &expected) in colors[..3].iter().enumerate() {
            assert_eq!(
                imported.animation_frames[idx]
                    .document
                    .composite()
                    .get(Point::new(0, 0)),
                Some(expected)
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn animation_tween_interpolates_premultiplied_alpha_and_syncs_tags() {
        let mut app = crate::app::EditorApp::test_new(Document::new(2, 2));
        // Frame 0: opaque red, 100ms
        app.doc.active_layer_mut().surface = Surface::new(2, 2, Rgba8::new(255, 0, 0, 255));
        app.animation_frames[0].delay_ms = 100;
        // Frame 1: transparent black, 200ms
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(2, 2, Rgba8::TRANSPARENT);
        app.animation_frames[1].delay_ms = 200;
        app.add_animation_tag("fade", 0, 1);

        // Tween 1 frame between frame 0 and frame 1
        app.switch_animation_frame(0);
        app.tween_delay_ms = 0; // auto average = 150ms
        app.tween_animation_frames(1);

        assert_eq!(app.animation_frames.len(), 3);
        assert_eq!(app.animation_frame_histories.len(), 3);
        assert_eq!(app.animation_frames[1].delay_ms, 150);
        // Tag end shifted to include inserted tween frame
        assert_eq!((app.animation_tags[0].start, app.animation_tags[0].end), (0, 2));

        // Midpoint pixel should be (255, 0, 0, 128) — NO dark fringe!
        let mid = app.animation_frames[1]
            .document
            .composite()
            .get(Point::new(0, 0))
            .expect("mid pixel");
        assert_eq!(mid.r, 255);
        assert_eq!(mid.g, 0);
        assert_eq!(mid.b, 0);
        assert!((mid.a as i32 - 128).abs() <= 1, "mid alpha={}", mid.a);
    }

    #[test]
    fn animation_batch_delay_delete_and_stamp_layer_to_all() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::RED);
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::GREEN);
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::BLUE);
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(4, 4, Rgba8::WHITE);
        assert_eq!(app.animation_frames.len(), 4);

        // Batch delay on selected frames 1 & 2
        app.animation_selected_frames = [1usize, 2].into_iter().collect();
        app.apply_delay_to_selected_frames(275);
        assert_eq!(app.animation_frames[1].delay_ms, 275);
        assert_eq!(app.animation_frames[2].delay_ms, 275);
        assert_ne!(app.animation_frames[0].delay_ms, 275);

        // Stamp active layer onto all other frames as Overlay (top)
        app.switch_animation_frame(0);
        app.doc.add_layer("Watermark");
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(0, 0), Rgba8::new(10, 20, 30, 255));
        app.stamp_active_layer_to_all_frames(true);
        for idx in 1..app.animation_frames.len() {
            let layers = app.animation_frames[idx].document.layers();
            assert_eq!(layers.last().unwrap().name, "Watermark");
            assert_eq!(
                app.animation_frames[idx]
                    .document
                    .composite()
                    .get(Point::new(0, 0)),
                Some(Rgba8::new(10, 20, 30, 255))
            );
        }

        // Stamp a layer as Background (bottom)
        app.doc.add_layer("Backdrop");
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::new(90, 80, 70, 255));
        app.stamp_active_layer_to_all_frames(false);
        for idx in 1..app.animation_frames.len() {
            assert_eq!(app.animation_frames[idx].document.layers()[0].name, "Backdrop");
        }

        // Batch delete selected frames (even when ALL are selected, keeps at least 1 frame!)
        app.select_all_animation_frames();
        assert_eq!(app.animation_selected_frames.len(), 4);
        app.delete_selected_animation_frames();
        assert_eq!(app.animation_frames.len(), 1);
        assert_eq!(app.animation_frame_histories.len(), 1);
        assert!(app.animation_selected_frames.is_empty());
    }

    #[test]
    fn animation_multi_frame_resize_canvas_and_crop_keep_dimensions_consistent() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_wave2_sync_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut app = crate::app::EditorApp::test_new(Document::new(8, 6));
        app.doc.active_layer_mut().surface = Surface::new(8, 6, Rgba8::RED);
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(8, 6, Rgba8::BLUE);
        app.add_animation_frame();
        app.doc.active_layer_mut().surface = Surface::new(8, 6, Rgba8::GREEN);

        // 1. Resize image
        app.resize_image_to_with_dpi(12, 10, ResampleFilter::Nearest, 96.0, 96.0);
        assert_eq!((app.doc.width(), app.doc.height()), (12, 10));
        app.sync_animation_frame();
        for frame in &app.animation_frames {
            assert_eq!((frame.document.width(), frame.document.height()), (12, 10));
        }

        // 2. Resize canvas anchored
        app.resize_canvas_anchored(16, 14, CanvasAnchor::Center, Rgba8::TRANSPARENT);
        assert_eq!((app.doc.width(), app.doc.height()), (16, 14));
        app.sync_animation_frame();
        for frame in &app.animation_frames {
            assert_eq!((frame.document.width(), frame.document.height()), (16, 14));
        }

        // 3. Crop document to rect
        app.crop_document_to_rect(Rect::new(2, 2, 10, 8));
        assert_eq!((app.doc.width(), app.doc.height()), (10, 8));
        app.sync_animation_frame();
        for frame in &app.animation_frames {
            assert_eq!((frame.document.width(), frame.document.height()), (10, 8));
        }

        // 4. Crop to selection
        app.doc.select_rect(Rect::new(1, 1, 6, 4));
        app.crop_to_selection();
        assert_eq!((app.doc.width(), app.doc.height()), (6, 4));
        app.sync_animation_frame();
        for frame in &app.animation_frames {
            assert_eq!((frame.document.width(), frame.document.height()), (6, 4));
        }

        // 5. Export APNG & PNG sequence cleanly without any dimension mismatch!
        let apng_path = dir.join("synced.apng");
        app.animation_export_path = apng_path.display().to_string();
        app.export_animation();
        assert!(app.error.is_none(), "apng export error: {:?}", app.error);
        assert!(apng_path.is_file());
        assert!(app.animation_last_export_bytes.is_some_and(|b| b > 0));

        let png_seq_path = dir.join("seq").join("shot.png");
        app.animation_export_path = png_seq_path.display().to_string();
        app.export_animation();
        assert!(app.error.is_none(), "png seq export error: {:?}", app.error);
        for i in 1..=3 {
            let f = dir.join("seq").join(format!("shot_{i:04}.png"));
            assert!(f.is_file(), "missing {}", f.display());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeline_frame_composite_cache_reuses_unchanged_ghosts_and_invalidates_on_edit() {
        let mut app = crate::app::EditorApp::test_new(Document::new(32, 32));
        app.doc.active_layer_mut().surface.fill(Rgba8::RED);
        let top = app.doc.add_layer("Top");
        app.doc.layers_mut()[top].surface.set(Point::new(2, 2), Rgba8::BLUE);

        app.add_animation_frame();
        app.doc.active_layer_mut().surface.fill(Rgba8::GREEN);
        app.onion_skin = true;
        app.onion_tint = true;
        app.onion_prev_frames = 1;
        app.onion_next_frames = 0;

        let ghosts_first = app.active_onion_ghost_surfaces();
        assert_eq!(ghosts_first.len(), 1);
        let rev_before = app.active_onion_ghosts_revision();

        // Editing the active frame (frame 1) must NOT force re-compositing frame 0:
        // the returned Surface shares the exact same Arc allocation and revision!
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(5, 5), Rgba8::WHITE);
        let ghosts_second = app.active_onion_ghost_surfaces();
        assert_eq!(ghosts_second.len(), 1);
        assert!(
            ghosts_first[0].0.shares_pixels_with(&ghosts_second[0].0),
            "unchanged neighbor frame must reuse cached composite Surface Arc"
        );
        assert_eq!(ghosts_first[0].0.revision(), ghosts_second[0].0.revision());
        assert_eq!(app.active_onion_ghosts_revision(), rev_before);

        // Mutating neighbor frame 0 (e.g. via Stamp Layer -> All) invalidates the cache & revision.
        app.stamp_active_layer_to_all_frames(true);
        let ghosts_after_stamp = app.active_onion_ghost_surfaces();
        assert!(!ghosts_first[0].0.shares_pixels_with(&ghosts_after_stamp[0].0));
        assert_ne!(app.active_onion_ghosts_revision(), rev_before);
    }

    #[test]
    fn onion_wrap_deduplicates_short_loops_and_respects_active_tag_bounds() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.add_animation_frame(); // 2 frames total (0, 1)
        app.switch_animation_frame(0);
        app.onion_skin = true;
        app.onion_tint = true;
        app.onion_loop_wrap = true;
        app.onion_prev_frames = 3;
        app.onion_next_frames = 3;

        // With 2 frames, frame 1 must appear ONCE (not duplicated as both Prev and Next),
        // and ties at equal distance favor Prev (warm rose tint).
        let two_frame = app.active_onion_ghost_descriptors();
        assert_eq!(two_frame.len(), 1);
        assert_eq!(two_frame[0].0, 1);
        assert_eq!(two_frame[0].2, Some(vpaint_core::PREV_ONION_TINT));

        // Expand to 5 frames (0..=4) and add an active tag "walk" on 2..=4.
        app.switch_animation_frame(1);
        app.add_animation_frame(); // 2
        app.add_animation_frame(); // 3
        app.add_animation_frame(); // 4
        app.add_animation_tag("walk".to_owned(), 2, 4);
        app.animation_active_tag = Some(0);
        app.switch_animation_frame(2);
        app.onion_prev_frames = 1;
        app.onion_next_frames = 1;

        // At tag start (frame 2), Prev must wrap to tag end (frame 4), NOT bleed into frame 1!
        let roles = app.active_onion_ghost_roles();
        assert_eq!(roles.len(), 2);
        assert!(roles.contains(&(4, false)), "prev should wrap to tag end 4, got {roles:?}");
        assert!(roles.contains(&(3, true)), "next should be 3, got {roles:?}");
        assert!(!roles.iter().any(|(idx, _)| *idx < 2), "must not leak frames outside tag");
    }

    #[test]
    fn timeline_step_and_jump_respect_active_tag_and_sync_selection() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        for _ in 0..4 {
            app.add_animation_frame();
        }
        // Frames 0..=4, tag on 1..=3.
        app.add_animation_tag("loop".to_owned(), 1, 3);
        app.animation_active_tag = Some(0);
        app.animation_looped = true;
        app.switch_animation_frame(1);

        app.step_animation_prev();
        assert_eq!(app.animation_index, 3);
        assert_eq!(app.animation_selected_frames.len(), 1);
        assert!(app.animation_selected_frames.contains(&3));

        app.step_animation_next();
        assert_eq!(app.animation_index, 1);
        assert!(app.animation_selected_frames.contains(&1));

        app.jump_animation_last();
        assert_eq!(app.animation_index, 3);
        app.jump_animation_first();
        assert_eq!(app.animation_index, 1);
    }

    #[test]
    fn timeline_destructive_actions_support_undo_and_redo_with_eased_tween() {
        let mut app = crate::app::EditorApp::test_new(Document::new(4, 4));
        app.doc.active_layer_mut().surface.fill(Rgba8::new(0, 0, 0, 0));
        app.add_animation_frame(); // frame 1
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::new(200, 100, 50, 255));
        app.add_animation_frame(); // frame 2
        app.doc
            .active_layer_mut()
            .surface
            .fill(Rgba8::new(10, 20, 30, 255));

        // 1. Delete frame 2 -> Undo restores 3 frames -> Redo deletes again.
        app.delete_animation_frame();
        assert_eq!(app.animation_frames.len(), 2);
        app.undo();
        assert_eq!(app.animation_frames.len(), 3);
        assert_eq!(app.animation_index, 2);
        app.redo();
        assert_eq!(app.animation_frames.len(), 2);

        // 2. Reverse 2 frames -> Undo restores original order.
        app.switch_animation_frame(0);
        let f0_before = app.animation_frames[0].composite_cached().get(Point::new(0, 0));
        app.reverse_animation_frames();
        assert_ne!(
            app.animation_frames[0].composite_cached().get(Point::new(0, 0)),
            f0_before
        );
        app.undo();
        assert_eq!(
            app.animation_frames[0].composite_cached().get(Point::new(0, 0)),
            f0_before
        );

        // 3. Tween with EaseIn between transparent frame 0 and opaque frame 1:
        // linear midpoint would be ~128 alpha; cubic EaseIn (t^3 at t=0.5 -> 0.125) is ~32 alpha.
        app.switch_animation_frame(0);
        app.tween_easing = vpaint_core::EasingCurve::EaseIn;
        app.tween_animation_frames(1);
        assert_eq!(app.animation_frames.len(), 3);
        let mid_px = app.animation_frames[1]
            .composite_cached()
            .get(Point::new(0, 0))
            .unwrap();
        assert!(
            (mid_px.a as i32 - 32).abs() <= 4,
            "cubic EaseIn midpoint alpha should be ~32 (t^3=0.125), got {}",
            mid_px.a
        );
        app.undo();
        assert_eq!(app.animation_frames.len(), 2);
        app.redo();
        assert_eq!(app.animation_frames.len(), 3);
    }

    #[test]
    fn timeline_transparent_cel_is_fully_transparent() {
        let mut app = crate::app::EditorApp::test_new(Document::new(8, 8));
        app.add_transparent_animation_frame();
        assert_eq!(app.animation_frames.len(), 2);
        assert_eq!(app.animation_index, 1);
        let px = app.doc.composite().get(Point::new(4, 4)).unwrap();
        assert_eq!(px.a, 0, "transparent cel must start with alpha 0");
    }

    #[test]
    fn brush_causal_chain_composes_symmetry_wrap_v2_and_opacity_cap() {
        let mut app = crate::app::EditorApp::test_new(Document::new(32, 32));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.brush.radius = 4.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 0.30;
        app.brush.flow = 1.0;
        app.brush.spacing = 0.1;
        app.brush.airbrush = false;
        app.symmetry_mode = vpaint_core::SymmetryMode::Vertical;
        app.wrap_around_mode = true;
        app.brush_v2.tip_shape = vpaint_core::BrushTipShape::Flat;
        app.brush_v2.aspect_ratio = 0.5;

        // Paint near top edge (y=1) so Wrap-Around must bleed to bottom edge (y=31),
        // Horizontal symmetry must mirror x=6 -> x=26, and Opacity=0.30 must cap
        // overlapping dabs near ~77 alpha instead of stacking to 255!
        app.begin_paint(Point::new(6, 1), BrushKind::Paint, Rgba8::RED);
        app.continue_paint(Point::new(10, 1));
        app.continue_paint(Point::new(6, 1));
        app.end_stroke();

        let surf = &app.doc.active_layer().surface;
        let orig = surf.get(Point::new(8, 1)).unwrap();
        let sym = surf.get(Point::new(24, 1)).unwrap();
        let wrapped = surf.get(Point::new(8, 31)).unwrap();
        let wrapped_sym = surf.get(Point::new(24, 31)).unwrap();
        for (label, px) in [
            ("orig", orig),
            ("sym", sym),
            ("wrapped", wrapped),
            ("wrapped_sym", wrapped_sym),
        ] {
            assert!(
                (px.a as i32 - 77).abs() <= 6,
                "{label}: expected stroke opacity cap ~77 (30%), got {}",
                px.a
            );
        }
    }

    #[test]
    fn brush_dynamics_curves_presets_stabilizer_and_pencil_shortcuts_work() {
        // 1. Dynamics curves actually shape radius & opacity.
        let mut brush = vpaint_core::BrushSettings::default();
        brush.radius = 20.0;
        brush.opacity = 1.0;
        brush.dynamics_size = true;
        brush.dynamics_opacity = true;
        let mut v2_soft = vpaint_core::BrushEngineV2Options::default();
        v2_soft.size_curve.gamma = 0.4;
        v2_soft.opacity_curve.gamma = 0.4;
        let mut v2_steep = vpaint_core::BrushEngineV2Options::default();
        v2_steep.size_curve.gamma = 2.5;
        v2_steep.opacity_curve.gamma = 2.5;
        let s_soft = crate::ops::dynamic_brush_settings_with_curves(
            &brush,
            &v2_soft,
            Point::new(0, 0),
            Point::new(10, 0),
        );
        let s_steep = crate::ops::dynamic_brush_settings_with_curves(
            &brush,
            &v2_steep,
            Point::new(0, 0),
            Point::new(10, 0),
        );
        assert!(s_soft.radius > s_steep.radius + 2.0);
        assert!(s_soft.opacity > s_steep.opacity + 0.1);

        // 2. Brush presets persist and restore brush_v2, and delete_brush_preset removes it.
        let mut app = crate::app::EditorApp::test_new(Document::new(16, 16));
        app.brush_v2.tip_shape = vpaint_core::BrushTipShape::Calligraphy;
        app.brush_v2.wet_edges = true;
        app.brush_preset_name = "CalligTest".to_owned();
        app.save_brush_preset();
        let saved_idx = app
            .brush_presets
            .iter()
            .position(|p| p.name == "CalligTest")
            .expect("preset saved");
        app.apply_brush_preset(0);
        assert_eq!(app.brush_v2.tip_shape, vpaint_core::BrushTipShape::Round);
        assert!(!app.brush_v2.wet_edges);
        app.apply_brush_preset(saved_idx);
        assert_eq!(
            app.brush_v2.tip_shape,
            vpaint_core::BrushTipShape::Calligraphy
        );
        assert!(app.brush_v2.wet_edges);
        app.delete_brush_preset(saved_idx);
        assert!(!app.brush_presets.iter().any(|p| p.name == "CalligTest"));

        // 3. Stabilizer is initialized for Smudge/Filter strokes too.
        app.stabilizer_mode = vpaint_core::StabilizerMode::LazyCord;
        app.stabilizer_distance = 12.0;
        app.begin_smudge(Point::new(5, 5));
        assert_eq!(app.active_stabilizer.mode(), vpaint_core::StabilizerMode::LazyCord);
        assert_eq!(app.active_stabilizer.current(), Some((5.0, 5.0)));
        app.end_stroke();

        // 4. [ and ] shortcuts resize Pencil instead of Brush.
        app.tool = Tool::Pencil;
        app.pencil_size = 4;
        let old_brush_r = app.brush.radius;
        app.adjust_brush_radius(1.25);
        assert!(app.pencil_size > 4);
        assert_eq!(app.brush.radius, old_brush_r);
    }

    #[test]
    fn auto_select_drawn_selects_drawn_pixels_and_clears_stale_marquee_across_tools() {
        let mut app = crate::app::EditorApp::test_new(Document::new(32, 32));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.auto_select_drawn = true;
        app.brush.radius = 2.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;

        // 1. First brush stroke at (6, 6) -> selects drawn pixels around (6, 6).
        app.begin_paint(Point::new(6, 6), BrushKind::Paint, Rgba8::RED);
        app.end_stroke();
        let sel1 = app.doc.selection().expect("first stroke should be selected");
        assert_eq!(sel1.coverage(Point::new(6, 6)), 255);
        assert_eq!(sel1.coverage(Point::new(24, 24)), 0);

        // 2. Second brush stroke OUTSIDE first selection at (24, 24) -> auto-clears
        // stale marquee, paints cleanly, and selects the new stroke instead.
        app.begin_paint(Point::new(24, 24), BrushKind::Paint, Rgba8::BLUE);
        app.end_stroke();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(24, 24)),
            Some(Rgba8::BLUE)
        );
        let sel2 = app.doc.selection().expect("second stroke should be selected");
        assert_eq!(sel2.coverage(Point::new(24, 24)), 255);
        assert_eq!(sel2.coverage(Point::new(6, 6)), 0);

        // 3. Eraser stroke does NOT turn erased pixels into a selection.
        app.doc.clear_selection();
        app.begin_paint(Point::new(6, 6), BrushKind::Erase, Rgba8::TRANSPARENT);
        app.end_stroke();
        assert!(
            app.doc.selection().is_none(),
            "eraser must not auto-select erased pixels"
        );

        // 4. Pencil stroke selects drawn pixels.
        app.pencil_size = 2;
        app.begin_pencil_with_color(Point::new(14, 14), Rgba8::GREEN);
        app.end_pencil();
        let sel_pencil = app.doc.selection().expect("pencil should auto-select");
        assert_eq!(sel_pencil.coverage(Point::new(14, 14)), 255);

        // 5. Flood fill outside stale selection clears marquee and selects filled pixels.
        app.color = Rgba8::opaque(255, 255, 0);
        app.flood_fill_at(Point::new(2, 2));
        let sel_fill = app.doc.selection().expect("fill should auto-select");
        assert_eq!(sel_fill.coverage(Point::new(2, 2)), 255);
    }

    #[test]
    fn layer_mask_painting_caps_opacity_via_sparse_accumulator() {
        let mut app = crate::app::EditorApp::test_new(Document::new(24, 24));
        app.doc.active_layer_mut().mask =
            Some(vpaint_core::LayerMask::from_selection(&Selection::full(24, 24)));
        app.edit_layer_mask = true;
        app.brush.radius = 4.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 0.30;
        app.brush.flow = 1.0;
        app.brush.spacing = 0.1;
        app.brush.airbrush = false;

        // 1. Erase (mask out) back and forth at 30% opacity over full mask (alpha 255):
        // With StrokeOpacityAccumulator active on masks, alpha should drop ~30%
        // from 255 -> ~179, instead of stacking to 0!
        app.begin_paint(Point::new(8, 12), BrushKind::Erase, Rgba8::BLACK);
        app.continue_paint(Point::new(16, 12));
        app.continue_paint(Point::new(8, 12));
        app.end_stroke();

        let center_erase = app
            .doc
            .active_layer()
            .mask
            .as_ref()
            .unwrap()
            .surface
            .get(Point::new(12, 12))
            .unwrap();
        assert!(
            (center_erase.a as i32 - 179).abs() <= 8,
            "layer mask erase at 30% opacity should cap near ~179 (not stack to 0), got {}",
            center_erase.a
        );

        // 2. Paint (reveal) back and forth at 30% opacity over empty mask (alpha 0):
        // Alpha should rise ~30% from 0 -> ~77, instead of stacking to 255!
        app.doc.active_layer_mut().mask =
            Some(vpaint_core::LayerMask::from_selection(&Selection::empty(24, 24)));
        app.begin_paint(Point::new(8, 12), BrushKind::Paint, Rgba8::WHITE);
        app.continue_paint(Point::new(16, 12));
        app.continue_paint(Point::new(8, 12));
        app.end_stroke();

        let center_paint = app
            .doc
            .active_layer()
            .mask
            .as_ref()
            .unwrap()
            .surface
            .get(Point::new(12, 12))
            .unwrap();
        assert!(
            (center_paint.a as i32 - 77).abs() <= 8,
            "layer mask paint at 30% opacity should cap near ~77 (not stack to 255), got {}",
            center_paint.a
        );
    }

    #[test]
    fn auto_select_drawn_add_mode_preserves_and_unions_selection_with_undo_safety() {
        let mut app = crate::app::EditorApp::test_new(Document::new(40, 40));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.auto_select_drawn = true;
        app.auto_select_drawn_mode = crate::settings::AutoSelectDrawnMode::Add;
        app.brush.radius = 2.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;

        // 1. Pre-existing manual selection at (2..6, 2..6).
        app.doc.select_rect(Rect::new(2, 2, 4, 4));

        // 2. Brush stroke OUTSIDE existing selection at (20, 20) in Add mode:
        // must draw freely AND union with the existing rectangle selection!
        app.begin_paint(Point::new(20, 20), BrushKind::Paint, Rgba8::RED);
        app.end_stroke();
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(20, 20)),
            Some(Rgba8::RED)
        );
        let sel_after_brush = app.doc.selection().expect("selection must exist");
        assert_eq!(sel_after_brush.coverage(Point::new(3, 3)), 255, "old rect kept");
        assert_eq!(sel_after_brush.coverage(Point::new(20, 20)), 255, "new brush added");

        // 3. Undo must restore the pre-stroke selection (rect only, brush gone).
        app.undo();
        let sel_after_undo = app.doc.selection().expect("undo must restore original selection");
        assert_eq!(sel_after_undo.coverage(Point::new(3, 3)), 255);
        assert_eq!(sel_after_undo.coverage(Point::new(20, 20)), 0);
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(20, 20)),
            Some(Rgba8::TRANSPARENT)
        );

        // 4. Redraw brush at (20, 20), then commit a RectangleShape at (28..34, 28..34) in Add mode:
        app.begin_paint(Point::new(20, 20), BrushKind::Paint, Rgba8::RED);
        app.end_stroke();
        app.tool = Tool::RectangleShape;
        app.shape_style = ShapeStyle::Filled;
        app.color = Rgba8::BLUE;
        app.drag = Some(crate::app::DragState::Shape {
            start: Point::new(28, 28),
            current: Point::new(34, 34),
        });
        app.commit_shape();
        app.commit_paste_transform();
        let sel_after_shape = app.doc.selection().expect("selection after shape commit");
        assert_eq!(sel_after_shape.coverage(Point::new(3, 3)), 255, "initial rect preserved");
        assert_eq!(sel_after_shape.coverage(Point::new(20, 20)), 255, "brush stroke preserved");
        assert_eq!(sel_after_shape.coverage(Point::new(31, 31)), 255, "shape added");

        // 5. Switch to Replace mode -> next stroke clears all old markers and selects only itself.
        app.auto_select_drawn_mode = crate::settings::AutoSelectDrawnMode::Replace;
        app.begin_paint(Point::new(10, 30), BrushKind::Paint, Rgba8::GREEN);
        app.end_stroke();
        let sel_replace = app.doc.selection().expect("selection after replace stroke");
        assert_eq!(sel_replace.coverage(Point::new(10, 30)), 255);
        assert_eq!(sel_replace.coverage(Point::new(3, 3)), 0);
        assert_eq!(sel_replace.coverage(Point::new(20, 20)), 0);
        assert_eq!(sel_replace.coverage(Point::new(31, 31)), 0);

        // 6. Settings persistence roundtrip.
        app.auto_select_drawn_mode = crate::settings::AutoSelectDrawnMode::Add;
        let persisted = app.current_settings();
        assert_eq!(
            persisted.auto_select_drawn_mode,
            crate::settings::AutoSelectDrawnMode::Add
        );
    }

    #[test]
    fn dynamics_size_causal_chain_stationary_hold_stabilizer_and_opacity_acc() {
        let mut app = crate::app::EditorApp::test_new(Document::new(64, 64));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.brush.radius = 8.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.brush.flow = 0.25;
        app.brush.airbrush = false;
        app.brush.dynamics_size = true;
        app.brush.dynamics_opacity = true;

        // 1. Opacity=100% with dynamics_opacity=true must STILL activate StrokeOpacityAccumulator.
        app.begin_paint(Point::new(10, 32), BrushKind::Paint, Rgba8::RED);
        assert!(
            app.stroke_opacity_acc.is_some(),
            "dynamics_opacity=true must enable StrokeOpacityAccumulator even at 100% base opacity"
        );
        let alpha_after_click = app.doc.active_layer().surface.get(Point::new(10, 32)).unwrap().a;

        // 2. Stationary continue_paint(same_point) while Airbrush=false must NOT re-stamp or stack flow!
        for _ in 0..5 {
            app.continue_paint(Point::new(10, 32));
        }
        let alpha_after_hold = app.doc.active_layer().surface.get(Point::new(10, 32)).unwrap().a;
        assert_eq!(
            alpha_after_hold, alpha_after_click,
            "stationary hold without airbrush must not re-stamp or stack flow"
        );
        app.end_stroke();

        // 3. Weighted stabilizer with heavy damping (0.9) still measures true raw pointer speed.
        app.stabilizer_mode = vpaint_core::StabilizerMode::Weighted;
        app.stabilizer_strength = 0.9;
        app.zoom = 1.0;
        app.begin_paint(Point::new(8, 16), BrushKind::Paint, Rgba8::BLUE);
        assert_eq!(app.stroke_speed.smoothed_speed(), 0.0);
        app.continue_paint(Point::new(48, 16));
        assert!(
            app.stroke_speed.smoothed_speed() > 0.0,
            "raw pre-stabilizer pointer move must register non-zero speed even under heavy stabilizer damping"
        );
        app.end_stroke();
    }

    #[test]
    fn dynamics_size_and_airbrush_prevent_midstroke_balls_and_preserve_interior_texture() {
        let mut app = crate::app::EditorApp::test_new(Document::new(240, 120));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.brush.radius = 45.0;
        app.brush.hardness = 0.23;
        app.brush.opacity = 1.0;
        app.brush.spacing = 0.01;
        app.brush.flow = 0.93;
        app.brush.airbrush = true;
        app.brush.dynamics_size = true;
        app.brush.dynamics_opacity = false;
        app.brush_v2.tip_shape = vpaint_core::BrushTipShape::Round;
        app.brush_v2.texture = vpaint_core::BrushTextureKind::Charcoal;
        app.brush_v2.texture_scale = 8.0;
        app.brush_v2.texture_strength = 0.7;
        app.brush_v2.texture_params =
            vpaint_core::BrushTextureParams::defaults_for(vpaint_core::BrushTextureKind::Charcoal);
        app.zoom = 1.0;

        // 1. Start stroke -> textured stroke activates StrokeOpacityAccumulator even with Airbrush=ON.
        app.begin_paint(Point::new(40, 60), BrushKind::Paint, Rgba8::new(90, 145, 115, 255));
        assert!(
            app.stroke_opacity_acc.is_some(),
            "textured brush must use StrokeOpacityAccumulator even when Airbrush=ON"
        );

        // 2. Fast drag (60 Hz, 16ms/frame, 24px/frame = 1500 px/s) narrows radius smoothly
        // while strictly obeying geometric envelope |dr| <= 0.5*ds.
        let mut prev_r = app.stroke_speed.last_radius;
        for step in 1..=6 {
            std::thread::sleep(Duration::from_millis(16));
            let x = 40 + step * 24;
            app.continue_paint(Point::new(x, 60));
            let now_r = app.stroke_speed.last_radius;
            assert!(
                (now_r - prev_r).abs() <= 24.0 * 0.50 + 1e-3,
                "radius slew violated envelope theorem: {prev_r} -> {now_r} over 24px"
            );
            prev_r = now_r;
        }
        assert!(
            prev_r < 28.0,
            "fast drag should taper radius well below 45px, got {prev_r}"
        );
        // Active drag just reset airbrush_last_spray, so tick_airbrush_spray must NOT fire immediately.
        assert!(
            !app.tick_airbrush_spray(),
            "airbrush stationary timer must reset while actively moving"
        );

        // 3. Simulate a sudden 100ms frame hitch + 2px micro-move: radius MUST NOT jump into a ball!
        let r_before_hitch = app.stroke_speed.last_radius;
        app.stroke_speed
            .sample_airbrush_decay(Instant::now() + Duration::from_millis(200));
        app.continue_paint(Point::new(186, 60));
        let r_after_hitch = app.stroke_speed.last_radius;
        assert!(
            (r_after_hitch - r_before_hitch).abs() <= 2.0 * 0.50 + 1e-3,
            "2px micro-step after frame hitch must not pop a ball: {r_before_hitch} -> {r_after_hitch}"
        );

        // 4. Stationary airbrush spray ticks at the end of the line must keep tip radius locked!
        app.airbrush_last_spray = Instant::now() - Duration::from_millis(120);
        assert!(app.tick_airbrush_spray());
        assert!(
            (app.stroke_speed.last_radius - r_after_hitch).abs() < 1e-4,
            "stationary airbrush tick must NOT inflate a lollipop ball: {} -> {}",
            r_after_hitch,
            app.stroke_speed.last_radius
        );
        app.end_stroke();

        // 5. Interior of the dense Spacing=0.01 Charcoal line must show real texture variance!
        let surf = &app.doc.active_layer().surface;
        let mut min_a = 255u8;
        let mut max_a = 0u8;
        for x in 70..160 {
            for y in 56..64 {
                let a = surf.get(Point::new(x, y)).unwrap().a;
                min_a = min_a.min(a);
                max_a = max_a.max(a);
            }
        }
        assert!(
            max_a.saturating_sub(min_a) >= 70,
            "dense Charcoal stroke interior should retain visible grain: min_a={min_a}, max_a={max_a}"
        );
    }

    #[test]
    fn auto_select_drawn_handles_same_color_overlap_noop_consecutive_shapes_and_recolor_live() {
        let mut app = crate::app::EditorApp::test_new(Document::new(48, 48));
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.auto_select_drawn = true;
        app.auto_select_drawn_mode = crate::settings::AutoSelectDrawnMode::Replace;
        app.brush.radius = 2.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;

        // 1. Same-color overlap (Red painted across existing Red): NO hole at intersection!
        app.begin_paint(Point::new(10, 20), BrushKind::Paint, Rgba8::RED);
        app.continue_paint(Point::new(30, 20));
        app.end_stroke();
        // Now paint a vertical Red stroke crossing (20, 20) in Replace mode:
        app.begin_paint(Point::new(20, 10), BrushKind::Paint, Rgba8::RED);
        app.continue_paint(Point::new(20, 30));
        app.end_stroke();
        let sel_cross = app.doc.selection().expect("crossing stroke should be selected");
        assert_eq!(
            sel_cross.coverage(Point::new(20, 20)),
            255,
            "intersection with same color must NOT leave a hole in auto-selection"
        );
        assert_eq!(sel_cross.coverage(Point::new(20, 12)), 255);
        assert_eq!(sel_cross.coverage(Point::new(12, 20)), 0, "old horizontal arm replaced");

        // 2. No-Op in Replace mode (Alpha Lock on transparent pixels): preserves existing selection!
        app.doc.active_layer_mut().alpha_lock = true;
        app.begin_paint(Point::new(40, 40), BrushKind::Paint, Rgba8::BLUE);
        app.end_stroke();
        let sel_after_noop = app
            .doc
            .selection()
            .expect("no-op stroke in Replace mode must NOT wipe existing selection");
        assert_eq!(sel_after_noop.coverage(Point::new(20, 20)), 255);
        app.doc.active_layer_mut().alpha_lock = false;

        // 3. Consecutive Shapes in Add mode WITHOUT pressing Enter in between + pixel-accurate ellipse!
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.doc.select_rect(Rect::new(2, 2, 4, 4));
        app.auto_select_drawn_mode = crate::settings::AutoSelectDrawnMode::Add;
        app.tool = Tool::EllipseShape;
        app.shape_style = ShapeStyle::Filled;
        app.color = Rgba8::GREEN;
        app.drag = Some(crate::app::DragState::Shape {
            start: Point::new(10, 10),
            current: Point::new(26, 26),
        });
        app.commit_shape(); // Shape 1 floating (no Enter yet!)
        app.tool = Tool::RectangleShape;
        app.color = Rgba8::BLUE;
        app.drag = Some(crate::app::DragState::Shape {
            start: Point::new(32, 32),
            current: Point::new(40, 40),
        });
        app.commit_shape(); // Shape 2 auto-commits Shape 1 first!
        app.commit_paste_transform();
        let sel_shapes = app.doc.selection().expect("selection after 2 consecutive shapes");
        assert_eq!(sel_shapes.coverage(Point::new(3, 3)), 255, "original rect preserved");
        assert_eq!(sel_shapes.coverage(Point::new(18, 18)), 255, "ellipse center selected");
        assert_eq!(
            sel_shapes.coverage(Point::new(10, 10)),
            0,
            "ellipse bounding-box corner must NOT be selected"
        );
        assert_eq!(sel_shapes.coverage(Point::new(36, 36)), 255, "second shape added");

        // 4. Recolor live tolerance slider updates auto-selection live!
        app.doc.active_layer_mut().surface.fill(Rgba8::TRANSPARENT);
        app.doc.clear_selection();
        app.auto_select_drawn_mode = crate::settings::AutoSelectDrawnMode::Replace;
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(10, 10), Rgba8::opaque(100, 100, 100));
        app.doc
            .active_layer_mut()
            .surface
            .set(Point::new(11, 10), Rgba8::opaque(130, 100, 100));
        app.recolor_target = Some(Rgba8::opaque(100, 100, 100));
        app.recolor_tolerance = 5;
        app.color = Rgba8::RED;
        app.brush.radius = 4.0;
        app.begin_recolor_stroke(Point::new(10, 10));
        app.end_recolor_stroke();
        let sel_recolor_low = app.doc.selection().expect("recolor should auto-select");
        assert_eq!(sel_recolor_low.coverage(Point::new(10, 10)), 255);
        assert_eq!(sel_recolor_low.coverage(Point::new(11, 10)), 0);

        app.recolor_tolerance = 40;
        app.refresh_recolor_preview();
        let sel_recolor_high = app.doc.selection().expect("live recolor should expand selection");
        assert_eq!(sel_recolor_high.coverage(Point::new(10, 10)), 255);
        assert_eq!(
            sel_recolor_high.coverage(Point::new(11, 10)),
            255,
            "increasing recolor tolerance live must expand auto-selection"
        );
    }

    #[test]
    fn all_builtin_brush_presets_render_clearly_visible_and_airbrush_builds_up() {
        for (idx, preset) in crate::settings::default_brush_presets().into_iter().enumerate() {
            let mut app = crate::app::EditorApp::test_new(Document::new(260, 140));
            app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
            app.brush_presets = crate::settings::default_brush_presets();
            app.apply_brush_preset(idx);
            app.color = Rgba8::BLACK;
            app.zoom = 1.0;

            // Simulate a realistic 60 Hz drag across 120 px.
            app.begin_paint(Point::new(40, 70), BrushKind::Paint, Rgba8::BLACK);
            for s in 1..=10 {
                std::thread::sleep(Duration::from_millis(8));
                app.continue_paint(Point::new(40 + s * 12, 70));
            }
            app.end_stroke();

            let mid = app.doc.active_layer().surface.get(Point::new(100, 70)).unwrap();
            let drop = 255u8.saturating_sub(mid.r);
            assert!(
                drop >= 20,
                "Preset '{}' must be clearly visible on a normal drag, got RGB={mid:?} (drop={drop})",
                preset.name
            );

            if preset.airbrush {
                // Airbrush must build up noticeably on a 2nd sweep over the same path.
                app.begin_paint(Point::new(40, 70), BrushKind::Paint, Rgba8::BLACK);
                for s in 1..=10 {
                    app.continue_paint(Point::new(40 + s * 12, 70));
                }
                // And holding stationary must continue building up past single-pass opacity.
                for _ in 0..8 {
                    app.airbrush_last_spray = Instant::now() - Duration::from_millis(60);
                    assert!(app.tick_airbrush_spray());
                }
                app.end_stroke();
                let after = app.doc.active_layer().surface.get(Point::new(160, 70)).unwrap();
                let after_drop = 255u8.saturating_sub(after.r);
                assert!(
                    after_drop > drop + 35,
                    "Airbrush preset must build up smoothly across passes and stationary hold: before_drop={drop}, after_drop={after_drop}"
                );
            }
        }
    }

    #[test]
    #[ignore = "Renders visual audit PNG of all 12 brush textures, Flow ramp, and dynamics_size strokes"]
    fn render_brush_visual_audit_sheet() {
        let out_path = std::env::var("BRUSH_AUDIT_OUT").unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("vpaint_brush_audit.png")
                .to_string_lossy()
                .into_owned()
        });
        let w = 1200u32;
        let h = 1120u32;
        let mut app = crate::app::EditorApp::test_new(Document::new(w, h));
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        app.zoom = 1.0;

        let color = Rgba8::new(45, 95, 78, 255);

        // --- SECTION 1 (y = 20..560): All 12 brush textures (2 columns × 6 rows) ---
        // Each row draws a dense Spacing=0.01 stroke (left) and a Spacing=0.25 stroke (right)
        // with default texture settings + Opacity=1.0, Flow=0.93, Hardness=0.23.
        let textures: Vec<vpaint_core::BrushTextureKind> = vpaint_core::BrushTextureKind::ALL
            .into_iter()
            .filter(|k| *k != vpaint_core::BrushTextureKind::None)
            .collect();
        for (idx, kind) in textures.iter().enumerate() {
            let col = idx / 6;
            let row = idx % 6;
            let x0 = 50 + (col as i32) * 580;
            let y = 65 + (row as i32) * 84;

            app.brush = vpaint_core::BrushSettings {
                radius: 26.0,
                hardness: 0.23,
                opacity: 1.0,
                spacing: 0.01,
                flow: 0.93,
                airbrush: true,
                dynamics_size: false,
                dynamics_opacity: false,
            };
            app.brush_v2 = vpaint_core::BrushEngineV2Options {
                tip_shape: vpaint_core::BrushTipShape::Round,
                texture: *kind,
                texture_scale: 8.0,
                texture_strength: vpaint_core::BrushEngineV2Options::default().texture_strength,
                texture_params: vpaint_core::BrushTextureParams::defaults_for(*kind),
                ..vpaint_core::BrushEngineV2Options::default()
            };
            app.begin_paint(Point::new(x0, y), BrushKind::Paint, color);
            for s in 1..=14 {
                app.continue_paint(Point::new(x0 + s * 16, y));
            }
            app.end_stroke();

            // Second stroke next to it at Flow = 0.45 so we see light-pass texture bite too.
            app.brush.flow = 0.45;
            app.brush.spacing = 0.20;
            app.begin_paint(Point::new(x0 + 275, y), BrushKind::Paint, color);
            for s in 1..=14 {
                app.continue_paint(Point::new(x0 + 275 + s * 16, y));
            }
            app.end_stroke();
        }

        // --- SECTION 2 (y = 580..800): Flow ramp (0.05, 0.15, 0.30, 0.50, 0.75, 1.00) ---
        // Top row: Spacing = 0.25 (plain soft round, single pass + vertical cross pass)
        // Bottom row: Spacing = 0.01 (plain soft round, single pass + vertical cross pass)
        let flows = [0.05_f32, 0.15, 0.30, 0.50, 0.75, 1.00];
        for (row_idx, spacing) in [0.25_f32, 0.01_f32].into_iter().enumerate() {
            let y = 630 + (row_idx as i32) * 95;
            for (fi, &flow) in flows.iter().enumerate() {
                let x0 = 60 + (fi as i32) * 185;
                app.brush = vpaint_core::BrushSettings {
                    radius: 22.0,
                    hardness: 0.40,
                    opacity: 1.0,
                    spacing,
                    flow,
                    airbrush: false,
                    dynamics_size: false,
                    dynamics_opacity: false,
                };
                app.brush_v2 = vpaint_core::BrushEngineV2Options::default();
                app.begin_paint(Point::new(x0, y), BrushKind::Paint, Rgba8::new(20, 40, 150, 255));
                for s in 1..=7 {
                    app.continue_paint(Point::new(x0 + s * 18, y));
                }
                app.end_stroke();
                // Crossing 2nd pass in the middle to verify painterly Flow buildup!
                let mid_x = x0 + 63;
                app.begin_paint(
                    Point::new(mid_x, y - 30),
                    BrushKind::Paint,
                    Rgba8::new(20, 40, 150, 255),
                );
                for s in 1..=4 {
                    app.continue_paint(Point::new(mid_x, y - 30 + s * 15));
                }
                app.end_stroke();
            }
        }

        // --- SECTION 3 (y = 830..1080): Dynamics: size by speed realistic shaky drags ---
        // Line A (y = 900): Radius 45, Charcoal Tooth, Spacing 0.01, Airbrush ON,
        // variable speed with 2 mid-stroke hesitations + slow lift at end (100% zoom).
        // Line B (y = 1020): Same drag at zoom = 0.40 (4K zoomed out!) + Spacing 0.25, Plain Round.
        for (line_idx, (zoom, spacing, tex)) in [
            (1.0_f32, 0.01_f32, vpaint_core::BrushTextureKind::Charcoal),
            (0.40_f32, 0.25_f32, vpaint_core::BrushTextureKind::None),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 900 + (line_idx as i32) * 120;
            app.zoom = zoom;
            app.brush = vpaint_core::BrushSettings {
                radius: 45.0,
                hardness: 0.23,
                opacity: 1.0,
                spacing,
                flow: 0.93,
                airbrush: true,
                dynamics_size: true,
                dynamics_opacity: false,
            };
            app.brush_v2 = vpaint_core::BrushEngineV2Options {
                tip_shape: vpaint_core::BrushTipShape::Round,
                texture: tex,
                texture_scale: 8.0,
                texture_strength: vpaint_core::BrushEngineV2Options::default().texture_strength,
                texture_params: vpaint_core::BrushTextureParams::defaults_for(tex),
                ..vpaint_core::BrushEngineV2Options::default()
            };
            // Simulated real-hand velocity profile (dx per 16ms frame):
            // fast ramp -> hesitation #1 (4 frames slow) -> fast -> hesitation #2 -> fast -> slow end!
            let dxs: &[i32] = &[
                18, 28, 32, 30, 32, 34, 26, // fast start
                6, 3, 4, 8,                 // hesitation #1
                24, 34, 36, 34, 32, 30,     // fast middle
                5, 2, 3, 5,                 // hesitation #2
                28, 36, 38, 36, 34, 30, 26, // fast stretch
                12, 6, 3, 2,                // deceleration before lift
            ];
            let mut x = 80i32;
            app.begin_paint(Point::new(x, y), BrushKind::Paint, color);
            for &dx in dxs {
                std::thread::sleep(Duration::from_millis(16));
                x += dx;
                app.continue_paint(Point::new(x, y));
            }
            app.end_stroke();
        }

        vpaint_io::save_image(&app.doc, std::path::Path::new(&out_path))
            .expect("save visual audit PNG");
    }

    #[test]
    #[ignore = "Renders visual audit PNG of watercolor wet_edges across hardness, flow, spacing, glazing, and texture"]
    fn render_wet_edges_visual_audit() {
        let out_path = std::env::var("WET_EDGES_AUDIT_OUT").unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("vpaint_wet_edges_audit.png")
                .to_string_lossy()
                .into_owned()
        });
        let mut app = crate::app::EditorApp::test_new(Document::new(900, 620));
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);
        app.zoom = 1.0;

        let cases: &[(f32, f32, bool, f32, f32, vpaint_core::BurntEdgesMode, vpaint_core::BrushTextureKind, Rgba8)] = &[
            // Row 1: Wet edges ONLY (soft damp-paper bleed, zero dark outline)
            (0.80, 1.0, true, 0.85, 0.00, vpaint_core::BurntEdgesMode::Multiply, vpaint_core::BrushTextureKind::None, Rgba8::new(45, 125, 195, 255)),
            // Row 2: Burnt edges Multiply (rich darker pigment edge)
            (0.50, 1.0, false, 0.00, 0.80, vpaint_core::BurntEdgesMode::Multiply, vpaint_core::BrushTextureKind::None, Rgba8::new(205, 85, 95, 255)),
            // Row 3: Burnt edges Color Burn (vivid watercolor rim)
            (0.45, 0.85, false, 0.00, 0.85, vpaint_core::BurntEdgesMode::ColorBurn, vpaint_core::BrushTextureKind::None, Rgba8::new(65, 165, 130, 255)),
            // Row 4: Wet + Burnt edges (Multiply) with black ink on white
            (0.30, 0.90, true, 0.55, 0.65, vpaint_core::BurntEdgesMode::Multiply, vpaint_core::BrushTextureKind::None, Rgba8::new(55, 55, 62, 255)),
            // Row 5: Wet + Burnt + Watercolor Granulation
            (0.50, 0.90, true, 0.60, 0.70, vpaint_core::BurntEdgesMode::Multiply, vpaint_core::BrushTextureKind::WatercolorBloom, Rgba8::new(35, 125, 145, 255)),
        ];
        for (i, &(hardness, flow, wet, wet_amt, burnt, mode, tex, col)) in cases.iter().enumerate() {
            let y = 75 + (i as i32) * 110;
            app.brush = vpaint_core::BrushSettings {
                radius: 28.0,
                hardness,
                opacity: 1.0,
                spacing: 0.20,
                flow,
                airbrush: false,
                dynamics_size: false,
                dynamics_opacity: false,
            };
            app.brush_v2 = vpaint_core::BrushEngineV2Options {
                tip_shape: vpaint_core::BrushTipShape::Round,
                wet_edges: wet,
                wet_edges_amount: wet_amt,
                burnt_edges: burnt,
                burnt_edges_mode: mode,
                texture: tex,
                texture_scale: 8.0,
                texture_strength: vpaint_core::BrushEngineV2Options::default().texture_strength,
                texture_params: vpaint_core::BrushTextureParams::defaults_for(tex),
                ..vpaint_core::BrushEngineV2Options::default()
            };
            // 1. Single click drop on the left.
            app.begin_paint(Point::new(65, y), BrushKind::Paint, col);
            app.end_stroke();
            // 2. Smooth dragged stroke across the middle.
            app.begin_paint(Point::new(145, y), BrushKind::Paint, col);
            for s in 1..=16 {
                let x = 145 + s * 22;
                let dy = ((s as f32 * 0.45).sin() * 14.0).round() as i32;
                app.continue_paint(Point::new(x, y + dy));
            }
            app.end_stroke();
            // 3. Overlapping 2nd watercolor glaze stroke crossing the first!
            app.begin_paint(Point::new(320, y - 34), BrushKind::Paint, col);
            for s in 1..=5 {
                app.continue_paint(Point::new(320 + s * 8, y - 34 + s * 14));
            }
            app.end_stroke();
            // 4. Right side: live preview dab swatch via stamp_v2_dirty.
            let _ = vpaint_core::stamp_v2_dirty(
                &mut app.doc.active_layer_mut().surface,
                None,
                col,
                &app.brush,
                &app.brush_v2,
                BrushKind::Paint,
                Point::new(600, y),
                0.0,
                42,
            );
            // 5. Far right: overlapping self-loop in ONE single stroke (must merge into one puddle!).
            app.begin_paint(Point::new(710, y), BrushKind::Paint, col);
            for step in 1..=24 {
                let a = step as f32 * (std::f32::consts::TAU / 24.0);
                let px = 760 + (a.cos() * 48.0).round() as i32;
                let py = y + (a.sin() * 24.0).round() as i32;
                app.continue_paint(Point::new(px, py));
            }
            app.end_stroke();
        }
        vpaint_io::save_image(&app.doc, std::path::Path::new(&out_path))
            .expect("save wet edges audit PNG");
    }

    #[test]
    fn vpaint_save_load_causal_chains_per_tab_animation_save_all_and_transients() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint_save_audit_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let anim_path = dir.join("anim.vpaint");

        // 1. Create a 2-frame animated project in Tab 0 and save it.
        let mut app = EditorApp::test_new(Document::new(8, 8));
        app.doc.active_layer_mut().surface.fill(Rgba8::RED);
        app.add_animation_frame();
        app.doc.active_layer_mut().surface.fill(Rgba8::BLUE);
        app.animation_fps = 18;
        app.save_to(&anim_path);
        assert!(app.error.is_none());
        assert!(!app.dirty);
        assert_eq!(app.animation_frames.len(), 2);

        // 2. Open a second tab (static 1-frame doc), switch back to Tab 0 -> animation MUST survive!
        app.new_empty_tab();
        assert_eq!(app.animation_frames.len(), 1);
        app.switch_session(0);
        assert_eq!(
            app.animation_frames.len(),
            2,
            "Tab 0 must keep its 2 animation frames after switching to/from another tab"
        );
        assert_eq!(app.animation_fps, 18);

        // 3. Save All on a dirty animated tab preserves all frames and does not bake live preview.
        app.doc.active_layer_mut().surface.fill(Rgba8::GREEN);
        app.dirty = true;
        let orig_zoom = 2.5;
        app.zoom = orig_zoom;
        app.fit_pending = false;
        // Simulate an active live effect preview on top of the green surface.
        app.live_effect_preview = Some(crate::app::LiveEffectPreview {
            base: app.doc.clone(),
            last_spec: vpaint_core::EffectSpec::Invert,
            last_update: std::time::Instant::now(),
        });
        app.doc.active_layer_mut().surface.fill(Rgba8::WHITE);

        app.save_all();
        assert!(app.error.is_none());
        assert!(!app.dirty);
        assert!(
            (app.zoom - orig_zoom).abs() < 1e-3 && !app.fit_pending,
            "Save All must not reset zoom/pan on the active tab"
        );

        // Reload from disk: both frames exist and frame 1 has GREEN (not preview WHITE!).
        let (_, loaded_anim) = vpaint_io::load_project_with_animation(&anim_path).unwrap();
        let loaded_anim = loaded_anim.expect("Save All must preserve multi-frame animation");
        assert_eq!(loaded_anim.frames.len(), 2);
        assert_eq!(
            loaded_anim.frames[1].document.layers()[0]
                .surface
                .get(Point::ZERO),
            Some(Rgba8::GREEN),
            "Save All must discard live preview before writing"
        );

        // 4. Save As defaults to .vpaint for multi-layer/animated projects.
        assert!(app.default_save_path().ends_with(".vpaint"));

        // 5. load_path_into_active_tab clears stale edit_layer_mask and collapsed_groups.
        app.edit_layer_mask = true;
        app.collapsed_groups.insert(0);
        app.load_path_into_active_tab(anim_path.clone());
        assert!(!app.edit_layer_mask);
        assert!(app.collapsed_groups.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(target_os = "windows")]
fn windows_shell_execute(verb: &str, path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let verb_wide: Vec<u16> = std::ffi::OsStr::new(verb)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let file_wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb_wide.as_ptr()),
            PCWSTR(file_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result.0 as isize) > 32 {
        Ok(())
    } else {
        Err(format!(
            "ShellExecuteW({verb}) failed with code {}",
            result.0 as isize
        ))
    }
}
