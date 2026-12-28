//! Headless playback engine coordinating model history, schedule, audio clock, cache,
//! media decoders, session bridge, and background scheduler.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use thiserror::Error;
use vpaint_video_audio::{
    AudioClipRef, AudioMasterClock, AudioTrackState, Peak, RingProducer, mix_interleaved_stereo,
    synthetic_peaks,
};
use vpaint_video_cache::{
    BudgetLru, CacheKey, DiskProxyCache, FrameView, TILE_SIZE, TileFormat, TileHandle, TilePool,
};
use vpaint_video_math::{
    FrameTimeHistogram, apply_film_grain_rgba_f32, apply_lift_gamma_gain_rgba_f32,
    gaussian_kernel_1d, separable_gaussian_blur_rgba_f32,
};
use vpaint_video_media::{
    ColorRange, ColorSpace, CpuPlane, DEFAULT_TIMEBASE_TICKS_PER_SEC, DecodedFrame,
    FfmpegVaapiDecoder, FramePayload, GopRingBuffer, HwInteropKind, MediaDecoder, MediaEncoder,
    MediaError, MediaProbeInfo, PixelFormat, SyntheticMediaDecoder, SyntheticScene, VideoFrameMeta,
    nv12_or_yuv420p_to_rgba8,
};
use vpaint_video_model::{
    ClipFlags, ClipId, CommandHistory, MediaId, MediaRef, ModelError, TIMEBASE_HZ, Ticks,
    TimeRange, TimelineCommand, TimelineSnapshot, TrackKind, TransitionKind, demo_timeline,
    ticks_to_samples,
};

use crate::ipc::IpcSessionServer;
use crate::schedule::{CompiledSchedule, FramePlan, compile_schedule};
use crate::scheduler::{CancellationToken, JobPoolKind, JobPriority, JobScheduler};
use crate::session::{SessionBridge, SessionUpdateStatus};

const DEFAULT_FRAME_CACHE_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_TILE_POOL_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_L2_TILE_CACHE_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_GOP_RING_CAPACITY: usize = 16;
const DEFAULT_HISTORY_CAPACITY: usize = 128;
const DEFAULT_SYNTHETIC_WIDTH: u32 = 320;
const DEFAULT_SYNTHETIC_HEIGHT: u32 = 180;
const DEFAULT_WAVEFORM_BINS_PER_SEC: usize = 8;
const DEMO_AUDIO_LOOP_SECS: usize = 2;

