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
