//! Video sequence export backed by an external `ffmpeg` subprocess.
//!
//! Streams packed `RGBA8` frames into `ffmpeg`'s standard input without invoking
//! a shell, supporting software (`libx264`, `libx265`, `libvpx-vp9`) and VA-API
//! hardware (`h264_vaapi`, `hevc_vaapi`, `vp9_vaapi`) encoders.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};

use crate::decoder::{MediaEncoder, MediaError, MediaProbeInfo};
use crate::format::{DecodedFrame, FramePayload, PixelFormat};

const DEFAULT_VAAPI_DEVICE: &str = "/dev/dri/renderD128";
const DEFAULT_AUDIO_SAMPLE_RATE: u32 = 48_000;
const DEFAULT_AUDIO_CHANNELS: u16 = 2;
const DEFAULT_AUDIO_BITRATE: &str = "192k";
const MAX_STDERR_TAIL_BYTES: usize = 2048;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Target video codec for [`FfmpegSequenceExporter`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ExportCodec {
    #[default]
    H264,
    Hevc,
    Vp9,
}

impl ExportCodec {
    /// Human-readable codec label for UI and logs.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC (H.265)",
            Self::Vp9 => "VP9",
        }
    }

    /// FFmpeg `-c:v` encoder name for software or VA-API hardware encoding.
    #[must_use]
    pub const fn ffmpeg_encoder(self, hw_vaapi: bool) -> &'static str {
        match (self, hw_vaapi) {
            (Self::H264, false) => "libx264",
            (Self::H264, true) => "h264_vaapi",
            (Self::Hevc, false) => "libx265",
            (Self::Hevc, true) => "hevc_vaapi",
            (Self::Vp9, false) => "libvpx-vp9",
            (Self::Vp9, true) => "vp9_vaapi",
        }
    }

    /// Default container file extension (without leading dot).
    #[must_use]
    pub const fn default_extension(self) -> &'static str {
        match self {
            Self::H264 | Self::Hevc => "mp4",
            Self::Vp9 => "webm",
        }
    }
}

/// Configuration for exporting an `RGBA8` frame sequence via `ffmpeg`.
#[derive(Clone, Debug)]
pub struct ExportConfig {
    pub output_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub codec: ExportCodec,
    pub crf: u8,
    pub hw_vaapi: bool,
    pub include_audio: bool,
    pub sample_rate: u32,
    pub audio_channels: u16,
}

impl Default for ExportConfig {
    fn default() -> Self {
        Self {
            output_path: PathBuf::from("export.mp4"),
            width: 1920,
            height: 1080,
            fps_num: 30,
            fps_den: 1,
            codec: ExportCodec::default(),
            crf: 20,
            hw_vaapi: false,
            include_audio: true,
            sample_rate: DEFAULT_AUDIO_SAMPLE_RATE,
            audio_channels: DEFAULT_AUDIO_CHANNELS,
        }
    }
}

