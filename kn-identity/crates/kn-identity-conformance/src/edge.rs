//! The test edge (test only): TLS in front of the process's own listener, standing in for slice
//! p1/10's edge on the tenant issuer routes.
//!
//! The issuer base is the edge's origin with no path, so every request path is
//! `/{slug}/…`, kn-identity's own route shape. For each request the edge:
//!
//! 1. resolves the first path segment to a tenant through core's `GET /internal/tenants` (with
//!    the process's internal token), caching what it found; an unknown slug answers `404`;
//! 2. drops the hop-by-hop headers, `Host` and any `Kn-Assertion` the caller sent;
//! 3. signs a `Kn-Assertion` for kn-identity (`aud` [`kn_identity::AUDIENCE`], the tenant, no
//!    subject, the method and the exact path and query it forwards) with the per-process
//!    [`TestSigner`];
//! 4. forwards the request to the process's listener and answers its response as is (no redirect
//!    is followed).
//!
//! Every remote call has a timeout: the TLS handshake, the request head, core's tenant list and
//! the forwarded request.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use kn_config::Secret;
use kn_identity::core_client::{CoreApi as _, HttpCore};
use kn_service::assertion::HEADER as ASSERTION;
use kn_service::assertion::testing::TestSigner;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::PemObject as _;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use url::Url;
use uuid::Uuid;

/// The TLS handshake's limit.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The request head's limit.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// Core's tenant list's limit.
pub const CORE_TIMEOUT: Duration = Duration::from_secs(5);
/// The forwarded request's limit.
pub const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(30);
/// The largest request body the edge forwards.
pub const MAX_BODY_BYTES: usize = 1 << 20;

/// Headers that describe one connection, never forwarded (RFC 9110 §7.6.1), plus `Host`,
/// `Content-Length` (set again for the forwarded body) and `Kn-Assertion` (only the edge signs
/// one).
const DROPPED: [&str; 12] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    ASSERTION,
];

/// The test edge.
pub struct Edge {
    signer: TestSigner,
    upstream: Url,
    client: reqwest::Client,
    core: HttpCore,
    tenants: Mutex<HashMap<String, Uuid>>,
}

impl std::fmt::Debug for Edge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Edge")
            .field("upstream", &self.upstream.as_str())
            .finish_non_exhaustive()
    }
}

impl Edge {
    /// An edge signing with `signer` in front of `upstream` (the process's listener, where core
    /// answers `/internal/tenants` to `internal_token`).
    pub fn new(signer: TestSigner, upstream: Url, internal_token: Secret<String>) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(UPSTREAM_TIMEOUT)
            .build()
            .map_err(|e| chain(&e))?;
        let core = HttpCore::new(upstream.clone(), internal_token, CORE_TIMEOUT)?;
        Ok(Self {
            signer,
            upstream,
            client,
            core,
            tenants: Mutex::new(HashMap::new()),
        })
    }

    /// The tenant of `slug`: from the cache, else from core's list (which refills the cache).
    async fn tenant(&self, slug: &str) -> Option<Uuid> {
        let cached = self
            .tenants
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(slug)
            .copied();
        if cached.is_some() {
            return cached;
        }
        let list = match self.core.tenants().await {
            Ok(list) => list,
            Err(error) => {
                tracing::warn!(%error, "test edge: core's tenant list failed");
                return None;
            }
        };
        let mut tenants = self.tenants.lock().unwrap_or_else(PoisonError::into_inner);
        tenants.clear();
        tenants.extend(list.into_iter().map(|t| (t.slug, t.id)));
        tenants.get(slug).copied()
    }

    /// Answers one request (see the module documentation).
    pub async fn handle(&self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        let (parts, body) = request.into_parts();
        let Some(slug) = slug_of(parts.uri.path()) else {
            return status(StatusCode::NOT_FOUND);
        };
        let Some(tenant) = self.tenant(slug).await else {
            return status(StatusCode::NOT_FOUND);
        };
        let target = parts.uri.path_and_query().map_or("/", |p| p.as_str());
        let Some(url) = upstream_url(&self.upstream, target) else {
            return status(StatusCode::BAD_REQUEST);
        };
        let body = match Limited::new(body, MAX_BODY_BYTES).collect().await {
            Ok(collected) => collected.to_bytes(),
            Err(_) => return status(StatusCode::PAYLOAD_TOO_LARGE),
        };
        // `htu` is what the upstream receives: the URL as reqwest sends it.
        let htu = match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_owned(),
        };
        let assertion = self
            .signer
            .for_request(kn_identity::AUDIENCE, tenant, None, parts.method.as_str(), &htu);
        let mut headers = forwarded(&parts.headers);
        match HeaderValue::from_str(&assertion) {
            Ok(value) => headers.insert(HeaderName::from_static(ASSERTION), value),
            Err(_) => return status(StatusCode::INTERNAL_SERVER_ERROR),
        };
        let response = match self
            .client
            .request(parts.method, url)
            .headers(headers)
            .body(body)
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(%error, "test edge: the upstream failed");
                return status(StatusCode::BAD_GATEWAY);
            }
        };
        let code = response.status();
        let headers = forwarded(response.headers());
        let body = match response.bytes().await {
            Ok(body) => body,
            Err(error) => {
                tracing::warn!(%error, "test edge: the upstream body failed");
                return status(StatusCode::BAD_GATEWAY);
            }
        };
        let mut answer = Response::new(Full::new(body));
        *answer.status_mut() = code;
        *answer.headers_mut() = headers;
        answer
    }
}

