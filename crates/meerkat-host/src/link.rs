//! `link.sock`: a minimal HTTP receiver for hook reports from the meerkat-link Claude
//! plugin (`POST /v1/claude`) and the Codex hook forwarder (`POST /v1/codex`), over a Unix
//! socket, or on Windows over a named pipe named after the socket's path. Only the subset
//! those clients use is implemented: `POST`, `Content-Length`, `Expect: 100-continue`,
//! `Connection: close`.
use super::runtime::Provider;
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

/// One validated report. `hook` always carries a `hook_event_name`.
#[derive(Clone, Debug)]
pub struct LinkRequest {
    pub provider: Provider,
    pub hook: Value,
    pub parent_pid: Option<u32>,
    pub interactive: Option<bool>,
}

pub fn socket_path(user_dir: &Path) -> PathBuf {
    user_dir.join("link.sock")
}

#[cfg(not(any(unix, windows)))]
pub struct LinkServer;

#[cfg(not(any(unix, windows)))]
pub fn serve(
    _path: &Path,
    _on_request: impl FnMut(LinkRequest) + Send + 'static,
) -> io::Result<LinkServer> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(unix)]
pub use unix::{LinkServer, serve};
#[cfg(windows)]
pub use windows::{LinkServer, forward, serve};

/// The named pipe that stands for the socket at `path` on Windows: `\\.\pipe\meerkat-link-`
/// and the FNV-1a hash of the path's UTF-16. Plain drive and UNC paths are spelled like
/// the canonical paths the Host uses, with backslashes and lowercase ASCII. A name, not
/// a secret: the pipe lets its user alone in.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn pipe_name(path: &Path) -> PathBuf {
    let text = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    // Keep the existing pipe name of the canonical config path across Host upgrades.
    let text = if text.starts_with(r"\\?\") || text.starts_with(r"\\.\") {
        text
    } else if let Some(unc) = text.strip_prefix(r"\\") {
        format!(r"\\?\unc\{unc}")
    } else if text.as_bytes().get(1..3) == Some(b":\\") {
        format!(r"\\?\{text}")
    } else {
        text
    };
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for unit in text.encode_utf16() {
        hash = (hash ^ u64::from(unit)).wrapping_mul(0x0100_0000_01b3);
    }
    format!(r"\\.\pipe\meerkat-link-{hash:016x}").into()
}

/// Request bodies above this are refused with 413.
const MAX_BODY: usize = 1024 * 1024;
/// Longest request/header line accepted.
const MAX_LINE: u64 = 8 * 1024;
const MAX_HEADERS: usize = 64;
/// Most unread bytes swallowed after a refusal, so the client sees the reply
/// instead of a reset.
#[cfg(unix)]
const MAX_DRAIN: u64 = 2 * MAX_BODY as u64;

