//! Manga & Comic Studio generators: Panel Templates, Screentones, and Speech Bubbles.

use serde::{Deserialize, Serialize};

use crate::{
    blend::{BlendMode, blend_over},
    color::Rgba8,
    geom::{Point, Rect},
    surface::Surface,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MangaPanelTemplate {
    #[default]
    FourKoma,
    ShonenPage,
    ActionGrid2x3,
    ThreeTier,
    TwoPanelWide,
}

impl MangaPanelTemplate {
    pub const ALL: [Self; 5] = [
        Self::FourKoma,
        Self::ShonenPage,
        Self::ActionGrid2x3,
        Self::ThreeTier,
        Self::TwoPanelWide,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::FourKoma => "4-Koma (4 Vertical Strip)",
            Self::ShonenPage => "Shonen Page (Dynamic 5-Panel)",
            Self::ActionGrid2x3 => "Action Grid (2×3)",
            Self::ThreeTier => "Three-Tier (3 Horizontal)",
            Self::TwoPanelWide => "Two-Panel Dramatic",
        }
    }
}

/// Normalized panel rects `(x0, y0, x1, y1)` in `[0, 1]` inside the page margin.
fn template_panels(template: MangaPanelTemplate) -> Vec<(f32, f32, f32, f32)> {
    match template {
        MangaPanelTemplate::FourKoma => vec![
            (0.18, 0.00, 0.82, 0.24),
            (0.18, 0.253, 0.82, 0.493),
            (0.18, 0.506, 0.82, 0.746),
            (0.18, 0.76, 0.82, 1.00),
        ],
        MangaPanelTemplate::ShonenPage => vec![
            (0.00, 0.00, 1.00, 0.30),
            (0.00, 0.32, 0.48, 0.65),
            (0.51, 0.32, 1.00, 0.65),
            (0.00, 0.67, 0.62, 1.00),
            (0.65, 0.67, 1.00, 1.00),
        ],
        MangaPanelTemplate::ActionGrid2x3 => vec![
            (0.00, 0.00, 0.485, 0.315),
            (0.515, 0.00, 1.00, 0.315),
            (0.00, 0.34, 0.485, 0.655),
            (0.515, 0.34, 1.00, 0.655),
            (0.00, 0.68, 0.485, 1.00),
            (0.515, 0.68, 1.00, 1.00),
        ],
        MangaPanelTemplate::ThreeTier => vec![
            (0.00, 0.00, 1.00, 0.315),
            (0.00, 0.34, 1.00, 0.655),
            (0.00, 0.68, 1.00, 1.00),
        ],
        MangaPanelTemplate::TwoPanelWide => vec![
            (0.00, 0.00, 1.00, 0.48),
            (0.00, 0.52, 1.00, 1.00),
        ],
    }
}

