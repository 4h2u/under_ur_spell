use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/vpaint.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = match env::var_os("CARGO_MANIFEST_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => return,
    };
    let out_dir = match env::var_os("OUT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => return,
    };

    let ico_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("vpaint.ico");
    let ico_path = fs::canonicalize(&ico_path).unwrap_or(ico_path);
    if !ico_path.is_file() {
        println!(
            "cargo:warning=Windows icon not found at {}; building without embedded .exe icon",
            ico_path.display()
        );
        return;
    }

    // Strip Win32 extended-length prefix (\\?\) which rc.exe / windres reject in .rc paths.
    let ico_str = ico_path.to_string_lossy();
    let clean_ico = ico_str.strip_prefix(r"\\?\").unwrap_or(&ico_str);
    let escaped_ico = clean_ico.replace('\\', "\\\\");

    let rc_path = out_dir.join("vpaint_icon.rc");
    let res_path = out_dir.join("vpaint_icon.res");
    let rc_contents = format!("1 ICON \"{escaped_ico}\"\n");
    if let Err(err) = fs::write(&rc_path, rc_contents) {
        println!("cargo:warning=Failed to write {}: {err}", rc_path.display());
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let compiled = if target_env == "gnu" {
        compile_with_windres(&rc_path, &res_path)
    } else {
        compile_with_rc(&rc_path, &res_path) || compile_with_windres(&rc_path, &res_path)
    };

    if compiled && res_path.is_file() {
        println!("cargo:rustc-link-arg-bin=vpaint={}", res_path.display());
    } else {
        println!(
            "cargo:warning=No Windows resource compiler (rc.exe / llvm-rc / windres) found; vpaint.exe will use the default Windows icon"
        );
    }
}

fn compile_with_rc(rc_path: &Path, res_path: &Path) -> bool {
    let mut candidates: Vec<PathBuf> = vec![PathBuf::from("rc.exe"), PathBuf::from("llvm-rc.exe")];
    if let Some(sdk_rc) = find_windows_sdk_rc() {
        candidates.push(sdk_rc);
    }
    for tool in candidates {
        let status = Command::new(&tool)
            .arg("/nologo")
            .arg("/fo")
            .arg(res_path)
            .arg(rc_path)
            .status();
        if matches!(status, Ok(s) if s.success()) {
            return true;
        }
    }
    false
}

fn compile_with_windres(rc_path: &Path, res_path: &Path) -> bool {
    for tool in ["windres", "x86_64-w64-mingw32-windres"] {
        let status = Command::new(tool)
            .arg("-i")
            .arg(rc_path)
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(res_path)
            .status();
        if matches!(status, Ok(s) if s.success()) {
            return true;
        }
    }
    false
}

fn find_windows_sdk_rc() -> Option<PathBuf> {
    let pf86 = env::var_os("ProgramFiles(x86)")
        .or_else(|| env::var_os("ProgramFiles"))
        .map(PathBuf::from)?;
    let kits_bin = pf86.join("Windows Kits").join("10").join("bin");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    // Check versioned SDK directories in descending order (newest SDK first).
    let mut versions: Vec<PathBuf> = fs::read_dir(&kits_bin)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_dir())
        .collect();
    versions.sort();
    versions.reverse();

    for ver in versions {
        let candidate = ver.join(arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let fallback = kits_bin.join(arch).join("rc.exe");
    fallback.is_file().then_some(fallback)
}
