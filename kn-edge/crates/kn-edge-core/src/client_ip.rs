//! The client address and the public scheme (spec p1/10 → Listeners and trust; pipeline step 4).
//!
//! The PROXY source address when PROXY is used, else the socket peer. Only when that address is in
//! `edge.trusted-proxies` is `X-Forwarded-For` walked right to left, skipping trusted hops; the
//! first untrusted hop is the client, and a hop that is not an address literal stops the walk
//! (`G/geo/ClientIpResolver.java:26-36`). The scheme is never resolved this way: it is
//! `KN_EDGE_PUBLIC_SCHEME`, or a client's `X-Forwarded-Proto` only when PROXY is `off` and the
//! socket peer is trusted.

use std::net::{IpAddr, SocketAddr};

use crate::bootstrap::{ProxyProtocol, PublicScheme};

/// An IPv4 or IPv6 network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    network: IpAddr,
    prefix: u8,
}

impl Cidr {
    /// Parses `a.b.c.d/n`, `x::y/n`, or a bare address (a host network).
    pub fn parse(text: &str) -> Result<Self, String> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let network: IpAddr = address
            .parse()
            .map_err(|_| format!("{text:?} is not a CIDR: bad address"))?;
        let max = if network.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(p) => p
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= max)
                .ok_or_else(|| format!("{text:?} is not a CIDR: bad prefix length"))?,
            None => max,
        };
        Ok(Self {
            network: mask(network, prefix),
            prefix,
        })
    }

    /// `true` when `address` is inside the network. An IPv4-mapped IPv6 address is compared as
    /// its IPv4 form.
    pub fn contains(&self, address: IpAddr) -> bool {
        let address = canonical(address);
        address.is_ipv4() == self.network.is_ipv4() && mask(address, self.prefix) == self.network
    }
}

pub(crate) fn canonical(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(address, IpAddr::V4),
        IpAddr::V4(_) => address,
    }
}

fn mask(address: IpAddr, prefix: u8) -> IpAddr {
    match address {
        IpAddr::V4(v4) => {
            let bits = u32::from(v4);
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(prefix))
            };
            IpAddr::V4((bits & mask).into())
        }
        IpAddr::V6(v6) => {
            let bits = u128::from(v6);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(prefix))
            };
            IpAddr::V6((bits & mask).into())
        }
    }
}

/// `true` when some network of `list` contains `address`.
pub fn is_trusted(list: &[Cidr], address: IpAddr) -> bool {
    list.iter().any(|cidr| cidr.contains(address))
}

/// The address the edge talks to: the PROXY source when PROXY gave one, else the socket peer.
pub fn connection_address(peer: SocketAddr, proxy_source: Option<SocketAddr>) -> IpAddr {
    canonical(proxy_source.unwrap_or(peer).ip())
}

/// The client address. `xff` holds every `X-Forwarded-For` value the client sent, in order.
pub fn resolve(connection: IpAddr, xff: &[String], trusted: &[Cidr]) -> IpAddr {
    if !is_trusted(trusted, connection) {
        return connection;
    }
    let hops: Vec<&str> = xff
        .iter()
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|hop| !hop.is_empty())
        .collect();
    let mut client = connection;
    for hop in hops.iter().rev() {
        let Some(address) = parse_hop(hop) else {
            // A hop that is not an address literal stops the walk.
            break;
        };
        client = address;
        if !is_trusted(trusted, address) {
            break;
        }
    }
    client
}

/// An address literal, with an optional port (`1.2.3.4:5`, `[::1]:5`).
fn parse_hop(hop: &str) -> Option<IpAddr> {
    if let Ok(address) = hop.parse::<IpAddr>() {
        return Some(canonical(address));
    }
    hop.parse::<SocketAddr>().ok().map(|s| canonical(s.ip()))
}

