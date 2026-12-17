//! Test helpers: fakes of core, kn-identity's keys and the settings layers, an access-token
//! issuer with a key generated at test time, the edge builder, stub servers and log capture.
//! Every value is obviously fake (`acme`, `*.example.test`); every key is generated per run.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::new_without_default,
    dead_code,
    missing_docs
)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair as RsaKeyPair, KeySize};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, RSA_PKCS1_SHA256};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use http::{HeaderMap, HeaderName, HeaderValue, Version};
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantId;
use kn_rate::wire::{Admission, Context, ContextCreate, Decision, DecisionKind, LimitingKey, Phase, Verdict};
use kn_routes::Route;
use kn_settings::{
    Definition, LayerSource, Layers, PlatformValue, Registry, Scope, Settings, SettingsError, TenantLayer,
    TenantSnapshot, TenantValue, Tier, View,
};
use serde_json::{Value, json};
use tracing::instrument::WithSubscriber as _;
use uuid::Uuid;

use crate::audit::reporter::{AuditReport, ReportError};
use crate::authz::PolicyDoc;
use crate::bootstrap::{IssuerBase, ProxyProtocol, PublicScheme, UpstreamUrl, Upstreams};
use crate::clients::{CallError, CoreApi, KeySource, RateError};
use crate::guest::{self, GuestDebit, GuestLedger, LedgerAnswer};
use crate::hosts::{CustomHost, CustomHostPage};
use crate::pat::{LastUsed, PatDoc};
use crate::pipeline::{Edge, EdgeOptions, RequestHead};
use crate::principal::{Assignment, Principal};
use crate::settings::{self, Values};
use crate::tenant::TenantDoc;
use crate::tls::{CertificateDoc, ChallengeDoc};
use crate::usage::UsageReport;

/// A fake `KN_INTERNAL_TOKEN`.
pub const INTERNAL_TOKEN: &str = "test-internal-token-0123456789abcdef";

/// The seeded platform route policies.
pub const SEEDED_POLICIES: &str = include_str!("../package/route-policies.cedar");

/// The default `Host` of [`head`].
pub const APP_HOST: &str = "app.example.test";
/// A custom host of `acme` in the edge tests (kn-dev spec p9/10).
pub const CUSTOM_HOST: &str = "portal.example.test";

/// A PEM block of `der`.
pub fn pem(label: &str, der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----", lines.join("\n"))
}

/// A fresh P-256 PKCS#8 PEM private key.
pub fn signing_key_pem() -> String {
    let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).unwrap();
    pem("PRIVATE KEY", doc.as_ref())
}

/// What a log capture collected.
#[derive(Clone, Default)]
pub struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl LogBuffer {
    fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync + 'static {
        let writer = self.clone();
        tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::TRACE)
            .finish()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// Captures what this thread logs until the guard drops: on a `current_thread` runtime, that
/// covers every spawned task.
pub fn capture_logs_guard() -> (LogBuffer, tracing::subscriber::DefaultGuard) {
    let buffer = LogBuffer::default();
    let guard = tracing::subscriber::set_default(buffer.subscriber());
    (buffer, guard)
}

/// Runs `f` and returns what it logged.
pub fn capture_logs(f: impl FnOnce()) -> String {
    let buffer = LogBuffer::default();
    tracing::subscriber::with_default(buffer.subscriber(), f);
    buffer.text()
}

/// Awaits `future` and returns its output and what it logged.
pub async fn capture_logs_async<F: Future>(future: F) -> (F::Output, String) {
    let buffer = LogBuffer::default();
    let output = future.with_subscriber(buffer.subscriber()).await;
    (output, buffer.text())
}

/// A stub HTTP server on loopback; stopped on drop.
pub struct TestServer {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    /// Its address as an upstream URL.
    pub fn upstream(&self) -> UpstreamUrl {
        UpstreamUrl::parse(&format!("http://{}", self.addr)).unwrap()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Serves `app` on a loopback port.
pub async fn serve(app: axum::Router) -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    TestServer { addr, task }
}

/// A loopback listener that accepts connections and never answers.
pub async fn silent_listener() -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    TestServer { addr, task }
}

/// The edge's compiled definitions and the two foreign keys the rate policies read, which core's
/// registry serves beside them.
fn served_definitions() -> Vec<Definition> {
    let login: Definition = serde_json::from_value(json!({
        "key": "identity.rate-limit.login-page-per-minute", "label": "login", "category": "security",
        "schema": {"type": ["integer", "null"], "minimum": 1, "maximum": 1_000_000}, "default": null,
        "allowedScopes": ["platform"], "exposure": "platform", "owner": "kn-identity"
    }))
    .unwrap();
    let per_day: Definition = serde_json::from_value(json!({
        "key": "quota.api-calls-per-day", "label": "calls", "category": "quota",
        "schema": {"type": ["integer", "null"], "minimum": 0}, "default": null,
        "allowedScopes": ["platform", "tier", "tenant"], "exposure": "admin", "owner": "core"
    }))
    .unwrap();
    let default_tier: Definition = serde_json::from_value(json!({
        "key": "tenancy.default-tier", "label": "tier", "category": "tenancy",
        "schema": {"type": "string"}, "default": "PROFESSIONAL",
        "allowedScopes": ["platform"], "exposure": "platform", "owner": "core"
    }))
    .unwrap();
    let public_base_url: Definition = serde_json::from_value(json!({
        "key": settings::PUBLIC_BASE_URL, "label": "base", "category": "platform",
        "schema": {"type": "string", "maxLength": 2048, "pattern": "^$|^https?://[^\\s/?#@]+(/[^\\s?#]*)?$"},
        "default": "", "allowedScopes": ["platform"], "exposure": "platform", "guard": true, "owner": "core"
    }))
    .unwrap();
    settings::definitions()
        .into_iter()
        .chain([login, per_day, default_tier, public_base_url])
        .collect()
}

/// kn-core's three guest budget definitions.
fn guest_definitions() -> [Definition; 3] {
    let record = |key: &str, schema: Value, default: Value| {
        json!({"key": key, "label": key, "category": "quota", "schema": schema, "default": default,
            "allowedScopes": ["platform", "tenant"], "exposure": "admin", "protected": true,
            "owner": "core"})
    };
    let daily = json!({"type": ["integer", "null"], "minimum": 0});
    [
        record(guest::CALLS_PER_DAY, daily.clone(), Value::Null),
        record(guest::RECORDS_PER_DAY, daily, Value::Null),
        record(
            guest::MAX_CONCURRENT,
            json!({"type": "integer", "minimum": 1, "maximum": 1024}),
            json!(4),
        ),
    ]
    .map(|record| serde_json::from_value::<Definition>(record).unwrap())
}

/// Platform values with the guest budgets defined and nothing set.
pub fn guest_default_values() -> Values {
    let registry = Registry::from_layers(Layers {
        definitions: served_definitions().into_iter().chain(guest_definitions()).collect(),
        tiers: Vec::new(),
        values: Vec::new(),
        tenant: None,
    });
    Values::of_view(View::new(Arc::new(registry), None))
}

fn registry_with(values: &[(&str, Value)]) -> Registry {
    Registry::from_layers(Layers {
        definitions: served_definitions(),
        tiers: Vec::new(),
        values: values
            .iter()
            .map(|(key, value)| PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: (*key).to_owned(),
                value: value.clone(),
            })
            .collect(),
        tenant: None,
    })
}

/// Platform values with `values` set over the compiled definitions.
pub fn values_with(values: &[(&str, Value)]) -> Values {
    Values::of_view(View::new(Arc::new(registry_with(values)), None))
}

/// A tenant's values: `platform` at the platform scope, `tenant` at the tenant scope.
pub fn tenant_values_with(platform: &[(&str, Value)], tenant: &[(&str, Value)]) -> Values {
    let id = Uuid::now_v7();
    let snapshot = TenantSnapshot::new(
        TenantId::from_uuid(id).unwrap(),
        TenantLayer {
            tenant_id: id,
            edition: None,
            values: tenant
                .iter()
                .map(|(key, value)| TenantValue {
                    scope: Scope::Tenant,
                    profile_id: None,
                    org_node_id: None,
                    key: (*key).to_owned(),
                    value: value.clone(),
                })
                .collect(),
        },
    );
    Values::of_view(View::new(Arc::new(registry_with(platform)), Some(Arc::new(snapshot))))
}

/// A core-like route: tenant, root base, `required`, `API_ACCESS`.
pub fn route(id: &str, path: &str) -> Route {
    serde_json::from_value(json!({
        "id": id, "owner": "core", "base": "root", "tenant": true, "path": path,
        "target": {"service": "kn-core"}, "auth": "required", "permission": "API_ACCESS"
    }))
    .unwrap()
}

/// Upstream addresses on loopback (never connected to by the core crate's tests).
pub fn upstreams() -> Upstreams {
    let url = |port: u16| Some(UpstreamUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap());
    Upstreams {
        core: url(18080),
        notify: url(18084),
        identity: url(18081),
        identity_internal: url(18082),
        shell: url(18083),
        cli: url(18085),
    }
}

