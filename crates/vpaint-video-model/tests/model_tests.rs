use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use vpaint_video_model::{
    ClipFlags, ClipId, CommandHistory, EffectInstance, FrameId, MediaId, ModelError,
    PROJECT_SCHEMA_VERSION, RationalFps, TIMEBASE_HZ, Ticks, TimeRange, TimelineCommand, TrackId,
    TrackKind, TransitionId, TransitionKind, VpaintClipLink, apply_command, demo_timeline,
    from_json, from_project_file, samples_to_ticks, ticks_to_samples, to_json, to_project_file,
};

#[test]
fn typed_ids_and_flags() {
    let m1 = MediaId::new(0, 1);
    let m2 = MediaId::new(0, 2);
    let c = ClipId::new(3, 7);
    let t = TrackId::new(1, 2);
    let tr = TransitionId::new(0, 9);
    let f = FrameId(42);

    assert_eq!(m1.index(), 0);
    assert_eq!(m1.generation(), 1);
    assert_ne!(m1, m2);
    assert!(m1 < m2);
    assert_eq!(m1.to_string(), "Media(0:1)");
    assert_eq!(c.to_string(), "Clip(3:7)");
    assert_eq!(t.to_string(), "Track(1:2)");
    assert_eq!(tr.to_string(), "Transition(0:9)");
    assert_eq!(f.to_string(), "Frame(42)");

    let mut set = HashSet::new();
    set.insert(m1);
    set.insert(m2);
    assert_eq!(set.len(), 2);

    let mut ordered = BTreeSet::new();
    ordered.insert(m2);
    ordered.insert(m1);
    assert_eq!(ordered.into_iter().collect::<Vec<_>>(), vec![m1, m2]);

    let mut flags = ClipFlags::NONE;
    assert!(!flags.is_disabled());
    assert!(!flags.is_locked());
    flags.insert(ClipFlags::DISABLED | ClipFlags::LINKED_AUDIO);
    assert!(flags.is_disabled());
    assert!(flags.is_linked_audio());
    assert!(!flags.is_locked());
    assert!(flags.contains(ClipFlags::DISABLED));
    flags.insert(ClipFlags::LOCKED | ClipFlags::HAS_VPAINT_EDIT | ClipFlags::REVERSED);
    assert!(flags.is_locked());
    assert!(flags.has_vpaint_edit());
    assert!(flags.is_reversed());
    flags.remove(ClipFlags::DISABLED);
    assert!(!flags.is_disabled());
    assert!(flags.is_locked());

    let json = serde_json::to_string(&flags).expect("serialize flags");
    let decoded: ClipFlags = serde_json::from_str(&json).expect("deserialize flags");
    assert_eq!(flags, decoded);
}

#[test]
fn ticks_and_time_range_operations() {
    assert_eq!(TIMEBASE_HZ, 90_000);
    assert_eq!(Ticks::from_seconds(2).0, 180_000);
    assert_eq!(Ticks::from_millis(500).0, 45_000);
    assert_eq!(Ticks(i64::MAX).checked_add(Ticks(1)), None);
    assert_eq!(Ticks(i64::MAX).saturating_add(Ticks(100)), Ticks(i64::MAX));
    assert_eq!(Ticks(i64::MIN).saturating_sub(Ticks(100)), Ticks(i64::MIN));
    assert!(Ticks(-1).is_negative());
    assert!(!Ticks::ZERO.is_negative());

    let a = TimeRange::new(Ticks::from_seconds(10), Ticks::from_seconds(20));
    let b = TimeRange::new(Ticks::from_seconds(25), Ticks::from_seconds(15));
    let touching = TimeRange::new(Ticks::from_seconds(30), Ticks::from_seconds(10));
    let empty = TimeRange::new(Ticks::from_seconds(15), Ticks::ZERO);

    assert_eq!(a.end(), Ticks::from_seconds(30));
    assert!(!a.is_empty());
    assert!(empty.is_empty());
    assert!(a.contains(Ticks::from_seconds(10)));
    assert!(a.contains(Ticks::from_seconds(29)));
    assert!(!a.contains(Ticks::from_seconds(30)));
    assert!(!empty.contains(Ticks::from_seconds(15)));

    assert!(a.overlaps(b));
    assert!(!a.overlaps(touching));
    assert!(!a.overlaps(empty));

    assert_eq!(
        a.union(b),
        TimeRange::new(Ticks::from_seconds(10), Ticks::from_seconds(30))
    );
    assert_eq!(a.union(empty), a);
    assert_eq!(empty.union(a), a);

    assert_eq!(
        a.intersect(b),
        Some(TimeRange::new(
            Ticks::from_seconds(25),
            Ticks::from_seconds(5)
        ))
    );
    assert_eq!(a.intersect(touching), None);
    assert_eq!(a.intersect(empty), None);
}

