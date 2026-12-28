fn main() {
    println!("cargo:rerun-if-env-changed=ORT_ROOT");
    println!("cargo:rerun-if-env-changed=NCNN_ROOT");
    println!("cargo:rerun-if-env-changed=VULKAN_SDK");
    println!("cargo:rerun-if-changed=native/ort_runner.c");
    println!("cargo:rerun-if-changed=native/ort_runner.h");
    println!("cargo:rerun-if-changed=native/ncnn_runner.cpp");
    println!("cargo:rerun-if-changed=native/ncnn_runner.h");
    println!("cargo:rerun-if-changed=native/ncnn_stub.c");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let is_windows = target_os == "windows";

    if std::env::var("CARGO_FEATURE_ORT").is_err() {
        cc::Build::new()
            .file("native/ort_stub.c")
            .include("native")
            .warnings(true)
            .compile("vpaint_ort_runner");
    } else {
        let root = std::env::var("ORT_ROOT").unwrap_or_else(|_| {
            panic!(
                "ORT_ROOT must point at an extracted official ONNX Runtime CPU package \
                 (onnxruntime-linux-x64-1.32.0 or onnxruntime-win-x64-1.32.0). This build does not download it."
            )
        });
        let include = format!("{root}/include");
        let lib_name = if is_windows {
            "onnxruntime.dll"
        } else {
            "libonnxruntime.so.1.32.0"
        };
        let blob = format!("{root}/lib/{lib_name}");
        if !std::path::Path::new(&include)
            .join("onnxruntime_c_api.h")
            .is_file()
        {
            panic!("ORT_ROOT={root} has no include/onnxruntime_c_api.h");
        }
        if !std::path::Path::new(&blob).is_file() {
            panic!("ORT_ROOT={root} has no lib/{lib_name}");
        }
        cc::Build::new()
            .file("native/ort_runner.c")
            .include("native")
            .include(&include)
            .warnings(true)
            .extra_warnings(true)
            .compile("vpaint_ort_runner");
        if !is_windows {
            println!("cargo:rustc-link-lib=dylib=dl");
        }
        // Embedded into the executable and loaded dynamically after extract. Not linked, so the
        // installer can ship one file. This build script does not download the library.
        println!("cargo:rustc-env=VPAINT_ORT_BLOB={blob}");
    }

    if std::env::var("CARGO_FEATURE_NCNN").is_err() {
        cc::Build::new()
            .file("native/ncnn_stub.c")
            .include("native")
            .warnings(true)
            .compile("vpaint_ncnn_runner");
    } else {
        let root = std::env::var("NCNN_ROOT").unwrap_or_else(|_| {
            panic!(
                "NCNN_ROOT must point at an installed ncnn-vulkan prefix \
                 (with include/ncnn/net.h and lib/ncnn). This build does not download it."
            )
        });
        let include = format!("{root}/include");
        let libdir = format!("{root}/lib");
        if !std::path::Path::new(&include).join("ncnn/net.h").is_file() {
            panic!("NCNN_ROOT={root} has no include/ncnn/net.h");
        }
        let static_lib = std::path::Path::new(&libdir).join("libncnn.a").is_file()
            || std::path::Path::new(&libdir).join("ncnn.lib").is_file();
        let shared_lib = std::path::Path::new(&libdir).join("libncnn.so").is_file()
            || std::path::Path::new(&libdir).join("ncnn.dll").is_file();
        if !static_lib && !shared_lib {
            panic!("NCNN_ROOT={root} has neither a static nor shared ncnn library in lib/");
        }
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .file("native/ncnn_runner.cpp")
            .include("native")
            .include(&include)
            .warnings(true)
            .compile("vpaint_ncnn_runner");
        println!("cargo:rustc-link-search=native={libdir}");
        if static_lib {
            println!("cargo:rustc-link-lib=static=ncnn");
            if is_windows {
                for lib in [
                    "glslang",
                    "SPIRV",
                    "MachineIndependent",
                    "GenericCodeGen",
                    "OSDependent",
                    "OGLCompiler",
                    "SPIRV-Tools",
                    "SPIRV-Tools-opt",
                    "glslang-default-resource-limits",
                ] {
                    if std::path::Path::new(&libdir)
                        .join(format!("{lib}.lib"))
                        .is_file()
                    {
                        println!("cargo:rustc-link-lib=static={lib}");
                    }
                }
                if let Ok(vulkan_sdk) = std::env::var("VULKAN_SDK") {
                    let vulkan_sdk = vulkan_sdk.trim();
                    if !vulkan_sdk.is_empty() {
                        println!("cargo:rustc-link-search=native={vulkan_sdk}/Lib");
                    }
                }
                println!("cargo:rustc-link-lib=dylib=vulkan-1");
                if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
                    println!("cargo:rustc-link-lib=dylib=vcomp");
                }
            } else {
                println!("cargo:rustc-link-lib=dylib=stdc++");
                println!("cargo:rustc-link-lib=dylib=gomp");
                println!("cargo:rustc-link-lib=dylib=vulkan");
                println!("cargo:rustc-link-lib=dylib=glslang");
            }
        } else {
            println!("cargo:rustc-link-lib=dylib=ncnn");
            if !is_windows {
                println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
            }
        }
    }
}