fn has_extension_ignore_ascii_case(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

fn build_ffmpeg_args_for_output(config: &ExportConfig, output_path: &Path) -> Vec<String> {
    let fps_num = config.fps_num.max(1);
    let fps_den = config.fps_den.max(1);

    let mut args = vec!["-y".to_string()];

    if config.hw_vaapi {
        args.push("-vaapi_device".to_string());
        args.push(DEFAULT_VAAPI_DEVICE.to_string());
    }

    args.extend([
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "rgba".to_string(),
        "-s".to_string(),
        format!("{}x{}", config.width, config.height),
        "-r".to_string(),
        format!("{fps_num}/{fps_den}"),
        "-i".to_string(),
        "pipe:0".to_string(),
    ]);

    if config.hw_vaapi {
        args.extend([
            "-vf".to_string(),
            "format=nv12,hwupload".to_string(),
            "-c:v".to_string(),
            config.codec.ffmpeg_encoder(true).to_string(),
            "-qp".to_string(),
            config.crf.to_string(),
        ]);
    } else {
        args.extend([
            "-c:v".to_string(),
            config.codec.ffmpeg_encoder(false).to_string(),
            "-pix_fmt".to_string(),
            "yuv420p".to_string(),
            "-crf".to_string(),
            config.crf.to_string(),
        ]);
        if config.codec == ExportCodec::Vp9 {
            args.extend(["-b:v".to_string(), "0".to_string()]);
        }
    }

    if has_extension_ignore_ascii_case(output_path, "mp4") {
        args.extend(["-movflags".to_string(), "+faststart".to_string()]);
    }

    args.push(output_path.to_string_lossy().into_owned());
    args
}

/// Builds the argument vector passed to `ffmpeg` for the given [`ExportConfig`].
#[must_use]
pub fn build_ffmpeg_args(config: &ExportConfig) -> Vec<String> {
    build_ffmpeg_args_for_output(config, &config.output_path)
}

/// Builds the argument vector passed to `ffmpeg` to mux an encoded video file with
/// raw interleaved `f32le` PCM audio into `config.output_path`.
#[must_use]
pub fn build_audio_mux_args(
    video_path: &Path,
    audio_pcm_path: &Path,
    config: &ExportConfig,
) -> Vec<String> {
    let audio_codec = if config.codec == ExportCodec::Vp9
        || has_extension_ignore_ascii_case(&config.output_path, "webm")
    {
        "libopus"
    } else {
        "aac"
    };
    let sample_rate = config.sample_rate.max(1);
    let channels = config.audio_channels.max(1);

    let mut args = vec![
        "-y".to_string(),
        "-i".to_string(),
        video_path.to_string_lossy().into_owned(),
        "-f".to_string(),
        "f32le".to_string(),
        "-ar".to_string(),
        sample_rate.to_string(),
        "-ac".to_string(),
        channels.to_string(),
        "-i".to_string(),
        audio_pcm_path.to_string_lossy().into_owned(),
        "-c:v".to_string(),
        "copy".to_string(),
        "-c:a".to_string(),
        audio_codec.to_string(),
        "-b:a".to_string(),
        DEFAULT_AUDIO_BITRATE.to_string(),
        "-shortest".to_string(),
    ];

    if has_extension_ignore_ascii_case(&config.output_path, "mp4") {
        args.extend(["-movflags".to_string(), "+faststart".to_string()]);
    }

    args.push(config.output_path.to_string_lossy().into_owned());
    args
}

/// Sequence exporter that pipes `RGBA8` video frames into an `ffmpeg` subprocess
/// and optionally buffers and muxes interleaved `f32le` PCM audio.
pub struct FfmpegSequenceExporter {
    config: ExportConfig,
    ffmpeg_binary: PathBuf,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stderr_thread: Option<JoinHandle<String>>,
    video_temp_path: Option<PathBuf>,
    audio_temp_path: Option<PathBuf>,
    audio_writer: Option<BufWriter<File>>,
    audio_bytes_written: u64,
    frames_written: u64,
}

impl FfmpegSequenceExporter {
    /// Creates an exporter invoking `ffmpeg` from `PATH`.
    #[must_use]
    pub fn new(config: ExportConfig) -> Self {
        Self::with_binary(config, "ffmpeg")
    }

    /// Creates an exporter invoking a specific `ffmpeg` executable path.
    #[must_use]
    pub fn with_binary(config: ExportConfig, ffmpeg_binary: impl Into<PathBuf>) -> Self {
        Self {
            config,
            ffmpeg_binary: ffmpeg_binary.into(),
            child: None,
            stdin: None,
            stderr_thread: None,
            video_temp_path: None,
            audio_temp_path: None,
            audio_writer: None,
            audio_bytes_written: 0,
            frames_written: 0,
        }
    }

    /// Returns the export configuration.
    #[must_use]
    pub fn config(&self) -> &ExportConfig {
        &self.config
    }

    /// Returns the number of video frames successfully written to `ffmpeg`.
    #[must_use]
    pub fn frames_written(&self) -> u64 {
        self.frames_written
    }

    fn expected_frame_bytes(&self) -> Result<usize, MediaError> {
        let w = usize::try_from(self.config.width).map_err(|_| MediaError::InvalidDimensions {
            width: self.config.width,
            height: self.config.height,
        })?;
        let h = usize::try_from(self.config.height).map_err(|_| MediaError::InvalidDimensions {
            width: self.config.width,
            height: self.config.height,
        })?;
        w.checked_mul(h)
            .and_then(|px| px.checked_mul(4))
            .ok_or(MediaError::InvalidDimensions {
                width: self.config.width,
                height: self.config.height,
            })
    }

    fn make_temp_paths(&self) -> (PathBuf, PathBuf) {
        let dir = self
            .config
            .output_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);
        let ext = self
            .config
            .output_path
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| self.config.codec.default_extension());
        let pid = std::process::id();
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let video_path = dir.join(format!(".vpaint-tmp-vid-{pid}-{seq}.{ext}"));
        let audio_path = dir.join(format!(".vpaint-tmp-aud-{pid}-{seq}.f32le"));
        (video_path, audio_path)
    }

    fn cleanup_temp_files(&mut self) {
        self.audio_writer.take();
        if let Some(path) = self.video_temp_path.take() {
            let _ = fs::remove_file(path);
        }
        if let Some(path) = self.audio_temp_path.take() {
            let _ = fs::remove_file(path);
        }
        self.audio_bytes_written = 0;
    }

    fn cleanup_child(&mut self) {
        self.stdin.take();
        if let Some(mut child) = self.child.take()
            && matches!(child.try_wait(), Ok(None))
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
        self.cleanup_temp_files();
    }
}

