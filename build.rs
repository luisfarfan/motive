use std::{env, path::PathBuf};
fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let obs = root.join(".deps/OBS.app/Contents/Frameworks");
    if !obs.join("libobs.framework/libobs").exists() {
        panic!("Falta OBS 33.0.1. Ejecuta python3 scripts/bootstrap.py");
    }
    assert!(
        std::process::Command::new("python3")
            .arg(root.join("scripts/build_obs_outputs.py"))
            .status()
            .expect("build OBS output module")
            .success()
    );
    assert!(
        std::process::Command::new("python3")
            .arg(root.join("scripts/build_obs_capture.py"))
            .status()
            .expect("build OBS capture diagnostics module")
            .success()
    );
    cc::Build::new()
        .file("native/engine.m")
        .file("native/lifecycle.m")
        .file("native/hotkeys.m")
        .file("native/destination-credential.m")
        .file("native/connector-bridge.m")
        .file("native/memory-diagnostics.m")
        .file("native/process-activity.m")
        .include(root.join(".deps/obs-studio-33.0.1/libobs"))
        .include(root.join(".deps/simde-0.8.2"))
        .include("native")
        .flag("-Wno-deprecated-declarations")
        .flag("-fobjc-arc")
        .compile("motive_obs_bridge");
    // Vertical clips use the FFmpeg libraries that OBS already ships.
    cc::Build::new()
        .file("native/clip.c")
        .include(root.join(".deps/obs-deps-2026-10-23-universal/include"))
        .compile("motive_clip");
    // On-device speech recognition only has a Swift API (macOS 26). Newer
    // symbols are weak, so the application still starts on macOS 15.
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let sdk = std::process::Command::new("xcrun")
        .args(["--sdk", "macosx", "--show-sdk-path"])
        .output()
        .expect("locate the macOS SDK");
    let sdk = PathBuf::from(String::from_utf8(sdk.stdout).expect("SDK path").trim());
    assert!(
        std::process::Command::new("xcrun")
            .args(["swiftc", "-emit-library", "-static", "-parse-as-library", "-O"])
            .args(["-target", "arm64-apple-macos15.0", "-module-name", "MotiveSpeech"])
            .arg("-sdk")
            .arg(&sdk)
            .arg(root.join("native/speech.swift"))
            .arg("-o")
            .arg(out.join("libmotive_speech.a"))
            .status()
            .expect("run swiftc")
            .success(),
        "native/speech.swift needs the macOS 26 SDK"
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!(
        "cargo:rustc-link-search=native={}",
        sdk.join("usr/lib/swift").display()
    );
    println!("cargo:rustc-link-lib=static=motive_speech");
    println!("cargo:rustc-link-search=native={}", obs.display());
    for library in ["avformat", "avfilter", "avcodec", "avutil"] {
        println!("cargo:rustc-link-lib=dylib={library}");
    }
    println!("cargo:rustc-link-search=framework={}", obs.display());
    for framework in [
        "libobs",
        "Foundation",
        "AppKit",
        "CoreGraphics",
        "CoreText",
        "ScreenCaptureKit",
        "AVFoundation",
        "VideoToolbox",
        "Security",
        "Carbon",
        "Vision",
        "CoreVideo",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", obs.display());
    println!("cargo:rerun-if-changed=native");
    println!("cargo:rerun-if-changed=scripts/build_obs_outputs.py");
    println!("cargo:rerun-if-changed=scripts/build_obs_capture.py");
}
