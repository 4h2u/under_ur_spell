fn main() {
    println!("cargo:rerun-if-env-changed=ORT_ROOT");
    println!("cargo:rerun-if-env-changed=NCNN_ROOT");
    println!("cargo:rerun-if-changed=native/ort_runner.c");
    println!("cargo:rerun-if-changed=native/ort_runner.h");
    println!("cargo:rerun-if-changed=native/ncnn_runner.cpp");
    println!("cargo:rerun-if-changed=native/ncnn_runner.h");
    println!("cargo:rerun-if-changed=native/ncnn_stub.c");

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
                 (onnxruntime-linux-x64-1.32.0). This build does not download it."
            )
        });
        let include = format!("{root}/include");
        let blob = format!("{root}/lib/libonnxruntime.so.1.32.0");
        if !std::path::Path::new(&include)
            .join("onnxruntime_c_api.h")
            .is_file()
        {
            panic!("ORT_ROOT={root} has no include/onnxruntime_c_api.h");
        }
        if !std::path::Path::new(&blob).is_file() {
            panic!("ORT_ROOT={root} has no lib/libonnxruntime.so.1.32.0");
        }
        cc::Build::new()
            .file("native/ort_runner.c")
            .include("native")
            .include(&include)
            .warnings(true)
            .extra_warnings(true)
            .compile("vpaint_ort_runner");
        println!("cargo:rustc-link-lib=dylib=dl");
        // Embedded into the executable and dlopened after extract. Not linked, so the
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
                 (with include/ncnn/net.h and lib/libncnn.so). This build does not download it."
            )
        });
        let include = format!("{root}/include");
        let libdir = format!("{root}/lib");
        if !std::path::Path::new(&include).join("ncnn/net.h").is_file() {
            panic!("NCNN_ROOT={root} has no include/ncnn/net.h");
        }
        let static_lib = std::path::Path::new(&libdir).join("libncnn.a").is_file();
        let shared_lib = std::path::Path::new(&libdir).join("libncnn.so").is_file();
        if !static_lib && !shared_lib {
            panic!("NCNN_ROOT={root} has neither lib/libncnn.a nor lib/libncnn.so");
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
            println!("cargo:rustc-link-lib=dylib=stdc++");
            println!("cargo:rustc-link-lib=dylib=gomp");
            println!("cargo:rustc-link-lib=dylib=vulkan");
            println!("cargo:rustc-link-lib=dylib=glslang");
        } else {
            println!("cargo:rustc-link-lib=dylib=ncnn");
            println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
        }
    }
}
