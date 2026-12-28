use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use vpaint_video_cache::{BudgetLru, CacheKey};
use vpaint_video_engine::{
    IpcMessage, IpcSessionClient, IpcSessionServer, JobPoolKind, JobPriority, JobScheduler,
    PlaybackEngine, SessionBridge, SessionUpdate, SessionUpdateStatus, clip_id_to_u64,
    compile_schedule, media_id_to_u64,
};
use vpaint_video_model::{
    ClipFlags, Ticks, TimeRange, TimelineCommand, TimelineSnapshot, TrackKind, TransitionKind,
    VpaintClipLink, apply_command, demo_timeline,
};

fn build_1000_clip_timeline() -> Arc<TimelineSnapshot> {
    let mut snap = demo_timeline();
    let v2 = snap.tracks[0].id;
    let v1 = snap.tracks[1].id;
    let a1 = snap.tracks[2].id;
    let a2 = snap.tracks[3].id;
    let m_video = snap.media[0].id;
    let m_audio = snap.media[3].id;

    // Remove existing demo clips so we have exact non-overlapping tracks we control.
    let existing_clips: Vec<_> = snap.clips.clip_id.clone();
    for clip in existing_clips {
        snap = apply_command(&snap, &TimelineCommand::RemoveClip { clip }).expect("remove clip");
    }

    let mut next_start = [Ticks::ZERO; 4];
    let dur = Ticks::from_seconds(2);
    let tracks = [(v2, m_video), (v1, m_video), (a1, m_audio), (a2, m_audio)];

    for i in 0..1_000usize {
        let lane = i % 4;
        let (track, media) = tracks[lane];
        let start = next_start[lane];
        next_start[lane] = start + dur;
        snap = apply_command(
            &snap,
            &TimelineCommand::AddClip {
                track,
                media,
                start,
                duration: dur,
                source_in: Ticks::ZERO,
                name: format!("clip_{i}"),
                color_rgba: [64, 128, 192, 255],
                flags: ClipFlags::NONE,
            },
        )
        .expect("add clip");
    }

    snap
}

#[test]
fn compile_1000_clips_is_fast_and_exact() {
    let snap = build_1000_clip_timeline();
    assert_eq!(snap.clip_count(), 1_000);

    let t0 = Instant::now();
    let schedule = compile_schedule(&snap);
    let elapsed_us = t0.elapsed().as_micros();
    eprintln!("[vpaint-video-engine] compile_schedule(1000 clips) took {elapsed_us} us");

    assert_eq!(schedule.clip_count(), 1_000);
    assert_eq!(schedule.track_count(), snap.tracks.len());
    assert_eq!(schedule.total_duration, Ticks::from_seconds(500));
    assert!(
        elapsed_us < 50_000,
        "compile_schedule(1000 clips) exceeded 50 ms budget: {elapsed_us} us"
    );

    // Spot-check binary-search lookup at several timestamps across the 500s span.
    let mid = schedule.evaluate_frame(Ticks::from_seconds(251));
    assert_eq!(mid.video_layers.len(), 2);
    // Bottom-to-top: V1 (track_index 1) must appear before V2 (track_index 0).
    assert_eq!(mid.video_layers[0].track_index, 1);
    assert_eq!(mid.video_layers[1].track_index, 0);
    assert_eq!(mid.audio_clips.len(), 2);

    // Exact end boundary is exclusive.
    let at_end = schedule.evaluate_frame(Ticks::from_seconds(500));
    assert!(at_end.video_layers.is_empty());
    assert!(at_end.audio_clips.is_empty());
}