#[test]
fn rational_timebase_roundtrip_100k_frames_all_presets() {
    let presets = [
        RationalFps::FPS_23_976,
        RationalFps::FPS_24,
        RationalFps::FPS_25,
        RationalFps::FPS_29_97,
        RationalFps::FPS_30,
        RationalFps::FPS_60,
    ];

    for fps in presets {
        for frame in 0..=100_000_i64 {
            let ticks = fps.frame_to_ticks(frame);
            let roundtrip = fps.ticks_to_frame(ticks);
            assert_eq!(
                roundtrip, frame,
                "drift at fps={fps}, frame={frame}, ticks={ticks}"
            );
        }
        // Spot-check negative frame indices.
        for frame in [-1, -24, -1_000, -100_000] {
            let ticks = fps.frame_to_ticks(frame);
            assert_eq!(fps.ticks_to_frame(ticks), frame);
        }
    }
}

#[test]
fn audio_sample_conversions_roundtrip() {
    for sample_rate in [44_100_u32, 48_000, 96_000] {
        // Exact at 1-second boundaries.
        let one_sec = Ticks::from_seconds(1);
        let samples = ticks_to_samples(one_sec, sample_rate);
        assert_eq!(samples, sample_rate as i64);
        assert_eq!(samples_to_ticks(samples, sample_rate), one_sec);

        // Long duration roundtrip stays within +/- 1 sample (no drift).
        for sec in [0_i64, 1, 60, 3_600, 36_000] {
            let expected = sec * sample_rate as i64;
            let t = samples_to_ticks(expected, sample_rate);
            let back = ticks_to_samples(t, sample_rate);
            assert!((back - expected).abs() <= 1);
        }
    }
    assert_eq!(ticks_to_samples(Ticks::from_seconds(1), 0), 0);
    assert_eq!(samples_to_ticks(48_000, 0), Ticks::ZERO);
}

#[test]
fn timecode_formatting() {
    let fps30 = RationalFps::FPS_30;
    // 00:01:24:12 at 30 fps = (60 + 24) * 30 + 12 = 2532 frames.
    let tc_ticks = fps30.frame_to_ticks((60 + 24) * 30 + 12);
    assert_eq!(fps30.format_timecode(tc_ticks), "00:01:24:12");

    assert_eq!(fps30.format_timecode(Ticks::ZERO), "00:00:00:00");
    assert_eq!(
        fps30.format_timecode(Ticks::from_seconds(3661)),
        "01:01:01:00"
    );
    assert_eq!(
        fps30.format_timecode(fps30.frame_to_ticks(-35)),
        "-00:00:01:05"
    );

    assert_eq!(
        RationalFps::FPS_24.format_timecode(RationalFps::FPS_24.frame_to_ticks(24 * 65 + 7)),
        "00:01:05:07"
    );
    assert_eq!(
        RationalFps::FPS_25.format_timecode(RationalFps::FPS_25.frame_to_ticks(25 * 90 + 19)),
        "00:01:30:19"
    );
    assert_eq!(
        RationalFps::FPS_60.format_timecode(RationalFps::FPS_60.frame_to_ticks(60 * 12 + 45)),
        "00:00:12:45"
    );
}

#[test]
fn demo_timeline_layout_and_invariants() {
    let demo = demo_timeline();
    assert_eq!(demo.validate_invariants(), Ok(()));
    assert_eq!(demo.name, "Project_01");
    assert_eq!(demo.width, 1920);
    assert_eq!(demo.height, 1080);
    assert_eq!(demo.fps, RationalFps::FPS_30);
    assert_eq!(demo.sample_rate, 48_000);
    assert_eq!(demo.video_track_count(), 2);
    assert_eq!(demo.audio_track_count(), 3);
    assert_eq!(demo.total_duration(), Ticks::from_seconds(165));
    assert_eq!(demo.transitions.len(), 1);

    let v1 = demo.tracks[1].id;
    let v1_names: Vec<&str> = (0..demo.clips.len())
        .filter(|&i| demo.clips.clip_track[i] == v1)
        .map(|i| demo.clips.clip_meta[i].name.as_str())
        .collect();
    assert_eq!(
        v1_names,
        vec!["Intro_Scenic.mp4", "B-Roll_Lake.mp4", "Drone_Flight.mp4"]
    );
    assert_eq!(demo.tracks[2].name, "Music_Ambient");
    assert_eq!(demo.tracks[3].name, "Dialogue_VO");
    assert_eq!(demo.tracks[4].name, "SFX_Water");
    assert!(demo.clip_count() >= 9);
}

