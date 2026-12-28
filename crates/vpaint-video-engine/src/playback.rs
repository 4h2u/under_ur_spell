//! Headless playback engine coordinating model history, schedule, audio clock, cache,
//! media decoders, session bridge, and background scheduler.

use std::collections::HashMap;
use std::sync::Arc;

use thiserror::Error;
use vpaint_video_audio::{AudioMasterClock, Peak, synthetic_peaks};
use vpaint_video_cache::{BudgetLru, CacheKey};
use vpaint_video_media::{
    FramePayload, MediaDecoder, MediaError, PixelFormat, SyntheticMediaDecoder, SyntheticScene,
};
use vpaint_video_model::{
    ClipId, CommandHistory, MediaId, ModelError, TIMEBASE_HZ, Ticks, TimeRange, TimelineCommand,
    TimelineSnapshot, TrackKind, TransitionKind, demo_timeline, ticks_to_samples,
};

use crate::ipc::IpcSessionServer;
use crate::schedule::{CompiledSchedule, FramePlan, compile_schedule};
use crate::scheduler::JobScheduler;
use crate::session::{SessionBridge, SessionUpdateStatus};

const DEFAULT_FRAME_CACHE_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_HISTORY_CAPACITY: usize = 128;
const DEFAULT_SYNTHETIC_WIDTH: u32 = 320;
const DEFAULT_SYNTHETIC_HEIGHT: u32 = 180;
const DEFAULT_WAVEFORM_BINS_PER_SEC: usize = 8;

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
/// frame cache, session bridge, scheduler, decoders, and precomputed waveform peaks.
pub struct PlaybackEngine {
    history: CommandHistory,
    schedule: CompiledSchedule,
    clock: AudioMasterClock,
    frame_cache: BudgetLru<CacheKey, Vec<u8>>,
    session: SessionBridge,
    scheduler: JobScheduler,
    decoders: HashMap<MediaId, Box<dyn MediaDecoder>>,
    waveform_cache: HashMap<ClipId, Vec<Peak>>,
    looped: bool,
    frame_plan_scratch: FramePlan,
}

impl PlaybackEngine {
    /// Creates a headless engine seeded with the reference `demo_timeline()`.
    ///
    /// Registers deterministic [`SyntheticMediaDecoder`]s for every media asset and
    /// precomputes waveform peaks for every audio clip.
    pub fn new_demo() -> Self {
        let snapshot = demo_timeline();
        let mut engine = Self::from_snapshot(snapshot);
        engine.register_demo_decoders();
        engine.precompute_audio_waveforms();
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
            session: SessionBridge::default(),
            scheduler: JobScheduler::default(),
            decoders: HashMap::new(),
            waveform_cache: HashMap::new(),
            looped: false,
            frame_plan_scratch: FramePlan::new(),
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

    /// Registers or replaces a decoder for `media_id`.
    pub fn register_decoder(&mut self, media_id: MediaId, decoder: Box<dyn MediaDecoder>) {
        self.decoders.insert(media_id, decoder);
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

    /// Seeks the playhead to `ticks`, clamped to `[0, total_duration]`.
    pub fn seek_ticks(&mut self, ticks: Ticks) {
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

    /// Evaluates the timeline at `ticks` and returns a composited RGBA8 preview buffer
    /// of exact size `out_w * out_h * 4` bytes, backed by the L0 [`BudgetLru`] cache.
    pub fn render_preview_rgba8(&mut self, ticks: Ticks, out_w: u32, out_h: u32) -> Vec<u8> {
        if out_w == 0 || out_h == 0 {
            return Vec::new();
        }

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
                    let from_buf =
                        decode_layer_rgba8(&mut self.decoders, layer.media_id, layer.source_ticks);
                    let to_buf = decode_layer_rgba8(
                        &mut self.decoders,
                        next_layer.media_id,
                        next_layer.source_ticks,
                    );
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
                && let Some((sw, sh, spx)) =
                    decode_layer_rgba8(&mut self.decoders, layer.media_id, layer.source_ticks)
            {
                blend_scaled_rgba8(&mut canvas, out_w, out_h, &spx, sw, sh, alpha);
            }
            i += 1;
        }

        let size_bytes = canvas.len();
        self.frame_cache.insert(key, canvas.clone(), size_bytes);
        canvas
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

    /// Drains queued IPC [`crate::session::SessionUpdate`] notifications from `server`
    /// and applies each to the live session bridge and frame cache.
    pub fn poll_ipc_updates(&mut self, server: &IpcSessionServer) -> Vec<SessionUpdateStatus> {
        server
            .drain_updates()
            .into_iter()
            .map(|update| self.session.apply_update(&update, &mut self.frame_cache))
            .collect()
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

    fn invalidate_ranges(&mut self, ranges: &[TimeRange]) {
        if ranges.is_empty() {
            return;
        }
        self.frame_cache.invalidate_matching(|key| {
            let t = Ticks(key.frame_or_tick);
            ranges.iter().any(|r| r.contains(t))
        });
    }

    fn clamp_clock_to_duration(&mut self) {
        let total = self.total_duration();
        if self.current_ticks() > total {
            self.clock.seek_ticks(total.0.max(0), TIMEBASE_HZ);
        }
    }
}

fn decode_layer_rgba8(
    decoders: &mut HashMap<MediaId, Box<dyn MediaDecoder>>,
    media_id: MediaId,
    source_ticks: Ticks,
) -> Option<(u32, u32, Vec<u8>)> {
    let decoder = decoders.get_mut(&media_id)?;
    let probe = decoder.probe().ok()?;
    let max_pts = probe.duration_ticks.saturating_sub(1).max(0);
    let clamped_pts = source_ticks.0.clamp(0, max_pts);
    decoder.seek(clamped_pts).ok()?;
    let frame = decoder.decode_next_video().ok()??;
    if frame.meta.format != PixelFormat::Rgba8 {
        return None;
    }
    let FramePayload::CpuPlanes(mut planes) = frame.payload else {
        return None;
    };
    let plane = planes.pop()?;
    if plane.width == 0 || plane.height == 0 {
        return None;
    }
    if plane.data.len() < (plane.width as usize) * (plane.height as usize) * 4 {
        return None;
    }
    Some((plane.width, plane.height, plane.data))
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
