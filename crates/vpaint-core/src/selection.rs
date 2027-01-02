use serde::{Deserialize, Serialize};

use crate::{
    color::Rgba8,
    effects::{gaussian_kernel, gaussian_radius},
    geom::{Point, Rect},
    surface::Surface,
};

/// How two selection masks are combined (the shift/ctrl modifiers of the
/// selection tools).
///
/// Formulas apply to the 8-bit coverage values `a` (this mask) and `b` (the
/// other mask); products are rounded to nearest and clamped to `u8`, so
/// anti-aliased edges survive combinations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionCombineMode {
    /// Copy the other mask (replaces any existing selection).
    #[default]
    Replace,
    /// Union: `max(a, b)`.
    Add,
    /// Difference: `a * (1 - b)`.
    Subtract,
    /// Intersection: `a * b`.
    Intersect,
    /// Symmetric difference: `a + b - 2ab`.
    Xor,
}

impl SelectionCombineMode {
    pub const ALL: [Self; 5] = [
        Self::Replace,
        Self::Add,
        Self::Subtract,
        Self::Intersect,
        Self::Xor,
    ];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Replace => "Replace",
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Intersect => "Intersect",
            Self::Xor => "Xor",
        }
    }
}

impl std::fmt::Display for SelectionCombineMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Traversal mode for [`magic_wand`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MagicWandOptions {
    /// 4-neighbour flood fill starting at the seed (only connected pixels).
    #[default]
    Contiguous,
    /// Every pixel within the tolerance, regardless of connectivity.
    Global,
}

impl MagicWandOptions {
    pub const ALL: [Self; 2] = [Self::Contiguous, Self::Global];

    pub const COUNT: usize = Self::ALL.len();

    pub const fn label(self) -> &'static str {
        match self {
            Self::Contiguous => "Contiguous",
            Self::Global => "Global",
        }
    }
}

impl std::fmt::Display for MagicWandOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Rounded `coverage_a * coverage_b / 255` for values in `0..=255`.
#[inline]
fn coverage_mul(a: u8, b: u8) -> u8 {
    (((u32::from(a) * u32::from(b)) + 127) / 255) as u8
}

/// Smallest accepted selection-transform scale factor.
pub const SELECTION_TRANSFORM_MIN_SCALE: f32 = 0.05;
/// Largest accepted selection-transform scale factor.
pub const SELECTION_TRANSFORM_MAX_SCALE: f32 = 20.0;
/// Default selection-transform scale factor.
pub const SELECTION_TRANSFORM_DEFAULT_SCALE: f32 = 1.0;

/// Clamp a selection-transform scale into `[0.05, 20]`; NaN -> `1`.
pub fn sanitize_selection_transform_scale(scale: f32) -> f32 {
    if scale.is_nan() {
        SELECTION_TRANSFORM_DEFAULT_SCALE
    } else {
        scale.clamp(SELECTION_TRANSFORM_MIN_SCALE, SELECTION_TRANSFORM_MAX_SCALE)
    }
}

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_SELECTION_IDENTITY: AtomicU64 = AtomicU64::new(1);

fn next_selection_identity() -> u64 {
    NEXT_SELECTION_IDENTITY.fetch_add(1, Ordering::Relaxed)
}

mod serde_arc_vec {
    use std::sync::Arc;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S>(mask: &Arc<Vec<u8>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        mask.as_slice().serialize(serializer)
    }

    pub(super) fn deserialize<'de, D>(deserializer: D) -> Result<Arc<Vec<u8>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Vec::<u8>::deserialize(deserializer).map(Arc::new)
    }
}

/// Exact O(1) cache revision for a [`Selection`] mask state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SelectionRevision {
    pub identity: u64,
    pub generation: u64,
}

/// 8-bit coverage mask selection (0 = unselected, 255 = fully selected).
///
/// The mask is soft: ellipse and polygon edges may carry intermediate coverage,
/// and every consumer multiplies coverage into its own alpha. All public
/// operations clip to the mask bounds and tolerate zero-sized selections.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Selection {
    width: u32,
    height: u32,
    #[serde(with = "serde_arc_vec")]
    mask: Arc<Vec<u8>>,
    #[serde(skip, default = "next_selection_identity")]
    identity: u64,
    #[serde(skip)]
    generation: u64,
}

impl PartialEq for Selection {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && (Arc::ptr_eq(&self.mask, &other.mask) || self.mask == other.mask)
    }
}

impl Eq for Selection {}

impl Selection {
    pub fn empty(width: u32, height: u32) -> Self {
        let len = (width as usize).saturating_mul(height as usize);
        Self {
            width,
            height,
            mask: Arc::new(vec![0; len]),
            identity: next_selection_identity(),
            generation: 0,
        }
    }

    pub fn full(width: u32, height: u32) -> Self {
        let len = (width as usize).saturating_mul(height as usize);
        Self {
            width,
            height,
            mask: Arc::new(vec![255; len]),
            identity: next_selection_identity(),
            generation: 0,
        }
    }

    pub fn from_mask(width: u32, height: u32, mask: Vec<u8>) -> Option<Self> {
        let expected = (width as usize).checked_mul(height as usize)?;
        if mask.len() != expected {
            return None;
        }
        Some(Self {
            width,
            height,
            mask: Arc::new(mask),
            identity: next_selection_identity(),
            generation: 0,
        })
    }

    /// Builds a selection covering every non-transparent pixel modified between
    /// `before` and `after`. Returns `None` when dimensions differ or no pixels
    /// were drawn.
    pub fn from_surface_diff(before: &Surface, after: &Surface) -> Option<Self> {
        if before.width() != after.width() || before.height() != after.height() {
            return None;
        }
        let b_px = before.pixels();
        let a_px = after.pixels();
        let mut mask = vec![0u8; a_px.len()];
        let mut any = false;
        for (i, (&bp, &ap)) in b_px.iter().zip(a_px.iter()).enumerate() {
            if ap != bp && ap.a > 0 {
                let cov = if bp.a == 0 { ap.a } else { 255 };
                mask[i] = cov;
                any = true;
            }
        }
        if !any {
            return None;
        }
        Self::from_mask(after.width(), after.height(), mask)
    }

    /// Builds a selection from the alpha channel of `surface` (all pixels with
    /// `a > 0`). Returns `None` when the surface is completely transparent.
    pub fn from_surface_alpha(surface: &Surface) -> Option<Self> {
        let px = surface.pixels();
        let mut mask = vec![0u8; px.len()];
        let mut any = false;
        for (i, &p) in px.iter().enumerate() {
            if p.a > 0 {
                mask[i] = p.a;
                any = true;
            }
        }
        if !any {
            return None;
        }
        Self::from_mask(surface.width(), surface.height(), mask)
    }

    pub fn rectangle(width: u32, height: u32, rect: Rect) -> Self {
        let mut s = Self::empty(width, height);
        s.add_rect(rect);
        s
    }

    pub fn ellipse(width: u32, height: u32, rect: Rect) -> Self {
        let mut s = Self::empty(width, height);
        s.add_ellipse(rect);
        s
    }

    /// Lasso / polygon selection mask via even-odd scanline fill. The polygon is
    /// implicitly closed; fewer than three points yield an empty selection.
    pub fn from_polygon(width: u32, height: u32, points: &[Point]) -> Self {
        let mut s = Self::empty(width, height);
        s.add_polygon(points);
        s
    }

    #[inline]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[inline]
    pub fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub fn revision(&self) -> SelectionRevision {
        SelectionRevision {
            identity: self.identity,
            generation: self.generation,
        }
    }

    #[inline]
    fn mask_for_mutation(&mut self) -> &mut Vec<u8> {
        if Arc::strong_count(&self.mask) > 1 {
            self.identity = next_selection_identity();
        }
        self.generation = self.generation.wrapping_add(1);
        Arc::make_mut(&mut self.mask)
    }

