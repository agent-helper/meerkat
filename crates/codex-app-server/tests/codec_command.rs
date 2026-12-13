#[cfg(unix)]
use codex_app_server::{CliOptions, command};
use codex_app_server::{SdkError, codec::JsonlDecoder};
use serde_json::json;
#[test]
fn jsonl_handles_fragmented_utf8_crlf_blank_lines_and_final_frame() {
    let bytes = "\r\n{\"text\":\"你好\"}\r\n{\"done\":true}".as_bytes();
    let mut decoder = JsonlDecoder::new(256);
    let mut frames = vec![];
    for byte in bytes {
        frames.extend(decoder.push(&[*byte]).unwrap());
    }
    frames.extend(decoder.finish().unwrap());
    assert_eq!(frames, vec![json!({"text":"你好"}), json!({"done":true})]);
}
#[test]
fn jsonl_rejects_oversize_invalid_utf8_and_truncated_json() {
    assert_eq!(
        JsonlDecoder::new(2).push(b"123"),
        Err(SdkError::FrameTooLarge)
    );
    assert_eq!(
        JsonlDecoder::new(32).push(b"\xff\n"),
        Err(SdkError::Protocol)
    );
    let mut d = JsonlDecoder::new(32);
    d.push(b"{\"incomplete\":").unwrap();
    assert_eq!(d.finish(), Err(SdkError::Protocol));
}
#[cfg(unix)]
#[test]
fn launch_is_stdio_with_explicit_config_and_no_unapproved_environment() {
    let dir = tempfile::tempdir().unwrap();
    let mut o = CliOptions::new("/usr/bin/true".into(), dir.path().into(), dir.path().into());
    let cmd = command::build(&o).unwrap();
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        ["app-server", "--listen", "stdio://"]
    );
    assert_eq!(
        cmd.get_envs()
            .find(|(k, _)| *k == "CODEX_HOME")
            .unwrap()
            .1
            .unwrap(),
        dir.path()
    );
    o.env.insert("CODEX_HOME".into(), "/another".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
}

#[cfg(unix)]
#[test]
fn arbitrary_env_keys_pass_but_codex_home_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut o = CliOptions::new("/usr/bin/true".into(), dir.path().into(), dir.path().into());
    o.env.insert("HTTPS_PROXY".into(), "http://proxy".into());
    assert!(command::build(&o).is_ok());
    o.env.insert("CODEX_HOME".into(), "/another".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
}
