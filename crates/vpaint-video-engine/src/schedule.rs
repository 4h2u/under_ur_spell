//! Flat, cache-friendly schedule compilation and O(log n) frame evaluation.

use std::collections::HashMap;

use vpaint_video_model::{
    ClipId, MediaId, RationalFps, Ticks, TimelineSnapshot, TrackId, TrackKind, TransitionId,
    TransitionKind,
};

/// Precompiled clip entry stored contiguously per track sorted by `start`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledClip {
    pub clip_index: usize,
    pub clip_id: ClipId,
    pub media_id: MediaId,
    pub track_id: TrackId,
    pub track_index: usize,
    pub start: Ticks,
    pub end: Ticks,
    pub source_in: Ticks,
    pub gain: f32,
    pub opacity: f32,
    pub disabled: bool,
}

/// Precompiled track lane with sorted clips and prefix-max end timestamps
/// for exact O(log n + k) interval point queries.
#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledTrack {
    pub track_id: TrackId,
    pub track_index: usize,
    pub kind: TrackKind,
    pub muted: bool,
    pub solo: bool,
    pub clips: Vec<ScheduledClip>,
    pub max_end_prefix: Vec<Ticks>,
}

impl ScheduledTrack {
    /// Finds indices of all clips containing `ticks` (i.e. `start <= ticks < end`).
    #[inline]
    fn active_range(&self, ticks: Ticks) -> (usize, usize) {
        let hi = self.clips.partition_point(|c| c.start <= ticks);
        let lo = self.max_end_prefix[..hi].partition_point(|&max_end| max_end <= ticks);
        (lo, hi)
    }
}

/// A single active video layer resolved for a specific timeline timestamp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveLayer {
    pub clip_id: ClipId,
    pub media_id: MediaId,
    pub track_index: usize,
    pub source_ticks: Ticks,
    pub opacity: f32,
    pub mix_factor: f32,
}

/// A single active audio clip resolved for a specific timeline timestamp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveAudio {
    pub clip_id: ClipId,
    pub media_id: MediaId,
    pub track_index: usize,
    pub source_ticks: Ticks,
    pub gain: f32,
}

/// An active transition evaluated at a specific timeline timestamp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveTransition {
    pub transition_id: TransitionId,
    pub track_id: TrackId,
    pub from_clip: ClipId,
    pub to_clip: ClipId,
    pub kind: TransitionKind,
    pub progress: f32,
}

/// Output plan of all active video layers, audio clips, and transitions at `ticks`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FramePlan {
    pub ticks: Ticks,
    pub timeline_version: u64,
    pub video_layers: Vec<ActiveLayer>,
    pub audio_clips: Vec<ActiveAudio>,
    pub transitions: Vec<ActiveTransition>,
}

impl FramePlan {
    /// Creates an empty reusable frame plan.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears active lists while retaining allocated capacities.
    #[inline]
    pub fn clear(&mut self) {
        self.video_layers.clear();
        self.audio_clips.clear();
        self.transitions.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ScheduledTransition {
    transition_id: TransitionId,
    track_id: TrackId,
    track_index: usize,
    from_clip: ClipId,
    from_media: MediaId,
    from_start: Ticks,
    from_source_in: Ticks,
    from_opacity: f32,
    from_disabled: bool,
    to_clip: ClipId,
    to_media: MediaId,
    to_start: Ticks,
    to_source_in: Ticks,
    to_opacity: f32,
    to_disabled: bool,
    kind: TransitionKind,
    start: Ticks,
    end: Ticks,
}

/// Immutable compiled representation of a [`TimelineSnapshot`] optimized for playback evaluation.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledSchedule {
    pub timeline_version: u64,
    pub fps: RationalFps,
    pub total_duration: Ticks,
    tracks: Vec<ScheduledTrack>,
    has_audio_solo: bool,
    transitions: Vec<ScheduledTransition>,
    transition_max_end: Vec<Ticks>,
    total_clips: usize,
}

impl CompiledSchedule {
    /// Returns the number of tracks in this schedule.
    #[inline]
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// Returns the total number of clips across all tracks.
    #[inline]
    pub fn clip_count(&self) -> usize {
        self.total_clips
    }

    /// Returns the compiled tracks slice.
    #[inline]
    pub fn tracks(&self) -> &[ScheduledTrack] {
        &self.tracks
    }

    /// Evaluates the frame plan at `ticks`, allocating a fresh [`FramePlan`].
    pub fn evaluate_frame(&self, ticks: Ticks) -> FramePlan {
        let mut plan = FramePlan::new();
        self.evaluate_frame_into(ticks, &mut plan);
        plan
    }