#[test]
fn soa_invariant_validation_rejects_bad_states() {
    let base = demo_timeline();
    let v1 = base.tracks[1].id;
    let m0 = base.media[0].id;

    // Overlapping clips on same track.
    let mut bad = (*base).clone();
    bad.clips.clip_start[1] = Ticks::from_seconds(44);
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::ClipOverlap { track, .. }) if track == v1
    ));

    // Negative start.
    let mut bad = (*base).clone();
    bad.clips.clip_start[0] = Ticks(-1);
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::NegativeStart { .. })
    ));

    // Zero duration.
    let mut bad = (*base).clone();
    bad.clips.clip_duration[0] = Ticks::ZERO;
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::NonPositiveDuration { .. })
    ));

    // Negative source_in.
    let mut bad = (*base).clone();
    bad.clips.clip_source_in[0] = Ticks(-10);
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::NegativeSourceIn { .. })
    ));

    // Invalid gain / opacity.
    let mut bad = (*base).clone();
    bad.clips.clip_gain[0] = -0.5;
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::InvalidGain(_))
    ));

    let mut bad = (*base).clone();
    bad.clips.clip_opacity[0] = 1.5;
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::InvalidOpacity(_))
    ));

    // SoA column length mismatch.
    let mut bad = (*base).clone();
    bad.clips.clip_gain.pop();
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::SoaLengthMismatch {
            column: "clip_gain",
            ..
        })
    ));

    // Duplicate clip ID.
    let mut bad = (*base).clone();
    bad.clips.clip_id[1] = bad.clips.clip_id[0];
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::DuplicateClipId(_))
    ));

    // Missing media / track.
    let mut bad = (*base).clone();
    bad.clips.clip_media[0] = MediaId::new(999, 999);
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::MediaNotFound(_))
    ));

    let mut bad = (*base).clone();
    bad.clips.clip_track[0] = TrackId::new(999, 999);
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::TrackNotFound(_))
    ));

    // Valid touching clip via AddClip succeeds.
    let v2 = base.tracks[0].id;
    let added = apply_command(
        &base,
        &TimelineCommand::AddClip {
            track: v2,
            media: m0,
            start: Ticks::from_seconds(10),
            duration: Ticks::from_seconds(5),
            source_in: Ticks::ZERO,
            name: "Overlay_A".to_owned(),
            color_rgba: [200, 100, 50, 255],
            flags: ClipFlags::NONE,
        },
    )
    .expect("add clip");
    let added2 = apply_command(
        &added,
        &TimelineCommand::AddClip {
            track: v2,
            media: m0,
            start: Ticks::from_seconds(15),
            duration: Ticks::from_seconds(5),
            source_in: Ticks::from_seconds(5),
            name: "Overlay_B".to_owned(),
            color_rgba: [200, 100, 50, 255],
            flags: ClipFlags::NONE,
        },
    )
    .expect("touching clip should not overlap");
    assert_eq!(added2.validate_invariants(), Ok(()));
}

