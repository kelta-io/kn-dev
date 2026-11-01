//! Health + metrics listener (no PROXY protocol, so probes can reach it directly).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use pingora::apps::http_app::ServeHttp;
use pingora::protocols::http::ServerSession;

use crate::edge::Metrics;
use crate::proxy_protocol::PpPolicy;
use crate::routes::RouteStore;

pub struct Health {
    pub metrics: Arc<Metrics>,
    pub routes: Arc<RouteStore>,
    pub pp: Arc<PpPolicy>,
}

#[async_trait]
impl ServeHttp for Health {
    async fn response(&self, s: &mut ServerSession) -> http::Response<Vec<u8>> {
        let path = s.req_header().uri.path().to_string();
        let (code, body) = match path.as_str() {
            "/healthz" | "/readyz" => (200, b"ok".to_vec()),
            "/metrics" => {
                let t = self.routes.snapshot();
                let g = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
                let v = serde_json::json!({
                    "pid": std::process::id(),
                    "routes_version": t.version,
                    "route_swaps": g(&self.routes.swaps),
                    "route_rejected": g(&self.routes.rejected),
                    "pp_proxied": g(&self.pp.stats.proxied),
                    "pp_local": g(&self.pp.stats.local),
                    "pp_direct": g(&self.pp.stats.direct),
                    "pp_rejected": g(&self.pp.stats.rejected),
                    "http": self.metrics.to_json(),
                });
                (200, v.to_string().into_bytes())
            }
            _ => (404, b"not found".to_vec()),
        };
        http::Response::builder()
            .status(code)
            .header("content-type", if path == "/metrics" { "application/json" } else { "text/plain" })
            .header("content-length", body.len())
            .body(body)
            .unwrap_or_default()
    }
}
