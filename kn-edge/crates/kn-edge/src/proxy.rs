//! The `ProxyHttp` implementation: every hook hands the decision to kn-edge-core's seam and carries
//! out what it says (spec p1/10 → the seam in kn-edge's `CLAUDE.md`).
//!
//! - `request_filter`: builds the [`RequestHead`], calls [`Edge::decide`] and writes a
//!   [`Decision::Reply`] or the health router's answer itself; a [`Decision::Forward`] continues.
//! - `upstream_peer`: an HTTP/1 peer with the plan's timeouts, the upgrade denial (every route
//!   but a `ws` one) and the pooled connection idle timeout. On a `ws` route Pingora tunnels
//!   after core's `101` (fork patch (f) ends the tunnel only on an upgraded body's end); any
//!   other status from core passes through as a normal response.
//! - `upstream_request_filter`: the raw target byte for byte, the plan's header edits and the
//!   edge span's `traceparent`.
//! - `request_body_filter`: counts the body against the plan's limit (`413`, then both
//!   connections close).
//! - `upstream_response_filter` / `response_filter`: [`Edge::on_upstream_response`], then the
//!   plan's [`ResponseEdits`](kn_edge_core::ResponseEdits).
//! - `fail_to_connect`, `error_while_proxy`, `fail_to_proxy`: transport failures become
//!   [`Edge::failure_reply`]; Pingora writes no answer of its own. Only an idempotent request on a
//!   reused pooled connection that failed before any response byte is retried, once.
//! - `early_error_response` (fork patch (e)): a request Pingora refuses before any other hook (a
//!   head it cannot parse or validate, one over its 64 KiB cap, `CONNECT`) gets
//!   [`Edge::early_reply`], not Pingora's bare answer.
//! - `suppress_error_log`: downstream errors are counted (`kn_edge_downstream_closed_total`, M5)
//!   and the edge's own failures are logged here at `warn`, so Pingora logs neither at `error`.
//! - `logging`: [`Edge::record_response`] for forwarded responses.

use std::any::Any;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use http::header::{CONTENT_LENGTH, TRANSFER_ENCODING};
use http::{HeaderMap, Method, StatusCode};
use kn_edge_core::metrics::metrics;
use kn_edge_core::{
    Decision, EarlyHead, EarlyRefusal, Edge, Failure, ForwardPlan, Phase, Reply, RequestHead, UpstreamVerdict, audit,
    client_ip,
};
use kn_service::Readiness;
use pingora_core::protocols::Digest;
use pingora_core::protocols::http::ServerSession;
use pingora_core::upstreams::peer::{HttpPeer, HttpUpstreamRequestPolicy};
use pingora_error::{Error, ErrorSource, ErrorType, Result};
use pingora_http::{RequestHeader, ResponseHeader};
use pingora_proxy::{FailToProxy, ProxyHttp, Session};
use tower::ServiceExt as _;
use tracing::{Instrument as _, Span};

use crate::trace;

/// The largest health or info answer the adapter copies.
const HEALTH_BODY_LIMIT: usize = 64 * 1024;

/// What a downstream connection tells each of its requests, through Pingora's connection user
/// context ([`ProxyHttp::on_connection_reuse`] runs once the request head is read).
pub(crate) struct Connection {
    /// The socket peer.
    pub(crate) peer: SocketAddr,
    /// The PROXY header's source, when there was one.
    pub(crate) proxy_source: Option<SocketAddr>,
    /// Set when the head is read: the head deadline no longer applies.
    pub(crate) head_read: Arc<AtomicBool>,
    /// `edge.upstream.idle-timeout-ms`, read when the connection was accepted.
    pub(crate) upstream_idle: Duration,
    /// `edge.downstream.linger-ms`, read when the connection was accepted.
    pub(crate) linger: Duration,
    /// The normalized SNI of a connection on the TLS listener (kn-dev spec p9/10 R22).
    pub(crate) tls_sni: Option<String>,
}

