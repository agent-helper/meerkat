//! Open links selected in the desktop interface.
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::open_url;

#[cfg(not(windows))]
pub use platform::open_url;

#[cfg(not(windows))]
mod platform {
    use std::ffi::OsStr;
    pub fn open_url(url: &str) -> Result<(), String> {
        run_checked("open".as_ref(), &[url.as_ref()])
    }
    fn run_checked(program: &OsStr, args: &[&OsStr]) -> Result<(), String> {
        let output = run(program, args).map_err(|e| e.to_string())?;
        if output.success {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let summary = stderr.trim().lines().next().unwrap_or_default();
        Err(if summary.is_empty() {
            "command failed".to_owned()
        } else {
            summary.chars().take(200).collect()
        })
    }

    /// What a command printed, and whether it succeeded.
    struct Output {
        success: bool,
        stderr: Vec<u8>,
    }

    /// Runs `program` with `args`, killed after a few seconds: jumps run off the UI thread one
    /// at a time, and a hung CLI must not hold the next.
    fn run(program: &OsStr, args: &[&OsStr]) -> std::io::Result<Output> {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        const DEADLINE: Duration = Duration::from_secs(3);
        fn drain(mut pipe: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<Vec<u8>> {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                let _ = tx.send(buf);
            });
            rx
        }
        let mut command = Command::new(program);
        let mut child = command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let stderr = drain(child.stderr.take().expect("stderr is piped"));
        let deadline = Instant::now() + DEADLINE;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "command timed out",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Ok(Output {
            success: status.success(),
            stderr: stderr
                .recv_timeout(Duration::from_millis(500))
                .unwrap_or_default(),
        })
    }
}
