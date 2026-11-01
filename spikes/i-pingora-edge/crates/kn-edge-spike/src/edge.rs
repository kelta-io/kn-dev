//! The `ProxyHttp` implementation. `request_filter` runs the reference chain in order:
//!
//! | reference order | step here |
//! |---|---|
//! | -400 IdentityHeaderStrip | strip `IDENTITY_HEADERS` |
//! | -390 ClientIpForwarding | resolve client IP (PROXY digest + trusted XFF walk) |
//! | -320 RootEndpoints | `GET /`, `GET /robots.txt` |
//! | -310 CustomDomain | `Host` -> slug from the route table |
//! | -300 TenantSlugExtraction | strip `/{slug}` on the raw bytes |
//! | -200 TenantResolution | URL wins; header claim only without one; strip client `X-Tenant-*` |
//! | -150/-50 rate limits | stub (spike h) |
//! | -100 JWT (-99 PAT stub) | `JwtVerifier` |
//! | 0 RouteAuthorization | stub (Cedar, spike b): required route needs a principal |
//! | 50 HeaderTransformation | `upstream_request_filter` injects identity + tenant headers |
//! | 100 SecurityHeaders | `response_filter` |
//! | 9000 QueryBracketEncoding | not needed: the raw request target is forwarded verbatim |

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use ipnet::IpNet;
use pingora::http::{RequestHeader, ResponseHeader};
use pingora::prelude::HttpPeer;
use pingora::proxy::{FailToProxy, ProxyHttp, Session};
use pingora::{Error, ErrorSource, ErrorType, Result};

use crate::auth::{JwtVerifier, Principal};
use crate::chain::{IDENTITY_HEADERS, SlugOutcome, error_body, extract_slug};
use crate::client_ip;
use crate::routes::{AuthMode, Route, RouteKind, RouteStore, UpstreamProtocol};

#[derive(Debug, Default)]
pub struct Metrics {
    pub requests: AtomicU64,
    pub status_1xx: AtomicU64,
    pub status_2xx: AtomicU64,
    pub status_3xx: AtomicU64,
    pub status_4xx: AtomicU64,
    pub status_5xx: AtomicU64,
    pub upstream_timeouts: AtomicU64,
    pub upstream_errors: AtomicU64,
    pub auth_failures: AtomicU64,
    pub ws_upgrades: AtomicU64,
}

impl Metrics {
    pub fn to_json(&self) -> serde_json::Value {
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        serde_json::json!({
            "requests": g(&self.requests),
            "status_1xx": g(&self.status_1xx),
            "status_2xx": g(&self.status_2xx),
            "status_3xx": g(&self.status_3xx),
            "status_4xx": g(&self.status_4xx),
            "status_5xx": g(&self.status_5xx),
            "upstream_timeouts": g(&self.upstream_timeouts),
            "upstream_errors": g(&self.upstream_errors),
            "auth_failures": g(&self.auth_failures),
            "ws_upgrades": g(&self.ws_upgrades),
        })
    }
}

pub struct Defaults {
    pub connect: Duration,
    pub read: Duration,
    pub write: Duration,
    pub sse_idle: Duration,
    pub ws_idle: Duration,
}

pub struct Edge {
    pub routes: Arc<RouteStore>,
    pub jwt: JwtVerifier,
    pub trusted: Vec<IpNet>,
    pub defaults: Defaults,
    pub keepalive_s: u64,
    pub metrics: Arc<Metrics>,
    pub service_name: String,
    pub docs_url: String,
}

#[derive(Default)]
pub struct Ctx {
    route: Option<Arc<Route>>,
    tenant_id: Option<String>,
    tenant_slug: Option<String>,
    principal: Option<Principal>,
    client_ip: Option<IpAddr>,
    upstream_target: Option<Vec<u8>>,
}

async fn respond(
    session: &mut Session,
    status: u16,
    content_type: &str,
    body: Bytes,
) -> Result<bool> {
    let mut resp = ResponseHeader::build(status, Some(4))?;
    resp.insert_header("content-type", content_type)?;
    resp.insert_header("content-length", body.len().to_string())?;
    resp.insert_header("x-content-type-options", "nosniff")?;
    session.write_response_header(Box::new(resp), false).await?;
    session.write_response_body(Some(body), true).await?;
    Ok(true)
}

async fn respond_error(
    session: &mut Session,
    status: u16,
    code: &str,
    title: &str,
    detail: &str,
) -> Result<bool> {
    respond(
        session,
        status,
        "application/vnd.api+json",
        error_body(status, code, title, detail),
    )
    .await
}

fn header_str<'a>(req: &'a RequestHeader, name: &str) -> Option<&'a str> {
    req.headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[async_trait]
impl ProxyHttp for Edge {
    type CTX = Ctx;

    fn new_ctx(&self) -> Ctx {
        Ctx::default()
    }