fn reply(out: &mut impl Write, status: u16) -> io::Result<()> {
    let reason = match status {
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Payload Too Large",
    };
    write!(
        out,
        "HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

/// `Ok(Err(status))` is a well-formed refusal; `Err` is a broken connection.
fn read_request(
    reader: &mut impl BufRead,
    out: &mut impl Write,
) -> io::Result<Result<LinkRequest, u16>> {
    let line = read_line(reader)?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next(), parts.next());

    let mut length = 0usize;
    let mut expect_continue = false;
    let mut parent = None;
    for _ in 0..MAX_HEADERS {
        let line = read_line(reader)?;
        let line = line.trim_end();
        if line.is_empty() {
            let provider = match (method, target) {
                (Some("POST"), Some("/v1/claude")) => Provider::Claude,
                (Some("POST"), Some("/v1/antigravity")) => Provider::Antigravity,
                (Some("POST"), Some("/v1/codex")) => Provider::Codex,
                _ => return Ok(Err(404)),
            };
            if length > MAX_BODY {
                return Ok(Err(413));
            }
            if expect_continue {
                out.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body)?;
            return Ok(parse(provider, &body, parent));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Ok(Err(400));
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => match value.parse() {
                Ok(n) => length = n,
                Err(_) => return Ok(Err(400)),
            },
            "expect" => expect_continue = value.eq_ignore_ascii_case("100-continue"),
            "x-meerkat-parent" => parent = value.parse().ok(),
            _ => {}
        }
    }
    Ok(Err(400))
}

fn read_line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    let n = reader.by_ref().take(MAX_LINE).read_line(&mut line)?;
    if n == 0 || !line.ends_with('\n') {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(line)
}

fn parse(provider: Provider, body: &[u8], parent_pid: Option<u32>) -> Result<LinkRequest, u16> {
    let json: Value = serde_json::from_slice(body).map_err(|_| 400u16)?;
    let has_event = |hook: &Value| hook.get("hook_event_name").is_some_and(Value::is_string);
    match provider {
        Provider::Antigravity => {
            let id = json["conversationId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(400u16)?;
            let root = json["rootConversationId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            let error = json["error"].as_str().unwrap_or_default();
            let name = match json["hookEventName"].as_str() {
                Some("Stop") if json["fullyIdle"] == false => "StillRunning",
                Some("Stop") if json["terminationReason"] == "USER_CANCELED" => "Interrupt",
                Some("Stop") if !error.is_empty() || json["terminationReason"] == "ERROR" => {
                    "StopFailure"
                }
                Some(name @ ("SessionStart" | "UserPromptSubmit" | "Stop")) => name,
                _ => return Err(400),
            };
            let mut hook = serde_json::json!({
                "hook_event_name": name,
                "session_id": root,
                "cwd": json["cwd"],
                "error": error,
                "last_assistant_message": json["terminationReason"]
            });
            if id != root {
                hook["agent_id"] = id.into();
            }
            Ok(LinkRequest {
                provider,
                hook,
                parent_pid: None,
                interactive: None,
            })
        }
        Provider::Codex if has_event(&json) => Ok(LinkRequest {
            provider,
            hook: json,
            parent_pid,
            interactive: None,
        }),
        Provider::Claude if json.get("hook").is_some_and(has_event) => Ok(LinkRequest {
            provider,
            parent_pid: None,
            interactive: json.get("interactive").and_then(Value::as_bool),
            hook: json["hook"].clone(),
        }),
        _ => Err(400),
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::BufReader;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::mpsc::{self, Sender};
    use std::thread::JoinHandle;
    use std::time::Duration;

    const READ_TIMEOUT: Duration = Duration::from_secs(2);
    /// Pause after a failed `accept` (such as too many open files): the connection stays
    /// in the backlog, so `poll` would report it again at once.
    const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

    /// Keeps the socket alive; dropping it stops accepting and removes the file.
    pub struct LinkServer {
        path: PathBuf,
        /// Identity of the socket file we bound, so drop never removes a replacement.
        file: (u64, u64),
        /// Closing this end wakes the accept thread, independent of the path.
        waker: UnixStream,
        accept: Option<JoinHandle<()>>,
    }

    fn identity(path: &Path) -> io::Result<(u64, u64)> {
        let meta = std::fs::metadata(path)?;
        Ok((meta.dev(), meta.ino()))
    }

    /// Each connection is read on its own thread, so a stalled client holds up no other.
    /// `on_request` runs on a single dispatch thread, one report at a time in the order
    /// they were read: one that takes long to handle is never overtaken by a later one of
    /// the same session. The dispatch thread ends once the server is dropped and the
    /// reports already read are handled.
    pub fn serve(
        path: &Path,
        mut on_request: impl FnMut(LinkRequest) + Send + 'static,
    ) -> io::Result<LinkServer> {
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        let file = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .and_then(|()| identity(path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(path);
            })?;
        listener.set_nonblocking(true)?;
        let (waker, wake) = UnixStream::pair()?;
        let (queue, queued) = mpsc::channel();
        std::thread::Builder::new()
            .name("link-dispatch".into())
            .spawn(move || queued.into_iter().for_each(&mut on_request))?;
        let accept = std::thread::Builder::new()
            .name("link-accept".into())
            .spawn(move || accept_loop(&listener, &wake, &queue))?;
        Ok(LinkServer {
            path: path.to_path_buf(),
            file,
            waker,
            accept: Some(accept),
        })
    }

    impl Drop for LinkServer {
        fn drop(&mut self) {
            let _ = self.waker.shutdown(std::net::Shutdown::Both);
            if let Some(accept) = self.accept.take() {
                let _ = accept.join();
            }
            if identity(&self.path).is_ok_and(|now| now == self.file) {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    /// Blocks in `poll` on the listener and the wake pipe; ends when the pipe closes.
    fn accept_loop(listener: &UnixListener, wake: &UnixStream, queue: &Sender<LinkRequest>) {
        let mut fds = [
            libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        loop {
            // SAFETY: `fds` is a valid array of two pollfd structs.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
            if ready < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            if fds[1].revents != 0 {
                return;
            }
            loop {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        log::debug!("link: cannot accept a connection: {err}");
                        std::thread::sleep(ACCEPT_BACKOFF);
                        break;
                    }
                };
                let queue = queue.clone();
                let spawned =
                    std::thread::Builder::new()
                        .name("link-conn".into())
                        .spawn(move || {
                            if let Err(err) = handle(stream, &queue) {
                                log::debug!("link: connection dropped: {err}");
                            }
                        });
                if let Err(err) = spawned {
                    log::debug!("link: cannot spawn connection thread: {err}");
                }
            }
        }
    }

    fn handle(stream: UnixStream, queue: &Sender<LinkRequest>) -> io::Result<()> {
        // Accepted sockets may inherit the listener's non-blocking mode (BSD/macOS).
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(READ_TIMEOUT))?;
        stream.set_write_timeout(Some(READ_TIMEOUT))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut out = stream;

        let request = match read_request(&mut reader, &mut out)? {
            Ok(request) => request,
            Err(status) => {
                log::debug!("link: rejected request with {status}");
                reply(&mut out, status)?;
                let _ = out.shutdown(std::net::Shutdown::Write);
                let _ = io::copy(&mut reader.take(MAX_DRAIN), &mut io::sink());
                return Ok(());
            }
        };
        // Queued as soon as it is read, so a client that has its reply knows its report is
        // ahead of anything it sends next. The client (a hook its agent waits for) never
        // waits for the handling, which may take a while, on the dispatch thread; a report
        // is handled even if the client left early.
        let _ = queue.send(request);
        let replied = reply(&mut out, 204);
        let _ = out.shutdown(std::net::Shutdown::Both);
        replied
    }
}

#[cfg(windows)]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_folder_has_one_pipe_however_it_is_spelled() {
        let pipe = pipe_name(Path::new(r"C:\Users\Lee\AppData\Roaming\Meerkat\link.sock"));
        let text = pipe.to_string_lossy();
        assert!(text.starts_with(r"\\.\pipe\meerkat-link-"), "{text}");
        assert_eq!(text.len(), r"\\.\pipe\meerkat-link-".len() + 16);
        assert_eq!(
            pipe_name(Path::new("c:/users/lee/appdata/roaming/meerkat/link.sock")),
            pipe
        );
        assert_ne!(
            pipe_name(Path::new(r"C:\Users\Lee\AppData\Roaming\Other\link.sock")),
            pipe
        );
    }

    #[test]
    fn canonical_windows_paths_name_the_same_pipe_as_plain_paths() {
        for (canonical, plain) in [
            (
                r"\\?\C:\Users\Lee\Meerkat\link.sock",
                r"C:\Users\Lee\Meerkat\link.sock",
            ),
            (
                r"\\?\UNC\server\share\Meerkat\link.sock",
                r"\\server\share\Meerkat\link.sock",
            ),
        ] {
            assert_eq!(pipe_name(Path::new(canonical)), pipe_name(Path::new(plain)));
        }
    }
}

#[test]
fn antigravity_maps_root_and_terminal_events() {
    let mut raw = serde_json::json!({"conversationId":"child","rootConversationId":"root","hookEventName":"Stop","terminationReason":"ERROR","error":"failed"});
    let parse_hook = |raw: &Value| {
        parse(
            Provider::Antigravity,
            &serde_json::to_vec(raw).unwrap(),
            None,
        )
        .unwrap()
        .hook
    };
    let hook = parse_hook(&raw);
    assert_eq!(hook["session_id"], "root");
    assert_eq!(hook["agent_id"], "child");
    assert_eq!(hook["hook_event_name"], "StopFailure");
    raw["terminationReason"] = "USER_CANCELED".into();
    assert_eq!(parse_hook(&raw)["hook_event_name"], "Interrupt");
    raw["fullyIdle"] = false.into();
    assert_eq!(parse_hook(&raw)["hook_event_name"], "StillRunning");
    assert!(parse(Provider::Antigravity, b"{}", None).is_err());
}