    /// Evaluates the frame plan at `ticks` into `out`, reusing its vector buffers
    /// so steady-state frame evaluation performs zero heap allocations.
    pub fn evaluate_frame_into(&self, ticks: Ticks, out: &mut FramePlan) {
        out.clear();
        out.ticks = ticks;
        out.timeline_version = self.timeline_version;

        if ticks.is_negative() {
            return;
        }

        // Gather active transitions using prefix-max binary search.
        let tr_hi = self.transitions.partition_point(|tr| tr.start <= ticks);
        let tr_lo = self.transition_max_end[..tr_hi].partition_point(|&m| m <= ticks);
        for tr in &self.transitions[tr_lo..tr_hi] {
            if ticks >= tr.start && ticks < tr.end {
                let span = (tr.end.0 - tr.start.0).max(1) as f64;
                let progress = ((ticks.0 - tr.start.0) as f64 / span).clamp(0.0, 1.0) as f32;
                out.transitions.push(ActiveTransition {
                    transition_id: tr.transition_id,
                    track_id: tr.track_id,
                    from_clip: tr.from_clip,
                    to_clip: tr.to_clip,
                    kind: tr.kind,
                    progress,
                });
            }
        }

        // Video tracks are stored top-to-bottom in the UI (e.g., V2 at index 0, V1 at index 1),
        // so iterating in reverse produces bottom-to-top compositing order.
        for track in self.tracks.iter().rev() {
            if track.kind != TrackKind::Video || track.muted {
                continue;
            }
            let track_start_layer = out.video_layers.len();
            let (lo, hi) = track.active_range(ticks);
            for clip in &track.clips[lo..hi] {
                if clip.disabled || clip.end <= ticks {
                    continue;
                }
                let offset = ticks.saturating_sub(clip.start);
                out.video_layers.push(ActiveLayer {
                    clip_id: clip.clip_id,
                    media_id: clip.media_id,
                    track_index: track.track_index,
                    source_ticks: clip.source_in.saturating_add(offset),
                    opacity: clip.opacity,
                    mix_factor: 1.0,
                });
            }

            // Apply active video transitions belonging to this track.
            for tr_idx in tr_lo..tr_hi {
                let tr = &self.transitions[tr_idx];
                if tr.track_index != track.track_index || ticks < tr.start || ticks >= tr.end {
                    continue;
                }
                let span = (tr.end.0 - tr.start.0).max(1) as f64;
                let progress = ((ticks.0 - tr.start.0) as f64 / span).clamp(0.0, 1.0) as f32;
                match tr.kind {
                    TransitionKind::CrossDissolve => {
                        let mut has_from = false;
                        let mut has_to = false;
                        for layer in &mut out.video_layers[track_start_layer..] {
                            if layer.clip_id == tr.from_clip {
                                layer.mix_factor = 1.0 - progress;
                                has_from = true;
                            } else if layer.clip_id == tr.to_clip {
                                layer.mix_factor = progress;
                                has_to = true;
                            }
                        }
                        if !has_from && !tr.from_disabled {
                            let offset = ticks.saturating_sub(tr.from_start).max(Ticks::ZERO);
                            out.video_layers.push(ActiveLayer {
                                clip_id: tr.from_clip,
                                media_id: tr.from_media,
                                track_index: tr.track_index,
                                source_ticks: tr.from_source_in.saturating_add(offset),
                                opacity: tr.from_opacity,
                                mix_factor: 1.0 - progress,
                            });
                        }
                        if !has_to && !tr.to_disabled {
                            let offset = ticks.saturating_sub(tr.to_start).max(Ticks::ZERO);
                            out.video_layers.push(ActiveLayer {
                                clip_id: tr.to_clip,
                                media_id: tr.to_media,
                                track_index: tr.track_index,
                                source_ticks: tr.to_source_in.saturating_add(offset),
                                opacity: tr.to_opacity,
                                mix_factor: progress,
                            });
                        }
                        // Keep `from_clip` ordered beneath `to_clip` for clean compositing.
                        let slice = &mut out.video_layers[track_start_layer..];
                        if let (Some(fi), Some(ti)) = (
                            slice.iter().position(|l| l.clip_id == tr.from_clip),
                            slice.iter().position(|l| l.clip_id == tr.to_clip),
                        ) && fi > ti
                        {
                            slice.swap(fi, ti);
                        }
                    }
                    TransitionKind::DipToBlack => {
                        if progress < 0.5 {
                            let fade = 1.0 - progress * 2.0;
                            for layer in &mut out.video_layers[track_start_layer..] {
                                if layer.clip_id == tr.from_clip {
                                    layer.mix_factor = fade;
                                }
                            }
                        } else {
                            let fade = (progress - 0.5) * 2.0;
                            for layer in &mut out.video_layers[track_start_layer..] {
                                if layer.clip_id == tr.to_clip {
                                    layer.mix_factor = fade;
                                }
                            }
                        }
                    }
                    TransitionKind::AudioCrossfade => {}
                }
            }
        }

        // Evaluate audio tracks respecting mute/solo semantics.
        for track in &self.tracks {
            if track.kind != TrackKind::Audio {
                continue;
            }
            if track.muted || (self.has_audio_solo && !track.solo) {
                continue;
            }
            let (lo, hi) = track.active_range(ticks);
            for clip in &track.clips[lo..hi] {
                if clip.disabled || clip.end <= ticks {
                    continue;
                }
                let offset = ticks.saturating_sub(clip.start);
                out.audio_clips.push(ActiveAudio {
                    clip_id: clip.clip_id,
                    media_id: clip.media_id,
                    track_index: track.track_index,
                    source_ticks: clip.source_in.saturating_add(offset),
                    gain: clip.gain,
                });
            }
        }
    }
}

/// Compiles an immutable [`TimelineSnapshot`] into a flat [`CompiledSchedule`].
///
/// Runs in O(T + C log C_t) time with flat array iteration and zero graph traversal.
pub fn compile_schedule(snapshot: &TimelineSnapshot) -> CompiledSchedule {
    let mut track_lookup: HashMap<TrackId, usize> = HashMap::with_capacity(snapshot.tracks.len());
    let mut tracks = Vec::with_capacity(snapshot.tracks.len());
    let mut has_audio_solo = false;

    for (idx, trk) in snapshot.tracks.iter().enumerate() {
        if trk.kind == TrackKind::Audio && trk.solo {
            has_audio_solo = true;
        }
        track_lookup.insert(trk.id, idx);
        tracks.push(ScheduledTrack {
            track_id: trk.id,
            track_index: idx,
            kind: trk.kind,
            muted: trk.muted,
            solo: trk.solo,
            clips: Vec::new(),
            max_end_prefix: Vec::new(),
        });
    }

    let clip_count = snapshot.clips.len();
    let has_transitions = !snapshot.transitions.is_empty();
    let mut clip_row_lookup: HashMap<ClipId, usize> = if has_transitions {
        HashMap::with_capacity(clip_count)
    } else {
        HashMap::new()
    };

    let mut total_duration = Ticks::ZERO;

    for i in 0..clip_count {
        let track_id = snapshot.clips.clip_track[i];
        let Some(&track_index) = track_lookup.get(&track_id) else {
            continue;
        };
        let clip_id = snapshot.clips.clip_id[i];
        let start = snapshot.clips.clip_start[i];
        let duration = snapshot.clips.clip_duration[i];
        let end = start.saturating_add(duration);
        if end > total_duration {
            total_duration = end;
        }
        if has_transitions {
            clip_row_lookup.insert(clip_id, i);
        }
        tracks[track_index].clips.push(ScheduledClip {
            clip_index: i,
            clip_id,
            media_id: snapshot.clips.clip_media[i],
            track_id,
            track_index,
            start,
            end,
            source_in: snapshot.clips.clip_source_in[i],
            gain: snapshot.clips.clip_gain[i],
            opacity: snapshot.clips.clip_opacity[i],
            disabled: snapshot.clips.clip_flags[i].is_disabled(),
        });
    }

    let mut total_clips = 0usize;
    for track in &mut tracks {
        track
            .clips
            .sort_unstable_by_key(|c| (c.start, c.end, c.clip_id));
        track.max_end_prefix.reserve(track.clips.len());
        let mut running_max = Ticks(i64::MIN);
        for clip in &track.clips {
            if clip.end > running_max {
                running_max = clip.end;
            }
            track.max_end_prefix.push(running_max);
        }
        total_clips += track.clips.len();
    }

    let mut transitions = Vec::with_capacity(snapshot.transitions.len());
    for tr in &snapshot.transitions {
        let Some(&track_index) = track_lookup.get(&tr.track) else {
            continue;
        };
        let (Some(&from_row), Some(&to_row)) = (
            clip_row_lookup.get(&tr.from_clip),
            clip_row_lookup.get(&tr.to_clip),
        ) else {
            continue;
        };
        let from_start = snapshot.clips.clip_start[from_row];
        let from_end = from_start.saturating_add(snapshot.clips.clip_duration[from_row]);
        let half = Ticks(tr.duration.0 / 2);
        let start = from_end.saturating_sub(half).max(Ticks::ZERO);
        let end = start.saturating_add(tr.duration);
        transitions.push(ScheduledTransition {
            transition_id: tr.id,
            track_id: tr.track,
            track_index,
            from_clip: tr.from_clip,
            from_media: snapshot.clips.clip_media[from_row],
            from_start,
            from_source_in: snapshot.clips.clip_source_in[from_row],
            from_opacity: snapshot.clips.clip_opacity[from_row],
            from_disabled: snapshot.clips.clip_flags[from_row].is_disabled(),
            to_clip: tr.to_clip,
            to_media: snapshot.clips.clip_media[to_row],
            to_start: snapshot.clips.clip_start[to_row],
            to_source_in: snapshot.clips.clip_source_in[to_row],
            to_opacity: snapshot.clips.clip_opacity[to_row],
            to_disabled: snapshot.clips.clip_flags[to_row].is_disabled(),
            kind: tr.kind,
            start,
            end,
        });
    }
    transitions.sort_unstable_by_key(|tr| (tr.start, tr.end, tr.transition_id));
    let mut transition_max_end = Vec::with_capacity(transitions.len());
    let mut tr_max = Ticks(i64::MIN);
    for tr in &transitions {
        if tr.end > tr_max {
            tr_max = tr.end;
        }
        transition_max_end.push(tr_max);
    }

    CompiledSchedule {
        timeline_version: snapshot.version,
        fps: snapshot.fps,
        total_duration,
        tracks,
        has_audio_solo,
        transitions,
        transition_max_end,
        total_clips,
    }
}