    async fn request_filter(&self, session: &mut Session, ctx: &mut Ctx) -> Result<bool> {
        self.metrics.requests.fetch_add(1, Ordering::Relaxed);
        session.set_keepalive(Some(self.keepalive_s));
        let table = self.routes.snapshot();

        // -400 strip client-forged identity headers
        {
            let req = session.req_header_mut();
            for h in IDENTITY_HEADERS {
                req.remove_header(*h);
            }
        }

        // -390 client IP
        let peer = session
            .client_addr()
            .and_then(|a| a.as_inet())
            .map(|a| a.ip());
        if let Some(peer) = peer {
            let req = session.req_header();
            let xff: Vec<&[u8]> = req
                .headers
                .get_all("x-forwarded-for")
                .iter()
                .map(|v| v.as_bytes())
                .collect();
            let real = req.headers.get("x-real-ip").map(|v| v.as_bytes());
            ctx.client_ip = Some(client_ip::resolve(peer, &xff, real, &self.trusted));
        }

        // -320 public root endpoints (exact match, any host)
        let method = session.req_header().method.clone();
        let raw = session.req_header().raw_path().to_vec();
        if method == http::Method::GET || method == http::Method::HEAD {
            if raw == b"/" {
                let body = serde_json::json!({"service": self.service_name, "docs": self.docs_url});
                return respond(session, 200, "application/json", Bytes::from(body.to_string()))
                    .await;
            }
            if raw == b"/robots.txt" {
                return respond(
                    session,
                    200,
                    "text/plain",
                    Bytes::from_static(b"User-agent: *\nDisallow: /\n"),
                )
                .await;
            }
        }

        // -310 custom domain, -300 slug
        let host = header_str(session.req_header(), "host")
            .map(|h| h.split(':').next().unwrap_or(h).to_ascii_lowercase());
        let mut url_slug: Option<String> = None;
        let mut target = raw.clone();
        if let Some(slug) = host.as_ref().and_then(|h| table.domains.get(h)) {
            url_slug = Some(slug.clone());
        } else if let SlugOutcome::Slug { slug, stripped } = extract_slug(&raw) {
            url_slug = Some(slug);
            target = stripped;
        }

        // -200 tenant resolution
        let mut header_sourced = false;
        if let Some(slug) = &url_slug {
            ctx.tenant_slug = Some(slug.clone());
            ctx.tenant_id = table.tenants.get(slug).cloned();
        } else {
            let req = session.req_header();
            if let Some(id) = header_str(req, "x-tenant-id") {
                ctx.tenant_id = Some(id.to_string());
                ctx.tenant_slug = table
                    .tenants
                    .iter()
                    .find(|(_, v)| v.as_str() == id)
                    .map(|(k, _)| k.clone());
                header_sourced = true;
            } else if let Some(slug) = header_str(req, "x-tenant-slug")
                && let Some(id) = table.tenants.get(slug) {
                    ctx.tenant_id = Some(id.clone());
                    ctx.tenant_slug = Some(slug.to_string());
                    header_sourced = true;
                }
        }
        {
            let req = session.req_header_mut();
            req.remove_header("x-tenant-id");
            req.remove_header("x-tenant-slug");
        }

        // -150/-50 rate limits: stub (spike h decides GCRA + NATS KV sync).

        // route lookup on the slug-stripped raw target
        let Some(route) = table.lookup(&target) else {
            return respond_error(session, 404, "route_not_found", "Not Found", "No route").await;
        };

        // -100 JWT / -99 PAT
        if route.auth == AuthMode::Required {
            let authz = session.req_header().headers.get("authorization").map(|v| v.as_bytes());
            match self.jwt.authenticate(authz, ctx.tenant_id.as_deref()) {
                Ok(p) => ctx.principal = Some(p),
                Err(e) => {
                    self.metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
                    return respond_error(session, 401, &e.to_string(), "Unauthorized", "").await;
                }
            }
            // 0 route authorization: stub for the in-process Cedar check (spike b).
        } else if header_sourced {
            // anonymous on a public path never runs under a header-claimed tenant
            ctx.tenant_id = None;
            ctx.tenant_slug = None;
        }

        if route.kind == RouteKind::Ws && session.is_upgrade_req() {
            self.metrics.ws_upgrades.fetch_add(1, Ordering::Relaxed);
        }
        ctx.upstream_target = (target != raw).then_some(target);
        ctx.route = Some(route);
        Ok(false)
    }

