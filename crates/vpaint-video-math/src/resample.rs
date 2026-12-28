//! Polyphase Blackman-Harris windowed-sinc stereo audio resampler.

use std::f64::consts::PI;

use crate::MathError;

#[inline]
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let px = PI * x;
        px.sin() / px
    }
}

#[inline]
fn blackman_harris(u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    const A0: f64 = 0.35875;
    const A1: f64 = 0.48829;
    const A2: f64 = 0.14128;
    const A3: f64 = 0.01168;
    A0 - A1 * (2.0 * PI * u).cos() + A2 * (4.0 * PI * u).cos() - A3 * (6.0 * PI * u).cos()
}

/// Precomputed polyphase Blackman-Harris windowed-sinc stereo audio resampler.
#[derive(Debug, Clone)]
pub struct SincResampler {
    in_rate: u32,
    out_rate: u32,
    taps: usize,
    phases: usize,
    step: f64,
    pos: f64,
    /// Flat phase-major filter table of length `phases * taps`.
    coeffs: Vec<f32>,
    /// Trailing `taps - 1` samples from the previous call for seamless streaming.
    history_l: Vec<f32>,
    history_r: Vec<f32>,
    /// Reusable scratch buffers to avoid per-call allocations during streaming.
    work_l: Vec<f32>,
    work_r: Vec<f32>,
}

impl SincResampler {
    /// Builds a new polyphase windowed-sinc resampler.
    ///
    /// Requires `in_rate > 0`, `out_rate > 0`, `taps >= 2`, and `phases >= 1`.
    pub fn new(in_rate: u32, out_rate: u32, taps: usize, phases: usize) -> Result<Self, MathError> {
        if in_rate == 0 || out_rate == 0 {
            return Err(MathError::InvalidResamplerParam(format!(
                "sample rates must be > 0 (got {in_rate} -> {out_rate})"
            )));
        }
        if taps < 2 {
            return Err(MathError::InvalidResamplerParam(format!(
                "taps must be >= 2 (got {taps})"
            )));
        }
        if phases == 0 {
            return Err(MathError::InvalidResamplerParam(
                "phases must be >= 1".to_string(),
            ));
        }

        let table_len = phases
            .checked_mul(taps)
            .ok_or(MathError::DimensionOverflow)?;

        let step = f64::from(in_rate) / f64::from(out_rate);
        let cutoff = (f64::from(out_rate) / f64::from(in_rate)).min(1.0);
        let half = (taps as f64) * 0.5;
        let center_offset = half - 1.0;

        let mut coeffs = vec![0.0_f32; table_len];
        let mut phase_buf = vec![0.0_f64; taps];

        for p in 0..phases {
            let frac = p as f64 / phases as f64;
            let mut sum = 0.0_f64;
            for (k, slot) in phase_buf.iter_mut().enumerate() {
                // Distance between tap `k` and the fractional sample center.
                let x = (k as f64 - center_offset) - frac;
                let u = 0.5 + x / (taps as f64);
                let w = sinc(x * cutoff) * blackman_harris(u);
                *slot = w;
                sum += w;
            }
            let inv_sum = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
            let out = &mut coeffs[p * taps..(p + 1) * taps];
            for (dst, &src) in out.iter_mut().zip(phase_buf.iter()) {
                *dst = (src * inv_sum) as f32;
            }
        }

        let pad = taps - 1;
        Ok(Self {
            in_rate,
            out_rate,
            taps,
            phases,
            step,
            pos: 0.0,
            coeffs,
            history_l: vec![0.0; pad],
            history_r: vec![0.0; pad],
            work_l: Vec::new(),
            work_r: Vec::new(),
        })
    }

