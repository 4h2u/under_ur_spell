//! Audio output backend trait, headless null sink, and Linux readiness stubs.

use thiserror::Error;

use crate::clock::{AudioMasterClock, DEFAULT_SAMPLE_RATE};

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

/// Runtime-loaded Linux ALSA / PipeWire (`pipewire-alsa`) audio backend.
///
/// Dynamically loads `libasound.so.2` via `libloading` so builds have zero
/// compile-time dependency on `libasound2-dev`.
#[cfg(target_os = "linux")]
pub struct LinuxAlsaPipewireBackend {
    kind: AudioBackendKind,
    sample_rate: u32,
    channels: u16,
    clock: AudioMasterClock,
    pcm: std::sync::Arc<std::sync::Mutex<linux_alsa::PcmState>>,
    ring_consumer: Option<crate::ring::RingConsumer<f32>>,
    stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    drain_thread: Option<std::thread::JoinHandle<Option<crate::ring::RingConsumer<f32>>>>,
    running: bool,
}

#[cfg(target_os = "linux")]
mod linux_alsa {
    use std::ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong, c_void};
    use std::ptr;

    use libloading::Library;

    use super::{AudioBackendKind, AudioError};
    use crate::clock::AudioMasterClock;

    const LIBASOUND_SONAME: &str = "libasound.so.2";
    const DEFAULT_DEVICE: &CStr = c"default";

    pub const SND_PCM_STREAM_PLAYBACK: c_int = 0;
    pub const SND_PCM_FORMAT_FLOAT_LE: c_int = 14;
    pub const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;
    pub const DEFAULT_CHANNELS: u16 = 2;
    pub const DEFAULT_LATENCY_US: c_uint = 20_000;
    pub const DRAIN_CHUNK_FRAMES: usize = 512;

    type SndPcmOpenFn =
        unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
    type SndPcmCloseFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type SndPcmSetParamsFn =
        unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
    type SndPcmWriteiFn = unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong) -> c_long;
    type SndPcmPrepareFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type SndPcmRecoverFn = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;

    pub struct AlsaSymbols {
        pub snd_pcm_open: SndPcmOpenFn,
        pub snd_pcm_close: SndPcmCloseFn,
        pub snd_pcm_set_params: SndPcmSetParamsFn,
        pub snd_pcm_writei: SndPcmWriteiFn,
        pub snd_pcm_prepare: SndPcmPrepareFn,
        pub snd_pcm_recover: SndPcmRecoverFn,
        // Kept alive until after `snd_pcm_close` runs in `PcmState::drop`.
        _lib: Library,
    }

    impl AlsaSymbols {
        fn load() -> Result<Self, AudioError> {
            // SAFETY: Loading the standard system ALSA library at runtime; callers invoke
            // only explicitly resolved C ABI functions with matching signatures.
            let lib = unsafe { Library::new(LIBASOUND_SONAME) }.map_err(|e| {
                AudioError::BackendUnavailable {
                    name: "alsa-pipewire",
                    reason: format!("failed to load {LIBASOUND_SONAME}: {e}"),
                }
            })?;

            let resolve = |sym: &[u8], label: &str| -> Result<*const c_void, AudioError> {
                // SAFETY: Caller casts the returned pointer to the exact libasound C signature.
                unsafe { lib.get::<*const c_void>(sym) }
                    .map(|s| *s)
                    .map_err(|e| AudioError::BackendUnavailable {
                        name: "alsa-pipewire",
                        reason: format!("missing symbol {label}: {e}"),
                    })
            };

            let open_ptr = resolve(b"snd_pcm_open\0", "snd_pcm_open")?;
            let close_ptr = resolve(b"snd_pcm_close\0", "snd_pcm_close")?;
            let set_params_ptr = resolve(b"snd_pcm_set_params\0", "snd_pcm_set_params")?;
            let writei_ptr = resolve(b"snd_pcm_writei\0", "snd_pcm_writei")?;
            let prepare_ptr = resolve(b"snd_pcm_prepare\0", "snd_pcm_prepare")?;
            let recover_ptr = resolve(b"snd_pcm_recover\0", "snd_pcm_recover")?;

            // SAFETY: Each symbol was looked up from `libasound.so.2` and matches `<alsa/pcm.h>`.
            unsafe {
                Ok(Self {
                    snd_pcm_open: std::mem::transmute::<*const c_void, SndPcmOpenFn>(open_ptr),
                    snd_pcm_close: std::mem::transmute::<*const c_void, SndPcmCloseFn>(close_ptr),
                    snd_pcm_set_params: std::mem::transmute::<*const c_void, SndPcmSetParamsFn>(
                        set_params_ptr,
                    ),
                    snd_pcm_writei: std::mem::transmute::<*const c_void, SndPcmWriteiFn>(
                        writei_ptr,
                    ),
                    snd_pcm_prepare: std::mem::transmute::<*const c_void, SndPcmPrepareFn>(
                        prepare_ptr,
                    ),
                    snd_pcm_recover: std::mem::transmute::<*const c_void, SndPcmRecoverFn>(
                        recover_ptr,
                    ),
                    _lib: lib,
                })
            }
        }
    }

    pub struct PcmState {
        pub pcm: *mut c_void,
        pub syms: AlsaSymbols,
    }

    // SAFETY: `snd_pcm_t` is exclusively guarded by a `Mutex<PcmState>`, so calls are
    // strictly serialized and never run concurrently across threads.
    unsafe impl Send for PcmState {}

    impl PcmState {
        pub fn open(sample_rate: u32, channels: u16) -> Result<Self, AudioError> {
            let syms = AlsaSymbols::load()?;
            let mut pcm: *mut c_void = ptr::null_mut();

            // SAFETY: `pcm` is a valid out-pointer and `DEFAULT_DEVICE` is NUL-terminated.
            let open_rc = unsafe {
                (syms.snd_pcm_open)(
                    &mut pcm,
                    DEFAULT_DEVICE.as_ptr(),
                    SND_PCM_STREAM_PLAYBACK,
                    0,
                )
            };
            if open_rc < 0 || pcm.is_null() {
                return Err(AudioError::BackendUnavailable {
                    name: "alsa-pipewire",
                    reason: format!("snd_pcm_open(\"default\") failed with code {open_rc}"),
                });
            }

            // SAFETY: `pcm` was initialized by a successful `snd_pcm_open`.
            let params_rc = unsafe {
                (syms.snd_pcm_set_params)(
                    pcm,
                    SND_PCM_FORMAT_FLOAT_LE,
                    SND_PCM_ACCESS_RW_INTERLEAVED,
                    c_uint::from(channels),
                    sample_rate,
                    1,
                    DEFAULT_LATENCY_US,
                )
            };
            if params_rc < 0 {
                // SAFETY: Close the partially initialized handle to avoid leaking descriptors.
                unsafe {
                    (syms.snd_pcm_close)(pcm);
                }
                return Err(AudioError::BackendUnavailable {
                    name: "alsa-pipewire",
                    reason: format!("snd_pcm_set_params failed with code {params_rc}"),
                });
            }

            Ok(Self { pcm, syms })
        }

        pub fn write_interleaved(
            &mut self,
            interleaved: &[f32],
            channels: usize,
            clock: &AudioMasterClock,
            kind: AudioBackendKind,
        ) -> Result<usize, AudioError> {
            if self.pcm.is_null() || channels == 0 {
                return Ok(0);
            }
            let total_frames = interleaved.len() / channels;
            let mut frames_written = 0usize;

            while frames_written < total_frames {
                let remaining = total_frames - frames_written;
                let sample_offset = frames_written * channels;
                // SAFETY: `ptr` points to `remaining * channels` valid initialized `f32` values
                // matching `SND_PCM_FORMAT_FLOAT_LE` and `SND_PCM_ACCESS_RW_INTERLEAVED`.
                let rc = unsafe {
                    (self.syms.snd_pcm_writei)(
                        self.pcm,
                        interleaved.as_ptr().add(sample_offset).cast::<c_void>(),
                        remaining as c_ulong,
                    )
                };
                if rc >= 0 {
                    let wrote = rc as usize;
                    if wrote == 0 {
                        break;
                    }
                    frames_written = frames_written.saturating_add(wrote);
                    clock.advance_samples(wrote as i64);
                } else if rc == -c_long::from(libc::EPIPE) {
                    // SAFETY: `self.pcm` is an active handle; recover from underrun.
                    let rec = unsafe { (self.syms.snd_pcm_recover)(self.pcm, rc as c_int, 1) };
                    if rec < 0 {
                        let prep = unsafe { (self.syms.snd_pcm_prepare)(self.pcm) };
                        if prep < 0 {
                            return Err(AudioError::BackendUnavailable {
                                name: backend_name(kind),
                                reason: format!(
                                    "ALSA underrun recovery failed (recover={rec}, prepare={prep})"
                                ),
                            });
                        }
                    }
                } else {
                    // SAFETY: Attempt standard ALSA recovery for transient stream errors.
                    let rec = unsafe { (self.syms.snd_pcm_recover)(self.pcm, rc as c_int, 1) };
                    if rec < 0 {
                        return Err(AudioError::BackendUnavailable {
                            name: backend_name(kind),
                            reason: format!("snd_pcm_writei failed with code {rc} (recover={rec})"),
                        });
                    }
                }
            }

            Ok(frames_written * channels)
        }
    }

    impl Drop for PcmState {
        fn drop(&mut self) {
            if !self.pcm.is_null() {
                // SAFETY: `self.pcm` was returned by `snd_pcm_open` and has not been closed yet.
                unsafe {
                    (self.syms.snd_pcm_close)(self.pcm);
                }
                self.pcm = ptr::null_mut();
            }
        }
    }

    pub fn backend_name(kind: AudioBackendKind) -> &'static str {
        match kind {
            AudioBackendKind::PipeWire => "pipewire-alsa",
            AudioBackendKind::Alsa => "alsa",
            AudioBackendKind::Null => "null",
            AudioBackendKind::FutureWasapi => "wasapi",
        }
    }
}

