//! Live "Edit in vpaint" session bridge with versioned snapshots and targeted cache invalidation.

use std::collections::HashMap;

use vpaint_video_cache::{BudgetLru, CacheKey, CacheLevel};
use vpaint_video_model::{
    ClipId, MediaId, ModelError, Ticks, TimeRange, TimelineCommand, TimelineSnapshot,
    VpaintClipLink,
};

use crate::playback::EngineError;

/// Versioned edit notification emitted by a live `vpaint` editing session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionUpdate {
    pub session_id: String,
    pub clip_id: ClipId,
    pub document_path: String,
    pub document_version: u64,
    pub dirty_range: TimeRange,
}

/// Outcome of applying a [`SessionUpdate`] through [`SessionBridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionUpdateStatus {
    /// Update was strictly newer than the last applied revision and cache was invalidated.
    Accepted { invalidated_entries: usize },
    /// Update had a version `<=` the currently applied revision and was ignored.
    RejectedStale {
        current_version: u64,
        received_version: u64,
    },
    /// No link is registered for the target `clip_id`.
    ClipNotFound,
}

/// Coordinates live round-trip edits between `vpaint` documents and timeline clips.
#[derive(Clone, Debug)]
pub struct SessionBridge {
    session_id: String,
    links: HashMap<ClipId, VpaintClipLink>,
    clip_media: HashMap<ClipId, MediaId>,
}

impl Default for SessionBridge {
    fn default() -> Self {
        Self::new("default-session")
    }
}

impl SessionBridge {
    /// Creates a new bridge tagged with `session_id`.
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            links: HashMap::new(),
            clip_media: HashMap::new(),
        }
    }

    /// Returns the bridge's session identifier.
    #[inline]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Registers or replaces the live link for `clip`.
    pub fn link_clip(&mut self, clip: ClipId, link: VpaintClipLink) {
        self.links.insert(clip, link);
    }

    /// Registers a live link for `clip` along with its backing [`MediaId`] for precise
    /// L1/L2/L3 cache invalidation.
    pub fn link_clip_with_media(&mut self, clip: ClipId, media: MediaId, link: VpaintClipLink) {
        self.clip_media.insert(clip, media);
        self.links.insert(clip, link);
    }

    /// Removes the link associated with `clip`, if present.
    pub fn unlink_clip(&mut self, clip: ClipId) -> Option<VpaintClipLink> {
        self.clip_media.remove(&clip);
        self.links.remove(&clip)
    }

    /// Returns the currently tracked [`VpaintClipLink`] for `clip`.
    pub fn link(&self, clip: ClipId) -> Option<&VpaintClipLink> {
        self.links.get(&clip)
    }

    /// Returns the number of linked clips currently tracked.
    #[inline]
    pub fn linked_count(&self) -> usize {
        self.links.len()
    }

    /// Validates and applies a versioned [`SessionUpdate`], invalidating only affected
    /// entries in `cache` while leaving unrelated cached frames untouched.
    pub fn apply_update<V>(
        &mut self,
        update: &SessionUpdate,
        cache: &mut BudgetLru<CacheKey, V>,
    ) -> SessionUpdateStatus {
        let Some(link) = self.links.get_mut(&update.clip_id) else {
            return SessionUpdateStatus::ClipNotFound;
        };

        if update.document_version <= link.document_version {
            return SessionUpdateStatus::RejectedStale {
                current_version: link.document_version,
                received_version: update.document_version,
            };
        }

        link.document_version = update.document_version;
        if !update.document_path.is_empty() {
            link.document_path.clone_from(&update.document_path);
        }

        let effective_dirty = if !update.dirty_range.is_empty() {
            update.dirty_range
        } else {
            TimeRange::from_start_end(link.source_in, link.source_out)
        };

        let target_media = self.clip_media.get(&update.clip_id).copied();
        let target_clip_key = clip_id_to_u64(update.clip_id);

        let invalidated_entries = cache.invalidate_matching(|key| {
            let in_range =
                effective_dirty.is_empty() || effective_dirty.contains(Ticks(key.frame_or_tick));
            if !in_range {
                return false;
            }
            match key.level {
                CacheLevel::L0Composite => true,
                CacheLevel::L1DecodedFrame | CacheLevel::L2RenderTile | CacheLevel::L3DiskProxy => {
                    if let Some(mid) = target_media {
                        key.media_id == media_id_to_u64(mid)
                    } else {
                        key.media_id == target_clip_key
                    }
                }
            }
        });

        SessionUpdateStatus::Accepted {
            invalidated_entries,
        }
    }

    /// Builds a [`TimelineCommand::LinkVpaintEdit`] command linking `clip_id` to `document_path`.
    pub fn request_edit_link(
        &self,
        snapshot: &TimelineSnapshot,
        clip_id: ClipId,
        document_path: &str,
    ) -> Result<TimelineCommand, EngineError> {
        let clip_idx = snapshot
            .clips
            .find_index(clip_id)
            .ok_or(EngineError::Model(ModelError::ClipNotFound(clip_id)))?;
        let source_in = snapshot.clips.clip_source_in[clip_idx];
        let duration = snapshot.clips.clip_duration[clip_idx];
        let source_out = source_in.saturating_add(duration);
        let document_version = self
            .links
            .get(&clip_id)
            .or(snapshot.clips.clip_meta[clip_idx].vpaint_link.as_ref())
            .map_or(1, |l| l.document_version);

        Ok(TimelineCommand::LinkVpaintEdit {
            clip: clip_id,
            link: VpaintClipLink {
                document_path: document_path.to_owned(),
                document_version,
                source_in,
                source_out,
            },
        })
    }
}

/// Packs a [`MediaId`] into the `u64` key space used by [`CacheKey::media_id`].
#[inline]
pub const fn media_id_to_u64(id: MediaId) -> u64 {
    ((id.generation() as u64) << 32) | (id.index() as u64)
}

/// Packs a [`ClipId`] into a collision-free `u64` identifier.
#[inline]
pub const fn clip_id_to_u64(id: ClipId) -> u64 {
    ((id.generation() as u64) << 32) | (id.index() as u64)
}