#[test]
fn all_timeline_commands_and_dirty_ranges() {
    let base = demo_timeline();
    let v2 = base.tracks[0].id;
    let v1 = base.tracks[1].id;
    let m0 = base.media[0].id;
    let c_intro = base.clips.clip_id[0];
    let c_lake = base.clips.clip_id[1];
    let c_drone = base.clips.clip_id[2];

    // AddTrack & SetTrackFlags & RemoveTrack.
    let s1 = apply_command(
        &base,
        &TimelineCommand::AddTrack {
            kind: TrackKind::Video,
            name: "V3_Titles".to_owned(),
        },
    )
    .expect("add track");
    assert_eq!(s1.video_track_count(), 3);
    let v3 = s1.tracks.last().unwrap().id;

    let s2 = apply_command(
        &s1,
        &TimelineCommand::SetTrackFlags {
            track: v3,
            muted: Some(true),
            solo: Some(false),
            locked: Some(true),
        },
    )
    .expect("lock track");
    assert!(s2.track(v3).unwrap().locked);
    assert!(s2.track(v3).unwrap().muted);

    // Locked track blocks mutations.
    assert!(matches!(
        apply_command(&s2, &TimelineCommand::RemoveTrack { track: v3 }),
        Err(ModelError::TrackLocked(id)) if id == v3
    ));
    assert!(matches!(
        apply_command(
            &s2,
            &TimelineCommand::AddClip {
                track: v3,
                media: m0,
                start: Ticks::ZERO,
                duration: Ticks::from_seconds(5),
                source_in: Ticks::ZERO,
                name: "Blocked".to_owned(),
                color_rgba: [0, 0, 0, 255],
                flags: ClipFlags::NONE,
            }
        ),
        Err(ModelError::TrackLocked(id)) if id == v3
    ));

    let s3 = apply_command(
        &s2,
        &TimelineCommand::SetTrackFlags {
            track: v3,
            muted: None,
            solo: None,
            locked: Some(false),
        },
    )
    .expect("unlock track");
    let s4 = apply_command(&s3, &TimelineCommand::RemoveTrack { track: v3 }).expect("remove track");
    assert_eq!(s4.video_track_count(), 2);

    // AddClip + reject overlap.
    let s_add = apply_command(
        &base,
        &TimelineCommand::AddClip {
            track: v2,
            media: m0,
            start: Ticks::from_seconds(10),
            duration: Ticks::from_seconds(10),
            source_in: Ticks::ZERO,
            name: "B-Roll_Overlay".to_owned(),
            color_rgba: [180, 120, 220, 255],
            flags: ClipFlags::NONE,
        },
    )
    .expect("add clip");
    let overlay_id = s_add.clips.clip_id.last().copied().unwrap();
    assert_eq!(
        s_add.dirty_ranges,
        vec![TimeRange::new(
            Ticks::from_seconds(10),
            Ticks::from_seconds(10)
        )]
    );
    assert!(matches!(
        apply_command(
            &s_add,
            &TimelineCommand::AddClip {
                track: v2,
                media: m0,
                start: Ticks::from_seconds(15),
                duration: Ticks::from_seconds(10),
                source_in: Ticks::ZERO,
                name: "Overlap".to_owned(),
                color_rgba: [0, 0, 0, 255],
                flags: ClipFlags::NONE,
            }
        ),
        Err(ModelError::ClipOverlap { .. })
    ));

    // MoveClip.
    let s_moved = apply_command(
        &s_add,
        &TimelineCommand::MoveClip {
            clip: overlay_id,
            target_track: v2,
            new_start: Ticks::from_seconds(30),
        },
    )
    .expect("move clip");
    let moved_idx = s_moved.clips.find_index(overlay_id).unwrap();
    assert_eq!(s_moved.clips.clip_start[moved_idx], Ticks::from_seconds(30));
    assert_eq!(
        s_moved.dirty_ranges,
        vec![
            TimeRange::new(Ticks::from_seconds(10), Ticks::from_seconds(10)),
            TimeRange::new(Ticks::from_seconds(30), Ticks::from_seconds(10)),
        ]
    );

    // MoveClip into occupied region on V1 fails.
    assert!(matches!(
        apply_command(
            &s_moved,
            &TimelineCommand::MoveClip {
                clip: overlay_id,
                target_track: v1,
                new_start: Ticks::from_seconds(10),
            }
        ),
        Err(ModelError::ClipOverlap { .. })
    ));

    // TrimClip.
    let s_trim = apply_command(
        &s_moved,
        &TimelineCommand::TrimClip {
            clip: overlay_id,
            new_start: Ticks::from_seconds(32),
            new_duration: Ticks::from_seconds(12),
            new_source_in: Ticks::from_seconds(2),
        },
    )
    .expect("trim clip");
    let trim_idx = s_trim.clips.find_index(overlay_id).unwrap();
    assert_eq!(s_trim.clips.clip_start[trim_idx], Ticks::from_seconds(32));
    assert_eq!(
        s_trim.clips.clip_duration[trim_idx],
        Ticks::from_seconds(12)
    );
    assert_eq!(
        s_trim.clips.clip_source_in[trim_idx],
        Ticks::from_seconds(2)
    );

    // SplitClip on c_intro (0..45) at 20s updates outgoing transition to right half.
    let s_split = apply_command(
        &base,
        &TimelineCommand::SplitClip {
            clip: c_intro,
            at: Ticks::from_seconds(20),
        },
    )
    .expect("split clip");
    assert_eq!(s_split.clip_count(), base.clip_count() + 1);
    let left_idx = s_split.clips.find_index(c_intro).unwrap();
    let right_idx = left_idx + 1;
    let right_id = s_split.clips.clip_id[right_idx];
    assert_eq!(
        s_split.clips.clip_duration[left_idx],
        Ticks::from_seconds(20)
    );
    assert_eq!(s_split.clips.clip_start[right_idx], Ticks::from_seconds(20));
    assert_eq!(
        s_split.clips.clip_duration[right_idx],
        Ticks::from_seconds(25)
    );
    assert_eq!(
        s_split.clips.clip_source_in[right_idx],
        Ticks::from_seconds(20)
    );
    assert_eq!(s_split.transitions[0].from_clip, right_id);
    assert_eq!(
        s_split.dirty_ranges,
        vec![TimeRange::new(Ticks::ZERO, Ticks::from_seconds(45))]
    );

    // Reject split at boundary.
    assert!(matches!(
        apply_command(
            &base,
            &TimelineCommand::SplitClip {
                clip: c_intro,
                at: Ticks::ZERO,
            }
        ),
        Err(ModelError::InvalidSplitPoint { .. })
    ));

    // SlipClip.
    let s_slip = apply_command(
        &s_split,
        &TimelineCommand::SlipClip {
            clip: right_id,
            delta: Ticks::from_seconds(-5),
        },
    )
    .expect("slip clip");
    let r_idx = s_slip.clips.find_index(right_id).unwrap();
    assert_eq!(s_slip.clips.clip_source_in[r_idx], Ticks::from_seconds(15));
    assert!(matches!(
        apply_command(
            &s_slip,
            &TimelineCommand::SlipClip {
                clip: right_id,
                delta: Ticks::from_seconds(-20),
            }
        ),
        Err(ModelError::NegativeSourceIn { .. })
    ));

    // RippleDelete removes c_lake (45..100) and shifts c_drone (100..165) -> (45..110).
    let s_ripple = apply_command(&base, &TimelineCommand::RippleDelete { clip: c_lake })
        .expect("ripple delete");
    assert_eq!(s_ripple.clips.find_index(c_lake), None);
    let drone_idx = s_ripple.clips.find_index(c_drone).unwrap();
    assert_eq!(
        s_ripple.clips.clip_start[drone_idx],
        Ticks::from_seconds(45)
    );
    assert_eq!(
        s_ripple.clips.clip_duration[drone_idx],
        Ticks::from_seconds(65)
    );
    assert!(s_ripple.transitions.is_empty());
    assert_eq!(
        s_ripple.dirty_ranges,
        vec![TimeRange::new(
            Ticks::from_seconds(45),
            Ticks::from_seconds(120)
        )]
    );

    // SetClipGain & SetClipOpacity.
    let s_gain = apply_command(
        &base,
        &TimelineCommand::SetClipGain {
            clip: c_intro,
            gain: 0.75,
        },
    )
    .expect("set gain");
    assert!((s_gain.clips.clip_gain[0] - 0.75).abs() < 1e-6);
    assert!(matches!(
        apply_command(
            &base,
            &TimelineCommand::SetClipGain {
                clip: c_intro,
                gain: f32::NAN,
            }
        ),
        Err(ModelError::InvalidGain(_))
    ));

    let s_op = apply_command(
        &s_gain,
        &TimelineCommand::SetClipOpacity {
            clip: c_intro,
            opacity: 0.5,
        },
    )
    .expect("set opacity");
    assert!((s_op.clips.clip_opacity[0] - 0.5).abs() < 1e-6);
    assert!(matches!(
        apply_command(
            &base,
            &TimelineCommand::SetClipOpacity {
                clip: c_intro,
                opacity: 1.2,
            }
        ),
        Err(ModelError::InvalidOpacity(_))
    ));

    // AddTransition.
    let s_tr = apply_command(
        &base,
        &TimelineCommand::AddTransition {
            track: v1,
            from_clip: c_lake,
            to_clip: c_drone,
            kind: TransitionKind::DipToBlack,
            duration: Ticks::from_seconds(2),
        },
    )
    .expect("add transition");
    assert_eq!(s_tr.transitions.len(), 2);
    assert_eq!(
        s_tr.dirty_ranges,
        vec![TimeRange::new(
            Ticks::from_seconds(99),
            Ticks::from_seconds(2)
        )]
    );

    // LinkVpaintEdit.
    let link = VpaintClipLink {
        document_path: "edits/intro_paint.pdn".to_owned(),
        document_version: 4,
        source_in: Ticks::from_seconds(2),
        source_out: Ticks::from_seconds(12),
    };
    let s_link = apply_command(
        &base,
        &TimelineCommand::LinkVpaintEdit {
            clip: c_intro,
            link: link.clone(),
        },
    )
    .expect("link vpaint edit");
    assert!(s_link.clips.clip_flags[0].has_vpaint_edit());
    assert_eq!(s_link.clips.clip_meta[0].vpaint_link, Some(link));

    // RemoveClip.
    let s_rm = apply_command(&s_link, &TimelineCommand::RemoveClip { clip: c_intro })
        .expect("remove clip");
    assert_eq!(s_rm.clip_count(), base.clip_count() - 1);
    assert!(s_rm.transitions.is_empty());
}

