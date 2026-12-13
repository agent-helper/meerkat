#![cfg(feature = "test-support")]
mod support;
use claude_code_sdk::{Client, Event, SdkError};
#[tokio::test]
async fn unknown_control_is_an_explicit_error() {
    for mode in ["unknown-control"] {
        let (_d, o) = support::options(mode);
        let (c, mut rx) = Client::connect(o).await.unwrap();
        c.send_text("request".into()).await.unwrap();
        let mut unsupported = false;
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                Event::Fault(SdkError::UnsupportedControl) => unsupported = true,
                Event::Approval { .. } => panic!("unsupported interaction must not be allowed"),
                Event::Message(v) if v["type"] == "result" => {
                    assert_eq!(v["is_error"], true);
                    break;
                }
                _ => {}
            }
        }
        assert!(unsupported);
        c.close().await.unwrap();
    }
}
