//! The router and the forwarding handler.
//!
//! The router has one route of its own, `GET /healthz` (the compose healthcheck); every other
//! request goes through [`Edge::handle`]: route, resolve the tenant, authenticate, strip, sign,
//! forward, and pass the answer back without following a redirect.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode, Version, header};
use http_body_util::Full;
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::assertion::{self, Signer};
use crate::bearer::{self, Expected};
use crate::config::{Config, Issuer, UpstreamBase};
use crate::errors;
use crate::jwks::{Jwks, KeyLookup};
use crate::route::{Caller, Forward, Route, Target, route};
use crate::strip::{strip_request, strip_response};
use crate::tenants::{Resolution, Tenants};
use crate::upstream::{self, CallError, Client};

/// The largest request body the edge forwards (slice 10's `edge.request.max-body-bytes`
/// default).
pub const MAX_REQUEST_BYTES: usize = 10 * 1024 * 1024;

/// The health route.
pub const HEALTH_PATH: &str = "/healthz";

/// The edge's state.
pub struct Edge {
    issuer: Issuer,
    core: UpstreamBase,
    identity: UpstreamBase,
    signer: Signer,
    tenants: Tenants,
    jwks: Jwks,
    client: Client,
    timeout: Duration,
}

/// A refused or failed credential.
enum Denied {
    Missing,
    WrongScheme,
    Invalid(&'static str),
    Unavailable,
}

impl Edge {
    /// The edge for `config`.
    pub fn new(config: Config) -> Self {
        let client = upstream::client(config.upstream_timeout);
        let tenants = Tenants::new(
            client.clone(),
            config.core.clone(),
            config.internal_token.clone(),
            config.upstream_timeout,
            config.issuer.first_segment(),
        );
        let jwks = Jwks::new(
            client.clone(),
            config.identity.clone(),
            config.internal_token.clone(),
            config.upstream_timeout,
        );
        Self {
            issuer: config.issuer,
            core: config.core,
            identity: config.identity,
            signer: Signer::new(config.signing_key),
            tenants,
            jwks,
            client,
            timeout: config.upstream_timeout,
        }
    }

    /// The assertion signer (its `kid` and public key are logged at start).
    pub fn signer(&self) -> &Signer {
        &self.signer
    }

    /// Handles one request from `peer`.
    pub async fn handle(&self, peer: SocketAddr, request: Request) -> Response {
        let arrived = Instant::now();
        let method = request.method().clone();
        if matches!(method, Method::TRACE | Method::CONNECT) {
            return errors::method_not_allowed(&method);
        }
        let Route::Forward(forward) = route(&method, request.uri(), self.issuer.path()) else {
            return errors::not_found(&method, request.uri().path());
        };
        let tenant = match self.tenants.resolve(&forward.slug, arrived).await {
            Resolution::Routable(id) => id,
            Resolution::NotFound => return errors::tenant_not_found(&forward.slug),
            Resolution::Unavailable => return errors::unavailable(),
        };
        let subject = match self.caller(&forward, tenant, request.headers(), arrived).await {
            Ok(subject) => subject,
            Err(Denied::Missing) => return errors::missing_authorization(),
            Err(Denied::WrongScheme) => return errors::wrong_scheme(),
            Err(Denied::Invalid(reason)) => {
                tracing::warn!(target: "security", reason, slug = %forward.slug, "auth.refused");
                return errors::invalid_token();
            }
            Err(Denied::Unavailable) => return errors::unavailable(),
        };
        self.forward(peer, request, &forward, tenant, subject).await
    }

    /// The verified caller: `None` for a public route or a core request without
    /// `Authorization`.
    async fn caller(
        &self,
        forward: &Forward,
        tenant: Uuid,
        headers: &HeaderMap,
        arrived: Instant,
    ) -> Result<Option<Uuid>, Denied> {
        if forward.caller == Caller::Public {
            return Ok(None);
        }
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let value = match (values.next(), values.next()) {
            (None, _) if forward.caller == Caller::Required => return Err(Denied::Missing),
            (None, _) => return Ok(None),
            (Some(value), None) => value,
            (Some(_), Some(_)) => return Err(Denied::Invalid("more than one Authorization header")),
        };
        let value = value.to_str().map_err(|_| Denied::WrongScheme)?;
        let (scheme, token) = value.split_once(' ').ok_or(Denied::WrongScheme)?;
        if !scheme.eq_ignore_ascii_case("bearer") {
            return Err(Denied::WrongScheme);
        }
        let token = token.trim();
        let parsed = bearer::parse(token).map_err(|refusal| Denied::Invalid(refusal.0))?;
        let key = match self.jwks.key(&parsed.kid, arrived).await {
            KeyLookup::Found(key) => key,
            KeyLookup::Unknown => return Err(Denied::Invalid("unknown kid")),
            KeyLookup::Unavailable => return Err(Denied::Unavailable),
        };
        let issuer = self.issuer.tenant_issuer(&forward.slug);
        let audience = self.issuer.api_audience(&forward.slug);
        let expected = Expected {
            issuer: &issuer,
            audience: &audience,
            tenant,
            now: unix_now(),
        };
        bearer::check(&parsed, &key, &expected)
            .map(Some)
            .map_err(|refusal| Denied::Invalid(refusal.0))
    }