#[test]
fn evaluate_frame_boundaries_mute_solo_and_transitions() {
    let mut snap = demo_timeline();
    let v2 = snap.tracks[0].id;
    let a1 = snap.tracks[2].id;
    let a2 = snap.tracks[3].id;
    let a3 = snap.tracks[4].id;
    let m_lake = snap.media[1].id;

    // Add an overlay clip on V2 overlapping V1's intro/lake transition at 44..47s.
    snap = apply_command(
        &snap,
        &TimelineCommand::AddClip {
            track: v2,
            media: m_lake,
            start: Ticks::from_seconds(44),
            duration: Ticks::from_seconds(3),
            source_in: Ticks::from_seconds(10),
            name: "V2_Overlay".to_owned(),
            color_rgba: [200, 100, 60, 255],
            flags: ClipFlags::NONE,
        },
    )
    .expect("add v2 overlay");

    // Add a disabled clip on V2 at 10..20s.
    snap = apply_command(
        &snap,
        &TimelineCommand::AddClip {
            track: v2,
            media: m_lake,
            start: Ticks::from_seconds(10),
            duration: Ticks::from_seconds(10),
            source_in: Ticks::ZERO,
            name: "V2_Disabled".to_owned(),
            color_rgba: [100, 100, 100, 255],
            flags: ClipFlags::DISABLED,
        },
    )
    .expect("add disabled clip");

    let schedule = compile_schedule(&snap);

    // Negative tick yields empty plan.
    let neg = schedule.evaluate_frame(Ticks(-100));
    assert!(neg.video_layers.is_empty());
    assert!(neg.audio_clips.is_empty());
    assert!(neg.transitions.is_empty());

    // Disabled clip on V2 is ignored.
    let at_15 = schedule.evaluate_frame(Ticks::from_seconds(15));
    assert_eq!(at_15.video_layers.len(), 1);
    assert_eq!(at_15.video_layers[0].track_index, 1);

    // Demo CrossDissolve between c_intro (0..45s) and c_lake (45..100s) has duration 1s => [44.5s, 45.5s).
    let at_dissolve_start = schedule.evaluate_frame(Ticks::from_millis(44_500));
    assert_eq!(at_dissolve_start.transitions.len(), 1);
    assert_eq!(
        at_dissolve_start.transitions[0].kind,
        TransitionKind::CrossDissolve
    );
    assert!((at_dissolve_start.transitions[0].progress - 0.0).abs() < 1e-5);

    let at_dissolve_mid = schedule.evaluate_frame(Ticks::from_seconds(45));
    assert_eq!(at_dissolve_mid.transitions.len(), 1);
    assert!((at_dissolve_mid.transitions[0].progress - 0.5).abs() < 1e-5);
    // V1 has from_clip (0.5) and to_clip (0.5); V2 overlay sits on top (1.0).
    assert_eq!(at_dissolve_mid.video_layers.len(), 3);
    assert_eq!(at_dissolve_mid.video_layers[0].track_index, 1);
    assert!((at_dissolve_mid.video_layers[0].mix_factor - 0.5).abs() < 1e-5);
    assert_eq!(at_dissolve_mid.video_layers[1].track_index, 1);
    assert!((at_dissolve_mid.video_layers[1].mix_factor - 0.5).abs() < 1e-5);
    assert_eq!(at_dissolve_mid.video_layers[2].track_index, 0);
    assert_eq!(
        at_dissolve_mid.video_layers[2].source_ticks,
        Ticks::from_seconds(11)
    );

    // Reuse FramePlan buffer without reallocating.
    let mut plan = schedule.evaluate_frame(Ticks::from_seconds(45));
    let v_ptr = plan.video_layers.as_ptr();
    let a_ptr = plan.audio_clips.as_ptr();
    let t_ptr = plan.transitions.as_ptr();
    schedule.evaluate_frame_into(Ticks::from_millis(45_250), &mut plan);
    assert_eq!(plan.video_layers.as_ptr(), v_ptr);
    assert_eq!(plan.audio_clips.as_ptr(), a_ptr);
    assert_eq!(plan.transitions.as_ptr(), t_ptr);
    assert!((plan.transitions[0].progress - 0.75).abs() < 1e-5);

    // Mute A1 at 60s (A1, A2, A3 are all active at 60s).
    let snap_muted = apply_command(
        &snap,
        &TimelineCommand::SetTrackFlags {
            track: a1,
            muted: Some(true),
            solo: None,
            locked: None,
        },
    )
    .expect("mute a1");
    let sched_muted = compile_schedule(&snap_muted);
    let plan_muted = sched_muted.evaluate_frame(Ticks::from_seconds(60));
    assert_eq!(plan_muted.audio_clips.len(), 2);
    assert!(plan_muted.audio_clips.iter().all(|c| c.track_index != 2));

    // Solo A2 isolates A2 only; muting solo track silences all.
    let snap_solo = apply_command(
        &snap_muted,
        &TimelineCommand::SetTrackFlags {
            track: a2,
            muted: None,
            solo: Some(true),
            locked: None,
        },
    )
    .expect("solo a2");
    let sched_solo = compile_schedule(&snap_solo);
    let plan_solo = sched_solo.evaluate_frame(Ticks::from_seconds(60));
    assert_eq!(plan_solo.audio_clips.len(), 1);
    assert_eq!(plan_solo.audio_clips[0].track_index, 3);

    // Muting A3 while A2 is solo doesn't affect A2; muting A2 silences everything.
    let snap_solo_muted = apply_command(
        &snap_solo,
        &TimelineCommand::SetTrackFlags {
            track: a2,
            muted: Some(true),
            solo: None,
            locked: None,
        },
    )
    .expect("mute solo a2");
    let plan_none = compile_schedule(&snap_solo_muted).evaluate_frame(Ticks::from_seconds(60));
    assert!(plan_none.audio_clips.is_empty());

    // Sanity check A3 was still referenced.
    let _ = a3;
}

#[test]
fn scheduler_strict_priority_order() {
    let scheduler = JobScheduler::new(1, 1, 1, 1);

    let started = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));

    // Hold the single worker slot with a blocker job.
    {
        let started_c = Arc::clone(&started);
        let release_c = Arc::clone(&release);
        let order_c = Arc::clone(&order);
        scheduler.submit(JobPriority::Playback, JobPoolKind::Interactive, move |_| {
            order_c.lock().unwrap().push("blocker");
            {
                let (m, cv) = &*started_c;
                *m.lock().unwrap() = true;
                cv.notify_all();
            }
            let (m, cv) = &*release_c;
            let mut go = m.lock().unwrap();
            while !*go {
                go = cv.wait(go).unwrap();
            }
        });
    }

    // Wait until blocker is running.
    {
        let (m, cv) = &*started;
        let mut s = m.lock().unwrap();
        while !*s {
            s = cv.wait(s).unwrap();
        }
    }

    // Submit lowest-to-highest while the worker is blocked.
    for (prio, label) in [
        (JobPriority::Export, "export"),
        (JobPriority::BackgroundRender, "background"),
        (JobPriority::VisiblePreview, "visible"),
        (JobPriority::Playback, "playback"),
    ] {
        let order_c = Arc::clone(&order);
        scheduler.submit(prio, JobPoolKind::Interactive, move |_| {
            order_c.lock().unwrap().push(label);
        });
    }

    // Release blocker and drain.
    {
        let (m, cv) = &*release;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    scheduler.drain();

    assert_eq!(
        *order.lock().unwrap(),
        vec!["blocker", "playback", "visible", "background", "export"]
    );
    let stats = scheduler.stats();
    assert_eq!(stats.submitted, 5);
    assert_eq!(stats.completed, 5);
    assert_eq!(stats.cancelled, 0);
    assert_eq!(stats.in_flight, 0);
    assert_eq!(stats.queued, 0);
}

