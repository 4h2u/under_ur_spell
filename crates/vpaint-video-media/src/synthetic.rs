//! Deterministic synthetic media decoder and RGBA-to-NV12 BT.709 conversion helpers.
//!
//! Enables full NLE playback, GOP caching, audio sync, and GPU YUV-to-RGB testing
//! with zero external codec libraries.

use std::f64::consts::TAU;

use crate::decoder::{MediaDecoder, MediaError, MediaProbeInfo};
use crate::format::{
    ColorRange, ColorSpace, CpuPlane, DecodedFrame, FramePayload, PixelFormat, VideoFrameMeta,
};
use crate::vulkan_surface::HwInteropKind;

/// Default tick resolution (microseconds per second) used by [`SyntheticMediaDecoder`].
pub const DEFAULT_TIMEBASE_TICKS_PER_SEC: i64 = 1_000_000;

/// Built-in procedural video scenes for [`SyntheticMediaDecoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SyntheticScene {
    /// Twilight alpine sky gradient, parallax mountain ridges, drifting mist, and glowing sun.
    ScenicMountain,
    /// Warm sunset sky, distant silhouette, and reflective lake water with animated shimmer ripples.
    LakeBroll,
    /// Smoothly scrolling aerial terrain contour bands, river ribbon, and atmospheric haze.
    DroneFlight,
    /// Crisp 8-bar color chart with animated timecode sweep bar for colorimetry verification.
    ColorBars,
}

/// Deterministic software decoder emitting procedural RGBA8 / NV12 frames and stereo audio.
#[derive(Clone, Debug)]
pub struct SyntheticMediaDecoder {
    scene: SyntheticScene,
    info: MediaProbeInfo,
    timebase_ticks_per_sec: i64,
    cursor_pts_ticks: i64,
    frame_index: u64,
    gop_size: u32,
}

impl SyntheticMediaDecoder {
    /// Creates a new synthetic decoder using [`DEFAULT_TIMEBASE_TICKS_PER_SEC`].
    #[must_use]
    pub fn new(
        scene: SyntheticScene,
        width: u32,
        height: u32,
        duration_ticks: i64,
        fps_num: u32,
        fps_den: u32,
    ) -> Self {
        let info = MediaProbeInfo {
            width,
            height,
            duration_ticks: duration_ticks.max(0),
            fps_num: fps_num.max(1),
            fps_den: fps_den.max(1),
            sample_rate: 48_000,
            channels: 2,
            pixel_format: PixelFormat::Rgba8,
            color_space: ColorSpace::Rec709,
            codec_name: format!("synthetic-{scene:?}").to_ascii_lowercase(),
            hw_accel: HwInteropKind::CpuFallback,
        };
        Self {
            scene,
            info,
            timebase_ticks_per_sec: DEFAULT_TIMEBASE_TICKS_PER_SEC,
            cursor_pts_ticks: 0,
            frame_index: 0,
            gop_size: 30,
        }
    }

    /// Overrides the audio stream format (`sample_rate` in Hz and interleaved `channels`).
    #[must_use]
    pub fn with_audio(mut self, sample_rate: u32, channels: u16) -> Self {
        self.info.sample_rate = sample_rate.max(1);
        self.info.channels = channels.max(1);
        self
    }

    /// Overrides the GOP keyframe interval in frames.
    #[must_use]
    pub fn with_gop_size(mut self, gop_size: u32) -> Self {
        self.gop_size = gop_size.max(1);
        self
    }

    /// Overrides the timebase ticks-per-second conversion factor.
    #[must_use]
    pub fn with_timebase(mut self, ticks_per_sec: i64) -> Self {
        self.timebase_ticks_per_sec = ticks_per_sec.max(1);
        self
    }

    /// Returns the selected procedural scene.
    #[must_use]
    pub fn scene(&self) -> SyntheticScene {
        self.scene
    }

    /// Nominal duration of a single frame in ticks.
    #[must_use]
    pub fn frame_duration_ticks(&self) -> i64 {
        let num = self
            .timebase_ticks_per_sec
            .saturating_mul(i64::from(self.info.fps_den));
        (num / i64::from(self.info.fps_num)).max(1)
    }

