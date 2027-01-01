fn main() {
    #[cfg(feature = "native-video")]
    native_video();
    #[cfg(feature = "native-voice")]
    native_voice();
}

#[cfg(feature = "native-video")]
fn native_video() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        panic!("native-video currently requires Linux and FFmpeg 7.1 major ABIs");
    }
    let mut build = cc::Build::new();
    build
        .file("src/video_native.c")
        .flag_if_supported("-std=gnu11");
    for (library, min, max) in [
        ("libavformat", "61.0", "62.0"),
        ("libavcodec", "61.0", "62.0"),
        ("libavutil", "59.0", "60.0"),
        ("libswscale", "8.0", "9.0"),
        ("libswresample", "5.0", "6.0"),
    ] {
        let found = pkg_config::Config::new()
            .range_version(min..max)
            .probe(library)
            .unwrap_or_else(|_| {
                panic!("native-video requires matching FFmpeg headers and shared library {library}")
            });
        for include in found.include_paths {
            build.include(include);
        }
    }
    build
        .warnings(true)
        .warnings_into_errors(true)
        .compile("sedge_video_shim");
    println!("cargo:rerun-if-changed=src/video_native.c");
}

#[cfg(feature = "native-voice")]
fn native_voice() {
    assert_eq!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("linux"),
        "native-voice requires Linux"
    );
    let mut build = cc::Build::new();
    build
        .file("src/voice_native.c")
        .flag_if_supported("-std=gnu11");
    for name in ["opus", "ogg", "alsa"] {
        let lib = pkg_config::Config::new().probe(name).unwrap_or_else(|_| {
            panic!("native-voice requires development headers/shared library {name}")
        });
        for dir in lib.include_paths {
            build.include(dir);
        }
    }
    build
        .warnings(true)
        .warnings_into_errors(true)
        .compile("sedge_voice_shim");
    println!("cargo:rerun-if-changed=src/voice_native.c");
}
