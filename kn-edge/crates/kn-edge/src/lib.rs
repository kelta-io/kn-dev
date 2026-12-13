//! The Pingora adapter of the edge (spec p1/10 → Pingora, M10).
//!
//! Every decision lives in [`kn_edge_core`]: this crate turns a Pingora session into a
//! [`kn_edge_core::RequestHead`], asks [`kn_edge_core::Edge::decide`], and carries out the
//! [`kn_edge_core::Decision`] it gets (a reply, a forward or the health hand-off). It owns the
//! public listener, the PROXY wrapper, the downstream deadlines and the upstream pool, and nothing
//! else. Pingora types never leave this crate.
//!
//! - [`service`]: the edge as a kn-service [`Service`]: no axum routes, the public listener as an
//!   [`Intake`], and kn-edge-core's startup tasks, background tasks, health check and timings.
//!   The split binary (`kn-edge serve`) and the all-in-one `kn` both build it.
//! - [`bind`]: the public listener's socket, and the custom hosts' TLS listener's
//!   (`KN_EDGE_TLS_PORT`, kn-dev spec p9/10 R22).
//!
//! Pingora comes from the fork `kelta-io/pingora` (tag `0.9.0-kn.4`, `docs/pingora.md`); its
//! `ServerConf` is built in code, and no Pingora `Server`, signal handler or YAML file is used.

use std::net::SocketAddr;
use std::sync::Arc;

use kn_edge_core::{Edge, startup};
use kn_nats::Nats;
use kn_service::{BuildInfo, Intake, Routes, Service};
use tokio::net::{TcpListener, TcpSocket};

pub mod cli;
mod listener;
mod proxy;
mod proxy_protocol;
mod tls;
mod trace;

/// The binary's name and version.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-edge",
    version: env!("CARGO_PKG_VERSION"),
};

/// The public listener intake's name (in logs).
pub const PUBLIC_LISTENER: &str = "edge-public-listener";

/// The custom hosts' TLS listener intake's name (in logs; kn-dev spec p9/10 R22).
pub const TLS_LISTENER: &str = "edge-tls-listener";

/// The listen backlog of the public listener.
const BACKLOG: u32 = 1024;

/// What the adapter needs from the bootstrap config beyond the [`Edge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterOptions {
    /// `KN_EDGE_UPSTREAM_POOL_MAX`: pooled upstream connections kept.
    pub upstream_pool_max: usize,
}

/// Binds the public listener on `address`. Call it inside the tokio runtime (the services
/// closure of [`kn_service::serve_with`]).
pub fn bind(address: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = if address.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    socket.set_reuseaddr(true)?;
    socket.set_nodelay(true)?;
    socket.bind(address)?;
    socket.listen(BACKLOG)
}

/// The public listener as an [`Intake`]: it accepts on `listener` until kn-service's shutdown
/// stops it, then returns once the in-flight requests finished.
pub fn intake(edge: &Edge, listener: TcpListener, options: AdapterOptions) -> Intake {
    let edge = edge.clone();
    let conf = Arc::new(listener::server_conf(options.upstream_pool_max));
    Intake::new(PUBLIC_LISTENER, move |context| {
        listener::run(edge, listener, conf, None, context)
    })
}

/// The custom hosts' TLS listener as an [`Intake`] (kn-dev spec p9/10 R22): PROXY as on the
/// public listener, then the TLS handshake with the host's certificate, then the same request
/// loop; each request carries the connection's SNI.
pub fn tls_intake(edge: &Edge, listener: TcpListener, options: AdapterOptions) -> Intake {
    let edge = edge.clone();
    let conf = Arc::new(listener::server_conf(options.upstream_pool_max));
    Intake::new(TLS_LISTENER, move |context| {
        let certificates = edge.certificates().clone();
        listener::run(edge, listener, conf, Some(certificates), context)
    })
}

/// The edge service: no axum routes, the public listener on `listener`, the custom hosts' TLS
/// listener on `tls` when `KN_EDGE_TLS_PORT` is set, and kn-edge-core's startup and background
/// tasks, health check, shutdown step and timings ([`startup::register`]).
pub fn service(
    edge: &Edge,
    nats: &Nats,
    listener: TcpListener,
    tls: Option<TcpListener>,
    options: AdapterOptions,
) -> Service {
    let mut service = Service::new(BUILD.name, Routes::new()).intake(intake(edge, listener, options));
    if let Some(tls) = tls {
        service = service.intake(tls_intake(edge, tls, options));
    }
    startup::register(service, edge, nats)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_edge_core::testing::EdgeBuilder;
    use kn_nats::NatsOptions;

    use super::*;

    /// Rule 7: the edge serves no axum route of its own; every public request goes through the
    /// intake, and the only routes are spec 01's health and info routes.
    #[tokio::test]
    async fn the_edge_service_has_no_axum_routes() {
        let edge = EdgeBuilder::new().build();
        let config = kn_config::NatsBootstrap::from_vars([("NATS_URL", "nats://127.0.0.1:1")])
            .unwrap()
            .nats;
        let nats = Nats::connect(&config, BUILD.name, NatsOptions::default()).unwrap();
        let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let service = service(&edge, &nats, listener, None, AdapterOptions { upstream_pool_max: 8 });
        assert!(service.routes().table().is_empty());
        assert!(!service.startup_task_names().is_empty());
    }
}
