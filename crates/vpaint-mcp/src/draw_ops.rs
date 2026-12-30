//! Batch drawing operations for the `draw` MCP tool, reusing `vpaint-core`
//! brush, shape, gradient, and flood-fill primitives directly.

use serde_json::Value;
use vpaint_core::brush::{BrushKind, BrushSettings, paint_line, stamp};
use vpaint_core::geom::{Point, Rect};
use vpaint_core::gradient::{GradientKind, GradientOptions, paint_gradient};
use vpaint_core::shapes::{
    CURVE_MAX_SEGMENTS, CURVE_MIN_SEGMENTS, ShapeOptions, ShapeStyle, paint_curve_shape,
    paint_ellipse, paint_line_shape, paint_polygon_shape, paint_polyline_styled, paint_rect,
    paint_rounded_rect,
};
use vpaint_core::{
    BlendMode, MagicWandOptions, Rgba8, Selection, Surface, apply_masked, blend_over,
};

/// Maximum number of drawing operations allowed in a single `draw` call.
pub const MAX_DRAW_OPS: usize = 128;
/// Maximum allowed brush or eraser stroke radius in pixels.
pub const MAX_BRUSH_RADIUS: f32 = 1024.0;
/// Maximum allowed line or curve stroke width in pixels.
pub const MAX_STROKE_WIDTH: f32 = 2048.0;
/// Maximum number of `[x, y]` points allowed in a single stroke or polygon.
pub const MAX_POINTS_COUNT: usize = 4096;

/// Applies an ordered list of JSON drawing operations onto a clone of `base`,
/// optionally compositing through `mask` via [`vpaint_core::apply_masked`].
///
/// Returns `(result_surface, op_names_summary)`.
pub fn execute_draw_batch(
    base: &Surface,
    raw_ops: &[Value],
    mask: Option<&Selection>,
) -> Result<(Surface, Vec<String>), String> {
    if raw_ops.is_empty() || raw_ops.len() > MAX_DRAW_OPS {
        return Err(format!(
            "`ops` must contain between 1 and {MAX_DRAW_OPS} operations (got {})",
            raw_ops.len()
        ));
    }

    let mut drawn = base.clone();
    let mut op_names = Vec::with_capacity(raw_ops.len());

    for (idx, val) in raw_ops.iter().enumerate() {
        let obj = val
            .as_object()
            .ok_or_else(|| format!("ops[{idx}] must be a JSON object"))?;
        let op = obj
            .get("op")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("ops[{idx}] missing required string field `op`"))?;

        apply_one_op(&mut drawn, idx, &op, val)?;
        op_names.push(op);
    }

    let result = match mask {
        Some(sel) if sel.width() == base.width() && sel.height() == base.height() => {
            apply_masked(base, &drawn, Some(sel))
        }
        _ => drawn,
    };

    Ok((result, op_names))
}

fn apply_one_op(surface: &mut Surface, idx: usize, op: &str, val: &Value) -> Result<(), String> {
    match op {
        "brush_stroke" => op_brush_stroke(surface, idx, val, BrushKind::Paint),
        "eraser_stroke" => op_brush_stroke(surface, idx, val, BrushKind::Erase),
        "line" => op_line(surface, idx, val),
        "curve" => op_curve(surface, idx, val),
        "rect" => op_rect(surface, idx, val),
        "rounded_rect" => op_rounded_rect(surface, idx, val),
        "ellipse" => op_ellipse(surface, idx, val),
        "polygon" => op_polygon(surface, idx, val),
        "gradient" => op_gradient(surface, idx, val),
        "flood_fill" => op_flood_fill(surface, idx, val),
        other => Err(format!(
            "ops[{idx}]: unknown op `{other}` (expected brush_stroke, eraser_stroke, line, curve, rect, rounded_rect, ellipse, polygon, gradient, or flood_fill)"
        )),
    }
}

