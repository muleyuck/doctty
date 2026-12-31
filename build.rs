// Build the macOS WebKit helper once at source-build time, never at runtime.
#[cfg(target_os = "macos")]
fn main() {
    use std::{env, path::PathBuf, process::Command};

    let manifest_dir = env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|error| panic!("missing Cargo manifest directory: {error}"));
    let native = PathBuf::from(manifest_dir).join("native/macos");
    let source = native.join("webkit_viewport.swift");
    let script = native.join("webkit_viewport.js");
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed={}", script.display());
    let output_dir = env::var("OUT_DIR")
        .unwrap_or_else(|error| panic!("missing Cargo build directory: {error}"));
    let dest = PathBuf::from(output_dir).join("doctty-webkit-swift");
    let status = Command::new("swiftc")
        .args(["-swift-version", "5", "-O"])
        .arg(&source)
        // Embed the page scripts, as scripts/build_macos_webkit_helper.sh does.
        .args(["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT"])
        .args(["-Xlinker", "__webkit_js", "-Xlinker"])
        .arg(&script)
        .arg("-o")
        .arg(&dest)
        .status()
        .unwrap_or_else(|error| panic!("macOS source install requires swiftc: {error}"));
    assert!(status.success(), "Swift helper build failed");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
