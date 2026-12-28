use std::process::Command;

fn pkg_config_output(args: &[&str]) -> Option<String> {
    let output = Command::new("pkg-config").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn apply_cflags(build: &mut cc::Build, cflags: &str) {
    let mut tokens = cflags.split_whitespace();
    while let Some(tok) = tokens.next() {
        if let Some(path) = tok.strip_prefix("-I") {
            if !path.is_empty() {
                build.include(path);
            } else if let Some(next_path) = tokens.next() {
                build.include(next_path);
            }
        } else if let Some(def) = tok.strip_prefix("-D") {
            if let Some((key, val)) = def.split_once('=') {
                build.define(key, Some(val));
            } else if !def.is_empty() {
                build.define(def, None);
            }
        }
    }
}

fn emit_libs(libs: &str) {
    for tok in libs.split_whitespace() {
        if let Some(dir) = tok.strip_prefix("-L") {
            if !dir.is_empty() {
                println!("cargo:rustc-link-search=native={dir}");
            }
        } else if let Some(lib) = tok.strip_prefix("-l")
            && !lib.is_empty()
        {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
}

fn main() {
    println!("cargo::rustc-check-cfg=cfg(vpaint_ffmpeg_native)");
    println!("cargo::rustc-check-cfg=cfg(vpaint_libva_native)");
    println!("cargo:rerun-if-changed=native/ffmpeg_shim.h");
    println!("cargo:rerun-if-changed=native/ffmpeg_shim.c");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }

    let ffmpeg_pkgs = &["libavformat", "libavcodec", "libavutil"];
    let Some(ffmpeg_cflags) =
        pkg_config_output(&["--cflags", ffmpeg_pkgs[0], ffmpeg_pkgs[1], ffmpeg_pkgs[2]])
    else {
        return;
    };
    let Some(ffmpeg_libs) =
        pkg_config_output(&["--libs", ffmpeg_pkgs[0], ffmpeg_pkgs[1], ffmpeg_pkgs[2]])
    else {
        return;
    };

    let mut build = cc::Build::new();
    build
        .file("native/ffmpeg_shim.c")
        .include("native")
        .std("c11")
        .flag_if_supported("-Wall")
        .flag_if_supported("-Wextra");

    apply_cflags(&mut build, &ffmpeg_cflags);

    let libva_cflags = pkg_config_output(&["--cflags", "libva"]);
    let libva_libs = pkg_config_output(&["--libs", "libva"]);
    let has_libva = libva_cflags.is_some() && libva_libs.is_some();

    if let Some(cflags) = libva_cflags.as_deref()
        && has_libva
    {
        apply_cflags(&mut build, cflags);
        build.define("VPAINT_LIBVA_NATIVE", Some("1"));
    }

    build.compile("vpaint_ffmpeg_shim");

    emit_libs(&ffmpeg_libs);
    println!("cargo:rustc-cfg=vpaint_ffmpeg_native");

    if let Some(libs) = libva_libs.as_deref()
        && has_libva
    {
        emit_libs(libs);
        println!("cargo:rustc-cfg=vpaint_libva_native");
    }
}
