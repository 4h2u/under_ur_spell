//! Pure command application and bounded snapshot-based undo/redo history.

use std::collections::VecDeque;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::ids::{ClipFlags, ClipId, MediaId, TrackId, TransitionId};
use crate::time::{Ticks, TimeRange};
use crate::timeline::{
    ClipMeta, EffectInstance, MediaRef, ModelError, TimelineSnapshot, Track, TrackKind, Transition,
    TransitionKind, VpaintClipLink,
};

/// Atomic editing command applied to an immutable [`TimelineSnapshot`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TimelineCommand {
    /// Registers a new media asset reference on the timeline, rejecting duplicate [`MediaId`]s.
    AddMedia(MediaRef),
    /// Adds a new track.
    AddTrack { kind: TrackKind, name: String },
    /// Removes a track and all clips/transitions belonging to it.
    RemoveTrack { track: TrackId },
    /// Updates mute/solo/lock flags on a track (`None` leaves a flag unchanged).
    SetTrackFlags {
        track: TrackId,
        muted: Option<bool>,
        solo: Option<bool>,
        locked: Option<bool>,
    },
    /// Adds a new clip onto `track`.
    AddClip {
        track: TrackId,
        media: MediaId,
        start: Ticks,
        duration: Ticks,
        source_in: Ticks,
        name: String,
        color_rgba: [u8; 4],
        flags: ClipFlags,
    },
    /// Removes a clip and any transitions referencing it.
    RemoveClip { clip: ClipId },
    /// Moves a clip to `new_start` on `target_track`.
    MoveClip {
        clip: ClipId,
        target_track: TrackId,
        new_start: Ticks,
    },
    /// Trims a clip's timeline placement and source in-point.
    TrimClip {
        clip: ClipId,
        new_start: Ticks,
        new_duration: Ticks,
        new_source_in: Ticks,
    },
    /// Splits `clip` into two contiguous clips at timeline timestamp `at`.
    SplitClip { clip: ClipId, at: Ticks },
    /// Shifts a clip's source in-point by `delta` without moving it on the timeline.
    SlipClip { clip: ClipId, delta: Ticks },
    /// Deletes `clip` and shifts all subsequent clips on the same track left to close the gap.
    RippleDelete { clip: ClipId },
    /// Sets a clip's linear audio gain multiplier (finite, `>= 0.0`).
    SetClipGain { clip: ClipId, gain: f32 },
    /// Sets a clip's visual opacity (finite, `0.0..=1.0`).
    SetClipOpacity { clip: ClipId, opacity: f32 },
    /// Adds a transition between two clips on the same track.
    AddTransition {
        track: TrackId,
        from_clip: ClipId,
        to_clip: ClipId,
        kind: TransitionKind,
        duration: Ticks,
    },
    /// Links a `vpaint` edit document to a clip and marks [`ClipFlags::HAS_VPAINT_EDIT`].
    LinkVpaintEdit { clip: ClipId, link: VpaintClipLink },
    /// Appends an effect instance to a clip's effects rack.
    AddClipEffect {
        clip: ClipId,
        effect: EffectInstance,
    },
    /// Updates the enabled state and parameters of an effect at `index` on `clip`.
    UpdateClipEffect {
        clip: ClipId,
        index: usize,
        enabled: bool,
        params: Vec<(String, f32)>,
    },
    /// Removes the effect at `index` from a clip's effects rack.
    RemoveClipEffect { clip: ClipId, index: usize },
}

