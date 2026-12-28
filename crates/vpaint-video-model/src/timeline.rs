//! Immutable SoA timeline snapshot and supporting domain types.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ids::{ClipFlags, ClipId, MediaId, TrackId, TransitionId};
use crate::time::{RationalFps, Ticks, TimeRange};

/// Errors produced when validating or mutating timeline models.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelError {
    #[error("clip not found: {0}")]
    ClipNotFound(ClipId),
    #[error("track not found: {0}")]
    TrackNotFound(TrackId),
    #[error("media not found: {0}")]
    MediaNotFound(MediaId),
    #[error("track is locked: {0}")]
    TrackLocked(TrackId),
    #[error("clip is locked: {0}")]
    ClipLocked(ClipId),
    #[error("clips overlap on track {track}: {first} and {second}")]
    ClipOverlap {
        track: TrackId,
        first: ClipId,
        second: ClipId,
    },
    #[error("clip {clip} has negative start: {start}")]
    NegativeStart { clip: ClipId, start: Ticks },
    #[error("clip {clip} has non-positive duration: {duration}")]
    NonPositiveDuration { clip: ClipId, duration: Ticks },
    #[error("clip {clip} has negative source_in: {source_in}")]
    NegativeSourceIn { clip: ClipId, source_in: Ticks },
    #[error("cannot split clip {clip} at {at} (valid interior of {range:?})")]
    InvalidSplitPoint {
        clip: ClipId,
        at: Ticks,
        range: TimeRange,
    },
    #[error("invalid clip gain: {0}")]
    InvalidGain(String),
    #[error("invalid clip opacity: {0}")]
    InvalidOpacity(String),
    #[error("SoA column `{column}` length mismatch: expected {expected}, got {actual}")]
    SoaLengthMismatch {
        column: &'static str,
        expected: usize,
        actual: usize,
    },
    #[error("duplicate clip id: {0}")]
    DuplicateClipId(ClipId),
    #[error("duplicate track id: {0}")]
    DuplicateTrackId(TrackId),
    #[error("duplicate media id: {0}")]
    DuplicateMediaId(MediaId),
    #[error("duplicate transition id: {0}")]
    DuplicateTransitionId(TransitionId),
    #[error("invalid transition: {0}")]
    InvalidTransition(String),
    #[error("invalid frame rate: {0}")]
    InvalidFps(RationalFps),
    #[error("invalid dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("invalid sample rate: {0}")]
    InvalidSampleRate(u32),
    #[error("invalid vpaint link: {0}")]
    InvalidVpaintLink(String),
    #[error("invalid effect index {index} on clip {clip}")]
    InvalidEffectIndex { clip: ClipId, index: usize },
    #[error("invalid effect parameter: {0}")]
    InvalidEffectParam(String),
    #[error("serialization error: {0}")]
    Serialization(String),
}

/// Kind of media carried by a [`Track`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
}

/// A single video or audio lane on a timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    pub kind: TrackKind,
    pub name: String,
    pub muted: bool,
    pub solo: bool,
    pub locked: bool,
}

/// Reference to an external source media asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRef {
    pub id: MediaId,
    pub name: String,
    pub path: String,
    pub duration: Ticks,
    pub has_video: bool,
    pub has_audio: bool,
    pub width: u32,
    pub height: u32,
}

/// Link tying a video clip to a live `vpaint` edit document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpaintClipLink {
    pub document_path: String,
    pub document_version: u64,
    pub source_in: Ticks,
    pub source_out: Ticks,
}

/// Serialized effect instance attached to a clip's cold metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectInstance {
    pub id: String,
    pub enabled: bool,
    pub params: Vec<(String, f32)>,
}

/// Cold per-clip metadata stored in a parallel side-table to hot SoA columns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipMeta {
    pub name: String,
    pub color_rgba: [u8; 4],
    pub effects: Vec<EffectInstance>,
    pub vpaint_link: Option<VpaintClipLink>,
}