#[test]
fn scheduler_cancellation_and_backpressure() {
    // Part 1: Cooperative cancellation of lower-priority queued and in-flight jobs.
    let scheduler = JobScheduler::new(1, 1, 1, 1);
    let started = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));

    let started_c = Arc::clone(&started);
    let release_c = Arc::clone(&release);
    let bg_handle = scheduler.submit(
        JobPriority::BackgroundRender,
        JobPoolKind::Background,
        move |tok| {
            {
                let (m, cv) = &*started_c;
                *m.lock().unwrap() = true;
                cv.notify_all();
            }
            let (m, cv) = &*release_c;
            let mut go = m.lock().unwrap();
            while !*go && !tok.is_cancelled() {
                go = cv.wait(go).unwrap();
            }
        },
    );

    // Wait for background job to hold the single in-flight slot.
    {
        let (m, cv) = &*started;
        let mut s = m.lock().unwrap();
        while !*s {
            s = cv.wait(s).unwrap();
        }
    }

    let ran_export = Arc::new(AtomicUsize::new(0));
    let ran_playback = Arc::new(AtomicUsize::new(0));
    let ran_export_c = Arc::clone(&ran_export);
    let ran_playback_c = Arc::clone(&ran_playback);

    let export_handle = scheduler.submit(JobPriority::Export, JobPoolKind::Io, move |_| {
        ran_export_c.fetch_add(1, Ordering::SeqCst);
    });
    scheduler.submit(JobPriority::Playback, JobPoolKind::Interactive, move |_| {
        ran_playback_c.fetch_add(1, Ordering::SeqCst);
    });

    scheduler.cancel_priority_below(JobPriority::VisiblePreview);
    assert!(bg_handle.cancel.is_cancelled());
    assert!(export_handle.cancel.is_cancelled());

    {
        let (m, cv) = &*release;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    scheduler.drain();

    assert_eq!(ran_export.load(Ordering::SeqCst), 0);
    assert_eq!(ran_playback.load(Ordering::SeqCst), 1);
    let stats = scheduler.stats();
    assert_eq!(stats.submitted, 3);
    assert_eq!(stats.completed, 1);
    assert_eq!(stats.cancelled, 2);

    // Part 2: Global max_in_flight bound respected across all three pools.
    let bounded = JobScheduler::new(2, 2, 2, 2);
    let active = Arc::new(AtomicUsize::new(0));
    let max_seen = Arc::new(AtomicUsize::new(0));
    let pools = [
        JobPoolKind::Interactive,
        JobPoolKind::Background,
        JobPoolKind::Io,
    ];
    for i in 0..18usize {
        let active_c = Arc::clone(&active);
        let max_c = Arc::clone(&max_seen);
        bounded.submit(JobPriority::VisiblePreview, pools[i % 3], move |_| {
            let cur = active_c.fetch_add(1, Ordering::SeqCst) + 1;
            max_c.fetch_max(cur, Ordering::SeqCst);
            std::thread::yield_now();
            active_c.fetch_sub(1, Ordering::SeqCst);
        });
    }
    bounded.drain();
    assert!(max_seen.load(Ordering::SeqCst) <= 2);
    assert_eq!(bounded.stats().completed, 18);
}

#[test]
fn session_bridge_versioning_and_targeted_invalidation() {
    let snap = demo_timeline();
    let clip_id = snap.clips.clip_id[0];
    let media_id = snap.clips.clip_media[0];
    let other_media_id = snap.clips.clip_media[1];

    let mut bridge = SessionBridge::new("sess-1");
    let mut cache: BudgetLru<CacheKey, u32> = BudgetLru::new(1024);

    // Unlinked clip returns ClipNotFound.
    let missing = bridge.apply_update(
        &SessionUpdate {
            session_id: "sess-1".to_owned(),
            clip_id,
            document_path: "edit.vpaint".to_owned(),
            document_version: 2,
            dirty_range: TimeRange::new(Ticks::from_seconds(10), Ticks::from_seconds(5)),
        },
        &mut cache,
    );
    assert_eq!(missing, SessionUpdateStatus::ClipNotFound);

    // Link clip at document version 2.
    bridge.link_clip_with_media(
        clip_id,
        media_id,
        VpaintClipLink {
            document_path: "edit.vpaint".to_owned(),
            document_version: 2,
            source_in: Ticks::ZERO,
            source_out: Ticks::from_seconds(45),
        },
    );

    // Populate cache with targeted + unrelated entries.
    let k_l0_dirty = CacheKey::l0_composite(1, 0, Ticks::from_seconds(12).0, 320, 180, 0);
    let k_l0_clean = CacheKey::l0_composite(1, 0, Ticks::from_seconds(30).0, 320, 180, 0);
    let k_l1_target_dirty = CacheKey::l1_decoded(
        media_id_to_u64(media_id),
        1,
        Ticks::from_seconds(11).0,
        320,
        180,
        0,
    );
    let k_l1_target_clean = CacheKey::l1_decoded(
        media_id_to_u64(media_id),
        1,
        Ticks::from_seconds(25).0,
        320,
        180,
        0,
    );
    let k_l1_other_media = CacheKey::l1_decoded(
        media_id_to_u64(other_media_id),
        2,
        Ticks::from_seconds(12).0,
        320,
        180,
        0,
    );
    for (i, k) in [
        k_l0_dirty,
        k_l0_clean,
        k_l1_target_dirty,
        k_l1_target_clean,
        k_l1_other_media,
    ]
    .into_iter()
    .enumerate()
    {
        cache.insert(k, i as u32, 16);
    }

    // Stale updates (< and ==) are rejected without touching cache.
    for stale_ver in [1u64, 2u64] {
        let status = bridge.apply_update(
            &SessionUpdate {
                session_id: "sess-1".to_owned(),
                clip_id,
                document_path: "edit.vpaint".to_owned(),
                document_version: stale_ver,
                dirty_range: TimeRange::new(Ticks::from_seconds(10), Ticks::from_seconds(5)),
            },
            &mut cache,
        );
        assert_eq!(
            status,
            SessionUpdateStatus::RejectedStale {
                current_version: 2,
                received_version: stale_ver,
            }
        );
    }
    assert_eq!(cache.len(), 5);

    // Strictly newer update invalidates ONLY k_l0_dirty and k_l1_target_dirty.
    let status = bridge.apply_update(
        &SessionUpdate {
            session_id: "sess-1".to_owned(),
            clip_id,
            document_path: "edit_v3.vpaint".to_owned(),
            document_version: 3,
            dirty_range: TimeRange::new(Ticks::from_seconds(10), Ticks::from_seconds(5)),
        },
        &mut cache,
    );
    assert_eq!(
        status,
        SessionUpdateStatus::Accepted {
            invalidated_entries: 2
        }
    );
    assert!(cache.peek(&k_l0_dirty).is_none());
    assert!(cache.peek(&k_l1_target_dirty).is_none());
    assert!(cache.peek(&k_l0_clean).is_some());
    assert!(cache.peek(&k_l1_target_clean).is_some());
    assert!(cache.peek(&k_l1_other_media).is_some());
    assert_eq!(bridge.link(clip_id).unwrap().document_version, 3);
    assert_eq!(
        bridge.link(clip_id).unwrap().document_path,
        "edit_v3.vpaint"
    );

    // Verify fallback matching with clip_id_to_u64 when media_id isn't supplied.
    let clip2 = snap.clips.clip_id[1];
    bridge.link_clip(
        clip2,
        VpaintClipLink {
            document_path: "b.vpaint".to_owned(),
            document_version: 1,
            source_in: Ticks::ZERO,
            source_out: Ticks::from_seconds(10),
        },
    );
    let k_clip2 = CacheKey::l1_decoded(
        clip_id_to_u64(clip2),
        0,
        Ticks::from_seconds(2).0,
        10,
        10,
        0,
    );
    cache.insert(k_clip2, 99, 16);
    let st2 = bridge.apply_update(
        &SessionUpdate {
            session_id: "sess-1".to_owned(),
            clip_id: clip2,
            document_path: "b.vpaint".to_owned(),
            document_version: 2,
            dirty_range: TimeRange::new(Ticks::ZERO, Ticks::from_seconds(5)),
        },
        &mut cache,
    );
    assert_eq!(
        st2,
        SessionUpdateStatus::Accepted {
            invalidated_entries: 1
        }
    );
    assert!(cache.peek(&k_clip2).is_none());
}

