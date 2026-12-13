use crate::{CliOptions, ExitSummary, SdkError, codec::JsonlDecoder, command};
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{mpsc, watch},
    task::JoinHandle,
};

#[derive(Clone, Debug)]
pub(crate) struct Outcome {
    pub summary: ExitSummary,
    pub error: Option<SdkError>,
}
pub(crate) struct Process {
    pub pid: u32,
    pub writes: mpsc::Sender<Value>,
    pub frames: mpsc::Receiver<Value>,
    pub shutdown: watch::Sender<bool>,
    pub outcome: watch::Receiver<Option<Outcome>>,
    pub failure: Arc<Mutex<Option<SdkError>>>,
}
fn fail(error: SdkError, failure: &Mutex<Option<SdkError>>, shutdown: &watch::Sender<bool>) {
    failure.lock().unwrap().get_or_insert(error);
    shutdown.send_replace(true);
}
#[cfg(unix)]
fn signal_group(pid: u32, signal: i32) {
    // Child is the leader of its own process group. Never target the app's group.
    if let Ok(pid) = i32::try_from(pid) {
        unsafe {
            libc::kill(-pid, signal);
        }
    }
}
async fn finish_pump(mut task: JoinHandle<()>, grace: std::time::Duration) {
    if tokio::time::timeout(grace, &mut task).await.is_err() {
        task.abort();
        let _ = task.await;
    }
}
pub(crate) fn spawn(o: &CliOptions) -> Result<Process, SdkError> {
    let mut cmd = tokio::process::Command::from(command::build(o)?);
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    let (mut child, job) = process_guard::Job::spawn(&mut cmd).map_err(|_| SdkError::Spawn)?;
    #[cfg(not(windows))]
    let mut child = cmd.spawn().map_err(|_| SdkError::Spawn)?;
    let pid = child.id().ok_or(SdkError::Spawn)?;
    let mut stdin = child.stdin.take().ok_or(SdkError::Spawn)?;
    let mut stdout = child.stdout.take().ok_or(SdkError::Spawn)?;
    let mut stderr = child.stderr.take().ok_or(SdkError::Spawn)?;
    let (writes, mut input) = mpsc::channel::<Value>(o.limits.queued_writes);
    let (frames_tx, frames) = mpsc::channel(o.limits.queued_events);
    let (shutdown, mut stop) = watch::channel(false);
    let (outcome_tx, outcome) = watch::channel(None);
    let failure = Arc::new(Mutex::new(None));
    let reader_failure = failure.clone();
    let reader_stop = shutdown.clone();
    let frame_bytes = o.limits.frame_bytes;
    let reader = tokio::spawn(async move {
        let mut codec = JsonlDecoder::new(frame_bytes);
        let mut buffer = [0; 8192];
        loop {
            let decoded = match stdout.read(&mut buffer).await {
                Ok(0) => codec.finish().map(|v| (v, true)),
                Ok(n) => codec.push(&buffer[..n]).map(|v| (v, false)),
                Err(_) => Err(SdkError::Io),
            };
            match decoded {
                Ok((values, eof)) => {
                    for v in values {
                        if let Err(e) = frames_tx.try_send(v) {
                            fail(
                                if matches!(e, mpsc::error::TrySendError::Full(_)) {
                                    SdkError::Backpressure
                                } else {
                                    SdkError::Closed
                                },
                                &reader_failure,
                                &reader_stop,
                            );
                            return;
                        }
                    }
                    if eof {
                        reader_stop.send_replace(true);
                        return;
                    }
                }
                Err(e) => {
                    fail(e, &reader_failure, &reader_stop);
                    return;
                }
            }
        }
    });
    let writer_failure = failure.clone();
    let writer_stop = shutdown.clone();
    let mut writer = tokio::spawn(async move {
        while let Some(v) = input.recv().await {
            let mut bytes = match serde_json::to_vec(&v) {
                Ok(v) => v,
                Err(_) => {
                    fail(SdkError::Protocol, &writer_failure, &writer_stop);
                    return;
                }
            };
            bytes.push(b'\n');
            if stdin.write_all(&bytes).await.is_err() {
                fail(SdkError::Io, &writer_failure, &writer_stop);
                return;
            }
        }
        let _ = stdin.shutdown().await;
    });
    let tail_bytes = o.limits.stderr_bytes;
    let stderr_pump = tokio::spawn(async move {
        let mut tail = VecDeque::new();
        let mut b = [0; 8192];
        while let Ok(n) = stderr.read(&mut b).await {
            if n == 0 {
                break;
            }
            for byte in &b[..n] {
                if tail.len() == tail_bytes {
                    tail.pop_front();
                }
                if tail_bytes > 0 {
                    tail.push_back(*byte);
                }
            }
        }
        // The tail is bounded and intentionally never logged or exposed with errors.
    });
    let owner_failure = failure.clone();
    let grace = o.limits.close_grace;
    tokio::spawn(async move {
        let mut forced = false;
        let status = tokio::select! {
            status = child.wait() => status,
            _ = async { if !*stop.borrow() { let _ = stop.changed().await; } } => {
                writer.abort(); let _ = (&mut writer).await;
                match tokio::time::timeout(grace, child.wait()).await {
                    Ok(status) => status,
                    Err(_) => {
                        forced = true;
                        #[cfg(windows)] job.terminate();
                        #[cfg(unix)] signal_group(pid,libc::SIGTERM);
                        match tokio::time::timeout(grace,child.wait()).await {
                            Ok(status) => status,
                            Err(_) => {
                                #[cfg(unix)] signal_group(pid,libc::SIGKILL);
                                let _ = child.start_kill();
                                child.wait().await
                            }
                        }
                    }
                }
            }
        };
        writer.abort();
        #[cfg(windows)]
        job.terminate();
        // Descendants must not outlive the owned session, even if the leader exited first.
        #[cfg(unix)]
        signal_group(pid, libc::SIGKILL);
        finish_pump(reader, grace).await;
        finish_pump(stderr_pump, grace).await;
        let code = status.as_ref().ok().and_then(|s| s.code());
        let mut error = owner_failure.lock().unwrap().clone();
        if status.is_err() {
            error.get_or_insert(SdkError::Io);
        } else if !forced && code != Some(0) {
            error.get_or_insert(SdkError::ChildExited);
        }
        outcome_tx.send_replace(Some(Outcome {
            summary: ExitSummary { code, forced },
            error,
        }));
    });
    Ok(Process {
        pid,
        writes,
        frames,
        shutdown,
        outcome,
        failure,
    })
}