/// The route table of the Phase 1 services: the edge's own package routes, core's API routes,
/// kn-identity's issuer routes and the shell's.
pub fn route_feed(version: i64) -> Value {
    let package: Value = serde_json::from_str(include_str!("../package/routes.json")).unwrap();
    let mut routes: Vec<Value> = package["routes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let mut r = r.clone();
            r["owner"] = json!("kn-edge");
            r
        })
        .collect();
    routes.extend([
        json!({"id": "core.api", "owner": "core", "base": "root", "tenant": true, "path": "/api/**",
            "target": {"service": "kn-core"}, "auth": "required", "permission": "API_ACCESS"}),
        json!({"id": "core.api.admin", "owner": "core", "base": "root", "tenant": true,
            "path": "/api/admin/**", "target": {"service": "kn-core"}, "auth": "required",
            "permission": "API_ACCESS", "tags": ["admin"]}),
        json!({"id": "core.api.tenants", "owner": "core", "base": "root", "tenant": true,
            "path": "/api/tenants", "methods": ["GET", "HEAD"], "target": {"service": "kn-core"},
            "auth": "optional", "permission": "API_ACCESS"}),
        json!({"id": "core.api.tenants.one", "owner": "core", "base": "root", "tenant": true,
            "path": "/api/tenants/*", "methods": ["GET", "HEAD"], "target": {"service": "kn-core"},
            "auth": "optional", "permission": "API_ACCESS"}),
        json!({"id": "realtime.socket", "owner": "core", "base": "root", "tenant": true,
            "path": "/ws/realtime", "methods": ["GET"], "target": {"service": "kn-core"},
            "auth": "required", "permission": "API_ACCESS", "kind": "ws"}),
        json!({"id": "core.modules.routes", "owner": "core", "base": "root", "tenant": true,
            "path": "/modules/**", "target": {"handler": "module-routes"}, "auth": "public"}),
        json!({"id": "identity.tenant", "owner": "kn-identity", "base": "issuer", "tenant": true,
            "path": "/**", "target": {"service": "kn-identity"}, "auth": "public",
            "forwardCredentials": true, "cors": "upstream", "responseHeaders": "identity"}),
        // Kn-dev spec p9/10 R21: the issuer routes a custom host refreshes on.
        json!({"id": "identity.token", "owner": "kn-identity", "base": "issuer", "tenant": true,
            "path": "/oauth2/token", "methods": ["POST"], "target": {"service": "kn-identity"},
            "auth": "public", "forwardCredentials": true, "cors": "upstream",
            "responseHeaders": "identity", "customHosts": "refresh"}),
        json!({"id": "identity.revoke", "owner": "kn-identity", "base": "issuer", "tenant": true,
            "path": "/oauth2/revoke", "methods": ["POST"], "target": {"service": "kn-identity"},
            "auth": "public", "forwardCredentials": true, "cors": "upstream",
            "responseHeaders": "identity", "customHosts": "refresh"}),
        // Kn-dev spec p6/09 C2: the bulk job create names the creating credential.
        json!({"id": "core.bulk-jobs.create", "owner": "core", "base": "root", "tenant": true,
            "path": "/api/bulk-jobs", "methods": ["POST"], "target": {"service": "kn-core"},
            "auth": "required", "permission": "API_ACCESS", "tags": ["credential-source"]}),
        json!({"id": "core.api.me.tokens.mint", "owner": "core", "base": "root", "tenant": true,
            "path": "/api/me/tokens", "methods": ["POST"], "target": {"service": "kn-core"},
            "auth": "required", "permission": "API_ACCESS", "tags": ["credential-issuance"]}),
        json!({"id": "identity.claim-links", "owner": "kn-identity", "base": "issuer", "tenant": true,
            "path": "/claim-links", "methods": ["POST", "OPTIONS"], "target": {"service": "kn-identity"},
            "auth": "required", "cors": "upstream", "responseHeaders": "identity",
            "tags": ["credential-issuance"]}),
        // kn-dev spec p5/03 C11: an assertion route of kn-identity besides the public `/**`.
        json!({"id": "identity.email-verifications", "owner": "kn-identity", "base": "issuer",
            "tenant": true, "path": "/email-verifications", "methods": ["POST", "OPTIONS"],
            "target": {"service": "kn-identity"}, "auth": "required", "cors": "upstream",
            "responseHeaders": "identity"}),
        json!({"id": "shell.root", "owner": "kn-shell", "base": "root", "tenant": false, "path": "/",
            "methods": ["GET", "HEAD"], "target": {"service": "kn-shell"}, "auth": "public",
            "responseHeaders": "shell"}),
        json!({"id": "shell.assets", "owner": "kn-shell", "base": "root", "tenant": false,
            "path": "/ui/shell/**", "methods": ["GET", "HEAD"], "target": {"service": "kn-shell"},
            "auth": "public", "responseHeaders": "shell", "customHosts": "shared"}),
        json!({"id": "shell.pages", "owner": "kn-shell", "base": "root", "tenant": true, "path": "/**",
            "methods": ["GET", "HEAD"], "target": {"service": "kn-shell"}, "auth": "public",
            "responseHeaders": "shell"}),
    ]);
    json!({"version": version, "routes": routes})
}

/// The derived routes (kn-dev spec p4/06 C3) of module `acc-x`, as core serves them in a tenant
/// document's `moduleRoutes`: `plans` (`GET`, `API_ACCESS`), `checkout` (`POST`,
/// `ACC_X__CHECKOUT`, a 4096-byte body cap), `events` (`sse`), `live` (`ws`) and the `public`
/// `hook` (`POST /webhooks/stripe`).
pub fn module_routes() -> Value {
    let file = kn_routes::module::check_value(&json!({
        "formatVersion": 1,
        "routes": [
            {"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS"},
            {"key": "checkout", "path": "/checkout-sessions", "methods": ["POST"], "auth": "required",
             "permission": "ACC_X__CHECKOUT", "maxBodyBytes": 4096},
            {"key": "events", "path": "/events", "methods": ["GET"], "auth": "required",
             "permission": "API_ACCESS", "kind": "sse"},
            {"key": "live", "path": "/live", "methods": ["GET"], "auth": "required",
             "permission": "API_ACCESS", "kind": "ws"},
            {"key": "hook", "path": "/webhooks/stripe", "methods": ["POST"], "auth": "public"},
        ]
    }))
    .unwrap();
    serde_json::to_value(kn_routes::module::compile("acc-x", &file)).unwrap()
}

/// [`module_routes`] and two routes that act for their caller (kn-dev spec p5/01 C1): `act`
/// (`POST`, `http`) and `stream` (`GET`, `sse`).
pub fn acting_module_routes() -> Value {
    let file = kn_routes::module::check_value(&json!({
        "formatVersion": 1,
        "routes": [
            {"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS"},
            {"key": "events", "path": "/events", "methods": ["GET"], "auth": "required",
             "permission": "API_ACCESS", "kind": "sse"},
            {"key": "act", "path": "/act", "methods": ["POST"], "auth": "required",
             "permission": "API_ACCESS", "actsFor": "caller"},
            {"key": "stream", "path": "/stream", "methods": ["GET"], "auth": "required",
             "permission": "API_ACCESS", "kind": "sse", "actsFor": "caller"},
        ]
    }))
    .unwrap();
    serde_json::to_value(kn_routes::module::compile("acc-x", &file)).unwrap()
}

/// The public base URL of the resource tests (kn-dev spec p8/07 C2).
pub const PUBLIC_BASE: &str = "https://app.example.test";

/// The resource URI of [`resource_module_routes`]' `kn-mcp` route in `acme`.
pub const MCP_RESOURCE: &str = "https://app.example.test/acme/modules/kn-mcp";

/// [`acting_module_routes`] (module `acc-x`, whose acting routes are not resources) and module
/// `kn-mcp`'s one route as its package declares it (kn-dev spec p8/07 C18): `mcp`, `/`, `GET` and
/// `POST`, `sse`, acting for its caller, `KN_MCP__USE`, `oauthResource`.
pub fn resource_module_routes() -> Value {
    let file = kn_routes::module::check_value(&json!({
        "formatVersion": 1,
        "routes": [
            {"key": "mcp", "path": "/", "methods": ["GET", "POST"], "auth": "required",
             "permission": "KN_MCP__USE", "kind": "sse", "actsFor": "caller", "oauthResource": true,
             "requestHeaders": ["MCP-Protocol-Version"], "timeoutMs": 120_000, "maxBodyBytes": 1_048_576},
        ]
    }))
    .unwrap();
    let mut routes = acting_module_routes();
    let mcp = serde_json::to_value(kn_routes::module::compile("kn-mcp", &file)).unwrap();
    routes
        .as_array_mut()
        .unwrap()
        .extend(mcp.as_array().unwrap().iter().cloned());
    routes
}

/// An edge whose `acme` document holds [`resource_module_routes`], with
/// `platform.public-base-url` [`PUBLIC_BASE`] and the builder's user holding `KN_MCP__USE` too.
pub async fn resource_edge(builder: &EdgeBuilder) -> Edge {
    builder
        .core
        .set_module_routes(builder.tenant, Some(resource_module_routes()));
    builder
        .core
        .set_principal_permissions(builder.user, &["API_ACCESS", "KN_MCP__USE"]);
    builder
        .layers
        .set_platform_value(settings::PUBLIC_BASE_URL, json!(PUBLIC_BASE));
    builder.build_loaded().await
}

/// A connected app's resource token (kn-dev spec p8/07 C13) of the builder's user for
/// `resource`: `auth_method` `app`, `aud` `[resource]`, `scope` `[]`, a URL `client_id`;
/// `change` applies last.
pub fn resource_token_with(builder: &EdgeBuilder, resource: &str, change: impl FnOnce(&mut Value)) -> String {
    builder.token_with(|claims| {
        claims["auth_method"] = json!("app");
        claims["aud"] = json!([resource]);
        claims["scope"] = json!([]);
        claims["client_id"] = json!("https://client.example.test/agent.json");
        change(claims);
    })
}

/// Puts a live marker under `key` (`j.<jti>`, `pat.<sha256>` or `pid.<id>`) in `edge`'s
/// revocation view, as the follower applies one from `KN_REVOCATIONS`.
#[cfg(test)]
pub fn revoke(edge: &Edge, key: &str) {
    let now = kn_revocation::now_ms();
    let marker = serde_json::to_vec(&kn_revocation::Marker {
        revoked_at_ms: now,
        expires_at_ms: now + 600_000,
    })
    .unwrap();
    edge.revocations()
        .view()
        .apply(key, async_nats::jetstream::kv::Operation::Put, &marker, 1, now);
}

/// The exact Notify route contract from protocol source ea1b39d, appended to the ordinary feed.
pub fn notify_route_feed(version: i64) -> Value {
    let mut feed = route_feed(version);
    let package: Value = serde_json::from_str(include_str!("../fixtures/notify-routes.json")).unwrap();
    for route in package["routes"].as_array().unwrap() {
        let mut route = route.clone();
        route["owner"] = package["owner"].clone();
        feed["routes"].as_array_mut().unwrap().push(route);
    }
    feed
}

