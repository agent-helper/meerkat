//! What a link target in a message points to, told without the network or the disk: a web
//! page, a mail address, a file and the lines it names, or something else. Web links also
//! tell where they reach and what looks off about them; only the file preview acts on any
//! of it yet.
use std::{net::IpAddr, ops::Range};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Web,
    Mail,
    File(FileLink),
    /// An anchor in the message, or a scheme meerkat does not open.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLink {
    /// Decoded, without fragment or line suffix.
    pub path: String,
    /// Decoded as written, line suffix and any fragment but lines kept: tried when `path`
    /// is missing, for names that hold a `:` or `#`.
    pub whole: String,
    pub lines: Option<Lines>,
}

/// 1-based, inclusive; columns are dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    pub start: usize,
    pub end: usize,
}

pub fn classify(target: &str) -> Target {
    if target.is_empty() || target.starts_with('#') {
        return Target::Other;
    }
    if strip_scheme(target, "http://").is_some() || strip_scheme(target, "https://").is_some() {
        return Target::Web;
    }
    if strip_scheme(target, "mailto:").is_some() {
        return Target::Mail;
    }
    // Only this machine's files: `file:///…` or `file://localhost/…`.
    if let Some(rest) = strip_scheme(target, "file://") {
        let local = rest.strip_prefix("localhost").unwrap_or(rest);
        return if local.starts_with('/') {
            file(local)
        } else {
            Target::Other
        };
    }
    // `C:\…` names a drive, not a scheme; `a.rs:42` is a file and its line.
    let drive = matches!(target.as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic());
    if !drive
        && let Some(colon) = scheme_end(target)
        && suffix_lines(&target[colon + 1..]).is_none()
    {
        return Target::Other;
    }
    file(target)
}

/// Where bare `http://` and `https://` URLs are in plain text, as GFM autolinks them: up to
/// whitespace, `<`, `>`, `"`, `` ` `` or a character outside ASCII (Chinese running on after
/// a URL stays text), less the punctuation ending a sentence and brackets left unopened.
pub fn bare_urls(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(offset) = text[at..].find(['h', 'H']) {
        let start = at + offset;
        at = start + 1;
        let Some(scheme) = ["http://", "https://"]
            .into_iter()
            .find(|scheme| strip_scheme(&text[start..], scheme).is_some())
        else {
            continue;
        };
        if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
            continue;
        }
        let rest = start + scheme.len();
        let mut end = rest
            + bytes[rest..]
                .iter()
                .position(|&b| !b.is_ascii_graphic() || matches!(b, b'<' | b'>' | b'"' | b'`'))
                .unwrap_or(bytes.len() - rest);
        while end > rest {
            let url = &text[start..end];
            let unopened = |open, close| url.matches(close).count() > url.matches(open).count();
            match bytes[end - 1] {
                b'.' | b',' | b':' | b';' | b'!' | b'?' | b'*' | b'_' | b'~' | b'\'' => end -= 1,
                b')' if unopened('(', ')') => end -= 1,
                b']' if unopened('[', ']') => end -= 1,
                _ => break,
            }
        }
        let host = text[rest..end].split(['/', '?', '#']).next().unwrap_or("");
        if host.bytes().any(|b| b.is_ascii_alphanumeric()) {
            found.push(start..end);
            at = end;
        }
    }
    found
}

fn strip_scheme<'t>(target: &'t str, scheme: &str) -> Option<&'t str> {
    target
        .get(..scheme.len())
        .filter(|prefix| prefix.eq_ignore_ascii_case(scheme))
        .map(|_| &target[scheme.len()..])
}

/// Where the colon ending a URI scheme is, if `target` starts with one.
fn scheme_end(target: &str) -> Option<usize> {
    let bytes = target.as_bytes();
    if !bytes.first()?.is_ascii_alphabetic() {
        return None;
    }
    let end = bytes
        .iter()
        .position(|&b| !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')))?;
    (bytes[end] == b':').then_some(end)
}

fn file(raw: &str) -> Target {
    let (before, fragment) = match raw.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (raw, None),
    };
    let named = percent_decode(before);
    if let Some(lines) = fragment.and_then(fragment_lines) {
        return Target::File(FileLink {
            path: named.clone(),
            whole: named,
            lines: Some(lines),
        });
    }
    let whole = percent_decode(raw);
    // The first colon whose rest reads as lines, so `:42:5` is taken whole.
    let suffix = named
        .char_indices()
        .filter(|&(_, c)| c == ':')
        .find_map(|(at, _)| Some((at, suffix_lines(&named[at + 1..])?)));
    Target::File(match suffix {
        Some((at, lines)) => FileLink {
            path: named[..at].to_owned(),
            whole,
            lines: Some(lines),
        },
        None => FileLink {
            path: named,
            whole,
            lines: None,
        },
    })
}

