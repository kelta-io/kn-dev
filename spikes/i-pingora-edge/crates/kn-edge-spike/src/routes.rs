//! Route table: loaded from a file and hot-swapped without restart. The file stands in for the
//! registry feed; in `kn-edge` the same `on_config_changed` handler is fed by the NATS
//! `ConfigChanged` broadcast (rule 3: the table mutates only there).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use arc_swap::ArcSwap;
use async_trait::async_trait;
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamProtocol {
    H1,
    /// HTTP/2 cleartext with prior knowledge.
    H2c,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    Required,
    Public,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    Http,
    /// Long-lived `text/event-stream`: read timeout is the idle gap between events.
    Sse,
    /// WebSocket pass-through: always HTTP/1.1 upstream; read timeout is the idle gap.
    Ws,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RouteFile {
    pub id: String,
    /// `/api/` (prefix, ends with `/`) or `/ws/realtime` (exact or followed by `/` / `?`).
    pub prefix: String,
    pub upstream: String,
    #[serde(default = "h1")]
    pub protocol: UpstreamProtocol,
    #[serde(default = "required")]
    pub auth: AuthMode,
    #[serde(default = "http")]
    pub kind: RouteKind,
    pub connect_timeout_ms: Option<u64>,
    pub read_timeout_ms: Option<u64>,
    pub write_timeout_ms: Option<u64>,
}

fn h1() -> UpstreamProtocol {
    UpstreamProtocol::H1
}
fn required() -> AuthMode {
    AuthMode::Required
}
fn http() -> RouteKind {
    RouteKind::Http
}

#[derive(Debug, Clone, Deserialize)]
pub struct RouteTableFile {
    pub version: u64,
    /// slug -> tenant id
    #[serde(default)]
    pub tenants: BTreeMap<String, String>,
    /// custom domain host -> slug
    #[serde(default)]
    pub domains: BTreeMap<String, String>,
    pub routes: Vec<RouteFile>,
}

#[derive(Debug, Clone)]
pub struct Route {
    pub id: String,
    pub prefix: Vec<u8>,
    pub upstream: SocketAddr,
    pub protocol: UpstreamProtocol,
    pub auth: AuthMode,
    pub kind: RouteKind,
    pub connect_timeout: Option<Duration>,
    pub read_timeout: Option<Duration>,
    pub write_timeout: Option<Duration>,
}

#[derive(Debug, Default)]
pub struct RouteTable {
    pub version: u64,
    pub tenants: BTreeMap<String, String>,
    pub domains: BTreeMap<String, String>,
    /// sorted by prefix length, longest first
    pub routes: Vec<Arc<Route>>,
}

#[derive(Debug, thiserror::Error)]
pub enum RouteError {
    #[error("read: {0}")]
    Read(#[from] std::io::Error),
    #[error("parse: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("route {0}: bad upstream '{1}'")]
    Upstream(String, String),
    #[error("route {0}: prefix must start with '/'")]
    Prefix(String),
    #[error("duplicate route prefix '{0}'")]
    Duplicate(String),
}

impl RouteTable {
    pub fn parse(text: &str) -> Result<Self, RouteError> {
        let f: RouteTableFile = serde_json::from_str(text)?;
        let mut routes = Vec::with_capacity(f.routes.len());
        let mut seen = std::collections::BTreeSet::new();
        for r in f.routes {
            if !r.prefix.starts_with('/') {
                return Err(RouteError::Prefix(r.id));
            }
            if !seen.insert(r.prefix.clone()) {
                return Err(RouteError::Duplicate(r.prefix));
            }
            let upstream: SocketAddr = r
                .upstream
                .parse()
                .map_err(|_| RouteError::Upstream(r.id.clone(), r.upstream.clone()))?;
            routes.push(Arc::new(Route {
                id: r.id,
                prefix: r.prefix.into_bytes(),
                upstream,
                protocol: if r.kind == RouteKind::Ws {
                    UpstreamProtocol::H1
                } else {
                    r.protocol
                },
                auth: r.auth,
                kind: r.kind,
                connect_timeout: r.connect_timeout_ms.map(Duration::from_millis),
                read_timeout: r.read_timeout_ms.map(Duration::from_millis),
                write_timeout: r.write_timeout_ms.map(Duration::from_millis),
            }));
        }
        routes.sort_by_key(|r| std::cmp::Reverse(r.prefix.len()));
        Ok(RouteTable {
            version: f.version,
            tenants: f.tenants,
            domains: f.domains,
            routes,
        })
    }

    /// Longest-prefix match on the (slug-stripped) raw path, query excluded.
    pub fn lookup(&self, raw_path: &[u8]) -> Option<Arc<Route>> {
        let path = match raw_path.iter().position(|b| *b == b'?') {
            Some(q) => &raw_path[..q],
            None => raw_path,
        };
        self.routes
            .iter()
            .find(|r| {
                if r.prefix.ends_with(b"/") {
                    path.starts_with(&r.prefix) || path == &r.prefix[..r.prefix.len() - 1]
                } else {
                    path == r.prefix.as_slice()
                        || (path.starts_with(&r.prefix) && path[r.prefix.len()] == b'/')
                }
            })
            .cloned()
    }
}

/// Holds the live table. Readers take a lock-free snapshot per request.
pub struct RouteStore {
    current: ArcSwap<RouteTable>,
    pub swaps: AtomicU64,
    pub rejected: AtomicU64,
}

impl RouteStore {
    pub fn new(initial: RouteTable) -> Arc<Self> {
        Arc::new(RouteStore {
            current: ArcSwap::from_pointee(initial),
            swaps: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
        })
    }

    pub fn snapshot(&self) -> Arc<RouteTable> {
        self.current.load_full()
    }

    /// The ONLY mutation point (the `ConfigChanged` handler).
    pub fn on_config_changed(&self, text: &str) -> Result<u64, RouteError> {
        match RouteTable::parse(text) {
            Ok(t) => {
                let v = t.version;
                self.current.store(Arc::new(t));
                self.swaps.fetch_add(1, Ordering::Relaxed);
                Ok(v)
            }
            Err(e) => {
                self.rejected.fetch_add(1, Ordering::Relaxed);
                Err(e)
            }
        }
    }
}

/// Polls the route file and feeds changes to `on_config_changed`.
pub struct RouteWatcher {
    pub path: PathBuf,
    pub poll: Duration,
    pub store: Arc<RouteStore>,
}

fn stamp(path: &PathBuf) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

#[async_trait]
impl BackgroundService for RouteWatcher {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let mut last = stamp(&self.path);
        let mut tick = tokio::time::interval(self.poll);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = shutdown.changed() => return,
            }
            let now = stamp(&self.path);
            if now.is_none() || now == last {
                continue;
            }
            last = now;
            match tokio::fs::read_to_string(&self.path).await {
                Ok(text) => match self.store.on_config_changed(&text) {
                    Ok(v) => log::info!("route table swapped to version {v}"),
                    Err(e) => log::warn!("route table rejected, keeping old: {e}"),
                },
                Err(e) => log::warn!("route file unreadable, keeping old: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_prefix_and_segment_boundary() {
        let t = RouteTable::parse(
            r#"{"version":1,"routes":[
              {"id":"api","prefix":"/api/","upstream":"127.0.0.1:1"},
              {"id":"ai","prefix":"/api/ai/","upstream":"127.0.0.1:2"},
              {"id":"rt","prefix":"/ws/realtime","upstream":"127.0.0.1:3","kind":"ws"}]}"#,
        )
        .unwrap();
        assert_eq!(t.lookup(b"/api/things?x=1").unwrap().id, "api");
        assert_eq!(t.lookup(b"/api/ai/chat").unwrap().id, "ai");
        assert_eq!(t.lookup(b"/api").unwrap().id, "api");
        assert_eq!(t.lookup(b"/ws/realtime").unwrap().id, "rt");
        assert_eq!(t.lookup(b"/ws/realtime/x").unwrap().id, "rt");
        assert!(t.lookup(b"/ws/realtimeX").is_none());
        assert!(t.lookup(b"/other").is_none());
    }

    #[test]
    fn bad_table_is_rejected_and_old_kept() {
        let s = RouteStore::new(
            RouteTable::parse(r#"{"version":1,"routes":[{"id":"a","prefix":"/api/","upstream":"127.0.0.1:1"}]}"#)
                .unwrap(),
        );
        assert!(s.on_config_changed("{not json").is_err());
        assert_eq!(s.snapshot().version, 1);
        assert!(s.on_config_changed(r#"{"version":2,"routes":[]}"#).is_ok());
        assert_eq!(s.snapshot().version, 2);
    }
}
