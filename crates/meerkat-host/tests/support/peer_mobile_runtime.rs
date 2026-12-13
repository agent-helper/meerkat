#![allow(dead_code)]

#[cfg(unix)]
pub fn fake_codex(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let mut source = include_str!("../../../codex-app-server/tests/peer.py").to_owned();
    for (from, to) in [
        (
            "import json, sys, os, subprocess, signal, time",
            "import json, sys, os, subprocess, signal, time\nif '--version' in sys.argv: print('codex-cli 1.0'); sys.exit(0)",
        ),
        ("open(\"pid\",\"w\").write(str(os.getpid()))", "pass"),
        (
            "assert v['params']['approvalPolicy']=='on-request'",
            "assert 'approvalPolicy' not in v['params']",
        ),
        (
            "assert v['params']['sandbox']=='read-only'",
            "assert 'sandbox' not in v['params']",
        ),
    ] {
        assert!(source.contains(from));
        source = source.replacen(from, to, 1);
    }
    let path = dir.join("fake-codex");
    std::fs::write(&path, source).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Same imported Claude-history shape used by peer_streams. All files remain in
/// the caller's TempDir; production history/image handlers perform the reads.
pub fn seed_history_image(
    root: &std::path::Path,
    project: &std::path::Path,
) -> (String, String, Vec<u8>) {
    use base64::Engine as _;
    let session = "0b5e7a1c-0000-4000-8000-00000000c0de";
    let mut seed = 7u64;
    let image = image::RgbImage::from_fn(300, 300, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    let bytes = out.into_inner();
    let image_id = meerkat_presentation::images::Image::from_bytes(bytes.clone().into()).id;
    let project_key: String = project
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let agents = root.join("agents");
    let folder = agents.join("projects").join(project_key);
    std::fs::create_dir_all(&folder).unwrap();
    let row = serde_json::json!({"type":"user","uuid":"message","parentUuid":null,"sessionId":session,"cwd":project,
        "message":{"content":[{"type":"text","text":"fixture photo"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":base64::engine::general_purpose::STANDARD.encode(&bytes)}}]}});
    std::fs::write(folder.join(format!("{session}.jsonl")), format!("{row}\n")).unwrap();
    std::fs::create_dir_all(agents.join("sessions")).unwrap();
    let pid = std::process::id();
    std::fs::write(agents.join(format!("sessions/{pid}.json")), serde_json::json!({"pid":pid,"sessionId":session,"cwd":project,"status":"busy","entrypoint":"cli"}).to_string()).unwrap();
    (session.into(), image_id, bytes)
}
