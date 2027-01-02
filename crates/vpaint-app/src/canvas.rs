//! Central canvas: GPU texture, zoom/pan, pointer mapping and tool input.

use eframe::egui;
use vpaint_core::{
    SelectionCombineMode, ShapeStyle, Tool,
    brush::BrushKind,
    geom::{Point, Rect},
};

use crate::app::{CropEditMode, CropHandle, DragState, EditorApp};

fn midpoint(a: egui::Pos2, b: egui::Pos2) -> egui::Pos2 {
    egui::pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)
}

/// Liang–Barsky line clipping against an axis-aligned rectangle.
fn clip_segment_to_rect(
    p0: egui::Pos2,
    p1: egui::Pos2,
    rect: egui::Rect,
) -> Option<(egui::Pos2, egui::Pos2)> {
    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    let mut t0 = 0.0_f32;
    let mut t1 = 1.0_f32;
    let tests = [
        (-dx, p0.x - rect.min.x),
        (dx, rect.max.x - p0.x),
        (-dy, p0.y - rect.min.y),
        (dy, rect.max.y - p0.y),
    ];
    for (p, q) in tests {
        if p.abs() <= 1e-6 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    Some((
        egui::pos2(p0.x + t0 * dx, p0.y + t0 * dy),
        egui::pos2(p0.x + t1 * dx, p0.y + t1 * dy),
    ))
}

fn draw_dashed_segment(
    painter: &egui::Painter,
    p0: egui::Pos2,
    p1: egui::Pos2,
    dash: f32,
    gap: f32,
    stroke: egui::Stroke,
) {
    let clip = painter.clip_rect().expand(stroke.width + 2.0);
    let Some((c0, c1)) = clip_segment_to_rect(p0, p1, clip) else {
        return;
    };
    let delta = c1 - c0;
    let len = delta.length();
    if !len.is_finite() || len <= 0.5 || dash <= 0.0 {
        return;
    }
    let dir = delta / len;
    let step = dash + gap.max(0.0);
    // Preserve dash phase relative to the original p0 so dashes don't swim on pan/zoom.
    let start_offset = (c0 - p0).dot(dir).max(0.0);
    let mut t = -(start_offset % step);
    while t < len {
        let seg_start = t.max(0.0);
        let seg_end = (t + dash).min(len);
        if seg_end > seg_start {
            painter.line_segment([c0 + dir * seg_start, c0 + dir * seg_end], stroke);
        }
        t += step;
    }
}

/// Draws a hollow capsule outline around `screen_pts` (left & right offset rails
/// by `±doc_stroke_width * zoom / 2` plus semicircular end-caps for open paths)
/// when `doc_stroke_width > 2.0`, falling back to a solid polyline matching
/// commit when `doc_stroke_width <= 2.0`.
fn paint_hollow_polyline_preview(
    painter: &egui::Painter,
    screen_pts: &[egui::Pos2],
    doc_stroke_width: f32,
    zoom: f32,
    stroke_color: egui::Color32,
) {
    if !doc_stroke_width.is_finite() || !zoom.is_finite() || zoom <= 0.0 {
        return;
    }
    let mut pts: Vec<egui::Pos2> = Vec::with_capacity(screen_pts.len());
    for &p in screen_pts {
        if pts.last().is_none_or(|prev| prev.distance(p) > 1e-3) {
            pts.push(p);
        }
    }
    if pts.len() < 2 {
        return;
    }
    let screen_width = (doc_stroke_width * zoom).max(1.0);
    if doc_stroke_width <= 2.0 {
        painter.add(egui::Shape::line(
            pts,
            egui::Stroke::new(screen_width, stroke_color),
        ));
        return;
    }

    let border = egui::Stroke::new(1.0_f32, stroke_color);
    let half = screen_width * 0.5;
    let seg_count = pts.len() - 1;
    let mut dirs = Vec::with_capacity(seg_count);
    let mut normals = Vec::with_capacity(seg_count);
    for pair in pts.windows(2) {
        let d = (pair[1] - pair[0]).normalized();
        dirs.push(d);
        normals.push(egui::vec2(-d.y, d.x));
    }

    let is_closed = pts.len() >= 4 && pts[0].distance(*pts.last().unwrap()) < 1e-2;
    let miter_offset = |n_prev: egui::Vec2, n_next: egui::Vec2| -> egui::Vec2 {
        let sum = n_prev + n_next;
        let len = sum.length();
        if len > 1e-4 {
            let avg = sum / len;
            let denom = avg.dot(n_next).clamp(0.5, 1.0);
            avg * (half / denom)
        } else {
            n_next * half
        }
    };

    let mut left_rail = Vec::with_capacity(pts.len());
    let mut right_rail = Vec::with_capacity(pts.len());
    for (k, &pt) in pts.iter().enumerate() {
        let offset = if k == 0 {
            if is_closed {
                miter_offset(*normals.last().unwrap(), normals[0])
            } else {
                normals[0] * half
            }
        } else if k == pts.len() - 1 {
            if is_closed {
                miter_offset(normals[k - 1], normals[0])
            } else {
                normals[k - 1] * half
            }
        } else {
            miter_offset(normals[k - 1], normals[k])
        };
        left_rail.push(pt + offset);
        right_rail.push(pt - offset);
    }

    painter.add(egui::Shape::line(left_rail, border));
    painter.add(egui::Shape::line(right_rail, border));

    if !is_closed {
        const CAP_STEPS: usize = 12;
        let theta_start = dirs[0].y.atan2(dirs[0].x);
        let start_cap: Vec<egui::Pos2> = (0..=CAP_STEPS)
            .map(|i| {
                let t = i as f32 / CAP_STEPS as f32;
                let angle = theta_start + std::f32::consts::FRAC_PI_2 + t * std::f32::consts::PI;
                pts[0] + egui::vec2(angle.cos(), angle.sin()) * half
            })
            .collect();
        painter.add(egui::Shape::line(start_cap, border));

        let end_dir = *dirs.last().unwrap();
        let end_pt = *pts.last().unwrap();
        let theta_end = end_dir.y.atan2(end_dir.x);
        let end_cap: Vec<egui::Pos2> = (0..=CAP_STEPS)
            .map(|i| {
                let t = i as f32 / CAP_STEPS as f32;
                let angle = theta_end - std::f32::consts::FRAC_PI_2 + t * std::f32::consts::PI;
                end_pt + egui::vec2(angle.cos(), angle.sin()) * half
            })
            .collect();
        painter.add(egui::Shape::line(end_cap, border));
    }
}

/// Draws a closed polyline using individual segments (plus round corner dots for
/// wide strokes) so sharp hairpin angles never trigger `epaint`'s unclamped
/// miter-join spike explosion.
fn paint_closed_polyline_safe(
    painter: &egui::Painter,
    points: &[egui::Pos2],
    stroke: egui::Stroke,
) {
    if points.len() < 2 || stroke.width <= 0.0 {
        return;
    }
    for pair in points.windows(2) {
        if pair[0].distance_sq(pair[1]) >= 1e-4 {
            painter.line_segment([pair[0], pair[1]], stroke);
        }
    }
    if points.len() >= 3 {
        let first = points[0];
        let last = points[points.len() - 1];
        if last.distance_sq(first) >= 1e-4 {
            painter.line_segment([last, first], stroke);
        }
    }
    if stroke.width > 2.0 {
        let r = stroke.width * 0.5;
        for &pt in points {
            painter.circle_filled(pt, r, stroke.color);
        }
    }
}

/// Fills a simple (convex or concave) screen-space polygon into a single
/// `egui::epaint::Mesh` via ear-clipping triangulation so concave shapes never
/// exhibit `PathShape` fan glitches or semi-transparent spoke seams.
fn paint_polygon_fill_mesh(
    painter: &egui::Painter,
    screen_pts: &[egui::Pos2],
    fill: egui::Color32,
) {
    let mut pts: Vec<egui::Pos2> = Vec::with_capacity(screen_pts.len());
    for &p in screen_pts {
        if pts.last().is_none_or(|prev| prev.distance(p) > 1e-3) {
            pts.push(p);
        }
    }
    if pts.len() >= 2 && pts[0].distance(*pts.last().unwrap()) <= 1e-3 {
        pts.pop();
    }
    if pts.len() < 3 {
        return;
    }

    let mut signed_area2 = 0.0_f32;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        signed_area2 += a.x * b.y - b.x * a.y;
    }
    if !signed_area2.is_finite() || signed_area2.abs() < 1e-3 {
        return;
    }
    let sign = signed_area2.signum();
    let cross2 = |u: egui::Vec2, v: egui::Vec2| u.x * v.y - u.y * v.x;

    let mut remaining: Vec<usize> = (0..pts.len()).collect();
    let mut indices: Vec<u32> = Vec::with_capacity((pts.len() - 2) * 3);
    while remaining.len() > 3 {
        let m = remaining.len();
        let mut clipped = false;
        for idx in 0..m {
            let prev_i = remaining[(idx + m - 1) % m];
            let curr_i = remaining[idx];
            let next_i = remaining[(idx + 1) % m];
            let a = pts[prev_i];
            let b = pts[curr_i];
            let c = pts[next_i];
            if cross2(b - a, c - b) * sign <= 1e-4 {
                continue;
            }
            let mut has_inside = false;
            for (j, &vi) in remaining.iter().enumerate() {
                if j == (idx + m - 1) % m || j == idx || j == (idx + 1) % m {
                    continue;
                }
                let p = pts[vi];
                if p.distance(a) <= 1e-3 || p.distance(b) <= 1e-3 || p.distance(c) <= 1e-3 {
                    continue;
                }
                if cross2(b - a, p - a) * sign >= -1e-4
                    && cross2(c - b, p - b) * sign >= -1e-4
                    && cross2(a - c, p - c) * sign >= -1e-4
                {
                    has_inside = true;
                    break;
                }
            }
            if !has_inside {
                indices.push(prev_i as u32);
                indices.push(curr_i as u32);
                indices.push(next_i as u32);
                remaining.remove(idx);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break;
        }
    }
    if remaining.len() == 3 {
        indices.push(remaining[0] as u32);
        indices.push(remaining[1] as u32);
        indices.push(remaining[2] as u32);
    }
    if indices.is_empty() {
        return;
    }

    let mut mesh = egui::epaint::Mesh::default();
    mesh.vertices = pts
        .into_iter()
        .map(|pos| egui::epaint::Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color: fill,
        })
        .collect();
    mesh.indices = indices;
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpaint_core::{Document, LiquifyMode, Rgba8, geom::Point};

    fn run_canvas_click(
        app: &mut EditorApp,
        ctx: &egui::Context,
        doc_point: Point,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
    ) {
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0));
        let base_time = ctx.input(|i| i.time) + 0.05;
        // Initial frame so layout/canvas_rect settles.
        let mut init = egui::RawInput {
            screen_rect: Some(screen_rect),
            ..Default::default()
        };
        init.time = Some(base_time);
        let _ = ctx.run(init, |ctx| app.canvas(ctx));

        let pos = app.doc_to_screen(doc_point) + egui::vec2(0.5 * app.zoom, 0.5 * app.zoom);
        let mut move_input = egui::RawInput {
            screen_rect: Some(screen_rect),
            modifiers,
            events: vec![egui::Event::PointerMoved(pos)],
            ..Default::default()
        };
        move_input.time = Some(base_time + 0.05);
        let _ = ctx.run(move_input, |ctx| app.canvas(ctx));

        let mut press_input = egui::RawInput {
            screen_rect: Some(screen_rect),
            modifiers,
            events: vec![egui::Event::PointerButton {
                pos,
                button,
                pressed: true,
                modifiers,
            }],
            ..Default::default()
        };
        press_input.time = Some(base_time + 0.10);
        let _ = ctx.run(press_input, |ctx| app.canvas(ctx));

        let mut release_input = egui::RawInput {
            screen_rect: Some(screen_rect),
            modifiers,
            events: vec![egui::Event::PointerButton {
                pos,
                button,
                pressed: false,
                modifiers,
            }],
            ..Default::default()
        };
        release_input.time = Some(base_time + 0.15);
        let _ = ctx.run(release_input, |ctx| app.canvas(ctx));
    }

    #[test]
    fn brush_cursor_geometry_is_scaled_and_tool_scoped() {
        use crate::settings::EraserMode;
        assert_eq!(brush_cursor_screen_radius(8.0, 2.0), Some(16.0));
        assert_eq!(brush_cursor_screen_radius(0.01, 1.0), Some(0.5));
        assert_eq!(brush_cursor_screen_radius(0.0, 1.0), None);
        assert_eq!(brush_cursor_screen_radius(f32::NAN, 1.0), None);
        assert_eq!(
            tool_brush_cursor_radius(Tool::Brush, EraserMode::Brush, 8.0, 24.0, 1.0),
            Some(8.0)
        );
        assert_eq!(
            tool_brush_cursor_radius(Tool::Eraser, EraserMode::Brush, 8.0, 24.0, 2.0),
            Some(16.0)
        );
        assert!(
            tool_brush_cursor_radius(Tool::Eraser, EraserMode::MagicFlood, 8.0, 24.0, 2.0)
                .is_none()
        );
        assert_eq!(
            tool_brush_cursor_radius(Tool::Sponge, EraserMode::Brush, 8.0, 24.0, 1.5),
            Some(12.0)
        );
        assert_eq!(
            tool_brush_cursor_radius(Tool::BlurBrush, EraserMode::Brush, 8.0, 24.0, 1.0),
            Some(8.0)
        );
        assert_eq!(
            tool_brush_cursor_radius(Tool::Liquify, EraserMode::Brush, 8.0, 24.0, 1.0),
            Some(24.0)
        );
        assert_eq!(
            tool_brush_cursor_radius(Tool::Liquify, EraserMode::Brush, 8.0, 24.0, 2.0),
            Some(48.0)
        );
        assert!(
            tool_brush_cursor_radius(Tool::RectSelect, EraserMode::Brush, 8.0, 24.0, 1.0).is_none()
        );
        assert!(tool_brush_cursor_radius(Tool::Fill, EraserMode::Brush, 8.0, 24.0, 1.0).is_none());
    }

    #[test]
    fn right_click_eyedropper_excludes_path_and_ai_zone() {
        assert!(!tool_allows_right_click_eyedropper(Tool::Path));
        assert!(!tool_allows_right_click_eyedropper(Tool::AiZone));
        assert!(!tool_allows_right_click_eyedropper(Tool::Brush));
        assert!(!tool_allows_right_click_eyedropper(Tool::RectSelect));
        assert!(tool_allows_right_click_eyedropper(Tool::Fill));
        assert!(tool_allows_right_click_eyedropper(Tool::RectangleShape));

        // Verify via headless egui that right-click in Tool::Path and Tool::AiZone
        // does not pick the canvas pixel color.
        let mut doc = Document::new(32, 32);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(10, 200, 30));
        let initial_color = Rgba8::opaque(255, 0, 0);

        for tool in [Tool::Path, Tool::AiZone] {
            let mut app = EditorApp::test_new(doc.clone());
            app.fit_pending = false;
            app.fit_retry_frames = 0;
            app.show_rulers = false;
            app.zoom = 4.0;
            app.offset = egui::vec2(20.0, 20.0);
            app.tool = tool;
            app.color = initial_color;
            let ctx = egui::Context::default();
            run_canvas_click(
                &mut app,
                &ctx,
                Point::new(8, 8),
                egui::PointerButton::Secondary,
                egui::Modifiers::NONE,
            );
            assert_eq!(
                app.color, initial_color,
                "right-click in {tool:?} must not trigger eyedropper"
            );
        }
    }

    #[test]
    fn single_click_paints_for_pencil_filter_and_liquify_twirl() {
        let ctx = egui::Context::default();

        // Pencil single click paints a pixel at the clicked point.
        let mut app = EditorApp::test_new(Document::new(32, 32));
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Pencil;
        app.color = Rgba8::opaque(220, 40, 80);
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(10, 10),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(10, 10)),
            Some(Rgba8::opaque(220, 40, 80))
        );
        assert!(app.pencil_last.is_none());

        // Dodge single click lightens the clicked pixel.
        let mut doc = Document::new(32, 32);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(100, 100, 100));
        let mut app = EditorApp::test_new(doc);
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Dodge;
        app.brush.radius = 6.0;
        app.brush.opacity = 1.0;
        app.brush.flow = 1.0;
        let ctx = egui::Context::default();
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(16, 16),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        let dodged = app
            .doc
            .active_layer()
            .surface
            .get(Point::new(16, 16))
            .unwrap();
        assert!(
            dodged.r > 100,
            "Dodge single-click should lighten pixel: {dodged:?}"
        );
        assert!(app.stroke.is_none());

        // Liquify Twirl single click warps the image; Liquify Push single click does not record undo.
        let mut doc = Document::new(32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let c = if x < 16 {
                    Rgba8::opaque(255, 0, 0)
                } else {
                    Rgba8::opaque(0, 0, 255)
                };
                doc.active_layer_mut().surface.set(Point::new(x, y), c);
            }
        }
        let mut app_push = EditorApp::test_new(doc.clone());
        app_push.fit_pending = false;
        app_push.fit_retry_frames = 0;
        app_push.show_rulers = false;
        app_push.zoom = 4.0;
        app_push.offset = egui::vec2(20.0, 20.0);
        app_push.tool = Tool::Liquify;
        app_push.liquify_mode = LiquifyMode::Push;
        let ctx = egui::Context::default();
        run_canvas_click(
            &mut app_push,
            &ctx,
            Point::new(16, 16),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(
            !app_push.history.can_undo(),
            "Liquify Push single-click should not record an empty undo entry"
        );

        let mut app_twirl = EditorApp::test_new(doc);
        app_twirl.fit_pending = false;
        app_twirl.fit_retry_frames = 0;
        app_twirl.show_rulers = false;
        app_twirl.zoom = 4.0;
        app_twirl.offset = egui::vec2(20.0, 20.0);
        app_twirl.tool = Tool::Liquify;
        app_twirl.liquify_mode = LiquifyMode::Twirl;
        app_twirl.liquify_options.radius = 10.0;
        app_twirl.liquify_options.strength = 0.8;
        let before = app_twirl.doc.active_layer().surface.clone();
        let ctx = egui::Context::default();
        run_canvas_click(
            &mut app_twirl,
            &ctx,
            Point::new(16, 16),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(app_twirl.history.can_undo());
        assert_ne!(
            app_twirl.doc.active_layer().surface.as_bytes(),
            before.as_bytes(),
            "Liquify Twirl single-click should warp pixels"
        );
        assert!(app_twirl.stroke.is_none());
    }

    #[test]
    fn paste_transform_commits_on_click_outside_only() {
        let mut doc = Document::new(64, 64);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(40, 80, 120));
        let mut app = EditorApp::test_new(doc);
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 2.0;
        app.offset = egui::vec2(20.0, 20.0);

        // Create a small floating transform at (8..24, 8..24).
        let sel = vpaint_core::Selection::rectangle(
            64,
            64,
            vpaint_core::geom::Rect::from_points(Point::new(8, 8), Point::new(24, 24)),
        );
        app.doc.set_selection(Some(sel));
        assert!(app.start_selection_transform());
        assert!(app.paste_transform.is_some());

        let ctx = egui::Context::default();
        // Clicking inside the transform frame must NOT commit.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(16, 16),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(
            app.paste_transform.is_some(),
            "clicking inside the transform frame must keep it active"
        );

        // Clicking outside the transform frame and handles MUST commit.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(56, 56),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(
            app.paste_transform.is_none(),
            "clicking outside the transform frame must commit it"
        );
    }

    fn run_canvas_drag(
        app: &mut EditorApp,
        ctx: &egui::Context,
        from_doc: Point,
        to_doc: Point,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
        hold_space: bool,
    ) {
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0));
        let base_time = ctx.input(|i| i.time) + 0.05;
        let mut init = egui::RawInput {
            screen_rect: Some(screen_rect),
            ..Default::default()
        };
        init.time = Some(base_time);
        let _ = ctx.run(init, |ctx| app.canvas(ctx));

        let pos_from = app.doc_to_screen(from_doc) + egui::vec2(0.5 * app.zoom, 0.5 * app.zoom);
        let pos_to = app.doc_to_screen(to_doc) + egui::vec2(0.5 * app.zoom, 0.5 * app.zoom);
        let pos_mid = midpoint(pos_from, pos_to);

        let mut start_events = Vec::new();
        if hold_space {
            start_events.push(egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
        }
        start_events.push(egui::Event::PointerMoved(pos_from));
        let mut move_in = egui::RawInput {
            screen_rect: Some(screen_rect),
            modifiers,
            events: start_events,
            ..Default::default()
        };
        move_in.time = Some(base_time + 0.05);
        let _ = ctx.run(move_in, |ctx| app.canvas(ctx));

        let mut press_in = egui::RawInput {
            screen_rect: Some(screen_rect),
            modifiers,
            events: vec![egui::Event::PointerButton {
                pos: pos_from,
                button,
                pressed: true,
                modifiers,
            }],
            ..Default::default()
        };
        press_in.time = Some(base_time + 0.10);
        let _ = ctx.run(press_in, |ctx| app.canvas(ctx));

        let mut drag_mid = egui::RawInput {
            screen_rect: Some(screen_rect),
            modifiers,
            events: vec![egui::Event::PointerMoved(pos_mid)],
            ..Default::default()
        };
        drag_mid.time = Some(base_time + 0.15);
        let _ = ctx.run(drag_mid, |ctx| app.canvas(ctx));

        let mut drag_end = egui::RawInput {
            screen_rect: Some(screen_rect),
            modifiers,
            events: vec![egui::Event::PointerMoved(pos_to)],
            ..Default::default()
        };
        drag_end.time = Some(base_time + 0.20);
        let _ = ctx.run(drag_end, |ctx| app.canvas(ctx));

        let mut release_events = vec![egui::Event::PointerButton {
            pos: pos_to,
            button,
            pressed: false,
            modifiers,
        }];
        if hold_space {
            release_events.push(egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            });
        }
        let mut release_in = egui::RawInput {
            screen_rect: Some(screen_rect),
            modifiers,
            events: release_events,
            ..Default::default()
        };
        release_in.time = Some(base_time + 0.25);
        let _ = ctx.run(release_in, |ctx| app.canvas(ctx));
    }

    fn warm_up_canvas(app: &mut EditorApp, ctx: &egui::Context, zoom: f32, offset: egui::Vec2) {
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0));
        let mut init = egui::RawInput {
            screen_rect: Some(screen_rect),
            ..Default::default()
        };
        init.time = Some(ctx.input(|i| i.time) + 0.05);
        let _ = ctx.run(init, |ctx| app.canvas(ctx));
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = zoom;
        app.offset = offset;
    }

    #[test]
    fn spacebar_hold_pan_moves_offset_without_painting() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        let ctx = egui::Context::default();
        warm_up_canvas(&mut app, &ctx, 2.0, egui::vec2(20.0, 20.0));
        app.tool = Tool::Brush;
        app.color = Rgba8::opaque(255, 0, 0);
        let before_bytes = app.doc.active_layer().surface.as_bytes().to_vec();
        let before_offset = app.offset;

        run_canvas_drag(
            &mut app,
            &ctx,
            Point::new(10, 10),
            Point::new(30, 25),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            true,
        );

        let delta = app.offset - before_offset;
        assert!(
            delta.x > 20.0 && delta.y > 15.0,
            "spacebar-hold drag must pan offset positively: before={before_offset:?}, after={:?}",
            app.offset
        );
        assert_eq!(
            app.doc.active_layer().surface.as_bytes(),
            before_bytes.as_slice(),
            "spacebar-hold pan must not paint on the active layer"
        );
        assert!(!app.history.can_undo());
    }

    #[test]
    fn marquee_zoom_updates_zoom_and_clicks_still_step() {
        let mut app = EditorApp::test_new(Document::new(200, 200));
        let ctx = egui::Context::default();
        warm_up_canvas(&mut app, &ctx, 1.0, egui::vec2(50.0, 50.0));
        app.tool = Tool::Zoom;

        // Primary click zooms in 1.25×.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(50, 50),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(
            (app.zoom - 1.25).abs() < 1e-3,
            "primary click should zoom in 1.25×, got {}",
            app.zoom
        );

        // Secondary click zooms out 0.8× (back to 1.0).
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(50, 50),
            egui::PointerButton::Secondary,
            egui::Modifiers::NONE,
        );
        assert!(
            (app.zoom - 1.0).abs() < 1e-3,
            "secondary click should zoom out 0.8×, got {}",
            app.zoom
        );

        // Primary drag over a 40×40 doc region zooms cleanly to fit inside 400×400 canvas.
        let zoom_before = app.zoom;
        run_canvas_drag(
            &mut app,
            &ctx,
            Point::new(20, 20),
            Point::new(60, 60),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            false,
        );
        assert!(
            app.zoom > zoom_before * 4.0,
            "marquee zoom should zoom in to fit the dragged rect, got {}",
            app.zoom
        );
        assert!(app.drag.is_none());
    }

    #[test]
    fn interactive_crop_sets_pending_crop_and_applies_explicitly() {
        let mut app = EditorApp::test_new(Document::new(100, 80));
        let ctx = egui::Context::default();
        warm_up_canvas(&mut app, &ctx, 2.0, egui::vec2(20.0, 20.0));
        app.tool = Tool::Crop;
        app.crop_aspect = crate::settings::CropAspect::Free;

        run_canvas_drag(
            &mut app,
            &ctx,
            Point::new(10, 10),
            Point::new(60, 50),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            false,
        );

        // Drag release must NOT immediately crop the document; it sets pending_crop.
        assert_eq!((app.doc.width(), app.doc.height()), (100, 80));
        let pending = app
            .pending_crop
            .expect("crop drag release must set pending_crop");
        assert_eq!(pending, Rect::new(10, 10, 50, 40));

        // Dragging inside pending_crop moves it without resizing.
        run_canvas_drag(
            &mut app,
            &ctx,
            Point::new(35, 30),
            Point::new(45, 35),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            false,
        );
        let moved = app.pending_crop.expect("pending_crop should stay active");
        assert_eq!((moved.width, moved.height), (50, 40));
        assert!(moved.x > 10 && moved.y > 10);

        // Applying pending crop resizes the document to the pending crop dimensions.
        app.apply_pending_crop();
        assert!(app.pending_crop.is_none());
        assert_eq!(
            (app.doc.width(), app.doc.height()),
            (moved.width, moved.height)
        );
        assert!(app.history.can_undo());
    }

    #[test]
    fn eyedropper_right_click_sets_secondary_and_drag_updates_primary() {
        let mut doc = Document::new(32, 32);
        let left_color = Rgba8::opaque(20, 180, 40);
        let right_color = Rgba8::opaque(40, 60, 230);
        for y in 0..32 {
            for x in 0..32 {
                let c = if x < 16 { left_color } else { right_color };
                doc.active_layer_mut().surface.set(Point::new(x, y), c);
            }
        }
        let mut app = EditorApp::test_new(doc);
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Eyedropper;
        app.color = Rgba8::opaque(1, 1, 1);
        app.color2 = Rgba8::opaque(2, 2, 2);

        let ctx = egui::Context::default();
        assert!(!tool_allows_right_click_eyedropper(Tool::Eyedropper));

        // Right-click picks into color2 without touching color.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(24, 16),
            egui::PointerButton::Secondary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.color2, right_color);
        assert_eq!(app.color, Rgba8::opaque(1, 1, 1));

        // Primary drag across from left_color to right_color live-updates primary color to end pixel.
        run_canvas_drag(
            &mut app,
            &ctx,
            Point::new(4, 16),
            Point::new(24, 16),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            false,
        );
        assert_eq!(app.color, right_color);
    }

    #[test]
    fn shape_drag_with_shift_constrains_to_square() {
        let mut app = EditorApp::test_new(Document::new(100, 100));
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 2.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::RectangleShape;
        app.shape_style = ShapeStyle::FilledAndOutline;
        app.color = Rgba8::opaque(200, 40, 40);
        app.color2 = Rgba8::opaque(20, 20, 220);

        let ctx = egui::Context::default();
        run_canvas_drag(
            &mut app,
            &ctx,
            Point::new(10, 10),
            Point::new(50, 25),
            egui::PointerButton::Primary,
            egui::Modifiers::SHIFT,
            false,
        );

        let floating = app
            .floating_shape
            .as_ref()
            .expect("shape drag should create floating shape");
        let rect = Rect::from_points(floating.start, floating.current);
        assert_eq!(
            rect.width, rect.height,
            "Shift-constrained rectangle must be square, got {rect:?}"
        );
    }

    #[test]
    fn gradient_drag_live_previews_and_commits_one_undo_step() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 2.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Gradient;
        app.color = Rgba8::opaque(255, 0, 0);
        app.color2 = Rgba8::opaque(0, 0, 255);

        let ctx = egui::Context::default();
        let before = app.doc.active_layer().surface.as_bytes().to_vec();
        run_canvas_drag(
            &mut app,
            &ctx,
            Point::new(4, 32),
            Point::new(60, 36),
            egui::PointerButton::Primary,
            egui::Modifiers::SHIFT,
            false,
        );

        assert!(app.live_effect_preview.is_none());
        assert!(app.history.can_undo());
        assert_ne!(app.doc.active_layer().surface.as_bytes(), before.as_slice());
        // Undoing once restores the clean pre-drag canvas.
        app.undo();
        assert_eq!(app.doc.active_layer().surface.as_bytes(), before.as_slice());
    }

    #[test]
    fn polygonal_lasso_click_add_right_click_undo_without_eyedropper_and_click_first_closes() {
        let mut doc = Document::new(64, 64);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(10, 220, 40));
        let initial_color = Rgba8::opaque(255, 0, 0);

        let mut app = EditorApp::test_new(doc);
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::LassoSelect;
        app.lasso_mode = crate::settings::LassoMode::Polygonal;
        app.color = initial_color;
        let ctx = egui::Context::default();

        // Click 3 points to start polygon.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(10, 10),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(50, 10),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(50, 50),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.poly_lasso_points.len(), 3);

        // Right-click removes last vertex and does NOT trigger eyedropper.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(30, 30),
            egui::PointerButton::Secondary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.poly_lasso_points.len(), 2);
        assert_eq!(
            app.color, initial_color,
            "right-click in polygonal lasso must not pick canvas color"
        );

        // Re-add third vertex, then click on vertex 0 (within 8 screen px) to close.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(30, 50),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.poly_lasso_points.len(), 3);
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(10, 10),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(app.poly_lasso_points.is_empty());
        let sel = app
            .doc
            .selection()
            .expect("clicking first vertex with >= 3 points must close selection");
        assert!(
            sel.coverage(Point::new(30, 25)) > 0,
            "triangle interior should be selected"
        );
    }

    #[test]
    fn magic_eraser_click_erases_pixels_and_hides_brush_cursor() {
        let mut doc = Document::new(32, 32);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(200, 100, 50));
        let mut app = EditorApp::test_new(doc);
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Eraser;
        app.eraser_mode = crate::settings::EraserMode::MagicFlood;
        app.magic_eraser_tolerance = 10;

        assert!(
            tool_brush_cursor_radius(app.tool, app.eraser_mode, app.brush.radius, 24.0, app.zoom)
                .is_none(),
            "Magic Eraser must not show brush cursor circle"
        );

        let ctx = egui::Context::default();
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(12, 12),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(app.stroke.is_none());
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(12, 12))
                .unwrap()
                .a,
            0,
            "Magic Eraser click must erase matching pixels to transparent"
        );
        assert_eq!(
            app.doc
                .active_layer()
                .surface
                .get(Point::new(28, 28))
                .unwrap()
                .a,
            0,
            "contiguous uniform fill should be fully erased"
        );
    }

    #[test]
    fn sponge_single_click_and_drag_desaturate_and_saturate() {
        let mut doc = Document::new(48, 48);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(220, 80, 80));

        // Desaturate via single click reduces chroma (r - g).
        let mut app = EditorApp::test_new(doc.clone());
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Sponge;
        app.sponge_mode = vpaint_core::SpongeMode::Desaturate;
        app.sponge_strength = 0.8;
        app.brush.radius = 8.0;
        app.brush.opacity = 1.0;
        app.brush.flow = 1.0;
        let ctx = egui::Context::default();
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(24, 24),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        let p = app
            .doc
            .active_layer()
            .surface
            .get(Point::new(24, 24))
            .unwrap();
        let orig_spread = 220i32 - 80;
        let after_spread = i32::from(p.r) - i32::from(p.g);
        assert!(
            after_spread < orig_spread,
            "Sponge desaturate single-click must reduce saturation: {p:?}"
        );

        // Saturate via drag increases chroma (r - g).
        let mut doc2 = Document::new(48, 48);
        doc2.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(160, 110, 110));
        let mut app2 = EditorApp::test_new(doc2);
        app2.fit_pending = false;
        app2.fit_retry_frames = 0;
        app2.show_rulers = false;
        app2.zoom = 4.0;
        app2.offset = egui::vec2(20.0, 20.0);
        app2.tool = Tool::Sponge;
        app2.sponge_mode = vpaint_core::SpongeMode::Saturate;
        app2.sponge_strength = 0.8;
        app2.brush.radius = 8.0;
        app2.brush.opacity = 1.0;
        app2.brush.flow = 1.0;
        let ctx2 = egui::Context::default();
        run_canvas_drag(
            &mut app2,
            &ctx2,
            Point::new(16, 24),
            Point::new(32, 24),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            false,
        );
        let p2 = app2
            .doc
            .active_layer()
            .surface
            .get(Point::new(24, 24))
            .unwrap();
        assert!(
            i32::from(p2.r) - i32::from(p2.g) > 50,
            "Sponge saturate drag must increase saturation: {p2:?}"
        );
    }

    #[test]
    fn polygon_shape_drag_creates_floating_shape() {
        let mut app = EditorApp::test_new(Document::new(100, 100));
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 2.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::PolygonShape;
        app.polygon_sides = 5;
        app.polygon_inner_ratio = 0.45;
        app.shape_style = ShapeStyle::FilledAndOutline;
        app.color = Rgba8::opaque(240, 180, 40);
        app.color2 = Rgba8::opaque(40, 40, 40);

        let ctx = egui::Context::default();
        run_canvas_drag(
            &mut app,
            &ctx,
            Point::new(15, 15),
            Point::new(75, 45),
            egui::PointerButton::Primary,
            egui::Modifiers::SHIFT,
            false,
        );

        let floating = app
            .floating_shape
            .as_ref()
            .expect("PolygonShape drag should create a floating shape");
        assert_eq!(floating.tool, Tool::PolygonShape);
        let rect = Rect::from_points(floating.start, floating.current);
        assert_eq!(
            rect.width, rect.height,
            "Shift-constrained PolygonShape must have square bounding box: {rect:?}"
        );
    }

    #[test]
    fn spot_healing_click_heals_without_alt_source_and_symmetry_axis_only_moves_with_alt_drag() {
        // Spot healing heals immediately on click without Alt+click source.
        let mut doc = Document::new(48, 48);
        doc.active_layer_mut()
            .surface
            .fill(Rgba8::opaque(180, 180, 180));
        doc.active_layer_mut()
            .surface
            .set(Point::new(24, 24), Rgba8::opaque(0, 0, 0));
        let mut app = EditorApp::test_new(doc);
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Healing;
        app.healing_mode = crate::settings::HealingMode::Spot;
        app.clone_source_anchor = None;
        app.brush.radius = 5.0;
        app.brush.opacity = 1.0;
        app.brush.flow = 1.0;
        let ctx = egui::Context::default();
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(24, 24),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        let healed = app
            .doc
            .active_layer()
            .surface
            .get(Point::new(24, 24))
            .unwrap();
        assert!(
            healed.r > 20,
            "Spot Healing single-click must repair blemish without Alt+click source: {healed:?}"
        );

        // Symmetry axis: normal drag across center paints without moving axis;
        // Alt+drag from center handle moves axis without painting.
        let mut sym_app = EditorApp::test_new(Document::new(60, 60));
        sym_app.fit_pending = false;
        sym_app.fit_retry_frames = 0;
        sym_app.show_rulers = false;
        sym_app.zoom = 4.0;
        sym_app.offset = egui::vec2(20.0, 20.0);
        sym_app.tool = Tool::Brush;
        sym_app.symmetry_mode = vpaint_core::SymmetryMode::Vertical;
        sym_app.color = Rgba8::opaque(255, 0, 0);
        assert_eq!(sym_app.effective_symmetry_axis(), Point::new(30, 30));

        let ctx_sym = egui::Context::default();
        // Normal drag right across the center marker paints and leaves symmetry_axis untouched.
        run_canvas_drag(
            &mut sym_app,
            &ctx_sym,
            Point::new(30, 30),
            Point::new(45, 30),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            false,
        );
        assert!(
            sym_app.symmetry_axis.is_none(),
            "normal painting drag across center must never grab/move symmetry axis"
        );
        let before_alt_drag = sym_app.doc.active_layer().surface.as_bytes().to_vec();

        // Alt+drag starting at the axis center handle moves the axis without painting.
        run_canvas_drag(
            &mut sym_app,
            &ctx_sym,
            Point::new(30, 30),
            Point::new(15, 20),
            egui::PointerButton::Primary,
            egui::Modifiers::ALT,
            false,
        );
        assert_eq!(
            sym_app.effective_symmetry_axis(),
            Point::new(15, 20),
            "Alt+drag from center handle must move symmetry axis"
        );
        assert_eq!(
            sym_app.doc.active_layer().surface.as_bytes(),
            before_alt_drag.as_slice(),
            "Alt+dragging symmetry axis must not paint on the canvas"
        );
    }

    #[test]
    fn ai_zone_badge_stays_clear_of_rulers_when_enabled() {
        let canvas_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
        let zone_screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(120.0, 120.0));
        let clip = canvas_rect;

        let with_rulers = ai_zone_badge_origin(zone_screen, canvas_rect, clip, 80.0, 18.0, true);
        assert!(
            with_rulers.x >= canvas_rect.min.x + crate::app::RULER_THICKNESS,
            "AI Zone badge x ({}) must stay clear of left ruler ({})",
            with_rulers.x,
            crate::app::RULER_THICKNESS
        );
        assert!(
            with_rulers.y >= canvas_rect.min.y + crate::app::RULER_THICKNESS,
            "AI Zone badge y ({}) must stay clear of top ruler ({})",
            with_rulers.y,
            crate::app::RULER_THICKNESS
        );

        let without_rulers =
            ai_zone_badge_origin(zone_screen, canvas_rect, clip, 80.0, 18.0, false);
        assert!(without_rulers.x < crate::app::RULER_THICKNESS);
        assert!(without_rulers.y < crate::app::RULER_THICKNESS);
    }

    #[test]
    fn path_canvas_snaps_clicks_tracks_cursor_and_renders_previews() {
        let ctx = egui::Context::default();
        let mut app = EditorApp::test_new(Document::new(80, 80));
        app.fit_pending = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Path;
        app.path_angle_mode = vpaint_core::PathAngleMode::Orthogonal;
        app.path_line_mode = vpaint_core::PathLineMode::Smooth;
        app.path_style = ShapeStyle::Outline;
        app.path_stroke_width = 10.0;
        app.path_arrowhead = vpaint_core::ArrowheadStyle::Both;
        app.path_text = "Arc".to_owned();

        // First click places anchor at (20, 20).
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(20, 20),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.path_points, vec![Point::new(20, 20)]);

        // Second click at off-axis (50, 32) snaps orthogonally to y == 20.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(50, 32),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.path_points.len(), 2);
        assert_eq!(
            app.path_points[1].y, 20,
            "Orthogonal mode must snap second path point horizontally"
        );
        assert!(app.path_points[1].x > 40);

        // Render all path preview styles (including text-only guide and closed curve) + CurveShape Outline.
        app.add_path_point(Point::new(60, 60));
        app.path_cursor = Some(Point::new(30, 65));
        for style in ShapeStyle::ALL {
            app.path_style = style;
            for draw_stroke in [true, false] {
                app.path_draw_stroke = draw_stroke;
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(200.0, 200.0),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            app.draw_path(ui.painter());
                        });
                    },
                );
            }
        }
    }

    #[test]
    fn freeform_hover_cursor_right_click_undo_and_click_first_closes() {
        let mut app = EditorApp::test_new(Document::new(80, 80));
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 2.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::FreeformShape;
        app.freeform_line_mode = vpaint_core::PathLineMode::Smooth;
        app.freeform_angle_mode = vpaint_core::PathAngleMode::Orthogonal;
        app.shape_style = ShapeStyle::Filled;
        let ctx = egui::Context::default();
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0));

        // Click first point at (10, 10).
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(10, 10),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.freeform_points, vec![Point::new(10, 10)]);

        // Hover at (40, 16) without clicking: freeform_cursor must update and snap orthogonally to y == 10.
        let hover_pos = app.doc_to_screen(Point::new(40, 16)) + egui::vec2(1.0, 1.0);
        let t = ctx.input(|i| i.time) + 0.05;
        let mut hover_input = egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![egui::Event::PointerMoved(hover_pos)],
            ..Default::default()
        };
        hover_input.time = Some(t);
        let _ = ctx.run(hover_input, |ctx| app.canvas(ctx));
        let hovered = app
            .freeform_cursor
            .expect("hover must update freeform_cursor");
        assert_eq!(
            hovered.y, 10,
            "Orthogonal mode must snap freeform_cursor horizontally"
        );
        assert!(
            hovered.x >= 40,
            "Orthogonal mode must preserve segment length along x, got {hovered:?}"
        );

        // Add second, third, and fourth points (switch back to Free for arbitrary triangle).
        app.freeform_angle_mode = vpaint_core::PathAngleMode::Free;
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(50, 10),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(50, 50),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(20, 50),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.freeform_points.len(), 4);

        // Right-click undoes the last point.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(30, 30),
            egui::PointerButton::Secondary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.freeform_points.len(), 3);

        // Clicking vertex 0 closes the freeform shape into a floating shape.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(10, 10),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(
            app.freeform_points.is_empty(),
            "clicking vertex 0 with >= 3 points must close FreeformShape"
        );
        assert!(
            app.paste_transform.is_some(),
            "closed FreeformShape must create floating shape preview"
        );
    }

    #[test]
    fn brush_right_single_click_and_pencil_secondary_paint_color2() {
        let primary = Rgba8::opaque(255, 0, 0);
        let secondary = Rgba8::opaque(0, 180, 255);

        // 1. Brush right single-click paints color2.
        let mut app = EditorApp::test_new(Document::new(40, 40));
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::Brush;
        app.brush.radius = 4.0;
        app.brush.hardness = 1.0;
        app.brush.opacity = 1.0;
        app.brush.flow = 1.0;
        app.color = primary;
        app.color2 = secondary;
        let ctx = egui::Context::default();
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(15, 15),
            egui::PointerButton::Secondary,
            egui::Modifiers::NONE,
        );
        assert_eq!(
            app.doc.active_layer().surface.get(Point::new(15, 15)),
            Some(secondary),
            "Brush right single-click must paint secondary color"
        );
        assert_eq!(
            app.color, primary,
            "Brush right single-click must not change primary color"
        );

        // 2. Pencil right single-click paints color2 at pencil_size.
        let mut pencil_app = EditorApp::test_new(Document::new(40, 40));
        pencil_app.fit_pending = false;
        pencil_app.fit_retry_frames = 0;
        pencil_app.show_rulers = false;
        pencil_app.zoom = 4.0;
        pencil_app.offset = egui::vec2(20.0, 20.0);
        pencil_app.tool = Tool::Pencil;
        pencil_app.pencil_size = 5;
        pencil_app.color = primary;
        pencil_app.color2 = secondary;
        let ctx2 = egui::Context::default();
        run_canvas_click(
            &mut pencil_app,
            &ctx2,
            Point::new(20, 20),
            egui::PointerButton::Secondary,
            egui::Modifiers::NONE,
        );
        assert_eq!(
            pencil_app
                .doc
                .active_layer()
                .surface
                .get(Point::new(20, 20)),
            Some(secondary),
            "Pencil right single-click must paint center pixel with color2"
        );
        assert_eq!(
            pencil_app
                .doc
                .active_layer()
                .surface
                .get(Point::new(21, 20)),
            Some(secondary),
            "Pencil right single-click with pencil_size=5 must paint neighboring pixel"
        );

        // 3. Pencil right-drag paints a stroke in color2.
        run_canvas_drag(
            &mut pencil_app,
            &ctx2,
            Point::new(5, 5),
            Point::new(15, 5),
            egui::PointerButton::Secondary,
            egui::Modifiers::NONE,
            false,
        );
        assert_eq!(
            pencil_app.doc.active_layer().surface.get(Point::new(12, 5)),
            Some(secondary),
            "Pencil secondary drag must paint stroke in color2"
        );
    }

    #[test]
    fn ai_zone_polygonal_lasso_click_add_undo_and_close_first_point() {
        let mut app = EditorApp::test_new(Document::new(64, 64));
        app.fit_pending = false;
        app.fit_retry_frames = 0;
        app.show_rulers = false;
        app.zoom = 4.0;
        app.offset = egui::vec2(20.0, 20.0);
        app.tool = Tool::AiZone;
        app.ai_zone_shape = crate::app::AiZoneShape::Lasso;
        app.ai_zone_lasso_mode = crate::settings::LassoMode::Polygonal;
        let ctx = egui::Context::default();

        for pt in [
            Point::new(10, 10),
            Point::new(40, 10),
            Point::new(40, 40),
            Point::new(10, 40),
        ] {
            run_canvas_click(
                &mut app,
                &ctx,
                pt,
                egui::PointerButton::Primary,
                egui::Modifiers::NONE,
            );
        }
        assert_eq!(app.ai_zone_poly_points.len(), 4);

        // Right-click undoes the last point.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(25, 25),
            egui::PointerButton::Secondary,
            egui::Modifiers::NONE,
        );
        assert_eq!(app.ai_zone_poly_points.len(), 3);

        // Clicking vertex 0 closes the polygon into self.ai_zone.
        run_canvas_click(
            &mut app,
            &ctx,
            Point::new(10, 10),
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
        );
        assert!(app.ai_zone_poly_points.is_empty());
        let zone = app
            .ai_zone
            .as_ref()
            .expect("closing AI Zone polygonal lasso must populate ai_zone");
        assert!(
            zone.coverage(Point::new(30, 20)) > 0,
            "interior of triangle (10,10)-(40,10)-(40,40) must be inside ai_zone"
        );
        assert_eq!(
            zone.coverage(Point::new(5, 5)),
            0,
            "outside of triangle must not be inside ai_zone"
        );
    }

    #[test]
    fn paint_hollow_polyline_preview_respects_doc_width_at_high_zoom() {
        let ctx = egui::Context::default();
        let pts = [egui::pos2(20.0, 20.0), egui::pos2(120.0, 20.0)];

        let count_paths = |doc_width: f32, zoom: f32| -> usize {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(200.0, 100.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        paint_hollow_polyline_preview(
                            ui.painter(),
                            &pts,
                            doc_width,
                            zoom,
                            egui::Color32::WHITE,
                        );
                    });
                },
            );
            output
                .shapes
                .iter()
                .filter(|clipped| matches!(clipped.shape, egui::Shape::Path(_)))
                .count()
        };

        // At zoom == 4.0, doc_stroke_width == 2.0 has screen_width == 8.0 (> 2.5),
        // yet must still render a single solid polyline to match commit.
        assert_eq!(
            count_paths(2.0, 4.0),
            1,
            "doc_stroke_width <= 2.0 must emit a single solid polyline even at zoom == 4.0"
        );
        // With doc_stroke_width == 6.0 (> 2.0), it must emit 4 paths (2 rails + 2 caps).
        assert_eq!(
            count_paths(6.0, 1.0),
            4,
            "doc_stroke_width > 2.0 must emit hollow capsule rails and end-caps"
        );
    }
}