#[test]
fn command_history_undo_redo_and_capacity() {
    let initial = demo_timeline();
    let c_intro = initial.clips.clip_id[0];
    let mut history = CommandHistory::new(Arc::clone(&initial), 2);

    assert!(!history.can_undo());
    assert!(!history.can_redo());

    let s1 = history
        .execute(&TimelineCommand::SetClipGain {
            clip: c_intro,
            gain: 0.5,
        })
        .expect("exec 1");
    let s2 = history
        .execute(&TimelineCommand::SetClipOpacity {
            clip: c_intro,
            opacity: 0.4,
        })
        .expect("exec 2");
    let s3 = history
        .execute(&TimelineCommand::SplitClip {
            clip: c_intro,
            at: Ticks::from_seconds(15),
        })
        .expect("exec 3");

    // Failed command leaves history intact.
    assert!(
        history
            .execute(&TimelineCommand::SetClipOpacity {
                clip: c_intro,
                opacity: -1.0,
            })
            .is_err()
    );
    assert_eq!(history.current(), &s3);
    assert_eq!(history.undo_len(), 2); // capped at 2

    let u1 = history.undo().expect("undo to s2");
    assert_eq!(u1, s2);
    assert_eq!(u1.dirty_ranges, s2.dirty_ranges);
    assert!(history.can_redo());

    let u2 = history.undo().expect("undo to s1");
    assert_eq!(u2, s1);
    assert_eq!(u2.dirty_ranges, s1.dirty_ranges);
    assert!(!history.can_undo()); // initial was evicted by capacity 2

    let r1 = history.redo().expect("redo to s2");
    assert_eq!(r1, s2);
    assert_eq!(r1.dirty_ranges, s2.dirty_ranges);

    // Executing a new command clears the redo stack.
    let s4 = history
        .execute(&TimelineCommand::SetClipGain {
            clip: c_intro,
            gain: 1.25,
        })
        .expect("exec 4");
    assert!(!history.can_redo());
    assert_eq!(history.current(), &s4);
}