fn op_brush_stroke(
    surface: &mut Surface,
    idx: usize,
    val: &Value,
    kind: BrushKind,
) -> Result<(), String> {
    let points = parse_points(val, "points", idx, 1)?;
    let color = match kind {
        BrushKind::Paint => parse_required_rgba(val, "color", idx)?,
        BrushKind::Erase => Rgba8::TRANSPARENT,
    };
    let default_radius = match kind {
        BrushKind::Paint => 6.0,
        BrushKind::Erase => 10.0,
    };
    let radius = parse_opt_f32(val, "radius", default_radius, idx)?;
    if !radius.is_finite() || radius <= 0.0 || radius > MAX_BRUSH_RADIUS {
        return Err(format!(
            "ops[{idx}]: `radius` must be in (0.0, {MAX_BRUSH_RADIUS}] (got {radius})"
        ));
    }
    let hardness = parse_opt_f32(val, "hardness", 0.8, idx)?;
    if !hardness.is_finite() || !(0.0..=1.0).contains(&hardness) {
        return Err(format!(
            "ops[{idx}]: `hardness` must be in 0.0..=1.0 (got {hardness})"
        ));
    }
    let opacity = parse_opt_f32(val, "opacity", 1.0, idx)?;
    if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
        return Err(format!(
            "ops[{idx}]: `opacity` must be in 0.0..=1.0 (got {opacity})"
        ));
    }

    let settings = BrushSettings {
        radius,
        hardness,
        opacity,
        ..BrushSettings::default()
    };

    if points.len() == 1 {
        stamp(surface, None, color, &settings, kind, points[0]);
    } else {
        for pair in points.windows(2) {
            paint_line(surface, None, color, &settings, kind, pair[0], pair[1]);
        }
    }
    Ok(())
}

fn op_line(surface: &mut Surface, idx: usize, val: &Value) -> Result<(), String> {
    let x0 = parse_req_coord_i32(val, "x0", idx)?;
    let y0 = parse_req_coord_i32(val, "y0", idx)?;
    let x1 = parse_req_coord_i32(val, "x1", idx)?;
    let y1 = parse_req_coord_i32(val, "y1", idx)?;
    let color = parse_required_rgba(val, "color", idx)?;
    let width = parse_opt_f32(val, "width", 2.0, idx)?;
    if !width.is_finite() || width <= 0.0 || width > MAX_STROKE_WIDTH {
        return Err(format!(
            "ops[{idx}]: `width` must be in (0.0, {MAX_STROKE_WIDTH}] (got {width})"
        ));
    }
    paint_line_shape(
        surface,
        None,
        Point::new(x0, y0),
        Point::new(x1, y1),
        color,
        width,
    );
    Ok(())
}

