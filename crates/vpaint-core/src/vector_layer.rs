//! Editable Vector Layers & SVG Export (Krita vector layer parity).

use serde::{Deserialize, Serialize};

use crate::{
    color::Rgba8,
    geom::{Point, Rect},
    shapes::{ShapeOptions, ShapeStyle, paint_ellipse, paint_line_shape_styled, paint_polygon_shape, paint_rounded_rect},
    surface::Surface,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorObjectKind {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        corner_radius: f32,
    },
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
    },
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    },
    Polygon {
        points: Vec<(f32, f32)>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorObject {
    pub name: String,
    pub kind: VectorObjectKind,
    pub fill: Option<Rgba8>,
    pub stroke: Option<Rgba8>,
    pub stroke_width: f32,
    pub visible: bool,
}

impl VectorObject {
    pub fn label(&self) -> &'static str {
        match self.kind {
            VectorObjectKind::Rect { .. } => "Rect",
            VectorObjectKind::Ellipse { .. } => "Ellipse",
            VectorObjectKind::Line { .. } => "Line",
            VectorObjectKind::Polygon { .. } => "Polygon",
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match &mut self.kind {
            VectorObjectKind::Rect { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            VectorObjectKind::Ellipse { cx, cy, .. } => {
                *cx += dx;
                *cy += dy;
            }
            VectorObjectKind::Line { x0, y0, x1, y1 } => {
                *x0 += dx;
                *y0 += dy;
                *x1 += dx;
                *y1 += dy;
            }
            VectorObjectKind::Polygon { points } => {
                for p in points {
                    p.0 += dx;
                    p.1 += dy;
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VectorLayer {
    pub objects: Vec<VectorObject>,
}

impl VectorLayer {
    /// Rasterize all visible vector objects onto a clean transparent `Surface`.
    pub fn rasterize(&self, width: u32, height: u32) -> Surface {
        let mut out = Surface::transparent(width, height);
        for obj in &self.objects {
            if !obj.visible {
                continue;
            }
            let sw = obj.stroke_width.clamp(1.0, 64.0);
            match &obj.kind {
                VectorObjectKind::Rect {
                    x,
                    y,
                    width: rw,
                    height: rh,
                    corner_radius,
                } => {
                    let rect = Rect::new(
                        x.round() as i32,
                        y.round() as i32,
                        rw.max(1.0).round() as u32,
                        rh.max(1.0).round() as u32,
                    );
                    if let Some(fill) = obj.fill {
                        paint_rounded_rect(
                            &mut out,
                            None,
                            rect,
                            fill,
                            ShapeOptions {
                                style: ShapeStyle::Filled,
                                stroke_width: sw,
                            },
                            *corner_radius,
                        );
                    }
                    if let Some(stroke) = obj.stroke {
                        paint_rounded_rect(
                            &mut out,
                            None,
                            rect,
                            stroke,
                            ShapeOptions {
                                style: ShapeStyle::Outline,
                                stroke_width: sw,
                            },
                            *corner_radius,
                        );
                    }
                }
                VectorObjectKind::Ellipse { cx, cy, rx, ry } => {
                    let rect = Rect::new(
                        (cx - rx).round() as i32,
                        (cy - ry).round() as i32,
                        (2.0 * rx).max(1.0).round() as u32,
                        (2.0 * ry).max(1.0).round() as u32,
                    );
                    if let Some(fill) = obj.fill {
                        paint_ellipse(
                            &mut out,
                            None,
                            rect,
                            fill,
                            ShapeOptions {
                                style: ShapeStyle::Filled,
                                stroke_width: sw,
                            },
                        );
                    }
                    if let Some(stroke) = obj.stroke {
                        paint_ellipse(
                            &mut out,
                            None,
                            rect,
                            stroke,
                            ShapeOptions {
                                style: ShapeStyle::Outline,
                                stroke_width: sw,
                            },
                        );
                    }
                }
                VectorObjectKind::Line { x0, y0, x1, y1 } => {
                    let color = obj.stroke.or(obj.fill).unwrap_or(Rgba8::BLACK);
                    paint_line_shape_styled(
                        &mut out,
                        None,
                        Point::new(x0.round() as i32, y0.round() as i32),
                        Point::new(x1.round() as i32, y1.round() as i32),
                        color,
                        ShapeOptions {
                            style: ShapeStyle::Filled,
                            stroke_width: sw,
                        },
                    );
                }
                VectorObjectKind::Polygon { points } => {
                    let pts: Vec<Point> = points
                        .iter()
                        .map(|&(px, py)| Point::new(px.round() as i32, py.round() as i32))
                        .collect();
                    if let Some(fill) = obj.fill {
                        paint_polygon_shape(&mut out, None, &pts, fill, true, sw);
                    }
                    if let Some(stroke) = obj.stroke {
                        paint_polygon_shape(&mut out, None, &pts, stroke, false, sw);
                    }
                }
            }
        }
        out
    }

    /// Export this vector layer to standalone SVG markup.
    pub fn to_svg(&self, width: u32, height: u32) -> String {
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\n"
        );
        let fmt_color = |c: Option<Rgba8>| -> String {
            match c {
                Some(c) => format!(
                    "rgba({},{},{},{:.3})",
                    c.r,
                    c.g,
                    c.b,
                    f32::from(c.a) / 255.0
                ),
                None => "none".to_owned(),
            }
        };
        for obj in &self.objects {
            if !obj.visible {
                continue;
            }
            let fill = fmt_color(obj.fill);
            let stroke = fmt_color(obj.stroke);
            let sw = obj.stroke_width;
            match &obj.kind {
                VectorObjectKind::Rect {
                    x,
                    y,
                    width: rw,
                    height: rh,
                    corner_radius,
                } => {
                    svg.push_str(&format!(
                        "  <rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{rw:.2}\" height=\"{rh:.2}\" rx=\"{corner_radius:.2}\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"{sw:.2}\" />\n"
                    ));
                }
                VectorObjectKind::Ellipse { cx, cy, rx, ry } => {
                    svg.push_str(&format!(
                        "  <ellipse cx=\"{cx:.2}\" cy=\"{cy:.2}\" rx=\"{rx:.2}\" ry=\"{ry:.2}\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"{sw:.2}\" />\n"
                    ));
                }
                VectorObjectKind::Line { x0, y0, x1, y1 } => {
                    let s = fmt_color(obj.stroke.or(obj.fill));
                    svg.push_str(&format!(
                        "  <line x1=\"{x0:.2}\" y1=\"{y0:.2}\" x2=\"{x1:.2}\" y2=\"{y1:.2}\" stroke=\"{s}\" stroke-width=\"{sw:.2}\" />\n"
                    ));
                }
                VectorObjectKind::Polygon { points } => {
                    let pts: Vec<String> =
                        points.iter().map(|(px, py)| format!("{px:.2},{py:.2}")).collect();
                    svg.push_str(&format!(
                        "  <polygon points=\"{}\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"{sw:.2}\" />\n",
                        pts.join(" ")
                    ));
                }
            }
        }
        svg.push_str("</svg>\n");
        svg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_layer_rasterizes_and_exports_svg() {
        let mut vl = VectorLayer::default();
        vl.objects.push(VectorObject {
            name: "Box".into(),
            kind: VectorObjectKind::Rect {
                x: 8.0,
                y: 8.0,
                width: 24.0,
                height: 20.0,
                corner_radius: 4.0,
            },
            fill: Some(Rgba8::new(220, 60, 80, 255)),
            stroke: Some(Rgba8::BLACK),
            stroke_width: 2.0,
            visible: true,
        });
        vl.objects.push(VectorObject {
            name: "Dot".into(),
            kind: VectorObjectKind::Ellipse {
                cx: 40.0,
                cy: 40.0,
                rx: 8.0,
                ry: 8.0,
            },
            fill: Some(Rgba8::new(40, 180, 240, 255)),
            stroke: None,
            stroke_width: 1.0,
            visible: true,
        });
        let surf = vl.rasterize(64, 64);
        assert!(surf.pixels().iter().any(|p| p.a == 255));
        let svg = vl.to_svg(64, 64);
        assert!(svg.contains("<rect") && svg.contains("<ellipse") && svg.contains("</svg>"));
    }
}