/// The per-request state.
#[derive(Default)]
pub(crate) struct RequestCtx {
    peer: Option<SocketAddr>,
    proxy_source: Option<SocketAddr>,
    upstream_idle: Option<Duration>,
    /// `edge.downstream.linger-ms`: zero until the connection's context is read.
    linger: Duration,
    tls_sni: Option<String>,
    head_request: bool,
    plan: Option<Box<ForwardPlan>>,
    span: Option<Span>,
    /// `edge.upstream.connect`: from `upstream_peer` until Pingora holds an upstream connection
    /// (pooled or new), or the connect failed.
    connect_span: Option<Span>,
    /// A failure a hook saw (a body over the limit, an unresolvable address).
    failure: Option<Failure>,
    /// The answer to an upstream response head the edge refused.
    refusal: Option<Reply>,
    body_bytes: u64,
    retried: bool,
    /// The answer is already counted in `kn_edge_requests_total`.
    counted: bool,
    /// The final error is handled (counted or logged by the edge).
    handled: bool,
    /// When the request head was read, for `kn_edge_request_duration_seconds`.
    started: Option<Instant>,
    /// The answer's metrics route label.
    label: Option<String>,
    /// The request's method.
    method: Option<String>,
}

impl RequestCtx {
    fn client(&self) -> Option<IpAddr> {
        self.peer
            .map(|peer| client_ip::connection_address(peer, self.proxy_source))
    }
}

/// Upstream addresses, resolved off the request path's blocking pool and reused for
/// the current `edge.upstream.dns-ttl-seconds` setting.
#[derive(Default)]
struct Resolver {
    cache: Mutex<HashMap<String, (SocketAddr, Instant)>>,
}

impl Resolver {
    async fn resolve(&self, authority: &str, timeout: Duration, ttl: Duration) -> Option<SocketAddr> {
        if let Ok(address) = authority.parse::<SocketAddr>() {
            return Some(address);
        }
        {
            let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((address, at)) = cache.get(authority)
                && at.elapsed() < ttl
            {
                return Some(*address);
            }
        }
        let address = tokio::time::timeout(timeout, tokio::net::lookup_host(authority))
            .await
            .ok()?
            .ok()?
            .next()?;
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(authority.to_owned(), (address, Instant::now()));
        Some(address)
    }
}

/// The edge as a Pingora `ProxyHttp`.
pub(crate) struct EdgeProxy {
    edge: Edge,
    readiness: Readiness,
    health: axum::Router,
    resolver: Resolver,
}

impl EdgeProxy {
    pub(crate) fn new(edge: Edge, readiness: Readiness, health: axum::Router) -> Self {
        Self {
            edge,
            readiness,
            health,
            resolver: Resolver::default(),
        }
    }

    fn phase(&self) -> Phase {
        if self.readiness.is_draining() {
            Phase::Draining
        } else if self.readiness.is_ready() {
            Phase::Ready
        } else {
            Phase::Starting
        }
    }

    /// Spec 01's health and info routes, answered by kn-service's health router.
    async fn serve_health(&self, session: &mut Session, head_request: bool) -> Result<()> {
        let request_header = session.req_header();
        let mut request = http::Request::new(axum::body::Body::empty());
        request.method_mut().clone_from(&request_header.method);
        request.uri_mut().clone_from(&request_header.uri);
        request.headers_mut().clone_from(&request_header.headers);
        let response = match self.health.clone().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        let (parts, body) = response.into_parts();
        let body = axum::body::to_bytes(body, HEALTH_BODY_LIMIT)
            .await
            .map_err(|e| Error::because(ErrorType::InternalError, "reading the health answer", e))?;
        let reply = Reply {
            status: parts.status,
            headers: parts.headers,
            body,
            close: false,
            stamp: Box::default(),
        };
        write_reply(session, &reply, head_request, Duration::ZERO).await
    }
}

/// The request head the core decides on.
fn request_head(header: &RequestHeader, peer: SocketAddr, proxy_source: Option<SocketAddr>) -> RequestHead {
    RequestHead {
        method: header.method.as_str().to_owned(),
        target: header.raw_path().to_vec(),
        version: header.version,
        headers: header.headers.clone(),
        peer,
        proxy_source,
        chunked: is_chunked(&header.headers),
        content_length: content_length(&header.headers),
        tls_sni: None,
    }
}

fn is_chunked(headers: &HeaderMap) -> bool {
    headers.get_all(TRANSFER_ENCODING).iter().any(|value| {
        value
            .to_str()
            .ok()
            .and_then(|v| v.rsplit(',').next())
            .is_some_and(|last| last.trim().eq_ignore_ascii_case("chunked"))
    })
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    let mut values = headers.get_all(CONTENT_LENGTH).iter();
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    first.to_str().ok()?.trim().parse().ok()
}

