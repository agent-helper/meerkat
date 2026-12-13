//! `meerkat-hook.exe`: forwards one hook report from an Agent to the Host's `link.sock` on
//! Windows, as the `integrations/meerkat-hook` script does with curl on Unix. `claude`
//! sends what the Claude plugin wrote to stdin; `codex` sends a Codex hook's input.
//! The Host copies it from beside its own program
//! to `<config dir>\bin`, so it reaches the pipe of `<config dir>\link.sock` unless
//! `MEERKAT_LINK_SOCKET` names another socket. Never prints and always exits 0: no hook
//! fails because of Meerkat. Off Windows it does nothing. Built with the Host (it uses the
//! Host's link client); how it ships beside the installed Host is Task 10's. Not verified
//! on Windows yet.

fn main() {
    #[cfg(windows)]
    let _ = forward();
}

#[cfg(windows)]
fn forward() -> std::io::Result<()> {
    use meerkat_host::{link, runtime::Provider};
    use std::io::{ErrorKind, Read};
    use std::path::{Path, PathBuf};
    /// The receiver's limit; a larger report would be refused.
    const LIMIT: u64 = 1024 * 1024;
    let provider = match std::env::args().nth(1).as_deref() {
        Some("claude") => Provider::Claude,
        Some("codex") => Provider::Codex,
        _ => return Err(ErrorKind::InvalidInput.into()),
    };
    // All of the input is read, so the Agent's write never fails.
    let mut stdin = std::io::stdin().lock();
    let mut body = Vec::new();
    (&mut stdin).take(LIMIT + 1).read_to_end(&mut body)?;
    if body.len() as u64 > LIMIT {
        std::io::copy(&mut stdin, &mut std::io::sink())?;
        return Err(ErrorKind::InvalidData.into());
    }
    let socket = match std::env::var_os("MEERKAT_LINK_SOCKET") {
        Some(socket) => PathBuf::from(socket),
        None => {
            let exe = std::env::current_exe()?;
            let config = exe.parent().and_then(Path::parent);
            link::socket_path(config.ok_or(ErrorKind::NotFound)?)
        }
    };
    link::forward(&socket, provider, &body, &[])
}
