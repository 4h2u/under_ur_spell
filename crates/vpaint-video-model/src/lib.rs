//! Immutable SoA IR and command model for the modular `vpaint-video` NLE.

pub mod command;
pub mod ids;
pub mod project;
pub mod time;
pub mod timeline;

use std::sync::Arc;

pub use command::{CommandHistory, TimelineCommand, apply_command};
pub use ids::{ClipFlags, ClipId, FrameId, MediaId, TrackId, TransitionId};
pub use project::{
    ClipEntry, PROJECT_SCHEMA_VERSION, ProjectFile, TrackEntry, from_json, from_project_file,
    to_json, to_project_file,
};
pub use time::{RationalFps, TIMEBASE_HZ, Ticks, TimeRange, samples_to_ticks, ticks_to_samples};
pub use timeline::{
    ClipMeta, EffectInstance, MediaRef, ModelError, TimelineSnapshot, TimelineSoA, Track,
    TrackKind, Transition, TransitionKind, VpaintClipLink,
};

/// Builds the reference demo timeline (`Project_01`, 1920x1080, 30 fps, 48 kHz).
pub fn demo_timeline() -> Arc<TimelineSnapshot> {
    let mut snap = TimelineSnapshot::new("Project_01", RationalFps::FPS_30, 1920, 1080, 48_000);

    // Media assets.
    let m_intro = snap.push_media(
        "Intro_Scenic.mp4",
        "media/Intro_Scenic.mp4",
        Ticks::from_seconds(60),
        true,
        true,
        1920,
        1080,
    );
    let m_lake = snap.push_media(
        "B-Roll_Lake.mp4",
        "media/B-Roll_Lake.mp4",
        Ticks::from_seconds(75),
        true,
        true,
        1920,
        1080,
    );
    let m_drone = snap.push_media(
        "Drone_Flight.mp4",
        "media/Drone_Flight.mp4",
        Ticks::from_seconds(90),
        true,
        false,
        1920,
        1080,
    );
    let m_music = snap.push_media(
        "Music_Ambient.wav",
        "media/Music_Ambient.wav",
        Ticks::from_seconds(180),
        false,
        true,
        0,
        0,
    );
    let m_vo = snap.push_media(
        "Dialogue_VO.wav",
        "media/Dialogue_VO.wav",
        Ticks::from_seconds(150),
        false,
        true,
        0,
        0,
    );
    let m_sfx = snap.push_media(
        "SFX_Water.wav",
        "media/SFX_Water.wav",
        Ticks::from_seconds(130),
        false,
        true,
        0,
        0,
    );

    // Video tracks: V2, V1 (2 video tracks).
    let _v2 = snap.push_track(TrackKind::Video, "Video");
    let v1 = snap.push_track(TrackKind::Video, "Video");

    // Audio tracks: A1, A2, A3 (3 audio tracks).
    let a1 = snap.push_track(TrackKind::Audio, "Music_Ambient");
    let a2 = snap.push_track(TrackKind::Audio, "Dialogue_VO");
    let a3 = snap.push_track(TrackKind::Audio, "SFX_Water");

    let video_color = [66, 133, 214, 255];
    let music_color = [74, 179, 128, 255];
    let vo_color = [96, 198, 168, 255];
    let sfx_color = [62, 160, 196, 255];

    // Clips on V1.
    let c_intro = snap.push_clip(
        v1,
        m_intro,
        Ticks::from_seconds(0),
        Ticks::from_seconds(45),
        Ticks::ZERO,
        "Intro_Scenic.mp4",
        video_color,
        ClipFlags::NONE,
    );
    let c_lake = snap.push_clip(
        v1,
        m_lake,
        Ticks::from_seconds(45),
        Ticks::from_seconds(55),
        Ticks::ZERO,
        "B-Roll_Lake.mp4",
        video_color,
        ClipFlags::NONE,
    );
    let _c_drone = snap.push_clip(
        v1,
        m_drone,
        Ticks::from_seconds(100),
        Ticks::from_seconds(65),
        Ticks::ZERO,
        "Drone_Flight.mp4",
        video_color,
        ClipFlags::NONE,
    );

    // Transition on V1.
    snap.push_transition(
        v1,
        c_intro,
        c_lake,
        TransitionKind::CrossDissolve,
        Ticks::from_seconds(1),
    );

    // Clips on A1 (Music_Ambient).
    snap.push_clip(
        a1,
        m_music,
        Ticks::from_seconds(0),
        Ticks::from_seconds(165),
        Ticks::ZERO,
        "Ambient_Bed_01.wav",
        music_color,
        ClipFlags::NONE,
    );

    // Clips on A2 (Dialogue_VO).
    snap.push_clip(
        a2,
        m_vo,
        Ticks::from_seconds(5),
        Ticks::from_seconds(37),
        Ticks::ZERO,
        "VO_Intro.wav",
        vo_color,
        ClipFlags::NONE,
    );
    snap.push_clip(
        a2,
        m_vo,
        Ticks::from_seconds(50),
        Ticks::from_seconds(46),
        Ticks::from_seconds(37),
        "VO_Lake_Narration.wav",
        vo_color,
        ClipFlags::NONE,
    );
    snap.push_clip(
        a2,
        m_vo,
        Ticks::from_seconds(108),
        Ticks::from_seconds(50),
        Ticks::from_seconds(83),
        "VO_Outro.wav",
        vo_color,
        ClipFlags::NONE,
    );

    // Clips on A3 (SFX_Water).
    snap.push_clip(
        a3,
        m_sfx,
        Ticks::from_seconds(42),
        Ticks::from_seconds(63),
        Ticks::ZERO,
        "Lake_Ambience.wav",
        sfx_color,
        ClipFlags::NONE,
    );
    snap.push_clip(
        a3,
        m_sfx,
        Ticks::from_seconds(105),
        Ticks::from_seconds(60),
        Ticks::from_seconds(63),
        "Gentle_Waves.wav",
        sfx_color,
        ClipFlags::NONE,
    );

    debug_assert_eq!(snap.validate_invariants(), Ok(()));
    Arc::new(snap)
}
