//! Streaming adapter between PeerControl::Frame and the existing IPC-framed handler.
//! Only fixed 64 KiB chunks are copied; complete frames remain owned by the handler.
use crate::{PeerConnection, PeerStream};
use meerkat_protocol::connectivity::validate_frame_length;
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

const CHUNK: usize = 64 * 1024;
pub struct ControlTransport {
    io: tokio::io::DuplexStream,
    task: tokio::task::JoinHandle<()>,
    connection: PeerConnection,
    shutdown: tokio::sync::oneshot::Receiver<io::Result<()>>,
    shutdown_result: Option<bool>,
    _buffers: Option<Arc<crate::budget::SendPermit>>,
}
impl Drop for ControlTransport {
    fn drop(&mut self) {
        self.connection.close(b"control closed");
        self.task.abort();
    }
}
impl AsyncRead for ControlTransport {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}
impl AsyncWrite for ControlTransport {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Some(ok) = self.shutdown_result {
            return Poll::Ready(if ok {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "control bridge ended",
                ))
            });
        }
        match Pin::new(&mut self.io).poll_shutdown(cx) {
            Poll::Ready(Ok(())) => {}
            other => return other,
        }
        let result = match Pin::new(&mut self.shutdown).poll(cx) {
            Poll::Ready(Ok(result)) => Poll::Ready(result),
            Poll::Ready(Err(_)) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "control bridge ended",
            ))),
            Poll::Pending => Poll::Pending,
        };
        if let Poll::Ready(ref result) = result {
            self.shutdown_result = Some(result.is_ok());
        }
        result
    }
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid peer control envelope")
}
fn check(n: u32, max: u32) -> io::Result<()> {
    validate_frame_length(n, max).map_err(|_| invalid())
}
fn varint(mut n: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(5);
    loop {
        let b = (n & 127) as u8;
        n >>= 7;
        bytes.push(b | if n != 0 { 128 } else { 0 });
        if n == 0 {
            return bytes;
        }
    }
}
pub fn into_stream(
    connection: PeerConnection,
    stream: Arc<PeerStream>,
    max: u32,
) -> io::Result<ControlTransport> {
    into_stream_inner(connection, stream, max, None)
}
fn into_stream_inner(
    connection: PeerConnection,
    stream: Arc<PeerStream>,
    max: u32,
    buffers: Option<Arc<crate::budget::SendPermit>>,
) -> io::Result<ControlTransport> {
    check(max, max)?;
    let (io, bridge) = tokio::io::duplex(CHUNK);
    let closing = connection.clone();
    let (finished, shutdown) = tokio::sync::oneshot::channel();
    let task_buffers = buffers.clone();
    let task = tokio::spawn(async move {
        let _buffers = task_buffers;
        let (mut read, mut write) = tokio::io::split(bridge);
        let result = tokio::select! {
            result = incoming(&stream, &mut write, max) => result,
            result = outgoing(&stream, &mut read, max) => result,
        };
        let _ = finished.send(result);
        closing.close(b"control ended");
    });
    Ok(ControlTransport {
        io,
        task,
        connection,
        shutdown,
        shutdown_result: None,
        _buffers: buffers,
    })
}
/// Account both duplex directions and the two fixed bridge chunks before allocation.
/// These fixed buffers use the connection's control allowance, not a permanent
/// global-frame lease (which would prevent a valid 128 MiB decode peak).
pub async fn into_stream_accounted(
    connection: PeerConnection,
    stream: Arc<PeerStream>,
    max: u32,
    budget: &crate::budget::ConnectionBudget,
) -> io::Result<ControlTransport> {
    let permit = budget
        .acquire_send(crate::budget::SendClass::Control, (4 * CHUNK) as u32)
        .await
        .map_err(io::Error::other)?;
    into_stream_inner(connection, stream, max, Some(Arc::new(permit)))
}
async fn incoming(
    stream: &PeerStream,
    writer: &mut (impl AsyncWrite + Unpin),
    max: u32,
) -> io::Result<()> {
    let mut chunk = vec![0; CHUNK];
    loop {
        let mut prefix = [0; 4];
        stream
            .read_exact(&mut prefix)
            .await
            .map_err(io::Error::other)?;
        let outer = u32::from_be_bytes(prefix);
        check(outer, max)?;
        let mut byte = [0];
        stream
            .read_exact(&mut byte)
            .await
            .map_err(io::Error::other)?;
        if byte[0] != 0x42 {
            return Err(invalid());
        }
        let mut n = 0u32;
        let mut used = 1;
        loop {
            if used >= outer || used > 5 {
                return Err(invalid());
            }
            stream
                .read_exact(&mut byte)
                .await
                .map_err(io::Error::other)?;
            if used == 5 && byte[0] > 15 {
                return Err(invalid());
            }
            n |= u32::from(byte[0] & 127) << ((used - 1) * 7);
            used += 1;
            if byte[0] & 128 == 0 {
                break;
            }
        }
        check(n, max)?;
        if n.checked_add(used) != Some(outer) {
            return Err(invalid());
        }
        writer.write_u32(n).await?;
        let mut left = n as usize;
        while left != 0 {
            let count = left.min(CHUNK);
            stream
                .read_exact(&mut chunk[..count])
                .await
                .map_err(io::Error::other)?;
            writer.write_all(&chunk[..count]).await?;
            left -= count;
        }
    }
}
async fn outgoing(
    stream: &PeerStream,
    reader: &mut (impl AsyncRead + Unpin),
    max: u32,
) -> io::Result<()> {
    let mut chunk = vec![0; CHUNK];
    loop {
        let mut prefix = [0; 4];
        // A clean boundary EOF drains every preceding frame and acknowledges FIN.
        // A partial prefix/body remains a malformed/cancelled control stream.
        if reader.read(&mut prefix[..1]).await? == 0 {
            return stream.finish().await.map_err(io::Error::other);
        }
        reader.read_exact(&mut prefix[1..]).await?;
        let n = u32::from_be_bytes(prefix);
        check(n, max)?;
        let encoded = varint(n);
        let outer = n
            .checked_add(1 + encoded.len() as u32)
            .ok_or_else(invalid)?;
        check(outer, max)?;
        let mut header = outer.to_be_bytes().to_vec();
        header.push(0x42);
        header.extend(encoded);
        stream.write_all(&header).await.map_err(io::Error::other)?;
        let mut left = n as usize;
        while left != 0 {
            let count = left.min(CHUNK);
            reader.read_exact(&mut chunk[..count]).await?;
            stream
                .write_all(&chunk[..count])
                .await
                .map_err(io::Error::other)?;
            left -= count;
        }
    }
}