/// A status whose response has no body.
fn is_bodyless(status: StatusCode) -> bool {
    status.is_informational() || status == StatusCode::NO_CONTENT || status == StatusCode::NOT_MODIFIED
}

/// The response head of an edge answer, with `Content-Length` when the status has a body.
fn response_header(reply: &Reply) -> Result<ResponseHeader> {
    let mut response = ResponseHeader::build(reply.status, Some(reply.headers.len() + 3))?;
    for (name, value) in &reply.headers {
        response.append_header(name.clone(), value.clone())?;
    }
    if !is_bodyless(reply.status) && !reply.headers.contains_key(CONTENT_LENGTH) {
        response.insert_header(CONTENT_LENGTH, reply.body.len())?;
    }
    Ok(response)
}

/// Writes one answer the edge made: a [`Reply`] of the core, a failure reply or the health
/// router's answer. The connection closes after it when the reply says so, and when the request's
/// body was not read (the next request could not be framed). A body left unread is read and
/// dropped for at most `linger` first ([`linger`]).
async fn write_reply(session: &mut Session, reply: &Reply, head_request: bool, linger: Duration) -> Result<()> {
    let response = response_header(reply)?;
    let unread = !session.is_body_empty();
    if reply.close || unread {
        session.set_keepalive(None);
    }
    let send_body = !head_request && !is_bodyless(reply.status) && !reply.body.is_empty();
    session.write_response_header(Box::new(response), !send_body).await?;
    if send_body {
        session.write_response_body(Some(reply.body.clone()), true).await?;
    }
    if unread {
        self::linger(session, linger).await;
    }
    Ok(())
}

/// Lingering close (RFC 9112 §9.6): after an answer to a request whose body the edge did not
/// read (a `413` on its declared length, a refusal before the body), reads and drops what the
/// client still sends, for at most `budget` (`edge.downstream.linger-ms`), each read bounded by
/// the body-read idle timeout. A socket closed with unread bytes makes the kernel send a reset,
/// which can discard the answer before the client reads it; after the drain it closes with a FIN.
async fn linger(session: &mut Session, budget: Duration) {
    if budget.is_zero() {
        return;
    }
    let deadline = tokio::time::Instant::now() + budget;
    while let Ok(Ok(Some(_))) = tokio::time::timeout_at(deadline, session.read_request_body()).await {}
}

/// Pre-read only an already admitted, replay-capacity-bounded enrollment candidate. The same
/// buffer is read by Pingora's H1/H2 upstream send path on the first attempt. Never sign on an
/// incomplete read, size error or truncated buffer.
async fn read_web_enrollment_body(session: &mut Session, limit: u64, budget: Duration) -> Result<Bytes> {
    session.enable_retry_buffering();
    let deadline = tokio::time::Instant::now() + budget;
    let mut count = 0_u64;
    while let Some(chunk) = tokio::time::timeout_at(deadline, session.read_request_body())
        .await
        .map_err(|_| Error::new_down(ErrorType::ReadTimedout))??
    {
        count = count.saturating_add(chunk.len() as u64);
        if count > limit || session.retry_buffer_truncated() {
            return Err(ended("web enrollment body exceeds replay limit"));
        }
    }
    let body = session.get_retry_buffer().unwrap_or_default();
    if !session.is_body_done() || session.retry_buffer_truncated() || body.len() as u64 != count {
        return Err(ended("web enrollment body could not be replayed"));
    }
    Ok(body)
}

/// What Pingora refused before any other hook ran. `error` is `None` only for `CONNECT` (the
/// fork's `early_error_response` contract). A head over the fork's cap (patch (b)) is the one
/// `InvalidHTTPHeader` told apart by its message, Pingora's `"Request header larger than …"`;
/// `proxy_it::head_over_64_kib_is_refused_before_buffering` fails if a Pingora bump changes it.
fn early_refusal(error: Option<&Error>) -> EarlyRefusal {
    match error {
        None => EarlyRefusal::Connect,
        Some(error)
            if error
                .context
                .as_ref()
                .is_some_and(|context| context.as_str().starts_with("Request header larger than")) =>
        {
            EarlyRefusal::HeadTooLarge
        }
        Some(_) => EarlyRefusal::InvalidHead,
    }
}

