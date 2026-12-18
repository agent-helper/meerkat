//! Codex's shared app-server daemon: WebSocket over its Unix control socket (an AF_UNIX
//! socket on Windows too).
use crate::{Limits, SdkError, process::Process};
use std::path::Path;

#[cfg(windows)]
mod windows;

#[cfg(any(unix, windows))]
fn log_io(stage: &str, error: &std::io::Error) {
    log::debug!(
        "Codex daemon stage={stage} kind={:?} os_error={} error={error}",
        error.kind(),
        error
            .raw_os_error()
            .map_or_else(|| "none".to_owned(), |code| code.to_string())
    );
}

#[cfg(any(unix, windows))]
fn log_ws(stage: &str, error: &tokio_tungstenite::tungstenite::Error) {
    use tokio_tungstenite::tungstenite::Error;
    // Never include response bodies, headers or frames.
    match error {
        Error::Io(e) => log_io(stage, e),
        Error::Http(response) => log::debug!(
            "Codex daemon stage={stage} HTTP status={}",
            response.status()
        ),
        Error::Protocol(e) => log::debug!("Codex daemon stage={stage} protocol={e}"),
        _ => log::debug!("Codex daemon stage={stage} WebSocket error"),
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) async fn connect(_socket: &Path, _limits: &Limits) -> Result<Process, SdkError> {
    Err(SdkError::Unsupported)
}

/// Same channels as a stdio child, one JSON-RPC message per text frame. Nothing is spawned,
/// so the outcome has no exit code; the daemon outlives every connection.
#[cfg(any(unix, windows))]
pub(crate) async fn connect(socket: &Path, limits: &Limits) -> Result<Process, SdkError> {
    use crate::{ExitSummary, process::Outcome};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::Value;
    use std::sync::{Arc, Mutex};
    use tokio::sync::{mpsc, watch};
    use tokio_tungstenite::tungstenite::{
        Error, Message, error::ProtocolError, protocol::WebSocketConfig,
    };

    if !limits.valid() {
        return Err(SdkError::InvalidOptions);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(limits.frame_bytes))
        .max_frame_size(Some(limits.frame_bytes));
    let handshake = async {
        #[cfg(unix)]
        let stream = tokio::net::UnixStream::connect(socket)
            .await
            .inspect_err(|e| log_io("socket.connect", e));
        #[cfg(windows)]
        let stream = windows::connect(socket).await;
        let stream = stream.map_err(|_| SdkError::Io)?;
        // The upgrade request needs a host even though the socket path addresses the daemon.
        tokio_tungstenite::client_async_with_config("ws://localhost/", stream, Some(config))
            .await
            .inspect_err(|e| log_ws("websocket.handshake", e))
            .map_err(|_| SdkError::Io)
    };
    let (mut ws, _) = tokio::time::timeout(limits.init_timeout, handshake)
        .await
        .map_err(|_| SdkError::ControlTimeout)??;
    let (writes, mut input) = mpsc::channel::<Value>(limits.queued_writes);
    let (frames_tx, frames) = mpsc::channel(limits.queued_events);
    let (shutdown, mut stop) = watch::channel(false);
    let (outcome_tx, outcome) = watch::channel(None);
    let failure = Arc::new(Mutex::new(None));
    let pump_failure = failure.clone();
    let pump_stop = shutdown.clone();
    let stopped = shutdown.subscribe();
    let grace = limits.close_grace;
    tokio::spawn(async move {
        let pump = async {
            loop {
                tokio::select! {
                    frame = ws.next() => {
                        // Nobody reads after shutdown; late frames must not fill the queue.
                        if *stopped.borrow() {
                            return Ok(());
                        }
                        let text = match frame {
                            Some(Ok(Message::Text(text))) => text,
                            // Like a child exiting: the daemon closed or went away.
                            Some(Ok(Message::Close(_)))
                            | None
                            | Some(Err(Error::Protocol(
                                ProtocolError::ResetWithoutClosingHandshake,
                            ))) => return Ok(()),
                            Some(Ok(Message::Binary(_))) => return Err(SdkError::Protocol),
                            // tungstenite answers pings itself.
                            Some(Ok(_)) => continue,
                            Some(Err(Error::Capacity(_))) => return Err(SdkError::FrameTooLarge),
                            Some(Err(Error::Io(e))) => {
                                log_io("websocket.read", &e);
                                return Err(SdkError::Io);
                            }
                            Some(Err(_)) => return Err(SdkError::Protocol),
                        };
                        let v = serde_json::from_str(&text).map_err(|_| SdkError::Protocol)?;
                        frames_tx.try_send(v).map_err(|e| match e {
                            mpsc::error::TrySendError::Full(_) => SdkError::Backpressure,
                            mpsc::error::TrySendError::Closed(_) => SdkError::Closed,
                        })?;
                    }
                    v = input.recv() => {
                        let Some(v) = v else {
                            return Ok(());
                        };
                        let text = serde_json::to_string(&v).map_err(|_| SdkError::Protocol)?;
                        ws.send(Message::text(text))
                            .await
                            .inspect_err(|e| log_ws("websocket.write", e))
                            .map_err(|_| SdkError::Io)?;
                    }
                }
            }
        };
        let ended: Result<(), SdkError> = tokio::select! {
            ended = pump => ended,
            _ = async { if !*stop.borrow() { let _ = stop.changed().await; } } => Ok(()),
        };
        if let Err(e) = ended {
            pump_failure.lock().unwrap().get_or_insert(e);
        }
        pump_stop.send_replace(true);
        drop(frames_tx);
        // Best-effort closing handshake; the daemon keeps running either way.
        let _ = tokio::time::timeout(grace, async {
            let _ = ws.close(None).await;
            while let Some(Ok(_)) = ws.next().await {}
        })
        .await;
        let error = pump_failure.lock().unwrap().clone();
        outcome_tx.send_replace(Some(Outcome {
            summary: ExitSummary {
                code: None,
                forced: false,
            },
            error,
        }));
    });
    Ok(Process {
        writes,
        frames,
        shutdown,
        outcome,
        failure,
    })
}
