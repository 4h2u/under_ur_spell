//! Persistent JSON-lines interactive MobileSAM segmentation worker.
//!
//! Keeps the encoder and decoder sessions loaded across repeated clicks, box
//! drags, and mask-candidate switches so the image is encoded only once per
//! layer revision.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};

use crate::effects_onnx::{EncodedSegmentImage, decode_segment_masks, encode_segment_image};
use crate::image_ops::{FixtureKind, ModelKind, fixture_segment_mask, read_model_kind};
use crate::{DevicePreference, RgbaImage, SidecarError, check_dimensions, ort_backend, read_png, reject_remote, write_png_atomic};

enum WorkerBackend {
    Fixture,
    Onnx {
        encoder: ort_backend::Session,
        enc_desc: String,
        decoder: ort_backend::Session,
        dec_desc: String,
    },
}

enum CachedImage {
    None,
    Fixture(RgbaImage),
    Onnx(EncodedSegmentImage),
}

pub fn run_interactive_segment(
    model: &Path,
    decoder: &Path,
    device: DevicePreference,
    threads: i32,
) -> Result<(), SidecarError> {
    reject_remote(model)?;
    reject_remote(decoder)?;

    let kind = read_model_kind(model)?;
    let (backend, neural) = match kind {
        ModelKind::Fixture(FixtureKind::SegmentCircle) => (WorkerBackend::Fixture, false),
        ModelKind::Fixture(_) => {
            return Err(SidecarError::Model(
                "interactive segment fixture must be segment-circle".into(),
            ));
        }
        ModelKind::Onnx => {
            #[cfg(not(target_os = "windows"))]
            if device == DevicePreference::Gpu {
                return Err(SidecarError::Runtime(
                    "ONNX Runtime 1.32 CPU EP has no GPU support; use --device auto or --device cpu".into(),
                ));
            }
            let prefer_gpu = cfg!(target_os = "windows") && device != DevicePreference::Cpu;
            let enc = ort_backend::Session::open_with_device(model, threads, prefer_gpu)?;
            let enc_desc = enc.describe()?;
            let dec = ort_backend::Session::open_with_device(decoder, threads, prefer_gpu)?;
            let dec_desc = dec.describe()?;
            (
                WorkerBackend::Onnx {
                    encoder: enc,
                    enc_desc,
                    decoder: dec,
                    dec_desc,
                },
                true,
            )
        }
        ModelKind::Ncnn { .. } => {
            return Err(SidecarError::Model(
                "interactive segment requires ONNX MobileSAM models, not ncnn".into(),
            ));
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    write_json_line(
        &mut writer,
        &json!({
            "ok": true,
            "ready": true,
            "protocol": 1,
            "neural": neural
        }),
    )?;

    run_interactive_loop(&backend, &mut reader, &mut writer)
}

fn run_interactive_loop(
    backend: &WorkerBackend,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
) -> Result<(), SidecarError> {
    let mut cached = CachedImage::None;
    let mut last_low_res: Option<Vec<f32>> = None;
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|err| SidecarError::Runtime(format!("stdin read failed: {err}")))?;
        if n == 0 {
            return Ok(());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                write_json_line(
                    writer,
                    &json!({ "ok": false, "error": format!("invalid JSON: {err}") }),
                )?;
                continue;
            }
        };
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or("");
        match cmd {
            "ping" => {
                write_json_line(writer, &json!({ "ok": true, "cmd": "ping" }))?;
            }
            "quit" => {
                write_json_line(writer, &json!({ "ok": true, "cmd": "quit" }))?;
                return Ok(());
            }
            "encode" => match handle_encode(backend, &req, &mut cached) {
                Ok(resp) => {
                    last_low_res = None;
                    write_json_line(writer, &resp)?;
                }
                Err(err) => {
                    write_json_line(writer, &json!({ "ok": false, "error": err.to_string() }))?;
                }
            },
            "decode" => match handle_decode(backend, &req, &cached, &mut last_low_res) {
                Ok(resp) => {
                    write_json_line(writer, &resp)?;
                }
                Err(err) => {
                    write_json_line(writer, &json!({ "ok": false, "error": err.to_string() }))?;
                }
            },
            other => {
                write_json_line(
                    writer,
                    &json!({ "ok": false, "error": format!("unknown cmd '{other}'") }),
                )?;
            }
        }
    }
}

fn handle_encode(
    backend: &WorkerBackend,
    req: &Value,
    cached: &mut CachedImage,
) -> Result<Value, SidecarError> {
    let input_raw = req
        .get("input")
        .and_then(Value::as_str)
        .ok_or_else(|| SidecarError::Usage("encode requires 'input' path".into()))?;
    let input_path = PathBuf::from(input_raw);
    reject_remote(&input_path)?;
    let image = read_png(&input_path)?;
    let (width, height) = image.dimensions();
    check_dimensions(width, height)?;
    let started = Instant::now();
    match backend {
        WorkerBackend::Fixture => {
            *cached = CachedImage::Fixture(image);
        }
        WorkerBackend::Onnx {
            encoder, enc_desc, ..
        } => {
            let encoded = encode_segment_image(encoder, enc_desc, &image)?;
            *cached = CachedImage::Onnx(encoded);
        }
    }
    Ok(json!({
        "ok": true,
        "cmd": "encode",
        "width": width,
        "height": height,
        "encode_ms": started.elapsed().as_millis() as u64,
    }))
}