#[test]
fn project_file_json_roundtrip() {
    let base = demo_timeline();
    let c_intro = base.clips.clip_id[0];

    // Enrich snapshot with effect + vpaint link + adjusted gain/opacity.
    let mut enriched = (*apply_command(
        &base,
        &TimelineCommand::LinkVpaintEdit {
            clip: c_intro,
            link: VpaintClipLink {
                document_path: "edits/shot01.pdn".to_owned(),
                document_version: 3,
                source_in: Ticks::from_seconds(1),
                source_out: Ticks::from_seconds(10),
            },
        },
    )
    .unwrap())
    .clone();
    enriched.clips.clip_gain[0] = 0.8;
    enriched.clips.clip_opacity[0] = 0.9;
    enriched.clips.clip_meta[0].effects.push(EffectInstance {
        id: "color.exposure".to_owned(),
        enabled: true,
        params: vec![("ev".to_owned(), 0.35), ("contrast".to_owned(), 1.1)],
    });

    let project = to_project_file(&enriched);
    assert_eq!(project.schema, PROJECT_SCHEMA_VERSION);
    let restored_from_struct = from_project_file(&project).expect("from project file");

    let json = to_json(&enriched).expect("to json");
    let restored = from_json(&json).expect("from json");

    assert_eq!(restored, restored_from_struct);
    assert_eq!(restored.version, enriched.version);
    assert_eq!(restored.name, enriched.name);
    assert_eq!(restored.fps, enriched.fps);
    assert_eq!(restored.width, enriched.width);
    assert_eq!(restored.height, enriched.height);
    assert_eq!(restored.sample_rate, enriched.sample_rate);
    assert_eq!(restored.media, enriched.media);
    assert_eq!(restored.tracks, enriched.tracks);
    assert_eq!(restored.transitions, enriched.transitions);
    assert_eq!(restored.clip_count(), enriched.clip_count());

    for i in 0..enriched.clip_count() {
        let cid = enriched.clips.clip_id[i];
        let j = restored.clips.find_index(cid).expect("clip id preserved");
        assert_eq!(restored.clips.clip_start[j], enriched.clips.clip_start[i]);
        assert_eq!(
            restored.clips.clip_duration[j],
            enriched.clips.clip_duration[i]
        );
        assert_eq!(
            restored.clips.clip_source_in[j],
            enriched.clips.clip_source_in[i]
        );
        assert_eq!(restored.clips.clip_media[j], enriched.clips.clip_media[i]);
        assert_eq!(restored.clips.clip_track[j], enriched.clips.clip_track[i]);
        assert_eq!(restored.clips.clip_flags[j], enriched.clips.clip_flags[i]);
        assert_eq!(restored.clips.clip_gain[j], enriched.clips.clip_gain[i]);
        assert_eq!(
            restored.clips.clip_opacity[j],
            enriched.clips.clip_opacity[i]
        );
        assert_eq!(restored.clips.clip_meta[j], enriched.clips.clip_meta[i]);
    }

    // Mutating the loaded snapshot allocates fresh IDs without collisions.
    let v2 = restored.tracks[0].id;
    let m0 = restored.media[0].id;
    let after_load = apply_command(
        &restored,
        &TimelineCommand::AddClip {
            track: v2,
            media: m0,
            start: Ticks::ZERO,
            duration: Ticks::from_seconds(5),
            source_in: Ticks::ZERO,
            name: "PostLoad".to_owned(),
            color_rgba: [255, 255, 255, 255],
            flags: ClipFlags::NONE,
        },
    )
    .expect("add clip after load");
    assert_eq!(after_load.validate_invariants(), Ok(()));

    // Reject unsupported schema version.
    let mut bad_project = project;
    bad_project.schema = "unknown/99.0".to_owned();
    assert!(matches!(
        from_project_file(&bad_project),
        Err(ModelError::Serialization(_))
    ));
}

