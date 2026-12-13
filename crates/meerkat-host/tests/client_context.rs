//! Protocol clients on the Host's own thread: each connection's requests are answered
//! alone, what it sets stays its own, and closing it leaves the Host running.

use meerkat_host::application::Principal;
#[path = "support/client.rs"]
mod client;
use client::options;
use meerkat_host::host::prepare;
use meerkat_protocol::view::{
    ClientLocale, ClientOperation, ClientProfile, ClientReplyPayload, ClientRequest,
};
use std::path::Path;
use std::time::Duration;

fn request(id: &str, operation: ClientOperation) -> ClientRequest {
    ClientRequest {
        id: id.into(),
        epoch: None,
        operation,
    }
}

fn wait(
    receiver: tokio::sync::oneshot::Receiver<meerkat_protocol::view::ClientReply>,
) -> meerkat_protocol::view::ClientReply {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut receiver = receiver;
    loop {
        match receiver.try_recv() {
            Ok(reply) => return reply,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                assert!(std::time::Instant::now() < deadline, "no reply");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("reply dropped: {error}"),
        }
    }
}

#[test]
fn two_clients_keep_independent_selection_and_locale() {
    let dir = tempfile::tempdir().unwrap();
    let host = prepare(options(dir.path())).serve().unwrap();
    let handle = host.handle();
    let a = handle
        .connect(Principal::LocalUser, ClientProfile::Desktop)
        .unwrap();
    let b = handle
        .connect(Principal::LocalUser, ClientProfile::Desktop)
        .unwrap();
    assert_ne!(a.id(), b.id());

    let a_reply = wait(a.request(request(
        "a",
        ClientOperation::SetClientLocale(ClientLocale::Chinese),
    )));
    let b_reply = wait(b.request(request(
        "b",
        ClientOperation::SetClientLocale(ClientLocale::English),
    )));
    assert_eq!((a_reply.id.as_str(), b_reply.id.as_str()), ("a", "b"));
    assert!(matches!(
        a_reply.payload,
        ClientReplyPayload::Acknowledged(_)
    ));
    // Both answers name the same Host run.
    assert_eq!(a_reply.identity, b_reply.identity);
}

#[test]
fn dropped_connection_is_closed_and_host_keeps_serving() {
    let dir = tempfile::tempdir().unwrap();
    let host = prepare(options(dir.path())).serve().unwrap();
    let handle = host.handle();
    let a = handle
        .connect(Principal::LocalUser, ClientProfile::Desktop)
        .unwrap();
    let first = wait(a.request(request("x", ClientOperation::SetClientView(None))));
    drop(a);
    let b = handle
        .connect(Principal::LocalUser, ClientProfile::Desktop)
        .unwrap();
    let second = wait(b.request(request("y", ClientOperation::SetClientView(None))));
    assert!(matches!(
        second.payload,
        ClientReplyPayload::Acknowledged(_)
    ));
    assert_eq!(first.identity.epoch, second.identity.epoch, "no restart");
}

#[test]
fn host_id_persists_across_runs() {
    let dir = tempfile::tempdir().unwrap();
    let identity = |dir: &Path| {
        let host = prepare(options(dir)).serve().unwrap();
        let client = host
            .handle()
            .connect(Principal::LocalUser, ClientProfile::Desktop)
            .unwrap();
        wait(client.request(request("id", ClientOperation::SetClientView(None)))).identity
    };
    let first = identity(dir.path());
    let second = identity(dir.path());
    assert_eq!(first.host_id, second.host_id);
    assert_ne!(first.epoch, second.epoch, "each run has its own epoch");
}