fn spawn_stderr_reader(mut stderr: impl Read + Send + 'static) -> JoinHandle<String> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        if buf.len() > MAX_STDERR_TAIL_BYTES {
            let start = buf.len() - MAX_STDERR_TAIL_BYTES;
            String::from_utf8_lossy(&buf[start..]).into_owned()
        } else {
            String::from_utf8_lossy(&buf).into_owned()
        }
    })
}

fn map_spawn_error(ffmpeg_binary: &Path, err: io::Error) -> MediaError {
    if err.kind() == io::ErrorKind::NotFound {
        MediaError::BackendUnavailable(format!(
            "ffmpeg executable not found ({}): {err}",
            ffmpeg_binary.display()
        ))
    } else {
        MediaError::Io(format!(
            "failed to spawn ffmpeg ({}): {err}",
            ffmpeg_binary.display()
        ))
    }
}

fn format_ffmpeg_failure(
    context: &str,
    status: std::process::ExitStatus,
    stderr_tail: &str,
) -> MediaError {
    let trimmed = stderr_tail.trim();
    let detail = if trimmed.is_empty() {
        "no stderr output".to_string()
    } else {
        trimmed.to_string()
    };
    MediaError::Backend(format!("{context} exited with {status}: {detail}"))
}

fn move_file_with_fallback(src: &Path, dst: &Path) -> Result<(), MediaError> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    fs::copy(src, dst).map_err(|err| {
        MediaError::Io(format!(
            "failed moving temp video {} to {}: {err}",
            src.display(),
            dst.display()
        ))
    })?;
    let _ = fs::remove_file(src);
    Ok(())
}