/// Applies `cmd` to `snapshot`, producing a new immutable [`TimelineSnapshot`] on success.
///
/// The returned snapshot always has an incremented `version`, accurate coalesced
/// `dirty_ranges`, and satisfies [`TimelineSnapshot::validate_invariants`].
pub fn apply_command(
    snapshot: &TimelineSnapshot,
    cmd: &TimelineCommand,
) -> Result<Arc<TimelineSnapshot>, ModelError> {
    let mut next = snapshot.clone();
    next.dirty_ranges.clear();
    next.version = next.version.wrapping_add(1);

    let mut dirty = Vec::new();

    match cmd {
        TimelineCommand::AddMedia(media_ref) => {
            if next.media(media_ref.id).is_some() {
                return Err(ModelError::DuplicateMediaId(media_ref.id));
            }
            let _ = next.alloc_generation();
            next.media.push(media_ref.clone());
        }
        TimelineCommand::AddTrack { kind, name } => {
            let id = TrackId::new(next.tracks.len() as u32, next.alloc_generation());
            next.tracks.push(Track {
                id,
                kind: *kind,
                name: name.clone(),
                muted: false,
                solo: false,
                locked: false,
            });
        }
        TimelineCommand::RemoveTrack { track } => {
            let track_idx = next
                .track_index(*track)
                .ok_or(ModelError::TrackNotFound(*track))?;
            if next.tracks[track_idx].locked {
                return Err(ModelError::TrackLocked(*track));
            }
            for i in (0..next.clips.len()).rev() {
                if next.clips.clip_track[i] == *track {
                    dirty.push(next.clips.clip_range(i));
                    next.clips.remove_at(i);
                }
            }
            next.transitions.retain(|tr| tr.track != *track);
            next.tracks.remove(track_idx);
        }
        TimelineCommand::SetTrackFlags {
            track,
            muted,
            solo,
            locked,
        } => {
            let track_idx = next
                .track_index(*track)
                .ok_or(ModelError::TrackNotFound(*track))?;
            let trk = &mut next.tracks[track_idx];
            let mut playback_changed = false;
            if let Some(m) = muted
                && trk.muted != *m
            {
                trk.muted = *m;
                playback_changed = true;
            }
            if let Some(s) = solo
                && trk.solo != *s
            {
                trk.solo = *s;
                playback_changed = true;
            }
            if let Some(l) = locked {
                trk.locked = *l;
            }
            if playback_changed {
                for i in 0..next.clips.len() {
                    if next.clips.clip_track[i] == *track {
                        dirty.push(next.clips.clip_range(i));
                    }
                }
            }
        }
        TimelineCommand::AddClip {
            track,
            media,
            start,
            duration,
            source_in,
            name,
            color_rgba,
            flags,
        } => {
            ensure_track_unlocked(&next, *track)?;
            if next.media(*media).is_none() {
                return Err(ModelError::MediaNotFound(*media));
            }
            let id = ClipId::new(next.clips.len() as u32, next.alloc_generation());
            if start.is_negative() {
                return Err(ModelError::NegativeStart {
                    clip: id,
                    start: *start,
                });
            }
            if duration.0 <= 0 {
                return Err(ModelError::NonPositiveDuration {
                    clip: id,
                    duration: *duration,
                });
            }
            if source_in.is_negative() {
                return Err(ModelError::NegativeSourceIn {
                    clip: id,
                    source_in: *source_in,
                });
            }
            next.clips.push_raw(
                id,
                *start,
                *duration,
                *source_in,
                *media,
                *track,
                *flags,
                1.0,
                1.0,
                ClipMeta {
                    name: name.clone(),
                    color_rgba: *color_rgba,
                    effects: Vec::new(),
                    vpaint_link: None,
                },
            );
            dirty.push(TimeRange::new(*start, *duration));
        }
        TimelineCommand::RemoveClip { clip } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            dirty.push(next.clips.clip_range(idx));
            next.clips.remove_at(idx);
            next.transitions
                .retain(|tr| tr.from_clip != *clip && tr.to_clip != *clip);
        }
        TimelineCommand::MoveClip {
            clip,
            target_track,
            new_start,
        } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            ensure_track_unlocked(&next, *target_track)?;
            if new_start.is_negative() {
                return Err(ModelError::NegativeStart {
                    clip: *clip,
                    start: *new_start,
                });
            }
            let old_track = next.clips.clip_track[idx];
            dirty.push(next.clips.clip_range(idx));
            next.clips.clip_track[idx] = *target_track;
            next.clips.clip_start[idx] = *new_start;
            dirty.push(next.clips.clip_range(idx));
            if old_track != *target_track {
                next.transitions
                    .retain(|tr| tr.from_clip != *clip && tr.to_clip != *clip);
            }
        }
        TimelineCommand::TrimClip {
            clip,
            new_start,
            new_duration,
            new_source_in,
        } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            if new_start.is_negative() {
                return Err(ModelError::NegativeStart {
                    clip: *clip,
                    start: *new_start,
                });
            }
            if new_duration.0 <= 0 {
                return Err(ModelError::NonPositiveDuration {
                    clip: *clip,
                    duration: *new_duration,
                });
            }
            if new_source_in.is_negative() {
                return Err(ModelError::NegativeSourceIn {
                    clip: *clip,
                    source_in: *new_source_in,
                });
            }
            dirty.push(next.clips.clip_range(idx));
            next.clips.clip_start[idx] = *new_start;
            next.clips.clip_duration[idx] = *new_duration;
            next.clips.clip_source_in[idx] = *new_source_in;
            dirty.push(next.clips.clip_range(idx));
        }
        TimelineCommand::SplitClip { clip, at } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            let range = next.clips.clip_range(idx);
            if *at <= range.start || *at >= range.end() {
                return Err(ModelError::InvalidSplitPoint {
                    clip: *clip,
                    at: *at,
                    range,
                });
            }
            let left_duration = at.saturating_sub(range.start);
            let right_duration = range.end().saturating_sub(*at);
            let right_source_in = next.clips.clip_source_in[idx].saturating_add(left_duration);
            let right_id = ClipId::new(next.clips.len() as u32, next.alloc_generation());

            let media = next.clips.clip_media[idx];
            let track = next.clips.clip_track[idx];
            let flags = next.clips.clip_flags[idx];
            let gain = next.clips.clip_gain[idx];
            let opacity = next.clips.clip_opacity[idx];
            let meta = next.clips.clip_meta[idx].clone();

            next.clips.clip_duration[idx] = left_duration;
            next.clips.insert_at(
                idx + 1,
                right_id,
                *at,
                right_duration,
                right_source_in,
                media,
                track,
                flags,
                gain,
                opacity,
                meta,
            );
            // Any outgoing transition from the original clip now originates from the right half.
            for tr in &mut next.transitions {
                if tr.from_clip == *clip {
                    tr.from_clip = right_id;
                }
            }
            dirty.push(range);
        }
        TimelineCommand::SlipClip { clip, delta } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            let current_in = next.clips.clip_source_in[idx];
            let new_source_in =
                current_in
                    .checked_add(*delta)
                    .ok_or(ModelError::NegativeSourceIn {
                        clip: *clip,
                        source_in: if delta.is_negative() {
                            Ticks(i64::MIN)
                        } else {
                            Ticks(i64::MAX)
                        },
                    })?;
            if new_source_in.is_negative() {
                return Err(ModelError::NegativeSourceIn {
                    clip: *clip,
                    source_in: new_source_in,
                });
            }
            next.clips.clip_source_in[idx] = new_source_in;
            dirty.push(next.clips.clip_range(idx));
        }
        TimelineCommand::RippleDelete { clip } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            let track = next.clips.clip_track[idx];
            let deleted_range = next.clips.clip_range(idx);
            let gap = deleted_range.duration;

            // Ensure no downstream clip that must shift is locked.
            for i in 0..next.clips.len() {
                if i != idx
                    && next.clips.clip_track[i] == track
                    && next.clips.clip_start[i] >= deleted_range.end()
                    && next.clips.clip_flags[i].is_locked()
                {
                    return Err(ModelError::ClipLocked(next.clips.clip_id[i]));
                }
            }

            dirty.push(deleted_range);
            next.clips.remove_at(idx);
            next.transitions
                .retain(|tr| tr.from_clip != *clip && tr.to_clip != *clip);

            for i in 0..next.clips.len() {
                if next.clips.clip_track[i] == track
                    && next.clips.clip_start[i] >= deleted_range.end()
                {
                    dirty.push(next.clips.clip_range(i));
                    next.clips.clip_start[i] = next.clips.clip_start[i].saturating_sub(gap);
                    dirty.push(next.clips.clip_range(i));
                }
            }
        }
        TimelineCommand::SetClipGain { clip, gain } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            if !gain.is_finite() || *gain < 0.0 {
                return Err(ModelError::InvalidGain(format!("{gain} on {clip}")));
            }
            next.clips.clip_gain[idx] = *gain;
            dirty.push(next.clips.clip_range(idx));
        }
        TimelineCommand::SetClipOpacity { clip, opacity } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err(ModelError::InvalidOpacity(format!("{opacity} on {clip}")));
            }
            next.clips.clip_opacity[idx] = *opacity;
            dirty.push(next.clips.clip_range(idx));
        }
        TimelineCommand::AddTransition {
            track,
            from_clip,
            to_clip,
            kind,
            duration,
        } => {
            ensure_track_unlocked(&next, *track)?;
            if from_clip == to_clip {
                return Err(ModelError::InvalidTransition(format!(
                    "cannot transition clip {from_clip} to itself"
                )));
            }
            if duration.0 <= 0 {
                return Err(ModelError::InvalidTransition(format!(
                    "transition duration must be positive, got {duration}"
                )));
            }
            let from_idx = next
                .clips
                .find_index(*from_clip)
                .ok_or(ModelError::ClipNotFound(*from_clip))?;
            let to_idx = next
                .clips
                .find_index(*to_clip)
                .ok_or(ModelError::ClipNotFound(*to_clip))?;
            if next.clips.clip_track[from_idx] != *track || next.clips.clip_track[to_idx] != *track
            {
                return Err(ModelError::InvalidTransition(format!(
                    "transition clips must belong to track {track}"
                )));
            }
            let id = TransitionId::new(next.transitions.len() as u32, next.alloc_generation());
            next.transitions.push(Transition {
                id,
                track: *track,
                from_clip: *from_clip,
                to_clip: *to_clip,
                kind: *kind,
                duration: *duration,
            });
            let cut = next.clips.clip_range(from_idx).end();
            let half = Ticks(duration.0 / 2);
            let start = cut.saturating_sub(half).max(Ticks::ZERO);
            dirty.push(TimeRange::new(start, *duration));
        }
        TimelineCommand::LinkVpaintEdit { clip, link } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            if link.source_in.is_negative() || link.source_out < link.source_in {
                return Err(ModelError::InvalidVpaintLink(format!(
                    "clip {clip}: source_in={} source_out={}",
                    link.source_in, link.source_out
                )));
            }
            next.clips.clip_meta[idx].vpaint_link = Some(link.clone());
            next.clips.clip_flags[idx].insert(ClipFlags::HAS_VPAINT_EDIT);
            dirty.push(next.clips.clip_range(idx));
        }
        TimelineCommand::AddClipEffect { clip, effect } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            validate_effect_params(*clip, &effect.id, &effect.params)?;
            next.clips.clip_meta[idx].effects.push(effect.clone());
            dirty.push(next.clips.clip_range(idx));
        }
        TimelineCommand::UpdateClipEffect {
            clip,
            index,
            enabled,
            params,
        } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            let effects = &mut next.clips.clip_meta[idx].effects;
            let eff = effects
                .get_mut(*index)
                .ok_or(ModelError::InvalidEffectIndex {
                    clip: *clip,
                    index: *index,
                })?;
            validate_effect_params(*clip, &eff.id, params)?;
            eff.enabled = *enabled;
            eff.params = params.clone();
            dirty.push(next.clips.clip_range(idx));
        }
        TimelineCommand::RemoveClipEffect { clip, index } => {
            let idx = next
                .clips
                .find_index(*clip)
                .ok_or(ModelError::ClipNotFound(*clip))?;
            ensure_clip_editable(&next, idx)?;
            let effects = &mut next.clips.clip_meta[idx].effects;
            if *index >= effects.len() {
                return Err(ModelError::InvalidEffectIndex {
                    clip: *clip,
                    index: *index,
                });
            }
            effects.remove(*index);
            dirty.push(next.clips.clip_range(idx));
        }
    }

    next.validate_invariants()?;
    next.dirty_ranges = coalesce_dirty_ranges(dirty);
    Ok(Arc::new(next))
}

