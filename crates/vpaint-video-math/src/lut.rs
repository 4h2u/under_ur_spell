//! 1D tone-curve LUTs and 3D `.cube` LUTs with tetrahedral interpolation.

use crate::MathError;

/// Precomputed 1D tone curve with linear interpolation over `[0.0, 1.0]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Lut1D {
    samples: Vec<f32>,
}

impl Lut1D {
    /// Creates a new `Lut1D` from at least 2 evenly spaced samples across `[0.0, 1.0]`.
    pub fn new(samples: Vec<f32>) -> Result<Self, MathError> {
        if samples.len() < 2 {
            return Err(MathError::InvalidLutSize(
                samples.len(),
                "Lut1D requires at least 2 samples",
            ));
        }
        Ok(Self { samples })
    }

    /// Number of samples stored in the table.
    #[inline]
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Returns `true` if the table has no samples.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Returns the underlying sample slice.
    #[inline]
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// Samples the curve at `x` using linear interpolation (input clamped to `[0.0, 1.0]`).
    #[inline]
    pub fn sample(&self, x: f32) -> f32 {
        let x = if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) };
        let last = self.samples.len() - 1;
        let scaled = x * last as f32;
        let i0 = (scaled.floor() as usize).min(last);
        let i1 = (i0 + 1).min(last);
        let frac = scaled - i0 as f32;
        let s0 = self.samples[i0];
        let s1 = self.samples[i1];
        s0 + frac * (s1 - s0)
    }

    /// Builds an IEC 61966-2-1 sRGB-to-linear transfer LUT.
    pub fn srgb_to_linear(size: usize) -> Result<Self, MathError> {
        if size < 2 {
            return Err(MathError::InvalidLutSize(
                size,
                "Lut1D requires at least 2 samples",
            ));
        }
        let denom = (size - 1) as f32;
        let samples = (0..size)
            .map(|i| {
                let s = i as f32 / denom;
                if s <= 0.04045 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            })
            .collect();
        Ok(Self { samples })
    }

    /// Builds an IEC 61966-2-1 linear-to-sRGB transfer LUT.
    pub fn linear_to_srgb(size: usize) -> Result<Self, MathError> {
        if size < 2 {
            return Err(MathError::InvalidLutSize(
                size,
                "Lut1D requires at least 2 samples",
            ));
        }
        let denom = (size - 1) as f32;
        let samples = (0..size)
            .map(|i| {
                let l = i as f32 / denom;
                if l <= 0.003_130_8 {
                    l * 12.92
                } else {
                    1.055 * l.powf(1.0 / 2.4) - 0.055
                }
            })
            .collect();
        Ok(Self { samples })
    }

    /// Builds an ITU-R BT.709 EOTF LUT (encoded signal to linear light).
    pub fn rec709_eotf(size: usize) -> Result<Self, MathError> {
        if size < 2 {
            return Err(MathError::InvalidLutSize(
                size,
                "Lut1D requires at least 2 samples",
            ));
        }
        let denom = (size - 1) as f32;
        let samples = (0..size)
            .map(|i| {
                let v = i as f32 / denom;
                if v < 0.081 {
                    v / 4.5
                } else {
                    ((v + 0.099) / 1.099).powf(1.0 / 0.45)
                }
            })
            .collect();
        Ok(Self { samples })
    }

    /// Builds a pure power-law gamma LUT (`x^gamma`).
    pub fn gamma(size: usize, gamma: f32) -> Result<Self, MathError> {
        if size < 2 {
            return Err(MathError::InvalidLutSize(
                size,
                "Lut1D requires at least 2 samples",
            ));
        }
        if !gamma.is_finite() || gamma <= 0.0 {
            return Err(MathError::InvalidLutSize(
                size,
                "gamma exponent must be finite and positive",
            ));
        }
        let denom = (size - 1) as f32;
        let samples = (0..size).map(|i| (i as f32 / denom).powf(gamma)).collect();
        Ok(Self { samples })
    }
}

/// 3D color lookup table stored in `.cube` order (R varies fastest, then G, then B).
#[derive(Debug, Clone, PartialEq)]
pub struct Lut3D {
    pub size: usize,
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
    data: Vec<[f32; 3]>,
}

impl Lut3D {
    /// Creates an identity 3D LUT of edge length `size` over `[0.0, 1.0]^3`.
    pub fn identity(size: usize) -> Result<Self, MathError> {
        if size < 2 {
            return Err(MathError::InvalidLutSize(
                size,
                "Lut3D size must be at least 2",
            ));
        }
        let total = size
            .checked_mul(size)
            .and_then(|n| n.checked_mul(size))
            .ok_or(MathError::DimensionOverflow)?;

        let denom = (size - 1) as f32;
        let mut data = Vec::with_capacity(total);
        for b in 0..size {
            let bf = b as f32 / denom;
            for g in 0..size {
                let gf = g as f32 / denom;
                for r in 0..size {
                    let rf = r as f32 / denom;
                    data.push([rf, gf, bf]);
                }
            }
        }

        Ok(Self {
            size,
            domain_min: [0.0, 0.0, 0.0],
            domain_max: [1.0, 1.0, 1.0],
            data,
        })
    }