#[test]
fn playback_engine_demo_transport_undo_redo_and_cache() {
    let mut engine = PlaybackEngine::new_demo();
    assert_eq!(engine.total_duration(), Ticks::from_seconds(165));
    assert!(!engine.is_playing());
    assert!(!engine.is_looped());

    // Precomputed waveform peaks exist for every audio clip in demo_timeline().
    let snap = engine.snapshot().clone();
    for i in 0..snap.clips.len() {
        let track = snap.track(snap.clips.clip_track[i]).unwrap();
        let peaks = engine.waveform_peaks(snap.clips.clip_id[i]);
        if track.kind == TrackKind::Audio {
            assert!(!peaks.is_empty(), "expected waveform peaks for audio clip");
        } else {
            assert!(peaks.is_empty());
        }
    }

    // Play / pause / toggle / advance.
    engine.play();
    assert!(engine.is_playing());
    engine.advance_by_seconds(1.0);
    assert_eq!(engine.current_frame(), 30);
    assert_eq!(engine.current_ticks(), Ticks::from_seconds(1));

    engine.toggle_play();
    assert!(!engine.is_playing());
    engine.advance_by_seconds(5.0);
    assert_eq!(engine.current_ticks(), Ticks::from_seconds(1));

    // Seek and step frames, clamped at boundaries.
    engine.seek_frame(60);
    assert_eq!(engine.current_frame(), 60);
    engine.step_frames(-15);
    assert_eq!(engine.current_frame(), 45);
    engine.step_frames(-1_000);
    assert_eq!(engine.current_ticks(), Ticks::ZERO);
    engine.seek_ticks(Ticks::from_seconds(999));
    assert_eq!(engine.current_ticks(), engine.total_duration());

    // Looped playback wraps past end.
    engine.set_looped(true);
    engine.seek_ticks(Ticks::from_seconds(164));
    engine.play();
    engine.advance_by_seconds(2.0);
    assert!(engine.is_playing());
    assert_eq!(engine.current_ticks(), Ticks::from_seconds(1));

    // Non-looped playback clamps and pauses at end.
    engine.set_looped(false);
    engine.seek_ticks(Ticks::from_seconds(164));
    engine.advance_by_seconds(5.0);
    assert!(!engine.is_playing());
    assert_eq!(engine.current_ticks(), engine.total_duration());

    // Preview rendering and L0 cache hit rate.
    let (w, h) = (64u32, 36u32);
    let f1 = engine.render_preview_rgba8(Ticks::from_seconds(5), w, h);
    assert_eq!(f1.len(), (w * h * 4) as usize);
    assert!(f1.iter().any(|&b| b != 0 && b != 255));
    assert_eq!(engine.cache_hit_rate(), 0.0);

    let f2 = engine.render_preview_rgba8(Ticks::from_seconds(5), w, h);
    assert_eq!(f1, f2);
    assert!((engine.cache_hit_rate() - 0.5).abs() < 1e-12);

    // Cross-dissolve midpoint renders cleanly.
    let dissolve_frame = engine.render_preview_rgba8(Ticks::from_seconds(45), w, h);
    assert_eq!(dissolve_frame.len(), (w * h * 4) as usize);
    assert!(
        dissolve_frame
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px[3] == 255)
    );

    // Request edit link, execute, undo, redo.
    let clip0 = engine.snapshot().clips.clip_id[0];
    let link_cmd = engine
        .session()
        .request_edit_link(engine.snapshot(), clip0, "shots/intro.vpaint")
        .expect("request_edit_link");
    let v_before = engine.snapshot().version;
    engine.execute(link_cmd).expect("execute link");
    assert_eq!(engine.snapshot().version, v_before + 1);
    assert!(engine.session().link(clip0).is_some());
    assert!(engine.can_undo());

    assert!(engine.undo());
    assert_eq!(engine.snapshot().version, v_before);
    assert!(engine.can_redo());

    assert!(engine.redo());
    assert_eq!(engine.snapshot().version, v_before + 1);
}

