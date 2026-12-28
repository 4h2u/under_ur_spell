//! Exact integer/rational timeline timebase (90 kHz MPEG-compatible ticks).

use std::fmt;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

use serde::{Deserialize, Serialize};

/// Timeline tick resolution in Hz (90 kHz, evenly divisible by 24, 25, 30, 50, 60 fps).
pub const TIMEBASE_HZ: i64 = 90_000;

/// Integer timestamp or duration measured in [`TIMEBASE_HZ`] ticks.
///
/// Never uses floating-point representation for timeline timestamps.
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Ticks(pub i64);

impl Ticks {
    /// Zero ticks.
    pub const ZERO: Self = Self(0);

    /// Converts whole seconds to ticks.
    #[inline]
    pub const fn from_seconds(seconds: i64) -> Self {
        Self(seconds.saturating_mul(TIMEBASE_HZ))
    }

    /// Converts milliseconds to ticks using exact integer rounding.
    #[inline]
    pub const fn from_millis(ms: i64) -> Self {
        let numer = (ms as i128) * (TIMEBASE_HZ as i128);
        Self(div_round_i128(numer, 1_000) as i64)
    }

    /// Converts ticks to floating-point seconds for display only.
    #[inline]
    pub fn as_seconds_f64(self) -> f64 {
        self.0 as f64 / TIMEBASE_HZ as f64
    }

    /// Checked addition.
    #[inline]
    pub const fn checked_add(self, rhs: Self) -> Option<Self> {
        match self.0.checked_add(rhs.0) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// Checked subtraction.
    #[inline]
    pub const fn checked_sub(self, rhs: Self) -> Option<Self> {
        match self.0.checked_sub(rhs.0) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// Saturating addition.
    #[inline]
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    /// Saturating subtraction.
    #[inline]
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }

    /// Returns `true` if strictly less than zero.
    #[inline]
    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    /// Returns `true` if equal to zero.
    #[inline]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// Returns the absolute value (saturating on `i64::MIN`).
    #[inline]
    pub const fn abs(self) -> Self {
        Self(self.0.saturating_abs())
    }
}

impl Add for Ticks {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0 + rhs.0)
    }
}

impl AddAssign for Ticks {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.0 += rhs.0;
    }
}

impl Sub for Ticks {
    type Output = Self;

    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        Self(self.0 - rhs.0)
    }
}

impl SubAssign for Ticks {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.0 -= rhs.0;
    }
}

impl Neg for Ticks {
    type Output = Self;

    #[inline]
    fn neg(self) -> Self::Output {
        Self(-self.0)
    }
}

impl fmt::Display for Ticks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}t", self.0)
    }
}

/// Half-open timeline range `[start, start + duration)`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: Ticks,
    pub duration: Ticks,
}

impl TimeRange {
    /// Creates a new time range from start tick and duration.
    #[inline]
    pub const fn new(start: Ticks, duration: Ticks) -> Self {
        Self { start, duration }
    }

    /// Creates a time range from `[start, end)`.
    #[inline]
    pub const fn from_start_end(start: Ticks, end: Ticks) -> Self {
        Self {
            start,
            duration: end.saturating_sub(start),
        }
    }

    /// Returns the exclusive end tick (`start + duration`).
    #[inline]
    pub const fn end(self) -> Ticks {
        self.start.saturating_add(self.duration)
    }

    /// Returns `true` if `duration <= 0`.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.duration.0 <= 0
    }

    /// Returns `true` if `tick` lies inside `[start, end)`.
    #[inline]
    pub fn contains(self, tick: Ticks) -> bool {
        !self.is_empty() && tick >= self.start && tick < self.end()
    }

    /// Returns `true` if `self` and `other` share any non-empty span.
    #[inline]
    pub fn overlaps(self, other: Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.start < other.end()
            && other.start < self.end()
    }

    /// Returns the smallest range covering both `self` and `other`.
    #[inline]
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let start = self.start.min(other.start);
        let end = self.end().max(other.end());
        Self::from_start_end(start, end)
    }

    /// Returns the overlapping range between `self` and `other`, if non-empty.
    #[inline]
    pub fn intersect(self, other: Self) -> Option<Self> {
        if !self.overlaps(other) {
            return None;
        }
        let start = self.start.max(other.start);
        let end = self.end().min(other.end());
        Some(Self::from_start_end(start, end))
    }
}

/// Rational frame rate (`num / den` frames per second).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RationalFps {
    pub num: u32,
    pub den: u32,
}

impl Default for RationalFps {
    fn default() -> Self {
        Self::FPS_30
    }
}

impl fmt::Display for RationalFps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            write!(f, "{} fps", self.num)
        } else {
            write!(f, "{:.3} fps ({}/{})", self.as_f64(), self.num, self.den)
        }
    }
}