    /// Parses a `.cube` 3D LUT from text.
    ///
    /// Supports `TITLE`, `LUT_3D_SIZE`, `DOMAIN_MIN`, `DOMAIN_MAX`, `#` comments,
    /// and blank lines. Rejects invalid dimensions, duplicate headers, invalid domains,
    /// and mismatched entry counts.
    pub fn from_cube_str(text: &str) -> Result<Self, MathError> {
        let mut size: Option<usize> = None;
        let mut domain_min = [0.0_f32; 3];
        let mut domain_max = [1.0_f32; 3];
        let mut data: Vec<[f32; 3]> = Vec::new();

        for (line_idx, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line_no = line_idx + 1;

            if line.starts_with("TITLE") {
                continue;
            }

            if let Some(rest) = line.strip_prefix("LUT_3D_SIZE") {
                if size.is_some() {
                    return Err(MathError::InvalidCubeLut(format!(
                        "line {line_no}: duplicate LUT_3D_SIZE"
                    )));
                }
                let parsed: usize = rest.trim().parse().map_err(|_| {
                    MathError::InvalidCubeLut(format!("line {line_no}: invalid LUT_3D_SIZE"))
                })?;
                if parsed < 2 {
                    return Err(MathError::InvalidCubeLut(format!(
                        "line {line_no}: LUT_3D_SIZE must be >= 2, got {parsed}"
                    )));
                }
                let expected = parsed
                    .checked_mul(parsed)
                    .and_then(|n| n.checked_mul(parsed))
                    .ok_or(MathError::DimensionOverflow)?;
                size = Some(parsed);
                data.reserve(expected);
                continue;
            }

            if let Some(rest) = line.strip_prefix("DOMAIN_MIN") {
                domain_min = parse_vec3(rest, line_no, "DOMAIN_MIN")?;
                continue;
            }

            if let Some(rest) = line.strip_prefix("DOMAIN_MAX") {
                domain_max = parse_vec3(rest, line_no, "DOMAIN_MAX")?;
                continue;
            }

            if line.starts_with("LUT_1D_SIZE") {
                return Err(MathError::InvalidCubeLut(format!(
                    "line {line_no}: LUT_1D_SIZE is not supported by Lut3D"
                )));
            }

            // Data entry: 3 finite floats
            let entry = parse_vec3(line, line_no, "RGB entry")?;
            data.push(entry);
        }

        let size = size.ok_or_else(|| {
            MathError::InvalidCubeLut("missing required LUT_3D_SIZE header".to_string())
        })?;

        for c in 0..3 {
            if domain_max[c].partial_cmp(&domain_min[c]) != Some(std::cmp::Ordering::Greater) {
                return Err(MathError::InvalidCubeLut(format!(
                    "invalid domain for channel {c}: min={} >= max={}",
                    domain_min[c], domain_max[c]
                )));
            }
        }

        let expected = size
            .checked_mul(size)
            .and_then(|n| n.checked_mul(size))
            .ok_or(MathError::DimensionOverflow)?;
        if data.len() != expected {
            return Err(MathError::InvalidCubeLut(format!(
                "expected {expected} entries for LUT_3D_SIZE {size}, got {}",
                data.len()
            )));
        }

        Ok(Self {
            size,
            domain_min,
            domain_max,
            data,
        })
    }

    /// Returns the raw LUT entries in `.cube` order (R fastest, then G, then B).
    #[inline]
    pub fn data(&self) -> &[[f32; 3]] {
        &self.data
    }

    #[inline]
    fn entry(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        self.data[(b * self.size + g) * self.size + r]
    }