#[cfg(unix)]
#[test]
fn ipc_server_roundtrip_ping_commit_and_stale_rejection() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let socket_path =
        std::env::temp_dir().join(format!("vpaint-ipc-{}-{unique}.sock", std::process::id()));

    let server = IpcSessionServer::bind(socket_path.clone()).expect("bind IPC server");
    assert!(socket_path.exists());

    // 1. Ping -> Pong roundtrip.
    let reply = IpcSessionClient::send(&socket_path, &IpcMessage::Ping).expect("send Ping");
    assert_eq!(reply, IpcMessage::Pong);

    // 2. Link first clip at v1 and populate L0 preview cache.
    let mut engine = PlaybackEngine::new_demo();
    let clip0 = engine.snapshot().clips.clip_id[0];
    let link_cmd = engine
        .session()
        .request_edit_link(engine.snapshot(), clip0, "shots/intro.vpaint")
        .expect("request_edit_link");
    engine.execute(link_cmd).expect("execute link");

    let open_reply = IpcSessionClient::send(
        &socket_path,
        &IpcMessage::OpenClipForEdit {
            session_id: "sess-ipc".to_owned(),
            clip_id: clip0,
            document_path: "shots/intro.vpaint".to_owned(),
            source_in_ticks: 0,
            source_out_ticks: Ticks::from_seconds(45).0,
            version: 1,
        },
    )
    .expect("send OpenClipForEdit");
    assert_eq!(
        open_reply,
        IpcMessage::Ack {
            session_id: "sess-ipc".to_owned(),
            accepted: true,
            current_version: 1,
            invalidated_entries: 0,
        }
    );

    let (w, h) = (64u32, 36u32);
    let _ = engine.render_preview_rgba8(Ticks::from_seconds(5), w, h);
    assert!(engine.cache_bytes_used() > 0);

    // 3. Commit v2 covering [4s, 6s) -> accepted and invalidates cached preview frame.
    let commit_v2_reply = IpcSessionClient::send(
        &socket_path,
        &IpcMessage::DocumentCommitted {
            session_id: "sess-ipc".to_owned(),
            clip_id: clip0,
            document_path: "shots/intro_v2.vpaint".to_owned(),
            document_version: 2,
            dirty_start_ticks: Ticks::from_seconds(4).0,
            dirty_duration_ticks: Ticks::from_seconds(2).0,
        },
    )
    .expect("send DocumentCommitted v2");
    assert_eq!(
        commit_v2_reply,
        IpcMessage::Ack {
            session_id: "sess-ipc".to_owned(),
            accepted: true,
            current_version: 2,
            invalidated_entries: 0,
        }
    );

    let statuses = engine.poll_ipc_updates(&server);
    assert_eq!(
        statuses,
        vec![SessionUpdateStatus::Accepted {
            invalidated_entries: 1,
        }]
    );
    assert_eq!(engine.cache_bytes_used(), 0);
    assert_eq!(engine.session().link(clip0).unwrap().document_version, 2);

    // 4. Stale commit v1 -> rejected.
    let _ = IpcSessionClient::send(
        &socket_path,
        &IpcMessage::DocumentCommitted {
            session_id: "sess-ipc".to_owned(),
            clip_id: clip0,
            document_path: "shots/intro.vpaint".to_owned(),
            document_version: 1,
            dirty_start_ticks: Ticks::from_seconds(4).0,
            dirty_duration_ticks: Ticks::from_seconds(2).0,
        },
    )
    .expect("send stale DocumentCommitted v1");

    let stale_statuses = engine.poll_ipc_updates(&server);
    assert_eq!(
        stale_statuses,
        vec![SessionUpdateStatus::RejectedStale {
            current_version: 2,
            received_version: 1,
        }]
    );

    // 5. Dropping the server removes the socket file cleanly.
    drop(server);
    assert!(!socket_path.exists());
}

#[test]
fn scrub_latency_under_background_load() {
    let mut engine = PlaybackEngine::new_demo();

    // Submit 8 background render jobs to simulate load on the scheduler.
    for _ in 0..8 {
        engine.scheduler().submit(
            JobPriority::BackgroundRender,
            JobPoolKind::Background,
            |tok| {
                for _ in 0..10 {
                    if tok.is_cancelled() {
                        return;
                    }
                    std::thread::yield_now();
                }
            },
        );
    }

    let mut prev_tokens: Vec<vpaint_video_engine::CancellationToken> = Vec::new();
    for step in 0..50_i64 {
        let target_frame = step * 30;
        engine.seek_frame(target_frame);
        // Any tokens from the previous prefetch must have been cancelled by seek_frame.
        for tok in &prev_tokens {
            assert!(
                tok.is_cancelled(),
                "expected stale prefetch token to be cancelled on seek_frame({target_frame})"
            );
        }
        engine.prefetch_around_playhead(3);
        let new_tokens = engine.active_prefetch_tokens().to_vec();
        assert!(
            !new_tokens.is_empty(),
            "expected prefetch tokens for frame {target_frame}"
        );
        prev_tokens = new_tokens;

        let ticks = engine.current_ticks();
        let frame = engine.render_preview_rgba8(ticks, 160, 90);
        assert_eq!(frame.len(), 160 * 90 * 4);
    }

    // Cancelling explicitly also cancels the last batch.
    engine.cancel_pending_prefetch();
    for tok in &prev_tokens {
        assert!(tok.is_cancelled());
    }
    engine.scheduler().drain();

    let metrics = engine.frame_metrics();
    assert!(
        metrics.count() >= 50,
        "expected >= 50 frame metric samples, got {}",
        metrics.count()
    );
    eprintln!(
        "[vpaint-video-engine] scrub_latency_under_background_load: count={} p50={}us p95={}us max={}us",
        metrics.count(),
        metrics.p50_us(),
        metrics.p95_us(),
        metrics.max_us()
    );
}

#[test]
fn live_audio_mixer_feed_produces_non_silent_stereo() {
    use vpaint_video_audio::spsc_channel;

    let mut engine = PlaybackEngine::new_demo();
    let (producer, mut consumer) = spsc_channel::<f32>(4096);
    engine.attach_audio_producer(producer);

    // Seek to 60s where all 3 demo audio tracks have active clips.
    engine.seek_ticks(Ticks::from_seconds(60));
    engine.play();
    let start_ticks = engine.current_ticks();

    let mut buf = vec![0.0_f32; 512]; // 256 stereo frames
    let written = engine.fill_audio_buffer(&mut buf);
    assert_eq!(written, 256);
    assert!(
        buf.iter().any(|&s| s.abs() > 1e-5),
        "expected non-silent stereo audio at 60s"
    );
    assert!(
        buf.iter()
            .all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s)),
        "audio samples must stay bounded within [-1.0, 1.0]"
    );
    assert!(
        engine.current_ticks() > start_ticks,
        "expected master clock to advance while playing"
    );

    // Attached RingProducer should have received the exact pushed stereo samples.
    let mut received = vec![0.0_f32; 512];
    assert_eq!(consumer.pop_slice(&mut received), 512);
    assert_eq!(received, buf);

    // Muting all audio tracks produces exact silence.
    let audio_tracks: Vec<_> = engine
        .snapshot()
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Audio)
        .map(|t| t.id)
        .collect();
    for track in audio_tracks {
        engine
            .execute(TimelineCommand::SetTrackFlags {
                track,
                muted: Some(true),
                solo: None,
                locked: None,
            })
            .expect("mute audio track");
    }

    let mut silent = vec![1.0_f32; 512];
    assert_eq!(engine.fill_audio_buffer(&mut silent), 256);
    assert!(
        silent.iter().all(|&s| s == 0.0),
        "expected silence when all audio tracks are muted"
    );
}

