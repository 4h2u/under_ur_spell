//! Allocation-free interleaved stereo timeline mixer with fades and soft limiting.

/// Borrowed reference to an interleaved stereo audio clip on a timeline track.
#[derive(Debug, Clone, Copy)]
pub struct AudioClipRef<'a> {
    pub track_index: usize,
    pub start_sample: i64,
    pub duration_samples: i64,
    pub source_in_sample: i64,
    pub gain: f32,
    pub fade_in_samples: i64,
    pub fade_out_samples: i64,
    /// Interleaved `[L, R, L, R, ...]` samples in `[-1.0, 1.0]` nominal range.
    pub samples_lr: &'a [f32],
}

/// Per-track mixing controls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioTrackState {
    pub muted: bool,
    pub solo: bool,
    pub gain: f32,
}

impl Default for AudioTrackState {
    fn default() -> Self {
        Self {
            muted: false,
            solo: false,
            gain: 1.0,
        }
    }
}

/// Mixes all active clips overlapping `[window_start_sample, window_start_sample + frames)`
/// directly into `out_lr` with zero heap allocations.
pub fn mix_interleaved_stereo(
    tracks: &[AudioTrackState],
    clips: &[AudioClipRef<'_>],
    window_start_sample: i64,
    out_lr: &mut [f32],
    master_gain: f32,
) {
    out_lr.fill(0.0);

    let frames = out_lr.len() / 2;
    if frames == 0 {
        return;
    }
    let window_end = window_start_sample.saturating_add(frames as i64);
    let any_solo = tracks.iter().any(|t| t.solo);

    for clip in clips {
        let Some(track) = tracks.get(clip.track_index) else {
            continue;
        };
        if any_solo && !track.solo {
            continue;
        }
        if track.muted || clip.duration_samples <= 0 {
            continue;
        }

        let clip_end = clip.start_sample.saturating_add(clip.duration_samples);
        let overlap_start = window_start_sample.max(clip.start_sample);
        let overlap_end = window_end.min(clip_end);
        if overlap_start >= overlap_end {
            continue;
        }

        let base_gain = clip.gain * track.gain;
        let start_frame = (overlap_start - window_start_sample) as usize;
        let end_frame = (overlap_end - window_start_sample) as usize;

        for frame_idx in start_frame..end_frame {
            let timeline_pos = window_start_sample + frame_idx as i64;
            let clip_offset = timeline_pos - clip.start_sample;
            let src_frame = clip.source_in_sample.saturating_add(clip_offset);
            if src_frame < 0 {
                continue;
            }
            let Some(src_idx) = usize::try_from(src_frame)
                .ok()
                .and_then(|f| f.checked_mul(2))
            else {
                continue;
            };
            if src_idx + 1 >= clip.samples_lr.len() {
                break;
            }

            let mut env = 1.0_f32;
            if clip.fade_in_samples > 0 && clip_offset < clip.fade_in_samples {
                env *= (clip_offset as f32) / (clip.fade_in_samples as f32);
            }
            if clip.fade_out_samples > 0 {
                let remaining = clip.duration_samples - 1 - clip_offset;
                if remaining < clip.fade_out_samples {
                    env *= (remaining.max(0) as f32) / (clip.fade_out_samples as f32);
                }
            }

            let g = base_gain * env;
            let dst = frame_idx * 2;
            out_lr[dst] += clip.samples_lr[src_idx] * g;
            out_lr[dst + 1] += clip.samples_lr[src_idx + 1] * g;
        }
    }

    for sample in &mut out_lr[..frames * 2] {
        *sample = soft_limit(*sample * master_gain);
    }
}

/// C1-continuous soft limiter: exact unity gain up to `0.9`, smooth `tanh` knee to `1.0`.
#[inline]
fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    const KNEE: f32 = 0.9;
    const HEADROOM: f32 = 1.0 - KNEE;
    let abs = x.abs();
    if abs <= KNEE {
        x
    } else {
        let compressed = KNEE + HEADROOM * ((abs - KNEE) / HEADROOM).tanh();
        compressed.copysign(x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn honors_mute_solo_and_track_gain() {
        let tracks = [
            AudioTrackState {
                muted: false,
                solo: false,
                gain: 0.5,
            },
            AudioTrackState {
                muted: true,
                solo: false,
                gain: 1.0,
            },
            AudioTrackState {
                muted: false,
                solo: true,
                gain: 0.8,
            },
        ];
        let src0 = [0.4f32; 8];
        let src1 = [0.6f32; 8];
        let src2 = [0.5f32; 8];
        let clips = [
            AudioClipRef {
                track_index: 0,
                start_sample: 0,
                duration_samples: 4,
                source_in_sample: 0,
                gain: 1.0,
                fade_in_samples: 0,
                fade_out_samples: 0,
                samples_lr: &src0,
            },
            AudioClipRef {
                track_index: 1,
                start_sample: 0,
                duration_samples: 4,
                source_in_sample: 0,
                gain: 1.0,
                fade_in_samples: 0,
                fade_out_samples: 0,
                samples_lr: &src1,
            },
            AudioClipRef {
                track_index: 2,
                start_sample: 0,
                duration_samples: 4,
                source_in_sample: 0,
                gain: 1.0,
                fade_in_samples: 0,
                fade_out_samples: 0,
                samples_lr: &src2,
            },
        ];

        // With track 2 soloed, only track 2 plays: 0.5 * 0.8 = 0.4.
        let mut out = [99.0f32; 8];
        mix_interleaved_stereo(&tracks, &clips, 0, &mut out, 1.0);
        for &s in &out {
            assert!((s - 0.4).abs() < 1e-6);
        }

        // Without solo, track 0 plays (0.4 * 0.5 = 0.2), track 1 is muted, track 2 plays (0.4).
        let mut no_solo = tracks;
        no_solo[2].solo = false;
        mix_interleaved_stereo(&no_solo, &clips, 0, &mut out, 1.0);
        for &s in &out {
            assert!((s - 0.6).abs() < 1e-6);
        }
    }

    #[test]
    fn applies_linear_fades_and_soft_limiter() {
        let tracks = [AudioTrackState::default()];
        let src = [1.0f32; 16]; // 8 stereo frames
        let clips = [AudioClipRef {
            track_index: 0,
            start_sample: 0,
            duration_samples: 8,
            source_in_sample: 0,
            gain: 1.0,
            fade_in_samples: 4,
            fade_out_samples: 4,
            samples_lr: &src,
        }];

        let mut out = [0.0f32; 16];
        mix_interleaved_stereo(&tracks, &clips, 0, &mut out, 1.0);
        assert_eq!(out[0], 0.0); // frame 0 fade-in start
        assert!((out[4] - 0.5).abs() < 1e-6); // frame 2 halfway fade-in
        assert!((out[8] - 0.75).abs() < 1e-6); // frame 4 fade-out rem=3/4
        assert_eq!(out[14], 0.0); // frame 7 fade-out end

        // Moderate overload stays strictly between the knee (0.9) and ceiling (1.0).
        mix_interleaved_stereo(&tracks, &clips, 0, &mut out, 1.5);
        assert!(out[8] > 0.9 && out[8] < 1.0);

        // Extreme gain is smoothly bounded within [-1.0, 1.0] (f32 tanh saturates at 1.0).
        mix_interleaved_stereo(&tracks, &clips, 0, &mut out, 10.0);
        for &s in &out {
            assert!((-1.0..=1.0).contains(&s));
        }
        assert!(out[8] > 0.9);
    }

    #[test]
    fn handles_window_offset_and_source_in() {
        let tracks = [AudioTrackState::default()];
        let src = [0.1, -0.1, 0.2, -0.2, 0.3, -0.3, 0.4, -0.4];
        let clips = [AudioClipRef {
            track_index: 0,
            start_sample: 10,
            duration_samples: 2,
            source_in_sample: 2, // starts at frame 2 -> (0.3, -0.3)
            gain: 1.0,
            fade_in_samples: 0,
            fade_out_samples: 0,
            samples_lr: &src,
        }];

        let mut out = [0.0f32; 8]; // window [9..13)
        mix_interleaved_stereo(&tracks, &clips, 9, &mut out, 1.0);
        assert_eq!(out, [0.0, 0.0, 0.3, -0.3, 0.4, -0.4, 0.0, 0.0]);
    }
}