    async fn upstream_peer(&self, _session: &mut Session, ctx: &mut Ctx) -> Result<Box<HttpPeer>> {
        let Some(r) = ctx.route.as_ref() else {
            return Err(Error::new(ErrorType::InternalError));
        };
        let mut peer = HttpPeer::new(r.upstream, false, String::new());
        let idle_default = match r.kind {
            RouteKind::Http => self.defaults.read,
            RouteKind::Sse => self.defaults.sse_idle,
            RouteKind::Ws => self.defaults.ws_idle,
        };
        peer.options.connection_timeout = Some(r.connect_timeout.unwrap_or(self.defaults.connect));
        peer.options.read_timeout = Some(r.read_timeout.unwrap_or(idle_default));
        peer.options.write_timeout = Some(r.write_timeout.unwrap_or(self.defaults.write));
        peer.options.idle_timeout = Some(Duration::from_secs(60));
        if r.protocol == UpstreamProtocol::H2c {
            peer.options.set_http_version(2, 2);
        }
        Ok(Box::new(peer))
    }

    async fn upstream_request_filter(
        &self,
        session: &mut Session,
        up: &mut RequestHeader,
        ctx: &mut Ctx,
    ) -> Result<()> {
        // An h2 downstream request has no Host header (only :authority in the URI). Rewriting
        // the target drops the authority, and pingora refuses an H2 upstream request without
        // one ("no authority for H2 upstream request"), so pin it as Host first.
        if up.headers.get("host").is_none()
            && let Some(a) = up.uri.authority().map(|a| a.as_str().to_string()) {
                up.insert_header("Host", a)?;
            }
        if let Some(t) = &ctx.upstream_target {
            up.set_raw_path(t)?;
        }
        // 50 header transformation (identity headers were stripped at the chain head)
        if let Some(id) = &ctx.tenant_id {
            up.insert_header("X-Tenant-ID", id.as_str())?;
        }
        if let Some(slug) = &ctx.tenant_slug {
            up.insert_header("X-Tenant-Slug", slug.as_str())?;
        }
        if let Some(p) = &ctx.principal {
            let groups = p.groups.join(",");
            up.insert_header("X-Forwarded-User", p.username.as_str())?;
            up.insert_header("X-User-Id", p.user_id.as_str())?;
            up.insert_header("X-User-Type", p.user_type.as_str())?;
            up.insert_header("X-Forwarded-Groups", groups.as_str())?;
            up.insert_header("X-Forwarded-Roles", groups.as_str())?;
        }
        if let Some(ip) = ctx.client_ip {
            let ip = ip.to_string();
            up.insert_header("X-Kelta-Client-Ip", ip.as_str())?;
            let xff = match session.req_header().headers.get("x-forwarded-for") {
                Some(v) => format!("{}, {ip}", String::from_utf8_lossy(v.as_bytes())),
                None => ip,
            };
            up.insert_header("X-Forwarded-For", xff)?;
        }
        Ok(())
    }

    async fn response_filter(
        &self,
        _session: &mut Session,
        resp: &mut ResponseHeader,
        _ctx: &mut Ctx,
    ) -> Result<()> {
        if resp.status.as_u16() != 101 {
            resp.insert_header("x-content-type-options", "nosniff")?;
        }
        Ok(())
    }

    async fn fail_to_proxy(&self, session: &mut Session, e: &Error, _ctx: &mut Ctx) -> FailToProxy {
        let (code, slug) = match e.etype() {
            ErrorType::HTTPStatus(c) => (*c, "http_status"),
            ErrorType::ConnectTimedout => (504, "upstream_connect_timeout"),
            ErrorType::ReadTimedout | ErrorType::WriteTimedout => (504, "upstream_timeout"),
            _ => match e.esource() {
                ErrorSource::Upstream => (502, "upstream_unavailable"),
                ErrorSource::Downstream => match e.etype() {
                    ErrorType::WriteError | ErrorType::ReadError | ErrorType::ConnectionClosed => {
                        (0, "downstream_closed")
                    }
                    _ => (400, "bad_request"),
                },
                _ => (500, "internal_error"),
            },
        };
        if code == 504 {
            self.metrics.upstream_timeouts.fetch_add(1, Ordering::Relaxed);
        } else if code == 502 {
            self.metrics.upstream_errors.fetch_add(1, Ordering::Relaxed);
        }
        if code > 0 && session.response_written().is_none() {
            let title = match code {
                504 => "Gateway Timeout",
                502 => "Bad Gateway",
                400 => "Bad Request",
                _ => "Error",
            };
            let _ = respond_error(session, code, slug, title, "").await;
        }
        FailToProxy {
            error_code: code,
            can_reuse_downstream: false,
        }
    }

    async fn logging(&self, session: &mut Session, _e: Option<&Error>, _ctx: &mut Ctx) {
        let code = session
            .response_written()
            .map(|r| r.status.as_u16())
            .unwrap_or(0);
        let c = match code {
            100..=199 => &self.metrics.status_1xx,
            200..=299 => &self.metrics.status_2xx,
            300..=399 => &self.metrics.status_3xx,
            400..=499 => &self.metrics.status_4xx,
            _ => &self.metrics.status_5xx,
        };
        c.fetch_add(1, Ordering::Relaxed);
    }
}