#[test]
fn l2_tile_pool_disk_cache_and_frame_metrics() {
    use std::time::{SystemTime, UNIX_EPOCH};
    use vpaint_video_cache::{DiskProxyCache, TileFormat};

    let mut engine = PlaybackEngine::new_demo();
    assert!(!engine.has_disk_cache());
    assert_eq!(engine.l2_tile_pool_live_tiles(), 0);
    assert_eq!(engine.l2_cache_hit_rate(), 0.0);

    // Render 320x180 -> 2x1 grid of 256x256 RGBA8 tiles.
    let view1 = engine.render_preview_tiles(Ticks::from_seconds(5), 320, 180);
    assert_eq!(view1.format, TileFormat::Rgba8);
    assert_eq!((view1.tiles_x, view1.tiles_y), (2, 1));
    assert_eq!(view1.handles.len(), 2);
    assert_eq!(engine.l2_tile_pool_live_tiles(), 2);
    assert_eq!(engine.frame_metrics().count(), 1);
    assert_eq!(engine.l2_cache_hit_rate(), 0.0);

    // Repeat call hits L2 cache without allocating additional tiles.
    let view2 = engine.render_preview_tiles(Ticks::from_seconds(5), 320, 180);
    assert_eq!(view1, view2);
    assert_eq!(engine.l2_tile_pool_live_tiles(), 2);
    assert!(engine.l2_cache_hit_rate() > 0.0);
    assert_eq!(engine.frame_metrics().count(), 2);

    // Attach L3 DiskProxyCache.
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "vpaint-engine-disk-cache-{}-{unique}",
        std::process::id()
    ));
    let disk = DiskProxyCache::open(dir.clone(), 4 * 1024 * 1024).expect("open DiskProxyCache");
    engine.attach_disk_cache(disk);
    assert!(engine.has_disk_cache());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clock_shares_atomic_position_and_import_missing_file_is_clean() {
    use std::path::Path;
    use vpaint_video_model::{TIMEBASE_HZ, ticks_to_samples};

    let mut engine = PlaybackEngine::new_demo();
    let shared_clock = engine.clock();

    let target = Ticks::from_seconds(12);
    engine.seek_ticks(target);
    let expected_samples = ticks_to_samples(target, shared_clock.sample_rate());
    assert_eq!(shared_clock.current_samples(), expected_samples);
    assert_eq!(shared_clock.current_ticks(TIMEBASE_HZ), target.0);

    // Mutating via the cloned clock updates the engine's playhead immediately.
    shared_clock.advance_samples(shared_clock.sample_rate() as i64);
    assert_eq!(engine.current_ticks(), Ticks::from_seconds(13));

    // Importing a nonexistent media file fails cleanly without mutating the timeline.
    let v_before = engine.snapshot().version;
    let media_before = engine.snapshot().media.len();
    let clips_before = engine.snapshot().clip_count();
    let err = engine.import_media_file(Path::new("/nonexistent.mp4"));
    assert!(err.is_err());
    assert_eq!(engine.snapshot().version, v_before);
    assert_eq!(engine.snapshot().media.len(), media_before);
    assert_eq!(engine.snapshot().clip_count(), clips_before);
}

#[test]
fn clip_effects_color_grade_blur_and_grain_modify_preview_and_undo() {
    use vpaint_video_model::EffectInstance;

    let mut engine = PlaybackEngine::new_demo();
    let clip0 = engine.snapshot().clips.clip_id[0];
    let t = Ticks::from_seconds(5);
    let (w, h) = (64u32, 36u32);

    let orig = engine.render_preview_rgba8(t, w, h);

    // 1. Add color_grade (gain = 1.5) -> visibly brighter / modified.
    engine
        .execute(TimelineCommand::AddClipEffect {
            clip: clip0,
            effect: EffectInstance {
                id: "color_grade".to_owned(),
                enabled: true,
                params: vec![("gain".to_owned(), 1.5)],
            },
        })
        .expect("add color_grade");
    let graded = engine.render_preview_rgba8(t, w, h);
    assert_ne!(graded, orig, "color_grade should modify preview pixels");

    // 2. Add gaussian_blur (sigma = 2.0) -> visibly smoothed / modified.
    engine
        .execute(TimelineCommand::AddClipEffect {
            clip: clip0,
            effect: EffectInstance {
                id: "gaussian_blur".to_owned(),
                enabled: true,
                params: vec![("sigma".to_owned(), 2.0)],
            },
        })
        .expect("add gaussian_blur");
    let blurred = engine.render_preview_rgba8(t, w, h);
    assert_ne!(
        blurred, graded,
        "gaussian_blur should modify preview pixels"
    );

    // 3. Add film_grain (strength = 0.1) -> visibly noisy / modified.
    engine
        .execute(TimelineCommand::AddClipEffect {
            clip: clip0,
            effect: EffectInstance {
                id: "film_grain".to_owned(),
                enabled: true,
                params: vec![("strength".to_owned(), 0.1)],
            },
        })
        .expect("add film_grain");
    let grained = engine.render_preview_rgba8(t, w, h);
    assert_ne!(grained, blurred, "film_grain should modify preview pixels");

    // 4. Undo all three effects -> exact original pixels restored.
    assert!(engine.undo());
    assert_eq!(engine.render_preview_rgba8(t, w, h), blurred);
    assert!(engine.undo());
    assert_eq!(engine.render_preview_rgba8(t, w, h), graded);
    assert!(engine.undo());
    assert_eq!(engine.render_preview_rgba8(t, w, h), orig);
}