#[test]
fn add_media_command_and_undo_redo() {
    use vpaint_video_model::MediaRef;

    let initial = demo_timeline();
    let initial_len = initial.media.len();
    let new_id = initial.next_media_id();
    assert!(initial.media(new_id).is_none());

    let media_ref = MediaRef {
        id: new_id,
        name: "Imported.mp4".to_owned(),
        path: "/tmp/Imported.mp4".to_owned(),
        duration: Ticks::from_seconds(12),
        has_video: true,
        has_audio: true,
        width: 1280,
        height: 720,
    };

    let mut history = CommandHistory::new(Arc::clone(&initial), 16);
    let after_add = history
        .execute(&TimelineCommand::AddMedia(media_ref.clone()))
        .expect("AddMedia should succeed");
    assert_eq!(after_add.media.len(), initial_len + 1);
    assert_eq!(after_add.media(new_id), Some(&media_ref));
    assert_ne!(after_add.next_media_id(), new_id);

    // Duplicate MediaId must be rejected without mutating history.
    assert!(matches!(
        history.execute(&TimelineCommand::AddMedia(media_ref.clone())),
        Err(ModelError::DuplicateMediaId(id)) if id == new_id
    ));
    assert_eq!(history.current().media.len(), initial_len + 1);

    // Undo removes the media ref; redo restores it.
    let undone = history.undo().expect("undo AddMedia");
    assert_eq!(undone.media.len(), initial_len);
    assert!(undone.media(new_id).is_none());

    let redone = history.redo().expect("redo AddMedia");
    assert_eq!(redone.media.len(), initial_len + 1);
    assert_eq!(redone.media(new_id), Some(&media_ref));
}