fn op_curve(surface: &mut Surface, idx: usize, val: &Value) -> Result<(), String> {
    let x0 = parse_req_f32(val, "x0", idx)?;
    let y0 = parse_req_f32(val, "y0", idx)?;
    let x1 = parse_req_f32(val, "x1", idx)?;
    let y1 = parse_req_f32(val, "y1", idx)?;
    let color = parse_required_rgba(val, "color", idx)?;
    let width = parse_opt_f32(val, "width", 2.0, idx)?;
    if !width.is_finite() || width <= 0.0 || width > MAX_STROKE_WIDTH {
        return Err(format!(
            "ops[{idx}]: `width` must be in (0.0, {MAX_STROKE_WIDTH}] (got {width})"
        ));
    }

    // If `cx`/`cy` are omitted but `bend` is given, delegate directly to `paint_curve_shape`.
    if val.get("cx").is_none()
        && val.get("cy").is_none()
        && let Some(bend) = val.get("bend").and_then(Value::as_f64)
    {
        let _ = paint_curve_shape(
            surface,
            None,
            Point::new(x0.round() as i32, y0.round() as i32),
            Point::new(x1.round() as i32, y1.round() as i32),
            bend as f32,
            color,
            width,
        );
        return Ok(());
    }

    let cx = parse_req_f32(val, "cx", idx)?;
    let cy = parse_req_f32(val, "cy", idx)?;
    let cx2_opt = val.get("cx2").filter(|v| !v.is_null());
    let cy2_opt = val.get("cy2").filter(|v| !v.is_null());
    if cx2_opt.is_some() != cy2_opt.is_some() {
        return Err(format!(
            "ops[{idx}]: cubic curve requires both `cx2` and `cy2` (or neither for quadratic)"
        ));
    }

    let sampled: Vec<Point> = if let (Some(vx2), Some(vy2)) = (cx2_opt, cy2_opt) {
        let cx2 = vx2
            .as_f64()
            .map(|v| v as f32)
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("ops[{idx}]: `cx2` must be a finite number"))?;
        let cy2 = vy2
            .as_f64()
            .map(|v| v as f32)
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("ops[{idx}]: `cy2` must be a finite number"))?;
        let poly_len =
            ((cx - x0).hypot(cy - y0) + (cx2 - cx).hypot(cy2 - cy) + (x1 - cx2).hypot(y1 - cy2))
                .ceil();
        let segments = if poly_len.is_finite() {
            (poly_len as u32).clamp(CURVE_MIN_SEGMENTS, CURVE_MAX_SEGMENTS) as usize
        } else {
            CURVE_MAX_SEGMENTS as usize
        };
        let mut pts = Vec::with_capacity(segments + 1);
        for i in 0..=segments {
            let t = i as f32 / segments as f32;
            let mt = 1.0 - t;
            let mt2 = mt * mt;
            let t2 = t * t;
            let px = mt2 * mt * x0 + 3.0 * mt2 * t * cx + 3.0 * mt * t2 * cx2 + t2 * t * x1;
            let py = mt2 * mt * y0 + 3.0 * mt2 * t * cy + 3.0 * mt * t2 * cy2 + t2 * t * y1;
            pts.push(Point::new(px.round() as i32, py.round() as i32));
        }
        pts
    } else {
        let poly_len = ((cx - x0).hypot(cy - y0) + (x1 - cx).hypot(y1 - cy)).ceil();
        let segments = if poly_len.is_finite() {
            (poly_len as u32).clamp(CURVE_MIN_SEGMENTS, CURVE_MAX_SEGMENTS) as usize
        } else {
            CURVE_MAX_SEGMENTS as usize
        };
        let mut pts = Vec::with_capacity(segments + 1);
        for i in 0..=segments {
            let t = i as f32 / segments as f32;
            let mt = 1.0 - t;
            let px = mt * mt * x0 + 2.0 * mt * t * cx + t * t * x1;
            let py = mt * mt * y0 + 2.0 * mt * t * cy + t * t * y1;
            pts.push(Point::new(px.round() as i32, py.round() as i32));
        }
        pts
    };

    let _ = paint_polyline_styled(
        surface,
        None,
        &sampled,
        color,
        color,
        ShapeStyle::Filled,
        width,
    );
    Ok(())
}

fn op_rect(surface: &mut Surface, idx: usize, val: &Value) -> Result<(), String> {
    let x = parse_req_coord_i32(val, "x", idx)?;
    let y = parse_req_coord_i32(val, "y", idx)?;
    let width = parse_req_u32(val, "width", idx)?;
    let height = parse_req_u32(val, "height", idx)?;
    if width == 0 || height == 0 {
        return Err(format!("ops[{idx}]: rect `width` and `height` must be > 0"));
    }
    let fill = parse_optional_rgba(val, "fill", idx)?;
    let stroke = parse_optional_rgba(val, "stroke", idx)?;
    if fill.is_none() && stroke.is_none() {
        return Err(format!(
            "ops[{idx}]: rect requires at least one of `fill` or `stroke`"
        ));
    }
    let stroke_width = parse_opt_f32(val, "stroke_width", 2.0, idx)?;
    let rect = Rect::new(x, y, width, height);
    if let Some(c) = fill {
        paint_rect(surface, None, rect, c, ShapeOptions::filled());
    }
    if let Some(c) = stroke {
        paint_rect(surface, None, rect, c, ShapeOptions::outline(stroke_width));
    }
    Ok(())
}