    #[inline]
    pub fn bounds_rect(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    #[inline]
    pub fn mask(&self) -> &[u8] {
        &self.mask
    }

    #[inline]
    pub fn mask_mut(&mut self) -> &mut [u8] {
        self.mask_for_mutation().as_mut_slice()
    }

    pub fn is_empty(&self) -> bool {
        self.mask.iter().all(|&v| v == 0)
    }

    /// Number of pixels with non-zero coverage.
    pub fn pixel_count(&self) -> usize {
        self.mask.iter().filter(|&&v| v > 0).count()
    }

    #[inline]
    pub fn coverage(&self, p: Point) -> u8 {
        if p.x < 0 || p.y < 0 || p.x >= self.width as i32 || p.y >= self.height as i32 {
            return 0;
        }
        self.mask[p.y as usize * self.width as usize + p.x as usize]
    }

    /// Set one pixel's coverage; returns `false` if the point is out of bounds.
    #[inline]
    pub fn set_coverage(&mut self, p: Point, coverage: u8) -> bool {
        if p.x < 0 || p.y < 0 || p.x >= self.width as i32 || p.y >= self.height as i32 {
            return false;
        }
        let i = p.y as usize * self.width as usize + p.x as usize;
        self.mask_for_mutation()[i] = coverage;
        true
    }

    /// Tight bounding box of all non-zero coverage pixels.
    pub fn bounds(&self) -> Option<Rect> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let mut min_x = self.width;
        let mut max_x = 0u32;
        let mut min_y = self.height;
        let mut max_y = 0u32;
        let mut any = false;
        for y in 0..self.height {
            let row = &self.mask
                [y as usize * self.width as usize..(y as usize + 1) * self.width as usize];
            let Some(first) = row.iter().position(|&v| v > 0) else {
                continue;
            };
            let last = row
                .iter()
                .rposition(|&v| v > 0)
                .expect("position found a non-zero pixel");
            any = true;
            min_x = min_x.min(first as u32);
            max_x = max_x.max(last as u32);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        any.then(|| {
            Rect::new(
                min_x as i32,
                min_y as i32,
                max_x - min_x + 1,
                max_y - min_y + 1,
            )
        })
    }

    /// Set full coverage for the intersection of `rect` and the selection.
    pub fn add_rect(&mut self, rect: Rect) {
        let Some(r) = rect.intersect(self.bounds_rect()) else {
            return;
        };
        let width = self.width as usize;
        let mask = self.mask_for_mutation();
        for y in r.y..r.bottom() {
            let row = y as usize * width + r.x as usize;
            mask[row..row + r.width as usize].fill(255);
        }
    }

    /// Add an anti-aliased ellipse (2x2 supersampling).
    pub fn add_ellipse(&mut self, rect: Rect) {
        let Some(r) = rect.intersect(self.bounds_rect()) else {
            return;
        };
        if r.width == 0 || r.height == 0 {
            return;
        }
        let cx = r.x as f32 + r.width as f32 / 2.0;
        let cy = r.y as f32 + r.height as f32 / 2.0;
        let rx = (r.width as f32 / 2.0).max(0.5);
        let ry = (r.height as f32 / 2.0).max(0.5);
        let width = self.width as usize;
        let mask = self.mask_for_mutation();
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                let mut hits = 0u32;
                for sy in [0.25f32, 0.75] {
                    for sx in [0.25f32, 0.75] {
                        let px = (x as f32 + sx - cx) / rx;
                        let py = (y as f32 + sy - cy) / ry;
                        if px * px + py * py <= 1.0 {
                            hits += 1;
                        }
                    }
                }
                let v = (hits * 255 / 4) as u8;
                let idx = y as usize * width + x as usize;
                mask[idx] = mask[idx].max(v);
            }
        }
    }

    /// Add a lasso/polygon mask (even-odd fill) to the selection.
    pub fn add_polygon(&mut self, points: &[Point]) {
        if points.len() < 3 || self.width == 0 || self.height == 0 {
            return;
        }
        // Edges as (x0, y0, x1, y1) in f64; f64 represents every i32 exactly.
        let mut edges = Vec::with_capacity(points.len());
        for i in 0..points.len() {
            let a = points[i];
            let b = points[(i + 1) % points.len()];
            if a.y == b.y {
                // Horizontal edges never cross a scanline.
                continue;
            }
            edges.push((
                f64::from(a.x),
                f64::from(a.y),
                f64::from(b.x),
                f64::from(b.y),
            ));
        }
        if edges.is_empty() {
            return;
        }

        let min_y = points.iter().map(|p| p.y).min().unwrap_or(0);
        let max_y = points.iter().map(|p| p.y).max().unwrap_or(0);
        let y_start = min_y.max(0) as u32;
        let y_end = max_y.max(0) as u32;
        let width_u32 = self.width;
        let width_usize = self.width as usize;
        let height_u32 = self.height;
        let mask = self.mask_for_mutation();
        let mut crossings: Vec<f64> = Vec::with_capacity(edges.len());
        for y in y_start..=y_end.min(height_u32.saturating_sub(1)) {
            let sample_y = f64::from(y) + 0.5;
            crossings.clear();
            for &(ax, ay, bx, by) in &edges {
                // Half-open rule: counts each vertex exactly once per row.
                if (ay <= sample_y) != (by <= sample_y) {
                    let x = ax + (sample_y - ay) / (by - ay) * (bx - ax);
                    if x.is_finite() {
                        crossings.push(x);
                    }
                }
            }
            if crossings.len() < 2 {
                continue;
            }
            crossings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in crossings.as_chunks::<2>().0 {
                // Pixel x is covered when its center x+0.5 lies in [x0, x1).
                let start = ((pair[0] - 0.5).ceil()).clamp(0.0, f64::from(width_u32)) as usize;
                let end = ((pair[1] - 0.5).ceil()).clamp(0.0, f64::from(width_u32)) as usize;
                if start < end {
                    let row = y as usize * width_usize;
                    mask[row + start..row + end].fill(255);
                }
            }
        }
    }

    /// Remove coverage inside `rect`.
    pub fn subtract_rect(&mut self, rect: Rect) {
        let Some(r) = rect.intersect(self.bounds_rect()) else {
            return;
        };
        let width = self.width as usize;
        let mask = self.mask_for_mutation();
        for y in r.y..r.bottom() {
            let row = y as usize * width + r.x as usize;
            mask[row..row + r.width as usize].fill(0);
        }
    }

    /// Return the inverted mask (`255 - coverage` per pixel). The receiver is
    /// unchanged; anti-aliased coverage values are complemented, so a soft edge
    /// stays soft.
    pub fn inverted(&self) -> Selection {
        let mut out = self.clone();
        out.invert();
        out
    }

    /// Translate the mask by `(dx, dy)` pixels, keeping the same dimensions.
    ///
    /// Each destination pixel takes the coverage of the source pixel
    /// `(x - dx, y - dy)`; pixels whose source lies outside the mask become `0`.
    /// The receiver is not modified. Extreme offsets are handled with `i64`
    /// arithmetic, so this never panics or overflows.
    pub fn translate(&self, dx: i32, dy: i32) -> Selection {
        let mut out = Selection::empty(self.width, self.height);
        let width = i64::from(self.width);
        let height = i64::from(self.height);
        let out_mask = Arc::make_mut(&mut out.mask);
        for y in 0..height {
            let source_y = y - i64::from(dy);
            if source_y < 0 || source_y >= height {
                continue;
            }
            let first = i64::from(dx).max(0);
            let last = (width + i64::from(dx)).min(width);
            if first < last {
                let count = (last - first) as usize;
                let source_start = (source_y * width + first - i64::from(dx)) as usize;
                let destination_start = (y * width + first) as usize;
                out_mask[destination_start..destination_start + count]
                    .copy_from_slice(&self.mask[source_start..source_start + count]);
            }
        }
        out
    }

    /// Scale and rotate the mask around its centre, keeping the dimensions.
    ///
    /// The centre is `(w/2, h/2)`. For every destination pixel the source pixel
    /// is the nearest neighbour of the inverse mapping
    /// `p_src = R(-angle) * ((p_dst - centre) / scale) + centre`; source pixels
    /// outside the mask contribute `0`, otherwise the coverage is copied
    /// unchanged (soft edges are preserved, no interpolation). `scale_x` and
    /// `scale_y` clamp to `[0.05, 20]` (NaN -> 1); `angle_degrees` is normalized
    /// modulo 360 (non-finite -> 0). Zero-sized selections stay empty.
    pub fn transformed(&self, scale_x: f32, scale_y: f32, angle_degrees: f32) -> Selection {
        let scale_x = sanitize_selection_transform_scale(scale_x);
        let scale_y = sanitize_selection_transform_scale(scale_y);
        let mut out = Selection::empty(self.width, self.height);
        if self.width == 0 || self.height == 0 {
            return out;
        }
        let width = self.width as f32;
        let height = self.height as f32;
        let width_usize = self.width as usize;
        let height_usize = self.height as usize;
        let centre_x = width / 2.0;
        let centre_y = height / 2.0;
        let angle = if angle_degrees.is_finite() {
            angle_degrees.rem_euclid(360.0)
        } else {
            0.0
        };
        let (sin, cos) = angle.to_radians().sin_cos();
        let out_mask = Arc::make_mut(&mut out.mask);
        for y in 0..height_usize {
            for x in 0..width_usize {
                let offset_x = (x as f32 - centre_x) / scale_x;
                let offset_y = (y as f32 - centre_y) / scale_y;
                // R(-angle) applied to the centred, unscaled destination offset.
                let source_x = (offset_x * cos + offset_y * sin + centre_x).round();
                let source_y = (-offset_x * sin + offset_y * cos + centre_y).round();
                if source_x < 0.0 || source_y < 0.0 || source_x >= width || source_y >= height {
                    continue;
                }
                let source_x = source_x as usize;
                let source_y = source_y as usize;
                out_mask[y * width_usize + x] = self.mask[source_y * width_usize + source_x];
            }
        }
        out
    }

    /// Boundary edges of the selected region as pixel-corner coordinate pairs.
    ///
    /// A pixel counts as selected when its coverage is both non-zero and
    /// `>= threshold` (so a threshold of `0` still treats completely unselected
    /// pixels as outside; an empty selection always yields no segments). For
    /// every selected pixel every side whose neighbour is outside the mask or
    /// not selected emits one segment, using corner coordinates in
    /// `0..=width` / `0..=height`:
    ///
    /// * top: `[(x, y), (x+1, y)]`
    /// * bottom: `[(x, y+1), (x+1, y+1)]`
    /// * left: `[(x, y), (x, y+1)]`
    /// * right: `[(x+1, y), (x+1, y+1)]`
    ///
    /// Each boundary edge is emitted exactly once (only from its selected side),
    /// in row-major pixel order. Zero-sized masks return an empty vector.
    pub fn boundary_segments(&self, threshold: u8) -> Vec<[Point; 2]> {
        let width = self.width as i64;
        let height = self.height as i64;
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let min_cov = threshold.max(1);
        let is_selected =
            |x: i64, y: i64| -> bool { self.mask[(y * width + x) as usize] >= min_cov };
        let mut segments = Vec::new();
        for y in 0..height {
            for x in 0..width {
                if !is_selected(x, y) {
                    continue;
                }
                let (left, top) = (x as i32, y as i32);
                let (right, bottom) = (left + 1, top + 1);
                if y == 0 || !is_selected(x, y - 1) {
                    segments.push([Point::new(left, top), Point::new(right, top)]);
                }
                if y + 1 == height || !is_selected(x, y + 1) {
                    segments.push([Point::new(left, bottom), Point::new(right, bottom)]);
                }
                if x == 0 || !is_selected(x - 1, y) {
                    segments.push([Point::new(left, top), Point::new(left, bottom)]);
                }
                if x + 1 == width || !is_selected(x + 1, y) {
                    segments.push([Point::new(right, top), Point::new(right, bottom)]);
                }
            }
        }
        segments
    }

    /// Boundary edges with collinear adjacent horizontal and vertical edges
    /// merged into maximal runs. Produces the exact same geometric outline as
    /// [`Self::boundary_segments`] with dramatically fewer segments (e.g. 4
    /// instead of `2*(w+h)` for a rectangle).
    pub fn merged_boundary_segments(&self, threshold: u8) -> Vec<[Point; 2]> {
        Self::merged_boundary_segments_from_grid(
            self.mask.as_slice(),
            self.width as usize,
            self.height as usize,
            threshold,
            1,
            usize::MAX,
        )
        .unwrap_or_default()
    }

    /// Like [`Self::merged_boundary_segments`], but bounds the segment count to
    /// `max_segments` by automatically coarsening the boundary grid (2×, 4×, 8×…)
    /// for heavily speckled/textured masks (such as Charcoal Tooth auto-select)
    /// so interactive overlay rendering stays 60+ FPS even on 4K/8K canvases.
    pub fn merged_boundary_segments_capped(
        &self,
        threshold: u8,
        max_segments: usize,
    ) -> Vec<[Point; 2]> {
        let width = self.width as usize;
        let height = self.height as usize;
        if width == 0 || height == 0 || max_segments == 0 {
            return Vec::new();
        }
        let min_cov = threshold.max(1);
        let mask = self.mask.as_slice();
        if let Some(exact) = Self::merged_boundary_segments_from_grid(
            mask,
            width,
            height,
            min_cov,
            1,
            max_segments,
        ) {
            return exact;
        }
        let mut block = 2usize;
        loop {
            let bw = width.div_ceil(block);
            let bh = height.div_ceil(block);
            let mut coarse = vec![0u8; bw * bh];
            for y in 0..height {
                let row = &mask[y * width..(y + 1) * width];
                if !row_any_selected(row, min_cov) {
                    continue;
                }
                let cy_row = (y / block) * bw;
                for (x, &v) in row.iter().enumerate() {
                    if v >= min_cov {
                        coarse[cy_row + (x / block)] = 255;
                    }
                }
            }
            if let Some(mut segs) = Self::merged_boundary_segments_from_grid(
                &coarse,
                bw,
                bh,
                1,
                block as i32,
                max_segments,
            ) {
                let max_x = width as i32;
                let max_y = height as i32;
                for [a, b] in &mut segs {
                    a.x = a.x.min(max_x);
                    a.y = a.y.min(max_y);
                    b.x = b.x.min(max_x);
                    b.y = b.y.min(max_y);
                }
                return segs;
            }
            if bw <= 1 && bh <= 1 {
                return Vec::new();
            }
            block = block.saturating_mul(2);
        }
    }

    fn merged_boundary_segments_from_grid(
        mask: &[u8],
        width: usize,
        height: usize,
        threshold: u8,
        scale: i32,
        max_segments: usize,
    ) -> Option<Vec<[Point; 2]>> {
        if width == 0 || height == 0 {
            return Some(Vec::new());
        }
        let min_cov = threshold.max(1);
        let mut segments = Vec::new();
        // Open vertical runs indexed by column x: left edge sits at x, right at x + 1.
        let mut open_left: Vec<Option<i32>> = vec![None; width];
        let mut open_right: Vec<Option<i32>> = vec![None; width];
        let mut prev_row_any = false;
        let mut has_open_vertical = false;

        for y in 0..height {
            let row = &mask[y * width..(y + 1) * width];
            let row_any = row_any_selected(row, min_cov);
            if !row_any && !prev_row_any && !has_open_vertical {
                continue;
            }
            let prev_row = (y > 0).then(|| &mask[(y - 1) * width..y * width]);
            let next_row = (y + 1 < height).then(|| &mask[(y + 1) * width..(y + 2) * width]);
            let yi = y as i32;

            let mut top_start: Option<i32> = None;
            let mut bottom_start: Option<i32> = None;
            let mut still_open = false;

            for x in 0..width {
                let selected = row[x] >= min_cov;
                let has_top = selected && prev_row.is_none_or(|prev| prev[x] < min_cov);
                let has_bottom = selected && next_row.is_none_or(|next| next[x] < min_cov);
                let has_left = selected && (x == 0 || row[x - 1] < min_cov);
                let has_right = selected && (x + 1 == width || row[x + 1] < min_cov);
                let xi = x as i32;

                if has_top {
                    top_start.get_or_insert(xi);
                } else if let Some(x0) = top_start.take() {
                    segments.push([
                        Point::new(x0 * scale, yi * scale),
                        Point::new(xi * scale, yi * scale),
                    ]);
                }

                if has_bottom {
                    bottom_start.get_or_insert(xi);
                } else if let Some(x0) = bottom_start.take() {
                    segments.push([
                        Point::new(x0 * scale, (yi + 1) * scale),
                        Point::new(xi * scale, (yi + 1) * scale),
                    ]);
                }

                if has_left {
                    open_left[x].get_or_insert(yi);
                    still_open = true;
                } else if let Some(y0) = open_left[x].take() {
                    segments.push([
                        Point::new(xi * scale, y0 * scale),
                        Point::new(xi * scale, yi * scale),
                    ]);
                }

                if has_right {
                    open_right[x].get_or_insert(yi);
                    still_open = true;
                } else if let Some(y0) = open_right[x].take() {
                    segments.push([
                        Point::new((xi + 1) * scale, y0 * scale),
                        Point::new((xi + 1) * scale, yi * scale),
                    ]);
                }
            }

            let wi = width as i32;
            if let Some(x0) = top_start {
                segments.push([
                    Point::new(x0 * scale, yi * scale),
                    Point::new(wi * scale, yi * scale),
                ]);
            }
            if let Some(x0) = bottom_start {
                segments.push([
                    Point::new(x0 * scale, (yi + 1) * scale),
                    Point::new(wi * scale, (yi + 1) * scale),
                ]);
            }
            if segments.len() > max_segments {
                return None;
            }
            prev_row_any = row_any;
            has_open_vertical = still_open;
        }

        let hi = height as i32;
        for (x, start) in open_left.into_iter().enumerate() {
            if let Some(y0) = start {
                let xi = x as i32;
                segments.push([
                    Point::new(xi * scale, y0 * scale),
                    Point::new(xi * scale, hi * scale),
                ]);
            }
        }
        for (x, start) in open_right.into_iter().enumerate() {
            if let Some(y0) = start {
                let xi = x as i32 + 1;
                segments.push([
                    Point::new(xi * scale, y0 * scale),
                    Point::new(xi * scale, hi * scale),
                ]);
            }
        }
        if segments.len() > max_segments {
            return None;
        }

        Some(segments)
    }

    /// Invert the mask (preserves anti-aliased edges).
    pub fn invert(&mut self) {
        for v in self.mask_for_mutation() {
            *v = 255 - *v;
        }
    }

    /// Combine this mask with `other` in place. Mismatched dimensions leave the
    /// selection untouched (use [`Self::try_combine`] to observe that case).
    pub fn combine(&mut self, other: &Selection, mode: SelectionCombineMode) {
        let _ = self.try_combine(other, mode);
    }

    /// Fallible version of [`Self::combine`]: returns `false` (and changes
    /// nothing) when the two masks have different dimensions.
    pub fn try_combine(&mut self, other: &Selection, mode: SelectionCombineMode) -> bool {
        if self.width != other.width || self.height != other.height {
            return false;
        }
        match mode {
            SelectionCombineMode::Replace => {
                if !Arc::ptr_eq(&self.mask, &other.mask) {
                    self.identity = next_selection_identity();
                    self.mask = Arc::clone(&other.mask);
                }
                self.generation = self.generation.wrapping_add(1);
            }
            SelectionCombineMode::Add => {
                for (a, &b) in self.mask_for_mutation().iter_mut().zip(other.mask.iter()) {
                    *a = (*a).max(b);
                }
            }
            SelectionCombineMode::Subtract => {
                for (a, &b) in self.mask_for_mutation().iter_mut().zip(other.mask.iter()) {
                    *a = coverage_mul(*a, 255 - b);
                }
            }
            SelectionCombineMode::Intersect => {
                for (a, &b) in self.mask_for_mutation().iter_mut().zip(other.mask.iter()) {
                    *a = coverage_mul(*a, b);
                }
            }
            SelectionCombineMode::Xor => {
                for (a, &b) in self.mask_for_mutation().iter_mut().zip(other.mask.iter()) {
                    let product = u16::from(coverage_mul(*a, b));
                    *a = (u16::from(*a) + u16::from(b))
                        .saturating_sub(2 * product)
                        .min(255) as u8;
                }
            }
        }
        true
    }

    /// Non-mutating [`Self::combine`]: `None` on dimension mismatch.
    pub fn combined(&self, other: &Selection, mode: SelectionCombineMode) -> Option<Selection> {
        let mut out = self.clone();
        out.try_combine(other, mode).then_some(out)
    }

    /// Soften the mask with a separable Gaussian, returning a new selection
    /// (the receiver is unchanged).
    ///
    /// The mask is convolved in f32 with the same normalized taps as
    /// [`crate::effects::gaussian_kernel`] (`r = round(radius)`,
    /// `sigma = max(radius/2, 0.5)`, radius clamped to `[0, 64]`, NaN -> 0),
    /// sampling with edge-repeat. `radius <= 0` (or a rounded radius of 0) is a
    /// byte-exact clone.
    pub fn feather(&self, radius: f32) -> Selection {
        let taps = gaussian_radius(radius);
        if taps == 0 || self.width == 0 || self.height == 0 {
            return self.clone();
        }
        let kernel = gaussian_kernel(radius);
        let width = self.width as usize;
        let height = self.height as usize;
        let k_len = kernel.len();
        let k_rad = k_len.saturating_sub(1);

        // Horizontal pass into f32 scratch in [0, 255] scale (no per-tap / 255.0).
        let mut temp = vec![0.0f32; width * height];
        let src_mask = &self.mask;
        crate::parallel::par_rows_mut(&mut temp, width, height, |y, row_out| {
            let srow = &src_mask[y * width..(y + 1) * width];
            let k0 = kernel[0];
            let left_end = k_rad.min(width);
            let right_start = width.saturating_sub(k_rad).max(left_end);

            // Left border
            for x in 0..left_end {
                let mut acc = f32::from(srow[x]) * k0;
                let xi = x as i64;
                for (k, &w) in kernel.iter().enumerate().skip(1) {
                    let x0 = edge_index(xi - k as i64, width);
                    let x1 = edge_index(xi + k as i64, width);
                    acc += (f32::from(srow[x0]) + f32::from(srow[x1])) * w;
                }
                row_out[x] = acc;
            }
            // Branch-free interior
            for x in left_end..right_start {
                let mut acc = f32::from(srow[x]) * k0;
                for (k, &w) in kernel.iter().enumerate().skip(1) {
                    acc += (f32::from(srow[x - k]) + f32::from(srow[x + k])) * w;
                }
                row_out[x] = acc;
            }
            // Right border
            for x in right_start..width {
                let mut acc = f32::from(srow[x]) * k0;
                let xi = x as i64;
                for (k, &w) in kernel.iter().enumerate().skip(1) {
                    let x0 = edge_index(xi - k as i64, width);
                    let x1 = edge_index(xi + k as i64, width);
                    acc += (f32::from(srow[x0]) + f32::from(srow[x1])) * w;
                }
                row_out[x] = acc;
            }
        });

        // Loop-interchanged vertical pass (outer y, inner k, inner x) for L1 locality + auto-vec.
        let mut out = Selection::empty(self.width, self.height);
        let out_mask = Arc::make_mut(&mut out.mask);
        let temp_ref = &temp;
        let k0 = kernel[0];
        crate::parallel::par_rows_mut(out_mask, width, height, |y, row_out| {
            let mut acc_row = vec![0.0f32; width];
            let center = &temp_ref[y * width..(y + 1) * width];
            for (d, &s) in acc_row.iter_mut().zip(center) {
                *d = s * k0;
            }
            let yi = y as i64;
            for (k, &w) in kernel.iter().enumerate().skip(1) {
                let r0 = edge_index(yi - k as i64, height) * width;
                let r1 = edge_index(yi + k as i64, height) * width;
                let s0 = &temp_ref[r0..r0 + width];
                let s1 = &temp_ref[r1..r1 + width];
                for x in 0..width {
                    acc_row[x] += (s0[x] + s1[x]) * w;
                }
            }
            for (dst, &v) in row_out.iter_mut().zip(&acc_row) {
                *dst = v.clamp(0.0, 255.0).round() as u8;
            }
        });
        out
    }

    pub fn clear(&mut self) {
        self.mask_for_mutation().fill(0);
    }

    /// Expand (dilate) the selection outward by `radius` pixels using a circular kernel.
    /// Uses $O(W \cdot H)$ 2-pass Euclidean Distance Transform for binary masks and
    /// chord-decomposed $O(W \cdot H \cdot R)$ parallel monotonic-deque pass for soft masks.
    pub fn grow(&self, radius: u32) -> Selection {
        let r = radius.min(256) as i32;
        if r == 0 || self.width == 0 || self.height == 0 || self.is_empty() {
            return self.clone();
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let src = self.mask();
        let is_binary = src.iter().all(|&v| v == 0 || v == 255);
        if is_binary {
            let mask: Vec<bool> = src.iter().map(|&v| v == 255).collect();
            let dist_sq = crate::parallel::euclidean_distance_sq_2d(&mask, w, h);
            let r2 = (r as f32) * (r as f32) + 1e-3;
            let out: Vec<u8> = dist_sq
                .into_iter()
                .map(|d2| if d2 <= r2 { 255 } else { 0 })
                .collect();
            return Selection::from_mask(self.width, self.height, out).expect("dimensions match");
        }
        let out = circular_morph_soft(src, w, h, r, true);
        Selection::from_mask(self.width, self.height, out).expect("dimensions match")
    }

    /// Contract (erode) the selection inward by `radius` pixels using a circular kernel.
    /// Pixels outside the canvas are treated as unselected (`0`).
    /// Uses $O(W \cdot H)$ 2-pass EDT for binary masks and chord-decomposed $O(W \cdot H \cdot R)$
    /// parallel monotonic-deque pass for soft masks.
    pub fn shrink(&self, radius: u32) -> Selection {
        let r = radius.min(256) as i32;
        if r == 0 || self.width == 0 || self.height == 0 || self.is_empty() {
            return self.clone();
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let src = self.mask();
        let is_binary = src.iter().all(|&v| v == 0 || v == 255);
        if is_binary {
            // Pad by 1 pixel of unselected border so canvas edges erode inward identically.
            let pw = w + 2;
            let ph = h + 2;
            let mut bg = vec![true; pw * ph];
            for y in 0..h {
                let srow = &src[y * w..(y + 1) * w];
                let drow = &mut bg[(y + 1) * pw + 1..(y + 1) * pw + 1 + w];
                for (d, &s) in drow.iter_mut().zip(srow) {
                    if s == 255 {
                        *d = false;
                    }
                }
            }
            let dist_sq = crate::parallel::euclidean_distance_sq_2d(&bg, pw, ph);
            let r2 = (r as f32) * (r as f32) + 1e-3;
            let mut out = vec![0u8; w * h];
            crate::parallel::par_rows_mut(&mut out, w, h, |y, row_out| {
                let drow = &dist_sq[(y + 1) * pw + 1..(y + 1) * pw + 1 + w];
                for (dst, &d2) in row_out.iter_mut().zip(drow) {
                    if d2 > r2 {
                        *dst = 255;
                    }
                }
            });
            return Selection::from_mask(self.width, self.height, out).expect("dimensions match");
        }
        let out = circular_morph_soft(src, w, h, r, false);
        Selection::from_mask(self.width, self.height, out).expect("dimensions match")
    }

    /// Turn the selection into a border ring of `width` pixels centered on its boundary.
    pub fn border(&self, width: u32) -> Selection {
        let w_px = width.min(256);
        if w_px == 0 || self.width == 0 || self.height == 0 || self.is_empty() {
            return Selection::empty(self.width, self.height);
        }
        let outer_r = w_px.div_ceil(2);
        let inner_r = w_px / 2;
        let outer = self.grow(outer_r);
        let inner = if inner_r > 0 {
            self.shrink(inner_r)
        } else {
            self.clone()
        };
        let out: Vec<u8> = outer
            .mask()
            .iter()
            .zip(inner.mask())
            .map(|(&o, &i)| o.saturating_sub(i))
            .collect();
        Selection::from_mask(self.width, self.height, out).expect("dimensions match")
    }

    /// Smooth jagged selection edges by feathering with `radius` and re-contrasting
    /// around the 50% contour while preserving anti-aliasing.
    pub fn smooth(&self, radius: u32) -> Selection {
        let r = radius.min(64);
        if r == 0 || self.width == 0 || self.height == 0 || self.is_empty() {
            return self.clone();
        }
        let blurred = self.feather(r as f32);
        let out: Vec<u8> = blurred
            .mask()
            .iter()
            .map(|&v| {
                let f = f32::from(v) / 255.0;
                // Smooth S-curve tightening around 0.5
                let s = ((f - 0.5) * 4.0 + 0.5).clamp(0.0, 1.0);
                (s * 255.0).round() as u8
            })
            .collect();
        Selection::from_mask(self.width, self.height, out).expect("dimensions match")
    }

    /// Paint a single soft circular dab onto the selection coverage mask.
    ///
    /// When `add` is true, coverage increases via `max(dst, alpha)`.
    /// When `add` is false, coverage decreases via `min(dst, 255 - alpha)`.
    /// Returns `true` if at least one byte changed (and bumps `generation`).
    pub fn paint_brush_dab(
        &mut self,
        center: Point,
        radius: f32,
        hardness: f32,
        add: bool,
    ) -> bool {
        if self.width == 0 || self.height == 0 {
            return false;
        }
        let r = if radius.is_finite() {
            radius.clamp(0.5, 256.0)
        } else {
            return false;
        };
        let h = if hardness.is_finite() {
            hardness.clamp(0.0, 1.0)
        } else {
            0.75
        };
        let inner = r * h;
        let span = (r - inner).max(1e-5);
        let x0 = (center.x as f32 - r).floor().max(0.0) as i32;
        let y0 = (center.y as f32 - r).floor().max(0.0) as i32;
        let x1 = (center.x as f32 + r).ceil().min(self.width as f32 - 1.0) as i32;
        let y1 = (center.y as f32 + r).ceil().min(self.height as f32 - 1.0) as i32;
        if x1 < x0 || y1 < y0 {
            return false;
        }
        let w = self.width as usize;
        let r_sq = r * r;
        let prev_gen = self.generation;
        let prev_id = self.identity;
        let mask = self.mask_for_mutation();
        let mut changed = false;
        for y in y0..=y1 {
            let dy = y as f32 - center.y as f32;
            let dy_sq = dy * dy;
            let row = (y as usize) * w;
            for x in x0..=x1 {
                let dx = x as f32 - center.x as f32;
                let d_sq = dx * dx + dy_sq;
                if d_sq > r_sq {
                    continue;
                }
                let alpha = if h >= 1.0 || d_sq <= inner * inner {
                    255u8
                } else {
                    let d = d_sq.sqrt();
                    let t = (1.0 - (d - inner) / span).clamp(0.0, 1.0);
                    (t * 255.0).round() as u8
                };
                if alpha == 0 {
                    continue;
                }
                let dst = &mut mask[row + x as usize];
                let next = if add {
                    (*dst).max(alpha)
                } else {
                    (*dst).min(255 - alpha)
                };
                if next != *dst {
                    *dst = next;
                    changed = true;
                }
            }
        }
        if !changed && self.identity == prev_id {
            self.generation = prev_gen;
        }
        changed
    }

    /// Paint a continuous soft brush stroke from `from` to `to` onto the selection
    /// coverage mask with spacing `max(1.0, radius * 0.25)`. Returns `true` if any
    /// byte changed.
    pub fn paint_brush_stroke(
        &mut self,
        from: Point,
        to: Point,
        radius: f32,
        hardness: f32,
        add: bool,
    ) -> bool {
        if self.width == 0 || self.height == 0 || !radius.is_finite() {
            return false;
        }
        let r = radius.clamp(0.5, 256.0);
        let spacing = (r * 0.25).max(1.0);
        let dx = (to.x - from.x) as f32;
        let dy = (to.y - from.y) as f32;
        let dist = (dx * dx + dy * dy).sqrt();
        let steps = (dist / spacing).ceil().max(1.0) as usize;
        let mut changed = false;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let p = Point::new(
                (from.x as f32 + dx * t).round() as i32,
                (from.y as f32 + dy * t).round() as i32,
            );
            if self.paint_brush_dab(p, r, hardness, add) {
                changed = true;
            }
        }
        changed
    }

    /// Clips this selection mask by `surface`'s alpha channel so fully transparent
    /// pixels (`a == 0`) always have zero coverage and semi-transparent edges stay
    /// crisp. Returns a clone unchanged when dimensions differ or `surface` is
    /// completely opaque.
    pub fn clip_to_surface_alpha(&self, surface: &Surface) -> Selection {
        if self.width != surface.width() || self.height != surface.height() {
            return self.clone();
        }
        if surface.pixels().iter().all(|p| p.a == 255) {
            return self.clone();
        }
        let mask: Vec<u8> = self
            .mask
            .iter()
            .zip(surface.pixels().iter())
            .map(|(&m, px)| {
                if m == 0 || px.a == 0 {
                    0
                } else if px.a == 255 {
                    m
                } else {
                    ((u32::from(m) * u32::from(px.a) + 127) / 255) as u8
                }
            })
            .collect();
        Selection::from_mask(self.width, self.height, mask).unwrap_or_else(|| self.clone())
    }

    /// Edge-aware mask refinement using a fast $O(N)$ separable Guided Filter
    /// (He et al.) guided by `guide`'s premultiplied luminance. Snaps coarse masks
    /// (such as MobileSAM's 256×256 decoder output) onto real pixel edges.
    pub fn refine_edges_guided(&self, guide: &Surface, radius: u32, eps: f32) -> Selection {
        if self.width != guide.width()
            || self.height != guide.height()
            || self.width == 0
            || self.height == 0
            || radius == 0
        {
            return self.clone();
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let n = w * h;
        let r = (radius as usize).clamp(1, 64);
        let eps = if eps.is_finite() {
            eps.clamp(1e-5, 1.0)
        } else {
            0.002
        };

        // Premultiplied-aware normalized luminance guide I in [0, 1].
        let mut guide_i = vec![0.0f32; n];
        for (dst, px) in guide_i.iter_mut().zip(guide.pixels().iter()) {
            let a = px.a as f32 * (1.0 / 255.0);
            let luma = (0.299 * px.r as f32 + 0.587 * px.g as f32 + 0.114 * px.b as f32)
                * (1.0 / 255.0);
            *dst = luma * a;
        }
        let mut mask_p = vec![0.0f32; n];
        for (dst, &m) in mask_p.iter_mut().zip(self.mask.iter()) {
            *dst = m as f32 * (1.0 / 255.0);
        }

        let mut tmp = vec![0.0f32; n];
        let mut mean_i = vec![0.0f32; n];
        let mut mean_p = vec![0.0f32; n];
        let mut corr_ii = vec![0.0f32; n];
        let mut corr_ip = vec![0.0f32; n];

        box_mean_f32(&guide_i, &mut mean_i, &mut tmp, w, h, r);
        box_mean_f32(&mask_p, &mut mean_p, &mut tmp, w, h, r);

        let mut prod = vec![0.0f32; n];
        for idx in 0..n {
            prod[idx] = guide_i[idx] * guide_i[idx];
        }
        box_mean_f32(&prod, &mut corr_ii, &mut tmp, w, h, r);

        for idx in 0..n {
            prod[idx] = guide_i[idx] * mask_p[idx];
        }
        box_mean_f32(&prod, &mut corr_ip, &mut tmp, w, h, r);

        // Reuse `prod` for `a` and `mask_p` for `b`.
        let mut coef_a = prod;
        let mut coef_b = mask_p;
        for idx in 0..n {
            let var_i = (corr_ii[idx] - mean_i[idx] * mean_i[idx]).max(0.0);
            let cov_ip = corr_ip[idx] - mean_i[idx] * mean_p[idx];
            let a = cov_ip / (var_i + eps);
            coef_a[idx] = a;
            coef_b[idx] = mean_p[idx] - a * mean_i[idx];
        }

        // Reuse `corr_ii` for `mean_a` and `corr_ip` for `mean_b`.
        let mut mean_a = corr_ii;
        let mut mean_b = corr_ip;
        box_mean_f32(&coef_a, &mut mean_a, &mut tmp, w, h, r);
        box_mean_f32(&coef_b, &mut mean_b, &mut tmp, w, h, r);

        let mut out = vec![0u8; n];
        for idx in 0..n {
            let q = (mean_a[idx] * guide_i[idx] + mean_b[idx]).clamp(0.0, 1.0);
            out[idx] = (q * 255.0).round() as u8;
        }
        Selection::from_mask(self.width, self.height, out).unwrap_or_else(|| self.clone())
    }
}

fn circular_kernel_offsets(r: i32) -> Vec<(i32, i32)> {
    let r2 = r * r;
    let mut offsets = Vec::with_capacity(((2 * r + 1) * (2 * r + 1)) as usize);
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r2 {
                offsets.push((dx, dy));
            }
        }
    }
    offsets
}

