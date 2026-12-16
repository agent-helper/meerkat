//! Newline-delimited JSON-RPC over a private agy process tree.
use serde_json::Value;
use std::{path::Path, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{mpsc, oneshot},
};

const MAX_FRAME: usize = 32 * 1024 * 1024;
type Write = (Value, Option<oneshot::Sender<Result<(), String>>>);

pub(super) struct Transport {
    child: Child,
    #[cfg(windows)]
    job: process_guard::Job,
    frames: mpsc::Receiver<Result<Value, String>>,
    writes: mpsc::Sender<Write>,
}

impl Transport {
    pub fn spawn(executable: &Path, cwd: &Path) -> Result<Self, String> {
        Self::spawn_with_env(executable, cwd, &[])
    }

    pub(super) fn spawn_with_env(
        executable: &Path,
        cwd: &Path,
        env: &[(&str, &str)],
    ) -> Result<Self, String> {
        let mut command = Command::new(executable);
        command
            .arg("acp")
            .current_dir(cwd)
            .env_clear()
            .envs(crate::runtime::login_env::current().iter())
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        let mut child = command
            .process_group(0)
            .spawn()
            .map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let (mut child, job) =
            process_guard::Job::spawn(&mut command).map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        let (frames_tx, frames) = mpsc::channel(32);
        let (writes, mut writes_rx) = mpsc::channel::<Write>(8);
        let errors = frames_tx.clone();
        tokio::spawn(async move {
            while let Some((frame, ack)) = writes_rx.recv().await {
                let mut bytes = serde_json::to_vec(&frame).expect("JSON value");
                bytes.push(b'\n');
                let result = stdin
                    .write_all(&bytes)
                    .await
                    .map_err(|e| format!("Antigravity ACP stdin: {e}"));
                if let Some(ack) = ack {
                    let _ = ack.send(result.clone());
                }
                if let Err(error) = result {
                    let _ = errors.send(Err(error)).await;
                    break;
                }
            }
        });
        tokio::spawn(async move {
            loop {
                let mut bytes = Vec::new();
                let result = match (&mut stdout)
                    .take(MAX_FRAME as u64 + 1)
                    .read_until(b'\n', &mut bytes)
                    .await
                {
                    Ok(0) => Err("Antigravity ACP closed stdout".into()),
                    Ok(n) if n > MAX_FRAME => {
                        Err("Antigravity ACP frame exceeds size limit".into())
                    }
                    Ok(_) => serde_json::from_slice(&bytes)
                        .map_err(|e| format!("Invalid Antigravity ACP JSON: {e}")),
                    Err(e) => Err(format!("Antigravity ACP stdout: {e}")),
                };
                let failed = result.is_err();
                if frames_tx.send(result).await.is_err() || failed {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            #[cfg(windows)]
            job,
            frames,
            writes,
        })
    }

    pub async fn send(&mut self, frame: Value) -> Result<(), String> {
        let (ack, rx) = oneshot::channel();
        self.writes
            .try_send((frame, Some(ack)))
            .map_err(|e| format!("Antigravity ACP write: {e}"))?;
        match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
            Ok(ack) => ack.map_err(|_| "Antigravity ACP writer stopped")?,
            Err(_) => {
                self.terminate();
                Err("Antigravity ACP stdin timed out".into())
            }
        }
    }

    // Handling a frame inside next_event must remain cancellation-safe across worker commands.
    pub fn reply(&self, frame: Value) -> Result<(), String> {
        self.writes
            .try_send((frame, None))
            .map_err(|e| format!("Antigravity ACP reply: {e}"))
    }

    pub async fn read(&mut self) -> Result<Value, String> {
        self.frames
            .recv()
            .await
            .ok_or("Antigravity ACP transport closed")?
    }

    fn terminate(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // SAFETY: spawn made the unreaped child leader of a private process group.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        #[cfg(windows)]
        self.job.terminate();
        let _ = self.child.start_kill();
    }

    pub async fn close(&mut self) {
        self.terminate();
        let _ = self.child.wait().await;
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.terminate();
    }
}