/// A request head from a loopback peer over HTTP/1.1; `Host` defaults to [`APP_HOST`].
pub fn head(method: &str, target: &str, headers: &[(&str, &str)]) -> RequestHead {
    let mut map = HeaderMap::new();
    if !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("host")) {
        map.insert(http::header::HOST, HeaderValue::from_static(APP_HOST));
    }
    for (name, value) in headers {
        map.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    let content_length = map
        .get(http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    RequestHead {
        method: method.to_owned(),
        target: target.as_bytes().to_vec(),
        version: Version::HTTP_11,
        headers: map,
        peer: "127.0.0.1:40000".parse().unwrap(),
        proxy_source: None,
        chunked: false,
        content_length,
        tls_sni: None,
    }
}

/// [`head`] with the builder's user's access token.
pub fn authorized(builder: &EdgeBuilder, method: &str, target: &str, extra: &[(&str, &str)]) -> RequestHead {
    let authorization = format!("Bearer {}", builder.token());
    let mut headers: Vec<(&str, &str)> = vec![("authorization", authorization.as_str())];
    headers.extend_from_slice(extra);
    head(method, target, &headers)
}

/// An access-token issuer with an RSA 2048 key generated at test time.
pub struct TestIssuer {
    key: RsaKeyPair,
    kid: String,
}

impl TestIssuer {
    pub fn new() -> Self {
        let key = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
        Self {
            key,
            kid: Uuid::now_v7().to_string(),
        }
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The public key as a JWKS.
    pub fn jwks(&self) -> Value {
        use aws_lc_rs::signature::KeyPair as _;
        let public = self.key.public_key();
        let n = public.modulus().big_endian_without_leading_zero();
        let e = public.exponent().big_endian_without_leading_zero();
        json!({"keys": [{
            "kty": "RSA", "use": "sig", "alg": "RS256", "kid": self.kid,
            "n": URL_SAFE_NO_PAD.encode(n), "e": URL_SAFE_NO_PAD.encode(e),
        }]})
    }

    /// kn-identity's access-token header.
    pub fn header(&self) -> Value {
        json!({"typ": "at+jwt", "alg": "RS256", "kid": self.kid})
    }

    /// An RS256 signature of `message`.
    pub fn sign_bytes(&self, message: &[u8]) -> Vec<u8> {
        let mut signature = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), message, &mut signature)
            .unwrap();
        signature
    }

    /// A compact JWS of `claims` under `header`, signed with this key whatever the header says.
    pub fn sign(&self, header: &Value, claims: &Value) -> String {
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self.sign_bytes(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}

struct CoreState {
    tenants: HashMap<Uuid, TenantDoc>,
    routes: Value,
    policies: PolicyDoc,
    tenant_policy_versions: HashMap<Uuid, u64>,
    tenant_policy_docs: HashMap<Uuid, crate::tenant_policies::TenantPolicyDoc>,
    /// Tenant → the `moduleRoutes` member of its generated document.
    module_routes: HashMap<Uuid, Value>,
    /// User → (the tenant core serves it under, the principal).
    principals: HashMap<Uuid, (Uuid, Principal)>,
    /// Assignment id → (its user, the assignment) (kn-dev spec p9/02).
    assignments: HashMap<Uuid, (Uuid, Assignment)>,
    /// User → its root assignment.
    root_assignments: HashMap<Uuid, Uuid>,
    /// Tenant → its installs' delegation profiles (kn-dev spec p5/01 C6), held by nobody: profile
    /// → its grants, compiled into the tenant document beside the principals' profiles.
    delegation_profiles: HashMap<Uuid, BTreeMap<Uuid, BTreeSet<String>>>,
    /// (tenant, sha256) → the token.
    pats: HashMap<(Uuid, String), PatDoc>,
    /// Every last-used batch core accepted.
    last_used: Vec<LastUsed>,
    /// Every usage batch core accepted.
    quota_usage: Vec<UsageReport>,
    audit_reports: Vec<AuditReport>,
    /// Host → its row of core's custom-host table (kn-dev spec p9/10).
    custom_hosts: BTreeMap<String, CustomHost>,
    /// Host → (generation, chain PEM, key PEM, notAfter) of its certificate.
    certificates: HashMap<String, (i64, String, String, Timestamp)>,
    /// Host → (generation, digest) of its pending RFC 8737 challenge.
    challenges: HashMap<String, (i64, String)>,
}

type PrincipalPause = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

/// What the fake ledger answers the next admission.
#[derive(Clone, Copy, Debug)]
pub enum RateReply {
    /// A denial on `key`; `retry_after_ms` absent is a budget of zero.
    Deny {
        key: LimitingKey,
        burst: u64,
        retry_after_ms: Option<u64>,
    },
    /// `503`.
    Unavailable,
    /// An allow that echoes another sequence.
    WrongEcho,
    /// Core refuses the call for `reason` (`context`, `fenced`, `recovering`, …).
    Refused(&'static str),
}

#[derive(Default)]
struct RateFake {
    contexts: usize,
    refuse_contexts: bool,
    admits: Vec<Admission>,
    script: VecDeque<RateReply>,
}

/// A fake of core's internal API.
pub struct FakeCore {
    rate: Mutex<RateFake>,
    state: Mutex<CoreState>,
    fail: AtomicBool,
    failing: Mutex<HashSet<&'static str>>,
    route_calls: AtomicUsize,
    policy_calls: AtomicUsize,
    principal_calls: AtomicUsize,
    principal_assignments: Mutex<Vec<Option<Uuid>>>,
    principal_pause: Mutex<Option<PrincipalPause>>,
    tenant_policy_pause: Mutex<Option<PrincipalPause>>,
    policy_pause: Mutex<Option<PrincipalPause>>,
    tenant_calls: AtomicUsize,
    tenant_policy_calls: AtomicUsize,
    tenant_policy_delay: Mutex<Duration>,
    tenant_policy_in_flight: Arc<AtomicUsize>,
    tenant_policy_peak: Arc<AtomicUsize>,
    pat_calls: AtomicUsize,
    authz_head_calls: AtomicUsize,
    authz_heads: Mutex<HashMap<Uuid, u64>>,
    audit_calls: Mutex<Vec<AuditReport>>,
    audit_failures: AtomicUsize,
    audit_refused: AtomicBool,
    custom_host_delay: Mutex<Duration>,
    certificate_delay: Mutex<Duration>,
    certificate_reads: AtomicUsize,
    challenge_reads: AtomicUsize,
    /// The `Kn-System-Call` of every certificate read (kn-dev spec p9/10 R22).
    edge_calls: Mutex<Vec<String>>,
}

impl Default for FakeCore {
    fn default() -> Self {
        Self {
            rate: Mutex::default(),
            state: Mutex::new(CoreState {
                tenants: HashMap::new(),
                routes: route_feed(1),
                policies: PolicyDoc {
                    version: 1,
                    policies: SEEDED_POLICIES.to_owned(),
                },
                tenant_policy_versions: HashMap::new(),
                tenant_policy_docs: HashMap::new(),
                module_routes: HashMap::new(),
                principals: HashMap::new(),
                assignments: HashMap::new(),
                root_assignments: HashMap::new(),
                delegation_profiles: HashMap::new(),
                pats: HashMap::new(),
                last_used: Vec::new(),
                quota_usage: Vec::new(),
                audit_reports: Vec::new(),
                custom_hosts: BTreeMap::new(),
                certificates: HashMap::new(),
                challenges: HashMap::new(),
            }),
            fail: AtomicBool::new(false),
            failing: Mutex::new(HashSet::new()),
            route_calls: AtomicUsize::new(0),
            policy_calls: AtomicUsize::new(0),
            principal_calls: AtomicUsize::new(0),
            principal_assignments: Mutex::new(Vec::new()),
            principal_pause: Mutex::new(None),
            tenant_policy_pause: Mutex::new(None),
            policy_pause: Mutex::new(None),
            tenant_calls: AtomicUsize::new(0),
            tenant_policy_calls: AtomicUsize::new(0),
            tenant_policy_delay: Mutex::new(Duration::ZERO),
            tenant_policy_in_flight: Arc::new(AtomicUsize::new(0)),
            tenant_policy_peak: Arc::new(AtomicUsize::new(0)),
            pat_calls: AtomicUsize::new(0),
            authz_head_calls: AtomicUsize::new(0),
            authz_heads: Mutex::new(HashMap::new()),
            audit_calls: Mutex::new(Vec::new()),
            audit_failures: AtomicUsize::new(0),
            audit_refused: AtomicBool::new(false),
            custom_host_delay: Mutex::new(Duration::ZERO),
            certificate_delay: Mutex::new(Duration::ZERO),
            certificate_reads: AtomicUsize::new(0),
            challenge_reads: AtomicUsize::new(0),
            edge_calls: Mutex::new(Vec::new()),
        }
    }
}

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).unwrap()
}

/// A live assignment `id` at `node`, never cut off.
fn assignment(id: Uuid, node: Uuid) -> Assignment {
    Assignment {
        id,
        org_node_id: node,
        status: "ACTIVE".to_owned(),
        effectively_suspended: false,
        access_cutoff_at: None,
    }
}

impl FakeCore {
    fn state(&self) -> std::sync::MutexGuard<'_, CoreState> {
        self.state.lock().unwrap()
    }

    fn down(&self, endpoint: &'static str) -> Result<(), CallError> {
        if self.fail.load(Ordering::SeqCst) || self.failing.lock().unwrap().contains(endpoint) {
            Err(CallError::Unavailable("core is down (test)".into()))
        } else {
            Ok(())
        }
    }

    /// Every call fails while `fail` is set.
    pub fn fail_calls(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }

    /// Calls to `endpoint` (`tenants`, `routes`, `policies`, `principals`, `pats`,
    /// `pats-last-used`, `quota-usage`) fail while `fail` is set.
    pub fn fail_endpoint(&self, endpoint: &'static str, fail: bool) {
        let mut failing = self.failing.lock().unwrap();
        if fail {
            failing.insert(endpoint);
        } else {
            failing.remove(endpoint);
        }
    }

    pub fn add_tenant(&self, slug: &str, status: &str) -> Uuid {
        self.add_tenant_under(slug, status, None)
    }

    /// A custom host of `tenant` at its root node, generation 1 (kn-dev spec p9/10).
    pub fn add_custom_host(&self, host: &str, tenant: Uuid) -> CustomHost {
        self.add_custom_host_at(host, tenant, tenant)
    }

    /// A custom host of `tenant` at `node`.
    pub fn add_custom_host_at(&self, host: &str, tenant: Uuid, node: Uuid) -> CustomHost {
        let row = CustomHost {
            host: host.to_owned(),
            tenant_id: tenant,
            domain_id: Uuid::now_v7(),
            org_node_id: node,
            generation: 1,
        };
        self.state().custom_hosts.insert(host.to_owned(), row.clone());
        row
    }

    /// Core's table no longer holds `host`.
    pub fn remove_custom_host(&self, host: &str) {
        self.state().custom_hosts.remove(host);
    }

    /// `row`'s domain now serves `host` instead.
    pub fn move_custom_host(&self, row: &CustomHost, host: &str) {
        let mut state = self.state();
        state.custom_hosts.remove(&row.host);
        let mut moved = row.clone();
        host.clone_into(&mut moved.host);
        state.custom_hosts.insert(host.to_owned(), moved);
    }

    /// `host`'s next generation (a change of holder); its answer.
    pub fn bump_custom_host(&self, host: &str) -> CustomHost {
        let mut state = self.state();
        let row = state.custom_hosts.get_mut(host).unwrap();
        row.generation += 1;
        row.clone()
    }

    /// Every custom-host list read waits `delay` first.
    pub fn delay_custom_hosts(&self, delay: Duration) {
        *self.custom_host_delay.lock().unwrap() = delay;
    }

    /// Every certificate read waits `delay` first.
    pub fn delay_certificates(&self, delay: Duration) {
        *self.certificate_delay.lock().unwrap() = delay;
    }

    /// `host`'s certificate for `generation`: a self-signed P-256 certificate made now, valid
    /// until `not_after` (which may be past).
    pub fn set_certificate(&self, host: &str, generation: i64, not_after: Timestamp) {
        let (chain, key) = self_signed(host, not_after);
        self.state()
            .certificates
            .insert(host.to_owned(), (generation, chain, key, not_after));
    }

    /// `host`'s pending RFC 8737 challenge for `generation`: `digest` is the base64url SHA-256 of
    /// the key authorization.
    pub fn set_challenge(&self, host: &str, generation: i64, digest: &str) {
        self.state()
            .challenges
            .insert(host.to_owned(), (generation, digest.to_owned()));
    }

    /// How many certificate reads core answered or refused.
    pub fn certificate_reads(&self) -> usize {
        self.certificate_reads.load(Ordering::SeqCst)
    }

    /// How many challenge reads core answered or refused.
    pub fn challenge_reads(&self) -> usize {
        self.challenge_reads.load(Ordering::SeqCst)
    }

    /// The edge calls of every certificate read.
    pub fn edge_calls(&self) -> Vec<String> {
        self.edge_calls.lock().unwrap().clone()
    }

    /// A tenant with `parent` as its parent (kn-dev spec p6/03: a sandbox).
    pub fn add_tenant_under(&self, slug: &str, status: &str, parent: Option<Uuid>) -> Uuid {
        let id = Uuid::now_v7();
        self.state().tenants.insert(
            id,
            TenantDoc {
                id,
                slug: slug.to_owned(),
                status: status.to_owned(),
                status_changed_at: Timestamp::UNIX_EPOCH,
                parent_tenant_id: parent,
            },
        );
        id
    }

    pub fn set_tenant_status(&self, id: Uuid, status: &str) {
        if let Some(tenant) = self.state().tenants.get_mut(&id) {
            tenant.status = status.to_owned();
        }
    }

    pub fn set_tenant_status_changed(&self, id: Uuid, seconds: i64) {
        if let Some(tenant) = self.state().tenants.get_mut(&id) {
            tenant.status_changed_at = at(seconds);
        }
    }

    pub fn remove_tenant(&self, id: Uuid) {
        self.state().tenants.remove(&id);
    }

    pub fn set_routes(&self, feed: Value) {
        self.state().routes = feed;
    }

    pub fn route_calls(&self) -> usize {
        self.route_calls.load(Ordering::SeqCst)
    }

    pub fn set_policies(&self, version: i64, text: &str) {
        self.state().policies = PolicyDoc {
            version,
            policies: text.to_owned(),
        };
    }

    /// Captures the next platform set's answer before pausing its delivery.
    pub fn pause_next_policies(&self) -> PrincipalPause {
        let pause = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        *self.policy_pause.lock().unwrap() = Some(pause.clone());
        pause
    }

    pub fn policy_calls(&self) -> usize {
        self.policy_calls.load(Ordering::SeqCst)
    }

    /// A principal of `tenant` with `status` and `permissions`; its user id.
    pub fn add_principal(&self, tenant: Uuid, status: &str, permissions: &[&str]) -> Uuid {
        let user = Uuid::now_v7();
        let principal = Principal {
            user_id: user,
            tenant_id: tenant,
            user_type: "INTERNAL".to_owned(),
            status: status.to_owned(),
            status_changed_at: Timestamp::UNIX_EPOCH,
            profile_id: Some(Uuid::now_v7()),
            system_permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
            platform_admin: false,
            retired_at: None,
            tenant_module_id: None,
            delegation_profile_id: None,
            assignment: None,
        };
        let mut state = self.state();
        state.principals.insert(user, (tenant, principal));
        // Every user holds an `ACTIVE` assignment at the root (the node with the tenant's id).
        let root = Uuid::now_v7();
        state.assignments.insert(root, (user, assignment(root, tenant)));
        state.root_assignments.insert(user, root);
        *state.tenant_policy_versions.entry(tenant).or_default() += 1;
        user
    }

    /// `user`'s root assignment (kn-dev spec p9/02): every principal holds one. For a user core
    /// does not know, a stable id that names no assignment.
    pub fn root_assignment(&self, user: Uuid) -> Uuid {
        *self.state().root_assignments.entry(user).or_insert_with(Uuid::now_v7)
    }

    /// A new `ACTIVE` assignment of `user` at `node`; its id.
    pub fn add_assignment(&self, user: Uuid, node: Uuid) -> Uuid {
        let id = Uuid::now_v7();
        self.state().assignments.insert(id, (user, assignment(id, node)));
        id
    }

    /// Changes the assignment `id` as core would answer it from now on.
    pub fn change_assignment(&self, id: Uuid, change: impl FnOnce(&mut Assignment)) {
        if let Some((_, assignment)) = self.state().assignments.get_mut(&id) {
            change(assignment);
        }
    }

    /// Core's answer for `user` read with its root assignment, as the edge reads a root token's.
    pub async fn bound_principal(&self, tenant: Uuid, user: Uuid) -> Result<Principal, CallError> {
        let root = self.root_assignment(user);
        self.principal(tenant, user, Some(root)).await
    }

    /// The `orgAssignment` of every principal call, in order.
    pub fn principal_assignments(&self) -> Vec<Option<Uuid>> {
        self.principal_assignments.lock().unwrap().clone()
    }

    /// Core now answers `user` under `tenant`, with the principal's own tenant unchanged.
    pub fn move_principal(&self, user: Uuid, tenant: Uuid) {
        if let Some(entry) = self.state().principals.get_mut(&user) {
            entry.0 = tenant;
        }
    }

    /// Captures the next principal RPC reply and pauses its delivery until released.
    pub fn pause_next_principal(&self) -> PrincipalPause {
        let pause = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        *self.principal_pause.lock().unwrap() = Some(pause.clone());
        pause
    }

    pub fn set_principal_profile(&self, user: Uuid, profile: Option<Uuid>) {
        if let Some(entry) = self.state().principals.get_mut(&user) {
            entry.1.profile_id = profile;
        }
    }

    pub fn set_principal_status_changed(&self, user: Uuid, seconds: i64) {
        if let Some(entry) = self.state().principals.get_mut(&user) {
            entry.1.status_changed_at = at(seconds);
        }
    }

    pub fn set_principal_type(&self, user: Uuid, user_type: &str) {
        if let Some(entry) = self.state().principals.get_mut(&user) {
            entry.1.user_type = user_type.to_owned();
        }
    }

    /// A module install's `ACTIVE` service principal in `tenant` (kn-dev spec p4/02 C14) whose
    /// install's delegation profile grants `delegated` (kn-dev spec p5/01 C6); its own profile
    /// grants `own`. Returns the principal and the delegation profile.
    pub fn add_service_principal(&self, tenant: Uuid, own: &[&str], delegated: &[&str]) -> (Uuid, Uuid) {
        let user = self.add_principal(tenant, "ACTIVE", own);
        let profile = Uuid::now_v7();
        let mut state = self.state();
        if let Some(entry) = state.principals.get_mut(&user) {
            entry.1.user_type = "SERVICE".to_owned();
            entry.1.tenant_module_id = Some(Uuid::now_v7());
            entry.1.delegation_profile_id = Some(profile);
        }
        state
            .delegation_profiles
            .entry(tenant)
            .or_default()
            .insert(profile, delegated.iter().map(|p| (*p).to_owned()).collect());
        *state.tenant_policy_versions.entry(tenant).or_default() += 1;
        (user, profile)
    }

    /// Core now answers `user`'s `delegationProfileId` as `profile`.
    pub fn set_delegation_profile(&self, user: Uuid, profile: Option<Uuid>) {
        if let Some(entry) = self.state().principals.get_mut(&user) {
            entry.1.delegation_profile_id = profile;
        }
    }

    /// The service principal `user` was retired at `seconds` (its install was uninstalled).
    pub fn set_principal_retired(&self, user: Uuid, seconds: i64) {
        if let Some(entry) = self.state().principals.get_mut(&user) {
            entry.1.retired_at = Some(at(seconds));
        }
    }

    /// `user`'s status from now on.
    pub fn set_principal_status(&self, user: Uuid, status: &str) {
        if let Some(entry) = self.state().principals.get_mut(&user) {
            status.clone_into(&mut entry.1.status);
        }
    }

    /// `user` holds an effective platform-admin grant from now on.
    pub fn set_principal_platform_admin(&self, user: Uuid, admin: bool) {
        if let Some(entry) = self.state().principals.get_mut(&user) {
            entry.1.platform_admin = admin;
        }
    }

    pub fn set_principal_permissions(&self, user: Uuid, permissions: &[&str]) {
        let mut state = self.state();
        if let Some(entry) = state.principals.get_mut(&user) {
            entry.1.system_permissions = permissions.iter().map(|p| (*p).to_owned()).collect();
            let tenant = entry.1.tenant_id;
            *state.tenant_policy_versions.entry(tenant).or_default() += 1;
        }
    }

    /// The `moduleRoutes` member of `tenant`'s generated document from now on (kn-dev spec p4/06
    /// C8); `None` serves a document without the member. Nothing is announced: a test reloads
    /// the tenant or delivers the config event itself.
    pub fn set_module_routes(&self, tenant: Uuid, routes: Option<Value>) {
        let mut state = self.state();
        match routes {
            Some(routes) => state.module_routes.insert(tenant, routes),
            None => state.module_routes.remove(&tenant),
        };
    }

    /// Advances `tenant`'s document generation, as a change of an authorization input does.
    pub fn bump_tenant_policy(&self, tenant: Uuid) -> u64 {
        let mut state = self.state();
        let version = state.tenant_policy_versions.entry(tenant).or_default();
        *version += 1;
        *version
    }

    /// Explicit malformed/delayed document fixture; no production policy editing API exists.
    pub fn set_tenant_policy_document(&self, tenant: Uuid, doc: crate::tenant_policies::TenantPolicyDoc) {
        self.state().tenant_policy_docs.insert(tenant, doc);
    }

    /// Captures the next lifecycle RPC answer before pausing its delivery.
    pub fn pause_next_tenant_policy(&self) -> PrincipalPause {
        let pause = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        *self.tenant_policy_pause.lock().unwrap() = Some(pause.clone());
        pause
    }

    pub fn principal_calls(&self) -> usize {
        self.principal_calls.load(Ordering::SeqCst)
    }

    /// Lifecycle document fetches; request decisions must not increment this counter.
    pub fn tenant_policy_calls(&self) -> usize {
        self.tenant_policy_calls.load(Ordering::SeqCst)
    }

    /// How long each tenant policy document fetch takes from now on.
    pub fn delay_tenant_policies(&self, delay: Duration) {
        *self.tenant_policy_delay.lock().unwrap() = delay;
    }

    /// The most tenant policy document fetches that were in flight at once.
    pub fn tenant_policy_peak(&self) -> usize {
        self.tenant_policy_peak.load(Ordering::SeqCst)
    }

    /// What core's `authz-head` answers for `tenant` from now on (none: the call fails).
    pub fn set_authz_head(&self, tenant: Uuid, generation: u64) {
        self.authz_heads.lock().unwrap().insert(tenant, generation);
    }

    /// Calls to `GET /internal/tenants/{id}/authz-head`.
    pub fn authz_head_calls(&self) -> usize {
        self.authz_head_calls.load(Ordering::SeqCst)
    }

    pub fn tenant_calls(&self) -> usize {
        self.tenant_calls.load(Ordering::SeqCst)
    }
}