fn handle_decode(
    backend: &WorkerBackend,
    req: &Value,
    cached: &CachedImage,
    last_low_res: &mut Option<Vec<f32>>,
) -> Result<Value, SidecarError> {
    let output_raw = req
        .get("output")
        .and_then(Value::as_str)
        .ok_or_else(|| SidecarError::Usage("decode requires 'output' path".into()))?;
    let output_path = PathBuf::from(output_raw);
    reject_remote(&output_path)?;
    let pts_val = req
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| SidecarError::Usage("decode requires 'points' array".into()))?;
    let mut points = Vec::with_capacity(pts_val.len());
    for entry in pts_val {
        let arr = entry
            .as_array()
            .ok_or_else(|| SidecarError::Usage("each point must be [x, y, label]".into()))?;
        if arr.len() < 3 {
            return Err(SidecarError::Usage("each point must be [x, y, label]".into()));
        }
        let x = arr[0]
            .as_f64()
            .ok_or_else(|| SidecarError::Usage("point x must be a number".into()))? as f32;
        let y = arr[1]
            .as_f64()
            .ok_or_else(|| SidecarError::Usage("point y must be a number".into()))? as f32;
        let label = arr[2]
            .as_f64()
            .ok_or_else(|| SidecarError::Usage("point label must be a number".into()))? as f32;
        if !x.is_finite() || !y.is_finite() || !label.is_finite() {
            return Err(SidecarError::Usage("point values must be finite".into()));
        }
        points.push((x, y, label));
    }
    if points.is_empty() {
        return Err(SidecarError::Usage(
            "decode requires at least one point".into(),
        ));
    }
    let mask_index = req
        .get("mask_index")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let granularity = match req.get("granularity").and_then(Value::as_str) {
        Some(raw) => crate::MaskGranularity::parse(raw)
            .map_err(|e| SidecarError::Usage(e.0))?,
        None => crate::MaskGranularity::Auto,
    };
    let use_prev_mask = req
        .get("use_prev_mask")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let started = Instant::now();
    let (mask, mask_count, selected_index, ious) = match (backend, cached) {
        (_, CachedImage::None) => {
            return Err(SidecarError::Usage(
                "decode called before encode".into(),
            ));
        }
        (WorkerBackend::Fixture, CachedImage::Fixture(img)) => {
            fixture_segment_mask(img, &points, mask_index, granularity)
        }
        (
            WorkerBackend::Onnx {
                decoder, dec_desc, ..
            },
            CachedImage::Onnx(encoded),
        ) => {
            let prev = if use_prev_mask {
                last_low_res.as_deref()
            } else {
                None
            };
            let decoded = decode_segment_masks(
                decoder,
                dec_desc,
                encoded,
                &points,
                mask_index,
                granularity,
                prev,
            )?;
            *last_low_res = decoded.low_res_mask;
            (
                decoded.mask,
                decoded.mask_count,
                decoded.selected_index,
                decoded.ious,
            )
        }
        _ => {
            return Err(SidecarError::Runtime(
                "interactive worker cache state mismatch".into(),
            ));
        }
    };
    write_png_atomic(&output_path, &mask)?;
    Ok(json!({
        "ok": true,
        "cmd": "decode",
        "mask_count": mask_count,
        "selected_index": selected_index,
        "ious": ious,
        "decode_ms": started.elapsed().as_millis() as u64,
    }))
}

fn write_json_line(writer: &mut impl Write, value: &Value) -> Result<(), SidecarError> {
    let text = serde_json::to_string(value)
        .map_err(|err| SidecarError::Runtime(format!("json encode failed: {err}")))?;
    writeln!(writer, "{text}")
        .map_err(|err| SidecarError::Runtime(format!("stdout write failed: {err}")))?;
    writer
        .flush()
        .map_err(|err| SidecarError::Runtime(format!("stdout flush failed: {err}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::io::Cursor;

    #[test]
    fn interactive_fixture_protocol_encode_decode_multi_mask_and_box() {
        let dir = std::env::temp_dir().join(format!(
            "vpaint-interactive-seg-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let in_path = dir.join("in.png");
        let out0 = dir.join("out0.png");
        let out1 = dir.join("out1.png");
        let out_box = dir.join("out_box.png");

        let img = RgbaImage::from_pixel(40, 40, Rgba([120, 140, 160, 255]));
        img.save(&in_path).unwrap();

        let script = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n",
            json!({"cmd": "ping"}),
            json!({"cmd": "decode", "points": [[20, 20, 1]], "output": out0}),
            json!({"cmd": "encode", "input": in_path}),
            json!({"cmd": "decode", "points": [[20, 20, 1]], "output": out0, "mask_index": 0}),
            json!({"cmd": "decode", "points": [[20, 20, 1]], "output": out1, "mask_index": 1}),
            json!({"cmd": "decode", "points": [[8, 8, 2], [32, 32, 3]], "output": out_box}),
        );
        let mut reader = Cursor::new(script.as_bytes());
        let mut out_bytes = Vec::new();
        run_interactive_loop(&WorkerBackend::Fixture, &mut reader, &mut out_bytes).unwrap();
        let replies: Vec<Value> = String::from_utf8(out_bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), 6);
        assert_eq!(replies[0]["ok"], true);
        assert_eq!(replies[1]["ok"], false); // decode before encode
        assert_eq!(replies[2]["ok"], true);
        assert_eq!(replies[2]["width"], 40);
        assert_eq!(replies[3]["ok"], true);
        assert_eq!(replies[3]["mask_count"], 3);
        assert_eq!(replies[3]["selected_index"], 0);
        assert_eq!(replies[4]["selected_index"], 1);
        assert_eq!(replies[5]["ok"], true);
        assert!(out0.is_file() && out1.is_file() && out_box.is_file());

        let m0 = read_png(&out0).unwrap();
        let m1 = read_png(&out1).unwrap();
        let c0: usize = m0.pixels().filter(|p| p.0[3] > 128).count();
        let c1: usize = m1.pixels().filter(|p| p.0[3] > 128).count();
        assert!(c1 < c0, "candidate 1 should be smaller than candidate 0");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