#[cfg(target_os = "linux")]
impl LinuxAlsaPipewireBackend {
    /// Attempts to load `libasound.so.2`, open the `"default"` playback PCM stream
    /// (native ALSA or PipeWire via `pipewire-alsa`), and configure stereo `f32` LE output.
    pub fn try_open(sample_rate: u32, clock: AudioMasterClock) -> Result<Self, AudioError> {
        let sample_rate = sample_rate.max(1);
        let channels = linux_alsa::DEFAULT_CHANNELS;
        let state = linux_alsa::PcmState::open(sample_rate, channels)?;
        let kind = if LinuxAudioStub::pipewire_available() {
            AudioBackendKind::PipeWire
        } else {
            AudioBackendKind::Alsa
        };
        Ok(Self {
            kind,
            sample_rate,
            channels,
            clock,
            pcm: std::sync::Arc::new(std::sync::Mutex::new(state)),
            ring_consumer: None,
            stop_flag: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            drain_thread: None,
            running: false,
        })
    }

    /// Attaches a lock-free ring buffer consumer to be drained on a dedicated playback
    /// thread when [`AudioOutputBackend::start`] is called.
    pub fn attach_ring_consumer(&mut self, consumer: crate::ring::RingConsumer<f32>) {
        self.ring_consumer = Some(consumer);
    }
}