/// The failure of an upstream-side error.
fn upstream_failure(error: &Error) -> Option<Failure> {
    if *error.esource() == ErrorSource::Downstream {
        return None;
    }
    Some(match error.etype() {
        ErrorType::ConnectTimedout => Failure::ConnectTimeout,
        ErrorType::ConnectRefused
        | ErrorType::ConnectNoRoute
        | ErrorType::ConnectError
        | ErrorType::ConnectProxyFailure
        | ErrorType::SocketError
        | ErrorType::BindError => Failure::ConnectRefused,
        ErrorType::ReadTimedout => Failure::ReadTimeout,
        ErrorType::WriteTimedout => Failure::WriteTimeout,
        _ => Failure::Reset,
    })
}

/// Counts a downstream error: a deadline (`body`, `write`) or a closed connection (M5).
fn downstream_error(error: &Error, client: Option<IpAddr>) {
    let deadline = match error.etype() {
        ErrorType::ReadTimedout => Some(("body", "body-read-idle-timeout")),
        ErrorType::WriteTimedout => Some(("write", "write-idle-timeout")),
        _ => None,
    };
    match deadline {
        Some((kind, reason)) => {
            metrics().downstream_timeout(kind);
            if let Some(client) = client {
                audit::request_refused(client, reason);
            }
        }
        None => metrics().downstream_closed(),
    }
}

/// An error a hook raises to end the request; the answer is already in the context.
fn ended(what: &'static str) -> Box<Error> {
    Error::explain(ErrorType::Custom("kn-edge"), what)
}

#[async_trait]
impl ProxyHttp for EdgeProxy {
    type CTX = RequestCtx;

    fn new_ctx(&self) -> RequestCtx {
        RequestCtx::default()
    }

    fn on_connection_reuse(&self, _session: &mut Session, ctx: &mut RequestCtx, previous: Box<dyn Any + Send + Sync>) {
        if let Ok(connection) = previous.downcast::<Connection>() {
            connection.head_read.store(true, Ordering::Release);
            ctx.peer = Some(connection.peer);
            ctx.proxy_source = connection.proxy_source;
            ctx.upstream_idle = Some(connection.upstream_idle);
            ctx.linger = connection.linger;
            ctx.tls_sni.clone_from(&connection.tls_sni);
        }
    }

    async fn request_filter(&self, session: &mut Session, ctx: &mut RequestCtx) -> Result<bool> {
        let Some(peer) = ctx.peer else {
            return Err(Error::explain(ErrorType::InternalError, "no connection context"));
        };
        let phase = self.phase();
        if phase == Phase::Draining {
            session.set_keepalive(None);
        }
        let mut head = request_head(session.req_header(), peer, ctx.proxy_source);
        head.tls_sni.clone_from(&ctx.tls_sni);
        ctx.head_request = session.req_header().method == Method::HEAD;
        ctx.started = Some(Instant::now());
        ctx.method = Some(head.method.clone());
        // The entry span opens before the decision, so its steps show as its children (a health
        // or info request is not traced).
        let entry = self.edge.client_trace(&head).map(|client_trace| {
            let span = trace::request_span(&head.method, &head.target);
            trace::join(&span, &client_trace);
            span
        });
        let deciding = match &entry {
            Some(span) => tracing::info_span!(parent: span, "edge.decide"),
            None => Span::none(),
        };
        let decision = self.edge.decide(&head, phase).instrument(deciding).await;
        let entry = || entry.unwrap_or_else(|| trace::request_span(&head.method, &head.target));
        match decision {
            Decision::Health => {
                ctx.counted = true;
                self.serve_health(session, ctx.head_request).await?;
                Ok(true)
            }
            Decision::Reply(reply) => {
                ctx.counted = true;
                let span = entry();
                trace::stamp(&span, &reply.stamp);
                trace::status(&span, reply.status.as_u16());
                ctx.label = Some(reply.stamp.label.clone());
                ctx.span = Some(span);
                write_reply(session, &reply, ctx.head_request, ctx.linger).await?;
                Ok(true)
            }
            Decision::Forward(mut plan) => {
                let span = entry();
                span.record("upstream", plan.service.as_str());
                if let Some(amr) = plan.amr {
                    span.record("amr", amr);
                }
                if let Some(actor) = plan.actor {
                    span.record("actor", tracing::field::display(actor));
                }
                trace::stamp(&span, &plan.stamp);
                ctx.label = Some(plan.stamp.label.clone());
                if plan.close {
                    session.set_keepalive(None);
                }
                if !plan.deny_upgrades {
                    // A `ws` route (kn-dev spec p2/02 E8): after core's `101` the client's side of
                    // the tunnel is bounded by the route's idle timeout, not the body-read one.
                    session.set_read_timeout(plan.timeouts.idle);
                }
                ctx.span = Some(span);
                if let Some(limit) = plan.web_enrollment_read_limit() {
                    let budget = self.edge.listener_settings().body_read_idle;
                    match read_web_enrollment_body(session, limit, budget).await {
                        Ok(body) if head.content_length.is_none_or(|length| length == body.len() as u64) => {
                            self.edge.complete_web_enrollment(&mut plan, &body);
                        }
                        Ok(_) => {
                            session.set_keepalive(None);
                            ctx.plan = Some(plan);
                            return Err(ended("web enrollment body length mismatch"));
                        }
                        Err(error) => {
                            if session.retry_buffer_truncated() {
                                ctx.failure = Some(Failure::BodyTooLarge);
                            }
                            session.set_keepalive(None);
                            ctx.plan = Some(plan);
                            return Err(error);
                        }
                    }
                }
                ctx.plan = Some(plan);
                Ok(false)
            }
        }
    }