    async fn forward(
        &self,
        peer: SocketAddr,
        request: Request,
        forward: &Forward,
        tenant: Uuid,
        subject: Option<Uuid>,
    ) -> Response {
        let (parts, body) = request.into_parts();
        let Ok(body) = axum::body::to_bytes(body, MAX_REQUEST_BYTES).await else {
            return errors::payload_too_large(MAX_REQUEST_BYTES);
        };
        let mut headers = parts.headers;
        let client_host = headers.get(header::HOST).cloned();
        strip_request(&mut headers);
        let base = match forward.target {
            Target::Identity => &self.identity,
            Target::Core => {
                // Core authenticates by the assertion only; the identity cookies stay at the
                // edge (spec p1/10 C7, spec p1/09a Q18).
                headers.remove(header::AUTHORIZATION);
                headers.remove(header::COOKIE);
                &self.core
            }
        };
        let token = self.signer.sign(
            forward.target.audience(),
            tenant,
            subject,
            parts.method.as_str(),
            &forward.path_and_query,
            unix_now(),
        );
        let set = |headers: &mut HeaderMap, name: &'static str, value: String| {
            if let Ok(value) = HeaderValue::from_str(&value) {
                headers.insert(name, value);
            }
        };
        set(&mut headers, assertion::HEADER, token);
        set(&mut headers, "x-request-id", Uuid::now_v7().to_string());
        set(&mut headers, "x-forwarded-for", peer.ip().to_string());
        set(&mut headers, "x-forwarded-proto", self.issuer.scheme().to_owned());
        if let Some(host) = client_host {
            headers.insert("x-forwarded-host", host);
        }
        let Ok(uri) = base.uri(&forward.path_and_query) else {
            return errors::not_found(&parts.method, &forward.path_and_query);
        };
        let mut upstream_request = http::Request::new(Full::new(body));
        *upstream_request.method_mut() = parts.method;
        *upstream_request.uri_mut() = uri;
        *upstream_request.version_mut() = Version::HTTP_11;
        *upstream_request.headers_mut() = headers;

        match upstream::send(&self.client, upstream_request, self.timeout).await {
            Ok(answer) if answer.head.status == StatusCode::SWITCHING_PROTOCOLS => {
                tracing::warn!(target = forward.target.audience(), "upstream answered 101; refused");
                errors::upstream_unavailable()
            }
            Ok(answer) => {
                let mut response = Response::new(Body::from(answer.body));
                *response.status_mut() = answer.head.status;
                *response.headers_mut() = answer.head.headers;
                strip_response(response.headers_mut());
                response
            }
            Err(CallError::Timeout) => {
                tracing::warn!(target = forward.target.audience(), "upstream timed out");
                errors::upstream_timeout()
            }
            Err(CallError::Failed(reason)) => {
                tracing::warn!(target = forward.target.audience(), %reason, "upstream failed");
                errors::upstream_unavailable()
            }
        }
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The router: `GET /healthz`, then every other request through [`Edge::handle`].
pub fn router(edge: Arc<Edge>) -> Router {
    Router::new()
        .route(HEALTH_PATH, get(health))
        .fallback(proxy)
        .with_state(edge)
}

async fn health() -> Response {
    (StatusCode::OK, Bytes::from_static(b"ok")).into_response()
}

async fn proxy(
    State(edge): State<Arc<Edge>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    // The path only: a query may carry a code or a claim token.
    let path = request.uri().path().to_owned();
    let response = edge.handle(peer, request).await;
    tracing::info!(
        %method,
        %path,
        status = response.status().as_u16(),
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "request"
    );
    response
}

/// Serves `edge` on `listener` until `shutdown` completes.
pub async fn serve(
    listener: TcpListener,
    edge: Arc<Edge>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(
        listener,
        router(edge).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
}