fn ai_zone_badge_origin(
    zone_screen: egui::Rect,
    canvas_rect: egui::Rect,
    clip: egui::Rect,
    total_w: f32,
    close_size: f32,
    show_rulers: bool,
) -> egui::Pos2 {
    let mut anchor = clip;
    if show_rulers {
        anchor.min.x = anchor
            .min
            .x
            .max(canvas_rect.min.x + crate::app::RULER_THICKNESS);
        anchor.min.y = anchor
            .min
            .y
            .max(canvas_rect.min.y + crate::app::RULER_THICKNESS);
    }
    egui::pos2(
        zone_screen.min.x.clamp(
            anchor.min.x + 2.0,
            (anchor.max.x - total_w - 4.0).max(anchor.min.x + 2.0),
        ),
        (zone_screen.min.y - close_size - 4.0).max(anchor.min.y + 4.0),
    )
}

fn brush_cursor_screen_radius(radius: f32, zoom: f32) -> Option<f32> {
    if radius.is_finite() && zoom.is_finite() && radius > 0.0 && zoom > 0.0 {
        Some((radius * zoom).max(0.5))
    } else {
        None
    }
}

fn tool_brush_cursor_radius(
    tool: Tool,
    eraser_mode: crate::settings::EraserMode,
    brush_radius: f32,
    liquify_radius: f32,
    zoom: f32,
) -> Option<f32> {
    match tool {
        Tool::Eraser if eraser_mode == crate::settings::EraserMode::MagicFlood => None,
        Tool::Brush
        | Tool::Eraser
        | Tool::Smudge
        | Tool::BlurBrush
        | Tool::SharpenBrush
        | Tool::Dodge
        | Tool::Burn
        | Tool::Sponge
        | Tool::Healing
        | Tool::CloneStamp
        | Tool::Recolor => brush_cursor_screen_radius(brush_radius, zoom),
        Tool::Liquify => brush_cursor_screen_radius(liquify_radius, zoom),
        _ => None,
    }
}

fn tool_allows_right_click_eyedropper(tool: Tool) -> bool {
    !tool.is_selection()
        && !matches!(
            tool,
            Tool::Brush
                | Tool::Eraser
                | Tool::MagicWand
                | Tool::SmartSelect
                | Tool::CloneStamp
                | Tool::Recolor
                | Tool::Pencil
                | Tool::FreeformShape
                | Tool::Eyedropper
                | Tool::Zoom
                | Tool::Pan
                | Tool::MoveSelection
                | Tool::Path
                | Tool::AiZone
        )
}

fn crop_doc_point(point: Point, width: u32, height: u32) -> Point {
    Point::new(
        point.x.clamp(0, width as i32),
        point.y.clamp(0, height as i32),
    )
}

fn crop_handle_positions(crop_screen: egui::Rect) -> [(CropHandle, egui::Pos2); 8] {
    let cx = crop_screen.center().x;
    let cy = crop_screen.center().y;
    [
        (CropHandle::TopLeft, crop_screen.left_top()),
        (CropHandle::TopRight, crop_screen.right_top()),
        (CropHandle::BottomRight, crop_screen.right_bottom()),
        (CropHandle::BottomLeft, crop_screen.left_bottom()),
        (CropHandle::Top, egui::pos2(cx, crop_screen.top())),
        (CropHandle::Right, egui::pos2(crop_screen.right(), cy)),
        (CropHandle::Bottom, egui::pos2(cx, crop_screen.bottom())),
        (CropHandle::Left, egui::pos2(crop_screen.left(), cy)),
    ]
}

fn hit_test_crop(crop_screen: egui::Rect, pointer: egui::Pos2) -> Option<CropEditMode> {
    const HANDLE_HIT_RADIUS: f32 = 10.0;
    for (handle, pos) in crop_handle_positions(crop_screen) {
        if pointer.distance(pos) <= HANDLE_HIT_RADIUS {
            return Some(CropEditMode::Handle(handle));
        }
    }
    if crop_screen.contains(pointer) {
        return Some(CropEditMode::Move);
    }
    None
}

fn crop_edit_cursor(mode: CropEditMode, dragging: bool) -> egui::CursorIcon {
    match mode {
        CropEditMode::Move => {
            if dragging {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Move
            }
        }
        CropEditMode::Handle(CropHandle::TopLeft | CropHandle::BottomRight) => {
            egui::CursorIcon::ResizeNwSe
        }
        CropEditMode::Handle(CropHandle::TopRight | CropHandle::BottomLeft) => {
            egui::CursorIcon::ResizeNeSw
        }
        CropEditMode::Handle(CropHandle::Top | CropHandle::Bottom) => {
            egui::CursorIcon::ResizeVertical
        }
        CropEditMode::Handle(CropHandle::Left | CropHandle::Right) => {
            egui::CursorIcon::ResizeHorizontal
        }
    }
}