impl FakeCore {
    /// A live token of `user` in `tenant`: the token, its hash and core's answer.
    /// The PAT is bound to the user's root assignment and was created a minute ago.
    pub fn add_pat(&self, tenant: Uuid, user: Uuid, expires_at: Timestamp) -> (String, String, PatDoc) {
        let doc = PatDoc {
            id: Uuid::now_v7(),
            user_id: user,
            expires_at,
            org_assignment_id: self.root_assignment(user),
            org_node_id: tenant,
            created_at: Timestamp::now() - jiff::SignedDuration::from_secs(60),
        };
        self.add_pat_doc(tenant, doc)
    }

    /// A live token in `tenant` whose lookup answers `doc` under a new id: the token, its hash
    /// and core's answer.
    pub fn add_pat_doc(&self, tenant: Uuid, doc: PatDoc) -> (String, String, PatDoc) {
        let random: String = Uuid::now_v7().simple().to_string() + &Uuid::new_v4().simple().to_string();
        let token = format!("klt_{}", &random[random.len() - 40..]);
        let hash = crate::pat::sha256_hex(&token);
        let doc = PatDoc {
            id: Uuid::now_v7(),
            ..doc
        };
        self.state().pats.insert((tenant, hash.clone()), doc.clone());
        (token, hash, doc)
    }

