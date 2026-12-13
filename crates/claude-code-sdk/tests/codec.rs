use claude_code_sdk::{SdkError, codec::JsonlDecoder};
use serde_json::json;

#[test]
fn fragmented_unicode_roundtrips() {
    let input = concat!(r#"{"type":"future_event","text":"你好🙂"}"#, "\n");
    let mut codec = JsonlDecoder::new(1024);
    let mut frames = Vec::new();
    for byte in input.as_bytes() {
        frames.extend(codec.push(&[*byte]).unwrap());
    }
    frames.extend(codec.finish().unwrap());
    assert_eq!(frames, vec![json!({"type":"future_event","text":"你好🙂"})]);
}
#[test]
fn multiple_crlf_blank_and_eof() {
    let mut c = JsonlDecoder::new(64);
    assert_eq!(
        c.push(b"\r\n{\"x\":1}\r\n\n{\"x\":2}\n{\"x\":3}").unwrap(),
        vec![json!({"x":1}), json!({"x":2})]
    );
    assert_eq!(c.finish().unwrap(), vec![json!({"x":3})]);
}
#[test]
fn invalid_frames_fail_without_merging() {
    for bad in [b"{broken}\n".as_slice(), b"log line\n", b"\xff\n"] {
        assert!(matches!(
            JsonlDecoder::new(64).push(bad),
            Err(SdkError::Protocol)
        ));
    }
    let mut c = JsonlDecoder::new(64);
    c.push(b"{\"x\":").unwrap();
    assert!(matches!(c.finish(), Err(SdkError::Protocol)));
}
#[test]
fn limits_apply_per_frame_and_partial_buffer() {
    assert!(matches!(
        JsonlDecoder::new(4).push(b"12345"),
        Err(SdkError::FrameTooLarge)
    ));
    assert!(matches!(
        JsonlDecoder::new(4).push(b"12345\n"),
        Err(SdkError::FrameTooLarge)
    ));
    assert_eq!(JsonlDecoder::new(2).push(b"{}\n{}\n{}\n").unwrap().len(), 3);
}

#[test]
fn golden_protocol_preserves_background_and_unknown_fields() {
    let mut decoder = JsonlDecoder::new(4096);
    let frames = decoder
        .push(include_bytes!("fixtures/control.jsonl"))
        .unwrap();
    assert_eq!(frames.len(), 8);
    assert_eq!(frames[2]["message"]["content"], "你好🙂");
    assert_eq!(frames[7]["future_field"], json!({"keep":true}));
}
