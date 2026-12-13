//! A TLS connection of the custom hosts' listener as a Pingora stream (kn-dev spec p9/10 R22).
//!
//! kn-edge-core's [`kn_edge_core::tls::Certificates::accept`] completes the handshake; this
//! module only gives the stream the traits Pingora's session needs. [`Peek`] reads ahead into a
//! buffer the next read serves first, so the keep-alive wait sees plaintext rustls already holds.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use async_trait::async_trait;
use kn_edge_core::tls::TlsStream;
use pingora_core::protocols::raw_connect::ProxyDigest;
use pingora_core::protocols::{
    GetProxyDigest, GetSocketDigest, GetTimingDigest, Peek, Shutdown, SocketDigest, Ssl, TimingDigest, UniqueID,
    UniqueIDType,
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;

/// The most plaintext one peek reads ahead.
const PEEK_BYTES: usize = 16 * 1024;

/// One TLS connection of the custom hosts' listener.
pub(crate) struct TlsIo {
    inner: TlsStream<TcpStream>,
    /// Plaintext read by [`Peek::try_peek`] and not yet consumed.
    ahead: Vec<u8>,
    id: UniqueIDType,
    socket: Option<Arc<SocketDigest>>,
}

impl std::fmt::Debug for TlsIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsIo").field("id", &self.id).finish_non_exhaustive()
    }
}

impl TlsIo {
    /// The stream over `inner`; the socket digest names `client` as the peer.
    pub(crate) fn new(inner: TlsStream<TcpStream>, client: std::net::SocketAddr) -> Self {
        let fd = std::os::fd::AsRawFd::as_raw_fd(inner.get_ref().0);
        let digest = SocketDigest::from_raw_fd(fd);
        let _ = digest.peer_addr.set(Some(client.into()));
        Self {
            inner,
            ahead: Vec::new(),
            id: fd,
            socket: Some(Arc::new(digest)),
        }
    }
}

impl AsyncRead for TlsIo {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if !self.ahead.is_empty() {
            let n = self.ahead.len().min(buf.remaining());
            buf.put_slice(&self.ahead[..n]);
            self.ahead.drain(..n);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for TlsIo {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[async_trait]
impl Shutdown for TlsIo {
    async fn shutdown(&mut self) {
        // `close_notify`, then the socket's write side.
        let _ = AsyncWriteExt::shutdown(&mut self.inner).await;
    }
}

impl UniqueID for TlsIo {
    fn id(&self) -> UniqueIDType {
        self.id
    }
}

// The TLS facts the edge needs travel in the connection context (the SNI), not through
// Pingora's TLS digest, which names its own TLS stacks.
impl Ssl for TlsIo {}

impl GetTimingDigest for TlsIo {
    fn get_timing_digest(&self) -> Vec<Option<TimingDigest>> {
        Vec::new()
    }
}

impl GetProxyDigest for TlsIo {
    fn get_proxy_digest(&self) -> Option<Arc<ProxyDigest>> {
        None
    }
}

impl GetSocketDigest for TlsIo {
    fn get_socket_digest(&self) -> Option<Arc<SocketDigest>> {
        self.socket.clone()
    }

    fn set_socket_digest(&mut self, socket_digest: SocketDigest) {
        self.socket = Some(Arc::new(socket_digest));
    }
}

#[async_trait]
impl Peek for TlsIo {
    /// Waits for plaintext and keeps it for the next read: `false` at the end of the stream.
    async fn try_peek(&mut self, buf: &mut [u8]) -> io::Result<bool> {
        if self.ahead.is_empty() {
            let mut chunk = vec![0u8; PEEK_BYTES];
            let n = self.inner.read(&mut chunk).await?;
            if n == 0 {
                return Ok(false);
            }
            self.ahead.extend_from_slice(&chunk[..n]);
        }
        let n = buf.len().min(self.ahead.len());
        buf[..n].copy_from_slice(&self.ahead[..n]);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use pingora_core::protocols::IO;

    use super::*;

    fn is_io<T: IO>() {}

    /// The stream is a Pingora transport (the session takes a `Box<dyn IO>`).
    #[test]
    fn tls_io_is_a_pingora_stream() {
        is_io::<TlsIo>();
    }
}
