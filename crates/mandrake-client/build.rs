//! Build script for mandrake-client:
//! 1. Records the git commit for screenshot metadata (`M2_CLIENT_COMMIT`).
//! 2. On Windows targets, embeds `assets/mandrake.ico` into `mandrake.exe` and
//!    raises the main-thread stack reserve to 8 MB to match Linux and macOS.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

fn embed_windows_icon() {
    println!("cargo:rerun-if-changed=assets/mandrake.rc");
    println!("cargo:rerun-if-changed=assets/mandrake.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let rc_file = manifest_dir.join("assets").join("mandrake.rc");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let res_file = out_dir.join("mandrake.res");

    let compiled = Command::new("rc.exe")
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status()
        .is_ok_and(|s| s.success())
        || Command::new("llvm-rc")
            .arg("/FO")
            .arg(&res_file)
            .arg(&rc_file)
            .status()
            .is_ok_and(|s| s.success());

    if compiled && res_file.is_file() {
        println!("cargo:rustc-link-arg-bin=mandrake={}", res_file.display());
    }
}

const WINDOWS_MAIN_STACK_BYTES: usize = 8 * 1024 * 1024;

fn windows_stack_link_arg(target_os: &str, target_env: &str) -> Option<String> {
    if target_os != "windows" {
        return None;
    }
    match target_env {
        "msvc" => Some(format!("/STACK:{WINDOWS_MAIN_STACK_BYTES}")),
        "gnu" => Some(format!("-Wl,--stack,{WINDOWS_MAIN_STACK_BYTES}")),
        _ => None,
    }
}

fn configure_windows_stack() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    // Windows defaults the main thread to a 1 MB stack, which overflows under DX12 shader compilation.
    if let Some(arg) = windows_stack_link_arg(&target_os, &target_env) {
        println!("cargo:rustc-link-arg-bin=mandrake={arg}");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=M2_EMBED_COMMIT");

    let embed_commit = env::var("PROFILE").as_deref() == Ok("release")
        || env::var("M2_EMBED_COMMIT").as_deref() == Ok("1");

    let commit = if embed_commit {
        let branch = git(&["symbolic-ref", "-q", "HEAD"]);
        for name in std::iter::once("HEAD").chain(branch.as_deref()) {
            if let Some(path) = git(&["rev-parse", "--git-path", name]) {
                println!("cargo:rerun-if-changed={path}");
            }
        }
        git(&["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".to_owned())
    } else {
        "dev".to_owned()
    };
    println!("cargo:rustc-env=M2_CLIENT_COMMIT={commit}");

    embed_windows_icon();
    configure_windows_stack();
}