/// Errors surfaced by [`PlaybackEngine`] and [`SessionBridge`].
#[derive(Debug, Error)]
pub enum EngineError {
    /// Timeline validation or command execution error.
    #[error(transparent)]
    Model(#[from] ModelError),
    /// Media probing, seeking, or decoding error.
    #[error(transparent)]
    Media(#[from] MediaError),
    /// No decoder was registered for the requested media asset.
    #[error("no media decoder registered for {0}")]
    MissingDecoder(MediaId),
    /// Unix-domain-socket IPC transport or framing error.
    #[error("IPC error: {0}")]
    Ipc(String),
}

/// Headless NLE engine owning timeline history, compiled schedule, master clock,
/// multi-level caches, session bridge, scheduler, decoders, audio mixer feed,
/// waveform peaks, and frame-time telemetry.
pub struct PlaybackEngine {
    history: CommandHistory,
    schedule: CompiledSchedule,
    clock: AudioMasterClock,
    frame_cache: BudgetLru<CacheKey, Vec<u8>>,
    gop_rings: HashMap<MediaId, GopRingBuffer>,
    tile_pool: TilePool,
    l2_tile_cache: BudgetLru<CacheKey, FrameView>,
    l2_tile_handles: HashMap<CacheKey, Vec<TileHandle>>,
    disk_cache: Option<DiskProxyCache>,
    session: SessionBridge,
    scheduler: JobScheduler,
    active_prefetch_tokens: Vec<CancellationToken>,
    decoders: HashMap<MediaId, Box<dyn MediaDecoder>>,
    waveform_cache: HashMap<ClipId, Vec<Peak>>,
    audio_producer: Option<RingProducer<f32>>,
    audio_clip_buffers: HashMap<ClipId, Vec<f32>>,
    audio_tracks_scratch: Vec<AudioTrackState>,
    frame_metrics: FrameTimeHistogram,
    looped: bool,
    frame_plan_scratch: FramePlan,
    fx_f32_buf: Vec<f32>,
    fx_scratch_buf: Vec<f32>,
}

impl PlaybackEngine {
    /// Creates a headless engine seeded with the reference `demo_timeline()`.
    ///
    /// Registers deterministic [`SyntheticMediaDecoder`]s for every media asset,
    /// precomputes waveform peaks, and seeds stereo audio clip buffers.
    pub fn new_demo() -> Self {
        let snapshot = demo_timeline();
        let mut engine = Self::from_snapshot(snapshot);
        engine.register_demo_decoders();
        engine.precompute_audio_waveforms();
        engine.precompute_audio_clip_buffers();
        engine
    }

    /// Creates a headless engine rooted at an arbitrary [`TimelineSnapshot`].
    pub fn from_snapshot(snapshot: Arc<TimelineSnapshot>) -> Self {
        let sample_rate = snapshot.sample_rate;
        let schedule = compile_schedule(&snapshot);
        Self {
            history: CommandHistory::new(snapshot, DEFAULT_HISTORY_CAPACITY),
            schedule,
            clock: AudioMasterClock::new(sample_rate),
            frame_cache: BudgetLru::new(DEFAULT_FRAME_CACHE_BYTES),
            gop_rings: HashMap::new(),
            tile_pool: TilePool::new(DEFAULT_TILE_POOL_BYTES),
            l2_tile_cache: BudgetLru::new(DEFAULT_L2_TILE_CACHE_BYTES),
            l2_tile_handles: HashMap::new(),
            disk_cache: None,
            session: SessionBridge::default(),
            scheduler: JobScheduler::default(),
            active_prefetch_tokens: Vec::new(),
            decoders: HashMap::new(),
            waveform_cache: HashMap::new(),
            audio_producer: None,
            audio_clip_buffers: HashMap::new(),
            audio_tracks_scratch: Vec::new(),
            frame_metrics: FrameTimeHistogram::new(),
            looped: false,
            frame_plan_scratch: FramePlan::new(),
            fx_f32_buf: Vec::new(),
            fx_scratch_buf: Vec::new(),
        }
    }

    /// Returns the active immutable [`TimelineSnapshot`].
    #[inline]
    pub fn snapshot(&self) -> &Arc<TimelineSnapshot> {
        self.history.current()
    }

    /// Returns the compiled schedule for the active snapshot.
    #[inline]
    pub fn schedule(&self) -> &CompiledSchedule {
        &self.schedule
    }

    /// Returns a shared reference to the live session bridge.
    #[inline]
    pub fn session(&self) -> &SessionBridge {
        &self.session
    }

    /// Returns a mutable reference to the live session bridge.
    #[inline]
    pub fn session_mut(&mut self) -> &mut SessionBridge {
        &mut self.session
    }

    /// Returns a shared reference to the background job scheduler.
    #[inline]
    pub fn scheduler(&self) -> &JobScheduler {
        &self.scheduler
    }

    /// Attaches an L3 persistent disk proxy cache.
    pub fn attach_disk_cache(&mut self, cache: DiskProxyCache) {
        self.disk_cache = Some(cache);
    }

    /// Returns `true` when an L3 persistent disk proxy cache is attached.
    #[inline]
    pub fn has_disk_cache(&self) -> bool {
        self.disk_cache.is_some()
    }

    /// Attaches a lock-free SPSC ring buffer producer to receive mixed stereo audio frames.
    pub fn attach_audio_producer(&mut self, producer: RingProducer<f32>) {
        self.audio_producer = Some(producer);
    }

    /// Returns a shared reference to the frame-time latency histogram.
    #[inline]
    pub fn frame_metrics(&self) -> &FrameTimeHistogram {
        &self.frame_metrics
    }

    /// Returns the cancellation tokens belonging to the most recent prefetch batch.
    #[inline]
    pub fn active_prefetch_tokens(&self) -> &[CancellationToken] {
        &self.active_prefetch_tokens
    }

    /// Returns a cloned handle sharing the engine's exact atomic [`AudioMasterClock`].
    #[inline]
    pub fn clock(&self) -> AudioMasterClock {
        self.clock.clone()
    }

    /// Registers or replaces a decoder for `media_id`.
    pub fn register_decoder(&mut self, media_id: MediaId, decoder: Box<dyn MediaDecoder>) {
        self.gop_rings.remove(&media_id);
        self.decoders.insert(media_id, decoder);
    }

    /// Opens `path` via [`FfmpegVaapiDecoder`], probes its stream metadata, registers a new
    /// [`MediaRef`] and appends a clip on the bottom-most unlocked video track (preferring `V1`).
    ///
    /// On error, the timeline snapshot and decoder table remain unmodified.
    pub fn import_media_file(&mut self, path: &Path) -> Result<ClipId, EngineError> {
        let decoder = FfmpegVaapiDecoder::open(path)?;
        let probe = decoder.probe()?;

        let (track_id, start, media_id, one_frame_ticks) = {
            let snap = self.snapshot();
            let track_id = snap
                .tracks
                .iter()
                .rev()
                .find(|t| t.kind == TrackKind::Video && !t.locked)
                .map(|t| t.id)
                .ok_or_else(|| {
                    EngineError::Media(MediaError::Backend(
                        "no unlocked video track available".to_string(),
                    ))
                })?;

            let mut max_end = Ticks::ZERO;
            for i in 0..snap.clips.len() {
                if snap.clips.clip_track[i] == track_id {
                    max_end = max_end.max(snap.clips.clip_range(i).end());
                }
            }

            let media_id = snap.next_media_id();
            let one_frame_ticks = snap.fps.frame_to_ticks(1).max(Ticks(1));
            (track_id, max_end, media_id, one_frame_ticks)
        };

        let probed_ticks = if probe.duration_ticks > 0 {
            ((i128::from(probe.duration_ticks) * i128::from(TIMEBASE_HZ))
                / i128::from(DEFAULT_TIMEBASE_TICKS_PER_SEC))
            .clamp(1, i128::from(i64::MAX)) as i64
        } else {
            0
        };
        let duration = Ticks(probed_ticks).max(one_frame_ticks);

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let media_ref = MediaRef {
            id: media_id,
            name: name.clone(),
            path: path.to_string_lossy().into_owned(),
            duration,
            has_video: true,
            has_audio: probe.sample_rate > 0 && probe.channels > 0,
            width: probe.width,
            height: probe.height,
        };

        self.execute(TimelineCommand::AddMedia(media_ref))?;

        let add_clip = TimelineCommand::AddClip {
            track: track_id,
            media: media_id,
            start,
            duration,
            source_in: Ticks::ZERO,
            name,
            color_rgba: [66, 133, 214, 255],
            flags: ClipFlags::NONE,
        };
        let next = match self.execute(add_clip) {
            Ok(snap) => snap,
            Err(err) => {
                let _ = self.undo();
                return Err(err);
            }
        };

        let clip_id = *next.clips.clip_id.last().ok_or_else(|| {
            EngineError::Media(MediaError::Backend(
                "AddClip did not append a clip".to_string(),
            ))
        })?;

        self.gop_rings.remove(&media_id);
        self.decoders.insert(media_id, Box::new(decoder));
        Ok(clip_id)
    }

    /// Executes an editing command, updates the compiled schedule, and invalidates
    /// cache entries overlapping the resulting dirty ranges.
    pub fn execute(&mut self, cmd: TimelineCommand) -> Result<Arc<TimelineSnapshot>, EngineError> {
        let next = self.history.execute(&cmd)?;
        if let TimelineCommand::LinkVpaintEdit { clip, link } = &cmd {
            if let Some(row) = next.clips.find_index(*clip) {
                let media_id = next.clips.clip_media[row];
                self.session
                    .link_clip_with_media(*clip, media_id, link.clone());
            } else {
                self.session.link_clip(*clip, link.clone());
            }
        }
        self.schedule = compile_schedule(&next);
        if !next.dirty_ranges.is_empty() {
            let dirty = next.dirty_ranges.clone();
            self.invalidate_ranges(&dirty);
        }
        self.clamp_clock_to_duration();
        Ok(next)
    }

    /// Undoes the last command, recompiling the schedule if state changed.
    pub fn undo(&mut self) -> bool {
        let prev_dirty = self.history.current().dirty_ranges.clone();
        if let Some(restored) = self.history.undo() {
            self.schedule = compile_schedule(&restored);
            self.invalidate_ranges(&prev_dirty);
            self.clamp_clock_to_duration();
            true
        } else {
            false
        }
    }

    /// Redoes the last undone command, recompiling the schedule if state changed.
    pub fn redo(&mut self) -> bool {
        if let Some(restored) = self.history.redo() {
            self.schedule = compile_schedule(&restored);
            let dirty = restored.dirty_ranges.clone();
            self.invalidate_ranges(&dirty);
            self.clamp_clock_to_duration();
            true
        } else {
            false
        }
    }

    /// Returns `true` if [`Self::undo`] can revert a revision.
    #[inline]
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Returns `true` if [`Self::redo`] can re-apply a revision.
    #[inline]
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Starts playback.
    #[inline]
    pub fn play(&self) {
        self.clock.play();
    }

    /// Pauses playback.
    #[inline]
    pub fn pause(&self) {
        self.clock.pause();
    }

    /// Toggles between playing and paused states.
    #[inline]
    pub fn toggle_play(&self) {
        if self.clock.is_playing() {
            self.clock.pause();
        } else {
            self.clock.play();
        }
    }

    /// Returns `true` while the transport is playing.
    #[inline]
    pub fn is_playing(&self) -> bool {
        self.clock.is_playing()
    }

    /// Cancels all in-flight and queued prefetch jobs created by [`Self::prefetch_around_playhead`].
    pub fn cancel_pending_prefetch(&mut self) {
        for token in self.active_prefetch_tokens.drain(..) {
            token.cancel();
        }
    }

    /// Schedules asynchronous prefetch jobs around the current playhead.
    ///
    /// Cancels any previous prefetch batch first, submits near-forward frames (`+1`, `+2`)
    /// at [`JobPriority::VisiblePreview`], and remaining frames within `±radius_frames` at
    /// [`JobPriority::BackgroundRender`] on [`JobPoolKind::Background`].
    pub fn prefetch_around_playhead(&mut self, radius_frames: i64) {
        self.cancel_pending_prefetch();
        if radius_frames <= 0 {
            return;
        }

        let cur_frame = self.current_frame();
        let max_frame = self.schedule.fps.ticks_to_frame(self.total_duration());
        let mut plan = FramePlan::new();

        // Schedule near-forward frames first at VisiblePreview priority, then the rest.
        for offset in [1_i64, 2_i64] {
            if offset > radius_frames {
                continue;
            }
            let target_frame = cur_frame.saturating_add(offset);
            if target_frame < 0 || target_frame > max_frame {
                continue;
            }
            let target_ticks = self.schedule.fps.frame_to_ticks(target_frame);
            self.schedule.evaluate_frame_into(target_ticks, &mut plan);
            let layer_count = plan.video_layers.len();
            let handle = self.scheduler.submit(
                JobPriority::VisiblePreview,
                JobPoolKind::Background,
                move |token| {
                    if token.is_cancelled() {
                        return;
                    }
                    for _ in 0..layer_count {
                        if token.is_cancelled() {
                            return;
                        }
                        std::hint::black_box(target_ticks.0);
                    }
                },
            );
            self.active_prefetch_tokens.push(handle.cancel);
        }

        for offset in -radius_frames..=radius_frames {
            if offset == 0 || offset == 1 || offset == 2 {
                continue;
            }
            let target_frame = cur_frame.saturating_add(offset);
            if target_frame < 0 || target_frame > max_frame {
                continue;
            }
            let target_ticks = self.schedule.fps.frame_to_ticks(target_frame);
            self.schedule.evaluate_frame_into(target_ticks, &mut plan);
            let layer_count = plan.video_layers.len();
            let handle = self.scheduler.submit(
                JobPriority::BackgroundRender,
                JobPoolKind::Background,
                move |token| {
                    if token.is_cancelled() {
                        return;
                    }
                    for _ in 0..layer_count {
                        if token.is_cancelled() {
                            return;
                        }
                        std::hint::black_box(target_ticks.0);
                    }
                },
            );
            self.active_prefetch_tokens.push(handle.cancel);
        }
    }

    /// Seeks the playhead to `ticks`, clamped to `[0, total_duration]`,
    /// cancelling any stale pending prefetch jobs.
    pub fn seek_ticks(&mut self, ticks: Ticks) {
        self.cancel_pending_prefetch();
        let clamped = ticks.max(Ticks::ZERO).min(self.total_duration());
        self.clock.seek_ticks(clamped.0, TIMEBASE_HZ);
    }

    /// Seeks the playhead to the given integer frame index at the timeline's frame rate.
    pub fn seek_frame(&mut self, frame: i64) {
        let ticks = self.schedule.fps.frame_to_ticks(frame);
        self.seek_ticks(ticks);
    }

    /// Steps the playhead forward or backward by `delta` frames.
    pub fn step_frames(&mut self, delta: i64) {
        let next = self.current_frame().saturating_add(delta);
        self.seek_frame(next);
    }

    /// Returns the current playhead timestamp in timeline ticks.
    #[inline]
    pub fn current_ticks(&self) -> Ticks {
        Ticks(self.clock.current_ticks(TIMEBASE_HZ))
    }

    /// Returns the current playhead position in sequence frames.
    #[inline]
    pub fn current_frame(&self) -> i64 {
        self.schedule.fps.ticks_to_frame(self.current_ticks())
    }

    /// Returns the total timeline duration in ticks.
    #[inline]
    pub fn total_duration(&self) -> Ticks {
        self.schedule.total_duration
    }

    /// Enables or disables automatic loop-back when playback reaches the end.
    #[inline]
    pub fn set_looped(&mut self, looped: bool) {
        self.looped = looped;
    }

    /// Returns whether looped playback is enabled.
    #[inline]
    pub fn is_looped(&self) -> bool {
        self.looped
    }

    /// Advances the master clock by `dt_secs` while playing.
    ///
    /// Wraps to `0` at end-of-timeline when looped, or clamps and pauses otherwise.
    pub fn advance_by_seconds(&mut self, dt_secs: f64) {
        if !self.is_playing() || !dt_secs.is_finite() || dt_secs <= 0.0 {
            return;
        }
        let sr = self.clock.sample_rate();
        let delta_samples = (dt_secs * f64::from(sr)).round() as i64;
        if delta_samples <= 0 {
            return;
        }
        self.clock.advance_samples(delta_samples);

        let total = self.total_duration();
        if total.0 <= 0 {
            self.clock.seek_samples(0);
            if !self.looped {
                self.clock.pause();
            }
            return;
        }

        let total_samples = ticks_to_samples(total, sr).max(1);
        let pos = self.clock.current_samples();
        if pos >= total_samples {
            if self.looped {
                self.clock.seek_samples(pos.rem_euclid(total_samples));
            } else {
                self.clock.seek_samples(total_samples);
                self.clock.pause();
            }
        }
    }

    /// Mixes active audio clips at the given timeline timestamp into interleaved
    /// stereo `out_lr` (`[L, R, L, R, ...]`) without touching the master clock
    /// or pushing to any attached [`RingProducer`].
    ///
    /// Returns the number of stereo frames written (`out_lr.len() / 2`).
    fn mix_audio_window_at(&mut self, ticks: Ticks, out_lr: &mut [f32]) -> usize {
        let frames = out_lr.len() / 2;
        if frames == 0 {
            out_lr.fill(0.0);
            return 0;
        }
        let stereo_len = frames * 2;
        if out_lr.len() > stereo_len {
            out_lr[stereo_len] = 0.0;
        }

        let sr = self.clock.sample_rate();
        self.schedule
            .evaluate_frame_into(ticks, &mut self.frame_plan_scratch);

        self.audio_tracks_scratch.clear();
        for trk in self.schedule.tracks() {
            self.audio_tracks_scratch.push(AudioTrackState {
                muted: trk.muted,
                solo: trk.solo,
                gain: 1.0,
            });
        }

        let mut wrapped_storage: Vec<Vec<f32>> = Vec::new();
        let mut active_meta: Vec<(usize, i64, f32, Option<usize>, usize)> = Vec::new();

        for (idx, active) in self.frame_plan_scratch.audio_clips.iter().enumerate() {
            let Some(buf) = self.audio_clip_buffers.get(&active.clip_id) else {
                continue;
            };
            let buf_frames = buf.len() / 2;
            if buf_frames == 0 {
                continue;
            }
            let src_frame =
                ticks_to_samples(active.source_ticks, sr).rem_euclid(buf_frames as i64) as usize;
            if src_frame + frames <= buf_frames {
                active_meta.push((active.track_index, src_frame as i64, active.gain, None, idx));
            } else {
                let mut windowed = Vec::with_capacity(stereo_len);
                for f in 0..frames {
                    let s_idx = ((src_frame + f) % buf_frames) * 2;
                    windowed.push(buf[s_idx]);
                    windowed.push(buf[s_idx + 1]);
                }
                let slot = wrapped_storage.len();
                wrapped_storage.push(windowed);
                active_meta.push((active.track_index, 0, active.gain, Some(slot), idx));
            }
        }

        let mut clip_refs: Vec<AudioClipRef<'_>> = Vec::with_capacity(active_meta.len());
        for (track_index, source_in_sample, gain, wrapped_slot, active_idx) in active_meta {
            let samples_lr: &[f32] = if let Some(slot) = wrapped_slot {
                wrapped_storage[slot].as_slice()
            } else {
                let clip_id = self.frame_plan_scratch.audio_clips[active_idx].clip_id;
                match self.audio_clip_buffers.get(&clip_id) {
                    Some(buf) => buf.as_slice(),
                    None => continue,
                }
            };
            clip_refs.push(AudioClipRef {
                track_index,
                start_sample: 0,
                duration_samples: frames as i64,
                source_in_sample,
                gain,
                fade_in_samples: 0,
                fade_out_samples: 0,
                samples_lr,
            });
        }

        mix_interleaved_stereo(
            &self.audio_tracks_scratch,
            &clip_refs,
            0,
            &mut out_lr[..stereo_len],
            1.0,
        );

        frames
    }

    /// Mixes active audio clips at the current playhead timestamp into interleaved
    /// stereo `out_lr` (`[L, R, L, R, ...]`), pushes to any attached [`RingProducer`],
    /// and advances the master clock by the written frame count while playing.
    ///
    /// Returns the number of stereo frames written (`out_lr.len() / 2`).
    pub fn fill_audio_buffer(&mut self, out_lr: &mut [f32]) -> usize {
        let ticks = self.current_ticks();
        let frames = self.mix_audio_window_at(ticks, out_lr);
        if frames == 0 {
            return 0;
        }
        let stereo_len = frames * 2;

        if let Some(producer) = &mut self.audio_producer {
            let _ = producer.push_slice(&out_lr[..stereo_len]);
        }

        if self.is_playing() {
            self.clock.advance_samples(frames as i64);
        }

        frames
    }

    /// Evaluates the timeline at `ticks` and returns a composited RGBA8 preview buffer
    /// of exact size `out_w * out_h * 4` bytes, backed by the L0 [`BudgetLru`] cache
    /// and L1 per-media [`GopRingBuffer`]s.
    pub fn render_preview_rgba8(&mut self, ticks: Ticks, out_w: u32, out_h: u32) -> Vec<u8> {
        if out_w == 0 || out_h == 0 {
            return Vec::new();
        }
        let start = Instant::now();
        let canvas = self.render_preview_rgba8_inner(ticks, out_w, out_h);
        self.frame_metrics
            .record_us(start.elapsed().as_micros() as u64);
        canvas
    }

    /// Renders (or returns cached) `256×256` [`TileFormat::Rgba8`] tiles backed by the
    /// L2 [`TilePool`] and [`BudgetLru`] tile cache, recording frame-time telemetry.
    pub fn render_preview_tiles(&mut self, ticks: Ticks, out_w: u32, out_h: u32) -> FrameView {
        if out_w == 0 || out_h == 0 {
            return FrameView {
                width: out_w,
                height: out_h,
                format: TileFormat::Rgba8,
                tiles_x: 0,
                tiles_y: 0,
                handles: Vec::new(),
            };
        }

        let start = Instant::now();
        let key = CacheKey::l2_tile(
            0,
            self.schedule.timeline_version,
            0,
            ticks.0,
            out_w,
            out_h,
            0,
            0,
            0,
        );
        if let Some(cached) = self.l2_tile_cache.get(&key) {
            let view = cached.clone();
            self.frame_metrics
                .record_us(start.elapsed().as_micros() as u64);
            return view;
        }

        let rgba = self.render_preview_rgba8_inner(ticks, out_w, out_h);
        let (tiles_x, tiles_y) = FrameView::grid_dims(out_w, out_h);
        let tile_count = (tiles_x as usize) * (tiles_y as usize);
        let tile_bytes = TileFormat::Rgba8.tile_bytes();
        let mut handles = Vec::with_capacity(tile_count);

        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let Some(handle) = self.tile_pool.alloc(TileFormat::Rgba8) else {
                    for h in handles {
                        self.tile_pool.release(h);
                    }
                    self.frame_metrics
                        .record_us(start.elapsed().as_micros() as u64);
                    return FrameView {
                        width: out_w,
                        height: out_h,
                        format: TileFormat::Rgba8,
                        tiles_x: 0,
                        tiles_y: 0,
                        handles: Vec::new(),
                    };
                };

                if let Some(dst_tile) = self.tile_pool.get_mut(handle) {
                    let x0 = (tx * TILE_SIZE) as usize;
                    let y0 = (ty * TILE_SIZE) as usize;
                    let copy_w = ((out_w as usize).saturating_sub(x0)).min(TILE_SIZE as usize);
                    let copy_h = ((out_h as usize).saturating_sub(y0)).min(TILE_SIZE as usize);
                    let src_stride = (out_w as usize) * 4;
                    let dst_stride = (TILE_SIZE as usize) * 4;
                    let row_bytes = copy_w * 4;
                    for row in 0..copy_h {
                        let src_off = (y0 + row) * src_stride + x0 * 4;
                        let dst_off = row * dst_stride;
                        dst_tile[dst_off..dst_off + row_bytes]
                            .copy_from_slice(&rgba[src_off..src_off + row_bytes]);
                    }
                }
                handles.push(handle);
            }
        }

        let view = FrameView {
            width: out_w,
            height: out_h,
            format: TileFormat::Rgba8,
            tiles_x,
            tiles_y,
            handles: handles.clone(),
        };

        let prev_evictions = self.l2_tile_cache.evictions();
        let entry_bytes = tile_count * tile_bytes;
        if let Some(old_handles) = self.l2_tile_handles.insert(key, handles) {
            for h in old_handles {
                self.tile_pool.release(h);
            }
        }
        self.l2_tile_cache.insert(key, view.clone(), entry_bytes);

        if self.l2_tile_cache.evictions() > prev_evictions {
            self.reclaim_evicted_l2_tiles();
        }

        if self.l2_tile_cache.peek(&key).is_none()
            && let Some(skipped_handles) = self.l2_tile_handles.remove(&key)
        {
            for h in skipped_handles {
                self.tile_pool.release(h);
            }
        }

        self.frame_metrics
            .record_us(start.elapsed().as_micros() as u64);
        view
    }

