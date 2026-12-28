//! Audio output backend trait, headless null sink, and Linux readiness stubs.

use thiserror::Error;

use crate::clock::DEFAULT_SAMPLE_RATE;

/// Identifier for supported and planned audio output backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioBackendKind {
    Null,
    PipeWire,
    Alsa,
    FutureWasapi,
}

/// Errors produced by audio output backends.
#[derive(Debug, Error)]
pub enum AudioError {
    /// Attempted to push samples while the backend is stopped.
    #[error("audio backend '{0}' is not running")]
    NotRunning(&'static str),
    /// Backend is not available or not linked in this build.
    #[error("audio backend '{name}' is unavailable: {reason}")]
    BackendUnavailable { name: &'static str, reason: String },
}

/// Common interface for real-time and headless audio output sinks.
pub trait AudioOutputBackend: Send {
    fn name(&self) -> &str;
    fn kind(&self) -> AudioBackendKind;
    fn sample_rate(&self) -> u32;
    fn channels(&self) -> u16;
    fn is_running(&self) -> bool;
    fn start(&mut self) -> Result<(), AudioError>;
    fn stop(&mut self) -> Result<(), AudioError>;
    fn push_samples(&mut self, interleaved: &[f32]) -> Result<usize, AudioError>;
}

/// Fully functional headless sink for CI, tests, and offline rendering.
pub struct NullAudioBackend {
    sample_rate: u32,
    channels: u16,
    running: bool,
    pushed_samples: u64,
    last_peak: f32,
}

impl Default for NullAudioBackend {
    fn default() -> Self {
        Self::new(DEFAULT_SAMPLE_RATE, 2)
    }
}

impl NullAudioBackend {
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            running: false,
            pushed_samples: 0,
            last_peak: 0.0,
        }
    }

    /// Total number of scalar sample values accepted via `push_samples`.
    #[inline]
    pub fn pushed_samples(&self) -> u64 {
        self.pushed_samples
    }

    /// Absolute peak value observed in the most recent non-empty push.
    #[inline]
    pub fn last_peak(&self) -> f32 {
        self.last_peak
    }

    /// Resets cumulative sample count and last peak statistics.
    pub fn reset_stats(&mut self) {
        self.pushed_samples = 0;
        self.last_peak = 0.0;
    }
}

impl AudioOutputBackend for NullAudioBackend {
    fn name(&self) -> &str {
        "null"
    }

    fn kind(&self) -> AudioBackendKind {
        AudioBackendKind::Null
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn is_running(&self) -> bool {
        self.running
    }

    fn start(&mut self) -> Result<(), AudioError> {
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        self.running = false;
        Ok(())
    }

    fn push_samples(&mut self, interleaved: &[f32]) -> Result<usize, AudioError> {
        if !self.running {
            return Err(AudioError::NotRunning("null"));
        }
        let mut peak = 0.0_f32;
        for &s in interleaved {
            let abs = s.abs();
            if abs > peak {
                peak = abs;
            }
        }
        self.pushed_samples = self.pushed_samples.saturating_add(interleaved.len() as u64);
        self.last_peak = peak;
        Ok(interleaved.len())
    }
}

/// Non-linking Linux stub reporting PipeWire/ALSA runtime readiness.
#[cfg(target_os = "linux")]
pub struct LinuxAudioStub {
    kind: AudioBackendKind,
    sample_rate: u32,
    channels: u16,
    running: bool,
}

#[cfg(target_os = "linux")]
impl LinuxAudioStub {
    pub fn pipewire(sample_rate: u32, channels: u16) -> Self {
        Self {
            kind: AudioBackendKind::PipeWire,
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            running: false,
        }
    }

    pub fn alsa(sample_rate: u32, channels: u16) -> Self {
        Self {
            kind: AudioBackendKind::Alsa,
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            running: false,
        }
    }

    /// Probes whether a PipeWire socket appears present without linking libpipewire.
    pub fn pipewire_available() -> bool {
        if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
            && std::path::Path::new(&dir).join("pipewire-0").exists()
        {
            return true;
        }
        false
    }

    /// Probes whether ALSA kernel devices appear present without linking libasound.
    pub fn alsa_available() -> bool {
        std::path::Path::new("/dev/snd").exists()
            || std::path::Path::new("/proc/asound/cards").exists()
    }

    /// Reports whether the underlying system sound server/device appears available.
    pub fn is_available(&self) -> bool {
        match self.kind {
            AudioBackendKind::PipeWire => Self::pipewire_available(),
            AudioBackendKind::Alsa => Self::alsa_available(),
            _ => false,
        }
    }
}

#[cfg(target_os = "linux")]
impl AudioOutputBackend for LinuxAudioStub {
    fn name(&self) -> &str {
        match self.kind {
            AudioBackendKind::PipeWire => "pipewire-stub",
            AudioBackendKind::Alsa => "alsa-stub",
            AudioBackendKind::Null => "null",
            AudioBackendKind::FutureWasapi => "wasapi-stub",
        }
    }

    fn kind(&self) -> AudioBackendKind {
        self.kind
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn is_running(&self) -> bool {
        self.running
    }

    fn start(&mut self) -> Result<(), AudioError> {
        let name = match self.kind {
            AudioBackendKind::PipeWire => "pipewire-stub",
            AudioBackendKind::Alsa => "alsa-stub",
            _ => "linux-audio-stub",
        };
        let reason = if self.is_available() {
            "native audio output is not linked in this build"
        } else {
            "audio subsystem is not available on this host"
        };
        Err(AudioError::BackendUnavailable {
            name,
            reason: reason.to_owned(),
        })
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        self.running = false;
        Ok(())
    }

    fn push_samples(&mut self, _interleaved: &[f32]) -> Result<usize, AudioError> {
        Err(AudioError::NotRunning("linux-audio-stub"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_backend_tracks_samples_and_peak() {
        let mut sink = NullAudioBackend::default();
        assert_eq!(sink.name(), "null");
        assert_eq!(sink.kind(), AudioBackendKind::Null);
        assert_eq!(sink.sample_rate(), DEFAULT_SAMPLE_RATE);
        assert_eq!(sink.channels(), 2);
        assert!(!sink.is_running());
        assert!(matches!(
            sink.push_samples(&[0.5, -0.5]),
            Err(AudioError::NotRunning(_))
        ));

        sink.start().expect("start");
        assert!(sink.is_running());
        assert_eq!(sink.push_samples(&[0.2, -0.75, 0.4, 0.1]).expect("push"), 4);
        assert_eq!(sink.pushed_samples(), 4);
        assert!((sink.last_peak() - 0.75).abs() < 1e-6);

        sink.stop().expect("stop");
        assert!(!sink.is_running());
        sink.reset_stats();
        assert_eq!(sink.pushed_samples(), 0);
        assert_eq!(sink.last_peak(), 0.0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_stub_reports_metadata_without_linking_c_libs() {
        let mut pw = LinuxAudioStub::pipewire(48_000, 2);
        assert_eq!(pw.kind(), AudioBackendKind::PipeWire);
        assert_eq!(pw.name(), "pipewire-stub");
        assert!(matches!(
            pw.start(),
            Err(AudioError::BackendUnavailable { .. })
        ));
        let mut alsa = LinuxAudioStub::alsa(44_100, 2);
        assert_eq!(alsa.kind(), AudioBackendKind::Alsa);
        assert_eq!(alsa.name(), "alsa-stub");
        assert!(!alsa.is_running());
        alsa.stop().expect("stop");
    }
}
