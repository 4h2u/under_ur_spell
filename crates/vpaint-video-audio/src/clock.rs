//! Sample-accurate atomic master clock for A/V synchronization.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};

/// Default audio sample rate used across the video engine.
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;

#[derive(Debug)]
struct ClockInner {
    sample_pos: AtomicI64,
    playing: AtomicBool,
    sample_rate: AtomicU32,
    generation: AtomicU64,
}

/// Thread-safe, drift-free sample-domain master clock.
#[derive(Debug, Clone)]
pub struct AudioMasterClock {
    inner: Arc<ClockInner>,
}

impl Default for AudioMasterClock {
    fn default() -> Self {
        Self::new(DEFAULT_SAMPLE_RATE)
    }
}

impl AudioMasterClock {
    /// Creates a paused clock starting at sample `0` with the given `sample_rate`.
    pub fn new(sample_rate: u32) -> Self {
        Self {
            inner: Arc::new(ClockInner {
                sample_pos: AtomicI64::new(0),
                playing: AtomicBool::new(false),
                sample_rate: AtomicU32::new(sample_rate.max(1)),
                generation: AtomicU64::new(0),
            }),
        }
    }

    /// Marks the transport as playing.
    #[inline]
    pub fn play(&self) {
        self.inner.playing.store(true, Ordering::Release);
    }

    /// Marks the transport as paused.
    #[inline]
    pub fn pause(&self) {
        self.inner.playing.store(false, Ordering::Release);
    }

    /// Returns whether playback is currently running.
    #[inline]
    pub fn is_playing(&self) -> bool {
        self.inner.playing.load(Ordering::Acquire)
    }

    /// Returns the clock's sample rate in Hz.
    #[inline]
    pub fn sample_rate(&self) -> u32 {
        self.inner.sample_rate.load(Ordering::Acquire)
    }

    /// Returns the current sample position.
    #[inline]
    pub fn current_samples(&self) -> i64 {
        self.inner.sample_pos.load(Ordering::Acquire)
    }

    /// Advances the sample counter atomically by `n` samples.
    #[inline]
    pub fn advance_samples(&self, n: i64) {
        self.inner.sample_pos.fetch_add(n, Ordering::AcqRel);
    }

    /// Seeks directly to sample `s` (clamped to `>= 0`) and bumps the seek generation.
    #[inline]
    pub fn seek_samples(&self, s: i64) {
        self.inner.sample_pos.store(s.max(0), Ordering::Release);
        self.inner.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Seeks using integer `i128` rational conversion from `ticks / timebase_hz` to samples.
    pub fn seek_ticks(&self, ticks: i64, timebase_hz: i64) {
        if timebase_hz <= 0 {
            return;
        }
        let sr = i64::from(self.sample_rate());
        let samples = mul_div_round_i128(ticks, sr, timebase_hz);
        self.seek_samples(samples);
    }

    /// Converts the current sample position into `timebase_hz` ticks using `i128` math.
    pub fn current_ticks(&self, timebase_hz: i64) -> i64 {
        if timebase_hz <= 0 {
            return 0;
        }
        let sr = i64::from(self.sample_rate());
        mul_div_round_i128(self.current_samples(), timebase_hz, sr)
    }

    /// Monotonic counter incremented on every seek discontinuity.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::Acquire)
    }
}

#[inline]
fn mul_div_round_i128(value: i64, mul: i64, div: i64) -> i64 {
    let num = i128::from(value) * i128::from(mul);
    let d = i128::from(div);
    let half = d / 2;
    let rounded = if num >= 0 {
        (num + half) / d
    } else {
        (num - half) / d
    };
    rounded.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_pause_advance_and_generation() {
        let clock = AudioMasterClock::new(DEFAULT_SAMPLE_RATE);
        assert_eq!(clock.sample_rate(), 48_000);
        assert!(!clock.is_playing());
        assert_eq!(clock.generation(), 0);
        assert_eq!(clock.current_samples(), 0);

        clock.play();
        assert!(clock.is_playing());
        clock.advance_samples(1024);
        assert_eq!(clock.current_samples(), 1024);
        assert_eq!(clock.generation(), 0);

        let clone = clock.clone();
        clone.seek_samples(48_000);
        assert_eq!(clock.current_samples(), 48_000);
        assert_eq!(clock.generation(), 1);

        clock.seek_samples(-500);
        assert_eq!(clock.current_samples(), 0);
        assert_eq!(clock.generation(), 2);

        clock.pause();
        assert!(!clock.is_playing());
    }

    #[test]
    fn drift_free_i128_tick_sample_conversion() {
        let clock = AudioMasterClock::new(48_000);
        let timebase = 90_000;

        // 10 hours at 48 kHz = 1,728,000,000 samples = 3,240,000,000 ticks exactly.
        let ten_hours_samples = 48_000i64 * 3600 * 10;
        clock.seek_samples(ten_hours_samples);
        assert_eq!(clock.current_ticks(timebase), 90_000i64 * 3600 * 10);

        // Round-trip at microsecond timebase with no drift.
        clock.seek_samples(1);
        let us = clock.current_ticks(1_000_000);
        assert_eq!(us, 21);
        clock.seek_ticks(us, 1_000_000);
        assert_eq!(clock.current_samples(), 1);

        // Non-positive timebase is safely ignored.
        let gen_before = clock.generation();
        clock.seek_ticks(100, 0);
        assert_eq!(clock.generation(), gen_before);
        assert_eq!(clock.current_ticks(0), 0);

        // Very large positions do not overflow intermediate product.
        let one_year_samples = 48_000i64 * 86_400 * 365;
        clock.seek_samples(one_year_samples);
        assert_eq!(
            clock.current_ticks(1_000_000_000),
            86_400i64 * 365 * 1_000_000_000
        );
    }
}