impl RationalFps {
    /// 23.976 fps (`24000 / 1001`).
    pub const FPS_23_976: Self = Self {
        num: 24_000,
        den: 1_001,
    };
    /// 24 fps (`24 / 1`).
    pub const FPS_24: Self = Self { num: 24, den: 1 };
    /// 25 fps (`25 / 1`).
    pub const FPS_25: Self = Self { num: 25, den: 1 };
    /// 29.97 fps (`30000 / 1001`).
    pub const FPS_29_97: Self = Self {
        num: 30_000,
        den: 1_001,
    };
    /// 30 fps (`30 / 1`).
    pub const FPS_30: Self = Self { num: 30, den: 1 };
    /// 60 fps (`60 / 1`).
    pub const FPS_60: Self = Self { num: 60, den: 1 };

    /// Returns `true` when both numerator and denominator are positive.
    #[inline]
    pub const fn is_valid(self) -> bool {
        self.num > 0 && self.den > 0
    }

    /// Returns the approximate floating-point frame rate for display only.
    #[inline]
    pub fn as_f64(self) -> f64 {
        if self.den == 0 {
            0.0
        } else {
            self.num as f64 / self.den as f64
        }
    }

    /// Converts a frame index to exact rounded [`Ticks`] using `i128` intermediates.
    #[inline]
    pub fn frame_to_ticks(self, frame: i64) -> Ticks {
        if !self.is_valid() {
            return Ticks::ZERO;
        }
        let numer = (frame as i128) * (TIMEBASE_HZ as i128) * (self.den as i128);
        let denom = self.num as i128;
        Ticks(div_round_i128(numer, denom) as i64)
    }

    /// Converts [`Ticks`] to the nearest frame index using `i128` intermediates.
    #[inline]
    pub fn ticks_to_frame(self, ticks: Ticks) -> i64 {
        if !self.is_valid() {
            return 0;
        }
        let numer = (ticks.0 as i128) * (self.num as i128);
        let denom = (TIMEBASE_HZ as i128) * (self.den as i128);
        div_round_i128(numer, denom) as i64
    }

    /// Converts [`Ticks`] to audio samples at `sample_rate` Hz using `i128` intermediates.
    #[inline]
    pub fn ticks_to_samples(ticks: Ticks, sample_rate: u32) -> i64 {
        if sample_rate == 0 {
            return 0;
        }
        let numer = (ticks.0 as i128) * (sample_rate as i128);
        div_round_i128(numer, TIMEBASE_HZ as i128) as i64
    }

    /// Converts audio samples at `sample_rate` Hz to [`Ticks`] using `i128` intermediates.
    #[inline]
    pub fn samples_to_ticks(samples: i64, sample_rate: u32) -> Ticks {
        if sample_rate == 0 {
            return Ticks::ZERO;
        }
        let numer = (samples as i128) * (TIMEBASE_HZ as i128);
        Ticks(div_round_i128(numer, sample_rate as i128) as i64)
    }

    /// Formats `ticks` as non-drop-frame SMPTE-style timecode (`HH:MM:SS:FF`).
    pub fn format_timecode(self, ticks: Ticks) -> String {
        let frames = self.ticks_to_frame(ticks);
        let neg = frames < 0;
        let abs_frames = frames.unsigned_abs();
        let fps_base = if self.is_valid() {
            div_round_i128(self.num as i128, self.den as i128).max(1) as u64
        } else {
            1
        };

        let ff = abs_frames % fps_base;
        let total_seconds = abs_frames / fps_base;
        let ss = total_seconds % 60;
        let total_minutes = total_seconds / 60;
        let mm = total_minutes % 60;
        let hh = total_minutes / 60;

        if neg {
            format!("-{hh:02}:{mm:02}:{ss:02}:{ff:02}")
        } else {
            format!("{hh:02}:{mm:02}:{ss:02}:{ff:02}")
        }
    }
}

/// Converts [`Ticks`] to audio samples at `sample_rate` Hz using `i128` intermediates.
#[inline]
pub fn ticks_to_samples(ticks: Ticks, sample_rate: u32) -> i64 {
    RationalFps::ticks_to_samples(ticks, sample_rate)
}

/// Converts audio samples at `sample_rate` Hz to [`Ticks`] using `i128` intermediates.
#[inline]
pub fn samples_to_ticks(samples: i64, sample_rate: u32) -> Ticks {
    RationalFps::samples_to_ticks(samples, sample_rate)
}

/// Integer division with symmetric round-half-away-from-zero (`denom > 0`).
#[inline]
const fn div_round_i128(numer: i128, denom: i128) -> i128 {
    debug_assert!(denom > 0);
    if numer >= 0 {
        (numer + denom / 2) / denom
    } else {
        -((-numer + denom / 2) / denom)
    }
}