    /// Renders a deterministic gamma-encoded RGBA8 frame at `pts_ticks`.
    #[must_use]
    pub fn render_rgba8(&self, pts_ticks: i64) -> Vec<u8> {
        let w = self.info.width;
        let h = self.info.height;
        let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
        let t = pts_ticks as f64 / self.timebase_ticks_per_sec as f64;
        let inv_w = if w > 1 { 1.0 / (w as f64 - 1.0) } else { 0.0 };
        let inv_h = if h > 1 { 1.0 / (h as f64 - 1.0) } else { 0.0 };

        for y in 0..h {
            let v = y as f64 * inv_h;
            for x in 0..w {
                let u = x as f64 * inv_w;
                let [r, g, b] = match self.scene {
                    SyntheticScene::ScenicMountain => sample_mountain(u, v, t),
                    SyntheticScene::LakeBroll => sample_lake(u, v, t),
                    SyntheticScene::DroneFlight => sample_drone(u, v, t),
                    SyntheticScene::ColorBars => sample_color_bars(u, v, t),
                };
                let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
                out[idx] = to_u8(r);
                out[idx + 1] = to_u8(g);
                out[idx + 2] = to_u8(b);
                out[idx + 3] = 255;
            }
        }
        out
    }

    /// Decodes a deterministic NV12 (BT.709 limited-range) frame at `pts_ticks`.
    pub fn decode_nv12_frame(&self, pts_ticks: i64) -> Result<DecodedFrame, MediaError> {
        if self.info.width == 0 || self.info.height == 0 {
            return Err(MediaError::InvalidDimensions {
                width: self.info.width,
                height: self.info.height,
            });
        }
        let rgba = self.render_rgba8(pts_ticks);
        let planes = rgba_to_nv12_bt709(&rgba, self.info.width, self.info.height);
        let frame_dur = self.frame_duration_ticks();
        let approx_idx = if pts_ticks >= 0 {
            (pts_ticks / frame_dur) as u64
        } else {
            0
        };
        Ok(DecodedFrame {
            meta: VideoFrameMeta {
                width: self.info.width,
                height: self.info.height,
                pts_ticks,
                duration_ticks: frame_dur,
                format: PixelFormat::Nv12,
                color_space: ColorSpace::Rec709,
                color_range: ColorRange::Limited,
                keyframe: approx_idx.is_multiple_of(u64::from(self.gop_size)),
            },
            payload: FramePayload::CpuPlanes(planes),
        })
    }
}

impl MediaDecoder for SyntheticMediaDecoder {
    fn probe(&self) -> Result<MediaProbeInfo, MediaError> {
        Ok(self.info.clone())
    }

    fn seek(&mut self, pts_ticks: i64) -> Result<(), MediaError> {
        if pts_ticks < 0 || pts_ticks > self.info.duration_ticks {
            return Err(MediaError::SeekOutOfRange {
                pts_ticks,
                duration_ticks: self.info.duration_ticks,
            });
        }
        self.cursor_pts_ticks = pts_ticks;
        let frame_dur = self.frame_duration_ticks();
        self.frame_index = (pts_ticks / frame_dur) as u64;
        Ok(())
    }

    fn decode_next_video(&mut self) -> Result<Option<DecodedFrame>, MediaError> {
        if self.info.width == 0 || self.info.height == 0 {
            return Err(MediaError::InvalidDimensions {
                width: self.info.width,
                height: self.info.height,
            });
        }
        if self.cursor_pts_ticks >= self.info.duration_ticks {
            return Ok(None);
        }

        let pts = self.cursor_pts_ticks;
        let dur = self.frame_duration_ticks();
        let rgba = self.render_rgba8(pts);
        let keyframe = self.frame_index.is_multiple_of(u64::from(self.gop_size));

        self.cursor_pts_ticks = self.cursor_pts_ticks.saturating_add(dur);
        self.frame_index = self.frame_index.saturating_add(1);

        let plane = CpuPlane {
            data: rgba,
            stride: self.info.width * 4,
            width: self.info.width,
            height: self.info.height,
        };
        Ok(Some(DecodedFrame {
            meta: VideoFrameMeta {
                width: self.info.width,
                height: self.info.height,
                pts_ticks: pts,
                duration_ticks: dur,
                format: PixelFormat::Rgba8,
                color_space: ColorSpace::Rec709,
                color_range: ColorRange::Full,
                keyframe,
            },
            payload: FramePayload::CpuPlanes(vec![plane]),
        }))
    }

