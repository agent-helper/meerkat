//! Reconnect inputs are hints for an already pinned identity, never identity discovery.
use crate::{CancellationToken, EndpointId, Error, PeerAddress, Result, config::validate_relay};
use futures_util::{Stream, StreamExt, stream};
use iroh_dns::dns::DnsResolver;
use std::{
    collections::BTreeSet,
    future::Future,
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::time::Instant;
use url::Url;

pub const MAX_DIRECT_ADDRESSES: usize = 8;
pub const MAX_RELAY_URLS: usize = 4;
pub const MAX_RESOLVED_ADDRESSES: usize = 32;
pub const DNS_BUDGET: Duration = Duration::from_secs(2);
pub const DIAL_BUDGET: Duration = Duration::from_secs(20);
const DNS_CONCURRENCY: usize = 4;

/// An explicit port is separate from the host, so HTTPS port normalization cannot lose 443.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DirectAddress {
    host: String,
    port: u16,
}
impl DirectAddress {
    pub fn new(host: impl Into<String>, port: u16) -> Result<Self> {
        let host = host.into();
        if host.is_empty() || host.len() > 253 || !host.is_ascii() || port == 0 {
            return Err(Error::Configuration("invalid direct host or port"));
        }
        let host = if let Ok(ip) = host.parse::<IpAddr>() {
            ip.to_string()
        } else {
            let normalized = host.strip_suffix('.').unwrap_or(&host).to_ascii_lowercase();
            if normalized.is_empty()
                || normalized.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                || normalized.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return Err(Error::Configuration("invalid ASCII DNS host"));
            }
            normalized
        };
        Ok(Self { host, port })
    }
    pub fn parse_authority(authority: &str) -> Result<Self> {
        let invalid = || Error::Configuration("direct address needs an explicit host and UDP port");
        let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
            rest.split_once("]:").ok_or_else(invalid)?
        } else {
            authority.rsplit_once(':').ok_or_else(invalid)?
        };
        Self::new(host, port.parse().map_err(|_| invalid())?)
    }
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    fn numeric(&self) -> Option<SocketAddr> {
        self.host
            .parse::<IpAddr>()
            .ok()
            .map(|ip| SocketAddr::new(ip, self.port))
    }
}

#[derive(Clone, Debug)]
pub struct PeerCandidates {
    pub endpoint_id: EndpointId,
    pub addresses: Vec<DirectAddress>,
    pub relay_urls: Vec<Url>,
}
impl PeerCandidates {
    pub fn validate(&self) -> Result<()> {
        if self.addresses.len() > MAX_DIRECT_ADDRESSES
            || self.relay_urls.len() > MAX_RELAY_URLS
            || self.addresses.iter().collect::<BTreeSet<_>>().len() != self.addresses.len()
            || self
                .relay_urls
                .iter()
                .map(Url::as_str)
                .collect::<BTreeSet<_>>()
                .len()
                != self.relay_urls.len()
        {
            return Err(Error::Configuration(
                "duplicate or excessive peer candidates",
            ));
        }
        for relay in &self.relay_urls {
            validate_relay(relay)?;
            if relay.as_str().len() > 512 || relay.path() != "/" || relay.port() == Some(0) {
                return Err(Error::Configuration(
                    "relay must be a bounded HTTPS root URL",
                ));
            }
        }
        Ok(())
    }
}