fn validate_effect_params(
    clip: ClipId,
    effect_id: &str,
    params: &[(String, f32)],
) -> Result<(), ModelError> {
    for (name, val) in params {
        if !val.is_finite() {
            return Err(ModelError::InvalidEffectParam(format!(
                "param `{name}` = {val} on {clip} (effect `{effect_id}`)"
            )));
        }
    }
    Ok(())
}

fn ensure_track_unlocked(snapshot: &TimelineSnapshot, track: TrackId) -> Result<(), ModelError> {
    let trk = snapshot
        .track(track)
        .ok_or(ModelError::TrackNotFound(track))?;
    if trk.locked {
        return Err(ModelError::TrackLocked(track));
    }
    Ok(())
}

fn ensure_clip_editable(snapshot: &TimelineSnapshot, clip_idx: usize) -> Result<(), ModelError> {
    let track = snapshot.clips.clip_track[clip_idx];
    ensure_track_unlocked(snapshot, track)?;
    if snapshot.clips.clip_flags[clip_idx].is_locked() {
        return Err(ModelError::ClipLocked(snapshot.clips.clip_id[clip_idx]));
    }
    Ok(())
}

/// Sorts and merges overlapping or contiguous non-empty [`TimeRange`]s.
fn coalesce_dirty_ranges(mut ranges: Vec<TimeRange>) -> Vec<TimeRange> {
    ranges.retain(|r| !r.is_empty());
    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_by_key(|r| (r.start, r.duration));
    let mut merged = Vec::with_capacity(ranges.len());
    merged.push(ranges[0]);
    for range in ranges.into_iter().skip(1) {
        let last = merged.last_mut().expect("non-empty merged vec");
        if last.end() >= range.start {
            *last = last.union(range);
        } else {
            merged.push(range);
        }
    }
    merged
}