/// The public scheme of a request (finding 5): `KN_EDGE_PUBLIC_SCHEME`, or the client's
/// `X-Forwarded-Proto` when PROXY is `off` and the socket peer is in `edge.trusted-proxies`.
pub fn public_scheme(
    configured: PublicScheme,
    proxy: ProxyProtocol,
    peer: SocketAddr,
    forwarded_proto: Option<&str>,
    trusted: &[Cidr],
) -> PublicScheme {
    if proxy != ProxyProtocol::Off || !is_trusted(trusted, canonical(peer.ip())) {
        return configured;
    }
    match forwarded_proto.map(|v| v.split(',').next().unwrap_or("").trim().to_ascii_lowercase()) {
        Some(p) if p == "https" => PublicScheme::Https,
        Some(p) if p == "http" => PublicScheme::Http,
        _ => configured,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn list(items: &[&str]) -> Vec<Cidr> {
        items.iter().map(|c| Cidr::parse(c).unwrap()).collect()
    }

    fn xff(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn cidrs_parse_and_contain() {
        let net = Cidr::parse("10.0.0.0/8").unwrap();
        assert!(net.contains(ip("10.1.2.3")));
        assert!(!net.contains(ip("11.0.0.1")));
        assert!(net.contains(ip("::ffff:10.0.0.1")));
        assert!(Cidr::parse("fd00::/8").unwrap().contains(ip("fd12::1")));
        assert!(Cidr::parse("192.0.2.7").unwrap().contains(ip("192.0.2.7")));
        assert!(Cidr::parse("10.0.0.0/33").is_err());
        assert!(Cidr::parse("nope/8").is_err());
        assert!(Cidr::parse("0.0.0.0/0").unwrap().contains(ip("203.0.113.9")));
    }

    #[test]
    fn untrusted_peer_ignores_xff() {
        let client = resolve(ip("203.0.113.9"), &xff(&["198.51.100.1"]), &list(&["10.0.0.0/8"]));
        assert_eq!(client, ip("203.0.113.9"));
    }

    #[test]
    fn walks_right_to_left_skipping_trusted() {
        let trusted = list(&["10.0.0.0/8"]);
        let client = resolve(
            ip("10.0.0.1"),
            &xff(&["198.51.100.7, 203.0.113.5", "10.0.0.2"]),
            &trusted,
        );
        assert_eq!(client, ip("203.0.113.5"));
        // Every hop trusted: the leftmost one is the client.
        let all = resolve(ip("10.0.0.1"), &xff(&["10.0.0.3, 10.0.0.2"]), &trusted);
        assert_eq!(all, ip("10.0.0.3"));
        // No header: the trusted peer itself.
        assert_eq!(resolve(ip("10.0.0.1"), &[], &trusted), ip("10.0.0.1"));
    }

    #[test]
    fn non_literal_hop_stops_the_walk() {
        let trusted = list(&["10.0.0.0/8"]);
        let client = resolve(ip("10.0.0.1"), &xff(&["198.51.100.7, unknown, 10.0.0.2"]), &trusted);
        assert_eq!(client, ip("10.0.0.2"));
        let client = resolve(ip("10.0.0.1"), &xff(&["198.51.100.7, _hidden"]), &trusted);
        assert_eq!(client, ip("10.0.0.1"));
        let client = resolve(ip("10.0.0.1"), &xff(&["[2001:db8::1]:443"]), &trusted);
        assert_eq!(client, ip("2001:db8::1"));
    }

    #[test]
    fn proxy_source_is_the_peer() {
        let peer: SocketAddr = "10.0.0.1:5000".parse().unwrap();
        let source: SocketAddr = "203.0.113.9:443".parse().unwrap();
        assert_eq!(connection_address(peer, Some(source)), ip("203.0.113.9"));
        assert_eq!(connection_address(peer, None), ip("10.0.0.1"));
        // The PROXY source is the client, not a proxy: its XFF is ignored unless it is trusted.
        let client = resolve(
            connection_address(peer, Some(source)),
            &xff(&["198.51.100.1"]),
            &list(&["10.0.0.0/8"]),
        );
        assert_eq!(client, ip("203.0.113.9"));
    }

    #[test]
    fn forwarded_proto_believed_only_without_proxy_from_a_trusted_peer() {
        let trusted = list(&["10.0.0.0/8"]);
        let inside: SocketAddr = "10.0.0.1:5000".parse().unwrap();
        let outside: SocketAddr = "203.0.113.9:5000".parse().unwrap();
        let scheme = |proxy, peer, proto| public_scheme(PublicScheme::Http, proxy, peer, proto, &trusted);
        assert_eq!(scheme(ProxyProtocol::Off, inside, Some("https")), PublicScheme::Https);
        assert_eq!(scheme(ProxyProtocol::Off, outside, Some("https")), PublicScheme::Http);
        assert_eq!(
            scheme(ProxyProtocol::Required, inside, Some("https")),
            PublicScheme::Http
        );
        assert_eq!(scheme(ProxyProtocol::Off, inside, Some("gopher")), PublicScheme::Http);
        assert_eq!(scheme(ProxyProtocol::Off, inside, None), PublicScheme::Http);
        assert_eq!(
            public_scheme(
                PublicScheme::Https,
                ProxyProtocol::Required,
                inside,
                Some("http"),
                &trusted
            ),
            PublicScheme::Https
        );
    }
}
