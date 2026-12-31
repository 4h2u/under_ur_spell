//! Perspective, Warp-Mesh, and Cage non-linear image transforms (Krita parity).

use crate::{color::Rgba8, surface::Surface};

/// Sample `src` at floating-point coordinates `(x, y)` using premultiplied
/// bilinear interpolation. Returns `TRANSPARENT` outside `[0, w) x [0, h)`.
fn sample_bilinear(src: &Surface, x: f32, y: f32) -> Rgba8 {
    let w = src.width() as i32;
    let h = src.height() as i32;
    if w == 0 || h == 0 || !x.is_finite() || !y.is_finite() {
        return Rgba8::TRANSPARENT;
    }
    if x < -0.5 || y < -0.5 || x > w as f32 - 0.5 || y > h as f32 - 0.5 {
        return Rgba8::TRANSPARENT;
    }
    let sx = x.clamp(0.0, (w - 1) as f32);
    let sy = y.clamp(0.0, (h - 1) as f32);
    let x0 = sx.floor() as i32;
    let y0 = sy.floor() as i32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = sx - x0 as f32;
    let fy = sy - y0 as f32;

    let px = src.pixels();
    let stride = w as usize;
    let c00 = px[y0 as usize * stride + x0 as usize];
    let c10 = px[y0 as usize * stride + x1 as usize];
    let c01 = px[y1 as usize * stride + x0 as usize];
    let c11 = px[y1 as usize * stride + x1 as usize];

    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;

    let premul = |c: Rgba8, wt: f32| -> [f32; 4] {
        let a = f32::from(c.a) / 255.0;
        [
            (f32::from(c.r) / 255.0) * a * wt,
            (f32::from(c.g) / 255.0) * a * wt,
            (f32::from(c.b) / 255.0) * a * wt,
            a * wt,
        ]
    };
    let p00 = premul(c00, w00);
    let p10 = premul(c10, w10);
    let p01 = premul(c01, w01);
    let p11 = premul(c11, w11);

    let a = (p00[3] + p10[3] + p01[3] + p11[3]).clamp(0.0, 1.0);
    if a <= 1e-6 {
        return Rgba8::TRANSPARENT;
    }
    let r = ((p00[0] + p10[0] + p01[0] + p11[0]) / a).clamp(0.0, 1.0);
    let g = ((p00[1] + p10[1] + p01[1] + p11[1]) / a).clamp(0.0, 1.0);
    let b = ((p00[2] + p10[2] + p01[2] + p11[2]) / a).clamp(0.0, 1.0);
    Rgba8::new(
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
        (a * 255.0).round() as u8,
    )
}

/// Solve an 8x8 linear system `A x = b` using Gaussian elimination with partial pivoting.
fn solve_8x8(mut a: [[f64; 9]; 8]) -> Option<[f64; 8]> {
    for col in 0..8 {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (row, rdata) in a.iter().enumerate().skip(col + 1) {
            let v = rdata[col].abs();
            if v > best {
                best = v;
                pivot = row;
            }
        }
        if best < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        let diag = a[col][col];
        for val in &mut a[col][col..9] {
            *val /= diag;
        }
        for row in 0..8 {
            if row == col {
                continue;
            }
            let factor = a[row][col];
            if factor.abs() < 1e-15 {
                continue;
            }
            for c in col..9 {
                a[row][c] -= factor * a[col][c];
            }
        }
    }
    let mut x = [0.0_f64; 8];
    for i in 0..8 {
        x[i] = a[i][8];
    }
    Some(x)
}