fn op_rounded_rect(surface: &mut Surface, idx: usize, val: &Value) -> Result<(), String> {
    let x = parse_req_coord_i32(val, "x", idx)?;
    let y = parse_req_coord_i32(val, "y", idx)?;
    let width = parse_req_u32(val, "width", idx)?;
    let height = parse_req_u32(val, "height", idx)?;
    if width == 0 || height == 0 {
        return Err(format!(
            "ops[{idx}]: rounded_rect `width` and `height` must be > 0"
        ));
    }
    let radius = parse_opt_f32(val, "radius", 8.0, idx)?;
    if !radius.is_finite() || radius < 0.0 {
        return Err(format!(
            "ops[{idx}]: rounded_rect `radius` must be >= 0.0 (got {radius})"
        ));
    }
    let fill = parse_optional_rgba(val, "fill", idx)?;
    let stroke = parse_optional_rgba(val, "stroke", idx)?;
    if fill.is_none() && stroke.is_none() {
        return Err(format!(
            "ops[{idx}]: rounded_rect requires at least one of `fill` or `stroke`"
        ));
    }
    let stroke_width = parse_opt_f32(val, "stroke_width", 2.0, idx)?;
    let rect = Rect::new(x, y, width, height);
    if let Some(c) = fill {
        paint_rounded_rect(surface, None, rect, c, ShapeOptions::filled(), radius);
    }
    if let Some(c) = stroke {
        paint_rounded_rect(
            surface,
            None,
            rect,
            c,
            ShapeOptions::outline(stroke_width),
            radius,
        );
    }
    Ok(())
}

fn op_ellipse(surface: &mut Surface, idx: usize, val: &Value) -> Result<(), String> {
    let cx = parse_req_f32(val, "cx", idx)?;
    let cy = parse_req_f32(val, "cy", idx)?;
    let rx = parse_req_f32(val, "rx", idx)?;
    let ry = parse_req_f32(val, "ry", idx)?;
    if rx <= 0.0 || ry <= 0.0 {
        return Err(format!(
            "ops[{idx}]: ellipse `rx` and `ry` must be > 0.0 (got rx={rx}, ry={ry})"
        ));
    }
    let fill = parse_optional_rgba(val, "fill", idx)?;
    let stroke = parse_optional_rgba(val, "stroke", idx)?;
    if fill.is_none() && stroke.is_none() {
        return Err(format!(
            "ops[{idx}]: ellipse requires at least one of `fill` or `stroke`"
        ));
    }
    let stroke_width = parse_opt_f32(val, "stroke_width", 2.0, idx)?;
    let rect = Rect::new(
        (cx - rx).round() as i32,
        (cy - ry).round() as i32,
        (rx * 2.0).round().max(1.0) as u32,
        (ry * 2.0).round().max(1.0) as u32,
    );
    if let Some(c) = fill {
        paint_ellipse(surface, None, rect, c, ShapeOptions::filled());
    }
    if let Some(c) = stroke {
        paint_ellipse(surface, None, rect, c, ShapeOptions::outline(stroke_width));
    }
    Ok(())
}

fn op_polygon(surface: &mut Surface, idx: usize, val: &Value) -> Result<(), String> {
    let points = parse_points(val, "points", idx, 3)?;
    let fill = parse_optional_rgba(val, "fill", idx)?;
    let stroke = parse_optional_rgba(val, "stroke", idx)?;
    if fill.is_none() && stroke.is_none() {
        return Err(format!(
            "ops[{idx}]: polygon requires at least one of `fill` or `stroke`"
        ));
    }
    let stroke_width = parse_opt_f32(val, "stroke_width", 2.0, idx)?;
    if let Some(c) = fill {
        let _ = paint_polygon_shape(surface, None, &points, c, true, stroke_width);
    }
    if let Some(c) = stroke {
        let _ = paint_polygon_shape(surface, None, &points, c, false, stroke_width);
    }
    Ok(())
}