    /// A request Pingora refused before any other hook (fork patch (e)): the edge's envelope and
    /// headers instead of Pingora's bare `400`/`405`. Pingora closes the connection after it.
    async fn early_error_response(&self, session: &mut ServerSession, _status: u16, error: Option<&Error>) {
        let refusal = early_refusal(error);
        let header = session.req_header_opt();
        let head = header.map(|header| EarlyHead {
            version: header.version,
            target: header.raw_path(),
            headers: &header.headers,
        });
        let head_request = header.is_some_and(|header| header.method == Method::HEAD);
        let span = trace::request_span(
            header.map_or("-", |header| header.method.as_str()),
            header.map_or(b"".as_slice(), |header| header.raw_path()),
        );
        let client = session
            .client_addr()
            .and_then(|address| address.as_inet())
            .map(|address| address.ip());
        let reply = self.edge.early_reply(refusal, head, client);
        trace::status(&span, reply.status.as_u16());
        let body = if head_request { Bytes::new() } else { reply.body.clone() };
        let written = match response_header(&reply) {
            Ok(response) => session.write_error_response(response, body).await,
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            // The client went away before the answer: nothing more to say.
            tracing::debug!(error_type = e.etype().as_str(), "early refusal not written");
        }
    }

    async fn upstream_peer(&self, _session: &mut Session, ctx: &mut RequestCtx) -> Result<Box<HttpPeer>> {
        let Some(plan) = ctx.plan.as_ref() else {
            return Err(Error::explain(ErrorType::InternalError, "no forward plan"));
        };
        // Never a root of its own: without an entry span (none today on a forward) no span.
        let (connecting, resolving) = match &ctx.span {
            Some(span) => {
                let connecting = trace::connect_span(span);
                let resolving = tracing::info_span!(parent: &connecting, "edge.upstream.resolve");
                (connecting, resolving)
            }
            None => (Span::none(), Span::none()),
        };
        let resolved = self
            .resolver
            .resolve(
                &plan.upstream,
                plan.timeouts.connect,
                self.edge.settings().platform().seconds(kn_edge_core::settings::DNS_TTL),
            )
            .instrument(resolving)
            .await;
        ctx.connect_span = Some(connecting);
        let Some(address) = resolved else {
            ctx.connect_span = None;
            ctx.failure = Some(Failure::ConnectRefused);
            return Err(Error::new_up(ErrorType::ConnectError));
        };
        let mut peer = HttpPeer::new(address, false, String::new());
        peer.options.connection_timeout = Some(plan.timeouts.connect);
        // `sse` routes bound the wait for each read by their idle timeout (spike i).
        peer.options.read_timeout = Some(plan.timeouts.idle.unwrap_or(plan.timeouts.read));
        peer.options.write_timeout = Some(plan.timeouts.write);
        peer.options.idle_timeout = ctx.upstream_idle;
        peer.options.http_upstream_request_policy = if plan.deny_upgrades {
            HttpUpstreamRequestPolicy::deny_upgrades()
        } else {
            HttpUpstreamRequestPolicy::standard()
        };
        Ok(Box::new(peer))
    }