    /// Calls to `GET /internal/pats/…`.
    pub fn pat_calls(&self) -> usize {
        self.pat_calls.load(Ordering::SeqCst)
    }

    /// The last-used batches core accepted.
    pub fn last_used_reports(&self) -> Vec<LastUsed> {
        self.state().last_used.clone()
    }

    /// The usage batches core accepted.
    pub fn quota_usage_reports(&self) -> Vec<UsageReport> {
        self.state().quota_usage.clone()
    }

    /// Every `POST /internal/audit-events` body, in order, failed calls included.
    pub fn audit_calls(&self) -> Vec<AuditReport> {
        self.audit_calls.lock().unwrap().clone()
    }

    /// The audit reports core took.
    pub fn audit_reports(&self) -> Vec<AuditReport> {
        self.state().audit_reports.clone()
    }

    /// The next `calls` audit reports fail.
    pub fn fail_next_audit_events(&self, calls: usize) {
        self.audit_failures.store(calls, Ordering::SeqCst);
    }

    /// Audit reports answer `400` while `refused` is set.
    pub fn refuse_audit_events(&self, refused: bool) {
        self.audit_refused.store(refused, Ordering::SeqCst);
    }
}

impl FakeCore {
    /// The admissions asked for, in order.
    pub fn rate_admits(&self) -> Vec<Admission> {
        self.rate.lock().unwrap().admits.clone()
    }

    /// The contexts created.
    pub fn rate_contexts(&self) -> usize {
        self.rate.lock().unwrap().contexts
    }

    /// Context creation fails (a call error) while `refuse` holds.
    pub fn fail_rate_contexts(&self, refuse: bool) {
        self.rate.lock().unwrap().refuse_contexts = refuse;
    }

    /// The next admission answers `reply`; with none scripted it allows.
    pub fn rate_reply(&self, reply: RateReply) {
        self.rate.lock().unwrap().script.push_back(reply);
    }
}

impl CoreApi for FakeCore {
    fn rate_context_create<'a>(
        &'a self,
        _body: &'a ContextCreate,
        _timeout: Duration,
    ) -> BoxFuture<'a, Result<Context, RateError>> {
        let mut rate = self.rate.lock().unwrap();
        rate.contexts += 1;
        if rate.refuse_contexts {
            return async { Err(RateError::Call(CallError::Unavailable("context create (test)".into()))) }.boxed();
        }
        async { Ok(Context::new(Uuid::now_v7(), Uuid::now_v7())) }.boxed()
    }

    fn rate_admit<'a>(&'a self, body: &'a Admission, _timeout: Duration) -> BoxFuture<'a, Result<Decision, RateError>> {
        let mut rate = self.rate.lock().unwrap();
        rate.admits.push(body.clone());
        let reply = rate.script.pop_front();
        drop(rate);
        let phase = match body {
            Admission::Preauth(_) => Phase::Preauth,
            Admission::Postauth(_) | Admission::Guest(_) => Phase::Postauth,
        };
        let mut decision = Decision {
            kind: DecisionKind::Kind,
            context_id: body.context_id(),
            sequence: body.sequence(),
            policy_revision: body.policy_revision().to_owned(),
            decision: Verdict::Allow,
            limiting_key: LimitingKey::None,
            burst: Some(100),
            remaining: Some(99),
            retry_after_ms: None,
            phase,
            realm: body.realm(),
        };
        match reply {
            Some(RateReply::Deny {
                key,
                burst,
                retry_after_ms,
            }) => {
                decision.decision = Verdict::Deny;
                decision.limiting_key = key;
                decision.burst = Some(burst);
                decision.remaining = Some(0);
                decision.retry_after_ms = retry_after_ms;
            }
            Some(RateReply::Unavailable) => {
                return async { Err(RateError::Refused("storage".to_owned())) }.boxed();
            }
            Some(RateReply::WrongEcho) => decision.sequence += 1,
            Some(RateReply::Refused(reason)) => {
                return async move { Err(RateError::Refused(reason.to_owned())) }.boxed();
            }
            None => {}
        }
        async move { Ok(decision) }.boxed()
    }

    fn tenants(&self) -> BoxFuture<'_, Result<Vec<TenantDoc>, CallError>> {
        self.tenant_calls.fetch_add(1, Ordering::SeqCst);
        let answer = self
            .down("tenants")
            .map(|()| self.state().tenants.values().cloned().collect());
        async move { answer }.boxed()
    }

    fn tenant(&self, id: Uuid) -> BoxFuture<'_, Result<TenantDoc, CallError>> {
        self.tenant_calls.fetch_add(1, Ordering::SeqCst);
        let answer = self
            .down("tenants")
            .and_then(|()| self.state().tenants.get(&id).cloned().ok_or(CallError::NotFound));
        async move { answer }.boxed()
    }

    fn tenant_by_slug<'a>(&'a self, slug: &'a str) -> BoxFuture<'a, Result<TenantDoc, CallError>> {
        self.tenant_calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.down("tenants").and_then(|()| {
            self.state()
                .tenants
                .values()
                .find(|tenant| tenant.slug == slug)
                .cloned()
                .ok_or(CallError::NotFound)
        });
        async move { answer }.boxed()
    }

    fn authz_head(&self, tenant: Uuid) -> BoxFuture<'_, Result<u64, CallError>> {
        self.authz_head_calls.fetch_add(1, Ordering::SeqCst);
        let answer = self
            .authz_heads
            .lock()
            .unwrap()
            .get(&tenant)
            .copied()
            .ok_or_else(|| CallError::Unavailable("no authz head".into()));
        async move { answer }.boxed()
    }

    fn custom_hosts<'a>(
        &'a self,
        after: Option<&'a str>,
        size: u32,
        domain: Option<Uuid>,
    ) -> BoxFuture<'a, Result<CustomHostPage, CallError>> {
        let delay = *self.custom_host_delay.lock().unwrap();
        let answer = self.down("custom-hosts").map(|()| {
            let state = self.state();
            let rows: Vec<CustomHost> = state
                .custom_hosts
                .values()
                .filter(|row| domain.is_none_or(|d| row.domain_id == d))
                .filter(|row| after.is_none_or(|a| row.host.as_str() > a))
                .cloned()
                .collect();
            let size = size as usize;
            let next = (rows.len() > size).then(|| rows[size - 1].host.clone());
            CustomHostPage {
                data: rows.into_iter().take(size).collect(),
                next,
            }
        });
        async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            answer
        }
        .boxed()
    }

    fn custom_host_certificate<'a>(
        &'a self,
        host: &'a str,
        edge_call: &'a str,
    ) -> BoxFuture<'a, Result<CertificateDoc, CallError>> {
        self.certificate_reads.fetch_add(1, Ordering::SeqCst);
        self.edge_calls.lock().unwrap().push(edge_call.to_owned());
        let delay = *self.certificate_delay.lock().unwrap();
        let answer = self.down("custom-host-certificate").and_then(|()| {
            let state = self.state();
            let (generation, chain_pem, key_pem, not_after) =
                state.certificates.get(host).cloned().ok_or(CallError::NotFound)?;
            Ok(CertificateDoc {
                host: host.to_owned(),
                generation,
                chain_pem,
                key_pem: Secret::new(key_pem),
                not_after,
            })
        });
        async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            answer
        }
        .boxed()
    }

    fn custom_host_challenge<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<ChallengeDoc, CallError>> {
        self.challenge_reads.fetch_add(1, Ordering::SeqCst);
        let answer = self.down("custom-host-challenge").and_then(|()| {
            let (generation, digest) = self.state().challenges.get(host).cloned().ok_or(CallError::NotFound)?;
            Ok(ChallengeDoc {
                host: host.to_owned(),
                generation,
                digest,
            })
        });
        async move { answer }.boxed()
    }

    fn edge_routes(&self) -> BoxFuture<'_, Result<Value, CallError>> {
        self.route_calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.down("routes").map(|()| self.state().routes.clone());
        async move { answer }.boxed()
    }

    fn edge_route_policies(&self) -> BoxFuture<'_, Result<PolicyDoc, CallError>> {
        self.policy_calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.down("policies").map(|()| self.state().policies.clone());
        let pause = self.policy_pause.lock().unwrap().take();
        async move {
            if let Some((observed, release)) = pause {
                observed.notify_one();
                release.notified().await;
            }
            answer
        }
        .boxed()
    }

    fn tenant_edge_route_policies(
        &self,
        tenant: Uuid,
        minimum: u64,
    ) -> BoxFuture<'_, Result<crate::tenant_policies::TenantPolicyDoc, CallError>> {
        self.tenant_policy_calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.down("tenant-policies").and_then(|()| {
            let state = self.state();
            let doc = state.tenant_policy_docs.get(&tenant).cloned().unwrap_or_else(|| {
                let mut profiles: BTreeMap<Uuid, BTreeSet<String>> = state
                    .principals
                    .values()
                    .filter(|(_, principal)| principal.tenant_id == tenant)
                    .filter_map(|(_, principal)| {
                        principal.profile_id.map(|profile| {
                            (
                                profile,
                                principal
                                    .system_permissions
                                    .iter()
                                    .filter(|permission| permission.as_str() != "MANAGE_TENANTS")
                                    .cloned()
                                    .collect(),
                            )
                        })
                    })
                    .collect();
                if let Some(delegation) = state.delegation_profiles.get(&tenant) {
                    profiles.extend(delegation.iter().map(|(id, grants)| (*id, grants.clone())));
                }
                let mut doc = crate::tenant_policies::test_document(
                    tenant,
                    state.tenant_policy_versions.get(&tenant).copied().unwrap_or(0),
                    profiles,
                );
                doc.module_routes = state.module_routes.get(&tenant).cloned();
                doc
            });
            if doc.generation < minimum {
                return Err(CallError::Unavailable("tenant policy revision below minimum".into()));
            }
            Ok(doc)
        });
        let pause = self.tenant_policy_pause.lock().unwrap().take();
        let delay = *self.tenant_policy_delay.lock().unwrap();
        let in_flight = self.tenant_policy_in_flight.clone();
        let peak = self.tenant_policy_peak.clone();
        async move {
            let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            if let Some((observed, release)) = pause {
                observed.notify_one();
                release.notified().await;
            }
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            in_flight.fetch_sub(1, Ordering::SeqCst);
            answer
        }
        .boxed()
    }

    /// As core answers it (kn-dev spec p9/02 C14): with `assignment`, that assignment's profile
    /// and permissions (the fake keeps one per user) and the assignment, `None` when it is not
    /// the user's; without, the status fields only.
    fn principal(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
    ) -> BoxFuture<'_, Result<Principal, CallError>> {
        self.principal_calls.fetch_add(1, Ordering::SeqCst);
        self.principal_assignments.lock().unwrap().push(assignment);
        let answer = self.down("principals").and_then(|()| {
            let state = self.state();
            match state.principals.get(&user) {
                Some((served, principal)) if *served == tenant => {
                    let mut principal = principal.clone();
                    match assignment {
                        Some(id) => {
                            principal.assignment = state
                                .assignments
                                .get(&id)
                                .filter(|(owner, _)| *owner == user)
                                .map(|(_, assignment)| assignment.clone());
                        }
                        None => {
                            principal.profile_id = None;
                            principal.system_permissions = Vec::new();
                            principal.platform_admin = false;
                        }
                    }
                    Ok(principal)
                }
                _ => Err(CallError::NotFound),
            }
        });
        let pause = self.principal_pause.lock().unwrap().take();
        async move {
            if let Some((observed, release)) = pause {
                observed.notify_one();
                release.notified().await;
            }
            answer
        }
        .boxed()
    }

    fn pat<'a>(&'a self, tenant: Uuid, sha256: &'a str) -> BoxFuture<'a, Result<PatDoc, CallError>> {
        self.pat_calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.down("pats").and_then(|()| {
            self.state()
                .pats
                .get(&(tenant, sha256.to_owned()))
                .cloned()
                .ok_or(CallError::NotFound)
        });
        async move { answer }.boxed()
    }

    fn pats_last_used<'a>(&'a self, report: &'a LastUsed) -> BoxFuture<'a, Result<(), CallError>> {
        let answer = self
            .down("pats-last-used")
            .map(|()| self.state().last_used.push(report.clone()));
        async move { answer }.boxed()
    }

    fn quota_usage<'a>(&'a self, report: &'a UsageReport) -> BoxFuture<'a, Result<(), CallError>> {
        let answer = self
            .down("quota-usage")
            .map(|()| self.state().quota_usage.push(report.clone()));
        async move { answer }.boxed()
    }

    fn audit_events<'a>(&'a self, report: &'a AuditReport) -> BoxFuture<'a, Result<(), ReportError>> {
        self.audit_calls.lock().unwrap().push(report.clone());
        let scripted = self
            .audit_failures
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
        let answer = if self.audit_refused.load(Ordering::SeqCst) {
            Err(ReportError::Malformed)
        } else if scripted {
            Err(ReportError::Failed("audit-events: down".to_owned()))
        } else {
            self.down("audit-events")
                .map(|()| self.state().audit_reports.push(report.clone()))
                .map_err(|error| ReportError::Failed(error.to_string()))
        };
        async move { answer }.boxed()
    }
}

