//! OTIO-inspired JSON interchange separated cleanly from runtime SoA storage.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::ids::{ClipFlags, ClipId, MediaId, TrackId};
use crate::time::{RationalFps, Ticks};
use crate::timeline::{
    ClipMeta, EffectInstance, MediaRef, ModelError, TimelineSnapshot, TimelineSoA, Track,
    TrackKind, Transition, VpaintClipLink,
};

/// Current JSON project interchange schema identifier.
pub const PROJECT_SCHEMA_VERSION: &str = "vpaint-video-project/0.1";

/// Serializable OTIO-inspired project file representation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub schema: String,
    pub version: u64,
    pub name: String,
    pub fps: RationalFps,
    pub width: u32,
    pub height: u32,
    pub sample_rate: u32,
    pub next_gen: u32,
    pub media: Vec<MediaRef>,
    pub tracks: Vec<TrackEntry>,
    pub transitions: Vec<Transition>,
}

/// Interchange representation of a single track containing its ordered clips.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackEntry {
    pub id: TrackId,
    pub kind: TrackKind,
    pub name: String,
    pub muted: bool,
    pub solo: bool,
    pub locked: bool,
    pub clips: Vec<ClipEntry>,
}

/// Interchange AoS representation of a single clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipEntry {
    pub id: ClipId,
    pub media: MediaId,
    pub name: String,
    pub start: Ticks,
    pub duration: Ticks,
    pub source_in: Ticks,
    pub flags: ClipFlags,
    pub gain: f32,
    pub opacity: f32,
    pub color_rgba: [u8; 4],
    pub effects: Vec<EffectInstance>,
    pub vpaint_link: Option<VpaintClipLink>,
}

/// Converts a runtime [`TimelineSnapshot`] into an interchange [`ProjectFile`].
pub fn to_project_file(snapshot: &TimelineSnapshot) -> ProjectFile {
    let mut tracks = Vec::with_capacity(snapshot.tracks.len());
    for track in &snapshot.tracks {
        let mut clips = Vec::new();
        for i in 0..snapshot.clips.len() {
            if snapshot.clips.clip_track[i] == track.id {
                let meta = &snapshot.clips.clip_meta[i];
                clips.push(ClipEntry {
                    id: snapshot.clips.clip_id[i],
                    media: snapshot.clips.clip_media[i],
                    name: meta.name.clone(),
                    start: snapshot.clips.clip_start[i],
                    duration: snapshot.clips.clip_duration[i],
                    source_in: snapshot.clips.clip_source_in[i],
                    flags: snapshot.clips.clip_flags[i],
                    gain: snapshot.clips.clip_gain[i],
                    opacity: snapshot.clips.clip_opacity[i],
                    color_rgba: meta.color_rgba,
                    effects: meta.effects.clone(),
                    vpaint_link: meta.vpaint_link.clone(),
                });
            }
        }
        clips.sort_by_key(|c| (c.start, c.id));
        tracks.push(TrackEntry {
            id: track.id,
            kind: track.kind,
            name: track.name.clone(),
            muted: track.muted,
            solo: track.solo,
            locked: track.locked,
            clips,
        });
    }

    ProjectFile {
        schema: PROJECT_SCHEMA_VERSION.to_owned(),
        version: snapshot.version,
        name: snapshot.name.clone(),
        fps: snapshot.fps,
        width: snapshot.width,
        height: snapshot.height,
        sample_rate: snapshot.sample_rate,
        next_gen: snapshot.next_generation(),
        media: snapshot.media.clone(),
        tracks,
        transitions: snapshot.transitions.clone(),
    }
}

/// Converts an interchange [`ProjectFile`] into a validated runtime [`TimelineSnapshot`].
pub fn from_project_file(file: &ProjectFile) -> Result<Arc<TimelineSnapshot>, ModelError> {
    if file.schema != PROJECT_SCHEMA_VERSION {
        return Err(ModelError::Serialization(format!(
            "unsupported schema `{}` (expected `{}`)",
            file.schema, PROJECT_SCHEMA_VERSION
        )));
    }

    let mut max_gen = file.next_gen.saturating_sub(1);
    for m in &file.media {
        max_gen = max_gen.max(m.id.generation());
    }
    for tr in &file.transitions {
        max_gen = max_gen.max(tr.id.generation());
    }

    let mut tracks = Vec::with_capacity(file.tracks.len());
    let mut clips = TimelineSoA::new();
    for entry in &file.tracks {
        max_gen = max_gen.max(entry.id.generation());
        tracks.push(Track {
            id: entry.id,
            kind: entry.kind,
            name: entry.name.clone(),
            muted: entry.muted,
            solo: entry.solo,
            locked: entry.locked,
        });
        for c in &entry.clips {
            max_gen = max_gen.max(c.id.generation());
            clips.push_raw(
                c.id,
                c.start,
                c.duration,
                c.source_in,
                c.media,
                entry.id,
                c.flags,
                c.gain,
                c.opacity,
                ClipMeta {
                    name: c.name.clone(),
                    color_rgba: c.color_rgba,
                    effects: c.effects.clone(),
                    vpaint_link: c.vpaint_link.clone(),
                },
            );
        }
    }

    let next_gen = file.next_gen.max(max_gen.wrapping_add(1)).max(1);
    let snapshot = TimelineSnapshot::from_parts(
        file.version,
        file.name.clone(),
        file.fps,
        file.width,
        file.height,
        file.sample_rate,
        file.media.clone(),
        tracks,
        clips,
        file.transitions.clone(),
        Vec::new(),
        next_gen,
    );
    snapshot.validate_invariants()?;
    Ok(Arc::new(snapshot))
}

/// Serializes a [`TimelineSnapshot`] to pretty-printed OTIO-inspired JSON.
pub fn to_json(snapshot: &TimelineSnapshot) -> Result<String, ModelError> {
    let file = to_project_file(snapshot);
    serde_json::to_string_pretty(&file).map_err(|e| ModelError::Serialization(e.to_string()))
}

/// Deserializes and validates a [`TimelineSnapshot`] from JSON.
pub fn from_json(json: &str) -> Result<Arc<TimelineSnapshot>, ModelError> {
    let file: ProjectFile =
        serde_json::from_str(json).map_err(|e| ModelError::Serialization(e.to_string()))?;
    from_project_file(&file)
}
