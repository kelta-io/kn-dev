//! Trust-aware client IP resolution — the reference `ClientIpResolver` in trusted-proxy mode
//! (there is no legacy "trust the left-most X-Forwarded-For" mode here).
//!
//! `peer` is the connection's client address *after* PROXY-protocol processing: for a PROXY
//! connection from a trusted proxy it is the address that proxy saw; otherwise the socket peer.
//! Forwarding headers are only believed when `peer` itself is trusted: walk `X-Forwarded-For`
//! right to left skipping trusted hops and return the first untrusted one; a hop that is not an
//! address literal stops the walk at the nearest verified hop.

use std::net::IpAddr;

use ipnet::IpNet;

pub fn is_trusted(ip: IpAddr, trusted: &[IpNet]) -> bool {
    let ip = canonical(ip);
    trusted.iter().any(|n| n.contains(&ip))
}

/// `::ffff:a.b.c.d` -> `a.b.c.d`
pub fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

fn parse_hop(raw: &str) -> Option<IpAddr> {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix('[') {
        s = rest.split(']').next().unwrap_or("");
    }
    let s = s.split('%').next().unwrap_or("");
    s.parse::<IpAddr>().ok().map(canonical)
}

pub fn resolve(
    peer: IpAddr,
    xff: &[&[u8]],
    x_real_ip: Option<&[u8]>,
    trusted: &[IpNet],
) -> IpAddr {
    let peer = canonical(peer);
    if !is_trusted(peer, trusted) {
        return peer;
    }
    let mut hops: Vec<&str> = Vec::new();
    for v in xff {
        let Ok(s) = std::str::from_utf8(v) else {
            return peer;
        };
        hops.extend(s.split(','));
    }
    if hops.len() == 1 && hops[0].trim().is_empty() {
        hops.clear();
    }
    if hops.is_empty() {
        return x_real_ip
            .and_then(|v| std::str::from_utf8(v).ok())
            .and_then(parse_hop)
            .unwrap_or(peer);
    }
    let mut nearest = peer;
    for hop in hops.iter().rev() {
        let Some(ip) = parse_hop(hop) else {
            return nearest;
        };
        if !is_trusted(ip, trusted) {
            return ip;
        }
        nearest = ip;
    }
    nearest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nets() -> Vec<IpNet> {
        vec!["10.0.0.0/8".parse().unwrap(), "127.0.0.1/32".parse().unwrap()]
    }

    #[test]
    fn untrusted_peer_ignores_headers() {
        let ip = resolve("198.51.100.9".parse().unwrap(), &[b"1.2.3.4"], None, &nets());
        assert_eq!(ip, "198.51.100.9".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn trusted_peer_walks_right_to_left() {
        let ip = resolve(
            "10.0.0.1".parse().unwrap(),
            &[b"6.6.6.6, 203.0.113.7, 10.1.2.3"],
            None,
            &nets(),
        );
        assert_eq!(ip, "203.0.113.7".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn garbage_hop_stops_walk() {
        let ip = resolve("10.0.0.1".parse().unwrap(), &[b"1.1.1.1, evil, 10.1.1.1"], None, &nets());
        assert_eq!(ip, "10.1.1.1".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn mapped_v6_is_canonical() {
        let ip = resolve("::ffff:127.0.0.1".parse().unwrap(), &[], Some(b"[2001:db8::1]"), &nets());
        assert_eq!(ip, "2001:db8::1".parse::<IpAddr>().unwrap());
    }
}
