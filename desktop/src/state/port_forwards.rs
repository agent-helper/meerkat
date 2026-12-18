//! Loopback URL detection and rewriting for remote Host port forwarding (RM-001).

use meerkat_protocol::view::HostId;

/// A parsed loopback HTTP(S) URL pointing to `localhost`, `127.0.0.1`, or `[::1]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopbackUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub suffix: String,
}

impl LoopbackUrl {
    /// Rewrites the URL to point to `127.0.0.1:<local_port>` (keeping `localhost` when the
    /// original host was `localhost` and the port was not remapped so Host-header checks pass).
    pub fn rewritten(&self, local_port: u16) -> String {
        let host = if self.host.eq_ignore_ascii_case("localhost") {
            "localhost"
        } else {
            "127.0.0.1"
        };
        format!("{}://{}:{}{}", self.scheme, host, local_port, self.suffix)
    }
}

/// Pending confirmation prompt shown before establishing a new remote port forward.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortForwardPrompt {
    pub host_id: HostId,
    pub host_name: String,
    pub url: String,
    pub remote_port: u16,
}

/// Parses an HTTP/HTTPS URL targeting a loopback host (`localhost`, `127.0.0.1`, or `[::1]`).
/// Returns `None` for non-HTTP(S) schemes or non-loopback hosts so LAN/external URLs are
/// never forwarded.
pub fn parse_loopback_url(url: &str) -> Option<LoopbackUrl> {
    let trimmed = url.trim();
    let (scheme, rest, default_port) = if let Some(rest) = trimmed.strip_prefix("http://") {
        ("http", rest, 80u16)
    } else {
        let rest = trimmed.strip_prefix("https://")?;
        ("https", rest, 443u16)
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let suffix = &rest[authority_end..];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }

    let (host, port_str) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let close = after_bracket.find(']')?;
        let host = &after_bracket[..close];
        let tail = &after_bracket[close + 1..];
        let port = match tail {
            "" => None,
            s => Some(s.strip_prefix(':')?),
        };
        (host, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };

    let is_loopback =
        host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1";
    if !is_loopback {
        return None;
    }

    let port = match port_str {
        Some(p) => {
            let parsed: u16 = p.parse().ok()?;
            if parsed == 0 {
                return None;
            }
            parsed
        }
        None => default_port,
    };

    Some(LoopbackUrl {
        scheme: scheme.to_owned(),
        host: host.to_owned(),
        port,
        suffix: suffix.to_owned(),
    })
}

/// Rewrites `url` to target `local_port` on loopback if `url` is a loopback HTTP(S) URL;
/// otherwise returns `http://127.0.0.1:<local_port>`.
pub fn rewrite_loopback_url(url: &str, local_port: u16) -> String {
    match parse_loopback_url(url) {
        Some(parsed) => parsed.rewritten(local_port),
        None => format!("http://127.0.0.1:{local_port}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_rewrites_loopback_urls() {
        let u = parse_loopback_url("http://localhost:3000/app?tab=1#top").unwrap();
        assert_eq!(u.port, 3000);
        assert_eq!(u.rewritten(3000), "http://localhost:3000/app?tab=1#top");
        assert_eq!(u.rewritten(54321), "http://localhost:54321/app?tab=1#top");

        let v4 = parse_loopback_url("http://127.0.0.1:8080/health").unwrap();
        assert_eq!(v4.port, 8080);
        assert_eq!(v4.rewritten(8080), "http://127.0.0.1:8080/health");

        let v6 = parse_loopback_url("http://[::1]:5173").unwrap();
        assert_eq!(v6.port, 5173);
        assert_eq!(v6.rewritten(5173), "http://127.0.0.1:5173");

        let default_http = parse_loopback_url("http://localhost/docs").unwrap();
        assert_eq!(default_http.port, 80);

        let default_https = parse_loopback_url("https://localhost").unwrap();
        assert_eq!(default_https.port, 443);
    }

    #[test]
    fn rejects_non_loopback_and_invalid_urls() {
        assert!(parse_loopback_url("https://github.com/agent-helper/meerkat").is_none());
        assert!(parse_loopback_url("http://192.168.1.20:3000").is_none());
        assert!(parse_loopback_url("http://10.0.0.1:8080").is_none());
        assert!(parse_loopback_url("http://localhost:0").is_none());
        assert!(parse_loopback_url("ws://localhost:3000").is_none());
        assert!(parse_loopback_url("mailto:test@localhost").is_none());
    }
}
