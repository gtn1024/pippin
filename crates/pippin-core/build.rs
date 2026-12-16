//! Generates FFI bindings for the small slice of FFmpeg (libavcodec /
//! libavutil) the video decoder uses. Bindings are produced against the
//! installed headers (via pkg-config) or a cross-compiled prefix pointed to by
//! `PIPPIN_FFMPEG_DIR`.

use std::env;
use std::path::PathBuf;

const DEFAULT_OHOS_NDK: &str =
    "/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native";

fn main() {
    println!("cargo:rerun-if-env-changed=PIPPIN_FFMPEG_DIR");
    println!("cargo:rerun-if-env-changed=OHOS_NDK_HOME");

    let mut include_paths = Vec::new();
    if let Some(ffmpeg_dir) = env::var_os("PIPPIN_FFMPEG_DIR") {
        let prefix = PathBuf::from(ffmpeg_dir);
        let inc = prefix.join("include");
        let lib = prefix.join("lib");
        if !inc.is_dir() || !lib.is_dir() {
            panic!(
                "PIPPIN_FFMPEG_DIR={} must contain include/ and lib/",
                prefix.display()
            );
        }
        include_paths.push(inc);
        println!("cargo:rustc-link-search=native={}", lib.display());
        println!("cargo:rustc-link-lib=static=avcodec");
        println!("cargo:rustc-link-lib=static=avutil");
    } else {
        for lib in ["libavcodec", "libavutil"] {
            let found = pkg_config::Config::new()
                .probe(lib)
                .unwrap_or_else(|e| panic!("pkg-config could not find {lib}: {e}"));
            include_paths.extend(found.include_paths);
        }
    }

    let mut builder = bindgen::Builder::default()
        .header_contents(
            "ffmpeg.h",
            "#include <libavcodec/avcodec.h>\n\
             #include <libavutil/hwcontext.h>\n\
             #include <libavutil/imgutils.h>\n\
             #include <libavutil/pixdesc.h>\n\
             #include <libavutil/log.h>\n",
        )
        .allowlist_function("avcodec_.*")
        .allowlist_function("av_packet_.*")
        .allowlist_function("av_frame_.*")
        .allowlist_function("av_hwdevice_.*")
        .allowlist_function("av_hwframe_transfer_data")
        .allowlist_function("av_buffer_.*")
        .allowlist_function("av_new_packet")
        .allowlist_function("av_malloc")
        .allowlist_function("av_mallocz")
        .allowlist_function("av_free")
        .allowlist_function("av_strerror")
        .allowlist_function("av_get_pix_fmt_name")
        .allowlist_function("av_log_set_level")
        .allowlist_type("AVPixelFormat")
        .allowlist_type("AVHWDeviceType")
        .allowlist_type("AVColorSpace")
        .allowlist_type("AVColorRange")
        .allowlist_var("AV_INPUT_BUFFER_PADDING_SIZE")
        .allowlist_var("AV_CODEC_FLAG_.*")
        .allowlist_var("AV_CODEC_FLAG2_.*")
        .allowlist_var("FF_THREAD_.*")
        .allowlist_var("AV_LOG_.*")
        .allowlist_var("AV_FRAME_FLAG_.*")
        .allowlist_var("AVERROR_.*")
        .constified_enum_module("AVPixelFormat")
        .constified_enum_module("AVHWDeviceType")
        .constified_enum_module("AVCodecID")
        .layout_tests(false)
        .generate_comments(false);

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("ohos") {
        let ndk = env::var("OHOS_NDK_HOME").unwrap_or_else(|_| DEFAULT_OHOS_NDK.to_string());
        let sysroot = PathBuf::from(&ndk).join("sysroot");
        builder = builder
            .clang_arg("--target=aarch64-linux-ohos")
            .clang_arg(format!("--sysroot={}", sysroot.display()));
    }

    for p in &include_paths {
        builder = builder.clang_arg(format!("-I{}", p.display()));
    }
    let bindings = builder.generate().expect("bindgen failed for FFmpeg headers");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("ffmpeg.rs");
    bindings.write_to_file(out).expect("writing FFmpeg bindings");
}