    fn decode_audio_samples(
        &mut self,
        start_ticks: i64,
        frame_count: usize,
    ) -> Result<Vec<f32>, MediaError> {
        let channels = usize::from(self.info.channels);
        let mut samples = Vec::with_capacity(frame_count * channels);
        let sr = f64::from(self.info.sample_rate);
        let start_sec = start_ticks as f64 / self.timebase_ticks_per_sec as f64;

        let (base_hz, fifth_hz) = match self.scene {
            SyntheticScene::ScenicMountain => (220.0, 329.63),
            SyntheticScene::LakeBroll => (196.0, 293.66),
            SyntheticScene::DroneFlight => (174.61, 261.63),
            SyntheticScene::ColorBars => (440.0, 880.0),
        };

        for i in 0..frame_count {
            let t = start_sec + i as f64 / sr;
            let env = 0.5 + 0.5 * (t * 0.6).sin();
            let left = (0.18 * (TAU * base_hz * t).sin() + 0.08 * env * (TAU * fifth_hz * t).sin())
                .clamp(-1.0, 1.0) as f32;
            let right = (0.18 * (TAU * (base_hz * 1.002) * t).sin()
                + 0.08 * env * (TAU * (fifth_hz * 0.999) * t).sin())
            .clamp(-1.0, 1.0) as f32;
            for ch in 0..channels {
                samples.push(if ch % 2 == 0 { left } else { right });
            }
        }
        Ok(samples)
    }

    fn preferred_interop(&self) -> HwInteropKind {
        HwInteropKind::CpuFallback
    }
}

/// Converts packed RGBA8 (sRGB/Rec.709 gamma-encoded) into NV12 planes using
/// exact ITU-R BT.709 limited-range matrices (`Y in [16, 235]`, `Cb/Cr in [16, 240]`).
///
/// Returns `[y_plane, uv_plane]`, where `uv_plane` interleaves `[Cb, Cr]` samples
/// averaged across each 2x2 pixel block (clamping at borders for odd dimensions).
///
/// # Panics
///
/// Panics if `rgba.len() < (width as usize) * (height as usize) * 4`.
#[must_use]
pub fn rgba_to_nv12_bt709(rgba: &[u8], width: u32, height: u32) -> Vec<CpuPlane> {
    let w = width as usize;
    let h = height as usize;
    assert!(
        rgba.len() >= w * h * 4,
        "rgba buffer too small: need {} bytes, got {}",
        w * h * 4,
        rgba.len()
    );

    const KR: f64 = 0.2126;
    const KG: f64 = 0.7152;
    const KB: f64 = 0.0722;

    let mut y_data = vec![0u8; w * h];
    for py in 0..h {
        for px in 0..w {
            let idx = (py * w + px) * 4;
            let r = f64::from(rgba[idx]) / 255.0;
            let g = f64::from(rgba[idx + 1]) / 255.0;
            let b = f64::from(rgba[idx + 2]) / 255.0;
            let y_norm = KR * r + KG * g + KB * b;
            y_data[py * w + px] = (16.0 + 219.0 * y_norm).round().clamp(0.0, 255.0) as u8;
        }
    }

    let uv_w = width.div_ceil(2) as usize;
    let uv_h = height.div_ceil(2) as usize;
    let mut uv_data = vec![0u8; uv_w * 2 * uv_h];

    for cy in 0..uv_h {
        for cx in 0..uv_w {
            let mut r_sum = 0.0;
            let mut g_sum = 0.0;
            let mut b_sum = 0.0;
            let mut count = 0.0;
            for dy in 0..2 {
                let py = (cy * 2 + dy).min(h.saturating_sub(1));
                for dx in 0..2 {
                    let px = (cx * 2 + dx).min(w.saturating_sub(1));
                    let idx = (py * w + px) * 4;
                    r_sum += f64::from(rgba[idx]) / 255.0;
                    g_sum += f64::from(rgba[idx + 1]) / 255.0;
                    b_sum += f64::from(rgba[idx + 2]) / 255.0;
                    count += 1.0;
                }
            }
            let r = r_sum / count;
            let g = g_sum / count;
            let b = b_sum / count;
            let y_norm = KR * r + KG * g + KB * b;
            let cb_norm = 0.5 * (b - y_norm) / (1.0 - KB);
            let cr_norm = 0.5 * (r - y_norm) / (1.0 - KR);

            let out_idx = (cy * uv_w + cx) * 2;
            uv_data[out_idx] = (128.0 + 224.0 * cb_norm).round().clamp(0.0, 255.0) as u8;
            uv_data[out_idx + 1] = (128.0 + 224.0 * cr_norm).round().clamp(0.0, 255.0) as u8;
        }
    }

    vec![
        CpuPlane {
            data: y_data,
            stride: width,
            width,
            height,
        },
        CpuPlane {
            data: uv_data,
            stride: (uv_w * 2) as u32,
            width: uv_w as u32,
            height: uv_h as u32,
        },
    ]
}