#[test]
fn export_sequence_with_mock_encoder_writes_all_frames() {
    use vpaint_video_media::{
        ColorSpace, DecodedFrame, FramePayload, HwInteropKind, MediaEncoder, MediaError,
        MediaProbeInfo, PixelFormat, SyntheticMediaDecoder, SyntheticScene,
    };
    use vpaint_video_model::{MediaRef, RationalFps, TIMEBASE_HZ, ticks_to_samples};

    struct MockEncoder {
        begin_config: Option<MediaProbeInfo>,
        frames: Vec<(u32, u32, usize, i64)>,
        audio_chunks: Vec<Vec<f32>>,
        finished: bool,
    }

    impl MediaEncoder for MockEncoder {
        fn begin(&mut self, config: &MediaProbeInfo) -> Result<(), MediaError> {
            self.begin_config = Some(config.clone());
            Ok(())
        }

        fn encode_video(&mut self, frame: &DecodedFrame) -> Result<(), MediaError> {
            assert!(
                self.begin_config.is_some(),
                "begin must precede encode_video"
            );
            assert_eq!(frame.meta.format, PixelFormat::Rgba8);
            let FramePayload::CpuPlanes(planes) = &frame.payload else {
                panic!("expected CpuPlanes payload");
            };
            assert_eq!(planes.len(), 1);
            self.frames.push((
                frame.meta.width,
                frame.meta.height,
                planes[0].data.len(),
                frame.meta.pts_ticks,
            ));
            Ok(())
        }

        fn encode_audio(&mut self, samples: &[f32]) -> Result<(), MediaError> {
            assert!(
                self.begin_config.is_some(),
                "begin must precede encode_audio"
            );
            assert_eq!(samples.len() % 2, 0, "expected interleaved stereo samples");
            self.audio_chunks.push(samples.to_vec());
            Ok(())
        }

        fn finish(&mut self) -> Result<(), MediaError> {
            assert!(self.begin_config.is_some(), "begin must precede finish");
            self.finished = true;
            Ok(())
        }
    }

    // Build a short 10-frame (30 fps) sequence so the export test runs fast.
    let fps = RationalFps::FPS_30;
    let duration = fps.frame_to_ticks(10);
    let mut snap = Arc::new(TimelineSnapshot::new("ExportTest", fps, 64, 36, 48_000));
    let media_id = snap.next_media_id();
    snap = apply_command(
        &snap,
        &TimelineCommand::AddMedia(MediaRef {
            id: media_id,
            name: "Short.mp4".to_owned(),
            path: "Short.mp4".to_owned(),
            duration,
            has_video: true,
            has_audio: false,
            width: 64,
            height: 36,
        }),
    )
    .expect("add media");
    snap = apply_command(
        &snap,
        &TimelineCommand::AddTrack {
            kind: TrackKind::Video,
            name: "V1".to_owned(),
        },
    )
    .expect("add track");
    let track_id = snap.tracks[0].id;
    snap = apply_command(
        &snap,
        &TimelineCommand::AddClip {
            track: track_id,
            media: media_id,
            start: Ticks::ZERO,
            duration,
            source_in: Ticks::ZERO,
            name: "ShortClip".to_owned(),
            color_rgba: [100, 150, 200, 255],
            flags: ClipFlags::NONE,
        },
    )
    .expect("add clip");

    let mut engine = PlaybackEngine::from_snapshot(snap);
    engine.register_decoder(
        media_id,
        Box::new(
            SyntheticMediaDecoder::new(
                SyntheticScene::ScenicMountain,
                64,
                36,
                duration.0,
                fps.num,
                fps.den,
            )
            .with_timebase(TIMEBASE_HZ),
        ),
    );

    let mut mock = MockEncoder {
        begin_config: None,
        frames: Vec::new(),
        audio_chunks: Vec::new(),
        finished: false,
    };
    let mut progress = Vec::new();
    let exported = engine
        .export_sequence_with(&mut mock, 64, 36, |done, total| {
            progress.push((done, total));
        })
        .expect("export_sequence_with");

    assert_eq!(exported, 10);
    assert!(mock.finished);
    let cfg = mock.begin_config.expect("begin should have been called");
    assert_eq!(cfg.width, 64);
    assert_eq!(cfg.height, 36);
    assert_eq!(cfg.duration_ticks, duration.0);
    assert_eq!(cfg.fps_num, fps.num);
    assert_eq!(cfg.fps_den, fps.den);
    assert_eq!(cfg.sample_rate, 48_000);
    assert_eq!(cfg.channels, 2);
    assert_eq!(cfg.pixel_format, PixelFormat::Rgba8);
    assert_eq!(cfg.color_space, ColorSpace::LinearSrgb);
    assert_eq!(cfg.codec_name, "rawvideo");
    assert_eq!(cfg.hw_accel, HwInteropKind::CpuFallback);

    assert_eq!(mock.frames.len(), 10);
    assert_eq!(mock.audio_chunks.len(), 10);
    let total_stereo_frames: i64 = mock
        .audio_chunks
        .iter()
        .map(|chunk| (chunk.len() / 2) as i64)
        .sum();
    assert_eq!(total_stereo_frames, ticks_to_samples(duration, 48_000));
    for (idx, &(fw, fh, bytes, pts)) in mock.frames.iter().enumerate() {
        assert_eq!((fw, fh), (64, 36));
        assert_eq!(bytes, 64 * 36 * 4);
        assert_eq!(pts, fps.frame_to_ticks(idx as i64).0);
    }

    let expected_progress: Vec<(u64, u64)> = (1..=10).map(|i| (i, 10)).collect();
    assert_eq!(progress, expected_progress);
}