    fn render_preview_rgba8_inner(&mut self, ticks: Ticks, out_w: u32, out_h: u32) -> Vec<u8> {
        let key =
            CacheKey::l0_composite(self.schedule.timeline_version, 0, ticks.0, out_w, out_h, 0);
        if let Some(cached) = self.frame_cache.get(&key) {
            return cached.clone();
        }

        self.schedule
            .evaluate_frame_into(ticks, &mut self.frame_plan_scratch);

        let pixel_count = (out_w as usize) * (out_h as usize);
        let mut canvas = vec![0u8; pixel_count * 4];
        for px in canvas.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }

        // Identify active cross-dissolves so paired layers blend cleanly without darkening.
        let mut dissolve_pairs: Vec<(ClipId, ClipId, f32)> = Vec::new();
        for tr in &self.frame_plan_scratch.transitions {
            if tr.kind == TransitionKind::CrossDissolve {
                dissolve_pairs.push((tr.from_clip, tr.to_clip, tr.progress));
            }
        }

        let layer_count = self.frame_plan_scratch.video_layers.len();
        let mut i = 0;
        while i < layer_count {
            let layer = self.frame_plan_scratch.video_layers[i];
            if i + 1 < layer_count {
                let next_layer = self.frame_plan_scratch.video_layers[i + 1];
                if let Some(&(_, _, progress)) = dissolve_pairs
                    .iter()
                    .find(|(from, to, _)| *from == layer.clip_id && *to == next_layer.clip_id)
                {
                    let from_buf = decode_layer_rgba8(
                        &mut self.decoders,
                        &mut self.gop_rings,
                        layer.media_id,
                        layer.source_ticks,
                    )
                    .map(|(fw, fh, mut fpx)| {
                        self.apply_clip_effects_rgba8(&mut fpx, fw, fh, layer.clip_id, ticks);
                        (fw, fh, fpx)
                    });
                    let to_buf = decode_layer_rgba8(
                        &mut self.decoders,
                        &mut self.gop_rings,
                        next_layer.media_id,
                        next_layer.source_ticks,
                    )
                    .map(|(tw, th, mut tpx)| {
                        self.apply_clip_effects_rgba8(&mut tpx, tw, th, next_layer.clip_id, ticks);
                        (tw, th, tpx)
                    });
                    match (from_buf, to_buf) {
                        (Some((fw, fh, fpx)), Some((tw, th, tpx))) => {
                            blend_cross_dissolve(
                                &mut canvas,
                                out_w,
                                out_h,
                                &fpx,
                                fw,
                                fh,
                                layer.opacity,
                                &tpx,
                                tw,
                                th,
                                next_layer.opacity,
                                progress,
                            );
                        }
                        (Some((fw, fh, fpx)), None) => {
                            blend_scaled_rgba8(
                                &mut canvas,
                                out_w,
                                out_h,
                                &fpx,
                                fw,
                                fh,
                                (layer.opacity * (1.0 - progress)).clamp(0.0, 1.0),
                            );
                        }
                        (None, Some((tw, th, tpx))) => {
                            blend_scaled_rgba8(
                                &mut canvas,
                                out_w,
                                out_h,
                                &tpx,
                                tw,
                                th,
                                (next_layer.opacity * progress).clamp(0.0, 1.0),
                            );
                        }
                        (None, None) => {}
                    }
                    i += 2;
                    continue;
                }
            }

            let alpha = (layer.opacity * layer.mix_factor).clamp(0.0, 1.0);
            if alpha > 0.0
                && let Some((sw, sh, mut spx)) = decode_layer_rgba8(
                    &mut self.decoders,
                    &mut self.gop_rings,
                    layer.media_id,
                    layer.source_ticks,
                )
            {
                self.apply_clip_effects_rgba8(&mut spx, sw, sh, layer.clip_id, ticks);
                blend_scaled_rgba8(&mut canvas, out_w, out_h, &spx, sw, sh, alpha);
            }
            i += 1;
        }

