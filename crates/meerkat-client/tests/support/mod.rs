//! A scripted fake Host speaking the standard service frames over in-memory streams.
//! Test-only: the real Host listener lives in `meerkat-host` (Task 6).
#![allow(dead_code)]

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use meerkat_client::{BoxTransport, ClientError, Connector, Opened};
use meerkat_protocol::ipc::{read_frame, write_frame};
use meerkat_protocol::v1 as pb;
use meerkat_protocol::view::{
    ClientReply, ClientReplyPayload, ClientRequest, Epoch, HostId, HostIdentity,
    OperationAcknowledged, ProtocolRevision,
};
use meerkat_protocol::{decode_frame, encode_frame};
use prost::Message as _;
use tokio::io::{AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};

pub use pb::client_message::Kind as FromClient;
pub use pb::host_message::Kind as FromHost;

pub const WAIT: Duration = Duration::from_secs(5);

pub fn identity(host: &str, epoch: &str) -> HostIdentity {
    HostIdentity {
        host_id: HostId::new(host).unwrap(),
        epoch: Epoch::new(epoch).unwrap(),
        protocol_revision: ProtocolRevision::CURRENT,
        service_version: "0.1.0-test".into(),
        process_id: None,
        os_name: None,
        os_version: None,
        config_dir: None,
    }
}

/// Hands the client one pre-arranged in-memory stream per connect attempt and records
/// when each attempt happened. No stream queued means the Host is down.
#[derive(Clone, Default)]
pub struct Network {
    streams: Arc<Mutex<VecDeque<DuplexStream>>>,
    pub attempts: Arc<Mutex<Vec<Instant>>>,
}

impl Network {
    pub fn connector(&self) -> Arc<dyn Connector> {
        Arc::new(self.clone())
    }

    /// Queues the next connection; `buffer` is the in-memory pipe capacity in bytes.
    pub fn host(&self, buffer: usize) -> FakeHost {
        let (client, host) = tokio::io::duplex(buffer);
        self.streams.lock().unwrap().push_back(client);
        let (reader, writer) = tokio::io::split(host);
        FakeHost { reader, writer }
    }

    pub fn attempt_count(&self) -> usize {
        self.attempts.lock().unwrap().len()
    }
}

impl Connector for Network {
    fn connect(&self) -> Pin<Box<dyn Future<Output = Result<Opened, ClientError>> + Send + '_>> {
        Box::pin(async move {
            self.attempts.lock().unwrap().push(Instant::now());
            match self.streams.lock().unwrap().pop_front() {
                Some(stream) => Ok((Box::new(stream) as BoxTransport).into()),
                None => Err(ClientError::Connect("fake Host is down".into())),
            }
        })
    }
}

pub struct FakeHost {
    reader: ReadHalf<DuplexStream>,
    writer: WriteHalf<DuplexStream>,
}

impl FakeHost {
    pub async fn recv(&mut self) -> FromClient {
        let bytes = tokio::time::timeout(WAIT, read_frame(&mut self.reader))
            .await
            .expect("client message in time")
            .expect("client frame");
        pb::ClientMessage::decode(decode_frame(&bytes).unwrap().as_slice())
            .unwrap()
            .kind
            .expect("message kind")
    }

    /// `None` when nothing arrives within `wait` (or the client closed the stream).
    pub async fn try_recv(&mut self, wait: Duration) -> Option<FromClient> {
        let bytes = tokio::time::timeout(wait, read_frame(&mut self.reader))
            .await
            .ok()?
            .ok()?;
        pb::ClientMessage::decode(decode_frame(&bytes).unwrap().as_slice())
            .unwrap()
            .kind
    }

    pub async fn send(&mut self, kind: FromHost) {
        let frame = encode_frame(&pb::HostMessage { kind: Some(kind) });
        write_frame(&mut self.writer, &frame).await.unwrap();
        self.writer.flush().await.unwrap();
    }

    /// Answers the hello as a local owner with desktop capabilities.
    pub async fn handshake(&mut self, identity: &HostIdentity) -> pb::ServiceHello {
        self.handshake_with(identity.clone().into()).await
    }

    pub async fn handshake_with(&mut self, identity: pb::HostIdentity) -> pb::ServiceHello {
        let FromClient::ServiceHello(hello) = self.recv().await else {
            panic!("expected service hello first");
        };
        self.send(FromHost::ServiceWelcome(pb::ServiceWelcome {
            managed_connection: None,
            host_name: None,
            relay_qad: None,
            request_id: hello.request_id.clone(),
            identity: Some(identity),
            profile: hello.profile,
            role: pb::DeviceRole::Owner as i32,
            capabilities: Some(pb::ServiceCapabilities {
                github: true,
                github_icon_refresh: true,
                host_metrics: true,
                desktop: true,
                management: true,
            }),
        }))
        .await;
        hello
    }

    pub async fn recv_request(&mut self) -> ClientRequest {
        match self.recv().await {
            FromClient::DesktopRequest(request) => request.try_into().unwrap(),
            other => panic!("expected desktop request, got {other:?}"),
        }
    }

    pub async fn reply(&mut self, identity: &HostIdentity, id: &str, payload: ClientReplyPayload) {
        let reply = ClientReply {
            id: id.into(),
            identity: identity.clone(),
            host_now_ms: None,
            payload,
        };
        self.send(FromHost::DesktopReply(reply.into())).await;
    }

    pub async fn ack(&mut self, identity: &HostIdentity, id: &str, revision: u64) {
        self.reply(
            identity,
            id,
            ClientReplyPayload::Acknowledged(Box::new(OperationAcknowledged {
                revision: Some(revision),
            })),
        )
        .await;
    }
}