#[test]
fn clip_effect_commands_validation_and_undo_redo() {
    let initial = demo_timeline();
    let v1 = initial.tracks[1].id;
    let c_intro = initial.clips.clip_id[0];
    let intro_range = initial.clips.clip_range(0);
    let mut history = CommandHistory::new(Arc::clone(&initial), 16);

    let grade = EffectInstance {
        id: "color_grade".to_owned(),
        enabled: true,
        params: vec![
            ("lift".to_owned(), 0.0),
            ("gamma".to_owned(), 1.0),
            ("gain".to_owned(), 1.25),
        ],
    };
    let blur = EffectInstance {
        id: "gaussian_blur".to_owned(),
        enabled: true,
        params: vec![("sigma".to_owned(), 2.0)],
    };

    // AddClipEffect succeeds, bumps version, and marks clip_range dirty.
    let s1 = history
        .execute(&TimelineCommand::AddClipEffect {
            clip: c_intro,
            effect: grade.clone(),
        })
        .expect("add color_grade");
    assert_eq!(s1.version, initial.version + 1);
    assert_eq!(s1.clips.clip_meta[0].effects, vec![grade.clone()]);
    assert_eq!(s1.dirty_ranges, vec![intro_range]);

    let s2 = history
        .execute(&TimelineCommand::AddClipEffect {
            clip: c_intro,
            effect: blur.clone(),
        })
        .expect("add gaussian_blur");
    assert_eq!(s2.clips.clip_meta[0].effects.len(), 2);
    assert_eq!(s2.dirty_ranges, vec![intro_range]);

    // UpdateClipEffect updates enabled flag and params.
    let updated_params = vec![
        ("lift".to_owned(), 0.05),
        ("gamma".to_owned(), 0.9),
        ("gain".to_owned(), 1.5),
    ];
    let s3 = history
        .execute(&TimelineCommand::UpdateClipEffect {
            clip: c_intro,
            index: 0,
            enabled: false,
            params: updated_params.clone(),
        })
        .expect("update color_grade");
    assert!(!s3.clips.clip_meta[0].effects[0].enabled);
    assert_eq!(s3.clips.clip_meta[0].effects[0].params, updated_params);
    assert_eq!(s3.dirty_ranges, vec![intro_range]);

    // RemoveClipEffect removes index 0, shifting blur down to index 0.
    let s4 = history
        .execute(&TimelineCommand::RemoveClipEffect {
            clip: c_intro,
            index: 0,
        })
        .expect("remove color_grade");
    assert_eq!(s4.clips.clip_meta[0].effects, vec![blur]);
    assert_eq!(s4.dirty_ranges, vec![intro_range]);

    // Out-of-bounds index rejected for Update and Remove.
    assert!(matches!(
        history.execute(&TimelineCommand::UpdateClipEffect {
            clip: c_intro,
            index: 1,
            enabled: true,
            params: vec![],
        }),
        Err(ModelError::InvalidEffectIndex { clip, index: 1 }) if clip == c_intro
    ));
    assert!(matches!(
        history.execute(&TimelineCommand::RemoveClipEffect {
            clip: c_intro,
            index: 5,
        }),
        Err(ModelError::InvalidEffectIndex { clip, index: 5 }) if clip == c_intro
    ));

    // Non-finite parameter values rejected for Add and Update.
    assert!(matches!(
        history.execute(&TimelineCommand::AddClipEffect {
            clip: c_intro,
            effect: EffectInstance {
                id: "film_grain".to_owned(),
                enabled: true,
                params: vec![("strength".to_owned(), f32::NAN)],
            },
        }),
        Err(ModelError::InvalidEffectParam(_))
    ));
    assert!(matches!(
        history.execute(&TimelineCommand::UpdateClipEffect {
            clip: c_intro,
            index: 0,
            enabled: true,
            params: vec![("sigma".to_owned(), f32::INFINITY)],
        }),
        Err(ModelError::InvalidEffectParam(_))
    ));

    // Missing clip rejected.
    let bogus_clip = ClipId::new(999, 999);
    assert!(matches!(
        history.execute(&TimelineCommand::RemoveClipEffect {
            clip: bogus_clip,
            index: 0,
        }),
        Err(ModelError::ClipNotFound(id)) if id == bogus_clip
    ));

    // Locked track blocks Add/Update/Remove.
    let locked = apply_command(
        &s4,
        &TimelineCommand::SetTrackFlags {
            track: v1,
            muted: None,
            solo: None,
            locked: Some(true),
        },
    )
    .expect("lock v1");
    assert!(matches!(
        apply_command(
            &locked,
            &TimelineCommand::AddClipEffect {
                clip: c_intro,
                effect: grade.clone(),
            }
        ),
        Err(ModelError::TrackLocked(id)) if id == v1
    ));
    assert!(matches!(
        apply_command(
            &locked,
            &TimelineCommand::UpdateClipEffect {
                clip: c_intro,
                index: 0,
                enabled: false,
                params: vec![],
            }
        ),
        Err(ModelError::TrackLocked(id)) if id == v1
    ));
    assert!(matches!(
        apply_command(
            &locked,
            &TimelineCommand::RemoveClipEffect {
                clip: c_intro,
                index: 0,
            }
        ),
        Err(ModelError::TrackLocked(id)) if id == v1
    ));

    // Direct invariant validation also rejects non-finite effect params.
    let mut bad = (*s4).clone();
    bad.clips.clip_meta[0].effects[0]
        .params
        .push(("sigma".to_owned(), f32::NEG_INFINITY));
    assert!(matches!(
        bad.validate_invariants(),
        Err(ModelError::InvalidEffectParam(_))
    ));

    // Full undo/redo equivalence across all 4 commands.
    assert_eq!(history.undo(), Some(s3.clone()));
    assert_eq!(history.undo(), Some(s2.clone()));
    assert_eq!(history.undo(), Some(s1.clone()));
    assert_eq!(history.undo(), Some(initial));
    assert!(!history.can_undo());

    assert_eq!(history.redo(), Some(s1));
    assert_eq!(history.redo(), Some(s2));
    assert_eq!(history.redo(), Some(s3));
    assert_eq!(history.redo(), Some(s4));
    assert!(!history.can_redo());
}