/// Chord-decomposed O(W·H·R) circular morphology for soft/feathered masks using a
/// per-row monotonic deque over each distinct chord half-width. Reuses a single
/// `W × H` scratch buffer (`2 * W * H` total memory including `out`).
/// For `dilate == true`, out-of-bounds pixels are ignored; for `dilate == false`,
/// out-of-bounds pixels are treated as `0`.
fn circular_morph_soft(src: &[u8], w: usize, h: usize, r: i32, dilate: bool) -> Vec<u8> {
    let r2 = r * r;
    // Group dy offsets (in -r..=r) by their chord half-width `hw` (at most 2 dys per hw: -dy, +dy).
    let mut groups: std::collections::BTreeMap<usize, Vec<i32>> = std::collections::BTreeMap::new();
    for dy in -r..=r {
        let hw = ((r2 - dy * dy) as f64).sqrt().floor() as usize;
        groups.entry(hw).or_default().push(dy);
    }

    let n = w * h;
    let init_val = if dilate { 0u8 } else { 255u8 };
    let mut out = vec![init_val; n];
    let mut horiz = vec![init_val; n];

    for (hw, dys) in groups {
        let plane: &[u8] = if hw == 0 {
            src
        } else {
            // Horizontal sliding max/min via monotonic deque into the single reused `horiz` buffer.
            crate::parallel::par_rows_mut(&mut horiz, w, h, |y, drow| {
                let srow = &src[y * w..(y + 1) * w];
                let mut dq: std::collections::VecDeque<(usize, u8)> =
                    std::collections::VecDeque::with_capacity((2 * hw + 1).min(w));
                let seed_end = hw.min(w.saturating_sub(1));
                for x in 0..=seed_end {
                    let v = srow[x];
                    if dilate {
                        while dq.back().is_some_and(|&(_, bv)| bv <= v) {
                            dq.pop_back();
                        }
                    } else {
                        while dq.back().is_some_and(|&(_, bv)| bv >= v) {
                            dq.pop_back();
                        }
                    }
                    dq.push_back((x, v));
                }
                for x in 0..w {
                    let right = x + hw;
                    if right > seed_end && right < w {
                        let v = srow[right];
                        if dilate {
                            while dq.back().is_some_and(|&(_, bv)| bv <= v) {
                                dq.pop_back();
                            }
                        } else {
                            while dq.back().is_some_and(|&(_, bv)| bv >= v) {
                                dq.pop_back();
                            }
                        }
                        dq.push_back((right, v));
                    }
                    let lo = x.saturating_sub(hw);
                    while dq.front().is_some_and(|&(fx, _)| fx < lo) {
                        dq.pop_front();
                    }
                    let mut val = dq.front().expect("non-empty window").1;
                    if !dilate && (x < hw || x + hw >= w) {
                        val = 0;
                    }
                    drow[x] = val;
                }
            });
            &horiz
        };

        // Fold all `dy` offsets sharing this chord half-width into `out` (row-major).
        crate::parallel::par_rows_mut(&mut out, w, h, |y, row_out| {
            for &dy in &dys {
                let ny = y as i32 + dy;
                if ny < 0 || ny >= h as i32 {
                    if !dilate {
                        row_out.fill(0);
                        break;
                    }
                    continue;
                }
                let hrow = &plane[ny as usize * w..][..w];
                if dilate {
                    for (d, &v) in row_out.iter_mut().zip(hrow) {
                        if v > *d {
                            *d = v;
                        }
                    }
                } else {
                    for (d, &v) in row_out.iter_mut().zip(hrow) {
                        if v < *d {
                            *d = v;
                        }
                    }
                }
            }
        });
    }
    out
}

