//! Length-prefixed protobuf frames over local byte-stream transports (UDS / Named Pipe).
//!
//! This layer only restores message boundaries. Pass the returned bytes to
//! [`crate::decode_frame`] for protobuf and compression validation. A failed or cancelled
//! read/write invalidates the stream: close it rather than retrying mid-frame. Connection
//! owners enforce deadlines and aggregate memory/backpressure limits.

use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Maximum encoded `Frame` size, excluding its four-byte IPC length prefix.
pub const MAX_FRAME_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("IPC frame length {0} is outside 1..=128 MiB")]
    InvalidLength(usize),
    #[error("IPC I/O failed: {0}")]
    Io(#[from] io::Error),
}

fn check_length(length: usize) -> Result<(), IpcError> {
    if length == 0 || length > MAX_FRAME_BYTES {
        Err(IpcError::InvalidLength(length))
    } else {
        Ok(())
    }
}

/// Reads one frame without consuming bytes from the next one.
///
/// Buffer growth follows bytes actually received, not the untrusted declared length.
/// EOF, including between frames, is reported as an I/O error; it never yields an empty
/// application message.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>, IpcError> {
    let length = reader.read_u32().await? as usize;
    check_length(length)?;
    let mut frame = Vec::with_capacity(length.min(8 * 1024));
    reader.take(length as u64).read_to_end(&mut frame).await?;
    if frame.len() != length {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated IPC frame").into());
    }
    Ok(frame)
}

/// Writes one already-encoded protobuf `Frame`, prefixed by its big-endian length.
///
/// Does not flush after each message: the connection owner controls transport buffering.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &[u8],
) -> Result<(), IpcError> {
    check_length(frame.len())?;
    writer.write_u32(frame.len() as u32).await?;
    writer.write_all(frame).await?;
    Ok(())
}
