//! ONNX Runtime's macOS build checks the OS version with `@available`, whose helper
//! (`__isPlatformVersionAtLeast`) lives in clang's runtime library. Rust doesn't link
//! that library, and a fat-LTO build drops the copy that otherwise comes along: link it.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let macos = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let arm = env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64");
    if !(macos && arm && env::var_os("CARGO_FEATURE_AI").is_some()) {
        return;
    }
    let Ok(out) = Command::new("xcrun")
        .args(["clang", "--print-resource-dir"])
        .output()
    else {
        println!("cargo:warning=xcrun not found: can't link clang's runtime library");
        return;
    };
    let dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join("lib/darwin");
    if dir.join("libclang_rt.osx.a").exists() {
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=clang_rt.osx");
    } else {
        println!(
            "cargo:warning=no libclang_rt.osx.a in {}: release builds may not link",
            dir.display()
        );
    }
}
