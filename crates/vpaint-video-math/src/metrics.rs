//! Fixed-memory frame-time latency histogram with exact FPS budget tracking.

/// Microsecond budget for 60 fps frame pacing (`1_000_000 / 60`, rounded up).
pub const BUDGET_60FPS_US: u64 = 16_667;
/// Microsecond budget for 120 fps frame pacing (`1_000_000 / 120`, rounded down).
pub const BUDGET_120FPS_US: u64 = 8_333;

const SUB_BITS: usize = 6;
const SUB_COUNT: usize = 1 << SUB_BITS; // 64
const OCTAVES: usize = 15; // covers [64 µs, 2_097_152 µs) with <= 1.56% bucket width
const BUCKET_COUNT: usize = SUB_COUNT + OCTAVES * SUB_COUNT; // 1024 fixed buckets
const OVERFLOW_BUCKET: usize = BUCKET_COUNT - 1;

/// Fixed-size log-linear microsecond latency histogram with zero heap allocations.
#[derive(Debug, Clone)]
pub struct FrameTimeHistogram {
    buckets: [u64; BUCKET_COUNT],
    count: u64,
    max_us: u64,
    hits_60fps: u64,
    hits_120fps: u64,
}

impl Default for FrameTimeHistogram {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameTimeHistogram {
    /// Creates an empty histogram.
    pub const fn new() -> Self {
        Self {
            buckets: [0; BUCKET_COUNT],
            count: 0,
            max_us: 0,
            hits_60fps: 0,
            hits_120fps: 0,
        }
    }

    /// Records a single frame-time measurement in microseconds.
    #[inline]
    pub fn record_us(&mut self, us: u64) {
        let idx = bucket_index(us);
        self.buckets[idx] = self.buckets[idx].saturating_add(1);
        self.count = self.count.saturating_add(1);
        if us > self.max_us {
            self.max_us = us;
        }
        if us <= BUDGET_60FPS_US {
            self.hits_60fps = self.hits_60fps.saturating_add(1);
        }
        if us <= BUDGET_120FPS_US {
            self.hits_120fps = self.hits_120fps.saturating_add(1);
        }
    }

    /// Total number of recorded samples.
    #[inline]
    pub fn count(&self) -> u64 {
        self.count
    }

    /// Maximum recorded sample in microseconds (`0` when empty).
    #[inline]
    pub fn max_us(&self) -> u64 {
        self.max_us
    }

    /// Estimated 50th percentile (median) in microseconds.
    #[inline]
    pub fn p50_us(&self) -> u64 {
        self.percentile_us(0.50)
    }

    /// Estimated 95th percentile in microseconds.
    #[inline]
    pub fn p95_us(&self) -> u64 {
        self.percentile_us(0.95)
    }

    /// Estimated 99th percentile in microseconds.
    #[inline]
    pub fn p99_us(&self) -> u64 {
        self.percentile_us(0.99)
    }

    /// Fraction of recorded samples meeting the 60 fps budget (`<= 16_667 µs`).
    #[inline]
    pub fn budget_hit_rate_60fps(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.hits_60fps as f64 / self.count as f64
        }
    }

    /// Fraction of recorded samples meeting the 120 fps budget (`<= 8_333 µs`).
    #[inline]
    pub fn budget_hit_rate_120fps(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.hits_120fps as f64 / self.count as f64
        }
    }

    /// Resets all buckets and summary counters to zero.
    pub fn reset(&mut self) {
        self.buckets.fill(0);
        self.count = 0;
        self.max_us = 0;
        self.hits_60fps = 0;
        self.hits_120fps = 0;
    }

    fn percentile_us(&self, p: f64) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let target = ((self.count as f64 * p).ceil() as u64)
            .max(1)
            .min(self.count);
        let mut seen = 0_u64;
        for (idx, &b) in self.buckets.iter().enumerate() {
            seen = seen.saturating_add(b);
            if seen >= target {
                return bucket_upper_us(idx, self.max_us);
            }
        }
        self.max_us
    }
}