/// A fake of kn-identity's JWKS endpoint.
pub struct FakeKeys {
    body: Mutex<Value>,
    calls: AtomicUsize,
    fail: AtomicBool,
    delay: Mutex<Duration>,
}

impl FakeKeys {
    pub fn new(body: Value) -> Self {
        Self {
            body: Mutex::new(body),
            calls: AtomicUsize::new(0),
            fail: AtomicBool::new(false),
            delay: Mutex::new(Duration::ZERO),
        }
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn set(&self, body: Value) {
        *self.body.lock().unwrap() = body;
    }

    pub fn fail(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }

    pub fn delay(&self, delay: Duration) {
        *self.delay.lock().unwrap() = delay;
    }
}

impl KeySource for FakeKeys {
    fn jwks(&self) -> BoxFuture<'_, Result<Value, CallError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let delay = *self.delay.lock().unwrap();
        let answer = if self.fail.load(Ordering::SeqCst) {
            Err(CallError::Unavailable("kn-identity is down (test)".into()))
        } else {
            Ok(self.body.lock().unwrap().clone())
        };
        async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            answer
        }
        .boxed()
    }
}

/// The values a test set on one layer, by key.
type LayerValues = Vec<(String, Value)>;

/// A settings source of the edge's compiled definitions with values tests set.
#[derive(Default)]
pub struct FakeLayers {
    definitions: Mutex<Vec<Definition>>,
    platform: Mutex<Vec<(String, Value)>>,
    tenants: Mutex<HashMap<Uuid, Vec<(String, Value)>>>,
    tiers: Mutex<Vec<(Tier, LayerValues)>>,
    tenant_loads: Mutex<HashMap<Uuid, usize>>,
    tenant_pause: Mutex<Option<Arc<tokio::sync::Notify>>>,
    fail: AtomicBool,
}

impl FakeLayers {
    /// Adds kn-core's three guest budget definitions to the served registry.
    pub fn define_guest_budgets(&self) {
        self.definitions.lock().unwrap().extend(guest_definitions());
    }

    pub fn set_platform_value(&self, key: &str, value: Value) {
        let mut platform = self.platform.lock().unwrap();
        platform.retain(|(k, _)| k != key);
        platform.push((key.to_owned(), value));
    }

    pub fn set_tenant_value(&self, tenant: Uuid, key: &str, value: Value) {
        let mut tenants = self.tenants.lock().unwrap();
        let values = tenants.entry(tenant).or_default();
        values.retain(|(k, _)| k != key);
        values.push((key.to_owned(), value));
    }

    /// A tier `code` (created on first use) holds `key = value`.
    pub fn set_tier_value(&self, code: &str, key: &str, value: Value) {
        let mut tiers = self.tiers.lock().unwrap();
        let index = match tiers.iter().position(|(tier, _)| tier.code == code) {
            Some(index) => index,
            None => {
                let tier = Tier {
                    id: Uuid::now_v7(),
                    code: code.to_owned(),
                    label: code.to_owned(),
                };
                tiers.push((tier, Vec::new()));
                tiers.len() - 1
            }
        };
        let values = &mut tiers[index].1;
        values.retain(|(k, _)| k != key);
        values.push((key.to_owned(), value));
    }

    /// The tenant layers served for `tenant` so far.
    pub fn tenant_loads(&self, tenant: Uuid) -> usize {
        self.tenant_loads.lock().unwrap().get(&tenant).copied().unwrap_or(0)
    }

    /// The next tenant layer is held until [`FakeLayers::release_tenant`].
    pub fn pause_next_tenant(&self) {
        *self.tenant_pause.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    }

    /// Releases a held tenant layer.
    pub fn release_tenant(&self) {
        if let Some(pause) = self.tenant_pause.lock().unwrap().take() {
            pause.notify_one();
        }
    }

    pub fn fail(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }

    fn down(&self) -> Result<(), SettingsError> {
        if self.fail.load(Ordering::SeqCst) {
            Err(SettingsError::source("core is down (test)"))
        } else {
            Ok(())
        }
    }
}

impl LayerSource for FakeLayers {
    fn platform(&self) -> BoxFuture<'_, Result<Layers, SettingsError>> {
        let tiers = self.tiers.lock().unwrap().clone();
        let answer = self.down().map(|()| Layers {
            definitions: served_definitions()
                .into_iter()
                .chain(self.definitions.lock().unwrap().iter().cloned())
                .collect(),
            tiers: tiers.iter().map(|(tier, _)| tier.clone()).collect(),
            values: self
                .platform
                .lock()
                .unwrap()
                .iter()
                .map(|(key, value)| PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: key.clone(),
                    value: value.clone(),
                })
                .chain(tiers.iter().flat_map(|(tier, values)| {
                    values.iter().map(|(key, value)| PlatformValue {
                        scope: Scope::Tier,
                        tier_id: Some(tier.id),
                        key: key.clone(),
                        value: value.clone(),
                    })
                }))
                .collect(),
            tenant: None,
        });
        async move { answer }.boxed()
    }

    fn tenant(&self, tenant: TenantId) -> BoxFuture<'_, Result<TenantLayer, SettingsError>> {
        let answer = self.down().map(|()| TenantLayer {
            tenant_id: tenant.as_uuid(),
            edition: None,
            values: self
                .tenants
                .lock()
                .unwrap()
                .get(&tenant.as_uuid())
                .into_iter()
                .flatten()
                .map(|(key, value)| TenantValue {
                    scope: Scope::Tenant,
                    profile_id: None,
                    org_node_id: None,
                    key: key.clone(),
                    value: value.clone(),
                })
                .collect(),
        });
        *self.tenant_loads.lock().unwrap().entry(tenant.as_uuid()).or_insert(0) += 1;
        let pause = self.tenant_pause.lock().unwrap().clone();
        async move {
            if let Some(pause) = pause {
                pause.notified().await;
            }
            answer
        }
        .boxed()
    }
}

/// A guest ledger that answers what it is told (default [`LedgerAnswer::Debited`]) and records
/// every debit.
pub struct FakeLedger {
    answer: Mutex<LedgerAnswer>,
    debits: Mutex<Vec<GuestDebit>>,
}

impl Default for FakeLedger {
    fn default() -> Self {
        Self {
            answer: Mutex::new(LedgerAnswer::Debited),
            debits: Mutex::new(Vec::new()),
        }
    }
}

impl FakeLedger {
    pub fn answer(&self, answer: LedgerAnswer) {
        *self.answer.lock().unwrap() = answer;
    }

    pub fn debits(&self) -> Vec<GuestDebit> {
        self.debits.lock().unwrap().clone()
    }
}