        let size_bytes = canvas.len();
        self.frame_cache.insert(key, canvas.clone(), size_bytes);
        canvas
    }

    /// Applies enabled per-clip SIMD effects in rack order to an RGBA8 frame buffer.
    ///
    /// Early-returns with zero allocations when the clip has no enabled effects.
    fn apply_clip_effects_rgba8(
        &mut self,
        rgba: &mut [u8],
        width: u32,
        height: u32,
        clip_id: ClipId,
        ticks: Ticks,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        let Some(idx) = self.history.current().clips.find_index(clip_id) else {
            return;
        };
        let effects = &self.history.current().clips.clip_meta[idx].effects;
        if !effects.iter().any(|e| e.enabled) {
            return;
        }

        let w = width as usize;
        let h = height as usize;
        let Some(len) = w.checked_mul(h).and_then(|n| n.checked_mul(4)) else {
            return;
        };
        if rgba.len() < len {
            return;
        }

        const INV_255: f32 = 1.0 / 255.0;
        self.fx_f32_buf.resize(len, 0.0);
        for (dst, &src) in self.fx_f32_buf[..len].iter_mut().zip(&rgba[..len]) {
            *dst = f32::from(src) * INV_255;
        }

        let param_or = |params: &[(String, f32)], name: &str, default: f32| -> f32 {
            params
                .iter()
                .find(|(k, _)| k == name)
                .map_or(default, |(_, v)| if v.is_finite() { *v } else { default })
        };

        for eff in effects {
            if !eff.enabled {
                continue;
            }
            match eff.id.as_str() {
                "color_grade" => {
                    let lift = param_or(&eff.params, "lift", 0.0);
                    let gamma = param_or(&eff.params, "gamma", 1.0);
                    let gain = param_or(&eff.params, "gain", 1.0);
                    apply_lift_gamma_gain_rgba_f32(
                        &mut self.fx_f32_buf[..len],
                        [lift; 3],
                        [gamma; 3],
                        [gain; 3],
                    );
                }
                "gaussian_blur" => {
                    let sigma = param_or(&eff.params, "sigma", 1.5).clamp(0.0, 16.0);
                    if sigma > 0.0 {
                        let Some(double_len) = len.checked_mul(2) else {
                            continue;
                        };
                        let kernel = gaussian_kernel_1d(sigma);
                        self.fx_scratch_buf.resize(double_len, 0.0);
                        let (dst_buf, tmp_buf) =
                            self.fx_scratch_buf[..double_len].split_at_mut(len);
                        if separable_gaussian_blur_rgba_f32(
                            &self.fx_f32_buf[..len],
                            dst_buf,
                            tmp_buf,
                            w,
                            h,
                            &kernel,
                        )
                        .is_ok()
                        {
                            self.fx_f32_buf[..len].copy_from_slice(dst_buf);
                        }
                    }
                }
                "film_grain" => {
                    let strength = param_or(&eff.params, "strength", 0.05).clamp(0.0, 0.5);
                    let seed = ticks.0 as u64;
                    apply_film_grain_rgba_f32(&mut self.fx_f32_buf[..len], w, h, strength, seed);
                }
                _ => {}
            }
        }

        for (dst, &src) in rgba[..len].iter_mut().zip(&self.fx_f32_buf[..len]) {
            *dst = (src.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    /// Exports the entire sequence frame-by-frame through any [`MediaEncoder`].
    ///
    /// Renders each frame via [`Self::render_preview_rgba8`] and mixes its drift-free
    /// stereo audio window via [`Self::mix_audio_window_at`], so all active clips,
    /// transitions, enabled effects, and audio tracks are baked into the output stream.
    /// Pauses playback during export and restores the previous playhead position and
    /// playing state on exit. Reports `(completed_frames, total_frames)` via `on_progress`
    /// after each frame and returns the total number of exported frames.
    pub fn export_sequence_with<E: MediaEncoder, F: FnMut(u64, u64)>(
        &mut self,
        encoder: &mut E,
        width: u32,
        height: u32,
        mut on_progress: F,
    ) -> Result<u64, EngineError> {
        if width == 0 || height == 0 {
            return Err(EngineError::Media(MediaError::InvalidDimensions {
                width,
                height,
            }));
        }

        struct ClockGuard {
            clock: AudioMasterClock,
            saved_samples: i64,
            was_playing: bool,
        }
        impl Drop for ClockGuard {
            fn drop(&mut self) {
                self.clock.seek_samples(self.saved_samples);
                if self.was_playing {
                    self.clock.play();
                } else {
                    self.clock.pause();
                }
            }
        }
        let was_playing = self.is_playing();
        let saved_samples = self.clock.current_samples();
        self.clock.pause();
        let _clock_guard = ClockGuard {
            clock: self.clock.clone(),
            saved_samples,
            was_playing,
        };

        let fps = self.schedule.fps;
        let duration = self.total_duration();
        let total_frames = fps.ticks_to_frame(duration).max(1) as u64;
        let sample_rate = self.clock.sample_rate();

        let probe = MediaProbeInfo {
            width,
            height,
            duration_ticks: duration.0,
            fps_num: fps.num,
            fps_den: fps.den,
            sample_rate,
            channels: 2,
            pixel_format: PixelFormat::Rgba8,
            color_space: ColorSpace::LinearSrgb,
            codec_name: "rawvideo".to_owned(),
            hw_accel: HwInteropKind::CpuFallback,
        };

        encoder.begin(&probe)?;

        let mut audio_buf: Vec<f32> = Vec::new();
        for frame in 0..total_frames {
            let t0 = fps.frame_to_ticks(frame as i64);
            let t1 = fps.frame_to_ticks(frame as i64 + 1);
            let frame_duration_ticks = t1.0.saturating_sub(t0.0).max(1);
            let s0 = ticks_to_samples(t0, sample_rate);
            let s1 = ticks_to_samples(t1, sample_rate);
            let frame_samples = (s1 - s0).max(0) as usize;

            let rgba = self.render_preview_rgba8(t0, width, height);
            let decoded = DecodedFrame {
                meta: VideoFrameMeta {
                    width,
                    height,
                    pts_ticks: t0.0,
                    duration_ticks: frame_duration_ticks,
                    format: PixelFormat::Rgba8,
                    color_space: ColorSpace::LinearSrgb,
                    color_range: ColorRange::Full,
                    keyframe: true,
                },
                payload: FramePayload::CpuPlanes(vec![CpuPlane {
                    data: rgba,
                    stride: width.saturating_mul(4),
                    width,
                    height,
                }]),
            };
            encoder.encode_video(&decoded)?;

            if frame_samples > 0 {
                audio_buf.resize(frame_samples * 2, 0.0);
                self.mix_audio_window_at(t0, &mut audio_buf);
                encoder.encode_audio(&audio_buf)?;
            }

            on_progress(frame + 1, total_frames);
        }

        encoder.finish()?;
        Ok(total_frames)
    }

    /// Returns the precomputed waveform peaks for `clip_id`, or an empty slice if none exist.
    pub fn waveform_peaks(&self, clip_id: ClipId) -> &[Peak] {
        self.waveform_cache.get(&clip_id).map_or(&[], Vec::as_slice)
    }

    /// Returns the hit rate of the L0 preview frame cache (`0.0..=1.0`).
    #[inline]
    pub fn cache_hit_rate(&self) -> f64 {
        self.frame_cache.hit_rate()
    }

    /// Returns the number of bytes currently held in the L0 preview frame cache.
    #[inline]
    pub fn cache_bytes_used(&self) -> usize {
        self.frame_cache.bytes_used()
    }

    /// Returns the hit rate of the L2 tiled preview cache (`0.0..=1.0`).
    #[inline]
    pub fn l2_cache_hit_rate(&self) -> f64 {
        self.l2_tile_cache.hit_rate()
    }

    /// Returns the number of live tile slots currently allocated in the L2 [`TilePool`].
    #[inline]
    pub fn l2_tile_pool_live_tiles(&self) -> usize {
        self.tile_pool.live_tiles()
    }

    /// Drains queued IPC [`crate::session::SessionUpdate`] notifications from `server`
    /// and applies each to the live session bridge and caches.
    pub fn poll_ipc_updates(&mut self, server: &IpcSessionServer) -> Vec<SessionUpdateStatus> {
        let updates = server.drain_updates();
        let mut statuses = Vec::with_capacity(updates.len());
        for update in updates {
            let status = self.session.apply_update(&update, &mut self.frame_cache);
            if matches!(status, SessionUpdateStatus::Accepted { .. }) {
                if !update.dirty_range.is_empty() {
                    self.invalidate_l2_ranges(&[update.dirty_range]);
                } else {
                    self.clear_l2_tiles();
                }
                self.gop_rings.values_mut().for_each(GopRingBuffer::clear);
            }
            statuses.push(status);
        }
        statuses
    }

    fn register_demo_decoders(&mut self) {
        let (fps, sample_rate, media_list) = {
            let snap = self.snapshot();
            (snap.fps, snap.sample_rate, snap.media.clone())
        };

        for (idx, media) in media_list.iter().enumerate() {
            let lower = media.name.to_ascii_lowercase();
            let scene = if lower.contains("lake") {
                SyntheticScene::LakeBroll
            } else if lower.contains("drone") {
                SyntheticScene::DroneFlight
            } else if lower.contains("intro") || lower.contains("scenic") {
                SyntheticScene::ScenicMountain
            } else {
                match idx % 3 {
                    0 => SyntheticScene::ScenicMountain,
                    1 => SyntheticScene::LakeBroll,
                    _ => SyntheticScene::DroneFlight,
                }
            };

            let duration_ticks = media.duration.0.max(TIMEBASE_HZ);
            let decoder = SyntheticMediaDecoder::new(
                scene,
                DEFAULT_SYNTHETIC_WIDTH,
                DEFAULT_SYNTHETIC_HEIGHT,
                duration_ticks,
                fps.num,
                fps.den,
            )
            .with_timebase(TIMEBASE_HZ)
            .with_audio(sample_rate, 2);

            self.decoders.insert(media.id, Box::new(decoder));
        }
    }

    fn precompute_audio_waveforms(&mut self) {
        let snap = self.snapshot();
        let mut peaks_map = HashMap::new();
        for i in 0..snap.clips.len() {
            let track_id = snap.clips.clip_track[i];
            let Some(track) = snap.track(track_id) else {
                continue;
            };
            if track.kind != TrackKind::Audio {
                continue;
            }
            let clip_id = snap.clips.clip_id[i];
            let duration_secs = snap.clips.clip_duration[i].as_seconds_f64().max(0.0) as f32;
            let seed = ((clip_id.index() as u64) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ u64::from(clip_id.generation());
            peaks_map.insert(
                clip_id,
                synthetic_peaks(seed, duration_secs, DEFAULT_WAVEFORM_BINS_PER_SEC),
            );
        }
        self.waveform_cache = peaks_map;
    }

    fn precompute_audio_clip_buffers(&mut self) {
        let (sample_rate, audio_clips): (u32, Vec<(ClipId, MediaId)>) = {
            let snap = self.snapshot();
            let mut list = Vec::new();
            for i in 0..snap.clips.len() {
                let track_id = snap.clips.clip_track[i];
                let Some(track) = snap.track(track_id) else {
                    continue;
                };
                if track.kind == TrackKind::Audio {
                    list.push((snap.clips.clip_id[i], snap.clips.clip_media[i]));
                }
            }
            (snap.sample_rate, list)
        };

        let loop_frames = (sample_rate as usize).saturating_mul(DEMO_AUDIO_LOOP_SECS);
        let mut buffers = HashMap::with_capacity(audio_clips.len());
        for (clip_id, media_id) in audio_clips {
            let samples = self
                .decoders
                .get_mut(&media_id)
                .and_then(|dec| dec.decode_audio_samples(0, loop_frames).ok())
                .filter(|s| s.len() >= 2)
                .unwrap_or_else(|| synthesize_looped_stereo(clip_id, sample_rate, loop_frames));
            buffers.insert(clip_id, samples);
        }
        self.audio_clip_buffers = buffers;
    }

    fn invalidate_ranges(&mut self, ranges: &[TimeRange]) {
        if ranges.is_empty() {
            return;
        }
        self.frame_cache.invalidate_matching(|key| {
            let t = Ticks(key.frame_or_tick);
            ranges.iter().any(|r| r.contains(t))
        });
        self.invalidate_l2_ranges(ranges);
        self.gop_rings.values_mut().for_each(GopRingBuffer::clear);
    }

    fn invalidate_l2_ranges(&mut self, ranges: &[TimeRange]) {
        let to_remove: Vec<CacheKey> = self
            .l2_tile_handles
            .keys()
            .filter(|key| {
                let t = Ticks(key.frame_or_tick);
                ranges.iter().any(|r| r.contains(t))
            })
            .copied()
            .collect();
        for key in to_remove {
            self.l2_tile_cache.remove(&key);
            if let Some(handles) = self.l2_tile_handles.remove(&key) {
                for h in handles {
                    self.tile_pool.release(h);
                }
            }
        }
    }

    fn clear_l2_tiles(&mut self) {
        self.l2_tile_cache.clear();
        for (_, handles) in self.l2_tile_handles.drain() {
            for h in handles {
                self.tile_pool.release(h);
            }
        }
    }

    fn reclaim_evicted_l2_tiles(&mut self) {
        let evicted: Vec<CacheKey> = self
            .l2_tile_handles
            .keys()
            .filter(|k| self.l2_tile_cache.peek(k).is_none())
            .copied()
            .collect();
        for key in evicted {
            if let Some(handles) = self.l2_tile_handles.remove(&key) {
                for h in handles {
                    self.tile_pool.release(h);
                }
            }
        }
    }

    fn clamp_clock_to_duration(&mut self) {
        let total = self.total_duration();
        if self.current_ticks() > total {
            self.clock.seek_ticks(total.0.max(0), TIMEBASE_HZ);
        }
    }
}

fn synthesize_looped_stereo(clip_id: ClipId, sample_rate: u32, frames: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * 2);
    let sr = f64::from(sample_rate.max(1));
    let base_hz = 196.0 + f64::from(clip_id.index() % 5) * 33.0;
    let fade_frames = (frames / 16).max(1);
    for i in 0..frames {
        let t = i as f64 / sr;
        let phase = 2.0 * std::f64::consts::PI * base_hz * t;
        let mut env = 0.25_f32;
        if i < fade_frames {
            env *= i as f32 / fade_frames as f32;
        } else if i + fade_frames >= frames {
            env *= (frames.saturating_sub(1 + i)) as f32 / fade_frames as f32;
        }
        let l = (phase.sin() as f32) * env;
        let r = ((phase * 1.25).sin() as f32) * env;
        out.push(l);
        out.push(r);
    }
    out
}

fn extract_rgba8_from_frame(
    frame: &vpaint_video_media::DecodedFrame,
) -> Option<(u32, u32, Vec<u8>)> {
    let FramePayload::CpuPlanes(planes) = &frame.payload else {
        return None;
    };
    match frame.meta.format {
        PixelFormat::Rgba8 => {
            let plane = planes.first()?;
            if plane.width == 0 || plane.height == 0 {
                return None;
            }
            if plane.data.len() < (plane.width as usize) * (plane.height as usize) * 4 {
                return None;
            }
            Some((plane.width, plane.height, plane.data.clone()))
        }
        PixelFormat::Nv12 | PixelFormat::Yuv420p => {
            let rgba = nv12_or_yuv420p_to_rgba8(
                planes,
                frame.meta.format,
                frame.meta.width,
                frame.meta.height,
            )?;
            Some((frame.meta.width, frame.meta.height, rgba))
        }
        _ => None,
    }
}

fn decode_layer_rgba8(
    decoders: &mut HashMap<MediaId, Box<dyn MediaDecoder>>,
    gop_rings: &mut HashMap<MediaId, GopRingBuffer>,
    media_id: MediaId,
    source_ticks: Ticks,
) -> Option<(u32, u32, Vec<u8>)> {
    let decoder = decoders.get_mut(&media_id)?;
    let probe = decoder.probe().ok()?;
    let max_pts = probe.duration_ticks.saturating_sub(1).max(0);
    let clamped_pts = source_ticks.0.clamp(0, max_pts);

    if let Some(ring) = gop_rings.get_mut(&media_id)
        && let Some(cached) = ring.get_by_pts(clamped_pts)
    {
        return extract_rgba8_from_frame(cached);
    }

    decoder.seek(clamped_pts).ok()?;
    let frame = decoder.decode_next_video().ok()??;
    let extracted = extract_rgba8_from_frame(&frame)?;
    gop_rings
        .entry(media_id)
        .or_insert_with(|| GopRingBuffer::new(DEFAULT_GOP_RING_CAPACITY))
        .push(frame);
    Some(extracted)
}

fn blend_scaled_rgba8(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    src: &[u8],
    src_w: u32,
    src_h: u32,
    alpha: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 || src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    let inv_a = 1.0 - a;
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;

    for y in 0..dh {
        let sy = ((y * sh) / dh).min(sh - 1);
        for x in 0..dw {
            let sx = ((x * sw) / dw).min(sw - 1);
            let s_idx = (sy * sw + sx) * 4;
            let d_idx = (y * dw + x) * 4;
            let sr = f32::from(src[s_idx]);
            let sg = f32::from(src[s_idx + 1]);
            let sb = f32::from(src[s_idx + 2]);
            let sa = (f32::from(src[s_idx + 3]) / 255.0) * a;
            let inv = if sa == a { inv_a } else { 1.0 - sa };
            dst[d_idx] = (f32::from(dst[d_idx]) * inv + sr * sa)
                .round()
                .clamp(0.0, 255.0) as u8;
            dst[d_idx + 1] = (f32::from(dst[d_idx + 1]) * inv + sg * sa)
                .round()
                .clamp(0.0, 255.0) as u8;
            dst[d_idx + 2] = (f32::from(dst[d_idx + 2]) * inv + sb * sa)
                .round()
                .clamp(0.0, 255.0) as u8;
            dst[d_idx + 3] = 255;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blend_cross_dissolve(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    from: &[u8],
    from_w: u32,
    from_h: u32,
    from_opacity: f32,
    to: &[u8],
    to_w: u32,
    to_h: u32,
    to_opacity: f32,
    progress: f32,
) {
    let t = progress.clamp(0.0, 1.0);
    let w_from = (1.0 - t) * from_opacity.clamp(0.0, 1.0);
    let w_to = t * to_opacity.clamp(0.0, 1.0);
    let total_w = (w_from + w_to).clamp(0.0, 1.0);
    let inv_bg = 1.0 - total_w;

    let fw = from_w as usize;
    let fh = from_h as usize;
    let tw = to_w as usize;
    let th = to_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;

    for y in 0..dh {
        let fy = ((y * fh) / dh).min(fh - 1);
        let ty = ((y * th) / dh).min(th - 1);
        for x in 0..dw {
            let fx = ((x * fw) / dw).min(fw - 1);
            let tx = ((x * tw) / dw).min(tw - 1);
            let f_idx = (fy * fw + fx) * 4;
            let t_idx = (ty * tw + tx) * 4;
            let d_idx = (y * dw + x) * 4;
            for c in 0..3 {
                let blended = f32::from(dst[d_idx + c]) * inv_bg
                    + f32::from(from[f_idx + c]) * w_from
                    + f32::from(to[t_idx + c]) * w_to;
                dst[d_idx + c] = blended.round().clamp(0.0, 255.0) as u8;
            }
            dst[d_idx + 3] = 255;
        }
    }
}