/// Fast $O(N)$ parallel separable box mean over a `w × h` slice with radius `r`
/// (clamped window at image borders), using row-major sliding windows and `f64`
/// accumulators to avoid catastrophic cancellation on large images.
fn box_mean_f32(src: &[f32], dst: &mut [f32], tmp: &mut [f32], w: usize, h: usize, r: usize) {
    if w == 0 || h == 0 {
        return;
    }

    // Horizontal pass: parallel row-major sliding window (src -> tmp)
    crate::parallel::par_rows_mut(tmp, w, h, |y, trow| {
        let srow = &src[y * w..(y + 1) * w];
        let mut sum = 0.0f64;
        let init_end = (r + 1).min(w);
        for &v in &srow[..init_end] {
            sum += f64::from(v);
        }
        trow[0] = (sum / init_end as f64) as f32;
        for x in 1..w {
            let add_i = x + r;
            if add_i < w {
                sum += f64::from(srow[add_i]);
            }
            if x > r {
                sum -= f64::from(srow[x - r - 1]);
            }
            let x0 = x.saturating_sub(r);
            let x1 = (x + r + 1).min(w);
            trow[x] = (sum / (x1 - x0) as f64) as f32;
        }
    });

    // Vertical pass: parallel row-strip sliding column sum (tmp -> dst), row-major inside each strip!
    let tmp_ref = &*tmp;
    let workers = crate::parallel::worker_count(w * h, h);
    let band_count = (workers * 2).min(h).max(1);
    let rows_per_band = h.div_ceil(band_count);
    crate::parallel::par_chunks_mut(dst, rows_per_band * w, |band_idx, band_out| {
        let y_start = band_idx * rows_per_band;
        let band_h = band_out.len() / w;
        let mut col_sum = vec![0.0f64; w];
        let init_y0 = y_start.saturating_sub(r);
        let init_y1 = (y_start + r + 1).min(h);
        for yy in init_y0..init_y1 {
            let trow = &tmp_ref[yy * w..(yy + 1) * w];
            for (cs, &v) in col_sum.iter_mut().zip(trow) {
                *cs += f64::from(v);
            }
        }
        for ly in 0..band_h {
            let y = y_start + ly;
            if ly > 0 {
                let add_y = y + r;
                if add_y < h {
                    let trow = &tmp_ref[add_y * w..(add_y + 1) * w];
                    for (cs, &v) in col_sum.iter_mut().zip(trow) {
                        *cs += f64::from(v);
                    }
                }
                if y > r {
                    let sub_y = y - r - 1;
                    let trow = &tmp_ref[sub_y * w..(sub_y + 1) * w];
                    for (cs, &v) in col_sum.iter_mut().zip(trow) {
                        *cs -= f64::from(v);
                    }
                }
            }
            let y0 = y.saturating_sub(r);
            let y1 = (y + r + 1).min(h);
            let inv_count = 1.0 / (y1 - y0) as f64;
            let drow = &mut band_out[ly * w..(ly + 1) * w];
            for (d, &cs) in drow.iter_mut().zip(&col_sum) {
                *d = (cs * inv_count) as f32;
            }
        }
    });
}

/// Select all pixels across `surface` whose maximum per-channel distance
/// (including alpha) to `target` is `<= tolerance`.
pub fn select_by_color(surface: &Surface, target: Rgba8, tolerance: u8) -> Selection {
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    if w == 0 || h == 0 {
        return Selection::empty(surface.width(), surface.height());
    }
    let src = surface.pixels();
    let mut mask = vec![0u8; w * h];
    crate::parallel::par_rows_mut(&mut mask, w, h, |y, mrow| {
        let srow = &src[y * w..(y + 1) * w];
        for (dst, &c) in mrow.iter_mut().zip(srow) {
            if channel_distance(c, target) <= tolerance {
                *dst = 255;
            }
        }
    });
    Selection::from_mask(surface.width(), surface.height(), mask).expect("dimensions match")
}

/// Fast 8-byte chunk check whether any byte in `row` is `>= min_cov`.
#[inline]
fn row_any_selected(row: &[u8], min_cov: u8) -> bool {
    let (chunks, rem) = row.as_chunks::<8>();
    for chunk in chunks {
        if u64::from_ne_bytes(*chunk) != 0 && chunk.iter().any(|&v| v >= min_cov) {
            return true;
        }
    }
    rem.iter().any(|&v| v >= min_cov)
}

/// Clamp an out-of-range sample index to the border (edge-repeat).
#[inline]
fn edge_index(index: i64, len: usize) -> usize {
    index.clamp(0, len as i64 - 1) as usize
}

/// Maximum per-channel difference (including alpha) between two colors.
#[inline]
fn channel_distance(a: Rgba8, b: Rgba8) -> u8 {
    let d = |x: u8, y: u8| x.abs_diff(y);
    d(a.r, b.r)
        .max(d(a.g, b.g))
        .max(d(a.b, b.b))
        .max(d(a.a, b.a))
}

