//! Small, bounded attachment envelopes; reservation precedes protobuf allocation.
use crate::{
    PeerStream,
    budget::{Accounted, ConnectionBudget, SendClass},
};
use meerkat_protocol::v1 as pb;
use prost::Message;
use std::io;
pub const MAX_ENVELOPE: usize = 65536 + 1024;
pub fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid attachment transfer")
}
pub async fn read<M: Message + Default>(
    stream: &PeerStream,
    budget: &ConnectionBudget,
) -> io::Result<Accounted<M>> {
    read_limited(stream, budget, MAX_ENVELOPE as u32).await
}
pub async fn read_preface(
    stream: &PeerStream,
    budget: &ConnectionBudget,
) -> io::Result<Accounted<pb::PeerStreamPreface>> {
    read_limited(stream, budget, 65536).await
}
async fn read_limited<M: Message + Default>(
    stream: &PeerStream,
    budget: &ConnectionBudget,
    max: u32,
) -> io::Result<Accounted<M>> {
    let mut prefix = [0; 4];
    stream
        .read_exact(&mut prefix)
        .await
        .map_err(io::Error::other)?;
    let n = u32::from_be_bytes(prefix);
    if n == 0 || n > max {
        return Err(invalid());
    }
    let permit = budget
        .acquire_bulk_envelope(n)
        .await
        .map_err(io::Error::other)?;
    let mut bytes = vec![0; n as usize];
    stream
        .read_exact(&mut bytes)
        .await
        .map_err(io::Error::other)?;
    let value = M::decode(bytes.as_slice()).map_err(|_| invalid())?;
    Ok(Accounted::new(value, permit))
}
pub async fn write<M: Message>(
    stream: &PeerStream,
    budget: &ConnectionBudget,
    message: &M,
) -> io::Result<()> {
    let n = message.encoded_len();
    if n == 0 || n > MAX_ENVELOPE {
        return Err(invalid());
    }
    let first = budget
        .acquire_send(SendClass::Bulk, (n + 4).min(65536) as u32)
        .await
        .map_err(io::Error::other)?;
    let second = if n + 4 > 65536 {
        Some(
            budget
                .acquire_send(SendClass::Bulk, (n + 4 - 65536) as u32)
                .await
                .map_err(io::Error::other)?,
        )
    } else {
        None
    };
    let mut bytes = Vec::with_capacity(n + 4);
    bytes.extend_from_slice(&(n as u32).to_be_bytes());
    message.encode(&mut bytes).map_err(|_| invalid())?;
    let result = stream.write_all(&bytes).await.map_err(io::Error::other);
    drop((bytes, first, second));
    result
}
pub fn preface(grant: &pb::PeerResourceGrant) -> pb::PeerStreamPreface {
    pb::PeerStreamPreface {
        version: meerkat_protocol::connectivity::VERSION,
        kind: pb::PeerStreamKind::Attachment as i32,
        transfer_id: grant.transfer_id.clone(),
        grant: grant.grant.clone(),
        resource_id: grant.resource_id.clone(),
        offset: grant.offset,
        length: grant.length,
        direction: grant.direction,
        epoch: grant.epoch.clone(),
        target_port: 0,
    }
}
