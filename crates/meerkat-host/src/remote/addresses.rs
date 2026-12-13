//! Local IPv4 and globally routable IPv6 addresses advertised in pairing links and routes.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Most addresses placed in the QR code.
pub(crate) const MAX_PAIRING_ADDRESSES: usize = 4;

/// Drops unusable addresses, de-duplicates, puts RFC 1918 first and caps at `limit`.
pub(crate) fn pick_ipv4(
    candidates: impl IntoIterator<Item = Ipv4Addr>,
    limit: usize,
) -> Vec<Ipv4Addr> {
    let mut unique: Vec<Ipv4Addr> = Vec::new();
    for address in candidates {
        let usable = !(address.is_loopback()
            || address.is_link_local()
            || address.is_unspecified()
            || address.is_multicast()
            || address.is_broadcast());
        if usable && !unique.contains(&address) {
            unique.push(address);
        }
    }
    let (private, other): (Vec<_>, Vec<_>) = unique.into_iter().partition(Ipv4Addr::is_private);
    private.into_iter().chain(other).take(limit).collect()
}

fn is_ipv6_link_local(address: &Ipv6Addr) -> bool {
    (address.segments()[0] & 0xffc0) == 0xfe80
}

fn is_ipv6_unique_local(address: &Ipv6Addr) -> bool {
    (address.segments()[0] & 0xfe00) == 0xfc00
}

/// Drops unusable IPv6 addresses, de-duplicates, prefers global unicast over ULA, and caps at `limit`.
pub(crate) fn pick_ipv6(
    candidates: impl IntoIterator<Item = Ipv6Addr>,
    limit: usize,
) -> Vec<Ipv6Addr> {
    let mut unique: Vec<Ipv6Addr> = Vec::new();
    for address in candidates {
        let usable = !(address.is_loopback()
            || address.is_unspecified()
            || address.is_multicast()
            || is_ipv6_link_local(&address)
            || address.to_ipv4_mapped().is_some());
        if usable && !unique.contains(&address) {
            unique.push(address);
        }
    }
    let (global, ula): (Vec<_>, Vec<_>) = unique
        .into_iter()
        .partition(|address| !is_ipv6_unique_local(address));
    global.into_iter().chain(ula).take(limit).collect()
}

fn merge_dual_stack(v4: Vec<SocketAddr>, v6: Vec<SocketAddr>, limit: usize) -> Vec<SocketAddr> {
    if limit == 0 {
        return Vec::new();
    }
    let half = limit / 2;
    let v4_take = if v6.is_empty() {
        v4.len().min(limit)
    } else if v6.len() < limit - half {
        v4.len().min(limit - v6.len())
    } else {
        v4.len().min(half.max(1))
    };
    let v6_take = v6.len().min(limit - v4_take);
    let mut merged = Vec::with_capacity(v4_take + v6_take);
    merged.extend(v4.into_iter().take(v4_take));
    merged.extend(v6.into_iter().take(v6_take));
    merged
}

/// Interface addresses of this computer, separated by family and ordered best first.
fn local_interfaces(limit: usize) -> (Vec<Ipv4Addr>, Vec<Ipv6Addr>) {
    match if_addrs::get_if_addrs() {
        Ok(interfaces) => {
            let mut v4 = Vec::new();
            let mut v6 = Vec::new();
            for interface in interfaces {
                match interface.ip() {
                    IpAddr::V4(address) => v4.push(address),
                    IpAddr::V6(address) => v6.push(address),
                }
            }
            (pick_ipv4(v4, limit), pick_ipv6(v6, limit))
        }
        Err(error) => {
            log::warn!("couldn't list network interfaces: {error}");
            (Vec::new(), Vec::new())
        }
    }
}