fn op_gradient(surface: &mut Surface, idx: usize, val: &Value) -> Result<(), String> {
    let kind = match val.get("kind").and_then(Value::as_str) {
        None => GradientKind::Linear,
        Some(s) => match s.trim().to_ascii_lowercase().as_str() {
            "linear" => GradientKind::Linear,
            "radial" => GradientKind::Radial,
            "conical" => GradientKind::Conical,
            "reflected" | "linear_reflected" => GradientKind::LinearReflected,
            "diamond" => GradientKind::Diamond,
            "spiral_clockwise" => GradientKind::SpiralClockwise,
            "spiral_anticlockwise" => GradientKind::SpiralAnticlockwise,
            other => {
                return Err(format!(
                    "ops[{idx}]: invalid gradient `kind` `{other}` (expected linear, radial, conical, or reflected)"
                ));
            }
        },
    };
    let x0 = parse_req_coord_i32(val, "x0", idx)?;
    let y0 = parse_req_coord_i32(val, "y0", idx)?;
    let x1 = parse_req_coord_i32(val, "x1", idx)?;
    let y1 = parse_req_coord_i32(val, "y1", idx)?;
    let start_color = parse_required_rgba(val, "start_color", idx)?;
    let end_color = parse_required_rgba(val, "end_color", idx)?;
    let opacity = parse_opt_f32(val, "opacity", 1.0, idx)?;
    if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
        return Err(format!(
            "ops[{idx}]: gradient `opacity` must be in 0.0..=1.0 (got {opacity})"
        ));
    }
    let options = GradientOptions::new(
        kind,
        start_color.scaled_alpha(opacity),
        end_color.scaled_alpha(opacity),
    );
    paint_gradient(
        surface,
        None,
        Point::new(x0, y0),
        Point::new(x1, y1),
        options,
    );
    Ok(())
}

fn op_flood_fill(surface: &mut Surface, idx: usize, val: &Value) -> Result<(), String> {
    let x = parse_req_coord_i32(val, "x", idx)?;
    let y = parse_req_coord_i32(val, "y", idx)?;
    let seed = Point::new(x, y);
    if surface.get(seed).is_none() {
        return Err(format!(
            "ops[{idx}]: flood_fill seed ({x}, {y}) is outside surface bounds ({}x{})",
            surface.width(),
            surface.height()
        ));
    }
    let color = parse_required_rgba(val, "color", idx)?;
    let tolerance = match val.get("tolerance").filter(|v| !v.is_null()) {
        None => 16u8,
        Some(v) => v
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| {
                format!("ops[{idx}]: flood_fill `tolerance` must be an integer 0..=255")
            })?,
    };
    let contiguous = val
        .get("contiguous")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mode = if contiguous {
        MagicWandOptions::Contiguous
    } else {
        MagicWandOptions::Global
    };
    let region = vpaint_core::magic_wand(surface, seed, tolerance, mode);
    let mask_bytes = region.mask();
    let pixels = surface.pixels_mut();
    for (px, &cov) in pixels.iter_mut().zip(mask_bytes.iter()) {
        if cov == 0 {
            continue;
        }
        if color.a == 0 {
            *px = Rgba8::TRANSPARENT;
        } else {
            *px = blend_over(*px, color, BlendMode::Normal, f32::from(cov) / 255.0);
        }
    }
    Ok(())
}

fn parse_req_f32(val: &Value, key: &str, idx: usize) -> Result<f32, String> {
    val.get(key)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("ops[{idx}]: missing finite numeric field `{key}`"))
}

fn parse_opt_f32(val: &Value, key: &str, default: f32, idx: usize) -> Result<f32, String> {
    match val.get(key).filter(|v| !v.is_null()) {
        None => Ok(default),
        Some(v) => v
            .as_f64()
            .map(|n| n as f32)
            .filter(|n| n.is_finite())
            .ok_or_else(|| format!("ops[{idx}]: `{key}` must be a finite number")),
    }
}

fn parse_req_coord_i32(val: &Value, key: &str, idx: usize) -> Result<i32, String> {
    let f = parse_req_f32(val, key, idx)?;
    Ok(f.round() as i32)
}

fn parse_req_u32(val: &Value, key: &str, idx: usize) -> Result<u32, String> {
    val.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| format!("ops[{idx}]: missing non-negative integer field `{key}`"))
}

fn parse_required_rgba(val: &Value, key: &str, idx: usize) -> Result<Rgba8, String> {
    parse_optional_rgba(val, key, idx)?
        .ok_or_else(|| format!("ops[{idx}]: missing required RGBA array `{key}` ([r, g, b, a])"))
}

