//! Local IPC: a Unix domain socket at the instance endpoint, or on Windows its Named Pipe.
//! Pipe names are machine-wide, so a pipe is spoken to only when the process serving it
//! runs as this user (not verified on Windows yet). Other platforms refuse
//! `Endpoint::Local` explicitly.

use std::sync::Arc;

use meerkat_service_manager::InstancePaths;

use super::Connector;
use crate::ClientError;

#[cfg(unix)]
pub(crate) fn connector(paths: &InstancePaths) -> Result<Arc<dyn Connector>, ClientError> {
    Ok(Arc::new(Uds {
        path: paths.endpoint.clone(),
    }))
}

#[cfg(windows)]
pub(crate) fn connector(paths: &InstancePaths) -> Result<Arc<dyn Connector>, ClientError> {
    let owner = meerkat_service_manager::win32::Sid::current_user()
        .map_err(|error| ClientError::Connect(format!("Cannot read this user's SID: {error}")))?;
    Ok(Arc::new(pipe::Pipe {
        name: paths.endpoint.clone(),
        owner,
    }))
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn connector(_paths: &InstancePaths) -> Result<Arc<dyn Connector>, ClientError> {
    Err(ClientError::Unsupported(
        "local IPC is not implemented on this platform",
    ))
}

#[cfg(unix)]
struct Uds {
    path: std::path::PathBuf,
}

#[cfg(unix)]
impl Connector for Uds {
    fn connect(&self) -> super::ConnectFuture<'_> {
        Box::pin(async move {
            let stream = tokio::net::UnixStream::connect(&self.path)
                .await
                .map_err(|error| {
                    ClientError::Connect(format!("{}: {error}", self.path.display()))
                })?;
            Ok((Box::new(stream) as super::BoxTransport).into())
        })
    }
}

#[cfg(windows)]
mod pipe {
    use super::super::{BoxTransport, ConnectFuture, Connector};
    use crate::ClientError;
    use meerkat_service_manager::win32::Sid;
    use std::os::windows::io::AsRawHandle as _;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;

    /// How long to wait for a free instance: the Host opens the next one right after a
    /// client connects.
    const BUSY_WAIT: Duration = Duration::from_secs(2);

    pub(super) struct Pipe {
        pub(super) name: PathBuf,
        /// Who must serve the pipe: this user, unless a test says otherwise.
        pub(super) owner: Sid,
    }

    impl Connector for Pipe {
        fn connect(&self) -> ConnectFuture<'_> {
            Box::pin(async move {
                let deadline = Instant::now() + BUSY_WAIT;
                let pipe = loop {
                    // Identification-level impersonation only (Tokio's default): the server
                    // cannot act as this user.
                    match ClientOptions::new().open(&self.name) {
                        Ok(pipe) => break pipe,
                        Err(error)
                            if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                                && Instant::now() < deadline =>
                        {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                        Err(error) => {
                            return Err(ClientError::Connect(format!(
                                "{}: {error}",
                                self.name.display()
                            )));
                        }
                    }
                };
                match server_user(&pipe) {
                    Ok(server) if server == self.owner => {
                        Ok((Box::new(pipe) as BoxTransport).into())
                    }
                    Ok(server) => Err(ClientError::Connect(format!(
                        "{} is served by a process of another user ({server:?}); refusing it",
                        self.name.display()
                    ))),
                    Err(error) => Err(ClientError::Connect(format!(
                        "{}: cannot tell who serves it: {error}",
                        self.name.display()
                    ))),
                }
            })
        }
    }

    /// The user the serving process runs as, as the kernel names that process.
    fn server_user(pipe: &NamedPipeClient) -> std::io::Result<Sid> {
        let mut pid = 0;
        // SAFETY: a connected pipe handle and a valid out pointer.
        if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Sid::of_process(pid)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tokio::net::windows::named_pipe::ServerOptions;

        fn name(tag: &str) -> PathBuf {
            format!(r"\\.\pipe\meerkat-client-test-{}-{tag}", std::process::id()).into()
        }

        #[tokio::test]
        async fn a_pipe_this_user_serves_is_connected() {
            let name = name("mine");
            let _server = ServerOptions::new().create(&name).unwrap();
            let pipe = Pipe {
                name,
                owner: Sid::current_user().unwrap(),
            };
            assert!(pipe.connect().await.is_ok());
        }

        #[tokio::test]
        async fn a_pipe_another_user_serves_is_refused() {
            let name = name("theirs");
            let _server = ServerOptions::new().create(&name).unwrap();
            // LocalSystem stands in for the other user: this test process is not it.
            let pipe = Pipe {
                name,
                owner: Sid::parse("S-1-5-18").unwrap(),
            };
            match pipe.connect().await {
                Err(ClientError::Connect(message)) => {
                    assert!(message.contains("another user"), "{message}")
                }
                Err(other) => panic!("{other:?}"),
                Ok(_) => panic!("spoke to another user's pipe"),
            }
        }

        #[tokio::test]
        async fn a_missing_pipe_is_a_connect_error() {
            let pipe = Pipe {
                name: name("missing"),
                owner: Sid::current_user().unwrap(),
            };
            assert!(matches!(pipe.connect().await, Err(ClientError::Connect(_))));
        }
    }
}
