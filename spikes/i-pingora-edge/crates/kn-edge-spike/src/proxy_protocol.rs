//! PROXY protocol v1/v2 on the plaintext listener.
//!
//! Pingora 0.9 has a `PreTlsProcess` hook for PROXY headers, but `UninitializedStream::handshake`
//! only calls it when the endpoint has TLS. For a plaintext listener (Traefik terminates TLS and
//! sends PROXY + HTTP) there is no hook, so `EdgeApp` wraps the proxy `ServerApp`: it reads the
//! header exactly (no over-read: v1 up to CRLF, v2 16 + len bytes), replaces the stream's socket
//! digest so `session.client_addr()` is the proxied client, then hands the stream to the
//! `HttpProxy` app and runs its keep-alive reuse loop itself.

use std::net::SocketAddr;
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use ipnet::IpNet;
use pingora::apps::ServerApp;
use pingora::protocols::SocketDigest;
use pingora::protocols::l4::socket::SocketAddr as PSocketAddr;
use pingora::protocols::l4::stream::Stream as L4Stream;
use pingora::protocols::Stream;
use pingora::server::ShutdownWatch;
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::client_ip::is_trusted;
use crate::config::UntrustedPolicy;

pub const V2_SIG: [u8; 12] = *b"\r\n\r\n\0\r\nQUIT\n";
const V1_MAX: usize = 107;
const V2_MAX_LEN: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parsed {
    /// v2 LOCAL / v1 UNKNOWN / non-inet family: keep the socket peer.
    Local,
    Proxied(SocketAddr),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PpError {
    #[error("io: {0}")]
    Io(String),
    #[error("not a PROXY header")]
    Missing,
    #[error("malformed PROXY header")]
    Malformed,
    #[error("PROXY header timeout")]
    Timeout,
    #[error("PROXY header from untrusted peer")]
    Untrusted,
    #[error("untrusted peer refused")]
    Refused,
}

impl From<std::io::Error> for PpError {
    fn from(e: std::io::Error) -> Self {
        PpError::Io(e.to_string())
    }
}

/// Reads exactly one PROXY v1 or v2 header from `s`.
pub async fn read_header<S: AsyncRead + Unpin + ?Sized>(s: &mut S) -> Result<Parsed, PpError> {
    let mut first = [0u8; 5];
    s.read_exact(&mut first).await?;
    if &first == b"PROXY" {
        let mut buf = first.to_vec();
        loop {
            let b = s.read_u8().await?;
            buf.push(b);
            if buf.ends_with(b"\r\n") {
                break;
            }
            if buf.len() >= V1_MAX {
                return Err(PpError::Malformed);
            }
        }
        let h = ppp::v1::Header::try_from(&buf[..]).map_err(|_| PpError::Malformed)?;
        return Ok(match h.addresses {
            ppp::v1::Addresses::Tcp4(a) => {
                Parsed::Proxied(SocketAddr::from((a.source_address, a.source_port)))
            }
            ppp::v1::Addresses::Tcp6(a) => {
                Parsed::Proxied(SocketAddr::from((a.source_address, a.source_port)))
            }
            ppp::v1::Addresses::Unknown => Parsed::Local,
        });
    }
    if first != V2_SIG[..5] {
        return Err(PpError::Missing);
    }
    let mut head = [0u8; 16];
    head[..5].copy_from_slice(&first);
    s.read_exact(&mut head[5..]).await?;
    if head[..12] != V2_SIG {
        return Err(PpError::Malformed);
    }
    let len = u16::from_be_bytes([head[14], head[15]]) as usize;
    if len > V2_MAX_LEN {
        return Err(PpError::Malformed);
    }
    let mut buf = head.to_vec();
    buf.resize(16 + len, 0);
    s.read_exact(&mut buf[16..]).await?;
    let h = ppp::v2::Header::try_from(&buf[..]).map_err(|_| PpError::Malformed)?;
    if h.command == ppp::v2::Command::Local {
        return Ok(Parsed::Local);
    }
    Ok(match h.addresses {
        ppp::v2::Addresses::IPv4(a) => {
            Parsed::Proxied(SocketAddr::from((a.source_address, a.source_port)))
        }
        ppp::v2::Addresses::IPv6(a) => {
            Parsed::Proxied(SocketAddr::from((a.source_address, a.source_port)))
        }
        _ => Parsed::Local,
    })
}

pub fn looks_like_proxy_header(b: &[u8; 12]) -> bool {
    b.starts_with(b"PROXY ") || *b == V2_SIG
}

#[derive(Debug, Default)]
pub struct PpStats {
    pub proxied: AtomicU64,
    pub local: AtomicU64,
    pub direct: AtomicU64,
    pub rejected: AtomicU64,
}

pub struct PpPolicy {
    pub enabled: bool,
    pub trusted: Vec<IpNet>,
    pub untrusted: UntrustedPolicy,
    pub timeout: Duration,
    pub stats: PpStats,
}

fn peer_of(stream: &Stream) -> Option<SocketAddr> {
    stream
        .get_socket_digest()
        .and_then(|d| d.peer_addr().and_then(|a| a.as_inet().copied()))
}

/// Replace the socket digest so `session.client_addr()` reports `client`.
fn set_client(stream: &mut Stream, client: SocketAddr) -> bool {
    let Some(l4) = stream.as_any().downcast_ref::<L4Stream>() else {
        return false;
    };
    let d = SocketDigest::from_raw_fd(l4.as_raw_fd());
    let _ = d.peer_addr.set(Some(PSocketAddr::Inet(client)));
    stream.set_socket_digest(d);
    true
}

impl PpPolicy {
    pub async fn accept(&self, stream: &mut Stream) -> Result<(), PpError> {
        if !self.enabled {
            self.stats.direct.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        let Some(peer) = peer_of(stream) else {
            return Err(PpError::Refused);
        };
        if is_trusted(peer.ip(), &self.trusted) {
            let parsed = tokio::time::timeout(self.timeout, read_header(stream))
                .await
                .map_err(|_| PpError::Timeout)??;
            match parsed {
                Parsed::Local => {
                    self.stats.local.fetch_add(1, Ordering::Relaxed);
                }
                Parsed::Proxied(client) => {
                    if !set_client(stream, client) {
                        return Err(PpError::Malformed);
                    }
                    self.stats.proxied.fetch_add(1, Ordering::Relaxed);
                }
            }
            return Ok(());
        }
        if self.untrusted == UntrustedPolicy::Refuse {
            return Err(PpError::Refused);
        }
        // Untrusted, direct: refuse an (unbelievable) PROXY header explicitly. `try_peek` on
        // a pingora L4 stream is read_exact + rewind, so nothing is consumed.
        let mut buf = [0u8; 12];
        match tokio::time::timeout(self.timeout, stream.try_peek(&mut buf)).await {
            Err(_) => return Err(PpError::Timeout),
            Ok(Err(e)) => return Err(e.into()),
            Ok(Ok(true)) if looks_like_proxy_header(&buf) => return Err(PpError::Untrusted),
            Ok(Ok(_)) => {}
        }
        self.stats.direct.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

/// `ServerApp` wrapper: PROXY header first, then the wrapped HTTP app (and its reuse loop).
pub struct EdgeApp<A> {
    pub inner: Arc<A>,
    pub policy: Arc<PpPolicy>,
}

#[async_trait]
impl<A> ServerApp for EdgeApp<A>
where
    A: ServerApp + Send + Sync + 'static,
{
    async fn process_new(
        self: &Arc<Self>,
        mut stream: Stream,
        shutdown: &ShutdownWatch,
    ) -> Option<Stream> {
        if let Err(e) = self.policy.accept(&mut stream).await {
            self.policy.stats.rejected.fetch_add(1, Ordering::Relaxed);
            log::info!("connection refused: {e} (peer {:?})", peer_of(&stream));
            return None;
        }
        let mut s = stream;
        loop {
            match A::process_new(&self.inner, s, shutdown).await {
                Some(next) => s = next,
                None => return None,
            }
        }
    }

    async fn cleanup(&self) {
        self.inner.cleanup().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn v1_tcp4_exact_read() {
        let mut data: &[u8] = b"PROXY TCP4 203.0.113.7 10.0.0.1 51000 443\r\nGET / HTTP/1.1\r\n";
        let p = read_header(&mut data).await.unwrap();
        assert_eq!(p, Parsed::Proxied("203.0.113.7:51000".parse().unwrap()));
        assert_eq!(data, b"GET / HTTP/1.1\r\n");
    }

    #[tokio::test]
    async fn v2_tcp6_exact_read() {
        let src: SocketAddr = "[2001:db8::7]:4000".parse().unwrap();
        let dst: SocketAddr = "[2001:db8::1]:443".parse().unwrap();
        let mut hdr = ppp::v2::Builder::with_addresses(
            ppp::v2::Version::Two | ppp::v2::Command::Proxy,
            ppp::v2::Protocol::Stream,
            (src, dst),
        )
        .build()
        .unwrap();
        hdr.extend_from_slice(b"PRI * HTTP/2.0");
        let mut data: &[u8] = &hdr;
        assert_eq!(read_header(&mut data).await.unwrap(), Parsed::Proxied(src));
        assert_eq!(data, b"PRI * HTTP/2.0");
    }

    #[tokio::test]
    async fn v2_local_keeps_peer() {
        let hdr = ppp::v2::Builder::with_addresses(
            ppp::v2::Version::Two | ppp::v2::Command::Local,
            ppp::v2::Protocol::Unspecified,
            ppp::v2::Addresses::Unspecified,
        )
        .build()
        .unwrap();
        let mut data: &[u8] = &hdr;
        assert_eq!(read_header(&mut data).await.unwrap(), Parsed::Local);
    }

    #[tokio::test]
    async fn garbage_is_rejected() {
        let mut data: &[u8] = b"GET / HTTP/1.1\r\n";
        assert_eq!(read_header(&mut data).await, Err(PpError::Missing));
        let mut long = b"PROXY TCP4 ".to_vec();
        long.extend(std::iter::repeat_n(b'1', 200));
        let mut data: &[u8] = &long;
        assert_eq!(read_header(&mut data).await, Err(PpError::Malformed));
        let mut data: &[u8] = b"PROXY TCP4 nope nope 1 2\r\n";
        assert_eq!(read_header(&mut data).await, Err(PpError::Malformed));
    }
}