fn parse_optional_rgba(val: &Value, key: &str, idx: usize) -> Result<Option<Rgba8>, String> {
    let Some(v) = val.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let arr = v
        .as_array()
        .ok_or_else(|| format!("ops[{idx}]: `{key}` must be an array [r, g, b, a]"))?;
    if arr.len() != 4 {
        return Err(format!(
            "ops[{idx}]: `{key}` must have 4 elements [r, g, b, a] (got {})",
            arr.len()
        ));
    }
    let mut ch = [0u8; 4];
    for (i, item) in arr.iter().enumerate() {
        ch[i] = item
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| format!("ops[{idx}]: `{key}[{i}]` must be an integer 0..=255"))?;
    }
    Ok(Some(Rgba8::new(ch[0], ch[1], ch[2], ch[3])))
}

/// Parses a JSON array of `[x, y]` coordinate pairs into [`Point`]s.
pub fn parse_points_array(val: &Value, key: &str, min_len: usize) -> Result<Vec<Point>, String> {
    let arr = val
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing required array `{key}` of [x, y] points"))?;
    if arr.len() < min_len {
        return Err(format!(
            "`{key}` requires at least {min_len} point(s) (got {})",
            arr.len()
        ));
    }
    if arr.len() > MAX_POINTS_COUNT {
        return Err(format!(
            "`{key}` exceeds maximum of {MAX_POINTS_COUNT} points (got {})",
            arr.len()
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let pair = item
            .as_array()
            .filter(|p| p.len() == 2)
            .ok_or_else(|| format!("`{key}[{i}]` must be a 2-element array [x, y]"))?;
        let x = pair[0]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("`{key}[{i}][0]` must be a finite number"))?;
        let y = pair[1]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("`{key}[{i}][1]` must be a finite number"))?;
        out.push(Point::new(x.round() as i32, y.round() as i32));
    }
    Ok(out)
}

