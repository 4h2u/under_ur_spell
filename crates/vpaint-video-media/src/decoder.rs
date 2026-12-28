//! Abstract media decoder and encoder traits and probe/error types.

use thiserror::Error;

use crate::format::{ColorSpace, DecodedFrame, PixelFormat};
use crate::vulkan_surface::HwInteropKind;

/// Errors produced by media probing, decoding, encoding, or surface validation.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum MediaError {
    #[error("invalid DMA-BUF descriptor: {0}")]
    InvalidDmaBuf(String),

    #[error("invalid hardware surface handle: {0}")]
    InvalidHwHandle(String),

    #[error("unsupported pixel format: {0:?}")]
    UnsupportedFormat(PixelFormat),

    #[error("seek target {pts_ticks} ticks is out of range (duration {duration_ticks})")]
    SeekOutOfRange { pts_ticks: i64, duration_ticks: i64 },

    #[error("end of stream")]
    EndOfStream,

    #[error("invalid frame dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },

    #[error("buffer size mismatch: expected {expected} bytes, got {actual}")]
    BufferSizeMismatch { expected: usize, actual: usize },

    #[error("encoder has not been started")]
    EncoderNotStarted,

    #[error("media I/O error: {0}")]
    Io(String),

    #[error("media backend unavailable: {0}")]
    BackendUnavailable(String),

    #[error("media backend error: {0}")]
    Backend(String),
}

/// Stream metadata returned by [`MediaDecoder::probe`] and passed to [`MediaEncoder::begin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaProbeInfo {
    pub width: u32,
    pub height: u32,
    pub duration_ticks: i64,
    pub fps_num: u32,
    pub fps_den: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub pixel_format: PixelFormat,
    pub color_space: ColorSpace,
    pub codec_name: String,
    pub hw_accel: HwInteropKind,
}

/// Trait implemented by media decoders (synthetic generator, future FFmpeg/VA-API, etc.).
pub trait MediaDecoder: Send {
    /// Returns metadata describing the opened media asset.
    fn probe(&self) -> Result<MediaProbeInfo, MediaError>;

    /// Seeks the decoder cursor to `pts_ticks`.
    fn seek(&mut self, pts_ticks: i64) -> Result<(), MediaError>;

    /// Decodes and returns the next video frame, or `Ok(None)` at end of stream.
    fn decode_next_video(&mut self) -> Result<Option<DecodedFrame>, MediaError>;

    /// Decodes `frame_count` interleaved PCM audio frames (`f32` in `[-1.0, 1.0]`)
    /// starting at `start_ticks`.
    fn decode_audio_samples(
        &mut self,
        start_ticks: i64,
        frame_count: usize,
    ) -> Result<Vec<f32>, MediaError>;

    /// Preferred hardware interoperability path for frames emitted by this decoder.
    fn preferred_interop(&self) -> HwInteropKind {
        HwInteropKind::CpuFallback
    }
}

/// Trait implemented by media encoders (future FFmpeg/VA-API/software exporters).
pub trait MediaEncoder: Send {
    /// Initializes the encoder session with output stream configuration.
    fn begin(&mut self, config: &MediaProbeInfo) -> Result<(), MediaError>;

    /// Submits one video frame to the encoder.
    fn encode_video(&mut self, frame: &DecodedFrame) -> Result<(), MediaError>;

    /// Submits interleaved PCM audio samples (`f32` in `[-1.0, 1.0]`).
    fn encode_audio(&mut self, samples: &[f32]) -> Result<(), MediaError>;

    /// Flushes remaining packets and finalizes the container output.
    fn finish(&mut self) -> Result<(), MediaError>;
}
