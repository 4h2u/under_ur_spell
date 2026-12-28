//! Headless scheduling, playback, and live session engine for the modular `vpaint-video` NLE.

pub mod ipc;
pub mod playback;
pub mod schedule;
pub mod scheduler;
pub mod session;

pub use ipc::{IpcMessage, IpcSessionClient, IpcSessionServer, default_session_socket_path};
pub use playback::{EngineError, PlaybackEngine};
pub use schedule::{
    ActiveAudio, ActiveLayer, ActiveTransition, CompiledSchedule, FramePlan, ScheduledClip,
    ScheduledTrack, compile_schedule,
};
pub use scheduler::{
    CancellationToken, JobHandle, JobId, JobPoolKind, JobPriority, JobScheduler, JobSubmission,
    SchedulerStats,
};
pub use session::{
    SessionBridge, SessionUpdate, SessionUpdateStatus, clip_id_to_u64, media_id_to_u64,
};
