//! Krita-style Drawing Assistants: Ruler, Parallel Ruler, Ellipse, Vanishing
//! Point, Two-Point Perspective, and Concentric Circles with magnetic snapping.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantKind {
    /// Infinite straight ruler through points `a` and `b`.
    Ruler { a: (f32, f32), b: (f32, f32) },
    /// Parallel ruler: locks strokes parallel to `b - a` passing through the stroke origin.
    ParallelRuler { a: (f32, f32), b: (f32, f32) },
    /// Ellipse guide centered at `center` with radii `(rx, ry)` and tilt `angle_deg`.
    Ellipse {
        center: (f32, f32),
        rx: f32,
        ry: f32,
        angle_deg: f32,
    },
    /// 1-point vanishing point: locks strokes along rays from `vp` through stroke origin.
    VanishingPoint { vp: (f32, f32) },
    /// 2-point perspective: locks strokes toward whichever vanishing point aligns with stroke direction.
    TwoPointPerspective {
        vp_left: (f32, f32),
        vp_right: (f32, f32),
    },
    /// Concentric circles centered at `center` (radius = distance from `center` to stroke origin).
    ConcentricCircles { center: (f32, f32) },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrawingAssistant {
    pub name: String,
    pub kind: AssistantKind,
    pub visible: bool,
    pub snap_enabled: bool,
}

impl DrawingAssistant {
    pub fn label(&self) -> &'static str {
        match self.kind {
            AssistantKind::Ruler { .. } => "Ruler",
            AssistantKind::ParallelRuler { .. } => "Parallel Ruler",
            AssistantKind::Ellipse { .. } => "Ellipse",
            AssistantKind::VanishingPoint { .. } => "Vanishing Point",
            AssistantKind::TwoPointPerspective { .. } => "2-Point Perspective",
            AssistantKind::ConcentricCircles { .. } => "Concentric Circles",
        }
    }

    /// Snap `raw` to this assistant given the current `stroke_start`.
    pub fn snap(&self, stroke_start: (f32, f32), raw: (f32, f32)) -> (f32, f32) {
        match self.kind {
            AssistantKind::Ruler { a, b } => project_onto_line(a, b, raw),
            AssistantKind::ParallelRuler { a, b } => {
                let dir = (b.0 - a.0, b.1 - a.1);
                project_onto_line(stroke_start, (stroke_start.0 + dir.0, stroke_start.1 + dir.1), raw)
            }
            AssistantKind::Ellipse {
                center,
                rx,
                ry,
                angle_deg,
            } => {
                let rx = rx.max(1.0);
                let ry = ry.max(1.0);
                let (sin, cos) = angle_deg.to_radians().sin_cos();
                let dx = raw.0 - center.0;
                let dy = raw.1 - center.1;
                let lx = dx * cos + dy * sin;
                let ly = -dx * sin + dy * cos;
                let theta = (ly / ry).atan2(lx / rx);
                let ex = rx * theta.cos();
                let ey = ry * theta.sin();
                (
                    center.0 + ex * cos - ey * sin,
                    center.1 + ex * sin + ey * cos,
                )
            }
            AssistantKind::VanishingPoint { vp } => project_onto_line(vp, stroke_start, raw),
            AssistantKind::TwoPointPerspective { vp_left, vp_right } => {
                let p_left = project_onto_line(vp_left, stroke_start, raw);
                let p_right = project_onto_line(vp_right, stroke_start, raw);
                let d_left = (p_left.0 - raw.0).hypot(p_left.1 - raw.1);
                let d_right = (p_right.0 - raw.0).hypot(p_right.1 - raw.1);
                if d_left <= d_right { p_left } else { p_right }
            }
            AssistantKind::ConcentricCircles { center } => {
                let r = (stroke_start.0 - center.0).hypot(stroke_start.1 - center.1);
                let dx = raw.0 - center.0;
                let dy = raw.1 - center.1;
                let d = dx.hypot(dy);
                if d <= 1e-4 {
                    stroke_start
                } else {
                    (center.0 + dx * (r / d), center.1 + dy * (r / d))
                }
            }
        }
    }
}

fn project_onto_line(a: (f32, f32), b: (f32, f32), p: (f32, f32)) -> (f32, f32) {
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let len2 = vx * vx + vy * vy;
    if len2 <= 1e-6 {
        return p;
    }
    let t = ((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len2;
    (a.0 + vx * t, a.1 + vy * t)
}

/// Snap `raw` to the nearest enabled & visible assistant (if any).
pub fn snap_to_assistants(
    assistants: &[DrawingAssistant],
    stroke_start: (f32, f32),
    raw: (f32, f32),
) -> (f32, f32) {
    let mut best = raw;
    let mut best_dist = f32::INFINITY;
    for a in assistants {
        if !a.visible || !a.snap_enabled {
            continue;
        }
        let snapped = a.snap(stroke_start, raw);
        let dist = (snapped.0 - raw.0).hypot(snapped.1 - raw.1);
        if dist < best_dist {
            best_dist = dist;
            best = snapped;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assistants_snap_ruler_vanishing_point_and_concentric() {
        let ruler = DrawingAssistant {
            name: "Horiz".into(),
            kind: AssistantKind::Ruler {
                a: (0.0, 10.0),
                b: (100.0, 10.0),
            },
            visible: true,
            snap_enabled: true,
        };
        let p = ruler.snap((5.0, 10.0), (42.0, 18.0));
        assert!((p.0 - 42.0).abs() < 1e-3 && (p.1 - 10.0).abs() < 1e-3);

        let vp = DrawingAssistant {
            name: "VP".into(),
            kind: AssistantKind::VanishingPoint { vp: (0.0, 0.0) },
            visible: true,
            snap_enabled: true,
        };
        let pv = vp.snap((10.0, 10.0), (20.0, 16.0));
        assert!((pv.0 - pv.1).abs() < 1e-3);

        let cc = DrawingAssistant {
            name: "Circle".into(),
            kind: AssistantKind::ConcentricCircles { center: (0.0, 0.0) },
            visible: true,
            snap_enabled: true,
        };
        let pc = cc.snap((10.0, 0.0), (0.0, 25.0));
        assert!(pc.0.abs() < 1e-3 && (pc.1 - 10.0).abs() < 1e-3);
    }
}
