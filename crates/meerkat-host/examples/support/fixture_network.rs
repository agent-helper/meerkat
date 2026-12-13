//! Explicit private-network overrides shared only by test-support executables.
use std::net::{IpAddr, SocketAddr};
pub fn private_bind(value: &str) -> Result<SocketAddr, &'static str> {
    let address: SocketAddr = value.parse().map_err(|_| "invalid bind address")?;
    if !address.ip().is_loopback() && !matches!(address.ip(), IpAddr::V4(ip) if ip.is_private()) {
        return Err("bind must be loopback or RFC1918 IPv4");
    }
    Ok(address)
}
pub fn private_relay(url: &url::Url) -> bool {
    url.scheme() == "https"
        && (matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
            || matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_private()))
        && url.path() == "/"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_private_network_overrides_exclude_public_wildcard_dns_and_ipv6_ula() {
        for value in [
            "127.0.0.1:0",
            "192.168.50.10:0",
            "10.1.2.3:99",
            "172.31.2.3:0",
        ] {
            assert!(private_bind(value).is_ok(), "{value}");
        }
        for value in [
            "0.0.0.0:0",
            "8.8.8.8:1",
            "100.64.0.1:0",
            "169.254.1.2:0",
            "[fd00::1]:0",
            "localhost:0",
        ] {
            assert!(private_bind(value).is_err(), "{value}");
        }
        for value in ["https://192.168.50.10:19053/", "https://localhost/"] {
            assert!(private_relay(&value.parse().unwrap()), "{value}");
        }
        for value in [
            "http://192.168.50.10/",
            "https://8.8.8.8/",
            "https://192.168.50.10.example/",
            "https://192.168.50.10/path",
            "https://u@192.168.50.10/",
        ] {
            assert!(!private_relay(&value.parse().unwrap()), "{value}");
        }
    }
}
