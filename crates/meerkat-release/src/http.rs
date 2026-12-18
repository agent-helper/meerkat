//! Minimal HTTPS/1.1 GET client: `tokio-rustls` with the platform roots, `Connection: close`,
//! `Content-Length` and `chunked` bodies, bounded sizes and per-read timeouts.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::github::FetchError;

#[derive(Debug, Clone)]
pub struct FetchLimits {
    pub max_body: u64,
    /// Applies to connecting, the TLS handshake and every single read.
    pub timeout: Duration,
    pub max_redirects: u8,
}

impl Default for FetchLimits {
    fn default() -> Self {
        Self {
            max_body: 4 * 1024 * 1024,
            timeout: Duration::from_secs(30),
            max_redirects: 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub host: String,
    pub port: u16,
    /// Path and query, starting with `/`.
    pub target: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    pub location: Option<String>,
}

/// Receives the body of a 2xx response; other responses never reach it.
pub trait BodySink: Send {
    fn write(&mut self, chunk: &[u8]) -> Result<(), FetchError>;
}

impl Request {
    /// A GET request for an `https` URL; any other scheme is refused.
    pub fn from_url(url: &str, headers: Vec<(String, String)>) -> Result<Request, FetchError> {
        let parsed = url::Url::parse(url)
            .map_err(|e| FetchError::Malformed(format!("invalid URL {url}: {e}")))?;
        if parsed.scheme() != "https" {
            return Err(FetchError::Malformed(format!("not an https URL: {url}")));
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| FetchError::Malformed(format!("URL without host: {url}")))?
            .to_string();
        let mut target = parsed.path().to_string();
        if let Some(query) = parsed.query() {
            target.push('?');
            target.push_str(query);
        }
        Ok(Request {
            host,
            port: parsed.port().unwrap_or(443),
            target,
            headers,
        })
    }

    fn render(&self) -> String {
        let mut out = format!("GET {} HTTP/1.1\r\nHost: {}", self.target, self.host);
        if self.port != 443 {
            out.push_str(&format!(":{}", self.port));
        }
        out.push_str("\r\nConnection: close\r\nAccept-Encoding: identity\r\n");
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out
    }
}

fn io_error(e: std::io::Error) -> FetchError {
    FetchError::Io(e.to_string())
}

const MAX_HEAD: usize = 64 * 1024;
/// Longest chunk-size line (hex size plus extensions) or chunk terminator accepted.
const MAX_CHUNK_LINE: usize = 1024;

/// Buffered reader whose every read is bounded by the limits' timeout.
struct Reader<S> {
    stream: S,
    buf: Vec<u8>,
    pos: usize,
    timeout: Duration,
}

impl<S: AsyncRead + Unpin> Reader<S> {
    /// Reads more bytes; `Ok(false)` at end of stream.
    async fn fill(&mut self) -> Result<bool, FetchError> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let mut chunk = [0u8; 16 * 1024];
        let n = tokio::time::timeout(self.timeout, self.stream.read(&mut chunk))
            .await
            .map_err(|_| FetchError::Timeout)?
            .map_err(io_error)?;
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(n > 0)
    }

    async fn line(&mut self, budget: &mut usize) -> Result<String, FetchError> {
        loop {
            if let Some(i) = self.buf[self.pos..].iter().position(|b| *b == b'\n') {
                let raw = &self.buf[self.pos..self.pos + i];
                let line =
                    String::from_utf8_lossy(raw.strip_suffix(b"\r").unwrap_or(raw)).into_owned();
                self.pos += i + 1;
                *budget = budget
                    .checked_sub(i + 1)
                    .ok_or_else(|| FetchError::Malformed("response head too large".into()))?;
                return Ok(line);
            }
            if self.buf.len() - self.pos > *budget {
                return Err(FetchError::Malformed("response head too large".into()));
            }
            if !self.fill().await? {
                return Err(FetchError::Io("connection closed in response head".into()));
            }
        }
    }

    /// Passes exactly `n` bytes to the sink.
    async fn copy_exact(&mut self, mut n: u64, sink: &mut dyn BodySink) -> Result<(), FetchError> {
        while n > 0 {
            if self.pos == self.buf.len() && !self.fill().await? {
                return Err(FetchError::Io(
                    "connection closed before the body ended".into(),
                ));
            }
            let take = (self.buf.len() - self.pos).min(usize::try_from(n).unwrap_or(usize::MAX));
            sink.write(&self.buf[self.pos..self.pos + take])?;
            self.pos += take;
            n -= take as u64;
        }
        Ok(())
    }
}

pub async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    request: &Request,
    sink: &mut dyn BodySink,
    limits: &FetchLimits,
) -> Result<Head, FetchError> {
    let write = async {
        stream.write_all(request.render().as_bytes()).await?;
        stream.flush().await
    };
    tokio::time::timeout(limits.timeout, write)
        .await
        .map_err(|_| FetchError::Timeout)?
        .map_err(io_error)?;

    let mut reader = Reader {
        stream,
        buf: Vec::new(),
        pos: 0,
        timeout: limits.timeout,
    };
    let mut budget = MAX_HEAD;
    let status_line = reader.line(&mut budget).await?;
    let status: u16 = status_line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status_line.strip_prefix("HTTP/1.0 "))
        .and_then(|rest| rest.get(..3))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| FetchError::Malformed(format!("bad status line: {status_line}")))?;

    let mut location = None;
    let mut content_length: Option<u64> = None;
    let mut chunked = false;
    let mut rate_remaining: Option<String> = None;
    loop {
        let line = reader.line(&mut budget).await?;
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(FetchError::Malformed(format!("bad header line: {line}")));
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "location" => location = Some(value.to_string()),
            "content-length" => {
                content_length = Some(
                    value
                        .parse()
                        .map_err(|_| FetchError::Malformed("bad Content-Length".into()))?,
                );
            }
            "transfer-encoding" => {
                chunked = value
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("chunked"));
            }
            "x-ratelimit-remaining" => rate_remaining = Some(value.to_string()),
            _ => {}
        }
    }

    if matches!(status, 403 | 429) && rate_remaining.as_deref() == Some("0") {
        return Err(FetchError::RateLimited);
    }
    let head = Head { status, location };
    if !(200..300).contains(&status) {
        return Ok(head);
    }

    let mut limited = LimitedSink {
        inner: sink,
        seen: 0,
        max: limits.max_body,
    };
    if chunked {
        loop {
            let mut budget = MAX_CHUNK_LINE;
            let size_line = reader.line(&mut budget).await?;
            let size_text = size_line.split(';').next().unwrap_or("").trim();
            let size = u64::from_str_radix(size_text, 16)
                .map_err(|_| FetchError::Malformed(format!("bad chunk size: {size_line}")))?;
            if size == 0 {
                // trailers until the blank line
                let mut trailers = MAX_HEAD;
                while !reader.line(&mut trailers).await?.is_empty() {}
                break;
            }
            if limited.seen.saturating_add(size) > limited.max {
                return Err(FetchError::TooLarge);
            }
            reader.copy_exact(size, &mut limited).await?;
            let mut terminator = MAX_CHUNK_LINE;
            if !reader.line(&mut terminator).await?.is_empty() {
                return Err(FetchError::Malformed("chunk not followed by CRLF".into()));
            }
        }
    } else if let Some(length) = content_length {
        if length > limited.max {
            return Err(FetchError::TooLarge);
        }
        reader.copy_exact(length, &mut limited).await?;
    } else {
        // Connection: close delimits the body.
        loop {
            let available = reader.buf.len() - reader.pos;
            if available > 0 {
                limited.write(&reader.buf[reader.pos..])?;
                reader.pos = reader.buf.len();
            }
            if !reader.fill().await? {
                break;
            }
        }
    }
    Ok(head)
}

