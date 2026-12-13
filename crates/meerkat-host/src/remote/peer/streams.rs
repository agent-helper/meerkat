//! Bounded client-initiated streams borrow the control session's registered dispatcher.
use super::attachments::{GRANT_TTL, ResourceCommand as C, ResourceReply as R};
use crate::transport::DispatchConnection;
use meerkat_connectivity::{
    PeerConnection, PeerStream,
    attachment::{self, invalid},
    budget::{Accounted, ConnectionBudget, SendClass},
};
use meerkat_protocol::v1::{self as pb, peer_attachment_frame::Body};
use std::{io, sync::Arc};
use tokio::task::JoinSet;

async fn command<D: DispatchConnection>(dispatcher: &D, command: C) -> io::Result<R> {
    dispatcher
        .resource(command)
        .await
        .map_err(io::Error::other)?
        .map_err(io::Error::other)
}
pub async fn run<D: DispatchConnection>(
    connection: PeerConnection,
    dispatcher: Arc<D>,
    budget: ConnectionBudget,
) {
    let sweep = async {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            if command(dispatcher.as_ref(), C::Sweep).await.is_err() {
                break;
            }
        }
    };
    tokio::select! { _ = accept_streams(connection, dispatcher.clone(), budget) => {}, _ = sweep => {} }
}
async fn accept_streams<D: DispatchConnection>(
    connection: PeerConnection,
    dispatcher: Arc<D>,
    budget: ConnectionBudget,
) {
    let mut streams = JoinSet::new();
    loop {
        // At most the negotiated count of accepted tasks; QUIC applies its own finite
        // stream window while a permit waits. No unbounded accept/spawn queue.
        let Ok(permit) = budget.acquire_bulk_stream().await else {
            return;
        };
        let stream = tokio::select! {
            stream = connection.accept_bi() => match stream { Ok(stream) => stream, Err(_) => return },
            _ = streams.join_next(), if !streams.is_empty() => { drop(permit); continue; }
        };
        let dispatcher = dispatcher.clone();
        let budget = budget.clone();
        streams.spawn(async move {
            let _permit = permit;
            let preface = match tokio::time::timeout(std::time::Duration::from_secs(10), attachment::read_preface(&stream, &budget)).await {
                Ok(Ok(p)) => p,
                _ => { stream.cancel(); return; }
            };
            let token = preface.value.grant.clone();
            let claim = command(dispatcher.as_ref(), C::Claim(preface.value)).await;
            drop(preface.permit);
            let Ok(R::Claimed { grant, cancelled }) = claim else { stream.cancel(); return };
            let result = tokio::select! {
                _ = cancelled.cancelled() => Err(invalid()),
                result = tokio::time::timeout(GRANT_TTL, transfer(&stream, dispatcher.as_ref(), &budget, &grant)) => result.unwrap_or_else(|_| Err(invalid())),
            };
            if result.is_err() {
                let _ = command(dispatcher.as_ref(), C::Cancel { token }).await;
                stream.cancel();
            }
        });
    }
}
async fn transfer<D: DispatchConnection>(
    stream: &PeerStream,
    dispatcher: &D,
    budget: &ConnectionBudget,
    grant: &pb::PeerResourceGrant,
) -> io::Result<()> {
    let mut offset = grant.offset;
    let end = offset.checked_add(grant.length).ok_or_else(invalid)?;
    let mut upload = None;
    match pb::PeerTransferDirection::try_from(grant.direction) {
        Ok(pb::PeerTransferDirection::Upload) => {
            while offset < end {
                let frame = attachment::read::<pb::PeerAttachmentFrame>(stream, budget).await?;
                let Some(Body::Chunk(chunk)) = frame.value.body else {
                    return Err(invalid());
                };
                let R::Upload(result) = command(
                    dispatcher,
                    C::Upload {
                        token: grant.grant.clone(),
                        offset: chunk.offset,
                        bytes: Accounted::new(chunk.data, frame.permit),
                    },
                )
                .await?
                else {
                    return Err(invalid());
                };
                if result.next_offset <= offset || result.next_offset > end {
                    return Err(invalid());
                }
                offset = result.next_offset;
                attachment::write(
                    stream,
                    budget,
                    &pb::PeerAttachmentFrame {
                        body: Some(Body::Ack(pb::PeerAttachmentAck {
                            next_offset: offset,
                        })),
                    },
                )
                .await?;
                upload = Some(result);
            }
            if upload
                .as_ref()
                .is_none_or(|u| u.photo.is_none() || u.next_offset != grant.total_bytes)
            {
                return Err(invalid());
            }
            // A completed byte range alone is not a completed stream: reject trailing data.
            if stream
                .read_some(&mut [0; 1])
                .await
                .map_err(io::Error::other)?
                != 0
            {
                return Err(invalid());
            }
        }
        Ok(pb::PeerTransferDirection::Download) => {
            if stream
                .read_some(&mut [0; 1])
                .await
                .map_err(io::Error::other)?
                != 0
            {
                return Err(invalid());
            }
            while offset < end {
                let count = (end - offset).min(65536) as u32;
                let permit = budget
                    .acquire_send(SendClass::Bulk, count)
                    .await
                    .map_err(io::Error::other)?;
                let R::Chunk { data, _permit } = command(
                    dispatcher,
                    C::Read {
                        token: grant.grant.clone(),
                        offset,
                        count,
                        permit,
                    },
                )
                .await?
                else {
                    return Err(invalid());
                };
                attachment::write(
                    stream,
                    budget,
                    &pb::PeerAttachmentFrame {
                        body: Some(Body::Chunk(pb::PeerAttachmentChunk { offset, data })),
                    },
                )
                .await?;
                drop(_permit);
                offset += count as u64;
            }
        }
        _ => return Err(invalid()),
    }
    command(
        dispatcher,
        C::CheckComplete {
            token: grant.grant.clone(),
        },
    )
    .await?;
    attachment::write(
        stream,
        budget,
        &pb::PeerAttachmentFrame {
            body: Some(Body::Result(pb::PeerAttachmentResult {
                total_bytes: grant.length,
                sha256: grant.sha256.clone(),
                upload,
            })),
        },
    )
    .await?;
    stream.finish().await.map_err(io::Error::other)?;
    command(
        dispatcher,
        C::Finish {
            token: grant.grant.clone(),
        },
    )
    .await?;
    Ok(())
}