#[cfg(target_os = "linux")]
impl AudioOutputBackend for LinuxAlsaPipewireBackend {
    fn name(&self) -> &str {
        linux_alsa::backend_name(self.kind)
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
        if self.running {
            return Ok(());
        }
        self.stop_flag
            .store(false, std::sync::atomic::Ordering::Release);
        if let Some(mut consumer) = self.ring_consumer.take() {
            let pcm = std::sync::Arc::clone(&self.pcm);
            let clock = self.clock.clone();
            let stop_flag = std::sync::Arc::clone(&self.stop_flag);
            let channels = usize::from(self.channels);
            let kind = self.kind;
            let handle = std::thread::Builder::new()
                .name("vpaint-audio-out".to_owned())
                .spawn(move || {
                    let mut scratch = vec![0.0_f32; linux_alsa::DRAIN_CHUNK_FRAMES * channels];
                    while !stop_flag.load(std::sync::atomic::Ordering::Acquire) {
                        let avail = consumer.available_read();
                        let aligned = (avail - (avail % channels)).min(scratch.len());
                        if aligned == 0 {
                            std::thread::sleep(std::time::Duration::from_millis(2));
                            continue;
                        }
                        let read = consumer.pop_slice(&mut scratch[..aligned]);
                        let usable = read - (read % channels);
                        if usable == 0 {
                            continue;
                        }
                        let Ok(mut guard) = pcm.lock() else {
                            break;
                        };
                        if guard
                            .write_interleaved(&scratch[..usable], channels, &clock, kind)
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(consumer)
                })
                .map_err(|e| AudioError::BackendUnavailable {
                    name: linux_alsa::backend_name(self.kind),
                    reason: format!("failed to spawn audio drain thread: {e}"),
                })?;
            self.drain_thread = Some(handle);
        }
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(handle) = self.drain_thread.take()
            && let Ok(Some(consumer)) = handle.join()
        {
            self.ring_consumer = Some(consumer);
        }
        self.running = false;
        Ok(())
    }

    fn push_samples(&mut self, interleaved: &[f32]) -> Result<usize, AudioError> {
        if !self.running {
            return Err(AudioError::NotRunning(linux_alsa::backend_name(self.kind)));
        }
        let channels = usize::from(self.channels);
        let mut guard = self
            .pcm
            .lock()
            .map_err(|_| AudioError::BackendUnavailable {
                name: linux_alsa::backend_name(self.kind),
                reason: "audio device mutex poisoned".to_owned(),
            })?;
        guard.write_interleaved(interleaved, channels, &self.clock, self.kind)
    }
}

#[cfg(target_os = "linux")]
impl Drop for LinuxAlsaPipewireBackend {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Opens the best available audio output backend for the current host, falling back
/// cleanly to [`NullAudioBackend`] when system audio libraries or hardware are absent.
pub fn open_best_audio_backend(
    sample_rate: u32,
    clock: AudioMasterClock,
) -> Box<dyn AudioOutputBackend> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(backend) = LinuxAlsaPipewireBackend::try_open(sample_rate, clock) {
            return Box::new(backend);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = clock;
    }
    Box::new(NullAudioBackend::new(sample_rate, 2))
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