    #[inline]
    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }

    #[inline]
    pub fn out_rate(&self) -> u32 {
        self.out_rate
    }

    #[inline]
    pub fn taps(&self) -> usize {
        self.taps
    }

    #[inline]
    pub fn phases(&self) -> usize {
        self.phases
    }

    /// Clears internal filter history and fractional phase state.
    pub fn reset(&mut self) {
        self.pos = 0.0;
        self.history_l.fill(0.0);
        self.history_r.fill(0.0);
    }

    /// Clears `out_lr` and writes resampled interleaved stereo frames (`[L0, R0, ...]`).
    ///
    /// Preserves filter history and fractional phase across consecutive calls so chunked
    /// streaming matches single-buffer processing.
    pub fn resample_stereo_into(&mut self, in_lr: &[f32], out_lr: &mut Vec<f32>) {
        out_lr.clear();
        let in_frames = in_lr.len() / 2;
        if in_frames == 0 {
            return;
        }

        let pad = self.taps - 1;
        let total = pad + in_frames;

        self.work_l.clear();
        self.work_r.clear();
        self.work_l.reserve(total);
        self.work_r.reserve(total);
        self.work_l.extend_from_slice(&self.history_l);
        self.work_r.extend_from_slice(&self.history_r);

        for pair in in_lr.as_chunks::<2>().0 {
            self.work_l.push(pair[0]);
            self.work_r.push(pair[1]);
        }

        let est_out = ((in_frames as f64) / self.step).ceil() as usize + 2;
        out_lr.reserve(est_out * 2);

        #[cfg(target_arch = "x86_64")]
        let use_avx2 = crate::simd::avx2_fma_available();

        let phases = self.phases;
        let taps = self.taps;
        let coeffs = &self.coeffs;
        let work_l = &self.work_l;
        let work_r = &self.work_r;

        while self.pos.is_finite() {
            let base = self.pos.floor() as usize;
            if base + taps > total {
                break;
            }
            let frac = self.pos - base as f64;
            let mut phase = (frac * phases as f64).round() as usize;
            let mut win_base = base;
            if phase >= phases {
                if base + 1 + taps <= total {
                    phase = 0;
                    win_base = base + 1;
                } else {
                    phase = phases - 1;
                }
            }

            let k = &coeffs[phase * taps..(phase + 1) * taps];
            let sl = &work_l[win_base..win_base + taps];
            let sr = &work_r[win_base..win_base + taps];

            #[cfg(target_arch = "x86_64")]
            let (out_l, out_r) = if use_avx2 {
                // Safety: runtime feature check verified AVX2 and FMA availability.
                unsafe { (dot_f32_avx2(sl, k), dot_f32_avx2(sr, k)) }
            } else {
                (dot_f32_scalar(sl, k), dot_f32_scalar(sr, k))
            };

            #[cfg(not(target_arch = "x86_64"))]
            let (out_l, out_r) = (dot_f32_scalar(sl, k), dot_f32_scalar(sr, k));

            out_lr.push(out_l);
            out_lr.push(out_r);
            self.pos += self.step;
        }

        self.pos -= in_frames as f64;
        if self.pos < 0.0 {
            self.pos = 0.0;
        }

        self.history_l.copy_from_slice(&work_l[total - pad..total]);
        self.history_r.copy_from_slice(&work_r[total - pad..total]);
    }
}