struct LimitedSink<'a> {
    inner: &'a mut dyn BodySink,
    seen: u64,
    max: u64,
}

impl BodySink for LimitedSink<'_> {
    fn write(&mut self, chunk: &[u8]) -> Result<(), FetchError> {
        self.seen += chunk.len() as u64;
        if self.seen > self.max {
            return Err(FetchError::TooLarge);
        }
        self.inner.write(chunk)
    }
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, FetchError> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            let loaded = rustls_native_certs::load_native_certs();
            let (added, _) = roots.add_parsable_certificates(loaded.certs);
            if added == 0 {
                return Err("no usable system root certificates".to_string());
            }
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| e.to_string())?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(Arc::new(config))
        })
        .clone()
        .map_err(FetchError::Tls)
}

async fn connect(
    request: &Request,
    limits: &FetchLimits,
) -> Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>, FetchError> {
    let config = tls_config()?;
    let name = rustls::pki_types::ServerName::try_from(request.host.clone())
        .map_err(|e| FetchError::Tls(e.to_string()))?;
    let connecting = async {
        let tcp = tokio::net::TcpStream::connect((request.host.as_str(), request.port))
            .await
            .map_err(io_error)?;
        tokio_rustls::TlsConnector::from(config)
            .connect(name, tcp)
            .await
            .map_err(|e| FetchError::Tls(e.to_string()))
    };
    tokio::time::timeout(limits.timeout, connecting)
        .await
        .map_err(|_| FetchError::Timeout)?
}

