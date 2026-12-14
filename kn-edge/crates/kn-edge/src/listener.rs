//! The public listener (spec p1/10 → Listeners and trust; Limits → Downstream deadlines; spike i
//! §5.3, §5.5).
//!
//! The edge owns its accept loop instead of running a Pingora `Server` (no Pingora signal
//! handling, no YAML config, no fd transfer: M6). For each connection, with the listener settings
//! read when it was accepted:
//!
//! 1. Over `edge.downstream.max-connections` open connections, it is closed at accept.
//! 2. With PROXY `required`, the trust decision, then the header ([`crate::proxy_protocol`]).
//! 3. Pingora's HTTP/1 session loop: each request head must arrive within
//!    `edge.downstream.header-read-timeout-ms` of the connection (or of the first byte of a
//!    reused connection's next request), else the connection closes without an answer; between
//!    requests the connection waits at most `edge.downstream.keepalive-timeout-ms`. Body reads
//!    and response writes are bounded by Pingora's per-read and per-write timeouts.
//!
//! The custom hosts' TLS listener (kn-dev spec p9/10 R22, `KN_EDGE_TLS_PORT`) runs the same loop:
//! after PROXY, kn-edge-core's handshake ([`Certificates::accept`]) within
//! `edge.downstream.header-read-timeout-ms`; a refused or failed handshake closes the connection.
//! Each request then carries the connection's SNI.
//!
//! On [`IntakeContext::stop`] the listener stops accepting, idle connections close, and the intake
//! returns once every in-flight request finished.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use kn_edge_core::bootstrap::ProxyProtocol;
use kn_edge_core::metrics::metrics;
use kn_edge_core::tls::Certificates;
use kn_edge_core::{Edge, ListenerSettings, audit};
use kn_service::{BoxError, IntakeContext};
use pingora_core::apps::HttpServerApp as _;
use pingora_core::protocols::http::ServerSession;
use pingora_core::protocols::l4::stream::Stream as L4Stream;
use pingora_core::protocols::{GetSocketDigest as _, SocketDigest, Stream};
use pingora_core::server::configuration::ServerConf;
use pingora_proxy::{HttpProxy, http_proxy};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::proxy::{Connection, EdgeProxy};
use crate::proxy_protocol;
use crate::tls::TlsIo;

/// The pause after a failed `accept` (descriptor exhaustion), so the loop does not spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);

/// One open connection, released when dropped.
struct Slot(Arc<AtomicU64>);

