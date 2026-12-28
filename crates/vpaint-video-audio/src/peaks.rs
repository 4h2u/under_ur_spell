//! Multi-resolution waveform peak mipmap cache for timeline rendering.

/// Minimum and maximum sample amplitude within a waveform bin.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Peak {
    pub min: f32,
    pub max: f32,
}

struct PeakLevel {
    samples_per_bin: usize,
    peaks: Vec<Peak>,
}

const BASE_SAMPLES_PER_BIN: usize = 64;
const MAX_SAMPLES_PER_BIN: usize = 4096;

/// Precomputed mipmap pyramid of `(min, max)` audio peaks (64 to 4096 samples/bin).
pub struct WaveformPeakCache {
    total_frames: usize,
    levels: Vec<PeakLevel>,
}

impl WaveformPeakCache {
    /// Builds a peak mipmap pyramid from interleaved audio samples.
    pub fn from_interleaved_stereo(samples: &[f32], channels: usize) -> Self {
        if channels == 0 || samples.len() < channels {
            return Self {
                total_frames: 0,
                levels: Vec::new(),
            };
        }

        let total_frames = samples.len() / channels;
        let frame_stride = BASE_SAMPLES_PER_BIN * channels;
        let usable = &samples[..total_frames * channels];

        let mut base_peaks = Vec::with_capacity(total_frames.div_ceil(BASE_SAMPLES_PER_BIN));
        for chunk in usable.chunks(frame_stride) {
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for &s in chunk {
                if s < min {
                    min = s;
                }
                if s > max {
                    max = s;
                }
            }
            if min.is_finite() && max.is_finite() {
                base_peaks.push(Peak { min, max });
            } else {
                base_peaks.push(Peak::default());
            }
        }

        let mut levels = vec![PeakLevel {
            samples_per_bin: BASE_SAMPLES_PER_BIN,
            peaks: base_peaks,
        }];

        let mut step = BASE_SAMPLES_PER_BIN * 2;
        while step <= MAX_SAMPLES_PER_BIN {
            let prev = &levels.last().expect("previous level").peaks;
            let mut next_peaks = Vec::with_capacity(prev.len().div_ceil(2));
            for pair in prev.chunks(2) {
                let p = if pair.len() == 2 {
                    Peak {
                        min: pair[0].min.min(pair[1].min),
                        max: pair[0].max.max(pair[1].max),
                    }
                } else {
                    pair[0]
                };
                next_peaks.push(p);
            }
            levels.push(PeakLevel {
                samples_per_bin: step,
                peaks: next_peaks,
            });
            step *= 2;
        }

        Self {
            total_frames,
            levels,
        }
    }

    /// Total number of per-channel sample frames represented by this cache.
    #[inline]
    pub fn total_samples(&self) -> usize {
        self.total_frames
    }

    /// Number of mipmap resolution levels stored.
    #[inline]
    pub fn level_count(&self) -> usize {
        self.levels.len()
    }

    /// Queries `out_bins` peaks spanning `[start_sample, end_sample)` using the optimal mipmap level.
    pub fn query_range(
        &self,
        start_sample: usize,
        end_sample: usize,
        out_bins: usize,
        out: &mut Vec<Peak>,
    ) {
        out.clear();
        if out_bins == 0
            || self.total_frames == 0
            || self.levels.is_empty()
            || start_sample >= end_sample
            || start_sample >= self.total_frames
        {
            return;
        }

        let clamped_end = end_sample.min(self.total_frames);
        let span = clamped_end - start_sample;
        let target = (span / out_bins).max(1);

        let level = self
            .levels
            .iter()
            .rev()
            .find(|lvl| lvl.samples_per_bin <= target)
            .unwrap_or(&self.levels[0]);

        out.reserve(out_bins);
        for b in 0..out_bins {
            let s0 = start_sample + ((b as u128 * span as u128) / out_bins as u128) as usize;
            let mut s1 =
                start_sample + (((b + 1) as u128 * span as u128) / out_bins as u128) as usize;
            s1 = s1.max(s0 + 1).min(clamped_end);

            let m0 = (s0 / level.samples_per_bin).min(level.peaks.len() - 1);
            let m1 = s1
                .div_ceil(level.samples_per_bin)
                .clamp(m0 + 1, level.peaks.len());

            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for p in &level.peaks[m0..m1] {
                if p.min < min {
                    min = p.min;
                }
                if p.max > max {
                    max = p.max;
                }
            }
            out.push(Peak { min, max });
        }
    }
}

/// Generates deterministic synthetic waveform peaks for placeholder/demo timeline clips.
pub fn synthetic_peaks(seed: u64, duration_secs: f32, bins_per_sec: usize) -> Vec<Peak> {
    if duration_secs <= 0.0 || bins_per_sec == 0 {
        return Vec::new();
    }
    let count = (duration_secs * bins_per_sec as f32).round() as usize;
    let mut state = seed;
    let mut peaks = Vec::with_capacity(count);
    for i in 0..count {
        let t = i as f32 / bins_per_sec as f32;
        let envelope = 0.25 + 0.55 * (t * 2.3).sin().abs() * (0.6 + 0.4 * (t * 0.7).cos().abs());
        let r1 = next_unit(&mut state);
        let r2 = next_unit(&mut state);
        let max = (envelope * (0.5 + 0.5 * r1)).clamp(0.0, 1.0);
        let min = -(envelope * (0.5 + 0.5 * r2)).clamp(0.0, 1.0);
        peaks.push(Peak { min, max });
    }
    peaks
}

#[inline]
fn next_unit(state: &mut u64) -> f32 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    ((z >> 40) as f32) / ((1u32 << 24) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_full_mipmap_pyramid_and_queries_accurately() {
        let frames = 8192usize;
        let mut stereo = vec![0.0f32; frames * 2];
        // Insert a strong spike in the second half only.
        stereo[5000 * 2] = 0.95;
        stereo[5000 * 2 + 1] = -0.85;
        // Mild signal in the first half.
        for f in 0..4096 {
            stereo[f * 2] = 0.2;
            stereo[f * 2 + 1] = -0.15;
        }

        let cache = WaveformPeakCache::from_interleaved_stereo(&stereo, 2);
        assert_eq!(cache.total_samples(), frames);
        assert_eq!(cache.level_count(), 7); // 64..=4096

        let mut out = Vec::new();
        cache.query_range(0, frames, 2, &mut out);
        assert_eq!(out.len(), 2);
        assert!((out[0].max - 0.2).abs() < 1e-6);
        assert!((out[0].min - (-0.15)).abs() < 1e-6);
        assert!((out[1].max - 0.95).abs() < 1e-6);
        assert!((out[1].min - (-0.85)).abs() < 1e-6);

        // Zoomed-in query inside the first half sees only mild peaks.
        cache.query_range(100, 500, 4, &mut out);
        assert_eq!(out.len(), 4);
        assert!(out.iter().all(|p| p.max <= 0.21 && p.min >= -0.16));

        // Empty/inverted ranges clear output cleanly.
        cache.query_range(500, 500, 4, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn synthetic_peaks_are_deterministic_and_bounded() {
        let a = synthetic_peaks(42, 2.0, 50);
        let b = synthetic_peaks(42, 2.0, 50);
        let c = synthetic_peaks(99, 2.0, 50);
        assert_eq!(a.len(), 100);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(
            a.iter()
                .all(|p| p.min >= -1.0 && p.max <= 1.0 && p.min <= p.max)
        );
    }
}