fn resize_or_move_crop_rect(
    initial: Rect,
    mode: CropEditMode,
    start_doc: Point,
    cursor: Point,
    aspect: crate::settings::CropAspect,
    doc_w: u32,
    doc_h: u32,
) -> Rect {
    let max_x = doc_w as i32;
    let max_y = doc_h as i32;
    if max_x <= 0 || max_y <= 0 {
        return initial;
    }
    let cursor = crop_doc_point(cursor, doc_w, doc_h);
    match mode {
        CropEditMode::Move => {
            let dx = cursor.x - start_doc.x;
            let dy = cursor.y - start_doc.y;
            let limit_x = (max_x - initial.width as i32).max(0);
            let limit_y = (max_y - initial.height as i32).max(0);
            Rect::new(
                (initial.x + dx).clamp(0, limit_x),
                (initial.y + dy).clamp(0, limit_y),
                initial.width,
                initial.height,
            )
        }
        CropEditMode::Handle(handle) => {
            let x0 = initial.x.clamp(0, max_x);
            let y0 = initial.y.clamp(0, max_y);
            let x1 = initial.right().clamp(0, max_x);
            let y1 = initial.bottom().clamp(0, max_y);
            match handle {
                CropHandle::TopLeft
                | CropHandle::TopRight
                | CropHandle::BottomRight
                | CropHandle::BottomLeft => {
                    let anchor = match handle {
                        CropHandle::TopLeft => Point::new(x1, y1),
                        CropHandle::TopRight => Point::new(x0, y1),
                        CropHandle::BottomRight => Point::new(x0, y0),
                        CropHandle::BottomLeft => Point::new(x1, y0),
                        _ => unreachable!(),
                    };
                    crate::actions::apply_crop_aspect(anchor, cursor, aspect, doc_w, doc_h)
                }
                CropHandle::Left | CropHandle::Right => {
                    let Some(ratio) = aspect.ratio(doc_w, doc_h) else {
                        let (nx0, nx1) = if handle == CropHandle::Left {
                            (cursor.x.clamp(0, (x1 - 1).max(0)), x1)
                        } else {
                            (x0, cursor.x.clamp((x0 + 1).min(max_x), max_x))
                        };
                        return Rect::new(
                            nx0,
                            y0,
                            (nx1 - nx0).max(0) as u32,
                            (y1 - y0).max(0) as u32,
                        );
                    };
                    let avail_w = if handle == CropHandle::Left {
                        x1
                    } else {
                        max_x - x0
                    }
                    .max(1);
                    let req_w = if handle == CropHandle::Left {
                        (x1 - cursor.x).clamp(1, avail_w)
                    } else {
                        (cursor.x - x0).clamp(1, avail_w)
                    } as f32;
                    let mut w_f = req_w;
                    let mut h_f = w_f / ratio;
                    if h_f > max_y as f32 {
                        h_f = max_y as f32;
                        w_f = (h_f * ratio).min(avail_w as f32);
                    }
                    let w_px = (w_f.round() as i32).clamp(1, avail_w);
                    let h_px = (h_f.round() as i32).clamp(1, max_y);
                    let cy = (y0 + y1) as f32 * 0.5;
                    let ny0 = ((cy - h_px as f32 * 0.5).round() as i32).clamp(0, max_y - h_px);
                    let nx0 = if handle == CropHandle::Left {
                        (x1 - w_px).clamp(0, max_x - w_px)
                    } else {
                        x0.clamp(0, max_x - w_px)
                    };
                    Rect::new(nx0, ny0, w_px as u32, h_px as u32)
                }
                CropHandle::Top | CropHandle::Bottom => {
                    let Some(ratio) = aspect.ratio(doc_w, doc_h) else {
                        let (ny0, ny1) = if handle == CropHandle::Top {
                            (cursor.y.clamp(0, (y1 - 1).max(0)), y1)
                        } else {
                            (y0, cursor.y.clamp((y0 + 1).min(max_y), max_y))
                        };
                        return Rect::new(
                            x0,
                            ny0,
                            (x1 - x0).max(0) as u32,
                            (ny1 - ny0).max(0) as u32,
                        );
                    };
                    let avail_h = if handle == CropHandle::Top {
                        y1
                    } else {
                        max_y - y0
                    }
                    .max(1);
                    let req_h = if handle == CropHandle::Top {
                        (y1 - cursor.y).clamp(1, avail_h)
                    } else {
                        (cursor.y - y0).clamp(1, avail_h)
                    } as f32;
                    let mut h_f = req_h;
                    let mut w_f = h_f * ratio;
                    if w_f > max_x as f32 {
                        w_f = max_x as f32;
                        h_f = (w_f / ratio).min(avail_h as f32);
                    }
                    let h_px = (h_f.round() as i32).clamp(1, avail_h);
                    let w_px = (w_f.round() as i32).clamp(1, max_x);
                    let cx = (x0 + x1) as f32 * 0.5;
                    let nx0 = ((cx - w_px as f32 * 0.5).round() as i32).clamp(0, max_x - w_px);
                    let ny0 = if handle == CropHandle::Top {
                        (y1 - h_px).clamp(0, max_y - h_px)
                    } else {
                        y0.clamp(0, max_y - h_px)
                    };
                    Rect::new(nx0, ny0, w_px as u32, h_px as u32)
                }
            }
        }
    }
}

impl EditorApp {
    /// Rebuilds the fill runs when the mask has changed.
    ///
    /// The selection reference and the cache must not be borrowed at once,
    /// so the new cache is built only after the borrow ends
    /// eingesetzt.
    fn sync_selection_fill_cache(&mut self) {
        enum Update {
            Keep,
            Clear,
            Replace(crate::selection_fill::SelectionFillCache),
        }
        let update = if let Some(selection) = self.doc.selection() {
            if self.selection_fill_cache.matches_selection(selection) {
                Update::Keep
            } else {
                Update::Replace(crate::selection_fill::SelectionFillCache::from_selection(
                    selection,
                ))
            }
        } else if self.selection_fill_cache.is_ready() {
            Update::Clear
        } else {
            Update::Keep
        };
        match update {
            Update::Keep => {}
            Update::Clear => {
                self.selection_fill_cache = crate::selection_fill::SelectionFillCache::default();
            }
            Update::Replace(cache) => self.selection_fill_cache = cache,
        }
    }