/// `error` and each of its sources, joined.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(next) = source {
        text = format!("{text}: {next}");
        source = next.source();
    }
    text
}

/// The first path segment, the tenant slug.
pub fn slug_of(path: &str) -> Option<&str> {
    path.strip_prefix('/')?.split('/').next().filter(|s| !s.is_empty())
}

/// `target` (a path and query) on `upstream`'s origin.
pub fn upstream_url(upstream: &Url, target: &str) -> Option<Url> {
    if !target.starts_with('/') {
        return None;
    }
    Url::parse(&format!("{}{target}", upstream.origin().ascii_serialization())).ok()
}

/// `headers` without the [`DROPPED`] ones.
pub fn forwarded(headers: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::with_capacity(headers.len());
    for (name, value) in headers {
        if !DROPPED.contains(&name.as_str()) {
            out.append(name.clone(), value.clone());
        }
    }
    out
}

fn status(code: StatusCode) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = code;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The TLS config of the PEM certificate chain `cert` and private key `key` (HTTP/1.1 only).
pub fn tls_config(cert: &Path, key: &Path) -> Result<Arc<ServerConfig>, String> {
    let chain = CertificateDer::pem_file_iter(cert)
        .and_then(|certs| certs.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("{}: {e}", cert.display()))?;
    if chain.is_empty() {
        return Err(format!("{}: no certificate", cert.display()));
    }
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("{}: {e}", key.display()))?;
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|e| e.to_string())?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Binds the edge's listener on every interface, from synchronous code inside the runtime.
pub fn bind(port: u16) -> std::io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port)))?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

