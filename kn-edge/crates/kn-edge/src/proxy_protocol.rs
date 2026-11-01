//! PROXY protocol v1/v2 on the plaintext public listener (spec p1/10 → Listeners and trust; M3,
//! spike i §5.3).
//!
//! Pingora's PROXY hook runs only on TLS listeners, so the adapter reads the header itself, on the
//! raw socket, before Pingora sees a byte. The trust decision comes first: a peer outside
//! `edge.proxy-protocol.trusted-senders` is closed at once, without a read or a peek, so a silent
//! untrusted client cannot hold the accept path. A trusted sender has
//! `edge.proxy-protocol.header-timeout-ms` to send one header. The header is read exactly (v1 up to
//! its CRLF, v2 its 16 bytes plus the stated length), so the request bytes after it stay unread
//! for Pingora.

use std::net::SocketAddr;
use std::time::Duration;

use kn_edge_core::client_ip::{self, Cidr};
use tokio::io::{AsyncRead, AsyncReadExt};

/// The v2 signature.
const V2_SIG: [u8; 12] = *b"\r\n\r\n\0\r\nQUIT\n";
/// The longest v1 header, CRLF included.
const V1_MAX: usize = 107;
/// The longest v2 address block the edge reads.
const V2_MAX_LEN: usize = 1024;

/// What a header said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Parsed {
    /// v2 `LOCAL`, v1 `UNKNOWN` or a family without an address: the socket peer is the client
    /// (a health check from the proxy itself).
    Local,
    /// The client's address.
    Proxied(SocketAddr),
}

/// Why a connection was closed before HTTP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The peer is not a trusted sender (closed without a read).
    Untrusted,
    /// No complete header within the timeout.
    Timeout,
    /// The first bytes are not a PROXY header.
    Missing,
    /// A PROXY header that does not parse.
    Malformed,
    /// The connection failed or closed while the header was read.
    Io,
}

impl Refusal {
    /// The reason logged with `proxy.refused`.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Refusal::Untrusted => "untrusted-sender",
            Refusal::Timeout => "header-timeout",
            Refusal::Missing => "missing-header",
            Refusal::Malformed => "malformed-header",
            Refusal::Io => "closed",
        }
    }
}

/// Reads exactly one PROXY v1 or v2 header from `s`.
pub(crate) async fn read_header<S: AsyncRead + Unpin + ?Sized>(s: &mut S) -> Result<Parsed, Refusal> {
    let mut first = [0u8; 5];
    s.read_exact(&mut first).await.map_err(|_| Refusal::Io)?;
    if &first == b"PROXY" {
        let mut buf = first.to_vec();
        loop {
            let byte = s.read_u8().await.map_err(|_| Refusal::Io)?;
            buf.push(byte);
            if buf.ends_with(b"\r\n") {
                break;
            }
            if buf.len() >= V1_MAX {
                return Err(Refusal::Malformed);
            }
        }
        let header = ppp::v1::Header::try_from(&buf[..]).map_err(|_| Refusal::Malformed)?;
        return Ok(match header.addresses {
            ppp::v1::Addresses::Tcp4(a) => Parsed::Proxied(SocketAddr::from((a.source_address, a.source_port))),
            ppp::v1::Addresses::Tcp6(a) => Parsed::Proxied(SocketAddr::from((a.source_address, a.source_port))),
            ppp::v1::Addresses::Unknown => Parsed::Local,
        });
    }
    if first != V2_SIG[..5] {
        return Err(Refusal::Missing);
    }
    let mut head = [0u8; 16];
    head[..5].copy_from_slice(&first);
    s.read_exact(&mut head[5..]).await.map_err(|_| Refusal::Io)?;
    if head[..12] != V2_SIG {
        return Err(Refusal::Malformed);
    }
    let len = usize::from(u16::from_be_bytes([head[14], head[15]]));
    if len > V2_MAX_LEN {
        return Err(Refusal::Malformed);
    }
    let mut buf = head.to_vec();
    buf.resize(16 + len, 0);
    s.read_exact(&mut buf[16..]).await.map_err(|_| Refusal::Io)?;
    let header = ppp::v2::Header::try_from(&buf[..]).map_err(|_| Refusal::Malformed)?;
    if header.command == ppp::v2::Command::Local {
        return Ok(Parsed::Local);
    }
    Ok(match header.addresses {
        ppp::v2::Addresses::IPv4(a) => Parsed::Proxied(SocketAddr::from((a.source_address, a.source_port))),
        ppp::v2::Addresses::IPv6(a) => Parsed::Proxied(SocketAddr::from((a.source_address, a.source_port))),
        _ => Parsed::Local,
    })
}