    /// Samples the 3D LUT at `rgb` using exact tetrahedral interpolation.
    #[inline]
    pub fn sample_tetrahedral(&self, rgb: [f32; 3]) -> [f32; 3] {
        let last = self.size - 1;
        let scale = last as f32;

        let norm = |v: f32, lo: f32, hi: f32| -> f32 {
            let t = (v - lo) / (hi - lo);
            if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) }
        };

        let rf = norm(rgb[0], self.domain_min[0], self.domain_max[0]) * scale;
        let gf = norm(rgb[1], self.domain_min[1], self.domain_max[1]) * scale;
        let bf = norm(rgb[2], self.domain_min[2], self.domain_max[2]) * scale;

        let r0 = (rf.floor() as usize).min(last);
        let g0 = (gf.floor() as usize).min(last);
        let b0 = (bf.floor() as usize).min(last);
        let r1 = (r0 + 1).min(last);
        let g1 = (g0 + 1).min(last);
        let b1 = (b0 + 1).min(last);

        let dr = rf - r0 as f32;
        let dg = gf - g0 as f32;
        let db = bf - b0 as f32;

        let c000 = self.entry(r0, g0, b0);
        let c111 = self.entry(r1, g1, b1);

        let (wa, wb, wc, ca, cb) = if dr >= dg {
            if dg >= db {
                // dr >= dg >= db
                (dr, dg, db, self.entry(r1, g0, b0), self.entry(r1, g1, b0))
            } else if dr >= db {
                // dr >= db > dg
                (dr, db, dg, self.entry(r1, g0, b0), self.entry(r1, g0, b1))
            } else {
                // db > dr >= dg
                (db, dr, dg, self.entry(r0, g0, b1), self.entry(r1, g0, b1))
            }
        } else if db >= dg {
            // db >= dg > dr
            (db, dg, dr, self.entry(r0, g0, b1), self.entry(r0, g1, b1))
        } else if db >= dr {
            // dg > db >= dr
            (dg, db, dr, self.entry(r0, g1, b0), self.entry(r0, g1, b1))
        } else {
            // dg > dr > db
            (dg, dr, db, self.entry(r0, g1, b0), self.entry(r1, g1, b0))
        };

        [
            c000[0] + wa * (ca[0] - c000[0]) + wb * (cb[0] - ca[0]) + wc * (c111[0] - cb[0]),
            c000[1] + wa * (ca[1] - c000[1]) + wb * (cb[1] - ca[1]) + wc * (c111[1] - cb[1]),
            c000[2] + wa * (ca[2] - c000[2]) + wb * (cb[2] - ca[2]) + wc * (c111[2] - cb[2]),
        ]
    }

    /// Applies the 3D LUT in place to an RGBA `f32` buffer, leaving alpha untouched.
    pub fn apply_rgba_f32(&self, pixels: &mut [f32]) {
        for px in pixels.as_chunks_mut::<4>().0 {
            let out = self.sample_tetrahedral([px[0], px[1], px[2]]);
            px[0] = out[0];
            px[1] = out[1];
            px[2] = out[2];
        }
    }
}