fn parse_points(val: &Value, key: &str, idx: usize, min_len: usize) -> Result<Vec<Point>, String> {
    parse_points_array(val, key, min_len).map_err(|err| format!("ops[{idx}]: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn draw_all_primitives_and_mask_clipping() {
        let base = Surface::transparent(64, 64);
        let ops = vec![
            json!({
                "op": "gradient",
                "kind": "linear",
                "x0": 0, "y0": 0, "x1": 63, "y1": 0,
                "start_color": [10, 20, 40, 255],
                "end_color": [200, 220, 255, 255]
            }),
            json!({
                "op": "rect",
                "x": 4, "y": 4, "width": 20, "height": 16,
                "fill": [255, 0, 0, 255],
                "stroke": [255, 255, 255, 255],
                "stroke_width": 2.0
            }),
            json!({
                "op": "rounded_rect",
                "x": 30, "y": 4, "width": 24, "height": 18,
                "radius": 6.0,
                "fill": [0, 200, 80, 255]
            }),
            json!({
                "op": "ellipse",
                "cx": 16, "cy": 44, "rx": 10, "ry": 8,
                "fill": [0, 100, 255, 255],
                "stroke": [255, 255, 0, 255],
                "stroke_width": 1.5
            }),
            json!({
                "op": "polygon",
                "points": [[36, 30], [58, 34], [48, 56]],
                "fill": [240, 120, 200, 255]
            }),
            json!({
                "op": "line",
                "x0": 0, "y0": 60, "x1": 63, "y1": 60,
                "color": [255, 255, 255, 255],
                "width": 2.0
            }),
            json!({
                "op": "curve",
                "x0": 2, "y0": 28, "cx": 32, "cy": 10, "x1": 60, "y1": 28,
                "color": [255, 200, 0, 255],
                "width": 2.0
            }),
            json!({
                "op": "brush_stroke",
                "points": [[10, 10], [20, 14], [28, 12]],
                "color": [0, 0, 0, 255],
                "radius": 3.0,
                "hardness": 1.0
            }),
            json!({
                "op": "eraser_stroke",
                "points": [[5, 5], [10, 5]],
                "radius": 2.0,
                "hardness": 1.0,
                "opacity": 1.0
            }),
        ];

        let (res, names) = execute_draw_batch(&base, &ops, None).unwrap();
        assert_eq!(names.len(), 9);
        // Eraser cleared (5, 5) to alpha 0.
        assert_eq!(res.get(Point::new(5, 5)).unwrap().a, 0);
        // Rounded rect center (42, 13) is green.
        assert_eq!(
            res.get(Point::new(42, 13)).unwrap(),
            Rgba8::new(0, 200, 80, 255)
        );
        // Ellipse center (16, 44) is blue.
        assert_eq!(
            res.get(Point::new(16, 44)).unwrap(),
            Rgba8::new(0, 100, 255, 255)
        );

        // Masked draw only modifies inside the mask.
        let mask = Selection::rectangle(64, 64, Rect::new(0, 0, 32, 64));
        let fill_ops = vec![json!({
            "op": "rect",
            "x": 0, "y": 0, "width": 64, "height": 64,
            "fill": [255, 255, 255, 255]
        })];
        let (masked, _) = execute_draw_batch(&base, &fill_ops, Some(&mask)).unwrap();
        assert_eq!(masked.get(Point::new(10, 10)).unwrap(), Rgba8::WHITE);
        assert_eq!(masked.get(Point::new(50, 10)).unwrap(), Rgba8::TRANSPARENT);
    }

    #[test]
    fn flood_fill_contiguous_and_global() {
        // Two separate red squares on black background.
        let mut base = Surface::new(32, 16, Rgba8::BLACK);
        base.fill_rect(Rect::new(2, 2, 6, 6), Rgba8::RED);
        base.fill_rect(Rect::new(20, 2, 6, 6), Rgba8::RED);

        let (contig, _) = execute_draw_batch(
            &base,
            &[json!({
                "op": "flood_fill",
                "x": 4, "y": 4,
                "color": [0, 255, 0, 255],
                "tolerance": 8,
                "contiguous": true
            })],
            None,
        )
        .unwrap();
        assert_eq!(contig.get(Point::new(4, 4)).unwrap(), Rgba8::GREEN);
        assert_eq!(contig.get(Point::new(22, 4)).unwrap(), Rgba8::RED);

        let (global, _) = execute_draw_batch(
            &base,
            &[json!({
                "op": "flood_fill",
                "x": 4, "y": 4,
                "color": [0, 0, 255, 255],
                "tolerance": 8,
                "contiguous": false
            })],
            None,
        )
        .unwrap();
        assert_eq!(global.get(Point::new(4, 4)).unwrap(), Rgba8::BLUE);
        assert_eq!(global.get(Point::new(22, 4)).unwrap(), Rgba8::BLUE);
    }

    #[test]
    fn rejects_excessive_radius_width_and_point_counts() {
        let base = Surface::transparent(32, 32);

        let err_brush = execute_draw_batch(
            &base,
            &[json!({
                "op": "brush_stroke",
                "points": [[4, 4]],
                "color": [255, 0, 0, 255],
                "radius": MAX_BRUSH_RADIUS + 1.0
            })],
            None,
        )
        .unwrap_err();
        assert!(err_brush.contains("radius"), "{err_brush}");

        let err_eraser = execute_draw_batch(
            &base,
            &[json!({
                "op": "eraser_stroke",
                "points": [[4, 4]],
                "radius": MAX_BRUSH_RADIUS + 1.0
            })],
            None,
        )
        .unwrap_err();
        assert!(err_eraser.contains("radius"), "{err_eraser}");

        let err_curve = execute_draw_batch(
            &base,
            &[json!({
                "op": "curve",
                "x0": 0, "y0": 0, "cx": 10, "cy": 10, "x1": 20, "y1": 0,
                "color": [255, 255, 255, 255],
                "width": MAX_STROKE_WIDTH + 1.0
            })],
            None,
        )
        .unwrap_err();
        assert!(err_curve.contains("width"), "{err_curve}");

        let too_many_pts: Vec<Value> = (0..=MAX_POINTS_COUNT).map(|i| json!([i, 0])).collect();
        let err_pts =
            parse_points_array(&json!({ "points": too_many_pts }), "points", 1).unwrap_err();
        assert!(err_pts.contains("maximum"), "{err_pts}");
    }
}