impl Default for ClipMeta {
    fn default() -> Self {
        Self {
            name: String::new(),
            color_rgba: [72, 130, 196, 255],
            effects: Vec::new(),
            vpaint_link: None,
        }
    }
}

/// Supported transition types between two clips on the same track.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TransitionKind {
    CrossDissolve,
    DipToBlack,
    AudioCrossfade,
}

/// Transition spanning the boundary between `from_clip` and `to_clip`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub id: TransitionId,
    pub track: TrackId,
    pub from_clip: ClipId,
    pub to_clip: ClipId,
    pub kind: TransitionKind,
    pub duration: Ticks,
}

/// Hot columnar (Structure-of-Arrays) clip storage.
///
/// All vectors are guaranteed to share the exact same length when invariants hold.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimelineSoA {
    pub clip_id: Vec<ClipId>,
    pub clip_start: Vec<Ticks>,
    pub clip_duration: Vec<Ticks>,
    pub clip_source_in: Vec<Ticks>,
    pub clip_media: Vec<MediaId>,
    pub clip_track: Vec<TrackId>,
    pub clip_flags: Vec<ClipFlags>,
    /// Linear audio gain multiplier (default `1.0`).
    pub clip_gain: Vec<f32>,
    /// Visual opacity in `0.0..=1.0` (default `1.0`).
    pub clip_opacity: Vec<f32>,
    /// Parallel cold metadata slice.
    pub clip_meta: Vec<ClipMeta>,
}

impl TimelineSoA {
    /// Creates an empty SoA clip store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of clips.
    #[inline]
    pub fn len(&self) -> usize {
        self.clip_id.len()
    }