    async fn connected_to_upstream(
        &self,
        _session: &mut Session,
        reused: bool,
        _peer: &HttpPeer,
        _fd: std::os::unix::io::RawFd,
        _digest: Option<&Digest>,
        ctx: &mut RequestCtx,
    ) -> Result<()> {
        if let Some(span) = ctx.connect_span.take() {
            span.record("reused", reused);
        }
        Ok(())
    }

    async fn upstream_request_filter(
        &self,
        _session: &mut Session,
        upstream_request: &mut RequestHeader,
        ctx: &mut RequestCtx,
    ) -> Result<()> {
        let Some(plan) = ctx.plan.as_ref() else {
            return Err(Error::explain(ErrorType::InternalError, "no forward plan"));
        };
        upstream_request.set_raw_path(&plan.target)?;
        // `ForwardPlan::apply_request_headers`, through Pingora's header API (it keeps the
        // header-name case map in step).
        for name in &plan.remove {
            upstream_request.remove_header(name);
        }
        for (name, value) in &plan.set {
            upstream_request.insert_header(name.clone(), value.clone())?;
        }
        if let Some((traceparent, tracestate)) = ctx.span.as_ref().and_then(trace::headers) {
            upstream_request.insert_header("traceparent", traceparent)?;
            if let Some(tracestate) = tracestate {
                upstream_request.insert_header("tracestate", tracestate)?;
            }
        }
        Ok(())
    }