/// Build a selection from the color at `seed`.
///
/// A pixel is selected when the **maximum per-channel distance including
/// alpha** to the seed color is `<= tolerance` (0 = exact color match).
/// [`MagicWandOptions::Contiguous`] performs a 4-neighbour scanline flood fill from the
/// seed; [`MagicWandOptions::Global`] selects every matching pixel in parallel. An
/// out-of-bounds seed or an empty surface yields an empty selection.
pub fn magic_wand(
    surface: &Surface,
    seed: Point,
    tolerance: u8,
    options: MagicWandOptions,
) -> Selection {
    let width = surface.width() as usize;
    let height = surface.height() as usize;
    if width == 0 || height == 0 {
        return Selection::empty(surface.width(), surface.height());
    }
    let Some(reference) = surface.get(seed) else {
        return Selection::empty(surface.width(), surface.height());
    };
    let pixels = surface.pixels();
    let matches = |color: Rgba8| channel_distance(color, reference) <= tolerance;
    let mut mask = vec![0u8; width.saturating_mul(height)];

    match options {
        MagicWandOptions::Global => {
            crate::parallel::par_rows_mut(&mut mask, width, height, |y, mrow| {
                let srow = &pixels[y * width..(y + 1) * width];
                for (dst, &color) in mrow.iter_mut().zip(srow) {
                    if matches(color) {
                        *dst = 255;
                    }
                }
            });
        }
        MagicWandOptions::Contiguous => {
            // Scanline 4-neighbour flood fill: `mask[idx] == 255` doubles as visited flag.
            let mut stack: Vec<(usize, usize, usize)> = Vec::new();
            stack.push((seed.x as usize, seed.x as usize, seed.y as usize));
            while let Some((lx, rx, y)) = stack.pop() {
                let row = y * width;
                let srow = &pixels[row..row + width];
                let mut x = lx;
                while x <= rx {
                    if mask[row + x] != 0 || !matches(srow[x]) {
                        x += 1;
                        continue;
                    }
                    // Expand run left
                    let mut left = x;
                    while left > 0 && mask[row + left - 1] == 0 && matches(srow[left - 1]) {
                        left -= 1;
                    }
                    // Expand run right
                    let mut right = x;
                    while right + 1 < width
                        && mask[row + right + 1] == 0
                        && matches(srow[right + 1])
                    {
                        right += 1;
                    }
                    mask[row + left..=row + right].fill(255);
                    if y > 0 {
                        stack.push((left, right, y - 1));
                    }
                    if y + 1 < height {
                        stack.push((left, right, y + 1));
                    }
                    x = right + 1;
                }
            }
        }
    }
    Selection::from_mask(surface.width(), surface.height(), mask)
        .expect("mask length matches surface dimensions")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square_points(x: i32, y: i32, size: i32) -> Vec<Point> {
        vec![
            Point::new(x, y),
            Point::new(x + size, y),
            Point::new(x + size, y + size),
            Point::new(x, y + size),
        ]
    }

    #[test]
    fn rectangle_and_ellipse_masks() {
        let s = Selection::rectangle(10, 10, Rect::new(2, 2, 4, 3));
        assert_eq!(s.coverage(Point::new(2, 2)), 255);
        assert_eq!(s.coverage(Point::new(6, 2)), 0);
        assert_eq!(s.bounds(), Some(Rect::new(2, 2, 4, 3)));
        let e = Selection::ellipse(10, 10, Rect::new(0, 0, 10, 10));
        assert!(e.coverage(Point::new(5, 5)) > 200);
        assert_eq!(e.coverage(Point::new(0, 0)), 0);
        assert_eq!(e.coverage(Point::new(-1, 0)), 0);
        assert_eq!(e.coverage(Point::new(10, 10)), 0);
    }

    #[test]
    fn polygon_square_matches_rectangle_mask() {
        let poly = Selection::from_polygon(8, 8, &square_points(2, 2, 4));
        let rect = Selection::rectangle(8, 8, Rect::new(2, 2, 4, 4));
        assert_eq!(poly, rect);
        assert_eq!(poly.bounds(), Some(Rect::new(2, 2, 4, 4)));
        assert_eq!(poly.coverage(Point::new(1, 1)), 0);
    }

    #[test]
    fn polygon_triangle_covers_interior_only() {
        let tri = Selection::from_polygon(
            10,
            10,
            &[Point::new(0, 0), Point::new(10, 0), Point::new(0, 10)],
        );
        assert_eq!(tri.coverage(Point::new(0, 0)), 255);
        assert_eq!(tri.coverage(Point::new(1, 1)), 255);
        // Hypotenuse: (8, 8) is outside the triangle.
        assert_eq!(tri.coverage(Point::new(8, 8)), 0);
        assert_eq!(tri.bounds(), Some(Rect::new(0, 0, 9, 9)));
        assert!(tri.pixel_count() > 0 && tri.pixel_count() < 100);
    }

    #[test]
    fn polygon_is_clipped_to_selection_bounds() {
        let sel = Selection::from_polygon(
            6,
            6,
            &[
                Point::new(-20, -20),
                Point::new(40, -20),
                Point::new(40, 40),
                Point::new(-20, 40),
            ],
        );
        assert_eq!(sel.coverage(Point::new(0, 0)), 255);
        assert_eq!(sel.coverage(Point::new(5, 5)), 255);
        // No out-of-bounds writes: mask keeps its length.
        assert_eq!(sel.mask().len(), 36);
        assert_eq!(sel.bounds(), Some(Rect::new(0, 0, 6, 6)));
    }

    #[test]
    fn degenerate_polygons_are_empty() {
        for points in [
            vec![],
            vec![Point::new(1, 1)],
            vec![Point::new(1, 1), Point::new(5, 5)],
            // Collinear: zero area.
            vec![Point::new(0, 0), Point::new(4, 4), Point::new(8, 8)],
        ] {
            let sel = Selection::from_polygon(8, 8, &points);
            assert!(sel.is_empty(), "points {points:?} must not select pixels");
            assert_eq!(sel.bounds(), None);
        }
    }

    #[test]
    fn add_polygon_unions_with_rectangle() {
        let mut sel = Selection::rectangle(8, 8, Rect::new(0, 0, 2, 2));
        sel.add_polygon(&square_points(4, 4, 2));
        assert_eq!(sel.coverage(Point::new(0, 0)), 255);
        assert_eq!(sel.coverage(Point::new(5, 5)), 255);
        assert_eq!(sel.bounds(), Some(Rect::new(0, 0, 6, 6)));
    }

    #[test]
    fn subtract_and_invert() {
        let mut sel = Selection::rectangle(6, 6, Rect::new(0, 0, 6, 6));
        sel.subtract_rect(Rect::new(2, 2, 2, 2));
        assert_eq!(sel.coverage(Point::new(2, 2)), 0);
        assert_eq!(sel.coverage(Point::new(0, 0)), 255);
        sel.invert();
        assert_eq!(sel.coverage(Point::new(2, 2)), 255);
        assert_eq!(sel.coverage(Point::new(0, 0)), 0);
    }

    #[test]
    fn inverted_complements_coverage_without_mutating_the_receiver() {
        let soft = mask(&[0, 1, 128, 254, 255]);
        let inverted = soft.inverted();
        assert_eq!(inverted.mask(), &[255, 254, 127, 1, 0]);
        assert_eq!(soft.mask(), &[0, 1, 128, 254, 255], "receiver unchanged");
        assert_eq!(
            (inverted.width(), inverted.height()),
            (soft.width(), soft.height())
        );
        // Empty <-> full.
        assert_eq!(Selection::empty(3, 2).inverted(), Selection::full(3, 2));
        assert_eq!(Selection::full(3, 2).inverted(), Selection::empty(3, 2));
        // Involution.
        assert_eq!(soft.inverted().inverted(), soft);
        // Soft rectangle edges stay soft after inversion.
        let ellipse = Selection::ellipse(12, 12, Rect::new(0, 0, 12, 12));
        let complement = ellipse.inverted();
        for index in 0..ellipse.mask().len() {
            assert_eq!(complement.mask()[index], 255 - ellipse.mask()[index]);
        }
    }

    #[test]
    fn zero_sized_and_out_of_bounds_operations_do_not_panic() {
        let mut sel = Selection::empty(0, 0);
        assert!(sel.is_empty());
        assert_eq!(sel.bounds(), None);
        assert_eq!(sel.pixel_count(), 0);
        assert!(!sel.set_coverage(Point::new(0, 0), 255));
        sel.add_rect(Rect::new(0, 0, 4, 4));
        sel.add_ellipse(Rect::new(0, 0, 4, 4));
        sel.add_polygon(&square_points(0, 0, 2));
        sel.subtract_rect(Rect::new(0, 0, 4, 4));
        sel.invert();
        sel.clear();

        let mut wide = Selection::empty(4, 4);
        assert!(wide.set_coverage(Point::new(1, 1), 42));
        assert_eq!(wide.coverage(Point::new(1, 1)), 42);
        assert!(!wide.set_coverage(Point::new(4, 1), 42));
        assert_eq!(wide.pixel_count(), 1);
        assert_eq!(wide.bounds(), Some(Rect::new(1, 1, 1, 1)));
        assert!(Selection::from_mask(2, 2, vec![0; 3]).is_none());
    }
    // -----------------------------------------------------------------------
    // Coverage combination modes
    // -----------------------------------------------------------------------

    fn mask(values: &[u8]) -> Selection {
        Selection::from_mask(values.len() as u32, 1, values.to_vec()).expect("valid mask")
    }

    #[test]
    fn combine_mode_enum_metadata_and_serde() {
        assert_eq!(SelectionCombineMode::COUNT, SelectionCombineMode::ALL.len());
        assert_eq!(SelectionCombineMode::COUNT, 5);
        assert_eq!(
            SelectionCombineMode::default(),
            SelectionCombineMode::Replace
        );
        let mut labels: Vec<&str> = SelectionCombineMode::ALL
            .iter()
            .map(|m| m.label())
            .collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), SelectionCombineMode::COUNT);
        assert_eq!(format!("{}", SelectionCombineMode::Intersect), "Intersect");
        for mode in SelectionCombineMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(
                serde_json::from_str::<SelectionCombineMode>(&json).unwrap(),
                mode
            );
        }
        assert_eq!(
            serde_json::to_string(&SelectionCombineMode::Xor).unwrap(),
            "\"xor\""
        );
    }

    #[test]
    fn combine_replace_copies_the_other_mask() {
        let mut sel = Selection::rectangle(4, 1, Rect::new(0, 0, 4, 1));
        let other = mask(&[0, 42, 128, 255]);
        assert!(sel.try_combine(&other, SelectionCombineMode::Replace));
        assert_eq!(sel, other);
    }

    #[test]
    fn combine_add_takes_the_maximum() {
        let mut sel = mask(&[0, 100, 200, 255, 50]);
        let other = mask(&[255, 50, 0, 64, 100]);
        assert!(sel.try_combine(&other, SelectionCombineMode::Add));
        assert_eq!(sel.mask(), &[255, 100, 200, 255, 100]);
    }

    #[test]
    fn combine_subtract_scales_by_inverse_coverage() {
        let mut sel = mask(&[255, 128, 128, 0, 64]);
        let other = mask(&[128, 0, 255, 255, 128]);
        assert!(sel.try_combine(&other, SelectionCombineMode::Subtract));
        // 255*(1-128/255)=127; 128*(1-0)=128; 128*0=0; 0; 64*(1-128/255)=32
        assert_eq!(sel.mask(), &[127, 128, 0, 0, 32]);
        // Subtracting a full mask clears the selection.
        let mut full = Selection::full(3, 3);
        assert!(full.try_combine(&Selection::full(3, 3), SelectionCombineMode::Subtract));
        assert!(full.is_empty());
    }

    #[test]
    fn combine_intersect_multiplies_coverage() {
        let mut sel = mask(&[255, 255, 128, 0, 200]);
        let other = mask(&[128, 0, 128, 255, 64]);
        assert!(sel.try_combine(&other, SelectionCombineMode::Intersect));
        // round(255*128/255)=128; 0; round(128*128/255)=64; 0; round(200*64/255)=50
        assert_eq!(sel.mask(), &[128, 0, 64, 0, 50]);
        // Intersecting with a full mask is the identity.
        let mut sel = mask(&[10, 200, 255]);
        assert!(sel.try_combine(&Selection::full(3, 1), SelectionCombineMode::Intersect));
        assert_eq!(sel.mask(), &[10, 200, 255]);
    }

    #[test]
    fn combine_xor_is_a_plus_b_minus_2ab() {
        let mut sel = mask(&[255, 255, 128, 128, 0, 200]);
        let other = mask(&[255, 0, 128, 64, 255, 100]);
        assert!(sel.try_combine(&other, SelectionCombineMode::Xor));
        // 255+255-2*255=0; 255+0-0=255; 128+128-2*64=128;
        // 128+64-2*32=128; 0+255-0=255; 200+100-2*78=144
        assert_eq!(sel.mask(), &[0, 255, 128, 128, 255, 144]);
        // On soft coverage Xor follows the formula (not a binary truth table):
        // it is the complement where the other mask is fully selected.
        let mut sel = mask(&[1, 77, 128, 255]);
        assert!(sel.try_combine(&Selection::full(4, 1), SelectionCombineMode::Xor));
        assert_eq!(sel.mask(), &[254, 178, 127, 0]);
    }

    #[test]
    fn combine_aa_edges_matches_the_formulas() {
        // Ellipse has partial coverage on its rim; combine with a rectangle and
        // verify every pixel equals the documented formula, not a binarisation.
        let ellipse = Selection::ellipse(16, 16, Rect::new(0, 0, 16, 16));
        let rect = Selection::rectangle(16, 16, Rect::new(8, 0, 8, 16));
        assert!(
            ellipse.mask().iter().any(|&v| v > 0 && v < 255),
            "test needs anti-aliased coverage"
        );
        for mode in [
            SelectionCombineMode::Add,
            SelectionCombineMode::Subtract,
            SelectionCombineMode::Intersect,
            SelectionCombineMode::Xor,
        ] {
            let out = ellipse.combined(&rect, mode).expect("same dimensions");
            for index in 0..ellipse.mask().len() {
                let a = ellipse.mask()[index];
                let b = rect.mask()[index];
                let expected = match mode {
                    SelectionCombineMode::Add => a.max(b),
                    SelectionCombineMode::Subtract => {
                        (((u32::from(a) * u32::from(255 - b)) + 127) / 255) as u8
                    }
                    SelectionCombineMode::Intersect => {
                        (((u32::from(a) * u32::from(b)) + 127) / 255) as u8
                    }
                    SelectionCombineMode::Xor => {
                        let ab = (((u32::from(a) * u32::from(b)) + 127) / 255) as u16;
                        (u16::from(a) + u16::from(b))
                            .saturating_sub(2 * ab)
                            .min(255) as u8
                    }
                    SelectionCombineMode::Replace => b,
                };
                assert_eq!(out.mask()[index], expected, "mode {mode:?} index {index}");
            }
        }
    }

    #[test]
    fn combine_dimension_mismatch_is_rejected_without_changes() {
        let mut sel = Selection::rectangle(4, 4, Rect::new(1, 1, 2, 2));
        let before = sel.clone();
        let other = Selection::full(3, 4);
        // Contract `combine` is infallible: it silently ignores the mismatch.
        sel.combine(&other, SelectionCombineMode::Add);
        assert_eq!(sel, before);
        assert!(!sel.try_combine(&other, SelectionCombineMode::Add));
        assert_eq!(sel, before);
        assert!(sel.combined(&other, SelectionCombineMode::Add).is_none());
    }

    #[test]
    fn combine_zero_sized_masks() {
        let mut sel = Selection::empty(0, 0);
        assert!(sel.try_combine(&Selection::empty(0, 0), SelectionCombineMode::Xor));
        assert!(sel.is_empty());
        assert!(
            sel.combined(&Selection::empty(0, 0), SelectionCombineMode::Replace)
                .is_some()
        );
        // Different zero-sized dimensions still mismatch.
        assert!(!sel.try_combine(&Selection::empty(0, 1), SelectionCombineMode::Replace));
    }
    // -----------------------------------------------------------------------
    // Feather
    // -----------------------------------------------------------------------

    #[test]
    fn feather_zero_radius_and_nan_are_byte_exact_identity() {
        let sel = Selection::ellipse(12, 9, Rect::new(1, 1, 9, 6));
        assert_eq!(sel.feather(0.0), sel);
        assert_eq!(sel.feather(f32::NAN), sel);
        assert_eq!(sel.feather(-3.0), sel);
        // Radius below 0.5 rounds to an integer kernel of 0.
        assert_eq!(sel.feather(0.4), sel);
    }

    #[test]
    fn feather_impulse_matches_the_gaussian_kernel() {
        let mut sel = Selection::empty(7, 7);
        assert!(sel.set_coverage(Point::new(3, 3), 255));
        let original = sel.clone();
        let out = sel.feather(1.0);
        let kernel = crate::effects::gaussian_kernel(1.0);
        let expected = |dx: i32, dy: i32| {
            (255.0 * kernel[dx.unsigned_abs() as usize] * kernel[dy.unsigned_abs() as usize])
                .round() as u8
        };
        assert_eq!(out.coverage(Point::new(3, 3)), expected(0, 0));
        assert_eq!(out.coverage(Point::new(4, 3)), expected(1, 0));
        assert_eq!(out.coverage(Point::new(2, 3)), expected(1, 0));
        assert_eq!(out.coverage(Point::new(3, 4)), expected(0, 1));
        assert_eq!(out.coverage(Point::new(4, 4)), expected(1, 1));
        assert_eq!(out.coverage(Point::new(5, 3)), 0);
        assert_eq!(out.coverage(Point::new(0, 0)), 0);
        // Symmetry around the impulse.
        assert_eq!(
            out.coverage(Point::new(2, 3)),
            out.coverage(Point::new(4, 3))
        );
        assert_eq!(
            out.coverage(Point::new(3, 2)),
            out.coverage(Point::new(3, 4))
        );
        // The receiver is unchanged and the impulse keeps its mass.
        assert_eq!(sel, original);
        let total: u32 = (0..7)
            .flat_map(|y| (0..7).map(move |x| (x, y)))
            .map(|(x, y)| u32::from(out.coverage(Point::new(x, y))))
            .sum();
        assert!((250..=260).contains(&total), "impulse mass {total}");
    }

    #[test]
    fn feather_softens_a_hard_edge_and_keeps_the_interior() {
        let sel = Selection::rectangle(21, 21, Rect::new(3, 3, 15, 15));
        let out = sel.feather(2.0);
        // Far inside: still fully selected.
        assert_eq!(out.coverage(Point::new(10, 10)), 255);
        // Just inside the edge: softened below 255 and above 0.
        let edge = out.coverage(Point::new(3, 10));
        assert!(edge > 100 && edge < 255, "edge coverage {edge}");
        // Just outside: partial coverage (feather bleeds outward).
        let outside = out.coverage(Point::new(2, 10));
        assert!(outside > 0 && outside < 255, "outside coverage {outside}");
        // Far outside stays empty.
        assert_eq!(out.coverage(Point::new(0, 0)), 0);
        // Feathering creates genuinely soft values (not just 0/255).
        assert!(
            out.mask().iter().any(|&v| v > 0 && v < 255),
            "feather must produce intermediate coverage"
        );
        // Pixels at least the kernel radius away from the edge stay binary.
        for (x, y) in [(5, 5), (15, 15), (5, 15), (15, 5), (10, 10)] {
            assert_eq!(out.coverage(Point::new(x, y)), 255, "interior ({x},{y})");
        }
    }

    #[test]
    fn feather_radius_is_clamped_and_empty_masks_are_safe() {
        let sel = Selection::rectangle(9, 9, Rect::new(2, 2, 5, 5));
        assert_eq!(sel.feather(100.0), sel.feather(64.0));
        let empty = Selection::empty(0, 0);
        assert_eq!(empty.feather(5.0), empty);
        let mut empty_mask = Selection::empty(6, 6);
        assert!(empty_mask.feather(3.0).is_empty());
        empty_mask.set_coverage(Point::new(1, 1), 10);
        // Tiny sparse masks stay bounded (dimensions preserved, no panic).
        let sparse = empty_mask.feather(64.0);
        assert_eq!((sparse.width(), sparse.height()), (6, 6));
    }

    // -----------------------------------------------------------------------
    // Magic wand
    // -----------------------------------------------------------------------

    fn wand_surface(width: u32, height: u32, colors: &[Rgba8]) -> Surface {
        Surface::from_pixels(width, height, colors.to_vec()).expect("valid surface")
    }

    const WAND_RED: Rgba8 = Rgba8::new(255, 0, 0, 255);
    const WAND_BLUE: Rgba8 = Rgba8::new(0, 0, 255, 255);

    #[test]
    fn magic_wand_contiguous_selects_only_the_connected_region() {
        // 4x2: left half red, right half blue.
        let surface = wand_surface(
            4,
            2,
            &[
                WAND_RED, WAND_RED, WAND_BLUE, WAND_BLUE, WAND_RED, WAND_RED, WAND_BLUE, WAND_BLUE,
            ],
        );
        let sel = magic_wand(&surface, Point::new(0, 0), 0, MagicWandOptions::Contiguous);
        assert_eq!(sel.pixel_count(), 4);
        assert_eq!(sel.bounds(), Some(Rect::new(0, 0, 2, 2)));
        assert_eq!(sel.coverage(Point::new(1, 1)), 255);
        assert_eq!(sel.coverage(Point::new(2, 0)), 0);

        // Global finds every red pixel even if it were disconnected.
        let global = magic_wand(&surface, Point::new(0, 0), 0, MagicWandOptions::Global);
        assert_eq!(global.pixel_count(), 4);
    }

    #[test]
    fn magic_wand_global_selects_scattered_matches() {
        // Checkerboard: red cells are only diagonally adjacent.
        let colors: Vec<Rgba8> = (0..16)
            .map(|i| {
                if (i % 2 + i / 4) % 2 == 0 {
                    WAND_RED
                } else {
                    WAND_BLUE
                }
            })
            .collect();
        let surface = wand_surface(4, 4, &colors);
        let global = magic_wand(&surface, Point::new(0, 0), 0, MagicWandOptions::Global);
        assert_eq!(global.pixel_count(), 8);
        let contiguous = magic_wand(&surface, Point::new(0, 0), 0, MagicWandOptions::Contiguous);
        assert_eq!(
            contiguous.pixel_count(),
            1,
            "4-neighbour fill cannot cross diagonals"
        );
        assert_eq!(contiguous.coverage(Point::new(0, 0)), 255);
    }

    #[test]
    fn magic_wand_contiguous_uses_4_neighbours() {
        // Centre red, orthogonal neighbours blue, diagonal neighbours red.
        let mut colors = vec![WAND_BLUE; 9];
        colors[4] = WAND_RED;
        for corner in [0usize, 2, 6, 8] {
            colors[corner] = WAND_RED;
        }
        let surface = wand_surface(3, 3, &colors);
        let contiguous = magic_wand(&surface, Point::new(1, 1), 0, MagicWandOptions::Contiguous);
        assert_eq!(contiguous.pixel_count(), 1);
        let global = magic_wand(&surface, Point::new(1, 1), 0, MagicWandOptions::Global);
        assert_eq!(global.pixel_count(), 5);
    }

    #[test]
    fn magic_wand_tolerance_is_max_per_channel_distance() {
        let surface = wand_surface(
            1,
            4,
            &[
                Rgba8::opaque(100, 100, 100),
                Rgba8::opaque(105, 100, 100),
                Rgba8::opaque(110, 100, 100),
                Rgba8::opaque(120, 100, 100),
            ],
        );
        let tol9 = magic_wand(&surface, Point::new(0, 0), 9, MagicWandOptions::Global);
        assert_eq!(
            tol9.pixel_count(),
            2,
            "diff 10 must be rejected at tolerance 9"
        );
        let tol10 = magic_wand(&surface, Point::new(0, 0), 10, MagicWandOptions::Global);
        assert_eq!(tol10.pixel_count(), 3);
        let tol255 = magic_wand(&surface, Point::new(0, 0), 255, MagicWandOptions::Global);
        assert_eq!(tol255.pixel_count(), 4);

        // Alpha counts as a channel.
        let alpha_surface = wand_surface(
            1,
            2,
            &[Rgba8::new(10, 20, 30, 200), Rgba8::new(10, 20, 30, 205)],
        );
        let tol4 = magic_wand(
            &alpha_surface,
            Point::new(0, 0),
            4,
            MagicWandOptions::Global,
        );
        assert_eq!(tol4.pixel_count(), 1);
        let tol5 = magic_wand(
            &alpha_surface,
            Point::new(0, 0),
            5,
            MagicWandOptions::Global,
        );
        assert_eq!(tol5.pixel_count(), 2);
    }

    #[test]
    fn magic_wand_handles_edges_and_degenerate_inputs() {
        let surface = wand_surface(3, 3, &[WAND_RED; 9]);
        // Seed at the corner still fills the whole uniform surface.
        let sel = magic_wand(&surface, Point::new(0, 0), 0, MagicWandOptions::Contiguous);
        assert_eq!(sel.pixel_count(), 9);
        assert_eq!(sel.bounds(), Some(Rect::new(0, 0, 3, 3)));

        // Out-of-range seeds and empty surfaces give empty selections.
        for seed in [
            Point::new(-1, 0),
            Point::new(0, -1),
            Point::new(3, 0),
            Point::new(0, 3),
        ] {
            assert!(
                magic_wand(&surface, seed, 0, MagicWandOptions::Contiguous).is_empty(),
                "seed {seed:?} must be rejected"
            );
        }
        let empty = Surface::transparent(0, 0);
        assert!(magic_wand(&empty, Point::ZERO, 0, MagicWandOptions::Global).is_empty());
        let empty_row = Surface::transparent(0, 5);
        assert!(magic_wand(&empty_row, Point::ZERO, 0, MagicWandOptions::Contiguous).is_empty());
    }

    #[test]
    fn magic_wand_options_metadata_and_serde() {
        assert_eq!(MagicWandOptions::default(), MagicWandOptions::Contiguous);
        assert_eq!(MagicWandOptions::COUNT, MagicWandOptions::ALL.len());
        assert_eq!(MagicWandOptions::COUNT, 2);
        assert_eq!(MagicWandOptions::Contiguous.label(), "Contiguous");
        assert_eq!(MagicWandOptions::Global.label(), "Global");
        assert_eq!(format!("{}", MagicWandOptions::Global), "Global");
        for options in MagicWandOptions::ALL {
            let json = serde_json::to_string(&options).unwrap();
            assert_eq!(
                serde_json::from_str::<MagicWandOptions>(&json).unwrap(),
                options
            );
        }
        assert_eq!(
            serde_json::to_string(&MagicWandOptions::Contiguous).unwrap(),
            "\"contiguous\""
        );
    }
    // -----------------------------------------------------------------------
    // Boundary segments
    // -----------------------------------------------------------------------

    fn edge_key([a, b]: [Point; 2]) -> ((i32, i32), (i32, i32)) {
        let (a, b) = ((a.x, a.y), (b.x, b.y));
        if a <= b { (a, b) } else { (b, a) }
    }

    fn edge_set(segments: &[[Point; 2]]) -> std::collections::HashSet<((i32, i32), (i32, i32))> {
        segments.iter().map(|segment| edge_key(*segment)).collect()
    }

    fn mask_of(width: u32, height: u32, values: &[u8]) -> Selection {
        Selection::from_mask(width, height, values.to_vec()).expect("valid mask")
    }

    #[test]
    fn boundary_segments_single_pixel() {
        let mut sel = Selection::empty(5, 4);
        assert!(sel.set_coverage(Point::new(2, 2), 255));
        let segments = sel.boundary_segments(128);
        assert_eq!(segments.len(), 4);
        let expected: std::collections::HashSet<_> = [
            ((2, 2), (3, 2)),
            ((2, 3), (3, 3)),
            ((2, 2), (2, 3)),
            ((3, 2), (3, 3)),
        ]
        .into_iter()
        .collect();
        assert_eq!(edge_set(&segments), expected);
        // Every edge is a unit axis-aligned segment.
        for [a, b] in &segments {
            assert_eq!((a.x - b.x).abs() + (a.y - b.y).abs(), 1);
        }
    }

    #[test]
    fn boundary_segments_rectangle_is_its_perimeter() {
        let sel = Selection::rectangle(6, 5, Rect::new(1, 1, 3, 2));
        let segments = sel.boundary_segments(128);
        // 3x2 rectangle -> 2*(3+2) = 10 unit edges.
        assert_eq!(segments.len(), 10);
        let set = edge_set(&segments);
        assert_eq!(set.len(), segments.len(), "no duplicate edges");
        // Top and bottom rows.
        for x in 1..4 {
            assert!(set.contains(&((x, 1), (x + 1, 1))), "top edge at x={x}");
            assert!(set.contains(&((x, 3), (x + 1, 3))), "bottom edge at x={x}");
        }
        // Left and right columns.
        for y in 1..3 {
            assert!(set.contains(&((1, y), (1, y + 1))), "left edge at y={y}");
            assert!(set.contains(&((4, y), (4, y + 1))), "right edge at y={y}");
        }
        // Interior edges are not emitted.
        assert!(!set.contains(&((2, 1), (2, 2))));
        assert!(!set.contains(&((3, 3), (3, 4))));
        // Coordinates stay in 0..=width / 0..=height.
        for [a, b] in &segments {
            for point in [a, b] {
                assert!((0..=6).contains(&point.x) && (0..=5).contains(&point.y));
            }
        }
    }

    #[test]
    fn boundary_segments_merge_adjacent_pixels() {
        // Two horizontally adjacent selected pixels share their inner edge.
        let domino = mask_of(4, 1, &[0, 255, 255, 0]);
        let segments = domino.boundary_segments(128);
        assert_eq!(segments.len(), 6, "perimeter of a 2x1 block");
        let set = edge_set(&segments);
        assert!(!set.contains(&((2, 0), (2, 1))), "inner edge omitted");
        // Full 2x2 block: perimeter 8, no interior edges.
        let block = mask_of(2, 2, &[255, 255, 255, 255]);
        let segments = block.boundary_segments(1);
        assert_eq!(segments.len(), 8);
        assert!(!edge_set(&segments).contains(&((1, 0), (1, 1))));
        // Diagonal neighbours only touch at a corner: 8 separate edges.
        let diagonal = mask_of(2, 2, &[255, 0, 0, 255]);
        assert_eq!(diagonal.boundary_segments(1).len(), 8);
    }

    #[test]
    fn boundary_segments_threshold_and_empty_selection() {
        // One row: coverage 255, 128, 64, 0.
        let sel = mask_of(4, 1, &[255, 128, 64, 0]);
        // threshold 0 -> pixels 0..2 selected (coverage > 0) -> 3x1 block: 8 edges.
        assert_eq!(sel.boundary_segments(0).len(), 8);
        // threshold 128 -> 2x1 block: 6 edges.
        assert_eq!(sel.boundary_segments(128).len(), 6);
        // threshold 129 -> only the 255 pixel: 4 edges.
        assert_eq!(sel.boundary_segments(129).len(), 4);
        // threshold 255 -> only the 255 pixel: 4 edges.
        assert_eq!(sel.boundary_segments(255).len(), 4);
        // Completely empty selections are empty for every threshold.
        let empty = Selection::empty(5, 4);
        for threshold in [0u8, 1, 64, 128, 254, 255] {
            assert!(
                empty.boundary_segments(threshold).is_empty(),
                "threshold {threshold}"
            );
        }
        // A coverage of 1 is selected at threshold 0 and 1, but not at 2.
        let faint = mask_of(3, 1, &[0, 1, 0]);
        assert_eq!(faint.boundary_segments(0).len(), 4);
        assert_eq!(faint.boundary_segments(1).len(), 4);
        assert!(faint.boundary_segments(2).is_empty());
    }

    #[test]
    fn boundary_segments_ellipse_forms_closed_loops() {
        let sel = Selection::ellipse(20, 14, Rect::new(2, 1, 16, 12));
        let segments = sel.boundary_segments(128);
        assert!(!segments.is_empty());
        for [a, b] in &segments {
            assert_eq!((a.x - b.x).abs() + (a.y - b.y).abs(), 1, "unit edge");
            for point in [a, b] {
                assert!((0..=20).contains(&point.x), "x bound {point:?}");
                assert!((0..=14).contains(&point.y), "y bound {point:?}");
            }
        }
        // The boundary of a pixel region is a union of closed loops: every
        // vertex is used an even number of times.
        let mut degrees = std::collections::HashMap::new();
        for [a, b] in &segments {
            *degrees.entry((a.x, a.y)).or_insert(0u32) += 1;
            *degrees.entry((b.x, b.y)).or_insert(0u32) += 1;
        }
        for (vertex, degree) in degrees {
            assert_eq!(degree % 2, 0, "odd degree at {vertex:?}");
        }
        // No edge appears twice.
        assert_eq!(edge_set(&segments).len(), segments.len());
        // Thresholds across the whole range never panic.
        for threshold in 0..=255u8 {
            let _ = sel.boundary_segments(threshold);
        }
    }

    #[test]
    fn boundary_segments_lasso_triangle_and_magic_wand() {
        // Lasso triangle.
        let triangle = Selection::from_polygon(
            12,
            10,
            &[Point::new(1, 1), Point::new(10, 1), Point::new(1, 8)],
        );
        let segments = triangle.boundary_segments(128);
        assert!(!segments.is_empty());
        for [a, b] in &segments {
            assert_eq!((a.x - b.x).abs() + (a.y - b.y).abs(), 1);
            for point in [a, b] {
                assert!((0..=12).contains(&point.x) && (0..=10).contains(&point.y));
            }
        }
        // Magic wand on a white rectangle over black.
        let mut surface = Surface::new(10, 10, Rgba8::BLACK);
        for y in 2..6 {
            for x in 2..6 {
                surface.set(Point::new(x, y), Rgba8::WHITE);
            }
        }
        let selection = crate::magic_wand(&surface, Point::new(3, 3), 0, MagicWandOptions::Global);
        let segments = selection.boundary_segments(128);
        // 4x4 white rectangle -> perimeter 16.
        assert_eq!(segments.len(), 16);
        let set = edge_set(&segments);
        assert!(set.contains(&((2, 2), (3, 2))));
        assert!(set.contains(&((5, 6), (6, 6))), "bottom-right edge");
        assert!(!set.contains(&((3, 2), (3, 3))), "inner edges omitted");
    }

    #[test]
    fn boundary_segments_zero_sizes_and_degenerate_masks() {
        for (width, height) in [(0u32, 0u32), (0, 3), (3, 0)] {
            let sel = Selection::empty(width, height);
            for threshold in [0u8, 128, 255] {
                assert!(
                    sel.boundary_segments(threshold).is_empty(),
                    "{width}x{height} threshold {threshold}"
                );
            }
        }
        // Full-surface selection: only the outer border remains.
        let full = Selection::full(4, 3);
        let segments = full.boundary_segments(255);
        // Perimeter 2*(4+3) = 14 edges.
        assert_eq!(segments.len(), 14);
        // The row-major order is deterministic.
        assert_eq!(full.boundary_segments(128), segments);
    }

    // -----------------------------------------------------------------------
    // Translation
    // -----------------------------------------------------------------------

    #[test]
    fn translate_moves_the_mask_in_every_direction() {
        let sel = Selection::rectangle(6, 5, Rect::new(1, 1, 2, 2));
        let right = sel.translate(2, 0);
        assert_eq!(right.bounds(), Some(Rect::new(3, 1, 2, 2)));
        let left = sel.translate(-1, 0);
        assert_eq!(left.bounds(), Some(Rect::new(0, 1, 2, 2)));
        let down = sel.translate(0, 2);
        assert_eq!(down.bounds(), Some(Rect::new(1, 3, 2, 2)));
        let up = sel.translate(0, -1);
        assert_eq!(up.bounds(), Some(Rect::new(1, 0, 2, 2)));
        let diagonal = sel.translate(3, -2);
        // Vertically clipped: only the row that stays on the mask survives.
        assert_eq!(diagonal.bounds(), Some(Rect::new(4, 0, 2, 1)));
        assert_eq!((diagonal.width(), diagonal.height()), (6, 5));
        // Exact per-pixel copy semantics (including soft coverage).
        let source = Selection::from_mask(5, 2, vec![0, 1, 128, 255, 200, 10, 20, 30, 40, 50])
            .expect("valid 5x2 mask");
        let moved = source.translate(0, 1);
        for y in 0..2 {
            for x in 0..5 {
                let expected = if y == 1 {
                    source.coverage(Point::new(x, 0))
                } else {
                    0
                };
                assert_eq!(moved.coverage(Point::new(x, y)), expected, "({x},{y})");
            }
        }
        // Receiver unchanged.
        assert_eq!(sel.bounds(), Some(Rect::new(1, 1, 2, 2)));
    }

    #[test]
    fn translate_zero_is_identity_and_clips_outside() {
        let sel = Selection::ellipse(9, 7, Rect::new(1, 1, 7, 5));
        assert_eq!(sel.translate(0, 0), sel, "zero offset is the identity");
        // Moving completely out of the mask yields an empty selection of the
        // same dimensions.
        for (dx, dy) in [(100, 0), (-100, 0), (0, 100), (0, -100)] {
            let moved = sel.translate(dx, dy);
            assert_eq!(moved.bounds(), None, "offset ({dx},{dy})");
            assert_eq!((moved.width(), moved.height()), (9, 7));
        }
        // Partial clipping: a full mask shifted right loses the last column.
        let full = Selection::full(5, 3);
        let shifted = full.translate(1, 0);
        assert_eq!(shifted.coverage(Point::new(0, 0)), 0);
        for x in 1..5 {
            assert_eq!(shifted.coverage(Point::new(x, 0)), 255, "x={x}");
        }
        assert_eq!(shifted.bounds(), Some(Rect::new(1, 0, 4, 3)));
        // Empty masks stay empty.
        let empty = Selection::empty(4, 4);
        assert_eq!(empty.translate(2, 2), empty);
        // Extreme offsets never panic/overflow.
        for (dx, dy) in [
            (i32::MIN, i32::MIN),
            (i32::MAX, i32::MAX),
            (i32::MIN, i32::MAX),
        ] {
            let moved = sel.translate(dx, dy);
            assert_eq!((moved.width(), moved.height()), (9, 7));
            assert_eq!(moved.bounds(), None);
        }
        // Zero-sized selections translate without panicking.
        for (width, height) in [(0u32, 0u32), (0, 3), (3, 0)] {
            let empty = Selection::empty(width, height);
            assert_eq!(empty.translate(5, -5), empty);
        }
    }

    // -----------------------------------------------------------------------
    // Scale/rotate transform
    // -----------------------------------------------------------------------

    fn single_pixel_selection(width: u32, height: u32, x: i32, y: i32, value: u8) -> Selection {
        let mut selection = Selection::empty(width, height);
        assert!(selection.set_coverage(Point::new(x, y), value));
        selection
    }

    fn coverage_pixels(selection: &Selection) -> Vec<(Point, u8)> {
        let mut pixels = Vec::new();
        for y in 0..selection.height() as i32 {
            for x in 0..selection.width() as i32 {
                let point = Point::new(x, y);
                let coverage = selection.coverage(point);
                if coverage > 0 {
                    pixels.push((point, coverage));
                }
            }
        }
        pixels
    }

    #[test]
    fn transformed_identity_angles_and_soft_coverage() {
        let soft = mask(&[0, 1, 128, 255, 200]);
        // scale 1 / angle 0 is the exact identity for any size (including odd
        // dimensions and soft coverage).
        assert_eq!(soft.transformed(1.0, 1.0, 0.0), soft);
        assert_eq!(soft.transformed(1.0, 1.0, 360.0), soft);
        assert_eq!(soft.transformed(1.0, 1.0, -360.0), soft);
        assert_eq!(soft.transformed(f32::NAN, f32::NAN, 0.0), soft);
        // Angles are normalized modulo 360.
        let section = Selection::rectangle(9, 7, Rect::new(2, 1, 4, 3));
        assert_eq!(
            section.transformed(1.0, 1.0, 90.0),
            section.transformed(1.0, 1.0, 450.0)
        );
        assert_eq!(
            section.transformed(1.0, 1.0, -90.0),
            section.transformed(1.0, 1.0, 270.0)
        );
        // The centre pixel of an even-sized mask is a fixed point.
        let centre = single_pixel_selection(4, 4, 2, 2, 255);
        for (scale_x, scale_y, angle) in [
            (2.0f32, 2.0f32, 0.0f32),
            (0.5, 0.5, 0.0),
            (1.0, 1.0, 90.0),
            (3.0, 0.5, 45.0),
        ] {
            assert_eq!(
                centre
                    .transformed(scale_x, scale_y, angle)
                    .coverage(Point::new(2, 2)),
                255,
                "centre scale {scale_x}/{scale_y} angle {angle}"
            );
        }
        // 1x1 and zero-sized selections.
        let single = single_pixel_selection(1, 1, 0, 0, 77);
        assert_eq!(
            single.transformed(1.0, 1.0, 0.0).coverage(Point::new(0, 0)),
            77
        );
        assert_eq!(
            single.transformed(2.0, 2.0, 0.0).coverage(Point::new(0, 0)),
            77
        );
        // Rotating the single pixel around (0.5, 0.5) maps it out of the mask.
        assert_eq!(
            single
                .transformed(1.0, 1.0, 90.0)
                .coverage(Point::new(0, 0)),
            0
        );
        for (width, height) in [(0u32, 0u32), (0, 3), (3, 0)] {
            let empty = Selection::empty(width, height);
            let transformed = empty.transformed(2.0, 2.0, 45.0);
            assert_eq!((transformed.width(), transformed.height()), (width, height));
            assert!(transformed.mask().iter().all(|value| *value == 0));
        }
    }

    #[test]
    fn transformed_scale_uses_nearest_half_away_rounding() {
        // 4x4 mask with a single pixel at (2,2); centre = (2,2).
        let selection = single_pixel_selection(4, 4, 2, 2, 255);
        // scale 2: destination x/y in {1,2} invert to 1.5/2.0 -> round -> 2.
        let scaled = selection.transformed(2.0, 2.0, 0.0);
        let painted = coverage_pixels(&scaled);
        assert_eq!(
            painted,
            vec![
                (Point::new(1, 1), 255),
                (Point::new(2, 1), 255),
                (Point::new(1, 2), 255),
                (Point::new(2, 2), 255)
            ]
        );
        // scale 1/2 keeps a single pixel at the centre.
        let shrunk = selection.transformed(0.5, 0.5, 0.0);
        assert_eq!(coverage_pixels(&shrunk), vec![(Point::new(2, 2), 255)]);
        // Non-uniform scale: only the x axis doubles.
        let wide = selection.transformed(2.0, 1.0, 0.0);
        assert_eq!(
            coverage_pixels(&wide),
            vec![(Point::new(1, 2), 255), (Point::new(2, 2), 255)]
        );
        // Full masks stay full when zoomed in; zooming out clips the corners.
        let full = Selection::full(6, 4);
        assert_eq!(full.transformed(2.0, 2.0, 0.0), full);
        let shrunk = full.transformed(0.5, 0.5, 0.0);
        assert!(shrunk.coverage(Point::new(0, 0)) == 0);
        assert!(shrunk.coverage(Point::new(5, 3)) == 0);
        assert!(shrunk.bounds().is_some());
    }

    #[test]
    fn transformed_rotation_90_180_and_coverage_copy() {
        // 5x5 mask (centre 2.5) with a soft pixel right of the centre.
        let selection = single_pixel_selection(5, 5, 3, 2, 128);
        // angle 90: dst (x,y) <- src (y, 5-x); the pixel (3,2) appears at (3,3).
        let rotated = selection.transformed(1.0, 1.0, 90.0);
        assert_eq!(
            coverage_pixels(&rotated),
            vec![(Point::new(3, 3), 128)],
            "90 degree rotation copies coverage"
        );
        // 180 degrees: (x,y) <- (5-x,5-y) -> (3,2) moves to (2,3).
        let rotated = selection.transformed(1.0, 1.0, 180.0);
        assert_eq!(coverage_pixels(&rotated), vec![(Point::new(2, 3), 128)]);
        // Two 90-degree rotations equal one 180-degree rotation for an interior
        // block (no intermediate clipping).
        let block = Selection::rectangle(5, 5, Rect::new(1, 1, 3, 3));
        assert_eq!(
            block
                .transformed(1.0, 1.0, 90.0)
                .transformed(1.0, 1.0, 90.0),
            block.transformed(1.0, 1.0, 180.0)
        );
        // Soft coverage values are copied unchanged (no interpolation).
        let mut soft = Selection::empty(7, 7);
        for (point, value) in [
            (Point::new(1, 2), 1),
            (Point::new(2, 2), 128),
            (Point::new(3, 2), 255),
        ] {
            assert!(soft.set_coverage(point, value));
        }
        let transformed = soft.transformed(1.0, 1.0, 90.0);
        assert_eq!(
            coverage_pixels(&transformed)
                .into_iter()
                .map(|(_, value)| value)
                .collect::<Vec<_>>(),
            vec![1, 128, 255]
        );
    }

    #[test]
    fn transformed_clamps_bounds_and_matches_a_reference() {
        // Scale clamps and NaN defaults.
        let selection = Selection::rectangle(9, 7, Rect::new(2, 1, 4, 3));
        assert_eq!(
            selection.transformed(0.0, 0.0, 0.0),
            selection.transformed(0.05, 0.05, 0.0)
        );
        assert_eq!(
            selection.transformed(1000.0, -5.0, 0.0),
            selection.transformed(20.0, 0.05, 0.0)
        );
        assert_eq!(
            selection.transformed(f32::NAN, f32::NAN, 0.0),
            selection.transformed(1.0, 1.0, 0.0)
        );
        // Non-finite angles are treated as 0.
        assert_eq!(
            selection.transformed(1.0, 1.0, f32::NAN),
            selection.transformed(1.0, 1.0, 0.0)
        );
        // Independent reference mirror over several transforms.
        let mut soft = Selection::empty(11, 9);
        for y in 0..9 {
            for x in 0..11 {
                let value = ((x * 37 + y * 53) % 256) as u8;
                assert!(soft.set_coverage(Point::new(x, y), value));
            }
        }
        for (scale_x, scale_y, angle) in [
            (1.0f32, 1.0f32, 0.0f32),
            (2.0, 2.0, 0.0),
            (0.5, 0.75, 0.0),
            (1.0, 1.0, 90.0),
            (1.5, 0.5, 30.0),
            (4.0, 4.0, 180.0),
            (0.1, 3.0, -45.0),
        ] {
            let actual = soft.transformed(scale_x, scale_y, angle);
            let reference = reference_selection_transform(&soft, scale_x, scale_y, angle);
            assert_eq!(actual, reference, "transform {scale_x}/{scale_y}/{angle}");
            // Every nonzero output value is a copied source coverage value.
            for (_, value) in coverage_pixels(&actual) {
                assert!(soft.mask().contains(&value), "coverage {value} copied");
            }
        }
        // All output pixels stay inside the mask and keep the dimensions.
        let out = soft.transformed(3.0, 0.5, 123.0);
        assert_eq!((out.width(), out.height()), (11, 9));
        for (point, _) in coverage_pixels(&out) {
            assert!((0..11).contains(&point.x) && (0..9).contains(&point.y));
        }
    }

    /// Independent inverse-mapping reference for the selection transform.
    fn reference_selection_transform(
        selection: &Selection,
        scale_x: f32,
        scale_y: f32,
        angle_degrees: f32,
    ) -> Selection {
        let scale_x = sanitize_selection_transform_scale(scale_x);
        let scale_y = sanitize_selection_transform_scale(scale_y);
        let mut out = Selection::empty(selection.width(), selection.height());
        let width = selection.width() as f32;
        let height = selection.height() as f32;
        let centre_x = width / 2.0;
        let centre_y = height / 2.0;
        let angle = if angle_degrees.is_finite() {
            angle_degrees.rem_euclid(360.0)
        } else {
            0.0
        };
        let (sin, cos) = angle.to_radians().sin_cos();
        for y in 0..selection.height() {
            for x in 0..selection.width() {
                let offset_x = (x as f32 - centre_x) / scale_x;
                let offset_y = (y as f32 - centre_y) / scale_y;
                let source_x = (offset_x * cos + offset_y * sin + centre_x).round();
                let source_y = (-offset_x * sin + offset_y * cos + centre_y).round();
                if source_x < 0.0 || source_y < 0.0 || source_x >= width || source_y >= height {
                    continue;
                }
                let value = selection.coverage(Point::new(source_x as i32, source_y as i32));
                assert!(out.set_coverage(Point::new(x as i32, y as i32), value));
            }
        }
        out
    }

    #[test]
    fn selection_revision_tracks_cow_mutations_and_serde() {
        let mut sel = Selection::rectangle(8, 8, Rect::new(1, 1, 4, 4));
        let rev0 = sel.revision();
        let mut cloned = sel.clone();
        assert_eq!(cloned.revision(), rev0);
        // Mutating both independent clones yields distinct identities.
        sel.invert();
        cloned.add_rect(Rect::new(0, 0, 2, 2));
        assert_ne!(sel.revision(), rev0);
        assert_ne!(cloned.revision(), rev0);
        assert_ne!(sel.revision(), cloned.revision());
        // Serde round-trip preserves mask and assigns a fresh identity.
        let json = serde_json::to_string(&sel).expect("serialize selection");
        let restored: Selection = serde_json::from_str(&json).expect("deserialize selection");
        assert_eq!(restored, sel);
        assert_ne!(restored.revision().identity, sel.revision().identity);
    }

    #[test]
    fn merged_boundary_segments_matches_unit_boundary_segments() {
        fn expand_to_unit_edges(segments: &[[Point; 2]]) -> std::collections::HashSet<[Point; 2]> {
            let mut edges = std::collections::HashSet::new();
            for &[a, b] in segments {
                if a.y == b.y {
                    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
                    for x in x0..x1 {
                        assert!(edges.insert([Point::new(x, a.y), Point::new(x + 1, a.y)]));
                    }
                } else {
                    assert_eq!(a.x, b.x);
                    let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
                    for y in y0..y1 {
                        assert!(edges.insert([Point::new(a.x, y), Point::new(a.x, y + 1)]));
                    }
                }
            }
            edges
        }

        // Rectangle collapses to exactly 4 merged segments.
        let rect_sel = Selection::rectangle(32, 24, Rect::new(4, 3, 20, 15));
        let merged = rect_sel.merged_boundary_segments(128);
        assert_eq!(merged.len(), 4);
        assert_eq!(
            expand_to_unit_edges(&merged),
            expand_to_unit_edges(&rect_sel.boundary_segments(128))
        );

        // Complex union + hole shape matches unit edges identically with far fewer segments.
        let mut complex = Selection::ellipse(40, 32, Rect::new(2, 2, 30, 24));
        complex.subtract_rect(Rect::new(10, 8, 12, 10));
        complex.add_rect(Rect::new(28, 18, 10, 10));
        let unit = complex.boundary_segments(128);
        let merged = complex.merged_boundary_segments(128);
        assert!(merged.len() < unit.len());
        assert_eq!(expand_to_unit_edges(&merged), expand_to_unit_edges(&unit));

        // Empty and full selections.
        assert!(
            Selection::empty(8, 8)
                .merged_boundary_segments(128)
                .is_empty()
        );
        assert_eq!(
            Selection::full(16, 12).merged_boundary_segments(128).len(),
            4
        );
    }

    #[test]
    fn selection_grow_shrink_border_smooth_and_select_by_color() {
        let base = Selection::rectangle(20, 20, Rect::new(6, 6, 8, 8));
        let grown = base.grow(2);
        assert!(grown.pixel_count() > base.pixel_count());
        assert_eq!(grown.coverage(Point::new(4, 10)), 255);

        let shrunk = base.shrink(2);
        assert!(shrunk.pixel_count() < base.pixel_count());
        assert_eq!(shrunk.coverage(Point::new(6, 6)), 0);
        assert_eq!(shrunk.coverage(Point::new(10, 10)), 255);

        let ring = base.border(4);
        assert_eq!(ring.coverage(Point::new(10, 10)), 0);
        assert_eq!(ring.coverage(Point::new(6, 10)), 255);

        let smoothed = base.smooth(2);
        assert!(!smoothed.is_empty());

        let mut surface = Surface::new(4, 4, Rgba8::new(10, 20, 30, 255));
        surface.set(Point::new(1, 1), Rgba8::new(200, 10, 10, 255));
        surface.set(Point::new(3, 3), Rgba8::new(205, 12, 10, 255));
        let by_color = select_by_color(&surface, Rgba8::new(200, 10, 10, 255), 8);
        assert_eq!(by_color.pixel_count(), 2);
        assert_eq!(by_color.coverage(Point::new(1, 1)), 255);
        assert_eq!(by_color.coverage(Point::new(3, 3)), 255);
    }

    #[test]
    fn from_surface_diff_selects_only_non_transparent_modified_pixels() {
        let mut before = Surface::transparent(8, 8);
        before.set(Point::new(1, 1), Rgba8::RED);
        before.set(Point::new(2, 2), Rgba8::BLUE);

        // Identical surfaces produce None.
        assert!(Selection::from_surface_diff(&before, &before).is_none());

        // Painting a new pixel and recoloring an existing pixel selects both,
        // while erasing a pixel to transparent does NOT select the erased pixel.
        let mut after = before.clone();
        after.set(Point::new(1, 1), Rgba8::TRANSPARENT); // erased -> excluded
        after.set(Point::new(2, 2), Rgba8::GREEN); // modified -> included
        after.set(Point::new(5, 4), Rgba8::new(255, 128, 0, 180)); // newly drawn -> included

        let sel = Selection::from_surface_diff(&before, &after).expect("diff selection");
        assert_eq!(sel.pixel_count(), 2);
        assert_eq!(sel.coverage(Point::new(1, 1)), 0);
        assert_eq!(sel.coverage(Point::new(2, 2)), 255);
        assert_eq!(sel.coverage(Point::new(5, 4)), 180);
    }

    #[test]
    fn merged_boundary_segments_capped_is_exact_under_cap_and_coarsens_speckled_masks() {
        // 1. Simple rectangle matches exact merged_boundary_segments verbatim.
        let rect = Selection::rectangle(40, 30, Rect::new(5, 4, 12, 9));
        let exact = rect.merged_boundary_segments(128);
        let capped = rect.merged_boundary_segments_capped(128, 64);
        assert_eq!(capped, exact);
        assert_eq!(capped.len(), 4);

        // 2. Dense 64x64 checkerboard has >8000 exact boundary segments; capping to 256
        // automatically coarsens into a valid bounded outline covering the mask.
        let mut mask = vec![0u8; 64 * 64];
        for y in 0..64 {
            for x in 0..64 {
                if (x + y) % 2 == 0 {
                    mask[y * 64 + x] = 255;
                }
            }
        }
        let checker = Selection::from_mask(64, 64, mask).expect("checker");
        assert!(checker.merged_boundary_segments(128).len() > 256);
        let bounded = checker.merged_boundary_segments_capped(128, 256);
        assert!(!bounded.is_empty());
        assert!(
            bounded.len() <= 256,
            "capped outline must stay within cap, got {}",
            bounded.len()
        );
        for [a, b] in &bounded {
            assert!((0..=64).contains(&a.x) && (0..=64).contains(&a.y));
            assert!((0..=64).contains(&b.x) && (0..=64).contains(&b.y));
        }
    }

    #[test]
    fn paint_brush_dab_and_stroke_update_coverage_and_generation() {
        let mut sel = Selection::empty(32, 32);
        let gen0 = sel.revision().generation;
        assert!(sel.paint_brush_dab(Point::new(10, 10), 4.0, 0.5, true));
        assert!(sel.revision().generation > gen0);
        assert_eq!(sel.coverage(Point::new(10, 10)), 255);
        let edge = sel.coverage(Point::new(13, 10));
        assert!(edge > 0 && edge < 255, "soft edge expected, got {edge}");
        assert_eq!(sel.coverage(Point::new(20, 20)), 0);

        // No-op dab outside bounds does not bump generation.
        let gen1 = sel.revision().generation;
        assert!(!sel.paint_brush_dab(Point::new(200, 200), 2.0, 1.0, true));
        assert_eq!(sel.revision().generation, gen1);

        // Continuous stroke bridges distant endpoints without gaps.
        assert!(sel.paint_brush_stroke(Point::new(4, 24), Point::new(24, 24), 3.0, 1.0, true));
        for x in 4..=24 {
            assert_eq!(sel.coverage(Point::new(x, 24)), 255, "gap at x={x}");
        }

        // Subtract clears coverage back down.
        assert!(sel.paint_brush_dab(Point::new(14, 24), 2.0, 1.0, false));
        assert_eq!(sel.coverage(Point::new(14, 24)), 0);
        assert_eq!(sel.coverage(Point::new(4, 24)), 255);
    }

    #[test]
    fn guided_edge_snap_and_alpha_clip_sharpen_coarse_mask() {
        // 32x16 image: left half (x < 16) transparent/black, right half (x >= 16) bright white.
        let mut guide = Surface::transparent(32, 16);
        for y in 0..16 {
            for x in 16..32 {
                guide.set(Point::new(x, y), Rgba8::WHITE);
            }
        }
        // Coarse/offset mask that spills 3 px into the transparent left half.
        let coarse = Selection::rectangle(32, 16, Rect::new(13, 0, 19, 16)).feather(2.5);
        assert!(
            coarse.coverage(Point::new(14, 8)) > 128,
            "coarse mask spills across edge before refinement"
        );

        let snapped = coarse.refine_edges_guided(&guide, 4, 0.002);
        assert!(
            snapped.coverage(Point::new(14, 8)) < coarse.coverage(Point::new(14, 8)),
            "guided filter must pull spilled coverage down on dark/transparent side"
        );
        assert!(
            snapped.coverage(Point::new(18, 8)) > 200,
            "guided filter must preserve high coverage on bright object side"
        );

        let clipped = snapped.clip_to_surface_alpha(&guide);
        assert_eq!(clipped.coverage(Point::new(14, 8)), 0);
        assert_eq!(clipped.coverage(Point::new(15, 8)), 0);
        assert!(clipped.coverage(Point::new(18, 8)) > 200);
    }
}