/// The trust decision, then the header: `Ok(Some(client))` for a proxied connection, `Ok(None)`
/// for a `LOCAL` one. A peer outside `senders` is refused before anything is read.
pub(crate) async fn accept<S: AsyncRead + Unpin + ?Sized>(
    stream: &mut S,
    peer: SocketAddr,
    senders: &[Cidr],
    header_timeout: Duration,
) -> Result<Option<SocketAddr>, Refusal> {
    if !client_ip::is_trusted(senders, client_ip::connection_address(peer, None)) {
        return Err(Refusal::Untrusted);
    }
    match tokio::time::timeout(header_timeout, read_header(stream)).await {
        Err(_) => Err(Refusal::Timeout),
        Ok(Err(refusal)) => Err(refusal),
        Ok(Ok(Parsed::Local)) => Ok(None),
        Ok(Ok(Parsed::Proxied(client))) => Ok(Some(client)),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::time::Instant;

    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    #[tokio::test]
    async fn v1_tcp4_exact_read() {
        let mut data: &[u8] = b"PROXY TCP4 203.0.113.7 10.0.0.1 51000 443\r\nGET / HTTP/1.1\r\n";
        let parsed = read_header(&mut data).await.unwrap();
        assert_eq!(parsed, Parsed::Proxied("203.0.113.7:51000".parse().unwrap()));
        assert_eq!(data, b"GET / HTTP/1.1\r\n");
    }

    #[tokio::test]
    async fn v2_tcp6_exact_read() {
        let src: SocketAddr = "[2001:db8::7]:4000".parse().unwrap();
        let dst: SocketAddr = "[2001:db8::1]:443".parse().unwrap();
        let mut header = ppp::v2::Builder::with_addresses(
            ppp::v2::Version::Two | ppp::v2::Command::Proxy,
            ppp::v2::Protocol::Stream,
            (src, dst),
        )
        .build()
        .unwrap();
        header.extend_from_slice(b"GET / HTTP/1.1\r\n");
        let mut data: &[u8] = &header;
        assert_eq!(read_header(&mut data).await.unwrap(), Parsed::Proxied(src));
        assert_eq!(data, b"GET / HTTP/1.1\r\n");
    }

    #[tokio::test]
    async fn v2_local_keeps_peer() {
        let header = ppp::v2::Builder::with_addresses(
            ppp::v2::Version::Two | ppp::v2::Command::Local,
            ppp::v2::Protocol::Unspecified,
            ppp::v2::Addresses::Unspecified,
        )
        .build()
        .unwrap();
        let mut data: &[u8] = &header;
        assert_eq!(read_header(&mut data).await.unwrap(), Parsed::Local);
    }

    #[tokio::test]
    async fn garbage_is_rejected() {
        let mut data: &[u8] = b"GET / HTTP/1.1\r\n";
        assert_eq!(read_header(&mut data).await, Err(Refusal::Missing));
        let mut long = b"PROXY TCP4 ".to_vec();
        long.extend(std::iter::repeat_n(b'1', 200));
        let mut data: &[u8] = &long;
        assert_eq!(read_header(&mut data).await, Err(Refusal::Malformed));
        let mut data: &[u8] = b"PROXY TCP4 nope nope 1 2\r\n";
        assert_eq!(read_header(&mut data).await, Err(Refusal::Malformed));
    }

    /// A connected pair: the client side and the accepted side with its peer address.
    async fn pair() -> (TcpStream, TcpStream, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, peer) = listener.accept().await.unwrap();
        (client, server, peer)
    }

    fn senders(cidrs: &[&str]) -> Vec<Cidr> {
        cidrs.iter().map(|c| Cidr::parse(c).unwrap()).collect()
    }

    /// Spike i §5.3: the trust decision comes before any read, so an untrusted client that sends
    /// nothing is refused at once instead of holding the accept path for the header timeout.
    #[tokio::test]
    async fn silent_untrusted_client_is_closed_without_peek() {
        let (_client, mut server, peer) = pair().await;
        let started = Instant::now();
        let refused = accept(&mut server, peer, &senders(&["192.0.2.0/24"]), Duration::from_secs(30)).await;
        assert_eq!(refused, Err(Refusal::Untrusted));
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());

        // Nothing was read: bytes an untrusted client sends stay in the socket.
        let (mut client, mut server, peer) = pair().await;
        client
            .write_all(b"PROXY TCP4 203.0.113.7 10.0.0.1 1 2\r\n")
            .await
            .unwrap();
        let refused = accept(&mut server, peer, &[], Duration::from_secs(30)).await;
        assert_eq!(refused, Err(Refusal::Untrusted));
        let mut first = [0u8; 5];
        server.read_exact(&mut first).await.unwrap();
        assert_eq!(&first, b"PROXY");
    }

    #[tokio::test]
    async fn header_timeout_closes() {
        let (mut client, mut server, peer) = pair().await;
        // A partial header from a trusted sender, then silence.
        client.write_all(b"PROXY TCP4 203.0").await.unwrap();
        let started = Instant::now();
        let refused = accept(
            &mut server,
            peer,
            &senders(&["127.0.0.0/8"]),
            Duration::from_millis(300),
        )
        .await;
        assert_eq!(refused, Err(Refusal::Timeout));
        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_millis(300) && waited < Duration::from_secs(5),
            "{waited:?}"
        );
    }

    #[tokio::test]
    async fn trusted_sender_gets_the_client_address() {
        let (mut client, mut server, peer) = pair().await;
        client
            .write_all(b"PROXY TCP4 203.0.113.7 10.0.0.1 51000 443\r\nGET / HTTP/1.1\r\n")
            .await
            .unwrap();
        let client_addr = accept(&mut server, peer, &senders(&["127.0.0.1/32"]), Duration::from_secs(3))
            .await
            .unwrap();
        assert_eq!(client_addr, Some("203.0.113.7:51000".parse().unwrap()));
        let mut rest = [0u8; 16];
        server.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"GET / HTTP/1.1\r\n");
    }

    #[tokio::test]
    async fn trusted_sender_without_a_header_is_refused() {
        let (mut client, mut server, peer) = pair().await;
        client.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
        let refused = accept(&mut server, peer, &senders(&["127.0.0.1/32"]), Duration::from_secs(3)).await;
        assert_eq!(refused, Err(Refusal::Missing));
    }
}