/// Render crisp manga panel frames onto a transparent surface of `(width, height)`.
pub fn render_manga_panels(
    width: u32,
    height: u32,
    template: MangaPanelTemplate,
    margin_px: u32,
    border_px: u32,
    border_color: Rgba8,
    fill_color: Rgba8,
) -> Surface {
    let mut out = Surface::transparent(width, height);
    if width < 8 || height < 8 {
        return out;
    }
    let margin = margin_px.min(width / 4).min(height / 4) as f32;
    let inner_w = (width as f32 - 2.0 * margin).max(1.0);
    let inner_h = (height as f32 - 2.0 * margin).max(1.0);
    let bw = border_px.max(1) as i32;

    for (nx0, ny0, nx1, ny1) in template_panels(template) {
        let x0 = (margin + nx0 * inner_w).round() as i32;
        let y0 = (margin + ny0 * inner_h).round() as i32;
        let x1 = (margin + nx1 * inner_w).round() as i32;
        let y1 = (margin + ny1 * inner_h).round() as i32;
        for y in y0.max(0)..y1.min(height as i32) {
            for x in x0.max(0)..x1.min(width as i32) {
                let on_border = x - x0 < bw || x1 - 1 - x < bw || y - y0 < bw || y1 - 1 - y < bw;
                let c = if on_border { border_color } else { fill_color };
                if c.a > 0 {
                    out.set(Point::new(x, y), c);
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreentoneKind {
    #[default]
    Dots,
    Lines,
    CrossHatch,
    SpeedLines,
    RadialFocus,
}

impl ScreentoneKind {
    pub const ALL: [Self; 5] = [
        Self::Dots,
        Self::Lines,
        Self::CrossHatch,
        Self::SpeedLines,
        Self::RadialFocus,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dots => "Halftone Dots (60L)",
            Self::Lines => "Parallel Tone Lines",
            Self::CrossHatch => "Cross-Hatch Tone",
            Self::SpeedLines => "Action Speed Lines",
            Self::RadialFocus => "Manga Focus Lines (集中線)",
        }
    }
}

/// Generate a classic manga screentone or speed-line layer surface.
pub fn render_screentone(
    width: u32,
    height: u32,
    kind: ScreentoneKind,
    spacing: f32,
    density: f32,
    angle_deg: f32,
    color: Rgba8,
) -> Surface {
    let mut out = Surface::transparent(width, height);
    if width == 0 || height == 0 {
        return out;
    }
    let spacing = spacing.clamp(2.0, 64.0);
    let density = density.clamp(0.05, 0.95);
    let (sin_a, cos_a) = angle_deg.to_radians().sin_cos();
    let cx = width as f32 * 0.5;
    let cy = height as f32 * 0.5;
    let max_r = cx.hypot(cy).max(1.0);
    let w = width as usize;
    let pixels = out.pixels_mut();

    for y in 0..height {
        let yf = y as f32;
        for x in 0..width {
            let xf = x as f32;
            let hit = match kind {
                ScreentoneKind::Dots => {
                    let u = (xf * cos_a + yf * sin_a) / spacing;
                    let v = (-xf * sin_a + yf * cos_a) / spacing;
                    let fx = u.rem_euclid(1.0) - 0.5;
                    let fy = v.rem_euclid(1.0) - 0.5;
                    fx.hypot(fy) <= (density * 0.65)
                }
                ScreentoneKind::Lines => {
                    let v = (-xf * sin_a + yf * cos_a) / spacing;
                    v.rem_euclid(1.0) < density
                }
                ScreentoneKind::CrossHatch => {
                    let u = (xf * cos_a + yf * sin_a) / spacing;
                    let v = (-xf * sin_a + yf * cos_a) / spacing;
                    u.rem_euclid(1.0) < density * 0.5 || v.rem_euclid(1.0) < density * 0.5
                }
                ScreentoneKind::SpeedLines => {
                    let v = (-xf * sin_a + yf * cos_a) / spacing;
                    let band = v.floor() as i32;
                    let hash = ((band.wrapping_mul(374_761_393) as u32) % 100) as f32 / 100.0;
                    let thickness = density * (0.2 + 0.6 * hash);
                    v.rem_euclid(1.0) < thickness
                }
                ScreentoneKind::RadialFocus => {
                    let dx = xf - cx;
                    let dy = yf - cy;
                    let r = dx.hypot(dy) / max_r;
                    let angle = dy.atan2(dx) + std::f32::consts::PI;
                    let spokes = (360.0 / spacing.max(2.0)).clamp(12.0, 180.0);
                    let sector = angle / std::f32::consts::TAU * spokes;
                    let frac = (sector.rem_euclid(1.0) - 0.5).abs() * 2.0;
                    let inner_clear = 0.25 + (1.0 - density) * 0.45;
                    r > inner_clear && frac < (r - inner_clear) * density * 1.4
                }
            };
            if hit {
                pixels[y as usize * w + x as usize] = color;
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechBubbleStyle {
    #[default]
    Oval,
    ShoutSpike,
    ThoughtCloud,
    NarrationBox,
}

impl SpeechBubbleStyle {
    pub const ALL: [Self; 4] = [
        Self::Oval,
        Self::ShoutSpike,
        Self::ThoughtCloud,
        Self::NarrationBox,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Oval => "Classic Oval",
            Self::ShoutSpike => "Shout / Impact Spike",
            Self::ThoughtCloud => "Thought Cloud",
            Self::NarrationBox => "Narration Box",
        }
    }
}

/// Paint a manga speech bubble onto `surface` inside `rect` with an optional tail pointing to `tail_tip`.
pub fn render_speech_bubble(
    surface: &mut Surface,
    rect: Rect,
    style: SpeechBubbleStyle,
    tail_tip: Option<Point>,
    fill: Rgba8,
    border: Rgba8,
    border_px: u32,
) {
    let bw = border_px.max(1) as f32;
    let cx = rect.x as f32 + rect.width as f32 * 0.5;
    let cy = rect.y as f32 + rect.height as f32 * 0.5;
    let rx = (rect.width as f32 * 0.5).max(4.0);
    let ry = (rect.height as f32 * 0.5).max(4.0);

    let pad = (bw.ceil() as i32) + 4;
    let x0 = (rect.x - pad).max(0);
    let y0 = (rect.y - pad).max(0);
    let x1 = (rect.right() + pad).min(surface.width() as i32);
    let y1 = (rect.bottom() + pad).min(surface.height() as i32);

    for y in y0..y1 {
        for x in x0..x1 {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let (inside_outer, inside_inner) = match style {
                SpeechBubbleStyle::Oval => {
                    let d = (dx / rx).hypot(dy / ry);
                    let di = (dx / (rx - bw).max(1.0)).hypot(dy / (ry - bw).max(1.0));
                    (d <= 1.0, di <= 1.0)
                }
                SpeechBubbleStyle::ShoutSpike => {
                    let theta = dy.atan2(dx);
                    let spike = 0.82 + 0.18 * (14.0 * theta).cos().abs();
                    let d = (dx / (rx * spike)).hypot(dy / (ry * spike));
                    let di = (dx / ((rx - bw).max(1.0) * spike))
                        .hypot(dy / ((ry - bw).max(1.0) * spike));
                    (d <= 1.0, di <= 1.0)
                }
                SpeechBubbleStyle::ThoughtCloud => {
                    let theta = dy.atan2(dx);
                    let puff = 0.88 + 0.12 * (10.0 * theta).sin().abs();
                    let d = (dx / (rx * puff)).hypot(dy / (ry * puff));
                    let di = (dx / ((rx - bw).max(1.0) * puff))
                        .hypot(dy / ((ry - bw).max(1.0) * puff));
                    (d <= 1.0, di <= 1.0)
                }
                SpeechBubbleStyle::NarrationBox => {
                    let out_b = dx.abs() <= rx && dy.abs() <= ry;
                    let in_b = dx.abs() <= (rx - bw).max(0.0) && dy.abs() <= (ry - bw).max(0.0);
                    (out_b, in_b)
                }
            };
            if inside_inner {
                if let Some(dst) = surface.get(Point::new(x, y)) {
                    surface.set(Point::new(x, y), blend_over(dst, fill, BlendMode::Normal, 1.0));
                }
            } else if inside_outer {
                if let Some(dst) = surface.get(Point::new(x, y)) {
                    surface.set(Point::new(x, y), blend_over(dst, border, BlendMode::Normal, 1.0));
                }
            }
        }
    }

    if let Some(tip) = tail_tip {
        // Simple crisp triangular tail connecting bottom-center of bubble to tip
        let base_a = (cx - rx * 0.16, cy + ry * 0.72);
        let base_b = (cx + rx * 0.16, cy + ry * 0.72);
        let tip_f = (tip.x as f32, tip.y as f32);
        let min_x = base_a.0.min(base_b.0).min(tip_f.0).floor().max(0.0) as i32;
        let max_x = base_a.0.max(base_b.0).max(tip_f.0).ceil().min(surface.width() as f32 - 1.0) as i32;
        let min_y = base_a.1.min(base_b.1).min(tip_f.1).floor().max(0.0) as i32;
        let max_y = base_a.1.max(base_b.1).max(tip_f.1).ceil().min(surface.height() as f32 - 1.0) as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let p = (x as f32, y as f32);
                if point_in_triangle(p, base_a, base_b, tip_f) {
                    let edge_d = dist_to_segment(p, base_a, tip_f)
                        .min(dist_to_segment(p, base_b, tip_f));
                    let col = if edge_d <= bw { border } else { fill };
                    if let Some(dst) = surface.get(Point::new(x, y)) {
                        surface.set(Point::new(x, y), blend_over(dst, col, BlendMode::Normal, 1.0));
                    }
                }
            }
        }
    }
}

fn sign(p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)) -> f32 {
    (p1.0 - p3.0) * (p2.1 - p3.1) - (p2.0 - p3.0) * (p1.1 - p3.1)
}

fn point_in_triangle(pt: (f32, f32), v1: (f32, f32), v2: (f32, f32), v3: (f32, f32)) -> bool {
    let d1 = sign(pt, v1, v2);
    let d2 = sign(pt, v2, v3);
    let d3 = sign(pt, v3, v1);
    let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
    let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
    !(has_neg && has_pos)
}

fn dist_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let len2 = vx * vx + vy * vy;
    if len2 <= 1e-6 {
        return (p.0 - a.0).hypot(p.1 - a.1);
    }
    let t = (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len2).clamp(0.0, 1.0);
    (p.0 - (a.0 + vx * t)).hypot(p.1 - (a.1 + vy * t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_panels_screentones_and_speech_bubbles_render() {
        for tpl in MangaPanelTemplate::ALL {
            let s = render_manga_panels(128, 160, tpl, 8, 2, Rgba8::BLACK, Rgba8::WHITE);
            assert!(s.pixels().iter().any(|p| *p == Rgba8::BLACK));
        }
        for kind in ScreentoneKind::ALL {
            let s = render_screentone(64, 64, kind, 8.0, 0.5, 45.0, Rgba8::BLACK);
            assert!(s.pixels().iter().any(|p| p.a > 0), "{kind:?} should draw");
        }
        for style in SpeechBubbleStyle::ALL {
            let mut s = Surface::transparent(96, 96);
            render_speech_bubble(
                &mut s,
                Rect::new(16, 12, 64, 48),
                style,
                Some(Point::new(40, 84)),
                Rgba8::WHITE,
                Rgba8::BLACK,
                2,
            );
            assert!(s.pixels().iter().any(|p| *p == Rgba8::WHITE));
            assert!(s.pixels().iter().any(|p| *p == Rgba8::BLACK));
        }
    }
}