    /// Returns `true` when there are no clips.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.clip_id.is_empty()
    }

    /// Finds the row index for a given [`ClipId`].
    #[inline]
    pub fn find_index(&self, id: ClipId) -> Option<usize> {
        self.clip_id.iter().position(|&cid| cid == id)
    }

    /// Returns the timeline [`TimeRange`] for the clip at row `index`.
    #[inline]
    pub fn clip_range(&self, index: usize) -> TimeRange {
        TimeRange::new(self.clip_start[index], self.clip_duration[index])
    }

    /// Inserts a clip row at `index` across every parallel column.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_at(
        &mut self,
        index: usize,
        id: ClipId,
        start: Ticks,
        duration: Ticks,
        source_in: Ticks,
        media: MediaId,
        track: TrackId,
        flags: ClipFlags,
        gain: f32,
        opacity: f32,
        meta: ClipMeta,
    ) {
        self.clip_id.insert(index, id);
        self.clip_start.insert(index, start);
        self.clip_duration.insert(index, duration);
        self.clip_source_in.insert(index, source_in);
        self.clip_media.insert(index, media);
        self.clip_track.insert(index, track);
        self.clip_flags.insert(index, flags);
        self.clip_gain.insert(index, gain);
        self.clip_opacity.insert(index, opacity);
        self.clip_meta.insert(index, meta);
    }

    /// Appends a clip row across every parallel column.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_raw(
        &mut self,
        id: ClipId,
        start: Ticks,
        duration: Ticks,
        source_in: Ticks,
        media: MediaId,
        track: TrackId,
        flags: ClipFlags,
        gain: f32,
        opacity: f32,
        meta: ClipMeta,
    ) {
        self.clip_id.push(id);
        self.clip_start.push(start);
        self.clip_duration.push(duration);
        self.clip_source_in.push(source_in);
        self.clip_media.push(media);
        self.clip_track.push(track);
        self.clip_flags.push(flags);
        self.clip_gain.push(gain);
        self.clip_opacity.push(opacity);
        self.clip_meta.push(meta);
    }

    /// Removes the clip row at `index` across every parallel column, preserving order.
    pub(crate) fn remove_at(&mut self, index: usize) {
        self.clip_id.remove(index);
        self.clip_start.remove(index);
        self.clip_duration.remove(index);
        self.clip_source_in.remove(index);
        self.clip_media.remove(index);
        self.clip_track.remove(index);
        self.clip_flags.remove(index);
        self.clip_gain.remove(index);
        self.clip_opacity.remove(index);
        self.clip_meta.remove(index);
    }

    /// Validates structural, numeric, uniqueness, and non-overlap invariants.
    pub fn validate_invariants(&self) -> Result<(), ModelError> {
        let expected = self.clip_id.len();
        let check_len = |column: &'static str, actual: usize| -> Result<(), ModelError> {
            if actual != expected {
                Err(ModelError::SoaLengthMismatch {
                    column,
                    expected,
                    actual,
                })
            } else {
                Ok(())
            }
        };

        check_len("clip_start", self.clip_start.len())?;
        check_len("clip_duration", self.clip_duration.len())?;
        check_len("clip_source_in", self.clip_source_in.len())?;
        check_len("clip_media", self.clip_media.len())?;
        check_len("clip_track", self.clip_track.len())?;
        check_len("clip_flags", self.clip_flags.len())?;
        check_len("clip_gain", self.clip_gain.len())?;
        check_len("clip_opacity", self.clip_opacity.len())?;
        check_len("clip_meta", self.clip_meta.len())?;

        let mut seen_ids = HashSet::with_capacity(expected);
        let mut by_track: HashMap<TrackId, Vec<usize>> = HashMap::new();

        for i in 0..expected {
            let id = self.clip_id[i];
            if !seen_ids.insert(id) {
                return Err(ModelError::DuplicateClipId(id));
            }
            let start = self.clip_start[i];
            if start.is_negative() {
                return Err(ModelError::NegativeStart { clip: id, start });
            }
            let duration = self.clip_duration[i];
            if duration.0 <= 0 {
                return Err(ModelError::NonPositiveDuration { clip: id, duration });
            }
            let source_in = self.clip_source_in[i];
            if source_in.is_negative() {
                return Err(ModelError::NegativeSourceIn {
                    clip: id,
                    source_in,
                });
            }
            let gain = self.clip_gain[i];
            if !gain.is_finite() || gain < 0.0 {
                return Err(ModelError::InvalidGain(format!("{gain} on {id}")));
            }
            let opacity = self.clip_opacity[i];
            if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                return Err(ModelError::InvalidOpacity(format!("{opacity} on {id}")));
            }
            if let Some(link) = &self.clip_meta[i].vpaint_link
                && (link.source_in.is_negative() || link.source_out < link.source_in)
            {
                return Err(ModelError::InvalidVpaintLink(format!(
                    "clip {id}: source_in={} source_out={}",
                    link.source_in, link.source_out
                )));
            }
            for eff in &self.clip_meta[i].effects {
                for (name, val) in &eff.params {
                    if !val.is_finite() {
                        return Err(ModelError::InvalidEffectParam(format!(
                            "param `{name}` = {val} on {id} (effect `{}`)",
                            eff.id
                        )));
                    }
                }
            }
            by_track.entry(self.clip_track[i]).or_default().push(i);
        }

        for (track, mut indices) in by_track {
            indices.sort_by_key(|&i| (self.clip_start[i], self.clip_id[i]));
            for pair in indices.windows(2) {
                let a = pair[0];
                let b = pair[1];
                let range_a = self.clip_range(a);
                let range_b = self.clip_range(b);
                if range_a.overlaps(range_b) {
                    return Err(ModelError::ClipOverlap {
                        track,
                        first: self.clip_id[a],
                        second: self.clip_id[b],
                    });
                }
            }
        }

        Ok(())
    }
}

/// Complete immutable snapshot of a timeline at a single revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineSnapshot {
    pub version: u64,
    pub name: String,
    pub fps: RationalFps,
    pub width: u32,
    pub height: u32,
    pub sample_rate: u32,
    pub media: Vec<MediaRef>,
    pub tracks: Vec<Track>,
    pub clips: TimelineSoA,
    pub transitions: Vec<Transition>,
    pub dirty_ranges: Vec<TimeRange>,
    next_gen: u32,
}

