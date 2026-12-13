//! `meerkat-host version --json`: what the desktop reads to decide whether an installed Host
//! program can be used.

use meerkat_protocol::view::ProtocolRevision;

#[test]
fn version_json_reports_package_version_and_revision() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_meerkat-host"))
        .args(["version", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().count(), 1, "one line of JSON: {text:?}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["protocol_revision"], ProtocolRevision::CURRENT.0);
    match option_env!("MEERKAT_HOST_BUILD_ID") {
        Some(build) if !build.is_empty() => assert_eq!(v["build_id"], build),
        _ => assert!(v["build_id"].is_null()),
    }
}