    #[test]
    fn open_best_audio_backend_returns_usable_sink() {
        let clock = AudioMasterClock::new(DEFAULT_SAMPLE_RATE);
        let mut backend = open_best_audio_backend(DEFAULT_SAMPLE_RATE, clock);
        assert_eq!(backend.sample_rate(), DEFAULT_SAMPLE_RATE);
        assert_eq!(backend.channels(), 2);
        backend.start().expect("start");
        assert!(backend.is_running());
        let wrote = backend.push_samples(&[0.0, 0.0, 0.0, 0.0]).expect("push");
        assert_eq!(wrote, 4);
        backend.stop().expect("stop");
        assert!(!backend.is_running());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_alsa_pipewire_try_open_handles_headless_hosts() {
        let clock = AudioMasterClock::new(DEFAULT_SAMPLE_RATE);
        match LinuxAlsaPipewireBackend::try_open(DEFAULT_SAMPLE_RATE, clock) {
            Ok(mut backend) => {
                assert!(matches!(
                    backend.kind(),
                    AudioBackendKind::PipeWire | AudioBackendKind::Alsa
                ));
                backend.start().expect("start");
                backend.stop().expect("stop");
            }
            Err(AudioError::BackendUnavailable { .. }) => {}
            Err(other) => panic!("unexpected error: {other}"),
        }
    }
}