/// Fresh system DNS only, at most four concurrent queries and 32 total numeric sockets.
/// Dropping/cancelling this future drops every lookup; there is no detached result writer.
/// Owners use a new cancellation token per connection generation and discard the old future.
/// Numeric/relay routes survive failed or timed out DNS sources. `deadline` is the original
/// overall dial deadline, not a new DNS deadline to be restarted before connecting.
pub async fn resolve_candidates(
    candidates: &PeerCandidates,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<PeerAddress> {
    let dns = DnsResolver::builder()
        .with_system_defaults()
        .disable_fallback()
        .build();
    resolve_streams(candidates, deadline, cancel, |address| {
        dns_stream(dns.clone(), address)
    })
    .await
}

// Keep the borrowing iroh DNS stream inside one owned future. Poll that future
// alongside a one-item receiver rather than spawning an unowned lookup task.
fn dns_stream(dns: DnsResolver, address: DirectAddress) -> impl Stream<Item = Result<IpAddr>> {
    let (send, mut receive) = tokio::sync::mpsc::channel(1);
    let mut producer = Box::pin(async move {
        let url = match Url::parse(&format!("udp://{}:{}", address.host(), address.port())) {
            Ok(url) => url,
            Err(_) => {
                let _ = send
                    .send(Err(Error::Configuration("invalid DNS candidate")))
                    .await;
                return;
            }
        };
        let mut ips = std::pin::pin!(dns.resolve_host_all(&url, DNS_BUDGET));
        while let Some(ip) = ips.next().await {
            if send.send(ip.map_err(crate::transport)).await.is_err() {
                break;
            }
        }
    });
    let mut done = false;
    stream::poll_fn(move |cx| {
        if !done && producer.as_mut().poll(cx).is_ready() {
            done = true;
        }
        receive.poll_recv(cx)
    })
}

#[cfg(test)]
async fn resolve_with<F, Fut>(
    candidates: &PeerCandidates,
    deadline: Instant,
    cancel: &CancellationToken,
    lookup: F,
) -> Result<PeerAddress>
where
    F: Fn(DirectAddress) -> Fut,
    Fut: Future<Output = Result<Vec<IpAddr>>>,
{
    resolve_streams(candidates, deadline, cancel, |address| {
        stream::once(lookup(address)).flat_map(|result| {
            stream::iter(match result {
                Ok(ips) => ips.into_iter().map(Ok).collect::<Vec<_>>(),
                Err(error) => vec![Err(error)],
            })
        })
    })
    .await
}

async fn resolve_streams<F, S>(
    candidates: &PeerCandidates,
    deadline: Instant,
    cancel: &CancellationToken,
    lookup: F,
) -> Result<PeerAddress>
where
    F: Fn(DirectAddress) -> S,
    S: Stream<Item = Result<IpAddr>>,
{
    candidates.validate()?;
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(Error::Timeout);
    }
    let mut out: BTreeSet<_> = candidates
        .addresses
        .iter()
        .filter_map(DirectAddress::numeric)
        .collect();
    let dns_deadline = deadline.min(Instant::now() + DNS_BUDGET);
    let unresolved: Vec<_> = candidates
        .addresses
        .iter()
        .filter(|a| a.numeric().is_none())
        .cloned()
        .collect();
    let lookups = stream::iter(unresolved)
        .map(|address| {
            let port = address.port();
            Box::pin(lookup(address).take(MAX_RESOLVED_ADDRESSES)).map(move |ip| (port, ip))
        })
        .flatten_unordered(DNS_CONCURRENCY);
    let mut lookups = std::pin::pin!(lookups);
    loop {
        if out.len() == MAX_RESOLVED_ADDRESSES {
            break;
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            _ = tokio::time::sleep_until(dns_deadline) => break,
            next = lookups.next() => match next {
                None => break,
                Some((port, Ok(ip))) => { out.insert(SocketAddr::new(ip, port)); },
                Some((_, Err(_))) => {},
            }
        }
    }
    if Instant::now() >= deadline {
        return Err(Error::Timeout);
    }
    if out.is_empty() && candidates.relay_urls.is_empty() {
        return Err(if candidates.addresses.is_empty() {
            Error::NoRoute
        } else {
            Error::Resolving
        });
    }
    Ok(PeerAddress {
        endpoint_id: candidates.endpoint_id,
        relay_urls: candidates.relay_urls.clone(),
        direct_addrs: out.into_iter().collect(),
    })
}