fn user_agent() -> (String, String) {
    (
        "User-Agent".into(),
        format!("meerkat-desktop/{}", env!("CARGO_PKG_VERSION")),
    )
}

/// Follows redirects (https only) until a 2xx answer has streamed into `sink`.
async fn fetch(
    url: &str,
    accept: Option<&str>,
    sink: &mut dyn BodySink,
    limits: &FetchLimits,
) -> Result<(), FetchError> {
    let mut current = url::Url::parse(url)
        .map_err(|e| FetchError::Malformed(format!("invalid URL {url}: {e}")))?;
    for _ in 0..=limits.max_redirects {
        let mut headers = vec![user_agent()];
        if let Some(accept) = accept {
            headers.push(("Accept".into(), accept.into()));
        }
        let request = Request::from_url(current.as_str(), headers)?;
        let stream = connect(&request, limits).await?;
        let head = exchange(stream, &request, sink, limits).await?;
        match head.status {
            200..=299 => return Ok(()),
            301 | 302 | 303 | 307 | 308 => {
                let location = head
                    .location
                    .ok_or_else(|| FetchError::Malformed("redirect without Location".into()))?;
                // `Request::from_url` on the next turn refuses a downgrade to http.
                current = current
                    .join(&location)
                    .map_err(|e| FetchError::Malformed(format!("bad redirect target: {e}")))?;
            }
            status => return Err(FetchError::Status(status)),
        }
    }
    Err(FetchError::Malformed("too many redirects".into()))
}

struct VecSink(Vec<u8>);

impl BodySink for VecSink {
    fn write(&mut self, chunk: &[u8]) -> Result<(), FetchError> {
        self.0.extend_from_slice(chunk);
        Ok(())
    }
}

pub async fn get(url: &str, limits: &FetchLimits) -> Result<Vec<u8>, FetchError> {
    get_with(url, None, limits).await
}

/// `get` with an optional `Accept` header.
pub async fn get_with(
    url: &str,
    accept: Option<&str>,
    limits: &FetchLimits,
) -> Result<Vec<u8>, FetchError> {
    let mut sink = VecSink(Vec::new());
    fetch(url, accept, &mut sink, limits).await?;
    Ok(sink.0)
}

/// Streams into a temp file next to `dest` while hashing; removes it unless `finish` succeeds.
pub(crate) struct FileSink {
    file: Option<std::fs::File>,
    tmp: PathBuf,
    dest: PathBuf,
    hasher: ring::digest::Context,
    written: u64,
    expected: u64,
    done: bool,
}

impl FileSink {
    pub(crate) fn create(dest: &Path, expected: u64) -> Result<FileSink, FetchError> {
        let name = dest
            .file_name()
            .ok_or_else(|| FetchError::Io("download destination has no file name".into()))?
            .to_string_lossy();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let tmp = dest.with_file_name(format!(".{name}.{}.{nanos}.part", std::process::id()));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(io_error)?;
        Ok(FileSink {
            file: Some(file),
            tmp,
            dest: dest.to_path_buf(),
            hasher: ring::digest::Context::new(&ring::digest::SHA256),
            written: 0,
            expected,
            done: false,
        })
    }

    /// Checks the size, moves the file into place and returns the SHA-256 hex.
    pub(crate) fn finish(mut self) -> Result<String, FetchError> {
        if self.written != self.expected {
            return Err(FetchError::Malformed(format!(
                "downloaded {} bytes, expected {}",
                self.written, self.expected
            )));
        }
        if let Some(file) = self.file.take() {
            file.sync_all().map_err(io_error)?;
        }
        std::fs::rename(&self.tmp, &self.dest).map_err(io_error)?;
        self.done = true;
        let digest = std::mem::replace(
            &mut self.hasher,
            ring::digest::Context::new(&ring::digest::SHA256),
        )
        .finish();
        Ok(crate::manifest::hex(digest.as_ref()))
    }
}

impl BodySink for FileSink {
    fn write(&mut self, chunk: &[u8]) -> Result<(), FetchError> {
        use std::io::Write;
        self.written += chunk.len() as u64;
        if self.written > self.expected {
            return Err(FetchError::Malformed(format!(
                "download exceeds the expected {} bytes",
                self.expected
            )));
        }
        self.hasher.update(chunk);
        self.file
            .as_mut()
            .ok_or_else(|| FetchError::Io("download file is closed".into()))?
            .write_all(chunk)
            .map_err(io_error)
    }
}