/// `42`, `42:5` or `42-51`.
fn suffix_lines(suffix: &str) -> Option<Lines> {
    let (head, end) = match suffix.split_once('-') {
        Some((head, end)) => (head, Some(number(end)?)),
        None => (suffix, None),
    };
    let start = match head.split_once(':') {
        Some((line, column)) => number(column).and(number(line))?,
        None => number(head)?,
    };
    Some(span(start, end))
}

/// `L42`, `L42C5`, `L42-L51` or `L42C1-L51C3`.
fn fragment_lines(fragment: &str) -> Option<Lines> {
    let line = |part: &str| {
        let part = part.strip_prefix('L')?;
        match part.split_once('C') {
            Some((line, column)) => number(column).and(number(line)),
            None => number(part),
        }
    };
    let (start, end) = match fragment.split_once('-') {
        Some((start, end)) => (line(start)?, Some(line(end)?)),
        None => (line(fragment)?, None),
    };
    Some(span(start, end))
}

fn span(start: usize, end: Option<usize>) -> Lines {
    Lines {
        start,
        end: end.unwrap_or(start).max(start),
    }
}

/// A line or column number: digits only, from 1.
fn number(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|&n| n > 0)
}

/// `%XX` escapes decoded; text whose escapes are not UTF-8 stays as written.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes
            .get(at + 1..at + 3)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[at], hex) {
            (b'%', Some(byte)) => {
                decoded.push(byte);
                at += 3;
            }
            (byte, _) => {
                decoded.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(decoded).unwrap_or_else(|_| text.to_owned())
}

/// Where a web link leads, as far as its host tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// The machine the Host runs on.
    Loopback,
    /// A private, link-local or `.local` address.
    Lan,
    Public,
}

/// `None` for links that are not `http`/`https` or have no host.
pub fn reach(url: &str) -> Option<Reach> {
    let host = host_of(url)?;
    Some(match host.parse::<IpAddr>() {
        Ok(ip) => ip_reach(ip),
        Err(_) => {
            let name = host.trim_end_matches('.');
            if name == "localhost" || name.ends_with(".localhost") {
                Reach::Loopback
            } else if name.ends_with(".local") {
                Reach::Lan
            } else {
                Reach::Public
            }
        }
    })
}

/// The lowercased host of an `http`/`https` URL, without user, port or brackets.
fn host_of(url: &str) -> Option<String> {
    let rest = strip_scheme(url, "http://").or_else(|| strip_scheme(url, "https://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match authority.strip_prefix('[') {
        Some(inner) => inner.split_once(']')?.0,
        None => authority.split(':').next()?,
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

fn ip_reach(ip: IpAddr) -> Reach {
    match ip {
        // Browsers take 0.0.0.0 to the machine itself.
        IpAddr::V4(v4) if v4.is_loopback() || v4.is_unspecified() => Reach::Loopback,
        IpAddr::V4(v4) if v4.is_private() || v4.is_link_local() => Reach::Lan,
        IpAddr::V4(_) => Reach::Public,
        IpAddr::V6(v6) if v6.is_loopback() || v6.is_unspecified() => Reach::Loopback,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => ip_reach(IpAddr::V4(v4)),
            // Unique local fc00::/7, link-local fe80::/10.
            None if v6.segments()[0] & 0xfe00 == 0xfc00 => Reach::Lan,
            None if v6.segments()[0] & 0xffc0 == 0xfe80 => Reach::Lan,
            None => Reach::Public,
        },
    }
}

/// What may make a web link not what it seems.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suspicion {
    /// A punycode or non-ASCII host name, which can pass for another.
    Idn,
    /// A bare public IP address instead of a name.
    PublicIp,
    /// The link's text names a domain the link does not go to.
    TextMismatch,
}

/// What looks off about the link to `url` shown as `text`.
pub fn suspicions(text: &str, url: &str) -> Vec<Suspicion> {
    let Some(host) = host_of(url) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    if !host.is_ascii() || host.split('.').any(|label| label.starts_with("xn--")) {
        found.push(Suspicion::Idn);
    }
    if host
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip_reach(ip) == Reach::Public)
    {
        found.push(Suspicion::PublicIp);
    }
    if let Some(shown) = domain_in(text) {
        let shown = shown.strip_prefix("www.").unwrap_or(&shown);
        let host = host.strip_prefix("www.").unwrap_or(&host);
        if host != shown && !host.ends_with(&format!(".{shown}")) {
            found.push(Suspicion::TextMismatch);
        }
    }
    found
}

/// The domain `text` reads as, lowercased: up to its first `/`, without a scheme.
fn domain_in(text: &str) -> Option<String> {
    let text = text.trim();
    let text = text.split_once("://").map_or(text, |(_, rest)| rest);
    let candidate = text.split('/').next()?.to_ascii_lowercase();
    let labels: Vec<&str> = candidate.split('.').collect();
    let words = labels.iter().all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    let top = labels.last()?.bytes().all(|b| b.is_ascii_alphabetic());
    (labels.len() >= 2 && words && top).then_some(candidate)
}