pub(crate) async fn within_deadline<T>(
    deadline: Instant,
    cancel: &CancellationToken,
    dial: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! { biased;
        _ = cancel.cancelled() => Err(Error::Cancelled),
        result = tokio::time::timeout_at(deadline, dial) => result.map_err(|_| Error::Timeout)?,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inputs() -> PeerCandidates {
        PeerCandidates {
            endpoint_id: crate::SecretKey::from_bytes(&[9; 32]).public(),
            addresses: vec![DirectAddress::new("host.example", 443).unwrap()],
            relay_urls: vec![],
        }
    }
    #[test]
    fn peer_candidates_reject_relay_port_zero_before_dial() {
        let mut candidates = inputs();
        candidates.relay_urls = vec![Url::parse("https://relay.example:0/").unwrap()];
        assert!(matches!(
            candidates.validate(),
            Err(Error::Configuration(_))
        ));
    }
    #[test]
    fn typed_hosts_normalize_and_compare_duplicates_without_losing_ports() {
        assert_eq!(
            DirectAddress::new("HOST.Example.", 443).unwrap(),
            DirectAddress::new("host.example", 443).unwrap()
        );
        assert_eq!(
            DirectAddress::new("2001:0db8::1", 443).unwrap().host(),
            "2001:db8::1"
        );
        for host in [
            "user@host",
            "http://host",
            "[::1]",
            "host/path",
            "host..example",
            "_host",
            "1.2.3.999",
        ] {
            assert!(DirectAddress::new(host, 443).is_err(), "{host}");
        }
        let mut c = inputs();
        c.addresses
            .push(DirectAddress::new("HOST.example.", 443).unwrap());
        assert!(c.validate().is_err());
    }
    #[tokio::test(start_paused = true)]
    async fn failed_or_slow_dns_preserves_fixed_routes_and_caps_discovery_at_two_seconds() {
        let mut c = inputs();
        c.addresses
            .push(DirectAddress::new("192.0.2.1", 443).unwrap());
        c.relay_urls
            .push(Url::parse("https://relay.example/").unwrap());
        let start = Instant::now();
        let result = resolve_with(&c, start + DIAL_BUDGET, &CancellationToken::new(), |_| {
            std::future::pending()
        })
        .await
        .unwrap();
        assert_eq!(Instant::now() - start, DNS_BUDGET);
        assert_eq!(result.endpoint_id, c.endpoint_id);
        assert_eq!(result.direct_addrs, vec!["192.0.2.1:443".parse().unwrap()]);
        assert_eq!(result.relay_urls, c.relay_urls);
        let result = resolve_with(
            &c,
            Instant::now() + DIAL_BUDGET,
            &CancellationToken::new(),
            |_| async { Err(Error::Resolving) },
        )
        .await
        .unwrap();
        assert_eq!(result.direct_addrs.len(), 1);
    }
    #[tokio::test(start_paused = true)]
    async fn direct_only_timeout_is_resolving_and_cancellation_releases_pending_lookups() {
        let c = inputs();
        let cancel = CancellationToken::new();
        assert!(matches!(
            resolve_with(&c, Instant::now() + DIAL_BUDGET, &cancel, |_| {
                std::future::pending()
            })
            .await,
            Err(Error::Resolving)
        ));
        let token = cancel.clone();
        let cancelling = async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            token.cancel();
        };
        let (result, ()) = tokio::join!(
            resolve_with(&c, Instant::now() + DIAL_BUDGET, &cancel, |_| {
                std::future::pending()
            }),
            cancelling
        );
        assert!(matches!(result, Err(Error::Cancelled)));
    }
    #[tokio::test(start_paused = true)]
    async fn partial_dns_answer_survives_another_family_stalling_until_deadline() {
        let c = inputs();
        let start = Instant::now();
        let result = resolve_streams(&c, start + DIAL_BUDGET, &CancellationToken::new(), |_| {
            stream::iter([Ok(IpAddr::from([192, 0, 2, 17]))]).chain(stream::pending())
        })
        .await
        .unwrap();
        assert_eq!(result.direct_addrs, vec!["192.0.2.17:443".parse().unwrap()]);
        assert_eq!(Instant::now() - start, DNS_BUDGET);
    }
    #[tokio::test(start_paused = true)]
    async fn dns_and_dial_share_one_twenty_second_deadline() {
        let mut c = inputs();
        c.relay_urls
            .push(Url::parse("https://relay.example/").unwrap());
        let start = Instant::now();
        let deadline = start + DIAL_BUDGET;
        let cancel = CancellationToken::new();
        resolve_with(&c, deadline, &cancel, |_| std::future::pending())
            .await
            .unwrap();
        let result: Result<()> = within_deadline(deadline, &cancel, std::future::pending()).await;
        assert!(matches!(result, Err(Error::Timeout)));
        assert_eq!(Instant::now() - start, DIAL_BUDGET);
    }
    #[tokio::test]
    async fn resolutions_are_fresh_and_bounded_and_keep_the_pinned_identity() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let mut c = inputs();
        c.addresses = (0..8)
            .map(|i| DirectAddress::new(format!("h{i}.example"), 443).unwrap())
            .collect();
        struct Active(Arc<AtomicUsize>);
        impl Drop for Active {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            let result = resolve_with(
                &c,
                Instant::now() + DIAL_BUDGET,
                &CancellationToken::new(),
                |_| {
                    let calls = calls.clone();
                    let active = active.clone();
                    let peak = peak.clone();
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                        let _active = Active(active);
                        peak.fetch_max(now, Ordering::SeqCst);
                        tokio::task::yield_now().await;
                        Ok((1..=100).map(|i| IpAddr::from([192, 0, 2, i])).collect())
                    }
                },
            )
            .await
            .unwrap();
            assert_eq!(result.direct_addrs.len(), 32);
            assert_eq!(result.endpoint_id, c.endpoint_id);
            assert!(result.direct_addrs.iter().all(|a| a.port() == 443));
        }
        assert!(calls.load(Ordering::SeqCst) >= 2);
        assert!(peak.load(Ordering::SeqCst) <= 4);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }
}