#[inline]
pub(crate) fn dot_f32_scalar(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
pub(crate) unsafe fn dot_f32_avx2(a: &[f32], b: &[f32]) -> f32 {
    use std::arch::x86_64::*;

    let len = a.len().min(b.len());
    let mut acc = _mm256_setzero_ps();
    let mut i = 0;
    while i + 8 <= len {
        let va = unsafe { _mm256_loadu_ps(a.as_ptr().add(i)) };
        let vb = unsafe { _mm256_loadu_ps(b.as_ptr().add(i)) };
        acc = _mm256_fmadd_ps(va, vb, acc);
        i += 8;
    }

    let hi = _mm256_extractf128_ps(acc, 1);
    let lo = _mm256_castps256_ps128(acc);
    let mut sum4 = _mm_add_ps(lo, hi);
    let shuf = _mm_movehdup_ps(sum4);
    sum4 = _mm_add_ps(sum4, shuf);
    let shuf2 = _mm_movehl_ps(sum4, sum4);
    sum4 = _mm_add_ss(sum4, shuf2);
    let mut sum = _mm_cvtss_f32(sum4);

    while i < len {
        sum = a[i].mul_add(b[i], sum);
        i += 1;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_f32_scalar_and_avx2_parity() {
        for len in [4, 7, 8, 13, 32, 63] {
            let a: Vec<f32> = (0..len).map(|i| (i as f32 * 0.37).sin()).collect();
            let b: Vec<f32> = (0..len).map(|i| (i as f32 * 0.53).cos()).collect();
            let s = dot_f32_scalar(&a, &b);

            #[cfg(target_arch = "x86_64")]
            if crate::simd::avx2_fma_available() {
                let v = unsafe { dot_f32_avx2(&a, &b) };
                assert!(
                    (s - v).abs() <= 1e-5,
                    "len={len}: scalar={s} avx2={v} diff={}",
                    (s - v).abs()
                );
            }
        }
    }

    #[test]
    fn resampler_validation_and_accessors() {
        let r = SincResampler::new(44_100, 48_000, 32, 256).unwrap();
        assert_eq!(r.in_rate(), 44_100);
        assert_eq!(r.out_rate(), 48_000);
        assert_eq!(r.taps(), 32);
        assert_eq!(r.phases(), 256);

        assert!(matches!(
            SincResampler::new(0, 48_000, 32, 64),
            Err(MathError::InvalidResamplerParam(_))
        ));
        assert!(matches!(
            SincResampler::new(44_100, 0, 32, 64),
            Err(MathError::InvalidResamplerParam(_))
        ));
        assert!(matches!(
            SincResampler::new(44_100, 48_000, 1, 64),
            Err(MathError::InvalidResamplerParam(_))
        ));
        assert!(matches!(
            SincResampler::new(44_100, 48_000, 16, 0),
            Err(MathError::InvalidResamplerParam(_))
        ));
    }

    #[test]
    fn resampler_44100_to_48000_sine_fidelity() {
        let in_rate = 44_100_u32;
        let out_rate = 48_000_u32;
        let freq = 1000.0_f64;
        let duration_secs = 0.25_f64;
        let in_frames = (f64::from(in_rate) * duration_secs) as usize;

        let mut in_lr = Vec::with_capacity(in_frames * 2);
        for i in 0..in_frames {
            let t = i as f64 / f64::from(in_rate);
            let s_l = (2.0 * PI * freq * t).sin() as f32;
            let s_r = (2.0 * PI * (freq * 0.5) * t).sin() as f32;
            in_lr.push(s_l);
            in_lr.push(s_r);
        }

        let mut resampler = SincResampler::new(in_rate, out_rate, 32, 512).unwrap();
        let mut out_lr = Vec::new();
        resampler.resample_stereo_into(&in_lr, &mut out_lr);

        let out_frames = out_lr.len() / 2;
        let expected_frames =
            (in_frames as f64 * f64::from(out_rate) / f64::from(in_rate)) as usize;
        assert!(
            (out_frames as isize - expected_frames as isize).abs() <= 2,
            "expected ~{expected_frames} frames, got {out_frames}"
        );

        // Skip filter warm-up delay and measure bounded amplitude & frequency via zero crossings.
        let skip = 64;
        let end = out_frames - 64;
        let mut max_amp_l = 0.0_f32;
        let mut max_amp_r = 0.0_f32;
        let mut rising_crossings_l = 0_usize;
        let mut rising_crossings_r = 0_usize;
        for f in skip..end {
            let l = out_lr[f * 2];
            let r = out_lr[f * 2 + 1];
            assert!(l.is_finite() && r.is_finite());
            max_amp_l = max_amp_l.max(l.abs());
            max_amp_r = max_amp_r.max(r.abs());
            if f > skip {
                let prev_l = out_lr[(f - 1) * 2];
                let prev_r = out_lr[(f - 1) * 2 + 1];
                if prev_l <= 0.0 && l > 0.0 {
                    rising_crossings_l += 1;
                }
                if prev_r <= 0.0 && r > 0.0 {
                    rising_crossings_r += 1;
                }
            }
        }

        assert!(
            (0.95..=1.05).contains(&max_amp_l),
            "unexpected L amplitude: {max_amp_l}"
        );
        assert!(
            (0.95..=1.05).contains(&max_amp_r),
            "unexpected R amplitude: {max_amp_r}"
        );

        let window_secs = (end - skip) as f64 / f64::from(out_rate);
        let est_freq_l = rising_crossings_l as f64 / window_secs;
        let est_freq_r = rising_crossings_r as f64 / window_secs;
        assert!(
            (est_freq_l - freq).abs() < 15.0,
            "expected ~{freq} Hz on L, got {est_freq_l} Hz"
        );
        assert!(
            (est_freq_r - freq * 0.5).abs() < 15.0,
            "expected ~{} Hz on R, got {est_freq_r} Hz",
            freq * 0.5
        );
    }

    #[test]
    fn resampler_streaming_matches_single_shot_and_reset() {
        let in_frames = 2048;
        let mut in_lr = Vec::with_capacity(in_frames * 2);
        for i in 0..in_frames {
            let t = i as f64 / 44_100.0;
            let v = (2.0 * PI * 440.0 * t).sin() as f32;
            in_lr.push(v);
            in_lr.push(-v);
        }

        let mut single = SincResampler::new(44_100, 48_000, 16, 256).unwrap();
        let mut out_single = Vec::new();
        single.resample_stereo_into(&in_lr, &mut out_single);

        // Reset reproduces exact output.
        single.reset();
        let mut out_after_reset = Vec::new();
        single.resample_stereo_into(&in_lr, &mut out_after_reset);
        assert_eq!(out_single, out_after_reset);

        // Chunked streaming matches single-shot.
        let mut streamed = SincResampler::new(44_100, 48_000, 16, 256).unwrap();
        let mut chunk_out = Vec::new();
        let mut out_streamed = Vec::new();
        for chunk in in_lr.chunks(256 * 2) {
            streamed.resample_stereo_into(chunk, &mut chunk_out);
            out_streamed.extend_from_slice(&chunk_out);
        }
        assert_eq!(out_single.len(), out_streamed.len());
        for (i, (&a, &b)) in out_single.iter().zip(out_streamed.iter()).enumerate() {
            assert!(
                (a - b).abs() < 1e-6,
                "streaming mismatch at {i}: {a} vs {b}"
            );
        }
    }
}