/// Serves `edge` over TLS on `listener` until the runtime ends.
pub async fn run(edge: Arc<Edge>, tls: Arc<ServerConfig>, listener: TcpListener) {
    let acceptor = TlsAcceptor::from(tls);
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                tracing::warn!(%error, "test edge: accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let acceptor = acceptor.clone();
        let edge = edge.clone();
        tokio::spawn(async move {
            let Ok(Ok(stream)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await else {
                return;
            };
            let service = service_fn(move |request| {
                let edge = edge.clone();
                async move { Ok::<_, Infallible>(edge.handle(request).await) }
            });
            if let Err(error) = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT)
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                tracing::debug!(%error, "test edge: connection ended");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use axum::Router;
    use axum::extract::Request as AxumRequest;
    use axum::response::IntoResponse as _;
    use axum::routing::{any, get};
    use kn_service::assertion::Verifier;

    use super::*;

    const TENANT: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_00aa);
    const TOKEN: &str = "test-internal-token-0123456789abcdef";

    #[test]
    fn slug_is_the_first_segment() {
        assert_eq!(slug_of("/acme/oauth2/authorize"), Some("acme"));
        assert_eq!(slug_of("/acme"), Some("acme"));
        assert_eq!(slug_of("/"), None);
        assert_eq!(slug_of("//x"), None);
        assert_eq!(slug_of("acme"), None);
    }

    #[test]
    fn forwarded_headers_drop_hop_by_hop_host_and_any_assertion() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("host", "op.example.test"),
            ("connection", "keep-alive"),
            ("transfer-encoding", "chunked"),
            ("content-length", "3"),
            ("kn-assertion", "forged"),
            ("cookie", "a=1"),
            ("authorization", "Basic x"),
        ] {
            headers.append(HeaderName::from_static(name), HeaderValue::from_static(value));
        }
        headers.append(header::SET_COOKIE, HeaderValue::from_static("b=1"));
        headers.append(header::SET_COOKIE, HeaderValue::from_static("c=1"));
        let out = forwarded(&headers);
        let names: Vec<&str> = out.keys().map(HeaderName::as_str).collect();
        assert_eq!(names, ["cookie", "authorization", "set-cookie"]);
        assert_eq!(out.get_all(header::SET_COOKIE).iter().count(), 2);
    }

    #[test]
    fn upstream_url_keeps_the_target_on_the_upstream_origin() {
        let upstream = Url::parse("http://127.0.0.1:8080/").unwrap();
        assert_eq!(
            upstream_url(&upstream, "/acme/login?auth_request=x").unwrap().as_str(),
            "http://127.0.0.1:8080/acme/login?auth_request=x"
        );
        assert!(upstream_url(&upstream, "http://evil.example/x").is_none());
        assert!(upstream_url(&upstream, "@evil.example/x").is_none());
    }

    async fn serve(router: Router) -> Url {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Url::parse(&format!("http://{address}/")).unwrap()
    }

    fn tenants() -> serde_json::Value {
        serde_json::json!({ "tenants": [{
            "id": TENANT, "slug": "acme", "name": "Tenant acme", "status": "ACTIVE",
            "statusChangedAt": "2026-11-01T00:00:00Z"
        }]})
    }

    /// The upstream verifies each assertion as kn-identity does and echoes what it saw.
    fn upstream(verifier: Arc<Verifier>) -> Router {
        Router::new()
            .route(
                "/internal/tenants",
                get(|request: AxumRequest| async move {
                    let bearer = format!("Bearer {TOKEN}");
                    if request
                        .headers()
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        == Some(&bearer)
                    {
                        axum::Json(tenants()).into_response()
                    } else {
                        StatusCode::UNAUTHORIZED.into_response()
                    }
                }),
            )
            .fallback(any(move |request: AxumRequest| {
                let verifier = verifier.clone();
                async move {
                    let (parts, body) = request.into_parts();
                    let body = axum::body::to_bytes(body, 1 << 16).await.unwrap();
                    match verifier.verify(&parts.headers, &parts.method, &parts.uri) {
                        Ok(assertion) => {
                            let echo = serde_json::json!({
                                "tenant": assertion.tenant,
                                "subject": assertion.subject,
                                "path": parts.uri.path_and_query().map(|p| p.as_str()),
                                "body": String::from_utf8_lossy(&body),
                                "host": parts.headers.get(header::HOST).and_then(|v| v.to_str().ok()),
                            });
                            (
                                StatusCode::FOUND,
                                [(header::LOCATION, "https://client.example.test/cb")],
                                axum::Json(echo),
                            )
                                .into_response()
                        }
                        Err(error) => (StatusCode::UNAUTHORIZED, error.to_string()).into_response(),
                    }
                }
            }))
    }

    async fn body_json(response: Response<Full<Bytes>>) -> serde_json::Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// The edge's assertion passes kn-identity's verifier, for the exact path and query it
    /// forwards; a forged assertion is replaced; redirects come back unfollowed.
    #[tokio::test]
    async fn edge_signs_what_identitys_verifier_accepts() {
        let signer = TestSigner::new();
        let verifier = Arc::new(Verifier::new(signer.keys(), kn_identity::AUDIENCE));
        let upstream = serve(upstream(verifier)).await;
        let edge: &'static Edge = Box::leak(Box::new(
            Edge::new(signer, upstream, Secret::new(TOKEN.to_owned())).unwrap(),
        ));
        for (method, uri, body) in [
            ("GET", "/acme/.well-known/openid-configuration", ""),
            ("GET", "/acme/oauth2/authorize?scope=openid%20email&state=a|b&x=%2F", ""),
            ("POST", "/acme/oauth2/token", "grant_type=authorization_code&code=c"),
        ] {
            let response = request_on(edge, method, uri, body).await;
            assert_eq!(response.status(), StatusCode::FOUND, "{method} {uri}");
            assert_eq!(
                response.headers().get(header::LOCATION).unwrap(),
                "https://client.example.test/cb"
            );
            let echo = body_json(response).await;
            assert_eq!(echo["tenant"], serde_json::json!(TENANT), "{echo}");
            assert_eq!(echo["subject"], serde_json::Value::Null, "{echo}");
            assert_eq!(echo["body"], body, "{echo}");
            assert_ne!(echo["host"], "op.example.test", "Host is not forwarded: {echo}");
        }
        let unknown = request_on(edge, "GET", "/nobody/.well-known/openid-configuration", "").await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        let root = request_on(edge, "GET", "/", "").await;
        assert_eq!(root.status(), StatusCode::NOT_FOUND);
    }

    async fn request_on(edge: &'static Edge, method: &str, uri: &str, body: &'static str) -> Response<Full<Bytes>> {
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let service = service_fn(move |request| async move { Ok::<_, Infallible>(edge.handle(request).await) });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(server), service)
                .await;
        });
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(client))
            .await
            .unwrap();
        tokio::spawn(connection);
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "op.example.test")
            .header("kn-assertion", "forged")
            .body(Full::new(Bytes::from_static(body.as_bytes())))
            .unwrap();
        let response = sender.send_request(request).await.unwrap();
        let (parts, body) = response.into_parts();
        Response::from_parts(parts, Full::new(body.collect().await.unwrap().to_bytes()))
    }
}
