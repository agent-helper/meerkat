//! Desktop native build inputs: the CoreBluetooth bridge on macOS and the prebuilt app
//! icon resource on Windows MSVC.
fn main() {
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