impl GuestLedger for FakeLedger {
    fn debit(&self, debit: GuestDebit) -> BoxFuture<'_, LedgerAnswer> {
        self.debits.lock().unwrap().push(debit);
        let answer = *self.answer.lock().unwrap();
        async move { answer }.boxed()
    }
}

/// Builds an [`Edge`] over fakes: tenant `acme` (`ACTIVE`), one user with `API_ACCESS`, the
/// Phase 1 route table, the seeded policies, an issuer at `https://auth.example.test` and every
/// upstream address.
pub struct EdgeBuilder {
    pub core: Arc<FakeCore>,
    pub keys: Arc<FakeKeys>,
    pub layers: Arc<FakeLayers>,
    pub ledger: Arc<FakeLedger>,
    pub issuer: TestIssuer,
    pub tenant: Uuid,
    pub user: Uuid,
    issuer_base: String,
    shell: bool,
    guest_through_admission: bool,
    proxy_protocol: ProxyProtocol,
    signing_key: String,
    upstreams: Option<Upstreams>,
    tls_listener: bool,
}

impl EdgeBuilder {
    pub fn new() -> Self {
        let core = Arc::new(FakeCore::default());
        let tenant = core.add_tenant("acme", "ACTIVE");
        let user = core.add_principal(tenant, "ACTIVE", &["API_ACCESS"]);
        let issuer = TestIssuer::new();
        Self {
            keys: Arc::new(FakeKeys::new(issuer.jwks())),
            layers: Arc::new(FakeLayers::default()),
            ledger: Arc::new(FakeLedger::default()),
            core,
            issuer,
            tenant,
            user,
            issuer_base: "https://auth.example.test".to_owned(),
            shell: true,
            guest_through_admission: false,
            proxy_protocol: ProxyProtocol::Off,
            signing_key: signing_key_pem(),
            upstreams: None,
            tls_listener: false,
        }
    }

    /// `KN_EDGE_TLS_PORT` is set: the TLS listener serves the custom hosts (kn-dev spec p9/10).
    pub fn tls_listener(mut self) -> Self {
        self.tls_listener = true;
        self
    }

    /// The issuer base (`KELTA_AUTH_ISSUER_URI`).
    pub fn issuer(mut self, base: &str) -> Self {
        base.clone_into(&mut self.issuer_base);
        self
    }

    /// No `KN_SHELL_URL`.
    pub fn without_shell(mut self) -> Self {
        self.shell = false;
        self
    }

    /// Guests debit through the real admission client, not [`FakeLedger`].
    pub fn guest_through_admission(mut self) -> Self {
        self.guest_through_admission = true;
        self
    }

    /// `KN_EDGE_PROXY_PROTOCOL=required`.
    pub fn proxy_required(mut self) -> Self {
        self.proxy_protocol = ProxyProtocol::Required;
        self
    }

    /// These upstream addresses instead of the unused loopback ports of [`upstreams`].
    pub fn upstreams(mut self, upstreams: Upstreams) -> Self {
        self.upstreams = Some(upstreams);
        self
    }

    /// Marks a builder whose edge is used before any startup task ran ([`EdgeBuilder::build`]
    /// never loads).
    pub fn unloaded(self) -> Self {
        self
    }

    pub fn signing_key(&self) -> Secret<String> {
        Secret::new(self.signing_key.clone())
    }

    pub fn issuer_base(&self) -> &str {
        &self.issuer_base
    }

    /// The options of the edge.
    pub fn options(&self) -> EdgeOptions {
        let mut upstreams = self.upstreams.clone().unwrap_or_else(upstreams);
        if !self.shell {
            upstreams.shell = None;
        }
        EdgeOptions {
            issuer: IssuerBase::parse(&self.issuer_base).unwrap(),
            public_scheme: PublicScheme::Https,
            proxy_protocol: self.proxy_protocol,
            upstreams,
            signing_key: self.signing_key(),
            settings: Settings::new(self.layers.clone(), settings::fallback_registry()),
            core: self.core.clone(),
            keys: self.keys.clone(),
            guest_ledger: (!self.guest_through_admission).then(|| self.ledger.clone() as Arc<dyn GuestLedger>),
            tls_listener: self.tls_listener,
        }
    }

    /// An edge before any startup task ran.
    pub fn build(&self) -> Edge {
        Edge::new(self.options()).unwrap()
    }

    /// An edge whose registries are loaded (startup tasks 1, 3, 4, 5 and 7; the revocation view
    /// starts empty).
    pub async fn build_loaded(&self) -> Edge {
        let edge = self.build_loaded_without_hosts().await;
        edge.hosts().load().await.unwrap();
        edge
    }

    /// [`Self::build_loaded`] before the custom-host registry's first load (kn-dev spec p9/10
    /// R19).
    pub async fn build_loaded_without_hosts(&self) -> Edge {
        let edge = self.build();
        edge.settings().settings().load().await.unwrap();
        edge.tenants().load().await.unwrap();
        edge.routes().load().await.unwrap();
        edge.policies().load().await.unwrap();
        edge.tenant_policies().set_test_connected(true);
        edge.tenant_policies().load_all().await.unwrap();
        edge.jwks().refresh().await.unwrap();
        edge
    }

    /// The claims of a valid access token of the builder's user in `acme`.
    pub fn claims(&self) -> Value {
        let now = Timestamp::now().as_second();
        let issuer = format!("{}/acme", self.issuer_base);
        json!({
            "iss": issuer,
            "aud": format!("{issuer}/api"),
            "tenant_id": self.tenant.to_string(),
            "sub": self.user.to_string(),
            "iat": now - 10,
            "exp": now + 600,
            "jti": Uuid::now_v7().to_string(),
            "auth_method": "internal",
            "client_id": "spa",
            "org_node": self.tenant.to_string(),
            "org_assignment": self.core.root_assignment(self.user).to_string(),
        })
    }

    /// A valid access token bound to `binding` (kn-dev spec p9/02).
    pub fn token_at(&self, binding: kn_service::assertion::Binding) -> String {
        self.token_with(|claims| {
            claims["org_node"] = json!(binding.node.to_string());
            claims["org_assignment"] = json!(binding.assignment.to_string());
        })
    }

    /// A valid access token with `change` applied to its claims. A change of `sub` or
    /// `tenant_id` that leaves the binding alone binds the token to that user's root assignment
    /// in that tenant, as kn-identity would.
    pub fn token_with(&self, change: impl FnOnce(&mut Value)) -> String {
        let mut claims = self.claims();
        change(&mut claims);
        self.rebind(&mut claims);
        self.issuer.sign(&self.issuer.header(), &claims)
    }

    /// The root binding of the claims' own `sub` and `tenant_id`, when `change` moved either and
    /// kept the builder user's binding.
    fn rebind(&self, claims: &mut Value) {
        let own_root = self.core.root_assignment(self.user).to_string();
        if claims["org_assignment"] != json!(own_root) || claims["org_node"] != json!(self.tenant.to_string()) {
            return;
        }
        if let Some(user) = claims["sub"].as_str().and_then(|s| Uuid::parse_str(s).ok()) {
            claims["org_assignment"] = json!(self.core.root_assignment(user).to_string());
        }
        if let Some(tenant) = claims["tenant_id"].as_str() {
            claims["org_node"] = json!(tenant);
        }
    }

    /// A valid access token.
    pub fn token(&self) -> String {
        self.token_with(|_| {})
    }

    /// The claims of a valid delegated token (kn-dev spec p5/01 C9) of the builder's user, acted
    /// for by `actor`, minted from the access token `source_jti`.
    pub fn delegated_claims(&self, actor: Uuid, source_jti: Uuid) -> Value {
        let mut claims = self.claims();
        claims["auth_method"] = json!("delegated");
        claims["client_id"] = json!("kn-module-host");
        claims["scope"] = json!([]);
        claims["user_type"] = json!("INTERNAL");
        claims["act"] = json!({"sub": actor.to_string()});
        claims["source"] = json!({"type": "access-token", "jti": source_jti.to_string()});
        claims
    }

    /// The claims of a valid impersonation token (kn-dev spec p10/14 R41) of the builder's user,
    /// acted as by the staff user `actor`.
    pub fn impersonation_claims(&self, actor: Uuid, mode: &str) -> Value {
        let mut claims = self.claims();
        claims["auth_method"] = json!("impersonation");
        claims["client_id"] = json!("kn-impersonation");
        claims["scope"] = json!([]);
        claims["user_type"] = json!("INTERNAL");
        claims["act"] = json!({"sub": actor.to_string()});
        claims["mode"] = json!(mode);
        claims
    }

    /// A valid impersonation token with `change` applied to its claims.
    pub fn impersonation_token_with(&self, actor: Uuid, mode: &str, change: impl FnOnce(&mut Value)) -> String {
        let mut claims = self.impersonation_claims(actor, mode);
        change(&mut claims);
        self.rebind(&mut claims);
        self.issuer.sign(&self.issuer.header(), &claims)
    }

    /// A valid delegated token with `change` applied to its claims.
    pub fn delegated_token_with(&self, actor: Uuid, change: impl FnOnce(&mut Value)) -> String {
        let mut claims = self.delegated_claims(actor, Uuid::now_v7());
        change(&mut claims);
        self.rebind(&mut claims);
        self.issuer.sign(&self.issuer.header(), &claims)
    }
}

/// The JSON of a tenant as `/internal/tenants` serves it.
fn tenant_json(tenant: &TenantDoc) -> Value {
    json!({
        "id": tenant.id,
        "slug": tenant.slug,
        "status": tenant.status,
        "statusChangedAt": tenant.status_changed_at.to_string(),
    })
}

/// The JSON of a principal as `/internal/principals/{tenantId}/{userId}` serves it.
fn principal_json(principal: &Principal) -> Value {
    json!({
        "userId": principal.user_id,
        "tenantId": principal.tenant_id,
        "userType": principal.user_type,
        "status": principal.status,
        "statusChangedAt": principal.status_changed_at.to_string(),
        "profileId": principal.profile_id,
        "systemPermissions": principal.system_permissions,
        "platformAdmin": principal.platform_admin,
        "retiredAt": principal.retired_at.map(|at| at.to_string()),
        "tenantModuleId": principal.tenant_module_id,
        "delegationProfileId": principal.delegation_profile_id,
        "assignment": principal.assignment.as_ref().map(|assignment| json!({
            "id": assignment.id,
            "orgNodeId": assignment.org_node_id,
            "status": assignment.status,
            "effectivelySuspended": assignment.effectively_suspended,
            "accessCutoffAt": assignment.access_cutoff_at.map(|at| at.to_string()),
        })),
    })
}

type StubAnswer = (http::StatusCode, axum::Json<Value>);

