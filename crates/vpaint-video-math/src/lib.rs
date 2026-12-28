//! Controlled SIMD image/audio math, LUTs, and frame-time metrics for `vpaint-video`.

pub mod lut;
pub mod metrics;
pub mod resample;
pub mod simd;

pub use lut::{Lut1D, Lut3D};
pub use metrics::FrameTimeHistogram;
pub use resample::SincResampler;
pub use simd::{
    apply_film_grain_rgba_f32, apply_lift_gamma_gain_rgba_f32, avx2_fma_available,
    bilinear_resize_rgba_f32, gaussian_kernel_1d, separable_gaussian_blur_rgba_f32,
};

use thiserror::Error;

/// Errors returned by `vpaint-video-math` operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MathError {
    #[error("invalid buffer length for {name}: expected {expected}, got {actual}")]
    InvalidBufferLength {
        name: &'static str,
        expected: usize,
        actual: usize,
    },
    #[error("invalid kernel length {0}: kernel must be non-empty and odd")]
    InvalidKernelLength(usize),
    #[error("invalid dimensions: {width}x{height}")]
    InvalidDimensions { width: usize, height: usize },
    #[error("dimension overflow computing buffer size")]
    DimensionOverflow,
    #[error("invalid LUT size {0}: {1}")]
    InvalidLutSize(usize, &'static str),
    #[error("invalid .cube LUT: {0}")]
    InvalidCubeLut(String),
    #[error("invalid resampler parameter: {0}")]
    InvalidResamplerParam(String),
}
