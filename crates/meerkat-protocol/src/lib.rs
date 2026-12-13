//! Wire types for the client <-> Host protocol v1 (protobuf), plus frame helpers.
//!
//! The types in [`v1`] are generated from `proto/meerkat/v1/*.proto` by
//! `scripts/gen_proto.sh` and committed; normal builds never run the generator.

pub mod connectivity;
pub mod handshake;
pub mod view;

#[cfg(feature = "ipc")]
pub mod ipc;

use prost::Message;

/// Generated prost types for package `meerkat.v1`.
pub mod v1 {
    #![allow(clippy::all)]
    include!("gen/meerkat.v1.rs");
}

/// A `Frame` could not be turned into a message body.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame decode failed: {0}")]
    Decode(#[from] prost::DecodeError),
    #[error("unsupported frame compression")]
    Compression,
    #[error("malformed frame")]
    Malformed,
}

/// Wraps `message` in an uncompressed `Frame` and encodes it.
pub fn encoded_frame_len(message: &impl Message) -> usize {
    let n = message.encoded_len();
    if n == 0 {
        0
    } else {
        1 + prost::encoding::encoded_len_varint(n as u64) + n
    }
}
pub fn encode_frame(message: &impl Message) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(encoded_frame_len(message));
    if message.encoded_len() != 0 {
        bytes.push(0x12);
        prost::encoding::encode_varint(message.encoded_len() as u64, &mut bytes);
        message.encode(&mut bytes).expect("sized frame buffer");
    }
    bytes
}
/// Borrows the body instead of allocating a second complete Frame. Unknown scalar
/// fields are skipped; duplicate bodies and groups are rejected before decoding payload.
pub fn decode_frame_ref(mut bytes: &[u8]) -> Result<&[u8], FrameError> {
    let mut body = None;
    let mut compression = 0;
    let malformed = || FrameError::Malformed;
    while !bytes.is_empty() {
        let key = prost::encoding::decode_varint(&mut bytes)?;
        let field = key >> 3;
        let wire = key & 7;
        if field == 0 {
            return Err(malformed());
        }
        match (field, wire) {
            (1, 0) => compression = prost::encoding::decode_varint(&mut bytes)?,
            (_, 0) => {
                prost::encoding::decode_varint(&mut bytes)?;
            }
            (_, 1) => {
                bytes = bytes.get(8..).ok_or_else(malformed)?;
            }
            (_, 5) => {
                bytes = bytes.get(4..).ok_or_else(malformed)?;
            }
            (_, 2) => {
                let n = usize::try_from(prost::encoding::decode_varint(&mut bytes)?)
                    .map_err(|_| malformed())?;
                let data = bytes.get(..n).ok_or_else(malformed)?;
                bytes = &bytes[n..];
                if field == 2 && body.replace(data).is_some() {
                    return Err(malformed());
                }
            }
            _ => return Err(malformed()),
        }
    }
    if compression != 0 {
        return Err(FrameError::Compression);
    }
    Ok(body.unwrap_or_default())
}

/// Decodes a `Frame` and returns its body; compressed frames are refused.
pub fn decode_frame(bytes: &[u8]) -> Result<Vec<u8>, FrameError> {
    let frame = v1::Frame::decode(bytes)?;
    if frame.compression != v1::Compression::None as i32 {
        return Err(FrameError::Compression);
    }
    Ok(frame.body)
}

pub mod peer_request;