#[test]
fn export_sequence_with_mixes_audio_drift_free_and_restores_playhead() {
    use vpaint_video_media::{DecodedFrame, MediaEncoder, MediaError, MediaProbeInfo};
    use vpaint_video_model::{RationalFps, ticks_to_samples};

    struct RecordingEncoder {
        video_calls: usize,
        audio_calls: usize,
        audio_samples_total: i64,
        has_nonzero_audio: bool,
        saw_playing_during_encode: bool,
        clock: vpaint_video_audio::AudioMasterClock,
    }

    impl MediaEncoder for RecordingEncoder {
        fn begin(&mut self, _config: &MediaProbeInfo) -> Result<(), MediaError> {
            Ok(())
        }

        fn encode_video(&mut self, _frame: &DecodedFrame) -> Result<(), MediaError> {
            if self.clock.is_playing() {
                self.saw_playing_during_encode = true;
            }
            self.video_calls += 1;
            Ok(())
        }

        fn encode_audio(&mut self, samples: &[f32]) -> Result<(), MediaError> {
            assert_eq!(samples.len() % 2, 0);
            self.audio_calls += 1;
            self.audio_samples_total += (samples.len() / 2) as i64;
            if samples.iter().any(|&s| s.abs() > 1e-5) {
                self.has_nonzero_audio = true;
            }
            Ok(())
        }

        fn finish(&mut self) -> Result<(), MediaError> {
            Ok(())
        }
    }

    // 1. Demo engine trimmed to 10 frames so precomputed audio buffers are active and fast.
    let mut engine = PlaybackEngine::new_demo();
    let fps = engine.snapshot().fps;
    let short_dur = fps.frame_to_ticks(10);
    let snap = engine.snapshot().clone();
    let video_keep = snap.clips.clip_id[0];
    let audio_keep = (0..snap.clips.len())
        .find(|&i| {
            snap.track(snap.clips.clip_track[i])
                .is_some_and(|t| t.kind == TrackKind::Audio)
        })
        .map(|i| snap.clips.clip_id[i])
        .expect("demo timeline has an audio clip");
    let to_remove: Vec<_> = snap
        .clips
        .clip_id
        .iter()
        .copied()
        .filter(|&id| id != video_keep && id != audio_keep)
        .collect();
    for clip in to_remove {
        engine
            .execute(TimelineCommand::RemoveClip { clip })
            .expect("remove clip");
    }
    for clip in [video_keep, audio_keep] {
        engine
            .execute(TimelineCommand::TrimClip {
                clip,
                new_start: Ticks::ZERO,
                new_duration: short_dur,
                new_source_in: Ticks::from_seconds(1),
            })
            .expect("trim clip");
    }
    assert_eq!(engine.total_duration(), short_dur);

    // Position playhead mid-timeline and start playing; verify both are restored identically.
    let saved_ticks = fps.frame_to_ticks(4);
    engine.seek_ticks(saved_ticks);
    engine.play();
    let saved_samples = engine.clock().current_samples();
    assert!(engine.is_playing());

    let mut rec = RecordingEncoder {
        video_calls: 0,
        audio_calls: 0,
        audio_samples_total: 0,
        has_nonzero_audio: false,
        saw_playing_during_encode: false,
        clock: engine.clock(),
    };
    let exported = engine
        .export_sequence_with(&mut rec, 64, 36, |_, _| {})
        .expect("export demo with audio");

    assert_eq!(exported, 10);
    assert_eq!(rec.video_calls, 10);
    assert_eq!(rec.audio_calls, 10);
    assert_eq!(
        rec.audio_samples_total,
        ticks_to_samples(engine.total_duration(), engine.snapshot().sample_rate)
    );
    assert!(
        rec.has_nonzero_audio,
        "expected non-zero mixed audio during export"
    );
    assert!(
        !rec.saw_playing_during_encode,
        "clock must be paused while exporting"
    );
    assert!(engine.is_playing(), "playing state must be restored");
    assert_eq!(
        engine.clock().current_samples(),
        saved_samples,
        "playhead sample position must be restored identically"
    );

    // Also verify paused state restoration.
    engine.pause();
    let mut rec_paused = RecordingEncoder {
        video_calls: 0,
        audio_calls: 0,
        audio_samples_total: 0,
        has_nonzero_audio: false,
        saw_playing_during_encode: false,
        clock: engine.clock(),
    };
    engine
        .export_sequence_with(&mut rec_paused, 64, 36, |_, _| {})
        .expect("export paused demo");
    assert!(!engine.is_playing(), "paused state must be restored");
    assert_eq!(engine.clock().current_samples(), saved_samples);

    // 2. Verify drift-free sample totals at fractional frame rate (30000/1001 fps).
    let frac_fps = RationalFps {
        num: 30_000,
        den: 1001,
    };
    let frac_dur = frac_fps.frame_to_ticks(15);
    let frac_snap = Arc::new(TimelineSnapshot::new(
        "FracExport",
        frac_fps,
        32,
        18,
        48_000,
    ));
    let mut frac_engine = PlaybackEngine::from_snapshot(frac_snap);
    frac_engine
        .execute(TimelineCommand::AddTrack {
            kind: TrackKind::Video,
            name: "V1".to_owned(),
        })
        .expect("add V1");
    let media_id = frac_engine.snapshot().next_media_id();
    frac_engine
        .execute(TimelineCommand::AddMedia(vpaint_video_model::MediaRef {
            id: media_id,
            name: "Placeholder".to_owned(),
            path: "placeholder".to_owned(),
            duration: frac_dur,
            has_video: true,
            has_audio: false,
            width: 32,
            height: 18,
        }))
        .expect("add media");
    let v1 = frac_engine.snapshot().tracks[0].id;
    frac_engine
        .execute(TimelineCommand::AddClip {
            track: v1,
            media: media_id,
            start: Ticks::ZERO,
            duration: frac_dur,
            source_in: Ticks::ZERO,
            name: "FracClip".to_owned(),
            color_rgba: [120, 120, 120, 255],
            flags: ClipFlags::NONE,
        })
        .expect("add clip");

    let mut frac_rec = RecordingEncoder {
        video_calls: 0,
        audio_calls: 0,
        audio_samples_total: 0,
        has_nonzero_audio: false,
        saw_playing_during_encode: false,
        clock: frac_engine.clock(),
    };
    let frac_exported = frac_engine
        .export_sequence_with(&mut frac_rec, 32, 18, |_, _| {})
        .expect("export fractional fps");
    assert_eq!(frac_exported, 15);
    assert_eq!(frac_rec.video_calls, 15);
    assert_eq!(frac_rec.audio_calls, 15);
    assert_eq!(
        frac_rec.audio_samples_total,
        ticks_to_samples(frac_engine.total_duration(), 48_000)
    );
}