impl MediaEncoder for FfmpegSequenceExporter {
    fn begin(&mut self, _probe: &MediaProbeInfo) -> Result<(), MediaError> {
        self.cleanup_child();

        if self.config.width == 0 || self.config.height == 0 {
            return Err(MediaError::InvalidDimensions {
                width: self.config.width,
                height: self.config.height,
            });
        }
        if self.config.fps_num == 0 || self.config.fps_den == 0 {
            return Err(MediaError::Backend(format!(
                "invalid export frame rate: {}/{}",
                self.config.fps_num, self.config.fps_den
            )));
        }
        if self.config.include_audio
            && (self.config.sample_rate == 0 || self.config.audio_channels == 0)
        {
            return Err(MediaError::Backend(format!(
                "invalid export audio format: {} Hz, {} channel(s)",
                self.config.sample_rate, self.config.audio_channels
            )));
        }
        let _ = self.expected_frame_bytes()?;

        let (args, temp_state) = if self.config.include_audio {
            let (video_temp, audio_temp) = self.make_temp_paths();
            let audio_file = File::create(&audio_temp).map_err(|err| {
                MediaError::Io(format!(
                    "failed creating temp audio file ({}): {err}",
                    audio_temp.display()
                ))
            })?;
            let writer = BufWriter::new(audio_file);
            let args = build_ffmpeg_args_for_output(&self.config, &video_temp);
            (args, Some((video_temp, audio_temp, writer)))
        } else {
            (build_ffmpeg_args(&self.config), None)
        };

        let mut child = match Command::new(&self.ffmpeg_binary)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => {
                if let Some((video_temp, audio_temp, writer)) = temp_state {
                    drop(writer);
                    let _ = fs::remove_file(video_temp);
                    let _ = fs::remove_file(audio_temp);
                }
                return Err(map_spawn_error(&self.ffmpeg_binary, err));
            }
        };

        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            if let Some((video_temp, audio_temp, writer)) = temp_state {
                drop(writer);
                let _ = fs::remove_file(video_temp);
                let _ = fs::remove_file(audio_temp);
            }
            return Err(MediaError::Io(
                "failed to capture ffmpeg stdin pipe".to_string(),
            ));
        };
        let stderr_thread = child.stderr.take().map(spawn_stderr_reader);

        self.stdin = Some(stdin);
        self.stderr_thread = stderr_thread;
        self.child = Some(child);
        if let Some((video_temp, audio_temp, writer)) = temp_state {
            self.video_temp_path = Some(video_temp);
            self.audio_temp_path = Some(audio_temp);
            self.audio_writer = Some(writer);
        }
        self.audio_bytes_written = 0;
        self.frames_written = 0;
        Ok(())
    }

    fn encode_video(&mut self, frame: &DecodedFrame) -> Result<(), MediaError> {
        if self.stdin.is_none() || self.child.is_none() {
            return Err(MediaError::EncoderNotStarted);
        }
        if frame.meta.format != PixelFormat::Rgba8 {
            return Err(MediaError::UnsupportedFormat(frame.meta.format));
        }
        if frame.meta.width != self.config.width || frame.meta.height != self.config.height {
            return Err(MediaError::InvalidDimensions {
                width: frame.meta.width,
                height: frame.meta.height,
            });
        }

        let expected = self.expected_frame_bytes()?;
        let FramePayload::CpuPlanes(planes) = &frame.payload else {
            return Err(MediaError::Backend(
                "FfmpegSequenceExporter requires CPU RGBA8 planes".to_string(),
            ));
        };
        let Some(plane) = planes.first() else {
            return Err(MediaError::BufferSizeMismatch {
                expected,
                actual: 0,
            });
        };
        if plane.data.len() != expected {
            return Err(MediaError::BufferSizeMismatch {
                expected,
                actual: plane.data.len(),
            });
        }

        let stdin = self.stdin.as_mut().expect("checked non-none");
        stdin.write_all(&plane.data).map_err(|err| {
            MediaError::Io(format!("failed writing frame to ffmpeg stdin: {err}"))
        })?;
        self.frames_written += 1;
        Ok(())
    }

    fn encode_audio(&mut self, samples: &[f32]) -> Result<(), MediaError> {
        if self.child.is_none() {
            return Err(MediaError::EncoderNotStarted);
        }
        if !self.config.include_audio {
            return Ok(());
        }
        let Some(writer) = self.audio_writer.as_mut() else {
            return Ok(());
        };
        for &sample in samples {
            writer.write_all(&sample.to_le_bytes()).map_err(|err| {
                MediaError::Io(format!("failed writing PCM sample to temp file: {err}"))
            })?;
            self.audio_bytes_written += 4;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), MediaError> {
        self.stdin.take();

        let flush_res = if let Some(mut writer) = self.audio_writer.take() {
            writer
                .flush()
                .map_err(|err| MediaError::Io(format!("failed flushing temp audio file: {err}")))
        } else {
            Ok(())
        };

        let Some(mut child) = self.child.take() else {
            self.cleanup_temp_files();
            return Err(MediaError::EncoderNotStarted);
        };
        let stderr_handle = self.stderr_thread.take();
        let video_temp = self.video_temp_path.take();
        let audio_temp = self.audio_temp_path.take();
        let audio_bytes_written = self.audio_bytes_written;
        self.audio_bytes_written = 0;

        let result = (|| -> Result<(), MediaError> {
            let status = child
                .wait()
                .map_err(|err| MediaError::Io(format!("failed waiting for ffmpeg exit: {err}")))?;
            let stderr_tail = stderr_handle
                .and_then(|handle| handle.join().ok())
                .unwrap_or_default();

            flush_res?;

            if !status.success() {
                return Err(format_ffmpeg_failure("ffmpeg", status, &stderr_tail));
            }

            if self.config.include_audio && audio_bytes_written > 0 {
                let (Some(video_path), Some(audio_path)) =
                    (video_temp.as_deref(), audio_temp.as_deref())
                else {
                    return Err(MediaError::Backend(
                        "missing temporary media files for audio muxing".to_string(),
                    ));
                };
                let mux_args = build_audio_mux_args(video_path, audio_path, &self.config);
                let mut mux_child = Command::new(&self.ffmpeg_binary)
                    .args(&mux_args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|err| map_spawn_error(&self.ffmpeg_binary, err))?;
                let mux_stderr = mux_child.stderr.take().map(spawn_stderr_reader);
                let mux_status = mux_child.wait().map_err(|err| {
                    MediaError::Io(format!("failed waiting for ffmpeg audio mux exit: {err}"))
                })?;
                let mux_stderr_tail = mux_stderr
                    .and_then(|handle| handle.join().ok())
                    .unwrap_or_default();
                if !mux_status.success() {
                    return Err(format_ffmpeg_failure(
                        "ffmpeg audio mux",
                        mux_status,
                        &mux_stderr_tail,
                    ));
                }
            } else if let Some(video_path) = video_temp.as_deref() {
                move_file_with_fallback(video_path, &self.config.output_path)?;
            }

            Ok(())
        })();

        if let Some(path) = video_temp {
            let _ = fs::remove_file(path);
        }
        if let Some(path) = audio_temp {
            let _ = fs::remove_file(path);
        }
        result
    }
}

