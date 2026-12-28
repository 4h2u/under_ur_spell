//! Real-time audio primitives for the `vpaint-video` NLE workspace.

pub mod backend;
pub mod clock;
pub mod mixer;
pub mod peaks;
pub mod ring;

pub use backend::{
    AudioBackendKind, AudioError, AudioOutputBackend, NullAudioBackend, open_best_audio_backend,
};
#[cfg(target_os = "linux")]
pub use backend::{LinuxAlsaPipewireBackend, LinuxAudioStub};
pub use clock::{AudioMasterClock, DEFAULT_SAMPLE_RATE};
pub use mixer::{AudioClipRef, AudioTrackState, mix_interleaved_stereo};
pub use peaks::{Peak, WaveformPeakCache, synthetic_peaks};
pub use ring::{RingConsumer, RingProducer, SpscRingBuffer, spsc_channel};
