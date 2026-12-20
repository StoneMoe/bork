fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        for lib in ["AVFoundation", "AudioToolbox"] {
            println!("cargo:rustc-link-lib=framework={lib}");
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=native/windows");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .flag_if_supported("/utf-8")
        .flag_if_supported("/EHsc")
        .file("native/windows/video_capture_windows.cc")
        .file("native/windows/audio_guids.cc")
        .compile("bork_capture");
    cc::Build::new()
        .std("c11")
        .file("native/windows/audio_capture_windows.c")
        .compile("bork_loopback");
    for lib in [
        "d3d11",
        "d3dcompiler",
        "dxgi",
        "dxguid",
        "mfplat",
        "mf",
        "mfuuid",
        "wmcodecdspuuid",
        "ole32",
        "oleaut32",
        "runtimeobject",
        "user32",
        "uuid",
        "mmdevapi",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