impl Drop for FfmpegSequenceExporter {
    fn drop(&mut self) {
        self.cleanup_child();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{ColorRange, ColorSpace, CpuPlane, VideoFrameMeta};
    use crate::vulkan_surface::HwInteropKind;

    fn sample_config(codec: ExportCodec, hw_vaapi: bool, ext: &str) -> ExportConfig {
        ExportConfig {
            output_path: PathBuf::from(format!("/tmp/out.{ext}")),
            width: 1280,
            height: 720,
            fps_num: 30000,
            fps_den: 1001,
            codec,
            crf: 20,
            hw_vaapi,
            ..ExportConfig::default()
        }
    }

    fn sample_probe(width: u32, height: u32) -> MediaProbeInfo {
        MediaProbeInfo {
            width,
            height,
            duration_ticks: 1_000_000,
            fps_num: 30,
            fps_den: 1,
            sample_rate: 48_000,
            channels: 2,
            pixel_format: PixelFormat::Rgba8,
            color_space: ColorSpace::Rec709,
            codec_name: "rgba".to_string(),
            hw_accel: HwInteropKind::CpuFallback,
        }
    }

    fn sample_rgba_frame(width: u32, height: u32, byte_len: usize) -> DecodedFrame {
        DecodedFrame {
            meta: VideoFrameMeta {
                width,
                height,
                pts_ticks: 0,
                duration_ticks: 33_333,
                format: PixelFormat::Rgba8,
                color_space: ColorSpace::Rec709,
                color_range: ColorRange::Full,
                keyframe: true,
            },
            payload: FramePayload::CpuPlanes(vec![CpuPlane {
                data: vec![0u8; byte_len],
                stride: width * 4,
                width,
                height,
            }]),
        }
    }

    #[test]
    fn codec_metadata_and_encoders() {
        assert_eq!(ExportCodec::default(), ExportCodec::H264);
        assert_eq!(ExportCodec::H264.label(), "H.264");
        assert_eq!(ExportCodec::Hevc.label(), "HEVC (H.265)");
        assert_eq!(ExportCodec::Vp9.label(), "VP9");

        assert_eq!(ExportCodec::H264.ffmpeg_encoder(false), "libx264");
        assert_eq!(ExportCodec::H264.ffmpeg_encoder(true), "h264_vaapi");
        assert_eq!(ExportCodec::Hevc.ffmpeg_encoder(false), "libx265");
        assert_eq!(ExportCodec::Hevc.ffmpeg_encoder(true), "hevc_vaapi");
        assert_eq!(ExportCodec::Vp9.ffmpeg_encoder(false), "libvpx-vp9");
        assert_eq!(ExportCodec::Vp9.ffmpeg_encoder(true), "vp9_vaapi");

        assert_eq!(ExportCodec::H264.default_extension(), "mp4");
        assert_eq!(ExportCodec::Hevc.default_extension(), "mp4");
        assert_eq!(ExportCodec::Vp9.default_extension(), "webm");
    }

    #[test]
    fn build_ffmpeg_args_software_variants() {
        let h264 = build_ffmpeg_args(&sample_config(ExportCodec::H264, false, "mp4"));
        assert_eq!(
            h264,
            vec![
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                "1280x720",
                "-r",
                "30000/1001",
                "-i",
                "pipe:0",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-crf",
                "20",
                "-movflags",
                "+faststart",
                "/tmp/out.mp4",
            ]
        );

        let hevc = build_ffmpeg_args(&sample_config(ExportCodec::Hevc, false, "mp4"));
        assert!(hevc.windows(2).any(|w| w == ["-c:v", "libx265"]));
        assert!(hevc.windows(2).any(|w| w == ["-movflags", "+faststart"]));

        let vp9 = build_ffmpeg_args(&sample_config(ExportCodec::Vp9, false, "webm"));
        assert!(vp9.windows(2).any(|w| w == ["-c:v", "libvpx-vp9"]));
        assert!(vp9.windows(2).any(|w| w == ["-b:v", "0"]));
        assert!(!vp9.iter().any(|a| a == "-movflags"));
    }

    #[test]
    fn build_ffmpeg_args_vaapi_variants() {
        for (codec, expected_enc, ext) in [
            (ExportCodec::H264, "h264_vaapi", "mp4"),
            (ExportCodec::Hevc, "hevc_vaapi", "mp4"),
            (ExportCodec::Vp9, "vp9_vaapi", "webm"),
        ] {
            let args = build_ffmpeg_args(&sample_config(codec, true, ext));
            let vaapi_pos = args
                .iter()
                .position(|a| a == "-vaapi_device")
                .expect("vaapi_device flag");
            let input_pos = args.iter().position(|a| a == "-i").expect("input flag");
            assert!(vaapi_pos < input_pos, "-vaapi_device must precede -i");
            assert!(
                args.windows(2)
                    .any(|w| w == ["-vf", "format=nv12,hwupload"])
            );
            assert!(args.windows(2).any(|w| w == ["-c:v", expected_enc]));
            assert!(args.windows(2).any(|w| w == ["-qp", "20"]));
            assert!(!args.iter().any(|a| a == "-crf"));
        }
    }

    #[test]
    fn exporter_rejects_missing_binary_and_not_started() {
        let cfg = sample_config(ExportCodec::H264, false, "mp4");
        let mut exporter =
            FfmpegSequenceExporter::with_binary(cfg, "/nonexistent/vpaint-ffmpeg-missing");

        let frame = sample_rgba_frame(1280, 720, 1280 * 720 * 4);
        assert!(matches!(
            exporter.encode_video(&frame),
            Err(MediaError::EncoderNotStarted)
        ));
        assert!(matches!(
            exporter.finish(),
            Err(MediaError::EncoderNotStarted)
        ));

        let err = exporter
            .begin(&sample_probe(1280, 720))
            .expect_err("missing binary should fail");
        assert!(matches!(err, MediaError::BackendUnavailable(_)));
    }

    #[test]
    fn build_audio_mux_args_mp4_uses_aac_and_faststart() {
        let mut cfg = sample_config(ExportCodec::H264, false, "mp4");
        cfg.sample_rate = 48_000;
        cfg.audio_channels = 2;
        let args =
            build_audio_mux_args(Path::new("/tmp/vid.mp4"), Path::new("/tmp/aud.f32le"), &cfg);
        assert_eq!(
            args,
            vec![
                "-y",
                "-i",
                "/tmp/vid.mp4",
                "-f",
                "f32le",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-i",
                "/tmp/aud.f32le",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-shortest",
                "-movflags",
                "+faststart",
                "/tmp/out.mp4",
            ]
        );
    }

    #[test]
    fn build_audio_mux_args_webm_uses_libopus() {
        let mut vp9_cfg = sample_config(ExportCodec::Vp9, false, "webm");
        vp9_cfg.sample_rate = 44_100;
        vp9_cfg.audio_channels = 1;
        let vp9_args = build_audio_mux_args(
            Path::new("/tmp/vid.webm"),
            Path::new("/tmp/aud.f32le"),
            &vp9_cfg,
        );
        assert_eq!(
            vp9_args,
            vec![
                "-y",
                "-i",
                "/tmp/vid.webm",
                "-f",
                "f32le",
                "-ar",
                "44100",
                "-ac",
                "1",
                "-i",
                "/tmp/aud.f32le",
                "-c:v",
                "copy",
                "-c:a",
                "libopus",
                "-b:a",
                "192k",
                "-shortest",
                "/tmp/out.webm",
            ]
        );

        // Case-insensitive .WEBM extension forces libopus even with H.264 codec.
        let ext_cfg = sample_config(ExportCodec::H264, false, "WEBM");
        let ext_args = build_audio_mux_args(
            Path::new("/tmp/vid.WEBM"),
            Path::new("/tmp/aud.f32le"),
            &ext_cfg,
        );
        assert!(ext_args.windows(2).any(|w| w == ["-c:a", "libopus"]));
        assert!(!ext_args.iter().any(|a| a == "-movflags"));
    }

    #[cfg(unix)]
    #[test]
    fn exporter_rejects_bad_buffer_size() {
        let cfg = ExportConfig {
            output_path: PathBuf::from("/dev/null"),
            width: 4,
            height: 2,
            fps_num: 30,
            fps_den: 1,
            codec: ExportCodec::H264,
            crf: 23,
            hw_vaapi: false,
            include_audio: false,
            sample_rate: 48_000,
            audio_channels: 2,
        };
        let mut exporter = FfmpegSequenceExporter::new(cfg);
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn cat");
        exporter.stdin = child.stdin.take();
        exporter.stderr_thread = child.stderr.take().map(spawn_stderr_reader);
        exporter.child = Some(child);

        let bad_frame = sample_rgba_frame(4, 2, 16);
        let err = exporter
            .encode_video(&bad_frame)
            .expect_err("bad buffer size should fail");
        assert_eq!(
            err,
            MediaError::BufferSizeMismatch {
                expected: 32,
                actual: 16
            }
        );

        let good_frame = sample_rgba_frame(4, 2, 32);
        exporter.encode_video(&good_frame).expect("good frame");
        assert_eq!(exporter.frames_written(), 1);
        exporter.finish().expect("finish cat");
    }

    #[cfg(unix)]
    #[test]
    fn encode_audio_buffers_pcm_f32le_and_cleans_up_temp_files() {
        let output_path = std::env::temp_dir().join(format!(
            "vpaint-export-audio-test-{}-{}.mp4",
            std::process::id(),
            TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let cfg = ExportConfig {
            output_path: output_path.clone(),
            width: 4,
            height: 2,
            fps_num: 30,
            fps_den: 1,
            codec: ExportCodec::H264,
            crf: 23,
            hw_vaapi: false,
            include_audio: true,
            sample_rate: 48_000,
            audio_channels: 2,
        };

        let mut exporter =
            FfmpegSequenceExporter::with_binary(cfg, "/nonexistent/vpaint-ffmpeg-missing");
        let (video_temp, audio_temp) = exporter.make_temp_paths();
        fs::write(&video_temp, b"video").expect("create temp video");
        let audio_writer = BufWriter::new(File::create(&audio_temp).expect("create temp audio"));
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn cat");
        exporter.stdin = child.stdin.take();
        exporter.stderr_thread = child.stderr.take().map(spawn_stderr_reader);
        exporter.child = Some(child);
        exporter.video_temp_path = Some(video_temp.clone());
        exporter.audio_temp_path = Some(audio_temp.clone());
        exporter.audio_writer = Some(audio_writer);

        let samples = [-0.5_f32, 0.25, 0.75, -1.0];
        exporter.encode_audio(&samples).expect("encode_audio");
        assert_eq!(exporter.audio_bytes_written, (samples.len() * 4) as u64);

        exporter
            .audio_writer
            .as_mut()
            .expect("writer present")
            .flush()
            .expect("flush pcm");
        let written = fs::read(&audio_temp).expect("read temp pcm");
        let expected: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(written, expected);

        // finish() fails because mux binary is missing, but temp files must still be removed.
        let err = exporter
            .finish()
            .expect_err("missing mux binary should fail");
        assert!(matches!(err, MediaError::BackendUnavailable(_)));
        assert!(!video_temp.exists(), "video temp file must be cleaned up");
        assert!(!audio_temp.exists(), "audio temp file must be cleaned up");
        let _ = fs::remove_file(&output_path);

        // Dropping an active exporter must also clean up temp files.
        let mut drop_exporter = FfmpegSequenceExporter::new(ExportConfig {
            output_path,
            include_audio: true,
            ..ExportConfig::default()
        });
        let (drop_vid, drop_aud) = drop_exporter.make_temp_paths();
        fs::write(&drop_vid, b"v").expect("create drop temp video");
        fs::write(&drop_aud, b"a").expect("create drop temp audio");
        drop_exporter.video_temp_path = Some(drop_vid.clone());
        drop_exporter.audio_temp_path = Some(drop_aud.clone());
        drop(drop_exporter);
        assert!(
            !drop_vid.exists(),
            "video temp file must be cleaned up on drop"
        );
        assert!(
            !drop_aud.exists(),
            "audio temp file must be cleaned up on drop"
        );
    }
}
