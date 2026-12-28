use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_vpaint-ai-sidecar"))
}

fn temp() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "vpaint-sidecar-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn argv_contract_fixture_inpaint_and_rejects_bad_input() {
    let dir = temp();
    let input = dir.join("in.png");
    let mask = dir.join("mask.png");
    let output = dir.join("out.png");
    let model = dir.join("model.txt");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([4, 5, 6, 7]))
        .save(&input)
        .unwrap();
    let mut mask_img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255]));
    mask_img.put_pixel(0, 0, image::Rgba([255, 255, 255, 255]));
    mask_img.save(&mask).unwrap();
    fs::write(
        &model,
        "vpaint-ai-fixture\nkind=inpaint-solid\ncolor=9,8,7\n",
    )
    .unwrap();
    let ok = Command::new(bin())
        .args([
            "--effect",
            "inpaint",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
            "--mask",
            mask.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let written = image::open(&output).unwrap().to_rgba8();
    assert_eq!(written.dimensions(), (2, 2));
    assert_eq!(written.get_pixel(0, 0).0, [9, 8, 7, 7]);
    assert_eq!(written.get_pixel(1, 1).0, [4, 5, 6, 7]);

    let missing = Command::new(bin())
        .args([
            "--effect",
            "inpaint",
            "--input",
            input.to_str().unwrap(),
            "--output",
            dir.join("missing-out.png").to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("mask"));

    fs::write(dir.join("bad.png"), b"not a png").unwrap();
    let bad = Command::new(bin())
        .args([
            "--effect",
            "matte",
            "--input",
            dir.join("bad.png").to_str().unwrap(),
            "--output",
            dir.join("bad-out.png").to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn timeout_stops_a_sleeping_fixture() {
    let dir = temp();
    let input = dir.join("in.png");
    image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 1, 1, 1]))
        .save(&input)
        .unwrap();
    fs::write(
        dir.join("sleep.txt"),
        "vpaint-ai-fixture\nkind=sleep\nseconds=30\n",
    )
    .unwrap();
    let started = Instant::now();
    let status = Command::new(bin())
        .args([
            "--effect",
            "matte",
            "--input",
            input.to_str().unwrap(),
            "--output",
            dir.join("out.png").to_str().unwrap(),
            "--model",
            dir.join("sleep.txt").to_str().unwrap(),
            "--timeout",
            "1",
        ])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(124));
    assert!(started.elapsed().as_secs() < 5);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn argv_contract_fixture_upscale_2x() {
    let dir = temp();
    let input = dir.join("in.png");
    let output = dir.join("out.png");
    let model = dir.join("model.txt");
    let mut img = image::RgbaImage::new(4, 3);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = image::Rgba([(x * 50) as u8, (y * 70) as u8, 100, 200]);
    }
    img.save(&input).unwrap();
    fs::write(
        &model,
        "vpaint-ai-fixture\nkind=upscale-nearest\nfactor=2\n",
    )
    .unwrap();
    let out = Command::new(bin())
        .args([
            "--effect",
            "upscale",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
            "--scale",
            "2",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let written = image::open(&output).unwrap().to_rgba8();
    assert_eq!(written.dimensions(), (8, 6));
    assert_eq!(written.get_pixel(0, 0).0, [0, 0, 100, 200]);
    assert_eq!(written.get_pixel(7, 5).0, [150, 140, 100, 200]);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn argv_contract_fixture_segment_with_decoder_and_points() {
    let dir = temp();
    let input = dir.join("in.png");
    let output = dir.join("out.png");
    let model = dir.join("enc.txt");
    let decoder = dir.join("dec.txt");
    image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 40, 60, 255]))
        .save(&input)
        .unwrap();
    fs::write(&model, "vpaint-ai-fixture\nkind=segment-circle\n").unwrap();
    fs::write(&decoder, "unused-by-fixture").unwrap();
    let out = Command::new(bin())
        .args([
            "--effect",
            "segment",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
            "--decoder",
            decoder.to_str().unwrap(),
            "--points",
            "8,8,1",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let written = image::open(&output).unwrap().to_rgba8();
    assert_eq!(written.dimensions(), (16, 16));
    let center = written.get_pixel(8, 8).0;
    let corner = written.get_pixel(0, 0).0;
    assert_eq!(center[0], center[3]);
    assert_eq!(corner[0], corner[3]);
    assert!(center[3] > 200, "center={center:?}");
    assert!(corner[3] < 20, "corner={corner:?}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn argv_contract_fixture_lineart_edges() {
    let dir = temp();
    let input = dir.join("in.png");
    let output = dir.join("out.png");
    let model = dir.join("model.txt");
    let mut img = image::RgbaImage::from_pixel(10, 10, image::Rgba([0, 0, 0, 180]));
    for y in 0..10 {
        for x in 5..10 {
            img.put_pixel(x, y, image::Rgba([255, 255, 255, 180]));
        }
    }
    img.save(&input).unwrap();
    fs::write(&model, "vpaint-ai-fixture\nkind=lineart-edges\n").unwrap();
    let out = Command::new(bin())
        .args([
            "--effect",
            "lineart",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let written = image::open(&output).unwrap().to_rgba8();
    assert_eq!(written.dimensions(), (10, 10));
    assert_eq!(written.get_pixel(0, 5).0[3], 180);
    assert!(written.get_pixel(0, 5).0[0] > 240);
    assert!(written.get_pixel(5, 5).0[0] < 40);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn argv_contract_fixture_depth_map_and_bokeh() {
    let dir = temp();
    let input = dir.join("in.png");
    let out_map = dir.join("map.png");
    let out_blur = dir.join("blur.png");
    let model = dir.join("model.txt");
    let mut img = image::RgbaImage::new(16, 8);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let v = if x % 2 == 0 { 255 } else { 0 };
        *px = image::Rgba([v, v, v, if y < 4 { 255 } else { 150 }]);
    }
    img.save(&input).unwrap();
    fs::write(&model, "vpaint-ai-fixture\nkind=depth-gradient\n").unwrap();

    let res_map = Command::new(bin())
        .args([
            "--effect",
            "depth",
            "--input",
            input.to_str().unwrap(),
            "--output",
            out_map.to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res_map.status.success(),
        "{}",
        String::from_utf8_lossy(&res_map.stderr)
    );
    let map = image::open(&out_map).unwrap().to_rgba8();
    assert_eq!(map.dimensions(), (16, 8));
    assert_eq!(map.get_pixel(0, 0).0, [0, 0, 0, 255]);
    assert_eq!(map.get_pixel(15, 7).0, [255, 255, 255, 150]);

    let res_blur = Command::new(bin())
        .args([
            "--effect",
            "depth",
            "--input",
            input.to_str().unwrap(),
            "--output",
            out_blur.to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
            "--depth-blur",
            "8",
            "--focus",
            "0.0",
        ])
        .output()
        .unwrap();
    assert!(
        res_blur.status.success(),
        "{}",
        String::from_utf8_lossy(&res_blur.stderr)
    );
    let blurred = image::open(&out_blur).unwrap().to_rgba8();
    assert_eq!(blurred.dimensions(), (16, 8));
    assert_eq!(blurred.get_pixel(0, 0).0, [255, 255, 255, 255]);
    let far = blurred.get_pixel(15, 0).0;
    assert!(
        far[0] > 40 && far[0] < 220,
        "expected blurred far pixel, got {far:?}"
    );
    assert_eq!(blurred.get_pixel(15, 7).0[3], 150);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn argv_contract_fixture_deblur_and_face_restore() {
    let dir = temp();
    let input = dir.join("in.png");
    let out_deblur = dir.join("deblur.png");
    let out_face = dir.join("face.png");
    let model_deblur = dir.join("deblur.txt");
    let model_face = dir.join("face.txt");
    let mut img = image::RgbaImage::from_pixel(6, 6, image::Rgba([100, 120, 140, 210]));
    img.put_pixel(3, 3, image::Rgba([160, 120, 140, 210]));
    img.save(&input).unwrap();
    fs::write(&model_deblur, "vpaint-ai-fixture\nkind=deblur-pass\n").unwrap();
    fs::write(&model_face, "vpaint-ai-fixture\nkind=face-restore-pass\n").unwrap();

    let res_d = Command::new(bin())
        .args([
            "--effect",
            "deblur",
            "--input",
            input.to_str().unwrap(),
            "--output",
            out_deblur.to_str().unwrap(),
            "--model",
            model_deblur.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res_d.status.success(),
        "{}",
        String::from_utf8_lossy(&res_d.stderr)
    );
    let deblurred = image::open(&out_deblur).unwrap().to_rgba8();
    assert_eq!(deblurred.dimensions(), (6, 6));
    assert_eq!(deblurred.get_pixel(3, 3).0[3], 210);
    assert!(deblurred.get_pixel(3, 3).0[0] > 160);

    let res_f = Command::new(bin())
        .args([
            "--effect",
            "face-restore",
            "--input",
            input.to_str().unwrap(),
            "--output",
            out_face.to_str().unwrap(),
            "--model",
            model_face.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res_f.status.success(),
        "{}",
        String::from_utf8_lossy(&res_f.stderr)
    );
    let restored = image::open(&out_face).unwrap().to_rgba8();
    assert_eq!(restored, img);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn argv_contract_fixture_interpolate_and_rejects_bad_flags() {
    let dir = temp();
    let input = dir.join("in0.png");
    let input2 = dir.join("in1.png");
    let output = dir.join("out.png");
    let model = dir.join("model.txt");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 100, 200, 100]))
        .save(&input)
        .unwrap();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 100, 0, 200]))
        .save(&input2)
        .unwrap();
    fs::write(&model, "vpaint-ai-fixture\nkind=interpolate-blend\n").unwrap();

    let res = Command::new(bin())
        .args([
            "--effect",
            "interpolate",
            "--input",
            input.to_str().unwrap(),
            "--input2",
            input2.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
            "--timestep",
            "0.25",
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let blended = image::open(&output).unwrap().to_rgba8();
    assert_eq!(blended.dimensions(), (4, 4));
    assert_eq!(blended.get_pixel(0, 0).0, [50, 100, 150, 125]);

    for bad_args in [
        vec!["--effect", "upscale", "--scale", "3"],
        vec!["--effect", "interpolate", "--timestep", "nan"],
        vec!["--effect", "depth", "--depth-blur", "inf"],
        vec!["--effect", "depth", "--focus", "abc"],
    ] {
        let out = Command::new(bin()).args(bad_args).output().unwrap();
        assert!(!out.status.success());
    }
    let _ = fs::remove_dir_all(dir);
}