fn stub_answer(result: Result<Value, CallError>) -> StubAnswer {
    match result {
        Ok(body) => (http::StatusCode::OK, axum::Json(body)),
        Err(CallError::NotFound) => (http::StatusCode::NOT_FOUND, axum::Json(json!({}))),
        Err(CallError::Unavailable(_)) => (http::StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({}))),
    }
}

/// `true` when the request carries [`INTERNAL_TOKEN`].
fn internal_caller(headers: &HeaderMap) -> bool {
    headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == format!("Bearer {INTERNAL_TOKEN}"))
}

/// Wraps a stub router so every call needs [`INTERNAL_TOKEN`].
fn internal_only(router: axum::Router) -> axum::Router {
    router.layer(axum::middleware::from_fn(
        |request: axum::extract::Request, next: axum::middleware::Next| async move {
            if internal_caller(request.headers()) {
                next.run(request).await
            } else {
                axum::response::IntoResponse::into_response(http::StatusCode::UNAUTHORIZED)
            }
        },
    ))
}

impl EdgeBuilder {
    /// An HTTP stub of core's internal API over this builder's fakes, for a real `kn-edge` process:
    /// the settings layers, the tenants, the route table, the route policies and the principals.
    pub fn core_router(&self) -> axum::Router {
        use axum::extract::{Path, State};
        use axum::routing::get;

        #[derive(Clone)]
        struct Stub {
            core: Arc<FakeCore>,
            layers: Arc<FakeLayers>,
        }
        let stub = Stub {
            core: self.core.clone(),
            layers: self.layers.clone(),
        };
        let router = axum::Router::new()
            .route(
                kn_settings::LAYERS_PATH,
                get(|State(stub): State<Stub>, uri: http::Uri| async move {
                    let tenant = uri.query().and_then(|query| {
                        url::form_urlencoded::parse(query.as_bytes())
                            .find(|(name, _)| name == "tenantId")
                            .and_then(|(_, value)| Uuid::parse_str(&value).ok())
                    });
                    let mut layers = match stub.layers.platform().await {
                        Ok(layers) => layers,
                        Err(_) => return (http::StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({}))),
                    };
                    if let Some(tenant) = tenant.and_then(|t| TenantId::from_uuid(t).ok()) {
                        match stub.layers.tenant(tenant).await {
                            Ok(layer) => layers.tenant = Some(layer),
                            Err(_) => return (http::StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({}))),
                        }
                    }
                    (http::StatusCode::OK, axum::Json(serde_json::to_value(layers).unwrap()))
                }),
            )
            .route(
                "/internal/tenants",
                get(|State(stub): State<Stub>| async move {
                    stub_answer(
                        stub.core
                            .tenants()
                            .await
                            .map(|tenants| json!({"tenants": tenants.iter().map(tenant_json).collect::<Vec<_>>()})),
                    )
                }),
            )
            .route(
                "/internal/tenants/{id}",
                get(|State(stub): State<Stub>, Path(id): Path<Uuid>| async move {
                    stub_answer(stub.core.tenant(id).await.map(|t| tenant_json(&t)))
                }),
            )
            // Kn-dev spec p9/10 R19: the custom-host table.
            .route(
                "/internal/custom-hosts",
                get(
                    |State(stub): State<Stub>, axum::extract::RawQuery(query): axum::extract::RawQuery| async move {
                        let pairs: HashMap<String, String> =
                            url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes())
                                .into_owned()
                                .collect();
                        let size = pairs.get("page[size]").and_then(|v| v.parse().ok()).unwrap_or(500);
                        let domain = pairs.get("filter[domain]").and_then(|v| Uuid::parse_str(v).ok());
                        let page = stub
                            .core
                            .custom_hosts(pairs.get("page[after]").map(String::as_str), size, domain)
                            .await;
                        stub_answer(page.map(|page| serde_json::to_value(page).unwrap()))
                    },
                ),
            )
            .route(
                "/internal/tenants/{id}/edge-route-policies",
                get(
                    |State(stub): State<Stub>,
                     Path(id): Path<Uuid>,
                     axum::extract::RawQuery(query): axum::extract::RawQuery| async move {
                        let minimum = url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes())
                            .find(|(name, _)| name == "minGeneration")
                            .and_then(|(_, value)| value.parse().ok())
                            .unwrap_or(0);
                        stub_answer(
                            stub.core
                                .tenant_edge_route_policies(id, minimum)
                                .await
                                .map(|doc| serde_json::to_value(doc).unwrap()),
                        )
                    },
                ),
            )
            .route(
                "/internal/edge-routes",
                get(|State(stub): State<Stub>| async move { stub_answer(stub.core.edge_routes().await) }),
            )
            .route(
                "/internal/edge-route-policies",
                get(|State(stub): State<Stub>| async move {
                    stub_answer(
                        stub.core
                            .edge_route_policies()
                            .await
                            .map(|doc| json!({"version": doc.version, "policies": doc.policies})),
                    )
                }),
            )
            .route(
                "/internal/principals/{tenant}/{user}",
                get(
                    |State(stub): State<Stub>, Path((tenant, user)): Path<(Uuid, Uuid)>, uri: http::Uri| async move {
                        let assignment = uri.query().and_then(|query| {
                            url::form_urlencoded::parse(query.as_bytes())
                                .find(|(name, _)| name == "orgAssignment")
                                .and_then(|(_, value)| Uuid::parse_str(&value).ok())
                        });
                        stub_answer(
                            stub.core
                                .principal(tenant, user, assignment)
                                .await
                                .map(|p| principal_json(&p)),
                        )
                    },
                ),
            )
            .route(
                "/internal/pats/{tenant}/{sha256}",
                get(
                    |State(stub): State<Stub>, Path((tenant, sha256)): Path<(Uuid, String)>| async move {
                        stub_answer(
                            stub.core
                                .pat(tenant, &sha256)
                                .await
                                .map(|doc| serde_json::to_value(doc).unwrap()),
                        )
                    },
                ),
            )
            .route(
                "/internal/pats/last-used",
                axum::routing::post(
                    |State(stub): State<Stub>, axum::Json(report): axum::Json<LastUsed>| async move {
                        match stub.core.pats_last_used(&report).await {
                            Ok(()) => http::StatusCode::NO_CONTENT,
                            Err(_) => http::StatusCode::SERVICE_UNAVAILABLE,
                        }
                    },
                ),
            )
            .route(
                "/internal/quota-usage",
                axum::routing::post(
                    |State(stub): State<Stub>, axum::Json(report): axum::Json<UsageReport>| async move {
                        match stub.core.quota_usage(&report).await {
                            Ok(()) => http::StatusCode::OK,
                            Err(_) => http::StatusCode::SERVICE_UNAVAILABLE,
                        }
                    },
                ),
            )
            .route(
                "/internal/audit-events",
                axum::routing::post(
                    |State(stub): State<Stub>, axum::Json(report): axum::Json<AuditReport>| async move {
                        match stub.core.audit_events(&report).await {
                            Ok(()) => http::StatusCode::NO_CONTENT,
                            Err(ReportError::Malformed) => http::StatusCode::BAD_REQUEST,
                            Err(ReportError::Failed(_)) => http::StatusCode::SERVICE_UNAVAILABLE,
                        }
                    },
                ),
            )
            .with_state(stub);
        internal_only(router)
    }

    /// An HTTP stub of kn-identity's internal API: `GET /internal/jwks` from this builder's keys.
    pub fn identity_router(&self) -> axum::Router {
        let keys = self.keys.clone();
        let router = axum::Router::new().route(
            "/internal/jwks",
            axum::routing::get(move || {
                let keys = keys.clone();
                async move { stub_answer(keys.jwks().await) }
            }),
        );
        internal_only(router)
    }
}

/// A self-signed P-256 certificate for `host`, valid from a day ago until `not_after`, and its
/// key, both as PEM (kn-dev spec p9/10 tests; keys generated at test time).
pub fn self_signed(host: &str, not_after: Timestamp) -> (String, String) {
    let mut params = rcgen::CertificateParams::new(vec![host.to_owned()]).unwrap();
    let to_offset = |at: Timestamp| {
        rcgen::date_time_ymd(1970, 1, 1) + std::time::Duration::from_secs(u64::try_from(at.as_second()).unwrap())
    };
    params.not_before = to_offset(Timestamp::now() - jiff::SignedDuration::from_hours(48));
    params.not_after = to_offset(not_after);
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let certificate = params.self_signed(&key).unwrap();
    (certificate.pem(), key.serialize_pem())
}

/// A TLS client for the custom-host tests (kn-dev spec p9/10 R22): TLS 1.2 and 1.3 on aws-lc-rs,
/// offering `alpn`, accepting any server certificate so a test reads what was presented.
pub fn tls_client(alpn: &[&[u8]]) -> tokio_rustls::TlsConnector {
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::crypto::CryptoProvider;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, SignatureScheme};

    #[derive(Debug)]
    struct AnyCertificate(Arc<CryptoProvider>);

    impl ServerCertVerifier for AnyCertificate {
        fn verify_server_cert(
            &self,
            _end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }

        // The signature is not checked either: webpki refuses RFC 8737's critical extension, and
        // the tests read the certificate, not the peer's proof of its key.
        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }

        fn verify_tls13_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }

    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    tokio_rustls::TlsConnector::from(Arc::new(config))
}

/// The server name a [`tls_client`] sends: `sni` as a DNS name, or no SNI at all for `None` (an
/// address is never sent as SNI).
pub fn server_name(sni: Option<&str>) -> rustls::pki_types::ServerName<'static> {
    match sni {
        Some(name) => rustls::pki_types::ServerName::try_from(name.to_owned()).unwrap(),
        None => rustls::pki_types::ServerName::IpAddress(std::net::Ipv4Addr::LOCALHOST.into()),
    }
}

/// `true` when `error` is the client's side of a fatal `unrecognized_name` alert.
pub fn is_unrecognized_name(error: &std::io::Error) -> bool {
    error
        .get_ref()
        .and_then(|e| e.downcast_ref::<rustls::Error>())
        .is_some_and(|e| {
            matches!(
                e,
                rustls::Error::AlertReceived(rustls::AlertDescription::UnrecognisedName)
            )
        })
}

/// The decoded claims of a forwarded request's `Kn-Assertion`, or `None` for a reply or a
/// forward without one.
pub fn assertion_claims(decision: &crate::pipeline::Decision) -> Option<Value> {
    let crate::pipeline::Decision::Forward(plan) = decision else {
        return None;
    };
    let payload = plan.assertion()?.split('.').nth(1)?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()
}

/// An edge whose registry holds [`CUSTOM_HOST`] for the builder's tenant at its root node.
pub async fn custom_host_edge(builder: &EdgeBuilder) -> (Edge, crate::hosts::CustomHost) {
    let row = builder.core.add_custom_host(CUSTOM_HOST, builder.tenant);
    (builder.build_loaded().await, row)
}
