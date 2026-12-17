//! Desktop native build inputs: the CoreBluetooth bridge on macOS and the prebuilt app
//! icon resource on Windows MSVC.
fn main() {
    load_local_cloud_origin();
    println!("cargo::rerun-if-changed=assets/meerkat-app-icon.res");
    let target = |key| std::env::var(key).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "macos" {
        build_buddy(&target("TARGET"));
    }
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        // Unoptimized GPUI chat rendering needs more than MSVC's default 1 MiB
        // main-thread stack. The linker reserves this space and commits it on demand.
        println!("cargo::rustc-link-arg-bin=meerkat=/STACK:8388608");
        let res = std::path::Path::new(&target("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("meerkat-app-icon.res");
        println!("cargo::rustc-link-arg-bin=meerkat={}", res.display());
    }
}

fn build_buddy(target: &str) {
    use std::process::Command;

    println!("cargo::rerun-if-changed=native/buddy.m");
    println!("cargo::rerun-if-changed=assets/buddy-info.plist");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let object = out.join("buddy.o");
    let archive = out.join("libmeerkat_buddy.a");
    let status = Command::new("xcrun")
        .args([
            "--sdk",
            "macosx",
            "clang",
            "-target",
            target,
            "-fobjc-arc",
            "-c",
            "native/buddy.m",
            "-o",
        ])
        .arg(&object)
        .status()
        .expect("run clang for Buddy Bridge");
    assert!(status.success(), "compile Buddy Bridge");
    let status = Command::new("xcrun")
        .args(["--sdk", "macosx", "libtool", "-static", "-o"])
        .arg(&archive)
        .arg(&object)
        .status()
        .expect("run libtool for Buddy Bridge");
    assert!(status.success(), "archive Buddy Bridge");
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static=meerkat_buddy");
    println!("cargo::rustc-link-lib=framework=Foundation");
    println!("cargo::rustc-link-lib=framework=CoreBluetooth");
    let plist = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("assets/buddy-info.plist");
    for argument in [
        "-sectcreate",
        "__TEXT",
        "__info_plist",
        plist.to_str().unwrap(),
    ] {
        println!("cargo::rustc-link-arg-bin=meerkat=-Xlinker");
        println!("cargo::rustc-link-arg-bin=meerkat={argument}");
    }
}

fn load_local_cloud_origin() {
    const KEY: &str = "MEERKAT_ACCOUNT_ORIGIN";
    println!("cargo::rerun-if-env-changed={KEY}");
    println!("cargo::rerun-if-changed=.env.local");
    println!("cargo::rerun-if-changed=../.env.local");

    // Process environment always wins (e.g. CI production builds or explicit local overrides).
    if std::env::var_os(KEY).is_some() {
        return;
    }

    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo CARGO_MANIFEST_DIR"),
    );
    for path in [
        manifest_dir.join(".env.local"),
        manifest_dir.join("../.env.local"),
    ] {
        if let Some(value) = read_env_value(&path, KEY) {
            if !value.is_empty() {
                println!("cargo::rustc-env={KEY}={value}");
            }
            return;
        }
    }
}

fn read_env_value(path: &std::path::Path, target_key: &str) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let mut found = None;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != target_key {
            continue;
        }
        let value = value.trim();
        let unquoted = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        found = Some(unquoted.to_owned());
    }
    found
}
