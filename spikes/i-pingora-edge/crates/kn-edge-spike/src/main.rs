//! `KN_EDGE_CONFIG=edge.json kn-edge-spike -c pingora.yaml [-u]`
//!
//! Wiring is explicit (rule 6): bootstrap config validated first (refuse to start on error),
//! then the Pingora server, the edge proxy service wrapped in the PROXY-protocol app, the
//! health service and the route-table watcher.

use std::sync::Arc;
use std::time::Duration;

use pingora::apps::HttpServerOptions;
use pingora::apps::http_app::HttpServer;
use pingora::listeners::{DEFAULT_L4_WRITE_BUFFER_SIZE, L4BufferSettings, ListenerConfig};
use pingora::server::Server;
use pingora::server::configuration::Opt;
use pingora::services::background::background_service;
use pingora::services::listening::Service;

use kn_edge_spike::auth::JwtVerifier;
use kn_edge_spike::config::EdgeConfig;
use kn_edge_spike::edge::{Defaults, Edge, Metrics};
use kn_edge_spike::health::Health;
use kn_edge_spike::proxy_protocol::{EdgeApp, PpPolicy, PpStats};
use kn_edge_spike::routes::{RouteStore, RouteTable, RouteWatcher};

fn refuse(msg: String) -> ! {
    eprintln!("kn-edge-spike: refusing to start: {msg}");
    std::process::exit(2)
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let cfg = EdgeConfig::from_env().unwrap_or_else(|e| refuse(e.to_string()));
    let trusted = cfg.trusted_nets().unwrap_or_else(|e| refuse(e.to_string()));
    let jwt = JwtVerifier::from_config(&cfg.jwt_keys).unwrap_or_else(|e| refuse(e.to_string()));
    let text = std::fs::read_to_string(&cfg.routes_file)
        .unwrap_or_else(|e| refuse(format!("routes file: {e}")));
    let table = RouteTable::parse(&text).unwrap_or_else(|e| refuse(format!("routes file: {e}")));
    let store = RouteStore::new(table);
    let metrics = Arc::new(Metrics::default());

    let mut server = Server::new(Some(Opt::parse_args())).unwrap_or_else(|e| refuse(e.to_string()));
    server.bootstrap();

    let edge = Edge {
        routes: store.clone(),
        jwt,
        trusted: trusted.clone(),
        defaults: Defaults {
            connect: Duration::from_millis(cfg.connect_timeout_ms),
            read: Duration::from_millis(cfg.read_timeout_ms),
            write: Duration::from_millis(cfg.write_timeout_ms),
            sse_idle: Duration::from_secs(300),
            ws_idle: Duration::from_secs(3600),
        },
        keepalive_s: cfg.downstream_keepalive_s,
        metrics: metrics.clone(),
        service_name: "kelta-api".to_string(),
        docs_url: "https://kelta.io/docs".to_string(),
    };
    let mut proxy = pingora::proxy::http_proxy(&server.configuration, edge);
    let mut opts = HttpServerOptions::default();
    opts.h2c = cfg.h2c;
    proxy.server_options = Some(opts);

    let pp = Arc::new(PpPolicy {
        enabled: cfg.proxy_protocol,
        trusted,
        untrusted: cfg.untrusted_policy,
        timeout: Duration::from_millis(cfg.proxy_header_timeout_ms),
        stats: PpStats::default(),
    });
    let mut edge_svc = Service::new(
        "kn-edge".to_string(),
        EdgeApp {
            inner: Arc::new(proxy),
            policy: pp.clone(),
        },
    );
    match cfg.downstream_read_buffer_kib {
        Some(kib) => edge_svc.add_listener(ListenerConfig::tcp(&cfg.listen).l4_buffer(
            L4BufferSettings::new(kib * 1024, DEFAULT_L4_WRITE_BUFFER_SIZE),
        )),
        None => edge_svc.add_tcp(&cfg.listen),
    }

    let mut health_svc = Service::new(
        "kn-edge-health".to_string(),
        HttpServer::new_app(Health {
            metrics,
            routes: store.clone(),
            pp,
        }),
    );
    health_svc.add_tcp(&cfg.health_listen);

    let watcher = background_service(
        "routes",
        RouteWatcher {
            path: cfg.routes_file.clone(),
            poll: Duration::from_millis(cfg.routes_poll_ms),
            store,
        },
    );

    server.add_service(edge_svc);
    server.add_service(health_svc);
    server.add_service(watcher);
    server.run_forever();
}