/// Bounded undo/redo stack storing immutable `Arc<TimelineSnapshot>` revisions.
#[derive(Clone, Debug)]
pub struct CommandHistory {
    undo_stack: VecDeque<Arc<TimelineSnapshot>>,
    redo_stack: Vec<Arc<TimelineSnapshot>>,
    current: Arc<TimelineSnapshot>,
    max_capacity: usize,
}

impl CommandHistory {
    /// Creates a new history rooted at `initial` with at most `max_capacity` undo entries.
    pub fn new(initial: Arc<TimelineSnapshot>, max_capacity: usize) -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            current: initial,
            max_capacity,
        }
    }

    /// Executes `cmd` against the current snapshot, pushing the previous revision onto undo.
    pub fn execute(&mut self, cmd: &TimelineCommand) -> Result<Arc<TimelineSnapshot>, ModelError> {
        let next = apply_command(&self.current, cmd)?;
        self.push_undo(Arc::clone(&self.current));
        self.redo_stack.clear();
        self.current = Arc::clone(&next);
        Ok(next)
    }

    /// Reverts to the previous snapshot, returning it if one exists.
    pub fn undo(&mut self) -> Option<Arc<TimelineSnapshot>> {
        let prev = self.undo_stack.pop_back()?;
        self.redo_stack.push(Arc::clone(&self.current));
        self.current = Arc::clone(&prev);
        Some(prev)
    }

    /// Re-applies the most recently undone snapshot, returning it if one exists.
    pub fn redo(&mut self) -> Option<Arc<TimelineSnapshot>> {
        let next = self.redo_stack.pop()?;
        self.push_undo(Arc::clone(&self.current));
        self.current = Arc::clone(&next);
        Some(next)
    }

    /// Returns the active snapshot.
    #[inline]
    pub fn current(&self) -> &Arc<TimelineSnapshot> {
        &self.current
    }

    /// Returns `true` if [`Self::undo`] can revert a snapshot.
    #[inline]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Returns `true` if [`Self::redo`] can re-apply a snapshot.
    #[inline]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Returns the number of snapshots currently on the undo stack.
    #[inline]
    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    /// Returns the number of snapshots currently on the redo stack.
    #[inline]
    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    fn push_undo(&mut self, snapshot: Arc<TimelineSnapshot>) {
        if self.max_capacity == 0 {
            return;
        }
        if self.undo_stack.len() == self.max_capacity {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(snapshot);
    }
}
