use crate::connection::ConnectionInner;
use crate::{Error, Result, transport};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// Concurrent read/write operations use independent locks. There is one reader
/// and one writer at a time; cancellation invalidates the entire partial stream.
pub struct PeerStream {
    send: Mutex<iroh::endpoint::SendStream>,
    recv: Mutex<iroh::endpoint::RecvStream>,
    _connection: Arc<ConnectionInner>,
    cancelled: CancellationToken,
    send_finished: AtomicBool,
}
impl PeerStream {
    pub(crate) fn new(
        send: iroh::endpoint::SendStream,
        recv: iroh::endpoint::RecvStream,
        connection: Arc<ConnectionInner>,
    ) -> Self {
        Self {
            send: Mutex::new(send),
            recv: Mutex::new(recv),
            _connection: connection,
            cancelled: CancellationToken::new(),
            send_finished: AtomicBool::new(false),
        }
    }
    /// Returns zero only on clean FIN. Cancelling a partial read resets this stream.
    pub async fn read_some(&self, bytes: &mut [u8]) -> Result<usize> {
        let mut operation = Operation {
            stream: self,
            complete: false,
        };
        let count = tokio::select! {
            biased;
            _ = self.cancelled.cancelled() => return Err(Error::Closed),
            result = async { self.recv.lock().await.read(bytes).await } => result.map_err(transport)?.unwrap_or(0),
        };
        operation.complete = true;
        Ok(count)
    }
    pub async fn read_exact(&self, bytes: &mut [u8]) -> Result<()> {
        let mut operation = Operation {
            stream: self,
            complete: false,
        };
        tokio::select! {
            biased;
            _ = self.cancelled.cancelled() => return Err(Error::Closed),
            result = async { self.recv.lock().await.read_exact(bytes).await } => result.map_err(transport)?,
        }
        operation.complete = true;
        Ok(())
    }
    pub async fn write_all(&self, bytes: &[u8]) -> Result<()> {
        let mut operation = Operation {
            stream: self,
            complete: false,
        };
        tokio::select! {
            biased;
            _ = self.cancelled.cancelled() => return Err(Error::Closed),
            result = async { self.send.lock().await.write_all(bytes).await } => result.map_err(transport)?,
        }
        operation.complete = true;
        Ok(())
    }
    /// Sends FIN and waits until the peer acknowledges all queued bytes. This is
    /// transport delivery, not business acknowledgement. Cancellation resets the stream.
    pub async fn finish(&self) -> Result<()> {
        let mut operation = Operation {
            stream: self,
            complete: false,
        };
        tokio::select! {
            biased;
            _ = self.cancelled.cancelled() => return Err(Error::Closed),
            result = async {
                let mut send = self.send.lock().await;
                send.finish().map_err(transport)?;
                if send.stopped().await.map_err(transport)?.is_some() { return Err(Error::Closed); }
                Ok(())
            } => result?,
        }
        self.send_finished.store(true, Ordering::Release);
        operation.complete = true;
        Ok(())
    }
    pub fn cancel(&self) {
        self.cancelled.cancel();
        if let Ok(mut send) = self.send.try_lock() {
            let _ = send.reset(1u32.into());
        }
        if let Ok(mut recv) = self.recv.try_lock() {
            let _ = recv.stop(1u32.into());
        }
    }

    /// Bridges this QUIC stream bidirectionally with a TCP stream until both directions finish
    /// or either side errors. Uses bounded 32 KiB buffers per direction.
    pub async fn bridge_tcp(self, tcp: tokio::net::TcpStream) -> Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let stream = Arc::new(self);
        let (mut tcp_read, mut tcp_write) = tcp.into_split();

        let to_quic = {
            let stream = Arc::clone(&stream);
            async move {
                let mut buf = vec![0u8; 32 * 1024];
                loop {
                    let n = tcp_read.read(&mut buf).await.map_err(transport)?;
                    if n == 0 {
                        let _ = stream.finish().await;
                        return Ok::<(), Error>(());
                    }
                    stream.write_all(&buf[..n]).await?;
                }
            }
        };

        let to_tcp = {
            let stream = Arc::clone(&stream);
            async move {
                let mut buf = vec![0u8; 32 * 1024];
                loop {
                    let n = stream.read_some(&mut buf).await?;
                    if n == 0 {
                        let _ = tcp_write.shutdown().await;
                        return Ok::<(), Error>(());
                    }
                    tcp_write.write_all(&buf[..n]).await.map_err(transport)?;
                }
            }
        };

        let result = tokio::try_join!(to_quic, to_tcp).map(|((), ())| ());
        if result.is_err() {
            stream.cancel();
        }
        result
    }
}
impl Drop for PeerStream {
    fn drop(&mut self) {
        // Exclusive ownership here: there cannot be a surviving operation lock.
        if !self.send_finished.load(Ordering::Acquire) {
            let _ = self.send.get_mut().reset(1u32.into());
        }
        let _ = self.recv.get_mut().stop(1u32.into());
    }
}
struct Operation<'a> {
    stream: &'a PeerStream,
    complete: bool,
}
impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if !self.complete {
            self.stream.cancel();
        }
    }
}