    pub(crate) fn canvas(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let available = ui.available_size();
                let (response, painter) =
                    ui.allocate_painter(available, egui::Sense::click_and_drag());
                let rect = response.rect;
                self.canvas_rect = rect;
                // `ctx.set_zoom_factor` becomes active at the start of the
                // following pass. The first fit can therefore run with the
                // old pixels_per_point and leave the document off-centre once
                // the new scale takes effect. Re-fit whenever the effective
                // UI scale changes.
                let pixels_per_point = ctx.pixels_per_point();
                let ppp_id = egui::Id::new("vpaint_canvas_pixels_per_point");
                let last_ppp = ctx.data(|data| data.get_temp::<f32>(ppp_id));
                if last_ppp != Some(pixels_per_point) {
                    ctx.data_mut(|data| data.insert_temp(ppp_id, pixels_per_point));
                    self.fit_pending = true;
                }
                // On the first pass eframe/winit can report a provisional,
                // enormous window/canvas rect. Keep fitting for a few frames
                // so the document is centred once the window geometry settles.
                if self.fit_retry_frames > 0 {
                    self.fit_pending = true;
                    self.fit_retry_frames -= 1;
                }
                if self.fit_pending {
                    self.fit_to(rect);
                    self.fit_pending = false;
                }
                if self.ai_zone.is_none() || self.stroke.is_some() {
                    self.interact_canvas(ctx, &response, rect);
                    if self.gpu_dirty {
                        self.sync_canvas_gpu_texture(ctx);
                    }
                    let canvas_interaction_active = self.stroke.is_some()
                        || self.drag.is_some()
                        || self.clone_stroke.is_some()
                        || self.recolor_stroke.is_some()
                        || self.pencil_last.is_some()
                        || self.paste_drag.is_some()
                        || !self.poly_lasso_points.is_empty()
                        || !self.freeform_points.is_empty()
                        || !self.ai_zone_poly_points.is_empty()
                        || self.spacebar_pan_active(ctx);
                    let _ = self.draw_canvas(ctx, ui, &painter, &response, canvas_interaction_active);
                } else {
                    let canvas_interaction_active = self.stroke.is_some()
                        || self.drag.is_some()
                        || self.clone_stroke.is_some()
                        || self.recolor_stroke.is_some()
                        || self.pencil_last.is_some()
                        || self.paste_drag.is_some()
                        || !self.poly_lasso_points.is_empty()
                        || !self.freeform_points.is_empty()
                        || !self.ai_zone_poly_points.is_empty()
                        || self.spacebar_pan_active(ctx);
                    let ai_zone_close_resp =
                        self.draw_canvas(ctx, ui, &painter, &response, canvas_interaction_active);
                    if let Some(close_resp) = ai_zone_close_resp {
                        if close_resp.hovered() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if close_resp.clicked() {
                            self.clear_ai_zone();
                            return;
                        }
                        if close_resp.hovered() && ctx.input(|i| i.pointer.any_down()) {
                            return;
                        }
                    }
                    self.interact_canvas(ctx, &response, rect);
                    if self.gpu_dirty {
                        ctx.request_repaint();
                    }
                }
            });
    }

    fn spacebar_pan_active(&self, ctx: &egui::Context) -> bool {
        ctx.input(|i| i.key_down(egui::Key::Space) && !i.modifiers.shift)
            && !ctx.wants_keyboard_input()
            && !self.show_text_dialog
            && !self.any_non_text_dialog_open()
    }

    fn commit_zoom_marquee(&mut self) {
        let Some(DragState::ZoomMarquee { start, current }) = self.drag.take() else {
            return;
        };
        let bounds = Rect::from_points(start, current);
        if bounds.width < 4 || bounds.height < 4 {
            return;
        }
        let rect = self.canvas_rect;
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let margin = 16.0_f32;
        let avail = egui::vec2(
            (rect.width() - margin * 2.0).max(16.0),
            (rect.height() - margin * 2.0).max(16.0),
        );
        let width = bounds.width as f32;
        let height = bounds.height as f32;
        let zoom = (avail.x / width)
            .min(avail.y / height)
            .clamp(crate::app::MIN_ZOOM, crate::app::MAX_ZOOM);
        self.zoom = zoom;
        let center_x = (bounds.x as f32 + width * 0.5) * zoom;
        let center_y = (bounds.y as f32 + height * 0.5) * zoom;
        self.offset = egui::vec2(
            rect.width() * 0.5 - center_x,
            rect.height() * 0.5 - center_y,
        );
        self.status = format!(
            "Zoomed to {}×{} at {:.0}%",
            bounds.width,
            bounds.height,
            zoom * 100.0
        );
    }

    fn draw_crop_overlay(
        &self,
        painter: &egui::Painter,
        canvas_rect: egui::Rect,
        image_rect: egui::Rect,
    ) {
        let (crop_rect, show_handles) = if let Some(DragState::Crop { start, current }) = &self.drag
        {
            let rect = crate::actions::apply_crop_aspect(
                *start,
                *current,
                self.crop_aspect,
                self.doc.width(),
                self.doc.height(),
            );
            (Some(rect), false)
        } else if self.tool == Tool::Crop {
            (self.pending_crop, true)
        } else {
            (None, false)
        };
        let Some(crop_rect) = crop_rect.filter(|r| r.width > 0 && r.height > 0) else {
            return;
        };
        let crop_screen = self.screen_rect(crop_rect).intersect(image_rect);
        let clip = image_rect.intersect(canvas_rect);
        if clip.width() > 0.0 && clip.height() > 0.0 {
            let scrim_painter = painter.with_clip_rect(clip);
            let scrim = egui::Color32::from_black_alpha(120);
            let strips = [
                egui::Rect::from_min_max(
                    image_rect.left_top(),
                    egui::pos2(image_rect.right(), crop_screen.top()),
                ),
                egui::Rect::from_min_max(
                    egui::pos2(image_rect.left(), crop_screen.bottom()),
                    image_rect.right_bottom(),
                ),
                egui::Rect::from_min_max(
                    egui::pos2(image_rect.left(), crop_screen.top()),
                    egui::pos2(crop_screen.left(), crop_screen.bottom()),
                ),
                egui::Rect::from_min_max(
                    egui::pos2(crop_screen.right(), crop_screen.top()),
                    egui::pos2(image_rect.right(), crop_screen.bottom()),
                ),
            ];
            for strip in strips {
                if strip.width() > 0.0 && strip.height() > 0.0 {
                    scrim_painter.rect_filled(strip, 0.0, scrim);
                }
            }
        }
        // Subtle Rule-of-Thirds grid inside the crop frame.
        if crop_screen.width() >= 9.0 && crop_screen.height() >= 9.0 {
            let grid_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(110));
            for i in 1..=2 {
                let f = i as f32 / 3.0;
                let x = crop_screen.left() + crop_screen.width() * f;
                let y = crop_screen.top() + crop_screen.height() * f;
                painter.line_segment(
                    [
                        egui::pos2(x, crop_screen.top()),
                        egui::pos2(x, crop_screen.bottom()),
                    ],
                    grid_stroke,
                );
                painter.line_segment(
                    [
                        egui::pos2(crop_screen.left(), y),
                        egui::pos2(crop_screen.right(), y),
                    ],
                    grid_stroke,
                );
            }
        }
        let accent = self.accent_color();
        painter.rect_stroke(
            crop_screen,
            0.0,
            egui::Stroke::new(2.5_f32, egui::Color32::from_black_alpha(150)),
            egui::StrokeKind::Middle,
        );
        painter.rect_stroke(
            crop_screen,
            0.0,
            egui::Stroke::new(1.5_f32, accent),
            egui::StrokeKind::Middle,
        );
        if show_handles {
            for (_, center) in crop_handle_positions(crop_screen) {
                let handle_rect = egui::Rect::from_center_size(center, egui::vec2(9.0, 9.0));
                painter.rect_filled(handle_rect, 1.0, egui::Color32::WHITE);
                painter.rect_stroke(
                    handle_rect,
                    1.0,
                    egui::Stroke::new(1.5_f32, accent),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }

    fn draw_canvas(
        &mut self,
        ctx: &egui::Context,
        ui: &egui::Ui,
        painter: &egui::Painter,
        response: &egui::Response,
        canvas_interaction_active: bool,
    ) -> Option<egui::Response> {
        let rect = response.rect;
        let mut ai_zone_close_resp: Option<egui::Response> = None;
        let plugin_texture = self.plugin_canvas_texture(ctx);
        let doc_size = egui::vec2(
            self.doc.width().max(1) as f32,
            self.doc.height().max(1) as f32,
        ) * self.zoom;
        let image_rect = egui::Rect::from_min_size(rect.min + self.offset, doc_size);

        // Washi work surface, seigaiha + cherry branch behind the image,
        // double frame with corner marks around the document (only Sakura decorates).
        crate::theme::paint_canvas_backdrop(
            ctx,
            painter,
            rect,
            image_rect,
            self.theme,
            self.accent_color(),
        );

        let transformed_or_wrapped = self.has_view_transform() || self.wrap_around_mode;
        if image_rect.intersects(rect) || transformed_or_wrapped {
            let doc_w = self.doc.width().max(1) as f32;
            let doc_h = self.doc.height().max(1) as f32;

            let tile_range: &[(i32, i32)] = if self.wrap_around_mode {
                &[
                    (-1, -1), (0, -1), (1, -1),
                    (-1, 0),  (0, 0),  (1, 0),
                    (-1, 1),  (0, 1),  (1, 1),
                ]
            } else {
                &[(0, 0)]
            };

            let filter = crate::image_zoom::ImageFilter::from_settings(
                self.vector_zoom,
                self.vector_zoom_mode,
            );
            let enhanced_texture = if plugin_texture.is_none()
                && filter.is_some()
                && !self.is_interactive_canvas_drag()
            {
                let ghosts_rev = if self.onion_skin {
                    self.active_onion_ghosts_revision()
                } else {
                    0
                };
                let display_revision = crate::image_zoom::display_revision(
                    self.softproof,
                    self.onion_skin,
                    self.animation_index,
                    self.onion_opacity,
                    self.onion_prev_frames,
                    self.onion_next_frames,
                    self.onion_tint,
                    self.onion_loop_wrap,
                    ghosts_rev,
                    self.softproof_profile.as_deref(),
                    self.display_profile.as_deref(),
                    self.rendering_intent,
                );
                let rebuild = self.vector_zoom_cache.needs_rebuild(
                    &self.doc,
                    self.zoom,
                    filter,
                    &display_revision,
                );
                let display = rebuild.then(|| self.enhanced_display_source()).flatten();
                self.vector_zoom_cache.texture(
                    ctx,
                    &self.doc,
                    self.texture_id,
                    self.zoom,
                    filter,
                    display_revision,
                    display.as_ref(),
                )
            } else {
                None
            };
            let active_tex = plugin_texture.or(enhanced_texture).or(self.texture_id);

            let paint_doc_quad = |painter: &egui::Painter,
                                  texture: egui::TextureId,
                                  uv: egui::Rect,
                                  tint: egui::Color32,
                                  tx: f32,
                                  ty: f32| {
                let p0 = self.doc_pos_to_screen(tx, ty);
                let p1 = self.doc_pos_to_screen(tx + doc_w, ty);
                let p2 = self.doc_pos_to_screen(tx + doc_w, ty + doc_h);
                let p3 = self.doc_pos_to_screen(tx, ty + doc_h);
                let mut mesh = egui::epaint::Mesh::with_texture(texture);
                mesh.vertices = vec![
                    egui::epaint::Vertex { pos: p0, uv: uv.left_top(), color: tint },
                    egui::epaint::Vertex { pos: p1, uv: uv.right_top(), color: tint },
                    egui::epaint::Vertex { pos: p2, uv: uv.right_bottom(), color: tint },
                    egui::epaint::Vertex { pos: p3, uv: uv.left_bottom(), color: tint },
                ];
                mesh.indices = vec![0, 1, 2, 0, 2, 3];
                painter.add(egui::Shape::mesh(mesh));
            };
            let paint_paper_quad = |painter: &egui::Painter, color: egui::Color32, tx: f32, ty: f32| {
                let p0 = self.doc_pos_to_screen(tx, ty);
                let p1 = self.doc_pos_to_screen(tx + doc_w, ty);
                let p2 = self.doc_pos_to_screen(tx + doc_w, ty + doc_h);
                let p3 = self.doc_pos_to_screen(tx, ty + doc_h);
                let mut mesh = egui::epaint::Mesh::default();
                mesh.vertices = vec![
                    egui::epaint::Vertex { pos: p0, uv: egui::epaint::WHITE_UV, color },
                    egui::epaint::Vertex { pos: p1, uv: egui::epaint::WHITE_UV, color },
                    egui::epaint::Vertex { pos: p2, uv: egui::epaint::WHITE_UV, color },
                    egui::epaint::Vertex { pos: p3, uv: egui::epaint::WHITE_UV, color },
                ];
                mesh.indices = vec![0, 1, 2, 0, 2, 3];
                painter.add(egui::Shape::mesh(mesh));
            };

            for &(gx, gy) in tile_range {
                let tx = gx as f32 * doc_w;
                let ty = gy as f32 * doc_h;
                let is_center = gx == 0 && gy == 0;
                let tint = if is_center {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 210)
                };
                if !transformed_or_wrapped && is_center {
                    if self.checkerboard {
                        let cell = crate::app::checker_screen_cell_size(self.checker_size, self.zoom);
                        let uv = egui::Rect::from_min_size(
                            egui::pos2(0.0, 0.0),
                            egui::vec2(
                                image_rect.width() / (2.0 * cell),
                                image_rect.height() / (2.0 * cell),
                            ),
                        );
                        painter.image(
                            self.checker_texture.id(),
                            image_rect,
                            uv,
                            egui::Color32::WHITE,
                        );
                    } else {
                        painter.rect_filled(image_rect, 0.0, crate::theme::canvas_paper_fill(self.theme));
                    }
                    if let Some(texture) = active_tex {
                        painter.image(
                            texture,
                            image_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }
                } else {
                    if self.checkerboard {
                        let cell = crate::app::checker_screen_cell_size(self.checker_size, self.zoom);
                        let uv = egui::Rect::from_min_size(
                            egui::pos2(0.0, 0.0),
                            egui::vec2(
                                image_rect.width() / (2.0 * cell),
                                image_rect.height() / (2.0 * cell),
                            ),
                        );
                        paint_doc_quad(painter, self.checker_texture.id(), uv, tint, tx, ty);
                    } else {
                        paint_paper_quad(painter, crate::theme::canvas_paper_fill(self.theme), tx, ty);
                    }
                    if let Some(texture) = active_tex {
                        paint_doc_quad(
                            painter,
                            texture,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            tint,
                            tx,
                            ty,
                        );
                    }
                }
            }

            let edge = self.accent_color();
            if !transformed_or_wrapped {
                painter.rect_stroke(
                    image_rect,
                    0.0,
                    egui::Stroke::new(1.0_f32, edge),
                    egui::StrokeKind::Outside,
                );
            } else {
                let corners = [
                    self.doc_pos_to_screen(0.0, 0.0),
                    self.doc_pos_to_screen(doc_w, 0.0),
                    self.doc_pos_to_screen(doc_w, doc_h),
                    self.doc_pos_to_screen(0.0, doc_h),
                ];
                let stroke = egui::Stroke::new(1.25_f32, edge);
                for i in 0..4 {
                    painter.line_segment([corners[i], corners[(i + 1) % 4]], stroke);
                }
            }
        }

        // Document grid: scaled with zoom, anchored at the image origin and
        // clipped to the visible image area.
        if self.show_grid && image_rect.intersects(rect) {
            let screen_step = self.grid_size.max(1) as f32 * self.zoom;
            if screen_step >= 3.0 {
                let clip = image_rect.intersect(rect);
                if clip.width() > 0.0 && clip.height() > 0.0 {
                    let grid_painter = painter.with_clip_rect(clip);
                    let stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(70));
                    let start_doc_x =
                        ((clip.left() - image_rect.left()) / self.zoom).floor() as i32;
                    let end_doc_x = ((clip.right() - image_rect.left()) / self.zoom).ceil() as i32;
                    for doc_x in crate::app::grid_lines_doc(start_doc_x, end_doc_x, self.grid_size)
                    {
                        let x = image_rect.left() + doc_x as f32 * self.zoom;
                        grid_painter.line_segment(
                            [egui::pos2(x, clip.top()), egui::pos2(x, clip.bottom())],
                            stroke,
                        );
                    }
                    let start_doc_y = ((clip.top() - image_rect.top()) / self.zoom).floor() as i32;
                    let end_doc_y = ((clip.bottom() - image_rect.top()) / self.zoom).ceil() as i32;
                    for doc_y in crate::app::grid_lines_doc(start_doc_y, end_doc_y, self.grid_size)
                    {
                        let y = image_rect.top() + doc_y as f32 * self.zoom;
                        grid_painter.line_segment(
                            [egui::pos2(clip.left(), y), egui::pos2(clip.right(), y)],
                            stroke,
                        );
                    }
                }
            }
        }

        // Active selection: first the fill (accent color, weak alpha), then
        // the batched outline mesh on top. Both are view-cached and clipped to
        // the visible image area.
        if self.doc.selection().is_some() {
            let clip = image_rect.intersect(rect);
            if clip.width() > 0.0 && clip.height() > 0.0 {
                let accent = self.accent_color();
                self.sync_selection_fill_cache();
                let tint = egui::Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    crate::selection_fill::selection_fill_alpha(self.selection_fill_transparency),
                );
                let clipped_painter = painter.with_clip_rect(clip);
                if let Some(mesh) = self.selection_fill_cache.mesh_for_view_cached(
                    clip,
                    image_rect.min,
                    self.zoom,
                    tint,
                ) {
                    clipped_painter.add(egui::Shape::mesh(mesh));
                }
                if !self.has_view_transform() {
                    if let Some(outline_mesh) =
                        self.selection_fill_cache.outline_mesh_for_view_cached(
                            clip,
                            image_rect.min,
                            self.zoom,
                            1.5_f32,
                            accent,
                        )
                    {
                        clipped_painter.add(egui::Shape::mesh(outline_mesh));
                    }
                } else {
                    let stroke = egui::Stroke::new(1.5_f32, accent);
                    let pad = 2.0_f32;
                    for &[start, end] in self.selection_fill_cache.outline_segments() {
                        let p0 = self.doc_to_screen(start);
                        let p1 = self.doc_to_screen(end);
                        if p0.x.max(p1.x) < clip.left() - pad
                            || p0.x.min(p1.x) > clip.right() + pad
                            || p0.y.max(p1.y) < clip.top() - pad
                            || p0.y.min(p1.y) > clip.bottom() + pad
                        {
                            continue;
                        }
                        clipped_painter.line_segment([p0, p1], stroke);
                    }
                }
            }
        } else if self.selection_fill_cache.is_ready() {
            self.selection_fill_cache = crate::selection_fill::SelectionFillCache::default();
        }

        // Preview of the selection while it is being dragged.
        if let Some(DragState::Select { start, current }) = &self.drag {
            let preview = self.screen_rect(Rect::from_points(*start, *current));
            let accent = self.accent_color();
            let tint =
                egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 48);
            if self.tool == Tool::EllipseSelect {
                let center = preview.center();
                let rx = preview.width() * 0.5;
                let ry = preview.height() * 0.5;
                let steps = 48usize;
                let pts: Vec<egui::Pos2> = (0..steps)
                    .map(|i| {
                        let a = (i as f32 / steps as f32) * std::f32::consts::TAU;
                        egui::pos2(center.x + rx * a.cos(), center.y + ry * a.sin())
                    })
                    .collect();
                painter.add(egui::Shape::convex_polygon(
                    pts,
                    tint,
                    egui::Stroke::new(1.0_f32, accent),
                ));
            } else {
                painter.rect_filled(preview, 0.0, tint);
                painter.rect_stroke(
                    preview,
                    0.0,
                    egui::Stroke::new(1.0_f32, accent),
                    egui::StrokeKind::Middle,
                );
            }
        }

        // Preview of the lasso selection.
        if let Some(DragState::Lasso { points, current }) = &self.drag {
            let mut screen: Vec<egui::Pos2> =
                points.iter().map(|p| self.doc_to_screen(*p)).collect();
            screen.push(self.doc_to_screen(*current));
            if screen.len() >= 2 {
                let line = self.accent_color();
                paint_closed_polyline_safe(painter, &screen, egui::Stroke::new(1.0_f32, line));
            }
        }

        // Preview of the polygonal lasso selection (edges, rubber-band segment,
        // vertex markers, and close-to-first-vertex highlight ring).
        if self.tool == Tool::LassoSelect
            && self.lasso_mode == crate::settings::LassoMode::Polygonal
            && !self.poly_lasso_points.is_empty()
        {
            let accent = self.accent_color();
            let screen_pts: Vec<egui::Pos2> = self
                .poly_lasso_points
                .iter()
                .map(|p| self.doc_to_screen(*p))
                .collect();
            let backing = egui::Stroke::new(2.5_f32, egui::Color32::from_black_alpha(130));
            let edge_stroke = egui::Stroke::new(1.5_f32, accent);
            let hover_pos = ctx.input(|i| i.pointer.hover_pos());
            let cursor_screen = self
                .poly_lasso_cursor
                .map(|p| self.doc_to_screen(p))
                .or(hover_pos);
            let close_snap = screen_pts.len() >= 3
                && hover_pos
                    .or(cursor_screen)
                    .is_some_and(|p| p.distance(screen_pts[0]) <= 8.0);
            if self.poly_lasso_line_mode == vpaint_core::PathLineMode::Smooth
                && self.poly_lasso_points.len() >= 2
            {
                let mut preview_doc = self.poly_lasso_points.clone();
                if let Some(target_doc) = if close_snap {
                    Some(self.poly_lasso_points[0])
                } else {
                    self.poly_lasso_cursor
                } && preview_doc.last() != Some(&target_doc)
                {
                    preview_doc.push(target_doc);
                }
                let sampled_screen: Vec<egui::Pos2> = vpaint_core::sample_path_points(
                    &preview_doc,
                    self.poly_lasso_line_mode,
                    self.poly_lasso_smoothness,
                    false,
                )
                .into_iter()
                .map(|p| self.doc_to_screen(p))
                .collect();
                if sampled_screen.len() >= 2 {
                    painter.add(egui::Shape::line(sampled_screen.clone(), backing));
                    painter.add(egui::Shape::line(sampled_screen, edge_stroke));
                }
            } else {
                for seg in screen_pts.windows(2) {
                    painter.line_segment([seg[0], seg[1]], backing);
                    painter.line_segment([seg[0], seg[1]], edge_stroke);
                }
                if let Some(last) = screen_pts.last().copied() {
                    let target = if close_snap {
                        Some(screen_pts[0])
                    } else {
                        cursor_screen
                    };
                    if let Some(to) = target {
                        draw_dashed_segment(
                            painter,
                            last,
                            to,
                            5.0,
                            4.0,
                            egui::Stroke::new(1.25_f32, accent.gamma_multiply(0.9)),
                        );
                    }
                }
            }
            for (index, &pos) in screen_pts.iter().enumerate() {
                if index == 0 && close_snap {
                    painter.circle_stroke(pos, 8.0, egui::Stroke::new(2.0_f32, accent));
                    painter.circle_filled(pos, 4.5, egui::Color32::WHITE);
                    painter.circle_stroke(pos, 4.5, egui::Stroke::new(1.5_f32, accent));
                } else {
                    painter.circle_filled(pos, 3.0, egui::Color32::WHITE);
                    painter.circle_stroke(pos, 3.0, egui::Stroke::new(1.25_f32, accent));
                }
            }
        }

        // Active AI Work Zone overlay (completely independent of `doc.selection()`).
        // Leaves the rest of the canvas completely untouched so the user can keep
        // working normally outside the zone. Renders in the active theme accent
        // color with a crisp outline, subtle dashed diagonal interior hatching,
        // and a compact "AI ZONE" pill badge at the top-left corner.
        if let Some(zone) = self
            .ai_zone
            .as_ref()
            .filter(|z| z.width() == self.doc.width() && z.height() == self.doc.height())
            && let Some(bounds) = zone.bounds()
        {
            let clip = image_rect.intersect(rect);
            if clip.width() > 0.0 && clip.height() > 0.0 {
                let zone_screen = self.screen_rect(bounds);
                let overlay_painter = painter.with_clip_rect(clip);
                let accent = self.accent_color();

                // Subtle dashed diagonal hatching strictly inside the AI Zone
                // (theme accent color, semi-transparent so the artwork remains clear).
                let zone_clip = zone_screen.intersect(clip);
                if zone_clip.width() > 2.0 && zone_clip.height() > 2.0 {
                    let hatch_painter = painter.with_clip_rect(zone_clip);
                    let hatch_color = egui::Color32::from_rgba_unmultiplied(
                        accent.r(),
                        accent.g(),
                        accent.b(),
                        135,
                    );
                    let hatch_stroke = egui::Stroke::new(1.1_f32, hatch_color);
                    let spacing = 14.0_f32;
                    let dash_len = 6.0_f32;
                    let gap_len = 5.0_f32;
                    let step = dash_len + gap_len;
                    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
                    let w = zone_clip.width();
                    let h = zone_clip.height();
                    let mut offset = -h;
                    while offset < w {
                        let mut t = 0.0_f32;
                        let max_t = (w + h) * 1.42;
                        while t < max_t {
                            let x0 = zone_clip.min.x + offset + t * inv_sqrt2;
                            let y0 = zone_clip.min.y + t * inv_sqrt2;
                            let x1 = x0 + dash_len * inv_sqrt2;
                            let y1 = y0 + dash_len * inv_sqrt2;
                            if x1 >= zone_clip.min.x
                                && x0 <= zone_clip.max.x
                                && y1 >= zone_clip.min.y
                                && y0 <= zone_clip.max.y
                            {
                                let mid = egui::pos2((x0 + x1) * 0.5, (y0 + y1) * 0.5);
                                if zone.coverage(self.screen_to_doc(mid)) > 0 {
                                    hatch_painter.line_segment(
                                        [egui::pos2(x0, y0), egui::pos2(x1, y1)],
                                        hatch_stroke,
                                    );
                                }
                            }
                            t += step;
                        }
                        offset += spacing;
                    }
                }

                // Crisp dashed theme-accent outline around the AI Work Zone so it is
                // immediately distinguishable from `doc.selection()`.
                let outline_stroke = egui::Stroke::new(2.0_f32, accent);
                let outline_dash_len = 6.0_f32;
                let outline_gap_len = 4.0_f32;
                let outline_dash_step = outline_dash_len + outline_gap_len;
                let expanded_clip = clip.expand(2.0_f32);
                let segments =
                    crate::app::selection_outline_screen(zone, |pt| self.doc_to_screen(pt));
                for &[p0, p1] in &segments {
                    if !expanded_clip.intersects(egui::Rect::from_two_pos(p0, p1)) {
                        continue;
                    }
                    let delta = p1 - p0;
                    let len = delta.length();
                    if len <= 0.5 {
                        continue;
                    }
                    let dir = delta / len;
                    let phase = (p0.x + p0.y).rem_euclid(outline_dash_step);
                    let mut t = -phase;
                    while t < len {
                        let start_t = t.max(0.0);
                        let end_t = (t + outline_dash_len).min(len);
                        if end_t > start_t {
                            let d0 = p0 + dir * start_t;
                            let d1 = p0 + dir * end_t;
                            if expanded_clip.intersects(egui::Rect::from_two_pos(d0, d1)) {
                                overlay_painter.line_segment([d0, d1], outline_stroke);
                            }
                        }
                        t += outline_dash_step;
                    }
                }

                // Sleek "AI ZONE" pill badge + clickable "×" close button anchored at top-left.
                let badge_text = if self.ai_zone_lock_layer {
                    "AI ZONE · LOCKED"
                } else {
                    "AI ZONE"
                };
                let font = egui::FontId::proportional(10.5_f32);
                let badge_fg = egui::Color32::from_rgb(20, 18, 22);
                let galley = overlay_painter.layout_no_wrap(badge_text.to_owned(), font, badge_fg);
                let pill_pad = egui::vec2(6.0, 2.5);
                let close_size = (galley.size().y + pill_pad.y * 2.0).max(18.0_f32);
                let gap = 3.0_f32;
                let total_w = galley.size().x + pill_pad.x * 2.0 + gap + close_size;
                let pill_min = ai_zone_badge_origin(
                    zone_screen,
                    rect,
                    clip,
                    total_w,
                    close_size,
                    self.show_rulers,
                );
                let pill_rect = egui::Rect::from_min_size(
                    pill_min,
                    egui::vec2(galley.size().x + pill_pad.x * 2.0, close_size),
                );
                overlay_painter.rect_filled(pill_rect, 4.0_f32, accent);
                let galley_y = pill_rect.min.y + (close_size - galley.size().y) * 0.5;
                overlay_painter.galley(
                    egui::pos2(pill_rect.min.x + pill_pad.x, galley_y),
                    galley,
                    badge_fg,
                );

                // Close "×" button right next to the "AI ZONE" badge (at least 18×18).
                let close_rect = egui::Rect::from_min_size(
                    egui::pos2(pill_rect.max.x + gap, pill_rect.min.y),
                    egui::vec2(close_size, close_size),
                );
                let close_resp = (!canvas_interaction_active).then(|| {
                    ui.interact(
                        close_rect,
                        ui.id().with("vpaint_ai_zone_close"),
                        egui::Sense::click(),
                    )
                    .on_hover_text("Clear AI Work Zone")
                });
                let close_hovered = close_resp.as_ref().is_some_and(egui::Response::hovered);
                let close_bg = if close_hovered {
                    egui::Color32::from_rgb(245, 240, 244)
                } else {
                    accent
                };
                overlay_painter.rect_filled(close_rect, 4.0_f32, close_bg);
                let cx = close_rect.center().x;
                let cy = close_rect.center().y;
                let half = 3.2_f32;
                let x_stroke = egui::Stroke::new(1.5_f32, badge_fg);
                overlay_painter.line_segment(
                    [
                        egui::pos2(cx - half, cy - half),
                        egui::pos2(cx + half, cy + half),
                    ],
                    x_stroke,
                );
                overlay_painter.line_segment(
                    [
                        egui::pos2(cx + half, cy - half),
                        egui::pos2(cx - half, cy + half),
                    ],
                    x_stroke,
                );
                ai_zone_close_resp = close_resp;
            }
        }

        // Preview of an in-progress AI Work Zone drag.
        if let Some(DragState::AiZoneSelect { start, current }) = &self.drag {
            let preview = self.screen_rect(Rect::from_points(*start, *current));
            let accent = self.accent_color();
            let tint =
                egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 40);
            if self.ai_zone_shape == crate::app::AiZoneShape::Ellipse {
                let center = preview.center();
                let rx = preview.width() * 0.5;
                let ry = preview.height() * 0.5;
                let steps = 48usize;
                let pts: Vec<egui::Pos2> = (0..steps)
                    .map(|i| {
                        let a = (i as f32 / steps as f32) * std::f32::consts::TAU;
                        egui::pos2(center.x + rx * a.cos(), center.y + ry * a.sin())
                    })
                    .collect();
                painter.add(egui::Shape::convex_polygon(
                    pts,
                    tint,
                    egui::Stroke::new(1.5_f32, accent),
                ));
            } else {
                painter.rect_filled(preview, 0.0, tint);
                painter.rect_stroke(
                    preview,
                    0.0,
                    egui::Stroke::new(1.5_f32, accent),
                    egui::StrokeKind::Middle,
                );
            }
        }
        if let Some(DragState::AiZoneLasso { points, current }) = &self.drag {
            let mut screen: Vec<egui::Pos2> =
                points.iter().map(|p| self.doc_to_screen(*p)).collect();
            screen.push(self.doc_to_screen(*current));
            if screen.len() >= 2 {
                let accent = self.accent_color();
                paint_closed_polyline_safe(painter, &screen, egui::Stroke::new(1.5_f32, accent));
            }
        }

        // Smart Select prompt markers (+ green / - red), box prompt preview,
        // and non-blocking "Analyzing…" status pill.
        if let Some((a, b)) = self.smart_select_settings.pending_box_drag {
            let box_color = self.accent_color();
            let r = egui::Rect::from_two_pos(self.doc_to_screen(a), self.doc_to_screen(b));
            painter.rect_filled(
                r,
                0.0,
                egui::Color32::from_rgba_unmultiplied(
                    box_color.r(),
                    box_color.g(),
                    box_color.b(),
                    28,
                ),
            );
            painter.rect_stroke(
                r,
                0.0,
                egui::Stroke::new(1.8_f32, box_color),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(session) = self.smart_select_session.as_ref() {
            let fg_color = egui::Color32::from_rgb(52, 211, 153);
            let bg_color = egui::Color32::from_rgb(248, 113, 113);
            let box_color = self.accent_color();
            let mut box_tl: Option<egui::Pos2> = None;
            let mut box_br: Option<egui::Pos2> = None;
            for pt in &session.points {
                let sp = self.doc_to_screen(Point::new(pt.x, pt.y));
                match pt.label {
                    vpaint_ai::invoke::SamPromptPoint::LABEL_FG => {
                        painter.circle_filled(sp, 6.0, fg_color);
                        painter.circle_stroke(sp, 6.0, egui::Stroke::new(1.5_f32, egui::Color32::BLACK));
                        painter.line_segment(
                            [sp + egui::vec2(-3.0, 0.0), sp + egui::vec2(3.0, 0.0)],
                            egui::Stroke::new(1.6_f32, egui::Color32::BLACK),
                        );
                        painter.line_segment(
                            [sp + egui::vec2(0.0, -3.0), sp + egui::vec2(0.0, 3.0)],
                            egui::Stroke::new(1.6_f32, egui::Color32::BLACK),
                        );
                    }
                    vpaint_ai::invoke::SamPromptPoint::LABEL_BG => {
                        painter.circle_filled(sp, 6.0, bg_color);
                        painter.circle_stroke(sp, 6.0, egui::Stroke::new(1.5_f32, egui::Color32::BLACK));
                        painter.line_segment(
                            [sp + egui::vec2(-3.0, 0.0), sp + egui::vec2(3.0, 0.0)],
                            egui::Stroke::new(1.6_f32, egui::Color32::BLACK),
                        );
                    }
                    vpaint_ai::invoke::SamPromptPoint::LABEL_BOX_TL => box_tl = Some(sp),
                    vpaint_ai::invoke::SamPromptPoint::LABEL_BOX_BR => box_br = Some(sp),
                    _ => {}
                }
            }
            if let Some((a, b)) = session.box_drag {
                let r = egui::Rect::from_two_pos(self.doc_to_screen(a), self.doc_to_screen(b));
                painter.rect_filled(r, 0.0, egui::Color32::from_rgba_unmultiplied(box_color.r(), box_color.g(), box_color.b(), 28));
                painter.rect_stroke(r, 0.0, egui::Stroke::new(1.8_f32, box_color), egui::StrokeKind::Inside);
            } else if let (Some(a), Some(b)) = (box_tl, box_br) {
                let r = egui::Rect::from_two_pos(a, b);
                painter.rect_stroke(r, 0.0, egui::Stroke::new(1.4_f32, box_color), egui::StrokeKind::Inside);
            }
            if session.in_flight {
                let pill_pos = self.canvas_rect.left_top() + egui::vec2(12.0, 12.0);
                let pill_rect = egui::Rect::from_min_size(pill_pos, egui::vec2(118.0, 24.0));
                painter.rect_filled(pill_rect, 6.0, egui::Color32::from_black_alpha(190));
                painter.rect_stroke(pill_rect, 6.0, egui::Stroke::new(1.0_f32, box_color), egui::StrokeKind::Inside);
                painter.text(
                    pill_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Analyzing…",
                    egui::FontId::proportional(12.0),
                    egui::Color32::WHITE,
                );
            }
        }

        // Preview of the AI Zone polygonal lasso (edges, rubber-band segment,
        // vertex markers, and close-to-first-vertex highlight ring).
        if self.tool == Tool::AiZone
            && self.ai_zone_shape == crate::app::AiZoneShape::Lasso
            && self.ai_zone_lasso_mode == crate::settings::LassoMode::Polygonal
            && !self.ai_zone_poly_points.is_empty()
        {
            let accent = self.accent_color();
            let screen_pts: Vec<egui::Pos2> = self
                .ai_zone_poly_points
                .iter()
                .map(|p| self.doc_to_screen(*p))
                .collect();
            let backing = egui::Stroke::new(2.5_f32, egui::Color32::from_black_alpha(130));
            let edge_stroke = egui::Stroke::new(1.5_f32, accent);
            for seg in screen_pts.windows(2) {
                painter.line_segment([seg[0], seg[1]], backing);
                painter.line_segment([seg[0], seg[1]], edge_stroke);
            }
            let hover_pos = ctx.input(|i| i.pointer.hover_pos());
            let cursor_screen = self
                .ai_zone_poly_cursor
                .map(|p| self.doc_to_screen(p))
                .or(hover_pos);
            let close_snap = screen_pts.len() >= 3
                && hover_pos
                    .or(cursor_screen)
                    .is_some_and(|p| p.distance(screen_pts[0]) <= 8.0);
            if let Some(last) = screen_pts.last().copied() {
                let target = if close_snap {
                    Some(screen_pts[0])
                } else {
                    cursor_screen
                };
                if let Some(to) = target {
                    draw_dashed_segment(
                        painter,
                        last,
                        to,
                        5.0,
                        4.0,
                        egui::Stroke::new(1.25_f32, accent.gamma_multiply(0.9)),
                    );
                }
            }
            for (index, &pos) in screen_pts.iter().enumerate() {
                if index == 0 && close_snap {
                    painter.circle_stroke(pos, 8.0, egui::Stroke::new(2.0_f32, accent));
                    painter.circle_filled(pos, 4.5, egui::Color32::WHITE);
                    painter.circle_stroke(pos, 4.5, egui::Stroke::new(1.5_f32, accent));
                } else {
                    painter.circle_filled(pos, 3.0, egui::Color32::WHITE);
                    painter.circle_stroke(pos, 3.0, egui::Stroke::new(1.25_f32, accent));
                }
            }
        }

        // Preview of the freeform polygon (points + cursor, smooth/straight,
        // concave-safe mesh fill, style parity, and close-to-first-vertex ring).
        if self.tool == Tool::FreeformShape && !self.freeform_points.is_empty() {
            let accent = self.accent_color();
            let color = self.color;
            let tint = egui::Color32::from_rgba_unmultiplied(color.r, color.g, color.b, 90);
            let stroke_color = if self.shape_style == ShapeStyle::FilledAndOutline {
                self.color2
            } else {
                self.color
            };
            let stroke = egui::Stroke::new(
                (self.shape_stroke_width * self.zoom).max(1.0),
                egui::Color32::from_rgba_unmultiplied(
                    stroke_color.r,
                    stroke_color.g,
                    stroke_color.b,
                    220,
                ),
            );
            let guide_stroke = egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgba_unmultiplied(color.r, color.g, color.b, 160),
            );
            let first_screen = self.doc_to_screen(self.freeform_points[0]);
            let hover_pos = ctx.input(|i| i.pointer.hover_pos());
            let close_snap = self.freeform_points.len() >= 3
                && hover_pos.is_some_and(|p| p.distance(first_screen) <= 8.0);
            let mut doc_pts = self.freeform_points.clone();
            if !close_snap
                && let Some(cursor) = self.freeform_cursor
                && doc_pts.last() != Some(&cursor)
            {
                doc_pts.push(cursor);
            }
            let sampled_doc = if self.freeform_line_mode == vpaint_core::PathLineMode::Smooth
                && doc_pts.len() >= 3
            {
                vpaint_core::sample_path_points(
                    &doc_pts,
                    vpaint_core::PathLineMode::Smooth,
                    self.freeform_smoothness,
                    true,
                )
            } else {
                doc_pts
            };
            let mut screen: Vec<egui::Pos2> = sampled_doc
                .iter()
                .map(|point| self.doc_to_screen(*point))
                .collect();
            if screen.len() >= 2 && screen[0].distance(*screen.last().unwrap()) <= 1e-3 {
                screen.pop();
            }
            if screen.len() >= 3 {
                match self.shape_style {
                    ShapeStyle::Filled => {
                        paint_polygon_fill_mesh(painter, &screen, tint);
                        paint_closed_polyline_safe(painter, &screen, guide_stroke);
                    }
                    ShapeStyle::Outline => {
                        paint_closed_polyline_safe(painter, &screen, stroke);
                    }
                    ShapeStyle::FilledAndOutline => {
                        paint_polygon_fill_mesh(painter, &screen, tint);
                        paint_closed_polyline_safe(painter, &screen, stroke);
                    }
                }
            } else if screen.len() == 2 {
                let seg_stroke = if self.shape_style == ShapeStyle::Filled {
                    guide_stroke
                } else {
                    stroke
                };
                painter.line_segment([screen[0], screen[1]], seg_stroke);
            }
            for (index, point) in self.freeform_points.iter().enumerate() {
                let pos = self.doc_to_screen(*point);
                if index == 0 && close_snap {
                    painter.circle_stroke(pos, 8.0, egui::Stroke::new(2.0_f32, accent));
                    painter.circle_filled(pos, 4.5, egui::Color32::WHITE);
                    painter.circle_stroke(pos, 4.5, egui::Stroke::new(1.5_f32, accent));
                } else {
                    painter.circle_filled(pos, 3.5, accent);
                }
                painter.text(
                    pos + egui::vec2(6.0, -6.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{}", index + 1),
                    egui::FontId::monospace(crate::theme::scaled_font_size(
                        11.0,
                        self.ui_font_size,
                    )),
                    accent,
                );
            }
        }

        // Preview of the shape tools (rectangle/ellipse/line).
        if let Some(DragState::Shape { start, current }) = &self.drag {
            let from = self.doc_to_screen(*start);
            let to = self.doc_to_screen(*current);
            let preview_rect = egui::Rect::from_two_pos(from, to);
            let color = self.color;
            let tint = egui::Color32::from_rgba_unmultiplied(color.r, color.g, color.b, 90);
            let stroke_color = if self.shape_style == ShapeStyle::FilledAndOutline {
                self.color2
            } else {
                self.color
            };
            let stroke = egui::Stroke::new(
                (self.shape_stroke_width * self.zoom).max(1.0),
                egui::Color32::from_rgba_unmultiplied(
                    stroke_color.r,
                    stroke_color.g,
                    stroke_color.b,
                    220,
                ),
            );
            match self.tool {
                Tool::RectangleShape => match self.shape_style {
                    ShapeStyle::Filled => {
                        painter.rect_filled(preview_rect, 0.0, tint);
                    }
                    ShapeStyle::Outline => {
                        painter.rect_stroke(preview_rect, 0.0, stroke, egui::StrokeKind::Inside);
                    }
                    ShapeStyle::FilledAndOutline => {
                        painter.rect_filled(preview_rect, 0.0, tint);
                        painter.rect_stroke(preview_rect, 0.0, stroke, egui::StrokeKind::Inside);
                    }
                },
                Tool::EllipseShape => {
                    let center = preview_rect.center();
                    let radius = preview_rect.size() / 2.0;
                    let doc_rect = Rect::from_points(*start, *current);
                    let doc_rx = doc_rect.width as f32 * 0.5;
                    let doc_ry = doc_rect.height as f32 * 0.5;
                    let doc_stroke = vpaint_core::ShapeOptions::outline(self.shape_stroke_width)
                        .sanitized()
                        .stroke_width;
                    let thick_outline = doc_stroke >= doc_rx.min(doc_ry);
                    let stroke_w_screen = stroke.width;
                    let inset_radius = egui::vec2(
                        (radius.x - stroke_w_screen * 0.5).max(0.0),
                        (radius.y - stroke_w_screen * 0.5).max(0.0),
                    );
                    match self.shape_style {
                        ShapeStyle::Filled => {
                            painter.add(egui::Shape::ellipse_filled(center, radius, tint));
                        }
                        ShapeStyle::Outline => {
                            if !thick_outline && inset_radius.x > 0.0 && inset_radius.y > 0.0 {
                                painter.add(egui::Shape::ellipse_stroke(
                                    center,
                                    inset_radius,
                                    stroke,
                                ));
                            }
                        }
                        ShapeStyle::FilledAndOutline => {
                            if thick_outline {
                                painter.add(egui::Shape::ellipse_filled(
                                    center,
                                    radius,
                                    stroke.color,
                                ));
                            } else {
                                painter.add(egui::Shape::ellipse_filled(center, radius, tint));
                                if inset_radius.x > 0.0 && inset_radius.y > 0.0 {
                                    painter.add(egui::Shape::ellipse_stroke(
                                        center,
                                        inset_radius,
                                        stroke,
                                    ));
                                }
                            }
                        }
                    }
                }
                Tool::LineShape => {
                    let shaft_doc = if self.line_arrowhead != vpaint_core::ArrowheadStyle::None {
                        vpaint_core::trim_polyline_for_arrowheads(
                            &[*start, *current],
                            self.shape_stroke_width,
                            self.line_arrowhead,
                            self.line_arrowhead_size,
                        )
                    } else {
                        vec![*start, *current]
                    };
                    let shaft_screen: Vec<egui::Pos2> =
                        shaft_doc.iter().map(|p| self.doc_to_screen(*p)).collect();
                    if shaft_screen.len() >= 2 {
                        match self.shape_style {
                            ShapeStyle::Filled => {
                                painter.add(egui::Shape::line(shaft_screen, stroke));
                            }
                            ShapeStyle::Outline => {
                                paint_hollow_polyline_preview(
                                    painter,
                                    &shaft_screen,
                                    self.shape_stroke_width,
                                    self.zoom,
                                    stroke.color,
                                );
                            }
                            ShapeStyle::FilledAndOutline => {
                                let outer = egui::Stroke::new(
                                    (self.shape_stroke_width * self.zoom).max(1.0),
                                    stroke.color,
                                );
                                let inner = egui::Stroke::new(
                                    (self.shape_stroke_width - 2.0).max(0.5) * self.zoom,
                                    egui::Color32::from_rgba_unmultiplied(
                                        color.r, color.g, color.b, 180,
                                    ),
                                );
                                painter.add(egui::Shape::line(shaft_screen.clone(), outer));
                                painter.add(egui::Shape::line(shaft_screen, inner));
                            }
                        }
                    }
                    if self.line_arrowhead != vpaint_core::ArrowheadStyle::None {
                        let draw_head = |tip: Point, tail: Point| {
                            if let Some(tri) = vpaint_core::arrowhead_triangle(
                                tip,
                                tail,
                                self.shape_stroke_width,
                                self.line_arrowhead_size,
                            ) {
                                let pts: Vec<egui::Pos2> =
                                    tri.into_iter().map(|p| self.doc_to_screen(p)).collect();
                                match self.shape_style {
                                    ShapeStyle::Filled => {
                                        painter.add(egui::Shape::convex_polygon(
                                            pts,
                                            egui::Color32::from_rgba_unmultiplied(
                                                color.r, color.g, color.b, 200,
                                            ),
                                            egui::Stroke::NONE,
                                        ));
                                    }
                                    ShapeStyle::Outline => {
                                        painter.add(egui::Shape::closed_line(pts, stroke));
                                    }
                                    ShapeStyle::FilledAndOutline => {
                                        painter.add(egui::Shape::convex_polygon(
                                            pts.clone(),
                                            tint,
                                            egui::Stroke::NONE,
                                        ));
                                        painter.add(egui::Shape::closed_line(pts, stroke));
                                    }
                                }
                            }
                        };
                        match self.line_arrowhead {
                            vpaint_core::ArrowheadStyle::None => {}
                            vpaint_core::ArrowheadStyle::End => draw_head(*current, *start),
                            vpaint_core::ArrowheadStyle::Both => {
                                draw_head(*current, *start);
                                draw_head(*start, *current);
                            }
                        }
                    }
                }
                Tool::RoundedRect => {
                    let radius = self.shape_corner_radius.max(0.0) * self.zoom;
                    match self.shape_style {
                        ShapeStyle::Filled => {
                            painter.rect_filled(preview_rect, radius, tint);
                        }
                        ShapeStyle::Outline => {
                            painter.rect_stroke(
                                preview_rect,
                                radius,
                                stroke,
                                egui::StrokeKind::Inside,
                            );
                        }
                        ShapeStyle::FilledAndOutline => {
                            painter.rect_filled(preview_rect, radius, tint);
                            painter.rect_stroke(
                                preview_rect,
                                radius,
                                stroke,
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                }
                Tool::PolygonShape => {
                    let doc_rect = Rect::from_points(*start, *current);
                    let poly = vpaint_core::regular_polygon_points(
                        doc_rect,
                        self.polygon_sides,
                        self.polygon_inner_ratio,
                    );
                    let screen_pts: Vec<egui::Pos2> =
                        poly.into_iter().map(|p| self.doc_to_screen(p)).collect();
                    if screen_pts.len() >= 3 {
                        let fill_poly = |painter: &egui::Painter| {
                            let center = preview_rect.center();
                            let n = screen_pts.len();
                            let mut mesh = egui::epaint::Mesh::default();
                            mesh.vertices.reserve(n + 1);
                            mesh.indices.reserve(n * 3);
                            mesh.vertices.push(egui::epaint::Vertex {
                                pos: center,
                                uv: egui::epaint::WHITE_UV,
                                color: tint,
                            });
                            for &pt in &screen_pts {
                                mesh.vertices.push(egui::epaint::Vertex {
                                    pos: pt,
                                    uv: egui::epaint::WHITE_UV,
                                    color: tint,
                                });
                            }
                            for i in 0..n {
                                mesh.indices.push(0);
                                mesh.indices.push((i + 1) as u32);
                                mesh.indices.push(((i + 1) % n + 1) as u32);
                            }
                            painter.add(egui::Shape::mesh(mesh));
                        };
                        match self.shape_style {
                            ShapeStyle::Filled => {
                                fill_poly(painter);
                            }
                            ShapeStyle::Outline => {
                                painter.add(egui::Shape::closed_line(screen_pts, stroke));
                            }
                            ShapeStyle::FilledAndOutline => {
                                fill_poly(painter);
                                painter.add(egui::Shape::closed_line(screen_pts, stroke));
                            }
                        }
                    }
                }
                Tool::CurveShape => {
                    let sampled_doc =
                        crate::app::curve_preview_points(*start, *current, self.curve_bend);
                    let has_arrow = self.curve_arrowhead != vpaint_core::ArrowheadStyle::None
                        && *start != *current;
                    let shaft_doc = if has_arrow {
                        vpaint_core::trim_polyline_for_arrowheads(
                            &sampled_doc,
                            self.shape_stroke_width,
                            self.curve_arrowhead,
                            self.curve_arrowhead_size,
                        )
                    } else {
                        sampled_doc.clone()
                    };
                    let preview: Vec<egui::Pos2> = shaft_doc
                        .into_iter()
                        .map(|point| self.doc_to_screen(point))
                        .collect();
                    if preview.len() >= 2 {
                        match self.shape_style {
                            ShapeStyle::Filled => {
                                painter.add(egui::Shape::line(preview, stroke));
                            }
                            ShapeStyle::Outline => {
                                paint_hollow_polyline_preview(
                                    painter,
                                    &preview,
                                    self.shape_stroke_width,
                                    self.zoom,
                                    stroke.color,
                                );
                            }
                            ShapeStyle::FilledAndOutline => {
                                let outer = egui::Stroke::new(
                                    (self.shape_stroke_width * self.zoom).max(1.0),
                                    stroke.color,
                                );
                                let inner = egui::Stroke::new(
                                    (self.shape_stroke_width - 2.0).max(0.5) * self.zoom,
                                    egui::Color32::from_rgba_unmultiplied(
                                        color.r, color.g, color.b, 180,
                                    ),
                                );
                                painter.add(egui::Shape::line(preview.clone(), outer));
                                painter.add(egui::Shape::line(preview, inner));
                            }
                        }
                    }
                    if has_arrow
                        && let Some((start_tip, start_tail, end_tip, end_tail)) =
                            crate::actions::path_tangent_endpoints(&sampled_doc)
                    {
                        let draw_head = |tip: Point, tail: Point| {
                            if let Some(tri) = vpaint_core::arrowhead_triangle(
                                tip,
                                tail,
                                self.shape_stroke_width,
                                self.curve_arrowhead_size,
                            ) {
                                let pts: Vec<egui::Pos2> =
                                    tri.into_iter().map(|p| self.doc_to_screen(p)).collect();
                                match self.shape_style {
                                    ShapeStyle::Filled => {
                                        painter.add(egui::Shape::convex_polygon(
                                            pts,
                                            egui::Color32::from_rgba_unmultiplied(
                                                color.r, color.g, color.b, 200,
                                            ),
                                            egui::Stroke::NONE,
                                        ));
                                    }
                                    ShapeStyle::Outline => {
                                        painter.add(egui::Shape::closed_line(pts, stroke));
                                    }
                                    ShapeStyle::FilledAndOutline => {
                                        painter.add(egui::Shape::convex_polygon(
                                            pts.clone(),
                                            tint,
                                            egui::Stroke::NONE,
                                        ));
                                        painter.add(egui::Shape::closed_line(pts, stroke));
                                    }
                                }
                            }
                        };
                        match self.curve_arrowhead {
                            vpaint_core::ArrowheadStyle::None => {}
                            vpaint_core::ArrowheadStyle::End => draw_head(end_tip, end_tail),
                            vpaint_core::ArrowheadStyle::Both => {
                                draw_head(end_tip, end_tail);
                                draw_head(start_tip, start_tail);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        // Interactive crop frame preview & pending crop handles/scrim/grid.
        self.draw_crop_overlay(painter, rect, image_rect);

        // Preview of the marquee zoom rectangle.
        if let Some(DragState::ZoomMarquee { start, current }) = &self.drag {
            let marquee = self.screen_rect(Rect::from_points(*start, *current));
            let accent = self.accent_color();
            let tint =
                egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 36);
            painter.rect_filled(marquee, 0.0, tint);
            painter.rect_stroke(
                marquee,
                0.0,
                egui::Stroke::new(2.0_f32, egui::Color32::WHITE),
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                marquee,
                0.0,
                egui::Stroke::new(1.25_f32, accent),
                egui::StrokeKind::Middle,
            );
        }

        // Live preview of the gradient drag (line + color points).
        if let Some(DragState::Gradient { start, current }) = &self.drag {
            let from = self.doc_to_screen(*start);
            let to = self.doc_to_screen(*current);
            painter.line_segment(
                [from, to],
                egui::Stroke::new(2.0_f32, egui::Color32::from_gray(230)),
            );
            let start_color = self.color;
            let end_color = self.color2;
            painter.circle_filled(
                from,
                5.0,
                egui::Color32::from_rgba_unmultiplied(
                    start_color.r,
                    start_color.g,
                    start_color.b,
                    start_color.a,
                ),
            );
            painter.circle_filled(
                to,
                5.0,
                egui::Color32::from_rgba_unmultiplied(
                    end_color.r,
                    end_color.g,
                    end_color.b,
                    end_color.a,
                ),
            );
        }

        // Clone stamp / manual healing: anchor marker + source crosshair (source of the stroke).
        if self.tool == Tool::CloneStamp
            || (self.tool == Tool::Healing
                && self.healing_mode == crate::settings::HealingMode::Manual)
        {
            if let Some(anchor) = self.clone_source_anchor {
                let anchor_screen = self.doc_to_screen(anchor);
                painter.circle_stroke(
                    anchor_screen,
                    6.0,
                    egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgba_unmultiplied(130, 230, 140, 170),
                    ),
                );
            }
            if let Some(clone) = &self.clone_stroke {
                let source = crate::app::clone_source_position(clone.last, clone.offset);
                let pos = self.doc_to_screen(source);
                let crosshair_color = match self.theme {
                    crate::settings::Theme::Sakura => crate::theme::MATCHA,
                    _ => egui::Color32::from_rgb(130, 255, 150),
                };
                let crosshair = egui::Stroke::new(1.5_f32, crosshair_color);
                painter.line_segment(
                    [
                        egui::pos2(pos.x - 8.0, pos.y),
                        egui::pos2(pos.x + 8.0, pos.y),
                    ],
                    crosshair,
                );
                painter.line_segment(
                    [
                        egui::pos2(pos.x, pos.y - 8.0),
                        egui::pos2(pos.x, pos.y + 8.0),
                    ],
                    crosshair,
                );
            }
        }

        // Symmetry guide lines + Alt+drag center handle (only when active for current tool).
        self.draw_symmetry_overlay(painter, rect, image_rect, response.hover_pos());

        // Drag&Drop-Overlay.
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            painter.rect_filled(
                rect,
                0.0,
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 150),
            );
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drop a file here to open it",
                egui::FontId::proportional(crate::theme::scaled_font_size(24.0, self.ui_font_size)),
                egui::Color32::WHITE,
            );
        }

        self.draw_guides_measure(painter, image_rect);
        self.draw_path(painter);
        self.draw_paste_transform(painter);
        self.draw_rulers(painter, rect, image_rect);
        let smart_refine_radius = if self.refine_brush_is_active() {
            brush_cursor_screen_radius(self.smart_select_settings.refine_radius, self.zoom)
        } else {
            None
        };
        if !self.spacebar_pan_active(ctx)
            && let Some(radius) = smart_refine_radius.or_else(|| {
                tool_brush_cursor_radius(
                    self.tool,
                    self.eraser_mode,
                    self.brush.radius,
                    self.liquify_options.radius,
                    self.zoom,
                )
            })
            && let Some(pointer) = response.hover_pos().filter(|p| {
                rect.contains(*p) && !self.fav_popout_rect.is_some_and(|r| r.contains(*p))
            })
        {
            let stroke = if smart_refine_radius.is_some() {
                let is_add = self.resolve_refine_brush_add(self.current_selection_mode(ctx), false);
                let c = if is_add {
                    egui::Color32::from_rgb(52, 211, 153)
                } else {
                    egui::Color32::from_rgb(248, 113, 113)
                };
                egui::Stroke::new(1.8_f32, c)
            } else {
                egui::Stroke::new(1.5_f32, self.accent_color())
            };
            let uses_v2 = matches!(self.tool, Tool::Brush)
                || (self.tool == Tool::Eraser
                    && self.eraser_mode == crate::settings::EraserMode::Brush);
            let v2 = self.brush_v2.sanitized();
            if uses_v2 && !v2.is_plain_round() {
                let aspect = match v2.tip_shape {
                    vpaint_core::BrushTipShape::Calligraphy => v2.aspect_ratio.clamp(0.1, 0.35),
                    vpaint_core::BrushTipShape::Flat => v2.aspect_ratio.clamp(0.15, 0.6),
                    _ => v2.aspect_ratio.clamp(0.1, 1.0),
                };
                let (sin_a, cos_a) = v2.angle_deg.to_radians().sin_cos();
                let to_screen = |lx: f32, ly: f32| -> egui::Pos2 {
                    let sy = ly * aspect;
                    egui::pos2(
                        pointer.x + lx * cos_a - sy * sin_a,
                        pointer.y + lx * sin_a + sy * cos_a,
                    )
                };
                match v2.tip_shape {
                    vpaint_core::BrushTipShape::Flat => {
                        let pts = vec![
                            to_screen(-radius, -radius),
                            to_screen(radius, -radius),
                            to_screen(radius, radius),
                            to_screen(-radius, radius),
                        ];
                        painter.add(egui::Shape::closed_line(pts, stroke));
                    }
                    vpaint_core::BrushTipShape::Star => {
                        const SEGS: usize = 40;
                        let pts: Vec<egui::Pos2> = (0..SEGS)
                            .map(|i| {
                                let theta = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
                                let r = radius * (0.65 + 0.35 * (5.0 * theta).cos());
                                to_screen(r * theta.cos(), r * theta.sin())
                            })
                            .collect();
                        painter.add(egui::Shape::closed_line(pts, stroke));
                    }
                    _ => {
                        const SEGS: usize = 36;
                        let pts: Vec<egui::Pos2> = (0..SEGS)
                            .map(|i| {
                                let theta = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
                                to_screen(radius * theta.cos(), radius * theta.sin())
                            })
                            .collect();
                        painter.add(egui::Shape::closed_line(pts, stroke));
                    }
                }
                if v2.scatter > 1e-3 {
                    let scatter_r = radius * (1.0 + v2.scatter);
                    painter.circle_stroke(
                        pointer,
                        scatter_r,
                        egui::Stroke::new(1.0_f32, self.accent_color().gamma_multiply(0.38)),
                    );
                }
            } else {
                painter.circle_stroke(pointer, radius, stroke);
            }
        }

        if self.tool != Tool::SmartSelect && self.refine_brush_is_active() {
            let accent = self.accent_color();
            let top_offset = if self.ai_install_notice.is_some() || self.ai_install_job.is_some() {
                62.0
            } else {
                12.0
            };
            let top_anchor = egui::pos2(rect.center().x, rect.top() + top_offset);
            let is_add = self.resolve_refine_brush_add(self.current_selection_mode(ctx), false);
            let mut do_done = false;
            let mut do_flip = false;
            egui::Area::new(egui::Id::new("selection_refine_brush_banner"))
                .order(egui::Order::Foreground)
                .pivot(egui::Align2::CENTER_TOP)
                .fixed_pos(top_anchor)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style())
                        .stroke(egui::Stroke::new(1.0_f32, accent))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Refine Mask Brush ({}, {:.0} px)",
                                        if is_add { "+ Add" } else { "− Subtract" },
                                        self.smart_select_settings.refine_radius
                                    ))
                                    .strong(),
                                );
                                if crate::theme::button(
                                    ui,
                                    if self.smart_select_settings.refine_add {
                                        "Switch to −"
                                    } else {
                                        "Switch to +"
                                    },
                                )
                                .clicked()
                                {
                                    do_flip = true;
                                }
                                if crate::theme::button(ui, "Done").clicked() {
                                    do_done = true;
                                }
                            });
                        });
                });
            if do_flip {
                self.smart_select_settings.refine_add = !self.smart_select_settings.refine_add;
            } else if do_done {
                self.set_smart_select_sub_mode(crate::smart_select::SmartSelectSubMode::Prompt);
            }
        }

        if self.tool == Tool::SmartSelect {
            let active_ai_installed = self.resolve_active_prompt_models().is_some();
            if active_ai_installed
                && matches!(
                    self.smart_select_settings.fallback_notice,
                    Some(crate::smart_select::SmartSelectFallbackNotice::MissingModel)
                )
            {
                self.smart_select_settings.fallback_notice = None;
            }
            let install_banner = self.ai_install_job.as_ref().map(|job| {
                let snap = job.progress.lock().map(|g| g.clone()).unwrap_or_default();
                let text = if snap.verifying {
                    format!("Verifying {}…", job.label)
                } else {
                    format!(
                        "Downloading {} · {}",
                        job.label,
                        snap.format_bytes_progress()
                    )
                };
                (text, snap.fraction())
            });
            let fallback_notice = self.smart_select_settings.fallback_notice.clone();
            let wants_ai = self.smart_select_settings.prompt_engine.is_ai();
            let active_engine_name = self.smart_select_settings.prompt_engine.display_name();
            let active_engine_size = self.smart_select_settings.prompt_engine.size_hint();
            let show_banner = install_banner.is_some()
                || fallback_notice.is_some()
                || (wants_ai
                    && !active_ai_installed
                    && !self.smart_select_settings.missing_model_banner_dismissed);

            if show_banner {
                let warn_amber = egui::Color32::from_rgb(245, 180, 70);
                let top_offset = if self.ai_install_notice.is_some() || self.ai_install_job.is_some() {
                    62.0
                } else {
                    12.0
                };
                let top_anchor = egui::pos2(rect.center().x, rect.top() + top_offset);
                let mut do_install_sam = false;
                let mut do_open_models = false;
                let mut do_dismiss = false;
                let mut do_cancel_install = false;

                egui::Area::new(egui::Id::new("smart_select_warning_banner"))
                    .order(egui::Order::Foreground)
                    .pivot(egui::Align2::CENTER_TOP)
                    .fixed_pos(top_anchor)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style())
                            .fill(egui::Color32::from_rgba_unmultiplied(24, 20, 16, 236))
                            .stroke(egui::Stroke::new(1.2_f32, warn_amber))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                if let Some((text, frac)) = &install_banner {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.colored_label(warn_amber, text);
                                            if crate::theme::button(ui, "Cancel").clicked() {
                                                do_cancel_install = true;
                                            }
                                        });
                                        crate::theme::thin_progress_bar(ui, *frac, 260.0, 4.0);
                                    });
                                } else {
                                    ui.horizontal(|ui| {
                                        match &fallback_notice {
                                            Some(crate::smart_select::SmartSelectFallbackNotice::MissingModel) => {
                                                ui.colored_label(
                                                    warn_amber,
                                                    format!(
                                                        "⚠ Fallback active: Magic Wand used ({active_engine_name} {active_engine_size} not installed)"
                                                    ),
                                                );
                                                if crate::theme::button(
                                                    ui,
                                                    format!("Install {active_engine_name}"),
                                                )
                                                .clicked()
                                                {
                                                    do_install_sam = true;
                                                }
                                                if crate::theme::button(ui, "AI Models…").clicked() {
                                                    do_open_models = true;
                                                }
                                            }
                                            Some(crate::smart_select::SmartSelectFallbackNotice::SidecarError(err)) => {
                                                let short_err = err
                                                    .lines()
                                                    .next()
                                                    .unwrap_or("sidecar error");
                                                let clipped: String = short_err.chars().take(72).collect();
                                                ui.colored_label(
                                                    warn_amber,
                                                    format!("⚠ Fallback active: Magic Wand used ({clipped})"),
                                                );
                                                if crate::theme::button(ui, "AI Models…").clicked() {
                                                    do_open_models = true;
                                                }
                                            }
                                            None => {
                                                ui.colored_label(
                                                    warn_amber,
                                                    format!(
                                                        "⚠ {active_engine_name} ({active_engine_size}) not installed — Smart Select clicks use Magic Wand fallback"
                                                    ),
                                                );
                                                if crate::theme::button(
                                                    ui,
                                                    format!("Install {active_engine_name}"),
                                                )
                                                .clicked()
                                                {
                                                    do_install_sam = true;
                                                }
                                                if crate::theme::button(ui, "AI Models…").clicked() {
                                                    do_open_models = true;
                                                }
                                            }
                                        }
                                        if ui
                                            .small_button("✕")
                                            .on_hover_text("Dismiss notice")
                                            .clicked()
                                        {
                                            do_dismiss = true;
                                        }
                                    });
                                }
                            });
                    });

                if do_cancel_install {
                    if let Some(job) = &self.ai_install_job {
                        job.cancel
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                } else if do_install_sam {
                    self.install_active_prompt_models();
                } else if do_open_models {
                    self.open_ai_models_dialog_for(Some(vpaint_core::ai_models::AiTask::Segment));
                } else if do_dismiss {
                    if self.smart_select_settings.fallback_notice.is_some() {
                        self.smart_select_settings.fallback_notice = None;
                    }
                    if !active_ai_installed {
                        self.smart_select_settings.missing_model_banner_dismissed = true;
                    }
                }
            }
        }

        if self.tool == Tool::SmartSelect
            && (self.smart_select_session.is_some() || self.doc.selection().is_some())
        {
            let has_session = self.smart_select_session.is_some();
            let (has_pts, has_raw, mask_count, mask_index) = self
                .smart_select_session
                .as_ref()
                .map(|s| (!s.points.is_empty(), s.raw_mask.is_some(), s.mask_count, s.mask_index))
                .unwrap_or((false, false, 1, 0));
            let has_sel = self.doc.selection().is_some();
            let fallback_active = self.smart_select_settings.fallback_notice.is_some();
            let accent = self.accent_color();
            let warn_amber = egui::Color32::from_rgb(245, 180, 70);
            let anchor_pos = egui::pos2(rect.center().x, rect.bottom() - 18.0);
            let mut do_apply = false;
            let mut do_cancel = false;
            let mut do_cycle = false;
            let mut do_undo_pt = false;
            let mut do_cutout = false;
            let mut do_layer_mask = false;
            let mut do_copy = false;
            let mut do_remove_bg = false;
            let mut do_toggle_refine = false;
            let mut next_granularity: Option<vpaint_ai::invoke::SegmentGranularity> = None;

            egui::Area::new(egui::Id::new("smart_select_quick_bar"))
                .order(egui::Order::Foreground)
                .pivot(egui::Align2::CENTER_BOTTOM)
                .fixed_pos(anchor_pos)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style())
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            if fallback_active { warn_amber } else { accent },
                        ))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if fallback_active && !has_session {
                                    ui.colored_label(
                                        warn_amber,
                                        egui::RichText::new("⚠ Magic Wand fallback").small(),
                                    );
                                    ui.separator();
                                }
                                if has_session {
                                    if has_raw && crate::theme::button(ui, "Apply (Enter)").clicked() {
                                        do_apply = true;
                                    }
                                    if crate::theme::button(ui, "Cancel (Esc)").clicked() {
                                        do_cancel = true;
                                    }
                                    let mut gran = self.smart_select_settings.granularity;
                                    let mut gran_changed = false;
                                    gran_changed |= crate::theme::selectable_value(
                                        ui,
                                        &mut gran,
                                        vpaint_ai::invoke::SegmentGranularity::Auto,
                                        "Auto",
                                    )
                                    .clicked();
                                    gran_changed |= crate::theme::selectable_value(
                                        ui,
                                        &mut gran,
                                        vpaint_ai::invoke::SegmentGranularity::Small,
                                        "Detail",
                                    )
                                    .on_hover_text("Small parts (helmet, tie, eyes)")
                                    .clicked();
                                    gran_changed |= crate::theme::selectable_value(
                                        ui,
                                        &mut gran,
                                        vpaint_ai::invoke::SegmentGranularity::Large,
                                        "Whole",
                                    )
                                    .on_hover_text("Whole object / full character")
                                    .clicked();
                                    if gran_changed {
                                        next_granularity = Some(gran);
                                    }
                                    if mask_count > 1
                                        && crate::theme::button(
                                            ui,
                                            format!("Mask {}/{mask_count} (Tab)", mask_index + 1),
                                        )
                                        .clicked()
                                    {
                                        do_cycle = true;
                                    }
                                    if has_pts && crate::theme::button(ui, "Undo Pt").clicked() {
                                        do_undo_pt = true;
                                    }
                                }
                                if has_sel {
                                    if !self.active_is_group()
                                        && crate::theme::button(ui, "Cutout → Layer").clicked()
                                    {
                                        do_cutout = true;
                                    }
                                    if !self.active_is_group()
                                        && crate::theme::button(ui, "Layer Mask").clicked()
                                    {
                                        do_layer_mask = true;
                                    }
                                    if crate::theme::button(ui, "Copy").clicked() {
                                        do_copy = true;
                                    }
                                    if !self.active_is_group()
                                        && crate::theme::button(ui, "Remove BG").clicked()
                                    {
                                        do_remove_bg = true;
                                    }
                                    let is_refine = self.smart_select_settings.sub_mode
                                        == crate::smart_select::SmartSelectSubMode::RefineBrush;
                                    if crate::theme::button(
                                        ui,
                                        if is_refine { "AI Prompt" } else { "Refine Brush" },
                                    )
                                    .clicked()
                                    {
                                        do_toggle_refine = true;
                                    }
                                }
                            });
                        });
                });

            if let Some(g) = next_granularity {
                self.set_smart_select_granularity(g);
            } else if do_apply {
                self.commit_smart_select_session();
            } else if do_cancel {
                self.cancel_smart_select_session();
            } else if do_cycle {
                self.smart_select_cycle_mask();
            } else if do_undo_pt {
                self.smart_select_undo_point();
            } else if do_cutout {
                self.smart_select_cutout_to_new_layer();
            } else if do_layer_mask {
                self.smart_select_layer_mask();
            } else if do_copy {
                self.smart_select_copy_subject();
            } else if do_remove_bg {
                self.smart_select_remove_background();
            } else if do_toggle_refine {
                let next = match self.smart_select_settings.sub_mode {
                    crate::smart_select::SmartSelectSubMode::Prompt => {
                        crate::smart_select::SmartSelectSubMode::RefineBrush
                    }
                    crate::smart_select::SmartSelectSubMode::RefineBrush => {
                        crate::smart_select::SmartSelectSubMode::Prompt
                    }
                };
                self.set_smart_select_sub_mode(next);
            }
        }
        ai_zone_close_resp
    }

    fn plugin_canvas_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        let index = self.plugin_dialog?;
        let effect = self.plugin_host.effects().get(index)?.clone();
        if !effect.preview_composite && !effect.preview_only {
            return None;
        }
        let params = self.plugin_params.clone();
        self.plugin_preview
            .texture_document(ctx, &self.doc, &effect, &params)
            .map(|(texture, _)| texture)
    }

    fn draw_symmetry_overlay(
        &self,
        painter: &egui::Painter,
        canvas_rect: egui::Rect,
        image_rect: egui::Rect,
        canvas_hover_pos: Option<egui::Pos2>,
    ) {
        if self.stroke.is_some()
            && let Some(((bx, by), (cx, cy))) = self.active_stabilizer.leash_segment()
        {
            let b_screen = self.doc_pos_to_screen(bx, by);
            let c_screen = self.doc_pos_to_screen(cx, cy);
            let accent = self.accent_color();
            let leash_painter = painter.with_clip_rect(canvas_rect);
            leash_painter.line_segment(
                [b_screen, c_screen],
                egui::Stroke::new(2.2_f32, egui::Color32::from_black_alpha(120)),
            );
            leash_painter.line_segment(
                [b_screen, c_screen],
                egui::Stroke::new(1.2_f32, accent),
            );
            leash_painter.circle_stroke(
                b_screen,
                3.5_f32,
                egui::Stroke::new(1.5_f32, accent),
            );
        }
        self.paint_assistants_overlay(painter, canvas_rect);
        self.paint_manga_preview_overlay(painter, canvas_rect, image_rect);
        self.paint_vector_preview_overlay(painter, canvas_rect);
        if !self.symmetry_active_for_tool() {
            return;
        }
        let clip = image_rect.intersect(canvas_rect);
        if clip.width() <= 0.0 || clip.height() <= 0.0 {
            return;
        }
        let axis = self.effective_symmetry_axis();
        let axis_screen = self.doc_to_screen(axis);
        let accent = self.accent_color();
        let sym_painter = painter.with_clip_rect(clip);
        let backing = egui::Stroke::new(2.0_f32, egui::Color32::from_black_alpha(70));
        let guide_stroke = egui::Stroke::new(
            1.25_f32,
            egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 185),
        );
        let draw_guide = |a: egui::Pos2, b: egui::Pos2| {
            draw_dashed_segment(&sym_painter, a, b, 6.0, 5.0, backing);
            draw_dashed_segment(&sym_painter, a, b, 6.0, 5.0, guide_stroke);
        };
        match self.symmetry_mode {
            vpaint_core::SymmetryMode::Off => return,
            vpaint_core::SymmetryMode::Vertical => {
                draw_guide(
                    egui::pos2(axis_screen.x, image_rect.top()),
                    egui::pos2(axis_screen.x, image_rect.bottom()),
                );
            }
            vpaint_core::SymmetryMode::Horizontal => {
                draw_guide(
                    egui::pos2(image_rect.left(), axis_screen.y),
                    egui::pos2(image_rect.right(), axis_screen.y),
                );
            }
            vpaint_core::SymmetryMode::Both => {
                draw_guide(
                    egui::pos2(axis_screen.x, image_rect.top()),
                    egui::pos2(axis_screen.x, image_rect.bottom()),
                );
                draw_guide(
                    egui::pos2(image_rect.left(), axis_screen.y),
                    egui::pos2(image_rect.right(), axis_screen.y),
                );
            }
            vpaint_core::SymmetryMode::DiagonalMain => {
                let max_len = image_rect.width().hypot(image_rect.height()) + 2.0;
                let d = egui::vec2(max_len, max_len);
                draw_guide(axis_screen - d, axis_screen + d);
            }
            vpaint_core::SymmetryMode::DiagonalAnti => {
                let max_len = image_rect.width().hypot(image_rect.height()) + 2.0;
                let d = egui::vec2(max_len, -max_len);
                draw_guide(axis_screen - d, axis_screen + d);
            }
            vpaint_core::SymmetryMode::DiagonalBoth => {
                let max_len = image_rect.width().hypot(image_rect.height()) + 2.0;
                let d1 = egui::vec2(max_len, max_len);
                let d2 = egui::vec2(max_len, -max_len);
                draw_guide(axis_screen - d1, axis_screen + d1);
                draw_guide(axis_screen - d2, axis_screen + d2);
            }
            vpaint_core::SymmetryMode::Radial => {
                let segments = self.symmetry_radial_segments.clamp(2, 16) as usize;
                let max_len = image_rect.width().hypot(image_rect.height()) + 2.0;
                for i in 0..segments {
                    let angle = -std::f32::consts::FRAC_PI_2
                        + (i as f32) * std::f32::consts::TAU / (segments as f32);
                    let (sin, cos) = angle.sin_cos();
                    let end = axis_screen + egui::vec2(cos * max_len, sin * max_len);
                    draw_guide(axis_screen, end);
                }
            }
        }

        // Crisp circular center handle at the axis (repositionable only via Alt+drag).
        if canvas_rect.contains(axis_screen) {
            let dragging_axis = matches!(self.drag, Some(DragState::SymmetryAxis));
            let hover_near = canvas_hover_pos.is_some_and(|p| p.distance(axis_screen) <= 12.0);
            let marker_r = if dragging_axis || hover_near {
                6.5
            } else {
                5.0
            };
            painter.circle_filled(
                axis_screen,
                marker_r,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 200),
            );
            painter.circle_stroke(axis_screen, marker_r, egui::Stroke::new(1.5_f32, accent));
            painter.circle_filled(axis_screen, 1.8, accent);

            if (hover_near || dragging_axis) && self.stroke.is_none() && self.pencil_last.is_none()
            {
                let hint = if dragging_axis {
                    format!("Axis ({}, {})", axis.x, axis.y)
                } else {
                    "Alt+drag to move axis".to_owned()
                };
                let font = egui::FontId::proportional(crate::theme::scaled_font_size(
                    10.5,
                    self.ui_font_size,
                ));
                let fg = egui::Color32::WHITE;
                let galley = painter.layout_no_wrap(hint, font, fg);
                let pad = egui::vec2(5.0, 2.0);
                let pill_min = axis_screen + egui::vec2(10.0, -galley.size().y - 8.0);
                let pill_rect = egui::Rect::from_min_size(pill_min, galley.size() + pad * 2.0);
                painter.rect_filled(
                    pill_rect,
                    3.0,
                    egui::Color32::from_rgba_unmultiplied(20, 18, 24, 200),
                );
                painter.galley(pill_min + pad, galley, fg);
            }
        }
    }

    fn draw_guides_measure(&self, painter: &egui::Painter, image_rect: egui::Rect) {
        if self.show_guides {
            let color = egui::Color32::from_rgb(
                self.guide_color[0],
                self.guide_color[1],
                self.guide_color[2],
            );
            for guide in &self.guides {
                if guide.vertical {
                    let x = self.doc_pos_to_screen(guide.position, 0.0).x;
                    painter.line_segment(
                        [
                            egui::pos2(x, image_rect.top()),
                            egui::pos2(x, image_rect.bottom()),
                        ],
                        egui::Stroke::new(1.0_f32, color),
                    );
                } else {
                    let y = self.doc_pos_to_screen(0.0, guide.position).y;
                    painter.line_segment(
                        [
                            egui::pos2(image_rect.left(), y),
                            egui::pos2(image_rect.right(), y),
                        ],
                        egui::Stroke::new(1.0_f32, color),
                    );
                }
            }
        }
        if let Some((start, end)) = self.measurement {
            let a = self.doc_to_screen(start);
            let b = self.doc_to_screen(end);
            let accent = self.accent_color();
            painter.line_segment([a, b], egui::Stroke::new(1.5_f32, accent));
            let (distance, angle) =
                crate::ops::measure_line(start, end, self.doc.dpi().0, self.measure_unit);
            painter.text(
                b + egui::vec2(10.0, -10.0),
                egui::Align2::LEFT_BOTTOM,
                format!("{distance:.2} {} · {angle:.1}°", self.measure_unit.label()),
                egui::FontId::proportional(crate::theme::scaled_font_size(12.0, self.ui_font_size)),
                match self.theme {
                    crate::settings::Theme::Dark => egui::Color32::WHITE,
                    _ => egui::Color32::BLACK,
                },
            );
        }
    }

    fn draw_path(&self, painter: &egui::Painter) {
        if self.path_points.is_empty() {
            return;
        }
        let accent = self.accent_color();
        let has_cursor_segment = self
            .path_cursor
            .is_some_and(|cursor| self.path_points.last() != Some(&cursor));
        let mut preview_ctrl = self.path_points.clone();
        if let Some(cursor) = self.path_cursor
            && has_cursor_segment
        {
            preview_ctrl.push(cursor);
        }
        let closed_preview = self.path_closed && preview_ctrl.len() >= 3;
        let preview_sampled = vpaint_core::sample_path_points(
            &preview_ctrl,
            self.path_line_mode,
            self.path_smoothness,
            closed_preview,
        );
        let preview_screen: Vec<egui::Pos2> = preview_sampled
            .iter()
            .map(|point| self.doc_to_screen(*point))
            .collect();

        let draw_stroke = self.path_draw_stroke || self.path_text.trim().is_empty();
        if preview_screen.len() >= 2 {
            if draw_stroke {
                let primary_col = egui::Color32::from_rgba_unmultiplied(
                    self.color.r,
                    self.color.g,
                    self.color.b,
                    220,
                );
                let fill_col = egui::Color32::from_rgba_unmultiplied(
                    self.color.r,
                    self.color.g,
                    self.color.b,
                    180,
                );
                let outline_rgba = if self.path_style == ShapeStyle::FilledAndOutline {
                    self.color2
                } else {
                    self.color
                };
                let outline_col = egui::Color32::from_rgba_unmultiplied(
                    outline_rgba.r,
                    outline_rgba.g,
                    outline_rgba.b,
                    220,
                );
                let screen_width = (self.path_stroke_width * self.zoom).max(1.0);
                let has_arrow =
                    !closed_preview && self.path_arrowhead != vpaint_core::ArrowheadStyle::None;
                let stroke_screen: Vec<egui::Pos2> = if has_arrow {
                    vpaint_core::trim_polyline_for_arrowheads(
                        &preview_sampled,
                        self.path_stroke_width,
                        self.path_arrowhead,
                        self.path_arrowhead_size,
                    )
                    .iter()
                    .map(|point| self.doc_to_screen(*point))
                    .collect()
                } else {
                    preview_screen
                };
                if stroke_screen.len() >= 2 {
                    match self.path_style {
                        ShapeStyle::Filled => {
                            painter.add(egui::Shape::line(
                                stroke_screen,
                                egui::Stroke::new(screen_width, primary_col),
                            ));
                        }
                        ShapeStyle::Outline => {
                            paint_hollow_polyline_preview(
                                painter,
                                &stroke_screen,
                                self.path_stroke_width,
                                self.zoom,
                                outline_col,
                            );
                        }
                        ShapeStyle::FilledAndOutline => {
                            let outer = egui::Stroke::new(screen_width, outline_col);
                            let inner = egui::Stroke::new(
                                (self.path_stroke_width - 2.0).max(0.5) * self.zoom,
                                fill_col,
                            );
                            painter.add(egui::Shape::line(stroke_screen.clone(), outer));
                            painter.add(egui::Shape::line(stroke_screen, inner));
                        }
                    }
                }

                if has_arrow
                    && let Some((start_tip, start_tail, end_tip, end_tail)) =
                        crate::actions::path_tangent_endpoints(&preview_sampled)
                {
                    let arrow_stroke = egui::Stroke::new(screen_width, outline_col);
                    let arrow_tint = egui::Color32::from_rgba_unmultiplied(
                        self.color.r,
                        self.color.g,
                        self.color.b,
                        140,
                    );
                    let draw_head = |tip: Point, tail: Point| {
                        if let Some(tri) = vpaint_core::arrowhead_triangle(
                            tip,
                            tail,
                            self.path_stroke_width,
                            self.path_arrowhead_size,
                        ) {
                            let pts: Vec<egui::Pos2> =
                                tri.into_iter().map(|p| self.doc_to_screen(p)).collect();
                            match self.path_style {
                                ShapeStyle::Filled => {
                                    painter.add(egui::Shape::convex_polygon(
                                        pts,
                                        primary_col,
                                        egui::Stroke::NONE,
                                    ));
                                }
                                ShapeStyle::Outline => {
                                    painter.add(egui::Shape::closed_line(pts, arrow_stroke));
                                }
                                ShapeStyle::FilledAndOutline => {
                                    painter.add(egui::Shape::convex_polygon(
                                        pts.clone(),
                                        arrow_tint,
                                        egui::Stroke::NONE,
                                    ));
                                    painter.add(egui::Shape::closed_line(pts, arrow_stroke));
                                }
                            }
                        }
                    };
                    match self.path_arrowhead {
                        vpaint_core::ArrowheadStyle::None => {}
                        vpaint_core::ArrowheadStyle::End => draw_head(end_tip, end_tail),
                        vpaint_core::ArrowheadStyle::Both => {
                            draw_head(end_tip, end_tail);
                            draw_head(start_tip, start_tail);
                        }
                    }
                }
            } else {
                // Text-only mode: keep a subtle 1 px guide curve visible while placing points.
                let guide_col =
                    egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 160);
                painter.add(egui::Shape::line(
                    preview_screen,
                    egui::Stroke::new(1.0_f32, guide_col),
                ));
            }
        }

        // Live preview of optional text along the committed sampled path (matching commit_path).
        if !self.path_text.is_empty() && self.path_points.len() >= 2 {
            let committed_owned;
            let committed_sampled: &[Point] = if has_cursor_segment {
                let closed_committed = self.path_closed && self.path_points.len() >= 3;
                committed_owned = vpaint_core::sample_path_points(
                    &self.path_points,
                    self.path_line_mode,
                    self.path_smoothness,
                    closed_committed,
                );
                &committed_owned
            } else {
                &preview_sampled
            };
            if committed_sampled.len() >= 2 {
                let color = egui::Color32::from_rgba_unmultiplied(
                    self.color.r,
                    self.color.g,
                    self.color.b,
                    235,
                );
                let font = egui::FontId::proportional((self.path_text_size * self.zoom).max(1.0));
                for (ch, doc_position) in crate::text::polyline_char_anchors(
                    committed_sampled,
                    &self.path_text,
                    self.path_offset,
                ) {
                    painter.text(
                        self.doc_to_screen(doc_position),
                        egui::Align2::LEFT_BOTTOM,
                        ch.to_string(),
                        font.clone(),
                        color,
                    );
                }
            }
        }

        for point in self.path_points.iter().map(|p| self.doc_to_screen(*p)) {
            painter.circle_filled(point, 4.0, egui::Color32::WHITE);
            painter.circle_stroke(point, 4.0, egui::Stroke::new(1.5_f32, accent));
        }
    }

    /// Visible paste/move mode: frame, eight scale handles and a
    /// rotation handle above the selection currently being transformed.
    fn draw_paste_transform(&self, painter: &egui::Painter) {
        let Some(state) = self.paste_transform.as_ref() else {
            return;
        };
        let accent = self.accent_color();
        let frame: Vec<egui::Pos2> = state
            .corners()
            .iter()
            .map(|(x, y)| self.doc_pos_to_screen(*x, *y))
            .collect();
        painter.add(egui::Shape::closed_line(
            frame.clone(),
            egui::Stroke::new(3.0_f32, egui::Color32::WHITE),
        ));
        painter.add(egui::Shape::closed_line(
            frame.clone(),
            egui::Stroke::new(1.5_f32, accent),
        ));
        let mut handles = frame.clone();
        for index in 0..4 {
            handles.push(midpoint(frame[index], frame[(index + 1) % 4]));
        }
        for center in handles {
            let rect = egui::Rect::from_center_size(center, egui::vec2(11.0, 11.0));
            painter.rect_filled(rect, 1.0, egui::Color32::WHITE);
            painter.rect_stroke(
                rect,
                1.0,
                egui::Stroke::new(1.5_f32, accent),
                egui::StrokeKind::Inside,
            );
        }
        let (hx, hy) = state.rotate_handle(26.0 / self.zoom.max(0.01));
        let handle = self.doc_pos_to_screen(hx, hy);
        let mid_top = midpoint(frame[0], frame[1]);
        painter.line_segment([mid_top, handle], egui::Stroke::new(1.5_f32, accent));
        painter.circle_filled(handle, 7.0, egui::Color32::WHITE);
        painter.circle_stroke(handle, 7.0, egui::Stroke::new(1.5_f32, accent));
        painter.text(
            handle,
            egui::Align2::CENTER_CENTER,
            "↻",
            egui::FontId::proportional(crate::theme::scaled_font_size(10.0, self.ui_font_size)),
            accent,
        );
    }

    /// Draws the 18 px rulers at the top/left, with ticks, labels and the mouse marker.
    /// Extends the top ruler across the right settings bar so
    /// the bar starts under the ruler and does not clip it.
    pub(crate) fn side_ruler_extension(&self, ctx: &egui::Context) {
        if !self.show_rulers {
            return;
        }
        let canvas = self.canvas_rect;
        let right = ctx.screen_rect().right();
        let thickness = crate::app::RULER_THICKNESS;
        if !canvas.right().is_finite() || canvas.right() >= right - 1.0 || canvas.top() < 0.0 {
            return;
        }
        let band = egui::Rect::from_min_max(
            egui::pos2(canvas.right(), canvas.top()),
            egui::pos2(right, canvas.top() + thickness),
        );
        let image_left = canvas.left() + self.offset.x;
        egui::Area::new(egui::Id::new("vpaint_side_ruler_extension"))
            .order(egui::Order::Middle)
            .interactable(false)
            .fixed_pos(band.min)
            .show(ctx, |ui| {
                let painter = ui.painter_at(band);
                let colors = crate::theme::ruler_colors(self.theme, self.accent_color());
                painter.rect_filled(band, 0.0, colors.background);
                painter.line_segment(
                    [
                        egui::pos2(band.left(), band.bottom()),
                        egui::pos2(band.right(), band.bottom()),
                    ],
                    egui::Stroke::new(1.0_f32, colors.border),
                );
                let font =
                    egui::FontId::monospace(crate::theme::scaled_font_size(9.0, self.ui_font_size));
                let step = crate::app::ruler_step_doc(self.zoom, 50.0);
                let start_doc = ((band.left() - image_left) / self.zoom).floor() as i32;
                let end_doc = ((band.right() - image_left) / self.zoom).ceil() as i32;
                let top_painter = painter.with_clip_rect(band);
                for doc_x in crate::app::ruler_ticks(start_doc, end_doc, step) {
                    let x = image_left + doc_x as f32 * self.zoom;
                    if x < band.left() || x > band.right() {
                        continue;
                    }
                    top_painter.line_segment(
                        [
                            egui::pos2(x, band.bottom() - 6.0),
                            egui::pos2(x, band.bottom()),
                        ],
                        egui::Stroke::new(1.0_f32, colors.tick),
                    );
                    top_painter.text(
                        egui::pos2(x + 2.0, band.top() + 1.0),
                        egui::Align2::LEFT_TOP,
                        crate::app::ruler_label(doc_x),
                        font.clone(),
                        colors.label,
                    );
                }
                if let Some(cursor) = self.cursor_doc {
                    let x = image_left + cursor.x as f32 * self.zoom;
                    if x >= band.left() && x <= band.right() {
                        painter.line_segment(
                            [egui::pos2(x, band.top()), egui::pos2(x, band.bottom())],
                            egui::Stroke::new(1.0_f32, colors.marker),
                        );
                    }
                }
            });
    }

    fn draw_rulers(&self, painter: &egui::Painter, rect: egui::Rect, image_rect: egui::Rect) {
        if !self.show_rulers {
            return;
        }
        let thickness = crate::app::RULER_THICKNESS;
        if rect.width() <= thickness || rect.height() <= thickness {
            return;
        }
        let colors = crate::theme::ruler_colors(self.theme, self.accent_color());
        let background = colors.background;
        let border = colors.border;
        let tick_color = colors.tick;
        let label_color = colors.label;
        let font = egui::FontId::monospace(crate::theme::scaled_font_size(9.0, self.ui_font_size));

        let top_band = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), thickness));
        let left_band = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.top() + thickness),
            egui::vec2(thickness, rect.height() - thickness),
        );
        painter.rect_filled(top_band, 0.0, background);
        painter.rect_filled(left_band, 0.0, background);
        painter.line_segment(
            [
                egui::pos2(top_band.left(), top_band.bottom()),
                egui::pos2(top_band.right(), top_band.bottom()),
            ],
            egui::Stroke::new(1.0_f32, border),
        );
        painter.line_segment(
            [
                egui::pos2(left_band.left(), left_band.top()),
                egui::pos2(left_band.left(), left_band.bottom()),
            ],
            egui::Stroke::new(1.0_f32, border),
        );

        let step = crate::app::ruler_step_doc(self.zoom, 50.0);
        let top_painter = painter.with_clip_rect(top_band);
        let start_doc_x = ((rect.left() - image_rect.left()) / self.zoom).floor() as i32;
        let end_doc_x = ((rect.right() - image_rect.left()) / self.zoom).ceil() as i32;
        for doc_x in crate::app::ruler_ticks(start_doc_x, end_doc_x, step) {
            let x = image_rect.left() + doc_x as f32 * self.zoom;
            if x < rect.left() || x > rect.right() {
                continue;
            }
            top_painter.line_segment(
                [
                    egui::pos2(x, top_band.bottom() - 6.0),
                    egui::pos2(x, top_band.bottom()),
                ],
                egui::Stroke::new(1.0_f32, tick_color),
            );
            top_painter.text(
                egui::pos2(x + 2.0, top_band.top() + 1.0),
                egui::Align2::LEFT_TOP,
                crate::app::ruler_label(doc_x),
                font.clone(),
                label_color,
            );
        }

        let left_painter = painter.with_clip_rect(left_band);
        let start_doc_y = ((rect.top() - image_rect.top()) / self.zoom).floor() as i32;
        let end_doc_y = ((rect.bottom() - image_rect.top()) / self.zoom).ceil() as i32;
        for doc_y in crate::app::ruler_ticks(start_doc_y, end_doc_y, step) {
            let y = image_rect.top() + doc_y as f32 * self.zoom;
            if y < left_band.top() || y > left_band.bottom() {
                continue;
            }
            left_painter.line_segment(
                [
                    egui::pos2(left_band.right() - 6.0, y),
                    egui::pos2(left_band.right(), y),
                ],
                egui::Stroke::new(1.0_f32, tick_color),
            );
            left_painter.text(
                egui::pos2(left_band.left() + 1.0, y + 1.0),
                egui::Align2::LEFT_TOP,
                crate::app::ruler_label(doc_y),
                font.clone(),
                label_color,
            );
        }

        // Mouse-position marker on both rulers.
        if let Some(cursor) = self.cursor_doc {
            let marker = colors.marker;
            let x = image_rect.left() + cursor.x as f32 * self.zoom;
            if x >= rect.left() && x <= rect.right() {
                painter.line_segment(
                    [
                        egui::pos2(x, top_band.top()),
                        egui::pos2(x, top_band.bottom()),
                    ],
                    egui::Stroke::new(1.0_f32, marker),
                );
            }
            let y = image_rect.top() + cursor.y as f32 * self.zoom;
            if y >= left_band.top() && y <= left_band.bottom() {
                painter.line_segment(
                    [
                        egui::pos2(left_band.left(), y),
                        egui::pos2(left_band.right(), y),
                    ],
                    egui::Stroke::new(1.0_f32, marker),
                );
            }
        }
    }

    fn interact_canvas(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        rect: egui::Rect,
    ) {
        // Ignore canvas clicks/hovers while the pointer is over the Effects favorite popout tab.
        if self.stroke.is_none()
            && let Some(pop_rect) = self.fav_popout_rect
            && ctx
                .input(|i| i.pointer.interact_pos().or_else(|| i.pointer.hover_pos()))
                .is_some_and(|p| pop_rect.contains(p))
        {
            return;
        }
        // Robust middle-mouse pan (drag > 4 px or middle+scroll) vs. short-click Krita-style color popup toggle.
        let modal_blocking = self.any_non_text_dialog_open() || self.show_text_dialog;
        let (
            middle_pressed,
            middle_down,
            middle_released,
            middle_delta,
            middle_pos,
            middle_wheel_pan,
        ) = ctx.input(|i| {
            let mut wheel_pan = egui::Vec2::ZERO;
            if i.pointer.button_down(egui::PointerButton::Middle) {
                for event in &i.events {
                    if let egui::Event::MouseWheel { unit, delta, .. } = event {
                        wheel_pan += match unit {
                            egui::MouseWheelUnit::Point => *delta,
                            egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                                *delta * 24.0
                            }
                        };
                    }
                }
            }
            (
                i.pointer.button_pressed(egui::PointerButton::Middle),
                i.pointer.button_down(egui::PointerButton::Middle),
                i.pointer.button_released(egui::PointerButton::Middle),
                i.pointer.delta(),
                i.pointer
                    .interact_pos()
                    .or(i.pointer.hover_pos())
                    .or(i.pointer.latest_pos()),
                wheel_pan,
            )
        });
        let middle_start_pos = response
            .interact_pointer_pos()
            .or(response.hover_pos())
            .or(middle_pos);
        let middle_over_canvas =
            response.hovered() || response.dragged_by(egui::PointerButton::Middle);
        if (middle_pressed || (middle_down && self.middle_press_origin.is_none()))
            && middle_over_canvas
            && !modal_blocking
        {
            self.middle_press_origin = middle_start_pos;
            self.middle_last_pos = middle_start_pos;
            self.middle_dragged = false;
        }
        if let Some(origin) = self.middle_press_origin {
            if middle_down {
                let pos_delta = middle_pos
                    .zip(self.middle_last_pos)
                    .map_or(egui::Vec2::ZERO, |(pos, prev)| pos - prev);
                let frame_delta = if pos_delta != egui::Vec2::ZERO {
                    pos_delta
                } else if middle_delta != egui::Vec2::ZERO {
                    middle_delta
                } else if response.dragged_by(egui::PointerButton::Middle) {
                    response.drag_delta()
                } else {
                    egui::Vec2::ZERO
                };
                let moved_past_threshold = middle_pos.is_some_and(|p| p.distance(origin) > 4.0);
                let wheel_panned = middle_wheel_pan.length_sq() > 0.0;

                if !self.middle_dragged && (moved_past_threshold || wheel_panned) {
                    self.middle_dragged = true;
                    self.color_popup_pos = None;
                    self.color_popup_drag_mode = 0;
                    if let Some(pos) = middle_pos {
                        let initial_pan = pos - origin;
                        if initial_pan != egui::Vec2::ZERO {
                            self.pan_by(initial_pan);
                        }
                        self.middle_last_pos = Some(pos);
                    } else if frame_delta != egui::Vec2::ZERO {
                        self.pan_by(frame_delta);
                    }
                    if wheel_panned {
                        self.pan_by(middle_wheel_pan);
                    }
                } else if self.middle_dragged {
                    if frame_delta != egui::Vec2::ZERO {
                        self.pan_by(frame_delta);
                    }
                    if wheel_panned {
                        self.pan_by(middle_wheel_pan);
                    }
                    if let Some(pos) = middle_pos {
                        self.middle_last_pos = Some(pos);
                    }
                }

                if self.middle_dragged {
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                    return;
                }
            }
            if middle_released || !middle_down {
                let origin = self.middle_press_origin.take().unwrap_or(origin);
                self.middle_last_pos = None;
                if !self.middle_dragged {
                    if self.color_popup_pos.is_some() {
                        self.color_popup_pos = None;
                        self.color_popup_drag_mode = 0;
                    } else {
                        self.color_popup_pos = Some(origin);
                        self.color_popup_hue =
                            crate::color_ui::rgb_to_hsv(self.active_popup_color()).h;
                        self.color_popup_drag_mode = 0;
                    }
                }
                self.middle_dragged = false;
            }
        }

        // Vertical: two-finger zoom. Horizontal: pan the surface.
        // A single mouse-wheel tick pans once it is clear that no gesture stream follows.
        let now = ctx.input(|i| i.time);
        let (zoom_delta, point, line) = if response.hovered() {
            ctx.input(|i| {
                let mut point = egui::Vec2::ZERO;
                let mut line = egui::Vec2::ZERO;
                for event in &i.events {
                    let egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                    } = event
                    else {
                        continue;
                    };
                    if modifiers.ctrl || modifiers.command || modifiers.mac_cmd {
                        continue;
                    }
                    match unit {
                        egui::MouseWheelUnit::Point => point += *delta,
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => line += *delta,
                    }
                }
                (i.zoom_delta(), (point.x, point.y), (line.x, line.y))
            })
        } else {
            (1.0, (0.0, 0.0), (0.0, 0.0))
        };
        let step = crate::ops::step_scroll(now, self.scroll_hold, zoom_delta, point, line);
        self.scroll_hold = step.hold;
        if let Some(factor) = step.zoom {
            if let Some(pointer) = response.hover_pos() {
                self.zoom_at(pointer, rect, factor);
            }
        }
        if let Some((x, y)) = step.pan {
            self.offset += egui::vec2(x, y);
        }
        if step.hold.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                crate::ops::TRACKPAD_HOLD_SECS,
            ));
        }

        // Remember the cursor position in document coordinates.
        self.cursor_doc = response.hover_pos().map(|pos| self.screen_to_doc(pos));

        // Update Polygonal Lasso rubber-band cursor while points are being placed.
        if self.tool == Tool::LassoSelect
            && self.lasso_mode == crate::settings::LassoMode::Polygonal
            && !self.poly_lasso_points.is_empty()
        {
            self.poly_lasso_cursor = response.hover_pos().map(|pos| {
                let raw = self.screen_to_doc(pos);
                let base = if self.snap_to_guides {
                    crate::ops::snap_point_to_guides(raw, &self.guides, self.zoom)
                } else {
                    raw
                };
                let snapped = if let Some(&last) = self.poly_lasso_points.last() {
                    crate::actions::snap_path_point(last, base, self.poly_lasso_angle_mode, false)
                } else {
                    base
                };
                crate::ops::clamp_point_to_document(snapped, self.doc.width(), self.doc.height())
            });
        } else {
            self.poly_lasso_cursor = None;
        }

        // Update AI Zone Polygonal Lasso rubber-band cursor while points are being placed.
        if self.tool == Tool::AiZone
            && self.ai_zone_shape == crate::app::AiZoneShape::Lasso
            && self.ai_zone_lasso_mode == crate::settings::LassoMode::Polygonal
            && !self.ai_zone_poly_points.is_empty()
        {
            self.ai_zone_poly_cursor = response.hover_pos().map(|pos| {
                let raw = self.screen_to_doc(pos);
                let snapped = if self.snap_to_guides {
                    crate::ops::snap_point_to_guides(raw, &self.guides, self.zoom)
                } else {
                    raw
                };
                crate::ops::clamp_point_to_document(snapped, self.doc.width(), self.doc.height())
            });
        } else {
            self.ai_zone_poly_cursor = None;
        }

        // Update FreeformShape rubber-band cursor while points are being placed.
        if self.tool == Tool::FreeformShape && !self.freeform_points.is_empty() {
            let shift_held = ctx.input(|i| i.modifiers.shift);
            self.freeform_cursor = response.hover_pos().map(|pos| {
                let raw = self.screen_to_doc(pos);
                let base = if self.snap_to_guides {
                    crate::ops::snap_point_to_guides(raw, &self.guides, self.zoom)
                } else {
                    raw
                };
                let snapped = if let Some(&last) = self.freeform_points.last() {
                    crate::actions::snap_path_point(
                        last,
                        base,
                        self.freeform_angle_mode,
                        shift_held,
                    )
                } else {
                    base
                };
                crate::ops::clamp_point_to_document(snapped, self.doc.width(), self.doc.height())
            });
        } else {
            self.freeform_cursor = None;
        }

        // Update Path rubber-band cursor while points are being placed.
        if self.tool == Tool::Path && !self.path_points.is_empty() {
            let shift_held = ctx.input(|i| i.modifiers.shift);
            self.path_cursor = response.hover_pos().map(|pos| {
                let raw = self.screen_to_doc(pos);
                let base = if self.snap_to_guides {
                    crate::ops::snap_point_to_guides(raw, &self.guides, self.zoom)
                } else {
                    raw
                };
                let snapped = if let Some(&last) = self.path_points.last() {
                    crate::actions::snap_path_point(last, base, self.path_angle_mode, shift_held)
                } else {
                    base
                };
                crate::ops::clamp_point_to_document(snapped, self.doc.width(), self.doc.height())
            });
        } else {
            self.path_cursor = None;
        }

        // Spacebar-hold panning (global across all tools).
        if self.spacebar_pan_active(ctx) {
            if response.hovered() || response.dragged_by(egui::PointerButton::Primary) {
                let dragging = response.dragged_by(egui::PointerButton::Primary)
                    || self.middle_dragged;
                ctx.set_cursor_icon(if dragging {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                });
            }
            if response.dragged_by(egui::PointerButton::Primary) {
                self.pan_by(response.drag_delta());
            }
            self.finish_released(ctx);
            return;
        }

        if self.paste_transform.is_some() {
            if self.color_popup_pos.is_none() {
                self.interact_paste_transform(ctx, response);
            }
            return;
        }

        // Cursor-Icon.
        if response.hovered() {
            let moved = self.middle_dragged;
            let dragging_sym_axis = matches!(self.drag, Some(DragState::SymmetryAxis));
            let hover_sym_axis_with_alt = self.symmetry_active_for_tool()
                && ctx.input(|i| i.modifiers.alt)
                && response.hover_pos().is_some_and(|p| {
                    p.distance(self.doc_to_screen(self.effective_symmetry_axis())) <= 12.0
                });
            let icon = if moved || dragging_sym_axis {
                egui::CursorIcon::Grabbing
            } else if hover_sym_axis_with_alt {
                egui::CursorIcon::Move
            } else {
                match self.tool {
                    Tool::Brush
                    | Tool::Eraser
                    | Tool::RectSelect
                    | Tool::EllipseSelect
                    | Tool::LassoSelect
                    | Tool::MagicWand
                    | Tool::SmartSelect
                    | Tool::CloneStamp
                    | Tool::Recolor
                    | Tool::Pencil
                    | Tool::FreeformShape
                    | Tool::Fill => egui::CursorIcon::Crosshair,
                    Tool::RectangleShape
                    | Tool::EllipseShape
                    | Tool::LineShape
                    | Tool::CurveShape => egui::CursorIcon::Crosshair,
                    Tool::Text => egui::CursorIcon::Text,
                    Tool::Gradient => egui::CursorIcon::Crosshair,
                    Tool::Move => egui::CursorIcon::Grab,
                    Tool::Eyedropper => egui::CursorIcon::Crosshair,
                    Tool::Zoom => egui::CursorIcon::ZoomIn,
                    Tool::Pan => {
                        if response.dragged_by(egui::PointerButton::Primary) {
                            egui::CursorIcon::Grabbing
                        } else {
                            egui::CursorIcon::Grab
                        }
                    }
                    Tool::MoveSelection => egui::CursorIcon::Move,
                    Tool::Crop => {
                        if let Some(DragState::CropEdit { mode, .. }) = self.drag {
                            crop_edit_cursor(mode, true)
                        } else if let Some(crop_rect) = self.pending_crop
                            && let Some(hover) = response.hover_pos()
                            && let Some(mode) = hit_test_crop(self.screen_rect(crop_rect), hover)
                        {
                            crop_edit_cursor(mode, false)
                        } else {
                            egui::CursorIcon::Crosshair
                        }
                    }
                    Tool::RoundedRect
                    | Tool::Smudge
                    | Tool::BlurBrush
                    | Tool::SharpenBrush
                    | Tool::Dodge
                    | Tool::Burn
                    | Tool::Measure
                    | Tool::Healing
                    | Tool::Path
                    | Tool::Liquify
                    | Tool::AiZone
                    | Tool::Sponge
                    | Tool::PolygonShape => egui::CursorIcon::Crosshair,
                }
            };
            ctx.set_cursor_icon(icon);
        }

        let Some(pointer) = response.interact_pointer_pos() else {
            self.finish_released(ctx);
            return;
        };
        let pointer_doc_point = self.screen_to_doc(pointer);
        let doc_w_i = self.doc.width().max(1) as i32;
        let doc_h_i = self.doc.height().max(1) as i32;
        let wrap_mirrors_active = self.wrap_around_mode && self.wrap_around_draw_mirrors;
        let point_inside = if wrap_mirrors_active {
            pointer_doc_point.x >= -doc_w_i
                && pointer_doc_point.x < doc_w_i * 2
                && pointer_doc_point.y >= -doc_h_i
                && pointer_doc_point.y < doc_h_i * 2
        } else {
            crate::ops::document_contains_point(
                pointer_doc_point,
                self.doc.width(),
                self.doc.height(),
            )
        };
        let raw_doc_point = if self.snap_to_guides {
            crate::ops::snap_point_to_guides(pointer_doc_point, &self.guides, self.zoom)
        } else {
            pointer_doc_point
        };
        let doc_point = if wrap_mirrors_active && point_inside {
            Point::new(
                raw_doc_point.x.rem_euclid(doc_w_i),
                raw_doc_point.y.rem_euclid(doc_h_i),
            )
        } else {
            crate::ops::clamp_point_to_document(raw_doc_point, self.doc.width(), self.doc.height())
        };
        let selection_mode = self.current_selection_mode(ctx);

        let primary = egui::PointerButton::Primary;
        let secondary = egui::PointerButton::Secondary;

        if let Some(lock_label) = self.active_ai_lock_on_current_session()
            && !matches!(
                self.tool,
                Tool::Pan | Tool::Zoom | Tool::Measure | Tool::Eyedropper
            )
        {
            if response.drag_started_by(primary)
                || response.clicked_by(primary)
                || response.drag_started_by(secondary)
                || response.clicked_by(secondary)
            {
                self.status = format!(
                    "AI job running ({lock_label}) — cancel in the top bar to edit this tab."
                );
            }
            return;
        }

        let ruler = crate::app::RULER_THICKNESS;
        if matches!(self.drag, Some(DragState::Guide { .. })) && response.dragged_by(primary) {
            let vertical = matches!(self.drag, Some(DragState::Guide { vertical: true }));
            if let Some(guide) = self.guides.last_mut() {
                guide.position = if vertical {
                    raw_doc_point.x
                } else {
                    raw_doc_point.y
                } as f32;
            }
            self.settings_dirty = true;
            return;
        }
        if self.show_rulers
            && response.drag_started_by(primary)
            && (pointer.x < rect.left() + ruler || pointer.y < rect.top() + ruler)
        {
            let vertical = pointer.x < rect.left() + ruler;
            self.add_guide(
                vertical,
                if vertical {
                    raw_doc_point.x
                } else {
                    raw_doc_point.y
                } as f32,
            );
            self.drag = Some(DragState::Guide { vertical });
            return;
        }

        // Safe Alt+drag repositioning of the symmetry axis handle: normal painting
        // without Alt never grabs or moves the symmetry axis.
        if matches!(self.drag, Some(DragState::SymmetryAxis)) {
            if response.dragged_by(primary) {
                self.set_symmetry_axis(doc_point);
            }
            if response.drag_stopped_by(primary) {
                self.set_symmetry_axis(doc_point);
                self.drag = None;
            }
            self.finish_released(ctx);
            return;
        }
        if self.symmetry_active_for_tool() && ctx.input(|i| i.modifiers.alt) {
            let axis_screen = self.doc_to_screen(self.effective_symmetry_axis());
            if response.drag_started_by(primary) {
                let press_origin = ctx.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
                if press_origin.distance(axis_screen) <= 12.0 {
                    self.drag = Some(DragState::SymmetryAxis);
                    self.set_symmetry_axis(doc_point);
                    return;
                }
            } else if response.clicked_by(primary) && pointer.distance(axis_screen) <= 12.0 {
                return;
            }
        }

        // Brush/eraser: left = primary color, right (brush only) = secondary color.
        let brush_kind = match self.tool {
            Tool::Brush => Some(BrushKind::Paint),
            Tool::Eraser if self.eraser_mode == crate::settings::EraserMode::Brush => {
                Some(BrushKind::Erase)
            }
            _ => None,
        };
        if let Some(kind) = brush_kind {
            let press_start: Option<(Point, bool)> = if response.drag_started_by(primary)
                || (kind == BrushKind::Paint && response.drag_started_by(secondary))
            {
                ctx.input(|i| i.pointer.press_origin()).map(|origin| {
                    let origin_doc = self.screen_to_doc(origin);
                    let origin_inside = if wrap_mirrors_active {
                        origin_doc.x >= -doc_w_i
                            && origin_doc.x < doc_w_i * 2
                            && origin_doc.y >= -doc_h_i
                            && origin_doc.y < doc_h_i * 2
                    } else {
                        crate::ops::document_contains_point(
                            origin_doc,
                            self.doc.width(),
                            self.doc.height(),
                        )
                    };
                    let origin_raw = if self.snap_to_guides {
                        crate::ops::snap_point_to_guides(origin_doc, &self.guides, self.zoom)
                    } else {
                        origin_doc
                    };
                    let origin_pt = if wrap_mirrors_active && origin_inside {
                        Point::new(
                            origin_raw.x.rem_euclid(doc_w_i),
                            origin_raw.y.rem_euclid(doc_h_i),
                        )
                    } else {
                        crate::ops::clamp_point_to_document(
                            origin_raw,
                            self.doc.width(),
                            self.doc.height(),
                        )
                    };
                    (origin_pt, origin_inside)
                })
            } else {
                None
            };

            let color = self.color;
            if response.drag_started_by(primary) {
                let (start_pt, start_inside) = press_start.unwrap_or((doc_point, point_inside));
                if start_inside || point_inside {
                    let begin_pt = if start_inside { start_pt } else { doc_point };
                    self.begin_paint(begin_pt, kind, color);
                    if doc_point != begin_pt {
                        self.continue_paint(doc_point);
                    }
                }
            } else if response.dragged_by(primary) {
                if self.stroke.is_none() && point_inside {
                    self.begin_paint(doc_point, kind, color);
                }
                if self.stroke.is_some() {
                    self.continue_paint(doc_point);
                    if self.brush.airbrush {
                        self.tick_airbrush_spray();
                        ctx.request_repaint_after(std::time::Duration::from_millis(45));
                    }
                }
            } else if response.drag_stopped_by(primary) {
                if self.stroke.is_some() {
                    self.continue_paint(doc_point);
                    self.end_stroke();
                }
            } else if point_inside && response.clicked_by(primary) {
                self.begin_paint(doc_point, kind, color);
                self.end_stroke();
            }

            if kind == BrushKind::Paint {
                let secondary_color = self.color2;
                if response.drag_started_by(secondary) {
                    let (start_pt, start_inside) =
                        press_start.unwrap_or((doc_point, point_inside));
                    if start_inside || point_inside {
                        let begin_pt = if start_inside { start_pt } else { doc_point };
                        self.begin_paint(begin_pt, BrushKind::Paint, secondary_color);
                        if doc_point != begin_pt {
                            self.continue_paint(doc_point);
                        }
                    }
                } else if response.dragged_by(secondary) {
                    if self.stroke.is_none() && point_inside {
                        self.begin_paint(doc_point, BrushKind::Paint, secondary_color);
                    }
                    if self.stroke.is_some() {
                        self.continue_paint(doc_point);
                        if self.brush.airbrush {
                            self.tick_airbrush_spray();
                            ctx.request_repaint_after(std::time::Duration::from_millis(45));
                        }
                    }
                } else if response.drag_stopped_by(secondary) {
                    if self.stroke.is_some() {
                        self.continue_paint(doc_point);
                        self.end_stroke();
                    }
                } else if point_inside && response.clicked_by(secondary) && self.stroke.is_none() {
                    self.begin_paint(doc_point, BrushKind::Paint, secondary_color);
                    self.end_stroke();
                }
            }
        }

        match self.tool {
            _ if self.refine_brush_is_active() => {
                let is_secondary = response.dragged_by(secondary)
                    || response.drag_started_by(secondary)
                    || response.clicked_by(secondary);
                let add = self.resolve_refine_brush_add(selection_mode, is_secondary);
                if point_inside
                    && (response.drag_started_by(primary) || response.drag_started_by(secondary))
                {
                    self.begin_refine_selection_brush(doc_point, add);
                } else if response.dragged_by(primary) || response.dragged_by(secondary) {
                    self.drag_refine_selection_brush(doc_point, add);
                } else if point_inside
                    && (response.clicked_by(primary) || response.clicked_by(secondary))
                {
                    self.begin_refine_selection_brush(doc_point, add);
                    self.end_refine_selection_brush();
                }
                if response.drag_stopped_by(primary) || response.drag_stopped_by(secondary) {
                    self.end_refine_selection_brush();
                }
            }
            Tool::RectSelect | Tool::EllipseSelect => {
                let ellipse = self.tool == Tool::EllipseSelect;
                if response.drag_started_by(primary) {
                    self.drag = Some(DragState::Select {
                        start: doc_point,
                        current: doc_point,
                    });
                } else if response.dragged_by(primary)
                    && let Some(DragState::Select { current, .. }) = self.drag.as_mut()
                {
                    *current = doc_point;
                }
                if response.drag_stopped_by(primary) {
                    self.commit_selection(ellipse, selection_mode);
                } else if response.clicked_by(primary)
                    && selection_mode == SelectionCombineMode::Replace
                {
                    // A click without a drag clears the selection (replace mode only).
                    self.deselect();
                }
                if response.clicked_by(secondary) {
                    self.deselect();
                }
            }
            Tool::LassoSelect => match self.lasso_mode {
                crate::settings::LassoMode::Freehand => {
                    if response.drag_started_by(primary) {
                        self.drag = Some(DragState::Lasso {
                            points: vec![doc_point],
                            current: doc_point,
                        });
                    } else if response.dragged_by(primary)
                        && let Some(DragState::Lasso { points, current }) = self.drag.as_mut()
                    {
                        *current = doc_point;
                        if points.last().is_none_or(|last| *last != doc_point) {
                            points.push(doc_point);
                        }
                    }
                    if response.drag_stopped_by(primary) {
                        self.commit_lasso(selection_mode);
                    } else if response.clicked_by(primary)
                        && selection_mode == SelectionCombineMode::Replace
                    {
                        self.deselect();
                    }
                    if response.clicked_by(secondary) {
                        self.deselect();
                    }
                }
                crate::settings::LassoMode::Polygonal => {
                    let close_to_first = self.poly_lasso_points.len() >= 3
                        && self
                            .doc_to_screen(self.poly_lasso_points[0])
                            .distance(pointer)
                            <= 8.0;
                    let close_to_last = self
                        .poly_lasso_points
                        .last()
                        .is_some_and(|last| self.doc_to_screen(*last).distance(pointer) <= 8.0);
                    if response.double_clicked_by(primary) && (close_to_last || close_to_first) {
                        self.close_poly_lasso(selection_mode);
                    } else if response.clicked_by(primary) {
                        if close_to_first {
                            self.close_poly_lasso(selection_mode);
                        } else {
                            let target = if let Some(&last) = self.poly_lasso_points.last() {
                                let snapped = crate::actions::snap_path_point(
                                    last,
                                    doc_point,
                                    self.poly_lasso_angle_mode,
                                    false,
                                );
                                crate::ops::clamp_point_to_document(
                                    snapped,
                                    self.doc.width(),
                                    self.doc.height(),
                                )
                            } else {
                                doc_point
                            };
                            self.add_poly_lasso_point(target);
                        }
                    }
                    if response.clicked_by(secondary) {
                        if !self.poly_lasso_points.is_empty() {
                            self.undo_last_poly_lasso_point();
                        } else {
                            self.deselect();
                        }
                    }
                }
            },
            Tool::MagicWand => {
                if point_inside && response.clicked_by(primary) {
                    self.apply_magic_wand(doc_point, selection_mode);
                }
                if response.clicked_by(secondary) {
                    self.deselect();
                }
            }
            Tool::SmartSelect => {
                match self.smart_select_settings.sub_mode {
                    crate::smart_select::SmartSelectSubMode::Prompt => {
                        if point_inside && response.drag_started_by(primary) {
                            let press_start = ctx
                                .input(|i| i.pointer.press_origin())
                                .map(|p| {
                                    crate::ops::clamp_point_to_document(
                                        self.screen_to_doc(p),
                                        self.doc.width(),
                                        self.doc.height(),
                                    )
                                })
                                .unwrap_or(doc_point);
                            if let Some(s) = self.smart_select_session.as_mut() {
                                s.box_drag = Some((press_start, doc_point));
                            } else {
                                self.smart_select_settings.pending_box_drag =
                                    Some((press_start, doc_point));
                            }
                        } else if response.dragged_by(primary) {
                            if let Some(s) = self.smart_select_session.as_mut()
                                && let Some((start, _)) = s.box_drag
                            {
                                s.box_drag = Some((start, doc_point));
                            } else if let Some((start, _)) =
                                self.smart_select_settings.pending_box_drag
                            {
                                self.smart_select_settings.pending_box_drag =
                                    Some((start, doc_point));
                            }
                        }
                        if response.drag_stopped_by(primary) {
                            let box_pair = self
                                .smart_select_session
                                .as_mut()
                                .and_then(|s| s.box_drag.take())
                                .or_else(|| self.smart_select_settings.pending_box_drag.take());
                            if let Some((start, end)) = box_pair {
                                self.smart_select_set_box(start, end, selection_mode);
                            }
                        } else if point_inside && response.clicked_by(primary) {
                            let fg = !self.smart_select_settings.prompt_negative;
                            self.smart_select_add_point(doc_point, fg, selection_mode);
                        } else if point_inside && response.clicked_by(secondary) {
                            self.smart_select_add_point(doc_point, false, selection_mode);
                        }
                    }
                    crate::smart_select::SmartSelectSubMode::RefineBrush => {
                        let add = if response.dragged_by(secondary) || response.clicked_by(secondary) {
                            false
                        } else {
                            self.smart_select_settings.refine_add
                        };
                        if point_inside && (response.drag_started_by(primary) || response.drag_started_by(secondary)) {
                            self.begin_refine_selection_brush(doc_point, add);
                        } else if response.dragged_by(primary) || response.dragged_by(secondary) {
                            self.drag_refine_selection_brush(doc_point, add);
                        } else if point_inside && (response.clicked_by(primary) || response.clicked_by(secondary)) {
                            self.begin_refine_selection_brush(doc_point, add);
                            self.end_refine_selection_brush();
                        }
                        if response.drag_stopped_by(primary) || response.drag_stopped_by(secondary) {
                            self.end_refine_selection_brush();
                        }
                    }
                }
            }
            Tool::RectangleShape
            | Tool::EllipseShape
            | Tool::LineShape
            | Tool::CurveShape
            | Tool::RoundedRect
            | Tool::PolygonShape => {
                let shift = ctx.input(|i| i.modifiers.shift);
                let tool = self.tool;
                if point_inside && response.drag_started_by(primary) {
                    let press_start = ctx
                        .input(|i| i.pointer.press_origin())
                        .map(|p| {
                            crate::ops::clamp_point_to_document(
                                self.screen_to_doc(p),
                                self.doc.width(),
                                self.doc.height(),
                            )
                        })
                        .unwrap_or(doc_point);
                    let constrained = if shift {
                        crate::actions::constrain_shape_drag(tool, press_start, doc_point)
                    } else {
                        doc_point
                    };
                    self.drag = Some(DragState::Shape {
                        start: press_start,
                        current: constrained,
                    });
                } else if response.dragged_by(primary)
                    && let Some(DragState::Shape { start, current }) = self.drag.as_mut()
                {
                    *current = if shift {
                        crate::actions::constrain_shape_drag(tool, *start, doc_point)
                    } else {
                        doc_point
                    };
                }
                if response.drag_stopped_by(primary) {
                    if let Some(DragState::Shape { start, current }) = self.drag.as_mut() {
                        *current = if shift {
                            crate::actions::constrain_shape_drag(tool, *start, doc_point)
                        } else {
                            doc_point
                        };
                    }
                    self.commit_shape();
                } else if response.clicked_by(primary) {
                    self.status = "Shape: drag with the mouse button held.".to_owned();
                }
            }
            Tool::Text => {
                if response.clicked_by(primary) {
                    if point_inside {
                        self.open_text_dialog(doc_point);
                    } else {
                        self.status = "Text: click inside the canvas needed.".to_owned();
                    }
                }
            }
            Tool::Gradient => {
                let shift = ctx.input(|i| i.modifiers.shift);
                if point_inside && response.drag_started_by(primary) {
                    let press_start = ctx
                        .input(|i| i.pointer.press_origin())
                        .map(|p| {
                            crate::ops::clamp_point_to_document(
                                self.screen_to_doc(p),
                                self.doc.width(),
                                self.doc.height(),
                            )
                        })
                        .unwrap_or(doc_point);
                    let snapped = if shift {
                        crate::actions::snap_gradient_point(press_start, doc_point)
                    } else {
                        doc_point
                    };
                    self.drag = Some(DragState::Gradient {
                        start: press_start,
                        current: snapped,
                    });
                    self.preview_gradient_drag(press_start, snapped);
                } else if response.dragged_by(primary)
                    && let Some(DragState::Gradient { start, current }) = self.drag.as_mut()
                {
                    let start = *start;
                    let snapped = if shift {
                        crate::actions::snap_gradient_point(start, doc_point)
                    } else {
                        doc_point
                    };
                    if snapped != *current {
                        *current = snapped;
                        self.preview_gradient_drag(start, snapped);
                    }
                }
                if response.drag_stopped_by(primary) {
                    if let Some(DragState::Gradient { start, current }) = self.drag.take() {
                        let snapped = if shift {
                            crate::actions::snap_gradient_point(start, current)
                        } else {
                            current
                        };
                        self.commit_gradient_drag(start, snapped);
                    }
                } else if point_inside && response.clicked_by(primary) {
                    // A click without a drag: point fill with the start color.
                    self.commit_gradient_drag(doc_point, doc_point);
                }
            }
            Tool::CloneStamp => {
                let alt = ctx.input(|i| i.modifiers.alt);
                if point_inside
                    && alt
                    && (response.drag_started_by(primary) || response.clicked_by(primary))
                {
                    // Alt+click only sets the source; nothing is painted.
                    self.set_clone_source(doc_point);
                } else if point_inside && response.drag_started_by(primary) {
                    self.begin_clone_stroke(doc_point);
                } else if response.dragged_by(primary) {
                    self.continue_clone_stroke(doc_point);
                }
                if response.drag_stopped_by(primary) {
                    self.end_clone_stroke();
                } else if point_inside && response.clicked_by(primary) && !alt {
                    // A click without a drag = one stamp dab.
                    self.begin_clone_stroke(doc_point);
                    self.end_clone_stroke();
                }
            }
            Tool::Recolor => {
                if point_inside && response.clicked_by(primary) {
                    // The first click samples the target color.
                    self.sample_recolor_target(doc_point);
                }
                if point_inside && response.drag_started_by(primary) {
                    self.begin_recolor_stroke(doc_point);
                } else if response.dragged_by(primary) {
                    self.continue_recolor_stroke(doc_point);
                }
                if response.drag_stopped_by(primary) {
                    self.end_recolor_stroke();
                }
            }
            Tool::Pencil => {
                if point_inside && response.drag_started_by(primary) {
                    self.begin_pencil(doc_point);
                } else if response.dragged_by(primary) {
                    if self.pencil_last.is_none() && point_inside {
                        self.begin_pencil(doc_point);
                    } else {
                        self.continue_pencil(doc_point);
                    }
                }
                if response.drag_stopped_by(primary) {
                    self.end_pencil();
                } else if point_inside && response.clicked_by(primary) && self.pencil_last.is_none()
                {
                    self.begin_pencil(doc_point);
                    self.end_pencil();
                }

                if point_inside && response.drag_started_by(secondary) {
                    self.begin_pencil_with_color(doc_point, self.color2);
                } else if response.dragged_by(secondary) {
                    if self.pencil_last.is_none() && point_inside {
                        self.begin_pencil_with_color(doc_point, self.color2);
                    } else {
                        self.continue_pencil(doc_point);
                    }
                }
                if response.drag_stopped_by(secondary) {
                    self.end_pencil();
                } else if point_inside
                    && response.clicked_by(secondary)
                    && self.pencil_last.is_none()
                {
                    self.begin_pencil_with_color(doc_point, self.color2);
                    self.end_pencil();
                }
            }
            Tool::FreeformShape => {
                let close_to_first = self.freeform_points.len() >= 3
                    && self
                        .doc_to_screen(self.freeform_points[0])
                        .distance(pointer)
                        <= 8.0;
                let close_to_last = self
                    .freeform_points
                    .last()
                    .is_some_and(|last| self.doc_to_screen(*last).distance(pointer) <= 8.0);
                if response.double_clicked_by(primary) && (close_to_first || close_to_last) {
                    self.close_freeform_shape();
                } else if response.clicked_by(primary) {
                    if close_to_first {
                        self.close_freeform_shape();
                    } else if point_inside {
                        let shift_held = ctx.input(|i| i.modifiers.shift);
                        let target = if let Some(&last) = self.freeform_points.last() {
                            let snapped = crate::actions::snap_path_point(
                                last,
                                doc_point,
                                self.freeform_angle_mode,
                                shift_held,
                            );
                            crate::ops::clamp_point_to_document(
                                snapped,
                                self.doc.width(),
                                self.doc.height(),
                            )
                        } else {
                            doc_point
                        };
                        self.add_freeform_point(target);
                    }
                }
                if response.clicked_by(secondary) {
                    self.undo_last_freeform_point();
                }
                if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.close_freeform_shape();
                }
            }
            Tool::Move => {
                if point_inside && response.drag_started_by(primary) {
                    let selection_started =
                        self.paste_transform.is_none() && self.start_selection_transform();
                    if selection_started {
                        let last = response
                            .interact_pointer_pos()
                            .or_else(|| ctx.input(|input| input.pointer.press_origin()))
                            .unwrap_or(egui::Pos2::ZERO);
                        self.paste_drag = Some(crate::app::PasteTransformDrag::Move { last });
                    } else {
                        self.begin_move(doc_point);
                    }
                } else if response.clicked_by(primary)
                    && point_inside
                    && self.paste_transform.is_none()
                    && self.doc.selection().is_some()
                {
                    let _ = self.start_selection_transform();
                } else if response.dragged_by(primary) && self.paste_transform.is_none() {
                    self.update_move(raw_doc_point);
                }
                if response.drag_stopped_by(primary) && self.paste_transform.is_none() {
                    self.end_move();
                }
            }
            Tool::Fill => {
                if point_inside && response.clicked_by(primary) {
                    self.flood_fill_at(doc_point);
                }
            }
            Tool::Eyedropper => {
                let last_id = egui::Id::new("vpaint_eyedropper_last");
                if response.drag_stopped_by(primary) || response.drag_stopped_by(secondary) {
                    ctx.data_mut(|d| d.remove_temp::<(Point, bool)>(last_id));
                }
                if point_inside {
                    let primary_click =
                        response.clicked_by(primary) || response.drag_started_by(primary);
                    let secondary_click =
                        response.clicked_by(secondary) || response.drag_started_by(secondary);
                    if primary_click {
                        self.pick_color_at_target(doc_point, false);
                        ctx.data_mut(|d| d.insert_temp(last_id, (doc_point, false)));
                    } else if response.dragged_by(primary) {
                        let prev = ctx.data(|d| d.get_temp::<(Point, bool)>(last_id));
                        if prev != Some((doc_point, false)) {
                            self.pick_color_at_target(doc_point, false);
                            ctx.data_mut(|d| d.insert_temp(last_id, (doc_point, false)));
                        }
                    } else if secondary_click {
                        self.pick_color_at_target(doc_point, true);
                        ctx.data_mut(|d| d.insert_temp(last_id, (doc_point, true)));
                    } else if response.dragged_by(secondary) {
                        let prev = ctx.data(|d| d.get_temp::<(Point, bool)>(last_id));
                        if prev != Some((doc_point, true)) {
                            self.pick_color_at_target(doc_point, true);
                            ctx.data_mut(|d| d.insert_temp(last_id, (doc_point, true)));
                        }
                    }
                }
            }
            Tool::Zoom => {
                if response.drag_started_by(primary) {
                    let press_start = ctx
                        .input(|i| i.pointer.press_origin())
                        .map(|p| self.screen_to_doc(p))
                        .unwrap_or(raw_doc_point);
                    self.drag = Some(DragState::ZoomMarquee {
                        start: press_start,
                        current: raw_doc_point,
                    });
                } else if response.dragged_by(primary)
                    && let Some(DragState::ZoomMarquee { current, .. }) = self.drag.as_mut()
                {
                    *current = raw_doc_point;
                }
                if response.drag_stopped_by(primary) {
                    self.commit_zoom_marquee();
                } else if response.clicked_by(primary) {
                    self.zoom_tool_at(pointer, 1.25);
                } else if response.clicked_by(secondary) {
                    self.zoom_tool_at(pointer, 0.8);
                }
            }
            Tool::Pan => {
                if response.dragged_by(primary) {
                    self.pan_by(response.drag_delta());
                }
            }
            Tool::MoveSelection => {
                if point_inside && response.drag_started_by(primary) {
                    self.begin_move_selection(doc_point);
                } else if response.dragged_by(primary) {
                    self.update_move_selection(raw_doc_point);
                }
                if response.drag_stopped_by(primary) {
                    self.end_move_selection();
                }
            }
            Tool::Smudge => {
                if point_inside && response.drag_started_by(primary) {
                    self.begin_smudge(doc_point);
                } else if response.dragged_by(primary) {
                    self.continue_paint(doc_point);
                }
                if response.drag_stopped_by(primary) {
                    self.end_stroke();
                } else if point_inside && response.clicked_by(primary) && self.stroke.is_none() {
                    self.begin_smudge(doc_point);
                    self.end_stroke();
                }
            }
            Tool::BlurBrush | Tool::SharpenBrush | Tool::Dodge | Tool::Burn | Tool::Sponge => {
                let filter = match self.tool {
                    Tool::SharpenBrush => vpaint_core::brush::FilterBrush::Sharpen,
                    Tool::Dodge => vpaint_core::brush::FilterBrush::Dodge,
                    Tool::Burn => vpaint_core::brush::FilterBrush::Burn,
                    Tool::Sponge => vpaint_core::brush::FilterBrush::Sponge(self.sponge_mode),
                    _ => vpaint_core::brush::FilterBrush::Blur,
                };
                if point_inside && response.drag_started_by(primary) {
                    self.begin_filter(doc_point, filter);
                } else if response.dragged_by(primary) {
                    self.continue_paint(doc_point);
                }
                if response.drag_stopped_by(primary) {
                    self.end_stroke();
                } else if point_inside && response.clicked_by(primary) && self.stroke.is_none() {
                    self.begin_filter(doc_point, filter);
                    self.end_stroke();
                }
            }
            Tool::Measure => {
                if response.drag_started_by(primary) {
                    self.measurement = Some((raw_doc_point, raw_doc_point));
                    self.drag = Some(DragState::Measure {
                        start: raw_doc_point,
                    });
                } else if response.dragged_by(primary)
                    && let Some(DragState::Measure { start, .. }) = self.drag.as_ref()
                {
                    let current =
                        crate::ops::snap_measurement_angle(*start, raw_doc_point, self.angle_snap);
                    self.measurement = Some((*start, current));
                    self.drag = Some(DragState::Measure { start: *start });
                }
            }
            Tool::Healing => {
                let alt = ctx.input(|input| input.modifiers.alt);
                let manual_mode = self.healing_mode == crate::settings::HealingMode::Manual;
                if manual_mode
                    && point_inside
                    && alt
                    && (response.drag_started_by(primary) || response.clicked_by(primary))
                {
                    self.set_clone_source(doc_point);
                } else if point_inside && response.drag_started_by(primary) {
                    self.begin_healing(doc_point);
                } else if response.dragged_by(primary) {
                    self.continue_paint(doc_point);
                }
                if response.drag_stopped_by(primary) {
                    self.end_stroke();
                } else if point_inside
                    && response.clicked_by(primary)
                    && !(manual_mode && alt)
                    && self.stroke.is_none()
                {
                    self.begin_healing(doc_point);
                    self.end_stroke();
                }
            }
            Tool::Path => {
                let close_to_last = self
                    .path_points
                    .last()
                    .is_some_and(|last| self.doc_to_screen(*last).distance(pointer) <= 8.0);
                if point_inside
                    && response.double_clicked_by(primary)
                    && self.path_points.len() >= 2
                    && close_to_last
                {
                    self.commit_path();
                } else if response.clicked_by(egui::PointerButton::Secondary) {
                    self.undo_last_path_point();
                } else if point_inside && response.clicked_by(primary) {
                    let shift_held = ctx.input(|i| i.modifiers.shift);
                    let target = if let Some(&last) = self.path_points.last() {
                        let snapped = crate::actions::snap_path_point(
                            last,
                            doc_point,
                            self.path_angle_mode,
                            shift_held,
                        );
                        crate::ops::clamp_point_to_document(
                            snapped,
                            self.doc.width(),
                            self.doc.height(),
                        )
                    } else {
                        doc_point
                    };
                    self.add_path_point(target);
                }
            }
            Tool::Liquify => {
                if point_inside && response.drag_started_by(primary) {
                    self.begin_liquify(doc_point);
                } else if response.dragged_by(primary) {
                    self.continue_paint(doc_point);
                }
                if response.drag_stopped_by(primary) {
                    self.end_stroke();
                } else if point_inside
                    && response.clicked_by(primary)
                    && self.stroke.is_none()
                    && self.liquify_mode != vpaint_core::LiquifyMode::Push
                {
                    self.begin_liquify(doc_point);
                    self.end_stroke();
                }
            }
            Tool::AiZone => {
                let zone_mode = ctx.input(|input| {
                    crate::selection_ui::mode_with_modifiers(self.ai_zone_combine, &input.modifiers)
                });
                match self.ai_zone_shape {
                    crate::app::AiZoneShape::Rect | crate::app::AiZoneShape::Ellipse => {
                        let ellipse = self.ai_zone_shape == crate::app::AiZoneShape::Ellipse;
                        if response.drag_started_by(primary) {
                            self.drag = Some(DragState::AiZoneSelect {
                                start: doc_point,
                                current: doc_point,
                            });
                        } else if response.dragged_by(primary)
                            && let Some(DragState::AiZoneSelect { current, .. }) =
                                self.drag.as_mut()
                        {
                            *current = doc_point;
                        }
                        if response.drag_stopped_by(primary) {
                            self.commit_ai_zone_selection(ellipse, zone_mode);
                        } else if response.clicked_by(primary)
                            && zone_mode == SelectionCombineMode::Replace
                        {
                            self.clear_ai_zone();
                        }
                        if response.clicked_by(secondary) {
                            self.clear_ai_zone();
                        }
                    }
                    crate::app::AiZoneShape::Lasso => match self.ai_zone_lasso_mode {
                        crate::settings::LassoMode::Freehand => {
                            if response.drag_started_by(primary) {
                                self.drag = Some(DragState::AiZoneLasso {
                                    points: vec![doc_point],
                                    current: doc_point,
                                });
                            } else if response.dragged_by(primary)
                                && let Some(DragState::AiZoneLasso { points, current }) =
                                    self.drag.as_mut()
                            {
                                *current = doc_point;
                                if points.last().is_none_or(|last| *last != doc_point) {
                                    points.push(doc_point);
                                }
                            }
                            if response.drag_stopped_by(primary) {
                                self.commit_ai_zone_lasso(zone_mode);
                            } else if response.clicked_by(primary)
                                && zone_mode == SelectionCombineMode::Replace
                            {
                                self.clear_ai_zone();
                            }
                            if response.clicked_by(secondary) {
                                self.clear_ai_zone();
                            }
                        }
                        crate::settings::LassoMode::Polygonal => {
                            let close_to_first = self.ai_zone_poly_points.len() >= 3
                                && self
                                    .doc_to_screen(self.ai_zone_poly_points[0])
                                    .distance(pointer)
                                    <= 8.0;
                            let close_to_last =
                                self.ai_zone_poly_points.last().is_some_and(|last| {
                                    self.doc_to_screen(*last).distance(pointer) <= 8.0
                                });
                            if response.double_clicked_by(primary)
                                && (close_to_last || close_to_first)
                            {
                                self.close_ai_zone_poly(zone_mode);
                            } else if response.clicked_by(primary) {
                                if close_to_first {
                                    self.close_ai_zone_poly(zone_mode);
                                } else {
                                    self.add_ai_zone_poly_point(doc_point);
                                }
                            }
                            if response.clicked_by(secondary) {
                                if !self.ai_zone_poly_points.is_empty() {
                                    self.undo_last_ai_zone_poly_point();
                                } else {
                                    self.clear_ai_zone();
                                }
                            }
                        }
                    },
                }
            }
            Tool::Crop => {
                let doc_w = self.doc.width();
                let doc_h = self.doc.height();
                let crop_cursor = crop_doc_point(raw_doc_point, doc_w, doc_h);
                if response.double_clicked_by(primary)
                    && let Some(crop_rect) = self.pending_crop
                    && self.screen_rect(crop_rect).contains(pointer)
                {
                    self.drag = None;
                    self.apply_pending_crop();
                } else if response.drag_started_by(primary) {
                    let press_origin = ctx.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
                    let start_doc = crop_doc_point(self.screen_to_doc(press_origin), doc_w, doc_h);
                    if let Some(existing) = self.pending_crop
                        && let Some(mode) = hit_test_crop(self.screen_rect(existing), press_origin)
                    {
                        self.drag = Some(DragState::CropEdit {
                            mode,
                            initial: existing,
                            start_doc,
                        });
                        let updated = resize_or_move_crop_rect(
                            existing,
                            mode,
                            start_doc,
                            crop_cursor,
                            self.crop_aspect,
                            doc_w,
                            doc_h,
                        );
                        if updated.width > 0 && updated.height > 0 {
                            self.set_pending_crop(updated);
                        }
                    } else {
                        self.pending_crop = None;
                        self.drag = Some(DragState::Crop {
                            start: start_doc,
                            current: crop_cursor,
                        });
                    }
                } else if response.dragged_by(primary) {
                    match self.drag {
                        Some(DragState::Crop { start, .. }) => {
                            self.drag = Some(DragState::Crop {
                                start,
                                current: crop_cursor,
                            });
                        }
                        Some(DragState::CropEdit {
                            mode,
                            initial,
                            start_doc,
                        }) => {
                            let updated = resize_or_move_crop_rect(
                                initial,
                                mode,
                                start_doc,
                                crop_cursor,
                                self.crop_aspect,
                                doc_w,
                                doc_h,
                            );
                            if updated.width > 0 && updated.height > 0 {
                                self.set_pending_crop(updated);
                            }
                        }
                        _ => {}
                    }
                }
                if response.drag_stopped_by(primary) {
                    if matches!(self.drag, Some(DragState::Crop { .. })) {
                        self.commit_crop();
                    } else if matches!(self.drag, Some(DragState::CropEdit { .. })) {
                        self.drag = None;
                    }
                }
            }
            Tool::Eraser if self.eraser_mode == crate::settings::EraserMode::MagicFlood => {
                if point_inside && response.clicked_by(primary) {
                    self.magic_erase_at(doc_point);
                }
            }
            Tool::Brush | Tool::Eraser => {}
        }

        // Right-click picks a color for every tool that doesn't consume right-click.
        if tool_allows_right_click_eyedropper(self.tool)
            && response.clicked_by(secondary)
            && point_inside
        {
            self.pick_color_at(doc_point);
        }

        self.finish_released(ctx);
    }

    fn interact_paste_transform(&mut self, ctx: &egui::Context, response: &egui::Response) {
        #[derive(Clone, Copy)]
        enum Hit {
            Move,
            Scale(usize),
            Rotate,
        }

        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.cancel_paste_transform();
            return;
        }
        let Some(state) = self.paste_transform.as_ref() else {
            return;
        };
        let frame: Vec<egui::Pos2> = state
            .corners()
            .iter()
            .map(|(x, y)| self.doc_pos_to_screen(*x, *y))
            .collect();
        let mut handles = frame.clone();
        for index in 0..4 {
            handles.push(midpoint(frame[index], frame[(index + 1) % 4]));
        }
        let (hx, hy) = state.rotate_handle(26.0 / self.zoom.max(0.01));
        let rotate = self.doc_pos_to_screen(hx, hy);
        let (cx, cy) = state.center();
        let center = self.doc_pos_to_screen(cx, cy);
        let hit = |pointer: egui::Pos2| {
            if pointer.distance(rotate) <= 12.0 {
                return Some(Hit::Rotate);
            }
            if let Some((index, _)) = handles
                .iter()
                .enumerate()
                .find(|(_, handle)| pointer.distance(**handle) <= 12.0)
            {
                return Some(Hit::Scale(index));
            }
            let mut sign = 0.0_f32;
            for index in 0..4 {
                let a = frame[index];
                let b = frame[(index + 1) % 4];
                let cross = (b.x - a.x) * (pointer.y - a.y) - (b.y - a.y) * (pointer.x - a.x);
                if cross != 0.0 {
                    if sign == 0.0 {
                        sign = cross.signum();
                    } else if sign != cross.signum() {
                        return None;
                    }
                }
            }
            Some(Hit::Move)
        };

        if let Some(pointer) = response.hover_pos() {
            let cursor = match hit(pointer) {
                Some(Hit::Rotate) => egui::CursorIcon::PointingHand,
                Some(Hit::Scale(handle)) => {
                    let point = |index: usize| {
                        if index < 4 {
                            frame[index]
                        } else {
                            let edge = index - 4;
                            midpoint(frame[edge], frame[(edge + 1) % 4])
                        }
                    };
                    let opposite = if handle < 4 {
                        (handle + 2) % 4
                    } else {
                        4 + (handle - 4 + 2) % 4
                    };
                    let delta = point(handle) - point(opposite);
                    if handle >= 4 {
                        if delta.x.abs() >= delta.y.abs() {
                            egui::CursorIcon::ResizeHorizontal
                        } else {
                            egui::CursorIcon::ResizeVertical
                        }
                    } else if delta.x * delta.y >= 0.0 {
                        egui::CursorIcon::ResizeNwSe
                    } else {
                        egui::CursorIcon::ResizeNeSw
                    }
                }
                Some(Hit::Move) => egui::CursorIcon::Move,
                None => egui::CursorIcon::Default,
            };
            ctx.set_cursor_icon(cursor);
        }

        let primary = egui::PointerButton::Primary;
        if response.drag_started_by(primary) {
            let current = response.interact_pointer_pos();
            // `drag_started` is reported only after the movement threshold.
            // Hit testing and the start angle/distance therefore belong to the original
            // press point; move starts at the current point without a jump.
            let Some(pointer) = ctx.input(|input| input.pointer.press_origin()).or(current) else {
                return;
            };
            self.paste_drag = match hit(pointer) {
                Some(Hit::Rotate) => Some(crate::app::PasteTransformDrag::Rotate {
                    start_pointer_angle: (pointer.y - center.y).atan2(pointer.x - center.x),
                    start_angle: self
                        .paste_transform
                        .as_ref()
                        .map_or(0.0, |state| state.angle),
                }),
                Some(Hit::Scale(handle)) => {
                    self.begin_paste_handle_drag(handle);
                    self.paste_drag
                }
                Some(Hit::Move) => Some(crate::app::PasteTransformDrag::Move {
                    last: current.unwrap_or(pointer),
                }),
                None => {
                    self.commit_paste_transform();
                    None
                }
            };
        } else if response.dragged_by(primary)
            && let Some(pointer) = response.interact_pointer_pos()
        {
            if matches!(
                self.paste_drag,
                Some(
                    crate::app::PasteTransformDrag::Scale { .. }
                        | crate::app::PasteTransformDrag::Rotate { .. }
                )
            ) {
                if let Some(state) = self.paste_transform.as_mut() {
                    state.coarse_preview = true;
                }
            }
            match self.paste_drag {
                Some(crate::app::PasteTransformDrag::Move { last }) => {
                    let delta = (pointer - last) / self.zoom.max(0.01);
                    self.move_paste_by(delta.x, delta.y);
                    self.paste_drag = Some(crate::app::PasteTransformDrag::Move { last: pointer });
                }
                Some(crate::app::PasteTransformDrag::Scale { .. }) => {
                    self.drag_paste_handle_to(self.screen_to_doc_float(pointer));
                }
                Some(crate::app::PasteTransformDrag::Rotate {
                    start_pointer_angle,
                    start_angle,
                }) => {
                    let angle = (pointer.y - center.y).atan2(pointer.x - center.x);
                    let target = start_angle + (angle - start_pointer_angle).to_degrees();
                    let current = self
                        .paste_transform
                        .as_ref()
                        .map_or(0.0, |state| state.angle);
                    self.rotate_paste_by(target - current);
                }
                None => {}
            }
        } else if response.clicked_by(primary)
            && !response.drag_stopped_by(primary)
            && self.paste_drag.is_none()
            && let Some(pointer) = response
                .interact_pointer_pos()
                .or_else(|| ctx.input(|input| input.pointer.press_origin()))
            && hit(pointer).is_none()
        {
            self.commit_paste_transform();
        }
        if response.drag_stopped_by(primary) {
            let moving = matches!(
                self.paste_drag,
                Some(crate::app::PasteTransformDrag::Move { .. })
            );
            self.paste_drag = None;
            if let Some(state) = self.paste_transform.as_mut() {
                if moving {
                    state.x = state.x.round();
                    state.y = state.y.round();
                }
                state.coarse_preview = false;
            }
            self.apply_paste_transform();
        }
    }

    pub(crate) fn begin_paste_handle_drag(&mut self, handle: usize) {
        let Some(state) = self.paste_transform.as_ref() else {
            return;
        };
        let corners = state.corners();
        let point = |index: usize| {
            if index < 4 {
                corners[index]
            } else {
                let edge = index - 4;
                (
                    (corners[edge].0 + corners[(edge + 1) % 4].0) / 2.0,
                    (corners[edge].1 + corners[(edge + 1) % 4].1) / 2.0,
                )
            }
        };
        let opposite = if handle < 4 {
            (handle + 2) % 4
        } else {
            4 + (handle - 4 + 2) % 4
        };
        let anchor = point(opposite);
        let current = point(handle);
        self.paste_drag = Some(crate::app::PasteTransformDrag::Scale {
            handle,
            anchor,
            start_vector: (current.0 - anchor.0, current.1 - anchor.1),
            start_scale_x: state.scale_x,
            start_scale_y: state.scale_y,
        });
    }

    pub(crate) fn drag_paste_handle_to(&mut self, pointer: (f32, f32)) {
        let Some(crate::app::PasteTransformDrag::Scale {
            handle,
            anchor,
            start_vector,
            start_scale_x,
            start_scale_y,
        }) = self.paste_drag
        else {
            return;
        };
        let current = (pointer.0 - anchor.0, pointer.1 - anchor.1);
        let denominator = start_vector.0 * start_vector.0 + start_vector.1 * start_vector.1;
        if denominator <= 1e-12 {
            return;
        }
        let factor = (current.0 * start_vector.0 + current.1 * start_vector.1) / denominator;
        let (mut scale_x, mut scale_y) = (start_scale_x, start_scale_y);
        if handle < 4 {
            scale_x *= factor;
            scale_y *= factor;
        } else if handle == 5 || handle == 7 {
            scale_x *= factor;
        } else {
            scale_y *= factor;
        }
        self.set_paste_scale_xy_only(scale_x, scale_y);
        self.anchor_paste_handle(handle, anchor);
        self.apply_paste_transform();
    }

    /// Ends a stroke/drag when the mouse button is released outside the canvas
    /// (`drag_stopped` may not fire then).
    fn finish_released(&mut self, ctx: &egui::Context) {
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let secondary_down = ctx.input(|i| i.pointer.secondary_down());
        if primary_down || secondary_down {
            return;
        }
        self.end_stroke();
        let selection_mode = self.current_selection_mode(ctx);
        let ai_zone_mode = ctx.input(|input| {
            crate::selection_ui::mode_with_modifiers(self.ai_zone_combine, &input.modifiers)
        });
        if matches!(self.drag, Some(DragState::Select { .. })) {
            let ellipse = self.tool == Tool::EllipseSelect;
            self.commit_selection(ellipse, selection_mode);
        } else if matches!(self.drag, Some(DragState::Lasso { .. })) {
            self.commit_lasso(selection_mode);
        } else if matches!(self.drag, Some(DragState::AiZoneSelect { .. })) {
            let ellipse = self.ai_zone_shape == crate::app::AiZoneShape::Ellipse;
            self.commit_ai_zone_selection(ellipse, ai_zone_mode);
        } else if matches!(self.drag, Some(DragState::AiZoneLasso { .. })) {
            self.commit_ai_zone_lasso(ai_zone_mode);
        } else if matches!(self.drag, Some(DragState::Move { .. })) {
            self.end_move();
        } else if matches!(self.drag, Some(DragState::Shape { .. })) {
            self.commit_shape();
        } else if matches!(self.drag, Some(DragState::Crop { .. })) {
            self.commit_crop();
        } else if matches!(self.drag, Some(DragState::ZoomMarquee { .. })) {
            self.commit_zoom_marquee();
        } else if matches!(self.drag, Some(DragState::Gradient { .. })) {
            self.commit_gradient();
        } else if matches!(self.drag, Some(DragState::MoveSelection { .. })) {
            self.end_move_selection();
        } else if matches!(
            self.drag,
            Some(DragState::Guide { .. })
                | Some(DragState::Measure { .. })
                | Some(DragState::CropEdit { .. })
                | Some(DragState::SymmetryAxis)
        ) {
            self.drag = None;
        }
        if self.clone_stroke.is_some() {
            self.end_clone_stroke();
        }
        if self.recolor_stroke.is_some() {
            self.end_recolor_stroke();
        }
        if self.pencil_last.is_some() {
            self.end_pencil();
        }
    }

    /// Effective selection combine mode, including Shift/Alt modifiers.
    fn current_selection_mode(&self, ctx: &egui::Context) -> SelectionCombineMode {
        let modifiers = ctx.input(|i| i.modifiers);
        crate::selection_ui::mode_with_modifiers(self.selection_mode, &modifiers)
    }
}