impl Slot {
    fn acquire(open: &Arc<AtomicU64>, cap: u64) -> Option<Self> {
        open.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < cap).then_some(n + 1))
            .ok()
            .map(|_| Self(open.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Pingora's server configuration, built in code (never from YAML).
///
/// - `threads = 1`: the upstream pool's size is `upstream_keepalive_pool_size × threads`, and
///   the edge runs on kn-service's runtime, not on Pingora's thread pools.
/// - `max_retries = 2`: the first attempt and the one retry of an idempotent request.
/// - The grace fields are inert: no Pingora `Server` runs, so kn-service owns the shutdown timing
///   (M6).
pub(crate) fn server_conf(upstream_pool_max: usize) -> ServerConf {
    ServerConf {
        threads: 1,
        upstream_keepalive_pool_size: upstream_pool_max,
        max_retries: 2,
        grace_period_seconds: Some(0),
        graceful_shutdown_timeout_seconds: Some(0),
        ..ServerConf::default()
    }
}

/// Runs a listener until `context.stop`, then waits for in-flight requests: the public one
/// (`tls` `None`), or the custom hosts' TLS listener.
pub(crate) async fn run(
    edge: Edge,
    listener: TcpListener,
    conf: Arc<ServerConf>,
    tls: Option<Certificates>,
    context: IntakeContext,
) -> Result<(), BoxError> {
    let IntakeContext {
        readiness,
        stop,
        health,
    } = context;
    let proxy = Arc::new(http_proxy(&conf, EdgeProxy::new(edge.clone(), readiness, health)));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let open = Arc::new(AtomicU64::new(0));
    let tracker = TaskTracker::new();

    loop {
        let accepted = tokio::select! {
            () = stop.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let (tcp, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => {
                tracing::warn!(error = %e, "accept failed");
                tokio::select! {
                    () = stop.cancelled() => break,
                    () = tokio::time::sleep(ACCEPT_BACKOFF) => continue,
                }
            }
        };
        let settings = edge.listener_settings();
        let Some(slot) = Slot::acquire(&open, settings.max_connections) else {
            tracing::debug!("connection cap reached; closing a new connection");
            drop(tcp);
            continue;
        };
        tracker.spawn(serve_connection(
            proxy.clone(),
            tcp,
            peer,
            settings,
            tls.clone(),
            stop.clone(),
            shutdown_rx.clone(),
            slot,
        ));
    }

    drop(listener);
    // Requests parked on a keep-alive read end; in-flight ones finish with `Connection: close`.
    let _ = shutdown_tx.send(true);
    proxy.http_cleanup().await;
    tracker.close();
    tracker.wait().await;
    Ok(())
}

/// One downstream connection: PROXY, the TLS handshake on the TLS listener, then requests until
/// the client, a deadline or the drain ends it.
#[allow(clippy::too_many_arguments)]
async fn serve_connection(
    proxy: Arc<HttpProxy<EdgeProxy>>,
    mut tcp: TcpStream,
    peer: SocketAddr,
    settings: ListenerSettings,
    tls: Option<Certificates>,
    stop: CancellationToken,
    shutdown: watch::Receiver<bool>,
    _slot: Slot,
) {
    let _ = tcp.set_nodelay(true);
    let proxy_source = if settings.proxy_protocol == ProxyProtocol::Required {
        match proxy_protocol::accept(&mut tcp, peer, &settings.proxy_senders, settings.proxy_header_timeout).await {
            Ok(source) => source,
            Err(refusal) => {
                audit::proxy_refused(peer.ip(), refusal.as_str());
                return;
            }
        }
    } else {
        None
    };
    let client = proxy_source.unwrap_or(peer);
    let mut head_deadline = Instant::now() + settings.header_read;

    let (mut stream, tls_sni): (Stream, Option<String>) = match tls {
        None => {
            let mut l4 = L4Stream::from(tcp);
            let digest = SocketDigest::from_raw_fd(std::os::fd::AsRawFd::as_raw_fd(&l4));
            let _ = digest.peer_addr.set(Some(client.into()));
            l4.set_socket_digest(digest);
            (Box::new(l4), None)
        }
        // The handshake, certificate reads included, fits in the first head's deadline.
        Some(certificates) => match tokio::time::timeout_at(head_deadline, certificates.accept(tcp)).await {
            Ok(Ok((tls, sni))) => (Box::new(TlsIo::new(tls, client)), Some(sni)),
            Ok(Err(error)) => {
                tracing::debug!(%error, "TLS handshake ended the connection");
                return;
            }
            Err(_) => {
                metrics().downstream_timeout("header");
                audit::request_refused(client.ip(), "tls-handshake-timeout");
                return;
            }
        },
    };
    let mut first = true;

    loop {
        if !first {
            // Between requests: the next one's first byte within the keep-alive timeout.
            let mut byte = [0u8; 1];
            let next = tokio::select! {
                () = stop.cancelled() => return,
                next = tokio::time::timeout(settings.keepalive, stream.try_peek(&mut byte)) => next,
            };
            if !matches!(next, Ok(Ok(true))) {
                return;
            }
            head_deadline = Instant::now() + settings.header_read;
        }
        first = false;

        let mut session = ServerSession::new_http1(stream);
        // Header reads are bounded here (the head deadline), not by Pingora's keep-alive read.
        session.set_keepalive(Some(0));
        session.set_read_timeout(Some(settings.body_read_idle));
        session.set_write_timeout(Some(settings.write_idle));
        let head_read = Arc::new(AtomicBool::new(false));
        session.set_connection_user_context(Some(Box::new(Connection {
            peer,
            proxy_source,
            head_read: head_read.clone(),
            upstream_idle: settings.upstream_idle,
            linger: settings.linger,
            tls_sni: tls_sni.clone(),
        })));

        let request = proxy.process_new_http(session, &shutdown);
        tokio::pin!(request);
        let reused = tokio::select! {
            reused = &mut request => reused,
            () = tokio::time::sleep_until(head_deadline) => {
                if head_read.load(Ordering::Acquire) {
                    request.await
                } else {
                    metrics().downstream_timeout("header");
                    audit::request_refused(client.ip(), "header-read-timeout");
                    return;
                }
            }
        };
        let Some(reused) = reused else {
            return;
        };
        let (next, _persistent) = reused.consume();
        stream = next;
        if stop.is_cancelled() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn slots_stop_at_the_cap_and_come_back() {
        let open = Arc::new(AtomicU64::new(0));
        let a = Slot::acquire(&open, 2).unwrap();
        let _b = Slot::acquire(&open, 2).unwrap();
        assert!(Slot::acquire(&open, 2).is_none());
        drop(a);
        assert!(Slot::acquire(&open, 2).is_some());
    }

    #[test]
    fn server_conf_is_built_in_code() {
        let conf = server_conf(128);
        assert_eq!(conf.threads, 1);
        assert_eq!(conf.upstream_keepalive_pool_size, 128);
        assert_eq!(conf.max_retries, 2);
    }
}