impl Drop for FileSink {
    fn drop(&mut self) {
        if !self.done {
            self.file.take();
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

/// Downloads `url` to `dest` (via a temp file in the same directory), verifies the size is
/// `expected_size` and returns the SHA-256 hex of what was written.
pub async fn download(
    url: &str,
    dest: &Path,
    expected_size: u64,
    limits: &FetchLimits,
) -> Result<String, FetchError> {
    let mut sink = FileSink::create(dest, expected_size)?;
    fetch(url, None, &mut sink, limits).await?;
    sink.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    fn req() -> Request {
        Request::from_url("https://example.test/a?b=1", vec![]).unwrap()
    }

    /// Runs `exchange` against a server that answers with `response` after reading the request.
    async fn run(
        response: Vec<u8>,
        limits: &FetchLimits,
    ) -> (Result<Head, FetchError>, Vec<u8>, String) {
        let (client, mut server) = duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            let mut seen = Vec::new();
            let mut byte = [0u8; 1];
            while !seen.ends_with(b"\r\n\r\n") {
                server.read_exact(&mut byte).await.unwrap();
                seen.push(byte[0]);
            }
            let _ = server.write_all(&response).await;
            let _ = server.shutdown().await;
            String::from_utf8(seen).unwrap()
        });
        let mut sink = VecSink(Vec::new());
        let head = exchange(client, &req(), &mut sink, limits).await;
        (head, sink.0, server_task.await.unwrap())
    }

    #[tokio::test]
    async fn sends_a_close_get_with_host() {
        let (head, _, request) = run(
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
            &FetchLimits::default(),
        )
        .await;
        assert_eq!(head.unwrap().status, 200);
        assert!(request.starts_with("GET /a?b=1 HTTP/1.1\r\n"));
        assert!(request.contains("Host: example.test\r\n"));
        assert!(request.contains("Connection: close\r\n"));
    }

    #[tokio::test]
    async fn reads_chunked_and_content_length_bodies() {
        let limits = FetchLimits::default();
        let (head, body, _) = run(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
            &limits,
        )
        .await;
        assert_eq!(head.unwrap().status, 200);
        assert_eq!(body, b"hello");
        let (head, body, _) = run(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nhel\r\n2;x=y\r\nlo\r\n0\r\nTrailer: v\r\n\r\n"
                .to_vec(),
            &limits,
        )
        .await;
        assert_eq!(head.unwrap().status, 200);
        assert_eq!(body, b"hello");
    }

    #[tokio::test]
    async fn truncated_bodies_are_errors() {
        let limits = FetchLimits::default();
        let (head, _, _) = run(
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello".to_vec(),
            &limits,
        )
        .await;
        assert!(matches!(head, Err(FetchError::Io(_))), "{head:?}");
        let (head, _, _) = run(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel".to_vec(),
            &limits,
        )
        .await;
        assert!(matches!(head, Err(FetchError::Io(_))), "{head:?}");
    }

    #[tokio::test]
    async fn refuses_bodies_over_the_limit() {
        let limits = FetchLimits {
            max_body: 4 * 1024 * 1024,
            ..FetchLimits::default()
        };
        let (head, body, _) = run(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5242880\r\n\r\nabc".to_vec(),
            &limits,
        )
        .await;
        assert!(matches!(head, Err(FetchError::TooLarge)), "{head:?}");
        assert!(body.is_empty());
        // chunked bodies are counted as they arrive
        let small = FetchLimits {
            max_body: 4,
            ..FetchLimits::default()
        };
        let (head, _, _) = run(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n"
                .to_vec(),
            &small,
        )
        .await;
        assert!(matches!(head, Err(FetchError::TooLarge)), "{head:?}");
    }

    #[tokio::test]
    async fn reports_redirect_location() {
        let (head, body, _) = run(
            b"HTTP/1.1 302 Found\r\nLocation: https://cdn.test/file\r\nContent-Length: 3\r\n\r\nabc"
                .to_vec(),
            &FetchLimits::default(),
        )
        .await;
        let head = head.unwrap();
        assert_eq!(head.status, 302);
        assert_eq!(head.location.as_deref(), Some("https://cdn.test/file"));
        assert!(body.is_empty(), "non-2xx bodies never reach the sink");
    }

    #[tokio::test]
    async fn maps_rate_limit_responses() {
        for status in ["403 Forbidden", "429 Too Many Requests"] {
            let response = format!(
                "HTTP/1.1 {status}\r\nX-RateLimit-Remaining: 0\r\nContent-Length: 0\r\n\r\n"
            );
            let (head, _, _) = run(response.into_bytes(), &FetchLimits::default()).await;
            assert!(
                matches!(head, Err(FetchError::RateLimited)),
                "{status}: {head:?}"
            );
        }
        // a plain 403 is just a status
        let (head, _, _) = run(
            b"HTTP/1.1 403 Forbidden\r\nX-RateLimit-Remaining: 12\r\nContent-Length: 0\r\n\r\n"
                .to_vec(),
            &FetchLimits::default(),
        )
        .await;
        assert_eq!(head.unwrap().status, 403);
    }

    #[tokio::test]
    async fn a_silent_server_times_out() {
        let (client, _server) = duplex(1024);
        let limits = FetchLimits {
            timeout: Duration::from_millis(50),
            ..FetchLimits::default()
        };
        let mut sink = VecSink(Vec::new());
        let result = exchange(client, &req(), &mut sink, &limits).await;
        assert!(matches!(result, Err(FetchError::Timeout)), "{result:?}");
    }

    #[tokio::test]
    async fn long_chunk_extensions_are_refused() {
        let limits = FetchLimits::default();
        let ext = "x".repeat(60 * 1024);
        let mut response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for _ in 0..4 {
            response.extend_from_slice(format!("1;{ext}\r\na\r\n").as_bytes());
        }
        response.extend_from_slice(b"0\r\n\r\n");
        let (head, _, _) = run(response, &limits).await;
        assert!(matches!(head, Err(FetchError::Malformed(_))), "{head:?}");
    }

    #[tokio::test]
    async fn many_small_chunks_stay_within_bounded_buffers() {
        let limits = FetchLimits::default();
        let mut response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for _ in 0..5000 {
            response.extend_from_slice(b"1;e=1\r\na\r\n");
        }
        response.extend_from_slice(b"0\r\n\r\n");
        let (head, body, _) = run(response, &limits).await;
        assert_eq!(head.unwrap().status, 200);
        assert_eq!(body.len(), 5000);
    }

    #[test]
    fn only_https_urls_are_requests() {
        assert!(Request::from_url("http://example.test/", vec![]).is_err());
        assert!(Request::from_url("file:///etc/passwd", vec![]).is_err());
        assert!(Request::from_url("not a url", vec![]).is_err());
        let r = Request::from_url("https://example.test:8443/x?y", vec![]).unwrap();
        assert_eq!((r.port, r.target.as_str()), (8443, "/x?y"));
        let r = Request::from_url("https://example.test", vec![]).unwrap();
        assert_eq!((r.port, r.target.as_str()), (443, "/"));
    }

    #[tokio::test]
    async fn download_refuses_plain_http_and_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let r = download(
            "http://example.test/x",
            &dir.path().join("x"),
            1,
            &FetchLimits::default(),
        )
        .await;
        assert!(matches!(r, Err(FetchError::Malformed(_))), "{r:?}");
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn file_sink_hashes_and_renames_on_exact_size() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("host");
        let mut sink = FileSink::create(&dest, 3).unwrap();
        sink.write(b"a").unwrap();
        sink.write(b"bc").unwrap();
        let hash = sink.finish().unwrap();
        assert_eq!(hash, crate::manifest::sha256_hex(b"abc"));
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn file_sink_removes_the_temp_file_on_size_mismatch_or_drop() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("host");
        let mut short = FileSink::create(&dest, 5).unwrap();
        short.write(b"abc").unwrap();
        assert!(short.finish().is_err());
        let mut long = FileSink::create(&dest, 2).unwrap();
        assert!(long.write(b"abc").is_err());
        drop(long);
        let _abandoned = FileSink::create(&dest, 2).map(drop);
        assert!(!dest.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn read_to_close_bodies_are_limited_too() {
        let limits = FetchLimits {
            max_body: 4,
            ..FetchLimits::default()
        };
        let (head, _, _) = run(b"HTTP/1.1 200 OK\r\n\r\nabcdefgh".to_vec(), &limits).await;
        assert!(matches!(head, Err(FetchError::TooLarge)), "{head:?}");
        let (head, body, _) = run(b"HTTP/1.1 200 OK\r\n\r\nabc".to_vec(), &limits).await;
        assert_eq!(head.unwrap().status, 200);
        assert_eq!(body, b"abc");
    }
}