impl TimelineSnapshot {
    /// Creates an empty timeline snapshot with the provided sequence format.
    pub fn new(
        name: impl Into<String>,
        fps: RationalFps,
        width: u32,
        height: u32,
        sample_rate: u32,
    ) -> Self {
        Self {
            version: 0,
            name: name.into(),
            fps,
            width,
            height,
            sample_rate,
            media: Vec::new(),
            tracks: Vec::new(),
            clips: TimelineSoA::new(),
            transitions: Vec::new(),
            dirty_ranges: Vec::new(),
            next_gen: 1,
        }
    }

    /// Constructs a snapshot from deserialized/interchange parts.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        version: u64,
        name: String,
        fps: RationalFps,
        width: u32,
        height: u32,
        sample_rate: u32,
        media: Vec<MediaRef>,
        tracks: Vec<Track>,
        clips: TimelineSoA,
        transitions: Vec<Transition>,
        dirty_ranges: Vec<TimeRange>,
        next_gen: u32,
    ) -> Self {
        Self {
            version,
            name,
            fps,
            width,
            height,
            sample_rate,
            media,
            tracks,
            clips,
            transitions,
            dirty_ranges,
            next_gen: next_gen.max(1),
        }
    }

    /// Returns the next generation counter that will be assigned to new IDs.
    #[inline]
    pub fn next_generation(&self) -> u32 {
        self.next_gen
    }

    /// Returns a fresh [`MediaId`] that does not collide with any existing media entry.
    #[inline]
    pub fn next_media_id(&self) -> MediaId {
        let next_index = self
            .media
            .iter()
            .map(|m| m.id.index())
            .max()
            .map_or(0, |i| i.saturating_add(1))
            .max(self.media.len() as u32);
        MediaId::new(next_index, self.next_gen)
    }

    /// Allocates and advances the snapshot's monotonic generation counter.
    #[inline]
    pub(crate) fn alloc_generation(&mut self) -> u32 {
        let gen_val = self.next_gen;
        self.next_gen = self.next_gen.wrapping_add(1).max(1);
        gen_val
    }

    /// Registers a media asset on this snapshot prior to freezing it in an `Arc`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_media(
        &mut self,
        name: impl Into<String>,
        path: impl Into<String>,
        duration: Ticks,
        has_video: bool,
        has_audio: bool,
        width: u32,
        height: u32,
    ) -> MediaId {
        let id = MediaId::new(self.media.len() as u32, self.alloc_generation());
        self.media.push(MediaRef {
            id,
            name: name.into(),
            path: path.into(),
            duration,
            has_video,
            has_audio,
            width,
            height,
        });
        id
    }

    /// Registers a track on this snapshot prior to freezing it in an `Arc`.
    pub(crate) fn push_track(&mut self, kind: TrackKind, name: impl Into<String>) -> TrackId {
        let id = TrackId::new(self.tracks.len() as u32, self.alloc_generation());
        self.tracks.push(Track {
            id,
            kind,
            name: name.into(),
            muted: false,
            solo: false,
            locked: false,
        });
        id
    }

    /// Appends a clip on this snapshot prior to freezing it in an `Arc`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_clip(
        &mut self,
        track: TrackId,
        media: MediaId,
        start: Ticks,
        duration: Ticks,
        source_in: Ticks,
        name: impl Into<String>,
        color_rgba: [u8; 4],
        flags: ClipFlags,
    ) -> ClipId {
        let id = ClipId::new(self.clips.len() as u32, self.alloc_generation());
        self.clips.push_raw(
            id,
            start,
            duration,
            source_in,
            media,
            track,
            flags,
            1.0,
            1.0,
            ClipMeta {
                name: name.into(),
                color_rgba,
                effects: Vec::new(),
                vpaint_link: None,
            },
        );
        id
    }

    /// Appends a transition on this snapshot prior to freezing it in an `Arc`.
    pub(crate) fn push_transition(
        &mut self,
        track: TrackId,
        from_clip: ClipId,
        to_clip: ClipId,
        kind: TransitionKind,
        duration: Ticks,
    ) -> TransitionId {
        let id = TransitionId::new(self.transitions.len() as u32, self.alloc_generation());
        self.transitions.push(Transition {
            id,
            track,
            from_clip,
            to_clip,
            kind,
            duration,
        });
        id
    }

    /// Returns the maximum end timestamp across all clips, or [`Ticks::ZERO`] if empty.
    pub fn total_duration(&self) -> Ticks {
        let mut max_end = Ticks::ZERO;
        for i in 0..self.clips.len() {
            let end = self.clips.clip_range(i).end();
            if end > max_end {
                max_end = end;
            }
        }
        max_end
    }

    /// Looks up a track by its [`TrackId`].
    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    /// Returns the index of a track in `self.tracks` by its [`TrackId`].
    pub fn track_index(&self, id: TrackId) -> Option<usize> {
        self.tracks.iter().position(|t| t.id == id)
    }

    /// Looks up a media reference by its [`MediaId`].
    pub fn media(&self, id: MediaId) -> Option<&MediaRef> {
        self.media.iter().find(|m| m.id == id)
    }

    /// Returns the total number of clips across all tracks.
    #[inline]
    pub fn clip_count(&self) -> usize {
        self.clips.len()
    }

    /// Returns the number of video tracks.
    pub fn video_track_count(&self) -> usize {
        self.tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video)
            .count()
    }

    /// Returns the number of audio tracks.
    pub fn audio_track_count(&self) -> usize {
        self.tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Audio)
            .count()
    }

    /// Validates snapshot-wide structural, referential, and SoA invariants.
    pub fn validate_invariants(&self) -> Result<(), ModelError> {
        if !self.fps.is_valid() {
            return Err(ModelError::InvalidFps(self.fps));
        }
        if self.width == 0 || self.height == 0 {
            return Err(ModelError::InvalidDimensions {
                width: self.width,
                height: self.height,
            });
        }
        if self.sample_rate == 0 {
            return Err(ModelError::InvalidSampleRate(self.sample_rate));
        }

        let mut media_ids = HashSet::with_capacity(self.media.len());
        for m in &self.media {
            if !media_ids.insert(m.id) {
                return Err(ModelError::DuplicateMediaId(m.id));
            }
        }

        let mut track_ids = HashSet::with_capacity(self.tracks.len());
        for t in &self.tracks {
            if !track_ids.insert(t.id) {
                return Err(ModelError::DuplicateTrackId(t.id));
            }
        }

        self.clips.validate_invariants()?;

        for i in 0..self.clips.len() {
            let track = self.clips.clip_track[i];
            if !track_ids.contains(&track) {
                return Err(ModelError::TrackNotFound(track));
            }
            let media = self.clips.clip_media[i];
            if !media_ids.contains(&media) {
                return Err(ModelError::MediaNotFound(media));
            }
        }

        let mut transition_ids = HashSet::with_capacity(self.transitions.len());
        for tr in &self.transitions {
            if !transition_ids.insert(tr.id) {
                return Err(ModelError::DuplicateTransitionId(tr.id));
            }
            if !track_ids.contains(&tr.track) {
                return Err(ModelError::TrackNotFound(tr.track));
            }
            if tr.from_clip == tr.to_clip {
                return Err(ModelError::InvalidTransition(format!(
                    "transition {} references the same clip {}",
                    tr.id, tr.from_clip
                )));
            }
            if tr.duration.0 <= 0 {
                return Err(ModelError::InvalidTransition(format!(
                    "transition {} has non-positive duration {}",
                    tr.id, tr.duration
                )));
            }
            let from_idx = self
                .clips
                .find_index(tr.from_clip)
                .ok_or(ModelError::ClipNotFound(tr.from_clip))?;
            let to_idx = self
                .clips
                .find_index(tr.to_clip)
                .ok_or(ModelError::ClipNotFound(tr.to_clip))?;
            if self.clips.clip_track[from_idx] != tr.track
                || self.clips.clip_track[to_idx] != tr.track
            {
                return Err(ModelError::InvalidTransition(format!(
                    "transition {} clips must reside on track {}",
                    tr.id, tr.track
                )));
            }
        }

        Ok(())
    }
}