/// Use the current interfaces and the ports the endpoint actually obtained.
pub(crate) fn for_listeners(bound: &[SocketAddr], limit: usize) -> Vec<SocketAddr> {
    if limit == 0 {
        return Vec::new();
    }
    let mut v4_port = None;
    let mut v6_port = None;
    let mut explicit_v4 = Vec::new();
    let mut explicit_v6 = Vec::new();
    for &addr in bound {
        match addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => {
                v4_port.get_or_insert(addr.port());
            }
            IpAddr::V6(ip) if ip.is_unspecified() => {
                v6_port.get_or_insert(addr.port());
            }
            ip if ip.is_loopback() => {}
            IpAddr::V4(_) if !explicit_v4.contains(&addr) => explicit_v4.push(addr),
            IpAddr::V6(_) if !explicit_v6.contains(&addr) => explicit_v6.push(addr),
            _ => {}
        }
    }
    if v4_port.is_some() || v6_port.is_some() {
        let (local_v4, local_v6) = local_interfaces(limit);
        if let Some(port) = v4_port {
            for ip in local_v4 {
                let addr = SocketAddr::new(ip.into(), port);
                if !explicit_v4.contains(&addr) {
                    explicit_v4.push(addr);
                }
            }
        }
        if let Some(port) = v6_port {
            for ip in local_v6 {
                let addr = SocketAddr::new(ip.into(), port);
                if !explicit_v6.contains(&addr) {
                    explicit_v6.push(addr);
                }
            }
        }
    }
    merge_dual_stack(explicit_v4, explicit_v6, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(a: u8, b: u8, c: u8, d: u8) -> Ipv4Addr {
        Ipv4Addr::new(a, b, c, d)
    }

    #[test]
    fn pick_ipv4_orders_private_first_and_caps() {
        let picked = pick_ipv4(
            [
                ip(127, 0, 0, 1),
                ip(169, 254, 3, 4),
                ip(100, 64, 1, 2),
                ip(192, 168, 1, 5),
                ip(8, 8, 8, 8),
                ip(10, 0, 0, 2),
                ip(172, 16, 0, 9),
                ip(192, 168, 1, 5),
                ip(0, 0, 0, 0),
                ip(224, 0, 0, 1),
            ],
            MAX_PAIRING_ADDRESSES,
        );
        assert_eq!(
            picked,
            vec![
                ip(192, 168, 1, 5),
                ip(10, 0, 0, 2),
                ip(172, 16, 0, 9),
                ip(100, 64, 1, 2)
            ]
        );
    }

    #[test]
    fn pick_ipv4_of_nothing_usable_is_empty() {
        assert!(
            pick_ipv4(
                [ip(127, 0, 0, 1), ip(169, 254, 1, 1)],
                MAX_PAIRING_ADDRESSES
            )
            .is_empty()
        );
    }

    #[test]
    fn pick_ipv6_prefers_global_unicast_and_drops_link_local_and_mapped() {
        let global_a: Ipv6Addr = "2409:8a00::1".parse().unwrap();
        let global_b: Ipv6Addr = "2001:db8::2".parse().unwrap();
        let ula: Ipv6Addr = "fd12:3456::1".parse().unwrap();
        let picked = pick_ipv6(
            [
                Ipv6Addr::LOCALHOST,
                Ipv6Addr::UNSPECIFIED,
                "fe80::1".parse().unwrap(),
                "ff02::1".parse().unwrap(),
                "::ffff:192.168.1.5".parse().unwrap(),
                ula,
                global_a,
                global_a,
                global_b,
            ],
            MAX_PAIRING_ADDRESSES,
        );
        assert_eq!(picked, vec![global_a, global_b, ula]);
    }

    #[test]
    fn merge_dual_stack_reserves_room_for_both_families() {
        let v4: Vec<SocketAddr> = [
            "192.168.1.5:47615",
            "10.0.0.2:47615",
            "172.16.0.9:47615",
            "100.64.1.2:47615",
        ]
        .into_iter()
        .map(|s| s.parse().unwrap())
        .collect();
        let v6: Vec<SocketAddr> = ["[2409:8a00::1]:47615", "[2409:8a00::2]:47615"]
            .into_iter()
            .map(|s| s.parse().unwrap())
            .collect();
        assert_eq!(
            merge_dual_stack(v4.clone(), v6.clone(), MAX_PAIRING_ADDRESSES),
            vec![v4[0], v4[1], v6[0], v6[1]]
        );
        assert_eq!(
            merge_dual_stack(v4.clone(), vec![v6[0]], MAX_PAIRING_ADDRESSES),
            vec![v4[0], v4[1], v4[2], v6[0]]
        );
        assert_eq!(
            merge_dual_stack(v4.clone(), Vec::new(), MAX_PAIRING_ADDRESSES),
            v4
        );
    }

    #[test]
    fn for_listeners_ignores_loopback_and_keeps_explicit_addrs() {
        assert!(for_listeners(&["127.0.0.1:47615".parse().unwrap()], 4).is_empty());
        assert!(for_listeners(&["[::1]:47615".parse().unwrap()], 4).is_empty());
        let explicit: SocketAddr = "[2409:8a00::1]:47615".parse().unwrap();
        assert_eq!(for_listeners(&[explicit], 4), vec![explicit]);
    }
}