#[inline]
fn to_u8(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

#[inline]
fn lerp_rgb(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

fn mountain_ridge_height(u: f64, phase: f64, base: f64, amp: f64) -> f64 {
    let h1 = (u * 5.2 + phase).sin() * 0.55;
    let h2 = (u * 13.7 - phase * 0.6 + 1.1).sin() * 0.28;
    let h3 = (u * 29.3 + phase * 1.4).cos() * 0.12;
    let peak = (u * 2.1 + phase * 0.2).sin().abs() * 0.35;
    base - amp * (h1 + h2 + h3 + peak)
}

fn sample_mountain(u: f64, v: f64, t: f64) -> [f64; 3] {
    // Twilight alpine sky gradient + sun glow
    let sky_top = [0.09, 0.16, 0.34];
    let sky_mid = [0.36, 0.45, 0.68];
    let sky_horizon = [0.94, 0.66, 0.44];
    let mut color = if v < 0.45 {
        lerp_rgb(sky_top, sky_mid, v / 0.45)
    } else {
        lerp_rgb(sky_mid, sky_horizon, (v - 0.45) / 0.35)
    };

    // Animated sun disk near horizon
    let sun_x = 0.72 + 0.06 * (t * 0.25).sin();
    let sun_y = 0.30 + 0.02 * (t * 0.35).cos();
    let dx = (u - sun_x) * 1.6;
    let dy = v - sun_y;
    let dist = (dx * dx + dy * dy).sqrt();
    let glow = (-dist * 6.5).exp() * 0.55;
    color = [
        (color[0] + glow * 1.0).min(1.0),
        (color[1] + glow * 0.85).min(1.0),
        (color[2] + glow * 0.55).min(1.0),
    ];
    if dist < 0.055 {
        color = lerp_rgb(color, [1.0, 0.96, 0.82], 1.0 - dist / 0.055);
    }

    // Far snow-capped ridge
    let far_y = mountain_ridge_height(u, t * 0.08, 0.56, 0.14);
    if v >= far_y {
        let depth = ((v - far_y) / 0.25).clamp(0.0, 1.0);
        let snow_line = 0.05 + 0.02 * (u * 18.0 + t * 0.08).sin();
        let rock = lerp_rgb([0.28, 0.34, 0.49], [0.16, 0.21, 0.34], depth);
        color = if v - far_y < snow_line {
            lerp_rgb([0.92, 0.93, 0.98], rock, (v - far_y) / snow_line)
        } else {
            rock
        };
    }

    // Near pine ridge
    let near_y = mountain_ridge_height(u, t * 0.22 + 2.4, 0.72, 0.11);
    if v >= near_y {
        let depth = ((v - near_y) / 0.28).clamp(0.0, 1.0);
        color = lerp_rgb([0.11, 0.18, 0.20], [0.04, 0.08, 0.10], depth);
    }

    // Subtle mist band
    let mist = (-(v - near_y).abs() * 24.0).exp() * 0.22;
    lerp_rgb(color, [0.78, 0.80, 0.88], mist)
}

fn sample_lake(u: f64, v: f64, t: f64) -> [f64; 3] {
    let horizon = 0.52;
    if v <= horizon {
        let sky_v = v / horizon;
        let mut sky = lerp_rgb([0.14, 0.24, 0.48], [0.98, 0.62, 0.36], sky_v);
        let sun_x = 0.50 + 0.08 * (t * 0.3).sin();
        let d = ((u - sun_x).powi(2) * 2.2 + (sky_v - 0.86).powi(2)).sqrt();
        let glow = (-d * 5.0).exp() * 0.6;
        sky = [
            (sky[0] + glow).min(1.0),
            (sky[1] + glow * 0.78).min(1.0),
            (sky[2] + glow * 0.45).min(1.0),
        ];
        let ridge = 0.92 - 0.14 * ((u * 6.0 + t * 0.05).sin().abs() + 0.3 * (u * 15.0).cos());
        if sky_v > ridge {
            return [0.10, 0.13, 0.22];
        }
        return sky;
    }

    // Reflective water with animated ripples
    let water_v = (v - horizon) / (1.0 - horizon);
    let ripple = ((water_v * 48.0 - t * 3.8).sin() * 0.5 + (u * 26.0 + t * 1.9).cos() * 0.5)
        * (0.008 + 0.025 * water_v);
    let ref_v = (1.0 - water_v + ripple * 2.5).clamp(0.0, 1.0);
    let ref_u = (u + ripple).clamp(0.0, 1.0);
    let reflected = sample_lake(ref_u, ref_v * horizon, t);

    let deep_water = [0.04, 0.12, 0.22];
    let mut color = lerp_rgb(reflected, deep_water, 0.22 + 0.35 * water_v);

    // Sun shimmer path on the water
    let sun_x = 0.50 + 0.08 * (t * 0.3).sin();
    let band = (-((u - sun_x) * (10.0 - 4.0 * water_v)).powi(2)).exp();
    let sparkle = (0.5 + 0.5 * (u * 90.0 + water_v * 140.0 - t * 7.5).sin()).powi(3);
    let shimmer = band * sparkle * (1.0 - 0.4 * water_v) * 0.65;
    color = [
        (color[0] + shimmer * 1.0).min(1.0),
        (color[1] + shimmer * 0.85).min(1.0),
        (color[2] + shimmer * 0.55).min(1.0),
    ];
    color
}

fn sample_drone(u: f64, v: f64, t: f64) -> [f64; 3] {
    let sx = u * 3.0 + t * 0.28;
    let sy = v * 3.0 + t * 0.18;
    let elev = 0.5
        + 0.28 * (sx * 1.7 + (sy * 1.1).sin()).sin()
        + 0.16 * (sy * 2.9 - sx * 0.8).cos()
        + 0.08 * (sx * 5.1 + sy * 4.3).sin();

    // River ribbon cutting across terrain
    let river_center = 1.5 + 0.55 * (sx * 0.85).sin();
    let dist_river = (sy - river_center).abs();
    let mut color = if dist_river < 0.12 {
        lerp_rgb([0.12, 0.42, 0.64], [0.22, 0.56, 0.72], dist_river / 0.12)
    } else if elev < 0.42 {
        lerp_rgb([0.14, 0.32, 0.18], [0.24, 0.46, 0.22], elev / 0.42)
    } else if elev < 0.70 {
        lerp_rgb([0.24, 0.46, 0.22], [0.54, 0.50, 0.34], (elev - 0.42) / 0.28)
    } else {
        lerp_rgb([0.54, 0.50, 0.34], [0.82, 0.84, 0.86], (elev - 0.70) / 0.30)
    };

    // Soft atmospheric horizon haze at top of frame
    let haze = (1.0 - v).powi(3) * 0.35;
    color = lerp_rgb(color, [0.76, 0.84, 0.94], haze);
    color
}

fn sample_color_bars(u: f64, v: f64, t: f64) -> [f64; 3] {
    const BARS: [[f64; 3]; 8] = [
        [1.0, 1.0, 1.0], // White
        [1.0, 1.0, 0.0], // Yellow
        [0.0, 1.0, 1.0], // Cyan
        [0.0, 1.0, 0.0], // Green
        [1.0, 0.0, 1.0], // Magenta
        [1.0, 0.0, 0.0], // Red
        [0.0, 0.0, 1.0], // Blue
        [0.0, 0.0, 0.0], // Black
    ];
    let idx = ((u * 8.0).floor() as usize).min(7);
    if v > 0.86 {
        // Animated timecode indicator bar along the bottom
        let marker = (t * 0.35).rem_euclid(1.0);
        if (u - marker).abs() < 0.03 {
            return [1.0, 1.0, 1.0];
        }
        return [u, u, u];
    }
    BARS[idx]
}