/// Compute 3x3 homography matrix `H` mapping `from_quad` -> `to_quad` (TL, TR, BR, BL).
pub fn solve_homography(
    from_quad: [(f32, f32); 4],
    to_quad: [(f32, f32); 4],
) -> Option<[f64; 9]> {
    let mut m = [[0.0_f64; 9]; 8];
    for i in 0..4 {
        let (x, y) = (f64::from(from_quad[i].0), f64::from(from_quad[i].1));
        let (u, v) = (f64::from(to_quad[i].0), f64::from(to_quad[i].1));
        m[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        m[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    let h = solve_8x8(m)?;
    Some([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0])
}

/// Apply a perspective transform mapping the source rectangle corners
/// `(TL, TR, BR, BL)` to `dst_quad` on an output surface of the same size.
pub fn perspective_transform(src: &Surface, dst_quad: [(f32, f32); 4]) -> Surface {
    let w = src.width();
    let h = src.height();
    let mut out = Surface::transparent(w, h);
    if w == 0 || h == 0 {
        return out;
    }
    let wf = (w - 1).max(1) as f32;
    let hf = (h - 1).max(1) as f32;
    let src_quad = [(0.0, 0.0), (wf, 0.0), (wf, hf), (0.0, hf)];
    // Inverse homography: dst -> src
    let Some(inv) = solve_homography(dst_quad, src_quad) else {
        return src.clone();
    };
    let wu = w as usize;
    let hu = h as usize;
    crate::parallel::par_rows_mut(out.pixels_mut(), wu, hu, |y, row_out| {
        let yf = y as f64;
        for (x, slot) in row_out.iter_mut().enumerate() {
            let xf = x as f64;
            let denom = inv[6] * xf + inv[7] * yf + inv[8];
            if denom.abs() < 1e-9 {
                continue;
            }
            let sx = ((inv[0] * xf + inv[1] * yf + inv[2]) / denom) as f32;
            let sy = ((inv[3] * xf + inv[4] * yf + inv[5]) / denom) as f32;
            *slot = sample_bilinear(src, sx, sy);
        }
    });
    out
}

/// Apply a `cols x rows` mesh warp transform. `dst_grid` contains
/// `(cols + 1) * (rows + 1)` control points in row-major order defining where
/// the uniform source grid vertices move in destination pixel space.
pub fn warp_mesh_transform(
    src: &Surface,
    cols: usize,
    rows: usize,
    dst_grid: &[(f32, f32)],
) -> Surface {
    let w = src.width();
    let h = src.height();
    let mut out = Surface::transparent(w, h);
    let cols = cols.max(1);
    let rows = rows.max(1);
    if w == 0 || h == 0 || dst_grid.len() != (cols + 1) * (rows + 1) {
        return src.clone();
    }
    let wf = (w - 1).max(1) as f32;
    let hf = (h - 1).max(1) as f32;
    let gw = cols + 1;
    let out_px = out.pixels_mut();
    let stride = w as usize;

    // Rasterize each deformed quad cell via inverse homography (exact & fast).
    for gy in 0..rows {
        let v0 = (gy as f32 / rows as f32) * hf;
        let v1 = ((gy + 1) as f32 / rows as f32) * hf;
        for gx in 0..cols {
            let u0 = (gx as f32 / cols as f32) * wf;
            let u1 = ((gx + 1) as f32 / cols as f32) * wf;
            let src_cell = [(u0, v0), (u1, v0), (u1, v1), (u0, v1)];
            let dst_cell = [
                dst_grid[gy * gw + gx],
                dst_grid[gy * gw + gx + 1],
                dst_grid[(gy + 1) * gw + gx + 1],
                dst_grid[(gy + 1) * gw + gx],
            ];
            let Some(inv) = solve_homography(dst_cell, src_cell) else {
                continue;
            };
            let min_x_f = dst_cell
                .iter()
                .map(|p| p.0)
                .fold(f32::INFINITY, f32::min)
                .floor()
                .max(0.0);
            let max_x_f = dst_cell
                .iter()
                .map(|p| p.0)
                .fold(f32::NEG_INFINITY, f32::max)
                .ceil()
                .min((w - 1) as f32);
            let min_y_f = dst_cell
                .iter()
                .map(|p| p.1)
                .fold(f32::INFINITY, f32::min)
                .floor()
                .max(0.0);
            let max_y_f = dst_cell
                .iter()
                .map(|p| p.1)
                .fold(f32::NEG_INFINITY, f32::max)
                .ceil()
                .min((h - 1) as f32);
            if min_x_f > max_x_f || min_y_f > max_y_f {
                continue;
            }
            let min_x = min_x_f as u32;
            let max_x = max_x_f as u32;
            let min_y = min_y_f as u32;
            let max_y = max_y_f as u32;

            for y in min_y..=max_y {
                let yf = y as f64;
                for x in min_x..=max_x {
                    let xf = x as f64;
                    let denom = inv[6] * xf + inv[7] * yf + inv[8];
                    if denom.abs() < 1e-9 {
                        continue;
                    }
                    let sx = ((inv[0] * xf + inv[1] * yf + inv[2]) / denom) as f32;
                    let sy = ((inv[3] * xf + inv[4] * yf + inv[5]) / denom) as f32;
                    if sx >= u0 - 0.5 && sx <= u1 + 0.5 && sy >= v0 - 0.5 && sy <= v1 + 0.5 {
                        out_px[y as usize * stride + x as usize] = sample_bilinear(src, sx, sy);
                    }
                }
            }
        }
    }
    out
}

/// Apply a smooth Cage Transform using Shepard inverse-distance displacement
/// interpolation from `dst_cage` back to `src_cage`.
pub fn cage_transform(
    src: &Surface,
    src_cage: &[(f32, f32)],
    dst_cage: &[(f32, f32)],
) -> Surface {
    let w = src.width();
    let h = src.height();
    let mut out = Surface::transparent(w, h);
    if w == 0 || h == 0 || src_cage.len() < 3 || src_cage.len() != dst_cage.len() {
        return src.clone();
    }
    let deltas: Vec<(f32, f32)> = src_cage
        .iter()
        .zip(dst_cage)
        .map(|(&(sx, sy), &(dx, dy))| (sx - dx, sy - dy))
        .collect();
    let out_px = out.pixels_mut();
    let stride = w as usize;
    for y in 0..h {
        let yf = y as f32;
        for x in 0..w {
            let xf = x as f32;
            let mut sum_w = 0.0_f32;
            let mut off_x = 0.0_f32;
            let mut off_y = 0.0_f32;
            for (i, &(cx, cy)) in dst_cage.iter().enumerate() {
                let d2 = (xf - cx) * (xf - cx) + (yf - cy) * (yf - cy);
                let wt = 1.0 / (d2 + 16.0);
                sum_w += wt;
                off_x += wt * deltas[i].0;
                off_y += wt * deltas[i].1;
            }
            if sum_w > 0.0 {
                let sx = xf + off_x / sum_w;
                let sy = yf + off_y / sum_w;
                out_px[y as usize * stride + x as usize] = sample_bilinear(src, sx, sy);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;

    #[test]
    fn perspective_identity_preserves_image() {
        let mut src = Surface::new(16, 16, Rgba8::new(20, 40, 80, 255));
        src.set(Point::new(8, 8), Rgba8::new(255, 0, 0, 255));
        let quad = [(0.0, 0.0), (15.0, 0.0), (15.0, 15.0), (0.0, 15.0)];
        let dst = perspective_transform(&src, quad);
        assert_eq!(dst.get(Point::new(8, 8)), Some(Rgba8::new(255, 0, 0, 255)));
    }

    #[test]
    fn warp_mesh_and_cage_transform_produce_valid_output() {
        let src = Surface::new(16, 16, Rgba8::new(100, 150, 200, 255));
        // 2x2 grid -> 9 control points
        let mut grid = Vec::new();
        for gy in 0..=2 {
            for gx in 0..=2 {
                let mut x = gx as f32 * 7.5;
                let mut y = gy as f32 * 7.5;
                if gx == 1 && gy == 1 {
                    x += 2.0;
                    y -= 2.0;
                }
                grid.push((x, y));
            }
        }
        let warped = warp_mesh_transform(&src, 2, 2, &grid);
        assert_eq!(warped.get(Point::new(8, 8)).unwrap().a, 255);

        let src_cage = [(0.0, 0.0), (15.0, 0.0), (15.0, 15.0), (0.0, 15.0)];
        let dst_cage = [(1.0, 1.0), (14.0, 0.0), (15.0, 14.0), (0.0, 15.0)];
        let caged = cage_transform(&src, &src_cage, &dst_cage);
        assert_eq!(caged.get(Point::new(8, 8)).unwrap().a, 255);
    }
}
