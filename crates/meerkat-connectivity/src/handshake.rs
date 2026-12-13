//! Bounded pre-authentication frames only. Business frames use separately budgeted I/O.
use crate::{Error, PeerStream, Result};
use meerkat_protocol::{
    connectivity::{MAX_HANDSHAKE_BYTES, decode_length_prefix, validate_frame_length},
    v1::PeerControl,
};
use prost::Message;

pub async fn read_control(stream: &PeerStream) -> Result<PeerControl> {
    let mut prefix = [0; 4];
    stream.read_exact(&mut prefix).await?;
    let length = decode_length_prefix(&prefix, MAX_HANDSHAKE_BYTES)
        .map_err(|_| Error::Configuration("invalid handshake length"))?;
    let mut bytes = vec![0; length as usize];
    stream.read_exact(&mut bytes).await?;
    let envelope = PeerControl::decode(bytes.as_slice())
        .map_err(|_| Error::Configuration("invalid handshake message"))?;
    if envelope.body.is_none() {
        return Err(Error::Configuration("missing handshake message kind"));
    }
    Ok(envelope)
}
pub async fn write_control(stream: &PeerStream, message: &PeerControl) -> Result<()> {
    let length = u32::try_from(message.encoded_len())
        .map_err(|_| Error::Configuration("invalid handshake length"))?;
    validate_frame_length(length, MAX_HANDSHAKE_BYTES)
        .map_err(|_| Error::Configuration("invalid handshake length"))?;
    let mut bytes = Vec::with_capacity(length as usize + 4);
    bytes.extend_from_slice(&length.to_be_bytes());
    message
        .encode(&mut bytes)
        .map_err(|_| Error::Configuration("invalid handshake message"))?;
    // Prefix and payload share one operation lock; concurrent callers cannot interleave.
    stream.write_all(&bytes).await
}