#[inline]
fn bucket_index(us: u64) -> usize {
    if us < SUB_COUNT as u64 {
        return us as usize;
    }
    let msb = (63 - us.leading_zeros()) as usize;
    let octave = msb - SUB_BITS;
    if octave >= OCTAVES {
        return OVERFLOW_BUCKET;
    }
    let sub = ((us >> octave) as usize) & (SUB_COUNT - 1);
    (SUB_COUNT + octave * SUB_COUNT + sub).min(OVERFLOW_BUCKET)
}

#[inline]
fn bucket_upper_us(idx: usize, max_us: u64) -> u64 {
    if idx < SUB_COUNT {
        return (idx as u64).min(max_us);
    }
    if idx >= OVERFLOW_BUCKET {
        return max_us;
    }
    let rel = idx - SUB_COUNT;
    let octave = rel / SUB_COUNT;
    let sub = rel % SUB_COUNT;
    let base = 1_u64 << (octave + SUB_BITS);
    let step = 1_u64 << octave;
    let bucket_hi = base + ((sub as u64) + 1) * step - 1;
    bucket_hi.min(max_us)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_empty_and_reset() {
        let mut h = FrameTimeHistogram::new();
        assert_eq!(h.count(), 0);
        assert_eq!(h.max_us(), 0);
        assert_eq!(h.p50_us(), 0);
        assert_eq!(h.p95_us(), 0);
        assert_eq!(h.p99_us(), 0);
        assert_eq!(h.budget_hit_rate_60fps(), 0.0);
        assert_eq!(h.budget_hit_rate_120fps(), 0.0);

        h.record_us(12_000);
        assert_eq!(h.count(), 1);
        assert_eq!(h.max_us(), 12_000);
        assert_eq!(h.p50_us(), 12_000);
        assert_eq!(h.p95_us(), 12_000);
        assert_eq!(h.p99_us(), 12_000);
        assert_eq!(h.budget_hit_rate_60fps(), 1.0);
        assert_eq!(h.budget_hit_rate_120fps(), 0.0);

        h.reset();
        assert_eq!(h.count(), 0);
        assert_eq!(h.max_us(), 0);
        assert_eq!(h.p50_us(), 0);
        assert_eq!(h.p95_us(), 0);
        assert_eq!(h.p99_us(), 0);
        assert_eq!(h.budget_hit_rate_60fps(), 0.0);
        assert_eq!(h.budget_hit_rate_120fps(), 0.0);
    }

    #[test]
    fn histogram_percentiles_and_fps_budgets() {
        let mut h = FrameTimeHistogram::default();
        // Record 1000 evenly spaced samples: 25, 50, ..., 25_000 µs.
        for i in 1..=1000_u64 {
            h.record_us(i * 25);
        }

        assert_eq!(h.count(), 1000);
        assert_eq!(h.max_us(), 25_000);

        let p50 = h.p50_us();
        let p95 = h.p95_us();
        let p99 = h.p99_us();
        assert!(p50 <= p95 && p95 <= p99 && p99 <= h.max_us());
        assert!((p50 as i64 - 12_500).abs() <= 400, "unexpected p50: {p50}");
        assert!((p95 as i64 - 23_750).abs() <= 600, "unexpected p95: {p95}");
        assert!((p99 as i64 - 24_750).abs() <= 600, "unexpected p99: {p99}");

        // 120fps budget: i * 25 <= 8_333 -> i <= 333 (333 / 1000)
        assert!((h.budget_hit_rate_120fps() - 0.333).abs() < 1e-12);
        // 60fps budget: i * 25 <= 16_667 -> i <= 666 (666 / 1000)
        assert!((h.budget_hit_rate_60fps() - 0.666).abs() < 1e-12);
    }

    #[test]
    fn histogram_exact_budget_boundaries_and_overflow() {
        let mut h = FrameTimeHistogram::new();
        h.record_us(BUDGET_120FPS_US);
        h.record_us(BUDGET_120FPS_US + 1);
        h.record_us(BUDGET_60FPS_US);
        h.record_us(BUDGET_60FPS_US + 1);
        h.record_us(5_000_000); // overflow bucket (> 2s)

        assert_eq!(h.count(), 5);
        assert_eq!(h.max_us(), 5_000_000);
        assert_eq!(h.p99_us(), 5_000_000);
        assert!((h.budget_hit_rate_120fps() - 0.2).abs() < 1e-12);
        assert!((h.budget_hit_rate_60fps() - 0.6).abs() < 1e-12);
    }
}
