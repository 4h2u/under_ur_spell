//! Runtime and model-pack registry for the external AI sidecar.
//!
//! Nothing here links ONNX Runtime, Burn, or a second Vulkan device. A pack is
//! files on disk plus a checksum. The app downloads verified HTTPS pack URLs
//! and passes the bytes here; this crate also keeps an injected-reader install
//! path so tests can fail and cancel without a network. Real MI-GAN and
//! U²-Net weights are never embedded.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        for attempt in 0..5 {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied && attempt < 4 => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!()
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(from, to)
    }
}

pub const MAX_PACK_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackKind {
    Runtime,
    Model,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AiTask {
    Inpaint,
    Matte,
    Colorize,
    ReferenceColorize,
    Upscale,
    Segment,
    LineArt,
    Depth,
    Deblur,
    FaceRestore,
    Interpolate,
}

impl AiTask {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inpaint => "inpaint",
            Self::Matte => "matte",
            Self::Colorize => "colorize",
            Self::ReferenceColorize => "reference-colorize",
            Self::Upscale => "upscale",
            Self::Segment => "segment",
            Self::LineArt => "lineart",
            Self::Depth => "depth",
            Self::Deblur => "deblur",
            Self::FaceRestore => "face-restore",
            Self::Interpolate => "interpolate",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Inpaint => "Object Eraser",
            Self::Matte => "Remove Background",
            Self::Colorize => "AI Colorize",
            Self::ReferenceColorize => "Reference Colorize",
            Self::Upscale => "AI Super-Resolution",
            Self::Segment => "Smart Select",
            Self::LineArt => "AI Line-Art Extraction",
            Self::Depth => "AI Depth & Bokeh",
            Self::Deblur => "AI Neural Deblur",
            Self::FaceRestore => "AI Face Restore",
            Self::Interpolate => "AI Frame Interpolation",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackLicense {
    Mit,
    Apache2,
    Bsd2,
    Bsd3,
    Gpl2OrLater,
}

impl PackLicense {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mit => "MIT",
            Self::Apache2 => "Apache-2.0",
            Self::Bsd2 => "BSD-2-Clause",
            Self::Bsd3 => "BSD-3-Clause",
            Self::Gpl2OrLater => "GPL-2.0-or-later",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackManifest {
    pub id: &'static str,
    pub kind: PackKind,
    pub task: Option<AiTask>,
    pub version: &'static str,
    pub platform: &'static str,
    pub arch: &'static str,
    pub license: PackLicense,
    pub size: u64,
    pub sha256: Option<[u8; 32]>,
    pub https_url: Option<String>,
    pub runtime_id: Option<&'static str>,
    pub min_ram_mb: u32,
    pub min_vram_mb: u32,
    pub entry: &'static str,
    pub is_archive: bool,
    pub note: &'static str,
    pub test_only: bool,
}

impl PackManifest {
    pub fn display_name(&self) -> &str {
        match self.id {
            "realesrgan-x4-anime" => "Real-ESRGAN Anime 6B (4×)",
            "realesrgan-x4v3" => "Real-ESRGAN v3 (4× Fast)",
            "realesrgan-x2plus" => "Real-ESRGAN x2plus (2×)",
            "isnet-anime" => "ISNet-anime (Anime / Lineart)",
            "birefnet-lite" => "BiRefNet Lite (Hair / Fine Edges)",
            "u2net-ncnn" => "U²-Net (GPU, Fast)",
            "u2net" => "U²-Net (CPU)",
            "migan-ncnn" => "MI-GAN (GPU, Fast)",
            "migan" => "MI-GAN (CPU)",
            "lama" => "LaMa (Large Areas)",
            "ddcolor-ncnn" => "DDColor (GPU)",
            "ddcolor" => "DDColor (CPU)",
            "zhang2016-ncnn" => "Zhang 2016 (GPU)",
            "deoldify-ncnn" => "DeOldify (GPU)",
            "dacon-v1.1" => "DACoN v1.1 (Reference)",
            "mobilesam-encoder" | "mobilesam-decoder" => "MobileSAM (Fast)",
            "sam2-hiera-small-encoder" | "sam2-hiera-small-decoder" => "SAM 2.1 Small (HQ)",
            "lineart-anime" => "Line-Art Anime",
            "depth-anything-v2" => "Depth-Anything V2",
            "nafnet-deblur" => "NAFNet Deblur",
            "gfpgan-v1.4" => "GFPGAN v1.4",
            "rife-v4.9" => "RIFE v4.9",
            other => other,
        }
    }

    pub fn short_summary(&self) -> &str {
        match self.id {
            "realesrgan-x4-anime" => "Compact, fast 4× upscaling tuned for anime and lineart.",
            "realesrgan-x4v3" => "Fast general-purpose 4× upscaling with light denoising.",
            "realesrgan-x2plus" => "Crisp 2× upscaling for photos and illustrations.",
            "isnet-anime" => "Sharp 1024×1024 background removal for anime and illustrations.",
            "birefnet-lite" => "High-resolution 1024×1024 matting for hair and fine edges.",
            "u2net-ncnn" => "Fast Vulkan GPU background removal; falls back to CPU if needed.",
            "u2net" => "General background removal on CPU; works without a Vulkan GPU.",
            "migan-ncnn" => "Fast Vulkan GPU object removal; falls back to CPU if needed.",
            "migan" => "Object removal on CPU; works without a Vulkan GPU.",
            "lama" => "Fourier-convolution inpainting for large holes and repeating structures.",
            "ddcolor-ncnn" => "GPU-accelerated colorization; falls back to CPU if needed.",
            "ddcolor" => "Automatic photo colorization on CPU via ONNX Runtime.",
            "zhang2016-ncnn" => "Fast classic GPU colorization (ECCV 2016).",
            "deoldify-ncnn" => "Artistic GPU colorization with rich, natural tones.",
            "dacon-v1.1" => {
                "Copies colors from a reference image into closed anime line-art regions."
            }
            "mobilesam-encoder" | "mobilesam-decoder" => {
                "Lightweight click/box smart selection (~45 MB, fast on CPU)."
            }
            "sam2-hiera-small-encoder" | "sam2-hiera-small-decoder" => {
                "High-quality SAM 2.1 click/box smart selection with multi-scale detail & whole-object masks."
            }
            "lineart-anime" => "Extracts clean anime and manga ink outlines for coloring.",
            "depth-anything-v2" => "Estimates per-pixel depth maps or depth-of-field bokeh blur.",
            "nafnet-deblur" => "Removes motion blur and camera shake.",
            "gfpgan-v1.4" => "Restores degraded or low-resolution portraits.",
            "rife-v4.9" => "Synthesizes intermediate animation frames between keyframes.",
            _ => self.note,
        }
    }

    pub fn size_label(&self) -> String {
        format_size_bytes(self.size)
    }

    pub fn storage_and_memory_label(&self) -> String {
        format_storage_and_memory(self.size, self.min_ram_mb, self.min_vram_mb)
    }
}

pub fn format_size_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= 100.0 * MIB {
        format!("{:.0} MB", b / MIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_memory_mb(mb: u32) -> String {
    if mb >= 1024 && mb.is_multiple_of(1024) {
        format!("{} GB", mb / 1024)
    } else if mb >= 1024 {
        format!("{:.1} GB", f64::from(mb) / 1024.0)
    } else {
        format!("{mb} MB")
    }
}

pub fn format_storage_and_memory(size_bytes: u64, min_ram_mb: u32, min_vram_mb: u32) -> String {
    let mut parts = Vec::new();
    if size_bytes > 0 {
        parts.push(format!("{} disk", format_size_bytes(size_bytes)));
    }
    if min_ram_mb > 0 {
        parts.push(format!("≥ {} RAM", format_memory_mb(min_ram_mb)));
    }
    if min_vram_mb > 0 {
        parts.push(format!("≥ {} VRAM", format_memory_mb(min_vram_mb)));
    }
    parts.join(" · ")
}

pub fn combined_storage_and_memory_label(packs: &[&PackManifest]) -> String {
    let total_bytes: u64 = packs.iter().map(|p| p.size).sum();
    let max_ram: u32 = packs.iter().map(|p| p.min_ram_mb).max().unwrap_or(0);
    let max_vram: u32 = packs.iter().map(|p| p.min_vram_mb).max().unwrap_or(0);
    format_storage_and_memory(total_bytes, max_ram, max_vram)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPack {
    pub id: String,
    pub version: String,
    pub kind: PackKind,
    pub task: Option<AiTask>,
    pub path: PathBuf,
    pub sha256: [u8; 32],
    pub source: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ModelError {
    LicenseRequired,
    TooLarge { size: u64 },
    ChecksumMismatch,
    SizeMismatch { got: u64, expected: u64 },
    RuntimeMissing,
    Cancelled,
    NotHttps,
    Io(String),
    NotInstalled,
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LicenseRequired => write!(f, "Accept the pack license before installing."),
            Self::TooLarge { size } => write!(
                f,
                "Pack is {size} bytes, above the {MAX_PACK_BYTES} byte limit."
            ),
            Self::ChecksumMismatch => write!(f, "SHA-256 does not match the manifest."),
            Self::SizeMismatch { got, expected } => {
                write!(f, "Pack is {got} bytes, manifest says {expected}.")
            }
            Self::RuntimeMissing => write!(f, "Install the runtime pack before the model pack."),
            Self::Cancelled => write!(f, "Install cancelled. No files were committed."),
            Self::NotHttps => write!(
                f,
                "Only https:// URLs are accepted. Nothing was downloaded."
            ),
            Self::Io(err) => write!(f, "{err}"),
            Self::NotInstalled => write!(f, "Pack is not installed."),
        }
    }
}

pub fn test_runtime_bytes() -> &'static [u8] {
    b"vpaint-test-runtime-0.1\nnot a neural model\n"
}

pub fn test_model_bytes(task: AiTask) -> &'static [u8] {
    match task {
        AiTask::Inpaint => b"vpaint-test-migan-fixture\nnot MI-GAN weights\n",
        AiTask::Matte => b"vpaint-test-u2net-fixture\nnot U2-Net weights\n",
        AiTask::Colorize => b"vpaint-ai-fixture\nkind=colorize-tint\n",
        AiTask::ReferenceColorize => b"vpaint-ai-fixture\nkind=dacon-reference\n",
        AiTask::Upscale => b"vpaint-ai-fixture\nkind=upscale-nearest\n",
        AiTask::Segment => b"vpaint-ai-fixture\nkind=segment-circle\n",
        AiTask::LineArt => b"vpaint-ai-fixture\nkind=lineart-edges\n",
        AiTask::Depth => b"vpaint-ai-fixture\nkind=depth-gradient\n",
        AiTask::Deblur => b"vpaint-ai-fixture\nkind=deblur-pass\n",
        AiTask::FaceRestore => b"vpaint-ai-fixture\nkind=face-restore-pass\n",
        AiTask::Interpolate => b"vpaint-ai-fixture\nkind=interpolate-blend\n",
    }
}

pub fn builtin_registry() -> Vec<PackManifest> {
    let runtime_hash = sha256(test_runtime_bytes());
    let inpaint_hash = sha256(test_model_bytes(AiTask::Inpaint));
    let matte_hash = sha256(test_model_bytes(AiTask::Matte));
    let colorize_hash = sha256(test_model_bytes(AiTask::Colorize));
    vec![
        PackManifest {
            id: "test-runtime",
            kind: PackKind::Runtime,
            task: None,
            version: "0.1.0",
            platform: "linux",
            arch: "x86_64",
            license: PackLicense::Mit,
            size: test_runtime_bytes().len() as u64,
            sha256: Some(runtime_hash),
            https_url: None,
            runtime_id: None,
            min_ram_mb: 64,
            min_vram_mb: 0,
            entry: "runtime.bin",
            is_archive: false,
            note: "Test runtime fixture. Not a neural runtime and not a GPU sidecar.",
            test_only: true,
        },
        PackManifest {
            id: "test-migan",
            kind: PackKind::Model,
            task: Some(AiTask::Inpaint),
            version: "0.1.0",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: test_model_bytes(AiTask::Inpaint).len() as u64,
            sha256: Some(inpaint_hash),
            https_url: None,
            runtime_id: Some("test-runtime"),
            min_ram_mb: 64,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "Test Object Eraser fixture. Not MI-GAN weights.",
            test_only: true,
        },
        PackManifest {
            id: "test-u2net",
            kind: PackKind::Model,
            task: Some(AiTask::Matte),
            version: "0.1.0",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: test_model_bytes(AiTask::Matte).len() as u64,
            sha256: Some(matte_hash),
            https_url: None,
            runtime_id: Some("test-runtime"),
            min_ram_mb: 64,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "Test Remove Background fixture. Not U²-Net weights.",
            test_only: true,
        },
        PackManifest {
            id: "test-ddcolor",
            kind: PackKind::Model,
            task: Some(AiTask::Colorize),
            version: "0.0.0-test",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: test_model_bytes(AiTask::Colorize).len() as u64,
            sha256: Some(colorize_hash),
            https_url: None,
            runtime_id: Some("test-runtime"),
            min_ram_mb: 16,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "Test AI Colorize fixture. Not DDColor weights.",
            test_only: true,
        },
        #[cfg(not(target_os = "windows"))]
        PackManifest {
            id: "cpu-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "0.1.0",
            platform: "linux",
            arch: "x86_64",
            license: PackLicense::Gpl2OrLater,
            size: 36_463_192,
            sha256: Some(verified_sha256(
                "a159c623eddec6f0ad2784d74aedcc3bda0860d4ebbc343efdb7b7d4f45d9b47",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-sidecar-linux-x86_64"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "sidecar",
            is_archive: false,
            note: "External CPU sidecar executable with embedded ONNX Runtime 1.32. Handles inpaint/matte; no GPU path. Not linked into the editor.",
            test_only: false,
        },
        #[cfg(target_os = "windows")]
        PackManifest {
            id: "cpu-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "0.1.0",
            platform: "windows",
            arch: "x86_64",
            license: PackLicense::Gpl2OrLater,
            size: 22017024,
            sha256: Some(verified_sha256(
                "1695860a30eb6ee5611e0ec79be4a0f74753df1ad0e5b21fbf5fb5f44c7476ad",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-sidecar-windows-x86_64.exe"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "sidecar.exe",
            is_archive: false,
            note: "External Windows CPU sidecar executable with embedded ONNX Runtime 1.32. Handles inpaint/matte/colorize. Not linked into the editor.",
            test_only: false,
        },
        #[cfg(not(target_os = "windows"))]
        PackManifest {
            id: "colorize-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "0.2.0",
            platform: "linux",
            arch: "x86_64",
            license: PackLicense::Gpl2OrLater,
            size: 36_533_992,
            sha256: Some(verified_sha256(
                "44131e079914050458a17e1f1822bbf735bb72f40b3879ab0a8a63c7e17b75d4",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-sidecar-colorize-v2-linux-x86_64"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "sidecar",
            is_archive: false,
            note: "External CPU sidecar executable with embedded ONNX Runtime 1.32. Handles inpaint/matte/colorize; no GPU path. Not linked into the editor.",
            test_only: false,
        },
        #[cfg(target_os = "windows")]
        PackManifest {
            id: "colorize-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "0.2.0",
            platform: "windows",
            arch: "x86_64",
            license: PackLicense::Gpl2OrLater,
            size: 22017024,
            sha256: Some(verified_sha256(
                "1695860a30eb6ee5611e0ec79be4a0f74753df1ad0e5b21fbf5fb5f44c7476ad",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-sidecar-windows-x86_64.exe"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "sidecar.exe",
            is_archive: false,
            note: "External Windows CPU sidecar executable with embedded ONNX Runtime 1.32. Handles inpaint/matte/colorize. Not linked into the editor.",
            test_only: false,
        },
        #[cfg(not(target_os = "windows"))]
        PackManifest {
            id: "gpu-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "0.5.0",
            platform: "linux",
            arch: "x86_64",
            license: PackLicense::Gpl2OrLater,
            size: 60_098_376,
            sha256: Some(verified_sha256(
                "cd2c4cc23a22660f47ddef42534a863f742e48fbc07a0f4e98dfe7c33f2be7a4",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-gpu-runtime-colorizers-linux-x86_64"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 2048,
            min_vram_mb: 512,
            entry: "sidecar",
            is_archive: false,
            note: "External GPU+CPU sidecar executable (ncnn-vulkan U²-Net/MI-GAN/DDColor + ONNX Runtime 1.32 CPU). Not linked into the editor.",
            test_only: false,
        },
        #[cfg(target_os = "windows")]
        PackManifest {
            id: "gpu-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "0.5.0",
            platform: "windows",
            arch: "x86_64",
            license: PackLicense::Gpl2OrLater,
            size: 40700416,
            sha256: Some(verified_sha256(
                "ce2ce3a0235592a6c04cc478f26aef3b79b5730d886f2e947432f5172cc50174",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-gpu-runtime-windows-x86_64.exe"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 2048,
            min_vram_mb: 512,
            entry: "sidecar.exe",
            is_archive: false,
            note: "External Windows GPU+CPU sidecar executable (ncnn-vulkan U²-Net/MI-GAN/DDColor + ONNX Runtime 1.32). Not linked into the editor.",
            test_only: false,
        },
        PackManifest {
            id: "migan",
            kind: PackKind::Model,
            task: Some(AiTask::Inpaint),
            version: "pipeline-v2",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: 28_079_181,
            sha256: Some(verified_sha256(
                "6f1f3530a1a2324b19752018ce756088b07973cda8d7d890034ace5c8a48c40b",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-migan.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("cpu-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "MI-GAN pipeline v2 (MIT) for Object Eraser. uint8 NCHW image and mask. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "u2net",
            kind: PackKind::Model,
            task: Some(AiTask::Matte),
            version: "rembg-v0.0.0",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 175_997_641,
            sha256: Some(verified_sha256(
                "8d10d2f3bb75ae3b6d527c77944fc5e7dcd94b29809d47a739a7a728a912b491",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-u2net.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("cpu-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "U²-Net (Apache-2.0) for Remove Background. Input 1x3x320x320 float. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "u2net-ncnn",
            kind: PackKind::Model,
            task: Some(AiTask::Matte),
            version: "20261020",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 88_043_520,
            sha256: Some(verified_sha256(
                "cd6f89ad14bdc5114e27fc11ca87c3fd8a9d2b6cd68eb00e140bb61543a3b3ae",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-u2net-ncnn.tar"
                    .to_owned(),
            ),
            runtime_id: Some("gpu-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 512,
            entry: "u2net.ncnn.param",
            is_archive: true,
            note: "U²-Net ncnn-vulkan tar pack (.param + .bin, Apache-2.0) for GPU Remove Background. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "isnet-anime",
            kind: PackKind::Model,
            task: Some(AiTask::Matte),
            version: "rembg-v0.0.0",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: 176_069_933,
            sha256: Some(verified_sha256(
                "f15622d853e8260172812b657053460e20806f04b9e05147d49af7bed31a6e99",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-isnet-anime.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "ISNet-anime (SkyTNT/anime-segmentation, MIT) for sharp anime/illustration Remove Background. Input 1x3x1024x1024 float. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "birefnet-lite",
            kind: PackKind::Model,
            task: Some(AiTask::Matte),
            version: "swin-tiny-e232",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: 224_005_088,
            sha256: Some(verified_sha256(
                "5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-birefnet-lite.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 4096,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "BiRefNet-general Swin-Tiny Lite (MIT) for high-res hair & fine-edge Remove Background. Input 1x3x1024x1024 float. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "migan-ncnn",
            kind: PackKind::Model,
            task: Some(AiTask::Inpaint),
            version: "20261020",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: 16_209_920,
            sha256: Some(verified_sha256(
                "4f611f715db844b384a8207e7d42c6fd80ca99eae3177b0614c580f26308032b",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-migan-ncnn.tar"
                    .to_owned(),
            ),
            runtime_id: Some("gpu-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 512,
            entry: "migan.ncnn.param",
            is_archive: true,
            note: "MI-GAN ncnn-vulkan tar pack (.param + .bin, MIT) for GPU Object Eraser. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "ddcolor-ncnn",
            kind: PackKind::Model,
            task: Some(AiTask::Colorize),
            version: "20261020",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 115_896_320,
            sha256: Some(verified_sha256(
                "530cff63af5ba9f8de1eca13af85adf1c6c0611b7ba69b94bfe3743bfebc9aac",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-ddcolor-ncnn.tar"
                    .to_owned(),
            ),
            runtime_id: Some("gpu-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 512,
            entry: "ddcolor.ncnn.param",
            is_archive: true,
            note: "DDColor ncnn-vulkan tar pack (.param + .bin, Apache-2.0) for GPU AI Colorize. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "zhang2016-ncnn",
            kind: PackKind::Model,
            task: Some(AiTask::Colorize),
            version: "20261020",
            platform: "any",
            arch: "any",
            license: PackLicense::Bsd2,
            size: 64_532_480,
            sha256: Some(verified_sha256(
                "6c9add17437b35d67235ea26edf180aa57e026b52029e2d433c5eb80ee411e08",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-zhang2016-ncnn.tar"
                    .to_owned(),
            ),
            runtime_id: Some("gpu-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 512,
            entry: "zhang2016.ncnn.param",
            is_archive: true,
            note: "Zhang 2016 ECCV16 ncnn-vulkan tar pack (.param + .bin, BSD-2-Clause) for GPU AI Colorize. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "deoldify-ncnn",
            kind: PackKind::Model,
            task: Some(AiTask::Colorize),
            version: "20261020",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: 127_406_080,
            sha256: Some(verified_sha256(
                "f42a2938b39de88a2e8017256855e6bbded468fbc5c753ad06765227c4e95ff6",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-deoldify-ncnn.tar"
                    .to_owned(),
            ),
            runtime_id: Some("gpu-sidecar"),
            min_ram_mb: 4096,
            min_vram_mb: 512,
            entry: "deoldify.ncnn.param",
            is_archive: true,
            note: "DeOldify Artistic ncnn-vulkan tar pack (.param + .bin, MIT) for GPU AI Colorize. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "dacon-v1.1",
            kind: PackKind::Model,
            task: Some(AiTask::ReferenceColorize),
            version: "1.1",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: 140_472_320,
            sha256: Some(verified_sha256(
                "e4ecc2e8382be453de073b76912f2b381c3530a619b9415aec1f7534b69c9ad8",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-dacon-v1.1.tar"
                    .to_owned(),
            ),
            runtime_id: Some("dacon-sidecar"),
            min_ram_mb: 4096,
            min_vram_mb: 0,
            entry: "dacon_v1_1.pth",
            is_archive: true,
            note: "DACoN v1.1 (MIT) for Reference-Based Anime Paint Bucket Colorization on CPU. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "dacon-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "1.4",
            platform: "linux",
            arch: "x86_64",
            license: PackLicense::Mit,
            size: 301_434_639,
            sha256: Some(verified_sha256(
                "3c58a5c326b1e83000b1bf44080738efe32fd211c7a7f592b2f58c3058c35488",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-runtime-dacon-v1.4-linux-x86_64.tar.gz"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 4096,
            min_vram_mb: 0,
            entry: "dacon-sidecar",
            is_archive: true,
            note: "DACoN CPU PyTorch/DINOv2 runtime tar.gz (MIT, optimized single-process). Requires host python3; DINOv2 weights cache under ~/.cache/vpaint/dacon.",
            test_only: false,
        },
        PackManifest {
            id: "ddcolor",
            kind: PackKind::Model,
            task: Some(AiTask::Colorize),
            version: "fp16",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 113_225_654,
            sha256: Some(verified_sha256(
                "40ff5091157701a76f05f630b40ce1de7de8d15f1abfa8c403947e4e4ebab73c",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-ddcolor.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("colorize-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "DDColor FP16 ONNX (Apache-2.0) for AI Colorize. Input 1x3xHxW float. Not stored in git.",
            test_only: false,
        },
        #[cfg(not(target_os = "windows"))]
        PackManifest {
            id: "ai-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "0.8.0",
            platform: "linux",
            arch: "x86_64",
            license: PackLicense::Gpl2OrLater,
            size: 36764216,
            sha256: Some(verified_sha256(
                "93816cb6d9f2ec7058408b68e11642774acd9a5d6ffd2a0b996dab64e2f505dc",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-sidecar-linux-x86_64-0.8.0"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "sidecar",
            is_archive: false,
            note: "Unified external AI sidecar executable with embedded ONNX Runtime 1.32. Not linked into the editor.",
            test_only: false,
        },
        #[cfg(target_os = "windows")]
        PackManifest {
            id: "ai-sidecar",
            kind: PackKind::Runtime,
            task: None,
            version: "0.7.0",
            platform: "windows",
            arch: "x86_64",
            license: PackLicense::Gpl2OrLater,
            size: 22017024,
            sha256: Some(verified_sha256(
                "1695860a30eb6ee5611e0ec79be4a0f74753df1ad0e5b21fbf5fb5f44c7476ad",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-sidecar-windows-x86_64.exe"
                    .to_owned(),
            ),
            runtime_id: None,
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "sidecar.exe",
            is_archive: false,
            note: "Unified external Windows AI sidecar executable with embedded ONNX Runtime 1.32. Not linked into the editor.",
            test_only: false,
        },
        PackManifest {
            id: "realesrgan-x4v3",
            kind: PackKind::Model,
            task: Some(AiTask::Upscale),
            version: "v3-dn50",
            platform: "any",
            arch: "any",
            license: PackLicense::Bsd3,
            size: 4858936,
            sha256: Some(verified_sha256(
                "152a44621a7906878d0a580c0347e8bcce78bafeb949af99383fba13e81f253a",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-realesrgan-x4v3.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "Real-ESRGAN general x4v3-dn50 ONNX (BSD-3-Clause) for 4x AI super-resolution. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "realesrgan-x2plus",
            kind: PackKind::Model,
            task: Some(AiTask::Upscale),
            version: "x2plus",
            platform: "any",
            arch: "any",
            license: PackLicense::Bsd3,
            size: 67156218,
            sha256: Some(verified_sha256(
                "35d016524a6eb7e9a99f192cfa81b6cf1f80fdf8f1b51605d77f0763f5ccba7f",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-realesrgan-x2plus.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "Real-ESRGAN x2plus ONNX (BSD-3-Clause) for 2x AI super-resolution. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "realesrgan-x4-anime",
            kind: PackKind::Model,
            task: Some(AiTask::Upscale),
            version: "x4plus-anime-6b",
            platform: "any",
            arch: "any",
            license: PackLicense::Bsd3,
            size: 18_352_469,
            sha256: Some(verified_sha256(
                "45bd54934aeabe8df744c8fdacb9e8846c9b55cb4e60c499db77405d1625a667",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-realesrgan-x4-anime.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "Real-ESRGAN Anime 6B x4 ONNX (BSD-3-Clause) for fast 4x anime/lineart super-resolution. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "mobilesam-encoder",
            kind: PackKind::Model,
            task: Some(AiTask::Segment),
            version: "1.0",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 28157093,
            sha256: Some(verified_sha256(
                "580f5fb648ea1062c0aabc26217aed56921985f03f0cbbd852bba81d760cc749",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-mobilesam-encoder.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "MobileSAM image encoder ONNX (Apache-2.0) for Smart Select. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "mobilesam-decoder",
            kind: PackKind::Model,
            task: Some(AiTask::Segment),
            version: "1.0",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 16501323,
            sha256: Some(verified_sha256(
                "93915fc7c993ab9d59ab8c9ccd3bce37f7509c81ab4150a74abd4d2abbd8570d",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-mobilesam-decoder.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "MobileSAM mask decoder ONNX (Apache-2.0) for Smart Select. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "sam2-hiera-small-encoder",
            kind: PackKind::Model,
            task: Some(AiTask::Segment),
            version: "2.1",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 137870369,
            sha256: Some(verified_sha256(
                "55d38fab16208d9dda8e33f4cb48f0484cad8a1aa2830d2127d3a4fb32693ae7",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-sam2.1-hiera-small-encoder.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 3072,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "SAM 2.1 Hiera-Small image encoder ONNX (Apache-2.0) for High-Quality Smart Select; MikanXR export of Meta SAM 2.1 small. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "sam2-hiera-small-decoder",
            kind: PackKind::Model,
            task: Some(AiTask::Segment),
            version: "2.1",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 16541857,
            sha256: Some(verified_sha256(
                "d89c1c956b4952827533c020a8fcd0acb3d55b1096ffcd3161d5e93e5e908d33",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-sam2.1-hiera-small-decoder.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 3072,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "SAM 2.1 Hiera-Small mask decoder ONNX (Apache-2.0) for High-Quality Smart Select; MikanXR export of Meta SAM 2.1 small. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "lama",
            kind: PackKind::Model,
            task: Some(AiTask::Inpaint),
            version: "fp32",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 208044816,
            sha256: Some(verified_sha256(
                "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-lama.onnx".to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 4096,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "LaMa FP32 ONNX (Apache-2.0) for large-area Object Eraser inpainting. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "lineart-anime",
            kind: PackKind::Model,
            task: Some(AiTask::LineArt),
            version: "1.0",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 217641651,
            sha256: Some(verified_sha256(
                "65566f1462dac7f8d0806880a052491de585615705c8eb804e5c2178bf4ffd4a",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-lineart-anime.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "Anime LineArt extractor ONNX (Apache-2.0) for AI Line-Art Extraction. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "depth-anything-v2",
            kind: PackKind::Model,
            task: Some(AiTask::Depth),
            version: "v2-small",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 99060839,
            sha256: Some(verified_sha256(
                "afb6a5c28f3b6bf1618c6e43f02073ef9dfdc70e937502d51603e57b0a1df10c",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-depth-anything-v2.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "Depth-Anything V2 Small ONNX (Apache-2.0) for AI Depth & Bokeh. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "nafnet-deblur",
            kind: PackKind::Model,
            task: Some(AiTask::Deblur),
            version: "gopro-w64",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: 275396149,
            sha256: Some(verified_sha256(
                "00af5c38c2ed2cbe3412d9783da696db8daecef8e93b950b05489ddcf1b6162a",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-nafnet-deblur.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 4096,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "NAFNet GoPro width64 ONNX (MIT) for Neural Deblur. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "gfpgan-v1.4",
            kind: PackKind::Model,
            task: Some(AiTask::FaceRestore),
            version: "1.4",
            platform: "any",
            arch: "any",
            license: PackLicense::Apache2,
            size: 340256686,
            sha256: Some(verified_sha256(
                "cd7311b8d9e13cdb1e208b12363182da58c7bf45e26d1aa67bbeac4751aae92e",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-gfpgan-v1.4.onnx".to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 4096,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "GFPGAN v1.4 ONNX (Apache-2.0) for AI Face Restore. Not stored in git.",
            test_only: false,
        },
        PackManifest {
            id: "rife-v4.9",
            kind: PackKind::Model,
            task: Some(AiTask::Interpolate),
            version: "4.9",
            platform: "any",
            arch: "any",
            license: PackLicense::Mit,
            size: 21458882,
            sha256: Some(verified_sha256(
                "76e4cef9ab42fa7dd4e8f6e4aba47462051e3faa969e4bca6479784fbab0ac6f",
            )),
            https_url: Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-rife-v4.9.onnx"
                    .to_owned(),
            ),
            runtime_id: Some("ai-sidecar"),
            min_ram_mb: 2048,
            min_vram_mb: 0,
            entry: "model.bin",
            is_archive: false,
            note: "RIFE v4.9 ONNX (MIT) for animation frame interpolation. Not stored in git.",
            test_only: false,
        },
    ]
}

fn verified_sha256(hex: &str) -> [u8; 32] {
    parse_hex32(hex).expect("verified pack hash")
}

pub fn default_ai_dir() -> PathBuf {
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME")
        && !data_home.is_empty()
    {
        return PathBuf::from(data_home).join("vpaint").join("ai");
    }
    #[cfg(target_os = "windows")]
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA")
        && !local_app_data.is_empty()
    {
        return PathBuf::from(local_app_data).join("vpaint").join("ai");
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        && !home.is_empty()
    {
        PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("vpaint")
            .join("ai")
    } else {
        PathBuf::from("vpaint-ai")
    }
}

/// Returns a bundled `vpaint-ai-sidecar` executable located next to the
/// running `vpaint` binary, if present (e.g. inside the Windows portable zip).
pub fn bundled_sidecar_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = if cfg!(target_os = "windows") {
        "vpaint-ai-sidecar.exe"
    } else {
        "vpaint-ai-sidecar"
    };
    let candidate = dir.join(name);
    candidate.is_file().then_some(candidate)
}

/// Returns `true` if a bundled sidecar executable can satisfy `runtime_id`.
pub fn bundled_sidecar_satisfies(runtime_id: &str) -> bool {
    matches!(
        runtime_id,
        "cpu-sidecar" | "colorize-sidecar" | "ai-sidecar"
    ) && bundled_sidecar_path().is_some()
}

pub fn install_bytes(
    root: &Path,
    manifest: &PackManifest,
    bytes: &[u8],
    license_accepted: bool,
    cancel: &AtomicBool,
) -> Result<InstalledPack, ModelError> {
    if !license_accepted {
        return Err(ModelError::LicenseRequired);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(ModelError::Cancelled);
    }
    if manifest.kind == PackKind::Model {
        let runtime = manifest.runtime_id.ok_or(ModelError::RuntimeMissing)?;
        if !list_installed(root)?.iter().any(|pack| pack.id == runtime)
            && !bundled_sidecar_satisfies(runtime)
        {
            return Err(ModelError::RuntimeMissing);
        }
    }
    if bytes.len() as u64 > MAX_PACK_BYTES {
        return Err(ModelError::TooLarge {
            size: bytes.len() as u64,
        });
    }
    if manifest.size != 0 && bytes.len() as u64 != manifest.size {
        return Err(ModelError::SizeMismatch {
            got: bytes.len() as u64,
            expected: manifest.size,
        });
    }
    let digest = sha256(bytes);
    if manifest.sha256.is_some_and(|expected| expected != digest) {
        return Err(ModelError::ChecksumMismatch);
    }
    let final_dir = pack_dir(root, manifest);
    let temp = root.join(format!(".partial-{}-{}", manifest.id, manifest.version));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(&temp).map_err(|err| ModelError::Io(err.to_string()))?;
    let entry = temp.join(manifest.entry);
    let recorded_digest = if manifest.is_archive {
        extract_tar_safely(bytes, &temp)?;
        let entry_bytes = fs::read(&entry).map_err(|_| {
            let _ = fs::remove_dir_all(&temp);
            ModelError::Io(format!(
                "archive pack did not contain entry {}",
                manifest.entry
            ))
        })?;
        sha256(&entry_bytes)
    } else {
        {
            let mut file =
                fs::File::create(&entry).map_err(|err| ModelError::Io(err.to_string()))?;
            file.write_all(bytes)
                .map_err(|err| ModelError::Io(err.to_string()))?;
            file.sync_all()
                .map_err(|err| ModelError::Io(err.to_string()))?;
        }
        digest
    };
    if manifest.kind == PackKind::Runtime {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&entry)
                .map_err(|err| ModelError::Io(err.to_string()))?
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&entry, permissions)
                .map_err(|err| ModelError::Io(err.to_string()))?;
        }
    }
    if cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_dir_all(&temp);
        return Err(ModelError::Cancelled);
    }
    if final_dir.exists()
        && let Err(err) = fs::remove_dir_all(&final_dir)
    {
        let _ = fs::remove_dir_all(&temp);
        return Err(ModelError::Io(format!(
            "could not replace existing pack at {}: {err}. Close any running AI effects or sidecar processes and retry.",
            final_dir.display()
        )));
    }
    if let Some(parent) = final_dir.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            let _ = fs::remove_dir_all(&temp);
            ModelError::Io(err.to_string())
        })?;
    }
    rename_with_retry(&temp, &final_dir).map_err(|err| {
        let _ = fs::remove_dir_all(&temp);
        ModelError::Io(err.to_string())
    })?;
    let installed = InstalledPack {
        id: manifest.id.to_owned(),
        version: manifest.version.to_owned(),
        kind: manifest.kind,
        task: manifest.task,
        path: final_dir.join(manifest.entry),
        sha256: recorded_digest,
        source: manifest
            .https_url
            .clone()
            .unwrap_or_else(|| "local-import".to_owned()),
    };
    save_record(root, &installed)?;
    Ok(installed)
}

pub fn import_file(
    root: &Path,
    manifest: &PackManifest,
    path: &Path,
    license_accepted: bool,
    cancel: &AtomicBool,
) -> Result<InstalledPack, ModelError> {
    let bytes = fs::read(path).map_err(|err| ModelError::Io(err.to_string()))?;
    install_bytes(root, manifest, &bytes, license_accepted, cancel)
}

pub fn install_https<F>(
    root: &Path,
    manifest: &PackManifest,
    url: &str,
    license_accepted: bool,
    cancel: &AtomicBool,
    mut fetch: F,
) -> Result<InstalledPack, ModelError>
where
    F: FnMut(&str, &AtomicBool) -> Result<Vec<u8>, String>,
{
    if !url.starts_with("https://") {
        return Err(ModelError::NotHttps);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(ModelError::Cancelled);
    }
    let bytes = fetch(url, cancel).map_err(ModelError::Io)?;
    let mut sourced = manifest.clone();
    sourced.https_url = Some(url.to_owned());
    install_bytes(root, &sourced, &bytes, license_accepted, cancel)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallState {
    Verified,
    Missing,
    Corrupt,
    Outdated,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackReport {
    pub id: String,
    pub version: String,
    pub path: PathBuf,
    pub source: String,
    pub state: InstallState,
}

/// Re-read the install record and check the file is present and hashed.
pub fn scan_installed(root: &Path) -> Result<Vec<PackReport>, ModelError> {
    let registry = builtin_registry();
    let mut reports = Vec::new();
    for pack in list_installed(root)? {
        let state = match fs::read(&pack.path) {
            Ok(bytes) => {
                if sha256(&bytes) != pack.sha256 {
                    InstallState::Corrupt
                } else if registry.iter().any(|item| {
                    item.id == pack.id && item.version != pack.version && !item.test_only
                }) {
                    InstallState::Outdated
                } else {
                    InstallState::Verified
                }
            }
            Err(_) => InstallState::Missing,
        };
        reports.push(PackReport {
            id: pack.id,
            version: pack.version,
            path: pack.path,
            source: pack.source,
            state,
        });
    }
    Ok(reports)
}

/// `id<TAB>https://...<TAB>size<TAB>sha256hex` lines. Blank and `#` lines ignored.
/// Does not invent URLs; unknown ids are skipped.
pub fn apply_registry_lines(packs: &mut [PackManifest], text: &str) {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let Some(id) = parts.next() else { continue };
        let Some(url) = parts.next() else { continue };
        if !url.starts_with("https://") {
            continue;
        }
        let size = parts
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let sha = parts.next().and_then(|value| parse_hex32(value));
        if let Some(pack) = packs.iter_mut().find(|pack| pack.id == id) {
            pack.https_url = Some(url.to_owned());
            if size != 0 {
                pack.size = size;
            }
            if sha.is_some() {
                pack.sha256 = sha;
            }
        }
    }
}

pub fn next_https_redirect(location: &str, hops_left: u32) -> Result<String, ModelError> {
    if hops_left == 0 {
        return Err(ModelError::Io("too many redirects".into()));
    }
    if !location.starts_with("https://") {
        return Err(ModelError::NotHttps);
    }
    Ok(location.to_owned())
}

pub fn uninstall(root: &Path, id: &str) -> Result<(), ModelError> {
    let mut installed = list_installed(root)?;
    let Some(pos) = installed.iter().position(|pack| pack.id == id) else {
        return Err(ModelError::NotInstalled);
    };
    let pack = installed.remove(pos);
    if let (Ok(canon_root), Some(parent)) = (fs::canonicalize(root), pack.path.parent())
        && let Ok(canon_parent) = fs::canonicalize(parent)
        && canon_parent.starts_with(&canon_root)
        && canon_parent != canon_root
    {
        let _ = fs::remove_dir_all(&canon_parent);
    }
    write_records(root, &installed)
}

pub fn verify(root: &Path, id: &str) -> Result<InstalledPack, ModelError> {
    let pack = list_installed(root)?
        .into_iter()
        .find(|pack| pack.id == id)
        .ok_or(ModelError::NotInstalled)?;
    let bytes = fs::read(&pack.path).map_err(|err| ModelError::Io(err.to_string()))?;
    if sha256(&bytes) != pack.sha256 {
        return Err(ModelError::ChecksumMismatch);
    }
    Ok(pack)
}

pub fn list_installed(root: &Path) -> Result<Vec<InstalledPack>, ModelError> {
    let path = root.join("installed.txt");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(ModelError::Io(err.to_string())),
    };
    let mut packs = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let mut parts = line.split('\t');
        let id = parts.next().unwrap_or("").to_owned();
        let version = parts.next().unwrap_or("").to_owned();
        let kind = match parts.next() {
            Some("runtime") => PackKind::Runtime,
            _ => PackKind::Model,
        };
        let task = match parts.next() {
            Some("inpaint") => Some(AiTask::Inpaint),
            Some("matte") => Some(AiTask::Matte),
            Some("colorize") => Some(AiTask::Colorize),
            Some("reference-colorize") => Some(AiTask::ReferenceColorize),
            Some("upscale") => Some(AiTask::Upscale),
            Some("segment") => Some(AiTask::Segment),
            Some("lineart") => Some(AiTask::LineArt),
            Some("depth") => Some(AiTask::Depth),
            Some("deblur") => Some(AiTask::Deblur),
            Some("face-restore") => Some(AiTask::FaceRestore),
            Some("interpolate") => Some(AiTask::Interpolate),
            _ => None,
        };
        let path = PathBuf::from(parts.next().unwrap_or(""));
        let sha = parts.next().unwrap_or("");
        let source = parts.next().unwrap_or("").to_owned();
        packs.push(InstalledPack {
            id,
            version,
            kind,
            task,
            path,
            sha256: parse_hex32(sha).unwrap_or([0; 32]),
            source,
        });
    }
    Ok(packs)
}

fn resolve_runtime_for_id(
    _root: &Path,
    installed: &[InstalledPack],
    runtime_id: &str,
) -> Option<PathBuf> {
    if let Some(runtime) = installed.iter().find(|pack| pack.id == runtime_id) {
        return Some(runtime.path.clone());
    }
    match runtime_id {
        "ai-sidecar" => {
            if let Some(bundled) = bundled_sidecar_path() {
                return Some(bundled);
            }
        }
        "cpu-sidecar" => {
            for fallback in ["ai-sidecar", "gpu-sidecar"] {
                if let Some(runtime) = installed.iter().find(|pack| pack.id == fallback) {
                    return Some(runtime.path.clone());
                }
            }
        }
        "colorize-sidecar" => {
            if let Some(runtime) = installed.iter().find(|pack| pack.id == "ai-sidecar") {
                return Some(runtime.path.clone());
            }
        }
        _ => {}
    }
    // Bundled sidecar next to vpaint.exe (e.g. Windows portable zip) handles ONNX CPU models.
    if bundled_sidecar_satisfies(runtime_id) {
        return bundled_sidecar_path();
    }
    None
}

/// Returns `Some((installed_version, required_version))` when `runtime_id` is
/// installed in `installed` with a version that differs from the non-test
/// registry entry in `builtin_registry()`.
pub fn outdated_runtime_in_installed(
    installed: &[InstalledPack],
    runtime_id: &str,
) -> Option<(String, String)> {
    let registry = builtin_registry();
    let required = registry
        .iter()
        .find(|pack| pack.id == runtime_id && pack.kind == PackKind::Runtime && !pack.test_only)?;
    let current = installed
        .iter()
        .find(|pack| pack.id == runtime_id && pack.kind == PackKind::Runtime)?;
    if current.version != required.version {
        Some((current.version.clone(), required.version.to_owned()))
    } else {
        None
    }
}

/// Returns `Some((installed_version, required_version))` when `runtime_id` is
/// installed under `root` with an outdated version compared to
/// `builtin_registry()`.
pub fn outdated_runtime_for_id(
    root: &Path,
    runtime_id: &str,
) -> Result<Option<(String, String)>, ModelError> {
    let installed = list_installed(root)?;
    Ok(outdated_runtime_in_installed(&installed, runtime_id))
}

/// Runtime + model packs installed by an effect dialog's one-click
/// "Install recommended model & accept license" button.
pub fn recommended_pack_ids(task: AiTask) -> &'static [&'static str] {
    match task {
        AiTask::Inpaint => &["gpu-sidecar", "migan-ncnn"],
        AiTask::Matte => &["gpu-sidecar", "u2net-ncnn"],
        AiTask::Colorize => &["gpu-sidecar", "ddcolor-ncnn"],
        AiTask::ReferenceColorize => &["dacon-sidecar", "dacon-v1.1"],
        AiTask::Upscale => &["ai-sidecar", "realesrgan-x4v3"],
        AiTask::Segment => &["ai-sidecar", "mobilesam-encoder", "mobilesam-decoder"],
        AiTask::LineArt => &["ai-sidecar", "lineart-anime"],
        AiTask::Depth => &["ai-sidecar", "depth-anything-v2"],
        AiTask::Deblur => &["ai-sidecar", "nafnet-deblur"],
        AiTask::FaceRestore => &["ai-sidecar", "gfpgan-v1.4"],
        AiTask::Interpolate => &["ai-sidecar", "rife-v4.9"],
    }
}

pub fn recommended_packs(task: AiTask) -> Vec<PackManifest> {
    let registry = builtin_registry();
    recommended_pack_ids(task)
        .iter()
        .filter_map(|id| registry.iter().find(|pack| pack.id == *id).cloned())
        .collect()
}

pub fn resolve_installed_models_for_task_in_installed(
    root: &Path,
    installed: &[InstalledPack],
    task: AiTask,
) -> Vec<(String, PathBuf, PathBuf)> {
    let registry = builtin_registry();
    let mut candidates: Vec<&InstalledPack> = installed
        .iter()
        .filter(|pack| pack.kind == PackKind::Model && pack.task == Some(task))
        .collect();
    // Prefer GPU ncnn model when available, then deterministic alphabetical id order.
    candidates.sort_by_key(|pack| (!pack.id.ends_with("-ncnn"), pack.id.as_str()));
    let mut resolved = Vec::new();
    for model in candidates {
        let manifest = registry.iter().find(|pack| pack.id == model.id);
        let Some(runtime_id) = manifest.and_then(|pack| pack.runtime_id) else {
            continue;
        };
        if let Some(runtime_path) = resolve_runtime_for_id(root, installed, runtime_id) {
            resolved.push((model.id.clone(), runtime_path, model.path.clone()));
        }
    }
    resolved
}

pub fn resolve_installed_models_for_task(
    root: &Path,
    task: AiTask,
) -> Result<Vec<(String, PathBuf, PathBuf)>, ModelError> {
    let installed = list_installed(root)?;
    Ok(resolve_installed_models_for_task_in_installed(
        root, &installed, task,
    ))
}

pub fn resolve_pair(root: &Path, task: AiTask) -> Result<Option<(PathBuf, PathBuf)>, ModelError> {
    Ok(resolve_installed_models_for_task(root, task)?
        .into_iter()
        .next()
        .map(|(_, runtime, model)| (runtime, model)))
}

pub fn resolve_sam_pair_in_installed(
    root: &Path,
    installed: &[InstalledPack],
    encoder_id: &str,
    decoder_id: &str,
) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let registry = builtin_registry();
    let encoder = installed
        .iter()
        .find(|pack| pack.kind == PackKind::Model && pack.id == encoder_id)?;
    let decoder = installed
        .iter()
        .find(|pack| pack.kind == PackKind::Model && pack.id == decoder_id)?;
    let runtime_id = registry
        .iter()
        .find(|pack| pack.id == encoder.id)
        .and_then(|pack| pack.runtime_id)
        .or_else(|| {
            registry
                .iter()
                .find(|pack| pack.id == decoder.id)
                .and_then(|pack| pack.runtime_id)
        })
        .unwrap_or("ai-sidecar");
    let runtime = resolve_runtime_for_id(root, installed, runtime_id)?;
    Some((runtime, encoder.path.clone(), decoder.path.clone()))
}

pub fn resolve_sam_triple_in_installed(
    root: &Path,
    installed: &[InstalledPack],
) -> Option<(PathBuf, PathBuf, PathBuf)> {
    resolve_sam_pair_in_installed(root, installed, "mobilesam-encoder", "mobilesam-decoder")
}

pub fn resolve_sam_triple(root: &Path) -> Result<Option<(PathBuf, PathBuf, PathBuf)>, ModelError> {
    let installed = list_installed(root)?;
    Ok(resolve_sam_triple_in_installed(root, &installed))
}

pub fn resolve_sam2_small_triple_in_installed(
    root: &Path,
    installed: &[InstalledPack],
) -> Option<(PathBuf, PathBuf, PathBuf)> {
    resolve_sam_pair_in_installed(
        root,
        installed,
        "sam2-hiera-small-encoder",
        "sam2-hiera-small-decoder",
    )
}

pub fn resolve_sam2_small_triple(
    root: &Path,
) -> Result<Option<(PathBuf, PathBuf, PathBuf)>, ModelError> {
    let installed = list_installed(root)?;
    Ok(resolve_sam2_small_triple_in_installed(root, &installed))
}

fn extract_tar_safely(bytes: &[u8], dest: &Path) -> Result<(), ModelError> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let decoder = flate2::read::GzDecoder::new(bytes);
        let mut tar = Vec::new();
        decoder
            .take(2 * 1024 * 1024 * 1024 + 1)
            .read_to_end(&mut tar)
            .map_err(|err| ModelError::Io(err.to_string()))?;
        if tar.len() > 2 * 1024 * 1024 * 1024 {
            return Err(ModelError::Io("archive exceeds 2 GiB unpacked".into()));
        }
        // Reject nested gzip streams to prevent recursive gzip decompression bombs.
        if tar.starts_with(&[0x1f, 0x8b]) {
            return Err(ModelError::Io("nested gzip archive is not allowed".into()));
        }
        return extract_tar_entries(&tar, dest);
    }
    extract_tar_entries(bytes, dest)
}

fn extract_tar_entries(bytes: &[u8], dest: &Path) -> Result<(), ModelError> {
    const MAX_TAR_ENTRIES: usize = 2_000;
    const MAX_TAR_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
    let mut pos = 0usize;
    let mut long_name: Option<String> = None;
    let mut entry_count = 0usize;
    let mut extracted_bytes = 0u64;
    while pos.checked_add(512).is_some_and(|end| end <= bytes.len()) {
        let header = &bytes[pos..pos + 512];
        pos += 512;
        if header.iter().all(|b| *b == 0) {
            break;
        }
        entry_count += 1;
        if entry_count > MAX_TAR_ENTRIES {
            return Err(ModelError::Io("tar archive exceeds maximum entry count".into()));
        }
        let name_raw = &header[0..100];
        let name_end = name_raw.iter().position(|b| *b == 0).unwrap_or(100);
        let name = std::str::from_utf8(&name_raw[..name_end])
            .map_err(|_| ModelError::Io("tar entry name is not utf-8".into()))?;
        let prefix_raw = &header[345..500];
        let prefix_end = prefix_raw.iter().position(|b| *b == 0).unwrap_or(155);
        let prefix = std::str::from_utf8(&prefix_raw[..prefix_end])
            .map_err(|_| ModelError::Io("tar entry prefix is not utf-8".into()))?;
        let size_raw = &header[124..136];
        let size_str = std::str::from_utf8(size_raw)
            .map_err(|_| ModelError::Io("tar entry size is not utf-8".into()))?
            .trim_matches(|c: char| c == '\0' || c == ' ');
        let size = usize::from_str_radix(size_str, 8).unwrap_or(0);
        let typeflag = header[156];
        let data_blocks = size
            .div_ceil(512)
            .checked_mul(512)
            .ok_or_else(|| ModelError::Io("tar entry size overflow".into()))?;
        let next_pos = pos
            .checked_add(data_blocks)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| ModelError::Io("truncated tar archive".into()))?;
        let data_end = pos
            .checked_add(size)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| ModelError::Io("truncated tar entry".into()))?;
        if typeflag == b'L' {
            let data = &bytes[pos..data_end];
            let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
            let value = std::str::from_utf8(&data[..end])
                .map_err(|_| ModelError::Io("GNU long name is not utf-8".into()))?;
            long_name = Some(value.to_owned());
            pos = next_pos;
            continue;
        }
        if typeflag == b'K' {
            pos = next_pos;
            continue;
        }
        if typeflag == b'0' || typeflag == 0 {
            let entry_name = if let Some(value) = long_name.take() {
                value
            } else if !prefix.is_empty() {
                format!("{prefix}/{name}")
            } else {
                name.to_owned()
            };
            let clean = entry_name.trim_start_matches("./");
            let has_windows_drive = clean.as_bytes().get(1) == Some(&b':');
            let all_normal = !clean.is_empty()
                && !clean.contains('\0')
                && !clean.contains('\\')
                && !has_windows_drive
                && Path::new(clean)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)));
            if !all_normal {
                return Err(ModelError::Io(format!(
                    "unsafe tar entry path: {entry_name}"
                )));
            }
            extracted_bytes = extracted_bytes.saturating_add(size as u64);
            if extracted_bytes > MAX_TAR_EXTRACTED_BYTES {
                return Err(ModelError::Io("tar archive exceeds extracted byte budget".into()));
            }
            let out_path = dest.join(clean);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|err| ModelError::Io(err.to_string()))?;
            }
            fs::write(&out_path, &bytes[pos..data_end])
                .map_err(|err| ModelError::Io(err.to_string()))?;
        }
        pos = next_pos;
    }
    Ok(())
}

fn pack_dir(root: &Path, manifest: &PackManifest) -> PathBuf {
    let folder = if manifest.kind == PackKind::Runtime {
        "runtimes"
    } else {
        "models"
    };
    root.join(folder).join(manifest.id).join(manifest.version)
}

fn save_record(root: &Path, pack: &InstalledPack) -> Result<(), ModelError> {
    let mut installed = list_installed(root)?;
    installed.retain(|old| old.id != pack.id);
    installed.push(pack.clone());
    write_records(root, &installed)
}

fn write_records(root: &Path, packs: &[InstalledPack]) -> Result<(), ModelError> {
    fs::create_dir_all(root).map_err(|err| ModelError::Io(err.to_string()))?;
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = root.join(format!(".installed.{}.{seq}.partial", std::process::id()));
    let mut text = String::new();
    for pack in packs {
        let kind = if pack.kind == PackKind::Runtime {
            "runtime"
        } else {
            "model"
        };
        let task = pack.task.map(AiTask::as_str).unwrap_or("-");
        text.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            pack.id,
            pack.version,
            kind,
            task,
            pack.path.display(),
            hex32(&pack.sha256),
            pack.source.replace(['\t', '\n'], " ")
        ));
    }
    fs::write(&temp, text).map_err(|err| ModelError::Io(err.to_string()))?;
    rename_with_retry(&temp, &root.join("installed.txt")).map_err(|err| {
        let _ = fs::remove_file(&temp);
        ModelError::Io(err.to_string())
    })
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut state = [
        0x6a09e667u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (bytes.len() as u64) * 8;
    let mut padded = bytes.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut a = state;
        for i in 0..64 {
            let s1 = a[4].rotate_right(6) ^ a[4].rotate_right(11) ^ a[4].rotate_right(25);
            let ch = (a[4] & a[5]) ^ (!a[4] & a[6]);
            let t1 = a[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a[0].rotate_right(2) ^ a[0].rotate_right(13) ^ a[0].rotate_right(22);
            let maj = (a[0] & a[1]) ^ (a[0] & a[2]) ^ (a[1] & a[2]);
            let t2 = s0.wrapping_add(maj);
            a[7] = a[6];
            a[6] = a[5];
            a[5] = a[4];
            a[4] = a[3].wrapping_add(t1);
            a[3] = a[2];
            a[2] = a[1];
            a[1] = a[0];
            a[0] = t1.wrapping_add(t2);
        }
        for i in 0..8 {
            state[i] = state[i].wrapping_add(a[i]);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn hex32(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

fn parse_hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_empty_matches_the_known_vector() {
        let digest = sha256(b"");
        assert_eq!(
            hex32(&digest),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn recommended_packs_resolve_for_every_ai_task() {
        for task in [
            AiTask::Inpaint,
            AiTask::Matte,
            AiTask::Colorize,
            AiTask::ReferenceColorize,
            AiTask::Upscale,
            AiTask::Segment,
            AiTask::LineArt,
            AiTask::Depth,
            AiTask::Deblur,
            AiTask::FaceRestore,
            AiTask::Interpolate,
        ] {
            let ids = recommended_pack_ids(task);
            let packs = recommended_packs(task);
            assert_eq!(packs.len(), ids.len(), "{task:?}");
            assert!(packs[0].kind == PackKind::Runtime, "{task:?}");
            assert!(
                packs.iter().all(|p| p.https_url.is_some() && p.size > 0),
                "{task:?}"
            );
        }
    }

    #[test]
    fn registry_has_runtime_and_both_model_tasks_and_no_forbidden_packs() {
        let packs = builtin_registry();
        assert!(packs.iter().any(|pack| pack.kind == PackKind::Runtime));
        assert!(packs.iter().any(|pack| pack.task == Some(AiTask::Inpaint)));
        assert!(packs.iter().any(|pack| pack.task == Some(AiTask::Matte)));
        assert!(
            packs
                .iter()
                .filter(|pack| pack.test_only)
                .all(|pack| pack.https_url.is_none())
        );
        let migan = packs.iter().find(|pack| pack.id == "migan").unwrap();
        assert_eq!(migan.size, 28_079_181);
        assert!(migan.https_url.as_deref().unwrap().starts_with("https://"));
        let runtime = packs.iter().find(|pack| pack.id == "cpu-sidecar").unwrap();
        assert_eq!(runtime.min_vram_mb, 0);
        assert!(runtime.note.contains("CPU"));
        let mut overlaid = packs.clone();
        apply_registry_lines(
            &mut overlaid,
            "test-runtime\thttps://example.invalid/runtime.tar\t0\t\n# comment\nbad\thttp://nope\n",
        );
        assert_eq!(
            overlaid
                .iter()
                .find(|pack| pack.id == "test-runtime")
                .unwrap()
                .https_url
                .as_deref(),
            Some("https://example.invalid/runtime.tar")
        );
        assert!(next_https_redirect("http://example.invalid/x", 2).is_err());
        assert!(next_https_redirect("https://example.invalid/x", 1).is_ok());
        let root = std::env::temp_dir().join(format!("vpaint-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let runtime = packs.iter().find(|pack| pack.id == "test-runtime").unwrap();
        let cancel = AtomicBool::new(false);
        install_bytes(&root, runtime, test_runtime_bytes(), true, &cancel).unwrap();
        std::fs::write(
            root.join("runtimes")
                .join("test-runtime")
                .join("0.1.0")
                .join("runtime.bin"),
            b"corrupt",
        )
        .unwrap();
        let reports = scan_installed(&root).unwrap();
        assert_eq!(reports[0].state, InstallState::Corrupt);
        let _ = fs::remove_dir_all(root);
        assert!(
            packs
                .iter()
                .all(|pack| pack.id != "rmbg" && pack.id != "flux")
        );
        assert!(
            packs
                .iter()
                .any(|pack| pack.id == "gpu-sidecar" && pack.min_vram_mb == 512)
        );
        assert!(
            packs
                .iter()
                .any(|pack| pack.id == "u2net-ncnn" && pack.is_archive)
        );
    }

    fn make_test_tar(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, data) in entries {
            let mut hdr = [0u8; 512];
            let nb = name.as_bytes();
            hdr[..nb.len()].copy_from_slice(nb);
            let mode = b"0000644\0";
            hdr[100..108].copy_from_slice(mode);
            let size_oct = format!("{:011o}\0", data.len());
            hdr[124..136].copy_from_slice(size_oct.as_bytes());
            hdr[156] = b'0';
            hdr[257..263].copy_from_slice(b"ustar\0");
            hdr[148..156].copy_from_slice(b"        ");
            let cksum: u32 = hdr.iter().map(|b| u32::from(*b)).sum();
            let ck_oct = format!("{cksum:06o}\0 ");
            hdr[148..156].copy_from_slice(ck_oct.as_bytes());
            out.extend_from_slice(&hdr);
            out.extend_from_slice(data);
            let pad = (512 - (data.len() % 512)) % 512;
            out.resize(out.len() + pad, 0);
        }
        out.resize(out.len() + 1024, 0);
        out
    }

    #[test]
    fn archive_pack_installs_multiple_files_and_prefers_gpu_u2net() {
        let root = std::env::temp_dir().join(format!("vpaint-tar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let tar = make_test_tar(&[
            ("u2net.ncnn.param", b"7767517\n1 1\n"),
            ("u2net.ncnn.bin", b"ncnn-weights"),
        ]);
        let registry = builtin_registry();
        let gpu_rt = PackManifest {
            size: 0,
            sha256: None,
            ..registry
                .iter()
                .find(|p| p.id == "gpu-sidecar")
                .unwrap()
                .clone()
        };
        let u2_ncnn = PackManifest {
            size: tar.len() as u64,
            sha256: Some(sha256(&tar)),
            ..registry
                .iter()
                .find(|p| p.id == "u2net-ncnn")
                .unwrap()
                .clone()
        };
        let cancel = AtomicBool::new(false);
        install_bytes(&root, &gpu_rt, b"sidecar-bin", true, &cancel).unwrap();
        let installed = install_bytes(&root, &u2_ncnn, &tar, true, &cancel).unwrap();
        assert!(installed.path.ends_with("u2net.ncnn.param"));
        assert!(installed.path.with_file_name("u2net.ncnn.bin").is_file());
        assert!(verify(&root, "u2net-ncnn").is_ok());
        let pair = resolve_pair(&root, AiTask::Matte).unwrap().unwrap();
        assert_eq!(pair.1, installed.path);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn install_requires_runtime_then_model_and_verifies() {
        let root = std::env::temp_dir().join(format!("vpaint-models-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let registry = builtin_registry();
        let runtime = registry
            .iter()
            .find(|pack| pack.id == "test-runtime")
            .unwrap();
        let model = registry
            .iter()
            .find(|pack| pack.id == "test-migan")
            .unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(
            install_bytes(
                &root,
                model,
                test_model_bytes(AiTask::Inpaint),
                true,
                &cancel
            ),
            Err(ModelError::RuntimeMissing)
        );
        install_bytes(&root, runtime, test_runtime_bytes(), true, &cancel).unwrap();
        let installed = install_bytes(
            &root,
            model,
            test_model_bytes(AiTask::Inpaint),
            true,
            &cancel,
        )
        .unwrap();
        assert!(installed.path.exists());
        assert!(verify(&root, "test-migan").is_ok());
        let pair = resolve_pair(&root, AiTask::Inpaint).unwrap().unwrap();
        assert_eq!(pair.1, installed.path);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&pair.0).unwrap().permissions().mode();
            assert_ne!(mode & 0o111, 0, "runtime entry must be executable");
        }
        uninstall(&root, "test-migan").unwrap();
        assert!(resolve_pair(&root, AiTask::Inpaint).unwrap().is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn bad_checksum_cancel_and_http_do_not_commit() {
        let root = std::env::temp_dir().join(format!("vpaint-models-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let runtime = builtin_registry()
            .into_iter()
            .find(|pack| pack.id == "test-runtime")
            .unwrap();
        let cancel = AtomicBool::new(false);
        let mut wrong = test_runtime_bytes().to_vec();
        wrong[0] ^= 0xff;
        assert_eq!(
            install_bytes(&root, &runtime, &wrong, true, &cancel),
            Err(ModelError::ChecksumMismatch)
        );
        assert!(list_installed(&root).unwrap().is_empty());
        assert_eq!(
            install_bytes(&root, &runtime, test_runtime_bytes(), false, &cancel),
            Err(ModelError::LicenseRequired)
        );
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            install_bytes(&root, &runtime, test_runtime_bytes(), true, &cancel),
            Err(ModelError::Cancelled)
        );
        assert!(list_installed(&root).unwrap().is_empty());
        cancel.store(false, Ordering::Relaxed);
        assert_eq!(
            install_https(
                &root,
                &runtime,
                "http://example.invalid/pack",
                true,
                &cancel,
                |_, _| { Ok(test_runtime_bytes().to_vec()) }
            ),
            Err(ModelError::NotHttps)
        );
        let installed = install_https(
            &root,
            &runtime,
            "https://example.invalid/test-runtime",
            true,
            &cancel,
            |url, _| {
                assert!(url.starts_with("https://"));
                Ok(test_runtime_bytes().to_vec())
            },
        )
        .unwrap();
        assert!(installed.path.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn new_ai_tasks_roundtrip_via_list_installed() {
        let root = std::env::temp_dir().join(format!("vpaint-new-tasks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let tasks = [
            (AiTask::Upscale, "upscale"),
            (AiTask::Segment, "segment"),
            (AiTask::LineArt, "lineart"),
            (AiTask::Depth, "depth"),
            (AiTask::Deblur, "deblur"),
            (AiTask::FaceRestore, "face-restore"),
            (AiTask::Interpolate, "interpolate"),
        ];
        assert_eq!(PackLicense::Bsd3.label(), "BSD-3-Clause");
        let packs: Vec<InstalledPack> = tasks
            .iter()
            .map(|(task, label)| {
                assert_eq!(task.as_str(), *label);
                let bytes = test_model_bytes(*task);
                assert!(!bytes.is_empty());
                InstalledPack {
                    id: format!("fixture-{label}"),
                    version: "1.0".to_owned(),
                    kind: PackKind::Model,
                    task: Some(*task),
                    path: root.join(format!("{label}.bin")),
                    sha256: sha256(bytes),
                    source: "local-import".to_owned(),
                }
            })
            .collect();
        write_records(&root, &packs).unwrap();
        let loaded = list_installed(&root).unwrap();
        assert_eq!(loaded.len(), tasks.len());
        for (item, (expected_task, _)) in loaded.iter().zip(tasks.iter()) {
            assert_eq!(item.task, Some(*expected_task));
        }
        let _ = fs::remove_dir_all(root);
    }

    fn fixture_pack(pack: &PackManifest) -> PackManifest {
        PackManifest {
            size: 0,
            sha256: None,
            ..pack.clone()
        }
    }

    #[test]
    fn resolve_sam_triple_requires_both_models_and_runtime() {
        let root = std::env::temp_dir().join(format!("vpaint-sam-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let registry = builtin_registry();
        let ai_rt = registry.iter().find(|p| p.id == "ai-sidecar").unwrap();
        let encoder = registry
            .iter()
            .find(|p| p.id == "mobilesam-encoder")
            .unwrap();
        let decoder = registry
            .iter()
            .find(|p| p.id == "mobilesam-decoder")
            .unwrap();
        let cancel = AtomicBool::new(false);
        install_bytes(
            &root,
            &fixture_pack(ai_rt),
            b"ai-sidecar-bin",
            true,
            &cancel,
        )
        .unwrap();
        let enc_installed = install_bytes(
            &root,
            &fixture_pack(encoder),
            test_model_bytes(AiTask::Segment),
            true,
            &cancel,
        )
        .unwrap();
        assert_eq!(resolve_sam_triple(&root).unwrap(), None);
        let dec_installed = install_bytes(
            &root,
            &fixture_pack(decoder),
            test_model_bytes(AiTask::Segment),
            true,
            &cancel,
        )
        .unwrap();
        let (rt_path, enc_path, dec_path) = resolve_sam_triple(&root).unwrap().unwrap();
        assert!(rt_path.ends_with(ai_rt.entry));
        assert_eq!(enc_path, enc_installed.path);
        assert_eq!(dec_path, dec_installed.path);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn resolve_installed_models_for_task_lists_multiple_and_orders_ncnn_first() {
        let root = std::env::temp_dir().join(format!("vpaint-multi-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let registry = builtin_registry();
        let ai_rt = registry.iter().find(|p| p.id == "ai-sidecar").unwrap();
        let gpu_rt = PackManifest {
            size: 0,
            sha256: None,
            ..registry
                .iter()
                .find(|p| p.id == "gpu-sidecar")
                .unwrap()
                .clone()
        };
        let sr4 = registry.iter().find(|p| p.id == "realesrgan-x4v3").unwrap();
        let sr2 = registry
            .iter()
            .find(|p| p.id == "realesrgan-x2plus")
            .unwrap();
        let lama = registry.iter().find(|p| p.id == "lama").unwrap();
        let migan_tar = make_test_tar(&[
            ("migan.ncnn.param", b"7767517\n1 1\n"),
            ("migan.ncnn.bin", b"weights"),
        ]);
        let migan_ncnn = PackManifest {
            size: migan_tar.len() as u64,
            sha256: Some(sha256(&migan_tar)),
            ..registry
                .iter()
                .find(|p| p.id == "migan-ncnn")
                .unwrap()
                .clone()
        };
        let cancel = AtomicBool::new(false);
        install_bytes(
            &root,
            &fixture_pack(ai_rt),
            b"ai-sidecar-bin",
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(&root, &gpu_rt, b"gpu-sidecar-bin", true, &cancel).unwrap();
        install_bytes(
            &root,
            &fixture_pack(sr4),
            test_model_bytes(AiTask::Upscale),
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(
            &root,
            &fixture_pack(sr2),
            test_model_bytes(AiTask::Upscale),
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(
            &root,
            &fixture_pack(lama),
            test_model_bytes(AiTask::Inpaint),
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(&root, &migan_ncnn, &migan_tar, true, &cancel).unwrap();

        let upscale = resolve_installed_models_for_task(&root, AiTask::Upscale).unwrap();
        let upscale_ids: Vec<&str> = upscale.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(upscale_ids, vec!["realesrgan-x2plus", "realesrgan-x4v3"]);

        let inpaint = resolve_installed_models_for_task(&root, AiTask::Inpaint).unwrap();
        let inpaint_ids: Vec<&str> = inpaint.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(inpaint_ids, vec!["migan-ncnn", "lama"]);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ai_sidecar_fallback_and_bundled_check() {
        let root = std::env::temp_dir().join(format!("vpaint-fallback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let registry = builtin_registry();
        let ai_rt = registry.iter().find(|p| p.id == "ai-sidecar").unwrap();
        let migan = registry.iter().find(|p| p.id == "migan").unwrap();
        let ddcolor = registry.iter().find(|p| p.id == "ddcolor").unwrap();
        let lama = registry.iter().find(|p| p.id == "lama").unwrap();

        // Direct check: bundled_sidecar_satisfies("ai-sidecar") tracks bundled_sidecar_path().
        let bundled = bundled_sidecar_path();
        assert_eq!(bundled_sidecar_satisfies("ai-sidecar"), bundled.is_some());
        assert!(!bundled_sidecar_satisfies("gpu-sidecar"));

        // ai-sidecar satisfies cpu-sidecar and colorize-sidecar models via resolve_runtime_for_id.
        let installed = vec![
            InstalledPack {
                id: ai_rt.id.to_owned(),
                version: ai_rt.version.to_owned(),
                kind: PackKind::Runtime,
                task: None,
                path: root.join("ai-sidecar"),
                sha256: [0; 32],
                source: "local-import".to_owned(),
            },
            InstalledPack {
                id: migan.id.to_owned(),
                version: migan.version.to_owned(),
                kind: PackKind::Model,
                task: Some(AiTask::Inpaint),
                path: root.join("migan.bin"),
                sha256: [0; 32],
                source: "local-import".to_owned(),
            },
            InstalledPack {
                id: ddcolor.id.to_owned(),
                version: ddcolor.version.to_owned(),
                kind: PackKind::Model,
                task: Some(AiTask::Colorize),
                path: root.join("ddcolor.bin"),
                sha256: [0; 32],
                source: "local-import".to_owned(),
            },
        ];
        write_records(&root, &installed).unwrap();
        let (rt_inpaint, _) = resolve_pair(&root, AiTask::Inpaint).unwrap().unwrap();
        assert_eq!(rt_inpaint, root.join("ai-sidecar"));
        let (rt_colorize, _) = resolve_pair(&root, AiTask::Colorize).unwrap().unwrap();
        assert_eq!(rt_colorize, root.join("ai-sidecar"));

        // ai-sidecar must NOT fall back to legacy gpu-sidecar or cpu-sidecar;
        // only an installed ai-sidecar or bundled sidecar satisfies it.
        let gpu_installed = vec![InstalledPack {
            id: "gpu-sidecar".to_owned(),
            version: "0.5.0".to_owned(),
            kind: PackKind::Runtime,
            task: None,
            path: root.join("gpu-sidecar"),
            sha256: [0; 32],
            source: "local-import".to_owned(),
        }];
        assert_eq!(
            resolve_runtime_for_id(&root, &gpu_installed, lama.runtime_id.unwrap()),
            bundled.clone()
        );
        let cpu_installed = vec![InstalledPack {
            id: "cpu-sidecar".to_owned(),
            version: "0.1.0".to_owned(),
            kind: PackKind::Runtime,
            task: None,
            path: root.join("cpu-sidecar"),
            sha256: [0; 32],
            source: "local-import".to_owned(),
        }];
        assert_eq!(
            resolve_runtime_for_id(&root, &cpu_installed, lama.runtime_id.unwrap()),
            bundled
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn outdated_runtime_for_id_detects_old_version_and_clears_on_upgrade() {
        let root = std::env::temp_dir().join(format!("vpaint-outdated-rt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let registry = builtin_registry();
        let ai_rt = registry
            .iter()
            .find(|p| p.id == "ai-sidecar" && !p.test_only)
            .unwrap();
        let cancel = AtomicBool::new(false);

        // Not installed -> None.
        assert_eq!(outdated_runtime_for_id(&root, "ai-sidecar").unwrap(), None);

        // Install an outdated version (e.g. 0.6.0 vs 0.7.0, or 0.5.0 on Windows where registry is 0.6.0).
        let old_ver = if ai_rt.version == "0.6.0" {
            "0.5.0"
        } else {
            "0.6.0"
        };
        let old_manifest = PackManifest {
            version: old_ver,
            size: 0,
            sha256: None,
            ..ai_rt.clone()
        };
        install_bytes(&root, &old_manifest, b"old-sidecar", true, &cancel).unwrap();
        assert_eq!(
            outdated_runtime_for_id(&root, "ai-sidecar").unwrap(),
            Some((old_ver.to_owned(), ai_rt.version.to_owned()))
        );

        // Upgrade to current registry version -> clears to None.
        let current_manifest = PackManifest {
            size: 0,
            sha256: None,
            ..ai_rt.clone()
        };
        install_bytes(&root, &current_manifest, b"new-sidecar", true, &cancel).unwrap();
        assert_eq!(outdated_runtime_for_id(&root, "ai-sidecar").unwrap(), None);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn all_non_test_models_have_display_name_and_short_summary() {
        let registry = builtin_registry();
        let models: Vec<&PackManifest> = registry
            .iter()
            .filter(|pack| pack.kind == PackKind::Model && !pack.test_only)
            .collect();
        assert!(!models.is_empty());
        for model in models {
            let name = model.display_name();
            let summary = model.short_summary();
            assert!(
                !name.trim().is_empty(),
                "empty display_name for {}",
                model.id
            );
            assert!(
                !summary.trim().is_empty(),
                "empty short_summary for {}",
                model.id
            );
            assert_ne!(
                name, model.id,
                "model {} should have a human-friendly display_name",
                model.id
            );
        }
    }

    #[test]
    fn new_upscale_and_matte_manifests_and_resolution() {
        let registry = builtin_registry();

        let anime_sr = registry
            .iter()
            .find(|p| p.id == "realesrgan-x4-anime")
            .expect("realesrgan-x4-anime manifest");
        assert_eq!(anime_sr.task, Some(AiTask::Upscale));
        assert_eq!(anime_sr.version, "x4plus-anime-6b");
        assert_eq!(anime_sr.license, PackLicense::Bsd3);
        assert_eq!(anime_sr.size, 18_352_469);
        assert_eq!(
            anime_sr.sha256,
            Some(verified_sha256(
                "45bd54934aeabe8df744c8fdacb9e8846c9b55cb4e60c499db77405d1625a667"
            ))
        );
        assert_eq!(
            anime_sr.https_url.as_deref(),
            Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-realesrgan-x4-anime.onnx"
            )
        );
        assert_eq!(anime_sr.runtime_id, Some("ai-sidecar"));
        assert_eq!(anime_sr.min_ram_mb, 2048);
        assert_eq!(anime_sr.min_vram_mb, 0);
        assert_eq!(anime_sr.entry, "model.bin");
        assert!(!anime_sr.is_archive);

        let isnet = registry
            .iter()
            .find(|p| p.id == "isnet-anime")
            .expect("isnet-anime manifest");
        assert_eq!(isnet.task, Some(AiTask::Matte));
        assert_eq!(isnet.version, "rembg-v0.0.0");
        assert_eq!(isnet.license, PackLicense::Mit);
        assert_eq!(isnet.size, 176_069_933);
        assert_eq!(
            isnet.sha256,
            Some(verified_sha256(
                "f15622d853e8260172812b657053460e20806f04b9e05147d49af7bed31a6e99"
            ))
        );
        assert_eq!(
            isnet.https_url.as_deref(),
            Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-isnet-anime.onnx"
            )
        );
        assert_eq!(isnet.runtime_id, Some("ai-sidecar"));
        assert_eq!(isnet.min_ram_mb, 2048);
        assert_eq!(isnet.min_vram_mb, 0);
        assert_eq!(isnet.entry, "model.bin");
        assert!(!isnet.is_archive);

        let birefnet = registry
            .iter()
            .find(|p| p.id == "birefnet-lite")
            .expect("birefnet-lite manifest");
        assert_eq!(birefnet.task, Some(AiTask::Matte));
        assert_eq!(birefnet.version, "swin-tiny-e232");
        assert_eq!(birefnet.license, PackLicense::Mit);
        assert_eq!(birefnet.size, 224_005_088);
        assert_eq!(
            birefnet.sha256,
            Some(verified_sha256(
                "5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333"
            ))
        );
        assert_eq!(
            birefnet.https_url.as_deref(),
            Some(
                "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-birefnet-lite.onnx"
            )
        );
        assert_eq!(birefnet.runtime_id, Some("ai-sidecar"));
        assert_eq!(birefnet.min_ram_mb, 4096);
        assert_eq!(birefnet.min_vram_mb, 0);
        assert_eq!(birefnet.entry, "model.bin");
        assert!(!birefnet.is_archive);

        // Verify resolution with ai-sidecar and gpu-sidecar installed:
        // u2net-ncnn stays first (default) while isnet-anime & birefnet-lite resolve to ai-sidecar.
        let root = std::env::temp_dir().join(format!("vpaint-new-models-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let fixture_pack = |m: &PackManifest| PackManifest {
            size: 0,
            sha256: None,
            ..m.clone()
        };
        let ai_rt = registry.iter().find(|p| p.id == "ai-sidecar").unwrap();
        let gpu_rt = registry.iter().find(|p| p.id == "gpu-sidecar").unwrap();
        let u2net_tar = make_test_tar(&[
            ("u2net.ncnn.param", b"7767517\n1 1\n"),
            ("u2net.ncnn.bin", b"weights"),
        ]);
        let u2net_ncnn = PackManifest {
            size: u2net_tar.len() as u64,
            sha256: Some(sha256(&u2net_tar)),
            ..registry
                .iter()
                .find(|p| p.id == "u2net-ncnn")
                .unwrap()
                .clone()
        };
        let cancel = AtomicBool::new(false);
        let ai_rt_inst =
            install_bytes(&root, &fixture_pack(ai_rt), b"ai-sidecar", true, &cancel).unwrap();
        let gpu_rt_inst =
            install_bytes(&root, &fixture_pack(gpu_rt), b"gpu-sidecar", true, &cancel).unwrap();
        install_bytes(
            &root,
            &fixture_pack(anime_sr),
            test_model_bytes(AiTask::Upscale),
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(
            &root,
            &fixture_pack(isnet),
            test_model_bytes(AiTask::Matte),
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(
            &root,
            &fixture_pack(birefnet),
            test_model_bytes(AiTask::Matte),
            true,
            &cancel,
        )
        .unwrap();
        install_bytes(&root, &u2net_ncnn, &u2net_tar, true, &cancel).unwrap();

        let upscale = resolve_installed_models_for_task(&root, AiTask::Upscale).unwrap();
        assert_eq!(upscale.len(), 1);
        assert_eq!(upscale[0].0, "realesrgan-x4-anime");
        assert_eq!(upscale[0].1, ai_rt_inst.path);

        let matte = resolve_installed_models_for_task(&root, AiTask::Matte).unwrap();
        let matte_ids: Vec<&str> = matte.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(
            matte_ids,
            vec!["u2net-ncnn", "birefnet-lite", "isnet-anime"]
        );
        assert_eq!(matte[0].1, gpu_rt_inst.path);
        assert_eq!(matte[1].1, ai_rt_inst.path);
        assert_eq!(matte[2].1, ai_rt_inst.path);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn storage_and_memory_labels_cover_all_registry_models() {
        assert_eq!(format_size_bytes(512), "512 B");
        assert_eq!(format_size_bytes(2048), "2 KB");
        assert_eq!(format_size_bytes(18_352_469), "17.5 MB");
        assert_eq!(format_size_bytes(224_005_088), "214 MB");
        assert_eq!(format_size_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
        assert_eq!(format_memory_mb(512), "512 MB");
        assert_eq!(format_memory_mb(2048), "2 GB");
        assert_eq!(format_memory_mb(4096), "4 GB");

        for pack in builtin_registry()
            .into_iter()
            .filter(|p| p.kind == PackKind::Model && !p.test_only)
        {
            let label = pack.storage_and_memory_label();
            assert!(
                !label.is_empty(),
                "expected non-empty storage/memory label for {}",
                pack.id
            );
            assert!(
                label.contains("disk") || label.contains("RAM"),
                "expected disk or RAM info for {}: {label}",
                pack.id
            );
        }
    }
}