fn parse_vec3(s: &str, line_no: usize, label: &str) -> Result<[f32; 3], MathError> {
    let mut parts = s.split_whitespace();
    let parse_next = |parts: &mut std::str::SplitWhitespace<'_>| -> Result<f32, MathError> {
        let tok = parts.next().ok_or_else(|| {
            MathError::InvalidCubeLut(format!("line {line_no}: expected 3 floats for {label}"))
        })?;
        let val: f32 = tok.parse().map_err(|_| {
            MathError::InvalidCubeLut(format!("line {line_no}: invalid float '{tok}' for {label}"))
        })?;
        if !val.is_finite() {
            return Err(MathError::InvalidCubeLut(format!(
                "line {line_no}: non-finite float '{tok}' for {label}"
            )));
        }
        Ok(val)
    };
    let r = parse_next(&mut parts)?;
    let g = parse_next(&mut parts)?;
    let b = parse_next(&mut parts)?;
    if parts.next().is_some() {
        return Err(MathError::InvalidCubeLut(format!(
            "line {line_no}: unexpected extra token in {label}"
        )));
    }
    Ok([r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lut1d_srgb_roundtrip_and_presets() {
        let to_lin = Lut1D::srgb_to_linear(1024).unwrap();
        let to_srgb = Lut1D::linear_to_srgb(1024).unwrap();
        assert_eq!(to_lin.len(), 1024);
        assert!(!to_lin.is_empty());

        for i in 0..=100 {
            let s = i as f32 / 100.0;
            let round = to_srgb.sample(to_lin.sample(s));
            assert!(
                (s - round).abs() < 1e-3,
                "sRGB roundtrip failed at {s}: got {round}"
            );
        }

        // Clamping and NaN handling.
        assert_eq!(to_lin.sample(-1.0), to_lin.sample(0.0));
        assert_eq!(to_lin.sample(2.0), to_lin.sample(1.0));
        assert_eq!(to_lin.sample(f32::NAN), to_lin.sample(0.0));

        // Rec.709 EOTF endpoints and monotonicity.
        let r709 = Lut1D::rec709_eotf(256).unwrap();
        assert!((r709.sample(0.0)).abs() < 1e-6);
        assert!((r709.sample(1.0) - 1.0).abs() < 1e-5);
        assert!(r709.sample(0.25) < r709.sample(0.5));
        assert!(r709.sample(0.5) < r709.sample(0.75));

        // Gamma curve.
        let g2 = Lut1D::gamma(257, 2.0).unwrap();
        assert!((g2.sample(0.5) - 0.25).abs() < 1e-4);

        // Validation errors.
        assert!(matches!(
            Lut1D::new(vec![0.0]),
            Err(MathError::InvalidLutSize(1, _))
        ));
        assert!(matches!(
            Lut1D::gamma(16, 0.0),
            Err(MathError::InvalidLutSize(16, _))
        ));
        assert!(matches!(
            Lut1D::gamma(16, -2.2),
            Err(MathError::InvalidLutSize(16, _))
        ));
    }

    #[test]
    fn lut3d_identity_tetrahedral_exact() {
        let lut = Lut3D::identity(5).unwrap();
        let samples = [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.5, 0.5, 0.5],
            [0.13, 0.47, 0.89],
            [0.91, 0.22, 0.37],
            [0.33, 0.77, 0.11],
            [0.1, 0.8, 0.4],
            [0.6, 0.2, 0.9],
        ];
        for rgb in samples {
            let out = lut.sample_tetrahedral(rgb);
            for c in 0..3 {
                assert!(
                    (out[c] - rgb[c]).abs() < 1e-5,
                    "identity mismatch for {rgb:?}: got {out:?}"
                );
            }
        }
        assert!(matches!(
            Lut3D::identity(1),
            Err(MathError::InvalidLutSize(1, _))
        ));
    }

    #[test]
    fn lut3d_cube_parse_transform_and_alpha() {
        // 2x2x2 cube that swaps R and B and scales G by 0.5, over domain [0.0, 2.0].
        let cube = "\
# Sample creative LUT
TITLE \"Swap RB Half G\"

LUT_3D_SIZE 2
DOMAIN_MIN 0.0 0.0 0.0
DOMAIN_MAX 2.0 2.0 2.0

0.0 0.0 0.0
0.0 0.0 1.0
0.0 0.5 0.0
0.0 0.5 1.0
1.0 0.0 0.0
1.0 0.0 1.0
1.0 0.5 0.0
1.0 0.5 1.0
";
        let lut = Lut3D::from_cube_str(cube).unwrap();
        assert_eq!(lut.size, 2);
        assert_eq!(lut.domain_min, [0.0, 0.0, 0.0]);
        assert_eq!(lut.domain_max, [2.0, 2.0, 2.0]);

        let out = lut.sample_tetrahedral([0.5, 1.0, 1.5]);
        assert!((out[0] - 0.75).abs() < 1e-5);
        assert!((out[1] - 0.25).abs() < 1e-5);
        assert!((out[2] - 0.25).abs() < 1e-5);

        // apply_rgba_f32 leaves alpha untouched.
        let mut pixels = vec![0.5, 1.0, 1.5, 0.42, 2.0, 2.0, 2.0, 0.99];
        lut.apply_rgba_f32(&mut pixels);
        assert!((pixels[0] - 0.75).abs() < 1e-5);
        assert!((pixels[1] - 0.25).abs() < 1e-5);
        assert!((pixels[2] - 0.25).abs() < 1e-5);
        assert_eq!(pixels[3], 0.42);
        assert!((pixels[4] - 1.0).abs() < 1e-5);
        assert!((pixels[5] - 0.5).abs() < 1e-5);
        assert!((pixels[6] - 1.0).abs() < 1e-5);
        assert_eq!(pixels[7], 0.99);
    }

    #[test]
    fn lut3d_cube_rejects_invalid_inputs() {
        // Missing size.
        assert!(matches!(
            Lut3D::from_cube_str("0.0 0.0 0.0\n"),
            Err(MathError::InvalidCubeLut(_))
        ));
        // Wrong entry count.
        assert!(matches!(
            Lut3D::from_cube_str("LUT_3D_SIZE 2\n0 0 0\n1 1 1\n"),
            Err(MathError::InvalidCubeLut(_))
        ));
        // Invalid size < 2.
        assert!(matches!(
            Lut3D::from_cube_str("LUT_3D_SIZE 1\n0 0 0\n"),
            Err(MathError::InvalidCubeLut(_))
        ));
        // Inverted domain.
        let bad_domain = "\
LUT_3D_SIZE 2
DOMAIN_MIN 1.0 0.0 0.0
DOMAIN_MAX 0.0 1.0 1.0
0 0 0
1 0 0
0 1 0
1 1 0
0 0 1
1 0 1
0 1 1
1 1 1
";
        assert!(matches!(
            Lut3D::from_cube_str(bad_domain),
            Err(MathError::InvalidCubeLut(_))
        ));
        // LUT_1D_SIZE unsupported.
        assert!(matches!(
            Lut3D::from_cube_str("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n"),
            Err(MathError::InvalidCubeLut(_))
        ));
    }
}