    async fn request_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<Bytes>,
        _end_of_stream: bool,
        ctx: &mut RequestCtx,
    ) -> Result<()> {
        let (Some(plan), Some(chunk)) = (ctx.plan.as_ref(), body.as_ref()) else {
            return Ok(());
        };
        ctx.body_bytes = ctx.body_bytes.saturating_add(chunk.len() as u64);
        if ctx.body_bytes > plan.max_body_bytes {
            ctx.failure = Some(Failure::BodyTooLarge);
            return Err(ended("request body over the limit"));
        }
        Ok(())
    }

    async fn upstream_response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut RequestCtx,
    ) -> Result<()> {
        let Some(plan) = ctx.plan.as_ref() else {
            return Ok(());
        };
        match self
            .edge
            .on_upstream_response(plan, upstream_response.status, &upstream_response.headers)
        {
            UpstreamVerdict::Pass => Ok(()),
            UpstreamVerdict::Refuse(reply) => {
                ctx.refusal = Some(reply);
                Err(ended("upstream response refused").into_up())
            }
        }
    }

    async fn response_filter(
        &self,
        session: &mut Session,
        response: &mut ResponseHeader,
        ctx: &mut RequestCtx,
    ) -> Result<()> {
        if response.status == StatusCode::SWITCHING_PROTOCOLS
            && let Some(plan) = ctx.plan.as_ref()
        {
            // Core's `101` on a `ws` route (a `101` elsewhere was refused upstream): its
            // `Sec-WebSocket-Accept`, `Upgrade`, `Connection` and chosen protocol pass unchanged;
            // its `Kn-*` headers go, and the request id is added. No profile: a `Connection:
            // close` while draining would break the handshake.
            for name in kn_edge_core::headers::kn_names(&response.headers) {
                response.remove_header(&name);
            }
            response.insert_header(kn_service::REQUEST_ID_HEADER, plan.request_id.as_str())?;
            return Ok(());
        }
        if response.status.is_informational() {
            return Ok(());
        }
        // Kn-dev spec p10/15 R28: the service marked the operation deprecated; the entry span, the
        // request log's record, names its route.
        if response.headers.contains_key("deprecation")
            && let (Some(span), Some(label)) = (&ctx.span, ctx.label.as_deref())
        {
            trace::deprecated(span, label);
        }
        if let Some(plan) = ctx.plan.as_ref() {
            // The upstream's `Kn-*` headers go; `{scriptHashes}` is filled from its
            // `Kn-Script-Hashes` (spec p2/09a C5).
            let edits = plan.response.for_upstream(&response.headers);
            for name in edits.remove.iter().chain(edits.set.keys()) {
                response.remove_header(name);
            }
            for (name, value) in &edits.set {
                response.append_header(name.clone(), value.clone())?;
            }
            for (name, value) in &edits.append {
                response.append_header(name.clone(), value.clone())?;
            }
            if plan.close {
                session.set_keepalive(None);
            }
        }
        // A response that started before the drain still closes its connection.
        if self.readiness.is_draining() {
            session.set_keepalive(None);
        }
        Ok(())
    }

    fn fail_to_connect(
        &self,
        _session: &mut Session,
        _peer: &HttpPeer,
        ctx: &mut RequestCtx,
        mut e: Box<Error>,
    ) -> Box<Error> {
        // Only a stale pooled connection is retried (error_while_proxy), never a failed connect.
        e.set_retry(false);
        ctx.connect_span = None;
        ctx.failure = Some(match e.etype() {
            ErrorType::ConnectTimedout => Failure::ConnectTimeout,
            _ => Failure::ConnectRefused,
        });
        e
    }

    fn error_while_proxy(
        &self,
        _peer: &HttpPeer,
        session: &mut Session,
        mut e: Box<Error>,
        ctx: &mut RequestCtx,
        client_reused: bool,
    ) -> Box<Error> {
        let eligible = !ctx.retried
            && ctx.failure.is_none()
            && ctx.refusal.is_none()
            && ctx.plan.as_ref().is_some_and(|plan| plan.retry_idempotent)
            && !session.as_ref().retry_buffer_truncated();
        if eligible {
            // Pingora marks a failure before any response byte on a reused connection
            // `ReusedOnly`; this keeps it only when the connection was in fact reused.
            e.retry.decide_reuse(client_reused);
        } else {
            e.set_retry(false);
        }
        if e.retry() {
            ctx.retried = true;
            // The retry replays the buffered body through `request_body_filter`.
            ctx.body_bytes = 0;
        }
        e
    }

    async fn fail_to_proxy(&self, session: &mut Session, e: &Error, ctx: &mut RequestCtx) -> FailToProxy {
        let closed = FailToProxy {
            error_code: 0,
            can_reuse_downstream: false,
        };
        // Never reuse a connection after a failure: the request body may be half read.
        session.set_keepalive(None);
        // No upstream was involved (the edge's own answer or the health router failed to write),
        // or the response already started: nothing more can be answered; the connection closes.
        if ctx.plan.is_none() || session.response_written().is_some() {
            if *e.etype() == ErrorType::InternalError {
                // A bug: Pingora logs it at `error`.
                return closed;
            }
            ctx.handled = true;
            if ctx.plan.is_none() || *e.esource() == ErrorSource::Downstream {
                downstream_error(e, ctx.client());
            } else if let Some(plan) = &ctx.plan {
                tracing::warn!(route = %plan.route_id, error_type = e.etype().as_str(), "upstream failed mid-response");
            }
            return closed;
        }
        let reply = if let Some(reply) = ctx.refusal.take() {
            Some(reply)
        } else if let Some(plan) = ctx.plan.as_ref() {
            ctx.failure.take().or_else(|| upstream_failure(e)).map(|failure| {
                if failure == Failure::BodyTooLarge {
                    tracing::debug!(route = %plan.route_id, "request body over the limit");
                } else {
                    tracing::warn!(route = %plan.route_id, ?failure, "upstream failure");
                }
                self.edge.failure_reply(plan, failure)
            })
        } else {
            None
        };
        let Some(reply) = reply else {
            // A downstream error before the response: the client went away or stalled.
            ctx.handled = true;
            downstream_error(e, ctx.client());
            return closed;
        };
        // The failure reply is counted where it is made.
        ctx.counted = true;
        ctx.handled = true;
        let error_code = match write_reply(session, &reply, ctx.head_request, ctx.linger).await {
            Ok(()) => reply.status.as_u16(),
            Err(_) => 0,
        };
        if let Some(span) = &ctx.span {
            trace::status(span, reply.status.as_u16());
        }
        FailToProxy {
            error_code,
            can_reuse_downstream: false,
        }
    }

    fn suppress_error_log(&self, _session: &Session, ctx: &RequestCtx, error: &Error) -> bool {
        ctx.handled || *error.esource() == ErrorSource::Downstream
    }

    /// What Pingora's own error and retry logs say about a request: the method and the path,
    /// never the query or a header (a token or a hint may sit in either).
    fn request_summary(&self, session: &Session, _ctx: &RequestCtx) -> String {
        let header = session.req_header();
        format!("{} {}", header.method, audit::loggable_path(header.raw_path()))
    }

    async fn logging(&self, session: &mut Session, _e: Option<&Error>, ctx: &mut RequestCtx) {
        let Some(status) = session.response_written().map(|r| r.status) else {
            return;
        };
        if let Some(span) = &ctx.span {
            trace::status(span, status.as_u16());
        }
        if let (Some(started), Some(method)) = (ctx.started, ctx.method.as_deref()) {
            let label = ctx.label.as_deref().unwrap_or("-");
            self.edge.record_duration(label, method, status, started.elapsed());
        }
        if let Some(plan) = ctx.plan.as_ref()
            && !ctx.counted
        {
            self.edge.record_response(plan, status);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn chunked_is_the_final_coding() {
        assert!(is_chunked(&headers(&[("transfer-encoding", "chunked")])));
        assert!(is_chunked(&headers(&[("transfer-encoding", "gzip, Chunked")])));
        assert!(!is_chunked(&headers(&[("transfer-encoding", "chunked, gzip")])));
        assert!(!is_chunked(&headers(&[])));
    }

    #[test]
    fn one_content_length_or_none() {
        assert_eq!(content_length(&headers(&[("content-length", "12")])), Some(12));
        assert_eq!(
            content_length(&headers(&[("content-length", "1"), ("content-length", "1")])),
            None
        );
        assert_eq!(content_length(&headers(&[("content-length", "x")])), None);
        assert_eq!(content_length(&headers(&[])), None);
    }

    #[test]
    fn early_refusals_are_classified() {
        assert_eq!(early_refusal(None), EarlyRefusal::Connect);
        // Pingora's message for a head over MAX_HEADER_SIZE (pingora-core v1/server.rs).
        let over_cap = Error::explain(
            ErrorType::InvalidHTTPHeader,
            format!("Request header larger than {}", 65_536),
        );
        assert_eq!(early_refusal(Some(&over_cap)), EarlyRefusal::HeadTooLarge);
        let mismatch = Error::explain(
            ErrorType::InvalidHTTPHeader,
            "Host header differs from request-target authority",
        );
        assert_eq!(early_refusal(Some(&mismatch)), EarlyRefusal::InvalidHead);
        assert_eq!(
            early_refusal(Some(&Error::new(ErrorType::InvalidHTTPHeader))),
            EarlyRefusal::InvalidHead
        );
    }

    #[test]
    fn transport_errors_map_to_failures() {
        let up = |t| upstream_failure(&Error::new_up(t));
        assert_eq!(up(ErrorType::ConnectTimedout), Some(Failure::ConnectTimeout));
        assert_eq!(up(ErrorType::ConnectRefused), Some(Failure::ConnectRefused));
        assert_eq!(up(ErrorType::ReadTimedout), Some(Failure::ReadTimeout));
        assert_eq!(up(ErrorType::WriteTimedout), Some(Failure::WriteTimeout));
        assert_eq!(up(ErrorType::ConnectionClosed), Some(Failure::Reset));
        assert_eq!(up(ErrorType::InvalidHTTPHeader), Some(Failure::Reset));
        assert_eq!(upstream_failure(&Error::new_down(ErrorType::ReadTimedout)), None);
    }

    #[tokio::test]
    async fn upstream_is_resolved_again_after_the_ttl() {
        let resolver = Resolver::default();
        let cached: SocketAddr = "127.0.0.1:9".parse().unwrap();
        resolver
            .cache
            .lock()
            .unwrap()
            .insert("localhost:80".to_owned(), (cached, Instant::now()));
        assert_eq!(
            resolver
                .resolve("localhost:80", Duration::from_secs(2), Duration::from_secs(10))
                .await,
            Some(cached)
        );
        resolver.cache.lock().unwrap().get_mut("localhost:80").unwrap().1 = Instant::now() - Duration::from_secs(2);
        assert_eq!(
            resolver
                .resolve("localhost:80", Duration::from_secs(2), Duration::from_secs(1))
                .await
                .unwrap()
                .port(),
            80
        );
    }

    #[tokio::test]
    async fn ttl_zero_resolves_every_connection() {
        let resolver = Resolver::default();
        resolver.cache.lock().unwrap().insert(
            "localhost:80".to_owned(),
            ("127.0.0.1:9".parse().unwrap(), Instant::now()),
        );
        assert_eq!(
            resolver
                .resolve("localhost:80", Duration::from_secs(2), Duration::ZERO)
                .await
                .unwrap()
                .port(),
            80
        );
    }
}
